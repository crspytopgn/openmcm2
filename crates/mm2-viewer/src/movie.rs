//! The game's movies (`UI/*.AVI`, Indeo 5 with Microsoft ADPCM sound),
//! played as the game's video control did (`0x47bd80`, `vfwdeco.cpp`):
//! frames at the stream's rate from when it starts, the sound alongside,
//! and for a looping movie a fresh start when it ends (`0x44c190`).

use crate::audio::{Audio, Voice};
use crate::sprites::TextureId;
use crate::ui::Gfx;
use mm2_formats::wav::Sound;
use std::path::Path;
use std::sync::Arc;

pub struct Movie {
    frames: Vec<Vec<u8>>,
    fps: f64,
    width: usize,
    height: usize,
    decoder: mm2_indeo::Decoder,
    /// The next frame to decode.
    next: usize,
    /// The newest picture, waiting to go to the texture.
    fresh: Option<Vec<u8>>,
    texture: Option<TextureId>,
    sound: Option<Arc<Sound>>,
    voice: Option<Voice>,
    /// The mixer it plays its sound on, to stop it however it ends.
    audio: Option<Audio>,
    start: Option<f32>,
    /// Where a paused movie stopped, in seconds, to go on from.
    paused: Option<f32>,
    looping: bool,
}

impl Movie {
    pub fn open(path: &Path, looping: bool) -> Option<Movie> {
        let bytes = crate::fs::read(path).ok()?;
        let avi = mm2_formats::avi::parse(&bytes).ok()?;
        if &avi.codec[..] != b"IV50" && &avi.codec[..] != b"iv50" {
            return None;
        }
        let sound = avi.audio.as_ref().map(|a| {
            Arc::new(Sound {
                rate: a.rate,
                channels: a.channels,
                samples: a.samples().iter().map(|&s| s as f32 / 32768.0).collect(),
            })
        });
        let (width, height) = (avi.width as usize, avi.height as usize);
        Some(Movie {
            frames: avi.frames.iter().map(|f| f.to_vec()).collect(),
            fps: avi.fps,
            width,
            height,
            decoder: mm2_indeo::Decoder::new(width, height),
            next: 0,
            fresh: None,
            texture: None,
            sound,
            voice: None,
            audio: None,
            start: None,
            paused: None,
            looping,
        })
    }

    /// A movie with nothing in it, for one that can't be read.
    pub fn none() -> Movie {
        Movie {
            frames: Vec::new(),
            fps: 15.0,
            width: 1,
            height: 1,
            decoder: mm2_indeo::Decoder::new(1, 1),
            next: 0,
            fresh: None,
            texture: None,
            sound: None,
            voice: None,
            audio: None,
            start: None,
            paused: None,
            looping: false,
        }
    }

    /// How long it runs, in seconds.
    pub fn length(&self) -> f32 {
        (self.frames.len() as f64 / self.fps.max(1.0)) as f32
    }

    pub fn playing(&self) -> bool {
        self.start.is_some()
    }

    /// Starts it from the first frame.
    pub fn play(&mut self, audio: Option<&Audio>, now: f32) {
        self.stop();
        self.decoder = mm2_indeo::Decoder::new(self.width, self.height);
        self.next = 0;
        self.paused = None;
        self.start = Some(now);
        if let (Some(a), Some(s)) = (audio, &self.sound) {
            self.voice = Some(a.play(s, 1.0, false));
            self.audio = Some(a.share());
        }
    }

    pub fn stop(&mut self) {
        if let (Some(a), Some(v)) = (&self.audio, self.voice.take()) {
            a.stop(v);
        }
        self.start = None;
        self.paused = None;
    }

    /// Stops it where it is, to go on from there (the video control
    /// hidden: it keeps its place and stops, `0x4a3f60`).
    pub fn pause(&mut self, now: f32) {
        if let Some(start) = self.start {
            let at = now - start;
            self.stop();
            self.paused = Some(at.max(0.0));
        }
    }

    /// Goes on from where it was paused (the video control shown again:
    /// back to its place and running, `0x4a3f60`), or from the first
    /// frame if it never was.
    pub fn resume(&mut self, audio: Option<&Audio>, now: f32) {
        let Some(at) = self.paused.take() else {
            self.play(audio, now);
            return;
        };
        // The frames decoded so far stay: the next one drawn follows on.
        self.start = Some(now - at);
        if let (Some(a), Some(s)) = (audio, &self.sound) {
            self.voice = Some(a.play_from(s, at, 1.0, false));
            self.audio = Some(a.share());
        }
    }

    /// Whether a movie that doesn't loop has played to its end.
    pub fn done(&self, now: f32) -> bool {
        !self.looping && self.start.is_some_and(|s| now - s >= self.length())
    }

    /// Keeps a looping movie going round.
    pub fn tick(&mut self, audio: Option<&Audio>, now: f32) {
        if self.looping && self.start.is_some_and(|s| now - s >= self.length()) {
            self.play(audio, now);
        }
    }

    /// Decodes up to the frame for `now`, then draws the picture into
    /// `rect` (x, y, width, height).
    pub fn draw(&mut self, gfx: &mut Gfx, now: f32, rect: [f32; 4]) {
        let Some(start) = self.start else {
            return;
        };
        let want = (((now - start).max(0.0) as f64) * self.fps) as usize;
        let want = want.min(self.frames.len().saturating_sub(1));
        while self.next <= want && self.next < self.frames.len() {
            let data = &self.frames[self.next];
            self.next += 1;
            // An empty chunk is a dropped frame: the picture stays.
            if data.is_empty() {
                continue;
            }
            match self.decoder.decode(data) {
                Ok(Some(f)) => self.fresh = Some(f.rgba()),
                Ok(None) => {}
                Err(e) => eprintln!("movie frame {}: {e}", self.next - 1),
            }
        }
        if let Some(rgba) = self.fresh.take() {
            match self.texture {
                Some(t) if gfx.sprites.size(t) == (self.width as u32, self.height as u32) => {
                    gfx.sprites.update(gfx.queue, t, &rgba)
                }
                _ => {
                    let size = (self.width as u32, self.height as u32);
                    // A closed movie's texture of this size, else a new one.
                    let spare = SPARE.with_borrow_mut(|v| v.iter().position(|&(_, s)| s == size).map(|k| v.swap_remove(k).0));
                    if let Some(t) = self.texture.take() {
                        SPARE.with_borrow_mut(|v| v.push((t, gfx.sprites.size(t))));
                    }
                    self.texture = Some(match spare {
                        Some(t) => {
                            gfx.sprites.update(gfx.queue, t, &rgba);
                            t
                        }
                        None => {
                            let image = mm2_formats::tga::Image { width: size.0, height: size.1, rgba };
                            gfx.sprites.upload(gfx.device, gfx.queue, &image)
                        }
                    });
                }
            }
        }
        if let Some(t) = self.texture {
            gfx.sprites.quad(t, [0.0, 0.0, 1.0, 1.0], rect, [1.0; 4]);
        }
    }
}

thread_local! {
    /// Closed movies' textures and their sizes, for the next movie: they
    /// live in the window's sprites, which outlive the movie, so each
    /// visit to a menu with a movie would otherwise leave one behind.
    static SPARE: std::cell::RefCell<Vec<(crate::sprites::TextureId, (u32, u32))>> = const { std::cell::RefCell::new(Vec::new()) };
}

impl Drop for Movie {
    fn drop(&mut self) {
        if let Some(t) = self.texture.take() {
            SPARE.with_borrow_mut(|v| v.push((t, (self.width as u32, self.height as u32))));
        }
        self.stop();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_paused_movie_goes_on_from_where_it_stopped() {
        let mut m = Movie::none();
        m.play(None, 0.0);
        m.pause(37.5);
        assert!(!m.playing());
        m.pause(60.0); // still hidden: keeps its place
        m.resume(None, 100.0);
        assert_eq!(m.start, Some(62.5));
        m.stop();
        m.resume(None, 200.0);
        assert_eq!(m.start, Some(200.0));
    }
}
