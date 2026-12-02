//! The terrain's height under a point, the way the game works it out
//! (Terrain 0x507c10), so the bike stands on exactly the same ground.

use mm2_formats::trn::Terrain;

/// The terrain cell under game `x`, `z` and where in it the point is
/// (0x507c10): the point goes to terrain units by multiplying with one
/// over the scale, and the cell is that minus a half, rounded to the
/// nearest (an exact whole number lands in the cell below, at 1.0, on
/// odd cells). Kept inside the grid.
pub fn cell(t: &Terrain, x: f32, z: f32) -> (usize, usize, f32, f32) {
    let last = t.size.saturating_sub(2) as f32;
    let inv = 1.0 / t.scale;
    let (tx, tz) = ((x * inv).max(0.0), (z * inv).max(0.0));
    let (cx, cz) = ((tx - 0.5).round_ties_even().min(last), (tz - 0.5).round_ties_even().min(last));
    (cx as usize, cz as usize, tx - cx, tz - cz)
}

/// Terrain height in game units at game `x`, `z` (0x507c10). Each cell
/// is two triangles, split from (x, z) to (x+1, z+1) on cells where
/// x + z is even and from (x+1, z) to (x, z+1) where it is odd; the
/// triangle is the one with the nearer corner (squared distances, at
/// least 0.001). The corners are scaled to game units first and the
/// sums run in the game's order, so the result is the game's to the bit.
pub fn height(t: &Terrain, x: f32, z: f32) -> f32 {
    let (cx, cz, fx, fz) = cell(t, x, z);
    let h = |dx: usize, dz: usize| t.height(cx + dx, cz + dz) * t.scale;
    let (h00, h10, h01, h11) = (h(0, 0), h(1, 0), h(0, 1), h(1, 1));
    let near = |d: f32| if 0.001 > d { 0.001 } else { d };
    let (fx2, fz2, gx, gz) = (fx * fx, fz * fz, 1.0 - fx, 1.0 - fz);
    if (cx ^ cz) & 1 == 1 {
        let (d0, d3) = (near(fx2 + fz2), near(gz * gz + gx * gx));
        if d0 < d3 {
            (fx * (h10 - h00) + h00) + fz * (h01 - h00)
        } else {
            (fx * (h11 - h01) + h01) + gz * (h10 - h11)
        }
    } else {
        let (d1, d2) = (near(gx * gx + fz2), near(fx2 + gz * gz));
        if d1 < d2 {
            (fx * (h10 - h00) + h00) + fz * (h11 - h10)
        } else {
            (fx * (h11 - h01) + h01) + gz * (h00 - h01)
        }
    }
}

/// The terrain sample whose surface the point is on (0x507c10's
/// surface out): the corner of its cell with the smallest squared
/// distance (at least 0.001), the first in (x, z), (x+1, z), (x, z+1),
/// (x+1, z+1) order on a tie.
pub fn nearest_sample(t: &Terrain, x: f32, z: f32) -> (usize, usize) {
    let (cx, cz, fx, fz) = cell(t, x, z);
    let near = |d: f32| if 0.001 > d { 0.001 } else { d };
    let (fx2, fz2, gx, gz) = (fx * fx, fz * fz, 1.0 - fx, 1.0 - fz);
    let gx2 = gx * gx;
    let gz2 = gz * gz;
    let d = [near(fx2 + fz2), near(gx2 + fz2), near(fx2 + gz2), near(gz2 + gx2)];
    let mut best = (f32::MAX, 0);
    for (i, &v) in d.iter().enumerate() {
        if v < best.0 {
            best = (v, i);
        }
    }
    let last = t.size - 1;
    ((cx + best.1 % 2).min(last), (cz + best.1 / 2).min(last))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn grid() -> Terrain {
        Terrain {
            kind: 1,
            size: 3,
            heights: vec![1.0, 2.0, 4.0, 3.0, 5.0, 2.5, 0.5, 1.5, 6.0],
            normals: vec![[0, 127, 0]; 9],
            surfaces: vec![0; 9],
            scale: 3.0,
            textures: Vec::new(),
            tiles: Vec::new(),
        }
    }

    #[test]
    fn corners_and_cells() {
        let t = grid();
        // Corners give the stored height (scaled); a whole number lands
        // in the cell below.
        assert_eq!(height(&t, 0.0, 0.0), 3.0);
        assert_eq!(cell(&t, 3.0, 0.0).0, 0);
        assert!((height(&t, 3.0, 0.0) - 6.0).abs() < 1e-5);
        assert!((height(&t, 3.0, 3.0) - 15.0).abs() < 1e-5);
        // An even cell's split runs from (0,0) to (1,1).
        let mid = height(&t, 1.5, 1.5);
        assert!((mid - (3.0 + 15.0) / 2.0).abs() < 1e-4, "{mid}");
    }
}
