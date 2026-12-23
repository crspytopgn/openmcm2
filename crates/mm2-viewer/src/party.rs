//! Monster truck games (part of the monster trucks extra): Truck Tag,
//! Truck Soccer, Truck Freestyle and Summit Rumble, picked in the event
//! page's race mode list and played on any track, against trucks the
//! computer drives.
//!
//! * Tag: one truck is IT and passes it on by touching another. The
//!   others earn points each second, more the nearer they dare to be; IT
//!   loses them.
//! * Soccer: two teams, one big ball, on the flattest ground near the
//!   start.
//! * Freestyle: points for jumps, flips, rolls, spins and wheelies.
//! * Summit Rumble: points for each second on top of the hill near the
//!   start, twice as many for having it alone.
//!
//! The riders' points are the race's stunt points, so the standings, the
//! panel and the results are the Stunt Quarry's.

use crate::ground::TrackGround;
use crate::race::Carried;
use glam::{Mat3, Mat4, Vec3};
use mm2_formats::slb::{Frame, Lod, Material, Model, Surface};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Game {
    Tag,
    Soccer,
    Freestyle,
    Summit,
}

/// The first of the games' race modes, after the original's five.
const FIRST_MODE: u32 = 5;

impl Game {
    pub const ALL: [Game; 4] = [Game::Tag, Game::Soccer, Game::Freestyle, Game::Summit];

    /// The race mode it is.
    pub fn mode(self) -> u32 {
        FIRST_MODE + self as u32
    }

    pub fn from_mode(mode: u32) -> Option<Game> {
        Game::ALL.into_iter().find(|g| g.mode() == mode)
    }

    pub fn name(self) -> &'static str {
        match self {
            Game::Tag => "Truck Tag",
            Game::Soccer => "Truck Soccer",
            Game::Freestyle => "Truck Freestyle",
            Game::Summit => "Summit Rumble",
        }
    }

    /// The fewest and the most trucks the computer drives in it.
    pub fn rivals(self) -> (u32, u32) {
        match self {
            Game::Freestyle => (0, 9),
            Game::Soccer => (1, 7),
            _ => (1, 9),
        }
    }

    /// What to do, said as it starts.
    fn rule(self) -> &'static str {
        match self {
            Game::Tag => "Don't be IT! Stay close to IT for more points.",
            Game::Soccer => "Knock the ball into the blue goal.",
            Game::Freestyle => "Jump, flip and spin. Gas and brake tip you in the air.",
            Game::Summit => "Get to the top of the hill, and stay there.",
        }
    }
}

/// The game the next track is loaded for: its ball, goals and signs are
/// loaded with it.
static WANTED: std::sync::Mutex<Option<Game>> = std::sync::Mutex::new(None);

pub fn want(game: Option<Game>) {
    *WANTED.lock().unwrap_or_else(|e| e.into_inner()) = game;
}

/// Takes what [`want`] was told.
pub fn wanted() -> Option<Game> {
    WANTED.lock().unwrap_or_else(|e| e.into_inner()).take()
}

/// A truck in the game.
#[derive(Debug, Clone, Copy)]
struct Truck {
    at: Vec3,
    velocity: Vec3,
    axes: Mat3,
    airborne: bool,
    half: [f32; 2],
}

impl Truck {
    fn of(c: &Carried) -> Truck {
        Truck { at: c.at, velocity: c.velocity, axes: c.axes, airborne: c.airborne, half: c.half }
    }
}

/// Where the computer drives a truck, and how fast at most, ft/s.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Plan {
    pub aim: Vec3,
    pub speed: f32,
}

fn flat(v: Vec3) -> Vec3 {
    Vec3::new(v.x, 0.0, v.z)
}

fn apart(a: Vec3, b: Vec3) -> f32 {
    flat(a - b).length()
}

fn turned(v: Vec3, angle: f32) -> Vec3 {
    let (s, c) = angle.sin_cos();
    Vec3::new(v.x * c + v.z * s, 0.0, v.z * c - v.x * s)
}

// ---------------------------------------------------------------- the ground

/// The ground a truck can get to from the start, in squares.
#[derive(Debug, Clone)]
struct Field {
    /// The middle of the first square.
    from: Vec3,
    /// Each square's height; NaN where no truck gets.
    height: Vec<f32>,
    /// Which of its four neighbours a truck can go on to.
    open: Vec<u8>,
    /// Which are under water.
    wet: Vec<bool>,
    /// Which have a tree or anything else solid standing in them.
    taken: Vec<bool>,
}

const SQUARE: f32 = 16.0;
const SIDE: usize = 128;
/// The steepest way up and down from one square to the next, ft.
const CLIMB: f32 = 8.0;
const DROP: f32 = 14.0;
const NEXT: [(i32, i32); 4] = [(1, 0), (-1, 0), (0, 1), (0, -1)];

impl Field {
    /// Spreads out from `start` over everything a truck can climb.
    fn new(ground: &TrackGround, start: Vec3) -> Field {
        let half = SIDE as f32 / 2.0 * SQUARE;
        let from = Vec3::new(start.x - half, 0.0, start.z - half);
        let world = (ground.terrain.size - 1) as f32 * ground.terrain.scale;
        let mut f = Field { from, height: vec![f32::NAN; SIDE * SIDE], open: vec![0; SIDE * SIDE], wet: vec![false; SIDE * SIDE], taken: vec![false; SIDE * SIDE] };
        let Some(first) = f.square(start) else { return f };
        let statics = ground.world.still.min(ground.world.solids.len());
        f.height[first] = mm2_physics::Ground::stand(ground, start.x, start.z);
        let mut todo = std::collections::VecDeque::from([first]);
        while let Some(a) = todo.pop_front() {
            let ha = f.height[a];
            let pa = f.middle(a);
            for (k, d) in NEXT.iter().enumerate() {
                let Some(b) = f.beside(a, *d) else { continue };
                let pb = f.middle(b);
                if pb.x < 60.0 || pb.z < 60.0 || pb.x > world - 60.0 || pb.z > world - 60.0 {
                    continue;
                }
                let hb = if f.height[b].is_nan() {
                    crate::traffic::ground_at(ground.terrain, ground.world, statics, pb.x, pb.z, Some(ha + CLIMB + 2.0)).0
                } else {
                    f.height[b]
                };
                if !(-DROP..=CLIMB).contains(&(hb - ha)) {
                    continue;
                }
                let (from, to) = (Vec3::new(pa.x, ha + 4.0, pa.z), Vec3::new(pb.x, hb + 4.0, pb.z));
                if ground.world.crossing_among(from, to, |i| i < statics, true).is_some_and(|h| h.normal.y < 0.7) {
                    continue;
                }
                f.open[a] |= 1 << k;
                if f.height[b].is_nan() {
                    f.height[b] = hb;
                    todo.push_back(b);
                }
            }
        }
        f
    }

    fn square(&self, at: Vec3) -> Option<usize> {
        let x = ((at.x - self.from.x) / SQUARE).round();
        let z = ((at.z - self.from.z) / SQUARE).round();
        let on = |v: f32| (0.0..SIDE as f32).contains(&v);
        (on(x) && on(z)).then(|| z as usize * SIDE + x as usize)
    }

    fn middle(&self, i: usize) -> Vec3 {
        let y = if self.height[i].is_nan() { 0.0 } else { self.height[i] };
        Vec3::new(self.from.x + (i % SIDE) as f32 * SQUARE, y, self.from.z + (i / SIDE) as f32 * SQUARE)
    }

    fn beside(&self, i: usize, (x, z): (i32, i32)) -> Option<usize> {
        let (x, z) = ((i % SIDE) as i32 + x, (i / SIDE) as i32 + z);
        let on = |v: i32| (0..SIDE as i32).contains(&v);
        (on(x) && on(z)).then(|| z as usize * SIDE + x as usize)
    }

    fn reached(&self, i: usize) -> bool {
        !self.height[i].is_nan()
    }

    fn goes(&self, a: usize, d: (i32, i32)) -> Option<usize> {
        let k = NEXT.iter().position(|n| *n == d)?;
        (self.open[a] & 1 << k != 0).then(|| self.beside(a, d)).flatten()
    }

    /// Whether a truck can go straight from `a` to `b`.
    fn clear(&self, a: Vec3, b: Vec3) -> bool {
        let steps = (apart(a, b) / (SQUARE / 2.0)).ceil().max(1.0) as usize;
        let Some(mut on) = self.square(a).filter(|&i| self.reached(i)) else { return true };
        for k in 1..=steps {
            let Some(to) = self.square(a.lerp(b, k as f32 / steps as f32)) else { return false };
            let d = ((to % SIDE) as i32 - (on % SIDE) as i32, (to / SIDE) as i32 - (on / SIDE) as i32);
            let there = match d {
                (0, 0) => Some(on),
                (0, _) | (_, 0) => self.goes(on, d),
                (x, z) => {
                    let one = self.goes(on, (x, 0)).and_then(|m| self.goes(m, (0, z)));
                    one.or_else(|| self.goes(on, (0, z)).and_then(|m| self.goes(m, (x, 0))))
                }
            };
            match there {
                Some(i) if i == to => on = i,
                _ => return false,
            }
        }
        true
    }

    /// The way from `at` toward `to`: straight on, or round what is there.
    fn round(&self, at: Vec3, to: Vec3) -> Vec3 {
        const AHEAD: f32 = 80.0;
        let far = apart(at, to);
        if far < 1.0 {
            return to;
        }
        let way = flat(to - at) / far;
        let reach = far.min(AHEAD);
        for turn in [0.0f32, 0.4, -0.4, 0.8, -0.8, 1.3, -1.3, 1.9, -1.9] {
            let on = at + turned(way, turn) * reach;
            if self.clear(at, on) {
                return if turn == 0.0 { to } else { on };
            }
        }
        to
    }

    /// The next square on the way to `goal` from each that has one.
    fn ways(&self, goal: usize) -> Vec<u32> {
        let mut next = vec![u32::MAX; SIDE * SIDE];
        next[goal] = goal as u32;
        let mut todo = std::collections::VecDeque::from([goal]);
        while let Some(b) = todo.pop_front() {
            for d in NEXT {
                let Some(a) = self.beside(b, d) else { continue };
                if next[a] == u32::MAX && self.goes(a, (-d.0, -d.1)) == Some(b) {
                    next[a] = b as u32;
                    todo.push_back(a);
                }
            }
        }
        next
    }

    /// Where to head from `at` along `next`: as far on as can be seen.
    fn along(&self, next: &[u32], at: Vec3) -> Option<Vec3> {
        let mut i = self.square(at)?;
        // Beside the way: from the nearest square on it.
        if next[i] == u32::MAX {
            i = NEXT.iter().filter_map(|&d| self.beside(i, d)).find(|&j| next[j] != u32::MAX)?;
        }
        let mut aim = self.middle(next[i] as usize);
        for _ in 0..6 {
            i = next[i] as usize;
            let on = self.middle(i);
            if !self.clear(at, on) {
                break;
            }
            aim = on;
        }
        Some(aim)
    }

    /// The hill to hold: the top standing highest over the ground round
    /// it, not too near the start and not too far.
    fn summit(&self, start: Vec3) -> Option<usize> {
        const ROUND: f32 = 110.0;
        let mut best: Option<(f32, usize)> = None;
        for i in (0..SIDE * SIDE).filter(|&i| self.reached(i)) {
            let at = self.middle(i);
            let far = apart(at, start);
            if !(180.0..900.0).contains(&far) {
                continue;
            }
            // Broad enough to stand on.
            let level = (0..8).all(|k| {
                let p = at + turned(Vec3::Z, k as f32 * 0.785) * SQUARE * 1.4;
                self.square(p).is_some_and(|j| self.reached(j) && (self.height[j] - at.y).abs() < 7.0)
            });
            if !level {
                continue;
            }
            let ring: Vec<f32> = (0..16)
                .filter_map(|k| self.square(at + turned(Vec3::Z, k as f32 * 0.3927) * ROUND))
                .filter(|&j| self.reached(j))
                .map(|j| self.height[j])
                .collect();
            if ring.len() < 6 {
                continue;
            }
            let over = at.y - ring.iter().sum::<f32>() / ring.len() as f32;
            let score = over.min(45.0) - far * 0.012;
            if best.is_none_or(|b| score > b.0) {
                best = Some((score, i));
            }
        }
        best.map(|b| b.1)
    }

    /// The flattest place for a pitch near the start: its middle and the
    /// way to the blue goal.
    fn pitch(&self, start: Vec3) -> (Vec3, Vec3) {
        let mut best = (f32::MAX, start, Vec3::Z);
        for z in (0..SIDE).step_by(3) {
            for x in (0..SIDE).step_by(3) {
                let i = z * SIDE + x;
                let middle = self.middle(i);
                let far = apart(middle, start);
                if !self.reached(i) || far > 900.0 {
                    continue;
                }
                for k in 0..4 {
                    let way = turned(Vec3::Z, k as f32 * std::f32::consts::FRAC_PI_4);
                    let side = turned(way, std::f32::consts::FRAC_PI_2);
                    let mut score = far * 0.002;
                    let (mut n, mut sum, mut along, mut across, mut squares) = (0.0f32, 0.0, 0.0, 0.0, 0.0);
                    let (mut ll, mut aa) = (0.0f32, 0.0f32);
                    let (long, wide) = (LONG / SQUARE, WIDE / SQUARE);
                    for l in -(long.ceil() as i32)..=long.ceil() as i32 {
                        for w in -(wide.ceil() as i32)..=wide.ceil() as i32 {
                            let (l, w) = (l as f32, w as f32);
                            let p = middle + way * (l * SQUARE) + side * (w * SQUARE);
                            // (A few trees can't be helped in a wood.)
                            score += self.square(p).filter(|&j| self.taken[j]).map_or(0.0, |_| 0.25);
                            match self.square(p).filter(|&j| self.reached(j) && !self.wet[j]) {
                                Some(j) => {
                                    let h = self.height[j] - middle.y;
                                    (n, sum, along, across, squares) = (n + 1.0, sum + h, along + h * l, across + h * w, squares + h * h);
                                    (ll, aa) = (ll + l * l, aa + w * w);
                                }
                                None => score += 0.5,
                            }
                        }
                    }
                    if n < 20.0 {
                        continue;
                    }
                    // How far the ground is off the best plane through it,
                    // and how steep that plane is.
                    let mean = sum / n;
                    let (sl, sa) = (along / ll, across / aa);
                    let off = (squares / n - mean * mean - sl * sl * ll / n - sa * sa * aa / n).max(0.0).sqrt();
                    score += off + (sl.abs() + sa.abs()) * 1.5;
                    if score < best.0 {
                        best = (score, middle, way);
                    }
                }
            }
        }
        (best.1, best.2)
    }
}

// ------------------------------------------------------------------ the games

/// Half the pitch's length, goal line to middle, and half its width, ft.
const LONG: f32 = 130.0;
const WIDE: f32 = 75.0;
/// Half a goal's width, and its height.
const GOAL_HALF: f32 = 24.0;
const GOAL_HIGH: f32 = 20.0;
pub const BALL: f32 = 6.0;
/// The first to this many goals wins.
const GOALS: u32 = 5;
/// How long the ball stays in after a goal, and the trucks wait at a
/// kick-off, s.
const CHEER: f32 = 3.0;
const HOLD: f32 = 2.0;
/// The hill top's ring, ft.
pub const RING: f32 = 38.0;
/// Tag: how long the last IT is safe from being tagged back, how near IT
/// the points start, and what a tag takes.
const NO_TAG_BACK: f32 = 6.0;
const NEAR_IT: f32 = 300.0;
const TAG_TAKES: f32 = 10.0;
const TAG_START: f32 = 50.0;

#[derive(Debug, Clone)]
struct Pitch {
    middle: Vec3,
    /// Toward the blue goal, and to its right.
    way: Vec3,
    side: Vec3,
    ball: Vec3,
    going: Vec3,
    turn: glam::Quat,
    spin: Vec3,
    goals: [u32; 2],
    /// Time left of the cheering after a goal, and of the kick-off.
    cheer: f32,
    /// Who touched the ball last, and how long it has been out of reach.
    touched: Option<usize>,
    still: f32,
}

impl Pitch {
    /// `p` on the pitch: across it and along it.
    fn local(&self, p: Vec3) -> (f32, f32) {
        let v = p - self.middle;
        (v.dot(self.side), v.dot(self.way))
    }

    fn at(&self, across: f32, along: f32) -> Vec3 {
        self.middle + self.side * across + self.way * along
    }

    /// The middle of the goal `team` kicks at.
    fn goal(&self, team: usize) -> Vec3 {
        self.at(0.0, if team == 0 { LONG } else { -LONG })
    }
}

/// One truck's jump, turn or wheelie under way.
#[derive(Debug, Clone, Copy, Default)]
struct Trick {
    last: Option<Mat3>,
    air: f32,
    /// Turned in the air: over its nose, over its side, and round, rad.
    turned: Vec3,
    wheelie: f32,
    /// Turned round on the ground without straightening up, rad.
    donut: f32,
    down: f32,
    /// It lay on its roof or side: no jump.
    crashed: bool,
}

#[derive(Debug, Clone)]
pub struct Party {
    pub game: Game,
    field: Option<Field>,
    plans: Vec<Option<Plan>>,
    /// Who the player is, and each truck's team in soccer.
    me: usize,
    teams: Vec<usize>,
    /// The last thing to say, and how many there have been.
    pub said: (String, usize),
    /// How long the trucks still wait at a kick-off, s.
    hold: f32,
    /// Where each truck is put (a kick-off, or stuck for good).
    pub put: Vec<(usize, Vec3, Vec3)>,
    /// The game is over before its time.
    pub over: bool,
    thinks: f32,
    // Tag.
    it: Option<usize>,
    last_it: Option<(usize, f32)>,
    // Soccer.
    pitch: Option<Pitch>,
    // Freestyle.
    tricks: Vec<Trick>,
    // Summit.
    top: Option<(Vec3, Vec<u32>)>,
    on_top: Vec<bool>,
    seed: u32,
}

impl Party {
    /// `game` for `trucks` trucks, the player's `me`, by the start.
    pub fn new(game: Game, trucks: usize, me: usize, start: (Vec3, Vec3), ground: &TrackGround, water: &[mm2_course::nature::Water], seed: u32) -> Party {
        let field = (game != Game::Freestyle).then(|| {
            let mut f = Field::new(ground, start.0);
            if !water.is_empty() {
                f.wet = (0..SIDE * SIDE).map(|i| f.middle(i)).map(|m| crate::water::level_at(water, m.x, m.z).is_some_and(|w| w.0 > m.y)).collect();
            }
            if game == Game::Soccer {
                f.taken = (0..SIDE * SIDE).map(|i| f.reached(i) && (f.open[i] != 15 || ground.world.sphere(f.middle(i) + Vec3::Y * 8.0, 7.5).is_some())).collect();
            }
            f
        });
        let top = field.as_ref().filter(|_| game == Game::Summit).and_then(|f| {
            let i = f.summit(start.0).or_else(|| f.square(start.0))?;
            Some((f.middle(i), f.ways(i)))
        });
        let pitch = field.as_ref().filter(|_| game == Game::Soccer).map(|f| {
            let (middle, way) = f.pitch(start.0);
            Pitch {
                middle,
                way,
                side: turned(way, std::f32::consts::FRAC_PI_2),
                ball: middle,
                going: Vec3::ZERO,
                turn: glam::Quat::IDENTITY,
                spin: Vec3::ZERO,
                goals: [0; 2],
                cheer: 0.0,
                touched: None,
                still: 0.0,
            }
        });
        let mut rival = 0;
        let teams = (0..trucks)
            .map(|i| {
                rival += (i != me) as usize;
                if i == me { 0 } else { rival % 2 }
            })
            .collect();
        let mut party = Party {
            game,
            field,
            plans: vec![None; trucks],
            me,
            teams,
            said: Default::default(),
            hold: 0.0,
            put: Vec::new(),
            over: false,
            thinks: 0.0,
            it: None,
            last_it: None,
            pitch,
            tricks: vec![Trick::default(); trucks],
            top,
            on_top: vec![false; trucks],
            seed,
        };
        party.drop_ball(ground);
        party
    }

    /// The same game from the start again.
    pub fn restart(&mut self, ground: &TrackGround) {
        self.plans.fill(None);
        self.said = Default::default();
        (self.hold, self.over, self.it, self.last_it) = (0.0, false, None, None);
        self.put.clear();
        self.tricks.fill(Trick::default());
        self.on_top.fill(false);
        if let Some(p) = &mut self.pitch {
            p.goals = [0; 2];
            p.cheer = 0.0;
        }
        self.drop_ball(ground);
    }

    /// The points each truck starts with.
    pub fn first_points(&self) -> f32 {
        if self.game == Game::Tag { TAG_START } else { 0.0 }
    }

    pub fn plan(&self, i: usize) -> Option<Plan> {
        self.plans.get(i).copied().flatten()
    }

    /// The trucks wait at a kick-off.
    pub fn holds(&self) -> bool {
        self.hold > 0.0
    }

    /// Whether the course only shows the way (or nothing): the trucks go
    /// where the game does.
    pub fn off_course(&self) -> bool {
        self.game != Game::Freestyle
    }

    fn random(&mut self) -> f32 {
        self.seed = self.seed.wrapping_mul(1_103_515_245).wrapping_add(12345);
        (self.seed >> 8) as f32 / (1u32 << 24) as f32
    }

    fn say(&mut self, text: impl Into<String>) {
        self.said = (text.into(), self.said.1 + 1);
    }

    /// Where the trucks line up, by truck: none leaves them at the race's
    /// own start.
    pub fn starts(&self) -> Option<Vec<(Vec3, Vec3)>> {
        let n = self.teams.len();
        if let Some(p) = &self.pitch {
            let mut rows = [0usize; 2];
            return Some(
                (0..n)
                    .map(|i| {
                        let team = self.teams[i];
                        let k = rows[team];
                        rows[team] += 1;
                        let sign = if team == 0 { -1.0 } else { 1.0 };
                        let (across, along) = [(0.0, 52.0), (-32.0, 74.0), (32.0, 74.0), (0.0, 104.0), (-50.0, 52.0)][k % 5];
                        (p.at(across * sign, along * sign), p.way * -sign)
                    })
                    .collect(),
            );
        }
        // Round the foot of the hill, all as far from the top.
        let (top, next) = self.top.as_ref()?;
        let field = self.field.as_ref()?;
        let mut spots = Vec::new();
        for k in 0..n {
            let out = turned(Vec3::Z, k as f32 / n as f32 * std::f32::consts::TAU);
            let spot = (0..=14)
                .flat_map(|r| [0.0f32, 0.12, -0.12].map(|a| *top + turned(out, a) * (150.0 - r as f32 * 6.0 * if r % 2 == 0 { 1.0 } else { -0.6 })))
                .filter_map(|p| field.square(p).filter(|&i| field.reached(i) && next[i] != u32::MAX))
                .map(|i| field.middle(i))
                .find(|p| spots.iter().all(|(q, _): &(Vec3, Vec3)| apart(*p, *q) > 26.0));
            let spot = spot.or_else(|| {
                // No room there: the nearest free square on the way up.
                let mut near: Vec<usize> = (0..SIDE * SIDE).filter(|&i| field.reached(i) && next[i] != u32::MAX).collect();
                near.retain(|&i| (90.0..260.0).contains(&apart(field.middle(i), *top)));
                near.into_iter()
                    .map(|i| field.middle(i))
                    .filter(|p| spots.iter().all(|(q, _)| apart(*p, *q) > 26.0))
                    .min_by(|a, b| (apart(*a, *top) - 150.0).abs().total_cmp(&(apart(*b, *top) - 150.0).abs()))
            })?;
            let aim = field.along(next, spot).unwrap_or(*top);
            spots.push((spot, flat(aim - spot).normalize_or(-out)));
        }
        Some(spots)
    }

    fn drop_ball(&mut self, ground: &TrackGround) {
        if let Some(p) = &mut self.pitch {
            p.ball = p.middle;
            p.ball.y = crate::ride::ground(ground.terrain, p.middle.x, p.middle.z) + BALL + 6.0;
            (p.going, p.spin, p.touched, p.still) = (Vec3::ZERO, Vec3::ZERO, None, 0.0);
        }
    }

    /// One step. `points` are the riders' points, `names` who they are.
    pub fn step(&mut self, carried: &[Option<Carried>], points: &mut [f32], names: &[String], ground: &TrackGround, clock: f32, dt: f32) {
        if self.said.1 == 0 {
            self.say(self.game.rule());
        }
        let trucks: Vec<Option<Truck>> = carried.iter().map(|c| c.as_ref().map(Truck::of)).collect();
        self.hold = (self.hold - dt).max(0.0);
        match self.game {
            Game::Tag => self.tag(&trucks, points, names, clock, dt),
            Game::Soccer => self.soccer(&trucks, points, names, ground, dt),
            Game::Freestyle => self.freestyle(&trucks, points, ground, dt),
            Game::Summit => self.summit(&trucks, points, dt),
        }
        self.thinks -= dt;
        if self.thinks <= 0.0 {
            self.thinks = 0.1;
            for i in 0..trucks.len() {
                self.plans[i] = trucks[i].and_then(|t| self.think(i, &t, &trucks, clock));
            }
        }
    }

    /// What the computer does with truck `i` next.
    fn think(&self, i: usize, t: &Truck, all: &[Option<Truck>], clock: f32) -> Option<Plan> {
        let field = self.field.as_ref()?;
        let others = || all.iter().enumerate().filter(|&(j, _)| j != i).filter_map(|(j, o)| Some((j, o.as_ref()?)));
        let go = |to: Vec3, speed: f32| Some(Plan { aim: field.round(t.at, to), speed });
        match self.game {
            Game::Freestyle => None,
            Game::Tag => {
                let it = self.it?;
                if it == i {
                    let safe = self.last_it.filter(|l| clock - l.1 < NO_TAG_BACK).map(|l| l.0);
                    let (_, them) = others().filter(|o| Some(o.0) != safe).min_by(|a, b| apart(t.at, a.1.at).total_cmp(&apart(t.at, b.1.at)))?;
                    let lead = (apart(t.at, them.at) / 80.0).min(1.5);
                    return go(them.at + them.velocity * lead, 95.0);
                }
                let it = all.get(it).copied().flatten()?;
                let far = apart(t.at, it.at);
                // Each keeps a distance of its own, and circles there.
                let keep = 120.0 + (i * 37 % 90) as f32;
                let out = flat(t.at - it.at).normalize_or(Vec3::Z);
                if far < 85.0 {
                    // Away from IT, the best way there is.
                    let run = (0..9)
                        .map(|k| turned(out, (k as f32 - 4.0) * 0.45))
                        .map(|w| t.at + w * 110.0)
                        .filter(|&p| field.clear(t.at, p))
                        .max_by(|a, b| apart(*a, it.at).total_cmp(&apart(*b, it.at)));
                    return go(run.unwrap_or(t.at + out * 110.0), 110.0);
                }
                let round = if i % 2 == 0 { 0.5 } else { -0.5 };
                go(it.at + turned(out, round) * keep, if far > keep * 1.6 { 95.0 } else { 55.0 })
            }
            Game::Summit => {
                let (top, next) = self.top.as_ref()?;
                let far = apart(t.at, *top);
                if far > RING * 0.8 {
                    return Some(Plan { aim: field.along(next, t.at).unwrap_or(*top), speed: if far > 150.0 { 80.0 } else { 52.0 } });
                }
                // On top: at whoever else is there, or to the middle.
                let rival = others().filter(|o| apart(o.1.at, *top) < RING).min_by(|a, b| apart(t.at, a.1.at).total_cmp(&apart(t.at, b.1.at)));
                match rival {
                    Some((_, o)) => Some(Plan { aim: o.at, speed: 30.0 }),
                    None if far > 10.0 => Some(Plan { aim: *top, speed: 15.0 }),
                    None => Some(Plan { aim: t.at + t.axes.z_axis * 20.0, speed: 0.0 }),
                }
            }
            Game::Soccer => {
                let p = self.pitch.as_ref()?;
                let team = self.teams[i];
                let goal = p.goal(team);
                let own = p.goal(1 - team);
                let mates: Vec<(usize, Truck)> = others().filter(|o| self.teams[o.0] == team).map(|(j, o)| (j, *o)).collect();
                let ball = p.ball + p.going * (apart(t.at, p.ball) / 90.0).min(1.2);
                let way = flat(goal - ball).normalize_or(p.way);
                // The nearest to the ball (from its own side) goes for it;
                // the last keeps the goal, the rest wait behind play.
                let need = |at: Vec3| apart(at, ball) + if flat(ball - at).dot(way) < 0.0 { 60.0 } else { 0.0 };
                let before = mates.iter().filter(|m| (need(m.1.at), m.0) < (need(t.at), i)).count();
                if before > 0 {
                    if before == mates.len() && mates.len() >= 2 {
                        let post = own.lerp(ball, 0.16);
                        return Some(Plan { aim: post, speed: if apart(t.at, post) > 12.0 { 45.0 } else { 0.0 } });
                    }
                    let side = if i % 2 == 0 { 1.0 } else { -1.0 };
                    let spot = ball - way * 55.0 + p.side * (28.0 * side);
                    return Some(Plan { aim: spot, speed: (apart(t.at, spot) * 1.5).clamp(0.0, 60.0) });
                }
                let to = flat(ball - t.at);
                let behind = to.dot(way);
                let off = (to - way * behind).length();
                let aim = if behind > 0.0 && off < 14.0 + behind * 0.35 {
                    // Lined up: through the ball.
                    ball - way * 4.0 + way * 14.0
                } else if behind > 0.0 {
                    ball - way * 30.0
                } else {
                    // On the wrong side of it: round it.
                    let side = if to.dot(p.side) > 0.0 { -1.0 } else { 1.0 };
                    ball - way * 32.0 + p.side * (26.0 * side)
                };
                Some(Plan { aim, speed: if behind > 0.0 && off < 20.0 { 85.0 } else { 55.0 } })
            }
        }
    }

    // ------------------------------------------------------------------ tag

    fn tag(&mut self, trucks: &[Option<Truck>], points: &mut [f32], names: &[String], clock: f32, dt: f32) {
        let n = trucks.len();
        if self.it.is_none() && n > 1 {
            // Never the player first.
            let mut pick = (self.random() * (n - 1) as f32) as usize % (n - 1);
            pick += (pick >= self.me) as usize;
            self.it = Some(pick);
            self.last_it = Some((n, clock));
            self.say(format!("{} is IT!", name(names, pick)));
        }
        let Some(it) = self.it else { return };
        let Some(chaser) = trucks[it] else { return };
        for (i, t) in trucks.iter().enumerate() {
            let Some(t) = t else { continue };
            if i == it {
                points[i] = (points[i] - 2.0 * dt).max(0.0);
            } else {
                let far = apart(t.at, chaser.at);
                if far < NEAR_IT {
                    points[i] += dt * (1.0 + 4.0 * (1.0 - far / NEAR_IT));
                }
            }
        }
        let (last, when) = self.last_it.unwrap_or((n, 0.0));
        // A moment before the new IT can pass it on at all.
        if clock - when < 1.0 {
            return;
        }
        let hit = (0..n).find(|&i| i != it && (i != last || clock - when > NO_TAG_BACK) && trucks[i].is_some_and(|t| touch(&chaser, &t)));
        if let Some(i) = hit {
            let takes = points[i].min(TAG_TAKES);
            points[i] -= takes;
            points[it] += takes;
            self.last_it = Some((it, clock));
            self.it = Some(i);
            let text = if i == self.me { "You're IT! Hit another truck.".to_string() } else { format!("{} is IT!", name(names, i)) };
            self.say(text);
        }
    }

    // --------------------------------------------------------------- soccer

    fn soccer(&mut self, trucks: &[Option<Truck>], points: &mut [f32], names: &[String], ground: &TrackGround, dt: f32) {
        let Some(mut p) = self.pitch.take() else { return };
        let floor = |at: Vec3| {
            (crate::ride::ground(ground.terrain, at.x, at.z), crate::ride::normal(ground.terrain, at))
        };
        if self.hold <= 0.0 {
            p.going.y -= 32.2 * dt;
            let slow = 1.0 - (0.12 * dt).min(1.0);
            p.going *= slow;
        }
        p.ball += p.going * dt;
        for (i, t) in trucks.iter().enumerate() {
            let Some(t) = t else { continue };
            if let Some((out, n)) = box_touch(t, p.ball, BALL) {
                p.ball += n * out;
                let at = t.velocity - p.going;
                let closing = at.dot(n);
                if closing > 0.0 {
                    p.going += n * closing * 1.45 + Vec3::Y * (closing * 0.12).min(9.0);
                    p.touched = Some(i);
                }
            }
        }
        // The ground.
        let (h, n) = floor(p.ball);
        if p.ball.y < h + BALL {
            p.ball.y = h + BALL;
            let into = p.going.dot(n);
            if into < 0.0 {
                let bounce = if into < -6.0 { 1.55 } else { 1.0 };
                p.going -= n * into * bounce;
            }
            let along = p.going - n * p.going.dot(n);
            p.going -= along * (0.35 * dt).min(1.0);
            // It rolls as it goes.
            p.spin = n.cross(along) / BALL;
        }
        let fastest = 130.0;
        p.going = p.going.clamp_length_max(fastest);
        p.going.y = p.going.y.min(26.0);
        // The boards round the pitch, with a goal at each end.
        let (mut across, mut along) = p.local(p.ball);
        let wall = |v: &mut f32, most: f32, going: &mut Vec3, axis: Vec3| {
            if v.abs() > most {
                let sign = v.signum();
                *v = most * sign;
                let out = going.dot(axis) * sign;
                if out > 0.0 {
                    *going -= axis * (sign * out * 1.6);
                }
            }
        };
        let mouth = across.abs() < GOAL_HALF - BALL * 0.5 && p.ball.y - h < GOAL_HIGH;
        let scored = mouth && along.abs() > LONG + BALL * 0.6;
        if !mouth || p.cheer > 0.0 {
            // In the net it stops soon.
            let deep = if mouth || along.abs() > LONG { LONG + 14.0 } else { LONG - BALL };
            wall(&mut along, deep, &mut p.going, p.way);
        }
        let wide = if along.abs() > LONG { GOAL_HALF - BALL } else { WIDE - BALL };
        wall(&mut across, wide, &mut p.going, p.side);
        let y = p.ball.y;
        p.ball = p.at(across, along);
        p.ball.y = y;
        let q = glam::Quat::from_scaled_axis(p.spin * dt);
        p.turn = (q * p.turn).normalize();
        // Nobody can get it to move: drop it in the middle.
        p.still = if p.going.length() < 3.0 && self.hold <= 0.0 { p.still + dt } else { 0.0 };
        let mut kick_off = p.still > 12.0;
        if kick_off {
            self.say("Ball stuck. Kick off again.");
        }
        if p.cheer > 0.0 {
            p.cheer -= dt;
            kick_off |= p.cheer <= 0.0;
        } else if scored {
            let team = (along < 0.0) as usize;
            p.goals[team] += 1;
            p.cheer = CHEER;
            let by = p.touched.filter(|&i| self.teams[i] == team).map_or(String::new(), |i| if i == self.me { " by you".into() } else { format!(" by {}", name(names, i)) });
            let sides = ["red", "blue"];
            self.say(format!("Goal for {}{by}! {} : {}", sides[team], p.goals[0], p.goals[1]));
            for (i, points) in points.iter_mut().enumerate() {
                *points = p.goals[self.teams[i]] as f32;
            }
            if p.goals[team] >= GOALS {
                self.over = true;
            }
        }
        self.pitch = Some(p);
        if kick_off && !self.over {
            self.drop_ball(ground);
            self.hold = HOLD;
            self.put = self.starts().unwrap_or_default().into_iter().enumerate().map(|(i, (at, way))| (i, at, way)).collect();
        }
    }

    // ------------------------------------------------------------ freestyle

    fn freestyle(&mut self, trucks: &[Option<Truck>], points: &mut [f32], ground: &TrackGround, dt: f32) {
        for (i, t) in trucks.iter().enumerate() {
            let Some(t) = t else { continue };
            let mut k = self.tricks[i];
            let mut told: Option<(f32, String)> = None;
            // How far it turned since the last step, about its own axes.
            let turn = k.last.map_or(Vec3::ZERO, |last| {
                let d = last.transpose() * t.axes;
                Vec3::new(d.y_axis.z - d.z_axis.y, d.z_axis.x - d.x_axis.z, d.x_axis.y - d.y_axis.x) * 0.5
            });
            // Set down somewhere else.
            let turn = if turn.length() > 0.5 { Vec3::ZERO } else { turn };
            k.last = Some(t.axes);
            if t.airborne {
                k.air += dt;
                k.turned += turn;
                k.down = 0.0;
                // Its wheels are off the ground on its roof, too.
                let middle = t.at + t.axes.y_axis * 4.0;
                let over = middle.y - crate::ride::ground(ground.terrain, middle.x, middle.z);
                k.crashed |= t.axes.y_axis.y < 0.5 && over < 7.5;
            } else {
                k.down += dt;
                // A wheel's touch on the way down isn't a landing yet.
                if k.air > 0.0 && k.down > 0.25 {
                    if k.air > 0.7 {
                        told = Some(judge(&k, t.axes.y_axis.y > 0.4 && !k.crashed));
                    }
                    (k.air, k.turned, k.crashed) = (0.0, Vec3::ZERO, false);
                }
            }
            if !t.airborne && k.air == 0.0 {
                let n = crate::ride::normal(ground.terrain, t.at);
                let nose = t.axes.z_axis.dot(n);
                if nose > 0.3 && t.axes.y_axis.y > 0.2 && t.velocity.length() > 8.0 {
                    k.wheelie += dt;
                } else {
                    if k.wheelie > 0.8 {
                        told = Some((k.wheelie * 60.0, format!("Wheelie! {:.1} seconds", k.wheelie)));
                    }
                    k.wheelie = 0.0;
                }
                if turn.y.abs() > 0.7 * dt && t.velocity.length() > 8.0 && (k.donut == 0.0 || k.donut.signum() == turn.y.signum()) {
                    k.donut += turn.y;
                    if k.donut.abs() > std::f32::consts::TAU {
                        k.donut = 0.0;
                        told = Some((60.0, "Donut!".into()));
                    }
                } else {
                    k.donut = 0.0;
                }
            } else {
                k.donut = 0.0;
            }
            self.tricks[i] = k;
            if let Some((score, text)) = told {
                points[i] += score;
                if i == self.me {
                    self.say(if score > 0.0 { format!("{text}  +{score:.0}") } else { text });
                }
            }
        }
    }

    // --------------------------------------------------------------- summit

    fn summit(&mut self, trucks: &[Option<Truck>], points: &mut [f32], dt: f32) {
        let Some((top, _)) = &self.top else { return };
        let top = *top;
        let on: Vec<bool> = trucks.iter().map(|t| t.is_some_and(|t| apart(t.at, top) < RING && (t.at.y - top.y).abs() < 14.0 && t.axes.y_axis.y > 0.3)).collect();
        let count = on.iter().filter(|&&o| o).count();
        for (p, _) in points.iter_mut().zip(&on).filter(|p| *p.1) {
            *p += dt * if count == 1 { 2.0 } else { 1.0 };
        }
        let (was, is) = (self.on_top[self.me], on[self.me]);
        if is && count == 1 && self.on_top.iter().filter(|&&o| o).count() != 1 {
            self.say("All yours! Double points.");
        } else if was && !is {
            self.say("Off the top! Get back up.");
        }
        self.on_top = on;
    }

    // -------------------------------------------------------------- showing

    /// How the game ended, for the player at `place`.
    pub fn result(&self, place: usize) -> String {
        if let Some(p) = &self.pitch {
            let [red, blue] = p.goals;
            return match red.cmp(&blue) {
                std::cmp::Ordering::Greater => format!("You win {red} : {blue}!"),
                std::cmp::Ordering::Less => format!("You lose {red} : {blue}."),
                std::cmp::Ordering::Equal => format!("A draw, {red} : {blue}."),
            };
        }
        if place == 1 { "You win!".into() } else { format!("Time's up. You're number {place}.") }
    }

    /// The race panel's lines under the time left.
    pub fn lines(&self, order: &[usize], points: &[f32], names: &[String]) -> Vec<String> {
        let mut lines = Vec::new();
        if let Some(p) = &self.pitch {
            lines.push(format!("Red {} : {} Blue", p.goals[0], p.goals[1]));
            lines.push(format!("First to {GOALS} wins"));
            lines.push("You're on red".into());
            return lines;
        }
        let room = if self.game == Game::Tag { 4 } else { 5 };
        let me = order.iter().position(|&i| i == self.me).unwrap_or(0);
        for (place, &i) in order.iter().enumerate().take(room) {
            let (place, i) = if place + 1 == room && me >= room { (me, self.me) } else { (place, i) };
            lines.push(format!("{}) {} : {:.0}", place + 1, name(names, i), points[i]));
        }
        if let (Game::Tag, Some(it)) = (self.game, self.it) {
            lines.resize(room, String::new());
            lines.push(if it == self.me { "You're IT!".into() } else { format!("{} is IT", name(names, it)) });
        }
        lines
    }

    /// Where the arrow points: the ball, the hill top, IT (or while you
    /// are IT, the nearest truck).
    pub fn aim(&self, at: Vec3, trucks: &[Option<Carried>]) -> Option<Vec3> {
        match self.game {
            Game::Freestyle => None,
            Game::Soccer => self.pitch.as_ref().map(|p| p.ball),
            Game::Summit => self.top.as_ref().map(|t| t.0).filter(|&t| apart(t, at) > RING),
            Game::Tag => {
                let it = self.it?;
                if it != self.me {
                    return trucks[it].map(|t| t.at);
                }
                let near = trucks.iter().enumerate().filter(|t| t.0 != self.me).filter_map(|t| t.1.map(|t| t.at));
                near.min_by(|a, b| apart(*a, at).total_cmp(&apart(*b, at)))
            }
        }
    }

    /// What the radar marks: places, and rings round them, ft.
    pub fn marks(&self, trucks: &[Option<Carried>]) -> Vec<(Vec3, [f32; 4])> {
        const YELLOW: [f32; 4] = [1.0, 0.9, 0.2, 1.0];
        const RED: [f32; 4] = [1.0, 0.3, 0.25, 1.0];
        const BLUE: [f32; 4] = [0.35, 0.6, 1.0, 1.0];
        if let Some(p) = &self.pitch {
            return vec![(p.ball, YELLOW), (p.goal(1), RED), (p.goal(0), BLUE)];
        }
        if let Some((top, _)) = &self.top {
            return vec![(*top, YELLOW)];
        }
        self.it.and_then(|i| Some((trucks[i]?.at, YELLOW))).into_iter().collect()
    }

    /// The colour of truck `i`'s dot on the radar.
    pub fn dot(&self, i: usize) -> Option<[f32; 4]> {
        self.pitch.as_ref()?;
        Some(if self.teams[i] == 0 { [1.0, 0.45, 0.4, 1.0] } else { [0.45, 0.65, 1.0, 1.0] })
    }

    /// The pitch's four sides on the radar.
    pub fn sides(&self) -> Vec<(Vec3, Vec3)> {
        let ring: Vec<Vec3> = if let Some(p) = &self.pitch {
            [(-1.0, -1.0), (1.0, -1.0), (1.0, 1.0), (-1.0, 1.0)].map(|(a, b): (f32, f32)| p.at(a * WIDE, b * LONG)).to_vec()
        } else if let Some((top, _)) = &self.top {
            (0..12).map(|k| *top + turned(Vec3::Z, k as f32 / 12.0 * std::f32::consts::TAU) * RING).collect()
        } else {
            return Vec::new();
        };
        (0..ring.len()).map(|k| (ring[k], ring[(k + 1) % ring.len()])).collect()
    }

    /// Where each of the game's [`props`] stands, in their order; none
    /// for one not in use.
    pub fn places(&self, trucks: &[Option<Carried>], time: f32, ground: impl Fn(f32, f32) -> f32) -> Vec<Option<Mat4>> {
        let on_ground = |p: Vec3| Vec3::new(p.x, ground(p.x, p.z), p.z);
        let over = |i: usize| {
            let t = trucks.get(i).copied().flatten()?;
            let bob = (time * 4.0).sin() * 0.4;
            Some(Mat4::from_translation(t.at + Vec3::Y * (15.0 + bob)) * Mat4::from_rotation_y(time * 2.0))
        };
        // Boards between two places on the ground, and as high as said.
        let board = |a: Vec3, b: Vec3| {
            let (a, b) = (on_ground(a), on_ground(b));
            let way = b - a;
            let look = way.normalize_or(Vec3::Z);
            let right = Vec3::Y.cross(look).normalize_or(Vec3::X);
            Mat4::from_cols(right.extend(0.0), Vec3::Y.extend(0.0), way.extend(0.0), ((a + b) / 2.0).extend(1.0))
        };
        match self.game {
            Game::Freestyle => Vec::new(),
            Game::Tag => vec![self.it.and_then(over)],
            Game::Summit => {
                let Some((top, _)) = &self.top else { return Vec::new() };
                let post = |k: usize| *top + turned(Vec3::Z, k as f32 / RING_BOARDS as f32 * std::f32::consts::TAU) * RING;
                let mut out: Vec<Option<Mat4>> = (0..RING_BOARDS).map(|k| Some(board(post(k), post(k + 1)))).collect();
                out.push(Some(Mat4::from_translation(on_ground(*top)) * Mat4::from_rotation_y(time * 0.6)));
                out
            }
            Game::Soccer => {
                let Some(p) = &self.pitch else { return Vec::new() };
                let mut out = vec![Some(Mat4::from_rotation_translation(p.turn, p.ball))];
                // The red goal behind the red team, the blue one ahead.
                for (goal, look) in [(p.goal(1), -p.way), (p.goal(0), p.way)] {
                    let turn = Mat4::from_rotation_y(look.x.atan2(look.z));
                    let low = [-1.0f32, 0.0, 1.0].map(|k| on_ground(goal + p.side * (k * GOAL_HALF)).y).into_iter().fold(f32::MAX, f32::min);
                    out.push(Some(Mat4::from_translation(Vec3::new(goal.x, low, goal.z)) * turn));
                }
                let mut boards = Vec::new();
                for s in [-1.0f32, 1.0] {
                    for k in 0..LONG_BOARDS {
                        let at = |k: usize| (k as f32 / LONG_BOARDS as f32 * 2.0 - 1.0) * LONG;
                        boards.push(Some(board(p.at(s * WIDE, at(k)), p.at(s * WIDE, at(k + 1)))));
                    }
                    for t in [-1.0f32, 1.0] {
                        for k in 0..END_BOARDS {
                            let at = |k: usize| t * (GOAL_HALF + (WIDE - GOAL_HALF) * k as f32 / END_BOARDS as f32);
                            boards.push(Some(board(p.at(at(k), s * LONG), p.at(at(k + 1), s * LONG))));
                        }
                    }
                }
                out.extend(boards);
                // A sign over every truck but the player's, in its team's
                // colour.
                for team in 0..2 {
                    let mut signs = (0..self.teams.len()).filter(|&i| self.teams[i] == team && i != self.me);
                    out.extend((0..TEAM_SIGNS).map(|_| signs.next().and_then(over)));
                }
                out
            }
        }
    }

    /// Where it is played, for a player's log.
    pub fn place(&self) -> String {
        let reached = self.field.as_ref().map_or(0, |f| f.height.iter().filter(|h| !h.is_nan()).count());
        match (&self.pitch, &self.top) {
            (Some(p), _) => format!("pitch at {:.0?} along {:.2?}, {reached} squares", p.middle, p.way),
            (_, Some(t)) => format!("hill top at {:.0?}, {reached} squares", t.0),
            _ => format!("{reached} squares"),
        }
    }

    /// Whether stuck truck `i` can be put down somewhere: the nearest
    /// open ground, facing where it was going.
    pub fn free_spot(&self, at: Vec3) -> Option<(Vec3, Vec3)> {
        let field = self.field.as_ref()?;
        let to = self.pitch.as_ref().map(|p| p.middle).or(self.top.as_ref().map(|t| t.0));
        let near = (0..SIDE * SIDE)
            .filter(|&i| field.reached(i) && field.open[i] == 15)
            .map(|i| field.middle(i))
            .filter(|p| apart(*p, at) > 14.0)
            .min_by(|a, b| apart(*a, at).total_cmp(&apart(*b, at)))?;
        let way = to.map_or(near - at, |t| t - near);
        Some((near, flat(way).normalize_or(Vec3::Z)))
    }
}

fn name(names: &[String], i: usize) -> String {
    names.get(i).filter(|n| !n.is_empty()).cloned().unwrap_or_else(|| format!("Truck {}", i + 1))
}

/// What a jump was worth, and what to call it.
fn judge(k: &Trick, upright: bool) -> (f32, String) {
    use std::f32::consts::{PI, TAU};
    if !upright {
        return (0.0, "Crash! No points.".into());
    }
    let mut score = k.air.min(4.0).powi(2) * 40.0;
    let mut parts = Vec::new();
    // (Nearly round counts: it lands on its wheels.)
    let round = |a: f32| ((a.abs() + 0.9) / TAU).floor() as i32;
    let count = |n: i32, what: &str| match n {
        1 => what.to_string(),
        2 => format!("double {what}"),
        3 => format!("triple {what}"),
        n => format!("{n} times {what}"),
    };
    let flips = round(k.turned.x);
    if flips > 0 {
        score += 400.0 * flips as f32;
        parts.push(count(flips, if k.turned.x < 0.0 { "backflip" } else { "front flip" }));
    }
    let rolls = round(k.turned.z);
    if rolls > 0 {
        score += 450.0 * rolls as f32;
        parts.push(count(rolls, "barrel roll"));
    }
    let halves = ((k.turned.y.abs() + 0.5) / PI).floor() as i32;
    if halves > 0 {
        score += 120.0 * halves as f32;
        parts.push(format!("{} spin", halves * 180));
    }
    let text = if parts.is_empty() {
        if k.air > 2.2 { "Huge air!" } else { "Nice jump!" }.to_string()
    } else {
        let mut t = parts.join(" and ");
        if let Some(c) = t.get_mut(0..1) {
            c.make_ascii_uppercase();
        }
        t + "!"
    };
    (score.round(), text)
}

/// Whether two trucks touch, each two rounds as they meet
/// ([`crate::drive::Drive::bump`]) and a little more.
fn touch(a: &Truck, b: &Truck) -> bool {
    let ends = |t: &Truck| [t.at + t.axes.z_axis * 5.5, t.at - t.axes.z_axis * 5.5];
    ends(a).iter().any(|p| ends(b).iter().any(|q| apart(*p, *q) < 13.6 && (p.y - q.y).abs() < 7.0))
}

/// How far a ball at `ball` is into truck `t`, and the way out.
fn box_touch(t: &Truck, ball: Vec3, radius: f32) -> Option<(f32, Vec3)> {
    let v = t.axes.transpose() * (ball - t.at);
    let half = Vec3::new(t.half[0], 5.0, t.half[1]);
    let v = v - Vec3::Y * 5.0;
    let near = v.clamp(-half, half);
    let out = v - near;
    let d = out.length();
    if d > radius {
        return None;
    }
    let n = if d > 1e-3 {
        out / d
    } else {
        // Its middle is inside: out of the nearest side.
        let deep = half - v.abs();
        let n = if deep.x < deep.z { Vec3::X * v.x.signum() } else { Vec3::Z * v.z.signum() };
        return Some((radius + deep.x.min(deep.z), t.axes * n));
    };
    Some((radius - d, t.axes * n))
}

// ------------------------------------------------------------------ the props

const LONG_BOARDS: usize = 8;
const END_BOARDS: usize = 2;
const RING_BOARDS: usize = 16;
const TEAM_SIGNS: usize = 5;
const PREFIX: &str = "party_";

/// The models `game` needs, in [`Party::places`]' order.
pub fn props(game: Game) -> Vec<&'static str> {
    match game {
        Game::Freestyle => Vec::new(),
        Game::Tag => vec!["party_it.slt"],
        Game::Summit => {
            let mut v = vec!["party_ring.slt"; RING_BOARDS];
            v.push("party_flag.slt");
            v
        }
        Game::Soccer => {
            let mut v = vec!["party_ball.slt", "party_redgoal.slt", "party_bluegoal.slt"];
            v.extend(vec!["party_board.slt"; 2 * LONG_BOARDS + 4 * END_BOARDS]);
            v.extend(vec!["party_red.slt"; TEAM_SIGNS]);
            v.extend(vec!["party_blue.slt"; TEAM_SIGNS]);
            v
        }
    }
}

pub fn is_model(stem: &str) -> bool {
    stem.starts_with(PREFIX)
}

const RED: [u8; 3] = [214, 48, 40];
const BLUE: [u8; 3] = [48, 104, 224];

/// Triangles with a colour each, made into a model.
#[derive(Default)]
struct Shape {
    positions: Vec<[f32; 3]>,
    normals: Vec<[f32; 3]>,
    uvs: Vec<[f32; 2]>,
    colors: Vec<[u8; 4]>,
}

impl Shape {
    fn triangle(&mut self, p: [Vec3; 3], n: [Vec3; 3], uv: [[f32; 2]; 3], c: [u8; 3]) {
        for k in 0..3 {
            self.positions.push(p[k].to_array());
            self.normals.push(n[k].to_array());
            self.uvs.push(uv[k]);
            self.colors.push([c[2], c[1], c[0], 255]);
        }
    }

    /// A flat four-sided face seen from both sides, its corners in turn.
    fn face(&mut self, [a, b, c, d]: [Vec3; 4], uv: [f32; 2], colour: [u8; 3]) {
        let n = (b - a).cross(c - a).normalize_or(Vec3::Y);
        let t = [[0.0, 0.0], [uv[0], 0.0], [uv[0], uv[1]], [0.0, uv[1]]];
        self.triangle([a, b, c], [n; 3], [t[0], t[1], t[2]], colour);
        self.triangle([a, c, d], [n; 3], [t[0], t[2], t[3]], colour);
        self.triangle([a, c, b], [-n; 3], [t[0], t[2], t[1]], colour);
        self.triangle([a, d, c], [-n; 3], [t[0], t[3], t[2]], colour);
    }

    fn block(&mut self, lo: Vec3, hi: Vec3, colour: [u8; 3]) {
        let p = |x: bool, y: bool, z: bool| Vec3::new(if x { hi.x } else { lo.x }, if y { hi.y } else { lo.y }, if z { hi.z } else { lo.z });
        for f in [
            [p(false, false, false), p(false, true, false), p(true, true, false), p(true, false, false)],
            [p(false, false, true), p(true, false, true), p(true, true, true), p(false, true, true)],
            [p(false, false, false), p(false, false, true), p(false, true, true), p(false, true, false)],
            [p(true, false, false), p(true, true, false), p(true, true, true), p(true, false, true)],
            [p(false, true, false), p(false, true, true), p(true, true, true), p(true, true, false)],
        ] {
            let n = (f[1] - f[0]).cross(f[2] - f[0]).normalize_or(Vec3::Y);
            self.triangle([f[0], f[1], f[2]], [n; 3], [[0.0; 2]; 3], colour);
            self.triangle([f[0], f[2], f[3]], [n; 3], [[0.0; 2]; 3], colour);
        }
    }

    fn surface(self, material: u32) -> Surface {
        let n = self.positions.len();
        Surface {
            positions: self.positions,
            normals: self.normals,
            uvs: self.uvs,
            colors: self.colors,
            faces: (0..n as u16 / 3).map(|t| [t * 3, t * 3 + 1, t * 3 + 2]).collect(),
            materials: vec![material],
            groups: vec![(0, 0)],
        }
    }
}

type Pictures = Vec<(String, crate::hires::Image)>;

/// A prop's model and its pictures.
pub fn model(stem: &str) -> Option<(Model, Pictures)> {
    let what = stem.strip_prefix(PREFIX)?;
    let mut images = Vec::new();
    let mut materials = vec![Material { texture: String::new(), pbr: None }];
    let mut solid = Shape::default();
    let mut surfaces = Vec::new();
    // An arrow pointing down, its tip at 0.
    let sign = |s: &mut Shape, c: [u8; 3]| {
        let dark = c.map(|v| (v as f32 * 0.7) as u8);
        let base = [(-2.4, 0.0), (0.0, 2.4), (2.4, 0.0), (0.0, -2.4)].map(|(x, z)| Vec3::new(x, 3.6, z));
        for k in 0..4 {
            let (a, b) = (base[k], base[(k + 1) % 4]);
            let n = (b - a).cross(-a).normalize_or(Vec3::Y);
            let n = if n.dot(a + b) < 0.0 { -n } else { n };
            s.triangle([Vec3::ZERO, a, b], [n; 3], [[0.0; 2]; 3], c);
            s.triangle([Vec3::Y * 5.0, a, b], [Vec3::Y; 3], [[0.0; 2]; 3], dark);
        }
    };
    match what {
        "it" => sign(&mut solid, [255, 162, 31]),
        "red" => sign(&mut solid, RED),
        "blue" => sign(&mut solid, BLUE),
        "board" | "ring" => {
            // One foot long, stretched to its place.
            let (high, c) = if what == "ring" { (2.2, [255, 196, 40]) } else { (1.8, [240, 240, 236]) };
            solid.block(Vec3::new(-0.35, -2.0, -0.5), Vec3::new(0.35, high, 0.5), c);
        }
        "flag" => {
            solid.block(Vec3::new(-0.35, -2.0, -0.35), Vec3::new(0.35, 34.0, 0.35), [230, 230, 230]);
            let q = [Vec3::new(0.0, 24.0, 0.3), Vec3::new(0.0, 24.0, 15.0), Vec3::new(0.0, 33.5, 15.0), Vec3::new(0.0, 33.5, 0.3)];
            solid.face(q, [0.0; 2], [255, 196, 40]);
        }
        "redgoal" | "bluegoal" => {
            let c = if what == "redgoal" { RED } else { BLUE };
            let (w, h, d) = (GOAL_HALF, GOAL_HIGH, 14.0);
            // Two posts sunk a little, for sloping ground, and the bar.
            for x in [-w, w] {
                solid.block(Vec3::new(x - 0.7, -6.0, -0.7), Vec3::new(x + 0.7, h, 0.7), c);
                solid.block(Vec3::new(x - 0.3, -6.0, d - 0.3), Vec3::new(x + 0.3, h * 0.7, d + 0.3), c);
            }
            solid.block(Vec3::new(-w - 0.7, h - 0.7, -0.7), Vec3::new(w + 0.7, h + 0.7, 0.7), c);
            let mut net = Shape::default();
            let (l, r) = (Vec3::new(-w, 0.0, 0.0), Vec3::new(w, 0.0, 0.0));
            let (up, low, back) = (Vec3::Y * h, Vec3::Y * h * 0.7, Vec3::Z * d);
            let pale = c.map(|v| 255 - ((255 - v as u16) / 3) as u8);
            net.face([l + back, r + back, r + back + low, l + back + low], [w, h * 0.35], pale);
            net.face([l + back + low, r + back + low, r + up, l + up], [w, d / 2.0], pale);
            net.face([l, l + back, l + back + low, l + up], [d / 2.0, h / 2.0], pale);
            net.face([r, r + back, r + back + low, r + up], [d / 2.0, h / 2.0], pale);
            materials.push(Material { texture: "party:net".into(), pbr: None });
            images.push(("party:net".to_string(), net_picture()));
            surfaces.push(net.surface(1));
        }
        "ball" => {
            materials[0].texture = "party:ball".into();
            images.push(("party:ball".to_string(), ball_picture()));
            const ROUND: usize = 24;
            const DOWN: usize = 14;
            let at = |i: usize, j: usize| {
                let (a, b) = (i as f32 / ROUND as f32 * std::f32::consts::TAU, j as f32 / DOWN as f32 * std::f32::consts::PI);
                let n = Vec3::new(b.sin() * a.cos(), b.cos(), b.sin() * a.sin());
                (n * BALL, n, [i as f32 / ROUND as f32, j as f32 / DOWN as f32])
            };
            for j in 0..DOWN {
                for i in 0..ROUND {
                    let q = [at(i, j), at(i + 1, j), at(i + 1, j + 1), at(i, j + 1)];
                    for t in [[0, 1, 2], [0, 2, 3]] {
                        solid.triangle(t.map(|k| q[k].0), t.map(|k| q[k].1), t.map(|k| q[k].2), [255; 3]);
                    }
                }
            }
        }
        _ => return None,
    }
    surfaces.push(solid.surface(0));
    let matrix = std::array::from_fn(|i| if i % 5 == 0 { 1.0 } else { 0.0 });
    Some((Model { frames: vec![Frame { name: "Party".into(), matrix, parent: None }], materials, lods: vec![Lod { surfaces }] }, images))
}

/// A net's mesh, clear between its strings.
fn net_picture() -> crate::hires::Image {
    const S: usize = 64;
    let mut px = vec![0u8; S * S * 4];
    for (i, p) in px.chunks_exact_mut(4).enumerate() {
        let string = i % S < 10 || i / S < 10;
        p.copy_from_slice(&[255, 255, 255, if string { 255 } else { 0 }]);
    }
    crate::freepack::image(S as u32, S as u32, &px)
}

/// A football: white, with twelve dark patches and seams between.
fn ball_picture() -> crate::hires::Image {
    const W: usize = 512;
    const H: usize = 256;
    let g = (1.0 + 5f32.sqrt()) / 2.0;
    let mut dark = Vec::new();
    for (a, b) in [(1.0, g), (1.0, -g), (-1.0, g), (-1.0, -g)] {
        dark.extend([Vec3::new(0.0, a, b), Vec3::new(a, b, 0.0), Vec3::new(b, 0.0, a)].map(Vec3::normalize));
    }
    // The white patches' middles are the twelve's own triangles'.
    let mut pale: Vec<Vec3> = Vec::new();
    for i in 0..12 {
        for j in i + 1..12 {
            for k in j + 1..12 {
                let near = |a: Vec3, b: Vec3| a.dot(b) > 0.4;
                if near(dark[i], dark[j]) && near(dark[j], dark[k]) && near(dark[i], dark[k]) {
                    pale.push((dark[i] + dark[j] + dark[k]).normalize());
                }
            }
        }
    }
    let mut px = Vec::with_capacity(W * H * 4);
    for y in 0..H {
        for x in 0..W {
            let (a, b) = ((x as f32 + 0.5) / W as f32 * std::f32::consts::TAU, (y as f32 + 0.5) / H as f32 * std::f32::consts::PI);
            let n = Vec3::new(b.sin() * a.cos(), b.cos(), b.sin() * a.sin());
            // The nearest patch, a dark one a little smaller.
            let mut d: Vec<(f32, bool)> = dark.iter().map(|c| (c.dot(n).clamp(-1.0, 1.0).acos() + 0.05, true)).collect();
            d.extend(pale.iter().map(|c| (c.dot(n).clamp(-1.0, 1.0).acos(), false)));
            d.sort_by(|a, b| a.0.total_cmp(&b.0));
            let seam = d[1].0 - d[0].0 < 0.03;
            let c = if d[0].1 { [28, 28, 32] } else if seam { [120, 120, 124] } else { [242, 242, 238] };
            px.extend([c[0], c[1], c[2], 255]);
        }
    }
    crate::freepack::image(W as u32, H as u32, &px)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_game_has_its_own_mode_and_props() {
        for g in Game::ALL {
            assert_eq!(Game::from_mode(g.mode()), Some(g));
            for p in props(g) {
                let (m, images) = model(p.trim_end_matches(".slt")).unwrap();
                assert!(!m.lods[0].surfaces.is_empty());
                assert!(m.materials.iter().all(|m| m.texture.is_empty() || images.iter().any(|(n, _)| *n == m.texture)));
            }
        }
        assert!((0..FIRST_MODE).all(|m| Game::from_mode(m).is_none()));
    }

    #[test]
    fn a_ball_is_pushed_out_of_a_truck() {
        let t = Truck { at: Vec3::ZERO, velocity: Vec3::Z * 50.0, axes: Mat3::IDENTITY, airborne: false, half: [6.0, 10.0] };
        assert!(box_touch(&t, Vec3::new(0.0, 6.0, 17.0), BALL).is_none());
        let (out, n) = box_touch(&t, Vec3::new(0.0, 6.0, 14.0), BALL).unwrap();
        assert!((out - 2.0).abs() < 1e-3 && n.z > 0.99);
        // Right inside it, too.
        let (out, n) = box_touch(&t, Vec3::new(0.0, 6.0, 9.0), BALL).unwrap();
        assert!(out > BALL && n.z.abs() + n.x.abs() > 0.99);
    }

    #[test]
    fn jumps_are_judged() {
        let k = Trick { air: 1.5, turned: Vec3::new(-6.0, 0.0, 0.0), ..Trick::default() };
        let (score, text) = judge(&k, true);
        assert_eq!(text, "Backflip!");
        assert!(score > 400.0);
        assert_eq!(judge(&k, false).0, 0.0);
        let k = Trick { air: 1.0, ..Trick::default() };
        assert_eq!(judge(&k, true).1, "Nice jump!");
    }
}
