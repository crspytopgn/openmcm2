//! The builder's "AI riders": the game's computer riders lapping the track
//! right here in the builder's own view, as the Tools page's "Watch an AI
//! lap" has them (`mm2-preview`, site/tools/ailap.js). The riders are the
//! game's AI and bike physics on the baked track; each is drawn as our own
//! small Free Pack rider and bike in block colours (site/tools/ailap-rider.bin),
//! or as a dot when the view is far off. Their frame is the race's fixed
//! one, so a faster watch runs more frames, never longer ones.

use super::view::{linear, Vertex};
use glam::Vec3;
use mm2_preview::{Sim, POSE};

/// Farther than this the riders are dots, ft (as the page has it).
pub const DOTS_FROM: f32 = 260.0;

/// Each rider's paint, by its place on the gate (the page's colours).
pub const COLOURS: [u32; 8] = [0xd8452b, 0x2f6fd6, 0xe0b322, 0x3a9d4f, 0xf2f2f2, 0x8a4fd1, 0xe07a1f, 0x1fb3b3];

pub fn rgb(c: u32) -> [f32; 3] {
    [(c >> 16 & 255) as f32 / 255.0, (c >> 8 & 255) as f32 / 255.0, (c & 255) as f32 / 255.0]
}

/// The rider and bike, cut down to a couple of thousand flat triangles in
/// four parts: the paint, the rider's kit, the dark parts and the metal.
/// In the game's frame: x to the right, y up, z forward, feet.
struct Model {
    parts: [Vec<[Vec3; 3]>; 4],
}

static MODEL: std::sync::OnceLock<Model> = std::sync::OnceLock::new();

fn model() -> &'static Model {
    MODEL.get_or_init(|| {
        let b: &[u8] = include_bytes!("../../../../site/tools/ailap-rider.bin");
        let u16_at = |o: usize| u16::from_le_bytes([b[o], b[o + 1]]);
        let mut o = 4;
        let mut parts: [Vec<[Vec3; 3]>; 4] = Default::default();
        for part in &mut parts {
            let (nv, nt) = (u16_at(o) as usize, u16_at(o + 2) as usize);
            o += 4;
            let mut at = Vec::with_capacity(nv);
            for _ in 0..nv {
                let c = |k: usize| i16::from_le_bytes([b[o + k * 2], b[o + k * 2 + 1]]) as f32 / 1000.0;
                at.push(Vec3::new(c(0), c(1), c(2)));
                o += 6;
            }
            for _ in 0..nt {
                let i = |k: usize| u16_at(o + k * 2) as usize;
                part.push([at[i(0)], at[i(1)], at[i(2)]]);
                o += 6;
            }
        }
        Model { parts }
    })
}

pub struct AiLap {
    pub sim: Sim,
    /// The baked track they ride, kept to start again without baking.
    pub env: Vec<u8>,
    pub supercross: bool,
}

impl AiLap {
    pub fn start(env: Vec<u8>, count: usize, supercross: bool) -> Result<AiLap, String> {
        let sim = Sim::open(env.clone(), count, supercross)?;
        Ok(AiLap { sim, env, supercross })
    }

    /// Back to the gate with `count` riders.
    pub fn again(&mut self, count: usize) {
        if let Ok(sim) = Sim::open(self.env.clone(), count, self.supercross) {
            self.sim = sim;
        }
    }

    /// Each rider's place, forward and up (game coordinates), between its
    /// last two frames.
    pub fn stances(&self) -> Vec<(Vec3, Vec3, Vec3)> {
        self.sim
            .poses()
            .chunks_exact(POSE)
            .map(|p| (Vec3::new(p[0], p[1], p[2]), Vec3::new(p[3], p[4], p[5]), Vec3::new(p[6], p[7], p[8])))
            .collect()
    }

    /// The riders nearer `eye` than [`DOTS_FROM`], as triangles in the
    /// builder's drawing space (the game's z turned round).
    pub fn triangles(&self, eye: Vec3) -> Vec<Vertex> {
        let m = model();
        let mut out = Vec::new();
        for (i, (p, f, u)) in self.stances().into_iter().enumerate() {
            if p.distance(eye) > DOTS_FROM {
                continue;
            }
            let z = f.normalize_or(Vec3::Z);
            let x = u.cross(z).normalize_or(Vec3::X);
            let y = z.cross(x);
            let paint = rgb(COLOURS[i % COLOURS.len()]);
            let kit = paint.map(|c| c + (1.0 - c) * 0.45);
            let colours = [paint, kit, rgb(0x1d1c1a), rgb(0x9c9a96)].map(linear);
            let put = |v: Vec3| {
                let w = p + x * v.x + y * v.y + z * v.z;
                Vec3::new(w.x, w.y, -w.z)
            };
            for (part, colour) in m.parts.iter().zip(colours) {
                for t in part {
                    let [a, b, c] = t.map(put);
                    let normal = (b - a).cross(c - a).normalize_or(Vec3::Y).to_array();
                    for v in [a, b, c] {
                        out.push(Vertex { position: v.to_array(), normal, color: colour });
                    }
                }
            }
        }
        out
    }

    /// The race clock, the lap the leader is on, and the best lap so far:
    /// "0:42.3  ·  lap 2  ·  best lap 0:38.1".
    pub fn summary(&self) -> String {
        let clock = |s: f32| format!("{}:{:04.1}", (s / 60.0).floor() as u32, s % 60.0);
        let laps = self.sim.laps();
        let mut most = 0.0f32;
        let mut best = 0.0f32;
        for l in laps.chunks_exact(3) {
            most = most.max(l[0]);
            if l[2] > 0.0 && (best == 0.0 || l[2] < best) {
                best = l[2];
            }
        }
        let mut s = format!("{}  \u{b7}  lap {}", clock(self.sim.clock()), (most as u32 + 1).min(99));
        if best > 0.0 {
            s += &format!("  \u{b7}  best lap {}", clock(best));
        }
        s
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_rider_model_reads() {
        let m = model();
        let tris: usize = m.parts.iter().map(Vec::len).sum();
        assert!(tris > 500, "{tris} triangles");
        // About a bike and rider's size: some feet long and tall.
        let (mut lo, mut hi) = (Vec3::splat(f32::MAX), Vec3::splat(f32::MIN));
        for t in m.parts.iter().flatten().flatten() {
            lo = lo.min(*t);
            hi = hi.max(*t);
        }
        let size = hi - lo;
        assert!(size.z > 4.0 && size.z < 10.0 && size.y > 3.0 && size.y < 8.0, "{size:?}");
    }
}
