//! The fork's own control bindings, on top of the game's `control.ctl`:
//! an action's binding when the game's map can't hold it (one side of a
//! stick for a button's action, a trigger), a second binding for each of the game's riding actions (any key, pad
//! button, one direction of a stick or a trigger, whichever device the
//! game's map is on), and bindings for the race keys the game fixed
//! (the camera views, the quick get-up, restarting and so on), which the
//! Controls page can now change.
//!
//! They are kept in `binds.ini` in the profile's folder, beside the
//! game's `control.ctl`, so a profile's file stays as the game wrote it:
//!
//! ```text
//! [Main]
//! Action6=axis:-11-
//! [Second]
//! Action4=button:0
//! [Race]
//! ChangeView=key:2e,key:4c,button:10
//! ```
//!
//! A race key with no line keeps its factory keys; a line with nothing
//! after `=` leaves it unbound.

use crate::profile::ACTIONS;
use std::fmt::Write as _;

/// One input: a key (its scan code, as `control.ctl` has them), a pad
/// button (DirectInput's number, as [`crate::pad`] gives them), one side
/// of a stick's axis (its code, −3 X and so on, and −1 or +1), or a
/// pad's trigger.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Bind {
    Key(u32),
    Button(i32),
    Axis(i32, i8),
    Trigger(Trigger),
}

/// A pad's trigger, the left or the right (as [`crate::pad`]'s, which
/// isn't there in a build without pads).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Trigger {
    Left,
    Right,
}

/// The six axis codes, X to RZ (as [`crate::pad`] has them).
const AXES: [i32; 6] = [-3, -5, -7, -9, -11, -13];

/// The D-pad's buttons (as [`crate::pad`] numbers them).
const DPAD_UP: i32 = 10;
const DPAD_DOWN: i32 = 11;
const DPAD_RIGHT: i32 = 13;

impl Bind {
    /// As `binds.ini` writes it.
    pub fn text(self) -> String {
        match self {
            Bind::Key(c) => format!("key:{c:x}"),
            Bind::Button(b) => format!("button:{b}"),
            Bind::Axis(c, s) => format!("axis:{c}{}", if s < 0 { '-' } else { '+' }),
            Bind::Trigger(Trigger::Left) => "trigger:L".to_string(),
            Bind::Trigger(Trigger::Right) => "trigger:R".to_string(),
        }
    }

    pub fn parse(s: &str) -> Option<Bind> {
        let (kind, v) = s.trim().split_once(':')?;
        let v = v.trim();
        Some(match kind.trim().to_ascii_lowercase().as_str() {
            "key" => Bind::Key(u32::from_str_radix(v.trim_start_matches("0x"), 16).ok().filter(|&c| c > 0 && c < 0x100)?),
            "button" => Bind::Button(v.parse().ok().filter(|b| (0..32).contains(b))?),
            "axis" => {
                let side = match v.chars().last()? {
                    '-' => -1,
                    '+' => 1,
                    _ => return None,
                };
                let code: i32 = v[..v.len() - 1].parse().ok()?;
                AXES.contains(&code).then_some(Bind::Axis(code, side))?
            }
            "trigger" => match v.to_ascii_uppercase().as_str() {
                "L" => Bind::Trigger(Trigger::Left),
                "R" => Bind::Trigger(Trigger::Right),
                _ => return None,
            },
            _ => return None,
        })
    }

    /// The game's way of naming an input on the controls page: `kind` 0 a
    /// key, 2 a joystick (see [`crate::screens::keys::input_name`]).
    pub fn game_input(self) -> Option<(i32, i32)> {
        match self {
            Bind::Key(c) => Some((0, c as i32)),
            Bind::Button(b) => Some((2, b)),
            _ => None,
        }
    }

    /// Its name on the controls page.
    pub fn name(self, lang: impl Fn(u32) -> String) -> String {
        match self {
            Bind::Key(c) => crate::screens::keys::input_name(0, c as i32, lang),
            Bind::Button(b) => crate::screens::keys::input_name(2, b, lang),
            Bind::Axis(c, s) => {
                let axis = crate::screens::keys::input_name(2, c, lang);
                // Y grows towards the rider: its minus side is up.
                let side = match (c, s < 0) {
                    (-5 | -11, true) => "Up",
                    (-5 | -11, false) => "Down",
                    (_, true) => "Left",
                    (_, false) => "Right",
                };
                format!("{axis} {side}")
            }
            Bind::Trigger(Trigger::Left) => "Left Trigger".to_string(),
            Bind::Trigger(Trigger::Right) => "Right Trigger".to_string(),
        }
    }
}

/// The race keys the game (or the fork) fixed, now bindable.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Extra {
    ChangeView,
    HelmetCam,
    QuickGetUp,
    Restart,
    WatchPrevious,
    WatchNext,
    Vehicle,
    PhotoMode,
}

impl Extra {
    pub const ALL: [Extra; 8] = [
        Extra::ChangeView,
        Extra::HelmetCam,
        Extra::QuickGetUp,
        Extra::Restart,
        Extra::WatchPrevious,
        Extra::WatchNext,
        Extra::Vehicle,
        Extra::PhotoMode,
    ];

    /// Its name in `binds.ini`.
    pub fn key(self) -> &'static str {
        match self {
            Extra::ChangeView => "ChangeView",
            Extra::HelmetCam => "HelmetCam",
            Extra::QuickGetUp => "QuickGetUp",
            Extra::Restart => "Restart",
            Extra::WatchPrevious => "WatchPrevious",
            Extra::WatchNext => "WatchNext",
            Extra::Vehicle => "Vehicle",
            Extra::PhotoMode => "PhotoMode",
        }
    }

    /// Its name on the controls page.
    pub fn label(self) -> &'static str {
        match self {
            Extra::ChangeView => "Change View",
            Extra::HelmetCam => "Helmet Cam",
            Extra::QuickGetUp => "Quick Get-Up",
            Extra::Restart => "Restart Race",
            Extra::WatchPrevious => "Watch Previous Rider",
            Extra::WatchNext => "Watch Next Rider",
            Extra::Vehicle => "Enter/Leave Vehicle",
            Extra::PhotoMode => "Photo Mode",
        }
    }

    /// The keys and pad buttons it had before it could be changed.
    pub fn factory(self) -> Vec<Bind> {
        match self {
            // C, Numpad 5; the D-pad's up.
            Extra::ChangeView => vec![Bind::Key(0x2e), Bind::Key(0x4c), Bind::Button(DPAD_UP)],
            // F1; the D-pad's right.
            Extra::HelmetCam => vec![Bind::Key(0x3b), Bind::Button(DPAD_RIGHT)],
            // G; Back.
            Extra::QuickGetUp => vec![Bind::Key(0x22), Bind::Button(6)],
            // R.
            Extra::Restart => vec![Bind::Key(0x13)],
            // [ and Page Up, ] and Page Down.
            Extra::WatchPrevious => vec![Bind::Key(0x1a), Bind::Key(0xc9)],
            Extra::WatchNext => vec![Bind::Key(0x1b), Bind::Key(0xd1)],
            // V; the D-pad's down.
            Extra::Vehicle => vec![Bind::Key(0x2f), Bind::Button(DPAD_DOWN)],
            // F.
            Extra::PhotoMode => vec![Bind::Key(0x21)],
        }
    }
}

/// The most inputs one race key holds.
pub const EXTRA_MOST: usize = 4;

/// A profile's own bindings.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Binds {
    /// An action's binding in place of the game's map's, when that can't
    /// hold it.
    pub main: [Option<Bind>; ACTIONS],
    /// A second binding for each of the game's actions.
    pub second: [Option<Bind>; ACTIONS],
    /// The race keys changed from the factory's, in [`Extra::ALL`]'s
    /// order; none keeps the factory's.
    pub extra: [Option<Vec<Bind>>; Extra::ALL.len()],
}

impl Binds {
    pub fn parse(text: &str) -> Binds {
        let mut b = Binds::default();
        let mut section = String::new();
        for line in text.lines() {
            let line = line.trim();
            if let Some(s) = line.strip_prefix('[').and_then(|l| l.strip_suffix(']')) {
                section = s.trim().to_ascii_lowercase();
                continue;
            }
            let Some((k, v)) = line.split_once('=') else {
                continue;
            };
            let k = k.trim();
            match section.as_str() {
                "main" | "second" => {
                    let a = k.strip_prefix("Action").and_then(|n| n.parse::<usize>().ok());
                    let list = if section == "main" { &mut b.main } else { &mut b.second };
                    if let Some(slot) = a.and_then(|a| list.get_mut(a)) {
                        *slot = Bind::parse(v);
                    }
                }
                "race" => {
                    if let Some(i) = Extra::ALL.iter().position(|e| e.key().eq_ignore_ascii_case(k)) {
                        let mut list: Vec<Bind> = Vec::new();
                        for b in v.split(',').filter_map(Bind::parse) {
                            if !list.contains(&b) && list.len() < EXTRA_MOST {
                                list.push(b);
                            }
                        }
                        b.extra[i] = Some(list);
                    }
                }
                _ => {}
            }
        }
        b
    }

    pub fn text(&self) -> String {
        let mut out = String::new();
        for (name, list) in [("Main", &self.main), ("Second", &self.second)] {
            let _ = write!(out, "[{name}]\r\n");
            for (a, s) in list.iter().enumerate() {
                if let Some(s) = s {
                    let _ = write!(out, "Action{a}={}\r\n", s.text());
                }
            }
            out.push_str("\r\n");
        }
        out.push_str("[Race]\r\n");
        for (e, list) in Extra::ALL.iter().zip(&self.extra) {
            if let Some(list) = list {
                let v: Vec<String> = list.iter().map(|b| b.text()).collect();
                let _ = write!(out, "{}={}\r\n", e.key(), v.join(","));
            }
        }
        out
    }

    /// Whether nothing differs from the factory.
    pub fn is_factory(&self) -> bool {
        *self == Binds::default()
    }

    /// The inputs a race key answers to.
    pub fn extra(&self, e: Extra) -> Vec<Bind> {
        let i = Extra::ALL.iter().position(|&x| x == e).unwrap_or(0);
        self.extra[i].clone().unwrap_or_else(|| e.factory())
    }

    /// Sets a race key's inputs.
    pub fn set_extra(&mut self, e: Extra, list: Vec<Bind>) {
        let i = Extra::ALL.iter().position(|&x| x == e).unwrap_or(0);
        self.extra[i] = if list == e.factory() { None } else { Some(list) };
    }

    /// The race key a key or button press is bound to, if any.
    pub fn extra_for(&self, input: Bind) -> Option<Extra> {
        Extra::ALL.into_iter().find(|&e| self.extra(e).contains(&input))
    }

    /// Takes `input` off every race key and second binding (so it does
    /// one thing), except `keep`.
    pub fn unbind(&mut self, input: Bind, keep: Option<Slot>) {
        for a in 0..ACTIONS {
            if self.main[a] == Some(input) && keep != Some(Slot::Main(a)) {
                self.main[a] = None;
            }
            if self.second[a] == Some(input) && keep != Some(Slot::Second(a)) {
                self.second[a] = None;
            }
        }
        for e in Extra::ALL {
            if keep == Some(Slot::Extra(e)) {
                continue;
            }
            let list = self.extra(e);
            if list.contains(&input) {
                self.set_extra(e, list.into_iter().filter(|&b| b != input).collect());
            }
        }
    }
}

/// A place on the controls page a binding can go.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Slot {
    /// An action's own binding, in place of the game's map's.
    Main(usize),
    /// An action's second binding.
    Second(usize),
    /// A race key.
    Extra(Extra),
}

/// Whether a bind is held now, from the keys down (scan codes) and the
/// pads.
#[cfg(feature = "pads")]
pub fn held(bind: Bind, keys: &dyn Fn(u32) -> bool, pads: Option<&crate::pad::Pads>) -> bool {
    match bind {
        Bind::Key(c) => keys(c),
        Bind::Button(b) => pads.is_some_and(|p| p.button(b)),
        Bind::Axis(c, s) => pads
            .and_then(|p| p.axis(c))
            .is_some_and(|v| v * s as f32 > crate::pad::PUSHED),
        Bind::Trigger(t) => pads.is_some_and(|p| {
            let t = match t {
                Trigger::Left => crate::pad::Trigger::Left,
                Trigger::Right => crate::pad::Trigger::Right,
            };
            p.trigger(t) > crate::pad::THROTTLE_ON
        }),
    }
}

#[cfg(not(feature = "pads"))]
pub fn held(bind: Bind, keys: &dyn Fn(u32) -> bool, _pads: Option<&()>) -> bool {
    matches!(bind, Bind::Key(c) if keys(c))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn binds_go_to_text_and_back() {
        for b in [
            Bind::Key(0x2c),
            Bind::Key(0xc8),
            Bind::Button(0),
            Bind::Button(13),
            Bind::Axis(-3, -1),
            Bind::Axis(-11, 1),
            Bind::Trigger(Trigger::Left),
            Bind::Trigger(Trigger::Right),
        ] {
            assert_eq!(Bind::parse(&b.text()), Some(b), "{}", b.text());
        }
        assert_eq!(Bind::parse("axis:-4+"), None);
        assert_eq!(Bind::parse("button:40"), None);
        assert_eq!(Bind::parse("nonsense"), None);
    }

    #[test]
    fn a_file_goes_to_text_and_back() {
        let mut b = Binds::default();
        b.second[4] = Some(Bind::Trigger(Trigger::Right));
        b.main[6] = Some(Bind::Axis(-11, -1));
        b.second[0] = Some(Bind::Key(0x1e));
        b.set_extra(Extra::QuickGetUp, vec![Bind::Key(0x39), Bind::Button(3)]);
        b.set_extra(Extra::Restart, vec![]);
        let back = Binds::parse(&b.text());
        assert_eq!(back, b);
        assert_eq!(back.extra(Extra::Restart), vec![]);
        assert_eq!(back.extra(Extra::ChangeView), Extra::ChangeView.factory());
    }

    #[test]
    fn factory_race_keys_are_found_and_can_be_moved() {
        let mut b = Binds::default();
        assert!(b.is_factory());
        assert_eq!(b.extra_for(Bind::Key(0x22)), Some(Extra::QuickGetUp));
        assert_eq!(b.extra_for(Bind::Button(6)), Some(Extra::QuickGetUp));
        assert_eq!(b.extra_for(Bind::Key(0x2c)), None);
        // G moved to the second steer-left binding: no longer a get-up.
        b.second[0] = Some(Bind::Key(0x22));
        b.unbind(Bind::Key(0x22), Some(Slot::Second(0)));
        assert_eq!(b.second[0], Some(Bind::Key(0x22)));
        assert_eq!(b.extra_for(Bind::Key(0x22)), None);
        assert_eq!(b.extra(Extra::QuickGetUp), vec![Bind::Button(6)]);
        // Setting the factory list back forgets the change.
        b.set_extra(Extra::QuickGetUp, Extra::QuickGetUp.factory());
        b.second[0] = None;
        assert!(b.is_factory());
    }
}
