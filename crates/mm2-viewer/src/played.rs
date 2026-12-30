//! The main menu's playtime line, and, once someone has ridden a good
//! while (two hours), one quiet note that a tip helps. Both read the playtime file
//! the clock keeps (see [`crate::playclock`]); nothing is sent anywhere.
//! The note shows only on the bare menu, never over the update note, and
//! once its × or the note itself is clicked it never shows again.

use std::sync::Mutex;
use web_time::Instant;

/// Where a click on the tip note goes (as the launcher's donate button).
pub const LINK: &str = "https://ko-fi.com/crspytopgn";

/// The file in the user folder that says the tip note was closed.
const CLOSED: &str = "tip-note.txt";

/// Time played (the game open, as the menu's line counts it) before the
/// tip note shows.
pub const AFTER: u64 = 2 * 3600;

/// How often the file is read again while the menu shows.
const READ_EVERY: f32 = 20.0;

/// The numbers the menu shows.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Played {
    /// Seconds with the game open.
    pub total: u64,
    /// Seconds in races.
    pub races: u64,
    /// Races started.
    pub count: u64,
}

struct Cache {
    read: Instant,
    played: Played,
    closed: bool,
}

static CACHE: Mutex<Option<Cache>> = Mutex::new(None);

/// `MM2_PLAYED=seconds` makes the menu think that much was played, in
/// races too (for screenshots and testing).
fn from_env() -> Option<Played> {
    let s: u64 = std::env::var("MM2_PLAYED").ok()?.trim().parse().ok()?;
    Some(Played {
        total: s,
        races: s * 3 / 4,
        count: s / 180,
    })
}

fn read() -> (Played, bool) {
    let dir = crate::playclock::dir();
    let closed = crate::fs::read_to_string(&dir.join(CLOSED)).is_ok();
    if let Some(p) = from_env() {
        return (p, closed);
    }
    let text =
        crate::fs::read_to_string(&dir.join(mm2_settings::playtime::FILE)).unwrap_or_default();
    let t = mm2_settings::playtime::parse(&text);
    let get = |k: &str| t.get(k).copied().unwrap_or(0);
    (
        Played {
            total: get("total"),
            races: get("races"),
            count: get("count"),
        },
        closed,
    )
}

/// What has been played, with the time since the clock last wrote it
/// down, and whether the tip note was closed. The file is read again
/// now and then, not every frame.
pub fn now() -> (Played, bool) {
    let mut cache = CACHE.lock().unwrap_or_else(|e| e.into_inner());
    let stale = cache
        .as_ref()
        .is_none_or(|c| c.read.elapsed().as_secs_f32() > READ_EVERY);
    if stale {
        let (played, closed) = read();
        *cache = Some(Cache {
            read: Instant::now(),
            played,
            closed,
        });
    }
    let c = cache.as_ref().unwrap();
    let mut p = c.played;
    p.total += crate::playclock::unsaved();
    (p, c.closed)
}

/// Reads the file again next time (after a race has written to it).
pub fn refresh() {
    *CACHE.lock().unwrap_or_else(|e| e.into_inner()) = None;
}

/// The line in the menu's corner: `Played 12 h 40 min`, or nothing
/// in the first minute.
pub fn line(p: Played) -> Option<String> {
    (p.total >= 60).then(|| format!("Played {}", mm2_settings::playtime::shown(p.total)))
}

/// Its tip, as the pointer rests on it.
pub fn line_tip(p: Played) -> String {
    match p.count {
        0 => "Time with OpenMCM2 open.".into(),
        1 => format!(
            "Time with OpenMCM2 open. Riding: {} in 1 race.",
            mm2_settings::playtime::shown(p.races)
        ),
        n => format!(
            "Time with OpenMCM2 open. Riding: {} in {n} races.",
            mm2_settings::playtime::shown(p.races)
        ),
    }
}

/// Whether the tip note is due.
pub fn note_due(p: Played, closed: bool) -> bool {
    !closed && p.total >= AFTER
}

/// The tip note's words.
pub const NOTE: &str = "Enjoying it? A small tip helps keep OpenMCM2 going.";

/// Its tip.
pub const NOTE_TIP: &str = "OpenMCM2 is free. Click to tip on Ko-fi. × hides this for good.";

/// The tip note was clicked or closed: it never shows again.
pub fn close() {
    let dir = crate::playclock::dir();
    let _ = crate::fs::create_dir_all(&dir);
    if let Err(e) = crate::fs::write(&dir.join(CLOSED), "closed\n") {
        eprintln!(
            "couldn't keep the closed tip note in {}: {e}",
            dir.display()
        );
    }
    if let Some(c) = CACHE.lock().unwrap_or_else(|e| e.into_inner()).as_mut() {
        c.closed = true;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn line_and_note() {
        let p = Played {
            total: 45,
            races: 0,
            count: 0,
        };
        assert_eq!(line(p), None, "nothing in the first minute");
        let p = Played {
            total: 3 * 3600 + 40 * 60,
            races: 2 * 3600,
            count: 31,
        };
        assert_eq!(line(p).as_deref(), Some("Played 3 h 40 min"));
        assert_eq!(
            line_tip(p),
            "Time with OpenMCM2 open. Riding: 2 h 0 min in 31 races."
        );
        assert!(!note_due(Played { total: AFTER - 1, ..p }, false), "not before two hours played");
        let p = Played { total: AFTER, ..p };
        assert!(note_due(p, false));
        assert!(!note_due(p, true), "never again once closed");
    }
}
