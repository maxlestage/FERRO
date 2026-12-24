//! What is asked of the formulas of a registry that wants to be held to the rules of the
//! official one, and what a registry says of itself to those who maintain it
//! (`registry.toml`, beside `formulas/`). That file is never signed, and gives nothing to
//! those who use the registry: no command but `ferro formula check` reads it.

use std::collections::BTreeMap;
use std::path::Path;

use ferro_model::{Formula, Origin, Platform};
use ferro_security::printable;
use serde::Deserialize;

pub const SETTINGS: &str = "registry.toml";

/// `registry.toml`. What is not known is ignored.
#[derive(Clone, PartialEq, Eq, Debug, Default, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub name: Option<String>,
    /// `strict`: its formulas follow [`problems`].
    rules: Option<String>,
    /// The packages whose vendor publishes on a host of its own, and that host.
    pub hosts: BTreeMap<String, String>,
}

impl Settings {
    /// Those of the registry in `directory`; the default ones when it has none.
    pub fn read(directory: &Path) -> Result<Settings, String> {
        let text = match std::fs::read_to_string(directory.join(SETTINGS)) {
            Ok(text) => text,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                return Ok(Settings::default());
            }
            Err(error) => return Err(error.to_string()),
        };
        let settings: Settings = toml::from_str(&text).map_err(|e| {
            let said = printable(e.message(), 200);
            match e.span() {
                Some(span) => {
                    let line = text[..span.start.min(text.len())].matches('\n').count() + 1;
                    format!("line {line}: {said}")
                }
                None => said,
            }
        })?;
        match settings.rules.as_deref() {
            None | Some("strict") => Ok(settings),
            Some(other) => Err(format!(
                "rules = \"{}\" is not known: only \"strict\" is",
                printable(other, 40)
            )),
        }
    }

    pub fn strict(&self) -> bool {
        self.rules.is_some()
    }
}

/// Where `formula` does not follow the rules of the official registry: something to install
/// on the four platforms, a licence, a homepage, a repository that its artifacts come from,
/// and a command that shows it works. `hosts`: [`Settings::hosts`].
pub fn problems(formula: &Formula, hosts: &BTreeMap<String, String>) -> Vec<String> {
    let mut problems = Vec::new();
    let package = &formula.package;
    let buildable = formula.build.is_some() && formula.source.is_some();
    let missing: Vec<String> = Platform::ALL
        .into_iter()
        .filter(|platform| formula.binary_for(*platform).is_none() && !buildable)
        .map(|platform| platform.to_string())
        .collect();
    if !missing.is_empty() {
        problems.push(format!(
            "nothing to install on {}: no binary, and no [source] with a [build]",
            missing.join(", ")
        ));
    }
    for (what, there) in [
        ("license", package.license.is_some()),
        ("homepage", package.homepage.is_some()),
        ("repository", package.repository.is_some()),
    ] {
        if !there {
            problems.push(format!("no package.{what}"));
        }
    }
    let tests = formula.test.as_ref();
    if tests.is_none_or(|test| test.commands.is_empty()) {
        problems.push("no command in [test]: nothing shows that it works".to_owned());
    }
    // Every artifact comes from the repository of the project, or from the package registry
    // it publishes its sources to.
    let binaries = formula.binaries.iter().map(|b| b.url.as_str());
    let source = formula.source.as_ref().and_then(|s| s.url.as_deref());
    let mut seen = Vec::new();
    for url in binaries.chain(source) {
        if seen.contains(&url) {
            continue;
        }
        seen.push(url);
        if !url.starts_with("https://") {
            problems.push(format!("{url} is not an HTTPS address"));
            continue;
        }
        if package.repository.is_none() {
            continue;
        }
        match ferro_model::origin(url, package.repository.as_deref()) {
            origin if origin.is_declared() => {}
            Origin::Elsewhere(host) if hosts.get(&package.name) == Some(&host) => {}
            origin => problems.push(format!(
                "{url} comes from {origin} (the host of a vendor is allowed in {SETTINGS}, under [hosts])"
            )),
        }
    }
    problems
}

#[cfg(test)]
mod tests {
    use super::*;
    use ferro_testkit::TempDir;

    fn formula(change: impl Fn(String) -> String) -> Formula {
        let mut text = String::from(
            "schema = 1\n[package]\nname = \"tool\"\nversion = \"1.0.0\"\ndescription = \"A tool\"\nhomepage = \"https://example.org\"\nrepository = \"https://github.com/someone/tool\"\nlicense = \"MIT\"\n[platform]\nos = [\"macos\", \"linux\"]\narch = [\"x86_64\", \"aarch64\"]\n[install]\nbin = [\"tool\"]\n[test]\ncommands = [\"tool --version\"]\n",
        );
        for platform in Platform::ALL {
            text.push_str(&format!(
                "[[binary]]\nos = \"{}\"\narch = \"{}\"\nurl = \"https://github.com/someone/tool/releases/download/v1/{}.tar.gz\"\nsha256 = \"{}\"\n",
                platform.os,
                platform.arch,
                platform.to_string().replace(' ', "-"),
                "0".repeat(64)
            ));
        }
        ferro_formula::parse(&change(text), "tool.toml").unwrap()
    }

    /// One formula for each rule that does not follow it, and only it.
    #[test]
    fn each_rule_is_checked() {
        let none = BTreeMap::new();
        assert_eq!(problems(&formula(|text| text), &none), [""; 0]);
        let without = |line: &'static str| {
            formula(move |text| {
                assert!(text.contains(line), "{line}");
                text.replace(line, "")
            })
        };
        let elsewhere = "https://github.com/someone/tool/releases/download/v1/macos-x86_64.tar.gz";
        for (formula, said) in [
            (without("license = \"MIT\"\n"), "no package.license"),
            (
                without("homepage = \"https://example.org\"\n"),
                "no package.homepage",
            ),
            (
                without("repository = \"https://github.com/someone/tool\"\n"),
                "no package.repository",
            ),
            (
                without("[test]\ncommands = [\"tool --version\"]\n"),
                "no command in [test]",
            ),
            (
                formula(|text| {
                    let last = text.rfind("[[binary]]").unwrap();
                    text[..last].to_owned()
                }),
                "nothing to install on linux aarch64: no binary",
            ),
            (
                formula(|text| text.replace(elsewhere, "https://example.org/tool.tar.gz")),
                "https://example.org/tool.tar.gz comes from",
            ),
            (
                formula(|text| text.replace(elsewhere, "http://localhost/tool.tar.gz")),
                "http://localhost/tool.tar.gz is not an HTTPS address",
            ),
        ] {
            let found = problems(&formula, &none);
            assert_eq!(found.len(), 1, "{found:?}");
            assert!(found[0].starts_with(said), "{said}: {found:?}");
        }
        // The host of a vendor, for its package and no other.
        let mut vendor =
            formula(|text| text.replace("https://github.com/", "https://dl.example.org/"));
        vendor.package.repository = Some("https://github.com/someone/tool".to_owned());
        let hosts =
            |package: &str, host: &str| BTreeMap::from([(package.to_owned(), host.to_owned())]);
        assert_eq!(problems(&vendor, &hosts("tool", "dl.example.org")), [""; 0]);
        assert_eq!(
            problems(&vendor, &hosts("other", "dl.example.org")).len(),
            4
        );
        assert_eq!(problems(&vendor, &hosts("tool", "example.org")).len(), 4);
    }

    #[test]
    fn a_registry_says_whether_it_follows_the_rules() {
        let dir = TempDir::new("registry-settings");
        let read = |text: &str| {
            std::fs::write(dir.path().join(SETTINGS), text).unwrap();
            Settings::read(dir.path())
        };
        assert_eq!(Settings::read(dir.path()), Ok(Settings::default()));
        let plain = read("schema = 1\nname = \"mine\"\nlater = \"?\"\n").unwrap();
        assert_eq!(
            (plain.strict(), plain.name.as_deref()),
            (false, Some("mine"))
        );
        let strict = read("rules = \"strict\"\n[hosts]\ntool = \"dl.example.org\"\n").unwrap();
        assert!(strict.strict() && strict.hosts["tool"] == "dl.example.org");
        // Never taken for a registry that asks for nothing.
        assert!(
            read("rules = \"stric\"\n")
                .unwrap_err()
                .contains("is not known")
        );
        assert!(read("rules = 3").is_err());
    }
}
