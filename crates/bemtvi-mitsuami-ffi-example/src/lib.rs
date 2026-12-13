//! The library the examples link: mitsuami's C API with `MIMI_BTV_editor` in it, as one
//! shared library (`libbemtvi_editor`), the way libmitsuami packages mitsuami's own. A
//! library lists the extensions it holds. The build script gathers the headers an app
//! compiles with, the core's, the editor's and mitsuami's wrappers for both (see
//! `build.rs`), and `run.sh` builds an example against them and runs it.

pub use bemtvi_mitsuami_ffi;
pub use mitsuami_ffi;

mitsuami_ffi::extensions![bemtvi_mitsuami_ffi];
