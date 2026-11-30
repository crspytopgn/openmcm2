//! The Tracks page's shared skins and mods: bike paints and rider suits
//! players painted themselves, and links to mods, listed by the
//! leaderboard server beside the shared Course Builder tracks (same
//! stars, downloads and reports). Getting a skin puts it in the game's
//! own `BIKES` or `RIDERS` folder as a `.tga`, where the game lists it
//! (a paint on the "(User Map)" bike, a suit on the rider page). Sharing
//! one sends a small PNG of the player's own `.tga`; a mod is only its
//! link. Never the game's own files: an unchanged or nearly unchanged
//! paint of the game's is turned away here, and the server checks too.

use crate::game::find_ci;
use crate::look;
use crate::settings::user_dir;
use eframe::egui;
use mm2_formats::{faoe, rs2, texture, tga};
use mm2_settings::library::{self, Item, Kind};
use mm2_settings::shared::{self, Mine, Sort};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

type Slot<T> = Arc<Mutex<Option<Result<T, String>>>>;

enum Thumb {
    Loading(Arc<Mutex<Option<Option<egui::ColorImage>>>>),
    Ready(egui::TextureHandle),
    Missing,
}

#[derive(Default)]
pub struct Library {
    mine: Option<Mine>,
    kind: Option<Kind>,
    sort: Sort,
    search: String,
    page: u32,
    rows: Option<Vec<Item>>,
    fetching: Option<Slot<Vec<Item>>>,
    error: Option<String>,
    getting: HashMap<String, Slot<String>>,
    failed: HashMap<String, String>,
    done: HashMap<String, String>,
    rating: Option<Slot<(String, u8, u32, u32)>>,
    thumbs: HashMap<String, Thumb>,
    form: Form,
}

/// The "Share yours" form.
struct Form {
    kind: Kind,
    file: String,
    name: String,
    about: String,
    link: String,
    sending: Option<Slot<(String, String, String)>>,
    said: Option<(bool, String)>,
}

impl Default for Form {
    fn default() -> Self {
        Form { kind: Kind::Bike, file: String::new(), name: String::new(), about: String::new(), link: String::new(), sending: None, said: None }
    }
}

fn agent() -> ureq::Agent {
    ureq::Agent::config_builder()
        .timeout_global(Some(Duration::from_secs(40)))
        .user_agent(concat!("OpenMCM2-launcher/", env!("CARGO_PKG_VERSION")))
        .build()
        .into()
}

fn get_bytes(url: &str, limit: u64) -> Result<Vec<u8>, String> {
    let mut r = agent().get(url).call().map_err(|e| e.to_string())?;
    r.body_mut().with_config().limit(limit).read_to_vec().map_err(|e| e.to_string())
}

fn post(url: &str, body: Vec<u8>) -> Result<String, String> {
    // Only the answer's words matter, whatever the status.
    let r = agent().post(url).config().http_status_as_error(false).build().content_type("text/plain").send(body).map_err(|e| e.to_string())?;
    let mut r = r;
    r.body_mut().with_config().limit(1 << 16).read_to_string().map_err(|e| e.to_string())
}

fn mine_path() -> PathBuf {
    user_dir().join(shared::FILE)
}

/// Changes what this player did in the file as it is now (the tracks'
/// card and the game write it too), and keeps the result.
fn update_mine(f: impl FnOnce(&mut Mine)) -> Mine {
    let mut m = Mine::read_from(&user_dir());
    m.ensure_voter(shared::seed());
    f(&mut m);
    let _ = std::fs::create_dir_all(user_dir());
    let _ = std::fs::write(mine_path(), m.text());
    m
}

impl Library {
    fn mine(&mut self) -> &Mine {
        if self.mine.is_none() {
            self.mine = Some(update_mine(|_| {}));
        }
        self.mine.as_ref().unwrap()
    }

    fn change_mine(&mut self, f: impl FnOnce(&mut Mine)) {
        self.mine = Some(update_mine(f));
    }

    fn fetch(&mut self, server: &str) {
        let url = library::list_url(server, self.kind, self.sort, &self.search, self.page);
        let slot: Slot<Vec<Item>> = Arc::default();
        let s = slot.clone();
        std::thread::spawn(move || *s.lock().unwrap() = Some(get_bytes(&url, 1 << 20).map(|b| library::parse_items(&String::from_utf8_lossy(&b)))));
        self.fetching = Some(slot);
        self.error = None;
    }
}

// ---------------------------------------------------------------------
// Pictures: the server keeps PNGs, the game reads .tga files.

/// A PNG's size and RGBA pixels, top row first.
pub fn decode_png(bytes: &[u8]) -> Result<(u32, u32, Vec<u8>), String> {
    let mut d = png::Decoder::new(std::io::Cursor::new(bytes));
    d.set_transformations(png::Transformations::EXPAND | png::Transformations::STRIP_16);
    let mut r = d.read_info().map_err(|e| e.to_string())?;
    let mut buf = vec![0; r.output_buffer_size().ok_or("too big")?];
    let info = r.next_frame(&mut buf).map_err(|e| e.to_string())?;
    let (w, h) = (info.width, info.height);
    let px = &buf[..info.buffer_size()];
    let rgba: Vec<u8> = match info.color_type {
        png::ColorType::Rgba => px.to_vec(),
        png::ColorType::Rgb => px.chunks(3).flat_map(|c| [c[0], c[1], c[2], 255]).collect(),
        png::ColorType::GrayscaleAlpha => px.chunks(2).flat_map(|c| [c[0], c[0], c[0], c[1]]).collect(),
        png::ColorType::Grayscale => px.iter().flat_map(|&g| [g, g, g, 255]).collect(),
        png::ColorType::Indexed => return Err("an unexpanded palette".into()),
    };
    Ok((w, h, rgba))
}

/// An 8 bit RGB (or RGBA, when any pixel isn't opaque) PNG of `rgba`.
pub fn encode_png(w: u32, h: u32, rgba: &[u8]) -> Vec<u8> {
    let alpha = rgba.chunks(4).any(|c| c[3] != 255);
    let mut out = Vec::new();
    {
        let mut e = png::Encoder::new(&mut out, w, h);
        e.set_color(if alpha { png::ColorType::Rgba } else { png::ColorType::Rgb });
        e.set_depth(png::BitDepth::Eight);
        e.set_compression(png::Compression::High);
        let mut wr = e.write_header().expect("png header");
        let data: Vec<u8> = if alpha { rgba.to_vec() } else { rgba.chunks(4).flat_map(|c| [c[0], c[1], c[2]]).collect() };
        wr.write_image_data(&data).expect("png data");
    }
    out
}

/// A plain Targa of `rgba` as the game's own skins are: 24 bits a pixel
/// (32 with alpha), bottom row first.
pub fn encode_tga(w: u32, h: u32, rgba: &[u8]) -> Vec<u8> {
    let alpha = rgba.chunks(4).any(|c| c[3] != 255);
    let mut out = vec![0u8; 18];
    out[2] = 2;
    out[12..14].copy_from_slice(&(w as u16).to_le_bytes());
    out[14..16].copy_from_slice(&(h as u16).to_le_bytes());
    out[16] = if alpha { 32 } else { 24 };
    out[17] = if alpha { 8 } else { 0 };
    for y in (0..h).rev() {
        for x in 0..w {
            let i = ((y * w + x) * 4) as usize;
            out.extend_from_slice(&[rgba[i + 2], rgba[i + 1], rgba[i]]);
            if alpha {
                out.push(rgba[i + 3]);
            }
        }
    }
    out
}

/// Whether `rgba` (w x h) is one of the game's own paints, or so close to
/// one that only a little was painted over: nine in ten pixels the same.
/// Its paints are the game's `RES/BIKE.RES` pictures and its template,
/// `BIKES/BIKE01.TGA`.
pub fn is_the_games(game: &Path, w: u32, h: u32, rgba: &[u8]) -> Option<String> {
    let same = |other: &[u8]| -> bool {
        let n = rgba.len() / 4;
        let close = rgba.chunks(4).zip(other.chunks(4)).filter(|(a, b)| (0..3).all(|i| a[i].abs_diff(b[i]) <= 8)).count();
        close * 10 >= n * 9
    };
    if let Some(t) = find_ci(game, "BIKES/BIKE01.TGA").and_then(|p| std::fs::read(p).ok()).and_then(|b| tga::parse(&b).ok()) {
        if (t.width, t.height) == (w, h) && same(&t.rgba) {
            return Some("BIKE01".into());
        }
    }
    let path = find_ci(game, "RES/BIKE.RES")?;
    let bytes = std::fs::read(&path).ok()?;
    let plain = if bytes.starts_with(faoe::MAGIC) { faoe::decode(&bytes, "BIKE.RES").ok()? } else { bytes };
    let ar = rs2::Archive::parse(&plain).ok()?;
    for e in ar.entries() {
        if !e.name.to_ascii_lowercase().ends_with(".tga") {
            continue;
        }
        let Ok(t) = texture::parse(ar.data(e)) else { continue };
        if t.size != w || w != h || t.levels.is_empty() {
            continue;
        }
        let px = t.rgba8(0);
        // Either way up, as a picture saved from it might be.
        let flipped: Vec<u8> = (0..h as usize).rev().flat_map(|y| px[y * w as usize * 4..(y + 1) * w as usize * 4].to_vec()).collect();
        if same(&px) || same(&flipped) {
            return Some(e.name.clone());
        }
    }
    None
}

/// The player's own skins in the game's `folder`, by file name: not the
/// game's template, nor ones got from other players.
fn own_skins(game: &Path, folder: &str, got: &[String]) -> Vec<String> {
    let Some(dir) = find_ci(game, folder) else { return Vec::new() };
    let mut out: Vec<String> = std::fs::read_dir(dir)
        .map(|r| {
            r.flatten()
                .map(|e| e.file_name().to_string_lossy().into_owned())
                .filter(|n| n.to_ascii_lowercase().ends_with(".tga") && !n.eq_ignore_ascii_case("BIKE01.TGA"))
                .filter(|n| !got.iter().any(|g| g.eq_ignore_ascii_case(&format!("{folder}/{n}"))))
                .collect()
        })
        .unwrap_or_default();
    out.sort_by_key(|n| n.to_ascii_lowercase());
    out
}

/// Downloads a skin into the game's folder for it, as a `.tga` named
/// apart from the skins there (`again`: the file it was got as before,
/// which it replaces). Answers `FOLDER/FILE`.
fn get_skin(server: &str, item: &Item, voter: &str, again: Option<String>, game: &Path) -> Result<String, String> {
    let folder = item.kind.folder().ok_or("not a skin")?;
    let png = get_bytes(&library::file_url(server, &item.id, voter), library::MOST_BYTES as u64 + 4096)?;
    let (w, h, rgba) = decode_png(&png).map_err(|_| "the server sent something that isn't a picture".to_string())?;
    if w != h || ![128, 256, 512].contains(&w) {
        return Err("the picture isn't a skin's size".into());
    }
    let dir = find_ci(game, folder).unwrap_or_else(|| game.join(folder));
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let again_file = again.as_deref().and_then(|g| g.split_once('/')).map(|(_, f)| f.to_string());
    let taken: Vec<String> = std::fs::read_dir(&dir)
        .map(|r| r.flatten().map(|e| e.file_name().to_string_lossy().into_owned()).collect::<Vec<String>>())
        .unwrap_or_default()
        .into_iter()
        .filter(|n: &String| Some(n.to_ascii_uppercase()) != again_file.as_ref().map(|a| a.to_ascii_uppercase()))
        .collect();
    let file = match &again_file {
        Some(f) => f.clone(),
        None => library::free_file(&library::skin_file(&item.name), &taken).ok_or("no room for another skin of that name")?,
    };
    let out = dir.join(&file);
    let tmp = dir.join(format!("{file}.part"));
    std::fs::write(&tmp, encode_tga(w, h, &rgba)).map_err(|e| e.to_string())?;
    std::fs::rename(&tmp, &out).map_err(|e| e.to_string())?;
    Ok(format!("{folder}/{file}"))
}

/// Shares the player's own skin `file` from the game's folder for
/// `kind`, or a mod's link. Answers (the key it's kept under here, id,
/// key).
fn share(server: &str, voter: &str, game: &Path, form: (Kind, String, String, String, String, String), again: Option<(String, String)>) -> Result<(String, String, String), String> {
    let (kind, file, name, author, about, link) = form;
    let again = again.as_ref().map(|(a, b)| (a.as_str(), b.as_str()));
    let (body, key) = match kind.folder() {
        Some(folder) => {
            let path = find_ci(game, &format!("{folder}/{file}")).ok_or("that skin isn't in the game folder any more")?;
            let t = tga::parse(&std::fs::read(&path).map_err(|e| e.to_string())?).map_err(|_| "the game can't read that .tga".to_string())?;
            if t.width != t.height || ![128, 256, 512].contains(&t.width) {
                return Err("a skin is a square picture, 128, 256 or 512 wide".into());
            }
            if let Some(of) = is_the_games(game, t.width, t.height, &t.rgba) {
                return Err(format!("that's the game's own paint ({of}), or nearly: only your own work can be shared"));
            }
            let png = encode_png(t.width, t.height, &t.rgba);
            if png.len() > library::MOST_BYTES {
                return Err("the picture is too big to share".into());
            }
            (png, library::skin_key(folder, &file))
        }
        None => (Vec::new(), library::mod_key(&name)),
    };
    let url = library::share_url(server, voter, kind, &name, &author, &about, &link, again);
    let (id, k) = library::parse_shared(&post(&url, body)?)?;
    Ok((key, id, k))
}

// ---------------------------------------------------------------------
// The card.

pub fn card(ui: &mut egui::Ui, t: &mut Library, server: &str, game: Option<&Path>) {
    use look::icon;
    look::card(ui, icon::ICON_BRUSH, "Shared skins and mods", |ui| {
        look::note(ui, "Paints, suits and mods players made.", "Bike paints and rider suits other players painted, and links to their mods. Get a skin and it's in the game: a paint on the (User Map) bike, a suit on the rider page. A mod opens its own page. Share yours below.");
        look::note(ui, library::RULES, library::RULES_MORE);
        if server.is_empty() {
            look::status(ui, false, "Needs the leaderboard server (Extras).");
            return;
        }
        let mut fetch = t.rows.is_none() && t.fetching.is_none() && t.error.is_none();
        let kinds: Vec<_> = std::iter::once(look::Choice::new(None, "All")).chain(Kind::ALL.iter().map(|k| look::Choice::new(Some(*k), k.label()))).collect();
        if let Some(k) = look::segmented(ui, t.kind, &kinds) {
            t.kind = k;
            t.page = 0;
            fetch = true;
        }
        let sorts: Vec<_> = Sort::ALL.iter().map(|s| look::Choice::new(*s, s.label())).collect();
        if let Some(s) = look::segmented(ui, t.sort, &sorts) {
            t.sort = s;
            t.page = 0;
            fetch = true;
        }
        ui.horizontal(|ui| {
            let edit = ui.add(egui::TextEdit::singleline(&mut t.search).hint_text("Search").desired_width(ui.available_width() - 110.0));
            let enter = edit.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
            if ui.button(look::with(icon::ICON_SEARCH, "Search")).on_hover_text("Only the ones whose name, maker or line has these words.").clicked() || enter {
                t.page = 0;
                fetch = true;
            }
        });
        take_results(t);
        if t.fetching.is_some() {
            ui.horizontal(|ui| {
                ui.spinner();
                ui.label("Getting the list…");
            });
        }
        if let Some(e) = t.error.clone() {
            look::status(ui, false, &e);
            if ui.button("Try again").clicked() {
                fetch = true;
            }
        }
        let rows = t.rows.clone().unwrap_or_default();
        if rows.is_empty() && t.fetching.is_none() && t.error.is_none() {
            ui.label(look::weak("None yet. Share yours and be the first."));
        }
        let voter = t.mine().voter.clone();
        let mine_ids: Vec<String> = t.mine().shared.values().map(|(id, _)| id.clone()).collect();
        for row in &rows {
            egui::Frame::new().fill(look::CARD).stroke(egui::Stroke::new(1.0, look::LINE)).corner_radius(10).inner_margin(10).show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.horizontal(|ui| {
                    if row.kind != Kind::Mod {
                        thumb(ui, t, server, &row.id);
                    }
                    ui.vertical(|ui| {
                        ui.spacing_mut().item_spacing.y = 2.0;
                        ui.label(egui::RichText::new(&row.name).family(look::bold_family()).size(15.0));
                        let what = match row.kind {
                            Kind::Bike => "Bike paint",
                            Kind::Rider => "Rider suit",
                            Kind::Mod => "Mod",
                        };
                        let by = if row.author.is_empty() { String::new() } else { format!(" · by {}", row.author) };
                        let n = if row.kind == Kind::Mod { String::new() } else { format!(" · {} download{}", row.downloads, if row.downloads == 1 { "" } else { "s" }) };
                        ui.label(look::weak(format!("{what}{by}{n} · {}", row.rating())));
                        if !row.about.is_empty() {
                            ui.add(egui::Label::new(look::weak(&row.about)).wrap());
                        }
                    });
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        let got = t.mine().got.contains_key(&row.id) || t.done.contains_key(&row.id);
                        if row.kind == Kind::Mod {
                            if !row.link.is_empty() {
                                let b = egui::Button::new(egui::RichText::new(look::with(icon::ICON_OPEN_IN_NEW, "Open page")).color(look::ON_ACCENT)).fill(look::ACCENT);
                                if ui.add(b).on_hover_text(format!("Opens {} in your browser. The mod's files are there, kept by whoever made it.", row.link)).clicked() {
                                    ui.ctx().open_url(egui::OpenUrl::new_tab(&row.link));
                                    t.done.insert(row.id.clone(), "opened".into());
                                }
                            }
                        } else if t.getting.contains_key(&row.id) {
                            ui.spinner();
                            ui.label("Getting it…");
                        } else {
                            let label = if got { "Get again" } else { "Get" };
                            let b = egui::Button::new(egui::RichText::new(look::with(icon::ICON_DOWNLOAD, label)).color(look::ON_ACCENT)).fill(look::ACCENT);
                            let hover = if game.is_some() {
                                "Puts it in the game's own folder: a paint shows on the (User Map) bike, a suit on the rider page."
                            } else {
                                "Skins are for the game's own bikes and riders: needs your MM2 files or the demo (Play page)."
                            };
                            if ui.add_enabled(game.is_some(), b).on_hover_text(hover).clicked() {
                                let slot: Slot<String> = Arc::default();
                                let s = slot.clone();
                                let again = t.mine().got.get(&row.id).cloned();
                                let (server, row2, voter, game) = (server.to_string(), row.clone(), voter.clone(), game.unwrap().to_path_buf());
                                let ctx = ui.ctx().clone();
                                std::thread::spawn(move || {
                                    *s.lock().unwrap() = Some(get_skin(&server, &row2, &voter, again, &game));
                                    ctx.request_repaint();
                                });
                                t.failed.remove(&row.id);
                                t.getting.insert(row.id.clone(), slot);
                            }
                        }
                        let can_vote = (got || row.kind == Kind::Mod) && !mine_ids.contains(&row.id);
                        if mine_ids.contains(&row.id) {
                            ui.label(look::weak("Shared by you"));
                        } else if can_vote {
                            if ui.small_button("Report").on_hover_text("Tell us it has something it shouldn't: the game's own files, a bad link, or something rude. It's taken off the list once a few players report it.").clicked() {
                                let (url, body) = (library::report_url(server), format!("{}\t{voter}\n", row.id));
                                std::thread::spawn(move || drop(post(&url, body.into_bytes())));
                                t.done.insert(row.id.clone(), "reported".into());
                            }
                            rate_box(ui, t, server, &voter, &row.id);
                        }
                    });
                });
                if let Some(e) = t.failed.get(&row.id) {
                    look::status(ui, false, &format!("Couldn't get it: {e}"));
                } else if let Some(file) = t.done.get(&row.id).filter(|s| s.contains('/')) {
                    let where_ = if file.starts_with("BIKES") { "on the (User Map) bike" } else { "on the rider page" };
                    look::status(ui, true, &format!("Added as {}: it's {where_}.", file.split('/').nth(1).unwrap_or(file)));
                }
            });
            ui.add_space(4.0);
        }
        ui.horizontal(|ui| {
            if ui.add_enabled(t.page > 0 && t.fetching.is_none(), egui::Button::new("Previous")).clicked() {
                t.page -= 1;
                fetch = true;
            }
            if ui.add_enabled(rows.len() >= 60 && t.fetching.is_none(), egui::Button::new("Next")).clicked() {
                t.page += 1;
                fetch = true;
            }
            if ui.button(look::with(icon::ICON_REFRESH, "Refresh")).on_hover_text("Ask the server for the list again.").clicked() {
                fetch = true;
            }
        });
        ui.add_space(6.0);
        egui::CollapsingHeader::new(egui::RichText::new(look::with(icon::ICON_UPLOAD, "Share yours")).family(look::bold_family())).id_salt("library-share").show(ui, |ui| {
            share_form(ui, t, server, game);
        });
        if fetch && t.fetching.is_none() {
            t.fetch(server);
        }
    });
}

fn take_results(t: &mut Library) {
    if let Some(r) = t.fetching.as_ref().and_then(|s| s.lock().unwrap().take()) {
        t.fetching = None;
        match r {
            Ok(rows) => t.rows = Some(rows),
            Err(e) => {
                eprintln!("shared skins and mods: {e}");
                t.error = Some("Couldn't reach the server. Check the internet and try again.".into());
            }
        }
    }
    if let Some(r) = t.rating.as_ref().and_then(|s| s.lock().unwrap().take()) {
        t.rating = None;
        if let Ok((id, stars, avg, votes)) = r {
            let i = id.clone();
            t.change_mine(|m| {
                m.votes.insert(i, stars);
            });
            if let Some(row) = t.rows.iter_mut().flatten().find(|x| x.id == id) {
                row.stars = avg;
                row.votes = votes;
            }
        }
    }
    let finished: Vec<(String, Result<String, String>)> = t.getting.iter().filter_map(|(id, s)| s.lock().unwrap().take().map(|r| (id.clone(), r))).collect();
    for (id, r) in finished {
        t.getting.remove(&id);
        match r {
            Ok(file) => {
                let (i, f) = (id.clone(), file.clone());
                t.change_mine(|m| {
                    m.got.insert(i, f);
                });
                t.done.insert(id, file);
            }
            Err(e) => {
                t.failed.insert(id, e);
            }
        }
    }
    if let Some(r) = t.form.sending.as_ref().and_then(|s| s.lock().unwrap().take()) {
        t.form.sending = None;
        match r {
            Ok((key, id, k)) => {
                t.change_mine(|m| {
                    m.shared.insert(key, (id, k));
                });
                t.form.said = Some((true, "Shared. Thanks! It's on the list now.".into()));
                t.rows = None;
            }
            Err(e) => t.form.said = Some((false, e)),
        }
    }
}

fn rate_box(ui: &mut egui::Ui, t: &mut Library, server: &str, voter: &str, id: &str) {
    let given = t.mine().votes.get(id).copied().unwrap_or(0);
    let mut pick = given;
    egui::ComboBox::from_id_salt(format!("lib-rate-{id}"))
        .selected_text(if given == 0 { "Rate it".to_string() } else { format!("{given} of 5") })
        .width(70.0)
        .show_ui(ui, |ui| {
            for s in (1..=5u8).rev() {
                ui.selectable_value(&mut pick, s, format!("{s} of 5"));
            }
        })
        .response
        .on_hover_text("How good is it? One vote each; you can change yours.");
    if pick != given && t.rating.is_none() {
        let slot: Slot<(String, u8, u32, u32)> = Arc::default();
        let s = slot.clone();
        let (url, body, id) = (library::rate_url(server), format!("{id}\t{voter}\t{pick}\n"), id.to_string());
        std::thread::spawn(move || {
            let r = post(&url, body.into_bytes()).and_then(|a| {
                let f: Vec<&str> = a.trim().split('\t').collect();
                match f.as_slice() {
                    ["ok", s, v] => Ok((id, pick, s.parse().unwrap_or(0), v.parse().unwrap_or(0))),
                    _ => Err(a),
                }
            });
            *s.lock().unwrap() = Some(r);
        });
        t.rating = Some(slot);
    }
}

/// A skin's small picture, fetched once it's on screen (without counting
/// as a download).
fn thumb(ui: &mut egui::Ui, t: &mut Library, server: &str, id: &str) {
    let size = egui::vec2(64.0, 64.0);
    let (rect, resp) = ui.allocate_exact_size(size, egui::Sense::hover());
    if !ui.is_rect_visible(rect) {
        return;
    }
    let th = t.thumbs.entry(id.to_string()).or_insert_with(|| {
        let slot = Arc::new(Mutex::new(None));
        let s = slot.clone();
        let url = library::file_url(server, id, "");
        let ctx = ui.ctx().clone();
        std::thread::spawn(move || {
            let pic = get_bytes(&url, library::MOST_BYTES as u64 + 4096)
                .ok()
                .and_then(|b| decode_png(&b).ok())
                .map(|(w, h, px)| egui::ColorImage::from_rgba_unmultiplied([w as usize, h as usize], &px));
            *s.lock().unwrap() = Some(pic);
            ctx.request_repaint();
        });
        Thumb::Loading(slot)
    });
    if let Thumb::Loading(slot) = th {
        let got = slot.lock().unwrap().take();
        match got {
            Some(Some(image)) => *th = Thumb::Ready(ui.ctx().load_texture(format!("skin-{id}"), image, egui::TextureOptions::LINEAR)),
            Some(None) => *th = Thumb::Missing,
            None => {}
        }
    }
    match th {
        Thumb::Ready(tex) => {
            egui::Image::new(&*tex).corner_radius(6).paint_at(ui, rect);
            resp.on_hover_ui(|ui| {
                ui.add(egui::Image::new(&*tex).fit_to_exact_size(egui::vec2(256.0, 256.0)));
            });
        }
        Thumb::Loading(_) => {
            ui.painter().rect_filled(rect, 6.0, look::LINE);
        }
        Thumb::Missing => {}
    }
}

fn share_form(ui: &mut egui::Ui, t: &mut Library, server: &str, game: Option<&Path>) {
    let f = &mut t.form;
    let kinds: Vec<_> = Kind::ALL
        .iter()
        .map(|k| {
            let hover = match k {
                Kind::Bike => "A paint from the game's BIKES folder: one you painted (the skin painter on the website, or any paint program on BIKE01.TGA).",
                Kind::Rider => "A suit from the game's RIDERS folder that you painted.",
                Kind::Mod => "A link to a mod's own page: ModDB, MDX Racing, GitHub, Google Drive and the like.",
            };
            look::Choice::new(*k, match k {
                Kind::Bike => "Bike paint",
                Kind::Rider => "Rider suit",
                Kind::Mod => "Mod",
            })
            .hover(hover)
        })
        .collect();
    if let Some(k) = look::segmented(ui, f.kind, &kinds) {
        f.kind = k;
        f.file.clear();
        f.said = None;
    }
    let got: Vec<String> = t.mine.as_ref().map(|m| m.got.values().cloned().collect()).unwrap_or_default();
    let f = &mut t.form;
    egui::Grid::new("library-share-grid").num_columns(2).spacing([10.0, 6.0]).show(ui, |ui| {
        if let Some(folder) = f.kind.folder() {
            ui.label("Skin");
            match game {
                None => {
                    ui.label(look::weak("Needs your MM2 files or the demo (Play page)."));
                }
                Some(game) => {
                    let files = own_skins(game, folder, &got);
                    if files.is_empty() {
                        ui.label(look::weak(format!("No skins of your own in {folder} yet."))).on_hover_text(format!("Put your .tga in the game's {folder} folder, or paint one with the skin painter on the website."));
                    } else {
                        if !files.contains(&f.file) {
                            f.file = files[0].clone();
                            f.name = f.file.split('.').next().unwrap_or_default().to_string();
                        }
                        let before = f.file.clone();
                        egui::ComboBox::from_id_salt("library-share-file").selected_text(&f.file).show_ui(ui, |ui| {
                            for n in &files {
                                ui.selectable_value(&mut f.file, n.clone(), n);
                            }
                        });
                        if f.file != before {
                            f.name = f.file.split('.').next().unwrap_or_default().to_string();
                        }
                    }
                }
            }
            ui.end_row();
        }
        ui.label("Name");
        ui.add(egui::TextEdit::singleline(&mut f.name).char_limit(40).desired_width(260.0));
        ui.end_row();
        if f.kind == Kind::Mod {
            ui.label("Link").on_hover_text("Its page, starting https://");
            ui.add(egui::TextEdit::singleline(&mut f.link).hint_text("https://www.moddb.com/…").desired_width(260.0));
            ui.end_row();
        }
        ui.label("About");
        ui.add(egui::TextEdit::singleline(&mut f.about).hint_text("One line (optional)").char_limit(120).desired_width(260.0));
        ui.end_row();
    });
    let mut name = t.mine().name.clone();
    let changed = ui
        .horizontal(|ui| {
            ui.label("Your name");
            ui.add(egui::TextEdit::singleline(&mut name).hint_text("optional").char_limit(24).desired_width(160.0)).on_hover_text("Shown as who made it. Leave it empty to share without a name.").changed()
        })
        .inner;
    if changed {
        let n = name.clone();
        t.change_mine(|m| m.name = n);
    }
    let f = &t.form;
    let ready = !f.name.trim().is_empty()
        && f.sending.is_none()
        && match f.kind.folder() {
            Some(_) => game.is_some() && !f.file.is_empty(),
            None => f.link.trim().starts_with("https://"),
        };
    ui.horizontal(|ui| {
        let b = egui::Button::new(egui::RichText::new(look::with(look::icon::ICON_UPLOAD, "Share")).color(look::ON_ACCENT)).fill(look::ACCENT);
        let r = ui.add_enabled(ready, b).on_hover_text(library::RULES_MORE);
        if t.form.sending.is_some() {
            ui.spinner();
        }
        if r.clicked() {
            let f = &t.form;
            let key = match f.kind.folder() {
                Some(folder) => library::skin_key(folder, &f.file),
                None => library::mod_key(&f.name),
            };
            let again = t.mine().shared.get(&key).cloned();
            let voter = t.mine().voter.clone();
            let author = t.mine().name.clone();
            let f = &t.form;
            let form = (f.kind, f.file.clone(), f.name.clone(), author, f.about.clone(), f.link.clone());
            let (server, game) = (server.to_string(), game.map(Path::to_path_buf).unwrap_or_default());
            let slot: Slot<(String, String, String)> = Arc::default();
            let s = slot.clone();
            let ctx = ui.ctx().clone();
            std::thread::spawn(move || {
                *s.lock().unwrap() = Some(share(&server, &voter, &game, form, again));
                ctx.request_repaint();
            });
            t.form.sending = Some(slot);
            t.form.said = None;
        }
    });
    if let Some((good, text)) = &t.form.said {
        look::status(ui, *good, text);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pictures_go_round() {
        let (w, h) = (4u32, 4u32);
        let rgba: Vec<u8> = (0..w * h).flat_map(|i| [i as u8 * 10, 200, 7, 255]).collect();
        let png = encode_png(w, h, &rgba);
        assert_eq!(decode_png(&png).unwrap(), (w, h, rgba.clone()));
        let t = tga::parse(&encode_tga(w, h, &rgba)).unwrap();
        assert_eq!((t.width, t.height, t.rgba), (w, h, rgba));
    }

    #[test]
    fn turns_away_the_games_template() {
        let game = std::env::temp_dir().join(format!("mm2-library-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&game);
        std::fs::create_dir_all(game.join("BIKES")).unwrap();
        let (w, h) = (128u32, 128u32);
        let stock: Vec<u8> = (0..w * h).flat_map(|i| [(i % 251) as u8, (i % 13) as u8 * 9, 40, 255]).collect();
        std::fs::write(game.join("BIKES/BIKE01.TGA"), encode_tga(w, h, &stock)).unwrap();
        assert!(is_the_games(&game, w, h, &stock).is_some());
        // A few touches aren't enough.
        let mut touched = stock.clone();
        for p in touched.chunks_mut(4).take(500) {
            p[0] = 255;
        }
        assert!(is_the_games(&game, w, h, &touched).is_some());
        // Painted over, it's the player's own.
        let mut painted = stock.clone();
        for p in painted.chunks_mut(4).take((w * h / 2) as usize) {
            p.copy_from_slice(&[200, 30, 40, 255]);
        }
        assert!(is_the_games(&game, w, h, &painted).is_none());
        assert_eq!(own_skins(&game, "BIKES", &[]), Vec::<String>::new());
        std::fs::write(game.join("BIKES/RED.TGA"), b"x").unwrap();
        std::fs::write(game.join("BIKES/GOT.TGA"), b"x").unwrap();
        assert_eq!(own_skins(&game, "BIKES", &["BIKES/GOT.TGA".into()]), ["RED.TGA"]);
        let _ = std::fs::remove_dir_all(&game);
    }

    /// Shares a skin made from the game's template to a test server and
    /// gets it back: `MM2_SHARED_SERVER` (a local `wrangler dev`) and
    /// `MM2_TEST_GAME` (a copy of a game folder); run with `--ignored`.
    #[test]
    #[ignore]
    fn live_share_and_get() {
        let var = |k: &str| std::env::var(k).unwrap_or_else(|_| panic!("set {k}"));
        let (server, game) = (var("MM2_SHARED_SERVER"), PathBuf::from(var("MM2_TEST_GAME")));
        let t = tga::parse(&std::fs::read(find_ci(&game, "BIKES/BIKE01.TGA").unwrap()).unwrap()).unwrap();
        let voter = "launchertest1234";
        // The template itself is turned away, here and by the server.
        std::fs::write(game.join("BIKES/COPY.TGA"), encode_tga(t.width, t.height, &t.rgba)).unwrap();
        let form = |file: &str| (Kind::Bike, file.to_string(), "Copy".to_string(), "Tester".to_string(), String::new(), String::new());
        assert!(share(&server, voter, &game, form("COPY.TGA"), None).unwrap_err().contains("game's own"));
        let url = library::share_url(&server, voter, Kind::Bike, "Copy", "", "", "", None);
        assert!(library::parse_shared(&post(&url, encode_png(t.width, t.height, &t.rgba)).unwrap()).unwrap_err().contains("game's own"));
        // Painted over, it goes up and comes back.
        let mut px = t.rgba.clone();
        for p in px.chunks_mut(4).take((t.width * t.height / 2) as usize) {
            p.copy_from_slice(&[30, 90, 200, 255]);
        }
        std::fs::write(game.join("BIKES/BLUETOP.TGA"), encode_tga(t.width, t.height, &px)).unwrap();
        let (key, id, _) = share(&server, voter, &game, (Kind::Bike, "BLUETOP.TGA".into(), "Blue Top".into(), "Tester".into(), "blue".into(), String::new()), None).unwrap();
        assert_eq!(key, "skin:BIKES/BLUETOP.TGA");
        let items = library::parse_items(&String::from_utf8_lossy(&get_bytes(&library::list_url(&server, Some(Kind::Bike), Sort::New, "", 0), 1 << 20).unwrap()));
        let item = items.iter().find(|i| i.id == id).expect("listed");
        let file = get_skin(&server, item, voter, None, &game).unwrap();
        assert_eq!(file, "BIKES/BLUETOP2.TGA");
        let back = tga::parse(&std::fs::read(game.join(&file)).unwrap()).unwrap();
        assert_eq!(back.rgba, px);
        // A mod is only its link.
        let m = share(&server, voter, &game, (Kind::Mod, String::new(), "Mod".into(), String::new(), String::new(), "https://www.moddb.com/games/motocross-madness-2".into()), None).unwrap();
        assert_eq!(m.0, "mod:Mod");
        assert!(share(&server, voter, &game, (Kind::Mod, String::new(), "Bad".into(), String::new(), String::new(), "https://example.com/x".into()), None).unwrap_err().contains("can't be shared"));
        for f in ["COPY.TGA", "BLUETOP.TGA", "BLUETOP2.TGA"] {
            let _ = std::fs::remove_file(game.join("BIKES").join(f));
        }
    }
}
