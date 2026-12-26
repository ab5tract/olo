//! The trusted adapter owns the transaction and all external resources.

use std::sync::{Arc, atomic::AtomicBool};

use otalk_lang::{Span, ast::BinOp};
use serde::{Deserialize, Serialize};
use serde_json::Value as J;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Query {
    pub kind: Arc<str>,
    pub get: Option<String>,
    pub between: Option<(i64, i64)>,
    pub filters: Vec<(Arc<str>, BinOp, J)>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Thing {
    pub id: Arc<str>,
    pub waiting: bool,
    pub body: Arc<J>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Cause {
    pub action: u64,
    pub from: Arc<str>,
    pub lines: Vec<Arc<str>>,
    pub reason: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub enum Edit {
    Add { kind: Arc<str>, body: J },
    Change { kind: Arc<str>, id: Arc<str>, fields: Vec<(Arc<str>, J)> },
    Delete { kind: Arc<str>, id: Arc<str> },
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub enum Effect {
    Copy(String),
    Notice(String),
}

/// Implementations that accept mutations must stage them until commit. Queries in
/// the same action see those staged writes. Check fixtures use a separate host.
pub trait Host: Send {
    /// Host waits share the cancellation flag with the interpreter.
    fn set_cancel(&mut self, _cancel: Arc<AtomicBool>) {}
    /// Post a message to the window when an observed result changes.
    fn on_refresh(&mut self, _notify: Arc<dyn Fn() + Send + Sync>) {}
    /// A host can retire watches for results the view no longer reads.
    fn rendering(&mut self, _active: bool) {}
    /// A failed frame keeps the previous controls. Hosts with provisional
    /// watches discard those additions and keep the previous subscriptions.
    fn render_aborted(&mut self) {
        self.rendering(false);
    }

    /// Personal source ranges in the checked program. Supply these from the
    /// package composer before the runtime evaluates any initializers.
    fn origins(&self) -> Vec<(Span, String)> {
        Vec::new()
    }
    /// The data owner identifies the original fields, layers and filters
    /// behind the app's aliases. Keep this with the private window state.
    fn window_reads(&self) -> Option<J> {
        None
    }
    /// Check current grants before restoring any window values. Older
    /// snapshots have no record of the sources their writers could read.
    fn allow_window(&mut self, previous: Option<&J>) -> Result<(), String> {
        if previous.is_some() || self.window_reads().is_some() {
            return Err("The data owner must authorize this saved window.".into());
        }
        Ok(())
    }
    fn validate(&self, _program: &otalk_lang::Program) -> Result<(), String> {
        Ok(())
    }

    fn begin(&mut self, _action: u64) -> Result<(), String> {
        Ok(())
    }
    fn commit(&mut self) -> Result<(), String> {
        Ok(())
    }
    /// The window validated its first picture. The host can record
    /// irreversible work here before dispatching the opening action.
    fn commit_window(&mut self) -> Result<(), String> {
        self.commit()
    }
    fn rollback(&mut self) {}
    fn clock(&mut self, _millis: i64) {}
    fn caller(&mut self, _caller: Option<&str>) {}
    /// Only a host with disposable data and simulated effects can run checks.
    fn isolated(&self) -> bool {
        false
    }

    /// Opt in when an empty transaction has no observable effect. During a
    /// check the VM then calls begin at the first source site in each turn.
    fn defer_empty_checks(&self) -> bool {
        false
    }

    /// Check the call chain against the host's source map before each operation.
    /// The last span identifies the operation. Earlier spans identify callers.
    fn source(&mut self, _stack: &[Span]) -> Result<(), String> {
        Ok(())
    }

    fn query(&mut self, _query: &Query) -> Result<Vec<Thing>, String> {
        Err("This app cannot read those records.".into())
    }
    fn edit(&mut self, _edit: Edit, _cause: &Cause) -> Result<String, String> {
        Err("This app cannot change those records.".into())
    }
    fn give(&mut self, _kind: &str, _body: J) -> Result<(), String> {
        Err("Only an isolated check can add fixtures.".into())
    }
    fn ask(&mut self, _app: &str, _offer: &str, _args: &[J]) -> Result<J, String> {
        Err("This app cannot read that offer.".into())
    }
    fn offer(&mut self, _app: &str, _offer: &str, _args: &[J], _cause: &Cause) -> Result<(), String> {
        Err("This app cannot use that action.".into())
    }
    fn effect(&mut self, _effect: Effect, _cause: &Cause) -> Result<(), String> {
        Err("This app cannot perform that operation.".into())
    }
    fn kept(&mut self, _name: &str, _shape: &str) -> Result<Option<J>, String> {
        Ok(None)
    }
    fn keep(&mut self, _name: &str, _shape: &str, _value: J) -> Result<(), String> {
        Ok(())
    }
}

pub(crate) struct Isolated;
impl Host for Isolated {
    fn isolated(&self) -> bool {
        true
    }
}

/// Opaque file handles are scoped to one window and revision. The adapter checks
/// each handle before using it. Its final path component is the display name.
pub trait Files: Send {
    fn choose_files(&mut self) -> Result<Vec<String>, String>;
    fn choose_place(&mut self, name: &str) -> Result<Option<String>, String>;
    fn read_text(&mut self, file: &str) -> Result<Option<String>, String>;
    fn save_text(&mut self, text: &str, file: &str) -> Result<Option<String>, String>;
}
