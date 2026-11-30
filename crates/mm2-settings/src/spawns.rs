//! Practice spawn markers (the extra): places on a track the player
//! marked to start from again, kept for each track in `Spawns/<TRACK>.txt`
//! beside the saves, one a line, `x,z,heading` (game feet, the heading in
//! radians from +z towards +x). And their share code (`SPOT-...`), which
//! carries the track's name with them.

use crate::{code, sets, user_dir};
use std::path::{Path, PathBuf};

/// What a spawn markers code is called.
pub const KIND: &str = "SPOT";

/// The most markers a track keeps (keys 1 to 9).
pub const MOST: usize = 9;

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Spawn {
    pub x: f32,
    pub z: f32,
    pub heading: f32,
}

/// The name a track's markers go under: its file's name without the
/// extension, in capitals ("NAT05"), letters, digits, - and _ only.
pub fn track_key(track: &Path) -> String {
    track
        .file_stem()
        .map(|s| s.to_string_lossy().to_ascii_uppercase())
        .unwrap_or_default()
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_'))
        .take(40)
        .collect()
}

pub fn path(key: &str) -> PathBuf {
    user_dir().join("Spawns").join(format!("{key}.txt"))
}

pub fn parse(text: &str) -> Vec<Spawn> {
    text.lines()
        .filter_map(|l| {
            let n: Vec<f32> = l.split(',').map(|v| v.trim().parse().ok()).collect::<Option<_>>()?;
            match n[..] {
                [x, z, heading] if n.iter().all(|v| v.is_finite() && v.abs() < 1.0e6) => Some(Spawn { x, z, heading }),
                _ => None,
            }
        })
        .take(MOST)
        .collect()
}

pub fn text(spawns: &[Spawn]) -> String {
    spawns.iter().take(MOST).map(|s| format!("{:.1},{:.1},{:.3}\n", s.x, s.z, s.heading)).collect()
}

/// A track's markers (by [`track_key`]).
pub fn load(key: &str) -> Vec<Spawn> {
    std::fs::read_to_string(path(key)).map(|t| parse(&t)).unwrap_or_default()
}

/// Keeps a track's markers; none removes the file.
pub fn save(key: &str, spawns: &[Spawn]) -> std::io::Result<()> {
    if key.is_empty() {
        return Ok(());
    }
    let p = path(key);
    if spawns.is_empty() {
        return match std::fs::remove_file(&p) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e),
            _ => Ok(()),
        };
    }
    std::fs::create_dir_all(p.parent().unwrap())?;
    std::fs::write(p, text(spawns))
}

/// The tracks with markers kept, by key, sorted.
pub fn tracks() -> Vec<String> {
    let mut out: Vec<String> = std::fs::read_dir(user_dir().join("Spawns"))
        .map(|r| {
            r.flatten()
                .filter_map(|e| e.file_name().to_string_lossy().strip_suffix(".txt").map(String::from))
                .collect()
        })
        .unwrap_or_default();
    out.sort();
    out
}

/// A track's markers as a code.
pub fn encode(key: &str, spawns: &[Spawn]) -> String {
    code::encode(KIND, &sets::pack(&format!("{key}\n{}", text(spawns))))
}

/// A code's track and markers, if `text` is a spawn markers code.
pub fn decode(text: &str) -> Option<(String, Vec<Spawn>)> {
    let t = sets::unpack(&code::decode_kind(text, KIND)?)?;
    let (key, rest) = t.split_once('\n').unwrap_or((&t, ""));
    let key = track_key(Path::new(key.trim()));
    (!key.is_empty()).then(|| (key, parse(rest)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn markers_round_trip_through_a_code() {
        let spots = vec![Spawn { x: 120.5, z: -3400.0, heading: 1.571 }, Spawn { x: 0.0, z: 8.25, heading: -3.1 }];
        let key = track_key(Path::new("GAME/TERAFORM/NATIONAL/nat05.env"));
        assert_eq!(key, "NAT05");
        let code = encode(&key, &spots);
        assert!(code.starts_with("SPOT-"));
        let (k, got) = decode(&code).unwrap();
        assert_eq!(k, "NAT05");
        assert_eq!(got.len(), 2);
        assert!((got[1].z - 8.25).abs() < 0.06 && (got[0].heading - 1.571).abs() < 1e-3);
        assert!(decode("SPOT-0000").is_none());
        assert!(parse("1,2\nnan,1,1\n1,2,3").len() == 1);
    }
}
