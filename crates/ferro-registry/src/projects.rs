//! What the projects of the packages of a registry say of themselves: the day of their
//! latest release, and whether their repository was archived or is not found any more.
//! It is in one file, `formulas/PROJECTS.health`, written by `ferro formula bump --health`
//! and signed with the formulas.
//!
//! It is only something to know: nothing is refused, removed or held back because of it. So
//! what cannot be read there says nothing, and the registry is used as if it had none: the
//! opposite of a [withdrawal](crate::withdrawn), whose silence would do harm.

use std::collections::BTreeMap;
use std::path::Path;

use ferro_model::{Formula, PackageName, format_date, parse_date};
use ferro_security::printable;
use serde::Deserialize;

use crate::manifest;

/// Where it is, from the root of a registry. Not a `.toml`: FERRO 0.46 and older would take
/// it for a formula in the wrong place. In capitals: the pattern of a delegation has none, so
/// that `p*` does not take from the keys of the registry a file that speaks of every package
/// (only `*` has it, and every package with it).
pub const PLACE: &str = "formulas/PROJECTS.health";
const SCHEMA: u32 = 1;
const WRITTEN_BY: &str = "# What the projects of these packages say of themselves. Written by `ferro formula bump --health`;\n# `instead` is written by hand, and kept.\n";
const DAY: i64 = 86_400;
/// A repository is archived, or not found, once it was seen so on that many days, the last
/// at least that long after the first: a service in trouble says so for an hour, and those
/// who look after the registry have the time to correct an address.
const DAYS: usize = 3;
const APART: i64 = 14 * DAY;
/// What was not found that long ago may be there again: the life of a published catalog.
const STALE: i64 = 45 * DAY;

/// The file.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Projects {
    /// The day it was written.
    pub checked: String,
    pub packages: BTreeMap<String, Project>,
}

/// What is known of the project of a package.
#[derive(Clone, PartialEq, Eq, Debug, Default)]
pub struct Project {
    /// The one that was asked: nothing here is about another.
    pub repository: String,
    pub release: Option<Release>,
    /// The days it was seen archived, then those it was not found: three at most.
    pub archived: Vec<String>,
    pub missing: Vec<String>,
    /// When it did not answer the last time: the day the rest is of.
    pub checked: Option<String>,
    /// What to use in its place, written by hand: a package of the registry, or
    /// `homebrew/<name>`.
    pub instead: Option<String>,
}

/// The latest release of a project, whatever version the registry has.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Release {
    pub version: String,
    pub on: String,
    /// The day is that of its file: its vendor publishes no other.
    pub by_file: bool,
}

/// The file as it is written. What it does not know is ignored, so that later ones can say
/// more.
#[derive(Deserialize)]
struct Written {
    checked: String,
    #[serde(default)]
    packages: BTreeMap<String, Line>,
}

#[derive(Deserialize)]
struct Line {
    repository: String,
    latest: Option<String>,
    /// The same, of four numbers: FERRO 0.56 and older read no such version, and would leave
    /// aside the whole file because of it.
    newest: Option<String>,
    released: Option<String>,
    by: Option<String>,
    #[serde(default)]
    archived: Vec<String>,
    #[serde(default)]
    missing: Vec<String>,
    checked: Option<String>,
    instead: Option<String>,
}

fn check_day(day: &str) -> Result<i64, String> {
    // Written as FERRO writes them, so that they can be shown as they are.
    match parse_date(day) {
        Some(at) if format_date(at) == day => Ok(at),
        _ => Err(format!("`{}` is not a date", printable(day, 40))),
    }
}

fn check_days(days: &[String]) -> Result<(), String> {
    let mut before = None;
    for day in days {
        let at = Some(check_day(day)?);
        if at <= before {
            return Err(format!("`{day}` is not after the day before it"));
        }
        before = at;
    }
    Ok(())
}

fn has_four_numbers(version: &str) -> bool {
    let numbers = version.split(['+', '-']).next().unwrap_or(version);
    numbers.split('.').count() > 3
}

fn check_name(name: &str) -> Result<(), String> {
    let checked = PackageName::new(name).map(drop);
    checked.map_err(|error| printable(&error.to_string(), 200))
}

impl Line {
    fn read(self) -> Result<Project, String> {
        let address = &self.repository;
        if !address.starts_with("https://")
            || address.contains(['"', '\'', '`', ' '])
            || printable(address, 300) != *address
        {
            let shown = printable(address, 300);
            return Err(format!("`{shown}` is not the address of a repository"));
        }
        let latest = self.latest.or(self.newest);
        if let Some(version) = &latest {
            crate::withdrawn::check_version(version)?;
        }
        for day in self.released.iter().chain(&self.checked) {
            check_day(day)?;
        }
        check_days(&self.archived)?;
        check_days(&self.missing)?;
        if let Some(instead) = &self.instead {
            check_name(instead.strip_prefix("homebrew/").unwrap_or(instead))?;
        }
        let by_file = match self.by.as_deref() {
            None => Some(false),
            Some("file") => Some(true),
            // A word of a later FERRO: whose day it is is not known.
            Some(_) => None,
        };
        Ok(Project {
            release: match (latest, self.released, by_file) {
                (Some(version), Some(on), Some(by_file)) => Some(Release {
                    version,
                    on,
                    by_file,
                }),
                _ => None,
            },
            repository: self.repository,
            archived: self.archived,
            missing: self.missing,
            checked: self.checked,
            instead: self.instead,
        })
    }
}

impl Projects {
    /// From the text of the file: all of it, or why none of it is used.
    pub fn read(text: &str) -> Result<Projects, String> {
        #[derive(Deserialize)]
        struct First {
            schema: u32,
        }
        let message = |e: toml::de::Error| printable(e.message(), 200);
        let first: First = toml::from_str(text).map_err(message)?;
        if first.schema != SCHEMA {
            return Err(format!("schema {} needs a newer ferro", first.schema));
        }
        let written: Written = toml::from_str(text).map_err(message)?;
        check_day(&written.checked)?;
        let packages = written.packages.into_iter().map(|(name, line)| {
            check_name(&name)?;
            let project = line
                .read()
                .map_err(|problem| format!("{name}: {problem}"))?;
            Ok((name, project))
        });
        Ok(Projects {
            packages: packages.collect::<Result<_, String>>()?,
            checked: written.checked,
        })
    }

    /// Those of the registry in `directory`; `None` when it has no such file.
    pub fn load(directory: &Path) -> Result<Option<Projects>, String> {
        text_of(directory)
            .map(|text| Projects::read(&text?))
            .transpose()
    }

    /// The text of a file that says the same, for [`read`](Self::read): a package on each
    /// line, so that a difference reads well.
    pub fn to_text(&self) -> String {
        let quoted = |text: &str| toml::Value::from(text).to_string();
        let mut text = format!(
            "{WRITTEN_BY}schema = {SCHEMA}\nchecked = {}\n\n[packages]\n",
            quoted(&self.checked)
        );
        for (name, project) in &self.packages {
            let mut keys = vec![format!("repository = {}", quoted(&project.repository))];
            let mut add = |key: &str, value: Option<&str>| {
                keys.extend(value.map(|value| format!("{key} = {}", quoted(value))));
            };
            let release = project.release.as_ref();
            let version = release.map(|release| release.version.as_str());
            let key = match version.is_some_and(has_four_numbers) {
                true => "newest",
                false => "latest",
            };
            add(key, version);
            add("released", release.map(|release| release.on.as_str()));
            add("by", release.filter(|r| r.by_file).map(|_| "file"));
            for (key, days) in [
                ("archived", &project.archived),
                ("missing", &project.missing),
            ] {
                if !days.is_empty() {
                    let days: Vec<String> = days.iter().map(|day| quoted(day)).collect();
                    keys.push(format!("{key} = [{}]", days.join(", ")));
                }
            }
            let mut add = |key: &str, value: Option<&String>| {
                keys.extend(value.map(|value| format!("{key} = {}", quoted(value))));
            };
            add("checked", project.checked.as_ref());
            add("instead", project.instead.as_ref());
            text.push_str(&format!("{} = {{ {} }}\n", quoted(name), keys.join(", ")));
        }
        text
    }

    /// The text to write in the file: [`read`](Self::read) must take it, or what one project
    /// says would keep what all the others say from being read.
    pub fn written(&self) -> Result<String, String> {
        let text = self.to_text();
        text_in(text.as_bytes()).and_then(|text| Projects::read(&text))?;
        Ok(text)
    }

    /// What is known of the project of `formula`, as long as its repository is the one that
    /// was asked: an address that was corrected leaves behind what was said of the old one.
    pub fn of(&self, formula: &Formula) -> Option<&Project> {
        let package = &formula.package;
        let project = self.packages.get(&package.name)?;
        (package.repository.as_ref() == Some(&project.repository)).then_some(project)
    }

    /// The day `project` answered last.
    pub fn checked<'a>(&'a self, project: &'a Project) -> &'a str {
        project.checked.as_ref().unwrap_or(&self.checked)
    }

    /// Since when `project` is not found, once that is sure, and as long as it was looked for
    /// lately.
    pub fn missing_since<'a>(&self, project: &'a Project, now: i64) -> Option<&'a str> {
        let checked = parse_date(self.checked(project))?;
        sure(&project.missing).filter(|_| now - checked <= STALE)
    }
}

impl Project {
    /// Since when it is archived, once that is sure.
    pub fn archived_since(&self) -> Option<&str> {
        sure(&self.archived)
    }
}

/// The first of `days`, when they are enough.
fn sure(days: &[String]) -> Option<&str> {
    let (first, last) = (days.first()?, days.last()?);
    let apart = parse_date(last)? - parse_date(first)?;
    (days.len() >= DAYS && apart >= APART).then_some(first)
}

/// Adds `today` to the days something was seen, if it says more: another day than the first,
/// then one far enough from it. Nothing is added to what is sure, so that the file does not
/// change every week.
pub fn seen(days: &mut Vec<String>, today: &str) {
    let at = |day: &str| parse_date(day).unwrap_or(i64::MAX);
    let more = match days.as_slice() {
        [] => true,
        [first] => at(today) > at(first),
        [first, .., last] => {
            days.len() < DAYS && at(today) > at(last) && at(today) - at(first) >= APART
        }
    };
    if more {
        days.push(today.to_owned());
    }
}

/// The delegation that signs the file of the registry in `directory`, when it is not the keys
/// of the registry: one of every package.
pub fn delegation(directory: &Path) -> Option<String> {
    manifest::declared_delegation(directory, manifest::package_of(PLACE))
}

/// The text of the file of the registry in `directory`, if there is one.
pub(crate) fn text_of(directory: &Path) -> Option<Result<String, String>> {
    crate::read_if_there(&directory.join(PLACE), crate::LARGEST).transpose()
}

/// The text of the one a catalog has.
pub(crate) fn text_in(content: &[u8]) -> Result<String, String> {
    if content.len() as u64 > crate::LARGEST {
        let limit = crate::LARGEST;
        return Err(format!(
            "it is not read, as it is larger than {limit} bytes"
        ));
    }
    String::from_utf8(content.to_vec()).map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use ferro_testkit::TempDir;

    use super::*;

    const FILE: &str = r#"# What the projects of these packages say of themselves. Written by `ferro formula bump --health`;
# `instead` is written by hand, and kept.
schema = 1
checked = "2026-12-28"

[packages]
"go" = { repository = "https://go.googlesource.com/go", latest = "1.27.5", released = "2026-12-08", by = "file" }
"gone" = { repository = "https://github.com/acme/gone", missing = ["2026-12-21"], checked = "2026-12-21" }
"mkcert" = { repository = "https://github.com/FiloSottile/mkcert", latest = "1.4.4", released = "2022-04-26" }
"tool" = { repository = "https://github.com/acme/tool", archived = ["2026-12-07", "2026-12-14", "2026-12-21"], instead = "other" }
"#;

    fn formula(name: &str, repository: &str) -> Formula {
        let text = ferro_testkit::tool_formula(
            name,
            "1.0.0",
            "https://example.org/tool.tar.gz",
            &"a".repeat(64),
            &[],
        );
        let text = text.replace(
            "license =",
            &format!("repository = \"{repository}\"\nlicense ="),
        );
        ferro_formula::parse(&text, name).unwrap()
    }

    #[test]
    fn the_file_says_the_same_once_read_and_written() {
        let projects = Projects::read(FILE).unwrap();
        assert_eq!(projects.to_text(), FILE);
        let go = &projects.packages["go"];
        let release = go.release.as_ref().unwrap();
        assert!(release.by_file && release.version == "1.27.5" && release.on == "2026-12-08");
        assert_eq!(projects.checked(go), "2026-12-28");
        assert_eq!(projects.checked(&projects.packages["gone"]), "2026-12-21");
        assert_eq!(projects.packages["tool"].instead.as_deref(), Some("other"));
    }

    #[test]
    fn a_version_of_four_numbers_is_not_said_to_an_older_ferro() {
        let text = FILE.replace("latest = \"1.4.4\"", "newest = \"25.0.5.1+2\"");
        let projects = Projects::read(&text).unwrap();
        let release = projects.packages["mkcert"].release.as_ref().unwrap();
        assert_eq!(release.version, "25.0.5.1+2");
        // Under the key that it reads, it would leave aside the whole file.
        assert_eq!(projects.to_text(), text);
        for (version, four) in [
            ("3.15.3+20261215", false),
            ("1.2.3-a.b.c", false),
            ("1.2.3.4", true),
        ] {
            assert_eq!(has_four_numbers(version), four, "{version}");
        }
    }

    #[test]
    fn what_a_later_ferro_adds_is_ignored() {
        let later = FILE
            .replace("schema = 1\n", "schema = 1\nlater = { much = 1 }\n")
            .replace("latest = \"1.4.4\"", "stars = 3, latest = \"1.4.4\"")
            + "[more]\nlater = true\n";
        let read = Projects::read(&later).unwrap();
        assert_eq!(read, Projects::read(FILE).unwrap());
        // A day of a kind that is not known is not shown as another.
        let read = Projects::read(&FILE.replace("by = \"file\"", "by = \"tag\"")).unwrap();
        assert_eq!(read.packages["go"].release, None);
    }

    #[test]
    fn what_cannot_be_read_says_nothing_at_all() {
        for (from, to, why) in [
            ("schema = 1", "schema = 2", "schema 2 needs a newer ferro"),
            ("schema = 1\n", "", "missing field `schema`"),
            ("\"other\" }\n", "\"oth", "unclosed inline table"),
            (
                "2022-04-26",
                "2022-02-30",
                "mkcert: `2022-02-30` is not a date",
            ),
            ("2022-04-26", " 2022-04-26", "is not a date"),
            (
                "checked = \"2026-12-28\"",
                "checked = \"soon\"",
                "`soon` is not",
            ),
            ("[\"2026-12-21\"]", "[\"21\"]", "gone: `21` is not a date"),
            (
                "\"2026-12-14\"",
                "\"2026-12-07\"",
                "is not after the day before",
            ),
            ("1.4.4", "1.4.4\\u001b[2J", "mkcert: "),
            ("acme/tool", "acme/tool\\u001b[2J", "is not the address"),
            (
                "https://github.com/acme/tool",
                "file:///etc",
                "is not the address",
            ),
            ("\"other\"", "\"../other\"", "tool: the package name"),
            ("\"other\"", "\"homebrew/a b\"", "tool: the package name"),
            ("\"tool\" =", "\"a\\u001b[2J\" =", "the package name"),
        ] {
            let text = FILE.replace(from, to);
            assert_ne!(text, FILE, "{from}");
            let problem = Projects::read(&text).unwrap_err();
            assert!(problem.contains(why), "{to}: {problem}");
            assert!(!problem.contains('\u{1b}'), "{problem:?}");
        }
        let brew = FILE.replace("\"other\"", "\"homebrew/other\"");
        assert!(Projects::read(&brew).is_ok());
    }

    #[test]
    fn only_a_plain_file_of_a_reasonable_size_is_read() {
        let dir = TempDir::new("projects-file");
        let file = dir.path().join(PLACE);
        std::fs::create_dir(file.parent().unwrap()).unwrap();
        let load = || Projects::load(dir.path());
        assert_eq!(load(), Ok(None));
        std::fs::write(&file, FILE).unwrap();
        assert_eq!(load(), Ok(Some(Projects::read(FILE).unwrap())));
        let filled = "# more\n".repeat(200_000);
        std::fs::write(&file, format!("{FILE}{filled}")).unwrap();
        assert!(load().unwrap_err().contains("larger than 1048576 bytes"));
        assert!(text_in(format!("{FILE}{filled}").as_bytes()).is_err());
        std::fs::rename(&file, dir.path().join("elsewhere")).unwrap();
        std::fs::write(dir.path().join("elsewhere"), FILE).unwrap();
        std::os::unix::fs::symlink("../elsewhere", &file).unwrap();
        assert!(load().unwrap_err().contains("a link"));
        std::fs::remove_file(&file).unwrap();
        std::fs::create_dir(&file).unwrap();
        assert!(load().unwrap_err().contains("not a plain file"));
    }

    #[test]
    fn a_fact_is_about_the_repository_of_the_formula() {
        let projects = Projects::read(FILE).unwrap();
        let known = |name, repository| projects.of(&formula(name, repository)).is_some();
        assert!(known("tool", "https://github.com/acme/tool"));
        // Corrected since; and a package it does not have.
        assert!(!known("tool", "https://github.com/acme/tool2"));
        assert!(!known("other", "https://github.com/acme/tool"));
        let mut without = formula("tool", "https://github.com/acme/tool");
        without.package.repository = None;
        assert!(projects.of(&without).is_none());
    }

    #[test]
    fn three_days_two_weeks_apart_are_needed_to_be_sure() {
        let days = |days: &[&str]| days.iter().map(|&day| day.to_owned()).collect();
        let archived = |of: &[&str]| {
            let project = Project {
                archived: days(of),
                ..Project::default()
            };
            project.archived_since().map(str::to_owned)
        };
        assert_eq!(archived(&["2026-12-07", "2026-12-21"]), None);
        assert_eq!(archived(&["2026-12-07", "2026-12-14", "2026-12-20"]), None);
        let enough = ["2026-12-07", "2026-12-14", "2026-12-21"];
        assert_eq!(archived(&enough).as_deref(), Some("2026-12-07"));

        // Looked for 45 days ago, then 46.
        let missing = Project {
            missing: days(&enough),
            ..Project::default()
        };
        let projects = Projects {
            checked: "2026-12-28".to_owned(),
            packages: BTreeMap::new(),
        };
        let on = |project: &Project, day| {
            let since = projects.missing_since(project, parse_date(day).unwrap());
            since.map(str::to_owned)
        };
        assert_eq!(on(&missing, "2027-02-11").as_deref(), Some("2026-12-07"));
        assert_eq!(on(&missing, "2027-02-12"), None);
        // Its own day counts, not that of the file.
        let older = Project {
            checked: Some("2026-12-21".to_owned()),
            ..missing
        };
        assert_eq!(on(&older, "2027-02-11"), None);
        // What is archived stays so.
        let old = Project {
            archived: days(&enough),
            ..older
        };
        assert_eq!(old.archived_since(), Some("2026-12-07"));
    }

    #[test]
    fn a_day_is_added_only_when_it_says_more() {
        let mut days = Vec::new();
        let mut on = |day: &str| {
            seen(&mut days, day);
            days.len()
        };
        for (day, count) in [
            ("2026-12-07", 1),
            ("2026-12-07", 1),
            ("2026-12-01", 1),
            ("2026-12-14", 2),
            ("2026-12-20", 2),
            ("2026-12-21", 3),
            ("2027-01-04", 3),
        ] {
            assert_eq!(on(day), count, "{day}");
        }
        assert_eq!(days, ["2026-12-07", "2026-12-14", "2026-12-21"]);
    }
}
