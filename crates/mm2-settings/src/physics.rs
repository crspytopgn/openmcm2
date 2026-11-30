//! The Physics Studio (an extra, not the game's): the player's bike with
//! some of the original's numbers changed, each as a % of the original's
//! own, kept as a share code (`PHYS-...`) so a setup can be passed round.
//!
//! Off, or with every knob at 100%, the bike rides exactly as the original.
//! Changed, laps and records don't count and network races ride the
//! original physics for everyone.

use crate::code;

/// The share code kind of a physics setup.
pub const KIND: &str = "PHYS";

/// The step of every knob, %: what one byte of a code stands for.
pub const STEP: u32 = 5;

/// One of the Studio's knobs.
pub struct Knob {
    pub key: &'static str,
    pub label: &'static str,
    /// What it does, for a hover.
    pub about: &'static str,
    /// Its range, %.
    pub min: u32,
    pub max: u32,
}

/// The knobs, in the order of a code's bytes (and of
/// `mm2_physics::Tune`'s fields).
pub const KNOBS: [Knob; 11] = [
    Knob { key: "gravity", label: "Gravity", about: "How hard bike and rider are pulled down. Lower flies further and lands softer.", min: 20, max: 200 },
    Knob { key: "power", label: "Engine power", about: "How hard the engine pulls.", min: 25, max: 300 },
    Knob { key: "weight", label: "Weight", about: "How heavy bike and rider are. Heavier is slower to speed up, turn and stop.", min: 50, max: 200 },
    Knob { key: "grip", label: "Grip", about: "How well the tyres hold on every surface, for turning and braking.", min: 25, max: 300 },
    Knob { key: "brakes", label: "Brakes", about: "How hard the brakes stop you.", min: 25, max: 300 },
    Knob { key: "drag", label: "Air drag", about: "How much the air slows you. Lower goes faster at the top end.", min: 0, max: 300 },
    Knob { key: "springs", label: "Springs", about: "How stiff the suspension is. Softer soaks up landings; stiffer bounces.", min: 25, max: 300 },
    Knob { key: "damping", label: "Damping", about: "How fast the suspension settles. Low keeps it bouncing.", min: 25, max: 300 },
    Knob { key: "flip", label: "Air flip", about: "How fast leaning forward and back turns the bike over in the air.", min: 0, max: 300 },
    Knob { key: "twist", label: "Air turn", about: "How fast steering turns the bike in the air.", min: 0, max: 300 },
    Knob { key: "toughness", label: "Toughness", about: "How big a hit you take before you crash.", min: 50, max: 500 },
];

/// A setup: each knob, %, 100 the original.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Setup(pub [u32; 11]);

impl Default for Setup {
    fn default() -> Self {
        Setup::ORIGINAL
    }
}

/// A ready-made setup.
pub struct Preset {
    pub name: &'static str,
    pub about: &'static str,
    pub setup: Setup,
}

const fn with(changes: &[(usize, u32)]) -> Setup {
    let mut v = [100; 11];
    let mut i = 0;
    while i < changes.len() {
        v[changes[i].0] = changes[i].1;
        i += 1;
    }
    Setup(v)
}

// The knobs' places, for the presets.
const GRAVITY: usize = 0;
const POWER: usize = 1;
const WEIGHT: usize = 2;
const GRIP: usize = 3;
const BRAKES: usize = 4;
const DRAG: usize = 5;
const SPRINGS: usize = 6;
const DAMPING: usize = 7;
const FLIP: usize = 8;
const TWIST: usize = 9;
const TOUGHNESS: usize = 10;

pub const PRESETS: [Preset; 10] = [
    Preset { name: "Original", about: "The original game's physics.", setup: Setup::ORIGINAL },
    Preset { name: "Arcade", about: "More power and grip, quicker in the air, harder to crash.", setup: with(&[(POWER, 130), (GRIP, 150), (BRAKES, 130), (FLIP, 150), (TWIST, 150), (TOUGHNESS, 200)]) },
    Preset { name: "Moon", about: "A fifth of the gravity and thin air. Huge, slow jumps.", setup: with(&[(GRAVITY, 20), (DRAG, 50), (TOUGHNESS, 300)]) },
    Preset { name: "Floaty", about: "Gravity at 60%: longer, softer jumps.", setup: with(&[(GRAVITY, 60), (TOUGHNESS, 150)]) },
    Preset { name: "Stunt", about: "Lighter gravity and fast air flips and turns for tricks.", setup: with(&[(GRAVITY, 75), (FLIP, 200), (TWIST, 200), (TOUGHNESS, 250)]) },
    Preset { name: "Monster", about: "A huge engine on a heavier bike.", setup: with(&[(POWER, 250), (WEIGHT, 120), (GRIP, 150)]) },
    Preset { name: "Ice", about: "Hardly any grip. Slide everywhere.", setup: with(&[(GRIP, 30), (BRAKES, 50)]) },
    Preset { name: "Pogo", about: "Stiff springs and little damping: bouncy.", setup: with(&[(SPRINGS, 250), (DAMPING, 40)]) },
    Preset { name: "Plush", about: "Soft, well-damped suspension.", setup: with(&[(SPRINGS, 70), (DAMPING, 130)]) },
    Preset { name: "Unbreakable", about: "The original's riding, but it takes a huge hit to crash.", setup: with(&[(TOUGHNESS, 500)]) },
];

impl Setup {
    pub const ORIGINAL: Setup = Setup([100; 11]);

    pub fn is_original(&self) -> bool {
        *self == Setup::ORIGINAL
    }

    /// Each knob kept in its range and on its step.
    pub fn clamped(self) -> Setup {
        let mut v = self.0;
        for (x, k) in v.iter_mut().zip(&KNOBS) {
            *x = ((*x + STEP / 2) / STEP * STEP).clamp(k.min, k.max);
        }
        Setup(v)
    }

    /// Each knob as a factor, 1.0 the original.
    pub fn factors(&self) -> [f32; 11] {
        self.0.map(|v| v as f32 / 100.0)
    }

    /// The preset this is, if it is one.
    pub fn preset(&self) -> Option<&'static Preset> {
        PRESETS.iter().find(|p| p.setup == *self)
    }

    /// The share code.
    pub fn code(&self) -> String {
        let bytes: Vec<u8> = self.clamped().0.iter().map(|v| (v / STEP) as u8).collect();
        code::encode(KIND, &bytes)
    }

    /// From a share code, if it is a physics one and reads.
    pub fn from_code(text: &str) -> Option<Setup> {
        let bytes = code::decode_kind(text, KIND)?;
        if bytes.len() != KNOBS.len() {
            return None;
        }
        let mut v = [100; 11];
        for (x, b) in v.iter_mut().zip(bytes) {
            *x = b as u32 * STEP;
        }
        Some(Setup(v).clamped())
    }

    /// From the settings' text: a share code, empty for the original.
    pub fn from_text(text: &str) -> Setup {
        Setup::from_code(text).unwrap_or_default()
    }

    /// For the settings: the share code, or empty for the original.
    pub fn text(&self) -> String {
        if self.is_original() { String::new() } else { self.code() }
    }

    /// The knobs changed from the original, for a short tag
    /// ("Gravity 50%, Grip 150%").
    pub fn summary(&self) -> String {
        KNOBS
            .iter()
            .zip(self.0)
            .filter(|(_, v)| *v != 100)
            .map(|(k, v)| format!("{} {v}%", k.label))
            .collect::<Vec<_>>()
            .join(", ")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn codes_go_round() {
        for p in &PRESETS {
            let c = p.setup.code();
            assert!(c.starts_with("PHYS-"), "{c}");
            assert_eq!(Setup::from_code(&c), Some(p.setup), "{}", p.name);
            assert_eq!(Setup::from_code(&c.to_lowercase().replace('-', " ")), Some(p.setup));
        }
    }

    #[test]
    fn codes_match_the_browser_page() {
        // web/settings.js makes these same codes (physicsCode).
        assert_eq!(PRESETS[2].setup.code(), "PHYS-0421-850M-2G51-850M-2GYB-2");
        assert_eq!(PRESETS[1].setup.code(), "PHYS-04A1-M50Y-38A1-850Y-3RM4-2");
    }

    #[test]
    fn presets_are_in_range_and_distinct() {
        for (i, p) in PRESETS.iter().enumerate() {
            assert_eq!(p.setup.clamped(), p.setup, "{}", p.name);
            for q in &PRESETS[i + 1..] {
                assert_ne!(p.setup, q.setup, "{} {}", p.name, q.name);
            }
        }
        assert!(PRESETS[0].setup.is_original());
    }

    #[test]
    fn original_is_empty_text_and_bad_codes_are_original() {
        assert_eq!(Setup::ORIGINAL.text(), "");
        assert!(Setup::from_text("").is_original());
        assert!(Setup::from_text("PHYS-ZZZZ").is_original());
        let moon = PRESETS[2].setup;
        let mut c = moon.code();
        c.pop();
        c.push(if c.ends_with('0') { '1' } else { '0' });
        // A changed letter fails the check (or reads as something else
        // only by a 1 in 256 chance, which this one isn't).
        assert_ne!(Setup::from_code(&c), Some(moon));
        assert_eq!(Setup::from_code(&code::encode("SPOT", &[20; 11])), None);
    }

    #[test]
    fn clamps_and_steps() {
        let s = Setup([0, 999, 101, 103, 100, 100, 100, 100, 100, 100, 100]).clamped();
        assert_eq!(&s.0[..4], &[20, 300, 100, 105]);
        assert_eq!(PRESETS[2].setup.summary(), "Gravity 20%, Air drag 50%, Toughness 300%");
    }
}
