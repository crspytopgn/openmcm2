//! Monster trucks (an extra, `--monster-trucks`, off by default): Monster
//! Truck Madness 2 trucks are in the bike list, and the one picked is driven
//! in Practice and races, on every track, with that game's own truck
//! physics, as OpenPhotex (Apache-2.0, by Juan Pablo Utreras;
//! `vendor/openphotex`) has it: its springs, tyres, gearbox and engine.
//!
//! The trucks are read from POD archives, never shipped with the port:
//! the player's own MTM2 folder (`--mtm2-folder`, with any fan trucks added
//! to it), and the folder the launcher or the browser page fills when the
//! player asks ([`FOLDER`]): the MTM2 trial's four trucks and the eight
//! free trucks, each downloaded from where its makers keep it.
//!
//! A truck is the model `mtm_<truck file>.slt` here: its body, its four
//! tyres on hubs that steer and ride up and down, and its axles.

use mm2_formats::slb::{Frame, Lod, Material, Model, Surface};
use mm2_formats::trn::Terrain;
use mm2_physics::collision::World;
use openphotex::model::bin::{parse_bin, BinKind, BIN_UV_SCALE};
use mm2_formats::wav::Sound;
use openphotex::pod::{parse_pod_prefix, PodArchive, PodEntry};
use openphotex::texture::act::decode_act_palette;
use openphotex::texture::bundled_palettes::{bundled_palette, BundledPaletteId};
use openphotex::texture::palette_rank::{palette_candidates, PaletteCandidate, PaletteCandidateOptions, PaletteTextureKind};
use openphotex::texture::raw::{decode_raw_texture, raw_texture_side, DecodeRawTextureOptions, RawTextureFamily};
use openphotex::truck::manifest::{parse_truck_manifest, TruckManifest};
use openphotex::truck::mtm_trk::{MtmTrk, MTM_WHEEL_KEYS};
use openphotex_sim::mtm2::truck::controls::{apply_joystick, apply_keyboard, joystick_steer, rear_steer, ControlContext, JoystickInput, KeyInput};
use openphotex_sim::mtm2::truck::dynamics::{post_step_truck, step_truck, StepContext};
use openphotex_sim::mtm2::truck::params::{create_truck_params, Mtm2TruckGeometry, Mtm2TruckParams, Mtm2TruckSetup};
use openphotex_sim::mtm2::truck::state::{create_truck_state, Mtm2TruckState};
use openphotex_sim::mtm2::{Mtm2Ground, Mtm2Rules, SimRamp};
use std::cell::Cell;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};

use glam::Vec3;

/// The start of a truck's model name.
pub const PREFIX: &str = "mtm_";
/// The folder beside the saves the launcher puts downloaded trucks in.
pub const FOLDER: &str = "MTM2TRUCKS";
/// Where the browser page puts them (web/index.html).
pub const BROWSER_FOLDER: &str = "/mtm2";
/// The free trucks' archives, from openmtm2.github.io: used after the
/// game's own in the same folder.
const FREE_PODS: [&str; 2] = ["OTRUCKS2.POD", "OSOUND.POD"];
/// The simulation's fixed step, s (the game's 60 Hz).
const STEP: f64 = 1.0 / 60.0;
/// Slower than this, ft/s, holding the brake backs the truck up.
const CREEP: f64 = 4.0;
/// The tyre frames and hub frames, in the simulation's order: front
/// right, front left, rear right, rear left.
pub const HUBS: [&str; 4] = ["MtmHubFR", "MtmHubFL", "MtmHubRR", "MtmHubRL"];
pub const TYRES: [&str; 4] = ["MtmTyreFR", "MtmTyreFL", "MtmTyreRR", "MtmTyreRL"];
pub const AXLES: [&str; 2] = ["MtmAxleF", "MtmAxleR"];

/// Whether the extra is on.
pub fn on() -> bool {
    crate::tweaks::more().monster_trucks
}

/// Whether `model` is one of the trucks.
pub fn is_truck(model: &str) -> bool {
    model.trim().to_ascii_lowercase().starts_with(PREFIX)
}

/// The folders trucks are read from: the player's MTM2 folder first, then
/// the downloaded ones.
pub fn folders() -> Vec<PathBuf> {
    let mut out = Vec::new();
    let own = &crate::tweaks::more().mtm2_folder;
    if !own.is_empty() {
        out.push(PathBuf::from(own));
    }
    if cfg!(target_arch = "wasm32") {
        out.push(PathBuf::from(BROWSER_FOLDER));
    } else {
        out.push(mm2_settings::user_dir().join(FOLDER));
    }
    if let Some(extra) = std::env::var_os("MM2_MTM2_DIR") {
        out.push(PathBuf::from(extra));
    }
    out.into_iter().filter(|d| crate::fs::is_dir(d)).collect()
}

/// One archive: its directory, and the file it is read from.
struct Pod {
    path: PathBuf,
    archive: PodArchive,
    /// The whole file, once read (a browser reads it whole anyway).
    bytes: OnceLock<Option<Vec<u8>>>,
}

impl Pod {
    fn open(path: &Path) -> Option<Pod> {
        let archive = read_directory(path).map_err(|e| eprintln!("{}: {e}", path.display())).ok()?;
        Some(Pod { path: path.to_path_buf(), archive, bytes: OnceLock::new() })
    }

    fn read(&self, e: &PodEntry) -> Option<Vec<u8>> {
        let (from, len) = (e.offset as usize, e.length as usize);
        #[cfg(not(target_arch = "wasm32"))]
        if self.bytes.get().is_none() {
            use std::io::{Read, Seek, SeekFrom};
            let mut f = std::fs::File::open(&self.path).ok()?;
            f.seek(SeekFrom::Start(from as u64)).ok()?;
            let mut out = vec![0; len];
            f.read_exact(&mut out).ok()?;
            return Some(out);
        }
        let bytes = self.bytes.get_or_init(|| crate::fs::read(&self.path).ok()).as_ref()?;
        bytes.get(from..from + len).map(<[u8]>::to_vec)
    }
}

/// A POD's directory, read without the rest of it where the file allows.
fn read_directory(path: &Path) -> Result<PodArchive, String> {
    #[cfg(not(target_arch = "wasm32"))]
    {
        use std::io::Read;
        let size = std::fs::metadata(path).map_err(|e| e.to_string())?.len();
        let mut f = std::fs::File::open(path).map_err(|e| e.to_string())?;
        let mut head = vec![0; size.min(1 << 16) as usize];
        f.read_exact(&mut head).map_err(|e| e.to_string())?;
        let end = openphotex::pod::pod_directory_end(&head, size).min(size);
        if end as usize > head.len() {
            let mut rest = vec![0; end as usize - head.len()];
            f.read_exact(&mut rest).map_err(|e| e.to_string())?;
            head.extend(rest);
        }
        parse_pod_prefix(&head, size).map_err(|e| format!("{e:?}"))
    }
    #[cfg(target_arch = "wasm32")]
    {
        let bytes = crate::fs::read(path).map_err(|e| e.to_string())?;
        parse_pod_prefix(&bytes, bytes.len() as u64).map_err(|e| format!("{e:?}"))
    }
}

/// Every archive found, first ones winning, and one directory of them all
/// (for the palettes' search).
pub struct Pods {
    pods: Vec<Pod>,
    /// By normalised path: the archive and its entry.
    index: HashMap<String, (usize, usize)>,
    merged: PodArchive,
    /// The engine's sounds, read the first time a truck is driven.
    engine: std::sync::OnceLock<Option<Arc<EngineSounds>>>,
}

impl Pods {
    /// These archives and no others (a track's).
    pub fn only(files: &[PathBuf]) -> Pods {
        Pods::of(files.iter().filter_map(|p| Pod::open(p)).collect())
    }

    pub fn mount(folders: &[PathBuf]) -> Pods {
        let mut pods = Vec::new();
        for dir in folders {
            let mut files: Vec<PathBuf> = crate::fs::read_dir(dir)
                .map(|d| d.filter_map(|e| e.ok().map(|e| e.path())).collect())
                .unwrap_or_default();
            files.retain(|p| p.extension().is_some_and(|e| e.eq_ignore_ascii_case("pod")));
            // The folder's own POD.INI order first, then the rest by name.
            let listed = pod_ini(dir);
            files.sort_by_key(|p| {
                let name = p.file_name().map(|n| n.to_string_lossy().to_ascii_uppercase()).unwrap_or_default();
                // The free trucks' own sounds (OSOUND.POD) only where
                // the game's are missing: the trial's or the player's win.
                let stand_in = FREE_PODS.contains(&name.as_str());
                (listed.iter().position(|l| *l == name).unwrap_or(usize::MAX), stand_in, name)
            });
            // The free tracks' archives have no trucks (crate::mtm_tracks).
            files.retain(|p| !crate::mtm_tracks::is_track_pod(p));
            pods.extend(files.iter().filter_map(|p| Pod::open(p)));
        }
        let pods = Pods::of(pods);
        if !pods.pods.is_empty() {
            eprintln!("monster trucks: {} archives, {} files", pods.pods.len(), pods.merged.entries.len());
        }
        pods
    }

    fn of(pods: Vec<Pod>) -> Pods {
        let mut index = HashMap::new();
        let mut merged = PodArchive {
            format: pods.first().map_or(openphotex::pod::PodFormat::Pod1, |p| p.archive.format),
            comment: String::new(),
            entries: Vec::new(),
            byte_length: 0,
            directory_offset: 0,
            directory_end: 0,
            checksum: None,
            audit_count: None,
        };
        for (i, pod) in pods.iter().enumerate() {
            for (j, e) in pod.archive.entries.iter().enumerate() {
                if index.contains_key(&e.normalized_name) {
                    continue;
                }
                index.insert(e.normalized_name.clone(), (i, j));
                let mut e = e.clone();
                e.index = merged.entries.len();
                merged.entries.push(e);
            }
        }
        Pods { pods, index, merged, engine: std::sync::OnceLock::new() }
    }

    fn entry(&self, path: &str) -> Option<&PodEntry> {
        let &(i, j) = self.index.get(&normal(path))?;
        self.pods[i].archive.entries.get(j)
    }

    /// A file by its path in the archives (`MODELS\X.BIN`), any case.
    pub fn read(&self, path: &str) -> Option<Vec<u8>> {
        let &(i, j) = self.index.get(&normal(path))?;
        let pod = &self.pods[i];
        pod.read(&pod.archive.entries[j])
    }

    /// How long a file of the archives is, if it is there.
    pub fn entry_len(&self, path: &str) -> Option<usize> {
        self.entry(path).map(|e| e.length as usize)
    }

    /// `ART\<stem>.ACT`, or the game's METALCR2 where there is none.
    pub fn palette_named(&self, stem: &str) -> Option<Vec<u8>> {
        let stem = stem.rsplit_once('.').map_or(stem, |(s, _)| s);
        self.read(&format!("ART\\{stem}.ACT"))
            .or_else(|| self.read("ART\\METALCR2.ACT"))
            .and_then(|b| decode_act_palette(&b))
            .or_else(|| decode_act_palette(bundled_palette(BundledPaletteId::Metalcr2Mtm1)))
            .filter(|p| p.len() >= 768)
    }

    /// Each truck file (`TRUCK\<NAME>.TRK`), by name.
    fn truck_files(&self) -> Vec<String> {
        let mut out: Vec<String> = self
            .merged
            .entries
            .iter()
            .filter(|e| e.normalized_name.starts_with("TRUCK/") && e.normalized_name.ends_with(".TRK"))
            .map(|e| e.title.clone())
            .collect();
        out.sort();
        out
    }

    /// The palette a `.RAW` is drawn with, as the game finds it.
    fn palette(&self, texture: &str) -> Option<Vec<u8>> {
        let raw = self.entry(&format!("ART\\{texture}"));
        let options = PaletteCandidateOptions { origin: Some("MTM2".into()), automatic: Some(true), kind: PaletteTextureKind::Model, track_palette: false };
        for c in palette_candidates(&self.merged, texture, raw, &options) {
            let found = match c {
                PaletteCandidate::Bundled { bundled } | PaletteCandidate::PodMetadata { entry: None, bundled: Some(bundled), .. } => {
                    decode_act_palette(bundled_palette(bundled))
                }
                PaletteCandidate::PodMetadata { entry: Some(e), .. }
                | PaletteCandidate::SameStem { entry: e }
                | PaletteCandidate::Archive { entry: e }
                | PaletteCandidate::SameFolder { entry: e } => self.read(&e.normalized_name).and_then(|b| decode_act_palette(&b)),
                _ => None,
            };
            if let Some(p) = found.filter(|p| p.len() >= 768) {
                return Some(p);
            }
        }
        None
    }
}

/// MTM2's engine: its three loops (idle, running, on the gas) and the
/// gear changes into second and third.
pub struct EngineSounds {
    pub idle: Arc<Sound>,
    pub mid: Arc<Sound>,
    pub accel: Arc<Sound>,
    pub gears: [Option<Arc<Sound>>; 2],
}

impl Pods {
    /// `SOUND\<stem>.WAV`; a loop starts at its `.KLP`'s loop point
    /// (what comes before plays only once in MTM2, so is left out here).
    fn sound(&self, stem: &str, looped: bool) -> Option<Sound> {
        let mut sound = mm2_formats::wav::decode(&self.read(&format!("SOUND\\{stem}.WAV"))?).ok()?;
        if looped {
            let klp = self.read(&format!("SOUND\\{stem}.KLP")).and_then(|b| openphotex::mtm::sound::parse_klp(&b));
            if let Some(l) = klp.and_then(|k| k.loops.first().cloned()) {
                let ch = sound.channels.max(1) as usize;
                let frames = sound.frames();
                let start = (l.start.max(0.0) as usize).min(frames);
                let end = l.end.map_or(frames, |e| (e as usize).min(frames));
                if end > start + 1000 {
                    sound.samples = sound.samples[start * ch..end * ch].to_vec();
                }
            }
        }
        Some(sound)
    }

    pub fn engine(&self) -> Option<Arc<EngineSounds>> {
        self.engine
            .get_or_init(|| {
                let looped = |stem: &str| self.sound(stem, true).map(Arc::new);
                let sounds = EngineSounds {
                    idle: looped("STARTIDL")?,
                    mid: looped("M1-2-M2")?,
                    accel: looped("ACCEL3B")?,
                    gears: ["2NDGEAR", "3RDGEAR"].map(|g| self.sound(g, false).map(Arc::new)),
                };
                Some(Arc::new(sounds))
            })
            .clone()
    }
}

/// How loud and how fast each engine loop plays (OpenPhotex's
/// `engine_voices`, as MTM2 mixes them): idle fades out from 1000 to 3000
/// rpm, the running and on-the-gas loops share the rest by revs and gas.
/// (gain, rate) for idle, running and on the gas.
pub fn engine_mix(rpm: f32, throttle: f32, airborne: f32) -> [(f32, f32); 3] {
    let clamp = |v: f32, a: f32, b: f32| v.max(a).min(b);
    let f = (((airborne * 0.02 + 1.0) * rpm) / 3700.0).max(1e-3);
    let rate = if f >= 1.0 { 1.0 + 0.5 * (f - 1.0) } else { 1.0 / (1.0 + 0.5 * (1.0 / f - 1.0)) };
    let pitch = clamp(rate, 0.625, 1.6);
    let idle = if rpm < 1000.0 { 1.0 } else if rpm < 3000.0 { (rpm - 1000.0) * -0.0005 + 1.0 } else { 0.0 };
    let k = 0.97;
    let body = (1.0 - idle) * k * (rpm * 5e-5 + throttle * 0.3 + 0.55);
    let taper = if rpm < 2000.0 { 1.0 } else if rpm < 7000.0 { (rpm - 2000.0) * -0.00016 + 1.0 } else { 0.2 };
    let accel = clamp(taper * throttle * 0.8 + (rpm - 5500.0) * 0.000363636, 0.0, 1.0);
    [(idle * k, 1.0), ((accel * -0.95 + 1.0) * body, pitch), ((accel * 0.8 + 0.2) * body, pitch * 0.65)]
}

/// `MODELS\x.bin` as the archives' key, `MODELS/X.BIN`.
fn normal(path: &str) -> String {
    openphotex::pod::normalize_pod_path(path)
}

/// The archive names a folder's `POD.INI` lists, upper case.
fn pod_ini(dir: &Path) -> Vec<String> {
    let Some(text) = ["POD.INI", "pod.ini", "Pod.ini"].iter().find_map(|n| crate::fs::read(dir.join(n)).ok()) else {
        return Vec::new();
    };
    String::from_utf8_lossy(&text)
        .lines()
        .map(|l| l.trim().rsplit(['\\', '/']).next().unwrap_or("").to_ascii_uppercase())
        .filter(|l| l.ends_with(".POD"))
        .collect()
}

static PODS: Mutex<Option<Arc<Pods>>> = Mutex::new(None);

/// The archives, read once.
pub fn pods() -> Arc<Pods> {
    let mut held = PODS.lock().unwrap_or_else(|e| e.into_inner());
    held.get_or_insert_with(|| {
        #[cfg(target_arch = "wasm32")]
        unpack_trial_in_browser();
        Arc::new(Pods::mount(&folders()))
    })
    .clone()
}

/// Where the browser page keeps the MTM2 trial it downloaded
/// (web/index.html): the Internet Archive's zip, as it came.
#[cfg(target_arch = "wasm32")]
const TRIAL_ZIP: &str = "/mtm2/MtM2trial.zip";

/// In a browser: the trial's trucks archive, unpacked from the zip the
/// page kept into `/mtm2` for this visit.
#[cfg(target_arch = "wasm32")]
fn unpack_trial_in_browser() {
    let pod = format!("{BROWSER_FOLDER}/{}", mm2_formats::mtm2_trial::TRUCKS);
    if !crate::fs::is_file(TRIAL_ZIP) || crate::fs::is_file(&pod) {
        return;
    }
    match crate::fs::read(TRIAL_ZIP).map_err(|e| e.to_string()).and_then(|zip| mm2_formats::mtm2_trial::unpack(&zip).map_err(|e| e.to_string())) {
        Ok(pods) => {
            for (name, bytes) in pods {
                crate::fs::put_game(format!("{BROWSER_FOLDER}/{name}"), &bytes);
            }
        }
        Err(e) => eprintln!("the MTM2 trial: {e}"),
    }
}

/// One truck to drive.
#[derive(Debug, Clone)]
pub struct Truck {
    /// Its model's name here, `mtm_<file>.slt`.
    pub model: String,
    /// What the game calls it.
    pub name: String,
}

/// Every truck the archives hold whose body is there too.
pub fn trucks() -> Vec<Truck> {
    let pods = pods();
    pods.truck_files()
        .into_iter()
        .filter_map(|file| {
            let trk = manifest(&pods, &file)?;
            let body = trk.truck_model_base_name.as_deref().filter(|b| !b.is_empty())?;
            pods.entry(&model_path(body))?;
            let stem = file.rsplit_once('.').map_or(file.as_str(), |(s, _)| s);
            let model = format!("{PREFIX}{}.slt", stem.to_ascii_lowercase());
            let name = trk.truck_name.trim();
            let name = if name.is_empty() { stem } else { name }.to_string();
            Some(Truck { model, name })
        })
        .collect()
}

/// A truck for each of `n` rivals of the player's `mine`, all different
/// while they last.
pub fn rivals(mine: &str, n: usize) -> Vec<String> {
    let all = trucks();
    let from = all.iter().position(|t| t.model.eq_ignore_ascii_case(mine)).unwrap_or(0);
    (1..=n).filter_map(|k| Some(all.get((from + k) % all.len().max(1))?.model.clone())).collect()
}

/// The truck file a model name is (`mtm_execute.slt` is `EXECUTE.TRK`).
fn file_of(model: &str) -> Option<String> {
    let low = model.trim().to_ascii_lowercase();
    let low = low.rsplit(['\\', '/']).next().unwrap_or(&low);
    let rest = low.strip_prefix(PREFIX)?;
    let stem = rest.rsplit_once('.').map_or(rest, |(s, _)| s);
    Some(format!("{}.TRK", stem.to_ascii_uppercase()))
}

fn manifest(pods: &Pods, file: &str) -> Option<MtmTrk> {
    let bytes = pods.read(&format!("TRUCK\\{file}"))?;
    match parse_truck_manifest(&bytes, Some(file)) {
        Ok(TruckManifest::Mtm(m)) => Some(m),
        Ok(_) => None,
        Err(e) => {
            eprintln!("{file}: {e}");
            None
        }
    }
}

fn model_path(name: &str) -> String {
    let base = name.trim().rsplit(['\\', '/']).next().unwrap_or("").to_ascii_uppercase();
    if base.ends_with(".BIN") {
        format!("MODELS\\{base}")
    } else {
        format!("MODELS\\{base}.BIN")
    }
}

/// A truck's wheel centres from its file, body feet: FR, FL, RR, RL.
fn anchors(trk: &MtmTrk) -> Vec<[f64; 3]> {
    MTM_WHEEL_KEYS
        .iter()
        .map(|key| trk.wheel_anchors.0.iter().find(|(k, _)| k == key).map_or([0.0; 3], |(_, v)| [v.x, v.y, v.z]))
        .collect()
}

/// The corners of a truck's body, which keep it off the ground when it
/// rolls. Some fan-made trucks (the Carolina Jeep) leave them all at the
/// middle, where a hit has nothing to turn on and the truck's place comes
/// out as not a number: those get a plain body's, over their own wheels.
fn hull(trk: &MtmTrk) -> Vec<[f64; 3]> {
    let own: Vec<[f64; 3]> = trk.scrape_points.iter().map(|v| [v.x, v.y, v.z]).collect();
    if own.iter().any(|p| p.iter().any(|v| v.abs() > 0.1)) {
        return own;
    }
    let (front, back) = anchors(trk).iter().fold((0.0f64, 0.0f64), |(f, b), a| (f.max(a[2]), b.min(a[2])));
    let (front, back) = (front + 2.8, back - 3.0);
    [(3.4, 0.0, front), (3.4, 2.2, front), (2.6, 5.2, 2.1), (2.6, 5.2, -0.8), (3.4, 2.8, back), (3.4, 0.0, back)]
        .into_iter()
        .flat_map(|(x, y, z)| [[-x, y, z], [x, y, z]])
        .collect()
}

/// The simulation's figures for truck `model`, and its name.
pub fn spec(model: &str) -> Option<(Mtm2TruckParams, String)> {
    let pods = pods();
    let trk = manifest(&pods, &file_of(model)?)?;
    let geometry = Mtm2TruckGeometry {
        wheel_anchors: Some(anchors(&trk)),
        scrape_points: Some(hull(&trk)),
        tire_radius_ft: None,
        tire_width_ft: None,
    };
    // A player's truck as the game sets one up out of the box: the
    // Garage's middle settings, an automatic gearbox, on Intermediate.
    let setup = Mtm2TruckSetup {
        transfer_setting: None,
        suspension: Some(1),
        tire_cut: Some(1),
        difficulty: Some(1),
        cpu: Some(false),
        auto_shift: Some(true),
        sonic_track: Some(false),
    };
    Some((create_truck_params(&geometry, &setup), trk.truck_name.trim().to_string()))
}

/// How high truck `model`'s body stands over level ground at rest, ft.
pub fn lift(model: &str) -> f32 {
    spec(model).map_or(6.0, |(p, _)| rest_lift(&p) as f32)
}

fn rest_lift(p: &Mtm2TruckParams) -> f64 {
    (-p.hubs.iter().map(|h| h[1]).fold(f64::MAX, f64::min) + p.tire_radius_ft - p.sag_ft).max(0.0)
}

/// A model's triangles, in the game's axes (feet, y up, z forward): each
/// group's texture (or flat colour), positions and texture coordinates.
pub struct Part {
    pub groups: Vec<(Look, Vec<[f32; 3]>, Vec<[f32; 2]>)>,
    /// Each corner's normal, smoothed as MTM2's remake does (below).
    pub normals: Vec<Vec<[f32; 3]>>,
}

/// The crease past which faces meeting at a corner keep their own
/// normals: rounded panels and tyres look smooth, edges stay sharp.
const CREASE_DEGREES: f32 = 60.0;

/// Each corner's normal over the faces that meet at its place (area
/// weighted), leaving out faces bent past the crease from its own
/// (OpenPhotex's `smooth_normals`).
fn smooth_normals(groups: &[(Look, Vec<[f32; 3]>, Vec<[f32; 2]>)]) -> Vec<Vec<[f32; 3]>> {
    let cos_crease = CREASE_DEGREES.to_radians().cos();
    let key = |p: [f32; 3]| p.map(|v| (v * 1000.0).round() as i64);
    let face = |t: &[[f32; 3]]| {
        let (a, b, c) = (Vec3::from(t[0]), Vec3::from(t[1]), Vec3::from(t[2]));
        (b - a).cross(c - a)
    };
    let mut at: HashMap<[i64; 3], Vec<Vec3>> = HashMap::new();
    for g in groups {
        for t in g.1.chunks_exact(3) {
            let n = face(t);
            for p in t {
                at.entry(key(*p)).or_default().push(n);
            }
        }
    }
    groups
        .iter()
        .map(|g| {
            g.1.chunks_exact(3)
                .flat_map(|t| {
                    let own = face(t);
                    let flat = own.normalize_or(Vec3::Y);
                    t.iter()
                        .map(|p| {
                            if own.length_squared() == 0.0 {
                                return flat.to_array();
                            }
                            let sum: Vec3 = at[&key(*p)]
                                .iter()
                                .filter(|o| o.length_squared() > 0.0 && own.normalize().dot(o.normalize()) >= cos_crease)
                                .sum();
                            sum.normalize_or(flat).to_array()
                        })
                        .collect::<Vec<_>>()
                })
                .collect()
        })
        .collect()
}

#[derive(Debug, Clone, PartialEq)]
pub enum Look {
    Texture(String, bool),
    Flat([u8; 3]),
}

pub fn read_part(pods: &Pods, name: &str) -> Option<Part> {
    let bytes = pods.read(&model_path(name))?;
    let mut bin = parse_bin(&bytes).ok()?;
    // A moving model only names its frames: stand it as the first one.
    if bin.kind == BinKind::Animated {
        let first = bin.frame_names.iter().find_map(|n| pods.read(&model_path(n)))?;
        bin = parse_bin(&first).ok()?;
    }
    if bin.kind != BinKind::Mrgl || !bin.vertex_list_valid {
        return None;
    }
    let magnify = bin.magnify_records.last().copied().or(bin.magnify).filter(|&m| m != 0).unwrap_or(65536) as f64;
    let scale = 65536.0 / (magnify * 128.0);
    let verts: Vec<[f32; 3]> = bin.vertices.chunks_exact(3).map(|w| [w[0], w[1], w[2]].map(|v| ((v >> 1) as f64 * scale) as f32)).collect();
    let mut groups: Vec<(Look, Vec<[f32; 3]>, Vec<[f32; 2]>)> = Vec::new();
    for face in &bin.faces {
        let idx = &face.vertex_indices;
        if idx.len() < 3 || idx.iter().any(|&i| i < 0 || i as usize >= verts.len()) {
            continue;
        }
        let texture = face.texture_name.trim().to_ascii_uppercase();
        let look = if face.opcode == 0x19 || texture.is_empty() {
            let c = face.solid_color as u32;
            Look::Flat([(c >> 16) as u8, (c >> 8) as u8, c as u8])
        } else {
            let flags = face.material.and_then(|m| bin.materials.get(m)).map(|m| m.flags);
            let cutout = match flags {
                Some(f) => f & (openphotex::model::bin::mrglmat::ALPHATEST | openphotex::model::bin::mrglmat::TEXSOLID) != 0,
                None => [0x11, 0x33].contains(&face.opcode),
            };
            Look::Texture(texture, cutout)
        };
        let g = match groups.iter().position(|g| g.0 == look) {
            Some(g) => g,
            None => {
                groups.push((look, Vec::new(), Vec::new()));
                groups.len() - 1
            }
        };
        let uv = |k: usize| {
            [
                (face.u.get(k).copied().unwrap_or(0) as f64 / BIN_UV_SCALE) as f32,
                (face.v.get(k).copied().unwrap_or(0) as f64 / BIN_UV_SCALE) as f32,
            ]
        };
        for t in 1..idx.len() - 1 {
            for k in [0, t, t + 1] {
                groups[g].1.push(verts[idx[k] as usize]);
                groups[g].2.push(uv(k));
            }
        }
    }
    let normals = smooth_normals(&groups);
    Some(Part { groups, normals })
}

/// A flat-coloured model's triangles seen from the front, by colour.
pub fn flat_shapes(pods: &Pods, name: &str) -> Vec<([u8; 3], Vec<[f32; 2]>)> {
    read_part(pods, name)
        .map(|p| {
            p.groups
                .into_iter()
                .map(|(look, at, _)| (if let Look::Flat(c) = look { c } else { [255; 3] }, at.iter().map(|p| [p[0], p[1]]).collect()))
                .collect()
        })
        .unwrap_or_default()
}

/// A texture of the archives, RGBA, with its size.
pub fn texture(pods: &Pods, name: &str, cutout: bool) -> Option<(u32, u32, Vec<u8>)> {
    let stem = name.rsplit(['\\', '/']).next().unwrap_or(name);
    let stem = stem.rsplit_once('.').map_or(stem, |(s, _)| s).to_ascii_uppercase();
    let raw_name = format!("{stem}.RAW");
    let raw = pods.read(&format!("ART\\{raw_name}"))?;
    if raw_texture_side(raw.len(), RawTextureFamily::Classic) == 0 {
        return None;
    }
    let palette = pods.palette(&raw_name)?;
    let image = decode_raw_texture(&raw, &palette, DecodeRawTextureOptions { family: RawTextureFamily::Classic, cutout }).ok()?;
    Some((image.width as u32, image.height as u32, image.rgba))
}

/// Truck `model` for drawing, and its pictures by the names its materials
/// give them.
pub fn model(stem: &str) -> Option<(Model, Vec<(String, crate::hires::Image)>)> {
    let file = file_of(stem)?;
    let pods = pods();
    let trk = manifest(&pods, &file)?;
    let (params, _) = spec(stem)?;
    let body = read_part(&pods, trk.truck_model_base_name.as_deref()?)?;
    let tyre_base = trk.tire_model_base_name.clone().unwrap_or_default();
    // A tyre for each corner: Community Patch 3's own per corner, else
    // the game's left and right ones, else one tyre for all four.
    // A fan truck may name tyres of the full game the player hasn't got:
    // then the first tyres the archives have.
    let spare = pods
        .merged
        .entries
        .iter()
        .find(|e| e.normalized_name.starts_with("MODELS/") && e.normalized_name.ends_with("16L.BIN"))
        .map(|e| e.title.trim_end_matches("16L.BIN").to_string());
    let corner = |i: usize| {
        let (own, side) = [("16FR", "16R"), ("16FL", "16L"), ("16RR", "16R"), ("16RL", "16L")][i];
        let of = |base: &str| {
            read_part(&pods, &format!("{base}{own}"))
                .or_else(|| read_part(&pods, &format!("{base}{side}")))
                .or_else(|| read_part(&pods, base))
        };
        of(&tyre_base).or_else(|| spare.as_deref().and_then(of))
    };
    let axle = trk.axle_model_name.as_deref().and_then(|a| read_part(&pods, a));
    let identity = |at: [f32; 3]| {
        let mut m = [1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0];
        m[12..15].copy_from_slice(&at);
        m
    };
    let hubs: [[f32; 3]; 4] = params.draw_hubs.map(|h| h.map(|v| v as f32));
    let axle_at = |front: bool| {
        let (a, b) = if front { (hubs[0], hubs[1]) } else { (hubs[2], hubs[3]) };
        [(a[0] + b[0]) / 2.0, (a[1] + b[1]) / 2.0, (a[2] + b[2]) / 2.0]
    };
    let mut frames = vec![Frame { name: "MtmBody".into(), matrix: identity([0.0; 3]), parent: None }];
    for (i, hub) in hubs.iter().enumerate() {
        frames.push(Frame { name: HUBS[i].into(), matrix: identity(*hub), parent: Some(0) });
    }
    for i in 0..4 {
        frames.push(Frame { name: TYRES[i].into(), matrix: identity([0.0; 3]), parent: Some(1 + i) });
    }
    for (k, front) in [true, false].into_iter().enumerate() {
        frames.push(Frame { name: AXLES[k].into(), matrix: identity(axle_at(front)), parent: Some(0) });
    }
    let mut materials: Vec<Material> = Vec::new();
    let mut images: Vec<(String, crate::hires::Image)> = Vec::new();
    let mut surfaces: Vec<Surface> = Vec::new();
    let low = stem.trim().to_ascii_lowercase();
    let mut add = |part: &Part, frame: usize, at: [f32; 3]| {
        for ((look, pos, uv), smooth) in part.groups.iter().zip(&part.normals) {
            let (texture, colour) = match look {
                Look::Texture(name, cutout) => {
                    let key = format!("mtm:{low}:{}", name.to_ascii_lowercase());
                    if !images.iter().any(|(n, _)| *n == key) {
                        let Some((w, h, rgba)) = texture(&pods, name, *cutout) else {
                            eprintln!("{file}: no picture {name}");
                            continue;
                        };
                        images.push((key.clone(), crate::freepack::image(w, h, &rgba)));
                    }
                    (key, [255, 255, 255, 255])
                }
                Look::Flat(c) => (String::new(), [c[2], c[1], c[0], 255]),
            };
            let material = match materials.iter().position(|m| m.texture == texture) {
                Some(m) => m,
                None => {
                    materials.push(Material { texture, pbr: None });
                    materials.len() - 1
                }
            };
            // At most 65536 corners a surface.
            for ((chunk, uvs), normals) in pos.chunks(65535 / 3 * 3).zip(uv.chunks(65535 / 3 * 3)).zip(smooth.chunks(65535 / 3 * 3)) {
                let positions: Vec<[f32; 3]> = chunk.iter().map(|p| [p[0] + at[0], p[1] + at[1], p[2] + at[2]]).collect();
                let normals = normals.to_vec();
                let n = positions.len();
                surfaces.push(Surface {
                    positions,
                    normals,
                    uvs: uvs.iter().map(|t| [t[0], 1.0 - t[1]]).collect(),
                    colors: vec![colour; n],
                    faces: (0..n as u16 / 3).map(|t| [t * 3, t * 3 + 1, t * 3 + 2]).collect(),
                    materials: vec![material as u32],
                    groups: vec![(frame as u32, 0)],
                });
            }
        }
    };
    add(&body, 0, [0.0; 3]);
    for (i, hub) in hubs.iter().enumerate() {
        if let Some(t) = corner(i) {
            add(&t, 5 + i, *hub);
        }
    }
    if let Some(a) = &axle {
        add(a, 9, axle_at(true));
        add(a, 10, axle_at(false));
    }
    Some((Model { frames, materials, lods: vec![Lod { surfaces }] }, images))
}

/// The ground under a truck: the track's terrain and the solid objects on
/// it (ramps, bridges), all as the game's dirt.
struct Ground<'a> {
    terrain: &'a Terrain,
    world: &'a World,
    statics: usize,
    /// Where the probes look down from: a little over the truck.
    above: Cell<f32>,
    /// The freestyle's handling in the air.
    tricks: bool,
}

impl Mtm2Ground for Ground<'_> {
    fn height(&self, x: f64, z: f64) -> f64 {
        crate::traffic::ground_at(self.terrain, self.world, self.statics, x as f32, z as f32, Some(self.above.get())).0 as f64
    }
    fn normal(&self, x: f64, z: f64, out: &mut [f64; 3]) {
        let n = crate::traffic::ground_at(self.terrain, self.world, self.statics, x as f32, z as f32, Some(self.above.get())).1;
        *out = [n.x as f64, n.y as f64, n.z as f64];
    }
    fn surface(&self, _x: f64, _y: f64, _z: f64) -> i32 {
        // Dirt (type 2), no sinking.
        200
    }
    fn water_level_ft(&self) -> Option<f64> {
        None
    }
    fn weather(&self) -> i32 {
        0
    }
    fn ramps(&self) -> &[SimRamp] {
        &[]
    }
    fn rules(&self) -> Option<&Mtm2Rules> {
        static TRICKS: OnceLock<Mtm2Rules> = OnceLock::new();
        // Enough to flip and spin a truck on purpose in Truck Freestyle.
        self.tricks.then(|| {
            TRICKS.get_or_init(|| Mtm2Rules {
                air_pitch_control: Some(5.0),
                air_rotation_damping: Some(0.25),
                ground_yaw_damping: Some(0.5),
                ..openphotex_sim::mtm2::constants::MTM2_RULES.clone()
            })
        })
    }
    fn at_pose(&self, pos: &[f64; 3], _matrix: &[f64; 9]) {
        self.above.set(pos[1] as f32 + 12.0);
    }
}

/// How far a trigger moves before it counts.
const TRIGGER_DEAD: f32 = 0.05;
/// The front wheels' lock, rad.
const STEER_LOCK: f64 = openphotex_sim::mtm2::constants::CONTROLS.steer_lock;

/// The skill setting whose grip the tyres have: MTM2's Rookie, where pulling
/// away or braking takes nothing off the grip across. On its factory
/// Intermediate a truck turned with the gas down slides half as long again,
/// too much on this game's rougher ground.
const GRIP_RULE: i32 = openphotex_sim::mtm2::constants::difficulty::ROOKIE;

/// What the driver is holding. MTM2 moves the pedals and the wheels over
/// time itself while a key is down, so it is given the keys as they are:
/// eased first by the bike's own rule, a turn came a third of a second
/// late and then went to full lock at once.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Hands {
    pub gas: bool,
    pub brake: bool,
    pub left: bool,
    pub right: bool,
    /// Gear up and down.
    pub shift: (bool, bool),
    /// The stick off its middle, -1..1 (right above 0), as it stands: the
    /// game's curve goes on here.
    pub stick: Option<f32>,
    /// The left and right triggers, 0..1.
    pub triggers: [f32; 2],
}

/// A truck being driven.
#[derive(Debug, Clone)]
pub struct Ride {
    /// Its model's name (`mtm_<file>.slt`).
    pub model: String,
    pub state: Mtm2TruckState,
    pub params: Mtm2TruckParams,
    /// Time not yet run, s.
    owed: f64,
    shift: (bool, bool),
    /// Whether the stick steered it last.
    on_stick: bool,
    /// Its speed on a tape's last frame, ft/s.
    taped: f32,
    /// Its pose a step ago, for drawing between steps.
    last: (Vec3, Vec3, Vec3),
    /// Gas and brake tip it in the air, and it spins more freely
    /// (a freestyle).
    pub tricks: bool,
}

impl Ride {
    /// Truck `model` standing at `at`, facing `forward`.
    pub fn new(model: &str, at: Vec3, forward: Vec3) -> Option<Ride> {
        let (params, _) = spec(model)?;
        let heading = (forward.x as f64).atan2(forward.z as f64);
        // Its wheels on the ground: the body stands its hubs' height up.
        let pos = [at.x as f64, at.y as f64 + rest_lift(&params) + 0.5, at.z as f64];
        let state = create_truck_state(&pos, heading, openphotex_sim::mtm2::gear::FIRST, Some(&params));
        let mut ride = Ride { model: model.to_string(), state, params, owed: 0.0, shift: (false, false), on_stick: false, taped: 0.0, last: Default::default(), tricks: false };
        ride.last = ride.pose();
        Some(ride)
    }

    /// Runs it on by `dt` under the driver's `hands`.
    pub fn update(&mut self, hands: &Hands, terrain: &Terrain, world: &World, statics: usize, dt: f32) {
        self.run(hands, &Ground { terrain, world, statics, above: Cell::new(self.state.pos[1] as f32 + 12.0), tricks: self.tricks }, dt);
    }

    /// The same truck set down afresh as `at`.
    pub fn replace(&mut self, at: Ride) {
        *self = Ride { tricks: self.tricks, ..at };
    }

    fn run(&mut self, hands: &Hands, ground: &dyn Mtm2Ground, dt: f32) {
        self.owed = (self.owed + dt as f64).min(0.25);
        // A shift asks once, on the key's press.
        let shift = hands.shift;
        let edge = (shift.0 && !self.shift.0, shift.1 && !self.shift.1);
        self.shift = shift;
        // A stick let go steers straight on; a key takes over from it.
        let keyed = hands.left || hands.right;
        let stick = hands.stick.or((self.on_stick && !keyed).then_some(0.0));
        self.on_stick = hands.stick.is_some();
        let pulled = hands.triggers.iter().any(|&t| t > TRIGGER_DEAD);
        let mut first = true;
        while self.owed >= STEP {
            self.owed -= STEP;
            self.last = self.pose();
            let s = &mut self.state;
            // MTM2 goes into reverse once the brake has stopped the truck
            // dead, which one creeping down a slope or against a wall
            // never is: a walking pace counts as stopped here.
            let forward_speed = if s.bvel[2] < CREEP { s.bvel[2].min(0.0) } else { s.bvel[2] };
            let ctx = ControlContext { dt: STEP, auto_shift: self.params.auto_shift, forward_speed, ..Default::default() };
            let keys = KeyInput {
                accelerate: hands.gas,
                brake: hands.brake,
                left: hands.left,
                right: hands.right,
                shift_up: first && edge.0,
                shift_down: first && edge.1,
            };
            apply_keyboard(&mut s.controls, &keys, &ctx);
            // A pad's triggers and stick go straight to the pedals and the
            // wheels, as MTM2's joystick does.
            if pulled {
                let [brake, gas] = hands.triggers.map(|t| t as f64);
                let (steer, rear) = (s.controls.steer, s.controls.rear_steer);
                let j = JoystickInput { x: 0.0, y: brake - gas, dead_zone: Some(TRIGGER_DEAD as f64), ..Default::default() };
                apply_joystick(&mut s.controls, &j, &ctx);
                (s.controls.steer, s.controls.rear_steer) = (steer, rear);
            }
            if let Some(x) = stick {
                s.controls.steer = (x.signum() as f64) * joystick_steer(x as f64, &ctx) * STEER_LOCK;
                s.controls.rear_steer = rear_steer(s.controls.steer, false);
            }
            first = false;
            let step = StepContext::new(ground, true, GRIP_RULE, false);
            ground.at_pose(&s.pos, &s.matrix);
            step_truck(s, &self.params, &step, STEP);
            post_step_truck(s, &self.params, ground, STEP);
        }
    }

    /// Where it is: its body's middle, and its forward and up, game axes.
    pub fn pose(&self) -> (Vec3, Vec3, Vec3) {
        let m = &self.state.matrix;
        let v = |a: f64, b: f64, c: f64| Vec3::new(a as f32, b as f32, c as f32);
        (v(self.state.pos[0], self.state.pos[1], self.state.pos[2]), v(m[2], m[5], m[8]), v(m[1], m[4], m[7]))
    }

    /// Where to draw it: between its last two steps by the time not yet
    /// run, so it moves evenly at any frame rate.
    pub fn seen(&self) -> (Vec3, Vec3, Vec3) {
        let (a, b) = (self.last, self.pose());
        // Set down somewhere else.
        if a.0.distance(b.0) > 20.0 {
            return b;
        }
        let t = (self.owed / STEP).clamp(0.0, 1.0) as f32;
        let forward = a.1.lerp(b.1, t).normalize_or(b.1);
        let up = a.2.lerp(b.2, t);
        (a.0.lerp(b.0, t), forward, (up - forward * up.dot(forward)).normalize_or(b.2))
    }

    /// How high its body stands over the ground at rest, ft.
    pub fn lift(&self) -> f32 {
        rest_lift(&self.params) as f32
    }

    /// Puts it where a tape has it: `place` the ground under its middle,
    /// going at `velocity`. Its wheels roll with it, and its engine turns
    /// over about as fast as it would there.
    pub fn play(&mut self, place: glam::Mat4, velocity: Vec3, dt: f32) {
        let [x, y, z] = [place.x_axis, place.y_axis, place.z_axis].map(|a| a.truncate().normalize_or_zero());
        let at = place.w_axis.truncate() + y * self.lift();
        self.state.matrix = [x.x, y.x, z.x, x.y, y.y, z.y, x.z, y.z, z.z].map(|v| v as f64);
        self.push(at, velocity);
        self.owed = 0.0;
        self.last = self.pose();
        let speed = velocity.dot(z);
        let faster = speed > self.taped + 0.02;
        self.taped = speed;
        for t in &mut self.state.tires {
            t.angle += (speed * dt) as f64 / self.params.tire_radius_ft;
        }
        let s = &mut self.state;
        s.rpm = 1000.0 + (speed.abs() as f64 * 60.0).min(4500.0);
        s.controls.throttle = if faster { 1.0 } else { 0.2 };
    }

    /// The front wheels' steer, rad, right above 0.
    pub fn steer(&self) -> f32 {
        self.state.controls.steer as f32
    }

    /// Moves it to `at` going at `velocity` (game axes), as a wall it ran
    /// into puts it back.
    pub fn push(&mut self, at: Vec3, velocity: Vec3) {
        let m = self.state.matrix;
        let v = [velocity.x as f64, velocity.y as f64, velocity.z as f64];
        self.state.bvel = [
            m[0] * v[0] + m[3] * v[1] + m[6] * v[2],
            m[1] * v[0] + m[4] * v[1] + m[7] * v[2],
            m[2] * v[0] + m[5] * v[1] + m[8] * v[2],
        ];
        self.state.pos = [at.x as f64, at.y as f64, at.z as f64];
        self.state.prev_pos = self.state.pos;
    }

    /// Its velocity, ft/s, game axes.
    pub fn velocity(&self) -> Vec3 {
        let (m, b) = (&self.state.matrix, &self.state.bvel);
        Vec3::new(
            (m[0] * b[0] + m[1] * b[1] + m[2] * b[2]) as f32,
            (m[3] * b[0] + m[4] * b[1] + m[5] * b[2]) as f32,
            (m[6] * b[0] + m[7] * b[1] + m[8] * b[2]) as f32,
        )
    }

    /// Each wheel now: how far its hub has moved from where it is drawn
    /// at rest (body axes), its steer and its roll, rad.
    pub fn wheels(&self) -> [(Vec3, f32, f32); 4] {
        std::array::from_fn(|i| {
            let t = &self.state.tires[i];
            let rest = self.params.hubs[i];
            let slide = Vec3::new(0.0, (t.hub[1] - rest[1]) as f32, 0.0);
            let steer = if i < 2 { self.state.controls.steer } else { self.state.controls.rear_steer };
            (slide, steer as f32, t.angle as f32)
        })
    }

    /// How much each spring is squashed, 0..1, for the landing sounds.
    pub fn springs(&self) -> [f32; 4] {
        std::array::from_fn(|i| if self.state.tires[i].on_ground { (self.state.tires[i].compression as f32 / 1.5).clamp(0.01, 1.0) } else { 0.0 })
    }

    /// The engine's speed, rpm.
    pub fn rpm(&self) -> f32 {
        self.state.rpm as f32
    }

    /// The gear it is in (the simulation's numbering).
    pub fn gear(&self) -> i32 {
        self.state.controls.gear
    }

    /// The gas, 0 to 1.
    pub fn throttle(&self) -> f32 {
        self.state.controls.throttle.clamp(0.0, 1.0) as f32
    }

    /// Wheels off the ground, 0 to 4.
    pub fn airborne(&self) -> f32 {
        self.state.tires.iter().filter(|t| !t.on_ground).count() as f32
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Level ground of the game's dirt.
    struct Flat;

    impl Mtm2Ground for Flat {
        fn height(&self, _x: f64, _z: f64) -> f64 {
            0.0
        }
        fn normal(&self, _x: f64, _z: f64, out: &mut [f64; 3]) {
            *out = [0.0, 1.0, 0.0];
        }
        fn surface(&self, _x: f64, _y: f64, _z: f64) -> i32 {
            200
        }
        fn water_level_ft(&self) -> Option<f64> {
            None
        }
        fn weather(&self) -> i32 {
            0
        }
        fn ramps(&self) -> &[SimRamp] {
            &[]
        }
        fn rules(&self) -> Option<&Mtm2Rules> {
            None
        }
    }

    /// A truck of the game's usual build going `speed` ft/s.
    fn truck(speed: f64) -> Ride {
        let setup = Mtm2TruckSetup {
            transfer_setting: None,
            suspension: Some(1),
            tire_cut: Some(1),
            difficulty: Some(1),
            cpu: Some(false),
            auto_shift: Some(true),
            sonic_track: Some(false),
        };
        let geometry = Mtm2TruckGeometry { wheel_anchors: None, scrape_points: None, tire_radius_ft: None, tire_width_ft: None };
        let params = create_truck_params(&geometry, &setup);
        let state = create_truck_state(&[0.0, rest_lift(&params), 0.0], 0.0, openphotex_sim::mtm2::gear::FIRST, Some(&params));
        let mut r = Ride { model: String::new(), state, params, owed: 0.0, shift: (false, false), on_stick: false, taped: 0.0, last: Default::default(), tricks: false };
        let gas = Hands { gas: true, ..Default::default() };
        for _ in 0..3600 {
            if r.state.bvel[2] >= speed {
                break;
            }
            r.run(&gas, &Flat, 1.0 / 60.0);
        }
        r
    }

    /// A fan-made truck whose body's corners are all at its middle gets a
    /// plain body, and rolls over without its place becoming nonsense.
    #[test]
    fn a_truck_with_no_body_corners_gets_some() {
        let file = |corner: &str| {
            let mut text = String::from("MTM2 truckName\nJeep\n");
            for i in 1..=12 {
                text += &format!("Scrape point {i} body axis x,y,z\n{corner}\n");
            }
            match parse_truck_manifest(text.as_bytes(), Some("JEEP.TRK")) {
                Ok(TruckManifest::Mtm(m)) => m,
                other => panic!("{other:?}"),
            }
        };
        let plain = hull(&file("0,0,0"));
        assert_eq!(plain.len(), 12);
        assert!(plain.iter().all(|p| p[0].abs() > 1.0));
        assert_eq!(hull(&file("1,2,3")), vec![[1.0, 2.0, 3.0]; 12]);

        // Dropped on its roof.
        let mut r = truck(0.0);
        r.params.scrape_points = plain;
        r.state.pos[1] = 6.0;
        for k in [0, 1, 3, 4, 6, 7] {
            r.state.matrix[k] = -r.state.matrix[k];
        }
        for _ in 0..240 {
            r.run(&Hands::default(), &Flat, 1.0 / 60.0);
        }
        assert!(r.state.pos.iter().all(|v| v.is_finite()), "{:?}", r.state.pos);
    }

    #[test]
    fn a_held_key_turns_the_wheels_at_once() {
        let mut r = truck(50.0);
        let right = Hands { gas: true, right: true, ..Default::default() };
        r.run(&right, &Flat, 1.0 / 60.0);
        assert!(r.steer() > 0.0);
        // And then as MTM2 has it: no jump to full lock.
        let mut last = r.steer();
        for _ in 0..90 {
            r.run(&right, &Flat, 1.0 / 60.0);
            assert!(r.steer() >= last && r.steer() - last < 0.02, "{last} to {}", r.steer());
            last = r.steer();
        }
        assert!((last as f64 - STEER_LOCK).abs() < 1e-6);
        // Let go, straight again in a quarter of a second.
        for _ in 0..16 {
            r.run(&Hands { gas: true, ..Default::default() }, &Flat, 1.0 / 60.0);
        }
        assert_eq!(r.steer(), 0.0);
    }

    #[test]
    fn a_stick_and_triggers_go_straight_to_the_truck() {
        let mut r = truck(20.0);
        let over = Hands { stick: Some(-1.0), triggers: [0.0, 1.0], ..Default::default() };
        r.run(&over, &Flat, 1.0 / 60.0);
        assert!((r.steer() as f64 + STEER_LOCK).abs() < 1e-6 && r.throttle() == 1.0);
        r.run(&Hands { stick: Some(-0.5), ..over }, &Flat, 1.0 / 60.0);
        assert!(r.steer() < 0.0 && r.steer() > -0.2);
        r.run(&Hands::default(), &Flat, 1.0 / 60.0);
        assert_eq!(r.steer(), 0.0);
        // The brake's trigger stops it.
        let speed = r.state.bvel[2];
        for _ in 0..30 {
            r.run(&Hands { triggers: [1.0, 0.0], ..Default::default() }, &Flat, 1.0 / 60.0);
        }
        assert!(r.state.bvel[2] < speed - 5.0);
    }

    #[test]
    fn a_turn_at_speed_is_no_spin() {
        for speed in [40.0, 60.0, 80.0] {
            let mut r = truck(speed);
            for i in 0..240 {
                r.run(&Hands { gas: true, right: i < 60, ..Default::default() }, &Flat, 1.0 / 60.0);
                let slide = r.state.bvel[0].atan2(r.state.bvel[2].abs()).to_degrees().abs();
                assert!(slide < 20.0, "from {speed} ft/s: {slide}");
            }
        }
    }

    /// With `MTM2_PODS` naming a folder of MTM2 archives with sounds in
    /// (the trial's SOUNDX.POD, a game's SOUND.POD or the free OSOUND.POD):
    /// the engine's loops read, cut to their loops.
    #[test]
    fn reads_the_engine_sounds() {
        let Some(dir) = std::env::var_os("MTM2_PODS") else {
            return;
        };
        let pods = Pods::mount(&[PathBuf::from(dir)]);
        let e = pods.engine().expect("engine sounds");
        for s in [&e.idle, &e.mid, &e.accel] {
            assert!(s.frames() > 1000, "{} frames", s.frames());
            eprintln!("{} Hz, {:.2} s", s.rate, s.frames() as f32 / s.rate as f32);
        }
        assert!(e.gears.iter().all(|g| g.is_some()));
    }

    /// With `MTM2_PODS` and `MTM2_ENGINE_WAV` too: a run up through the
    /// gears and back to idle, written out to listen to.
    #[test]
    fn writes_an_engine_run() {
        let (Some(dir), Some(out)) = (std::env::var_os("MTM2_PODS"), std::env::var_os("MTM2_ENGINE_WAV")) else {
            return;
        };
        let e = Pods::mount(&[PathBuf::from(dir)]).engine().unwrap();
        let rate = 22050.0;
        let audio = crate::audio::Audio::offline(rate);
        let voices = [&e.idle, &e.mid, &e.accel].map(|s| audio.play(s, 0.0, true));
        let mut samples = Vec::new();
        let step = 1.0 / 60.0;
        let mut rpm: f32 = 800.0;
        let mut gear = 4;
        for i in 0..(10.0 / step) as usize {
            let t = i as f32 * step;
            let throttle = if t > 1.0 && t < 8.0 { 1.0 } else { 0.0 };
            rpm += if throttle > 0.0 { 2200.0 * step } else { -3000.0 * step };
            if rpm > 6200.0 && gear < 6 {
                gear += 1;
                rpm = 3800.0;
                if let Some(s) = &e.gears[gear as usize - 5] {
                    let v = audio.play(s, 0.0, false);
                    audio.place(v, 1.0, 0.0, 1.0);
                }
            }
            rpm = rpm.clamp(800.0, 7000.0);
            for (v, (g, r)) in voices.iter().zip(engine_mix(rpm, throttle, 0.0)) {
                audio.place(*v, g, 0.0, r);
            }
            samples.extend(audio.render((rate * step) as usize));
        }
        let mut wav = Vec::new();
        let data = samples.len() * 2;
        wav.extend(b"RIFF");
        wav.extend(((36 + data) as u32).to_le_bytes());
        wav.extend(b"WAVEfmt ");
        wav.extend(16u32.to_le_bytes());
        wav.extend(1u16.to_le_bytes());
        wav.extend(2u16.to_le_bytes());
        wav.extend((rate as u32).to_le_bytes());
        wav.extend((rate as u32 * 4).to_le_bytes());
        wav.extend(4u16.to_le_bytes());
        wav.extend(16u16.to_le_bytes());
        wav.extend(b"data");
        wav.extend((data as u32).to_le_bytes());
        for s in samples {
            wav.extend(((s.clamp(-1.0, 1.0) * 32767.0) as i16).to_le_bytes());
        }
        std::fs::write(out, wav).unwrap();
    }

    /// With `MTM2_SIZES` naming a folder of truck archives: each truck's
    /// body and tyre sizes, ft, printed.
    #[test]
    fn prints_sizes() {
        let Some(dir) = std::env::var_os("MTM2_SIZES") else {
            return;
        };
        let pods = Pods::mount(&[PathBuf::from(dir)]);
        for f in pods.truck_files() {
            let Some(trk) = manifest(&pods, &f) else { continue };
            let size = |name: &str| {
                let part = read_part(&pods, name)?;
                let (mut lo, mut hi) = ([f32::MAX; 3], [f32::MIN; 3]);
                for (_, p, _) in &part.groups {
                    for v in p {
                        for k in 0..3 {
                            lo[k] = lo[k].min(v[k]);
                            hi[k] = hi[k].max(v[k]);
                        }
                    }
                }
                Some([0, 1, 2].map(|k| hi[k] - lo[k]))
            };
            let body = trk.truck_model_base_name.as_deref().and_then(size);
            let base = trk.tire_model_base_name.clone().unwrap_or_default();
            let tyre = size(&format!("{base}16L")).or_else(|| size(&base));
            eprintln!("{f}: body {body:.1?} tyre {tyre:.1?}");
        }
    }

    #[test]
    fn engine_mix_idles_then_runs() {
        let idle = engine_mix(800.0, 0.0, 0.0);
        assert!(idle[0].0 > 0.9 && idle[1].0 == 0.0);
        let run = engine_mix(5000.0, 1.0, 0.0);
        assert!(run[0].0 == 0.0 && run[1].0 > 0.0 && run[2].0 > 0.0 && run[2].1 < run[1].1);
    }
}
