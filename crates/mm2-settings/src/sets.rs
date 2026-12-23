//! Settings share codes (`SETS-...`): the launcher's choices a player can
//! pass to a friend, the look, the effects and the extras, without what
//! belongs to their own computer (folders, window and screen, VSync and
//! frame cap, Ray tracing's GPU) or their own choices about the internet
//! (leaderboards, playtime, listing races).

use crate::{code, Settings};
use std::io::{Read, Write};

/// What a settings code is called.
pub const KIND: &str = "SETS";

/// The `launcher.ini` keys a code carries, by number: only ever add to
/// the end, so older codes keep reading. The rest (the game's folder,
/// window and screen, VSync, frame cap, OpenGL, updates, the internet
/// choices, the packs and intro video) stay the player's own.
const KEYS: [&str; 93] = [
    "enhanced", "auto_quality", "quality", "antialiasing", "resolution", "time", "weather", "detail",
    "centred_display", "show_fps", "difficulty", "vibration", "vibration_strength", "sharp_display",
    "air_steer", "air_brake", "quick_get_up", "lap_gap", "steady_camera", "fov", "clean_starts", "one_lap",
    "kmh", "mute_in_background", "screenshot_key", "forgiving_landings", "all_gear", "track_filter",
    "pad_dead_zone", "pad_sensitivity", "pad_smoothing", "pad_curve", "gyro_steer", "fxaa", "sharpen",
    "riders", "builder_menu", "freshen_sounds", "drive_vehicles", "online_ghosts", "whistle", "photo_mode",
    "big_head", "replay_editor", "cut_content", "demo_tracks", "free_tracks", "dakar", "own_ai_riders",
    "spawn_markers", "monster_trucks", "bike_rivals", "look", "upgrade.lighting", "upgrade.shadows", "upgrade.distance", "upgrade.bloom",
    "upgrade.ao", "upgrade.ground", "upgrade.grass", "upgrade.smooth", "upgrade.dust", "upgrade.mud",
    "upgrade.bikes", "upgrade.shafts", "upgrade.cinematic", "upgrade.ruts", "upgrade.scenery",
    "upgrade.grade", "upgrade.gtao", "upgrade.contact", "upgrade.ssr", "upgrade.skylight", "upgrade.pbr",
    "upgrade.filmic", "upgrade.air", "upgrade.nightlights", "upgrade.raytracing", "upgrade.supersample",
    "upgrade.far", "upgrade.roost", "upgrade.dynamic", "upgrade.bounce", "upgrade.fsr", "upgrade.closeup",
    "upgrade.wind", "upgrade.litair", "upgrade.grime", "upgrade.curves", "upgrade.cloudshade",
    "upgrade.reuse", "upgrade.deband", "upgrade.menus",
];

/// A byte with this bit is key `b & 0x7f`, a switch turned the other way
/// from its default; without it, the key's value follows, ended by a 0.
const FLIP: u8 = 0x80;

pub(crate) fn pack(text: &str) -> Vec<u8> {
    let mut z = flate2::write::DeflateEncoder::new(Vec::new(), flate2::Compression::best());
    let _ = z.write_all(text.as_bytes());
    z.finish().unwrap_or_default()
}

pub(crate) fn unpack(bytes: &[u8]) -> Option<String> {
    let mut text = String::new();
    // A few KB at most: anything bigger isn't one of ours.
    flate2::read::DeflateDecoder::new(bytes).take(64 * 1024).read_to_string(&mut text).ok()?;
    Some(text)
}

/// Each `key=value` of a settings text, by key.
fn values(text: &str) -> std::collections::HashMap<String, String> {
    text.lines()
        .filter_map(|l| l.split_once('='))
        .map(|(k, v)| (k.trim().to_string(), v.trim().to_string()))
        .collect()
}

fn switch(v: &str) -> bool {
    matches!(v, "0" | "1")
}

/// `s` as a settings code: the carried keys that differ from the
/// defaults.
pub fn encode(s: &Settings) -> String {
    let (d, mine) = (values(&Settings::default().text()), values(&s.text()));
    let mut bytes = Vec::new();
    for (i, k) in KEYS.iter().enumerate() {
        let (Some(v), Some(dv)) = (mine.get(*k), d.get(*k)) else { continue };
        if v == dv {
            continue;
        }
        if switch(v) && switch(dv) {
            bytes.push(i as u8 | FLIP);
        } else {
            bytes.push(i as u8);
            bytes.extend(v.bytes().filter(|&b| b != 0));
            bytes.push(0);
        }
    }
    code::encode(KIND, &bytes)
}

/// `s` with a settings code's choices, keeping its own computer's and
/// internet choices; none if `text` isn't a settings code.
pub fn apply(s: &Settings, text: &str) -> Option<Settings> {
    let bytes = code::decode_kind(text, KIND)?;
    let d = values(&Settings::default().text());
    let mut set: Vec<(String, String)> = KEYS.iter().filter_map(|k| Some((k.to_string(), d.get(*k)?.clone()))).collect();
    let mut at = 0;
    while at < bytes.len() {
        let b = bytes[at];
        at += 1;
        let key = KEYS.get((b & !FLIP) as usize)?;
        let value = if b & FLIP != 0 {
            if d.get(*key)? == "1" { "0".to_string() } else { "1".to_string() }
        } else {
            let end = bytes[at..].iter().position(|&c| c == 0)? + at;
            let v = String::from_utf8(bytes[at..end].to_vec()).ok()?;
            at = end + 1;
            v
        };
        if let Some(e) = set.iter_mut().find(|e| e.0 == *key) {
            e.1 = value;
        }
    }
    // The player's own lines, then everything the code carries (its own
    // or the default), which the reading takes over the earlier.
    let mut t = s.text();
    for (k, v) in set {
        t += &format!("{k}={v}\n");
    }
    Some(Settings::parse(&t))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Quality;

    #[test]
    fn a_code_carries_the_choices_but_not_the_computer() {
        let mut mine = Settings {
            enhanced: true,
            auto: false,
            quality: Quality::Ultra,
            air_steer: 50,
            fov: 95,
            look: "warm".into(),
            ..Default::default()
        };
        mine.more.big_head = true;
        mine.more.riders = 12;
        mine.upgrades[0] = !mine.upgrades[0];
        let code = encode(&mine);
        assert!(code.starts_with("SETS-"), "{code}");
        assert!(code.len() < 100, "{} long: {code}", code.len());

        let mut friend = Settings {
            game: Some("/friend/MM2".into()),
            window: (1920, 1080),
            fullscreen: true,
            kmh: true,
            ..Default::default()
        };
        friend.more.leaderboards = false;
        let got = apply(&friend, &code.to_lowercase()).unwrap();
        // The sharer's choices...
        assert!(got.enhanced && !got.auto && got.more.big_head);
        assert_eq!((got.quality, got.air_steer, got.fov, got.more.riders), (Quality::Ultra, 50, 95, 12));
        assert_eq!(got.look, "warm");
        assert_eq!(got.upgrades[0], mine.upgrades[0]);
        // ...back to the default where the sharer's is...
        assert!(!got.kmh);
        // ...and the friend's own computer and internet choices kept.
        assert_eq!(got.game, friend.game);
        assert_eq!((got.window, got.fullscreen, got.more.leaderboards), ((1920, 1080), true, false));
    }

    #[test]
    fn every_shared_key_is_one_settings_write() {
        let d = values(&Settings::default().text());
        assert!(KEYS.len() < FLIP as usize);
        for k in KEYS.iter() {
            assert!(d.contains_key(*k), "{k} isn't in launcher.ini any more");
        }
    }

    #[test]
    fn the_defaults_make_a_short_code_and_other_codes_dont_apply() {
        let code = encode(&Settings::default());
        assert!(code.len() < 20, "{code}");
        assert_eq!(apply(&Settings::default(), &code).unwrap(), Settings::default());
        assert!(apply(&Settings::default(), &code::encode("RIDE", b"x")).is_none());
    }
}
