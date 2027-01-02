//! The player's own chase cameras (the fork's, not the game's): each a
//! name, how far behind and how high the eye sits, how far round to the
//! side, how wide it sees, and how far it drops back at speed. Made and
//! changed in the race with Ctrl+M (the camera maker), kept in
//! `cameras.txt` in the saves folder, and reached with the normal Change
//! View button after the Helmet Cam. With none made, the views cycle
//! exactly as the game's do.
//!
//! The game's own User Cam (Numpad 8/2/4/6 and Numpad *) is still there
//! as it was; these are extra views beside it.

use std::path::PathBuf;
use std::sync::{OnceLock, RwLock};

/// Where a camera of the player's puts the eye. All numbers, so the
/// chase camera can keep a copy.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Shape {
    /// Behind the bike, level, ft.
    pub behind: f32,
    /// Over the bike, ft.
    pub height: f32,
    /// Round from straight behind, degrees; above 0 the eye is on the
    /// bike's left.
    pub side: f32,
    /// The field of view, degrees.
    pub fov: f32,
    /// How far it drops back at speed, % of the game's (100 the Chase
    /// Cam's, 0 keeps the same distance at any speed).
    pub drop: f32,
}

impl Shape {
    /// The Chase Cam's own (11.72 ft at 60°, 85° wide).
    pub const CHASE: Shape = Shape { behind: 5.86, height: 10.15, side: 0.0, fov: 85.0, drop: 100.0 };

    /// The distance, pitch and yaw the chase camera works in.
    pub fn placement(&self) -> (f32, f32, f32) {
        let distance = (self.behind * self.behind + self.height * self.height).sqrt().max(0.5);
        let pitch = self.height.atan2(self.behind.max(0.0));
        (distance, pitch, self.side.to_radians())
    }

    /// The other way round: from a distance, pitch and yaw.
    pub fn from_placement(distance: f32, pitch: f32, yaw: f32, fov: f32) -> Shape {
        Shape {
            behind: round(distance * pitch.cos(), 0.5),
            height: round(distance * pitch.sin(), 0.5),
            side: round(yaw.to_degrees(), 5.0),
            fov: fov.round(),
            drop: 100.0,
        }
        .kept()
    }

    /// Each number kept to its row's range.
    pub fn kept(mut self) -> Shape {
        for (i, row) in ROWS.iter().enumerate() {
            let v = self.get(i);
            self.set(i, v.clamp(row.least, row.most));
        }
        self
    }

    fn get(&self, row: usize) -> f32 {
        match row {
            0 => self.behind,
            1 => self.height,
            2 => self.side,
            3 => self.fov,
            _ => self.drop,
        }
    }

    fn set(&mut self, row: usize, v: f32) {
        match row {
            0 => self.behind = v,
            1 => self.height = v,
            2 => self.side = v,
            3 => self.fov = v,
            _ => self.drop = v,
        }
    }
}

fn round(v: f32, step: f32) -> f32 {
    (v / step).round() * step
}

/// One of the maker's number rows: its label, range and step.
struct Row {
    label: &'static str,
    least: f32,
    most: f32,
    step: f32,
}

const ROWS: [Row; 5] = [
    Row { label: "Distance", least: 0.0, most: 80.0, step: 0.5 },
    Row { label: "Height", least: 1.0, most: 60.0, step: 0.5 },
    Row { label: "Side", least: -180.0, most: 180.0, step: 5.0 },
    Row { label: "Width", least: 30.0, most: 120.0, step: 1.0 },
    Row { label: "Drop back at speed", least: 0.0, most: 100.0, step: 10.0 },
];

/// The longest name, letters.
const NAME_MOST: usize = 20;

/// A camera of the player's.
#[derive(Debug, Clone, PartialEq)]
pub struct MyCam {
    pub name: String,
    pub shape: Shape,
}

/// The cameras as a file: one a line, `name|behind|height|side|fov|drop`.
pub fn text(cams: &[MyCam]) -> String {
    let mut t = String::from("# OpenMCM2 cameras: name|behind ft|height ft|side deg|width deg|drop back %\n");
    for c in cams {
        let s = c.shape;
        t += &format!("{}|{}|{}|{}|{}|{}\n", c.name.replace('|', " "), s.behind, s.height, s.side, s.fov, s.drop);
    }
    t
}

/// The cameras from a file; lines that don't read are left out.
pub fn parse(text: &str) -> Vec<MyCam> {
    text.lines()
        .filter(|l| !l.trim_start().starts_with('#'))
        .filter_map(|l| {
            let mut f = l.split('|');
            let name = f.next()?.trim().chars().take(NAME_MOST).collect::<String>();
            let mut n = || f.next().and_then(|v| v.trim().parse::<f32>().ok()).filter(|v| v.is_finite());
            let shape = Shape { behind: n()?, height: n()?, side: n()?, fov: n()?, drop: n().unwrap_or(100.0) }.kept();
            (!name.is_empty()).then_some(MyCam { name, shape })
        })
        .collect()
}

fn path() -> PathBuf {
    crate::profile::user_dir().join("cameras.txt")
}

fn all() -> &'static RwLock<Vec<MyCam>> {
    static ALL: OnceLock<RwLock<Vec<MyCam>>> = OnceLock::new();
    ALL.get_or_init(|| {
        let cams = if cfg!(test) { vec![] } else { crate::fs::read_to_string(path()).map(|t| parse(&t)).unwrap_or_default() };
        RwLock::new(cams)
    })
}

/// The camera at `i`, if there is one.
pub fn get(i: usize) -> Option<MyCam> {
    all().read().unwrap().get(i).cloned()
}

fn save(cams: &[MyCam]) {
    if cfg!(test) {
        return;
    }
    let p = path();
    if let Some(dir) = p.parent() {
        let _ = crate::fs::create_dir_all(dir);
    }
    if let Err(e) = crate::fs::write(&p, text(cams)) {
        eprintln!("cameras: couldn't save {}: {e}", p.display());
    }
}

/// Keeps `cam` at `i`, or as a new one at the end; where it is now.
pub fn put(i: Option<usize>, cam: MyCam) -> usize {
    let mut cams = all().write().unwrap();
    let at = match i.filter(|&i| i < cams.len()) {
        Some(i) => {
            cams[i] = cam;
            i
        }
        None => {
            cams.push(cam);
            cams.len() - 1
        }
    };
    save(&cams);
    at
}

/// Takes the camera at `i` away.
pub fn remove(i: usize) {
    let mut cams = all().write().unwrap();
    if i < cams.len() {
        cams.remove(i);
        save(&cams);
    }
}

/// A name no camera has yet: "My Cam 1", "My Cam 2", …
pub fn new_name() -> String {
    let cams = all().read().unwrap();
    (1..).map(|n| format!("My Cam {n}")).find(|n| !cams.iter().any(|c| &c.name == n)).unwrap()
}

/// The camera maker (Ctrl+M in a race): the rows over the picture while
/// the view changes as they do.
#[derive(Debug, Clone)]
pub struct Maker {
    /// The camera changed, when it is one already kept.
    pub index: Option<usize>,
    pub cam: MyCam,
    /// 0 the name, then the number rows.
    row: usize,
}

impl Maker {
    pub fn new(index: Option<usize>, cam: MyCam) -> Maker {
        Maker { index, cam, row: 1 }
    }

    /// Up and down pick a row, left and right change it (with Shift five
    /// steps), letters type the name on its row.
    pub fn up(&mut self) {
        self.row = (self.row + ROWS.len()) % (ROWS.len() + 1);
    }

    pub fn down(&mut self) {
        self.row = (self.row + 1) % (ROWS.len() + 1);
    }

    pub fn change(&mut self, by: f32) {
        if self.row == 0 {
            return;
        }
        let i = self.row - 1;
        let r = &ROWS[i];
        let v = round(self.cam.shape.get(i) + by * r.step, r.step);
        self.cam.shape.set(i, v.clamp(r.least, r.most));
    }

    /// Back to the Chase Cam's numbers, keeping the name.
    pub fn reset(&mut self) {
        self.cam.shape = Shape::CHASE;
    }

    pub fn type_char(&mut self, c: char) {
        if self.row != 0 {
            return;
        }
        if c == '\u{8}' {
            self.cam.name.pop();
        } else if !c.is_control() && c != '|' && self.cam.name.chars().count() < NAME_MOST {
            self.cam.name.push(c);
        }
    }

    pub fn on_name(&self) -> bool {
        self.row == 0
    }

    /// The lines over the picture: a title, the rows (the picked one
    /// marked) and the keys.
    pub fn lines(&self) -> Vec<String> {
        let mark = |r: usize| if self.row == r { ">" } else { " " };
        let s = self.cam.shape;
        let side = if s.side.abs() < 0.5 {
            "straight behind".to_string()
        } else {
            format!("{:.0}° {}", s.side.abs(), if s.side > 0.0 { "left" } else { "right" })
        };
        let drop = if s.drop >= 99.5 { "100% (as the game)".to_string() } else { format!("{:.0}%", s.drop) };
        let name = if self.row == 0 { format!("{}_", self.cam.name) } else { self.cam.name.clone() };
        vec![
            if self.index.is_some() { "Camera maker: changing a camera".into() } else { "Camera maker: new camera".into() },
            format!("{} Name: {name}", mark(0)),
            format!("{} {}: {:.1} ft", mark(1), ROWS[0].label, s.behind),
            format!("{} {}: {:.1} ft", mark(2), ROWS[1].label, s.height),
            format!("{} {}: {side}", mark(3), ROWS[2].label),
            format!("{} {}: {:.0}°", mark(4), ROWS[3].label, s.fov),
            format!("{} {}: {drop}", mark(5), ROWS[4].label),
            "Up/Down pick  Left/Right change  Enter save  Esc close  Del delete  Home reset".into(),
            "Pad: D-pad pick and change  A save  B close  X delete  Y reset".into(),
        ]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_file_round_trips() {
        let cams = vec![
            MyCam { name: "Low".into(), shape: Shape { behind: 14.0, height: 4.5, side: -10.0, fov: 95.0, drop: 30.0 } },
            MyCam { name: "Chase".into(), shape: Shape::CHASE },
        ];
        assert_eq!(parse(&text(&cams)), cams);
        // A bad line is left out; a missing drop is the game's.
        let read = parse("junk\nHigh|10|20|0|80\n|1|2|3|4|5\n");
        assert_eq!(read.len(), 1);
        assert_eq!(read[0].shape.drop, 100.0);
        // Numbers out of range are kept in it.
        assert_eq!(parse("Far|500|0|0|300|-5")[0].shape, Shape { behind: 80.0, height: 1.0, side: 0.0, fov: 120.0, drop: 0.0 });
    }

    #[test]
    fn the_chase_cams_shape_is_its_placement() {
        let (d, p, y) = Shape::CHASE.placement();
        assert!((d - 11.72).abs() < 0.01, "{d}");
        assert!((p - std::f32::consts::FRAC_PI_3).abs() < 0.001, "{p}");
        assert_eq!(y, 0.0);
        let back = Shape::from_placement(11.72, std::f32::consts::FRAC_PI_3, 0.0, 85.0);
        assert_eq!((back.behind, back.height, back.fov), (6.0, 10.0, 85.0));
    }

    #[test]
    fn the_maker_steps_and_types() {
        let mut m = Maker::new(None, MyCam { name: "A".into(), shape: Shape::CHASE });
        m.change(1.0);
        assert_eq!(m.cam.shape.behind, 6.5);
        m.down();
        m.down();
        m.change(-40.0);
        assert_eq!(m.cam.shape.side, -180.0);
        m.up();
        m.up();
        m.up();
        assert!(m.on_name());
        m.type_char('b');
        m.type_char('\u{8}');
        m.type_char('!');
        assert_eq!(m.cam.name, "A!");
        m.up();
        assert_eq!(m.row, ROWS.len());
        assert_eq!(m.lines().len(), ROWS.len() + 4);
    }
}
