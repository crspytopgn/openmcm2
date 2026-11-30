//! The Physics Studio's changes to the player's bike (an extra, not the
//! game's): each a factor on one of the original's numbers.
//!
//! Every factor is 1 unless the player changes it, and each is put on its
//! number as `number * factor`, which in floating point gives back the very
//! same number for a factor of 1. So with [`Tune::ORIGINAL`] the bike steps
//! bit for bit as the original does.

/// Factors on the original's numbers, 1 for the original's own.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Tune {
    /// Gravity's pull on bike and rider.
    pub gravity: f32,
    /// The engine's push at the rear tyre.
    pub power: f32,
    /// Bike and rider's weight (their mass and their pull down together).
    pub weight: f32,
    /// The tyres' grip on every surface (the terrain's friction).
    pub grip: f32,
    /// The brakes' strength.
    pub brakes: f32,
    /// The air's drag on the bike.
    pub drag: f32,
    /// The springs' stiffness, front and rear.
    pub springs: f32,
    /// The shocks' damping.
    pub damping: f32,
    /// How fast leaning forward and back flips the bike in the air.
    pub flip: f32,
    /// How fast steering turns the bike in the air.
    pub twist: f32,
    /// How big a hit the rider takes before crashing.
    pub toughness: f32,
}

impl Tune {
    /// The original's physics.
    pub const ORIGINAL: Tune = Tune {
        gravity: 1.0,
        power: 1.0,
        weight: 1.0,
        grip: 1.0,
        brakes: 1.0,
        drag: 1.0,
        springs: 1.0,
        damping: 1.0,
        flip: 1.0,
        twist: 1.0,
        toughness: 1.0,
    };

    /// Whether this is the original's physics.
    pub fn is_original(&self) -> bool {
        *self == Tune::ORIGINAL
    }

    /// From the eleven factors in the order of the fields.
    pub fn from_factors(f: [f32; 11]) -> Tune {
        Tune {
            gravity: f[0],
            power: f[1],
            weight: f[2],
            grip: f[3],
            brakes: f[4],
            drag: f[5],
            springs: f[6],
            damping: f[7],
            flip: f[8],
            twist: f[9],
            toughness: f[10],
        }
    }
}

impl Default for Tune {
    fn default() -> Self {
        Tune::ORIGINAL
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_factor_of_one_changes_no_number() {
        // The promise the original physics rests on.
        for x in [0.0_f32, -0.0, 1e-30, 0.02, 32.2, 255.0, -1700.0, 3.4e38, f32::MIN_POSITIVE] {
            assert_eq!((x * 1.0).to_bits(), x.to_bits());
        }
        assert!(Tune::default().is_original());
        assert!(Tune::from_factors([1.0; 11]).is_original());
    }
}
