//! The built-in `:help` (`btv.help`, prelude/help.lua) is covered by `btv.test` specs
//! that drive a real editor — they came over from the `bemtvi-help` plugin with the
//! code. This runs them through the real binary's `--test-plugin` runner so
//! `cargo test` runs them too.
//!
//! `tests/help/` is the runner's sole runtimepath entry: `test/*_spec.lua` are the
//! specs, and `doc/bemtvi-help.txt` is a fixture help file (the plugin's old manual,
//! which has every construct the viewer handles: headings, tags, links, `>lua` blocks).

use std::process::Command;

#[test]
fn help_specs_pass() {
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/help");
    let out = Command::new(env!("CARGO_BIN_EXE_bemtvi"))
        .arg("--test-plugin")
        .arg(&dir)
        .output()
        .expect("spawn bemtvi --test-plugin");
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(
        out.status.success(),
        "help specs failed:\n{stdout}\n{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(
        stdout.contains(" passed, 0 failed"),
        "no summary line:\n{stdout}"
    );
}
