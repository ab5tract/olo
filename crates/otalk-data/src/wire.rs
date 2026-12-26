use std::io::{Read, Write};
use std::os::unix::net::UnixStream;
use std::sync::Arc;

use anyhow::{Result, ensure};
use otalk_store::{Do, Find, May, Said, Scope, Seen, Version, door::Kept};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use serde_json::Value;

use super::Batch;

pub const VERSION: u32 = 1;
const MAX_FRAME: usize = 8 * 1024 * 1024;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Capabilities {
    pub protocol: u32,
    pub provider: String,
    pub preview: bool,
    pub transactions: bool,
    pub notifications: bool,
    pub offline: bool,
    pub export: bool,
    pub undo: bool,
}

impl Capabilities {
    pub fn local() -> Self {
        Self { protocol: VERSION, provider: "local".into(), preview: true, transactions: true, notifications: true, offline: true, export: true, undo: true }
    }
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) enum Op {
    Hello { version: u32, app: String },
    Begin(Option<otalk_store::Request>),
    Scope(Scope),
    May(String, bool),
    Read(Find),
    Describe(String),
    Apply { request: otalk_store::Request, edits: Vec<crate::Mutation>, preview: bool },
    Count(Find),
    Page(otalk_store::Query),
    Edit(Do, Said),
    Commit(i64, i64, Vec<Kept>),
    Rollback,
    Kept(String),
    Keep(i64, i64, Vec<Kept>),
    Watch { find: Option<Find>, since: Option<i64>, first_day: Option<u8> },
    Next,
}

#[derive(Debug, Serialize, Deserialize)]
pub(crate) enum Reply {
    Hello(Capabilities, Version),
    Ack,
    Error(String),
    May(May),
    Records(Vec<Seen>),
    Description(crate::Description),
    Outcome(crate::Outcome),
    Count(usize),
    Page(otalk_store::Page),
    Edited(Arc<str>),
    Kept(Option<(Value, Arc<str>)>),
    Batch(Batch),
}

impl Reply {
    pub fn ack(self) -> Result<()> {
        ensure!(matches!(self, Self::Ack), "Unexpected response from the data service.");
        Ok(())
    }
}

pub(crate) fn receive<T: DeserializeOwned>(mut socket: &UnixStream) -> Result<T> {
    let mut header = [0u8; 4];
    socket.read_exact(&mut header)?;
    let n = u32::from_be_bytes(header) as usize;
    ensure!(n > 0 && n <= MAX_FRAME, "Invalid data message size.");
    let mut data = vec![0; n];
    socket.read_exact(&mut data)?;
    serde_json::from_slice(&data).map_err(|_| anyhow::anyhow!("Invalid data message."))
}

pub(crate) fn send(mut socket: &UnixStream, value: &impl Serialize) -> Result<()> {
    let data = serde_json::to_vec(value)?;
    ensure!(data.len() <= MAX_FRAME, "This result exceeds 8 MiB. Narrow the query.");
    socket.write_all(&(data.len() as u32).to_be_bytes())?;
    socket.write_all(&data)?;
    Ok(())
}
