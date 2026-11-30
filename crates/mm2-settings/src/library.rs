//! Shared skins and mods (the leaderboard server's `/library`), beside the
//! shared Course Builder tracks: bike paints and rider outfits for the
//! game's `BIKES` and `RIDERS` folders, and mods, which are only a link to
//! the page their files are on. What this player shared, got and rated is
//! kept with the tracks' in `shared-tracks.txt` ([`crate::shared::Mine`]):
//! a skin shared from here under `skin:<FOLDER>/<FILE>`, a mod under
//! `mod:<name>`, and a skin got as `<FOLDER>/<FILE>`.

use crate::shared::{encode, Sort};

/// The biggest skin picture the server takes, bytes of PNG.
pub const MOST_BYTES: usize = 512 * 1024;

/// What can be shared.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    /// A paint for the game's `BIKES` folder ("(User Map)" bikes).
    Bike,
    /// An outfit for the game's `RIDERS` folder.
    Rider,
    /// A link to a mod's own page.
    Mod,
}

impl Kind {
    pub const ALL: [Kind; 3] = [Kind::Bike, Kind::Rider, Kind::Mod];

    pub fn word(self) -> &'static str {
        match self {
            Kind::Bike => "bike",
            Kind::Rider => "rider",
            Kind::Mod => "mod",
        }
    }

    pub fn from_word(w: &str) -> Option<Kind> {
        Kind::ALL.into_iter().find(|k| k.word() == w)
    }

    pub fn label(self) -> &'static str {
        match self {
            Kind::Bike => "Bike paints",
            Kind::Rider => "Rider suits",
            Kind::Mod => "Mods",
        }
    }

    /// The game folder a skin goes in.
    pub fn folder(self) -> Option<&'static str> {
        match self {
            Kind::Bike => Some("BIKES"),
            Kind::Rider => Some("RIDERS"),
            Kind::Mod => None,
        }
    }
}

/// One skin or mod, as the server lists it.
#[derive(Debug, Clone, PartialEq)]
pub struct Item {
    pub id: String,
    pub kind: Kind,
    pub name: String,
    pub author: String,
    /// A line about it.
    pub about: String,
    /// A mod's page; empty for a skin.
    pub link: String,
    pub downloads: u32,
    /// The average rating, times ten.
    pub stars: u32,
    pub votes: u32,
    pub created: u64,
    /// A skin's picture size (0 for a mod).
    pub width: u32,
    pub height: u32,
    pub updated: u64,
}

impl Item {
    pub fn rating(&self) -> String {
        if self.votes == 0 {
            "no votes yet".into()
        } else {
            format!("{}.{} stars ({})", self.stars / 10, self.stars % 10, self.votes)
        }
    }
}

/// The server's list, one a line; lines it can't read are skipped.
pub fn parse_items(text: &str) -> Vec<Item> {
    text.lines()
        .filter_map(|l| {
            let f: Vec<&str> = l.trim_end_matches('\r').split('\t').collect();
            if f.len() < 13 || f[0].is_empty() {
                return None;
            }
            let n = |i: usize| f[i].trim().parse::<u64>().unwrap_or(0);
            let kind = Kind::from_word(f[1])?;
            let link = if kind == Kind::Mod && f[5].starts_with("https://") { f[5].to_string() } else { String::new() };
            Some(Item {
                id: f[0].into(),
                kind,
                name: crate::clean::mask(f[2]),
                author: crate::clean::mask(f[3]),
                about: crate::clean::mask(f[4]),
                link,
                downloads: n(6) as u32,
                stars: n(7) as u32,
                votes: n(8) as u32,
                created: n(9),
                width: n(10) as u32,
                height: n(11) as u32,
                updated: n(12),
            })
        })
        .collect()
}

/// The list's address: one kind (or all, for `None`), sorted, names,
/// authors or about lines with `search`.
pub fn list_url(server: &str, kind: Option<Kind>, sort: Sort, search: &str, page: u32) -> String {
    let sort = match sort {
        Sort::New => "new",
        Sort::Top => "top",
        Sort::Most => "most",
    };
    format!("{server}/library?kind={}&sort={sort}&q={}&page={page}", kind.map_or("", |k| k.word()), encode(search.trim()))
}

pub fn file_url(server: &str, id: &str, voter: &str) -> String {
    format!("{server}/library/file?id={}&voter={}", encode(id), encode(voter))
}

/// Where a skin (its PNG the body) or a mod (no body) is shared to: a new
/// one, or a new version of one shared from here before (`again`: its id
/// and key).
pub fn share_url(server: &str, voter: &str, kind: Kind, name: &str, author: &str, about: &str, link: &str, again: Option<(&str, &str)>) -> String {
    let mut u = format!(
        "{server}/library?voter={}&kind={}&name={}&author={}&about={}",
        encode(voter),
        kind.word(),
        encode(name.trim()),
        encode(author.trim()),
        encode(about.trim())
    );
    if kind == Kind::Mod {
        u += &format!("&link={}", encode(link.trim()));
    }
    if let Some((id, key)) = again {
        u += &format!("&id={}&key={}", encode(id), encode(key));
    }
    u
}

pub fn rate_url(server: &str) -> String {
    format!("{server}/library/rate")
}

pub fn report_url(server: &str) -> String {
    format!("{server}/library/report")
}

/// The server's answer to a share: the id and its key.
pub fn parse_shared(answer: &str) -> Result<(String, String), String> {
    let f: Vec<&str> = answer.trim().split('\t').collect();
    match f.as_slice() {
        ["ok", id, key] if !id.is_empty() && !key.is_empty() => Ok((id.to_string(), key.to_string())),
        _ => Err(match answer.trim() {
            "slow down" => "You've shared a lot today: try again tomorrow".into(),
            "full" => "The server is full just now".into(),
            "not a skin" => "That isn't a skin the game can use (a square picture, 128, 256 or 512 wide)".into(),
            "too big" => "The picture is too big to share".into(),
            "that's the game's own paint" => "That's one of the game's own paints: only your own work can be shared".into(),
            "that link can't be shared" => "That link can't be shared: use a page on ModDB, MDX Racing, GitHub, Google Drive, Dropbox, MediaFire, MEGA, itch.io or archive.org".into(),
            "not yours" => "That was shared by someone else".into(),
            other => format!("The server said: {other}"),
        }),
    }
}

/// The key a skin shared from here is kept under in [`crate::shared::Mine`].
pub fn skin_key(folder: &str, file: &str) -> String {
    format!("skin:{}/{}", folder.to_ascii_uppercase(), file.to_ascii_uppercase())
}

/// The key a mod shared from here is kept under.
pub fn mod_key(name: &str) -> String {
    format!("mod:{}", name.trim())
}

/// A skin's file name as the game lists it: letters, digits, `_` and `-`,
/// at most 8, in capitals, with `.TGA`.
pub fn skin_file(name: &str) -> String {
    let s: String = name.chars().filter(|c| c.is_ascii_alphanumeric() || *c == '_' || *c == '-').take(8).collect();
    format!("{}.TGA", if s.is_empty() { "SKIN".into() } else { s.to_ascii_uppercase() })
}

/// `file` (`RED.TGA`), or a numbered one (`RED2.TGA`) that none of
/// `taken` (file names, any case) has.
pub fn free_file(file: &str, taken: &[String]) -> Option<String> {
    let has = |f: &str| taken.iter().any(|t| t.eq_ignore_ascii_case(f));
    if !has(file) {
        return Some(file.to_string());
    }
    let stem = file.rsplit_once('.').map_or(file, |s| s.0);
    (2..100u32)
        .map(|k| {
            let room = 8 - k.to_string().len();
            format!("{}{k}.TGA", &stem[..stem.len().min(room)])
        })
        .find(|f| !has(f))
}

/// The rules for sharing, short, with the hover's longer text.
pub const RULES: &str = "Only your own work. No files from the game.";
pub const RULES_MORE: &str = "Share only what you made yourself. Never the game's own files (its paints, models, sounds or tracks), changed or not: an unchanged paint of the game's is turned away. Mods are links to their own page (ModDB, MDX Racing, GitHub, Google Drive and the like), with no pages of ads in front of the download. Three reports hide anything.";

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_the_list() {
        let rows = parse_items(
            "ab12cd34\tbike\tRed Top\tMike\tred half\t\t3\t45\t2\t1700000000\t256\t256\t1700000100\n\
             zz\tmod\tCool\t\t\thttps://www.moddb.com/x\t0\t0\t0\t1\t0\t0\t1\n\
             yy\tmod\tSly\t\t\tjavascript:alert(1)\t0\t0\t0\t1\t0\t0\t1\nbad\n",
        );
        assert_eq!(rows.len(), 3);
        assert_eq!((rows[0].kind, rows[0].name.as_str(), rows[0].width), (Kind::Bike, "Red Top", 256));
        assert_eq!(rows[0].rating(), "4.5 stars (2)");
        assert_eq!(rows[1].link, "https://www.moddb.com/x");
        assert_eq!(rows[2].link, "");
    }

    #[test]
    fn addresses() {
        assert_eq!(list_url("https://s", Some(Kind::Rider), Sort::Top, " blue ", 0), "https://s/library?kind=rider&sort=top&q=blue&page=0");
        assert_eq!(list_url("https://s", None, Sort::New, "", 1), "https://s/library?kind=&sort=new&q=&page=1");
        assert_eq!(
            share_url("https://s", "v", Kind::Mod, "Big", "", "", "https://github.com/a", Some(("i", "k"))),
            "https://s/library?voter=v&kind=mod&name=Big&author=&about=&link=https%3A%2F%2Fgithub.com%2Fa&id=i&key=k"
        );
        assert!(parse_shared("that's the game's own paint\n").unwrap_err().contains("game's own"));
        assert_eq!(parse_shared("ok\ta\tb").unwrap(), ("a".into(), "b".into()));
    }

    #[test]
    fn names_a_skin_apart() {
        assert_eq!(skin_file("Red one!"), "REDONE.TGA");
        assert_eq!(skin_file(""), "SKIN.TGA");
        assert_eq!(free_file("RED.TGA", &["red.tga".into()]).unwrap(), "RED2.TGA");
        assert_eq!(free_file("LONGNAME.TGA", &["LONGNAME.TGA".into()]).unwrap(), "LONGNAM2.TGA");
    }
}
