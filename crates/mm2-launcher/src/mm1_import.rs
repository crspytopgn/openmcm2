//! Bringing in the player's own first Motocross Madness (1998) from a
//! `.zip` or a CD image, for the MM1 tracks and bikes extra: the game
//! (wherever its folder is in the zip or on the disc, or packed in the
//! installer's cabinets), or add-on track packs (a ModDB zip's `.scn`,
//! `.trn`, `.dat` and `.tga`). Only what the extra reads is copied, on
//! this computer: nothing is downloaded or sent anywhere.
//!
//! The game goes to `MM1` in the user folder, add-on packs each to a
//! folder of their own under `MM1ADDONS` there, which the game looks in
//! too (crates/mm2-viewer/src/mm1_tracks.rs).

use crate::freepack::Progress;
use crate::iso::{Entry, Image};
use std::io::{self, Cursor};
use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering;
use std::sync::Arc;

/// The folder (in the user folder) the game is copied to.
pub const GAME: &str = "MM1";
/// The folder (in the user folder) add-on packs are unpacked under.
pub const ADDONS: &str = "MM1ADDONS";

/// What was brought in.
#[derive(Debug, PartialEq)]
pub enum Done {
    /// The game, in this folder, with this many tracks.
    Game(PathBuf, usize),
    /// Add-on tracks: how many, from how many packs.
    AddOns(usize, usize),
}

/// The disc images a zip may hold.
const IMAGES: [&str; 5] = [".iso", ".bin", ".img", ".mdf", ".nrg"];

/// Whether `path` (from the game's folder, `/` between folders) is one
/// the extra reads: the tracks, bike and rider, their motions, the gate
/// models and the sounds (as the browser page keeps, web/index.html).
fn wanted(path: &str) -> bool {
    let l = path.to_ascii_lowercase();
    const DIRS: [&str; 5] = ["teraform/", "sbike/", "stadiums/", "audio/", "geometry/"];
    const SKIP: [&str; 11] = [".bmp", ".asc", ".avi", ".exe", ".dll", ".htm", ".html", ".gif", ".bik", ".jpg", ".txt"];
    let maps = matches!(l.as_str(), "maps/objects.tex" | "maps/objects.cmp" | "maps/stadiums.tex" | "maps/stadiums.cmp");
    (maps || DIRS.iter().any(|d| l.starts_with(d))) && !SKIP.iter().any(|s| l.ends_with(s))
}

/// The files an add-on pack's tracks are made of.
fn addon_file(path: &str) -> bool {
    let l = path.to_ascii_lowercase();
    [".scn", ".trn", ".dat", ".wpt", ".tga", ".cub", ".pcx"].iter().any(|e| l.ends_with(e))
}

/// Only plain paths: no `..`, nothing from the root.
fn safe(rel: &str) -> bool {
    !rel.is_empty() && !rel.starts_with('/') && !rel.contains(':') && rel.split('/').all(|p| !p.is_empty() && p != "..")
}

/// Somewhere files are read from: a zip, a CD image, or a cabinet.
enum Archive {
    Zip(zip::ZipArchive<std::fs::File>),
    Image(Image),
    Cab(cab::Cabinet<Cursor<Vec<u8>>>),
}

/// One file in an [`Archive`].
#[derive(Clone)]
enum Handle {
    Zip(usize),
    Image(Entry),
    Cab(String),
}

struct File {
    /// Its path, `/` between folders, as the archive has it.
    path: String,
    size: u64,
    at: Handle,
}

impl Archive {
    fn open(path: &Path) -> Result<Archive, String> {
        let shown = |e: &dyn std::fmt::Display| format!("{}: {e}", path.display());
        if path.extension().is_some_and(|e| e.eq_ignore_ascii_case("zip")) {
            let f = std::fs::File::open(path).map_err(|e| shown(&e))?;
            return zip::ZipArchive::new(f).map(Archive::Zip).map_err(|e| shown(&e));
        }
        Image::open(path).map(Archive::Image).map_err(|e| shown(&e))
    }

    fn files(&mut self) -> io::Result<Vec<File>> {
        Ok(match self {
            Archive::Zip(z) => (0..z.len())
                .filter_map(|i| {
                    let f = z.by_index_raw(i).ok()?;
                    let path = f.name().ok()?.replace('\\', "/");
                    (!f.is_dir()).then(|| File { path, size: f.size(), at: Handle::Zip(i) })
                })
                .collect(),
            Archive::Image(img) => {
                let root = img.find("")?.ok_or_else(|| io::Error::other("no root folder"))?;
                img.walk(&root)?
                    .into_iter()
                    .filter(|(_, e)| !e.dir)
                    .map(|(p, e)| File {
                        path: p.to_string_lossy().replace('\\', "/"),
                        size: e.size,
                        at: Handle::Image(e),
                    })
                    .collect()
            }
            Archive::Cab(c) => c
                .folder_entries()
                .flat_map(|f| f.file_entries().map(|e| (e.name().to_string(), e.uncompressed_size() as u64)).collect::<Vec<_>>())
                .map(|(name, size)| File { path: name.replace('\\', "/"), size, at: Handle::Cab(name) })
                .collect(),
        })
    }

    /// Streams a file to `out`.
    fn copy(&mut self, at: &Handle, out: &mut impl io::Write) -> io::Result<u64> {
        match (self, at) {
            (Archive::Zip(z), Handle::Zip(i)) => io::copy(&mut z.by_index(*i).map_err(io::Error::other)?, out),
            (Archive::Image(img), Handle::Image(e)) => {
                let bytes = img.read_file(e)?;
                out.write_all(&bytes)?;
                Ok(bytes.len() as u64)
            }
            (Archive::Cab(c), Handle::Cab(name)) => io::copy(&mut c.read_file(name)?, out),
            _ => Err(io::Error::other("mixed up archive")),
        }
    }

    fn read(&mut self, at: &Handle) -> io::Result<Vec<u8>> {
        let mut v = Vec::new();
        self.copy(at, &mut v)?;
        Ok(v)
    }
}

/// Where the game's folder is among `files`: the shortest path holding
/// `sbike/` (its bike: tracks alone are an add-on pack).
fn game_root(files: &[File]) -> Option<String> {
    files
        .iter()
        .filter_map(|f| {
            let l = f.path.to_ascii_lowercase();
            if l.starts_with("sbike/") {
                Some(String::new())
            } else {
                l.find("/sbike/").map(|i| f.path[..i + 1].to_string())
            }
        })
        .min_by_key(|r| r.len())
}

/// Brings in what `path` holds (see the module's notes) under the user
/// folder `user`, on a thread of its own.
#[cfg(test)]
pub fn import(path: PathBuf, user: PathBuf) -> Arc<Progress> {
    import_all(vec![path], user)
}

/// [`import`] for each of `paths` in turn, the biggest (the game) first.
/// The result is the folder to use: the game's, or the add-ons' when only
/// add-ons came in; the stage says what came in.
pub fn import_all(mut paths: Vec<PathBuf>, user: PathBuf) -> Arc<Progress> {
    // A .cue or .mds picked with its image: the image is read once.
    let stems: Vec<_> = paths.iter().filter(|p| !is_sheet(p)).map(|p| p.with_extension("")).collect();
    paths.retain(|p| !is_sheet(p) || !stems.contains(&p.with_extension("")));
    paths.sort_by_key(|p| std::cmp::Reverse(std::fs::metadata(p).map(|m| m.len()).unwrap_or(0)));
    let progress = Arc::new(Progress::default());
    let p = progress.clone();
    std::thread::spawn(move || {
        let mut game = None;
        let (mut tracks, mut packs) = (0, 0);
        let mut failed = Vec::new();
        for path in &paths {
            match run(path, &user, &p) {
                Ok(Done::Game(dir, n)) => game = Some((dir, n)),
                Ok(Done::AddOns(n, k)) => (tracks, packs) = (tracks + n, packs + k),
                Err(e) if e == "cancelled" => {
                    *p.result.lock().unwrap() = Some(Err(e));
                    return;
                }
                Err(e) => failed.push(e),
            }
        }
        let mut said: Vec<String> = Vec::new();
        if let Some((dir, n)) = &game {
            said.push(describe(&Done::Game(dir.clone(), *n)));
        }
        if packs > 0 {
            said.push(describe(&Done::AddOns(tracks, packs)));
        }
        let r = if said.is_empty() {
            Err(failed.join("; "))
        } else {
            said.extend(failed);
            *p.stage.lock().unwrap() = said.join(" ");
            Ok(game.map(|(d, _)| d).unwrap_or_else(|| user.join(ADDONS)))
        };
        *p.result.lock().unwrap() = Some(r);
    });
    progress
}

fn is_sheet(p: &Path) -> bool {
    p.extension().is_some_and(|e| e.eq_ignore_ascii_case("cue") || e.eq_ignore_ascii_case("mds"))
}

/// What to tell the player once it's in.
pub fn describe(done: &Done) -> String {
    match done {
        Done::Game(_, 1) => "Your MM1 is in: its track is in the race lists with (MM1) after its name, and its bike and riders are in the bike and outfit lists.".into(),
        Done::AddOns(1, 1) => "1 MM1 add-on track is in the race lists with (MM1) after its name.".into(),
        Done::Game(_, n) => format!("Your MM1 is in: {n} tracks are in the race lists with (MM1) after their names, and its bike and riders are in the bike and outfit lists."),
        Done::AddOns(n, 1) => format!("{n} MM1 add-on tracks are in the race lists with (MM1) after their names."),
        Done::AddOns(n, packs) => format!("{n} MM1 add-on tracks from {packs} packs are in the race lists with (MM1) after their names."),
    }
}

fn run(path: &Path, user: &Path, p: &Progress) -> Result<Done, String> {
    *p.stage.lock().unwrap() = format!("Reading {}…", name_of(path));
    // The free demo's zip or installer: unpacked as the demo download is.
    let size = std::fs::metadata(path).map(|m| m.len()).unwrap_or(0);
    if size == mm2_formats::mm1_demo::SIZE || size == mm2_formats::mm1_demo::INSTALLER_SIZE {
        let bytes = std::fs::read(path).map_err(|e| format!("{}: {e}", path.display()))?;
        if let Ok(files) = mm2_formats::mm1_demo::unpack(&bytes, |_, _| {}) {
            let dest = user.join("MM1DEMO");
            let n = files.iter().filter(|(f, _)| f.ends_with(".SCN")).count();
            write_all(&dest, files)?;
            return Ok(Done::Game(dest, n));
        }
    }
    let mut a = Archive::open(path)?;
    bring_in(&mut a, &name_of(path), user, p, 0)
}

fn name_of(path: &Path) -> String {
    path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()
}

fn bring_in(a: &mut Archive, name: &str, user: &Path, p: &Progress, depth: u32) -> Result<Done, String> {
    let files = a.files().map_err(|e| format!("{name}: {e}"))?;
    // The game.
    if let Some(root) = game_root(&files) {
        let keep: Vec<&File> = files
            .iter()
            .filter(|f| f.path.len() > root.len() && f.path[..root.len()].eq_ignore_ascii_case(&root) && wanted(&f.path[root.len()..]))
            .collect();
        let dest = user.join(GAME);
        let tmp = dest.with_extension("part");
        fresh(&tmp)?;
        p.total.store(keep.iter().map(|f| f.size).sum::<u64>().max(1), Ordering::Relaxed);
        p.done.store(0, Ordering::Relaxed);
        *p.stage.lock().unwrap() = format!("Copying Motocross Madness 1 out of {name}…");
        let mut tracks = 0;
        for f in keep {
            let rel = &f.path[root.len()..];
            if !safe(rel) {
                continue;
            }
            if p.cancel.load(Ordering::Relaxed) {
                let _ = std::fs::remove_dir_all(&tmp);
                return Err("cancelled".into());
            }
            let l = rel.to_ascii_lowercase();
            tracks += usize::from(l.starts_with("teraform/") && l.ends_with(".scn"));
            let out = tmp.join(rel);
            make_parent(&out)?;
            let mut w = std::fs::File::create(&out).map_err(|e| format!("{}: {e}", out.display()))?;
            a.copy(&f.at, &mut w).map_err(|e| format!("{name}: {}: {e}", f.path))?;
            p.done.fetch_add(f.size, Ordering::Relaxed);
        }
        swap(&tmp, &dest)?;
        return Ok(Done::Game(dest, tracks));
    }
    // Add-on tracks.
    if files.iter().any(|f| f.path.to_ascii_lowercase().ends_with(".scn")) {
        let pack: String = Path::new(name)
            .file_stem()
            .map(|s| s.to_string_lossy().chars().map(|c| if c.is_ascii_alphanumeric() || c == '-' { c } else { '_' }).collect())
            .unwrap_or_else(|| "addon".into());
        let keep: Vec<&File> = files.iter().filter(|f| addon_file(&f.path) && safe(&f.path)).collect();
        let dest = user.join(ADDONS).join(&pack);
        let tmp = dest.with_extension("part");
        fresh(&tmp)?;
        p.total.store(keep.iter().map(|f| f.size).sum::<u64>().max(1), Ordering::Relaxed);
        p.done.store(0, Ordering::Relaxed);
        *p.stage.lock().unwrap() = format!("Unpacking the tracks in {name}…");
        let mut tracks = 0;
        for f in keep {
            tracks += usize::from(f.path.to_ascii_lowercase().ends_with(".scn"));
            let out = tmp.join(&f.path);
            make_parent(&out)?;
            let mut w = std::fs::File::create(&out).map_err(|e| format!("{}: {e}", out.display()))?;
            a.copy(&f.at, &mut w).map_err(|e| format!("{name}: {}: {e}", f.path))?;
            p.done.fetch_add(f.size, Ordering::Relaxed);
        }
        swap(&tmp, &dest)?;
        return Ok(Done::AddOns(tracks, 1));
    }
    if depth < 2 {
        // The installer's cabinets (on the CD or in the zip): each looked
        // through for the game.
        let cabs: Vec<&File> = files.iter().filter(|f| f.path.to_ascii_lowercase().ends_with(".cab")).collect();
        for f in &cabs {
            *p.stage.lock().unwrap() = format!("Looking in {}…", f.path);
            let Ok(bytes) = a.read(&f.at) else { continue };
            let Ok(c) = cab::Cabinet::new(Cursor::new(bytes)) else { continue };
            if let Ok(done) = bring_in(&mut Archive::Cab(c), &f.path, user, p, depth + 1) {
                return Ok(done);
            }
        }
        // A CD image in a zip: unpacked beside the copy, then read.
        if matches!(a, Archive::Zip(_)) {
            if let Some(img) = files.iter().filter(|f| IMAGES.iter().any(|e| f.path.to_ascii_lowercase().ends_with(e))).max_by_key(|f| f.size) {
                let tmp = user.join("MM1.image");
                make_parent(&tmp)?;
                *p.stage.lock().unwrap() = format!("Unpacking {} out of {name}…", img.path);
                p.total.store(img.size.max(1), Ordering::Relaxed);
                p.done.store(0, Ordering::Relaxed);
                {
                    let mut w = std::fs::File::create(&tmp).map_err(|e| format!("{}: {e}", tmp.display()))?;
                    a.copy(&img.at, &mut w).map_err(|e| format!("{name}: {e}"))?;
                }
                let r = Image::open(&tmp)
                    .map_err(|e| format!("{}: {e}", img.path))
                    .and_then(|i| bring_in(&mut Archive::Image(i), &img.path, user, p, depth + 1));
                let _ = std::fs::remove_file(&tmp);
                return r;
            }
        }
    }
    Err(format!("{name} doesn't look like Motocross Madness 1: there's no sbike folder (the game) and no .scn tracks (add-ons) in it"))
}

fn make_parent(path: &Path) -> Result<(), String> {
    match path.parent() {
        Some(d) => std::fs::create_dir_all(d).map_err(|e| format!("{}: {e}", d.display())),
        None => Ok(()),
    }
}

fn fresh(dir: &Path) -> Result<(), String> {
    if dir.exists() {
        std::fs::remove_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    }
    std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))
}

/// `tmp` takes `dest`'s place.
fn swap(tmp: &Path, dest: &Path) -> Result<(), String> {
    if dest.exists() {
        std::fs::remove_dir_all(dest).map_err(|e| format!("{}: {e}", dest.display()))?;
    }
    std::fs::rename(tmp, dest).map_err(|e| format!("{}: {e}", dest.display()))
}

fn write_all(dest: &Path, files: Vec<(String, Vec<u8>)>) -> Result<(), String> {
    let tmp = dest.with_extension("part");
    fresh(&tmp)?;
    for (rel, data) in files {
        let out = tmp.join(&rel);
        make_parent(&out)?;
        std::fs::write(&out, data).map_err(|e| format!("{}: {e}", out.display()))?;
    }
    swap(&tmp, dest)
}

/// The add-on packs brought in, and how many tracks they hold.
pub fn addons(user: &Path) -> (usize, usize) {
    let Ok(rd) = std::fs::read_dir(user.join(ADDONS)) else { return (0, 0) };
    let mut packs = 0;
    let mut tracks = 0;
    for d in rd.flatten().map(|e| e.path()).filter(|p| p.is_dir()) {
        packs += 1;
        let mut todo = vec![d];
        while let Some(d) = todo.pop() {
            for p in std::fs::read_dir(&d).into_iter().flatten().flatten().map(|e| e.path()) {
                if p.is_dir() {
                    todo.push(p);
                } else if p.extension().is_some_and(|e| e.eq_ignore_ascii_case("scn")) {
                    tracks += 1;
                }
            }
        }
    }
    (packs, tracks)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    fn zip_of(path: &Path, files: &[(&str, &[u8])]) {
        let mut z = zip::ZipWriter::new(std::fs::File::create(path).unwrap());
        for (name, data) in files {
            z.start_file(*name, zip::write::SimpleFileOptions::default()).unwrap();
            z.write_all(data).unwrap();
        }
        z.finish().unwrap();
    }

    fn wait(p: &Arc<Progress>) -> Result<PathBuf, String> {
        loop {
            if let Some(r) = p.result.lock().unwrap().take() {
                return r;
            }
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
    }

    #[test]
    fn keeps_only_what_the_extra_reads() {
        assert!(wanted("SBIKE/BIKE.SLT"));
        assert!(wanted("teraform/national/nation16.trn"));
        assert!(wanted("maps/objects.tex"));
        assert!(!wanted("mcm.exe"));
        assert!(!wanted("sbike/readme.txt"));
        assert!(!wanted("help/index.htm"));
        assert!(!safe("../x"));
        assert!(!safe("/etc/x"));
        assert!(safe("a/b.scn"));
    }

    #[test]
    fn game_in_a_zip_and_add_ons() {
        let dir = std::env::temp_dir().join(format!("mm1-import-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let user = dir.join("user");
        let game = dir.join("Motocross Madness.zip");
        zip_of(
            &game,
            &[
                ("Motocross Madness/mcm.exe", b"MZ"),
                ("Motocross Madness/sbike/bike.slt", b"bike"),
                ("Motocross Madness/teraform/national/nation16.scn", b"scn"),
                ("Motocross Madness/teraform/national/nation16.trn", b"trn"),
                ("Motocross Madness/help/x.htm", b"no"),
            ],
        );
        let to = wait(&import(game, user.clone())).unwrap();
        assert_eq!(to, user.join(GAME));
        assert!(to.join("sbike/bike.slt").is_file());
        assert!(to.join("teraform/national/nation16.trn").is_file());
        assert!(!to.join("mcm.exe").exists());
        assert!(!to.join("help").exists());

        let pack = dir.join("skylab se.zip");
        zip_of(&pack, &[("nation16x.scn", b"s"), ("Nation16x.trn", b"t"), ("readme.txt", b"r"), ("../evil.scn", b"e")]);
        let to = wait(&import(pack, user.clone())).unwrap();
        assert_eq!(to, user.join(ADDONS));
        assert!(to.join("skylab_se/nation16x.scn").is_file());
        assert!(to.join("skylab_se/Nation16x.trn").is_file());
        assert!(!to.join("skylab_se/readme.txt").exists());
        assert!(!dir.join("user/MM1ADDONS/evil.scn").exists());
        assert_eq!(addons(&user), (1, 1));

        let junk = dir.join("junk.zip");
        zip_of(&junk, &[("hello.txt", b"hi")]);
        assert!(wait(&import(junk, user)).is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Real files: `MM1_IMPORT_TEST="a.zip b.iso" MM1_IMPORT_USER=dir`.
    #[test]
    #[ignore]
    fn real_files() {
        let paths = std::env::var("MM1_IMPORT_TEST").unwrap().split(' ').map(PathBuf::from).collect();
        let user = PathBuf::from(std::env::var("MM1_IMPORT_USER").unwrap());
        let p = import_all(paths, user);
        let r = wait(&p);
        println!("{r:?}\n{}", p.stage.lock().unwrap());
        r.unwrap();
    }
}
