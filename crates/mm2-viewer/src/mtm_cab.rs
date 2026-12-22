//! A monster truck from its driver's seat (crate::mtm_trucks): Monster
//! Truck Madness 2's own 2D cockpit, read from `COCKPIT.POD` (the trial's
//! or the player's own copy) and laid out by its `DATA\POWERBIG.480`: the
//! cab with the track through its window, the speedometer and tachometer,
//! the steering wheel, the shifter and the shift light. The change view
//! button, at the wheel, goes through it and MTM2's views from outside;
//! the Helmet Cam's goes straight in and out of it.
//!
//! Without that archive (the free trucks alone) the view is the same with
//! two plain dials of our own over it.

use crate::drive::Drive;
use crate::mtm_trucks::{self, Pods};
use crate::ui::{Gfx, Ui};
use glam::Vec3;
use mm2_formats::tga;
use openphotex::mtm::cockpit::{parse_cockpit_layout, CockpitGauge, MtmCockpitLayout};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

/// One of MTM2's views from outside a truck, its numbers the game's.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Chase {
    name: &'static str,
    /// How far from the truck, ft, and how high over it, rad.
    pub back: f32,
    pub pitch: f32,
    /// Which side of the truck it is on, rad round from behind it.
    pub round: f32,
    /// How wide it sees, against 90 degrees across a 4:3 screen.
    zoom: f32,
}

const fn chase(name: &'static str, back: u32, pitch: u32, round: u32, zoom: u32) -> Chase {
    const TURN: f32 = std::f32::consts::TAU / 65536.0;
    Chase { name, back: back as f32 / 256.0, pitch: pitch as f32 * TURN, round: round as f32 * TURN, zoom: zoom as f32 / 65536.0 }
}

/// The views from outside, in MTM2's order (its blimp and its trackside
/// camera left out).
const CHASES: [Chase; 8] = [
    chase("Chase Near", 0x1555, 0x800, 0, 0xc000),
    chase("Chase Far", 0x2aaa, 0x800, 0, 0x10000),
    chase("Chase Front", 0x1555, 0x800, 0x8000, 0xc000),
    chase("Chase Left", 0x1555, 0x800, 0x4000, 0xc000),
    chase("Chase Right", 0x1555, 0x800, 0xc000, 0xc000),
    chase("Chase Big Rear", 0x1555, 0xa00, 0, 0x6000),
    chase("Chase Big Front", 0x1555, 0x800, 0x8000, 0x6000),
    // The cockpit's own turn in [`next_view`]'s round.
    chase("Cockpit", 0, 0, 0, 0x10000),
];
const COCKPIT: usize = CHASES.len() - 1;
/// The change view button's round: the cockpit is one press from the view
/// a race starts in.
const ROUND: [usize; 8] = [0, COCKPIT, 1, 2, 3, 4, 5, 6];

/// The view trucks are seen in, and the last one from outside: kept from
/// one truck to the next.
static VIEW: AtomicUsize = AtomicUsize::new(0);
static OUTSIDE: AtomicUsize = AtomicUsize::new(0);

pub fn on() -> bool {
    VIEW.load(Ordering::Relaxed) == COCKPIT
}

fn set(view: usize) -> &'static str {
    VIEW.store(view, Ordering::Relaxed);
    if view != COCKPIT {
        OUTSIDE.store(view, Ordering::Relaxed);
    }
    CHASES[view].name
}

/// Into the cockpit, or back out to the view before it; the view's name,
/// to flash.
pub fn toggle() -> &'static str {
    set(if on() { OUTSIDE.load(Ordering::Relaxed) } else { COCKPIT })
}

/// The next of MTM2's views; its name, to flash.
pub fn next_view() -> &'static str {
    let now = VIEW.load(Ordering::Relaxed);
    let at = ROUND.iter().position(|&v| v == now).unwrap_or(0);
    set(ROUND[(at + 1) % ROUND.len()])
}

/// The view from outside a truck.
pub fn outside() -> Chase {
    CHASES[OUTSIDE.load(Ordering::Relaxed)]
}

/// The camera's field of view, degrees across a 4:3 screen: a truck's
/// view's own, as much wider or narrower as `fov` is than the game's usual.
pub fn lens(drive: Option<&Drive>, fov: f32) -> f32 {
    if drive.is_none_or(|d| d.truck.is_none()) {
        return fov;
    }
    let half = |degrees: f32| (degrees.to_radians() / 2.0).tan();
    let wider = half(fov) / half(crate::camera::FOV);
    2.0 * (outside().zoom * wider).atan().to_degrees()
}

/// The driver's eye, body feet from the truck's middle: 4 up, 1 forward
/// (MTM2's).
const EYE: Vec3 = Vec3::new(0.0, 4.0, 1.0);
/// Half the view up the whole 480 rows of the cockpit's screen, as a tangent
/// (60 degrees top to bottom).
const HALF_VIEW: f32 = 0.577_35;
/// The rpm the shift light comes on at.
const SHIFT_LIGHT: f32 = 7500.0;
/// The steering lock, rad, the wheel's frames reach 35 degrees at.
const STEER_LOCK: f32 = 0.45;

/// The cockpit's layout and the archives its pictures are in.
struct Art {
    pods: Arc<Pods>,
    layout: MtmCockpitLayout,
    /// The dials' needle: triangles pointing up from its middle, 1 long,
    /// each with its colour.
    needle: Vec<([[f32; 2]; 3], [f32; 4])>,
}

static ART: Mutex<Option<Option<Arc<Art>>>> = Mutex::new(None);

/// The cockpit, read the first time it is wanted; None without
/// `COCKPIT.POD`.
fn art() -> Option<Arc<Art>> {
    let mut held = ART.lock().unwrap_or_else(|e| e.into_inner());
    held.get_or_insert_with(|| Art::read(mtm_trucks::pods()).map(Arc::new)).clone()
}

impl Art {
    fn read(pods: Arc<Pods>) -> Option<Art> {
        let layout = parse_cockpit_layout(&pods.read("DATA\\POWERBIG.480")?)?;
        // The cab itself must be there; the rest is drawn if it is.
        pods.entry_len(&art_path(layout.backgrounds.first()?))?;
        let needle = needle(&pods, &layout.speedometer.needle_model);
        Some(Art { pods, layout, needle })
    }

    /// Picture `stem`, `w` by `h`: indices into its own palette, or the
    /// game's METALCR2 where it has none; 0 is see-through.
    fn picture(&self, stem: &str, w: u32, h: u32) -> Option<tga::Image> {
        let raw = self.pods.read(&art_path(stem))?;
        let raw = raw.get(..(w * h) as usize)?;
        let palette = self.pods.palette_named(stem)?;
        let rgba = raw
            .iter()
            .flat_map(|&p| match p as usize * 3 {
                0 => [0; 4],
                at => [palette[at], palette[at + 1], palette[at + 2], 255],
            })
            .collect();
        Some(tga::Image { width: w, height: h, rgba })
    }
}

/// `pbig480.raw` or `PW480C00` as `ART\PBIG480.RAW`.
fn art_path(name: &str) -> String {
    format!("ART\\{}.RAW", stem(name))
}

fn stem(name: &str) -> String {
    let name = name.trim().rsplit(['\\', '/']).next().unwrap_or("").to_ascii_uppercase();
    name.strip_suffix(".RAW").map(str::to_string).unwrap_or(name)
}

fn needle(pods: &Pods, model: &str) -> Vec<([[f32; 2]; 3], [f32; 4])> {
    let shapes = mtm_trucks::flat_shapes(pods, model);
    let tip = shapes.iter().flat_map(|(_, p)| p.iter().map(|p| p[1])).fold(0.0f32, f32::max);
    if tip <= 0.0 {
        // A plain red one.
        return vec![([[-0.07, 0.0], [0.0, 1.0], [0.07, 0.0]], [0.88, 0.06, 0.12, 1.0])];
    }
    shapes
        .iter()
        .enumerate()
        .flat_map(|(n, (colour, points))| {
            // Its hub stays dark; its first face is the lit one.
            let c = match (colour, n) {
                ([0x20, 0x20, 0x20], _) => [0.125, 0.125, 0.125, 1.0],
                (_, 0) => [1.0, 0.165, 0.21, 1.0],
                _ => [0.69, 0.0, 0.086, 1.0],
            };
            points.chunks_exact(3).map(move |t| ([0, 1, 2].map(|i| [t[i][0] / tip, t[i][1] / tip]), c)).collect::<Vec<_>>()
        })
        .collect()
}

/// The steering wheel's picture for the front wheels at `steer`, rad
/// (right above 0): `C00`, or `L` or `R` and its turn in 5 degree steps.
fn wheel_frame(steer: f32) -> String {
    let degrees = (steer / STEER_LOCK * 35.0).clamp(-35.0, 35.0);
    match (degrees.abs() / 5.0).round() as i32 * 5 {
        0 => "C00".into(),
        d => format!("{}{d:02}", if degrees < 0.0 { "L" } else { "R" }),
    }
}

/// The shifter's picture for `gear` as the simulation numbers it (1 park).
fn shifter_frame(gear: i32) -> &'static str {
    ["P", "R", "N", "1", "2", "3"][(gear - 1).clamp(0, 5) as usize]
}

/// Which of the cockpit's 480 rows a window `aspect` wide over high shows:
/// the first and how many. Up to 16:9 the cab keeps its shape and loses
/// some of its roof and floor; past that it is stretched.
fn rows(aspect: f32) -> (f32, f32) {
    let n = (640.0 / aspect.max(0.1)).clamp(360.0, 480.0);
    ((480.0 - n) / 2.0, n)
}

/// What the cab shows of its truck, and where it is seen from.
#[derive(Debug, Clone, Copy)]
pub struct Cab {
    pub eye: Vec3,
    pub forward: Vec3,
    pub up: Vec3,
    mph: f32,
    rpm: f32,
    gear: i32,
    steer: f32,
    /// Looking out of the back.
    back: bool,
}

impl Cab {
    /// The cab of the truck in `d`, when it is seen from there.
    pub fn of(d: &Drive) -> Option<Cab> {
        let t = d.truck.as_ref().filter(|_| on())?;
        let (at, forward, up) = t.seen();
        let right = up.cross(forward);
        Some(Cab {
            eye: at + right * EYE.x + up * EYE.y + forward * EYE.z,
            forward,
            up,
            mph: d.speed.abs() * 3600.0 / 5280.0,
            rpm: t.rpm(),
            gear: t.gear(),
            steer: t.steer(),
            back: d.look_back,
        })
    }

    /// The camera at the driver's eye, for a window `aspect` wide over high.
    pub fn camera(&self, aspect: f32) -> crate::camera::Camera {
        let mut forward = if self.back { -self.forward } else { self.forward };
        let mut rows = rows(aspect).1;
        if let Some(a) = art() {
            // MTM2's picture of the track is centred in the cab's window,
            // which is a little over the screen's middle: so look down by
            // as much as that puts it up.
            let [_, y, _, h] = a.layout.window3d.map(|v| v as f32);
            let over = (240.0 - (y + h / 2.0)) / 240.0 * HALF_VIEW;
            forward = (forward - self.up * over).normalize_or(forward);
        } else {
            rows = 480.0;
        }
        let up = (self.up - forward * self.up.dot(forward)).normalize_or(Vec3::Y);
        let eye = crate::renderer::from_game(self.eye);
        let mut camera = crate::camera::Camera::looking_at(eye, crate::renderer::from_game(self.eye + forward * 100.0));
        // The camera's measure is across a 4:3 screen.
        camera.fov = 2.0 * (HALF_VIEW * rows / 480.0 / 0.75).atan().to_degrees();
        let up = (crate::renderer::from_game(self.eye + up) - eye).normalize_or(Vec3::Y);
        let side = camera.forward().cross(Vec3::Y).normalize_or(Vec3::X);
        camera.roll = up.dot(side).atan2(up.dot(side.cross(camera.forward())));
        camera
    }

    /// Draws the cab over the track, for sprites stretched over a window
    /// `aspect` wide over high; whether there was a cab to draw (else
    /// [`dials`](Self::dials) go with the race's display).
    pub fn draw(&self, ui: &mut Ui, gfx: &mut Gfx, aspect: f32) -> bool {
        let Some(a) = art() else { return false };
        let l = &a.layout;
        let (top, seen) = rows(aspect);
        let k = 480.0 / seen;
        let y = |y: f64| (y as f32 - top) * k;
        let put = |ui: &mut Ui, gfx: &mut Gfx, name: &str, [x, py, w, h]: [f64; 4]| {
            let load = || {
                let img = a.picture(name, w as u32, h as u32)?;
                Some(if crate::hud::sharp() { crate::ui::smooth_upscale(&img, 2) } else { img })
            };
            let key = format!("mtmcab#{name}#{}", crate::hud::sharp());
            if let Some(t) = ui.picture(gfx, &key, load) {
                gfx.sprites.quad(t, [0.0, 0.0, 1.0, 1.0], [x as f32, y(py), w as f32, h as f32 * k], [1.0; 4]);
            }
        };
        let whole = [0.0, 0.0, 640.0, 480.0];
        let front = l.backgrounds[0].as_str();
        if self.back {
            put(ui, gfx, l.backgrounds.get(3).map_or(front, |b| b.as_str()), whole);
            return true;
        }
        put(ui, gfx, front, whole);
        for (dial, value) in [(&l.speedometer, self.mph.min(110.0)), (&l.tachometer, self.rpm.clamp(0.0, 9000.0))] {
            let angle = dial_angle(dial, value);
            let (sin, cos) = angle.sin_cos();
            let r = dial.radius as f32;
            for (points, colour) in &a.needle {
                let at = points.map(|[px, up]| {
                    // Up along the needle, across to its right.
                    [dial.center[0] as f32 + (cos * up - sin * px) * r, y(dial.center[1] + ((sin * up + cos * px) * r) as f64)]
                });
                ui.triangle(gfx, at, *colour);
            }
        }
        put(ui, gfx, &format!("{}{}", stem(&l.steering_wheel_base), wheel_frame(self.steer)), l.steering_wheel);
        put(ui, gfx, &format!("{}{}", stem(&l.shifter), shifter_frame(self.gear)), l.shifter_rect);
        if self.rpm >= SHIFT_LIGHT {
            put(ui, gfx, &l.shift_light, l.shift_light_rect);
        }
        true
    }

    /// Speedometer and tachometer of our own, where MTM2's chase views have
    /// theirs, for a cab without its pictures.
    pub fn dials(&self, ui: &mut Ui, gfx: &mut Gfx) {
        let face = ui.made(gfx, "mtm-dial", dial_face);
        const R: f32 = 62.0;
        // Centre, value, first figure's place and degrees a figure, figures.
        let dials = [
            ([92.0, 402.0], self.mph / 10.0, 11, "mph"),
            ([548.0, 402.0], self.rpm / 1000.0, 9, "rpm x1000"),
        ];
        for (at, value, marks, unit) in dials {
            let [x, y]: [f32; 2] = at;
            gfx.sprites.quad(face, [0.0, 0.0, 1.0, 1.0], [x - R, y - R, R * 2.0, R * 2.0], [1.0; 4]);
            let angle = |v: f32| (135.0 + 270.0 * v / marks as f32).to_radians();
            let on = |v: f32, r: f32| [x + angle(v).cos() * r, y + angle(v).sin() * r];
            for m in 0..=marks {
                ui.line(gfx, on(m as f32, R * 0.86), on(m as f32, R * 0.95), 1.5, [1.0; 4]);
                let text = if marks == 11 { (m * 10).to_string() } else { m.to_string() };
                centred(ui, gfx, &text, 10.0, on(m as f32, R * 0.68));
            }
            centred(ui, gfx, unit, 9.0, [x, y + R * 0.62]);
            ui.line(gfx, [x, y], on(value.clamp(0.0, marks as f32), R * 0.82), 2.5, [1.0, 0.165, 0.21, 1.0]);
        }
        let gear = shifter_frame(self.gear);
        centred(ui, gfx, gear, 20.0, [548.0, 402.0 + 26.0]);
    }
}

fn centred(ui: &mut Ui, gfx: &mut Gfx, text: &str, pt: f32, [x, y]: [f32; 2]) {
    if let Some(t) = ui.text(gfx, text, pt, true) {
        let (w, h) = gfx.sprites.size(t);
        gfx.sprites.image(t, x - w as f32 / 2.0, y - h as f32 / 2.0);
    }
}

/// A dial's needle for `value`: rad clockwise from pointing right.
fn dial_angle(d: &CockpitGauge, value: f32) -> f32 {
    (d.zero_angle as f32 - 90.0 + d.degrees_per_unit as f32 * value).to_radians()
}

/// Our dials' face: a dark disc with a light rim, soft at its edge.
fn dial_face() -> tga::Image {
    const N: u32 = 256;
    let mut rgba = Vec::with_capacity((N * N * 4) as usize);
    for y in 0..N {
        for x in 0..N {
            let r = N as f32 / 2.0 - (x as f32 + 0.5 - N as f32 / 2.0).hypot(y as f32 + 0.5 - N as f32 / 2.0);
            let rim = ((r - 1.0).min(6.0 - r)).clamp(0.0, 1.0);
            let a = r.clamp(0.0, 1.0) * (0.7 + 0.3 * rim);
            let c = (14.0 + 190.0 * rim) as u8;
            rgba.extend([c, c, c, (a * 255.0) as u8]);
        }
    }
    tga::Image { width: N, height: N, rgba }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_view_button_goes_round_every_view() {
        let mut round = ROUND;
        round.sort_unstable();
        assert_eq!(round, [0, 1, 2, 3, 4, 5, 6, 7]);
        assert_eq!((next_view(), on()), ("Cockpit", true));
        assert_eq!(next_view(), "Chase Far");
        // The Helmet Cam's button: in, and back to the same view.
        assert_eq!((toggle(), toggle()), ("Cockpit", "Chase Far"));
        while next_view() != "Chase Near" {}
        assert!(!on());
    }

    #[test]
    fn picks_the_wheels_and_shifters_pictures() {
        assert_eq!(wheel_frame(0.0), "C00");
        assert_eq!(wheel_frame(-0.45), "L35");
        assert_eq!(wheel_frame(0.2), "R15");
        assert_eq!(wheel_frame(9.0), "R35");
        assert_eq!([1, 2, 3, 4, 6, 9].map(shifter_frame), ["P", "R", "N", "1", "3", "3"]);
    }

    /// A 4:3 window shows it all; a wide one keeps the cab's shape.
    #[test]
    fn fits_the_window() {
        assert_eq!(rows(4.0 / 3.0), (0.0, 480.0));
        assert_eq!(rows(16.0 / 9.0), (60.0, 360.0));
        assert_eq!(rows(21.0 / 9.0), (60.0, 360.0));
        assert_eq!(rows(0.5), (0.0, 480.0));
    }

    /// With `MTM2_PODS` naming a folder with the trial's COCKPIT.POD: every
    /// picture the cab uses reads.
    #[test]
    fn reads_the_cockpit() {
        let Some(dir) = std::env::var_os("MTM2_PODS") else { return };
        let art = Art::read(Arc::new(Pods::mount(&[dir.into()]))).expect("COCKPIT.POD");
        let l = &art.layout;
        for b in &l.backgrounds {
            assert!(art.picture(b, 640, 480).is_some(), "{b}");
        }
        for k in -7..=7 {
            let name = format!("{}{}", stem(&l.steering_wheel_base), wheel_frame(k as f32 * STEER_LOCK / 7.0));
            assert!(art.picture(&name, l.steering_wheel[2] as u32, l.steering_wheel[3] as u32).is_some(), "{name}");
        }
        for g in 1..=6 {
            let name = format!("{}{}", stem(&l.shifter), shifter_frame(g));
            assert!(art.picture(&name, l.shifter_rect[2] as u32, l.shifter_rect[3] as u32).is_some(), "{name}");
        }
        assert!(art.picture(&l.shift_light, l.shift_light_rect[2] as u32, l.shift_light_rect[3] as u32).is_some());
        assert!(art.needle.len() > 1, "the needle's model");
    }
}
