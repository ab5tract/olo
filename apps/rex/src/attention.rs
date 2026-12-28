//! Olo notifications for work outside the focused workspace. A pane owns one
//! notification until it is seen, dismissed, or its session goes away.
mod policy;

pub(crate) use policy::{MutedTab, instance, terminal_text};
use std::collections::{HashMap, HashSet};

use olo_kit::notify::{Note, NoteEvent, NoteId, NoteKind, Notifier};

use crate::{hub::BlockKey, ui::WinId};

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum Target {
    Pane(BlockKey),
    Session { host_key: String, session_id: String },
    Host(String),
}

impl Target {
    fn visible_in(&self, front: &Self) -> bool {
        match (self, front) {
            (Self::Host(h), Self::Pane(p)) => h == &p.host_key,
            (Self::Host(h), Self::Session { host_key, .. }) => h == host_key,
            (Self::Session { host_key, session_id }, Self::Pane(p)) => host_key == &p.host_key && session_id == &p.session_id,
            _ => self == front,
        }
    }

    fn follow(&mut self, moved: &crate::workspace::Transfer) -> bool {
        if let Self::Pane(key) = self
            && key.host_key == moved.host
            && key.session_id == moved.from
            && moved.tabs.iter().any(|tab| tab.blocks.contains(&key.block_id))
        {
            key.session_id.clone_from(&moved.to);
            return true;
        }
        false
    }

    fn args(&self) -> Vec<String> {
        match self {
            Self::Pane(k) => vec!["--focus-block".into(), k.host_key.clone(), k.session_id.clone(), k.block_id.clone()],
            Self::Session { host_key, session_id } => vec!["--session".into(), host_key.clone(), session_id.clone()],
            Self::Host(k) => vec!["--focus-host".into(), k.clone()],
        }
    }
}

pub struct Attention {
    notifier: Notifier,
    notes: HashMap<Target, NoteId>,
    showing: HashMap<WinId, Target>,
    weak_crypto_seen: HashSet<String>,
    unread_count: u32,
}

impl Attention {
    pub fn new() -> Self {
        // Each OTalk profile has its own desktop identity. Its unread
        // count must follow the same row as its windows.
        let (name, entry) = if crate::alternate::profile().is_some() { ("Olo Rex Client (otalk)", olo_kit::app_id()) } else { ("Olo Rex Client", "olo-rex") };
        Self { notifier: Notifier::with_events(name, entry, crate::ui::notification_event), notes: HashMap::new(), showing: HashMap::new(), weak_crypto_seen: HashSet::new(), unread_count: 0 }
    }

    pub(crate) fn preview_sound(&self, name: &str, volume: f32) {
        self.notifier.play_cue(name, volume);
    }

    pub fn show(&mut self, target: Target, title: String, body: String, kind: NoteKind, activity: Option<crate::agent::AgentActivity>) {
        if self.showing.values().any(|front| target.visible_in(front)) {
            return;
        }
        let action = match target {
            Target::Pane(_) => "Show Pane",
            Target::Session { .. } => "Show Session",
            Target::Host(_) => "Show Host",
        };
        let mut note = Note::new(title).body(body).kind(kind).icon("rex").action("default", action).shows(target.args());
        if crate::alternate::profile().is_some() && matches!(&target, Target::Pane(_)) {
            let model = crate::settings::otalk::current();
            let signals = model.signals(activity);
            if !signals.notification {
                if signals.sound && !self.notes.contains_key(&target) {
                    let (name, volume) = model.cue(activity);
                    self.notifier.play_cue(name, volume);
                }
                return;
            }
            if signals.sound {
                let (name, volume) = model.cue(activity);
                note = note.cue(name, volume);
            } else {
                note.silent = true;
            }
        }
        let id = self.notifier.show(self.notes.get(&target).copied(), note);
        self.notes.insert(target, id);
    }

    /// A quiet notification that makes no sound and always shows (e.g. a host
    /// command auto-approved while Deskbar's Approve Without Asking is active).
    pub fn quiet(&mut self, title: String, body: String) {
        let mut note = Note::new(title).body(body).icon("rex");
        note.silent = true;
        self.notifier.show(None, note);
    }

    /// A deduplicated, non-blocking warning notification emitted once per
    /// session when a connection succeeds using legacy/classical cryptography.
    pub fn weak_crypto(&mut self, dedup_key: String, title: String, body: String) {
        if !self.weak_crypto_seen.insert(dedup_key.clone()) {
            return;
        }
        let mut note = Note::new(title).body(body).icon("rex").badge("Legacy Crypto").apart(dedup_key).action("pqc-wizard", "Transition Wizard");
        note.silent = true;
        self.notifier.show(None, note);
    }

    pub fn showing(&mut self, window: WinId, front: Target) {
        self.notes.retain(|target, id| {
            if target.visible_in(&front) {
                self.notifier.close(*id);
                false
            } else {
                true
            }
        });
        self.showing.insert(window, front);
    }

    pub fn hide(&mut self, window: WinId) {
        self.showing.remove(&window);
    }

    /// A click on a notification that predates a move still opens that pane.
    pub(crate) fn transferred(&mut self, moved: &crate::workspace::Transfer) {
        for target in self.showing.values_mut() {
            target.follow(moved);
        }
        let mut changed = Vec::new();
        self.notes.retain(|target, id| {
            let mut next = target.clone();
            if next.follow(moved) {
                changed.push((next, *id));
                false
            } else {
                true
            }
        });
        for (target, id) in changed {
            if let Some(old) = self.notes.insert(target, id) {
                self.notifier.close(old);
            }
        }
    }

    pub(crate) fn badge(&mut self, count: u32) {
        if count != self.unread_count {
            self.unread_count = count;
            self.notifier.badge(count);
        }
    }

    pub fn has_notes(&self) -> bool {
        !self.notes.is_empty()
    }

    pub fn prune(&mut self, live: impl Fn(&Target) -> bool) {
        self.notes.retain(|target, id| {
            if live(target) {
                true
            } else {
                self.notifier.close(*id);
                false
            }
        });
    }

    pub fn event(&mut self, event: NoteEvent) -> Option<(Target, Option<String>)> {
        match event {
            NoteEvent::Action { key, .. } if key == "pqc-wizard" => {
                let _ = olo_xdg::open::spawn_app(&["olo-doctor".into(), "--pqc-wizard".into()], "olo.doctor");
                None
            }
            NoteEvent::Action { id, key, token } if key == "default" => self.notes.iter().find(|(_, v)| **v == id).map(|(target, _)| (target.clone(), token)),
            NoteEvent::Closed { id } => {
                self.notes.retain(|_, v| *v != id);
                None
            }
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn visibility_uses_the_notifications_own_scope() {
        let pane = |host: &str, session: &str, block: &str| Target::Pane(BlockKey { host_key: host.into(), session_id: session.into(), block_id: block.into() });
        let session = Target::Session { host_key: "first".into(), session_id: "work".into() };
        let host = Target::Host("first".into());
        let front = pane("first", "work", "one");

        assert!(front.visible_in(&front) && session.visible_in(&front) && host.visible_in(&front));
        assert!(!pane("first", "work", "two").visible_in(&front));
        assert!(!pane("second", "work", "one").visible_in(&front));
        assert!(!session.visible_in(&pane("first", "other", "one")));
        assert!(!session.visible_in(&pane("second", "work", "one")));
        assert!(session.visible_in(&session) && host.visible_in(&session));
        assert!(!front.visible_in(&session) && !session.visible_in(&host));
        assert_eq!(session.args(), ["--session", "first", "work"]);
    }
}
