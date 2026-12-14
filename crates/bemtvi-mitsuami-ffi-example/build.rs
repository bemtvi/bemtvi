//! Gathers what a C or C++ app compiles against this library into one folder,
//! `$OUT_DIR/include/mitsuami/`: the C API's headers (mitsuami-ffi's), the editor
//! extension's (`mitsuami_btv_editor.h`), and mitsuami's wrappers generated for exactly
//! this library's API by libmitsuami-gen, from the registry: `mitsuami_helpers.h`,
//! `mitsuami.hpp`, and the editor's `mitsuami_btv_editor_helpers.h` and
//! `mitsuami_btv_editor.hpp`. The library's headers and registries come from the FFI
//! crates' `links` metadata, so they're the ones it's built from; the editor's, a
//! plug-in's, from its crate's folder. The folder reaches
//! the examples' test as `BEMTVI_EXAMPLE_INCLUDE`; `run.sh` asks cargo for it.

use std::env;
use std::fs;
use std::path::{Path, PathBuf};

fn main() {
    let out = PathBuf::from(env::var("OUT_DIR").expect("OUT_DIR"));
    let include = out.join("include");
    let headers = include.join("mitsuami");
    fs::create_dir_all(&headers).expect("make the include folder");

    let dep = |key: &str| {
        println!("cargo:rerun-if-env-changed={key}");
        PathBuf::from(
            env::var(key).unwrap_or_else(|_| panic!("{key} (a links crate publishes it)")),
        )
    };
    // The editor's: a plug-in, not linked, so Cargo passes nothing of it. It's this
    // workspace's, beside this crate.
    let editor = Path::new(env!("CARGO_MANIFEST_DIR")).join("../bemtvi-mitsuami-ffi");
    let mut fragments = vec![dep("DEP_MITSUAMI_REGISTRY").join("mimi.xml")];
    fragments.extend(files(&dep("DEP_MITSUAMI_PLATFORM_REGISTRY"), "xml"));
    fragments.extend(files(&editor.join("registry"), "xml"));
    for dir in [
        dep("DEP_MITSUAMI_INCLUDE"),
        dep("DEP_MITSUAMI_PLATFORM_INCLUDE"),
        editor.join("include"),
    ] {
        for header in files(&dir.join("mitsuami"), "h") {
            let to = headers.join(header.file_name().expect("a file name"));
            fs::copy(&header, &to).unwrap_or_else(|e| panic!("copy {}: {e}", header.display()));
        }
    }

    let read: Vec<&Path> = fragments.iter().map(PathBuf::as_path).collect();
    let wrappers = libmitsuami_gen::generate(&read);
    let made = libmitsuami_gen::newest(&fragments)
        .expect("the registry's files")
        .max(libmitsuami_gen::modified());
    libmitsuami_gen::write(&wrappers, &headers, made).expect("write the wrappers");

    println!(
        "cargo:rustc-env=BEMTVI_EXAMPLE_INCLUDE={}",
        include.display()
    );
    println!("cargo:rerun-if-changed=build.rs");
}

/// The files in `dir` with the extension `ext`, sorted, watched.
fn files(dir: &Path, ext: &str) -> Vec<PathBuf> {
    println!("cargo:rerun-if-changed={}", dir.display());
    let mut files: Vec<PathBuf> = fs::read_dir(dir)
        .unwrap_or_else(|e| panic!("read {}: {e}", dir.display()))
        .map(|entry| entry.expect("a folder entry").path())
        .filter(|path| path.extension().is_some_and(|e| e == ext))
        .collect();
    files.sort();
    files
}
