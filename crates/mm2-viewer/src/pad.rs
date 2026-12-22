//! Joysticks: game pads (Xbox, PlayStation and the like) and flight
//! sticks, read the way the game's DirectInput joystick reads them
//! (`PCJoystickDevice`, 0x4c6ec0 to 0x4c8aa0).
//!
//! The game takes a `DIJOYSTATE` each frame (0x4c7ee0): six axes (X, Y,
//! Z, RX, RY, RZ) and 32 buttons. The control map (`control.ctl`) names
//! them as DirectInput numbers them: buttons from 0, axes by the codes
//! −3 X, −5 Y, −7 Z, −9 RX, −11 RY, −13 RZ. Here a pad with a known
//! layout (an Xbox or PlayStation pad, through the SDL mappings) gives
//! its buttons in the order DirectInput lists an Xbox pad's (A, B, X, Y,
//! the shoulders, Back, Start, the stick clicks); any other stick gives
//! its own buttons and axes in their HID order, as DirectInput would.
//!
//! Every pad and stick plugged in is read together; the one last touched
//! names the buttons on the controls page.
//!
//! An axis that rests at one end rather than in the middle (a trigger, a
//! pedal, or a device that only looks like a stick) would hold the bike
//! leaned or steered for good, so the first moment a pad is seen its
//! axes are taken at rest: one resting past nine tenths reads from its
//! rest instead, 0 there and 1 at its other end. DirectInput's
//! calibration does as much for the game. One resting part of the way
//! out (a trigger read half way, a motion sensor, a worn stick) reads
//! nothing until it has been seen back in the middle, so no pad leans
//! or steers the bike on its own. Only a pad that has been used counts
//! besides the one in use (a Steam Deck has its own controls and
//! Steam's copy of them, and other devices may look like pads).
//!
//! Axis values here are DirectInput's way round, −1 to 1 with Y growing
//! towards the rider (stick pulled back).
//!
//! The joysticks come through gilrs (`gilrs_pads`, the `gamepad`
//! feature), or from a front end that reads its own pad (a games
//! console's) through a [`PadSource`].

#[cfg(feature = "gamepad")]
mod gilrs_pads;

pub use crate::screens::keys::PadFamily;

/// The D-pad's buttons, by DirectInput's number here.
pub const DPAD_UP: i32 = 10;
pub const DPAD_DOWN: i32 = 11;
pub const DPAD_LEFT: i32 = 12;
pub const DPAD_RIGHT: i32 = 13;

/// The six axis codes, X to RZ.
pub const AXES: [i32; 6] = [-3, -5, -7, -9, -11, -13];

/// How far a stick goes before it counts as pushed, as the game's
/// gamepad reading has it (0x4c74e0: below 16384 or above 49152 of
/// 0 to 65535) and for binding an axis on the controls page.
pub const PUSHED: f32 = 0.5;

/// The steering axis's dead centre (0x449e20 makes the axis with 0.04).
pub const STEER_DEAD: f32 = 0.04;

/// The lean axis's dead centre. The game's has none (0x449e20); this
/// keeps a stick that drifts a little from leaning the rider.
pub const LEAN_DEAD: f32 = 0.12;

/// The analog throttle: nothing below 0.2 (0x52e3e0), and the gas counts
/// as open past 0.33 (0x493270).
pub const THROTTLE_FLOOR: f32 = 0.2;
pub const THROTTLE_ON: f32 = 0.33;

/// Something the joystick did this frame, for the controls page.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Press {
    /// A button went down (DirectInput's number, from 0).
    Button(i32),
    /// An axis went over half way (its code, −3 X and so on).
    Axis(i32),
}

/// A pad's trigger, the left or the right.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Trigger {
    Left,
    Right,
}

/// A pad with a known layout, as a front end reads it: what DirectInput
/// gives for an Xbox pad.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct PadState {
    /// The buttons down, bit `n` for DirectInput's button `n`: 0 the
    /// bottom face button (A, ✕), 1 the right (B, ○), 2 the left (X, □),
    /// 3 the top (Y, △), 4 and 5 the left and right shoulders, 6 Back
    /// (Create), 7 Start (Options), 8 and 9 the stick clicks, then the
    /// D-pad as [`DPAD_UP`] to [`DPAD_RIGHT`].
    pub buttons: u32,
    /// The left stick's X and Y, then the right's, −1 to 1, Y growing
    /// towards the rider (the stick pulled back).
    pub sticks: [f32; 4],
    /// The left and right triggers, 0 to 1.
    pub triggers: [f32; 2],
}

/// A front end's own pad (a games console's).
pub trait PadSource {
    /// The pad now; none when none is connected.
    fn read(&mut self) -> Option<PadState>;
    /// The pad's name, as people know it.
    fn name(&self) -> String;
    /// Whose pad it is, for the controls page to name its buttons as
    /// they are labelled.
    fn family(&self) -> PadFamily;
    /// Whether it can vibrate.
    fn can_rumble(&self) -> bool {
        false
    }
    /// Runs its heavy and light motors at these strengths, 0 to 1.
    fn rumble(&mut self, _strength: [f32; 2]) {}
}

/// Where the joysticks come from.
enum From {
    #[cfg(feature = "gamepad")]
    Gilrs(gilrs_pads::GilrsPads),
    Front { source: Box<dyn PadSource>, now: Option<PadState> },
}

pub struct Pads {
    from: From,
    /// Each axis's side last frame on the active pad, to see one cross
    /// half way.
    pushed: [bool; 7],
    /// The buttons down last frame, a bit each.
    held: u32,
}

impl Pads {
    /// The joysticks plugged in, through gilrs.
    #[cfg(feature = "gamepad")]
    pub fn new() -> Option<Pads> {
        gilrs_pads::GilrsPads::new().map(|g| Pads::with(From::Gilrs(g)))
    }

    /// A front end's own pad.
    pub fn from_source(mut source: Box<dyn PadSource>) -> Pads {
        let now = source.read();
        Pads::with(From::Front { source, now })
    }

    fn with(from: From) -> Pads {
        Pads { from, pushed: [false; 7], held: 0 }
    }

    /// Takes the joysticks' events; the pad a button or a stick moves on
    /// becomes the one in use. Returns the active pad's new presses.
    pub fn poll(&mut self) -> Vec<Press> {
        let any = match &mut self.from {
            #[cfg(feature = "gamepad")]
            From::Gilrs(g) => g.events(),
            From::Front { source, now } => {
                *now = source.read();
                now.is_some()
            }
        };
        // Every pad and stick plugged in counts together, so a stick and
        // a separate throttle (or a wheel and its pedals) work as one.
        if !any {
            return Vec::new();
        }
        let held = (0..32).filter(|&n| self.button(n)).fold(0u32, |m, n| m | 1 << n);
        let mut pushed = [false; 7];
        for (i, &code) in AXES.iter().enumerate() {
            // Z only as a throttle lever (below): a game pad's Z is
            // its triggers, which rest half way.
            pushed[i] = i != 2 && self.axis(code).is_some_and(|v| v.abs() > PUSHED);
        }
        pushed[6] = self.lever_pushed();
        let fresh = held & !self.held;
        self.held = held;
        let mut out = Vec::new();
        for (i, &now) in pushed.iter().enumerate() {
            if now && !self.pushed[i] {
                out.push(Press::Axis(if i == 6 { -7 } else { AXES[i] }));
            }
        }
        self.pushed = pushed;
        out.extend((0..32).filter(|n| fresh & 1 << n != 0).map(Press::Button));
        let info = self.info();
        if crate::screens::keys::pad() != info {
            crate::screens::keys::set_pad(info);
        }
        out
    }

    /// Whether a stick's throttle lever is pushed over half way.
    fn lever_pushed(&self) -> bool {
        match &self.from {
            #[cfg(feature = "gamepad")]
            From::Gilrs(g) => g.lever_pushed(),
            From::Front { .. } => false,
        }
    }

    /// The front end's pad now.
    fn state(&self) -> Option<&PadState> {
        match &self.from {
            #[cfg(feature = "gamepad")]
            From::Gilrs(_) => None,
            From::Front { now, .. } => now.as_ref(),
        }
    }

    /// What the pad does to the menus' pointer: the left stick's push
    /// (x, y, screen-down positive), and A and B held. (The D-pad jumps
    /// between the buttons instead: its presses.) A stick read as it
    /// comes moves the pointer with its hat too.
    pub fn pointer(&self) -> ([f32; 2], bool, bool) {
        #[cfg(feature = "gamepad")]
        if let From::Gilrs(g) = &self.from {
            return g.pointer();
        }
        match self.state() {
            Some(s) => ([s.sticks[0], s.sticks[1]], self.button(0), self.button(1)),
            None => ([0.0; 2], false, false),
        }
    }

    /// Whether DirectInput's button `n` is down on any pad or stick.
    pub fn button(&self, n: i32) -> bool {
        #[cfg(feature = "gamepad")]
        if let From::Gilrs(g) = &self.from {
            return g.button(n);
        }
        (0..32).contains(&n) && self.state().is_some_and(|s| s.buttons >> n & 1 != 0)
    }

    /// An axis (−3 X to −13 RZ): the pad in use's, unless it sits in
    /// the middle, when the one pushed furthest over every pad and stick
    /// (a stick and a separate throttle, say, work as one).
    pub fn axis(&self, code: i32) -> Option<f32> {
        #[cfg(feature = "gamepad")]
        if let From::Gilrs(g) = &self.from {
            return g.axis(code);
        }
        let s = self.state()?;
        // DirectInput gives an Xbox pad's triggers as one Z axis, the
        // left trigger one way and the right the other; it has no RZ.
        match code {
            -3 => Some(s.sticks[0]),
            -5 => Some(s.sticks[1]),
            -7 => Some(s.triggers[0] - s.triggers[1]),
            -9 => Some(s.sticks[2]),
            -11 => Some(s.sticks[3]),
            _ => None,
        }
    }

    /// Accelerate on the Z axis: a stick's throttle lever (a separate
    /// throttle counts), else a pad's Z, as `throttle_from`.
    pub fn throttle_axis(&self, code: i32) -> Option<f32> {
        #[cfg(feature = "gamepad")]
        if let From::Gilrs(g) = &self.from {
            return g.throttle_axis(code);
        }
        throttle_from(code, None, |c| self.axis(c))
    }

    /// A pad's trigger, the furthest pulled over every pad, 0 to 1.
    pub fn trigger(&self, t: Trigger) -> f32 {
        #[cfg(feature = "gamepad")]
        if let From::Gilrs(g) = &self.from {
            return g.trigger(t);
        }
        self.state().map_or(0.0, |s| s.triggers[t as usize])
    }

    /// The pad in use as the controls page names it.
    pub fn info(&self) -> Option<crate::screens::keys::PadInfo> {
        match &self.from {
            #[cfg(feature = "gamepad")]
            From::Gilrs(g) => g.info(),
            From::Front { source, now } => now.map(|_| crate::screens::keys::PadInfo {
                family: Some(source.family()),
                name: source.name(),
                device: self.device(),
                rumble: source.can_rumble(),
            }),
        }
    }

    /// Runs the pad in use's heavy and light motors at these strengths,
    /// 0 to 1 (the others stop).
    pub fn rumble(&mut self, strength: [f32; 2]) {
        match &mut self.from {
            #[cfg(feature = "gamepad")]
            From::Gilrs(g) => g.rumble(strength),
            From::Front { source, .. } => source.rumble(strength),
        }
    }

    /// The pads plugged in, each by a number of its own, in the order
    /// they came (split screen gives each player one).
    pub fn ids(&self) -> Vec<usize> {
        match &self.from {
            #[cfg(feature = "gamepad")]
            From::Gilrs(g) => g.ids(),
            From::Front { now, .. } => now.map(|_| vec![0]).unwrap_or_default(),
        }
    }

    /// Split screen: reads only pad `id` (from [`Pads::ids`]) from now,
    /// for one player's input, or with `Some(None)` no pad at all; `None`
    /// reads all of them again.
    pub fn set_only(&mut self, only: Option<Option<usize>>) {
        match &mut self.from {
            #[cfg(feature = "gamepad")]
            From::Gilrs(g) => g.set_only(only),
            From::Front { .. } => {}
        }
    }

    /// Whether a pad or stick is plugged in.
    pub fn has_pad(&self) -> bool {
        match &self.from {
            #[cfg(feature = "gamepad")]
            From::Gilrs(g) => g.has_pad(),
            From::Front { now, .. } => now.is_some(),
        }
    }

    /// The device the controls page and `control.ctl` file the pad
    /// under (strings 460 to 467), as 0x44a1b0 picks it from what
    /// DirectInput says: a game pad is 3 (Standard Game Pad), any other
    /// stick 1 (2 Axis, 4+ Button Joystick). With none it is 6, the
    /// keyboard.
    pub fn device(&self) -> usize {
        match &self.from {
            #[cfg(feature = "gamepad")]
            From::Gilrs(g) => g.device(),
            From::Front { now: Some(_), .. } => 3,
            From::Front { now: None, .. } => crate::input::KEYBOARD,
        }
    }
}

/// Accelerate bound to the Z axis (−7, or its other half −6): how far
/// open, 0 to 1, from a stick's throttle lever when it has one (`lever`),
/// else the pad's Z. The game makes this axis 0 to 1 over Z's range
/// (0x449e20), Z read as range − Z, with nothing below 0.2. (Bound to RZ
/// the game's axis is stuck at 1; here RZ reads like Z.)
fn throttle_from(code: i32, lever: Option<f32>, axis: impl Fn(i32) -> Option<f32>) -> Option<f32> {
    let v = match code {
        -7 | -6 => lever.or_else(|| axis(-7).map(|z| (1.0 - z) * 0.5))?,
        -13 | -12 => (1.0 - axis(-13)?) * 0.5,
        _ => return None,
    };
    Some(if v <= THROTTLE_FLOOR { 0.0 } else { v })
}

/// A pad's name as people know it. Browsers add their own tags: Chrome
/// "Xbox Wireless Controller (STANDARD GAMEPAD Vendor: 045e Product:
/// 0b13)", Firefox "045e-0b13-Xbox Wireless Controller".
#[cfg_attr(not(feature = "gamepad"), allow(dead_code))]
fn plain_name(name: &str) -> String {
    let mut n = name.trim();
    if let Some(at) = n.rfind(" (") {
        let tag = &n[at..];
        if tag.contains("Vendor:") || tag.contains("STANDARD GAMEPAD") || tag.contains("XInput") {
            n = n[..at].trim_end();
        }
    }
    let b = n.as_bytes();
    if b.len() > 10
        && b[4] == b'-'
        && b[9] == b'-'
        && b[..4].iter().chain(&b[5..9]).all(u8::is_ascii_hexdigit)
    {
        n = &n[10..];
    }
    n.trim().to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn browser_names() {
        assert_eq!(
            plain_name("Xbox Wireless Controller (STANDARD GAMEPAD Vendor: 045e Product: 0b13)"),
            "Xbox Wireless Controller"
        );
        assert_eq!(plain_name("054c-05c4-Wireless Controller"), "Wireless Controller");
        assert_eq!(plain_name("Xbox 360 Controller (XInput STANDARD GAMEPAD)"), "Xbox 360 Controller");
        assert_eq!(plain_name("Logitech Extreme 3D (rev 2)"), "Logitech Extreme 3D (rev 2)");
    }

    /// A front end's pad, read from a list of states.
    struct Script(Vec<Option<PadState>>);

    impl PadSource for Script {
        fn read(&mut self) -> Option<PadState> {
            if self.0.is_empty() { None } else { self.0.remove(0) }
        }
        fn name(&self) -> String {
            "Wireless Controller".into()
        }
        fn family(&self) -> PadFamily {
            PadFamily::PlayStation
        }
    }

    #[test]
    fn a_front_ends_pad_reads_as_directinput_would() {
        // Polling names the pad in use for the controls page.
        let _one = crate::screens::keys::PAD_TESTS.lock().unwrap_or_else(|e| e.into_inner());
        let idle = PadState::default();
        let cross = PadState { buttons: 1, ..idle };
        let up = PadState { buttons: 1 << DPAD_UP, ..idle };
        let leaned = PadState { sticks: [0.0, 0.8, 0.0, 0.0], triggers: [0.0, 1.0], ..idle };
        let mut pads = Pads::from_source(Box::new(Script(vec![
            Some(idle),
            Some(idle),
            Some(cross),
            Some(cross),
            Some(up),
            Some(leaned),
            Some(leaned),
            None,
        ])));
        // Read once on making: a game pad, before the first poll.
        assert!(pads.has_pad());
        assert_eq!(pads.device(), 3);
        assert_eq!(pads.poll(), vec![]);
        // A press counts once, while held it doesn't again.
        assert_eq!(pads.poll(), vec![Press::Button(0)]);
        assert_eq!(pads.pointer(), ([0.0, 0.0], true, false));
        assert_eq!(pads.poll(), vec![]);
        assert_eq!(pads.poll(), vec![Press::Button(DPAD_UP)]);
        // Y pulled back crosses half way; the right trigger is Z's other
        // side and full gas.
        assert_eq!(pads.poll(), vec![Press::Axis(-5)]);
        assert_eq!(pads.axis(-5), Some(0.8));
        assert_eq!(pads.axis(-7), Some(-1.0));
        assert_eq!(pads.axis(-13), None);
        assert_eq!(pads.trigger(Trigger::Right), 1.0);
        assert_eq!(pads.throttle_axis(-7), Some(1.0));
        let info = pads.info().unwrap();
        assert_eq!((info.family, info.name.as_str(), info.device), (Some(PadFamily::PlayStation), "Wireless Controller", 3));
        assert_eq!(pads.poll(), vec![]);
        // Gone: nothing held, and the keyboard's again.
        assert_eq!(pads.poll(), vec![]);
        assert!(!pads.has_pad());
        assert!(!pads.button(0));
        assert_eq!(pads.device(), crate::input::KEYBOARD);
        // As with gilrs, the page keeps naming the pad last used.
        assert!(crate::screens::keys::pad().is_some());
        crate::screens::keys::set_pad(None);
    }

    #[test]
    fn the_throttle_from_z_or_a_lever() {
        let z = |v: f32| move |c: i32| (c == -7).then_some(v);
        // Z: the left trigger one way (no gas), the right the other.
        assert_eq!(throttle_from(-7, None, z(1.0)), Some(0.0));
        assert_eq!(throttle_from(-7, None, z(-1.0)), Some(1.0));
        // Nothing below 0.2.
        assert_eq!(throttle_from(-7, None, z(0.7)), Some(0.0));
        assert_eq!(throttle_from(-7, Some(0.6), z(1.0)), Some(0.6));
        assert_eq!(throttle_from(-13, None, z(0.0)), None);
        assert_eq!(throttle_from(-3, None, z(0.0)), None);
    }
}
