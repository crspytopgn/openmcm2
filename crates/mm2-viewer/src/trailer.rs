//! Trailer mode (`--trailer [FILE]`, or `OPENMCM2_TRAILER=1`): the game
//! plays a list of shots by itself, for filming a trailer with a screen
//! recorder. Each shot is a race the computer rides on one of the
//! player's own tracks, seen through a film camera (low by the track,
//! alongside, round the bike, from the air ...), with no display over it,
//! slow motion where asked and a short black gap between shots so the
//! recording is easy to cut.
//!
//! The shots are a plain text file the player can change and play again
//! (`Trailer/shots.txt` beside the saves, written with the shots below
//! the first time). The races run on a steady clock of 60 steps a
//! second whatever the frame rate, so a shot looks the same every time
//! it is played.

use crate::frontend::EventKind;
use glam::Vec3;
use std::path::PathBuf;

/// The game's steps a second in trailer mode.
pub const STEP_RATE: f32 = 60.0;

/// The shots written the first time trailer mode runs.
pub const DEFAULT_SHOTS: &str = include_str!("trailer_shots.txt");

/// The shot list's file: `Trailer/shots.txt` beside the saves.
pub fn shots_path() -> PathBuf {
    mm2_settings::user_dir().join("Trailer").join("shots.txt")
}

/// Whether trailer mode was asked for, and the shot list's file.
pub fn wanted(args: &[String]) -> Option<PathBuf> {
    let at = args.iter().position(|a| a == "--trailer");
    let env = std::env::var("OPENMCM2_TRAILER").ok().filter(|v| !v.is_empty() && v != "0");
    if at.is_none() && env.is_none() {
        return None;
    }
    // A file after the switch, or in the variable, else the usual one.
    let given = at
        .and_then(|i| args.get(i + 1))
        .filter(|a| !a.starts_with("--"))
        .map(PathBuf::from)
        .or_else(|| env.filter(|v| v != "1").map(PathBuf::from));
    Some(given.unwrap_or_else(shots_path))
}

/// The shot list, written out with the default shots if it isn't there.
pub fn read_list(path: &std::path::Path) -> Result<(Settings, Vec<Shot>), String> {
    if !crate::fs::is_file(path) {
        if let Some(dir) = path.parent() {
            let _ = crate::fs::create_dir_all(dir);
        }
        match crate::fs::write(path, DEFAULT_SHOTS) {
            Ok(()) => eprintln!("trailer: wrote the shot list to {}", path.display()),
            Err(e) => eprintln!("trailer: {}: {e}", path.display()),
        }
        return parse(DEFAULT_SHOTS);
    }
    let text = crate::fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))?;
    // An earlier version's own list, never changed: the new one in its
    // place, with the shots added since.
    if OLD_DEFAULTS.contains(&fnv(text.as_bytes())) {
        match crate::fs::write(path, DEFAULT_SHOTS) {
            Ok(()) => eprintln!("trailer: brought the shot list at {} up to date", path.display()),
            Err(e) => eprintln!("trailer: {}: {e}", path.display()),
        }
        return parse(DEFAULT_SHOTS);
    }
    parse(&text)
}

/// The earlier versions' default lists ([`fnv`] of each), replaced by the
/// new one when found unchanged.
const OLD_DEFAULTS: [u64; 3] = [0x6a65_fef1_2bb6_36af, 0xa4be_8f5c_4627_3649, 0xc76b_1637_6128_8c29];

/// The 64-bit FNV-1a hash.
fn fnv(bytes: &[u8]) -> u64 {
    bytes.iter().fold(0xcbf2_9ce4_8422_2325, |h, &b| (h ^ b as u64).wrapping_mul(0x0100_0000_01b3))
}

/// The whole list's settings.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Settings {
    /// Black between shots, seconds.
    pub gap: f32,
    /// Fade from and to black at each end of a shot, seconds.
    pub fade: f32,
    /// Play the list again from the top when it ends.
    pub repeat: bool,
    /// Seconds of the race run, unseen, before a shot shows, so the dust
    /// and the cameras have settled.
    pub preroll: f32,
}

impl Default for Settings {
    fn default() -> Self {
        Settings { gap: 1.5, fade: 0.25, repeat: false, preroll: 1.0 }
    }
}

/// Where in the race a shot starts.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum At {
    /// Seconds after the gate drops.
    Clock(f32),
    /// A little before the gate drops.
    Start,
    /// A little before the watched rider's `n`th big jump (from 1) after
    /// `after` seconds of racing.
    Jump { n: usize, after: f32 },
    /// A little before the watched rider's `n`th crash.
    Crash { n: usize, after: f32 },
    /// A little before the watched rider next comes past the camera's
    /// kept place (`stand=`) after `after` seconds: the same spot later
    /// in the race, with the ruts worn in.
    Pass { after: f32 },
}

/// How the camera films a shot.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Cam {
    /// Close behind, smoothly following.
    Chase,
    /// Standing low by the track ahead of the rider, turning to follow
    /// them past.
    Low,
    /// Alongside, keeping pace.
    Side,
    /// Ahead, looking back at the rider coming on.
    Front,
    /// Going round the rider.
    Orbit,
    /// High behind, looking down.
    Heli,
    /// Just off the ground by the back wheel.
    Wheel,
    /// Behind and above the bunch round the rider.
    Pack,
    /// The game's own race camera.
    Race,
    /// Standing at `x,y,z` (game feet), turning to follow the rider.
    Fixed(Vec3),
}

#[derive(Debug, Clone, PartialEq)]
pub struct Shot {
    /// Its line in the file, for messages.
    pub line: usize,
    pub name: String,
    /// The track's file name without `.ENV` (`NAT03`).
    pub track: String,
    pub event: EventKind,
    pub course: usize,
    pub riders: usize,
    /// The computer riders' level, 0 to 2.
    pub level: usize,
    pub at: At,
    /// Seconds on screen.
    pub length: f32,
    pub cam: Cam,
    /// The rider watched (0 is the first on the grid).
    pub rider: usize,
    /// The camera's distance, height and how far to the side (negative:
    /// the left), feet; each camera has its own when left out.
    pub dist: Option<f32>,
    pub height: Option<f32>,
    pub side: Option<f32>,
    /// Field of view, degrees across a 4:3 screen.
    pub fov: Option<f32>,
    /// Slow motion: the race's speed (1 is full speed).
    pub slow: f32,
    /// From this many seconds into the shot (else all of it), for
    /// `slow_for` seconds (else to the end).
    pub slow_at: Option<f32>,
    pub slow_for: Option<f32>,
    /// The orbit's turn, degrees a second.
    pub spin: f32,
    /// The race camera's view (`cam=race`): presses of the camera button.
    pub view: usize,
    /// The sky: the weather and the hour (with the enhanced graphics).
    pub weather: Option<crate::graphics::Weather>,
    pub hour: Option<f32>,
    /// The enhanced look (true) or the original (false); else as set.
    pub look: Option<bool>,
    /// Everyone on the first game's bikes and riders.
    pub mm1_bikes: bool,
    /// Keep the standing camera's place under this name, or stand where
    /// a shot before kept one.
    pub keep: Option<String>,
    pub stand: Option<String>,
}

impl Shot {
    pub(crate) fn new(line: usize) -> Shot {
        Shot {
            line,
            name: String::new(),
            track: String::new(),
            event: EventKind::Nationals,
            course: 0,
            riders: 8,
            level: 2,
            at: At::Start,
            length: 5.0,
            cam: Cam::Chase,
            rider: 1,
            dist: None,
            height: None,
            side: None,
            fov: None,
            slow: 1.0,
            slow_at: None,
            slow_for: None,
            spin: 25.0,
            view: 0,
            weather: None,
            hour: None,
            look: None,
            mm1_bikes: false,
            keep: None,
            stand: None,
        }
    }

    /// The race's speed `t` seconds into the shot, easing in and out of
    /// slow motion over a third of a second.
    pub fn speed(&self, t: f32) -> f32 {
        if self.slow >= 1.0 {
            return 1.0;
        }
        let Some(from) = self.slow_at else { return self.slow };
        let to = self.slow_for.map_or(f32::INFINITY, |f| from + f);
        const EASE: f32 = 0.35;
        let k = if t < from {
            ((t - from + EASE) / EASE).clamp(0.0, 1.0)
        } else if t > to {
            (1.0 - (t - to) / EASE).clamp(0.0, 1.0)
        } else {
            1.0
        };
        let k = k * k * (3.0 - 2.0 * k);
        1.0 + (self.slow - 1.0) * k
    }

    /// How many seconds of race the shot takes up, at its speeds.
    pub fn race_seconds(&self) -> f32 {
        let n = (self.length * STEP_RATE).ceil() as usize;
        (0..n).map(|i| self.speed(i as f32 / STEP_RATE) / STEP_RATE).sum()
    }
}

fn event_named(name: &str) -> Option<EventKind> {
    Some(match name.to_ascii_lowercase().as_str() {
        "nationals" | "national" | "outdoor" => EventKind::Nationals,
        "supercross" | "sx" => EventKind::Supercross,
        "baja" => EventKind::Baja,
        "enduro" => EventKind::Enduro,
        "stunt" | "stunts" | "quarry" => EventKind::Stunt,
        _ => return None,
    })
}

/// The event a track's name says, when the shot doesn't.
fn event_of(track: &str) -> EventKind {
    let t = track.to_ascii_uppercase();
    if t.starts_with("SX") {
        EventKind::Supercross
    } else if t.starts_with("BAJA") {
        EventKind::Baja
    } else if t.starts_with("QUARRY") {
        EventKind::Stunt
    } else if ["AIRFIELD", "FARM", "OPENPIT", "SKILODGE", "TRAILER"].contains(&t.as_str()) {
        EventKind::Enduro
    } else {
        EventKind::Nationals
    }
}

fn parse_at(v: &str) -> Option<At> {
    let v = v.to_ascii_lowercase();
    if v == "start" || v == "gate" {
        return Some(At::Start);
    }
    // `jump`, `jump2`, `jump@30` (the first after 30 s), `jump2@30`.
    let (word, after) = match v.split_once('@') {
        Some((w, a)) => (w.to_string(), a.parse().ok()?),
        None => (v.clone(), 0.0),
    };
    if word == "pass" {
        return Some(At::Pass { after });
    }
    for (key, make) in [("jump", true), ("crash", false)] {
        if let Some(n) = word.strip_prefix(key) {
            let n = if n.is_empty() { 1 } else { n.parse().ok()? };
            return Some(if make { At::Jump { n: n.max(1), after } } else { At::Crash { n: n.max(1), after } });
        }
    }
    v.parse().ok().map(At::Clock)
}

fn parse_cam(v: &str) -> Option<Cam> {
    Some(match v.to_ascii_lowercase().as_str() {
        "chase" => Cam::Chase,
        "low" | "trackside" => Cam::Low,
        "side" | "dolly" => Cam::Side,
        "front" | "lead" => Cam::Front,
        "orbit" | "around" => Cam::Orbit,
        "heli" | "air" | "high" => Cam::Heli,
        "wheel" => Cam::Wheel,
        "pack" => Cam::Pack,
        "race" | "game" => Cam::Race,
        other => {
            let n: Vec<f32> = other.split(',').filter_map(|x| x.trim().parse().ok()).collect();
            match n[..] {
                [x, y, z] => Cam::Fixed(Vec3::new(x, y, z)),
                _ => return None,
            }
        }
    })
}

/// Reads a shot list: one shot a line as `key=value` words, `#` starting
/// a note. A line with no `cam`, `at` or `for` but list settings (`gap`,
/// `fade`, `repeat`, `preroll`) sets those. A shot takes the track,
/// event and riders of the shot before unless it says.
pub fn parse(text: &str) -> Result<(Settings, Vec<Shot>), String> {
    let mut settings = Settings::default();
    let mut shots: Vec<Shot> = Vec::new();
    for (i, raw) in text.lines().enumerate() {
        let line = i + 1;
        let body = raw.split('#').next().unwrap_or("").trim();
        if body.is_empty() {
            continue;
        }
        let mut shot = Shot::new(line);
        if let Some(last) = shots.last() {
            shot.track = last.track.clone();
            shot.event = last.event;
            shot.course = last.course;
            shot.riders = last.riders;
            shot.level = last.level;
        }
        let mut event_given = false;
        let mut is_shot = false;
        // `name="Two words"` keeps its spaces.
        let mut words = Vec::new();
        let mut rest = body;
        while !rest.is_empty() {
            rest = rest.trim_start();
            let Some(eq) = rest.find('=') else {
                return Err(format!("line {line}: \"{}\" wants key=value", rest.split_whitespace().next().unwrap_or(rest)));
            };
            let key = rest[..eq].trim().to_ascii_lowercase();
            let after = &rest[eq + 1..];
            let (value, next) = if let Some(q) = after.strip_prefix('"') {
                let end = q.find('"').unwrap_or(q.len());
                (&q[..end], q.get(end + 1..).unwrap_or(""))
            } else {
                let end = after.find(char::is_whitespace).unwrap_or(after.len());
                (&after[..end], &after[end..])
            };
            words.push((key, value.to_string()));
            rest = next;
        }
        for (key, value) in words {
            let bad = || format!("line {line}: {key}={value} isn't understood");
            let num = || value.parse::<f32>().map_err(|_| bad());
            match key.as_str() {
                "gap" => settings.gap = num()?.max(0.0),
                "fade" => settings.fade = num()?.max(0.0),
                "preroll" => settings.preroll = num()?.max(0.0),
                "repeat" | "loop" => settings.repeat = matches!(value.to_ascii_lowercase().as_str(), "yes" | "on" | "1" | "true"),
                "name" => shot.name = value,
                "track" => {
                    // A file's path stays whole; a name loses its `.ENV`.
                    let path = value.contains(['/', '\\']);
                    shot.track = if path { value.clone() } else { value.trim_end_matches(".ENV").trim_end_matches(".env").to_string() };
                    if !event_given {
                        shot.event = event_of(&shot.track);
                    }
                }
                "event" => {
                    shot.event = event_named(&value).ok_or_else(bad)?;
                    event_given = true;
                }
                "course" => shot.course = value.parse().map_err(|_| bad())?,
                "riders" => shot.riders = value.parse::<usize>().map_err(|_| bad())?.clamp(1, mm2_settings::RIDERS_MOST as usize),
                "level" => shot.level = value.parse::<usize>().map_err(|_| bad())?.clamp(1, 3) - 1,
                "at" => {
                    shot.at = parse_at(&value).ok_or_else(bad)?;
                    is_shot = true;
                }
                "for" | "length" => {
                    shot.length = num()?.max(0.5);
                    is_shot = true;
                }
                "cam" | "camera" => {
                    shot.cam = parse_cam(&value).ok_or_else(bad)?;
                    is_shot = true;
                }
                "rider" => shot.rider = value.parse().map_err(|_| bad())?,
                "dist" => shot.dist = Some(num()?),
                "height" => shot.height = Some(num()?),
                "side" => shot.side = Some(num()?),
                "fov" => shot.fov = Some(num()?.clamp(10.0, 120.0)),
                "slow" => shot.slow = num()?.clamp(0.05, 1.0),
                "slowat" | "slow_at" => shot.slow_at = Some(num()?.max(0.0)),
                "slowfor" | "slow_for" => shot.slow_for = Some(num()?.max(0.0)),
                "spin" => shot.spin = num()?,
                "view" => shot.view = value.parse().map_err(|_| bad())?,
                "weather" => shot.weather = Some(crate::graphics::weather(&value.to_ascii_lowercase()).ok_or_else(bad)?),
                "time" => {
                    let v = value.to_ascii_lowercase();
                    shot.hour = Some(crate::graphics::hour(&v).or_else(|| v.parse().ok().filter(|h| (0.0..=24.0).contains(h))).ok_or_else(bad)?);
                }
                "look" => {
                    shot.look = Some(match value.to_ascii_lowercase().as_str() {
                        "enhanced" | "new" => true,
                        "original" | "old" => false,
                        _ => return Err(bad()),
                    })
                }
                "bikes" => {
                    shot.mm1_bikes = match value.to_ascii_lowercase().as_str() {
                        "mm1" => true,
                        "mm2" => false,
                        _ => return Err(bad()),
                    }
                }
                "keep" => shot.keep = Some(value.to_ascii_lowercase()),
                "stand" => shot.stand = Some(value.to_ascii_lowercase()),
                _ => return Err(format!("line {line}: no such setting \"{key}\"")),
            }
        }
        if !is_shot {
            continue;
        }
        if shot.track.is_empty() {
            return Err(format!("line {line}: which track? (track=NAT03)"));
        }
        if shot.rider >= shot.riders {
            shot.rider = shot.riders - 1;
        }
        if shot.name.is_empty() {
            shot.name = format!("{} line {line}", shot.track);
        }
        shots.push(shot);
    }
    if shots.is_empty() {
        return Err("the shot list has no shots".into());
    }
    Ok((settings, shots))
}

/// The watched rider each step of a race run ahead, unseen, to find
/// where a shot starts and where its cameras stand.
#[derive(Debug, Clone, Copy, Default)]
pub struct Sample {
    pub time: f32,
    pub at: Vec3,
    pub velocity: Vec3,
    pub airborne: bool,
    pub crashed: bool,
}

/// A run's big jumps: (take-off, landing) race times, in the air at least
/// this long.
const BIG_JUMP: f32 = 0.7;

pub fn jumps(path: &[Sample]) -> Vec<(f32, f32)> {
    let mut out = Vec::new();
    let mut from: Option<f32> = None;
    for s in path {
        match (s.airborne && !s.crashed, from) {
            (true, None) => from = Some(s.time),
            (false, Some(f)) => {
                if s.time - f >= BIG_JUMP {
                    out.push((f, s.time));
                }
                from = None;
            }
            _ => {}
        }
    }
    out
}

pub fn crashes(path: &[Sample]) -> Vec<f32> {
    let mut out = Vec::new();
    let mut was = false;
    for s in path {
        if s.crashed && !was {
            out.push(s.time);
        }
        was = s.crashed;
    }
    out
}

/// How long before the rider is nearest a `pass` shot begins, s.
const PASS_LEAD: f32 = 2.5;

/// How far ahead of the shot's start a jump or crash shot begins, s.
const LEAD_IN: f32 = 1.3;

/// The race time the shot starts at, once `path` (from the gate, `lead`
/// being the gate's time) reaches far enough; `None` while it doesn't.
pub fn start_time(at: At, path: &[Sample], lead: f32, stand: Option<Vec3>) -> Option<f32> {
    match at {
        At::Start => Some((lead - 1.5).max(0.0)),
        At::Clock(c) => Some(lead + c.max(0.0)),
        At::Jump { n, after } => jumps(path)
            .into_iter()
            .filter(|&(t, _)| t >= lead + after + LEAD_IN)
            .nth(n - 1)
            .map(|(t, _)| t - LEAD_IN),
        At::Pass { after } => {
            // Nearest the place, on the first pass within 45 ft after
            // `after`: once the rider is past their nearest.
            let stand = stand?;
            let near = |s: &Sample| Vec3::new(s.at.x - stand.x, 0.0, s.at.z - stand.z).length();
            let from = path.partition_point(|s| s.time < lead + after + PASS_LEAD);
            let mut best: Option<(f32, f32)> = None;
            for s in &path[from.min(path.len())..] {
                let d = near(s);
                if d < 45.0 && best.is_none_or(|(bd, _)| d < bd) {
                    best = Some((d, s.time));
                } else if best.is_some() && d > 90.0 {
                    break;
                }
            }
            // Not known until the rider has gone on past.
            let (_, t) = best?;
            (path.last()?.time > t + 2.0).then_some(t - PASS_LEAD)
        }
        At::Crash { n, after } => crashes(path)
            .into_iter()
            .filter(|&t| t >= lead + after + LEAD_IN + 0.7)
            .nth(n - 1)
            .map(|t| t - LEAD_IN - 0.7),
    }
}

/// The rider's sample nearest race time `t`.
pub fn sample_at(path: &[Sample], t: f32) -> Option<Sample> {
    let i = path.partition_point(|s| s.time < t);
    path.get(i.min(path.len().saturating_sub(1))).copied()
}

/// Smooths towards a target: the part of the way covered in `dt`
/// seconds with `lag` seconds' time constant.
fn ease(lag: f32, dt: f32) -> f32 {
    if lag <= 0.0 {
        1.0
    } else {
        1.0 - (-dt / lag).exp()
    }
}

fn flat(v: Vec3) -> Vec3 {
    Vec3::new(v.x, 0.0, v.z).normalize_or(Vec3::Z)
}

/// Whether the ground leaves a clear view from `a` to `b`.
fn clear(a: Vec3, b: Vec3, scene: &Scene) -> bool {
    const STEPS: usize = 24;
    (1..STEPS).all(|i| {
        let p = a.lerp(b, i as f32 / STEPS as f32);
        (scene.height)(p.x, p.z) < p.y - 0.3
    }) && !(scene.solid)(a, b)
}

/// What the cameras need of the track: the ground's height at `x`, `z`,
/// and whether a track object stands between two places.
pub struct Scene<'a> {
    pub height: &'a dyn Fn(f32, f32) -> f32,
    pub solid: &'a dyn Fn(Vec3, Vec3) -> bool,
}

/// The film camera of one shot.
pub struct Director {
    pub shot: Shot,
    /// Where the camera stands for the cameras that stand still.
    stand: Option<Vec3>,
    /// Where a standing camera looks while the rider is far from it: the
    /// spot it was set beside.
    look: Option<Vec3>,
    eye: Vec3,
    target: Vec3,
    /// The rider's way, smoothed, so a wobble doesn't swing the camera.
    way: Vec3,
    started: bool,
    /// What the eye and target were eased about last step.
    base: Vec3,
}

/// What the director sees of the race each step.
pub struct View<'a> {
    /// The watched rider.
    pub at: Vec3,
    pub velocity: Vec3,
    pub forward: Vec3,
    /// Every rider's place.
    pub riders: &'a [Vec3],
}

impl Director {
    /// `start` is the shot's starting race time and `path` the rider's
    /// run ahead, for the cameras that stand still.
    pub fn new(shot: Shot, path: &[Sample], start: f32, scene: &Scene, kept: Option<(Vec3, Option<Vec3>)>) -> Director {
        let mut look = kept.and_then(|k| k.1);
        let stand = match shot.cam {
            _ if kept.is_some() => kept.map(|k| k.0),
            Cam::Low => {
                // Beside where the rider will be a little past halfway
                // through, a jump's top for a jump shot; of the places
                // round there, the one that sees most of the shot over
                // the ground's humps.
                let mid = match shot.at {
                    At::Jump { .. } => start + LEAD_IN + 0.35,
                    _ => start + shot.race_seconds() * 0.55,
                };
                let seen: Vec<Vec3> = path
                    .iter()
                    .filter(|s| s.time >= start && s.time <= start + shot.race_seconds())
                    .step_by(6)
                    .map(|s| s.at + Vec3::Y * 1.5)
                    .collect();
                sample_at(path, mid).map(|s| {
                    look = Some(s.at + Vec3::Y * 2.0);
                    let way = flat(s.velocity);
                    let side = way.cross(Vec3::Y).normalize_or(Vec3::X);
                    let (d, h, ahead) = (shot.side.unwrap_or(22.0), shot.height.unwrap_or(3.0), shot.dist.unwrap_or(4.0));
                    let place = |k: f32, lift: f32| {
                        let mut p = s.at + side * d * k + way * ahead;
                        p.y = (scene.height)(p.x, p.z) + h + lift;
                        p
                    };
                    let mut best = (place(1.0, 0.0), -1.0f32);
                    // The side asked first, then nearer, further, higher,
                    // and the other side last.
                    for (k, lift) in [(1.0, 0.0), (0.7, 0.0), (1.4, 0.0), (1.0, 4.0), (0.7, 4.0), (1.4, 6.0), (1.0, 10.0), (-1.0, 0.0), (-1.0, 4.0), (-1.4, 8.0)] {
                        let p = place(k, lift);
                        // Not inside or under a track object.
                        if (scene.solid)(p + Vec3::Y * 40.0, p) {
                            continue;
                        }
                        let score = seen.iter().filter(|&&q| clear(p, q, scene)).count() as f32 / seen.len().max(1) as f32;
                        // A higher or other-side place has to see clearly more.
                        let cost = lift * 0.01 + if k < 0.0 { 0.05 } else { 0.0 };
                        if score - cost > best.1 + 1e-3 {
                            best = (p, score - cost);
                        }
                        if score >= 0.97 {
                            break;
                        }
                    }
                    best.0
                })
            }
            Cam::Fixed(p) => Some(p),
            _ => None,
        };
        Director { shot, stand, look, eye: Vec3::ZERO, target: Vec3::ZERO, way: Vec3::Z, started: false, base: Vec3::ZERO }
    }

    /// Where the camera stands, for the cameras that stand still.
    pub fn stand(&self) -> Option<(Vec3, Option<Vec3>)> {
        self.stand.map(|p| (p, self.look))
    }

    /// The camera's eye and target (game coordinates) and field of view
    /// after `dt` seconds of race. `game` is the race camera's own.
    pub fn camera(&mut self, v: &View, game: (Vec3, Vec3), game_fov: f32, t: f32, dt: f32, scene: &Scene) -> (Vec3, Vec3, f32) {
        let s = &self.shot;
        let going = if v.velocity.length() > 6.0 { flat(v.velocity) } else { flat(v.forward) };
        if !self.started {
            self.way = going;
        } else {
            self.way = flat(self.way.lerp(going, ease(0.6, dt)));
        }
        let way = self.way;
        let side = way.cross(Vec3::Y).normalize_or(Vec3::X);
        let at = v.at + Vec3::Y * 2.0;
        let (eye, target, lag_eye, lag_target, fov) = match s.cam {
            Cam::Race => (game.0, game.1, 0.0, 0.0, game_fov),
            Cam::Chase => (
                at - way * s.dist.unwrap_or(15.0) + Vec3::Y * s.height.unwrap_or(5.0) + side * s.side.unwrap_or(0.0),
                at + way * 8.0,
                0.25,
                0.12,
                70.0,
            ),
            Cam::Side => (
                at + side * s.side.unwrap_or(13.0) - way * s.dist.unwrap_or(2.0) + Vec3::Y * s.height.unwrap_or(2.0),
                at + way * 3.0,
                0.3,
                0.12,
                60.0,
            ),
            Cam::Front => (
                at + way * s.dist.unwrap_or(14.0) + Vec3::Y * s.height.unwrap_or(3.0) + side * s.side.unwrap_or(3.0),
                at,
                0.3,
                0.1,
                60.0,
            ),
            Cam::Orbit => {
                let a = (s.side.unwrap_or(-60.0) + s.spin * t).to_radians();
                let d = s.dist.unwrap_or(14.0);
                (at + (-way * a.cos() + side * a.sin()) * d + Vec3::Y * s.height.unwrap_or(4.0), at, 0.2, 0.08, 62.0)
            }
            Cam::Heli => (
                at - way * s.dist.unwrap_or(30.0) + side * s.side.unwrap_or(12.0) + Vec3::Y * s.height.unwrap_or(32.0),
                at + way * 10.0,
                0.6,
                0.2,
                58.0,
            ),
            Cam::Wheel => (
                v.at - way * s.dist.unwrap_or(9.0) + side * s.side.unwrap_or(4.0) + Vec3::Y * s.height.unwrap_or(-0.5),
                at + way * 12.0,
                0.12,
                0.08,
                78.0,
            ),
            Cam::Pack => {
                // The middle of the riders within 80 ft, the watched one
                // counting twice.
                let near: Vec<Vec3> = v.riders.iter().copied().filter(|p| p.distance(v.at) < 80.0).collect();
                let mid = (near.iter().copied().sum::<Vec3>() + v.at) / (near.len() + 1) as f32 + Vec3::Y * 2.0;
                (
                    mid - way * s.dist.unwrap_or(40.0) + Vec3::Y * s.height.unwrap_or(16.0) + side * s.side.unwrap_or(0.0),
                    mid + way * 10.0,
                    0.5,
                    0.25,
                    60.0,
                )
            }
            Cam::Low | Cam::Fixed(_) => {
                let p = self.stand.unwrap_or(at - way * 20.0 + Vec3::Y * 3.0);
                // The spot it was set beside while the rider is far off.
                let at = match self.look {
                    Some(l) if l.distance(at) > 110.0 => l,
                    _ => at,
                };
                // Zoomed in a little on a rider far off.
                let far = p.distance(at);
                let fov = (55.0 * (40.0 / far.max(1.0)).powf(0.35)).clamp(30.0, 65.0);
                (p, at, 0.0, if self.look.is_some() { 0.3 } else { 0.08 }, fov)
            }
        };
        let fov = s.fov.unwrap_or(fov);
        // A moving camera rises over a hump that would hide the rider.
        let moving = !matches!(s.cam, Cam::Race | Cam::Low | Cam::Fixed(_));
        let eye = match moving {
            true => [0.0, 2.0, 4.0, 7.0, 11.0, 16.0]
                .iter()
                .map(|&lift| eye + Vec3::Y * lift)
                .find(|&e| clear(e, at, scene))
                .unwrap_or(eye + Vec3::Y * 16.0),
            false => eye,
        };
        // A camera going with the rider eases its place about them, not
        // in the world, so a fast bike never runs into it.
        let base = if moving { at } else { Vec3::ZERO };
        if !self.started {
            self.eye = eye;
            self.target = target;
            self.started = true;
        } else {
            let (from_eye, from_target) = (self.eye - self.base, self.target - self.base);
            self.eye = base + from_eye.lerp(eye - base, ease(lag_eye, dt));
            self.target = base + from_target.lerp(target - base, ease(lag_target, dt));
        }
        self.base = base;
        // Never in the ground.
        let floor = (scene.height)(self.eye.x, self.eye.z) + 0.8;
        if self.eye.y < floor {
            self.eye.y = floor;
        }
        (self.eye, self.target, fov)
    }
}

/// Where trailer mode is in its list.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Phase {
    /// The shot's track is loading (black).
    Loading,
    /// The race runs unseen for `left` seconds more (black).
    Preroll { left: f32 },
    /// The shot shows, `t` seconds in.
    Showing { t: f32 },
    /// Black between shots, `left` seconds more.
    Gap { left: f32 },
}

pub struct Trailer {
    pub settings: Settings,
    pub shots: Vec<Shot>,
    /// The shot playing.
    pub index: usize,
    pub phase: Phase,
    pub director: Option<Director>,
    /// Real time not yet taken in whole steps.
    owed: f32,
    /// The race time the shot shows from.
    pub start: f32,
    /// Standing cameras' places kept by name (`keep=`).
    pub stands: std::collections::HashMap<String, (Vec3, Option<Vec3>)>,
}

impl Trailer {
    pub fn new(settings: Settings, shots: Vec<Shot>) -> Trailer {
        Trailer { settings, shots, index: 0, phase: Phase::Loading, director: None, owed: 0.0, start: 0.0, stands: Default::default() }
    }

    pub fn shot(&self) -> &Shot {
        &self.shots[self.index.min(self.shots.len() - 1)]
    }

    /// How many steps of the game's clock this frame of `real` seconds
    /// gets: one a frame at 60 frames a second (none on the in-between
    /// frames of a faster screen), so every showing is the same; a slow
    /// frame still only gets one.
    pub fn steps(&mut self, real: f32) -> usize {
        self.owed = (self.owed + real).min(2.0 / STEP_RATE);
        // A little early counts, so a 59.9 Hz screen doesn't drop steps.
        if self.owed >= 0.8 / STEP_RATE {
            self.owed = (self.owed - 1.0 / STEP_RATE).max(0.0);
            1
        } else {
            0
        }
    }

    /// On to the next shot (the right arrow).
    pub fn skip(&mut self) {
        if matches!(self.phase, Phase::Showing { .. } | Phase::Preroll { .. }) {
            self.phase = Phase::Gap { left: 0.0 };
        }
    }

    /// How black the picture is, 0 to 1.
    pub fn black(&self) -> f32 {
        match self.phase {
            Phase::Showing { t } => {
                let fade = self.settings.fade.max(1e-3);
                let length = self.shot().length;
                let into = (t / fade).clamp(0.0, 1.0);
                let out = ((length - t) / fade).clamp(0.0, 1.0);
                1.0 - into.min(out)
            }
            _ => 1.0,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_default_list_reads() {
        let (settings, shots) = parse(DEFAULT_SHOTS).unwrap();
        assert!(shots.len() >= 10);
        assert!(settings.gap > 0.0);
        for s in &shots {
            assert!(!s.track.is_empty(), "{s:?}");
            assert!(s.rider < s.riders);
        }
    }

    #[test]
    fn shots_take_the_track_before_and_settings_read() {
        let text = "gap=2 fade=0.5\ntrack=SX08 at=start for=6 cam=pack name=\"Gate drop\"\nat=jump2@10 cam=low slow=0.3 slowat=1.2 slowfor=1.5\n";
        let (settings, shots) = parse(text).unwrap();
        assert_eq!(settings.gap, 2.0);
        assert_eq!(settings.fade, 0.5);
        assert_eq!(shots.len(), 2);
        assert_eq!(shots[0].name, "Gate drop");
        assert_eq!(shots[0].event, EventKind::Supercross);
        assert_eq!(shots[1].track, "SX08");
        assert_eq!(shots[1].at, At::Jump { n: 2, after: 10.0 });
        assert_eq!(shots[1].cam, Cam::Low);
        assert!(shots[1].speed(0.0) > 0.99);
        assert!((shots[1].speed(2.0) - 0.3).abs() < 1e-4);
        assert!(shots[1].speed(4.0) > 0.99);
    }

    #[test]
    fn the_new_keys_read() {
        let text = "track=NAT05 at=16 cam=low keep=Ruts look=original weather=rain time=dusk bikes=mm1\nat=pass@180 cam=low stand=ruts\ntrack=C:/Tracks/MY.ENV at=start\n";
        let (_, shots) = parse(text).unwrap();
        assert_eq!(shots[0].keep.as_deref(), Some("ruts"));
        assert_eq!(shots[0].look, Some(false));
        assert_eq!(shots[0].weather, Some(crate::graphics::Weather::Rain));
        assert_eq!(shots[0].hour, Some(18.0));
        assert!(shots[0].mm1_bikes);
        assert_eq!(shots[1].at, At::Pass { after: 180.0 });
        assert_eq!(shots[1].stand.as_deref(), Some("ruts"));
        assert_eq!(shots[2].track, "C:/Tracks/MY.ENV");
    }

    #[test]
    fn a_pass_starts_before_the_rider_is_nearest() {
        let path: Vec<Sample> = (0..3000)
            .map(|i| {
                let t = i as f32 / 60.0;
                Sample { time: t, at: Vec3::new(t * 40.0, 0.0, 0.0), ..Default::default() }
            })
            .collect();
        let s = start_time(At::Pass { after: 0.0 }, &path, 0.0, Some(Vec3::new(1000.0, 0.0, 10.0))).unwrap();
        assert!((s - (25.0 - PASS_LEAD)).abs() < 0.05, "{s}");
    }

    #[test]
    fn mistakes_name_the_line() {
        let e = parse("track=NAT03 at=start\ntrack=NAT03 cam=sideways\n").unwrap_err();
        assert!(e.contains("line 2"), "{e}");
        assert!(parse("# nothing\n").is_err());
    }

    #[test]
    fn jumps_and_starts_are_found() {
        let path: Vec<Sample> = (0..600)
            .map(|i| {
                let t = i as f32 / 60.0;
                Sample { time: t, airborne: (5.0..6.0).contains(&t) || (7.0..7.3).contains(&t), ..Default::default() }
            })
            .collect();
        assert_eq!(jumps(&path).len(), 1);
        let s = start_time(At::Jump { n: 1, after: 0.0 }, &path, 3.0, None).unwrap();
        assert!((s - (5.0 - LEAD_IN)).abs() < 0.02);
        assert_eq!(start_time(At::Jump { n: 2, after: 0.0 }, &path, 3.0, None), None);
        assert_eq!(start_time(At::Clock(4.0), &path, 3.0, None), Some(7.0));
    }

    #[test]
    fn steps_come_one_a_frame_at_60_and_every_other_at_120() {
        let (settings, shots) = parse("track=NAT03 at=start").unwrap();
        let mut t = Trailer::new(settings, shots);
        assert_eq!((0..60).map(|_| t.steps(1.0 / 60.0)).sum::<usize>(), 60);
        assert_eq!((0..120).map(|_| t.steps(1.0 / 120.0)).sum::<usize>(), 60);
        assert_eq!((0..30).map(|_| t.steps(1.0 / 30.0)).sum::<usize>(), 30);
    }
}
