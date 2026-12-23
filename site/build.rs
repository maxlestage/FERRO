//! The catalog of the site comes from the official registry of FERRO itself
//! (`../registry/official/formulas`): what the site lists is what `ferro install`
//! installs, never a copy kept by hand.

use std::fmt::Write as _;
use std::path::Path;

fn main() {
    let formulas = Path::new(env!("CARGO_MANIFEST_DIR")).join("../registry/official/formulas");
    println!("cargo:rerun-if-changed={}", formulas.display());
    let mut files: Vec<_> = std::fs::read_dir(&formulas)
        .map(|dir| dir.flatten().map(|e| e.path()).collect())
        .unwrap_or_default();
    files.sort();
    let mut entries = Vec::new();
    // What the home page shows of a formula: that of Go, or, the day it is withdrawn, the
    // first one that does not name the site no page names (tests/site.rs).
    let mut example = formulas.join("go/go.toml");
    let mut withdrawn = Vec::new();
    for package in files {
        let mut tomls: Vec<_> = std::fs::read_dir(&package)
            .map(|dir| {
                dir.flatten()
                    .map(|e| e.path())
                    .filter(|p| p.extension().is_some_and(|e| e == "toml"))
                    .collect()
            })
            .unwrap_or_default();
        tomls.sort();
        if !example.is_file()
            && let Some(other) = tomls.iter().find(|file| {
                std::fs::read_to_string(file).is_ok_and(|text| !text.contains("github"))
            })
        {
            example.clone_from(other);
        }
        if tomls.is_empty() {
            let name = package.file_name().unwrap_or_default();
            withdrawn.push(name.to_string_lossy().into_owned());
        }
        for file in tomls {
            println!("cargo:rerun-if-changed={}", file.display());
            let text = std::fs::read_to_string(&file).expect("a formula");
            let formula: toml::Table = text.parse().expect("a formula in TOML");
            entries.push(entry(&formula));
        }
    }
    // For the texts that say how many there are (src/i18n.rs).
    println!("cargo:rustc-env=CATALOG_COUNT={}", entries.len());
    counts(Path::new(env!("CARGO_MANIFEST_DIR")));
    let mut out = String::from(
        "/// The official catalog, from `registry/official/formulas` at compile time.\n",
    );
    writeln!(out, "pub const CATALOG: [Package; {}] = [", entries.len()).unwrap();
    for entry in entries {
        out.push_str(&entry);
    }
    out.push_str("];\n");
    writeln!(
        out,
        "/// Packages that were withdrawn whole: the texts may still speak of them.\n\
         #[cfg(test)]\npub const WITHDRAWN: &[&str] = &{withdrawn:?};"
    )
    .unwrap();
    out.push_str(&shown(&example));
    let dest = Path::new(&std::env::var("OUT_DIR").expect("OUT_DIR")).join("catalog.rs");
    std::fs::write(dest, out).expect("the generated catalog");
}

/// How many commands and crates FERRO has, from its own sources.
fn counts(site: &Path) {
    let crates = site.join("../crates");
    let args = crates.join("ferro-cli/src/args.rs");
    for source in [&crates, &args] {
        println!("cargo:rerun-if-changed={}", source.display());
    }
    let has_manifest = |entry: &std::fs::DirEntry| entry.path().join("Cargo.toml").is_file();
    let number = std::fs::read_dir(&crates).expect("the crates").flatten();
    let number = number.filter(has_manifest).count();
    println!("cargo:rustc-env=CRATE_COUNT={number}");
    let args = std::fs::read_to_string(args).expect("the commands");
    let (_, commands) = args
        .split_once("pub enum Command {\n")
        .expect("its commands");
    let (commands, _) = commands.split_once("\n}\n").expect("their end");
    let is_command = |line: &&str| {
        let name = line.strip_prefix("    ").unwrap_or_default();
        name.starts_with(|c: char| c.is_ascii_uppercase())
    };
    // Those that the hook of the shell runs are not shown.
    let hidden = commands.matches("#[command(hide = true").count();
    let number = commands.lines().filter(is_command).count() - hidden;
    println!("cargo:rustc-env=COMMAND_COUNT={number}");
}

/// The formula the home page shows, line by line, with the binary of Linux x86_64 only.
fn shown(file: &Path) -> String {
    let text = std::fs::read_to_string(file).expect("the formula the home page shows");
    let mut sections: Vec<Vec<&str>> = vec![Vec::new()];
    for line in text.lines().map(str::trim).filter(|line| !line.is_empty()) {
        if line.starts_with('[') {
            sections.push(Vec::new());
        }
        sections.last_mut().expect("a section").push(line);
    }
    sections.retain(|lines| {
        let has = |line: &str| lines.contains(&line);
        !has("[[binary]]") || (has("os = \"linux\"") && has("arch = \"x86_64\""))
    });
    let mut out = String::from(
        "/// A formula of the official registry (one `[[binary]]` shown of four): `(key, value)`\n\
         /// lines, sections with an empty value.\n\
         pub const FORMULA: &[(&str, &str)] = &[\n",
    );
    for line in sections.concat() {
        let (key, value) = line.split_once(" = ").unwrap_or((line, ""));
        writeln!(out, "    ({key:?}, {value:?}),").unwrap();
    }
    out.push_str("];\n");
    out
}

fn string(table: &toml::Table, key: &str) -> String {
    table
        .get(key)
        .and_then(|v| v.as_str())
        .unwrap_or_default()
        .to_owned()
}

fn strings(value: Option<&toml::Value>) -> Vec<String> {
    value
        .and_then(|v| v.as_array())
        .map(|items| {
            items
                .iter()
                .filter_map(|i| i.as_str().map(str::to_owned))
                .collect()
        })
        .unwrap_or_default()
}

fn entry(formula: &toml::Table) -> String {
    let empty = toml::Table::new();
    let package = formula
        .get("package")
        .and_then(|p| p.as_table())
        .unwrap_or(&empty);
    let install = formula
        .get("install")
        .and_then(|p| p.as_table())
        .unwrap_or(&empty);
    let platform = formula
        .get("platform")
        .and_then(|p| p.as_table())
        .unwrap_or(&empty);
    let commands: Vec<String> = strings(install.get("bin"))
        .into_iter()
        .map(|bin| bin.rsplit('/').next().unwrap_or(&bin).to_owned())
        .collect();
    let binaries: Vec<(String, String)> = formula
        .get("binary")
        .and_then(|b| b.as_array())
        .map(|items| {
            items
                .iter()
                .filter_map(|b| b.as_table())
                .map(|b| (string(b, "os"), string(b, "arch")))
                .collect()
        })
        .unwrap_or_default();
    // The platforms where the package is built from source: no binary there.
    let mut built = Vec::new();
    for os in strings(platform.get("os")) {
        for arch in strings(platform.get("arch")) {
            if !binaries.contains(&(os.clone(), arch.clone())) {
                built.push(format!("{os} {arch}"));
            }
        }
    }
    let list = |items: &[String]| {
        items
            .iter()
            .map(|i| format!("{i:?}"))
            .collect::<Vec<_>>()
            .join(", ")
    };
    format!(
        "    Package {{ name: {:?}, version: {:?}, description: {:?}, license: {:?}, homepage: {:?}, categories: &[{}], commands: &[{}], built: &[{}] }},\n",
        string(package, "name"),
        string(package, "version"),
        string(package, "description"),
        string(package, "license"),
        string(package, "homepage"),
        list(&strings(package.get("categories"))),
        list(&commands),
        list(&built),
    )
}
