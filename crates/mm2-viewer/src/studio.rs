//! The Physics Studio (an extra, not the game's): the player's bike rides
//! with the launcher's physics setup, in the races where it may. Network
//! races, replays and the trailer always ride the original physics, and a
//! race with it changed goes in no records and sends no laps.

use std::sync::atomic::{AtomicBool, Ordering};

static ALLOWED: AtomicBool = AtomicBool::new(true);

/// Whether the next race may use the setup (not a network race, replay or
/// the trailer). Set before each race is made.
pub fn allow(yes: bool) {
    ALLOWED.store(yes, Ordering::Relaxed);
}

/// The setup the player's bike rides with in the race being made.
pub fn setup() -> mm2_settings::physics::Setup {
    if ALLOWED.load(Ordering::Relaxed) {
        crate::tweaks::more().physics_setup()
    } else {
        mm2_settings::physics::Setup::ORIGINAL
    }
}

/// The player's bike's changes to the original physics.
pub fn tune() -> mm2_physics::Tune {
    mm2_physics::Tune::from_factors(setup().factors())
}

/// Whether the race being made rides anything but the original physics.
pub fn modified() -> bool {
    !setup().is_original()
}
