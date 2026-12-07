//! A rider's clothes fluttering in the rush of air (the enhanced drawing's
//! `flap`): only the picture, the riding never sees it.
//!
//! The usual cheap trick of games' flags and capes, done in the vertex
//! shader (objects.wgsl `cloth_flutter`): each vertex carries how freely
//! it moves, worked out here once as the model loads, and the shader
//! ripples it along its normal and pulls it a little back, harder and
//! faster the faster the rider goes. No cloth is simulated, so it costs a
//! few sums a vertex and nothing on the CPU.
//!
//! The weights are painted from the rider's joints: the jersey's body and
//! sleeves move most, the pants a little, and the helmet, gloves and
//! boots not at all. Every bit fades to still near a joint, where two
//! parts of the rider meet, so the parts stay closed at their seams.

use glam::Vec3;
use mm2_formats::slb;

/// How freely each of the rider's parts flutters at most, by its frame's
/// name (the original's `Rider02.slb` names, which the free and MM1
/// riders share).
const PARTS: [(&str, f32); 7] = [
    // The jersey: its body billows, its sleeves flap.
    ("LwrTorso", 1.0),
    ("UprTorso", 0.85),
    ("UprArmL", 0.8),
    ("UprArmR", 0.8),
    ("LwrArmL", 0.35),
    ("LwrArmR", 0.35),
    // The pants, looser over the thighs.
    ("Pelvis", 0.3),
];
const LEGS: [&str; 2] = ["UprLegL", "UprLegR"];
const LEG: f32 = 0.45;

/// Within this of a joint, ft, a vertex is still; it is free from the
/// second on.
const STILL: f32 = 0.08;
const FREE: f32 = 0.38;

/// A rider's joints, to weigh its vertices by.
#[derive(Default)]
pub struct Cloth {
    /// Each frame's own weight, and the joints around it: where it hangs
    /// from its parent and where its children hang from it (model space).
    frames: Vec<(f32, Vec<Vec3>)>,
}

impl Cloth {
    /// The rider in `model`'s joints, or nothing for a model that is not
    /// a rider (one without the rider's torso).
    pub fn new(model: &slb::Model) -> Cloth {
        let named = |n: &str| model.frames.iter().any(|f| f.name.eq_ignore_ascii_case(n));
        if !named("UprTorso") || !named("LwrTorso") {
            return Cloth::default();
        }
        let world = model.world_matrices();
        let at = |i: usize| world.get(i).map_or(Vec3::ZERO, |m| Vec3::new(m[12], m[13], m[14]));
        let frames = model
            .frames
            .iter()
            .enumerate()
            .map(|(i, f)| {
                let weight = PARTS
                    .iter()
                    .find(|p| p.0.eq_ignore_ascii_case(&f.name))
                    .map(|p| p.1)
                    .or_else(|| LEGS.iter().any(|l| l.eq_ignore_ascii_case(&f.name)).then_some(LEG))
                    .unwrap_or(0.0);
                let mut joints = vec![at(i)];
                joints.extend(model.frames.iter().enumerate().filter(|(_, c)| c.parent == Some(i)).map(|(c, _)| at(c)));
                (weight, joints)
            })
            .collect();
        Cloth { frames }
    }

    pub fn is_empty(&self) -> bool {
        self.frames.is_empty()
    }
}

/// How freely the rider's vertex at `position` (model space) on frame
/// `frame` flutters, 0 to 1.
pub fn weight(cloth: &Cloth, frame: usize, position: Vec3) -> f32 {
    let Some((weight, joints)) = cloth.frames.get(frame) else {
        return 0.0;
    };
    if *weight <= 0.0 {
        return 0.0;
    }
    let near = joints.iter().map(|j| j.distance(position)).fold(f32::MAX, f32::min);
    weight * smoothstep(STILL, FREE, near)
}

fn smoothstep(a: f32, b: f32, x: f32) -> f32 {
    let t = ((x - a) / (b - a)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

/// How hard the air rushes past a rider going `speed` ft/s, 0 to 1: still
/// at a walk, full from about 60 mph.
pub fn air(speed: f32) -> f32 {
    smoothstep(12.0, 90.0, speed.abs())
}

/// The share of a node's see-through mark the rush of air rides in
/// (objects.wgsl AIR_SHARE): under a quarter, so the mark's tests read as
/// before.
pub const AIR_SHARE: f32 = 0.24;

/// The rush of air past a rider moving at `velocity` (drawing
/// coordinates, ft/s), packed for the shader (objects.wgsl `cloth_air`):
/// how hard (6 bits), and the way it is going as a heading (6 bits) and a
/// climb (4 bits), in a fraction of [`AIR_SHARE`]. 0 for still air.
pub fn pack(velocity: Vec3) -> f32 {
    let speed = velocity.length();
    let a = (air(speed) * 63.0).round();
    if a < 1.0 {
        return 0.0;
    }
    let d = velocity / speed;
    let heading = ((d.x.atan2(d.z) / std::f32::consts::TAU).rem_euclid(1.0) * 64.0).round() % 64.0;
    let climb = ((d.y.clamp(-1.0, 1.0).asin() / std::f32::consts::PI + 0.5) * 15.0).round();
    let q = a + heading * 64.0 + climb * 4096.0;
    q / 65536.0 * AIR_SHARE
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn air_grows_with_speed() {
        assert_eq!(air(0.0), 0.0);
        assert_eq!(air(5.0), 0.0);
        assert!(air(40.0) > 0.1 && air(40.0) < 0.6);
        assert_eq!(air(120.0), 1.0);
    }

    #[test]
    fn packs_under_the_share() {
        assert_eq!(pack(Vec3::ZERO), 0.0);
        for v in [Vec3::new(0.0, 0.0, 100.0), Vec3::new(-80.0, -60.0, -5.0), Vec3::new(0.0, 100.0, 0.0)] {
            let p = pack(v);
            assert!(p > 0.0 && p < AIR_SHARE, "{v} {p}");
            // The shader's mark tests still read: plain, ghost, unseen.
            assert!(p < 0.5 && 1.0 + p < 1.5);
            let q = (p / AIR_SHARE * 65536.0).round() as u32;
            assert_eq!(q & 63, 63);
        }
    }

    #[test]
    fn still_at_the_joints() {
        let cloth = Cloth { frames: vec![(1.0, vec![Vec3::ZERO, Vec3::new(0.0, 1.0, 0.0)])] };
        assert_eq!(weight(&cloth, 0, Vec3::new(0.0, 0.02, 0.0)), 0.0);
        assert!(weight(&cloth, 0, Vec3::new(0.4, 0.5, 0.0)) > 0.99);
        // A frame it does not know is still.
        assert_eq!(weight(&cloth, 3, Vec3::ZERO), 0.0);
    }
}
