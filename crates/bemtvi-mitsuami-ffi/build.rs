//! Tells what packages this plug-in with a library where its header and registry
//! fragment are: `DEP_BEMTVI_EDITOR_INCLUDE` and `DEP_BEMTVI_EDITOR_REGISTRY` in its build
//! script (`links = "bemtvi-editor"`). The wrappers are generated from them.

fn main() {
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
    println!("cargo:include={}", dir.join("include").display());
    println!("cargo:registry={}", dir.join("registry").display());
    println!("cargo:rerun-if-changed=build.rs");
}
