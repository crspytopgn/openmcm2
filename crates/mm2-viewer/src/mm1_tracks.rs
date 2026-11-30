//! The first Motocross Madness's outdoor tracks (an extra, off unless the
//! player names their own MM1 folder, `--mm1-folder`). Each track there
//! (a `.scn` beside its version 2 `.trn`, as the game's `teraform`
//! folders and the add-on track packs have them) is listed with the
//! second game's events, `MM1_<NAME>.ENV`, put together the first time
//! it is listed (`mm2_formats::mm1::env`): its own ground, scene and
//! course. Nationals ride the `.dat` course, the waypoint races (its
//! Baja) their `.wpt`, and the quarries are Stunt Quarries. The season
//! (Supercross, in the second game's stadium) and canyon tracks (as
//! Nationals) ride their course of track pieces.
//! The player's files stay where they are and are never sent anywhere.

use mm2_formats::mm1::{self, Kind};
use std::path::{Path, PathBuf};

/// The making of the tracks: a newer one remakes those made before it.
const MADE: &str = "mm1-6";
/// How deep under the folder tracks are looked for.
const DEPTH: usize = 5;

/// The player's MM1 folder: the one they picked, or else one found
/// beside the game (`found`).
pub fn folder() -> Option<PathBuf> {
    let f = &crate::tweaks::more().mm1_folder;
    if !f.is_empty() {
        return Some(PathBuf::from(f)).filter(|p| crate::fs::is_dir(p));
    }
    static FOUND: std::sync::OnceLock<Option<PathBuf>> = std::sync::OnceLock::new();
    FOUND.get_or_init(|| found(crate::freepack::game())).clone()
}

/// Where a first-game install is looked for when none was picked.
const INSTALLS: [&str; 4] = [
    "C:\\Program Files (x86)\\Microsoft Games\\Motocross Madness",
    "C:\\Program Files\\Microsoft Games\\Motocross Madness",
    "C:\\Program Files (x86)\\Motocross Madness",
    "C:\\Program Files\\Motocross Madness",
];

/// Whether `dir` is a first-game install: its bike folder or its game.
fn is_mm1(dir: &Path) -> bool {
    find_in(dir, "mcm.exe").is_some() || crate::fs::is_dir(&dir.join("sbike")) || crate::fs::is_dir(&dir.join("SBIKE"))
}

/// A first-game install found by itself: in the game's folder or beside
/// it (the folders in it and in the one it is in), or where Windows
/// installs it.
fn found(game: Option<&Path>) -> Option<PathBuf> {
    let mut places: Vec<PathBuf> = Vec::new();
    // In a browser the play page puts the MM1 folder the player picked
    // at /mm1 (web/index.html).
    if cfg!(target_arch = "wasm32") {
        #[cfg(target_arch = "wasm32")]
        unpack_demo_in_browser();
        places.push(PathBuf::from("/mm1"));
    }
    if let Some(game) = game {
        for dir in [Some(game), game.parent()].into_iter().flatten() {
            if let Ok(entries) = crate::fs::read_dir(dir) {
                let mut subs: Vec<PathBuf> = entries.filter_map(|e| e.ok().map(|e| e.path())).filter(|p| crate::fs::is_dir(p)).collect();
                subs.sort();
                places.extend(subs);
            }
        }
    }
    places.extend(INSTALLS.iter().map(PathBuf::from));
    // The browser's /mm1 may hold only add-on tracks, with no game.
    let hit = places.into_iter().find(|p| is_mm1(p) || (p == Path::new("/mm1") && crate::fs::is_dir(&p.join("teraform"))));
    if let Some(p) = &hit {
        eprintln!("Motocross Madness (1998) found at {}", p.display());
    }
    hit
}

/// Where the browser page keeps the first game's demo it downloaded
/// (web/index.html): the Internet Archive's zip, as it came.
#[cfg(target_arch = "wasm32")]
const DEMO_ZIP: &str = "/mm1/MotocrossMadnessDemo.zip";

/// In a browser: the first game's demo the page kept, unpacked into
/// `/mm1` for this visit (`mm2_formats::mm1_demo`), when it is there and
/// no MM1 folder was picked over it.
#[cfg(target_arch = "wasm32")]
fn unpack_demo_in_browser() {
    if !crate::fs::is_file(DEMO_ZIP) || crate::fs::is_dir("/mm1/sbike") {
        return;
    }
    let Ok(zip) = crate::fs::read(DEMO_ZIP) else {
        return;
    };
    match mm2_formats::mm1_demo::unpack(&zip, |_, _| {}) {
        Ok(files) => {
            for (path, data) in files {
                crate::fs::put_game(format!("/mm1/{path}"), &data);
            }
        }
        Err(e) => eprintln!("the MM1 demo: {e}"),
    }
}

/// Where the launcher unpacks add-on track packs the player picked as
/// zips (crates/mm2-launcher/src/mm1_import.rs), a folder for each, kept
/// apart from the player's own MM1 folder. In a browser they are under
/// /mm1/teraform/addons instead, so found with the rest.
pub const ADDONS: &str = "MM1ADDONS";

fn addons() -> Option<PathBuf> {
    if cfg!(target_arch = "wasm32") {
        return None;
    }
    Some(mm2_settings::user_dir().join(ADDONS)).filter(|d| crate::fs::is_dir(d))
}

/// Whether the extra is on.
pub fn on() -> bool {
    folder().is_some() || addons().is_some()
}

/// One first-game track found in the player's folder.
struct Source {
    scene: PathBuf,
    terrain: PathBuf,
    /// Its `.dat` (laps) or `.wpt` (gates).
    course: Option<PathBuf>,
    kind: Kind,
    /// The scene's file name without its extension, upper case.
    stem: String,
}

/// The file beside a made track saying which making it is.
fn marker(path: &Path) -> PathBuf {
    path.with_extension("mm1")
}

/// A name in `dir` matching `name` in any case.
fn find_in(dir: &Path, name: &str) -> Option<PathBuf> {
    let exact = dir.join(name);
    if crate::fs::is_file(&exact) {
        return Some(exact);
    }
    crate::fs::read_dir(dir)
        .ok()?
        .filter_map(|e| e.ok().map(|e| e.path()))
        .find(|p| p.file_name().is_some_and(|n| n.to_string_lossy().eq_ignore_ascii_case(name)))
}

/// The file name a scene gives, without any folder.
fn bare(name: &str) -> &str {
    name.rsplit(['\\', '/']).next().unwrap_or(name)
}

fn source(dir: &Path, scene: &Path) -> Option<Source> {
    let text = crate::fs::read(scene).ok().map(|b| String::from_utf8_lossy(&b).into_owned())?;
    let terrain = find_in(dir, bare(&mm1::terrain_file(&text)?))?;
    // Only the first game's terrains: a second-game track left in the
    // folder is not one of these.
    let head = crate::fs::read(&terrain).ok()?;
    if !mm1::is_trn(head.get(..8)?) {
        return None;
    }
    let stem = scene.file_stem()?.to_string_lossy().to_ascii_uppercase();
    let in_folder = |name: &str| dir.file_name().is_some_and(|d| d.eq_ignore_ascii_case(name));
    // Gates from the `.wpt` the scene names, or one by its own name.
    let wpt = match mm1::waypoint_file(&text) {
        Some(w) => Some(find_in(dir, bare(&w))?),
        None => find_in(dir, &format!("{stem}.wpt")),
    };
    let (kind, course) = if let Some(wpt) = wpt {
        (Kind::Gates, Some(wpt))
    } else if in_folder("quarries") {
        (Kind::Stunt, None)
    } else if in_folder("season") {
        let dat = find_in(dir, &format!("{stem}.dat"))?;
        mm1::parse_pieces(&crate::fs::read(&dat).ok()?).ok()?;
        (Kind::Supercross, Some(dat))
    } else {
        // A lap course: a list of points, or (the season's and the
        // canyons') the grid of track pieces.
        let dat = find_in(dir, &format!("{stem}.dat"))?;
        mm1::parse_course(&crate::fs::read(&dat).ok()?).ok()?;
        (Kind::Laps, Some(dat))
    };
    Some(Source { scene: scene.to_path_buf(), terrain, course, kind, stem })
}

fn scan(dir: &Path, depth: usize, out: &mut Vec<Source>) {
    let Ok(entries) = crate::fs::read_dir(dir) else { return };
    let mut paths: Vec<PathBuf> = entries.filter_map(|e| e.ok().map(|e| e.path())).collect();
    paths.sort();
    for p in paths {
        if crate::fs::is_dir(&p) {
            if depth > 0 {
                scan(&p, depth - 1, out);
            }
            continue;
        }
        if !p.extension().is_some_and(|e| e.eq_ignore_ascii_case("scn")) {
            continue;
        }
        let Some(s) = source(dir, &p) else { continue };
        // The same track twice (the game's own and an add-on pack's copy,
        // or two packs): the first found.
        if out.iter().any(|o| o.stem == s.stem) {
            continue;
        }
        out.push(s);
    }
}

fn sources() -> Vec<Source> {
    let mut out = Vec::new();
    // The game's own tracks first, so a pack's copy of one is passed over.
    for dir in [folder(), addons()].into_iter().flatten() {
        scan(&dir, DEPTH, &mut out);
    }
    out
}

/// What a first-game track is called in the event list.
fn shown(scene: &str, stem: &str) -> String {
    format!("{} (MM1)", mm1::scene_name(scene).unwrap_or_else(|| stem.to_string()))
}

/// The made track's stem: the first game's name, marked as its.
fn file_stem(stem: &str) -> String {
    format!("MM1_{stem}")
}

/// Makes `path` from `s` unless it is there from this making.
fn make(s: &Source, path: &Path) -> Result<(), String> {
    // The first game's own gates, when the folder has them: a folder
    // that gains them later remakes its tracks.
    let gates = folder().is_some_and(|f| crate::mm1_rides::has_gates(&f));
    let made = if gates { format!("{MADE}+gates") } else { MADE.to_string() };
    if crate::fs::is_file(path) && crate::fs::read(marker(path)).is_ok_and(|m| m == made.as_bytes()) {
        return Ok(());
    }
    let read = |p: &Path| crate::fs::read(p).map_err(|e| format!("{}: {e}", p.display()));
    let scene = String::from_utf8_lossy(&read(&s.scene)?).into_owned();
    let dir = s.scene.parent().unwrap_or(Path::new("."));
    let preview = find_in(dir, &format!("{}.tga", s.stem)).and_then(|p| crate::fs::read(p).ok());
    let course = s.course.as_deref().map(read).transpose()?;
    // The scene's own sky, beside it.
    let sky = mm1::cube_file(&scene).and_then(|c| find_in(dir, bare(&c))).and_then(|p| crate::fs::read(p).ok());
    let env = mm1::env(&file_stem(&s.stem), s.kind, &scene, &read(&s.terrain)?, course.as_deref(), preview.as_deref(), gates, sky.as_deref())
        .map_err(|e| format!("{}: {e}", s.scene.display()))?;
    if let Some(dir) = path.parent() {
        let _ = crate::fs::create_dir_all(dir);
    }
    crate::fs::write(path, &env).map_err(|e| format!("{}: {e}", path.display()))?;
    let _ = crate::fs::write(marker(path), made.as_bytes());
    Ok(())
}

/// The first game's tracks for an event folder (`<game>/TERAFORM/NATIONAL`,
/// `BAJA` or `QUARRIES`), made into it as needed: each one's path and name.
pub fn listed(folder: &Path) -> Vec<(PathBuf, String)> {
    let Some(event) = folder.file_name().map(|n| n.to_string_lossy().to_ascii_uppercase()) else { return Vec::new() };
    if !on() {
        return Vec::new();
    }
    let mut out = Vec::new();
    for s in sources().into_iter().filter(|s| s.kind.folder() == event) {
        let path = folder.join(format!("{}.ENV", file_stem(&s.stem)));
        // A browser keeps nothing made between visits, so each track is
        // only made when it is ridden (`ensure`), not all on listing.
        if cfg!(target_arch = "wasm32") {
            let scene = crate::fs::read(&s.scene).map(|b| String::from_utf8_lossy(&b).into_owned()).unwrap_or_default();
            out.push((path, shown(&scene, &s.stem)));
            continue;
        }
        if let Err(e) = make(&s, &path) {
            eprintln!("MM1 track {}: {e}", s.stem);
            continue;
        }
        let scene = crate::fs::read(&s.scene).map(|b| String::from_utf8_lossy(&b).into_owned()).unwrap_or_default();
        out.push((path, shown(&scene, &s.stem)));
    }
    out
}

/// Whether `path` is one of these (made by this extra).
pub fn is_made(path: &Path) -> bool {
    crate::fs::is_file(marker(path))
}

/// Whether `path` is a first-game track: made by this extra, or named as
/// one (`MM1_<STEM>.ENV`, made only once ridden in the browser).
pub fn is_track(path: &Path) -> bool {
    is_made(path)
        || path
            .file_stem()
            .is_some_and(|s| s.to_string_lossy().to_ascii_uppercase().starts_with("MM1_"))
}

/// Makes the track `path` names if it isn't there (removed since it was
/// listed); anything else is left alone.
pub fn ensure(path: &Path) -> Result<(), String> {
    if crate::fs::is_file(path) {
        return Ok(());
    }
    let stem = path.file_stem().map(|s| s.to_string_lossy().to_ascii_uppercase()).unwrap_or_default();
    let Some(name) = stem.strip_prefix("MM1_") else { return Ok(()) };
    match sources().into_iter().find(|s| s.stem == name) {
        Some(s) => make(&s, path),
        None => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn found_beside_the_game() {
        let root = std::env::temp_dir().join(format!("mm1-found-{}", std::process::id()));
        let game = root.join("MM2");
        std::fs::create_dir_all(game.join("TERAFORM")).unwrap();
        std::fs::create_dir_all(root.join("Motocross Madness").join("sbike")).unwrap();
        assert_eq!(found(Some(&game)), Some(root.join("Motocross Madness")));
        // The second game's own folder is not taken for the first's.
        assert!(!is_mm1(&game));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn names() {
        assert_eq!(file_stem("NATION09X"), "MM1_NATION09X");
        assert_eq!(shown("[SceneInfo]\nSceneName=Pit Peeve\n", "NATION09X"), "Pit Peeve (MM1)");
        assert_eq!(shown("", "NATION09X"), "NATION09X (MM1)");
        assert_eq!(bare("particles\\Track15P.tga"), "Track15P.tga");
    }
}
