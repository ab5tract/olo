//! Find the programs that test-changed staged together for a live test.

use std::path::{Path, PathBuf};

/// Direct runs use Cargo's original CARGO_BIN_EXE path.
pub fn program(cargo: impl AsRef<Path>) -> PathBuf {
    let cargo = cargo.as_ref();
    match std::env::var_os("OLO_TEST_BIN_DIR") {
        Some(dir) => PathBuf::from(dir).join(cargo.file_name().unwrap()),
        None => cargo.to_owned(),
    }
}
