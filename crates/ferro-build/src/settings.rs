//! The settings Cargo has from the user (`~/.cargo/config.toml`), for a build that no
//! longer sees the home directory: mirrors, private registries, linkers, proxies. The
//! build gets a copy of what it needs; never a credential, wherever it is written.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use ferro_security::Hasher;
use toml::{Table, Value};

/// What the settings of the user give to a build.
#[derive(Debug, Default)]
pub(crate) struct Settings {
    /// For the `config.toml` of the build.
    pub table: Table,
    /// The names of these settings (`source.crates-io.replace-with`), each with the
    /// start of a digest of its value, which tells that it changed; empty for the
    /// variables of `[env]`, of which only the name is kept.
    pub names: BTreeMap<String, String>,
    /// The names of the credentials found, that the build does not get.
    pub withheld: Vec<String>,
    /// Settings a build does without: where Cargo puts what it makes, its wrappers.
    pub ignored: Vec<String>,
    /// Proxies with a password (`CARGO_HTTP_PROXY`): only for the step that fetches.
    pub proxies: Vec<(&'static str, String)>,
    /// The files to hide from the build: those that hold settings or credentials, and
    /// more when it is not known which do.
    pub files: Vec<PathBuf>,
    /// Why there are none, when Cargo could not read them either.
    pub problem: Option<String>,
}

/// What a Cargo home calls the files that may hold a credential.
const FILES: [&str; 4] = ["config", "config.toml", "credentials", "credentials.toml"];

/// Where the user has settings of Cargo: `~/.cargo`, then `$CARGO_HOME`. The first one
/// wins, as for the user in a directory of theirs.
pub fn cargo_homes() -> Vec<PathBuf> {
    let var = |name: &str| std::env::var_os(name).filter(|v| !v.is_empty());
    let home = var("HOME").map(|home| PathBuf::from(home).join(".cargo"));
    let mut homes: Vec<PathBuf> = home.into_iter().collect();
    if let Some(other) = var("CARGO_HOME").map(PathBuf::from)
        && let Ok(other) = std::path::absolute(other)
        && !homes.contains(&other)
    {
        homes.push(other);
    }
    homes
}

impl Settings {
    /// The settings of `homes`; none at all when Cargo could not read them either.
    pub fn read(homes: &[PathBuf]) -> Settings {
        let mut settings = Settings::default();
        let mut all = Table::new();
        for home in homes {
            // Whichever is read, and whether it can be.
            settings.files.extend(FILES.map(|name| home.join(name)));
            if let Some(file) = config_in(home) {
                match settings.file(&file, 0) {
                    Ok(table) => merge(&mut all, table),
                    Err(problem) => {
                        settings.problem.get_or_insert(problem);
                    }
                }
            }
            settings.credentials(home);
        }
        if settings.problem.is_some() {
            // The files it includes are not all known: every one that could be.
            for home in homes {
                files_of(home, &mut settings.files);
            }
        } else {
            settings.sort(all, &mut Vec::new());
        }
        settings.withheld.sort();
        settings.withheld.dedup();
        settings
    }

    /// The private registries whose credential was found and not given.
    pub fn registries(&self) -> Vec<&str> {
        let mut names: Vec<&str> = self
            .withheld
            .iter()
            .filter_map(|name| name.strip_prefix("registries.")?.split('.').next())
            .chain(self.mirrors())
            .collect();
        names.sort_unstable();
        names.dedup();
        names
    }

    /// The mirrors that take the place of a source (`replace-with`) and whose address was
    /// not given, for the password it holds: Cargo finds none by that name.
    pub fn mirrors(&self) -> Vec<&str> {
        let sources = self.table.get("source").and_then(Value::as_table);
        let replaced = sources.into_iter().flatten().filter_map(|(_, source)| {
            let name = source.get("replace-with")?.as_str()?;
            let address = |kind: &str, key: &str| {
                let address = format!("{kind}.{name}.{key}");
                self.withheld.contains(&address)
            };
            let held = address("source", "registry")
                || address("source", "git")
                || address("registries", "index");
            held.then_some(name)
        });
        replaced.collect()
    }

    /// A file and those it includes, their relative paths made whole.
    fn file(&mut self, path: &Path, depth: u32) -> Result<Table, String> {
        let problem = |e: &dyn std::fmt::Display| format!("{}: {e}", path.display());
        self.files.push(path.to_path_buf());
        let text = fs::read_to_string(path).map_err(|e| problem(&e))?;
        let mut table: Table = text.parse().map_err(|e: toml::de::Error| {
            // Any of the files it names may be one it includes.
            let named = text
                .split(['"', '\''])
                .filter(|name| name.ends_with(".toml"));
            let directory = path.parent().unwrap_or(path);
            self.files.extend(named.map(|name| directory.join(name)));
            // Not the line itself, which may hold a password.
            let start = e.span().map_or(0, |span| span.start).min(text.len());
            let line = 1 + text.as_bytes()[..start]
                .iter()
                .filter(|b| **b == b'\n')
                .count();
            problem(&format!("line {line}: {}", e.message()))
        })?;
        let directory = path.parent().unwrap_or(path);
        // Cargo counts them from the directory that holds `.cargo`.
        whole_paths(&mut table, directory.parent().unwrap_or(directory));
        let included = match table.remove("include") {
            Some(Value::Array(all)) => all,
            Some(one) => vec![one],
            None => Vec::new(),
        };
        // The last one wins over those before it, and the file over all of them.
        for include in included.into_iter().rev() {
            let (file, optional) = match &include {
                Value::String(file) => (file.as_str(), false),
                Value::Table(include) => (
                    include.get("path").and_then(Value::as_str).unwrap_or(""),
                    include.get("optional").and_then(Value::as_bool) == Some(true),
                ),
                _ => continue,
            };
            let file = directory.join(file);
            if depth >= 8 || (optional && !file.is_file()) {
                continue;
            }
            let lower = self.file(&file, depth + 1)?;
            merge(&mut table, lower);
        }
        Ok(table)
    }

    /// The names of what `credentials.toml` holds.
    fn credentials(&mut self, home: &Path) {
        for name in ["credentials", "credentials.toml"] {
            let text = fs::read_to_string(home.join(name)).unwrap_or_default();
            let Ok(table) = text.parse::<Table>() else {
                continue;
            };
            for (name, value) in leaves(&table) {
                if value.is_str() {
                    self.withheld.push(name);
                }
            }
        }
    }

    /// Puts each setting where it goes: to the build, or among those it does not get.
    fn sort(&mut self, table: Table, place: &mut Vec<String>) {
        for (key, value) in table {
            place.push(key);
            match value {
                Value::Table(inner) if !is_variable(place) => self.sort(inner, place),
                value => self.setting(place, value),
            }
            place.pop();
        }
    }

    fn setting(&mut self, place: &[String], value: Value) {
        let name = place.join(".");
        let parts: Vec<&str> = place.iter().map(String::as_str).collect();
        let secret = holds_secret(&parts, &value);
        match parts[..] {
            ["http", "proxy"] if secret => {
                if let Some(url) = value.as_str() {
                    self.proxies.push(("CARGO_HTTP_PROXY", url.to_owned()));
                    self.names.insert(name, String::new());
                }
            }
            _ if secret => self.withheld.push(name),
            _ if !is_given(&parts) => self.ignored.push(name),
            _ => {
                let digest = match parts[0] {
                    "env" => String::new(),
                    _ => short_digest(&value.to_string()),
                };
                self.names.insert(name, digest);
                insert(&mut self.table, place, value);
            }
        }
    }
}

/// The configuration of a Cargo home. The name without an extension wins, as for Cargo.
pub(crate) fn config_in(home: &Path) -> Option<PathBuf> {
    ["config", "config.toml"]
        .map(|name| home.join(name))
        .into_iter()
        .find(|file| file.is_file())
}

/// The files of a Cargo home that may be of settings: all of them, but its programs and
/// what it downloads.
fn files_of(home: &Path, files: &mut Vec<PathBuf>) {
    let mut left = vec![home.to_path_buf()];
    while let Some(directory) = left.pop() {
        for entry in fs::read_dir(&directory).into_iter().flatten().flatten() {
            let path = entry.path();
            let own = ["bin", "registry", "git"].map(|name| home.join(name));
            match entry.file_type() {
                Ok(kind) if kind.is_dir() => {
                    if !own.contains(&path) {
                        left.push(path);
                    }
                }
                _ => files.push(path),
            }
        }
    }
}

/// Cargo's own rule: tables are merged, lists joined (those that win come last), and
/// for the rest the one that wins is kept.
fn merge(wins: &mut Table, other: Table) {
    for (key, value) in other {
        match (wins.get_mut(&key), value) {
            (None, value) => {
                wins.insert(key, value);
            }
            (Some(Value::Table(mine)), Value::Table(theirs)) => merge(mine, theirs),
            (Some(Value::Array(mine)), Value::Array(mut theirs)) => {
                theirs.append(mine);
                *mine = theirs;
            }
            _ => {}
        }
    }
}

pub(crate) fn insert(table: &mut Table, place: &[String], value: Value) {
    match place {
        [] => {}
        [key] => {
            table.insert(key.clone(), value);
        }
        [key, rest @ ..] => {
            let inner = table
                .entry(key.clone())
                .or_insert_with(|| Value::Table(Table::new()));
            if let Value::Table(inner) = inner {
                insert(inner, rest, value);
            }
        }
    }
}

/// Every setting that is not a table, by its whole name.
fn leaves(table: &Table) -> Vec<(String, &Value)> {
    let mut found = Vec::new();
    for (key, value) in table {
        match value {
            Value::Table(inner) => {
                let inner = leaves(inner).into_iter();
                found.extend(inner.map(|(name, value)| (format!("{key}.{name}"), value)));
            }
            value => found.push((key.clone(), value)),
        }
    }
    found
}

/// `[env]` has tables that are one variable: `{ value = "…", force = true }`.
fn is_variable(place: &[String]) -> bool {
    matches!(place, [env, _] if env == "env")
}

/// What a build gets. Not where Cargo puts what it makes (`build.target-dir`,
/// `build.target`): the formula says where its files are. Nor `build.rustc-wrapper`: a
/// cache of compiled files would give a build what another one made.
fn is_given(name: &[&str]) -> bool {
    match name {
        ["source", _, key] => matches!(
            *key,
            "replace-with"
                | "registry"
                | "directory"
                | "local-registry"
                | "git"
                | "branch"
                | "tag"
                | "rev"
        ),
        ["registries", _, key] => matches!(*key, "index" | "protocol"),
        ["registry", key] => *key == "default",
        ["build", key] => matches!(*key, "rustc" | "rustflags" | "incremental"),
        [first, _, ..] => matches!(
            *first,
            "http" | "net" | "target" | "env" | "profile" | "patch" | "unstable"
        ),
        [only] => *only == "paths",
        [] => false,
    }
}

/// A credential, by its name or by what it holds.
fn holds_secret(name: &[&str], value: &Value) -> bool {
    let by_name = match name {
        ["registries", _, key] | ["registry", key] => {
            matches!(*key, "token" | "secret-key" | "secret-key-subject")
                || key.contains("credential-provider")
        }
        ["credential-alias", ..] => true,
        ["env", variable, ..] => is_secret_variable(variable),
        // `me:password@proxy.example.com:3128`: no scheme is needed.
        ["http", "proxy"] => value.as_str().is_some_and(|proxy| proxy.contains('@')),
        _ => false,
    };
    // Flags are no addresses, whatever they look like without a scheme.
    let flags = matches!(name.first(), Some(&("build" | "target" | "profile")));
    by_name || holds_user(value, !flags)
}

/// A name that says the variable is a secret, or may be one.
fn is_secret_variable(name: &str) -> bool {
    let name = name.to_ascii_uppercase();
    let within = [
        "TOKEN",
        "SECRET",
        "PASSW",
        "PASSPHRASE",
        "CREDENTIAL",
        "APIKEY",
    ];
    let word = |word: &str| {
        matches!(
            word,
            "PASS"
                | "PWD"
                | "PW"
                | "PAT"
                | "KEY"
                | "AUTH"
                | "PIN"
                | "JWT"
                | "CRED"
                | "CREDS"
                | "COOKIE"
        )
    };
    within.iter().any(|word| name.contains(word)) || name.split(['_', '-', '.']).any(word)
}

/// `https://name:password@host`, or a token in the place of the name. `ssh://git@host`
/// names a user and holds no secret. Without a scheme (`bare`), only a name and a password
/// together are taken for that.
fn holds_user(value: &Value, bare: bool) -> bool {
    match value {
        Value::String(text) => text.split_whitespace().any(|word| {
            let (scheme, rest) = match word.split_once("://") {
                Some(parts) => parts,
                None if bare => ("ssh", word),
                None => return false,
            };
            let authority = rest.split(['/', '?', '#']).next().unwrap_or("");
            match authority.rsplit_once('@') {
                Some((user, _)) => user.contains(':') || !scheme.ends_with("ssh"),
                None => false,
            }
        }),
        Value::Array(all) => all.iter().any(|value| holds_user(value, bare)),
        Value::Table(table) => table.values().any(|value| holds_user(value, bare)),
        _ => false,
    }
}

fn short_digest(text: &str) -> String {
    let mut hasher = Hasher::new();
    hasher.update(text.as_bytes());
    hasher.finish().as_str()[..12].to_owned()
}

/// The relative paths of a configuration, which is copied elsewhere, made whole.
pub(crate) fn whole_paths(table: &mut Table, base: &Path) {
    let join = |value: &mut Value| {
        if let Value::String(text) = value {
            // An absolute path stays as it is.
            *text = base.join(&*text).display().to_string();
        }
    };
    // A program without a `/` is looked for in the PATH.
    let program = |value: &mut Value| {
        let value = match value {
            Value::Array(words) => words.first_mut(),
            other => Some(other),
        };
        if let Some(Value::String(text)) = value {
            let first = text.split(' ').next().unwrap_or("");
            if first.contains('/') {
                *text = base.join(&*text).display().to_string();
            }
        }
    };
    if let Some(Value::Array(paths)) = table.get_mut("paths") {
        paths.iter_mut().for_each(join);
    }
    let mut each = |section: &str, change: &dyn Fn(&mut Table)| {
        if let Some(Value::Table(section)) = table.get_mut(section) {
            for value in section.iter_mut().map(|(_, value)| value) {
                if let Value::Table(inner) = value {
                    change(inner);
                }
            }
        }
    };
    each("source", &|source| {
        for key in ["directory", "local-registry"] {
            source.get_mut(key).into_iter().for_each(join);
        }
    });
    each("target", &|target| {
        for key in ["linker", "runner", "ar"] {
            target.get_mut(key).into_iter().for_each(program);
        }
    });
    each("env", &|variable| {
        if variable.remove("relative") == Some(Value::Boolean(true)) {
            variable.get_mut("value").into_iter().for_each(join);
        }
    });
    each("patch", &|patches| {
        for patch in patches.iter_mut().map(|(_, value)| value) {
            if let Value::Table(patch) = patch {
                patch.get_mut("path").into_iter().for_each(join);
            }
        }
    });
    if let Some(Value::Table(http)) = table.get_mut("http") {
        for key in ["cainfo", "proxy-cainfo"] {
            http.get_mut(key).into_iter().for_each(join);
        }
    }
    if let Some(Value::Table(build)) = table.get_mut("build") {
        build.get_mut("rustc").into_iter().for_each(program);
    }
}

/// Whether what Cargo said of a failure is that it had no credential.
pub(crate) fn wants_credential(said: &str) -> bool {
    [
        "no token found",
        "authenticated registries require",
        "credential provider",
        "credential-provider",
        "got 401",
        "got 403",
        "HTTP 401",
        "HTTP 403",
    ]
    .iter()
    .any(|sign| said.contains(sign))
}

/// Whether what Cargo said of a failure is that the mirror a source is replaced with has
/// no address.
pub(crate) fn finds_no_source(said: &str) -> bool {
    said.contains("could not find a configured source")
}

#[cfg(test)]
mod tests {
    use ferro_testkit::TempDir;

    use super::*;

    fn read(dir: &TempDir, text: &str) -> Settings {
        let home = dir.path().join("home/.cargo");
        fs::create_dir_all(&home).unwrap();
        fs::write(home.join("config.toml"), text).unwrap();
        Settings::read(&[home])
    }

    #[test]
    fn mirrors_registries_linkers_and_proxies_are_given_and_no_credential_is() {
        let dir = TempDir::new("settings");
        let home = dir.path().join("home/.cargo");
        fs::create_dir_all(&home).unwrap();
        fs::write(
            home.join("credentials.toml"),
            "[registry]\ntoken = \"s3cret\"\n[registries.corp]\ntoken = \"s3cret\"\n",
        )
        .unwrap();
        let settings = read(
            &dir,
            r#"
            [source.crates-io]
            replace-with = "mirror"
            [source.mirror]
            registry = "sparse+https://mirror.example.com/index/"
            [source.tokened]
            registry = "sparse+https://s3cret@mirror.example.com/index/"
            [source.git]
            git = "ssh://git@example.com/x"
            [registries.corp]
            index = "sparse+https://corp.example.com/"
            token = "s3cret"
            credential-provider = ["cargo:token-from-stdout", "s3cret"]
            [registry]
            global-credential-providers = ["s3cret"]
            [http]
            proxy = "http://me:s3cret@proxy.example.com:3128"
            [target.x86_64-unknown-linux-gnu]
            linker = "tools/ld"
            rustflags = ["-C", "link-arg=-fuse-ld=mold"]
            [build]
            target-dir = "/elsewhere"
            rustc-wrapper = "sccache"
            [env]
            PLAIN = "1"
            SERVICE_TOKEN = "s3cret"
            DATABASE = "postgres://me:s3cret@db/x"
            "#,
        );
        let given = toml::to_string(&settings.table).unwrap();
        assert!(!given.contains("s3cret"), "{given}");
        let names: Vec<&str> = settings.names.keys().map(String::as_str).collect();
        assert_eq!(
            names,
            [
                "env.PLAIN",
                "http.proxy",
                "registries.corp.index",
                "source.crates-io.replace-with",
                "source.git.git",
                "source.mirror.registry",
                "target.x86_64-unknown-linux-gnu.linker",
                "target.x86_64-unknown-linux-gnu.rustflags",
            ]
        );
        // The names tell what there is; nothing shown or kept holds a secret.
        let kept = format!("{:?}", settings.names);
        assert!(!kept.contains("s3cret") && !kept.contains("mirror.example"));
        assert_eq!(
            settings.ignored,
            ["build.rustc-wrapper", "build.target-dir"]
        );
        assert_eq!(settings.registries(), ["corp"]);
        assert!(settings.withheld.contains(&"env.DATABASE".to_owned()));
        assert!(
            settings
                .withheld
                .contains(&"source.tokened.registry".to_owned())
        );
        assert_eq!(settings.proxies.len(), 1);
        // Copied elsewhere, it still names the same file.
        let linker = &settings.table["target"]["x86_64-unknown-linux-gnu"]["linker"];
        let expected = dir.path().join("home/tools/ld");
        assert_eq!(linker.as_str(), expected.to_str());
    }

    #[test]
    fn files_are_merged_as_cargo_does() {
        let dir = TempDir::new("settings-merge");
        let (home, other) = (dir.path().join("home/.cargo"), dir.path().join("other"));
        fs::create_dir_all(&home).unwrap();
        fs::create_dir_all(&other).unwrap();
        fs::write(
            home.join("config.toml"),
            "include = [\"more.toml\", { path = \"none.toml\", optional = true }]\n[build]\nrustflags = [\"-a\"]\n[net]\nretry = 1\n",
        )
        .unwrap();
        fs::write(
            home.join("more.toml"),
            "[net]\nretry = 2\noffline = false\n",
        )
        .unwrap();
        fs::write(
            other.join("config.toml"),
            "[build]\nrustflags = [\"-b\"]\n[net]\nretry = 3\n",
        )
        .unwrap();
        let settings = Settings::read(&[home.clone(), other.clone()]);
        assert_eq!(settings.table["net"]["retry"].as_integer(), Some(1));
        assert_eq!(settings.table["net"]["offline"].as_bool(), Some(false));
        let flags = settings.table["build"]["rustflags"].as_array().unwrap();
        assert_eq!(flags.len(), 2);
        assert_eq!(flags[1].as_str(), Some("-a"));
        assert!(settings.files.contains(&home.join("more.toml")));
        // One that Cargo cannot read either is named.
        fs::write(other.join("config.toml"), "= not toml").unwrap();
        let problem = Settings::read(&[home, other]).problem.unwrap();
        assert!(problem.contains("other/config.toml: line 1"), "{problem}");
        let none = Settings::read(&[dir.path().join("none")]);
        assert!(none.names.is_empty() && none.problem.is_none());
    }

    #[test]
    fn a_password_is_known_by_its_place_and_a_secret_by_its_name() {
        let secret = |name: &[&str], value: &str| holds_secret(name, &Value::from(value));
        for proxy in [
            "me:s3cret@proxy.example.com:3128",
            "me@proxy.example.com",
            "http://me:s3/cr@et@proxy.example.com",
        ] {
            assert!(secret(&["http", "proxy"], proxy), "{proxy}");
        }
        assert!(!secret(&["http", "proxy"], "proxy.example.com:3128"));
        assert!(secret(
            &["source", "x", "registry"],
            "me:s3cret@example.com/index"
        ));
        assert!(secret(&["env", "DATABASE"], "me:s3cret@db/x"));
        assert!(!secret(&["source", "x", "git"], "ssh://git@example.com/x"));
        let flag = "link-arg=-Wl,-rpath:@loader_path/../lib";
        assert!(!secret(&["target", "x", "rustflags"], flag));
        for name in [
            "GPG_PASSPHRASE",
            "DB_PASS",
            "MYSQL_PWD",
            "GITHUB_PAT",
            "SIGNING_KEY",
            "API_KEY",
            "NPM_AUTH",
            "MY_TOKEN",
        ] {
            assert!(secret(&["env", name], "x"), "{name}");
        }
        for name in [
            "PATH_TO_X",
            "PKG_CONFIG_PATH",
            "KEYBOARD",
            "COMPASS",
            "PATCH",
        ] {
            assert!(!secret(&["env", name], "x"), "{name}");
        }
    }

    #[test]
    fn what_may_hold_a_credential_is_hidden_even_when_it_cannot_be_read() {
        let dir = TempDir::new("settings-hidden");
        let (home, other) = (dir.path().join(".cargo"), dir.path().join("other"));
        for directory in [home.join("bin"), home.join("more"), other.clone()] {
            fs::create_dir_all(directory).unwrap();
        }
        let write = |path: PathBuf, text: &str| fs::write(path, text).unwrap();
        write(home.join("config"), "[net]\nretry = 2\n");
        write(
            home.join("config.toml"),
            "[registries.corp]\ntoken = \"s3cret\"\n",
        );
        write(home.join("more/work.toml"), "");
        write(home.join("bin/cargo"), "");
        // Both names, of which Cargo reads the first one.
        let settings = Settings::read(&[home.clone(), other.clone()]);
        assert_eq!(settings.names.len(), 1);
        assert!(settings.files.contains(&home.join("config.toml")));
        assert!(settings.files.contains(&other.join("credentials.toml")));
        assert!(!settings.files.contains(&home.join("more/work.toml")));
        // One that cannot be read: all there is, and what it names, are hidden.
        let broken = "include = \"../apart.toml\"\n[http]\nproxy = me:s3cret@x\n";
        write(other.join("config.toml"), broken);
        let settings = Settings::read(&[home.clone(), other.clone()]);
        assert!(settings.table.is_empty() && settings.names.is_empty());
        for hidden in [
            home.join("config.toml"),
            home.join("more/work.toml"),
            other.join("config.toml"),
            other.join("../apart.toml"),
        ] {
            assert!(settings.files.contains(&hidden), "{}", hidden.display());
        }
        assert!(!settings.files.contains(&home.join("bin/cargo")));
        let problem = settings.problem.unwrap();
        assert!(!problem.contains("s3cret"), "{problem}");
        assert!(problem.contains("line 3"), "{problem}");
    }

    #[test]
    fn a_mirror_whose_address_is_not_given_is_known() {
        let dir = TempDir::new("settings-mirror");
        let settings = read(
            &dir,
            "[source.crates-io]\nreplace-with = \"corp\"\n[source.corp]\nregistry = \"sparse+https://me:s3cret@example.com/\"\n",
        );
        assert_eq!(settings.mirrors(), ["corp"]);
        assert_eq!(settings.registries(), ["corp"]);
        let plain = read(
            &dir,
            "[source.crates-io]\nreplace-with = \"corp\"\n[source.corp]\nregistry = \"sparse+https://example.com/\"\n",
        );
        assert!(plain.mirrors().is_empty());
    }
}
