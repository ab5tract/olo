//! Bounded request, broker call and response messages over one private socket.

use std::{
    collections::BTreeMap,
    io::{self, Read, Write},
    ops::Range,
    sync::Arc,
};

use anyhow::{Result, ensure};
use otalk_lang::{Interface, Span};
use otalk_runtime::{Cause, DesktopRequest, Edit, Effect, Limits, Query, Stop, TaskTimings, Thing, View};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use serde_json::Value as J;

pub const VERSION: u32 = 2;
const HEADER: usize = 8;
const MAX: usize = 16 << 20;

// Both endpoints announce a version range and the capabilities they can
// provide. No source, state or host request precedes agreement.
const MAGIC: [u8; 4] = *b"OTWK";
const SCOPED_CALLS: u32 = 1;
const WINDOW_STATE: u32 = 2;
const ISOLATED_CHECKS: u32 = 4;
const CHECK_RESET: u32 = 8;
const WINDOW_IMPORT: u32 = 16;
const TASK_TIMINGS: u32 = 32;
const PREPARE_WINDOW: u32 = 64;
const DEFER_EMPTY_CHECKS: u32 = 128;
const DESKTOP_TASKS: u32 = 256;
const DESKTOP_CLOCK: u32 = 512;
const REQUIRED: u32 = SCOPED_CALLS | WINDOW_STATE | ISOLATED_CHECKS;

pub fn announce(w: &mut impl Write, prepare_window: bool, defer_empty_checks: bool) -> Result<()> {
    let mut flags = REQUIRED | CHECK_RESET | WINDOW_IMPORT | TASK_TIMINGS | DESKTOP_TASKS | DESKTOP_CLOCK;
    if prepare_window {
        flags |= PREPARE_WINDOW;
    }
    if defer_empty_checks {
        flags |= DEFER_EMPTY_CHECKS;
    }
    w.write_all(&[MAGIC, VERSION.to_be_bytes(), VERSION.to_be_bytes(), flags.to_be_bytes()].concat())?;
    Ok(())
}

pub struct Capabilities {
    pub check_reset: bool,
    pub window_import: bool,
    pub task_timings: bool,
    pub prepare_window: bool,
    pub defer_empty_checks: bool,
    pub desktop_tasks: bool,
    pub desktop_clock: bool,
}

pub fn agree(r: &mut impl Read) -> Result<Capabilities> {
    let mut bytes = [0; 16];
    r.read_exact(&mut bytes)?;
    let word = |n| u32::from_be_bytes(bytes[n..n + 4].try_into().unwrap());
    ensure!(bytes[..4] == MAGIC && (word(4)..=word(8)).contains(&VERSION), "Incompatible worker protocol.");
    ensure!(word(12) & REQUIRED == REQUIRED, "The worker lacks required capabilities.");
    Ok(Capabilities {
        check_reset: word(12) & CHECK_RESET != 0,
        window_import: word(12) & WINDOW_IMPORT != 0,
        task_timings: word(12) & TASK_TIMINGS != 0,
        prepare_window: word(12) & PREPARE_WINDOW != 0,
        defer_empty_checks: word(12) & DEFER_EMPTY_CHECKS != 0,
        desktop_tasks: word(12) & DESKTOP_TASKS != 0,
        desktop_clock: word(12) & DESKTOP_CLOCK != 0,
    })
}

#[derive(Debug)]
pub struct TooLarge;

impl std::fmt::Display for TooLarge {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("The worker message exceeds 16 MiB.")
    }
}
impl std::error::Error for TooLarge {}

pub struct Packet(Vec<u8>);
impl Write for Packet {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        if bytes.len() > HEADER + MAX - self.0.len() {
            return Err(io::Error::new(io::ErrorKind::InvalidData, TooLarge));
        }
        self.0.extend_from_slice(bytes);
        Ok(bytes.len())
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

pub fn encode<T: Serialize>(message: &T) -> Result<Packet> {
    // Keep the header and JSON together. The first allocation has room
    // for a short reply as well as the two header words.
    let mut packet = Packet(Vec::with_capacity(128));
    packet.0.resize(HEADER, 0);
    if let Err(e) = serde_json::to_writer(&mut packet, message) {
        if e.io_error_kind() == Some(io::ErrorKind::InvalidData) {
            return Err(TooLarge.into());
        }
        return Err(e.into());
    }
    Ok(packet)
}

impl Packet {
    pub fn send(mut self, w: &mut impl Write) -> Result<()> {
        let size = (self.0.len() - HEADER) as u32;
        self.0[..4].copy_from_slice(&VERSION.to_be_bytes());
        self.0[4..HEADER].copy_from_slice(&size.to_be_bytes());
        w.write_all(&self.0)?;
        Ok(())
    }
}

pub fn send<T: Serialize>(w: &mut impl Write, message: &T) -> Result<()> {
    encode(message)?.send(w)
}

pub fn receive<T: DeserializeOwned>(r: &mut impl Read) -> Result<T> {
    // Reject an incompatible peer before waiting for its length word.
    let mut u = [0u8; 4];
    r.read_exact(&mut u)?;
    ensure!(u32::from_be_bytes(u) == VERSION, "The worker protocol changed.");
    r.read_exact(&mut u)?;
    let n = u32::from_be_bytes(u) as usize;
    ensure!((1..=MAX).contains(&n), "The worker message has an invalid size.");
    let mut data = vec![0u8; n];
    r.read_exact(&mut data)?;
    Ok(serde_json::from_slice(&data)?)
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Start {
    pub source: String,
    pub ends: usize,
    pub imports: Vec<Interface>,
    pub clock: i64,
    pub seed: u64,
    pub zone: String,
    pub isolated: bool,
    pub origins: Vec<(Span, String)>,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WindowSource {
    pub source: String,
    pub ends: usize,
    pub imports: Vec<Interface>,
}

#[derive(Serialize, Deserialize)]
pub enum Preparation {
    Compiled,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Initialize {
    pub clock: i64,
    pub seed: u64,
    pub zone: String,
    pub origins: Vec<(Span, String)>,
}

#[derive(Serialize, Deserialize, Default)]
#[serde(deny_unknown_fields)]
pub struct Options {
    pub clock: Option<i64>,
    pub theme: Option<(bool, BTreeMap<String, u32>)>,
    pub visible: Vec<(String, Range<usize>, Range<usize>)>,
    pub limits: Option<Limits>,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Command {
    pub op: Operation,
    pub options: Options,
    pub budget_ms: u64,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub enum Operation {
    Open,
    Invoke(u64, Vec<J>),
    Event(String, Vec<J>),
    Advance(i64),
    AdvanceTimed(i64),
    Key(String, bool),
    Setting(String, J),
    Settings,
    Offer(String, Vec<J>),
    Render(f64, f64),
    Restore(J, bool),
    ImportWindow(J),
    Check(usize),
    ResetCheck { clock: i64, seed: u64, zone: String },
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Answer {
    pub result: Result<Output, Stop>,
    pub wake: Option<i64>,
    pub trace: Vec<String>,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub enum Output {
    Done,
    Timings(TaskTimings),
    Json(J),
    Rendered { view: Arc<View>, state: J },
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub enum Request {
    Clock(i64),
    Begin(u64),
    Source(Vec<Span>),
    Query(Query),
    Edit(Edit, Cause),
    Effect(Effect, Cause),
    Ask(String, String, Vec<J>),
    Offer(String, String, Vec<J>, Cause),
    Kept(String, String),
    Keep(String, String, J),
    Give(String, J),
    Commit,
    Rollback,
    Select,
    Choose(String),
    Read(String),
    Save(String, String),
    Desktop(DesktopRequest),
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub enum Response {
    Ok,
    Text(String),
    Desktop(String, i64),
    Optional(Option<String>),
    Selection(Vec<String>),
    Records(Vec<Thing>),
    Json(J),
    Saved(Option<J>),
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub enum Message {
    Call(Request),
    Answer(Answer),
}
pub type Reply = std::result::Result<Response, String>;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn both_endpoints_require_a_common_version_and_the_full_capability_set() {
        let mut greeting = Vec::new();
        announce(&mut greeting, true, true).unwrap();
        let current = agree(&mut greeting.as_slice()).unwrap();
        assert!(current.check_reset && current.window_import && current.task_timings && current.prepare_window && current.defer_empty_checks && current.desktop_tasks && current.desktop_clock);
        let mut ordinary = Vec::new();
        announce(&mut ordinary, false, false).unwrap();
        let ordinary = agree(&mut ordinary.as_slice()).unwrap();
        assert!(!ordinary.prepare_window && !ordinary.defer_empty_checks);
        let original = [MAGIC, VERSION.to_be_bytes(), VERSION.to_be_bytes(), REQUIRED.to_be_bytes()].concat();
        let prior = agree(&mut original.as_slice()).unwrap();
        assert!(!prior.check_reset && !prior.window_import && !prior.task_timings && !prior.prepare_window && !prior.defer_empty_checks && !prior.desktop_tasks && !prior.desktop_clock);
        let files = [MAGIC, VERSION.to_be_bytes(), VERSION.to_be_bytes(), (REQUIRED | DESKTOP_TASKS).to_be_bytes()].concat();
        let files = agree(&mut files.as_slice()).unwrap();
        assert!(files.desktop_tasks && !files.desktop_clock);
        let peer = |lo: u32, hi: u32, mask: u32| {
            let bytes = [MAGIC, lo.to_be_bytes(), hi.to_be_bytes(), mask.to_be_bytes()].concat();
            agree(&mut bytes.as_slice()).is_ok()
        };
        assert!(!peer(1, VERSION - 1, REQUIRED));
        assert!(!peer(VERSION + 1, VERSION + 2, REQUIRED));
        assert!(!peer(VERSION, VERSION, REQUIRED & !SCOPED_CALLS));
        assert!(!peer(VERSION, VERSION, REQUIRED & !WINDOW_STATE));
        assert!(!peer(VERSION, VERSION, REQUIRED & !ISOLATED_CHECKS));
        assert!(peer(VERSION - 1, VERSION + 1, REQUIRED | 0x400));
        assert!(agree(&mut &greeting[..15]).is_err());
    }

    #[test]
    fn desktop_calls_accept_only_the_declared_arguments() {
        let capture = DesktopRequest::Capture { window: true, border: false, pointer: true, delay: 5 };
        let mut bytes = Vec::new();
        send(&mut bytes, &Request::Desktop(capture.clone())).unwrap();
        let Request::Desktop(replayed) = receive(&mut bytes.as_slice()).unwrap() else { panic!("Expected a desktop request") };
        assert_eq!(replayed, capture);
        let mut extra = serde_json::to_value(Request::Desktop(capture)).unwrap();
        extra["Desktop"]["Capture"]["path"] = "untrusted".into();
        assert!(serde_json::from_value::<Request>(extra).is_err());
    }

    #[test]
    fn shared_view_packets_match_the_owned_view_format() {
        let prior = br#"{"Rendered":{"view":{"nodes":[],"revision":27},"state":{"count":1}}}"#;
        let packet: Output = serde_json::from_slice(prior).unwrap();
        assert_eq!(serde_json::to_vec(&packet).unwrap(), prior);
        let Output::Rendered { view, .. } = packet else { panic!("Expected a window") };
        assert_eq!(Arc::try_unwrap(view).unwrap().revision, 27);
    }

    #[test]
    fn check_version_and_length_before_reading_body() {
        let wrong = (VERSION + 1).to_be_bytes();
        assert!(receive::<J>(&mut wrong.as_slice()).unwrap_err().to_string().contains("protocol"));
        for (v, n) in [(VERSION + 1, 1u32), (VERSION, MAX as u32 + 1), (VERSION, u32::MAX), (VERSION, 0)] {
            let data = [v.to_be_bytes(), n.to_be_bytes()].concat();
            let e = receive::<J>(&mut data.as_slice()).unwrap_err();
            assert!(e.to_string().contains(if n == 1 { "protocol" } else { "size" }));
        }
        let mut data = Vec::new();
        send(&mut data, &J::from("Hello")).unwrap();
        assert_eq!(receive::<J>(&mut data.as_slice()).unwrap(), "Hello");
    }

    #[test]
    fn the_limit_counts_only_encoded_payload_bytes() {
        let mut text = "x".repeat(MAX - 2); // The JSON quotes take two bytes.
        let mut frame = Vec::new();
        send(&mut frame, &text).unwrap();
        assert_eq!(frame.len(), HEADER + MAX);
        assert_eq!(frame[4..HEADER], (MAX as u32).to_be_bytes());
        assert_eq!(receive::<String>(&mut frame.as_slice()).unwrap(), text);
        text.push('x');
        frame.clear();
        assert!(send(&mut frame, &text).unwrap_err().is::<TooLarge>());
        assert!(frame.is_empty());
    }

    #[test]
    fn one_write_when_possible_and_exact_framing_on_short_io() {
        struct Writer {
            bytes: Vec<u8>,
            calls: usize,
            chunk: usize,
            cancel: bool,
        }
        impl Write for Writer {
            fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
                if self.cancel && self.calls > 0 {
                    return Err(io::ErrorKind::ConnectionAborted.into());
                }
                self.calls += 1;
                let n = self.chunk.min(bytes.len());
                self.bytes.extend_from_slice(&bytes[..n]);
                Ok(n)
            }
            fn flush(&mut self) -> io::Result<()> {
                Ok(())
            }
        }
        let expected = b"\0\0\0\x02\0\0\0\x05\"\xe6\x9c\xa8\"";
        for chunk in [expected.len(), 3, 1] {
            let mut writer = Writer { bytes: vec![], calls: 0, chunk, cancel: false };
            send(&mut writer, &"木").unwrap();
            assert_eq!(writer.calls, expected.len().div_ceil(chunk));
            assert_eq!(writer.bytes, expected);
        }
        let first = &expected[..2];
        let mut short = first.chain(&expected[2..6]).chain(&expected[6..10]).chain(&expected[10..]);
        assert_eq!(receive::<String>(&mut short).unwrap(), "木");
        for n in 0..expected.len() {
            let err = receive::<String>(&mut &expected[..n]).unwrap_err();
            assert_eq!(err.downcast_ref::<io::Error>().unwrap().kind(), io::ErrorKind::UnexpectedEof);
        }
        let mut writer = Writer { bytes: vec![], calls: 0, chunk: 6, cancel: true };
        let err = send(&mut writer, &"木").unwrap_err();
        assert_eq!(err.downcast_ref::<io::Error>().unwrap().kind(), io::ErrorKind::ConnectionAborted);
        assert_eq!(writer.bytes, expected[..6]);
    }
}
