//! Dynamic resolution for the enhanced drawing (`dynamic`, on with
//! `quality=auto`): while racing, the scene is drawn a little smaller when
//! frames start coming late, and sharper again once they keep time, so the
//! frame rate holds on a weak computer. On a fast one with a big screen
//! (where the preset draws the scene smaller than the screen) it goes past
//! the preset's size, up to the screen's own, for as long as frames keep
//! time. Only the size the 3D scene is drawn at changes (then stretched
//! over the screen as before); the menus and the race display stay sharp,
//! and the riding and the clock are untouched.
//!
//! The frame time is all there is to go on (a GPU's own timers are not
//! there everywhere), so with VSync a frame that keeps time says nothing
//! of how much time it had to spare. A step up is tried after a quiet
//! spell; if it comes in late it is undone within half a second, and the
//! next try waits twice as long.
//!
//! Where the scene at 0.84 each way ([`FLOOR`]) still comes late for a few
//! seconds, a step of the costliest effects is set aside
//! (crate::graphics::Enhanced::shed_to) before more pixels go: only once
//! every step is aside does it shrink on down to 0.6. They are given back after a long spell of frames with time to spare. A
//! browser, and the desktop with Auto, keeps what it learned for the next
//! time (crate::graphics::remember_shed).

use std::sync::atomic::{AtomicU32, Ordering};

/// The shares of the preset's scene size (each way) the scene can be
/// drawn at, sharpest first; [`PRESET`] is the preset's own. 0.6 each way
/// is 36% of the pixels: below that the picture goes soft faster than the
/// time it saves. 1.5 each way takes a 1440p scene to a 4K screen's own.
pub const STEPS: [f32; 9] = [1.5, 1.32, 1.15, 1.0, 0.92, 0.84, 0.76, 0.68, 0.6];
/// The preset's own size in [`STEPS`].
pub const PRESET: usize = 3;
/// Where effects may be set aside, the smallest share in [`STEPS`] drawn
/// while any are still on: 0.84 each way. Below it the picture goes
/// soft, so the costliest effects go first and only then the pixels.
pub const FLOOR: usize = 5;

/// The share now in use, as f32 bits (1.0 until the governor says).
static SCALE: AtomicU32 = AtomicU32::new(0x3f80_0000);
/// The most the scene can grow by before it is the screen's own size,
/// as f32 bits (the drawing says, each frame).
static ROOM: AtomicU32 = AtomicU32::new(0x3f80_0000);

/// The share of the preset's scene size each way to draw at now.
pub fn scale() -> f32 {
    f32::from_bits(SCALE.load(Ordering::Relaxed))
}

fn set_scale(k: f32) {
    SCALE.store(k.to_bits(), Ordering::Relaxed);
}

/// Says how much bigger, each way, the screen is than the preset's scene.
pub fn set_room(k: f32) {
    ROOM.store(k.max(1.0).to_bits(), Ordering::Relaxed);
}

fn room() -> f32 {
    f32::from_bits(ROOM.load(Ordering::Relaxed))
}

/// Back to the preset's size (out of a race).
pub fn reset() {
    set_scale(1.0);
}

/// The scene's size for the preset's `size` at the share in use, no
/// bigger than the `screen`.
pub fn scaled(size: (u32, u32), screen: (u32, u32)) -> (u32, u32) {
    let k = scale();
    if k == 1.0 {
        return size;
    }
    let w = ((size.0 as f32 * k).round() as u32).clamp(1, screen.0.max(size.0));
    let h = ((size.1 as f32 * k).round() as u32).clamp(1, screen.1.max(size.1));
    (w, h)
}

/// Late by this share of the frame's time, on average, steps down.
const LATE: f32 = 1.12;
/// On time to within this share, on average, may step up.
const ON_TIME: f32 = 1.03;
/// How quickly the average follows the frames: about the last 20.
const FOLLOW: f32 = 0.05;
/// Least time between two changes, s, so each one is seen before the next.
const SETTLE: f32 = 1.5;
/// How soon a step up that comes in late is undone, s.
const UNDO: f32 = 0.5;
/// The first wait before a step up, s, and the longest it grows to.
const FIRST_WAIT: f32 = 6.0;
const LONGEST_WAIT: f32 = 120.0;
/// A step up kept this long has held, s.
const TRIAL: f32 = 4.0;
/// A size tried and found too slow is not tried again for this long, s,
/// doubled each time it fails again: without it, each passing load (the
/// helicopter flying past on Voodoo Basin) brought the picture down a
/// step, and once back, every few seconds it tried the size that had
/// already failed, about six changes of size a minute on a laptop.
const CEILING_WAIT: f32 = 30.0;
const LONGEST_CEILING_WAIT: f32 = 300.0;
/// Late this long at the smallest size allowed ([`FLOOR`]) sets a step
/// of effects aside, s.
const SHED_AFTER: f32 = 3.0;
/// Far too slow ([`FAR_LATE`]) at the smallest size: a step of effects
/// goes after this long instead, s, and the size stays small. Before, a
/// game starting at 10 fps took three rounds of 3 s at the smallest size
/// and 1.5 s back at the preset's, some 15 s, to set three steps aside.
const FAST_SHED: f32 = 0.75;
/// Time to spare this long at the preset's size or bigger gives a step
/// back, s; doubled each time one given back is soon set aside again.
const GIVE_BACK: f32 = 45.0;
const LONGEST_GIVE_BACK: f32 = 600.0;
/// A step given back and set aside again within this long was too much, s.
const TOO_SOON: f32 = 20.0;
/// A frame this long or longer is a hitch (a load, a stall) when on its
/// own, s; one in a row of them is the drawing being that slow.
const HITCH: f32 = 0.25;
/// Frames this long in a row are the drawing, not a hitch.
const SLOW_ROW: u8 = 3;
/// A frame longer than this is a pause in the window (dragged, hidden), s.
const PAUSE: f32 = 2.0;
/// This late on average is far too much: straight to the smallest size
/// rather than a step at a time.
const FAR_LATE: f32 = 2.5;

#[derive(Debug, Clone)]
pub struct Governor {
    /// Which of [`STEPS`] is in use.
    step: usize,
    /// The frame time over the time wanted, averaged.
    late: f32,
    /// Since the last change, s.
    since: f32,
    /// How long to keep time before stepping up, s.
    wait: f32,
    /// Stepped up and not yet held for [`TRIAL`].
    trying: bool,
    /// The biggest size (index in [`STEPS`]) last found too slow and how
    /// long before it may be tried again, s; and how long the next one
    /// found too slow waits.
    ceiling: Option<(usize, f32)>,
    ceiling_wait: f32,
    /// Steps of effects set aside now, and the fewest (those the race
    /// was loaded without, which cannot come back).
    pub shed: u8,
    pub least_shed: u8,
    /// Late at the smallest size, and with time to spare, for so long, s.
    starved: f32,
    roomy: f32,
    /// How long to have time to spare before giving a step back, s, and
    /// since the last one was, s.
    give_back: f32,
    since_given: f32,
    /// Kept time with nothing more set aside than the race was loaded
    /// with, long enough to say the next start can set one fewer aside.
    pub spare: bool,
    /// Whether effects may be set aside, and the scene drawn past the
    /// preset's size (crate::graphics::Enhanced::sheds): not for a preset
    /// picked by hand, which only ever draws its own size or smaller.
    pub sheds: bool,
    /// Frames of [`HITCH`] or longer in a row.
    slow_row: u8,
}

impl Default for Governor {
    fn default() -> Self {
        Governor {
            step: PRESET,
            late: 1.0,
            since: 0.0,
            wait: FIRST_WAIT,
            trying: false,
            ceiling: None,
            ceiling_wait: CEILING_WAIT,
            shed: 0,
            least_shed: 0,
            starved: 0.0,
            roomy: 0.0,
            give_back: GIVE_BACK,
            since_given: f32::MAX,
            spare: false,
            sheds: true,
            slow_row: 0,
        }
    }
}

impl Governor {
    /// After a frame that took `real` seconds when `wanted` was the time a
    /// frame should take (the screen's beat with VSync, else a 60th of a
    /// second or the frame cap), with `room` to grow before the scene is
    /// the screen's own size. Returns the share to draw at.
    pub fn frame(&mut self, real: f32, wanted: f32, room: f32) -> f32 {
        // No growing past the screen (a share within 2% of it is as good).
        while self.step < PRESET && STEPS[self.step] > room * 1.02 {
            self.step += 1;
        }
        // A load or a pause in the window says nothing of the drawing, but
        // slow frames one after another are the drawing (a few frames a
        // second): they count, as no more than a hitch's worth each.
        if !(real > 0.0 && real < PAUSE) || wanted <= 0.0 {
            self.slow_row = 0;
            return STEPS[self.step];
        }
        let real = if real >= HITCH {
            self.slow_row = self.slow_row.saturating_add(1);
            if self.slow_row < SLOW_ROW {
                return STEPS[self.step];
            }
            real.min(HITCH * 2.0)
        } else {
            self.slow_row = 0;
            real
        };
        self.since += real;
        self.late += (real / wanted - self.late) * FOLLOW;
        if let Some((_, left)) = &mut self.ceiling {
            *left -= real;
            if *left <= 0.0 {
                self.ceiling = None;
            }
        }
        if self.trying && self.since > TRIAL {
            // The step up held: the next may come as soon as the first.
            self.trying = false;
            self.wait = FIRST_WAIT;
        }
        // Far too slow: down without waiting the full spell, as each
        // frame shows plainly the size is too much.
        let settle = if self.trying || self.late > FAR_LATE { UNDO } else { SETTLE };
        let can_grow = self.step > 0
            && (self.step > PRESET || STEPS[self.step - 1] <= room * 1.02)
            && self.ceiling.is_none_or(|(c, _)| self.step - 1 > c);
        let bottom = self.bottom();
        if self.since >= settle && self.late > LATE && self.step < bottom {
            if self.trying {
                self.wait = (self.wait * 2.0).min(LONGEST_WAIT);
                self.trying = false;
                // Not this size again for a while.
                self.ceiling = Some((self.step, self.ceiling_wait));
                self.ceiling_wait = (self.ceiling_wait * 2.0).min(LONGEST_CEILING_WAIT);
            }
            // Far too slow: the smallest size at once, so effects are set
            // aside soon if even that is too much.
            self.step = if self.late > FAR_LATE { bottom } else { self.step + 1 };
            self.changed();
        } else if self.since >= self.wait && self.late < ON_TIME && can_grow {
            self.step -= 1;
            self.trying = true;
            self.changed();
        }
        if self.sheds {
            self.effects(real);
        }
        STEPS[self.step]
    }

    /// Sets a step of effects aside after [`SHED_AFTER`] late at
    /// [`FLOOR`], and gives one back after a long spell with time to
    /// spare at the preset's size or bigger.
    fn effects(&mut self, real: f32) {
        self.since_given += real;
        let smallest = self.step >= self.bottom();
        self.starved = if smallest && self.late > LATE { self.starved + real } else { 0.0 };
        self.roomy = if self.step <= PRESET && self.late < ON_TIME { self.roomy + real } else { 0.0 };
        let far = self.late > FAR_LATE;
        if self.starved >= if far { FAST_SHED } else { SHED_AFTER } && self.shed < crate::graphics::MOST_SHED {
            if self.since_given < TOO_SOON {
                self.give_back = (self.give_back * 2.0).min(LONGEST_GIVE_BACK);
            }
            self.shed += 1;
            // Every size costs less now.
            self.ceiling = None;
            self.starved = 0.0;
            self.roomy = 0.0;
            // The effects cost more than the pixels: back to the preset's
            // size, and down again from there if it is still too much;
            // but far too slow, the size stays small while more go.
            if !far {
                self.step = PRESET;
            }
            self.changed();
        } else if self.roomy >= self.give_back {
            self.roomy = 0.0;
            if self.shed > self.least_shed {
                self.shed -= 1;
                self.ceiling = None;
                self.since_given = 0.0;
                self.changed();
            } else if self.least_shed > 0 {
                self.spare = true;
            }
        }
    }

    /// The smallest share that may be drawn now: [`FLOOR`] while effects
    /// can still be set aside, the last of [`STEPS`] once they can't.
    fn bottom(&self) -> usize {
        if self.sheds && self.shed < crate::graphics::MOST_SHED { FLOOR } else { STEPS.len() - 1 }
    }

    fn changed(&mut self) {
        self.since = 0.0;
        // Starts again from on time: the frames before were another size.
        self.late = 1.0;
    }

    /// Feeds a frame and puts the share in use for the drawing.
    pub fn apply(&mut self, real: f32, wanted: f32) {
        // Set aside in an earlier race, or at the start.
        let (now, least) = (crate::graphics::shed(), crate::graphics::enhanced().map_or(0, |e| e.shed));
        self.sheds = crate::graphics::enhanced().is_some_and(|e| e.sheds);
        self.least_shed = least;
        self.shed = self.shed.max(now).max(least);
        let spare = self.spare;
        let room = if self.sheds { room() } else { room().min(1.0) };
        let k = self.frame(real, wanted, room);
        if k != scale() {
            set_scale(k);
        }
        if self.shed != now {
            eprintln!("dynamic resolution: {} step(s) of effects set aside", self.shed);
            crate::graphics::set_shed(self.shed);
            crate::graphics::remember_shed(self.shed);
        }
        if self.spare && !spare {
            crate::graphics::remember_shed(self.least_shed - 1);
        }
    }
}

/// In a browser, the whole picture's size while racing, menus and race
/// display included (`Picture`): the share of the window's own pixels
/// each way, as f32 bits. 1.0 natively, in the menus and at first.
static PICTURE: AtomicU32 = AtomicU32::new(0x3f80_0000);

/// The share of the window's own pixels, each way, to draw the whole
/// picture at now (main.rs drawn_size).
pub fn picture() -> f32 {
    f32::from_bits(PICTURE.load(Ordering::Relaxed))
}

/// The most pixels a race in a browser starts at: 1440p's worth. A
/// laptop's 4K screen at 150% has some 7.5 million in a big window,
/// four 1080p screens' worth, which built-in graphics can't fill 60 times
/// a second through a browser; 1440p's worth is still more than the
/// window's own size in the page's points, so the picture stays sharp.
pub const PICTURE_START: u64 = 2560 * 1440;

/// The share of a `window` (pixels) a race starts at: all of it up to
/// [`PICTURE_START`], else that many pixels' worth.
pub fn picture_start(window: (u32, u32)) -> f32 {
    let have = window.0 as f64 * window.1 as f64;
    if have <= PICTURE_START as f64 {
        1.0
    } else {
        (PICTURE_START as f64 / have).sqrt() as f32
    }
}

/// A browser's picture while racing, in either look: it starts at
/// [`picture_start`], is drawn smaller (down to 0.6 of that each way)
/// while frames come late, and bigger again, up to the window's own,
/// while they keep time ([`Governor`], which never sets effects aside
/// here). Where the enhanced look's own dynamic resolution is in charge,
/// it is left to that and the picture stays at the start. The menus are
/// drawn at the window's own size, sharp, as they cost next to nothing.
#[derive(Debug, Clone)]
pub struct Picture {
    governor: Governor,
}

impl Default for Picture {
    fn default() -> Self {
        Picture { governor: Governor { sheds: false, ..Governor::default() } }
    }
}

impl Picture {
    /// After a frame that took `real` seconds when `wanted` was wanted
    /// ([`Governor::frame`]), in a `window` this many pixels big:
    /// `racing` or in the menus, and whether the enhanced look's dynamic
    /// resolution is `governing` the scene. Returns the share to draw at.
    pub fn frame(&mut self, racing: bool, governing: bool, real: f32, wanted: f32, window: (u32, u32)) -> f32 {
        let k = if !racing {
            1.0
        } else {
            let start = picture_start(window);
            if governing {
                start
            } else {
                (start * self.governor.frame(real, wanted, 1.0 / start)).min(1.0)
            }
        };
        PICTURE.store(k.to_bits(), Ordering::Relaxed);
        k
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const BEAT: f32 = 1.0 / 60.0;

    /// Frames that take as long as `cost` × the pixels drawn would,
    /// rounded up to whole beats as VSync shows them; returns the share
    /// at the end and the frames that came late.
    fn run(g: &mut Governor, seconds: f32, cost: f32, room: f32) -> (f32, u32) {
        let mut t = 0.0;
        let mut k = STEPS[g.step];
        let mut late = 0;
        while t < seconds {
            let work = cost * k * k;
            let real = (work / BEAT).ceil().max(1.0) * BEAT;
            late += (real > BEAT * 1.5) as u32;
            k = g.frame(real, BEAT, room);
            t += real;
        }
        (k, late)
    }

    /// A governor with no effects to set aside (a preset picked by hand):
    /// only the scene's size changes.
    fn pixels_only() -> Governor {
        Governor { sheds: false, ..Governor::default() }
    }

    #[test]
    fn sets_effects_aside_before_drawing_softer_than_the_floor() {
        // Far too slow (a laptop's built-in graphics in a browser): it
        // goes no smaller than 0.84 each way while effects can still be
        // set aside, and sets them aside there.
        let mut g = Governor::default();
        let mut least = 1.0f32;
        let mut t = 0.0;
        while t < 6.0 {
            let k = g.frame(0.4, BEAT, 1.0);
            if g.shed < crate::graphics::MOST_SHED {
                least = least.min(k);
            }
            t += 0.4;
        }
        assert_eq!(least, STEPS[FLOOR]);
        assert!(g.shed >= 1, "{}", g.shed);
        // Every step aside and still too slow: then on down to 0.6.
        let mut k = 1.0;
        while t < 40.0 {
            k = g.frame(0.4, BEAT, 1.0);
            t += 0.4;
        }
        assert_eq!(g.shed, crate::graphics::MOST_SHED);
        assert_eq!(k, 0.6, "{k}");
    }

    #[test]
    fn keeps_the_preset_size_when_the_screen_is_no_bigger() {
        let mut g = Governor::default();
        assert_eq!(run(&mut g, 60.0, BEAT * 0.3, 1.0).0, 1.0);
    }

    #[test]
    fn grows_to_the_screen_when_there_is_time_to_spare() {
        let mut g = Governor::default();
        // A 1440p scene on a 4K screen, drawn in a third of a beat.
        assert_eq!(run(&mut g, 60.0, BEAT * 0.3, 1.5).0, 1.5);
        // A smaller screen stops it short.
        let mut g = Governor::default();
        assert_eq!(run(&mut g, 60.0, BEAT * 0.3, 1.2).0, 1.15);
    }

    #[test]
    fn steps_down_till_frames_keep_time_and_stays_there() {
        let mut g = pixels_only();
        // Half again too much to draw at full size: 0.76 each way is 58%.
        let (k, _) = run(&mut g, 20.0, BEAT * 1.5, 1.0);
        assert!((0.68..=0.84).contains(&k), "{k}");
        // It tries a step up now and then, but spends most time keeping up.
        let (_, late) = run(&mut g, 120.0, BEAT * 1.5, 1.0);
        assert!(late < 60, "{late} frames late in two minutes");
    }

    #[test]
    fn a_fast_card_on_a_big_screen_settles_where_it_keeps_time() {
        let mut g = Governor::default();
        // Room for 1.5, time for about 1.2 each way.
        let (k, _) = run(&mut g, 60.0, BEAT * 0.68, 1.5);
        assert!((1.0..=1.15).contains(&k), "{k}");
        let (_, late) = run(&mut g, 120.0, BEAT * 0.68, 1.5);
        assert!(late < 60, "{late} frames late in two minutes");
    }

    #[test]
    fn comes_back_up_when_the_load_goes() {
        let mut g = pixels_only();
        run(&mut g, 20.0, BEAT * 2.0, 1.0);
        assert!(STEPS[g.step] < 1.0);
        assert_eq!(run(&mut g, 120.0, BEAT * 0.5, 1.0).0, 1.0);
    }

    #[test]
    fn sets_effects_aside_when_the_smallest_scene_is_too_much_and_gives_them_back() {
        let mut g = Governor::default();
        // Three times too much at full size: 0.6 each way still comes late.
        run(&mut g, 30.0, BEAT * 3.0, 1.0);
        assert!(g.shed >= 1, "{}", g.shed);
        // Lighter now (as if the effects cost what they did): kept time
        // for long enough, a step comes back.
        let before = g.shed;
        run(&mut g, 200.0, BEAT * 0.3, 1.0);
        assert!(g.shed < before);
        // None set aside when the frames keep time.
        let mut g = Governor::default();
        run(&mut g, 60.0, BEAT * 0.9, 1.0);
        assert_eq!(g.shed, 0);
    }

    #[test]
    fn says_when_the_next_start_can_set_fewer_aside() {
        let mut g = Governor { shed: 2, least_shed: 2, ..Governor::default() };
        run(&mut g, 120.0, BEAT * 0.3, 1.0);
        assert!(g.spare && g.shed == 2);
    }

    #[test]
    fn a_preset_picked_by_hand_only_gets_softer_never_loses_effects() {
        let mut g = Governor { sheds: false, ..Governor::default() };
        run(&mut g, 60.0, BEAT * 3.0, 1.0);
        assert_eq!(g.shed, 0);
        assert_eq!(STEPS[g.step], 0.6);
        assert_eq!(run(&mut g, 120.0, BEAT * 0.5, 1.0).0, 1.0);
    }

    #[test]
    fn hitches_are_ignored() {
        let mut g = Governor::default();
        for _ in 0..20 {
            g.frame(0.5, BEAT, 1.0);
            for _ in 0..100 {
                g.frame(BEAT, BEAT, 1.0);
            }
        }
        assert_eq!(STEPS[g.step], 1.0);
    }

    #[test]
    fn a_few_frames_a_second_sets_effects_aside_soon() {
        // Four frames a second, every one: the drawing, not hitches.
        let mut g = Governor::default();
        let mut t = 0.0;
        while t < 20.0 && g.shed == 0 {
            g.frame(0.26, BEAT, 1.0);
            t += 0.26;
        }
        assert!(g.shed >= 1, "nothing set aside in {t} s");
        assert!(t < 10.0, "took {t} s");
    }

    #[test]
    fn ten_frames_a_second_sets_what_it_must_aside_within_a_few_seconds() {
        // Enhanced+ on a card that can't keep up at all (10 fps at the
        // start): each step of effects aside makes the frame cheaper, and
        // the last one keeps time. It used to take some 15 s to get there.
        let mut g = Governor::default();
        let mut t = 0.0;
        let mut k = 1.0f32;
        while t < 30.0 && g.shed < crate::graphics::MOST_SHED {
            let cost = [6.0, 4.0, 2.5, 0.9][g.shed as usize] * BEAT;
            let real = ((cost * k * k) / BEAT).ceil().max(1.0) * BEAT;
            k = g.frame(real, BEAT, 1.0);
            t += real;
        }
        assert_eq!(g.shed, crate::graphics::MOST_SHED);
        assert!(t < 7.0, "took {t} s");
    }

    #[test]
    fn a_big_browser_window_starts_at_1440p_and_grows_with_time_to_spare() {
        // A 4K laptop screen at 150%: a 2552x1308 point window.
        let window = (3828, 1962);
        let start = picture_start(window);
        assert!((start - 0.70).abs() < 0.01, "{start}");
        assert_eq!(picture_start((1920, 1080)), 1.0);
        let mut p = Picture::default();
        assert_eq!(p.frame(false, false, BEAT, BEAT, window), 1.0);
        assert_eq!(p.frame(true, false, BEAT, BEAT, window), start);
        // Plenty of time: it grows, never past the window.
        let mut k = start;
        for _ in 0..60 * 60 {
            k = p.frame(true, false, BEAT, BEAT, window);
        }
        assert!(k > 0.9 && k <= 1.0, "{k}");
        // The enhanced look's own dynamic resolution in charge: the start.
        assert_eq!(Picture::default().frame(true, true, BEAT, BEAT, window), start);
    }

    #[test]
    fn a_very_slow_phone_steps_down_within_a_couple_of_seconds() {
        // A phone at two or three frames a second: each frame takes
        // 0.4 s against a 60th of a second wanted. The governor used
        // to be fed the pacing's capped 0.1 s, so 1.5 s of frames took
        // about 6 s of real time; fed the true gap, it drops to the
        // smallest size inside 3 s (with no effects left to set aside).
        let mut g = pixels_only();
        let mut k = 1.0;
        let mut t = 0.0;
        while t < 3.0 {
            k = g.frame(0.4, BEAT, 1.0);
            t += 0.4;
        }
        assert_eq!(k, 0.6, "{k}");
    }

    #[test]
    fn the_capped_frame_time_it_used_to_see_took_four_times_as_long() {
        // The same phone, but with each frame reported as the pacing's
        // capped 0.1 s: 1.5 s of frames was 15 frames, 6 s of real time
        // at 0.4 s a frame. Far too slow it waits half a second now: 7.
        let mut g = Governor::default();
        let mut k = 1.0;
        let mut frames = 0;
        while k == 1.0 {
            k = g.frame(0.1, BEAT, 1.0);
            frames += 1;
        }
        assert_eq!(frames, 7, "{frames} frames to the first step down");
    }

    #[test]
    fn a_very_slow_browser_picture_steps_down_within_a_couple_of_seconds() {
        let mut p = Picture::default();
        let window = (1920, 1080);
        let mut k = 1.0;
        let mut t = 0.0;
        while t < 3.0 {
            k = p.frame(true, false, 0.4, BEAT, window);
            t += 0.4;
        }
        assert_eq!(k, 0.6, "{k}");
    }

    #[test]
    fn a_slow_browser_picture_steps_down_but_not_too_far() {
        let mut p = Picture::default();
        let window = (1920, 1080);
        let mut k = 1.0;
        for _ in 0..60 * 30 {
            // Every frame two beats late: as small as it goes.
            k = p.frame(true, false, BEAT * 2.0, BEAT, window);
        }
        assert_eq!(k, 0.6);
        // The menus are drawn sharp again.
        assert_eq!(p.frame(false, false, BEAT * 2.0, BEAT, window), 1.0);
    }

    /// Changes of size over ten minutes of frames costing `base` × the
    /// pixels, with 8 s of a quarter more work each minute (the helicopter
    /// flying past on Voodoo Basin).
    fn changes_with_a_passing_load(mut g: Governor, base: f32, room: f32) -> usize {
        let (mut t, mut k) = (0.0f32, STEPS[g.step]);
        let mut changes = 0;
        while t < 600.0 {
            let busy = if (t % 60.0) > 40.0 && (t % 60.0) < 48.0 { 1.25 } else { 1.0 };
            let real = (base * busy * k * k / BEAT).ceil().max(1.0) * BEAT;
            let was = k;
            k = g.frame(real, BEAT, room);
            changes += (k != was) as usize;
            t += real;
        }
        changes
    }

    #[test]
    fn a_passing_load_does_not_keep_the_size_changing() {
        // A laptop just short of the bigger sizes: each pass of the load
        // steps it down and back, but a size found too slow is not tried
        // every few seconds after (60 to 78 changes before, 16 to 30 now).
        for base in [0.016, 0.018, 0.02] {
            let n = changes_with_a_passing_load(pixels_only(), base, 1.0 / 0.84);
            assert!(n <= 32, "{base}: {n} changes");
        }
        // And it still grows back when the size holds.
        let mut g = pixels_only();
        let (k, _) = run(&mut g, 60.0, 0.010, 1.0 / 0.84);
        assert!(k > 1.0, "{k}");
    }
}
