//! The seven free Monster Truck Madness 2 tracks (part of the monster
//! trucks extra, off by default), for trucks and bikes: made by MTM2's
//! players and given away in the MTM2 remake's standalone pack with their
//! authors' leave. The launcher or the browser page downloads each `.pod`
//! from where the pack is kept when the player asks; none come with the
//! port.
//!
//! Each is listed with the Nationals, `MTM_<NAME>.ENV`, put together from
//! its `.pod` the first time it is listed: its own ground (256 × 256 cells
//! of 32 ft, each with a 64 × 64 picture turned one of eight ways), the
//! course its computer trucks drive as the lap, and what stands on it. The
//! models stay in the `.pod`, read from there by name ([`model`]):
//!
//! ```text
//! mtmo_<track>_<model>   a solid object        (MODELS\<model>.BIN)
//! mtmp_<track>_<model>   one to pass through
//! mtmc_<track>_<model>   a flat picture of a plant, crossed with itself
//! mtmo_<track>_*         the ground boxes: decks, kerbs and walls
//! mtmx_box, mtmx_ramp    solid and unseen, a foot across to be stretched
//! ```

use crate::mtm_trucks::{self, Look, Part, Pods};
use mm2_formats::mm1;
use mm2_formats::slb::{Frame, Lod, Material, Model, Surface};
use mm2_formats::trn::Plain;
use openphotex::mtm::sit::{parse_mtm_lvl, parse_mtm_sit, parse_tex_list, parse_tty, MtmSit, SitBox};
use openphotex::terrain::ground_boxes::{decode_clr_word, decode_ground_boxes};
use openphotex_sim::mtm2::collide::r#box::level_box_collides;
use openphotex_sim::mtm2::math::euler_matrix;
use openphotex_sim::mtm2::world::course::{build_course, CourseBuildOptions, CourseSegment, SitStraightInput};
use std::collections::HashMap;
use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

/// The making of the tracks: a newer one remakes those made before it.
const MADE: &str = "mtm-3";

/// A free track: its archive's name, what it is called and who made it.
pub struct Free {
    pub stem: &'static str,
    pub name: &'static str,
    pub by: &'static str,
}

/// The standalone pack's tracks, as its page credits them.
pub const FREE: [Free; 7] = [
    Free { stem: "WNTCLIFS", name: "Cliffside", by: "Winterkill" },
    Free { stem: "GOLLYPOP", name: "Gollypop", by: "Oops" },
    Free { stem: "JDAKSJAU", name: "JDAK's Jaunt", by: "JDAK" },
    Free { stem: "LAJULIA", name: "La Julia", by: "Nrrivas" },
    Free { stem: "LAKEBEDE", name: "Lakebed Extreme", by: "VJ" },
    Free { stem: "WKWAKEUP", name: "Wake Up!", by: "Winterkill" },
    Free { stem: "ZO0NETTE", name: "Zo0NeTTe EURO", by: "ZooN" },
];

/// Cells a side, feet a cell, and the ground's samples: two a cell, which
/// is just enough for the port's ground to fold where MTM2's does.
const CELLS: usize = 256;
const CELL_FT: f32 = 32.0;
const SAMPLE_FT: f32 = CELL_FT / 2.0;
const SIZE: usize = CELLS * 2 + 1;
const WORLD_FT: f32 = CELLS as f32 * CELL_FT;
/// Pixels a side of a cell's picture, and how many of its edge pixels are
/// left out (MTM2 draws them two in, so its pictures overlap).
const PICTURE: usize = 64;
const INSET: f32 = 2.0;
/// The most cell pictures a track keeps: what a browser's one texture array
/// of 256 takes, four to a layer. A desktop takes them all.
const MOST_PICTURES: usize = if cfg!(target_arch = "wasm32") { 1000 } else { usize::MAX };

/// The pack's scenery that its tracks share.
const SHARED: &str = "OSTARTUP";

/// Whether `path` is one of the free tracks' archives.
pub fn is_track_pod(path: &Path) -> bool {
    path.file_stem().is_some_and(|s| s.eq_ignore_ascii_case(SHARED) || FREE.iter().any(|f| s.eq_ignore_ascii_case(f.stem)))
}

/// Where a track's `.pod` is, if the player has it.
fn pod_file(stem: &str) -> Option<PathBuf> {
    mtm_trucks::folders().iter().find_map(|dir| {
        let exact = dir.join(format!("{stem}.POD"));
        if crate::fs::is_file(&exact) {
            return Some(exact);
        }
        crate::fs::read_dir(dir)
            .ok()?
            .filter_map(|e| e.ok().map(|e| e.path()))
            .find(|p| p.file_name().is_some_and(|n| n.eq_ignore_ascii_case(format!("{stem}.POD"))))
    })
}

/// A track's archive, and the shared scenery behind it.
fn mount(pod: &Path) -> Pods {
    let files: Vec<PathBuf> = std::iter::once(pod.to_path_buf()).chain(pod_file(SHARED)).collect();
    Pods::only(&files)
}

/// A track's archives, opened once.
fn pods(stem: &str) -> Option<Arc<Pods>> {
    static OPEN: Mutex<Vec<(String, Arc<Pods>)>> = Mutex::new(Vec::new());
    let mut open = OPEN.lock().unwrap_or_else(|e| e.into_inner());
    let stem = stem.to_ascii_uppercase();
    if let Some((_, p)) = open.iter().find(|(s, _)| *s == stem) {
        return Some(p.clone());
    }
    let p = Arc::new(mount(&pod_file(&stem)?));
    open.push((stem, p.clone()));
    Some(p)
}

fn env_file(stem: &str) -> String {
    format!("MTM_{stem}.ENV")
}

/// The file beside a made track saying which making it is.
fn marker(path: &Path) -> PathBuf {
    path.with_extension("mtm")
}

/// Whether `path` is one of these.
pub fn is_made(path: &Path) -> bool {
    crate::fs::is_file(marker(path))
}

/// The tracks for an event folder (`<game>/TERAFORM/NATIONAL`): each one's
/// path and name, made as needed.
pub fn listed(folder: &Path) -> Vec<(PathBuf, String)> {
    if !mtm_trucks::on() || !folder.file_name().is_some_and(|n| n.eq_ignore_ascii_case("NATIONAL")) {
        return Vec::new();
    }
    let mut out = Vec::new();
    for f in &FREE {
        let Some(pod) = pod_file(f.stem) else { continue };
        let path = folder.join(env_file(f.stem));
        // A browser keeps nothing made between visits: only made there once
        // it is ridden (`ensure`).
        if !cfg!(target_arch = "wasm32") {
            if let Err(e) = make(f, &pod, &path) {
                eprintln!("MTM2 track {}: {e}", f.stem);
                continue;
            }
        }
        out.push((path, format!("{} (MTM2)", f.name)));
    }
    out
}

/// The course of the track being ridden, a point every few feet, when it is
/// one of these.
static COURSE: Mutex<Vec<[f32; 3]>> = Mutex::new(Vec::new());

/// How high the course runs at the place on it nearest `x`, `z`: it crosses
/// bridges and floors that stand over the ground.
pub fn course_height(x: f32, z: f32) -> Option<f32> {
    let course = COURSE.lock().unwrap_or_else(|e| e.into_inner());
    let far = |p: &[f32; 3]| (p[0] - x).powi(2) + (p[2] - z).powi(2);
    course.iter().min_by(|a, b| far(a).total_cmp(&far(b))).map(|p| p[1])
}

/// Whether the track being ridden is one of these.
pub fn on_one() -> bool {
    !COURSE.lock().unwrap_or_else(|e| e.into_inner()).is_empty()
}

/// How high the lap runs along each few feet of it: over the terrain, and
/// over the bridges and floors a wheel rolls onto from there. (The heights
/// a level gives its course are often the ground's under a bridge.) Gives
/// back the slopes that lead onto those, over the dips at their ends.
pub fn trace(terrain: &mm2_formats::trn::Terrain, world: &mm2_physics::collision::World) -> Vec<mm2_physics::collision::Solid> {
    const STEP: f32 = 4.0;
    const CLIMB: f32 = 6.0;
    const BACK: usize = 8;
    let mut course = COURSE.lock().unwrap_or_else(|e| e.into_inner());
    if course.is_empty() {
        return Vec::new();
    }
    let line: Vec<[f32; 2]> = spaced(&course.iter().map(|p| [p[0], p[2]]).collect::<Vec<_>>(), STEP);
    let grid = course[0][1];
    let ride = |order: &mut dyn Iterator<Item = usize>| {
        let mut heights = vec![f32::MIN; line.len()];
        let mut last = [grid; BACK];
        for (k, i) in order.enumerate() {
            let [x, z] = line[i];
            let h = crate::ride::ground(terrain, x, z);
            let top = h.max(last.iter().copied().fold(f32::MIN, f32::max) + CLIMB);
            let on = world.crossing(glam::Vec3::new(x, top, z), glam::Vec3::new(x, h - 0.1, z)).map_or(h, |c| c.point.y);
            last[k % BACK] = on;
            heights[i] = on;
        }
        heights
    };
    let n = line.len();
    let there = ride(&mut (0..n));
    let back = ride(&mut (0..n).map(|i| (n - i) % n));
    let mut heights: Vec<f32> = there.iter().zip(back).map(|(a, b)| a.max(b)).collect();
    let slopes = slopes(&line, &heights, |[x, z]| crate::ride::ground(terrain, x, z));
    leap(&mut heights, STEP);
    *course = line.iter().zip(heights).map(|(p, h)| [p[0], h, p[1]]).collect();
    slopes
}

/// Slopes onto and off whatever the lap runs on over the ground: a wheel
/// here is small, and would drop between a bank and the bridge it leads to.
fn slopes(line: &[[f32; 2]], heights: &[f32], ground: impl Fn([f32; 2]) -> f32) -> Vec<mm2_physics::collision::Solid> {
    const ROAD: f32 = 22.0;
    const STEEP: f32 = 8.0;
    let n = line.len();
    let on: Vec<bool> = line.iter().zip(heights).map(|(p, h)| *h > ground(*p) + 0.5).collect();
    let mut faces = Vec::new();
    for i in 0..n {
        let before = (i + n - 1) % n;
        if on[i] == on[before] {
            continue;
        }
        // From some way back on the ground to just onto it.
        let (a, b) = if on[i] { ((i + n - 4) % n, (i + 1) % n) } else { ((i + n - 2) % n, (i + 3) % n) };
        if (heights[a] - heights[b]).abs() > STEEP {
            continue;
        }
        let at = |k: usize| glam::Vec3::new(line[k][0], heights[k] + 0.05, line[k][1]);
        let (a, b) = (at(a), at(b));
        let way = glam::Vec3::new(b.x - a.x, 0.0, b.z - a.z).normalize_or(glam::Vec3::Z);
        let side = glam::Vec3::new(way.z, 0.0, -way.x) * ROAD;
        faces.push([a - side, b - side, a + side]);
        faces.push([a + side, b - side, b + side]);
    }
    if faces.is_empty() {
        return Vec::new();
    }
    let sheet = plain(vec![sheet(&faces)], Vec::new());
    let parts = crate::ground::mesh_collision(&sheet).map(|c| c.parts).unwrap_or_default();
    parts.iter().map(|p| mm2_physics::collision::Solid::new(&p.body, glam::Mat3::IDENTITY, glam::Vec3::ZERO)).collect()
}

/// A canyon the lap leaps over is no part of the course: `heights` there
/// run from the brink to the landing, so a rider down in it is known to
/// have fallen. A wall no wheel climbs tells a landing.
fn leap(heights: &mut [f32], step: f32) {
    const WALL: f32 = 40.0;
    const FAR: f32 = 800.0;
    let n = heights.len();
    let run = (60.0 / step) as usize;
    let mut i = 0;
    while i < n {
        let low = heights[i];
        let top = (1..=run).map(|k| heights[(i + k) % n]).fold(low, f32::max);
        if top - low < WALL {
            i += 1;
            continue;
        }
        // On to where the climb ends, and back to a brink as high.
        let mut land = i;
        while heights[(land + 1) % n] > heights[land % n] + 0.4 * step || heights[land % n] < top - WALL / 4.0 {
            land += 1;
            if land > i + 3 * run {
                break;
            }
        }
        let high = heights[land % n];
        let brink = (1..(FAR / step) as usize).find(|k| heights[(i + n * 2 - k) % n] >= high - WALL / 4.0);
        if let Some(k) = brink {
            let from = i + 2 * n - k;
            let to = land + 2 * n;
            let (a, b) = (heights[from % n], heights[to % n]);
            for j in from + 1..to {
                let t = (j - from) as f32 / (to - from) as f32;
                heights[j % n] = heights[j % n].max(a + (b - a) * t);
            }
        }
        i = land + 1;
    }
}

/// Faces that lie flat, seen and stood on from above.
fn sheet(faces: &[[glam::Vec3; 3]]) -> Surface {
    let count = faces.len();
    let normals = faces
        .iter()
        .flat_map(|[a, b, c]| {
            let n = (*b - *a).cross(*c - *a).normalize_or(glam::Vec3::Y);
            [(if n.y < 0.0 { -n } else { n }).to_array(); 3]
        })
        .collect();
    Surface {
        positions: faces.iter().flatten().map(|p| p.to_array()).collect(),
        normals,
        uvs: vec![[0.0; 2]; count * 3],
        colors: vec![[255; 4]; count * 3],
        faces: (0..count as u16).map(|t| [t * 3, t * 3 + 1, t * 3 + 2]).collect(),
        materials: vec![0],
        groups: vec![(0, 0)],
    }
}

/// Makes the track `path` names if it is one of these and isn't there;
/// anything else is left alone.
pub fn ensure(path: &Path) -> Result<(), String> {
    COURSE.lock().unwrap_or_else(|e| e.into_inner()).clear();
    let name = path.file_name().map(|n| n.to_string_lossy().to_ascii_uppercase()).unwrap_or_default();
    let Some(f) = FREE.iter().find(|f| env_file(f.stem) == name) else { return Ok(()) };
    match pod_file(f.stem) {
        Some(pod) => {
            make(f, &pod, path)?;
            let level = Level::read(f.stem, &mount(&pod))?;
            // The grid's own height starts the first point (`trace`).
            let grid = level.sit.trucks.iter().filter_map(|t| t.position_ft).map(|p| p[1] as f32).fold(f32::MIN, f32::max);
            let course = lap(&level).0.iter().map(|p| [p.x, grid, p.z]).collect();
            *COURSE.lock().unwrap_or_else(|e| e.into_inner()) = course;
            Ok(())
        }
        None if crate::fs::is_file(path) => Err(format!("{} needs its MTM2 track file, which isn't there any more", f.name)),
        None => Ok(()),
    }
}

fn make(f: &Free, pod: &Path, path: &Path) -> Result<(), String> {
    if crate::fs::is_file(path) && crate::fs::read(marker(path)).is_ok_and(|m| m == MADE.as_bytes()) {
        return Ok(());
    }
    let env = build(f, &mount(pod))?;
    if let Some(dir) = path.parent() {
        let _ = crate::fs::create_dir_all(dir);
    }
    crate::fs::write(path, &env).map_err(|e| format!("{}: {e}", path.display()))?;
    let _ = crate::fs::write(marker(path), MADE.as_bytes());
    Ok(())
}

/// A free track's level files.
struct Level {
    sit: MtmSit,
    /// Cells the world is moved along x and z, so the course lies in its
    /// middle: MTM2's world joins up at its edges, the port's stops there.
    moved: [usize; 2],
    heights: Vec<u8>,
    clr: Vec<u16>,
    /// Each ground picture's name and what it is made of (`.TTY`: type × 100
    /// and depth).
    pictures: Vec<(String, i32)>,
}

impl Level {
    fn read(stem: &str, pods: &Pods) -> Result<Level, String> {
        let file = |path: String| pods.read(&path).ok_or(format!("no {path}"));
        let sit = parse_mtm_sit(&file(format!("WORLD\\{stem}.SIT"))?, stem, WORLD_FT as f64);
        let lvl = parse_mtm_lvl(&file(format!("LEVELS\\{stem}.LVL"))?).ok_or("its .LVL doesn't read")?;
        let heights = file(format!("DATA\\{}", lvl.raw_name))?;
        let clr: Vec<u16> =
            file(format!("DATA\\{}", lvl.clr_name))?.chunks_exact(2).map(|c| u16::from_le_bytes([c[0], c[1]])).collect();
        if heights.len() != CELLS * CELLS || clr.len() != CELLS * CELLS {
            return Err("its ground isn't the usual size".into());
        }
        let names = parse_tex_list(&file(format!("DATA\\{}", lvl.tex_name))?);
        let kinds = pods.read(&format!("DATA\\{stem}.TTY")).map(|b| parse_tty(&b)).unwrap_or_default();
        let pictures = names
            .into_iter()
            .map(|n| {
                // The last line naming it counts; with no lines at all it is dirt.
                let kind = kinds.iter().rev().find(|k| k.name.trim().eq_ignore_ascii_case(n.trim())).map_or(0, |k| k.value as i32);
                (n, if kinds.is_empty() { 200 } else { kind })
            })
            .collect();
        let course = sit.primary_course.as_ref().filter(|c| c.segments.len() >= 3).ok_or("it has no lap course")?;
        let middle = |axis: usize| {
            let v = course.segments.iter().flat_map(|s| [s.start_ft[axis], s.end_ft[axis]]);
            let (lo, hi) = v.fold((f64::MAX, f64::MIN), |(l, h), v| (l.min(v), h.max(v)));
            ((lo + hi) / 2.0 / CELL_FT as f64) as usize
        };
        // By an even count, so every cell still folds the way it did.
        let moved = [0, 2].map(|a| (CELLS + CELLS / 2 - middle(a)) % CELLS / 2 * 2);
        Ok(Level { sit, moved, heights, clr, pictures })
    }

    /// The level's own cell under the port's cell `(x, z)`.
    fn cell(&self, x: usize, z: usize) -> usize {
        (z + CELLS - self.moved[1]) % CELLS * CELLS + (x + CELLS - self.moved[0]) % CELLS
    }

    fn corner(&self, x: usize, z: usize) -> f32 {
        // A step is 2 ft.
        self.heights[self.cell(x % CELLS, z % CELLS)] as f32 * 2.0
    }

    /// The ground at a sample, feet: MTM2's triangles, whose cells fold one
    /// way and the other in turn.
    fn sample(&self, x: usize, z: usize) -> f32 {
        let (cx, cz) = (x / 2, z / 2);
        let h = |dx: usize, dz: usize| self.corner(cx + dx, cz + dz);
        match (x % 2, z % 2) {
            (0, 0) => h(0, 0),
            (1, 0) => (h(0, 0) + h(1, 0)) / 2.0,
            (0, _) => (h(0, 0) + h(0, 1)) / 2.0,
            _ if (cx ^ cz) & 1 == 0 => (h(0, 0) + h(1, 1)) / 2.0,
            _ => (h(1, 0) + h(0, 1)) / 2.0,
        }
    }

    /// A place of the level's, feet, in the port's world.
    fn place(&self, p: [f64; 3]) -> [f32; 3] {
        let at = |v: f64, moved: usize| (v + moved as f64 * CELL_FT as f64).rem_euclid(WORLD_FT as f64) as f32;
        [at(p[0], self.moved[0]), p[1] as f32, at(p[2], self.moved[1])]
    }
}

/// A free track as an `.ENV` archive.
fn build(f: &Free, pods: &Pods) -> Result<Vec<u8>, String> {
    let stem = format!("MTM_{}", f.stem);
    let level = Level::read(f.stem, pods)?;
    let trn = ground(&level, pods)?;
    let (points, speeds) = lap(&level);
    let mut files = vec![
        (format!("{stem}.scn"), scene(f, &stem, &level, pods, &points).into_bytes()),
        (format!("{stem}.trn"), trn),
        (format!("{stem}.tdf"), mm1::course(&points, &speeds, 0.0)),
    ];
    if let Some(tga) = level.sit.logo_bmp.as_deref().and_then(|n| pods.read(&format!("UI\\{}", n.trim()))).and_then(|b| tga_of(&b)) {
        files.push((format!("{stem}.tga"), tga));
    }
    let refs: Vec<(&str, &[u8])> = files.iter().map(|(n, b)| (n.as_str(), b.as_slice())).collect();
    Ok(mm2_formats::rs2::build(&refs))
}

/// What the ground is, as one of the scene's eight kinds ([`ZONES`]).
fn zone(kind: i32) -> u8 {
    match kind / 100 {
        1 | 10 | 11 => 1,
        3 | 13 => 2,
        4 => 3,
        5 => 4,
        6 => 5,
        8 => 6,
        9 => 7,
        _ => 0,
    }
}

/// Dirt, road, water, mud, sand, grass, ice and snow: friction, drag,
/// traction, and whether the tyres raise dust and throw dirt.
const ZONES: [(f32, f32, f32, bool, bool); 8] = [
    (1.0, 1.0, 1.0, true, true),
    (1.0, 0.95, 1.05, false, false),
    (0.9, 2.5, 0.6, false, false),
    (1.0, 1.6, 0.65, false, true),
    (1.0, 1.4, 0.8, true, true),
    (1.0, 1.1, 0.9, false, true),
    (0.45, 1.0, 0.45, false, false),
    (0.8, 1.2, 0.7, false, false),
];

/// A ground picture's pixels as a cell with this `.CLR` word shows them,
/// rows along +z.
fn turned(rgba: &[u8], side: usize, word: u16) -> Vec<u16> {
    let w = decode_clr_word(word as f64);
    // Which corner of the picture each of the cell's corners has, round from
    // (x, z) by (x + 1, z), (x + 1, z + 1) and (x, z + 1).
    let corner = [0i32, 1, 2, 3].map(|k| {
        let k = if w.mirror & 1 != 0 { (3 - k) & 3 } else { k };
        let k = if w.mirror & 2 != 0 { (1 - k) & 3 } else { k };
        (w.rotation + k) & 3
    });
    let at = corner.map(|c| [if c == 0 || c == 3 { 0.0f32 } else { 1.0 }, if c < 2 { 1.0 } else { 0.0 }]);
    let inset = INSET * side as f32 / PICTURE as f32;
    let pixel = |x: f32, y: f32| -> [f32; 3] {
        let p = |v: f32| (inset + v * (side as f32 - 2.0 * inset) - 0.5).clamp(0.0, side as f32 - 1.0);
        let (x, y) = (p(x), p(y));
        let (x0, y0) = (x as usize, y as usize);
        let (x1, y1) = ((x0 + 1).min(side - 1), (y0 + 1).min(side - 1));
        let (fx, fy) = (x - x0 as f32, y - y0 as f32);
        std::array::from_fn(|c| {
            let v = |x: usize, y: usize| rgba[(y * side + x) * 4 + c] as f32;
            (v(x0, y0) * (1.0 - fx) + v(x1, y0) * fx) * (1.0 - fy) + (v(x0, y1) * (1.0 - fx) + v(x1, y1) * fx) * fy
        })
    };
    (0..PICTURE * PICTURE)
        .map(|i| {
            let (u, v) = (((i % PICTURE) as f32 + 0.5) / PICTURE as f32, ((i / PICTURE) as f32 + 0.5) / PICTURE as f32);
            let t = |a: usize| at[0][a] + u * (at[1][a] - at[0][a]) + v * (at[3][a] - at[0][a]);
            let five = |c: f32| (c * 31.0 / 255.0).round() as u16;
            let [r, g, b] = pixel(t(0), t(1)).map(five);
            r << 10 | g << 5 | b
        })
        .collect()
}

/// The ground, in the port's own terrain layout.
fn ground(level: &Level, pods: &Pods) -> Result<Vec<u8>, String> {
    let mut heights = Vec::with_capacity(SIZE * SIZE);
    let mut surfaces = Vec::with_capacity(SIZE * SIZE);
    let kind = |word: u16| level.pictures.get((word & 0x0fff) as usize).map_or(0, |p| p.1);
    for z in 0..SIZE {
        for x in 0..SIZE {
            heights.push(level.sample(x, z) / SAMPLE_FT);
            surfaces.push(zone(kind(level.clr[level.cell((x / 2).min(CELLS - 1), (z / 2).min(CELLS - 1))])));
        }
    }
    // Every picture as it is turned, the most used first; past the limit a
    // cell takes the same picture turned another way.
    let mut used: HashMap<u16, usize> = HashMap::new();
    level.clr.iter().for_each(|w| *used.entry(*w).or_default() += 1);
    let mut words: Vec<u16> = used.keys().copied().collect();
    words.sort_by_key(|w| (std::cmp::Reverse(used[w]), *w));
    if words.len() > MOST_PICTURES {
        let mut seen = std::collections::HashSet::new();
        // One of each first, so none is left with no picture at all.
        words.sort_by_key(|w| !seen.insert(w & 0x0fff));
        words.truncate(MOST_PICTURES);
    }
    let mut art: HashMap<u16, Option<(u32, Vec<u8>)>> = HashMap::new();
    let mut textures = Vec::with_capacity(words.len());
    let mut slot: HashMap<u16, u16> = HashMap::new();
    let mut other: HashMap<u16, u16> = HashMap::new();
    for w in words {
        let picture = art.entry(w & 0x0fff).or_insert_with(|| {
            let name = &level.pictures.get((w & 0x0fff) as usize)?.0;
            let (side, _, rgba) = mtm_trucks::texture(pods, name, false)?;
            Some((side, rgba))
        });
        let pixels = match picture {
            Some((side, rgba)) => turned(rgba, *side as usize, w),
            None => vec![0x39ce; PICTURE * PICTURE],
        };
        slot.insert(w, textures.len() as u16);
        other.entry(w & 0x0fff).or_insert(textures.len() as u16);
        textures.push(pixels);
    }
    let tiles: Vec<u16> = (0..CELLS * CELLS)
        .map(|i| {
            let w = level.clr[level.cell(i % CELLS, i / CELLS)];
            slot.get(&w).or_else(|| other.get(&(w & 0x0fff))).copied().unwrap_or(u16::MAX)
        })
        .collect();
    Plain {
        size: SIZE,
        heights: &heights,
        surfaces: &surfaces,
        scale: SAMPLE_FT,
        tile: 2,
        tiles: &tiles,
        side: PICTURE as u32,
        textures: &textures,
    }
    .write()
    .map_err(|e| e.to_string())
}

/// The round from the middle of the grid MTM2 lines its trucks up on: the
/// course its own computer drives (straights, with arcs between them as it
/// makes them), with the corners eased, and how fast to take each point.
fn lap(level: &Level) -> (Vec<mm1::Point>, Vec<f32>) {
    let course = level.sit.primary_course.as_ref().map(|c| c.segments.as_slice()).unwrap_or(&[]);
    let straights: Vec<SitStraightInput> = course
        .iter()
        .map(|s| SitStraightInput {
            start_ft: s.start_ft,
            end_ft: s.end_ft,
            ctype: s.ctype as i32,
            cspeed_type: s.cspeed_type as i32,
            cdec_point: s.cdec_point,
            cspeed: s.cspeed,
            speed_limit: s.speed_limit,
            track_width_ft: s.track_width_ft,
        })
        .collect();
    let mut line: Vec<[f32; 2]> = Vec::new();
    for s in build_course(&straights, &|_, _| 0.0, &CourseBuildOptions::default()) {
        match s {
            CourseSegment::Straight(s) => line.extend([s.start, s.end].map(|p| [p[0] as f32, p[2] as f32])),
            CourseSegment::Arc(a) => {
                use std::f64::consts::{PI, TAU};
                let turn = (a.exit_angle - a.entry_angle + PI).rem_euclid(TAU) - PI;
                line.extend((1..8).map(|k| {
                    let at = a.entry_angle + turn * k as f64 / 8.0;
                    [(a.centre[0] + a.radius * at.sin()) as f32, (a.centre[2] + a.radius * at.cos()) as f32]
                }));
            }
        }
    }
    // Two straights in line have no arc between them.
    line.retain(|p| p.iter().all(|v| v.is_finite()));
    let mut line = spaced(&line, 20.0);
    for _ in 0..8 {
        let n = line.len();
        line = (0..n)
            .map(|i| {
                let (a, b, c) = (line[(i + n - 1) % n], line[i], line[(i + 1) % n]);
                [(a[0] + 2.0 * b[0] + c[0]) / 4.0, (a[1] + 2.0 * b[1] + c[1]) / 4.0]
            })
            .collect();
    }
    let mut line = spaced(&line, 40.0);
    // From the grid: the trucks' places but the first, a slot MTM2 doesn't use.
    let grid: Vec<[f64; 3]> = level.sit.trucks.iter().filter(|t| t.player_slot != Some(true)).filter_map(|t| t.position_ft).collect();
    if !grid.is_empty() {
        let mean = |a: usize| (grid.iter().map(|p| p[a]).sum::<f64>() / grid.len() as f64) as f32;
        let (x, z) = (mean(0), mean(2));
        let far = |p: &[f32; 2]| (p[0] - x).powi(2) + (p[1] - z).powi(2);
        let first = (0..line.len()).min_by(|&a, &b| far(&line[a]).total_cmp(&far(&line[b]))).unwrap_or(0);
        line.rotate_left(first);
    }
    let speeds = speeds(&line);
    let points = line
        .iter()
        .map(|p| {
            let p = level.place([p[0] as f64, 0.0, p[1] as f64]);
            mm1::Point { x: p[0], z: p[2], width: mm1::HALF_WIDTH * 2.0, kind: 1 }
        })
        .collect();
    (points, speeds)
}

/// A closed line's points again, about `step` ft apart.
fn spaced(line: &[[f32; 2]], step: f32) -> Vec<[f32; 2]> {
    let n = line.len();
    let leg = |i: usize| {
        let (a, b) = (line[i], line[(i + 1) % n]);
        ((b[0] - a[0]).powi(2) + (b[1] - a[1]).powi(2)).sqrt()
    };
    let length: f32 = (0..n).map(leg).sum();
    let count = (length / step).round().max(4.0) as usize;
    let mut out = Vec::with_capacity(count);
    let (mut i, mut before) = (0, 0.0);
    for k in 0..count {
        let at = length * k as f32 / count as f32;
        while i + 1 < n && before + leg(i) < at {
            before += leg(i);
            i += 1;
        }
        let t = ((at - before) / leg(i).max(1e-3)).clamp(0.0, 1.0);
        let (a, b) = (line[i], line[(i + 1) % n]);
        out.push([a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t]);
    }
    out
}

/// How fast the computer takes each point, ft/s: what a corner's radius
/// allows, slowing down for it in time.
fn speeds(line: &[[f32; 2]]) -> Vec<f32> {
    let (fastest, slowest, sideways, braking) = (160.0f32, 38.0f32, 28.0f32, 25.0f32);
    let n = line.len();
    let d = |a: [f32; 2], b: [f32; 2]| ((b[0] - a[0]).powi(2) + (b[1] - a[1]).powi(2)).sqrt();
    let mut out: Vec<f32> = (0..n)
        .map(|i| {
            let (a, b, c) = (line[(i + n - 1) % n], line[i], line[(i + 1) % n]);
            let area = ((b[0] - a[0]) * (c[1] - a[1]) - (b[1] - a[1]) * (c[0] - a[0])).abs() / 2.0;
            let radius = d(a, b) * d(b, c) * d(a, c) / (4.0 * area).max(1e-3);
            (sideways * radius).sqrt().clamp(slowest, fastest)
        })
        .collect();
    for i in (0..2 * n).rev() {
        let next = out[(i + 1) % n];
        let most = (next * next + 2.0 * braking * d(line[i % n], line[(i + 1) % n])).sqrt();
        out[i % n] = out[i % n].min(most);
    }
    out
}

/// One thing standing in the scene.
struct Stands {
    model: String,
    at: [f32; 3],
    look: [f32; 3],
    up: [f32; 3],
    scale: [f32; 3],
}

/// Kinds of a level's boxes (OpenPhotex's `box.rs` and `sit.rs`).
const CHECKPOINT: f64 = 6.0;
const FACES_YOU: f64 = 8.0;
const FACES_YOU_SOLID: f64 = 9.0;
const CONE: f64 = 4.0;
const FOG: f64 = 14.0;
const CRUSHED: f64 = 98.0;
const RAMP: f64 = 99.0;
/// The most detail MTM2 can be set to: what is only drawn past it is not.
const DETAIL: f64 = 2.0;

/// What a level's box puts in the scene.
fn stand(track: &str, level: &Level, pods: &Pods, b: &SitBox, sizes: &mut HashMap<String, Option<[f32; 2]>>, out: &mut Vec<Stands>) {
    let Some(p) = b.position_ft else { return };
    if b.box_type == CHECKPOINT || b.box_type == FOG || b.priority.unwrap_or(0.0) > DETAIL {
        return;
    }
    let at = level.place(p);
    let m = euler_matrix(b.theta, b.phi, b.psi);
    let axis = |c: usize| [m[c] as f32, m[3 + c] as f32, m[6 + c] as f32];
    let (up, look) = (axis(1), axis(2));
    // Its length runs along z, its width along x.
    let size = b.size_ft.unwrap_or([0.0; 3]);
    let stretched = [size[1] as f32, size[2] as f32, size[0] as f32];
    let bin = b.model_name.rsplit(['\\', '/']).next().unwrap_or("").trim().to_ascii_lowercase();
    let bin = bin.strip_suffix(".bin").unwrap_or(&bin).to_string();
    let solid = level_box_collides(b.box_type as i32, b.priority, DETAIL) && b.box_type != CONE;
    if b.box_type == RAMP {
        out.push(Stands { model: "mtmx_ramp".into(), at, look, up, scale: stretched });
    }
    if bin.is_empty() {
        if solid && b.box_type != RAMP && stretched.iter().all(|s| *s > 0.0) {
            out.push(Stands { model: "mtmx_box".into(), at, look, up, scale: stretched });
        }
        return;
    }
    // Half its width and its height, if the archive has it.
    let Some(size) = *sizes.entry(bin.clone()).or_insert_with(|| {
        let part = mtm_trucks::read_part(pods, &bin)?;
        let all = part.groups.iter().flat_map(|g| &g.1);
        Some(all.fold([0.0f32; 2], |s, p| [s[0].max(p[0].abs()), s[1].max(p[1])]))
    }) else {
        if b.box_type != CRUSHED {
            eprintln!("{track}: no model {bin}");
        }
        return;
    };
    let scale = [1.0; 3];
    if b.box_type == FACES_YOU || b.box_type == FACES_YOU_SOLID {
        out.push(Stands { model: format!("mtmc_{track}_{bin}"), at, look, up, scale });
        // Its trunk, for the ones that are in the way.
        if b.box_type == FACES_YOU_SOLID {
            let wide = (size[0] * 0.2).clamp(1.0, 4.0);
            out.push(Stands { model: "mtmx_box".into(), at, look, up, scale: [wide, size[1].max(1.0) * 1.6, wide] });
        }
        return;
    }
    let kind = if solid && b.box_type != RAMP { "mtmo" } else { "mtmp" };
    out.push(Stands { model: format!("{kind}_{track}_{bin}"), at, look, up, scale });
}

fn scene(f: &Free, stem: &str, level: &Level, pods: &Pods, points: &[mm1::Point]) -> String {
    let track = f.stem.to_ascii_lowercase();
    let mut stands = Vec::new();
    let mut sizes = HashMap::new();
    for b in &level.sit.boxes {
        stand(&track, level, pods, b, &mut sizes, &mut stands);
    }
    if !decks(pods, f.stem, level).is_empty() {
        stands.push(Stands { model: format!("mtmo_{track}_{DECKS}"), at: [0.0; 3], look: [0.0, 0.0, 1.0], up: [0.0, 1.0, 0.0], scale: [1.0; 3] });
    }
    let mut o = String::new();
    let _ = write!(o, "; {} by {}, a Monster Truck Madness 2 track\r\n[SceneInfo]\r\nSceneName={} (MTM2)\r\nLightGround=1\r\nEventType=National\r\n", f.name, f.by, f.name);
    if let [a, b, ..] = points {
        let l = ((b.x - a.x).powi(2) + (b.z - a.z).powi(2)).sqrt().max(1e-3);
        let _ = write!(o, "DefaultStartPosition={:.1},0.0,{:.1}\r\nDefaultStartDirection={:.3},0.0,{:.3}\r\n", a.x, a.z, (b.x - a.x) / l, (b.z - a.z) / l);
    }
    let _ = write!(o, "[Environment]\r\nTerrainFile={stem}.trn\r\nCubeFile={}\r\nParticleTextureMapName=Track15P.tga\r\n", mm1::SKY);
    let _ = write!(
        o,
        "[Lights]\r\nNumberOfLights=2\r\n[Light1]\r\nType=Ambient\r\nColorRGB=120,120,120\r\n[Light2]\r\nType=Directional\r\nColorRGB=200,200,200\r\nPosition=-1500.0,1800.0,-900.0\r\nTargetPosition=0.0,0.0,0.0\r\nPlaceLightAtInfinity=T\r\nCastsShadows=T\r\nEmitsLight=T\r\n[Fog]\r\nColorRGB=130,130,190\r\n"
    );
    let tf = |b: bool| if b { "T" } else { "F" };
    for (k, (friction, drag, traction, dust, dirt)) in ZONES.iter().enumerate() {
        let _ = write!(o, "[TerrainZone{}]\r\n", k + 1);
        // The first kind's grip is the game's own.
        if k > 0 {
            let _ = write!(o, "SurfaceFriction={friction:.2}\r\nSurfaceDrag={drag:.2}\r\nSurfaceTraction={traction:.2}\r\n");
        }
        let _ = write!(o, "GenerateDust={}\r\nGenerateDirt={}\r\n", tf(*dust), tf(*dirt));
    }
    let _ = write!(o, "[StaticModels]\r\nNumberOfStaticModels={}\r\n", stands.len());
    for (k, s) in stands.iter().enumerate() {
        let v = |a: [f32; 3]| format!("{:.4},{:.4},{:.4}", a[0], a[1], a[2]);
        let _ = write!(
            o,
            "[Model{}]\r\nSLT={}.slt\r\nPosition={}\r\nLookVector={}\r\nUpVector={}\r\nScale={}\r\n",
            k + 1,
            s.model,
            v(s.at),
            v(s.look),
            v(s.up),
            v(s.scale)
        );
    }
    o
}

/// The name the ground boxes go by among a track's models.
const DECKS: &str = "*";

/// A picture's name with its triangles and their texture coordinates.
type Faces = Vec<(String, Vec<[f32; 3]>, Vec<[f32; 2]>)>;

/// The level's ground boxes: blocks standing on or over cells of the ground,
/// the decks of its bridges and its walls. Each shows the faces no
/// neighbour hides, with the pictures its `.CL0` gives them.
fn decks(pods: &Pods, stem: &str, level: &Level) -> Faces {
    let read = |ext: &str| pods.read(&format!("DATA\\{stem}.{ext}"));
    let (Some(ra0), Some(ra1)) = (read("RA0"), read("RA1")) else { return Vec::new() };
    let boxes = decode_ground_boxes(&ra0, &ra1, read("CL0").as_deref(), CELLS, 0.0, 8);
    let by_cell: HashMap<(i32, i32), &openphotex::terrain::ground_boxes::GroundBox> = boxes.iter().map(|b| ((b.x as i32, b.y as i32), b)).collect();
    let mut out: Faces = Vec::new();
    let raw = |x: i32, z: i32| level.heights[z.rem_euclid(CELLS as i32) as usize * CELLS + x.rem_euclid(CELLS as i32) as usize] as f64;
    for b in &boxes {
        let (x, z) = (b.x as i32, b.y as i32);
        let around = [(0, 0), (1, 0), (0, 1), (1, 1)].map(|(i, j)| raw(x + i, z + j));
        let low = around.iter().copied().fold(f64::MAX, f64::min);
        let [x0, _, z0] = level.place([x as f64 * CELL_FT as f64, 0.0, z as f64 * CELL_FT as f64]);
        let (x1, z1) = (x0 + CELL_FT, z0 + CELL_FT);
        let (y0, y1) = (b.lower as f32 * 2.0, (b.upper as f32 * 2.0).max(b.lower as f32 * 2.0 + 0.01));
        // Each face's four corners (top left, top right, bottom left, bottom
        // right as seen), the neighbour that may hide it, and its place among
        // the `.CL0`'s six.
        type Side = ([[f32; 3]; 4], Option<(i32, i32)>, usize);
        let faces: [Side; 6] = [
            ([[x1, y1, z0], [x1, y1, z1], [x1, y0, z0], [x1, y0, z1]], Some((1, 0)), 2),
            ([[x0, y1, z1], [x0, y1, z0], [x0, y0, z1], [x0, y0, z0]], Some((-1, 0)), 3),
            ([[x0, y1, z1], [x1, y1, z1], [x0, y1, z0], [x1, y1, z0]], None, 4),
            ([[x0, y0, z0], [x1, y0, z0], [x0, y0, z1], [x1, y0, z1]], None, 5),
            ([[x0, y1, z0], [x1, y1, z0], [x0, y0, z0], [x1, y0, z0]], Some((0, -1)), 0),
            ([[x1, y1, z1], [x0, y1, z1], [x1, y0, z1], [x0, y0, z1]], Some((0, 1)), 1),
        ];
        for (k, (corners, beside, word)) in faces.iter().enumerate() {
            let seen = match beside {
                Some((i, j)) => by_cell.get(&(x + i, z + j)).is_none_or(|n| b.lower < n.lower || n.upper < b.upper),
                None => k == 2 || b.lower > low,
            };
            let Some((name, _)) = level.pictures.get(b.face_texture[*word].max(0) as usize).filter(|_| seen) else { continue };
            let (rotation, mirror) = (b.face_rotation[*word], b.face_mirror[*word]);
            let order = if k == 3 { [0, 1, 3, 2] } else { [3, 2, 0, 1] };
            let uv = order.map(|c: i32| {
                let c = if mirror & 1 != 0 { (3 - c) & 3 } else { c };
                let c = if mirror & 2 != 0 { (1 - c) & 3 } else { c };
                let c = if k == 2 || k == 3 { (c + rotation) & 3 } else { (c - rotation + 4) & 3 };
                let edge = INSET / PICTURE as f32;
                [if c == 0 || c == 3 { edge } else { 1.0 - edge }, if c < 2 { 1.0 - edge } else { edge }]
            });
            let g = match out.iter().position(|g| g.0 == *name) {
                Some(g) => g,
                None => {
                    out.push((name.clone(), Vec::new(), Vec::new()));
                    out.len() - 1
                }
            };
            for i in [0usize, 1, 2, 2, 1, 3] {
                out[g].1.push(corners[i]);
                out[g].2.push(uv[i]);
            }
        }
    }
    out
}

/// Whether `stem` is something on one of these tracks.
pub fn is_model(stem: &str) -> bool {
    ["mtmo_", "mtmp_", "mtmc_", "mtmx_"].iter().any(|p| stem.starts_with(p))
}

/// Whether bikes and trucks go through it.
pub fn passes(stem: &str) -> bool {
    stem.starts_with("mtmp_") || stem.starts_with("mtmc_")
}

/// `<kind>_<track>_<model>`, taken apart.
fn named(stem: &str) -> Option<(&str, &str, &str)> {
    let (kind, rest) = stem.split_once('_')?;
    let (track, bin) = rest.split_once('_')?;
    Some((kind, track, bin))
}

fn identity() -> [f32; 16] {
    std::array::from_fn(|i| if i % 5 == 0 { 1.0 } else { 0.0 })
}

fn plain(surfaces: Vec<Surface>, materials: Vec<Material>) -> Model {
    Model { frames: vec![Frame { name: "Mtm".into(), matrix: identity(), parent: None }], materials, lods: vec![Lod { surfaces }] }
}

/// The unseen solids: a box a foot across round its middle, and a wedge on
/// its base rising from the back to the front (+z).
fn unseen(ramp: bool) -> Model {
    let (low, high) = if ramp { (0.0, 1.0) } else { (-0.5, 0.5) };
    let back = if ramp { 0.0 } else { high };
    let corner = |i: usize| -> [f32; 3] {
        let front = i & 4 != 0;
        [if i & 1 != 0 { 0.5 } else { -0.5 }, if i & 2 == 0 { low } else if front { high } else { back }, if front { 0.5 } else { -0.5 }]
    };
    let middle = glam::Vec3::new(0.0, if ramp { 0.35 } else { 0.0 }, if ramp { 0.1 } else { 0.0 });
    let mut positions = Vec::new();
    let mut normals = Vec::new();
    for [a, b, c, d] in [[0, 1, 3, 2], [4, 5, 7, 6], [0, 2, 6, 4], [1, 3, 7, 5], [0, 1, 5, 4], [2, 3, 7, 6]] {
        let q = [a, b, c, a, c, d].map(corner);
        for t in q.chunks_exact(3) {
            let [p, q, r] = [t[0], t[1], t[2]].map(glam::Vec3::from);
            let n = (q - p).cross(r - p);
            if n.length_squared() < 1e-9 {
                continue;
            }
            let n = if n.dot(p - middle) < 0.0 { -n } else { n }.normalize();
            positions.extend([p, q, r].map(|v| v.to_array()));
            normals.extend([n.to_array(); 3]);
        }
    }
    let n = positions.len();
    plain(
        vec![Surface {
            positions,
            normals,
            uvs: vec![[0.0; 2]; n],
            colors: vec![[255; 4]; n],
            faces: (0..n as u16 / 3).map(|t| [t * 3, t * 3 + 1, t * 3 + 2]).collect(),
            materials: vec![0],
            groups: vec![(0, 0)],
        }],
        vec![Material { texture: String::new(), pbr: None }],
    )
}

/// The triangles a track's model is made of.
fn part(pods: &Pods, kind: &str, track: &str, bin: &str) -> Option<Part> {
    if bin == DECKS {
        let track = track.to_ascii_uppercase();
        let level = Level::read(&track, pods).ok()?;
        let faces = decks(pods, &track, &level);
        let normals = faces
            .iter()
            .map(|g| {
                g.1.chunks_exact(6)
                    .flat_map(|q| {
                        let [a, b, c] = [q[0], q[1], q[2]].map(glam::Vec3::from);
                        [(b - a).cross(c - a).normalize_or(glam::Vec3::Y).to_array(); 6]
                    })
                    .collect()
            })
            .collect();
        return Some(Part { groups: faces.into_iter().map(|(n, p, uv)| (Look::Texture(n.to_ascii_uppercase(), false), p, uv)).collect(), normals });
    }
    let mut part = mtm_trucks::read_part(pods, bin)?;
    // MTM2 turns these flat pictures to face you; here each stands crossed
    // with itself, as this game's own trees do.
    if kind == "mtmc" {
        for (g, normals) in part.groups.iter_mut().zip(&mut part.normals) {
            if let Look::Texture(_, cutout) = &mut g.0 {
                *cutout = true;
            }
            let across: Vec<[f32; 3]> = g.1.iter().map(|p| [p[2], p[1], -p[0]]).collect();
            g.1.extend(across);
            g.2.extend(g.2.clone());
            // Lit from above, both sides alike.
            *normals = vec![[0.0, 1.0, 0.0]; g.1.len()];
        }
    }
    Some(part)
}

/// A floor lying on the ground (broad and thin) as something to ride onto:
/// its faces that lie flat, with slopes up to them all round. MTM2's tyres
/// roll up a plank's edge; the bikes here would stop dead at it.
fn deck(m: &Model) -> Option<Model> {
    const BROAD: f32 = 24.0;
    const THIN: f32 = 4.0;
    const SLOPE: f32 = 8.0;
    let surfaces = &m.lods.first()?.surfaces;
    let mut corners = surfaces.iter().flat_map(|s| &s.positions).map(|&p| glam::Vec3::from(p));
    let first = corners.next()?;
    let (lo, hi) = corners.fold((first, first), |(l, h), p| (l.min(p), h.max(p)));
    let size = hi - lo;
    if size.x < BROAD || size.z < BROAD || size.y > THIN {
        return None;
    }
    let mut faces: Vec<[glam::Vec3; 3]> = surfaces
        .iter()
        .flat_map(|s| s.faces.iter().map(|f| f.map(|i| glam::Vec3::from(s.positions[i as usize]))))
        .filter(|[a, b, c]| (*b - *a).cross(*c - *a).normalize_or_zero().y.abs() > 0.5)
        .collect();
    let (top, foot) = (hi.y, hi.y - SLOPE * 0.5);
    let rim = [(lo.x, lo.z), (hi.x, lo.z), (hi.x, hi.z), (lo.x, hi.z)];
    let out = [(-1.0, -1.0), (1.0, -1.0), (1.0, 1.0), (-1.0, 1.0)];
    for k in 0..4 {
        let n = (k + 1) % 4;
        let up = |i: usize| glam::Vec3::new(rim[i].0, top, rim[i].1);
        let down = |i: usize| glam::Vec3::new(rim[i].0 + out[i].0 * SLOPE, foot, rim[i].1 + out[i].1 * SLOPE);
        faces.push([up(k), up(n), down(k)]);
        faces.push([up(n), down(n), down(k)]);
    }
    Some(plain(vec![sheet(&faces)], m.materials.clone()))
}

/// The shape of something on a track, for running into.
pub fn shape(stem: &str) -> Option<Model> {
    if let Some(what) = stem.strip_prefix("mtmx_") {
        return Some(unseen(what == "ramp"));
    }
    let mut m = built(stem, false)?.0;
    if let Some(deck) = deck(&m) {
        m = deck;
    }
    Some(m)
}

/// Something on a track, for drawing, with its pictures by the names its
/// materials give them.
pub fn model(stem: &str) -> Option<(Model, Vec<(String, crate::hires::Image)>)> {
    if stem.starts_with("mtmx_") {
        return Some((plain(Vec::new(), Vec::new()), Vec::new()));
    }
    built(stem, true)
}

fn built(stem: &str, pictures: bool) -> Option<(Model, Vec<(String, crate::hires::Image)>)> {
    let (kind, track, bin) = named(stem)?;
    let pods = pods(track)?;
    let part = part(&pods, kind, track, bin)?;
    let mut materials: Vec<Material> = Vec::new();
    let mut images: Vec<(String, crate::hires::Image)> = Vec::new();
    let mut surfaces = Vec::new();
    for ((look, positions, uv), normals) in part.groups.iter().zip(&part.normals) {
        let (texture, colour) = match look {
            Look::Texture(name, cutout) => {
                let key = format!("mtm:{track}:{}{}", name.to_ascii_lowercase(), if *cutout { ":cut" } else { "" });
                if pictures && !images.iter().any(|(n, _)| *n == key) {
                    let Some((w, h, rgba)) = mtm_trucks::texture(&pods, name, *cutout) else {
                        eprintln!("{track}: no picture {name}");
                        continue;
                    };
                    images.push((key.clone(), crate::freepack::image(w, h, &rgba)));
                }
                (key, [255, 255, 255, 255])
            }
            Look::Flat(c) => (String::new(), [c[2], c[1], c[0], 255]),
        };
        let material = materials.iter().position(|m| m.texture == texture).unwrap_or_else(|| {
            materials.push(Material { texture, pbr: None });
            materials.len() - 1
        });
        const MOST: usize = 65535 / 3 * 3;
        for ((p, t), n) in positions.chunks(MOST).zip(uv.chunks(MOST)).zip(normals.chunks(MOST)) {
            surfaces.push(Surface {
                positions: p.to_vec(),
                normals: n.to_vec(),
                uvs: t.iter().map(|t| [t[0], 1.0 - t[1]]).collect(),
                colors: vec![colour; p.len()],
                faces: (0..p.len() as u16 / 3).map(|t| [t * 3, t * 3 + 1, t * 3 + 2]).collect(),
                materials: vec![material as u32],
                groups: vec![(0, 0)],
            });
        }
    }
    Some((plain(surfaces, materials), images))
}

/// A `.BMP` of 256 colours (a track's picture) as a `.tga`.
fn tga_of(b: &[u8]) -> Option<Vec<u8>> {
    let u32_at = |at: usize| Some(u32::from_le_bytes(b.get(at..at + 4)?.try_into().ok()?) as usize);
    let (from, header, w, h) = (u32_at(10)?, u32_at(14)?, u32_at(18)?, u32_at(22)?);
    if b.get(..2)? != b"BM" || b.get(28..30)? != [8, 0] || u32_at(30)? != 0 || w == 0 || h == 0 || w > 4096 || h > 4096 {
        return None;
    }
    let mut out = vec![0, 0, 2, 0, 0, 0, 0, 0, 0, 0, 0, 0];
    out.extend_from_slice(&(w as u16).to_le_bytes());
    out.extend_from_slice(&(h as u16).to_le_bytes());
    out.extend_from_slice(&[24, 0]);
    // Both keep their rows from the bottom up, blue first.
    for y in 0..h {
        for i in b.get(from + y * w.next_multiple_of(4)..)?.get(..w)? {
            out.extend_from_slice(b.get(14 + header + *i as usize * 4..)?.get(..3)?);
        }
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_cells_picture_turns_as_its_word_says() {
        // Red at the picture's top left, black elsewhere.
        let side = PICTURE;
        let mut rgba = vec![0u8; side * side * 4];
        for y in 0..side / 2 {
            for x in 0..side / 2 {
                rgba[(y * side + x) * 4] = 255;
            }
        }
        let red = |word: u16| {
            let p = turned(&rgba, side, word);
            // By x then z: near the cell's first corner, along x, along z, across.
            [(8, 8), (56, 8), (8, 56), (56, 56)].map(|(x, z)| p[z * PICTURE + x] == 31 << 10)
        };
        // The picture's top is at the cell's far (+z) side.
        assert_eq!(red(0), [false, false, true, false]);
        // A quarter turn moves it on by one corner.
        assert_eq!(red(1 << 14), [false, false, false, true]);
        // Mirrored across: to the other side.
        assert_eq!(red(1 << 12).iter().filter(|r| **r).count(), 1);
        assert_ne!(red(1 << 12), red(0));
    }

    #[test]
    fn a_line_is_spaced_and_slows_for_corners() {
        let square = [[0.0, 0.0], [800.0, 0.0], [800.0, 800.0], [0.0, 800.0]];
        let line = spaced(&square, 40.0);
        assert_eq!(line.len(), 80);
        assert!((line[20][0] - 800.0).abs() < 0.1 && line[20][1].abs() < 0.1);
        let v = speeds(&line);
        assert_eq!(v[20], 38.0);
        assert!(v[17] > v[19] && v[10] > 100.0, "{v:?}");
    }

    #[test]
    fn unseen_solids_face_out() {
        for (ramp, faces) in [(false, 12), (true, 8)] {
            let m = unseen(ramp);
            assert_eq!(m.lods[0].surfaces[0].faces.len(), faces);
        }
        assert!(passes("mtmp_lajulia_rock1") && !passes("mtmo_lajulia_rock1"));
        assert_eq!(named("mtmo_wkwakeup_m3rota_1"), Some(("mtmo", "wkwakeup", "m3rota_1")));
    }

    /// With `MM2_MTM2_DIR` the free tracks' folder: each is put together and
    /// reads back.
    #[test]
    fn builds_the_free_tracks() {
        if std::env::var_os("MM2_MTM2_DIR").is_none() {
            return;
        }
        for f in &FREE {
            let pods = mount(&pod_file(f.stem).unwrap());
            let start = std::time::Instant::now();
            let env = build(f, &pods).unwrap();
            let took = start.elapsed();
            let ar = mm2_formats::rs2::Archive::parse(&env).unwrap();
            let get = |ext: &str| ar.data(ar.entries().iter().find(|e| e.name.ends_with(ext)).unwrap());
            let t = mm2_formats::trn::parse(get(".trn")).unwrap();
            let scene = mm2_formats::scn::Scene::parse(get(".scn")).unwrap();
            let course = mm2_formats::tdf::parse(get(".tdf")).unwrap();
            assert!(mm2_formats::tga::parse(get(".tga")).is_ok());
            assert_eq!(t.size, SIZE);
            let mut names: Vec<_> = scene.models.iter().map(|m| m.model.trim_end_matches(".slt").to_string()).collect();
            names.sort();
            names.dedup();
            for n in &names {
                assert!(model(n).is_some() && shape(n).is_some(), "{n}");
            }
            eprintln!("{} {took:?} {} KB, {} pictures, {} placed of {} models, {} sections", f.name, env.len() >> 10, t.textures.len(), scene.models.len(), names.len(), course.nodes[0].sections.len());
        }
    }
}
