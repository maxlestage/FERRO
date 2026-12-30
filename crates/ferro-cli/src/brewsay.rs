//! What `brew` prints that other programs read line by line: what an installation does or would
//! do, `brew cleanup`, `brew config`.

use std::collections::HashSet;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};

use ferro_core::homebrew::plan::{Mode, Plan};
use ferro_core::{Check, Error, Ferro, Newcomer, News, Status};
use serde_json::{Value, json};

use crate::brew::as_brew;
use crate::output::Output;

/// A line of a list: the name, the version that is here if any, and the one that comes.
pub type Row<'a> = (&'a str, Option<&'a str>, &'a str);

pub fn rows(plan: &Plan, on_request: bool) -> Vec<Row<'_>> {
    let steps = plan.steps.iter().filter(|s| s.on_request == on_request);
    steps
        .map(|s| (&*s.formula.name, s.replaces.as_deref(), &*s.formula.version))
        .collect()
}

pub fn counted(count: usize, one: &str, many: &str) -> String {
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
            let words = ferro_core::homebrew::settings::shell_words(value);
            let words = serde_json::json!(words).to_string();
            words.replace("\",\"", "\", \"")
        } else {
            value.to_owned()
        };
        out.line(&format!("{name}: {value}"));
    }
    out.line("");
}

/// A size, as Homebrew writes it: `12.3MB`, `4KB`.
pub fn size(bytes: u64) -> String {
    let mut size = bytes as f64;
    let mut unit = "B";
    for next in ["KB", "MB", "GB"] {
        if (size * 10.0).round() / 10.0 < 1000.0 {
            break;
        }
        size /= 1000.0;
        unit = next;
    }
    let size = format!("{size:.1}");
    format!("{}{unit}", size.strip_suffix(".0").unwrap_or(&size))
}

/// A count, as Homebrew writes it: `1,749`.
pub fn grouped(count: u64) -> String {
    let digits = count.to_string();
    let mut said = String::new();
    for (at, digit) in digits.chars().enumerate() {
        if at > 0 && (digits.len() - at).is_multiple_of(3) {
            said.push(',');
        }
        said.push(digit);
    }
    said
}

/// `a`, `a and b`, `a, b and c`.
fn sentence(names: &[&str]) -> String {
    match names {
        [before @ .., last] if !before.is_empty() => {
            format!("{} and {last}", before.join(", "))
        }
        names => names.concat(),
    }
}

/// What begins an installation, once it is known what comes.
pub fn fetching(names: &[&str], out: &Output) {
    if !names.is_empty() {
        out.note(&format!("==> Fetching downloads for: {}", sentence(names)));
    }
}

/// How many are shown to those who did not call `brew`: after months, there are hundreds.
const MOST_NEW: usize = 20;

/// What `brew update` brought that was not there: not what is installed, and the applications
/// only to those who have some.
pub fn news(ferro: &Ferro, news: &News, out: &Output) -> Result<(), Error> {
    let kegs: Vec<String> = ferro.brew_list()?.into_iter().map(|p| p.keg.name).collect();
    let casks: Vec<String> = ferro.cask_list()?.into_iter().map(|c| c.token).collect();
    for (title, new, installed) in [
        ("New Formulae", &news.formulae, &kegs),
        ("New Casks", &news.casks, &casks),
    ] {
        if new.is_empty() || (title == "New Casks" && installed.is_empty()) {
            continue;
        }
        let most = if as_brew() { usize::MAX } else { MOST_NEW };
        for line in newcomers(title, new, installed, most) {
            out.note(&line);
        }
    }
    Ok(())
}

fn newcomers(title: &str, new: &[Newcomer], installed: &[String], most: usize) -> Vec<String> {
    let new = new.iter().filter(|one| !installed.contains(&one.name));
    let mut lines: Vec<String> = new
        .map(|one| match one.description.is_empty() {
            true => one.name.clone(),
            false => format!("{}: {}", one.name, one.description),
        })
        .collect();
    if lines.is_empty() {
        return lines;
    }
    if lines.len() > most {
        let more = lines.len() - most;
        lines.truncate(most);
        lines.push(format!("… and {more} more, which `--json` lists"));
    }
    lines.insert(0, format!("==> {title}"));
    lines
}

/// What `brew update` says at its end of what is installed.
pub fn behind(mut packages: Vec<String>, mut casks: Vec<String>) -> Vec<String> {
    packages.sort_unstable();
    casks.sort_unstable();
    let (mut lines, mut said) = (Vec::new(), Vec::new());
    for (title, names, one, many) in [
        ("Outdated Formulae", &packages, "formula", "formulae"),
        ("Outdated Casks", &casks, "cask", "casks"),
    ] {
        if names.is_empty() {
            continue;
        }
        lines.push(format!("==> {title}"));
        lines.extend(names.iter().cloned());
        let what = if names.len() == 1 { one } else { many };
        said.push(format!("{} outdated {what}", names.len()));
    }
    if said.is_empty() {
        return lines;
    }
    let them = match packages.len() + casks.len() {
        1 => "it",
        _ => "them",
    };
    lines.push(format!(
        "\nYou have {} installed.\nYou can upgrade {them} with brew upgrade\nor list {them} \
         with brew outdated.",
        said.join(" and ")
    ));
    lines
}

/// What others need is not removed, and by whom.
pub fn needed(what: &str, named: &[String], needed_by: &[String]) -> String {
    let mut by: Vec<&str> = needed_by.iter().map(String::as_str).collect();
    by.sort_unstable();
    by.dedup();
    let are = if by.len() == 1 { "is" } else { "are" };
    format!(
        "Refusing to uninstall {what}\nbecause it is required by {}, which {are} currently \
         installed.\nYou can override this and force removal with:\n  brew uninstall \
         --ignore-dependencies {}",
        sentence(&by),
        named.join(" ")
    )
}

/// The packages that nothing needs any more.
pub fn autoremove(names: &[String], dry_run: bool, out: &Output) {
    if names.is_empty() {
        return;
    }
    let verb = if dry_run {
        "Would autoremove"
    } else {
        "Autoremoving"
    };
    let what = if names.len() == 1 {
        "formula"
    } else {
        "formulae"
    };
    out.line(&format!("==> {verb} {} unneeded {what}:", names.len()));
    for name in names {
        out.line(name);
    }
}

/// The files under a directory, and their bytes, as Homebrew counts them: the directories
/// have some too, and a file under two names takes its place once.
pub fn weight(directory: &Path) -> (u64, u64) {
    fn add(path: &Path, seen: &mut HashSet<(u64, u64)>, found: &mut (u64, u64)) {
        let Ok(meta) = path.symlink_metadata() else {
            return;
        };
        if meta.is_dir() || meta.is_symlink() && path.is_dir() {
            found.1 += meta.len();
        } else {
            found.0 += u64::from(!path.ends_with(".DS_Store"));
            found.1 += match seen.insert((meta.dev(), meta.ino())) {
                true => meta.len(),
                false => 0,
            };
        }
        if meta.is_dir() {
            for entry in std::fs::read_dir(path).into_iter().flatten().flatten() {
                add(&entry.path(), seen, found);
            }
        }
    }
    let mut found = (0, 0);
    add(directory, &mut HashSet::new(), &mut found);
    found
}

/// What each of these takes, as `brew info --sizes` shows it.
pub fn sizes(title: &str, all: &[(String, u64)], out: &Output) {
    if all.is_empty() {
        return;
    }
    let total = ("Total".to_owned(), all.iter().map(|(_, bytes)| bytes).sum());
    let rows = || all.iter().chain([&total]);
    let name = rows().map(|(name, _)| name.chars().count()).max();
    let room = rows().map(|(_, bytes)| size(*bytes).len()).max();
    let (name, room) = (name.unwrap_or(0), room.unwrap_or(0));
    out.line(&format!("==> {title}"));
    for (one, bytes) in rows() {
        out.line(&format!("{one:<name$} {:>room$}", size(*bytes)));
    }
}

/// The versions `brew cleanup` takes away, with their files and their bytes.
pub fn cleanup(kegs: &[(PathBuf, u64, u64)], dry_run: bool, out: &Output) {
    for (path, files, bytes) in kegs {
        let path = path.display();
        let files = match *files {
            0 | 1 => String::new(),
            files => format!("{} files, ", grouped(files)),
        };
        let size = size(*bytes);
        out.line(&match dry_run {
            true => format!("Would remove: {path} ({files}{size})"),
            false => format!("Removing: {path}... ({files}{size})"),
        });
    }
    let all: u64 = kegs.iter().map(|(.., bytes)| bytes).sum();
    if all > 0 {
        let verb = if dry_run { "would free" } else { "has freed" };
        out.line(&format!(
            "==> This operation {verb} approximately {} of disk space.",
            size(all)
        ));
    }
}

/// The links that led nowhere, as Homebrew says it.
pub fn pruned(ferro: &Ferro, pruned: &[PathBuf], dry_run: bool, out: &Output) -> Result<(), Error> {
    if pruned.is_empty() {
        return Ok(());
    }
    if dry_run {
        for path in pruned {
            let what = match path.is_symlink() {
                true => "broken link",
                false => "empty directory",
            };
            out.line(&format!("Would remove ({what}): {}", path.display()));
        }
        return Ok(());
    }
    let prefix = ferro.brew_place()?.prefix;
    let paths = counted(pruned.len(), "link or directory", "links and directories");
    out.line(&format!("Pruned {paths} from {}", prefix.root().display()));
    Ok(())
}

/// `brew doctor --json`: what there is to look at, in the form of Homebrew.
pub fn findings(checks: &[Check]) -> Value {
    let to_see = checks.iter().filter(|check| check.status != Status::Ok);
    let findings = to_see.map(|check| {
        let remediation = check.fix.as_deref().map(|fix| {
            // What is between ` in it, when it is a command.
            let commands = fix.split('`').skip(1).step_by(2);
            let commands = commands.filter(|c| c.starts_with("ferro ") || c.starts_with("brew "));
            json!({ "commands": commands.collect::<Vec<_>>(), "text": fix })
        });
        json!({
            "text": format!("{}: {}", check.name, check.detail),
            "tier": 1,
            "affects": [],
            "links": [],
            "remediation": remediation,
        })
    });
    json!({ "tier": 1, "findings": findings.collect::<Vec<_>>() })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sizes_and_lists_are_written_as_homebrew_does() {
        let sizes = [0, 999, 1000, 12_340_000, 999_960, 3_000_000_000];
        assert_eq!(
            sizes.map(size),
            ["0B", "999B", "1KB", "12.3MB", "1MB", "3GB"]
        );
        let counts = [0, 999, 1000, 1_234_567].map(grouped);
        assert_eq!(counts, ["0", "999", "1,000", "1,234,567"]);
        assert_eq!(sentence(&["a"]), "a");
        assert_eq!(sentence(&["a", "b"]), "a and b");
        assert_eq!(sentence(&["a", "b", "c"]), "a, b and c");
    }

    #[test]
    fn a_file_under_two_names_is_weighed_once() {
        let dir = ferro_testkit::TempDir::new("weight");
        let (one, sub) = (dir.path().join("one"), dir.path().join("sub"));
        std::fs::create_dir(&sub).unwrap();
        let empty = weight(dir.path());
        std::fs::write(&one, "12345").unwrap();
        std::fs::hard_link(&one, sub.join("two")).unwrap();
        std::fs::write(sub.join(".DS_Store"), "").unwrap();
        let (files, bytes) = weight(dir.path());
        assert_eq!((empty.0, files), (0, 2));
        // The room of a directory is not the same on every system.
        assert!(bytes >= 5 && (cfg!(target_os = "macos") || bytes == empty.1 + 5));
    }

    #[test]
    fn what_is_new_is_listed_but_what_is_installed() {
        let one = |name: &str, description: &str| Newcomer {
            name: name.into(),
            description: description.into(),
        };
        let new = [one("a", "The first"), one("b", ""), one("c", "The last")];
        let here = ["a".to_owned()];
        assert_eq!(
            newcomers("New Formulae", &new, &here, 2),
            ["==> New Formulae", "b", "c: The last"]
        );
        assert_eq!(
            newcomers("New Formulae", &new, &[], 2)[1..],
            ["a: The first", "b", "… and 1 more, which `--json` lists"]
        );
        assert!(newcomers("New Casks", &new[..1], &here, 2).is_empty());
    }

    #[test]
    fn what_is_behind_ends_an_update() {
        let names = |names: &[&str]| names.iter().map(|&n| n.to_owned()).collect();
        assert!(behind(names(&[]), names(&[])).is_empty());
        assert_eq!(
            behind(names(&["b", "a"]), names(&["c"])),
            [
                "==> Outdated Formulae",
                "a",
                "b",
                "==> Outdated Casks",
                "c",
                "\nYou have 2 outdated formulae and 1 outdated cask installed.\nYou can upgrade \
                 them with brew upgrade\nor list them with brew outdated.",
            ]
        );
        let one = behind(names(&["a"]), names(&[])).pop().unwrap();
        assert!(one.contains("1 outdated formula installed.\nYou can upgrade it with"));
    }
}
