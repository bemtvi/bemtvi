//! The extension's C header (`include/mitsuami/mitsuami_btv_editor.h`) and registry
//! fragment (`registry/mimi_btv_editor.xml`) are generated from its source, against
//! mitsuami-ffi's, by mitsuami-ffi-gen: this fails when either is stale, and
//! `MITSUAMI_UPDATE_SNAPSHOTS=1` writes them.

// Every binary that links mitsuami-ffi lists its extensions.
mitsuami_ffi::extensions![bemtvi_mitsuami_ffi];

fn main() {
    mitsuami_ffi_gen::generate(&mitsuami_ffi_gen::Library::extension(
        env!("CARGO_MANIFEST_DIR"),
        env!("MITSUAMI_FFI_DIR"),
    ));
}
