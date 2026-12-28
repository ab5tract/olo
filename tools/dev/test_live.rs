//! Live tests can use helpers built in a separate target directory.

use std::path::{Path, PathBuf};

pub fn target() -> Option<PathBuf> {
    let root = PathBuf::from(std::env::var_os("OLO_LIVE_TARGET")?);
    assert!(root.is_absolute(), "OLO_LIVE_TARGET needs an absolute path, got {root:?}");
    Some(root)
}

#[allow(dead_code)]
pub fn helper(name: &str) -> Option<PathBuf> {
    target().map(|root| root.join("debug").join(name))
}

#[allow(dead_code)]
pub fn sibling(program: &Path, name: &str) -> PathBuf {
    helper(name).unwrap_or_else(|| program.with_file_name(name))
}

/// Private desktop fixtures run their helpers from a debug directory.
/// Without a separate helper build, use the target Cargo reported.
#[allow(dead_code)]
pub fn desktop_target() -> PathBuf {
    target().or_else(|| std::env::var_os("CARGO_TARGET_DIR").map(PathBuf::from)).unwrap_or_else(|| Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target"))
}
