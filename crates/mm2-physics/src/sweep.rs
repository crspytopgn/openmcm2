//! The game's sweep of a hull's points against one object's faces
//! (CollisionObject 0x436720 → TreeTreeQuery 0x428950, mode 2): the two
//! trees are walked together, the bigger node split first, and each point
//! is moved from where it is now back to where it was the step before.
//! A point that passed in through a face from its front pushes the hull
//! back out along that face, and the push stays for every pair tested
//! after it, so the order the trees give decides which points hit.

use glam::{Mat3, Vec3};

/// A rigid place: rotation (columns) and translation.
pub type Pose = (Mat3, Vec3);

/// A point tree, pre-order: an inner node's left child is the next node.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct PointTree {
    pub nodes: Vec<PointNode>,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum PointNode {
    Inner { key: f32, centre: Vec3, half: Vec3, right: u32 },
    Leaf(Vec3),
}

/// A tree node's key: its box's volume, a flat side counted as 0.01 ft
/// thick (the trees' builder, read off the game's own keys).
pub fn key(half: Vec3) -> f32 {
    let h = half.max(Vec3::splat(0.005));
    (2.0 * h.x) * (2.0 * h.y) * (2.0 * h.z)
}

impl PointTree {
    /// From rows of `[right, cx, cy, cz, hx, hy, hz]`, `right < 0` for a
    /// leaf at `c`.
    pub fn from_rows(rows: &[[f32; 7]]) -> Self {
        let nodes = rows
            .iter()
            .map(|r| {
                let c = Vec3::new(r[1], r[2], r[3]);
                if r[0] < 0.0 {
                    PointNode::Leaf(c)
                } else {
                    let half = Vec3::new(r[4], r[5], r[6]);
                    PointNode::Inner { key: key(half), centre: c, half, right: r[0] as u32 }
                }
            })
            .collect();
        PointTree { nodes }
    }

    /// From a `.col` body's point tree, in its own space.
    pub fn from_col(nodes: &[mm2_formats::col::PointNode]) -> Self {
        use mm2_formats::col::Node;
        let nodes = nodes
            .iter()
            .map(|n| match *n {
                Node::Inner { bounds, right } => {
                    let half = Vec3::from(bounds.half);
                    PointNode::Inner { key: key(half), centre: Vec3::from(bounds.center), half, right }
                }
                Node::Leaf(p) => PointNode::Leaf(Vec3::from(p)),
            })
            .collect();
        PointTree { nodes }
    }

    pub fn points(&self) -> impl Iterator<Item = Vec3> + '_ {
        self.nodes.iter().filter_map(|n| match n {
            PointNode::Leaf(p) => Some(*p),
            _ => None,
        })
    }
}

/// One node of an object's triangle tree, as the sweep reads it.
#[derive(Debug, Clone, Copy)]
pub enum TriView {
    Inner { key: f32, centre: Vec3, half: Vec3, right: u32 },
    /// The face's normal, its plane's offset (`normal · p + d = 0`) and
    /// corners.
    Leaf { normal: Vec3, d: f32, corners: [Vec3; 3] },
}

/// What one object's sweep found, in the object's own space.
#[derive(Debug, Clone, Default)]
pub struct Found {
    /// The summed push out (the sweep record's offset is its negative).
    pub push: Vec3,
    /// The crossings' summed places, and how many.
    pub contact: Vec3,
    pub count: u32,
    /// The distinct face normals crossed.
    pub normals: Vec<Vec3>,
}

/// Sweeps `points` (in the hull's space, placed at `now` and at `was` the
/// step before) against an object's triangle tree, the object's space
/// placed at `object` now and at `object_was` the step before. `tri(i)`
/// reads node `i`, the root 0.
pub fn sweep(
    points: &PointTree,
    now: Pose,
    was: Pose,
    object: Pose,
    object_was: Pose,
    tri: &dyn Fn(usize) -> TriView,
) -> Found {
    let back = object.0.transpose();
    // Hull space to the object's (s_relativeBA), and the hull's motion
    // back to where it was, in its own space now (s_motion).
    let rel = (back * now.0, back * (now.1 - object.1));
    let inv = now.0.transpose();
    let motion = (inv * was.0, inv * (was.1 - now.1));
    // Against a moving object the point's old place is taken against the
    // object's old place; the boxes' rejects assume it stands still.
    let still = object == object_was;
    let back_was = object_was.0.transpose();
    let s = Sweep { points, rel, motion, still, was, object_was: (back_was, object_was.1), tri };
    let mut found = Found::default();
    if points.nodes.is_empty() {
        return found;
    }
    s.walk(0, 0, &mut found);
    found
}

struct Sweep<'a> {
    points: &'a PointTree,
    rel: Pose,
    motion: Pose,
    still: bool,
    was: Pose,
    object_was: Pose,
    tri: &'a dyn Fn(usize) -> TriView,
}

fn apply(m: Pose, p: Vec3) -> Vec3 {
    m.0 * p + m.1
}

impl Sweep<'_> {
    fn walk(&self, a: usize, b: usize, found: &mut Found) {
        match (self.points.nodes[a], (self.tri)(b)) {
            (PointNode::Leaf(p), TriView::Leaf { normal, d, corners }) => self.pair(p, normal, d, corners, found),
            (
                PointNode::Inner { key: ka, centre, half, right: ra },
                TriView::Inner { key: kb, centre: cb, half: hb, right: rb },
            ) => {
                if self.still {
                    let (c, h) = self.swept(centre, half);
                    if !self.box_box(c, h, cb, hb) {
                        return;
                    }
                }
                if ka > kb {
                    self.walk(a + 1, b, found);
                    self.walk(ra as usize, b, found);
                } else {
                    self.walk(a, b + 1, found);
                    self.walk(a, rb as usize, found);
                }
            }
            (PointNode::Leaf(p), TriView::Inner { centre: cb, half: hb, right: rb, .. }) => {
                if self.still && !self.segment_box(p, cb, hb) {
                    return;
                }
                self.walk(a, b + 1, found);
                self.walk(a, rb as usize, found);
            }
            (PointNode::Inner { centre, half, right: ra, .. }, TriView::Leaf { corners, .. }) => {
                if self.still {
                    let (c, h) = self.swept(centre, half);
                    if !self.box_triangle(c, h, corners) {
                        return;
                    }
                }
                self.walk(a + 1, b, found);
                self.walk(ra as usize, b, found);
            }
        }
    }

    /// SegmentTriangleQuery (0x427c10): the point from now (pushed out by
    /// what the sweep has found so far) back to where it was.
    fn pair(&self, p: Vec3, n: Vec3, d: f32, corners: [Vec3; 3], found: &mut Found) {
        let start = apply(self.rel, p) + found.push;
        let dir = self.old_place(p) - start;
        let into = dir.dot(n);
        if into <= 0.0 {
            return;
        }
        let t = -(start.dot(n) + d) / into;
        if !(0.0..=1.0).contains(&t) {
            return;
        }
        let hit = dir * t + start;
        let push = (dir * t).dot(n) * n;
        if !inside(hit, corners, n) {
            return;
        }
        found.push += push;
        found.contact += hit;
        found.count += 1;
        if !found.normals.contains(&n) {
            found.normals.push(n);
        }
    }

    /// Where the point was the step before, in the object's space then.
    fn old_place(&self, p: Vec3) -> Vec3 {
        self.object_was.0 * (apply(self.was, p) - self.object_was.1)
    }

    /// A hull box and where the motion takes it, as one box in the hull's
    /// space (0x4253b0's caller, SweptBoxOverlap).
    fn swept(&self, c: Vec3, h: Vec3) -> (Vec3, Vec3) {
        let m = self.motion.0;
        let ext = (m.x_axis * h.x).abs() + (m.y_axis * h.y).abs() + (m.z_axis * h.z).abs();
        let delta = apply(self.motion, c) - c;
        let lo = (-h).min(delta - ext);
        let hi = h.max(delta + ext);
        (c + (hi + lo) * 0.5, (hi - lo) * 0.5)
    }

    /// A hull box (in the hull's space) against an object box: the
    /// separating axes of the two boxes.
    fn box_box(&self, ca: Vec3, ha: Vec3, cb: Vec3, hb: Vec3) -> bool {
        let r = self.rel.0;
        let t = apply(self.rel, ca) - cb;
        let axes = [r.x_axis, r.y_axis, r.z_axis];
        let reach_a = |l: Vec3| (axes[0].dot(l) * ha.x).abs() + (axes[1].dot(l) * ha.y).abs() + (axes[2].dot(l) * ha.z).abs();
        let reach_b = |l: Vec3| (l * hb).abs().element_sum();
        let apart = |l: Vec3| t.dot(l).abs() > reach_a(l) + reach_b(l);
        for e in [Vec3::X, Vec3::Y, Vec3::Z] {
            if apart(e) {
                return false;
            }
        }
        for u in axes {
            if apart(u) {
                return false;
            }
        }
        for e in [Vec3::X, Vec3::Y, Vec3::Z] {
            for u in axes {
                let l = e.cross(u);
                if l.length_squared() > 1e-12 && apart(l) {
                    return false;
                }
            }
        }
        true
    }

    /// A point's way (now to where it was) against an object box
    /// (SegmentBoxOverlap 0x4253b0).
    fn segment_box(&self, p: Vec3, cb: Vec3, hb: Vec3) -> bool {
        let a = apply(self.rel, p);
        let b = apply(self.rel, apply(self.motion, p));
        let m = (a + b) * 0.5 - cb;
        let d = (b - a) * 0.5;
        if (m.abs() - (hb + d.abs())).max_element() > 0.0 {
            return false;
        }
        for e in [Vec3::X, Vec3::Y, Vec3::Z] {
            let l = d.cross(e);
            if m.dot(l).abs() > (l * hb).abs().element_sum() {
                return false;
            }
        }
        true
    }

    /// A hull box against an object face (BoxTriangleQuery 0x426be0):
    /// the box's axes, the face's normal and the nine edge crosses.
    fn box_triangle(&self, c: Vec3, h: Vec3, corners: [Vec3; 3]) -> bool {
        let inv = self.rel.0.transpose();
        let v = corners.map(|q| inv * (q - self.rel.1) - c);
        let e = [v[1] - v[0], v[2] - v[1], v[0] - v[2]];
        let n = e[0].cross(e[1]);
        let apart = |l: Vec3| {
            let p = v.map(|q| q.dot(l));
            let r = (l * h).abs().element_sum();
            p[0].min(p[1]).min(p[2]) > r || p[0].max(p[1]).max(p[2]) < -r
        };
        for l in [Vec3::X, Vec3::Y, Vec3::Z, n] {
            if l.length_squared() > 1e-12 && apart(l) {
                return false;
            }
        }
        for a in [Vec3::X, Vec3::Y, Vec3::Z] {
            for &b in &e {
                let l = a.cross(b);
                if l.length_squared() > 1e-12 && apart(l) {
                    return false;
                }
            }
        }
        true
    }
}

/// Whether `p`, on the face's plane, is inside it (0x4278d0).
fn inside(p: Vec3, [a, b, c]: [Vec3; 3], n: Vec3) -> bool {
    let side = |u: Vec3, v: Vec3| (v - u).cross(p - u).dot(n);
    let (x, y, z) = (side(a, b), side(b, c), side(c, a));
    (x >= 0.0 && y >= 0.0 && z >= 0.0) || (x <= 0.0 && y <= 0.0 && z <= 0.0)
}

/// The game's trunk (a 16-sided prism, sides only): its triangle tree's
/// shape, pre-order, an inner node by its right child's index and a leaf
/// by its corners (0 to 15 round the top from +x towards +z, 16 to 31 the
/// same round the bottom). Read off the game's own tree.
const TRUNK_TREE: [(i32, [u8; 3]); 63] = {
    const I: [u8; 3] = [0; 3];
    [
        (16, I), (9, I), (6, I), (5, I), (-1, [3, 4, 20]), (-1, [3, 20, 19]), (8, I), (-1, [4, 5, 21]),
        (-1, [4, 21, 20]), (13, I), (12, I), (-1, [2, 3, 19]), (-1, [2, 19, 18]), (15, I), (-1, [5, 6, 22]),
        (-1, [5, 22, 21]), (48, I), (33, I), (26, I), (23, I), (22, I), (-1, [0, 1, 17]), (-1, [0, 17, 16]),
        (25, I), (-1, [15, 0, 16]), (-1, [15, 16, 31]), (30, I), (29, I), (-1, [1, 2, 18]), (-1, [1, 18, 17]),
        (32, I), (-1, [14, 15, 31]), (-1, [14, 31, 30]), (41, I), (38, I), (37, I), (-1, [6, 7, 23]),
        (-1, [6, 23, 22]), (40, I), (-1, [9, 10, 26]), (-1, [9, 26, 25]), (45, I), (44, I), (-1, [7, 8, 24]),
        (-1, [7, 24, 23]), (47, I), (-1, [8, 9, 25]), (-1, [8, 25, 24]), (56, I), (53, I), (52, I),
        (-1, [13, 14, 30]), (-1, [13, 30, 29]), (55, I), (-1, [10, 11, 27]), (-1, [10, 27, 26]), (60, I),
        (59, I), (-1, [12, 13, 29]), (-1, [12, 29, 28]), (62, I), (-1, [11, 12, 28]), (-1, [11, 28, 27]),
    ]
};

/// A trunk's triangle tree for its radius and height, in its own space
/// (the base at the origin).
#[derive(Debug, Clone)]
pub struct TrunkTree {
    nodes: Vec<TriView>,
}

impl TrunkTree {
    pub fn new(radius: f32, height: f32) -> Self {
        let step = std::f32::consts::TAU / 16.0;
        let corner = |i: u8| {
            let k = (i % 16) as f32;
            let (s, c) = (step * k).sin_cos();
            Vec3::new(radius * c, if i < 16 { height } else { 0.0 }, radius * s)
        };
        let mut nodes: Vec<TriView> = TRUNK_TREE
            .iter()
            .map(|&(right, v)| {
                if right < 0 {
                    let [a, b, c] = v.map(corner);
                    let mut normal = (b - a).cross(c - a).normalize();
                    if normal.dot(a + b + c) < 0.0 {
                        normal = -normal;
                    }
                    TriView::Leaf { normal, d: -normal.dot(a), corners: [a, b, c] }
                } else {
                    TriView::Inner { key: 0.0, centre: Vec3::ZERO, half: Vec3::ZERO, right: right as u32 }
                }
            })
            .collect();
        fn refit(nodes: &mut [TriView], i: usize) -> (Vec3, Vec3) {
            match nodes[i] {
                TriView::Leaf { corners, .. } => corners
                    .iter()
                    .fold((Vec3::MAX, Vec3::MIN), |(lo, hi), &c| (lo.min(c), hi.max(c))),
                TriView::Inner { right, .. } => {
                    let (alo, ahi) = refit(nodes, i + 1);
                    let (blo, bhi) = refit(nodes, right as usize);
                    let (lo, hi) = (alo.min(blo), ahi.max(bhi));
                    let half = (hi - lo) * 0.5;
                    nodes[i] = TriView::Inner { key: key(half), centre: (lo + hi) * 0.5, half, right };
                    (lo, hi)
                }
            }
        }
        refit(&mut nodes, 0);
        TrunkTree { nodes }
    }

    pub fn node(&self, i: usize) -> TriView {
        self.nodes[i]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn trunk_tree_is_the_game_s() {
        let t = TrunkTree::new(0.5, 17.0);
        let TriView::Inner { key, centre, half, .. } = t.node(0) else { panic!() };
        assert_eq!(key, 17.0);
        assert!(centre.distance(Vec3::new(0.0, 8.5, 0.0)) < 1e-5 && half.distance(Vec3::new(0.5, 8.5, 0.5)) < 1e-5);
        let TriView::Inner { key, half, .. } = t.node(1) else { panic!() };
        assert!((key - 1.7604).abs() < 1e-3, "{key}");
        assert!(half.distance(Vec3::new(0.3536, 8.5, 0.0732)) < 1e-3, "{half:?}");
        // [3, 4, 20] faces 78.75 degrees round from +x.
        let TriView::Leaf { normal, d, .. } = t.node(4) else { panic!() };
        assert!(normal.distance(Vec3::new(0.1951, 0.0, 0.9808)) < 1e-3, "{normal:?}");
        assert!((d + 0.4904).abs() < 1e-3);
        // [15, 0, 16] faces -11.25 degrees.
        let TriView::Leaf { normal, .. } = t.node(24) else { panic!() };
        assert!(normal.distance(Vec3::new(0.9808, 0.0, -0.1951)) < 1e-3, "{normal:?}");
    }

    #[test]
    fn matches_the_game_s_sweep_into_a_tree() {
        // gas_left_1_0.4 at 3.72 s: the riding shell flat out into a
        // Voodoo Basin trunk, the places read from the running game. The
        // game crossed five faces for a push of (1.2760, 0, 0.1942).
        let rows = |r: [[f32; 3]; 3]| Mat3::from_cols(r[0].into(), r[1].into(), r[2].into());
        let now = (
            rows([
                [0.019064346, -7.2101458e-5, 0.99981815],
                [-0.39951512, 0.91669494, 0.0076840636],
                [-0.9165286, -0.39958933, 0.017447369],
            ]),
            Vec3::new(1929.5658, 86.041466, 1711.294),
        );
        let was = (
            rows([
                [0.019064346, -7.2101458e-5, 0.99981815],
                [-0.38723126, 0.92195302, 0.0074502165],
                [-0.92178571, -0.38730323, 0.017548498],
            ]),
            Vec3::new(1931.2108, 86.786263, 1711.2466),
        );
        let trunk = TrunkTree::new(0.5, 17.0);
        let place = (Mat3::IDENTITY, Vec3::new(1927.3242, 84.785156, 1712.3438));
        let tree = PointTree::from_rows(&crate::shared_hull::RIDING_TREE);
        let f = sweep(&tree, now, was, place, place, &|i| trunk.node(i));
        assert_eq!(f.count, 5);
        assert!(f.push.distance(Vec3::new(1.2760, 0.0, 0.1942)) < 2e-3, "{:?}", f.push);
        assert_eq!(f.normals.len(), 4);
    }

    #[test]
    fn keys_count_flat_sides_thin() {
        assert!((key(Vec3::new(0.2012, 0.0, 0.0)) / 4.02456e-05 - 1.0).abs() < 1e-3);
        assert!((key(Vec3::new(1.4177, 2.4656, 3.1436)) - 87.9084).abs() < 1e-2);
    }
}
