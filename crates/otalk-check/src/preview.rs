//! Drive a fresh app through the callbacks exposed by the last successful view.

use std::collections::BTreeMap;
use std::sync::{Arc, atomic::Ordering};
use std::time::{Duration, Instant};

use anyhow::{Result, bail, ensure};
use otalk_lang::Program;
use otalk_runtime::{Node, View};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::{Proposal, StopFlag, host::isolated};

/// Test data supplied by the caller. There is no lookup by profile or by window ID.
/// An in-context caller must project its data through the person's grants first.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(default, deny_unknown_fields)]
pub struct Fixture {
    pub clock: i64,
    pub timezone: String,
    pub seed: u64,
    pub width: f64,
    pub height: f64,
    pub rows: BTreeMap<String, Vec<Value>>,
    pub settings: BTreeMap<String, Value>,
    /// Replies to pure offers, keyed by App.operation.
    pub answers: BTreeMap<String, Value>,
    /// Names are local to the simulated file panel.
    pub files: BTreeMap<String, String>,
}

impl Default for Fixture {
    fn default() -> Self {
        Self {
            // Noon in Seattle on Thursday of the example week.
            clock: 1_798_142_400_000,
            timezone: "America/Los_Angeles".into(),
            seed: 1,
            width: 800.,
            height: 600.,
            rows: BTreeMap::new(),
            settings: BTreeMap::new(),
            answers: BTreeMap::new(),
            files: BTreeMap::new(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(tag = "op", rename_all = "snake_case", deny_unknown_fields)]
pub enum Step {
    Click {
        key: String,
    },
    Fill {
        key: String,
        text: String,
    },
    Press {
        key: String,
    },
    Command {
        key: String,
        action: String,
        #[serde(default)]
        args: Vec<Value>,
    },
    Event {
        name: String,
        #[serde(default)]
        args: Vec<Value>,
    },
    Advance {
        millis: i64,
    },
    Expect {
        key: String,
        text: String,
    },
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Preview {
    pub view: View,
    pub effects: Vec<Proposal>,
    pub steps: Vec<Step>,
    pub width: f64,
    pub height: f64,
}

// Expose only the visible tree. Password fields may still carry a
// backing value for the native editor.
fn visible_controls(nodes: &mut Vec<Node>) {
    nodes.retain(|node| !["away", "hidden"].iter().any(|&key| node.props.get(key) == Some(&Value::Bool(true))));
    for node in nodes {
        if node.props.get("secret") == Some(&Value::Bool(true)) {
            node.props.retain(|key, _| matches!(key.as_str(), "secret" | "name" | "disabled"));
            node.children.clear();
        } else {
            visible_controls(&mut node.children);
        }
    }
}

fn control<'a>(view: &'a View, key: &str) -> Result<&'a Node> {
    let mut matches = view.walk().filter(|n| n.key == key);
    let Some(node) = matches.next() else { bail!("This view has no control named “{key}”.") };
    ensure!(matches.next().is_none(), "Several controls use “{key}”. Give them distinct keys.");
    Ok(node)
}

fn callback(view: &View, key: &str, action: &str) -> Result<u64> {
    let node = control(view, key)?;
    ensure!(node.props.get("disabled") != Some(&Value::Bool(true)), "“{key}” is disabled.");
    node.callbacks.get(action).copied().ok_or_else(|| anyhow::anyhow!("“{key}” has no “{action}” command."))
}

pub fn preview(program: Arc<Program>, fixture: &Fixture, steps: &[Step]) -> Result<Preview> {
    preview_with(program, fixture, steps, &[], StopFlag::default())
}

pub(crate) fn validate(fixture: &Fixture, steps: &[Step]) -> Result<()> {
    ensure!((1.0..=16384.).contains(&fixture.width) && (1.0..=16384.).contains(&fixture.height), "Invalid preview size.");
    ensure!(steps.len() <= 1024 && serde_json::to_vec(&(fixture, steps))?.len() <= 4_194_304, "A preview can use up to 1024 steps and 4 MiB of inputs.");
    Ok(())
}

pub fn preview_with(program: Arc<Program>, fixture: &Fixture, steps: &[Step], others: &[Arc<Program>], cancel: StopFlag) -> Result<Preview> {
    validate(fixture, steps)?;
    ensure!(!cancel.load(Ordering::Relaxed), "The preview was cancelled.");
    let deadline = Instant::now() + Duration::from_secs(10);
    let (mut app, recording) = isolated(program, fixture, others, cancel.clone(), deadline)?;
    app.open()?;
    let mut view = app.render(fixture.width, fixture.height)?;
    visible_controls(&mut view.nodes);
    let mut inputs = steps.to_vec();
    for (step, recorded) in steps.iter().zip(&mut inputs) {
        ensure!(!cancel.load(Ordering::Relaxed), "The preview was cancelled.");
        ensure!(Instant::now() < deadline, "The preview timed out.");
        match step {
            Step::Click { key } => app.invoke(callback(&view, key, "press")?, &[])?,
            Step::Fill { key, text } => {
                if control(&view, key)?.props.get("secret") == Some(&Value::Bool(true))
                    && let Step::Fill { text, .. } = recorded
                {
                    text.clear();
                }
                app.invoke(callback(&view, key, "change")?, &[Value::String(text.clone())])?;
            }
            Step::Press { key } => {
                app.key(key, true)?;
                app.key(key, false)?;
            }
            Step::Command { key, action, args } => {
                if control(&view, key)?.props.get("secret") == Some(&Value::Bool(true))
                    && let Step::Command { args, .. } = recorded
                {
                    args.clear();
                }
                app.invoke(callback(&view, key, action)?, args)?;
            }
            Step::Event { name, args } => app.event(name, args)?,
            Step::Advance { millis } => {
                ensure!(*millis >= 0, "Use a nonnegative time interval.");
                app.advance(*millis)?;
            }
            Step::Expect { key, text } => {
                let actual = control(&view, key)?.text();
                ensure!(actual == text, "“{key}” showed “{actual}”. The check expected “{text}”.");
                continue;
            }
        }
        view = app.render(fixture.width, fixture.height)?;
        visible_controls(&mut view.nodes);
    }
    Ok(Preview { view, effects: recording.take(), steps: inputs, width: fixture.width, height: fixture.height })
}

/// Evaluate setting ranges and effect text in the same clean environment as a check.
pub fn settings(program: Arc<Program>, fixture: &Fixture, others: &[Arc<Program>]) -> Result<Value> {
    if program.settings.is_empty() && fixture.settings.is_empty() {
        return Ok(json!({}));
    }
    let (mut app, _) = isolated(program, fixture, others, StopFlag::default(), Instant::now() + Duration::from_secs(3))?;
    Ok(app.settings()?)
}
