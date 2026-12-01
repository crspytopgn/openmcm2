//! The game's table square root (0x460b50): the exponent halved and the
//! top seven mantissa bits of the true root looked up from the top eight
//! of the argument's, the rest cut off. It reads up to 0.8% low, and the
//! physics uses it for lengths, the shocks' damping and the bars' lock,
//! so the bike only turns and settles like the original with it.

const fn root_bits(bits: u32) -> u32 {
    // f32 square root of a value in [1, 4), by bisection on the bits so
    // the table can be built at compile time; exact to the last bit,
    // which is more than the seven kept.
    let x = f32::from_bits(bits) as f64;
    let mut lo = 1.0f64;
    let mut hi = 2.0f64;
    let mut i = 0;
    while i < 60 {
        let mid = (lo + hi) * 0.5;
        if mid * mid <= x {
            lo = mid;
        } else {
            hi = mid;
        }
        i += 1;
    }
    (lo as f32).to_bits()
}

const TABLE: [u32; 256] = {
    let mut t = [0u32; 256];
    let mut i = 0;
    while i < 0x80 {
        t[i] = root_bits(((i as u32) | 0x3f80) << 16) & 0x7f_0000;
        t[i + 0x80] = root_bits(((i as u32) | 0x4000) << 16) & 0x7f_0000;
        i += 1;
    }
    t
};

/// The game's square root: 0 for 0, otherwise up to 0.8% under the true
/// root (positive arguments only, as the game only passes those).
pub fn fast_sqrt(x: f32) -> f32 {
    if x == 0.0 {
        return 0.0;
    }
    let bits = x.to_bits();
    let mut exponent = ((bits >> 23) as i32 - 0x7f) as i16;
    let mut mantissa = bits & 0x7f_ffff;
    if exponent & 1 != 0 {
        mantissa |= 0x80_0000;
    }
    exponent >>= 1;
    f32::from_bits(TABLE[(mantissa >> 16) as usize] | (((exponent as i32 + 0x7f) as u32) << 23))
}

/// `|v|` as the game takes it: 1 when the squared length is exactly 1.
pub fn fast_length(v: glam::Vec3) -> f32 {
    let s = v.length_squared();
    if s == 1.0 { 1.0 } else { fast_sqrt(s) }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn matches_the_game() {
        // Seen in the original, frame by frame: the rear shock's
        // speed comes out in 1/128 steps.
        assert_eq!(fast_sqrt(4.0), 2.0);
        assert_eq!(fast_sqrt(1.0), 1.0);
        let r = fast_sqrt(1.32);
        assert!(r <= 1.32f32.sqrt() && r > 1.32f32.sqrt() * 0.99);
        assert_eq!((r * 128.0).fract(), 0.0);
        assert_eq!(fast_sqrt(0.25), 0.5);
        assert!((fast_sqrt(0.5) - 0.5f32.sqrt()).abs() < 0.01);
    }

    #[test]
    fn table_is_the_f32_root() {
        for i in 0..0x80u32 {
            let a = f32::from_bits((i | 0x3f80) << 16).sqrt().to_bits() & 0x7f_0000;
            let b = f32::from_bits((i | 0x4000) << 16).sqrt().to_bits() & 0x7f_0000;
            assert_eq!((TABLE[i as usize], TABLE[i as usize + 0x80]), (a, b));
        }
    }
}
