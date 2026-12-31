//! The OpenMCM2 launcher: sets up the game data from the player's own
//! copy of Motocross Madness 2, picks the settings, and starts
//! `mm2-viewer` with them. It can also update OpenMCM2 itself from its
//! GitHub releases (see [`update`]), and add tracks players have made
//! (see [`tracks`]).

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod ai_bikes;
mod boards;
mod codes;
mod demo;
mod freepack;
mod game;
mod iso;
mod library;
mod look;
mod mm1_import;
mod pad;
mod settings;
mod shared;
mod shortcut;
mod steam;
mod tracks;
mod trucks;
mod update;

use eframe::egui;
use game::Source;
use settings::{fits, fitting, shape_of, Quality, Settings, ANTIALIASING, SHAPES, UPGRADES};
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex};
use std::time::Duration;

/// Where the Updates page's donate buttons go.
const KOFI_URL: &str = "https://ko-fi.com/crspytopgn";
const SPONSOR_URL: &str = "https://github.com/sponsors/crspytopgn";
/// The OpenMCM2 Discord invite (it doesn't expire), the sidebar's link.
const DISCORD_URL: &str = "https://discord.gg/xvsmdNmJx8";

/// The window icon and the logo at the top (drawn from `assets/icon/*.svg`).
const ICON_PNG: &[u8] = include_bytes!("../../../assets/icon/icon-256.png");
const LOGO_PNG: &[u8] = include_bytes!("../../../assets/icon/logo-dark.png");

fn main() -> eframe::Result {
    // `--import PATH [DEST]`: sets up the game data without the window.
    let args: Vec<String> = std::env::args().skip(1).collect();
    // Saves from before they were kept beside the game go there now:
    // at once on the same drive; across drives, copied with the window
    // showing how it's going.
    let moving = Arc::new(settings::place::Progress::default());
    let headless = args.first().is_some_and(|a| a == "--import" || a == "--play");
    let _ = settings::place::move_beside_game(!headless, &moving);
    let moving = settings::place::pending_move().map(|_| {
        let p = moving.clone();
        std::thread::spawn(move || {
            if let Err(e) = settings::place::move_beside_game(false, &p) {
                *p.error.lock().unwrap() = Some(e.to_string());
            }
            p.finished.store(true, Ordering::Relaxed);
        });
        moving
    });
    if moving.is_none() {
        use_user_dir();
    }
    if args.first().is_some_and(|a| a == "--import") {
        std::process::exit(import_only(&args[1..]));
    }
    // `--play [viewer options]`: the game straight away with the saved
    // settings, skipping this window (for a Steam launch option or a
    // desktop shortcut). It waits for the game, so Steam sees it running.
    if args.first().is_some_and(|a| a == "--play") {
        std::process::exit(play_only(&args[1..]));
    }
    // A widescreen window (16:9) that fits a 1366 x 768 laptop with its
    // title bar; in a Steam Deck's Game Mode (gamescope) the whole
    // 1280 x 800 screen, as there is no window to size there.
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("OpenMCM2")
            .with_inner_size([1200.0, 675.0])
            .with_min_inner_size([760.0, 480.0])
            .with_fullscreen(in_gamescope())
            .with_icon(eframe::icon_data::from_png_bytes(ICON_PNG).expect("built-in icon")),
        ..Default::default()
    };
    eframe::run_native(
        "OpenMCM2",
        options,
        Box::new(|cc| {
            look::apply(&cc.egui_ctx);
            let launcher = moving.is_none().then(|| Launcher::new(&cc.egui_ctx));
            Ok(Box::new(Start { moving, launcher }))
        }),
    )
}

/// Fixes the folder for everything for the game this starts too, so both
/// use the same one.
fn use_user_dir() {
    std::env::set_var("MM2_USER_DIR", settings::user_dir());
}

/// The launcher, once any saves from before have been copied beside the
/// game.
struct Start {
    moving: Option<Arc<settings::place::Progress>>,
    launcher: Option<Launcher>,
}

impl eframe::App for Start {
    fn logic(&mut self, ctx: &egui::Context, frame: &mut eframe::Frame) {
        if let Some(p) = &self.moving {
            if !p.finished.load(Ordering::Relaxed) {
                ctx.request_repaint_after(Duration::from_millis(100));
                return;
            }
            let error = p.error.lock().unwrap().take();
            self.moving = None;
            use_user_dir();
            let mut l = Launcher::new(ctx);
            if let Some(e) = error {
                l.note = Some((format!("Couldn't move your saves next to the game ({e}). They're still in {}.", settings::user_dir().display()), true));
            }
            self.launcher = Some(l);
        }
        if let Some(l) = &mut self.launcher {
            l.logic(ctx, frame);
        }
    }

    fn raw_input_hook(&mut self, ctx: &egui::Context, raw: &mut egui::RawInput) {
        if let Some(l) = &mut self.launcher {
            l.raw_input_hook(ctx, raw);
        }
    }

    fn ui(&mut self, ui: &mut egui::Ui, frame: &mut eframe::Frame) {
        if let Some(l) = &mut self.launcher {
            return l.ui(ui, frame);
        }
        let Some(p) = &self.moving else { return };
        egui::CentralPanel::default().frame(egui::Frame::new().fill(look::BG).inner_margin(40)).show(ui, |ui| {
            ui.add_space(ui.available_height() * 0.3);
            ui.heading("Moving your saves next to the game…");
            ui.add_space(8.0);
            let total = p.total.load(Ordering::Relaxed).max(1);
            let done = p.done.load(Ordering::Relaxed);
            ui.add(egui::ProgressBar::new(done as f32 / total as f32).show_percentage());
            ui.label(look::weak(format!("{} of {} MB. Only this once.", done >> 20, total >> 20)))
                .on_hover_text("OpenMCM2 now keeps its saves, settings and downloads in the OpenMCM2-data folder beside the game, so they stay on the same drive. Your old ones are copied there once, then removed from the old place.");
        });
    }
}

/// SteamOS's Game Mode (and other gamescope sessions): one app on the
/// whole screen, with no title bar or close button.
fn in_gamescope() -> bool {
    let set = |k: &str| std::env::var_os(k).is_some_and(|v| !v.is_empty() && v != "0");
    set("SteamGamepadUI")
        || set("GAMESCOPE_WAYLAND_DISPLAY")
        || std::env::var("XDG_CURRENT_DESKTOP").is_ok_and(|d| d.eq_ignore_ascii_case("gamescope"))
}

fn play_only(args: &[String]) -> i32 {
    let Some(viewer) = settings::viewer() else {
        eprintln!("mm2-viewer isn't beside the launcher");
        return 1;
    };
    // As the Play button starts it: the saved settings, the game's
    // folder, and its messages in last-run.log.
    let settings = Settings::load();
    let log = settings::user_dir().join("last-run.log");
    let err = std::fs::File::create(&log).map(Stdio::from).unwrap_or(Stdio::null());
    let mut cmd = std::process::Command::new(&viewer);
    cmd.args(settings.args()).args(args).stderr(err);
    if let Some(g) = &settings.game {
        cmd.current_dir(g);
    }
    match cmd.status() {
        Ok(s) => s.code().unwrap_or(1),
        Err(e) => {
            eprintln!("couldn't start {}: {e}", viewer.display());
            1
        }
    }
}

fn import_only(args: &[String]) -> i32 {
    let Some(path) = args.first() else {
        eprintln!("usage: mm2-launcher --import <CD image or folder> [destination]");
        return 2;
    };
    let dest = args.get(1).map_or_else(|| settings::user_dir().join("GAME"), PathBuf::from);
    let source = match Source::of(path.as_ref()) {
        Ok(s) => s,
        Err(e) => {
            eprintln!("{e}");
            return 1;
        }
    };
    let p = game::import(source, dest);
    loop {
        if let Some(r) = p.result.lock().unwrap().take() {
            return match r {
                Ok(dir) => {
                    println!("game data ready in {}", dir.display());
                    let mut s = Settings::load();
                    s.game = Some(dir);
                    let _ = s.save();
                    0
                }
                Err(e) => {
                    eprintln!("{e}");
                    1
                }
            };
        }
        std::thread::sleep(Duration::from_millis(50));
    }
}

/// The bridge closes with the launcher.
impl Drop for Launcher {
    fn drop(&mut self) {
        self.stop_bridge();
    }
}

struct Launcher {
    settings: Settings,
    saved: Settings,
    import: Option<Arc<game::Progress>>,
    running: Option<Child>,
    /// The bridge letting the original MM2 on this network into a race
    /// elsewhere (`mm2-viewer --bridge`), and the race it's for.
    bridge: Option<(Child, String)>,
    /// The race code or address typed for it.
    bridge_to: String,
    /// The Physics Studio's share code box.
    physics_paste: String,
    /// The Free Pack being unpacked.
    pack_import: Option<Arc<game::Progress>>,
    /// The Free Pack being downloaded or updated.
    pack_download: Option<Arc<freepack::Progress>>,
    /// The Motocross Madness 2 demo being downloaded and unpacked.
    demo_download: Option<Arc<freepack::Progress>>,
    /// The first Motocross Madness's demo being downloaded and unpacked.
    mm1_download: Option<Arc<freepack::Progress>>,
    /// Monster trucks being downloaded (the MTM2 trial's or the free ones).
    trucks_download: Option<Arc<freepack::Progress>>,
    /// A newer Free Pack, once looked for.
    pack_update: Slot<Option<freepack::Update>>,
    /// The new look menus alone being downloaded or updated.
    menus_download: Option<Arc<freepack::Progress>>,
    /// Newer new look menus, once looked for.
    menus_update: Slot<Option<freepack::Update>>,
    /// The last thing to tell the player, and whether it's bad news.
    note: Option<(String, bool)>,
    /// A Remove button pressed once, waiting for "Yes, remove it".
    removing: Option<Removable>,
    /// Exit was pressed once while something was copying.
    exit_asked: bool,
    /// Linux: where OpenMCM2 stands with Steam.
    steam: steam::State,
    /// Add to Steam was pressed once while Steam was running.
    steam_asked: bool,
    /// Adding to Steam (closing and starting Steam takes a while).
    steam_job: Option<Slot<String>>,
    /// Change was pressed on the Play page: the ways to play show again.
    choosing: bool,
    /// The free version's Free Pack choices are showing.
    show_free: bool,
    /// Where this copy of OpenMCM2 is installed, if it can update itself.
    install: Result<update::Install, String>,
    update: Update,
    tracks: Tracks,
    boards: Boards,
    /// Loaded at the first frame.
    logo: Option<egui::TextureHandle>,
    page: Page,
    /// A game pad's presses, as keys.
    pad: Option<pad::PadKeys>,
    /// How far the pad's right stick asks the page to scroll down.
    pad_scroll: f32,
    /// The Course Builder track picked to make for the original game.
    export_pick: Option<PathBuf>,
    /// That track being made: where it goes, once written.
    export_job: Option<Slot<PathBuf>>,
    /// The bikes and riders being sharpened (the upscaler fetched first).
    ai_job: Option<Arc<freepack::Progress>>,
    /// The AI riders list and share codes.
    codes: codes::Codes,
}

/// What a background job gives back, once it has.
type Slot<T> = Arc<Mutex<Option<Result<T, String>>>>;

/// The lap leaderboards' sending and the board shown.
#[derive(Default)]
struct Boards {
    sending: Option<Slot<usize>>,
    fetching: Option<Slot<Vec<(String, u32)>>>,
    shown: Option<(mm2_settings::laps::Board, Option<Result<Vec<(String, u32)>, String>>)>,
    note: Option<String>,
    /// Everyone's playtime from the server, once fetched.
    everyone: Option<Result<mm2_settings::playtime::Times, String>>,
    fetching_everyone: Option<Slot<mm2_settings::playtime::Times>>,
    /// The server browser's open races, once asked for.
    races: Option<Result<Vec<mm2_settings::races::OpenRace>, String>>,
    fetching_races: Option<Slot<Vec<mm2_settings::races::OpenRace>>>,
}

impl Boards {
    /// Sends the laps the game kept, if the extra is on with a server.
    /// Sends the playtime too, unless that is turned off, and fetches
    /// everyone's.
    fn send(&mut self, s: &Settings) {
        let url = s.more.leaderboard_url.trim().to_string();
        if url.is_empty() || self.sending.is_some() {
            return;
        }
        let (laps, play) = (s.more.leaderboards, s.more.share_playtime);
        let slot: Slot<usize> = Arc::default();
        let out = slot.clone();
        let everyone: Slot<mm2_settings::playtime::Times> = Arc::default();
        let all = everyone.clone();
        std::thread::spawn(move || {
            let dir = settings::user_dir();
            if play {
                if let Err(e) = boards::send_playtime(&url, &dir) {
                    eprintln!("playtime: {e}");
                }
            }
            *all.lock().unwrap() = Some(boards::fetch_playtime(&url));
            *out.lock().unwrap() = Some(if laps { boards::send_pending(&url, &dir) } else { Ok(0) });
        });
        self.sending = Some(slot);
        self.fetching_everyone = Some(everyone);
    }

    fn fetch_races(&mut self, url: &str) {
        let slot: Slot<Vec<mm2_settings::races::OpenRace>> = Arc::default();
        let (out, url) = (slot.clone(), url.to_string());
        std::thread::spawn(move || *out.lock().unwrap() = Some(boards::fetch_races(&url)));
        self.fetching_races = Some(slot);
    }

    fn show(&mut self, url: &str, board: mm2_settings::laps::Board) {
        let slot: Slot<Vec<(String, u32)>> = Arc::default();
        let (out, url, b) = (slot.clone(), url.to_string(), board.clone());
        std::thread::spawn(move || *out.lock().unwrap() = Some(boards::fetch(&url, &b)));
        self.fetching = Some(slot);
        self.shown = Some((board, None));
    }

    fn poll(&mut self, ctx: &egui::Context) {
        if let Some(s) = &self.sending {
            let got = s.lock().unwrap().take();
            match got {
                Some(Ok(0)) => self.sending = None,
                Some(Ok(n)) => {
                    self.note = Some(format!("{n} new best lap{} sent to the leaderboard server.", if n == 1 { "" } else { "s" }));
                    self.sending = None;
                }
                Some(Err(e)) => {
                    self.note = Some(format!("Laps not sent yet ({e}). They'll go next time."));
                    self.sending = None;
                }
                None => ctx.request_repaint_after(Duration::from_millis(250)),
            }
        }
        if let Some(f) = &self.fetching_races {
            let got = f.lock().unwrap().take();
            match got {
                Some(r) => {
                    self.races = Some(r);
                    self.fetching_races = None;
                }
                None => ctx.request_repaint_after(Duration::from_millis(250)),
            }
        }
        let everyone = self.fetching_everyone.as_ref().and_then(|f| f.lock().unwrap().take());
        if let Some(r) = everyone {
            self.everyone = Some(r);
            self.fetching_everyone = None;
        }
        if let Some(f) = &self.fetching {
            let got = f.lock().unwrap().take();
            match got {
                Some(r) => {
                    if let Some((_, rows)) = &mut self.shown {
                        *rows = Some(r);
                    }
                    self.fetching = None;
                }
                None => ctx.request_repaint_after(Duration::from_millis(250)),
            }
        }
    }
}

/// A listing page being fetched, until it arrives.
type Fetch = Arc<Mutex<Option<Result<tracks::Listing, String>>>>;

/// The Tracks page's browser.
#[derive(Default)]
struct Tracks {
    site: usize,
    /// The category shown, or `None` while showing a search.
    kind: Option<usize>,
    search: String,
    page: u32,
    listing: Option<tracks::Listing>,
    fetching: Option<Fetch>,
    error: Option<String>,
    added: tracks::Added,
    /// Downloads by address, and how the finished ones went.
    jobs: std::collections::HashMap<String, Arc<tracks::Job>>,
    failed: std::collections::HashMap<String, String>,
    /// The most raced tracks, once their list has come.
    popular: Option<Vec<tracks::Track>>,
    popular_fetch: Option<Arc<Mutex<Option<Result<Vec<tracks::Track>, String>>>>>,
    popular_error: Option<String>,
    /// Tracks waiting their turn to download ("Get them all"), and how
    /// many that started with, for its progress.
    queue: std::collections::VecDeque<tracks::Track>,
    queued: usize,
    /// Where tracks go: the game folder and the Free Pack's, as set up.
    homes: Vec<std::path::PathBuf>,
    /// The popular tracks' pictures by address, fetched the first time
    /// the mouse rests on a track, then kept.
    pictures: std::collections::HashMap<String, Picture>,
    /// Players' shared Course Builder tracks.
    shared: shared::SharedTracks,
    /// Players' shared skins and mods.
    library: library::Library,
    /// The classic tracks (2000 to 2005), read the first time the page
    /// shows, and the year (0 is 2000), event and search picked.
    classics: Option<Vec<tracks::Classic>>,
    classic_year: u16,
    classic_kind: usize,
    classic_search: String,
}

/// A track's picture: on its way, there, or not to be had.
enum Picture {
    Loading(Arc<Mutex<Option<Option<egui::ColorImage>>>>),
    Ready(egui::TextureHandle),
    Missing,
}

/// The picture at `url` for a hover: a spinner until it has come.
fn track_picture(ui: &mut egui::Ui, pictures: &mut std::collections::HashMap<String, Picture>, url: &str) {
    let p = pictures.entry(url.to_string()).or_insert_with(|| {
        let slot = Arc::new(Mutex::new(None));
        let s = slot.clone();
        let u = url.to_string();
        std::thread::spawn(move || *s.lock().unwrap() = Some(tracks::picture(&u)));
        Picture::Loading(slot)
    });
    if let Picture::Loading(slot) = p {
        let got = slot.lock().unwrap().take();
        match got {
            Some(Some(image)) => *p = Picture::Ready(ui.ctx().load_texture(url, image, egui::TextureOptions::LINEAR)),
            Some(None) => *p = Picture::Missing,
            None => {
                ui.horizontal(|ui| {
                    ui.spinner();
                    ui.label("Getting its picture…");
                });
                ui.ctx().request_repaint_after(Duration::from_millis(100));
                return;
            }
        }
    }
    match p {
        Picture::Ready(t) => {
            let size = t.size_vec2();
            let scale = (360.0 / size.x).min(1.0);
            ui.add(egui::Image::new(&*t).fit_to_exact_size(size * scale));
        }
        _ => {
            ui.label("No picture.");
        }
    }
}

/// How many tracks download at once from "Get them all".
const AT_ONCE: usize = 3;

impl Tracks {
    fn fetch(&mut self, page: u32) {
        let site = &tracks::SITES[self.site];
        let query = match self.kind {
            Some(k) => site.kinds[k].category.to_string(),
            None => self.search.trim().to_string(),
        };
        let slot = Arc::new(Mutex::new(None));
        let s = slot.clone();
        std::thread::spawn(move || *s.lock().unwrap() = Some(tracks::list(site, &query, page)));
        self.page = page;
        self.error = None;
        self.fetching = Some(slot);
    }

    fn poll(&mut self, ctx: &egui::Context) {
        if let Some(f) = &self.fetching {
            let got = f.lock().unwrap().take();
            match got {
                Some(Ok(l)) => {
                    self.listing = Some(l);
                    self.fetching = None;
                }
                Some(Err(e)) => {
                    self.error = Some(e);
                    self.fetching = None;
                }
                None => ctx.request_repaint_after(Duration::from_millis(100)),
            }
        }
        let mut done = Vec::new();
        for (url, job) in &self.jobs {
            if let Some(r) = job.result.lock().unwrap().take() {
                done.push((url.clone(), r));
            }
        }
        for (url, r) in done {
            self.jobs.remove(&url);
            match r {
                Ok(_) => {
                    self.failed.remove(&url);
                }
                Err(e) => {
                    self.failed.insert(url, e);
                }
            }
            self.added = tracks::Added::load();
        }
        if let Some(f) = &self.popular_fetch {
            let got = f.lock().unwrap().take();
            match got {
                Some(Ok(l)) => {
                    self.popular = Some(l);
                    self.popular_fetch = None;
                }
                Some(Err(e)) => {
                    self.popular_error = Some(e);
                    self.popular_fetch = None;
                }
                None => ctx.request_repaint_after(Duration::from_millis(100)),
            }
        }
        while self.jobs.len() < AT_ONCE && !self.homes.is_empty() {
            let Some(track) = self.queue.pop_front() else { break };
            if self.jobs.contains_key(&track.url) || self.added.has(&self.homes[0], &track.url) {
                continue;
            }
            self.failed.remove(&track.url);
            self.jobs.insert(track.url.clone(), tracks::add(track, self.homes.clone()));
        }
        if self.queue.is_empty() && self.jobs.is_empty() {
            self.queued = 0;
        }
        if !self.jobs.is_empty() {
            ctx.request_repaint_after(Duration::from_millis(100));
        }
    }

    fn fetch_popular(&mut self) {
        let slot = Arc::new(Mutex::new(None));
        let s = slot.clone();
        std::thread::spawn(move || *s.lock().unwrap() = Some(tracks::popular()));
        self.popular_error = None;
        self.popular_fetch = Some(slot);
    }
}

/// A file in the OpenMCM2 folder that says the starter set was turned
/// down ("No thanks"), so the Play page stops suggesting it.
const STARTER_NO: &str = "starter-set-no-thanks.txt";
/// There once the player has hidden the Play page's monster trucks card.
const TRUCKS_NO: &str = "monster-trucks-seen.txt";

fn starter_declined() -> bool {
    settings::user_dir().join(STARTER_NO).is_file()
}

/// What the launcher downloaded and can remove again.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Removable {
    FreePack,
    Menus,
    Demo,
}

impl Removable {
    /// Its folder in the OpenMCM2 folder.
    fn folder(self) -> &'static str {
        match self {
            Removable::FreePack => "FreePack",
            Removable::Menus => "NewMenus",
            Removable::Demo => "GAME",
        }
    }
    fn label(self) -> &'static str {
        match self {
            Removable::FreePack => "Remove the Free Pack",
            Removable::Menus => "Remove the new look menus",
            Removable::Demo => "Remove the demo",
        }
    }
    fn about(self) -> &'static str {
        match self {
            Removable::FreePack => "Deletes the downloaded Free Pack to free the space. Your profiles and saves stay, but tracks you built or added that live in its folder go with it. You can download it again any time.",
            Removable::Menus => "Deletes the downloaded new look menus. The game shows the original menus until you download them again.",
            Removable::Demo => "Deletes the downloaded MM2 demo to free the space. Your profiles and saves stay, but tracks you built or added that live in its folder go with it. You can download it again any time.",
        }
    }
    fn ask(self) -> &'static str {
        match self {
            Removable::FreePack => "Remove the Free Pack from this computer? Tracks you built or added in its folder go too.",
            Removable::Menus => "Remove the new look menus from this computer?",
            Removable::Demo => "Remove the demo from this computer? Tracks you built or added in its folder go too.",
        }
    }
    fn done(self) -> &'static str {
        match self {
            Removable::FreePack => "The Free Pack is removed.",
            Removable::Menus => "The new look menus are removed.",
            Removable::Demo => "The demo is removed.",
        }
    }
}

/// What a check for updates found, once it's done.
type Checked = Arc<Mutex<Option<Result<Option<update::Release>, String>>>>;

/// Where the self-update has got to.
enum Update {
    Idle,
    Checking(Checked),
    UpToDate,
    Found(update::Release),
    /// A newer release the player said "not now" to.
    Dismissed(update::Release),
    Installing(update::Release, Arc<update::Progress>),
    Failed(String),
}

impl Launcher {
    fn new(ctx: &egui::Context) -> Launcher {
        let install = match update::current() {
            Some(_) => update::Install::here(),
            None => Err("this copy was built from source, so it doesn't update itself".into()),
        };
        if let Ok(i) = &install {
            i.tidy();
        }
        let mut l = Launcher::with(Settings::load(), install);
        l.pad = Some(pad::PadKeys::start(ctx.clone()));
        if cfg!(target_os = "linux") {
            steam::follow_move();
            l.steam = steam::state();
        }
        l.boards.send(&l.settings);
        // `--updates`: opened from the game's update note, so straight to
        // the Updates page with the check made whatever the setting.
        let asked = std::env::args().any(|a| a == "--updates");
        if asked {
            l.page = Page::Updates;
        }
        if (l.settings.check_updates || asked) && l.install.is_ok() {
            l.check_updates();
        }
        // A Free Pack since moved or deleted.
        if l.settings.freepack.as_deref().is_some_and(|p| !game::is_pack(p)) {
            l.settings.freepack = None;
        }
        // A newer Free Pack, for one downloaded here.
        if let Some(dir) = l.settings.freepack.clone().filter(|d| freepack::local(d).is_some() && l.settings.check_updates) {
            let slot = l.pack_update.clone();
            std::thread::spawn(move || *slot.lock().unwrap() = Some(freepack::check(&dir)));
        }
        // The new look menus downloaded on their own: still there, and
        // newer ones when the player uses them.
        if l.settings.menus_pack.as_deref().is_some_and(|p| !game::has_menus(p)) {
            l.settings.menus_pack = None;
        }
        if let Some(dir) = l.settings.menus_pack.clone().filter(|d| freepack::local(d).is_some() && l.settings.check_updates && l.settings.new_menus) {
            let slot = l.menus_update.clone();
            std::thread::spawn(move || *slot.lock().unwrap() = Some(freepack::check(&dir)));
        }
        // A game copied before but since moved or deleted.
        if let Some(g) = l.settings.game.clone() {
            if !game::missing(&g).is_empty() {
                l.note = Some((format!("The game data at {} is gone or incomplete. Set it up again.", g.display()), true));
                l.settings.game = None;
            }
        }
        // The sharpened bikes and riders and signs: any new or repainted
        // skins since (quick when there are none), or what a stopped run
        // left.
        if (l.settings.ai_bikes || l.settings.ai_signs) && l.settings.enhanced && l.settings.game.is_some() && ai_bikes::available() {
            l.ai_job = Some(ai_bikes::start(&l.settings));
        }
        l
    }

    /// The launcher with `settings`, before anything is checked.
    fn with(settings: Settings, install: Result<update::Install, String>) -> Launcher {
        Launcher {
            saved: settings.clone(),
            settings,
            import: None,
            pack_import: None,
            pack_download: None,
            demo_download: None,
            mm1_download: None,
            trucks_download: None,
            pack_update: Arc::new(Mutex::new(None)),
            menus_download: None,
            menus_update: Arc::new(Mutex::new(None)),
            running: None,
            bridge: None,
            bridge_to: String::new(),
            physics_paste: String::new(),
            export_pick: None,
            export_job: None,
            ai_job: None,
            codes: Default::default(),
            note: None,
            removing: None,
            exit_asked: false,
            steam: steam::State::NoSteam,
            steam_asked: false,
            steam_job: None,
            choosing: false,
            show_free: false,
            install,
            update: Update::Idle,
            tracks: Tracks { added: tracks::Added::load(), ..Default::default() },
            boards: Boards::default(),
            logo: None,
            page: Page::Play,
            pad: None,
            pad_scroll: 0.0,
        }
    }

    fn pick(&mut self, path: PathBuf) {
        if demo::is_installer(&path) {
            self.note = None;
            self.demo_download = Some(demo::install(Some(path), settings::user_dir().join("GAME")));
            return;
        }
        match Source::of(&path) {
            Ok(source) => {
                self.note = None;
                self.import = Some(game::import(source, settings::user_dir().join("GAME")));
            }
            Err(e) => self.note = Some((e, true)),
        }
    }

    fn play(&mut self, ctx: &egui::Context) {
        self.play_with(ctx, &[]);
    }

    /// Starts the game with `extra` after the settings' own options.
    fn play_with(&mut self, ctx: &egui::Context, extra: &[&str]) {
        let Some(viewer) = settings::viewer() else {
            self.note = Some(("Can't find mm2-viewer next to the launcher.".into(), true));
            return;
        };
        let log = settings::user_dir().join("last-run.log");
        let err = std::fs::File::create(&log).map(Stdio::from).unwrap_or(Stdio::null());
        let mut cmd = Command::new(&viewer);
        cmd.args(self.settings.args()).args(extra).stdout(Stdio::null()).stderr(err);
        if let (false, Some(g)) = (self.settings.free_graphics, &self.settings.game) {
            cmd.current_dir(g);
        }
        // The viewer is a console program; without this Windows opens a
        // console window for it behind the game.
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            const CREATE_NO_WINDOW: u32 = 0x0800_0000;
            cmd.creation_flags(CREATE_NO_WINDOW);
        }
        match cmd.spawn() {
            Ok(child) => {
                self.running = Some(child);
                self.note = None;
                // Out of the way while the game runs, so it can't show
                // through behind a full-screen game; back when it ends.
                ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(true));
            }
            Err(e) => self.note = Some((format!("Couldn't start the game: {e}"), true)),
        }
    }

    /// A desktop shortcut that starts the game straight away, without the
    /// launcher, with the settings last saved here.
    fn make_shortcut(&mut self) {
        let Some(viewer) = settings::viewer() else {
            self.note = Some(("Can't find mm2-viewer next to the launcher.".into(), true));
            return;
        };
        self.note = Some(match shortcut::make(&viewer) {
            Ok(at) => (
                format!("Shortcut made: {}. It always starts with the settings here.", at.display()),
                false,
            ),
            Err(e) => (e, true),
        });
    }

    fn check_updates(&mut self) {
        let slot = Arc::new(Mutex::new(None));
        let s = slot.clone();
        std::thread::spawn(move || *s.lock().unwrap() = Some(update::check()));
        self.update = Update::Checking(slot);
    }

    fn install_update(&mut self, release: update::Release) {
        if let Ok(install) = self.install.clone() {
            self.update = Update::Installing(release.clone(), update::start(release, install));
        }
    }

    fn poll_update(&mut self, ctx: &egui::Context) {
        let checked = match &self.update {
            Update::Checking(slot) => slot.lock().unwrap().take(),
            _ => None,
        };
        let installed = match &self.update {
            Update::Installing(_, p) => p.result.lock().unwrap().take(),
            _ => None,
        };
        let waiting = matches!(self.update, Update::Checking(_) | Update::Installing(..));
        if let Some(r) = checked {
            self.update = match r {
                Ok(Some(r)) => Update::Found(r),
                Ok(None) => Update::UpToDate,
                Err(e) => Update::Failed(e),
            };
        } else if let Some(r) = installed {
            match r {
                Ok(_) => {
                    let _ = self.settings.save();
                    let restarted = self.install.as_ref().map_err(|e| e.clone()).and_then(|i| update::restart(i).map_err(|e| e.to_string()));
                    match restarted {
                        Ok(()) => std::process::exit(0),
                        Err(e) => {
                            self.update = Update::Failed(format!("updated, but couldn't restart ({e}); open OpenMCM2 again"))
                        }
                    }
                }
                Err(e) => self.update = Update::Failed(format!("{e}. Nothing was changed.")),
            }
        } else if waiting {
            ctx.request_repaint_after(Duration::from_millis(100));
        }
    }

    fn poll(&mut self, ctx: &egui::Context) {
        self.poll_update(ctx);
        if let Some(job) = &self.steam_job {
            let got = job.lock().unwrap().take();
            match got {
                Some(r) => {
                    self.note = Some(match r {
                        Ok(said) => (said, false),
                        Err(e) => (e, true),
                    });
                    self.steam_job = None;
                    self.steam = steam::state();
                }
                None => ctx.request_repaint_after(std::time::Duration::from_millis(250)),
            }
        }
        self.tracks.poll(ctx);
        self.boards.poll(ctx);
        if let Some(p) = self.import.clone() {
            let r = p.result.lock().unwrap().take();
            if let Some(r) = r {
                match r {
                    Ok(dir) => {
                        // A high-res pack beside the game, as the repo keeps one.
                        if self.settings.hires.is_none() {
                            let near = dir.parent().map(|d| d.join("textures-hires"));
                            self.settings.hires = near.filter(|d| d.is_dir());
                        }
                        self.note = Some((format!("Game data ready in {}", dir.display()), false));
                        self.settings.game = Some(dir);
                        self.settings.free_graphics = false;
                        self.choosing = false;
                    }
                    Err(e) => self.note = Some((e, true)),
                }
                self.import = None;
            } else {
                ctx.request_repaint_after(Duration::from_millis(100));
            }
        }
        if let Some(p) = self.demo_download.clone() {
            let r = p.result.lock().unwrap().take();
            if let Some(r) = r {
                match r {
                    Ok(dir) => {
                        self.settings.game = Some(dir);
                        self.settings.free_graphics = false;
                        self.choosing = false;
                        if self.settings.freepack.is_none() && self.pack_download.is_none() {
                            // The demo's missing tracks, bikes and screens
                            // come from the Free Pack.
                            self.note = Some(("The demo is ready. Now getting the Free Pack, which fills in everything the demo lacks.".into(), false));
                            self.pack_download = Some(freepack::install(settings::user_dir().join("FreePack")));
                        } else {
                            self.note = Some(("The demo is ready: press Play.".into(), false));
                        }
                        let _ = self.settings.save();
                    }
                    Err(e) => self.note = Some((e, true)),
                }
                self.demo_download = None;
            } else {
                ctx.request_repaint_after(Duration::from_millis(100));
            }
        }
        if let Some(p) = self.mm1_download.clone() {
            let r = p.result.lock().unwrap().take();
            if let Some(r) = r {
                match r {
                    Ok(dir) if demo::is_mm1_demo(&dir) => {
                        self.settings.more.mm1_folder = dir.display().to_string();
                        self.note = Some(("MM1 demo ready: its tracks are marked (MM1).".into(), false));
                        let _ = self.settings.save();
                    }
                    // From a zip or CD image: the game (its folder is used
                    // from now on) or add-on tracks (found where they are).
                    Ok(dir) => {
                        if !dir.ends_with(mm1_import::ADDONS) {
                            self.settings.more.mm1_folder = dir.display().to_string();
                            let _ = self.settings.save();
                        }
                        self.note = Some((p.stage.lock().unwrap().clone(), false));
                    }
                    Err(e) => self.note = Some((e, true)),
                }
                self.mm1_download = None;
            } else {
                ctx.request_repaint_after(Duration::from_millis(100));
            }
        }
        if let Some(p) = self.trucks_download.clone() {
            let r = p.result.lock().unwrap().take();
            if let Some(r) = r {
                match r {
                    Ok(_) => {
                        // Downloaded trucks are for driving: the extra goes on.
                        self.settings.more.monster_trucks = true;
                        let _ = self.settings.save();
                        self.note = Some((p.stage.lock().unwrap().clone(), false));
                    }
                    Err(e) => self.note = Some((e, true)),
                }
                self.trucks_download = None;
            } else {
                ctx.request_repaint_after(Duration::from_millis(100));
            }
        }
        if let Some(p) = self.pack_import.clone() {
            let r = p.result.lock().unwrap().take();
            if let Some(r) = r {
                match r {
                    Ok(dir) => {
                        self.note = Some((format!("Free Pack ready in {}", dir.display()), false));
                        self.settings.freepack = Some(dir);
                        self.settings.free_graphics = true;
                        self.choosing = false;
                    }
                    Err(e) => self.note = Some((e, true)),
                }
                self.pack_import = None;
            } else {
                ctx.request_repaint_after(Duration::from_millis(100));
            }
        }
        if let Some(p) = self.pack_download.clone() {
            let r = p.result.lock().unwrap().take();
            if let Some(r) = r {
                match r {
                    Ok(dir) => {
                        self.note = Some(("The Free Pack is ready.".into(), false));
                        self.settings.freepack = Some(dir);
                        // With the demo, the pack fills in under the demo's
                        // own look rather than replacing it.
                        self.settings.free_graphics = !self.settings.game.as_deref().is_some_and(mm2_settings::is_demo);
                        self.choosing = false;
                        let _ = self.settings.save();
                        *self.pack_update.lock().unwrap() = Some(Ok(None));
                    }
                    Err(e) => self.note = Some((e, true)),
                }
                self.pack_download = None;
            } else {
                ctx.request_repaint_after(Duration::from_millis(100));
            }
        }
        if let Some(p) = self.menus_download.clone() {
            let r = p.result.lock().unwrap().take();
            if let Some(r) = r {
                match r {
                    Ok(dir) => {
                        self.note = Some(("The new look menus are ready.".into(), false));
                        self.settings.menus_pack = Some(dir);
                        self.settings.new_menus = true;
                        let _ = self.settings.save();
                        *self.menus_update.lock().unwrap() = Some(Ok(None));
                    }
                    Err(e) => self.note = Some((e, true)),
                }
                self.menus_download = None;
            } else {
                ctx.request_repaint_after(Duration::from_millis(100));
            }
        }
        if let Some(child) = &mut self.running {
            match child.try_wait() {
                Ok(Some(status)) => {
                    if !status.success() {
                        let log = settings::user_dir().join("last-run.log");
                        let tail = std::fs::read_to_string(&log).unwrap_or_default();
                        let last = tail.lines().rev().find(|l| !l.trim().is_empty()).unwrap_or("").to_string();
                        self.note = Some((format!("The game stopped with an error: {last}\n(full log: {})", log.display()), true));
                    }
                    self.running = None;
                    // Laps from the race just run.
                    self.boards.send(&self.settings);
                    // The game's Tweaks box, or its event page's time and
                    // weather, may have changed them.
                    let game = Settings::load();
                    if game != self.saved {
                        self.settings = game.clone();
                        self.saved = game;
                    }
                    ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(false));
                    ctx.send_viewport_cmd(egui::ViewportCommand::Focus);
                }
                Ok(None) => ctx.request_repaint_after(Duration::from_millis(500)),
                Err(_) => self.running = None,
            }
        }
    }
}

/// The launcher's pages, picked in the sidebar.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Page {
    Play,
    Graphics,
    Extras,
    Tracks,
    Updates,
}

impl Page {
    /// The page `by` along the sidebar from this one, round the ends:
    /// the pad's triggers.
    fn step(self, by: i32) -> Page {
        const ALL: [Page; 5] = [Page::Play, Page::Graphics, Page::Extras, Page::Tracks, Page::Updates];
        let at = ALL.iter().position(|&p| p == self).unwrap_or(0) as i32;
        ALL[(at + by).rem_euclid(ALL.len() as i32) as usize]
    }
}

impl eframe::App for Launcher {
    // Runs while minimized too, so the launcher sees the game end.
    fn logic(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.poll(ctx);
    }

    fn raw_input_hook(&mut self, ctx: &egui::Context, raw: &mut egui::RawInput) {
        if let Some(pad) = &self.pad {
            if self.running.is_none() {
                for step in pad.feed(ctx, raw, &mut self.pad_scroll) {
                    self.page = self.page.step(step);
                }
            }
        }
    }

    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        self.draw(ui);
        if self.settings != self.saved && self.import.is_none() {
            let _ = self.settings.save();
            self.saved = self.settings.clone();
        }
    }
}

impl Launcher {
    /// The whole window: the sidebar with the pages and the Play button,
    /// and the page picked.
    fn draw(&mut self, ui: &mut egui::Ui) {
        if self.logo.is_none() {
            let png = eframe::icon_data::from_png_bytes(LOGO_PNG).expect("built-in logo");
            let image = egui::ColorImage::from_rgba_unmultiplied([png.width as usize, png.height as usize], &png.rgba);
            self.logo = Some(ui.ctx().load_texture("logo", image, egui::TextureOptions::LINEAR));
        }
        let busy = self.import.is_some()
            || self.pack_import.is_some()
            || self.pack_download.is_some()
            || self.menus_download.is_some()
            || self.demo_download.is_some()
            || self.mm1_download.is_some()
            || self.trucks_download.is_some();
        egui::Panel::left("nav")
            .exact_size(236.0)
            .resizable(false)
            .frame(egui::Frame::new().fill(look::SIDEBAR).inner_margin(16).stroke(egui::Stroke::new(1.0, look::LINE)))
            .show(ui, |ui| self.sidebar(ui, busy));
        egui::CentralPanel::default()
            .frame(egui::Frame::new().fill(look::BG).inner_margin(egui::Margin { left: 28, right: 20, top: 18, bottom: 8 }))
            .show(ui, |ui| {
                let scroll = std::mem::take(&mut self.pad_scroll);
                egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
                    if scroll != 0.0 {
                        ui.scroll_with_delta(egui::vec2(0.0, -scroll));
                    }
                    ui.set_max_width(ui.available_width().min(1000.0));
                    match self.page {
                        Page::Play => self.play_page(ui, busy),
                        Page::Graphics => self.graphics_page(ui, busy),
                        Page::Extras => self.extras_page(ui),
                        Page::Tracks => self.tracks_page(ui, busy),
                        Page::Updates => self.updates_page(ui),
                    }
                    ui.add_space(12.0);
                });
            });
    }

    fn sidebar(&mut self, ui: &mut egui::Ui, busy: bool) {
        if let Some(logo) = &self.logo {
            let w = ui.available_width();
            let size = logo.size_vec2() * (w / logo.size_vec2().x).min(0.5);
            ui.add(egui::Image::new(logo).fit_to_exact_size(size)).on_hover_text("OpenMCM2");
        }
        ui.add_space(18.0);
        let update = matches!(self.update, Update::Found(_));
        for (page, i, name) in [
            (Page::Play, look::icon::ICON_SPORTS_MOTORSPORTS, "Play"),
            (Page::Graphics, look::icon::ICON_TUNE, "Graphics"),
            (Page::Extras, look::icon::ICON_EXTENSION, "Extras"),
            (Page::Tracks, look::icon::ICON_ROUTE, "Tracks"),
            (Page::Updates, look::icon::ICON_UPDATE, if update { "Updates  •" } else { "Updates" }),
        ] {
            if look::nav(ui, self.page == page, i, name) {
                self.page = page;
            }
        }
        // From the bottom up: Exit and the version, the shortcut, Play,
        // and the last thing to tell the player.
        ui.with_layout(egui::Layout::bottom_up(egui::Align::Min), |ui| {
            ui.add_space(2.0);
            self.exit_button(ui, busy);
            ui.add_space(6.0);
            let version = update::current().map_or("Built from source".to_string(), |v| format!("OpenMCM2 {v}"));
            // The version, and the Discord link beside it.
            ui.horizontal(|ui| {
                ui.label(look::weak(version));
                if ui
                    .add(egui::Button::new(look::with(look::icon::ICON_GROUPS, "Discord")).frame(false))
                    .on_hover_text(format!("Join the OpenMCM2 Discord: chat, share tracks, find races. Opens {DISCORD_URL}"))
                    .clicked()
                {
                    ui.ctx().open_url(egui::OpenUrl::new_tab(DISCORD_URL));
                }
            });
            ui.add_space(6.0);
            let can = self.can_play() && !busy;
            if ui
                .add_enabled(can, egui::Button::new(look::with(look::icon::ICON_SHORTCUT, "Desktop shortcut")).min_size(egui::vec2(ui.available_width(), 32.0)))
                .on_hover_text("Starts the game straight away, skipping the launcher, with the settings here. Change them here and the shortcut follows.")
                .clicked()
            {
                self.make_shortcut();
            }
            if cfg!(target_os = "linux") {
                ui.add_space(4.0);
                self.steam_button(ui);
            }
            ui.add_space(4.0);
            let ready = self.can_play() && !busy && self.running.is_none();
            let label = if self.running.is_some() { "Running…".to_string() } else { look::with(look::icon::ICON_PLAY_CIRCLE, "PLAY") };
            if look::big_button(ui, &label, 54.0, ready).clicked() {
                let _ = self.settings.save();
                self.saved = self.settings.clone();
                let ctx = ui.ctx().clone();
                self.play(&ctx);
            }
            if !self.can_play() && !busy {
                ui.label(look::weak(if self.settings.free_graphics {
                    "Add the Free Pack first (Play page)."
                } else {
                    "Set up the game data first."
                }));
            }
            if let Some((text, bad)) = &self.note {
                ui.add_space(4.0);
                ui.add(egui::Label::new(egui::RichText::new(text).color(if *bad { look::BAD } else { look::GOOD }).size(13.0)).wrap());
            }
        });
    }

    /// Linux: puts OpenMCM2 in Steam as a non-Steam game, with our own
    /// library pictures, and in the app menu. Steam only takes it in while
    /// closed, so with Steam running the first press asks, and the second
    /// closes Steam, adds it and starts Steam again. In Gaming Mode Steam
    /// can't be closed from here: it's added and the player restarts Steam.
    fn steam_button(&mut self, ui: &mut egui::Ui) {
        let working = self.steam_job.is_some();
        let gaming = in_gamescope();
        let steam_up = !gaming && steam::running();
        let (label, tip) = match self.steam {
            _ if working => ("Adding to Steam…", "Closing Steam, adding OpenMCM2 and starting Steam again."),
            _ if self.steam_asked => (
                "Press again to restart Steam",
                "Steam only takes in new games while it's closed: pressing again closes Steam, adds OpenMCM2 and starts Steam again. A game running in Steam should be quit first.",
            ),
            steam::State::NoSteam => ("Add to Steam", "Couldn't find Steam here. Install Steam and sign in once, then this adds OpenMCM2 to it."),
            steam::State::NotAdded => (
                "Add to Steam",
                "Adds OpenMCM2 to your Steam library as a non-Steam game, so it's in Gaming Mode on a Steam Deck or Steam Machine, with its own cover, banner, logo and icon (made from the OpenMCM2 logo). It also goes in your desktop's app menu. Steam needs to restart to see it: the launcher does that for you (or tells you how in Gaming Mode). It starts this launcher; to go straight into the game, set Steam's Launch Options for it to --play.",
            ),
            steam::State::Added => (
                "In Steam",
                "OpenMCM2 is in your Steam library and the app menu. Press to put them back as new (the name, icon and any missing pictures); your play time, launch options and pictures you chose yourself stay.",
            ),
            steam::State::Moved => (
                "Fix Steam shortcut",
                "Steam's OpenMCM2 points at where it used to be (the AppImage moved or is a new version). Press to point it here; its pictures, play time and launch options stay.",
            ),
        };
        let icon = if self.steam == steam::State::Added && !working && !self.steam_asked {
            look::icon::ICON_CHECK_CIRCLE
        } else {
            look::icon::ICON_SPORTS_ESPORTS
        };
        let can = !working && self.steam != steam::State::NoSteam;
        let r = ui
            .add_enabled(can, egui::Button::new(look::with(icon, label)).min_size(egui::vec2(ui.available_width(), 32.0)))
            .on_hover_text(tip)
            .on_disabled_hover_text(tip);
        if r.clicked() {
            if steam_up && !self.steam_asked {
                self.steam_asked = true;
                return;
            }
            self.steam_asked = false;
            let restart = if gaming {
                steam::Restart::GamingMode
            } else if steam_up {
                steam::Restart::Yes
            } else {
                steam::Restart::No
            };
            let slot: Slot<String> = Arc::new(Mutex::new(None));
            let s = slot.clone();
            std::thread::spawn(move || *s.lock().unwrap() = Some(steam::add(restart)));
            self.steam_job = Some(slot);
            self.note = None;
        } else if self.steam_asked && !r.has_focus() && !r.hovered() {
            self.steam_asked = false;
        }
    }

    /// Closes the launcher: on a Steam Deck in Game Mode there's no
    /// window to close, so this is the way back to Steam. The pad gets
    /// here with the D-pad (down from the version) or the shoulder
    /// buttons, and A presses it. A game already running carries on.
    /// While something is being copied or downloaded, the first press
    /// only asks.
    fn exit_button(&mut self, ui: &mut egui::Ui, busy: bool) {
        let label = if self.exit_asked { "Press again to exit" } else { "Exit" };
        let tip = if busy {
            "Closes the launcher. The copy or download going now stops, and starts over next time."
        } else if self.running.is_some() {
            "Closes the launcher. The game keeps running."
        } else {
            "Closes the launcher. Your settings are saved as you go."
        };
        let r = ui
            .add(egui::Button::new(look::with(look::icon::ICON_LOGOUT, label)).min_size(egui::vec2(ui.available_width(), 32.0)))
            .on_hover_text(tip);
        if r.clicked() {
            if busy && !self.exit_asked {
                self.exit_asked = true;
                return;
            }
            let _ = self.settings.save();
            self.saved = self.settings.clone();
            ui.ctx().send_viewport_cmd(egui::ViewportCommand::Close);
        } else if self.exit_asked && !r.has_focus() && !r.hovered() {
            self.exit_asked = false;
        }
    }

    // ---- Play ----

    fn play_page(&mut self, ui: &mut egui::Ui, busy: bool) {
        look::page_title(ui, "Ready to ride", "");
        self.update_banner(ui, busy);
        // Coming back: what was picked last time, and one big Play. The
        // first time (or after Change, or while something is coming in):
        // the MM2 way first, the free version below it.
        let working = self.import.is_some() || self.demo_download.is_some() || self.pack_import.is_some() || self.pack_download.is_some();
        let ready = self.can_play() && !self.choosing && !working;
        if ready {
            self.ready_card(ui, busy);
            // The new look menus with the MM2 graphics and no Free Pack:
            // just the menus, a small download.
            if !self.settings.free_graphics && self.settings.new_menus && self.settings.game.is_some() && self.settings.freepack.is_none() {
                self.menus_card(ui, busy);
            }
        } else {
            self.mm2_card(ui, busy);
            self.free_row(ui, busy);
            // The look, right under the ways to play: Original unless
            // Enhanced is picked here.
            self.summary_card(ui, true);
            if self.choosing && self.can_play() && !working {
                if ui.button("Back").on_hover_text("Keeps what you had picked.").clicked() {
                    self.choosing = false;
                }
                ui.add_space(8.0);
            }
        }
        self.new_trucks_card(ui, busy);
        self.starter_card(ui, busy);
        self.make_card(ui, busy);
        // The first game: where it was found, or how to add it.
        self.mm1_card(ui, busy);
        if ready {
            self.summary_card(ui, false);
        }
        self.playtime_card(ui);
        self.display_card(ui);
        self.kept_card(ui, busy);
    }

    /// Whether Play has what it needs: the game data, or the Free Pack.
    fn can_play(&self) -> bool {
        match self.settings.free_graphics {
            true => self.settings.freepack.is_some(),
            false => self.settings.game.is_some(),
        }
    }

    /// Saves the settings and starts the game.
    fn start(&mut self, ctx: &egui::Context) {
        let _ = self.settings.save();
        self.saved = self.settings.clone();
        self.play(ctx);
    }

    /// What was picked last time, ready to go: Play, or Change.
    fn ready_card(&mut self, ui: &mut egui::Ui, busy: bool) {
        use look::icon;
        let s = &self.settings;
        let is_demo = s.game.as_deref().is_some_and(mm2_settings::is_demo);
        let (title, why) = match (s.free_graphics, is_demo) {
            (true, _) => ("The free version", "New free art and sound.".to_string()),
            (false, true) => ("The free MM2 demo", "Original look, extra tracks from the Free Pack.".to_string()),
            (false, false) => ("Your MM2 game", match &s.game {
                Some(g) => format!("From {}", g.display()),
                None => String::new(),
            }),
        };
        // Both choices right here, one press each: the graphics (and the
        // sounds and tracks that go with them) and the menus' look.
        let (has_game, has_pack) = (s.game.is_some(), s.freepack.is_some());
        let new_menus_here = has_pack || s.menus_pack.is_some();
        let free = s.free_graphics;
        // The demo's menus don't go over the free graphics (it lacks some).
        let original_menus_here = has_game && !(free && is_demo);
        let menus_new = s.new_menus || !original_menus_here;
        let mut pick_free = None;
        let mut pick_menus = None;
        let mut pick_sounds = None;
        let mut pick_look: Option<Settings> = None;
        let mut to_graphics = false;
        let mm2_sounds = s.sounds.unwrap_or(!free);
        let mut go = false;
        let mut change = false;
        look::card(ui, icon::ICON_PLAY_CIRCLE, title, |ui| {
            look::tag(ui, "Ready");
            ui.add(egui::Label::new(look::weak(why)).truncate()).on_hover_text(match (free, is_demo) {
                (true, _) => "All-new art and sound made for OpenMCM2, from the Free Pack.",
                (false, true) => "Microsoft's demo with the original look. The Free Pack fills in the other tracks, so every event is open.",
                (false, false) => "Your own Motocross Madness 2 files.",
            });
            ui.add_space(6.0);
            let busy_now = busy || self.running.is_some();
            egui::Grid::new("ready_switches").num_columns(2).spacing([10.0, 6.0]).show(ui, |ui| {
                ui.label(look::weak("Graphics"));
                let r = ui.add_enabled_ui(!busy_now && has_game && has_pack, |ui| {
                    look::segmented(
                        ui,
                        free,
                        &[
                            look::Choice::new(false, if is_demo { "MM2 demo" } else { "MM2" })
                                .icon(icon::ICON_DISC_FULL)
                                .hover("The original game's bikes, riders, tracks and sounds, from your MM2 files."),
                            look::Choice::new(true, "Free version")
                                .icon(icon::ICON_FOREST)
                                .hover("The Free Pack's all-new bikes, riders, tracks and sounds, even with your MM2 files here."),
                        ],
                    )
                });
                r.response.on_disabled_hover_text(if !has_pack {
                    "Get the free version with Change to switch to it here."
                } else {
                    "Set up your MM2 files or the demo with Change to switch to them here."
                });
                pick_free = r.inner;
                ui.end_row();
                ui.label(look::weak("Menus"));
                let r = ui.add_enabled_ui(!busy_now && original_menus_here, |ui| {
                    look::segmented(
                        ui,
                        menus_new,
                        &[
                            look::Choice::new(false, "Original").icon(icon::ICON_HISTORY).hover("The menus exactly as Motocross Madness 2 had them, from your MM2 files."),
                            look::Choice::new(true, "New look").icon(icon::ICON_AUTO_AWESOME).hover(if new_menus_here || free {
                                "The same menus and buttons, redrawn in a new style."
                            } else {
                                "The same menus and buttons, redrawn in a new style. With the MM2 graphics, just the menus download (under 100 MB)."
                            }),
                        ],
                    )
                });
                r.response.on_disabled_hover_text(if has_game {
                    "The free version with the demo wears the new look menus."
                } else {
                    "The original menus need your MM2 files or the demo."
                });
                pick_menus = r.inner;
                ui.end_row();
                // The sounds: the MM2 files' (or the demo's) or the Free
                // Pack's, with either graphics.
                if has_game && has_pack {
                    ui.label(look::weak("Sounds"));
                    let r = ui.add_enabled_ui(!busy_now, |ui| {
                        look::segmented(
                            ui,
                            mm2_sounds,
                            &[
                                look::Choice::new(true, "MM2").icon(icon::ICON_DISC_FULL).hover(if is_demo {
                                    "The bike engines and race sounds from the demo, with either graphics. The demo only has the 250s' engine, so every bike, the Free Pack's too, sounds like the demo's 250."
                                } else {
                                    "The bike engines and race sounds from your MM2 files, with either graphics."
                                }),
                                look::Choice::new(false, "Free Pack")
                                    .icon(icon::ICON_FOREST)
                                    .hover("The Free Pack's own recordings of real bikes and race sounds, with either graphics."),
                            ],
                        )
                    });
                    pick_sounds = r.inner;
                    ui.end_row();
                }
                // The look: the original, or the enhanced one (off unless
                // picked), right beside the rest.
                ui.label(look::weak("Look"));
                ui.horizontal_wrapped(|ui| {
                    ui.add_enabled_ui(!busy_now, |ui| {
                        let mut t = s.clone();
                        if look_switch(ui, &mut t) {
                            pick_look = Some(t);
                        }
                    });
                    if s.enhanced {
                        to_graphics = ui
                            .small_button("More")
                            .on_hover_text("The Graphics page: the quality for your computer, the colour look and every effect on its own.")
                            .clicked();
                    }
                });
                ui.end_row();
            });
            ui.add_space(8.0);
            ui.horizontal(|ui| {
                let ready = !busy && self.running.is_none();
                let label = if self.running.is_some() { "Running…".to_string() } else { look::with(icon::ICON_PLAY_CIRCLE, "PLAY") };
                go = ui
                    .allocate_ui(egui::vec2(260.0, 54.0), |ui| look::big_button(ui, &label, 54.0, ready))
                    .inner
                    .on_hover_text(if self.settings.free_graphics {
                        "Starts the free version, with the settings on these pages."
                    } else {
                        "Starts the game with your Motocross Madness 2 files, with the settings on these pages."
                    })
                    .clicked();
                ui.add_space(8.0);
                change = ui
                    .add_enabled(!busy && self.running.is_none(), egui::Button::new(look::with(icon::ICON_TUNE, "Change")).min_size(egui::vec2(110.0, 54.0)))
                    .on_hover_text("Pick another way to play: your own MM2 files, the free MM2 demo, the free version, or add MM1. Nothing on this computer is deleted.")
                    .clicked();
            });
        });
        let mut changed = false;
        if let Some(l) = pick_look {
            self.settings = l;
            changed = true;
        }
        if to_graphics {
            self.page = Page::Graphics;
        }
        if let Some(f) = pick_free.filter(|f| *f != free) {
            self.settings.free_graphics = f;
            changed = true;
        }
        if let Some(n) = pick_menus.filter(|n| *n != menus_new) {
            self.settings.new_menus = n;
            changed = true;
        }
        if let Some(mm2) = pick_sounds.filter(|m| *m != mm2_sounds) {
            self.settings.sounds = Some(mm2);
            changed = true;
        }
        if changed {
            let _ = self.settings.save();
            self.saved = self.settings.clone();
        }
        if go {
            let ctx = ui.ctx().clone();
            self.start(&ctx);
        }
        if change {
            self.choosing = true;
        }
    }

    /// Recommended: the original game, from the player's own copy, or
    /// Microsoft's free demo.
    fn mm2_card(&mut self, ui: &mut egui::Ui, busy: bool) {
        use look::icon;
        let game = self.settings.game.clone();
        let is_demo = game.as_deref().is_some_and(mm2_settings::is_demo);
        let mut use_it = false;
        look::card(ui, icon::ICON_DISC_FULL, "Play Motocross Madness 2", |ui| {
            look::tag(ui, "Recommended");
            look::note(ui, "The original game.", "The original game: its own bikes, tracks, menus and sound.");
            if let Some(g) = &game {
                ui.add_space(4.0);
                ui.horizontal_wrapped(|ui| {
                    look::status(ui, true, &if is_demo { "The free demo is ready".to_string() } else { format!("Ready: {}", g.display()) });
                    if (self.settings.free_graphics || self.choosing) && !busy {
                        use_it = ui
                            .button(look::with(icon::ICON_PLAY_CIRCLE, if is_demo { "Play the demo" } else { "Play with it" }))
                            .on_hover_text("Plays with these Motocross Madness 2 files, as they are set up here.")
                            .clicked();
                    }
                });
            }
            ui.add_space(8.0);
            let gap = 12.0;
            let w = ((ui.available_width() - gap) / 2.0).max(220.0);
            ui.horizontal_top(|ui| {
                ui.spacing_mut().item_spacing.x = gap;
                look::way(
                    ui,
                    icon::ICON_DRIVE_FOLDER_UPLOAD,
                    "I have the game",
                    "Your CD, CD image, zip or install folder.",
                    w,
                    |ui| {
                        ui.add_enabled_ui(!busy, |ui| {
                            if ui
                                .button(look::with(icon::ICON_DISC_FULL, "CD image or zip…"))
                                .on_hover_text("Your game CD's image (.iso, .bin/.cue, .img, .mdf/.mds or .nrg), or a .zip of the game folder or of a CD image. It's copied next to your settings.")
                                .clicked()
                            {
                                if let Some(f) = rfd::FileDialog::new()
                                    .set_title("Your Motocross Madness 2 CD image or zip")
                                    .add_filter("CD image or zip", &["iso", "bin", "cue", "img", "mdf", "mds", "nrg", "zip", "exe"])
                                    .add_filter("All files", &["*"])
                                    .pick_file()
                                {
                                    self.pick(f);
                                }
                            }
                            if ui
                                .button(look::with(icon::ICON_DRIVE_FOLDER_UPLOAD, "Folder…"))
                                .on_hover_text("OpenMCM2 doesn't include the game: it uses your own copy. The folder Motocross Madness 2 is installed in (the one with the UI, RES and TERAFORM folders in it), or the CD itself. An install is used where it is; a CD is copied.")
                                .clicked()
                            {
                                if let Some(d) = rfd::FileDialog::new().set_title("Your Motocross Madness 2 CD or install folder").pick_folder() {
                                    self.pick(d);
                                }
                            }
                        });
                    },
                );
                // No copy of the game: Microsoft's free demo, which never
                // replaces a real copy set up here.
                let no_game = game.as_deref().is_none_or(mm2_settings::is_demo);
                look::way(
                    ui,
                    icon::ICON_DOWNLOAD,
                    "No copy? Try the demo",
                    "Microsoft's free demo.",
                    w,
                    |ui| {
                        let can = no_game && !busy && !is_demo;
                        if ui
                            .add_enabled(can, egui::Button::new(look::with(icon::ICON_DOWNLOAD, "Get the demo (43 MB)")))
                            .on_hover_text(
                                "Downloads Microsoft's free Motocross Madness 2 demo from 2000 from the Internet Archive, checks it, and plays it with the original graphics: the Voodoo Basin national track and the Donner Pass stunt quarry. The Free Pack fills in everything else, so every event, the Pro Circuit and multiplayer are open. Nothing of the demo comes with OpenMCM2 itself.",
                            )
                            .on_disabled_hover_text(if is_demo { "The demo is already here." } else { "Your own copy of the game is set up, so the demo isn't needed." })
                            .clicked()
                        {
                            self.note = None;
                            self.demo_download = Some(demo::install(None, settings::user_dir().join("GAME")));
                        }
                    },
                );
            });
            if let Some(p) = &self.import {
                let total = p.total.load(Ordering::Relaxed).max(1);
                let done = p.done.load(Ordering::Relaxed);
                ui.add_space(6.0);
                ui.horizontal(|ui| {
                    ui.add(egui::ProgressBar::new(done as f32 / total as f32).show_percentage().desired_width(ui.available_width() - 90.0));
                    if ui.button("Cancel").clicked() {
                        p.cancel.store(true, Ordering::Relaxed);
                    }
                });
                ui.label(look::weak(format!("Copying game data… {} of {} MB", done >> 20, total >> 20)));
            }
            if let Some(p) = &self.demo_download {
                let total = p.total.load(Ordering::Relaxed).max(1);
                let done = p.done.load(Ordering::Relaxed);
                ui.add_space(6.0);
                ui.horizontal(|ui| {
                    ui.add(egui::ProgressBar::new(done as f32 / total as f32).show_percentage().desired_width(ui.available_width() - 90.0));
                    if ui.button("Cancel").clicked() {
                        p.cancel.store(true, Ordering::Relaxed);
                    }
                });
                let stage = p.stage.lock().unwrap().clone();
                ui.label(look::weak(if total > 1 << 20 { format!("{stage} {} of {} MB", done >> 20, total >> 20) } else { stage }));
            }
        });
        if use_it {
            self.settings.free_graphics = false;
            self.choosing = false;
        }
    }

    /// The free version, smaller, under the MM2 card: the Free Pack.
    fn free_row(&mut self, ui: &mut egui::Ui, busy: bool) {
        use look::icon;
        let has_pack = self.settings.freepack.is_some();
        let open = self.show_free || self.pack_download.is_some() || self.pack_import.is_some();
        let mut pick = false;
        egui::Frame::new()
            .fill(look::SUNKEN)
            .stroke(egui::Stroke::new(1.0, look::LINE))
            .corner_radius(12)
            .inner_margin(14)
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.horizontal(|ui| {
                    ui.vertical(|ui| {
                        ui.set_max_width((ui.available_width() - 220.0).max(240.0));
                        ui.label(egui::RichText::new(look::with(icon::ICON_FOREST, "Or play the free version")).color(look::TEXT).family(look::bold_family()));
                        look::note(ui, "No MM2 files needed.", "All-new art and sound made for OpenMCM2, free for anyone. No MM2 files needed.");
                    });
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        let hover = "All-new art and sound made for OpenMCM2, free for anyone. Plays with the Free Pack instead of the original's files: new bikes, riders, ground, trees, stadium and engine sounds, all openly licensed. Every menu works as in the original; only what's in them changes.";
                        if has_pack {
                            pick = ui.add_enabled(!busy, egui::Button::new(look::with(icon::ICON_PLAY_CIRCLE, "Play the free version"))).on_hover_text(hover).clicked();
                        } else if !open {
                            self.show_free = ui.add_enabled(!busy, egui::Button::new("Get the free version")).on_hover_text(hover).clicked();
                        }
                    });
                });
                if open || has_pack {
                    ui.add_space(6.0);
                    self.freepack_body(ui, busy);
                }
            });
        ui.add_space(12.0);
        if pick {
            self.settings.free_graphics = true;
            self.choosing = false;
        }
    }

    /// The Course Builder, and the tracks players made.
    fn make_card(&mut self, ui: &mut egui::Ui, busy: bool) {
        use look::icon;
        let mut tracks = false;
        look::card(ui, icon::ICON_EDIT_ROAD, "Course Builder", |ui| {
            look::note(ui, "Make your own track and ride it.", "Make your own track and ride it. It works with either graphics, and it's on the game's main menu too (the shovel on the chain).");
            ui.add_space(4.0);
            ui.horizontal_wrapped(|ui| {
                let can = self.can_play() && !busy && self.running.is_none();
                if ui
                    .add_enabled(can, egui::Button::new(look::with(icon::ICON_CONSTRUCTION, "Open")))
                    .on_hover_text("Starts the game straight in the Course Builder, with the way to play picked above. Draw the track's line, drop in jumps, shape and paint the ground, then press Ride it. Your tracks join the game's track lists.")
                    .clicked()
                {
                    let _ = self.settings.save();
                    self.saved = self.settings.clone();
                    let ctx = ui.ctx().clone();
                    self.play_with(&ctx, &["--course-builder"]);
                }
                tracks = ui
                    .button(look::with(icon::ICON_ROUTE, "Get more tracks"))
                    .on_hover_text("The Tracks page: the most raced tracks players have made, and thousands more from MDX Racing. They join the game's track lists.")
                    .clicked();
            });
        });
        if tracks {
            self.page = Page::Tracks;
        }
    }

    /// What the launcher downloaded here, with a way to remove each.
    fn kept_card(&mut self, ui: &mut egui::Ui, busy: bool) {
        let user = settings::user_dir();
        let demo = user.join("GAME");
        let pack = user.join("FreePack");
        let menus = user.join("NewMenus");
        let s = &self.settings;
        let mut kept = Vec::new();
        if s.game.as_deref() == Some(demo.as_path()) && mm2_settings::is_demo(&demo) {
            kept.push(Removable::Demo);
        }
        if s.freepack.as_deref() == Some(pack.as_path()) {
            kept.push(Removable::FreePack);
        }
        if s.menus_pack.as_deref() == Some(menus.as_path()) {
            kept.push(Removable::Menus);
        }
        if kept.is_empty() {
            return;
        }
        look::card(ui, look::icon::ICON_DELETE, "Downloads", |ui| {
            look::note(ui, "Your saves always stay.", "What OpenMCM2 downloaded for you. Your profiles, saves and own tracks elsewhere stay.");
            for what in kept {
                self.remove_row(ui, busy, what);
            }
        });
    }

    /// The new look menus on their own, for the original graphics without
    /// the whole Free Pack: only the pack's menus part downloads.
    fn menus_card(&mut self, ui: &mut egui::Ui, busy: bool) {
        use look::icon;
        look::card(ui, icon::ICON_AUTO_AWESOME, "New look menus", |ui| {
            match &self.settings.menus_pack {
                Some(p) => look::status(ui, true, &format!("Ready: {}", p.display())),
                None => look::status(ui, false, "Not downloaded yet"),
            }
            let update = match &*self.menus_update.lock().unwrap() {
                Some(Ok(Some(u))) => Some((u.version.clone(), u.bytes)),
                _ => None,
            };
            if let Some((version, bytes)) = &update {
                look::status(ui, true, &format!("Newer menus are out ({version}): {} MB to download", (bytes >> 20).max(1)));
            }
            look::note(ui, "Just the menus, under 100 MB.", "Just the menus from the Free Pack: their art, layout, words and sounds, under 100 MB. Your bikes, tracks and sounds stay the original game's. You don't need the whole Free Pack for this.");
            if let Some(p) = &self.menus_download {
                let total = p.total.load(Ordering::Relaxed).max(1);
                let done = p.done.load(Ordering::Relaxed);
                ui.horizontal(|ui| {
                    ui.add(egui::ProgressBar::new(done as f32 / total as f32).show_percentage().desired_width(ui.available_width() - 90.0));
                    if ui.button("Cancel").clicked() {
                        p.cancel.store(true, Ordering::Relaxed);
                    }
                });
                let stage = p.stage.lock().unwrap().clone();
                ui.label(look::weak(format!("{stage} {} of {} MB", done >> 20, total >> 20)));
            }
            ui.add_space(2.0);
            let dir = settings::user_dir().join("NewMenus");
            ui.add_enabled_ui(!busy && self.running.is_none(), |ui| {
                let label = match (&self.settings.menus_pack, &update) {
                    (None, _) => "Download the new look menus",
                    (Some(_), Some(_)) => "Update the new look menus",
                    (Some(_), None) => "Check for newer menus",
                };
                if ui
                    .add(egui::Button::new(egui::RichText::new(look::with(icon::ICON_DOWNLOAD, label)).color(look::ON_ACCENT)).fill(look::ACCENT))
                    .on_hover_text("Downloads only the menus' part of the Free Pack from the OpenMCM2 releases on GitHub into your OpenMCM2 folder, checking every file. Next time, only what changed comes down.")
                    .clicked()
                {
                    self.note = None;
                    self.menus_download = Some(freepack::install_menus(dir.clone()));
                }
            });
            if self.settings.menus_pack.as_deref() == Some(dir.as_path()) {
                self.remove_row(ui, busy, Removable::Menus);
            }
        });
    }

    /// Setting up the Free Pack: downloaded, its zip, or its folder.
    fn freepack_body(&mut self, ui: &mut egui::Ui, busy: bool) {
        use look::icon;
        {
            match &self.settings.freepack {
                Some(p) => look::status(ui, true, &format!("Ready: {}", p.display())),
                None => look::status(ui, false, "Not added yet"),
            }
            let update = match &*self.pack_update.lock().unwrap() {
                Some(Ok(Some(u))) => Some((u.version.clone(), u.bytes)),
                _ => None,
            };
            if let Some((version, bytes)) = &update {
                look::status(ui, true, &format!("A newer Free Pack is out ({version}): {} MB to download", (bytes >> 20).max(1)));
            }
            look::note(ui, "A separate download. Switch back any time.", "The Free Pack is a separate download, so OpenMCM2 itself stays small. Updates only download the parts that changed. Your Motocross Madness 2 files stay set up, so you can switch back any time.");
            if let Some(p) = &self.pack_download {
                let total = p.total.load(Ordering::Relaxed).max(1);
                let done = p.done.load(Ordering::Relaxed);
                ui.horizontal(|ui| {
                    ui.add(egui::ProgressBar::new(done as f32 / total as f32).show_percentage().desired_width(ui.available_width() - 90.0));
                    if ui.button("Cancel").clicked() {
                        p.cancel.store(true, Ordering::Relaxed);
                    }
                });
                let stage = p.stage.lock().unwrap().clone();
                ui.label(look::weak(format!("{stage} {} of {} MB", done >> 20, total >> 20)));
            }
            if let Some(p) = &self.pack_import {
                let total = p.total.load(Ordering::Relaxed).max(1);
                let done = p.done.load(Ordering::Relaxed);
                ui.horizontal(|ui| {
                    ui.add(egui::ProgressBar::new(done as f32 / total as f32).show_percentage().desired_width(ui.available_width() - 90.0));
                    if ui.button("Cancel").clicked() {
                        p.cancel.store(true, Ordering::Relaxed);
                    }
                });
                ui.label(look::weak(format!("Unpacking the Free Pack… {} of {} MB", done >> 20, total >> 20)));
            }
            ui.add_space(2.0);
            // Downloaded here before (with its list), or not set up yet:
            // the download brings it up to date. A folder picked elsewhere
            // is left alone.
            let here = settings::user_dir().join("FreePack");
            let target = match &self.settings.freepack {
                Some(d) if freepack::local(d).is_some() => Some(d.clone()),
                Some(_) => None,
                None => Some(here.clone()),
            };
            ui.horizontal_wrapped(|ui| {
                ui.add_enabled_ui(!busy && self.running.is_none(), |ui| {
                    let label = match (&self.settings.freepack, &update) {
                        (None, _) => "Download the Free Pack",
                        (Some(_), Some(_)) => "Update the Free Pack",
                        (Some(_), None) => "Check for a newer Free Pack",
                    };
                    if let Some(dir) = target.clone() {
                        if ui
                            .add(egui::Button::new(egui::RichText::new(look::with(icon::ICON_DOWNLOAD, label)).color(look::ON_ACCENT)).fill(look::ACCENT))
                            .on_hover_text("Downloads the Free Pack from the OpenMCM2 releases on GitHub into your OpenMCM2 folder, checking every file. Next time, only the parts that changed come down.")
                            .clicked()
                        {
                            self.note = None;
                            self.pack_download = Some(freepack::install(dir));
                        }
                    }
                    if ui
                        .button(look::with(icon::ICON_FOLDER_ZIP, "Zip…"))
                        .on_hover_text("A Free Pack zip you already have. It's unpacked next to your settings, and the zip can go after.")
                        .clicked()
                    {
                        if let Some(f) = rfd::FileDialog::new().set_title("The Free Pack zip").add_filter("Zip", &["zip"]).pick_file() {
                            self.note = None;
                            self.pack_import = Some(game::import_pack(f, here.clone()));
                        }
                    }
                    if ui
                        .button(look::with(icon::ICON_DRIVE_FOLDER_UPLOAD, "Folder…"))
                        .on_hover_text("A Free Pack you've already unpacked: the folder with stockmap.toml in it. It's used where it is.")
                        .clicked()
                    {
                        if let Some(d) = rfd::FileDialog::new().set_title("The Free Pack folder").pick_folder() {
                            self.note = None;
                            self.pack_import = Some(game::import_pack(d, here.clone()));
                        }
                    }
                });
            });
        }
    }


    /// The starter set of player-made tracks, suggested on the Play page
    /// to players without the full game (the demo, or the Free Pack
    /// alone) until they have it, or say no thanks.
    fn starter_card(&mut self, ui: &mut egui::Ui, busy: bool) {
        let game = self.settings.game.as_deref();
        let is_demo = game.is_some_and(mm2_settings::is_demo);
        if (game.is_some() && !is_demo) || !self.can_play() || busy || starter_declined() {
            return;
        }
        let homes: Vec<std::path::PathBuf> = [self.settings.game.clone(), self.settings.freepack.clone()].into_iter().flatten().collect();
        let Some(home) = homes.first().cloned() else { return };
        let t = &mut self.tracks;
        t.homes = homes;
        if t.popular.is_none() && t.popular_fetch.is_none() && t.popular_error.is_none() {
            t.fetch_popular();
        }
        // Nothing to say until the list is in (or when it can't be had).
        let Some(list) = &t.popular else { return };
        let starter: Vec<tracks::Track> = list.iter().filter(|x| x.starter).cloned().collect();
        let missing: Vec<tracks::Track> = starter.iter().filter(|x| !t.added.has(&home, &x.url)).cloned().collect();
        let working = t.queued > 0;
        if starter.is_empty() || (missing.is_empty() && !working) {
            return;
        }
        let mut no = false;
        look::card(ui, look::icon::ICON_ROUTE, "Want more tracks?", |ui| {
            let ours = if is_demo { "The demo has two tracks of its own." } else { "Without the original game there are only a few tracks to ride." };
            look::note(
                ui,
                &format!("{} top player-made tracks.", starter.len()),
                &format!("{ours} Players have made thousands more. The starter set is {} of the most raced: a National, five Supercross tracks, three Baja maps and an Enduro map.", starter.len()),
            );
            ui.add_space(4.0);
            ui.horizontal(|ui| {
                if working {
                    let left = t.queue.len() + t.jobs.len();
                    let done = t.queued.saturating_sub(left);
                    ui.add(egui::ProgressBar::new(done as f32 / t.queued.max(1) as f32).desired_width(180.0).text(format!("{done} of {}", t.queued)));
                    return;
                }
                let mb = (missing.iter().map(|x| x.size).sum::<u64>() >> 20).max(1);
                let label = if missing.len() == starter.len() { format!("Get the starter set ({mb} MB)") } else { format!("Get the other {} ({mb} MB)", missing.len()) };
                let b = egui::Button::new(egui::RichText::new(look::with(look::icon::ICON_DOWNLOAD, &label)).color(look::ON_ACCENT)).fill(look::ACCENT);
                if ui
                    .add(b)
                    .on_hover_text("Downloads the starter tracks from our copy (MDX Racing if that's down) and adds them to the track lists for their events, with either graphics. Each one belongs to the player who made it. Remove them any time on the Tracks page.")
                    .clicked()
                {
                    t.queued = missing.len();
                    t.queue.extend(missing.iter().cloned());
                }
                no = ui.button("No thanks").on_hover_text("Hides this. The starter set is still on the Tracks page.").clicked();
            });
        });
        if no {
            let _ = std::fs::create_dir_all(settings::user_dir());
            let _ = std::fs::write(settings::user_dir().join(STARTER_NO), "no thanks\n");
        }
    }

    /// A Remove button for something the launcher downloaded, asking once
    /// more before it goes.
    fn remove_row(&mut self, ui: &mut egui::Ui, busy: bool, what: Removable) {
        ui.add_space(2.0);
        if self.removing == Some(what) {
            ui.horizontal_wrapped(|ui| {
                ui.label(what.ask());
                if ui.button(look::with(look::icon::ICON_DELETE, "Yes, remove it")).clicked() {
                    self.removing = None;
                    self.remove(what);
                }
                if ui.button("Keep it").clicked() {
                    self.removing = None;
                }
            });
        } else if ui
            .add_enabled(!busy && self.running.is_none(), egui::Button::new(look::with(look::icon::ICON_DELETE, what.label())))
            .on_hover_text(what.about())
            .clicked()
        {
            self.removing = Some(what);
        }
    }

    /// Deletes `what` from the OpenMCM2 folder and forgets it.
    fn remove(&mut self, what: Removable) {
        let dir = settings::user_dir().join(what.folder());
        if let Err(e) = std::fs::remove_dir_all(&dir) {
            if dir.exists() {
                self.note = Some((format!("Couldn't remove {}: {e}", dir.display()), true));
                return;
            }
        }
        match what {
            Removable::FreePack => {
                self.settings.freepack = None;
                self.settings.free_graphics = false;
            }
            Removable::Menus => self.settings.menus_pack = None,
            Removable::Demo => self.settings.game = None,
        }
        let _ = self.settings.save();
        self.saved = self.settings.clone();
        self.tracks.added = tracks::Added::load();
        self.note = Some((what.done().into(), false));
    }

    /// The playtime tracker: the player's own, and everyone's.
    fn playtime_card(&mut self, ui: &mut egui::Ui) {
        use look::icon;
        use mm2_settings::playtime::{self, shown};
        let mine = playtime::read(&settings::user_dir(), playtime::FILE);
        look::card(ui, icon::ICON_SCHEDULE, "Playtime", |ui| {
            let get = |k: &str| mine.get(k).copied().unwrap_or(0);
            if get("total") == 0 {
                ui.label(look::weak("Nothing yet."));
            } else {
                ui.label(format!(
                    "{} played, {} of it racing in {} race{}.",
                    shown(get("total")),
                    shown(get("races")),
                    get("count"),
                    if get("count") == 1 { "" } else { "s" }
                ));
                // The most played of each kind.
                let top = |prefix: &str, name: &dyn Fn(&str) -> String| -> String {
                    let mut list: Vec<(&String, &u64)> = mine.iter().filter(|(k, _)| k.starts_with(prefix)).collect();
                    list.sort_by(|a, b| b.1.cmp(a.1));
                    list.iter().take(3).map(|(k, v)| format!("{} {}", name(&k[prefix.len()..]), shown(**v))).collect::<Vec<_>>().join(", ")
                };
                let event = |k: &str| boards::event_name(k.parse().unwrap_or(99)).to_string();
                let track = |k: &str| k.to_string();
                let bike = |k: &str| format!("{k}cc");
                let kinds: [(&str, &str, &dyn Fn(&str) -> String); 3] = [("Events", "event:", &event), ("Tracks", "track:", &track), ("Bikes", "bike:", &bike)];
                egui::Grid::new("playtime").num_columns(2).show(ui, |ui| {
                    for (label, prefix, name) in kinds {
                        let text = top(prefix, name);
                        if !text.is_empty() {
                            ui.label(egui::RichText::new(label).family(look::bold_family()));
                            ui.label(text);
                            ui.end_row();
                        }
                    }
                });
            }
            if let Some(Ok(all)) = &self.boards.everyone {
                let get = |k: &str| all.get(k).copied().unwrap_or(0);
                if get("total") > 0 {
                    ui.label(look::weak(format!(
                        "Everyone: {} played by {} player{}, in {} races.",
                        shown(get("total")),
                        get("players"),
                        if get("players") == 1 { "" } else { "s" },
                        get("count")
                    )));
                }
            }
            let m = &mut self.settings.more;
            look::switch_tile(
                ui,
                &mut m.share_playtime,
                "Share my time (anonymous)",
                "Sends how long you play each event, track and bike class to the OpenMCM2 server, added to everyone's. No name or anything else that says who you are.",
                ui.available_width(),
            );
        });
    }

    /// The graphics as set, at a glance, and a way to change them.
    /// With `switch`, the Original / Enhanced / Enhanced+ choice too (when
    /// the Ready card, which has it, isn't showing).
    fn summary_card(&mut self, ui: &mut egui::Ui, switch: bool) {
        let mut picked: Option<Settings> = None;
        let s = &self.settings;
        let mut go = false;
        look::card(ui, look::icon::ICON_PALETTE, if switch { "Look" } else { "Graphics" }, |ui| {
            if switch {
                let mut t = s.clone();
                if look_switch(ui, &mut t) {
                    picked = Some(t);
                }
                ui.add_space(4.0);
            }
            let mut parts: Vec<String> = Vec::new();
            if s.enhanced && s.auto {
                parts.push(match auto_last() {
                    Some((q, _)) => format!("Auto preset (last: {q})"),
                    None => "Auto preset".into(),
                });
            } else if s.enhanced {
                let preset = preset_of(s);
                parts.push(preset.map_or("Custom preset".to_string(), |q| format!("{} preset", q.label())));
                let traced = UPGRADES.iter().zip(&s.upgrades).any(|(u, on)| u.0 == "raytracing" && *on);
                if traced && preset != Some(Quality::RayTraced) {
                    parts.push("Ray tracing".into());
                }
                if let Some(a) = ANTIALIASING.iter().find(|a| a.0 == s.antialiasing) {
                    parts.push(if a.0 == "taa" { "TAA".into() } else { a.1.to_string() });
                }
                parts.push(if s.resolution == "auto" { "Auto resolution".into() } else { format!("{} resolution", s.resolution) });
            } else {
                parts.push("Original".into());
            }
            ui.horizontal_wrapped(|ui| {
                for p in &parts {
                    look::chip(ui, p);
                }
            });
            ui.add_space(4.0);
            go = ui
                .button(look::with(look::icon::ICON_TUNE, "Graphics…"))
                .on_hover_text("The Graphics page: the look, the quality for your computer, the colour look and every effect on its own.")
                .clicked();
        });
        if let Some(l) = picked {
            self.settings = l;
            let _ = self.settings.save();
            self.saved = self.settings.clone();
        }
        if go {
            self.page = Page::Graphics;
        }
    }

    /// How the game starts: full screen (at the screen's own resolution or
    /// one picked) or a window of a picked shape and size. The game's
    /// Options, Graphics, Display Resolution changes the same settings.
    fn display_card(&mut self, ui: &mut egui::Ui) {
        use look::Choice;
        // The screen the launcher is on, in points (as windows are sized)
        // and in pixels (as the screen's resolutions are).
        let (points, pixels) = ui.ctx().input(|i| {
            let v = i.viewport();
            let round = |m: egui::Vec2| (m.x.round() as u32, m.y.round() as u32);
            (v.monitor_size.map(round), v.monitor_size.map(|m| round(m * v.native_pixels_per_point.unwrap_or(1.0))))
        });
        let s = &mut self.settings;
        look::card(ui, look::icon::ICON_MONITOR, "Display", |ui| {
            let modes = [
                Choice::new(true, "Full screen").icon(look::icon::ICON_FULLSCREEN).hover(
                    "The game fills the whole screen. Recommended: the smoothest picture.",
                ),
                Choice::new(false, "In a window").icon(look::icon::ICON_WEB_ASSET).hover(
                    "The game in a window of the size picked below, with the rest of the screen showing round it.",
                ),
            ];
            if let Some(full) = look::segmented(ui, s.fullscreen, &modes) {
                s.fullscreen = full;
            }
            ui.add_space(6.0);
            if s.fullscreen {
                let named = look::label(
                    ui,
                    "Resolution",
                    "How many pixels the full screen has. Your screen's own is the sharpest and switches fastest; a lower one can run faster on an older computer.",
                );
                let note = match (s.screen, pixels) {
                    ((0, 0), Some(m)) if m.0 * 5 > m.1 * 12 => {
                        "Super ultrawide: the race is drawn 21:9 in the middle, with black bars at the sides.".to_string()
                    }
                    ((0, 0), Some(m)) => format!("{}: {}", SHAPES[shape_of(m)].0, SHAPES[shape_of(m)].1),
                    ((0, 0), None) => "The screen as it is.".into(),
                    (z, _) => format!(
                        "The screen switches to {} × {} while you play, and back after. If it can't show that, the game uses the screen's own.",
                        z.0, z.1
                    ),
                };
                // The sizes the screen is big enough for, by shape.
                let own = match pixels {
                    Some(m) => format!("Your screen's own ({})", size_text(m)),
                    None => "Your screen's own".into(),
                };
                let shown = if s.screen == (0, 0) { own.clone() } else { size_text(s.screen) };
                egui::ComboBox::from_id_salt("screen")
                    .selected_text(shown)
                    .width(300.0)
                    .show_ui(ui, |ui| {
                        ui.selectable_value(&mut s.screen, (0, 0), own)
                            .on_hover_text("The screen stays as it is, and the game draws at its full sharpness.");
                        for (name, about, sizes) in SHAPES.iter() {
                            let sizes: Vec<_> = sizes.iter().filter(|z| pixels.is_none_or(|m| z.0 <= m.0 && z.1 <= m.1) && Some((z.0, z.1)) != pixels).collect();
                            if sizes.is_empty() {
                                continue;
                            }
                            ui.label(look::weak(*name));
                            for z in sizes {
                                ui.selectable_value(&mut s.screen, (z.0, z.1), size_text((z.0, z.1)))
                                    .on_hover_text(format!("{about} The screen switches to {} × {} while you play, if it can.", z.0, z.1));
                            }
                        }
                    })
                    .response
                    .labelled_by(named)
                    .on_hover_text(note);
            } else {
                // A window as big as the screen is full screen done worse:
                // a size that doesn't fit gives way to the biggest that does.
                if !fits(s.window, points) {
                    s.window = fitting(SHAPES[shape_of(s.window)].2, points)
                        .or_else(|| SHAPES.iter().rev().find_map(|z| fitting(z.2, points)))
                        .unwrap_or(settings::DEFAULT_WINDOW);
                }
                let shape = shape_of(s.window);
                look::label(ui, "Shape", "The window's shape. The race shows more to the sides on a wider one.");
                let shapes: Vec<_> = SHAPES
                    .iter()
                    .enumerate()
                    .map(|(k, (name, about, sizes))| {
                        let hover = match fitting(sizes, points) {
                            Some(_) => format!("{name}: {about}"),
                            None => format!("{name}: {about} Too big for a window on your screen: use Full screen."),
                        };
                        // Five shapes in a row: the ratio alone, the name on hover.
                        Choice::new(k, name.split(' ').next().unwrap_or(name)).hover(hover)
                    })
                    .collect();
                if let Some(k) = look::segmented(ui, shape, &shapes) {
                    if let (true, Some(size)) = (k != shape, fitting(SHAPES[k].2, points)) {
                        s.window = size;
                    }
                }
                ui.add_space(6.0);
                let named = look::label(ui, "Size", "The window's size inside, without its title bar.");
                egui::ComboBox::from_id_salt("size")
                    .selected_text(size_text(s.window))
                    .width(300.0)
                    .show_ui(ui, |ui| {
                        for &(w, h, _) in SHAPES[shape].2.iter().filter(|z| fits((z.0, z.1), points)) {
                            ui.selectable_value(&mut s.window, (w, h), size_text((w, h)))
                                .on_hover_text(format!("A window {w} wide and {h} high."));
                        }
                    })
                    .response
                    .labelled_by(named)
                    .on_hover_text(if points != pixels {
                        "Only the sizes that fit on your screen with room for the title bar. Sizes are in your screen's points, as your system counts them; the game still draws at full sharpness."
                    } else {
                        "Only the sizes that fit on your screen with room for the title bar."
                    });
            }
            ui.add_space(4.0);
            look::note(ui, "Alt+Enter switches while playing.", "Alt+Enter switches between full screen and a window while playing. The game's Options, Graphics, Display Resolution changes these too.");
        });
    }

    // ---- Extras ----

    /// The extras the original game didn't have, all off unless turned
    /// on. Most of them come from Daniel's fork (github.com/dwolp/MCM2).
    fn extras_page(&mut self, ui: &mut egui::Ui) {
        use look::icon;
        look::page_title(
            ui,
            "Extras",
            "New things, all off to start. Point at any for more.",
        );
        let s = &mut self.settings;
        let original = s.is_original();
        if ui
            .add_enabled(!original, egui::Button::new(look::with(icon::ICON_HISTORY, "Back to the original")))
            .on_hover_text("Turns every extra here off, and the difficulty table back to the game's.")
            .clicked()
        {
            s.original();
        }
        ui.add_space(6.0);
        let tile = |ui: &mut egui::Ui, on: &mut bool, name: &str, about: &str| {
            let w = ui.available_width();
            look::switch_tile(ui, on, name, about, w);
        };
        let slider = |ui: &mut egui::Ui, name: &str, about: &str, value: &mut u32, range: std::ops::RangeInclusive<u32>, step: f64, suffix: &str| {
            ui.horizontal(|ui| {
                look::row_name(ui, name);
                // A value of 0 that means none, or the original game's, says so.
                let off = match name {
                    "Frame cap" => Some("Off"),
                    "Riders on the gate" => Some("Original"),
                    _ => None,
                };
                let mut slider = egui::Slider::new(value, range).step_by(step);
                slider = match off {
                    Some(off) => {
                        let suffix = suffix.to_string();
                        slider
                            .custom_formatter(move |v, _| if v == 0.0 { off.to_string() } else { format!("{v:.0}{suffix}") })
                            .custom_parser(move |t| t.trim().trim_end_matches(|c: char| !c.is_ascii_digit()).parse().ok().or((t.trim() == off).then_some(0.0)))
                    }
                    None => slider.suffix(suffix),
                };
                ui.add(slider).on_hover_text(about);
                look::info(ui, about);
            });
        };
        look::card(ui, icon::ICON_SPORTS_MOTORSPORTS, "Riding", |ui| {
            tile(ui, &mut s.quick_get_up, "Quick get-up", "After a crash, G or a pad's Back puts you straight back on the bike. Not in network races. Laps don't go on the leaderboards while it's on.");
            tile(ui, &mut s.forgiving_landings, "Forgiving landings", "Fewer crashes from landing a little crooked. The original game is strict. Laps don't go on the leaderboards while it's on.");
            slider(ui, "Air steering", "How much steering in the air bends your flight. 0% is the original game. Laps go on the leaderboards only at 0%.", &mut s.air_steer, 0..=mm2_settings::AIR_MOST, 10.0, "%");
            slider(ui, "Air braking", "How much braking in the air shortens your flight. 0% is the original game. Laps go on the leaderboards only at 0%.", &mut s.air_brake, 0..=mm2_settings::AIR_MOST, 10.0, "%");
            tile(ui, &mut s.clean_starts, "Cleaner starts", "The computer riders keep their order across the gate off the start, so fewer pile into each other.");
            tile(ui, &mut s.more.spawn_markers, "Practice spawn markers", "In Practice, M drops a marker where you stand, 1 to 9 puts you back on that marker, J on the next one, and Shift+M takes away the nearest. Each track keeps its own, and you can share them below. A session you jump in sends no laps to the leaderboards. Off is the original game.");
            tile(ui, &mut s.more.split_screen, "Split screen", "Off unless you turn it on. Single races (not network races or replays) are shared out on one screen: the keyboard and each game pad plugged in gets a rider of its own, up to four, taking the place of computer riders. With as many pads as players, the first player has the keyboard too. Each player rides with the first profile's bike and controls. Split screen races use the original look (no enhanced graphics), and their laps don't go on the leaderboards.");
            tile(ui, &mut s.more.more_binds, "More control bindings", "Off unless you turn it on. The Controls page gets a second binding for each action, any key, button, stick direction or trigger works for any action, and the race keys (Change View, Helmet Cam, Quick Get-Up, Restart and the rest) can be changed. Off is the original game's Controls page and keys.");
            tile(ui, &mut s.one_lap, "One-lap races", "National and Supercross races can be 1 lap long (the original starts at 2). A 1-lap race sends no leaderboard lap, as laps count from lap 2.");
            look::note(ui, "Difficulty: in the game's Tweaks.", "The difficulty table is in the game: Options, Tweaks..., Difficulty... Most extras here are also in the game: Options, then Tweaks... at the bottom.");
        });
        self.physics_card(ui);
        let s = &mut self.settings;
        look::card(ui, icon::ICON_SPEED, "Race display and camera", |ui| {
            tile(ui, &mut s.sharp_display, "Modernised HUD", "Crisp see-through race panel, radar and speedometer at your screen's resolution.");
            tile(ui, &mut s.kmh, "Speedometer in km/h", "The speed in kilometres an hour instead of miles an hour.");
            tile(ui, &mut s.lap_gap, "Live gap to your best lap", "Under the race panel: how far ahead or behind your best lap you are.");
            tile(ui, &mut s.centred_display, "Race display nearer the middle", "On screens wider than 16:9, the race display where it sits on a 16:9 screen.");
            tile(ui, &mut s.steady_camera, "Steadier camera", "The chase camera rises and dips with the bike more gently.");
            slider(ui, "Field of view", "How wide the riding cameras see. 85° is the original game's.", &mut s.fov, 60..=120, 1.0, "°");
        });
        look::card(ui, icon::ICON_SPORTS_ESPORTS, "Controllers, sound and screen", |ui| {
            tile(ui, &mut s.vibration, "Controller vibration", "The pad thumps on landings, knocks over bumps and jolts in crashes.");
            ui.add_enabled_ui(s.vibration, |ui| {
                slider(ui, "Vibration strength", "How strongly the pad shakes.", &mut s.vibration_strength, 0..=100, 1.0, "%");
            });
            slider(ui, "Stick dead zone", "How far a stick moves before it steers. 4% is the original game's.", &mut s.more.pad_dead_zone, 0..=50, 1.0, "%");
            slider(ui, "Stick sensitivity", "How far a stick steers for how far it is pushed. 100% is the original game's.", &mut s.more.pad_sensitivity, 25..=200, 5.0, "%");
            slider(ui, "Stick steering curve", "How gently a stick steers near the middle. 100% is the original game's: little steering for a small push and a lot near the edge, which can feel all-or-nothing on a short stick like a Steam Deck's. 0% steers in straight proportion.", &mut s.more.pad_curve, 0..=100, 5.0, "%");
            slider(ui, "Gyro steering", "Off (0°) unless you set it. On a pad with motion sensors (Steam Deck, Steam Controller, DualSense, DualShock 4, Switch Pro or Joy-Cons), tip the pad left or right like handlebars and the bike steers that way, on top of the stick. The number is how far you tip it for full lock: 20 to 30° is quick, 45° and more is gentle. Held flat or upright, near level always rides straight. On a Steam Deck or Steam Machine, leave Steam's own gyro setting for this game off, or the two steer together. Off, steering is the original game's.", &mut s.more.gyro_steer, 0..=90, 1.0, "°");
            slider(ui, "Stick smoothing", "Evens out a twitchy stick's steering. 0% is the original game's.", &mut s.more.pad_smoothing, 0..=90, 5.0, "%");
            tile(ui, &mut s.more.fresh_sounds, "Freshened engine sounds", "Off unless you turn it on. The bike engines from your own MM2 or demo files, given a little more life as they load: a fuller tone, a touch more bite and loops with no clicks. Nothing is downloaded; the Free Pack keeps its own recordings. Off, the engines sound exactly as in the original.");
            tile(ui, &mut s.more.whistle, "Out-of-bounds whistle", "On unless you turn it off. On the free tracks, a cartoon slide whistle goes up as you ride off the edge of the world and get thrown back in, and comes down as you fall. Off, that throw is silent as in the original.");
            tile(ui, &mut s.mute_in_background, "Mute in the background", "The game goes quiet while its window isn't the one in front.");
            intro_video(ui, &mut s.more.intro_video);
            tile(ui, &mut s.more.photo_mode, "Photo mode", "In a race, press F (or click both sticks on a pad) to freeze it and hide the race display. Fly the camera with WASD, Q/E for down and up and Shift for faster, look round with the arrow keys or by holding the right mouse button (on a pad, the left stick flies, the right stick looks, the triggers go down and up). Enter or the pad's A saves a picture to the Screenshots folder beside your saves. F again, Escape or the pad's B carries on the race. Not in network races, where the race can't wait.");
            tile(ui, &mut s.more.replay_editor, "Replay editor", "In a replay, extra keys on top of the original VCR player. Tab goes from the race camera to a free camera, film cameras, a TV director and a camera path. Free camera: WASD to fly, Q/E down and up, Shift faster, arrow keys or the right mouse button to look; it starts and stops smoothly. Z and X (or the mouse wheel) zoom, N and M tilt, B puts both back. Film cameras, like trailer mode's: C goes round chase, trackside, alongside, in front, round the rider, helicopter, by the wheel and the pack. TV director: cameras by the track and round the rider, cut by themselves, with a trackside camera set up for each big jump and crash. Comma and full stop slow the replay down to 1/2, 1/4, 1/8 or 1/20 speed and back, easing in and out. I and O mark the start and end of a moment, and L loops it. K keeps the camera as it is (zoom, tilt and speed too) as a camera key; with two or more keys the camera path glides between them, speeding up and slowing down between the keys' speeds. Keys and marks are kept beside a saved replay for next time. Backspace takes away the nearest key, T keeps the free camera aimed at the rider. R records a clip as a movie (30 frames a second, no sound) to the Clips folder beside your saves: from In to Out if both are marked, otherwise until R again. H hides the player and the editor's line for a clean picture. On a pad: X changes the camera, Y adds a key, the D-pad's left and right change the speed, A pauses, Back records, and the sticks and triggers fly the free camera. Off, replays are exactly the original's.");
            tile(ui, &mut s.screenshot_key, "Screenshot key (Ctrl+P)", "Ctrl+P in a race saves a picture to the Screenshots folder beside your saves.");
            tile(ui, &mut s.vsync, "VSync", "A picture each time the screen refreshes, with no tearing.");
            tile(ui, &mut s.show_fps, "Show frame rate", "The frames a second at the bottom left (F2 too).");
            slider(ui, "Frame cap", "The most pictures a second, to keep a laptop cool. Off is no cap.", &mut s.more.fps_cap, 0..=240, 10.0, " fps");
            tile(ui, &mut s.more.fxaa, "Smoother edges", "Smooths stair-stepped edges after the race is drawn, in either look: the outlines of banners, bushes, tree leaves and fences, which Anti-aliasing (MSAA) does not reach. The change is small, so look at a banner edge with it off and on.");
            slider(ui, "Sharpening", "Makes the race picture crisper, in either look: the grain in the dirt and grass, banners and bikes stand out more. 0% is the original game's picture; 30 to 50% is a gentle lift, 100% is strong.", &mut s.more.sharpen, 0..=100, 5.0, "%");
        });
        look::card(ui, icon::ICON_TWO_WHEELER, "Tracks, bikes and riders", |ui| {
            tile(ui, &mut s.more.all_gear, "All gear in every event", "The bikes and outfits the Pro Circuit gives out, in single races too.");
            tile(ui, &mut s.more.cut_content, "Cut content", "Things the original's files hold but the game never shows. Two bikes it never lists: a KTM 520EXC in its own black and white flame graphics, and a Yamaha YZ400F (the YZ426F's paint as it was for the older 400). A rider suit no list names (yellow and blue with a red skull and crossbones). And the replay player's full controls (fast forward, rewind, frame by frame and dragging the time bar), which the original hides unless a secret registry setting is on. Also the original's hidden developer keys: Ctrl+F freezes the race and holds the camera (Ctrl+Q then moves the point it looks at with the number pad, E steps one frame), and holding ` (the key left of 1) and pressing D shows the developer overlay's pages (frame times, then the bike's place, heading and time to 60 mph), off after the last. Off, replays have only the original's play, pause, camera and rider buttons, as in MM2 (the Replay editor brings the full controls back too). Uses your own MM2 files.");
            tile(ui, &mut s.more.track_filter, "Track filter", "All tracks, the base game's or only the ones you added, on the event page.");
            tile(ui, &mut s.more.dakar, "Dakar mode", "A desert rally stage with the original's riding: about 11 km over fast tracks, a dry riverbed, rocks, camel grass, dunes and a village with a speed limit. A roadbook on the screen shows the way. Missed waypoints and speeding add time. It is at the end of the Baja track list, in single races and Practice. Off is the original game.");
            tile(ui, &mut s.more.big_head, "Big Head", "Every rider's head (and helmet) grows to over twice its size, like the big-head cheats of old games. Only the look changes, not the riding. Off is the original game. Your laps still go on the leaderboards.");
            tile(ui, &mut s.more.drive_vehicles, "Drive the scenery", "In Practice and free roam, press V (or the pad's D-pad down) next to one of a track's cars, trucks or trains to get in and drive it, or press V anywhere to jump into the nearest plane, helicopter or blimp in the sky and fly it. Each one has its own springs, weight, power and grip. Each one sounds like what it is, and your bike goes quiet meanwhile. V again puts you back on your bike beside it. The Enduro tracks (Airfield, Farm, Open Pit, Ski Lodge, Trailer) have the most, and the free tracks get a car park by the start and planes, a helicopter, a blimp and a UFO out on open ground.");
            tile(ui, &mut s.more.free_tracks, "Our own free tracks", "The tracks we made for the Free Pack, in the single race and multiplayer track lists. Off, they only show for an event that has no other track, so add player-made tracks (the starter set on the Tracks page) to ride those instead. The Pro Circuit with the Free Pack and races hosted on one of them work either way.");
            tile(ui, &mut s.more.demo_tracks, "More demo tracks", "Only with the free MM2 demo. The demo has the full ground for just two tracks; for the others it keeps the route, the scenery and the menu pictures. This adds those 27 tracks to the event lists, rebuilt: the original's route and scenery on new ground with jumps of our own, so the hills and jumps are not the original's. Each one is built the first time you ride it, which takes a few seconds (longer in a browser). Their names end in (Rebuilt). The Stunt Quarry and Tag arenas have no route in the demo and aren't included.");
            slider(ui, "Riders on the gate", "Up to 30 riders in a single race. All the way left is the original game's count.", &mut s.more.riders, 0..=mm2_settings::RIDERS_MOST, 1.0, "");
            look::note(ui, "Track art: RES/ADDONS.", "Extra art for added tracks goes in the game's RES/ADDONS folder; it never replaces the game's own.");
        });
        self.ai_riders_card(ui);
        self.codes_card(ui);
        self.builder_card(ui);
        self.leaderboard_card(ui);
        self.network_card(ui);
        look::note(ui, "Many of these thanks to Daniel (dwolp).", "Thanks to Daniel (github.com/dwolp) for many of these, the new launcher, the ray tracing and night races, and the fixes that came with them.");
    }

    /// The Physics Studio: the player's bike with changed physics, set by
    /// knobs or a preset and passed round as a share code.
    fn physics_card(&mut self, ui: &mut egui::Ui) {
        use look::icon;
        use mm2_settings::physics::{Setup, KNOBS, PRESETS};
        let m = &mut self.settings.more;
        look::card(ui, icon::ICON_TUNE, "Physics Studio", |ui| {
            let w = ui.available_width();
            look::switch_tile(ui, &mut m.physics_studio, "Physics Studio", "Change your bike's physics: gravity, power, grip and more. Only your bike, and never in online races. While anything is changed, laps and records don't count and the race shows \"Physics modified\". Off, or every knob at 100%, is the original game.", w);
            ui.add_enabled_ui(m.physics_studio, |ui| {
                ui.horizontal(|ui| {
                    let named = ui.label(egui::RichText::new("Preset").family(look::bold_family())).id;
                    let now = m.physics.preset().map_or("Custom", |p| p.name);
                    egui::ComboBox::from_id_salt("physics_preset")
                        .selected_text(now)
                        .show_ui(ui, |ui| {
                            for p in &PRESETS {
                                if ui.selectable_label(m.physics == p.setup, p.name).on_hover_text(p.about).clicked() {
                                    m.physics = p.setup;
                                }
                            }
                        })
                        .response
                        .labelled_by(named);
                    look::info(ui, "Ready-made setups. Change any knob below after picking one.");
                });
                for (k, v) in KNOBS.iter().zip(m.physics.0.iter_mut()) {
                    ui.horizontal(|ui| {
                        look::row_name(ui, k.label);
                        let about = format!("{} 100% is the original game.", k.about);
                        ui.add(egui::Slider::new(v, k.min..=k.max).step_by(mm2_settings::physics::STEP as f64).suffix("%")).on_hover_text(&about);
                        look::info(ui, &about);
                    });
                }
                ui.horizontal(|ui| {
                    let code = m.physics.code();
                    ui.label(egui::RichText::new("Share code").family(look::bold_family()));
                    ui.monospace(&code);
                    if ui.button(look::with(icon::ICON_FILE_COPY, "Copy")).on_hover_text("Copies this setup's code, to paste in a chat.").clicked() {
                        ui.ctx().copy_text(code);
                    }
                });
                ui.horizontal(|ui| {
                    ui.add(egui::TextEdit::singleline(&mut self.physics_paste).hint_text("Paste a PHYS- code").desired_width(220.0));
                    let read = Setup::from_code(&self.physics_paste);
                    if ui.add_enabled(read.is_some(), egui::Button::new("Use")).on_hover_text("Sets the knobs from a code someone shared.").clicked() {
                        if let Some(setup) = read {
                            m.physics = setup;
                            self.physics_paste.clear();
                        }
                    }
                    if !self.physics_paste.trim().is_empty() && read.is_none() {
                        ui.label(look::weak("Not a physics code"));
                    }
                });
                if ui.add_enabled(!m.physics.is_original(), egui::Button::new(look::with(icon::ICON_HISTORY, "Original physics"))).on_hover_text("Every knob back to 100%.").clicked() {
                    m.physics = Setup::ORIGINAL;
                }
            });
        });
    }

    /// The Course Builder, which opens in the game.
    fn builder_card(&mut self, ui: &mut egui::Ui) {
        use look::icon;
        look::card(ui, icon::ICON_EDIT_ROAD, "Course Builder", |ui| {
            look::note(ui, "Make your own track and ride it.", "Make your own track: draw its line on the land, drop jumps on it from a kit, shape and paint the ground, place objects, then ride it straight away. Your tracks join the game's track lists. It's in the game too: the shovel on the main menu's chain, or Options, Tweaks..., Course Builder...");
            ui.add_space(4.0);
            let w = ui.available_width();
            look::switch_tile(
                ui,
                &mut self.settings.more.builder_menu,
                "Show on main menu",
                "On unless you turn it off. Adds a shovel link to the empty spot on the main menu's chain, above Help, that opens the Course Builder. Off, the main menu is exactly the original's, and the builder is still under Options, Tweaks.",
                w,
            );
            ui.add_space(4.0);
            let busy = self.running.is_some();
            if ui
                .add_enabled(!busy, egui::Button::new(look::with(icon::ICON_CONSTRUCTION, "Open the Course Builder")))
                .on_hover_text("Starts the game in the Course Builder, with the settings here. Exit in the builder goes on to the game's menus.")
                .clicked()
            {
                let ctx = ui.ctx().clone();
                self.play_with(&ctx, &["--course-builder"]);
            }
            ui.add_space(8.0);
            self.export_original(ui);
        });
    }

    /// Making a Course Builder track for the original Motocross Madness 2:
    /// pick one of the builder's tracks and where to save it, and the game
    /// writes it (`--export-original`) with no window.
    fn export_original(&mut self, ui: &mut egui::Ui) {
        use look::icon;
        ui.horizontal(|ui| {
            ui.label(egui::RichText::new("Export for the original game").color(look::TEXT).family(look::bold_family()));
            look::info(ui, "Makes one of your tracks into a file the original Motocross Madness 2 loads as it is. Put it in the original's Teraform folder for its event (Teraform\\National, SX, Baja or Enduro), and anyone with the original can race it, no OpenMCM2 needed. The game's own ground shading and level of detail are filled in, so it looks and rides as the original's tracks do.");
        });
        let dir = settings::user_dir().join("Courses");
        let mut courses: Vec<PathBuf> = std::fs::read_dir(&dir)
            .map(|r| r.flatten().map(|e| e.path()).filter(|p| p.extension().is_some_and(|e| e.eq_ignore_ascii_case("course"))).collect())
            .unwrap_or_default();
        courses.sort();
        if courses.is_empty() {
            ui.label(look::weak("No tracks made yet."));
            return;
        }
        if self.export_pick.as_ref().is_none_or(|p| !courses.contains(p)) {
            self.export_pick = courses.first().cloned();
        }
        let name = |p: &PathBuf| p.file_stem().map_or(String::new(), |s| s.to_string_lossy().to_string());
        let picked = self.export_pick.clone().unwrap();
        ui.horizontal(|ui| {
            egui::ComboBox::from_id_salt("export_course")
                .selected_text(name(&picked))
                .show_ui(ui, |ui| {
                    for c in &courses {
                        if ui.selectable_label(*c == picked, name(c)).clicked() {
                            self.export_pick = Some(c.clone());
                        }
                    }
                })
                .response
                .on_hover_text("Your Course Builder tracks, by the short name the game files them under.");
            let busy = self.export_job.is_some();
            if ui
                .add_enabled(!busy, egui::Button::new(look::with(icon::ICON_DOWNLOAD, if busy { "Making it..." } else { "Make it for the original..." })))
                .on_hover_text("Asks where to save it, then makes the track's .ENV for the original game. Takes a few seconds.")
                .clicked()
            {
                let file = format!("{}.ENV", name(&picked).to_ascii_uppercase());
                if let Some(out) = rfd::FileDialog::new().set_title("Save the track for the original game").set_file_name(&file).add_filter("Track", &["env", "ENV"]).save_file() {
                    match settings::viewer() {
                        None => self.note = Some(("Can't find mm2-viewer next to the launcher.".into(), true)),
                        Some(viewer) => {
                            let slot: Slot<PathBuf> = Arc::new(Mutex::new(None));
                            let back = slot.clone();
                            let mut cmd = Command::new(viewer);
                            cmd.args(self.settings.args()).arg("--export-original").arg(&picked).arg(&out).stdout(Stdio::null()).stderr(Stdio::piped());
                            #[cfg(windows)]
                            {
                                use std::os::windows::process::CommandExt;
                                cmd.creation_flags(0x0800_0000);
                            }
                            let ctx = ui.ctx().clone();
                            std::thread::spawn(move || {
                                let done = match cmd.output() {
                                    Ok(o) if o.status.success() => Ok(out),
                                    Ok(o) => Err(String::from_utf8_lossy(&o.stderr).lines().last().unwrap_or("it stopped").to_string()),
                                    Err(e) => Err(e.to_string()),
                                };
                                *back.lock().unwrap() = Some(done);
                                ctx.request_repaint();
                            });
                            self.export_job = Some(slot);
                        }
                    }
                }
            }
        });
        let finished = self.export_job.as_ref().and_then(|s| s.lock().unwrap().take());
        if let Some(done) = finished {
            self.export_job = None;
            self.note = Some(match done {
                Ok(p) => (format!("Saved {}. Copy it into the original game's Teraform folder for its event.", p.display()), false),
                Err(e) => (format!("Couldn't make the track for the original game: {e}"), true),
            });
        }
    }

    /// Network races: lobby downloads, the server browser and its list.
    /// Lets the original MM2 on this network into the race at `to` (a race
    /// code or address), shown to it as `name`: one at a time.
    fn start_bridge(&mut self, to: &str, name: &str) {
        self.stop_bridge();
        let Some(viewer) = settings::viewer() else {
            self.note = Some(("Can't find mm2-viewer next to the launcher.".into(), true));
            return;
        };
        let log = settings::user_dir().join("bridge.log");
        let err = std::fs::File::create(&log).map(Stdio::from).unwrap_or(Stdio::null());
        let mut cmd = Command::new(&viewer);
        cmd.args(["--bridge", to, "--name", name]).stdout(Stdio::null()).stderr(err);
        // From the game's folder: the original checks the track's file.
        if let Some(g) = &self.settings.game {
            cmd.current_dir(g);
        }
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            const CREATE_NO_WINDOW: u32 = 0x0800_0000;
            cmd.creation_flags(CREATE_NO_WINDOW);
        }
        match cmd.spawn() {
            Ok(child) => self.bridge = Some((child, name.to_string())),
            Err(e) => self.note = Some((format!("Couldn't start the bridge: {e}"), true)),
        }
    }

    fn stop_bridge(&mut self) {
        if let Some((mut child, _)) = self.bridge.take() {
            let _ = child.kill();
            let _ = child.wait();
        }
    }

    /// The bridge, for the Network races card: its switch and what it's
    /// doing.
    fn bridge_ui(&mut self, ui: &mut egui::Ui) {
        if let Some((child, _)) = &mut self.bridge {
            if !matches!(child.try_wait(), Ok(None)) {
                self.bridge = None;
                self.note = Some(("The bridge for the original MM2 stopped (its messages are in bridge.log).".into(), true));
            }
        }
        ui.add_space(4.0);
        ui.label(egui::RichText::new("Original MM2 in a race anywhere").strong());
        if let Some((_, name)) = &self.bridge {
            ui.label(look::weak(&format!(
                "Open. In MM2: Multiplayer, TCP/IP, Join \"{name}\"."
            )));
            if ui.button("Stop").on_hover_text("Closes the bridge. Original players in that race leave it.").clicked() {
                self.stop_bridge();
            }
            return;
        }
        ui.horizontal(|ui| {
            ui.add(egui::TextEdit::singleline(&mut self.bridge_to).hint_text("Race code or address").desired_width(160.0));
            let to = self.bridge_to.trim().to_string();
            if ui
                .add_enabled(!to.is_empty(), egui::Button::new("Open it to my MM2"))
                .on_hover_text("For playing the original Motocross Madness 2 (2000) in an OpenMCM2 race anywhere, with no router setup. Type the race code from the host's lobby chat (or pick Let my MM2 join in the open races list). The race then shows in the original's own Multiplayer, TCP/IP Join list, as on a home network.")
                .clicked()
            {
                let name = format!("OpenMCM2 race {}", to.to_uppercase());
                self.start_bridge(&to, &name);
            }
        });
    }

    fn network_card(&mut self, ui: &mut egui::Ui) {
        use look::icon;
        look::card(ui, icon::ICON_LAN, "Network races", |ui| {
            let m = &mut self.settings.more;
            let w = ui.available_width();
            look::switch_tile(
                ui,
                &mut m.lobby_downloads,
                "Lobby downloads",
                "On unless you turn it off. In a network race, the host's track and other riders' own paints and outfits come over if you don't have them, and yours go to them. Everyone needs 0.5.0 or newer.",
                w,
            );
            look::switch_tile(
                ui,
                &mut m.list_races,
                "List my races",
                "On unless you turn it off. A race you host shows in everyone's Host or Join list (Multiplayer, in the game and the browser version) with its name, track and riders, so players anywhere can join. It's listed by its race code, so no port forwarding is needed. Turn this off to keep your races to people you give the race code to.",
                w,
            );
            look::switch_tile(
                ui,
                &mut m.original_lan,
                "Play with original MM2",
                "On unless you turn it off. Players of the original Motocross Madness 2 from 2000 (the full game or the demo) on your local network see your races in their own Multiplayer list and can join them, and their games show in your Join list. Everyone rides the same track, which both games need to have. If your router allows it (UPnP), players elsewhere can join too: your race's lobby chat says which address they type.",
                w,
            );
            let original = m.original_lan;
            if original {
                self.bridge_ui(ui);
            }
            let m = &mut self.settings.more;
            let url = m.leaderboard_url.trim().to_string();
            if url.is_empty() {
                look::note(ui, "Needs the leaderboard server.", "The server browser uses the leaderboard server, and its address is cleared (Lap leaderboards).");
                return;
            }
            ui.horizontal(|ui| {
                let asking = self.boards.fetching_races.is_some();
                if ui
                    .add_enabled(!asking, egui::Button::new(if asking { "Looking…" } else { "Show open races" }))
                    .on_hover_text("The races open in the server browser now. To join one, start the game and pick the Multiplayer screen on the main menu, then the MSN Gaming Zone panel (or TCP/IP, Internet). Double-click a race in the list.")
                    .clicked()
                {
                    self.boards.fetch_races(&url);
                }
            });
            let mut bridge_to = None;
            match &self.boards.races {
                None => {}
                Some(Err(e)) => {
                    ui.label(look::weak(e));
                }
                Some(Ok(races)) if races.is_empty() => {
                    look::note(ui, "No open races just now.", "Host one in the game: Multiplayer, the Gaming Zone panel, then Host.");
                }
                Some(Ok(races)) => {
                    egui::Grid::new("open races").striped(true).num_columns(5).show(ui, |ui| {
                        for r in races.iter().take(50) {
                            ui.label(&r.name);
                            ui.label(if r.track.is_empty() { mm2_settings::races::event_name(r.event).to_string() } else { r.track.clone() });
                            ui.label(format!("{}/8", r.players));
                            ui.label(if r.racing { "Racing" } else { "In the lobby" });
                            if original && !r.address.is_empty() {
                                if ui
                                    .small_button("Let my MM2 join")
                                    .on_hover_text("Opens this race to the original Motocross Madness 2 (2000) on this computer and network: it shows in the original's Multiplayer, TCP/IP Join list.")
                                    .clicked()
                                {
                                    bridge_to = Some((r.address.clone(), r.name.clone()));
                                }
                            } else {
                                ui.label("");
                            }
                            ui.end_row();
                        }
                    });
                    look::note(ui, "Join in the game: Multiplayer.", "To join: start the game, open Multiplayer on the main menu and click the Gaming Zone panel. Double-click a race in the list, or type a race code a friend gave you on its last line.");
                }
            }
            if let Some((to, name)) = bridge_to {
                self.start_bridge(&to, &name);
            }
        });
    }

    fn leaderboard_card(&mut self, ui: &mut egui::Ui) {
        use look::icon;
        let dir = settings::user_dir();
        look::card(ui, icon::ICON_EMOJI_EVENTS, "Lap leaderboards", |ui| {
            let m = &mut self.settings.more;
            look::switch_tile(
                ui,
                &mut m.leaderboards,
                "Lap leaderboards",
                "On unless you turn it off. Sends your best lap in each race (Practice, Ghost, multiplayer races and free roam too) from lap 2 on, with the riding extras off, under your rider name, and its ghost (where the bike was, a few times a second) so the fastest lap on each track can be raced. The server checks the ghost fits the lap before the lap counts. In Nationals and Supercross, a lap with more than 6 seconds riding off the course doesn't count (time down in a crash is fine). In the game: High Scores, Online.",
                ui.available_width(),
            );
            if !m.leaderboards {
                return;
            }
            ui.horizontal(|ui| {
                ui.label(egui::RichText::new("Leaderboard server").family(look::bold_family()));
                ui.add(egui::TextEdit::singleline(&mut m.leaderboard_url).hint_text("https://…").desired_width(360.0));
                look::info(ui, "Your best laps go on the OpenMCM2 leaderboard under your rider name, and Board shows everyone's. Clear the address to keep them on this computer only.");
            });
            look::switch_tile(
                ui,
                &mut m.online_ghosts,
                "Race the leaderboard ghosts",
                "Off unless you turn it on. The server keeps the ghost of the fastest leaderboard lap on each track and course. In the game, Replays, Saved Ghost Race Files lists the online ghosts for your tracks under your own: pick one and Start to race it as a ghost race.",
                ui.available_width(),
            );
            let url = m.leaderboard_url.trim().to_string();
            if let Some(note) = &self.boards.note {
                ui.label(look::weak(note));
            }
            let mine = mm2_settings::laps::read(&dir.join(mm2_settings::laps::BEST));
            if mine.is_empty() {
                look::note(ui, "No laps yet.", "Race a lap race and finish a lap after the first.");
                return;
            }
            egui::Grid::new("my laps").striped(true).num_columns(4).show(ui, |ui| {
                for lap in &mine {
                    ui.label(boards::name(&lap.board));
                    ui.label(&lap.rider);
                    ui.label(boards::time(lap.ms));
                    if ui.add_enabled(!url.is_empty(), egui::Button::new("Board")).on_hover_text("The best laps on the server for this one.").clicked() {
                        self.boards.show(&url, lap.board.clone());
                    }
                    ui.end_row();
                }
            });
            if let Some((board, rows)) = &self.boards.shown {
                ui.add_space(6.0);
                ui.label(egui::RichText::new(boards::name(board)).family(look::bold_family()));
                match rows {
                    None => {
                        ui.label(look::weak("Fetching…"));
                    }
                    Some(Err(e)) => {
                        ui.label(look::weak(e));
                    }
                    Some(Ok(rows)) if rows.is_empty() => {
                        ui.label(look::weak("No laps on this board yet."));
                    }
                    Some(Ok(rows)) => {
                        egui::Grid::new("board").striped(true).num_columns(3).show(ui, |ui| {
                            for (i, (rider, ms)) in rows.iter().enumerate().take(50) {
                                ui.label(format!("{}.", i + 1));
                                ui.label(rider);
                                ui.label(boards::time(*ms));
                                ui.end_row();
                            }
                        });
                    }
                }
            }
        });
    }

    // ---- Graphics ----

    fn graphics_page(&mut self, ui: &mut egui::Ui, _busy: bool) {
        use look::{icon, Choice};
        look::page_title(ui, "Graphics", "F3 switches look while racing.");
        let s = &mut self.settings;
        let ai_job = &mut self.ai_job;
        // The preset the settings are (another one, if changed to just
        // what it sets, which then stands for them).
        if let Some(q) = preset_of(s) {
            s.quality = q;
        }
        look::card(ui, icon::ICON_PALETTE, "Look", |ui| {
            look_switch(ui, s);
            look::note(ui, "Riding is the same in every look.", "The riding is the same with every look. F3 switches between the original look and the enhanced one while racing.");
        });
        if s.enhanced {
            let next_gen = !s.auto && s.quality == Quality::NextGen;
            look::card(ui, icon::ICON_SPEED, "Quality", |ui| {
                if next_gen {
                    look::note(ui, "Enhanced+ picks its own.", "Enhanced+ picks its own: it draws a little softer and sets effects aside when frames come late, so it keeps the racing smooth on any computer. Pick Enhanced for the quality choices.");
                    return;
                }
                // Auto stands first, as its own pick (`None`).
                let current = if s.auto { None } else { Some(tier(s.quality)) };
                let choices: Vec<_> = std::iter::once(Choice::new(None, "Auto").icon(icon::ICON_AUTO_MODE).hover(AUTO_TEXT))
                    .chain(TIERS.iter().map(|&q| Choice::new(Some(q), q.label()).hover(preset_text(q))))
                    .collect();
                match look::segmented(ui, current, &choices) {
                    Some(None) => s.auto = true,
                    Some(Some(q)) => {
                        s.auto = false;
                        set_preset(s, q);
                    }
                    None => {}
                }
                let (short, about) = if s.auto {
                    match auto_last() {
                        Some((q, card)) => (format!("Last pick: {q}."), format!("Auto picks for your computer each time the game starts. Last time it picked {q} for your {card}.")),
                        None => ("Picks for your computer.".to_string(), "Auto picks for your computer each time the game starts. It says what it picked here after the game's first start.".into()),
                    }
                } else {
                    (tier_short(tier(s.quality)).to_string(), format!("{}.", tier_line(tier(s.quality))))
                };
                look::note(ui, &short, &about);
                if !s.auto && preset_of(s).is_none() {
                    ui.horizontal_wrapped(|ui| {
                        ui.label(look::weak("Changed under Advanced."));
                        let label = format!("Back to {}", tier(s.quality).label());
                        if ui.button(label).on_hover_text("Puts every setting under Advanced back to what this quality sets.").clicked() {
                            let q = s.quality;
                            set_preset(s, q);
                        }
                    });
                }
            });
            look::card(ui, icon::ICON_IMAGE, "Colour look", |ui| {
                let current = settings::LOOKS.iter().find(|l| l.0 == s.look).map_or("original", |l| l.0);
                let choices: Vec<_> = settings::LOOKS.iter().map(|l| Choice::new(l.0, l.1).hover(look_about(l.0))).collect();
                let picked = ui
                    .horizontal(|ui| {
                        let p = look::segmented(ui, current, &choices);
                        look::info(ui, "A gentle colour grade over the finished picture. Original leaves the colours as drawn.");
                        p
                    })
                    .inner;
                if let Some(l) = picked {
                    s.look = l.into();
                    if let Some(i) = UPGRADES.iter().position(|u| u.0 == "grade") {
                        s.upgrades[i] = l != "original";
                    }
                }
            });
            if ai_bikes::available() {
                look::card(ui, icon::ICON_TWO_WHEELER, "AI sharpen (2x)", |ui| {
                    let width = ui.available_width();
                    let was = (s.ai_bikes, s.ai_signs);
                    look::switch_row(ui, &mut s.ai_bikes, "Bikes and riders", AI_BIKES_TEXT, width);
                    look::switch_row(ui, &mut s.ai_signs, "Trackside signs", AI_SIGNS_TEXT, width);
                    let idle = ai_job.as_ref().is_none_or(|j| j.result.lock().unwrap().is_some());
                    let switched_on = (s.ai_bikes && !was.0) || (s.ai_signs && !was.1);
                    if switched_on && s.game.is_some() && idle {
                        *ai_job = Some(ai_bikes::start(s));
                    }
                    if !s.ai_bikes && !s.ai_signs {
                        return;
                    }
                    let made = |on: bool, dir: std::path::PathBuf| !on || dir.join("made.txt").is_file();
                    let (line, bad) = match ai_job.as_deref() {
                        _ if s.game.is_none() => ("Needs your MM2 files or the demo.".to_string(), true),
                        Some(j) => ai_bikes::status(j),
                        None if made(s.ai_bikes, settings::ai_bikes_dir()) && made(s.ai_signs, settings::ai_signs_dir()) => ("Ready.".to_string(), false),
                        None => ("Made when the launcher next starts.".to_string(), false),
                    };
                    if !idle {
                        ui.ctx().request_repaint_after(Duration::from_millis(250));
                    }
                    let text = if bad { egui::RichText::new(line).color(look::BAD) } else { look::weak(line) };
                    ui.add(egui::Label::new(text).wrap());
                });
            }
            // Under Auto, changing what it picks means picking yourself.
            let before = (s.antialiasing.clone(), s.resolution.clone(), s.upgrades.clone());
            look::card(ui, icon::ICON_TUNE, "Advanced", |ui| {
                egui::CollapsingHeader::new(look::weak("Each setting on its own"))
                    .id_salt("graphics-advanced")
                    // Open only in the pictures of it (`shots`).
                    .default_open(cfg!(test) && std::env::var_os("MM2_SHOTS_ADVANCED").is_some())
                    .show(ui, |ui| advanced_graphics(ui, s));
            });
            if s.auto && before != (s.antialiasing.clone(), s.resolution.clone(), s.upgrades.clone()) {
                s.auto = false;
            }
        }
        look::card(ui, icon::ICON_MEMORY, "Textures and troubleshooting", |ui| {
            let width = ui.available_width();
            ui.horizontal(|ui| {
                look::switch(ui, &mut s.use_hires)
                    .on_hover_text("Draws the game with a pack of sharper textures from a folder you choose, in place of the game's own.");
                ui.vertical(|ui| {
                    ui.spacing_mut().item_spacing.y = 2.0;
                    ui.label(egui::RichText::new("High-res textures").family(look::bold_family()))
                        .on_hover_text("Draws the game with a pack of sharper textures from a folder you choose, in place of the game's own.");
                    let text = s.hires.as_ref().map_or("No folder chosen".to_string(), |h| h.display().to_string());
                    ui.add(egui::Label::new(look::weak(text)).truncate());
                });
            });
            ui.add_enabled_ui(s.use_hires, |ui| {
                ui.horizontal(|ui| {
                    if ui.button(look::with(look::icon::ICON_DRIVE_FOLDER_UPLOAD, "Choose texture folder…")).clicked() {
                        if let Some(d) = rfd::FileDialog::new().set_title("High-res texture folder").pick_folder() {
                            s.hires = Some(d);
                        }
                    }
                    if s.hires.is_some() && ui.button("Clear").clicked() {
                        s.hires = None;
                    }
                });
            });
            if !cfg!(target_os = "macos") {
                ui.add_space(8.0);
                look::switch_tile(
                    ui,
                    &mut s.opengl,
                    "Use OpenGL",
                    "For older graphics cards: draws with OpenGL instead of Vulkan or DirectX. Try it if the game won't start or shows a black window. The enhanced look needs Vulkan or DirectX.",
                    width,
                );
            }
        });
    }

    // ---- Updates ----

    /// The notice when a newer release is out, and the download's progress
    /// once the player says yes.
    fn update_banner(&mut self, ui: &mut egui::Ui, busy: bool) {
        let mut act = None;
        match &self.update {
            Update::Found(r) => {
                look::card(ui, look::icon::ICON_DOWNLOAD, "Update available", |ui| {
                    ui.add(egui::Label::new(format!(
                        "OpenMCM2 {} is out (you have {}). Your games and settings stay.",
                        r.tag,
                        update::current().unwrap_or("?")
                    )).wrap());
                    ui.horizontal(|ui| {
                        let can = !busy && self.running.is_none();
                        let b = egui::Button::new(egui::RichText::new("Update and restart").color(look::ON_ACCENT)).fill(look::ACCENT);
                        if ui.add_enabled(can, b).clicked() {
                            act = Some(true);
                        }
                        ui.hyperlink_to("What's new", &r.page);
                        if ui.button("Not now").clicked() {
                            act = Some(false);
                        }
                    });
                    if self.running.is_some() {
                        ui.label(look::weak("Close the game first."));
                    }
                });
            }
            Update::Installing(r, p) => {
                look::card(ui, look::icon::ICON_DOWNLOADING, &format!("Updating to {}", r.tag), |ui| {
                    let total = p.total.load(Ordering::Relaxed).max(1);
                    let done = p.done.load(Ordering::Relaxed);
                    ui.horizontal(|ui| {
                        ui.add(egui::ProgressBar::new(done as f32 / total as f32).show_percentage().desired_width(ui.available_width() - 90.0));
                        if ui.button("Cancel").clicked() {
                            p.cancel.store(true, Ordering::Relaxed);
                        }
                    });
                    ui.label(look::weak(p.stage.lock().unwrap().clone()));
                });
            }
            _ => {}
        }
        match (act, &self.update) {
            (Some(true), Update::Found(r)) => self.install_update(r.clone()),
            (Some(false), Update::Found(r)) => self.update = Update::Dismissed(r.clone()),
            _ => {}
        }
    }

    fn updates_page(&mut self, ui: &mut egui::Ui) {
        look::page_title(ui, "Updates", "");
        let busy = self.import.is_some();
        self.update_banner(ui, busy);
        let mut check = false;
        let mut install = None;
        look::card(ui, look::icon::ICON_UPDATE, "This copy", |ui| {
            match update::current() {
                Some(v) => ui.label(format!("This is OpenMCM2 {v}.")),
                None => ui.label("This copy of OpenMCM2 was built from source."),
            };
            // The game's note only needs a release build, not one that
            // can replace its own files.
            if update::current().is_some() {
                ui.horizontal(|ui| {
                    let tip = "If you start the game without the launcher, a small note on the main menu tells you when a new version is out. Click it to open the launcher and update, or click its × to hide it until the next version.";
                    look::switch(ui, &mut self.settings.update_notice).on_hover_text(tip);
                    ui.label("Show updates in the game").on_hover_text(tip);
                });
            }
            if let Err(e) = &self.install {
                ui.label(look::weak(format!("It can't update itself: {e}.")));
                return;
            }
            ui.horizontal(|ui| {
                let tip = "Each time the launcher opens it asks GitHub whether a newer OpenMCM2 is out, and offers to update. Nothing is downloaded unless you say so.";
                look::switch(ui, &mut self.settings.check_updates).on_hover_text(tip);
                ui.label("Check on start").on_hover_text(tip);
            });
            let can = self.import.is_none() && self.running.is_none();
            ui.horizontal(|ui| {
                let idle = !matches!(self.update, Update::Checking(_) | Update::Installing(..));
                if ui.add_enabled(idle, egui::Button::new(look::with(look::icon::ICON_REFRESH, "Check now"))).clicked() {
                    check = true;
                }
                match &self.update {
                    Update::Checking(_) => {
                        ui.spinner();
                        ui.label("Checking…");
                    }
                    Update::UpToDate => look::status(ui, true, "You have the latest version."),
                    Update::Found(r) | Update::Dismissed(r) => {
                        ui.label(format!("{} is out.", r.tag));
                        if ui.add_enabled(can, egui::Button::new("Update and restart")).clicked() {
                            install = Some(r.clone());
                        }
                    }
                    Update::Failed(e) => look::status(ui, false, &format!("Update: {e}")),
                    _ => {}
                }
            });
        });
        look::card(ui, look::icon::ICON_FAVORITE, "Enjoying OpenMCM2?", |ui| {
            ui.add(egui::Label::new(look::weak("Free forever. Tips keep updates coming.")).wrap());
            ui.horizontal_wrapped(|ui| {
                let b = egui::Button::new(egui::RichText::new(look::with(look::icon::ICON_FAVORITE, "Ko-fi")).color(look::ON_ACCENT)).fill(look::ACCENT);
                if ui.add(b).on_hover_text(format!("A one-off tip, no account needed. Opens {KOFI_URL}")).clicked() {
                    ui.ctx().open_url(egui::OpenUrl::new_tab(KOFI_URL));
                }
                if ui.button("Sponsor on GitHub").on_hover_text(format!("Monthly or one-off, with your GitHub account. Opens {SPONSOR_URL}")).clicked() {
                    ui.ctx().open_url(egui::OpenUrl::new_tab(SPONSOR_URL));
                }
            });
        });
        look::card(ui, look::icon::ICON_INFO, "Command line", |ui| {
            look::note(ui, "What Play runs.", "What the Play button starts, for a shortcut of your own or to report a problem.");
            let line = std::iter::once("mm2-viewer".to_string())
                .chain(self.settings.args().into_iter().map(|a| if a.contains(' ') { format!("\"{a}\"") } else { a }))
                .collect::<Vec<_>>()
                .join(" ");
            egui::Frame::new().fill(look::SUNKEN).corner_radius(8).inner_margin(10).show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.add(egui::Label::new(egui::RichText::new(line).monospace()).wrap());
            });
        });
        if check {
            self.check_updates();
        }
        if let Some(r) = install {
            self.install_update(r);
        }
    }

    // ---- Tracks ----

    fn tracks_page(&mut self, ui: &mut egui::Ui, busy: bool) {
        let site = &tracks::SITES[self.tracks.site];
        look::page_title(ui, "Tracks", "");
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing.x = 0.0;
            ui.label(look::weak("Player-made tracks and skins from "));
            ui.hyperlink_to(site.name, site.home);
            ui.label(look::weak(", mods on "));
            ui.hyperlink_to("ModDB", MODDB).on_hover_text("Motocross Madness 2's page on ModDB: mods, tools and files players made.");
            ui.label(look::weak("."));
            ui.add_space(4.0);
            look::info(ui, "Thousands of tracks and skins made by players, added to the game's own. Each one is downloaded only when you pick it (the popular ones from our own copy), and belongs to the player who made it. Added tracks show up in the game's track list for their event, with either graphics; skins on the (User Map) bike and the rider page.");
        });
        ui.add_space(8.0);
        self.mm1_card(ui, busy);
        self.trucks_card(ui, busy);
        // Tracks go into the game folder and the Free Pack's folder, so
        // they're in the track lists with either graphics.
        let homes: Vec<std::path::PathBuf> = [self.settings.game.clone(), self.settings.freepack.clone()].into_iter().flatten().collect();
        let Some(game) = homes.first().cloned() else {
            look::card(ui, look::icon::ICON_DISC_FULL, "Set up the game first", |ui| {
                look::note(ui, "Pick a way to play first (Play page).", "Tracks are added to your copy of the game or to the Free Pack: choose one on the Play page.");
            });
            return;
        };
        if busy {
            ui.label(look::weak("Waiting for the game data to finish copying…"));
            return;
        }
        let server = self.settings.more.leaderboard_url.trim().trim_end_matches('/').to_string();
        let (viewer, args) = (settings::viewer(), self.settings.args());
        let t = &mut self.tracks;
        t.homes = homes.clone();
        if t.listing.is_none() && t.fetching.is_none() && t.error.is_none() {
            t.kind = Some(0);
            t.fetch(1);
        }
        if t.popular.is_none() && t.popular_fetch.is_none() && t.popular_error.is_none() {
            t.fetch_popular();
        }
        let mut fetch = None;
        let mut add = None;
        let mut remove = None;
        popular_card(ui, t, &game, &mut remove);
        classics_card(ui, t, &game, &mut add, &mut remove);
        shared::card(ui, &mut t.shared, &server, &homes, viewer, args);
        // Skins are for the game's own bikes and riders.
        let mm2 = self.settings.game.clone().filter(|g| game::find_ci(g, "RES/BIKE.RES").is_some());
        library::card(ui, &mut t.library, &server, mm2.as_deref());
        look::card(ui, look::icon::ICON_SEARCH, &format!("Browse {}", site.name), |ui| {
            let kinds: Vec<_> = site.kinds.iter().enumerate().map(|(i, k)| look::Choice::new(Some(i), k.label)).collect();
            if let Some(k) = look::segmented(ui, t.kind, &kinds) {
                t.kind = k;
                fetch = Some(1);
            }
            ui.horizontal(|ui| {
                let edit = ui.add(egui::TextEdit::singleline(&mut t.search).hint_text("Search by name").desired_width(ui.available_width() - 110.0));
                let enter = edit.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                if (ui.button(look::with(look::icon::ICON_SEARCH, "Search")).clicked() || enter) && !t.search.trim().is_empty() {
                    t.kind = None;
                    fetch = Some(1);
                }
            });
            let n = t.added.count(&game);
            if n > 0 {
                ui.label(look::weak(format!("{n} added so far.")));
            }
        });
        if t.fetching.is_some() {
            ui.horizontal(|ui| {
                ui.spinner();
                ui.label(format!("Asking {}…", site.name));
            });
        }
        if let Some(e) = &t.error {
            look::status(ui, false, e);
        }
        if let Some(listing) = &t.listing {
            if listing.tracks.is_empty() && t.fetching.is_none() {
                ui.label("No tracks found.");
            }
            for track in &listing.tracks {
                egui::Frame::new().fill(look::CARD).stroke(egui::Stroke::new(1.0, look::LINE)).corner_radius(10).inner_margin(12).show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.horizontal(|ui| {
                        ui.vertical(|ui| {
                            ui.spacing_mut().item_spacing.y = 2.0;
                            ui.label(egui::RichText::new(&track.name).family(look::bold_family()).size(15.0));
                            ui.horizontal(|ui| {
                                let kind = site.kinds.iter().find(|k| k.folder == track.folder).map_or("", |k| k.label);
                                let by = if track.author.is_empty() { kind.to_string() } else { format!("{kind} · by {}", track.author) };
                                ui.label(look::weak(by));
                                if let Some(p) = &track.picture {
                                    ui.hyperlink_to("picture", p);
                                }
                            });
                        });
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            if let Some(job) = t.jobs.get(&track.url) {
                                if ui.button("Cancel").clicked() {
                                    job.cancel.store(true, Ordering::Relaxed);
                                }
                                let total = job.total.load(Ordering::Relaxed).max(1);
                                let done = job.done.load(Ordering::Relaxed);
                                ui.add(egui::ProgressBar::new(done as f32 / total as f32).desired_width(110.0));
                            } else if t.added.has(&game, &track.url) {
                                if ui.button(look::with(look::icon::ICON_DELETE, "Remove")).clicked() {
                                    remove = Some(vec![track.url.clone()]);
                                }
                                ui.label(egui::RichText::new(look::with(look::icon::ICON_CHECK_CIRCLE, "Added")).color(look::GOOD));
                            } else if track.can_add() {
                                let b = egui::Button::new(egui::RichText::new(look::with(look::icon::ICON_DOWNLOAD, "Get")).color(look::ON_ACCENT)).fill(look::ACCENT);
                                if ui.add(b).clicked() {
                                    add = Some(track.clone());
                                }
                            } else {
                                ui.hyperlink_to("Download page", site.home).on_hover_text("This one is a .rar archive, which the launcher can't unpack.");
                            }
                        });
                    });
                    if let Some(e) = t.failed.get(&track.url) {
                        look::status(ui, false, &format!("Couldn't add it: {e}"));
                    }
                });
                ui.add_space(6.0);
            }
            let pages = listing.pages.max(1);
            ui.horizontal(|ui| {
                if ui.add_enabled(t.page > 1 && t.fetching.is_none(), egui::Button::new("Previous")).clicked() {
                    fetch = Some(t.page - 1);
                }
                ui.label(format!("Page {} of {pages}", t.page.max(1)));
                if ui.add_enabled(t.page < pages && t.fetching.is_none(), egui::Button::new("Next")).clicked() {
                    fetch = Some(t.page + 1);
                }
            });
        }
        if let Some(page) = fetch {
            t.fetch(page);
        }
        if let Some(track) = add {
            t.failed.remove(&track.url);
            t.jobs.insert(track.url.clone(), tracks::add(track, homes.clone()));
        }
        if let Some(urls) = remove {
            for url in urls {
                if let Err(e) = t.added.remove(&homes, &url) {
                    t.failed.insert(url, e);
                }
            }
            t.added = tracks::Added::load();
        }
    }
}

/// Motocross Madness 2's page on ModDB, for mods.
const MODDB: &str = "https://www.moddb.com/games/motocross-madness-2";

/// Who made the Harmonic Cycle tracks, as the classics list names him.
const HARMONIC: &str = "Mike McCue (Harmonic Cycle)";

/// The Tracks page's card for the classic tracks: the ones players made
/// from 2000 to 2005, by year and event, from MDX Racing.
fn classics_card(ui: &mut egui::Ui, t: &mut Tracks, game: &std::path::Path, add: &mut Option<tracks::Track>, remove: &mut Option<Vec<String>>) {
    let all = t.classics.get_or_insert_with(tracks::classics).clone();
    if all.is_empty() {
        return;
    }
    look::card(ui, look::icon::ICON_HISTORY, "Classic tracks (2000 to 2005)", |ui| {
        let gb = all.iter().map(|c| c.track.size).sum::<u64>() as f64 / 1e9;
        look::note(
            ui,
            &format!("{},{:03} tracks from MM2's early days.", all.len() / 1000, all.len() % 1000),
            &format!(
                "{},{:03} tracks players made while MM2 was new, dated from their own files ({gb:.0} GB in all). They come from MDX Racing, a few megabytes each, and each belongs to the player who made it.",
                all.len() / 1000,
                all.len() % 1000
            ),
        );
        let mb = |l: &[tracks::Track]| (l.iter().map(|x| x.size).sum::<u64>() >> 20).max(1);
        let working = t.queued > 0;
        let missing = |l: Vec<tracks::Track>, t: &Tracks| -> Vec<tracks::Track> { l.into_iter().filter(|x| !t.added.has(game, &x.url) && !t.jobs.contains_key(&x.url)).collect() };
        // Mike McCue's tracks from his Harmonic Cycle site, 2000 to 2003.
        let harmonic: Vec<tracks::Track> = all.iter().filter(|c| c.track.author == HARMONIC).map(|c| c.track.clone()).collect();
        if !harmonic.is_empty() && !working {
            let get = missing(harmonic.clone(), t);
            ui.add_space(4.0);
            ui.horizontal_wrapped(|ui| {
                if !get.is_empty() {
                    let label = format!("Get the Harmonic Cycle tracks ({}, {} MB)", get.len(), mb(&get));
                    if ui
                        .button(look::with(look::icon::ICON_DOWNLOAD, &label))
                        .on_hover_text("Mike McCue's Nationals from 2000 to 2003, made for his Harmonic Cycle site and the Twisted Dirt team: Chattahoochee Bluff, Micousoukee Maze, the Kolomoki and Starwatch Staircase tracks, the Quick 60 and Sketch Out series and more.")
                        .clicked()
                    {
                        t.queued = get.len();
                        t.queue.extend(get);
                    }
                } else {
                    ui.label(egui::RichText::new(look::with(look::icon::ICON_CHECK_CIRCLE, &format!("The {} Harmonic Cycle tracks are added", harmonic.len()))).color(look::GOOD));
                }
            });
        }
        ui.add_space(6.0);
        let years: Vec<_> = (0..6u16).map(|i| look::Choice::new(i, ["2000", "2001", "2002", "2003", "2004", "2005"][i as usize])).collect();
        if let Some(y) = look::segmented(ui, t.classic_year, &years) {
            t.classic_year = y;
        }
        let year = 2000 + t.classic_year;
        let kinds = tracks::SITES[0].kinds;
        let of_year: Vec<&tracks::Classic> = all.iter().filter(|c| c.year == year).collect();
        let shown: Vec<(usize, &tracks::Kind)> = kinds.iter().enumerate().filter(|(_, k)| of_year.iter().any(|c| c.track.folder == k.folder)).collect();
        if !shown.iter().any(|(i, _)| *i == t.classic_kind) {
            t.classic_kind = shown.first().map_or(0, |s| s.0);
        }
        let choices: Vec<_> = shown
            .iter()
            .map(|(i, k)| look::Choice::new(*i, format!("{} ({})", k.label, of_year.iter().filter(|c| c.track.folder == k.folder).count())))
            .collect();
        if let Some(k) = look::segmented(ui, t.classic_kind, &choices) {
            t.classic_kind = k;
        }
        let folder = kinds[t.classic_kind].folder;
        ui.add(egui::TextEdit::singleline(&mut t.classic_search).hint_text("Search these by name or maker").desired_width(ui.available_width()));
        let words = t.classic_search.trim().to_lowercase();
        let list: Vec<tracks::Track> = of_year
            .iter()
            .filter(|c| c.track.folder == folder)
            .filter(|c| words.is_empty() || c.track.name.to_lowercase().contains(&words) || c.track.author.to_lowercase().contains(&words))
            .map(|c| c.track.clone())
            .collect();
        let have = list.iter().filter(|x| t.added.has(game, &x.url)).count();
        let get = missing(list.clone(), t);
        ui.horizontal_wrapped(|ui| {
            ui.label(look::weak(format!("{} track{}, {} MB", list.len(), if list.len() == 1 { "" } else { "s" }, mb(&list))));
            if working {
                let left = t.queue.len() + t.jobs.len();
                let done = t.queued.saturating_sub(left);
                ui.add(egui::ProgressBar::new(done as f32 / t.queued.max(1) as f32).desired_width(180.0).text(format!("{done} of {}", t.queued)));
                if ui.button("Stop").clicked() {
                    t.queue.clear();
                    for j in t.jobs.values() {
                        j.cancel.store(true, Ordering::Relaxed);
                    }
                }
            } else if !get.is_empty() {
                let label = if have == 0 { format!("Get all {} ({} MB)", get.len(), mb(&get)) } else { format!("Get the other {} ({} MB)", get.len(), mb(&get)) };
                if ui.button(look::with(look::icon::ICON_DOWNLOAD, &label)).on_hover_text("Downloads each of these from MDX Racing and adds it to the track list for its event.").clicked() {
                    t.queued = get.len();
                    t.queue.extend(get);
                }
            }
            if have > 0 && !working && ui.button(look::with(look::icon::ICON_DELETE, &format!("Remove these {have}"))).on_hover_text("Takes these tracks out of the game again.").clicked() {
                *remove = Some(list.iter().filter(|x| t.added.has(game, &x.url)).map(|x| x.url.clone()).collect());
            }
        });
        egui::ScrollArea::vertical().id_salt("classics-list").max_height(260.0).show(ui, |ui| {
            for x in &list {
                ui.horizontal(|ui| {
                    let by = if x.author.is_empty() { String::from("maker not named") } else { format!("by {}", x.author) };
                    ui.label(format!("{} ", x.name));
                    ui.label(look::weak(format!("{by} · {} MB", (x.size >> 20).max(1))));
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if t.jobs.contains_key(&x.url) {
                            ui.spinner();
                        } else if t.added.has(game, &x.url) {
                            ui.label(egui::RichText::new(look::with(look::icon::ICON_CHECK_CIRCLE, "")).color(look::GOOD)).on_hover_text("Added");
                        } else if ui.small_button("Get").on_hover_text("Downloads it from MDX Racing and adds it to the game.").clicked() {
                            *add = Some(x.clone());
                        }
                    });
                });
                if let Some(e) = t.failed.get(&x.url) {
                    look::status(ui, false, &format!("Couldn't add it: {e}"));
                }
            }
        });
    });
}

/// The Tracks page's card for the most raced tracks: all of them in one
/// go, with who made each.
fn popular_card(ui: &mut egui::Ui, t: &mut Tracks, game: &std::path::Path, remove: &mut Option<Vec<String>>) {
    look::card(ui, look::icon::ICON_STAR, "Most popular tracks", |ui| {
        if t.popular_fetch.is_some() {
            ui.horizontal(|ui| {
                ui.spinner();
                ui.label("Getting the list…");
            });
            return;
        }
        if let Some(e) = &t.popular_error {
            look::status(ui, false, e);
            if ui.button("Try again").clicked() {
                t.fetch_popular();
            }
            return;
        }
        let Some(list) = &t.popular else { return };
        let kinds = tracks::SITES[0].kinds;
        let counts: Vec<String> = kinds
            .iter()
            .filter_map(|k| {
                let n = list.iter().filter(|x| x.folder == k.folder).count();
                (n > 0).then(|| format!("{n} {}", k.label))
            })
            .collect();
        look::note(
            ui,
            &format!("{} most raced ({}).", list.len(), counts.join(", ")),
            &format!(
                "{} tracks: the Nationals and Supercross tracks players have raced most, going by the lap times posted on MDX Racing, and the Baja and Enduro maps players made there ({}). Each one belongs to the player who made it.",
                list.len(),
                counts.join(", ")
            ),
        );
        let have = list.iter().filter(|x| t.added.has(game, &x.url)).count();
        let missing: Vec<tracks::Track> = list.iter().filter(|x| !t.added.has(game, &x.url) && !t.jobs.contains_key(&x.url)).cloned().collect();
        let working = t.queued > 0;
        ui.add_space(4.0);
        ui.horizontal(|ui| {
            if working {
                let left = t.queue.len() + t.jobs.len();
                let done = t.queued.saturating_sub(left);
                ui.add(egui::ProgressBar::new(done as f32 / t.queued.max(1) as f32).desired_width(180.0).text(format!("{done} of {}", t.queued)));
                if ui.button("Stop").clicked() {
                    t.queue.clear();
                    for j in t.jobs.values() {
                        j.cancel.store(true, Ordering::Relaxed);
                    }
                }
            } else if !missing.is_empty() {
                let mb = |l: &[tracks::Track]| (l.iter().map(|x| x.size).sum::<u64>() >> 20).max(1);
                // A small starter set first (a few of each event), then the rest.
                let starter: Vec<tracks::Track> = missing.iter().filter(|x| x.starter).cloned().collect();
                let mut get: Option<Vec<tracks::Track>> = None;
                if !starter.is_empty() {
                    let label = format!("Get the starter set ({} tracks, {} MB)", starter.len(), mb(&starter));
                    let b = egui::Button::new(egui::RichText::new(look::with(look::icon::ICON_DOWNLOAD, &label)).color(look::ON_ACCENT)).fill(look::ACCENT);
                    if ui.add(b).on_hover_text("A few of the best: the most raced National, the five most raced Supercross tracks, three small Baja maps and an Enduro map.").clicked() {
                        get = Some(starter.clone());
                    }
                }
                let label = if have == 0 { format!("Get all {} ({} MB)", missing.len(), mb(&missing)) } else { format!("Get the other {} ({} MB)", missing.len(), mb(&missing)) };
                let hover = "Downloads each one and adds it to the track list for its event. They're a few megabytes each.";
                let clicked = if starter.is_empty() {
                    let b = egui::Button::new(egui::RichText::new(look::with(look::icon::ICON_DOWNLOAD, &label)).color(look::ON_ACCENT)).fill(look::ACCENT);
                    ui.add(b).on_hover_text(hover).clicked()
                } else {
                    ui.button(look::with(look::icon::ICON_DOWNLOAD, &label)).on_hover_text(hover).clicked()
                };
                if clicked {
                    get = Some(missing.clone());
                }
                if let Some(l) = get {
                    t.queued = l.len();
                    t.queue.extend(l);
                }
            }
            if have > 0 && !working {
                ui.label(egui::RichText::new(look::with(look::icon::ICON_CHECK_CIRCLE, &format!("{have} added"))).color(look::GOOD));
                if ui.button(look::with(look::icon::ICON_DELETE, "Remove them")).on_hover_text("Takes the popular tracks out of the game again.").clicked() {
                    *remove = Some(list.iter().filter(|x| t.added.has(game, &x.url)).map(|x| x.url.clone()).collect());
                }
            }
        });
        let failed = list.iter().filter(|x| t.failed.contains_key(&x.url)).count();
        if failed > 0 && !working {
            look::status(ui, false, &format!("{failed} couldn't be added. Try again later."));
        }
        egui::CollapsingHeader::new("Who made them (rest the mouse on one to see it)").id_salt("popular-list").show(ui, |ui| {
            for k in kinds {
                let of: Vec<&tracks::Track> = list.iter().filter(|x| x.folder == k.folder).collect();
                if of.is_empty() {
                    continue;
                }
                ui.label(egui::RichText::new(k.label).family(look::bold_family()));
                for x in of {
                    let by = if x.author.is_empty() { String::from("maker not named") } else { format!("by {}", x.author) };
                    let mark = if t.added.has(game, &x.url) { "✓ " } else { "" };
                    let row = ui.label(look::weak(format!("{mark}{} · {by}", x.name)));
                    if let Some(url) = &x.picture {
                        row.on_hover_ui(|ui| track_picture(ui, &mut t.pictures, url));
                    }
                }
                ui.add_space(4.0);
            }
        });
    });
}

/// The qualities the Quality row offers. Ray traced is High with the
/// ray tracing switch, Max is Ultra with supersampling and far detail
/// (both under Advanced), and Enhanced+ is a look of its own; settings
/// saved on those still work and show as the nearest of these.
const TIERS: [Quality; 4] = [Quality::Low, Quality::Medium, Quality::High, Quality::Ultra];

/// The Quality row's button standing for preset `q`.
fn tier(q: Quality) -> Quality {
    match q {
        Quality::RayTraced => Quality::High,
        Quality::Max | Quality::NextGen => Quality::Ultra,
        q => q,
    }
}

/// One line on what a quality is for, under the Quality row.
/// A quality tier in a few words, for under its buttons.
fn tier_short(q: Quality) -> &'static str {
    match q {
        Quality::Low => "For older laptops.",
        Quality::Medium => "For most laptops.",
        Quality::High => "For a gaming PC.",
        _ => "For a strong graphics card.",
    }
}

fn tier_line(q: Quality) -> &'static str {
    match q {
        Quality::Low => "Low: for older laptops and handhelds, the lightest effects",
        Quality::Medium => "Medium: for most laptops, with TAA keeping it sharp",
        Quality::High => "High: for a gaming PC, every effect that's on unless changed",
        _ => "Ultra: for a strong graphics card, the finest edges and the whole screen's pixels. Supersampling, far detail and ray tracing are under Advanced",
    }
}

/// The look, one press: Original, Enhanced or Enhanced+. On the Play page
/// (Ready card, or the Look card while choosing) and the Graphics page.
/// True when it changed.
fn look_switch(ui: &mut egui::Ui, s: &mut Settings) -> bool {
    use look::{icon, Choice};
    let next_gen = s.enhanced && !s.auto && s.quality == Quality::NextGen;
    let current = if !s.enhanced { 0 } else if next_gen { 2 } else { 1 };
    let choices = [
        Choice::new(0, "Original").icon(icon::ICON_HISTORY).hover("As the game drew it in 2000, pixel for pixel. The lightest on your computer, and how it starts unless you pick another."),
        Choice::new(1, "Enhanced").icon(icon::ICON_AUTO_AWESOME).hover(ENHANCED_TEXT),
        Choice::new(2, "Enhanced+").icon(icon::ICON_BOLT).hover(NEXT_GEN_TEXT),
    ];
    match look::segmented(ui, current, &choices) {
        Some(0) if current != 0 => s.enhanced = false,
        Some(1) if current != 1 => {
            s.enhanced = true;
            if next_gen {
                // Back from Enhanced+: Auto picks for the computer.
                set_preset(s, Quality::High);
                s.auto = true;
            }
        }
        Some(2) if current != 2 => {
            s.enhanced = true;
            s.auto = false;
            set_preset(s, Quality::NextGen);
        }
        _ => return false,
    }
    true
}

/// What Enhanced is, for its hover.
const ENHANCED_TEXT: &str = "The same game with modern light: per-pixel lighting, real shadows, haze, dust, 3D grass and more, kept subtle so it still looks like MM2. Auto fits the effects to your computer; the Graphics page has the quality and every effect. F3 flips back to the original look while racing to compare. The riding is the same.";

/// What the AI bikes and riders switch does, for its hover.
const AI_SIGNS_TEXT: &str = "Sharpens the stadium walls and their sponsor boards, and the trackside signs, banners, posters and logo hay bales, to twice their size with the same AI upscaler. Separate from the bikes and riders: turn on either or both. It runs once on your computer from your own game files and keeps the result; nothing is uploaded or shared. About two hundred pictures, so it takes a few minutes the first time. With Enhanced only. Desktop only.";
const AI_BIKES_TEXT: &str = "Sharpens the bike, suit and helmet paints to twice their size with Real-ESRGAN, an open-source AI upscaler. It runs once on your computer from your own game files (your own skins and MM1 bikes too) and keeps the result; nothing is uploaded or shared. The first time downloads the upscaler (45 MB) and needs a graphics card with Vulkan: about a minute on most. With Enhanced only; the number plates and Free Pack bikes stay as they are. Desktop only.";

/// What Enhanced+ is, for its hover.
const NEXT_GEN_TEXT: &str = "Enhanced turned up, bolder than plain Enhanced: sunlit air you can see shafts of light in, thick grass blowing in waves of wind, trees plainly moving, photo dirt sharp right up to your wheels, the real sky with clouds, bounce light, a soft glow round bright light, and glossier bikes. Heavy: for a strong graphics card. If frames come late it draws softer and sets effects aside, so a laptop gets what it can.";

/// Puts the effects, anti-aliasing and resolution to what preset `q` sets.
fn set_preset(s: &mut Settings, q: Quality) {
    s.quality = q;
    for (u, on) in UPGRADES.iter().zip(s.upgrades.iter_mut()) {
        // The colour grade is the colour look's.
        if u.0 != "grade" {
            *on = q.has(u.0);
        }
    }
    s.antialiasing = q.antialiasing().into();
    s.resolution = "auto".into();
}

/// The effects under Advanced, in groups, by their [`UPGRADES`] names.
/// The colour grade is the colour look's; the second of each of
/// [`PAIRS`] shows with the first. Any switch in none shows in the last
/// group (see [`grouped`]).
const EFFECT_GROUPS: [(&str, &[&str]); 5] = [
    ("Light and shadow", &["raytracing", "lighting", "shadows", "hillshade", "cloudshade", "contact", "ao", "skylight", "bounce", "pbr", "shafts", "litair", "air", "bloom", "ssr", "nightlights", "filmic", "lightning"]),
    ("Ground and grass", &["ground", "closeup", "tiling", "relief", "smooth", "grass", "wind", "ruts", "gouges", "distance", "far", "impostors"]),
    ("Dirt and mud", &["dust", "roost", "mud", "heat"]),
    ("Bikes and scenery", &["bikes", "curves", "flap", "ease", "helmet", "scenery", "cinematic"]),
    ("Speed and sharpness", &["dynamic", "reuse", "fsr", "sgsr", "supersample", "deband", "menus"]),
];

/// Two switches doing one job, shown as one choice of three: off, the
/// first alone, or both. The first's name, the second's, the choice's
/// name, its three words and what it does.
const PAIRS: [(&str, &str, &str, [&str; 3], &str); 2] = [
    (
        "ao",
        "gtao",
        "Ambient occlusion",
        ["Off", "Standard", "Better"],
        "Corners and contacts darkened, as ambient light is. Better (GTAO) works it out from the horizon round each pixel: deeper in creases and corners, cleaner round edges, for a little more frame rate.",
    ),
    (
        "mud",
        "grime",
        "Mud on bikes and riders",
        ["Off", "Quick caking", "Builds up slowly"],
        "Mud and spray on the bikes and riders. Quick caking: mud cakes on fully in a few minutes, as before. Builds up slowly: dirt the colour of the track creeps up the bike and rider lap by lap, another rider's roost spatters your front and a crash scuffs your side; wet tracks cake on faster. Looks only.",
    ),
];

/// [`EFFECT_GROUPS`], with any switch in none (a new one) in the last.
fn grouped() -> Vec<(&'static str, Vec<&'static str>)> {
    let shown = |n: &str| n == "grade" || EFFECT_GROUPS.iter().any(|g| g.1.contains(&n)) || PAIRS.iter().any(|p| p.1 == n);
    let rest: Vec<_> = UPGRADES.iter().map(|u| u.0).filter(|n| !shown(n)).collect();
    let last = EFFECT_GROUPS.len() - 1;
    EFFECT_GROUPS
        .iter()
        .enumerate()
        .map(|(i, g)| (g.0, g.1.iter().copied().chain(if i == last { rest.clone() } else { vec![] }).collect()))
        .collect()
}

/// Inside Advanced: the picture's settings, then the effects by group.
fn advanced_graphics(ui: &mut egui::Ui, s: &mut Settings) {
    use look::Choice;
    let at = |name: &str| UPGRADES.iter().position(|u| u.0 == name);
    ui.add_space(4.0);
    look::label(
        ui,
        "Anti-aliasing",
        "MSAA smooths the edges of models and ground. SMAA finds the edges in the finished picture and smooths them: crisp and very light. TAA blends each frame with the ones before, so billboards, leaves and fences hold still too, and sharpens a scene drawn below 100%.",
    );
    let current = ANTIALIASING.iter().find(|a| a.0 == s.antialiasing).map_or("msaa4", |a| a.0);
    let choices: Vec<_> = ANTIALIASING
        .iter()
        .map(|a| Choice::new(a.0, if a.0 == "taa" { "TAA" } else { a.1 }).hover(match a.0 {
            "off" => "None: the fastest, the roughest edges.",
            "smaa" => "SMAA: finds the edges in the finished picture and smooths them, leaves and fences included. Crisp, never blurry, and very light: the best choice on a laptop.",
            "taa" => "Temporal: steadier and about as fast as MSAA 2×; a little softer.",
            _ => "Each step up costs frame rate, most with ray tracing.",
        }))
        .collect();
    if let Some(a) = look::segmented(ui, current, &choices) {
        s.antialiasing = a.into();
    }
    ui.add_space(6.0);
    let about = "How big the 3D scene is drawn, as a share of the screen; the menus and race display stay sharp. The biggest cost to frame rate, ray tracing most of all.";
    let named = look::label(ui, "Scene resolution", about);
    let mut auto = s.resolution == "auto";
    let mut pct = s.resolution.trim_end_matches('%').parse::<u32>().unwrap_or(100);
    ui.horizontal(|ui| {
        if look::switch(ui, &mut auto).on_hover_text("The quality's own scene size. Turn it off to pick a share of the screen.").changed() {
            s.resolution = if auto { "auto".into() } else { format!("{pct}%") };
        }
        ui.label(egui::RichText::new("Auto").family(look::bold_family()));
        ui.label(look::weak(format!("the quality's own: {}", s.quality.most_pixels())));
    });
    ui.add_enabled_ui(!auto, |ui| {
        if ui
            .add(egui::Slider::new(&mut pct, 50..=100).suffix("%").trailing_fill(true))
            .labelled_by(named)
            .on_hover_text("How big the 3D scene is drawn, as a share of the screen. Lower is faster.")
            .changed()
        {
            s.resolution = format!("{pct}%");
        }
    });
    ui.add_space(6.0);
    let named = look::label(ui, "Ground detail", "How strongly the grain of the photo ground shows.");
    let mut detail = (s.detail * 100.0).round() as u32;
    if ui
        .add(egui::Slider::new(&mut detail, 0..=100).suffix("%").trailing_fill(true))
        .labelled_by(named)
        .on_hover_text("How strongly the grain of the photo ground shows.")
        .changed()
    {
        s.detail = detail as f32 / 100.0;
    }
    // Ray tracing takes the place of the sun's shadows, so it needs those.
    let shadows = at("shadows").is_some_and(|i| s.upgrades[i]);
    let width = ((ui.available_width() - 16.0) / 3.0).floor();
    for (group, names) in grouped() {
        ui.add_space(10.0);
        ui.label(egui::RichText::new(group).size(15.5).family(look::bold_family()));
        ui.add_space(2.0);
        // The pairs first, each across the whole width, then the switches.
        for p in PAIRS.iter().filter(|p| names.contains(&p.0)) {
            let (Some(i), Some(j)) = (at(p.0), at(p.1)) else { continue };
            let level = match (s.upgrades[i], s.upgrades[j]) {
                (false, _) => 0,
                (true, false) => 1,
                (true, true) => 2,
            };
            let choices: Vec<_> = p.3.iter().enumerate().map(|(k, w)| Choice::new(k, *w).hover(p.4)).collect();
            if let Some(k) = look::choice_tile(ui, p.2, p.4, level, &choices, width * 3.0 + 16.0) {
                s.upgrades[i] = k > 0;
                s.upgrades[j] = k == 2;
            }
        }
        let switches: Vec<&str> = names.iter().copied().filter(|n| !PAIRS.iter().any(|p| p.0 == *n)).collect();
        for row in switches.chunks(3) {
            ui.horizontal_top(|ui| {
                for &n in row {
                    let Some(i) = at(n) else { continue };
                    let enabled = n != "raytracing" || shadows;
                    ui.add_enabled_ui(enabled, |ui| {
                        let mut about = effect_about(n).to_string();
                        if n == "raytracing" {
                            about += " Needs Sun shadows on, and a graphics card that can trace rays (NVIDIA RTX, AMD RX 6000 or newer); on others the usual look shows.";
                        }
                        look::switch_row(ui, &mut s.upgrades[i], UPGRADES[i].1, &about, width);
                    });
                }
            });
        }
    }
}

/// Whether the effects, anti-aliasing and scene resolution in `s` are just
/// what preset `q` sets.
fn is_preset(s: &Settings, q: Quality) -> bool {
    // The colour grade is the colour look's, apart from the presets.
    s.antialiasing == q.antialiasing() && s.resolution == "auto" && UPGRADES.iter().zip(&s.upgrades).all(|(u, on)| u.0 == "grade" || *on == q.has(u.0))
}

/// The preset `s` is: the one picked, or another it was changed to match;
/// none when it is the player's own mix (Custom).
fn preset_of(s: &Settings) -> Option<Quality> {
    if is_preset(s, s.quality) {
        return Some(s.quality);
    }
    Quality::ALL.into_iter().find(|&q| is_preset(s, q))
}

/// What the Auto preset does, for its hover text.
const AUTO_TEXT: &str = "Auto: each time the game starts it looks at your graphics card and screen and picks Low, Medium or High to keep the racing smooth. While you race it also draws the 3D scene a little smaller if frames start coming late, and sharp again once they keep up (the menus and race display stay sharp). If even that is not enough it turns the costliest effects off a step at a time, and gives them back once there is time to spare. Change any setting below to choose yourself.";

/// What Auto picked when the game last started, and for which card, as
/// the game left it in `auto-graphics.txt`.
fn auto_last() -> Option<(String, String)> {
    let text = std::fs::read_to_string(settings::user_dir().join("auto-graphics.txt")).ok()?;
    let get = |k: &str| text.lines().find_map(|l| l.strip_prefix(k).map(str::trim).map(String::from));
    let q = get("quality=")?;
    let q = Quality::ALL.into_iter().find(|x| x.name() == q).map_or(q, |x| x.label().to_string());
    Some((q, get("card=").unwrap_or_else(|| "graphics card".into())))
}

/// A line on what each effect ([`UPGRADES`]) does, for its switch.
fn effect_about(name: &str) -> &'static str {
    match name {
        "lighting" => "Light worked out for every pixel, with bumps and highlights.",
        "shadows" => "Every object casts a shadow from the sun.",
        "distance" => "The whole track drawn, fading into haze.",
        "bloom" => "Bright lights and the sun glow softly.",
        "ao" => "Corners and contacts darkened, as ambient light is.",
        "gtao" => "A truer ambient occlusion, from the horizon round each pixel: deeper in creases and corners, cleaner round edges. Needs Ambient occlusion on.",
        "contact" => "A thin, soft shadow right where tyres, boots and props touch the ground, finer than the sun's shadows can draw.",
        "ssr" => "In the rain, puddles and wet ground mirror the bikes, riders and trees on screen. Off when ray tracing draws the reflections.",
        "skylight" => "The sky's light worked out over the land when a track loads: a little dimmer in dips, under banks and between hills.",
        "pbr" => "Materials lit as real ones are, as modern games do: metal and paint, rough and smooth surfaces, fine bumps and dents from their maps, and the sky and sun reflected in them. The free art uses it fully; the original's models only take the sky's light round about, gently, keeping their look.",
        "dynamic" => "Keeps the game smooth: when a busy moment is more than the graphics card can draw in time, the 3D scene is drawn a little softer until it can keep up again, instead of stuttering or dropping to half the frame rate. While the card keeps up you see the preset's full sharpness. The menus and race display always stay sharp.",
        "filmic" => "With the free graphics: colours shaded as a film camera would, so bright skies and sunlit metal roll off softly to white instead of clipping, and shadows keep a gentle depth. The original game's art keeps its own colours.",
        "air" => "The haze over distant land behaves like real air: it glows a little brighter and warmer looking toward the sun, thins higher up so far hilltops stand clearer, and cools far hills a touch. Open-air tracks only.",
        "nightlights" => "Only when the time of day is set to Night: a stadium is lit by its own lamp banks high under the roof. The floor, bikes and riders are lit from above, each bank casting a soft shadow, and the lamps glow. Off, a stadium at night keeps its daytime light.",
        "ground" => "The ground re-made from photo materials.",
        "grass" => "Grass growing on the grassy ground near you, swaying in the wind and pushed aside as bikes ride through it. With the Enhanced+ preset it grows thicker and taller, on drier verges too, and the wind rolls across it in waves.",
        "smooth" => "The hills round you smoothed, not faceted.",
        "dust" => "Soft clouds of dust the colour of the ground behind the bikes: thicker when you pull hard or spin, a ring of it when you land a jump, and on a dry track a thin haze that hangs and drifts on the wind. The clouds are lit by the sun and cast shadows. Fewer, bigger puffs on Low and Medium, so it stays light on frame rate (Steam Deck included).",
        "roost" => "Real roost: while the back tyre spins (or you pull hard, or slide through a turn) it throws a low jet of fine grit, crumbs and a few clods out from under it, with a brown plume of dirt hanging behind. The harder it spins, the more it throws. It all falls fast. Only on dirt; mud in the rain. Replaces the original's tiny dirt specks. Light on frame rate, and fewer pieces on Low.",
        "mud" => "Mud and spray caking bikes and riders.",
        "curves" => "The original game's low-poly riders, bikes, podium and round props (hay bales, barrels, tyres) drawn with gently curved surfaces, so helmets, tyres and fenders lose their flat facets and jagged outlines. Hard edges stay sharp, and the models' own shapes are kept: it only rounds off between their points. Worked out as a track loads; costs a little on a slower computer. The free graphics' models are already round, so they stay as they are.",
        "cloudshade" => "Soft, faint shadows of clouds drift slowly across the land on open-air tracks, as on a real summer day: the sun dims a little where one passes over, hills and riders alike. Fainter when it's overcast, none at night or indoors. Costs next to nothing.",
        "reuse" => "Ambient occlusion and bounce light are worked out a part at a time, each frame finishing what the last one started, and blended over a few frames. Looks the same, costs a third as much, so laptops and the browser get the better ambient occlusion and bounce light too. Works with TAA (used in the browser and on Medium); without it the full shading is drawn. Costs nothing: it saves frame rate.",
        "deband" => "Smooths out the faint stripes (banding) you can see in a clear sky, haze or dark shade, by adding noise far too fine to notice before the picture goes to the screen. Costs nothing.",
        "menus" => "The original menus' pictures, icons and lettering (from your own MM2 files or the demo) scaled up as they load with an edge-aware pixel-art filter (xBR), so their stair-stepped edges come out smooth on a big screen instead of blocky. Nothing is redrawn or downloaded and the colours stay the same: only the edges are rounded off. Costs nothing while you play. The new look menus are already sharp and don't change.",
        "tiling" => "Grass, dirt and rock no longer show the same pattern repeating across a field. The texture is laid in small patches, each turned and shifted its own way and blended at the edges. Costs next to nothing.",
        "hillshade" => "Hills shade the land past where the normal shadows reach, so at sunrise and sunset whole valleys sit in the shade of the hills round them. Worked out once as the track loads (and again if the sun moves), so it costs next to nothing while you ride.",
        "sgsr" => "Qualcomm's Snapdragon Game Super Resolution: when the 3D scene is drawn smaller than the screen, it stretches it back up along its edges in one light pass, in place of FSR's two. A little less sharp than FSR, faster on laptops. On with Low and in the browser.",
        "gouges" => "A rider and bike that go down leave a scuffed groove in the dirt where they slide, as tyres leave ruts. Needs Tyre marks and ruts. Costs next to nothing.",
        "relief" => "The dirt, stones and ruts near the bike get real depth: they hide behind each other as you look across them, instead of looking painted flat. Only close to the camera. Costs a little, so High and up.",
        "impostors" => "Far-off trees are drawn from pictures of their own 3D model taken from many sides, so they still look round and solid from any angle instead of a flat card. Pictures taken once as the track loads. Can even save frame rate.",
        "heat" => "Hot air from each bike's exhaust gently bends what is behind it, as on a warm day: rising over a bike standing still, streaming back behind a moving one. The bike itself stays sharp. Only near the camera, fainter in the rain. Costs next to nothing.",
        "ease" => "The rider's body and the bars swing smoothly into a turn and back out of it, as a real rider's do, instead of jumping with each tap of the keys, and the rider bends at the knees and elbows to soak up a jump's landing, more the harder it lands. Looks only, the riding is the same. Costs nothing.",
        "helmet" => "You see from your own eyes inside the helmet in the Helmet Cam (F1): your gloves on the bars, the head steady with the horizon nearly level, looking a little into the turns, a touch wider at speed, the goggles' edge faint round the view. Only the camera, the riding is the same. Costs nothing.",
        "flap" => "The rider's jersey and pants flap in the wind as you ride, more the faster you go: pressed flat on the side facing the wind, billowing at the back, under the arms and on the sleeves, the way the air really comes from (sliding, jumping, crashing). Still when stopped; helmet, gloves and boots stay put. Looks only, the riding is the same. Costs next to nothing.",
        "lightning" => "In a rain race, now and then a flash of lightning lights up the sky and the track for a moment. Only when it rains, on open-air tracks. Costs nothing.",
        "grime" => "Dirt builds up very slowly on the bikes and riders through a race, the colour of the track you ride: a light dust on the wheels and lower bike first, creeping up the boots and legs lap by lap. Riding in another rider's roost spatters your front, a crash scuffs dirt up your side, and wet tracks cake on mud much faster. Takes the place of the quicker mud caking. Looks only, light on frame rate.",
        "bikes" => "Shiny paint and metal, and smoother riders.",
        "shafts" => "Beams of sunlight past hills, trees and riders.",
        "cinematic" => "Replays filmed as through a lens.",
        "ruts" => "Where the bikes ride, tyre marks press into the dirt and build up lap by lap: a line ridden once is a faint mark, the racing line sinks into dark, damp ruts with loose dirt pushed up beside them, and the grass wears away. Only drawn: the ground you ride is the original's, so the riding doesn't change. Each player's game draws its own, in races, online and in replays.",
        "scenery" => "Props along the course, a paddock and a crowd.",
        "grade" => "A bolder look: colour, contrast, a vignette.",
        "raytracing" => "Truer shadows, light shafts and reflections, traced as rays.",
        "supersample" => "For a strong graphics card: the 3D scene is drawn with more pixels than your screen has (up to 4K's worth, at most twice across) and shrunk to fit, so the edges of fences, trees, bikes and far hills are as clean as they can be and fine detail doesn't shimmer. The colours and light don't change. Costs up to four times the work on a 1080p screen; nothing extra on a 4K one.",
        "bounce" => "Sunlight bouncing off the ground and walls, as it does in real life: sunlit dirt throws a soft warm light into the shaded side of the bike and rider, and onto walls and banks close by, and pale corners don't go as dark as dark ones. Subtle, worked out on screen each frame. Costs a little on a slower graphics card.",
        "fsr" => "AMD FidelityFX Super Resolution (FSR 1): when the 3D scene is drawn smaller than your screen (Resolution below 100%, or Auto on a big screen), it is stretched up along its edges and gently sharpened, so it looks close to full sharpness instead of soft. With TAA (best), it rebuilds the picture from several frames the way FSR 2 does, which is sharper still. A big help on laptops: pick 67% or 75% for the speed with most of the sharpness. Does nothing at 100% without TAA.",
        "closeup" => "Near your wheels the ground is real photo dirt, with clods, stones and grain, instead of the original's painted texture stretched and smeared up close. Further off the painted ground shows as before. Needs Detailed ground on. Costs next to nothing.",
        "wind" => "A breezy day: gusts roll across the 3D grass in waves and the trees sway a little more. Costs next to nothing.",
        "litair" => "Sunlight in the air near the ground: a faint glow where the sun lights it and darker streaks where hills, trees and riders shade it, so beams of light show through the trees, strongest looking toward the sun. Faint on these presets, plain on Enhanced+. Costs some frame rate, so it's off on Low and Medium.",
        "far" => "The 3D grass reaches half as far again, the smoothed hills round you about twice as far, and the sun's shadows keep going nearly twice as far before fading, so more of the view looks finished. Close up nothing changes. Takes effect from the next track loaded.",
        _ => "",
    }
}

/// A line on each colour look ([`settings::LOOKS`]), for its hover.
fn look_about(name: &str) -> &'static str {
    match name {
        "original" => "The colours exactly as drawn, no grade.",
        "bold" => "Richer colour, a little more contrast and slightly darker corners.",
        "warm" => "A late-afternoon feel: sunlit parts a touch golden, the shade lifted a little so it isn't black. Gentle, not an orange filter.",
        "overcast" => "A soft grey day: a little less colour and contrast, with a cool tint in the shade.",
        _ => "",
    }
}

/// "1920 × 1080 (Full HD 1080p)", or just the size when it has no name.
fn size_text((w, h): (u32, u32)) -> String {
    let name = SHAPES.iter().flat_map(|s| s.2).find(|z| (z.0, z.1) == (w, h)).map_or("", |z| z.2);
    match name {
        "" => format!("{w} × {h}"),
        _ => format!("{w} × {h} ({name})"),
    }
}

/// What a quality preset sets, for its hover text.
fn preset_text(q: Quality) -> String {
    let effects = match q {
        Quality::Low => "without ambient occlusion, light shafts, smooth hills, bounce light, replay blur or 3D grass",
        Quality::Medium => "without light shafts, smooth hills or bounce light, with TAA rebuilding the scene at the screen's sharpness",
        Quality::RayTraced => "High's effects with ray tracing (needs a graphics card that can trace rays)",
        Quality::High => "every effect that's on unless changed",
        Quality::Ultra => "every effect but ray tracing",
        Quality::Max => "for the strongest graphics cards: Ultra's effects drawn finer, the scene supersampled (drawn with more pixels than the screen and shrunk to it) and the grass, smooth hills and shadows reaching further; the same light and colours as High",
        Quality::NextGen => "Enhanced turned up, bolder than the rest: thicker sunlit air you can see shafts of light in, thick grass blowing in waves of wind, trees plainly moving, photo dirt sharp right up to your wheels, the real sky with clouds, bounce light, a soft glow round bright light, and glossier bikes. Heavy: for a strong graphics card. If frames come late it draws softer and sets effects aside, so a laptop gets what it can",
    };
    let msaa = ANTIALIASING.iter().find(|a| a.0 == q.antialiasing()).map_or("", |a| a.1);
    // Past 1440p each pixel is small enough that 4x looks the same, for
    // half the work (mm2-viewer graphics::fit_screen).
    let msaa = if q == Quality::Ultra { format!("{msaa} (4× on screens bigger than 1440p)") } else { msaa.to_string() };
    format!("{}: {effects}; anti-aliasing {msaa}; scene resolution {}.", q.label(), q.most_pixels())
}

#[cfg(test)]
mod shots {
    use super::*;

    /// Every effect shows once under Advanced: in a group, or with its pair.
    #[test]
    fn every_effect_shows_once() {
        let shown: Vec<&str> = grouped().into_iter().flat_map(|g| g.1).chain(PAIRS.iter().map(|p| p.1)).collect();
        for u in UPGRADES.iter().filter(|u| u.0 != "grade") {
            assert_eq!(shown.iter().filter(|&&n| n == u.0).count(), 1, "{}", u.0);
        }
        assert!(shown.iter().all(|n| UPGRADES.iter().any(|u| u.0 == *n)));
        // The quality row stands for every preset.
        assert!(Quality::ALL.iter().all(|&q| TIERS.contains(&tier(q))));
    }

    /// The popular tracks' list with the mouse resting on one, from the
    /// list at `MM2_TRACKPACK_URL`, drawn into `MM2_SHOTS`.
    #[test]
    #[ignore]
    fn popular_hover_shot() {
        use egui_kittest::kittest::Queryable;
        let dir = std::env::var("MM2_SHOTS").expect("MM2_SHOTS: where to draw it");
        let mut s = Settings::default();
        s.game = Some("C:/Games/Motocross Madness 2/GAME".into());
        let mut l = Launcher::with(s, Err("built from source".into()));
        l.page = Page::Tracks;
        l.tracks.error = Some("(not fetched in this picture)".into());
        l.tracks.popular = Some(tracks::popular().expect("the list"));
        let (width, height) = (1200.0, 1100.0);
        let mut h = egui_kittest::Harness::builder()
            .with_size([width + 16.0, height + 16.0])
            .with_theme(egui::Theme::Light)
            .with_context_setup(|ctx| look::apply(ctx))
            .build_ui_state(|ui, l: &mut Launcher| l.draw(ui), l);
        h.step();
        h.get_by_label_contains("Who made them").click();
        h.step();
        h.step();
        h.get_by_label_contains("Hawaiian Punch").hover();
        for _ in 0..100 {
            h.step();
            std::thread::sleep(Duration::from_millis(50));
        }
        let image = h.render().expect("render");
        let image = image::imageops::crop_imm(&image, 8, 8, width as u32, height as u32).to_image();
        image.save(format!("{dir}/tracks_hover.png")).expect("save");
    }

    /// The Tracks page's shared skins and mods card, its Share yours
    /// open, from a test server (`MM2_SHARED_SERVER`, such as a local
    /// `wrangler dev`) and a copy of a game folder (`MM2_TEST_GAME`),
    /// drawn into `MM2_SHOTS`.
    #[test]
    #[ignore]
    fn library_shot() {
        use egui_kittest::kittest::Queryable;
        let var = |k: &str| std::env::var(k).unwrap_or_else(|_| panic!("set {k}"));
        let dir = var("MM2_SHOTS");
        let mut s = Settings::default();
        s.game = Some(var("MM2_TEST_GAME").into());
        s.more.leaderboard_url = var("MM2_SHARED_SERVER");
        let mut l = Launcher::with(s, Err("built from source".into()));
        l.page = Page::Tracks;
        l.tracks.error = Some("(not fetched in this picture)".into());
        l.tracks.popular_error = Some("(not fetched in this picture)".into());
        let (width, height) = (1200.0, 3400.0);
        let mut h = egui_kittest::Harness::builder()
            .with_size([width + 16.0, height + 16.0])
            .with_theme(egui::Theme::Light)
            .with_context_setup(|ctx| look::apply(ctx))
            .build_ui_state(|ui, l: &mut Launcher| l.draw(ui), l);
        for _ in 0..40 {
            h.step();
            std::thread::sleep(Duration::from_millis(50));
        }
        h.get_by_label_contains("Share yours").click();
        for _ in 0..40 {
            h.step();
            std::thread::sleep(Duration::from_millis(50));
        }
        let image = h.render().expect("render");
        let image = image::imageops::crop_imm(&image, 8, 8, width as u32, height as u32).to_image();
        image.save(format!("{dir}/tracks_library.png")).expect("save");
    }

    /// The Tracks page's classic tracks card, on 2000's Nationals, drawn
    /// into `MM2_SHOTS`.
    #[test]
    #[ignore]
    fn classics_shot() {
        let dir = std::env::var("MM2_SHOTS").expect("MM2_SHOTS: where to draw it");
        let mut s = Settings::default();
        s.game = Some("C:/Games/Motocross Madness 2/GAME".into());
        let mut l = Launcher::with(s, Err("built from source".into()));
        l.page = Page::Tracks;
        l.tracks.error = Some("(not fetched in this picture)".into());
        l.tracks.popular_error = Some("(not fetched in this picture)".into());
        l.tracks.classic_search = "chatta".into();
        let (width, height) = (1200.0, 1100.0);
        let mut h = egui_kittest::Harness::builder()
            .with_size([width + 16.0, height + 16.0])
            .with_theme(egui::Theme::Light)
            .with_context_setup(|ctx| look::apply(ctx))
            .build_ui_state(|ui, l: &mut Launcher| l.draw(ui), l);
        for _ in 0..10 {
            h.step();
        }
        let image = h.render().expect("render");
        let image = image::imageops::crop_imm(&image, 8, 8, width as u32, height as u32).to_image();
        image.save(format!("{dir}/tracks_classics.png")).expect("save");
    }

    /// The Play page's starter set card for a Free Pack player, from the
    /// list at the trackpack's URL, drawn into `MM2_SHOTS`.
    #[test]
    #[ignore]
    fn starter_shot() {
        let dir = std::env::var("MM2_SHOTS").expect("MM2_SHOTS: where to draw it");
        let mut s = Settings::default();
        s.free_graphics = true;
        s.freepack = Some("C:/Users/rider/AppData/Roaming/mm2/FreePack".into());
        let mut l = Launcher::with(s, Err("built from source".into()));
        l.tracks.popular = Some(tracks::popular().expect("the list"));
        let (width, height) = (1200.0, 1000.0);
        let mut h = egui_kittest::Harness::builder()
            .with_size([width + 16.0, height + 16.0])
            .with_theme(egui::Theme::Light)
            .with_context_setup(|ctx| look::apply(ctx))
            .build_ui_state(|ui, l: &mut Launcher| l.draw(ui), l);
        h.run();
        let image = h.render().expect("render");
        let image = image::imageops::crop_imm(&image, 8, 8, width as u32, height as u32).to_image();
        image.save(format!("{dir}/play_starter.png")).expect("save");
    }

    /// Draws each page into the folder `MM2_SHOTS`, to look at:
    /// `MM2_SHOTS=dir cargo test -p mm2-launcher shots -- --ignored`.
    #[test]
    #[ignore]
    fn shots() {
        let dir = std::env::var("MM2_SHOTS").expect("MM2_SHOTS: where to draw the pages");
        for (name, page, enhanced, height) in [
            ("play", Page::Play, true, 1300.0),
            ("graphics", Page::Graphics, true, 1000.0),
            ("graphics_ai", Page::Graphics, true, 1000.0),
            ("graphics_advanced", Page::Graphics, true, 2300.0),
            ("graphics_nextgen", Page::Graphics, true, 900.0),
            ("graphics_original", Page::Graphics, false, 760.0),
            ("updates", Page::Updates, true, 760.0),
            ("extras", Page::Extras, true, 3100.0),
            ("graphics_small", Page::Graphics, true, 520.0),
            ("graphics_custom", Page::Graphics, true, 520.0),
            ("graphics_auto", Page::Graphics, true, 520.0),
            ("play_full", Page::Play, true, 1300.0),
            ("play_free", Page::Play, true, 1300.0),
            ("play_free_new", Page::Play, true, 1300.0),
            // A first start with no game yet: the CD picker and the demo.
            ("play_new", Page::Play, true, 1300.0),
            // After Change: the ways to play again, with the game set up.
            ("play_change", Page::Play, true, 1300.0),
            // The window as it opens, and a Steam Deck's screen.
            ("window", Page::Play, true, 675.0),
            ("deck", Page::Play, true, 800.0),
            // Last: its spinner can keep the harness from settling.
            ("tracks", Page::Tracks, true, 760.0),
        ] {
            let width = match name {
                n if n.ends_with("small") => 760.0,
                "deck" => 1280.0,
                _ => 1200.0,
            };
            let custom = name.ends_with("custom");
            let mut s = Settings::default();
            s.enhanced = enhanced;
            s.game = (name != "play_new").then(|| "C:/Games/Motocross Madness 2/GAME".into());
            s.quality = Quality::RayTraced;
            s.auto = name == "graphics_auto" || name == "graphics";
            s.fullscreen = name == "play_full";
            s.free_graphics = name.starts_with("play_free");
            if name == "play_free" || name == "play" {
                s.freepack = Some("C:/Users/rider/AppData/Roaming/mm2/FreePack".into());
            }
            s.antialiasing = "taa".into();
            s.resolution = "75%".into();
            s.time = "night".into();
            for (u, on) in UPGRADES.iter().zip(s.upgrades.iter_mut()) {
                *on = Quality::RayTraced.has(u.0);
            }
            // A first-game folder to show (`MM2_SHOTS_MM1`), on the Play page.
            if name == "play" {
                s.more.mm1_folder = std::env::var("MM2_SHOTS_MM1").unwrap_or_default();
            }
            if page == Page::Extras {
                s.more.leaderboards = true;
                s.more.leaderboard_url = "https://laps.example.org".into();
            }
            if name == "graphics_nextgen" {
                s.quality = Quality::NextGen;
                s.antialiasing = "taa".into();
                s.resolution = "auto".into();
                for (u, on) in UPGRADES.iter().zip(s.upgrades.iter_mut()) {
                    *on = Quality::NextGen.has(u.0);
                }
            }
            if custom {
                // Changed from the preset: Custom.
                s.antialiasing = "msaa4".into();
            }
            // The Advanced section open, in its picture.
            if name == "graphics_advanced" {
                std::env::set_var("MM2_SHOTS_ADVANCED", "1");
            } else {
                std::env::remove_var("MM2_SHOTS_ADVANCED");
            }
            let mut l = Launcher::with(s, Err("built from source".into()));
            l.page = page;
            l.choosing = name == "play_change";
            // The bikes and riders part-way through sharpening.
            if name == "graphics_ai" {
                l.settings.ai_bikes = true;
                l.settings.ai_signs = true;
                let p = freepack::Progress::default();
                *p.stage.lock().unwrap() = "Sharpening signs…".into();
                p.total.store(90, Ordering::Relaxed);
                p.done.store(12, Ordering::Relaxed);
                l.ai_job = Some(Arc::new(p));
            }
            // Linux: the Add to Steam button, not yet pressed.
            l.steam = steam::State::NotAdded;
            // No listing fetched from the net.
            l.tracks.error = Some("(not fetched in this picture)".into());
            // The popular tracks from a saved list (`MM2_SHOTS_POPULAR`).
            l.tracks.popular = std::env::var("MM2_SHOTS_POPULAR")
                .ok()
                .and_then(|f| std::fs::read_to_string(f).ok())
                .and_then(|t| tracks::parse_popular(&t, "https://example.org/trackpack/index.json").ok());
            if l.tracks.popular.is_none() {
                l.tracks.popular_error = Some("(not fetched in this picture)".into());
            }
            // The harness draws in a frame with an 8 px margin round it:
            // 16 px more each way, cut off after, is the window's own.
            let mut h = egui_kittest::Harness::builder()
                .with_size([width + 16.0, height + 16.0])
                // As on a Windows set to light mode, where the launcher
                // must look the same.
                .with_theme(egui::Theme::Light)
                .with_context_setup(|ctx| look::apply(ctx))
                .build_ui_state(|ui, l: &mut Launcher| l.draw(ui), l);
            h.run();
            let image = h.render().expect("render");
            let image = image::imageops::crop_imm(&image, 8, 8, width as u32, height as u32).to_image();
            image.save(format!("{dir}/{name}.png")).expect("save");
        }
    }
}

/// What "Your own intro video" does, for its hover and note.
const ABOUT_INTRO: &str = "Plays a video of your own in place of the original intro movie when the game starts, for example a remastered copy of the intro that you have. Pick an MP4 file with H.264 video (the most common kind, which most video tools save). It stays on your computer and is never uploaded or shared. A click or a key skips it, as with the original, and the game's own Intro Movie option still turns the intro off. If the file can't be played, the original intro plays instead (or none with the free version). A 4K video needs a fast computer: if yours can't keep up, it skips frames to stay in time with the sound, and a 1440p or 1080p copy plays more smoothly. Off unless you pick one.";

/// The Extras' "Your own intro video": a file picked, or none.
const ABOUT_MM1: &str = "Found by itself when your own Motocross Madness (the first game, 1998) is installed in the usual place or sits beside your MM2 folder; otherwise choose its folder, a zip or CD image of it, or add-on track zips. Nothing changes for players without it. Its tracks then show in the race lists with (MM1) after their names, on the first game's own ground, textures and course: Nationals, the Canyon Country tracks with the Nationals, the waypoint races as Baja, the quarries as Stunt Quarries, and the season's Supercross tracks in MM2's Big Dome. Its bike and rider are added to the bike and outfit lists too (MM1 Bike 1 to 12 and MM1 Rider 1 to 12, numbered as the first game's menus had them), riding with MM2's handling. Your files stay where they are and nothing is downloaded or sent anywhere. The first game's skies and stadiums are in its own formats, so these tracks borrow Voodoo Basin's sky and MM2's stadium.";

/// What "MM1 zip or CD…" takes, for its hover.
const ABOUT_MM1_ARCHIVE: &str = "Pick a .zip of your Motocross Madness (1998) folder, your MM1 CD's image (.iso, .bin/.cue, .img, .mdf/.mds or .nrg), a zip with the CD image in it, or add-on track zips (pick several at once). The game is found wherever its folder sits, even packed in the installer's cabinets. Only what the tracks, bike and riders need is copied next to your settings (about 230 MB for the full game); add-on tracks join the game's. Nothing is uploaded or downloaded.";

/// What "Get the free MM1 demo" does, for its hover.
const ABOUT_MM1_DEMO: &str = "Downloads Microsoft's free Motocross Madness (1998) trial version from the Internet Archive (19 MB), checks it, and unpacks what this game reads: its two tracks (a Nationals track and a stunt quarry, listed with (MM1) after their names), the bike and riders in all four colour sets (MM1 Bike 1 to 12, MM1 Rider 1 to 12) and the bike's engine sounds. They ride with MM2's handling. Nothing of the demo comes with OpenMCM2 itself. Got the full first game? Choose its folder instead for every track.";

/// Where a first-game install is looked for when none was picked, as the
/// game looks (crates/mm2-viewer/src/mm1_tracks.rs).
const MM1_INSTALLS: [&str; 4] = [
    "C:\\Program Files (x86)\\Microsoft Games\\Motocross Madness",
    "C:\\Program Files\\Microsoft Games\\Motocross Madness",
    "C:\\Program Files (x86)\\Motocross Madness",
    "C:\\Program Files\\Motocross Madness",
];

/// Whether `dir` is a first-game install: its game or its bike folder.
fn is_mm1(dir: &std::path::Path) -> bool {
    let has = |name: &str| {
        std::fs::read_dir(dir)
            .map(|rd| rd.filter_map(|e| e.ok()).any(|e| e.file_name().to_string_lossy().eq_ignore_ascii_case(name)))
            .unwrap_or(false)
    };
    has("mcm.exe") || has("sbike")
}

/// The first game's folder the game will use: the one picked, or else one
/// found by itself (in or beside the MM2 folder, or where Windows puts
/// it), with how many tracks it has. Looked for again only when the
/// folders change.
fn mm1_found(s: &Settings) -> Option<(std::path::PathBuf, bool, usize)> {
    type Found = Option<(std::path::PathBuf, bool, usize)>;
    thread_local! {
        static LAST: std::cell::RefCell<Option<((Option<std::path::PathBuf>, String), Found)>> = const { std::cell::RefCell::new(None) };
    }
    let key = (s.game.clone(), s.more.mm1_folder.clone());
    if let Some(hit) = LAST.with(|l| l.borrow().as_ref().filter(|(k, _)| *k == key).map(|(_, f)| f.clone())) {
        return hit;
    }
    let picked = !s.more.mm1_folder.is_empty();
    let dir = if picked {
        Some(std::path::PathBuf::from(&s.more.mm1_folder)).filter(|p| p.is_dir())
    } else {
        let mut places: Vec<std::path::PathBuf> = Vec::new();
        if let Some(game) = &s.game {
            for dir in [Some(game.as_path()), game.parent()].into_iter().flatten() {
                if let Ok(rd) = std::fs::read_dir(dir) {
                    let mut subs: Vec<_> = rd.filter_map(|e| e.ok().map(|e| e.path())).filter(|p| p.is_dir()).collect();
                    subs.sort();
                    places.extend(subs);
                }
            }
        }
        places.extend(MM1_INSTALLS.iter().map(std::path::PathBuf::from));
        places.into_iter().find(|p| is_mm1(p))
    };
    // Its tracks: the scenes in the folders under it (teraform's events).
    fn scenes(dir: &std::path::Path, depth: usize) -> usize {
        let Ok(rd) = std::fs::read_dir(dir) else { return 0 };
        rd.filter_map(|e| e.ok().map(|e| e.path()))
            .map(|p| {
                if p.is_dir() {
                    if depth > 0 { scenes(&p, depth - 1) } else { 0 }
                } else {
                    usize::from(p.extension().is_some_and(|e| e.eq_ignore_ascii_case("scn")))
                }
            })
            .sum()
    }
    let found = dir.map(|d| {
        let n = scenes(&d, 3);
        (d, picked, n)
    });
    LAST.with(|l| *l.borrow_mut() = Some((key, found.clone())));
    found
}

impl Launcher {
    /// The first Motocross Madness, for players who have it: where it
    /// was found, and a folder to pick if it wasn't.
    fn mm1_card(&mut self, ui: &mut egui::Ui, busy: bool) {
        use look::icon;
        let found = mm1_found(&self.settings);
        let on_demo = found.as_ref().is_some_and(|(d, _, _)| demo::is_mm1_demo(d));
        look::card(ui, icon::ICON_SPORTS_MOTORSPORTS, "Motocross Madness 1", |ui| {
            match &found {
                Some(_) if on_demo => {
                    look::status(ui, true, "MM1 demo ready: 2 tracks, marked (MM1)");
                    look::info(ui, "Playing with the free MM1 demo: its two tracks, the Nationals track and the stunt quarry, are in the race lists with (MM1) after their names, and its bike and riders are in the bike and outfit lists (MM1 Bike 1 to 12, MM1 Rider 1 to 12). Got the full game? Choose its folder for every track.");
                }
                Some((dir, picked, n)) => {
                    let how = if *picked { "Using your MM1" } else { "Found your MM1" };
                    look::status(ui, true, &format!("{how}: {n} tracks, marked (MM1)"));
                    look::info(ui, &format!("{how}: {n} of its tracks are in the race lists with (MM1) after their names, and its bike and riders are in the bike and outfit lists (MM1 Bike 1 to 12, MM1 Rider 1 to 12). Pick them in the game like any other.\n\n{ABOUT_MM1}"));
                    ui.add(egui::Label::new(look::weak(dir.display().to_string())).truncate()).on_hover_text(dir.display().to_string());
                }
                None => {
                    look::note(ui, "Add MM1's tracks, bike and riders.", &format!("Got the first Motocross Madness from 1998? Its tracks, bike and riders can join this game's lists. Install it in the usual place or beside your MM2 folder and it's found by itself, or choose its folder here.\n\n{ABOUT_MM1}"));
                }
            }
            ui.add_space(4.0);
            ui.horizontal_wrapped(|ui| {
                // No first game of their own: Microsoft's free 1998 demo.
                if found.is_none() || on_demo {
                    let can = !busy && !on_demo;
                    if ui
                        .add_enabled(can, egui::Button::new(look::with(icon::ICON_DOWNLOAD, "Get MM1 demo (19 MB)")))
                        .on_hover_text(ABOUT_MM1_DEMO)
                        .on_disabled_hover_text(if on_demo { "The MM1 demo is already here." } else { "Wait for the download that's running to finish." })
                        .clicked()
                    {
                        self.note = None;
                        self.mm1_download = Some(demo::install_mm1(settings::user_dir().join("MM1DEMO")));
                    }
                }
                // The demo, or a copy made from a zip or CD image: the
                // launcher's own, so it can go again.
                let copied = found.as_ref().is_some_and(|(d, _, _)| d == &settings::user_dir().join(mm1_import::GAME));
                if (on_demo || copied)
                    && ui
                        .add_enabled(!busy, egui::Button::new(if on_demo { "Remove the MM1 demo" } else { "Remove the MM1 copy" }))
                        .on_hover_text("Deletes the MM1 files copied here to free the space. Its tracks, bike and riders leave the lists; your saves and records stay, and your own zip or CD image isn't touched.")
                        .clicked()
                {
                    if let Some((dir, _, _)) = &found {
                        let _ = std::fs::remove_dir_all(dir);
                    }
                    self.settings.more.mm1_folder.clear();
                    let _ = self.settings.save();
                }
                let path = &mut self.settings.more.mm1_folder;
                let label = if found.is_some() && !on_demo { "Other folder…" } else { "MM1 folder…" };
                if ui.button(look::with(icon::ICON_DRIVE_FOLDER_UPLOAD, label)).on_hover_text(ABOUT_MM1).clicked() {
                    if let Some(d) = rfd::FileDialog::new().set_title("Your Motocross Madness (1998) folder, or its add-on tracks").pick_folder() {
                        *path = d.display().to_string();
                    }
                }
                if ui
                    .add_enabled(!busy, egui::Button::new(look::with(icon::ICON_DISC_FULL, "MM1 zip or CD…")))
                    .on_hover_text(ABOUT_MM1_ARCHIVE)
                    .on_disabled_hover_text("Wait for what's running to finish.")
                    .clicked()
                {
                    if let Some(files) = rfd::FileDialog::new()
                        .set_title("Your Motocross Madness (1998) zip or CD image, or add-on track zips")
                        .add_filter("Zip or CD image", &["zip", "iso", "bin", "cue", "img", "mdf", "mds", "nrg", "exe"])
                        .add_filter("All files", &["*"])
                        .pick_files()
                    {
                        self.note = None;
                        self.mm1_download = Some(mm1_import::import_all(files, settings::user_dir()));
                    }
                }
                let (packs, tracks) = mm1_import::addons(&settings::user_dir());
                if packs > 0
                    && ui
                        .add_enabled(!busy, egui::Button::new(format!("Remove add-ons ({tracks})")))
                        .on_hover_text(format!("Deletes the {tracks} add-on tracks unpacked here from {packs} zips. Your own zips aren't touched; your saves and records stay."))
                        .clicked()
                {
                    let _ = std::fs::remove_dir_all(settings::user_dir().join(mm1_import::ADDONS));
                }
                if !path.is_empty()
                    && !on_demo
                    && ui
                        .button("Auto-find")
                        .on_hover_text("Forgets the folder you chose. An MM1 installed in the usual place or beside your MM2 folder is still found. Your MM1 files are left where they are.")
                        .clicked()
                {
                    path.clear();
                }
            });
            if let Some(p) = &self.mm1_download {
                let total = p.total.load(Ordering::Relaxed).max(1);
                let done = p.done.load(Ordering::Relaxed);
                ui.add_space(6.0);
                ui.horizontal(|ui| {
                    ui.add(egui::ProgressBar::new(done as f32 / total as f32).show_percentage().desired_width(ui.available_width() - 90.0));
                    if ui.button("Cancel").clicked() {
                        p.cancel.store(true, Ordering::Relaxed);
                    }
                });
                let stage = p.stage.lock().unwrap().clone();
                ui.label(look::weak(if total > 1 << 20 { format!("{stage} {} of {} MB", done >> 20, total >> 20) } else { stage }));
            }
        });
    }
}

const ABOUT_TRUCKS: &str = "An add-on, off unless you turn it on. Monster Truck Madness 2 trucks go at the end of the bike list, as Monster Truck: NAME. Pick one and drive it in Practice or any race, on every track and stadium, with MTM2's own truck physics (its springs, tyres, gears and engine) and engine sounds. Race computer-driven trucks, or pick Truck Tag, Truck Soccer, Truck Freestyle or Summit Rumble in the race mode list. C (or the pad's D-pad up) changes the view, the cockpit first. The trucks come from your own MTM2 folder (with any fan trucks you added to it), the free MTM2 trial or the free trucks below. They stay on your computer and are never shared. Laps in a truck don't go on the leaderboards.";
const ABOUT_BIKE_RIVALS: &str = "When you drive a truck, the computer drives trucks against you (up to nine). Turn this on to race a truck against bikes instead. Moto-Tag, Dakar, split screen and online races always have bikes.";
const ABOUT_TRUCKS_TRIAL: &str = "Microsoft's free 1998 trial of Monster Truck Madness 2, downloaded from the Internet Archive (18 MB). Only its trucks, sounds and cockpit are kept: Executioner, Firestone, Snake Bite and Stinger, with MTM2's own engine sounds and cab view for every truck.";
const ABOUT_TRUCKS_FREE: &str = "Eight trucks made by Cale (HD Truck Pack 2.1, repainted), from the standalone pack of the MTM2 remake at openmtm2.github.io, used with his leave, and the pack's engine sounds (free recordings), used when you have no MTM2 sounds. Downloaded from their site (16 MB).";
const ABOUT_FREE_TRACKS: &str = "Seven Monster Truck Madness 2 tracks: Cliffside and Wake Up! by Winterkill, Gollypop by Oops, JDAK's Jaunt by JDAK, La Julia by Nrrivas, Lakebed Extreme by VJ and Zo0NeTTe EURO by ZooN. From the standalone pack of the MTM2 remake at openmtm2.github.io, used with their authors' leave. They join the Nationals list, marked MTM2, for trucks and bikes. Your computer builds them the first time that list opens. Laps on them don't go on the leaderboards. Downloaded from their site (47 MB).";

impl Launcher {
    /// The monster trucks add-on, on the first page until it's hidden:
    /// one button gets the free trucks, the next races one.
    fn new_trucks_card(&mut self, ui: &mut egui::Ui, busy: bool) {
        use look::icon;
        if settings::user_dir().join(TRUCKS_NO).is_file() {
            return;
        }
        let (trial, free, own) = trucks::found(&self.settings.more.mtm2_folder);
        let have = trial || free || own.is_some_and(|n| n > 0);
        let ready = self.can_play() && !busy && self.running.is_none();
        let (mut get, mut race, mut more, mut hide) = (false, false, false, false);
        look::card(ui, icon::ICON_SPORTS_MOTORSPORTS, "Monster trucks", |ui| {
            look::tag(ui, "New");
            look::note(ui, "Race them on any track, or play truck soccer, tag, freestyle and Summit Rumble.", ABOUT_TRUCKS);
            ui.add_space(4.0);
            ui.horizontal_wrapped(|ui| {
                let button = |i, text| egui::Button::new(egui::RichText::new(look::with(i, text)).color(look::ON_ACCENT)).fill(look::ACCENT);
                if have {
                    race = ui
                        .add_enabled(ready, button(icon::ICON_PLAY_CIRCLE, "Race a truck"))
                        .on_hover_text("Turns the add-on on and starts the game with a truck picked for you: open Single Race or Practice and go. The other trucks are at the end of the bike list, and the truck games are in the race mode list.")
                        .on_disabled_hover_text(if self.can_play() { "Wait for what's running to finish." } else { "Pick a way to play above first." })
                        .clicked();
                } else {
                    get = ui
                        .add_enabled(!busy, button(icon::ICON_DOWNLOAD, "Get free trucks (16 MB)"))
                        .on_hover_text(ABOUT_TRUCKS_FREE)
                        .on_disabled_hover_text("Wait for what's running to finish.")
                        .clicked();
                }
                more = ui
                    .button("More trucks and tracks")
                    .on_hover_text("The Tracks page: the free trucks, the MTM2 trial's trucks, your own MTM2 folder and seven free tracks.")
                    .clicked();
                hide = ui.button("Hide").on_hover_text("Hides this. Monster trucks are still on the Tracks page.").clicked();
            });
            self.trucks_progress(ui);
        });
        if get {
            self.note = None;
            self.trucks_download = Some(trucks::install_free());
        }
        if race {
            self.settings.more.monster_trucks = true;
            let _ = self.settings.save();
            self.saved = self.settings.clone();
            let ctx = ui.ctx().clone();
            self.play_with(&ctx, &["--in-truck"]);
        }
        if more {
            self.page = Page::Tracks;
        }
        if hide {
            let _ = std::fs::create_dir_all(settings::user_dir());
            let _ = std::fs::write(settings::user_dir().join(TRUCKS_NO), "hidden\n");
        }
    }

    /// How far the trucks' download is, with Cancel, while one runs.
    fn trucks_progress(&self, ui: &mut egui::Ui) {
        let Some(p) = &self.trucks_download else { return };
        let total = p.total.load(Ordering::Relaxed).max(1);
        let done = p.done.load(Ordering::Relaxed);
        ui.add_space(6.0);
        ui.horizontal(|ui| {
            ui.add(egui::ProgressBar::new(done as f32 / total as f32).show_percentage().desired_width(ui.available_width() - 90.0));
            if ui.button("Cancel").clicked() {
                p.cancel.store(true, Ordering::Relaxed);
            }
        });
        let stage = p.stage.lock().unwrap().clone();
        ui.label(look::weak(if total > 1 << 20 { format!("{stage} {} of {} MB", done >> 20, total >> 20) } else { stage }));
    }

    /// Monster Truck Madness 2 trucks to drive: the switch, the trucks
    /// found, and ways to get some.
    fn trucks_card(&mut self, ui: &mut egui::Ui, busy: bool) {
        use look::icon;
        let (trial, free, own) = trucks::found(&self.settings.more.mtm2_folder);
        let downloaded = trucks::count(&trucks::dir());
        let (tracks, some_tracks) = trucks::tracks_found();
        let total = downloaded + own.unwrap_or(0);
        look::card(ui, icon::ICON_SPORTS_MOTORSPORTS, "Monster trucks", |ui| {
            ui.checkbox(&mut self.settings.more.monster_trucks, "Monster trucks").on_hover_text(ABOUT_TRUCKS);
            ui.add_enabled(self.settings.more.monster_trucks, egui::Checkbox::new(&mut self.settings.more.bike_rivals, "Race trucks against bikes"))
                .on_hover_text(ABOUT_BIKE_RIVALS)
                .on_disabled_hover_text("Turn Monster trucks on first.");
            if total > 0 {
                look::status(ui, true, &format!("{total} trucks ready. Pick one in the bike list."));
            } else {
                look::note(ui, "No trucks yet.", ABOUT_TRUCKS);
            }
            if tracks {
                look::status(ui, true, "7 tracks ready. They're in the Nationals list.");
            }
            ui.add_space(4.0);
            ui.horizontal_wrapped(|ui| {
                if !free
                    && ui
                        .add_enabled(!busy, egui::Button::new(look::with(icon::ICON_DOWNLOAD, "Get free trucks (16 MB)")))
                        .on_hover_text(ABOUT_TRUCKS_FREE)
                        .on_disabled_hover_text("Wait for the download that's running to finish.")
                        .clicked()
                {
                    self.note = None;
                    self.trucks_download = Some(trucks::install_free());
                }
                if !trial
                    && ui
                        .add_enabled(!busy, egui::Button::new(look::with(icon::ICON_DOWNLOAD, "Get MTM2 trial trucks (18 MB)")))
                        .on_hover_text(ABOUT_TRUCKS_TRIAL)
                        .on_disabled_hover_text("Wait for the download that's running to finish.")
                        .clicked()
                {
                    self.note = None;
                    self.trucks_download = Some(trucks::install_trial());
                }
                if !tracks
                    && ui
                        .add_enabled(!busy, egui::Button::new(look::with(icon::ICON_DOWNLOAD, "Get free tracks (47 MB)")))
                        .on_hover_text(ABOUT_FREE_TRACKS)
                        .on_disabled_hover_text("Wait for the download that's running to finish.")
                        .clicked()
                {
                    self.note = None;
                    self.settings.more.monster_trucks = true;
                    self.trucks_download = Some(trucks::install_tracks());
                }
                let path = &mut self.settings.more.mtm2_folder;
                if ui
                    .button(look::with(icon::ICON_DRIVE_FOLDER_UPLOAD, if path.is_empty() { "MTM2 folder…" } else { "Other MTM2 folder…" }))
                    .on_hover_text("Your own Monster Truck Madness 2 folder (the one with POD.INI): its trucks and any fan trucks added to it. They're read where they are.")
                    .clicked()
                {
                    if let Some(d) = rfd::FileDialog::new().set_title("Your Monster Truck Madness 2 folder").pick_folder() {
                        *path = d.display().to_string();
                        self.settings.more.monster_trucks = true;
                    }
                }
                if !self.settings.more.mtm2_folder.is_empty() && ui.button("Forget folder").on_hover_text("Stops using your MTM2 folder. Its files are left where they are.").clicked() {
                    self.settings.more.mtm2_folder.clear();
                }
                if (trial || free || some_tracks)
                    && ui
                        .add_enabled(!busy, egui::Button::new("Remove downloads"))
                        .on_hover_text("Deletes the trucks and tracks downloaded here. Your own MTM2 folder isn't touched.")
                        .clicked()
                {
                    let _ = std::fs::remove_dir_all(trucks::dir());
                }
            });
            if let Some(dir) = own.and(Some(&self.settings.more.mtm2_folder)) {
                ui.add(egui::Label::new(look::weak(format!("{dir}: {} trucks", own.unwrap_or(0)))).truncate()).on_hover_text(dir.clone());
            }
            ui.label(look::weak("Truck physics: OpenPhotex by Juan Pablo Utreras (Apache-2.0)."));
            self.trucks_progress(ui);
        });
    }
}

fn intro_video(ui: &mut egui::Ui, path: &mut String) {
    use look::icon;
    // The file picked sits on the same line as its buttons, so the line
    // reads as one setting.
    let shown = match path.is_empty() {
        true => "The original intro".to_string(),
        false => std::path::Path::new(path.as_str()).file_name().map_or(path.clone(), |n| n.to_string_lossy().into_owned()),
    };
    let hover = if path.is_empty() { ABOUT_INTRO.to_string() } else { path.clone() };
    ui.horizontal(|ui| {
        ui.label(egui::RichText::new("Your own intro video").family(look::bold_family())).on_hover_text(ABOUT_INTRO);
        look::info(ui, ABOUT_INTRO);
        if ui.button(look::with(icon::ICON_MOVIE, "Choose video…")).on_hover_text(ABOUT_INTRO).clicked() {
            if let Some(f) = rfd::FileDialog::new().set_title("Your own intro video").add_filter("MP4 video", &["mp4", "m4v", "MP4", "M4V"]).pick_file() {
                *path = f.display().to_string();
            }
        }
        if !path.is_empty() && ui.button("Remove").on_hover_text("Back to the original intro movie. The video file itself is left where it is.").clicked() {
            path.clear();
        }
        ui.add(egui::Label::new(look::weak(shown)).truncate()).on_hover_text(hover);
    });
}
