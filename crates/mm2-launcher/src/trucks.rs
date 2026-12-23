//! Monster trucks (an extra): where the game finds Monster Truck Madness 2
//! trucks, and getting some for a player who has none. Three downloads,
//! each from where its makers keep it, never from us: Microsoft's free 1998
//! trial (its four trucks, from the Internet Archive), and the eight free
//! trucks (Cale's HD trucks) and seven free tracks of the MTM2 remake's
//! standalone pack, from openmtm2.github.io. All go in [`dir`], which the game reads beside the
//! player's own MTM2 folder.

use crate::freepack::{self, Part, Progress};
use mm2_formats::mtm2_trial;
use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering;
use std::sync::Arc;

/// The folder beside the saves the downloads go in (the game's
/// `mtm_trucks::FOLDER`).
pub const DIR: &str = "MTM2TRUCKS";
/// The free trucks' archive and the list of the pack it is in, which
/// gives its size.
pub const FREE_LIST: &str = "https://openmtm2.github.io/freepack/pack.json";
pub const FREE_FILE: &str = "OTRUCKS2.POD";
/// The same pack's sounds (free recordings, CC0), for the trucks' engines
/// when the game's own aren't there.
pub const FREE_SOUNDS: &str = "OSOUND.POD";
/// The same pack's seven tracks, and the scenery they share (the game's
/// `mtm_tracks::FREE`).
pub const FREE_TRACKS: [&str; 8] =
    ["OSTARTUP.POD", "WNTCLIFS.POD", "GOLLYPOP.POD", "JDAKSJAU.POD", "LAJULIA.POD", "LAKEBEDE.POD", "WKWAKEUP.POD", "ZO0NETTE.POD"];
const FREE_BASE: &str = "https://openmtm2.github.io/freepack/";

pub fn dir() -> PathBuf {
    mm2_settings::user_dir().join(DIR)
}

/// The truck files (`TRUCK\*.TRK`) a POD archive lists, by its directory
/// alone; none for one that isn't a plain POD.
fn trucks_in(path: &Path) -> usize {
    use std::io::Read;
    let Ok(mut f) = std::fs::File::open(path) else { return 0 };
    let mut head = [0u8; 84];
    if f.read_exact(&mut head).is_err() {
        return 0;
    }
    let count = u32::from_le_bytes(head[..4].try_into().unwrap()) as usize;
    if count == 0 || count > 100_000 {
        return 0;
    }
    let mut dir = vec![0u8; count * 40];
    if f.read_exact(&mut dir).is_err() {
        return 0;
    }
    dir.chunks_exact(40)
        .filter(|e| {
            let name = String::from_utf8_lossy(e[..32].split(|&b| b == 0).next().unwrap_or(&[])).to_ascii_uppercase();
            name.starts_with("TRUCK\\") && name.ends_with(".TRK")
        })
        .count()
}

/// The trucks in the archives of `folder`.
pub fn count(folder: &Path) -> usize {
    std::fs::read_dir(folder)
        .map(|rd| {
            rd.filter_map(|e| e.ok().map(|e| e.path()))
                .filter(|p| p.extension().is_some_and(|e| e.eq_ignore_ascii_case("pod")))
                .map(|p| trucks_in(&p))
                .sum()
        })
        .unwrap_or(0)
}

/// What there is: the trial's trucks, the free trucks, and how many in
/// the player's own folder (if they picked one).
pub fn found(own: &str) -> (bool, bool, Option<usize>) {
    let d = dir();
    let own = (!own.is_empty()).then(|| count(Path::new(own)));
    (d.join(mtm2_trial::TRUCKS).is_file(), d.join(FREE_FILE).is_file(), own)
}

fn spawn(run: impl FnOnce(&Progress) -> Result<(), String> + Send + 'static) -> Arc<Progress> {
    let progress = Arc::new(Progress::default());
    let p = progress.clone();
    std::thread::spawn(move || {
        let r = run(&p);
        *p.result.lock().unwrap() = Some(r.map(|_| dir()));
    });
    progress
}

/// Downloads the MTM2 trial, checks it and keeps its trucks, sounds and
/// cockpit archives.
pub fn install_trial() -> Arc<Progress> {
    spawn(|p| {
        let d = dir();
        std::fs::create_dir_all(&d).map_err(|e| format!("{}: {e}", d.display()))?;
        let zip = d.join("MtM2trial.zip");
        let part = Part { name: "mtm2trial".into(), file: "MtM2trial.zip".into(), size: mtm2_trial::SIZE, sha256: mtm2_trial::SHA256.into() };
        p.total.store(mtm2_trial::SIZE, Ordering::Relaxed);
        let stage = "Downloading the Monster Truck Madness 2 trial from the Internet Archive";
        *p.stage.lock().unwrap() = format!("{stage}…");
        freepack::download(mtm2_trial::URL, &part, &zip, p, stage)?;
        *p.stage.lock().unwrap() = "Taking out its trucks…".into();
        let bytes = std::fs::read(&zip).map_err(|e| format!("{}: {e}", zip.display()))?;
        for (name, pod) in mtm2_trial::unpack(&bytes).map_err(|e| e.to_string())? {
            let out = d.join(name);
            std::fs::write(&out, pod).map_err(|e| format!("{}: {e}", out.display()))?;
        }
        let _ = std::fs::remove_file(&zip);
        *p.stage.lock().unwrap() = "The MTM2 trial's four trucks are ready.".into();
        Ok(())
    })
}

/// Downloads the free trucks and their sounds.
pub fn install_free() -> Arc<Progress> {
    spawn(|p| {
        fetch(p, "trucks", &[FREE_FILE], &[FREE_SOUNDS])?;
        *p.stage.lock().unwrap() = "The eight free trucks are ready.".into();
        Ok(())
    })
}

/// Downloads the free tracks and the scenery they share.
pub fn install_tracks() -> Arc<Progress> {
    spawn(|p| {
        fetch(p, "tracks", &FREE_TRACKS, &[])?;
        *p.stage.lock().unwrap() = "The seven free tracks are ready.".into();
        Ok(())
    })
}

/// Downloads `files` of the free pack (and `extras`, where it has them),
/// each checked against the size its list gives. Those here already are
/// left alone.
fn fetch(p: &Progress, what: &str, files: &[&str], extras: &[&str]) -> Result<(), String> {
    let d = dir();
    std::fs::create_dir_all(&d).map_err(|e| format!("{}: {e}", d.display()))?;
    *p.stage.lock().unwrap() = format!("Downloading the free {what}…");
    let list = freepack::agent()
        .get(FREE_LIST)
        .call()
        .and_then(|mut r| r.body_mut().read_to_string())
        .map_err(|e| format!("couldn't reach the free {what}' site: {e}"))?;
    let json: serde_json::Value = serde_json::from_str(&list).map_err(|e| format!("the free {what}' list didn't read: {e}"))?;
    let size_of = |name: &str| {
        json["files"].as_array().and_then(|files| files.iter().find(|f| f["name"].as_str() == Some(name))).and_then(|f| f["size"].as_u64())
    };
    let mut wanted: Vec<(&str, u64)> = Vec::new();
    for name in files {
        wanted.push((name, size_of(name).ok_or(format!("the free {what} aren't in their pack's list any more"))?));
    }
    wanted.extend(extras.iter().filter_map(|name| Some((*name, size_of(name)?))));
    if wanted.iter().any(|f| f.1 > 64 << 20) {
        return Err(format!("the free {what} are far bigger than they should be"));
    }
    wanted.retain(|(name, size)| std::fs::metadata(d.join(name)).map_or(true, |m| m.len() != *size));
    p.total.store(wanted.iter().map(|f| f.1).sum(), Ordering::Relaxed);
    let mut done = 0;
    for (name, size) in wanted {
        let mut response = freepack::agent().get(&format!("{FREE_BASE}{name}")).call().map_err(|e| format!("couldn't download the free {what}: {e}"))?;
        let mut body = response.body_mut().with_config().limit(size + 1).reader();
        let mut bytes = Vec::with_capacity(size as usize);
        let mut buf = vec![0u8; 1 << 16];
        loop {
            if p.cancel.load(Ordering::Relaxed) {
                return Err("download cancelled".into());
            }
            let n = std::io::Read::read(&mut body, &mut buf).map_err(|e| e.to_string())?;
            if n == 0 {
                break;
            }
            bytes.extend_from_slice(&buf[..n]);
            p.done.store(done + bytes.len() as u64, Ordering::Relaxed);
        }
        if bytes.len() as u64 != size {
            return Err(format!("the free {what} came down cut short; try again"));
        }
        done += size;
        let tmp = d.join(format!("{name}.part"));
        std::fs::write(&tmp, &bytes).map_err(|e| format!("{}: {e}", tmp.display()))?;
        if name == FREE_FILE && trucks_in(&tmp) == 0 {
            let _ = std::fs::remove_file(&tmp);
            return Err("the free trucks' file isn't a truck archive".into());
        }
        let out = d.join(name);
        std::fs::rename(&tmp, &out).map_err(|e| format!("{}: {e}", out.display()))?;
    }
    Ok(())
}

/// Whether the free tracks are all here, and whether any of them is.
pub fn tracks_found() -> (bool, bool) {
    let here = |f: &&str| dir().join(f).is_file();
    (FREE_TRACKS.iter().all(|f| here(&f)), FREE_TRACKS.iter().any(|f| here(&f)))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// With `MTM2_DOWNLOAD` set (and `MM2_USER_DIR` a scratch folder): both
    /// real downloads, as the card's buttons run them.
    #[test]
    fn downloads_the_trucks() {
        if std::env::var_os("MTM2_DOWNLOAD").is_none() {
            return;
        }
        for (install, trucks) in [(install_trial as fn() -> Arc<Progress>, 4), (install_free, 12)] {
            let p = install();
            while p.result.lock().unwrap().is_none() {
                std::thread::sleep(std::time::Duration::from_millis(100));
            }
            p.result.lock().unwrap().clone().unwrap().unwrap();
            assert_eq!(count(&dir()), trucks);
        }
        assert_eq!(found(""), (true, true, None));
        for f in [mtm2_trial::SOUNDS, mtm2_trial::COCKPIT, FREE_SOUNDS] {
            assert!(dir().join(f).is_file(), "{f}");
        }
        assert!(!dir().join("MtM2trial.zip").exists());
        let p = install_tracks();
        while p.result.lock().unwrap().is_none() {
            std::thread::sleep(std::time::Duration::from_millis(100));
        }
        p.result.lock().unwrap().clone().unwrap().unwrap();
        assert_eq!(tracks_found(), (true, true));
        assert_eq!(count(&dir()), 12);
    }

    #[test]
    fn counts_trucks_in_a_pod() {
        let dir = std::env::temp_dir().join("openmcm2-trucks-count");
        let _ = std::fs::create_dir_all(&dir);
        let mut pod = vec![0u8; 84];
        pod[..4].copy_from_slice(&2u32.to_le_bytes());
        for name in ["TRUCK\\A.TRK", "MODELS\\A.BIN"] {
            let mut e = [0u8; 40];
            e[..name.len()].copy_from_slice(name.as_bytes());
            pod.extend_from_slice(&e);
        }
        std::fs::write(dir.join("T.POD"), &pod).unwrap();
        assert_eq!(count(&dir), 1);
        std::fs::write(dir.join("T.POD"), b"nonsense").unwrap();
        assert_eq!(count(&dir), 0);
    }
}
