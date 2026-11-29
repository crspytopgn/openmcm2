//! The first Motocross Madness's bike and rider (an extra, with the MM1
//! tracks: on when the player names their own MM1 folder). Its `sbike`
//! folder has one bike and one rider model and four colour sets, each of
//! three bike liveries and three rider outfits
//! (`mm2_formats::mm1_bike`). They ride as the free pack's do: under
//! shapes of their own (`mm1_bike`, `mm1_rider`) that play the second
//! game's motions, the paint on their one material. The player's files
//! stay where they are.

use mm2_formats::mm1_bike;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};

/// The bike's shape: its model is `mm1_bike.mcf` in the lists.
pub const BIKE: &str = "mm1_bike";
/// The rider's shape.
pub const RIDER: &str = "mm1_rider";
/// What the lists call the first game's bikes and outfits.
pub const MAKER: &str = "MM1";

/// A folder's entry named `name` in any case.
fn entry(dir: &Path, name: &str) -> Option<PathBuf> {
    let exact = dir.join(name);
    if crate::fs::is_file(&exact) || crate::fs::is_dir(&exact) {
        return Some(exact);
    }
    crate::fs::read_dir(dir)
        .ok()?
        .filter_map(|e| e.ok().map(|e| e.path()))
        .find(|p| p.file_name().is_some_and(|n| n.to_string_lossy().eq_ignore_ascii_case(name)))
}

/// The player's MM1 `sbike` folder, with both models in it.
fn sbike() -> Option<&'static Path> {
    static DIR: OnceLock<Option<PathBuf>> = OnceLock::new();
    DIR.get_or_init(|| {
        let dir = entry(&crate::mm1_tracks::folder()?, "sbike")?;
        (entry(&dir, "bike.slt").is_some() && entry(&dir, "rider.slt").is_some()).then_some(dir)
    })
    .as_deref()
}

/// The colour sets the folder has: each one's prefix (`red`) and name.
fn colour_sets() -> Vec<(&'static str, &'static str)> {
    let Some(dir) = sbike() else { return Vec::new() };
    mm1_bike::COLOURS
        .into_iter()
        .filter(|(c, _)| entry(dir, &format!("{c}bkrid.tex")).is_some() && entry(dir, &format!("{c}bkrid.cmp")).is_some())
        .collect()
}

/// A colour set's paints, decoded once: names (lower case, no
/// extension: `bike04`) to width, height and RGBA.
type Decoded = HashMap<String, (u32, u32, Vec<u8>)>;

fn decoded(colour: &str) -> Option<std::sync::Arc<Decoded>> {
    static SETS: OnceLock<Mutex<HashMap<String, Option<std::sync::Arc<Decoded>>>>> = OnceLock::new();
    let mut sets = SETS.get_or_init(Default::default).lock().ok()?;
    sets.entry(colour.to_string())
        .or_insert_with(|| {
            let dir = sbike()?;
            let read = |ext: &str| {
                let p = entry(dir, &format!("{colour}bkrid.{ext}"))?;
                crate::fs::read(&p).map_err(|e| eprintln!("{}: {e}", p.display())).ok()
            };
            let paints = mm1_bike::paints(&read("tex")?, &read("cmp")?).map_err(|e| eprintln!("MM1 {colour} paints: {e}")).ok()?;
            Some(std::sync::Arc::new(
                paints.into_iter().map(|(n, w, h, rgba)| (stem(&n), (w, h, rgba))).collect(),
            ))
        })
        .clone()
}

fn stem(name: &str) -> String {
    name.rsplit_once('.').map_or(name, |(s, _)| s).to_ascii_lowercase()
}

/// A paint's name in the lists' textures: `mm1_red_bike04`.
fn paint_name(colour: &str, paint: &str) -> String {
    format!("mm1_{colour}_{paint}")
}

/// The bikes (`false`) or outfits (`true`): each one's name in the lists
/// and its paint. The first game named none: its menus showed twelve
/// pictures of each, numbered by their files (`bike01` to `bike12`,
/// spread over the colour sets), and they go by those numbers here, in
/// that order ("MM1 Bike 4").
fn listed(rider: bool) -> Vec<(String, String)> {
    let kind = if rider { "rider" } else { "bike" };
    let mut out: Vec<(u32, String, String)> = Vec::new();
    for (colour, _) in colour_sets() {
        let Some(set) = decoded(colour) else { continue };
        for n in set.keys() {
            let Some(number) = n.strip_prefix(kind).and_then(|d| d.parse::<u32>().ok()) else { continue };
            let shown = if rider { "Rider" } else { "Bike" };
            out.push((number, format!("{MAKER} {shown} {number}"), paint_name(colour, n)));
        }
    }
    out.sort();
    out.into_iter().map(|(_, name, paint)| (name, paint)).collect()
}

/// Whether the first game's bike and rider are there to ride.
pub fn on() -> bool {
    sbike().is_some()
}

/// The shapes, and whether each is a rider.
pub fn shapes() -> Vec<(&'static str, bool)> {
    if on() {
        vec![(BIKE, false), (RIDER, true)]
    } else {
        Vec::new()
    }
}

/// The bikes for the lists: name and livery.
pub fn bikes() -> Vec<(String, String)> {
    listed(false)
}

/// The outfits for the lists: name and outfit paint.
pub fn outfits() -> Vec<(String, String)> {
    listed(true)
}

/// The rider model an outfit of the first game's goes on.
pub fn outfit_model(outfit: &str) -> Option<String> {
    let o = stem(outfit);
    (on() && o.starts_with("mm1_") && o.contains("_rider")).then(|| format!("{RIDER}.mcf"))
}

/// The model for a shape (`mm1_bike`, `mm1_rider`).
pub fn model(shape: &str) -> Option<mm2_formats::slb::Model> {
    let shape = shape.to_ascii_lowercase();
    let (file, frames): (&str, &[&str]) = match shape.as_str() {
        BIKE => ("bike.slt", &mm1_bike::BIKE_FRAMES),
        RIDER => ("rider.slt", &mm1_bike::RIDER_FRAMES),
        _ => return None,
    };
    let path = entry(sbike()?, file)?;
    let bytes = crate::fs::read(&path).map_err(|e| eprintln!("{}: {e}", path.display())).ok()?;
    mm1_bike::parse_model(&bytes, frames).map_err(|e| eprintln!("{}: {e}", path.display())).ok()
}

/// The first game's scenery models: `mm1_finish01` is `geometry/finish01.slt`
/// (its start gate), `mm1_waypnt` its Baja arch, `mm1_stddom01` a
/// stadium; their pictures from `maps/objects.tex` (or `stadiums.tex`
/// for a stadium), named for the model alone (`mm1:finish01:Arch01`),
/// width, height and RGBA, each material's `ColorKey` see-through.
pub fn scenery_model(model_name: &str) -> Option<(mm2_formats::slb::Model, Vec<(String, u32, u32, Vec<u8>)>)> {
    let name = model_name.to_ascii_lowercase().strip_prefix("mm1_")?.to_string();
    if !crate::mm1_tracks::on() || name.contains(['/', '\\', '.']) {
        return None;
    }
    let root = crate::mm1_tracks::folder()?;
    let (path, set) = [("geometry", "objects"), ("stadiums", "stadiums")]
        .into_iter()
        .find_map(|(dir, set)| Some((entry(&entry(&root, dir)?, &format!("{name}.slt"))?, set)))?;
    let bytes = crate::fs::read(&path).map_err(|e| eprintln!("{}: {e}", path.display())).ok()?;
    let (mut model, keys) = mm1_bike::parse_static(&bytes).map_err(|e| eprintln!("{}: {e}", path.display())).ok()?;
    let pictures = map_set(set);
    let mut images = Vec::new();
    for (m, key) in model.materials.iter_mut().zip(keys) {
        let wanted = stem(&m.texture);
        let Some((w, h, rgba)) = pictures.as_ref().and_then(|p| p.get(&wanted)) else {
            eprintln!("MM1 {name}: no picture {}", m.texture);
            continue;
        };
        let mut rgba = rgba.clone();
        if let Some(k) = key {
            for px in rgba.chunks_exact_mut(4) {
                if px[..3] == k {
                    px[3] = 0;
                }
            }
        }
        m.texture = format!("mm1:{name}:{wanted}");
        images.push((m.texture.clone(), *w, *h, rgba));
    }
    Some((model, images))
}

/// A picture archive of the first game's `maps` folder (`objects`,
/// `stadiums`), decoded once.
fn map_set(set: &str) -> Option<std::sync::Arc<Decoded>> {
    static SETS: OnceLock<Mutex<HashMap<String, Option<std::sync::Arc<Decoded>>>>> = OnceLock::new();
    let mut sets = SETS.get_or_init(Default::default).lock().ok()?;
    sets.entry(set.to_string())
        .or_insert_with(|| {
            let dir = entry(&crate::mm1_tracks::folder()?, "maps")?;
            let read = |ext: &str| {
                let p = entry(&dir, &format!("{set}.{ext}"))?;
                crate::fs::read(&p).map_err(|e| eprintln!("{}: {e}", p.display())).ok()
            };
            let paints = mm1_bike::paints(&read("tex")?, &read("cmp")?).map_err(|e| eprintln!("MM1 {set} pictures: {e}")).ok()?;
            Some(std::sync::Arc::new(paints.into_iter().map(|(n, w, h, rgba)| (stem(&n), (w, h, rgba))).collect()))
        })
        .clone()
}

/// Whether the player's first-game folder has its own start gate and
/// Baja arch, with their pictures, for its tracks to stand.
pub fn has_gates(root: &Path) -> bool {
    let geometry = entry(root, "geometry");
    let maps = entry(root, "maps");
    geometry.as_ref().is_some_and(|g| entry(g, "finish01.slt").is_some() && entry(g, "waypnt.slt").is_some())
        && maps.as_ref().is_some_and(|m| entry(m, "objects.tex").is_some() && entry(m, "objects.cmp").is_some())
}

/// The first game's engine sounds, from its `audio` folder, read once
/// (see `sound::Mm1Engine`), if the player's three are there (the trial
/// version has no others' sounds).
pub fn engine() -> Option<crate::sound::Mm1Engine> {
    static ENGINE: OnceLock<Option<crate::sound::Mm1Engine>> = OnceLock::new();
    ENGINE
        .get_or_init(|| {
            let dir = entry(&crate::mm1_tracks::folder()?, "audio")?;
            let read = |name: &str| {
                let p = entry(&dir, name)?;
                let bytes = crate::fs::read(&p).map_err(|e| eprintln!("{}: {e}", p.display())).ok()?;
                mm2_formats::wav::decode(&bytes).map_err(|e| eprintln!("{}: {e}", p.display())).ok().map(std::sync::Arc::new)
            };
            Some(crate::sound::Mm1Engine {
                bike: read("bike.wav")?,
                idle: read("idle.wav")?,
                decel: read("decel.wav")?,
                idle_other: read("idleo.wav"),
                max_other: read("maxother.wav"),
            })
        })
        .clone()
}

/// A motion: its name, its keys, frames a second, and whether it loops.
pub type NamedMotion = (String, mm2_formats::anim::Motion, f32, bool);

/// The first game's own motions for its bike (`false`) or rider (`true`),
/// read once from `bike.mcf`/`rider.mcf` and their `.vub` files. Their
/// names are the ones the second game kept (`Turn2D`, `LeanR02`,
/// `SuperMan`, `bBarKneel`), so they play where the second game's would.
pub fn motions(rider: bool) -> Vec<NamedMotion> {
    static SETS: OnceLock<[Vec<NamedMotion>; 2]> = OnceLock::new();
    SETS.get_or_init(|| {
        let load = |rider: bool| -> Vec<NamedMotion> {
            let Some(dir) = sbike() else {
                return Vec::new();
            };
            let (stem, frames): (&str, &[&str]) = if rider {
                ("rider", &mm1_bike::RIDER_FRAMES)
            } else {
                ("bike", &mm1_bike::BIKE_FRAMES)
            };
            let read = |name: &str| entry(dir, name).and_then(|p| crate::fs::read(&p).ok());
            let Some(tree) = read(&format!("{stem}.slt")).map(|b| mm1_bike::hierarchy(&b)) else {
                return Vec::new();
            };
            let Some(list) = read(&format!("{stem}.mcf"))
                .map(|b| mm1_bike::motion_list(&String::from_utf8_lossy(&b)))
            else {
                return Vec::new();
            };
            list.into_iter()
                .filter_map(|(name, file, fps, looping)| {
                    let p = entry(dir, &file)?;
                    let bytes = crate::fs::read(&p).ok()?;
                    let motion = mm1_bike::parse_motion(&bytes, &tree, frames)
                        .map_err(|e| eprintln!("{}: {e}", p.display()))
                        .ok()?;
                    Some((name, motion, fps, looping))
                })
                .collect()
        };
        [fitted(load(false), false), fitted(load(true), true)]
    })[usize::from(rider)]
    .clone()
}

/// One frame of `motion`, held.
fn held(motion: &mm2_formats::anim::Motion, frame: usize) -> Option<mm2_formats::anim::Motion> {
    let keys = motion.frames.get(frame.min(motion.frames.len().checked_sub(1)?))?;
    Some(mm2_formats::anim::Motion { frames: vec![keys.clone()] })
}

/// `a` blended toward `b` by `t`, frame by frame, as the first game mixes
/// its poses: positions and axes in between, the axes made square again.
fn mixed(a: &mm2_formats::anim::Motion, b: &mm2_formats::anim::Motion, t: f32) -> mm2_formats::anim::Motion {
    use glam::Vec3;
    let lerp = |p: [f32; 3], q: [f32; 3]| Vec3::from(p).lerp(Vec3::from(q), t);
    let frames = a
        .frames
        .iter()
        .enumerate()
        .map(|(i, keys)| {
            let other = &b.frames[i.min(b.frames.len().saturating_sub(1))];
            keys.iter()
                .map(|k| match other.iter().find(|o| o.frame == k.frame) {
                    Some(o) => {
                        let look = lerp(k.look, o.look).normalize_or(Vec3::from(k.look));
                        let up = lerp(k.up, o.up);
                        let up = (up - look * up.dot(look)).normalize_or(Vec3::from(k.up));
                        mm2_formats::anim::Key { frame: k.frame, look: look.into(), up: up.into(), position: lerp(k.position, o.position).into() }
                    }
                    None => k.clone(),
                })
                .collect()
        })
        .collect();
    mm2_formats::anim::Motion { frames }
}

/// The first game's steer motion laid out as the second game's: the first
/// runs from full left (frame 0) through straight (the middle) to full
/// right (the last frame); the second's goes straight, full right,
/// straight, full left, straight, in quarters, and the riding picks its
/// place by those quarters. Played as they were, the rider sat in a full
/// turn going straight and never put a foot out in a corner.
fn quartered(motion: &mm2_formats::anim::Motion) -> Option<mm2_formats::anim::Motion> {
    const STEPS: usize = 64;
    let last = motion.frames.len().checked_sub(1)?;
    let mid = last as f32 / 2.0;
    let frames = (0..=STEPS)
        .map(|j| {
            let p = j as f32 / STEPS as f32;
            // Straight 0 to full right 1, full left -1.
            let side = match p {
                p if p <= 0.25 => p / 0.25,
                p if p <= 0.5 => (0.5 - p) / 0.25,
                p if p <= 0.75 => -(p - 0.5) / 0.25,
                p => -(1.0 - p) / 0.25,
            };
            let f = (mid + side * mid).round().clamp(0.0, last as f32) as usize;
            motion.frames[f].clone()
        })
        .collect();
    Some(mm2_formats::anim::Motion { frames })
}

/// The riding's steer motions, by the second game's names: the rider's
/// seated (`D`) and standing (`U`) turns and its stopped poses, and the
/// bike's bars, which the first game keeps in one motion (`HBars45`).
const RIDER_STEER: [&str; 9] = ["Turn1D", "Turn2D", "Turn3D", "Turn1U", "Turn2U", "Turn3U", "LeanR01", "LeanR02", "LeanR03"];
const BIKE_STEER: [&str; 3] = ["BTurn2D", "BTurn2U", "BLeanR02"];

/// The first game's motions as the second game's riding plays them:
/// - the steer motions laid out in the second game's quarters
///   ([`quartered`]); the bike's bars from `HBars45`;
/// - `CrosOv1`-`3` and `CrosBik1`-`3` are the second game's air poses,
///   which it plays on every jump and turns the bike by itself; the first
///   game's swing the whole bike and rider through a cross-up, so on every
///   jump the rider came off the bike. Their straight middle frame, held,
///   is the air pose instead.
fn fitted(list: Vec<NamedMotion>, rider: bool) -> Vec<NamedMotion> {
    let is = |m: &NamedMotion, n: &str| m.0.eq_ignore_ascii_case(n);
    let mut out: Vec<NamedMotion> = Vec::new();
    for m in &list {
        if m.0.to_ascii_lowercase().starts_with(if rider { "crosov" } else { "crosbik" }) {
            continue;
        }
        if rider && RIDER_STEER.iter().any(|n| is(m, n)) {
            // The riding plays the seated turns (`D`) at speed. The first
            // game blends its seated and standing turns there by the
            // bike's rise and fall (mcm.exe 0x4af064: weight 0x734 =
            // 0.5 + 0.5 * vertical speed / 32.2, clamped; 0x431250), so on
            // level ground its rider rides half way between the two.
            let half;
            let source = match m.0.to_ascii_lowercase().as_str() {
                d @ ("turn1d" | "turn2d" | "turn3d") => {
                    let u = format!("{}u", &d[..d.len() - 1]);
                    match list.iter().find(|o| o.0.eq_ignore_ascii_case(&u)) {
                        Some(up) => {
                            half = (m.0.clone(), mixed(&m.1, &up.1, 0.5), m.2, m.3);
                            &half
                        }
                        None => m,
                    }
                }
                _ => m,
            };
            if let Some(q) = quartered(&source.1) {
                out.push((m.0.clone(), q, m.2, m.3));
            }
            continue;
        }
        out.push(m.clone());
    }
    if !rider {
        if let Some(q) = list.iter().find(|m| is(m, "HBars45")).and_then(|m| quartered(&m.1).map(|q| (q, m.2))) {
            out.extend(BIKE_STEER.iter().map(|n| (n.to_string(), q.0.clone(), q.1, false)));
        }
    }
    let (from, names) = if rider { ("CrosOv2", ["CrosOv1", "CrosOv2", "CrosOv3"]) } else { ("CrosBik2", ["CrosBik1", "CrosBik2", "CrosBik3"]) };
    if let Some((_, m, fps, _)) = list.iter().find(|m| is(m, from)) {
        if let Some(h) = held(m, m.frames.len() / 2) {
            out.extend(names.iter().map(|n| (n.to_string(), h.clone(), *fps, true)));
        }
    }
    out
}

/// The menus' rider motions for the first game's rider: the second game's
/// waiting and idle poses are fitted to its own taller bike, so on the
/// first game's the rider floated above the seat. It sits as it rides
/// instead: the first game's `Turn2D` (seated, bars straight) held.
pub fn menu_motions() -> Vec<NamedMotion> {
    let list = motions(true);
    let Some((_, m, fps, _)) = list.iter().find(|m| m.0.eq_ignore_ascii_case("Turn2D")) else {
        return Vec::new();
    };
    let Some(h) = held(m, m.frames.len() / 2) else { return Vec::new() };
    ["WaitR", "LookLeftR", "LookRightR", "StretchR"]
        .into_iter()
        .map(|n| (n.to_string(), h.clone(), *fps, n == "WaitR"))
        .collect()
}

/// Whether a model (a shape's name, `mm1_rider`) is the first game's.
pub fn is_shape(model: &str) -> bool {
    matches!(stem(model).as_str(), BIKE | RIDER)
}

/// Whether a bike's race model is the first game's.
pub fn is_bike(model: &str) -> bool {
    stem(model) == BIKE
}

/// Whether `name` is one of the first game's paints.
pub fn is_paint(name: &str) -> bool {
    paint(name).is_some()
}

/// A paint by its name in the lists (`mm1_red_bike04`): width, height, RGBA.
pub fn paint(name: &str) -> Option<(u32, u32, Vec<u8>)> {
    let n = stem(name.rsplit(['/', '\\']).next().unwrap_or(name));
    let rest = n.strip_prefix("mm1_")?;
    let (colour, paint) = rest.split_once('_')?;
    decoded(colour)?.get(paint).cloned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names() {
        assert_eq!(paint_name("red", "bike04"), "mm1_red_bike04");
        assert_eq!(paint_name("blu", "rider10"), "mm1_blu_rider10");
        assert_eq!(stem("Bike04.TGA"), "bike04");
    }
}
