//! Linux: puts OpenMCM2 in Steam as a non-Steam game (so it shows in a
//! Steam Deck's or Steam Machine's Gaming Mode), with library pictures
//! made from our own logo, and in the desktop's app menu.
//!
//! Steam keeps non-Steam games in `userdata/<account>/config/shortcuts.vdf`
//! (Valve's binary key-value format) and reads it as it starts, writing it
//! back when it changes something, so the file is only changed with Steam
//! closed: the launcher closes Steam, writes it, and starts Steam again.
//! The pictures go in `config/grid/`, named after the shortcut's app id.
//! An entry we made (or the player added by hand) is found again by its
//! name or its program, so after the AppImage moves the same entry, with
//! its pictures and play time, is pointed at the new place.

use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant};

/// The name in Steam's library and the app menu.
pub const NAME: &str = "OpenMCM2";

const CAPSULE: &[u8] = include_bytes!("../../../assets/steam/brand/capsule.jpg");
const WIDE: &[u8] = include_bytes!("../../../assets/steam/brand/wide.jpg");
const HERO: &[u8] = include_bytes!("../../../assets/steam/brand/hero.jpg");
const LOGO: &[u8] = include_bytes!("../../../assets/steam/brand/logo.png");
const ICON: &[u8] = include_bytes!("../../../assets/steam/brand/icon.png");

/// Where OpenMCM2 stands with Steam.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum State {
    /// No Steam here (or no one has signed in to it yet).
    NoSteam,
    NotAdded,
    Added,
    /// In Steam, but pointing at a place OpenMCM2 isn't any more.
    Moved,
}

/// What Steam starts: the AppImage when running from one, else this
/// launcher itself.
pub fn program() -> Option<PathBuf> {
    crate::update::appimage().or_else(|| std::env::current_exe().ok())
}

pub fn state() -> State {
    let Some(exe) = program() else { return State::NoSteam };
    let users = users();
    if users.is_empty() {
        return State::NoSteam;
    }
    let mut best = State::NotAdded;
    for user in users {
        let Ok(bytes) = std::fs::read(user.join("config/shortcuts.vdf")) else { continue };
        let Some(root) = parse(&bytes) else { continue };
        for entry in entries(&root) {
            if !is_ours(entry, &exe) {
                continue;
            }
            if same_file(&unquote(&str_of(entry, "exe")), &exe) {
                return State::Added;
            }
            best = State::Moved;
        }
    }
    best
}

/// Steam's own folders here: the usual install, the Flatpak and the old
/// `~/.steam` links, each once.
fn roots() -> Vec<PathBuf> {
    let Some(home) = std::env::var_os("HOME").map(PathBuf::from) else { return Vec::new() };
    let mut out: Vec<PathBuf> = Vec::new();
    for p in [
        home.join(".local/share/Steam"),
        home.join(".steam/steam"),
        home.join(".steam/root"),
        home.join(".var/app/com.valvesoftware.Steam/.local/share/Steam"),
    ] {
        if let Ok(p) = p.canonicalize() {
            if p.join("userdata").is_dir() && !out.contains(&p) {
                out.push(p);
            }
        }
    }
    out
}

/// Every Steam account signed in here (`userdata/<number>`).
fn users() -> Vec<PathBuf> {
    let mut out = Vec::new();
    for root in roots() {
        let Ok(dir) = std::fs::read_dir(root.join("userdata")) else { continue };
        for e in dir.flatten() {
            let name = e.file_name().to_string_lossy().to_string();
            if name != "0" && !name.is_empty() && name.bytes().all(|b| b.is_ascii_digit()) && e.path().is_dir() {
                out.push(e.path());
            }
        }
    }
    out.sort();
    out
}

/// Steam is running (its client process is named `steam`).
pub fn running() -> bool {
    let Ok(dir) = std::fs::read_dir("/proc") else { return false };
    dir.flatten().any(|e| {
        e.file_name().to_string_lossy().bytes().all(|b| b.is_ascii_digit())
            && std::fs::read_to_string(e.path().join("comm")).is_ok_and(|c| c.trim() == "steam")
    })
}

/// A Steam command without the AppImage's own settings, so Steam doesn't
/// think it is inside our AppImage.
fn steam_cmd(flatpak: bool) -> Command {
    let mut cmd = if flatpak {
        let mut c = Command::new("flatpak");
        c.args(["run", "com.valvesoftware.Steam"]);
        c
    } else {
        Command::new("steam")
    };
    for v in ["APPIMAGE", "APPDIR", "OWD", "ARGV0"] {
        cmd.env_remove(v);
    }
    cmd.current_dir(std::env::var_os("HOME").unwrap_or_else(|| "/".into()));
    cmd
}

fn is_flatpak_steam() -> bool {
    let flat = roots().iter().all(|r| r.to_string_lossy().contains("/.var/app/com.valvesoftware.Steam/"));
    flat && !roots().is_empty()
}

/// Asks Steam to close and waits for it (up to a minute).
fn close_steam() -> Result<(), String> {
    let flatpak = is_flatpak_steam();
    let _ = steam_cmd(flatpak).arg("-shutdown").spawn().map(|mut c| {
        std::thread::spawn(move || c.wait());
    });
    let start = Instant::now();
    while running() {
        if start.elapsed() > Duration::from_secs(60) {
            return Err("Steam didn't close. Close it yourself (Steam menu, Exit) and press Add to Steam again.".into());
        }
        std::thread::sleep(Duration::from_millis(500));
    }
    // A moment for it to finish writing its own files.
    std::thread::sleep(Duration::from_secs(1));
    Ok(())
}

fn open_steam() {
    let flatpak = is_flatpak_steam();
    if let Ok(mut c) = steam_cmd(flatpak).stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null()).spawn() {
        std::thread::spawn(move || c.wait());
    }
}

/// How the add should treat Steam.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Restart {
    /// Steam isn't running: just write.
    No,
    /// Close Steam, write, start it again.
    Yes,
    /// Gaming Mode, where Steam is the whole screen: write and say to
    /// restart Steam from its Power menu.
    GamingMode,
}

/// Adds (or fixes) OpenMCM2 in Steam and the app menu; what to tell the
/// player. Runs on its own thread, as closing Steam takes a while.
pub fn add(restart: Restart) -> Result<String, String> {
    let exe = program().ok_or("Can't tell where OpenMCM2 is.")?;
    let menu = app_menu(&exe);
    let users = users();
    if users.is_empty() {
        return Err("Couldn't find Steam here. Install it, sign in once, then try again.".into());
    }
    let was_running = restart == Restart::Yes && running();
    if was_running {
        close_steam()?;
    }
    let mut done = 0;
    let mut err = None;
    for user in &users {
        match add_for(user, &exe) {
            Ok(()) => done += 1,
            Err(e) => err = Some(e),
        }
    }
    if was_running {
        open_steam();
    }
    if done == 0 {
        return Err(err.unwrap_or_else(|| "Couldn't add it to Steam.".into()));
    }
    let menu = if menu.is_ok() { " and the app menu" } else { "" };
    Ok(match restart {
        Restart::GamingMode => format!(
            "Added to Steam{menu}. Restart Steam to see it (Steam button, Power, Restart Steam): it's under Non-Steam in your library."
        ),
        _ if was_running => format!("Added to Steam{menu}. Steam is starting again: it's under Non-Steam in your library, and in Gaming Mode too."),
        _ => format!("Added to Steam{menu}. It's under Non-Steam in your library, and in Gaming Mode too."),
    })
}

fn add_for(user: &Path, exe: &Path) -> Result<(), String> {
    let config = user.join("config");
    std::fs::create_dir_all(&config).map_err(|e| format!("Couldn't make {}: {e}", config.display()))?;
    let file = config.join("shortcuts.vdf");
    let mut root = match std::fs::read(&file) {
        Ok(bytes) => parse(&bytes).ok_or_else(|| format!("Couldn't read {} (left as it was).", file.display()))?,
        Err(_) => vec![(b"shortcuts".to_vec(), Val::Map(Vec::new()))],
    };
    let icon = config.join("grid").join("openmcm2_icon.png");
    let exe_q = format!("\"{}\"", exe.display());
    let dir_q = format!("\"{}\"", exe.parent().unwrap_or(Path::new("/")).display());
    let list = shortcuts_mut(&mut root);
    let at = list.iter().position(|(_, v)| is_ours(v, exe));
    let appid = match at {
        Some(i) => match int_of(&list[i].1, "appid") {
            Some(id) if id != 0 => id,
            _ => app_id(&exe_q, NAME),
        },
        None => app_id(&exe_q, NAME),
    };
    // Ours: where it is, what it's called and its icon. Everything else
    // in an entry already there (launch options, play time, collections)
    // stays as it was.
    let ours = [
        ("appid", Val::Int(appid)),
        ("AppName", Val::Str(NAME.as_bytes().to_vec())),
        ("Exe", Val::Str(exe_q.into_bytes())),
        ("StartDir", Val::Str(dir_q.into_bytes())),
        ("icon", Val::Str(icon.display().to_string().into_bytes())),
    ];
    let entry = match at {
        Some(i) => match &mut list[i].1 {
            Val::Map(m) => m,
            _ => unreachable!(),
        },
        None => {
            let key = (0..).map(|n: usize| n.to_string()).find(|k| !list.iter().any(|(kk, _)| kk == k.as_bytes())).unwrap();
            list.push((
                key.into_bytes(),
                Val::Map(vec![
                    (b"ShortcutPath".to_vec(), Val::Str(Vec::new())),
                    (b"LaunchOptions".to_vec(), Val::Str(Vec::new())),
                    (b"IsHidden".to_vec(), Val::Int(0)),
                    (b"AllowDesktopConfig".to_vec(), Val::Int(1)),
                    (b"AllowOverlay".to_vec(), Val::Int(1)),
                    (b"OpenVR".to_vec(), Val::Int(0)),
                    (b"Devkit".to_vec(), Val::Int(0)),
                    (b"DevkitGameID".to_vec(), Val::Str(Vec::new())),
                    (b"DevkitOverrideAppID".to_vec(), Val::Int(0)),
                    (b"LastPlayTime".to_vec(), Val::Int(0)),
                    (b"FlatpakAppID".to_vec(), Val::Str(Vec::new())),
                    (b"tags".to_vec(), Val::Map(Vec::new())),
                ]),
            ));
            match &mut list.last_mut().unwrap().1 {
                Val::Map(m) => m,
                _ => unreachable!(),
            }
        }
    };
    for (k, v) in ours.into_iter().rev() {
        match entry.iter_mut().find(|(kk, _)| kk.eq_ignore_ascii_case(k.as_bytes())) {
            Some(slot) => slot.1 = v,
            None => entry.insert(0, (k.as_bytes().to_vec(), v)),
        }
    }
    pictures(&config.join("grid"), appid, &icon);
    // Written beside it first, so a cut-off write can't spoil the file.
    let tmp = file.with_extension("vdf.openmcm2");
    std::fs::write(&tmp, write(&root)).map_err(|e| format!("Couldn't write {}: {e}", tmp.display()))?;
    if file.exists() {
        let _ = std::fs::copy(&file, file.with_extension("vdf.before-openmcm2"));
    }
    std::fs::rename(&tmp, &file).map_err(|e| format!("Couldn't write {}: {e}", file.display()))
}

/// The library pictures, from our own logo (never the original game's
/// art). A picture the player set themselves is left alone.
fn pictures(grid: &Path, appid: u32, icon: &Path) {
    let _ = std::fs::create_dir_all(grid);
    for (stem, ext, bytes) in [
        (format!("{appid}p"), "jpg", CAPSULE),
        (format!("{appid}"), "jpg", WIDE),
        (format!("{appid}_hero"), "jpg", HERO),
        (format!("{appid}_logo"), "png", LOGO),
    ] {
        let taken = ["png", "jpg", "jpeg", "webp"].iter().any(|e| grid.join(format!("{stem}.{e}")).exists());
        if !taken {
            let _ = std::fs::write(grid.join(format!("{stem}.{ext}")), bytes);
        }
    }
    let _ = std::fs::write(icon, ICON);
}

/// The app menu entry (and its icon), pointing at `exe`.
fn app_menu(exe: &Path) -> Result<(), String> {
    let data = std::env::var_os("XDG_DATA_HOME")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".local/share")))
        .ok_or("No home folder.")?;
    let icons = data.join("icons/hicolor/256x256/apps");
    let apps = data.join("applications");
    std::fs::create_dir_all(&icons).and_then(|_| std::fs::create_dir_all(&apps)).map_err(|e| e.to_string())?;
    std::fs::write(icons.join("openmcm2.png"), ICON).map_err(|e| e.to_string())?;
    std::fs::write(apps.join("openmcm2.desktop"), desktop_entry(exe)).map_err(|e| e.to_string())?;
    Ok(())
}

fn desktop_entry(exe: &Path) -> String {
    // Quoted for the Exec key: backslash, quote, backtick and dollar sign
    // escaped, and % doubled.
    let mut q = String::new();
    for c in exe.display().to_string().chars() {
        match c {
            '"' | '`' | '$' | '\\' => {
                q.push('\\');
                q.push(c);
            }
            '%' => q.push_str("%%"),
            _ => q.push(c),
        }
    }
    format!(
        "[Desktop Entry]\nType=Application\nName={NAME}\nGenericName=Motocross Madness 2\n\
         Comment=Open-source engine for Motocross Madness 2, played from your own copy of the game\n\
         Exec=\"{q}\"\nIcon=openmcm2\nTerminal=false\nCategories=Game;SportsGame;\n\
         Keywords=motocross;mcm2;motocross madness;\nActions=play;\n\n\
         [Desktop Action play]\nName=Play now (skip the launcher)\nExec=\"{q}\" --play\n"
    )
}

/// After the AppImage moves, the app menu entry we made follows it.
/// Quiet: nothing happens when there is no entry of ours.
pub fn follow_move() {
    let Some(exe) = crate::update::appimage() else { return };
    let data = std::env::var_os("XDG_DATA_HOME")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".local/share")));
    let Some(file) = data.map(|d| d.join("applications/openmcm2.desktop")) else { return };
    let Ok(text) = std::fs::read_to_string(&file) else { return };
    let want = desktop_entry(&exe);
    if text != want && text.contains("Name=OpenMCM2") {
        let _ = std::fs::write(&file, want);
    }
}

// ---- Steam's shortcut app id -------------------------------------------

/// The id Steam itself gives a non-Steam game: a CRC-32 of its program and
/// name, top bit set. The pictures in `grid/` are named after it.
fn app_id(exe_quoted: &str, name: &str) -> u32 {
    let mut crc = flate2::Crc::new();
    crc.update(exe_quoted.as_bytes());
    crc.update(name.as_bytes());
    crc.sum() | 0x8000_0000
}

// ---- Binary VDF ---------------------------------------------------------

#[derive(Debug, Clone, PartialEq)]
enum Val {
    Map(Vec<(Vec<u8>, Val)>),
    Str(Vec<u8>),
    Int(u32),
    /// Anything else (floats, 64-bit numbers), kept byte for byte.
    Raw(u8, Vec<u8>),
}

fn parse(b: &[u8]) -> Option<Vec<(Vec<u8>, Val)>> {
    let mut at = 0;
    let map = parse_map(b, &mut at)?;
    // Allow a final end marker (and nothing else) after the top map.
    while at < b.len() {
        if b[at] != 8 {
            return None;
        }
        at += 1;
    }
    Some(map)
}

fn cstr(b: &[u8], at: &mut usize) -> Option<Vec<u8>> {
    let end = b[*at..].iter().position(|&c| c == 0)?;
    let s = b[*at..*at + end].to_vec();
    *at += end + 1;
    Some(s)
}

fn parse_map(b: &[u8], at: &mut usize) -> Option<Vec<(Vec<u8>, Val)>> {
    let mut out = Vec::new();
    loop {
        let Some(&t) = b.get(*at) else { return Some(out) };
        *at += 1;
        if t == 8 {
            return Some(out);
        }
        let key = cstr(b, at)?;
        let val = match t {
            0 => Val::Map(parse_map(b, at)?),
            1 => Val::Str(cstr(b, at)?),
            2 => {
                let v = u32::from_le_bytes(b.get(*at..*at + 4)?.try_into().ok()?);
                *at += 4;
                Val::Int(v)
            }
            3 | 4 | 6 => {
                let v = b.get(*at..*at + 4)?.to_vec();
                *at += 4;
                Val::Raw(t, v)
            }
            7 | 10 => {
                let v = b.get(*at..*at + 8)?.to_vec();
                *at += 8;
                Val::Raw(t, v)
            }
            _ => return None,
        };
        out.push((key, val));
    }
}

fn write(map: &[(Vec<u8>, Val)]) -> Vec<u8> {
    let mut out = Vec::new();
    write_map(map, &mut out);
    out.push(8);
    out
}

fn write_map(map: &[(Vec<u8>, Val)], out: &mut Vec<u8>) {
    for (k, v) in map {
        let t = match v {
            Val::Map(_) => 0,
            Val::Str(_) => 1,
            Val::Int(_) => 2,
            Val::Raw(t, _) => *t,
        };
        out.push(t);
        out.extend_from_slice(k);
        out.push(0);
        match v {
            Val::Map(m) => {
                write_map(m, out);
                out.push(8);
            }
            Val::Str(s) => {
                out.extend_from_slice(s);
                out.push(0);
            }
            Val::Int(i) => out.extend_from_slice(&i.to_le_bytes()),
            Val::Raw(_, r) => out.extend_from_slice(r),
        }
    }
}

fn get<'a>(v: &'a Val, key: &str) -> Option<&'a Val> {
    match v {
        Val::Map(m) => m.iter().find(|(k, _)| k.eq_ignore_ascii_case(key.as_bytes())).map(|(_, v)| v),
        _ => None,
    }
}

fn str_of(v: &Val, key: &str) -> String {
    match get(v, key) {
        Some(Val::Str(s)) => String::from_utf8_lossy(s).to_string(),
        _ => String::new(),
    }
}

fn int_of(v: &Val, key: &str) -> Option<u32> {
    match get(v, key) {
        Some(Val::Int(i)) => Some(*i),
        _ => None,
    }
}

fn entries(root: &[(Vec<u8>, Val)]) -> Vec<&Val> {
    root.iter()
        .find(|(k, _)| k.eq_ignore_ascii_case(b"shortcuts"))
        .and_then(|(_, v)| if let Val::Map(m) = v { Some(m.iter().map(|(_, v)| v).collect()) } else { None })
        .unwrap_or_default()
}

fn shortcuts_mut(root: &mut Vec<(Vec<u8>, Val)>) -> &mut Vec<(Vec<u8>, Val)> {
    if !root.iter().any(|(k, v)| k.eq_ignore_ascii_case(b"shortcuts") && matches!(v, Val::Map(_))) {
        root.push((b"shortcuts".to_vec(), Val::Map(Vec::new())));
    }
    match root.iter_mut().find(|(k, v)| k.eq_ignore_ascii_case(b"shortcuts") && matches!(v, Val::Map(_))) {
        Some((_, Val::Map(m))) => m,
        _ => unreachable!(),
    }
}

fn unquote(s: &str) -> String {
    s.trim().trim_matches('"').to_string()
}

fn same_file(a: &str, b: &Path) -> bool {
    let a = Path::new(a);
    a == b || matches!((a.canonicalize(), b.canonicalize()), (Ok(x), Ok(y)) if x == y)
}

/// An entry for OpenMCM2: ours by name, the program here, or an OpenMCM2
/// AppImage the player added by hand.
fn is_ours(entry: &Val, exe: &Path) -> bool {
    let name = str_of(entry, "AppName");
    let prog = unquote(&str_of(entry, "Exe"));
    let file = Path::new(&prog).file_name().map(|f| f.to_string_lossy().to_lowercase()).unwrap_or_default();
    name.eq_ignore_ascii_case(NAME)
        || same_file(&prog, exe)
        || (file.starts_with("openmcm2") && file.ends_with(".appimage"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(name: &str, exe: &str, appid: u32) -> Val {
        Val::Map(vec![
            (b"appid".to_vec(), Val::Int(appid)),
            (b"AppName".to_vec(), Val::Str(name.as_bytes().to_vec())),
            (b"Exe".to_vec(), Val::Str(format!("\"{exe}\"").into_bytes())),
            (b"LastPlayTime".to_vec(), Val::Int(1234)),
            (b"tags".to_vec(), Val::Map(vec![(b"0".to_vec(), Val::Str(b"favorite".to_vec()))])),
        ])
    }

    #[test]
    fn round_trips() {
        let root = vec![(
            b"shortcuts".to_vec(),
            Val::Map(vec![
                (b"0".to_vec(), entry("Other game", "/games/other", 0x8123_4567)),
                (b"1".to_vec(), Val::Map(vec![(b"f".to_vec(), Val::Raw(3, vec![0, 0, 128, 63]))])),
            ]),
        )];
        let bytes = write(&root);
        assert_eq!(bytes[0], 0);
        assert_eq!(&bytes[1..11], b"shortcuts\0");
        assert_eq!(*bytes.last().unwrap(), 8);
        assert_eq!(parse(&bytes).unwrap(), root);
    }

    #[test]
    fn app_id_matches_steam() {
        // Steam's id for a shortcut is crc32(exe + name) with the top bit
        // set; the same sum any CRC-32 tool gives.
        let mut crc = flate2::Crc::new();
        crc.update(b"\"/a\"x");
        assert_eq!(app_id("\"/a\"", "x"), crc.sum() | 0x8000_0000);
        assert!(app_id("\"/home/deck/OpenMCM2.AppImage\"", NAME) >= 0x8000_0000);
    }

    #[test]
    fn adds_then_follows_a_move() {
        let home = std::env::temp_dir().join(format!("openmcm2-steam-test-{}", std::process::id()));
        let user = home.join("userdata/12345");
        std::fs::create_dir_all(user.join("config")).unwrap();
        let other = vec![(b"shortcuts".to_vec(), Val::Map(vec![(b"0".to_vec(), entry("Other game", "/games/other", 0x8000_0001))]))];
        std::fs::write(user.join("config/shortcuts.vdf"), write(&other)).unwrap();

        let first = home.join("Downloads/openmcm2-v0.9.1-linux-x86_64.AppImage");
        add_for(&user, &first).unwrap();
        let root = parse(&std::fs::read(user.join("config/shortcuts.vdf")).unwrap()).unwrap();
        let list = entries(&root);
        assert_eq!(list.len(), 2);
        assert_eq!(str_of(list[0], "AppName"), "Other game");
        let ours = list[1];
        assert_eq!(str_of(ours, "AppName"), NAME);
        assert_eq!(unquote(&str_of(ours, "Exe")), first.display().to_string());
        let id = int_of(ours, "appid").unwrap();
        assert!(user.join(format!("config/grid/{id}p.jpg")).is_file());
        assert!(user.join(format!("config/grid/{id}_hero.jpg")).is_file());
        assert!(user.join(format!("config/grid/{id}_logo.png")).is_file());

        // Moved: the same entry (same id, so the same pictures) follows.
        let moved = home.join("Games/openmcm2-v0.9.2-linux-x86_64.AppImage");
        add_for(&user, &moved).unwrap();
        let root = parse(&std::fs::read(user.join("config/shortcuts.vdf")).unwrap()).unwrap();
        let list = entries(&root);
        assert_eq!(list.len(), 2);
        assert_eq!(int_of(list[1], "appid"), Some(id));
        assert_eq!(unquote(&str_of(list[1], "Exe")), moved.display().to_string());
        assert!(matches!(get(list[1], "tags"), Some(Val::Map(_))));
        let _ = std::fs::remove_dir_all(&home);
    }

    #[test]
    fn takes_over_a_hand_added_appimage() {
        let hand = entry("openmcm2-v0.9.1-linux-x86_64.AppImage", "/home/deck/Downloads/openmcm2-v0.9.1-linux-x86_64.AppImage", 0x8abc_0000);
        assert!(is_ours(&hand, Path::new("/elsewhere/OpenMCM2.AppImage")));
        assert!(!is_ours(&entry("Other game", "/games/other", 1), Path::new("/elsewhere/OpenMCM2.AppImage")));
    }

    #[test]
    fn desktop_entry_quotes_the_path() {
        let e = desktop_entry(Path::new("/home/deck/My Games/50% \"off\".AppImage"));
        assert!(e.contains("Exec=\"/home/deck/My Games/50%% \\\"off\\\".AppImage\"\n"));
    }
}

