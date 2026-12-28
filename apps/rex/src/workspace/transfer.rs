use std::collections::HashSet;

use olo_rex_client::SessionView;

use crate::subagents::SubagentRegistry;

/// One server tab and the child tabs the strip presents under it.
/// The block IDs also constrain the broadcast group moved to the new
/// session. Arrival at a reused position never grants a pane input.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Tab {
    pub id: String,
    pub blocks: HashSet<String>,
}

impl Tab {
    pub(crate) fn tree(host: &str, session: &SessionView, selected: &str, children: &SubagentRegistry) -> Vec<Self> {
        let live = session.windows.iter().map(|w| w.window_id.clone()).collect();
        let root = children.root_ancestor(host, &session.session_id, selected, &live);
        session
            .windows
            .iter()
            .filter(|w| children.root_ancestor(host, &session.session_id, &w.window_id, &live) == root)
            .map(|w| Self { id: w.window_id.clone(), blocks: w.all_blocks().map(|b| b.block_id.clone()).collect() })
            .collect()
    }

    pub(crate) fn present(&self, view: &SessionView) -> bool {
        view.windows.iter().find(|w| w.window_id == self.id).is_some_and(|w| w.all_blocks().count() == self.blocks.len() && w.all_blocks().all(|b| self.blocks.contains(&b.block_id)))
    }

    pub(crate) fn absent(&self, view: &SessionView) -> bool {
        view.windows.iter().all(|w| w.window_id != self.id && w.all_blocks().all(|b| !self.blocks.contains(&b.block_id)))
    }
}

#[derive(Clone, Debug)]
pub(crate) struct Transfer {
    pub host: String,
    pub from: String,
    pub to: String,
    pub tabs: Vec<Tab>,
}

impl Transfer {
    pub fn moved(&self, tab: &str) -> bool {
        self.tabs.iter().any(|t| t.id == tab)
    }

    pub fn confirmed(&self, source: &SessionView, dest: &SessionView) -> bool {
        !self.tabs.is_empty() && self.from != self.to && self.from == source.session_id && self.to == dest.session_id && self.tabs.iter().all(|t| t.absent(source) && t.present(dest))
    }

    pub fn move_broadcast(&self, membership: &mut HashSet<(String, String, String)>) {
        for tab in &self.tabs {
            let old = (self.host.clone(), self.from.clone(), tab.id.clone());
            let new = (self.host.clone(), self.to.clone(), tab.id.clone());
            if membership.remove(&old) {
                membership.insert(new);
            } else {
                membership.remove(&new);
            }
        }
    }
}
