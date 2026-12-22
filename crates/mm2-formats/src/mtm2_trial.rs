//! Monster Truck Madness 2's trial version, which Microsoft gave away in
//! 1998 (`MtM2trial.EXE`, zipped as `MtM2trial.zip` by the Internet
//! Archive): one installer with a Microsoft cabinet inside, holding the
//! game's archives. Its trucks archive, `TRUCK2X.POD` (four trucks with
//! their tyres and art), and its sounds and cockpit archives are all the
//! monster trucks extra reads.
//!
//! Nothing of the trial is shipped with the port: the launcher and the
//! browser page fetch it from [`URL`] when the player asks, and check it
//! against [`SIZE`] and [`SHA256`].

use crate::{Error, Result};
use std::io::{Cursor, Read};

/// Where the trial is kept: the Internet Archive's zip of the installer.
pub const URL: &str = "https://archive.org/download/MonsterTruckMadness2_1020/MtM2trial.zip";
/// The same file, with the headers a web page needs to read it.
pub const BROWSER_URL: &str = "https://cors.archive.org/cors/MonsterTruckMadness2_1020/MtM2trial.zip";
/// The zip's size in bytes.
pub const SIZE: u64 = 18_433_184;
/// Its SHA-256, in lower-case hex.
pub const SHA256: &str = "70416cde4e4285d91f440b2477c4351eee8f56175663e2c4b28be1dbbbb475a0";
/// The installer's name in the zip.
pub const INSTALLER: &str = "MtM2trial.EXE";
/// The archive kept: the trial's trucks.
pub const TRUCKS: &str = "TRUCK2X.POD";
/// The trial's sounds archive: the trucks' engines among them.
pub const SOUNDS: &str = "SOUNDX.POD";
/// The trial's cockpit archive: the trucks' view from the cab.
pub const COCKPIT: &str = "COCKPIT.POD";

/// Whether `bytes` look like the trial: the Internet Archive's zip, or
/// the installer. Cheap; [`unpack`] does the real check.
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
    const BAD: Error = Error::Corrupt("this zip isn't the Monster Truck Madness 2 trial (MtM2trial.EXE)");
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

/// The trial's trucks, sounds and cockpit archives ([`TRUCKS`],
/// [`SOUNDS`], [`COCKPIT`]), by those names, from the Internet Archive's
/// zip or the installer itself. The trucks must be there; the others are
/// kept when they are.
pub fn unpack(bytes: &[u8]) -> Result<Vec<(&'static str, Vec<u8>)>> {
    const NOT_TRIAL: Error = Error::Corrupt("this isn't the Monster Truck Madness 2 trial (MtM2trial.EXE)");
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
        let find = |want: &str| names.iter().find(|n| n.rsplit(['/', '\\']).next().is_some_and(|b| b.eq_ignore_ascii_case(want))).cloned();
        if find(TRUCKS).is_none() {
            continue;
        }
        let mut out = Vec::new();
        for want in [TRUCKS, SOUNDS, COCKPIT] {
            let Some(name) = find(want) else {
                continue;
            };
            let mut data = Vec::new();
            cabinet
                .read_file(&name)
                .and_then(|mut r| r.read_to_end(&mut data))
                .map_err(|_| Error::Corrupt("the trial's cabinet is damaged"))?;
            out.push((want, data));
        }
        return Ok(out);
    }
    Err(NOT_TRIAL)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn is_not_fooled() {
        assert!(!looks_like(b"MZ not a cabinet in sight"));
        assert!(unpack(b"MZ nothing").is_err());
        assert!(unpack(b"PK\x03\x04 broken").is_err());
    }

    /// With `MTM2_TRIAL` naming a copy of `MtM2trial.zip` (or the
    /// installer): its trucks archive, with the four trucks in it.
    #[test]
    fn unpacks_the_trucks() {
        let Some(path) = std::env::var_os("MTM2_TRIAL") else {
            return;
        };
        let bytes = std::fs::read(path).unwrap();
        assert!(looks_like(&bytes));
        let pods = unpack(&bytes).unwrap();
        assert_eq!(pods.iter().map(|p| p.0).collect::<Vec<_>>(), [TRUCKS, SOUNDS, COCKPIT]);
        let text = String::from_utf8_lossy(&pods[0].1);
        for t in ["EXECUTE.TRK", "FIRESTN.TRK", "SNAKEBIT.TRK", "STINGER.TRK"] {
            assert!(text.contains(t), "{t}");
        }
    }
}
