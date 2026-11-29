//! Rounder low-poly models (Enhanced, `curves`, off unless asked): the
//! original's riders, bikes, podium and round props drawn with curved
//! surfaces instead of flat facets, worked out once when a track loads,
//! so the models' files and the riding are untouched and a frame costs
//! only the extra triangles.
//!
//! Each triangle is split into `level`² smaller ones, and the new points
//! are lifted onto a curved point-normal triangle (Vlachos, Peters,
//! Brennan and Mitchell, "Curved PN Triangles", I3D 2001: the cubic
//! Bézier patch each triangle's corners and normals give), the same
//! surface GPU tessellation of PN triangles draws. WebGPU and older
//! OpenGL have no tessellation stage, so it is done here, on the CPU.
//!
//! Hard edges stay hard: the curve's normals are the model's own averaged
//! only over corners that face within [`CREASE`] of each other, and an
//! edge whose two sides meet at a crease stays straight, so a box's or a
//! side plate's edges and a tyre's tread corner don't swell. Each shared
//! edge is worked out once, the same for both triangles beside it, so the
//! model stays watertight.

use glam::Vec3;
use std::collections::HashMap;

/// Corners whose normals are further apart than this (60°, as a cosine)
/// meet at a hard edge.
pub const CREASE: f32 = 0.5;

/// How far the points are lifted toward the curve, 0 flat to 1 the full
/// PN surface: a little short of it, so it stays subtle (as Phong
/// tessellation's usual 0.75 does).
pub const STRENGTH: f32 = 0.8;

/// The original's models drawn rounder, by their file's stem: the
/// riders (and the demo's), the bikes, the podium bike and the ghosts,
/// moving; the podiums and round props, still. Flat and boxy things
/// (signs, ramps, buildings, the ground) are left alone, and so are the
/// trees, whose leaves are flat cards.
const MOVING: [&str; 10] = ["rider02", "pinky", "yamaha", "honda", "hondaxr4600", "ktm", "suzuki", "awardbike", "ghost", "ghostrider"];
const STILL: [&str; 11] = [
    "podium", "truckpodium", "haybale", "haybale_barn", "haybale_dock", "50gal", "gianttire01", "propanetank01", "trashcan01", "trashcan01_snow", "trash_can01",
];

/// How finely the moving models are split and the still props: 4
/// triangles for 1, so a bike and rider go from about 2,000 triangles to
/// 8,000, well under one free bike's. 9 for 1 looked no rounder.
const MOVING_LEVEL: u32 = 2;
const STILL_LEVEL: u32 = 2;

/// A model with more triangles than this is already round enough (the
/// free pack's).
const MOST_FACES: usize = 4000;

/// How finely model `name` is to be split, if the curves are on (0 or 1:
/// not at all).
pub fn level(name: &str, model: &mm2_formats::slb::Model) -> u32 {
    if !crate::graphics::enhanced().is_some_and(|e| e.curves) {
        return 0;
    }
    level_of(name, model)
}

fn level_of(name: &str, model: &mm2_formats::slb::Model) -> u32 {
    let name = name.rsplit(['\\', '/']).next().unwrap_or(name);
    let stem = name.rsplit_once('.').map_or(name, |(s, _)| s).trim().to_ascii_lowercase();
    let faces: usize = model.lods.first().map_or(0, |l| l.surfaces.iter().map(|s| s.faces.len()).sum());
    if faces == 0 || faces > MOST_FACES {
        return 0;
    }
    if MOVING.contains(&stem.as_str()) || crate::mm1_rides::is_shape(&stem) {
        MOVING_LEVEL
    } else if STILL.contains(&stem.as_str()) || stem.starts_with("triplebale") {
        STILL_LEVEL
    } else {
        0
    }
}

/// A new point: the corners of its triangle it is made from (indices into
/// the input) with their weights, and where it is.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Point {
    pub parents: [u32; 3],
    pub weights: [f32; 3],
    pub position: Vec3,
}

/// The triangles in place of `faces` (indices into the input for the
/// corners, `input.len() + k` for `points[k]`) and the new points.
#[derive(Debug, Default)]
pub struct Refined {
    pub faces: Vec<[u32; 3]>,
    /// How many of `faces` each input face became, in order.
    pub spans: Vec<u32>,
    pub points: Vec<Point>,
}

/// A position as a key: the same place within 1/512 ft, on the same part.
type Key = (u32, i32, i32, i32);
fn key(part: u32, p: Vec3) -> Key {
    let q = |x: f32| (x * 512.0).round() as i32;
    (part, q(p.x), q(p.y), q(p.z))
}

/// Each vertex's normal for the curve: its own averaged with those of the
/// vertices at the same place on the same part that face within
/// [`CREASE`] of it.
pub fn curve_normals(positions: &[Vec3], normals: &[Vec3], parts: &[u32]) -> Vec<Vec3> {
    let mut at: HashMap<Key, Vec<usize>> = HashMap::new();
    for (i, p) in positions.iter().enumerate() {
        at.entry(key(parts[i], *p)).or_default().push(i);
    }
    (0..positions.len())
        .map(|i| {
            let n = normals[i].normalize_or_zero();
            let sum: Vec3 = at[&key(parts[i], positions[i])]
                .iter()
                .map(|&j| normals[j].normalize_or_zero())
                .filter(|m| m.dot(n) > CREASE)
                .sum();
            sum.normalize_or(n)
        })
        .collect()
}

/// One edge's two ends (in key order) and their curve normals; None once
/// the triangles beside it disagree (a crease): it stays straight.
type Edge = Option<(Vec3, Vec3, Vec3, Vec3)>;

/// The cubic edge's inner control point nearer `a` (PN triangles' b210):
/// a third of the way to `b`, pulled into `a`'s tangent plane.
fn control(a: Vec3, b: Vec3, na: Vec3) -> Vec3 {
    (2.0 * a + b - (b - a).dot(na) * na) / 3.0
}

/// The point `t` of the way from `a` to `b` along their edge.
fn edge_point(edge: &Edge, a: Vec3, b: Vec3, t: f32) -> Vec3 {
    let flat = a.lerp(b, t);
    let Some((pa, pb, na, nb)) = *edge else {
        return flat;
    };
    let (c1, c2) = (control(pa, pb, na), control(pb, pa, nb));
    let s = 1.0 - t;
    let curved = pa * (s * s * s) + c1 * (3.0 * s * s * t) + c2 * (3.0 * s * t * t) + pb * (t * t * t);
    flat.lerp(curved, STRENGTH)
}

/// Splits each of `faces` into `level`² triangles on its curved surface.
/// `parts` keeps points on different parts (a model's frames) apart;
/// a triangle across parts, or a degenerate one, is left as it was.
pub fn refine(positions: &[Vec3], normals: &[Vec3], parts: &[u32], faces: &[[u32; 3]], level: u32) -> Refined {
    let mut out = Refined::default();
    if level < 2 {
        out.faces = faces.to_vec();
        out.spans = vec![1; faces.len()];
        return out;
    }
    let g = curve_normals(positions, normals, parts);
    let keys: Vec<Key> = positions.iter().enumerate().map(|(i, p)| key(parts[i], *p)).collect();
    // Each edge once, the first triangle's ends and normals; straight if
    // another triangle's normals there differ.
    let mut edges: HashMap<(Key, Key), Edge> = HashMap::new();
    let usable = |f: &[u32; 3]| {
        let [a, b, c] = f.map(|i| i as usize);
        let same_part = parts[a] == parts[b] && parts[b] == parts[c];
        let area = (positions[b] - positions[a]).cross(positions[c] - positions[a]).length_squared();
        same_part && area > 1e-12 && keys[a] != keys[b] && keys[b] != keys[c] && keys[a] != keys[c]
    };
    for f in faces.iter().filter(|f| usable(f)) {
        for e in 0..3 {
            let (mut i, mut j) = (f[e] as usize, f[(e + 1) % 3] as usize);
            if keys[j] < keys[i] {
                std::mem::swap(&mut i, &mut j);
            }
            let mine = (positions[i], positions[j], g[i], g[j]);
            edges
                .entry((keys[i], keys[j]))
                .and_modify(|edge| {
                    if let Some((_, _, na, nb)) = *edge {
                        if na.dot(mine.2) < 0.9999 || nb.dot(mine.3) < 0.9999 {
                            *edge = None;
                        }
                    }
                })
                .or_insert(Some(mine));
        }
    }
    let base = positions.len() as u32;
    let l = level as usize;
    for f in faces {
        if !usable(f) {
            out.faces.push(*f);
            out.spans.push(1);
            continue;
        }
        out.spans.push(level * level);
        let c = f.map(|i| i as usize);
        let [p0, p1, p2] = c.map(|i| positions[i]);
        let [n0, n1, n2] = c.map(|i| g[i]);
        // The patch's control points (b300 = p0, b030 = p1, b003 = p2),
        // each edge's as its shared edge has them.
        let side = |a: usize, b: usize| {
            let (ia, ib) = (c[a], c[b]);
            let flip = keys[ib] < keys[ia];
            let k = if flip { (keys[ib], keys[ia]) } else { (keys[ia], keys[ib]) };
            (edges.get(&k).copied().flatten(), flip)
        };
        let sides = [side(0, 1), side(1, 2), side(2, 0)];
        let ctrl = |s: usize, a: Vec3, b: Vec3, na: Vec3, nb: Vec3| match sides[s].0 {
            Some(_) => (control(a, b, na), control(b, a, nb)),
            None => ((2.0 * a + b) / 3.0, (a + 2.0 * b) / 3.0),
        };
        let (b210, b120) = ctrl(0, p0, p1, n0, n1);
        let (b021, b012) = ctrl(1, p1, p2, n1, n2);
        let (b102, b201) = ctrl(2, p2, p0, n2, n0);
        let e = (b210 + b120 + b021 + b012 + b102 + b201) / 6.0;
        let v = (p0 + p1 + p2) / 3.0;
        let b111 = e + (e - v) / 2.0;
        // The grid's points by (i, j): weight i/l on p0, j/l on p1.
        let mut grid = vec![0u32; (l + 1) * (l + 2) / 2];
        let at = |i: usize, j: usize| {
            // Rows of falling i: row r = l - i holds j = 0..=r.
            let r = l - i;
            r * (r + 1) / 2 + j
        };
        for i in 0..=l {
            for j in 0..=(l - i) {
                let k = l - i - j;
                let index = if i == l {
                    f[0]
                } else if j == l {
                    f[1]
                } else if k == l {
                    f[2]
                } else {
                    let (u, w1, w2) = (i as f32 / l as f32, j as f32 / l as f32, k as f32 / l as f32);
                    let position = if k == 0 {
                        on_edge(&sides[0], p0, p1, w1)
                    } else if i == 0 {
                        on_edge(&sides[1], p1, p2, w2)
                    } else if j == 0 {
                        on_edge(&sides[2], p2, p0, u)
                    } else {
                        let curved = p0 * (u * u * u)
                            + p1 * (w1 * w1 * w1)
                            + p2 * (w2 * w2 * w2)
                            + b210 * (3.0 * u * u * w1)
                            + b120 * (3.0 * u * w1 * w1)
                            + b021 * (3.0 * w1 * w1 * w2)
                            + b012 * (3.0 * w1 * w2 * w2)
                            + b102 * (3.0 * w2 * w2 * u)
                            + b201 * (3.0 * w2 * u * u)
                            + b111 * (6.0 * u * w1 * w2);
                        let flat = p0 * u + p1 * w1 + p2 * w2;
                        flat.lerp(curved, STRENGTH)
                    };
                    out.points.push(Point { parents: *f, weights: [u, w1, w2], position });
                    base + out.points.len() as u32 - 1
                };
                grid[at(i, j)] = index;
            }
        }
        // The small triangles, wound as the big one.
        for i in 0..l {
            for j in 0..(l - i) {
                let a = grid[at(i + 1, j)];
                let b = grid[at(i, j + 1)];
                let d = grid[at(i, j)];
                out.faces.push([a, b, d]);
                if i + j + 2 <= l {
                    let up = grid[at(i + 1, j + 1)];
                    out.faces.push([a, up, b]);
                }
            }
        }
    }
    out
}

/// A point on edge `a`→`b`, `t` of the way, worked out in the shared
/// edge's own order so both triangles beside it get the very same point.
fn on_edge(side: &(Edge, bool), a: Vec3, b: Vec3, t: f32) -> Vec3 {
    let (edge, flip) = side;
    match (edge, flip) {
        (Some(_), false) => edge_point(edge, a, b, t),
        (Some(_), true) => edge_point(edge, b, a, 1.0 - t),
        (None, false) => a.lerp(b, t),
        (None, true) => b.lerp(a, 1.0 - t),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// An octahedron: six corners, eight faces, normals pointing out.
    fn octahedron() -> (Vec<Vec3>, Vec<[u32; 3]>) {
        let p = vec![Vec3::X, -Vec3::X, Vec3::Y, -Vec3::Y, Vec3::Z, -Vec3::Z];
        let f = vec![[0, 2, 4], [2, 1, 4], [1, 3, 4], [3, 0, 4], [2, 0, 5], [1, 2, 5], [3, 1, 5], [0, 3, 5]];
        (p, f)
    }

    #[test]
    fn a_smooth_shape_bulges_toward_the_sphere_and_stays_watertight() {
        let (p, f) = octahedron();
        let n = p.clone();
        let parts = vec![0; p.len()];
        let r = refine(&p, &n, &parts, &f, 3);
        assert_eq!(r.faces.len(), 8 * 9);
        let all: Vec<Vec3> = p.iter().copied().chain(r.points.iter().map(|q| q.position)).collect();
        // Every new point sits further out than the flat face's.
        for q in &r.points {
            let flat: Vec3 = q.parents.iter().zip(q.weights).map(|(&i, w)| p[i as usize] * w).sum();
            assert!(q.position.length() > flat.length() - 1e-6);
            assert!(q.position.length() <= 1.0 + 1e-3);
        }
        // Watertight: each small edge's ends, by place, meet another
        // small triangle's edge the other way round.
        let k = |v: u32| key(0, all[v as usize]);
        let mut count: HashMap<(Key, Key), i32> = HashMap::new();
        for t in &r.faces {
            for e in 0..3 {
                *count.entry((k(t[e]), k(t[(e + 1) % 3]))).or_default() += 1;
            }
        }
        for ((a, b), n) in &count {
            assert_eq!(count.get(&(*b, *a)), Some(n), "open edge");
        }
    }

    #[test]
    fn a_box_with_split_normals_stays_flat() {
        // Two faces of a cube meeting at 90°, each with its own normals.
        let p = vec![
            Vec3::new(0.0, 0.0, 0.0),
            Vec3::new(1.0, 0.0, 0.0),
            Vec3::new(0.0, 0.0, 1.0),
            Vec3::new(0.0, 0.0, 0.0),
            Vec3::new(0.0, 0.0, 1.0),
            Vec3::new(0.0, 1.0, 0.0),
        ];
        let n = vec![Vec3::Y, Vec3::Y, Vec3::Y, Vec3::X, Vec3::X, Vec3::X];
        let parts = vec![0; 6];
        let r = refine(&p, &n, &parts, &[[0, 2, 1], [3, 5, 4]], 2);
        for q in &r.points {
            let flat: Vec3 = q.parents.iter().zip(q.weights).map(|(&i, w)| p[i as usize] * w).sum();
            assert!((q.position - flat).length() < 1e-5);
        }
    }

    #[test]
    fn faces_across_parts_are_kept() {
        let (p, f) = octahedron();
        let n = p.clone();
        let parts = vec![0, 0, 0, 0, 1, 1];
        let r = refine(&p, &n, &parts, &f, 2);
        assert!(r.faces.contains(&[0, 2, 4]));
    }
}
