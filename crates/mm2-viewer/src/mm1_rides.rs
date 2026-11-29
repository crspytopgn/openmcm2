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
        [load(false), load(true)]
    })[usize::from(rider)]
    .clone()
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
