//! The examples compile against the headers the library's build script gathers (the
//! C API's, the editor's, and mitsuami's wrappers generated for both), warnings as
//! errors: the raw-API one and the helpers one as C99 and C11 (mitsuami-ffi-gen's
//! check, with every compiler it knows, MSVC's on Windows), and the C++ one as C++20,
//! the form `mitsuami.hpp` is written for (designated initializers, as libmitsuami's
//! counter.cpp), with `c++` where it's installed. Then clang-tidy lints each with this
//! crate's `.clang-tidy`, any finding an error, where clang-tidy is installed. (Their
//! layout is clang-format's, which the pre-commit hook checks.)

use std::path::Path;
use std::process::Command;

fn main() {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR"));
    let include = env!("BEMTVI_EXAMPLE_INCLUDE");
    for example in ["editor_raw.c", "editor.c"] {
        mitsuami_ffi_gen::check_syntax(dir, &[include], example);
    }
    cxx20(dir, include, "editor.cpp");
    for (example, std) in [
        ("editor_raw.c", "-std=c11"),
        ("editor.c", "-std=c11"),
        ("editor.cpp", "-std=c++20"),
    ] {
        tidy(dir, include, example, std);
    }
}

/// `file` has nothing clang-tidy finds, with this crate's `.clang-tidy` (which makes
/// every finding an error); skipped where there's no clang-tidy.
fn tidy(dir: &Path, include: &str, file: &str, std: &str) {
    let status = Command::new("clang-tidy")
        .current_dir(dir)
        .args(["--quiet", file, "--", std])
        .arg(format!("-I{include}"))
        .status();
    match status {
        Ok(status) => assert!(status.success(), "clang-tidy finds something in {file}"),
        Err(_) => println!("clang-tidy isn't installed: {file} isn't linted"),
    }
}

/// `file` compiles as C++20 with `c++`, warnings as errors; skipped where there's none.
fn cxx20(dir: &Path, include: &str, file: &str) {
    let status = Command::new("c++")
        .current_dir(dir)
        .args([
            "-fsyntax-only",
            "-std=c++20",
            "-Wall",
            "-Wextra",
            "-pedantic",
            "-Werror",
        ])
        .arg(format!("-I{include}"))
        .arg(file)
        .status();
    match status {
        Ok(status) => assert!(
            status.success(),
            "{file} doesn't compile with c++ -std=c++20"
        ),
        Err(_) => println!("c++ isn't installed: {file} isn't compiled"),
    }
}
