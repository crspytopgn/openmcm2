//! Where the saves, settings and downloads live: in a folder beside the
//! game itself ([`DATA_FOLDER`], in the folder the launcher and viewer, the
//! Mac app or the AppImage sit in), so everything stays on the drive the
//! game was put on. Only when that folder can't be written to (a
//! read-only place, or a build made from source) do they go in the
//! system's usual place for an app's files, as they all did before.
//!
//! Saves already in the system's place are moved beside the game once
//! ([`move_beside_game`]), with the folders `launcher.ini` names in them
//! changed to match, and a note left behind ([`MOVED`]) saying where they
//! went, so a copy of the game unpacked somewhere new still finds them.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Mutex, OnceLock};

/// The folder beside the game that holds everything.
pub const DATA_FOLDER: &str = "OpenMCM2-data";
/// Left in the system's place once its files are moved: the folder they
/// went to on its first line.
pub const MOVED: &str = "moved-to.txt";
/// The folder a move across drives copies into, renamed to
/// [`DATA_FOLDER`] once it is all there.
const PART: &str = "OpenMCM2-data.part";

/// The folder the game is installed in, as a release puts it: the one
/// holding the AppImage, the Mac app, or the launcher with the viewer
/// beside it. None for a build made from source, and in a browser.
pub fn install_dir() -> Option<PathBuf> {
    static DIR: OnceLock<Option<PathBuf>> = OnceLock::new();
    DIR.get_or_init(|| {
        if cfg!(target_arch = "wasm32") || crate::release::current().is_none() {
            return None;
        }
        if cfg!(target_os = "linux") {
            if let Some(image) = std::env::var_os("APPIMAGE").map(PathBuf::from).filter(|p| p.is_file()) {
                return image.parent().map(Path::to_path_buf);
            }
        }
        let exe = std::env::current_exe().ok()?;
        let exe = exe.canonicalize().map(plain).unwrap_or(exe);
        install_of(&exe)
    })
    .clone()
}

/// `path` without the `\\?\` Windows puts in front of a canonical path
/// (`\\?\D:\Games`), which takes no `/` and reads oddly where it's shown
/// or saved; kept for a network share, which needs it.
fn plain(path: PathBuf) -> PathBuf {
    match path.to_str().and_then(|p| p.strip_prefix(r"\\?\")) {
        Some(rest) if !rest.starts_with("UNC\\") => PathBuf::from(rest),
        _ => path,
    }
}

/// [`install_dir`] for the program at `exe`.
fn install_of(exe: &Path) -> Option<PathBuf> {
    let dir = exe.parent()?;
    // OpenMCM2.app/Contents/MacOS: the folder the app is in.
    if dir.ends_with("Contents/MacOS") {
        let app = dir.parent()?.parent()?;
        if app.extension().is_some_and(|e| e == "app") {
            return app.parent().map(Path::to_path_buf);
        }
    }
    let viewer = format!("mm2-viewer{}", std::env::consts::EXE_SUFFIX);
    let launcher = format!("mm2-launcher{}", std::env::consts::EXE_SUFFIX);
    (dir.join(viewer).is_file() || dir.join(launcher).is_file()).then(|| dir.to_path_buf())
}

/// Whether files can be made in `dir` (checked once).
fn writable(dir: &Path) -> bool {
    static YES: OnceLock<bool> = OnceLock::new();
    *YES.get_or_init(|| {
        let probe = dir.join(".openmcm2-write-check");
        let ok = fs::write(&probe, b"").is_ok();
        let _ = fs::remove_file(&probe);
        ok
    })
}

/// The system's place for an app's files: `%APPDATA%\MM2`,
/// `~/Library/Application Support/MM2` or `~/.local/share/mm2`.
pub fn system_dir() -> PathBuf {
    let env = |k: &str| std::env::var_os(k).map(PathBuf::from);
    if cfg!(target_os = "macos") {
        if let Some(home) = env("HOME") {
            return home.join("Library/Application Support/MM2");
        }
    } else if cfg!(windows) {
        if let Some(app) = env("APPDATA") {
            return app.join("MM2");
        }
    } else if let Some(data) = env("XDG_DATA_HOME") {
        return data.join("mm2");
    } else if let Some(home) = env("HOME") {
        return home.join(".local/share/mm2");
    }
    PathBuf::from("mm2-user")
}

/// The folder a [`MOVED`] note in `system` names, if it is still there.
pub fn moved_to(system: &Path) -> Option<PathBuf> {
    let text = fs::read_to_string(system.join(MOVED)).ok()?;
    let to = PathBuf::from(text.lines().next()?.trim());
    (to.is_absolute() && to.is_dir()).then_some(to)
}

/// Whether `dir` holds saves of its own (more than a [`MOVED`] note).
fn has_saves(dir: &Path) -> bool {
    fs::read_dir(dir).is_ok_and(|mut it| it.any(|e| e.is_ok_and(|e| e.file_name() != MOVED)))
}

/// The folder for everything, with no folder chosen by a front end or
/// `MM2_USER_DIR`: beside the game if it is there already, else wherever
/// earlier saves were moved to, else the system's place if it holds
/// saves not yet moved, else beside the game if that can be written to,
/// else the system's place.
pub fn find() -> PathBuf {
    find_in(install_dir().as_deref(), &system_dir(), writable)
}

fn find_in(install: Option<&Path>, system: &Path, writable: impl Fn(&Path) -> bool) -> PathBuf {
    if let Some(here) = install.map(|i| i.join(DATA_FOLDER)).filter(|d| d.is_dir()) {
        return here;
    }
    if let Some(to) = moved_to(system) {
        return to;
    }
    if has_saves(system) {
        return system.to_path_buf();
    }
    match install {
        Some(i) if writable(i) => i.join(DATA_FOLDER),
        _ => system.to_path_buf(),
    }
}

/// Saves in the system's place that can go beside the game: (from, to).
pub fn pending_move() -> Option<(PathBuf, PathBuf)> {
    if crate::USER_DIR.get().is_some() || std::env::var_os("MM2_USER_DIR").is_some() {
        return None;
    }
    let install = install_dir()?;
    pending_in(&install, &system_dir(), writable)
}

fn pending_in(install: &Path, system: &Path, writable: impl Fn(&Path) -> bool) -> Option<(PathBuf, PathBuf)> {
    let to = install.join(DATA_FOLDER);
    let unmoved = has_saves(system) && moved_to(system).is_none();
    (unmoved && !to.exists() && !to.starts_with(system) && !system.starts_with(install) && writable(install))
        .then(|| (system.to_path_buf(), to))
}

/// How a move across drives is going, for the launcher to show.
#[derive(Default)]
pub struct Progress {
    pub done: AtomicU64,
    pub total: AtomicU64,
    pub finished: AtomicBool,
    /// Why it didn't work, if it didn't (the saves stay where they were).
    pub error: Mutex<Option<String>>,
}

/// Moves the saves in the system's place beside the game, if there are
/// any to move: a rename on the same drive (at once), otherwise a copy,
/// checked, before the old files are deleted. `quick` only tries the
/// rename (for the game started on its own, with nothing to show a copy's
/// progress on). Returns where they went.
pub fn move_beside_game(quick: bool, progress: &Progress) -> io::Result<Option<PathBuf>> {
    let Some((from, to)) = pending_move() else {
        return Ok(None);
    };
    move_dir(&from, &to, quick, progress).map(|moved| moved.then_some(to))
}

/// Moves `from` to `to` (see [`move_beside_game`]): true once moved.
pub fn move_dir(from: &Path, to: &Path, quick: bool, progress: &Progress) -> io::Result<bool> {
    let parent = to.parent().ok_or_else(|| io::Error::other("no folder to move into"))?;
    if fs::rename(from, to).is_err() {
        if quick {
            return Ok(false);
        }
        copy_move(from, to, parent, progress)?;
    }
    fix_paths(to, from, to);
    let _ = fs::create_dir_all(from);
    let _ = fs::write(
        from.join(MOVED),
        format!("{}\n\nOpenMCM2 keeps its saves, settings and downloads beside the game now, in the folder above.\n", to.display()),
    );
    Ok(true)
}

/// Copies `from` to `to` through [`PART`] in `parent`, checks the copy,
/// then deletes `from`.
fn copy_move(from: &Path, to: &Path, parent: &Path, progress: &Progress) -> io::Result<()> {
    let part = parent.join(PART);
    let _ = fs::remove_dir_all(&part);
    let (files, bytes) = measure(from)?;
    progress.total.store(bytes, Ordering::Relaxed);
    copy_tree(from, &part, progress)?;
    // Everything there, the same size, before anything is deleted.
    if measure(&part)? != (files, bytes) {
        let _ = fs::remove_dir_all(&part);
        return Err(io::Error::other("the copy came out different, so nothing was moved"));
    }
    fs::rename(&part, to)?;
    // Copied: the old files go (a file still open is left behind).
    let _ = fs::remove_dir_all(from);
    Ok(())
}

/// The number of files in `dir` and their bytes.
fn measure(dir: &Path) -> io::Result<(u64, u64)> {
    let mut n = (0, 0);
    for e in fs::read_dir(dir)? {
        let e = e?;
        let t = e.file_type()?;
        if t.is_dir() {
            let (f, b) = measure(&e.path())?;
            n = (n.0 + f, n.1 + b);
        } else if t.is_file() {
            n = (n.0 + 1, n.1 + e.metadata()?.len());
        }
    }
    Ok(n)
}

fn copy_tree(from: &Path, to: &Path, progress: &Progress) -> io::Result<()> {
    fs::create_dir_all(to)?;
    for e in fs::read_dir(from)? {
        let e = e?;
        let t = e.file_type()?;
        let dest = to.join(e.file_name());
        if t.is_dir() {
            copy_tree(&e.path(), &dest, progress)?;
        } else if t.is_file() {
            let n = fs::copy(e.path(), &dest)?;
            progress.done.fetch_add(n, Ordering::Relaxed);
        }
    }
    Ok(())
}

/// Points the folders the settings files at the top of `dir` name inside
/// `old` (the game copied there, the Free Pack...) at `new` instead.
fn fix_paths(dir: &Path, old: &Path, new: &Path) {
    let Ok(entries) = fs::read_dir(dir) else { return };
    let pairs = [
        (old.display().to_string(), new.display().to_string()),
        // As JSON writes a Windows path.
        (old.display().to_string().replace('\\', "\\\\"), new.display().to_string().replace('\\', "\\\\")),
    ];
    for e in entries.flatten() {
        let p = e.path();
        let text_file = p.extension().and_then(|x| x.to_str()).is_some_and(|x| matches!(x, "ini" | "txt" | "json"));
        if !text_file || !p.is_file() {
            continue;
        }
        let Ok(text) = fs::read_to_string(&p) else { continue };
        let mut fixed = text.clone();
        for (o, n) in &pairs {
            fixed = replace_path(&fixed, o, n);
        }
        if fixed != text {
            let _ = fs::write(&p, fixed);
        }
    }
}

/// `text` with the folder `old` (whole, or the start of a longer path)
/// changed to `new`.
fn replace_path(text: &str, old: &str, new: &str) -> String {
    if old.is_empty() {
        return text.into();
    }
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(at) = rest.find(old) {
        let after = &rest[at + old.len()..];
        let whole = after.chars().next().is_none_or(|c| matches!(c, '/' | '\\' | '\r' | '\n' | '"' | '\''));
        out.push_str(&rest[..at]);
        out.push_str(if whole { new } else { old });
        rest = after;
    }
    out.push_str(rest);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scratch(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("mm2-place-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn finds_the_folder_beside_the_game() {
        let root = scratch("find");
        let (install, system) = (root.join("Games/OpenMCM2"), root.join("Roaming/MM2"));
        fs::create_dir_all(&install).unwrap();
        // A new player: beside the game, if it can be written to.
        assert_eq!(find_in(Some(&install), &system, |_| true), install.join(DATA_FOLDER));
        assert_eq!(find_in(Some(&install), &system, |_| false), system);
        assert_eq!(find_in(None, &system, |_| true), system);
        // Saves not yet moved stay found where they are.
        fs::create_dir_all(&system).unwrap();
        fs::write(system.join("launcher.ini"), "version=8\n").unwrap();
        assert_eq!(find_in(Some(&install), &system, |_| true), system);
        assert_eq!(pending_in(&install, &system, |_| true), Some((system.clone(), install.join(DATA_FOLDER))));
        assert_eq!(pending_in(&install, &system, |_| false), None);
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn moves_saves_and_leaves_a_note() {
        let root = scratch("move");
        let (install, system) = (root.join("D/Games/openmcm2-v0.9.17"), root.join("C/Roaming/MM2"));
        fs::create_dir_all(&install).unwrap();
        fs::create_dir_all(system.join("GAME/TRACKS")).unwrap();
        fs::write(system.join("GAME/TRACKS/A.TRK"), vec![7u8; 5000]).unwrap();
        let ini = format!("game={0}/GAME\nfreepack={0}/FreePack\nhires={0}-other/x\n", system.display());
        fs::write(system.join("launcher.ini"), ini).unwrap();
        let to = install.join(DATA_FOLDER);

        let p = Progress::default();
        let (from, dest) = pending_in(&install, &system, |_| true).unwrap();
        assert!(move_dir(&from, &dest, false, &p).unwrap());
        assert_eq!(fs::read(to.join("GAME/TRACKS/A.TRK")).unwrap().len(), 5000);
        let ini = fs::read_to_string(to.join("launcher.ini")).unwrap();
        assert!(ini.contains(&format!("game={}/GAME", to.display())), "{ini}");
        assert!(ini.contains(&format!("freepack={}/FreePack", to.display())));
        // Another folder that only starts the same is left alone.
        assert!(ini.contains(&format!("hires={}-other/x", system.display())));
        // The note: found from anywhere, and nothing left to move.
        assert!(!has_saves(&system));
        assert_eq!(moved_to(&system), Some(to.clone()));
        assert_eq!(pending_in(&install, &system, |_| true), None);
        assert_eq!(find_in(Some(&install), &system, |_| true), to);
        // A copy of the game unpacked somewhere new finds the saves too.
        let fresh = root.join("D/Games/openmcm2-v0.9.18");
        fs::create_dir_all(&fresh).unwrap();
        assert_eq!(find_in(Some(&fresh), &system, |_| true), to);
        assert_eq!(pending_in(&fresh, &system, |_| true), None);
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn copies_when_it_cant_rename() {
        let root = scratch("copy");
        let (from, to) = (root.join("a/MM2"), root.join("b/OpenMCM2-data"));
        fs::create_dir_all(from.join("Record")).unwrap();
        fs::write(from.join("Record/Replay1.vcr"), vec![1u8; 1234]).unwrap();
        fs::write(from.join("settings.ini"), "x=1\r\n").unwrap();
        fs::create_dir_all(root.join("b")).unwrap();
        let p = Progress::default();
        copy_move(&from, &to, &root.join("b"), &p).unwrap();
        assert_eq!(p.done.load(Ordering::Relaxed), 1234 + 5);
        assert_eq!(p.total.load(Ordering::Relaxed), 1234 + 5);
        assert_eq!(fs::read(to.join("Record/Replay1.vcr")).unwrap().len(), 1234);
        assert!(!from.exists() && !root.join("b").join(PART).exists());
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn finds_installs_as_releases_lay_them_out() {
        let root = scratch("install");
        let mac = root.join("Applications/OpenMCM2.app/Contents/MacOS");
        fs::create_dir_all(&mac).unwrap();
        assert_eq!(install_of(&mac.join("mm2-launcher")), Some(root.join("Applications")));
        let folder = root.join("openmcm2-v1");
        fs::create_dir_all(&folder).unwrap();
        let exe = |n: &str| folder.join(format!("{n}{}", std::env::consts::EXE_SUFFIX));
        assert_eq!(install_of(&exe("mm2-tools")), None);
        fs::write(exe("mm2-viewer"), b"").unwrap();
        assert_eq!(install_of(&exe("mm2-launcher")), Some(folder.clone()));
        // As it's found from a real, canonical path: never with \\?\.
        fs::write(exe("mm2-launcher"), b"").unwrap();
        let real = plain(exe("mm2-launcher").canonicalize().unwrap());
        let dir = install_of(&real).unwrap();
        assert!(!dir.to_string_lossy().starts_with(r"\\?\"), "{}", dir.display());
        assert!(dir.join(DATA_FOLDER).join("Trailer/shots.txt").parent().is_some());
        fs::create_dir_all(dir.join(DATA_FOLDER).join("Trailer")).unwrap();
        fs::write(dir.join(DATA_FOLDER).join("Trailer/shots.txt"), "x").unwrap();
        assert_eq!(plain(PathBuf::from(r"\\?\D:\Games")), PathBuf::from(r"D:\Games"));
        assert_eq!(plain(PathBuf::from(r"\\?\UNC\nas\games")), PathBuf::from(r"\\?\UNC\nas\games"));
        let _ = fs::remove_dir_all(&root);
    }
}
