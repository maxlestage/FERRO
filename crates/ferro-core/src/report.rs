//! What someone who helps needs to know of a machine: `ferro doctor --report`. It is a
//! text to read before giving it, and FERRO sends it to nobody. What names the user or
//! what they work on is left out: the home directory, the login, addresses, the
//! registries and sources that are theirs and the packages that come from them.

use std::collections::BTreeSet;
use std::fmt::Write as _;
use std::path::Path;

use ferro_brew::survey::Fate;
use ferro_config::Config;
use ferro_model::TransactionStatus;
use ferro_registry::OFFICIAL_REGISTRY;

use crate::doctor::Status;
use crate::{Error, Ferro};

/// How it begins: a file that begins otherwise is not replaced by a report.
pub const TITLE: &str = "# FERRO report";

/// Public servers, whose name says nothing of the user.
const PUBLIC: [&str; 8] = [
    "api.github.com",
    "api.osv.dev",
    "formulae.brew.sh",
    "ghcr.io",
    "github.com",
    "go.dev",
    "maxlestage.github.io",
    "raw.githubusercontent.com",
];
const OPERATIONS: u32 = 20;
const LOG_LINES: usize = 40;
/// Read from the end of the log, which can be large.
const LOG_BYTES: u64 = 4 * 1024 * 1024;
const LINE: usize = 400;

/// Takes out of a text what is the user's own.
#[derive(Default)]
struct Discretion {
    home: Option<String>,
    login: Option<String>,
    /// Names of their registries and sources, and of what comes from them.
    names: BTreeSet<String>,
}

/// A character that can be part of a name: `private` is not to be found in `privates`.
fn in_name(c: char) -> bool {
    c.is_alphanumeric() || matches!(c, '-' | '_' | '@' | '+')
}

/// `word` replaced where it stands alone.
pub(crate) fn replace_word(text: &str, word: &str, by: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    let word = word.to_ascii_lowercase();
    // In ASCII, the other case takes the same place.
    while let Some(at) = rest.to_ascii_lowercase().find(&word) {
        let end = at + word.len();
        let before = rest[..at].chars().next_back().or(out.chars().next_back());
        let alone = !before.is_some_and(in_name) && !rest[end..].starts_with(in_name);
        out.push_str(&rest[..at]);
        out.push_str(if alone { by } else { &rest[at..end] });
        rest = &rest[end..];
    }
    out + rest
}

/// The name of the user, as the system gives it or as their directory has it.
pub(crate) fn login() -> Option<String> {
    let said = ["USER", "LOGNAME"].into_iter();
    let home = ferro_platform::home_dir().ok();
    said.filter_map(|name| std::env::var(name).ok())
        .chain(home.and_then(|h| Some(h.file_name()?.to_str()?.to_owned())))
        .find(|name| !name.is_empty())
        .filter(|name| name.len() > 1 && name != "root")
}

/// Addresses reduced to their server when it is a public one, to nothing otherwise.
fn without_addresses(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(at) = rest.find("://") {
        let scheme = rest[..at]
            .rfind(|c: char| !(c.is_ascii_alphanumeric() || matches!(c, '+' | '-' | '.')))
            .map_or(0, |i| {
                i + rest[i..].chars().next().map_or(1, char::len_utf8)
            });
        out.push_str(&rest[..scheme]);
        let address = &rest[at + 3..];
        let end = address
            .find(|c: char| {
                c.is_whitespace() || matches!(c, '"' | '\'' | '`' | '<' | '>' | ')' | ']' | ',')
            })
            .unwrap_or(address.len());
        let server = address[..end].split(['/', '?', '#']).next().unwrap_or("");
        match PUBLIC.contains(&server) {
            true => {
                let _ = write!(out, "{}://{server}/…", &rest[scheme..at]);
            }
            false => out.push_str("<address>"),
        }
        rest = &address[end..];
    }
    out + rest
}

impl Discretion {
    fn apply(&self, text: &str) -> String {
        // A text from elsewhere must neither control the terminal nor end its block.
        let mut text: String = text
            .chars()
            .map(|c| if c.is_control() { ' ' } else { c })
            .collect();
        text = without_addresses(&text.replace("```", "'''"));
        if let Some(home) = &self.home {
            text = text.replace(home, "~");
        }
        if let Some(login) = &self.login {
            text = replace_word(&text, login, "<user>");
        }
        for name in self.names.iter().rev() {
            text = replace_word(&text, name, "<private>");
        }
        if text.len() > LINE {
            let end = (0..=LINE).rev().find(|&i| text.is_char_boundary(i));
            text.truncate(end.unwrap_or(0));
            text.push('…');
        }
        text
    }
}

/// The last lines of the log that say something went wrong.
fn last_problems(log: &Path) -> Vec<String> {
    use std::io::{Read, Seek, SeekFrom};
    let read = || -> std::io::Result<Vec<u8>> {
        let mut file = std::fs::File::open(log)?;
        let size = file.metadata()?.len();
        file.seek(SeekFrom::Start(size.saturating_sub(LOG_BYTES)))?;
        let mut bytes = Vec::new();
        file.take(LOG_BYTES).read_to_end(&mut bytes)?;
        Ok(bytes)
    };
    let bytes = read().unwrap_or_default();
    let text = String::from_utf8_lossy(&bytes);
    let mut lines: Vec<String> = text
        .lines()
        .rev()
        .filter(|line| {
            let level = line.split_whitespace().nth(1);
            matches!(level, Some("WARN" | "ERROR"))
        })
        .take(LOG_LINES)
        .map(str::to_owned)
        .collect();
    lines.reverse();
    lines
}

/// The first line a program says of itself.
fn says(program: &str, arguments: &[&str]) -> Option<String> {
    let output = std::process::Command::new(program)
        .args(arguments)
        .stdin(std::process::Stdio::null())
        .output()
        .ok()?;
    let text = String::from_utf8_lossy(&output.stdout).into_owned();
    let line = text.lines().next()?.trim();
    (!line.is_empty()).then(|| line.to_owned())
}

/// The name and version of the system.
fn system() -> Option<String> {
    if cfg!(target_os = "macos") {
        return says("/usr/bin/sw_vers", &["-productVersion"]).map(|v| format!("macOS {v}"));
    }
    let release = std::fs::read_to_string("/etc/os-release").ok()?;
    let name = release.lines().find_map(|l| l.strip_prefix("PRETTY_NAME="));
    name.map(|n| n.trim_matches('"').to_owned())
}

impl Ferro {
    /// The state of FERRO and of this machine, in Markdown, without what is the user's
    /// own. It changes nothing and asks nothing of the network.
    pub fn report(&self) -> Result<String, Error> {
        let mut discretion = Discretion {
            home: ferro_platform::home_dir()
                .ok()
                .map(|h| h.display().to_string())
                .filter(|h| h.len() > 1),
            login: login(),
            ..Discretion::default()
        };
        let ours = self.list()?;
        let brew = match self.brew_enabled() {
            true => Some(self.brew_status()),
            false => None,
        };
        // What is not in a public source has a name that may say too much.
        let known = self.brew_known().ok().flatten();
        for (name, _) in self.registries.registries() {
            if name != OFFICIAL_REGISTRY {
                discretion.names.insert(name.to_owned());
            }
        }
        for (registry, formula) in self.registries.formulas() {
            if registry != OFFICIAL_REGISTRY {
                discretion.names.insert(formula.package.name.clone());
            }
        }
        for package in ours.iter().filter(|p| p.registry != OFFICIAL_REGISTRY) {
            discretion.names.insert(package.name.clone());
        }
        let theirs = |tap: &Option<String>| {
            tap.as_deref()
                .is_none_or(|t| !matches!(t, "homebrew/core" | "homebrew/cask"))
        };
        if let Some(Ok(status)) = &brew {
            let survey = &status.survey;
            for formula in survey.formulas.iter().filter(|f| theirs(&f.tap)) {
                discretion.names.insert(formula.name.clone());
            }
            for cask in survey.casks.iter().filter(|c| theirs(&c.tap)) {
                discretion.names.insert(cask.token.clone());
            }
            discretion
                .names
                .extend(survey.taps.iter().map(|t| t.name.clone()));
        }
        let history = self.history(OPERATIONS)?;
        for operation in &history {
            let name = &operation.package;
            let official = self
                .registries
                .formulas()
                .any(|(registry, f)| registry == OFFICIAL_REGISTRY && f.package.name == *name);
            let homebrew = || {
                let found = known.as_ref().map(|index| index.resolve(name));
                matches!(found, Some(Ok(found)) if found != ferro_brew::Lookup::Unknown)
            };
            if !official && !homebrew() {
                discretion.names.insert(name.clone());
            }
        }
        // A public package of the same name stays readable nowhere: better too little.
        discretion.names.retain(|name| name.len() > 1);
        let clean = |text: &str| discretion.apply(text);

        let mut out = format!(
            "{TITLE}\n\nMade by `ferro doctor --report` on {}. It was sent to nobody: read it \
             before you give it to someone.\nYour directory, login, addresses, registries and \
             what comes from them are left out.\n",
            crate::today()
        );
        let mut block = |title: &str, lines: Vec<String>| {
            let lines = match lines.is_empty() {
                true => vec!["nothing".to_owned()],
                false => lines,
            };
            let _ = write!(out, "\n## {title}\n\n```text\n{}\n```\n", lines.join("\n"));
        };

        let mut machine = vec![
            format!("ferro {} ({})", env!("CARGO_PKG_VERSION"), self.platform),
            clean(&system().unwrap_or_else(|| "unknown system".to_owned())),
        ];
        machine.extend(says("uname", &["-srm"]).map(|line| clean(&line)));
        machine.push(clean(&format!(
            "installed in {}",
            self.paths.root.display()
        )));
        block("Machine", machine);

        let default = Config::default();
        let changed = self.config.list().into_iter().filter_map(|(key, value)| {
            let usual = default.get(key).ok()?;
            (usual != value).then(|| clean(&format!("{key} = {value}")))
        });
        block("Settings that were changed", changed.collect());

        let checks = self.doctor().into_iter().map(|check| {
            let mark = match check.status {
                Status::Ok => "ok     ",
                Status::Warning => "warning",
                Status::Failure => "FAILURE",
            };
            clean(&format!("{mark} {}: {}", check.name, check.detail))
        });
        block("Checks", checks.collect());

        let mut packages: Vec<String> = ours
            .iter()
            .filter(|p| p.registry == OFFICIAL_REGISTRY)
            .map(|p| clean(&format!("{} {}", p.name, p.version)))
            .collect();
        let others = ours.len() - packages.len();
        if others > 0 {
            packages.push(format!("and {others} from other registries, not named"));
        }
        block("Packages of FERRO", packages);

        let lines = match &brew {
            None => vec!["turned off".to_owned()],
            Some(Err(error)) => vec![clean(&format!("could not be read: {error}"))],
            Some(Ok(status)) => {
                let survey = &status.survey;
                let mut lines = vec![
                    clean(&format!("prefix: {}", survey.prefix.display())),
                    format!(
                        "Homebrew itself: {}",
                        match (status.retired, status.homebrew) {
                            (true, _) => "put aside by FERRO",
                            (false, true) => "there",
                            (false, false) => "not there",
                        }
                    ),
                    format!(
                        "{} package(s), {} application(s), {} other source(s)",
                        survey.formulas.len(),
                        survey.casks.len(),
                        survey.taps.len()
                    ),
                ];
                let found = [
                    ("interrupted installations", survey.incomplete.len()),
                    ("links to nothing", survey.dangling.len()),
                    ("commands of no package", survey.foreign.len()),
                ];
                let found = found.iter().filter(|(_, count)| *count > 0);
                lines.extend(found.map(|(what, count)| format!("{what}: {count}")));
                for formula in survey.formulas.iter().filter(|f| !theirs(&f.tap)) {
                    let mut line = format!("{} {}", formula.name, formula.version);
                    if let Some(offered) = &formula.offered
                        && *offered != formula.version
                    {
                        let _ = write!(line, " ({offered} is published)");
                    }
                    if let Fate::Held { reason } = &formula.fate {
                        let _ = write!(line, ", stays as it is: {reason}");
                    }
                    if formula.pinned.is_some() {
                        line.push_str(", pinned");
                    }
                    lines.push(clean(&line));
                }
                for cask in survey.casks.iter().filter(|c| !theirs(&c.tap)) {
                    let version = cask.version.as_deref().unwrap_or("damaged record");
                    lines.push(clean(&format!("{} {version} (application)", cask.token)));
                }
                lines
            }
        };
        block("Packages of Homebrew", lines);

        let operations = history.iter().rev().map(|o| {
            let mut line = format!(
                "#{} {} {} {}: {}",
                o.id,
                o.action,
                o.package,
                o.version,
                o.status.as_str()
            );
            if let Some(detail) = o
                .detail
                .as_ref()
                .filter(|_| o.status != TransactionStatus::Committed)
            {
                let _ = write!(line, " ({detail})");
            }
            clean(&line)
        });
        block("Last operations", operations.collect());

        let problems = last_problems(&self.paths.log_file());
        let problems = problems.iter().map(|line| clean(line));
        block("Last warnings and errors of the log", problems.collect());
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_is_the_user_s_own_is_taken_out() {
        let discretion = Discretion {
            home: Some("/home/ada".to_owned()),
            login: Some("ada".to_owned()),
            names: ["acme".to_owned(), "acme-tool".to_owned()].into(),
        };
        let clean = |text: &str| discretion.apply(text);
        assert_eq!(clean("/home/ada/.ferro/bin"), "~/.ferro/bin");
        assert_eq!(clean("/tmp/ada/x of ada"), "/tmp/<user>/x of <user>");
        assert_eq!(clean("Ada, ADA/tools"), "<user>, <user>/tools");
        // Not inside another word.
        assert_eq!(clean("adapter 1.0, canada"), "adapter 1.0, canada");
        assert_eq!(clean("acme-tool 1 from acme"), "<private> 1 from <private>");
        assert_eq!(clean("acme-tools"), "acme-tools");
        assert_eq!(
            clean("GET https://ada:secret@acme.example/x?token=1 failed"),
            "GET <address> failed"
        );
        assert_eq!(
            clean("see \"https://github.com/acme/private/x.tar.gz\", then"),
            "see \"https://github.com/…\", then"
        );
        // A public name as a user or a port is another server.
        assert_eq!(clean("https://github.com@evil.example/"), "<address>");
        assert_eq!(clean("é://x y"), "é<address> y");
        assert_eq!(clean("a\u{1b}[31mb\n```"), "a [31mb '''");
        assert!(clean(&"é".repeat(1000)).len() <= LINE + "…".len());
    }

    #[test]
    fn only_what_went_wrong_is_read_in_the_log() {
        let path = std::env::temp_dir().join(format!("ferro-report-{}.log", std::process::id()));
        let mut log = String::new();
        for i in 0..60 {
            let _ = writeln!(log, "2026-12-23T00:00:00Z DEBUG ferro: step {i}");
            let _ = writeln!(log, "2026-12-23T00:00:00Z  WARN ferro: problem {i}");
        }
        std::fs::write(&path, log).unwrap();
        let lines = last_problems(&path);
        std::fs::remove_file(&path).unwrap();
        assert_eq!(lines.len(), LOG_LINES);
        assert!(lines[0].ends_with("problem 20") && lines[39].ends_with("problem 59"));
        assert!(last_problems(Path::new("/nowhere/x")).is_empty());
    }
}
