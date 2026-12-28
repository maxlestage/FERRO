//! What `brew` prints that other programs read line by line: what `--dry-run` would do, and
//! `brew config`.

use ferro_core::Ferro;
use ferro_core::homebrew::plan::{Mode, Plan};

use crate::output::Output;

/// A line of a list: the name, the version that is here if any, and the one that comes.
pub type Row<'a> = (&'a str, Option<&'a str>, &'a str);

pub fn rows(plan: &Plan, on_request: bool) -> Vec<Row<'_>> {
    let steps = plan.steps.iter().filter(|s| s.on_request == on_request);
    steps
        .map(|s| (&*s.formula.name, s.replaces.as_deref(), &*s.formula.version))
        .collect()
}

fn counted(count: usize, one: &str, many: &str) -> String {
    format!("{count} {}", if count == 1 { one } else { many })
}

fn list(rows: &[Row], out: &Output) {
    let name = rows.iter().map(|(name, ..)| name.len()).max().unwrap_or(0);
    let old = rows.iter().map(|(_, old, new)| old.unwrap_or(new).len());
    let old = old.max().unwrap_or(0);
    let gap = if rows.len() == 1 { " " } else { "  " };
    for (one, before, new) in rows {
        let versions = match before {
            Some(before) => format!("{before:<old$} -> {new}"),
            None => (*new).to_owned(),
        };
        out.line(&format!("{one:<name$}{gap}{versions}"));
    }
}

/// What would be done to those that were asked for, `one` or `many` in words, in the lines of
/// `brew … --dry-run`.
pub fn would(mode: Mode, (one, many): (&str, &str), rows: &[Row], out: &Output) {
    let (newer, new): (Vec<Row>, Vec<Row>) = rows.iter().partition(|(_, old, new)| {
        let changes = old.is_some_and(|old| old != *new);
        mode != Mode::Reinstall && changes
    });
    let verb = match mode {
        Mode::Reinstall => "reinstall",
        Mode::Install | Mode::Upgrade => "install",
    };
    if !new.is_empty() {
        let what = counted(new.len(), one, many);
        out.line(&format!("==> Would {verb} {what}:"));
        list(&new, out);
    }
    if !newer.is_empty() {
        let what = match mode {
            Mode::Upgrade => counted(newer.len(), "outdated package", "outdated packages"),
            Mode::Install | Mode::Reinstall => counted(newer.len(), one, many),
        };
        out.line(&format!("==> Would upgrade {what}:"));
        list(&newer, out);
    }
}

/// What would come, or change, because of the others.
pub fn would_for_others(asked: &[Row], rows: &[Row], out: &Output) {
    let of = match asked {
        [(name, ..)] => format!(" for {name}"),
        _ => String::new(),
    };
    let (newer, new): (Vec<Row>, Vec<Row>) = rows.iter().partition(|(_, old, _)| old.is_some());
    for (verb, rows) in [("install", new), ("upgrade", newer)] {
        if !rows.is_empty() {
            let what = counted(rows.len(), "dependency", "dependencies");
            out.line(&format!("==> Would {verb} {what}{of}:"));
            list(&rows, out);
        }
    }
}

/// The lines of `brew config` that are about what FERRO follows.
pub fn config(ferro: &Ferro, out: &Output) {
    if let Ok(Some(index)) = ferro.brew_known() {
        out.line(&format!("HOMEBREW_VERSION: {}", index.homebrew_version()));
    }
    if let Ok(place) = ferro.brew_place() {
        out.line(&format!(
            "HOMEBREW_PREFIX: {}",
            place.prefix.root().display()
        ));
    }
    let told = ferro.brew_settings().all();
    for (name, value, _) in told.filter(|(name, ..)| Ferro::brew_follows(name)) {
        let value = if value.contains('@') || name.ends_with("_TOKEN") {
            "set".to_owned()
        } else if name == "HOMEBREW_CASK_OPTS" {
            // The words of it, as Ruby writes a list.
            let words: Vec<&str> = value.split_whitespace().collect();
            let words = serde_json::json!(words).to_string();
            words.replace("\",\"", "\", \"")
        } else {
            value.to_owned()
        };
        out.line(&format!("{name}: {value}"));
    }
    out.line("");
}
