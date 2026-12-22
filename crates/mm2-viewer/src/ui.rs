//! The front end's building blocks: the game's dialogs from `UI/*.DAT`
//! (layout in `.dtm`, art as `.tga`, sounds as `.wav`), shared art and
//! sounds from `UI/GLOBAL.DAT`, menu text from `UILANG.DLL`, and text
//! drawn in Arial as the game's GDI did.
//!
//! [`Ui`] loads and caches all of that; [`Dlg`] is one dialog on screen
//! with the state of its controls.

use crate::audio::Audio;
use crate::sprites::{Sprites, TextureId};
use mm2_formats::dtm::{self, Control, Dialog, Kind};
use mm2_formats::{rs2, tga, wav};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

/// How many times over the race's overlay pictures are enlarged.
const OVERLAY_UPSCALE: u32 = 4;

/// `img` enlarged `k` times with a Catmull-Rom curve through its pixels,
/// on premultiplied alpha so see-through pixels lend no colour to edges.
pub fn smooth_upscale(img: &tga::Image, k: u32) -> tga::Image {
    let (w, h) = (img.width as i64, img.height as i64);
    let px = |x: i64, y: i64| -> [f32; 4] {
        let p = img.pixel(x.clamp(0, w - 1) as u32, y.clamp(0, h - 1) as u32);
        let a = p[3] as f32 / 255.0;
        [p[0] as f32 * a, p[1] as f32 * a, p[2] as f32 * a, p[3] as f32]
    };
    let weights = |t: f32| {
        let (t2, t3) = (t * t, t * t * t);
        [
            (-t3 + 2.0 * t2 - t) * 0.5,
            (3.0 * t3 - 5.0 * t2 + 2.0) * 0.5,
            (-3.0 * t3 + 4.0 * t2 + t) * 0.5,
            (t3 - t2) * 0.5,
        ]
    };
    let (bw, bh) = (img.width * k, img.height * k);
    let mut rgba = Vec::with_capacity((bw * bh * 4) as usize);
    for by in 0..bh {
        let sy = (by as f32 + 0.5) / k as f32 - 0.5;
        let (y0, wy) = (sy.floor() as i64, weights(sy - sy.floor()));
        for bx in 0..bw {
            let sx = (bx as f32 + 0.5) / k as f32 - 0.5;
            let (x0, wx) = (sx.floor() as i64, weights(sx - sx.floor()));
            let mut sum = [0.0f32; 4];
            for (j, wy) in wy.iter().enumerate() {
                for (i, wx) in wx.iter().enumerate() {
                    let p = px(x0 - 1 + i as i64, y0 - 1 + j as i64);
                    for c in 0..4 {
                        sum[c] += p[c] * wx * wy;
                    }
                }
            }
            let a = sum[3].clamp(0.0, 255.0);
            let un = if a > 0.0 { 255.0 / a } else { 0.0 };
            rgba.extend([
                (sum[0] * un).clamp(0.0, 255.0).round() as u8,
                (sum[1] * un).clamp(0.0, 255.0).round() as u8,
                (sum[2] * un).clamp(0.0, 255.0).round() as u8,
                a.round() as u8,
            ]);
        }
    }
    tga::Image { width: bw, height: bh, rgba }
}

/// What drawing needs from the window.
pub struct Gfx<'a> {
    pub sprites: &'a mut Sprites,
    pub device: &'a wgpu::Device,
    pub queue: &'a wgpu::Queue,
}

/// A `UI/*.DAT` archive and its dialog.
struct Pack {
    bytes: Vec<u8>,
    dialog: Dialog,
}

impl Pack {
    fn load(path: &Path) -> Option<Pack> {
        // Without the game's own, the Free Pack's layout of the dialog
        // (`menus/<NAME>.dtm`), its pictures coming from the pack too.
        if !crate::fs::is_file(path) {
            let stem = path.file_stem()?.to_string_lossy().to_ascii_uppercase();
            if let Some(dtm) = crate::freepack::menu_layout(&stem) {
                crate::freepack::mark_filled(&stem);
                return Some(Pack { bytes: Vec::new(), dialog: dtm::parse(&dtm) });
            }
        }
        let bytes = crate::fs::read(path)
            .map_err(|e| eprintln!("{}: {e}", path.display()))
            .ok()?;
        let dialog = {
            let ar = rs2::Archive::parse(&bytes).ok()?;
            let dtm = ar
                .entries()
                .iter()
                .find(|e| e.name.to_ascii_lowercase().ends_with(".dtm"))?;
            dtm::parse(ar.data(dtm))
        };
        Some(Pack { bytes, dialog })
    }

    /// A file by its archive name, or by its last path part.
    fn file(&self, name: &str) -> Option<&[u8]> {
        let ar = rs2::Archive::parse(&self.bytes).ok()?;
        if let Some(data) = ar.get(name) {
            return Some(data);
        }
        let base = name.rsplit(['\\', '/']).next()?;
        ar.entries()
            .iter()
            .find(|e| {
                e.name
                    .rsplit('\\')
                    .next()
                    .is_some_and(|n| n.eq_ignore_ascii_case(base))
            })
            .map(|e| ar.data(e))
    }
}

/// Whether the game draws its own mouse pointer: under gamescope, the
/// Steam Deck's Gaming Mode, which doesn't show the system's.
pub fn draws_pointer() -> bool {
    static GAMESCOPE: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *GAMESCOPE.get_or_init(|| {
        std::env::var_os("GAMESCOPE_WAYLAND_DISPLAY").is_some()
            || std::env::var("XDG_CURRENT_DESKTOP").is_ok_and(|d| d.eq_ignore_ascii_case("gamescope"))
    })
}

/// Every file in the Linux and BSD font folders, a few levels deep: each
/// distribution files fonts differently (Debian under `truetype/`, Arch
/// under `TTF/` and `liberation/`), so they are found by name.
fn font_files() -> Vec<PathBuf> {
    if cfg!(any(windows, target_os = "macos")) {
        return Vec::new();
    }
    let mut dirs: Vec<(PathBuf, u32)> = ["/usr/share/fonts", "/usr/local/share/fonts"]
        .iter()
        .map(|d| (PathBuf::from(d), 0))
        .collect();
    if let Some(home) = std::env::var_os("HOME").map(PathBuf::from) {
        dirs.push((home.join(".local/share/fonts"), 0));
        dirs.push((home.join(".fonts"), 0));
    }
    let mut files = Vec::new();
    while let Some((dir, depth)) = dirs.pop() {
        let Ok(entries) = crate::fs::read_dir(&dir) else {
            continue;
        };
        for e in entries.flatten() {
            let p = e.path();
            if crate::fs::is_dir(&p) {
                if depth < 4 {
                    dirs.push((p, depth + 1));
                }
            } else {
                files.push(p);
            }
        }
    }
    files.sort();
    files
}

/// Text in one size and weight, as GDI drew it: a system Arial, else a
/// metric twin (Liberation Sans, Arimo), else DejaVu Sans, else (on Linux
/// and BSD) the Liberation Sans built into the game.
struct Fonts {
    regular: Option<ab_glyph::FontVec>,
    bold: Option<ab_glyph::FontVec>,
    bold_italic: Option<ab_glyph::FontVec>,
    italic: Option<ab_glyph::FontVec>,
}

impl Fonts {
    fn load() -> Self {
        let files = font_files();
        // A fixed path (Windows, macOS), else the first of `names` found in
        // the font folders, in order: Arial, its metric twins Liberation
        // Sans and Arimo, then DejaVu Sans so there is text at all.
        let find = |paths: &[&str], names: &[&str]| {
            let named = names.iter().flat_map(|n| {
                files.iter().filter(move |f| {
                    f.file_name()
                        .and_then(|s| s.to_str())
                        .is_some_and(|s| s.eq_ignore_ascii_case(n))
                })
            });
            paths
                .iter()
                .map(PathBuf::from)
                .chain(named.cloned())
                .find_map(|p| {
                    let bytes = crate::fs::read(p).ok()?;
                    ab_glyph::FontVec::try_from_vec(bytes).ok()
                })
        };
        let fonts = Fonts {
            regular: find(
                &[
                    "/System/Library/Fonts/Supplemental/Arial.ttf",
                    "/Library/Fonts/Arial.ttf",
                    "C:\\Windows\\Fonts\\arial.ttf",
                ],
                &[
                    "arial.ttf",
                    "LiberationSans-Regular.ttf",
                    "Arimo-Regular.ttf",
                    "DejaVuSans.ttf",
                ],
            ),
            bold: find(
                &[
                    "/System/Library/Fonts/Supplemental/Arial Bold.ttf",
                    "/Library/Fonts/Arial Bold.ttf",
                    "C:\\Windows\\Fonts\\arialbd.ttf",
                ],
                &[
                    "arialbd.ttf",
                    "Arial_Bold.ttf",
                    "LiberationSans-Bold.ttf",
                    "Arimo-Bold.ttf",
                    "DejaVuSans-Bold.ttf",
                ],
            ),
            bold_italic: find(
                &[
                    "/System/Library/Fonts/Supplemental/Arial Bold Italic.ttf",
                    "/Library/Fonts/Arial Bold Italic.ttf",
                    "C:\\Windows\\Fonts\\arialbi.ttf",
                ],
                &[
                    "arialbi.ttf",
                    "Arial_Bold_Italic.ttf",
                    "LiberationSans-BoldItalic.ttf",
                    "Arimo-BoldItalic.ttf",
                    "DejaVuSans-BoldOblique.ttf",
                ],
            ),
            italic: find(
                &[
                    "/System/Library/Fonts/Supplemental/Arial Italic.ttf",
                    "/Library/Fonts/Arial Italic.ttf",
                    "C:\\Windows\\Fonts\\ariali.ttf",
                ],
                &[
                    "ariali.ttf",
                    "Arial_Italic.ttf",
                    "LiberationSans-Italic.ttf",
                    "Arimo-Italic.ttf",
                    "DejaVuSans-Oblique.ttf",
                ],
            ),
        };
        fonts.or_built_in()
    }

    /// A system with none of those fonts (many Linux installs have only
    /// Noto or Cantarell) would show no text at all: it gets the Liberation
    /// Sans built in (SIL OFL 1.1, assets/fonts).
    #[cfg(not(any(windows, target_os = "macos")))]
    fn or_built_in(mut self) -> Self {
        let built_in = |bytes: &'static [u8]| ab_glyph::FontVec::try_from_vec(bytes.to_vec()).ok();
        let fill = |f: &mut Option<ab_glyph::FontVec>, bytes: &'static [u8]| {
            if f.is_none() {
                *f = built_in(bytes);
            }
        };
        fill(&mut self.regular, include_bytes!("../../../assets/fonts/LiberationSans-Regular.ttf"));
        fill(&mut self.bold, include_bytes!("../../../assets/fonts/LiberationSans-Bold.ttf"));
        fill(&mut self.italic, include_bytes!("../../../assets/fonts/LiberationSans-Italic.ttf"));
        fill(&mut self.bold_italic, include_bytes!("../../../assets/fonts/LiberationSans-BoldItalic.ttf"));
        self
    }

    #[cfg(any(windows, target_os = "macos"))]
    fn or_built_in(self) -> Self {
        self
    }

    /// `text` rendered white on clear, `em` whole pixels to the em as GDI
    /// sizes a TrueType face; the image is the cell, ascent to descent.
    /// `scale` window pixels to each of the game's: the text keeps its
    /// 640x480 layout (returned as the logical size) and is drawn smoothly
    /// at the finer resolution; at 1 it is GDI's unsmoothed pixels.
    fn render(
        &self,
        text: &str,
        em: f32,
        bold: bool,
        italic: bool,
        cut: f32,
        scale: f32,
    ) -> Option<(tga::Image, (u32, u32))> {
        use ab_glyph::{Font, ScaleFont};
        let upright = if bold {
            self.bold.as_ref().or(self.regular.as_ref())
        } else {
            self.regular.as_ref().or(self.bold.as_ref())
        };
        let slanted = if bold {
            &self.bold_italic
        } else {
            &self.italic
        };
        let font = if italic {
            slanted.as_ref().or(upright)
        } else {
            upright
        }?;
        let px = em * font.height_unscaled() / font.units_per_em().unwrap_or(2048.0);
        let scaled = font.as_scaled(px);
        // GDI keeps the baseline on a whole pixel.
        let ascent = scaled.ascent().round();
        let mut x = 0.0f32;
        let mut placed = Vec::new();
        let mut last = None;
        for ch in text.chars() {
            let id = scaled.glyph_id(ch);
            if let Some(prev) = last {
                x += scaled.kern(prev, id);
            }
            placed.push((id, x));
            x += scaled.h_advance(id);
            last = Some(id);
        }
        let logical = (
            x.ceil().max(1.0) as u32,
            (ascent - scaled.descent().round()).max(1.0) as u32,
        );
        let smooth = scale > 1.01;
        let s = if smooth { scale } else { 1.0 };
        let width = (logical.0 as f32 * s).ceil() as u32;
        let height = (logical.1 as f32 * s).ceil() as u32;
        let mut rgba = vec![0u8; (width * height * 4) as usize];
        let big = ab_glyph::PxScale::from(px * s);
        for (id, x) in placed {
            let g = id.with_scale_and_position(big, ab_glyph::point(x * s, ascent * s));
            let Some(outline) = font.outline_glyph(g) else {
                continue;
            };
            let b = outline.px_bounds();
            outline.draw(|gx, gy, c| {
                let (px, py) = (b.min.x as i32 + gx as i32, b.min.y as i32 + gy as i32);
                if px < 0 || py < 0 || px >= width as i32 || py >= height as i32 {
                    return;
                }
                let i = ((py as u32 * width + px as u32) * 4) as usize;
                rgba[i..i + 3].copy_from_slice(&[255, 255, 255]);
                let a = if smooth {
                    (c.min(1.0) * 255.0).round() as u8
                } else if c >= cut {
                    // GDI drew the menus' text without smoothing.
                    255
                } else {
                    0
                };
                rgba[i + 3] = rgba[i + 3].max(a);
            });
        }
        Some((
            tga::Image {
                width,
                height,
                rgba,
            },
            logical,
        ))
    }
}

/// The most texts kept drawn before the ones unused longest go: far more
/// than a screen shows at once.
const TEXTS_KEPT: usize = 2048;

/// Everything the front end loads, cached.
pub struct Ui {
    /// The `UI` folder the dialogs come from: the game's own, or, with the
    /// free graphics and the original menus picked, the player's MM2's.
    dir: PathBuf,
    /// The game folder (the Free Pack's with the free graphics).
    root: PathBuf,
    global: Option<Pack>,
    packs: HashMap<String, Option<Pack>>,
    images: HashMap<(String, String), Option<TextureId>>,
    sounds: HashMap<String, Option<Arc<wav::Sound>>>,
    /// Texts drawn, each with when it was last asked for (see
    /// [`TEXTS_KEPT`]).
    texts: HashMap<(String, u32, bool, bool), (Option<TextureId>, u64)>,
    /// Counts the texts asked for, to know which went unused longest.
    text_clock: u64,
    /// The window scale the cached texts were drawn for.
    text_scale: f32,
    /// Tooltip texts, by tenths of their em.
    tips: HashMap<(String, u32), Option<TextureId>>,
    /// `UILANG.DLL`, the menus' own text.
    strings: HashMap<u32, String>,
    /// `LANG.DLL`, text the game's code sets.
    lang: HashMap<u32, String>,
    fonts: Fonts,
    /// A white pixel, for filled rectangles.
    white: Option<TextureId>,
    /// A white pixel between two clear ones, for smooth-edged lines.
    soft: Option<TextureId>,
    /// The menus' sounds' volume (the Sound page's), 0 to 1.
    pub volume: f32,
    /// The mixer, for the movies.
    pub audio: Option<crate::audio::Audio>,
}

impl Ui {
    /// The front end of the game in `game` (the folder with `UI` and
    /// `UILANG.DLL`).
    pub fn new(game: &Path) -> Self {
        // The original menus over the free graphics: the dialogs and their
        // words from the player's MM2 files, the rest from the pack.
        let menus = crate::freepack::menus_game().unwrap_or_else(|| game.to_path_buf());
        let dir = menus.join("UI");
        crate::hud::find_pictures(game);
        let strings = |name: &str| {
            crate::fs::read(menus.join(name))
                .ok()
                .and_then(|b| mm2_formats::pe::strings(&b).ok())
                .unwrap_or_default()
        };
        // Without the game's text, the Free Pack's own words.
        let mut menu_strings = strings("UILANG.DLL");
        if menu_strings.is_empty() {
            menu_strings = crate::freepack::menu_strings();
        }
        let mut lang = strings("LANG.DLL");
        if lang.is_empty() {
            lang = crate::freepack::game_strings();
        }
        // The screens the pack fills in (the demo's missing ones): its
        // words for what the game's text lacks.
        let (fill_menu, fill_lang) = crate::freepack::fill_strings();
        for (id, t) in fill_menu {
            menu_strings.entry(id).or_insert(t);
        }
        for (id, t) in fill_lang {
            lang.entry(id).or_insert(t);
        }
        Ui {
            global: Pack::load(&dir.join("GLOBAL.DAT")),
            dir,
            root: game.to_path_buf(),
            packs: HashMap::new(),
            images: HashMap::new(),
            sounds: HashMap::new(),
            texts: HashMap::new(),
            text_clock: 0,
            text_scale: 1.0,
            tips: HashMap::new(),
            strings: menu_strings,
            lang,
            fonts: Fonts::load(),
            white: None,
            soft: None,
            volume: 1.0,
            audio: None,
        }
    }

    /// The game folder.
    pub fn game(&self) -> &Path {
        &self.root
    }

    /// A string the game's code shows, from `LANG.DLL`.
    pub fn lang(&self, id: u32) -> String {
        // Without the game's LANG.DLL (the Free Pack alone), our own
        // English wording.
        self.lang
            .get(&id)
            .cloned()
            .or_else(|| crate::free_text::lang(id).map(str::to_string))
            .unwrap_or_default()
    }

    /// A white pixel's texture, made on first use.
    fn white(&mut self, gfx: &mut Gfx) -> TextureId {
        *self.white.get_or_insert_with(|| {
            let img = tga::Image {
                width: 1,
                height: 1,
                rgba: vec![255; 4],
            };
            gfx.sprites.upload(gfx.device, gfx.queue, &img)
        })
    }

    /// Fills `rect` with `color`.
    pub fn fill(&mut self, gfx: &mut Gfx, rect: [f32; 4], color: [f32; 4]) {
        let white = self.white(gfx);
        gfx.sprites.quad(white, [0.0, 0.0, 1.0, 1.0], rect, color);
    }

    /// A line `width` pixels wide from `a` to `b`. With the modernised
    /// HUD its sides fade over a screen pixel rather than step (the
    /// sprites' sharp bilinear blends across each texel's edge).
    pub fn line(&mut self, gfx: &mut Gfx, a: [f32; 2], b: [f32; 2], width: f32, color: [f32; 4]) {
        let (texture, across) = if crate::hud::sharp() {
            let soft = *self.soft.get_or_insert_with(|| {
                let img = tga::Image {
                    width: 1,
                    height: 3,
                    rgba: [[255, 255, 255, 0], [255; 4], [255, 255, 255, 0]].concat(),
                };
                gfx.sprites.upload(gfx.device, gfx.queue, &img)
            });
            // Three times as wide: the white middle third is the line.
            (soft, width * 3.0)
        } else {
            (self.white(gfx), width)
        };
        let (dx, dy) = (b[0] - a[0], b[1] - a[1]);
        let len = (dx * dx + dy * dy).sqrt().max(1e-3);
        let (nx, ny) = (-dy / len * across / 2.0, dx / len * across / 2.0);
        gfx.sprites.corners(
            texture,
            [
                [a[0] - nx, a[1] - ny],
                [b[0] - nx, b[1] - ny],
                [b[0] + nx, b[1] + ny],
                [a[0] + nx, a[1] + ny],
            ],
            color,
        );
    }

    /// A triangle filled with `color`.
    pub fn triangle(&mut self, gfx: &mut Gfx, [a, b, c]: [[f32; 2]; 3], color: [f32; 4]) {
        let white = self.white(gfx);
        gfx.sprites.corners(white, [a, b, c, c], color);
    }

    /// One of the race's overlay pictures in `RES/GLOBAL.RES` (they carry
    /// their own alpha).
    pub fn overlay(&mut self, gfx: &mut Gfx, name: &str) -> Option<TextureId> {
        self.overlay_edited(gfx, name, "", |_| {})
    }

    /// An overlay picture changed by `edit`, kept apart from the plain one
    /// by `version`. With the modernised HUD it is enlarged smoothly
    /// four times over (not the game's: it drew the picture's own
    /// pixels), so its curves don't step on a big window.
    pub fn overlay_edited(
        &mut self,
        gfx: &mut Gfx,
        name: &str,
        version: &str,
        edit: impl FnOnce(&mut tga::Image),
    ) -> Option<TextureId> {
        // Kept apart by the HUD, which can change between races.
        let k = if crate::hud::sharp() { OVERLAY_UPSCALE } else { 1 };
        let key = ("".to_string(), format!("global.res#{name}{version}#{k}").to_ascii_lowercase());
        if let Some(t) = self.images.get(&key) {
            return *t;
        }
        let path = self.game().join("RES").join("GLOBAL.RES");
        let load = || {
            let bytes = crate::read_archive(&path).ok()?;
            let ar = rs2::Archive::parse(&bytes).ok()?;
            let e = ar
                .entries()
                .iter()
                .find(|e| e.name.eq_ignore_ascii_case(name))?;
            let mut img = mm2_formats::texture::parse_overlay(ar.data(e))
                .map_err(|e| eprintln!("{name}: {e}"))
                .ok()?;
            edit(&mut img);
            Some(img)
        };
        let tex = match load() {
            Some(img) => {
                let big = smooth_upscale(&img, k);
                Some(gfx.sprites.upload_covering(gfx.device, gfx.queue, &big, (img.width, img.height)))
            }
            // Without the game's pictures, the Free Pack's own (drawn at
            // four texels a pixel, in the same places).
            None if version.is_empty() => crate::freepack::hud_image(name)
                .map(|(img, size)| gfx.sprites.upload_covering(gfx.device, gfx.queue, &img, size)),
            None => None,
        };
        self.images.insert(key, tex);
        tex
    }

    /// The frame rate, small at the bottom left of the screen (the
    /// fork's, for F2 or the Show frame rate tweak), a figure at a time so
    /// a new number makes no new texture.
    pub fn frame_rate(&mut self, gfx: &mut Gfx, fps: u32) {
        const PT: f32 = 10.0;
        let mut pieces: Vec<String> = fps.to_string().chars().map(String::from).collect();
        pieces.push(" fps".into());
        let mut quads = Vec::new();
        let mut w = 0.0;
        for p in &pieces {
            let Some(t) = self.text(gfx, p, PT, true) else {
                return;
            };
            let (tw, th) = gfx.sprites.size(t);
            quads.push((t, w, tw as f32, th as f32));
            w += tw as f32;
        }
        let h = quads.iter().map(|q| q.3).fold(0.0, f32::max);
        let (x, y) = (6.0, 478.0 - h);
        self.fill(gfx, [x - 4.0, y - 1.0, w + 8.0, h + 1.0], [0.0, 0.0, 0.0, 0.5]);
        for (t, at, tw, th) in quads {
            gfx.sprites.quad(t, [0.0, 0.0, 1.0, 1.0], [x + at, y, tw, th], [1.0, 1.0, 0.6, 1.0]);
        }
    }

    /// A line of text in a dark band at the bottom middle (photo mode's).
    pub fn bottom_note(&mut self, gfx: &mut Gfx, text: &str) {
        let Some(t) = self.text(gfx, text, 10.0, true) else {
            return;
        };
        let (tw, th) = gfx.sprites.size(t);
        let (w, h) = (tw as f32, th as f32);
        let (x, y) = ((640.0 - w) / 2.0, 470.0 - h);
        self.fill(gfx, [x - 8.0, y - 3.0, w + 16.0, h + 6.0], [0.0, 0.0, 0.0, 0.55]);
        gfx.sprites.quad(t, [0.0, 0.0, 1.0, 1.0], [x, y, w, h], [1.0, 1.0, 1.0, 1.0]);
    }

    /// Lines across the top, the first bold, each on its own dark band
    /// (the replay editor's), made smaller to fit if too long.
    pub fn top_lines(&mut self, gfx: &mut Gfx, lines: &[String]) {
        let mut y = 6.0;
        for (i, line) in lines.iter().enumerate() {
            let Some(t) = self.text(gfx, line, if i == 0 { 9.0 } else { 8.0 }, i == 0) else {
                continue;
            };
            let (tw, th) = gfx.sprites.size(t);
            let k = (620.0 / tw as f32).min(1.0);
            let (w, h) = (tw as f32 * k, th as f32 * k);
            let x = (640.0 - w) / 2.0;
            self.fill(gfx, [x - 6.0, y - 2.0, w + 12.0, h + 4.0], [0.0, 0.0, 0.0, 0.55]);
            gfx.sprites.quad(t, [0.0, 0.0, 1.0, 1.0], [x, y, w, h], [1.0, 1.0, 1.0, 1.0]);
            y += h + 6.0;
        }
    }

    /// The original's developer overlay rows (DebugOverlay 0x447de0): 8
    /// pixel rows from (3, 3) a letter at a time on a Courier-like grid,
    /// white at 0xa0 alpha, titles red at 0xc0. The original draws them
    /// under the HUD (Render3D); here they go over it on a dark band so
    /// they can be read over the position panel.
    pub fn dev_rows(&mut self, gfx: &mut Gfx, rows: &[(String, bool)]) {
        const ROW: f32 = 8.0;
        const ADVANCE: f32 = 4.5;
        // Kept in the left third, where a wide window keeps every letter
        // to the left edge (see Sprites::render).
        const MOST: usize = 46;
        for (i, (row, title)) in rows.iter().enumerate() {
            let y = 3.0 + i as f32 * ROW;
            let color = if *title { [1.0, 0.25, 0.25, 1.0] } else { [1.0, 1.0, 1.0, 0.9] };
            let letters = row.chars().take(MOST).count() as f32;
            self.fill(gfx, [1.0, y, 4.0 + letters * ADVANCE, ROW], [0.0, 0.0, 0.0, 0.8]);
            for (c, ch) in row.chars().take(MOST).enumerate() {
                if ch == ' ' {
                    continue;
                }
                let Some(t) = self.cell_text(gfx, &ch.to_string(), ROW, false) else {
                    continue;
                };
                let (tw, th) = gfx.sprites.size(t);
                let (w, h) = (tw as f32, th as f32);
                let x = 3.0 + c as f32 * ADVANCE + (ADVANCE - w) / 2.0;
                gfx.sprites.quad(t, [0.0, 0.0, 1.0, 1.0], [x, y, w, h], color);
            }
        }
    }

    /// The mouse pointer, the classic arrow with its tip at (`x`, `y`), for
    /// where the system's is not shown (see [`draws_pointer`]).
    pub fn pointer(&mut self, gfx: &mut Gfx, (x, y): (f32, f32)) {
        const ARROW: [&str; 19] = [
            "B", "BB", "BWB", "BWWB", "BWWWB", "BWWWWB", "BWWWWWB", "BWWWWWWB",
            "BWWWWWWWB", "BWWWWWWWWB", "BWWWWWWWWWB", "BWWWWWWBBBBB", "BWWWBWWB",
            "BWWBBWWB", "BWB  BWWB", "BB   BWWB", "B     BWWB", "      BWWB", "       BB",
        ];
        let arrow = self.made(gfx, "pointer", || {
            let mut rgba = vec![0; 12 * ARROW.len() * 4];
            for (row, line) in ARROW.iter().enumerate() {
                for (col, c) in line.bytes().enumerate() {
                    let px = match c {
                        b'B' => [0, 0, 0, 255],
                        b'W' => [255, 255, 255, 255],
                        _ => continue,
                    };
                    let at = (row * 12 + col) * 4;
                    rgba[at..at + 4].copy_from_slice(&px);
                }
            }
            tga::Image { width: 12, height: ARROW.len() as u32, rgba }
        });
        gfx.sprites.quad(arrow, [0.0, 0.0, 1.0, 1.0], [x, y, 12.0, ARROW.len() as f32], [1.0; 4]);
    }

    /// A picture made here rather than read from the game, made once and
    /// kept under `key`.
    pub fn made(&mut self, gfx: &mut Gfx, key: &str, make: impl FnOnce() -> tga::Image) -> TextureId {
        let key = (String::new(), format!("made#{key}"));
        if let Some(&Some(t)) = self.images.get(&key) {
            return t;
        }
        let t = gfx.sprites.upload(gfx.device, gfx.queue, &make());
        self.images.insert(key, Some(t));
        t
    }

    /// An image from an archive that is not a dialog's (a track's preview),
    /// cached under `key`.
    pub fn picture(
        &mut self,
        gfx: &mut Gfx,
        key: &str,
        load: impl FnOnce() -> Option<tga::Image>,
    ) -> Option<TextureId> {
        let key = ("".to_string(), key.to_ascii_lowercase());
        if let Some(t) = self.images.get(&key) {
            return *t;
        }
        let tex = load().map(|img| gfx.sprites.upload(gfx.device, gfx.queue, &img));
        self.images.insert(key, tex);
        tex
    }

    fn pack(&mut self, name: &str) -> Option<&Pack> {
        let key = name.to_ascii_uppercase();
        if !self.packs.contains_key(&key) {
            let pack = Pack::load(&self.dir.join(format!("{key}.DAT")));
            self.packs.insert(key.clone(), pack);
        }
        self.packs[&key].as_ref()
    }

    /// The dialog in `UI/<name>.DAT`.
    pub fn dialog(&mut self, name: &str) -> Option<Dialog> {
        self.pack(name).map(|p| p.dialog.clone())
    }

    /// A menu string from `UILANG.DLL`.
    pub fn string(&self, id: u32) -> Option<&str> {
        self.strings.get(&id).map(String::as_str)
    }

    /// Finds an image's file data: the dialog's own `[Set_Anim]` name, then
    /// GLOBAL's, then a file of that name in either archive.
    fn image_bytes(&mut self, pack: &str, name: &str) -> Option<Vec<u8>> {
        self.image_source(pack, name).1
    }

    /// Where an image comes from: the archive (`MAINMENU`, or `GLOBAL`)
    /// and its file name there, and its data when the archive has it.
    fn image_source(&mut self, pack: &str, name: &str) -> ((String, String), Option<Vec<u8>>) {
        self.pack(pack);
        let own = self.packs[&pack.to_ascii_uppercase()].as_ref();
        let global = self.global.as_ref();
        let own_anim = own.and_then(|p| p.dialog.anim(name));
        let in_global = own_anim.is_none() && global.and_then(|g| g.dialog.anim(name)).is_some();
        let file = own_anim
            .or_else(|| global?.dialog.anim(name))
            .and_then(|a| a.frames.first().cloned())
            .unwrap_or_else(|| format!("{name}.tga"));
        let own_data = own.and_then(|p| p.file(&file));
        let data = own_data.or_else(|| global?.file(&file)).map(<[u8]>::to_vec);
        let stem = if in_global || (own_data.is_none() && data.is_some()) { "GLOBAL".to_string() } else { pack.to_ascii_uppercase() };
        ((stem, file), data)
    }

    /// An image as a texture, magenta made clear.
    pub fn image(&mut self, gfx: &mut Gfx, pack: &str, name: &str) -> Option<TextureId> {
        let key = (pack.to_ascii_uppercase(), name.to_ascii_lowercase());
        if let Some(t) = self.images.get(&key) {
            return *t;
        }
        // The Course Builder's link on the main menu: made from the menu's
        // own roller.
        if let Some(state) = crate::menu_link::state(name) {
            let bg = self.dialog(pack).and_then(|d| d.background().map(str::to_string));
            let picture = bg
                .and_then(|bg| self.image_bytes(pack, &bg))
                .and_then(|b| tga::parse(&b).ok())
                .and_then(|bg| crate::menu_link::picture(&bg, state));
            let tex = picture.map(|img| gfx.sprites.upload(gfx.device, gfx.queue, &img));
            self.images.insert(key, tex);
            return tex;
        }
        let ((stem, file), bytes) = self.image_source(pack, name);
        let original = bytes
            .and_then(|b| tga::parse(&b).map_err(|e| eprintln!("{name}: {e}")).ok())
            .map(|mut img| {
                // Clear with the art's own colour under it, so the filtered
                // edge shows no magenta rim.
                let (w, h) = (img.width as usize, img.height as usize);
                mm2_formats::hires::key_rgba_for_drawing(&mut img.rgba, w, h);
                img
            });
        // The free pack's picture in its place: drawn at twice the
        // resolution, or covering the size the pack gives.
        let tex = match crate::freepack::ui_image_in(pack, &stem, &file) {
            Some((img, size)) => {
                let logical = size.unwrap_or(((img.width / 2).max(1), (img.height / 2).max(1)));
                Some(gfx.sprites.upload_covering(gfx.device, gfx.queue, &img, logical))
            }
            None => original.map(|img| {
                if crate::graphics::enhanced().is_some_and(|e| e.menus) {
                    sharpened(gfx, &img)
                } else {
                    gfx.sprites.upload(gfx.device, gfx.queue, &img)
                }
            }),
        };
        if tex.is_none() {
            eprintln!("no image {name} for {pack}");
        }
        self.images.insert(key, tex);
        tex
    }

    /// A dialog's background picture with `rects` painted out: each filled
    /// from the picture just around it (a Coons patch of its four edges),
    /// so a frame drawn into it goes and the gradient carries on. The free
    /// pack's own picture is drawn as it is.
    pub fn painted_out(&mut self, gfx: &mut Gfx, pack: &str, name: &str, rects: &[[i32; 4]]) -> Option<TextureId> {
        let key = (pack.to_ascii_uppercase(), format!("{}#out{rects:?}", name.to_ascii_lowercase()));
        if let Some(t) = self.images.get(&key) {
            return *t;
        }
        let ((stem, file), bytes) = self.image_source(pack, name);
        if crate::freepack::ui_image_in(pack, &stem, &file).is_some() {
            return self.image(gfx, pack, name);
        }
        let tex = bytes.and_then(|b| tga::parse(&b).ok()).map(|mut img| {
            let (w, h) = (img.width as usize, img.height as usize);
            mm2_formats::hires::key_rgba_for_drawing(&mut img.rgba, w, h);
            for r in rects {
                paint_out(&mut img.rgba, w, h, *r);
            }
            if crate::graphics::enhanced().is_some_and(|e| e.menus) {
                sharpened(gfx, &img)
            } else {
                gfx.sprites.upload(gfx.device, gfx.queue, &img)
            }
        });
        self.images.insert(key, tex);
        tex
    }

    /// A sound by name (`Beep13`), from the dialog's archive or GLOBAL's.
    pub fn sound(&mut self, pack: &str, name: &str) -> Option<Arc<wav::Sound>> {
        let key = name.to_ascii_lowercase();
        if let Some(s) = self.sounds.get(&key) {
            return s.clone();
        }
        let file = format!("{name}.wav");
        self.pack(pack);
        let own = self.packs[&pack.to_ascii_uppercase()].as_ref();
        let sound = own
            .and_then(|p| p.file(&file))
            .or_else(|| self.global.as_ref()?.file(&file))
            .and_then(|b| wav::parse(b).ok())
            // Without the game's menus, the Free Pack's own.
            .or_else(|| crate::freepack::ui_sound(&file).and_then(|b| wav::decode(&b).ok()))
            .map(Arc::new);
        self.sounds.insert(key, sound.clone());
        sound
    }

    /// `text` as a white texture. Captures of the original put a
    /// `FontHeight` of 14.25 and of 15 at 12 pixels to the em, and 15.75
    /// at 13: about 0.83 of it, to whole pixels.
    pub fn text(&mut self, gfx: &mut Gfx, text: &str, pt: f32, bold: bool) -> Option<TextureId> {
        self.styled_text(gfx, text, em_of(pt) * CELL, bold, false)
    }

    /// `text` as `text` makes it, in italics when `italic`.
    pub fn text_in(
        &mut self,
        gfx: &mut Gfx,
        text: &str,
        pt: f32,
        bold: bool,
        italic: bool,
    ) -> Option<TextureId> {
        self.styled_text(gfx, text, em_of(pt) * CELL, bold, italic)
    }

    /// `text` in a font made `cell` pixels high, as `CreateFont` with a
    /// positive height makes it: Arial's cell is [`CELL`] em.
    pub fn cell_text(
        &mut self,
        gfx: &mut Gfx,
        text: &str,
        cell: f32,
        bold: bool,
    ) -> Option<TextureId> {
        self.styled_text(gfx, text, cell, bold, false)
    }

    /// `text` as `cell_text` makes it, in italics when `italic`.
    pub fn cell_text_in(
        &mut self,
        gfx: &mut Gfx,
        text: &str,
        cell: f32,
        bold: bool,
        italic: bool,
    ) -> Option<TextureId> {
        self.styled_text(gfx, text, cell, bold, italic)
    }

    /// Forgets texts drawn for another window size.
    fn match_scale(&mut self, gfx: &mut Gfx) {
        if gfx.sprites.scale != self.text_scale {
            self.text_scale = gfx.sprites.scale;
            for (t, _) in self.texts.drain().map(|(_, v)| v) {
                t.map(|t| gfx.sprites.free(t));
            }
            for t in self.tips.drain().filter_map(|(_, t)| t) {
                gfx.sprites.free(t);
            }
        }
    }

    /// Past [`TEXTS_KEPT`] texts, lets the half asked for longest ago go.
    /// A race's clock and lap time make a new text every frame, which
    /// kept would fill the graphics memory within the hour.
    fn forget_old_texts(&mut self, gfx: &mut Gfx) {
        if self.texts.len() <= TEXTS_KEPT {
            return;
        }
        let mut ages: Vec<u64> = self.texts.values().map(|v| v.1).collect();
        let keep = TEXTS_KEPT / 2;
        let cut = *ages.select_nth_unstable(self.texts.len() - keep).1;
        self.texts.retain(|_, (t, used)| {
            let kept = *used >= cut;
            if !kept {
                if let Some(t) = t {
                    gfx.sprites.free(*t);
                }
            }
            kept
        });
    }

    /// A tooltip's text: GDI's hinted small Arial measures like a
    /// fractional em, and keeps strokes that half-pixel coverage would drop.
    pub fn tip_text(&mut self, gfx: &mut Gfx, text: &str, em: f32) -> Option<TextureId> {
        self.match_scale(gfx);
        let key = (text.to_string(), (em * 10.0).round() as u32);
        if let Some(t) = self.tips.get(&key) {
            return *t;
        }
        let tex = self
            .fonts
            .render(text, em, false, false, 0.3, self.text_scale)
            .map(|(img, size)| {
                gfx.sprites
                    .upload_covering(gfx.device, gfx.queue, &img, size)
            });
        self.tips.insert(key, tex);
        tex
    }

    fn styled_text(
        &mut self,
        gfx: &mut Gfx,
        text: &str,
        cell: f32,
        bold: bool,
        italic: bool,
    ) -> Option<TextureId> {
        self.match_scale(gfx);
        let px = (cell / CELL).round().max(1.0) as u32;
        let key = (text.to_string(), px, bold, italic);
        self.text_clock += 1;
        if let Some((t, used)) = self.texts.get_mut(&key) {
            *used = self.text_clock;
            return *t;
        }
        self.forget_old_texts(gfx);
        let tex = self
            .fonts
            .render(text, px as f32, bold, italic, 0.5, self.text_scale)
            .map(|(img, size)| {
                gfx.sprites
                    .upload_covering(gfx.device, gfx.queue, &img, size)
            });
        self.texts.insert(key, (tex, self.text_clock));
        tex
    }

    pub fn play(&mut self, audio: &Audio, pack: &str, name: &str) {
        if self.volume <= 0.0 {
            return;
        }
        if let Some(s) = self.sound(pack, name) {
            audio.play(&s, self.volume, false);
        }
    }

    /// How wide `text` is in pixels.
    pub fn text_width(&mut self, gfx: &mut Gfx, text: &str, pt: f32, bold: bool) -> f32 {
        self.text(gfx, text, pt, bold)
            .map_or(0.0, |t| gfx.sprites.size(t).0 as f32)
    }
}

/// The box behind a picked line, for lists that name no colours: the
/// dialogs' light blue (0x7ab9fe).
const SELECT_BOX: i32 = 16693626;

/// How long the pointer rests on a control before its tip shows.
pub const TIP_DELAY: f32 = 1.0;
/// The tip's em size, fitted to the widths of three captured tips.
pub const TIP_EM: f32 = 9.5;

/// A control's tooltip. The page tabs, radio buttons along the top edge,
/// never showed theirs in the original; other radio buttons do.
fn tip_text(c: &Control) -> Option<String> {
    if c.kind == Kind::RadioButton && c.rect[1] == 0 {
        return None;
    }
    c.get("ToolTipText")
        .filter(|t| !t.is_empty())
        .map(|t| t.replace("&&", "&"))
}

/// `line` broken at spaces into lines no wider than `width`; a word wider
/// than that on its own is broken between letters.
fn break_line(ui: &mut Ui, gfx: &mut Gfx, line: &str, width: f32, pt: f32, bold: bool) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    for word in line.split(' ') {
        let tried = if cur.is_empty() { word.to_string() } else { format!("{cur} {word}") };
        if ui.text_width(gfx, &tried, pt, bold) <= width {
            cur = tried;
            continue;
        }
        if !cur.is_empty() {
            out.push(std::mem::take(&mut cur));
        }
        for ch in word.chars() {
            let mut next = cur.clone();
            next.push(ch);
            if !cur.is_empty() && ui.text_width(gfx, &next, pt, bold) > width {
                out.push(std::mem::replace(&mut cur, ch.to_string()));
            } else {
                cur = next;
            }
        }
    }
    out.push(cur);
    out
}

/// A greyed button's text (0x9c9c9c).
const GREYED: i32 = 0x9c9c9c;

/// Arial's cell (ascent and descent) in ems.
const CELL: f32 = 1.117;

/// The pixels to the em of a dialog's `FontHeight`.
fn em_of(pt: f32) -> f32 {
    (pt * 0.83).round().max(1.0)
}

/// A VB colour (0x00BBGGRR) as RGBA.
pub fn color(bgr: i32) -> [f32; 4] {
    let c = bgr as u32;
    [
        (c & 0xff) as f32 / 255.0,
        ((c >> 8) & 0xff) as f32 / 255.0,
        ((c >> 16) & 0xff) as f32 / 255.0,
        1.0,
    ]
}

/// A pull-down's opening or closing frames.
#[derive(Debug, Clone, Copy)]
struct Fx {
    start: f32,
    opening: bool,
}

/// Frame time of a pull-down (our pick: 15 frames in half a second).
const FX_FRAME: f32 = 1.0 / 30.0;

/// The live state of one control.
#[derive(Debug, Clone)]
pub struct Ctl {
    pub visible: bool,
    pub enabled: bool,
    /// Radio buttons and check boxes.
    pub on: bool,
    pub text: Option<String>,
    /// A drop-down list's or list box's lines, and the one chosen.
    pub items: Vec<String>,
    pub selected: usize,
    /// The first line a drop-down's open list or a list box shows.
    pub scroll: usize,
    fx: Option<Fx>,
    /// Slider state: the thumb's offset in pixels from the start of the
    /// track (a float at `0x1EC` in the game), how many notches it snaps
    /// to (`TickNum` minus one, or 0 for free movement), the full-scale
    /// value (`Scale`, default 100) and whether it runs backwards.
    pub at: f32,
    pub steps: u32,
    pub range: u32,
    pub reversed: bool,
    /// The thumb's size, once its picture is known.
    thumb: (f32, f32),
    /// The longest text an edit box takes (`MaxLen`), and the letters it
    /// takes besides letters and digits (any when empty; `0x474ed0`).
    pub max_len: usize,
    pub allowed: String,
    /// A slider's value waiting for its thumb's size.
    pending: Option<(u32, u32)>,
    /// A list box's picked line, and whether the pointer may pick one.
    pub mark: Option<usize>,
    pub selectable: bool,
    /// The text breaks into lines at the control's width (the game's
    /// `0x1e8`, set for prompts).
    pub wrap: bool,
    /// A list box whose lines break at its width (the lobby chat): the
    /// unbroken lines, and the width they were last broken at (0 until
    /// they have been).
    lines: Option<Vec<String>>,
    broken_at: f32,
    /// The archive its pictures come from, when not the dialog's: a
    /// control borrowed from another dialog (the fork's).
    pack: Option<String>,
    /// A plain face drawn in place of the button's picture (the new
    /// look's Ready buttons, whose state is their colour).
    pub face: Option<Face>,
}

/// A button face the game draws itself: a plate of `fill` with its text
/// in `ink` (VB colours), edged brighter under the pointer or the pad.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Face {
    pub fill: i32,
    pub ink: i32,
}

impl Ctl {
    /// The chosen line, if the list has one.
    pub fn item(&self) -> Option<&str> {
        self.items.get(self.selected).map(String::as_str)
    }
}

/// Something a dialog asks of the screen around it.
#[derive(Debug, Clone, PartialEq)]
pub enum Event {
    Clicked(String),
    /// A line was picked from a drop-down list or a list box.
    Selected(String, usize),
    Sound(String),
    /// A slider moved (the game's event 3), or an edit box's text changed.
    Changed(String),
    /// A slider was let go (event 16).
    Released(String),
}

/// A drop-down list that is open: where its lines are on the screen.
#[derive(Debug, Clone, Copy)]
struct List {
    control: usize,
    /// x, y, width of the lines; their height is [`LINE`].
    lines: [f32; 3],
    rows: usize,
    hover: Option<usize>,
    /// The list's scroll bar, x, y, width, height (no width while all
    /// its lines fit), and its thumb's height.
    bar: [f32; 4],
    thumb: f32,
    /// While the thumb is held: where on it the pointer took it.
    grab: Option<f32>,
}

/// The height of a line in an open drop-down list (the dialogs' 15 pixel
/// font).
const LINE: f32 = 15.0;

/// One dialog on screen.
pub struct Dlg {
    pub pack: String,
    pub dialog: Dialog,
    /// Where the dialog's (0, 0) is on the screen.
    pub origin: (f32, f32),
    pub ctls: Vec<Ctl>,
    hover: Option<usize>,
    pressed: Option<usize>,
    list: Option<List>,
    /// The slider being dragged.
    dragging: Option<usize>,
    /// The edit box that has the keyboard.
    editing: Option<usize>,
    /// The pointer, and the control under it since when, for its tip.
    pointer: (f32, f32),
    tip: (Option<usize>, f32),
    /// Places in the background picture painted out (a box the fork's own
    /// screens built on this dialog don't use); see [`Dlg::paint_out`].
    clear: Vec<[i32; 4]>,
}

impl Dlg {
    pub fn open(ui: &mut Ui, pack: &str, origin: (f32, f32)) -> Option<Dlg> {
        let mut dialog = ui.dialog(pack)?;
        // The free pack may move or resize controls for its own art.
        for c in &mut dialog.controls {
            if let Some(rect) = crate::freepack::ui_rect(pack, &c.name) {
                c.rect = rect;
            }
        }
        // And may add buttons of its own (a Donate button on the main menu).
        for n in crate::freepack::ui_added(pack) {
            // The Course Builder's button goes with its switch (Extras).
            if n.action.as_deref() == Some("course_builder") && !crate::tweaks::more().builder_menu {
                continue;
            }
            let mut props = Vec::new();
            for (key, image) in ["AnimNorm", "AnimFocus", "AnimPush", "AnimDisable"].iter().zip(&n.images) {
                if let Some(image) = image {
                    props.push((key.to_string(), image.clone()));
                }
            }
            if let Some(tip) = &n.tip {
                props.push(("ToolTipText".to_string(), tip.clone()));
            }
            // First, so the pull-downs open over it.
            dialog.controls.insert(0, Control {
                name: n.name.clone(),
                kind: Kind::Button,
                rect: n.rect,
                anchor: None,
                props: mm2_formats::dtm::Props(props),
            });
        }
        // The Course Builder's link on the main menu's chain.
        let background = dialog.background().map(|bg| dialog.anim(bg).and_then(|a| a.frames.first().cloned()).unwrap_or_else(|| format!("{bg}.tga")));
        if crate::menu_link::wanted(pack, background.as_deref()) {
            dialog.controls.insert(0, crate::menu_link::control());
        }
        let ctls = dialog
            .controls
            .iter()
            .map(|c| Ctl {
                // Pull-downs start closed.
                visible: c.props.flag("Show").unwrap_or(true) && c.get("FX").is_none(),
                enabled: true,
                on: false,
                text: (!crate::freepack::ui_no_text(pack, &c.name))
                    .then_some(())
                    .and(c.props.int("LocalTextId"))
                    .and_then(|id| ui.string(id as u32))
                    .map(str::to_string)
                    .or_else(|| c.get("Text").filter(|_| !crate::freepack::ui_no_text(pack, &c.name)).map(str::to_string)),
                items: Vec::new(),
                selected: 0,
                scroll: 0,
                fx: None,
                at: 0.0,
                steps: c
                    .props
                    .int("TickNum")
                    .filter(|&n| n > 0)
                    .map_or(0, |n| n as u32 - 1),
                range: c.props.int("Scale").map_or(100, |n| n.max(0) as u32),
                reversed: false,
                thumb: (0.0, 0.0),
                max_len: c.props.int("MaxLen").map_or(100, |n| n.max(0) as usize),
                allowed: String::new(),
                pending: None,
                mark: None,
                selectable: false,
                wrap: false,
                lines: None,
                broken_at: 0.0,
                pack: None,
                face: None,
            })
            .collect();
        Some(Dlg {
            pack: pack.to_string(),
            dialog,
            origin,
            ctls,
            hover: None,
            pressed: None,
            list: None,
            dragging: None,
            editing: None,
            pointer: (0.0, 0.0),
            tip: (None, 0.0),
            clear: Vec::new(),
        })
    }

    /// Paints the frames drawn in the background picture under these
    /// controls out of it, the background around them carried across.
    pub fn paint_out(&mut self, names: &[&str]) {
        for n in names {
            if let Some(c) = self.dialog.control(n) {
                let [x, y, w, h] = c.rect;
                // The frame's edge and shadow too.
                self.clear.push([x - 4, y - 4, w + 8, h + 8]);
            }
        }
    }

    /// How many controls the dialog has.
    pub fn ctls_len(&self) -> usize {
        self.ctls.len()
    }

    pub fn index(&self, name: &str) -> Option<usize> {
        self.dialog
            .controls
            .iter()
            .position(|c| c.name.eq_ignore_ascii_case(name))
    }

    pub fn ctl(&mut self, name: &str) -> Option<&mut Ctl> {
        let i = self.index(name)?;
        self.ctls.get_mut(i)
    }

    pub fn get(&self, name: &str) -> Option<&Ctl> {
        self.ctls.get(self.index(name)?)
    }

    /// Gives a control another tooltip.
    pub fn set_tip(&mut self, name: &str, text: &str) {
        let Some(i) = self.index(name) else { return };
        let props = &mut self.dialog.controls[i].props.0;
        props.retain(|(k, _)| !k.eq_ignore_ascii_case("ToolTipText"));
        props.push(("ToolTipText".into(), text.into()));
    }

    pub fn show(&mut self, name: &str, visible: bool) {
        if let Some(c) = self.ctl(name) {
            c.visible = visible;
        }
    }

    pub fn set_text(&mut self, name: &str, text: impl Into<String>) {
        // Not over a free pack picture that shows the label already.
        if crate::freepack::ui_no_text(&self.pack, name) {
            return;
        }
        if let Some(c) = self.ctl(name) {
            c.text = Some(text.into());
        }
    }

    /// Where control `name` sits on the dialog, its anchors followed.
    pub fn place_of(&self, name: &str) -> Option<[i32; 4]> {
        let i = self.index(name)?;
        Some(self.dialog.place(&self.dialog.controls[i]))
    }

    /// Moves control `name` to `rect` on the dialog (following no anchor
    /// from then on), for a box of the game's with one of the fork's
    /// controls fitted in.
    pub fn move_to(&mut self, name: &str, rect: [i32; 4]) {
        if let Some(i) = self.index(name) {
            let c = &mut self.dialog.controls[i];
            c.rect = rect;
            c.anchor = None;
        }
    }

    /// Adds a copy of control `of`, as it is now, named `name` at `rect`
    /// on the 640×480 screen (not the game's: for the fork's own boxes,
    /// made from the game's pieces).
    pub fn add_copy(&mut self, of: &str, name: &str, rect: [i32; 4]) {
        let Some(i) = self.index(of) else {
            return;
        };
        let mut c = self.dialog.controls[i].clone();
        c.name = name.to_string();
        c.rect = rect;
        c.anchor = None;
        c.props.0.retain(|(k, _)| !k.eq_ignore_ascii_case("ToolTipText"));
        self.dialog.controls.push(c);
        self.ctls.push(self.ctls[i].clone());
    }

    /// Adds a copy of another dialog's control `of`, with its pictures, as
    /// `name` at `rect`, showing and in no group: its clicks are the
    /// caller's to handle.
    pub fn add_from(&mut self, other: &Dlg, of: &str, name: &str, rect: [i32; 4]) {
        let Some(i) = other.index(of) else {
            return;
        };
        let mut c = other.dialog.controls[i].clone();
        c.name = name.to_string();
        c.rect = rect;
        c.anchor = None;
        c.props.0.retain(|(k, _)| {
            !["ToolTipText", "AttachId", "GroupId"].iter().any(|n| k.eq_ignore_ascii_case(n))
        });
        let mut ctl = other.ctls[i].clone();
        ctl.pack = Some(other.pack_of(i).to_string());
        ctl.visible = true;
        self.dialog.controls.push(c);
        self.ctls.push(ctl);
    }

    /// The archive control `i`'s pictures come from.
    fn pack_of(&self, i: usize) -> &str {
        self.ctls[i].pack.as_deref().unwrap_or(&self.pack)
    }

    /// The control under the pointer, if it takes clicks.
    pub fn hovered(&self) -> Option<&str> {
        self.hover.map(|i| self.dialog.controls[i].name.as_str())
    }

    /// Where the pointer last was, on the 640 × 480 screen.
    pub fn pointer(&self) -> (f32, f32) {
        self.pointer
    }

    /// Changes a control's text height (the game's `FontHeight`).
    pub fn set_font(&mut self, name: &str, height: f32) {
        if let Some(i) = self.index(name) {
            let props = &mut self.dialog.controls[i].props.0;
            props.retain(|(k, _)| !k.eq_ignore_ascii_case("FontHeight"));
            props.push(("FontHeight".into(), height.to_string()));
        }
    }

    pub fn enable(&mut self, name: &str, enabled: bool) {
        if let Some(c) = self.ctl(name) {
            c.enabled = enabled;
        }
    }

    /// Draws button `name` as a plain face rather than its picture (none:
    /// its picture again).
    pub fn set_face(&mut self, name: &str, face: Option<Face>) {
        if let Some(c) = self.ctl(name) {
            c.face = face;
        }
    }

    pub fn set_on(&mut self, name: &str, on: bool) {
        if let Some(c) = self.ctl(name) {
            c.on = on;
        }
    }

    /// Fills a list and chooses a line.
    pub fn set_items(&mut self, name: &str, items: Vec<String>, selected: usize) {
        if let Some(c) = self.ctl(name) {
            c.selected = selected.min(items.len().saturating_sub(1));
            c.items = items;
        }
        self.spin(name);
    }

    pub fn select(&mut self, name: &str, selected: usize) {
        if let Some(c) = self.ctl(name) {
            c.selected = selected.min(c.items.len().saturating_sub(1));
        }
        self.spin(name);
    }

    /// A one line list box (the number between a pair of arrows) shows
    /// its chosen line.
    fn spin(&mut self, name: &str) {
        let Some(i) = self.index(name) else {
            return;
        };
        if self.dialog.controls[i].kind == Kind::ListBox && self.rect(i)[3] < 2.0 * self.line(i) {
            self.ctls[i].scroll = self.ctls[i].selected;
        }
    }

    pub fn selected(&self, name: &str) -> usize {
        self.get(name).map_or(0, |c| c.selected)
    }

    /// Shows or hides every control with this `GroupId` or `AttachId`.
    pub fn show_group(&mut self, id: i32, visible: bool) {
        for (c, ctl) in self.dialog.controls.iter().zip(&mut self.ctls) {
            if c.props.int("GroupId") == Some(id) || c.props.int("AttachId") == Some(id) {
                ctl.visible = visible;
            }
        }
    }

    /// Whether a pull-down is all the way down.
    pub fn is_down(&self, name: &str) -> bool {
        self.index(name)
            .is_some_and(|i| self.ctls[i].visible && self.ctls[i].fx.is_none())
    }

    /// Whether a pull-down is on screen at all, opening, down or closing.
    pub fn is_shown(&self, name: &str) -> bool {
        self.index(name).is_some_and(|i| self.ctls[i].visible)
    }

    /// Whether a slider is being dragged.
    pub fn is_dragging(&self, name: &str) -> bool {
        self.dragging.is_some() && self.dragging == self.index(name)
    }

    /// Whether a pull-down is open (or opening).
    pub fn is_open(&self, name: &str) -> bool {
        self.index(name).is_some_and(|i| {
            let c = &self.ctls[i];
            c.visible && c.fx.is_none_or(|f| f.opening)
        })
    }

    /// Opens or closes a pull-down (`FX = Anim`), playing its frames and
    /// its sound; with the UI Animations option off it opens or shuts at
    /// once (the dialog's +0xc8, 0x471590 and 0x472430).
    pub fn pull(&mut self, name: &str, open: bool, now: f32, animate: bool) -> Vec<Event> {
        let Some(i) = self.index(name) else {
            return Vec::new();
        };
        if self.is_open(name) == open {
            return Vec::new();
        }
        let c = &self.dialog.controls[i];
        let sound = c
            .get(if open { "FXSoundIn" } else { "FXSoundOut" })
            .map(|s| Event::Sound(s.to_string()));
        let ctl = &mut self.ctls[i];
        ctl.visible = open || animate;
        ctl.fx = animate.then_some(Fx {
            start: now,
            opening: open,
        });
        sound.into_iter().collect()
    }

    /// Whether control `i` and every anchor above it is showing.
    fn showing(&self, i: usize) -> bool {
        let mut i = i;
        for depth in 0..8 {
            let c = &self.ctls[i];
            if !c.visible {
                return false;
            }
            // Anchored controls show once their pull-down is fully open.
            if depth > 0 && c.fx.is_some() {
                return false;
            }
            match self.dialog.controls[i]
                .anchor
                .as_deref()
                .and_then(|a| self.index(a))
            {
                Some(a) => i = a,
                None => return true,
            }
        }
        true
    }

    /// The pull-down frame to show for control `i` and whether it is still
    /// moving.
    fn fx_frame(&self, i: usize, now: f32) -> (Option<String>, bool) {
        let c = &self.dialog.controls[i];
        let (Some(first), Some(last)) = (c.get("FXAnimIn"), c.anim("AnimNorm")) else {
            return (c.anim("AnimNorm").map(str::to_string), false);
        };
        let (stem, from) = split_number(first);
        let (_, to) = split_number(last);
        let count = to.saturating_sub(from) + 1;
        let Some(fx) = self.ctls[i].fx else {
            return (Some(last.to_string()), false);
        };
        let step = ((now - fx.start) / FX_FRAME).max(0.0) as u32;
        let moving = step < count;
        let k = step.min(count - 1);
        let n = if fx.opening { from + k } else { to - k };
        let digits = first.len() - stem.len();
        (Some(format!("{stem}{n:0digits$}")), moving)
    }

    /// Ends pull-downs that have finished closing.
    pub fn tick(&mut self, now: f32) {
        for i in 0..self.ctls.len() {
            if let Some(fx) = self.ctls[i].fx {
                let moving = self.fx_frame(i, now).1;
                if !moving {
                    self.ctls[i].fx = None;
                    if !fx.opening {
                        self.ctls[i].visible = false;
                    }
                }
            }
        }
    }

    /// A control's rectangle on the screen.
    pub fn rect(&self, i: usize) -> [f32; 4] {
        let r = self.dialog.place(&self.dialog.controls[i]);
        [
            r[0] as f32 + self.origin.0,
            r[1] as f32 + self.origin.1,
            r[2] as f32,
            r[3] as f32,
        ]
    }

    pub fn rect_of(&self, name: &str) -> Option<[f32; 4]> {
        self.index(name).map(|i| self.rect(i))
    }

    fn clickable(c: &Control) -> bool {
        matches!(
            c.kind,
            Kind::Button
                | Kind::RadioButton
                | Kind::MultiState
                | Kind::ScrollUp
                | Kind::ScrollDown
                | Kind::DropDownList
                | Kind::EditBox
                | Kind::HScrollBar
                | Kind::VScrollBar
                | Kind::ListBox
        )
    }

    /// Where the pad's D-pad can jump the pointer to: the middle of each
    /// control that takes a click, or of each line of an open list.
    pub fn targets(&self) -> Vec<(f32, f32)> {
        if let Some(l) = self.list {
            let [lx, ly, lw] = l.lines;
            let ctl = &self.ctls[l.control];
            let n = ctl.items.len().saturating_sub(ctl.scroll).min(l.rows);
            return (0..n).map(|i| (lx + lw / 2.0, ly + (i as f32 + 0.5) * LINE)).collect();
        }
        let mut targets = Vec::new();
        for i in 0..self.ctls.len() {
            if !(Self::clickable(&self.dialog.controls[i]) && self.ctls[i].enabled && self.showing(i)) {
                continue;
            }
            let [x, y, w, h] = self.rect(i);
            if self.dialog.controls[i].kind == Kind::ListBox && h >= 2.0 * self.line(i) {
                // A list of lines to pick from: each line it shows, in
                // the leftmost of the lists that scroll together (the
                // others are its columns). A list only to read, the
                // middle, while it has more than fits (to scroll it).
                if !self.first_column(i) {
                    continue;
                }
                let (line, ctl) = (self.line(i), &self.ctls[i]);
                let rows = (h / line).floor() as usize;
                if ctl.selectable {
                    let n = ctl.items.len().saturating_sub(ctl.scroll).min(rows);
                    targets.extend((0..n).map(|r| (x + w / 2.0, y + (r as f32 + 0.5) * line)));
                    continue;
                }
                if ctl.items.len() <= rows {
                    continue;
                }
            }
            targets.push((x + w / 2.0, y + h / 2.0));
        }
        targets
    }

    /// Whether list `i` is the leftmost of the lists scrolled with it.
    fn first_column(&self, i: usize) -> bool {
        let group = attach(&self.dialog.controls[i]);
        if group.is_none() {
            return true;
        }
        let x = self.rect(i)[0];
        !self.group_lists(group).any(|o| o != i && self.showing(o) && self.rect(o)[0] < x)
    }

    /// The control under the pointer, if it is a slider.
    fn hovered_slider(&self) -> Option<usize> {
        self.hover
            .filter(|&i| matches!(self.dialog.controls[i].kind, Kind::HScrollBar | Kind::VScrollBar) && self.list.is_none())
    }

    /// Whether the pointer is on a slider (where the pad's A, which would
    /// jump the thumb to the middle, does nothing).
    pub fn on_slider(&self) -> bool {
        self.hovered_slider().is_some()
    }

    /// The pad's D-pad left or right (`by` −1 or 1) on a slider across:
    /// its thumb a step along (a twentieth of the way on one without
    /// steps), as if dragged and let go there.
    pub fn nudge(&mut self, by: i32) -> Option<Vec<Event>> {
        let i = self.hovered_slider().filter(|&i| self.dialog.controls[i].kind == Kind::HScrollBar)?;
        let steps = self.ctls[i].steps;
        let track = self.track(i).floor();
        if steps > 0 {
            // The nearest step, not the one below: the thumb sits at a
            // step's place cut to whole pixels, which rounded down reads
            // as the step before, and a step up would land where it was.
            let offset = if self.ctls[i].reversed { self.length(i) - self.ctls[i].at } else { self.ctls[i].at };
            let v = nearest_step(offset, track, steps) as i32;
            let by = if self.ctls[i].reversed { -by } else { by };
            let to = (v + by).clamp(0, steps as i32) as u32;
            self.put(i, to, steps);
        } else {
            let at = self.ctls[i].at + by as f32 * (track / 20.0).max(1.0);
            self.ctls[i].at = at.clamp(0.0, track).round();
        }
        let name = self.dialog.controls[i].name.clone();
        Some(vec![Event::Changed(name.clone()), Event::Released(name)])
    }

    /// The pad's D-pad up or down past the last line showing of the list
    /// the pointer is on: the list scrolls a line instead. Whether it did.
    pub fn pad_scroll(&mut self, (x, y): (f32, f32), down: bool) -> bool {
        let by = if down { 1 } else { -1 };
        if let Some(l) = self.list {
            let [lx, ly, lw] = l.lines;
            if x < lx || x >= lx + lw || y < ly || l.rows == 0 {
                return false;
            }
            let row = ((y - ly) / LINE) as usize;
            let ctl = &mut self.ctls[l.control];
            let most = ctl.items.len().saturating_sub(l.rows);
            let edge = if down { row + 1 >= l.rows } else { row == 0 };
            let to = (ctl.scroll as i32 + by).clamp(0, most as i32) as usize;
            if !edge || to == ctl.scroll {
                return false;
            }
            ctl.scroll = to;
            return true;
        }
        let under = (0..self.ctls.len()).rev().find(|&i| {
            let [rx, ry, rw, rh] = self.rect(i);
            self.dialog.controls[i].kind == Kind::ListBox && self.showing(i) && x >= rx && y >= ry && x < rx + rw && y < ry + rh
        });
        let Some(i) = under else { return false };
        let [_, ry, _, rh] = self.rect(i);
        let line = self.line(i);
        let rows = (rh / line).floor().max(1.0) as usize;
        let row = ((y - ry) / line) as usize;
        let edge = if down { row + 1 >= rows } else { row == 0 };
        let group = attach(&self.dialog.controls[i]);
        let before: Vec<usize> = self.ctls.iter().map(|c| c.scroll).collect();
        if !edge || group.is_none() {
            return false;
        }
        self.scroll_group(group, by);
        self.ctls.iter().zip(before).any(|(c, b)| c.scroll != b)
    }

    /// The control under the pointer, topmost first.
    fn hit(&self, x: f32, y: f32) -> Option<usize> {
        (0..self.ctls.len()).rev().find(|&i| {
            let c = &self.dialog.controls[i];
            let [rx, ry, rw, rh] = self.rect(i);
            Self::clickable(c)
                && self.ctls[i].enabled
                && self.showing(i)
                && x >= rx
                && y >= ry
                && x < rx + rw
                && y < ry + rh
        })
    }

    /// The line of the open list under the pointer.
    fn list_line(&self, x: f32, y: f32) -> Option<Option<usize>> {
        let l = self.list?;
        let [lx, ly, lw] = l.lines;
        let inside = x >= lx && x < lx + lw && y >= ly && y < ly + l.rows as f32 * LINE;
        if !inside {
            return Some(None);
        }
        let ctl = &self.ctls[l.control];
        let line = ctl.scroll + ((y - ly) / LINE) as usize;
        Some((line < ctl.items.len()).then_some(line))
    }

    pub fn mouse_move(&mut self, x: f32, y: f32) -> Vec<Event> {
        if let Some(l) = self.list.filter(|l| l.grab.is_some()) {
            self.drag_list(l, y);
            return Vec::new();
        }
        if let Some(line) = self.list_line(x, y) {
            if let Some(l) = &mut self.list {
                l.hover = line;
            }
            return Vec::new();
        }
        let mut events = Vec::new();
        if let Some(i) = self.dragging {
            if self.drag(i, x, y) {
                events.push(Event::Changed(self.dialog.controls[i].name.clone()));
            }
            return events;
        }
        self.pointer = (x, y);
        let hit = self.hit(x, y);
        if hit != self.hover {
            if let Some(s) = hit.and_then(|i| self.dialog.controls[i].get("SoundFocus")) {
                events.push(Event::Sound(s.to_string()));
            }
            self.hover = hit;
        }
        events
    }

    pub fn mouse_down(&mut self, x: f32, y: f32) {
        // An open list's scroll bar: the thumb is taken where it was
        // pressed, the bar elsewhere brings the thumb's middle there.
        if let Some(mut l) = self.list.filter(|l| on_bar(l, x, y)) {
            let top = self.list_thumb_y(&l);
            l.grab = Some(if y >= top && y < top + l.thumb { y - top } else { l.thumb / 2.0 });
            self.list = Some(l);
            self.drag_list(l, y);
            self.pressed = None;
            return;
        }
        self.pressed = if self.list.is_some() {
            None
        } else {
            self.hit(x, y)
        };
        let Some(i) = self.pressed else { return };
        if matches!(
            self.dialog.controls[i].kind,
            Kind::HScrollBar | Kind::VScrollBar
        ) {
            // A slider with steps jumps to the pointer (`0x476560`); one
            // without moves only by dragging. Either can then be dragged.
            if self.ctls[i].steps > 0 {
                self.drag(i, x, y);
            }
            self.dragging = Some(i);
        }
    }

    /// Scrolls an open list, else the list (or its scroll bar) under the
    /// pointer.
    pub fn wheel(&mut self, lines: i32) {
        if lines == 0 {
            return;
        }
        if let Some(l) = self.list {
            let ctl = &mut self.ctls[l.control];
            let most = ctl.items.len().saturating_sub(l.rows);
            ctl.scroll = (ctl.scroll as i32 - lines).clamp(0, most as i32) as usize;
            return;
        }
        let (x, y) = self.pointer;
        let under = (0..self.ctls.len()).rev().find(|&i| {
            let c = &self.dialog.controls[i];
            let [rx, ry, rw, rh] = self.rect(i);
            matches!(c.kind, Kind::ListBox | Kind::VScrollBar)
                && self.showing(i)
                && x >= rx
                && y >= ry
                && x < rx + rw
                && y < ry + rh
        });
        let Some(i) = under else { return };
        let group = attach(&self.dialog.controls[i]);
        let scrolls = self.group_lists(group).any(|i| {
            let rows = (self.rect(i)[3] / self.line(i)).floor() as usize;
            self.ctls[i].items.len() > rows
        });
        if scrolls && (self.dialog.controls[i].kind == Kind::ListBox || self.follows(i).is_some()) {
            self.scroll_group(group, -lines);
        }
    }

    /// The top of an open list's thumb.
    fn list_thumb_y(&self, l: &List) -> f32 {
        let ctl = &self.ctls[l.control];
        let travel = (l.bar[3] - l.thumb).max(0.0);
        let most = ctl.items.len().saturating_sub(l.rows).max(1) as f32;
        l.bar[1] + travel * ctl.scroll as f32 / most
    }

    /// Scrolls an open list to its thumb held at `y`.
    fn drag_list(&mut self, l: List, y: f32) {
        let travel = (l.bar[3] - l.thumb).max(0.0);
        let ctl = &mut self.ctls[l.control];
        let most = ctl.items.len().saturating_sub(l.rows);
        if travel <= 0.0 || most == 0 {
            return;
        }
        let top = y - l.grab.unwrap_or(l.thumb / 2.0) - l.bar[1];
        ctl.scroll = ((top / travel).clamp(0.0, 1.0) * most as f32).round() as usize;
    }

    /// Whether a drop-down list is open (it takes the clicks).
    pub fn list_open(&self) -> bool {
        self.list.is_some()
    }

    pub fn close_list(&mut self) {
        self.list = None;
    }

    pub fn mouse_up(&mut self, x: f32, y: f32) -> Vec<Event> {
        let mut events = Vec::new();
        // Letting go of an open list's scroll bar leaves the list open.
        if let Some(mut l) = self.list.filter(|l| l.grab.is_some()) {
            l.grab = None;
            self.list = Some(l);
            return events;
        }
        if let Some(i) = self.dragging.take() {
            self.pressed = None;
            let name = self.dialog.controls[i].name.clone();
            events.push(Event::Changed(name.clone()));
            events.push(Event::Released(name));
            return events;
        }
        if let Some(line) = self.list_line(x, y) {
            let l = self.list.take().unwrap();
            if let Some(line) = line {
                let c = &self.dialog.controls[l.control];
                self.ctls[l.control].selected = line;
                events.push(Event::Selected(c.name.clone(), line));
            }
            return events;
        }
        let pressed = self.pressed.take();
        let hit = self.hit(x, y);
        let (Some(p), Some(h)) = (pressed, hit) else {
            return events;
        };
        if p != h {
            return events;
        }
        self.click(h, y)
    }

    /// The tab beside the one on, `step` along (wrapping round), pressed
    /// as a click would: for the pad's shoulder buttons. `tabs` are the
    /// names a screen's tabs may have; those this dialog shows and takes
    /// go in their order across the screen.
    pub fn step_tab(&mut self, tabs: &[&str], step: i32) -> Option<Vec<Event>> {
        let mut row: Vec<usize> = tabs
            .iter()
            .filter_map(|t| self.index(t))
            .filter(|&i| self.ctls[i].visible && self.ctls[i].enabled)
            .collect();
        row.sort_by(|&a, &b| self.rect(a)[0].total_cmp(&self.rect(b)[0]));
        let at = row.iter().position(|&i| self.ctls[i].on)?;
        let next = row[(at as i32 + step).rem_euclid(row.len() as i32) as usize];
        if next == row[at] {
            return None;
        }
        Some(self.click(next, 0.0))
    }

    /// What a click on control `h` does, `y` down the screen.
    fn click(&mut self, h: usize, y: f32) -> Vec<Event> {
        let mut events = Vec::new();
        let c = &self.dialog.controls[h];
        if let Some(s) = c.get("SoundPush") {
            events.push(Event::Sound(s.to_string()));
        }
        match c.kind {
            Kind::MultiState => self.ctls[h].on = !self.ctls[h].on,
            Kind::RadioButton => {
                // The dialogs tie a set of radio buttons together with
                // `AttachId` (`GroupId` in a few): picking one clears the
                // others, so only one of 8-bit and 16-bit is ever on.
                if let Some(group) = radio_group(c) {
                    for (o, ctl) in self.dialog.controls.iter().zip(&mut self.ctls) {
                        if o.kind == Kind::RadioButton && radio_group(o) == Some(group) {
                            ctl.on = false;
                        }
                    }
                }
                self.ctls[h].on = true;
            }
            Kind::DropDownList if !self.ctls[h].items.is_empty() => {
                // Lines are placed when the list is drawn.
                let ctl = &mut self.ctls[h];
                ctl.scroll = ctl.selected.saturating_sub(2);
                self.list = Some(List {
                    control: h,
                    lines: [0.0; 3],
                    rows: 0,
                    hover: None,
                    bar: [0.0; 4],
                    thumb: 0.0,
                    grab: None,
                });
            }
            Kind::ListBox => {
                let name = c.name.clone();
                let r = self.rect(h);
                let height = self.line(h);
                let ctl = &mut self.ctls[h];
                let line = ctl.scroll + ((y - r[1]) / height).max(0.0) as usize;
                if ctl.selectable && line < ctl.items.len() {
                    ctl.selected = line;
                    ctl.mark = Some(line);
                    events.push(Event::Selected(name, line));
                }
                return events;
            }
            Kind::ScrollUp | Kind::ScrollDown => {
                let by = if c.kind == Kind::ScrollUp { -1 } else { 1 };
                let (group, name) = (attach(c), c.name.clone());
                self.scroll_group(group, by);
                events.push(Event::Clicked(name));
                return events;
            }
            Kind::EditBox => self.editing = Some(h),
            _ => {}
        }
        if c.kind != Kind::EditBox && self.editing.is_some() {
            self.editing = None;
        }
        events.push(Event::Clicked(c.name.clone()));
        events
    }

    // ---- Sliders (the game's UISlider, `0x475b40`) ----

    /// How far the thumb of control `i` can travel: its size along the
    /// track less the thumb's.
    fn track(&self, i: usize) -> f32 {
        let r = self.dialog.controls[i].rect;
        let ctl = &self.ctls[i];
        if self.dialog.controls[i].kind == Kind::HScrollBar {
            r[2] as f32 - ctl.thumb.0
        } else {
            r[3] as f32 - ctl.thumb.1
        }
        .max(0.0)
    }

    fn length(&self, i: usize) -> f32 {
        let r = self.dialog.controls[i].rect;
        if self.dialog.controls[i].kind == Kind::HScrollBar {
            r[2] as f32
        } else {
            r[3] as f32
        }
    }

    /// The thumb's place as a value out of `range`, rounded down
    /// (`0x4762a0`).
    fn value_at(&self, i: usize, range: u32) -> u32 {
        let ctl = &self.ctls[i];
        let offset = if ctl.reversed {
            (self.length(i) - ctl.at) as i64
        } else {
            ctl.at as i64
        };
        let track = self.track(i) as i64;
        if track == 0 {
            return 0;
        }
        ((offset.max(0) as u64 * range as u64) as f64 / track as f64) as u32
    }

    /// Moves the thumb to show `value` on a scale of `range` (`0x476360`).
    fn put(&mut self, i: usize, value: u32, range: u32) {
        let at = if self.ctls[i].reversed {
            range.saturating_sub(value)
        } else {
            value
        };
        self.ctls[i].at = thumb_at(self.track(i), at, range);
    }

    /// Moves a slider to the pointer, as dragging does (`0x476900`).
    /// Whether it moved.
    fn drag(&mut self, i: usize, x: f32, y: f32) -> bool {
        let r = self.rect(i);
        let across = self.dialog.controls[i].kind == Kind::HScrollBar;
        let steps = self.ctls[i].steps;
        let thumb = if across {
            self.ctls[i].thumb.0
        } else {
            self.ctls[i].thumb.1
        };
        let mut offset = if across { x - r[0] } else { y - r[1] }.floor();
        if steps == 0 {
            offset -= (thumb / 2.0).floor();
        }
        let offset = offset.clamp(0.0, self.track(i).floor());
        let before = self.ctls[i].at;
        self.ctls[i].at = offset;
        if steps > 0 {
            let v = self.value_at(i, steps);
            self.put(i, v, steps);
        }
        // A slider beside a list scrolls it.
        if let Some(group) = self.follows(i) {
            let span = self.group_span(group);
            let track = self.track(i);
            if track > 0.0 {
                let first = (self.ctls[i].at / track * span as f32).round() as usize;
                self.scroll_group_to(group, first);
            }
        }
        self.ctls[i].at != before
    }

    /// A slider's value, out of its range: the thumb rounded up, scaled
    /// to the track (`0x4764a0`).
    pub fn slider(&self, name: &str) -> u32 {
        let Some(i) = self.index(name) else { return 0 };
        let ctl = &self.ctls[i];
        if let Some((value, range)) = ctl.pending {
            if range == ctl.range || range == 0 {
                return value;
            }
            return (value as u64 * ctl.range as u64 / range.max(1) as u64) as u32;
        }
        let offset = if ctl.reversed {
            (self.length(i) - ctl.at) as u32
        } else {
            ctl.at.ceil() as u32
        };
        let track = self.track(i) as u32;
        if ctl.range == 0 || track == 0 {
            return offset;
        }
        (ctl.range as u64 * offset as u64 / track as u64) as u32
    }

    /// The thumb as a value out of `range`, rounded down.
    pub fn slider_at(&self, name: &str, range: u32) -> u32 {
        let Some(i) = self.index(name) else { return 0 };
        if let Some((value, r)) = self.ctls[i].pending {
            return (value as u64 * range as u64 / r.max(1) as u64) as u32;
        }
        self.value_at(i, range)
    }

    /// Moves the named slider to show `value` on a scale of `range`, or
    /// on its own scale if `range` is `None`.
    pub fn set_slider(&mut self, name: &str, value: u32, range: Option<u32>) {
        let Some(i) = self.index(name) else { return };
        let range = range.unwrap_or(self.ctls[i].range);
        if self.ctls[i].thumb == (0.0, 0.0) {
            // The thumb's size is known once it is drawn.
            self.ctls[i].pending = Some((value, range));
            return;
        }
        self.put(i, value, range);
    }

    /// The values a slider steps through (`0x476470`).
    pub fn set_steps(&mut self, name: &str, count: u32) {
        if let Some(c) = self.ctl(name) {
            c.steps = count.saturating_sub(1);
        }
    }

    // ---- Lists and their scroll bars, grouped by `AttachId` ----

    /// The list group a scroll bar without steps follows.
    fn follows(&self, i: usize) -> Option<i32> {
        let c = &self.dialog.controls[i];
        if c.kind != Kind::VScrollBar || self.ctls[i].steps > 0 {
            return None;
        }
        let group = attach(c)?;
        self.dialog
            .controls
            .iter()
            .any(|o| o.kind == Kind::ListBox && attach(o) == Some(group))
            .then_some(group)
    }

    /// How many lines the group's lists can scroll through.
    fn group_span(&self, group: i32) -> usize {
        self.group_lists(Some(group))
            .map(|i| {
                let rows = (self.rect(i)[3] / self.line(i)).floor() as usize;
                self.ctls[i].items.len().saturating_sub(rows)
            })
            .max()
            .unwrap_or(0)
    }

    fn group_lists(&self, group: Option<i32>) -> impl Iterator<Item = usize> + '_ {
        (0..self.ctls.len()).filter(move |&i| {
            let c = &self.dialog.controls[i];
            c.kind == Kind::ListBox && group.is_some() && attach(c) == group
        })
    }

    fn scroll_group_to(&mut self, group: i32, first: usize) {
        let lists: Vec<usize> = self.group_lists(Some(group)).collect();
        for i in lists {
            let rows = (self.rect(i)[3] / self.line(i)).floor() as usize;
            let ctl = &mut self.ctls[i];
            ctl.scroll = first.min(ctl.items.len().saturating_sub(rows));
        }
        self.follow_lists(group);
    }

    /// Scrolls every list of `group` by `by` lines.
    pub fn scroll_group(&mut self, group: Option<i32>, by: i32) {
        let Some(group) = group else { return };
        let first = self
            .group_lists(Some(group))
            .map(|i| self.ctls[i].scroll)
            .max()
            .unwrap_or(0);
        self.scroll_group_to(group, (first as i32 + by).max(0) as usize);
    }

    /// The group's scroll bars to where its lists are.
    fn follow_lists(&mut self, group: i32) {
        let span = self.group_span(group);
        let first = self
            .group_lists(Some(group))
            .map(|i| self.ctls[i].scroll)
            .max()
            .unwrap_or(0);
        for i in 0..self.ctls.len() {
            if self.follows(i) == Some(group) && Some(i) != self.dragging {
                let track = self.track(i);
                self.ctls[i].at = if span == 0 {
                    0.0
                } else {
                    (first as f32 * track / span as f32).min(track)
                };
            }
        }
    }

    /// Fills a list box with lines that break at its width, showing the
    /// last of them (the lobby chat: a long line goes on below, rather
    /// than past the box and under its scroll bar).
    pub fn set_broken_items(&mut self, name: &str, lines: Vec<String>) {
        if let Some(c) = self.ctl(name) {
            c.lines = Some(lines);
            c.broken_at = 0.0;
        }
    }

    /// Breaks the lines of the lists that asked for it, once per width.
    fn break_lists(&mut self, ui: &mut Ui, gfx: &mut Gfx) {
        for i in 0..self.ctls.len() {
            if self.ctls[i].lines.is_none() {
                continue;
            }
            let c = &self.dialog.controls[i];
            let rect = self.rect(i);
            let lm = c.props.int("TextLMargin").unwrap_or(0) as f32;
            let width = (rect[2] - 2.0 * lm).max(20.0);
            if self.ctls[i].broken_at == width {
                continue;
            }
            let (pt, bold) = self.font(c);
            let mut items = Vec::new();
            for line in self.ctls[i].lines.as_deref().unwrap_or_default() {
                items.extend(break_line(ui, gfx, line, width, pt, bold));
            }
            let rows = (rect[3] / self.line(i)).floor().max(1.0) as usize;
            let group = attach(c);
            let ctl = &mut self.ctls[i];
            ctl.selected = items.len().saturating_sub(1);
            ctl.scroll = items.len().saturating_sub(rows);
            ctl.items = items;
            ctl.broken_at = width;
            if let Some(group) = group {
                self.follow_lists(group);
            }
        }
    }

    /// Lets the pointer pick a list box's lines.
    pub fn set_wrap(&mut self, name: &str, on: bool) {
        if let Some(c) = self.ctl(name) {
            c.wrap = on;
        }
    }

    /// A list's colour for its picked line, as the game's BGR.
    pub fn set_select_color(&mut self, name: &str, bgr: i32) {
        if let Some(i) = self.index(name) {
            let props = &mut self.dialog.controls[i].props.0;
            props.retain(|(k, _)| !k.eq_ignore_ascii_case("SelectColor"));
            props.push(("SelectColor".into(), bgr.to_string()));
        }
    }

    /// A control's text colour, as the game's BGR (`0x471c70`).
    pub fn set_color(&mut self, name: &str, bgr: i32) {
        if let Some(i) = self.index(name) {
            let props = &mut self.dialog.controls[i].props.0;
            props.retain(|(k, _)| !k.eq_ignore_ascii_case("TextColor"));
            props.push(("TextColor".into(), bgr.to_string()));
        }
    }

    /// A control's text alignment, as the game's flags (`0x471cd0`, read
    /// by `0x4705f0`): 2 centred across, 4 to the right, 0x10 centred
    /// down, 0x20 to the bottom.
    pub fn set_align(&mut self, name: &str, flags: u32) {
        if let Some(i) = self.index(name) {
            let across = match flags {
                f if f & 2 != 0 => "CENTER",
                f if f & 4 != 0 => "RIGHT",
                _ => "LEFT",
            };
            let down = match flags {
                f if f & 0x10 != 0 => "MIDDLE",
                f if f & 0x20 != 0 => "BOTTOM",
                _ => "TOP",
            };
            let props = &mut self.dialog.controls[i].props.0;
            props.retain(|(k, _)| !k.eq_ignore_ascii_case("TextAlign") && !k.eq_ignore_ascii_case("TextAlignV"));
            props.push(("TextAlign".into(), across.into()));
            props.push(("TextAlignV".into(), down.into()));
        }
    }

    pub fn set_selectable(&mut self, name: &str, on: bool) {
        if let Some(c) = self.ctl(name) {
            c.selectable = on;
        }
    }

    /// Picks a list box's line (or none), as a click would.
    pub fn mark(&mut self, name: &str, line: Option<usize>) {
        if let Some(c) = self.ctl(name) {
            c.mark = line.filter(|&l| l < c.items.len());
            if let Some(l) = c.mark {
                c.selected = l;
            }
        }
    }

    /// The list box line picked, if any.
    pub fn marked(&self, name: &str) -> Option<usize> {
        self.get(name).and_then(|c| c.mark)
    }

    // ---- Edit boxes ----

    /// Gives an edit box the keyboard (or none).
    pub fn edit(&mut self, name: Option<&str>) {
        self.editing = name.and_then(|n| self.index(n));
    }

    pub fn editing(&self) -> Option<&str> {
        self.editing.map(|i| self.dialog.controls[i].name.as_str())
    }

    /// What the edit box with the keyboard holds, if one has it.
    pub fn editing_text(&self) -> Option<String> {
        self.editing.map(|i| self.ctls[i].text.clone().unwrap_or_default())
    }

    /// A key typed into the edit box that has the keyboard: letters it
    /// takes up to its length, backspace, and Return or Tab to leave it.
    pub fn type_char(&mut self, c: char) -> Vec<Event> {
        let Some(i) = self.editing else {
            return Vec::new();
        };
        let name = self.dialog.controls[i].name.clone();
        let ctl = &mut self.ctls[i];
        let text = ctl.text.get_or_insert_with(String::new);
        match c {
            '\u{8}' => {
                text.pop();
            }
            '\r' | '\n' | '\t' => {
                self.editing = None;
                return vec![Event::Released(name)];
            }
            c if c >= ' '
                && text.chars().count() < ctl.max_len
                && (ctl.allowed.is_empty()
                    || c.is_ascii_alphanumeric()
                    || ctl.allowed.contains(c)) =>
            {
                text.push(c)
            }
            _ => return Vec::new(),
        }
        vec![Event::Changed(name)]
    }

    /// The image control `i` shows now.
    fn image_for(&self, i: usize, now: f32) -> Option<String> {
        let c = &self.dialog.controls[i];
        let ctl = &self.ctls[i];
        if c.get("FX").is_some() {
            return self.fx_frame(i, now).0;
        }
        let key = match c.kind {
            Kind::MultiState => {
                let state = format!(
                    "{}{}",
                    if ctl.enabled { "State" } else { "StateDisable" },
                    ctl.on as u8
                );
                return c
                    .anim(&state)
                    .or_else(|| c.anim(&format!("State{}", ctl.on as u8)))
                    .map(str::to_string);
            }
            Kind::RadioButton => match (ctl.on, ctl.enabled) {
                (true, true) => "AnimOn",
                (true, false) => "AnimOnDisable",
                (false, true) => "AnimOff",
                (false, false) => "AnimOffDisable",
            },
            _ if !ctl.enabled => "AnimDisable",
            _ if self.pressed == Some(i) && self.hover == Some(i) => "AnimPush",
            _ if self.hover == Some(i) => "AnimFocus",
            _ => "AnimNorm",
        };
        c.anim(key)
            .or_else(|| c.anim("AnimNorm"))
            .map(str::to_string)
    }

    pub fn draw(&mut self, ui: &mut Ui, gfx: &mut Gfx, now: f32) {
        self.draw_under(ui, gfx, now);
        self.draw_list(ui, gfx);
    }

    /// The dialog without its open drop-down list, for a screen that draws
    /// something of its own over the dialog and the list over that.
    pub fn draw_under(&mut self, ui: &mut Ui, gfx: &mut Gfx, now: f32) {
        self.draw_background(ui, gfx);
        self.draw_controls(ui, gfx, now);
    }

    /// Only the dialog's background picture.
    pub fn draw_background(&mut self, ui: &mut Ui, gfx: &mut Gfx) {
        if let Some(bg) = self.dialog.background() {
            let t = if self.clear.is_empty() { ui.image(gfx, &self.pack, bg) } else { ui.painted_out(gfx, &self.pack, bg, &self.clear) };
            if let Some(t) = t {
                gfx.sprites.image(t, self.origin.0, self.origin.1);
            }
        }
    }

    /// The controls without the background or an open drop-down list,
    /// for a screen that draws something between them (the main menu's
    /// movie).
    pub fn draw_controls(&mut self, ui: &mut Ui, gfx: &mut Gfx, now: f32) {
        self.break_lists(ui, gfx);
        self.draw_some(ui, gfx, now, 0..self.ctls.len());
    }

    /// The controls in `range` (by their order in the dialog), for
    /// something drawn among them.
    pub fn draw_some(
        &mut self,
        ui: &mut Ui,
        gfx: &mut Gfx,
        now: f32,
        range: std::ops::Range<usize>,
    ) {
        for i in range {
            if !self.showing(i) {
                continue;
            }
            let c = &self.dialog.controls[i];
            let rect = self.rect(i);
            let mut text_rect = rect;
            let mut boxed = false;
            if matches!(c.kind, Kind::HScrollBar | Kind::VScrollBar) {
                self.draw_slider(ui, gfx, i);
                continue;
            }
            if c.kind == Kind::DropDownList {
                // The text's box at the left, the arrow at the right.
                if let Some(t) = c
                    .anim("AnimTextBack")
                    .and_then(|n| ui.image(gfx, self.pack_of(i), n))
                {
                    let (w, h) = (gfx.sprites.size(t).0 as f32, gfx.sprites.size(t).1 as f32);
                    if w > rect[2] + 0.5 {
                        // Narrower than its picture (the fork's copies):
                        // the picture's left part, then its right edge.
                        let edge = 4.0_f32.min(rect[2] / 2.0);
                        let left = rect[2] - edge;
                        gfx.sprites.quad(t, [0.0, 0.0, left / w, 1.0], [rect[0], rect[1], left, h], [1.0; 4]);
                        gfx.sprites.quad(t, [1.0 - edge / w, 0.0, 1.0, 1.0], [rect[0] + left, rect[1], edge, h], [1.0; 4]);
                        text_rect = [rect[0], rect[1], rect[2], h];
                    } else {
                        gfx.sprites.image(t, rect[0], rect[1]);
                        text_rect = [rect[0], rect[1], w, h];
                    }
                }
                if let Some(t) = self
                    .image_for(i, now)
                    .and_then(|n| ui.image(gfx, self.pack_of(i), &n))
                {
                    let (w, _) = gfx.sprites.size(t);
                    gfx.sprites.image(t, rect[0] + rect[2] - w as f32, rect[1]);
                }
            } else if let Some(face) = self.ctls[i].face {
                // Its own plate in an ink edge, ringed in lime while the
                // pointer or the pad is on it (as the new look's menus
                // ring theirs).
                if self.hover == Some(i) && self.ctls[i].enabled {
                    ui.fill(gfx, [rect[0] - 2.0, rect[1] - 2.0, rect[2] + 4.0, rect[3] + 4.0], color(0x4ac2a3));
                }
                ui.fill(gfx, rect, color(face.ink));
                ui.fill(gfx, [rect[0] + 1.0, rect[1] + 1.0, rect[2] - 2.0, rect[3] - 2.0], color(face.fill));
                if let Some(text) = self.ctls[i].text.clone().filter(|t| !t.is_empty()) {
                    let mut plain = c.clone();
                    plain.props.0.retain(|(k, _)| !["TextColor", "TextAlign", "TextAlignV"].iter().any(|n| k.eq_ignore_ascii_case(n)));
                    plain.props.0.push(("TextColor".into(), face.ink.to_string()));
                    plain.props.0.push(("TextAlign".into(), "CENTER".into()));
                    plain.props.0.push(("TextAlignV".into(), "MIDDLE".into()));
                    self.draw_text(ui, gfx, &plain, rect, &text, false);
                }
                continue;
            } else if let Some(t) = self
                .image_for(i, now)
                .and_then(|n| ui.image(gfx, self.pack_of(i), &n))
            {
                let (w, h) = gfx.sprites.size(t);
                gfx.sprites.image(t, rect[0], rect[1]);
                // Check boxes and radio buttons put their text after the box,
                // however it is aligned (the options pages have both); a
                // picture as wide as the control is a button's face.
                boxed = matches!(c.kind, Kind::MultiState | Kind::RadioButton)
                    && c.get("TextAlign") != Some("CENTER")
                    && (w as f32) < rect[2] / 2.0;
                if boxed {
                    text_rect = [
                        rect[0] + w as f32,
                        rect[1],
                        rect[2] - w as f32,
                        rect[3].max(h as f32),
                    ];
                }
            }
            if self.ctls[i].fx.is_some() {
                continue;
            }
            let ctl = &self.ctls[i];
            if c.kind == Kind::ListBox {
                // A line per item, as many as fit.
                let height = self.line(i);
                let rows = (rect[3] / height).floor() as usize;
                let items: Vec<String> = ctl
                    .items
                    .iter()
                    .skip(ctl.scroll)
                    .take(rows)
                    .cloned()
                    .collect();
                for (k, item) in items.iter().enumerate() {
                    let line = [rect[0], rect[1] + k as f32 * height, rect[2], height];
                    // The picked line on its box (`SelectBoxColor`), in
                    // `SelectColor`; a list that names neither puts it on
                    // a light blue box in its own colour (the profiles).
                    let picked = ctl.mark == Some(ctl.scroll + k);
                    let plain = c.props.get("SelectColor").is_none()
                        && c.props.get("SelectBoxColor").is_none();
                    if picked {
                        let b = c.props.int("SelectBoxColor");
                        if let Some(b) = b.or(plain.then_some(SELECT_BOX)) {
                            ui.fill(gfx, line, color(b));
                        }
                    }
                    self.draw_text(ui, gfx, c, line, item, picked && !plain);
                }
                continue;
            }
            let text = match c.kind {
                Kind::DropDownList if !ctl.items.is_empty() => ctl.item(),
                _ => ctl.text.as_deref(),
            };
            let editing = self.editing == Some(i);
            // Static text with room for two lines is drawn as GDI's word
            // break draws it: from the top, whatever `TextAlignV` says.
            let tall = c.kind == Kind::StaticText && {
                let (pt, bold) = self.font(c);
                ui.text(gfx, "Ag", pt, bold)
                    .is_some_and(|t| text_rect[3] >= 2.0 * gfx.sprites.size(t).1 as f32)
            };
            if ctl.wrap || tall {
                let text = text.unwrap_or("").to_string();
                self.draw_wrapped(ui, gfx, c, text_rect, &text);
                continue;
            }
            if let Some(text) = text.filter(|t| !t.is_empty() || editing) {
                let mut text = text.to_string();
                if editing && (now * 2.0).fract() < 0.5 {
                    text.push('|');
                }
                // Only a control with a SelectColor lights its text under
                // the pointer; the rest keep theirs (the captures' Easy,
                // Race Statistics and Advanced...).
                let focus = self.hover == Some(i)
                    && c.props.int("SelectColor").is_some()
                    && !matches!(
                        c.kind,
                        Kind::DropDownList | Kind::EditBox | Kind::StaticText
                    );
                if boxed {
                    // The original centres a box's text on it, whatever
                    // `TextAlignV` says.
                    let mut middle = c.clone();
                    middle
                        .props
                        .0
                        .retain(|(k, _)| !k.eq_ignore_ascii_case("TextAlignV"));
                    middle.props.0.push(("TextAlignV".into(), "MIDDLE".into()));
                    // A greyed one's text greys with its box.
                    if !self.ctls[i].enabled {
                        middle.props.0.retain(|(k, _)| !k.eq_ignore_ascii_case("TextColor"));
                        middle.props.0.push(("TextColor".into(), GREYED.to_string()));
                    }
                    self.draw_text(ui, gfx, &middle, text_rect, &text, focus);
                } else if c.kind == Kind::Button
                    && !self.ctls[i].enabled
                    && c.props.int("TextColor").unwrap_or(0xffffff) == 0xffffff
                {
                    // A greyed button's white text greys too (the empty
                    // name box's OK).
                    let mut grey = c.clone();
                    grey.props
                        .0
                        .retain(|(k, _)| !k.eq_ignore_ascii_case("TextColor"));
                    grey.props.0.push(("TextColor".into(), GREYED.to_string()));
                    self.draw_text(ui, gfx, &grey, text_rect, &text, false);
                } else {
                    self.draw_text(ui, gfx, c, text_rect, &text, focus);
                }
            } else if editing && (now * 2.0).fract() < 0.5 {
                self.draw_text(ui, gfx, c, text_rect, "|", false);
            }
        }
    }

    /// Text broken into lines at words to fit the control's width, and
    /// at its own line breaks.
    fn draw_wrapped(&self, ui: &mut Ui, gfx: &mut Gfx, c: &Control, rect: [f32; 4], text: &str) {
        let (pt, bold) = self.font(c);
        let mut lines: Vec<String> = Vec::new();
        for para in text.split('\n') {
            let mut line = String::new();
            for word in para.split(' ') {
                let tried = if line.is_empty() {
                    word.to_string()
                } else {
                    format!("{line} {word}")
                };
                if !line.is_empty() && ui.text_width(gfx, &tried, pt, bold) > rect[2] {
                    lines.push(std::mem::take(&mut line));
                    line = word.to_string();
                } else {
                    line = tried;
                }
            }
            lines.push(line);
        }
        let height = ui
            .text(gfx, "Ag", pt, bold)
            .map_or(pt.ceil(), |t| gfx.sprites.size(t).1 as f32);
        for (k, line) in lines.iter().enumerate() {
            if line.trim().is_empty() {
                continue;
            }
            let r = [rect[0], rect[1] + k as f32 * height, rect[2], height];
            let mut top = c.clone();
            top.props
                .0
                .retain(|(k, _)| !k.eq_ignore_ascii_case("TextAlignV"));
            self.draw_text(ui, gfx, &top, r, line, false);
        }
    }

    /// How far apart a list box's lines are: its font's cell (Arial's
    /// ascent and descent, each to whole pixels) and one more, which
    /// puts the controls page's small font 13 apart as the original does.
    fn line(&self, i: usize) -> f32 {
        let (pt, _) = self.font(&self.dialog.controls[i]);
        let em = em_of(pt);
        (em * 0.905).round() + (em * 0.212).round() + 1.0
    }

    /// A control's text height and weight.
    fn font(&self, c: &Control) -> (f32, bool) {
        let font = |key: &str| {
            c.get(key)
                .or_else(|| self.dialog.info.get(key))
                .map(str::to_string)
        };
        let pt = font("FontHeight")
            .and_then(|h| h.parse().ok())
            .unwrap_or(14.25);
        let bold = font("Bold")
            .and_then(|b| b.parse::<i32>().ok())
            .unwrap_or(700)
            >= 600;
        (pt, bold)
    }

    /// Draws a slider: the track, centred in the control's box, and the
    /// thumb over it (`0x475e70`).
    fn draw_slider(&mut self, ui: &mut Ui, gfx: &mut Gfx, i: usize) {
        let c = &self.dialog.controls[i];
        let r = self.rect(i);
        let across = c.kind == Kind::HScrollBar;
        if let Some(t) = c
            .anim("AnimNorm")
            .and_then(|n| ui.image(gfx, self.pack_of(i), n))
        {
            let (w, h) = gfx.sprites.size(t);
            let (x, y) = if across {
                (r[0], r[1] + ((r[3] - h as f32) / 2.0).max(0.0).floor())
            } else {
                (r[0] + ((r[2] - w as f32) / 2.0).max(0.0).floor(), r[1])
            };
            gfx.sprites.image(t, x, y);
        }
        let enabled = self.ctls[i].enabled;
        let greyed = c.anim("AnimThumbDisable").filter(|_| !enabled);
        // Without a greyed thumb of its own, a greyed slider's is dimmed.
        let dim = !enabled && greyed.is_none();
        let thumb = greyed
            .or_else(|| c.anim("AnimThumb"))
            .and_then(|n| ui.image(gfx, self.pack_of(i), n));
        let Some(t) = thumb else { return };
        // A list's bar has no thumb while its lines all fit (the replays,
        // the records, the Pro-Circuit careers), unless it has arrows too
        // (the profiles).
        let arrows = |g| {
            self.dialog.controls.iter().any(|o| {
                matches!(o.kind, Kind::ScrollUp | Kind::ScrollDown) && attach(o) == Some(g)
            })
        };
        if self
            .follows(i)
            .is_some_and(|g| self.group_span(g) == 0 && !arrows(g))
        {
            return;
        }
        let (w, h) = gfx.sprites.size(t);
        if self.ctls[i].thumb == (0.0, 0.0) {
            self.ctls[i].thumb = (w as f32, h as f32);
            if let Some((value, range)) = self.ctls[i].pending.take() {
                self.put(i, value, range);
            }
            if let Some(group) = self.follows(i) {
                self.follow_lists(group);
            }
        }
        let at = self.ctls[i].at.floor();
        let (x, y) = if across {
            (r[0] + at, r[1] + ((r[3] - h as f32) / 2.0).floor())
        } else {
            (r[0] + ((r[2] - w as f32) / 2.0).floor(), r[1] + at)
        };
        let tint = if dim { [0.45, 0.45, 0.45, 1.0] } else { [1.0; 4] };
        gfx.sprites.quad(t, [0.0, 0.0, 1.0, 1.0], [x, y, w as f32, h as f32], tint);
    }

    /// Whether the control under the pointer has a tip to show.
    pub fn has_tip(&self) -> bool {
        self.hover
            .is_some_and(|i| tip_text(&self.dialog.controls[i]).is_some())
    }

    /// The tip (`ToolTipText`) of the control the pointer has rested on
    /// for a moment, in the game's small Arial (`CreateFont` 12, the GUI
    /// manager's), on a dark box under the pointer.
    /// Keeps time on every dialog, and draws only where `show`.
    pub fn draw_tip(&mut self, ui: &mut Ui, gfx: &mut Gfx, now: f32, show: bool) {
        if self.tip.0 != self.hover {
            self.tip = (self.hover, now);
            return;
        }
        if !show || self.pressed.is_some() || self.list.is_some() || now - self.tip.1 < TIP_DELAY {
            return;
        }
        let Some(text) = self.hover.and_then(|i| tip_text(&self.dialog.controls[i])) else {
            return;
        };
        let Some(t) = ui.tip_text(gfx, &text, TIP_EM) else {
            return;
        };
        // As captured from the original: an opaque grey box 14 high with a
        // light rim, centred under the pointer 16 below its tip and kept on
        // screen, the text's ink 2 in from the left.
        let (tw, th) = gfx.sprites.size(t);
        let (tw, th) = (tw as f32, th as f32);
        let (w, h) = (tw + 2.0, 14.0);
        let x = (self.pointer.0 - w / 2.0).round().min(640.0 - w).max(0.0);
        let mut y = (self.pointer.1 + 16.0).round();
        if y + h > 480.0 {
            y = (self.pointer.1 - h - 2.0).round();
        }
        ui.fill(gfx, [x, y, w, h], color(0x838183));
        ui.fill(gfx, [x + 1.0, y + 1.0, w - 2.0, h - 2.0], color(0x414041));
        gfx.sprites.quad(
            t,
            [0.0, 0.0, 1.0, 1.0],
            [x + 1.0, y + ((h - th) / 2.0).floor(), tw, th],
            color(0xcdcecd),
        );
    }

    /// An open drop-down list, over everything else.
    pub fn draw_list(&mut self, ui: &mut Ui, gfx: &mut Gfx) {
        let Some(mut l) = self.list else { return };
        let c = &self.dialog.controls[l.control];
        let rect = self.rect(l.control);
        let top_h = c
            .anim("AnimTextBack")
            .and_then(|n| ui.image(gfx, &self.pack, n))
            .map_or(rect[3], |t| gfx.sprites.size(t).1 as f32);
        let (x, y) = (rect[0], rect[1] + top_h);
        let (mut w, mut h) = (rect[2], LINE * 6.0);
        if let Some(t) = c
            .anim("AnimListBack")
            .and_then(|n| ui.image(gfx, &self.pack, n))
        {
            let (tw, th) = gfx.sprites.size(t);
            (w, h) = (tw as f32, th as f32);
            gfx.sprites.image(t, x, y);
        } else {
            ui.fill(gfx, [x, y, w, h], [0.0, 0.0, 0.0, 0.85]);
        }
        let rows = ((h - 2.0) / LINE).floor().max(1.0) as usize;
        let ctl = &mut self.ctls[l.control];
        ctl.scroll = ctl.scroll.min(ctl.items.len().saturating_sub(rows));
        let ctl = &self.ctls[l.control];
        let mut lines_w = w;
        let (mut bar, mut thumb_h) = ([0.0; 4], 0.0);
        if ctl.items.len() > rows {
            if let Some(t) = c
                .anim("AnimScrollBack")
                .and_then(|n| ui.image(gfx, &self.pack, n))
            {
                let (sw, sh) = gfx.sprites.size(t);
                lines_w = w - sw as f32;
                gfx.sprites.image(t, x + lines_w, y);
                if let Some(thumb) = c
                    .anim("AnimThumb")
                    .and_then(|n| ui.image(gfx, &self.pack, n))
                {
                    let (tw, th) = gfx.sprites.size(thumb);
                    let travel = (sh as f32 - th as f32).max(0.0);
                    let most = (ctl.items.len() - rows).max(1) as f32;
                    let ty = y + travel * ctl.scroll as f32 / most;
                    gfx.sprites
                        .image(thumb, x + lines_w + (sw as f32 - tw as f32) / 2.0, ty);
                    bar = [x + lines_w, y, sw as f32, sh as f32];
                    thumb_h = th as f32;
                }
            }
        }
        l.bar = bar;
        l.thumb = thumb_h;
        l.lines = [x, y + 1.0, lines_w];
        l.rows = rows;
        self.list = Some(l);
        let items: Vec<(usize, String)> = ctl
            .items
            .iter()
            .enumerate()
            .skip(ctl.scroll)
            .take(rows)
            .map(|(i, s)| (i, s.clone()))
            .collect();
        for (k, (i, item)) in items.into_iter().enumerate() {
            let line = [x, y + 1.0 + k as f32 * LINE, lines_w, LINE];
            let mut left = c.clone();
            left.props
                .0
                .retain(|(k, _)| !k.eq_ignore_ascii_case("TextAlignV"));
            left.props.0.push(("TextAlignV".into(), "MIDDLE".into()));
            self.draw_text(ui, gfx, &left, line, &item, l.hover == Some(i));
        }
    }

    fn draw_text(
        &self,
        ui: &mut Ui,
        gfx: &mut Gfx,
        c: &Control,
        rect: [f32; 4],
        text: &str,
        focus: bool,
    ) {
        let font = |key: &str| {
            c.get(key)
                .or_else(|| self.dialog.info.get(key))
                .map(str::to_string)
        };
        let pt = font("FontHeight")
            .and_then(|h| h.parse().ok())
            .unwrap_or(14.25);
        let bold = font("Bold")
            .and_then(|b| b.parse::<i32>().ok())
            .unwrap_or(700)
            >= 600;
        let italic = font("Italic")
            .and_then(|b| b.split('\'').next()?.trim().parse::<i32>().ok())
            .is_some_and(|i| i != 0);
        let Some(t) = ui.text_in(gfx, text, pt, bold, italic) else {
            return;
        };
        let (w, h) = gfx.sprites.size(t);
        let (w, h) = (w as f32, h as f32);
        let lm = c.props.int("TextLMargin").unwrap_or(0) as f32;
        let tm = c.props.int("TextTMargin").unwrap_or(0) as f32;
        let x = match c.get("TextAlign").unwrap_or("LEFT") {
            "CENTER" => rect[0] + (rect[2] - w) / 2.0,
            "RIGHT" if !matches!(c.kind, Kind::MultiState | Kind::RadioButton) => {
                rect[0] + rect[2] - w - lm
            }
            _ => rect[0] + lm,
        };
        let y = match c.get("TextAlignV").unwrap_or("TOP") {
            "MIDDLE" => rect[1] + (rect[3] - h) / 2.0,
            // The top margin keeps bottom text off the edge too (the tabs).
            "BOTTOM" => rect[1] + rect[3] - h - tm,
            _ => rect[1] + tm,
        };
        let colour = if focus {
            c.props
                .int("SelectColor")
                .map(color)
                .unwrap_or([1.0, 0.85, 0.2, 1.0])
        } else {
            color(c.props.int("TextColor").unwrap_or(0xffffff))
        };
        if c.props.flag("TextDrop").unwrap_or(false) {
            let drop = color(c.props.int("DropColor").unwrap_or(0));
            gfx.sprites.quad(
                t,
                [0.0, 0.0, 1.0, 1.0],
                [x.round() + 1.0, y.round() + 1.0, w, h],
                drop,
            );
        }
        gfx.sprites.quad(
            t,
            [0.0, 0.0, 1.0, 1.0],
            [x.round(), y.round(), w, h],
            colour,
        );
    }
}

/// Whether `(x, y)` is on an open list's scroll bar.
fn on_bar(l: &List, x: f32, y: f32) -> bool {
    let [bx, by, bw, bh] = l.bar;
    bw > 0.0 && x >= bx && x < bx + bw && y >= by && y < by + bh
}

/// The set of radio buttons a radio button belongs to: its `AttachId`,
/// else its `GroupId`.
fn radio_group(c: &Control) -> Option<i32> {
    attach(c).or_else(|| c.props.int("GroupId").filter(|&g| g != 0))
}

/// The list group a control belongs to (`AttachId`).
fn attach(c: &Control) -> Option<i32> {
    c.props.int("AttachId").filter(|&a| a != 0)
}

/// `MultiPullDown0015` → (`MultiPullDown`, 15).
fn split_number(name: &str) -> (&str, u32) {
    let digits = name.len() - name.trim_end_matches(|c: char| c.is_ascii_digit()).len();
    let (stem, n) = name.split_at(name.len() - digits);
    (stem, n.parse().unwrap_or(0))
}

/// Where a slider's thumb goes on a `track` pixels long to show `at`
/// out of `range` (`0x476360`).
fn thumb_at(track: f32, at: u32, range: u32) -> f32 {
    if range == 0 {
        return at as f32;
    }
    ((track.floor() as u64 * at as u64) as f64 / range as f64).min(track as f64) as f32
}

/// The step of `steps` nearest a thumb `offset` pixels along its track.
fn nearest_step(offset: f32, track: f32, steps: u32) -> u32 {
    if track <= 0.0 {
        return 0;
    }
    ((offset.max(0.0) * steps as f32 / track).round() as u32).min(steps)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The pad steps a slider with ticks through every step, up to the
    /// last and down to the first, whatever its length (the Graphics
    /// page's quality, 10 ticks, stuck at 1 going up).
    #[test]
    fn a_pad_steps_a_slider_through_all_its_ticks() {
        for track in 20..260 {
            let track = track as f32;
            for steps in 1..25 {
                let mut at = thumb_at(track, 0, steps);
                for want in (1..=steps).chain((0..steps).rev()) {
                    let now = nearest_step(at, track, steps);
                    let to = if want > now { now + 1 } else { now - 1 };
                    assert_eq!(to, want, "track {track}, {steps} steps");
                    at = thumb_at(track, to, steps);
                }
            }
        }
    }

    #[cfg(not(any(windows, target_os = "macos")))]
    #[test]
    fn with_no_system_fonts_the_text_is_built_in() {
        let none = Fonts { regular: None, bold: None, bold_italic: None, italic: None }.or_built_in();
        assert!(none.regular.is_some() && none.bold.is_some() && none.italic.is_some() && none.bold_italic.is_some());
    }

    #[test]
    fn smooth_upscale_keeps_flat_colour_and_clear_edges() {
        // A red square in the middle of a clear picture.
        let mut rgba = vec![0u8; 8 * 8 * 4];
        for y in 2..6 {
            for x in 2..6 {
                rgba[(y * 8 + x) * 4..][..4].copy_from_slice(&[200, 0, 0, 255]);
            }
        }
        let big = smooth_upscale(&tga::Image { width: 8, height: 8, rgba }, 4);
        assert_eq!((big.width, big.height), (32, 32));
        assert_eq!(big.pixel(16, 16), [200, 0, 0, 255]);
        assert_eq!(big.pixel(0, 0)[3], 0);
        // An edge pixel half see-through is still red, not darkened.
        let edge = big.pixel(8, 16);
        assert!(edge[3] > 0 && edge[3] < 255 && edge[0] >= 190, "{edge:?}");
    }

    #[test]
    fn numbers_and_colours() {
        assert_eq!(split_number("SinglePullDown0015"), ("SinglePullDown", 15));
        assert_eq!(
            color(16693626),
            [
                0x7a as f32 / 255.0,
                0xb9 as f32 / 255.0,
                0xfe as f32 / 255.0,
                1.0
            ]
        );
    }

    /// A long race's clock makes a new text each frame: the old ones must
    /// go, or the graphics memory fills (issue #80, a crash after 20 to 60
    /// minutes). Needs a GPU (or a software one); skipped without.
    #[test]
    fn a_long_race_clock_keeps_the_texture_count_flat() {
        let Ok((_, device, queue)) = pollster::block_on(crate::gpu(None)) else {
            eprintln!("no GPU: skipped");
            return;
        };
        let format = wgpu::TextureFormat::Rgba8UnormSrgb;
        let target = crate::offscreen(&device, format, 64, 48);
        let view = target.create_view(&Default::default());
        let mut sprites = crate::sprites::Sprites::new(&device, format);
        let mut ui = Ui::new(Path::new("/nonexistent-game"));
        let mut most = 0;
        // Ten minutes at 30 frames a second: the race and lap clocks, and
        // a label that stays.
        for frame in 0..18_000u32 {
            let t = frame as f32 / 30.0;
            let mut gfx = Gfx { sprites: &mut sprites, device: &device, queue: &queue };
            for text in [format!("Time {}", crate::hud::clock_text(t)), format!("Lap {}", crate::hud::clock_text(t * 0.7)), "Position 1 / 8".into()] {
                let id = ui.text(&mut gfx, &text, 10.0, false).expect("text drawn");
                gfx.sprites.quad(id, [0.0, 0.0, 1.0, 1.0], [0.0, 0.0, 10.0, 10.0], [1.0; 4]);
            }
            let mut encoder = device.create_command_encoder(&Default::default());
            sprites.render(&device, &mut encoder, &view, (64, 48), true);
            queue.submit([encoder.finish()]);
            if frame % 300 == 0 {
                let _ = device.poll(wgpu::PollType::wait_indefinitely());
            }
            most = most.max(sprites.live());
        }
        // 36,000 different texts were drawn; no more than the kept ones live.
        assert!(most <= TEXTS_KEPT + 8, "{most} textures alive");
        assert!(ui.texts.len() <= TEXTS_KEPT);
    }
}

/// How many times over the Sharper menu art extra scales the original's
/// menu pictures: enough for a 1440p screen, and the drawing's filter
/// takes it to any other size.
const SHARP_SCALE: u32 = 3;

/// The original's menu picture `img` scaled up with the xBR pixel-art
/// filter, covering the same 640x480 pixels: edges smoothed, nothing new
/// drawn. Its clear pixels already carry the art's own colour, so the
/// rounded edges fade out without a magenta rim.
/// Fills `[x, y, w, h]` of a `w`×`h` RGBA picture from the pixels just
/// outside it: a Coons patch of its four edges (each blended in from the
/// opposite sides, less the corners counted twice).
fn paint_out(rgba: &mut [u8], width: usize, height: usize, [x, y, w, h]: [i32; 4]) {
    let (x0, y0) = ((x - 1).max(0) as usize, (y - 1).max(0) as usize);
    let (x1, y1) = (((x + w).max(0) as usize).min(width - 1), ((y + h).max(0) as usize).min(height - 1));
    if x1 <= x0 + 1 || y1 <= y0 + 1 {
        return;
    }
    let px = |rgba: &[u8], i: usize, j: usize| -> [f32; 4] {
        let o = (j * width + i) * 4;
        [rgba[o] as f32, rgba[o + 1] as f32, rgba[o + 2] as f32, rgba[o + 3] as f32]
    };
    let (tl, tr, bl, br) = (px(rgba, x0, y0), px(rgba, x1, y0), px(rgba, x0, y1), px(rgba, x1, y1));
    let top: Vec<[f32; 4]> = (x0..=x1).map(|i| px(rgba, i, y0)).collect();
    let bottom: Vec<[f32; 4]> = (x0..=x1).map(|i| px(rgba, i, y1)).collect();
    let left: Vec<[f32; 4]> = (y0..=y1).map(|j| px(rgba, x0, j)).collect();
    let right: Vec<[f32; 4]> = (y0..=y1).map(|j| px(rgba, x1, j)).collect();
    for j in y0 + 1..y1 {
        let v = (j - y0) as f32 / (y1 - y0) as f32;
        for i in x0 + 1..x1 {
            let u = (i - x0) as f32 / (x1 - x0) as f32;
            let o = (j * width + i) * 4;
            for c in 0..4 {
                let edges = (1.0 - u) * left[j - y0][c] + u * right[j - y0][c] + (1.0 - v) * top[i - x0][c] + v * bottom[i - x0][c];
                let corners = (1.0 - u) * (1.0 - v) * tl[c] + u * (1.0 - v) * tr[c] + (1.0 - u) * v * bl[c] + u * v * br[c];
                rgba[o + c] = (edges - corners).round().clamp(0.0, 255.0) as u8;
            }
        }
    }
}

fn sharpened(gfx: &mut Gfx, img: &tga::Image) -> TextureId {
    let (w, h) = (img.width as usize, img.height as usize);
    let s = SHARP_SCALE as usize;
    let big = tga::Image { width: img.width * SHARP_SCALE, height: img.height * SHARP_SCALE, rgba: mm2_formats::xbr::upscale(&img.rgba, w, h, s) };
    gfx.sprites.upload_covering(gfx.device, gfx.queue, &big, (img.width, img.height))
}
