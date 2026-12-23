//! Motocross Madness 2's bike physics, rebuilt from the game.
//!
//! See `engine/docs/physics.md` for the map of the original code this
//! follows. Units are feet, seconds and pounds; coordinates are the game's
//! (x right, y up, z forward, left-handed).

pub mod ai;
pub mod bike;
mod shared_hull;
pub mod bump;
pub mod camera;
pub mod career;
pub mod collision;
pub mod computer;
pub mod drivetrain;
pub mod fastmath;
pub mod procedural;
pub mod race;
pub mod spec;
pub mod stunt;
pub mod sweep;
pub mod terrain;
mod thrust;
pub mod tune;
pub mod wreck;

pub use bike::{Bike, Controls, Crash};
pub use spec::Spec;
pub use tune::Tune;

use glam::Vec3;

/// What the bike stands on: the track's terrain and its solid objects.
pub trait Ground {
    /// The terrain's height under `x`, `z` and its surface normal.
    fn terrain(&self, x: f32, z: f32) -> (f32, Vec3);

    /// Where a bike set down at `x`, `z` stands: the terrain, or a floor or
    /// bridge over it that the course runs on.
    fn stand(&self, x: f32, z: f32) -> f32 {
        self.terrain(x, z).0
    }

    /// The world's width and depth, ft, when riding off its edge throws
    /// the rider back (not in Supercross, 0x48edd0).
    fn edge(&self) -> Option<(f32, f32)> {
        None
    }

    /// The deepest touch of a sphere with the track's solid objects.
    fn solid(&self, _centre: Vec3, _radius: f32) -> Option<collision::Hit> {
        None
    }

    /// The first solid face a point moving from `from` to `to` passes
    /// through from its front (the bike's collision points, 0x428ae0).
    fn crossing(&self, _from: Vec3, _to: Vec3) -> Option<collision::Crossing> {
        None
    }

    /// Whether any solid object could touch a sphere at `centre` with
    /// `radius`: false only when no solid is anywhere near it. The
    /// default says yes, so a ground without a solid world keeps the
    /// old behaviour; a world-backed ground answers from its solids,
    /// which lets the bikes skip sweeping every hull point when they
    /// are out on open track with nothing near them.
    fn solids_near(&self, _centre: Vec3, _radius: f32) -> bool {
        true
    }

    /// The game's sweep of a hull's point tree against every object near
    /// (0x436720): `None` from a ground without the objects' trees, and
    /// the bike then sweeps its points one by one through
    /// [`Ground::crossing`].
    fn sweep(
        &self,
        _points: &sweep::PointTree,
        _now: sweep::Pose,
        _was: sweep::Pose,
        _centre: Vec3,
        _reach: f32,
    ) -> Option<Vec<collision::Swept>> {
        None
    }

    /// The tyres' braking, side and cornering grip on the surface at a
    /// point (`[TerrainZoneN] SurfaceFriction`, tyre+0x144).
    fn friction(&self, _at: Vec3) -> f32 {
        1.0
    }

    /// The rear's grip under power there (`SurfaceTraction`, tyre+0x284,
    /// 0x519670). Only the Ski Lodge's snow sets either below 1.
    fn traction(&self, _at: Vec3) -> f32 {
        1.0
    }
}

/// Flat ground at y = 0, for tests.
#[derive(Debug, Clone, Copy, Default)]
pub struct Flat;

impl Ground for Flat {
    fn terrain(&self, _x: f32, _z: f32) -> (f32, Vec3) {
        (0.0, Vec3::Y)
    }
}
