//! The worker uses the same provider for validation and commit. Native
//! adapters can decline operations they cannot represent without loss.

use anyhow::{Result, bail, ensure};
use otalk_lang::access::Access;
use otalk_store::{Do, Door, Find, May, Page, Query, Request, Said};
use serde::{Deserialize, Serialize};
use std::sync::Arc;

use crate::{
    Capabilities, Client, Watch,
    wire::{Op, Reply},
};

pub use otalk_store::schema::{Column, Description};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Mutation {
    pub expected: i64,
    pub change: Do,
    pub reason: Said,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Stale {
    pub kind: Arc<str>,
    pub id: Arc<str>,
    pub expected: i64,
    pub current: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum Outcome {
    Accepted(Vec<Arc<str>>),
    Conflict(Stale),
}

pub trait Provider {
    type Subscription;
    fn capabilities(&self) -> &Capabilities;
    fn describe(&mut self, kind: &str) -> Result<Description>;
    fn query(&mut self, query: &Query) -> Result<Page>;
    fn subscribe(&self, find: Find) -> Result<Self::Subscription>;
    fn validate(&mut self, request: &Request, changes: &[Mutation]) -> Result<Outcome>;
    fn apply(&mut self, request: &Request, changes: &[Mutation]) -> Result<Outcome>;
}

impl Provider for Client {
    type Subscription = Watch;
    fn capabilities(&self) -> &Capabilities {
        &self.capabilities
    }
    fn describe(&mut self, kind: &str) -> Result<Description> {
        let Reply::Description(desc) = self.call(Op::Describe(kind.to_string()))? else { bail!("Expected a record schema.") };
        Ok(desc)
    }
    fn query(&mut self, query: &Query) -> Result<Page> {
        self.page(query)
    }
    fn subscribe(&self, find: Find) -> Result<Watch> {
        self.watch(find)
    }
    fn validate(&mut self, request: &Request, changes: &[Mutation]) -> Result<Outcome> {
        self.submit(request, changes, true)
    }
    fn apply(&mut self, request: &Request, changes: &[Mutation]) -> Result<Outcome> {
        self.submit(request, changes, false)
    }
}

impl Client {
    fn submit(&mut self, request: &Request, changes: &[Mutation], preview: bool) -> Result<Outcome> {
        let Reply::Outcome(outcome) = self.call(Op::Apply { request: request.clone(), edits: changes.to_vec(), preview })? else { bail!("Expected a batch result.") };
        Ok(outcome)
    }
}

pub(crate) fn apply(door: &Door, request: Request, edits: Vec<Mutation>, preview: bool, now: i64) -> Result<Outcome> {
    ensure!((1..=4096).contains(&edits.len()), "Supply a batch of 1 to 4096 records.");
    if !preview && let Some(ids) = door.replay_batch(&request, edits.iter().map(|e| (&e.change, &e.reason, e.expected)), now)? {
        return Ok(Outcome::Accepted(ids));
    }
    let mut granted = vec![];
    for edit in &edits {
        let access = match &edit.change {
            Do::Change { kind, .. } => Access::Change(kind.clone()),
            Do::Add { kind, .. } => Access::Add(kind.clone()),
            Do::Delete { kind, .. } => Access::Delete(kind.clone()),
        };
        ensure!(door.may_now(&access, now)? == May::Yes, "This app cannot edit those records.");
        granted.push((door.ready.app, access.to_string()));
    }
    let store = if preview {
        let copy = door.store.preview()?;
        copy.agree(granted);
        copy
    } else {
        door.store.clone()
    };
    let mut batch = Door::new(&store, door.ready.clone());
    batch.scope = door.scope.clone();
    batch.begin_request(request)?;
    let mut ids = vec![];
    for edit in edits {
        match &edit.change {
            Do::Add { .. } => ensure!(edit.expected == 0, "A new record must start at revision zero."),
            Do::Change { kind, id, .. } | Do::Delete { kind, id } => {
                let source = &batch.ready.vias[kind].kind;
                let current = store.revision(source, otalk_store::repeat::split_id(id).0)?;
                if current != edit.expected {
                    return Ok(Outcome::Conflict(Stale { kind: kind.clone(), id: id.clone(), expected: edit.expected, current }));
                }
                batch.expect_revision(kind, id, edit.expected)?;
            }
        };
        ids.push(batch.edit(edit.change, edit.reason).map_err(anyhow::Error::msg)?);
    }
    ensure!(batch.commit(0, now)? == May::Yes, "Permission changed while applying the batch.");
    Ok(Outcome::Accepted(ids))
}
