//! Dakar mode (an extra, not the original's): a rally stage over a big
//! desert with a roadbook. The stage's track file carries `<course>.dkr`
//! (written by `mm2_course::free::dakar`): its waypoints, roadbook notes
//! and speed zones. The riding is the game's own; these are the rules and
//! the tablet on the screen.
//!
//! * Riders leave one after another, half of the field ahead of the
//!   player and already on the way. Everyone is timed from their own start.
//! * A waypoint counts within [`REACH`] of it, in order. Reaching a later
//!   one first misses those between, each [`MISSED`] seconds.
//! * In a speed zone each second over the limit adds [`SPEEDING`] seconds.
//! * The finish counts once half of the waypoints have been reached.

use crate::ui::{Gfx, Ui};
use glam::Vec3;
use mm2_formats::scn;
use std::sync::Arc;

/// How near a waypoint counts, ft (90 m, as the rally's tablets have it).
pub const REACH: f32 = 295.0;
/// How near a hidden waypoint must be for the tablet and the arrow to
/// show it, ft (800 m).
pub const SEEN: f32 = 2625.0;
/// Seconds added for each waypoint missed.
pub const MISSED: f32 = 60.0;
/// Seconds added for each second over a speed zone's limit, and how far
/// over it, km/h, is let go.
pub const SPEEDING: f32 = 5.0;
const LEEWAY: f32 = 4.0;
/// Seconds between one rider's start and the next's.
const INTERVAL: f32 = 5.0;
/// The ground a rider covers between two starts, ft: how far apart those
/// already on the way stand.
const SPACING: f32 = 420.0;
/// The pace the riders still out are timed at to the finish, ft/s.
const PACE: f32 = 80.0;
const KMH: f32 = 1.097_28;
const KM: f32 = 3280.84;

/// The Dakar extra is on.
pub fn on() -> bool {
    crate::tweaks::more().dakar
}

/// Whether `path` is one of the Dakar stages' files.
pub fn is_stage(path: &std::path::Path) -> bool {
    path.file_stem()
        .and_then(|s| s.to_str())
        .is_some_and(|s| mm2_course::free::dakar::STAGES.iter().any(|d| d.file.eq_ignore_ascii_case(s)))
}

#[derive(Debug, Clone, PartialEq)]
pub struct Waypoint {
    /// Not in the roadbook: shown only once near.
    pub hidden: bool,
    pub at: [f32; 2],
    pub along: f32,
}

/// A roadbook note.
#[derive(Debug, Clone, PartialEq)]
pub struct Note {
    pub along: f32,
    /// The heading after it, degrees from north.
    pub cap: f32,
    /// The turn, degrees, + to the right.
    pub turn: f32,
    pub danger: u8,
    /// `P` a piste, else off it.
    pub track: char,
    pub text: String,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Zone {
    pub from: f32,
    pub to: f32,
    /// km/h.
    pub limit: f32,
}

/// A stage as its `.dkr` gives it.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Book {
    pub length: f32,
    pub finish: f32,
    pub waypoints: Vec<Waypoint>,
    pub notes: Vec<Note>,
    pub zones: Vec<Zone>,
}

impl Book {
    pub fn parse(text: &str) -> Option<Book> {
        let ini = scn::Ini::parse(text);
        let s = ini.section("Dakar")?;
        let num = |k: &str| s.get(k).and_then(|v| v.trim().parse::<f32>().ok());
        let rows = |count: &str, name: &str| -> Vec<Vec<String>> {
            (1..=num(count).unwrap_or(0.0) as usize)
                .filter_map(|k| s.get(&format!("{name}{k}")))
                .map(|v| v.split(',').map(|p| p.trim().to_string()).collect())
                .collect()
        };
        let f = |r: &[String], k: usize| r.get(k).and_then(|v| v.parse::<f32>().ok()).unwrap_or(0.0);
        let book = Book {
            length: num("Length")?,
            finish: num("Finish")?,
            waypoints: rows("Waypoints", "Waypoint")
                .iter()
                .map(|r| Waypoint { hidden: r.first().is_some_and(|k| k == "M"), at: [f(r, 1), f(r, 2)], along: f(r, 3) })
                .collect(),
            notes: rows("Notes", "Note")
                .iter()
                .map(|r| Note {
                    along: f(r, 0),
                    cap: f(r, 1),
                    turn: f(r, 2),
                    danger: f(r, 3) as u8,
                    track: r.get(4).and_then(|t| t.chars().next()).unwrap_or('H'),
                    text: r.get(5).cloned().unwrap_or_default(),
                })
                .collect(),
            zones: rows("Zones", "Zone").iter().map(|r| Zone { from: f(r, 0), to: f(r, 1), limit: f(r, 2) }).collect(),
        };
        (book.length > 0.0 && !book.waypoints.is_empty()).then_some(book)
    }
}

/// How one rider's stage goes.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Rider {
    /// When this rider started, race clock; less than 0 when already on
    /// the way as the player starts.
    pub start: f32,
    /// How far round the route, ft.
    pub along: f32,
    /// The furthest of it, so waiting at the finish line isn't the end.
    place: usize,
    /// The next waypoint, and how many were reached and missed.
    pub next: usize,
    pub reached: usize,
    pub missed: usize,
    /// Seconds added.
    pub penalty: f32,
    /// Over a speed zone's limit just now.
    pub speeding: bool,
    /// The whole time, penalties and all, once finished.
    pub total: Option<f32>,
}

#[derive(Debug, Clone)]
pub struct Stage {
    pub book: Arc<Book>,
    /// The route, evenly spaced points on the ground.
    route: Arc<Vec<[f32; 2]>>,
    pub riders: Vec<Rider>,
    /// The last thing to tell the player and how many there have been, for
    /// the race display.
    pub said: (String, usize),
}

impl Stage {
    pub fn new(book: Arc<Book>, route: Vec<[f32; 2]>, riders: usize) -> Option<Stage> {
        (route.len() > 10).then(|| Stage { book, route: Arc::new(route), riders: vec![Rider::default(); riders], said: Default::default() })
    }

    /// Back to the start, everyone's start times kept.
    pub fn restart(&mut self) {
        for r in &mut self.riders {
            *r = Rider { start: r.start, ..Default::default() };
        }
    }

    /// Where on the route rider `k` places ahead starts: the place and the
    /// way it faces.
    pub fn ahead(&self, k: usize) -> ([f32; 2], [f32; 2]) {
        let step = self.book.length / self.route.len() as f32;
        let i = ((k as f32 * SPACING / step) as usize) % self.route.len();
        let (a, b) = (self.route[i], self.route[(i + 1) % self.route.len()]);
        let l = ((b[0] - a[0]).powi(2) + (b[1] - a[1]).powi(2)).sqrt().max(1e-3);
        (a, [(b[0] - a[0]) / l, (b[1] - a[1]) / l])
    }

    /// Rider `i` leaves `places` starts after the player (before, below 0).
    pub fn leaves(&mut self, i: usize, places: i32) {
        self.riders[i].start = places as f32 * INTERVAL;
    }

    /// The speed limit where rider `i` is, km/h.
    pub fn limit(&self, i: usize) -> Option<f32> {
        let a = self.riders[i].along;
        self.book.zones.iter().find(|z| (z.from..z.to).contains(&a)).map(|z| z.limit)
    }

    /// The limit computer rider `i` keeps to: the zone's, from 200 ft
    /// before it so there is room to slow down.
    pub fn slowed(&self, i: usize) -> Option<f32> {
        self.zone_near(i, 200.0).map(|z| z.limit)
    }

    /// A zone coming up within `ahead` ft of rider `i`, or the one it is in.
    pub fn zone_near(&self, i: usize, ahead: f32) -> Option<&Zone> {
        let a = self.riders[i].along;
        self.book.zones.iter().find(|z| a < z.to && a > z.from - ahead)
    }

    /// Whether the finish line counts for rider `i` yet.
    pub fn open(&self, i: usize) -> bool {
        self.riders[i].reached * 2 >= self.book.waypoints.len()
    }

    /// Rider `i`'s time so far at race clock `clock`, with penalties.
    pub fn time(&self, i: usize, clock: f32) -> f32 {
        let r = &self.riders[i];
        r.total.unwrap_or((clock - r.start).max(0.0) + r.penalty)
    }

    /// What `time` is likely to come to at the finish: for the order of
    /// riders still out.
    pub fn likely(&self, i: usize, clock: f32) -> f32 {
        let r = &self.riders[i];
        r.total.unwrap_or(clock - r.start + r.penalty + (self.book.finish - r.along).max(0.0) / PACE)
    }

    /// A rider waits for its start.
    pub fn held(&self, i: usize, clock: f32) -> bool {
        self.riders.get(i).is_some_and(|r| clock < r.start)
    }

    /// The nearest route point to `at`, looked for near point `from`, or
    /// everywhere when the rider is far off from there.
    fn place(&self, from: usize, at: [f32; 2]) -> usize {
        let n = self.route.len();
        let d = |i: usize| (self.route[i][0] - at[0]).powi(2) + (self.route[i][1] - at[1]).powi(2);
        let step = self.book.length / n as f32;
        let reach = (1500.0 / step) as usize;
        // Not back over the start, nor on past the finish to it.
        let near = (from.saturating_sub(reach)..(from + reach).min(n)).min_by(|&a, &b| d(a).total_cmp(&d(b))).unwrap_or(from);
        if d(near) < 1200.0 * 1200.0 {
            return near;
        }
        (0..n).min_by(|&a, &b| d(a).total_cmp(&d(b))).unwrap_or(near)
    }

    /// Moves rider `i` on by `dt` s, at `at` and `speed` ft/s.
    pub fn step(&mut self, i: usize, at: Vec3, speed: f32, dt: f32, player: bool) {
        if self.riders[i].total.is_some() {
            return;
        }
        let here = [at.x, at.z];
        let place = self.place(self.riders[i].place, here);
        let step = self.book.length / self.route.len() as f32;
        let (book, r) = (self.book.clone(), &mut self.riders[i]);
        r.place = place;
        // The start stands just past the finish line, at the loop's end.
        r.along = place as f32 * step;
        let near = |w: &Waypoint| (w.at[0] - here[0]).hypot(w.at[1] - here[1]) < REACH;
        if let Some(k) = (r.next..book.waypoints.len()).find(|&k| near(&book.waypoints[k])) {
            let missed = k - r.next;
            r.missed += missed;
            r.penalty += missed as f32 * MISSED;
            r.reached += 1;
            r.next = k + 1;
            if player {
                self.said.1 += 1;
                self.said.0 = match missed {
                    0 => format!("Waypoint {} of {}", k + 1, book.waypoints.len()),
                    1 => format!("Waypoint missed: +{}", short(MISSED)),
                    n => format!("{n} waypoints missed: +{}", short(MISSED * n as f32)),
                };
            }
        }
        let limit = book.zones.iter().find(|z| (z.from..z.to).contains(&r.along)).map(|z| z.limit);
        r.speeding = limit.is_some_and(|l| speed * KMH > l + LEEWAY);
        if r.speeding {
            r.penalty += SPEEDING * dt;
        }
    }

    /// Rider `i` crossed the finish line at `clock`: its whole time.
    pub fn finish(&mut self, i: usize, clock: f32) -> f32 {
        let left = self.book.waypoints.len() - self.riders[i].next;
        let r = &mut self.riders[i];
        r.missed += left;
        r.penalty += left as f32 * MISSED;
        r.next += left;
        r.speeding = false;
        r.along = self.book.finish;
        let total = (clock - r.start).max(0.0) + r.penalty;
        r.total = Some(total);
        total
    }

    /// Rider `i` is timed in from where it is, the player being home.
    pub fn time_in(&mut self, i: usize, clock: f32) -> f32 {
        let total = self.likely(i, clock);
        self.riders[i].total = Some(total);
        total
    }

    /// Where the player's arrow points: the next waypoint once it can be
    /// seen, the next note's place until then, the finish past the last.
    pub fn aim(&self, i: usize, at: Vec3) -> [f32; 2] {
        let r = &self.riders[i];
        let Some(w) = self.book.waypoints.get(r.next) else {
            return self.point(self.book.finish);
        };
        if !w.hidden || (w.at[0] - at.x).hypot(w.at[1] - at.z) < SEEN {
            return w.at;
        }
        let next = self.book.notes.iter().find(|n| n.along > r.along + 60.0).map_or(w.along, |n| n.along.min(w.along));
        self.point(next)
    }

    fn point(&self, along: f32) -> [f32; 2] {
        let n = self.route.len();
        self.route[((along / self.book.length * n as f32) as usize).min(n - 1)]
    }

    /// The waypoint the tablet shows and how far it is, ft.
    fn shown(&self, i: usize, at: Vec3) -> Option<(usize, f32)> {
        let k = self.riders[i].next;
        let w = self.book.waypoints.get(k)?;
        let d = (w.at[0] - at.x).hypot(w.at[1] - at.z);
        (d < SEEN).then_some((k, d))
    }
}

/// Seconds as `1:05`.
pub fn short(s: f32) -> String {
    let s = s.max(0.0).round() as u32;
    format!("{}:{:02}", s / 60, s % 60)
}

/// A direction's heading, degrees from north (+z) clockwise.
fn heading(d: Vec3) -> f32 {
    d.x.atan2(d.z).to_degrees().rem_euclid(360.0)
}

// ---------------------------------------------------------------------
// The tablet, on the 640×480 screen.

/// Its place: x, y, width, height.
const TABLET: [f32; 4] = [514.0, 130.0, 120.0, 214.0];
const CASE: [f32; 4] = [0.07, 0.07, 0.08, 0.92];
const PAPER: [f32; 4] = [0.93, 0.91, 0.84, 0.95];
const PAPER_NOW: [f32; 4] = [1.0, 0.95, 0.62, 0.98];
const INK: [f32; 4] = [0.08, 0.08, 0.1, 1.0];
const RED: [f32; 4] = [0.82, 0.1, 0.08, 1.0];
const PALE: [f32; 4] = [0.92, 0.93, 0.9, 1.0];
const LIME: [f32; 4] = [0.72, 0.86, 0.36, 1.0];

/// Writes `text` with its left edge at `x`, or centred on it, or ending
/// there (`align` 0, 0.5, 1), no wider than `room`.
#[allow(clippy::too_many_arguments)]
fn write(ui: &mut Ui, gfx: &mut Gfx, text: &str, cell: f32, bold: bool, x: f32, y: f32, room: f32, align: f32, colour: [f32; 4]) {
    if let Some(t) = ui.cell_text(gfx, text, cell, bold) {
        let (w, h) = gfx.sprites.size(t);
        let (w, h) = (w as f32, h as f32);
        let fit = (room / w).min(1.0);
        gfx.sprites.quad(t, [0.0, 0.0, 1.0, 1.0], [x - w * fit * align, y + h * (1.0 - fit) / 2.0, w * fit, h * fit], colour);
    }
}

/// A filled arrow head at `tip`, pointing `angle` radians right of up.
fn arrow_head(ui: &mut Ui, gfx: &mut Gfx, tip: [f32; 2], angle: f32, size: f32, colour: [f32; 4]) {
    let (s, c) = angle.sin_cos();
    // Rows of shorter lines from the base to the tip.
    let rows = 8;
    for k in 0..rows {
        let t = (k as f32 + 0.5) / rows as f32;
        let (back, half) = (size * t, size * 0.55 * t);
        let m = [tip[0] - s * back, tip[1] + c * back];
        ui.line(gfx, [m[0] - c * half, m[1] - s * half], [m[0] + c * half, m[1] + s * half], size / rows as f32 * 1.3, colour);
    }
}

/// The note's little drawing (a "tulip"): in from the dot at the bottom,
/// out along the arrow. Solid on a piste, broken off it.
fn tulip(ui: &mut Ui, gfx: &mut Gfx, [x, y, w, h]: [f32; 4], note: &Note) {
    let mid = [x + w / 2.0, y + h * 0.52];
    let foot = [mid[0], y + h - 4.0];
    let a = note.turn.clamp(-150.0, 150.0).to_radians();
    let reach = h * 0.36;
    let tip = [mid[0] + a.sin() * reach, mid[1] - a.cos() * reach];
    let mut stroke = |a: [f32; 2], b: [f32; 2]| {
        let parts = if note.track == 'P' { 1 } else { 3 };
        for k in 0..parts {
            let (t0, t1) = (k as f32 / parts as f32, (k as f32 + if parts == 1 { 1.0 } else { 0.62 }) / parts as f32);
            let at = |t: f32| [a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t];
            ui.line(gfx, at(t0), at(t1), 1.8, INK);
        }
    };
    stroke(foot, mid);
    stroke(mid, [tip[0] - a.sin() * 4.0, tip[1] + a.cos() * 4.0]);
    ui.fill(gfx, [foot[0] - 2.0, foot[1] - 2.0, 4.0, 4.0], INK);
    arrow_head(ui, gfx, tip, a, 7.0, INK);
}

/// Draws the tablet: heading and speed on top, the next three notes, the
/// waypoint at the bottom.
pub fn draw(ui: &mut Ui, gfx: &mut Gfx, race: &crate::race::Race) {
    let Some(stage) = &race.dakar else { return };
    let i = race.player;
    let bike = &race.racers[i].bike;
    let r = &stage.riders[i];
    if r.total.is_some() {
        return draw_results(ui, gfx, race, stage);
    }
    let [x, y, w, h] = TABLET;
    let zone = stage.zone_near(i, 900.0);
    ui.fill(gfx, [x, y, w, h], CASE);
    // The top: heading, and the speed (or the limit, in a zone).
    let cap = heading(bike.forward());
    write(ui, gfx, "CAP", 9.0, false, x + 5.0, y + 3.0, 24.0, 0.0, PALE);
    write(ui, gfx, &format!("{cap:03.0}"), 19.0, true, x + 5.0, y + 10.0, 40.0, 0.0, LIME);
    let kmh = bike.linear_speed() * KMH;
    write(ui, gfx, "KM/H", 9.0, false, x + w - 5.0, y + 3.0, 30.0, 1.0, PALE);
    let fast = if r.speeding { [1.0, 0.35, 0.3, 1.0] } else { PALE };
    write(ui, gfx, &format!("{kmh:.0}"), 19.0, true, x + w - 5.0, y + 10.0, 40.0, 1.0, fast);
    write(ui, gfx, &format!("{:.2}", r.along / KM), 13.0, true, x + w / 2.0, y + 13.0, 40.0, 0.5, PALE);
    // The notes: the next one, bright, and the two after it.
    let first = stage.book.notes.iter().position(|n| n.along > r.along + 15.0).unwrap_or(stage.book.notes.len());
    let row = 49.0;
    for k in 0..3 {
        let top = y + 31.0 + k as f32 * (row + 2.0);
        ui.fill(gfx, [x + 3.0, top, w - 6.0, row], if k == 0 { PAPER_NOW } else { PAPER });
        let Some(n) = stage.book.notes.get(first + k) else { continue };
        tulip(ui, gfx, [x + 4.0, top + 1.0, 38.0, row - 2.0], n);
        ui.fill(gfx, [x + 43.0, top + 2.0, 0.6, row - 4.0], [0.4, 0.38, 0.34, 1.0]);
        let left = x + 47.0;
        let room = w - 53.0;
        // How far to the next; the rest by their place on the stage.
        let far = if k == 0 {
            let m = (n.along - r.along).max(0.0) / KM * 1000.0;
            if m < 1000.0 { format!("{:.0} m", (m / 10.0).round() * 10.0) } else { format!("{:.1} km", m / 1000.0) }
        } else {
            format!("{:.2}", n.along / KM)
        };
        write(ui, gfx, &far, 15.0, true, left, top + 1.0, room, 0.0, INK);
        write(ui, gfx, &format!("CAP {:03.0}", n.cap.rem_euclid(360.0)), 11.0, false, left, top + 16.0, room, 0.0, INK);
        let marks = "!".repeat(n.danger as usize);
        let mut at = left;
        if !marks.is_empty() {
            write(ui, gfx, &marks, 15.0, true, left, top + 28.0, 16.0, 0.0, RED);
            at += 5.0 * n.danger as f32 + 3.0;
        }
        write(ui, gfx, &n.text, 11.0, true, at, top + 31.0, room - (at - left), 0.0, if n.danger > 0 { RED } else { INK });
    }
    // The bottom: a speed zone, else the waypoint once near.
    let foot = y + h - 28.0;
    if let Some(z) = zone {
        let inside = r.along >= z.from;
        let colour = if r.speeding { RED } else if inside { [0.75, 0.35, 0.05, 1.0] } else { [0.45, 0.3, 0.08, 1.0] };
        ui.fill(gfx, [x + 3.0, foot, w - 6.0, 25.0], colour);
        let text = if inside { format!("LIMIT {:.0} KM/H", z.limit) } else { format!("{:.0} ZONE  {:.0} m", z.limit, (z.from - r.along) / KM * 1000.0) };
        write(ui, gfx, &text, 14.0, true, x + w / 2.0, foot + 5.0, w - 12.0, 0.5, [1.0; 4]);
        return;
    }
    let at = bike.position();
    match stage.shown(i, at) {
        Some((k, d)) => {
            let to = stage.book.waypoints[k].at;
            let turn = (heading(Vec3::new(to[0] - at.x, 0.0, to[1] - at.z)) - cap).to_radians();
            let (s, c) = turn.sin_cos();
            let m = [x + 17.0, foot + 12.5];
            ui.line(gfx, [m[0] - s * 8.0, m[1] + c * 8.0], [m[0] + s * 3.0, m[1] - c * 3.0], 2.4, LIME);
            arrow_head(ui, gfx, [m[0] + s * 10.0, m[1] - c * 10.0], turn, 9.0, LIME);
            write(ui, gfx, &format!("WP{}  {:.0} m", k + 1, d / KM * 1000.0), 15.0, true, x + 32.0, foot + 5.0, w - 38.0, 0.0, LIME);
        }
        None if r.next < stage.book.waypoints.len() => write(ui, gfx, &format!("WP{}  follow CAP", r.next + 1), 13.0, false, x + w / 2.0, foot + 6.0, w - 12.0, 0.5, PALE),
        None => write(ui, gfx, "TO THE FINISH", 13.0, true, x + w / 2.0, foot + 6.0, w - 12.0, 0.5, LIME),
    }
}

/// The race panel's six lines in a stage.
pub fn panel(race: &crate::race::Race, stage: &Stage) -> [String; 6] {
    let i = race.player;
    let r = &stage.riders[i];
    let clock = race.clock();
    [
        format!("Place: {} / {}", race.position(), race.riders()),
        format!("To go: {:.1} km", (stage.book.finish - r.along).max(0.0) / KM),
        format!("Time: {}", short(stage.time(i, clock) - r.penalty)),
        format!("Penalty: {}", short(r.penalty)),
        format!("Missed: {}", r.missed),
        format!("Waypoint: {} / {}", (r.next + 1).min(stage.book.waypoints.len()), stage.book.waypoints.len()),
    ]
}

/// The stage's classification, once the player is home.
fn draw_results(ui: &mut Ui, gfx: &mut Gfx, race: &crate::race::Race, stage: &Stage) {
    if race.podium.is_some() {
        return;
    }
    let order = race.standings();
    let me = order.iter().position(|&i| i == race.player).unwrap_or(0);
    let rows = order.len().min(10);
    let (w, h) = (330.0, 56.0 + rows as f32 * 17.0);
    let (x, y) = ((640.0 - w) / 2.0, 105.0);
    ui.fill(gfx, [x, y, w, h], CASE);
    ui.fill(gfx, [x, y, w, 2.0], LIME);
    write(ui, gfx, "STAGE RESULT", 20.0, true, x + 12.0, y + 7.0, 200.0, 0.0, LIME);
    for (text, at, align) in [("Penalty", x + 236.0, 1.0), ("Time", x + w - 12.0, 1.0)] {
        write(ui, gfx, text, 11.0, false, at, y + 30.0, 80.0, align, PALE);
    }
    for k in 0..rows {
        // The player keeps the last line when further down.
        let place = if k + 1 == rows && me >= rows { me } else { k };
        let i = order[place];
        let top = y + 44.0 + k as f32 * 17.0;
        let mine = i == race.player;
        if mine {
            ui.fill(gfx, [x + 6.0, top - 1.0, w - 12.0, 16.0], [0.72, 0.86, 0.36, 0.25]);
        }
        let colour = if mine { LIME } else { PALE };
        let r = &stage.riders[i];
        let total = r.total.unwrap_or(0.0);
        write(ui, gfx, &format!("{}", place + 1), 14.0, true, x + 28.0, top, 20.0, 1.0, colour);
        let name = crate::rider_name(race, ui, i);
        write(ui, gfx, &name, 14.0, mine, x + 38.0, top, 145.0, 0.0, colour);
        if r.penalty >= 0.5 {
            write(ui, gfx, &format!("+{}", short(r.penalty)), 14.0, false, x + 236.0, top, 50.0, 1.0, [1.0, 0.55, 0.45, 1.0]);
        }
        write(ui, gfx, &crate::hud::clock_text(total), 14.0, mine, x + w - 12.0, top, 80.0, 1.0, colour);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A straight 60,000 ft "loop" with waypoints each 10,000 and a zone.
    fn stage() -> Stage {
        let text = "[Dakar]\r\nLength=60000\r\nFinish=59960\r\nWaypoints=4\r\nWaypoint1=V,0,10000,10000\r\nWaypoint2=M,0,20000,20000\r\nWaypoint3=V,0,30000,30000\r\nWaypoint4=V,0,40000,40000\r\nNotes=2\r\nNote1=0,0,0,0,P,START\r\nNote2=5000,90,-45,2,H,DUNES\r\nZones=1\r\nZone1=45000,46000,60\r\n";
        let book = Book::parse(text).unwrap();
        assert_eq!(book.notes[1], Note { along: 5000.0, cap: 90.0, turn: -45.0, danger: 2, track: 'H', text: "DUNES".into() });
        assert!(book.waypoints[1].hidden && !book.waypoints[0].hidden);
        let route = (0..1500).map(|i| [0.0, i as f32 * 40.0]).collect();
        Stage::new(Arc::new(book), route, 2).unwrap()
    }

    fn ride(s: &mut Stage, i: usize, from: f32, to: f32, side: f32, speed: f32) {
        let mut z = from;
        while z < to {
            s.step(i, Vec3::new(side, 0.0, z), speed, 0.1, true);
            z += speed * 0.1;
        }
    }

    #[test]
    fn a_missed_waypoint_costs_a_minute_and_the_next_still_counts() {
        let mut s = stage();
        ride(&mut s, 0, 0.0, 15000.0, 0.0, 80.0);
        assert_eq!((s.riders[0].reached, s.riders[0].missed), (1, 0));
        assert!(!s.open(0));
        // Wide of the second, back for the third.
        ride(&mut s, 0, 15000.0, 25000.0, 500.0, 80.0);
        ride(&mut s, 0, 25000.0, 41000.0, 0.0, 80.0);
        let r = &s.riders[0];
        assert_eq!((r.reached, r.missed, r.penalty), (3, 1, MISSED));
        assert!(s.open(0));
        assert_eq!(s.finish(0, 800.0), 860.0);
    }

    #[test]
    fn speeding_costs_time_only_in_the_zone() {
        let mut s = stage();
        ride(&mut s, 0, 0.0, 44900.0, 0.0, 80.0);
        assert_eq!(s.riders[0].penalty, 0.0);
        // 1000 ft at 100 ft/s (110 km/h): ten seconds over.
        ride(&mut s, 0, 44900.0, 47000.0, 0.0, 100.0);
        assert!((s.riders[0].penalty - 50.0).abs() < 3.0, "{}", s.riders[0].penalty);
        // At 55 km/h, nothing.
        ride(&mut s, 1, 0.0, 47000.0, 0.0, 50.0);
        assert_eq!(s.riders[1].penalty, 0.0);
    }

    #[test]
    fn turning_back_at_the_start_does_not_finish_and_starts_are_timed_apart() {
        let mut s = stage();
        ride(&mut s, 0, 0.0, 500.0, 0.0, 80.0);
        assert!(!s.open(0));
        s.leaves(1, 3);
        assert!(s.held(1, 14.0) && !s.held(1, 15.5));
        assert_eq!(s.time(1, 115.0), 100.0);
        s.restart();
        assert_eq!((s.riders[1].start, s.riders[0].along), (15.0, 0.0));
    }

    /// The stage the generator makes is one these rules can read, its
    /// waypoints and notes in order round the loop.
    #[test]
    fn the_real_stage_reads() {
        let def = &mm2_course::free::dakar::STAGES[0];
        let text = mm2_course::free::dakar::rules(def);
        let b = Book::parse(&text).unwrap();
        assert!(b.length > 9.0 * KM, "{}", b.length);
        assert!(b.waypoints.len() >= 8 && b.notes.len() >= 15 && b.zones.len() == 1);
        assert!(b.waypoints.windows(2).all(|w| w[0].along < w[1].along));
        assert!(b.notes.windows(2).all(|w| w[0].along <= w[1].along));
        assert!(b.notes.last().unwrap().text.starts_with("FINISH"));
    }
}
