//! Track objects: the static models a scene places, baked into one mesh,
//! and its animated models, whose parts move with their motions. Drawn in
//! one call per texture.

use crate::hires::{self, HiRes, Image};
use crate::morph::Morphs;
use crate::skin::Skin;
use crate::renderer::from_game;
use bytemuck::{Pod, Zeroable};
use glam::{Mat4, Vec2, Vec3, Vec4};
use mm2_formats::anim::{Mcf, Motion};
use mm2_formats::scn::{Animation, Lighting, Placement};
use mm2_formats::trn::Texture;
use mm2_formats::{rs2, slb, texture};
use std::collections::HashMap;
use std::sync::Arc;
use wgpu::util::DeviceExt;

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
pub struct Vertex {
    position: [f32; 3],
    /// Half floats, the fourth unused: 4 bytes a vertex less than full
    /// ones, which keeps the biggest tracks' objects inside what older
    /// Intel graphics on OpenGL can take (openmcm2 #192). (A far tree's
    /// billboard keeps its corner's offset here, in ft.)
    normal: [u16; 4],
    uv: [f32; 2],
    color: [u8; 4],
    /// Which transform in the node buffer moves this vertex; 0 is the
    /// identity used by static objects. The top two bits say how it is
    /// lit: [`UNLIT`] or [`PLANT`].
    node: u32,
}

/// A vertex normal as [`Vertex`] keeps it.
fn pack_normal(n: [f32; 3]) -> [u16; 4] {
    let h = |x: f32| half::f16::from_f32(x).to_bits();
    [h(n[0]), h(n[1]), h(n[2]), 0]
}

impl Vertex {
    fn normal(&self) -> Vec3 {
        let f = |b: u16| half::f16::from_bits(b).to_f32();
        Vec3::new(f(self.normal[0]), f(self.normal[1]), f(self.normal[2]))
    }
}

/// A vertex's extras for the enhanced drawing only, in a buffer of their
/// own so the game's look uploads no more than it did: a moving model's
/// normal smoothed over its neighbours' (zero for others), and a plant's
/// height above its foot and a phase of its own, for swaying in the wind.
/// (In the one buffer they took a big track's objects past 256 MB, which
/// hung older Intel graphics on OpenGL, openmcm2 #19.)
#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
pub struct Extra {
    smooth: [f32; 3],
    sway: [f32; 2],
}

/// A vertex of a model with `UseLighting=F`: its stored colour only.
const UNLIT: u32 = 1 << 31;
/// A vertex of an eco-system plant: lit with the sun level (0x4577d0).
const PLANT: u32 = 1 << 30;
/// A vertex of the Real helmet cam's own arms (ObjectMesh::own_arms),
/// drawn only from its rider's eyes.
const OWN: u32 = 1 << 28;
const NODE: u32 = OWN - 1;
/// The mark of a frame kept in the picture while the rest of its model
/// is left out, or of a bike whose rider's own arms are drawn
/// (objects.wgsl left_out).
const KEPT_MARK: f32 = 0.5;
/// The mark of a rider left out of the picture while its own arms are
/// drawn.
const OWN_REST_MARK: f32 = 2.5;
/// The Real helmet cam's own arms: each glove a fist round its grip on
/// the bike, the grip's end this far in and its length, ft; each arm an
/// upper arm and forearm of the rider's lengths, ft, from its shoulder;
/// and along each (0 one end, 1 the other) its rings' places and radii, ft.
const OWN_GLOVE_IN: f32 = 0.03;
const OWN_GLOVE_LONG: f32 = 0.4;
const OWN_UPPER_ARM: f32 = 1.1;
const OWN_FOREARM: f32 = 0.9;
/// Each wrist from the middle of its fist, ft: behind the bar and a little
/// above it, the knuckles over the top as a rider holds on.
const OWN_WRIST: Vec3 = Vec3::new(0.0, 0.06, -0.14);
/// The least a grip is from its shoulder, of a whole arm's length.
const OWN_ARM_FOLDED: f32 = 0.8;
/// Each shoulder moved out and back from the rider's, ft: seen from the
/// eyes just above, the arms would point at them, end on.
const OWN_SHOULDER_SHIFT: Vec2 = Vec2::new(0.35, 0.3);
/// How much more than the neck the shoulders drop toward the bars on a
/// landing or a bump.
const OWN_SINK: f32 = 5.0;
/// How near the eyes an elbow comes before it drops, ft.
const OWN_ELBOW_CLEAR: f32 = 1.1;
/// Which way the elbows point, out and up (a rider's elbows-up stance).
const OWN_ELBOW_OUT: Vec2 = Vec2::new(1.0, 0.25);
/// A ring along an arm: where (0 one joint, 1 the next), its radius, ft,
/// and how oval (wider out toward the elbow's side, flatter across).
type OwnRing = (f32, f32, f32);
/// The upper arm: round at the shoulder, the biceps' swell, rounded off
/// over the elbow.
const OWN_UPPER_RINGS: [OwnRing; 8] = [(-0.1, 0.1, 0.0), (-0.04, 0.15, 0.0), (0.1, 0.165, 0.0), (0.45, 0.16, 0.06), (0.8, 0.135, 0.04), (0.98, 0.12, 0.0), (1.06, 0.1, 0.0), (1.11, 0.06, 0.0)];
/// The forearm: a rounded elbow, the muscle's swell just below it, flat
/// and narrowing to the wrist.
const OWN_FORE_RINGS: [OwnRing; 8] = [(-0.11, 0.06, 0.0), (-0.07, 0.1, 0.0), (0.0, 0.12, 0.05), (0.2, 0.135, 0.12), (0.45, 0.12, 0.15), (0.75, 0.095, 0.18), (0.92, 0.08, 0.2), (1.0, 0.075, 0.2)];
/// The glove's cuff, over the sleeve's end.
const OWN_CUFF_RINGS: [OwnRing; 5] = [(0.8, 0.085, 0.15), (0.83, 0.1, 0.15), (0.9, 0.1, 0.15), (1.0, 0.095, 0.15), (1.06, 0.08, 0.1)];
/// Along each glove (0 its inner end, 1 its outer): each ring's place and
/// radius, ft, rounded at both ends.
/// The fist along its grip (0 inner end, 1 outer): place, radius, ft, and
/// how far it rises over the bar to the knuckles (of OWN_FIST_SHIFT).
const OWN_GLOVE: [(f32, f32, f32); 8] = [(0.0, 0.05, 0.3), (0.06, 0.1, 0.6), (0.2, 0.12, 1.0), (0.4, 0.125, 1.0), (0.6, 0.125, 1.0), (0.8, 0.12, 0.9), (0.94, 0.1, 0.6), (1.0, 0.05, 0.3)];
/// The fist's shape: higher than deep, its middle up and back over the
/// bar (fingers round it, knuckles on top).
const OWN_FIST: Vec2 = Vec2::new(1.12, 0.9);
const OWN_FIST_SHIFT: Vec3 = Vec3::new(0.0, 0.025, -0.02);
/// Corners round each of its rings.
const OWN_SIDES: usize = 14;

/// A block's bounds and indices.
type Block = (Vec3, Vec3, std::ops::Range<u32>);

/// How far a monster truck reaches from its middle, wheels and all, ft.
const TRUCK_REACH: f32 = 18.0;
/// The still objects' blocks are this many ft a side.
const BLOCK: f32 = 160.0;

/// How far off the eco-system's trees give way to their billboards, ft,
/// and over how deep a band they blend, dithered (objects.wgsl's too).
/// That is Enhanced's; the original's is [`tree_band`].
pub const TREE_FAR: f32 = 450.0;
pub const TREE_BAND: f32 = 60.0;

/// Where the trees give way to their billboards and how far those reach,
/// ft: the edge between them, the band they blend over, and the reach.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TreeBand {
    pub edge: f32,
    pub band: f32,
    pub reach: f32,
}

impl TreeBand {
    /// Enhanced's: whole trees out to 450 ft, billboards to the fog.
    pub const ENHANCED: TreeBand = TreeBand { edge: TREE_FAR, band: TREE_BAND, reach: f32::INFINITY };
}

/// The original's band at Ecosystem detail `level`, 0 to 9 (the table at
/// 0x56a740 a 3D card reads, by 0x456890 and the billboard pass): whole
/// trees out to the first distance, the billboard fading in over them
/// from the second, and billboards only as far as the third.
pub fn tree_band(level: u32) -> TreeBand {
    const BANDS: [(f32, f32, f32); 10] = [
        (20.0, 0.0, 256.0),
        (35.0, 5.0, 256.0),
        (45.0, 10.0, 320.0),
        (60.0, 20.0, 384.0),
        (75.0, 30.0, 448.0),
        (90.0, 40.0, 512.0),
        (105.0, 50.0, 576.0),
        (120.0, 60.0, 640.0),
        (135.0, 67.0, 768.0),
        (150.0, 75.0, 768.0),
    ];
    let (whole, fade, reach) = BANDS[level.min(9) as usize];
    TreeBand { edge: (whole + fade) / 2.0, band: whole - fade, reach }
}

/// What a draw is, for the trees' distance: a draw of anything else, of
/// the eco-system's full trees (near), or of their billboards (far); its
/// texture name ends with the tag.
const NEAR_TAG: &str = "\u{1}near";
const FAR_TAG: &str = "\u{1}far";
/// What a draw's texture name carries after it for its physically based
/// material: this, then the material's place in [`ObjectMesh::pbr`].
const PBR_TAG: &str = "\u{1}pbr";

/// A tree's far billboard: its picture in the eco-system's LOD3 picture
/// (`rect`: left, right, base and top, and the trunk's place across), how
/// tall the tree is, ft, and how much wider than its picture it is for its
/// height.
#[derive(Clone, Debug)]
pub struct Billboard {
    pub texture: String,
    pub rect: [f32; 5],
    pub height: f32,
    pub shape: f32,
}

/// All of a track's objects, ready to upload.
#[derive(Default)]
pub struct ObjectMesh {
    /// Each draw's kind for the trees' distance: 0 anything else, 1 the
    /// eco-system's full trees, 2 their billboards.
    lods: Vec<u8>,
    /// Each kind of eco-system tree with a far billboard, by its model:
    /// the first one placed, for the pictures of it from round about
    /// (crate::impostor).
    pub impostor_species: Vec<crate::impostor::Species>,
    /// While a tree is added, the tag its draws' names take.
    tag: Option<&'static str>,
    vertices: Vec<Vertex>,
    /// Each vertex's [`Extra`].
    extras: Vec<Extra>,
    indices: Vec<u32>,
    /// One draw per texture: its index range and the texture (if found).
    draws: Vec<(std::ops::Range<u32>, Option<Image>)>,
    /// Each draw's texture name.
    names: Vec<String>,
    /// The physically based materials the models bring (the free pack's),
    /// each once, each draw's of them, and their other pictures by name.
    pbr: Vec<slb::Pbr>,
    draw_pbr: Vec<Option<usize>>,
    pbr_images: HashMap<String, Image>,
    /// Whether the enhanced drawing lays photo materials over the objects
    /// (materials::surfaced).
    pub surfaced: bool,
    /// Each draw's triangles in blocks of the track (crate::cull): each
    /// block's bounds (drawing coordinates) and its indices. The moving
    /// models' triangles are a block that is always drawn.
    blocks: Vec<Vec<Block>>,
    /// The draws that are one monster truck's alone, and which animated
    /// model it is.
    alone: Vec<Option<usize>>,
    pub animated: Vec<AnimatedModel>,
    /// For each animated model, its index in the animations it was built
    /// from.
    pub sources: Vec<usize>,
    node_count: u32,
    /// The last rider's own arms, for its AnimatedModel.
    own_rig: Option<OwnRig>,
    /// The node the enhanced drawing's dressing hangs on, if any.
    extra_node: Option<u32>,
    pub placed: usize,
    pub missing_models: Vec<String>,
    /// The track's light poles' lamp heads: the top of each, drawing
    /// coordinates, lit at night with ray tracing.
    pub pole_lamps: Vec<(Vec3, Vec3)>,
    /// While a model is added, how finely its triangles are split onto
    /// curves (crate::curves; under 2 not at all).
    curve_level: u32,
    /// The points the last model added gained from the curves: each one's
    /// corners (counted from the model's first vertex) and weights.
    derived: Vec<([u32; 3], [f32; 3])>,
}

/// An animated model on the track and the motion it plays.
#[derive(Clone)]
pub struct AnimatedModel {
    /// Each model frame's rest transform relative to its parent (game
    /// coordinates) and its parent.
    frames: Vec<(Mat4, Option<usize>)>,
    /// Each frame's name, for what hangs on it (a scene sound's
    /// `SoundAttachToObject`).
    names: Vec<String>,
    /// Vertices are stored in model space, posed at rest; this undoes each
    /// frame's rest transform before applying the animated one.
    inverse_rest: Vec<Mat4>,
    /// Where the root frames go on the track.
    place: Mat4,
    /// The model's motions by name, with their frame rate and whether
    /// they loop, and the one playing.
    motions: Vec<(String, Motion, f32, bool)>,
    motion: Option<usize>,
    /// When the motion starts playing, in seconds; it holds its first frame
    /// until then.
    motion_start: f32,
    /// Motions mixed at a phase instead (0x4aa2b0, 0x4aa6b0): each one's
    /// index, the phase through it, 0 to 1, its weight and its layer.
    blend: Vec<(usize, f32, f32, u8)>,
    /// Fading in from what played before (0x4aa1e0): that motion, its
    /// start and mix, when the change came and over how long, s. The old
    /// pose is held where it was at the change.
    from: Option<(Option<usize>, f32, Vec<(usize, f32, f32, u8)>, f32, f32)>,
    first_node: u32,
    /// Drawn see-through, as a ghost race's ghost is.
    ghost: bool,
    /// Left out of the camera's picture but still casting its shadow (the
    /// player's own rider, seen from the Helmet Cam).
    unseen: bool,
    /// The frames still drawn while it is unseen: the rider's
    /// gloves, seen on the bars from the rider's own eyes.
    kept: Vec<usize>,
    /// A bike, or the rider on it, whose rider's own arms (the Real helmet
    /// cam's) are drawn.
    own_arms: bool,
    /// Where the camera's eyes are then, as drawn (renderer coordinates, the
    /// Real helmet cam's, which may sit a little off the rider's head).
    own_eye: Option<Vec3>,
    /// How far the camera's neck has given then, ft (below 0 down): the
    /// shoulders sink with it, more, and the elbows bend.
    own_sink: f32,
    /// A rider's own arms' bones, if it has them.
    own_rig: Option<OwnRig>,
    /// How dirty it is, 0 to 1, for the enhanced drawing; or with the
    /// dirt that builds up (crate::grime), its coat packed in two numbers,
    /// the second negative (0 without).
    mud: f32,
    coat: f32,
    /// The rush of air past it, packed (crate::flap::pack), for a rider's
    /// clothes fluttering (the enhanced drawing's `flap`); 0 for still air.
    air: f32,
    /// The rider's morphs, the first of its vertices in the mesh and those
    /// vertices at rest.
    morph: Option<(Arc<Morphs>, u32, Arc<Vec<Vertex>>, Arc<Vec<([u32; 3], [f32; 3])>>)>,
    /// A free rider's smooth joints (crate::skin), the first of its
    /// vertices in the mesh and those vertices at rest.
    skin: Option<(Arc<Skin>, u32, Arc<Vec<Vertex>>)>,
    /// Frames turned about their own x axis on top of the motion, rad: a
    /// bike's wheels (0x518c40).
    spins: Vec<(usize, f32)>,
    /// Frames turned about an axis of their own on top of the motion: a
    /// craft's propellers and rotors while the player flies it.
    turns: Vec<(usize, Vec3, f32)>,
    /// Frames slid along their parent's axes, after the motion (a fork's
    /// `Shocks` sliding up its stroke).
    slides: Vec<(usize, Vec3)>,
    /// Frames grown or shrunk about their own origin, after the motion and
    /// any fade, with all that hangs on them (the Big Head extra's head).
    scales: Vec<(usize, f32)>,
    /// How long its pose takes to settle into each new one, s (0 for at
    /// once), and the pose as settled so far: the player's own rider seen
    /// from the real helmet cam, whose motions change in steps that show
    /// plainly from the eyes.
    settle_time: f32,
    settled: Settled,
    /// A riding rider's landing squat as drawn (crate::ride_fit::SquatRig)
    /// and how deep, 0 to 1: only the picture, never the probes.
    squat: Option<(crate::ride_fit::SquatRig, f32)>,
    /// The model it draws (the `.slt` name).
    pub model: String,
    /// Its root frame held in this turn at the place, the motion moving
    /// only what hangs on it (a craft the player flies, crate::drive).
    pub pin: Option<Mat4>,
}

/// A pose settled so far and when (AnimatedModel::settle_time), kept
/// behind a lock as the drawing poses through a shared model.
/// A rider's own arms (ObjectMesh::own_arms): its bike's bars node, the
/// wrists on its grips (left, right) at rest in the bike's frame, and the
/// first of four nodes of its own, the upper arm and forearm each side.
#[derive(Clone, Copy)]
struct OwnRig {
    bars: u32,
    /// The rider's frames at its shoulders (left, right).
    shoulders: [u32; 2],
    wrists: [Vec3; 2],
    nodes: u32,
}

#[derive(Default)]
struct Settled(std::sync::Mutex<Option<(f32, Vec<Mat4>)>>);

impl Clone for Settled {
    fn clone(&self) -> Self {
        Settled(std::sync::Mutex::new(self.0.lock().ok().and_then(|g| g.clone())))
    }
}

impl AnimatedModel {
    /// Where its root frame is at `time` on the track, game coordinates.
    pub fn root_at(&self, time: f32) -> Mat4 {
        let local = self.locals(self.motion, self.motion_start, &self.blend, time);
        let mut world = vec![None; local.len()];
        match local.len() {
            0 => self.place,
            _ => self.resolve(0, &local, &mut world, 0),
        }
    }

    /// Its root frame's turn in its motion at `time`, relative to its
    /// place.
    pub fn root_turn(&self, time: f32) -> Mat4 {
        let local = self.locals(self.motion, self.motion_start, &self.blend, time);
        let m = local.first().copied().unwrap_or(Mat4::IDENTITY);
        Mat4::from_mat3(glam::Mat3::from_mat4(m))
    }

    /// Where its place on the track is (its root frame's parent).
    pub fn place(&self) -> Mat4 {
        self.place
    }

    /// Moves its place on the track.
    pub fn set_place(&mut self, place: Mat4) {
        self.place = place;
    }

    /// Where the model stands on the track, in game coordinates.
    pub fn position(&self) -> Vec3 {
        self.place.w_axis.truncate()
    }

    /// The frame named `name`, ignoring case.
    pub fn frame_named(&self, name: &str) -> Option<usize> {
        self.names.iter().position(|n| n.eq_ignore_ascii_case(name))
    }

    /// Where `frame` (or the model's root) is at `time`, in game
    /// coordinates, with the motion it plays (0x5017e0 on the frame).
    pub fn frame_position(&self, frame: Option<usize>, time: f32) -> Vec3 {
        let Some(frame) = frame.filter(|&f| f < self.frames.len()) else {
            return self.position();
        };
        let local = self.locals(self.motion, self.motion_start, &self.blend, time);
        let mut world = vec![None; local.len()];
        self.resolve(frame, &local, &mut world, 0).w_axis.truncate()
    }

    /// Writes this model's frame transforms at `time` seconds into `nodes`,
    /// and returns them before the rest pose is undone.
    /// Each frame's transform relative to its parent, with `motion` (from
    /// `motion_start`) or `blend` playing at `time`.
    fn locals(&self, motion: Option<usize>, motion_start: f32, blend: &[(usize, f32, f32, u8)], time: f32) -> Vec<Mat4> {
        let mut local: Vec<Mat4> = self.frames.iter().map(|f| f.0).collect();
        if !blend.is_empty() {
            // Each layer's keys, summed by weight and squared up again; a
            // later layer replaces the frames it moves.
            let layers = blend.iter().map(|b| b.3).max().unwrap_or(0);
            for layer in 0..=layers {
                let mut sums: Vec<Option<([Vec3; 3], f32)>> = vec![None; local.len()];
                for &(m, phase, weight, _) in blend.iter().filter(|b| b.3 == layer) {
                    let motion = &self.motions[m].1;
                    let last = motion.frames.len().saturating_sub(1);
                    let at = phase.clamp(0.0, 1.0) * last as f32;
                    let (a, t) = (at.floor() as usize, at.fract());
                    let b = (a + 1).min(last);
                    for (ka, kb) in motion.frames[a].iter().zip(&motion.frames[b]) {
                        let mix = |p: [f32; 3], q: [f32; 3]| Vec3::from(p).lerp(Vec3::from(q), t) * weight;
                        if let Some(sum) = sums.get_mut(ka.frame) {
                            let (s, w) = sum.get_or_insert(([Vec3::ZERO; 3], 0.0));
                            s[0] += mix(ka.look, kb.look);
                            s[1] += mix(ka.up, kb.up);
                            s[2] += mix(ka.position, kb.position);
                            *w += weight;
                        }
                    }
                }
                for (m, sum) in local.iter_mut().zip(sums) {
                    if let Some(([look, up, position], w)) = sum {
                        *m = orientation(look.into(), up.into(), Vec3::ONE, (position / w.max(1e-6)).into());
                    }
                }
            }
        } else if let Some((_, motion, fps, looping)) = motion.map(|m| &self.motions[m]) {
            // Between the two keys either side of the time (the motion
            // player 0x4a8720 finds both with 0x4a6db0 and mixes them).
            let count = motion.frames.len();
            let at = ((time - motion_start) * fps).max(0.0);
            let (frame, t) = (at as usize, at.fract());
            let (a, b) = if *looping {
                (frame % count, (frame + 1) % count)
            } else if frame + 1 < count {
                (frame, frame + 1)
            } else {
                (count - 1, count - 1)
            };
            for (ka, kb) in motion.frames[a].iter().zip(&motion.frames[b]) {
                let kb = if kb.frame == ka.frame { kb } else { ka };
                let mix = |p: [f32; 3], q: [f32; 3]| Vec3::from(p).lerp(Vec3::from(q), t).into();
                if let Some(m) = local.get_mut(ka.frame) {
                    *m = orientation(mix(ka.look, kb.look), mix(ka.up, kb.up), Vec3::ONE, mix(ka.position, kb.position));
                }
            }
        }
        // Only the root that flies the craft: what else hangs free (a
        // helicopter's body) keeps its own turn.
        if let (Some(pin), Some(None)) = (self.pin, self.frames.first().map(|f| f.1)) {
            local[0] = pin;
        }
        for &(f, angle) in &self.spins {
            if let Some(m) = local.get_mut(f) {
                *m *= Mat4::from_rotation_x(angle);
            }
        }
        for &(f, axis, angle) in &self.turns {
            if let Some(m) = local.get_mut(f) {
                *m *= Mat4::from_axis_angle(axis, angle);
            }
        }
        for &(f, by) in &self.slides {
            if let Some(m) = local.get_mut(f) {
                m.w_axis += by.extend(0.0);
            }
        }
        local
    }

    fn pose(&self, time: f32, nodes: &mut [Mat4]) -> Vec<Mat4> {
        let world = self.posed_as(time, &self.blend, true, true);
        let flip = Mat4::from_scale(Vec3::new(1.0, 1.0, -1.0));
        for (i, m) in world.iter().enumerate() {
            let mut node = flip * *m * self.inverse_rest[i];
            // The transforms are affine, so the shader takes the unused
            // corners as the see-through mark and how dirty it is.
            // 2 leaves it out of the camera's picture.
            // The rush of air rides along in the mark's fraction, under a
            // quarter, so the shader's tests of the mark (> 0.5, > 1.5)
            // read as before.
            // 0.5: kept in the picture alone; on a bike, its rider's own
            // arms (OWN) drawn.
            node.x_axis.w = if self.unseen && !self.kept.contains(&i) {
                if self.own_arms { OWN_REST_MARK } else { 2.0 }
            } else if self.unseen || self.own_arms {
                KEPT_MARK
            } else if self.ghost {
                1.0
            } else {
                0.0
            // Not its own rider's clothes, seen from its eyes: inches from
            // them, a sleeve's flutter would fill the picture.
            } + if self.unseen { 0.0 } else { self.air.clamp(0.0, crate::flap::AIR_SHARE * 0.99999) };
            node.y_axis.w = self.mud;
            node.z_axis.w = self.coat;
            nodes[self.first_node as usize + i] = node;
        }
        if let Some(rig) = &self.own_rig {
            self.pose_own_arms(rig, &world, nodes);
        }
        world
    }

    /// The Real helmet cam's own arms (ObjectMesh::own_arms): each from
    /// the rider's shoulder, as its motions put it, to a wrist in the
    /// glove on its grip, an upper arm and forearm of real lengths, bent
    /// at the elbow (two-bone IK, the elbow out and down); never longer,
    /// the shoulder coming forward instead when the grip is out of reach.
    fn pose_own_arms(&self, rig: &OwnRig, world: &[Mat4], nodes: &mut [Mat4]) {
        let on = self.own_arms && self.unseen;
        let (Some(eye), Some(&bars)) = (self.own_eye.filter(|_| on), nodes.get(rig.bars as usize)) else {
            for k in 0..4 {
                if let Some(n) = nodes.get_mut((rig.nodes + k) as usize) {
                    *n = Mat4::ZERO;
                }
            }
            return;
        };
        let grips = rig.wrists.map(|w| bars.transform_point3(w));
        let shoulders = rig.shoulders.map(|i| world.get(i as usize).map_or(Vec3::ZERO, |m| m.w_axis.truncate() * Vec3::new(1.0, 1.0, -1.0)));
        let flat = |v: Vec3| Vec3::new(v.x, 0.0, v.z);
        let ahead = flat((grips[0] + grips[1] - shoulders[0] - shoulders[1]) * 0.5).normalize_or(Vec3::NEG_Z);
        let across = flat(grips[1] - grips[0]).normalize_or(Vec3::Y.cross(ahead));
        let (upper, fore) = (OWN_UPPER_ARM, OWN_FOREARM);
        for (k, side) in [-1.0f32, 1.0].into_iter().enumerate() {
            let grip = grips[k];
            let mut shoulder = shoulders[k] + across * side * OWN_SHOULDER_SHIFT.x - ahead * OWN_SHOULDER_SHIFT.y;
            let reach = upper + fore - 0.01;
            // Not stretched (the shoulder comes toward the grip), and not
            // folded up before the eyes either (a crouch, or the bars at
            // full lock bringing a grip back): the shoulder sits back, as
            // a rider's body does.
            let near = OWN_ARM_FOLDED * (upper + fore);
            let v = shoulder - grip;
            if v.length() > reach {
                shoulder = grip + v.normalize_or(Vec3::Y) * reach;
            } else if v.length() < near {
                let along = v.dot(ahead);
                shoulder -= ahead * (along + (along * along + near * near - v.length_squared()).max(0.0).sqrt());
            }
            // A landing or a bump: the body drops toward the bars and
            // the elbows bend out, soaking it up.
            let give = (-self.own_sink).max(0.0) * OWN_SINK;
            shoulder += ((grip - shoulder).normalize_or(Vec3::ZERO) + Vec3::NEG_Y) * 0.5 * give;
            let to = grip - shoulder;
            let d = to.length().max((upper - fore).abs() + 0.01);
            let along = to / to.length().max(1e-4);
            let x = (upper * upper - fore * fore + d * d) / (2.0 * d);
            let h = (upper * upper - x * x).max(0.0).sqrt();
            let bend = |up: f32| {
                let pole = across * side * OWN_ELBOW_OUT.x + Vec3::Y * up;
                let out = (pole - along * pole.dot(along)).normalize_or(across * side);
                (out, shoulder + along * x + out * h)
            };
            // Elbows up, unless that brings one before the eyes (a grip
            // pulled back at full lock): then it drops.
            let (_, high) = bend(OWN_ELBOW_OUT.y);
            let drop = ((OWN_ELBOW_CLEAR - high.distance(eye)) / 0.4).clamp(0.0, 1.0);
            let (out, elbow) = bend(OWN_ELBOW_OUT.y - drop * 1.2);
            // A bone: its canonical +y from `from` to `to`, z toward the
            // elbow's outside.
            let bone = |from: Vec3, to: Vec3| {
                let y = (to - from).normalize_or(Vec3::NEG_Y);
                let z = (out - y * out.dot(y)).normalize_or(y.any_orthonormal_vector());
                let mut m = Mat4::from_cols(y.cross(z).extend(0.0), y.extend(0.0), z.extend(0.0), from.extend(1.0));
                m.x_axis.w = KEPT_MARK;
                m
            };
            let base = (rig.nodes + 2 * k as u32) as usize;
            if base + 1 < nodes.len() {
                nodes[base] = bone(shoulder, elbow);
                nodes[base + 1] = bone(elbow, grip);
            }
        }
    }

    /// Each frame's transform at `time` on the track, game coordinates,
    /// with any fade from the motion before.
    /// Plays motion `name` from `start`, fading in from the pose before
    /// over `span` seconds (0x4aa1e0), unless it is already playing.
    pub fn fade_to(&mut self, name: &str, start: f32, span: f32) {
        let found = self.motions.iter().position(|m| m.0.eq_ignore_ascii_case(name));
        if found.is_some() && (found != self.motion || !self.blend.is_empty()) {
            self.from = (span > 0.0).then(|| (self.motion, self.motion_start, self.blend.clone(), start, span));
            self.motion = found;
            self.motion_start = start;
        }
        if found.is_some() {
            self.blend.clear();
        }
    }

    /// Mixes motions: each by name, at a phase (0 to 1 through it), with
    /// a weight, and in a layer (a later layer replaces the frames it
    /// moves). Names it lacks are left out; with none found the motion
    /// playing stays.
    pub fn set_blend(&mut self, mix: &[(&str, f32, f32, u8)]) {
        let blend = self.blend_of(mix);
        if !blend.is_empty() {
            self.blend = blend;
        }
    }

    /// A mix by name as the motions' indices (see `set_blend`).
    fn blend_of(&self, mix: &[(&str, f32, f32, u8)]) -> Vec<(usize, f32, f32, u8)> {
        mix.iter()
            .filter(|m| m.2 > 0.0)
            .filter_map(|&(name, phase, weight, layer)| {
                self.motions
                    .iter()
                    .position(|m| m.0.eq_ignore_ascii_case(name))
                    .map(|i| (i, phase, weight, layer))
            })
            .collect()
    }

    /// Where frames `frames` would be at `time` with the mix `mix` in
    /// place of the one drawn (a rider drawn eased, whose probes follow
    /// the game's own pose); no settling. As drawn when it plays a motion
    /// rather than a mix.
    pub fn frames_mixed(&self, frames: &[usize], time: f32, mix: &[(&str, f32, f32, u8)]) -> Vec<Option<Mat4>> {
        // A trick or a fall drawn instead (no mix): as drawn.
        let blend = self.blend_of(mix);
        let world = if self.blend.is_empty() || blend.is_empty() { self.posed(time) } else { self.posed_as(time, &blend, false, false) };
        frames.iter().map(|&f| world.get(f).copied()).collect()
    }

    /// Where frames `frames` are at `time`, game coordinates.
    pub fn frames_at(&self, frames: &[usize], time: f32) -> Vec<Option<Mat4>> {
        let world = self.posed(time);
        frames.iter().map(|&f| world.get(f).copied()).collect()
    }

    fn posed(&self, time: f32) -> Vec<Mat4> {
        self.posed_as(time, &self.blend, true, false)
    }

    /// The frames posed at `time` with `blend`, settled (`settle`) and
    /// with the landing squat (`squat`, the drawing's alone).
    fn posed_as(&self, time: f32, blend: &[(usize, f32, f32, u8)], settle: bool, squat: bool) -> Vec<Mat4> {
        let mut local = self.locals(self.motion, self.motion_start, blend, time);
        if let Some((motion, start, blend, at, span)) = &self.from {
            let t = (time - at) / span;
            if t < 1.0 {
                let old = self.locals(*motion, *start, blend, *at);
                for (m, o) in local.iter_mut().zip(old) {
                    let mix = |a: Vec4, b: Vec4| b.lerp(a, t.max(0.0)).truncate().into();
                    *m = orientation(mix(m.z_axis, o.z_axis), mix(m.y_axis, o.y_axis), Vec3::ONE, mix(m.w_axis, o.w_axis));
                }
            }
        }
        // Settled toward the new pose (the real helmet cam's own rider).
        if settle && self.settle_time > 0.0 {
            if let Ok(mut held) = self.settled.0.lock() {
                match &mut *held {
                    Some((at, was)) if was.len() == local.len() && time >= *at && time - *at < 0.5 => {
                        let k = 1.0 - (-(time - *at) / self.settle_time).exp();
                        for (w, m) in was.iter_mut().zip(local.iter_mut()) {
                            let mix = |a: Vec4, b: Vec4| b.lerp(a, k).truncate().into();
                            *w = orientation(mix(m.z_axis, w.z_axis), mix(m.y_axis, w.y_axis), Vec3::ONE, mix(m.w_axis, w.w_axis));
                            *m = *w;
                        }
                        *at = time;
                    }
                    _ => *held = Some((time, local.clone())),
                }
            }
        }
        // The landing squat, on the pose as drawn (riding: a mix playing).
        if let Some((rig, amount)) = self.squat.filter(|s| squat && s.1 > 1e-3 && !blend.is_empty()) {
            let parent = |i: usize| self.frames.get(i).and_then(|f| f.1);
            rig.squat(&parent, &mut local, amount);
        }
        // After the fade, which mixes turns at full size.
        for &(f, by) in &self.scales {
            if let Some(m) = local.get_mut(f) {
                *m *= Mat4::from_scale(Vec3::splat(by));
            }
        }
        let mut world: Vec<Option<Mat4>> = vec![None; local.len()];
        for i in 0..local.len() {
            self.resolve(i, &local, &mut world, 0);
        }
        world.into_iter().map(|m| m.unwrap_or_default()).collect()
    }

    fn resolve(&self, i: usize, local: &[Mat4], world: &mut [Option<Mat4>], depth: usize) -> Mat4 {
        if let Some(m) = world[i] {
            return m;
        }
        let m = match self.frames[i].1 {
            Some(p) if p < local.len() && depth < local.len() => {
                self.resolve(p, local, world, depth + 1) * local[i]
            }
            _ => self.place * local[i],
        };
        world[i] = Some(m);
        m
    }
}

impl ObjectMesh {
    /// The objects as the ray-traced shadows see them (crate::rt): the
    /// still triangles where they are drawn, the moving ones to be posed
    /// each frame, and the cut-out textures' masks, at most `layers` of
    /// them (past that a texture is taken as solid). A triangle whose
    /// colour is see-through casts nothing.
    pub fn rt_geometry(&self, layers: u32) -> crate::rt::Geometry {
        let mut g = crate::rt::Geometry {
            positions: self.vertices.iter().map(|v| v.position).collect(),
            ..Default::default()
        };
        let mut moving_cutouts = Vec::new();
        let mut moved: HashMap<u32, u32> = HashMap::new();
        for (d, (range, image)) in self.draws.iter().enumerate() {
            // The rays see the full trees, not their billboards.
            if self.lods.get(d) == Some(&2) {
                continue;
            }
            // The texture's colours, for what the reflections see.
            let colour = match image.as_ref().and_then(|img| Some((img.levels.first()?, img.size))) {
                Some((top, size)) if (g.colours.len() as u32) < layers => {
                    g.colours.push(crate::rt::colours(top, size));
                    (g.colours.len() - 1) as u32
                }
                _ => crate::rt::NO_COLOUR,
            };
            let layer = image.as_ref().and_then(|img| {
                let top = img.levels.first()?;
                let cut = top.chunks_exact(4).any(|p| p[3] < 128);
                (cut && (g.masks.len() as u32) < layers).then(|| {
                    let mask = crate::rt::mask(top, img.size);
                    let pooled = crate::rt::Pooled::new(&mask);
                    g.masks.push(mask);
                    ((g.masks.len() - 1) as f32, pooled)
                })
            });
            for tri in self.indices[range.start as usize..range.end as usize].chunks_exact(3) {
                let v = [0, 1, 2].map(|k| &self.vertices[tri[k] as usize]);
                if v.iter().all(|v| v.color[3] < 128) {
                    continue;
                }
                let moving = v[0].node & NODE != 0;
                // Only the triangles with both clear and solid texels need
                // the rays to look at their mask; the clear ones cast
                // nothing.
                let layer = match &layer {
                    Some((layer, pooled)) => match pooled.cover(v.map(|v| v.uv)) {
                        crate::rt::Cover::Clear => continue,
                        crate::rt::Cover::Solid => None,
                        crate::rt::Cover::Mixed => Some(*layer),
                    },
                    None => None,
                };
                let cut = layer.is_some() as usize;
                if let Some(layer) = layer {
                    // How many of the mask's texels fall in a ft of the
                    // triangle, for the rays to pick how blurred a mask
                    // to look through.
                    let [a, b, c] = v.map(|v| Vec3::from(v.position));
                    let area = (b - a).cross(c - a).length();
                    let [ua, ub, uc] = v.map(|v| glam::Vec2::from(v.uv));
                    let uv_area = (ub - ua).perp_dot(uc - ua).abs() * (crate::rt::MASK_SIDE * crate::rt::MASK_SIDE) as f32;
                    let density = if area > 1e-6 { (uv_area / area).sqrt() } else { 0.0 };
                    let record = [v[0].uv[0], v[0].uv[1], v[1].uv[0], v[1].uv[1], v[2].uv[0], v[2].uv[1], layer, density];
                    if moving {
                        moving_cutouts.push(record);
                    } else {
                        g.cutouts.push(record);
                    }
                }
                // What a reflection that meets it sees: its object
                // vertices and texture.
                g.hits[2 * moving as usize + cut].push([tri[0], tri[1], tri[2], colour]);
                if moving {
                    for &i in tri {
                        let next = moved.len() as u32;
                        let at = *moved.entry(i).or_insert_with(|| {
                            g.sources.push(i);
                            next
                        });
                        g.moving[cut].push(at);
                    }
                } else {
                    g.still[cut].extend_from_slice(tri);
                }
            }
        }
        g.cutouts.extend(moving_cutouts);
        g
    }

    /// The stadium's floodlights, where its textures paint them: the
    /// near-white glowing texels high on the still objects, gathered into
    /// banks. Each bank's middle (drawing coordinates), how far it spreads
    /// (ft) and how many lamp texels it holds.
    pub fn floodlights(&self, above: f32) -> Vec<(Vec3, f32, f32)> {
        const CELL: f32 = 40.0;
        // Lamps this near one another are one bank, and the most banks.
        const BANK: f32 = 160.0;
        const MOST_BANKS: usize = 16;
        let mut cells: HashMap<(i32, i32, i32), (Vec3, f32, Vec3, Vec3)> = HashMap::new();
        for ((range, image), name) in self.draws.iter().zip(&self.names) {
            // The domed stadium's walls and roof are its texture panels;
            // nothing else paints lamps.
            if !name.to_lowercase().starts_with("texturepanel") {
                continue;
            }
            let Some(img) = image else { continue };
            let Some(top) = img.levels.first() else { continue };
            let side = img.size as f32;
            for tri in self.indices[range.start as usize..range.end as usize].chunks_exact(3) {
                let v = [0, 1, 2].map(|k| &self.vertices[tri[k] as usize]);
                if v[0].node & NODE != 0 {
                    continue;
                }
                let p = v.map(|v| Vec3::from(v.position));
                if p.iter().all(|p| p.y < above) {
                    continue;
                }
                let uv = v.map(|v| glam::Vec2::from(v.uv));
                // Sampled about once a texel.
                let span = ((uv[1] - uv[0]).length().max((uv[2] - uv[0]).length()) * side).ceil().clamp(1.0, 512.0) as u32;
                for a in 0..=span {
                    for b in 0..=(span - a) {
                        let (wa, wb) = (a as f32 / span as f32, b as f32 / span as f32);
                        let t = uv[0] * (1.0 - wa - wb) + uv[1] * wa + uv[2] * wb;
                        let (x, y) = ((t.x.rem_euclid(1.0) * side) as u32, (t.y.rem_euclid(1.0) * side) as u32);
                        let px = &top[((y.min(img.size - 1) * img.size + x.min(img.size - 1)) * 4) as usize..][..4];
                        let (r, g, bl) = (px[0] as f32, px[1] as f32, px[2] as f32);
                        let (hi, lo) = (r.max(g).max(bl), r.min(g).min(bl));
                        // A lamp: very bright and nearly white.
                        if hi < 235.0 || lo < 170.0 || hi - lo > 85.0 {
                            continue;
                        }
                        let w = p[0] * (1.0 - wa - wb) + p[1] * wa + p[2] * wb;
                        if w.y < above {
                            continue;
                        }
                        let key = ((w.x / CELL).floor() as i32, (w.y / CELL).floor() as i32, (w.z / CELL).floor() as i32);
                        let c = cells.entry(key).or_insert((Vec3::ZERO, 0.0, Vec3::splat(f32::MAX), Vec3::splat(f32::MIN)));
                        c.0 += w;
                        c.1 += 1.0;
                        c.2 = c.2.min(w);
                        c.3 = c.3.max(w);
                    }
                }
            }
        }
        // The cells, then near ones gathered into banks, the biggest first.
        let mut parts: Vec<(Vec3, f32, Vec3, Vec3)> = cells.into_values().filter(|c| c.1 >= 4.0).collect();
        parts.sort_by(|a, b| b.1.total_cmp(&a.1));
        let mut banks: Vec<(Vec3, f32, Vec3, Vec3)> = Vec::new();
        for (sum, n, lo, hi) in parts {
            let at = sum / n;
            match banks.iter_mut().find(|b| (b.0 / b.1).distance(at) < BANK) {
                Some(b) => {
                    b.0 += sum;
                    b.1 += n;
                    b.2 = b.2.min(lo);
                    b.3 = b.3.max(hi);
                }
                None => banks.push((sum, n, lo, hi)),
            }
        }
        let mut out: Vec<(Vec3, f32, f32)> = banks
            .iter()
            .map(|b| (b.0 / b.1, ((b.3 - b.2).length() * 0.5).max(2.0), b.1))
            .collect();
        out.sort_by(|a, b| b.2.total_cmp(&a.2));
        out.truncate(MOST_BANKS);
        out
    }

    /// Bakes every placement whose model is in `models` and sets up every
    /// animation whose `.mcf` is in `objects`, with textures from the first
    /// of `textures` (named by their archive file) that has them, or their
    /// replacements in `hires`.
    pub fn build(
        placements: &[Placement],
        (trees, billboards): (std::ops::Range<usize>, &[Option<Billboard>]),
        extras: &[Placement],
        movable: &[Placement],
        animations: &[Animation],
        skins: &[Option<String>],
        models: &[rs2::Archive],
        textures: &[(&str, rs2::Archive)],
        hires: Option<&HiRes>,
    ) -> ObjectMesh {
        let mut mesh = ObjectMesh {
            node_count: 1,
            ..Default::default()
        };
        let mut cache: HashMap<String, Option<Arc<slb::Model>>> = HashMap::new();
        // The free pack's stand-ins' own textures, by their `fp:` names.
        let mut stand_in_images: HashMap<String, Image> = HashMap::new();
        let mut load = |name: &str| {
            // Track makers' scenes may name a model with the folder it
            // was made in (`SLTFiles\ramp_TD_001.slt`); the packs hold
            // bare names.
            let name = bare(name);
            let stem = name.rsplit_once('.').map_or(name, |(s, _)| s);
            // One scene has a tab before the extension.
            let key = format!("{}.slb", stem.trim()).to_ascii_lowercase();
            cache
                .entry(key.clone())
                .or_insert_with(|| {
                    // The eco-system's models only come as text, and so do
                    // the bikes players install over the stock ones (a
                    // `yamaha.slt` added beside the built `yamaha.slb`):
                    // the text one wins.
                    let text = format!("{}.slt", stem.trim()).to_ascii_lowercase();
                    if let Some(data) = models.iter().find_map(|m| m.get(&text)) {
                        return mm2_formats::slt::parse(data)
                            .map_err(|err| eprintln!("{name}: {err}"))
                            .ok()
                            .map(|m| Arc::new(lift_decals(m)));
                    }
                    let Some(data) = models.iter().find_map(|m| m.get(&key)) else {
                        // Not in the game's files: the free pack's stand-in.
                        let (model, images) = crate::freepack::model(stem)?;
                        stand_in_images.extend(images);
                        return Some(Arc::new(model));
                    };
                    slb::parse(data)
                        .map_err(|err| eprintln!("{name}: {err}"))
                        .ok()
                        .map(|m| Arc::new(lift_decals(m)))
                })
                .clone()
        };
        // Indices for each texture name, merged across every model.
        let mut batches: HashMap<String, Vec<u32>> = HashMap::new();

        for (i, p) in placements.iter().enumerate() {
            let Some(model) = load(&p.model) else {
                mesh.missing(&p.model);
                continue;
            };
            let first = mesh.vertices.len();
            // The eco-system's trees: drawn whole near, as billboards far.
            // One with no far picture (the free pack's plants have none)
            // is drawn whole all the way, like any other object: cut at
            // the billboards' band, it would pop in a few dozen ft away.
            let billboard = trees.contains(&i).then(|| billboards.get(i - trees.start)).flatten().and_then(Option::as_ref);
            mesh.tag = billboard.is_some().then_some(NEAR_TAG);
            mesh.curve_level = crate::curves::level(&p.model, &model);
            mesh.add(&model, Some(placement_matrix(p)), 0, None, p.lighting, &mut batches);
            mesh.curve_level = 0;
            mesh.tag = None;
            if let Some(b) = billboard {
                // This tree's size as placed, and its kind's pictures.
                let foot = from_game(Vec3::from(p.position));
                let (mut radius, mut height) = (0.5f32, 1.0f32);
                for v in &mesh.vertices[first..] {
                    let d = Vec3::from(v.position) - foot;
                    radius = radius.max(Vec2::new(d.x, d.z).length());
                    height = height.max(d.y);
                }
                let key = bare(&p.model).to_ascii_lowercase();
                let kind = match mesh.impostor_species.iter().position(|s| s.model == key) {
                    Some(k) => k,
                    None => {
                        mesh.impostor_species.push(crate::impostor::Species {
                            model: key,
                            vertices: first as u32..mesh.vertices.len() as u32,
                            foot,
                            radius,
                            height,
                        });
                        mesh.impostor_species.len() - 1
                    }
                };
                mesh.add_billboard(p, b, &mut batches, (kind, radius, height));
            }
            mesh.placed += 1;
            // A light pole: its lamps are the bars at its top.
            if bare(&p.model).eq_ignore_ascii_case("lightpole.slt") {
                let v = &mesh.vertices[first..];
                let top = v.iter().map(|v| v.position[1]).fold(f32::MIN, f32::max);
                let head: Vec<Vec3> = v.iter().map(|v| Vec3::from(v.position)).filter(|p| p.y > top - 3.0).collect();
                if !head.is_empty() {
                    let look = from_game(Vec3::from(p.look));
                    let flat = Vec3::new(look.x, 0.0, look.z).normalize_or(Vec3::X);
                    mesh.pole_lamps.push((head.iter().copied().sum::<Vec3>() / head.len() as f32, flat));
                }
            }
        }

        // The enhanced drawing's dressing (scenery.rs): placed like the
        // rest, but on a node of its own so it can be hidden.
        if !extras.is_empty() {
            let node = mesh.node_count;
            mesh.node_count += 1;
            mesh.extra_node = Some(node);
            for p in extras {
                let Some(model) = load(&p.model) else {
                    mesh.missing(&p.model);
                    continue;
                };
                mesh.add(&model, Some(placement_matrix(p)), node, None, p.lighting, &mut batches);
                mesh.placed += 1;
            }
        }

        let find = |name: &str| textures.iter().find_map(|(_, t)| t.get(bare(name)));
        let mut morphs: Option<Arc<Morphs>> = None;
        for (i, a) in animations.iter().enumerate() {
            // The free pack's bikes and rider play the original's motions
            // when it is there, and stand still when it is not.
            let free = || {
                let (template, shape) = crate::freepack::animated(&a.model)?;
                let mut mcf = find(template)
                    .and_then(|b| Mcf::parse(b).ok())
                    .unwrap_or(Mcf { model: String::new(), motions: Vec::new() });
                mcf.model = shape;
                Some(mcf)
            };
            // The pack's start gate, made to drop (freepack::gate_drop).
            let gate = crate::freepack::is_gate(&a.model);
            let still_gate = || gate.then(|| Mcf { model: crate::freepack::GATE.into(), motions: Vec::new() });
            // Without the game, a model of its the pack has stands in, still.
            let still = || crate::freepack::still_stand_in(&a.model).map(|model| Mcf { model, motions: Vec::new() });
            let Some(mcf) = find(&a.model).and_then(|b| Mcf::parse(b).ok()).or_else(free).or_else(still_gate).or_else(still) else {
                mesh.missing(&a.model);
                continue;
            };
            let Some(model) = load(&mcf.model) else {
                mesh.missing(&mcf.model);
                continue;
            };
            // The start gate's drop is a change to the model itself, so
            // it gets its own copy; every other placement shares the
            // cached one.
            let (model, gate_motions) = if gate {
                let (m, g) = crate::freepack::gate_drop((*model).clone());
                (Arc::new(m), g)
            } else {
                (model, Vec::new())
            };
            let motions: Vec<_> = mcf
                .motions
                .iter()
                .filter_map(|info| {
                    let motion = Motion::parse(find(&info.file)?)
                        .map_err(|err| eprintln!("{}: {err}", info.file))
                        .ok()?;
                    (!motion.frames.is_empty())
                        .then(|| (info.name.clone(), motion, info.fps, info.looping))
                })
                .collect();
            // Without the original's motions the free rider and bike ride
            // with motions of the pack's own, rather than standing still.
            let mut motions = motions;
            if motions.is_empty() && gate {
                motions = gate_motions;
            }
            // The free rider rides its own motions even beside the original
            // game: the original's are fitted to the original's narrower
            // bike, so on a free bike its legs went in through the
            // shrouds. Its own are the original's poses and timing with the
            // feet and knees refitted outside the free bikes
            // (`tools/freepack/match_motions.py`). The podium keeps the
            // original's, laid out for the original's stand.
            if !motions.is_empty() && crate::freepack::rides_own_motions(&a.model) {
                let own = crate::freepack::own_motions(true);
                if !own.is_empty() {
                    motions = own;
                }
            }
            // A rider on the other game's bike, and that bike
            // (crate::ride_fit): the bike plays the rider's game's
            // motions, so the two lean and steer together.
            let mixed = crate::ride_fit::mixed(animations, i);
            // The first game's bike and rider ride its own motions where it
            // has them, the second game's (or the pack's) fitted to its
            // model for the rest (crate::mm1_rides::fit).
            if let Some((template, shape)) = crate::freepack::animated(&a.model) {
                if crate::mm1_rides::is_shape(&shape) {
                    // Its bike under another game's rider plays that game's.
                    let own = !mixed || crate::ride_fit::is_rider(&a.model);
                    motions = crate::mm1_rides::fit(motions, template, &model, own, true);
                }
            }
            if mixed && !crate::ride_fit::is_rider(&a.model) && !crate::ride_fit::is_mm1(&a.model) {
                // The second game's (or the pack's) bike under the first
                // game's rider plays the first game's bike motions.
                let template = if crate::ride_fit::in_menus(&a.model) { "UIHonda.mcf" } else { "Bike.mcf" };
                motions = crate::mm1_rides::fit(motions, template, &model, true, false);
            }
            if motions.is_empty() {
                if let Some(rider) = crate::freepack::ridden(&a.model) {
                    motions = crate::freepack::own_motions(rider);
                }
            }
            if mixed && crate::ride_fit::is_rider(&a.model) {
                // Where this rider's game puts the seat, grips and pegs,
                // and where the bike's game does.
                let original = |load: &mut dyn FnMut(&str) -> Option<Arc<slb::Model>>| {
                    let mcf = find("Rider.mcf").and_then(|b| Mcf::parse(b).ok())?;
                    let rider = load(&mcf.model)?;
                    let seated = mcf.motions.iter().find(|m| m.name.eq_ignore_ascii_case("Turn2D"))?;
                    let motion = Motion::parse(find(&seated.file)?).ok()?;
                    crate::ride_fit::contacts(&rider, &[(seated.name.clone(), motion, seated.fps, seated.looping)])
                };
                let free = |load: &mut dyn FnMut(&str) -> Option<Arc<slb::Model>>| {
                    let shape = crate::freepack::outfits().iter().find_map(|o| crate::freepack::outfit_model(&o.outfit))?;
                    let rider = load(shape.trim_end_matches(".mcf"))?;
                    crate::ride_fit::contacts(&rider, &crate::freepack::own_motions(true))
                };
                let (from, to) = if crate::ride_fit::is_mm1(&a.model) {
                    // The first game's rider on the second game's bike, or
                    // the pack's.
                    let bike = &animations[i - 1].model;
                    let to = if crate::freepack::animated(bike).is_some() { free(&mut load) } else { original(&mut load) };
                    (crate::mm1_rides::contacts(), to)
                } else {
                    // The second game's rider (or the pack's) on the first
                    // game's bike: its own motions' seated pose, or (in the
                    // menus, which have none) its game's riding one.
                    let own = crate::ride_fit::contacts(&model, &motions);
                    let own = own.or_else(|| {
                        if crate::freepack::animated(&a.model).is_some() {
                            crate::ride_fit::contacts(&model, &crate::freepack::own_motions(true))
                        } else {
                            original(&mut load)
                        }
                    });
                    (own, crate::mm1_rides::contacts())
                };
                if let (Some(from), Some(to)) = (from, to) {
                    motions = crate::ride_fit::refit(motions, &model, from, to);
                }
            }
            let named = |name: &String| motions.iter().position(|m| m.0.eq_ignore_ascii_case(name));
            let motion = a
                .motion
                .as_ref()
                .and_then(named)
                .or((!motions.is_empty()).then_some(0));
            let first_node = mesh.node_count;
            mesh.node_count += model.frames.len() as u32;
            let skin = skins.get(i).and_then(Option::as_deref);
            let first_vertex = mesh.vertices.len();
            // The free rider bends at its joints instead (crate::skin).
            if crate::freepack::ridden(&a.model) != Some(true) {
                mesh.curve_level = crate::curves::level(&mcf.model, &model);
            }
            mesh.add(&model, None, first_node, skin, a.lighting, &mut batches);
            mesh.curve_level = 0;
            // The game gives the rider its morphs (0x490c30).
            let morph = mcf
                .model
                .to_ascii_lowercase()
                .starts_with("rider")
                .then(|| find("ridermorph.mbf"))
                .flatten()
                .map(|text| {
                    let names: Vec<&str> = model.frames.iter().map(|f| f.name.as_str()).collect();
                    Morphs::parse(&String::from_utf8_lossy(text), &names)
                })
                .filter(|m| !m.is_empty())
                .map(|m| {
                    // Every rider shares the shapes; each keeps its vertices.
                    let shared = morphs.get_or_insert_with(|| Arc::new(m)).clone();
                    let rest = mesh.vertices[first_vertex..].to_vec();
                    (shared, first_vertex as u32, Arc::new(rest), Arc::new(mesh.derived.clone()))
                });
            let skin = match (&morph, crate::freepack::ridden(&a.model)) {
                (None, Some(true)) => mesh.smooth_joints(&model, first_vertex, first_node),
                _ => None,
            };
            mesh.sources.push(i);
            mesh.animated.push(AnimatedModel {
                frames: model
                    .frames
                    .iter()
                    .map(|f| (Mat4::from_cols_array(&f.matrix), f.parent))
                    .collect(),
                names: model.frames.iter().map(|f| f.name.clone()).collect(),
                inverse_rest: model
                    .world_matrices()
                    .iter()
                    .map(|m| Mat4::from_cols_array(m).inverse())
                    .collect(),
                place: orientation(a.look, a.up, Vec3::from(a.scale), a.offset),
                motions,
                motion,
                motion_start: 0.0,
                blend: Vec::new(),
                from: None,
                first_node,
                ghost: false,
                unseen: false,
                kept: Vec::new(),
                own_arms: false,
                own_eye: None,
                own_sink: 0.0,
                own_rig: mesh.own_rig.take(),
                mud: 0.0,
                coat: 0.0,
                air: 0.0,
                morph,
                skin,
                spins: Vec::new(),
                scales: Vec::new(),
                settle_time: 0.0,
                settled: Settled::default(),
                squat: None,
                turns: Vec::new(),
                slides: Vec::new(),
                model: mcf.model.clone(),
                pin: None,
            });
            mesh.placed += 1;
        }

        // Models that stay still but can be moved or hidden (the gates of a
        // Baja course) follow one node each, after the animations.
        for (j, p) in movable.iter().enumerate() {
            let Some(model) = load(&p.model) else {
                mesh.missing(&p.model);
                continue;
            };
            let first_node = mesh.node_count;
            mesh.node_count += model.frames.len() as u32;
            mesh.add(&model, None, first_node, None, p.lighting, &mut batches);
            mesh.sources.push(animations.len() + j);
            mesh.animated.push(AnimatedModel {
                frames: model
                    .frames
                    .iter()
                    .map(|f| (Mat4::from_cols_array(&f.matrix), f.parent))
                    .collect(),
                names: model.frames.iter().map(|f| f.name.clone()).collect(),
                inverse_rest: model
                    .world_matrices()
                    .iter()
                    .map(|m| Mat4::from_cols_array(m).inverse())
                    .collect(),
                place: placement_matrix(p),
                motions: Vec::new(),
                motion: None,
                motion_start: 0.0,
                blend: Vec::new(),
                from: None,
                first_node,
                ghost: false,
                unseen: false,
                kept: Vec::new(),
                own_arms: false,
                own_eye: None,
                own_sink: 0.0,
                own_rig: mesh.own_rig.take(),
                mud: 0.0,
                coat: 0.0,
                air: 0.0,
                morph: None,
                skin: None,
                spins: Vec::new(),
                scales: Vec::new(),
                settle_time: 0.0,
                settled: Settled::default(),
                squat: None,
                turns: Vec::new(),
                slides: Vec::new(),
                model: p.model.clone(),
                pin: None,
            });
            mesh.placed += 1;
        }

        // The physically based materials' other pictures, before the
        // colours are taken.
        for pbr in &mesh.pbr {
            for name in [&pbr.normal, &pbr.metal_rough, &pbr.occlusion, &pbr.emissive] {
                if let Some(image) = stand_in_images.get(name).filter(|_| !mesh.pbr_images.contains_key(name)) {
                    mesh.pbr_images.insert(name.clone(), image.clone());
                }
            }
        }
        let mut names: Vec<_> = batches.keys().cloned().collect();
        names.sort();
        // How many draws use each colour picture: two materials may share
        // one, and the last takes it.
        let mut uses: HashMap<String, usize> = HashMap::new();
        for tagged in &names {
            *uses.entry(tagged.split('\u{1}').next().unwrap_or_default().to_string()).or_default() += 1;
        }
        for tagged in names {
            let start = mesh.indices.len() as u32;
            mesh.add_blocks(&batches[&tagged]);
            // The texture's own name, and what the draw is for the trees.
            let name = tagged.split('\u{1}').next().unwrap_or_default().to_string();
            // A monster truck's pictures are its own, so are their draws.
            let first = batches[&tagged].first().filter(|_| name.starts_with("mtm:"));
            mesh.alone.push(first.and_then(|&i| {
                let node = mesh.vertices[i as usize].node & NODE;
                mesh.animated.iter().position(|a| (a.first_node..a.first_node + a.frames.len() as u32).contains(&node))
            }));
            mesh.lods.push(if tagged.ends_with(FAR_TAG) { 2 } else if tagged.ends_with(NEAR_TAG) { 1 } else { 0 });
            mesh.draw_pbr.push(
                tagged
                    .split('\u{1}')
                    .find_map(|t| t.strip_prefix(&PBR_TAG[1..]))
                    .and_then(|i| i.parse().ok()),
            );
            let tex = match name.strip_prefix(PLATE) {
                // Plates are painted from the digits texture, so they stay
                // the game's own.
                Some(n) => find("BikeNumbers128.tga")
                    .and_then(|e| texture::parse(e).ok())
                    .map(|digits| match n.strip_prefix(BOARD_MARK) {
                        Some(n) => Image::from_texture(&board_plate(&plate(&digits, n.parse().unwrap_or(0)))),
                        None => Image::from_texture(&plate(&digits, n.parse().unwrap_or(0))),
                    }),
                None if stand_in_images.contains_key(&name) => {
                    let left = uses.get_mut(&name).map_or(0, |n| {
                        *n -= 1;
                        *n
                    });
                    if left == 0 {
                        stand_in_images.remove(&name)
                    } else {
                        stand_in_images.get(&name).cloned()
                    }
                }
                // A livery or outfit of the free pack's.
                None if !name.is_empty() && find(&name).is_none() && crate::freepack::is_paint(&name) => {
                    crate::freepack::paint(&name)
                }
                None => textures
                    .iter()
                    .find_map(|(archive, t)| Some((*archive, t.get(bare(&name))?)))
                    .or_else(|| {
                        // Drawn white; say so, so a player's log shows it.
                        if !name.is_empty() {
                            eprintln!("{name}: texture not found");
                        }
                        None
                    })
                    .and_then(|(archive, e)| {
                        let tex = texture::parse(e)
                            .map_err(|err| eprintln!("{name}: {err}"))
                            .ok()?;
                        let key = hires::model_key(archive, &name);
                        Some(crate::ai_bikes::image(archive, &name, &key, &tex).unwrap_or_else(|| hires::image(hires, &key, &tex)))
                    }),
            };
            mesh.draws.push((start..mesh.indices.len() as u32, tex));
            mesh.names.push(name);
        }
        mesh
    }

    /// The highest upward-facing surface of the still models under each
    /// point (game x, z), at most `top` high: the stands of a stadium, for
    /// the enhanced drawing's crowd.
    pub fn surface_below(&self, points: &[glam::Vec2], top: f32) -> Vec<Option<f32>> {
        const CELL: f32 = 8.0;
        let key = |x: f32, z: f32| ((x / CELL).floor() as i32, (z / CELL).floor() as i32);
        let mut grid: HashMap<(i32, i32), Vec<[Vec3; 3]>> = HashMap::new();
        // Only what the points can stand on: their bounds.
        let (lo, hi) = points.iter().fold((glam::Vec2::splat(f32::MAX), glam::Vec2::splat(f32::MIN)), |(lo, hi), p| (lo.min(*p), hi.max(*p)));
        for tri in self.indices.chunks_exact(3) {
            let v = [tri[0], tri[1], tri[2]].map(|i| &self.vertices[i as usize]);
            if v.iter().any(|v| v.node & NODE != 0) {
                continue;
            }
            // Back to game coordinates.
            let p = v.map(|v| Vec3::new(v.position[0], v.position[1], -v.position[2]));
            let n = (p[1] - p[0]).cross(p[2] - p[0]);
            if n.length_squared() < 1e-8 || n.normalize().y.abs() < 0.5 {
                continue;
            }
            let (a, b) = (p[0].min(p[1]).min(p[2]), p[0].max(p[1]).max(p[2]));
            if b.x < lo.x || a.x > hi.x || b.z < lo.y || a.z > hi.y || a.y > top {
                continue;
            }
            let ((x0, z0), (x1, z1)) = (key(a.x, a.z), key(b.x, b.z));
            if (x1 - x0 + 1) * (z1 - z0 + 1) > 400 {
                continue;
            }
            for x in x0..=x1 {
                for z in z0..=z1 {
                    grid.entry((x, z)).or_default().push(p);
                }
            }
        }
        points
            .iter()
            .map(|q| {
                let mut best: Option<f32> = None;
                for t in grid.get(&key(q.x, q.y)).into_iter().flatten() {
                    let (a, b, c) = (t[0], t[1], t[2]);
                    let d = (b.z - c.z) * (a.x - c.x) + (c.x - b.x) * (a.z - c.z);
                    if d.abs() < 1e-6 {
                        continue;
                    }
                    let w0 = ((b.z - c.z) * (q.x - c.x) + (c.x - b.x) * (q.y - c.z)) / d;
                    let w1 = ((c.z - a.z) * (q.x - c.x) + (a.x - c.x) * (q.y - c.z)) / d;
                    let w2 = 1.0 - w0 - w1;
                    if w0 < 0.0 || w1 < 0.0 || w2 < 0.0 {
                        continue;
                    }
                    let y = a.y * w0 + b.y * w1 + c.y * w2;
                    if y <= top && best.is_none_or(|h| y > h) {
                        best = Some(y);
                    }
                }
                best
            })
            .collect()
    }

    /// Adds one draw's triangles, sorted into blocks of the track, each
    /// keeping its triangles in their order, and the moving models' last.
    fn add_blocks(&mut self, indices: &[u32]) {
        let still = |v: &Vertex| {
            let n = v.node & NODE;
            n == 0 || Some(n) == self.extra_node
        };
        let key = |tri: &[u32]| {
            let v = tri.iter().map(|&i| &self.vertices[i as usize]);
            if !v.clone().all(still) {
                return (i32::MAX, i32::MAX);
            }
            let mid = v.map(|v| Vec3::from(v.position)).sum::<Vec3>() / 3.0;
            ((mid.z / BLOCK).floor() as i32, (mid.x / BLOCK).floor() as i32)
        };
        let mut tris: Vec<((i32, i32), &[u32])> = indices.chunks_exact(3).map(|t| (key(t), t)).collect();
        tris.sort_by_key(|t| t.0);
        let mut blocks: Vec<Block> = Vec::new();
        let mut last = None;
        for (k, tri) in tris {
            let at = self.indices.len() as u32;
            if last != Some(k) {
                let (lo, hi) = match k.0 {
                    i32::MAX => (Vec3::splat(f32::MIN), Vec3::splat(f32::MAX)),
                    _ => (Vec3::splat(f32::MAX), Vec3::splat(f32::MIN)),
                };
                blocks.push((lo, hi, at..at));
                last = Some(k);
            }
            let b = blocks.last_mut().unwrap();
            if k.0 != i32::MAX {
                for &i in tri {
                    let p = Vec3::from(self.vertices[i as usize].position);
                    b.0 = b.0.min(p);
                    b.1 = b.1.max(p);
                }
            }
            self.indices.extend_from_slice(tri);
            b.2.end = at + 3;
        }
        self.blocks.push(blocks);
    }

    /// A tree's far billboard: a quad standing at its foot, its corners
    /// as if facing along z (the vertex shader turns it to the camera),
    /// each corner's offset from the foot in its normal.
    /// Its kind's pictures from round about (crate::impostor) are told
    /// apart by `kind`, sized by its `radius` and `height` (ft), in its
    /// [`Extra`]: the sway's x as -(kind + 1), y the size packed.
    fn add_billboard(&mut self, p: &Placement, b: &Billboard, batches: &mut HashMap<String, Vec<u32>>, (kind, radius, height): (usize, f32, f32)) {
        let foot = from_game(Vec3::from(p.position));
        let [u0, u1, v_base, v_top, trunk] = b.rect;
        let width = b.height * (u1 - u0) / (v_base - v_top) * b.shape;
        let left = (trunk - u0) / (u1 - u0) * width;
        let right = width - left;
        let base = self.vertices.len() as u32;
        for (x, y, u, v) in [(-left, 0.0, u0, v_base), (right, 0.0, u1, v_base), (right, b.height, u1, v_top), (-left, b.height, u0, v_top)] {
            self.vertices.push(Vertex {
                position: (foot + Vec3::new(x, y, 0.0)).into(),
                normal: pack_normal([x, y, 0.0]),
                uv: [u, v],
                color: [255; 4],
                node: PLANT,
            });
            self.extras.push(Extra { smooth: [0.0; 3], sway: [-(kind as f32 + 1.0), crate::impostor::pack_size(radius, height)] });
        }
        batches.entry(format!("{}{FAR_TAG}", b.texture)).or_default().extend([0, 1, 2, 0, 2, 3].map(|i| base + i));
    }

    fn missing(&mut self, name: &str) {
        if !self.missing_models.iter().any(|m| m == name) {
            self.missing_models.push(name.to_string());
        }
    }

    /// A free rider's smooth joints (crate::skin) for its vertices from
    /// `first_vertex`, which follow its frames' nodes from `first_node`;
    /// the bending vertices' smoothed normals are dropped, since the
    /// skinned normal is already smooth across the joint. `MM2_RIGID_RIDER=1`
    /// keeps the stiff parts (to compare).
    fn smooth_joints(&mut self, model: &slb::Model, first_vertex: usize, first_node: u32) -> Option<(Arc<Skin>, u32, Arc<Vec<Vertex>>)> {
        if std::env::var_os("MM2_RIGID_RIDER").is_some_and(|v| !v.is_empty() && v != "0") {
            return None;
        }
        let frames: Vec<(Mat4, Option<usize>)> =
            model.frames.iter().map(|f| (Mat4::from_cols_array(&f.matrix), f.parent)).collect();
        let names: Vec<String> = model.frames.iter().map(|f| f.name.clone()).collect();
        let vertices = &self.vertices[first_vertex..];
        let positions: Vec<Vec3> = vertices.iter().map(|v| Vec3::from(v.position)).collect();
        let normals: Vec<Vec3> = vertices.iter().map(Vertex::normal).collect();
        let owners: Vec<usize> = vertices
            .iter()
            .map(|v| ((v.node & NODE).saturating_sub(first_node) as usize).min(frames.len().saturating_sub(1)))
            .collect();
        // The fitting pose: the first frame of the pack's own seated motion.
        let motions = crate::freepack::own_motions(true);
        let pose = motions.iter().find(|m| m.0.eq_ignore_ascii_case(crate::skin::BIND_MOTION))?.1.frames.first()?.clone();
        let mut bind: Vec<Option<Mat4>> = vec![None; frames.len()];
        for k in &pose {
            if let Some(b) = bind.get_mut(k.frame) {
                *b = Some(orientation(k.look, k.up, Vec3::ONE, k.position));
            }
        }
        let skin = Skin::new(&frames, &names, &positions, &normals, &owners, &bind)?;
        for v in skin.vertices() {
            if let Some(e) = self.extras.get_mut(first_vertex + v as usize) {
                e.smooth = [0.0; 3];
            }
        }
        let rest = Arc::new(self.vertices[first_vertex..].to_vec());
        Some((Arc::new(skin), first_vertex as u32, rest))
    }

    /// Adds a model's most detailed LOD. With `place`, the model is static
    /// and baked into track space; without, its vertices stay in model
    /// space and follow their frames' nodes from `first_node`. A `skin`
    /// replaces the texture of the model's first material, as the game does
    /// for rider outfits; [`SECOND`] and a texture replace its second's.
    fn add(
        &mut self,
        model: &slb::Model,
        place: Option<Mat4>,
        first_node: u32,
        skin: Option<&str>,
        lighting: Lighting,
        batches: &mut HashMap<String, Vec<u32>>,
    ) {
        let mode = match lighting {
            Lighting::Lit => 0,
            Lighting::Off => UNLIT,
            Lighting::Plant => PLANT,
            Lighting::Arcade if model.materials.iter().any(|m| m.pbr.is_some()) => 0,
            Lighting::Arcade => UNLIT,
        };
        let Some(lod) = model.lods.first() else {
            return;
        };
        self.derived.clear();
        // A rider's joints, for which bits of its clothes flutter.
        let cloth = if place.is_none() { crate::flap::Cloth::new(model) } else { crate::flap::Cloth::default() };
        let first = self.vertices.len();
        // With curves, each surface's draw and its faces (mesh indices),
        // split once all are in, so edges between surfaces match.
        let mut curved: Vec<(String, Vec<[u32; 3]>)> = Vec::new();
        for s in &lod.surfaces {
            let base = self.vertices.len() as u32;
            // `#plate:<number>[:<paint>]` or just the paint.
            let (plate, paint) = match skin.and_then(|s| s.strip_prefix(PLATE)) {
                Some(rest) => match rest.split_once(':') {
                    Some((n, paint)) => (Some(n), Some(paint)),
                    None => (Some(rest), None),
                },
                None => (None, skin),
            };
            let (slot, paint) = match paint.and_then(|p| p.strip_prefix(SECOND)) {
                Some(p) => (1, Some(p)),
                None => (0, paint),
            };
            // A livery or outfit keeps its material's other pictures (its
            // bumps, roughness and metal): only the colour is its own.
            let pbr = s.materials.first().and_then(|&i| model.materials.get(i as usize)).and_then(|m| m.pbr.clone());
            let mut texture = match (s.materials.first(), paint) {
                (Some(&m), Some(paint)) if m == slot => paint.to_ascii_lowercase(),
                (first, _) => first
                    .and_then(|&i| model.materials.get(i as usize))
                    .map(|m| m.texture.to_ascii_lowercase())
                    .unwrap_or_default(),
            };
            // The bike's untextured material is the game's PROCEDURAL one:
            // the rider's number, painted for each bike.
            // The free pack's plates are whole boards, the number printed
            // on them; its other plain materials are just their colour.
            let board = texture == crate::freepack::BOARD;
            let solid = texture == crate::freepack::SOLID || (board && plate.is_none());
            if solid || board {
                texture.clear();
            }
            let numbered = plate.is_some() && texture.is_empty() && !solid;
            if let (true, Some(n)) = (numbered, plate) {
                texture = if board { format!("{PLATE}{BOARD_MARK}{n}") } else { format!("{PLATE}{n}") };
            }
            // The game lights models itself and overwrites the stored
            // colours, which are leftovers, unless the scene turns its
            // lighting off; untextured ones keep them as their material.
            let textured = !texture.is_empty() && mode != UNLIT;
            for (v, pos) in s.positions.iter().enumerate() {
                let n = s.normals.get(v).copied().unwrap_or([0.0, 1.0, 0.0]);
                let c = s.colors[v];
                let frame = s.frame_of(v);
                let (position, normal, node) = match place {
                    // Vertices are already in model space.
                    Some(place) => (
                        from_game(place.transform_point3(Vec3::from(*pos))),
                        from_game(place.transform_vector3(Vec3::from(n))),
                        first_node,
                    ),
                    None => (Vec3::from(*pos), Vec3::from(n), first_node + frame as u32),
                };
                self.vertices.push(Vertex {
                    position: position.into(),
                    normal: pack_normal(normal.normalize_or_zero().into()),
                    // The front plate shows the numbers smaller, in the
                    // middle (0x418470).
                    uv: if numbered && !board && pos[2] >= -0.5 {
                        [s.uvs[v][0] * 0.65 + 0.175, s.uvs[v][1] * 0.65 + 0.11]
                    } else {
                        s.uvs[v]
                    },
                    // The numbers keep their stored black: white digits
                    // tinted to print dark on the plates.
                    color: if textured && !numbered {
                        [255; 4]
                    } else {
                        [c[2], c[1], c[0], 255]
                    },
                    node: node | mode,
                });
                self.extras.push(Extra {
                    smooth: [0.0; 3],
                    sway: match place {
                        Some(place) if mode == PLANT => {
                            let foot = place.transform_point3(Vec3::ZERO);
                            let up = place.transform_point3(Vec3::from(*pos)).y - foot.y;
                            [up.max(0.0), (foot.x * 0.137 + foot.z * 0.071).rem_euclid(6.2832)]
                        }
                        // A rider's clothes: how freely each bit flutters.
                        None if !cloth.is_empty() => [0.0, crate::flap::weight(&cloth, frame, Vec3::from(*pos))],
                        _ => [0.0; 2],
                    },
                });
            }
            if (place.is_none() || self.curve_level >= 2) && mode == 0 {
                smooth_normals(&self.vertices[base as usize..], &mut self.extras[base as usize..]);
            }
            let texture = match pbr {
                Some(pbr) => {
                    let i = self.pbr.iter().position(|p| *p == pbr).unwrap_or_else(|| {
                        self.pbr.push(pbr);
                        self.pbr.len() - 1
                    });
                    format!("{texture}{PBR_TAG}{i}")
                }
                None => texture,
            };
            let key = match self.tag {
                Some(tag) => format!("{texture}{tag}"),
                None => texture,
            };
            curved.push((key, s.faces.iter().map(|f| f.map(|i| base + i as u32)).collect()));
        }
        if place.is_none() && crate::graphics::enhanced().is_some_and(|e| e.helmet) {
            self.own_arms(model, first, first_node, &mut curved);
        }
        if self.curve_level >= 2 {
            self.curve(first, &curved, batches);
        } else {
            for (key, faces) in curved {
                batches.entry(key).or_default().extend(faces.iter().flatten());
            }
        }
    }

    /// The Real helmet cam's own arms for a rider, held to its bike (the
    /// model before it): a glove round each grip, turning with the bars,
    /// and a smooth round sleeve from behind it back, out and down past
    /// the picture's lower corner. The rider's own arms are made to be
    /// seen from afar (boxy, with a big elbow pad) and its motions take
    /// the hands off the bars at times; from the eyes the hands stay on
    /// the grips. Drawn only when the bike says so (OWN, KEPT_MARK), in
    /// the colours of the rider's gloves and sleeves.
    fn own_arms(&mut self, model: &slb::Model, first: usize, first_node: u32, faces: &mut [(String, Vec<[u32; 3]>)]) {
        let Some(bike) = self.animated.last() else {
            return;
        };
        let Some(bars) = bike.frame_named("HandleBars") else {
            return;
        };
        let bars = bike.first_node + bars as u32;
        let joint = |name: &str| model.frames.iter().position(|f| f.name.eq_ignore_ascii_case(name));
        if joint("Head").is_none() {
            return;
        }
        let rig_nodes = self.node_count;
        let mut wrists = [Vec3::ZERO; 2];
        let mut shoulders = [u32::MAX; 2];
        let world = model.world_matrices();
        let at = |f: usize| Vec3::new(world[f][12], world[f][13], world[f][14]);
        let on = |v: &Vertex, f: usize| (v.node & NODE) == first_node + f as u32 && v.node & OWN == 0;
        let Some(list) = faces.iter().position(|(_, l)| !l.is_empty()) else {
            return;
        };
        // A ring's corners: round its axis from the side nearest up, so
        // rings on different parts line up instead of twisting.
        let round = |axis: Vec3| {
            let up = (Vec3::Y - axis * axis.y).normalize_or(axis.any_orthonormal_vector());
            let other = axis.cross(up);
            (0..OWN_SIDES).map(move |k| {
                let a = k as f32 / OWN_SIDES as f32 * std::f32::consts::TAU;
                up * a.cos() + other * a.sin()
            })
        };
        for side in [-1.0f32, 1.0] {
            let name = if side < 0.0 { "L" } else { "R" };
            let (Some(elbow), Some(hand)) = (joint(&format!("LwrArm{name}")), joint(&format!("Hand{name}"))) else {
                continue;
            };
            // The grip: the bars' far end on that side.
            let grip: Vec<Vec3> = self.vertices[..first]
                .iter()
                .filter(|v| v.node & NODE == bars && v.position[0] * side > 1.0)
                .map(|v| Vec3::from(v.position))
                .collect();
            if grip.is_empty() {
                continue;
            }
            let end = grip.iter().map(|p| p.x * side).fold(0.0, f32::max);
            let middle = grip.iter().sum::<Vec3>() / grip.len() as f32;
            let outer = Vec3::new(side * (end - OWN_GLOVE_IN), middle.y + 0.02, middle.z);
            let inner = outer - Vec3::X * side * OWN_GLOVE_LONG;
            // The rider's colours, each side round: its glove's, and its
            // sleeve's at the middle of the forearm.
            let (e, w) = (at(elbow), at(hand));
            let nearest = |frame: usize, near: Vec3, mesh: &ObjectMesh| -> Vertex {
                (first..mesh.vertices.len())
                    .filter(|&v| on(&mesh.vertices[v], frame))
                    .min_by(|&x, &y| Vec3::from(mesh.vertices[x].position).distance_squared(near).total_cmp(&Vec3::from(mesh.vertices[y].position).distance_squared(near)))
                    .map_or(mesh.vertices[first], |v| mesh.vertices[v])
            };
            let hand_middle = {
                let points: Vec<Vec3> = (first..self.vertices.len()).filter(|&v| on(&self.vertices[v], hand)).map(|v| Vec3::from(self.vertices[v].position)).collect();
                points.iter().sum::<Vec3>() / points.len().max(1) as f32
            };
            let forearm = (w - e).normalize_or(Vec3::NEG_Y);
            let glove_looks: Vec<Vertex> = round(forearm).map(|out| nearest(hand, hand_middle + out * 0.12, self)).collect();
            // The sleeves' looks ring by ring: the rider's own sleeve
            // there, along its limb from joint to joint and round it the
            // same way (first corner out from the body, as the elbow
            // points), so its stripes and seams run along the arm.
            let shoulder_at = joint(&format!("UprArm{name}")).map_or(e + Vec3::Y, at);
            let limb_looks = |from: Vec3, to: Vec3, frame: usize, rings: &[OwnRing], mesh: &ObjectMesh| -> Vec<Vec<Vertex>> {
                let along = (to - from).normalize_or(Vec3::NEG_Y);
                let out = (Vec3::X * side - along * along.x * side).normalize_or(Vec3::Z);
                let other = along.cross(out);
                rings
                    .iter()
                    .map(|&(t, r, _)| {
                        let centre = from.lerp(to, t.clamp(0.04, 0.96));
                        (0..OWN_SIDES)
                            .map(|k| {
                                let a = k as f32 / OWN_SIDES as f32 * std::f32::consts::TAU;
                                nearest(frame, centre + (out * a.cos() + other * a.sin()) * (r + 0.1), mesh)
                            })
                            .collect()
                    })
                    .collect()
            };
            let upper_arm = joint(&format!("UprArm{name}")).unwrap_or(elbow);
            let upper_looks = limb_looks(shoulder_at, e, upper_arm, &OWN_UPPER_RINGS, self);
            let fore_looks = limb_looks(e, w, elbow, &OWN_FORE_RINGS, self);
            let cuff_looks = vec![glove_looks.clone()];
            // A tube: rings (centre, axis, radius, node) joined, both
            // ends shut.
            let tube = |mesh: &mut ObjectMesh, faces: &mut [(String, Vec<[u32; 3]>)], rings: &[(Vec3, Vec3, f32, u32, Vec2)], looks: &[Vec<Vertex>]| {
                let base = mesh.vertices.len() as u32;
                let n = OWN_SIDES as u32;
                for (r, &(centre, axis, radius, node, squash)) in rings.iter().enumerate() {
                    let up = round(axis).next().unwrap_or(Vec3::Y);
                    let other = axis.cross(up);
                    for (out, like) in round(axis).zip(&looks[r.min(looks.len() - 1)]) {
                        // Oval: `squash` along its first corner's way and
                        // across, the normal kept square to the surface.
                        let (c, s) = (out.dot(up), out.dot(other));
                        let at = up * c * squash.x + other * s * squash.y;
                        let normal = (up * c / squash.x + other * s / squash.y).normalize_or(out);
                        let like = *like;
                        mesh.vertices.push(Vertex {
                            position: (centre + at * radius).into(),
                            normal: pack_normal(normal.into()),
                            uv: like.uv,
                            color: like.color,
                            node: node | (like.node & !(NODE | OWN)) | OWN,
                        });
                        mesh.extras.push(Extra { smooth: normal.into(), sway: [0.0; 2] });
                        mesh.derived.push(([0; 3], [0.0; 3]));
                    }
                }
                let count = rings.len() as u32;
                for r in 0..count - 1 {
                    for k in 0..n {
                        let (a, b) = (base + r * n + k, base + r * n + (k + 1) % n);
                        faces[list].1.push([a, b, b + n]);
                        faces[list].1.push([a, b + n, a + n]);
                    }
                }
                for (ring, ahead) in [(0, false), (count - 1, true)] {
                    let from = (base + ring * n) as usize;
                    let centre = (0..n as usize).map(|k| Vec3::from(mesh.vertices[from + k].position)).sum::<Vec3>() / n as f32;
                    let mut tip = mesh.vertices[from];
                    tip.position = centre.into();
                    let c = mesh.vertices.len() as u32;
                    mesh.vertices.push(tip);
                    mesh.extras.push(Extra { smooth: [0.0; 3], sway: [0.0; 2] });
                    mesh.derived.push(([0; 3], [0.0; 3]));
                    for k in 0..n {
                        let (a, b) = (base + ring * n + k, base + ring * n + (k + 1) % n);
                        faces[list].1.push(if ahead { [a, b, c] } else { [b, a, c] });
                    }
                }
            };
            // The glove, along the grip, outward, on the bars.
            let axis = Vec3::X * side;
            let glove: Vec<_> = OWN_GLOVE.iter().map(|&(t, r, lift)| (inner.lerp(outer, t) + OWN_FIST_SHIFT * lift, axis, r, bars, OWN_FIST)).collect();
            tube(self, faces, &glove, &[glove_looks.clone()]);
            // The arm: an upper arm and a forearm, each along its own
            // bone's +y (AnimatedModel::pose_own_arms puts them), from the
            // wrist inside the glove.
            wrists[(side > 0.0) as usize] = inner.lerp(outer, 0.3) + OWN_WRIST;
            shoulders[(side > 0.0) as usize] = joint(&format!("UprArm{name}")).map_or(u32::MAX, |i| i as u32);
            let k = (side > 0.0) as u32;
            let ring = |&(t, r, flat): &OwnRing, long: f32, node: u32| (Vec3::Y * t * long, Vec3::Y, r, node, Vec2::new(1.0 + flat, 1.0 - flat));
            let upper: Vec<_> = OWN_UPPER_RINGS.iter().map(|r| ring(r, OWN_UPPER_ARM, rig_nodes + 2 * k)).collect();
            tube(self, faces, &upper, &upper_looks);
            let sleeve: Vec<_> = OWN_FORE_RINGS.iter().map(|r| ring(r, OWN_FOREARM, rig_nodes + 2 * k + 1)).collect();
            tube(self, faces, &sleeve, &fore_looks);
            // The glove's cuff over the sleeve's end at the wrist.
            let cuff: Vec<_> = OWN_CUFF_RINGS.iter().map(|r| ring(r, OWN_FOREARM, rig_nodes + 2 * k + 1)).collect();
            tube(self, faces, &cuff, &cuff_looks);
        }
        if wrists[0] != Vec3::ZERO && wrists[1] != Vec3::ZERO && !shoulders.contains(&u32::MAX) {
            self.node_count += 4;
            self.own_rig = Some(OwnRig { bars, shoulders, wrists, nodes: rig_nodes });
        }
    }

    /// The model from vertex `first` on, its `faces` split onto curves
    /// (crate::curves): the new points added after its vertices, each
    /// made from its triangle's corners, and the small triangles batched.
    fn curve(&mut self, first: usize, faces: &[(String, Vec<[u32; 3]>)], batches: &mut HashMap<String, Vec<u32>>) {
        let model = &self.vertices[first..];
        let positions: Vec<Vec3> = model.iter().map(|v| Vec3::from(v.position)).collect();
        let normals: Vec<Vec3> = model.iter().map(Vertex::normal).collect();
        let parts: Vec<u32> = model.iter().map(|v| v.node & !OWN).collect();
        let local: Vec<[u32; 3]> = faces.iter().flat_map(|(_, f)| f.iter().map(|t| t.map(|i| i - first as u32))).collect();
        let refined = crate::curves::refine(&positions, &normals, &parts, &local, self.curve_level);
        for p in &refined.points {
            let [a, b, c] = p.parents.map(|i| first + i as usize);
            let w = p.weights;
            let (va, vb, vc) = (self.vertices[a], self.vertices[b], self.vertices[c]);
            let mix3 = |x: Vec3, y: Vec3, z: Vec3| x * w[0] + y * w[1] + z * w[2];
            let normal = mix3(va.normal(), vb.normal(), vc.normal()).normalize_or(va.normal());
            let uv = [0, 1].map(|k| va.uv[k] * w[0] + vb.uv[k] * w[1] + vc.uv[k] * w[2]);
            let color = [0, 1, 2, 3].map(|k| (va.color[k] as f32 * w[0] + vb.color[k] as f32 * w[1] + vc.color[k] as f32 * w[2]).round().clamp(0.0, 255.0) as u8);
            self.vertices.push(Vertex { position: p.position.into(), normal: pack_normal(normal.into()), uv, color, node: va.node });
            let (ea, eb, ec) = (self.extras[a], self.extras[b], self.extras[c]);
            let smooth = if [ea, eb, ec].iter().all(|e| Vec3::from(e.smooth).length_squared() > 0.5) {
                mix3(ea.smooth.into(), eb.smooth.into(), ec.smooth.into()).normalize_or(ea.smooth.into()).into()
            } else {
                [0.0; 3]
            };
            let sway = [0, 1].map(|k| ea.sway[k] * w[0] + eb.sway[k] * w[1] + ec.sway[k] * w[2]);
            self.extras.push(Extra { smooth, sway });
            self.derived.push((p.parents, w));
        }
        let mut spans = refined.spans.iter();
        let mut out = refined.faces.iter();
        for (key, f) in faces {
            let batch = batches.entry(key.clone()).or_default();
            for _ in f {
                let n = spans.next().copied().unwrap_or(0);
                for t in out.by_ref().take(n as usize) {
                    batch.extend(t.map(|i| first as u32 + i));
                }
            }
        }
    }
}

/// Each vertex's normal averaged with those of the vertices at the same
/// place on the same part that face within about 80° of it, so a moving
/// model's facets (tyres, tanks, helmets, arms) shade as round; sharper
/// edges stay sharp.
fn smooth_normals(vertices: &[Vertex], extras: &mut [Extra]) {
    let key = |v: &Vertex| {
        let q = |x: f32| (x * 512.0).round() as i32;
        (v.node, q(v.position[0]), q(v.position[1]), q(v.position[2]))
    };
    let mut at: HashMap<(u32, i32, i32, i32), Vec<usize>> = HashMap::new();
    for (i, v) in vertices.iter().enumerate() {
        at.entry(key(v)).or_default().push(i);
    }
    let normals: Vec<Vec3> = vertices.iter().map(Vertex::normal).collect();
    for (i, (v, e)) in vertices.iter().zip(extras.iter_mut()).enumerate() {
        let n = normals[i];
        let sum: Vec3 = at[&key(v)].iter().map(|&j| normals[j]).filter(|m| m.dot(n) > 0.17).sum();
        e.smooth = sum.normalize_or(n).into();
    }
}

/// The game's orientation from look and up vectors: +z along look, +y up.
pub fn orientation(look: [f32; 3], up: [f32; 3], scale: Vec3, position: [f32; 3]) -> Mat4 {
    let look = Vec3::from(look).normalize_or(Vec3::Z);
    let up = Vec3::from(up).normalize_or(Vec3::Y);
    let right = up.cross(look).normalize_or(Vec3::X);
    let up = look.cross(right);
    Mat4::from_cols(
        (right * scale.x).extend(0.0),
        (up * scale.y).extend(0.0),
        (look * scale.z).extend(0.0),
        Vec3::from(position).extend(1.0),
    )
}

fn placement_matrix(p: &Placement) -> Mat4 {
    orientation(p.look, p.up, Vec3::from(p.scale), p.position)
}

/// The shadow's mask: the casters as the sun sees them.
pub const SHADOW_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::R8Unorm;

pub struct ObjectRenderer {
    pipeline: wgpu::RenderPipeline,
    /// The player's shadow (0x4df2f0 adds the bike and rider to the
    /// ProjectedShadow): their triangles drawn from the sun into the
    /// shadow's mask.
    shadow_pipeline: wgpu::RenderPipeline,
    shadow_globals: wgpu::BindGroup,
    shadow_uniform: wgpu::Buffer,
    /// The casters' triangles, per texture draw.
    shadow: Option<(wgpu::Buffer, Vec<(std::ops::Range<u32>, usize)>)>,
    /// The mesh's indices and each vertex's node, to pick casters from.
    cpu_indices: Vec<u32>,
    vertex_nodes: Vec<u32>,
    /// The sun's casters: the object indices with the models that cast no
    /// shadow (signs over a rider) left as empty triangles, so the
    /// cascades' runs still match (see [`Objects::set_shadowless`]).
    cast_indices: Option<wgpu::Buffer>,
    /// The indices as the sun's cascades take them, each block's
    /// triangles sorted again into [`CAST_CELL`] cells (`cast_blocks`,
    /// per draw), so a cascade leaves out more of what it needn't hold. A
    /// depth pass keeps the nearest whatever the order, so it is the same.
    /// Taken for [`ObjectRenderer::cast_indices`] once it is made.
    cast_order: Option<Vec<u32>>,
    cast_blocks: Vec<Vec<Block>>,
    /// Whether the cascades draw from `cast_order`'s layout.
    cast_sorted: bool,
    draw_ranges: Vec<std::ops::Range<u32>>,
    /// Each draw's kind for the trees' distance (ObjectMesh::lods).
    lods: Vec<u8>,
    vertices: wgpu::Buffer,
    /// The enhanced drawing's [`Extra`]s, when it draws.
    extras: Option<wgpu::Buffer>,
    indices: wgpu::Buffer,
    globals: wgpu::BindGroup,
    draws: Vec<(std::ops::Range<u32>, wgpu::BindGroup)>,
    /// The far trees' cards' groups reading their pictures from round
    /// about (crate::impostor), by draw; none where a draw isn't one.
    impostor_draws: Vec<Option<wgpu::BindGroup>>,
    _impostors: Option<crate::impostor::Impostors>,
    /// Each draw's blocks (ObjectMesh::blocks).
    blocks: Vec<Vec<Block>>,
    /// The draws that are one monster truck's alone, and which animated
    /// model it is: left out where that truck is out of sight. (The other
    /// moving models' are always drawn.)
    alone: Vec<Option<usize>>,
    /// What each view sees ([`ObjectRenderer::cull`]): runs of indices and
    /// their draw, for the camera and each sun cascade.
    seen: Vec<Vec<(std::ops::Range<u32>, usize)>>,
    nodes: wgpu::Texture,
    /// The nodes again as a buffer, and as they were a frame ago, for the
    /// enhanced drawing only: the ray-traced scene poses the moving models
    /// from them (crate::rt), and their motion on screen is drawn for
    /// temporal anti-aliasing. (The texture serves every drawing, as older
    /// graphics cards' OpenGL has no storage buffers in vertex shaders.)
    node_buffers: Option<(wgpu::Buffer, wgpu::Buffer)>,
    last_nodes: std::cell::RefCell<Vec<[f32; 16]>>,
    /// Draws the moving models' motion (fs_motion), with its views.
    motion: Option<(wgpu::RenderPipeline, wgpu::Buffer, wgpu::BindGroup)>,
    animated: Vec<AnimatedModel>,
    node_count: usize,
    /// The dressing's node, and whether it shows.
    extra_node: Option<usize>,
    pub extras_shown: bool,
    /// Where the trees give way to their billboards, for the culling.
    pub trees: TreeBand,
    /// The enhanced drawing ([`crate::graphics`]), when on.
    enhanced: Option<Enhanced>,
    /// Whether each draw is solid: no texel of its picture at any size,
    /// times its vertices' colour, under fs_depth's cut (half), and not a
    /// tree that fades by distance, so fs_depth never discards from it.
    solid: Vec<bool>,
    /// The models' pictures and the draws' small buffers, which only their
    /// bind groups hold: destroyed with the renderer (see
    /// [`crate::gpu_free`]).
    held: crate::gpu_free::Held,
}

impl Drop for ObjectRenderer {
    /// In a browser the GPU memory goes now rather than whenever the
    /// page's garbage collector runs (see [`crate::gpu_free`]).
    fn drop(&mut self) {
        let mut buffers = vec![&self.vertices, &self.indices, &self.shadow_uniform];
        buffers.extend(&self.extras);
        buffers.extend(self.shadow.as_ref().map(|s| &s.0));
        buffers.extend(&self.cast_indices);
        if let Some((a, b)) = &self.node_buffers {
            buffers.extend([a, b]);
        }
        buffers.extend(self.motion.as_ref().map(|m| &m.1));
        if let Some(e) = &self.enhanced {
            buffers.extend(e.cascades.iter().map(|c| &c.0));
            buffers.extend(e.moving.as_ref().map(|m| &m.0));
        }
        for b in buffers {
            b.destroy();
        }
        self.nodes.destroy();
    }
}

/// The views the moving models' motion is drawn with (fs_motion).
#[repr(C)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
struct MotionViews {
    now: [[f32; 4]; 4],
    before: [[f32; 4]; 4],
    camera: [f32; 4],
    size: [f32; 4],
}

/// The objects' part of the enhanced drawing: lit per pixel and shadowed,
/// and drawn from the sun into each shadow cascade.
struct Enhanced {
    lit: wgpu::RenderPipeline,
    depth: wgpu::RenderPipeline,
    /// The same with no fragment shader, for the draws no texel of which
    /// is ever cut out ([`ObjectRenderer::solid`]): their depth is the
    /// same, and the GPU can test it before it shades, at a fraction of
    /// the cost (the sun cascades were the dearest part of a frame by
    /// the scenery).
    depth_solid: wgpu::RenderPipeline,
    /// Each cascade's view from the sun, for drawing it.
    cascades: Vec<(wgpu::Buffer, wgpu::BindGroup)>,
    /// The triangles of the moving models (bikes, riders, people), per
    /// texture draw: the only casters indoors, where the "sun" is the
    /// stadium's lights and the roof would shade the whole floor.
    moving: Option<(wgpu::Buffer, Vec<(std::ops::Range<u32>, usize)>)>,
}

/// Texels in a row of the node texture (objects.wgsl's NODE_ROW): four
/// per node, one for each column of its transform.
const NODE_ROW: u32 = 1024;

/// The node texture's size for `count` nodes: whole rows, as few as fit.
fn node_texture_size(count: usize) -> wgpu::Extent3d {
    let texels = count as u32 * 4;
    wgpu::Extent3d {
        width: NODE_ROW,
        height: texels.div_ceil(NODE_ROW).max(1),
        depth_or_array_layers: 1,
    }
}

/// Writes the nodes' transforms into the node texture, row-wrapped.
fn write_nodes(queue: &wgpu::Queue, texture: &wgpu::Texture, nodes: &[Mat4]) {
    let size = texture.size();
    let mut data = vec![[0f32; 4]; (size.width * size.height) as usize];
    for (i, m) in nodes.iter().enumerate() {
        for c in 0..4 {
            data[i * 4 + c] = m.col(c).to_array();
        }
    }
    queue.write_texture(
        texture.as_image_copy(),
        bytemuck::cast_slice(&data),
        wgpu::TexelCopyBufferLayout {
            offset: 0,
            bytes_per_row: Some(size.width * 16),
            rows_per_image: Some(size.height),
        },
        size,
    );
}

impl ObjectRenderer {
    pub fn new(
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        mesh: &ObjectMesh,
        globals: &wgpu::Buffer,
        format: wgpu::TextureFormat,
        depth_format: wgpu::TextureFormat,
        samples: u32,
        enhanced: Option<&wgpu::BindGroupLayout>,
    ) -> Option<Self> {
        if mesh.indices.is_empty() {
            return None;
        }
        let vertices = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("object vertices"),
            contents: bytemuck::cast_slice(&mesh.vertices),
            // The ray-traced shadows pose the moving models from them.
            usage: wgpu::BufferUsages::VERTEX
                | wgpu::BufferUsages::COPY_DST
                | if crate::graphics::ray_traced() { wgpu::BufferUsages::STORAGE } else { wgpu::BufferUsages::empty() },
        });
        let extras = enhanced.map(|_| {
            device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: Some("object vertex extras"),
                contents: bytemuck::cast_slice(&mesh.extras),
                usage: wgpu::BufferUsages::VERTEX,
            })
        });
        let indices = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("object indices"),
            contents: bytemuck::cast_slice(&mesh.indices),
            usage: wgpu::BufferUsages::INDEX,
        });

        let shader = crate::enhance::shader(device, "objects", include_str!("objects.wgsl"));
        let visible = wgpu::ShaderStages::VERTEX_FRAGMENT;
        let globals_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("object globals"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: visible,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 1,
                    visibility: wgpu::ShaderStages::VERTEX,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: false },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
            ],
        });
        let texture_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("object texture"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 1,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
                // The enhanced drawing's photo material for the texture.
                wgpu::BindGroupLayoutEntry {
                    binding: 2,
                    // The vertex stage too: a billboard is turned there.
                    visibility: wgpu::ShaderStages::VERTEX_FRAGMENT,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                },
                // The physically based material's other pictures (normal,
                // metal and roughness, occlusion, emissive) and factors.
                crate::enhance::entry(3, wgpu::ShaderStages::FRAGMENT, crate::enhance::texture(wgpu::TextureViewDimension::D2, wgpu::TextureSampleType::Float { filterable: true })),
                crate::enhance::entry(4, wgpu::ShaderStages::FRAGMENT, crate::enhance::texture(wgpu::TextureViewDimension::D2, wgpu::TextureSampleType::Float { filterable: true })),
                crate::enhance::entry(5, wgpu::ShaderStages::FRAGMENT, crate::enhance::texture(wgpu::TextureViewDimension::D2, wgpu::TextureSampleType::Float { filterable: true })),
                crate::enhance::entry(6, wgpu::ShaderStages::FRAGMENT, crate::enhance::texture(wgpu::TextureViewDimension::D2, wgpu::TextureSampleType::Float { filterable: true })),
                crate::enhance::entry(7, wgpu::ShaderStages::FRAGMENT, crate::enhance::uniform()),
            ],
        });
        let shadow_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("object shadow"),
            entries: &[wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: wgpu::ShaderStages::VERTEX,
                ty: wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Uniform,
                    has_dynamic_offset: false,
                    min_binding_size: None,
                },
                count: None,
            }],
        });
        let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("objects"),
            bind_group_layouts: &[Some(&globals_layout), Some(&texture_layout)],
            immediate_size: 0,
        });
        let shadow_pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("object shadow"),
            bind_group_layouts: &[Some(&globals_layout), Some(&texture_layout), Some(&shadow_layout)],
            immediate_size: 0,
        });
        let vertex_layout = [Some(wgpu::VertexBufferLayout {
            array_stride: std::mem::size_of::<Vertex>() as u64,
            step_mode: wgpu::VertexStepMode::Vertex,
            attributes: &wgpu::vertex_attr_array![
                0 => Float32x3, 1 => Float16x4, 2 => Float32x2, 3 => Unorm8x4,
                4 => Uint32
            ],
        })];
        let enhanced_layout = [
            vertex_layout[0].clone(),
            Some(wgpu::VertexBufferLayout {
                array_stride: std::mem::size_of::<Extra>() as u64,
                step_mode: wgpu::VertexStepMode::Vertex,
                attributes: &wgpu::vertex_attr_array![5 => Float32x3, 6 => Float32x2],
            }),
        ];
        let shadow_pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("shadow casters"),
            layout: Some(&shadow_pipeline_layout),
            vertex: wgpu::VertexState {
                module: &shader,
                entry_point: Some("vs_caster"),
                compilation_options: Default::default(),
                buffers: &vertex_layout,
            },
            fragment: Some(wgpu::FragmentState {
                module: &shader,
                entry_point: Some("fs_caster"),
                compilation_options: Default::default(),
                targets: &[Some(wgpu::ColorTargetState {
                    format: SHADOW_FORMAT,
                    blend: None,
                    write_mask: wgpu::ColorWrites::ALL,
                })],
            }),
            primitive: wgpu::PrimitiveState::default(),
            depth_stencil: None,
            multisample: Default::default(),
            multiview_mask: None,
            cache: None,
        });
        let shadow_uniform = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("object shadow"),
            size: 64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let shadow_globals = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("object shadow"),
            layout: &shadow_layout,
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: shadow_uniform.as_entire_binding(),
            }],
        });
        let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("objects"),
            layout: Some(&layout),
            vertex: wgpu::VertexState {
                module: &shader,
                entry_point: Some("vs_main"),
                compilation_options: Default::default(),
                buffers: &vertex_layout,
            },
            fragment: Some(wgpu::FragmentState {
                module: &shader,
                entry_point: Some("fs_main"),
                compilation_options: Default::default(),
                targets: &[Some(format.into())],
            }),
            // Some models rely on seeing both sides of a face.
            primitive: wgpu::PrimitiveState::default(),
            depth_stencil: Some(wgpu::DepthStencilState {
                format: depth_format,
                depth_write_enabled: Some(true),
                depth_compare: Some(wgpu::CompareFunction::Less),
                stencil: Default::default(),
                bias: Default::default(),
            }),
            multisample: wgpu::MultisampleState {
                count: samples,
                ..Default::default()
            },
            multiview_mask: None,
            cache: None,
        });
        let enhanced = enhanced.map(|enh| {
            let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                label: Some("objects enhanced"),
                bind_group_layouts: &[Some(&globals_layout), Some(&texture_layout), None, Some(enh)],
                immediate_size: 0,
            });
            let lit = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some("objects enhanced"),
                layout: Some(&layout),
                vertex: wgpu::VertexState {
                    module: &shader,
                    entry_point: Some("vs_enhanced"),
                    compilation_options: Default::default(),
                    buffers: &enhanced_layout,
                },
                fragment: Some(wgpu::FragmentState {
                    module: &shader,
                    entry_point: Some("fs_enhanced"),
                    compilation_options: Default::default(),
                    targets: &[Some(format.into())],
                }),
                primitive: wgpu::PrimitiveState::default(),
                depth_stencil: Some(wgpu::DepthStencilState {
                    format: depth_format,
                    depth_write_enabled: Some(true),
                    depth_compare: Some(wgpu::CompareFunction::Less),
                    stencil: Default::default(),
                    bias: Default::default(),
                }),
                // Leaves and fences fade at their edges rather than cut.
                multisample: wgpu::MultisampleState {
                    count: samples,
                    alpha_to_coverage_enabled: samples > 1,
                    ..Default::default()
                },
                multiview_mask: None,
                cache: None,
            });
            let depth = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some("objects sun depth"),
                layout: Some(&shadow_pipeline_layout),
                vertex: wgpu::VertexState {
                    module: &shader,
                    entry_point: Some("vs_caster"),
                    compilation_options: Default::default(),
                    buffers: &vertex_layout,
                },
                fragment: Some(wgpu::FragmentState {
                    module: &shader,
                    entry_point: Some("fs_depth"),
                    compilation_options: Default::default(),
                    targets: &[],
                }),
                primitive: wgpu::PrimitiveState::default(),
                depth_stencil: Some(wgpu::DepthStencilState {
                    format: crate::enhance::SHADOW_DEPTH,
                    depth_write_enabled: Some(true),
                    depth_compare: Some(wgpu::CompareFunction::LessEqual),
                    stencil: Default::default(),
                    bias: wgpu::DepthBiasState {
                        constant: 2,
                        slope_scale: 2.0,
                        clamp: 0.0,
                    },
                }),
                multisample: Default::default(),
                multiview_mask: None,
                cache: None,
            });
            let depth_solid = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some("objects sun depth, solid"),
                layout: Some(&shadow_pipeline_layout),
                vertex: wgpu::VertexState {
                    module: &shader,
                    entry_point: Some("vs_caster"),
                    compilation_options: Default::default(),
                    buffers: &vertex_layout,
                },
                fragment: None,
                primitive: wgpu::PrimitiveState::default(),
                depth_stencil: Some(wgpu::DepthStencilState {
                    format: crate::enhance::SHADOW_DEPTH,
                    depth_write_enabled: Some(true),
                    depth_compare: Some(wgpu::CompareFunction::LessEqual),
                    stencil: Default::default(),
                    bias: wgpu::DepthBiasState {
                        constant: 2,
                        slope_scale: 2.0,
                        clamp: 0.0,
                    },
                }),
                multisample: Default::default(),
                multiview_mask: None,
                cache: None,
            });
            // One more view than the cascades: the camera's, for the
            // ray-traced shadows' depth pass.
            let cascades = (0..crate::enhance::CASCADES + 1)
                .map(|_| {
                    let buffer = device.create_buffer(&wgpu::BufferDescriptor {
                        label: Some("sun cascade"),
                        size: 64,
                        usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
                        mapped_at_creation: false,
                    });
                    let group = device.create_bind_group(&wgpu::BindGroupDescriptor {
                        label: Some("sun cascade"),
                        layout: &shadow_layout,
                        entries: &[wgpu::BindGroupEntry {
                            binding: 0,
                            resource: buffer.as_entire_binding(),
                        }],
                    });
                    (buffer, group)
                })
                .collect();
            let mut moving = Vec::new();
            let mut moving_draws = Vec::new();
            for (d, (range, _)) in mesh.draws.iter().enumerate() {
                let start = moving.len() as u32;
                for tri in mesh.indices[range.start as usize..range.end as usize].chunks(3) {
                    if tri.len() == 3 && mesh.vertices[tri[0] as usize].node & NODE != 0 {
                        moving.extend_from_slice(tri);
                    }
                }
                if moving.len() as u32 > start {
                    moving_draws.push((start..moving.len() as u32, d));
                }
            }
            let moving = (!moving.is_empty()).then(|| {
                let buffer = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                    label: Some("moving casters"),
                    contents: bytemuck::cast_slice(&moving),
                    usage: wgpu::BufferUsages::INDEX,
                });
                (buffer, moving_draws)
            });
            Enhanced { lit, depth, depth_solid, cascades, moving }
        });
        let node_count = mesh.node_count.max(1) as usize;
        let nodes = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("object nodes"),
            size: node_texture_size(node_count),
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba32Float,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
        });
        write_nodes(queue, &nodes, &vec![Mat4::IDENTITY; node_count]);
        let nodes_view = nodes.create_view(&Default::default());
        let node_buffers = enhanced.is_some().then(|| {
            let buffer = |label| {
                device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                    label: Some(label),
                    contents: bytemuck::cast_slice(&vec![Mat4::IDENTITY.to_cols_array(); node_count]),
                    usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
                })
            };
            (buffer("object nodes"), buffer("object nodes before"))
        });
        // The moving models' motion on screen, for temporal anti-aliasing:
        // where each pixel of theirs was a frame ago, and how far it is.
        let motion = node_buffers.as_ref().map(|(_, nodes_before)| {
            let entry = |binding: u32, ty: wgpu::BufferBindingType| wgpu::BindGroupLayoutEntry {
                binding,
                visibility: visible,
                ty: wgpu::BindingType::Buffer {
                    ty,
                    has_dynamic_offset: false,
                    min_binding_size: None,
                },
                count: None,
            };
            let motion_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
                label: Some("object motion"),
                entries: &[entry(1, wgpu::BufferBindingType::Uniform), entry(2, wgpu::BufferBindingType::Storage { read_only: true })],
            });
            let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                label: Some("object motion"),
                bind_group_layouts: &[Some(&globals_layout), Some(&texture_layout), Some(&motion_layout)],
                immediate_size: 0,
            });
            let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some("object motion"),
                layout: Some(&layout),
                vertex: wgpu::VertexState {
                    module: &shader,
                    entry_point: Some("vs_motion"),
                    compilation_options: Default::default(),
                    buffers: &vertex_layout,
                },
                fragment: Some(wgpu::FragmentState {
                    module: &shader,
                    entry_point: Some("fs_motion"),
                    compilation_options: Default::default(),
                    targets: &[Some(crate::post::MOTION_FORMAT.into())],
                }),
                primitive: wgpu::PrimitiveState::default(),
                depth_stencil: Some(wgpu::DepthStencilState {
                    format: crate::post::MOTION_DEPTH,
                    depth_write_enabled: Some(true),
                    depth_compare: Some(wgpu::CompareFunction::Less),
                    stencil: Default::default(),
                    bias: Default::default(),
                }),
                multisample: Default::default(),
                multiview_mask: None,
                cache: None,
            });
            let views = device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("object motion"),
                size: std::mem::size_of::<MotionViews>() as u64,
                usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            });
            let group = device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("object motion"),
                layout: &motion_layout,
                entries: &[
                    wgpu::BindGroupEntry {
                        binding: 1,
                        resource: views.as_entire_binding(),
                    },
                    wgpu::BindGroupEntry {
                        binding: 2,
                        resource: nodes_before.as_entire_binding(),
                    },
                ],
            });
            (pipeline, views, group)
        });
        let globals = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("object globals"),
            layout: &globals_layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: globals.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::TextureView(&nodes_view),
                },
            ],
        });
        let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("object sampler"),
            address_mode_u: wgpu::AddressMode::Repeat,
            address_mode_v: wgpu::AddressMode::Repeat,
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            mipmap_filter: wgpu::MipmapFilterMode::Linear,
            anisotropy_clamp: crate::graphics::anisotropy(),
            ..Default::default()
        });
        let white = Image {
            size: 1,
            levels: vec![vec![255; 4]],
        };
        let layout = texture_layout;
        let held = std::cell::RefCell::new(crate::gpu_free::Held::default());
        let upload_as = |device, queue, image: &Image, srgb| held.borrow_mut().texture(upload_as(device, queue, image, srgb));
        let upload = |device, queue, image: &Image| upload_as(device, queue, image, true);
        // The physically based materials' pictures, each uploaded once;
        // what a material without one of them reads instead: flat, white.
        let one = |pixel: [u8; 4], srgb: bool| {
            let image = Image { size: 1, levels: vec![pixel.to_vec()] };
            upload_as(device, queue, &image, srgb).create_view(&Default::default())
        };
        let flat = one([128, 128, 255, 255], false);
        let plain = one([255; 4], false);
        let mut pictures: HashMap<(String, bool), wgpu::TextureView> = HashMap::new();
        let mut picture = |name: &str, srgb: bool, blank: &wgpu::TextureView| -> (wgpu::TextureView, bool) {
            if let Some(view) = pictures.get(&(name.to_string(), srgb)) {
                return (view.clone(), true);
            }
            match mesh.pbr_images.get(name) {
                Some(image) if !name.is_empty() => {
                    let view = upload_as(device, queue, image, srgb).create_view(&Default::default());
                    pictures.insert((name.to_string(), srgb), view.clone());
                    (view, true)
                }
                _ => (blank.clone(), false),
            }
        };
        let draws = mesh
            .draws
            .iter()
            .zip(&mesh.names)
            .zip(&mesh.lods)
            .enumerate()
            .map(|(d, (((range, tex), name), &lod))| {
                let tex = upload(device, queue, tex.as_ref().unwrap_or(&white));
                // Its photo material's layer, or -1 for none.
                let surface = mesh.surfaced.then(|| crate::materials::surface(name)).flatten();
                let surface = held.borrow_mut().buffer(device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                    label: Some("object surface"),
                    contents: bytemuck::cast_slice(&[surface.map_or(-1.0, |m| m as f32), crate::materials::backlit(name) as u32 as f32, lod as f32, 0.0]),
                    usage: wgpu::BufferUsages::UNIFORM,
                }));
                let pbr = mesh.draw_pbr.get(d).copied().flatten().and_then(|i| mesh.pbr.get(i));
                let none = slb::Pbr::default();
                let p = pbr.unwrap_or(&none);
                let (normal, has_normal) = picture(&p.normal, false, &flat);
                let (metal_rough, has_mr) = picture(&p.metal_rough, false, &plain);
                let (occlusion, has_occlusion) = picture(&p.occlusion, false, &plain);
                let (emissive, _) = picture(&p.emissive, true, &plain);
                let e = p.emissive_factor;
                let look: [[f32; 4]; 3] = [
                    [p.metallic, p.roughness, p.normal_scale, p.occlusion_strength],
                    [e[0], e[1], e[2], p.specular],
                    [pbr.is_some() as u32 as f32, has_normal as u32 as f32, has_mr as u32 as f32, has_occlusion as u32 as f32],
                ];
                let look = held.borrow_mut().buffer(device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                    label: Some("object look"),
                    contents: bytemuck::cast_slice(&look),
                    usage: wgpu::BufferUsages::UNIFORM,
                }));
                let group = device.create_bind_group(&wgpu::BindGroupDescriptor {
                    label: Some("object texture"),
                    layout: &layout,
                    entries: &[
                        wgpu::BindGroupEntry {
                            binding: 0,
                            resource: wgpu::BindingResource::TextureView(
                                &tex.create_view(&Default::default()),
                            ),
                        },
                        wgpu::BindGroupEntry {
                            binding: 1,
                            resource: wgpu::BindingResource::Sampler(&sampler),
                        },
                        wgpu::BindGroupEntry {
                            binding: 2,
                            resource: surface.as_entire_binding(),
                        },
                        wgpu::BindGroupEntry { binding: 3, resource: wgpu::BindingResource::TextureView(&normal) },
                        wgpu::BindGroupEntry { binding: 4, resource: wgpu::BindingResource::TextureView(&metal_rough) },
                        wgpu::BindGroupEntry { binding: 5, resource: wgpu::BindingResource::TextureView(&occlusion) },
                        wgpu::BindGroupEntry { binding: 6, resource: wgpu::BindingResource::TextureView(&emissive) },
                        wgpu::BindGroupEntry { binding: 7, resource: look.as_entire_binding() },
                    ],
                });
                (range.clone(), group)
            })
            .collect::<Vec<_>>();
        // The far trees' pictures from round about, and their cards'
        // groups reading them in place of the game's flat pictures.
        let impostors = (enhanced.is_some() && crate::impostor::wanted())
            .then(|| {
                let first = vertex_layout[0].as_ref()?;
                crate::impostor::bake(device, queue, &mesh.impostor_species, &mesh.indices, &vertices, first, &draws, &layout)
            })
            .flatten();
        let impostor_draws: Vec<Option<wgpu::BindGroup>> = match &impostors {
            None => Vec::new(),
            Some(imp) => {
                let clamp = device.create_sampler(&wgpu::SamplerDescriptor {
                    label: Some("impostor sampler"),
                    mag_filter: wgpu::FilterMode::Linear,
                    min_filter: wgpu::FilterMode::Linear,
                    mipmap_filter: wgpu::MipmapFilterMode::Linear,
                    ..Default::default()
                });
                let look = held.borrow_mut().buffer(device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                    label: Some("impostor look"),
                    contents: bytemuck::cast_slice(&[[0.0f32; 4]; 3]),
                    usage: wgpu::BufferUsages::UNIFORM,
                }));
                mesh.lods
                    .iter()
                    .zip(&mesh.names)
                    .map(|(&lod, name)| {
                        (lod == 2).then(|| {
                            // w: the pictures' rows, telling the shaders a card
                            // shows them.
                            let surface = held.borrow_mut().buffer(device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                                label: Some("impostor surface"),
                                contents: bytemuck::cast_slice(&[-1.0, crate::materials::backlit(name) as u32 as f32, 2.0, imp.rows as f32]),
                                usage: wgpu::BufferUsages::UNIFORM,
                            }));
                            device.create_bind_group(&wgpu::BindGroupDescriptor {
                                label: Some("impostor"),
                                layout: &layout,
                                entries: &[
                                    wgpu::BindGroupEntry { binding: 0, resource: wgpu::BindingResource::TextureView(&imp.colour) },
                                    wgpu::BindGroupEntry { binding: 1, resource: wgpu::BindingResource::Sampler(&clamp) },
                                    wgpu::BindGroupEntry { binding: 2, resource: surface.as_entire_binding() },
                                    wgpu::BindGroupEntry { binding: 3, resource: wgpu::BindingResource::TextureView(&imp.normal) },
                                    wgpu::BindGroupEntry { binding: 4, resource: wgpu::BindingResource::TextureView(&plain) },
                                    wgpu::BindGroupEntry { binding: 5, resource: wgpu::BindingResource::TextureView(&plain) },
                                    wgpu::BindGroupEntry { binding: 6, resource: wgpu::BindingResource::TextureView(&plain) },
                                    wgpu::BindGroupEntry { binding: 7, resource: look.as_entire_binding() },
                                ],
                            })
                        })
                    })
                    .collect()
            }
        };
        let (cast_order, cast_blocks) = cast_cells(&mesh);
        Some(ObjectRenderer {
            pipeline,
            shadow_pipeline,
            shadow_globals,
            shadow_uniform,
            shadow: None,
            cpu_indices: mesh.indices.clone(),
            cast_indices: None,
            cast_order: Some(cast_order),
            cast_blocks,
            cast_sorted: false,
            vertex_nodes: mesh.vertices.iter().map(|v| v.node).collect(),
            draw_ranges: mesh.draws.iter().map(|(r, _)| r.clone()).collect(),
            lods: mesh.lods.clone(),
            vertices,
            extras,
            indices,
            globals,
            // Everything, till culled.
            seen: vec![mesh.draws.iter().enumerate().map(|(d, (r, _))| (r.clone(), d)).collect(); 1 + crate::enhance::CASCADES],
            draws,
            impostor_draws,
            _impostors: impostors,
            blocks: mesh.blocks.clone(),
            alone: mesh.alone.clone(),
            nodes,
            node_buffers,
            last_nodes: std::cell::RefCell::new(Vec::new()),
            motion,
            animated: mesh.animated.clone(),
            node_count,
            extra_node: mesh.extra_node.map(|n| n as usize),
            extras_shown: true,
            trees: TreeBand::ENHANCED,
            enhanced,
            solid: solid_draws(&mesh),
            held: held.into_inner(),
        })
    }

    /// Moves animated model `index` to `place` on the track, in game
    /// coordinates.
    pub fn set_place(&mut self, index: usize, place: Mat4) {
        if let Some(a) = self.animated.get_mut(index) {
            a.place = place;
        }
    }

    /// Animated model `index`, for a craft the player takes over.
    pub fn animated_mut(&mut self, index: usize) -> Option<&mut AnimatedModel> {
        self.animated.get_mut(index)
    }

    /// Draws animated model `index` see-through, or solid again.
    pub fn set_ghost(&mut self, index: usize, ghost: bool) {
        if let Some(a) = self.animated.get_mut(index) {
            a.ghost = ghost;
        }
    }

    /// Leaves animated model `index` out of the camera's picture (its
    /// shadow stays), or draws it again.
    pub fn set_unseen(&mut self, index: usize, unseen: bool) {
        self.set_unseen_but(index, unseen, &[]);
    }

    /// How long animated model `index`'s pose takes to settle into each
    /// new one, s; 0 for at once.
    pub fn set_settle(&mut self, index: usize, time: f32) {
        if let Some(a) = self.animated.get_mut(index) {
            if a.settle_time != time {
                a.settle_time = time;
                a.settled = Settled::default();
            }
        }
    }

    /// The same, though its frames called `kept` are still drawn.
    /// Whether bike `index` draws its rider's own arms (the Real helmet
    /// cam's: gloves on its grips, ObjectMesh::own_arms).
    pub fn set_own_arms(&mut self, index: usize, on: bool, eye: Option<Vec3>, sink: f32) {
        if let Some(a) = self.animated.get_mut(index) {
            a.own_arms = on;
            a.own_eye = eye;
            a.own_sink = sink;
        }
    }

    pub fn set_unseen_but(&mut self, index: usize, unseen: bool, kept: &[&str]) {
        if let Some(a) = self.animated.get_mut(index) {
            a.unseen = unseen;
            let kept = if unseen { kept.iter().filter_map(|n| a.frame_named(n)).collect() } else { Vec::new() };
            a.kept = kept;
        }
    }

    /// How dirty animated model `index` is drawn, 0 to 1.
    pub fn set_mud(&mut self, index: usize, mud: f32) {
        if let Some(a) = self.animated.get_mut(index) {
            a.mud = mud;
        }
    }

    /// The rush of air past animated model `index`, packed
    /// (crate::flap::pack): a rider's clothes flutter with it in the
    /// enhanced drawing.
    pub fn set_air(&mut self, index: usize, air: f32) {
        if let Some(a) = self.animated.get_mut(index) {
            a.air = air;
        }
    }

    /// Animated model `index`'s coat of dirt (crate::grime::Coat::packed's
    /// second number; 0 for none).
    pub fn set_coat(&mut self, index: usize, coat: f32) {
        if let Some(a) = self.animated.get_mut(index) {
            a.coat = coat;
        }
    }

    /// Plays motion `name` on animated model `index` from `start` seconds,
    /// unless it is already playing.
    pub fn set_motion(&mut self, index: usize, name: &str, start: f32) {
        self.fade_to(index, name, start, 0.0);
    }

    /// As [`set_motion`](Self::set_motion), fading in from the pose before
    /// over `span` seconds (0x4aa1e0).
    pub fn fade_to(&mut self, index: usize, name: &str, start: f32, span: f32) {
        if let Some(a) = self.animated.get_mut(index) {
            a.fade_to(name, start, span);
        }
    }

    /// Mixes motions on animated model `index`: each by name, at a phase
    /// (0 to 1 through it), with a weight, and in a layer (a later layer
    /// replaces the frames it moves). Names it lacks are left out; with
    /// none found the motion playing stays.
    pub fn set_blend(&mut self, index: usize, mix: &[(&str, f32, f32, u8)]) {
        if let Some(a) = self.animated.get_mut(index) {
            a.set_blend(mix);
        }
    }

    /// Whether animated model `index`'s motion has played out by `time`
    /// (the player's +0xc); a looping one never does.
    pub fn motion_done(&self, index: usize, time: f32) -> bool {
        self.animated.get(index).is_some_and(|a| {
            a.motion.is_some_and(|m| {
                let (_, motion, fps, looping) = &a.motions[m];
                !looping && (time - a.motion_start) * fps >= motion.frames.len() as f32
            })
        })
    }

    /// Animated model `index`'s frame called `name`.
    pub fn frame_index(&self, index: usize, name: &str) -> Option<usize> {
        self.animated.get(index)?.frame_named(name)
    }

    /// Where animated model `index`'s frame `name` is at `time`, in game
    /// coordinates.
    pub fn frame_at(&self, index: usize, name: &str, time: f32) -> Option<Vec3> {
        let a = self.animated.get(index)?;
        let frame = a.frame_named(name)?;
        Some(a.frame_position(Some(frame), time))
    }

    /// Where animated model `index`'s frames are at `time`, game
    /// coordinates; `None` for a frame the model lacks.
    /// A copy of animated model `index`.
    pub fn model(&self, index: usize) -> Option<AnimatedModel> {
        self.animated.get(index).cloned()
    }

    pub fn frames_at(&self, index: usize, frames: &[usize], time: f32) -> Vec<Option<Mat4>> {
        let Some(a) = self.animated.get(index) else {
            return vec![None; frames.len()];
        };
        let world = a.posed(time);
        frames.iter().map(|&f| world.get(f).copied()).collect()
    }

    /// As `frames_at`, with the mix `mix` in place of the one drawn.
    pub fn frames_mixed(&self, index: usize, frames: &[usize], time: f32, mix: &[(&str, f32, f32, u8)]) -> Vec<Option<Mat4>> {
        match self.animated.get(index) {
            Some(a) => a.frames_mixed(frames, time, mix),
            None => vec![None; frames.len()],
        }
    }

    /// Turns animated model `index`'s frame `name` by `angle` about its own
    /// x axis, on top of its motion: a bike's wheel.
    pub fn set_spin(&mut self, index: usize, name: &str, angle: f32) {
        let Some(a) = self.animated.get_mut(index) else { return };
        let Some(frame) = a.frame_named(name) else { return };
        match a.spins.iter_mut().find(|s| s.0 == frame) {
            Some(s) => s.1 = angle,
            None => a.spins.push((frame, angle)),
        }
    }

    /// Grows animated model `index`'s frame `name` by `by` about its own
    /// origin, with all that hangs on it; 1 is its own size.
    pub fn set_scale(&mut self, index: usize, name: &str, by: f32) {
        let Some(a) = self.animated.get_mut(index) else { return };
        let Some(frame) = a.frame_named(name) else { return };
        a.scales.retain(|s| s.0 != frame);
        if by != 1.0 {
            a.scales.push((frame, by));
        }
    }

    /// Turns animated model `index`'s frame `name` by `angle` about its own
    /// `axis`, on top of its motion: a propeller or a rotor.
    pub fn set_turn(&mut self, index: usize, name: &str, axis: Vec3, angle: f32) {
        let Some(a) = self.animated.get_mut(index) else { return };
        let Some(frame) = a.frame_named(name) else { return };
        match a.turns.iter_mut().find(|s| s.0 == frame) {
            Some(s) => (s.1, s.2) = (axis, angle),
            None => a.turns.push((frame, axis, angle)),
        }
    }

    /// Squats animated model `index`, a riding rider, by `amount` (0 to
    /// 1) as on a jump's landing; only as drawn.
    pub fn set_squat(&mut self, index: usize, amount: f32) {
        let Some(a) = self.animated.get_mut(index) else { return };
        if amount <= 1e-3 {
            if let Some(s) = &mut a.squat {
                s.1 = 0.0;
            }
            return;
        }
        // A rider: one with a pelvis, a torso and four limbs.
        if a.squat.is_none() {
            let rig = crate::ride_fit::SquatRig::new(&|n| a.frame_named(n));
            a.squat = rig.map(|r| (r, 0.0));
        }
        if let Some(s) = &mut a.squat {
            s.1 = amount;
        }
    }

    /// Slides frame `name` of animated model `index` by `by` in its
    /// parent's space, on top of its motion.
    pub fn set_slide(&mut self, index: usize, name: &str, by: Vec3) {
        let Some(a) = self.animated.get_mut(index) else { return };
        let Some(frame) = a.frame_named(name) else { return };
        match a.slides.iter_mut().find(|s| s.0 == frame) {
            Some(s) => s.1 = by,
            None => a.slides.push((frame, by)),
        }
    }

    /// Holds animated model `index` on its first frame until `time`.
    pub fn set_motion_start(&mut self, index: usize, time: f32) {
        if let Some(a) = self.animated.get_mut(index) {
            a.motion_start = time;
        }
    }

    /// Poses the animated models at `time` seconds.
    pub fn update(&self, queue: &wgpu::Queue, time: f32) {
        if self.animated.is_empty() {
            return;
        }
        let mut nodes = vec![Mat4::IDENTITY; self.node_count];
        if let Some(n) = self.extra_node {
            // Marked still (the spare corner), or folded away to nothing.
            nodes[n] = if self.extras_shown {
                let mut m = Mat4::IDENTITY;
                m.z_axis.w = 1.0;
                m
            } else {
                Mat4::ZERO
            };
        }
        let mut offsets = Vec::new();
        for a in &self.animated {
            let world = a.pose(time, &mut nodes);
            if let Some((morphs, first, rest, derived)) = &a.morph {
                offsets.resize(rest.len(), Vec3::ZERO);
                morphs.apply(&world, &mut offsets);
                // The curves' points follow their corners (crate::curves).
                let from = rest.len() - derived.len();
                for (k, (parents, w)) in derived.iter().enumerate() {
                    let o: Vec3 = parents.iter().zip(w).map(|(&i, &w)| offsets[i as usize] * w).sum();
                    offsets[from + k] = o;
                }
                let moved: Vec<Vertex> = rest
                    .iter()
                    .zip(&offsets)
                    .map(|(v, o)| Vertex {
                        position: (Vec3::from(v.position) + *o).into(),
                        ..*v
                    })
                    .collect();
                let at = *first as u64 * std::mem::size_of::<Vertex>() as u64;
                queue.write_buffer(&self.vertices, at, bytemuck::cast_slice(&moved));
            }
            if let Some((skin, first, rest)) = &a.skin {
                // Only the runs that bend: each run's vertices at rest, one
                // after another, with the bending ones moved.
                let mut starts = Vec::with_capacity(skin.spans.len());
                let mut moved: Vec<Vertex> = Vec::new();
                for span in &skin.spans {
                    starts.push(moved.len());
                    moved.extend_from_slice(rest.get(span.start as usize..span.end as usize).unwrap_or(&[]));
                }
                skin.apply(&world, |v, p, n| {
                    let k = skin.spans.partition_point(|s| s.end <= v);
                    if let (Some(span), Some(&at)) = (skin.spans.get(k), starts.get(k)) {
                        if let Some(m) = moved.get_mut(at + (v - span.start) as usize) {
                            m.position = p.into();
                            m.normal = pack_normal(n.into());
                        }
                    }
                });
                let size = std::mem::size_of::<Vertex>() as u64;
                for (span, &at) in skin.spans.iter().zip(&starts) {
                    let len = span.len().min(moved.len() - at);
                    if len > 0 {
                        let to = (*first as u64 + span.start as u64) * size;
                        queue.write_buffer(&self.vertices, to, bytemuck::cast_slice(&moved[at..at + len]));
                    }
                }
            }
        }
        write_nodes(queue, &self.nodes, &nodes);
        let Some((now, nodes_before)) = &self.node_buffers else { return };
        let data: Vec<[f32; 16]> = nodes.iter().map(Mat4::to_cols_array).collect();
        queue.write_buffer(now, 0, bytemuck::cast_slice(&data));
        // Last frame's, for the moving models' motion on screen.
        let mut last = self.last_nodes.borrow_mut();
        let before = if last.len() == data.len() { &last[..] } else { &data[..] };
        queue.write_buffer(nodes_before, 0, bytemuck::cast_slice(before));
        *last = data;
    }

    /// Draws the moving models' motion on screen (temporal anti-aliasing,
    /// crate::post): seen through `now` this frame and `before` the frame
    /// before (neither shifted for the anti-aliasing), from `camera`, on
    /// a scene `size` pixels.
    pub fn draw_motion(&self, queue: &wgpu::Queue, pass: &mut wgpu::RenderPass<'_>, now: Mat4, before: Mat4, camera: Vec3, size: (u32, u32)) {
        let (Some((pipeline, views, group)), Some(e)) = (&self.motion, &self.enhanced) else { return };
        let Some((indices, draws)) = &e.moving else { return };
        let v = MotionViews {
            now: now.to_cols_array_2d(),
            before: before.to_cols_array_2d(),
            camera: [camera.x, camera.y, camera.z, 0.0],
            size: [size.0 as f32, size.1 as f32, 0.0, 0.0],
        };
        queue.write_buffer(views, 0, bytemuck::bytes_of(&v));
        pass.set_pipeline(pipeline);
        pass.set_bind_group(0, &self.globals, &[]);
        pass.set_bind_group(2, group, &[]);
        pass.set_vertex_buffer(0, self.vertices.slice(..));
        pass.set_index_buffer(indices.slice(..), wgpu::IndexFormat::Uint32);
        for (range, d) in draws {
            pass.set_bind_group(1, &self.draws[*d].1, &[]);
            pass.draw_indexed(range.clone(), 0, 0..1);
        }
    }

    /// Picks what view `slot` (0 the camera, 1 on each sun cascade) can
    /// see through `frustum`, for the draws after.
    /// The eco-system's full trees only as far as their billboards' band,
    /// and those only from it on, by how far each block is from `camera`.
    /// With `occluder`, the ground's hills hide whole blocks too
    /// (crate::cull).
    pub fn cull(&mut self, slot: usize, frustum: &crate::cull::Frustum, camera: Vec3, occluder: Option<&crate::cull::Heightfield>) {
        self.cull_cascade(slot, frustum, frustum, camera, None, occluder);
    }

    /// The same for a sun cascade's slot: what it must hold through
    /// `tight` (enhance::cascade_reach), but the far trees' billboards,
    /// whose blocks' bounds hold only their feet, through its own view
    /// `wide`, as before. With `band`, only what can shade the cascade's
    /// own stretch of ground (enhance::caster_in_cascade); the
    /// billboards are left out of that, their bounds holding only their
    /// feet. The hills hide nothing here: the sun sees round them.
    pub fn cull_cascade(&mut self, slot: usize, tight: &crate::cull::Frustum, wide: &crate::cull::Frustum, camera: Vec3, band: Option<(f32, f32, f32)>, occluder: Option<&crate::cull::Heightfield>) {
        let Some(seen) = self.seen.get_mut(slot) else { return };
        seen.clear();
        let mut runs = Vec::new();
        let blocks = if slot > 0 && self.cast_sorted { &self.cast_blocks } else { &self.blocks };
        for (d, blocks) in blocks.iter().enumerate() {
            // Where a truck is now, as a block around it.
            let truck = self.alone.get(d).copied().flatten().and_then(|m| self.animated.get(m)).map(|a| {
                let at = from_game(a.position());
                [(at - Vec3::splat(TRUCK_REACH), at + Vec3::splat(TRUCK_REACH), self.draw_ranges[d].clone())]
            });
            let blocks: &[Block] = truck.as_ref().map_or(blocks, |b| b);
            let kind = self.lods.get(d).copied().unwrap_or(0);
            let wanted = |b: &&Block| {
                let near = camera.clamp(b.0, b.1).distance(camera);
                let far = (camera - b.0).abs().max((camera - b.1).abs()).length();
                let t = self.trees;
                // What can shade this cascade's ground at all.
                let in_band = kind == 2 || band.map_or(true, |(lo, hi, sun_y)| crate::enhance::caster_in_cascade(near, far, b.1.y - b.0.y, sun_y, lo, hi));
                // What the ground hides from the camera's own view.
                let hidden = slot == 0 && occluder.is_some_and(|o| o.hides(camera, b.0, b.1));
                in_band
                    && !hidden
                    && match kind {
                        1 => near <= t.edge + t.band,
                        2 => far >= t.edge - t.band && near <= t.reach,
                        _ => true,
                    }
            };
            let frustum = if kind == 2 { wide } else { tight };
            crate::cull::runs(blocks.iter().filter(|b| frustum.sees(b.0, b.1) && wanted(b)).map(|b| b.2.clone()), &mut runs);
            seen.extend(runs.drain(..).map(|r| (r, d)));
        }
    }

    /// The animated models whose shadow falls: their triangles, by the
    /// nodes their vertices hang on.
    pub fn set_casters(&mut self, device: &wgpu::Device, models: &[usize]) {
        let nodes: Vec<std::ops::Range<u32>> = models
            .iter()
            .filter_map(|&m| self.animated.get(m))
            .map(|a| a.first_node..a.first_node + a.frames.len() as u32)
            .collect();
        let casts = |i: u32| {
            let n = self.vertex_nodes[i as usize] & NODE;
            nodes.iter().any(|r| r.contains(&n))
        };
        let mut indices = Vec::new();
        let mut draws = Vec::new();
        for (d, range) in self.draw_ranges.iter().enumerate() {
            let start = indices.len() as u32;
            for tri in self.cpu_indices[range.start as usize..range.end as usize].chunks(3) {
                if tri.len() == 3 && casts(tri[0]) {
                    indices.extend_from_slice(tri);
                }
            }
            if indices.len() as u32 > start {
                draws.push((start..indices.len() as u32, d));
            }
        }
        self.shadow = (!indices.is_empty()).then(|| {
            let buffer = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: Some("shadow indices"),
                contents: bytemuck::cast_slice(&indices),
                usage: wgpu::BufferUsages::INDEX,
            });
            (buffer, draws)
        });
    }

    /// The view from the sun the shadow's mask is drawn in, drawing
    /// coordinates.
    pub fn set_shadow_view(&self, queue: &wgpu::Queue, view_proj: Mat4) {
        queue.write_buffer(&self.shadow_uniform, 0, bytemuck::bytes_of(&view_proj.to_cols_array()));
    }

    /// Draws the casters into the shadow's mask.
    pub fn draw_casters(&self, pass: &mut wgpu::RenderPass<'_>) {
        let Some((indices, draws)) = &self.shadow else {
            return;
        };
        pass.set_pipeline(&self.shadow_pipeline);
        pass.set_bind_group(0, &self.globals, &[]);
        pass.set_bind_group(2, &self.shadow_globals, &[]);
        pass.set_vertex_buffer(0, self.vertices.slice(..));
        pass.set_index_buffer(indices.slice(..), wgpu::IndexFormat::Uint32);
        for (range, d) in draws {
            pass.set_bind_group(1, &self.draws[*d].1, &[]);
            pass.draw_indexed(range.clone(), 0, 0..1);
        }
    }

    /// Animated `models` that cast no shadow from the sun: signs over a
    /// rider's head, which aren't there to stand in its light.
    pub fn set_shadowless(&mut self, device: &wgpu::Device, models: &[usize]) {
        let nodes: Vec<std::ops::Range<u32>> = models
            .iter()
            .filter_map(|&m| self.animated.get(m))
            .map(|a| a.first_node..a.first_node + a.frames.len() as u32)
            .collect();
        let casts = |i: u32| {
            let n = self.vertex_nodes[i as usize] & NODE;
            !nodes.iter().any(|r| r.contains(&n))
        };
        // In the cascades' own order, when there is one.
        let sorted = self.cast_order.is_some();
        let mut all = self.cast_order.take().unwrap_or_else(|| self.cpu_indices.clone());
        self.cast_sorted = sorted;
        for tri in all.chunks_mut(3) {
            if tri.len() == 3 && !casts(tri[0]) {
                tri.fill(0);
            }
        }
        self.cast_indices = Some(device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("object casters"),
            contents: bytemuck::cast_slice(&all),
            usage: wgpu::BufferUsages::INDEX,
        }));
        // And indoors, where only the moving models cast.
        if let Some(e) = &mut self.enhanced {
            let mut moving = Vec::new();
            let mut draws = Vec::new();
            for (d, range) in self.draw_ranges.iter().enumerate() {
                let start = moving.len() as u32;
                for tri in self.cpu_indices[range.start as usize..range.end as usize].chunks(3) {
                    if tri.len() == 3 && self.vertex_nodes[tri[0] as usize] & NODE != 0 && casts(tri[0]) {
                        moving.extend_from_slice(tri);
                    }
                }
                if moving.len() as u32 > start {
                    draws.push((start..moving.len() as u32, d));
                }
            }
            e.moving = (!moving.is_empty()).then(|| {
                let buffer = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                    label: Some("moving casters"),
                    contents: bytemuck::cast_slice(&moving),
                    usage: wgpu::BufferUsages::INDEX,
                });
                (buffer, draws)
            });
        }
    }

    /// Sets each sun cascade's view, drawing coordinates.
    pub fn set_cascades(&self, queue: &wgpu::Queue, views: &[Mat4]) {
        if let Some(e) = &self.enhanced {
            for ((buffer, _), view) in e.cascades.iter().zip(views) {
                queue.write_buffer(buffer, 0, bytemuck::bytes_of(&view.to_cols_array()));
            }
        }
    }

    /// The vertices and the nodes that move them, for the ray-traced
    /// shadows to pose the moving models from (crate::rt::Scene::attach).
    pub fn posing(&self) -> Option<(&wgpu::Buffer, &wgpu::Buffer)> {
        Some((&self.vertices, &self.node_buffers.as_ref()?.0))
    }

    /// Draws what the camera sees through `view_proj` into the ray-traced
    /// shadows' depth pass (crate::rt), cut-outs cut out.
    pub fn draw_camera_depth(&self, queue: &wgpu::Queue, pass: &mut wgpu::RenderPass<'_>, view_proj: Mat4) {
        let Some(e) = &self.enhanced else { return };
        let (buffer, group) = &e.cascades[crate::enhance::CASCADES];
        queue.write_buffer(buffer, 0, bytemuck::bytes_of(&view_proj.to_cols_array()));
        pass.set_pipeline(&e.depth);
        pass.set_bind_group(0, &self.globals, &[]);
        pass.set_bind_group(2, group, &[]);
        pass.set_vertex_buffer(0, self.vertices.slice(..));
        pass.set_index_buffer(self.indices.slice(..), wgpu::IndexFormat::Uint32);
        self.draw_seen_depth(pass, 0, e);
    }

    /// Draws every object, or with `moving_only` only the moving models,
    /// into sun cascade `cascade`'s depth.
    pub fn draw_sun_depth(&self, pass: &mut wgpu::RenderPass<'_>, cascade: usize, moving_only: bool) {
        let Some(e) = &self.enhanced else { return };
        pass.set_pipeline(&e.depth);
        pass.set_bind_group(0, &self.globals, &[]);
        pass.set_bind_group(2, &e.cascades[cascade].1, &[]);
        pass.set_vertex_buffer(0, self.vertices.slice(..));
        if moving_only {
            let Some((indices, draws)) = &e.moving else { return };
            pass.set_index_buffer(indices.slice(..), wgpu::IndexFormat::Uint32);
            for solid in [true, false] {
                pass.set_pipeline(if solid { &e.depth_solid } else { &e.depth });
                for (range, d) in draws.iter().filter(|(_, d)| self.solid.get(*d).copied().unwrap_or(false) == solid) {
                    pass.set_bind_group(1, &self.draws[*d].1, &[]);
                    pass.draw_indexed(range.clone(), 0, 0..1);
                }
            }
            return;
        }
        pass.set_index_buffer(self.cast_indices.as_ref().unwrap_or(&self.indices).slice(..), wgpu::IndexFormat::Uint32);
        self.draw_seen_depth(pass, 1 + cascade, e);
    }

    /// Draws what view `slot` sees into a depth pass from the sun or the
    /// camera: the solid draws first without their pictures, then the
    /// ones with cut-outs. Only the nearest depth stays, whatever the
    /// order, so it is the same.
    fn draw_seen_depth(&self, pass: &mut wgpu::RenderPass<'_>, slot: usize, e: &Enhanced) {
        for solid in [true, false] {
            pass.set_pipeline(if solid { &e.depth_solid } else { &e.depth });
            let mut bound = None;
            for (range, d) in self.seen[slot].iter().filter(|(_, d)| self.solid.get(*d).copied().unwrap_or(false) == solid) {
                if bound != Some(*d) {
                    pass.set_bind_group(1, &self.draws[*d].1, &[]);
                    bound = Some(*d);
                }
                pass.draw_indexed(range.clone(), 0, 0..1);
            }
        }
    }

    /// Draws what view `slot` sees, each run with its texture; the far
    /// trees' cards with their pictures from round about, if `impostors`.
    fn draw_seen(&self, pass: &mut wgpu::RenderPass<'_>, slot: usize, impostors: bool) {
        let mut bound = None;
        for (range, d) in &self.seen[slot] {
            if bound != Some(*d) {
                let own = impostors.then(|| self.impostor_draws.get(*d)).flatten().and_then(Option::as_ref);
                pass.set_bind_group(1, own.unwrap_or(&self.draws[*d].1), &[]);
                bound = Some(*d);
            }
            pass.draw_indexed(range.clone(), 0, 0..1);
        }
    }

    /// Draws the objects lit and shadowed as the enhanced drawing does,
    /// with its shared group; without it, as the game does.
    pub fn draw_enhanced(&self, pass: &mut wgpu::RenderPass<'_>, shared: &wgpu::BindGroup) {
        let Some(e) = &self.enhanced else {
            return self.draw(pass);
        };
        pass.set_pipeline(&e.lit);
        pass.set_bind_group(3, shared, &[]);
        if let Some(extras) = &self.extras {
            pass.set_vertex_buffer(1, extras.slice(..));
        }
        self.draw_with(pass, true);
    }

    pub fn draw(&self, pass: &mut wgpu::RenderPass<'_>) {
        pass.set_pipeline(&self.pipeline);
        self.draw_with(pass, false);
    }

    fn draw_with(&self, pass: &mut wgpu::RenderPass<'_>, impostors: bool) {
        pass.set_bind_group(0, &self.globals, &[]);
        pass.set_vertex_buffer(0, self.vertices.slice(..));
        pass.set_index_buffer(self.indices.slice(..), wgpu::IndexFormat::Uint32);
        self.draw_seen(pass, 0, impostors);
    }
}

/// The cells the cascades' blocks are cut into, ft a side.
const CAST_CELL: f32 = 40.0;

/// `mesh`'s indices with each still block's triangles sorted again into
/// [`CAST_CELL`] cells, each cell's in their order, and each draw's
/// blocks of those cells (the moving models' block as it was).
fn cast_cells(mesh: &ObjectMesh) -> (Vec<u32>, Vec<Vec<Block>>) {
    let mut out = mesh.indices.clone();
    let mut all = Vec::with_capacity(mesh.blocks.len());
    for blocks in &mesh.blocks {
        let mut cells: Vec<Block> = Vec::new();
        for b in blocks {
            let (start, end) = (b.2.start as usize, b.2.end as usize);
            // The moving models' block (unbounded), or an empty one.
            if b.0.x == f32::MIN || start >= end || end > mesh.indices.len() {
                cells.push(b.clone());
                continue;
            }
            let point = |i: u32| mesh.vertices.get(i as usize).map_or(Vec3::ZERO, |v| Vec3::from(v.position));
            let mut tris: Vec<((i32, i32), &[u32])> = mesh.indices[start..end]
                .chunks_exact(3)
                .map(|t| {
                    let mid = (point(t[0]) + point(t[1]) + point(t[2])) / 3.0;
                    (((mid.z / CAST_CELL).floor() as i32, (mid.x / CAST_CELL).floor() as i32), t)
                })
                .collect();
            tris.sort_by_key(|t| t.0);
            let mut at = start;
            let mut last = None;
            for (k, tri) in tris {
                if last != Some(k) {
                    cells.push((Vec3::splat(f32::MAX), Vec3::splat(f32::MIN), at as u32..at as u32));
                    last = Some(k);
                }
                let c = cells.last_mut().unwrap();
                for &i in tri {
                    c.0 = c.0.min(point(i));
                    c.1 = c.1.max(point(i));
                }
                out[at..at + 3].copy_from_slice(tri);
                at += 3;
                c.2.end = at as u32;
            }
            // A ragged end (never, by how blocks are made) left as it was.
        }
        all.push(cells);
    }
    (out, all)
}

/// Whether each of `mesh`'s draws is solid in fs_depth: not a tree that
/// fades by distance, and every texel of its picture, at every size,
/// times the least of its vertices' colours' alpha, at least the cut (a
/// little over half, for the filtering's rounding). A filtered texel is a
/// blend of these, so it never falls under the cut either.
fn solid_draws(mesh: &ObjectMesh) -> Vec<bool> {
    mesh.draws
        .iter()
        .enumerate()
        .map(|(d, (range, image))| {
            if mesh.lods.get(d).copied().unwrap_or(0) != 0 {
                return false;
            }
            let texel = image.as_ref().map_or(255, |i| i.levels.iter().flat_map(|l| l.chunks_exact(4).map(|p| p[3])).min().unwrap_or(255));
            let corner = mesh.indices[range.start as usize..range.end as usize]
                .iter()
                .filter_map(|&i| mesh.vertices.get(i as usize))
                .map(|v| v.color[3])
                .min()
                .unwrap_or(255);
            (texel as f32 / 255.0) * (corner as f32 / 255.0) >= 0.51
        })
        .collect()
}

/// How far a decal is lifted off the face it lies on, and each side of a
/// thin wall moved out, ft: enough that the depth buffer tells them apart
/// far off, little enough that the ray-traced shadows' rays starting by a
/// thin roof's edge find no gap to slip through.
const DECAL_LIFT: f32 = 0.03;
/// How thin a wall's two sides are parted from, ft.
const THIN_WALL: f32 = 0.1;

/// Parts a model's faces that lie in the very same plane, over one
/// another: a depth buffer cannot tell which is in front, and far off
/// they flicker through one another (the game drew them in order, and
/// only the side facing the eye). Two kinds:
///
/// * A wall with an outside and an inside, back to back and in one
///   plane or a hair apart (a tent's sides, a fifth of an inch thick):
///   each moves a little the way it faces, so each is in front from its
///   own side.
/// * A decal on a face (a logo, a sign), facing the same way: the smaller
///   of the two is lifted off the bigger.
fn lift_decals(mut model: slb::Model) -> slb::Model {
    let Some(lod) = model.lods.first_mut() else { return model };
    struct Tri {
        surface: usize,
        corners: [u16; 3],
        points: [Vec3; 3],
        normal: Vec3,
        area: f32,
    }
    let mut tris = Vec::new();
    for (surface, s) in lod.surfaces.iter().enumerate() {
        for f in &s.faces {
            let p = f.map(|i| s.positions.get(i as usize).copied().map_or(Vec3::ZERO, Vec3::from));
            let cross = (p[1] - p[0]).cross(p[2] - p[0]);
            let area = cross.length() * 0.5;
            if area > 1e-6 {
                // Facing as its corners' normals say (the game lights by
                // them): the windings are not to be trusted.
                let lit: Vec3 = f.iter().filter_map(|&i| s.normals.get(i as usize)).map(|n| Vec3::from(*n)).sum();
                let normal = cross.normalize() * if cross.dot(lit) < 0.0 { -1.0 } else { 1.0 };
                tris.push(Tri { surface, corners: *f, points: p, normal, area });
            }
        }
    }
    // Whether `p` is over triangle `t`, in its plane.
    let over = |t: &Tri, p: Vec3| {
        (0..3).all(|k| {
            let (a, b) = (t.points[k], t.points[(k + 1) % 3]);
            let wound = (t.points[1] - t.points[0]).cross(t.points[2] - t.points[0]);
            (b - a).cross(p - a).dot(wound) >= -1e-6
        })
    };
    let middle_of = |t: &Tri| (t.points[0] + t.points[1] + t.points[2]) / 3.0;
    let mut lifts: Vec<(usize, u16, Vec3)> = Vec::new();
    for a in &tris {
        let middle = middle_of(a);
        let flat = |b: &Tri| a.points.iter().all(|p| (*p - b.points[0]).dot(b.normal).abs() < 0.01);
        let lift = tris.iter().any(|b| {
            let facing = a.normal.dot(b.normal);
            // Back to back, one over the other; or a decal on a bigger
            // face.
            (facing < -0.999
                && a.points.iter().all(|p| {
                    let behind = (b.points[0] - *p).dot(b.normal);
                    (-0.01..THIN_WALL).contains(&behind)
                })
                && (over(b, middle) || over(a, middle_of(b))))
                || (facing > 0.999 && b.area > a.area * 1.5 && flat(b) && over(b, middle))
        });
        if lift {
            lifts.extend(a.corners.iter().map(|&i| (a.surface, i, a.normal * DECAL_LIFT)));
        }
    }
    // Each corner once, however many of its triangles are decals.
    lifts.sort_by_key(|l| (l.0, l.1));
    lifts.dedup_by_key(|l| (l.0, l.1));
    for (surface, i, lift) in lifts {
        if let Some(p) = lod.surfaces[surface].positions.get_mut(i as usize) {
            *p = (Vec3::from(*p) + lift).into();
        }
    }
    model
}

/// A skin of `#m1:<texture>` gives a model's second material that texture
/// (the flag girl's white flag).
pub const SECOND: &str = "#m1:";

/// A skin of `#plate:<number>` gives a bike its rider's number, and
/// `#plate:<number>:<paint>` its paint too.
pub const PLATE: &str = "#plate:";
/// After [`PLATE`]: a free-pack plate, drawn as a whole board.
const BOARD_MARK: &str = "board";

/// A plate as a whole board: the number dark on white, set in the middle,
/// for the free pack's bikes, whose plates have no paint under them.
fn board_plate(clear: &Texture) -> Texture {
    const SIDE: usize = 64;
    let top = &clear.levels[0];
    let mut level = vec![0xffffu16; SIDE * SIDE];
    for y in 0..SIDE {
        // The digits sit in rows 4..36; move them to the middle.
        let Some(sy) = y.checked_sub(12).filter(|&sy| sy < SIDE) else { continue };
        for x in 0..SIDE {
            let a = (top[sy * SIDE + x] >> 12) as u32;
            // Mix white towards near-black by the digit's cover.
            let v = (15 - a * 14 / 15) as u16;
            level[y * SIDE + x] = 0xf000 | v << 8 | v << 4 | v;
        }
    }
    let mut levels = vec![level];
    while levels.last().unwrap().len() > 1 {
        let prev = levels.last().unwrap();
        let side = (prev.len() as f32).sqrt() as usize;
        let half = side / 2;
        let mut next = Vec::with_capacity(half * half);
        for y in 0..half {
            for x in 0..half {
                let mut sum = [0u32; 4];
                for (ox, oy) in [(0, 0), (1, 0), (0, 1), (1, 1)] {
                    let p = prev[(y * 2 + oy) * side + x * 2 + ox];
                    for (c, s) in sum.iter_mut().enumerate() {
                        *s += (p >> (c * 4) & 15) as u32;
                    }
                }
                next.push(sum.iter().enumerate().map(|(c, s)| ((s / 4) as u16) << (c * 4)).sum());
            }
        }
        levels.push(next);
    }
    Texture { size: SIDE as u32, format: mm2_formats::trn::PixelFormat::Argb4444, levels }
}

/// A number plate's texture as the game paints it (0x418300, 0x418380,
/// 0x418470): a clear 64×64 surface with the digits of `BikeNumbers128.tga`
/// (white, 32 high, four to a row) copied in, centred.
fn plate(digits: &Texture, number: u32) -> Texture {
    const SIDE: usize = 64;
    // Each digit's width; the 1 is narrower.
    let width = |d: u32| if d == 1 { 13 } else { 19 };
    let number = number.min(999);
    let shown: Vec<u32> = number
        .to_string()
        .bytes()
        .map(|b| (b - b'0') as u32)
        .collect();
    let total: i32 = shown.iter().map(|&d| width(d)).sum();
    let mut x = 28 - total / 2;
    let mut level = vec![0u16; SIDE * SIDE];
    let src = &digits.levels[0];
    let src_side = digits.size as usize;
    for d in shown {
        let (col, row) = ((d % 4) as usize, (d / 4) as usize);
        for y in 0..32 {
            for dx in 0..width(d) {
                let (tx, ty) = (x + 4 + dx, 4 + y as i32);
                if !(0..60).contains(&tx) {
                    continue;
                }
                let (sx, sy) = (col * 32 + dx as usize, row * 32 + y);
                if sx < src_side && sy < src_side {
                    level[ty as usize * SIDE + tx as usize] = src[sy * src_side + sx];
                }
            }
        }
        x += width(d);
    }
    // Mips by halving, channel by channel.
    let mut levels = vec![level];
    while levels.last().unwrap().len() > 1 {
        let prev = levels.last().unwrap();
        let side = (prev.len() as f32).sqrt() as usize;
        let half = side / 2;
        let mut next = Vec::with_capacity(half * half);
        for y in 0..half {
            for x in 0..half {
                let mut sum = [0u32; 4];
                for (ox, oy) in [(0, 0), (1, 0), (0, 1), (1, 1)] {
                    let p = prev[(y * 2 + oy) * side + x * 2 + ox];
                    for (c, s) in sum.iter_mut().enumerate() {
                        *s += (p >> (c * 4) & 15) as u32;
                    }
                }
                next.push(
                    sum.iter()
                        .enumerate()
                        .map(|(c, s)| ((s / 4) as u16) << (c * 4))
                        .sum(),
                );
            }
        }
        levels.push(next);
    }
    Texture {
        size: SIDE as u32,
        format: mm2_formats::trn::PixelFormat::Argb4444,
        levels,
    }
}

fn upload(device: &wgpu::Device, queue: &wgpu::Queue, tex: &Image) -> wgpu::Texture {
    upload_as(device, queue, tex, true)
}

/// `tex` as a texture of colours (`srgb`), or of plain numbers (normals,
/// roughness).
fn upload_as(device: &wgpu::Device, queue: &wgpu::Queue, tex: &Image, srgb: bool) -> wgpu::Texture {
    let data = tex.levels.concat();
    device.create_texture_with_data(
        queue,
        &wgpu::TextureDescriptor {
            label: Some("object texture"),
            size: wgpu::Extent3d {
                width: tex.size,
                height: tex.size,
                depth_or_array_layers: 1,
            },
            mip_level_count: tex.levels.len() as u32,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: if srgb { wgpu::TextureFormat::Rgba8UnormSrgb } else { wgpu::TextureFormat::Rgba8Unorm },
            usage: wgpu::TextureUsages::TEXTURE_BINDING,
            view_formats: &[],
        },
        wgpu::util::TextureDataOrder::LayerMajor,
        &data,
    )
}

/// A file name without the folders before it.
fn bare(name: &str) -> &str {
    name.rsplit(['\\', '/']).next().unwrap_or(name)
}

#[cfg(test)]
mod tree_band_tests {
    use super::tree_band;

    #[test]
    fn the_default_detail_draws_whole_trees_near_and_billboards_to_576_ft() {
        let t = tree_band(6);
        assert_eq!((t.edge - t.band / 2.0, t.edge + t.band / 2.0, t.reach), (50.0, 105.0, 576.0));
        assert_eq!(tree_band(9).reach, 768.0);
        assert_eq!(tree_band(20), tree_band(9));
    }
}
