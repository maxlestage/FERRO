//! `pyenv-sync`, `nodenv-sync`, `rbenv-sync`: the versions Homebrew installed, among those of
//! these tools, as links that Homebrew would make too.

use std::cmp::Ordering;
use std::path::{Path, PathBuf};

use ferro_core::homebrew::version::compare;
use ferro_core::{Error, Ferro};
use serde_json::json;

use crate::output::Output;

/// One of these tools.
pub struct Tool {
    /// The package that has its versions, `<package>@…` too.
    package: &'static str,
    /// The variable that says where it is, and where it is otherwise.
    root: &'static str,
    home: &'static str,
    /// The older versions of what number are answered by a newer one.
    minors: bool,
    /// The commands whose name has the version, and that it looks for without.
    commands: &'static [&'static str],
}

pub const PYENV: Tool = Tool {
    package: "python",
    root: "PYENV_ROOT",
    home: ".pyenv",
    minors: false,
    commands: &["python3", "pip3", "idle3", "pydoc3"],
};

pub const NODENV: Tool = Tool {
    package: "node",
    root: "NODENV_ROOT",
    home: ".nodenv",
    minors: true,
    commands: &[],
};

pub const RBENV: Tool = Tool {
    package: "ruby",
    root: "RBENV_ROOT",
    home: ".rbenv",
    minors: false,
    commands: &[],
};

fn failed(action: &'static str, path: &Path) -> impl FnOnce(std::io::Error) -> Error {
    let path = path.display().to_string();
    move |source| Error::Io {
        action,
        path,
        source,
    }
}

/// `3.13.1_2`: 3, 13 and 1.
fn numbers(version: &str) -> Option<[u32; 3]> {
    let version = version.split('_').next()?;
    let mut parts = version.split('.').map(|part| part.parse().ok());
    let mut next = || parts.next().unwrap_or(Some(0));
    Some([next()?, next()?, next()?])
}

/// The versions that `installed` answers for: itself, last, and the older ones.
fn answers(installed: [u32; 3], minors: bool, strict: bool) -> Vec<[u32; 3]> {
    let [major, minor, patch] = installed;
    if strict {
        return vec![installed];
    }
    let first = if minors { 0 } else { minor };
    (first..=minor)
        .flat_map(|minor| (0..=patch).map(move |patch| [major, minor, patch]))
        .collect()
}

pub fn sync(ferro: &Ferro, tool: &Tool, out: &Output) -> Result<(), Error> {
    let settings = ferro.brew_settings();
    let strict = settings.is_true("ENV_SYNC_STRICT");
    let root = std::env::var_os(tool.root).filter(|root| !root.is_empty());
    let home = || PathBuf::from(std::env::var_os("HOME").unwrap_or_default()).join(tool.home);
    let versions = root.map_or_else(home, PathBuf::from).join("versions");
    std::fs::create_dir_all(&versions).map_err(failed("create", &versions))?;

    let prefix = ferro.brew_place()?.prefix;
    let mut kegs = Vec::new();
    for package in ferro.brew_list()? {
        let name = &package.keg.name;
        let of_it = name.strip_prefix(tool.package);
        if !of_it.is_some_and(|rest| rest.is_empty() || rest.starts_with('@')) {
            continue;
        }
        let all = package.others.iter().map(String::as_str);
        for version in all.chain([package.keg.version.as_str()]) {
            if let Some(numbers) = numbers(version) {
                kegs.push((version.to_owned(), numbers, prefix.keg(name, version).path));
            }
        }
    }
    kegs.sort_by(|a, b| match compare(&a.0, &b.0) {
        Ordering::Equal => a.2.cmp(&b.2),
        other => other,
    });
    // The newest answers for the older ones, but for those that are there themselves.
    let mut wanted = std::collections::BTreeMap::new();
    for (_, numbers, keg) in &kegs {
        for answered in answers(*numbers, tool.minors, strict) {
            wanted.insert(answered, keg);
        }
    }
    for (_, numbers, keg) in &kegs {
        wanted.insert(*numbers, keg);
    }
    let link = |to: &Path, at: &Path| -> Result<bool, Error> {
        match at.symlink_metadata() {
            // Put there by the tool itself, or by its user.
            Ok(there) if !there.is_symlink() => return Ok(false),
            Ok(_) => std::fs::remove_file(at).map_err(failed("remove", at))?,
            Err(_) => {}
        }
        std::os::unix::fs::symlink(to, at).map_err(failed("write", at))?;
        Ok(true)
    };
    let mut linked = Vec::new();
    for ([major, minor, patch], keg) in &wanted {
        let version = format!("{major}.{minor}.{patch}");
        if link(keg, &versions.join(&version))? {
            linked.push(version);
        }
    }
    for (_, [_, minor, _], keg) in &kegs {
        for command in tool.commands {
            let [short, full] = [command.to_string(), format!("{command}.{minor}")]
                .map(|name| keg.join("bin").join(name));
            if full.exists() && !short.exists() {
                link(&full, &short)?;
            }
        }
    }
    // Those that led to a version that is gone.
    let cellar = prefix.cellar();
    for entry in std::fs::read_dir(&versions).into_iter().flatten().flatten() {
        let path = entry.path();
        let to = std::fs::read_link(&path);
        if to.is_ok_and(|to| to.starts_with(cellar) && !to.exists()) {
            std::fs::remove_file(&path).map_err(failed("remove", &path))?;
        }
    }
    out.json_only(&json!({ "versions": linked, "directory": versions }));
    match kegs.as_slice() {
        [] => out.hint(&format!("No version of {} is installed.", tool.package)),
        _ => out.line(&format!(
            "{} finds {} in {}",
            tool.home.trim_start_matches('.'),
            kegs.iter()
                .map(|keg| keg.0.as_str())
                .collect::<Vec<_>>()
                .join(", "),
            versions.display()
        )),
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_version_answers_for_the_older_ones() {
        assert_eq!(numbers("3.13.1_2"), Some([3, 13, 1]));
        assert_eq!(numbers("24"), Some([24, 0, 0]));
        assert_eq!(numbers("HEAD-abc"), None);
        assert_eq!(
            answers([3, 13, 2], false, false),
            [[3, 13, 0], [3, 13, 1], [3, 13, 2]]
        );
        assert_eq!(
            answers([2, 1, 1], true, false),
            [[2, 0, 0], [2, 0, 1], [2, 1, 0], [2, 1, 1]]
        );
        assert_eq!(answers([2, 1, 1], true, true), [[2, 1, 1]]);
    }
}
