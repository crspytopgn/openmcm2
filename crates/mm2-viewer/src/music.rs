//! Music in races: a tweak of the fork's, not the game's. The original has
//! none in a race (docs/sound.md); this plays the player's own pieces
//! (`.ogg` or `.wav` in the music folder) in a shuffled round, or, with
//! none there, the sound of the game's own movies (the intro's song, the
//! event clips' and the credits'). The Music Volume slider on the Sound
//! page sets how loud, 0 off.
//!
//! The next piece is decoded on a thread of its own, one ahead, so a long
//! file never holds up a frame.

use crate::audio::{Audio, Voice};
use mm2_formats::wav::Sound;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{sync_channel, Receiver, TryRecvError};
use std::sync::Arc;

/// The game's movies whose sound stands in for music of the player's own.
const MOVIES: [&str; 3] = ["UI/INTRO.AVI", "UI/EVENTS.AVI", "UI/CREDITS.AVI"];

/// Where the player's own music is: `--music-dir=PATH`, or `Music` in the
/// saves folder.
pub fn dir() -> PathBuf {
    crate::args()
        .find_map(|a| a.strip_prefix("--music-dir=").map(PathBuf::from))
        .unwrap_or_else(|| mm2_settings::user_dir().join("Music"))
}

/// The slider's 0 to 100 as a gain, the way the game's own volume sliders
/// go (`volume × 25 − 2500` hundredths of a decibel, nothing at 0).
pub fn gain(volume: u32) -> f32 {
    if volume == 0 {
        return 0.0;
    }
    10f32.powf((volume.min(100) as f32 * 25.0 - 2500.0) / 2000.0)
}

/// What can play: the player's own pieces in `own`, else the game's
/// movies under `game` that have sound.
pub fn pieces(own: &Path, game: Option<&Path>) -> Vec<PathBuf> {
    let mut list: Vec<PathBuf> = crate::fs::read_dir(own)
        .map(|entries| {
            entries
                .filter_map(Result::ok)
                .map(|e| e.path())
                .filter(|p| {
                    p.file_name()
                        .and_then(|n| n.to_str())
                        .is_some_and(|n| mm2_formats::wav::is_sound_name(n) && !n.starts_with('.'))
                })
                .collect()
        })
        .unwrap_or_default();
    list.sort();
    if list.is_empty() {
        if let Some(game) = game {
            list = MOVIES
                .iter()
                .map(|m| game.join(m))
                .filter(|p| crate::fs::is_file(p))
                .collect();
        }
    }
    list
}

/// One piece's sound: a sound file's, or a movie's soundtrack.
fn decode(path: &Path) -> Option<Sound> {
    let bytes = crate::fs::read(path).ok()?;
    let is_avi = path
        .extension()
        .is_some_and(|e| e.eq_ignore_ascii_case("avi"));
    let sound = if is_avi {
        let a = mm2_formats::avi::parse(&bytes).ok()?.audio?;
        Sound {
            rate: a.rate,
            channels: a.channels,
            samples: a.samples().iter().map(|&s| s as f32 / 32768.0).collect(),
        }
    } else {
        mm2_formats::wav::decode(&bytes)
            .map_err(|e| eprintln!("music: {}: {e}", path.display()))
            .ok()?
    };
    (sound.frames() > 0).then_some(sound)
}

/// An order for `n` pieces, different each race.
fn shuffled(n: usize, seed: u64) -> Vec<usize> {
    let mut order: Vec<usize> = (0..n).collect();
    let mut x = seed | 1;
    for i in (1..n).rev() {
        // xorshift64
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        order.swap(i, (x % (i as u64 + 1)) as usize);
    }
    order
}

/// The music of one race.
pub struct Music {
    next: Receiver<Arc<Sound>>,
    voice: Option<Voice>,
    gain: f32,
}

impl Music {
    /// Starts decoding `pieces` round and round in a shuffled order, at
    /// `gain`. None with nothing to play or the music off.
    pub fn start(pieces: Vec<PathBuf>, gain: f32) -> Option<Music> {
        if pieces.is_empty() || gain <= 0.0 {
            return None;
        }
        let seed = web_time::SystemTime::now()
            .duration_since(web_time::UNIX_EPOCH)
            .map_or(1, |d| d.as_nanos() as u64);
        let (tx, next) = sync_channel(1);
        let work = move || {
            let mut failed = 0;
            loop {
                for i in shuffled(pieces.len(), seed) {
                    match decode(&pieces[i]) {
                        Some(s) => {
                            failed = 0;
                            // The race is over once nobody takes it.
                            if tx.send(Arc::new(s)).is_err() {
                                return;
                            }
                        }
                        None => {
                            failed += 1;
                            if failed >= pieces.len() {
                                eprintln!("music: none of the {} pieces would play", pieces.len());
                                return;
                            }
                        }
                    }
                }
            }
        };
        // No threads in a browser: no music there.
        #[cfg(target_arch = "wasm32")]
        {
            let _ = (work, next);
            None
        }
        #[cfg(not(target_arch = "wasm32"))]
        {
            std::thread::Builder::new()
                .name("music".into())
                .spawn(work)
                .ok()?;
            Some(Music {
                next,
                voice: None,
                gain,
            })
        }
    }

    /// Each frame: the next piece once one ends. `on` is false while the
    /// race's sound is off (Ctrl+S), which silences this too.
    pub fn tick(&mut self, audio: &Audio, on: bool) {
        if !on {
            if let Some(v) = self.voice.take() {
                audio.stop(v);
            }
            return;
        }
        if self.voice.is_some_and(|v| audio.playing(v)) {
            return;
        }
        match self.next.try_recv() {
            Ok(sound) => self.voice = Some(audio.play(&sound, self.gain, false)),
            Err(TryRecvError::Empty) => {}
            Err(TryRecvError::Disconnected) => self.voice = None,
        }
    }

    pub fn stop(&mut self, audio: &Audio) {
        if let Some(v) = self.voice.take() {
            audio.stop(v);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_sliders_gain() {
        assert_eq!(gain(0), 0.0);
        assert!((gain(100) - 1.0).abs() < 1e-6);
        assert!(gain(50) > 0.0 && gain(50) < gain(80) && gain(80) < 1.0);
    }

    #[test]
    fn every_piece_once_a_round() {
        for n in [1, 2, 5, 12] {
            let mut o = shuffled(n, 0x1234_5678);
            o.sort();
            assert_eq!(o, (0..n).collect::<Vec<_>>());
        }
    }

    #[test]
    fn own_pieces_first_then_the_movies() {
        let dir = std::env::temp_dir().join(format!("mm2-music-{}", std::process::id()));
        let own = dir.join("Music");
        let game = dir.join("GAME");
        std::fs::create_dir_all(own.join("sub")).unwrap();
        std::fs::create_dir_all(game.join("UI")).unwrap();
        std::fs::write(game.join("UI/INTRO.AVI"), b"x").unwrap();
        assert_eq!(
            pieces(&own, Some(&game)),
            vec![game.join("UI/INTRO.AVI")],
            "no own music: the movies"
        );
        std::fs::write(own.join("b.ogg"), b"x").unwrap();
        std::fs::write(own.join("a.WAV"), b"x").unwrap();
        std::fs::write(own.join("notes.txt"), b"x").unwrap();
        std::fs::write(own.join("._a.ogg"), b"x").unwrap();
        assert_eq!(
            pieces(&own, Some(&game)),
            vec![own.join("a.WAV"), own.join("b.ogg")]
        );
        assert!(pieces(&dir.join("none"), None).is_empty());
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
