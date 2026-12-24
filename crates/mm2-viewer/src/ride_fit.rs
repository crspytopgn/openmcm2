//! A rider on another game's bike: the second game's rider (or the free
//! pack's) on the first game's bike, or the first game's rider on the
//! second game's. Each game's rider motions put the seat, the grips and
//! the pegs where its own bike has them: the first game's bike has its
//! bars higher and 0.4 ft further forward, and its seat and pegs lower
//! and further forward, so the second game's rider sat above the seat
//! with his hands behind the bars. Here the rider keeps his own motions,
//! moved onto the other bike: the whole body by the difference between
//! the two games' pegs, and each arm and leg bent (two-bone IK) so the hand
//! or foot goes by the difference between their grips or pegs. Where
//! each game has them is read from its own rider in its own straight
//! seated pose (`Turn2D`'s first frame), so nothing here is guessed.

use crate::mm1_rides::NamedMotion;
use glam::{Mat4, Quat, Vec3};
use mm2_formats::anim::{Key, Motion};
use mm2_formats::slb::Model;

/// The joints that touch the bike: the pelvis (the seat), the hands (the
/// grips) and the feet (the pegs).
const TOUCH: [&str; 5] = ["Pelvis", "HandL", "HandR", "FootL", "FootR"];
/// Each limb: upper, lower and the end that touches the bike.
const LIMBS: [[&str; 3]; 4] = [
    ["UprArmL", "LwrArmL", "HandL"],
    ["UprArmR", "LwrArmR", "HandR"],
    ["UprLegL", "LwrLegL", "FootL"],
    ["UprLegR", "LwrLegR", "FootR"],
];

/// Where a game's rider touches its bike, in the bike's space: pelvis,
/// left and right hand, left and right foot (as [`TOUCH`]).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Contacts(pub [Vec3; 5]);

/// The bare lower-case name of an animated model (`uirider`).
fn stem(model: &str) -> String {
    let file = model.rsplit(['/', '\\']).next().unwrap_or(model);
    file.rsplit_once('.')
        .map_or(file, |(s, _)| s)
        .to_ascii_lowercase()
}

/// Whether an animated model is a rider on a bike, riding or in the
/// menus: the second game's, the pack's or the first game's (not the
/// podium's winner or the ghost).
pub fn is_rider(model: &str) -> bool {
    match crate::freepack::animated(model) {
        Some((template, _)) => matches!(template, "Rider.mcf" | "UIRider.mcf"),
        None => matches!(stem(model).as_str(), "rider" | "uirider"),
    }
}

/// Whether an animated model is the first game's bike or rider.
pub fn is_mm1(model: &str) -> bool {
    crate::freepack::animated(model).is_some_and(|(_, shape)| crate::mm1_rides::is_shape(&shape))
}

/// Whether an animated model is the menus' turning one (`uihonda.mcf`).
pub fn in_menus(model: &str) -> bool {
    stem(model).starts_with("ui")
}

/// Whether `animations[i]` is a bike and its rider (each rider is placed
/// right after its bike), or that rider, from different games: one the
/// first game's and the other not.
pub fn mixed(animations: &[mm2_formats::scn::Animation], i: usize) -> bool {
    let pair = |bike: usize| {
        let (Some(b), Some(r)) = (animations.get(bike), animations.get(bike + 1)) else {
            return false;
        };
        !is_rider(&b.model) && is_rider(&r.model) && is_mm1(&b.model) != is_mm1(&r.model)
    };
    match animations.get(i) {
        Some(a) if is_rider(&a.model) => i > 0 && pair(i - 1),
        Some(_) => pair(i),
        None => false,
    }
}

/// The motions where the rider is off the bike (thrown in a crash, or the
/// Kahuna's dump), which stay as they are, and the free rider's bind pose.
fn off_the_bike(name: &str) -> bool {
    let n = name.to_ascii_lowercase();
    n.starts_with("fall")
        || n.contains("hit")
        || n.ends_with("over")
        || n == "endo"
        || n.contains("kahuna")
        || n == crate::skin::BIND_MOTION.to_ascii_lowercase()
}

fn index(model: &Model, name: &str) -> Option<usize> {
    model
        .frames
        .iter()
        .position(|f| f.name.eq_ignore_ascii_case(name))
}

fn key_matrix(k: &Key) -> Mat4 {
    crate::objects::orientation(k.look, k.up, Vec3::ONE, k.position)
}

/// The model's frames placed by one frame of keys: each joint's own place
/// on its parent, and in the model's space.
fn pose(model: &Model, keys: &[Key]) -> (Vec<Mat4>, Vec<Mat4>) {
    let mut local: Vec<Mat4> = model
        .frames
        .iter()
        .map(|f| Mat4::from_cols_array(&f.matrix))
        .collect();
    for k in keys {
        if let Some(m) = local.get_mut(k.frame) {
            *m = key_matrix(k);
        }
    }
    let world = worlds(model, &local);
    (local, world)
}

fn worlds(model: &Model, local: &[Mat4]) -> Vec<Mat4> {
    let mut world: Vec<Mat4> = Vec::with_capacity(local.len());
    for (i, l) in local.iter().enumerate() {
        let w = match model.frames[i].parent {
            Some(p) if p < i => world[p] * *l,
            _ => *l,
        };
        world.push(w);
    }
    world
}

/// Where `model`, in the straight seated pose of `motions`
/// (`Turn2D`'s first frame), touches its bike.
pub fn contacts(model: &Model, motions: &[NamedMotion]) -> Option<Contacts> {
    let seated = motions
        .iter()
        .find(|m| m.0.eq_ignore_ascii_case("Turn2D"))?;
    let (_, world) = pose(model, seated.1.frames.first()?);
    let mut at = [Vec3::ZERO; 5];
    for (a, name) in at.iter_mut().zip(TOUCH) {
        *a = world.get(index(model, name)?)?.w_axis.truncate();
    }
    Some(Contacts(at))
}

/// Turns `v` onto `w`, both from the same point.
fn turn(v: Vec3, w: Vec3) -> Quat {
    match (v.try_normalize(), w.try_normalize()) {
        (Some(a), Some(b)) => Quat::from_rotation_arc(a, b),
        _ => Quat::IDENTITY,
    }
}

/// Bends one limb (`upper`, `lower`, `end`) so its end reaches `target`,
/// its bones keeping their lengths and the knee or elbow bending the way
/// it already does.
fn reach(model: &Model, local: &mut [Mat4], [upper, lower, end]: [usize; 3], target: Vec3) {
    let world = worlds(model, local);
    let a = world[upper].w_axis.truncate();
    let b = world[lower].w_axis.truncate();
    let c = world[end].w_axis.truncate();
    let (l1, l2) = (a.distance(b), b.distance(c));
    let to = target - a;
    let Some(u) = to.try_normalize() else { return };
    if l1 < 1e-4 || l2 < 1e-4 {
        return;
    }
    let d = to.length().clamp((l1 - l2).abs() + 1e-3, l1 + l2 - 1e-3);
    // The bend's side: where the elbow or knee is now, off the line.
    let side = (b - a) - u * (b - a).dot(u);
    let Some(v) = side
        .try_normalize()
        .or_else(|| (c - a).cross(Vec3::X).try_normalize())
    else {
        return;
    };
    let x = (l1 * l1 + d * d - l2 * l2) / (2.0 * d);
    let h = (l1 * l1 - x * x).max(0.0).sqrt();
    let b2 = a + u * x + v * h;
    let c2 = a + u * d;
    // The upper bone turns about its joint so the elbow comes to b2,
    let q1 = turn(b - a, b2 - a);
    // and the lower one, so turned, about the elbow so the end comes to c2.
    let q2 = turn(q1 * (c - b), c2 - b2);
    let rot = |m: Mat4, q: Quat| {
        let p = m.w_axis;
        let mut r = Mat4::from_quat(q) * m;
        r.w_axis = p;
        r
    };
    let parent = |i: usize| model.frames[i].parent.map_or(Mat4::IDENTITY, |p| world[p]);
    let upper_world = rot(world[upper], q1);
    let mut lower_world = rot(world[lower], q2 * q1);
    lower_world.w_axis = b2.extend(1.0);
    local[upper] = parent(upper).inverse() * upper_world;
    local[lower] = upper_world.inverse() * lower_world;
}

/// Each frame in the model's space, from its place on its parent
/// (`parent` names each frame's).
pub fn worlds_in(parent: &dyn Fn(usize) -> Option<usize>, local: &[Mat4]) -> Vec<Mat4> {
    fn at(i: usize, parent: &dyn Fn(usize) -> Option<usize>, local: &[Mat4], world: &mut [Option<Mat4>], depth: usize) -> Mat4 {
        if let Some(m) = world[i] {
            return m;
        }
        let m = match parent(i) {
            Some(p) if p < local.len() && depth < local.len() => at(p, parent, local, world, depth + 1) * local[i],
            _ => local[i],
        };
        world[i] = Some(m);
        m
    }
    let mut world = vec![None; local.len()];
    (0..local.len()).map(|i| at(i, parent, local, &mut world, 0)).collect()
}

/// As `reach`, for any frames whose parents `parent` names.
pub fn reach_in(parent: &dyn Fn(usize) -> Option<usize>, local: &mut [Mat4], [upper, lower, end]: [usize; 3], target: Vec3) {
    let world = worlds_in(parent, local);
    let a = world[upper].w_axis.truncate();
    let b = world[lower].w_axis.truncate();
    let c = world[end].w_axis.truncate();
    let (l1, l2) = (a.distance(b), b.distance(c));
    let to = target - a;
    let Some(u) = to.try_normalize() else { return };
    if l1 < 1e-4 || l2 < 1e-4 {
        return;
    }
    let d = to.length().clamp((l1 - l2).abs() + 1e-3, l1 + l2 - 1e-3);
    // The bend's side: where the elbow or knee is now, off the line.
    let side = (b - a) - u * (b - a).dot(u);
    let Some(v) = side
        .try_normalize()
        .or_else(|| (c - a).cross(Vec3::X).try_normalize())
    else {
        return;
    };
    let x = (l1 * l1 + d * d - l2 * l2) / (2.0 * d);
    let h = (l1 * l1 - x * x).max(0.0).sqrt();
    let b2 = a + u * x + v * h;
    let c2 = a + u * d;
    // The upper bone turns about its joint so the elbow comes to b2,
    let q1 = turn(b - a, b2 - a);
    // and the lower one, so turned, about the elbow so the end comes to c2.
    let q2 = turn(q1 * (c - b), c2 - b2);
    let rot = |m: Mat4, q: Quat| {
        let p = m.w_axis;
        let mut r = Mat4::from_quat(q) * m;
        r.w_axis = p;
        r
    };
    let parent_of = |i: usize| parent(i).filter(|&p| p < world.len()).map_or(Mat4::IDENTITY, |p| world[p]);
    let upper_world = rot(world[upper], q1);
    let mut lower_world = rot(world[lower], q2 * q1);
    lower_world.w_axis = b2.extend(1.0);
    local[upper] = parent_of(upper).inverse() * upper_world;
    local[lower] = upper_world.inverse() * lower_world;
}

/// How far the pelvis drops at a full landing squat, ft, and how far the
/// body leans forward over the bars then, rad.
const SQUAT_DROP: f32 = 0.6;
const SQUAT_LEAN: f32 = 0.3;

/// A riding rider's joints for the landing squat: the pelvis, the lower
/// torso and each limb (as [`LIMBS`]).
#[derive(Debug, Clone, Copy)]
pub struct SquatRig {
    pelvis: usize,
    torso: usize,
    limbs: [[usize; 3]; 4],
}

impl SquatRig {
    /// The joints by name (`named` finds a frame), if the rider has all.
    pub fn new(named: &dyn Fn(&str) -> Option<usize>) -> Option<SquatRig> {
        let mut limbs = [[0; 3]; 4];
        for (ids, names) in limbs.iter_mut().zip(LIMBS) {
            for (id, name) in ids.iter_mut().zip(names) {
                *id = named(name)?;
            }
        }
        Some(SquatRig { pelvis: named("Pelvis")?, torso: named("LwrTorso")?, limbs })
    }

    /// Squats the posed rider (`local`, each frame on its parent) by
    /// `amount` (0 to 1) as a rider soaks up a landing: the pelvis drops,
    /// the body leans a little over the bars, and the knees and elbows
    /// bend (two-bone IK) so the feet stay on the pegs and the hands on
    /// the grips.
    pub fn squat(&self, parent: &dyn Fn(usize) -> Option<usize>, local: &mut [Mat4], amount: f32) {
        let amount = amount.clamp(0.0, 1.0);
        if amount <= 1e-3 || local.len() <= self.limbs.iter().flatten().chain([&self.pelvis, &self.torso]).copied().max().unwrap_or(0) {
            return;
        }
        let world = worlds_in(parent, local);
        let ends: Vec<Vec3> = self.limbs.iter().map(|l| world[l[2]].w_axis.truncate()).collect();
        let place = |i: usize, w: Mat4, local: &mut [Mat4], world: &[Mat4]| {
            let up = parent(i).filter(|&p| p < world.len()).map_or(Mat4::IDENTITY, |p| world[p]);
            local[i] = up.inverse() * w;
        };
        // The pelvis down.
        let mut pelvis = world[self.pelvis];
        pelvis.w_axis -= Vec3::Y.extend(0.0) * SQUAT_DROP * amount;
        place(self.pelvis, pelvis, local, &world);
        // The body forward, toward the hands, about the lower torso.
        let world = worlds_in(parent, local);
        let hands = (ends[0] + ends[1]) * 0.5;
        let hip = world[self.torso].w_axis.truncate();
        let forward = if hands.z >= hip.z { 1.0 } else { -1.0 };
        let q = Mat4::from_translation(hip) * Mat4::from_rotation_x(SQUAT_LEAN * amount * forward) * Mat4::from_translation(-hip);
        place(self.torso, q * world[self.torso], local, &world);
        for (ids, end) in self.limbs.iter().zip(ends) {
            reach_in(parent, local, *ids, end);
        }
    }
}

fn key_of(frame: usize, m: Mat4) -> Key {
    Key {
        frame,
        look: m.z_axis.truncate().into(),
        up: m.y_axis.truncate().into(),
        position: m.w_axis.truncate().into(),
    }
}

/// `motions` of `model`, whose rider touches its bike at `from`, moved so
/// it touches the bike at `to`: the body by the pegs' difference, the
/// hands and feet by the grips' and pegs'. The motions where the rider is
/// off the bike stay as they are.
pub fn refit(
    motions: Vec<NamedMotion>,
    model: &Model,
    from: Contacts,
    to: Contacts,
) -> Vec<NamedMotion> {
    let by: Vec<Vec3> = to.0.iter().zip(from.0).map(|(t, f)| *t - f).collect();
    // The rider goes with the pegs, not the seat: how high each game's
    // rider sits is his riding style (the second game's crouches higher
    // over its seat than the first game's), and moved to the other's
    // seat the first game's rider stood up off the second game's bike.
    let pegs = (by[3] + by[4]) * 0.5;
    let body = Vec3::new(0.0, pegs.y, pegs.z);
    let Some(pelvis) = index(model, "Pelvis") else {
        return motions;
    };
    let limbs: Vec<([usize; 3], Vec3)> = LIMBS
        .iter()
        .filter_map(|names| {
            let ids = [
                index(model, names[0])?,
                index(model, names[1])?,
                index(model, names[2])?,
            ];
            let at = TOUCH
                .iter()
                .position(|t| t.eq_ignore_ascii_case(names[2]))?;
            Some((ids, by[at]))
        })
        .collect();
    let moved: Vec<usize> = std::iter::once(pelvis)
        .chain(limbs.iter().flat_map(|(ids, _)| [ids[0], ids[1]]))
        .collect();
    motions
        .into_iter()
        .map(|(name, motion, fps, looping)| {
            if off_the_bike(&name) {
                return (name, motion, fps, looping);
            }
            let frames = motion
                .frames
                .iter()
                .map(|keys| {
                    let (mut local, world) = pose(model, keys);
                    // Where each limb's end was, before the pelvis moves.
                    let ends: Vec<Vec3> = limbs
                        .iter()
                        .map(|(ids, _)| world[ids[2]].w_axis.truncate())
                        .collect();
                    let seat = world[pelvis].w_axis.truncate() + body;
                    let parent = model.frames[pelvis]
                        .parent
                        .map_or(Mat4::IDENTITY, |p| world[p]);
                    local[pelvis].w_axis =
                        (parent.inverse() * seat.extend(1.0)).truncate().extend(1.0);
                    for ((ids, shift), end) in limbs.iter().zip(ends) {
                        reach(model, &mut local, *ids, end + *shift);
                    }
                    // Every key as it was, the moved joints' remade (and
                    // keyed in every frame, so the frames line up).
                    let mut out: Vec<Key> = keys
                        .iter()
                        .filter(|k| !moved.contains(&k.frame))
                        .copied()
                        .collect();
                    out.extend(moved.iter().map(|&j| key_of(j, local[j])));
                    out.sort_by_key(|k| k.frame);
                    out
                })
                .collect();
            (name, Motion { frames }, fps, looping)
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use mm2_formats::slb::Frame;

    fn frame(name: &str, parent: Option<usize>, at: [f32; 3]) -> Frame {
        let mut m = Mat4::from_translation(Vec3::from(at)).to_cols_array();
        m[15] = 1.0;
        Frame {
            name: name.into(),
            matrix: m,
            parent,
        }
    }

    /// A stick rider: pelvis, one arm and one leg each side.
    fn rider() -> Model {
        let frames = vec![
            frame("Pelvis", None, [0.0, 3.0, 0.0]),
            frame("UprArmL", Some(0), [-0.5, 1.5, 0.0]),
            frame("LwrArmL", Some(1), [0.0, -0.8, 0.5]),
            frame("HandL", Some(2), [0.0, 0.0, 0.8]),
            frame("UprArmR", Some(0), [0.5, 1.5, 0.0]),
            frame("LwrArmR", Some(4), [0.0, -0.8, 0.5]),
            frame("HandR", Some(5), [0.0, 0.0, 0.8]),
            frame("UprLegL", Some(0), [-0.3, 0.0, 0.0]),
            frame("LwrLegL", Some(7), [0.0, -0.8, 0.6]),
            frame("FootL", Some(8), [0.0, -1.2, -0.3]),
            frame("UprLegR", Some(0), [0.3, 0.0, 0.0]),
            frame("LwrLegR", Some(10), [0.0, -0.8, 0.6]),
            frame("FootR", Some(11), [0.0, -1.2, -0.3]),
        ];
        Model {
            frames,
            materials: Vec::new(),
            lods: Vec::new(),
        }
    }

    fn still(model: &Model, name: &str) -> NamedMotion {
        let keys = model
            .frames
            .iter()
            .enumerate()
            .map(|(i, f)| key_of(i, Mat4::from_cols_array(&f.matrix)))
            .collect();
        (name.into(), Motion { frames: vec![keys] }, 15.0, true)
    }

    #[test]
    fn hands_and_feet_reach_the_other_bike() {
        let model = rider();
        let motions = vec![still(&model, "Turn2D"), still(&model, "Fall01")];
        let from = contacts(&model, &motions).unwrap();
        // The other bike: seat 0.25 lower and 0.25 on (which the rider
        // doesn't follow), grips 0.4 on and
        // 0.1 wider, pegs 0.2 on.
        let mut to = from;
        to.0[0] += Vec3::new(0.0, -0.25, 0.25);
        to.0[1] += Vec3::new(-0.1, 0.0, 0.4);
        to.0[2] += Vec3::new(0.1, 0.0, 0.4);
        to.0[3] += Vec3::new(0.0, 0.0, 0.2);
        to.0[4] += Vec3::new(0.0, 0.0, 0.2);
        let fitted = refit(motions, &model, from, to);
        let got = contacts(&model, &fitted).unwrap();
        for (g, t) in got.0.iter().zip(to.0).skip(1) {
            assert!(g.distance(t) < 1e-3, "{g} vs {t}");
        }
        // The body goes with the pegs, not the seat.
        assert!(got.0[0].distance(from.0[0] + Vec3::new(0.0, 0.0, 0.2)) < 1e-4);
        // Thrown off the bike, the fall is as it was.
        let (_, fall) = pose(&model, &fitted[1].1.frames[0]);
        assert!(fall[0].w_axis.truncate().distance(from.0[0]) < 1e-5);
    }

    #[test]
    fn bones_keep_their_lengths() {
        let model = rider();
        let motions = vec![still(&model, "Turn2D")];
        let from = contacts(&model, &motions).unwrap();
        let mut to = from;
        to.0[1] += Vec3::new(0.0, 0.2, 0.3);
        let fitted = refit(motions.clone(), &model, from, to);
        let (_, before) = pose(&model, &motions[0].1.frames[0]);
        let (_, after) = pose(&model, &fitted[0].1.frames[0]);
        let len = |w: &[Mat4], a: usize, b: usize| w[a].w_axis.distance(w[b].w_axis);
        for (a, b) in [(1, 2), (2, 3)] {
            assert!((len(&before, a, b) - len(&after, a, b)).abs() < 1e-4);
        }
    }
}
