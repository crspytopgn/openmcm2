//! The Physics Studio (an extra, not the game's): the player's bike rides
//! with the launcher's physics setup, in the races where it may. Network
//! races, replays and the trailer always ride the original physics, and a
//! race with it changed goes in no records and sends no laps.

use mm2_settings::physics::Setup;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{OnceLock, RwLock};

static ALLOWED: AtomicBool = AtomicBool::new(true);

/// Whether the Studio is on and its setup: the launcher's, until the
/// game's own Physics Studio box changes them.
fn now() -> &'static RwLock<(bool, Setup)> {
    static NOW: OnceLock<RwLock<(bool, Setup)>> = OnceLock::new();
    NOW.get_or_init(|| {
        let m = crate::tweaks::more();
        RwLock::new((m.physics_studio, m.physics))
    })
}

/// Whether the Studio is on, and its setup (kept while it is off).
pub fn current() -> (bool, Setup) {
    *now().read().unwrap()
}

/// Changes them from the next race, saved to `launcher.ini` for the
/// launcher and the next start too.
pub fn set(on: bool, setup: Setup) {
    *now().write().unwrap() = (on, setup);
    let mut s = mm2_settings::Settings::load();
    s.more.physics_studio = on;
    s.more.physics = setup;
    if let Err(e) = s.save() {
        eprintln!("physics studio: couldn't save {}: {e}", mm2_settings::Settings::path().display());
    }
}

/// Whether the next race may use the setup (not a network race, replay or
/// the trailer). Set before each race is made.
pub fn allow(yes: bool) {
    ALLOWED.store(yes, Ordering::Relaxed);
}

/// The setup the player's bike rides with in the race being made.
pub fn setup() -> Setup {
    match current() {
        (true, setup) if ALLOWED.load(Ordering::Relaxed) => setup,
        _ => Setup::ORIGINAL,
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
