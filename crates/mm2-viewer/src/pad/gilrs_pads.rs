//! The joysticks through gilrs: the desktop's and the browser's (see
//! the notes in `pad.rs` on axes at rest and the pad in use).

use std::collections::{HashMap, HashSet};
use std::time::Duration;
use web_time::Instant;

use gilrs::ff::{BaseEffect, BaseEffectType, Effect, EffectBuilder};
use gilrs::{Axis, Button, Gamepad, GamepadId, Gilrs, MappingSource};

use super::{throttle_from, Trigger, AXES, PUSHED};

/// The axes found resting at an end: each one's rest, −1 or 1, by pad
/// and native axis code; 0 for one found part of the way out, which
/// reads nothing until seen in the middle.
type Rest = HashMap<(GamepadId, u32), f32>;

/// How near the middle an axis must be seen to count as centred.
const CENTRED: f32 = 0.25;

/// How long after a pad is first seen its axes count as at rest.
const SETTLE: Duration = Duration::from_millis(1500);

/// The share of a stick's travel the pad in use must be pushed for the
/// others to be passed over (stick drift is less).
const IN_USE: f32 = 0.15;

/// A known pad's buttons in DirectInput's order for an Xbox pad, then
/// the D-pad's four (which DirectInput gave as a hat) as 10 to 13, so
/// they can be bound too.
const PAD_BUTTONS: [Button; 14] = [
    Button::South,
    Button::East,
    Button::West,
    Button::North,
    Button::LeftTrigger,
    Button::RightTrigger,
    Button::Select,
    Button::Start,
    Button::LeftThumb,
    Button::RightThumb,
    Button::DPadUp,
    Button::DPadDown,
    Button::DPadLeft,
    Button::DPadRight,
];

pub(super) struct GilrsPads {
    gilrs: Gilrs,
    /// The pad last touched: the one that drives the bike.
    active: Option<GamepadId>,
    /// When each pad was first seen, to take its axes at rest.
    first: HashMap<GamepadId, Instant>,
    /// The axes resting at an end, and those seen in the middle while
    /// the pad settles.
    rest: Rest,
    centred: HashSet<(GamepadId, u32)>,
    /// The pads a button or stick has been used on.
    touched: HashSet<GamepadId>,
    /// The pads whose axes at rest have been written to the log.
    logged: HashSet<GamepadId>,
    /// The pad vibrating: its heavy and light motors, each a steady
    /// effect turned up and down, and the strengths last asked.
    motors: Option<(GamepadId, [Effect; 2], [f32; 2])>,
    /// Split screen: only this pad is read, for its player's input; with
    /// `blind`, none.
    only: Option<GamepadId>,
    blind: bool,
}

impl GilrsPads {
    pub(super) fn new() -> Option<GilrsPads> {
        let gilrs = Gilrs::new()
            .map_err(|err| eprintln!("no gamepads: {err}"))
            .ok()?;
        for (_, pad) in gilrs.gamepads() {
            eprintln!("joystick: {} ({})", pad.name(), kind_name(&pad));
        }
        Some(GilrsPads {
            gilrs,
            active: None,
            first: HashMap::new(),
            rest: HashMap::new(),
            centred: HashSet::new(),
            touched: HashSet::new(),
            logged: HashSet::new(),
            motors: None,
            only: None,
            blind: false,
        })
    }

    /// Takes the joysticks' events; the pad a button or a stick moves on
    /// becomes the one in use. False with none plugged in.
    pub(super) fn events(&mut self) -> bool {
        use gilrs::EventType::*;
        while let Some(ev) = self.gilrs.next_event() {
            match ev.event {
                ButtonPressed(..) => self.take(ev.id),
                AxisChanged(_, v, code)
                    if v.abs() > PUSHED && !self.rest.contains_key(&(ev.id, code.into_u32())) =>
                {
                    self.take(ev.id)
                }
                Connected => {
                    let pad = self.gilrs.gamepad(ev.id);
                    eprintln!("joystick: {} ({})", pad.name(), kind_name(&pad));
                }
                Disconnected => {
                    if self.active == Some(ev.id) {
                        self.active = None;
                    }
                    self.first.remove(&ev.id);
                    self.rest.retain(|&(id, _), _| id != ev.id);
                    self.centred.retain(|&(id, _)| id != ev.id);
                    self.touched.remove(&ev.id);
                }
                _ => {}
            }
        }
        self.settle();
        self.gilrs.gamepads().next().is_some()
    }

    /// Whether a stick's throttle lever is pushed over half way.
    pub(super) fn lever_pushed(&self) -> bool {
        self.pads().any(|(_, p)| throttle(&p).is_some_and(|v| v > PUSHED))
    }

    /// What the pad does to the menus' pointer: the left stick's push
    /// (x, y, screen-down positive), and A and B held. (The D-pad jumps
    /// between the buttons instead: its presses.) A stick read as it
    /// comes moves the pointer with its hat too.
    pub(super) fn pointer(&self) -> ([f32; 2], bool, bool) {
        let Some(pad) = self.pad() else {
            return ([0.0; 2], false, false);
        };
        let mut v = [
            axis(&pad, -3, &self.rest).unwrap_or(0.0),
            axis(&pad, -5, &self.rest).unwrap_or(0.0),
        ];
        if !known(&pad) {
            for (b, i, s) in [
                (Button::DPadLeft, 0, -1.0),
                (Button::DPadRight, 0, 1.0),
                (Button::DPadUp, 1, -1.0),
                (Button::DPadDown, 1, 1.0),
            ] {
                if pad.is_pressed(b) {
                    v[i] = s;
                }
            }
        }
        (v, button(&pad, 0), button(&pad, 1))
    }

    /// Whether DirectInput's button `n` is down on any pad or stick.
    pub(super) fn button(&self, n: i32) -> bool {
        self.pads().any(|(_, p)| button(&p, n))
    }

    /// An axis (−3 X to −13 RZ): the pad in use's, unless it sits in
    /// the middle, when the one pushed furthest over every pad and stick
    /// (a stick and a separate throttle, say, work as one).
    pub(super) fn axis(&self, code: i32) -> Option<f32> {
        let own = self.pad().and_then(|p| axis(&p, code, &self.rest));
        if own.is_some_and(|v| v.abs() >= IN_USE) {
            return own;
        }
        self.pads()
            .filter(|(id, _)| self.touched.contains(id))
            .filter_map(|(_, p)| axis(&p, code, &self.rest))
            .chain(own)
            .reduce(|a, b| if b.abs() > a.abs() { b } else { a })
    }

    /// Accelerate on the Z axis: a stick's throttle lever (a separate
    /// throttle counts), else a pad's Z, as `throttle_axis`.
    pub(super) fn throttle_axis(&self, code: i32) -> Option<f32> {
        let lever = self.pads().find(|(_, p)| throttle(p).is_some());
        match lever {
            Some((_, p)) => throttle_axis(&p, code, &self.rest),
            None => self.pad().and_then(|p| throttle_axis(&p, code, &self.rest)),
        }
    }

    /// A pad's trigger, the furthest pulled over every pad, 0 to 1.
    pub(super) fn trigger(&self, t: Trigger) -> f32 {
        let b = match t {
            Trigger::Left => Button::LeftTrigger2,
            Trigger::Right => Button::RightTrigger2,
        };
        self.pads()
            .map(|(_, p)| p.button_data(b).map_or(0.0, |d| d.value()))
            .fold(0.0, f32::max)
    }

    /// The pad in use as the controls page names it.
    pub(super) fn info(&self) -> Option<crate::screens::keys::PadInfo> {
        use crate::screens::keys::{PadFamily, PadInfo};
        let pad = self.pad()?;
        let family = known(&pad).then(|| match pad.vendor_id() {
            Some(0x054c) => PadFamily::PlayStation,
            Some(0x057e) => PadFamily::Nintendo,
            _ => PadFamily::Xbox,
        });
        Some(PadInfo {
            family,
            name: super::plain_name(pad.name()),
            device: self.device(),
            rumble: can_rumble(&pad),
        })
    }

    /// Runs the pad in use's heavy and light motors at these strengths,
    /// 0 to 1 (the others stop).
    pub(super) fn rumble(&mut self, strength: [f32; 2]) {
        // In a browser the page vibrates the pad (gilrs has no motors there).
        #[cfg(target_arch = "wasm32")]
        {
            let name = self.pad().map(|p| p.name().to_string());
            crate::web::rumble(name.as_deref(), strength);
            return;
        }
        #[allow(unreachable_code)]
        let id = self.pad().filter(|p| p.is_ff_supported()).map(|p| p.id());
        if self.motors.as_ref().map(|m| m.0) != id {
            self.motors = id.and_then(|id| Some((id, motors(&mut self.gilrs, id)?, [0.0; 2])));
            if let Some((id, ..)) = &self.motors {
                eprintln!("vibration: on {}", self.gilrs.gamepad(*id).name());
            }
        }
        let Some((_, effects, was)) = &mut self.motors else { return };
        for ((effect, was), s) in effects.iter().zip(was.iter_mut()).zip(strength) {
            // Each change is a message to gilrs's effect thread.
            if (s - *was).abs() > 0.02 || (s == 0.0 && *was != 0.0) {
                let _ = effect.set_gain(s);
                *was = s;
            }
        }
    }

    /// Takes each pad's axes at rest in its first moments: one past nine
    /// tenths and not seen in the middle rests at that end; one part of
    /// the way out reads nothing until it comes back to the middle.
    fn settle(&mut self) {
        let now = Instant::now();
        for (id, pad) in self.gilrs.gamepads() {
            let since = *self.first.entry(id).or_insert(now);
            let settling = now.duration_since(since) <= SETTLE;
            if !settling && self.logged.insert(id) {
                // For a player's log: what the pad is and where it rests.
                let axes: Vec<String> = pad
                    .state()
                    .axes()
                    .map(|(code, data)| format!("{:#x}={:+.2}", code.into_u32() & 0xffff, data.value()))
                    .collect();
                eprintln!(
                    "joystick: {} ({:04x}:{:04x}, {:?}) axes at rest: {}",
                    pad.name(),
                    pad.vendor_id().unwrap_or(0),
                    pad.product_id().unwrap_or(0),
                    pad.mapping_source(),
                    if axes.is_empty() { "none moved".to_string() } else { axes.join(" ") },
                );
            }
            for (code, data) in pad.state().axes() {
                let key = (id, code.into_u32());
                let v = data.value();
                if !settling {
                    // A doubtful axis is trusted once seen in the middle.
                    if self.rest.get(&key) == Some(&0.0) && v.abs() < CENTRED {
                        eprintln!("joystick: {} axis {:#x} centred", pad.name(), key.1);
                        self.rest.remove(&key);
                    }
                    continue;
                }
                if v.abs() < CENTRED {
                    self.centred.insert(key);
                    self.rest.remove(&key);
                } else if !self.centred.contains(&key) && !self.rest.contains_key(&key) {
                    let r = if v.abs() > 0.9 { v.signum() } else { 0.0 };
                    eprintln!("joystick: {} axis {:#x} rests at {v:+.2}", pad.name(), key.1);
                    self.rest.insert(key, r);
                }
            }
        }
    }

    fn take(&mut self, id: GamepadId) {
        self.touched.insert(id);
        if self.active != Some(id) {
            let pad = self.gilrs.gamepad(id);
            eprintln!("joystick in use: {} ({})", pad.name(), kind_name(&pad));
            self.active = Some(id);
        }
    }

    /// The pads read: every one plugged in, or only the one split screen
    /// reads just now.
    fn pads(&self) -> impl Iterator<Item = (GamepadId, Gamepad<'_>)> {
        let (only, blind) = (self.only, self.blind);
        self.gilrs.gamepads().filter(move |(id, _)| !blind && only.is_none_or(|o| o == *id))
    }

    /// The pads plugged in, by gilrs's number, in the order they came.
    pub(super) fn ids(&self) -> Vec<usize> {
        self.gilrs.gamepads().map(|(id, _)| usize::from(id)).collect()
    }

    /// Reads only this pad from now (`Some(None)`: none at all; `None`:
    /// all of them again).
    pub(super) fn set_only(&mut self, only: Option<Option<usize>>) {
        self.only = only.flatten().and_then(|n| self.gilrs.gamepads().map(|(id, _)| id).find(|&id| usize::from(id) == n));
        self.blind = only.is_some() && self.only.is_none();
    }

    /// Whether a pad or stick is plugged in.
    pub(super) fn has_pad(&self) -> bool {
        self.pad().is_some()
    }

    /// The pad in use: the last one touched, else the first game pad
    /// connected, else the first stick.
    fn pad(&self) -> Option<Gamepad<'_>> {
        if self.blind {
            return None;
        }
        if let Some(id) = self.only {
            return self.gilrs.connected_gamepad(id);
        }
        if let Some(p) = self.active.and_then(|id| self.gilrs.connected_gamepad(id)) {
            return Some(p);
        }
        let mut all = self.gilrs.gamepads().map(|(_, p)| p);
        let first = self.gilrs.gamepads().next().map(|(_, p)| p);
        all.find(|p| known(p)).or(first)
    }

    /// The device the controls page and `control.ctl` file the pad
    /// under (strings 460 to 467), as 0x44a1b0 picks it from what
    /// DirectInput says: a game pad is 3 (Standard Game Pad), any other
    /// stick 1 (2 Axis, 4+ Button Joystick). With none it is 6, the
    /// keyboard.
    pub(super) fn device(&self) -> usize {
        match self.pad() {
            Some(p) if known(&p) => 3,
            Some(_) => 1,
            None => crate::input::KEYBOARD,
        }
    }
}

/// A pad's heavy and light motors, each running for good at no strength.
fn motors(gilrs: &mut Gilrs, id: GamepadId) -> Option<[Effect; 2]> {
    let mut motor = |kind| {
        let effect = EffectBuilder::new()
            .add_effect(BaseEffect { kind, ..Default::default() })
            .gamepads(&[id])
            .gain(0.0)
            .finish(gilrs)
            .map_err(|err| eprintln!("no vibration: {err}"))
            .ok()?;
        effect.play().ok()?;
        Some(effect)
    };
    Some([
        motor(BaseEffectType::Strong { magnitude: u16::MAX })?,
        motor(BaseEffectType::Weak { magnitude: u16::MAX })?,
    ])
}

/// Whether the pad can vibrate: through gilrs, or in a browser through
/// the page.
fn can_rumble(pad: &Gamepad) -> bool {
    #[cfg(target_arch = "wasm32")]
    return crate::web::can_rumble(pad.name());
    #[cfg(not(target_arch = "wasm32"))]
    pad.is_ff_supported()
}

/// Whether gilrs knows the pad's layout (an Xbox, PlayStation, Switch or
/// other pad in the SDL list), rather than a stick read as it comes.
fn known(pad: &Gamepad) -> bool {
    pad.mapping_source() != MappingSource::None
}

fn kind_name(pad: &Gamepad) -> &'static str {
    if known(pad) {
        "game pad"
    } else {
        "joystick"
    }
}

/// Whether DirectInput's button `n` is down.
fn button(pad: &Gamepad, n: i32) -> bool {
    let Ok(n) = usize::try_from(n) else {
        return false;
    };
    if known(pad) {
        return PAD_BUTTONS.get(n).is_some_and(|&b| pad.is_pressed(b));
    }
    pad.state()
        .buttons()
        .any(|(code, data)| data.is_pressed() && raw_button(code.into_u32()) == Some(n))
}

/// An axis (−3 X to −13 RZ), DirectInput's way round; `None` when the
/// stick has no such axis.
fn axis(pad: &Gamepad, code: i32, rest: &Rest) -> Option<f32> {
    let i = AXES.iter().position(|&c| c == code)?;
    if known(pad) {
        // DirectInput gives an Xbox pad's triggers as one Z axis, the
        // left trigger one way and the right the other.
        if i == 2 {
            let t = |b| pad.button_data(b).map_or(0.0, |d| d.value());
            return Some(t(Button::LeftTrigger2) - t(Button::RightTrigger2));
        }
        let (a, sign) = [
            (Axis::LeftStickX, 1.0),
            (Axis::LeftStickY, -1.0),
            (Axis::LeftZ, 1.0),
            (Axis::RightStickX, 1.0),
            (Axis::RightStickY, -1.0),
            (Axis::RightZ, 1.0),
        ][i];
        let code = pad.axis_code(a)?;
        let v = pad.state().axis_data(code)?.value();
        return Some(from_rest(pad, code.into_u32(), v, rest) * sign);
    }
    raw_axis(pad, i, Some(rest))
}

/// An axis's value from its rest: as it is if it rests in the middle,
/// else 0 at rest to ±1 at its other end.
fn from_rest(pad: &Gamepad, code: u32, v: f32, rest: &Rest) -> f32 {
    match rest.get(&(pad.id(), code)) {
        Some(&r) if r == 0.0 => 0.0,
        Some(r) => (v - r) * 0.5,
        None => v,
    }
}

/// A stick's throttle lever, 0 pulled back to 1 pushed forward: its Z
/// axis, which the game reads the other way round (0x4c7ee0 takes
/// range − Z), or a slider when it has no Z, as many sticks report
/// their throttle.
fn throttle(pad: &Gamepad) -> Option<f32> {
    if known(pad) {
        return None;
    }
    let z = raw_axis(pad, 2, None).or_else(|| raw_axis(pad, 6, None))?;
    Some((1.0 - z) * 0.5)
}

/// Accelerate bound to the Z axis (−7, or its other half −6): how far
/// open, 0 to 1. The game makes this axis 0 to 1 over Z's range
/// (0x449e20), Z read as range − Z, with nothing below 0.2. (Bound to RZ
/// the game's axis is stuck at 1; here RZ reads like Z.)
fn throttle_axis(pad: &Gamepad, code: i32, rest: &Rest) -> Option<f32> {
    throttle_from(code, throttle(pad), |c| axis(pad, c, rest))
}

/// A stick's own axis by DirectInput's place (0 X to 5 RZ, 6 the
/// slider), the way round DirectInput gives it; read from its rest when
/// given the rests (not for a throttle lever, which rests at an end).
fn raw_axis(pad: &Gamepad, i: usize, rest: Option<&Rest>) -> Option<f32> {
    let (code, data) = pad
        .state()
        .axes()
        .find(|(code, _)| raw_axis_place(code.into_u32()) == Some(i))?;
    // gilrs turns the axes it takes for Y round so that up is positive;
    // DirectInput (and the HID report) has down positive.
    let flipped = [Axis::LeftStickY, Axis::RightStickY]
        .into_iter()
        .any(|a| pad.axis_code(a) == Some(code));
    let v = match rest {
        Some(rest) => from_rest(pad, code.into_u32(), data.value(), rest),
        None => data.value(),
    };
    Some(if flipped { -v } else { v })
}

/// The DirectInput button number of a stick's native button code.
fn raw_button(code: u32) -> Option<usize> {
    let (kind, n) = (code >> 16, (code & 0xffff) as usize);
    if cfg!(target_os = "macos") {
        // HID: the button page, usages from 1.
        (kind == 0x09 && n >= 1).then(|| n - 1)
    } else if cfg!(target_os = "linux") {
        // evdev: BTN_JOYSTICK on, then the pad block, then BTN_TRIGGER_HAPPY.
        match (kind, n) {
            (1, 0x120..=0x12f) => Some(n - 0x120),
            (1, 0x130..=0x13f) => Some(n - 0x130),
            (1, 0x2c0..=0x2e7) => Some(n - 0x2c0 + 16),
            _ => None,
        }
    } else {
        // Windows.Gaming.Input: kind 0 buttons, by index.
        (kind == 0).then_some(n)
    }
}

/// DirectInput's place (0 X to 5 RZ, 6 a slider or throttle) of a
/// stick's native axis code.
fn raw_axis_place(code: u32) -> Option<usize> {
    let (kind, n) = (code >> 16, code & 0xffff);
    if cfg!(target_os = "macos") {
        match (kind, n) {
            // Generic desktop X, Y, Z, Rx, Ry, Rz, then the slider and dial.
            (0x01, 0x30..=0x35) => Some((n - 0x30) as usize),
            (0x01, 0x36 | 0x37) => Some(6),
            // Simulation controls: the throttle.
            (0x02, 0xbb) => Some(6),
            _ => None,
        }
    } else if cfg!(target_os = "linux") {
        // evdev ABS_X to ABS_RZ, then ABS_THROTTLE.
        match (kind, n) {
            (3, 0..=5) => Some(n as usize),
            (3, 6) => Some(6),
            _ => None,
        }
    } else {
        // Windows.Gaming.Input: kind 1 axes, by index.
        match (kind, n) {
            (1, 0..=5) => Some(n as usize),
            (1, 6) => Some(6),
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn native_codes() {
        if cfg!(target_os = "linux") {
            assert_eq!(raw_button((1 << 16) | 0x120), Some(0));
            assert_eq!(raw_button((1 << 16) | 0x12b), Some(11));
            assert_eq!(raw_axis_place((3 << 16) | 2), Some(2));
            assert_eq!(raw_axis_place((3 << 16) | 0x10), None);
        }
    }
}
