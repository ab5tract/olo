//! A host needs a new daemon when any local crate it uses changes.

use std::{
    collections::BTreeSet,
    path::{Path, PathBuf},
};

#[path = "../../../crates/armadad-carried/src/inputs.rs"]
mod inputs;

fn manifest(dir: &Path) -> toml::Table {
    toml::from_str(&std::fs::read_to_string(dir.join("Cargo.toml")).unwrap()).unwrap()
}

#[test]
fn the_carried_daemon_watches_every_local_dependency() {
    let daemon = Path::new(env!("CARGO_MANIFEST_DIR")).canonicalize().unwrap();
    let root = daemon.ancestors().nth(2).unwrap().to_owned();
    let workspace = manifest(&root);
    let shared = workspace["workspace"]["dependencies"].as_table().unwrap();
    let watched: BTreeSet<_> = inputs::WATCHED.iter().map(PathBuf::from).collect();
    let mut required = BTreeSet::from([PathBuf::from("Cargo.toml")]);
    let mut pending = vec![daemon];
    while let Some(dir) = pending.pop() {
        let local = dir.strip_prefix(&root).unwrap();
        if !required.insert(local.join("Cargo.toml")) {
            continue;
        }
        required.insert(local.join("src"));
        if dir.join("build.rs").is_file() {
            required.insert(local.join("build.rs"));
        }

        // Follow build and runtime dependencies on both host architectures.
        // Test dependencies alone never change the executable we ship.
        let package = manifest(&dir);
        let targets = package.get("target").and_then(toml::Value::as_table).into_iter().flat_map(|table| table.values()).filter_map(toml::Value::as_table);
        for section in std::iter::once(&package).chain(targets) {
            for kind in ["dependencies", "build-dependencies"] {
                let Some(deps) = section.get(kind).and_then(toml::Value::as_table) else { continue };
                for (name, spec) in deps {
                    let inherited = spec.get("workspace").and_then(toml::Value::as_bool) == Some(true);
                    let (base, spec) = if inherited { (&root, &shared[name]) } else { (&dir, spec) };
                    if let Some(path) = spec.get("path").and_then(toml::Value::as_str) {
                        pending.push(base.join(path).canonicalize().unwrap());
                    }
                }
            }
        }
    }

    let missing: Vec<_> = required.difference(&watched).collect();
    assert!(missing.is_empty(), "carried daemon build ignores {missing:?}");
}
