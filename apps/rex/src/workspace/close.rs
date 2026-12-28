use olo_rex_client::SessionView;
use std::collections::HashSet;

use super::{Tab, focused};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Close {
    Pane,
    OtherPanes,
    Layer,
    Tab,
    OtherTabs,
    Session,
}

/// An exact scope for one confirmation. New arrivals never become part
/// of a pending close, including a new pane in an existing tab.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Closing {
    pub scope: Close,
    pub tabs: Vec<Tab>,
    pub panes: Vec<String>,
    explicit: bool,
    layer: Option<String>,
}

impl Closing {
    pub fn capture(session: &SessionView, scope: Close, end_last: bool) -> Result<Self, String> {
        if scope == Close::Layer {
            return Err("Choose a floating layer.".into());
        }
        let selected = session.active_window().or_else(|| session.windows.first());
        let mut scope = scope;
        if end_last && session.windows.len() == 1 && (scope == Close::Tab || (scope == Close::Pane && session.windows[0].all_blocks().count() == 1)) {
            scope = Close::Session;
        }
        let mut tabs = Vec::new();
        let mut panes = Vec::new();
        for w in &session.windows {
            let active = selected.is_some_and(|chosen| chosen.window_id == w.window_id);
            match scope {
                Close::Tab | Close::Pane | Close::OtherPanes if !active => continue,
                Close::OtherTabs if active => continue,
                _ => {}
            }
            let focus = focused(w);
            if matches!(scope, Close::Pane | Close::OtherPanes) && focus.is_none() {
                return Err("Choose a visible pane.".into());
            }
            let blocks: HashSet<String> = w.all_blocks().map(|b| b.block_id.clone()).collect();
            tabs.push(Tab { id: w.window_id.clone(), blocks });
            panes.extend(
                w.all_blocks()
                    .filter(|b| match scope {
                        Close::Pane => Some(b.block_id.as_str()) == focus,
                        Close::OtherPanes => Some(b.block_id.as_str()) != focus,
                        _ => true,
                    })
                    .map(|b| b.block_id.clone()),
            );
        }
        if (matches!(scope, Close::Tab | Close::OtherTabs) && tabs.is_empty()) || (matches!(scope, Close::Pane | Close::OtherPanes) && panes.is_empty()) {
            return Err("There is nothing to close.".into());
        }
        Ok(Self { scope, tabs, panes, explicit: false, layer: None })
    }

    /// The close box names its own target even when another tab or
    /// pane has focus. A tab that gained a pane needs a fresh prompt.
    pub fn at(view: &SessionView, tab: Option<&str>, block: Option<&str>, end_last: bool) -> Result<Self, String> {
        if tab.is_none() && block.is_none() {
            return Self::capture(view, Close::Session, end_last);
        }
        let window = view.windows.iter().find(|w| tab.is_none_or(|id| id == w.window_id) && block.is_none_or(|id| w.find_block(id).is_some())).ok_or("The tab or pane closed.")?;
        let blocks: HashSet<_> = window.all_blocks().map(|b| b.block_id.clone()).collect();
        if end_last && view.windows.len() == 1 && (block.is_none() || blocks.len() == 1) {
            return Self::capture(view, Close::Session, false);
        }
        let (scope, panes) = match block {
            Some(id) => (Close::Pane, vec![id.to_owned()]),
            None => (Close::Tab, window.all_blocks().map(|b| b.block_id.clone()).collect()),
        };
        Ok(Self { scope, tabs: vec![Tab { id: window.window_id.clone(), blocks }], panes, explicit: true, layer: None })
    }

    pub fn floating(view: &SessionView, id: &str, end_last: bool) -> Result<Self, String> {
        let (window, layer) = view
            .windows
            .iter()
            .find_map(|w| w.layers.iter().find(|l| !id.is_empty() && l.layer_id == id && l.layer_kind() == olo_rex_client::LayerKind::Floating).map(|l| (w, l)))
            .ok_or("The floating layer closed.")?;
        if layer.blocks.is_empty() {
            return Err("The floating layer has no panes.".into());
        }
        let mut plan = Self::at(view, Some(&window.window_id), None, false)?;
        if plan.panes.len() == layer.blocks.len() {
            return Self::at(view, Some(&window.window_id), None, end_last);
        }
        plan.scope = Close::Layer;
        plan.layer = Some(id.to_owned());
        plan.panes = layer.blocks.iter().map(|b| b.block_id.clone()).collect();
        Ok(plan)
    }

    /// Compare the remaining scope with the original selection minus
    /// exactly the operations the server has already confirmed.
    pub(crate) fn current_after(&self, view: &SessionView, closed: usize) -> bool {
        let mut pending = self.clone();
        match self.scope {
            Close::OtherTabs => {
                let removed: HashSet<_> = pending.tabs.drain(..closed).flat_map(|t| t.blocks).collect();
                pending.panes.retain(|id| !removed.contains(id));
            }
            Close::OtherPanes | Close::Layer => {
                for pane in pending.panes.drain(..closed) {
                    pending.tabs[0].blocks.remove(&pane);
                }
            }
            _ => return false,
        }
        pending.current(view)
    }

    pub fn current(&self, view: &SessionView) -> bool {
        if let Some(id) = &self.layer {
            return Self::floating(view, id, false).is_ok_and(|layer| layer == *self);
        }
        if self.explicit {
            return self.tabs.iter().all(|tab| tab.present(view));
        }
        Self::capture(view, self.scope, false).is_ok_and(|present| present == *self)
    }
}
