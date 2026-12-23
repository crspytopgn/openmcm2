//! Motocross Madness (1998) tracks: the first game's outdoor terrain
//! (`.trn` version 2) and its course (`.dat`), read into the same shapes
//! as the second game's so the port can ride them. Worked out from the
//! files themselves (the Holiday and Special Edition track packs), the
//! courses' direction and starts from the first game's `mcm.exe`.
//!
//! ```text
//! "TRN\0", u32 version (2; the trial version's 3, see [`DEMO_TRN_VERSION`])
//! u32 has_palette
//!     u32 first colour, u32 colours, u32 packed
//!     palette (0x300), colour lookup (0x8000), colour lookup (0x10000)
//! u32 levels (3, 1 for the track editor's), f32 height unit (feet per height step)
//! u32 n, u32 cell_offsets[n]       // as if unpacked; not needed
//! cells[n]                         // three blocks each, no base height
//!     block 0x200, block 0x244, samples 17×17 × 16 bytes
//! u32 large, u32 small             // texture counts
//! small group: u32 w, u32 h, u32 format, the textures
//! large group: u32 w, u32 h, u32 format, the textures
//!     each texture's w×h palette indices, then each one's half size
//! quadtree from here: 60-byte nodes
//! ```
//!
//! A sample is surface (u8), error (u8), height (u16), then its normal as
//! three f32s. A node is f32 base, f32 squash, i32 min, i32 max, u32 error,
//! u32 level, u32, u32 x, u32 z (terrain units), u32 slot in its parent,
//! u32 cell, i32 texture (−1 for none), u32, u32, u32 children offset
//! (a table of 256, as in the second game). A leaf's height is
//! `(h − base) × squash + base` height steps: the far hills reuse the
//! track's cells flattened and turned over, as the second game's do.
//! The 16 large textures each cover 4×4 leaves of the middle, the riding
//! area; the small one is laid over the rest.
//!
//! The terrain is 1280 units across at 3 ft a unit, the riding area its
//! middle 256 units (768 ft), centred on 1920 ft.
//!
//! The `.dat` beside it is the course: u32 count, then per point
//! f32 x, f32 y (0), f32 z, f32 width (ft), u32 kind.
//!
//! The season's and the canyon tracks were laid out in the first game's
//! track editor from 16×16 track pieces, and their `.dat` is that grid
//! (`parse_pieces`): u32 start row, u32 start column (from 1), then 256
//! cells of six i32s, row by row: the cell after (row, column from 1),
//! the cell before, the piece's kind and its scenery. Their terrain is
//! the 256-unit grid alone, a piece 16 units across, and its `levels` is
//! 1. A row is a step along x; a column a step back along z. The port
//! lays that square in the middle of ground three times as wide, its
//! edge carried out (`EDITOR_PAD`), and moves the course with it.

use crate::reader::Reader;
use crate::trn::{halve, PixelFormat, Terrain, Texture, Tile};
use crate::{lzw, Error, Result};

/// The first game's terrain version.
pub const TRN_VERSION: u32 = 2;
/// The trial version's (`mm1_demo`): laid out as version 2, its numbers
/// lightly scrambled. A sample's height has `0x8000` plus the sample's
/// place in its cell (0 to 288) added, wrapping, and a leaf's squash is
/// a thousand times the full game's (worked out from the trial's
/// `NATION16.TRN` beside the full game's: the same track otherwise).
pub const DEMO_TRN_VERSION: u32 = 3;
/// Feet per terrain unit across the ground.
pub const GRID_FT: f32 = 3.0;

const SAMPLES: usize = 17;
const SAMPLE_BYTES: usize = 16;
const NODE_BYTES: usize = 60;
/// How far (terrain units) the track editor's square is moved in, to
/// lie in the middle of ground three times as wide.
pub const EDITOR_PAD: u32 = 256;

/// Whether `bytes` is a first-game terrain.
pub fn is_trn(bytes: &[u8]) -> bool {
    bytes.len() >= 8
        && bytes.starts_with(crate::trn::MAGIC)
        && (bytes[4..8] == TRN_VERSION.to_le_bytes() || bytes[4..8] == DEMO_TRN_VERSION.to_le_bytes())
}

/// Reads a first-game `.trn`.
pub fn parse_trn(bytes: &[u8]) -> Result<Terrain> {
    if !is_trn(bytes) {
        return Err(Error::BadMagic);
    }
    let trial = bytes[4..8] == DEMO_TRN_VERSION.to_le_bytes();
    let mut r = Reader::new(bytes, 8);
    let palette = if r.u32("palette flag")? != 0 {
        read_palette(&mut r)?
    } else {
        None
    };
    let levels = r.u32("tree levels")?;
    if !(1..=4).contains(&levels) {
        return Err(Error::Corrupt("MM1 terrain tree depth out of range"));
    }
    let unit = r.f32("height unit")?;
    if !(unit > 0.0 && unit < 1.0) {
        return Err(Error::Corrupt("MM1 terrain height unit out of range"));
    }
    let count = r.u32("cell count")? as usize;
    if count == 0 || count > 65_536 {
        return Err(Error::Corrupt("MM1 terrain cell count out of range"));
    }
    r.take(count * 4, "cell offsets")?;
    let mut cells = Vec::with_capacity(count);
    for _ in 0..count {
        block(&mut r, 0x200)?;
        block(&mut r, 0x244)?;
        cells.push(block(&mut r, SAMPLES * SAMPLES * SAMPLE_BYTES)?);
    }

    let large = r.u32("large texture count")? as usize;
    let small = r.u32("small texture count")? as usize;
    if large > 1024 || small > 1024 {
        return Err(Error::Corrupt("MM1 terrain texture count out of range"));
    }
    let palette = palette.ok_or(Error::Corrupt("MM1 terrain has no palette"))?;
    let small_tex = group(&mut r, small, &palette)?;
    let large_tex = group(&mut r, large, &palette)?;
    let root = r.pos;

    let mut leaves = Vec::new();
    // One more than the levels: the root's own.
    walk(bytes, root, levels + 1, &mut leaves)?;
    if trial {
        for l in &mut leaves {
            l.squash /= 1000.0;
        }
    }
    // The track editor's square, laid in the middle of ground three
    // times as wide (as the second game's Supercross tracks are), the
    // stadium's floor round it.
    let pad = if levels == 1 { EDITOR_PAD } else { 0 };
    for l in &mut leaves {
        l.x += pad;
        l.z += pad;
    }
    let size = leaves
        .iter()
        .map(|l| l.x.max(l.z) as usize + SAMPLES)
        .max()
        .ok_or(Error::Corrupt("terrain has no leaves"))?
        + pad as usize;
    if size > 8193 {
        return Err(Error::Corrupt("MM1 terrain too large"));
    }
    let step = unit / GRID_FT;
    let mut heights = vec![0.0; size * size];
    let mut normals = vec![[0, 127, 0]; size * size];
    let mut surfaces = vec![0u8; size * size];
    // The track editor's terrains give every leaf (a 16-unit track
    // piece) a texture of its own, the floor's adverts among them; the
    // others one to each 64-unit square.
    let tile = if levels == 1 { SAMPLES as u32 - 1 } else { 64 };
    // Textured leaves, by their tile.
    let mut textured = std::collections::BTreeMap::new();
    for leaf in &leaves {
        let cell = cells
            .get(leaf.cell as usize)
            .ok_or(Error::Corrupt("leaf points past the cells"))?;
        let k = leaf.squash;
        for (i, s) in cell.chunks_exact(SAMPLE_BYTES).enumerate() {
            let (x, z) = (leaf.x as usize + i % SAMPLES, leaf.z as usize + i / SAMPLES);
            let mut h = u16::from_le_bytes([s[2], s[3]]);
            if trial {
                h = h.wrapping_sub(0x8000).wrapping_sub(i as u16);
            }
            let raw = f32::from(h);
            let at = z * size + x;
            heights[at] = ((raw - leaf.base) * k + leaf.base) * step;
            surfaces[at] = s[0];
            let f = |o: usize| f32::from_le_bytes([s[o], s[o + 1], s[o + 2], s[o + 3]]);
            let n = [f(4) * k, f(8), f(12) * k];
            let big = n.iter().fold(0.0f32, |m, v| m.max(v.abs()));
            normals[at] = if big > 1e-6 && big.is_finite() {
                let n = if n[1] < 0.0 { n.map(|v| -v) } else { n };
                n.map(|v| (v * 127.0 / big).round().clamp(-127.0, 127.0) as i8)
            } else {
                [0, 127, 0]
            };
        }
        if let Some(t) = leaf.texture.filter(|&t| (t as usize) < large_tex.len()) {
            textured.insert((leaf.x / tile, leaf.z / tile), t);
        }
    }

    if pad > 0 {
        // The floor round the square: its edge carried out.
        let (lo, hi) = (pad as usize, size - 1 - pad as usize);
        for z in 0..size {
            for x in 0..size {
                let (cx, cz) = (x.clamp(lo, hi), z.clamp(lo, hi));
                if (cx, cz) != (x, z) {
                    let (to, from) = (z * size + x, cz * size + cx);
                    heights[to] = heights[from];
                    normals[to] = normals[from];
                    surfaces[to] = surfaces[from];
                }
            }
        }
    }
    let mut textures = large_tex;
    let filler = (!small_tex.is_empty()).then(|| textures.len() as u16);
    textures.extend(small_tex);
    let mut tiles = Vec::new();
    let span = (size as u32 - 1).div_ceil(tile);
    for z in 0..span {
        for x in 0..span {
            let texture = match textured.get(&(x, z)) {
                Some(&t) => t,
                None => match filler {
                    Some(f) => f,
                    None => continue,
                },
            };
            tiles.push(Tile {
                x: x * tile,
                z: z * tile,
                size: tile,
                texture,
            });
        }
    }
    Ok(Terrain {
        size,
        heights,
        normals,
        surfaces,
        scale: GRID_FT,
        kind: 1,
        textures,
        tiles,
    })
}

struct Leaf {
    x: u32,
    z: u32,
    base: f32,
    squash: f32,
    cell: u32,
    texture: Option<u16>,
}

fn walk(bytes: &[u8], at: usize, level: u32, out: &mut Vec<Leaf>) -> Result<()> {
    if level == 0 || out.len() > 1 << 20 {
        return Err(Error::Corrupt("MM1 terrain tree too deep"));
    }
    let mut r = Reader::new(bytes, at);
    let w: Vec<u32> = (0..NODE_BYTES / 4)
        .map(|_| r.u32("node"))
        .collect::<Result<_>>()?;
    let is_leaf = w[5] == 0;
    if is_leaf {
        out.push(Leaf {
            base: f32::from_bits(w[0]),
            squash: f32::from_bits(w[1]),
            x: w[7],
            z: w[8],
            cell: w[10],
            texture: (w[11] < 0x8000).then_some(w[11] as u16),
        });
        return Ok(());
    }
    if w[14] == 0 {
        return Ok(());
    }
    let mut r = Reader::new(bytes, w[14] as usize);
    let table = r.take(256 * 4, "node children")?;
    for c in table.chunks_exact(4) {
        let child = u32::from_le_bytes([c[0], c[1], c[2], c[3]]) as usize;
        if child != 0 {
            walk(bytes, child, level - 1, out)?;
        }
    }
    Ok(())
}

/// A cell block: packed size, size, then the bytes, LZW packed when
/// the first is the smaller.
fn block(r: &mut Reader, len: usize) -> Result<Vec<u8>> {
    let packed = r.u32("block packed size")? as usize;
    let unpacked = r.u32("block size")? as usize;
    if packed < unpacked {
        lzw::decompress(r.take(packed, "packed block")?, len)
    } else if unpacked == len {
        Ok(r.take(len, "block")?.to_vec())
    } else {
        Err(Error::Corrupt("block has an unexpected size"))
    }
}

/// A group of same-sized palette textures: one header, every texture's
/// full size, then every texture's half size (not needed).
fn group(r: &mut Reader, count: usize, palette: &[u8]) -> Result<Vec<Texture>> {
    if count == 0 {
        return Ok(Vec::new());
    }
    let w = r.u32("texture width")?;
    let h = r.u32("texture height")?;
    let format = r.u32("texture format")?;
    if w != h || !w.is_power_of_two() || !(4..=1024).contains(&w) || format != 4 {
        return Err(Error::Corrupt("unknown MM1 terrain texture layout"));
    }
    let n = (w * w) as usize;
    // Every texture's full size first, then every one's half size.
    let tops = r.take(n * count, "textures")?;
    r.take(n / 4 * count, "texture halves")?;
    let mut out = Vec::with_capacity(count);
    for top in tops.chunks_exact(n) {
        let mut levels = vec![top
            .iter()
            .map(|&c| {
                let p = &palette[c as usize * 3..c as usize * 3 + 3];
                u16::from(p[0] >> 3) << 11 | u16::from(p[1] >> 2) << 5 | u16::from(p[2] >> 3)
            })
            .collect::<Vec<u16>>()];
        while levels.len() <= w.trailing_zeros() as usize {
            let side = (w >> levels.len()) as usize;
            levels.push(halve(levels.last().unwrap(), side, PixelFormat::Rgb565));
        }
        out.push(Texture {
            size: w,
            format: PixelFormat::Rgb565,
            levels,
        });
    }
    Ok(out)
}

/// The palette block, as the second game's early terrains keep it.
fn read_palette(r: &mut Reader) -> Result<Option<Vec<u8>>> {
    r.u32("palette start")?;
    r.u32("palette colours")?;
    let packed = r.u32("palette packing")? != 0;
    let mut colours = None;
    for len in [0x300usize, 0x8000, 0x10000] {
        let raw = if packed {
            let size = r.u32("palette block size")? as usize;
            r.take(size, "palette block")?
        } else {
            r.take(len, "palette block")?
        };
        if len == 0x300 {
            colours = if raw.len() == len {
                Some(raw.to_vec())
            } else {
                lzw::decompress(raw, len).ok()
            };
        }
    }
    Ok(colours)
}

/// One point of a first-game course.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Point {
    pub x: f32,
    pub z: f32,
    /// The course's width here, in feet.
    pub width: f32,
    pub kind: u32,
}

/// Reads a `.dat` course.
pub fn parse_dat(bytes: &[u8]) -> Result<Vec<Point>> {
    let mut r = Reader::new(bytes, 0);
    let n = r.u32("course points")? as usize;
    if n < 2 || n > 4096 || bytes.len() != 4 + n * 20 {
        return Err(Error::Corrupt("MM1 course has an odd size"));
    }
    (0..n)
        .map(|_| {
            let x = r.f32("x")?;
            r.f32("y")?;
            let z = r.f32("z")?;
            let width = r.f32("width")?;
            let kind = r.u32("kind")?;
            Ok(Point { x, z, width, kind })
        })
        .collect()
}

/// Reads a track editor `.dat`: the grid of track pieces, ridden from the
/// start piece cell to cell (each cell's first pair names the next).
/// Each straight cell gives its middle, each turn the middle of its
/// curve (a quarter circle round the corner the course turns about).
pub fn parse_pieces(bytes: &[u8]) -> Result<Vec<Point>> {
    let (cells, kind) = piece_walk(bytes)?;
    let pad = EDITOR_PAD as f32;
    let middle = |i: usize| [((i / N) as f32 + 0.5) * CELL + pad, ((N - 1 - i % N) as f32 + 0.5) * CELL + pad];
    let n = cells.len();
    Ok((0..n)
        .map(|k| {
            let (p, c, q) = (middle(cells[(k + n - 1) % n]), middle(cells[k]), middle(cells[(k + 1) % n]));
            let (din, dout) = ([c[0] - p[0], c[1] - p[1]], [q[0] - c[0], q[1] - c[1]]);
            let at = if din == dout {
                c
            } else {
                // The edges in and out, the corner between them, and the
                // curve's middle half a cell from that corner.
                let e = [(c[0] + p[0]) / 2.0, (c[1] + p[1]) / 2.0];
                let x = [(c[0] + q[0]) / 2.0, (c[1] + q[1]) / 2.0];
                let corner = [e[0] + x[0] - c[0], e[1] + x[1] - c[1]];
                let m = [(e[0] + x[0]) / 2.0 - corner[0], (e[1] + x[1]) / 2.0 - corner[1]];
                let l = (m[0] * m[0] + m[1] * m[1]).sqrt().max(1e-3);
                [corner[0] + m[0] / l * CELL / 2.0, corner[1] + m[1] / l * CELL / 2.0]
            };
            Point { x: at[0] * GRID_FT, z: at[1] * GRID_FT, width: 0.0, kind: kind[cells[k]] }
        })
        .collect())
}

/// The piece grid's side, in cells, and a cell's, in terrain units.
const N: usize = 16;
const CELL: f32 = 16.0;

/// Walks a piece grid from its start cell round to it again: the cells
/// in order and every cell's piece kind.
fn piece_walk(bytes: &[u8]) -> Result<(Vec<usize>, Vec<u32>)> {
    if bytes.len() != 8 + N * N * 24 {
        return Err(Error::Corrupt("MM1 piece grid has an odd size"));
    }
    let mut r = Reader::new(bytes, 0);
    let start_row = r.u32("start row")? as usize;
    let start_col = r.u32("start column")? as usize;
    let mut next = vec![None; N * N];
    let mut kind = vec![0u32; N * N];
    for i in 0..N * N {
        let v: Vec<i32> = (0..6).map(|_| r.u32("piece").map(|v| v as i32)).collect::<Result<_>>()?;
        // The cell after is the first pair: the first game walks its
        // course that way (0x4a2f02) and stands its gate in it (0x45696f).
        let (row, col) = (v[0], v[1]);
        if (1..=N as i32).contains(&row) && (1..=N as i32).contains(&col) {
            next[i] = Some((row as usize - 1) * N + col as usize - 1);
        }
        kind[i] = v[4] as u32;
    }
    if !(1..=N).contains(&start_row) || !(1..=N).contains(&start_col) {
        return Err(Error::Corrupt("MM1 piece grid starts off the grid"));
    }
    let first = (start_row - 1) * N + start_col - 1;
    let mut cells = vec![first];
    loop {
        let at = *cells.last().unwrap();
        let to = next[at].ok_or(Error::Corrupt("MM1 piece grid course is broken"))?;
        if to == first {
            break;
        }
        if cells.len() >= N * N || cells.contains(&to) {
            return Err(Error::Corrupt("MM1 piece grid course does not close"));
        }
        cells.push(to);
    }
    if cells.len() < 4 {
        return Err(Error::Corrupt("MM1 piece grid course is too short"));
    }
    Ok((cells, kind))
}

/// How the first game sets its computer riders' speed round a lap
/// course (0x46ce20, run once as the race is set up): from how far the
/// course turns over the next two legs from each point. A National
/// (`supercross` false) is taken at 160 ft/s, or 88 past a quarter turn;
/// a Supercross (the season and the canyon tracks) at 160 easing to 85 at
/// an eighth of a turn, and 85 past it. Never under 40. A rider takes a
/// leg no faster than the speed of the point it rides toward (0x46dd79).
///
/// For a Supercross the game first draws its line in through the turns
/// (100 rounds of each point stepping a foot toward the middle of its
/// neighbours and the one before it a foot away, within three tenths of
/// the course's width, jumps left on the middle). Ridden by the second
/// game's riders that line crashed them more than the curves the port
/// lays through the turn pieces (`parse_pieces`), so the port keeps its
/// line and takes only the speeds.
pub fn ai_speeds(points: &[Point], supercross: bool) -> Vec<f32> {
    use std::f32::consts::{FRAC_PI_2, FRAC_PI_4, PI, TAU};
    let n = points.len();
    if n < 3 {
        return vec![160.0; n];
    }
    let at = |i: usize| [points[i % n].x, points[i % n].z];
    let heading = |a: [f32; 2], b: [f32; 2]| (b[0] - a[0]).atan2(b[1] - a[1]);
    let wrap = |t: f32| {
        if t > PI {
            t - TAU
        } else if t < -PI {
            t + TAU
        } else {
            t
        }
    };
    (0..n)
        .map(|i| {
            let (b, c, a, a2) = (at(i + n - 1), at(i), at(i + 1), at(i + 2));
            let (h0, h1, h2) = (heading(b, c), heading(c, a), heading(a, a2));
            let turn = wrap(h1 - h0).abs() + wrap(h2 - h1).abs();
            let speed = if !supercross {
                if turn <= FRAC_PI_2 {
                    160.0
                } else {
                    88.0
                }
            } else if turn < FRAC_PI_4 {
                160.0 - 75.0 * turn * (4.0 / PI)
            } else {
                85.0
            };
            speed.max(40.0)
        })
        .collect()
}

/// A lap course from either kind of `.dat`.
pub fn parse_course(bytes: &[u8]) -> Result<Vec<Point>> {
    parse_dat(bytes).or_else(|_| parse_pieces(bytes))
}

/// The sky a first-game track borrows when it has none of its own (the
/// track editor's scenes name none): Voodoo Basin's.
pub const SKY: &str = "Terra18.cub";
/// Half the width the course is ridden to: the first game's track pieces
/// are about 14 units (42 ft) across; the second game's Nationals' courses
/// run about 28 ft either side of the middle.
pub const HALF_WIDTH: f32 = 24.0;

/// What kind of event a first-game track is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    /// Laps round its `.dat` course: a National.
    Laps,
    /// Gates from its `.wpt` (the same layout as the second game's): a Baja.
    Gates,
    /// No course: a Stunt Quarry.
    Stunt,
    /// Laps of a track editor course in a stadium: the first game's
    /// season, a Supercross.
    Supercross,
}

impl Kind {
    /// The second game's event folder for it, under `TERAFORM`.
    pub fn folder(self) -> &'static str {
        match self {
            Kind::Laps => "NATIONAL",
            Kind::Gates => "BAJA",
            Kind::Stunt => "QUARRIES",
            Kind::Supercross => "SX",
        }
    }

    fn event(self) -> &'static str {
        match self {
            Kind::Laps => "National",
            Kind::Gates => "Baja",
            Kind::Stunt => "Quarry",
            Kind::Supercross => "Supercross",
        }
    }
}

/// The first game's start gate, as the second game's scene names it: a
/// model the port reads from the player's own first-game folder
/// (`geometry/finish01.slt`).
pub const START_GATE: &str = "mm1_finish01.slt";
/// Its Baja arch (`geometry/waypnt.slt`).
pub const ARCH: &str = "mm1_waypnt.slt";

/// Where the first game stands its start gate (0x4564e0): at the start,
/// facing along the course, `scale` times its size.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Gate {
    position: [f32; 3],
    look: [f32; 2],
    scale: f32,
}

/// A first-game track as a second-game `.ENV` archive: its own terrain
/// unchanged, its scene with the second game's names, and its course:
/// for laps a `.tdf` made from the `.dat` (`course`), for gates its
/// `.wpt` as it is. `preview` is the menu picture. `stem` names the
/// files inside, as the second game's tracks do. With `own_gates` (the
/// player's first-game folder has them) the first game's start gate and
/// Baja arches stand, as it stands them. `sky` is the scene's own sky
/// box (its `CubeFile`), kept in the archive as `<stem>.cub`; without one
/// the track borrows a second-game sky (`SKY`).
#[allow(clippy::too_many_arguments)]
pub fn env(
    stem: &str,
    kind: Kind,
    scene: &str,
    trn: &[u8],
    course_file: Option<&[u8]>,
    preview: Option<&[u8]>,
    own_gates: bool,
    sky: Option<&[u8]>,
) -> Result<Vec<u8>> {
    if !is_trn(trn) {
        return Err(Error::BadMagic);
    }
    let mut gate = None;
    let mut extra: Vec<(String, Vec<u8>)> = Vec::new();
    match kind {
        Kind::Laps | Kind::Supercross => {
            let file = course_file.ok_or(Error::Corrupt("MM1 lap track has no course"))?;
            let points = parse_course(file)?;
            // The first game's start (0x45a1a0, where its gate stands): a
            // point course's first point, facing the second; a piece
            // grid's start cell 7.4 units on towards the next cell.
            let points_file = parse_dat(file).is_ok();
            let ahead = if points_file { 0.0 } else { PIECE_START * GRID_FT };
            // The first game's computer riders' speeds round it: a piece
            // grid's by its Supercross rule.
            let speeds = ai_speeds(&points, !points_file);
            extra.push((format!("{stem}.tdf"), course(&points, &speeds, ahead)));
            if let Some(p) = preview {
                extra.push((format!("{stem}.tga"), p.to_vec()));
            }
            if own_gates && points.len() >= 2 {
                let (a, b) = ([points[0].x, points[0].z], [points[1].x, points[1].z]);
                let d = [b[0] - a[0], b[1] - a[1]];
                let l = (d[0] * d[0] + d[1] * d[1]).sqrt().max(1e-3);
                let d = [d[0] / l, d[1] / l];
                let at = [a[0] + d[0] * ahead, a[1] + d[1] * ahead];
                let terrain = parse_trn(trn)?;
                let ground = ground(&terrain, at[0], at[1]);
                // A point course's gate is the scene's StartGateScale (2
                // if it has none) times the terrain's 3 ft, sunk 25 ft
                // (0x456d68); a piece grid's is the 3 ft, on the ground.
                gate = Some(if points_file {
                    let scale = start_gate_scale(scene).unwrap_or(2.0) * GRID_FT;
                    Gate { position: [at[0], ground - 25.0, at[1]], look: d, scale }
                } else {
                    Gate { position: [at[0], ground, at[1]], look: d, scale: GRID_FT }
                });
            }
        }
        Kind::Gates => {
            let wpt = course_file.ok_or(Error::Corrupt("MM1 waypoint track has no .wpt"))?;
            let text = String::from_utf8_lossy(wpt);
            if !text.to_ascii_lowercase().contains("numwaypoints") {
                return Err(Error::Corrupt("MM1 .wpt has no waypoints"));
            }
            let wpt = gates_from_the_second(&text, own_gates.then_some(ARCH)).into_bytes();
            extra.push((format!("{stem}01.wpt"), wpt));
            if let Some(p) = preview {
                extra.push((format!("{stem}01.tga"), p.to_vec()));
            }
        }
        Kind::Stunt => {
            if let Some(p) = preview {
                extra.push((format!("{stem}.tga"), p.to_vec()));
            }
        }
    }
    // Its own sky, if it reads.
    let sky = sky.filter(|b| crate::cub::Cube::parse(b).is_ok());
    let sky_name = sky.map(|_| format!("{stem}.cub"));
    let scn = scene_text(stem, kind, scene, gate, sky_name.as_deref());
    let mut files: Vec<(String, Vec<u8>)> = vec![(format!("{stem}.scn"), scn.into_bytes()), (format!("{stem}.trn"), trn.to_vec())];
    files.extend(extra);
    if let (Some(name), Some(b)) = (sky_name, sky) {
        files.push((name, b.to_vec()));
    }
    let refs: Vec<(&str, &[u8])> = files.iter().map(|(n, b)| (n.as_str(), b.as_slice())).collect();
    Ok(crate::rs2::build(&refs))
}

/// The scene's `StartGateScale`.
fn start_gate_scale(scene: &str) -> Option<f32> {
    let ini = crate::scn::Ini::parse(scene);
    ini.section("Environment")?.get("StartGateScale")?.trim().parse().ok().filter(|s: &f32| *s > 0.0 && *s < 100.0)
}

/// A `.wpt` for the second game's gate races: the first game starts its
/// riders at its first gate, facing the second (0x45a7ae), and they come
/// back through it; the second game starts them at its last gate, the
/// finish. So the first gate goes last, the rest moved up one (the port
/// lines the riders up at it as the first game does). `arch` names the
/// gates' model (`DefaultSLT`).
fn gates_from_the_second(wpt: &str, arch: Option<&str>) -> String {
    let ini = crate::scn::Ini::parse(wpt);
    let section = ini.section("Waypoints");
    let count = section.and_then(|s| s.get("NumWaypoints")).and_then(|v| v.trim().parse::<usize>().ok()).unwrap_or(0);
    let mut out = String::new();
    for line in wpt.lines() {
        let trimmed = line.trim_start();
        let lower = trimmed.to_ascii_lowercase();
        if lower.starts_with("defaultslt") {
            continue;
        }
        // PointNX and the like: the number moved down one, the first last.
        let renumbered = lower
            .strip_prefix("point")
            .map(|rest| rest.chars().take_while(char::is_ascii_digit).collect::<String>())
            .filter(|d| !d.is_empty())
            .and_then(|d| Some((d.len(), d.parse::<usize>().ok()?)))
            .filter(|_| count >= 2);
        match renumbered {
            Some((digits, n)) => {
                let to = if n == 1 { count } else { n - 1 };
                out.push_str(&format!("Point{to}{}", &trimmed[5 + digits..]));
            }
            None => out.push_str(line),
        }
        out.push_str("\r\n");
        if let Some(arch) = arch.filter(|_| line.trim().eq_ignore_ascii_case("[Waypoints]")) {
            out.push_str(&format!("DefaultSLT={arch}\r\n"));
        }
    }
    out
}

/// The ground's height in feet at `x`, `z` (feet), from the nearest sample.
fn ground(t: &Terrain, x: f32, z: f32) -> f32 {
    let at = |v: f32| ((v / t.scale).round().max(0.0) as usize).min(t.size - 1);
    t.height(at(x), at(z)) * t.scale
}

/// The `.wpt` a scene names (`WaypointFile`), if any.
pub fn waypoint_file(scene: &str) -> Option<String> {
    let ini = crate::scn::Ini::parse(scene);
    let name = ini.section("Environment")?.get("WaypointFile")?.trim().to_string();
    (!name.is_empty()).then_some(name)
}

/// The scene's name (`SceneName`), or `None`.
pub fn scene_name(scene: &str) -> Option<String> {
    let ini = crate::scn::Ini::parse(scene);
    let name = ini
        .section("SceneInfo")?
        .get("SceneName")?
        .trim()
        .trim_matches('"')
        .to_string();
    (!name.is_empty()).then_some(name)
}

/// The sky box a scene names (`CubeFile`).
pub fn cube_file(scene: &str) -> Option<String> {
    let ini = crate::scn::Ini::parse(scene);
    let name = ini.section("Environment")?.get("CubeFile")?.trim().to_string();
    (!name.is_empty()).then_some(name)
}

/// The terrain file a scene names (`TerrainFile`).
pub fn terrain_file(scene: &str) -> Option<String> {
    let ini = crate::scn::Ini::parse(scene);
    let name = ini
        .section("Environment")?
        .get("TerrainFile")?
        .trim()
        .to_string();
    (!name.is_empty()).then_some(name)
}

/// The first game's scene, line by line, with what the second game reads
/// differently: the files by `stem`, the event, a sky of the second
/// game's, the particle sheet without its folder, and the sun as a
/// directional light (the first game's is a point at infinity).
fn scene_text(stem: &str, kind: Kind, scene: &str, gate: Option<Gate>, sky: Option<&str>) -> String {
    let sky = sky.unwrap_or(SKY);
    let mut out = String::new();
    let name = scene_name(scene).unwrap_or_else(|| stem.to_string());
    for line in scene.lines() {
        let key = line.split('=').next().unwrap_or("").trim();
        let value = line.split_once('=').map_or("", |(_, v)| v.trim());
        let line = match key.to_ascii_lowercase().as_str() {
            "terrainfile" => format!("TerrainFile={stem}.trn"),
            "cubefile" => format!("CubeFile={sky}"),
            "particletexturemapname" => {
                let file = value.rsplit(['\\', '/']).next().unwrap_or(value);
                format!("ParticleTextureMapName={file}")
            }
            "type" if value.eq_ignore_ascii_case("ObjectPoint") => "Type=Directional".to_string(),
            "scenename" => format!("SceneName={}", value.trim_matches('"')),
            // The course goes by the second game's names; a stunt has none.
            "waypointfile" => "WaypointFile=".to_string(),
            "eventtype" => continue,
            _ => line.to_string(),
        };
        out.push_str(&line);
        out.push_str("\r\n");
        if key.eq_ignore_ascii_case("[SceneInfo]") {
            out.push_str(&format!("EventType={}\r\n", kind.event()));
            if kind == Kind::Gates {
                out.push_str(&format!("NumberOfWaypointRaces=1\r\nWaypointRaceName1={name}\r\n"));
            }
        }
        // The track editor's scenes name only their terrain: the rest
        // as the first game's Nationals have it.
        if key.eq_ignore_ascii_case("TerrainFile") && !has(scene, "CubeFile") && kind != Kind::Supercross {
            out.push_str(&format!("CubeFile={sky}\r\nParticleTextureMapName=ltBrown.tga\r\n"));
        }
    }
    if !has(scene, "[Lights]") {
        out.push_str(PLAIN_LIGHTS);
    }
    let mut models = Vec::new();
    if kind == Kind::Supercross {
        // The second game's own stadium round the track editor's square
        // (768 ft across, the stadium's floor), and its crowd.
        // Its floor 1.4 ft lower than in the second game's (5.4 ft), the
        // first game's floor being at 0.
        let c = (EDITOR_PAD as f32 + 128.0) * GRID_FT;
        out.push_str(&format!("[Sounds]\r\nCrowdPresent=T\r\n[Stadium]\r\nFileName={STADIUM}\r\nTop=500.0\r\nBottom=0.0\r\nScale=3.0\r\nPosition={c:.1},-1.4,{c:.1}\r\n"));
        models.push(format!("SLT={STADIUM_MODEL}\r\nPosition={c:.1},-1.4,{c:.1}\r\nUseLighting=F\r\nLookVector=0.0,0.0,1.0\r\nUpVector=0.0,1.0,0.0\r\nScale=1.0,1.0,1.0\r\n"));
        out.push_str(&format!("[ResourceFiles]\r\nResourceFile1={STADIUM_TEXTURES}\r\n"));
    }
    if let Some(g) = gate {
        let [x, y, z] = g.position;
        let s = g.scale;
        models.push(format!(
            "SLT={START_GATE}\r\nPosition={x:.2},{y:.2},{z:.2}\r\nLookVector={:.4},0.0,{:.4}\r\nUpVector=0.0,1.0,0.0\r\nScale={s:.3},{s:.3},{s:.3}\r\n",
            g.look[0], g.look[1]
        ));
    }
    if !models.is_empty() && !has(scene, "[StaticModels]") {
        out.push_str(&format!("[StaticModels]\r\nNumberOfStaticModels={}\r\n", models.len()));
        for (i, m) in models.iter().enumerate() {
            out.push_str(&format!("[Model{}]\r\n{m}", i + 1));
        }
    }
    out
}

/// The stadium a first-game Supercross gets: its own are in the first
/// game's model format, so it borrows the second game's Big Dome.
pub const STADIUM: &str = "B1B_02.seg";
/// The Big Dome's model (its walls are `STADIUM`).
pub const STADIUM_MODEL: &str = "B1b_02.SLT";
/// And its textures.
pub const STADIUM_TEXTURES: &str = "B1B_02.tex";

/// Whether the scene has a line starting `key` (any case).
fn has(scene: &str, key: &str) -> bool {
    scene.lines().any(|l| l.trim_start().get(..key.len()).is_some_and(|k| k.eq_ignore_ascii_case(key)))
}

/// The first game's Nationals' daylight, its sun as a directional light.
const PLAIN_LIGHTS: &str = "[Lights]\r\nNumberOfLights=2\r\n[Light1]\r\nType=Ambient\r\nColorRGB=120,120,120\r\n[Light2]\r\nType=Directional\r\nColorRGB=200,200,200\r\nPosition=-633.864,1809.6,131.766\r\nTargetPosition=0.0,0.0,0.0\r\nPlaceLightAtInfinity=T\r\nCastsShadows=T\r\nEmitsLight=T\r\n[Fog]\r\nColorRGB=130,130,190\r\n";

/// How far on from the start cell's middle a piece grid's start is,
/// towards the next cell, in terrain units (0x45acf9: 7.4).
const PIECE_START: f32 = 7.4;

/// A lap course through the points, in the second game's `.tdf` tags:
/// one node of cross-sections round the loop and back to the first, the
/// start `ahead` ft on from the first point and the finish 7 ft behind it.
/// Each cross-section carries its point's computer rider speed from
/// `speeds` (tag 96).
pub fn course(points: &[Point], speeds: &[f32], ahead: f32) -> Vec<u8> {
    let mut out = Vec::new();
    let tag = |out: &mut Vec<u8>, t: u8| out.push(t);
    let f = |out: &mut Vec<u8>, v: f32| out.extend_from_slice(&v.to_le_bytes());
    let u = |out: &mut Vec<u8>, v: u32| out.extend_from_slice(&v.to_le_bytes());
    let n = points.len();
    let p = |i: usize| {
        let q = points[i % n];
        [q.x, q.z]
    };
    // Along the course at point `i`, level and of unit length.
    let along = |i: usize| {
        let (a, b) = (p(i + n - 1), p(i + 1));
        let d = [b[0] - a[0], b[1] - a[1]];
        let l = (d[0] * d[0] + d[1] * d[1]).sqrt().max(1e-3);
        [d[0] / l, d[1] / l]
    };
    let length: f32 = (0..n)
        .map(|i| {
            let (a, b) = (p(i), p(i + 1));
            ((b[0] - a[0]).powi(2) + (b[1] - a[1]).powi(2)).sqrt()
        })
        .sum();
    tag(&mut out, 1);
    u(&mut out, 1);
    for (t, v) in [(2, 0.0), (3, 0.0), (4, 1.0)] {
        tag(&mut out, t);
        f(&mut out, v);
    }
    tag(&mut out, 5);
    u(&mut out, 0);
    tag(&mut out, 6);
    u(&mut out, 1);
    tag(&mut out, 7);
    f(&mut out, length);
    for i in 0..=n {
        let (c, d) = (p(i), along(i));
        // The second game's first edge is on the right going round.
        let side = [d[1], -d[0]];
        tag(&mut out, 8);
        for (t, k) in [(9, 0.0), (10, HALF_WIDTH), (11, -HALF_WIDTH)] {
            tag(&mut out, t);
            for v in [c[0] + side[0] * k, 0.0, c[1] + side[1] * k] {
                f(&mut out, v);
            }
        }
        if let Some(&speed) = speeds.get(i % n) {
            tag(&mut out, 96);
            f(&mut out, speed);
        }
    }
    tag(&mut out, 13);
    u(&mut out, 1);
    tag(&mut out, 14);
    u(&mut out, 0);
    u(&mut out, 0);
    let d = {
        let (a, b) = (p(0), p(1));
        let d = [b[0] - a[0], b[1] - a[1]];
        let l = (d[0] * d[0] + d[1] * d[1]).sqrt().max(1e-3);
        [d[0] / l, d[1] / l]
    };
    let c = [p(0)[0] + d[0] * ahead, p(0)[1] + d[1] * ahead];
    let across = [-d[1] * HALF_WIDTH, d[0] * HALF_WIDTH];
    for (t, back) in [(15u8, 0.0f32), (16, 7.0)] {
        tag(&mut out, t);
        for v in [
            c[0] - d[0] * back,
            0.0,
            c[1] - d[1] * back,
            d[0],
            0.0,
            d[1],
            across[0],
            0.0,
            across[1],
            HALF_WIDTH * 2.0,
        ] {
            f(&mut out, v);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dat(points: &[[f32; 2]]) -> Vec<u8> {
        let mut b = (points.len() as u32).to_le_bytes().to_vec();
        for p in points {
            for v in [p[0], 0.0, p[1], 68.4] {
                b.extend_from_slice(&v.to_le_bytes());
            }
            b.extend_from_slice(&0u32.to_le_bytes());
        }
        b
    }

    #[test]
    fn course_reads_back_as_a_lap() {
        let square = [
            [1800.0, 1800.0],
            [2000.0, 1800.0],
            [2000.0, 2000.0],
            [1800.0, 2000.0],
        ];
        let pts = parse_dat(&dat(&square)).unwrap();
        assert_eq!(pts.len(), 4);
        let def = crate::tdf::parse(&course(&pts, &ai_speeds(&pts, false), 0.0)).unwrap();
        assert_eq!(def.nodes.len(), 1);
        assert_eq!(def.nodes[0].sections.len(), 5);
        let s = &def.nodes[0].sections[1];
        assert_eq!(s.center, [2000.0, 0.0, 1800.0]);
        // A square's corners: a quarter turn and another over the next
        // two legs, so the National's slower speed.
        assert_eq!(s.speed, Some(88.0));
        let start = def.start.unwrap();
        assert_eq!(start.position, [1800.0, 0.0, 1800.0]);
        assert_eq!(start.direction, [1.0, 0.0, 0.0]);
        assert!(def.finish.unwrap().position[0] < 1800.0);
    }

    #[test]
    fn supercross_speeds_ease_off_into_turns() {
        // A straight into a quarter turn of 45° steps.
        let p = |x: f32, z: f32| Point { x, z, width: 0.0, kind: 1 };
        let pts = [p(0.0, 0.0), p(48.0, 0.0), p(96.0, 0.0), p(144.0, 0.0), p(178.0, 14.0), p(192.0, 48.0), p(192.0, 96.0), p(96.0, 96.0)];
        let sx = ai_speeds(&pts, true);
        assert_eq!(sx[1], 160.0);
        // One leg off an eighth of a turn: 85.
        assert_eq!(sx[3], 85.0);
        assert!(sx.iter().all(|s| (85.0..=160.0).contains(s)));
        // A National only slows past a quarter turn over the two legs.
        let nat = ai_speeds(&pts, false);
        assert_eq!(nat[3], 160.0);
        assert_eq!(nat[5], 88.0);
    }

    #[test]
    fn scene_gets_second_game_names() {
        let scn = "[SceneInfo]\r\nSceneName=Pit Peeve\r\n[Environment]\r\nTerrainFile=Nation09x.trn\r\nCubeFile=day12.cub\r\nParticleTextureMapName=particles\\Track15P.tga\r\n[Light2]\r\nType=ObjectPoint\r\n";
        let out = scene_text("MM1_NATION09X", Kind::Laps, scn, None, None);
        assert!(out.contains("TerrainFile=MM1_NATION09X.trn"));
        assert!(out.contains("EventType=National"));
        assert!(out.contains(&format!("CubeFile={SKY}")));
        assert!(out.contains("ParticleTextureMapName=Track15P.tga"));
        assert!(out.contains("Type=Directional"));
        assert_eq!(scene_name(scn).as_deref(), Some("Pit Peeve"));
        assert_eq!(terrain_file(scn).as_deref(), Some("Nation09x.trn"));
    }

    #[test]
    fn gate_scene_names_its_race() {
        let scn = "[SceneInfo]\r\nSceneName=Arizona Waypoint #1\r\n[Environment]\r\nTerrainFile=Baja00.trn\r\nWaypointFile=Q00_B01.wpt\r\n";
        assert_eq!(waypoint_file(scn).as_deref(), Some("Q00_B01.wpt"));
        let out = scene_text("MM1_Q00_B01", Kind::Gates, scn, None, None);
        assert!(out.contains("EventType=Baja"));
        assert!(out.contains("WaypointRaceName1=Arizona Waypoint #1"));
        assert!(out.contains("WaypointFile=\r\n"));
        assert!(scene_text("X", Kind::Stunt, scn, None, None).contains("EventType=Quarry"));
    }

    #[test]
    fn piece_grid_rides_round() {
        // A 2×2 loop of corners at rows 3–4, columns 5–6 (from 1), started
        // at row 3 column 5: links go row, column.
        let mut b = Vec::new();
        for v in [3u32, 5] {
            b.extend_from_slice(&v.to_le_bytes());
        }
        let link = |pr: i32, pc: i32, r: i32, c: i32| [r, c, pr, pc, 2, 0];
        let mut cells = vec![[0i32; 6]; 256];
        cells[2 * 16 + 4] = link(4, 5, 3, 6);
        cells[2 * 16 + 5] = link(3, 5, 4, 6);
        cells[3 * 16 + 5] = link(3, 6, 4, 5);
        cells[3 * 16 + 4] = link(4, 6, 3, 5);
        for c in cells {
            for v in c {
                b.extend_from_slice(&v.to_le_bytes());
            }
        }
        let pts = parse_course(&b).unwrap();
        assert_eq!(pts.len(), 4);
        // Every point on the circle round the loop's middle, 8 units out.
        let pad = EDITOR_PAD as f32 * GRID_FT;
        let mid = [3.0 * 16.0 * GRID_FT + pad, (16.0 - 5.0) * 16.0 * GRID_FT + pad];
        for p in &pts {
            let r = ((p.x - mid[0]).powi(2) + (p.z - mid[1]).powi(2)).sqrt();
            assert!((r - 8.0 * GRID_FT).abs() < 0.01, "{p:?} {r}");
        }
        assert!(parse_pieces(&b[..100]).is_err());
    }

    #[test]
    fn editor_scene_gets_sky_and_lights() {
        let scn = "[SceneInfo]\r\nSceneName=Week 01 - San Diego\r\n\r\n[Environment]\r\nTerrainFile=week01.trn\r\n";
        let out = scene_text("MM1_WEEK01", Kind::Laps, scn, None, None);
        assert!(out.contains(&format!("CubeFile={SKY}")));
        assert!(out.contains("[Lights]"));
        let sx = scene_text("MM1_WEEK01", Kind::Supercross, scn, None, None);
        assert!(sx.contains("EventType=Supercross"));
        assert!(sx.contains(&format!("FileName={STADIUM}")));
        assert!(!sx.contains("CubeFile"));
        let full = scene_text("X", Kind::Laps, "[Environment]\r\nTerrainFile=a.trn\r\nCubeFile=c.cub\r\n[Lights]\r\n", None, None);
        assert_eq!(full.matches("CubeFile").count(), 1);
        assert_eq!(full.matches("[Lights]").count(), 1);
    }

    #[test]
    fn baja_gates_start_from_the_second_with_the_first_games_arch() {
        let wpt = "[Waypoints]\r\nNumWaypoints=3\r\nPoint1X=100\r\nPoint1Z=200\r\nPoint2X=300\r\nPoint3LookZ=1.0\r\n";
        let out = gates_from_the_second(wpt, Some(ARCH));
        assert!(out.contains(&format!("[Waypoints]\r\nDefaultSLT={ARCH}\r\n")));
        assert!(out.contains("Point3X=100\r\nPoint3Z=200\r\nPoint1X=300\r\nPoint2LookZ=1.0\r\n"));
        let w = crate::scn::Ini::parse(&out);
        assert_eq!(w.section("Waypoints").unwrap().get("Point3Z").map(str::trim), Some("200"));
        assert!(!gates_from_the_second(wpt, None).contains("DefaultSLT"));
    }

    #[test]
    fn start_gate_stands_with_the_stadium() {
        let scn = "[SceneInfo]\r\nSceneName=Week 01\r\n[Environment]\r\nTerrainFile=week01.trn\r\n";
        let gate = Gate { position: [10.0, 0.0, 20.0], look: [1.0, 0.0], scale: 3.0 };
        let out = scene_text("MM1_WEEK01", Kind::Supercross, scn, Some(gate), None);
        assert!(out.contains("NumberOfStaticModels=2"));
        assert!(out.contains(&format!("[Model2]\r\nSLT={START_GATE}\r\nPosition=10.00,0.00,20.00")));
        assert_eq!(start_gate_scale("[Environment]\r\nStartGateScale=1.95\r\n"), Some(1.95));
    }

    #[test]
    fn not_a_first_game_terrain() {
        assert!(!is_trn(b"TRN\0\x05\0\0\0"));
        assert!(parse_trn(b"TRN\0\x02\0\0\0").is_err());
    }
}
