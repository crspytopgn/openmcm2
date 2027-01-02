//! Keys standing in for a stick, as the game's key axes do (0x48b050,
//! bound by 0x449cc0 → 0x48af10): a fresh press starts the axis from the
//! centre, holding moves it 0.018 every 0.01 s (1.8 a second, so full lock
//! takes 0.56 s), and letting go snaps it back to the centre.

/// What one held key adds (0x449cc0's 0x3c9374bc) and how often (0x3c23d70a).
const STEP: f32 = 0.018;
const EVERY: f32 = 0.01;
/// The frame time a fresh press loses: the game's own 50 Hz step.
const FIRST_FRAME: f32 = 0.02;

#[derive(Debug, Clone, Copy, Default)]
pub struct KeyAxis {
    pub value: f32,
    /// Time saved up toward the next step for each key, as the game's
    /// +0x14 and +0x18.
    minus: f32,
    plus: f32,
    held: (bool, bool),
}

impl KeyAxis {
    /// Moves the axis on by `dt` with the keys for −1 and +1.
    pub fn update(&mut self, minus: bool, plus: bool, dt: f32) -> f32 {
        if (minus && !self.held.0) || (plus && !self.held.1) {
            // A fresh press starts from the centre.
            self.value = 0.0;
        }
        if !minus {
            self.minus = 0.0;
        }
        if !plus {
            self.plus = 0.0;
        }
        let fresh = (minus && !self.held.0, plus && !self.held.1);
        // The game's frame time is whole milliseconds times 0.001 in f32
        // (0x468772), a hair over 0.02 for its 20 ms frame, so the frame
        // after a press already gets two 0.01 s steps (seen frame by frame
        // in the original).
        let dt = dt * 1000.0 * 0.001;
        for (held, fresh, clock, sign) in [
            (minus, fresh.0, &mut self.minus, -1.0),
            (plus, fresh.1, &mut self.plus, 1.0),
        ] {
            // The frame a key goes down only starts its clock: in the
            // game that frame's time is lost. Ours loses one 50 Hz frame
            // (the game's step) whatever the frame rate, so the bars move
            // the same at 30 fps as at 240.
            if held {
                *clock += if fresh { dt - FIRST_FRAME } else { dt };
                while *clock > EVERY {
                    self.value = (self.value + sign * STEP).clamp(-1.0, 1.0);
                    *clock -= EVERY;
                }
            }
        }
        if !minus && !plus {
            self.value = 0.0;
        }
        self.held = (minus, plus);
        self.value
    }
}

/// The player's input over a frame, read again at each 0.02 s physics
/// step: the keys' ramps run a step at a time, and a key pressed part
/// way through a frame counts from the step it lands in, so the bike
/// gets the same input at 30 fps as at 240.
#[derive(Debug, Clone, Default)]
pub struct StepInput {
    pub steer: KeyAxis,
    pub lean: KeyAxis,
    /// The frame's start on the clock of `held`, s.
    pub base: f64,
    /// The actions held from each time on, oldest first; the first entry
    /// holds from before the frame.
    pub held: Vec<(f64, [bool; crate::profile::ACTIONS])>,
    /// The stick's say this frame: gas and brake from the triggers (1
    /// for pulled), and its steer and lean when it moves them (NaN when
    /// it leaves them to the keys).
    pub stick: crate::ride::Controls,
}

impl StepInput {
    /// A frame's input with the actions held all through it.
    pub fn hold(&mut self, held: [bool; crate::profile::ACTIONS], stick: crate::ride::Controls) {
        self.base = 0.0;
        self.held.clear();
        self.held.push((f64::NEG_INFINITY, held));
        self.stick = stick;
    }

    /// The controls for the step from `t` (seconds from the frame's start)
    /// `h` long: the keys held at its end, read to the millisecond so
    /// the clocks' rounding at different frame rates can't move a key
    /// to another step.
    pub fn at(&mut self, t: f32, h: f32) -> crate::ride::Controls {
        let end = ((self.base + t as f64 + h as f64) * 1000.0).round() / 1000.0;
        let a = self
            .held
            .iter()
            .rev()
            .find(|(at, _)| *at <= end)
            .or(self.held.first())
            .map_or([false; crate::profile::ACTIONS], |e| e.1);
        let mut c = crate::ride::Controls {
            throttle: a[ACCELERATE] as i32 as f32,
            brake: a[BRAKE] as i32 as f32,
            steer: self.steer.update(a[STEER_LEFT], a[STEER_RIGHT], h),
            lean: self.lean.update(a[LEAN_BACK], a[LEAN_FORWARD], h),
        };
        if self.stick.throttle > 0.0 {
            c.throttle = 1.0;
        }
        if self.stick.brake > 0.0 {
            c.brake = 1.0;
        }
        if !self.stick.steer.is_nan() {
            c.steer = self.stick.steer;
        }
        if !self.stick.lean.is_nan() {
            c.lean = self.stick.lean;
        }
        c
    }
}

/// The actions of the controls page (strings 402 to 415) that riding reads.
pub const STEER_LEFT: usize = 0;
pub const STEER_RIGHT: usize = 1;
pub const LEAN_FORWARD: usize = 2;
pub const LEAN_BACK: usize = 3;
pub const ACCELERATE: usize = 4;
pub const BRAKE: usize = 5;
pub const STUNTS_LOW: usize = 6;
pub const STUNTS_HIGH: usize = 7;
pub const KAHUNA: usize = 8;
pub const TAUNT: usize = 9;
pub const THRILL_CAM: usize = 10;
pub const REVERSE_CAM: usize = 11;
pub const CLUTCH: usize = 12;
pub const BACK_UP: usize = 13;

/// The keyboard device's place in `control.ctl` (string 466, "Keyboard").
pub const KEYBOARD: usize = 6;

/// The mouse device's place in `control.ctl` (string 467, "Mouse").
pub const MOUSE: usize = 7;

/// What one mickey (a mouse count) moves a mouse axis: 0x48b4e0 adds
/// the count times the axis's top (1) times 0x55934c, 1/375, so 375
/// counts from the centre is full lock.
const MICKEY: f32 = 1.0 / 375.0;

/// The mouse steering, as the game reads a mouse on the controls page's
/// Mouse device (`UI/PRESET.CTL` `[Controller7]`: the X axis steers, the
/// left button is the gas, the right the brake; the rest stay on keys).
/// 0x4c9440 reads the mouse each frame; 0x48b4e0 adds its movement to the
/// bound axes, held at -1 to 1 (0x43dd30): the bars stay where the mouse
/// left them, with no dead centre and no cube (that is for joysticks,
/// 0x52e3e0). Its buttons (DirectInput's 0 left, 1 right, 2 middle, 3 and
/// 4 the side ones) hold an action as a key does, and an axis bound to a
/// button's action counts as held while it moves more than 30 counts a
/// frame that way (0x4c9260).
#[derive(Debug, Clone)]
pub struct MouseSteer {
    pub map: [(i32, i32); crate::profile::ACTIONS],
    /// The X and Y axes' values, -1 to 1.
    pub axes: [f32; 2],
    /// Movement not yet read, in counts.
    pending: [f64; 2],
    /// The last frame's movement, in counts.
    moved: [f64; 2],
    pub buttons: [bool; 5],
}

impl MouseSteer {
    /// The mouse's map, if the profile's has the mouse do anything.
    pub fn new(map: [(i32, i32); crate::profile::ACTIONS]) -> Option<MouseSteer> {
        map.iter().any(|&(k, _)| k == 1).then_some(MouseSteer {
            map,
            axes: [0.0; 2],
            pending: [0.0; 2],
            moved: [0.0; 2],
            buttons: [false; 5],
        })
    }

    /// The mouse moved this many counts.
    pub fn motion(&mut self, dx: f64, dy: f64) {
        self.pending[0] += dx;
        self.pending[1] += dy;
    }

    /// A button went down or up (DirectInput's numbers).
    pub fn button(&mut self, b: usize, down: bool) {
        if let Some(slot) = self.buttons.get_mut(b) {
            *slot = down;
        }
    }

    /// Lets go of everything (the window lost the mouse).
    pub fn release(&mut self) {
        self.buttons = [false; 5];
        self.pending = [0.0; 2];
    }

    /// The frame's read: the axes moved on by the movement since the last.
    pub fn poll(&mut self) {
        self.moved = std::mem::take(&mut self.pending);
        for (axis, moved) in self.axes.iter_mut().zip(self.moved) {
            *axis = (*axis + moved as f32 * MICKEY).clamp(-1.0, 1.0);
        }
    }

    /// Which axis (0 X, 1 Y) a mouse code is, as 0x449e20 picks it.
    fn axis(code: i32) -> Option<usize> {
        match code {
            -3 | -2 => Some(0),
            -5 | -4 => Some(1),
            _ => None,
        }
    }

    /// The steering (right +) and lean (forward +) the mouse's axes give,
    /// NaN for a control it leaves to the keys. As a stick's: the Y axis
    /// pushed away (up) leans forward.
    pub fn steer_lean(&self) -> (f32, f32) {
        // Either side of the pair may hold the axis (a key put on the
        // other side leaves it there).
        let axis = |pair: [usize; 2]| {
            pair.iter().find_map(|&act| match self.map[act] {
                (1, code) => Self::axis(code),
                _ => None,
            })
        };
        let steer = axis([STEER_LEFT, STEER_RIGHT]).map_or(f32::NAN, |a| self.axes[a]);
        let lean = axis([LEAN_FORWARD, LEAN_BACK]).map_or(f32::NAN, |a| -self.axes[a]);
        (steer, lean)
    }

    /// Whether the mouse holds `action`: its button, or for an axis the
    /// last frame's movement past 30 counts on that side.
    pub fn held(&self, action: usize) -> bool {
        match self.map[action] {
            (1, code) if code >= 0 => self.buttons.get(code as usize).copied().unwrap_or(false),
            (1, code) if action > LEAN_BACK => match code {
                -2 => self.moved[0] < -30.0,
                -3 => self.moved[0] > 30.0,
                -4 => self.moved[1] < -30.0,
                -5 => self.moved[1] > 30.0,
                _ => false,
            },
            _ => false,
        }
    }

    /// The keys that go with the mouse: its own map's, and for the
    /// actions it gives the mouse the keyboard's too (the arrows still
    /// steer), where that key does nothing else on its map.
    pub fn keys(&self, keyboard: &KeyMap) -> KeyMap {
        let mut m = [None; crate::profile::ACTIONS];
        for (a, slot) in m.iter_mut().enumerate() {
            *slot = match self.map[a] {
                (0, code) => u32::try_from(code).ok(),
                (1, _) => keyboard.0[a].filter(|&k| !self.map.contains(&(0, k as i32))),
                _ => None,
            };
        }
        KeyMap(m)
    }
}

/// The keyboard's scan code for each action, as `control.ctl` stores them.
#[derive(Debug, Clone)]
pub struct KeyMap(pub [Option<u32>; crate::profile::ACTIONS]);

impl KeyMap {
    /// `UI/PRESET.CTL`'s keyboard: the arrows steer, accelerate and brake,
    /// W and S lean, Z and X the stunts, Enter the Kahuna Dumpster and
    /// Space the taunt.
    pub fn factory() -> KeyMap {
        let mut m = [None; crate::profile::ACTIONS];
        for (a, code) in [203, 205, 17, 31, 200, 208, 44, 45, 28, 57, 42, 56, 29, 14]
            .into_iter()
            .enumerate()
        {
            m[a] = Some(code);
        }
        KeyMap(m)
    }

    /// The keyboard's keys in a profile's map; actions it leaves unset
    /// or gives to another device have no key.
    pub fn from_profile(keys: &crate::profile::Controls) -> KeyMap {
        let mut m = [None; crate::profile::ACTIONS];
        for (a, slot) in m.iter_mut().enumerate() {
            if let (0, code) = keys.get(KEYBOARD, a) {
                *slot = u32::try_from(code).ok();
            }
        }
        KeyMap(m)
    }

    /// Whether `action`'s key is among these scan codes.
    pub fn held_code(&self, action: usize, codes: &std::collections::HashSet<u32>) -> bool {
        self.0[action].is_some_and(|c| codes.contains(&c))
    }

    pub fn held(
        &self,
        action: usize,
        keys: &std::collections::HashSet<winit::keyboard::KeyCode>,
    ) -> bool {
        self.0[action].is_some_and(|code| {
            keys.iter()
                .any(|&k| crate::screens::keys::scan_code(k) == Some(code))
        })
    }
}

/// A timed key script, as the comparison runs record them (`inputs.txt`):
/// `wait MS`, `down SC` and `up SC` with hex scan codes; other lines
/// (`@F`, `mark`, `frames`) are notes for the capture and are skipped.
#[derive(Debug, Clone, Default)]
pub struct Script {
    /// Seconds from the start, pressed, scan code.
    events: Vec<(f32, bool, u32)>,
}

impl Script {
    pub fn parse(text: &str) -> Script {
        let mut at = 0.0;
        let mut events = Vec::new();
        for line in text.lines() {
            let mut words = line.split_whitespace();
            let (Some(word), arg) = (words.next(), words.next()) else {
                continue;
            };
            let code = || {
                let a = arg?;
                u32::from_str_radix(a.trim_start_matches("0x").trim_start_matches("0X"), 16).ok()
            };
            match word {
                "wait" => at += arg.and_then(|a| a.parse::<f32>().ok()).unwrap_or(0.0) / 1000.0,
                "down" | "up" => {
                    if let Some(c) = code() {
                        events.push((at, word == "down", c));
                    }
                }
                _ => {}
            }
        }
        // The recordings' harness lets every key go when its script
        // ends (the tapes coast from there), so a script does too.
        let mut held = Vec::new();
        for &(_, down, c) in &events {
            held.retain(|&h| h != c);
            if down {
                held.push(c);
            }
        }
        events.extend(held.into_iter().map(|c| (at, false, c)));
        Script { events }
    }

    /// The scan codes held `t` seconds in.
    pub fn held(&self, t: f32) -> std::collections::HashSet<u32> {
        let mut held = std::collections::HashSet::new();
        for &(at, down, code) in &self.events {
            if at > t {
                break;
            }
            if down {
                held.insert(code);
            } else {
                held.remove(&code);
            }
        }
        held
    }

    /// The times of the key events after `from` up to `to`.
    pub fn changes(&self, from: f32, to: f32) -> impl Iterator<Item = f32> + '_ {
        self.events.iter().map(|e| e.0).filter(move |&t| t > from && t <= to)
    }

    /// When the last key event happens.
    pub fn length(&self) -> f32 {
        self.events.last().map_or(0.0, |e| e.0)
    }
}

/// The factory joystick map (`UI/PRESET.CTL` `[Controller1]`): the X
/// axis steers, the Y axis leans, buttons 1 and 2 are the gas and brake
/// and 3 and 4 the stunts; the rest are keys.
pub fn factory_pad() -> [(i32, i32); crate::profile::ACTIONS] {
    [
        (2, -3),
        (2, -3),
        (2, -5),
        (2, -5),
        (2, 0),
        (2, 1),
        (2, 2),
        (2, 3),
        (0, 28),
        (0, 57),
        (0, 42),
        (0, 56),
        (0, 29),
        (0, 14),
    ]
}

/// A game pad's own buttons for the actions the factory map leaves on
/// keys, which a pad hasn't got: the stick clicks Kahuna and Thrill
/// Cam, the shoulders Reverse Cam and the clutch, the D-pad's left the
/// taunt and its down backing up. (DirectInput's numbers, the D-pad's
/// as [`crate::pad`] gives them.)
pub const PAD_EXTRAS: [(usize, i32); 6] = [
    (KAHUNA, 8),
    (THRILL_CAM, 9),
    (REVERSE_CAM, 4),
    (CLUTCH, 5),
    (TAUNT, 12),
    (BACK_UP, 11),
];

/// A game pad's map with [`PAD_EXTRAS`] filled in where it has no pad
/// button of its own, each only if the map doesn't use that button.
pub fn with_pad_extras(mut map: [(i32, i32); crate::profile::ACTIONS]) -> [(i32, i32); crate::profile::ACTIONS] {
    for (action, button) in PAD_EXTRAS {
        let used = map.iter().any(|&(k, c)| k == 2 && c == button);
        if map[action].0 != 2 && !used {
            map[action] = (2, button);
        }
    }
    map
}

/// A stick's steering is cubed (0x52e3e0, for joystick devices): fine
/// near the centre, full lock at the edge. The steering curve extra
/// (`curve`, % of the game's) eases it towards a straight line: the
/// power runs from 3 at 100% to 1 at 0%.
pub fn stick_steer(x: f32, curve: u32) -> f32 {
    if curve >= 100 {
        return x * x * x;
    }
    let power = 1.0 + 2.0 * curve as f32 / 100.0;
    x.signum() * x.abs().powf(power)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mouse_steers_like_the_game() {
        let factory = [
            (1, -3), (1, -3), (0, 17), (0, 31), (1, 0), (1, 1), (0, 44),
            (0, 45), (0, 28), (0, 57), (0, 42), (0, 56), (0, 29), (0, 14),
        ];
        let mut m = MouseSteer::new(factory).expect("the mouse steers");
        let (steer, lean) = m.steer_lean();
        assert_eq!(steer, 0.0);
        assert!(lean.is_nan(), "W and S lean");
        // 375 counts right is full lock, and it stays there.
        m.motion(200.0, 0.0);
        m.motion(175.0, 0.0);
        m.poll();
        assert!((m.steer_lean().0 - 1.0).abs() < 1e-6);
        m.motion(500.0, 0.0);
        m.poll();
        assert_eq!(m.steer_lean().0, 1.0);
        m.poll();
        assert_eq!(m.steer_lean().0, 1.0, "no spring back to the centre");
        m.motion(-375.0 / 2.0, 0.0);
        m.poll();
        assert!((m.steer_lean().0 - 0.5).abs() < 1e-6);
        // Left button gas, right brake.
        m.button(0, true);
        assert!(m.held(ACCELERATE) && !m.held(BRAKE));
        // The arrows still steer; W stays on lean.
        let keys = m.keys(&KeyMap::factory());
        assert_eq!(keys.0[STEER_LEFT], Some(203));
        assert_eq!(keys.0[ACCELERATE], Some(200));
        assert_eq!(keys.0[LEAN_FORWARD], Some(17));
        // A key put on Steer Left by mistake leaves the axis on the right.
        let mut one_key = factory;
        one_key[STEER_LEFT] = (0, 30);
        let m2 = MouseSteer::new(one_key).expect("still a mouse map");
        assert!(!m2.steer_lean().0.is_nan());
        // The keyboard map alone has no mouse.
        let mut kb = [(0, 1); crate::profile::ACTIONS];
        kb[0] = (0, 203);
        assert!(MouseSteer::new(kb).is_none());
    }

    #[test]
    fn steering_curve() {
        assert_eq!(stick_steer(0.5, 100), 0.125);
        assert!((stick_steer(-0.5, 0) + 0.5).abs() < 1e-6);
        assert!((stick_steer(0.5, 50) - 0.25).abs() < 1e-6);
        assert_eq!(stick_steer(1.0, 30), 1.0);
    }

    #[test]
    fn pad_extras_fill_only_free_buttons() {
        let mut map = factory_pad();
        // The player put the low stunts on LB themselves.
        map[STUNTS_LOW] = (2, 4);
        let m = with_pad_extras(map);
        assert_eq!(m[KAHUNA], (2, 8));
        assert_eq!(m[CLUTCH], (2, 5));
        assert_eq!(m[REVERSE_CAM], (0, 56), "LB is taken, so Reverse Cam stays on its key");
        assert_eq!(m[STEER_LEFT], (2, -3));
        assert_eq!(m[ACCELERATE], (2, 0));
    }

    #[test]
    fn reads_a_script() {
        let s = Script::parse("down 0xc8\n@F\nwait 500\nmark x\ndown 0xcd\nwait 250\nup 0xc8\n");
        assert!(s.held(0.0).contains(&0xc8));
        assert_eq!(s.held(0.6).len(), 2);
        // Everything is let go when the script ends.
        assert!(s.held(0.8).is_empty());
        assert_eq!(s.length(), 0.75);
    }

    #[test]
    fn ramps_the_same_at_any_frame_rate() {
        let at = |fps: f32| {
            let mut a = KeyAxis::default();
            let mut v = 0.0;
            for _ in 0..(fps * 0.3).round() as usize {
                v = a.update(false, true, 1.0 / fps);
            }
            v
        };
        let fifty = at(50.0);
        for fps in [30.0, 60.0, 144.0, 240.0] {
            assert!((at(fps) - fifty).abs() <= 0.018 + 1e-5, "{fps}: {} vs {fifty}", at(fps));
        }
    }

    #[test]
    fn steps_read_the_keys_where_they_land() {
        let mut held = [false; crate::profile::ACTIONS];
        let mut input = StepInput::default();
        let none = crate::ride::Controls { steer: f32::NAN, lean: f32::NAN, ..Default::default() };
        input.hold(held, none);
        // Right goes down 0.03 s into a frame: the step ending at 0.02
        // hasn't got it, the one ending at 0.04 has (and loses its time,
        // as a fresh press does), the next moves the bars on.
        held[STEER_RIGHT] = true;
        input.held.push((0.03, held));
        assert_eq!(input.at(0.0, 0.02).steer, 0.0);
        assert_eq!(input.at(0.02, 0.02).steer, 0.0);
        assert!(input.at(0.04, 0.02).steer >= STEP);
        // The stick's steer, when it has one, wins.
        input.stick.steer = -0.5;
        assert_eq!(input.at(0.06, 0.02).steer, -0.5);
    }

    #[test]
    fn ramps_and_snaps_back() {
        let mut a = KeyAxis::default();
        let mut v = 0.0;
        for _ in 0..15 {
            v = a.update(false, true, 1.0 / 60.0);
        }
        // A quarter second in: about 0.45, not full lock.
        assert!((0.4..0.5).contains(&v), "{v}");
        for _ in 0..60 {
            v = a.update(false, true, 1.0 / 60.0);
        }
        assert_eq!(v, 1.0);
        assert_eq!(a.update(false, false, 1.0 / 60.0), 0.0);
        // Turning the other way starts again from the centre.
        a.update(false, true, 0.5);
        assert!(a.update(true, true, 1.0 / 60.0) < 0.1);
    }
}
