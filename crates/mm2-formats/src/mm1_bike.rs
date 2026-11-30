//! Motocross Madness (1998)'s bike and rider: their text models
//! (`sbike/bike.slt`, `sbike/rider.slt`) and their paints, four colour
//! sets of three bike liveries and three rider outfits each
//! (`sbike/redbkrid.tex` with its palette in `redbkrid.cmp`; `blu`,
//! `grn`, `ylw`). Worked out from the files themselves.
//!
//! The model is an ini file of its own layout, unlike the second game's
//! `.slt` (`crate::slt`):
//!
//! ```text
//! [Materials - i]                      TextureMap
//! [Object Hierarchy]                   name, parent, 3×3 rows, offset
//! [Object - <name> -LOD l - Surface s] NumberOfVertices, NumberOfFaces,
//!                                      Material, "end", then the vertices
//!                                      (x, y, z, u, v, nx, ny, nz, r, g, b)
//!                                      and the faces (3, a, b, c)
//! ```
//!
//! Each object's vertices are in its own frame, a frame an object. The
//! paint archives are `"RES\0"`, u32 count, then 40-byte entries (a
//! 32-byte name, u32 offset, u32 size). A paint is u32 format (6), u32
//! packed size, u32 width, u32 height, a 32-byte palette name, then its
//! palette indices LZW packed; the `.cmp` holds the palette as
//! `<name>.pal8`: u32, u32 colours, a 32-byte name, then RGB triples.
//! Magenta is see-through.

use crate::reader::Reader;
use crate::slb::{Frame, Lod, Material, Model, Surface};
use crate::{lzw, Error, Result};

/// The second game's bike frames, in its order: the first game's bike
/// has all but the kick start.
pub const BIKE_FRAMES: [&str; 8] = ["Bike", "HandleBars", "KickStart", "NullFrame", "SwingArm", "Shocks", "TireFront", "TireRear"];
/// The second game's rider frames, in its order. The first game's rider
/// has one `Torso`, which becomes `UprTorso` on a `LwrTorso` of no size.
pub const RIDER_FRAMES: [&str; 16] = [
    "Pelvis", "LwrTorso", "UprLegL", "UprLegR", "UprTorso", "Head", "UprArmL", "UprArmR", "LwrArmL", "HandL", "LwrArmR",
    "HandR", "LwrLegL", "FootL", "LwrLegR", "FootR",
];

/// The colour sets, by their files' prefix, and what each is called.
pub const COLOURS: [(&str, &str); 4] = [("red", "Red"), ("blu", "Blue"), ("grn", "Green"), ("ylw", "Yellow")];

/// The second game's name for a first-game frame, and its parent's.
fn renamed(name: &str) -> &str {
    if name.eq_ignore_ascii_case("Torso") {
        "UprTorso"
    } else {
        name
    }
}

/// A first-game model in the second game's shape: frames named and
/// ordered as `frames` (`BIKE_FRAMES` or `RIDER_FRAMES`); a frame the
/// first game's lacks sits on its parent, at no offset, with nothing on
/// it. The vertices are moved to the model's space, as `.slb` has them.
pub fn parse_model(bytes: &[u8], frames: &[&str]) -> Result<Model> {
    let text = String::from_utf8_lossy(bytes);
    let mut texture = String::new();
    // name -> (parent, offset)
    let mut tree: Vec<(String, String, [f32; 3])> = Vec::new();
    // (object, lod) -> (positions, normals, uvs, faces, welded)
    type Mesh = (Vec<[f32; 3]>, Vec<[f32; 3]>, Vec<[f32; 2]>, Vec<[u16; 3]>, Vec<bool>);
    let mut meshes: Vec<(String, usize, Mesh)> = Vec::new();
    let mut section = String::new();
    let mut counts = (0usize, 0usize);
    let mut in_data = false;
    let numbers = |line: &str| -> Vec<f32> { line.split(',').filter_map(|x| x.trim().parse::<f32>().ok()).collect() };
    for line in text.lines() {
        let line = line.trim();
        if line.is_empty() {
            continue;
        }
        if let Some(name) = line.strip_prefix('[').and_then(|l| l.strip_suffix(']')) {
            section = name.to_string();
            in_data = false;
            counts = (0, 0);
            continue;
        }
        if line.eq_ignore_ascii_case("end") {
            in_data = true;
            continue;
        }
        if section.starts_with("Materials - ") {
            if let Some(t) = line.strip_prefix("TextureMap=") {
                if texture.is_empty() {
                    texture = t.trim().to_string();
                }
            }
        } else if section == "Object Hierarchy" {
            let mut parts = line.splitn(3, ',');
            let (Some(name), Some(parent), Some(rest)) = (parts.next(), parts.next(), parts.next()) else { continue };
            let m = numbers(rest);
            if m.len() < 12 {
                continue;
            }
            tree.push((renamed(name.trim()).to_string(), renamed(parent.trim()).to_string(), [m[9], m[10], m[11]]));
        } else if let Some(rest) = section.strip_prefix("Object - ") {
            // "<name> -LOD l - Surface s"
            let Some((object, rest)) = rest.split_once(" -LOD ") else { continue };
            let Some((lod, _)) = rest.split_once(" - Surface ") else { continue };
            let lod: usize = lod.trim().parse().map_err(|_| Error::Corrupt("MM1 model LOD"))?;
            if !in_data {
                if let Some(v) = line.strip_prefix("NumberOfVertices=") {
                    counts.0 = v.trim().parse().unwrap_or(0);
                } else if let Some(f) = line.strip_prefix("NumberOfFaces=") {
                    counts.1 = f.trim().parse().unwrap_or(0);
                }
                continue;
            }
            let object = renamed(object.trim()).to_string();
            if !meshes.last().is_some_and(|m| m.0 == object && m.1 == lod) {
                meshes.push((object, lod, Default::default()));
            }
            let mesh = &mut meshes.last_mut().unwrap().2;
            let v = numbers(line);
            if mesh.0.len() < counts.0 {
                if v.len() < 8 {
                    return Err(Error::Corrupt("MM1 model vertex too short"));
                }
                mesh.0.push([v[0], v[1], v[2]]);
                mesh.2.push([v[3], -v[4]]);
                mesh.1.push([v[5], v[6], v[7]]);
                // A trailing `W` welds the point to the parent object
                // (mcm.exe 0x447e7e keeps a weld for it).
                mesh.4.push(line.rsplit(',').next().is_some_and(|t| t.trim().eq_ignore_ascii_case("w")));
            } else if mesh.3.len() < counts.1 && v.len() >= 4 {
                let n = mesh.0.len() as f32;
                if v[1..4].iter().any(|&i| i < 0.0 || i >= n) {
                    return Err(Error::Corrupt("MM1 model face past its vertices"));
                }
                mesh.3.push([v[1] as u16, v[2] as u16, v[3] as u16]);
            }
        }
    }
    if tree.is_empty() || meshes.is_empty() {
        return Err(Error::Corrupt("MM1 model has no objects"));
    }
    // Each frame's place in the model: its offsets up to the root.
    let place = |name: &str| -> [f32; 3] {
        let mut at = [0.0; 3];
        let mut cur = Some(name.to_string());
        for _ in 0..tree.len() + 1 {
            let Some(f) = cur.as_ref().and_then(|c| tree.iter().find(|t| t.0.eq_ignore_ascii_case(c))) else { break };
            for (a, o) in at.iter_mut().zip(f.2) {
                *a += o;
            }
            cur = Some(f.1.clone());
        }
        at
    };
    // The second game's frames: each one's parent as the second game's
    // rider and bike have it, at the first game's place.
    let parent_of = |name: &str| -> Option<&str> {
        let p = match name {
            "HandleBars" | "KickStart" | "NullFrame" | "SwingArm" => "Bike",
            "Shocks" => "HandleBars",
            "TireFront" => "Shocks",
            "TireRear" => "SwingArm",
            "LwrTorso" | "UprLegL" | "UprLegR" => "Pelvis",
            "UprTorso" => "LwrTorso",
            "Head" | "UprArmL" | "UprArmR" => "UprTorso",
            "LwrArmL" => "UprArmL",
            "HandL" => "LwrArmL",
            "LwrArmR" => "UprArmR",
            "HandR" => "LwrArmR",
            "LwrLegL" => "UprLegL",
            "FootL" => "LwrLegL",
            "LwrLegR" => "UprLegR",
            "FootR" => "LwrLegR",
            _ => return None,
        };
        Some(p)
    };
    let world: Vec<[f32; 3]> = frames
        .iter()
        .map(|&f| {
            if tree.iter().any(|t| t.0.eq_ignore_ascii_case(f)) {
                place(f)
            } else if f == "LwrTorso" {
                place("UprTorso")
            } else {
                parent_of(f).map(place).unwrap_or_default()
            }
        })
        .collect();
    let index = |name: &str| frames.iter().position(|f| f.eq_ignore_ascii_case(name));
    let out_frames: Vec<Frame> = frames
        .iter()
        .enumerate()
        .map(|(i, &name)| {
            let parent = parent_of(name).and_then(index);
            let base = parent.map_or([0.0; 3], |p| world[p]);
            let mut matrix = [1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0];
            for c in 0..3 {
                matrix[12 + c] = world[i][c] - base[c];
            }
            Frame { name: name.to_string(), matrix, parent }
        })
        .collect();
    let lod_count = meshes.iter().map(|m| m.1 + 1).max().unwrap_or(1);
    let mut lods = Vec::new();
    for lod in 0..lod_count {
        let mut s = Surface {
            positions: Vec::new(),
            normals: Vec::new(),
            uvs: Vec::new(),
            colors: Vec::new(),
            faces: Vec::new(),
            materials: vec![0],
            groups: Vec::new(),
        };
        // In the second game's frame order, as `.slb` keeps them.
        let mut parts: Vec<&(String, usize, Mesh)> = meshes.iter().filter(|m| m.1 == lod).collect();
        parts.sort_by_key(|m| index(&m.0).unwrap_or(usize::MAX));
        for (object, _, (pos, nrm, uv, faces, welded)) in parts {
            let Some(frame) = index(object) else { continue };
            let first = s.positions.len();
            if first + pos.len() > u16::MAX as usize {
                return Err(Error::Corrupt("MM1 model too large"));
            }
            // Welded points ride on the parent object, so the joint
            // stretches between the two as the first game draws it
            // (its sleeves and trousers); they go last, in a group of
            // the parent's.
            let parent = tree
                .iter()
                .find(|t| t.0.eq_ignore_ascii_case(object))
                .and_then(|t| index(&t.1))
                .filter(|_| welded.iter().any(|&w| w));
            let order: Vec<usize> = match parent {
                Some(_) => (0..pos.len()).filter(|&i| !welded[i]).chain((0..pos.len()).filter(|&i| welded[i])).collect(),
                None => (0..pos.len()).collect(),
            };
            let mut at_index = vec![0u16; pos.len()];
            for (n, &i) in order.iter().enumerate() {
                at_index[i] = (first + n) as u16;
            }
            s.groups.push((frame as u32, first as u32));
            if let Some(p) = parent {
                let plain = welded.iter().filter(|&&w| !w).count();
                s.groups.push((p as u32, (first + plain) as u32));
            }
            let at = world[frame];
            s.positions.extend(order.iter().map(|&i| [pos[i][0] + at[0], pos[i][1] + at[1], pos[i][2] + at[2]]));
            s.normals.extend(order.iter().map(|&i| nrm[i]));
            s.uvs.extend(order.iter().map(|&i| uv[i]));
            s.colors.extend(std::iter::repeat_n([255u8; 4], pos.len()));
            s.faces.extend(faces.iter().map(|f| f.map(|i| at_index[i as usize])));
        }
        if !s.positions.is_empty() {
            lods.push(Lod { surfaces: vec![s] });
        }
    }
    Ok(Model {
        frames: out_frames,
        materials: vec![Material { texture, pbr: None }],
        lods,
    })
}

/// A first-game scenery model (`geometry/finish01.slt`, a stadium in
/// `stadiums/`): every object moved out to the model's space (all of
/// its frame's places up to the root, the root's own left to the
/// placement, as `crate::slt` does), one surface each, on its own
/// material. Also each material's `ColorKey`, the colour drawn
/// see-through, when it has one.
pub fn parse_static(bytes: &[u8]) -> Result<(Model, Vec<Option<[u8; 3]>>)> {
    let text = String::from_utf8_lossy(bytes);
    let mut materials: Vec<(String, Option<[u8; 3]>)> = Vec::new();
    // name, parent, rows of the turn, offset
    let mut tree: Vec<(String, String, [f32; 9], [f32; 3])> = Vec::new();
    // object, lod, material, positions, normals, uvs, faces
    type Part = (String, usize, u32, Vec<[f32; 3]>, Vec<[f32; 3]>, Vec<[f32; 2]>, Vec<[u16; 3]>);
    let mut parts: Vec<Part> = Vec::new();
    let mut section = String::new();
    let mut counts = (0usize, 0usize, 0u32);
    let mut in_data = false;
    // Whether this surface's part has been begun.
    let mut started = false;
    let numbers = |line: &str| -> Vec<f32> { line.split(',').filter_map(|x| x.trim().parse::<f32>().ok()).collect() };
    for line in text.lines() {
        let line = line.trim();
        if line.is_empty() {
            continue;
        }
        if let Some(name) = line.strip_prefix('[').and_then(|l| l.strip_suffix(']')) {
            section = name.to_string();
            in_data = false;
            started = false;
            counts = (0, 0, 0);
            if let Some(i) = name.strip_prefix("Materials - ").and_then(|i| i.trim().parse::<usize>().ok()) {
                while materials.len() <= i.min(255) {
                    materials.push(Default::default());
                }
            }
            continue;
        }
        if line.eq_ignore_ascii_case("end") {
            in_data = true;
            continue;
        }
        if let Some(i) = section.strip_prefix("Materials - ").and_then(|i| i.trim().parse::<usize>().ok()) {
            let Some(m) = materials.get_mut(i) else { continue };
            if let Some(t) = line.strip_prefix("TextureMap=") {
                m.0 = t.trim().to_string();
            } else if let Some(k) = line.strip_prefix("ColorKey=") {
                let k = numbers(k);
                if k.len() >= 3 {
                    m.1 = Some([k[0] as u8, k[1] as u8, k[2] as u8]);
                }
            }
        } else if section == "Object Hierarchy" {
            let mut f = line.splitn(3, ',');
            let (Some(name), Some(parent), Some(rest)) = (f.next(), f.next(), f.next()) else { continue };
            let m = numbers(rest);
            if m.len() < 12 {
                continue;
            }
            tree.push((name.trim().to_string(), parent.trim().to_string(), std::array::from_fn(|i| m[i]), [m[9], m[10], m[11]]));
        } else if let Some(rest) = section.strip_prefix("Object - ") {
            // "<name>-LOD l - Surface s", with or without a space.
            let Some((object, rest)) = rest.split_once("-LOD ") else { continue };
            let Some((lod, _)) = rest.split_once(" - Surface ") else { continue };
            let lod: usize = lod.trim().parse().map_err(|_| Error::Corrupt("MM1 model LOD"))?;
            if !in_data {
                if let Some(v) = line.strip_prefix("NumberOfVertices=") {
                    counts.0 = v.trim().parse().unwrap_or(0);
                } else if let Some(f) = line.strip_prefix("NumberOfFaces=") {
                    counts.1 = f.trim().parse().unwrap_or(0);
                } else if let Some(m) = line.strip_prefix("Material=") {
                    counts.2 = m.trim().parse().unwrap_or(0);
                }
                continue;
            }
            if !started {
                parts.push((object.trim().to_string(), lod, counts.2, Vec::new(), Vec::new(), Vec::new(), Vec::new()));
                started = true;
            }
            let part = parts.last_mut().unwrap();
            let v = numbers(line);
            if part.3.len() < counts.0 {
                if v.len() < 8 {
                    return Err(Error::Corrupt("MM1 model vertex too short"));
                }
                part.3.push([v[0], v[1], v[2]]);
                part.5.push([v[3], -v[4]]);
                part.4.push([v[5], v[6], v[7]]);
            } else if part.6.len() < counts.1 && v.len() >= 4 {
                let n = part.3.len() as f32;
                if v[1..4].iter().any(|&i| i < 0.0 || i >= n) {
                    return Err(Error::Corrupt("MM1 model face past its vertices"));
                }
                part.6.push([v[1] as u16, v[2] as u16, v[3] as u16]);
            }
        }
    }
    if tree.is_empty() || parts.is_empty() {
        return Err(Error::Corrupt("MM1 model has no objects"));
    }
    let find = |name: &str| tree.iter().position(|t| t.0.eq_ignore_ascii_case(name));
    // A point in frame `i` out to the model's space.
    let out = |i: Option<usize>, p: [f32; 3], w: f32| -> [f32; 3] {
        let mut p = p;
        let mut at = i;
        for _ in 0..tree.len() {
            let Some(f) = at.and_then(|f| tree.get(f)) else { break };
            let parent = find(&f.1);
            if parent.is_none() {
                break;
            }
            let r = &f.2;
            p = std::array::from_fn(|c| p[0] * r[c] + p[1] * r[3 + c] + p[2] * r[6 + c] + w * f.3[c]);
            at = parent;
        }
        p
    };
    let frames: Vec<Frame> = tree
        .iter()
        .map(|t| Frame {
            name: t.0.clone(),
            matrix: [1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0],
            parent: find(&t.1),
        })
        .collect();
    let lod_count = parts.iter().map(|p| p.1 + 1).max().unwrap_or(1);
    let mut lods: Vec<Lod> = (0..lod_count).map(|_| Lod { surfaces: Vec::new() }).collect();
    for (object, lod, material, pos, nrm, uv, faces) in parts {
        let frame = find(&object);
        lods[lod].surfaces.push(Surface {
            positions: pos.iter().map(|&p| out(frame, p, 1.0)).collect(),
            normals: nrm.iter().map(|&n| out(frame, n, 0.0)).collect(),
            colors: vec![[255u8; 4]; pos.len()],
            uvs: uv,
            faces,
            materials: vec![material],
            groups: vec![(frame.unwrap_or(0) as u32, 0)],
        });
    }
    lods.retain(|l| !l.surfaces.is_empty());
    let keys = materials.iter().map(|m| m.1).collect();
    Ok((
        Model {
            frames,
            materials: materials.into_iter().map(|(texture, _)| Material { texture, pbr: None }).collect(),
            lods,
        },
        keys,
    ))
}

/// The entries of a first-game `"RES\0"` archive: name and bytes.
pub fn res_entries(bytes: &[u8]) -> Result<Vec<(String, &[u8])>> {
    if bytes.len() < 8 || &bytes[..4] != b"RES\0" {
        return Err(Error::BadMagic);
    }
    let u = |o: usize| bytes.get(o..o + 4).map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]) as usize);
    let n = u(4).ok_or(Error::Corrupt("MM1 archive"))?;
    if n > 4096 {
        return Err(Error::Corrupt("MM1 archive count out of range"));
    }
    (0..n)
        .map(|i| {
            let e = 8 + i * 40;
            let name = bytes.get(e..e + 32).ok_or(Error::Corrupt("MM1 archive entry"))?;
            let name = String::from_utf8_lossy(name.split(|&b| b == 0).next().unwrap_or_default()).into_owned();
            let (o, s) = (u(e + 32).ok_or(Error::Corrupt("MM1 archive entry"))?, u(e + 36).ok_or(Error::Corrupt("MM1 archive entry"))?);
            let data = bytes.get(o..o + s).ok_or(Error::Corrupt("MM1 archive entry past its end"))?;
            Ok((name, data))
        })
        .collect()
}

/// One decoded paint: its name in the archive (`bike04.tga`), width,
/// height and RGBA bytes.
pub type Paint = (String, u32, u32, Vec<u8>);

/// The paints of a colour set: its `.tex` and the `.cmp` with its palette.
pub fn paints(tex: &[u8], cmp: &[u8]) -> Result<Vec<Paint>> {
    let pal = res_entries(cmp)?
        .into_iter()
        .find(|e| e.0.to_ascii_lowercase().ends_with(".pal8"))
        .ok_or(Error::Corrupt("MM1 colour set has no palette"))?
        .1;
    let pal = pal.get(40..40 + 768).ok_or(Error::Corrupt("MM1 palette too short"))?;
    res_entries(tex)?
        .into_iter()
        .map(|(name, b)| {
            let u = |o: usize| b.get(o..o + 4).map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]) as usize).ok_or(Error::Corrupt("MM1 paint header"));
            let (size, w, h) = (u(4)?, u(8)?, u(12)?);
            if w == 0 || h == 0 || w > 2048 || h > 2048 {
                return Err(Error::Corrupt("MM1 paint size out of range"));
            }
            let data = b.get(48..48 + size).ok_or(Error::Corrupt("MM1 paint past its end"))?;
            let indices = if size < w * h { lzw::decompress(data, w * h)? } else { data[..w * h].to_vec() };
            let mut rgba = Vec::with_capacity(w * h * 4);
            for &i in &indices {
                let c = &pal[i as usize * 3..i as usize * 3 + 3];
                let clear = c == [255, 0, 255];
                rgba.extend_from_slice(&[c[0], c[1], c[2], if clear { 0 } else { 255 }]);
            }
            // The clear texels take their neighbours' colour, so filtering
            // and mipmaps fade the paint out with no magenta rim.
            crate::hires::key_rgba_for_drawing(&mut rgba, w, h);
            Ok((name, w as u32, h as u32, rgba))
        })
        .collect()
}

/// The first game's motions (`.vub`), named in its `bike.mcf` and
/// `rider.mcf` (`[MOTION n]` with `NAME`, `VUE`, `FPS`, `FrameCount`,
/// `Looping`, as the second game's):
///
/// ```text
/// u32 frame_count, u32 key_count
/// keys[frame_count][key_count]: f32 look[3], f32 up[3], f32 position[3]
/// ```
///
/// One key a frame for each of the first `key_count` objects of the
/// model's `[Object Hierarchy]` (`hierarchy`), in its order: all of the
/// rider's, but only the bike's first two (`Bike`, `HandleBars`, as its
/// `bike.vut` lists them; the rest of the bike keeps its place). Each in the model's own space rather than its
/// parent's as the second game's `.mot` has them: they are made
/// relative to their parents here. The first game's `Torso` moves the
/// second game's `LwrTorso` (which sits where the torso does), with
/// `UprTorso` held still on it.
pub fn parse_motion(
    bytes: &[u8],
    tree: &[(String, String)],
    frames: &[&str],
) -> Result<crate::anim::Motion> {
    let mut r = Reader::new(bytes, 0);
    let frame_count = r.u32("vub frame count")? as usize;
    let key_count = r.u32("vub key count")? as usize;
    if key_count == 0
        || key_count > tree.len()
        || frame_count.saturating_mul(key_count).saturating_mul(36) > bytes.len()
    {
        return Err(Error::Corrupt("vub keys don't match the model"));
    }
    let index = |name: &str| frames.iter().position(|f| f.eq_ignore_ascii_case(name));
    let parents: Vec<Option<usize>> = tree
        .iter()
        .map(|(_, p)| tree.iter().position(|(n, _)| n.eq_ignore_ascii_case(p)))
        .collect();
    let upper = index("UprTorso");
    let mut out = Vec::with_capacity(frame_count);
    for _ in 0..frame_count {
        let mut world = Vec::with_capacity(key_count);
        for _ in 0..key_count {
            let mut v = [0.0f32; 9];
            for f in &mut v {
                *f = r.f32("vub key")?;
            }
            world.push(axes(
                [v[0], v[1], v[2]],
                [v[3], v[4], v[5]],
                [v[6], v[7], v[8]],
            ));
        }
        let mut keys = Vec::with_capacity(key_count + 1);
        for (k, (name, _)) in tree.iter().enumerate().take(key_count) {
            let torso = name.eq_ignore_ascii_case("Torso");
            let Some(frame) = index(if torso { "LwrTorso" } else { name }) else {
                continue;
            };
            let [_, up, look, at] = world[k];
            let (look, up, position) = match parents[k] {
                None => (look, up, at),
                Some(p) => {
                    let [pr, pu, pl, pa] = world[p];
                    let into = |v: [f32; 3]| [dot(v, pr), dot(v, pu), dot(v, pl)];
                    (into(look), into(up), into(sub(at, pa)))
                }
            };
            keys.push(crate::anim::Key {
                frame,
                look,
                up,
                position,
            });
        }
        if let (Some(frame), true) = (
            upper,
            tree[..key_count].iter().any(|(n, _)| n.eq_ignore_ascii_case("Torso")),
        ) {
            keys.push(crate::anim::Key {
                frame,
                look: [0.0, 0.0, 1.0],
                up: [0.0, 1.0, 0.0],
                position: [0.0; 3],
            });
        }
        out.push(keys);
    }
    Ok(crate::anim::Motion { frames: out })
}

fn dot(a: [f32; 3], b: [f32; 3]) -> f32 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

fn sub(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}

fn cross(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    [
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    ]
}

fn unit(a: [f32; 3]) -> [f32; 3] {
    let l = dot(a, a).sqrt();
    if l > 1e-6 {
        [a[0] / l, a[1] / l, a[2] / l]
    } else {
        a
    }
}

/// A key's axes as the engine builds them (`objects::orientation`):
/// right, up, look and position.
fn axes(look: [f32; 3], up: [f32; 3], at: [f32; 3]) -> [[f32; 3]; 4] {
    let look = unit(look);
    let right = unit(cross(unit(up), look));
    let up = cross(look, right);
    [right, up, look, at]
}

/// A model's `[Object Hierarchy]`: each object's name and its parent's
/// (`NONE` for the root), in the file's order, the order of a `.vub`'s
/// keys.
pub fn hierarchy(slt: &[u8]) -> Vec<(String, String)> {
    let text = String::from_utf8_lossy(slt);
    let mut on = false;
    let mut out = Vec::new();
    for line in text.lines().map(str::trim) {
        if line.starts_with('[') {
            on = line.eq_ignore_ascii_case("[Object Hierarchy]");
            continue;
        }
        if !on || line.is_empty() || line.eq_ignore_ascii_case("end") {
            continue;
        }
        let mut parts = line.split(',');
        if let (Some(n), Some(p)) = (parts.next(), parts.next()) {
            out.push((n.trim().to_string(), p.trim().to_string()));
        }
    }
    out
}

/// An MM1 `.mcf`'s motions: name, `.vub` file, frames a second, looping.
pub fn motion_list(text: &str) -> Vec<(String, String, f32, bool)> {
    let ini = crate::scn::Ini::parse(text);
    ini.sections
        .iter()
        .filter(|s| s.name.to_ascii_uppercase().starts_with("MOTION"))
        .filter_map(|s| {
            let fps = s
                .get("FPS")
                .and_then(|v| v.trim().parse().ok())
                .unwrap_or(15.0);
            let looping = s.get("Looping").is_some_and(|v| {
                matches!(v.trim().to_ascii_lowercase().as_str(), "t" | "true" | "yes")
            });
            Some((
                s.get("NAME")?.trim().to_string(),
                s.get("VUE")?.trim().to_string(),
                fps,
                looping,
            ))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scenery_model_moves_out_to_its_root() {
        let slt = "[Materials]\nNumberOfMaterials=1\nend\n[Materials - 0]\nTextureMap=Finish01.tga\nColorKey=130,115,100\nend\n[Object Hierarchy]\nRoot,NONE,1,0,0,0,1,0,0,0,1,5,0,0\nPost,Root,1,0,0,0,1,0,0,0,1,0,2,0\n[Object - Post-LOD 0]\nNumberOfSurfaces=1\nend\n[Object - Post-LOD 0 - Surface 0]\nNumberOfVertices=3\nNumberOfFaces=1\nMaterial=0\nend\n0,0,0,0,0,0,0,1,255,255,255\n1,0,0,1,0,0,0,1,255,255,255\n0,1,0,0,1,0,0,1,255,255,255\n3,0,1,2\n";
        let (m, keys) = parse_static(slt.as_bytes()).unwrap();
        assert_eq!(keys, vec![Some([130, 115, 100])]);
        assert_eq!(m.materials[0].texture, "Finish01.tga");
        let s = &m.lods[0].surfaces[0];
        // Up 2 on its root; the root's own 5 across is the placement's.
        assert_eq!(s.positions[2], [0.0, 3.0, 0.0]);
        assert_eq!(s.faces, vec![[0, 1, 2]]);
        assert_eq!(s.uvs[2], [0.0, -1.0]);
    }

    const RIDER: &str = "[Materials]\nNumberOfMaterials=1\nend\n[Materials - 0]\nTextureMap=rider01.tga\nend\n\
[Object Hierarchy]\nPelvis,NONE,1,0,0,0,1,0,0,0,1,0,3,0\nTorso,Pelvis,1,0,0,0,1,0,0,0,1,0,0.2,0\n\
[Object - Torso -LOD 0 - Surface 0]\nNumberOfVertices=3\nNumberOfFaces=1\nMaterial=0\nend\n\
0,0,0,0.5,-0.25,0,0,1,255,255,255\n1,0,0,0,0,0,0,1,255,255,255\n0,1,0,0,0,0,0,1,255,255,255\n3,0,1,2\n";

    #[test]
    fn rider_in_second_game_frames() {
        let m = parse_model(RIDER.as_bytes(), &RIDER_FRAMES).unwrap();
        assert_eq!(m.frames.len(), 16);
        assert_eq!(m.materials[0].texture, "rider01.tga");
        let world = m.world_matrices();
        // UprTorso (the first game's Torso) sits 0.2 over the pelvis.
        assert!((world[4][13] - 3.2).abs() < 1e-5);
        assert_eq!(m.frames[4].parent, Some(1));
        let s = &m.lods[0].surfaces[0];
        assert_eq!(s.groups, vec![(4, 0)]);
        assert_eq!(s.positions[1], [1.0, 3.2, 0.0]);
        assert_eq!(s.uvs[0], [0.5, 0.25]);
        assert_eq!(s.faces, vec![[0, 1, 2]]);
    }

    #[test]
    fn vub_keys_become_relative_to_their_parents() {
        let tree = hierarchy(b"[Object Hierarchy]\nPelvis,NONE,1,0,0,0,1,0,0,0,1,0,3,0\nTorso,Pelvis,1,0,0,0,1,0,0,0,1,0,0.2,0\nHead,Torso,1,0,0,0,1,0,0,0,1,0,1.8,0\n[Object - Pelvis]\n");
        assert_eq!(tree.len(), 3);
        let mut bytes = vec![1, 0, 0, 0, 3, 0, 0, 0];
        // Pelvis at y 3, turned 90 degrees (looking +x); torso and head
        // above it, turned with it.
        for (look, at) in [
            ([1.0f32, 0.0, 0.0], [0.0f32, 3.0, 0.0]),
            ([1.0, 0.0, 0.0], [0.0, 3.2, 0.0]),
            ([1.0, 0.0, 0.0], [0.0, 5.0, 0.0]),
        ] {
            for f in look.into_iter().chain([0.0, 1.0, 0.0]).chain(at) {
                bytes.extend(f.to_le_bytes());
            }
        }
        let m = parse_motion(&bytes, &tree, &RIDER_FRAMES).unwrap();
        let key = |f: usize| *m.frames[0].iter().find(|k| k.frame == f).unwrap();
        assert_eq!(key(0).position, [0.0, 3.0, 0.0]);
        // The torso moves LwrTorso, relative to the pelvis and unturned.
        let lwr = key(1);
        assert!((lwr.position[1] - 0.2).abs() < 1e-5 && lwr.look[2] > 0.999);
        assert_eq!(key(4).position, [0.0; 3]);
        assert!((key(5).position[1] - 1.8).abs() < 1e-5);
        assert!(parse_motion(&bytes, &tree[..2], &RIDER_FRAMES).is_err());
        // The bike's motions key only its first two objects (bike.vut).
        let bike = hierarchy(b"[Object Hierarchy]\nBike,NONE,1,0,0,0,1,0,0,0,1,0,0,0\nHandleBars,Bike,1,0,0,0,1,0,0,0,1,0,3.6,1.1\nSwingArm,Bike,1,0,0,0,1,0,0,0,1,0,1.5,-0.5\n");
        let mut two = vec![1, 0, 0, 0, 2, 0, 0, 0];
        for at in [[0.0f32, 0.0, 0.0], [0.0, 3.6, 1.1]] {
            for f in [0.0f32, 0.0, 1.0, 0.0, 1.0, 0.0].into_iter().chain(at) {
                two.extend(f.to_le_bytes());
            }
        }
        let m = parse_motion(&two, &bike, &BIKE_FRAMES).unwrap();
        assert_eq!(m.frames[0].iter().map(|k| k.frame).collect::<Vec<_>>(), vec![0, 1]);
        assert!((m.frames[0][1].position[1] - 3.6).abs() < 1e-5);
        let list = motion_list("[GENERAL INFO]\nNumber_of_motions=1\n[MOTION 1]\nNAME=LeanR02\nVUE=LEANR02.vub\nFPS = 15\nFrameCount = 30\nLooping = no\n");
        assert_eq!(
            list,
            vec![(
                "LeanR02".to_string(),
                "LEANR02.vub".to_string(),
                15.0,
                false
            )]
        );
    }

    #[test]
    fn archive_entries() {
        let mut b = b"RES\0".to_vec();
        b.extend_from_slice(&1u32.to_le_bytes());
        let mut name = b"a.pal8".to_vec();
        name.resize(32, 0);
        b.extend_from_slice(&name);
        b.extend_from_slice(&48u32.to_le_bytes());
        b.extend_from_slice(&2u32.to_le_bytes());
        b.extend_from_slice(&[7, 9]);
        let e = res_entries(&b).unwrap();
        assert_eq!(e, vec![("a.pal8".to_string(), &[7u8, 9][..])]);
        assert!(res_entries(b"XYZ\0").is_err());
    }
}
