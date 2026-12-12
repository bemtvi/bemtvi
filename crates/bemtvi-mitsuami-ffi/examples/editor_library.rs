//! The library `editor.c` links: mitsuami's C API with `MIMI_BTV_editor` in it, as one
//! shared library, the way libmitsuami packages mitsuami's own. An app's library lists
//! the extensions it holds; two copies of mitsuami in one process would be two cores.
//! `run-editor.sh` builds it (`cargo build --example editor_library`).

pub use bemtvi_mitsuami_ffi;
pub use mitsuami_ffi;

mitsuami_ffi::extensions![bemtvi_mitsuami_ffi];
