//! Compiles the built-in `:help` files (`runtime/doc/`, generated from the book by
//! `book/gen/vimdoc.py`) into the crate: writes `$OUT_DIR/builtin_docs.rs`, a
//! `(name, text)` table of every file there, so a file added or removed by the
//! generator needs no edit here.

use std::fmt::Write as _;
use std::path::Path;

fn main() {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("runtime/doc");
    println!("cargo:rerun-if-changed={}", dir.display());
    let mut names: Vec<String> = std::fs::read_dir(&dir)
        .unwrap_or_else(|e| panic!("reading {}: {e}", dir.display()))
        .map(|e| {
            e.expect("a runtime/doc entry")
                .file_name()
                .into_string()
                .expect("a UTF-8 file name")
        })
        .filter(|n| n == "tags" || n.ends_with(".txt"))
        .collect();
    names.sort();
    let mut out = String::from("pub(crate) static BUILTIN_DOCS: &[(&str, &str)] = &[\n");
    for name in &names {
        let path = dir.join(name);
        println!("cargo:rerun-if-changed={}", path.display());
        writeln!(
            out,
            "    ({name:?}, include_str!({:?})),",
            path.display().to_string()
        )
        .unwrap();
    }
    out.push_str("];\n");
    let dest = Path::new(&std::env::var("OUT_DIR").expect("OUT_DIR")).join("builtin_docs.rs");
    std::fs::write(&dest, out).unwrap_or_else(|e| panic!("writing {}: {e}", dest.display()));
}
