//! Bounded request, broker call and response messages over one private socket.

use std::{
    collections::BTreeMap,
    io::{self, Read, Write},
    ops::Range,
};

use anyhow::{Result, ensure};
use otalk_lang::{Interface, Span};
use otalk_runtime::{Cause, Edit, Effect, Limits, Query, Stop, Thing, View};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use serde_json::Value as J;

pub const VERSION: u32 = 1;
const MAX: usize = 16 << 20;

struct Packet(Vec<u8>);
impl Write for Packet {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        if bytes.len() > MAX - self.0.len() {
            return Err(io::Error::new(io::ErrorKind::InvalidData, "The worker message exceeds 16 MiB."));
        }
        self.0.extend_from_slice(bytes);
        Ok(bytes.len())
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

pub fn send<T: Serialize>(w: &mut impl Write, message: &T) -> Result<()> {
    let mut packet = Packet(Vec::new());
    serde_json::to_writer(&mut packet, message)?;
    w.write_all(&VERSION.to_be_bytes())?;
    w.write_all(&(packet.0.len() as u32).to_be_bytes())?;
    w.write_all(&packet.0)?;
    Ok(())
}

pub fn receive<T: DeserializeOwned>(r: &mut impl Read) -> Result<T> {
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
    Key(String, bool),
    Setting(String, J),
    Settings,
    Offer(String, Vec<J>),
    Render(f64, f64),
    Restore(J, bool),
    Check(usize),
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
    Json(J),
    Rendered { view: View, state: J },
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
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub enum Response {
    Ok,
    Text(String),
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
    fn check_version_and_length_before_reading_body() {
        for (v, n) in [(VERSION + 1, 1u32), (VERSION, u32::MAX), (VERSION, 0)] {
            let data = [v.to_be_bytes(), n.to_be_bytes()].concat();
            let e = receive::<J>(&mut data.as_slice()).unwrap_err();
            assert!(e.to_string().contains(if n == 1 { "protocol" } else { "size" }));
        }
        let mut data = Vec::new();
        send(&mut data, &J::from("Hello")).unwrap();
        assert_eq!(receive::<J>(&mut data.as_slice()).unwrap(), "Hello");
    }
}
