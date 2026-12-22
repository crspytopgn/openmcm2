//! Dakar stages (the Dakar mode extra): a long rally loop through a big
//! desert, made from scratch like the Free Pack's tracks. The riding is
//! the game's own; the stage is what is Dakar about it: a loop out from
//! the bivouac and back over every kind of desert ground (fast piste over
//! gravel plains, a dry riverbed, a rocky plateau, camel grass, a crossing
//! of dune ridges, fesh-fesh powder and a village with a speed limit),
//! with waypoints to find and a roadbook to follow.
//!
//! Beside the usual track files the stage's `.ENV` carries `<stem>.dkr`,
//! the stage's waypoints, roadbook notes and speed zones (see
//! [`write_dkr`]), which the game reads for the Dakar rules.

use super::*;

/// The stages, built on the player's machine the first time they are
/// ridden (as the Free Pack's own tracks are).
pub const STAGES: &[Def] = &[Def {
    file: "DAKAR01",
    name: "Dakar Stage 1 - Wadi Rimal Loop",
    kind: Kind::Baja,
    biome: Biome::Dunes,
    sky: Some("terra12.cub"),
    seed: 2027,
    style: Style::Dakar,
}];

/// Height samples per side and feet between them: 16,128 ft (4.9 km) a
/// side, over five times a Baja's ground.
pub const SIZE: usize = 2305;
pub const SCALE: f32 = 7.0;

/// Feet in a kilometre.
pub const KM: f32 = 3280.84;

/// The kinds of desert a stage crosses, each a stretch of the loop.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Ground {
    /// A fast gravel track over a stony plain.
    Piste,
    /// A dry riverbed winding between rocky banks, soft sand on its floor.
    Oued,
    /// A stony plateau broken by ledges.
    Rocks,
    /// Sand covered in tufts of camel grass, each on its own hump.
    CamelGrass,
    /// Ridges of dunes across the way.
    Dunes,
    /// Flats of fine pale powder.
    Fesh,
    /// A village on the piste, with a speed limit through it.
    Village,
}

impl Ground {
    /// What the roadbook says on entering it.
    pub fn note(self) -> &'static str {
        match self {
            Ground::Piste => "PISTE",
            Ground::Oued => "DRY RIVER",
            Ground::Rocks => "ROCKS",
            Ground::CamelGrass => "CAMEL GRASS",
            Ground::Dunes => "DUNES",
            Ground::Fesh => "FESH-FESH",
            Ground::Village => "VILLAGE",
        }
    }

    /// The roadbook's track kind: drawn solid on a piste, dashed off it.
    pub fn track(self) -> &'static str {
        match self {
            Ground::Piste | Ground::Village => "P",
            Ground::Oued => "O",
            Ground::Dunes => "D",
            _ => "H",
        }
    }
}

/// The loop's stretches: where each starts, as a share of the way round.
const STRETCHES: [(f32, Ground); 8] = [
    (0.0, Ground::Piste),
    (0.14, Ground::Oued),
    (0.28, Ground::Rocks),
    (0.40, Ground::CamelGrass),
    (0.50, Ground::Dunes),
    (0.68, Ground::Fesh),
    (0.76, Ground::Village),
    (0.84, Ground::Piste),
];

/// The village's speed limit, km/h, and how long the limited stretch
/// through its middle is, ft.
pub const VILLAGE_LIMIT: f32 = 60.0;
const VILLAGE_ZONE: f32 = 900.0;

/// The stage's ground kinds by index (the order of `STRETCHES`).
fn stretch_at(f: f32) -> usize {
    let f = f.rem_euclid(1.0);
    STRETCHES.iter().rposition(|s| s.0 <= f).unwrap_or(0)
}

/// A waypoint: shown in the roadbook (V) or masked (M, found only by the
/// tablet's arrow once near).
#[derive(Clone, Copy, Debug)]
struct Waypoint {
    kind: char,
    along: f32,
    at: [f32; 2],
}

/// A roadbook note.
#[derive(Clone, Debug)]
struct Note {
    along: f32,
    /// The heading to take after it, degrees from north (+z), clockwise.
    cap: f32,
    /// The turn it asks for, degrees, + to the right.
    turn: f32,
    danger: u8,
    track: &'static str,
    text: String,
}

/// Heading in degrees from north (+z) clockwise (east is +x).
fn cap_of(d: [f32; 2]) -> f32 {
    d[0].atan2(d[1]).to_degrees().rem_euclid(360.0)
}

/// The route: the loop, with the share of the way round its base shape
/// had at each point (which stretch it is in).
struct Route {
    course: Course,
    /// The stretch each course point is in.
    stretch: Vec<u8>,
    /// Where each stretch starts, ft along.
    starts: [f32; 8],
}

impl Route {
    fn stretch_along(&self, s: f32) -> usize {
        let s = s.rem_euclid(self.course.length);
        self.starts.iter().rposition(|&a| a <= s).unwrap_or(0)
    }
}

/// Lays out the loop: a big star-shaped ring round the middle of the
/// land, bent the way each stretch runs (a riverbed meanders, rocks
/// zig-zag, a village's road runs straight).
fn route(rng: &mut Rng, span: f32, seed: u32) -> Route {
    let centre = [span / 2.0, span / 2.0];
    for attempt in 0..60u32 {
        let calm = 1.0 - attempt as f32 / 70.0;
        let r = span * rng.range(0.33, 0.36);
        let squash = rng.range(0.82, 0.95);
        let base = star_loop(rng, centre, [r, r * squash], 400.0, 1200.0);
        let n = base.points.len();
        let mut raw = Vec::with_capacity(n);
        let mut share = Vec::with_capacity(n);
        for i in 0..n {
            let f = base.along[i] / base.length;
            let s = base.along[i];
            let (p, d) = base.at(s);
            let side = [-d[1], d[0]];
            // Each stretch's own bends, faded in and out at its ends.
            let mut off = 0.0;
            for (k, &(start, ground)) in STRETCHES.iter().enumerate() {
                let end = STRETCHES.get(k + 1).map_or(1.0, |e| e.0);
                let w = smooth((f - start) * base.length / 500.0) * smooth((end - f) * base.length / 500.0);
                if w <= 0.0 {
                    continue;
                }
                let local = (f - start) * base.length;
                off += w * match ground {
                    Ground::Oued => 230.0 * (local / 1150.0 * TAU).sin() + 20.0 * (local / 520.0 * TAU).sin(),
                    Ground::Rocks => 150.0 * (local / 1350.0 * TAU).sin(),
                    Ground::CamelGrass => 150.0 * (local / 1700.0 * TAU).sin(),
                    Ground::Dunes => 230.0 * (local / 2300.0 * TAU).sin(),
                    Ground::Fesh => 130.0 * (local / 1900.0 * TAU).sin(),
                    Ground::Village => 0.0,
                    Ground::Piste => 210.0 * (local / 2500.0 * TAU).sin(),
                } * calm;
            }
            // And a slow wander everywhere but the village.
            let vill = STRETCHES.iter().position(|s| s.1 == Ground::Village).unwrap_or(0);
            let (vs, ve) = (STRETCHES[vill].0, STRETCHES[vill + 1].0);
            let wander = 1.0 - smooth((f - vs) * base.length / 400.0) * smooth((ve - f) * base.length / 400.0);
            off += (noise(p[0] / 1900.0, p[1] / 1900.0, seed + 7 + attempt) - 0.5) * 2.0 * 330.0 * calm * wander;
            raw.push([p[0] + side[0] * off, p[1] + side[1] * off]);
            share.push(f);
        }
        // The loop's points are 4 ft apart, and moved hundreds of feet
        // sideways their small unevenness turns into kinks: iron them out.
        for _ in 0..3 {
            raw = (0..n)
                .map(|i| {
                    let mut sum = [0.0f32; 2];
                    for k in 0..31 {
                        let q = raw[(i + n + k - 15) % n];
                        sum = [sum[0] + q[0], sum[1] + q[1]];
                    }
                    [sum[0] / 31.0, sum[1] / 31.0]
                })
                .collect();
        }
        let course = Course::new(&raw, 4.0);
        if course.tightest() < 70.0 || course.crosses(380.0) {
            continue;
        }
        // Each course point's share of the base loop, through the raw
        // points' lengths.
        let mut lens = vec![0.0f32; raw.len() + 1];
        for i in 0..raw.len() {
            let (a, b) = (raw[i], raw[(i + 1) % raw.len()]);
            lens[i + 1] = lens[i] + ((b[0] - a[0]).powi(2) + (b[1] - a[1]).powi(2)).sqrt();
        }
        let total = lens[raw.len()];
        let mut stretch = Vec::with_capacity(course.points.len());
        let mut starts = [f32::MAX; 8];
        let mut j = 0;
        for (i, &a) in course.along.iter().enumerate() {
            let at = a / course.length * total;
            while j + 1 < raw.len() && lens[j + 1] <= at {
                j += 1;
            }
            let k = stretch_at(share[j]);
            stretch.push(k as u8);
            if starts[k] == f32::MAX {
                starts[k] = course.along[i];
            }
        }
        starts[0] = 0.0;
        for k in 1..8 {
            if starts[k] == f32::MAX {
                starts[k] = starts[k - 1];
            }
        }
        eprintln!("dakar route: {:.1} km, tightest {:.0} ft (try {attempt})", course.length / KM, course.tightest());
        return Route { course, stretch, starts };
    }
    panic!("no Dakar route fits");
}

/// Each land sample's nearest route point and its distance, ft.
fn nearest(n: usize, scale: f32, course: &Course) -> (Vec<f32>, Vec<u32>) {
    let mut d = vec![f32::MAX; n * n];
    let mut idx = vec![u32::MAX; n * n];
    let pts = &course.points;
    let dist = |i: usize, k: u32| {
        let (x, z) = ((i % n) as f32 * scale, (i / n) as f32 * scale);
        let p = pts[k as usize];
        ((x - p[0]).powi(2) + (z - p[1]).powi(2)).sqrt()
    };
    for (k, p) in pts.iter().enumerate() {
        let (cx, cz) = ((p[0] / scale).round() as isize, (p[1] / scale).round() as isize);
        for z in cz - 2..=cz + 2 {
            for x in cx - 2..=cx + 2 {
                if x < 0 || z < 0 || x >= n as isize || z >= n as isize {
                    continue;
                }
                let i = z as usize * n + x as usize;
                let e = dist(i, k as u32);
                if e < d[i] {
                    d[i] = e;
                    idx[i] = k as u32;
                }
            }
        }
    }
    for _ in 0..2 {
        for z in 0..n {
            for x in 0..n {
                let i = z * n + x;
                for j in [(x > 0).then(|| i - 1), (z > 0).then(|| i - n), (z > 0 && x > 0).then(|| i - n - 1), (z > 0 && x + 1 < n).then(|| i - n + 1)].into_iter().flatten() {
                    if idx[j] != u32::MAX && idx[j] != idx[i] {
                        let e = dist(i, idx[j]);
                        if e < d[i] {
                            d[i] = e;
                            idx[i] = idx[j];
                        }
                    }
                }
            }
        }
        for z in (0..n).rev() {
            for x in (0..n).rev() {
                let i = z * n + x;
                for j in [(x + 1 < n).then(|| i + 1), (z + 1 < n).then(|| i + n), (z + 1 < n && x + 1 < n).then(|| i + n + 1), (z + 1 < n && x > 0).then(|| i + n - 1)].into_iter().flatten() {
                    if idx[j] != u32::MAX && idx[j] != idx[i] {
                        let e = dist(i, idx[j]);
                        if e < d[i] {
                            d[i] = e;
                            idx[i] = idx[j];
                        }
                    }
                }
            }
        }
    }
    (d, idx)
}

/// How much of each stretch the ground at `along` (ft round the loop) is,
/// blending over 500 ft either side of each change.
fn weights(route: &Route, along: f32) -> [f32; 8] {
    let len = route.course.length;
    let a = along.rem_euclid(len);
    let ease = |v: f32| smooth((v + 250.0) / 500.0);
    let mut w = [0.0f32; 8];
    for (k, w) in w.iter_mut().enumerate() {
        let start = route.starts[k];
        let end = if k + 1 < 8 { route.starts[k + 1] } else { len };
        // Over the loop's join as well.
        for a in [a - len, a, a + len] {
            *w = w.max(ease(a - start) * ease(end - a));
        }
    }
    let total: f32 = w.iter().sum();
    if total > 0.0 {
        w.map(|v| v / total)
    } else {
        let mut w = [0.0; 8];
        w[route.stretch_along(along)] = 1.0;
        w
    }
}

/// The ground's base colour by stretch: which shared ground it shows.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Base {
    Sand,
    Reg,
    Rock,
    Pale,
    Grass,
}

const BASES: [Base; 5] = [Base::Sand, Base::Reg, Base::Rock, Base::Pale, Base::Grass];

impl Base {
    fn of(g: Ground) -> Base {
        match g {
            Ground::Piste | Ground::Village => Base::Reg,
            Ground::Oued | Ground::Dunes => Base::Sand,
            Ground::Rocks => Base::Rock,
            Ground::CamelGrass => Base::Grass,
            Ground::Fesh => Base::Pale,
        }
    }

    /// Its main material, the one in patches through it and the odd spot.
    fn materials(self) -> (usize, usize, usize) {
        match self {
            Base::Sand => (SAND, SAND, LOOSE),
            Base::Reg => (GRAVEL, SAND, ROCK),
            Base::Rock => (ROCK, GRAVEL, LOOSE),
            Base::Pale => (SAND, SAND, LOOSE),
            Base::Grass => (SAND, DRYGRASS, LOOSE),
        }
    }

    /// Fesh-fesh is sand bleached almost white.
    fn tint(self, c: [f32; 3]) -> [f32; 3] {
        match self {
            Base::Pale => c.map(|v| (v * 0.55 + 0.42).min(1.0)),
            Base::Sand => [c[0] * 1.04, c[1] * 1.0, c[2] * 0.93],
            _ => c,
        }
    }
}

/// The stage's surface types (its `[TerrainZone]`s, less one): the piste,
/// hard stony ground, rock, soft sand and fesh-fesh.
const SURF_PISTE: u8 = 0;
const SURF_HARD: u8 = 1;
const SURF_ROCK: u8 = 2;
const SURF_SAND: u8 = 3;
const SURF_FESH: u8 = 4;

/// Makes the stage's files (as `free::make` does a Free Pack track's).
pub fn make(def: &Def, read: &dyn Fn(&str) -> Option<Vec<u8>>) -> Result<Vec<(String, Vec<u8>)>, Box<dyn std::error::Error>> {
    let seed = def.seed;
    let mut rng = Rng(seed.wrapping_mul(49_979_687));
    let n = SIZE;
    let scale = SCALE;
    let span = (n - 1) as f32 * scale;
    let route = route(&mut rng, span, seed);
    let course = &route.course;
    let len = course.length;
    let (dist, idx) = nearest(n, scale, course);
    let mut land = Land {
        size: n,
        scale,
        heights: vec![0.0; n * n],
        track: vec![0.0; n * n],
        wear: Vec::new(),
        steep: vec![0.0; n * n],
        patch: Vec::new(),
        lane: Vec::new(),
        berm: Vec::new(),
        berm_seed: 0,
    };
    // Each dune stretch's ridges run across its general way.
    let dune_k = STRETCHES.iter().position(|s| s.1 == Ground::Dunes).unwrap();
    let wind = {
        let (a, _) = course.at(route.starts[dune_k]);
        let (b, _) = course.at(route.starts[dune_k + 1]);
        let (dx, dz) = (b[0] - a[0], b[1] - a[1]);
        let l = (dx * dx + dz * dz).sqrt().max(1.0);
        [dx / l, dz / l]
    };
    // The ground, stretch by stretch.
    let mut base_of = vec![0u8; n * n];
    let mut surf = vec![SURF_HARD; n * n];
    for z in 0..n {
        for x in 0..n {
            let i = z * n + x;
            let (fx, fz) = (x as f32 * scale, z as f32 * scale);
            let d = dist[i];
            let k = idx[i] as usize;
            // Away from the route the stretches' edges wander.
            let jitter = (fbm(fx / 900.0, fz / 900.0, seed + 3) - 0.5) * 1400.0 * smooth(d / 600.0);
            let along = (course.along[k] + jitter).rem_euclid(len);
            let w = weights(&route, along);
            let broad = fbm(fx / 5200.0, fz / 5200.0, seed) * 110.0 + fbm(fx / 1500.0, fz / 1500.0, seed + 1) * 26.0;
            let mut h = broad;
            let mut best = (0usize, 0.0f32);
            for (s, &ws) in w.iter().enumerate() {
                if ws <= 0.0 {
                    continue;
                }
                if ws > best.1 {
                    best = (s, ws);
                }
                h += ws * match STRETCHES[s].1 {
                    Ground::Piste | Ground::Village => (fbm(fx / 300.0, fz / 300.0, seed + 11) - 0.5) * 9.0,
                    Ground::Oued => {
                        // The riverbed: a flat sandy floor 90 ft wide, cut
                        // 26 ft into a stony plateau with rocky banks.
                        let bank = smooth((d - 50.0 - (fbm(fx / 80.0, fz / 80.0, seed + 12) - 0.5) * 30.0) / 38.0);
                        let ledges = ((fbm(fx / 160.0, fz / 160.0, seed + 13) * 4.0).floor()) * 3.0;
                        bank * (26.0 + ledges) + (1.0 - bank) * (fbm(fx / 40.0, fz / 40.0, seed + 14) - 0.5) * 1.2
                    }
                    Ground::Rocks => {
                        // Terraces with ledges between, and broken stony ground.
                        let m = fbm(fx / 1300.0, fz / 1300.0, seed + 15) * 6.0;
                        let step = m.floor() + smooth((m.fract() - 0.82) / 0.18);
                        step * 9.0 + (fbm(fx / 26.0, fz / 26.0, seed + 16) - 0.5) * 2.6 + (noise(fx / 9.0, fz / 9.0, seed + 17) - 0.5) * 0.9
                    }
                    Ground::CamelGrass => {
                        // Each tuft holds a hump of sand round its roots.
                        let t = noise(fx / 17.0, fz / 17.0, seed + 18);
                        smooth((t - 0.45) / 0.35) * 1.9 + (fbm(fx / 400.0, fz / 400.0, seed + 19) - 0.5) * 8.0
                    }
                    Ground::Dunes => {
                        // Ridges across the way: a long gentle climb up the
                        // windward side, a short steep slip face down.
                        let u = fx * wind[0] + fz * wind[1];
                        let v = -fx * wind[1] + fz * wind[0];
                        let warp = (fbm(v / 1100.0, u / 1100.0, seed + 20) - 0.5) * 700.0;
                        let t = ((u + warp) / 620.0).rem_euclid(1.0);
                        let p = if t < 0.72 { smooth(t / 0.72) } else { 1.0 - smooth((t - 0.72) / 0.28) };
                        let tall = 32.0 + 28.0 * fbm(v / 1600.0, u / 1600.0, seed + 21);
                        let far = 1.0 + 1.7 * smooth((d - 130.0) / 900.0);
                        p * tall * far + (noise(fx / 30.0, fz / 30.0, seed + 22) - 0.5) * 1.0
                    }
                    Ground::Fesh => (fbm(fx / 500.0, fz / 500.0, seed + 23) - 0.5) * 3.0,
                };
            }
            // Ranges of bare rock hills round the land's edge, well off
            // the route.
            let t = smooth((d - 1300.0) / 2600.0);
            if t > 0.0 {
                let ridge = ridged(fx / 1700.0, fz / 1700.0, seed + 61);
                let mass = fbm(fx / 1100.0, fz / 1100.0, seed + 62);
                h += 520.0 * t * t * (0.2 + 0.6 * ridge * ridge + 0.5 * mass);
            }
            land.heights[i] = h;
            let g = STRETCHES[best.0].1;
            base_of[i] = BASES.iter().position(|&b| b == Base::of(g)).unwrap() as u8;
            surf[i] = match g {
                Ground::Oued | Ground::Dunes | Ground::CamelGrass => SURF_SAND,
                Ground::Fesh => SURF_FESH,
                Ground::Rocks => SURF_ROCK,
                _ => SURF_HARD,
            };
        }
        if z % 512 == 0 {
            eprint!(".");
        }
    }
    // The route's own height, smoothed along: a lot on the pistes, little
    // over the dunes so their crests stay.
    let pts = course.points.len();
    let raw: Vec<f32> = course.points.iter().map(|p| land.at(p[0], p[1])).collect();
    let step = len / pts as f32;
    let window = |k: usize| match STRETCHES[route.stretch[k] as usize].1 {
        Ground::Piste | Ground::Village | Ground::Fesh => 220.0,
        Ground::Oued => 120.0,
        Ground::Rocks => 50.0,
        Ground::CamelGrass => 70.0,
        Ground::Dunes => 40.0,
    };
    let profile: Vec<f32> = (0..pts)
        .map(|i| {
            let w = ((window(i) / step) as isize).max(1);
            (-w..=w).map(|k| raw[(i as isize + k).rem_euclid(pts as isize) as usize]).sum::<f32>() / (2 * w + 1) as f32
        })
        .collect();
    // Lay the route into the ground: a graded road on the pistes, eased
    // ground elsewhere.
    for i in 0..n * n {
        let d = dist[i];
        if d > 120.0 {
            continue;
        }
        let k = idx[i] as usize;
        let g = STRETCHES[route.stretch[k] as usize].1;
        let road = matches!(g, Ground::Piste | Ground::Village);
        let (reach, strength) = match g {
            Ground::Piste | Ground::Village => (48.0, 1.0),
            Ground::Oued => (60.0, 0.85),
            Ground::Rocks => (40.0, 0.55),
            Ground::CamelGrass => (40.0, 0.5),
            Ground::Dunes => (60.0, 0.7),
            Ground::Fesh => (80.0, 0.9),
        };
        if d > reach {
            continue;
        }
        let w = if road { 1.0 - smooth((d - 14.0) / (reach - 14.0)) } else { strength * (1.0 - smooth(d / reach)) };
        land.heights[i] = lerp(land.heights[i], profile[k], w);
        if road {
            let (fx, fz) = ((i % n) as f32 * scale, (i / n) as f32 * scale);
            let rag = (fbm(fx / 20.0, fz / 20.0, seed + 30) - 0.5) * 5.0;
            land.track[i] = 1.0 - smooth((d - 11.0 - rag) / 4.0);
            if land.track[i] > 0.5 {
                surf[i] = SURF_PISTE;
            }
        }
    }
    land.compute_steep();
    for i in 0..n * n {
        if land.steep[i] > 0.5 && surf[i] != SURF_SAND {
            surf[i] = SURF_ROCK;
        }
    }

    // The bivouac: beside the start, on the outside of the loop.
    let centre = [span / 2.0, span / 2.0];
    let start_s = len - 40.0;
    let (sp, sd) = course.at(start_s);
    let out = {
        let side = [-sd[1], sd[0]];
        let away = [sp[0] - centre[0], sp[1] - centre[1]];
        if side[0] * away[0] + side[1] * away[1] > 0.0 { side } else { [-side[0], -side[1]] }
    };
    let camp = [sp[0] + out[0] * 320.0, sp[1] + out[1] * 320.0];
    let mut models: Vec<Model> = Vec::new();
    let mut keep: Vec<([f32; 2], f32)> = Vec::new();
    let mut patches: Vec<([f32; 2], f32, usize)> = Vec::new();
    level(&mut land, &dist, camp, 230.0, 60.0);
    patches.push((camp, 230.0, LOOSE));
    keep.push((camp, 300.0));
    // Rows of team trucks and tents, the riders' bikes' service area, a
    // helicopter pad and the fuel and water.
    {
        let along = [-out[1], out[0]];
        let place = |a: f32, o: f32| [camp[0] + along[0] * a + out[0] * o, camp[1] + along[1] * a + out[1] * o];
        let face = [out[0], out[1]];
        let names = ["semitrailer", "pit_trailer", "nattrailer01", "watertruck", "flatbed"];
        for r in 0..2 {
            for c in 0..6 {
                let at = place(-150.0 + c as f32 * 60.0, -90.0 + r as f32 * 150.0);
                let mut m = model(rng.pick(&names), &land, at[0], at[1], if r == 0 { face } else { [-face[0], -face[1]] });
                m.scale = 1.0;
                models.push(m);
                let tent = place(-150.0 + c as f32 * 60.0, -55.0 + r as f32 * 80.0);
                models.push(model(if (r + c) % 2 == 0 { "tent01" } else { "tent02" }, &land, tent[0], tent[1], face));
            }
        }
        let pad = place(170.0, 30.0);
        models.push(model("helipad", &land, pad[0], pad[1], face));
        for (k, name) in ["propanetank01", "container01", "jeep", "jeep_grey", "toilet", "outhouse01"].iter().enumerate() {
            let at = place(-200.0 + k as f32 * 22.0, 140.0);
            models.push(model(name, &land, at[0], at[1], face));
        }
    }
    // The village: low houses and ruins either side of the road, palms
    // round a well, poles along it and a speed sign at each end.
    let vk = STRETCHES.iter().position(|s| s.1 == Ground::Village).unwrap();
    let (v0, v1) = (route.starts[vk], route.starts[vk + 1]);
    let zone = zone(&route);
    {
        let mid = (v0 + v1) / 2.0;
        let mut s = v0 + 250.0;
        let houses = ["hut", "ruins", "ruins2", "hut", "farmhouse", "watertank01", "cargo_sacks"];
        while s < v1 - 250.0 {
            let (p, d) = course.at(s);
            for side in [-1.0f32, 1.0] {
                if rng.next() < 0.35 {
                    continue;
                }
                let o = rng.range(100.0, 180.0);
                let at = [p[0] - d[1] * o * side, p[1] + d[0] * o * side];
                let look = [d[1] * side, -d[0] * side];
                models.push(model(rng.pick(&houses), &land, at[0], at[1], look));
                patches.push((at, 45.0, LOOSE));
            }
            if rng.next() < 0.5 {
                let o = rng.range(46.0, 54.0);
                let at = [p[0] - d[1] * o, p[1] + d[0] * o];
                models.push(model("telephone_pole01", &land, at[0], at[1], d));
            }
            s += rng.range(90.0, 150.0);
        }
        let (p, d) = course.at(mid);
        let well = [p[0] + d[1] * 190.0, p[1] - d[0] * 190.0];
        models.push(model("windmill_pump", &land, well[0], well[1], d));
        for _ in 0..14 {
            let a = rng.range(0.0, TAU);
            let r = rng.range(25.0, 110.0);
            let at = [well[0] + a.cos() * r, well[1] + a.sin() * r];
            models.push(model(rng.pick(&["palm01", "palm02", "palm03", "smpalm01", "smpalm02"]), &land, at[0], at[1], [a.cos(), a.sin()]));
        }
        patches.push((well, 140.0, DRYGRASS));
        for (s, flip) in [(zone.0, 1.0f32), (zone.1, -1.0)] {
            let (p, d) = course.at(s);
            let at = [p[0] - d[1] * 36.0, p[1] + d[0] * 36.0];
            models.push(model("sign_speedlmt01", &land, at[0], at[1], [-d[0] * flip, -d[1] * flip]));
        }
    }
    // Spectators' trucks parked on a dune top, and a camera helicopter's pad.
    {
        let s = route.starts[dune_k] + (route.starts[dune_k + 1] - route.starts[dune_k]) * 0.4;
        let (p, d) = course.at(s);
        for k in 0..4 {
            let o = 120.0 + k as f32 * 28.0;
            let at = [p[0] + d[1] * o, p[1] - d[0] * o];
            models.push(model(rng.pick(&["jeep", "jeep_green", "4runner_white", "4runner_brown"]), &land, at[0], at[1], [-d[1], d[0]]));
        }
    }
    for m in &mut models {
        m.at[1] = land.at(m.at[0], m.at[2]);
    }

    let wps = waypoints(&route);
    // An arch stands at each waypoint the roadbook shows; the hidden ones
    // have only the tablet's arrow.
    for w in wps.iter().filter(|w| w.kind == 'V') {
        models.push(model("waypnt", &land, w.at[0], w.at[1], course.at(w.along).1));
    }
    let notes = roadbook(&route, &|x, z| land.at(x, z), &wps, zone, start_s);

    // Painting.
    let fine = Fine::new(&land, &base_of, &patches, seed);
    let mut ground = super::Ground::load(read, 256, 64.0 * scale);
    desert_tones(&mut ground);
    let (textures, tiles) = paint(&land, &fine, &base_of, &dist, &idx, course, &ground, seed);
    let surfaces: Vec<u8> = surf;
    let low = land.heights.iter().copied().fold(f32::MAX, f32::min);
    let lift = if low < 1.0 { 1.0 - low } else { 0.0 };
    if lift > 0.0 {
        for h in &mut land.heights {
            *h += lift;
        }
        for m in &mut models {
            m.at[1] += lift;
        }
    }
    let terrain = trn::Build { size: n, heights: &land.heights, surfaces: &surfaces, scale, textures: &textures, tiles: &tiles }.write()?;

    // Plants, by the ground they grow on.
    let species = vec![
        bush("grass02", 2.2, 5.0, 1.0),
        bush("grass03", 2.0, 5.0, 1.0),
        tree("drymesquite01", 13.0, 14.0, 0.5, 1.0),
        tree("drymesquite02", 11.0, 12.0, 0.5, 1.0),
        tree("drymesquite03", 12.0, 13.0, 0.5, 1.0),
        bush("drytumbleweed02", 3.0, 3.0, 1.0),
        bush("shrub03", 3.0, 5.0, 1.0),
        tree("palm02", 30.0, 16.0, 0.8, 1.0),
    ];
    let plants = plants(&land, &dist, &idx, &route, &keep, seed);

    let stem = def.file;
    let mut files: Vec<(String, Vec<u8>)> = Vec::new();
    files.push((format!("{stem}.trn"), terrain));
    files.push((format!("{stem}.gmt"), fine.write(&land)));
    let name = format!("{stem}01");
    files.push((format!("{name}.tdf"), write_tdf(course, 14.0, None, &land, 0x0780_0001)));
    files.push((format!("{name}.wpt"), write_wpt(course, &[len - 40.0]).into_bytes()));
    files.push((format!("{name}.dkr"), write_dkr(def, course, &wps, &notes, zone).into_bytes()));
    files.push((format!("{stem}.esb"), write_esb(&species, &plants, &land)));
    let start = ([sp[0], land.at(sp[0], sp[1]) + 4.0, sp[1]], sd);
    files.push((format!("{stem}.scn"), scene(def, &land, start, &models).into_bytes()));
    crate::preview::add(stem, &mut files);
    let refs: Vec<(&str, &[u8])> = files.iter().map(|(n, d)| (n.as_str(), d.as_slice())).collect();
    Ok(vec![(format!("{stem}.ENV"), rs2::build(&refs)), (format!("{stem}.made"), MADE.as_bytes().to_vec())])
}

/// The waypoints: one shown in the roadbook at each change of ground, and
/// hidden ones in the middle of the riverbed, the rocks and the dunes.
fn waypoints(route: &Route) -> Vec<Waypoint> {
    let mut wps: Vec<Waypoint> = Vec::new();
    for k in 1..8 {
        let s = route.starts[k] + 120.0;
        wps.push(Waypoint { kind: 'V', along: s, at: route.course.at(s).0 });
    }
    for g in [Ground::Oued, Ground::Rocks, Ground::Dunes] {
        let k = STRETCHES.iter().position(|s| s.1 == g).unwrap();
        let s = (route.starts[k] + route.starts[k + 1]) / 2.0;
        wps.push(Waypoint { kind: 'M', along: s, at: route.course.at(s).0 });
    }
    wps.sort_by(|a, b| a.along.total_cmp(&b.along));
    wps
}

/// Where the village's speed limit begins and ends, ft along.
fn zone(route: &Route) -> (f32, f32) {
    let k = STRETCHES.iter().position(|s| s.1 == Ground::Village).unwrap();
    let mid = (route.starts[k] + route.starts[k + 1]) / 2.0;
    (mid - VILLAGE_ZONE / 2.0, mid + VILLAGE_ZONE / 2.0)
}

/// The stage's rules file without building its land (no notes for drops,
/// which come from the ground): for the game's tests.
pub fn rules(def: &Def) -> String {
    let route = route(&mut Rng(def.seed.wrapping_mul(49_979_687)), (SIZE - 1) as f32 * SCALE, def.seed);
    let wps = waypoints(&route);
    let zone = zone(&route);
    let notes = roadbook(&route, &|_, _| 0.0, &wps, zone, route.course.length - 40.0);
    write_dkr(def, &route.course, &wps, &notes, zone)
}

/// Levels a round patch to its middle's height, away from the route.
fn level(land: &mut Land, dist: &[f32], at: [f32; 2], radius: f32, blend: f32) {
    let h = land.at(at[0], at[1]);
    let n = land.size;
    let r = radius + blend;
    let (x0, x1) = (((at[0] - r) / land.scale).max(0.0) as usize, (((at[0] + r) / land.scale) as usize).min(n - 1));
    let (z0, z1) = (((at[1] - r) / land.scale).max(0.0) as usize, (((at[1] + r) / land.scale) as usize).min(n - 1));
    for z in z0..=z1 {
        for x in x0..=x1 {
            let i = z * n + x;
            if dist[i] < 30.0 {
                continue;
            }
            let d = ((x as f32 * land.scale - at[0]).powi(2) + (z as f32 * land.scale - at[1]).powi(2)).sqrt();
            let t = (1.0 - smooth((d - radius) / blend)) * smooth((dist[i] - 30.0) / 60.0);
            land.heights[i] = lerp(land.heights[i], h, t);
        }
    }
}

/// The roadbook: a note at the start, each change of ground, each real
/// turn, each drop worth a warning, each waypoint shown, the village's
/// speed zone, at least every 2 km, and the finish.
fn roadbook(route: &Route, height: &dyn Fn(f32, f32) -> f32, wps: &[Waypoint], village: (f32, f32), finish: f32) -> Vec<Note> {
    let course = &route.course;
    let heading = |s: f32| {
        let (a, _) = course.at(s - 60.0);
        let (b, _) = course.at(s + 60.0);
        (b[0] - a[0]).atan2(b[1] - a[1])
    };
    let wrap = |a: f32| (a + PI).rem_euclid(TAU) - PI;
    let cap_after = |s: f32| {
        let (a, _) = course.at(s + 40.0);
        let (b, _) = course.at(s + 400.0);
        cap_of([b[0] - a[0], b[1] - a[1]])
    };
    let track_at = |s: f32| STRETCHES[route.stretch_along(s + 50.0)].1.track();
    let mut notes: Vec<Note> = Vec::new();
    let add = |notes: &mut Vec<Note>, along: f32, turn: f32, danger: u8, text: String| {
        notes.push(Note { along, cap: cap_after(along), turn, danger, track: track_at(along), text });
    };
    add(&mut notes, 0.0, 0.0, 0, "START".to_string());
    // Turns: where the heading 250 ft on differs from 250 ft back by over
    // 28 degrees, at the sharpest point.
    let mut s = 200.0;
    let mut turns: Vec<(f32, f32)> = Vec::new();
    while s < finish - 300.0 {
        let t = wrap(heading(s + 250.0) - heading(s - 250.0));
        if t.abs() > 28f32.to_radians() {
            turns.push((s, t));
        }
        s += 20.0;
    }
    let mut k = 0;
    while k < turns.len() {
        let mut j = k;
        let mut best = turns[k];
        while j + 1 < turns.len() && turns[j + 1].0 - turns[j].0 <= 40.0 {
            j += 1;
            if turns[j].1.abs() > best.1.abs() {
                best = turns[j];
            }
        }
        // Heading is atan2(x, z): a growing angle turns toward +x, which
        // (with +z north) is a right turn.
        add(&mut notes, best.0, best.1.to_degrees(), 0, format!("{}{}", if best.1.abs() > 80f32.to_radians() { "SHARP " } else { "" }, if best.1 > 0.0 { "RIGHT" } else { "LEFT" }));
        k = j + 1;
    }
    // Dangers: drops of 7 ft or more over 50 ft.
    let mut s = 100.0;
    while s < finish - 100.0 {
        let (a, _) = course.at(s);
        let (b, _) = course.at(s + 50.0);
        let drop = height(a[0], a[1]) - height(b[0], b[1]);
        if drop > 7.0 {
            let level = if drop > 18.0 { 3 } else if drop > 12.0 { 2 } else { 1 };
            let at = (s - 120.0).max(10.0);
            add(&mut notes, at, 0.0, level, if STRETCHES[route.stretch_along(s)].1 == Ground::Dunes { "CREST".to_string() } else { "DROP".to_string() });
            s += 300.0;
        } else {
            s += 10.0;
        }
    }
    for k in 1..8 {
        add(&mut notes, route.starts[k], 0.0, 0, STRETCHES[k].1.note().to_string());
    }
    for (n, w) in wps.iter().enumerate() {
        if w.kind == 'V' {
            add(&mut notes, w.along, 0.0, 0, format!("WP{}", n + 1));
        }
    }
    add(&mut notes, village.0, 0.0, 1, format!("{} KM/H ZONE", VILLAGE_LIMIT as u32));
    add(&mut notes, village.1, 0.0, 0, "END OF ZONE".to_string());
    add(&mut notes, finish, 0.0, 0, "FINISH".to_string());
    notes.sort_by(|a, b| a.along.total_cmp(&b.along));
    // Notes within 150 ft of each other become one.
    let mut merged: Vec<Note> = Vec::new();
    for note in notes {
        match merged.last_mut() {
            Some(last) if note.along - last.along < 150.0 && !last.text.starts_with("START") && !note.text.starts_with("FINISH") => {
                if note.turn.abs() > last.turn.abs() {
                    last.turn = note.turn;
                }
                last.danger = last.danger.max(note.danger);
                if !note.text.is_empty() {
                    last.text = if last.text.is_empty() { note.text } else { format!("{} {}", last.text, note.text) };
                }
            }
            _ => merged.push(note),
        }
    }
    // A note at least every 2 km: "keep the heading".
    let mut out: Vec<Note> = Vec::new();
    for note in merged {
        if let Some(from) = out.last().map(|l| l.along) {
            let gap = note.along - from;
            if gap > 2.0 * KM {
                let parts = (gap / (1.6 * KM)).ceil() as usize;
                for p in 1..parts {
                    let along = from + gap * p as f32 / parts as f32;
                    let n = Note { along, cap: cap_after(along), turn: 0.0, danger: 0, track: track_at(along), text: "KEEP CAP".to_string() };
                    out.push(n);
                }
            }
        }
        out.push(note);
    }
    out
}

/// `<stem>.dkr`: the stage for the game's Dakar rules.
///
/// ```text
/// [Dakar]
/// Name="..."            the stage's name
/// Length=58000          ft round the loop
/// Finish=57960          ft along where the finish line is
/// Waypoints=10
/// Waypoint1=V,x,z,along  V shown in the roadbook, M masked
/// Notes=40
/// Note1=along,cap,turn,danger,track,text
/// Zones=1
/// Zone1=from,to,km/h
/// ```
fn write_dkr(def: &Def, course: &Course, wps: &[Waypoint], notes: &[Note], village: (f32, f32)) -> String {
    let mut s = String::from("[Dakar]\r\n");
    let _ = write!(s, "Name=\"{}\"\r\nLength={:.1}\r\nFinish={:.1}\r\n", def.name, course.length, course.length - 40.0);
    let _ = write!(s, "Waypoints={}\r\n", wps.len());
    for (k, w) in wps.iter().enumerate() {
        let _ = write!(s, "Waypoint{}={},{:.1},{:.1},{:.1}\r\n", k + 1, w.kind, w.at[0], w.at[1], w.along);
    }
    let _ = write!(s, "Notes={}\r\n", notes.len());
    for (k, n) in notes.iter().enumerate() {
        let _ = write!(s, "Note{}={:.1},{:.0},{:.0},{},{},{}\r\n", k + 1, n.along, n.cap, n.turn, n.danger, n.track, n.text);
    }
    let _ = write!(s, "Zones=1\r\nZone1={:.1},{:.1},{:.0}\r\n", village.0, village.1, VILLAGE_LIMIT);
    s
}

/// The stage's scene.
fn scene(def: &Def, land: &Land, start: ([f32; 3], [f32; 2]), models: &[Model]) -> String {
    let span = land.span();
    let mut o = String::new();
    let _ = write!(o, "; Dakar stage, made from scratch by OpenMCM2 (seed {})\r\n", def.seed);
    let _ = write!(o, "[SceneInfo]\r\nSceneName=\"{}\"\r\nLightGround=1\r\nNumberOfWaypointRaces=1\r\nWaypointRaceName1=\"{}\"\r\n", def.name, def.name);
    let (p, dir) = start;
    let _ = write!(o, "DefaultStartPosition={:.1},{:.1},{:.1}\r\nEventType=Baja\r\nDefaultStartDirection={:.3},0.0,{:.3}\r\n", p[0], p[1], p[2], dir[0], dir[1]);
    let blocks = (land.size - 1) / 256;
    let _ = write!(o, "\r\n[Environment]\r\nTerrainFile={}.trn\r\n", def.file);
    if let Some(sky) = def.sky {
        let _ = write!(o, "CubeFile={sky}\r\n");
    }
    let _ = write!(o, "TerrainWidth={blocks}\r\nTerrainBreadth={blocks}\r\nTerrainWidthScale={0:.1}\r\nTerrainBreadthScale={0:.1}\r\nParticleTextureMapName=Track15P.tga\r\n", land.scale);
    let (amb, sun, from, fog) = light(def.biome, def.sky);
    let fog = def.sky.and_then(horizon).unwrap_or(fog);
    let _ = write!(
        o,
        "\r\n[Lights]\r\nNumberOfLights=2\r\n[Light1]\r\nType=Ambient\r\nColorRGB={},{},{}\r\n[Light2]\r\nType=Directional\r\nColorRGB={},{},{}\r\nPosition={:.1},{:.1},{:.1}\r\nTargetPosition={:.1},60.0,{:.1}\r\nPlaceLightAtInfinity=T\r\nCastsShadows=T\r\nEmitsLight=T\r\n",
        amb[0], amb[1], amb[2], sun[0], sun[1], sun[2],
        span / 2.0 + from[0] * 3000.0, from[1] * 3000.0, span / 2.0 + from[2] * 3000.0,
        span / 2.0, span / 2.0
    );
    let _ = write!(o, "\r\n[Fog]\r\nColorRGB={},{},{}\r\n\r\n[Sounds]\r\nCrowdPresent=F\r\n", fog[0], fog[1], fog[2]);
    // The grip is the game's everywhere (an arcade stage); what changes is
    // which ground raises dust and throws dirt. 1: the piste; 2: stony
    // ground; 3: rock; 4: sand; 5: fesh-fesh.
    let _ = write!(
        o,
        "\r\n[TerrainZone1]\r\nGenerateDust=T\r\nGenerateDirt=T\r\n[TerrainZone2]\r\nSurfaceFriction=1.0\r\nSurfaceDrag=1.0\r\nSurfaceTraction=1.0\r\nGenerateDust=T\r\nGenerateDirt=F\r\n[TerrainZone3]\r\nSurfaceFriction=1.0\r\nSurfaceDrag=1.0\r\nSurfaceTraction=1.0\r\nGenerateDust=F\r\nGenerateDirt=F\r\n[TerrainZone4]\r\nSurfaceFriction=1.0\r\nSurfaceDrag=1.0\r\nSurfaceTraction=1.0\r\nGenerateDust=T\r\nGenerateDirt=T\r\n[TerrainZone5]\r\nSurfaceFriction=1.0\r\nSurfaceDrag=1.0\r\nSurfaceTraction=1.0\r\nGenerateDust=T\r\nGenerateDirt=T\r\n"
    );
    if !models.is_empty() {
        let _ = write!(o, "\r\n[StaticModels]\r\nNumberOfStaticModels={}\r\n", models.len());
        for (k, m) in models.iter().enumerate() {
            let _ = write!(
                o,
                "[Model{k}]\r\nSLT={name}.slt\r\nPosition={x:.2},{y:.2},{z:.2}\r\nUseLighting=T\r\nLookVector={lx:.4},0.0,{lz:.4}\r\nUpVector=0.0,1.0,0.0\r\nScale={s:.3},{s:.3},{s:.3}\r\n",
                k = k + 1, name = m.name, x = m.at[0], y = m.at[1], z = m.at[2], s = m.scale, lx = m.look[0], lz = m.look[1]
            );
        }
    }
    o
}

/// Plants: thick camel grass, acacias along the riverbed's banks, a few
/// bushes on the plains, next to nothing on the dunes and none on the
/// fesh-fesh. Species by index as `make` lists them.
fn plants(land: &Land, dist: &[f32], idx: &[u32], route: &Route, keep: &[([f32; 2], f32)], seed: u32) -> Vec<(u8, [f32; 3], u8, u8)> {
    let mut rng = Rng(seed ^ 0x0da4);
    let n = land.size;
    let span = land.span();
    let cell = 14.0;
    let cells = (span / cell) as usize;
    let mut out = Vec::new();
    for cz in 0..cells {
        for cx in 0..cells {
            let x = (cx as f32 + rng.next()) * cell;
            let z = (cz as f32 + rng.next()) * cell;
            if x < 30.0 || z < 30.0 || x > span - 30.0 || z > span - 30.0 {
                continue;
            }
            let i = (z / land.scale) as usize * n + (x / land.scale) as usize;
            let d = dist[i];
            if land.track[i] > 0.01 || land.steep[i] > 0.6 || d < 7.0 {
                continue;
            }
            let g = STRETCHES[route.stretch[idx[i] as usize] as usize].1;
            // Chance in a 14 ft cell, and which plants.
            let (chance, pick): (f32, &[u8]) = match g {
                Ground::CamelGrass => (if d < 900.0 { 0.55 } else { 0.25 }, &[0, 1, 0, 1, 5]),
                Ground::Oued => {
                    if (50.0..130.0).contains(&d) {
                        (0.10, &[2, 3, 4, 6])
                    } else if d < 50.0 {
                        (0.03, &[1, 5])
                    } else {
                        (0.01, &[6, 5])
                    }
                }
                Ground::Piste | Ground::Village => (0.012, &[5, 6, 2, 1]),
                Ground::Rocks => (0.006, &[6, 5]),
                Ground::Dunes => (0.004, &[0, 1]),
                Ground::Fesh => (0.0, &[]),
            };
            if chance <= 0.0 || rng.next() > chance {
                continue;
            }
            let s = rng.pick(pick);
            // Trees keep 25 ft off the way.
            if matches!(s, 2..=4 | 7) && d < 25.0 {
                continue;
            }
            if keep.iter().any(|(p, r)| (p[0] - x).powi(2) + (p[1] - z).powi(2) < r * r) {
                continue;
            }
            out.push((s, [x, land.at(x, z), z], (rng.next() * 255.0) as u8, (rng.next() * 255.0) as u8));
            if out.len() >= 80000 {
                return out;
            }
        }
    }
    out
}

/// The ground's two materials and their mix at each sample (the `.gmt`'s
/// records), and the shade it gets.
struct Fine {
    mats: Vec<[u8; 3]>,
    /// The fesh-fesh's bleaching, 0 to 1.
    pale: Vec<u8>,
}

impl Fine {
    fn new(land: &Land, base_of: &[u8], patches: &[([f32; 2], f32, usize)], seed: u32) -> Fine {
        let n = land.size;
        let mut mats = Vec::with_capacity(n * n);
        let mut pale = Vec::with_capacity(n * n);
        for i in 0..n * n {
            let (x, z) = ((i % n) as f32 * land.scale, (i / n) as f32 * land.scale);
            let base = BASES[base_of[i] as usize];
            let (a, b, c) = base.materials();
            let mut w = [0.0f32; 11];
            let mix = smooth((fbm(x / 140.0, z / 140.0, seed + 40) - 0.45) / 0.25) * 0.7;
            let spot = smooth((fbm(x / 60.0, z / 60.0, seed + 41) - 0.68) / 0.12) * 0.6;
            w[a] += (1.0 - mix) * (1.0 - spot);
            w[b] += mix * (1.0 - spot);
            w[c] += spot;
            let over = |w: &mut [f32; 11], m: usize, t: f32| {
                for q in w.iter_mut() {
                    *q *= 1.0 - t;
                }
                w[m] += t;
            };
            for &(at, r, m) in patches {
                let d = ((x - at[0]).powi(2) + (z - at[1]).powi(2)).sqrt();
                if d < r + 20.0 {
                    let rag = (fbm(x / 9.0, z / 9.0, seed + 6) - 0.5) * 12.0;
                    over(&mut w, m, 1.0 - smooth((d + rag - r) / 20.0));
                }
            }
            if land.steep[i] > 0.0 && base != Base::Sand && base != Base::Pale {
                over(&mut w, ROCK, smooth((land.steep[i] + (fbm(x / 14.0, z / 14.0, seed + 8) - 0.5) * 0.6) / 0.8));
            }
            if land.track[i] > 0.0 {
                over(&mut w, TRACKDIRT, smooth((land.track[i] - 0.1) / 0.5));
            }
            let mut first = 0;
            for m in 1..11 {
                if w[m] > w[first] {
                    first = m;
                }
            }
            let mut second = if first == 0 { 1 } else { 0 };
            for m in 0..11 {
                if m != first && w[m] > w[second] {
                    second = m;
                }
            }
            let share = w[second] / (w[first] + w[second]).max(1e-6);
            mats.push([first as u8, second as u8, (share * 255.0).round() as u8]);
            pale.push(if base == Base::Pale { 255 } else { 0 });
        }
        // The bleaching fades over its edges.
        let mut soft = pale.clone();
        for _ in 0..3 {
            let src = soft.clone();
            for z in 1..n - 1 {
                for x in 1..n - 1 {
                    let i = z * n + x;
                    let s = src[i] as u32 * 4 + src[i - 1] as u32 + src[i + 1] as u32 + src[i - n] as u32 + src[i + n] as u32;
                    soft[i] = (s / 8) as u8;
                }
            }
        }
        Fine { mats, pale: soft }
    }

    /// The `.gmt` (see `free::ground_map`).
    fn write(&self, land: &Land) -> Vec<u8> {
        let n = land.size;
        let fpp = 64.0 * land.scale / 256.0;
        let mut out = Vec::with_capacity(16 + MATERIALS.len() * 20 + n * n * 4);
        out.extend_from_slice(b"GMT1");
        out.extend_from_slice(&(n as u32).to_le_bytes());
        out.extend_from_slice(&(MATERIALS.len() as u32).to_le_bytes());
        for &(name, _, period) in &MATERIALS {
            let mut field = [0u8; 16];
            field[..name.len()].copy_from_slice(name.as_bytes());
            out.extend_from_slice(&field);
            out.extend_from_slice(&period.to_le_bytes());
        }
        out.extend_from_slice(&fpp.to_le_bytes());
        for m in &self.mats {
            out.extend_from_slice(&[m[0], m[1], m[2], 0]);
        }
        out
    }
}

/// The pack's ground pictures are of brown, temperate dirt: each is moved
/// to a sunlit desert's colour, its grain kept and a little softened.
fn desert_tones(ground: &mut super::Ground) {
    const TONES: [(usize, [f32; 3]); 6] = [
        (SAND, [0.80, 0.64, 0.44]),
        (GRAVEL, [0.66, 0.56, 0.44]),
        (ROCK, [0.55, 0.43, 0.33]),
        (LOOSE, [0.71, 0.56, 0.39]),
        (TRACKDIRT, [0.70, 0.57, 0.42]),
        (DRYGRASS, [0.68, 0.58, 0.38]),
    ];
    for (m, tone) in TONES {
        // Without the pack's picture, sand's own grain in this colour.
        let (side, px) = ground.images[m].take().unwrap_or_else(|| {
            let side = 64;
            (side, (0..side * side).map(|i| [0.5 + 0.12 * (hash((i % side) as i32, (i / side) as i32, m as u32) - 0.5); 3]).collect())
        });
        let mean: [f32; 3] = std::array::from_fn(|q| px.iter().map(|p| p[q]).sum::<f32>() / px.len() as f32);
        let grain = |p: &[f32; 3]| (p[0] + p[1] + p[2]) / (mean[0] + mean[1] + mean[2]).max(1e-3) - 1.0;
        let out = px.iter().map(|p| tone.map(|t| (t * (1.0 + 0.8 * grain(p))).clamp(0.0, 1.0))).collect();
        ground.images[m] = Some((side, out));
    }
}

/// How many shared variants each kind of ground has.
const VARIANTS_EACH: u32 = 6;

/// Paints the terrain's textures: a few shared ones for each kind of
/// open ground, and one of its own for each tile with more on it (the
/// piste and its wheel tracks, the bivouac, rocky banks, the edges where
/// one ground meets another), nearest the route first, within the
/// browser's 256.
#[allow(clippy::too_many_arguments)]
fn paint(land: &Land, fine: &Fine, base_of: &[u8], dist: &[f32], idx: &[u32], course: &Course, ground: &super::Ground, seed: u32) -> (Vec<(u32, Vec<u16>)>, Vec<Option<u16>>) {
    let tex = 256usize;
    let n = land.size;
    let tiles_side = (n - 1) / 64;
    let tile_feet = 64.0 * land.scale;
    let fpp = tile_feet / tex as f32;
    let mut textures: Vec<(u32, Vec<u16>)> = Vec::new();
    for (b, base) in BASES.iter().enumerate() {
        let (a, bm, c) = base.materials();
        for k in 0..VARIANTS_EACH {
            let mut px = Vec::with_capacity(tex * tex);
            for j in 0..tex {
                for i in 0..tex {
                    let (u, v) = ((i as f32 + 0.5) * fpp, (j as f32 + 0.5) * fpp);
                    let t = tile_feet;
                    let basef = pfbm(u, v, t, 3, seed + 11 + b as u32);
                    let edge = smooth(u.min(t - u).min(v).min(t - v) / (t * 0.14));
                    let own = (fbm(u / (t * 0.35) + k as f32 * 7.3, v / (t * 0.35), seed + 40 + k) - 0.5) * edge;
                    let spot = smooth((fbm(u / (t * 0.22) + k as f32 * 3.1, v / (t * 0.22), seed + 70 + k) - 0.66) / 0.12) * edge;
                    let mix = smooth((basef * 0.3 + 0.35 - 0.42 + own * 1.8) / 0.3) * 0.7;
                    let ca = ground.color(a, u, v, fpp, seed);
                    let cb = ground.color(bm, u + 16.0, v + 32.0, fpp, seed);
                    let cc = ground.color(c, u + 8.0, v + 24.0, fpp, seed);
                    let col: [f32; 3] = std::array::from_fn(|q| lerp(lerp(ca[q], cb[q], mix), cc[q], spot * 0.6));
                    let col = base.tint(col);
                    px.push(rgb555(col[0], col[1], col[2]));
                }
            }
            textures.push((tex as u32, px));
        }
    }
    let shared = textures.len();
    let room = MAX_TEXTURES - shared;
    // Each tile: one kind of ground all over and nothing on it, or not
    // (and then how near the route it comes).
    let mut need: Vec<(f32, usize)> = Vec::new();
    let mut plain: Vec<u8> = vec![0; tiles_side * tiles_side];
    for t in 0..tiles_side * tiles_side {
        let (tx, tz) = (t % tiles_side, t / tiles_side);
        let mut counts = [0u32; 5];
        let mut busy = false;
        let mut near = f32::MAX;
        for z in (tz * 64).saturating_sub(2)..=((tz + 1) * 64 + 2).min(n - 1) {
            for x in (tx * 64).saturating_sub(2)..=((tx + 1) * 64 + 2).min(n - 1) {
                let i = z * n + x;
                counts[base_of[i] as usize] += 1;
                near = near.min(dist[i]);
                let m = fine.mats[i];
                let (a, b, c) = BASES[base_of[i] as usize].materials();
                let odd = |q: u8| q as usize != a && q as usize != b && q as usize != c;
                if land.track[i] > 0.0 || odd(m[0]) || (odd(m[1]) && m[2] > 20) {
                    busy = true;
                }
            }
        }
        let main = (0..5).max_by_key(|&b| counts[b]).unwrap();
        plain[t] = main as u8;
        let mixed = counts.iter().filter(|&&c| c > 0).count() > 1;
        if busy || mixed {
            need.push((near, t));
        }
    }
    need.sort_by(|a, b| a.0.total_cmp(&b.0));
    let mut own: Vec<Option<usize>> = vec![None; tiles_side * tiles_side];
    for (k, &(_, t)) in need.iter().take(room).enumerate() {
        own[t] = Some(shared + k);
    }
    eprintln!("dakar ground: {} tiles want their own picture, {} get one", need.len(), need.len().min(room));
    let mut tiles = Vec::with_capacity(tiles_side * tiles_side);
    let mut painted: Vec<(usize, usize)> = Vec::new();
    for t in 0..tiles_side * tiles_side {
        let (tx, tz) = (t % tiles_side, t / tiles_side);
        let k = (hash(tx as i32, tz as i32, seed + 99) * VARIANTS_EACH as f32) as u32 % VARIANTS_EACH;
        match own[t] {
            Some(slot) => {
                tiles.push(Some(slot as u16));
                painted.push((t, slot));
            }
            None => tiles.push(Some((plain[t] as u32 * VARIANTS_EACH + k) as u16)),
        }
    }
    painted.sort_by_key(|p| p.1);
    for (t, _) in painted {
        let (tx, tz) = (t % tiles_side, t / tiles_side);
        let mut px = Vec::with_capacity(tex * tex);
        for j in 0..tex {
            for i in 0..tex {
                let (x, z) = (tx as f32 * tile_feet + (i as f32 + 0.5) * fpp, tz as f32 * tile_feet + (j as f32 + 0.5) * fpp);
                let c = pixel(land, fine, idx, course, ground, x, z, fpp, seed);
                px.push(rgb555(c[0], c[1], c[2]));
            }
        }
        textures.push((tex as u32, px));
    }
    (textures, tiles)
}

/// One painted pixel at (x, z) ft.
#[allow(clippy::too_many_arguments)]
fn pixel(land: &Land, fine: &Fine, idx: &[u32], course: &Course, ground: &super::Ground, x: f32, z: f32, fpp: f32, seed: u32) -> [f32; 3] {
    let n = land.size;
    let fx = (x / land.scale).clamp(0.0, (n - 1) as f32 - 0.001);
    let fz = (z / land.scale).clamp(0.0, (n - 1) as f32 - 0.001);
    let (ix, iz) = (fx as usize, fz as usize);
    let (tx, tz) = (fx - ix as f32, fz - iz as f32);
    let corner = |i: usize| -> [f32; 3] {
        let m = fine.mats[i];
        let ca = ground.color(m[0] as usize, x, z, fpp, seed);
        let cb = ground.color(m[1] as usize, x + 13.0, z + 7.0, fpp, seed);
        let c: [f32; 3] = std::array::from_fn(|q| lerp(ca[q], cb[q], m[2] as f32 / 255.0));
        let p = fine.pale[i] as f32 / 255.0;
        c.map(|v| lerp(v, (v * 0.55 + 0.42).min(1.0), p))
    };
    let i00 = iz * n + ix;
    let (c00, c10, c01, c11) = (corner(i00), corner(i00 + 1), corner(i00 + n), corner(i00 + n + 1));
    let mut c: [f32; 3] = std::array::from_fn(|q| lerp(lerp(c00[q], c10[q], tx), lerp(c01[q], c11[q], tx), tz));
    // On the piste: two wheel tracks either side of its middle and a
    // braid of bike lines, packed darker into the gravel.
    let track = land.sample(&land.track, x, z);
    if track > 0.05 {
        let k = idx[i00] as usize;
        let p = course.points[k];
        let (_, d) = course.at(course.along[k]);
        let side = (x - p[0]) * -d[1] + (z - p[1]) * d[0];
        let wob = (fbm(course.along[k] / 90.0, 3.3, seed + 50) - 0.5) * 3.0;
        let rut = |o: f32, w: f32| (1.0 - smooth(((side - o - wob).abs() - w) / 0.8)).max(0.0);
        let ruts = rut(-3.2, 0.9).max(rut(3.2, 0.9)) * 0.9 + rut(0.6, 0.35) * 0.5 + rut(-6.5, 0.3) * 0.35;
        let streak = fbm(x / 3.0, z / 3.0, seed + 9);
        let dark = (ruts * (0.75 + streak * 0.5)).min(1.0) * smooth((track - 0.3) / 0.5);
        c = c.map(|v| v * (1.0 - 0.28 * dark));
        let edge = 1.0 - smooth((track - 0.05) / 0.4);
        c = c.map(|v| v * (1.0 - 0.06 * edge));
    }
    c
}
