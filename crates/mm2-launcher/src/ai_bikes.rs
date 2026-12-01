//! The "AI sharpen" switches (bikes and riders, trackside signs): fetches
//! the Real-ESRGAN upscaler (realesrgan-ncnn-vulkan, MIT, with the BSD-3
//! `realesrgan-x4plus` model) from its own release page, once, and has the
//! game sharpen the bikes' and riders' paints, or the stadium walls and
//! signs, from the player's own files with it (`mm2-viewer
//! --ai-bikes-make`, `--ai-signs-make`). Nothing of the game's leaves the
//! computer; the sharpened paints stay in [`settings::ai_bikes_dir`] and
//! [`settings::ai_signs_dir`].

use crate::freepack::{self, Part, Progress};
use crate::settings::{self, Settings};
use std::fs;
use std::io::{BufRead, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::Ordering;
use std::sync::Arc;

/// The upscaler's release for this system: its zip, size, SHA-256, the
/// program in it and anything it needs beside it.
struct Release {
    zip: &'static str,
    size: u64,
    sha256: &'static str,
    files: &'static [&'static str],
}

const BASE: &str = "https://github.com/xinntao/Real-ESRGAN/releases/download/v0.2.5.0";

const MODEL: [&str; 2] = [
    "models/realesrgan-x4plus.param",
    "models/realesrgan-x4plus.bin",
];

#[cfg(windows)]
const RELEASE: Option<Release> = Some(Release {
    zip: "realesrgan-ncnn-vulkan-20220424-windows.zip",
    size: 45_474_481,
    sha256: "abc02804e17982a3be33675e4d471e91ea374e65b70167abc09e31acb412802d",
    files: &["realesrgan-ncnn-vulkan.exe", "vcomp140.dll"],
});
#[cfg(target_os = "macos")]
const RELEASE: Option<Release> = Some(Release {
    zip: "realesrgan-ncnn-vulkan-20220424-macos.zip",
    size: 51_817_124,
    sha256: "e0ad05580abfeb25f8d8fb55aaf7bedf552c375b5b4d9bd3c8d59764d2cc333a",
    files: &["realesrgan-ncnn-vulkan"],
});
#[cfg(all(target_os = "linux", target_arch = "x86_64"))]
const RELEASE: Option<Release> = Some(Release {
    zip: "realesrgan-ncnn-vulkan-20220424-ubuntu.zip",
    size: 46_931_474,
    sha256: "e5aa6eb131234b87c0c51f82b89390f5e3e642b7b70f2b9bbe95b6a285a40c96",
    files: &["realesrgan-ncnn-vulkan"],
});
#[cfg(not(any(
    windows,
    target_os = "macos",
    all(target_os = "linux", target_arch = "x86_64")
)))]
const RELEASE: Option<Release> = None;

/// Whether this system has an upscaler to fetch.
pub fn available() -> bool {
    RELEASE.is_some()
}

/// Where the upscaler is kept.
fn tool_dir() -> PathBuf {
    settings::user_dir().join("ai-bikes").join("upscaler")
}

/// Whether the upscaler is already here (so starting needs no download).
pub fn fetched() -> bool {
    let Some(r) = RELEASE else { return false };
    let dir = tool_dir();
    r.files
        .iter()
        .chain(MODEL.iter())
        .all(|f| dir.join(f).is_file())
}

/// One of the switches' sets: its name for the `mm2-viewer` flag and
/// progress lines, what to call it while it runs, and its folder.
struct Job {
    word: &'static str,
    stage: &'static str,
    out: PathBuf,
}

/// The sets switched on in `s`, in the order they're made.
fn jobs(s: &Settings) -> Vec<Job> {
    let mut out = Vec::new();
    if s.ai_bikes {
        out.push(Job {
            word: "bikes",
            stage: "Sharpening bikes and riders…",
            out: settings::ai_bikes_dir(),
        });
    }
    if s.ai_signs {
        out.push(Job {
            word: "signs",
            stage: "Sharpening signs…",
            out: settings::ai_signs_dir(),
        });
    }
    out
}

/// Fetches the upscaler if it isn't here yet, then sharpens what isn't
/// sharpened yet of each set switched on, one after the other, on a
/// thread of its own.
pub fn start(s: &Settings) -> Arc<Progress> {
    let p = Arc::new(Progress::default());
    let q = p.clone();
    let game = s.game.clone();
    let more = s.more.args();
    let jobs = jobs(s);
    std::thread::spawn(move || {
        let r = match game {
            Some(g) => jobs
                .iter()
                .try_for_each(|j| run(&g, &more, j, &q))
                .map(|_| PathBuf::new()),
            None => Err("pick your MM2 files first".into()),
        };
        *q.result.lock().unwrap() = Some(r);
    });
    p
}

fn run(game: &Path, more: &[String], job: &Job, p: &Progress) -> Result<(), String> {
    let Some(r) = RELEASE else {
        return Err("not available on this system".into());
    };
    let dir = tool_dir();
    if !fetched() {
        fetch(BASE, &r, &dir, p)?;
    }
    let viewer = settings::viewer().ok_or("can't find mm2-viewer next to the launcher")?;
    *p.stage.lock().unwrap() = job.stage.into();
    p.done.store(0, Ordering::Relaxed);
    p.total.store(0, Ordering::Relaxed);
    let mut cmd = Command::new(viewer);
    cmd.arg(format!("--ai-{}-make", job.word))
        .arg(game)
        .arg(dir.join(r.files[0]))
        .arg(dir.join("models"))
        .arg(&job.out);
    cmd.args(more).stdout(Stdio::piped()).stderr(Stdio::piped());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x0800_0000);
    }
    let mut child = cmd
        .spawn()
        .map_err(|e| format!("couldn't start the game: {e}"))?;
    let mut err = String::new();
    let stderr = child.stderr.take();
    let reader = std::thread::spawn(move || {
        if let Some(mut e) = stderr {
            let _ = e.read_to_string(&mut err);
        }
        err
    });
    let prefix = format!("ai-{} ", job.word);
    if let Some(stdout) = child.stdout.take() {
        for line in std::io::BufReader::new(stdout)
            .lines()
            .map_while(Result::ok)
        {
            if let Some((n, m)) = line.strip_prefix(&prefix).and_then(|t| t.split_once('/')) {
                p.done
                    .store(n.trim().parse().unwrap_or(0), Ordering::Relaxed);
                p.total
                    .store(m.trim().parse().unwrap_or(0), Ordering::Relaxed);
            }
        }
    }
    let status = child.wait().map_err(|e| e.to_string())?;
    let err = reader.join().unwrap_or_default();
    if status.success() {
        Ok(())
    } else {
        // The game says why on its last line ("Error: …").
        let why = err
            .lines()
            .rev()
            .find(|l| !l.trim().is_empty())
            .unwrap_or("it stopped");
        Err(why
            .trim()
            .trim_start_matches("Error: ")
            .trim_matches('"')
            .to_string())
    }
}

/// Downloads the release's zip and takes the program and model out of it,
/// each checked to be what the zip, checked by its hash, holds.
fn fetch(base: &str, r: &Release, dir: &Path, p: &Progress) -> Result<(), String> {
    fs::create_dir_all(dir.join("models")).map_err(|e| format!("{}: {e}", dir.display()))?;
    let zip = dir.join(r.zip);
    let part = Part {
        name: "upscaler".into(),
        file: r.zip.into(),
        size: r.size,
        sha256: r.sha256.into(),
    };
    p.total.store(r.size, Ordering::Relaxed);
    p.done.store(0, Ordering::Relaxed);
    let stage = "Downloading the upscaler (45 MB)";
    *p.stage.lock().unwrap() = format!("{stage}…");
    freepack::download(&format!("{base}/{}", r.zip), &part, &zip, p, stage)?;
    let mut z = zip::ZipArchive::new(fs::File::open(&zip).map_err(|e| e.to_string())?)
        .map_err(|e| format!("couldn't open the upscaler's zip: {e}"))?;
    for i in 0..z.len() {
        let mut f = z.by_index(i).map_err(|e| e.to_string())?;
        let name = f.name().map(|n| n.to_string()).unwrap_or_default();
        // The zip has its files at the top or in one folder.
        let Some(want) = r
            .files
            .iter()
            .chain(MODEL.iter())
            .find(|w| name == **w || name.ends_with(&format!("/{w}")))
        else {
            continue;
        };
        let to = dir.join(want);
        let tmp = to.with_extension("part-new");
        let mut out = fs::File::create(&tmp).map_err(|e| format!("{}: {e}", tmp.display()))?;
        let mut buf = Vec::new();
        f.read_to_end(&mut buf).map_err(|e| e.to_string())?;
        out.write_all(&buf)
            .map_err(|e| format!("{}: {e}", tmp.display()))?;
        drop(out);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = fs::set_permissions(&tmp, fs::Permissions::from_mode(0o755));
        }
        fs::rename(&tmp, &to).map_err(|e| format!("{}: {e}", to.display()))?;
    }
    let _ = fs::remove_file(&zip);
    if !fetched() {
        return Err("the upscaler's zip didn't have what it should".into());
    }
    // A note of where it came from, beside it.
    let _ = fs::write(
        dir.join("SOURCE.txt"),
        format!("{base}/{}\nsha256 {}\n", r.zip, r.sha256),
    );
    Ok(())
}

/// A short line on where the job is, for under the switch.
pub fn status(p: &Progress) -> (String, bool) {
    if let Some(r) = p.result.lock().unwrap().as_ref() {
        return match r {
            Ok(_) => ("Ready. Used next time you play.".into(), false),
            Err(e) => (format!("Couldn't sharpen: {e}."), true),
        };
    }
    let stage = p.stage.lock().unwrap().clone();
    let (done, total) = (
        p.done.load(Ordering::Relaxed),
        p.total.load(Ordering::Relaxed),
    );
    if stage.starts_with("Downloading") && total > 0 {
        (
            format!("{} {}%", stage.trim_end_matches('…'), done * 100 / total),
            false,
        )
    } else if total > 0 {
        let what = stage
            .trim_start_matches("Sharpening ")
            .trim_end_matches('…');
        (format!("Sharpening {what}: {done} of {total}…"), false)
    } else {
        (
            if stage.is_empty() {
                "Starting…".into()
            } else {
                stage
            },
            false,
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Fetches the upscaler's real zip into a scratch folder, from
    /// `MM2_AI_BIKES_FROM` (a folder served over HTTP holding it) or its
    /// release page (`cargo test -p mm2-launcher -- --ignored
    /// fetches_the_upscaler`).
    #[test]
    #[ignore]
    fn fetches_the_upscaler() {
        let dir = std::env::temp_dir().join("openmcm2-ai-bikes-test");
        let _ = fs::remove_dir_all(&dir);
        std::env::set_var("MM2_USER_DIR", &dir);
        let p = Progress::default();
        let base = std::env::var("MM2_AI_BIKES_FROM").unwrap_or_else(|_| BASE.into());
        fetch(&base, &RELEASE.unwrap(), &tool_dir(), &p).unwrap();
        assert!(fetched());
        assert_eq!(p.done.load(Ordering::Relaxed), RELEASE.unwrap().size);
    }

    #[test]
    fn says_how_far_it_got() {
        let p = Progress::default();
        p.total.store(90, Ordering::Relaxed);
        p.done.store(12, Ordering::Relaxed);
        *p.stage.lock().unwrap() = "Sharpening signs…".into();
        assert_eq!(status(&p).0, "Sharpening signs: 12 of 90…");
        *p.result.lock().unwrap() = Some(Err(
            "this needs a graphics card with Vulkan, and none was found".into(),
        ));
        assert!(status(&p).1);
    }
}
