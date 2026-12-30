//! `ferro.toml`: found from a directory upward, read, and changed one line at a time.

use std::collections::BTreeMap;
use std::fmt;
use std::fs;
use std::path::{Path, PathBuf};

use ferro_model::{NameError, PackageName, VersionSpec, parse_version};

use crate::ProjectError;

/// The file that names the versions a directory uses.
pub const PROJECT_FILE: &str = "ferro.toml";

/// The version a directory asks of a package: `latest` (the newest installed), or
/// `1`, `1.26`, `1.26.3` (the newest installed of those).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Want {
    Latest,
    Version(VersionSpec),
}

impl Want {
    pub fn parse(text: &str) -> Result<Want, NameError> {
        match text.trim() {
            "latest" | "*" => Ok(Want::Latest),
            version => Ok(Want::Version(VersionSpec::parse(version)?)),
        }
    }

    /// Whether the version `version` answers it.
    pub fn accepts(&self, version: &str) -> bool {
        match self {
            Want::Latest => true,
            Want::Version(spec) => parse_version(version).is_ok_and(|v| spec.matches(&v)),
        }
    }

    /// The newest of `versions` that answers it.
    pub fn best<'a>(&self, versions: impl IntoIterator<Item = &'a str>) -> Option<&'a str> {
        versions
            .into_iter()
            .filter(|version| self.accepts(version))
            .max_by_key(|version| parse_version(version).ok())
    }
}

impl fmt::Display for Want {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Want::Latest => f.write_str("latest"),
            Want::Version(spec) => write!(f, "{spec}"),
        }
    }
}

/// A package a directory uses: the version asked, and the file that asks it.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Tool {
    pub name: String,
    pub want: Want,
    pub file: PathBuf,
}

fn io(action: &'static str, path: &Path) -> impl FnOnce(std::io::Error) -> ProjectError {
    let path = path.display().to_string();
    move |source| ProjectError::Io {
        action,
        path,
        source,
    }
}

/// The `[tools]` of one file, by name.
fn read(file: &Path) -> Result<BTreeMap<String, Want>, ProjectError> {
    let text = fs::read_to_string(file).map_err(io("read", file))?;
    parse(&text, file)
}

fn parse(text: &str, file: &Path) -> Result<BTreeMap<String, Want>, ProjectError> {
    let name_of = || file.display().to_string();
    let document: toml::Table = text.parse().map_err(|e: toml::de::Error| {
        let problem = e.message().to_owned();
        ProjectError::Syntax {
            file: name_of(),
            problem,
        }
    })?;
    let mut tools = BTreeMap::new();
    let Some(table) = document.get("tools") else {
        return Ok(tools);
    };
    let table = table
        .as_table()
        .ok_or_else(|| ProjectError::NotATable { file: name_of() })?;
    for (name, value) in table {
        let version = value.as_str().ok_or_else(|| ProjectError::NotAString {
            file: name_of(),
            name: name.clone(),
        })?;
        let tool = |problem| ProjectError::Tool {
            file: name_of(),
            name: name.clone(),
            problem,
        };
        PackageName::new(name).map_err(tool)?;
        tools.insert(name.clone(), Want::parse(version).map_err(tool)?);
    }
    Ok(tools)
}

/// The `ferro.toml` files that apply in `directory`: its own, then those of the
/// directories above, the nearest first.
fn files(directory: &Path) -> impl Iterator<Item = PathBuf> + '_ {
    directory
        .ancestors()
        .map(|dir| dir.join(PROJECT_FILE))
        .filter(|file| file.is_file())
}

/// The packages `directory` uses, by name: those of its `ferro.toml` and of the ones
/// above it. Where two files name the same package, the nearest decides.
pub fn tools(directory: &Path) -> Result<Vec<Tool>, ProjectError> {
    let mut found: BTreeMap<String, Tool> = BTreeMap::new();
    for file in files(directory) {
        for (name, want) in read(&file)? {
            found.entry(name.clone()).or_insert_with(|| Tool {
                name,
                want,
                file: file.clone(),
            });
        }
    }
    Ok(found.into_values().collect())
}

/// The nearest `ferro.toml`, from `directory` upward, that names `name`.
pub fn nearest_with(directory: &Path, name: &str) -> Result<Option<PathBuf>, ProjectError> {
    for file in files(directory) {
        if read(&file)?.contains_key(name) {
            return Ok(Some(file));
        }
    }
    Ok(None)
}

/// Writes `name = "want"` in the `[tools]` of `file`, which is created if it does
/// not exist. Nothing else of the file changes.
pub fn set(file: &Path, name: &str, want: &Want) -> Result<(), ProjectError> {
    PackageName::new(name).map_err(|problem| ProjectError::Tool {
        file: file.display().to_string(),
        name: name.to_owned(),
        problem,
    })?;
    let text = match fs::read_to_string(file) {
        Ok(text) => text,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => String::new(),
        Err(error) => return Err(io("read", file)(error)),
    };
    // What is there must be readable before it is added to.
    parse(&text, file)?;
    let (edited, _) = edit(&text, name, Some(&want.to_string()));
    write(file, &edited, name, Some(want))
}

/// Takes `name` out of the `[tools]` of `file`. Returns whether it was there.
pub fn unset(file: &Path, name: &str) -> Result<bool, ProjectError> {
    let text = fs::read_to_string(file).map_err(io("read", file))?;
    if !parse(&text, file)?.contains_key(name) {
        return Ok(false);
    }
    let (edited, _) = edit(&text, name, None);
    write(file, &edited, name, None)?;
    Ok(true)
}

/// Writes the edited text, once it reads back as what was meant.
fn write(file: &Path, text: &str, name: &str, want: Option<&Want>) -> Result<(), ProjectError> {
    let cannot = || ProjectError::CannotEdit {
        file: file.display().to_string(),
    };
    let tools = parse(text, file).map_err(|_| cannot())?;
    if tools.get(name) != want {
        return Err(cannot());
    }
    // A link stays one: what it leads to is changed.
    let real = fs::canonicalize(file).unwrap_or_else(|_| file.to_path_buf());
    ferro_platform::replace_flushed(&real, text).map_err(io("write", file))
}

/// A key as TOML takes it bare, or quoted (`"python3.13"`).
fn key(name: &str) -> String {
    let bare = name
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_'));
    if bare {
        name.to_owned()
    } else {
        format!("\"{name}\"")
    }
}

/// The text with the line of `name` in `[tools]` replaced by `value`, added, or
/// (`None`) removed; and whether the line was there.
fn edit(text: &str, name: &str, value: Option<&str>) -> (String, bool) {
    // Those of Windows stay as they are.
    let end = match text.lines().next() {
        Some(first) if text[first.len()..].starts_with("\r\n") => "\r\n",
        _ => "\n",
    };
    let mut lines: Vec<String> = text.lines().map(str::to_owned).collect();
    let line = value.map(|value| format!("{} = \"{value}\"", key(name)));
    let mut in_tools = false;
    // Where a new line goes: after the last line of `[tools]` that says something.
    let mut end_of_tools = None;
    let mut at = None;
    for (index, raw) in lines.iter().enumerate() {
        let trimmed = raw.trim();
        if trimmed.starts_with('[') {
            let header: String = trimmed
                .split(']')
                .next()
                .unwrap_or("")
                .chars()
                .filter(|c| !c.is_whitespace())
                .collect();
            in_tools = header == "[tools";
            if in_tools {
                end_of_tools = Some(index);
            }
            continue;
        }
        if !in_tools || trimmed.is_empty() {
            continue;
        }
        end_of_tools = Some(index);
        if trimmed.starts_with('#') {
            continue;
        }
        let Some((found, _)) = trimmed.split_once('=') else {
            continue;
        };
        if found.trim().trim_matches(['"', '\'']) == name {
            at = Some(index);
        }
    }
    match (at, line) {
        (Some(index), Some(line)) => {
            let edited = value.and_then(|value| in_place(&lines[index], value));
            lines[index] = edited.unwrap_or(line);
        }
        (Some(index), None) => {
            lines.remove(index);
        }
        (None, Some(line)) => match end_of_tools {
            Some(index) => lines.insert(index + 1, line),
            None => {
                if lines.last().is_some_and(|last| !last.trim().is_empty()) {
                    lines.push(String::new());
                }
                lines.push("[tools]".to_owned());
                lines.push(line);
            }
        },
        (None, None) => {}
    }
    let mut edited = lines.join(end);
    if !edited.is_empty() {
        edited.push_str(end);
    }
    (edited, at.is_some())
}

/// The line `key = "old" # why`, with `value` in the place of the old one.
fn in_place(line: &str, value: &str) -> Option<String> {
    let (before, after) = line.split_once('=')?;
    let old = after.trim_start();
    let quote = old.chars().next().filter(|c| matches!(c, '"' | '\''))?;
    let (_, rest) = old[1..].split_once(quote)?;
    let space = &after[..after.len() - old.len()];
    let is_a_comment = rest.trim().is_empty() || rest.trim_start().starts_with('#');
    is_a_comment.then(|| format!("{before}={space}\"{value}\"{rest}"))
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use ferro_testkit::TempDir;

    use super::*;

    fn want(text: &str) -> Want {
        Want::parse(text).unwrap()
    }

    #[test]
    fn a_version_asked_is_latest_or_a_prefix() {
        assert_eq!(want("latest"), Want::Latest);
        assert_eq!(want("1.26").to_string(), "1.26");
        assert!(Want::parse("newest").is_err() && Want::parse("1.2.3.4.5").is_err());
        assert_eq!(
            want("25.0.5.1+2").best(["25.0.5+8", "25.0.5.1+2"]),
            Some("25.0.5.1+2")
        );
        assert!(want("1.26").accepts("1.26.3") && !want("1.26").accepts("1.27.0"));
        assert!(want("1").accepts("1.27.0") && want("latest").accepts("0.1.0"));
        // The newest that answers, not the first.
        let installed = ["1.26.3", "1.27.4", "1.26.10", "2.0.0"];
        assert_eq!(want("1.26").best(installed), Some("1.26.10"));
        assert_eq!(want("1").best(installed), Some("1.27.4"));
        assert_eq!(want("latest").best(installed), Some("2.0.0"));
        assert_eq!(want("3").best(installed), None);
    }

    #[test]
    fn the_nearest_file_decides() {
        let dir = TempDir::new("project");
        let inner = dir.path().join("app/src");
        fs::create_dir_all(&inner).unwrap();
        assert!(tools(&inner).unwrap().is_empty());
        fs::write(
            dir.path().join(PROJECT_FILE),
            "[tools]\ngo = \"1.26\"\njq = \"latest\"\n",
        )
        .unwrap();
        fs::write(
            dir.path().join("app").join(PROJECT_FILE),
            "# the app\n[tools]\ngo = \"1.27\"\n",
        )
        .unwrap();
        let found = tools(&inner).unwrap();
        assert_eq!(
            found
                .iter()
                .map(|t| (t.name.as_str(), t.want.to_string()))
                .collect::<Vec<_>>(),
            [("go", "1.27".to_owned()), ("jq", "latest".to_owned())]
        );
        assert_eq!(found[0].file, dir.path().join("app").join(PROJECT_FILE));
        assert_eq!(found[1].file, dir.path().join(PROJECT_FILE));
        // Above the app, only the outer file.
        assert_eq!(tools(dir.path()).unwrap()[0].want, want("1.26"));
        assert_eq!(
            nearest_with(&inner, "jq").unwrap(),
            Some(dir.path().join(PROJECT_FILE))
        );
        assert_eq!(nearest_with(&inner, "fd").unwrap(), None);
    }

    #[test]
    fn mistakes_are_named_with_their_file() {
        let dir = TempDir::new("project");
        let file = dir.path().join(PROJECT_FILE);
        for (text, expected) in [
            ("[tools]\ngo = 1.26\n", "must be in quotes"),
            ("[tools]\ngo = \"new\"\n", "is not a version"),
            ("[tools]\nGo = \"1\"\n", "is not valid"),
            ("tools = \"go\"\n", "must be a table"),
            ("[tools\n", "is not valid TOML"),
        ] {
            fs::write(&file, text).unwrap();
            let error = tools(dir.path()).unwrap_err().to_string();
            assert!(
                error.contains(expected) && error.contains("ferro.toml"),
                "{error}"
            );
        }
        // A file that cannot be read is not added to.
        assert!(set(&file, "jq", &Want::Latest).is_err());
    }

    #[test]
    fn a_tool_is_written_changed_and_removed_without_touching_the_rest() {
        let dir = TempDir::new("project");
        let file = dir.path().join(PROJECT_FILE);
        set(&file, "go", &want("1.26")).unwrap();
        assert_eq!(
            fs::read_to_string(&file).unwrap(),
            "[tools]\ngo = \"1.26\"\n"
        );
        fs::write(
            &file,
            "# Versions of this project.\n\n[tools]\n# the compiler\ngo = \"1.26\"   # held\n\n[other]\nkey = [\n  \"x\",\n]\n",
        )
        .unwrap();
        set(&file, "go", &want("1.27")).unwrap();
        set(&file, "python3.13", &Want::Latest).unwrap();
        assert_eq!(
            fs::read_to_string(&file).unwrap(),
            "# Versions of this project.\n\n[tools]\n# the compiler\ngo = \"1.27\"   # held\n\"python3.13\" = \"latest\"\n\n[other]\nkey = [\n  \"x\",\n]\n"
        );
        assert!(unset(&file, "go").unwrap());
        assert!(!unset(&file, "go").unwrap());
        assert_eq!(tools(dir.path()).unwrap().len(), 1);

        // The ends of its lines, and the link it may be, are not FERRO's to change.
        let shared = dir.path().join("shared.toml");
        let text = "# é\r\n[tools]\r\ngo = '1'\r\n[other]\r\nx = 1\r\n";
        fs::write(&shared, text).unwrap();
        fs::remove_file(&file).unwrap();
        std::os::unix::fs::symlink("shared.toml", &file).unwrap();
        set(&file, "go", &want("2")).unwrap();
        assert!(file.is_symlink());
        assert_eq!(
            fs::read_to_string(&shared).unwrap(),
            text.replace("'1'", "\"2\"")
        );
        fs::remove_file(&file).unwrap();

        // No [tools] yet: added at the end.
        fs::write(&file, "[other]\nkey = 1").unwrap();
        set(&file, "jq", &Want::Latest).unwrap();
        assert_eq!(
            fs::read_to_string(&file).unwrap(),
            "[other]\nkey = 1\n\n[tools]\njq = \"latest\"\n"
        );
        // A shape the line editor does not handle is refused, and left as it was.
        let inline = "tools = { go = \"1\" }\n";
        fs::write(&file, inline).unwrap();
        assert!(matches!(
            set(&file, "jq", &Want::Latest),
            Err(ProjectError::CannotEdit { .. })
        ));
        assert_eq!(fs::read_to_string(&file).unwrap(), inline);
    }
}
