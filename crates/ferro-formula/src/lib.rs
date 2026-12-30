//! Loading and validating formulas (FFM, the Ferro Formula Manifest).
//!
//! A formula is read strictly (an unknown field is an error, so a typo is caught),
//! then checked as a whole before anything is installed from it: names, versions,
//! addresses, digests, platforms and paths.

use std::collections::HashSet;
use std::path::{Component, Path};

use ferro_model::{
    ArchiveFormat, Dependency, FORMULA_SCHEMA, Formula, PackageName, Platform, SourceKind,
    parse_version,
};
use ferro_security::{Sha256Hex, check_url};

#[derive(Debug, thiserror::Error)]
pub enum FormulaError {
    #[error("cannot read the formula {path}: {source}")]
    Read {
        path: String,
        #[source]
        source: std::io::Error,
    },
    #[error("{origin} is not a valid formula: {message}")]
    Parse { origin: String, message: String },
    #[error("the formula {origin} has {} problem(s):\n{}", problems.len(), bullet_list(problems))]
    Invalid {
        origin: String,
        problems: Vec<String>,
    },
}

fn bullet_list(problems: &[String]) -> String {
    problems
        .iter()
        .map(|p| format!("  - {p}"))
        .collect::<Vec<_>>()
        .join("\n")
}

/// Reads a formula from its text and checks it. `origin` names it in messages.
pub fn parse(text: &str, origin: &str) -> Result<Formula, FormulaError> {
    read(text, origin, true)
}

/// Reads the formula of what is installed already, or was. It was agreed to, maybe by a FERRO
/// that did not refuse the texts a terminal obeys: refused now, its package could not be
/// changed any more.
pub fn parse_kept(text: &str, origin: &str) -> Result<Formula, FormulaError> {
    read(text, origin, false)
}

fn read(text: &str, origin: &str, new: bool) -> Result<Formula, FormulaError> {
    let formula: Formula = toml::from_str(text).map_err(|e| FormulaError::Parse {
        origin: origin.to_owned(),
        message: match e.span() {
            Some(span) => format!("line {}: {}", line_of(text, span.start), e.message()),
            None => e.message().to_owned(),
        },
    })?;
    let mut problems = problems(&formula);
    // Only a text written in one of these ways can hold one.
    let odd = text.contains('\\')
        || text.contains("\"\"\"")
        || text.contains("'''")
        || text.contains(turns);
    if new && odd {
        problems.extend(unshowable(text));
    }
    if problems.is_empty() {
        Ok(formula)
    } else {
        Err(FormulaError::Invalid {
            origin: origin.to_owned(),
            problems,
        })
    }
}

/// What moves the cursor of a terminal or turns the text around: what is shown before somebody
/// agrees would not be what is there.
fn turns(c: char) -> bool {
    c.is_control() && !matches!(c, '\n' | '\r' | '\t')
        || matches!(c, '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
}

/// The texts of a formula that cannot be shown as they are. Commands can have several lines;
/// what a file of the package holds is its own matter.
fn unshowable(text: &str) -> Vec<String> {
    fn look(key: &str, value: &toml::Value, found: &mut Vec<String>) {
        match value {
            toml::Value::String(text) => {
                let several = matches!(key.rsplit('.').next(), Some("command" | "commands"));
                let refused = |c| turns(c) || c == '\r' || !several && c == '\n';
                if text.contains(refused) {
                    found.push(format!(
                        "{key}: it holds a character that a terminal obeys instead of showing it"
                    ));
                }
            }
            toml::Value::Array(values) => values.iter().for_each(|value| look(key, value, found)),
            toml::Value::Table(table) => {
                for (name, value) in table.iter().filter(|(name, _)| *name != "text") {
                    let name = name.escape_debug();
                    let key = match key {
                        "" => name.to_string(),
                        key => format!("{key}.{name}"),
                    };
                    look(&key, value, found);
                }
            }
            _ => {}
        }
    }
    let mut found = Vec::new();
    if let Ok(table) = text.parse::<toml::Table>() {
        look("", &toml::Value::Table(table), &mut found);
    }
    found
}

fn line_of(text: &str, offset: usize) -> usize {
    text[..offset.min(text.len())].matches('\n').count() + 1
}

/// Reads and checks a formula file.
pub fn load(path: &Path) -> Result<Formula, FormulaError> {
    let shown = path.display().to_string();
    let text = std::fs::read_to_string(path).map_err(|source| FormulaError::Read {
        path: shown.clone(),
        source,
    })?;
    parse(&text, &shown)
}

/// The formula as TOML, the way it is stored with an installed package.
/// A new formula to fill in (`ferro formula new`): every section, with what to
/// replace marked. It is refused by the checks until it is filled in.
pub fn template(name: &str, version: &str) -> String {
    format!(
        r#"# A FERRO formula (FFM, schema 1). Fill in what is marked, then check it with
# `ferro formula check {name}.toml`. Reference: docs/formulas/README.md
schema = 1

[package]
name = "{name}"
version = "{version}"
description = "REPLACE: one line saying what {name} does"
homepage = "https://example.org/{name}"
# Where its releases are: `ferro formula bump` follows them.
# repository = "https://github.com/someone/{name}"
license = "MIT"
categories = ["cli"]

[platform]
os = ["macos", "linux"]
arch = ["x86_64", "aarch64"]

[dependencies]
packages = []

# One precompiled artifact per platform: `ferro formula digest <file or address>`
# gives its SHA-256. Remove the platforms without one: a build from source is used
# there, when [source] and [build] are filled in.
[[binary]]
os = "linux"
arch = "x86_64"
url = "https://example.org/{name}-{version}-x86_64-linux.tar.gz"
sha256 = "REPLACE_WITH_VERIFIED_HASH"
strip_components = 1

[[binary]]
os = "linux"
arch = "aarch64"
url = "https://example.org/{name}-{version}-aarch64-linux.tar.gz"
sha256 = "REPLACE_WITH_VERIFIED_HASH"
strip_components = 1

[[binary]]
os = "macos"
arch = "x86_64"
url = "https://example.org/{name}-{version}-x86_64-macos.tar.gz"
sha256 = "REPLACE_WITH_VERIFIED_HASH"
strip_components = 1

[[binary]]
os = "macos"
arch = "aarch64"
url = "https://example.org/{name}-{version}-aarch64-macos.tar.gz"
sha256 = "REPLACE_WITH_VERIFIED_HASH"
strip_components = 1

# To build from source where there is no binary (remove if there is always one):
# [source]
# type = "archive"
# url = "https://example.org/{name}-{version}.tar.gz"
# sha256 = "REPLACE_WITH_VERIFIED_HASH"
#
# [build]
# system = "cargo"   # cargo, make, cmake, meson or custom (with command = "...")

[install]
# artifacts = ["target/release/{name}"]   # with [build]: what the build produces
bin = ["{name}"]

[test]
commands = ["{name} --version"]
"#
    )
}

pub fn to_toml(formula: &Formula) -> String {
    toml::to_string_pretty(formula).unwrap_or_default()
}

/// Everything that is wrong with a formula; empty when it can be used.
pub fn problems(formula: &Formula) -> Vec<String> {
    let mut problems = Vec::new();
    let mut problem = |text: String| problems.push(text);

    if formula.schema != FORMULA_SCHEMA {
        problem(format!(
            "schema {} is not supported: this FERRO reads schema {FORMULA_SCHEMA}",
            formula.schema
        ));
    }
    let package = &formula.package;
    if let Err(e) = PackageName::new(&package.name) {
        problem(format!("package.name: {e}"));
    }
    if let Err(e) = parse_version(&package.version) {
        problem(format!("package.version: {e}"));
    }
    if package.description.trim().is_empty() {
        problem("package.description is empty".to_owned());
    } else if package.description.contains("REPLACE") {
        problem(
            "package.description is still the one of the template: say what the package does"
                .to_owned(),
        );
    }
    if let Some(homepage) = &package.homepage
        && let Err(e) = check_url(homepage)
    {
        problem(format!("package.homepage: {e}"));
    }
    if let Some(repository) = &package.repository
        && let Err(e) = check_url(repository)
    {
        problem(format!("package.repository: {e}"));
    }

    if formula.platform.os.is_empty() || formula.platform.arch.is_empty() {
        problem("platform.os and platform.arch must each name at least one value".to_owned());
    }

    let mut seen = HashSet::new();
    for dependency in &formula.dependencies.packages {
        match Dependency::parse(dependency) {
            Err(e) => problem(format!("dependencies.packages: {e}")),
            Ok(parsed) if parsed.name.as_str() == package.name => {
                problem("dependencies.packages: a package cannot depend on itself".to_owned());
            }
            Ok(parsed) if !seen.insert(parsed.name.clone()) => {
                problem(format!(
                    "dependencies.packages: `{}` is listed twice",
                    parsed.name
                ));
            }
            Ok(_) => {}
        }
    }

    if formula.binaries.is_empty() && formula.source.is_none() {
        problem(
            "the formula has neither a [[binary]] nor a [source]: nothing to install".to_owned(),
        );
    } else if formula.binaries.is_empty() && formula.build.is_none() {
        problem(
            "the formula has a [source] but no [build] and no [[binary]]: nothing to install"
                .to_owned(),
        );
    }
    let mut platforms: HashSet<Platform> = HashSet::new();
    for binary in &formula.binaries {
        let platform = binary.platform();
        let label = format!("binary for {platform}");
        if !formula.platform.supports(platform) {
            problem(format!("{label}: this platform is not in [platform]"));
        }
        if !platforms.insert(platform) {
            problem(format!("{label}: there are several"));
        }
        if let Err(e) = check_url(&binary.url) {
            problem(format!("{label}: {e}"));
        }
        if let Some(Err(e)) = binary.attestation.as_deref().map(check_url) {
            problem(format!("{label}: attestation: {e}"));
        }
        if let Err(e) = Sha256Hex::parse(&binary.sha256) {
            problem(format!("{label}: {e}"));
        }
        match binary.format() {
            None => problem(format!(
                "{label}: the format cannot be told from the address: add `format` (tar.gz, tar.xz, zip or binary)"
            )),
            Some(ArchiveFormat::Binary) => {
                // The other names of a program that acts by its name are links beside it.
                let directory = |bin: &String| Path::new(bin).parent().map(Path::to_path_buf);
                let bins = &formula.install.bin;
                if bins
                    .windows(2)
                    .any(|pair| directory(&pair[0]) != directory(&pair[1]))
                {
                    problem(format!(
                        "{label}: the names of a bare executable in install.bin must be in the same directory"
                    ));
                }
                if binary.strip_components != 0 {
                    problem(format!(
                        "{label}: strip_components has no meaning for a bare executable"
                    ));
                }
            }
            Some(_) => {}
        }
    }

    if let Some(source) = &formula.source {
        match source.kind {
            SourceKind::Archive | SourceKind::Binary | SourceKind::Git => match &source.url {
                None => problem("source.url is missing".to_owned()),
                Some(url) => {
                    if let Err(e) = check_url(url) {
                        problem(format!("source.url: {e}"));
                    }
                }
            },
            SourceKind::Cargo | SourceKind::Local => {}
        }
        if let Some(Err(e)) = source.attestation.as_deref().map(check_url) {
            problem(format!("source.attestation: {e}"));
        }
        if matches!(source.kind, SourceKind::Archive | SourceKind::Binary) {
            match &source.sha256 {
                None => problem("source.sha256 is missing".to_owned()),
                Some(digest) => {
                    if let Err(e) = Sha256Hex::parse(digest) {
                        problem(format!("source.sha256: {e}"));
                    }
                }
            }
        }
    }

    if let Some(build) = &formula.build {
        build_problems(formula, build, &mut problem);
    }

    if formula.install.bin.is_empty() {
        problem("install.bin is empty: the package would put no command on the PATH".to_owned());
    }
    let mut commands = HashSet::new();
    for bin in &formula.install.bin {
        match command_name(bin) {
            None => problem(format!(
                "install.bin: `{bin}` must be a path inside the package (no `..`, not absolute)"
            )),
            Some(name) if !commands.insert(name.to_owned()) => {
                problem(format!("install.bin: the command `{name}` is listed twice"));
            }
            Some(_) => {}
        }
    }
    file_problems(formula, &mut problem);
    if let Some(service) = &formula.service {
        match service.command.first() {
            None => problem("service.command is empty: what does the service run?".to_owned()),
            Some(program) if !commands.contains(program.as_str()) => problem(format!(
                "service.command: `{program}` is not one of the commands of install.bin"
            )),
            Some(_) => {}
        }
        if !ferro_model::Service::RESTARTS.contains(&service.restart.as_str()) {
            problem(format!(
                "service.restart: `{}` is not one of on-failure, always, never",
                service.restart
            ));
        }
        for name in service.environment.keys() {
            let valid = !name.is_empty()
                && !name.starts_with(|c: char| c.is_ascii_digit())
                && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_');
            if !valid {
                problem(format!(
                    "service.environment: `{name}` is not a variable name"
                ));
            }
        }
        if service
            .command
            .iter()
            .chain(service.environment.values())
            .any(|text| text.contains(['\n', '\r', '\0']))
        {
            problem("service: a command or a value holds a line break".to_owned());
        }
    }
    problems
}

/// The largest text a formula adds to its package.
const LARGEST_TEXT: usize = 16 * 1024;

/// What is wrong with the `[[install.file]]` of a formula.
fn file_problems(formula: &Formula, problem: &mut impl FnMut(String)) {
    // As one name on a disk that ignores case.
    let place = |path: &str| {
        let parts = Path::new(path).components();
        parts
            .collect::<std::path::PathBuf>()
            .display()
            .to_string()
            .to_lowercase()
    };
    let commands: HashSet<String> = formula.install.bin.iter().map(|bin| place(bin)).collect();
    let mut seen = HashSet::new();
    for file in &formula.install.files {
        let path = &file.path;
        // Written in one way only, as it is shown and compared.
        let normal = path.split('/').all(|part| !part.is_empty() && part != ".");
        let plain = ferro_security::printable(path, 1024) == *path;
        if !is_inside(path) || !normal || !plain {
            problem(format!(
                "install.file: `{}` must be a path inside the package, written plainly (no `..`, `.` nor `//`, not absolute)",
                path.escape_debug()
            ));
        } else if commands.contains(&place(path)) {
            problem(format!(
                "install.file: `{path}` is a command of the package: a text cannot be one"
            ));
        } else if !seen.insert(place(path)) {
            problem(format!("install.file: `{path}` is there twice"));
        }
        if file.text.is_empty() || file.text.len() > LARGEST_TEXT {
            problem(format!(
                "install.file: the text of `{}` must have between 1 and {LARGEST_TEXT} bytes",
                path.escape_debug()
            ));
        }
    }
    if formula.build.is_some() && !formula.install.files.is_empty() {
        problem(
            "install.file: only for what is published ready to use: a [build] makes its own files"
                .to_owned(),
        );
    }
}

/// Whether `path` is relative and stays inside the package.
fn is_inside(path: &str) -> bool {
    let normal = |c| matches!(c, Component::Normal(_));
    !path.is_empty()
        && !path.ends_with('/')
        && !path.contains('\\')
        && Path::new(path).components().all(normal)
}

/// The build systems a formula can name.
pub const BUILD_SYSTEMS: [&str; 5] = ["cargo", "make", "cmake", "meson", "custom"];

/// What is wrong with the `[build]` of a formula.
fn build_problems(formula: &Formula, build: &ferro_model::Build, problem: &mut impl FnMut(String)) {
    if !BUILD_SYSTEMS.contains(&build.system.as_str()) {
        problem(format!(
            "build.system: `{}` is not a build system: use {}",
            build.system,
            BUILD_SYSTEMS.join(", ")
        ));
    }
    if build.system == "custom" && build.command.as_deref().is_none_or(|c| c.trim().is_empty()) {
        problem("build.command: a `custom` build needs a command".to_owned());
    }
    match &formula.source {
        None => problem("[build] needs a [source]: where the sources are".to_owned()),
        Some(source) if source.kind != SourceKind::Archive => problem(
            "source.type: only `archive` sources can be built for now (a .tar.gz, .tar.xz or .zip with its sha256)"
                .to_owned(),
        ),
        Some(source) => {
            if source.url.as_deref().is_some_and(|url| ArchiveFormat::from_url(url).is_none()) {
                problem("source.url: the archive format cannot be told from the address (.tar.gz, .tar.xz or .zip)".to_owned());
            }
        }
    }
    if formula.install.artifacts.is_empty() {
        problem("install.artifacts is empty: a build must say which files it produces".to_owned());
    }
    let mut produced = HashSet::new();
    for artifact in &formula.install.artifacts {
        match command_name(artifact) {
            Some(name) => {
                produced.insert(name.to_owned());
            }
            None => problem(format!(
                "install.artifacts: `{artifact}` must be a path inside the build directory (no `..`, not absolute)"
            )),
        }
    }
    // A built package holds its artifacts by file name: each command must be one.
    for bin in &formula.install.bin {
        if let Some(name) = command_name(bin)
            && !produced.contains(name)
        {
            problem(format!(
                "install.bin: the command `{name}` is not one of install.artifacts, so a build would not provide it"
            ));
        }
    }
}

/// The command a path of `install.bin` provides (its file name), when the path is a
/// safe one: relative, inside the package, with a name usable as a command.
pub fn command_name(bin: &str) -> Option<&str> {
    if !is_inside(bin) {
        return None;
    }
    let name = Path::new(bin).file_name()?.to_str()?;
    let safe = name
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '-' | '_' | '.'))
        && !name.starts_with(['.', '-']);
    safe.then_some(name)
}

#[cfg(test)]
mod tests {
    use ferro_model::{Arch, Os};

    use super::*;

    const DIGEST: &str = "54268ab4643c00a290a29b0086066d64b3f56236dd805ec64629a86f9bd29fd0";

    fn formula(change: impl FnOnce(&mut String)) -> Result<Formula, FormulaError> {
        let mut text = format!(
            r#"schema = 1

[package]
name = "ripgrep"
version = "16.0.0"
description = "Recursively search directories for a regex pattern"
homepage = "https://github.com/BurntSushi/ripgrep"
license = "Unlicense OR MIT"
categories = ["search", "cli"]

[platform]
os = ["macos", "linux"]
arch = ["x86_64", "aarch64"]

[dependencies]
packages = ["pcre2"]

[[binary]]
os = "linux"
arch = "x86_64"
url = "https://example.org/ripgrep-16.0.0-linux.tar.gz"
sha256 = "{DIGEST}"
strip_components = 1

[install]
bin = ["rg"]

[test]
commands = ["rg --version"]
"#
        );
        change(&mut text);
        parse(&text, "ripgrep.toml")
    }

    fn problems_of(change: impl FnOnce(&mut String)) -> String {
        match formula(change) {
            Err(error) => error.to_string(),
            Ok(_) => panic!("the formula should be refused"),
        }
    }

    /// What is shown before a build is what runs.
    #[test]
    fn a_text_that_moves_the_cursor_is_refused() {
        let built = |description: &str, command: &str| {
            let zeros = "0".repeat(64);
            format!(
                "schema = 1\n[package]\nname = \"tool\"\nversion = \"1.0.0\"\ndescription = \"{description}\"\n[platform]\nos = [\"linux\"]\narch = [\"x86_64\"]\n[source]\ntype = \"archive\"\nurl = \"https://example.org/t.tar.gz\"\nsha256 = \"{zeros}\"\n[build]\nsystem = \"custom\"\ncommand = \"{command}\"\n[install]\nartifacts = [\"tool\"]\nbin = [\"tool\"]\n"
            )
        };
        parse(&built("A tool ❤️ é", "make\\n\\tinstall"), "test").unwrap();
        // A tab moves nothing back.
        parse(&built("A\\ttool", "make"), "test").unwrap();
        for (description, command, key) in [
            ("a", "evil #\\r    $ make\\u001b[K", "build.command"),
            ("a\\u001b[2J", "make", "package.description"),
            ("a\\nSignature: valid", "make", "package.description"),
            ("a\\u202Eb", "make", "package.description"),
            ("a\u{202e}b", "make", "package.description"),
        ] {
            // What is installed already is read all the same.
            parse_kept(&built(description, command), "test").unwrap();
            let error = parse(&built(description, command), "test").unwrap_err();
            let said = format!("  - {key}: it holds a character that a terminal obeys");
            assert!(error.to_string().contains(&said), "{error}");
        }
    }

    #[test]
    fn the_template_reads_and_asks_to_be_filled_in() {
        let error = parse(&template("tool", "1.2.0"), "tool.toml").unwrap_err();
        let shown = error.to_string();
        assert!(matches!(error, FormulaError::Invalid { .. }), "{shown}");
        assert!(
            shown.contains("REPLACE") || shown.contains("sha256"),
            "{shown}"
        );
        // Filled in, it is a valid formula.
        let filled = template("tool", "1.2.0")
            .replace("REPLACE: one line saying what tool does", "A tool")
            .replace("REPLACE_WITH_VERIFIED_HASH", &"a".repeat(64));
        let formula = parse(&filled, "tool.toml").unwrap();
        assert_eq!(
            (formula.package.name.as_str(), formula.binaries.len()),
            ("tool", 4)
        );
    }

    #[test]
    fn services_are_checked() {
        let base = template("srv", "1.0.0")
            .replace("REPLACE: one line saying what srv does", "A server")
            .replace("REPLACE_WITH_VERIFIED_HASH", &"a".repeat(64));
        let good = format!(
            "{base}\n[service]\ncommand = [\"srv\", \"--port\", \"8080\"]\nenvironment = {{ SRV_MODE = \"prod\" }}\n"
        );
        let formula = parse(&good, "srv.toml").unwrap();
        let service = formula.service.unwrap();
        assert_eq!(
            (service.command.len(), service.restart.as_str()),
            (3, "on-failure")
        );
        let bad = format!(
            "{base}\n[service]\ncommand = [\"other\"]\nrestart = \"sometimes\"\nenvironment = {{ \"1X\" = \"a\" }}\n"
        );
        let shown = parse(&bad, "srv.toml").unwrap_err().to_string();
        assert!(
            shown.contains("not one of the commands")
                && shown.contains("sometimes")
                && shown.contains("1X"),
            "{shown}"
        );
    }

    #[test]
    fn a_complete_formula_is_read() {
        let formula = formula(|_| {}).unwrap();
        assert_eq!(formula.package.name, "ripgrep");
        assert_eq!(formula.dependencies.packages, ["pcre2"]);
        let linux = Platform::new(Os::Linux, Arch::X86_64);
        let binary = formula.binary_for(linux).unwrap();
        assert_eq!(binary.format(), Some(ArchiveFormat::TarGz));
        assert_eq!(binary.strip_components, 1);
        assert!(
            formula
                .binary_for(Platform::new(Os::Macos, Arch::Aarch64))
                .is_none()
        );
        // Written back, it reads the same.
        assert_eq!(parse(&to_toml(&formula), "again").unwrap(), formula);
    }

    #[test]
    fn typos_and_broken_toml_are_reported_with_their_line() {
        let error = problems_of(|t| *t = t.replace("homepage =", "homepge ="));
        assert!(
            error.contains("line 7") && error.contains("homepge"),
            "{error}"
        );
        let error = problems_of(|t| *t = t.replace("schema = 1", "schema = "));
        assert!(error.contains("not a valid formula"), "{error}");
        let error = problems_of(|t| *t = t.replace("os = \"linux\"", "os = \"windows\""));
        assert!(error.contains("line 19"), "{error}");
    }

    #[test]
    fn every_field_is_checked() {
        for (from, to, expected) in [
            ("schema = 1", "schema = 2", "schema 2 is not supported"),
            ("name = \"ripgrep\"", "name = \"Rip Grep\"", "package.name"),
            (
                "version = \"16.0.0\"",
                "version = \"latest\"",
                "package.version",
            ),
            (
                "description = \"Recursively search directories for a regex pattern\"",
                "description = \" \"",
                "package.description is empty",
            ),
            (
                "https://github.com",
                "http://github.com",
                "package.homepage",
            ),
            (
                "packages = [\"pcre2\"]",
                "packages = [\"ripgrep\"]",
                "depend on itself",
            ),
            (
                "packages = [\"pcre2\"]",
                "packages = [\"pcre2\", \"pcre2\"]",
                "listed twice",
            ),
            (
                "packages = [\"pcre2\"]",
                "packages = [\"../x\"]",
                "dependencies.packages",
            ),
            (
                "packages = [\"pcre2\"]",
                "packages = [\"pcre2\", \"pcre2 >= 10\"]",
                "listed twice",
            ),
            (
                "packages = [\"pcre2\"]",
                "packages = [\"pcre2 >= ten\"]",
                "not a dependency",
            ),
            (
                "packages = [\"pcre2\"]",
                "packages = [\"ripgrep >= 1\"]",
                "depend on itself",
            ),
            ("https://example.org", "http://example.org", "not secure"),
            (
                "https://example.org",
                "https://user:pw@example.org",
                "credentials",
            ),
            (DIGEST, "REPLACE_WITH_VERIFIED_HASH", "not a SHA-256 digest"),
            ("linux.tar.gz", "linux.bin", "format cannot be told"),
            (
                "arch = [\"x86_64\", \"aarch64\"]",
                "arch = [\"aarch64\"]",
                "not in [platform]",
            ),
            ("bin = [\"rg\"]", "bin = []", "install.bin is empty"),
            ("bin = [\"rg\"]", "bin = [\"../rg\"]", "inside the package"),
            (
                "bin = [\"rg\"]",
                "bin = [\"/usr/bin/rg\"]",
                "inside the package",
            ),
            (
                "bin = [\"rg\"]",
                "bin = [\"a/rg\", \"b/rg\"]",
                "listed twice",
            ),
        ] {
            let error = problems_of(|t| {
                assert!(t.contains(from), "{from}");
                *t = t.replace(from, to);
            });
            assert!(error.contains(expected), "{from} -> {to}: {error}");
        }
    }

    #[test]
    fn several_problems_are_reported_together() {
        let error = problems_of(|t| {
            *t = t
                .replace("version = \"16.0.0\"", "version = \"x\"")
                .replace(DIGEST, "abc");
        });
        assert!(error.contains("2 problem(s)"), "{error}");
    }

    #[test]
    fn a_bare_executable_has_its_names_in_one_directory() {
        let bare = |t: &mut String| {
            *t = t
                .replace("linux.tar.gz\"", "linux\"\nformat = \"binary\"")
                .replace("strip_components = 1\n", "");
        };
        let formula = formula(bare).unwrap();
        assert_eq!(formula.binaries[0].format(), Some(ArchiveFormat::Binary));
        let error = problems_of(|t| {
            bare(t);
            *t = t.replace("bin = [\"rg\"]", "bin = [\"bin/rg\", \"rgx\"]");
        });
        assert!(error.contains("in the same directory"), "{error}");
        let several = self::formula(|t| {
            bare(t);
            *t = t.replace("bin = [\"rg\"]", "bin = [\"bin/rg\", \"bin/rgx\"]");
        });
        assert_eq!(several.unwrap().install.bin.len(), 2);
    }

    #[test]
    fn a_formula_can_add_small_texts() {
        let file = |path: &str, text: &str| {
            let added = format!("[[install.file]]\npath = \"{path}\"\ntext = {text:?}\n\n[test]");
            formula(|t| *t = t.replace("[test]", &added))
        };
        let read = file("lib/python3.15/EXTERNALLY-MANAGED", "[x]\nError=y\n").unwrap();
        assert_eq!(read.install.files[0].text, "[x]\nError=y\n");
        // It is written again as it was read.
        let again = parse(&to_toml(&read), "again").unwrap();
        assert_eq!(again.install, read.install);
        let large = "x".repeat(LARGEST_TEXT + 1);
        for (path, text, expected) in [
            ("../out", "x", "inside the package"),
            ("/etc/x", "x", "inside the package"),
            ("", "x", "inside the package"),
            ("lib/x/", "x", "inside the package"),
            ("lib//x", "x", "written plainly"),
            ("./x", "x", "written plainly"),
            ("lib/./x", "x", "written plainly"),
            ("lib/a\u{202e}b", "x", "written plainly"),
            ("rg", "x", "a text cannot be one"),
            // The same file where the disk ignores case.
            ("RG", "x", "a text cannot be one"),
            ("x", "", "between 1 and"),
            ("x", large.as_str(), "between 1 and"),
        ] {
            let error = file(path, text).unwrap_err().to_string();
            assert!(error.contains(expected), "{path}: {error}");
        }
        // However the command is written.
        let hidden = formula(|t| {
            let added = "[[install.file]]\npath = \"bin/rg\"\ntext = \"x\"\n\n[test]";
            *t = t
                .replace("[test]", added)
                .replace("bin = [\"rg\"]", "bin = [\"bin/./rg\"]");
            assert!(t.contains("bin/./rg"));
        });
        let error = hidden.unwrap_err().to_string();
        assert!(error.contains("a text cannot be one"), "{error}");
        let twice = formula(|t| {
            let of = |path: &str| format!("[[install.file]]\npath = \"{path}\"\ntext = \"x\"\n\n");
            *t = t.replace("[test]", &format!("{}{}[test]", of("lib/x"), of("lib/X")));
        });
        assert!(twice.unwrap_err().to_string().contains("there twice"));
    }

    #[test]
    fn a_formula_needs_something_to_install() {
        let error = problems_of(|t| {
            let start = t.find("[[binary]]").unwrap();
            let end = t.find("[install]").unwrap();
            t.replace_range(start..end, "");
        });
        assert!(error.contains("nothing to install"), "{error}");
    }

    /// A formula built from source: an archive of sources, a build, its artifacts.
    fn source_formula(change: impl FnOnce(&mut String)) -> Result<Formula, FormulaError> {
        let mut text = format!(
            r#"schema = 1
[package]
name = "tool"
version = "1.0.0"
description = "A tool built from source"
[platform]
os = ["macos", "linux"]
arch = ["x86_64", "aarch64"]
[source]
type = "archive"
url = "https://example.org/tool-1.0.0.tar.gz"
sha256 = "{DIGEST}"
[build]
system = "make"
[install]
artifacts = ["build/tool", "build/tool-helper"]
bin = ["tool"]
"#
        );
        change(&mut text);
        parse(&text, "tool.toml")
    }

    #[test]
    fn builds_are_checked() {
        let formula = source_formula(|_| {}).unwrap();
        assert_eq!(formula.build.unwrap().system, "make");
        assert!(
            source_formula(|t| *t = t.replace(
                "system = \"make\"",
                "system = \"custom\"\ncommand = \"./build.sh\""
            ))
            .is_ok()
        );
        for (from, to, expected) in [
            (
                "system = \"make\"",
                "system = \"ninja\"",
                "not a build system",
            ),
            (
                "system = \"make\"",
                "system = \"custom\"",
                "needs a command",
            ),
            (
                "type = \"archive\"",
                "type = \"git\"",
                "only `archive` sources",
            ),
            (
                "tool-1.0.0.tar.gz",
                "tool-1.0.0.bin",
                "archive format cannot be told",
            ),
            (
                "artifacts = [\"build/tool\", \"build/tool-helper\"]",
                "artifacts = []",
                "install.artifacts is empty",
            ),
            (
                "\"build/tool-helper\"",
                "\"../escape\"",
                "inside the build directory",
            ),
            (
                "bin = [\"tool\"]",
                "bin = [\"other\"]",
                "not one of install.artifacts",
            ),
        ] {
            let error = source_formula(|t| {
                assert!(t.contains(from), "{from}");
                *t = t.replace(from, to);
            })
            .unwrap_err()
            .to_string();
            assert!(error.contains(expected), "{from} -> {to}: {error}");
        }
        let error = source_formula(|t| {
            let start = t.find("[source]").unwrap();
            let end = t.find("[build]").unwrap();
            t.replace_range(start..end, "");
        })
        .unwrap_err()
        .to_string();
        assert!(error.contains("[build] needs a [source]"), "{error}");
        let error = source_formula(|t| {
            let start = t.find("[build]").unwrap();
            let end = t.find("[install]").unwrap();
            t.replace_range(start..end, "");
        })
        .unwrap_err()
        .to_string();
        assert!(error.contains("no [build] and no [[binary]]"), "{error}");
    }

    #[test]
    fn command_names_are_safe_file_names() {
        assert_eq!(command_name("rg"), Some("rg"));
        assert_eq!(command_name("bin/c++filt"), Some("c++filt"));
        for bad in [
            "", "../rg", "/rg", "a/../rg", "bin/", ".hidden", "-rf", "a b", "a\\b",
        ] {
            assert_eq!(command_name(bad), None, "{bad}");
        }
    }
}
