//! Versions a registry withdraws: `formulas/<package>/<version>.withdrawn` in place of the
//! formula, or `all.withdrawn` for the whole package. The file says when and why, so that
//! those who have the version are told, and nobody is given it again.
//!
//! It is signed as the formulas are, by whoever signs those of its package, and gives no
//! other right: it is about one package, of its own registry. What it says is text of
//! others, shown to people who may act on it: it is cleaned when it is read, and refused
//! when it is signed. A FERRO that does not know these files sees a version that has gone.

use std::fs;
use std::path::Path;

use ferro_model::{Formula, PackageName, parse_date, parse_version};
use ferro_security::printable;
use serde::{Deserialize, Serialize};

use crate::TrustError;
use crate::manifest::{declared_delegation, files_of, io};

const SCHEMA: u32 = 1;
/// The version of a file that withdraws the whole package.
const ALL: &str = "*";
pub(crate) const EXTENSION: &str = "withdrawn";
/// The most characters of a reason.
const LONGEST: usize = 300;

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug, Default, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Severity {
    /// It does not work as it should.
    #[default]
    Broken,
    /// It harms who has it, or lets others do it.
    Dangerous,
}

impl Severity {
    pub fn as_str(self) -> &'static str {
        match self {
            Severity::Broken => "broken",
            Severity::Dangerous => "dangerous",
        }
    }
}

/// A version, or a package, that its registry withdrew.
#[derive(Clone, PartialEq, Eq, Debug, Serialize)]
pub struct Withdrawal {
    pub name: String,
    /// `*`: every version.
    pub version: String,
    pub date: String,
    pub severity: Severity,
    pub reason: String,
    /// The version to use in its place: one of this package that the registry offers.
    pub instead: Option<String>,
    /// The SHA-256 of what the formula gave, to know whether the same is published again.
    #[serde(skip)]
    pub artifacts: Vec<String>,
}

/// The file. What it does not know is ignored, so that later ones can say more.
#[derive(Serialize, Deserialize)]
struct Written {
    schema: u32,
    name: String,
    version: String,
    date: String,
    severity: String,
    reason: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    instead: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    artifacts: Vec<String>,
}

/// Whether a word is an address, or leads to one: nobody is sent anywhere by a withdrawal.
fn is_address(word: &str) -> bool {
    let word = word
        .trim_matches(|c: char| !c.is_alphanumeric())
        .to_lowercase();
    let host = |text: &str| {
        text.rsplit_once('.').is_some_and(|(name, end)| {
            !name.is_empty() && end.len() >= 2 && end.chars().all(char::is_alphabetic)
        })
    };
    word.contains("://")
        || word.starts_with("www.")
        || word.starts_with("mailto:")
        || word.split_once('/').is_some_and(|(start, _)| host(start))
        || word.rsplit_once('@').is_some_and(|(_, end)| host(end))
}

/// The reason as it is shown between quotes, whatever is in the file.
fn shown(reason: &str) -> String {
    let line = printable(reason, LONGEST * 2);
    let words = line.split(' ').map(|word| match is_address(word) {
        true => "(address left out)",
        false => word,
    });
    let line = words.collect::<Vec<_>>().join(" ").replace('"', "'");
    match printable(&line, LONGEST) {
        line if line.is_empty() => "no reason given".to_owned(),
        line => line,
    }
}

/// What is wrong with a reason about to be signed.
fn check_reason(reason: &str) -> Result<(), String> {
    if reason.trim().is_empty() {
        return Err("it needs a reason: those who have the version read it".to_owned());
    }
    if reason.chars().count() > LONGEST {
        return Err(format!("its reason has more than {LONGEST} characters"));
    }
    if reason.split_whitespace().any(is_address) {
        return Err(
            "its reason has an address: FERRO sends nobody anywhere, and would leave it out"
                .to_owned(),
        );
    }
    if shown(reason) != reason {
        return Err(
            "its reason must be one line of plain text, without `\"` nor characters that are not seen"
                .to_owned(),
        );
    }
    Ok(())
}

impl Withdrawal {
    fn parse(text: &str) -> Result<Written, String> {
        #[derive(Deserialize)]
        struct First {
            schema: u32,
        }
        let message = |e: toml::de::Error| e.message().to_owned();
        let first: First = toml::from_str(text).map_err(message)?;
        if first.schema != SCHEMA {
            return Err(format!("schema {} needs a newer ferro", first.schema));
        }
        let written: Written = toml::from_str(text).map_err(message)?;
        PackageName::new(&written.name).map_err(|e| e.to_string())?;
        if written.version != ALL {
            parse_version(&written.version).map_err(|e| e.to_string())?;
        }
        if parse_date(&written.date).map(ferro_model::format_date) != Some(written.date.clone()) {
            return Err(format!("`{}` is not a date", printable(&written.date, 40)));
        }
        Ok(written)
    }

    /// From the content of its file, where the text is made fit to be shown.
    pub fn read(text: &str) -> Result<Withdrawal, String> {
        let written = Withdrawal::parse(text)?;
        Ok(Withdrawal {
            name: written.name,
            version: written.version,
            date: written.date,
            // A word of a later FERRO: the worst is assumed.
            severity: match written.severity.as_str() {
                "broken" => Severity::Broken,
                _ => Severity::Dangerous,
            },
            reason: shown(&written.reason),
            instead: written
                .instead
                .filter(|version| parse_version(version).is_ok()),
            artifacts: written.artifacts,
        })
    }

    /// The same, for whoever is about to sign it as `path`: nothing is made good.
    pub(crate) fn check(text: &str, path: &str) -> Result<Withdrawal, String> {
        let written = Withdrawal::parse(text)?;
        let version = Some(written.version.as_str()).filter(|version| *version != ALL);
        let file = file_of(&written.name, version);
        if path.rsplit('/').next() != file.rsplit('/').next() {
            return Err(format!("what it withdraws is written in {file}"));
        }
        if !["broken", "dangerous"].contains(&written.severity.as_str()) {
            return Err("its severity must be `broken` or `dangerous`".to_owned());
        }
        check_reason(&written.reason)?;
        if let Some(instead) = &written.instead {
            parse_version(instead).map_err(|e| e.to_string())?;
        }
        Withdrawal::read(text)
    }

    /// Whether it is about the whole package.
    pub fn is_whole(&self) -> bool {
        self.version == ALL
    }

    /// Whether it is about this version of `name`.
    pub fn covers(&self, name: &str, version: &str) -> bool {
        self.name == name
            && (self.is_whole()
                || self.version == version
                || matches!(
                    (parse_version(&self.version), parse_version(version)),
                    (Ok(a), Ok(b)) if a == b
                ))
    }

    pub fn covers_formula(&self, formula: &Formula) -> bool {
        self.covers(&formula.package.name, &formula.package.version)
    }

    /// What happened, to follow the name of the package: who, what, when, why.
    pub fn told(&self, registry: &str) -> String {
        match self.is_whole() {
            true => self.told_of(registry, "it"),
            false => self.told_of(registry, &self.version),
        }
    }

    /// The same, with other words for the version.
    pub fn told_of(&self, registry: &str, what: &str) -> String {
        let instead = self.instead.as_ref();
        let instead = instead.map(|version| format!("; use {version} instead"));
        format!(
            "registry `{registry}` withdrew {what} on {} as {}: \"{}\"{}",
            self.date,
            self.severity.as_str(),
            self.reason,
            instead.unwrap_or_default()
        )
    }
}

/// The SHA-256 of all that a formula gives.
pub fn artifacts(formula: &Formula) -> Vec<String> {
    let source = formula.source.iter().filter_map(|s| s.sha256.as_deref());
    let binaries = formula.binaries.iter().map(|b| b.sha256.as_str());
    let mut all: Vec<String> = source
        .chain(binaries)
        .map(str::to_ascii_lowercase)
        .collect();
    all.sort();
    all.dedup();
    all
}

/// Takes away what is withdrawn from `formulas`, then keeps the advice of `withdrawals`
/// only where it names a version of the package that can be had here.
pub(crate) fn apply(formulas: &mut Vec<Formula>, withdrawals: &mut [Withdrawal]) {
    formulas.retain(|formula| !withdrawals.iter().any(|w| w.covers_formula(formula)));
    for withdrawal in withdrawals {
        let offered = |version: &String| {
            formulas.iter().any(|formula| {
                formula.package.name == withdrawal.name && formula.package.version == *version
            })
        };
        withdrawal.instead = withdrawal.instead.take().filter(offered);
    }
}

/// What `ferro tap withdraw` did.
#[derive(Clone, PartialEq, Eq, Debug, Serialize)]
pub struct Withdrew {
    pub withdrawal: Withdrawal,
    /// The file written, from the registry's root.
    pub file: String,
    /// The formulas it takes the place of.
    pub removed: Vec<String>,
    /// The delegation whose keys sign for this package.
    pub delegation: Option<String>,
}

/// What to withdraw: a version of a package of a registry, or all of them.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Request<'a> {
    pub name: &'a str,
    /// `None`: the whole package.
    pub version: Option<&'a str>,
    pub severity: Severity,
    pub reason: &'a str,
    pub instead: Option<&'a str>,
}

/// The formulas of `name` in a registry being written, by their file.
fn formulas_of(directory: &Path, name: &str) -> Result<Vec<(String, Formula)>, TrustError> {
    let files = files_of(directory)?;
    let formulas = files
        .into_iter()
        .filter(|(path, _)| crate::is_formula(path));
    Ok(formulas
        .filter_map(|(path, file)| Some((path, ferro_formula::load(&file).ok()?)))
        .filter(|(_, formula)| formula.package.name == name)
        .collect())
}

/// Puts a withdrawal in place of the formulas it is about, in the registry in `directory`.
/// It counts once the registry is signed again, like any change.
pub fn withdraw(directory: &Path, what: &Request<'_>, now: i64) -> Result<Withdrew, TrustError> {
    let refused = |problem: String| TrustError::Withdrawal(problem);
    if !crate::is_registry(directory) {
        return Err(TrustError::NotARegistry(directory.display().to_string()));
    }
    let name = PackageName::new(what.name).map_err(|e| refused(e.to_string()))?;
    let name = name.as_str();
    let formulas = formulas_of(directory, name)?;
    let mut written = Written {
        schema: SCHEMA,
        name: name.to_owned(),
        version: what.version.unwrap_or(ALL).to_owned(),
        date: ferro_model::format_date(now),
        severity: what.severity.as_str().to_owned(),
        reason: what.reason.to_owned(),
        instead: what.instead.map(str::to_owned),
        artifacts: Vec::new(),
    };
    let text = |written: &Written| {
        toml::to_string(written).map_err(|e| TrustError::Withdrawal(e.to_string()))
    };
    if let Some(version) = what.version {
        parse_version(version).map_err(|e| refused(e.to_string()))?;
    }
    let file = file_of(name, what.version);
    let withdrawal = Withdrawal::check(&text(&written)?, &file).map_err(refused)?;
    let (gone, stay): (Vec<_>, Vec<_>) = formulas
        .into_iter()
        .partition(|(_, formula)| withdrawal.covers_formula(formula));
    let offered = stay.iter().map(|(_, f)| f.package.version.as_str());
    let offered: Vec<&str> = offered.collect();
    if let Some(instead) = what.instead
        && !offered.contains(&instead)
    {
        return Err(refused(format!(
            "`{instead}` cannot be used instead: the registry offers no such version of {name} once this is done ({})",
            match offered.is_empty() {
                true => "none is left".to_owned(),
                false => offered.join(", "),
            }
        )));
    }
    if what.version.is_some() {
        // What was published, to tell it from something else under the same number.
        written.artifacts = gone.iter().flat_map(|(_, f)| artifacts(f)).collect();
    }
    let path = directory.join(&file);
    let folder = directory.join("formulas").join(name);
    fs::create_dir_all(&folder).map_err(|e| io("create", &folder, e))?;
    let content = format!(
        "# Written by `ferro tap withdraw`: `ferro tap withdraw --undo` takes it back.\n{}",
        text(&written)?
    );
    fs::write(&path, content).map_err(|e| io("write", &path, e))?;
    let mut removed = Vec::new();
    for (formula, _) in gone {
        let there = directory.join(&formula);
        fs::remove_file(&there).map_err(|e| io("remove", &there, e))?;
        removed.push(formula);
    }
    Ok(Withdrew {
        withdrawal,
        file,
        removed,
        delegation: declared_delegation(directory, name),
    })
}

/// Whether `version` of `name` is withdrawn in the directory of the formula `file`.
pub fn beside(file: &Path, name: &str, version: &str) -> Option<Withdrawal> {
    let files = crate::read_sorted(file.parent()?);
    files
        .iter()
        .filter(|file| file.extension().is_some_and(|e| e == EXTENSION))
        .filter_map(|file| Withdrawal::read(&fs::read_to_string(file).ok()?).ok())
        .find(|withdrawal| withdrawal.covers(name, version))
}

fn file_of(name: &str, version: Option<&str>) -> String {
    let version = version.unwrap_or("all");
    format!("formulas/{name}/{version}.{EXTENSION}")
}

/// Takes a withdrawal back: its file goes; the formula has to be put back. Returns the
/// file removed.
pub fn undo(directory: &Path, name: &str, version: Option<&str>) -> Result<Withdrew, TrustError> {
    let refused = |problem: String| TrustError::Withdrawal(problem);
    let name = PackageName::new(name).map_err(|e| refused(e.to_string()))?;
    let name = name.as_str();
    let files = files_of(directory)?.into_iter();
    let mut withdrawals = files
        .filter(|(file, _)| crate::is_withdrawal(file))
        .filter_map(|(file, path)| {
            let withdrawal = Withdrawal::read(&fs::read_to_string(&path).ok()?).ok()?;
            Some((file, path, withdrawal))
        });
    let wanted = withdrawals.find(|(_, _, w)| match version {
        None => w.name == name && w.is_whole(),
        Some(version) => !w.is_whole() && w.covers(name, version),
    });
    let Some((file, path, withdrawal)) = wanted else {
        let what = version.map_or_else(|| name.to_owned(), |version| format!("{name}@{version}"));
        return Err(refused(format!("{what} is not withdrawn there")));
    };
    fs::remove_file(&path).map_err(|e| io("remove", &path, e))?;
    Ok(Withdrew {
        withdrawal,
        file,
        removed: Vec::new(),
        delegation: declared_delegation(directory, name),
    })
}

#[cfg(test)]
mod tests {
    use ferro_testkit::{TempDir, tool_formula};

    use super::*;
    use crate::manifest::{delegate, delegates, sign, sign_delegation};
    use crate::{KeySet, RegistrySet, Trust};
    use ferro_security::SecretKey;

    const NOW: i64 = 1_798_000_000;
    const DAY: i64 = 86_400;

    /// The registry `acme`, in a directory of registries.
    struct Acme(TempDir);

    impl Acme {
        fn new() -> Acme {
            let acme = Acme(TempDir::new("withdrawn"));
            for version in ["1.0.0", "1.1.0", "1.1.1"] {
                acme.formula("tool", version, 'a');
            }
            acme
        }

        fn path(&self) -> std::path::PathBuf {
            self.0.path().join("acme")
        }

        fn put(&self, file: &str, text: &str) {
            let file = self.path().join("formulas").join(file);
            fs::create_dir_all(file.parent().unwrap()).unwrap();
            fs::write(file, text).unwrap();
        }

        fn formula(&self, name: &str, version: &str, digest: char) {
            let url = format!("https://example.org/{name}-{version}.tar.gz");
            let digest = digest.to_string().repeat(64);
            let text = tool_formula(name, version, &url, &digest, &[]);
            self.put(&format!("{name}/{name}-{version}.toml"), &text);
        }

        fn load(&self, trust: &Trust) -> RegistrySet {
            RegistrySet::load_trusted(self.0.path(), trust)
        }
    }

    fn file(name: &str, version: &str, rest: &str) -> String {
        format!(
            "schema = 1\nname = \"{name}\"\nversion = \"{version}\"\ndate = \"2026-12-23\"\n{rest}"
        )
    }

    const WHY: &str = "severity = \"dangerous\"\nreason = \"it sends the environment away\"\n";

    fn request<'a>(version: Option<&'a str>, instead: Option<&'a str>) -> Request<'a> {
        Request {
            name: "tool",
            version,
            severity: Severity::Dangerous,
            reason: "it sends the environment away",
            instead,
        }
    }

    fn versions(set: &RegistrySet) -> Vec<String> {
        let ours = set.formulas().filter(|(registry, _)| *registry == "acme");
        ours.map(|(_, f)| format!("{} {}", f.package.name, f.package.version))
            .collect()
    }

    fn find(set: &RegistrySet, what: &str) -> String {
        match set.find(&ferro_model::PackageSpec::parse(what).unwrap()) {
            Ok(found) => found.formula.package.version,
            Err(error) => error.to_string(),
        }
    }

    #[test]
    fn a_withdrawal_takes_the_place_of_the_formula() {
        let acme = Acme::new();
        let done = withdraw(&acme.path(), &request(Some("1.1.0"), Some("1.1.1")), NOW).unwrap();
        assert_eq!(done.file, "formulas/tool/1.1.0.withdrawn");
        assert_eq!(done.removed, ["formulas/tool/tool-1.1.0.toml"]);
        assert!(!acme.path().join(&done.removed[0]).exists());
        let set = acme.load(&Trust::default());
        assert!(set.warnings().is_empty(), "{:?}", set.warnings());
        assert_eq!(versions(&set), ["tool 1.0.0", "tool 1.1.1"]);
        assert_eq!(
            find(&set, "tool@1.1.0"),
            "tool cannot be installed: registry `acme` withdrew 1.1.0 on 2026-12-23 as dangerous: \"it sends the environment away\"; use 1.1.1 instead"
        );
        // What it does not cover is found as before.
        assert_eq!(find(&set, "tool"), "1.1.1");
        assert_eq!(find(&set, "tool@1.1"), "1.1.1");
        assert!(find(&set, "tool@3").contains("no version matching"));

        // Taken back: its file goes, and nothing else changes.
        let undone = undo(&acme.path(), "tool", Some("1.1.0")).unwrap();
        assert_eq!(undone.file, done.file);
        assert!(!acme.path().join(&done.file).exists());
        let nothing = undo(&acme.path(), "tool", Some("1.1.0")).unwrap_err();
        assert_eq!(nothing.to_string(), "tool@1.1.0 is not withdrawn there");
    }

    #[test]
    fn a_whole_package_is_withdrawn() {
        let acme = Acme::new();
        acme.formula("other", "2.0.0", 'b');
        let done = withdraw(&acme.path(), &request(None, None), NOW).unwrap();
        assert_eq!(done.file, "formulas/tool/all.withdrawn");
        assert_eq!(done.removed.len(), 3);
        let set = acme.load(&Trust::default());
        assert_eq!(versions(&set), ["other 2.0.0"]);
        for what in ["tool", "tool@1.0.0", "acme/tool"] {
            let why = find(&set, what);
            assert!(why.contains("`acme` withdrew it on 2026-12-23"), "{why}");
        }
        assert!(set.withdrawn("acme", "tool", "7.0.0").is_some());
        assert!(set.withdrawn("acme", "other", "2.0.0").is_none());
        // Of that registry only.
        assert!(set.withdrawn("official", "tool", "1.0.0").is_none());
    }

    #[test]
    fn a_withdrawal_wins_over_the_formula_left_beside_it() {
        let acme = Acme::new();
        acme.put("tool/1.1.0.withdrawn", &file("tool", "1.1.0", WHY));
        let set = acme.load(&Trust::default());
        assert_eq!(versions(&set), ["tool 1.0.0", "tool 1.1.1"]);
    }

    /// `instead` leads to a version of the package that the registry has, or nowhere.
    #[test]
    fn the_version_to_use_instead_is_one_that_is_offered() {
        let instead = |version: &str| {
            let acme = Acme::new();
            acme.formula("other", "9.0.0", 'b');
            let text = format!("{WHY}instead = \"{version}\"\n");
            acme.put("tool/1.1.0.withdrawn", &file("tool", "1.1.0", &text));
            let set = acme.load(&Trust::default());
            let withdrawal = set.withdrawn("acme", "tool", "1.1.0").unwrap();
            let refused = withdraw(&acme.path(), &request(Some("1.1.0"), Some(version)), NOW);
            assert_eq!(refused.is_ok(), withdrawal.instead.is_some(), "{refused:?}");
            withdrawal.instead.clone()
        };
        assert_eq!(instead("1.0.0").as_deref(), Some("1.0.0"));
        // Another package's, the withdrawn one, none at all, something else.
        for version in ["9.0.0", "1.1.0", "4.0.0", "https://example.org", "other/1"] {
            assert_eq!(instead(version), None, "{version}");
        }
    }

    #[test]
    fn the_text_of_others_is_cleaned_when_it_is_read() {
        let reason = |text: &str| {
            let text = format!("severity = \"broken\"\nreason = \"{text}\"\n");
            Withdrawal::read(&file("tool", "1.1.0", &text))
                .unwrap()
                .reason
        };
        assert_eq!(reason("it\\u001b[31m\\r\\nfails\\u202e"), "it [31m fails");
        assert_eq!(reason(" \\u200b "), "no reason given");
        assert_eq!(reason(&"a".repeat(5_000)).chars().count(), LONGEST);
        assert_eq!(reason("a \\\"b\\\""), "a 'b'");
        for address in [
            "https://example.org/x",
            "(HTTP://example.org)",
            "www.example.org",
            "example.org/fix.sh",
            "me@example.org",
            "mailto:me",
        ] {
            assert_eq!(
                reason(&format!("get {address} now")),
                "get (address left out) now",
                "{address}"
            );
        }
        // Hidden by a character that is not seen.
        assert_eq!(
            reason("get https:\\u200b//example.org/x now"),
            "get https: (address left out) now"
        );
        // What only looks like one stays.
        for text in [
            "reads and/or writes ~/.ssh/config",
            "fails on node.js 22.1",
            "1.2/1.3",
        ] {
            assert_eq!(reason(text), text);
        }
    }

    #[test]
    fn a_later_file_is_read_as_far_as_it_can_be() {
        let later = "severity = \"catastrophic\"\nreason = \"x\"\nadvisory = 4\n";
        let read = Withdrawal::read(&file("tool", "1.1.0", later)).unwrap();
        assert_eq!(read.severity, Severity::Dangerous, "the worst is assumed");
        let newer = file("tool", "1.1.0", WHY).replace("schema = 1", "schema = 2");
        assert!(
            Withdrawal::read(&newer)
                .unwrap_err()
                .contains("newer ferro")
        );

        // One that cannot be read is said, and the registry is used all the same.
        let acme = Acme::new();
        acme.put("tool/1.1.0.withdrawn", &newer);
        acme.put("tool/1.0.0.withdrawn", "?");
        let set = acme.load(&Trust::default());
        assert_eq!(set.warnings().len(), 2);
        assert_eq!(versions(&set).len(), 3);
        for bad in [
            file("../tool", "1.1.0", WHY),
            file("tool", "1.1.0/..", WHY),
            file("tool", "1.1.0", WHY).replace("2026-12-23", "tomorrow"),
        ] {
            assert!(Withdrawal::read(&bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn what_is_wrong_is_refused_when_it_is_signed() {
        let key = SecretKey::generate().unwrap();
        let problem = |name: &str, text: &str| {
            let acme = Acme::new();
            fs::remove_file(acme.path().join("formulas/tool/tool-1.1.0.toml")).unwrap();
            acme.put(name, text);
            match sign(&acme.path(), &key, 30, NOW) {
                Ok(_) => String::new(),
                Err(TrustError::Formulas(problems)) => problems.join("\n"),
                Err(other) => panic!("{other}"),
            }
        };
        let place = "tool/1.1.0.withdrawn";
        let good = file("tool", "1.1.0", &format!("{WHY}instead = \"1.1.1\"\n"));
        assert_eq!(problem(place, &good), "");
        let said = |from: &str, to: &str| problem(place, &good.replace(from, to));
        let reason = "it sends the environment away";
        assert!(said(reason, "").contains("needs a reason"));
        assert!(said(reason, &"a".repeat(301)).contains("more than 300"));
        assert!(said(reason, "see https://example.org").contains("an address"));
        assert!(said(reason, "a\\u001b[31mb").contains("one line of plain text"));
        assert!(said("\"dangerous\"", "\"bad\"").contains("`broken` or `dangerous`"));
        assert!(said("instead = \"1.1.1\"", "instead = \"3.0.0\"").contains("no such version"));
        assert!(said("version = \"1.1.0\"", "version = \"1.2.0\"").contains("1.2.0.withdrawn"));
        // The formula is still there.
        let both = file("tool", "1.0.0", WHY);
        let both = problem("tool/1.0.0.withdrawn", &both);
        assert!(both.contains("tool-1.0.0.toml is withdrawn by"), "{both}");
    }

    /// Only who signs for a package withdraws it, and its place says which one it is.
    #[test]
    fn a_delegate_withdraws_its_packages_only() {
        let (root, team) = (
            SecretKey::generate().unwrap(),
            SecretKey::generate().unwrap(),
        );
        let acme = Acme::new();
        acme.formula("libz", "1.0.0", 'b');
        acme.formula("libz", "1.1.0", 'c');
        let path = acme.path();
        let (to, packages) = (KeySet::from(team.public()), vec!["lib*".to_owned()]);
        delegate(&path, &root, "team", &to, packages, None, 30, NOW).unwrap();
        assert!(delegates(&path));
        let trust = Trust {
            keys: [("acme".to_owned(), (KeySet::from(root.public()), 0))].into(),
            now: NOW,
            ..Trust::default()
        };
        let libz = Request {
            name: "libz",
            ..request(Some("1.1.0"), None)
        };
        let done = withdraw(&path, &libz, NOW).unwrap();
        assert_eq!(done.delegation.as_deref(), Some("team"));
        assert_eq!(
            withdraw(&path, &request(Some("1.1.0"), None), NOW)
                .unwrap()
                .delegation,
            None
        );

        // Not signed by the delegate: the keys of the registry do not speak for it.
        sign(&path, &root, 30, NOW).unwrap();
        let set = acme.load(&trust);
        assert!(set.warnings()[0].contains("is not used"), "{set:?}");
        assert_eq!(versions(&set).len(), 0);

        sign_delegation(&path, &team, "team", 30, NOW).unwrap();
        let set = acme.load(&trust);
        assert!(set.warnings().is_empty(), "{:?}", set.warnings());
        assert_eq!(versions(&set), ["libz 1.0.0", "tool 1.0.0", "tool 1.1.1"]);

        // The delegate puts the withdrawal of another package among its own.
        acme.put("libz/1.1.1.withdrawn", &file("tool", "1.1.1", WHY));
        let refused = sign_delegation(&path, &team, "team", 30, NOW).unwrap_err();
        assert!(refused.to_string().contains("belongs in formulas/tool/"));
        // Signed all the same, by another program.
        let read = crate::read_registry(&path, true);
        assert_eq!(read.withdrawals.len(), 2);
        assert!(read.warnings[0].contains("the withdrawal of `tool` in the directory of `libz`"));
        assert!(read.formulas.iter().any(|f| f.package.version == "1.1.1"));
        // Where nothing is delegated, one key signs for all.
        assert_eq!(crate::read_registry(&path, false).withdrawals.len(), 3);
    }

    /// A mirror that is no longer refreshed does not make a version good again.
    #[test]
    fn what_an_expired_registry_withdrew_stays_so() {
        let (key, other) = (
            SecretKey::generate().unwrap(),
            SecretKey::generate().unwrap(),
        );
        let acme = Acme::new();
        withdraw(&acme.path(), &request(Some("1.1.0"), None), NOW).unwrap();
        sign(&acme.path(), &key, 30, NOW).unwrap();
        let load = |key: &SecretKey, now| {
            acme.load(&Trust {
                keys: [("acme".to_owned(), (KeySet::from(key.public()), 0))].into(),
                now,
                ..Trust::default()
            })
        };
        let late = load(&key, NOW + 31 * DAY);
        assert_eq!(versions(&late).len(), 0);
        assert!(late.warnings()[0].contains("expired"));
        assert!(late.withdrawn("acme", "tool", "1.1.0").is_some());
        // Nothing of a registry whose signature does not hold is believed.
        let forged = load(&other, NOW);
        assert!(forged.withdrawn("acme", "tool", "1.1.0").is_none());
    }

    /// A directory of the user named `official` adds formulas: it withdraws nothing of
    /// FERRO's own registry.
    #[test]
    fn nothing_local_withdraws_from_the_official_registry() {
        let dir = TempDir::new("withdrawn-official");
        let jq = dir.path().join("official/formulas/jq");
        fs::create_dir_all(&jq).unwrap();
        fs::write(jq.join("all.withdrawn"), file("jq", "*", WHY)).unwrap();
        let set = RegistrySet::load(dir.path());
        let official = RegistrySet::official();
        assert_eq!(set.withdrawals().count(), official.withdrawals().count());
        assert_eq!(find(&set, "jq"), find(&official, "jq"));
    }
}
