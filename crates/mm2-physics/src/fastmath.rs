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

/// The f32 square root of `x` (in [0.25, 4)), correctly rounded, at
/// compile time.
const fn const_sqrt(x: f32) -> f32 {
    let x = x as f64;
    let mut lo = 0.0f64;
    let mut hi = 2.0f64;
    let mut i = 0;
    while i < 80 {
        let mid = (lo + hi) * 0.5;
        if mid * mid <= x {
            lo = mid;
        } else {
            hi = mid;
        }
        i += 1;
    }
    lo as f32
}

/// The reciprocal root's 128 seeds (the game's table at 0x5daf5c): the
/// top 7 mantissa bits of 1/sqrt over [0.5, 2), rounded, entry 0x40 0xff.
const INV_TABLE: [u8; 128] = {
    let mut t = [0u8; 128];
    let mut i = 0;
    while i < 0x80 {
        let x = f32::from_bits(((i as u32) | 0x1f80) << 17);
        let r = 1.0f32 / const_sqrt(x);
        t[i] = ((r.to_bits() + 0x2000) >> 15) as u8;
        i += 1;
    }
    t[0x40] = 0xff;
    t
};

/// The game's reciprocal square root (FastInvSqrt): a table seed and two
/// Newton steps, `0.5 y (3 - x y y)`, each in floats. Within a last bit or
/// two of `1 / sqrt(x)`, but those bits are the game's.
pub fn fast_inv_sqrt(x: f32) -> f32 {
    let bits = x.to_bits();
    let e = (bits >> 23) as u8 as u32;
    let mut y = f32::from_bits(
        (0x5f00_0000u32.wrapping_sub(e << 22) & 0xff80_0000) | ((INV_TABLE[((bits >> 17) & 0x7f) as usize] as u32) << 15),
    );
    // As the game orders it: ((3 - (y y) x) y) 0.5.
    y = (3.0 - y * y * x) * y * 0.5;
    (3.0 - y * y * x) * y * 0.5
}

/// `v` made unit length as the game does it (its ContactNormalized and
/// the like): a unit vector comes back as it is, else `v` times
/// [`fast_inv_sqrt`] of `z z + (x x + y y)`.
pub fn fast_normalize(v: glam::Vec3) -> glam::Vec3 {
    let s = v.z * v.z + (v.x * v.x + v.y * v.y);
    if s == 1.0 {
        return v;
    }
    let k = fast_inv_sqrt(s);
    glam::Vec3::new(k * v.x, k * v.y, k * v.z)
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
    fn inverse_root_is_close() {
        for &x in &[0.3f32, 1.0, 2.0, 3.7, 1e-3, 123.4, 4.0e5] {
            let a = fast_inv_sqrt(x);
            let b = 1.0 / x.sqrt();
            assert!((a - b).abs() <= b * 4e-7, "{x}: {a} vs {b}");
        }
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
