//! A build without the internet services (`online` off: a games console's,
//! which has no TLS library to give them): no race codes, no free roam
//! room and no WebRTC. Races on the local network (TCP) and with the
//! original game are as before. The same names as `rtc.rs`, so the session
//! is the same code either way.

use super::In;
use std::io;
use std::sync::atomic::{AtomicBool, AtomicU8};
use std::sync::mpsc::Sender;
use std::sync::{Arc, Mutex};

const NO: &str = "races by code and the free roam room need a build with the internet services";

/// Whether `s` is a race code: six of the letters and digits a code is
/// made of (the same rule as `rtc.rs`), so one typed is told it can't be
/// joined rather than read as an address.
pub fn is_code(s: &str) -> bool {
    const LETTERS: &[u8] = b"ABCDEFGHJKMNPQRSTUVWXYZ23456789";
    s.len() == 6 && s.bytes().all(|b| LETTERS.contains(&b.to_ascii_uppercase()))
}

/// A data channel that never opens.
pub struct Channel;

impl Channel {
    pub fn send(&mut self, _body: Vec<u8>) -> io::Result<()> {
        Err(io::Error::new(io::ErrorKind::Unsupported, NO))
    }
}

/// What a host shows: no race code here.
#[derive(Default)]
pub struct Hosting {
    pub code: Mutex<String>,
}

/// Hosting on the local network only: no race code.
pub fn host(_name: String, _next: Arc<AtomicU8>, _tx: Sender<In>, _stop: Arc<AtomicBool>) -> Arc<Hosting> {
    Arc::default()
}

/// Says why, and that the host is gone.
fn refused(tx: Sender<In>) -> Channel {
    eprintln!("network: {NO}");
    let _ = tx.send(In::Note(NO.into()));
    let _ = tx.send(In::Gone(0));
    Channel
}

pub fn room(_url: &str, tx: Sender<In>) -> Channel {
    refused(tx)
}

pub fn join(_code: &str, tx: Sender<In>) -> Channel {
    refused(tx)
}
