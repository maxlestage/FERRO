//! Embeds the official registry (`registry/official/formulas/`) in the binary: until
//! registries are synchronized over the network, a fresh FERRO already knows these
//! packages.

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
    let out = std::env::var("OUT_DIR").expect("OUT_DIR");
    std::fs::write(Path::new(&out).join("official.rs"), code).expect("write official.rs");
}
