//! The computer riders the player lines up (the "Your own AI riders"
//! extra): each one's bike, outfit and plate number by the names the Bike
//! & Rider page lists, kept in `ai-riders.txt` beside the saves, one rider
//! a line, `bike|outfit|plate`. And their share code (`RIDE-...`), which
//! carries the line-up with the difficulty table, the riders on the gate
//! and Cleaner starts.

use crate::{code, sets, user_dir, Settings};
use std::path::PathBuf;

/// What an AI riders code is called.
pub const KIND: &str = "RIDE";

/// The most riders a line-up holds: everyone on the fullest gate but the
/// player.
pub const MOST: usize = crate::RIDERS_MOST as usize - 1;

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct AiRider {
    /// The bike as the Bike & Rider page names it ("Honda CR250", a Free
    /// Pack bike with its size, "OpenMX Ridgeback 250"); empty for the
    /// game's pick.
    pub bike: String,
    /// The outfit as the page names it; empty for the game's pick.
    pub outfit: String,
    /// The plate number, 0 for the game's.
    pub plate: u32,
}

pub fn path() -> PathBuf {
    user_dir().join("ai-riders.txt")
}

/// Text without the line's separators or line breaks.
fn clean(v: &str) -> String {
    v.chars().filter(|c| !matches!(c, '|' | '\n' | '\r')).collect::<String>().trim().chars().take(60).collect()
}

pub fn parse(text: &str) -> Vec<AiRider> {
    text.lines()
        .filter(|l| !l.trim().is_empty() && !l.starts_with('#'))
        .map(|l| {
            let mut p = l.split('|');
            AiRider {
                bike: clean(p.next().unwrap_or_default()),
                outfit: clean(p.next().unwrap_or_default()),
                plate: p.next().and_then(|n| n.trim().parse().ok()).unwrap_or(0).min(999),
            }
        })
        .take(MOST)
        .collect()
}

pub fn text(riders: &[AiRider]) -> String {
    riders.iter().take(MOST).map(|r| format!("{}|{}|{}\n", clean(&r.bike), clean(&r.outfit), r.plate.min(999))).collect()
}

pub fn load() -> Vec<AiRider> {
    std::fs::read_to_string(path()).map(|t| parse(&t)).unwrap_or_default()
}

pub fn save(riders: &[AiRider]) -> std::io::Result<()> {
    std::fs::create_dir_all(user_dir())?;
    std::fs::write(path(), text(riders))
}

/// The line-up, with `s`'s difficulty, riders on the gate and Cleaner
/// starts, as a code.
pub fn encode(s: &Settings, riders: &[AiRider]) -> String {
    let t = format!(
        "difficulty={}\nriders={}\nclean_starts={}\n{}",
        crate::difficulty_text(&s.difficulty),
        s.more.riders,
        u8::from(s.clean_starts),
        text(riders)
    );
    code::encode(KIND, &sets::pack(&t))
}

/// A code's line-up, put in `s` with its difficulty, riders on the gate
/// and Cleaner starts (and the extra turned on, if the code names any
/// riders); none if `text` isn't an AI riders code.
pub fn apply(s: &mut Settings, text: &str) -> Option<Vec<AiRider>> {
    let t = sets::unpack(&code::decode_kind(text, KIND)?)?;
    let mut lines = Vec::new();
    for l in t.lines() {
        match l.split_once('=') {
            Some(("difficulty", v)) => s.difficulty = crate::parse_difficulty(v).unwrap_or(crate::DIFFICULTY),
            Some(("riders", v)) => s.more.riders = v.trim().parse::<u32>().unwrap_or(0).min(crate::RIDERS_MOST),
            Some(("clean_starts", v)) => s.clean_starts = v.trim() == "1",
            _ => lines.push(l),
        }
    }
    let riders = parse(&lines.join("\n"));
    if !riders.is_empty() {
        s.more.own_ai_riders = true;
    }
    Some(riders)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_line_up_round_trips_through_its_file_and_code() {
        let riders = vec![
            AiRider { bike: "Honda CR250".into(), outfit: "Thor Red".into(), plate: 12 },
            AiRider { bike: "OpenMX Ridgeback 250".into(), outfit: String::new(), plate: 0 },
            AiRider { bike: "Bad|name\n".into(), outfit: "x".into(), plate: 5000 },
        ];
        let back = parse(&text(&riders));
        assert_eq!(back[..2], riders[..2]);
        assert_eq!((back[2].bike.as_str(), back[2].plate), ("Badname", 999));

        let mut mine = Settings { clean_starts: true, ..Default::default() };
        mine.difficulty[0] = [2, 4, 9];
        mine.more.riders = 8;
        let code = encode(&mine, &back);
        assert!(code.starts_with("RIDE-"));
        let mut friend = Settings::default();
        let got = apply(&mut friend, &code).unwrap();
        assert_eq!(got, back);
        assert!(friend.clean_starts && friend.more.own_ai_riders);
        assert_eq!((friend.difficulty[0], friend.more.riders), ([2, 4, 9], 8));
        assert!(apply(&mut friend, &crate::sets::encode(&mine)).is_none());
    }
}
