//! Subscribe before taking the initial SQLite snapshot. A wakeup carries no
//! data. The cursor in each delivered batch identifies the next history read.

use std::collections::BTreeMap;
use std::os::{fd::OwnedFd, unix::net::UnixStream};
use std::sync::Arc;
use std::time::Duration;

use anyhow::{Result, ensure};
use otalk_lang::access::Access;
use otalk_store::{Door, Find, Seen, data::Subscription};
use rustix::event::{PollFd, PollFlags, Timespec, poll};
use rustix::time::{Itimerspec, TimerfdClockId, TimerfdFlags, TimerfdTimerFlags, timerfd_create, timerfd_settime};
use serde::{Deserialize, Serialize};

use crate::service::now;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Event {
    Added,
    Updated,
    Removed,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Delta {
    pub kind: Arc<str>,
    pub event: Event,
    pub id: Arc<str>,
    pub revision: i64,
    /// A removal discloses only the previous ID.
    pub row: Option<Seen>,
}

impl Delta {
    fn add(kind: Arc<str>, row: Seen, event: Event) -> Self {
        Self { kind, event, id: row.id.clone(), revision: row.revision, row: Some(row) }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Batch {
    /// An initial batch replaces the entire result, including after a gap or revocation.
    pub initial: bool,
    pub sequence: i64,
    pub changes: Vec<Delta>,
}

pub(crate) struct Stream {
    queries: Vec<Find>,
    wake: Subscription,
    sequence: i64,
    generation: u64,
    expires: Option<i64>,
    timer: Option<OwnedFd>,
    pending: Option<Batch>,
    first_day: Option<u8>,
}

impl Stream {
    pub fn new(door: &mut Door, find: Option<Find>, since: Option<i64>, first_day: Option<u8>) -> Result<Self> {
        ensure!(first_day.is_none() || find.is_some(), "A weekly subscription needs a query.");
        let queries = if let Some(find) = find {
            door.check_fields(&find.kind, find.filters.iter().map(|(f, ..)| &**f))?;
            vec![find]
        } else {
            door.ready
                .program
                .needs
                .iter()
                .filter_map(|n| {
                    let Access::Read(k) = &n.access else { return None };
                    Some(Find { kind: k.clone(), ..Default::default() })
                })
                .collect()
        };
        let kinds = queries.iter().filter_map(|q| door.ready.vias.get(&q.kind).map(|v| v.kind.clone())).collect();
        let mut this =
            Self { first_day, queries, wake: door.store.subscribe_kinds(kinds)?, sequence: since.unwrap_or(0), generation: door.store.gate_count(), expires: None, timer: None, pending: None };
        let mut all_allowed = true;
        for query in &this.queries {
            all_allowed &= door.may_observe(&query.kind, now())?;
        }
        if since.is_none() || first_day.is_some() || !all_allowed || this.gap(door)? {
            this.pending = Some(this.snapshot(door)?);
        } else {
            this.arm(door.store.next_expiry(&door.ready, now())?)?;
        }
        Ok(this)
    }

    // Use wall time so suspend or a clock correction cannot delay a grant
    // expiry. The kernel wakes us on a discontinuous clock change, too.
    fn arm(&mut self, end: Option<i64>) -> Result<()> {
        self.expires = end;
        self.timer = match end {
            Some(end) => {
                let fd = timerfd_create(TimerfdClockId::Realtime, TimerfdFlags::CLOEXEC | TimerfdFlags::NONBLOCK)?;
                let spec = Itimerspec { it_interval: Timespec::default(), it_value: Timespec::try_from(Duration::from_millis(end.max(1) as u64))? };
                timerfd_settime(&fd, TimerfdTimerFlags::ABSTIME | TimerfdTimerFlags::CANCEL_ON_SET, &spec)?;
                Some(fd)
            }
            None => None,
        };
        Ok(())
    }

    fn gap(&self, door: &Door) -> Result<bool> {
        Ok(self.sequence < door.store.oldest_cursor()? || self.sequence > door.store.newest()?)
    }

    fn snapshot(&mut self, door: &mut Door) -> Result<Batch> {
        self.generation = door.store.gate_count();
        door.refresh_binding()?;
        let mut expiry = door.store.next_expiry(&door.ready, now())?;
        door.refresh_zone();
        if let Some(day) = self.first_day {
            let range = door.store.week(now(), day)?;
            self.queries[0].between = Some(range);
            expiry = Some(expiry.map_or(range.1, |t| t.min(range.1)));
        }
        self.arm(expiry)?;
        let (seq, rows) = door.snapshot(&self.queries, now())?;
        self.sequence = seq;
        let changes = rows.into_iter().map(|(k, s)| Delta::add(k, s, Event::Added)).collect();
        Ok(Batch { initial: true, sequence: seq, changes })
    }

    fn invalid(&self, door: &Door) -> bool {
        self.generation != door.store.gate_count() || self.expires.is_some_and(|t| now() >= t)
    }

    pub fn next(&mut self, door: &mut Door, socket: &UnixStream) -> Result<Batch> {
        loop {
            if self.invalid(door) || self.gap(door)? {
                self.pending = Some(self.snapshot(door)?);
                continue;
            }
            if let Some(batch) = self.pending.take() {
                return Ok(batch);
            }
            let latest = door.store.newest()?;
            if self.sequence < latest {
                let mut changes = Vec::new();
                let page = door.store.touched_since(self.sequence)?;
                for t in &page {
                    for query in &self.queries {
                        let (before, after) = door.project_change(query, t, now())?;
                        let mut old = before.into_iter().map(|s| (s.id.clone(), s)).collect::<BTreeMap<_, _>>();
                        for new in after {
                            let event = match old.remove(&new.id) {
                                Some(was) if new.body == was.body => continue,
                                Some(_) => Event::Updated,
                                None => Event::Added,
                            };
                            changes.push(Delta::add(query.kind.clone(), new, event));
                        }
                        for id in old.into_keys() {
                            changes.push(Delta { kind: query.kind.clone(), event: Event::Removed, id, revision: t.seq, row: None });
                        }
                    }
                    self.sequence = t.seq;
                    if changes.len() >= 256 {
                        break;
                    }
                }
                if page.is_empty() {
                    self.sequence = latest
                }
                if !changes.is_empty() && !self.invalid(door) {
                    return Ok(Batch { initial: false, sequence: self.sequence, changes });
                }
                continue;
            }
            let mut fds = vec![PollFd::new(socket, PollFlags::IN), PollFd::new(&self.wake, PollFlags::IN)];
            if let Some(timer) = &self.timer {
                fds.push(PollFd::new(timer, PollFlags::IN));
            }
            match poll(&mut fds, None) {
                Err(rustix::io::Errno::INTR) => continue,
                result => {
                    result?;
                }
            }
            ensure!(fds[0].revents().is_empty(), "The subscription closed.");
            let timer_fired = fds.get(2).is_some_and(|fd| !fd.revents().is_empty());
            if !fds[1].revents().is_empty() {
                self.wake.wait()?
            }
            if timer_fired {
                self.pending = Some(self.snapshot(door)?);
            }
        }
    }
}
