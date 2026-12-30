//! What Homebrew was told, and that who takes its place has to follow: its variables
//! (`HOMEBREW_…`) and its files (`brew.env`), and what they forbid.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use crate::cask::CaskEntry;

/// The file of the whole machine, which its administrator writes.
pub const SYSTEM: &str = "/etc/homebrew/brew.env";

/// Homebrew finds these by itself: its files cannot say them.
const ITS_OWN: [&str; 5] = [
    "BREW_FILE",
    "PREFIX",
    "REPOSITORY",
    "LIBRARY",
    "USER_CONFIG_HOME",
];

const PROXIES: [&str; 4] = ["http_proxy", "https_proxy", "all_proxy", "no_proxy"];

#[derive(Clone, PartialEq, Eq, Debug)]
struct Said {
    value: String,
    /// The file that says it; `None`: the environment.
    file: Option<PathBuf>,
}

/// The variables of Homebrew, by their names without `HOMEBREW_`.
#[derive(Clone, PartialEq, Eq, Debug, Default)]
pub struct Settings(BTreeMap<String, Said>, BTreeMap<String, String>);

/// Where they are said.
#[derive(Clone, Debug)]
pub struct Sources<'a> {
    pub system: &'a Path,
    /// The prefix of Homebrew.
    pub prefix: &'a Path,
    pub home: &'a Path,
    /// `XDG_CONFIG_HOME`.
    pub config: Option<&'a Path>,
    pub environment: Vec<(String, String)>,
}

impl Settings {
    /// As `brew` reads them: what a file says replaces what the environment and the files
    /// before it said, that of the user being the last one, unless the one of the machine asks
    /// to be.
    pub fn read(sources: &Sources<'_>) -> Settings {
        let mut settings = Settings::default();
        for (name, value) in &sources.environment {
            settings.say(name, value, None);
        }
        let user = match sources.config {
            Some(config) => config.join("homebrew"),
            None => sources.home.join(".homebrew"),
        };
        settings.file(sources.system);
        let last = settings.is_set("SYSTEM_ENV_TAKES_PRIORITY");
        settings.file(&sources.prefix.join("etc/homebrew/brew.env"));
        settings.file(&user.join("brew.env"));
        if last {
            settings.file(sources.system);
        }
        settings
    }

    fn file(&mut self, path: &Path) {
        let text = match std::fs::read(path) {
            Ok(text) => String::from_utf8_lossy(&text).into_owned(),
            Err(error) => {
                if error.kind() != std::io::ErrorKind::NotFound {
                    tracing::warn!(
                        "{} cannot be read, and what it says to Homebrew is not followed: {error}",
                        path.display()
                    );
                }
                return;
            }
        };
        for (name, value) in text.lines().filter_map(|line| line.trim().split_once('=')) {
            // Homebrew takes quotes as they are: nobody means them.
            let quoted = ['"', '\''].iter().find_map(|quote| {
                let inner = value.strip_prefix(*quote)?;
                inner.strip_suffix(*quote)
            });
            self.say(name, quoted.unwrap_or(value), Some(path));
        }
    }

    fn say(&mut self, name: &str, value: &str, file: Option<&Path>) {
        let Some(name) = name.strip_prefix("HOMEBREW_") else {
            // Its files say these too, and no other.
            if file.is_some() && PROXIES.contains(&name) {
                self.1.insert(name.to_owned(), value.to_owned());
            }
            return;
        };
        if file.is_some() && ITS_OWN.contains(&name) {
            return;
        }
        let said = Said {
            value: value.to_owned(),
            file: file.map(Path::to_path_buf),
        };
        self.0.insert(name.to_owned(), said);
    }

    /// What `name` says, when it says something.
    pub fn get(&self, name: &str) -> Option<&str> {
        let said = self.0.get(name)?;
        Some(said.value.as_str()).filter(|value| !value.is_empty())
    }

    /// By whom to go through (`https_proxy`), when its files say it.
    pub fn proxy(&self, name: &str) -> Option<&str> {
        self.1.get(name).map(String::as_str)
    }

    pub fn is_set(&self, name: &str) -> bool {
        self.get(name).is_some()
    }

    /// The same of those that Homebrew reads as yes or no: `0` and `false` are no. The others
    /// are set by any word.
    pub fn is_true(&self, name: &str) -> bool {
        let no = ["0", "false", "no", "nil", "off"];
        let said = self.get(name).map(str::to_ascii_lowercase);
        said.is_some_and(|said| !no.contains(&said.as_str()))
    }

    /// The words of a list.
    pub fn list(&self, name: &str) -> Vec<&str> {
        self.get(name)
            .unwrap_or_default()
            .split([' ', ',', '\t'])
            .filter(|word| !word.is_empty())
            .collect()
    }

    /// Those that say something, with the file that says each.
    pub fn all(&self) -> impl Iterator<Item = (String, &str, Option<&Path>)> {
        let said = self.0.iter().filter(|(_, said)| !said.value.is_empty());
        said.map(|(name, said)| {
            let name = format!("HOMEBREW_{name}");
            (name, said.value.as_str(), said.file.as_deref())
        })
    }

    /// Who forbade something, where, and how to reach them.
    fn by(&self, name: &str) -> String {
        let owner = self.get("FORBIDDEN_OWNER").unwrap_or("you");
        let file = self.0.get(name).and_then(|said| said.file.as_deref());
        let place = file.map_or_else(String::new, |file| format!(" in {}", file.display()));
        let contact = self.get("FORBIDDEN_OWNER_CONTACT");
        let contact = contact.map_or_else(String::new, |contact| format!(": {contact}"));
        format!("by {owner}, with `HOMEBREW_{name}`{place}{contact}")
    }

    /// Why a package of homebrew/core must not be installed.
    pub fn forbids_formula(&self, name: &str, license: Option<&str>) -> Option<String> {
        self.forbids_formula_of(None, name, license)
    }

    /// The same of one of this tap; `None`: homebrew/core.
    pub fn forbids_formula_of(
        &self,
        tap: Option<&str>,
        name: &str,
        license: Option<&str>,
    ) -> Option<String> {
        let list = ("FORBIDDEN_FORMULAE", tap.unwrap_or("homebrew/core"));
        if let Some(why) = self.forbids(list, name) {
            return Some(why);
        }
        const LICENSES: &str = "FORBIDDEN_LICENSES";
        let license = license.filter(|_| self.is_set(LICENSES))?;
        // Those that are several words.
        let mut said = self.get(LICENSES).unwrap_or_default().to_ascii_lowercase();
        for words in ["public domain", "cannot represent"] {
            said = said.replace(words, &words.replace(' ', "_"));
        }
        let forbidden: Vec<String> = said.split_whitespace().map(str::to_owned).collect();
        is_forbidden(license, &forbidden)
            .then(|| format!("its licence, {license}, is forbidden {}", self.by(LICENSES)))
    }

    /// The same for an application.
    pub fn forbids_cask(&self, cask: &CaskEntry) -> Option<String> {
        self.forbids_cask_of(None, cask)
    }

    /// The same of one of this tap; `None`: homebrew/cask.
    pub fn forbids_cask_of(&self, tap: Option<&str>, cask: &CaskEntry) -> Option<String> {
        if self.is_true("FORBID_CASKS") {
            return Some(format!(
                "applications are forbidden {}",
                self.by("FORBID_CASKS")
            ));
        }
        let name = &cask.token;
        if let Some(why) = self.forbids(("FORBIDDEN_CASKS", tap.unwrap_or("homebrew/cask")), name) {
            return Some(why);
        }
        const ARTIFACTS: &str = "FORBIDDEN_CASK_ARTIFACTS";
        let plain = |kind: &str| kind.trim_start_matches(':').replace('_', "");
        let forbidden = self.list(ARTIFACTS);
        let brought = cask.artifacts.iter().filter_map(|artifact| match artifact {
            serde_json::Value::Object(map) => map.keys().next().map(|kind| plain(kind)),
            serde_json::Value::Array(stanza) => stanza.first()?.as_str().map(plain),
            other => other.as_str().map(plain),
        });
        let mut brought =
            brought.filter(|kind| forbidden.iter().any(|forbidden| plain(forbidden) == *kind));
        let kind = brought.next()?;
        Some(format!(
            "what it brings (`{kind}`) is forbidden {}",
            self.by(ARTIFACTS)
        ))
    }

    fn forbids(&self, (list, tap): (&str, &str), name: &str) -> Option<String> {
        const TAPS: &str = "FORBIDDEN_TAPS";
        let full = format!("{tap}/{name}");
        if self.list(list).iter().any(|f| *f == name || *f == full) {
            return Some(format!("it is forbidden {}", self.by(list)));
        }
        let taps = self.list(TAPS);
        let address = format!("https://github.com/{}", tap.replace('/', "/homebrew-"));
        let is = |said: &str| {
            let said = said.trim_end_matches('/').trim_end_matches(".git");
            said.eq_ignore_ascii_case(tap) || said.eq_ignore_ascii_case(&address)
        };
        if taps.iter().any(|said| is(said)) {
            return Some(format!("its source, {tap}, is forbidden {}", self.by(TAPS)));
        }
        // Homebrew's own are always allowed.
        const ALLOWED: &str = "ALLOWED_TAPS";
        let allowed = self.list(ALLOWED);
        let left_out = !tap.starts_with("homebrew/")
            && self.is_set(ALLOWED)
            && !allowed.iter().any(|said| is(said));
        left_out.then(|| format!("its source, {tap}, is not allowed {}", self.by(ALLOWED)))
    }
}

/// Whether an expression (`MIT`, `GPL-2.0-only AND (MIT OR Zlib)`) leaves no licence that is
/// not `forbidden`, in lower case.
fn is_forbidden(expression: &str, forbidden: &[String]) -> bool {
    let text = expression.trim();
    let either = split(text, " OR ");
    if either.len() > 1 {
        return either.iter().all(|part| is_forbidden(part, forbidden));
    }
    let both = split(text, " AND ");
    if both.len() > 1 {
        return both.iter().any(|part| is_forbidden(part, forbidden));
    }
    if let Some(inner) = text.strip_prefix('(').and_then(|t| t.strip_suffix(')')) {
        return is_forbidden(inner, forbidden);
    }
    let license = text.split(" WITH ").next().unwrap_or(text);
    let license = license.trim().to_ascii_lowercase().replace(' ', "_");
    let (name, version, _) = family(&license);
    forbidden.iter().any(|forbidden| {
        let (family, from, or_later) = family(forbidden);
        let same = name == family && version.is_some();
        *forbidden == license || (same && (version == from || (or_later && version > from)))
    })
}

/// The words of a text as a shell cuts it: quotes hold a space, and `\` what follows it.
pub fn shell_words(text: &str) -> Vec<String> {
    let (mut words, mut word, mut quote) = (Vec::new(), None::<String>, None);
    let mut characters = text.chars();
    while let Some(c) = characters.next() {
        match (quote, c) {
            (Some(open), c) if c == open => quote = None,
            (Some('"'), '\\') => {
                let next = characters.next();
                let held = next.is_some_and(|next| "$`\"\\\n".contains(next));
                let word = word.get_or_insert_default();
                word.extend((!held).then_some('\\').into_iter().chain(next));
            }
            (None, '\\') => word.get_or_insert_default().extend(characters.next()),
            (None, '"' | '\'') => {
                quote = Some(c);
                word.get_or_insert_default();
            }
            (None, c) if c.is_whitespace() => words.extend(word.take()),
            _ => word.get_or_insert_default().push(c),
        }
    }
    words.extend(word);
    words
}

/// The parts of a text between `word`, out of any parenthesis.
fn split<'a>(text: &'a str, word: &str) -> Vec<&'a str> {
    let (mut parts, mut start, mut depth) = (Vec::new(), 0, 0_usize);
    for (at, byte) in text.bytes().enumerate() {
        match byte {
            b'(' => depth += 1,
            b')' => depth = depth.saturating_sub(1),
            b' ' if depth == 0 && at >= start && text[at..].starts_with(word) => {
                parts.push(&text[start..at]);
                start = at + word.len();
            }
            _ => {}
        }
    }
    parts.push(&text[start..]);
    parts
}

/// `gpl-2.0-or-later` as `gpl`, its version, and whether it means the later ones too.
fn family(license: &str) -> (&str, Option<Vec<u32>>, bool) {
    let (text, or_later) = ["-or-later", "+"]
        .iter()
        .find_map(|end| Some((license.strip_suffix(end)?, true)))
        .unwrap_or((license.strip_suffix("-only").unwrap_or(license), false));
    let Some((name, version)) = text.rsplit_once('-') else {
        return (text, None, or_later);
    };
    let numbers: Result<Vec<u32>, _> = version.split('.').map(str::parse).collect();
    match numbers {
        Ok(numbers) => (name, Some(numbers), or_later),
        Err(_) => (text, None, or_later),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ferro_testkit::TempDir;

    fn settings(said: &[(&str, &str)]) -> Settings {
        let mut settings = Settings::default();
        for (name, value) in said {
            settings.say(&format!("HOMEBREW_{name}"), value, None);
        }
        settings
    }

    #[test]
    fn its_files_are_read_in_the_order_of_homebrew() {
        let dir = TempDir::new("brew-settings");
        let at = |path: &str| dir.path().join(path);
        let write = |path: &str, text: &str| {
            std::fs::create_dir_all(at(path).parent().unwrap()).unwrap();
            std::fs::write(at(path), text).unwrap();
        };
        let (system, prefix, home) = (at("etc/brew.env"), at("prefix"), at("home"));
        let read = |config: Option<&Path>| {
            Settings::read(&Sources {
                system: &system,
                prefix: &prefix,
                home: &home,
                config,
                environment: vec![
                    ("HOMEBREW_A".into(), "environment".into()),
                    ("HOMEBREW_ALONE".into(), "environment".into()),
                    ("PATH".into(), "/bin".into()),
                ],
            })
        };
        assert_eq!(read(None).get("A"), Some("environment"));
        write(
            "etc/brew.env",
            "# A comment\nHOMEBREW_A=system\nHOMEBREW_S=system one\nexport HOMEBREW_X=1\n",
        );
        write(
            "prefix/etc/homebrew/brew.env",
            "  HOMEBREW_A=\"of the prefix\"  \nHOMEBREW_PREFIX=/elsewhere\nOTHER=1\n",
        );
        assert_eq!(read(None).get("A"), Some("of the prefix"));
        write(
            "home/.homebrew/brew.env",
            "HOMEBREW_A=user\nHOMEBREW_S=\nhttps_proxy=p:3128\nPATH=/x\n",
        );
        let user = read(None);
        assert_eq!(user.get("A"), Some("user"));
        for (said, yes) in [("1", true), ("0", false), ("False", false), ("off", false)] {
            let mut settings = Settings::default();
            settings.say("HOMEBREW_X", said, None);
            assert!(
                settings.is_set("X") && settings.is_true("X") == yes,
                "{said}"
            );
        }
        assert!(!user.is_set("S") && !user.is_set("X") && !user.is_set("PREFIX"));
        assert_eq!(user.get("ALONE"), Some("environment"));
        let all: Vec<_> = user.all().map(|(name, ..)| name).collect();
        assert_eq!(all, ["HOMEBREW_A", "HOMEBREW_ALONE"]);
        assert_eq!(
            (user.proxy("https_proxy"), user.proxy("PATH")),
            (Some("p:3128"), None)
        );
        // Elsewhere when the user says so.
        write("config/homebrew/brew.env", "HOMEBREW_A=config\n");
        assert_eq!(read(Some(&at("config"))).get("A"), Some("config"));
        // The administrator has the last word when they ask for it.
        write(
            "etc/brew.env",
            "HOMEBREW_SYSTEM_ENV_TAKES_PRIORITY=1\nHOMEBREW_A=system\n",
        );
        assert_eq!(read(None).get("A"), Some("system"));
        // Nobody else can ask for that.
        write("etc/brew.env", "HOMEBREW_A=system\n");
        write(
            "home/.homebrew/brew.env",
            "HOMEBREW_SYSTEM_ENV_TAKES_PRIORITY=1\nHOMEBREW_A=user\n",
        );
        assert_eq!(read(None).get("A"), Some("user"));
    }

    #[test]
    fn what_is_forbidden_says_by_whom() {
        let settings = settings(&[
            ("FORBIDDEN_FORMULAE", "telnet homebrew/core/wget"),
            ("FORBIDDEN_CASKS", "transmission"),
            ("FORBIDDEN_CASK_ARTIFACTS", "pkg inputmethod"),
            ("FORBIDDEN_OWNER", "IT support"),
            ("FORBIDDEN_OWNER_CONTACT", "https://help.example"),
        ]);
        assert_eq!(
            settings.forbids_formula("telnet", None).unwrap(),
            "it is forbidden by IT support, with `HOMEBREW_FORBIDDEN_FORMULAE`: https://help.example"
        );
        assert!(settings.forbids_formula("wget", None).is_some());
        assert!(settings.forbids_formula("transmission", None).is_none());
        let cask = |token: &str, kind: &str| CaskEntry {
            token: token.to_owned(),
            artifacts: vec![serde_json::json!({ kind: ["x"] })],
            ..CaskEntry::default()
        };
        assert!(
            settings
                .forbids_cask(&cask("transmission", "app"))
                .is_some()
        );
        assert!(settings.forbids_cask(&cask("telnet", "app")).is_none());
        let why = settings.forbids_cask(&cask("x", "pkg")).unwrap();
        assert!(
            why.starts_with("what it brings (`pkg`) is forbidden"),
            "{why}"
        );
        assert!(settings.forbids_cask(&cask("x", "input_method")).is_some());
    }

    #[test]
    fn a_source_is_forbidden_by_its_name_or_its_address() {
        for (said, core, cask) in [
            ("Homebrew/core", true, false),
            ("https://github.com/Homebrew/homebrew-cask.git", false, true),
            ("someone/tools", false, false),
        ] {
            let settings = settings(&[("FORBIDDEN_TAPS", said)]);
            assert_eq!(
                settings.forbids_formula("a", None).is_some(),
                core,
                "{said}"
            );
            let entry = CaskEntry::default();
            assert_eq!(settings.forbids_cask(&entry).is_some(), cask, "{said}");
        }
    }

    #[test]
    fn licences_are_forbidden_as_homebrew_does() {
        let forbids = |said: &str, license: &str| {
            let settings = settings(&[("FORBIDDEN_LICENSES", said)]);
            settings.forbids_formula("a", Some(license)).is_some()
        };
        for (said, license, forbidden) in [
            ("AGPL-3.0-only", "AGPL-3.0-only", true),
            ("AGPL-3.0-only", "AGPL-3.0-or-later", true),
            ("GPL-2.0-only", "GPL-3.0-only", false),
            ("GPL-2.0-or-later", "GPL-3.0-only", true),
            ("GPL-2.0-or-later", "LGPL-3.0-only", false),
            ("GPL-2.0+", "GPL-3.0-or-later", true),
            ("MIT", "MIT OR Apache-2.0", false),
            ("MIT Apache-2.0", "MIT OR Apache-2.0", true),
            ("MIT", "BSD-3-Clause AND (MIT AND Zlib)", true),
            ("MIT", "BSD-3-Clause AND (MIT OR Zlib)", false),
            ("GPL-3.0-only", "GPL-3.0-only WITH GCC-exception-3.1", true),
            ("Public Domain", "public domain", true),
            ("BSD-3-Clause", "BSD-2-Clause", false),
        ] {
            assert_eq!(forbids(said, license), forbidden, "{said}: {license}");
        }
        let settings = settings(&[("FORBIDDEN_LICENSES", "MIT")]);
        assert!(settings.forbids_formula("a", None).is_none());
    }
}
