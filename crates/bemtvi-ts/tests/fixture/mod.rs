//! Shared hermetic grammar fixture for the engine integration tests: compiles a
//! real grammar's C sources out of the cargo registry (dev-dependencies, so the
//! sources are guaranteed present) into a temp dir laid out like the engine's
//! data dir — the same fixture pattern as `crates/bemtvi/tests/syntax.rs`, with
//! no network and no `:TSInstall`.

// Each test binary includes this module and uses a subset of the helpers.
#![allow(dead_code)]

use std::path::{Path, PathBuf};

/// A unique temp dir under the system temp root (the harness convention — no
/// tempfile dep), removed on drop.
pub struct TempDir(pub PathBuf);

impl TempDir {
    pub fn new(tag: &str) -> Self {
        let pid = std::process::id();
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!("bemtvi_ts_{tag}_{pid}_{nanos}"));
        std::fs::create_dir_all(&dir).expect("create temp dir");
        TempDir(dir)
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// Compile a grammar's C sources (`parser.c` + the always-present `scanner.c`)
/// from `src_dir` into `<root>/parser/<lang>.so` via the system C compiler —
/// mirroring how a user installs a parser, but hermetic.
pub fn compile_grammar(root: &Path, lang: &str, src_dir: &Path) {
    compile_grammar_as(root, lang, lang, src_dir)
}

/// [`compile_grammar`], but installed under a different name than the one the
/// sources export: the loader looks up `tree_sitter_<lang>`, so `real`'s export is
/// renamed to `lang`'s with a `-D`. Lets one real grammar stand in for several
/// distinct languages, which is how a test gets more than one *cold grammar load*
/// out of the two grammars the registry gives us.
pub fn compile_grammar_as(root: &Path, lang: &str, real: &str, src_dir: &Path) {
    let dir = root.join("parser");
    std::fs::create_dir_all(&dir).unwrap();
    let out = dir.join(format!("{lang}.so"));
    let cc = c_compiler();
    let status = std::process::Command::new(&cc[0])
        .args(&cc[1..])
        .args(["-shared", "-fPIC", "-O1"])
        .arg(format!("-Dtree_sitter_{real}=tree_sitter_{lang}"))
        .arg("-I")
        .arg(src_dir)
        .arg(src_dir.join("parser.c"))
        .arg(src_dir.join("scanner.c"))
        .arg("-o")
        .arg(&out)
        .status()
        .expect("run C compiler");
    assert!(status.success(), "compiling {lang} grammar fixture failed");
}

/// The C compiler argv prefix: `$CC` when set, else `cc` on unix, else (Windows
/// has no system `cc`) the editor's pinned Zig as `zig cc`, cached under the
/// system temp dir across runs. Mirrors `bemtvi_test_harness::c_compiler`, which
/// this crate can't depend on without pulling the whole server into its tests.
fn c_compiler() -> Vec<String> {
    if let Ok(cc) = std::env::var("CC") {
        if !cc.trim().is_empty() {
            return cc.split_whitespace().map(str::to_string).collect();
        }
    }
    if !cfg!(windows) {
        return vec!["cc".into()];
    }
    static ZIG: std::sync::OnceLock<PathBuf> = std::sync::OnceLock::new();
    let zig = ZIG.get_or_init(|| {
        let cache = std::env::temp_dir().join("bemtvi-test-toolchain");
        let shared = cache.join("zig");
        if !shared.exists() {
            // Stage then rename, so concurrent test binaries never see a
            // half-unpacked tree; the loser of the rename uses the winner's.
            let stage = cache.join(format!("stage-ts-{}", std::process::id()));
            bemtvi_ts::install::ensure_zig(&stage).expect("fetch the pinned zig");
            let _ = std::fs::rename(stage.join("zig"), &shared);
            let _ = std::fs::remove_dir_all(&stage);
        }
        bemtvi_ts::install::ensure_zig(&cache).expect("cached zig")
    });
    vec![zig.to_string_lossy().into_owned(), "cc".into()]
}

/// Write `<root>/queries/<lang>/<name>.scm`.
pub fn write_query(root: &Path, lang: &str, name: &str, scm: &str) {
    let dir = root.join("queries").join(lang);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join(format!("{name}.scm")), scm).unwrap();
}

/// The unpacked source of the dependency `name` in the cargo registry, at the version
/// the workspace's `Cargo.lock` resolves (a dev-dependency, so cargo guarantees it is
/// unpacked). A directory name with the version written out goes stale with the next
/// upgrade and keeps passing only where an old copy lingers in the registry. A copy of
/// `bemtvi_test_harness::crate_src_dir`, which this crate can't depend on: the harness
/// depends on it.
pub fn crate_src_dir(name: &str) -> PathBuf {
    let lock = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../Cargo.lock");
    let text =
        std::fs::read_to_string(&lock).unwrap_or_else(|e| panic!("read {}: {e}", lock.display()));
    let mut versions = Vec::new();
    for pkg in text.split("[[package]]") {
        let field = |key: &str| {
            pkg.lines()
                .find_map(|l| l.strip_prefix(&format!("{key} = \"")))
                .and_then(|v| v.strip_suffix('"'))
        };
        if field("name") == Some(name)
            && field("source").is_some_and(|s| s.starts_with("registry+"))
        {
            versions.extend(field("version"));
        }
    }
    let version = match versions.as_slice() {
        [v] => *v,
        [] => panic!("{name} is not a registry package in {}", lock.display()),
        many => panic!("{name} is locked at several versions ({many:?}); name one"),
    };
    let cargo_home = std::env::var("CARGO_HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|_| {
            PathBuf::from(
                std::env::var("HOME")
                    .or_else(|_| std::env::var("USERPROFILE"))
                    .expect("HOME, USERPROFILE or CARGO_HOME must be set"),
            )
            .join(".cargo")
        });
    let registry = cargo_home.join("registry").join("src");
    let dir = format!("{name}-{version}");
    for index in std::fs::read_dir(&registry).expect("read cargo registry src") {
        let candidate = index.unwrap().path().join(&dir);
        if candidate.is_dir() {
            return candidate;
        }
    }
    panic!("{dir} (the locked version) not found under {registry:?}");
}

/// Install the Rust grammar (compiled parser + its bundled highlights query)
/// under `root`.
pub fn install_rust_grammar(root: &Path) {
    let src = crate_src_dir("tree-sitter-rust").join("src");
    compile_grammar(root, "rust", &src);
    write_query(
        root,
        "rust",
        "highlights",
        tree_sitter_rust::HIGHLIGHTS_QUERY,
    );
}

/// Install the Rust grammar under an assumed *other* language's name — a distinct
/// grammar as far as the engine is concerned (its own `.so` to `dlopen`, its own
/// queries to compile), so a document can inject several languages that each cost a
/// real cold load.
pub fn install_rust_grammar_as(root: &Path, lang: &str) {
    let src = crate_src_dir("tree-sitter-rust").join("src");
    compile_grammar_as(root, lang, "rust", &src);
    write_query(root, lang, "highlights", tree_sitter_rust::HIGHLIGHTS_QUERY);
}

/// Install the Markdown block grammar + its bundled queries under `root` — a
/// host grammar whose `(section)` nodes nest, for the injection tests.
pub fn install_markdown_grammar(root: &Path) {
    let md = crate_src_dir("tree-sitter-md").join("tree-sitter-markdown");
    compile_grammar(root, "markdown", &md.join("src"));
    for name in ["highlights", "injections"] {
        let scm = std::fs::read_to_string(md.join("queries").join(format!("{name}.scm")))
            .expect("read markdown query");
        write_query(root, "markdown", name, &scm);
    }
}

/// Install the Markdown inline grammar + its highlights query under `root`: the one
/// the block grammar's bundled injection query hands every paragraph to.
pub fn install_markdown_inline_grammar(root: &Path) {
    let md = crate_src_dir("tree-sitter-md").join("tree-sitter-markdown-inline");
    compile_grammar(root, "markdown_inline", &md.join("src"));
    let scm = std::fs::read_to_string(md.join("queries").join("highlights.scm"))
        .expect("read markdown_inline query");
    write_query(root, "markdown_inline", "highlights", &scm);
}
