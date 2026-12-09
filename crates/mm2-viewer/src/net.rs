//! Network play. The game played over DirectPlay (`NetProcs.cpp`), which
//! the port does not have, so it has its own: a host's session is found
//! by a broadcast on the local network (or at an address in `MM2_JOIN`),
//! each player keeps one TCP connection to the host, and the host passes
//! on what each sends. In a race each machine sends its own bikes as the
//! game's own whole-bike packets (type 1, `0x493620`, the same as on a
//! race tape) and the host sends who is "it" in Moto-Tag (type 0x87),
//! which a player asks the host for (0x87 + 0x8c) on touching IT.
//!
//! There is one session at a time, kept here for the lobby and the race
//! to share.
//!
//! In a browser, which has no sockets, the connections are WebRTC data
//! channels the page makes (`web/net.js`), straight between the players'
//! browsers. A host is found by its race code instead of its address; the
//! page shows the code and a link with it to share.

use std::io;
#[cfg(not(target_arch = "wasm32"))]
use std::io::{Read, Write};
#[cfg(not(target_arch = "wasm32"))]
use std::net::{SocketAddr, TcpListener, TcpStream, UdpSocket};
#[cfg(not(target_arch = "wasm32"))]
use std::sync::atomic::AtomicU8;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::{Arc, Mutex};
#[cfg(not(target_arch = "wasm32"))]
use std::time::Duration;
#[cfg(not(target_arch = "wasm32"))]
use web_time::Instant;

/// The host's TCP port, and the UDP port sessions are found on.
pub const PORT: u16 = 28_220;
/// What a finder asks and a host answers, before the session's name.
const ASK: &[u8] = b"MM2?";
const ANSWER: &[u8] = b"MM2!";
/// The most players in a session (the lobby's eight names).
pub const MAX_PLAYERS: usize = 8;
/// The player number of an empty place in a free roam session's start.
pub const EMPTY: u8 = 254;
/// The race mode that is free roam in a session: the game's Practice,
/// with no laps and no time limit.
pub const ROAM_MODE: u8 = 0;

/// Whether a session's game is free roam: Practice, in any event but
/// Moto-Tag (whose IT passes between a set of riders).
pub fn is_roam(g: &GameInfo) -> bool {
    g.mode == ROAM_MODE && g.event != 4
}

/// A free roam session the host is riding in: its game, and which player
/// rides in each place (none for an empty one). Players drop in when they
/// press Ready in the lobby and out when they leave the race.
#[derive(Debug, Clone)]
pub struct Roam {
    pub game: GameInfo,
    pub places: Vec<Option<u8>>,
}

impl Roam {
    /// The places as a start's players: an empty place as [`EMPTY`].
    pub fn players(&self, all: &[Player]) -> Vec<Player> {
        self.places
            .iter()
            .map(|p| {
                p.and_then(|id| all.iter().find(|q| q.id == id).cloned())
                    .unwrap_or(Player { id: EMPTY, ..Default::default() })
            })
            .collect()
    }
}

/// A player's bike and outfit, as the menus give them.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RideInfo {
    pub model: String,
    pub texture: String,
    pub outfit: String,
    pub cc: u32,
    pub plate: u32,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Player {
    pub id: u8,
    pub name: String,
    pub ready: bool,
    pub ride: RideInfo,
}

/// The host's Event and Options pages.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct GameInfo {
    pub event: u8,
    pub mode: u8,
    pub laps: u32,
    /// Computer riders the host adds.
    pub computers: u32,
    /// The track's file, by name (`IFFENDIC`), its folder from the event.
    pub track: String,
    pub course: u8,
    pub level: u8,
    pub tag_ball: bool,
    pub tag_stunts: bool,
    pub collisions: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Msg {
    /// A new player's name and ride, to the host.
    Hello {
        name: String,
        ride: RideInfo,
    },
    /// The host's answer: the player's number.
    Welcome {
        id: u8,
    },
    /// Everyone in the session, from the host.
    Players(Vec<Player>),
    /// A player's Ready button; a player's new ride.
    Ready(bool),
    Ride(RideInfo),
    /// A line of the chat, already with the speaker's name.
    Chat(String),
    Game(GameInfo),
    /// The race begins: the game, and the players in racer order.
    Start {
        game: GameInfo,
        players: Vec<Player>,
    },
    /// One bike in a race: whose racer it is, the sender's race clock,
    /// and the game's packet (its type and data).
    Bike {
        racer: u8,
        time: f32,
        kind: i32,
        data: Vec<u8>,
    },
    /// A racer has finished, or the race has ended for everyone.
    Finished {
        racer: u8,
        time: f32,
    },
    Leave,
    /// The lobby downloads extra: a file asked of its owner (`to`), a
    /// part of one, or word that the owner hasn't it. The host passes on
    /// those meant for someone else. `from` is filled in by the host.
    FileAsk(FileNote),
    FilePart {
        note: FileNote,
        offset: u32,
        total: u32,
        data: Vec<u8>,
    },
    FileNone(FileNote),
    /// One bike, packed small ([`mm2_formats::vcr::State::write_small`]):
    /// only in a free roam room, where everyone has a version that knows
    /// it. Heard as a [`Heard::Bike`] with the game's full packet.
    Pos {
        racer: u8,
        time: f32,
        data: Vec<u8>,
    },
}

/// Which file a lobby download is about, and between whom.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct FileNote {
    pub to: u8,
    pub from: u8,
    /// [`FILE_TRACK`], [`FILE_BIKE`] or [`FILE_RIDER`].
    pub kind: u8,
    /// A track's file stem with its event's number before it
    /// (`3:IFFENDIC`), or a skin's file name.
    pub name: String,
}

pub const FILE_TRACK: u8 = 0;
pub const FILE_BIKE: u8 = 1;
pub const FILE_RIDER: u8 = 2;
/// A download's parts, small enough for a browser's data channel.
pub const FILE_PART: usize = 60 * 1024;

/// Little-endian fields, strings with a length first.
struct W(Vec<u8>);

impl W {
    fn u8(&mut self, v: u8) -> &mut Self {
        self.0.push(v);
        self
    }
    fn u32(&mut self, v: u32) -> &mut Self {
        self.0.extend(v.to_le_bytes());
        self
    }
    fn f32(&mut self, v: f32) -> &mut Self {
        self.0.extend(v.to_le_bytes());
        self
    }
    fn bytes(&mut self, b: &[u8]) -> &mut Self {
        self.u32(b.len() as u32);
        self.0.extend(b);
        self
    }
    fn str(&mut self, s: &str) -> &mut Self {
        self.bytes(s.as_bytes())
    }
    fn ride(&mut self, r: &RideInfo) -> &mut Self {
        self.str(&r.model)
            .str(&r.texture)
            .str(&r.outfit)
            .u32(r.cc)
            .u32(r.plate)
    }
    fn player(&mut self, p: &Player) -> &mut Self {
        self.u8(p.id).str(&p.name).u8(p.ready as u8).ride(&p.ride)
    }
    fn players(&mut self, ps: &[Player]) -> &mut Self {
        self.u32(ps.len() as u32);
        for p in ps {
            self.player(p);
        }
        self
    }
    fn note(&mut self, n: &FileNote) -> &mut Self {
        self.u8(n.to).u8(n.from).u8(n.kind).str(&n.name)
    }
    fn game(&mut self, g: &GameInfo) -> &mut Self {
        self.u8(g.event)
            .u8(g.mode)
            .u32(g.laps)
            .u32(g.computers)
            .str(&g.track)
            .u8(g.course)
            .u8(g.level)
            .u8(g.tag_ball as u8)
            .u8(g.tag_stunts as u8)
            .u8(g.collisions as u8)
    }
}

struct R<'a>(&'a [u8]);

fn short() -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, "message cut short")
}

impl R<'_> {
    fn take(&mut self, n: usize) -> io::Result<&[u8]> {
        if self.0.len() < n {
            return Err(short());
        }
        let (a, b) = self.0.split_at(n);
        self.0 = b;
        Ok(a)
    }
    fn u8(&mut self) -> io::Result<u8> {
        Ok(self.take(1)?[0])
    }
    fn u32(&mut self) -> io::Result<u32> {
        Ok(u32::from_le_bytes(self.take(4)?.try_into().unwrap()))
    }
    fn f32(&mut self) -> io::Result<f32> {
        Ok(f32::from_le_bytes(self.take(4)?.try_into().unwrap()))
    }
    fn bytes(&mut self) -> io::Result<Vec<u8>> {
        let n = self.u32()? as usize;
        Ok(self.take(n)?.to_vec())
    }
    fn str(&mut self) -> io::Result<String> {
        Ok(String::from_utf8_lossy(&self.bytes()?).into_owned())
    }
    fn ride(&mut self) -> io::Result<RideInfo> {
        Ok(RideInfo {
            model: self.str()?,
            texture: self.str()?,
            outfit: self.str()?,
            cc: self.u32()?,
            plate: self.u32()?,
        })
    }
    fn player(&mut self) -> io::Result<Player> {
        Ok(Player {
            id: self.u8()?,
            name: self.str()?,
            ready: self.u8()? != 0,
            ride: self.ride()?,
        })
    }
    fn players(&mut self) -> io::Result<Vec<Player>> {
        let n = (self.u32()? as usize).min(64);
        (0..n).map(|_| self.player()).collect()
    }
    fn note(&mut self) -> io::Result<FileNote> {
        Ok(FileNote {
            to: self.u8()?,
            from: self.u8()?,
            kind: self.u8()?,
            name: self.str()?,
        })
    }
    fn game(&mut self) -> io::Result<GameInfo> {
        Ok(GameInfo {
            event: self.u8()?,
            mode: self.u8()?,
            laps: self.u32()?,
            computers: self.u32()?,
            track: self.str()?,
            course: self.u8()?,
            level: self.u8()?,
            tag_ball: self.u8()? != 0,
            tag_stunts: self.u8()? != 0,
            collisions: self.u8()? != 0,
        })
    }
}

impl Msg {
    pub fn encode(&self) -> Vec<u8> {
        let mut w = W(Vec::new());
        match self {
            Msg::Hello { name, ride } => w.u8(1).str(name).ride(ride),
            Msg::Welcome { id } => w.u8(2).u8(*id),
            Msg::Players(ps) => w.u8(3).players(ps),
            Msg::Ready(r) => w.u8(4).u8(*r as u8),
            Msg::Ride(r) => w.u8(5).ride(r),
            Msg::Chat(t) => w.u8(6).str(t),
            Msg::Game(g) => w.u8(7).game(g),
            Msg::Start { game, players } => w.u8(8).game(game).players(players),
            Msg::Bike {
                racer,
                time,
                kind,
                data,
            } => w.u8(9).u8(*racer).f32(*time).u32(*kind as u32).bytes(data),
            Msg::Finished { racer, time } => w.u8(10).u8(*racer).f32(*time),
            Msg::Leave => w.u8(11),
            Msg::FileAsk(n) => w.u8(12).note(n),
            Msg::FilePart { note, offset, total, data } => w.u8(13).note(note).u32(*offset).u32(*total).bytes(data),
            Msg::FileNone(n) => w.u8(14).note(n),
            Msg::Pos { racer, time, data } => {
                w.u8(15).u8(*racer).f32(*time);
                w.0.extend(data);
                &mut w
            }
        };
        w.0
    }

    pub fn decode(b: &[u8]) -> io::Result<Msg> {
        let mut r = R(b);
        Ok(match r.u8()? {
            1 => Msg::Hello {
                name: r.str()?,
                ride: r.ride()?,
            },
            2 => Msg::Welcome { id: r.u8()? },
            3 => Msg::Players(r.players()?),
            4 => Msg::Ready(r.u8()? != 0),
            5 => Msg::Ride(r.ride()?),
            6 => Msg::Chat(r.str()?),
            7 => Msg::Game(r.game()?),
            8 => Msg::Start {
                game: r.game()?,
                players: r.players()?,
            },
            9 => Msg::Bike {
                racer: r.u8()?,
                time: r.f32()?,
                kind: r.u32()? as i32,
                data: r.bytes()?,
            },
            10 => Msg::Finished {
                racer: r.u8()?,
                time: r.f32()?,
            },
            11 => Msg::Leave,
            12 => Msg::FileAsk(r.note()?),
            13 => Msg::FilePart {
                note: r.note()?,
                offset: r.u32()?,
                total: r.u32()?,
                data: r.bytes()?,
            },
            14 => Msg::FileNone(r.note()?),
            15 => Msg::Pos {
                racer: r.u8()?,
                time: r.f32()?,
                data: r.0.to_vec(),
            },
            _ => {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "unknown message",
                ))
            }
        })
    }
}

/// Where a host is: its address (on the local network, or one asked for),
/// or its race code (through the matchmaking server, as browsers host).
#[cfg(not(target_arch = "wasm32"))]
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Addr {
    Ip(SocketAddr),
    Code(String),
    /// An always-open free roam room's WebSocket address (`wss://…`).
    Room(String),
    /// A game the original Motocross Madness 2 hosts: its DirectPlay
    /// address.
    Orig(std::net::SocketAddrV4),
}
#[cfg(target_arch = "wasm32")]
pub type Addr = String;

#[cfg(not(target_arch = "wasm32"))]
impl std::fmt::Display for Addr {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        match self {
            Addr::Ip(a) => write!(f, "{a}"),
            Addr::Code(c) => write!(f, "race {c}"),
            Addr::Room(_) => write!(f, "the free roam room"),
            Addr::Orig(a) => write!(f, "{}", a.ip()),
        }
    }
}

#[cfg(not(target_arch = "wasm32"))]
impl std::str::FromStr for Addr {
    type Err = std::net::AddrParseError;
    /// A race code, or an address with its port.
    fn from_str(s: &str) -> Result<Addr, Self::Err> {
        let s = s.trim();
        if rtc::is_code(s) {
            return Ok(Addr::Code(s.to_uppercase()));
        }
        if s.starts_with("wss://") || s.starts_with("ws://") {
            return Ok(Addr::Room(s.to_string()));
        }
        s.parse().map(Addr::Ip)
    }
}

/// Desktop WebRTC, for races with browsers and without port forwarding.
#[cfg(all(not(target_arch = "wasm32"), feature = "online"))]
mod rtc;
/// Without the internet services: local network races only.
#[cfg(all(not(target_arch = "wasm32"), not(feature = "online")))]
#[path = "net/rtc_off.rs"]
mod rtc;

/// Racing with the original game on the local network.
#[cfg(not(target_arch = "wasm32"))]
pub mod orig;

/// One connection: to a player, or to the host. A desktop's is a TCP one
/// (the original's way, on the local network) or a data channel.
#[cfg(not(target_arch = "wasm32"))]
enum Link {
    Tcp(TcpStream),
    Rtc(rtc::Channel),
    /// An original game's player, or the original game's host.
    Orig(orig::Peer),
}
#[cfg(target_arch = "wasm32")]
use web::Link;

/// Sends one message: over TCP, its length, then it; a data channel keeps
/// messages apart.
#[cfg(not(target_arch = "wasm32"))]
fn send(link: &mut Link, m: &Msg) -> io::Result<()> {
    let body = m.encode();
    match link {
        Link::Tcp(stream) => {
            let mut frame = (body.len() as u32).to_le_bytes().to_vec();
            frame.extend(body);
            stream.write_all(&frame)
        }
        Link::Rtc(ch) => ch.send(body),
        Link::Orig(p) => p.send(m),
    }
}

#[cfg(target_arch = "wasm32")]
fn send(link: &mut Link, m: &Msg) -> io::Result<()> {
    link.send(m)
}

#[cfg(not(target_arch = "wasm32"))]
fn receive(stream: &mut TcpStream) -> io::Result<Msg> {
    let mut len = [0u8; 4];
    stream.read_exact(&mut len)?;
    let n = u32::from_le_bytes(len) as usize;
    if n > 1 << 20 {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "message too long",
        ));
    }
    let mut body = vec![0u8; n];
    stream.read_exact(&mut body)?;
    Msg::decode(&body)
}

/// The next player's number from `next`: never the host's (0), an empty
/// place's ([`EMPTY`]) or 255, going round again after 249, so a server
/// that runs for weeks never runs out (a number still in use is turned
/// away in [`Session::poll`]).
#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn take_id(next: &AtomicU8) -> u8 {
    loop {
        let id = next.fetch_add(1, Ordering::Relaxed);
        if (1..250).contains(&id) {
            return id;
        }
        let _ = next.compare_exchange(id.wrapping_add(1), 1, Ordering::Relaxed, Ordering::Relaxed);
    }
}

/// A connection to the host at `addr` (not an original's), whose news
/// comes through `tx` as player 0's; and the host's port, if it has one.
#[cfg(not(target_arch = "wasm32"))]
fn connect(addr: &Addr, tx: Sender<In>) -> io::Result<(Link, u16)> {
    Ok(match addr {
        Addr::Ip(addr) => {
            let stream = TcpStream::connect_timeout(addr, Duration::from_secs(3))?;
            stream.set_nodelay(true)?;
            reader(0, stream.try_clone()?, tx);
            (Link::Tcp(stream), addr.port())
        }
        Addr::Code(code) => (Link::Rtc(rtc::join(code, tx)), 0),
        Addr::Room(url) => (Link::Rtc(rtc::room(url, tx)), 0),
        Addr::Orig(_) => return Err(io::Error::new(io::ErrorKind::Unsupported, "an original's game")),
    })
}

/// What the connections' threads tell the session.
enum In {
    Joined(u8, Link),
    Got(u8, Msg),
    Gone(u8),
    /// A line for the lobby's chat (how players elsewhere can join).
    #[cfg_attr(target_arch = "wasm32", allow(dead_code))]
    Note(String),
}

/// Reads a connection until it closes.
#[cfg(not(target_arch = "wasm32"))]
fn reader(id: u8, mut stream: TcpStream, tx: Sender<In>) {
    std::thread::spawn(move || {
        while let Ok(m) = receive(&mut stream) {
            if tx.send(In::Got(id, m)).is_err() {
                return;
            }
        }
        let _ = tx.send(In::Gone(id));
    });
}

/// What the session heard, for the lobby and the race.
#[derive(Debug, Clone, PartialEq)]
pub enum Heard {
    /// The players changed (someone came, went, readied or changed bike).
    Players,
    Chat(String),
    Game(GameInfo),
    Start {
        game: GameInfo,
        players: Vec<Player>,
    },
    Bike {
        racer: u8,
        time: f32,
        kind: i32,
        data: Vec<u8>,
    },
    Finished {
        racer: u8,
        time: f32,
    },
    /// The host has gone; the session is over.
    Lost,
    /// A lobby download meant for this player (the lobby downloads extra).
    File(Msg),
}

pub struct Session {
    pub host: bool,
    /// This player's number; the host is 0.
    pub me: u8,
    pub players: Vec<Player>,
    pub game: Option<GameInfo>,
    /// The connections: the host's to each player, a player's to the host
    /// (as 0).
    peers: Vec<(u8, Link)>,
    rx: Receiver<In>,
    stop: Arc<AtomicBool>,
    /// The host's session name, and its track as the game shows it (the
    /// lobby keeps it up to date), for the server browser.
    pub name: String,
    pub title: String,
    /// The host has started a race and it isn't over.
    pub racing: bool,
    /// The host's free roam session, while it rides in one.
    pub roam: Option<Roam>,
    /// An always-open server (`--serve`): it hosts without riding, so it
    /// isn't one of the players and every place is free for them.
    pub dedicated: bool,
    /// In a free roam room on the leaderboard server, where bikes go
    /// packed small ([`Msg::Pos`]).
    pub room: bool,
    /// The host's race in the server browser, if it is listed.
    listing: Option<crate::servers::Listing>,
    /// Lines for the lobby's chat: what the server browser said.
    pub notes: Vec<String>,
    /// In a browser: where the page's news goes, and the next player's
    /// number.
    #[cfg(target_arch = "wasm32")]
    tx: Sender<In>,
    #[cfg(target_arch = "wasm32")]
    next: u8,
    /// The page's connections and the players they are, as soon as the
    /// page tells of them (before the queue reaches `peers`).
    #[cfg(target_arch = "wasm32")]
    ids: Vec<(u32, u8)>,
    /// The host's port (the tests join it).
    #[cfg(not(target_arch = "wasm32"))]
    #[cfg_attr(not(test), allow(dead_code))]
    pub port: u16,
    /// A desktop host's place on the matchmaking server, and the race
    /// code the lobby was last told.
    #[cfg(not(target_arch = "wasm32"))]
    rtc: Option<Arc<rtc::Hosting>>,
    #[cfg(not(target_arch = "wasm32"))]
    code: String,
}

impl Session {
    /// Hosts a session called `name` on [`PORT`] (or the next free port),
    /// answering finders on the local network.
    #[cfg(not(target_arch = "wasm32"))]
    pub fn host(name: &str, me: Player) -> io::Result<Session> {
        let listener = (0..8)
            .find_map(|k| TcpListener::bind(("0.0.0.0", PORT + k)).ok())
            .ok_or_else(|| io::Error::new(io::ErrorKind::AddrInUse, "no free port"))?;
        let port = listener.local_addr()?.port();
        let (tx, rx) = channel();
        let stop = Arc::new(AtomicBool::new(false));
        let next = Arc::new(AtomicU8::new(1));
        {
            let (tx, stop, next) = (tx.clone(), stop.clone(), next.clone());
            std::thread::spawn(move || {
                for stream in listener.incoming() {
                    if stop.load(Ordering::Relaxed) {
                        return;
                    }
                    let Ok(stream) = stream else { continue };
                    let _ = stream.set_nodelay(true);
                    let id = take_id(&next);
                    let Ok(read) = stream.try_clone() else {
                        continue;
                    };
                    reader(id, read, tx.clone());
                    if tx.send(In::Joined(id, Link::Tcp(stream))).is_err() {
                        return;
                    }
                }
            });
        }
        answer_finders(name.to_string(), port, stop.clone());
        // The original game's players find and join it too.
        if !cfg!(test) || (std::env::var_os("MM2_ORIG_LIVE").is_some() && std::env::var_os("MM2_ORIG_RELAY").is_none()) {
            orig::host(name, (!me.name.is_empty()).then_some(&Player { id: 0, ..me.clone() }), tx.clone(), next.clone(), stop.clone());
        }
        // Browsers and players elsewhere come by the race code (not in the
        // tests, unless they have a matchmaking server of their own).
        let rtc = (!cfg!(test) || std::env::var_os("MM2_PEER_SERVER").is_some())
            .then(|| rtc::host(name.to_string(), next, tx, stop.clone()));
        Ok(Session {
            host: true,
            me: 0,
            players: vec![Player { id: 0, ..me }],
            game: None,
            peers: Vec::new(),
            rx,
            stop,
            name: name.to_string(),
            title: String::new(),
            racing: false,
            roam: None,
            dedicated: false,
            room: false,
            listing: crate::servers::Listing::new(),
            notes: Vec::new(),
            port,
            rtc,
            code: String::new(),
        })
    }

    /// An always-open server called `name`: a host that doesn't ride and
    /// isn't one of the players (`--serve`).
    #[cfg(not(target_arch = "wasm32"))]
    pub fn serve(name: &str) -> io::Result<Session> {
        let mut s = Session::host(name, Player::default())?;
        s.players.clear();
        s.dedicated = true;
        Ok(s)
    }

    /// Sends `m` to player `id` alone (the host's way to greet one).
    pub fn tell(&mut self, id: u8, m: &Msg) {
        if let Some((_, link)) = self.peers.iter_mut().find(|(p, _)| *p == id) {
            let _ = send(link, m);
        }
    }

    /// Joins the session at `addr` (or with that race code) as `me`.
    #[cfg(not(target_arch = "wasm32"))]
    pub fn join(addr: Addr, me: Player) -> io::Result<Session> {
        let (tx, rx) = channel();
        let (mut link, port) = match &addr {
            Addr::Orig(at) => (orig::join(*at, &me, tx)?, 0),
            _ => connect(&addr, tx)?,
        };
        send(
            &mut link,
            &Msg::Hello {
                name: me.name.clone(),
                ride: me.ride.clone(),
            },
        )?;
        Ok(Session {
            host: false,
            me: u8::MAX,
            players: Vec::new(),
            game: None,
            peers: vec![(0, link)],
            rx,
            stop: Arc::new(AtomicBool::new(false)),
            name: String::new(),
            title: String::new(),
            racing: false,
            roam: None,
            dedicated: false,
            room: matches!(addr, Addr::Room(_)),
            listing: None,
            notes: Vec::new(),
            port,
            rtc: None,
            code: String::new(),
        })
    }

    /// Sends to everyone but `except`.
    fn broadcast(&mut self, m: &Msg, except: Option<u8>) {
        let mut gone = Vec::new();
        for (id, s) in &mut self.peers {
            if Some(*id) != except && send(s, m).is_err() {
                gone.push(*id);
            }
        }
        self.peers.retain(|(id, _)| !gone.contains(id));
    }

    /// What this player does: to the host, or from the host to everyone.
    pub fn say(&mut self, m: Msg) {
        if self.host {
            match &m {
                Msg::Ready(r) => {
                    if let Some(p) = self.players.iter_mut().find(|p| p.id == 0) {
                        p.ready = *r;
                    }
                    let ps = Msg::Players(self.players.clone());
                    self.broadcast(&ps, None);
                    return;
                }
                Msg::Ride(r) => {
                    if let Some(p) = self.players.iter_mut().find(|p| p.id == 0) {
                        p.ride = r.clone();
                    }
                    let ps = Msg::Players(self.players.clone());
                    self.broadcast(&ps, None);
                    return;
                }
                Msg::Game(g) => self.game = Some(g.clone()),
                Msg::Start { game, players } => {
                    self.racing = true;
                    self.roam = is_roam(game).then(|| Roam {
                        game: game.clone(),
                        places: players.iter().map(|p| (p.id != EMPTY).then_some(p.id)).collect(),
                    });
                }
                _ => {}
            }
            self.broadcast(&m, None);
        } else {
            self.broadcast(&m, None);
        }
    }

    /// Everything heard since last time; the host also answers and passes
    /// messages on.
    pub fn poll(&mut self) -> Vec<Heard> {
        #[cfg(target_arch = "wasm32")]
        self.pump();
        let mut out = Vec::new();
        while let Ok(i) = self.rx.try_recv() {
            match i {
                In::Joined(id, stream) => {
                    if self.players.len() >= MAX_PLAYERS || self.peers.iter().any(|(p, _)| *p == id) {
                        continue;
                    }
                    self.peers.push((id, stream));
                }
                In::Gone(id) => {
                    self.peers.retain(|(p, _)| *p != id);
                    if !self.host {
                        out.push(Heard::Lost);
                        continue;
                    }
                    self.players.retain(|p| p.id != id);
                    let ps = Msg::Players(self.players.clone());
                    self.broadcast(&ps, None);
                    out.push(Heard::Players);
                }
                In::Got(from, m) => self.got(from, m, &mut out),
                In::Note(line) => self.notes.push(line),
            }
        }
        if self.host && self.roam.is_some() {
            self.drop_in_out(&mut out);
        }
        #[cfg(not(target_arch = "wasm32"))]
        if self.host {
            self.tell_code();
        }
        self.list();
        out
    }

    /// A free roam session's comings and goings, on the host: a place
    /// whose player has gone or is no longer ready (back in the lobby) is
    /// free again, and a ready player not riding takes a free place and is
    /// sent the start. Everyone riding hears who is where.
    fn drop_in_out(&mut self, out: &mut Vec<Heard>) {
        let Some(mut roam) = self.roam.take() else { return };
        let before = roam.places.clone();
        let ready = |id: u8, ps: &[Player]| ps.iter().any(|p| p.id == id && p.ready);
        // The host rides in the first place, unless it is a server.
        let first = usize::from(!self.dedicated);
        for place in roam.places.iter_mut().skip(first) {
            if place.is_some_and(|id| !ready(id, &self.players)) {
                *place = None;
            }
        }
        for p in self.players.iter().filter(|p| p.ready && p.id != self.me) {
            if roam.places.contains(&Some(p.id)) {
                continue;
            }
            if let Some(free) = roam.places.iter_mut().skip(first).find(|x| x.is_none()) {
                *free = Some(p.id);
            }
        }
        if roam.places != before {
            let start = Msg::Start { game: roam.game.clone(), players: roam.players(&self.players) };
            // To those riding and those dropping in; the others are in the
            // lobby, not ready, and would take it as a race to join.
            let riding: Vec<u8> = roam.places.iter().flatten().copied().filter(|&id| id != self.me).collect();
            for (id, link) in &mut self.peers {
                if riding.contains(id) {
                    let _ = send(link, &start);
                }
            }
            if let Msg::Start { players, game } = start {
                out.push(Heard::Start { game, players });
            }
        }
        self.roam = Some(roam);
    }

    /// The race code being hosted, once the matchmaking server has it.
    pub fn code(&self) -> String {
        #[cfg(not(target_arch = "wasm32"))]
        return self.rtc.as_ref().map(|h| h.code.lock().unwrap().clone()).unwrap_or_default();
        #[cfg(target_arch = "wasm32")]
        return web::code();
    }

    /// Tells the lobby the race code when it comes (or changes).
    #[cfg(not(target_arch = "wasm32"))]
    fn tell_code(&mut self) {
        let code = self.code();
        if !code.is_empty() && code != self.code {
            self.notes.push(format!(
                "Race code: {code}. Anyone can join with it, in the game or browser."
            ));
        }
        self.code = code;
    }

    /// Tells the server browser of the host's race, when it's time.
    fn list(&mut self) {
        let Some(mut listing) = self.listing.take() else {
            return;
        };
        let race = mm2_settings::races::OpenRace {
            address: String::new(),
            name: self.name.clone(),
            event: self.game.as_ref().map_or(0, |g| g.event as u32),
            track: self.title.clone(),
            players: self.players.len() as u32,
            // Free roam is never "racing": anyone can drop in.
            racing: self.racing && self.roam.is_none(),
            version: env!("CARGO_PKG_VERSION").into(),
        };
        // Listed by race code, which browsers and players anywhere can
        // join without port forwarding.
        #[cfg(not(target_arch = "wasm32"))]
        let place = Some(self.code()).filter(|c| !c.is_empty()).map(|c| ("web", c));
        #[cfg(target_arch = "wasm32")]
        let place = Some(web::code()).filter(|c| !c.is_empty()).map(|c| ("web", c));
        if let Some(note) = listing.tick(place, &race) {
            self.notes.push(note);
        }
        self.listing = Some(listing);
    }

    fn got(&mut self, from: u8, m: Msg, out: &mut Vec<Heard>) {
        if let Some(m) = self.route_file(from, m, out) {
            self.got_game(from, m, out);
        }
    }

    /// A lobby download's message: the host stamps who sent it and passes
    /// it on unless it is for the host; one for this player is heard.
    /// Anything else comes back to be handled as usual.
    fn route_file(&mut self, from: u8, m: Msg, out: &mut Vec<Heard>) -> Option<Msg> {
        let stamp = |n: &mut FileNote| {
            if self.host {
                n.from = from;
            }
        };
        let mut m = m;
        let note = match &mut m {
            Msg::FileAsk(n) | Msg::FileNone(n) => n,
            Msg::FilePart { note, .. } => note,
            _ => return Some(m),
        };
        stamp(note);
        let to = note.to;
        if self.host && to != self.me {
            if let Some((_, link)) = self.peers.iter_mut().find(|(p, _)| *p == to) {
                let _ = send(link, &m);
            }
        } else if to == self.me || !self.host {
            out.push(Heard::File(m));
        }
        None
    }

    /// Sends a lobby download's message: to the host, which passes it on,
    /// or from the host straight to the player it is for.
    pub fn send_file(&mut self, mut m: Msg) {
        let me = self.me;
        let to = match &mut m {
            Msg::FileAsk(n) | Msg::FileNone(n) => {
                n.from = me;
                n.to
            }
            Msg::FilePart { note, .. } => {
                note.from = me;
                note.to
            }
            _ => return,
        };
        let target = if self.host { to } else { 0 };
        if let Some((_, link)) = self.peers.iter_mut().find(|(p, _)| *p == target) {
            let _ = send(link, &m);
        }
    }

    fn got_game(&mut self, from: u8, m: Msg, out: &mut Vec<Heard>) {
        if self.host {
            match m {
                Msg::Hello { name, ride } => {
                    self.players.push(Player {
                        id: from,
                        name,
                        ready: false,
                        ride,
                    });
                    if let Some((_, s)) = self.peers.iter_mut().find(|(id, _)| *id == from) {
                        let _ = send(s, &Msg::Welcome { id: from });
                        if let Some(g) = &self.game {
                            let _ = send(s, &Msg::Game(g.clone()));
                        }
                    }
                    let ps = Msg::Players(self.players.clone());
                    self.broadcast(&ps, None);
                    out.push(Heard::Players);
                }
                Msg::Ready(r) => {
                    if let Some(p) = self.players.iter_mut().find(|p| p.id == from) {
                        p.ready = r;
                    }
                    let ps = Msg::Players(self.players.clone());
                    self.broadcast(&ps, None);
                    out.push(Heard::Players);
                }
                Msg::Ride(r) => {
                    if let Some(p) = self.players.iter_mut().find(|p| p.id == from) {
                        p.ride = r;
                    }
                    let ps = Msg::Players(self.players.clone());
                    self.broadcast(&ps, None);
                    out.push(Heard::Players);
                }
                Msg::Chat(t) => {
                    // Rude words starred, for everyone.
                    let t = mm2_settings::clean::mask(&t);
                    self.broadcast(&Msg::Chat(t.clone()), None);
                    out.push(Heard::Chat(t));
                }
                Msg::Bike {
                    racer,
                    time,
                    kind,
                    data,
                } => {
                    let m = Msg::Bike {
                        racer,
                        time,
                        kind,
                        data,
                    };
                    self.broadcast(&m, Some(from));
                    if let Msg::Bike {
                        racer,
                        time,
                        kind,
                        data,
                    } = m
                    {
                        out.push(Heard::Bike {
                            racer,
                            time,
                            kind,
                            data,
                        });
                    }
                }
                Msg::Finished { racer, time } => {
                    self.broadcast(&Msg::Finished { racer, time }, Some(from));
                    out.push(Heard::Finished { racer, time });
                }
                Msg::Leave => {
                    self.peers.retain(|(p, _)| *p != from);
                    self.players.retain(|p| p.id != from);
                    let ps = Msg::Players(self.players.clone());
                    self.broadcast(&ps, None);
                    out.push(Heard::Players);
                }
                _ => {}
            }
            return;
        }
        match m {
            Msg::Welcome { id } => self.me = id,
            Msg::Players(ps) => {
                self.players = ps;
                out.push(Heard::Players);
            }
            Msg::Chat(t) => out.push(Heard::Chat(mm2_settings::clean::mask(&t))),
            Msg::Game(g) => {
                self.game = Some(g.clone());
                out.push(Heard::Game(g));
            }
            Msg::Start { game, players } => out.push(Heard::Start { game, players }),
            Msg::Bike {
                racer,
                time,
                kind,
                data,
            } => out.push(Heard::Bike {
                racer,
                time,
                kind,
                data,
            }),
            Msg::Finished { racer, time } => out.push(Heard::Finished { racer, time }),
            Msg::Pos { racer, time, data } => {
                if let Some(st) = mm2_formats::vcr::State::small(&data) {
                    out.push(Heard::Bike { racer, time, kind: mm2_formats::vcr::FULL, data: st.write_full() });
                }
            }
            Msg::Leave => out.push(Heard::Lost),
            _ => {}
        }
    }

    /// The host sends player `id` away: they hear the session end.
    pub fn remove(&mut self, id: u8) {
        if !self.host || id == self.me {
            return;
        }
        if let Some((_, link)) = self.peers.iter_mut().find(|(p, _)| *p == id) {
            let _ = send(link, &Msg::Leave);
        }
        self.peers.retain(|(p, _)| *p != id);
        self.players.retain(|p| p.id != id);
        let ps = Msg::Players(self.players.clone());
        self.broadcast(&ps, None);
    }


    pub fn leave(&mut self) {
        if let Some(l) = self.listing.take() {
            l.end();
        }
        self.broadcast(&Msg::Leave, None);
        self.stop.store(true, Ordering::Relaxed);
        self.peers.clear();
        #[cfg(target_arch = "wasm32")]
        web::stop();
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        self.leave();
    }
}

/// Answers finders' broadcasts with the session's name and port.
#[cfg(not(target_arch = "wasm32"))]
fn answer_finders(name: String, port: u16, stop: Arc<AtomicBool>) {
    let Ok(sock) = UdpSocket::bind(("0.0.0.0", PORT)) else {
        eprintln!("cannot answer on UDP {PORT}; players must join by address");
        return;
    };
    let _ = sock.set_read_timeout(Some(Duration::from_millis(500)));
    std::thread::spawn(move || {
        let mut buf = [0u8; 64];
        while !stop.load(Ordering::Relaxed) {
            if let Ok((n, from)) = sock.recv_from(&mut buf) {
                if &buf[..n] == ASK {
                    let mut reply = ANSWER.to_vec();
                    reply.extend(port.to_le_bytes());
                    reply.extend(name.as_bytes());
                    let _ = sock.send_to(&reply, from);
                }
            }
        }
    });
}

/// A session a finder heard of.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Found {
    pub name: String,
    pub addr: Addr,
    /// For a race from the server browser, its list line
    /// ([`crate::servers::line`]): where and how many; empty for one
    /// found nearby or asked.
    pub line: String,
    /// A free roam server's (riders drop in and out any time).
    pub roam: bool,
}

impl Found {
    /// Its line in the Host or Join box's list.
    pub fn shown(&self) -> String {
        if self.line.is_empty() { self.name.clone() } else { format!("{}  ({})", self.name, self.line) }
    }
}

/// Whether a race found is the one at `typed`, a race code or address
/// as the player typed it (an address with or without its port).
#[cfg(not(target_arch = "wasm32"))]
pub fn is_at(addr: &Addr, typed: &str) -> bool {
    let t = typed.trim();
    match addr {
        Addr::Code(c) => c.eq_ignore_ascii_case(t),
        Addr::Room(u) => u == t,
        Addr::Orig(a) => t.split(':').next().and_then(|i| i.parse::<std::net::Ipv4Addr>().ok()).is_some_and(|i| i == *a.ip()),
        Addr::Ip(a) => {
            t.parse::<SocketAddr>().is_ok_and(|s| s == *a) || t.parse::<std::net::IpAddr>().is_ok_and(|i| i == a.ip())
        }
    }
}
#[cfg(target_arch = "wasm32")]
pub fn is_at(addr: &Addr, typed: &str) -> bool {
    addr.trim().eq_ignore_ascii_case(typed.trim())
}

/// Adds the server browser's races to `found`, after those found nearby.
/// Whether the list changed.
fn add_listed(found: &mut Vec<Found>, browser: &mut crate::servers::Browser) -> bool {
    if !browser.tick() {
        return false;
    }
    found.retain(|f| f.line.is_empty());
    // In a steady order, so a picked line stays put as the list updates.
    let mut races = browser.races.clone();
    races.sort_by_key(|r| (r.racing, r.name.to_lowercase(), r.address.clone()));
    for r in &races {
        #[cfg(not(target_arch = "wasm32"))]
        let Ok(addr) = r.address.parse::<Addr>() else { continue };
        #[cfg(target_arch = "wasm32")]
        let addr = r.address.clone();
        if !found.iter().any(|f| f.addr == addr) {
            found.push(Found { name: r.name.clone(), addr, line: crate::servers::line(r), roam: crate::servers::is_roam(r) });
        }
    }
    true
}

/// Looks for sessions: asks the local network, and any addresses in
/// `MM2_JOIN` (comma separated), every second.
#[cfg(not(target_arch = "wasm32"))]
pub struct Finder {
    sock: Option<UdpSocket>,
    asked: Option<Instant>,
    pub found: Vec<Found>,
    /// Hosts asked directly, by address or name, with or without a port:
    /// `MM2_JOIN`'s and the TCP/IP box's.
    pub hosts: Vec<String>,
    browser: crate::servers::Browser,
    /// The original game's games on the local network.
    orig: Option<orig::Looker>,
}

#[cfg(not(target_arch = "wasm32"))]
impl Finder {
    pub fn new() -> Finder {
        let sock = UdpSocket::bind(("0.0.0.0", 0)).ok();
        if let Some(s) = &sock {
            let _ = s.set_broadcast(true);
            let _ = s.set_nonblocking(true);
        }
        let hosts: Vec<String> = std::env::var("MM2_JOIN")
            .unwrap_or_default()
            .split(',')
            .map(|a| a.trim().to_string())
            .filter(|a| !a.is_empty())
            .collect();
        let ips = hosts.iter().filter_map(|h: &String| h.split(':').next()?.parse().ok()).collect();
        Finder {
            sock,
            asked: None,
            found: Vec::new(),
            hosts,
            browser: Default::default(),
            orig: orig::Looker::new(ips),
        }
    }

    /// Asks again if a second has passed, and takes the answers. Whether
    /// the list changed.
    pub fn tick(&mut self) -> bool {
        let listed = add_listed(&mut self.found, &mut self.browser) | self.add_orig();
        let Some(sock) = &self.sock else {
            return listed;
        };
        if self
            .asked
            .is_none_or(|t| t.elapsed() > Duration::from_secs(1))
        {
            self.asked = Some(Instant::now());
            let _ = sock.send_to(ASK, ("255.255.255.255", PORT));
            let _ = sock.send_to(ASK, ("127.0.0.1", PORT));
            for a in &self.hosts {
                // A race code: joined through the matchmaking server.
                if rtc::is_code(a) {
                    continue;
                }
                let a = if a.contains(':') {
                    a.to_string()
                } else {
                    format!("{a}:{PORT}")
                };
                let _ = sock.send_to(ASK, a.as_str());
            }
        }
        let mut changed = false;
        let mut buf = [0u8; 128];
        while let Ok((n, from)) = sock.recv_from(&mut buf) {
            if n < 6 || &buf[..4] != ANSWER {
                continue;
            }
            let port = u16::from_le_bytes([buf[4], buf[5]]);
            let name = String::from_utf8_lossy(&buf[6..n]).into_owned();
            let addr = Addr::Ip(SocketAddr::new(from.ip(), port));
            // Found nearby: before the server browser's line for it.
            if let Some(i) = self.found.iter().position(|f| f.addr == addr && !f.line.is_empty()) {
                self.found.remove(i);
            }
            if !self.found.iter().any(|f| f.addr == addr) {
                let at = self.found.iter().position(|f| !f.line.is_empty()).unwrap_or(self.found.len());
                self.found.insert(at, Found { name, addr, line: String::new(), roam: false });
                changed = true;
            }
        }
        for h in &self.hosts {
            if let Ok(addr @ Addr::Code(_)) = h.parse::<Addr>() {
                if !self.found.iter().any(|f| f.addr == addr) {
                    let Addr::Code(name) = &addr else { continue };
                    let name = format!("Race {name}");
                    let at = self.found.iter().position(|f| !f.line.is_empty()).unwrap_or(self.found.len());
                    self.found.insert(at, Found { name, addr, line: String::new(), roam: false });
                    changed = true;
                }
            }
        }
        changed || listed
    }
}

#[cfg(not(target_arch = "wasm32"))]
impl Finder {
    /// The original game's games, after those found nearby: a line
    /// each, gone when the game is.
    fn add_orig(&mut self) -> bool {
        let Some(l) = &self.orig else { return false };
        // Addresses typed since: the original's games there too.
        for h in &self.hosts {
            if let Some(ip) = h.split(':').next().and_then(|i| i.trim().parse().ok()) {
                l.ask(ip);
            }
        }
        let now: Vec<(String, std::net::SocketAddrV4)> = l.found.lock().map(|f| f.clone()).unwrap_or_default();
        let before = self.found.len();
        self.found.retain(|f| !matches!(&f.addr, Addr::Orig(a) if !now.iter().any(|(_, h)| h == a)));
        let mut changed = before != self.found.len();
        for (name, host) in now {
            let addr = Addr::Orig(host);
            if !self.found.iter().any(|f| f.addr == addr) {
                let at = self.found.iter().position(|f| !f.line.is_empty()).unwrap_or(self.found.len());
                self.found.insert(at, Found { name: format!("{name} (original MM2)"), addr, line: String::new(), roam: false });
                changed = true;
            }
        }
        changed
    }
}

/// The session the lobby made, kept for the race.
pub static SESSION: Mutex<Option<Session>> = Mutex::new(None);

/// Runs `f` on the session, if there is one.
pub fn with<T>(f: impl FnOnce(&mut Session) -> T) -> Option<T> {
    SESSION.lock().ok()?.as_mut().map(f)
}

pub fn set(s: Option<Session>) {
    if let Ok(mut g) = SESSION.lock() {
        *g = s;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The sessions here share the finders' port, so one runs at a time.
    static ONE_AT_A_TIME: Mutex<()> = Mutex::new(());

    #[test]
    fn messages_go_both_ways() {
        let ride = RideInfo {
            model: "honda.mcf".into(),
            texture: "x.tga".into(),
            outfit: "o.tga".into(),
            cc: 250,
            plate: 107,
        };
        let player = Player {
            id: 3,
            name: "Mike".into(),
            ready: true,
            ride: ride.clone(),
        };
        let game = GameInfo {
            event: 4,
            mode: 1,
            laps: 5,
            computers: 2,
            track: "TAG01".into(),
            course: 1,
            level: 2,
            tag_ball: true,
            tag_stunts: false,
            collisions: true,
        };
        for m in [
            Msg::Hello {
                name: "Mike".into(),
                ride: ride.clone(),
            },
            Msg::Welcome { id: 2 },
            Msg::Players(vec![player.clone(), Player::default()]),
            Msg::Ready(true),
            Msg::Ride(ride),
            Msg::Chat("hi".into()),
            Msg::Game(game.clone()),
            Msg::Start {
                game,
                players: vec![player],
            },
            Msg::Bike {
                racer: 1,
                time: 3.5,
                kind: 1,
                data: vec![1, 2, 3],
            },
            Msg::Finished {
                racer: 2,
                time: 99.0,
            },
            Msg::Leave,
            Msg::FileAsk(FileNote { to: 2, from: 1, kind: FILE_TRACK, name: "3:MYSX".into() }),
            Msg::FilePart {
                note: FileNote { to: 1, from: 2, kind: FILE_BIKE, name: "red.tga".into() },
                offset: 60,
                total: 120,
                data: vec![7; 60],
            },
            Msg::FileNone(FileNote { to: 1, from: 0, kind: FILE_RIDER, name: "r.tga".into() }),
        ] {
            assert_eq!(Msg::decode(&m.encode()).unwrap(), m);
        }
    }

    /// A host and a player on this machine: the player joins, both see
    /// each other, chat goes round and a bike packet is passed on.
    #[test]
    /// With the original game (`MM2_ORIG_LIVE=1`, its demo running on
    /// this network): hosts Quarry01's stunt event for it, waits for an
    /// original player to press Ready, starts, and rides a bike there.
    #[test]
    #[ignore]
    fn live_original_joins() {
        if std::env::var_os("MM2_ORIG_LIVE").is_none() {
            return;
        }
        if let Some(dir) = std::env::var_os("MM2_ORIG_GAME") {
            orig::set_game_dir(std::path::Path::new(&dir));
        }
        let ride = RideInfo { model: "suzuki.mcf".into(), texture: "Kazuyuki250_08.tga".into(), outfit: "Rainbow01_08.tga".into(), cc: 250, plate: 7 };
        let mut host = Session::host("OpenRace", Player { name: "OpenHost".into(), ride, ..Player::default() }).unwrap();
        // MM2_ORIG_RELAY: the originals come in through a bridge, as from
        // far away (the launcher's --bridge).
        if std::env::var_os("MM2_ORIG_RELAY").is_some() {
            let at = Addr::Ip(SocketAddr::from(([127, 0, 0, 1], host.port)));
            orig::relay(at, "RelayRace", Arc::new(AtomicBool::new(false)), |l| eprintln!("relay: {l}")).unwrap();
        }
        let game = GameInfo { event: 0, mode: 1, laps: 2, track: "Quarry01".into(), level: 2, collisions: true, ..Default::default() };
        host.say(Msg::Game(game.clone()));
        let bike = std::env::var("MM2_ORIG_BIKE").ok().map(|h| (0..h.len()).step_by(2).map(|i| u8::from_str_radix(&h[i..i + 2], 16).unwrap()).collect::<Vec<u8>>());
        let start = Instant::now();
        let mut started: Option<Instant> = None;
        let (mut bikes, mut last) = (0, String::new());
        while start.elapsed() < Duration::from_secs(400) {
            for h in host.poll() {
                match h {
                    Heard::Bike { racer, kind, data, .. } => {
                        bikes += 1;
                        if bikes % 40 == 1 {
                            let st = mm2_formats::vcr::State::full(&data);
                            eprintln!("bike {racer} kind {kind} {:?}", st.map(|s| s.position));
                        }
                    }
                    h => eprintln!("heard {h:?}"),
                }
            }
            let now = format!("{:?}", host.players.iter().map(|p| (p.id, p.name.clone(), p.ready)).collect::<Vec<_>>());
            if now != last {
                eprintln!("players {now}");
                last = now;
            }
            let others_ready = host.players.len() > 1 && host.players.iter().filter(|p| p.id != 0).all(|p| p.ready);
            if started.is_none() && others_ready {
                host.say(Msg::Ready(true));
                std::thread::sleep(Duration::from_millis(500));
                host.say(Msg::Start { game: game.clone(), players: host.players.clone() });
                started = Some(Instant::now());
                eprintln!("started");
            }
            if let (Some(t), Some(b)) = (started, &bike) {
                if let Some(mut st) = mm2_formats::vcr::State::full(b) {
                    st.clock = (t.elapsed().as_millis() as u32).max(1);
                    st.index = 0;
                    host.say(Msg::Bike { racer: 0, time: t.elapsed().as_secs_f32(), kind: mm2_formats::vcr::FULL, data: st.write_full() });
                }
            }
            if started.is_some_and(|t| t.elapsed() > Duration::from_secs(150)) {
                break;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        eprintln!("heard {bikes} bikes");
    }

    /// With the original game hosting on this network (`MM2_ORIG_LIVE=1`,
    /// `MM2_ORIG_AT=ip:port`): joins, presses Ready, and rides when it
    /// starts.
    #[test]
    #[ignore]
    fn live_join_original() {
        let Ok(at) = std::env::var("MM2_ORIG_AT") else { return };
        let at: std::net::SocketAddrV4 = at.parse().unwrap();
        let ride = RideInfo { model: "suzuki.mcf".into(), texture: "Kazuyuki250_08.tga".into(), outfit: "Rainbow01_08.tga".into(), cc: 250, plate: 9 };
        let mut s = Session::join(Addr::Orig(at), Player { name: "OpenJoin".into(), ride, ..Player::default() }).unwrap();
        let bike = std::env::var("MM2_ORIG_BIKE").ok().map(|h| (0..h.len()).step_by(2).map(|i| u8::from_str_radix(&h[i..i + 2], 16).unwrap()).collect::<Vec<u8>>());
        let start = Instant::now();
        let mut race: Option<(Instant, usize)> = None;
        let mut bikes = 0;
        let mut readied = false;
        while start.elapsed() < Duration::from_secs(400) {
            for h in s.poll() {
                match h {
                    Heard::Bike { racer, kind, data, .. } => {
                        bikes += 1;
                        if bikes % 40 == 1 {
                            eprintln!("bike {racer} kind {kind} {:?}", mm2_formats::vcr::State::full(&data).map(|s| s.position));
                        }
                    }
                    Heard::Start { players, game } => {
                        let me = players.iter().position(|p| p.id == s.me).unwrap_or(0);
                        eprintln!("start {game:?} me {me} {:?}", players.iter().map(|p| &p.name).collect::<Vec<_>>());
                        race = Some((Instant::now(), me));
                    }
                    h => eprintln!("heard {h:?}"),
                }
            }
            if !readied && s.me != u8::MAX && start.elapsed() > Duration::from_secs(3) {
                s.say(Msg::Ready(true));
                s.say(Msg::Chat("OpenJoin: hello from OpenMCM2".into()));
                readied = true;
            }
            if let (Some((t, me)), Some(b)) = (race, &bike) {
                if let Some(mut st) = mm2_formats::vcr::State::full(b) {
                    st.clock = (t.elapsed().as_millis() as u32).max(1);
                    s.say(Msg::Bike { racer: me as u8, time: t.elapsed().as_secs_f32(), kind: mm2_formats::vcr::FULL, data: st.write_full() });
                }
            }
            if race.is_some_and(|(t, _)| t.elapsed() > Duration::from_secs(150)) {
                break;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        eprintln!("heard {bikes} bikes");
    }

    fn a_session_on_this_machine() {
        let _one = ONE_AT_A_TIME.lock().unwrap_or_else(|e| e.into_inner());
        let me = |name: &str| Player {
            name: name.into(),
            ..Player::default()
        };
        let mut host = Session::host("test", me("Host")).unwrap();
        let port = host.port;
        let addr: SocketAddr = format!("127.0.0.1:{port}").parse().unwrap();
        let mut guest = Session::join(Addr::Ip(addr), me("Guest")).unwrap();
        let wait = |f: &mut dyn FnMut() -> bool| {
            let start = Instant::now();
            while !f() {
                // Generous: CI runners are slow while other tests run.
                assert!(start.elapsed() < Duration::from_secs(30), "timed out");
                std::thread::sleep(Duration::from_millis(10));
            }
        };
        wait(&mut || {
            host.poll();
            guest.poll();
            guest.players.iter().any(|p| p.name == "Host") && guest.me != u8::MAX
        });
        assert!(host.players.iter().any(|p| p.name == "Guest"));
        guest.say(Msg::Chat("Guest: hello".into()));
        let mut heard = Vec::new();
        wait(&mut || {
            heard.extend(host.poll());
            heard.contains(&Heard::Chat("Guest: hello".into()))
        });
        host.say(Msg::Bike {
            racer: 0,
            time: 1.0,
            kind: 1,
            data: vec![9; 88],
        });
        let mut got = Vec::new();
        wait(&mut || {
            got.extend(guest.poll());
            got.iter()
                .any(|h| matches!(h, Heard::Bike { racer: 0, .. }))
        });
        guest.say(Msg::Ready(true));
        wait(&mut || {
            host.poll();
            host.players.iter().any(|p| p.name == "Guest" && p.ready)
        });
        // The host's Remove button: the guest hears the session end.
        let id = host.players.iter().find(|p| p.name == "Guest").unwrap().id;
        host.remove(id);
        assert!(host.players.iter().all(|p| p.name != "Guest"));
        let mut gone = Vec::new();
        wait(&mut || {
            gone.extend(guest.poll());
            gone.contains(&Heard::Lost)
        });
    }

    /// Lobby downloads go between two players through the host, which
    /// fills in who asked.
    #[test]
    fn files_go_through_the_host() {
        let _one = ONE_AT_A_TIME.lock().unwrap_or_else(|e| e.into_inner());
        let me = |name: &str| Player { name: name.into(), ..Player::default() };
        let mut host = Session::host("files", me("Host")).unwrap();
        let port = host.port;
        let addr: SocketAddr = format!("127.0.0.1:{port}").parse().unwrap();
        let mut a = Session::join(Addr::Ip(addr), me("A")).unwrap();
        let mut b = Session::join(Addr::Ip(addr), me("B")).unwrap();
        let wait = |f: &mut dyn FnMut() -> bool| {
            let start = Instant::now();
            while !f() {
                // Generous: CI runners are slow while other tests run.
                assert!(start.elapsed() < Duration::from_secs(30), "timed out");
                std::thread::sleep(Duration::from_millis(10));
            }
        };
        wait(&mut || {
            host.poll();
            a.poll();
            b.poll();
            a.me != u8::MAX && b.me != u8::MAX && a.players.len() == 3 && b.players.len() == 3
        });
        // A asks B for its paint, through the host.
        a.send_file(Msg::FileAsk(FileNote { to: b.me, from: 99, kind: FILE_BIKE, name: "red.tga".into() }));
        let mut got = Vec::new();
        wait(&mut || {
            host.poll();
            got.extend(b.poll());
            !got.is_empty()
        });
        let Heard::File(Msg::FileAsk(n)) = &got[0] else { panic!("{got:?}") };
        assert_eq!((n.from, n.name.as_str()), (a.me, "red.tga"));
        // B answers; A gets it. The host asks A for nothing it hears.
        b.send_file(Msg::FilePart {
            note: FileNote { to: n.from, from: 0, kind: FILE_BIKE, name: "red.tga".into() },
            offset: 0,
            total: 3,
            data: vec![1, 2, 3],
        });
        let mut back = Vec::new();
        wait(&mut || {
            assert!(host.poll().is_empty());
            back.extend(a.poll().into_iter().filter(|h| matches!(h, Heard::File(_))));
            !back.is_empty()
        });
        let Heard::File(Msg::FilePart { note, data, .. }) = &back[0] else { panic!() };
        assert_eq!((note.from, data.as_slice()), (b.me, &[1u8, 2, 3][..]));
        // And the host's own track, asked by A.
        a.send_file(Msg::FileAsk(FileNote { to: 0, from: 0, kind: FILE_TRACK, name: "3:X".into() }));
        let mut asked = Vec::new();
        wait(&mut || {
            asked.extend(host.poll());
            !asked.is_empty()
        });
        assert!(matches!(&asked[0], Heard::File(Msg::FileAsk(n)) if n.from == a.me));
    }

}

#[cfg(target_arch = "wasm32")]
pub use web::Finder;

/// Network play in a browser, through the page's WebRTC (`web/net.js`).
#[cfg(target_arch = "wasm32")]
mod web {
    use super::*;
    use wasm_bindgen::prelude::*;

    #[wasm_bindgen(js_namespace = mm2net)]
    extern "C" {
        /// Starts hosting `name`; the page shows the race code.
        fn host(name: &str);
        /// Connects to the host with race `code`: the connection's number.
        fn join(code: &str) -> u32;
        fn send(link: u32, data: &[u8]);
        /// Ends hosting or the connection to the host.
        #[wasm_bindgen(js_name = stop)]
        fn js_stop();
        /// What happened since last asked: `[kind, link, data]` arrays,
        /// kind "join", "data" or "gone".
        fn poll() -> js_sys::Array;
        /// Asks the host with race `code` for its session's name.
        fn find(code: &str);
        /// The hosts that answered: `[code, name]` arrays.
        fn found() -> js_sys::Array;
        /// The race code being hosted, once the matchmaking server has
        /// it; empty before.
        pub(super) fn code() -> String;
    }

    /// A data channel, by the page's number for it.
    pub struct Link(pub u32);

    impl Link {
        /// Each message whole: a data channel keeps messages apart.
        pub fn send(&mut self, m: &Msg) -> io::Result<()> {
            send(self.0, &m.encode());
            Ok(())
        }
    }

    pub fn stop() {
        js_stop();
    }

    impl Session {
        pub fn host(name: &str, me: Player) -> io::Result<Session> {
            host(name);
            let (tx, rx) = channel();
            Ok(Session {
                host: true,
                me: 0,
                players: vec![Player { id: 0, ..me }],
                game: None,
                peers: Vec::new(),
                rx,
                stop: Arc::new(AtomicBool::new(false)),
                name: name.to_string(),
                title: String::new(),
                racing: false,
                roam: None,
                dedicated: false,
                room: false,
                listing: crate::servers::Listing::new(),
                notes: Vec::new(),
                tx,
                next: 1,
                ids: Vec::new(),
            })
        }

        pub fn join(code: Addr, me: Player) -> io::Result<Session> {
            let n = join(code.trim());
            let mut link = Link(n);
            link.send(&Msg::Hello {
                name: me.name.clone(),
                ride: me.ride.clone(),
            })?;
            let (tx, rx) = channel();
            Ok(Session {
                host: false,
                me: u8::MAX,
                players: Vec::new(),
                game: None,
                peers: vec![(0, link)],
                rx,
                stop: Arc::new(AtomicBool::new(false)),
                name: String::new(),
                title: String::new(),
                racing: false,
                roam: None,
                dedicated: false,
                room: code.starts_with("ws"),
                listing: None,
                notes: Vec::new(),
                tx,
                next: 1,
                ids: vec![(n, 0)],
            })
        }

        /// Takes the page's news into the session's queue.
        pub(super) fn pump(&mut self) {
            for e in poll().iter() {
                let e = js_sys::Array::from(&e);
                let kind = e.get(0).as_string().unwrap_or_default();
                let link = e.get(1).as_f64().unwrap_or(-1.0) as u32;
                // The player's number for the page's connection; a player
                // only has the host, 0.
                let id = |s: &Session| s.ids.iter().find(|(l, _)| *l == link).map(|(_, id)| *id);
                let news = match kind.as_str() {
                    "join" if self.host => {
                        let id = self.next;
                        self.next = if self.next >= 249 { 1 } else { self.next + 1 };
                        self.ids.push((link, id));
                        Some(In::Joined(id, Link(link)))
                    }
                    "data" => {
                        let bytes = js_sys::Uint8Array::new(&e.get(2)).to_vec();
                        match (id(self), Msg::decode(&bytes)) {
                            (Some(id), Ok(m)) => Some(In::Got(id, m)),
                            _ => None,
                        }
                    }
                    "gone" => id(self).map(In::Gone),
                    _ => None,
                };
                if let Some(n) = news {
                    let _ = self.tx.send(n);
                }
            }
        }
    }

    /// Looks for the hosts whose race codes were typed in the TCP/IP box
    /// or came in the page address (`?join=CODE`).
    pub struct Finder {
        pub found: Vec<Found>,
        pub hosts: Vec<String>,
        asked: Vec<String>,
        browser: crate::servers::Browser,
    }

    impl Finder {
        pub fn new() -> Finder {
            let hosts = crate::args()
                .filter_map(|a| a.strip_prefix("--join=").map(str::to_string))
                .flat_map(|a| a.split(',').map(|c| c.trim().to_string()).collect::<Vec<_>>())
                .filter(|a| !a.is_empty())
                .collect();
            Finder { found: Vec::new(), hosts, asked: Vec::new(), browser: Default::default() }
        }

        pub fn tick(&mut self) -> bool {
            for h in &self.hosts {
                if !self.asked.contains(h) {
                    find(h);
                    self.asked.push(h.clone());
                }
            }
            let mut changed = add_listed(&mut self.found, &mut self.browser);
            for f in found().iter() {
                let f = js_sys::Array::from(&f);
                let (Some(addr), Some(name)) = (f.get(0).as_string(), f.get(1).as_string()) else {
                    continue;
                };
                if let Some(i) = self.found.iter().position(|x| x.addr == addr && !x.line.is_empty()) {
                    self.found.remove(i);
                }
                if !self.found.iter().any(|x| x.addr == addr) {
                    let at = self.found.iter().position(|x| !x.line.is_empty()).unwrap_or(self.found.len());
                    self.found.insert(at, Found { name, addr, line: String::new(), roam: false });
                    changed = true;
                }
            }
            changed
        }
    }
}
