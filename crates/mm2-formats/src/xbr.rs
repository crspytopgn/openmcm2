//! Edge-aware pixel-art upscaling for the original game's menu art: a CPU
//! port of Hyllian's xBR-lv2 filter (the libretro `xbr-lv2-standalone`
//! shader, corner rule C, with its anti-aliased blending). It finds the
//! edges between flat areas of colour and rounds off their stair steps,
//! keeping the rest of the picture as it was. Every output pixel is the
//! source pixel or a blend of it with a neighbour, so no new colour (and no
//! detail that wasn't there) is made up.
//!
//! Run once as an image loads, so it costs nothing while drawing. Alpha
//! counts as a colour channel: a clear pixel never matches an opaque one,
//! so keyed edges are rounded off too, and clear pixels keep the art's own
//! colour under them (see `hires::key_rgba_for_drawing`), never magenta.
//!
//! The filter is:
//!
//! ```text
//! Hyllian's xBR-lv2 Shader
//!
//! Copyright (C) 2011-2022 Hyllian - sergiogdb@gmail.com
//!
//! Permission is hereby granted, free of charge, to any person obtaining a
//! copy of this software and associated documentation files (the
//! "Software"), to deal in the Software without restriction, including
//! without limitation the rights to use, copy, modify, merge, publish,
//! distribute, sublicense, and/or sell copies of the Software, and to permit
//! persons to whom the Software is furnished to do so, subject to the
//! following conditions:
//!
//! The above copyright notice and this permission notice shall be included in
//! all copies or substantial portions of the Software.
//!
//! THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
//! IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
//! FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL
//! THE AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
//! LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING
//! FROM, OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER
//! DEALINGS IN THE SOFTWARE.
//!
//! Incorporates some of the ideas from SABR shader. Thanks to Joshua Street.
//! ```

/// Two colours closer than this count as the same (the shader's
/// `XBR_EQ_THRESHOLD` default).
const EQ_THRESHOLD: f32 = 0.32;
/// The shader's `XBR_LV2_COEFFICIENT` default, plus 2.
const LV2_CF: f32 = 0.30 + 2.0;
/// Luma weights for the colour distance (BT.2020, as the shader).
const Y: [f32; 3] = [0.2627, 0.6780, 0.0593];

type Px = [f32; 4];

fn dist(a: &Px, b: &Px) -> f32 {
    (a[0] - b[0]).abs() * Y[0]
        + (a[1] - b[1]).abs() * Y[1]
        + (a[2] - b[2]).abs() * Y[2]
        + (a[3] - b[3]).abs()
}

fn mix(a: &Px, b: &Px, t: f32) -> Px {
    [
        a[0] + (b[0] - a[0]) * t,
        a[1] + (b[1] - a[1]) * t,
        a[2] + (b[2] - a[2]) * t,
        a[3] + (b[3] - a[3]) * t,
    ]
}

fn sat(v: f32) -> f32 {
    v.clamp(0.0, 1.0)
}

/// What the filter decides once per source pixel, for each of its four
/// corners (rotations).
struct Rules {
    edri: [bool; 4],
    edr: [bool; 4],
    edr_l: [bool; 4],
    edr_u: [bool; 4],
    px: [bool; 4],
}

/// Scales a top-down RGBA8 image up `scale` times (2 to 8) with xBR-lv2.
pub fn upscale(rgba: &[u8], width: usize, height: usize, scale: usize) -> Vec<u8> {
    let scale = scale.clamp(1, 8);
    let (ow, oh) = (width * scale, height * scale);
    let mut out = vec![0u8; ow * oh * 4];
    if width == 0 || height == 0 || scale == 1 {
        out.copy_from_slice(rgba);
        return out;
    }
    // The image with two pixels of its edge repeated all round, so every
    // pixel has the neighbours the filter looks at.
    let (pw, ph) = (width + 4, height + 4);
    let mut raw = vec![[0u8; 4]; pw * ph];
    for y in 0..ph {
        let sy = y.saturating_sub(2).min(height - 1);
        for x in 0..pw {
            let sx = x.saturating_sub(2).min(width - 1);
            let i = (sy * width + sx) * 4;
            raw[y * pw + x] = [rgba[i], rgba[i + 1], rgba[i + 2], rgba[i + 3]];
        }
    }
    let fl: Vec<Px> = raw.iter().map(|p| p.map(|c| c as f32 / 255.0)).collect();
    // The distances to the next pixel right, down, down-right and
    // up-right, which most of the filter's comparisons are.
    let pd = |i: usize, j: usize| {
        if j < fl.len() {
            dist(&fl[i], &fl[j])
        } else {
            0.0
        }
    };
    let dh: Vec<f32> = (0..fl.len()).map(|i| pd(i, i + 1)).collect();
    let dv: Vec<f32> = (0..fl.len()).map(|i| pd(i, i + pw)).collect();
    let dd: Vec<f32> = (0..fl.len()).map(|i| pd(i, i + pw + 1)).collect();
    let da: Vec<f32> = (0..fl.len())
        .map(|i| if i >= pw { pd(i, i + 1 - pw) } else { 0.0 })
        .collect();
    // The distance between padded pixels `i` and `j`.
    let dist_at = |i: usize, j: usize| -> f32 {
        let (lo, hi) = if i < j { (i, j) } else { (j, i) };
        match hi - lo {
            1 => dh[lo],
            o if o == pw => dv[lo],
            o if o == pw + 1 => dd[lo],
            o if o == pw - 1 => da[hi],
            _ => dist(&fl[i], &fl[j]),
        }
    };
    let eq_at = |i: usize, j: usize| dist_at(i, j) <= EQ_THRESHOLD;

    // The anti-aliasing width, one output pixel each side of the edge.
    let aa = 2.0 / scale as f32;
    let delta = [aa; 4];
    let delta_l = [0.5 * aa, aa, 0.5 * aa, aa];
    let delta_u = [aa, 0.5 * aa, aa, 0.5 * aa];
    const AO: [f32; 4] = [1.0, -1.0, -1.0, 1.0];
    const BO: [f32; 4] = [1.0, 1.0, -1.0, -1.0];
    const CO: [f32; 4] = [1.5, 0.5, -0.5, 0.5];
    const BX: [f32; 4] = [0.5, 2.0, -0.5, -2.0];
    const CX: [f32; 4] = [1.0, 1.0, -0.5, 0.0];
    const BY: [f32; 4] = [2.0, 0.5, -2.0, -0.5];
    const CY: [f32; 4] = [2.0, 0.0, -1.0, 0.5];
    const CI: f32 = 0.25;

    // How far each output pixel of a source pixel lies past each kind of
    // edge line (45° inner and outer, 30°, 60°), for each corner: the same
    // for every source pixel.
    let mut weights = vec![[[0.0f32; 4]; 4]; scale * scale];
    for sy in 0..scale {
        let fy = (sy as f32 + 0.5) / scale as f32;
        for sx in 0..scale {
            let fx = (sx as f32 + 0.5) / scale as f32;
            for k in 0..4 {
                let l = AO[k] * fy + BO[k] * fx;
                let ll = AO[k] * fy + BX[k] * fx;
                let lu = AO[k] * fy + BY[k] * fx;
                weights[sy * scale + sx][k] = [
                    sat(0.5 + (l - CO[k] - CI) / delta[k]),
                    sat(0.5 + (l - CO[k]) / delta[k]),
                    sat(0.5 + (ll - CX[k]) / delta_l[k]),
                    sat(0.5 + (lu - CY[k]) / delta_u[k]),
                ];
            }
        }
    }

    // One row of source pixels, into its `scale` rows of output.
    let row = |y: usize, out: &mut [u8]| {
        for x in 0..width {
            let base = (y + 2) * pw + x + 2;
            //    A1 B1 C1
            // A0  A  B  C C4
            // D0  D  E  F F4
            // G0  G  H  I I4
            //    G5 H5 I5
            let n = |dx: isize, dy: isize| (base as isize + dy * pw as isize + dx) as usize;
            let (a1, b1, c1) = (n(-1, -2), n(0, -2), n(1, -2));
            let (a0, a, b, c, c4) = (n(-2, -1), n(-1, -1), n(0, -1), n(1, -1), n(2, -1));
            let (d0, d, e, f, f4) = (n(-2, 0), n(-1, 0), n(0, 0), n(1, 0), n(2, 0));
            let (g0, g, h, i, i4) = (n(-2, 1), n(-1, 1), n(0, 1), n(1, 1), n(2, 1));
            let (g5, h5, i5) = (n(-1, 2), n(0, 2), n(1, 2));

            // The neighbourhood in each of the four rotations.
            let rb = [b, d, h, f];
            let rc = [c, a, g, i];
            let rd = [d, h, f, b];
            let rf = [f, b, d, h];
            let rg = [g, i, c, a];
            let rh = [h, f, b, d];
            let ri = [i, c, a, g];
            let ri4 = [i4, c1, a0, g5];
            let ri5 = [i5, c4, a1, g0];
            let rh5 = [h5, f4, b1, d0];
            let rf4 = [f4, b1, d0, h5];

            let p = |j: usize| &fl[j];
            let diff = |j: usize, k: usize| raw[j] != raw[k];
            let ep = p(e);

            // A flat area needs nothing: the pixel as it is.
            let flat = (0..4).all(|k| !diff(e, rf[k]) || !diff(e, rh[k]));
            if flat {
                for sy in 0..scale {
                    for sx in 0..scale {
                        let o = (sy * ow + x * scale + sx) * 4;
                        out[o..o + 4].copy_from_slice(&raw[e]);
                    }
                }
                continue;
            }

            let mut irlv0 = [false; 4];
            let mut irlv1 = [false; 4];
            let mut wd1 = [0.0; 4];
            let mut wd2 = [0.0; 4];
            let mut d_fg = [0.0; 4];
            let mut d_hc = [0.0; 4];
            let mut irlv2l = [false; 4];
            let mut irlv2u = [false; 4];
            let mut eq_ec = [false; 4];
            let mut eq_eg = [false; 4];
            let mut rules = Rules {
                edri: [false; 4],
                edr: [false; 4],
                edr_l: [false; 4],
                edr_u: [false; 4],
                px: [false; 4],
            };
            for k in 0..4 {
                let (kb, kc, kd, kf, kg, kh, ki) =
                    (rb[k], rc[k], rd[k], rf[k], rg[k], rh[k], ri[k]);
                let (ki4, ki5, kh5, kf4) = (ri4[k], ri5[k], rh5[k], rf4[k]);
                irlv0[k] = diff(e, kf) && diff(e, kh);
                if !irlv0[k] {
                    continue;
                }
                eq_ec[k] = eq_at(e, kc);
                eq_eg[k] = eq_at(e, kg);
                // Corner rule C.
                let corner = (!eq_at(kf, kb) && !eq_at(kf, kc))
                    || (!eq_at(kh, kd) && !eq_at(kh, kg))
                    || (eq_at(e, ki)
                        && ((!eq_at(kf, kf4) && !eq_at(kf, ki4))
                            || (!eq_at(kh, kh5) && !eq_at(kh, ki5))))
                    || eq_eg[k]
                    || eq_ec[k];
                irlv1[k] = corner;
                irlv2l[k] = diff(e, kg) && diff(kd, kg);
                irlv2u[k] = diff(e, kc) && diff(kb, kc);
                wd1[k] = dist_at(e, kc)
                    + dist_at(e, kg)
                    + dist_at(ki, kh5)
                    + dist_at(ki, kf4)
                    + 4.0 * dist_at(kh, kf);
                wd2[k] = dist_at(kh, kd)
                    + dist_at(kh, ki5)
                    + dist_at(kf, ki4)
                    + dist_at(kf, kb)
                    + 4.0 * dist_at(e, ki);
                d_fg[k] = dist_at(kf, kg);
                d_hc[k] = dist_at(kh, kc);
            }
            for k in 0..4 {
                rules.px[k] = dist_at(e, rf[k]) <= dist_at(e, rh[k]);
            }
            for k in 0..4 {
                rules.edri[k] = wd1[k] <= wd2[k] && irlv0[k];
            }
            for k in 0..4 {
                let (next, prev) = ((k + 1) % 4, (k + 3) % 4);
                rules.edr[k] =
                    wd1[k] < wd2[k] && irlv1[k] && !(rules.edri[next] && rules.edri[prev]);
                rules.edr_l[k] = LV2_CF * d_fg[k] <= d_hc[k]
                    && irlv2l[k]
                    && rules.edr[k]
                    && !rules.edri[next]
                    && eq_ec[k];
                rules.edr_u[k] = LV2_CF * d_hc[k] <= d_fg[k]
                    && irlv2u[k]
                    && rules.edr[k]
                    && !rules.edri[prev]
                    && eq_eg[k];
            }

            // No edge to round off here either.
            if !rules.edri.iter().chain(&rules.edr).any(|&r| r) {
                for sy in 0..scale {
                    for sx in 0..scale {
                        let o = (sy * ow + x * scale + sx) * 4;
                        out[o..o + 4].copy_from_slice(&raw[e]);
                    }
                }
                continue;
            }

            // The colour each corner blends towards, and how far it is from
            // the pixel's own: of the blends, the one that moves furthest
            // from the pixel's colour wins, as in the shader.
            let px = &rules.px;
            let towards = [
                if px[0] { f } else { h },
                if px[1] { b } else { f },
                if px[2] { d } else { b },
                if px[3] { h } else { d },
            ];
            let far = towards.map(|t| dist_at(e, t));
            for sy in 0..scale {
                for sx in 0..scale {
                    let t = &weights[sy * scale + sx];
                    let mut most = [0.0f32; 4];
                    for k in 0..4 {
                        let w = &t[k];
                        let mut m = 0.0f32;
                        if rules.edri[k] {
                            m = m.max(w[0]);
                        }
                        if rules.edr[k] {
                            m = m.max(w[1]);
                        }
                        if rules.edr_l[k] {
                            m = m.max(w[2]);
                        }
                        if rules.edr_u[k] {
                            m = m.max(w[3]);
                        }
                        most[k] = m;
                    }
                    let s = [
                        most[0] * far[0],
                        most[1] * far[1],
                        most[2] * far[2],
                        most[3] * far[3],
                    ];
                    let a = if s[2] >= s[0] { 2 } else { 0 };
                    let b = if s[3] >= s[1] { 3 } else { 1 };
                    let w = if s[b] >= s[a] { b } else { a };
                    let res = mix(ep, p(towards[w]), most[w]);
                    let o = (sy * ow + x * scale + sx) * 4;
                    for (ch, v) in res.iter().enumerate() {
                        out[o + ch] = (v * 255.0 + 0.5).clamp(0.0, 255.0) as u8;
                    }
                }
            }
        }
    };

    let band = scale * ow * 4;
    #[cfg(not(target_arch = "wasm32"))]
    {
        // Big pictures in bands across the CPU's cores.
        let threads = std::thread::available_parallelism()
            .map_or(1, |n| n.get())
            .min(8);
        if threads > 1 && width * height >= 64 * 64 {
            let per = height.div_ceil(threads);
            std::thread::scope(|s| {
                for (t, chunk) in out.chunks_mut(per * band).enumerate() {
                    let row = &row;
                    s.spawn(move || {
                        for (j, rows) in chunk.chunks_mut(band).enumerate() {
                            row(t * per + j, rows);
                        }
                    });
                }
            });
            return out;
        }
    }
    for (y, rows) in out.chunks_mut(band).enumerate() {
        row(y, rows);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn flat_colour_stays_flat() {
        let img = [10u8, 20, 30, 255].repeat(9);
        let out = upscale(&img, 3, 3, 3);
        assert_eq!(out.len(), 9 * 9 * 4);
        assert!(out.chunks_exact(4).all(|p| p == [10, 20, 30, 255]));
    }

    #[test]
    fn diagonal_is_rounded_with_only_its_own_colours() {
        // A hard diagonal: black above, white below.
        let (w, h) = (8, 8);
        let mut img = vec![0u8; w * h * 4];
        for y in 0..h {
            for x in 0..w {
                let v = if x + y >= 8 { 255 } else { 0 };
                img[(y * w + x) * 4..][..4].copy_from_slice(&[v, v, v, 255]);
            }
        }
        let out = upscale(&img, w, h, 4);
        // Grey only: no colour made up, and alpha kept.
        assert!(out
            .chunks_exact(4)
            .all(|p| p[0] == p[1] && p[1] == p[2] && p[3] == 255));
        // Some blended pixels along the edge, so the steps are rounded.
        assert!(out.chunks_exact(4).any(|p| p[0] > 20 && p[0] < 235));
    }

    #[test]
    fn clear_pixels_keep_the_art_colour() {
        // Red art with clear pixels whose colour is red too (as keying
        // leaves it): nothing but red, at any alpha, comes out.
        let (w, h) = (6, 6);
        let mut img = vec![0u8; w * h * 4];
        for y in 0..h {
            for x in 0..w {
                let a = if x > y { 0 } else { 255 };
                img[(y * w + x) * 4..][..4].copy_from_slice(&[200, 0, 0, a]);
            }
        }
        let out = upscale(&img, w, h, 3);
        assert!(out.chunks_exact(4).all(|p| p[..3] == [200, 0, 0]));
    }
}
