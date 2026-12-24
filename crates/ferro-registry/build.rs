//! Embeds the official registry (`registry/official/formulas/`) in the binary: until
//! registries are synchronized over the network, a fresh FERRO already knows these
//! packages. With it, the number of this catalog, when the CI builds FERRO
//! (`FERRO_CATALOG_VERSION`): it tells which one is newer, this one or one downloaded.

use std::fmt::Write;
use std::path::Path;

fn main() {
    let manifest = std::env::var("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR");
    let formulas = Path::new(&manifest).join("../../registry/official/formulas");
    println!("cargo::rerun-if-changed={}", formulas.display());

    let mut files = Vec::new();
    if let Ok(packages) = std::fs::read_dir(&formulas) {
        for package in packages.flatten() {
            if let Ok(entries) = std::fs::read_dir(package.path()) {
                for entry in entries.flatten() {
                    let path = entry.path();
                    if path.extension().is_some_and(|e| e == "toml") {
                        files.push(path.canonicalize().expect("a formula path"));
                    }
                }
            }
        }
    }
    files.sort();

    let mut code = String::from("pub static OFFICIAL: &[(&str, &str)] = &[\n");
    for file in &files {
        let name = file.file_name().expect("a file name").to_string_lossy();
        let _ = writeln!(
            code,
            "    ({name:?}, include_str!({:?})),",
            file.display().to_string()
        );
    }
    code.push_str("];\n");
    println!("cargo::rerun-if-env-changed=FERRO_CATALOG_VERSION");
    let version = std::env::var("FERRO_CATALOG_VERSION").unwrap_or_default();
    let version: u64 = match version.as_str() {
        "" => 0,
        version => version.parse().expect("FERRO_CATALOG_VERSION is a number"),
    };
    let _ = writeln!(
        code,
        "/// The number of the catalog embedded here; 0: not known, FERRO was not built by its CI.\n\
         pub const EMBEDDED_VERSION: u64 = {version};"
    );
    let out = std::env::var("OUT_DIR").expect("OUT_DIR");
    std::fs::write(Path::new(&out).join("official.rs"), code).expect("write official.rs");
}
