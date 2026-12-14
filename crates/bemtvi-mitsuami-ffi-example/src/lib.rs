//! The library the examples link: mitsuami's C API and its platform's extensions, as one
//! shared library (`libbemtvi_editor`), the way libmitsuami packages them. The editor
//! isn't in it: `MIMI_BTV_editor` is a plug-in (`libmimi_btv`), which this library loads
//! as an example runs, from `mitsuami/extensions` beside it. The build script gathers
//! the headers an app compiles with, the core's, the editor's and mitsuami's wrappers
//! for both (see `build.rs`), and `run.sh` builds an example against them, puts the
//! plug-in where the library looks, and runs it.

pub use mitsuami_ffi;
pub use mitsuami_ffi_platform;

mitsuami_ffi::extensions![; mitsuami_ffi_platform::EXTENSIONS];
