//! AI-sharpened paints (Enhanced): upscaled on the player's own computer
//! by Real-ESRGAN and kept at twice the size. Nothing of the games' is
//! shipped: the launcher fetches the upscaler and has this program make
//! each set once (`--ai-bikes-make`, `--ai-signs-make`), and only paints
//! that are new or changed are made again. There are two sets, each with
//! its own switch:
//!
//! - bikes and riders (`--ai-bikes DIR`): the paints from the player's own
//!   `RES/BIKE.RES` (their `BIKES` and `RIDERS` skins too) and the first
//!   game's. The number plates stay the game's (they are painted from its
//!   digits), and so do the Free Pack's bikes and riders, already sharp.
//! - trackside signs (`--ai-signs DIR`): the stadiums' walls with their
//!   sponsor boards (the `.TEX` sets) and the signs, banners, posters and
//!   logo hay bales in `RES/OBJECTS.RES`.

use crate::hires::{self, HiRes, Image};
use mm2_formats::trn::Texture;
use std::path::Path;
use std::sync::OnceLock;

/// One of the sets, each with its own switch and folder.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Set {
    Bikes,
    Signs,
}

impl Set {
    /// What it is, for the log.
    fn what(self) -> &'static str {
        match self {
            Set::Bikes => "bike and rider paints",
            Set::Signs => "trackside signs",
        }
    }

    /// The word of the `ai-<word> N/M` lines the launcher reads.
    pub fn word(self) -> &'static str {
        match self {
            Set::Bikes => "bikes",
            Set::Signs => "signs",
        }
    }

    fn pack(self) -> &'static OnceLock<HiRes> {
        static BIKES: OnceLock<HiRes> = OnceLock::new();
        static SIGNS: OnceLock<HiRes> = OnceLock::new();
        match self {
            Set::Bikes => &BIKES,
            Set::Signs => &SIGNS,
        }
    }

    /// Whether a texture from archive `archive` named `name` is one of
    /// this set's.
    fn has(self, archive: &str, name: &str) -> bool {
        match self {
            Set::Bikes => is_paint(archive, name),
            Set::Signs => is_sign(archive, name),
        }
    }
}

/// The upscaler's model, as named in its `models` folder.
pub const MODEL: &str = "realesrgan-x4plus";

/// The list of what was made, and from which paint.
const MADE: &str = "made.txt";

/// Uses the paints of `set` in `dir` for every track and menu from now on.
pub fn set(set: Set, dir: &Path) {
    match HiRes::open(dir) {
        Ok(pack) => {
            eprintln!(
                "{}: {} AI-sharpened {}",
                dir.display(),
                pack.len(),
                set.what()
            );
            let _ = set.pack().set(pack);
        }
        Err(e) => eprintln!(
            "{}: {e}; the {} stay as they are",
            dir.display(),
            set.what()
        ),
    }
}

/// Whether a texture from archive `archive` named `name` is one of the
/// bikes' and riders' paints: everything in `BIKE.RES` but the plates'
/// digits.
fn is_paint(archive: &str, name: &str) -> bool {
    archive.eq_ignore_ascii_case("BIKE.RES")
        && !name.to_ascii_lowercase().starts_with("bikenumbers")
}

/// Words in the names of `OBJECTS.RES`'s signs: road and shop signs, the
/// sponsors' banners and posters, the logo hay bales, the finish banner
/// and arch, the podium and the blimp.
const SIGN_WORDS: [&str; 7] = [
    "sign", "logo", "poster", "banner", "archmap", "podium", "blimp",
];

/// Whether a texture from archive `archive` named `name` is a trackside
/// sign: a stadium's walls (a `.TEX` set, with its sponsor boards) or one
/// of the signs in `OBJECTS.RES`.
fn is_sign(archive: &str, name: &str) -> bool {
    let archive = archive.to_ascii_lowercase();
    let name = name.to_ascii_lowercase();
    archive.ends_with(".tex")
        || archive == "objects.res" && SIGN_WORDS.iter().any(|w| name.contains(w))
}

/// The sharpened paint for texture `name` (key `key`) from `archive`, if
/// there is one.
pub fn image(archive: &str, name: &str, key: &str, tex: &Texture) -> Option<Image> {
    [Set::Bikes, Set::Signs]
        .into_iter()
        .filter(|s| s.has(archive, name))
        .find_map(|s| s.pack().get()?.image(key, tex))
}

/// The sharpened first-game paint `name` (`mm1_red_bike04`), as width,
/// height and RGBA in the paint's own row order.
pub fn mm1(name: &str) -> Option<(u32, u32, Vec<u8>)> {
    Set::Bikes.pack().get()?.raw(&mm1_key(name))
}

fn mm1_key(name: &str) -> String {
    let n = name.rsplit(['/', '\\']).next().unwrap_or(name);
    n.rsplit_once('.')
        .map_or(n, |(s, _)| s)
        .to_ascii_lowercase()
}

/// One paint to sharpen: its key, size and RGBA.
struct Source {
    key: String,
    width: u32,
    height: u32,
    rgba: Vec<u8>,
}

impl Source {
    /// A short fingerprint of the paint, to tell a changed one (a skin
    /// painted over) from the one made before (FNV-1a).
    fn stamp(&self) -> String {
        let mut h: u64 = 0xcbf2_9ce4_8422_2325;
        for b in self
            .width
            .to_le_bytes()
            .iter()
            .chain(&self.height.to_le_bytes())
            .chain(&self.rgba)
        {
            h ^= *b as u64;
            h = h.wrapping_mul(0x0100_0000_01b3);
        }
        format!("{h:016x}")
    }
}

/// The textures of archive `file` (called `archive`, as the game names
/// it) that are `set`'s, added to `out`.
fn archive_sources(set: Set, file: &Path, archive: &str, out: &mut Vec<Source>) {
    let bytes = match crate::read_archive(file) {
        Ok(b) => b,
        Err(e) => return eprintln!("{}: {e}", file.display()),
    };
    let Ok(ar) = mm2_formats::rs2::Archive::parse(&bytes) else {
        return;
    };
    for e in ar.entries() {
        let lower = e.name.to_ascii_lowercase();
        if !lower.ends_with(".tga") || !set.has(archive, &e.name) {
            continue;
        }
        let Ok(tex) = mm2_formats::texture::parse(ar.data(e)) else {
            continue;
        };
        // Too small to have anything to sharpen.
        if tex.size < 16 {
            continue;
        }
        let key = hires::model_key(archive, &e.name);
        if out.iter().any(|s: &Source| s.key == key) {
            continue;
        }
        let rgba = mm2_formats::hires::export_rgba(&tex);
        out.push(Source {
            key,
            width: tex.size,
            height: tex.size,
            rgba,
        });
    }
}

/// `set`'s paints in `game`: for the bikes, its `BIKE.RES` (with the
/// player's skins) and the first game's, when its files are there; for the
/// signs, its `OBJECTS.RES` and the stadiums' `.TEX` sets.
fn sources(set: Set, game: &Path) -> Vec<Source> {
    let mut out = Vec::new();
    let res = game.join("RES");
    match set {
        Set::Bikes => {
            archive_sources(set, &res.join("BIKE.RES"), "BIKE.RES", &mut out);
            let mm1 = crate::mm1_rides::bikes()
                .into_iter()
                .chain(crate::mm1_rides::outfits());
            for (_, paint) in mm1 {
                if let Some((width, height, rgba)) = crate::mm1_rides::paint(&paint) {
                    out.push(Source {
                        key: mm1_key(&paint),
                        width,
                        height,
                        rgba,
                    });
                }
            }
        }
        Set::Signs => {
            archive_sources(set, &res.join("OBJECTS.RES"), "OBJECTS.RES", &mut out);
            let mut sets: Vec<_> = std::fs::read_dir(&res)
                .into_iter()
                .flatten()
                .flatten()
                .map(|e| e.file_name().to_string_lossy().into_owned())
                .filter(|n| n.to_ascii_lowercase().ends_with(".tex"))
                .collect();
            sets.sort();
            for name in sets {
                archive_sources(set, &res.join(&name), &name.to_ascii_uppercase(), &mut out);
            }
        }
    }
    out
}

/// Makes `set`'s sharpened paints for `game` in `out` with the upscaler
/// `upscaler` and its `models` folder: only those not made yet, or whose
/// paint changed. Prints `ai-bikes N/M` (or `ai-signs`) lines as it goes,
/// for the launcher.
#[cfg(not(target_arch = "wasm32"))]
pub fn make(
    set: Set,
    game: &Path,
    upscaler: &Path,
    models: &Path,
    out: &Path,
) -> Result<(), String> {
    use std::collections::HashMap;
    use std::io::Write;
    fn io(p: &Path) -> impl Fn(std::io::Error) -> String + '_ {
        move |e| format!("{}: {e}", p.display())
    }
    std::fs::create_dir_all(out).map_err(io(out))?;
    let made_path = out.join(MADE);
    let mut made: HashMap<String, String> = std::fs::read_to_string(&made_path)
        .unwrap_or_default()
        .lines()
        .filter_map(|l| {
            l.split_once(' ')
                .map(|(k, v)| (k.to_string(), v.to_string()))
        })
        .collect();
    let all = sources(set, game);
    let todo: Vec<&Source> = all
        .iter()
        .filter(|s| {
            made.get(&s.key) != Some(&s.stamp()) || !out.join(format!("{}.png", s.key)).is_file()
        })
        .collect();
    let total = todo.len();
    println!("ai-{} 0/{total}", set.word());
    let _ = std::io::stdout().flush();
    if todo.is_empty() {
        return Ok(());
    }
    let work = out.join("work");
    let _ = std::fs::remove_dir_all(&work);
    let (inp, up) = (work.join("in"), work.join("up"));
    for d in [&inp, &up] {
        std::fs::create_dir_all(d).map_err(io(d))?;
    }
    for s in &todo {
        let p = inp.join(format!("{}.png", s.key));
        write_png(&p, s.width, s.height, &s.rgba).map_err(io(&p))?;
    }
    // The whole folder in one run, so the model loads once; how far it got
    // is how many pictures are in `up`.
    let log_path = work.join("upscaler.log");
    let log = std::fs::File::create(&log_path).map_err(io(&log_path))?;
    let mut cmd = std::process::Command::new(upscaler);
    cmd.arg("-i")
        .arg(&inp)
        .arg("-o")
        .arg(&up)
        .arg("-m")
        .arg(models);
    cmd.args(["-n", MODEL, "-s", "4", "-f", "png"]);
    cmd.stdout(log.try_clone().map_err(io(&log_path))?)
        .stderr(log);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x0800_0000);
    }
    let mut child = cmd
        .spawn()
        .map_err(|e| format!("couldn't start the upscaler ({}): {e}", upscaler.display()))?;
    // Each picture is kept as soon as it's whole, so a run stopped part
    // way (the launcher closed) carries on from there next time.
    let mut finished = vec![false; total];
    let mut done = 0;
    let mut keep = |finished: &mut [bool], done: &mut usize| -> Result<(), String> {
        let before = *done;
        for (i, s) in todo.iter().enumerate() {
            if finished[i] {
                continue;
            }
            // Not there yet, or still being written (it won't decode).
            let Ok(bytes) = std::fs::read(up.join(format!("{}.png", s.key))) else {
                continue;
            };
            let Ok((w, h, rgba)) = hires::decode_png(&bytes) else {
                continue;
            };
            finished[i] = true;
            if w != s.width * 4 || h != s.height * 4 {
                continue;
            }
            let (w, h, rgba) = halve(w, h, &rgba);
            let p = out.join(format!("{}.png", s.key));
            write_png(&p, w, h, &rgba).map_err(io(&p))?;
            made.insert(s.key.clone(), s.stamp());
            *done += 1;
        }
        if *done != before {
            let mut list: Vec<_> = made.iter().map(|(k, v)| format!("{k} {v}\n")).collect();
            list.sort();
            std::fs::write(&made_path, list.concat()).map_err(io(&made_path))?;
            println!("ai-{} {done}/{total}", set.word());
            let _ = std::io::stdout().flush();
        }
        Ok(())
    };
    let status = loop {
        if let Some(status) = child.try_wait().map_err(|e| e.to_string())? {
            break status;
        }
        keep(&mut finished, &mut done)?;
        std::thread::sleep(std::time::Duration::from_millis(500));
    };
    keep(&mut finished, &mut done)?;
    if done < total {
        let said = std::fs::read_to_string(&log_path).unwrap_or_default();
        let gpu = said.contains("invalid gpu")
            || said.contains("vkCreateInstance")
            || said.contains("vkEnumerate");
        return Err(if gpu {
            "this needs a graphics card with Vulkan, and none was found".into()
        } else {
            let last: Vec<&str> = said
                .lines()
                .rev()
                .filter(|l| !l.trim().is_empty() && !l.contains('%'))
                .take(3)
                .collect();
            format!(
                "the upscaler stopped ({status}) after {done} of {total}: {}",
                last.join(" / ")
            )
        });
    }
    let _ = std::fs::remove_dir_all(&work);
    Ok(())
}

/// Halves an RGBA8 image (each side even), weighting colour by alpha so
/// clear pixels don't darken the edges.
fn halve(w: u32, h: u32, src: &[u8]) -> (u32, u32, Vec<u8>) {
    let (w2, h2) = ((w / 2) as usize, (h / 2) as usize);
    let mut out = Vec::with_capacity(w2 * h2 * 4);
    for y in 0..h2 {
        for x in 0..w2 {
            let mut sum = [0u32; 4];
            for (dx, dy) in [(0, 0), (1, 0), (0, 1), (1, 1)] {
                let i = ((y * 2 + dy) * w as usize + x * 2 + dx) * 4;
                let a = src[i + 3] as u32;
                for c in 0..3 {
                    sum[c] += src[i + c] as u32 * a;
                }
                sum[3] += a;
            }
            for c in &sum[..3] {
                out.push(c.checked_div(sum[3]).unwrap_or(0) as u8);
            }
            out.push((sum[3] / 4) as u8);
        }
    }
    (w2 as u32, h2 as u32, out)
}

#[cfg(not(target_arch = "wasm32"))]
fn write_png(path: &Path, w: u32, h: u32, rgba: &[u8]) -> std::io::Result<()> {
    let file = std::io::BufWriter::new(std::fs::File::create(path)?);
    let mut encoder = png::Encoder::new(file, w, h);
    encoder.set_color(png::ColorType::Rgba);
    encoder
        .write_header()
        .and_then(|mut w| w.write_image_data(rgba))
        .map_err(std::io::Error::other)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn signs_are_the_stadiums_and_signs() {
        assert!(is_sign("EURO.TEX", "texturePanel52.tga"));
        assert!(is_sign("OBJECTS.RES", "HayLogos01_08.tga"));
        assert!(is_sign("objects.res", "Sign_SpeedLmt_07.tga"));
        assert!(is_sign("OBJECTS.RES", "MtlArchMap_08.tga"));
        assert!(!is_sign("OBJECTS.RES", "Jeep_08.tga"));
        assert!(!is_sign("BIKE.RES", "HondaCR250_08.tga"));
        assert!(!is_sign("MODELS.RES", "Signs_08.tga"));
        assert!(!Set::Signs.has("BIKE.RES", "HondaCR250_08.tga"));
        assert!(Set::Bikes.has("BIKE.RES", "HondaCR250_08.tga"));
    }

    #[test]
    fn plates_and_other_archives_are_left_alone() {
        assert!(is_paint("BIKE.RES", "HondaCR250_08.tga"));
        assert!(is_paint("bike.res", "own-riders-red.tga"));
        assert!(!is_paint("BIKE.RES", "BikeNumbers128.tga"));
        assert!(!is_paint("MODELS.RES", "Tire01.tga"));
    }

    #[test]
    fn halves_by_alpha() {
        // Two clear pixels and two white ones: white, half clear.
        let src = [
            0, 0, 0, 0, 255, 255, 255, 255, 0, 0, 0, 0, 255, 255, 255, 255,
        ];
        assert_eq!(halve(2, 2, &src), (1, 1, vec![255, 255, 255, 127]));
    }

    #[test]
    fn first_game_keys() {
        assert_eq!(mm1_key("mm1_red_bike04"), "mm1_red_bike04");
        assert_eq!(mm1_key("x/MM1_Red_Bike04.tga"), "mm1_red_bike04");
    }

    #[test]
    fn stamps_tell_changes() {
        let a = Source {
            key: "a".into(),
            width: 1,
            height: 1,
            rgba: vec![1, 2, 3, 4],
        };
        let b = Source {
            key: "a".into(),
            width: 1,
            height: 1,
            rgba: vec![1, 2, 3, 5],
        };
        assert_ne!(a.stamp(), b.stamp());
        assert_eq!(a.stamp(), a.stamp());
    }
}
