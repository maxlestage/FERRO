//! `brew linkage`, in the lines of Homebrew.

use std::collections::{BTreeMap, BTreeSet};

use ferro_core::homebrew::linkage::Linkage;
use ferro_core::{Error, Ferro};
use serde_json::json;

use crate::args::BrewLinkage;
use crate::output::Output;

/// Whether `--test` found something.
pub fn run(ferro: &Ferro, options: &BrewLinkage, out: &Output) -> Result<bool, Error> {
    let all = ferro.brew_linkage(&options.packages)?;
    let mut fails = false;
    let mut told = false;
    for (package, linkage) in &all {
        let name = &package.keg.name;
        let failed = options.test && linkage.fails(options.strict);
        fails |= failed;
        let lines = match (options.test, options.reverse) {
            (true, _) => tested(linkage, options.strict),
            (false, true) => reversed(linkage),
            (false, false) => shown(linkage),
        };
        told |= !lines.is_empty();
        // Homebrew names those of which it has nothing to say too.
        if all.len() > 1 && (!lines.is_empty() || crate::brew::as_brew()) {
            out.line(&format!("==> Checking {name} linkage"));
        }
        for line in lines {
            out.line(&line);
        }
    }
    if out.json {
        let one = |(package, linkage): &(_, Linkage)| {
            let package: &ferro_core::homebrew::Installed = package;
            json!({
                "name": package.keg.name,
                "version": package.keg.version,
                "broken": linkage.is_broken(),
                "linkage": linkage,
            })
        };
        out.json(&all.iter().map(one).collect::<Vec<_>>());
    } else if options.test && !told && !crate::brew::as_brew() {
        let count = all.len();
        out.note(&format!(
            "{count} package(s) checked: every library their programs load is there."
        ));
    }
    Ok(fails)
}

fn list<T: ToString>(title: &str, items: impl IntoIterator<Item = T>, lines: &mut Vec<String>) {
    let items: Vec<String> = items
        .into_iter()
        .map(|i| format!("  {}", i.to_string()))
        .collect();
    if !items.is_empty() {
        lines.push(format!("{title}:"));
        lines.extend(items);
    }
}

/// `/opt/homebrew/opt/pcre2/lib/libpcre2-8.0.dylib (pcre2)`.
fn by_package(of: &BTreeMap<String, BTreeSet<String>>) -> impl Iterator<Item = String> {
    of.iter().flat_map(|(package, libraries)| {
        libraries
            .iter()
            .map(move |library| format!("{library} ({package})"))
    })
}

fn shown(of: &Linkage) -> Vec<String> {
    let mut lines = Vec::new();
    let undeclared = "Undeclared dependencies with linkage";
    list("System libraries", &of.system, &mut lines);
    list("Homebrew libraries", by_package(&of.homebrew), &mut lines);
    list(
        "Indirect dependencies with linkage",
        &of.indirect,
        &mut lines,
    );
    list("@rpath-referenced libraries", &of.by_rpath, &mut lines);
    list("Missing libraries", &of.missing, &mut lines);
    list("Broken dependencies", by_package(&of.broken), &mut lines);
    list(undeclared, &of.undeclared, &mut lines);
    list("Dependencies with no linkage", &of.unused, &mut lines);
    list("Unwanted system libraries", &of.unwanted, &mut lines);
    strict(of, &mut lines);
    lines
}

fn tested(of: &Linkage, strictly: bool) -> Vec<String> {
    let mut lines = Vec::new();
    let undeclared = "Undeclared dependencies with linkage";
    list("Missing libraries", &of.missing, &mut lines);
    list("Broken dependencies", by_package(&of.broken), &mut lines);
    list("Unwanted system libraries", &of.unwanted, &mut lines);
    list("Conflicting libraries", &of.conflicting, &mut lines);
    list(
        "Indirect dependencies with linkage",
        &of.indirect,
        &mut lines,
    );
    list(undeclared, &of.undeclared, &mut lines);
    if strictly {
        strict(of, &mut lines);
    }
    lines
}

fn strict(of: &Linkage, lines: &mut Vec<String>) {
    let files = of.without_directories.iter().map(|file| file.display());
    list("Files with missing rpath", files, lines);
    let title = "@executable_path references in libraries";
    list(title, &of.beside_program, lines);
}

/// Each library, then what loads it.
fn reversed(of: &Linkage) -> Vec<String> {
    let mut lines = Vec::new();
    for (library, files) in &of.used_by {
        if !lines.is_empty() {
            lines.push(String::new());
        }
        lines.push(library.clone());
        lines.extend(files.iter().map(|file| format!("  {}", file.display())));
    }
    lines
}
