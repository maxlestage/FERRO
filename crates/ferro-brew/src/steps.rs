//! What a package still needs once it is in place (`post_install_steps`): directories,
//! links, shared caches, programs of its own to run. Homebrew publishes it as data; this
//! is what its `install_steps.rb` does with it.
//!
//! A step that is not understood is an error, never something skipped in silence: the
//! package would seem to work.

mod caches;
mod command;
mod dylib;
mod recipes;

use std::ffi::OsString;
use std::fs;
use std::io;
use std::os::unix::fs::{MetadataExt, PermissionsExt, symlink};
use std::path::{Path, PathBuf};

use serde::Deserialize;
use serde::de::value::{Error as TokenError, StrDeserializer};
use serde_json::{Map, Value};

use crate::fs::{
    copy_file, failed, is_link, is_real_dir, normalize, present, relative, remove_any,
    write_atomically,
};
use crate::{Keg, Prefix, api, glob, version};
pub use caches::{Caches, Unmade};
use command::Call;

/// The package the steps are for, and who installs it.
#[derive(Clone, Debug)]
pub struct Context<'a> {
    pub prefix: &'a Prefix,
    pub keg: &'a Keg,
    pub linux: bool,
    /// The user's home directory, for the steps that name it. The programs that are run
    /// get an empty one.
    pub home: Option<PathBuf>,
    /// The user's name, written in some configurations.
    pub user: Option<String>,
    /// The user's `PATH`. The programs of the prefix come before it.
    pub path: Option<OsString>,
    /// Its steps are those of another source than Homebrew, whose catalog is signed: they
    /// change only the package itself, `etc` and `var`.
    pub apart: bool,
}

impl<'a> Context<'a> {
    /// For the current user.
    pub fn new(prefix: &'a Prefix, keg: &'a Keg, linux: bool) -> Context<'a> {
        let user = ["USER", "LOGNAME"]
            .iter()
            .find_map(|name| std::env::var(name).ok().filter(|v| !v.is_empty()))
            // Neither is set in a small container.
            .or_else(|| {
                static NAME: std::sync::OnceLock<Option<String>> = std::sync::OnceLock::new();
                NAME.get_or_init(asked_name).clone()
            });
        Context {
            prefix,
            keg,
            linux,
            home: std::env::home_dir(),
            user,
            path: std::env::var_os("PATH"),
            apart: false,
        }
    }

    /// The same, for the steps of another source.
    #[must_use]
    pub fn of_another(self, apart: bool) -> Context<'a> {
        Context { apart, ..self }
    }
}

/// The name of the user, as the system says it.
fn asked_name() -> Option<String> {
    let output = std::process::Command::new("id").arg("-un").output().ok()?;
    let name = String::from_utf8(output.stdout).ok()?.trim().to_owned();
    (output.status.success() && !name.is_empty()).then_some(name)
}

/// The step that failed; those after it were not done.
#[derive(Clone, PartialEq, Eq, Debug, thiserror::Error)]
#[error("step {} of its installation (`{kind}`): {problem}", step + 1)]
pub struct StepError {
    /// Its place in the list, from 0.
    pub step: usize,
    pub kind: String,
    pub problem: String,
}

/// What went wrong, for the user.
type Attempt<T = ()> = Result<T, String>;

fn because(action: &'static str, path: &Path) -> impl FnOnce(io::Error) -> String {
    let error = failed(action, path);
    move |source| error(source).to_string()
}

/// A directory that paths start from.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Base {
    Absolute,
    Relative,
    HomebrewPrefix,
    Prefix,
    OptPrefix,
    Bin,
    Sbin,
    Lib,
    Libexec,
    Share,
    Frameworks,
    Pkgshare,
    Etc,
    Var,
    Pkgetc,
    Rack,
    BashCompletion,
    ZshCompletion,
    FishCompletion,
    PwshCompletion,
    Home,
    Temp,
    FormulaOptPrefix,
    FormulaPkgetc,
    SearchPath,
}

/// A path as it is published.
#[derive(Clone, PartialEq, Eq, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct Location {
    path: String,
    base: Option<Base>,
    formula: Option<String>,
}

#[derive(Clone, PartialEq, Eq, Debug)]
enum Guard {
    Exists(Location),
    Missing(Location),
    On { linux: bool },
}

#[derive(Clone, PartialEq, Eq, Debug, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
enum Action {
    MkdirP {
        path: Location,
    },
    Touch {
        path: Location,
    },
    Write {
        path: Location,
        #[serde(default)]
        content: String,
        #[serde(default)]
        overwrite: bool,
    },
    Move {
        source: Location,
        target: Location,
        #[serde(default)]
        source_glob: bool,
        // Homebrew always says it, but the catalog leaves out what is false.
        #[serde(default)]
        overwrite: bool,
    },
    Copy {
        source: Location,
        target: Location,
        #[serde(default)]
        source_glob: bool,
        #[serde(default)]
        recursive: bool,
        // Here it is the contrary: false is never left out, it is not published.
        overwrite: Option<bool>,
    },
    Symlink {
        source: Location,
        target: Location,
        #[serde(default)]
        source_glob: bool,
        #[serde(default)]
        force: bool,
        /// Removed with the package, see [`uninstall`].
        #[serde(default)]
        uninstall: bool,
    },
    Remove {
        paths: Vec<Location>,
        #[serde(default)]
        recursive: bool,
        symlink_target_contains: Option<String>,
    },
    LinkDir {
        source: Location,
        target: Location,
    },
    LinkChildren {
        source: Location,
        target: Location,
        #[serde(default)]
        prefix: String,
        #[serde(default)]
        suffix: String,
    },
    SetPermissions {
        paths: Vec<Location>,
        permissions: String,
        #[serde(default)]
        non_recursive: bool,
    },
    Inreplace {
        path: Location,
        before: String,
        #[serde(default)]
        after: String,
        #[serde(default)]
        regexp: bool,
        #[serde(default)]
        skip_audit: bool,
        #[serde(default)]
        first_only: bool,
    },
    Warn {
        message: String,
    },
    Run {
        command: Location,
        #[serde(default)]
        args: Vec<String>,
        #[serde(default)]
        env: Map<String, Value>,
        stdin_path: Option<Location>,
        stdout_path: Option<Location>,
        chdir: Option<Location>,
        #[serde(default)]
        allow_failure: bool,
    },
    TerminateProcess {
        name: String,
    },
    ChangeDylibId {
        source: Location,
        id: String,
        #[serde(default)]
        resolve_source: bool,
    },
    InitDataDir {
        path: Location,
        using: Database,
        locale: Option<String>,
    },
    InstallGzippedExecutable {
        source: Location,
        target: Location,
    },
    CompileGsettingsSchemas {
        path: Location,
    },
    GioQuerymodules {
        path: Location,
    },
    GtkUpdateIconCache {
        path: Location,
    },
    UpdateMimeDatabase {
        path: Location,
    },
    UpdateDesktopDatabase {
        path: Location,
    },
    GdkPixbufQueryLoaders {},
    ConfigureGccRuntime {},
    ConfigureGlibcRuntime {},
    ConfigureClangSystem {},
    ConfigurePhp {},
    BootstrapCpython {},
    BootstrapPypy {
        abi_version: String,
    },
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Database {
    PostgresqlInitdb,
    MysqlInitialize,
    MariadbInstallDb,
}

/// Strings without the marks of the catalog (`:symbol`, `\:text`).
pub(crate) fn decoded(value: &Value) -> Value {
    match value {
        Value::String(text) => Value::String(api::decode(text).1.to_owned()),
        Value::Array(items) => items.iter().map(decoded).collect(),
        Value::Object(map) => map
            .iter()
            .map(|(key, value)| (api::decode(key).1.to_owned(), decoded(value)))
            .collect(),
        other => other.clone(),
    }
}

/// What a step that cannot be read has, in short: the names that could have been there
/// are of no use to the user.
fn unreadable(error: &serde_json::Error) -> String {
    let text = error.to_string();
    let text = text.split(", expected").next().unwrap_or(&text);
    match text.strip_prefix("unknown ") {
        Some(what) => format!(
            "this version of FERRO does not know the {}",
            what.replacen("variant", "word", 1)
        ),
        None => format!("it cannot be read: {text}"),
    }
}

fn guard(value: &Value) -> Attempt<Guard> {
    let mut map = value.as_object().cloned().unwrap_or_default();
    let condition = map.remove("condition").unwrap_or_default();
    map.remove("id");
    match condition.as_str() {
        Some(exists @ ("if_exists" | "unless_exists")) => {
            let location = Location::deserialize(Value::Object(map)).map_err(|e| unreadable(&e))?;
            Ok(if exists == "if_exists" {
                Guard::Exists(location)
            } else {
                Guard::Missing(location)
            })
        }
        Some("on") if map.len() == 1 => match map.get("value").and_then(Value::as_str) {
            Some("linux") => Ok(Guard::On { linux: true }),
            Some("macos") => Ok(Guard::On { linux: false }),
            _ => Err(format!(
                "this version of FERRO does not know the system in {value}"
            )),
        },
        _ => Err(format!(
            "this version of FERRO does not know the condition {value}"
        )),
    }
}

/// A step taken apart: its type, its conditions as published, and the rest.
fn split(step: &Value) -> (String, Vec<Value>, Value) {
    let mut step = decoded(step);
    let kind = step.get("type").and_then(Value::as_str);
    let kind = kind.unwrap_or("without a type").to_owned();
    let guards = match step.as_object_mut().and_then(|map| map.remove("guards")) {
        Some(Value::Array(guards)) => guards,
        Some(other) => vec![other],
        None => Vec::new(),
    };
    (kind, guards, step)
}

fn action(step: &Value) -> Attempt<Action> {
    match Action::deserialize(step).map_err(|e| unreadable(&e))? {
        Action::BootstrapPypy { abi_version } => {
            Err(format!("FERRO cannot prepare PyPy {abi_version}"))
        }
        action => Ok(action),
    }
}

/// Whether all the steps for this system are understood, before anything is installed.
pub fn check(steps: &[Value], linux: bool) -> Result<(), StepError> {
    for (index, step) in steps.iter().enumerate() {
        let (kind, guards, step) = split(step);
        let read = || -> Attempt {
            for value in &guards {
                if guard(value)? == (Guard::On { linux: !linux }) {
                    return Ok(());
                }
            }
            action(&step).map(drop)
        };
        read().map_err(|problem| StepError {
            step: index,
            kind,
            problem,
        })?;
    }
    Ok(())
}

/// [`check`] for the steps of another source, before its package is there: they change nothing
/// that is not its own.
pub fn check_another(context: &Context<'_>, steps: &[Value]) -> Result<(), StepError> {
    check(steps, context.linux)?;
    let runner = Runner::new(context);
    for (index, step) in steps.iter().enumerate() {
        let (kind, _, step) = split(step);
        let stays = action(&step).and_then(|action| runner.stays(&action));
        stays.map_err(|problem| StepError {
            step: index,
            kind,
            problem,
        })?;
    }
    Ok(())
}

/// Does the steps of a package that is in place and linked, in their order, until one
/// fails. Returns what the user should know.
///
/// They can be done again: it is what a new version does.
pub fn run(context: &Context<'_>, steps: &[Value]) -> Result<Vec<String>, StepError> {
    perform(context, steps, None)
}

/// [`run`] for one package among others: the caches they share are left in `caches`, to
/// be made once, when the files of all are there.
pub fn run_sharing(
    context: &Context<'_>,
    steps: &[Value],
    caches: &mut Caches,
) -> Result<Vec<String>, StepError> {
    perform(context, steps, Some(caches))
}

fn perform(
    context: &Context<'_>,
    steps: &[Value],
    mut caches: Option<&mut Caches>,
) -> Result<Vec<String>, StepError> {
    let mut runner = Runner::new(context);
    for (index, step) in steps.iter().enumerate() {
        let (kind, guards, step) = split(step);
        // A step is read after its conditions: one for another system may be unknown.
        let mut perform = || -> Attempt {
            if !runner.allowed(&guards)? {
                return Ok(());
            }
            let action = action(&step)?;
            if let Some(caches) = &mut caches {
                if caches::is_shared(&action) {
                    caches.want(action, &context.keg.name);
                    return Ok(());
                }
                if caches::may_read(&action) {
                    caches.make(context);
                }
            }
            runner.perform(action)
        };
        if let Err(problem) = perform() {
            for message in &runner.messages {
                tracing::warn!("{message}");
            }
            return Err(StepError {
                step: index,
                kind,
                problem,
            });
        }
    }
    Ok(runner.messages)
}

/// Removes, with the package, the links made for it that say so and still lead to it.
pub fn uninstall(context: &Context<'_>, steps: &[Value]) -> Result<(), StepError> {
    let runner = Runner::new(context);
    for (index, step) in steps.iter().enumerate() {
        let (kind, _, step) = split(step);
        // What could not be read was not done either.
        let Ok(Action::Symlink {
            source,
            target,
            uninstall: true,
            ..
        }) = action(&step)
        else {
            continue;
        };
        let remove = || -> Attempt {
            let (source, target) = (runner.resolve(&source)?, runner.resolve(&target)?);
            if fs::read_link(&target).is_ok_and(|found| found == source) {
                fs::remove_file(&target).map_err(because("remove", &target))?;
            }
            Ok(())
        };
        remove().map_err(|problem| StepError {
            step: index,
            kind,
            problem,
        })?;
    }
    Ok(())
}

/// Does the steps one by one. The casks use it too, whose steps are not all the same.
#[derive(Debug)]
pub(crate) struct Runner<'a> {
    context: &'a Context<'a>,
    /// Each condition is looked at once: steps that share it are one block, and the
    /// first may change what it is about.
    known: Vec<(Value, bool)>,
    pub(crate) messages: Vec<String>,
    /// The home directory of the programs that are run, made for the first of them.
    home: Option<command::Home>,
}

impl<'a> Runner<'a> {
    pub(crate) fn new(context: &'a Context<'a>) -> Runner<'a> {
        Runner {
            context,
            known: Vec::new(),
            messages: Vec::new(),
            home: None,
        }
    }

    pub(crate) fn step(&mut self, index: usize, step: &Value) -> Result<(), StepError> {
        let (kind, guards, step) = split(step);
        // A step is read after its conditions: one for another system may be unknown.
        let mut perform = || -> Attempt {
            if self.allowed(&guards)? {
                self.perform(action(&step)?)?;
            }
            Ok(())
        };
        perform().map_err(|problem| StepError {
            step: index,
            kind,
            problem,
        })
    }

    /// The paths a location of a step is about, there or not.
    pub(crate) fn paths(&self, location: &Value) -> Attempt<Vec<PathBuf>> {
        let location = Location::deserialize(location).map_err(|e| unreadable(&e))?;
        self.expand(&location)
    }

    /// The path a location of a step is about, which is not a pattern.
    pub(crate) fn path(&self, location: &Value) -> Attempt<PathBuf> {
        let location = Location::deserialize(location).map_err(|e| unreadable(&e))?;
        self.resolve(&location)
    }

    /// The pattern a location of a step is about, for the user to read; `None`: it is one
    /// path.
    pub(crate) fn pattern(&self, location: &Value) -> Attempt<Option<String>> {
        let location = Location::deserialize(location).map_err(|e| unreadable(&e))?;
        if !glob::is_pattern(&self.fill_path(&location, |_| String::new())?) {
            return Ok(None);
        }
        let path = self.fill_path(&location, str::to_owned)?;
        Ok(Some(match location.base {
            None | Some(Base::Absolute | Base::Relative | Base::SearchPath) => path,
            Some(base) => {
                let root = self.directory(base, location.formula.as_deref())?;
                text(&root.join(path))?
            }
        }))
    }

    /// A word that a program is given, with what the templates of the catalog stand for.
    pub(crate) fn text(&self, text: &str) -> Attempt<String> {
        match self.fill_with(text, str::to_owned)? {
            (text, false) => Ok(text),
            (_, true) => Err(format!(
                "this version of FERRO does not know a word in `{text}`"
            )),
        }
    }

    /// Whether the conditions of a step are met.
    pub(crate) fn allowed(&mut self, guards: &[Value]) -> Attempt<bool> {
        for value in guards {
            let known = self.known.iter().find(|(guard, _)| guard == value);
            let answer = match known {
                Some((_, answer)) => *answer,
                None => {
                    let exists = |location: &Location| -> Attempt<bool> {
                        Ok(self.expand(location)?.iter().any(|path| path.exists()))
                    };
                    let answer = match guard(value)? {
                        Guard::On { linux } => linux == self.context.linux,
                        Guard::Exists(location) => exists(&location)?,
                        Guard::Missing(location) => !exists(&location)?,
                    };
                    self.known.push((value.clone(), answer));
                    answer
                }
            };
            if !answer {
                return Ok(false);
            }
        }
        Ok(true)
    }

    fn root(&self) -> &'a Path {
        self.context.prefix.root()
    }

    fn keg(&self, path: &str) -> PathBuf {
        self.context.keg.path.join(path)
    }

    fn name(&self) -> &'a str {
        &self.context.keg.name
    }

    /// The version without its revision, and its first numbers: `3.15.3`, `3`, `3.15`.
    fn version(&self) -> (&'a str, String, String) {
        let (version, _) = version::split(&self.context.keg.version);
        let mut parts = version.split('.').map(|part| {
            let digits = part.bytes().take_while(u8::is_ascii_digit).count();
            if digits == 0 { part } else { &part[..digits] }
        });
        let major = parts.next().unwrap_or_default().to_owned();
        let both = match parts.next() {
            Some(minor) => format!("{major}.{minor}"),
            None => major.clone(),
        };
        (version, major, both)
    }

    fn user(&self) -> Attempt<&'a str> {
        let user = self.context.user.as_deref();
        user.ok_or_else(|| "the name of the user is not known (set `USER`)".to_owned())
    }

    fn directory(&self, base: Base, formula: Option<&str>) -> Attempt<PathBuf> {
        let named = || {
            formula
                .and_then(|name| name.rsplit('/').next())
                .filter(|name| crate::valid_name(name))
                .ok_or("it does not say of which package a directory is")
        };
        let (root, name) = (self.root(), self.name());
        Ok(match base {
            Base::HomebrewPrefix => root.to_path_buf(),
            // The version itself, not `opt`, which may still lead to another one.
            Base::Prefix => self.context.keg.path.clone(),
            Base::OptPrefix => self.context.prefix.opt(name),
            Base::Bin => self.keg("bin"),
            Base::Sbin => self.keg("sbin"),
            Base::Lib => self.keg("lib"),
            Base::Libexec => self.keg("libexec"),
            Base::Share => self.keg("share"),
            Base::Frameworks => self.keg("Frameworks"),
            Base::Pkgshare => self.keg("share").join(name),
            Base::Etc => root.join("etc"),
            Base::Var => root.join("var"),
            Base::Pkgetc => root.join("etc").join(name),
            Base::Rack => self.context.prefix.rack(name),
            Base::BashCompletion => self.keg("etc/bash_completion.d"),
            Base::ZshCompletion => self.keg("share/zsh/site-functions"),
            Base::FishCompletion => self.keg("share/fish/vendor_completions.d"),
            Base::PwshCompletion => self.keg("share/pwsh/completions"),
            Base::Home => self
                .context
                .home
                .clone()
                .ok_or("the home directory of the user is not known")?,
            Base::Temp => std::env::temp_dir(),
            Base::FormulaOptPrefix => self.context.prefix.opt(named()?),
            Base::FormulaPkgetc => root.join("etc").join(named()?),
            Base::Absolute | Base::Relative | Base::SearchPath => {
                return Err("a directory is used where it cannot be".to_owned());
            }
        })
    }

    /// What `{{token}}` stands for; `None` for what is not one: braces are ordinary
    /// text in a configuration.
    fn token(&self, token: &str) -> Attempt<Option<String>> {
        Ok(Some(match token {
            "HOMEBREW_BREW_FILE" => text(&self.root().join("bin/brew"))?,
            "HOMEBREW_PREFIX" => text(self.root())?,
            "HOMEBREW_CELLAR" => text(self.context.prefix.cellar())?,
            "formula_name" | "name" => self.name().to_owned(),
            "user" => self.user()?.to_owned(),
            "version" => self.version().0.to_owned(),
            "version.major" => self.version().1,
            "version.major_minor" => self.version().2,
            _ => match Base::deserialize(StrDeserializer::<TokenError>::new(token)) {
                Err(_)
                | Ok(
                    Base::Absolute
                    | Base::Relative
                    | Base::HomebrewPrefix
                    | Base::Frameworks
                    | Base::Home
                    | Base::FormulaOptPrefix
                    | Base::FormulaPkgetc
                    | Base::SearchPath,
                ) => return Ok(None),
                Ok(base) => text(&self.directory(base, None)?)?,
            },
        }))
    }

    /// `text` with its templates replaced, once: what they stand for is not read again.
    fn fill(&self, text: &str) -> Attempt<String> {
        Ok(self.fill_with(text, str::to_owned)?.0)
    }

    /// Also whether something that looks like a template is left.
    fn fill_with(&self, text: &str, quote: impl Fn(&str) -> String) -> Attempt<(String, bool)> {
        let (mut out, mut rest, mut left) = (String::new(), text, false);
        while let Some(start) = rest.find("{{") {
            out.push_str(&rest[..start]);
            rest = &rest[start..];
            let token = rest[2..].split_once("}}").map(|(token, _)| token);
            let token = token.filter(|t| {
                t.starts_with(|c: char| c.is_ascii_alphabetic() || c == '_')
                    && t.bytes()
                        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'.'))
            });
            let value = match token {
                Some(token) => self.token(token)?.map(|value| (value, token.len() + 4)),
                None => None,
            };
            left |= token.is_some() && value.is_none();
            match value {
                Some((value, length)) => {
                    out.push_str(&quote(&value));
                    rest = &rest[length..];
                }
                None => {
                    out.push('{');
                    rest = &rest[1..];
                }
            }
        }
        out.push_str(rest);
        Ok((out, left))
    }

    /// The text of a path: there, a template that is not known is a mistake.
    fn fill_path(&self, location: &Location, quote: impl Fn(&str) -> String) -> Attempt<String> {
        match self.fill_with(&location.path, quote)? {
            (text, false) => Ok(text),
            (_, true) => Err(format!(
                "this version of FERRO does not know a word in `{}`",
                location.path
            )),
        }
    }

    fn resolve(&self, location: &Location) -> Attempt<PathBuf> {
        let path = self.fill_path(location, str::to_owned)?;
        match location.base {
            None | Some(Base::Absolute) => self.absolute(&path),
            Some(Base::Relative) => Ok(PathBuf::from(path)),
            Some(base) => {
                let root = self.directory(base, location.formula.as_deref())?;
                Ok(normalize(&root.join(path)))
            }
        }
    }

    fn absolute(&self, path: &str) -> Attempt<PathBuf> {
        if let Some(rest) = path.strip_prefix('~')
            && (rest.is_empty() || rest.starts_with('/'))
        {
            let home = self.directory(Base::Home, None)?;
            return Ok(normalize(&home.join(rest.trim_start_matches('/'))));
        }
        if path.starts_with('/') {
            Ok(normalize(Path::new(path)))
        } else {
            Err(format!("`{path}` does not say where it is"))
        }
    }

    /// The paths a pattern matches; the path itself, there or not, when it is not one.
    fn expand(&self, location: &Location) -> Attempt<Vec<PathBuf>> {
        let search = location.base == Some(Base::SearchPath);
        // The user's directories may have these characters: they are not a pattern.
        let pattern = glob::is_pattern(&self.fill_path(location, |_| String::new())?);
        if !search && !pattern {
            return Ok(vec![self.resolve(location)?]);
        }
        let path = self.fill_path(location, glob::escape)?;
        let roots: Vec<PathBuf> = match location.base {
            None | Some(Base::Absolute) if path.starts_with('/') => vec![PathBuf::new()],
            None | Some(Base::Absolute | Base::Relative) => {
                return Err(format!("`{path}` does not say where it is"));
            }
            Some(Base::SearchPath) => {
                let path = self.context.path.clone().unwrap_or_default();
                std::env::split_paths(&path).collect()
            }
            Some(base) => vec![self.directory(base, location.formula.as_deref())?],
        };
        let mut found = Vec::new();
        for root in roots {
            let pattern = format!("{}/{path}", glob::escape(&text(&root)?));
            // Without `..`, what is found can be compared with other paths.
            found.extend(glob::glob(&text(&normalize(Path::new(&pattern)))?));
        }
        Ok(found)
    }

    /// The one path a `source` is about.
    fn source(&self, location: &Location, pattern: bool) -> Attempt<PathBuf> {
        if !pattern {
            return self.resolve(location);
        }
        let mut found = self.expand(location)?;
        found.retain(|path| present(path));
        match (found.pop(), found.is_empty()) {
            (Some(path), true) => Ok(path),
            (None, _) => Err(format!("nothing matches `{}`", location.path)),
            (Some(_), false) => Err(format!(
                "`{}` should match one file, not {}",
                location.path,
                found.len() + 1
            )),
        }
    }

    /// Whether a step of another source changes only what it may.
    fn stays(&self, action: &Action) -> Attempt {
        let (mut from, mut to, mut links) = (Vec::new(), Vec::new(), Vec::new());
        let mut empty = None;
        match action {
            Action::MkdirP { path } => empty = Some(path),
            Action::Touch { path }
            | Action::Write { path, .. }
            | Action::Inreplace { path, .. } => to.push(path),
            Action::SetPermissions { paths, .. } => to.extend(paths),
            Action::Move { source, target, .. } => {
                links.push(source);
                to.push(target);
            }
            Action::Copy { source, target, .. } => {
                from.push((source, true));
                to.push(target);
            }
            Action::Symlink { source, target, .. } => {
                from.push((source, false));
                links.push(target);
            }
            Action::Remove { paths, .. } => links.extend(paths),
            // Shown before anything is installed.
            Action::Run { stdout_path, .. } => to.extend(stdout_path),
            Action::Warn { .. } => {}
            _ => return Err("only the packages of Homebrew itself can do this".to_owned()),
        }
        let root = self.root();
        let own = [
            self.context.keg.path.clone(),
            root.join("opt").join(&self.context.keg.name),
            root.join("etc"),
            root.join("var"),
        ];
        let within = |path: &Path, places: &[PathBuf], follows: bool| -> Attempt {
            let refused = || format!("it would change {}, which is not its own", path.display());
            let place = places.iter().find(|place| path.starts_with(place));
            let place = place.ok_or_else(refused)?;
            let real = |path: &Path| path.canonicalize().map_err(|_| refused());
            // Of what is not there yet, nothing leads away.
            if !present(place) {
                return Ok(());
            }
            // The deepest that is there: the rest is to be made. What is itself changed is
            // looked at through the link that it can be.
            let skipped = usize::from(!follows && path != place);
            let there = path.ancestors().skip(skipped).find(|above| present(above));
            let there = real(there.unwrap_or(Path::new("/")))?;
            let is_in = there.starts_with(real(place)?);
            is_in.then_some(()).ok_or_else(refused)
        };
        // Directories where extensions go, as those of PHP: nothing there is changed.
        if let Some(location) = empty {
            let mut places = own.to_vec();
            places.extend(["share", "lib"].map(|name| root.join(name)));
            within(&self.resolve(location)?, &places, true)?;
        }
        for location in to {
            for path in self.expand(location)? {
                within(&path, &own, true)?;
            }
        }
        for location in links {
            for path in self.expand(location)? {
                within(&path, &own, false)?;
            }
        }
        for (location, follows) in from {
            for path in self.expand(location)? {
                within(&path, &[root.to_path_buf()], follows)?;
            }
        }
        Ok(())
    }

    fn perform(&mut self, action: Action) -> Attempt {
        if self.context.apart {
            self.stays(&action)?;
        }
        match action {
            Action::MkdirP { path } => directory(&self.resolve(&path)?),
            Action::Touch { path } => touch(&self.resolve(&path)?),
            Action::Write {
                path,
                content,
                overwrite,
            } => {
                let path = self.resolve(&path)?;
                if overwrite || !path.exists() {
                    write(&path, self.fill(&content)?.as_bytes())?;
                }
                Ok(())
            }
            Action::Move {
                source,
                target,
                source_glob,
                overwrite,
            } => move_to(
                &self.source(&source, source_glob)?,
                &self.resolve(&target)?,
                overwrite,
            ),
            Action::Copy {
                source,
                target,
                source_glob,
                recursive,
                overwrite,
            } => {
                let source = self.source(&source, source_glob)?;
                let target = inside(&source, &self.resolve(&target)?)?;
                if overwrite == Some(false) && target.exists() {
                    return Err(format!("{} is there already", target.display()));
                }
                if !recursive && source.is_dir() {
                    return Err(format!("{} is a directory", source.display()));
                }
                if !is_link(&target) && same(&source, &target) {
                    return Err(format!("{} would be copied over itself", source.display()));
                }
                copy_tree(&source, &target, true).map_err(because("write", &target))
            }
            Action::Symlink {
                source,
                target,
                source_glob,
                force,
                uninstall: _,
            } => {
                let target = self.resolve(&target)?;
                if !source_glob {
                    return link(&self.resolve(&source)?, &target, force);
                }
                let sources = self.expand(&source)?;
                match sources.as_slice() {
                    [] => Ok(()),
                    [source] if !target.is_dir() => link(source, &target, force),
                    sources => {
                        for source in sources {
                            let name = source.file_name().unwrap_or_default();
                            link(source, &target.join(name), force)?;
                        }
                        Ok(())
                    }
                }
            }
            Action::Remove {
                paths,
                recursive,
                symlink_target_contains,
            } => {
                for path in &paths {
                    for path in self.expand(path)? {
                        self.remove(&path, recursive, symlink_target_contains.as_deref())?;
                    }
                }
                Ok(())
            }
            Action::LinkDir { source, target } => {
                link_dir(&self.resolve(&source)?, &self.resolve(&target)?)
            }
            Action::LinkChildren {
                source,
                target,
                prefix,
                suffix,
            } => {
                let (source, target) = (self.resolve(&source)?, self.resolve(&target)?);
                let (prefix, suffix) = (self.fill(&prefix)?, self.fill(&suffix)?);
                directory(&target)?;
                for child in children(&source)? {
                    let mut name = OsString::from(&prefix);
                    name.push(child.file_name().unwrap_or_default());
                    name.push(&suffix);
                    link_relative(&child, &target.join(name))?;
                }
                Ok(())
            }
            Action::SetPermissions {
                paths,
                permissions,
                non_recursive,
            } => {
                for path in &paths {
                    for path in self.expand(path)? {
                        if path.exists() {
                            set_permissions(&path, &permissions, !non_recursive)?;
                        }
                    }
                }
                Ok(())
            }
            Action::Inreplace {
                path,
                before,
                after,
                regexp,
                skip_audit,
                first_only,
            } => {
                let path = self.resolve(&path)?;
                // A path in an expression is only itself.
                let quote = |value: &str| match regexp {
                    true => regex::escape(value),
                    false => value.to_owned(),
                };
                let (before, after) = (self.fill_with(&before, quote)?.0, self.fill(&after)?);
                let text = fs::read(&path).map_err(because("read", &path))?;
                let (new, count) = replace(&text, &before, &after, regexp, first_only)?;
                if count == 0 && !skip_audit {
                    return Err(format!("`{before}` is not in {}", path.display()));
                }
                if new != text {
                    write(&path, &new)?;
                }
                Ok(())
            }
            Action::Warn { message } => {
                let message = self.fill(&message)?;
                self.messages.push(message);
                Ok(())
            }
            Action::Run {
                command,
                args,
                env,
                stdin_path,
                stdout_path,
                chdir,
                allow_failure,
            } => {
                let resolve = |location: &Option<Location>| {
                    location.as_ref().map(|l| self.resolve(l)).transpose()
                };
                let call = Call {
                    // Without a directory, a name to look for in the `PATH`.
                    program: match command.base {
                        None => PathBuf::from(self.fill_path(&command, str::to_owned)?),
                        Some(_) => self.resolve(&command)?,
                    },
                    args: args
                        .iter()
                        .map(|arg| Ok(self.fill(arg)?.into()))
                        .collect::<Attempt<_>>()?,
                    env: env
                        .iter()
                        .map(|(name, value)| match value {
                            Value::String(value) => Ok((name.clone(), self.fill(value)?)),
                            other => Ok((name.clone(), other.to_string())),
                        })
                        .collect::<Attempt<_>>()?,
                    stdin: resolve(&stdin_path)?,
                    directory: resolve(&chdir)?,
                    ..Call::default()
                };
                let output = resolve(&stdout_path)?;
                match self.call(&call) {
                    Ok(printed) => output.map_or(Ok(()), |path| write(&path, &printed)),
                    Err(problem) if allow_failure => {
                        tracing::info!("{problem}");
                        Ok(())
                    }
                    Err(problem) => Err(problem),
                }
            }
            Action::TerminateProcess { name } => {
                let name = self.fill(&name)?;
                self.terminate(&name)
            }
            Action::ChangeDylibId {
                source,
                id,
                resolve_source,
            } => {
                let (mut source, id) = (self.resolve(&source)?, self.fill(&id)?);
                if resolve_source {
                    source = source.canonicalize().map_err(because("read", &source))?;
                }
                self.change_dylib_id(&source, &id)
            }
            Action::InitDataDir {
                path,
                using,
                locale,
            } => self.init_data_dir(&self.resolve(&path)?, using, locale.as_deref()),
            Action::InstallGzippedExecutable { source, target } => {
                self.install_gzipped(&self.resolve(&source)?, &self.resolve(&target)?)
            }
            Action::CompileGsettingsSchemas { path } => {
                self.tool("glib", "glib-compile-schemas", &[], Some(&path))
            }
            Action::GioQuerymodules { path } => {
                self.tool("glib", "gio-querymodules", &[], Some(&path))
            }
            Action::GtkUpdateIconCache { path } => {
                let options = ["-q", "-t", "-f"];
                if self.context.prefix.kegs("gtk4").is_empty() {
                    self.tool("gtk+3", "gtk3-update-icon-cache", &options, Some(&path))
                } else {
                    self.tool("gtk4", "gtk4-update-icon-cache", &options, Some(&path))
                }
            }
            Action::UpdateMimeDatabase { path } => {
                self.tool("shared-mime-info", "update-mime-database", &[], Some(&path))
            }
            Action::UpdateDesktopDatabase { path } => self.tool(
                "desktop-file-utils",
                "update-desktop-database",
                &[],
                Some(&path),
            ),
            Action::GdkPixbufQueryLoaders {} => self.tool(
                "gdk-pixbuf",
                "gdk-pixbuf-query-loaders",
                &["--update-cache"],
                None,
            ),
            Action::ConfigureGccRuntime {} => self.configure_gcc(),
            Action::ConfigureGlibcRuntime {} => self.configure_glibc(),
            Action::ConfigureClangSystem {} => self.configure_clang(),
            Action::ConfigurePhp {} => self.configure_php(),
            Action::BootstrapCpython {} => self.bootstrap_cpython(),
            // Refused when it is read.
            Action::BootstrapPypy { .. } => Ok(()),
        }
    }

    fn remove(&self, path: &Path, recursive: bool, target_contains: Option<&str>) -> Attempt {
        if let Some(wanted) = target_contains
            && !fs::read_link(path).is_ok_and(|t| t.to_string_lossy().contains(wanted))
        {
            return Ok(());
        }
        // No step has a reason for these, and the user's packages are in them.
        if self.root().starts_with(path) || self.context.prefix.cellar().starts_with(path) {
            return Err(format!("it would remove {}", path.display()));
        }
        if is_real_dir(path) && !recursive {
            return Ok(());
        }
        remove_any(path).map_err(because("remove", path))
    }
}

/// A path as text, for a configuration or a pattern.
fn text(path: &Path) -> Attempt<String> {
    path.to_str().map(str::to_owned).ok_or_else(|| {
        format!(
            "{} has characters that are not text (UTF-8)",
            path.display()
        )
    })
}

fn directory(path: &Path) -> Attempt {
    fs::create_dir_all(path).map_err(because("create", path))
}

fn parent(path: &Path) -> Attempt {
    path.parent().map_or(Ok(()), directory)
}

/// The entries of a directory, sorted.
fn children(path: &Path) -> Attempt<Vec<PathBuf>> {
    let mut paths: Vec<PathBuf> = fs::read_dir(path)
        .and_then(|entries| entries.map(|e| e.map(|e| e.path())).collect())
        .map_err(because("read", path))?;
    paths.sort();
    Ok(paths)
}

/// Writes a file and the directories above it; through a link, the file it leads to.
fn write(path: &Path, content: &[u8]) -> Attempt {
    parent(path)?;
    let real = path.canonicalize().unwrap_or_else(|_| path.to_path_buf());
    write_atomically(&real, content).map_err(|e| e.to_string())
}

fn touch(path: &Path) -> Attempt {
    parent(path)?;
    let result = match fs::File::create_new(path) {
        // Its owner may do it even when the file cannot be written.
        Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {
            let now = std::time::SystemTime::now();
            let times = fs::FileTimes::new().set_accessed(now).set_modified(now);
            fs::File::open(path).and_then(|file| file.set_times(times))
        }
        result => result.map(drop),
    };
    result.map_err(because("write", path))
}

/// Where `source` goes: in `target` when it is a directory. Makes those above.
fn inside(source: &Path, target: &Path) -> Attempt<PathBuf> {
    parent(target)?;
    Ok(match source.file_name() {
        Some(name) if target.is_dir() => target.join(name),
        _ => target.to_path_buf(),
    })
}

/// Whether two paths lead to the same file or directory, through links or not.
fn same(a: &Path, b: &Path) -> bool {
    match (fs::metadata(a), fs::metadata(b)) {
        (Ok(a), Ok(b)) => (a.dev(), a.ino()) == (b.dev(), b.ino()),
        _ => false,
    }
}

fn move_to(source: &Path, target: &Path, overwrite: bool) -> Attempt {
    let target = inside(source, target)?;
    // Already there, by another way: replacing it would remove it.
    if !is_link(source) && !is_link(&target) && same(source, &target) {
        return Ok(());
    }
    if target.exists() && !overwrite {
        return Err(format!("{} is there already", target.display()));
    }
    if overwrite && target != source && present(source) {
        remove_any(&target).map_err(because("remove", &target))?;
    }
    match fs::rename(source, &target) {
        // `var` may be on another disk.
        Err(e) if e.kind() == io::ErrorKind::CrossesDevices => {
            copy_tree(source, &target, false)
                .and_then(|()| keep_modes(source, &target))
                .map_err(because("write", &target))?;
            remove_any(source).map_err(because("remove", source))
        }
        result => result.map_err(because("move", source)),
    }
}

/// Gives a copy the permissions of what it is the copy of.
fn keep_modes(from: &Path, to: &Path) -> io::Result<()> {
    let meta = from.symlink_metadata()?;
    if meta.is_symlink() {
        return Ok(());
    }
    if meta.is_dir() {
        for entry in fs::read_dir(from)? {
            let name = entry?.file_name();
            keep_modes(&from.join(&name), &to.join(&name))?;
        }
    }
    fs::set_permissions(to, meta.permissions())
}

/// Copies a file, or a directory into the one that is there. Links are copied as they
/// are, except the first one when `follow`; those in the way are replaced, since they
/// may lead into another package.
fn copy_tree(from: &Path, to: &Path, follow: bool) -> io::Result<()> {
    let meta = if follow {
        fs::metadata(from)?
    } else {
        from.symlink_metadata()?
    };
    if meta.is_dir() {
        if !is_real_dir(to) {
            remove_any(to)?;
            fs::create_dir(to)?;
        }
        for entry in fs::read_dir(from)? {
            let entry = entry?;
            copy_tree(&entry.path(), &to.join(entry.file_name()), false)?;
        }
        return Ok(());
    }
    // Inside a directory a file is a new one, with the permissions it comes with.
    if is_link(to) || (!follow && !is_real_dir(to)) {
        remove_any(to)?;
    }
    if meta.is_symlink() {
        return symlink(fs::read_link(from)?, to);
    }
    match copy_file(from, to) {
        // The files of packages cannot be written, and their copies neither.
        Err(e) if e.kind() == io::ErrorKind::PermissionDenied && to.is_file() => {
            fs::remove_file(to)?;
            copy_file(from, to)
        }
        result => result,
    }
}

/// A link holding exactly `source`, which may not be there yet.
fn link(source: &Path, target: &Path, force: bool) -> Attempt {
    parent(target)?;
    let above = target.parent().unwrap_or(Path::new("/"));
    if force && !is_link(target) && same(&above.join(source), target) {
        // The file itself: the link would replace it and lead nowhere.
        return Ok(());
    }
    if force && !is_real_dir(target) {
        remove_any(target).map_err(because("remove", target))?;
    }
    symlink(source, target).map_err(because("link", target))
}

/// A link to `source` from where `target` really is, in place of what is there.
fn link_relative(source: &Path, target: &Path) -> Attempt {
    parent(target)?;
    let real = |path: &Path| -> PathBuf {
        let above = path.parent().and_then(|p| p.canonicalize().ok());
        match (above, path.file_name()) {
            (Some(above), Some(name)) => above.join(name),
            _ => path.to_path_buf(),
        }
    };
    let (source, target) = (real(source), real(target));
    let from = target.parent().unwrap_or(Path::new("/"));
    link(&relative(from, &source), &target, true)
}

/// Links each file of a directory in `target`, whose directories are real ones: several
/// packages have files there.
fn link_dir(source: &Path, target: &Path) -> Attempt {
    if !is_real_dir(target) {
        remove_any(target).map_err(because("remove", target))?;
        directory(target)?;
    }
    for child in children(source)? {
        let name = child.file_name().unwrap_or_default();
        let place = target.join(name);
        if name == ".DS_Store" {
        } else if is_real_dir(&child) {
            link_dir(&child, &place)?;
        } else if !is_real_dir(&place) {
            link_relative(&child, &place)?;
        }
    }
    Ok(())
}

fn set_permissions(path: &Path, permissions: &str, recursive: bool) -> Attempt {
    let current = fs::metadata(path).map_err(because("read", path))?;
    let mode = new_mode(
        current.permissions().mode() & 0o7777,
        current.is_dir(),
        permissions,
    )
    .ok_or_else(|| format!("this version of FERRO does not know the mode `{permissions}`"))?;
    fs::set_permissions(path, fs::Permissions::from_mode(mode))
        .map_err(because("change the permissions of", path))?;
    if recursive && current.is_dir() {
        for child in children(path)? {
            if !is_link(&child) {
                set_permissions(&child, permissions, true)?;
            }
        }
    }
    Ok(())
}

/// `mode` changed as `chmod` does: `0755`, `u+w`, `go-w,u=rwX`. Where who it is for is not
/// said, it is for all, but that others cannot write (the umask of nearly everyone).
fn new_mode(mode: u32, is_directory: bool, change: &str) -> Option<u32> {
    if !change.is_empty() && change.bytes().all(|b| b.is_ascii_digit()) {
        return u32::from_str_radix(change, 8).ok().filter(|m| *m <= 0o7777);
    }
    change.split(',').try_fold(mode, |mode, clause| {
        let at = clause.find(['+', '-', '='])?;
        let who = clause[..at].chars().try_fold(0, |bits, c| {
            Some(
                bits | match c {
                    'u' => 0o700,
                    'g' => 0o070,
                    'o' => 0o007,
                    'a' => 0o777,
                    _ => return None,
                },
            )
        })?;
        let who = if at == 0 { 0o755 } else { who };
        let what = clause[at + 1..].chars().try_fold(0, |bits, c| {
            Some(
                bits | match c {
                    'r' => 0o444,
                    'w' => 0o222,
                    'x' => 0o111,
                    'X' if is_directory || mode & 0o111 != 0 => 0o111,
                    'X' => 0,
                    _ => return None,
                },
            )
        })?;
        match clause.as_bytes()[at] {
            b'+' => Some(mode | who & what),
            b'-' => Some(mode & !(who & what)),
            _ => Some(mode & !who | who & what),
        }
    })
}

/// Replaces `before` in a file, as bytes; also how many times. The expressions are
/// Ruby's: `^` and `$` are the ends of each line, `\1` is a group.
fn replace(
    text: &[u8],
    before: &str,
    after: &str,
    regexp: bool,
    first_only: bool,
) -> Attempt<(Vec<u8>, usize)> {
    let (pattern, after) = if regexp {
        let mut out = String::new();
        let mut chars = after.chars().peekable();
        while let Some(c) = chars.next() {
            match (c, chars.peek().copied()) {
                ('\\', Some(digit)) if digit.is_ascii_digit() => {
                    out.push_str(&format!("${{{digit}}}"));
                    chars.next();
                }
                ('$', _) => out.push_str("$$"),
                _ => out.push(c),
            }
        }
        (format!("(?m){before}"), out)
    } else {
        (regex::escape(before), after.replace('$', "$$"))
    };
    let pattern = regex::bytes::Regex::new(&pattern)
        .map_err(|_| format!("the expression `{before}` cannot be read"))?;
    let limit = usize::from(first_only);
    let count = pattern.find_iter(text).count();
    let new = pattern.replacen(text, limit, after.as_bytes()).into_owned();
    Ok((new, count))
}

#[cfg(test)]
mod tests;
