use std::net::Shutdown;
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use anyhow::{Result, bail, ensure};
use otalk_lang::access::Access;
use otalk_store::{Do, Find, May, Request, Said, Scope, Seen, Version, door::Kept};
use serde_json::Value;

use crate::{
    Batch, Capabilities, VERSION,
    wire::{Check, Delivery, Op, Reply, receive, send},
};

pub struct Client {
    path: PathBuf,
    app: String,
    stream: Arc<UnixStream>,
    scope: Scope,
    pub version: Version,
    pub capabilities: Capabilities,
}

#[derive(Clone)]
pub struct Cancel(Arc<UnixStream>);

impl Cancel {
    /// Interrupt a blocking call. Reconnecting opens a new transaction.
    pub fn cancel(&self) {
        let _ = self.0.shutdown(Shutdown::Both);
    }
}

impl Client {
    pub fn connect(path: &Path, app_id: &str) -> Result<Self> {
        let stream = Arc::new(UnixStream::connect(path)?);
        ensure!(rustix::net::sockopt::socket_peercred(&*stream)?.uid == rustix::process::geteuid(), "The data service belongs to a different user.");
        stream.set_read_timeout(Some(Duration::from_secs(15)))?;
        stream.set_write_timeout(Some(Duration::from_secs(5)))?;
        send(&stream, &Op::Hello { version: VERSION, app: app_id.into() })?;
        let (capabilities, version) = match receive(&stream)? {
            Reply::Hello(c, v) if c.protocol == VERSION && c.scoped_grants && c.checked_delivery => (c, v),
            Reply::Error(e) => bail!(e),
            _ => bail!("Unsupported data service version."),
        };
        Ok(Self { path: path.to_owned(), app: app_id.to_owned(), stream, scope: Scope::default(), version, capabilities })
    }

    pub fn reconnect(&mut self) -> Result<()> {
        let mut new = Self::connect(&self.path, &self.app)?;
        new.set_scope(&self.scope)?;
        *self = new;
        Ok(())
    }

    pub fn cancel_handle(&self) -> Cancel {
        Cancel(self.stream.clone())
    }

    pub(crate) fn call(&mut self, op: Op) -> Result<Reply> {
        loop {
            send(&self.stream, &op)?;
            let value = match receive(&self.stream)? {
                Reply::Error(s) => bail!(s),
                Reply::Retry if matches!(op, Op::Next) => continue,
                v => v,
            };
            if op.protected() {
                send(&self.stream, &Op::Received)?;
                let delivery: Delivery = receive(&self.stream)?;
                if !delivery.valid || delivery.until.is_some_and(|end| crate::service::now() >= end) {
                    if matches!(op, Op::Next) {
                        continue;
                    }
                    bail!("Access changed before delivery. Try again.");
                }
            }
            return Ok(value);
        }
    }

    pub fn set_scope(&mut self, scope: &Scope) -> Result<()> {
        if self.scope != *scope {
            self.call(Op::Scope(scope.clone()))?.ack()?;
            self.scope = scope.clone();
        }
        Ok(())
    }

    fn check(&mut self, access: &Access, purpose: Check) -> Result<May> {
        let Reply::May(m) = self.call(Op::May(access.to_string(), purpose))? else { bail!("Expected an access decision.") };
        Ok(m)
    }

    pub fn may(&mut self, access: &Access) -> Result<May> {
        self.check(access, Check::Access)
    }

    pub fn may_observe(&mut self, access: &Access) -> Result<May> {
        self.check(access, Check::Observe)
    }

    /// Check delivery only after matching a response to a dispatched request.
    pub fn receipt(&mut self, access: &Access) -> Result<May> {
        self.check(access, Check::Receipt)
    }

    pub fn may_read_all_fields(&mut self, kind: &str) -> Result<bool> {
        Ok(self.check(&Access::Read(kind.into()), Check::AllFields)? == May::Yes)
    }

    /// Consume a one-use grant when dispatching an offer or effect.
    pub fn dispatch(&mut self, access: &Access) -> Result<May> {
        self.check(access, Check::Dispatch)
    }

    pub fn begin(&mut self) -> Result<()> {
        self.call(Op::Begin(None))?.ack()
    }
    pub fn begin_request(&mut self, request: &Request) -> Result<()> {
        self.call(Op::Begin(Some(request.clone())))?.ack()
    }
    pub fn rollback(&mut self) -> Result<()> {
        self.call(Op::Rollback)?.ack()
    }

    pub fn things(&mut self, find: &Find, _now: i64) -> Result<Vec<Seen>> {
        let Reply::Records(rows) = self.call(Op::Read(find.clone()))? else { bail!("Expected records.") };
        Ok(rows)
    }

    /// Probe committed rows through a separate scoped connection. A passive
    /// probe cannot spend a one-use approval or see an open turn's edits.
    pub fn observed(&mut self, find: &Find) -> Result<Vec<Seen>> {
        let mut watch = self.watch(find.clone())?;
        let batch = watch.next_batch()?;
        ensure!(batch.initial, "Expected an initial result.");
        Ok(batch.changes.into_iter().filter_map(|change| change.row).collect())
    }

    pub fn page(&mut self, query: &otalk_store::Query) -> Result<otalk_store::Page> {
        let Reply::Page(page) = self.call(Op::Page(query.clone()))? else { bail!("Expected a page of records.") };
        Ok(page)
    }

    pub fn count(&mut self, find: &Find) -> Result<usize> {
        let Reply::Count(count) = self.call(Op::Count(find.clone()))? else { bail!("Expected a record count.") };
        Ok(count)
    }

    pub fn edit(&mut self, edit: Do, reason: Said) -> Result<Arc<str>> {
        let Reply::Edited(id) = self.call(Op::Edit(edit, reason))? else { bail!("Expected a record ID.") };
        Ok(id)
    }

    pub fn commit(&mut self, action: i64, now: i64) -> Result<May> {
        self.commit_with_keep(action, now, &[])
    }

    pub fn commit_with_keep(&mut self, action: i64, now: i64, values: &[Kept]) -> Result<May> {
        let Reply::May(m) = self.call(Op::Commit(action, now, values.to_vec()))? else { bail!("Expected a commit receipt.") };
        Ok(m)
    }

    pub fn kept(&mut self, name: &str) -> Result<Option<(Value, Arc<str>)>> {
        let Reply::Kept(v) = self.call(Op::Kept(name.into()))? else { bail!("Expected an app value.") };
        Ok(v)
    }

    /// A window must not restore its snapshot over a blocked saved value.
    pub fn strict_kept(&mut self, name: &str) -> Result<Option<(Value, Arc<str>)>> {
        let Reply::Kept(v) = self.call(Op::StrictKept(name.into()))? else { bail!("Expected an app value.") };
        Ok(v)
    }

    pub fn window_reads(&mut self) -> Result<Value> {
        let Reply::WindowReads(v) = self.call(Op::WindowReads)? else { bail!("Expected the window’s read requirements.") };
        Ok(v)
    }

    pub fn allow_window(&mut self, previous: Option<Value>) -> Result<()> {
        self.call(Op::AllowWindow(previous))?.ack()
    }

    pub fn keep(&mut self, values: &[Kept], action: i64, now: i64) -> Result<()> {
        self.call(Op::Keep(action, now, values.to_vec()))?.ack()
    }

    pub fn watch(&self, find: Find) -> Result<Watch> {
        self.observe(Some(find), None, None, false)
    }
    pub fn watch_all(&self) -> Result<Watch> {
        self.observe(None, None, None, false)
    }

    /// Wake the trusted window for a change to a readable kind in the
    /// base or any active layer. The signal carries no record values.
    pub fn watch_window(&self) -> Result<Watch> {
        ensure!(self.capabilities.window_notifications, "The data service cannot follow window changes.");
        self.observe(None, None, None, true)
    }
    /// A bare sequence cannot establish what fields a previous process
    /// received. Replace that view. A live Watch can replay a complete
    /// projection with Watch::reconnect.
    pub fn watch_since(&self, find: Find, sequence: i64) -> Result<Watch> {
        ensure!(sequence >= 0, "A record sequence cannot be negative.");
        self.watch(find)
    }

    pub fn watch_week(&self, find: Find, first_day: u8) -> Result<Watch> {
        self.observe(Some(find), None, Some(first_day), false)
    }

    fn observe(&self, find: Option<Find>, since: Option<i64>, first_day: Option<u8>, window: bool) -> Result<Watch> {
        let mut client = Self::connect(&self.path, &self.app)?;
        ensure!(client.version.id == self.version.id, "The app changed. Reconnect before subscribing.");
        client.set_scope(&self.scope)?;
        client.call(if window { Op::Window } else { Op::Watch { find: find.clone(), since, first_day } })?.ack()?;
        client.stream.set_read_timeout(None)?;
        Ok(Watch { client, find, sequence: since, first_day, window })
    }
}

impl Drop for Client {
    fn drop(&mut self) {
        let _ = self.stream.shutdown(Shutdown::Both);
    }
}

pub struct Watch {
    client: Client,
    find: Option<Find>,
    sequence: Option<i64>,
    first_day: Option<u8>,
    window: bool,
}

impl Watch {
    pub fn next_batch(&mut self) -> Result<Batch> {
        let Reply::Batch(batch, resumable) = self.client.call(Op::Next)? else { bail!("Expected a query update.") };
        self.sequence = resumable.then_some(batch.sequence);
        Ok(batch)
    }

    pub fn cancel_handle(&self) -> Cancel {
        self.client.cancel_handle()
    }

    pub fn reconnect(&mut self) -> Result<()> {
        let old = self.client.version.id;
        self.client.reconnect()?;
        // The replacement snapshot may itself be interrupted. Retire the
        // old cursor before sending the first request on this binding.
        if old != self.client.version.id {
            self.sequence = None;
        }
        let since = self.sequence;
        self.client.call(if self.window { Op::Window } else { Op::Watch { find: self.find.clone(), since, first_day: self.first_day } })?.ack()?;
        self.client.stream.set_read_timeout(None)?;
        Ok(())
    }
}
