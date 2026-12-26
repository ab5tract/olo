//! Generate dispatch keys from the same ordered rows the compiler reads.
//! The generated file has no dependency on the kit, VM or an installed app.

use std::{env, fmt::Write, fs, path::PathBuf};

fn variant(name: &str) -> String {
    let mut out = String::new();
    for word in name.split(['.', '_']) {
        assert!(!word.is_empty() && word.bytes().all(|c| c.is_ascii_alphanumeric()), "Invalid registry name {name}");
        out.push(word.as_bytes()[0].to_ascii_uppercase() as char);
        out.push_str(&word[1..]);
    }
    out
}

fn main() {
    println!("cargo:rerun-if-changed=src/elements.txt");
    println!("cargo:rerun-if-changed=src/library.txt");
    let elements = include_str!("src/elements.txt").split_once("# elements\n").expect("control section").1;
    let mut out = String::from("dispatch!(Control, Element, element, elements;\n");
    for (i, row) in elements.lines().filter(|l| !l.is_empty()).enumerate() {
        let name = row.split_once('(').expect("control signature").0;
        writeln!(out, "    {} = {i} => {name:?},", variant(name)).unwrap();
    }
    out.push_str(");\ndispatch!(CheckOperation, Entry, entry, entries;\n");
    for (i, row) in include_str!("src/library.txt").lines().filter(|l| !l.is_empty() && !l.starts_with("# ")).enumerate() {
        if let Some(check) = row.strip_prefix("check ") {
            let name = check.split_once('(').expect("check signature").0;
            writeln!(out, "    {} = {i} => {name:?},", variant(name)).unwrap();
        }
    }
    out.push_str(");\n");
    fs::write(PathBuf::from(env::var_os("OUT_DIR").unwrap()).join("bindings.rs"), out).unwrap();
}
