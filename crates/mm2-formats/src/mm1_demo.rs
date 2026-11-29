//! The first Motocross Madness's demo, the trial version Microsoft gave
//! away in 1998 (`msmcm.exe`, zipped as `MotocrossMadnessDemo.zip` by the
//! Internet Archive). Like the second game's demo (`demo`), it is one
//! installer with a Microsoft cabinet inside: the game, two tracks (the
//! National `NATION16` and the Stunt Quarry `QUARRY01`), the bike and
//! rider in all four colour sets, and the player's engine sounds.
//!
//! [`unpack`] turns the zip (or the installer itself) into a first-game
//! folder that the MM1 tracks and bikes extra reads (`mm1`, `mm1_bike`),
//! names in upper case like the CD's. Nothing of the demo is shipped with
//! the port: the launcher and the browser page fetch it from [`URL`] when
//! the player asks, and check it against [`SIZE`] and [`SHA256`].

use crate::{Error, Result};
use std::io::{Cursor, Read};

/// Where the demo is kept: the Internet Archive's zip of the installer.
pub const URL: &str = "https://archive.org/download/MotocrossMadnessDemo/MotocrossMadnessDemo.zip";
/// The same file, with the headers a web page needs to read it.
pub const BROWSER_URL: &str = "https://cors.archive.org/cors/MotocrossMadnessDemo/MotocrossMadnessDemo.zip";
/// The zip's size in bytes.
pub const SIZE: u64 = 19_711_156;
/// Its SHA-256, in lower-case hex.
pub const SHA256: &str = "57489edca8a2e25c96fd64056950b7e531d39bc9719747379550f2876d309756";
/// The installer in it (`msmcm.exe`): its size, so a copy the player has
/// is taken too.
pub const INSTALLER_SIZE: u64 = 19_928_112;
/// The installer's name in the zip.
pub const INSTALLER: &str = "msmcm.exe";

/// The file an unpacked demo folder has, which says it is the demo.
pub const MARKER: &str = "DEMO.TXT";

const MARKER_TEXT: &str = "The Motocross Madness (1998) trial version, unpacked by OpenMCM2 from msmcm.exe.\r\n\
Its tracks, bike, riders and sounds are Microsoft's.\r\n";

/// The parts of the cabinet the extra reads: the tracks, the bike and
/// rider, their motions, the gate models and the sounds. The rest (the
/// installer, the game's program and menus, help, drivers) stays out.
fn wanted(path: &str) -> bool {
    const DIRS: [&str; 4] = ["AUDIO/", "GEOMETRY/", "SBIKE/", "TERAFORM/"];
    DIRS.iter().any(|d| path.starts_with(d))
}

/// Whether `bytes` look like the demo: the Internet Archive's zip, or
/// the installer (a Windows program with a cabinet inside). Cheap;
/// [`unpack`] does the real check.
pub fn looks_like(bytes: &[u8]) -> bool {
    bytes.starts_with(b"PK\x03\x04") || (bytes.starts_with(b"MZ") && cabinets(bytes).next().is_some())
}

/// Where cabinets may start in `bytes`: each `MSCF` whose header's size
/// fits in what follows.
fn cabinets(bytes: &[u8]) -> impl Iterator<Item = &[u8]> {
    (0..bytes.len().saturating_sub(36)).filter_map(move |i| {
        if &bytes[i..i + 4] != b"MSCF" || bytes[i + 4..i + 8] != [0; 4] {
            return None;
        }
        let size = u32::from_le_bytes(bytes[i + 8..i + 12].try_into().unwrap()) as usize;
        (size >= 36 && i + size <= bytes.len()).then(|| &bytes[i..i + size])
    })
}

/// The installer out of the Internet Archive's zip: its one file,
/// stored or deflated.
fn installer_from_zip(zip: &[u8]) -> Result<Vec<u8>> {
    const BAD: Error = Error::Corrupt("this zip isn't the Motocross Madness demo (msmcm.exe)");
    let u16_at = |i: usize| zip.get(i..i + 2).map(|b| u16::from_le_bytes([b[0], b[1]]) as usize);
    let u32_at = |i: usize| zip.get(i..i + 4).map(|b| u32::from_le_bytes(b.try_into().unwrap()) as usize);
    let mut at = 0;
    while zip.get(at..at + 4) == Some(b"PK\x03\x04") {
        let (Some(flags), Some(method), Some(packed), Some(size), Some(name_len), Some(extra)) =
            (u16_at(at + 6), u16_at(at + 8), u32_at(at + 18), u32_at(at + 22), u16_at(at + 26), u16_at(at + 28))
        else {
            return Err(BAD);
        };
        let name = zip.get(at + 30..at + 30 + name_len).ok_or(BAD)?;
        let start = at + 30 + name_len + extra;
        // Sizes after the data (flag 8) aren't in the archive's zip.
        if flags & 8 != 0 {
            return Err(BAD);
        }
        let data = zip.get(start..start + packed).ok_or(BAD)?;
        let file = String::from_utf8_lossy(name);
        if file.rsplit(['/', '\\']).next().is_some_and(|n| n.eq_ignore_ascii_case(INSTALLER)) {
            let out = match method {
                0 => data.to_vec(),
                8 => {
                    let mut out = Vec::with_capacity(size);
                    flate2::read::DeflateDecoder::new(data).read_to_end(&mut out).map_err(|_| BAD)?;
                    out
                }
                _ => return Err(BAD),
            };
            return if out.len() == size { Ok(out) } else { Err(BAD) };
        }
        at = start + packed;
    }
    Err(BAD)
}

/// The first-game folder in the demo, from the Internet Archive's zip or
/// the installer `msmcm.exe` itself: each file's path (upper case, `/`
/// between folders) and bytes, [`MARKER`] among them. `progress` hears
/// how many of the cabinet's files are done, out of how many.
pub fn unpack(bytes: &[u8], mut progress: impl FnMut(usize, usize)) -> Result<Vec<(String, Vec<u8>)>> {
    const NOT_DEMO: Error = Error::Corrupt("this isn't the Motocross Madness demo (msmcm.exe)");
    let unzipped;
    let exe = if bytes.starts_with(b"PK\x03\x04") {
        unzipped = installer_from_zip(bytes)?;
        &unzipped[..]
    } else {
        bytes
    };
    for cab in cabinets(exe) {
        let Ok(mut cabinet) = cab::Cabinet::new(Cursor::new(cab)) else {
            continue;
        };
        let names: Vec<String> = cabinet
            .folder_entries()
            .flat_map(|f| f.file_entries().map(|e| e.name().to_string()).collect::<Vec<_>>())
            .collect();
        let has = |want: &str| names.iter().any(|n| n.replace('\\', "/").eq_ignore_ascii_case(want));
        if !has("SBIKE/BIKE.SLT") || !has("MCM.EXE") {
            continue;
        }
        let mut out = Vec::new();
        for (i, name) in names.iter().enumerate() {
            progress(i, names.len());
            let path = name.replace('\\', "/").to_ascii_uppercase();
            if !wanted(&path) {
                continue;
            }
            let mut data = Vec::new();
            cabinet
                .read_file(name)
                .and_then(|mut r| r.read_to_end(&mut data))
                .map_err(|_| Error::Corrupt("the demo's cabinet is damaged"))?;
            out.push((path, data));
        }
        progress(names.len(), names.len());
        out.push((MARKER.to_string(), MARKER_TEXT.as_bytes().to_vec()));
        return Ok(out);
    }
    Err(NOT_DEMO)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keeps_only_what_the_extra_reads() {
        assert!(wanted("SBIKE/BIKE.SLT"));
        assert!(wanted("TERAFORM/NATIONAL/NATION16.TRN"));
        assert!(wanted("AUDIO/BIKE.WAV"));
        assert!(!wanted("MCM.EXE"));
        assert!(!wanted("SETUP.EXE"));
        assert!(!wanted("UI/MAIN.DAT"));
        assert!(!wanted("HELP/HELP.HTM"));
    }

    #[test]
    fn is_not_fooled() {
        assert!(!looks_like(b"MZ not a cabinet in sight"));
        assert!(unpack(b"MZ nothing", |_, _| {}).is_err());
        assert!(unpack(b"PK\x03\x04 broken", |_, _| {}).is_err());
    }

    /// With `MM1_DEMO` naming a copy of `MotocrossMadnessDemo.zip` (or
    /// `msmcm.exe`): both tracks, the bike, the riders and the sounds.
    #[test]
    fn unpacks_the_demo() {
        let Some(path) = std::env::var_os("MM1_DEMO") else {
            return;
        };
        let bytes = std::fs::read(path).unwrap();
        assert!(looks_like(&bytes));
        let files = unpack(&bytes, |_, _| {}).unwrap();
        let has = |p: &str| files.iter().any(|(n, _)| n == p);
        assert!(has("TERAFORM/NATIONAL/NATION16.SCN") && has("TERAFORM/QUARRIES/QUARRY01.TRN"));
        assert!(has("SBIKE/BIKE.SLT") && has("SBIKE/RIDER.SLT") && has("SBIKE/REDBKRID.TEX"));
        assert!(has("AUDIO/BIKE.WAV") && has(MARKER));
        assert!(!has("MCM.EXE") && !files.iter().any(|(n, _)| n.starts_with("SETUP")));
        // All of it reads as the full game's does: its terrains are
        // version 3, laid out as the full game's version 2.
        let file = |p: &str| &files.iter().find(|(n, _)| n == p).unwrap().1[..];
        for trn in ["TERAFORM/NATIONAL/NATION16.TRN", "TERAFORM/QUARRIES/QUARRY01.TRN"] {
            assert!(crate::mm1::is_trn(file(trn)));
            crate::mm1::parse_trn(file(trn)).unwrap();
        }
        crate::mm1::parse_course(file("TERAFORM/NATIONAL/NATION16.DAT")).unwrap();
        crate::mm1_bike::parse_model(file("SBIKE/BIKE.SLT"), &crate::mm1_bike::BIKE_FRAMES).unwrap();
        crate::mm1_bike::parse_model(file("SBIKE/RIDER.SLT"), &crate::mm1_bike::RIDER_FRAMES).unwrap();
        for (c, _) in crate::mm1_bike::COLOURS {
            let up = c.to_ascii_uppercase();
            let paints = crate::mm1_bike::paints(file(&format!("SBIKE/{up}BKRID.TEX")), file(&format!("SBIKE/{up}BKRID.CMP"))).unwrap();
            assert_eq!(paints.len(), 6, "{c}: three liveries and three outfits");
        }
        crate::wav::decode(file("AUDIO/BIKE.WAV")).unwrap();
        // With `MM1_NATION16` naming the full game's nation16.trn: the
        // trial's ground is the same, once unscrambled.
        if let Some(full) = std::env::var_os("MM1_NATION16") {
            let full = crate::mm1::parse_trn(&std::fs::read(full).unwrap()).unwrap();
            let trial = crate::mm1::parse_trn(file("TERAFORM/NATIONAL/NATION16.TRN")).unwrap();
            assert_eq!((full.size, full.heights.len()), (trial.size, trial.heights.len()));
            let worst = full.heights.iter().zip(&trial.heights).map(|(a, b)| (a - b).abs()).fold(0.0f32, f32::max);
            assert!(worst < 1e-3, "heights differ by up to {worst}");
            assert_eq!(full.normals, trial.normals);
        }
    }
}
