//! A race: the riders on the start line, the computer riders following the
//! course from the track's `.tdf`, the gate drop, laps and positions.

use crate::ground::TrackGround;
use crate::ride::{Chase, Controls};
use glam::{Mat4, Vec3};
use mm2_formats::tdf::{Line, TrackDef};
use mm2_physics::race::{self, Timing};
use mm2_physics::spec::Spec;
use mm2_physics::stunt::{self, Stunt};

/// The player's bike's collision points, once `RES/BIKE.RES` is read.
static HULL: std::sync::OnceLock<std::sync::Arc<mm2_physics::bike::Hull>> =
    std::sync::OnceLock::new();

pub fn set_hull(hull: mm2_physics::bike::Hull) {
    let _ = HULL.set(std::sync::Arc::new(hull));
}

/// The player's bike's tyre radii, front and rear, from its model once
/// `RES/BIKE.RES` is read (the game measures each bike's own).
static TYRES: std::sync::RwLock<Option<[f32; 2]>> = std::sync::RwLock::new(None);

pub fn set_tyres(radii: Option<[f32; 2]>) {
    if std::env::var_os("MM2_PROBE").is_some() {
        eprintln!("tyres {radii:?}");
    }
    if let Ok(mut t) = TYRES.write() {
        *t = radii;
    }
}

fn tyres() -> Option<[f32; 2]> {
    TYRES.read().ok().and_then(|t| *t)
}

/// The player's bike's cross-up motion, frame by frame, once
/// `RES/BIKE.RES` is read.
static CROSS_UP: std::sync::OnceLock<std::sync::Arc<Vec<glam::Quat>>> = std::sync::OnceLock::new();

pub fn set_cross_up(frames: Vec<glam::Quat>) {
    let _ = CROSS_UP.set(std::sync::Arc::new(frames));
}

/// How far clear both tyres must be to start taunting or a trick, ft
/// (0x48f230's −2.5).
const TAUNT_CLEAR: f32 = -2.5;

/// A computer rider passes a gate anywhere within this many times its
/// width (our pick: their line is laid from the `.tdf`, not through the
/// gates, so they may run wide of an arch).
const COMPUTER_GATE: f32 = 2.0;

/// Course points in a computer rider's line at a time.
const LINE_POINTS: usize = 14;

/// Seconds from the start until the gate drops (0x421f90's 5.2 s; 8.2 s
/// when the 30-second man is out, [`crate::finish::MAN_LEAD`]).
pub const START_LEAD: f32 = 5.2;
/// Over this long off the course in a race, a bike is put back on it
/// (0x492ac0, 6.0 at 0x555c2c).
pub const OFF_COURSE_RESET: f32 = 6.0;
/// The same for a computer truck a player may be looking at, seconds, and
/// how near that is, ft.
const TRUCK_OFF_COURSE_RESET: f32 = 20.0;
const TRUCK_SEEN: f32 = 600.0;
/// A computer rider off the course this long is put back by its own
/// controller (bike +0x11b4 in 0x415170, single-player races), s.
pub const AI_OFF_COURSE_RESET: f32 = 5.0;
/// How far ahead of and behind a rider's place in the race order the
/// course is searched (0x572988, 0x57298c).
const RACE_AHEAD: f32 = 100.0;
const RACE_BEHIND: f32 = 50.0;
/// After the finish of a Baja or Enduro, a computer rider pulls off to
/// the side at 40 ft/s for this long, then stops (bike +0x80c, 0x415170).
const GATE_PULL_OFF: f32 = 2.0;

/// The fork's start in a lap race, so the computer riders don't funnel
/// into each other off the gate: their lanes keep the gate's order, at
/// least this far apart, ft, within ±7 ft where they fit (the game's
/// spread).
const LANE_GAP: f32 = 3.5;
const LANE_SPAN: f32 = 7.0;
/// Each rider keeps its place across the gate for this long after the
/// drop, s, then eases into its lane over this long.
const START_HOLD: f32 = 2.0;
const START_EASE: f32 = 6.0;
/// While easing, a lane stays this far inside the course's sides, ft.
const EDGE_ROOM: f32 = 4.0;

/// The computer riders' frame in live play, s: the original's AI tape
/// (`ai_race4.csv`) runs at 0.028 s a frame, and the port's riders were
/// matched to it there. Run each screen frame at 120 fps they crash a
/// third more often (whole races, 38 → 49 crashes; the tape has 31).
pub const AI_FRAME: f32 = 0.028;
/// How much less a hard knock throws a computer rider off on a first-game
/// track (its crash rule's tolerance, times this). The first game's
/// kickers rise at up to 70° (its own tracks' slopes say so), far steeper
/// than any of the second game's, and its riders rode up them; at the
/// second game's tolerance its riders came off them again and again.
const FIRST_GAME_TOLERANCE: f32 = 0.7;
/// The computer riders' crashes so far, for the headless checks.
pub static AI_CRASHES: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
pub const DEFAULT_LAPS: u32 = 3;
/// Practice: laps without end.
pub const ENDLESS: u32 = 99;

/// The course as one list of points to ride through, in order.
#[derive(Debug, Clone)]
pub struct Course {
    points: Vec<Vec3>,
    /// Half the course's width at each point, ft.
    widths: Vec<f32>,
    /// Each point's cross-section ends.
    edges: Vec<[Vec3; 2]>,
    /// The most the computer riders take each point at, ft/s, where the
    /// course says (the first game's tracks, `mm2_formats::mm1::ai_line`).
    speeds: Vec<Option<f32>>,
    /// The point after each one; the last of a node leads to the node it
    /// links to.
    next: Vec<usize>,
    /// The last point of each node: where the game's walk along the
    /// course (0x517ea0) goes on from, having reached it. It moves to the
    /// next node's first leg at its end, so that leg is jumped over:
    /// the point after the next node's first.
    hop: Vec<Option<usize>>,
    /// Points in one lap.
    lap: usize,
    finish: Line,
    /// Where every rider's confirmed place starts: the start line's
    /// place itself (0x4eb170; the emulator puts every rider's first
    /// line point exactly there).
    start: Option<Place>,
    /// The finish line's place, as the race order measures to it
    /// (0x4e5f40).
    finish_place: Option<Place>,
}

impl Course {
    /// Each stretch of the course's two sides, as the radar draws them.
    pub fn side_segments(&self) -> impl Iterator<Item = (Vec3, Vec3)> + '_ {
        self.next
            .iter()
            .enumerate()
            .flat_map(move |(i, &n)| (0..2).map(move |k| (self.edges[i][k], self.edges[n][k])))
    }

    pub fn new(def: &TrackDef) -> Option<Self> {
        let mut first = Vec::new();
        let mut points = Vec::new();
        let mut widths = Vec::new();
        let mut edges = Vec::new();
        let mut speeds = Vec::new();
        for node in &def.nodes {
            first.push(points.len());
            speeds.extend(node.sections.iter().map(|s| s.speed));
            edges.extend(node.sections.iter().map(|s| s.edges.map(Vec3::from)));
            points.extend(node.sections.iter().map(|s| Vec3::from(s.center)));
            widths.extend(
                node.sections
                    .iter()
                    .map(|s| flat(Vec3::from(s.edges[0]) - Vec3::from(s.edges[1])).length() / 2.0),
            );
        }
        if points.len() < 3 {
            return None;
        }
        let mut next = Vec::with_capacity(points.len());
        for (n, node) in def.nodes.iter().enumerate() {
            let count = node.sections.len();
            for i in 0..count {
                let here = first[n] + i;
                next.push(if i + 1 < count {
                    here + 1
                } else {
                    // On to the linked node, or round this one again.
                    let to = node.links.first().map_or(n, |&l| l as usize);
                    first
                        .get(to)
                        .copied()
                        .filter(|&f| f < points.len())
                        .unwrap_or(first[n])
                });
            }
        }
        // Skip a closing point that repeats the first one.
        for i in 0..points.len() {
            let j = next[i];
            if j != i && (points[i] - points[j]).length() < 0.5 {
                next[i] = next[j];
            }
        }
        let mut hop = vec![None; points.len()];
        for (n, node) in def.nodes.iter().enumerate() {
            let Some(last) = node.sections.len().checked_sub(1) else { continue };
            let to = node.links.first().map_or(n, |&l| l as usize);
            if let Some(&f) = first.get(to).filter(|&&f| f < points.len()) {
                hop[first[n] + last] = Some(next[f]);
            }
        }
        // Walk well into the loop, then count its length.
        let mut at = 0;
        for _ in 0..points.len() {
            at = next[at];
        }
        let (mut lap, mut walk) = (1, next[at]);
        while walk != at && lap <= points.len() {
            walk = next[walk];
            lap += 1;
        }
        let finish = def.finish.or(def.start_line())?;
        let mut course = Course {
            points,
            widths,
            edges,
            speeds,
            next,
            hop,
            lap,
            finish,
            start: None,
            finish_place: None,
        };
        if let Some(line) = def.start_line() {
            let way = Vec3::from(line.direction);
            course.start = course
                .places(Vec3::from(line.position))
                .into_iter()
                .max_by(|a, b| course.way(*a).dot(way).total_cmp(&course.way(*b).dot(way)))
                .map(|p| Place {
                    leg: p.leg,
                    t: p.t,
                });
        }
        let way = Vec3::from(course.finish.direction);
        course.finish_place = course
            .places(Vec3::from(course.finish.position))
            .into_iter()
            .max_by(|a, b| course.way(*a).dot(way).total_cmp(&course.way(*b).dot(way)))
            .or_else(|| course.nearest_place(Vec3::from(course.finish.position)));
        Some(course)
    }

    /// Where `at` stands on the leg into point `to`, and the way along it,
    /// when it is within the course's sides there (the game's confirmed
    /// course place, 0x51d700, 0x51d7b0).
    fn place(&self, at: Vec3, to: usize) -> Option<(Vec3, Vec3)> {
        let from = self.previous(to);
        let (a, b) = (flat(self.points[from]), flat(self.points[to]));
        let leg = b - a;
        let length = leg.length();
        if length < 1e-3 {
            return None;
        }
        let dir = leg / length;
        let t = ((flat(at) - a).dot(dir) / length).clamp(0.0, 1.0);
        let on = a + leg * t;
        let half = self.widths[from] + (self.widths[to] - self.widths[from]) * t;
        ((flat(at) - on).length() <= half).then_some((on, dir))
    }

    /// Whether the course is a first-game track's (it gives its computer
    /// riders' speeds, `mm2_formats::mm1::ai_line`).
    fn first_game(&self) -> bool {
        self.speeds.iter().any(Option::is_some)
    }

    /// The point after `to` once `p` (flat) is past `to`: ahead of it
    /// along the leg it starts, and not far off that leg.
    fn past(&self, to: usize, p: Vec3) -> Option<usize> {
        let here = self.points[to];
        let next = self.points[self.next[to]];
        let along = flat(next - here);
        ((p - flat(here)).dot(along) >= 0.0 && (p - flat(next)).length() <= along.length() + 40.0).then_some(self.next[to])
    }

    /// The course target for `at`, moving on from `to` past every point
    /// `at` is past (at most once round).
    fn advance(&self, mut to: usize, at: Vec3) -> usize {
        let p = flat(at);
        for _ in 0..self.points.len() {
            match self.past(to, p) {
                Some(n) => to = n,
                None => break,
            }
        }
        to
    }

    /// The point before `i` along the course.
    fn previous(&self, i: usize) -> usize {
        self.next.iter().position(|&n| n == i).unwrap_or(i)
    }

    /// The place on the course's centre line nearest `at`, on the level
    /// (0x51c320).
    fn nearest_place(&self, at: Vec3) -> Option<Place> {
        let p = flat(at);
        let mut best: Option<(Place, f32)> = None;
        for leg in 0..self.points.len() {
            let to = self.next[leg];
            if to == leg {
                continue;
            }
            let (a, b) = (flat(self.points[leg]), flat(self.points[to]));
            let d = b - a;
            let l2 = d.length_squared();
            let t = if l2 == 0.0 { 0.0 } else { ((p - a).dot(d) / l2).clamp(0.0, 1.0) };
            let gap = (a + d * t - p).length_squared();
            if best.is_none_or(|(_, g)| gap < g) {
                best = Some((Place { leg, t }, gap));
            }
        }
        best.map(|(p, _)| p)
    }

    /// The point nearest `at` among the first lap's points.
    fn nearest(&self, at: Vec3) -> usize {
        (0..self.points.len())
            .min_by(|&a, &b| {
                flat(self.points[a] - at)
                    .length()
                    .total_cmp(&flat(self.points[b] - at).length())
            })
            .unwrap_or(0)
    }

    /// The finish line as the game tests it (0x47c5b0): no height limit,
    /// as the port has no line height to go by.
    fn finish_line(&self) -> race::Line {
        let f = &self.finish;
        race::Line {
            centre: Vec3::from(f.position),
            forward: Vec3::from(f.direction),
            half_width: Vec3::from(f.across),
            height: f32::INFINITY,
        }
    }

    /// How far the finish line is ahead of `at` along the course, and how
    /// far `at` is past it (0x51d420 both ways), ft.
    fn to_finish(&self, at: Vec3) -> (f32, f32) {
        let finish = Vec3::from(self.finish.position);
        let (here, line) = (self.nearest(at), self.nearest(finish));
        let along = |from: usize, to: usize| {
            let (mut i, mut length) = (from, 0.0);
            for _ in 0..self.points.len() {
                if i == to {
                    break;
                }
                let j = self.next[i];
                length += flat(self.points[j] - self.points[i]).length();
                i = j;
            }
            length
        };
        (along(here, line), along(line, here))
    }

    /// The point `distance` along the course from `from`, going through
    /// point `to`.
    fn ahead(&self, from: Vec3, mut to: usize, mut distance: f32) -> Vec3 {
        let mut here = flat(from);
        for _ in 0..self.points.len() {
            let p = flat(self.points[to]);
            let leg = (p - here).length();
            if leg >= distance {
                return here + (p - here) * (distance / leg.max(1e-3));
            }
            distance -= leg;
            here = p;
            to = self.next[to];
        }
        here
    }
}

/// A place on the course graph: a leg (from a point to the next) and how
/// far along it, 0 to 1 (the game's node, segment and t).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Place {
    leg: usize,
    t: f32,
}

impl Course {
    /// A leg's level length, as the game measures the course
    /// (0x5164c0's segment lengths).
    fn leg_length(&self, leg: usize) -> f32 {
        flat(self.points[self.next[leg]] - self.points[leg]).length()
    }

    /// The point at `p` (0x51d700).
    fn point(&self, p: Place) -> Vec3 {
        self.points[p.leg].lerp(self.points[self.next[p.leg]], p.t.clamp(0.0, 1.0))
    }

    /// The most a computer rider takes the leg at `p` at, ft/s: its end
    /// point's, the one it rides toward (the first game's 0x46dd79).
    fn speed(&self, p: Place) -> Option<f32> {
        self.speeds.get(self.next[p.leg]).copied().flatten()
    }

    /// Half the course's width at `p`, ft.
    fn half_width(&self, p: Place) -> f32 {
        let (a, b) = (self.widths[p.leg], self.widths[self.next[p.leg]]);
        a + (b - a) * p.t
    }

    /// The level way along the leg at `p` (0x51d7b0).
    fn way(&self, p: Place) -> Vec3 {
        flat(self.points[self.next[p.leg]] - self.points[p.leg]).normalize_or(Vec3::Z)
    }

    /// The place `distance` ft on from `p` along the course (0x51d520).
    fn walk(&self, p: Place, mut distance: f32) -> Place {
        let (mut leg, mut t) = (p.leg, p.t);
        for _ in 0..=self.points.len() {
            let length = self.leg_length(leg);
            let left = (1.0 - t) * length;
            if distance <= left {
                let t = if length > 0.0 { t + distance / length } else { 1.0 };
                return Place { leg, t };
            }
            distance -= left;
            leg = self.next[leg];
            // Reaching a node's last point, the game's walk moves on to
            // the end of the next node's first leg without counting it.
            if let Some(h) = self.hop[leg] {
                leg = h;
            }
            t = 0.0;
        }
        Place { leg, t }
    }

    /// How far on along the course `to` is from `from`, when it is no
    /// more than `most` ft on (0x51d420).
    fn along(&self, from: Place, to: Place, most: f32) -> Option<f32> {
        if from.leg == to.leg && from.t <= to.t {
            return Some((to.t - from.t) * self.leg_length(from.leg));
        }
        let mut d = (1.0 - from.t) * self.leg_length(from.leg);
        let mut leg = self.next[from.leg];
        for _ in 0..self.points.len() {
            if d > most {
                return None;
            }
            if leg == to.leg {
                let d = d + to.t * self.leg_length(leg);
                return (d <= most).then_some(d);
            }
            d += self.leg_length(leg);
            leg = self.next[leg];
        }
        None
    }

    /// The places whose stretch of course `at` stands on (0x51c9c0): each
    /// pair of cross-sections in a row bounds a stretch, its sides from
    /// edge to edge and its ends the sections' lines through their centres
    /// (0x51c570), so the outside of a bend has no gaps between stretches.
    /// The place is along the centre line, clamped to the stretch.
    fn places(&self, at: Vec3) -> Vec<Place> {
        let p = flat(at);
        let mut found = Vec::new();
        for leg in 0..self.points.len() {
            let to = self.next[leg];
            if to == leg {
                continue;
            }
            let (a, b) = (self.points[leg], self.points[to]);
            let ([a0, a1], [b0, b1]) = (self.edges[leg], self.edges[to]);
            if !inside(p, &[a0, b0, b, b1, a1, a]) {
                continue;
            }
            let d = flat(b - a);
            let l2 = d.length_squared();
            let t = if l2 == 0.0 { 0.0 } else { ((p - flat(a)).dot(d) / l2).clamp(0.0, 1.0) };
            found.push(Place { leg, t });
        }
        found
    }

    /// The place under `probe` where the course runs most the way of
    /// `heading`.
    fn facing(&self, probe: Vec3, heading: Vec3) -> Option<Place> {
        self.places(probe)
            .into_iter()
            .max_by(|a, b| self.way(*a).dot(heading).total_cmp(&self.way(*b).dot(heading)))
    }

    /// The race tracker's step for one rider (0x4eb170, 0x51c9c0 with
    /// 100 ft ahead and 50 ft back, 0x578ac8 and 0x578acc): where the probe is on the course near the
    /// confirmed place, and the confirmed place moved on to it when it is
    /// ahead by under 100 ft. None when the probe is off the course.
    fn follow(&self, probe: Vec3, heading: Vec3, confirmed: &mut Option<Place>) -> Option<Place> {
        let found = self.places(probe);
        // The game starts every rider from the start line's place, so a
        // rider on the gate behind it aims down the course from the line.
        // (A race picked up part way round starts from where it is.)
        if confirmed.is_none() {
            // A gate slot can stand past the course's side (the eighth on
            // Nationals 1): a rider there still starts from the line, or
            // it never finds the course and rides off across the map.
            *confirmed = self.start.filter(|&s| {
                found.iter().any(|&p| {
                    self.along(s, p, 100.0).is_some() || self.along(p, s, 50.0).is_some()
                }) || (found.is_empty() && flat(probe - self.point(s)).length() < 100.0)
            });
        }
        let Some(c) = *confirmed else {
            // No start line on the course: where the course runs the way
            // the bike faces.
            let first = self.facing(probe, heading);
            *confirmed = first;
            return first;
        };
        let mut best: Option<(Place, f32)> = None;
        for p in found {
            let score = match (self.along(c, p, 100.0), self.along(p, c, 50.0)) {
                (Some(f), _) => f,
                (None, Some(b)) => -b,
                (None, None) => continue,
            };
            if best.is_none_or(|(_, s)| score > s) {
                best = Some((p, score));
            }
        }
        let (p, score) = best?;
        if score > 0.0 && score < 100.0 {
            *confirmed = Some(p);
        }
        Some(p)
    }

    /// How far on along the course `to` is from `from`, round the lap if
    /// it has to be; -1 when the course never gets there (0x517da0).
    fn distance(&self, from: Place, to: Place) -> f32 {
        self.along(from, to, f32::INFINITY).unwrap_or(-1.0)
    }

    /// The race order's place for `probe` (0x517340, 100 ft ahead of
    /// `from` and 50 ft behind): whether it is on the course near `from`,
    /// and the place, `from` itself when none is. Measured the game's way,
    /// a place just behind `from` is nearly a lap ahead of it, so one
    /// behind wins over one ahead.
    fn place_near(&self, probe: Vec3, from: Place) -> (bool, Place) {
        let (mut found, mut out, mut best) = (false, from, -RACE_BEHIND);
        // The game finds them in course order and tries them last first.
        for c in self.places(probe).into_iter().rev() {
            let (ahead, behind) = (self.distance(from, c), self.distance(c, from));
            if (0.0..=RACE_AHEAD).contains(&ahead) || (0.0..=RACE_BEHIND).contains(&behind) {
                found = true;
                if ahead > best || -behind > best {
                    out = c;
                    best = if ahead > best { ahead } else { -behind };
                }
            }
        }
        (found, out)
    }
}

fn flat(v: Vec3) -> Vec3 {
    Vec3::new(v.x, 0.0, v.z)
}

/// Whether `p` is inside the polygon `corners` on the ground (x, z), by
/// counting the sides a line from it crosses (0x51c570).
fn inside(p: Vec3, corners: &[Vec3]) -> bool {
    let mut odd = false;
    for (i, a) in corners.iter().enumerate() {
        let b = corners[(i + 1) % corners.len()];
        if (a.z <= p.z) != (b.z <= p.z) {
            let x = a.x + (p.z - a.z) * (b.x - a.x) / (b.z - a.z);
            if p.x < x {
                odd = !odd;
            }
        }
    }
    odd
}

/// A bike: the player's rides the game's full model, the computer riders'
/// the simpler one the game gives them.
#[derive(Debug, Clone)]
pub enum Bike {
    Player(Box<mm2_physics::Bike>),
    Computer(Box<Computer>),
    /// Played from a tape.
    Taped(Box<crate::replay::Taped>),
}

impl Bike {
    /// The model's origin, on the ground between the tyres.
    pub fn position(&self) -> Vec3 {
        match self {
            Bike::Player(b) => b.drawn_place().w_axis.truncate(),
            Bike::Computer(b) => match &b.wreck {
                Some(w) => w.drawn_place().w_axis.truncate(),
                None => b.rider.position,
            },
            Bike::Taped(b) => b.place().w_axis.truncate(),
        }
    }

    /// Along the bike, level.
    pub fn forward(&self) -> Vec3 {
        let f = match self {
            Bike::Player(b) => b.forward(),
            Bike::Computer(b) => match &b.wreck {
                Some(w) => w.forward(),
                None => b.rider.look,
            },
            Bike::Taped(b) => b.forward(),
        };
        Vec3::new(f.x, 0.0, f.z).normalize_or(Vec3::Z)
    }

    /// Speed along the bike, ft/s.
    pub fn speed(&self) -> f32 {
        match self {
            Bike::Player(b) => b.speed(),
            Bike::Computer(b) => match &b.wreck {
                Some(w) => w.speed(),
                None => b.rider.forward_speed(),
            },
            Bike::Taped(b) => b.velocity.dot(b.forward()),
        }
    }

    /// How fast the bike moves, ft/s, whichever way: the body's |velocity|
    /// (SoultreePhysicsBaseObject +0xbc), which the speedometer reads.
    pub fn linear_speed(&self) -> f32 {
        self.velocity().length()
    }

    /// How fast each drawn wheel turns, front then rear, rad/s; None for
    /// a wheel off the ground, as a crashed bike's are.
    pub fn wheel_rates(&self) -> [Option<f32>; 2] {
        match self {
            _ if self.crashed() => [None; 2],
            Bike::Player(b) => b.wheel_rates(),
            Bike::Computer(b) => b.rider.wheel_rates(),
            Bike::Taped(b) => {
                let rate = b.velocity.dot(b.forward()) / 1.16;
                [(!b.airborne).then_some(rate); 2]
            }
        }
    }

    pub fn airborne(&self) -> bool {
        match self {
            Bike::Player(b) => b.airborne,
            Bike::Computer(b) => match &b.wreck {
                Some(w) => w.airborne,
                None => b.rider.airborne,
            },
            Bike::Taped(b) => b.airborne,
        }
    }

    /// Whether the crash is a throw back off the world's edge (0xc).
    pub fn launched(&self) -> bool {
        matches!(self, Bike::Player(b) if matches!(b.crash, Some((mm2_physics::Crash::Edge, _))))
    }

    pub fn crashed(&self) -> bool {
        match self {
            Bike::Player(b) => b.crash.is_some(),
            Bike::Computer(b) => b.wreck.is_some() || b.thrown,
            Bike::Taped(b) => b.crashed,
        }
    }

    /// A crashed bike's phase through its lean motion (`BLeanR02`): its
    /// bars as they are, from 0.25 at full right lock through 0.5
    /// straight to 0.75 at full left (0x48fe50's crashed branch:
    /// `0.25 + (1 − angle / lock) × 0.25`, held to 0.25..0.75). A tape
    /// keeps the bars straight.
    pub fn crashed_bars(&self) -> f32 {
        let share = match self {
            Bike::Player(b) => b.bars_share(),
            // The computer's bars (f_504) read positive to the left.
            Bike::Computer(b) => -b.rider.steer,
            Bike::Taped(_) => 0.0,
        };
        ((1.0 - share) * 0.25 + 0.25).clamp(0.25, 0.75)
    }

    /// Whether a crashed bike's thrown rider touches something this step
    /// (the Wrecker's +0xb0), for the rider's grunts. The computer's
    /// riders have no thrown body; theirs touch while the bike is down.
    pub fn rider_touching(&self) -> bool {
        match self {
            Bike::Player(b) => b.wreck.as_ref().is_some_and(|w| w.touching),
            _ => self.crashed() && !self.airborne(),
        }
    }

    /// The thrown rider's velocity in a crash, ft/s (the player's only).
    pub fn rider_velocity(&self) -> Option<Vec3> {
        match self {
            Bike::Player(b) => b.wreck.as_ref().map(|w| w.velocity),
            _ => None,
        }
    }

    /// The thrown rider in a crash: where to draw them and their motion.
    pub fn wreck(&self) -> Option<(Mat4, &'static str)> {
        match self {
            Bike::Player(b) => Some((b.drawn_wreck()?, b.wreck.as_ref()?.motion)),
            Bike::Computer(b) => {
                let bike = b.wreck.as_ref()?;
                Some((bike.drawn_wreck()?, bike.wreck.as_ref()?.motion))
            }
            Bike::Taped(_) => None,
        }
    }

    /// The suspension frames' slide and swing (`mm2_physics::Bike::
    /// suspension_frames`) for a bike the shock physics runs; a computer
    /// rider's two-wheel model and a tape keep them at rest.
    pub fn suspension_frames(&self) -> (Vec3, f32) {
        match self {
            Bike::Player(b) => b.suspension_frames(),
            Bike::Computer(b) => b.wreck.as_ref().map_or((Vec3::ZERO, 0.0), |w| w.suspension_frames()),
            Bike::Taped(_) => (Vec3::ZERO, 0.0),
        }
    }

    /// Where the riding motion puts the rider's Wrecker probes, in the
    /// bike's model space (the player's original physics reads them).
    pub fn set_rider_probes(&mut self, points: Vec<glam::Vec3>, pelvis: glam::Mat4) {
        if let Bike::Player(b) = self {
            b.set_rider_probes(points, pelvis);
        }
    }

    /// The drawn "Bike" frame's turn in model space (cross-ups, tricks).
    pub fn set_pose_turn(&mut self, turn: glam::Quat) {
        if let Bike::Player(b) = self {
            b.set_pose_turn(turn);
        }
    }

    /// Where the thrown rider's motion puts the pelvis (model space) and
    /// the body parts' corners (the pelvis's space) now.
    pub fn set_wreck_pose(&mut self, pelvis: Mat4, points: Vec<glam::Vec3>, probes: Vec<glam::Vec3>) {
        let w = match self {
            Bike::Player(b) => b.wreck.as_mut(),
            Bike::Computer(b) => b.wreck.as_mut().and_then(|w| w.wreck.as_mut()),
            Bike::Taped(_) => None,
        };
        if let Some(w) = w {
            w.set_pose(pelvis, points);
            w.set_probes(probes);
        }
    }

    pub fn place(&self) -> Mat4 {
        match self {
            Bike::Player(b) => b.drawn_place(),
            Bike::Computer(b) => match &b.wreck {
                Some(w) => w.drawn_place(),
                None => b.drawn_place(),
            },
            Bike::Taped(b) => b.place(),
        }
    }

    /// How the model is turned from `place`: the player's bike crossed
    /// up in the air.
    pub fn drawn_turn(&self) -> glam::Quat {
        match self {
            Bike::Player(b) => b.drawn_turn(),
            Bike::Computer(_) | Bike::Taped(_) => glam::Quat::IDENTITY,
        }
    }

    /// What the rider's riding motions follow (0x48f390).
    pub fn rider_inputs(&self) -> crate::riding::Inputs {
        use mm2_physics::bike::PoseInputs;
        let level = |v: Vec3, f: Vec3| PoseInputs {
            rear_down: true,
            rear_speed: v.dot(f),
            ..Default::default()
        };
        // The game's bars (f_504) read positive to the left.
        match self {
            Bike::Player(b) => crate::riding::Inputs {
                fall: 0.0,
                steer: -b.rider.0,
                lean: b.rider.1,
                computer: false,
                bike: b.pose_inputs(),
            },
            Bike::Computer(b) => match &b.wreck {
                Some(w) => crate::riding::Inputs {
                    computer: true,
                    bike: w.pose_inputs(),
                    ..Default::default()
                },
                // In the air the computer's riders hold the cross-up
                // motions (CrosOv1–2) at their straight frame from the
                // first frame off the ground (the AI tape has rows 11–12
                // at phase 0 in 84% of its air frames; it drops them a few
                // frames before touching down, here they last). Their
                // tyres are never probed, so 0x48f390's clearance test
                // passes; it is held clear here.
                None => crate::riding::Inputs {
                    fall: 0.0,
                    steer: -b.drawn_bars().0,
                    lean: b.drawn_bars().1,
                    computer: true,
                    bike: PoseInputs {
                        airborne: b.rider.airborne,
                        rear_down: b.rider.down[1],
                        air_pose: b.rider.airborne.then_some(0.0),
                        depth: if b.rider.airborne { [-10.0; 2] } else { [0.0; 2] },
                        ..level(b.rider.velocity, b.rider.look)
                    },
                },
            },
            Bike::Taped(b) => crate::riding::Inputs {
                computer: true,
                bike: PoseInputs {
                    airborne: b.airborne,
                    ..level(b.velocity, b.forward())
                },
                ..Default::default()
            },
        }
    }

    /// What the race camera follows (`ride::Chase::follow`).
    /// The Clutch and Back Up keys, on the player's bike.
    pub fn hands(&mut self, clutch: bool, back_up: bool) {
        if let Bike::Player(b) = self {
            b.clutch = clutch;
            b.reverse = back_up;
        }
    }

    pub fn followed(&self) -> crate::ride::Followed {
        let place = self.place();
        let airborne = self.airborne();
        // The player's bike steps 50 times a second and is drawn between
        // steps; its heading and velocity are taken between steps too, as
        // the place is. The last step's would turn the views from the
        // rider's head in 50 jerks a second: juddery at full lock.
        let (forward, velocity, speed) = match self {
            Bike::Player(b) => {
                let f = place.z_axis.truncate();
                let v = b.drawn_velocity();
                (Vec3::new(f.x, 0.0, f.z).normalize_or(self.forward()), v, v.dot(f.normalize_or(Vec3::Z)))
            }
            _ => (self.forward(), self.velocity(), self.speed()),
        };
        crate::ride::Followed {
            position: place.w_axis.truncate(),
            forward,
            nose: place.z_axis.truncate().normalize_or(forward),
            up: place.y_axis.truncate().normalize_or(Vec3::Y),
            velocity,
            speed,
            crashed: self.crashed(),
            airborne,
            high: match self {
                Bike::Player(b) => b.rear_depth() < -2.0,
                _ => airborne,
            },
            rear_near: match self {
                Bike::Player(b) => b.rear_depth() > -0.5,
                _ => !airborne,
            },
            turn_rate: match self {
                Bike::Player(b) => Some(b.turn_rate),
                _ => None,
            },
            head: None,
            finished_alone: false,
            flipped: matches!(self, Bike::Player(b) if matches!(b.crash, Some((mm2_physics::bike::Crash::Flipped, _)))),
            wreck_bail: matches!(self, Bike::Player(b) if b.wreck.as_ref().is_some_and(|w| w.stage == mm2_physics::wreck::Stage::Bail)),
            wreck_down: match self {
                Bike::Player(b) => b.wreck.as_ref().is_none_or(|w| w.stage == mm2_physics::wreck::Stage::Down),
                _ => true,
            },
            thrown_back: self.launched(),
        }
    }

    pub fn velocity(&self) -> Vec3 {
        match self {
            Bike::Player(b) => b.velocity,
            Bike::Computer(b) => match &b.wreck {
                Some(w) => w.velocity,
                None => b.rider.velocity,
            },
            Bike::Taped(b) => b.velocity,
        }
    }

    /// Just put back (KrustyBike::IsSpawnProtected): for the first 3 s
    /// no bumping other bikes, and the player can't crash.
    fn protected(&self) -> bool {
        match self {
            Bike::Player(b) => b.spawn_guard > 0.0,
            Bike::Computer(c) => c.wreck.is_none() && c.rider.spawn_guard > 0.0,
            Bike::Taped(_) => false,
        }
    }

    /// The bike as the bike-to-bike bounce sees it, standing where it was
    /// last step at `was`; `None` while it is down or played from a tape.
    fn bump_state(&self, was: (Vec3, glam::Mat3)) -> Option<mm2_physics::bump::State> {
        use mm2_physics::bike::{COM, INERTIA, RIDER};
        let state = |origin: Vec3, axes: glam::Mat3, velocity, spin, weight: f32| {
            let mass = weight * 0.031_055_9;
            mm2_physics::bump::State {
                origin,
                axes,
                was,
                com: origin + axes * COM,
                velocity,
                spin,
                mass,
                inertia: INERTIA * mass / 12.0,
            }
        };
        match self {
            Bike::Player(b) if b.crash.is_none() => {
                let axes = b.rotation();
                let weight = b.spec.weight + RIDER;
                Some(state(
                    b.position - axes * COM,
                    axes,
                    b.velocity,
                    axes * b.spin,
                    weight,
                ))
            }
            Bike::Computer(b) if b.wreck.is_none() && !b.thrown => {
                let r = &b.rider;
                Some(state(r.position, r.axes(), r.velocity, r.spin, r.weight))
            }
            _ => None,
        }
    }

    /// Where the bump puts this bike's origin and axes now.
    fn stance(&self) -> Option<(Vec3, glam::Mat3)> {
        match self {
            Bike::Player(b) if b.crash.is_none() => {
                let axes = b.rotation();
                Some((b.position - axes * mm2_physics::bike::COM, axes))
            }
            Bike::Computer(b) if b.wreck.is_none() && !b.thrown => {
                Some((b.rider.position, b.rider.axes()))
            }
            _ => None,
        }
    }

    /// Takes a bump from another bike. The speed it leaves is the one
    /// the next frame's speed-loss check starts from (0x52bc20 sets
    /// `f_bc`, which becomes `f_b8`).
    fn bumped(&mut self, bump: &mm2_physics::bump::Bump) {
        match self {
            Bike::Player(b) => {
                let axes = b.rotation();
                b.spin += axes.transpose() * bump.spin;
            }
            Bike::Computer(b) => {
                b.rider.spin += bump.spin;
            }
            Bike::Taped(_) => {}
        }
        self.knock(bump.shift, bump.velocity, bump.landed_on);
        if let Bike::Computer(b) = self {
            b.rider.speed = b.rider.velocity.length();
        }
    }

    fn knock(&mut self, shift: Vec3, push: Vec3, crash: bool) {
        match self {
            Bike::Player(b) => b.knock(shift, push, crash),
            Bike::Computer(b) => match &mut b.wreck {
                Some(w) => w.knock(shift, push, crash),
                None => {
                    let r = &mut b.rider;
                    r.position += shift;
                    r.velocity += push;
                    r.front += push;
                    r.rear += push;
                    // Thrown off; the full model takes the bike on the
                    // next frame.
                    b.thrown |= crash;
                }
            },
            Bike::Taped(_) => {}
        }
    }

    /// Moves on by `dt`, part of a frame `frame` long that starts here
    /// when `first`: the player's bike steps once a frame, as the game's
    /// does, since above 50 fps its step is the frame's length.
    fn step(&mut self, ground: &TrackGround, controls: Controls, frame: f32, first: bool, fixed: bool) {
        match self {
            Bike::Player(b) => {
                if first {
                    b.fixed_step = fixed;
                    b.original = original_physics();
                    b.step(ground, controls, frame)
                }
            }
            Bike::Computer(_) => {}
            Bike::Taped(_) => {}
        }
    }
}

/// The computer riders' frame due after `dt` more seconds on `clock`: its
/// length (0 for none), the rest kept on the clock. A frame takes
/// `frame` and the rest waits for the next, so they come evenly; with
/// two or more owed (under half the frame rate, or a hitch) one frame
/// takes the lot. With `frame` 0 every update is a frame.
fn ai_due(clock: &mut f32, frame: f32, dt: f32) -> f32 {
    *clock += dt;
    if frame <= 0.0 || *clock >= frame * 2.0 {
        std::mem::take(clock)
    } else if *clock >= frame * 0.999 {
        *clock = (*clock - frame).max(0.0);
        frame
    } else {
        0.0
    }
}

/// How far through their last frame (`span` long) the computer riders are
/// drawn, 0 to 1, with `clock` since it: a steady `frame` behind. After a
/// frame that took the whole clock (a slow screen, under 36 fps, or a
/// hitch) the frame is longer than `frame`, and reading the clock as a
/// share of `frame` alone put the bikes back at its start: a jerk back
/// and on again every few frames at 30 fps. At the usual frame (`span` =
/// `frame`) it is just `clock / frame`.
fn ai_share(span: f32, frame: f32, clock: f32) -> f32 {
    if frame > 0.0 && span > 0.0 {
        ((span - frame + clock) / span).clamp(0.0, 1.0)
    } else {
        1.0
    }
}

/// The rider's riding motion and the bike's (0x48fe50 mixes them).
pub const RIDING: &str = "LeanR02";
pub const BIKE_RIDING: &str = "BLeanR02";

/// What one of a rider's two models plays: a motion from `start`,
/// faded in over `span` s, and the mix laid over it.
pub struct Play<'a> {
    pub name: &'a str,
    pub start: f32,
    pub span: f32,
    pub blend: Option<&'a [crate::riding::Mix]>,
}

impl Play<'_> {
    /// Sets it on `model`.
    pub fn on(&self, model: &mut crate::objects::AnimatedModel) {
        model.fade_to(self.name, self.start, self.span);
        if let Some(b) = self.blend {
            model.set_blend(b);
        }
    }
}

/// The bike's and the rider's motions at `time`: a trick's, a crash's
/// (`wreck`), or riding with `mixes`.
pub fn plays<'a>(
    trick: Option<(&'a TrickMotion, f32)>,
    wreck: Option<&'a str>,
    mixes: &'a (Vec<crate::riding::Mix>, Vec<crate::riding::Mix>),
    time: f32,
) -> [Play<'a>; 2] {
    let play = |name, start, span, blend| Play { name, start, span, blend };
    match (trick.filter(|_| wreck.is_none()), wreck) {
        (Some((trick, clock)), _) => {
            let start = time - clock;
            [play(trick.bike.as_str(), start, 0.0, None), play(trick.rider.as_str(), start, 0.0, None)]
        }
        (None, Some(motion)) => {
            // A bail starts at once (0x537890); a fall and the landing
            // after it fade in over 0.5 s (0x537980, 0x535d50).
            use mm2_physics::wreck::{FALLS, HITS};
            let span = if FALLS.contains(&motion) || HITS.contains(&motion) { 0.5 } else { 0.0 };
            [play(BIKE_RIDING, 0.0, 0.0, None), play(motion, time, span, None)]
        }
        // Riding: the turn and lean motions mixed by the steer, the
        // rider's weight and the speed (0x48fe50).
        (None, None) => [play(BIKE_RIDING, 0.0, 0.0, Some(&mixes.1)), play(RIDING, 0.0, 0.0, Some(&mixes.0))],
    }
}

/// The player's rider as the physics feels it, posed at each 0.02 s step
/// rather than each frame (live play): copies of the bike's and rider's
/// models and of the riding pose, stepped with the bike, so the probes
/// and the bike frame's turn the crash rules read don't change with the
/// frame rate. (The game poses its rider once a frame, at its 50 Hz
/// step.)
#[derive(Clone)]
pub struct Feel {
    pub bike: crate::objects::AnimatedModel,
    pub rider: crate::objects::AnimatedModel,
    /// The bike model's "Bike" frame.
    pub bike_frame: Option<usize>,
    /// Each probe's bone in the rider model and the point in its frame;
    /// the first is the Pelvis.
    pub probes: Vec<(usize, Vec3)>,
    pub pose: crate::riding::Pose,
}

impl Feel {
    /// Poses the models for the bike `b` at `time` and hands the bike
    /// the pose node's turn and the rider's probes, as `feel_riders` does
    /// each frame.
    fn feel(&mut self, b: &mut mm2_physics::Bike, trick: Option<(&TrickMotion, f32)>, taunt: Option<f32>, h: f32, time: f32) {
        if b.wreck.is_some() {
            return;
        }
        let inputs = crate::riding::Inputs {
            fall: 0.0,
            steer: -b.rider.0,
            lean: b.rider.1,
            computer: false,
            bike: b.pose_inputs(),
        };
        let mut mixes = self.pose.update(&inputs, h);
        if let Some(phase) = taunt {
            mixes = crate::riding::taunting(phase);
        }
        let place = if self.pose.crossed() { b.place() } else { b.place() * Mat4::from_quat(b.drawn_turn()) };
        let [bike, rider] = plays(trick, None, &mixes, time);
        bike.on(&mut self.bike);
        rider.on(&mut self.rider);
        self.bike.set_place(place);
        self.rider.set_place(place);
        if let Some(Some(m)) = self.bike_frame.map(|f| self.bike.frames_at(&[f], time)[0]) {
            let local = b.place().inverse() * m;
            let x = local.x_axis.truncate().normalize_or(Vec3::X);
            let z = x.cross(local.y_axis.truncate()).normalize_or(Vec3::Z);
            b.set_pose_turn(glam::Quat::from_mat3(&glam::Mat3::from_cols(x, z.cross(x), z)));
        }
        let bones: Vec<usize> = self.probes.iter().map(|p| p.0).collect();
        let posed = self.rider.frames_at(&bones, time);
        let to_model = place.inverse();
        let points: Option<Vec<Vec3>> = posed
            .iter()
            .zip(&self.probes)
            .map(|(m, (_, at))| m.map(|m| to_model.transform_point3(m.transform_point3(*at))))
            .collect();
        if let (Some(points), Some(Some(pelvis))) = (points, posed.first()) {
            b.set_rider_probes(points, to_model * *pelvis);
        }
    }
}

/// A computer rider's bike: the game's two-wheel model, and after a crash
/// the full model until the reset (0x414000 runs only uncrashed computer
/// riders; a crashed bike goes through Vehicle::Simulate like the
/// player's).
#[derive(Debug, Clone)]
pub struct Computer {
    pub rider: mm2_physics::computer::Rider,
    pub wreck: Option<Box<mm2_physics::Bike>>,
    /// Knocked off by another bike or a landing mid-trick, to crash on the
    /// next frame.
    thrown: bool,
    /// Where the model stood before its last frame, and how far through
    /// the next frame the screen is, 0 to 1: computer riders move in
    /// frames of [`AI_FRAME`] and are drawn between them.
    was: Option<(Vec3, glam::Quat)>,
    blend: f32,
    /// The bars and the rider's weight before its last frame, so the
    /// rider's riding motions move between frames as the bike does,
    /// rather than jumping at the computer's 36 frames a second on a
    /// faster screen.
    was_bars: (f32, f32),
}

impl Computer {
    fn place(&self) -> Mat4 {
        let r = &self.rider;
        crate::objects::orientation(r.look.into(), r.up.into(), Vec3::ONE, r.position.into())
    }

    /// The bars and the weight to pose the rider with between its frames.
    fn drawn_bars(&self) -> (f32, f32) {
        let now = (self.rider.steer, self.rider.lean);
        if self.was.is_none() {
            return now;
        }
        let (from, k) = (self.was_bars, self.blend);
        (from.0 + (now.0 - from.0) * k, from.1 + (now.1 - from.1) * k)
    }

    /// Where to draw the model between its frames.
    fn drawn_place(&self) -> Mat4 {
        let now = self.place();
        let Some((position, from)) = self.was else {
            return now;
        };
        if position.distance(self.rider.position) > 20.0 {
            return now;
        }
        let (_, to, at) = now.to_scale_rotation_translation();
        Mat4::from_rotation_translation(from.slerp(to, self.blend), position.lerp(at, self.blend))
    }

    /// Off the two-wheel model onto the full one, crashed (0x414000:
    /// crash reason 4, the Endo bail).
    fn crash(&mut self, ground: &TrackGround, spec: &Spec, reset_to: Option<(Vec3, Vec3)>) {
        AI_CRASHES.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        if std::env::var_os("MM2_CRASH_LOG").is_some() {
            let p = self.rider.position;
            eprintln!("crash at {:.0},{:.0},{:.0} speed {:.0}", p.x, p.y, p.z, self.rider.velocity.length());
        }
        let r = &self.rider;
        let mut bike = mm2_physics::Bike::with_spec(ground, r.position, r.look, spec.clone());
        let right = r.up.cross(r.look).normalize_or(Vec3::X);
        let up = r.look.cross(right);
        let axes = glam::Mat3::from_cols(right, up, r.look);
        bike.set_state(
            r.position + axes * mm2_physics::bike::COM,
            r.velocity,
            axes,
            r.spin,
            [0.0; 2],
        );
        bike.hull = HULL.get().cloned();
        if let Some(radii) = tyres() {
            bike.tyre_radii = radii;
        }
        bike.reset_to = reset_to;
        // The game's crash clock, run on the thrown rider's touches.
        bike.crash_time = mm2_physics::bike::GAME_CRASH_TIME;
        bike.touch_clock = true;
        bike.fall(mm2_physics::Crash::Impact);
        self.wreck = Some(Box::new(bike));
    }
}

/// The fork's Air steering (`--air-steer=N`, not the game's): how much
/// steering in the air bends the flight, as a share of the fork's own.
fn air_steer() -> f32 {
    crate::tweaks::get().air_steer as f32 / 100.0
}

/// The fork's Air braking (`--air-brake=N`, not the game's): how much
/// braking in the air shortens the flight, as a share of the fork's own.
fn air_brake() -> f32 {
    crate::tweaks::get().air_brake as f32 / 100.0
}

/// The game's `game` for `level` 0 to 2, scaled by what the difficulty
/// table's step on `row` stands for against what the game's own step does
/// (see [`mm2_settings::DIFFICULTY_STEPS`]): the game's own step leaves
/// the game's number untouched.
fn table(row: usize, level: usize, game: f32) -> f32 {
    let level = level.min(2);
    let set = mm2_settings::difficulty_value(row, crate::tweaks::get().difficulty[row][level]) as f32;
    let own = mm2_settings::difficulty_value(row, mm2_settings::DIFFICULTY[row][level]);
    game * set / own.max(1) as f32
}

/// The player's crash tolerance by level 0 to 2: the game's 1.15, 1.05
/// and 1.0 by difficulty (0x492950's K, +0x60c), as the table has it.
pub fn player_tolerance(level: usize) -> f32 {
    table(2, level, [1.15, 1.05, 1.0][level.min(2)])
}

/// The computer riders' engine power by level (the game's 1.1, 1.3, 1.5,
/// `computer::POWER`), as the table has it.
fn computer_power(level: usize) -> f32 {
    table(0, level, mm2_physics::computer::POWER[level.min(2)])
}

/// The computer riders' speed-loss tolerance (the game's
/// `computer::tolerance`), as the table has it.
fn computer_tolerance(level: usize, supercross: bool) -> f32 {
    table(1, level, mm2_physics::computer::tolerance(level, supercross))
}

/// `lanes` in order, each at least [`LANE_GAP`] from the last, moved to
/// fit within ±[`LANE_SPAN`] where they can and centred where they can't.
fn spaced_lanes(mut lanes: Vec<f32>) -> Vec<f32> {
    lanes.sort_by(f32::total_cmp);
    for i in 1..lanes.len() {
        lanes[i] = lanes[i].max(lanes[i - 1] + LANE_GAP);
    }
    if let (Some(&lo), Some(&hi)) = (lanes.first(), lanes.last()) {
        let shift = if hi - lo > 2.0 * LANE_SPAN {
            -(lo + hi) / 2.0
        } else {
            (LANE_SPAN - hi).min(0.0) + (-LANE_SPAN - lo).max(0.0)
        };
        lanes.iter_mut().for_each(|l| *l += shift);
    }
    lanes
}

/// A track's Practice spawn markers (the extra), kept as they change.
#[derive(Debug, Clone, Default)]
pub struct Spawns {
    /// The track's name they're kept under.
    pub key: String,
    pub list: Vec<mm2_settings::spawns::Spawn>,
    /// The ground's height under each, for drawing them.
    pub heights: Vec<f32>,
    /// The marker J went to last.
    next: usize,
}

impl Spawns {
    /// Where a track's markers are kept: beside the launcher's settings,
    /// or in a browser, the page's saves.
    fn file(key: &str) -> std::path::PathBuf {
        if cfg!(target_arch = "wasm32") {
            std::path::Path::new("/user/Spawns").join(format!("{key}.txt"))
        } else {
            mm2_settings::spawns::path(key)
        }
    }

    /// The track's kept markers.
    pub fn load(track: &std::path::Path, height: impl Fn(f32, f32) -> f32) -> Spawns {
        let key = mm2_settings::spawns::track_key(track);
        let list: Vec<_> = crate::fs::read_to_string(Self::file(&key)).map(|t| mm2_settings::spawns::parse(&t)).unwrap_or_default();
        let heights = list.iter().map(|m| height(m.x, m.z)).collect();
        let next = list.len().saturating_sub(1);
        Spawns { key, list, heights, next }
    }

    fn save(&self) {
        let f = Self::file(&self.key);
        let saved = match f.parent() {
            Some(dir) if !self.key.is_empty() => {
                crate::fs::create_dir_all(dir).and_then(|_| crate::fs::write(&f, mm2_settings::spawns::text(&self.list)))
            }
            _ => Ok(()),
        };
        if let Err(e) = saved {
            eprintln!("spawn markers: {e}");
        }
    }
}

/// How far a marker is from `at`, along the ground.
trait Distance {
    fn distance(&self, at: Vec3) -> f32;
}

impl Distance for mm2_settings::spawns::Spawn {
    fn distance(&self, at: Vec3) -> f32 {
        (self.x - at.x).hypot(self.z - at.z)
    }
}

/// One bike in the race.
#[derive(Debug, Clone)]
pub struct Racer {
    pub bike: Bike,
    /// The bike's animated object; its rider is the next one.
    pub object: usize,
    start: (Vec3, Vec3),
    /// The course point being ridden towards.
    target: usize,
    /// The course target at the player's last upright spot, moved on from
    /// spot to spot whatever the frame rate, for the crash restart place.
    upright_target: Option<usize>,
    /// Course points passed this lap.
    passed: usize,
    pub laps: u32,
    pub finished: Option<f32>,
    /// A computer rider's speed limit just now, ft/s (a Dakar stage's
    /// speed zone).
    speed_cap: Option<f32>,
    pub lap_times: Vec<f32>,
    /// How long each lap was spent off the course (the lap races' tracker
    /// only), and the time off it so far this lap: the lap leaderboards
    /// don't count a lap with much of it.
    pub lap_off: Vec<f32>,
    lap_off_now: f32,
    /// Where the bike rubbed another this frame, for its sparks (0x405fb0
    /// for type 100).
    pub spark: Option<Vec3>,
    /// What the rider asked of the bike last step (the engine sound
    /// follows the gas).
    pub controls: Controls,
    lap_start: f32,
    /// The fork's live lap timing.
    pub lap_gap: crate::lapgap::LapGap,
    /// Where the finish line probe was last step (race entry +0x28),
    /// none yet at the origin.
    probe: Vec3,
    /// How hard a computer rider pushes, around 1.
    skill: f32,
    /// The line a computer rider follows (the game's BikeAI path), and how
    /// far to the side of it the autopilot keeps.
    line: Option<mm2_physics::ai::Path>,
    lane: f32,
    /// Where a computer rider stood across the gate in a lap race, ft
    /// right of the course's middle, which it keeps off the start (see
    /// [`START_HOLD`]).
    gate_across: Option<f32>,
    /// The confirmed place on the course (race entry +0x44), whether the
    /// tracker found the bike on the course this frame (+0x78c), and how
    /// long it has been off it (+0x76c).
    place: Option<Place>,
    /// A computer rider's place on a Baja or Enduro course's line, which
    /// it follows toward the next gate (+0x44 in 0x415170).
    line_place: Option<Place>,
    /// Seconds a computer rider has pulled off after finishing a gate
    /// race (bike +0x80c).
    pull_off: f32,
    on_course: bool,
    off_course: f32,
    /// The rider's entry in the lap race's order (0x4e63e0).
    status: LapStatus,
    /// Where a computer rider with no course is heading (the quarries).
    wander: mm2_physics::ai::Wander,
    /// The game's race clock for this rider: crossings, best lap, splits
    /// and time behind the leader.
    pub timing: Timing,
    /// Where the bike was last step, for the gate crossings.
    last: Vec3,
    /// A computer rider's time since its last trick (bike +0x7dc).
    trick_wait: f32,
    /// Where the bike stood last step, its origin and axes, for the
    /// bikes' points to sweep against each other.
    stood: Option<(Vec3, glam::Mat3)>,
    /// The trick under way and the points this jump, and how long the
    /// trick's motion has played.
    pub stunt: Stunt,
    pub trick_clock: f32,
    /// A computer rider's hold left in its trick (0x415170's hold time),
    /// which keeps the motion at its hold frame as a held button would.
    ai_hold: f32,
    /// The rider looking round at another (action 9), and the phase
    /// through LookBack.
    pub taunt: Option<(crate::riding::Taunt, f32)>,
    /// In the air last step, and the trick buttons held last step.
    was_airborne: bool,
    held: [bool; 2],
    /// Stunt points scored this race (base × multiplier), and the most
    /// for one jump (`LargestSingleStuntPoints`).
    pub stunt_points: f32,
    pub best_stunt: f32,
    /// In a network race: jump scores this machine worked out for the
    /// rider and not yet sent (the game's type 10 packet), whether the
    /// machine that rides this racer sends its scores, and what this
    /// machine scored for it from its replayed bike before hearing one.
    pub unsent: Vec<f32>,
    pub scores_heard: bool,
    mirrored: f32,
    /// Repair, medical and stunt money units run up this race (bike
    /// +0x7ac, +0x7b0, +0x7b4), for the Pro Circuit payout.
    pub repair: f32,
    pub medical: f32,
    pub stunt_units: f32,
    /// Crashed last step, so each crash counts once.
    was_crashed: bool,
    /// What this rider drives in the bike's place (a monster truck), where
    /// it is now.
    pub carried: Option<Carried>,
    /// The computer drives a truck here.
    pub truck: bool,
    /// Which riders have been clear of the truck since it was set down (or
    /// since they got up again): only those are hit, so a truck set down
    /// among the riders at the start doesn't throw them off.
    truck_clear: Vec<bool>,
    /// How long a computer's truck has been stuck, and has left to back
    /// up, s, and how often it has backed up in the same place.
    stuck: (f32, f32, u32),
    /// On a Monster Truck Madness 2 track: where the rider was last getting
    /// on, and how long it hasn't, s.
    lost: (Vec3, f32),
    /// The riding pose, and the rider's and the bike's motions it mixes.
    pub pose: crate::riding::Pose,
    pub mixes: (Vec<crate::riding::Mix>, Vec<crate::riding::Mix>),
    /// With the Enhanced `ease` on, the riding pose as drawn: the same
    /// motions eased in and out of the turns, and their mixes (only the
    /// picture; `mixes` stay what the riding feels).
    pub eased: crate::riding::Eased,
    pub shown: Option<(Vec<crate::riding::Mix>, Vec<crate::riding::Mix>)>,
    /// How far each drawn wheel has turned, front and rear, rad, and how
    /// fast it turns, rad/s (tyre +0x278 over the step).
    pub wheels: [(f32, f32); 2],
}

impl Racer {
    fn new(
        ground: &TrackGround,
        object: usize,
        (position, direction): (Vec3, Vec3),
        skill: f32,
        player: Option<&Spec>,
    ) -> Self {
        Racer {
            bike: if let Some(spec) = player {
                let mut bike =
                    mm2_physics::Bike::with_spec(ground, position, direction, spec.clone());
                // The game's gyro defaults (the profile's options replace
                // them): the brake tips the nose down in the air, the gas
                // does nothing.
                bike.gas_gyro = false;
                bike.brake_gyro = true;
                // Held at the gate until it drops.
                bike.racing = false;
                bike.hull = HULL.get().cloned();
                bike.cross_up = CROSS_UP.get().cloned();
                if let Some(radii) = tyres() {
                    bike.tyre_radii = radii;
                }
                // Settled on the ground as the original places it.
                bike.original = original_physics();
                bike.settle(ground);
                // The launcher's Forgiving landings (not the game's).
                bike.forgiving_landings = crate::tweaks::get().forgiving_landings;
                // The Physics Studio's setup, where the race allows it.
                bike.tune = crate::studio::tune();
                // For checks against the original: six garage suspension
                // sliders, 0 to 1 (the race start puts the profile's on).
                if let Some(v) = std::env::var("MM2_SUSPENSION").ok().map(|s| {
                    s.split(',').filter_map(|x| x.trim().parse::<f32>().ok()).collect::<Vec<_>>()
                }) {
                    if let Ok(v) = <[f32; 6]>::try_from(v) {
                        bike.suspension = mm2_physics::bike::Suspension::from_garage(v);
                    }
                }
                Bike::Player(Box::new(bike))
            } else {
                // A lane of ±7 ft from the line (±3 in the Baja and
                // Enduro, set by the race), from the game's rand().
                let mut seed = (object as u32).wrapping_mul(2_654_435_761) ^ 0x5bd1_e995;
                seed = seed.wrapping_mul(1_103_515_245).wrapping_add(12345);
                let lane = ((seed >> 16) & 0x7fff) as f32 / 32768.0 * 14.0 - 7.0;
                let class = mm2_physics::computer::engine_class(250);
                Bike::Computer(Box::new(Computer {
                    rider: mm2_physics::computer::Rider::new(ground, position, direction, lane, class),
                    wreck: None,
                    thrown: false,
                    was: None,
                    was_bars: (0.0, 0.0),
                    blend: 1.0,
                }))
            },
            object,
            start: (position, direction),
            target: 0,
            upright_target: None,
            passed: 0,
            laps: 0,
            finished: None,
            speed_cap: None,
            lap_times: Vec::new(),
            lap_off: Vec::new(),
            lap_off_now: 0.0,
            spark: None,
            lap_gap: Default::default(),
            controls: Controls::default(),
            lap_start: 0.0,
            probe: Vec3::ZERO,
            skill,
            line: None,
            // Riders spread across the track by their start positions.
            lane: ((object as f32 * 0.618).fract() - 0.5) * 4.0,
            gate_across: None,
            wander: mm2_physics::ai::Wander::new(),
            place: None,
            line_place: None,
            pull_off: 0.0,
            on_course: true,
            off_course: 0.0,
            status: LapStatus::default(),
            timing: Timing::new(false),
            last: position,
            trick_wait: 0.0,
            stood: None,
            wheels: [(0.0, 0.0); 2],
            stunt: Stunt::default(),
            trick_clock: 0.0,
            ai_hold: 0.0,
            taunt: None,
            was_airborne: false,
            held: [false; 2],
            stunt_points: 0.0,
            best_stunt: 0.0,
            unsent: Vec::new(),
            scores_heard: false,
            mirrored: 0.0,
            repair: 0.0,
            medical: 0.0,
            stunt_units: 0.0,
            was_crashed: false,
            carried: None,
            truck: false,
            truck_clear: Vec::new(),
            stuck: (0.0, 0.0, 0),
            lost: (Vec3::ZERO, 0.0),
            pose: Default::default(),
            mixes: Default::default(),
            eased: Default::default(),
            shown: None,
        }
    }

    /// Tricks for the player's rider (KrustyBike 0x48fa00, 0x4967d0,
    /// 0x496fa0; `docs/physics.md` section 18): a trick button with the
    /// stick off centre starts one in the air, its motion runs its course,
    /// and a clean landing scores the jump. Returns the jump's base points
    /// and multiplier on a scoring landing.
    fn tricks(
        &mut self,
        controls: Controls,
        buttons: [bool; 2],
        motions: &[Option<TrickMotion>],
        dt: f32,
        ai: Option<(usize, f32)>,
    ) -> Option<(f32, f32)> {
        let air = self.bike.airborne();
        let landed = self.was_airborne && !air;
        self.was_airborne = air;
        let pressed = [buttons[0] && !self.held[0], buttons[1] && !self.held[1]];
        self.held = buttons;
        if self.bike.crashed() {
            // A crash loses the jump.
            self.stunt = Stunt::default();
            self.taunt = None;
            return None;
        }
        // The stick: the lean, or the gas and brake standing in for it.
        let lean = if controls.lean != 0.0 {
            controls.lean
        } else {
            controls.throttle - controls.brake
        };
        let dir = stunt::direction(lean, -controls.steer);
        if let Some((trick, hold)) = ai.filter(|_| air && !self.stunt.busy()) {
            // A computer rider's pick, with its hold time standing in for
            // a held button (0x415170).
            self.stunt.start(trick);
            self.stunt.held = hold;
            self.ai_hold = hold;
            self.trick_clock = 0.0;
        } else if air && !self.stunt.busy() && self.taunt.is_none() && (pressed[0] || pressed[1]) {
            if let Some(d) = dir {
                let trick = stunt::trick_for(buttons[0], d);
                if motions.get(trick).is_some_and(Option::is_some) {
                    self.stunt.start(trick);
                    self.trick_clock = 0.0;
                }
            }
        }
        if let Some(t) = self.stunt.trick {
            self.trick_clock += dt;
            let motion = motions.get(t).and_then(Option::as_ref);
            let frame = motion.map_or(0, |m| (self.trick_clock * m.fps) as i32);
            self.stunt.tick(dt, frame, buttons[0] || buttons[1], dir);
            let hold = match t {
                0..=15 => Some(stunt::HOLD_FRAME[t]),
                16 => Some(stunt::BAR_KNEEL_ALT_HOLD_FRAME),
                _ => None,
            };
            let at_hold = hold.is_some_and(|f| f < frame && frame < f + 3);
            if self.stunt.holding || (self.ai_hold > 0.0 && at_hold) {
                // A held trick stays at its hold frame (0x48fa00 keeps
                // the motion's clock while the button is down).
                self.ai_hold = (self.ai_hold - dt).max(0.0);
                self.trick_clock -= dt;
            }
            if self.stunt.trick != Some(t) {
                // Into the Alt: its motion starts afresh.
                self.trick_clock = 0.0;
            } else if motion.is_none_or(|m| frame >= m.frames) {
                self.stunt.finish();
            }
        }
        if !landed {
            return None;
        }
        if self.stunt.busy() || self.taunt.is_some() {
            self.taunt = None;
            // Landing in the middle of a trick throws the rider and the
            // trick scores nothing (KrustyBike 0x492650). The game picks
            // the bail from the tyres and speed; ours is the bike's crash.
            self.stunt = Stunt::default();
            self.bike.knock(Vec3::ZERO, Vec3::ZERO, true);
            return None;
        }
        if self.stunt.tricks == 0 {
            self.stunt = Stunt::default();
            return None;
        }
        let (base, m) = self.stunt.land();
        let score = base * m;
        if self.finished.is_some() {
            // After the flag a jump no longer counts (0x496e00).
            return None;
        }
        if self.scores_heard {
            // Another machine rides this racer and sends its scores
            // (`heard_stunt`): the bike seen here, a few packets behind,
            // can't tell its holds and tricks apart.
            return None;
        }
        self.stunt_points += score;
        self.best_stunt = self.best_stunt.max(score);
        if matches!(self.bike, Bike::Taped(_)) {
            self.mirrored += score;
        }
        if score > 0.0 {
            if self.unsent.len() >= 16 {
                self.unsent.remove(0);
            }
            self.unsent.push(score);
        }
        (base > 0.0).then_some((base, m))
    }

    /// A jump's score from the machine that rides this racer (the game's
    /// type 10 packet). The first one drops what this machine guessed
    /// from the replayed bike; from then on only the sent scores count.
    pub fn heard_stunt(&mut self, score: f32) {
        if !self.scores_heard {
            self.scores_heard = true;
            self.stunt_points = (self.stunt_points - self.mirrored).max(0.0);
            self.mirrored = 0.0;
        }
        self.stunt_points += score;
        self.best_stunt = self.best_stunt.max(score);
    }

    /// Taunting (0x48f230, 0x48fe50): with the key down in the air, well
    /// clear of the ground with the air pose on and no trick running, the
    /// rider looks round at the nearest rider, when it is not ahead.
    fn taunting(&mut self, places: &[Vec3], me: usize, key: bool, dt: f32) {
        let Bike::Player(b) = &self.bike else {
            return;
        };
        let at = self.bike.position();
        let forward = self.bike.forward();
        let angle = |t: usize| crate::riding::angle_to(at, forward, places[t]);
        if let Some((taunt, phase)) = &mut self.taunt {
            match taunt.update(dt, angle(taunt.target)) {
                Some(p) => *phase = p,
                None => self.taunt = None,
            }
            return;
        }
        let pose = b.pose_inputs();
        let clear = pose.depth.iter().all(|&d| d < TAUNT_CLEAR);
        if !key
            || !pose.airborne
            || !clear
            || pose.air_pose.is_none()
            || self.bike.crashed()
            || self.stunt.busy()
        {
            return;
        }
        let nearest = (0..places.len())
            .filter(|&t| t != me)
            .min_by(|&p, &q| at.distance(places[p]).total_cmp(&at.distance(places[q])));
        if let Some(t) = nearest {
            self.taunt = crate::riding::Taunt::start(t, angle(t)).map(|t| (t, 0.5));
        }
    }

    /// A computer rider's trick at this moment, if it tries one (the AI
    /// controller 0x415170): once its wait for the level is over, in the
    /// air and not in a trick, it judges the flight and, with the level's
    /// chance in the Stunt Quarry (every time elsewhere), fits a trick in.
    fn ai_trick(
        &mut self,
        ground: &TrackGround,
        level: usize,
        quarry: bool,
        seed: &mut u32,
        dt: f32,
    ) -> Option<(usize, f32)> {
        let level = level.min(2);
        // Only the quarry waits 25/15/5 s between tricks. The lap and gate
        // branches of 0x415170 compare the timer with the level's int
        // loaded as float bits (0x415199, 0x4162c2), a denormal, so there
        // the wait is a single frame.
        let wait = if quarry { table(3, level, stunt::AI_TRICK_WAIT[level]) } else { f32::from_bits(level as u32 + 1) };
        if self.trick_wait < wait {
            self.trick_wait += dt;
            return None;
        }
        if !self.bike.airborne() || self.stunt.busy() || self.bike.crashed() {
            return None;
        }
        let air = stunt::flight_time(ground, self.bike.position(), self.bike.velocity());
        // In a race the chance is 2% a frame (bike +0x15dc, 0x490c30). The
        // quarry's level chance is set too, but its wander branch reloads
        // race +0xa4 every frame, so there it is always that one. In a
        // race the difficulty table's crash row scales it too, so riders
        // that crash less also risk fewer tricks.
        let chance = if quarry {
            stunt::AI_TRICK_CHANCE[2]
        } else {
            table(1, level, stunt::AI_RACE_TRICK_CHANCE)
        };
        let pick = stunt::ai_trick(air, chance, || {
            *seed = seed.wrapping_mul(1_103_515_245).wrapping_add(12345);
            (*seed >> 8) as f32 / (1u32 << 24) as f32
        });
        if pick.is_some() {
            self.trick_wait = 0.0;
        }
        pick
    }

    /// The rider's and bike's motions for the trick under way, and how
    /// long they have played.
    pub fn trick_motion<'a>(
        &self,
        motions: &'a [Option<TrickMotion>],
    ) -> Option<(&'a TrickMotion, f32)> {
        let t = self.stunt.trick?;
        Some((motions.get(t)?.as_ref()?, self.trick_clock))
    }

    /// Puts a computer rider into a state read from a tape of the game:
    /// where it is, its velocity, along and up the bike and its spin. The
    /// tracker finds its place on the course afresh.
    pub fn set_computer(&mut self, position: Vec3, velocity: Vec3, look: Vec3, up: Vec3, spin: Vec3) {
        if let Bike::Computer(c) = &mut self.bike {
            let r = &mut c.rider;
            r.position = position;
            r.velocity = velocity;
            r.look = look;
            r.up = up;
            r.spin = spin;
            r.speed = velocity.length();
            r.last_speed = r.speed;
            r.reset_spin_axes();
            c.wreck = None;
            self.place = None;
        }
    }

    /// Puts a computer rider where a tape has it mid race, keeping its
    /// place on the course and its timing (dev checks).
    pub fn force_computer(&mut self, position: Vec3, velocity: Vec3, look: Vec3, up: Vec3, spin: Vec3) {
        if let Bike::Computer(c) = &mut self.bike {
            // The tape's place, not a wreck of this model's own.
            c.wreck = None;
            let r = &mut c.rider;
            r.position = position;
            r.velocity = velocity;
            r.look = look;
            r.up = up;
            r.spin = spin;
            r.speed = velocity.length();
            r.last_speed = r.speed;
            r.reset_spin_axes();
        }
    }

    /// The line a computer rider last planned (dev checks).
    pub fn line(&self) -> Option<&mm2_physics::ai::Path> {
        self.line.as_ref()
    }

    /// Whether the lap race's tracker found the rider on the course this
    /// step (+0x78c), and how long it has been off it (+0x76c).
    pub fn lap_on(&self) -> (bool, f32) {
        (self.status.on || self.status.placed.is_none(), self.status.off)
    }

    /// Whether the race tracker last found a computer rider on the course.
    pub fn on_course(&self) -> bool {
        self.on_course
    }

    /// Seconds off the course (+0x76c).
    pub fn off_course(&self) -> f32 {
        self.off_course
    }

    /// Off the course in a lap race: the confirmed place on it (race entry
    /// +0x44), where the Visual Cue points and the runway lights stand
    /// (0x48c0a0, 0x48b700), and the course's level way there.
    pub fn rejoin(&self, course: &Course) -> Option<(Vec3, Vec3)> {
        if self.on_course {
            return None;
        }
        let p = self.place?;
        Some((course.point(p), course.way(p)))
    }

    /// Seconds into the current lap, at race time `clock`.
    pub fn lap_time(&self, clock: f32) -> f32 {
        self.finished.unwrap_or(clock) - self.lap_start
    }

    pub fn best_lap(&self) -> Option<f32> {
        self.lap_times.iter().copied().reduce(f32::min)
    }

    /// How far round the race this rider is, for ranking: in a gate race,
    /// the gates passed and then the nearest to the next one.
    fn progress(&self, course: Option<&Course>, gates: &[race::Line]) -> f32 {
        if let Some(next) = gates.get(self.timing.gate) {
            let d = flat(next.centre - self.bike.position()).length();
            return self.timing.gates as f32 + 1.0 / (1.0 + d / 100.0);
        }
        let lap = course.map_or(1, |c| c.lap) as f32;
        self.laps as f32 + self.passed as f32 / lap
    }

    /// Passes the next gate when the bike goes through it (0x4ea750);
    /// past the last one a lap is done. A human rider's pass comes from
    /// the gate's box trigger (`f_735`, WaypointBox `f_7c0`), which counts
    /// a rider going through either way; the computer riders take the
    /// one-way line (0x47c5b0).
    fn pass_gates(&mut self, gates: &[race::Line], clock: f32, laps: u32, computer: bool) {
        let at = self.bike.position();
        let from = std::mem::replace(&mut self.last, at);
        if self.finished.is_some() {
            return;
        }
        let Some(&gate) = gates.get(self.timing.gate) else {
            return;
        };
        let gate = if computer {
            race::Line {
                half_width: gate.half_width * COMPUTER_GATE,
                ..gate
            }
        } else {
            gate
        };
        if !gate.crossed(from, at, computer) {
            return;
        }
        let before = self.timing.crossings;
        self.timing
            .pass_gate(gates.len(), laps, laps >= ENDLESS, false);
        if self.timing.crossings > before {
            self.laps += 1;
            self.passed = 0;
            self.lap_times.push(clock - self.lap_start);
            self.lap_gap.lap(clock - self.lap_start, clock);
            self.lap_off.push(std::mem::take(&mut self.lap_off_now));
            self.lap_start = clock;
            if self.laps >= laps {
                self.finished = Some(clock);
            }
        }
    }

    /// Steering, throttle and brake to follow the course.
    fn drive(&mut self, course: &Course) -> Controls {
        let speed = self.bike.speed().max(0.0);
        let look = 15.0 + speed * 0.4;
        let at = self.bike.position();
        // The line is laid from just behind the rider over the next few
        // course points, and laid again as the rider moves on. The game
        // lays up to 200 points, but our course points come from the
        // `.tdf`, whose stadium laps fold back alongside themselves; a short
        // line keeps the nearest point from jumping to a later stretch.
        let stale = self.line.as_ref().is_none_or(|l| l.segment >= 4);
        if stale {
            let count = LINE_POINTS.min(course.lap);
            let mut points = Vec::with_capacity(count);
            let mut i = course.previous(course.previous(self.target));
            for _ in 0..count {
                points.push(course.points[i]);
                i = course.next[i];
            }
            self.line = Some(mm2_physics::ai::Path::new(points, look));
        }
        let line = self.line.as_mut().unwrap();
        line.lookahead = look;
        let aim = line.direction(at, self.lane);
        let b = &self.bike;
        let far = course.ahead(at, self.target, look + 60.0) - flat(at);
        let forward = b.forward();
        let right = Vec3::new(forward.z, 0.0, -forward.x);
        let steer = (aim.dot(right) * 2.5).clamp(-1.0, 1.0);
        // Slow for the bend ahead.
        let bend = forward.angle_between(far.normalize_or(forward));
        let mut wanted = (110.0 * self.skill * (1.0 - bend / 1.6)).clamp(25.0, 110.0);
        // A Monster Truck Madness 2 track says how fast each place is
        // taken; its roads run along drops.
        if let Some(most) = course.speeds.get(self.target).copied().flatten().filter(|_| crate::mtm_tracks::on_one()) {
            wanted = wanted.min(most);
        }
        // Off the gas in the air, so the gyro leaves the bike level.
        let ground = !b.airborne();
        Controls {
            throttle: if ground && speed < wanted { 1.0 } else { 0.0 },
            brake: if ground && speed > wanted + 12.0 {
                1.0
            } else {
                0.0
            },
            steer,
            lean: 0.0,
        }
    }

    /// Drives a truck at a place of its game's (crate::party).
    fn head_for(&self, plan: crate::party::Plan, skill: f32) -> Controls {
        let b = &self.bike;
        let speed = b.speed();
        let to = flat(plan.aim - b.position());
        let far = to.length();
        let forward = flat(b.forward()).normalize_or(Vec3::Z);
        let right = Vec3::new(forward.z, 0.0, -forward.x);
        let way = to.normalize_or(forward);
        let angle = way.dot(right).atan2(way.dot(forward));
        // Slow enough to come round to it.
        let mut wanted = plan.speed * skill;
        if angle.abs() > 0.5 {
            wanted = wanted.min(if angle.abs() > 1.2 { 20.0 } else { 34.0 });
        }
        if plan.speed <= 0.0 || far < 2.0 {
            wanted = 0.0;
        }
        let ground = !b.airborne();
        Controls {
            throttle: if ground && speed < wanted { 1.0 } else { 0.0 },
            brake: if ground && speed > wanted + 10.0 || wanted == 0.0 && speed > 2.0 { 1.0 } else { 0.0 },
            steer: (angle * 1.8).clamp(-1.0, 1.0),
            lean: 0.0,
        }
    }

    /// A computer rider's line, speed limit and power for this frame (the
    /// AI controller 0x415170).
    ///
    /// * In a lap race the line is 100 points along the course from the
    ///   confirmed place, a tenth of a second's riding apart at the
    ///   present speed, 2 ft above the bike; off the course, one point
    ///   100 ft on. Once finished, the rider pulls off toward the nearer
    ///   side of the course at 40 ft/s.
    /// * In the Baja and Enduro it rides at the next gate: from 300 ft off
    ///   straight at it, nearer through a point a second's riding before
    ///   it and on through one a second after, at 40 ft/s when it is more
    ///   than 45° off the way the bike is going.
    /// * With neither (the quarries), it wanders.
    ///
    /// The limit is otherwise 1000 ft/s, flat out, until the jump planner
    /// lowers it; the look-ahead is a quarter of a second's riding.
    fn plan(
        &mut self,
        course: Option<&Course>,
        gates: &[race::Line],
        level: usize,
        scale: f32,
        seed: &mut u32,
        frame: f32,
    ) {
        let Bike::Computer(c) = &self.bike else {
            return;
        };
        let r = &c.rider;
        let (at, speed) = (r.position, r.speed);
        let mut power = computer_power(level);
        let mut limit: f32 = 1000.0;
        let mut lookahead = speed * 0.25;
        let raise = |p: Vec3| Vec3::new(p.x, at.y + 2.0, p.z);
        let mut widen = false;
        // Whether only obstacles within 10 ft count (bike +0x11b0). The
        // wander branch leaves it as it was.
        let mut near_only = r.near_only;
        let gate_near = |g: Vec3| {
            let (dx, dz) = (at.x - g.x, at.z - g.z);
            mm2_physics::ai::rough_sqrt(dx * dx + dz * dz) < speed
        };
        let points: Vec<Vec3> = if !gates.is_empty() && self.finished.is_some() {
            // Past the last gate: 40 ft off to the bike's right at 40 ft/s
            // for two seconds, then a stop. The game returns before it
            // sets the level's power, so the rider only slows.
            self.pull_off += frame;
            power = 0.0;
            lookahead = 0.0;
            limit = if self.pull_off < GATE_PULL_OFF { 40.0 } else { 0.0 };
            vec![Vec3::new(at.x + r.look.z * 40.0, 0.0, at.z - r.look.x * 40.0)]
        } else if let (Some(gate), Some(course)) = (gates.get(self.timing.gate), course) {
            // A Baja or Enduro course with its line: along the line from
            // the confirmed place toward the next gate's, ten seconds'
            // riding laid out a tenth at a time, while the place under the
            // bike is nearer the gate than that (and it becomes the
            // confirmed place); otherwise straight at the gate.
            let g = gate.centre;
            let far = |from: Place, to: Place| course.along(from, to, f32::MAX).unwrap_or(0.0);
            let target = course.nearest_place(g);
            let here = course.nearest_place(at);
            let mut kept = self.line_place.or(here);
            let (before, now) = match (kept, here, target) {
                (Some(k), Some(h), Some(t)) => (far(k, t), far(h, t)),
                _ => (0.0, 0.0),
            };
            if now > 0.0 && before > 0.0 && now < before {
                kept = here;
            }
            self.line_place = kept;
            near_only = gate_near(g);
            if near_only {
                let to = (g - at).normalize_or_zero();
                if to.dot(r.velocity.normalize_or_zero()) < 0.707_55 {
                    limit = 40.0;
                }
            }
            match kept {
                Some(k) if before > now => (0..100)
                    .map(|i| raise(course.point(course.walk(k, i as f32 * 0.1 * speed))))
                    .collect(),
                _ => vec![g],
            }
        } else if let Some(gate) = gates.get(self.timing.gate) {
            let g = gate.centre;
            let look = gate.forward;
            let off = flat(g - at).length();
            near_only = gate_near(g);
            if near_only {
                let to = (g - at).normalize_or_zero();
                let going = r.velocity.normalize_or_zero();
                if to.dot(going) < 0.707_55 {
                    limit = 40.0;
                }
            }
            if off >= 300.0 {
                vec![g]
            } else if (g - at).dot(look) >= 0.0 {
                vec![g - look * speed, g, g + look * speed]
            } else {
                vec![g + look * speed, g, g - look * speed]
            }
        } else if let Some(course) = course {
            widen = true;
            near_only = self.on_course;
            match self.place {
                None => vec![at + r.look * speed],
                Some(place) if self.finished.is_some() && self.on_course => {
                    // Off the course at 40 ft/s. The game meant to turn
                    // square to the course, toward the nearer edge, but
                    // builds the way from the course's z twice: (±z, 0, −z)
                    // (0x415170; both decompiles agree). Kept as it is.
                    limit = 40.0;
                    let mut way = course.way(place);
                    if way.dot(r.look) < 0.0 {
                        way = -way;
                    }
                    // How far the rider is to the course's right
                    // (z, 0, −x), from its own way: nearer the left edge
                    // when that is negative.
                    let own = course.way(place);
                    let across = (at - course.point(place)).dot(Vec3::new(own.z, 0.0, -own.x));
                    let x = if across < 0.0 { way.z } else { -way.z };
                    let dir = Vec3::new(x, 0.0, -way.z).normalize_or_zero();
                    vec![at + dir * 40.0]
                }
                Some(place) => {
                    if self.finished.is_some() {
                        // Finished and off the course: it stops.
                        limit = 0.0;
                    }
                    // A first-game track's corners are taken slower.
                    if let Some(most) = course.speed(place) {
                        limit = limit.min(most);
                    }
                    if self.on_course {
                        (0..100)
                            .map(|i| raise(course.point(course.walk(place, i as f32 * 0.1 * speed))))
                            .collect()
                    } else {
                        vec![raise(course.point(course.walk(place, 100.0)))]
                    }
                }
            }
        } else {
            power = 1.5;
            let target = self.wander.aim(at, scale, || {
                *seed = seed.wrapping_mul(1_103_515_245).wrapping_add(12345);
                (*seed >> 8) as f32 / (1u32 << 24) as f32
            });
            vec![target]
        };
        let mut path = mm2_physics::ai::Path::new(points, lookahead);
        path.limit = self.speed_cap.map_or(limit, |cap| limit.min(cap));
        path.power = power;
        path.widen = widen;
        self.line = Some(path);
        if let Bike::Computer(c) = &mut self.bike {
            c.rider.near_only = near_only;
        }
    }

    /// One frame of a computer rider: the controller's line, then the
    /// two-wheel model along it, or the full model while crashed.
    #[allow(clippy::too_many_arguments)]
    fn ride(
        &mut self,
        ground: &TrackGround,
        course: Option<&Course>,
        gates: &[race::Line],
        level: usize,
        supercross: bool,
        seed: &mut u32,
        air_lean: &mut f32,
        movers: &[mm2_physics::ai::Mover],
        spec: &Spec,
        frame: f32,
        since_drop: f32,
    ) {
        // Where it is on the course (0x4eb170, from 3.5 ft ahead). The
        // tracker follows a crashed bike too, so the rider is put back
        // where the wreck came to lie: the original's computer riders get
        // up a few feet from their wrecks, often 90 ft on from the crash.
        // The probe stands 3.5 ft along the bike's own look, up or down
        // the slope as it is (0x414000): the course place it finds is
        // where the next line is laid from.
        if let (Some(course), Bike::Computer(c)) = (course, &self.bike) {
            let (at, look) = (self.bike.position(), self.bike.forward());
            self.on_course = course.follow(at + c.rider.look * 3.5, look, &mut self.place).is_some();
            // Only the lap races' tracker counts the time off the course.
            self.off_course = if self.on_course || !gates.is_empty() { 0.0 } else { self.off_course + frame };
        }
        // A Baja or Enduro rider gets up where its wreck lies: the
        // original's gate-race courses have no width, so its tracker never
        // holds a place there. The Free Pack's have one, and a place left
        // behind where the rider strayed off a narrow course would put it
        // back thousands of feet down the trail.
        let reset_to = match (course, self.place) {
            (Some(course), Some(p)) if gates.is_empty() => Some((course.point(p), course.way(p))),
            _ => None,
        };
        self.plan(course, gates, level, ground.terrain.scale, seed, frame);
        let busy = self.stunt.busy();
        let Bike::Computer(c) = &mut self.bike else {
            return;
        };
        c.rider.air_pose = !busy;
        if let Some(w) = &mut c.wreck {
            w.reset_to = reset_to;
            w.step(ground, Controls::default(), frame);
            if w.crash.is_none() {
                // Put back on the course: on with the two-wheel model.
                let place = w.place();
                let (lane, class) = (c.rider.lane, c.rider.class);
                let at = place.w_axis.truncate();
                // In a Baja or Enduro the rider gets up where it lies,
                // facing the next gate (FindPlacement, events 1 and 5).
                let facing = gates
                    .get(self.timing.gate)
                    .map(|g| flat(g.centre - at))
                    .filter(|d| d.length_squared() > 1e-6)
                    .unwrap_or(place.z_axis.truncate());
                c.rider = mm2_physics::computer::Rider::new(ground, at, facing, lane, class);
                c.wreck = None;
                c.was = None;
            }
            return;
        }
        // Off the course too long: its controller puts it back on
        // (0x415170, 5 s).
        if self.off_course >= AI_OFF_COURSE_RESET {
            if let Some((at, way)) = reset_to {
                let (lane, class) = (c.rider.lane, c.rider.class);
                c.rider = mm2_physics::computer::Rider::new(ground, at - way * 3.5, way, lane, class);
                c.was = None;
            }
            self.off_course = 0.0;
        }
        let path = self.line.as_mut().expect("planned");
        c.rider.tolerance = computer_tolerance(level, supercross);
        if course.is_some_and(Course::first_game) {
            c.rider.tolerance *= FIRST_GAME_TOLERANCE;
        }
        if c.rider.hull.is_none() {
            c.rider.hull = HULL.get().cloned();
            c.rider.weight = spec.weight + mm2_physics::bike::RIDER;
        }
        let place = c.place();
        let (_, turn, at) = place.to_scale_rotation_translation();
        c.was = Some((at, turn));
        c.was_bars = (c.rider.steer, c.rider.lean);
        // Off the start, the line runs from the rider's place across the
        // gate into its own lane.
        let lane = c.rider.lane;
        if let (Some(from), Some(course), Some(on)) = (self.gate_across, course, self.place) {
            if since_drop < START_HOLD + START_EASE {
                let k = ((since_drop - START_HOLD) / START_EASE).clamp(0.0, 1.0);
                let k = k * k * (3.0 - 2.0 * k);
                let room = (course.half_width(on) - EDGE_ROOM).max(0.0);
                c.rider.lane = (from + (lane - from) * k).clamp(-room, room);
            }
        }
        let crash = c.rider.step(ground, path, frame, air_lean, !gates.is_empty(), movers);
        c.rider.lane = lane;
        if crash || std::mem::take(&mut c.thrown) {
            c.crash(ground, spec, reset_to);
        }
    }

    /// With no course to follow, as in the quarries, rides flat out at a
    /// point and picks another on reaching it (0x415170's last branch).
    fn roam(&mut self, scale: f32, seed: &mut u32) -> Controls {
        let at = self.bike.position();
        self.wander.aim(at, scale, || {
            *seed = seed.wrapping_mul(1_103_515_245).wrapping_add(12345);
            (*seed >> 8) as f32 / (1u32 << 24) as f32
        });
        let aim = self.wander.target;
        let forward = self.bike.forward();
        let right = Vec3::new(forward.z, 0.0, -forward.x);
        let steer = (flat(aim - at).normalize_or_zero().dot(right) * 2.5).clamp(-1.0, 1.0);
        let ground = !self.bike.airborne();
        Controls {
            throttle: if ground && self.bike.speed() < mm2_physics::ai::WANDER_SPEED {
                1.0
            } else {
                0.0
            },
            brake: 0.0,
            steer,
            lean: 0.0,
        }
    }

    /// The lap race's tracker picks up from where the rider stands. It
    /// starts everyone from the start line and looks 100 ft on, so a truck
    /// lined up further ahead was off the course until it was put back.
    fn placed_at(&mut self, course: &Course, at: Vec3, way: Vec3) {
        self.place = course.facing(at + way * 3.5, way).or(self.place);
        self.status.progress = self.place;
        self.status.placed = self.place;
        self.status.on = self.place.is_some();
        self.status.off = 0.0;
    }

    /// Moves the course target past points the bike has reached, and counts
    /// laps over the finish line.
    fn track(&mut self, course: &Course, clock: f32, laps: u32, gates: bool) {
        let p = flat(self.bike.position());
        for _ in 0..course.points.len() {
            let Some(next) = course.past(self.target, p) else { break };
            self.target = next;
            self.passed += 1;
            self.lap_gap.mark(self.target, clock - self.lap_start);
        }

        if gates {
            return;
        }
        // The game's probe, 3.5 ft ahead of the bike, crossing the finish
        // line one way (0x4eb170, 0x47c5b0). A line with no direction, as
        // custom tracks that hide the arch have, counts either way.
        let probe = self.bike.position() + self.bike.forward() * 3.5;
        let crossed = course.finish_line().crossed(self.probe, probe, true);
        self.probe = probe;
        // A lap counts once most of the course has gone by.
        if crossed && self.passed * 10 >= course.lap * 6 && self.finished.is_none() {
            self.laps += 1;
            self.passed = 0;
            self.lap_times.push(clock - self.lap_start);
            self.lap_gap.lap(clock - self.lap_start, clock);
            self.lap_off.push(std::mem::take(&mut self.lap_off_now));
            self.lap_start = clock;
            self.timing.cross_line(laps, laps >= ENDLESS);
            if self.laps >= laps {
                self.finished = Some(clock);
            }
        }
    }
}

/// A rider's entry in a lap race's order (the game's race status node,
/// 0x4e63e0): where it has got to round the lap, where the tracker
/// found it this frame, and how far that is from the finish.
#[derive(Debug, Clone, Default)]
struct LapStatus {
    /// How far round it has got (+0x44): moves on to where it is found
    /// when that is under 100 ft on.
    progress: Option<Place>,
    /// Where it was found this frame (+0x50), or `progress` when it
    /// wasn't.
    placed: Option<Place>,
    /// How far on it was found last (+0x60).
    step: f32,
    /// How far on round the lap the finish is (+0x68).
    to_finish: f32,
    /// One lap less while it stands just short of the finish with its
    /// progress already over it (+0x6c).
    lap_offset: i32,
    /// Laps already moved on past the finish.
    laps: u32,
    on: bool,
    off: f32,
}

/// What the player drives in the bike's place (a monster truck): the bike
/// goes along with it, so the race's laps, gates and places are the
/// truck's.
#[derive(Debug, Clone, Copy)]
pub struct Carried {
    /// The ground under its middle.
    pub at: Vec3,
    pub velocity: Vec3,
    /// Its right, up and forward.
    pub axes: glam::Mat3,
    pub airborne: bool,
    /// Half its width and half its length, ft.
    pub half: [f32; 2],
}

impl Carried {
    /// Whether `p` is within the truck, and which side of its middle.
    fn holds(&self, p: Vec3) -> Option<f32> {
        let v = self.axes.transpose() * (p - self.at);
        let inside = v.x.abs() < self.half[0] + 1.0 && v.z.abs() < self.half[1] + 2.5 && (-3.0..9.0).contains(&v.y);
        inside.then_some(if v.x < 0.0 { -1.0 } else { 1.0 })
    }
}

/// How fast, ft/s, a truck closes on a rider to knock them off.
const TRUCK_KNOCK: f32 = 10.0;
/// From one row of trucks at the start to the next, ft.
const TRUCK_ROW: f32 = 28.0;
/// How hard the computer drives its trucks at each level, 1 as it steers
/// the player's bike by itself.
const TRUCK_SKILL: [f32; 3] = [0.7, 0.82, 0.94];

pub struct Race {
    pub racers: Vec<Racer>,
    /// The lap race's order (the game's race status list, 0x4e5f40): kept
    /// from frame to frame, and only ever moved on by a rider getting
    /// ahead of another.
    lap_order: Vec<usize>,
    /// Which racer the player rides.
    pub player: usize,
    /// The computer rides for the player too.
    pub autopilot: bool,
    /// The camera keys held this frame.
    pub cam_keys: crate::ride::CamKeys,
    /// Where the watched rider's `Head` frame was last drawn, game
    /// coordinates: the Rider Cam's eye and the crash view's aim.
    pub cam_head: Option<Vec3>,
    /// Wreck Reset (Game page): a crash puts the player back on the
    /// course; off, where the bike came to rest (0x492cc0). Network races
    /// always reset.
    pub wreck_reset: bool,
    /// The fork's quick get-up (G, or a pad's Back); not in network races.
    pub quick_get_up: bool,
    /// The player rides the Physics Studio's changed physics: the race
    /// display says so.
    pub physics_modified: bool,
    /// Visual Cues (F4, profile +0x6a8, on in a new profile): the green
    /// arrow to where the player should head and, in a lap race, the
    /// runway lights back to the course (0x4e54c0).
    pub visual_cues: bool,
    /// Player Indicator (Game page): the sign over the player's own bike
    /// when there is anyone else in the race (0x418cd0's `youind.slt`).
    pub player_indicator: bool,
    /// The rider the camera watches, [ and ] or Page Up and Down
    /// (0x41ffd0); none, the player.
    pub watched: Option<usize>,
    /// The player's bike steps in whole 0.02 s steps (live play), not
    /// once a frame as the game does (the scripted comparison runs).
    pub fixed_step: bool,
    /// The player's input read at each of those steps (live play and
    /// `--live-steps` runs): set, it stands in for the frame's controls,
    /// so frame rate changes nothing. None, the frame's controls.
    pub input: Option<crate::input::StepInput>,
    /// The player's rider posed at each of those steps (see [`Feel`]);
    /// set by the viewer from its models.
    pub feel: Option<Feel>,
    /// The computer riders' frame, s: their controller and two-wheel
    /// model run once a frame, with rules per frame, so they ride as the
    /// original's did at its frame rate only at that rate. 0 runs them
    /// once each update (scripted runs, at a tape's own frames).
    pub ai_frame: f32,
    ai_clock: f32,
    /// How long the computer riders' last frame was, s: `ai_frame`, or
    /// more when a slow screen frame took the whole clock at once.
    ai_span: f32,
    pub course: Option<Course>,
    pub laps: u32,
    /// The checkpoint gates of a Baja or Enduro course; none in a lap race,
    /// where the finish line counts the laps.
    pub gates: Vec<race::Line>,
    /// Seconds since the start; the gate drops at `lead`.
    pub time: f32,
    /// Seconds from the start until the gate drops (race +0x15c).
    pub lead: f32,
    chase: Chase,
    /// The player's bike.
    spec: Spec,
    /// For the times given to computer riders the race finishes.
    seed: u32,
    /// The player's trick buttons (the game's buttons 6 and 7).
    pub buttons: [bool; 2],
    /// The player's Kahuna Dumpster and Taunting keys (actions 8, 9).
    pub actions: [bool; 2],
    /// The tricks' rider and bike motions, by trick (Alts from 16).
    pub tricks: Vec<Option<TrickMotion>>,
    /// The last jump the player scored: when (race time), its base points
    /// and multiplier, for the score that flies up from the bike.
    pub popup: Option<(f32, f32, f32)>,
    /// The Stunt Quarry: no laps, riders ranked by stunt points, and the
    /// session's length in minutes unless it has no end (practice).
    pub stunt_event: bool,
    /// The event's stunt prize money; none pays nothing.
    pub purse: Option<stunt::Purse>,
    /// Each racer's name from the menus; see `rider_name`.
    pub names: Vec<String>,
    pub minutes: Option<f32>,
    /// The computer riders' level, 0 to 2 (the game's 1 to 3).
    pub level: usize,
    /// A Supercross race: the computer riders take a little less (0x492950).
    pub supercross: bool,
    /// The racer that is a ghost race's ghost: played from a tape, nobody
    /// touches it and it takes no place.
    pub ghost: Option<usize>,
    /// A free roam session's empty places: nobody rides there just now,
    /// so they aren't drawn, touched or counted (see [`Race::away`]).
    pub empty: Vec<bool>,
    /// Practice or a ghost race: no flag girl or 30-second man.
    pub practice: bool,
    /// Practice spawn markers (an extra): this track's, when on.
    pub spawns: Option<Spawns>,
    /// The player was put on a spawn marker this session: no lap of it
    /// goes on the leaderboards or the track records.
    pub jumped: bool,
    /// The player stands on the podium as the sponsor's mascot (the Pro
    /// Circuit's advertising deal, 0x45eea9).
    pub mascot: bool,
    /// The flag girl at the finish line.
    pub flag_girl: crate::finish::FlagGirl,
    /// The podium once the race is over, and the clock when it went up.
    pub podium: Option<(crate::podium::Podium, f32)>,
    /// Who the podium shows, best first, when not the race's standings:
    /// a series' last race shows the series' top three (`0x45f610`).
    pub podium_order: Option<Vec<usize>>,
    /// The Dakar stage's rules, on one (an extra).
    pub dakar: Option<crate::dakar::Stage>,
    /// A monster truck game, in one (an extra).
    pub party: Option<crate::party::Party>,
    /// Moto-Tag's rules, in a tag game.
    pub tag: Option<crate::tag::Tag>,
    /// The computer riders' smoothed air lean, one for all of them
    /// (0x57dc10).
    air_lean: f32,
    /// Split screen (the fork's): the other players at this computer,
    /// each with a bike, input and camera of their own. The first player
    /// is the race's own fields (`player`, `chase` and the rest); see
    /// [`Race::swap_seat`].
    pub seats: Vec<Seat>,
}

/// Another player at this computer in a split-screen race: what the race
/// keeps for the player in its own fields, for this one.
#[derive(Clone)]
pub struct Seat {
    pub player: usize,
    pub chase: Chase,
    pub cam_keys: crate::ride::CamKeys,
    pub cam_head: Option<Vec3>,
    pub watched: Option<usize>,
    pub input: Option<crate::input::StepInput>,
    pub feel: Option<Feel>,
    pub buttons: [bool; 2],
    pub actions: [bool; 2],
    pub popup: Option<(f32, f32, f32)>,
    /// The frame's controls, when there is no step input.
    pub controls: Controls,
    /// The camera's eye and target, as last worked out.
    pub eye: (Vec3, Vec3),
}

/// One trick's motions: the rider's and the bike's, their rate and length.
#[derive(Debug, Clone, PartialEq)]
pub struct TrickMotion {
    pub rider: String,
    pub bike: String,
    pub fps: f32,
    pub frames: i32,
}

impl Race {
    /// The next camera view (Numpad 5), and its name.
    pub fn next_view(&mut self) -> String {
        self.chase.next_view()
    }

    /// The player's own cameras (`my_cams`): which one is on, the view
    /// as one, into one, and out of one to the Chase Cam.
    pub fn my_cam(&self) -> Option<usize> {
        self.chase.mine()
    }

    pub fn camera_shape(&self) -> crate::my_cams::Shape {
        self.chase.shape_now()
    }

    pub fn set_my_cam(&mut self, i: usize, shape: crate::my_cams::Shape) {
        self.chase.set_mine(i, shape);
    }

    pub fn leave_my_cam(&mut self) {
        self.chase.leave_mine();
    }

    /// The camera as it is, to go back to its view with `back_to_view`.
    pub fn camera(&self) -> crate::ride::Chase {
        self.chase
    }

    pub fn back_to_view(&mut self, was: &crate::ride::Chase) {
        self.chase.take_view(was);
    }

    /// The name of the view that is on.
    pub fn view_name(&self) -> String {
        self.chase.view_name()
    }

    /// F1: the Helmet Cam on or off; the view's name.
    pub fn toggle_helmet(&mut self) -> String {
        self.chase.toggle_helmet()
    }

    /// The camera is in the player's own eyes (Rider Cam or the Helmet
    /// Cam), so the player's sign is left out.
    pub fn first_person(&self) -> bool {
        self.watching() == self.player
            && self.chase.first_person()
            && !self.cam_keys.reverse
            && !self.racers[self.player].bike.crashed()
    }

    /// The player looks out of the real helmet cam (the enhanced
    /// drawing's `helmet`): only the rider's gloves are
    /// drawn, and the goggles frame the view.
    pub fn real_helmet(&self) -> bool {
        self.first_person() && self.chase.helmet && self.chase.real()
    }

    /// How far the real helmet cam's neck gives on a landing or a bump,
    /// ft (below 0 down): its own arms bend with it.
    pub fn helmet_sink(&self) -> f32 {
        self.chase.sink()
    }

    /// How far the view tilts about the way it looks, rad, as the
    /// drawing's camera takes it.
    pub fn camera_roll(&self) -> f32 {
        self.chase.roll()
    }

    /// Numpad *: the camera's place now becomes the User Cam.
    pub fn save_user_camera(&mut self) {
        self.chase.save_user();
    }

    /// Numpad 0: the camera freezes where it is, or goes back to its view.
    pub fn freeze_camera(&mut self) -> bool {
        self.chase.freeze()
    }

    /// Ctrl+F (the cut content extra): the camera held for a race that
    /// holds still, or let go.
    pub fn hold_camera(&mut self, on: bool) {
        self.chase.hold(on);
    }

    /// Ctrl+Q while held: the Numpad keys move the point looked at, or the
    /// eye. Whether they move the point now.
    pub fn flip_pin_move(&mut self) -> bool {
        self.chase.flip_pin_move()
    }

    /// While the race is held (0x41e0b0 with the game's +0x1c4 set): only
    /// the camera moves, round the bike where it stands.
    pub fn camera_only(&mut self, terrain: &mm2_formats::trn::Terrain, dt: f32) -> (Vec3, Vec3) {
        let watched = &self.racers[self.watching()];
        let me = crate::ride::Followed {
            head: self.cam_head,
            finished_alone: watched.finished.is_some() && self.net_players() <= 1,
            ..watched.bike.followed()
        };
        self.chase.follow(&me, self.cam_keys, terrain, dt)
    }

    /// Home and End: the view narrows or widens 3°.
    pub fn zoom(&mut self, by: f32) {
        self.chase.zoom(by);
    }

    /// The view's width, degrees across.
    pub fn fov(&self) -> f32 {
        self.chase.fov()
    }

    /// Physics runs in fixed steps, whatever the frame rate.
    const STEP: f32 = 1.0 / 120.0;

    /// Riders on `grid` (each an object and where it stands), facing
    /// `direction`.
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        ground: &TrackGround,
        grid: &[(usize, Vec3)],
        player: usize,
        direction: Vec3,
        def: Option<&TrackDef>,
        laps: u32,
        spec: Spec,
        gates: Vec<race::Line>,
    ) -> Option<Self> {
        if grid.is_empty() {
            return None;
        }
        let course = def.and_then(Course::new);
        let player = player.min(grid.len() - 1);
        let racers: Vec<Racer> = grid
            .iter()
            .enumerate()
            .map(|(i, &(object, at))| {
                let skill = 0.85 + 0.05 * i as f32;
                let me = (i == player).then_some(&spec);
                Racer::new(ground, object, (at, direction), skill, me)
            })
            .collect();
        let mut race = Race {
            lap_order: Vec::new(),
            chase: Chase::new(Vec3::ZERO, Vec3::Z),
            racers,
            player,
            autopilot: false,
            cam_keys: Default::default(),
            cam_head: None,
            wreck_reset: true,
            quick_get_up: crate::tweaks::get().quick_get_up,
            physics_modified: crate::studio::modified(),
            visual_cues: true,
            player_indicator: true,
            watched: None,
            fixed_step: true,
            input: None,
            feel: None,
            ai_frame: AI_FRAME,
            ai_clock: 0.0,
            ai_span: AI_FRAME,
            course,
            laps,
            gates,
            time: 0.0,
            lead: START_LEAD,
            spec,
            seed: 0x1234_5678,
            buttons: [false; 2],
            tricks: Vec::new(),
            actions: [false; 2],
            popup: None,
            stunt_event: false,
            purse: None,
            names: Vec::new(),
            minutes: None,
            level: 1,
            supercross: false,
            ghost: None,
            empty: Vec::new(),
            practice: false,
            spawns: None,
            jumped: false,
            mascot: false,
            flag_girl: Default::default(),
            podium: None,
            podium_order: None,
            dakar: None,
            party: None,
            tag: None,
            air_lean: 0.0,
            seats: Vec::new(),
        };
        race.restart(ground);
        Some(race)
    }

    pub fn restart(&mut self, ground: &TrackGround) {
        let humans: Vec<usize> = self.humans();
        for (i, r) in self.racers.iter_mut().enumerate() {
            let me = (humans.contains(&i) || r.truck).then_some(&self.spec);
            let old = std::mem::replace(r, Racer::new(ground, r.object, r.start, r.skill, me));
            // The rider's own settings stay.
            if let (Bike::Player(was), Bike::Player(b)) = (&old.bike, &mut r.bike) {
                b.gas_gyro = was.gas_gyro;
                b.brake_gyro = was.brake_gyro;
                b.sliders = was.sliders;
                b.drivetrain = was.drivetrain.fresh();
                b.fixed_step = was.fixed_step;
            }
            r.truck = old.truck;
            r.lane = if old.truck { old.lane } else { r.lane };
            r.timing = Timing::new(!self.gates.is_empty());
            r.lap_gap = old.lap_gap.restarted();
            if let Some(c) = &self.course {
                r.target = c.nearest(r.bike.position());
                r.upright_target = None;
                r.probe = Vec3::ZERO;
                // The computer's trucks line up on the course itself.
                if r.truck {
                    r.placed_at(c, r.start.0, r.start.1);
                }
            }
        }
        if let Some(d) = &mut self.dakar {
            d.restart();
        }
        if let Some(p) = &mut self.party {
            p.restart(ground);
            let first = p.first_points();
            self.racers.iter_mut().for_each(|r| r.stunt_points = first);
        }
        self.spread_lanes();
        self.lap_order.clear();
        self.time = 0.0;
        self.popup = None;
        let me = &self.racers[self.player].bike;
        self.chase = self.chase.restart(me.position(), me.forward());
        for seat in &mut self.seats {
            seat.popup = None;
            let me = &self.racers[seat.player].bike;
            seat.chase = seat.chase.restart(me.position(), me.forward());
        }
    }

    /// The racers ridden at this computer: the player, then the other
    /// seats' (split screen).
    pub fn humans(&self) -> Vec<usize> {
        std::iter::once(self.player).chain(self.seats.iter().map(|s| s.player)).collect()
    }

    /// Whether racer `i` is ridden at this computer.
    pub fn is_human(&self, i: usize) -> bool {
        i == self.player || self.seats.iter().any(|s| s.player == i)
    }

    /// Makes racer `i` another player's at this computer (split screen):
    /// on the player's bike, with a camera of its own.
    pub fn add_seat(&mut self, ground: &TrackGround, i: usize) {
        if i >= self.racers.len() || self.is_human(i) {
            return;
        }
        let r = &mut self.racers[i];
        let old = std::mem::replace(r, Racer::new(ground, r.object, r.start, r.skill, Some(&self.spec)));
        r.timing = old.timing;
        r.lap_gap = old.lap_gap;
        if let Some(c) = &self.course {
            r.target = c.nearest(r.bike.position());
        }
        // The first player's riding settings.
        if let Bike::Player(me) = &self.racers[self.player].bike {
            let (gas, brake, sliders, fixed) = (me.gas_gyro, me.brake_gyro, me.sliders, me.fixed_step);
            if let Bike::Player(b) = &mut self.racers[i].bike {
                b.gas_gyro = gas;
                b.brake_gyro = brake;
                b.sliders = sliders;
                b.fixed_step = fixed;
            }
        }
        let me = &self.racers[i].bike;
        self.seats.push(Seat {
            player: i,
            chase: Chase::new(Vec3::ZERO, Vec3::Z).restart(me.position(), me.forward()),
            cam_keys: Default::default(),
            cam_head: None,
            watched: None,
            input: None,
            // Made for this rider's own models when first wanted.
            feel: None,
            buttons: [false; 2],
            actions: [false; 2],
            popup: None,
            controls: Controls::default(),
            eye: (me.position(), me.position() + me.forward()),
        });
    }

    /// Swaps the race's player fields with seat `k`'s (from 1; 0 does
    /// nothing): between two swaps, everything the race does for "the
    /// player" (the camera, the quick get-up, the display) it does for
    /// that seat's player. Swap again to put them back.
    pub fn swap_seat(&mut self, k: usize) {
        let Some(seat) = k.checked_sub(1).and_then(|k| self.seats.get_mut(k)) else {
            return;
        };
        std::mem::swap(&mut self.player, &mut seat.player);
        std::mem::swap(&mut self.chase, &mut seat.chase);
        std::mem::swap(&mut self.cam_keys, &mut seat.cam_keys);
        std::mem::swap(&mut self.cam_head, &mut seat.cam_head);
        std::mem::swap(&mut self.watched, &mut seat.watched);
        std::mem::swap(&mut self.input, &mut seat.input);
        std::mem::swap(&mut self.feel, &mut seat.feel);
        std::mem::swap(&mut self.buttons, &mut seat.buttons);
        std::mem::swap(&mut self.actions, &mut seat.actions);
        std::mem::swap(&mut self.popup, &mut seat.popup);
    }

    /// The fork's quick get-up for the player: a crash ends now, as when
    /// its time runs out; upright (stuck, say), the bike is put back on the
    /// course where a crash would put it. Not before the gate drops nor
    /// once finished.
    pub fn get_back_on(&mut self, ground: &TrackGround) {
        if !self.quick_get_up || !self.gate_down() {
            return;
        }
        let r = &mut self.racers[self.player];
        if r.finished.is_some() {
            return;
        }
        let Bike::Player(b) = &mut r.bike else {
            return;
        };
        if b.crash.is_some() {
            b.get_up();
        } else if let Some((at, way)) = b.reset_to {
            b.reset(ground, at - way * 3.5, way);
        }
    }

    /// M in Practice with spawn markers on: a marker where the bike
    /// stands, facing its way; past the most, the oldest goes. What to
    /// say.
    pub fn drop_spawn(&mut self) -> Option<String> {
        let me = &self.racers[self.player].bike;
        let (at, way) = (me.position(), me.forward());
        let s = self.spawns.as_mut()?;
        if s.list.len() >= mm2_settings::spawns::MOST {
            s.list.remove(0);
            s.heights.remove(0);
        }
        s.list.push(mm2_settings::spawns::Spawn { x: at.x, z: at.z, heading: way.x.atan2(way.z) });
        s.heights.push(at.y);
        s.next = s.list.len() - 1;
        s.save();
        Some(format!("Marker {} dropped", s.list.len()))
    }

    /// Shift+M: takes away the marker nearest the bike.
    pub fn remove_spawn(&mut self) -> Option<String> {
        let at = self.racers[self.player].bike.position();
        let s = self.spawns.as_mut()?;
        let (i, _) = s
            .list
            .iter()
            .enumerate()
            .min_by(|a, b| a.1.distance(at).total_cmp(&b.1.distance(at)))?;
        s.list.remove(i);
        s.heights.remove(i);
        s.next = s.list.len().saturating_sub(1);
        s.save();
        Some(format!("Marker {} taken away", i + 1))
    }

    /// 1 to 9 (`Some(n)`, from 0) or J (`None`, the next one): the bike
    /// put on a spawn marker, at rest and facing its way. What to say.
    pub fn go_to_spawn(&mut self, ground: &TrackGround, n: Option<usize>) -> Option<String> {
        let s = self.spawns.as_mut()?;
        if s.list.is_empty() {
            return Some("No markers yet: M drops one".into());
        }
        let i = match n {
            Some(i) if i < s.list.len() => i,
            Some(_) => return None,
            None => (s.next + 1) % s.list.len(),
        };
        s.next = i;
        let m = s.list[i];
        let (at, way) = (Vec3::new(m.x, 0.0, m.z), Vec3::new(m.heading.sin(), 0.0, m.heading.cos()));
        let r = &mut self.racers[self.player];
        let Bike::Player(b) = &mut r.bike else {
            return None;
        };
        b.reset(ground, at, way);
        r.probe = Vec3::ZERO;
        if let Some(c) = &self.course {
            r.target = c.nearest(at);
            r.upright_target = None;
            r.place = c.facing(at + way * 3.5, way).or(r.place);
            // The lap race's tracker picks up from here too.
            if let Some(p) = r.place {
                r.status.progress = Some(p);
                r.status.placed = Some(p);
            }
        }
        r.off_course = 0.0;
        r.status.off = 0.0;
        self.jumped = true;
        self.chase = self.chase.restart(at, way);
        Some(format!("Marker {}", i + 1))
    }

    /// Where the race has put rider `i`'s bike when it isn't where the
    /// truck carrying it left it (the start, back on the course, a spawn
    /// marker), and its way: the truck goes there.
    pub fn truck_spot(&self, i: usize) -> Option<(Vec3, Vec3)> {
        let r = &self.racers[i];
        let (at, axes) = r.bike.stance()?;
        match &r.carried {
            Some(c) if at.distance(c.at) < 1.0 => None,
            _ => Some((at, axes.z_axis)),
        }
    }

    /// Rider `i`'s truck set down, or got into: the riders by it now
    /// aren't hit.
    pub fn truck_set_down(&mut self, i: usize, truck: Carried) {
        let n = self.racers.len();
        let r = &mut self.racers[i];
        r.carried = Some(truck);
        r.truck_clear = vec![false; n];
    }

    /// Whether another rider than `i` stands where its `truck` is.
    pub fn in_the_way(&self, i: usize, truck: &Carried) -> bool {
        (0..self.racers.len()).any(|j| j != i && !self.away(j) && Some(j) != self.ghost && truck.holds(self.racers[j].bike.position()).is_some())
    }

    /// Whether rider `i` is still held at the start.
    pub fn waiting(&self, i: usize) -> bool {
        !self.gate_down() || self.party.as_ref().is_some_and(|p| p.holds()) || self.dakar.as_ref().is_some_and(|d| d.held(i, self.clock()))
    }

    /// The trucks into the riders on bikes: knocked off at speed, else
    /// pushed aside.
    fn truck_contact(&mut self) {
        let n = self.racers.len();
        for t in 0..n {
            let Some(truck) = self.racers[t].carried else { continue };
            let mut clear = std::mem::take(&mut self.racers[t].truck_clear);
            clear.resize(n, false);
            for (i, clear) in clear.iter_mut().enumerate() {
                if i == t || self.away(i) || Some(i) == self.ghost || self.racers[i].carried.is_some() {
                    continue;
                }
                let bike = &mut self.racers[i].bike;
                let Some(side) = truck.holds(bike.position()) else {
                    *clear = !bike.protected();
                    continue;
                };
                if !*clear || bike.crashed() {
                    *clear = false;
                    continue;
                }
                let closing = truck.velocity - bike.velocity();
                let fast = closing.length() > TRUCK_KNOCK;
                let aside = truck.axes.x_axis * side;
                let push = if fast { closing * 0.7 + aside * 6.0 + Vec3::Y * 6.0 } else { aside * 3.0 };
                bike.knock(if fast { Vec3::ZERO } else { aside * 0.1 }, push, fast);
                *clear = !fast;
            }
            self.racers[t].truck_clear = clear;
        }
    }

    /// Lines the computer's trucks (`rivals`, by rider) up ahead of the
    /// player on the course, two or three abreast.
    pub fn line_up_trucks(&mut self, ground: &TrackGround, rivals: &[usize]) {
        let (from, way) = self.racers[self.player].start;
        let begin = self.course.as_ref().and_then(|c| c.facing(from + way * 3.5, way));
        let mut spots = Vec::new();
        let mut row = 1;
        while spots.len() < rivals.len() {
            let on = row as f32 * TRUCK_ROW;
            let (mid, way, wide) = match (&self.course, begin) {
                (Some(c), Some(p)) => {
                    let p = c.walk(p, on);
                    (c.point(p), c.way(p), c.half_width(p))
                }
                _ => (from + way * on, way, 40.0),
            };
            let right = Vec3::new(way.z, 0.0, -way.x).normalize_or(Vec3::X);
            let lanes: &[f32] = if wide >= 19.0 { &[-13.5, 0.0, 13.5] } else { &[-7.5, 7.5] };
            let high = crate::mtm_tracks::course_height(mid.x, mid.z);
            for x in lanes {
                let at = mid + right * *x;
                let y = match high {
                    Some(_) => mm2_physics::Ground::stand(ground, at.x, at.z),
                    None => crate::ride::ground(ground.terrain, at.x, at.z),
                };
                // Not down the canyon a Monster Truck Madness 2 lap leaps.
                if high.is_none_or(|h| (y - h).abs() < 8.0) || row > 40 {
                    spots.push((Vec3::new(at.x, y, at.z), way, *x));
                }
            }
            row += 1;
        }
        for (k, (&i, (at, way, lane))) in rivals.iter().zip(spots).enumerate() {
            let skill = TRUCK_SKILL[self.level.min(2)] + (k * 7 % 5) as f32 * 0.02;
            let old = &self.racers[i];
            let mut r = Racer::new(ground, old.object, (at, way), skill, Some(&self.spec));
            (r.timing, r.lap_gap) = (old.timing.clone(), old.lap_gap.clone());
            (r.truck, r.lane) = (true, lane * 0.6);
            if let Some(c) = &self.course {
                r.target = c.nearest(at);
                r.placed_at(c, at, way);
            }
            self.racers[i] = r;
        }
        self.lap_order.clear();
    }

    /// How the computer drives rider `i`'s truck this frame: along the
    /// course (or wherever it wanders with none), round the trucks ahead,
    /// and backing out of what it is stuck on.
    pub fn drive_rival(&mut self, i: usize, ground: &TrackGround, dt: f32) -> (Controls, crate::mtm_trucks::Hands) {
        let plan = self.party.as_ref().and_then(|p| p.plan(i));
        let off_course = self.party.as_ref().is_some_and(|p| p.off_course());
        let begun = !self.waiting(i);
        let r = &mut self.racers[i];
        let mut c = match &self.course {
            _ if off_course => plan.map_or(Controls::default(), |p| r.head_for(p, TRUCK_SKILL[self.level.min(2)])),
            Some(course) => r.drive(course),
            None => r.roam(ground.terrain.scale, &mut self.seed),
        };
        let speed = r.bike.speed();
        if r.finished.is_some() {
            c = Controls { brake: if speed > 3.0 { 1.0 } else { 0.0 }, steer: c.steer, ..Controls::default() };
        } else if let Some(me) = self.racers[i].carried {
            for (j, o) in self.racers.iter().enumerate() {
                let Some(them) = o.carried.filter(|_| j != i) else { continue };
                let v = me.axes.transpose() * (them.at - me.at);
                let closing = (me.velocity - them.velocity).dot(me.axes.z_axis);
                // (In a game off the course they mean to hit each other.)
                if !off_course && (0.0..55.0).contains(&v.z) && v.x.abs() < 12.0 && closing > 0.0 {
                    c.steer -= if v.x < 0.0 { -0.5 } else { 0.5 };
                    if v.z < 24.0 && v.x.abs() < 8.0 && closing > 6.0 {
                        c.throttle = 0.0;
                    }
                }
            }
            let r = &mut self.racers[i];
            let (still, back, times) = &mut r.stuck;
            if speed > 20.0 {
                *times = 0;
            }
            if *back > 0.0 {
                *back -= dt;
                c = Controls { brake: 1.0, steer: -c.steer, ..Controls::default() };
            } else if speed.abs() < 4.0 && plan.is_none_or(|p| p.speed > 5.0) && begun {
                *still += dt;
                if *still > 2.0 {
                    (*still, *back) = (0.0, 1.5);
                    *times += 1;
                }
            } else {
                *still = 0.0;
            }
            // Nothing for it: back on the course.
            if *times > 2 {
                r.stuck = (0.0, 0.0, 0);
                let free = self.party.as_ref().filter(|_| off_course).map(|p| p.free_spot(r.bike.position()));
                let place = free.unwrap_or_else(|| self.course.as_ref().and_then(|c| r.place.map(|p| c.walk(p, 30.0)).or_else(|| c.nearest_place(r.bike.position())).map(|p| (c.point(p), c.way(p)))));
                if let (Some((at, way)), Bike::Player(b)) = (place, &mut r.bike) {
                    b.reset(ground, at, way);
                }
            }
        }
        let hands = crate::mtm_trucks::Hands { stick: Some(c.steer.clamp(-0.99, 0.99)), ..Default::default() };
        (c, hands)
    }

    /// Puts riders back on a Monster Truck Madness 2 track's course: any
    /// that fell off a bridge or a cliff road and are far under it, and
    /// the computer's that no longer get anywhere.
    fn bring_back(&mut self, ground: &TrackGround, step: f32) {
        const FALLEN: f32 = 25.0;
        const GOT_ON: f32 = 15.0;
        let Some(course) = self.course.as_ref().filter(|_| crate::mtm_tracks::on_one()) else { return };
        let humans = self.humans();
        for (i, r) in self.racers.iter_mut().enumerate() {
            let at = r.bike.position();
            let fallen = crate::mtm_tracks::course_height(at.x, at.z).is_some_and(|h| at.y < h - FALLEN);
            let on = !fallen && (humans.contains(&i) || flat(at - r.lost.0).length() > GOT_ON);
            if on || Some(i) == self.ghost || r.finished.is_some() || r.bike.crashed() {
                r.lost = (at, 0.0);
                continue;
            }
            r.lost.1 += step;
            let wait = if fallen { AI_OFF_COURSE_RESET } else { 2.0 * AI_OFF_COURSE_RESET };
            if r.lost.1 < wait {
                continue;
            }
            r.lost = (at, 0.0);
            (r.off_course, r.status.off) = (0.0, 0.0);
            let Some(p) = r.place.map(|p| if fallen { p } else { course.walk(p, 30.0) }).or_else(|| course.nearest_place(at)) else { continue };
            // On past a canyon the course leaps over: down there is no way out.
            let ahead = (0..60).map(|k| course.walk(p, k as f32 * 15.0));
            let p = ahead.into_iter().find(|&p| {
                let at = course.point(p);
                crate::mtm_tracks::course_height(at.x, at.z).is_none_or(|h| mm2_physics::Ground::stand(ground, at.x, at.z) > h - 8.0)
            });
            let Some(p) = p else { continue };
            let (at, way) = (course.point(p), course.way(p));
            match &mut r.bike {
                Bike::Player(b) => b.reset(ground, at, way),
                Bike::Computer(c) => {
                    c.rider = mm2_physics::computer::Rider::new(ground, at, way, c.rider.lane, c.rider.class);
                    c.was = None;
                }
                Bike::Taped(_) => {}
            }
        }
    }

    pub fn gate_down(&self) -> bool {
        self.time >= self.lead
    }

    /// Seconds since the gate dropped.
    pub fn clock(&self) -> f32 {
        (self.time - self.lead).max(0.0)
    }

    /// Advances by `dt` seconds with the player's `controls`, and returns
    /// the chase camera's eye and target in game coordinates.
    pub fn update(&mut self, ground: &TrackGround, controls: Controls, dt: f32) -> (Vec3, Vec3) {
        // The computer riders' frame, when one is due.
        // A frame takes `ai_frame` and the rest is kept for the next, so
        // the frames come evenly and the drawing between them (by the time
        // since the last) moves the bikes on evenly: taking the whole of
        // the clock made the bikes jump on and stall in turn at 60 fps.
        // Under half the frame rate, one frame takes the lot.
        let ai_dt = ai_due(&mut self.ai_clock, self.ai_frame, dt);
        if ai_dt > 0.0 {
            self.ai_span = ai_dt;
        }
        let mut left = dt;
        let frame_start = self.time;
        // No tricks at a truck's wheel.
        if self.racers[self.player].carried.is_some() {
            (self.buttons, self.actions) = ([false; 2], [false; 2]);
        }
        for r in &mut self.racers {
            r.spark = None;
        }
        while left > 0.0 {
            let first = left == dt;
            let step = left.min(Self::STEP);
            self.time += step;
            let racing = self.gate_down();
            let clock = self.clock();
            let mut places: Vec<Vec3> = (0..self.racers.len())
                .map(|i| if self.away(i) { Vec3::splat(1.0e7) } else { self.racers[i].bike.position() })
                .collect();
            let mut going: Vec<Vec3> = self.racers.iter().map(|r| r.bike.velocity()).collect();
            // Each bike's riding shell where it stands, for the computer
            // riders' wheel probes: a bike already stepped this frame
            // stands where it went (its collision object follows it at the
            // end of its own step).
            let hull = HULL.get().cloned();
            let shell = |r: &Racer| -> Option<mm2_physics::collision::Solid> {
                let body = hull.as_ref()?.riding_shell.as_ref()?;
                let (at, axes) = r.bike.stance()?;
                Some(mm2_physics::collision::Solid::new(body, axes, at))
            };
            let mut shells: Vec<Option<mm2_physics::collision::Solid>> =
                (0..self.racers.len()).map(|i| if self.away(i) || self.racers[i].carried.is_some() { None } else { shell(&self.racers[i]) }).collect();
            let humans = self.humans();
            let watching: Vec<Vec3> = humans.iter().map(|&h| self.racers[h].bike.position()).collect();
            if let Some(d) = &self.dakar {
                for (i, r) in self.racers.iter_mut().enumerate() {
                    r.speed_cap = d.slowed(i).map(|kmh| kmh / 1.097_28 - 3.0);
                }
            }
            for (i, r) in self.racers.iter_mut().enumerate() {
                // In a Dakar stage each rider has a start of their own.
                let racing = racing && !self.dakar.as_ref().is_some_and(|d| d.held(i, clock));
                // Another player at this computer (split screen), and
                // which seat.
                let seat = self.seats.iter().position(|s| s.player == i);
                let computer = !humans.contains(&i) || (i == self.player && self.autopilot);
                let ai = matches!(r.bike, Bike::Computer(_));
                // A crashed computer rider is on the full model, which
                // steps in whole 0.02 s steps like the player's, each
                // frame.
                let wrecked = match &mut r.bike {
                    Bike::Computer(c) => c
                        .wreck
                        .as_mut()
                        .map(|w| w.fixed_step = self.fixed_step)
                        .is_some(),
                    _ => false,
                };
                // The controller tries its trick before the model steps
                // (0x414000 → 0x415170), on the frame's starting state.
                let pick = if !humans.contains(&i) && !r.truck && first && racing && ai_dt > 0.0 {
                    r.ai_trick(ground, self.level, self.stunt_event, &mut self.seed, ai_dt)
                } else {
                    None
                };
                if ai && first && racing && (ai_dt > 0.0 || wrecked) {
                    if let Bike::Computer(c) = &mut r.bike {
                        c.rider.others = (0..shells.len()).filter(|&j| j != i).filter_map(|j| shells[j].clone()).collect();
                    }
                    // The other bikes, where they are and how fast they
                    // go, for the obstacle scan.
                    let movers: Vec<mm2_physics::ai::Mover> = (0..places.len())
                        .filter(|&j| j != i)
                        .map(|j| mm2_physics::ai::Mover {
                            at: places[j],
                            velocity: going[j],
                        })
                        .collect();
                    r.ride(
                        ground,
                        self.course.as_ref(),
                        &self.gates,
                        self.level,
                        self.supercross,
                        &mut self.seed,
                        &mut self.air_lean,
                        &movers,
                        &self.spec,
                        if wrecked { dt } else { ai_dt },
                        self.time - self.lead,
                    );
                    // The bikes after it see where it went this frame: the
                    // game steps them one after another.
                    if places[i].x < 1.0e6 {
                        places[i] = r.bike.position();
                        going[i] = r.bike.velocity();
                    }
                }
                let mut c = match (&self.course, computer) {
                    _ if ai => match &r.bike {
                        Bike::Computer(b) => Controls {
                            throttle: b.rider.gas as u8 as f32,
                            brake: b.rider.brake as u8 as f32,
                            steer: b.rider.steer,
                            lean: b.rider.lean,
                        },
                        _ => Controls::default(),
                    },
                    _ if r.truck => Controls::default(),
                    (Some(course), true) => r.drive(course),
                    (None, true) => r.roam(ground.terrain.scale, &mut self.seed),
                    (_, false) => match seat {
                        Some(k) => self.seats[k].controls,
                        None => controls,
                    },
                };
                if let Bike::Player(b) = &mut r.bike {
                    // The game holds the player's bike itself, engine running.
                    b.racing = racing;
                    b.crash_tolerance = player_tolerance(self.level);
                    b.air_steer = air_steer();
                    b.air_brake = air_brake();
                } else if !racing {
                    c = Controls::default();
                }
                if r.finished.is_some() && computer && !ai {
                    // Coasting after the flag.
                    c = Controls::default();
                }
                r.controls = c;
                let busy = r.stunt.busy() || r.taunt.is_some();
                if let Bike::Player(b) = &mut r.bike {
                    b.stunting = busy;
                }
                let trick = r.trick_motion(&self.tricks);
                let taunt = r.taunt.map(|(_, p)| p);
                let (input, feel) = match seat {
                    Some(k) => {
                        let s = &mut self.seats[k];
                        (&mut s.input, &mut s.feel)
                    }
                    None => (&mut self.input, &mut self.feel),
                };
                let carried = r.carried;
                match (&mut r.bike, input) {
                    (Bike::Player(b), _) if carried.is_some() => {
                        if let (true, Some(t)) = (first, carried) {
                            b.carry(t.at, t.velocity, t.axes, t.airborne);
                        }
                    }
                    (Bike::Player(b), Some(input)) if !computer && self.fixed_step => {
                        if first {
                            b.fixed_step = true;
                            b.original = original_physics();
                            // The whole frame's steps at once, as
                            // `Bike::step` does, each with its own input
                            // and the rider posed for it.
                            let start = frame_start;
                            // The crash restart place from the last upright
                            // spot before each step, not once a frame, so a
                            // crash late in a frame of several steps comes
                            // back to the same place at any frame rate.
                            let spot = self.course.as_ref().filter(|_| self.gates.is_empty() && self.wreck_reset);
                            let (upright_target, target) = (&mut r.upright_target, r.target);
                            c = b.step_each(
                                ground,
                                dt,
                                &mut |b, t, h| {
                                    if let Some(f) = feel.as_mut() {
                                        f.feel(b, trick, taunt, h, start + t);
                                    }
                                    if let Some(course) = spot {
                                        let to = course.advance(upright_target.unwrap_or(target), b.upright_at);
                                        *upright_target = Some(to);
                                        if let Some(place) = course.place(b.upright_at, to) {
                                            b.reset_to = Some(place);
                                        }
                                    }
                                    input.at(t, h)
                                },
                                r.controls,
                            );
                            r.controls = c;
                        }
                    }
                    _ => r.bike.step(ground, c, dt, first, self.fixed_step),
                }
                if first && shells[i].is_some() {
                    shells[i] = shell(r);
                }
                let scored = if humans.contains(&i) {
                    let (actions, buttons, popup) = match seat {
                        Some(k) => {
                            let s = &mut self.seats[k];
                            (s.actions, s.buttons, &mut s.popup)
                        }
                        None => (self.actions, self.buttons, &mut self.popup),
                    };
                    if let Bike::Player(b) = &mut r.bike {
                        if actions[0] && !busy {
                            b.dump();
                        }
                    }
                    let s = r.tricks(c, buttons, &self.tricks, step, None);
                    if let Some((base, m)) = s {
                        *popup = Some((self.time, base, m));
                    }
                    // A crash takes the score away once it is 2 s old (0x48dc70).
                    if let Some((at, _, _)) = *popup {
                        if r.bike.crashed() && self.time - at > crate::popup::CRASHED_LIFE {
                            *popup = None;
                        }
                    }
                    r.taunting(&places, i, actions[1], step);
                    s
                } else if racing {
                    // The controller runs once a frame.
                    r.tricks(c, [false; 2], &self.tricks, step, pick)
                } else {
                    None
                };
                if let (Some((base, _)), Some(purse)) = (scored, &self.purse) {
                    purse.pay(base, &mut r.stunt_units);
                }
                // Each crash runs up repairs and medical bills (0x48ea00).
                let crashed = r.bike.crashed();
                if crashed && !r.was_crashed && racing && r.finished.is_none() {
                    let seed = &mut self.seed;
                    let (repair, medical) =
                        mm2_physics::career::crash_units(!humans.contains(&i), || {
                            *seed = seed.wrapping_mul(1_103_515_245).wrapping_add(12345);
                            (*seed >> 8) as f32 / (1u32 << 24) as f32
                        });
                    r.repair += repair;
                    r.medical += medical;
                }
                let got_up = r.was_crashed && !crashed;
                r.was_crashed = crashed;
                if racing {
                    r.timing.tick(step, true);
                }
                let laps = !self.gates.is_empty() || self.stunt_event;
                // In a tag game or a stunt session a course (the free
                // pack's) only guides the computer riders: no laps.
                let free = self.tag.is_some() || self.stunt_event;
                if let Some(course) = &self.course {
                    if racing {
                        r.track(course, clock, self.laps, laps || free);
                    }
                    // The player's place on the course, as the computer
                    // riders' (0x4eb170), for the Visual Cues.
                    // The lap race's tracker (0x4e63e0) says, as of the last
                    // step.
                    if let Bike::Player(b) = &r.bike {
                        let look = b.forward();
                        let probe = r.bike.position() + look * 3.5;
                        if got_up {
                            // Put back after a crash, maybe well behind
                            // where the wreck slid to: the place starts
                            // afresh where the bike now stands.
                            if let Some(p) = course.facing(probe, look) {
                                r.status.progress = Some(p);
                                r.status.placed = Some(p);
                                r.status.on = true;
                                r.status.off = 0.0;
                            }
                        }
                        r.place = r.status.progress.or(r.place);
                        (r.on_course, r.off_course) = r.lap_on();
                        // Time down in a crash doesn't count against the
                        // lap: it only ever costs time. Riding off the
                        // course (a cut) still does.
                        if !r.on_course && !crashed {
                            r.lap_off_now += step;
                        }
                    }
                    // Off the course in a lap race, the drive is halved
                    // from the next step (0x491c3c: the race mode set and
                    // the tracker's +0x78c clear).
                    let halves = !self.practice && !free && self.gates.is_empty();
                    if let Bike::Player(b) = &mut r.bike {
                        b.on_course = r.on_course || !halves;
                    }
                    // A computer truck back on the course further along is
                    // left to drive on: only the tracker had lost it.
                    if r.truck && r.off_course > 0.5 {
                        let way = r.bike.forward();
                        let at = r.bike.position();
                        if course.facing(at + way * 3.5, way).is_some_and(|p| course.way(p).dot(way) > 0.3) {
                            r.placed_at(course, at, way);
                            (r.on_course, r.off_course) = (true, 0.0);
                        }
                    }
                    // It isn't whisked away in front of a player while it
                    // finds its own way back, either.
                    let near = |at: Vec3| watching.iter().any(|&w| flat(w - at).length() < TRUCK_SEEN);
                    let wait = if r.truck && near(r.bike.position()) { TRUCK_OFF_COURSE_RESET } else { OFF_COURSE_RESET };
                    // Over 6 s off the course in a lap race (not practice),
                    // the player too is put back where they left it,
                    // crashed or not (0x492ac0 → 0x492cc0); the 3D numbers
                    // count down to it. Only the lap races' tracker
                    // (0x4eb170) counts the time off the course.
                    if !self.practice && !free && self.gates.is_empty() && r.off_course > wait {
                        if let (Some(p), Bike::Player(b)) = (r.place, &mut r.bike) {
                            let (at, way) = (course.point(p), course.way(p));
                            b.reset(ground, at - way * 3.5, way);
                            // The clock starts again, or a place the
                            // tracker doesn't take at once would put the
                            // bike back every step.
                            (r.off_course, r.status.off) = (0.0, 0.0);
                        }
                    }
                    // A gate race (Baja, Enduro) is open country: as in the
                    // original, whose gate courses have no width, a crash
                    // gets the rider up where the wreck lies, not back on
                    // the free tracks' course line.
                    // From where the rider last was up after a whole step
                    // (the player's bike notes it each step), so a crash
                    // part way through a frame of several steps comes back
                    // to the same place at any frame rate.
                    let upright = match &r.bike {
                        Bike::Player(b) => Some(b.upright_at),
                        _ => (!crashed).then(|| r.bike.position()),
                    };
                    let upright = upright.filter(|_| self.gates.is_empty() && (self.wreck_reset || !humans.contains(&i)));
                    if let Some(at) = upright {
                        // The player's target follows the upright spot, not
                        // the sliding wreck sampled once per step, so the
                        // restart place is the same at any frame rate.
                        let to = match &r.bike {
                            Bike::Player(_) => {
                                let to = course.advance(r.upright_target.unwrap_or(r.target), at);
                                r.upright_target = Some(to);
                                to
                            }
                            _ => r.target,
                        };
                        if let Some(place) = course.place(at, to) {
                            if let Bike::Player(b) = &mut r.bike {
                                b.reset_to = Some(place);
                            }
                        }
                    }
                }
                if racing && !self.gates.is_empty() && !self.stunt_event && self.tag.is_none() {
                    if let Bike::Player(b) = &mut r.bike {
                        b.reset_face = self.gates.get(r.timing.gate).map(|g| g.centre);
                    }
                    if self.dakar.as_ref().is_none_or(|d| d.open(i)) {
                        r.pass_gates(&self.gates, clock, self.laps, computer);
                    } else {
                        r.last = r.bike.position();
                    }
                }
            }
            if racing {
                self.contact();
                self.truck_contact();
                if self.gates.is_empty() {
                    self.lap_status(step);
                    if self.party.as_ref().is_none_or(|p| !p.off_course()) {
                        self.bring_back(ground, step);
                    }
                }
                self.tag_step(ground, step);
                self.party_step(ground, step);
                if self.stunt_event || self.tag.is_some() {
                    self.end_session();
                } else if self.dakar.is_some() {
                    self.dakar_step(clock, step);
                } else {
                    self.rank();
                }
            }
            left -= step;
        }
        let blend = ai_share(self.ai_span, self.ai_frame, self.ai_clock);
        for r in &mut self.racers {
            if let Bike::Computer(c) = &mut r.bike {
                c.blend = blend;
            }
        }
        self.pose_riders(dt);
        if let Some(course) = &self.course {
            let me = &self.racers[self.player];
            let (ahead, behind) = course.to_finish(me.bike.position());
            self.flag_girl
                .update(self.time, me.laps, self.laps, me.finished.is_some(), ahead, behind);
        }
        // Each seat's camera (split screen), then the player's.
        for k in 1..=self.seats.len() {
            self.swap_seat(k);
            let eye = self.follow(ground, dt);
            self.swap_seat(k);
            self.seats[k - 1].eye = eye;
        }
        self.follow(ground, dt)
    }

    /// The chase camera on the rider watched.
    fn follow(&mut self, ground: &TrackGround, dt: f32) -> (Vec3, Vec3) {
        let watched = &self.racers[self.watching()];
        let me = crate::ride::Followed {
            head: self.cam_head,
            finished_alone: watched.finished.is_some() && self.net_players() <= 1,
            ..watched.bike.followed()
        };
        self.chase.follow(&me, self.cam_keys, ground.terrain, dt)
    }

    /// The riders racing here, the player and those over the network
    /// (played from their tapes), not a ghost.
    fn net_players(&self) -> usize {
        let others = self.racers.iter().enumerate().filter(|&(i, r)| {
            i != self.player && Some(i) != self.ghost && matches!(r.bike, Bike::Taped(_))
        });
        1 + others.count()
    }

    /// The rider the camera follows.
    pub fn watching(&self) -> usize {
        self.watched.filter(|&i| i < self.racers.len()).unwrap_or(self.player)
    }

    /// The camera on to the next rider (or the one before), round to the
    /// player again; the camera starts afresh behind them.
    pub fn watch_next(&mut self, forward: bool) {
        let n = self.racers.len();
        let mut i = self.watching();
        loop {
            i = if forward { (i + 1) % n } else { (i + n - 1) % n };
            if Some(i) != self.ghost && (!self.away(i) || i == self.player) {
                break;
            }
        }
        self.watched = (i != self.player).then_some(i);
        let b = &self.racers[i].bike;
        self.chase = self.chase.restart(b.position(), b.forward());
    }

    /// Picks each rider's riding motions for a frame of `dt` seconds, and
    /// turns the wheels.
    fn pose_riders(&mut self, dt: f32) {
        let ease = crate::graphics::enhanced().is_some_and(|e| e.ease);
        for r in &mut self.racers {
            for ((angle, rate), now) in r.wheels.iter_mut().zip(r.bike.wheel_rates()) {
                // A wheel off the ground keeps turning as it was (0x519ab0
                // turns it by its last step's angle again).
                *rate = now.unwrap_or(*rate);
                *angle = (*angle + *rate * dt).rem_euclid(std::f32::consts::TAU);
            }
            let mut inputs = r.bike.rider_inputs();
            inputs.fall = -r.bike.velocity().y;
            r.mixes = r.pose.update(&inputs, dt);
            // Drawn eased (Enhanced `ease`): the body and bars swing into
            // and out of a turn as a real rider's do, not in the keys'
            // steps. Thrown off, it starts again from the game's pose.
            r.shown = None;
            if ease && r.bike.wreck().is_none() {
                r.shown = Some(r.eased.update(&inputs, dt));
            } else {
                r.eased.reset(&r.pose);
            }
            if let Some((_, phase)) = r.taunt {
                r.mixes = crate::riding::taunting(phase);
                r.shown = None;
            }
        }
    }

    /// A replay at tape time `time`: each bike where `bike` says (left
    /// where it was when the tape has nothing), its trick's motion running,
    /// and the chase camera on the rider followed. Returns the camera's
    /// eye and target.
    pub fn replay(
        &mut self,
        time: f32,
        bike: impl Fn(usize) -> Option<Bike>,
        terrain: &mm2_formats::trn::Terrain,
    ) -> (Vec3, Vec3) {
        let dt = time - self.time;
        self.time = time;
        for (i, r) in self.racers.iter_mut().enumerate() {
            if let Some(b) = bike(i) {
                r.bike = b;
            }
            let trick = match &r.bike {
                Bike::Taped(t) => t.trick,
                _ => None,
            };
            if trick != r.stunt.trick || dt < 0.0 {
                r.trick_clock = 0.0;
            } else {
                r.trick_clock += dt;
            }
            r.stunt.trick = trick;
        }
        // A taunt on the tape plays as the rider looked round.
        let places: Vec<Vec3> = (0..self.racers.len())
            .map(|i| if self.away(i) { Vec3::splat(1.0e7) } else { self.racers[i].bike.position() })
            .collect();
        for (i, r) in self.racers.iter_mut().enumerate() {
            let taunting = matches!(&r.bike, Bike::Taped(t) if t.taunting);
            if !taunting || dt < 0.0 {
                r.taunt = None;
                continue;
            }
            let at = r.bike.position();
            let forward = r.bike.forward();
            let angle = |t: usize| crate::riding::angle_to(at, forward, places[t]);
            match &mut r.taunt {
                Some((taunt, phase)) => {
                    if let Some(p) = taunt.update(dt, angle(taunt.target)) {
                        *phase = p;
                    }
                }
                None => {
                    let nearest = (0..places.len())
                        .filter(|&t| t != i)
                        .min_by(|&p, &q| at.distance(places[p]).total_cmp(&at.distance(places[q])));
                    r.taunt = nearest
                        .and_then(|t| crate::riding::Taunt::start(t, angle(t)))
                        .map(|t| (t, 0.5));
                }
            }
        }
        self.pose_riders(dt.clamp(0.0, 0.5));
        let me = &self.racers[self.player].bike;
        if !(0.0..0.5).contains(&dt) {
            // A jump along the tape: the camera starts afresh.
            self.chase = self.chase.restart(me.position(), me.forward());
        }
        let me = crate::ride::Followed { head: self.cam_head, ..me.followed() };
        self.chase.follow(&me, self.cam_keys, terrain, dt.clamp(0.0, 0.5))
    }

    /// Bikes that touch bounce off each other (0x405fb0 for type 100):
    /// each bike's collision points are swept against the other's hull,
    /// and a bike comes off only when the other is more than 1.5 ft above
    /// it, landed on (crash 2 of 0x40a950); side by side they just bump.
    /// See `mm2_physics::bump`.
    fn contact(&mut self) {
        let hull = HULL.get().cloned();
        for i in 0..self.racers.len() {
            for j in i + 1..self.racers.len() {
                let Some(hull) = &hull else { break };
                if self.away(i) || self.away(j) || self.racers[i].carried.is_some() || self.racers[j].carried.is_some() {
                    continue;
                }
                // Either just put back: they pass through (0x48dcd0).
                if self.racers[i].bike.protected() || self.racers[j].bike.protected() {
                    continue;
                }
                let (a, b) = self.racers.split_at_mut(j);
                let (a, b) = (&mut a[i], &mut b[0]);
                let (Some(was_a), Some(was_b)) = (a.stood, b.stood) else {
                    continue;
                };
                let (Some(sa), Some(sb)) = (a.bike.bump_state(was_a), b.bike.bump_state(was_b))
                else {
                    continue;
                };
                if let Some((ba, bb)) = mm2_physics::bump::bump(hull, &sa, &sb) {
                    a.spark = a.spark.or(ba.spark);
                    b.spark = b.spark.or(bb.spark);
                    a.bike.bumped(&ba);
                    b.bike.bumped(&bb);
                }
            }
        }
        for r in &mut self.racers {
            r.stood = r.bike.stance();
        }
    }

    /// The fork's lanes for a lap race's computer riders: the lanes they
    /// drew, handed out in the gate's order from left to right and spaced
    /// (see [`spaced_lanes`]), so none crosses another's way off the start
    /// or shares its lane. Each keeps its place across the gate at first.
    fn spread_lanes(&mut self) {
        // An extra (`--clean-starts`): the original lets them funnel.
        if !crate::tweaks::get().clean_starts {
            return;
        }
        let Some(course) = &self.course else {
            return;
        };
        let Some(start) = course.start.filter(|_| self.gates.is_empty()) else {
            return;
        };
        let mid = course.point(start);
        let way = course.way(start);
        let right = Vec3::new(way.z, 0.0, -way.x).normalize_or_zero();
        let mut riders: Vec<(usize, f32, f32)> = (self.racers.iter().enumerate())
            .filter_map(|(i, r)| match &r.bike {
                Bike::Computer(c) => Some((i, flat(r.start.0 - mid).dot(right), c.rider.lane)),
                _ => None,
            })
            .collect();
        riders.sort_by(|a, b| a.1.total_cmp(&b.1));
        let lanes = spaced_lanes(riders.iter().map(|r| r.2).collect());
        for (&(i, across, _), lane) in riders.iter().zip(lanes) {
            let r = &mut self.racers[i];
            r.gate_across = Some(across);
            if let Bike::Computer(c) = &mut r.bike {
                c.rider.lane = lane;
            }
        }
    }

    /// Where the riders are, as Moto-Tag needs them.
    pub fn tag_riders(&self) -> Vec<crate::tag::Rider> {
        self.racers
            .iter()
            .map(|r| crate::tag::Rider {
                place: r.bike.place(),
                velocity: r.bike.velocity(),
                crashed: r.bike.crashed(),
                finished: r.finished.is_some(),
            })
            .collect()
    }

    /// Starts monster truck game `game` for `minutes`, with everyone who
    /// has a truck lined up where it is played. Its points are the stunt
    /// points, so the clock, the standings and the results are the Stunt
    /// Quarry's.
    pub fn start_party(&mut self, game: crate::party::Game, minutes: f32, ground: &TrackGround, water: &[mm2_course::nature::Water]) {
        let party = crate::party::Party::new(game, self.racers.len(), self.player, self.racers[self.player].start, ground, water, self.seed);
        if let Some(starts) = party.starts() {
            for (r, start) in self.racers.iter_mut().zip(starts) {
                r.start = start;
            }
        }
        eprintln!("{}: {}", game.name(), party.place());
        self.stunt_event = true;
        self.minutes = Some(minutes);
        self.gates.clear();
        self.dakar = None;
        self.party = Some(party);
        self.restart(ground);
    }

    /// The trucks, by rider.
    pub fn trucks(&self) -> Vec<Option<Carried>> {
        self.racers.iter().map(|r| r.carried).collect()
    }

    /// A monster truck game's step.
    fn party_step(&mut self, ground: &TrackGround, step: f32) {
        let Some(mut p) = self.party.take() else { return };
        if self.racers[self.player].finished.is_none() {
            let mut points: Vec<f32> = self.racers.iter().map(|r| r.stunt_points).collect();
            p.step(&self.trucks(), &mut points, &self.names, ground, self.clock(), step);
            for (r, p) in self.racers.iter_mut().zip(points) {
                r.stunt_points = p;
            }
            for (i, at, way) in p.put.drain(..) {
                if let Bike::Player(b) = &mut self.racers[i].bike {
                    b.reset(ground, at, way);
                }
                // Even where it already stands, it is set down again.
                self.racers[i].carried = None;
            }
        }
        self.party = Some(p);
    }

    /// Moto-Tag's step: who is IT, their time, the ball.
    fn tag_step(&mut self, ground: &TrackGround, step: f32) {
        let riders = self.tag_riders();
        let Some(tag) = &mut self.tag else { return };
        let mut points: Vec<f32> = self.racers.iter().map(|r| r.stunt_points).collect();
        let seed = &mut self.seed;
        let random = || {
            *seed = seed.wrapping_mul(1_103_515_245).wrapping_add(12345);
            (*seed >> 8) as f32 / (1u32 << 24) as f32
        };
        let terrain = ground.terrain;
        tag.tick(&riders, &mut points, self.time, step, random, |x, z| {
            crate::ride::ground(terrain, x, z)
        });
        for (r, p) in self.racers.iter_mut().zip(points) {
            r.stunt_points = p;
        }
    }

    /// A Dakar stage's step: each rider's waypoints and penalties, and
    /// their whole time as they finish. Once the player is home the riders
    /// still out are timed in from where they are.
    fn dakar_step(&mut self, clock: f32, step: f32) {
        let Some(d) = &mut self.dakar else { return };
        let humans: Vec<usize> = std::iter::once(self.player).chain(self.seats.iter().map(|s| s.player)).collect();
        let mut home = |r: &mut Racer, total: f32, laps: u32| {
            r.finished = Some(total);
            r.laps = laps;
            r.lap_times = vec![total];
            r.timing.finished = true;
            r.timing.crossings = laps;
            r.timing.race_time = total;
            r.timing.lap_time = total;
            r.timing.best_lap = total;
        };
        for (i, r) in self.racers.iter_mut().enumerate() {
            if d.riders[i].total.is_some() || Some(i) == self.ghost {
                continue;
            }
            d.step(i, r.bike.position(), r.bike.linear_speed(), step, i == self.player);
            if r.finished.is_some() {
                let total = d.finish(i, clock);
                home(r, total, self.laps);
            }
        }
        if humans.iter().all(|&h| d.riders[h].total.is_some()) {
            for (i, r) in self.racers.iter_mut().enumerate() {
                if d.riders[i].total.is_none() && Some(i) != self.ghost {
                    let total = d.time_in(i, clock);
                    home(r, total, self.laps);
                }
            }
        }
    }

    /// Sends the riders of a Dakar stage off one after another: half of
    /// the computer riders already on the way as the player starts, the
    /// rest after.
    pub fn send_off(&mut self, ground: &TrackGround) {
        let humans = self.humans();
        let Some(d) = &mut self.dakar else { return };
        let others: Vec<usize> = (0..self.racers.len()).filter(|i| !humans.contains(i)).collect();
        let ahead = others.len().div_ceil(2);
        for (k, &i) in others.iter().enumerate() {
            if k >= ahead {
                d.leaves(i, (k - ahead) as i32 + 1);
                continue;
            }
            let ([x, z], [dx, dz]) = d.ahead(k + 1);
            d.leaves(i, -(k as i32 + 1));
            let r = &mut self.racers[i];
            let was = r.start.0;
            let over = was.y - crate::ride::ground(ground.terrain, was.x, was.z);
            r.start = (Vec3::new(x, crate::ride::ground(ground.terrain, x, z) + over, z), Vec3::new(dx, 0.0, dz));
        }
        self.restart(ground);
    }

    /// Keeps each rider's time behind the leader, and once the player
    /// finishes, finishes the computer riders still out as the game does
    /// (`mm2_physics::race::finish_the_rest`).
    fn rank(&mut self) {
        let order = self.standings();
        let mut timings: Vec<Timing> = self.racers.iter().map(|r| r.timing.clone()).collect();
        race::behind_leader(&order, &mut timings, !self.gates.is_empty());
        let me = self.player;
        let humans = self.humans();
        // Split screen: the rest are timed once every player is in.
        let player_done = humans.iter().all(|&h| self.racers[h].finished.is_some());
        if player_done && self.laps < ENDLESS {
            let computer: Vec<bool> = (0..self.racers.len()).map(|i| !humans.contains(&i)).collect();
            let player_lap = timings[me].lap_time;
            let seed = &mut self.seed;
            race::finish_the_rest(
                &order,
                &mut timings,
                &computer,
                self.laps,
                player_lap,
                || {
                    *seed = seed.wrapping_mul(1_103_515_245).wrapping_add(12345);
                    (*seed >> 8) as f32 / (1u32 << 24) as f32
                },
            );
        }
        for (r, t) in self.racers.iter_mut().zip(timings) {
            if t.finished && r.finished.is_none() {
                r.finished = Some(t.race_time);
                r.laps = self.laps;
            }
            r.timing = t;
        }
    }

    /// The lap race's tracker for every rider, once a step after they
    /// have all moved (0x4e63e0), and the order it keeps (0x4e5f40).
    fn lap_status(&mut self, frame: f32) {
        let Some(course) = &self.course else { return };
        let (Some(start), Some(finish)) = (course.start.or(course.finish_place), course.finish_place) else {
            return;
        };
        let riders: Vec<usize> =
            (0..self.racers.len()).filter(|&i| Some(i) != self.ghost && !self.away(i)).collect();
        if self.lap_order.len() != riders.len() || self.lap_order.iter().any(|i| !riders.contains(i)) {
            self.lap_order = riders;
        }
        for &i in &self.lap_order {
            let r = &mut self.racers[i];
            if r.finished.is_some() {
                continue;
            }
            let look = match &r.bike {
                Bike::Player(b) => b.forward(),
                Bike::Computer(c) => match &c.wreck {
                    Some(w) => w.forward(),
                    None => c.rider.look,
                },
                Bike::Taped(b) => b.forward(),
            };
            let probe = r.bike.position() + look * 3.5;
            let st = &mut r.status;
            // A rider starts from just past the start line.
            let progress = match (st.placed, st.progress) {
                (Some(_), Some(p)) => p,
                _ => Place { leg: start.leg, t: start.t + 0.1 },
            };
            let mut progress = progress;
            let (on, mut placed) = course.place_near(probe, progress);
            st.on = on;
            if on {
                st.off = 0.0;
                let goal = course.distance(progress, finish);
                let gate = course.distance(placed, finish);
                if goal < RACE_AHEAD && goal < gate {
                    placed = progress;
                }
                // Over the finish for a lap: on from just past it.
                if r.laps > st.laps {
                    st.laps = r.laps;
                    progress = Place { leg: finish.leg, t: finish.t + 1e-5 };
                }
                st.step = course.distance(progress, placed);
                if st.step > 0.0 && st.step < RACE_AHEAD && st.step < goal {
                    progress = placed;
                }
            } else {
                st.off += frame;
            }
            st.progress = Some(progress);
            st.placed = Some(placed);
        }
        // The order: by laps (one less just short of the line with the
        // progress over it), then by how near the finish, each rider only
        // ever moving up past those after it.
        for &i in &self.lap_order {
            let st = &mut self.racers[i].status;
            let (Some(placed), Some(progress)) = (st.placed, st.progress) else { return };
            st.to_finish = course.distance(placed, finish);
            if st.to_finish < 0.0 {
                return;
            }
            let d = course.distance(placed, progress);
            st.lap_offset = if d > 0.0 && (d < st.step || st.step < 0.0) && d > st.to_finish { -1 } else { 0 };
        }
        let key = |r: &Racer| r.laps as i64 + r.status.lap_offset as i64;
        let order = &mut self.lap_order;
        let mut at = 0;
        while at + 1 < order.len() {
            if self.racers[order[at]].finished.is_none() {
                let mut k = key(&self.racers[order[at]]);
                let mut next = at + 1;
                while next < order.len() {
                    let (o, a) = (&self.racers[order[next]], &self.racers[order[at]]);
                    let other = key(o);
                    if other > k || (other == k && o.status.to_finish < a.status.to_finish) {
                        // To the front, the one it passed just after it.
                        let moved = order.remove(next);
                        order.insert(at, moved);
                        k = other;
                        // The game's pointer then skips the next one.
                        next += 1;
                    }
                    next += 1;
                }
            }
            at += 1;
        }
    }

    /// The Stunt Quarry's clock (0x4eb060): a second before the session's
    /// minutes are up, every rider is finished.
    fn end_session(&mut self) {
        let Some(minutes) = self.minutes else {
            return;
        };
        let clock = self.clock();
        if clock >= minutes * 60.0 - 1.0 || self.party.as_ref().is_some_and(|p| p.over) {
            if let Some(t) = &mut self.tag {
                if self.racers.iter().any(|r| r.finished.is_none()) {
                    t.end();
                }
            }
            for r in &mut self.racers {
                if r.finished.is_none() {
                    r.finished = Some(clock);
                    r.timing.finished = true;
                }
            }
        }
    }

    /// Seconds left in a timed Stunt Quarry session.
    pub fn time_left(&self) -> Option<f32> {
        let m = self
            .minutes
            .filter(|_| self.stunt_event || self.tag.is_some())?;
        Some((m * 60.0 - self.clock()).max(0.0))
    }

    /// Whether racer `i` is an empty place in a free roam session.
    pub fn away(&self, i: usize) -> bool {
        self.empty.get(i).copied().unwrap_or(false)
    }

    /// How many riders there are: not a ghost or an empty place.
    pub fn riders(&self) -> usize {
        (0..self.racers.len()).filter(|&i| Some(i) != self.ghost && !self.away(i)).count()
    }

    /// Every racer's index in finishing order: those who finished by
    /// their time, then the rest by how far round they got.
    pub fn standings(&self) -> Vec<usize> {
        let (course, gates) = (self.course.as_ref(), &self.gates);
        let mut order: Vec<usize> = (0..self.racers.len())
            .filter(|&i| Some(i) != self.ghost && !self.away(i))
            .collect();
        if let Some(t) = &self.tag {
            let points: Vec<f32> = self.racers.iter().map(|r| r.stunt_points).collect();
            return t.standings(order.into_iter(), &points);
        }
        if self.stunt_event {
            // Most stunt points first (0x45f8c0).
            order.sort_by(|&a, &b| {
                self.racers[b]
                    .stunt_points
                    .total_cmp(&self.racers[a].stunt_points)
            });
            return order;
        }
        if let Some(d) = &self.dakar {
            // By time from their own starts, penalties and all.
            let clock = self.clock();
            order.sort_by(|&a, &b| d.likely(a, clock).total_cmp(&d.likely(b, clock)));
            return order;
        }
        order.sort_by(|&a, &b| {
            let (a, b) = (&self.racers[a], &self.racers[b]);
            match (a.finished, b.finished) {
                (Some(x), Some(y)) => x.total_cmp(&y),
                (Some(_), None) => std::cmp::Ordering::Less,
                (None, Some(_)) => std::cmp::Ordering::Greater,
                (None, None) => b
                    .progress(course, gates)
                    .total_cmp(&a.progress(course, gates)),
            }
        });
        // A lap race keeps the game's own order (0x4e5f40).
        if gates.is_empty() && self.lap_order.len() == order.len() && self.lap_order.iter().all(|i| order.contains(i)) {
            let done = order.iter().take_while(|&&i| self.racers[i].finished.is_some()).count();
            let rest = self.lap_order.iter().copied().filter(|&i| self.racers[i].finished.is_none());
            order.truncate(done);
            order.extend(rest);
        }
        order
    }

    /// The player's place, from 1.
    pub fn position(&self) -> usize {
        1 + self
            .standings()
            .iter()
            .position(|&i| i == self.player)
            .unwrap_or(0)
    }

    /// A line for the window title: lap, place and times.
    pub fn status(&self) -> String {
        let me = &self.racers[self.player];
        if !self.gate_down() {
            return format!("Get ready... {:.0}", (self.lead - self.time).ceil());
        }
        if let Some(t) = &self.tag {
            let it = match t.it {
                Some(i) if i == self.player => "You are IT".to_string(),
                Some(i) => format!(
                    "{} is IT",
                    self.names
                        .get(i)
                        .cloned()
                        .unwrap_or(format!("Rider {}", i + 1))
                ),
                None => "Nobody is IT".to_string(),
            };
            return format!(
                "{it}  {} of {}  IT {}  left {}",
                ordinal(self.position()),
                self.racers.len(),
                time(t.time_it(self.player)),
                time(self.time_left().unwrap_or(0.0))
            );
        }
        if self.course.is_none() {
            return format!("{}  free ride", time(self.clock()));
        }
        let best = me.lap_times.iter().copied().reduce(f32::min);
        let best = best.map_or(String::new(), |b| format!("  best lap {}", time(b)));
        match me.finished {
            Some(t) => format!(
                "Finished {} of {} in {}{best}",
                ordinal(self.position()),
                self.riders(),
                time(t)
            ),
            None => format!(
                "Lap {}/{}  {} of {}  {}{best}",
                (me.laps + 1).min(self.laps),
                self.laps,
                ordinal(self.position()),
                self.riders(),
                time(self.clock())
            ),
        }
    }
}

/// Minutes, seconds and tenths.
pub fn time(t: f32) -> String {
    let tenths = (t * 10.0) as u32;
    format!("{}:{:02}.{}", tenths / 600, tenths / 10 % 60, tenths % 10)
}

fn ordinal(n: usize) -> String {
    let suffix = match (n % 10, n % 100) {
        (_, 11..=13) => "th",
        (1, _) => "st",
        (2, _) => "nd",
        (3, _) => "rd",
        _ => "th",
    };
    format!("{n}{suffix}")
}

#[cfg(test)]
mod tests {
    use super::*;
    use mm2_formats::tdf::{CrossSection, Node};

    fn def() -> TrackDef {
        // A start straight into a square loop.
        let s = |x: f32, z: f32| CrossSection {
            center: [x, 0.0, z],
            edges: [[x + 10.0, 0.0, z], [x - 10.0, 0.0, z]],
            speed: None,
        };
        let line = Line {
            position: [0.0, 0.0, 10.0],
            direction: [0.0, 0.0, 1.0],
            across: [10.0, 0.0, 0.0],
            width: 20.0,
        };
        TrackDef {
            nodes: vec![
                Node {
                    sections: vec![s(0.0, 0.0), s(0.0, 50.0)],
                    links: vec![1],
                    ..Default::default()
                },
                Node {
                    sections: vec![
                        s(0.0, 50.0),
                        s(0.0, 100.0),
                        s(100.0, 100.0),
                        s(100.0, 0.0),
                        s(0.0, 0.0),
                    ],
                    links: vec![1],
                    ..Default::default()
                },
            ],
            start: Some(line),
            finish: Some(line),
        }
    }

    #[test]
    fn course_loops() {
        let c = Course::new(&def()).unwrap();
        assert_eq!(c.points.len(), 7);
        // The straight's end repeats the loop's first point, so it is skipped.
        assert_eq!(c.next[1], 3);
        // The loop's closing point leads back round it.
        assert_eq!(c.lap, 5);
        let p = c.ahead(Vec3::ZERO, 1, 120.0);
        assert!((p - Vec3::new(20.0, 0.0, 100.0)).length() < 1e-3, "{p}");
    }

    /// A trick held to its end scores on landing; one still going when
    /// the bike comes down throws the rider.
    #[test]
    fn finish_line_with_no_direction_counts_either_way() {
        let mut d = def();
        d.finish = d.finish.map(|l| Line {
            direction: [0.0; 3],
            ..l
        });
        let line = Course::new(&d).unwrap().finish_line();
        let (south, north) = (Vec3::new(0.0, 1.0, 5.0), Vec3::new(0.0, 1.0, 15.0));
        assert!(line.crossed(south, north, true));
        assert!(line.crossed(north, south, true));
        // A real direction still only counts one way.
        let line = Course::new(&def()).unwrap().finish_line();
        assert!(line.crossed(south, north, true));
        assert!(!line.crossed(north, south, true));
    }

    #[test]
    fn lanes_keep_their_order_a_bike_apart() {
        let l = spaced_lanes(vec![-5.3, -4.7, 6.6, -2.5, -2.1, 3.9, -6.4]);
        assert_eq!(l.len(), 7);
        for w in l.windows(2) {
            assert!(w[1] - w[0] >= LANE_GAP - 1e-4, "{l:?}");
        }
        // Too many for ±7 ft: centred.
        assert!((l[0] + l[6]).abs() < 1e-4, "{l:?}");
        // Few enough: kept within ±7 ft.
        let l = spaced_lanes(vec![6.0, 6.5]);
        assert!(l[1] <= LANE_SPAN + 1e-4 && l[1] - l[0] >= LANE_GAP - 1e-4, "{l:?}");
    }

    #[test]
    fn the_tables_numbers_are_the_games() {
        // Each of the game's numbers against its Normal, rounded.
        let d = mm2_settings::DIFFICULTY;
        let t: [[u32; 3]; 4] = std::array::from_fn(|r| d[r].map(|step| mm2_settings::difficulty_value(r, step)));
        let power = mm2_physics::computer::POWER;
        let crash = [0, 1, 2].map(|l| mm2_physics::computer::tolerance(l, false));
        let player = [1.15, 1.05, 1.0];
        for (row, game) in [(0, power), (1, crash), (2, player)] {
            for level in 0..3 {
                assert_eq!((game[level] / game[1] * 100.0).round() as u32, t[row][level], "row {row}");
            }
        }
        for level in 0..3 {
            assert_eq!(t[3][level] as f32, stunt::AI_TRICK_WAIT[level]);
        }
    }

    #[test]
    fn a_rider_passes_a_gate_either_way() {
        let terrain = mm2_formats::trn::Terrain {
            kind: 1,
            size: 9,
            heights: vec![0.0; 81],
            normals: vec![[0, 127, 0]; 81],
            surfaces: vec![0; 81],
            scale: 30.0,
            textures: Vec::new(),
            tiles: Vec::new(),
        };
        let world = mm2_physics::collision::World::default();
        let zones = Default::default();
        let ground = TrackGround {
            terrain: &terrain,
            world: &world,
            zones: &zones,
            edge: true,
        };
        // A gate across x = 100 at z = 105, facing +z; the rider comes
        // back through it from z = 110 to its place at z = 100.
        let gate = race::Line {
            centre: Vec3::new(100.0, 0.0, 105.0),
            forward: Vec3::Z,
            half_width: Vec3::X * 18.0,
            height: 15.0,
        };
        let backwards = |computer: bool| {
            let mut r = Racer::new(&ground, 0, (Vec3::new(100.0, 0.0, 100.0), Vec3::Z), 1.0, None);
            r.last = Vec3::new(r.bike.position().x, r.bike.position().y, 110.0);
            r.pass_gates(&[gate, gate], 0.0, 3, computer);
            r.timing.gates
        };
        assert_eq!(backwards(false), 1, "a human rider passes it backwards");
        assert_eq!(backwards(true), 0, "a computer rider must go its way");
    }

    /// A truck lined up well ahead of the start line is on the course from
    /// the first step, not off it till it is put back.
    #[test]
    fn a_truck_lined_up_ahead_is_on_the_course() {
        let terrain = mm2_formats::trn::Terrain {
            kind: 1,
            size: 9,
            heights: vec![0.0; 81],
            normals: vec![[0, 127, 0]; 81],
            surfaces: vec![0; 81],
            scale: 30.0,
            textures: Vec::new(),
            tiles: Vec::new(),
        };
        let world = mm2_physics::collision::World::default();
        let zones = Default::default();
        let ground = TrackGround { terrain: &terrain, world: &world, zones: &zones, edge: true };
        let course = Course::new(&def()).unwrap();
        // On the loop's far side, coming back.
        let (at, way) = (Vec3::new(100.0, 0.0, 40.0), -Vec3::Z);
        let probe = at + way * 3.5;
        let start = course.start.unwrap();
        assert!(!course.place_near(probe, start).0, "the tracker looks 100 ft on from the start");
        let mut r = Racer::new(&ground, 0, (at, way), 1.0, Some(&Spec::default()));
        r.status.off = 5.0;
        r.placed_at(&course, at, way);
        let place = r.status.progress.unwrap();
        assert!(r.status.on && r.status.off == 0.0);
        assert!(flat(course.point(place) - at).length() < 5.0);
        assert!(course.place_near(probe, place).0);
    }

    #[test]
    fn tricks_score_on_landing() {
        let terrain = mm2_formats::trn::Terrain {
            kind: 1,
            size: 9,
            heights: vec![0.0; 81],
            normals: vec![[0, 127, 0]; 81],
            surfaces: vec![0; 81],
            scale: 30.0,
            textures: Vec::new(),
            tiles: Vec::new(),
        };
        let world = mm2_physics::collision::World::default();
        let zones = Default::default();
        let ground = TrackGround {
            terrain: &terrain,
            world: &world,
            zones: &zones,
            edge: true,
        };
        let motions: Vec<_> = (0..32)
            .map(|_| {
                Some(TrickMotion {
                    rider: "BarKneel".into(),
                    bike: "bBarKneel".into(),
                    fps: 18.0,
                    frames: 30,
                })
            })
            .collect();
        let mut r = Racer::new(
            &ground,
            0,
            (Vec3::new(100.0, 0.0, 100.0), Vec3::Z),
            1.0,
            None,
        );
        let fly = |r: &mut Racer, air: bool| {
            if let Bike::Computer(b) = &mut r.bike {
                b.rider.airborne = air;
            }
        };
        // Stick forward (the gas) and button 6: BarKneel's slot 4 is
        // HeelClicker, here every trick has the same motion.
        let gas = Controls {
            throttle: 1.0,
            ..Default::default()
        };
        let dt = 1.0 / 60.0;
        fly(&mut r, true);
        assert_eq!(r.tricks(gas, [true, false], &motions, dt, None), None);
        assert_eq!(r.stunt.trick, Some(4));
        for _ in 0..120 {
            r.tricks(gas, [false; 2], &motions, dt, None);
        }
        assert_eq!((r.stunt.trick, r.stunt.tricks), (None, 1));
        fly(&mut r, false);
        let (base, m) = r.tricks(gas, [false; 2], &motions, dt, None).unwrap();
        // HeelClicker's 1.667 s at 2500 a second, to the hundred below.
        assert_eq!((base, m), (4100.0, 1.0));
        assert_eq!(r.stunt_points, 4100.0);
        // Waiting to go to the other machines in a network race.
        assert_eq!(r.unsent, [4100.0]);
        // Another machine's rider: its own scores count, not ours.
        r.unsent.clear();
        r.stunt_points = 6500.0;
        r.mirrored = 2400.0;
        r.heard_stunt(4100.0);
        assert_eq!((r.stunt_points, r.scores_heard, r.mirrored), (8200.0, true, 0.0));
        r.heard_stunt(300.0);
        assert_eq!(r.stunt_points, 8500.0);
        fly(&mut r, true);
        r.tricks(gas, [false; 2], &motions, dt, None);
        r.tricks(gas, [true, false], &motions, dt, None);
        for _ in 0..120 {
            r.tricks(gas, [false; 2], &motions, dt, None);
        }
        fly(&mut r, false);
        assert_eq!(r.tricks(gas, [false; 2], &motions, dt, None), None);
        assert_eq!((r.stunt_points, r.unsent.len()), (8500.0, 0));

        // Down mid-trick: thrown.
        fly(&mut r, true);
        r.tricks(gas, [false; 2], &motions, dt, None);
        r.tricks(gas, [true, false], &motions, dt, None);
        assert!(r.stunt.busy());
        fly(&mut r, false);
        assert_eq!(r.tricks(gas, [false; 2], &motions, dt, None), None);
        assert!(r.bike.crashed());
    }

    /// Where the computer riders are drawn, in time along their frames,
    /// moves on as the screen does at any frame rate: at 30 fps one frame
    /// in a few takes the whole clock, and the bikes used to jump back.
    #[test]
    fn computer_riders_drawn_evenly_at_any_frame_rate() {
        for fps in [24.0, 30.0, 45.0, 60.0, 144.0] {
            let dt = 1.0 / fps;
            let (mut clock, mut span, mut end, mut was) = (0.0f32, AI_FRAME, 0.0f32, None);
            for k in 0..600 {
                let due = ai_due(&mut clock, AI_FRAME, dt);
                if due > 0.0 {
                    span = due;
                    end += due;
                }
                // The time the bikes are drawn at: so far through the last
                // frame, which ran from end − span to end.
                let drawn = end - span + span * ai_share(span, AI_FRAME, clock);
                if let Some(w) = was {
                    let step: f32 = drawn - w;
                    assert!((step - dt).abs() < 1e-4, "{fps} fps, frame {k}: drawn moved {step} s, not {dt}");
                }
                was = Some(drawn);
            }
        }
        // At the usual frame, as before: the clock's share of it.
        assert_eq!(ai_share(AI_FRAME, AI_FRAME, 0.01), 0.01 / AI_FRAME);
    }

    #[test]
    fn times_and_places() {
        assert_eq!(time(83.47), "1:23.4");
        assert_eq!(ordinal(1), "1st");
        assert_eq!(ordinal(12), "12th");
        assert_eq!(ordinal(23), "23rd");
    }
}

/// The game's own vehicle step, copied 1:1 (MM2_ORIGINAL=0 rides the
/// older model instead, for comparing).
fn original_physics() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("MM2_ORIGINAL").is_none_or(|v| v != "0"))
}
