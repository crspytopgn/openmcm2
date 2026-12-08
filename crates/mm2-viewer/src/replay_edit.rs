//! The replay editor (an extra, `--replay-editor`): over the game's own
//! VCR player, a free camera, trailer mode's film cameras and a TV
//! director that cuts between them by itself, slow motion that eases in
//! and out, In and Out marks to loop a moment, camera keys the camera
//! glides between (each with its own speed, zoom and tilt, kept beside
//! the tape), and clips saved as movies (a desktop's `Clips` folder, a
//! browser's downloads).
//!
//! The VCR player itself is the original's and works as it did; the
//! editor only adds its keys and a line of its own at the top.

use crate::camera::Camera;
use crate::trailer::Cam;
use glam::Vec3;
use std::path::{Path, PathBuf};
use web_time::Instant;

/// The slow motion steps, as parts of the tape's own speed.
pub const SLOW: [f32; 5] = [1.0, 0.5, 0.25, 0.125, 0.05];
/// The free camera's walk and run, units (feet) a second, and how fast
/// the arrow keys turn it, radians a second.
pub const FLY: (f32, f32, f32) = (60.0, 260.0, 1.4);
/// Frames a second a clip is made at.
pub const CLIP_FPS: u32 = 30;
/// How long a note stays up, seconds.
const NOTE_SECS: f32 = 4.0;
/// How long a change of speed takes to ease in, seconds (a time
/// constant): slow motion ramps rather than jumps.
pub const SPEED_LAG: f32 = 0.25;
/// How long the free camera takes to get going and to stop, seconds (a
/// time constant), like a camera on a crane rather than on a stick.
pub const FLY_LAG: f32 = 0.18;
/// The zoom's limits and step, degrees of view across a 4:3 screen.
pub const ZOOM: (f32, f32, f32) = (12.0, 110.0, 1.12);
/// The tilt's step and limit, radians.
pub const TILT: (f32, f32) = (0.05, 0.6);
/// The film cameras C goes round, as trailer mode has them.
pub const FILM: [Cam; 8] = [Cam::Chase, Cam::Low, Cam::Side, Cam::Front, Cam::Orbit, Cam::Heli, Cam::Wheel, Cam::Pack];

/// A film camera's name on the editor's line.
pub fn film_name(c: Cam) -> &'static str {
    match c {
        Cam::Chase => "Chase",
        Cam::Low => "Trackside",
        Cam::Side => "Alongside",
        Cam::Front => "In front",
        Cam::Orbit => "Round the rider",
        Cam::Heli => "Helicopter",
        Cam::Wheel => "By the wheel",
        Cam::Pack => "The pack",
        Cam::Race => "Race camera",
        Cam::Fixed(_) => "Standing",
    }
}

/// Whose view the replay is seen from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum View {
    /// The race's cameras, as the VCR player shows them.
    Race,
    /// Flown with the keys, mouse or pad.
    Free,
    /// One of trailer mode's film cameras ([`FILM`]).
    Film,
    /// The TV director: cameras by the track and round the rider, cut
    /// between by themselves.
    Tv,
    /// Gliding between the camera keys.
    Path,
}

impl View {
    pub fn name(self) -> &'static str {
        match self {
            View::Race => "Race camera",
            View::Free => "Free camera",
            View::Film => "Film camera",
            View::Tv => "TV director",
            View::Path => "Camera path",
        }
    }
}

/// A camera key: where the camera is at a time along the tape, and the
/// tape's speed there (the camera path ramps between the keys' speeds).
#[derive(Debug, Clone, Copy)]
pub struct Key {
    pub time: f32,
    pub camera: Camera,
    pub speed: f32,
}

pub struct Editor {
    pub view: View,
    /// Which of [`SLOW`].
    pub slow: usize,
    pub mark_in: Option<f32>,
    pub mark_out: Option<f32>,
    /// Plays In to Out over and over.
    pub looping: bool,
    /// The free camera turns to keep the rider followed in the picture.
    pub aim: bool,
    /// Camera keys, in time order.
    pub keys: Vec<Key>,
    /// The VCR player and the editor's line hidden, for a clean picture.
    pub hidden: bool,
    /// A clip is being made.
    pub recording: bool,
    /// Which of [`FILM`] the film camera is.
    pub film: usize,
    /// The speed the tape goes at now, easing towards the one asked.
    eased: f32,
    /// The free camera's way and turn (yaw, pitch) a second, easing
    /// towards what the keys or sticks ask.
    pub drift: Vec3,
    pub spin: [f32; 2],
    /// What the sticks ask of the free camera this step (a way, units a
    /// second, and a turn), added to the keys'.
    pub pad: (Vec3, [f32; 2]),
    /// The film cameras or TV director, once worked out for the tape.
    pub cams: Option<crate::replay_cams::Cams>,
    /// Where the keys and marks are kept: beside the tape.
    file: Option<PathBuf>,
    note: Option<(String, Instant)>,
}

impl Default for Editor {
    fn default() -> Self {
        Editor::new()
    }
}

impl Editor {
    pub fn new() -> Editor {
        Editor {
            view: View::Race,
            slow: 0,
            mark_in: None,
            mark_out: None,
            looping: false,
            aim: false,
            keys: Vec::new(),
            hidden: false,
            recording: false,
            film: 0,
            eased: 1.0,
            drift: Vec3::ZERO,
            spin: [0.0; 2],
            pad: (Vec3::ZERO, [0.0; 2]),
            cams: None,
            file: None,
            note: Some((HELP.to_string(), Instant::now())),
        }
    }

    /// The editor for the tape at `tape`, with the keys and marks kept
    /// beside it last time.
    pub fn for_tape(tape: &Path) -> Editor {
        let mut e = Editor::new();
        // The race just run (its tape is written over by the next race's)
        // keeps its keys only while it plays; saving it keeps them too.
        if tape.file_name().is_some_and(|n| n.eq_ignore_ascii_case("VCRtape.dat")) {
            return e;
        }
        let file = keys_path(tape);
        if let Ok(text) = crate::fs::read_to_string(&file) {
            e.read(&text);
            if !e.keys.is_empty() {
                let n = e.keys.len();
                e.say(format!("{n} camera key{} from last time  |  ? help", if n == 1 { "" } else { "s" }));
            }
        }
        e.file = Some(file);
        e
    }

    /// The speed asked for: the camera path's own between its keys, else
    /// the slow motion step.
    pub fn wanted_speed(&self, time: f32) -> f32 {
        match self.view {
            View::Path => self.path_speed(time).unwrap_or(1.0),
            _ => SLOW[self.slow.min(SLOW.len() - 1)],
        }
    }

    /// The speed the tape goes at now.
    pub fn speed(&self) -> f32 {
        self.eased
    }

    /// The speed eased on by `dt` seconds of the picture towards the one
    /// asked at `time`.
    pub fn ease_speed(&mut self, time: f32, dt: f32) {
        let want = self.wanted_speed(time);
        self.eased += (want - self.eased) * ease(SPEED_LAG, dt);
        if (self.eased - want).abs() < 1e-3 {
            self.eased = want;
        }
    }

    /// The film camera C has chosen.
    pub fn film_cam(&self) -> Cam {
        FILM[self.film % FILM.len()]
    }

    /// C in the film camera: the next one.
    pub fn next_film(&mut self) {
        self.film = (self.film + 1) % FILM.len();
        self.say(format!("Film camera: {}", film_name(self.film_cam())));
    }

    /// The free camera's movement this step: `want` (a way, units a
    /// second, and a turn, radians a second) eased into from the last.
    pub fn smooth(&mut self, want: Vec3, turn: [f32; 2], dt: f32) -> (Vec3, [f32; 2]) {
        let k = ease(FLY_LAG, dt);
        self.drift += (want - self.drift) * k;
        for (s, w) in self.spin.iter_mut().zip(turn) {
            *s += (w - *s) * k;
        }
        (self.drift, self.spin)
    }

    pub fn say(&mut self, text: impl Into<String>) {
        self.note = Some((text.into(), Instant::now()));
    }

    /// The race camera, the free camera, then the camera path (once it has
    /// two keys to go between), round again.
    pub fn next_view(&mut self) -> View {
        self.view = match self.view {
            View::Race => View::Free,
            View::Free => View::Film,
            View::Film => View::Tv,
            View::Tv if self.keys.len() >= 2 => View::Path,
            View::Tv if self.keys.len() == 1 => {
                self.say("Add a second camera key (K) for the camera path");
                View::Race
            }
            _ => View::Race,
        };
        self.drift = Vec3::ZERO;
        self.spin = [0.0; 2];
        match self.view {
            View::Film => self.say(format!("Film camera: {}  |  C for the next", film_name(self.film_cam()))),
            View::Tv => self.say("TV director: cameras by the track, cut by themselves"),
            View::Path => self.say("Camera path: the keys' own speeds, zoom and tilt"),
            _ => {}
        }
        self.view
    }

    /// Slower (`by` -1) or back towards full speed (+1).
    pub fn step_slow(&mut self, by: i32) {
        self.slow = (self.slow as i32 - by).clamp(0, SLOW.len() as i32 - 1) as usize;
        let said = speed_text(SLOW[self.slow]);
        let what = if self.slow == 0 { "Full speed".to_string() } else { format!("Slow motion {said}") };
        // The camera path keeps its keys' speeds; this one goes with the
        // next key made.
        self.say(if self.view == View::Path { format!("{what} for the next key (the path keeps its keys' speeds)") } else { what });
    }

    pub fn set_in(&mut self, time: f32) {
        self.mark_in = Some(time);
        if self.mark_out.is_some_and(|o| o <= time) {
            self.mark_out = None;
        }
        self.say(format!("In at {}", short_time(time)));
        self.keep();
    }

    pub fn set_out(&mut self, time: f32) {
        self.mark_out = Some(time);
        if self.mark_in.is_some_and(|i| i >= time) {
            self.mark_in = None;
        }
        self.say(format!("Out at {}", short_time(time)));
        self.keep();
    }

    pub fn flip_loop(&mut self) {
        self.looping = !self.looping;
        self.say(if self.looping { "Looping In to Out" } else { "Loop off" });
        self.keep();
    }

    pub fn flip_aim(&mut self) {
        self.aim = !self.aim;
        self.say(if self.aim { "Free camera keeps the rider in view" } else { "Free camera looks where you point it" });
    }

    /// Keeps `camera` as the key at `time`, with the slow motion step
    /// chosen, in place of one very close.
    pub fn add_key(&mut self, time: f32, camera: Camera) {
        self.keys.retain(|k| (k.time - time).abs() > 0.05);
        let at = self.keys.partition_point(|k| k.time < time);
        let speed = SLOW[self.slow.min(SLOW.len() - 1)];
        self.keys.insert(at, Key { time, camera, speed });
        let slow = if speed < 1.0 { format!(", {}", speed_text(speed)) } else { String::new() };
        self.say(format!("Camera key {} at {}{slow}", at + 1, short_time(time)));
        self.keep();
    }

    /// Takes away the key nearest `time`.
    pub fn remove_key(&mut self, time: f32) {
        let nearest = (0..self.keys.len()).min_by(|&a, &b| {
            (self.keys[a].time - time).abs().total_cmp(&(self.keys[b].time - time).abs())
        });
        match nearest {
            Some(i) => {
                let k = self.keys.remove(i);
                self.say(format!("Camera key at {} taken away", short_time(k.time)));
                if self.view == View::Path && self.keys.len() < 2 {
                    self.view = View::Free;
                }
                self.keep();
            }
            None => self.say("No camera keys yet"),
        }
    }

    /// Where the camera path has the camera at `time`: a smooth curve
    /// through the keys, held at the first before it and the last after.
    pub fn path_at(&self, time: f32) -> Option<Camera> {
        path_at(&self.keys, time)
    }

    /// The tape's speed along the camera path at `time`: eased from each
    /// key's speed to the next's, held before the first and after the
    /// last.
    pub fn path_speed(&self, time: f32) -> Option<f32> {
        let (first, last) = (self.keys.first()?, self.keys.last()?);
        if time <= first.time {
            return Some(first.speed);
        }
        if time >= last.time {
            return Some(last.speed);
        }
        let i = self.keys.partition_point(|k| k.time <= time).clamp(1, self.keys.len() - 1);
        let (a, b) = (&self.keys[i - 1], &self.keys[i]);
        let f = ((time - a.time) / (b.time - a.time).max(1e-4)).clamp(0.0, 1.0);
        let f = f * f * (3.0 - 2.0 * f);
        Some(a.speed + (b.speed - a.speed) * f)
    }

    /// The keys and marks as kept beside the tape.
    pub fn text(&self) -> String {
        let mut out = String::from("# OpenMCM2 replay editor: camera keys and marks for the tape beside this file\n");
        out += "# key: time x y z yaw pitch fov roll speed\n";
        if let Some(i) = self.mark_in {
            out += &format!("in {i:.3}\n");
        }
        if let Some(o) = self.mark_out {
            out += &format!("out {o:.3}\n");
        }
        if self.looping {
            out += "loop\n";
        }
        for k in &self.keys {
            let c = &k.camera;
            out += &format!(
                "key {:.3} {:.3} {:.3} {:.3} {:.5} {:.5} {:.3} {:.5} {:.4}\n",
                k.time, c.position.x, c.position.y, c.position.z, c.yaw, c.pitch, c.fov, c.roll, k.speed
            );
        }
        out
    }

    /// Takes in the keys and marks from [`Editor::text`]; lines it can't
    /// read are passed over.
    pub fn read(&mut self, text: &str) {
        for line in text.lines() {
            let mut words = line.split_whitespace();
            let what = words.next().unwrap_or("");
            let n: Vec<f32> = words.filter_map(|w| w.parse().ok()).filter(|v: &f32| v.is_finite()).collect();
            match (what, n.as_slice()) {
                ("in", [t]) => self.mark_in = Some(*t),
                ("out", [t]) => self.mark_out = Some(*t),
                ("loop", []) => self.looping = true,
                ("key", [t, x, y, z, yaw, pitch, fov, roll, speed]) => {
                    let camera = Camera {
                        position: Vec3::new(*x, *y, *z),
                        yaw: *yaw,
                        pitch: pitch.clamp(-1.55, 1.55),
                        fov: fov.clamp(ZOOM.0, ZOOM.1),
                        roll: roll.clamp(-TILT.1, TILT.1),
                    };
                    let at = self.keys.partition_point(|k| k.time < *t);
                    self.keys.insert(at, Key { time: *t, camera, speed: speed.clamp(SLOW[SLOW.len() - 1], 1.0) });
                }
                _ => {}
            }
        }
    }

    /// The tape saved as `tape`: its keys and marks kept beside it from
    /// now on.
    pub fn kept_with(&mut self, tape: &Path) {
        self.file = Some(keys_path(tape));
        self.keep();
    }

    /// The keys and marks written beside the tape (or the file taken
    /// away once there are none).
    fn keep(&self) {
        let Some(file) = &self.file else { return };
        let none = self.keys.is_empty() && self.mark_in.is_none() && self.mark_out.is_none();
        let done = if none {
            if crate::fs::is_file(file) {
                crate::fs::remove_file(file)
            } else {
                Ok(())
            }
        } else {
            crate::fs::write(file, self.text())
        };
        if let Err(err) = done {
            eprintln!("replay editor: {}: {err}", file.display());
        }
    }

    /// Where the tape goes after moving on: back to In from Out when
    /// looping.
    pub fn wrap(&self, time: f32, rate: f32) -> Option<f32> {
        let (i, o) = (self.mark_in?, self.mark_out?);
        (self.looping && !self.recording).then_some(())?;
        if rate > 0.0 && time >= o {
            Some(i)
        } else if rate < 0.0 && time <= i {
            Some(o)
        } else {
            None
        }
    }

    /// The editor's line at the top, and a note under it a few seconds.
    pub fn lines(&self) -> Vec<String> {
        let mut top = format!("Replay editor  |  {}", self.view.name());
        if self.view == View::Free && self.aim {
            top += " (aimed at the rider)";
        }
        if self.view == View::Film {
            top += &format!(": {}", film_name(self.film_cam()));
        }
        let speed = self.speed();
        top += &format!("  |  {}", if speed > 0.995 { "Full speed".to_string() } else { format!("Slow motion {}", speed_text(speed)) });
        match (self.mark_in, self.mark_out) {
            (None, None) => {}
            (i, o) => {
                let t = |m: Option<f32>| m.map_or("-".to_string(), short_time);
                top += &format!("  |  In {}  Out {}{}", t(i), t(o), if self.looping { "  Loop" } else { "" });
            }
        }
        if !self.keys.is_empty() {
            top += &format!("  |  {} camera key{}", self.keys.len(), if self.keys.len() == 1 { "" } else { "s" });
        }
        let mut lines = vec![top];
        if let Some((text, at)) = &self.note {
            if at.elapsed().as_secs_f32() < NOTE_SECS {
                lines.push(text.clone());
            }
        }
        lines
    }

    /// The help line again, for a while.
    pub fn help(&mut self) {
        self.say(HELP);
    }
}

/// What the keys do, shown as the editor opens and on ?.
pub const HELP: &str = "Tab camera, C film camera  |  , . slow motion  |  I O marks, L loop  |  K camera key, Backspace takes one away  |  Z X zoom, N M tilt, B straight  |  T aim at rider  |  R record a clip  |  H hide  |  ? help";

/// Where a tape's keys and marks are kept: beside it, `.cam` on the end.
pub fn keys_path(tape: &Path) -> PathBuf {
    let mut name = tape.file_name().unwrap_or_default().to_os_string();
    name.push(".cam");
    tape.with_file_name(name)
}

/// The part of the way to a target covered in `dt` seconds with `lag`
/// seconds' time constant.
pub fn ease(lag: f32, dt: f32) -> f32 {
    if lag <= 0.0 {
        1.0
    } else {
        1.0 - (-dt.max(0.0) / lag).exp()
    }
}

/// The view `steps` zooms in (negative: out) from `fov`.
pub fn zoomed(fov: f32, steps: f32) -> f32 {
    (fov / ZOOM.2.powf(steps)).clamp(ZOOM.0, ZOOM.1)
}

/// The tilt `steps` to the right (negative: left) from `roll`.
pub fn tilted(roll: f32, steps: f32) -> f32 {
    (roll + steps * TILT.0).clamp(-TILT.1, TILT.1)
}

/// `0:12.3`.
pub fn short_time(t: f32) -> String {
    let t = t.max(0.0);
    let m = (t / 60.0) as u32;
    format!("{m}:{:04.1}", t - m as f32 * 60.0)
}

/// `1/2x`, `1/20x`.
fn speed_text(s: f32) -> String {
    if s >= 0.995 {
        "1x".into()
    } else {
        format!("1/{}x", (1.0 / s).round() as u32)
    }
}

fn path_at(keys: &[Key], time: f32) -> Option<Camera> {
    let first = keys.first()?;
    let last = keys.last()?;
    if keys.len() == 1 || time <= first.time {
        return Some(first.camera);
    }
    if time >= last.time {
        return Some(last.camera);
    }
    let i = keys.partition_point(|k| k.time <= time).clamp(1, keys.len() - 1);
    let (a, b) = (&keys[i - 1], &keys[i]);
    let p0 = &keys[i.saturating_sub(2)];
    let p3 = &keys[(i + 1).min(keys.len() - 1)];
    let f = ((time - a.time) / (b.time - a.time).max(1e-4)).clamp(0.0, 1.0);
    // Turns go the short way round from the key before.
    let yaw = |k: &Key, from: f32| from + wrap_angle(k.camera.yaw - from);
    let ya = a.camera.yaw;
    let y0 = yaw(p0, ya);
    let yb = yaw(b, ya);
    let y3 = yaw(p3, yb);
    let pos = catmull(p0.camera.position, a.camera.position, b.camera.position, p3.camera.position, f);
    let one = |v0: f32, v1: f32, v2: f32, v3: f32| catmull(Vec3::splat(v0), Vec3::splat(v1), Vec3::splat(v2), Vec3::splat(v3), f).x;
    Some(Camera {
        position: pos,
        yaw: one(y0, ya, yb, y3),
        pitch: one(p0.camera.pitch, a.camera.pitch, b.camera.pitch, p3.camera.pitch).clamp(-1.55, 1.55),
        fov: a.camera.fov + (b.camera.fov - a.camera.fov) * f,
        roll: a.camera.roll + (b.camera.roll - a.camera.roll) * f,
    })
}

fn wrap_angle(a: f32) -> f32 {
    let tau = std::f32::consts::TAU;
    (a + std::f32::consts::PI).rem_euclid(tau) - std::f32::consts::PI
}

/// The Catmull-Rom curve through `b` and `c` at `f`.
fn catmull(a: Vec3, b: Vec3, c: Vec3, d: Vec3, f: f32) -> Vec3 {
    let (f2, f3) = (f * f, f * f * f);
    0.5 * ((2.0 * b) + (c - a) * f + (2.0 * a - 5.0 * b + 4.0 * c - d) * f2 + (3.0 * b - a - 3.0 * c + d) * f3)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cam(x: f32, yaw: f32) -> Camera {
        Camera { position: Vec3::new(x, 10.0, 0.0), yaw, pitch: 0.0, fov: 85.0, roll: 0.0 }
    }

    #[test]
    fn the_path_passes_through_its_keys() {
        let mut e = Editor::new();
        e.add_key(2.0, cam(100.0, 0.0));
        e.add_key(0.0, cam(0.0, 0.0));
        e.add_key(4.0, cam(300.0, 0.0));
        assert_eq!(e.keys.iter().map(|k| k.time).collect::<Vec<_>>(), [0.0, 2.0, 4.0]);
        for k in e.keys.clone() {
            assert!((e.path_at(k.time).unwrap().position - k.camera.position).length() < 1e-3);
        }
        let mid = e.path_at(1.0).unwrap().position.x;
        assert!(mid > 0.0 && mid < 100.0, "{mid}");
        // Held before the first and after the last.
        assert_eq!(e.path_at(-5.0).unwrap().position.x, 0.0);
        assert_eq!(e.path_at(9.0).unwrap().position.x, 300.0);
    }

    #[test]
    fn the_path_turns_the_short_way() {
        let mut e = Editor::new();
        e.add_key(0.0, cam(0.0, 3.0));
        e.add_key(1.0, cam(10.0, -3.0));
        let half = e.path_at(0.5).unwrap().yaw;
        // From 3.0 to -3.0 the short way is past pi, not through 0.
        assert!(wrap_angle(half - std::f32::consts::PI).abs() < 0.2, "{half}");
    }

    #[test]
    fn a_key_close_to_another_takes_its_place() {
        let mut e = Editor::new();
        e.add_key(1.0, cam(0.0, 0.0));
        e.add_key(1.02, cam(5.0, 0.0));
        assert_eq!(e.keys.len(), 1);
        assert_eq!(e.keys[0].camera.position.x, 5.0);
        e.remove_key(0.0);
        assert!(e.keys.is_empty());
    }

    #[test]
    fn looping_goes_back_to_in() {
        let mut e = Editor::new();
        e.set_in(5.0);
        e.set_out(8.0);
        assert_eq!(e.wrap(9.0, 1.0), None);
        e.flip_loop();
        assert_eq!(e.wrap(9.0, 1.0), Some(5.0));
        assert_eq!(e.wrap(6.0, 1.0), None);
        assert_eq!(e.wrap(4.0, -1.0), Some(8.0));
        // Out before In drops In.
        e.set_out(3.0);
        assert_eq!(e.mark_in, None);
    }

    #[test]
    fn slow_motion_steps_stop_at_the_ends() {
        let mut e = Editor::new();
        e.step_slow(1);
        assert_eq!(e.wanted_speed(0.0), 1.0);
        for _ in 0..10 {
            e.step_slow(-1);
        }
        assert_eq!(e.wanted_speed(0.0), 0.05);
        e.step_slow(1);
        assert_eq!(e.wanted_speed(0.0), 0.125);
        assert_eq!(speed_text(0.125), "1/8x");
    }

    #[test]
    fn the_views_go_round() {
        let mut e = Editor::new();
        assert_eq!(e.next_view(), View::Free);
        assert_eq!(e.next_view(), View::Film);
        assert_eq!(e.next_view(), View::Tv);
        assert_eq!(e.next_view(), View::Race);
        e.add_key(0.0, cam(0.0, 0.0));
        e.add_key(1.0, cam(1.0, 0.0));
        for _ in 0..3 {
            e.next_view();
        }
        assert_eq!(e.next_view(), View::Path);
        assert_eq!(e.next_view(), View::Race);
    }

    #[test]
    fn slow_motion_eases_in() {
        let mut e = Editor::new();
        e.step_slow(-1);
        e.step_slow(-1);
        assert_eq!(e.speed(), 1.0);
        e.ease_speed(0.0, 1.0 / 60.0);
        let first = e.speed();
        assert!(first < 1.0 && first > 0.9, "{first}");
        for _ in 0..120 {
            e.ease_speed(0.0, 1.0 / 60.0);
        }
        assert_eq!(e.speed(), 0.25);
    }

    #[test]
    fn the_path_ramps_between_its_keys_speeds() {
        let mut e = Editor::new();
        e.add_key(0.0, cam(0.0, 0.0));
        e.step_slow(-1);
        e.step_slow(-1);
        e.step_slow(-1);
        e.add_key(2.0, cam(10.0, 0.0));
        assert_eq!(e.path_speed(-1.0), Some(1.0));
        assert_eq!(e.path_speed(3.0), Some(0.125));
        let mid = e.path_speed(1.0).unwrap();
        assert!((mid - 0.5625).abs() < 1e-4, "{mid}");
        e.view = View::Path;
        assert_eq!(e.wanted_speed(3.0), 0.125);
    }

    #[test]
    fn keys_and_marks_read_back() {
        let mut e = Editor::new();
        e.set_in(1.5);
        e.set_out(9.25);
        e.flip_loop();
        let mut c = cam(12.0, 0.7);
        c.fov = 40.0;
        c.roll = -0.1;
        e.add_key(2.0, c);
        e.step_slow(-1);
        e.add_key(4.0, cam(30.0, -1.0));
        let text = e.text();
        let mut back = Editor::new();
        back.read(&text);
        assert_eq!(back.mark_in, Some(1.5));
        assert_eq!(back.mark_out, Some(9.25));
        assert!(back.looping);
        assert_eq!(back.keys.len(), 2);
        assert_eq!(back.keys[0].camera.fov, 40.0);
        assert!((back.keys[0].camera.roll + 0.1).abs() < 1e-5);
        assert_eq!(back.keys[1].speed, 0.5);
        assert!((back.keys[0].camera.yaw - 0.7).abs() < 1e-5);
        // Rubbish is passed over.
        back.read("key 1 2 3\nfrog\nkey 5 nan 0 0 0 0 85 0 1\n");
        assert_eq!(back.keys.len(), 2);
        assert_eq!(keys_path(Path::new("/a/Replay 1.vcr")), PathBuf::from("/a/Replay 1.vcr.cam"));
    }

    #[test]
    fn zoom_and_tilt_stop_at_their_ends() {
        assert!(zoomed(85.0, 1.0) < 85.0);
        assert_eq!(zoomed(85.0, -100.0), ZOOM.1);
        assert_eq!(zoomed(85.0, 100.0), ZOOM.0);
        assert_eq!(tilted(0.0, 100.0), TILT.1);
        assert!((tilted(0.0, -1.0) + TILT.0).abs() < 1e-6);
    }

    #[test]
    fn the_free_camera_eases() {
        let mut e = Editor::new();
        let (v, _) = e.smooth(Vec3::X * 100.0, [1.0, 0.0], 1.0 / 60.0);
        assert!(v.x > 0.0 && v.x < 20.0, "{v}");
        for _ in 0..120 {
            e.smooth(Vec3::X * 100.0, [1.0, 0.0], 1.0 / 60.0);
        }
        assert!((e.drift.x - 100.0).abs() < 0.1);
    }
}
