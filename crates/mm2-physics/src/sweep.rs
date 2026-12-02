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

/// A trunk's triangle tree for its radius and height, in its own space
/// (the base at the origin).
///
/// The game builds each trunk size's tree when the track loads, from a
/// 16-sided prism (sides only): corner k at k times 2π/16 (that step a
/// float, the product not rounded) round from +x towards +z, `r cos` and
/// `r sin` rounded to floats, 0 to 15 round the top and 16 to 31 the same
/// round the bottom; face k is the triangles (k, k+1, 16+k+1) and
/// (k, 16+k+1, 16+k). The tree over them is the game's own builder's
/// (see [`build_triangle_tree`]). On a round trunk the best cut is a tie
/// between the four sides, settled by the last bits of the sizes, so each
/// height comes out ordered its own way (13 and 20 ft trunks start with
/// the faces either side of +x, 17 ft ones with those either side of +z,
/// as read off the running game), and that order decides which faces a
/// fast hull meets first.
#[derive(Debug, Clone)]
pub struct TrunkTree {
    nodes: Vec<TriView>,
}

impl TrunkTree {
    /// The tree for a trunk of this size, built once and kept: a course
    /// only has a handful of trunk sizes.
    pub fn shared(radius: f32, height: f32) -> std::rc::Rc<TrunkTree> {
        thread_local! {
            static BUILT: std::cell::RefCell<Vec<((u32, u32), std::rc::Rc<TrunkTree>)>> = const { std::cell::RefCell::new(Vec::new()) };
        }
        let key = (radius.to_bits(), height.to_bits());
        BUILT.with(|b| {
            let mut b = b.borrow_mut();
            if let Some((_, t)) = b.iter().find(|(k, _)| *k == key) {
                return t.clone();
            }
            let t = std::rc::Rc::new(TrunkTree::new(radius, height));
            b.push((key, t.clone()));
            t
        })
    }

    pub fn new(radius: f32, height: f32) -> Self {
        let step = (std::f32::consts::TAU / 16.0) as f64;
        let corners: Vec<Vec3> = (0..32u32)
            .map(|i| {
                let a = (i % 16) as f64 * step;
                let r = radius as f64;
                Vec3::new((r * a.cos()) as f32, if i < 16 { height } else { 0.0 }, (r * a.sin()) as f32)
            })
            .collect();
        let mut tris = Vec::with_capacity(32);
        for k in 0..16u16 {
            let n = (k + 1) % 16;
            tris.push([k, n, 16 + n]);
            tris.push([k, 16 + n, 16 + k]);
        }
        TrunkTree { nodes: build_triangle_tree(&corners, &tris) }
    }

    pub fn node(&self, i: usize) -> TriView {
        self.nodes[i]
    }
}

/// The game's triangle tree builder, for a mesh's corners and triangles:
/// nodes in pre-order, an inner one by its right child's index.
///
/// Each node boxes its triangles' corners and cuts them in two by their
/// middles (the mean of the three corners): one of 18 cuts along each
/// axis, at 1/20 to 18/20 of the middles' spread, with the first guess
/// the largest spread's 4/20. The cut kept has the smallest summed volume
/// of the two halves' boxes (a flat side counted 0.01 thick); a later cut
/// replaces it only when strictly smaller, x, y and z tried in turn at
/// each step. Each box's volume is a float, their sum is not rounded, and
/// the best is kept as a float, as the game's code has them: on a
/// symmetric mesh those last bits are what choose between equal cuts. The
/// first child holds the triangles whose middles are past the cut (in
/// their order), the second the rest; a cut leaving either side empty
/// halves the list instead.
pub fn build_triangle_tree(corners: &[Vec3], tris: &[[u16; 3]]) -> Vec<TriView> {
    fn bounds(corners: &[Vec3], tris: &[[u16; 3]]) -> (Vec3, Vec3) {
        tris.iter()
            .flat_map(|t| t.iter().map(|&i| corners[i as usize]))
            .fold((Vec3::MAX, Vec3::MIN), |(lo, hi), c| (lo.min(c), hi.max(c)))
    }
    fn edge(h: f32) -> f32 {
        let e = (2.0 * h).abs();
        if e <= 0.01 {
            0.01
        } else {
            e
        }
    }
    fn volume(half: Vec3) -> f32 {
        edge(half.x) * edge(half.y) * edge(half.z)
    }
    fn box_volume(corners: &[Vec3], tris: &[[u16; 3]]) -> f32 {
        let (lo, hi) = bounds(corners, tris);
        volume((hi - lo) * 0.5)
    }
    fn middle(corners: &[Vec3], t: &[u16; 3]) -> Vec3 {
        (corners[t[0] as usize] + corners[t[1] as usize] + corners[t[2] as usize]) * (1.0 / 3.0)
    }
    fn split(corners: &[Vec3], tris: &[[u16; 3]], axis: usize, at: f32) -> (Vec<[u16; 3]>, Vec<[u16; 3]>) {
        let (past, rest): (Vec<_>, Vec<_>) = tris.iter().partition(|t| middle(corners, t)[axis] > at);
        if past.is_empty() || rest.is_empty() {
            let m = tris.len() / 2;
            return (tris[..m].to_vec(), tris[m..].to_vec());
        }
        (past, rest)
    }
    fn node(corners: &[Vec3], tris: &[[u16; 3]], out: &mut Vec<TriView>) {
        if tris.len() == 1 {
            let [a, b, c] = tris[0].map(|i| corners[i as usize]);
            let mut normal = (b - a).cross(c - a).normalize();
            if normal.dot(a + b + c) < 0.0 {
                normal = -normal;
            }
            out.push(TriView::Leaf { normal, d: -normal.dot(a), corners: [a, b, c] });
            return;
        }
        let (lo, hi) = bounds(corners, tris);
        let half = (hi - lo) * 0.5;
        let (mut mn, mut mx) = (middle(corners, &tris[0]), middle(corners, &tris[0]));
        for t in tris {
            let m = middle(corners, t);
            mn = mn.min(m);
            mx = mx.max(m);
        }
        let spread = mx - mn;
        let mut axis = 0;
        let mut widest = 0.0;
        for a in 0..3 {
            if spread[a] > widest {
                widest = spread[a];
                axis = a;
            }
        }
        let at = |a: usize, step: usize| spread[a] / 20.0 * (step + 1) as f32 + mn[a];
        let cost = |a: usize, step: usize| {
            let (past, rest) = split(corners, tris, a, at(a, step));
            box_volume(corners, &rest) as f64 + box_volume(corners, &past) as f64
        };
        let (mut best_axis, mut best_step) = (axis, 3);
        let mut best = cost(axis, 3) as f32;
        for step in 0..18 {
            for a in 0..3 {
                let c = cost(a, step);
                if c < best as f64 {
                    best = c as f32;
                    best_axis = a;
                    best_step = step;
                }
            }
        }
        let (past, rest) = split(corners, tris, best_axis, at(best_axis, best_step));
        let me = out.len();
        out.push(TriView::Inner { key: volume(half), centre: (lo + hi) * 0.5, half, right: 0 });
        node(corners, &past, out);
        let right = out.len() as u32;
        if let TriView::Inner { right: r, .. } = &mut out[me] {
            *r = right;
        }
        node(corners, &rest, out);
    }
    let mut out = Vec::new();
    if !tris.is_empty() {
        node(corners, tris, &mut out);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn trunk_tree_is_the_game_s() {
        // Each trunk size's tree as the running game built it (Voodoo
        // Basin's 13, 17 and 20 ft trunks): its faces in tree order, by
        // corner, and the root's two children's keys.
        const XFIRST: [[u16; 3]; 32] = [
            [0, 1, 17], [0, 17, 16], [15, 0, 16], [15, 16, 31], [1, 2, 18], [1, 18, 17], [14, 15, 31], [14, 31, 30],
            [3, 4, 20], [3, 20, 19], [4, 5, 21], [4, 21, 20], [2, 3, 19], [2, 19, 18], [5, 6, 22], [5, 22, 21],
            [13, 14, 30], [13, 30, 29], [10, 11, 27], [10, 27, 26], [12, 13, 29], [12, 29, 28], [11, 12, 28], [11, 28, 27],
            [6, 7, 23], [6, 23, 22], [9, 10, 26], [9, 26, 25], [7, 8, 24], [7, 24, 23], [8, 9, 25], [8, 25, 24],
        ];
        const ZFIRST: [[u16; 3]; 32] = [
            [3, 4, 20], [3, 20, 19], [4, 5, 21], [4, 21, 20], [2, 3, 19], [2, 19, 18], [5, 6, 22], [5, 22, 21],
            [0, 1, 17], [0, 17, 16], [15, 0, 16], [15, 16, 31], [1, 2, 18], [1, 18, 17], [14, 15, 31], [14, 31, 30],
            [6, 7, 23], [6, 23, 22], [9, 10, 26], [9, 26, 25], [7, 8, 24], [7, 24, 23], [8, 9, 25], [8, 25, 24],
            [13, 14, 30], [13, 30, 29], [10, 11, 27], [10, 27, 26], [12, 13, 29], [12, 29, 28], [11, 12, 28], [11, 28, 27],
        ];
        for (height, order, keys) in [(13.0, &XFIRST, [1.34619, 11.0962]), (17.0, &ZFIRST, [1.76041, 14.5104]), (20.0, &XFIRST, [2.07107, 17.0711])] {
            let t = TrunkTree::new(0.5, height);
            let step = (std::f32::consts::TAU / 16.0) as f64;
            let corner = |i: u16| {
                let a = (i % 16) as f64 * step;
                Vec3::new((0.5 * a.cos()) as f32, if i < 16 { height } else { 0.0 }, (0.5 * a.sin()) as f32)
            };
            let leaves: Vec<[Vec3; 3]> = t.nodes.iter().filter_map(|n| if let TriView::Leaf { corners, .. } = n { Some(*corners) } else { None }).collect();
            assert_eq!(leaves.len(), 32);
            for (got, want) in leaves.iter().zip(order.iter()) {
                assert_eq!(*got, want.map(corner), "{height} ft trunk");
            }
            let TriView::Inner { key, right, .. } = t.node(0) else { panic!() };
            assert_eq!(key, height);
            let (TriView::Inner { key: a, .. }, TriView::Inner { key: b, .. }) = (t.node(1), t.node(right as usize)) else { panic!() };
            assert!((a - keys[0]).abs() < 1e-4 && (b - keys[1]).abs() < 1e-3, "{height}: {a} {b}");
        }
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
