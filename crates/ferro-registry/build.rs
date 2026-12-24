//! Embeds the official registry (`registry/official/formulas/`) in the binary: until
//! registries are synchronized over the network, a fresh FERRO already knows these
//! packages, those that were withdrawn, and what their projects say
//! (`formulas/projects.health`, once it is there). With it, the number of this catalog,
//! when the CI builds FERRO (`FERRO_CATALOG_VERSION`): it tells which one is newer, this one
//! or one downloaded.

use std::fmt::Write;
use std::path::Path;

fn main() {
    let manifest = std::env::var("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR");
    let formulas = Path::new(&manifest).join("../../registry/official/formulas");
    println!("cargo::rerun-if-changed={}", formulas.display());

    let mut files = Vec::new();
    let mut withdrawn = Vec::new();
    if let Ok(packages) = std::fs::read_dir(&formulas) {
        for package in packages.flatten() {
            if let Ok(entries) = std::fs::read_dir(package.path()) {
                for entry in entries.flatten() {
                    let path = entry.path();
                    let list = match path.extension().and_then(|e| e.to_str()) {
                        Some("toml") => &mut files,
                        Some("withdrawn") => &mut withdrawn,
                        _ => continue,
                    };
                    list.push(path.canonicalize().expect("a formula path"));
                }
            }
        }
    }
    let mut code = String::new();
    for (name, mut files) in [("OFFICIAL", files), ("OFFICIAL_WITHDRAWN", withdrawn)] {
        files.sort();
        let _ = writeln!(code, "pub static {name}: &[(&str, &str)] = &[");
        for file in &files {
            let name = file.file_name().expect("a file name").to_string_lossy();
            let _ = writeln!(
                code,
                "    ({name:?}, include_str!({:?})),",
                file.display().to_string()
            );
        }
        code.push_str("];\n");
    }
    let projects = formulas.join("projects.health");
    let projects = match projects.is_file() {
        true => {
            let path = projects.canonicalize().expect("its path");
            format!("include_str!({:?})", path.display().to_string())
        }
        false => "\"\"".to_owned(),
    };
    let _ = writeln!(
        code,
        "/// What the official registry says of the projects of its packages; empty: nothing.\n\
         pub static OFFICIAL_PROJECTS: &str = {projects};"
    );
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
