//! The words of a formula.

use serde_json::{Map, Value as Json, json};

use super::eval::{Answer, Called, Fork, Run, Value, Words, joined};
use super::keg::{Action, Files, Only, Spot, Target, exec_script};
use super::needs;
use super::steps::{Bases, Command, Steps};
use super::syntax::{Code, Span};
use super::{
    BUILD, Package, Refusal, Source, System, address, digest, one_text, published, retired,
};
use crate::tapversion::tokens::What;
use crate::tapversion::{self, Sort};
use crate::{api, tag, valid_version, version};

/// What of the formula is being read.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Place {
    /// What it says of itself.
    Class,
    Bottle,
    Service,
    /// How its files are put in place.
    Install,
    /// What is done once it is.
    After,
    /// A text for the user.
    Caveats,
}

struct Reader<'s> {
    system: &'s System<'s>,
    name: &'s str,
    place: Place,
    /// As the catalog of Homebrew says it.
    raw: Map<String, Json>,
    version: Option<String>,
    revision: u32,
    url: Option<String>,
    /// Not unpacked.
    whole: bool,
    /// Its address cannot be asked, which only counts when nothing is compiled of it.
    away: Option<Refusal>,
    /// Its files are those of a Git repository: only what is compiled of it can be had.
    git: bool,
    /// The tag of them.
    tagged: Option<String>,
    sha256: Option<String>,
    /// The dependencies it takes unless told otherwise.
    recommended: Vec<String>,
    patched: bool,
    bottle: Bottle,
    actions: Vec<Action>,
    after: Vec<Json>,
    notes: Vec<String>,
    /// The file whose text is being changed.
    changes: Option<Spot>,
    /// The directories that `cd "src" do` is in.
    within: Vec<String>,
    /// Its formula had the program write its completions, which is not done here.
    unmade: bool,
    /// The programs of its own that its formula runs once it is installed.
    runs: Vec<String>,
    /// What it asks to leave as it is.
    untouched: Vec<Action>,
    /// What is done before a condition, and when it holds.
    forks: Vec<(Vec<Action>, Vec<Action>)>,
}

/// What is said when the program itself would write its completions.
const UNMADE: &str =
    "its completions for the shell are not made: its formula runs the program for that";

#[derive(Default)]
struct Bottle {
    root: Option<String>,
    rebuild: u32,
    cellar: Option<String>,
    /// Each system, where it was made for, and its SHA-256.
    files: Vec<(String, String, String)>,
}

/// What a formula has that is of no use here.
const ASIDE: [&str; 21] = [
    "autobump!",
    "compatibility_version",
    "cxxstdlib_check",
    "deny_network_access!",
    "deprecated_option",
    "env",
    "fails_with",
    "go_resource",
    "head",
    "include",
    "livecheck",
    "mirror",
    "no_autobump!",
    "option",
    "preserve_rpath",
    "plist_options",
    "pypi_packages",
    "resource",
    "stable!",
    "test",
    "allow_network_access!",
];

/// Where a compiled package was made for, when it does not say: the usual place of its system.
fn usual_cellar(tag: &str) -> String {
    let root = match tag {
        _ if tag.ends_with("_linux") => "/home/linuxbrew/.linuxbrew",
        _ if tag.starts_with("arm64_") => "/opt/homebrew",
        _ => "/usr/local",
    };
    format!("{root}/Cellar")
}

/// Whether `chmod` makes programs of files, or no longer (`+x`, `go-x`, `u=rw`); `None`: it
/// changes something else.
fn makes_programs(mode: &str) -> Answer<Option<bool>> {
    if let Ok(mode) = i64::from_str_radix(mode, 8) {
        return Ok(Some(mode & 0o111 != 0));
    }
    let mut makes = None;
    for clause in mode.split(',') {
        let at = clause.find(['+', '-', '=']);
        let at = at.ok_or_else(|| Refusal::word("chmod"))?;
        let what = &clause[at + 1..];
        match (clause.as_bytes()[at], what.contains(['x', 'X'])) {
            (b'-', true) => makes = Some(false),
            (b'=', runs) => makes = Some(runs),
            (_, true) => makes = Some(true),
            _ => {}
        }
    }
    Ok(makes)
}

/// The directories of a package, by the word for each.
fn directory(word: &str, name: &str) -> Option<String> {
    Some(match word {
        "prefix" => String::new(),
        "bin" | "sbin" | "lib" | "libexec" | "include" | "share" => word.to_owned(),
        "frameworks" => "Frameworks".to_owned(),
        "man" => "share/man".to_owned(),
        "man1" | "man2" | "man3" | "man4" | "man5" | "man6" | "man7" | "man8" => {
            format!("share/man/{word}")
        }
        "doc" => format!("share/doc/{name}"),
        "info" => "share/info".to_owned(),
        "pkgshare" => format!("share/{name}"),
        "elisp" => format!("share/emacs/site-lisp/{name}"),
        "bash_completion" => "etc/bash_completion.d".to_owned(),
        "zsh_completion" | "zsh_function" => "share/zsh/site-functions".to_owned(),
        "fish_completion" => "share/fish/vendor_completions.d".to_owned(),
        "fish_function" => "share/fish/vendor_functions.d".to_owned(),
        "pwsh_completion" => "share/pwsh/completions".to_owned(),
        _ => return None,
    })
}

/// Reads the formula of `code`.
pub(super) fn read(name: &str, code: &Code<'_>, system: &System<'_>) -> Answer<Package> {
    let mut reader = Reader {
        system,
        name,
        place: Place::Class,
        raw: Map::new(),
        version: None,
        revision: 0,
        url: None,
        whole: false,
        away: None,
        git: false,
        tagged: None,
        sha256: None,
        recommended: Vec::new(),
        patched: false,
        bottle: Bottle::default(),
        actions: Vec::new(),
        after: Vec::new(),
        notes: Vec::new(),
        changes: None,
        within: Vec::new(),
        runs: Vec::new(),
        untouched: Vec::new(),
        unmade: false,
        forks: Vec::new(),
    };
    let mut run = Run::new(code, system);
    let inside = class(name, code)?;
    run.block(code, &mut reader, inside)?;
    reader.finish(code, &mut run)
}

/// What is between `class Name < Formula` and its `end`. Before it, a file can only ask for
/// others.
fn class(name: &str, code: &Code<'_>) -> Answer<Span> {
    let mut found = None;
    for statement in code.statements(code.all()) {
        let at = statement.from;
        match code.what(at) {
            What::Word("class") => {
                let class = match (code.what(at + 1), code.source(at + 2), code.what(at + 3)) {
                    (What::Word(class), "<", What::Word("Formula")) => class,
                    _ => continue,
                };
                let is_it = tapversion::Found {
                    sort: Sort::Formula,
                    name: class.to_owned(),
                    version: String::new(),
                    revision: 0,
                    version_scheme: 0,
                    auto_updates: false,
                };
                if !is_it.is_of(name) {
                    return Err(Refusal::said("its file is about another package"));
                }
                if found.is_some() {
                    return Err(tapversion::Unknown::Several.into());
                }
                found = Some(Span {
                    from: at + 4,
                    to: statement.to - 1,
                });
            }
            // What they have can only be used by a word that is refused.
            What::Word("require" | "require_relative" | "module") | What::Line => {}
            _ => return Err(tapversion::Unknown::Neither.into()),
        }
    }
    found.ok_or_else(|| tapversion::Unknown::Neither.into())
}

impl Reader<'_> {
    fn put(&mut self, field: &str, value: Json) {
        self.raw.insert(field.to_owned(), value);
    }

    fn push(&mut self, field: &str, value: Json) {
        let list = self.raw.entry(field).or_insert_with(|| json!([]));
        if let Some(list) = list.as_array_mut() {
            list.push(value);
        }
    }

    /// Its version, which Homebrew finds in its address when it is not said.
    fn stable(&self) -> Answer<String> {
        let tagged = self.tagged.as_deref();
        let version = match (&self.version, &self.url) {
            (Some(version), _) => Some(version.clone()),
            (None, Some(_)) if self.git => {
                let version = tagged.and_then(tapversion::version_of_tag);
                version.map(str::to_owned)
            }
            (None, Some(url)) => tapversion::version_of_address(url).map(str::to_owned),
            (None, None) => return Err(tapversion::Unknown::Unsaid.into()),
        };
        let version = version.ok_or(Refusal::said("its version is not one that is found here"))?;
        match valid_version(&version) && tapversion::usable(&version) {
            true => Ok(version),
            false => Err(Refusal::said("its version cannot be one")),
        }
    }

    /// Where the package will be.
    fn keg(&self) -> Answer<String> {
        let version = version::join(&self.stable()?, self.revision);
        Ok(format!("{}/{}/{version}", self.system.cellar(), self.name))
    }

    fn opt(&self, name: &str) -> String {
        format!("{}/opt/{name}", self.system.root())
    }

    /// A place among the files that are unpacked, or those of the package.
    fn spot(&self, value: &Value) -> Answer<Spot> {
        let path = match value {
            Value::Path(path) => path.as_str(),
            Value::Text(path) if !path.starts_with('/') => {
                let mut whole = self.within.join("/");
                if !whole.is_empty() {
                    whole.push('/');
                }
                return Spot::new(&(whole + path), false).ok_or_else(climbs);
            }
            Value::Text(path) => path.as_str(),
            _ => return Err(Refusal::said("it moves something that is not a file")),
        };
        let below = |root: &str| -> Option<String> {
            let rest = path.strip_prefix(root)?;
            (rest.is_empty() || rest.starts_with('/')).then(|| rest.trim_matches('/').to_owned())
        };
        if let Some(rest) = below(BUILD) {
            return Spot::new(&rest, false).ok_or_else(climbs);
        }
        if let Some(rest) = below(&self.keg()?) {
            return Spot::new(&rest, true).ok_or_else(climbs);
        }
        // A configuration comes with the package, and goes in the shared directory as those
        // of homebrew/core: never over what the user changed.
        for shared in ["etc", "var"] {
            if let Some(rest) = below(&format!("{}/{shared}", self.system.root())) {
                return Spot::new(&format!(".bottle/{shared}/{rest}"), true).ok_or_else(climbs);
            }
        }
        Err(Refusal::said("it writes outside of its own directory"))
    }

    fn in_keg(&self, value: &Value) -> Answer<String> {
        match self.spot(value)? {
            Spot::Keg(path) => Ok(path),
            Spot::Build(_) => Err(Refusal::said("it links to what is not kept")),
        }
    }

    fn files(&self, value: &Value) -> Answer<Files> {
        Ok(match value {
            Value::Files { pattern, only } => Files {
                spot: self.spot(&Value::Text(pattern.clone()))?,
                pattern: true,
                only: *only,
            },
            Value::Text(path) | Value::Path(path) if path.ends_with("/.") => {
                return Err(Refusal::said(
                    "it takes what is in a directory, by its name",
                ));
            }
            value => Files {
                spot: self.spot(value)?,
                pattern: false,
                only: None,
            },
        })
    }

    /// `bin.install "a", "b" => "c", Dir["*"]`.
    fn install(&mut self, to: &str, call: &Called<'_>) -> Answer<()> {
        for given in call.args.iter().cloned().flat_map(Value::list) {
            match given {
                Value::Map(renamed) => {
                    for (from, name) in renamed {
                        let from = match from {
                            Value::List(all) => all.iter().map(|f| self.files(f)).collect(),
                            from => self.files(&from).map(|from| vec![from]),
                        }?;
                        self.actions.push(Action::Install {
                            from,
                            to: to.to_owned(),
                            name: Some(plain_name(&name)?),
                        });
                    }
                }
                from => {
                    let from = vec![self.files(&from)?];
                    let to = to.to_owned();
                    let name = None;
                    let completions = to.contains("completion") || to.contains("functions");
                    let missing = (self.unmade && completions).then(|| from[0].clone());
                    let action = Action::Install { from, to, name };
                    self.actions.push(match missing {
                        // Those that the program would have written, or some that are there.
                        Some(files) => Action::If {
                            files,
                            there: true,
                            then: vec![action],
                            otherwise: Vec::new(),
                        },
                        None => action,
                    });
                }
            }
        }
        Ok(())
    }

    /// `bin.install_symlink libexec/"a", libexec/"b" => "c"`.
    fn link(&mut self, to: &str, call: &Called<'_>) -> Answer<()> {
        let target = |reader: &Self, value: &Value| -> Answer<Target> {
            match value {
                Value::Text(path) if !path.starts_with('/') => {
                    let fine = Spot::new(path, true).is_some();
                    match fine {
                        true => Ok(Target::Beside(path.clone())),
                        false => Err(climbs()),
                    }
                }
                Value::Path(path)
                    if path.starts_with(&format!("{}/opt/", reader.system.root())) =>
                {
                    Ok(Target::Elsewhere(path.clone()))
                }
                value => Ok(Target::Own(Files {
                    spot: match reader.files(value)? {
                        Files {
                            spot: spot @ Spot::Keg(_),
                            ..
                        } => spot,
                        _ => return Err(Refusal::said("it links to what is not kept")),
                    },
                    ..reader.files(value)?
                })),
            }
        };
        for given in call.args.iter().cloned().flat_map(Value::list) {
            match given {
                Value::Map(renamed) => {
                    for (from, name) in renamed {
                        let action = Action::Link {
                            from: target(self, &from)?,
                            to: to.to_owned(),
                            name: Some(plain_name(&name)?),
                        };
                        self.actions.push(action);
                    }
                }
                from => {
                    let action = Action::Link {
                        from: target(self, &from)?,
                        to: to.to_owned(),
                        name: None,
                    };
                    self.actions.push(action);
                }
            }
        }
        Ok(())
    }

    fn write(&mut self, path: String, text: String, program: bool) -> Answer<()> {
        if text.contains(BUILD) {
            return Err(Refusal::said("it keeps the path where it is unpacked"));
        }
        self.actions.push(Action::Write {
            path,
            text,
            program,
        });
        Ok(())
    }

    /// A step once it is installed, on what is in the shared directories.
    fn step(&mut self, path: &str, kind: &str, more: Json) -> Answer<()> {
        let root = self.system.root();
        let below = path.strip_prefix(&root).map(|rest| rest.trim_matches('/'));
        let shared = |rest: &&str| rest.starts_with("var/") || rest.starts_with("etc/");
        let rest = below
            .filter(shared)
            .filter(|rest| Spot::new(rest, true).is_some());
        let rest = rest.ok_or_else(|| Refusal::said("it writes outside of its own directory"))?;
        let mut step = more;
        step["type"] = kind.into();
        step["path"] = json!({"base": "homebrew_prefix", "path": rest});
        self.after.push(step);
        Ok(())
    }

    /// The words that mean the same everywhere.
    fn common(&self, call: &Called<'_>) -> Answer<Option<Value>> {
        if let Some(value) = self.system.conditional(call)? {
            return Ok(Some(value));
        }
        if !call.args.is_empty() {
            return Ok(None);
        }
        let word = call.name;
        Ok(Some(match word {
            "version" => Value::Version(self.stable()?),
            "name" | "full_name" => Value::Text(self.name.to_owned()),
            "buildpath" => Value::Path(BUILD.to_owned()),
            "rack" => Value::Path(format!("{}/{}", self.system.cellar(), self.name)),
            "etc" | "var" => Value::Path(format!("{}/{word}", self.system.root())),
            "pkgetc" => Value::Path(format!("{}/etc/{}", self.system.root(), self.name)),
            "plist_name" | "service_name" => Value::Text(format!("sh.brew.{}", self.name)),
            "opt_prefix" => Value::Path(self.opt(self.name)),
            "build" => Value::Thing("build", String::new()),
            "stable" => Value::Thing("stable", String::new()),
            _ => {
                let own = word.strip_prefix("opt_").unwrap_or(word);
                let Some(below) = directory(own, self.name) else {
                    return Ok(None);
                };
                let root = match own == word {
                    true => self.keg()?,
                    false => self.opt(self.name),
                };
                Value::Path(match below.as_str() {
                    "" => root,
                    below => joined(&root, below),
                })
            }
        }))
    }

    fn class_word(&mut self, run: &mut Run<'_>, call: &Called<'_>) -> Answer<Option<Value>> {
        let block = call.block.map(|block| block.inside);
        if let Some(here) = self.system.is_for(call)? {
            let inside = block.ok_or_else(|| Refusal::word(call.name))?;
            if here {
                run.block(call.code, self, inside)?;
            }
            return Ok(Some(Value::Nil));
        }
        match call.name {
            "version" if !call.args.is_empty() => self.version = Some(one_text(call)?),
            "url" => {
                let (given, options) = Value::options(&call.args);
                let [Value::Text(url)] = given else {
                    return Err(Refusal::word("url"));
                };
                self.away = address(url).err();
                self.url = Some(url.clone());
                self.whole = false;
                self.git = url.ends_with(".git");
                self.tagged = None;
                for (option, value) in options {
                    match (option.text()?.as_str(), value) {
                        ("verified", _) => {}
                        ("using", Value::Symbol(how)) if how == "nounzip" => self.whole = true,
                        ("using", Value::Symbol(how)) if how == "curl" => {}
                        ("using", Value::Symbol(how)) if how == "git" => self.git = true,
                        ("tag", Value::Text(tag)) => {
                            self.git = true;
                            self.tagged = Some(tag.clone());
                        }
                        ("revision", Value::Text(_)) => self.git = true,
                        ("using", Value::Constant(how)) if how == "CurlDownloadStrategy" => {}
                        (other, _) => return Err(Refusal::word(&format!("url {other}:"))),
                    }
                }
            }
            "sha256" => self.sha256 = Some(digest(&one_text(call)?)?),
            "revision" | "version_scheme" => {
                let [Value::Number(number)] = call.args.as_slice() else {
                    return Err(Refusal::word(call.name));
                };
                let number = u32::try_from(*number).map_err(|_| Refusal::word(call.name))?;
                if call.name == "revision" {
                    self.revision = number;
                }
                self.put(call.name, number.into());
            }
            "desc" | "homepage" => {
                let text = one_text(call)?;
                self.put(call.name, published(&Value::Text(text))?);
            }
            "license" => {
                let [license] = call.args.as_slice() else {
                    return Err(Refusal::word("license"));
                };
                self.put("license", published(license)?);
            }
            "depends_on" => self.depends_on(call)?,
            "uses_from_macos" => {
                let (given, options) = Value::options(&call.args);
                let mut entry = Vec::new();
                match (given, options) {
                    ([name], bounds) => {
                        entry.push(published(name)?);
                        if !bounds.is_empty() {
                            entry.push(published(&Value::Map(bounds.to_vec()))?);
                        }
                    }
                    // `"x" => :build, since: :sonoma`.
                    ([], options) => entry.push(published(&Value::Map(options.to_vec()))?),
                    _ => return Err(Refusal::word("uses_from_macos")),
                }
                self.push("stable_uses_from_macos", entry.into());
            }
            "conflicts_with" => {
                let (names, options) = Value::options(&call.args);
                let because = published(&Value::Map(options.to_vec()))?;
                for name in names {
                    // One of its own tap, or of homebrew/core.
                    let name = name.text()?;
                    let name = name.rsplit('/').next().unwrap_or_default();
                    if name != self.name {
                        self.push("conflicts", json!([name, because]));
                    }
                }
            }
            "keg_only" => {
                let args = call
                    .args
                    .iter()
                    .map(published)
                    .collect::<Answer<Vec<_>>>()?;
                self.put("keg_only_args", args.into());
            }
            "link_overwrite" => {
                for path in &call.args {
                    let path = published(path)?;
                    self.push("link_overwrite_paths", path);
                }
            }
            "deprecate!" => {
                let args = retired(call)?;
                self.put("deprecate_args", args);
            }
            "disable!" => {
                let args = retired(call)?;
                self.put("disable_args", args);
            }
            "patch" => self.patched = true,
            "pour_bottle?" => {
                self.bottle = Bottle::default();
                self.bottle.root = Some(String::new());
            }
            "stable" if call.block.is_none() && call.args.is_empty() => return Ok(None),
            "stable" => {
                let inside = block.ok_or_else(|| Refusal::word("stable"))?;
                run.block(call.code, self, inside)?;
            }
            "bottle" => match block {
                Some(inside) if self.bottle.root.as_deref() != Some("") => {
                    self.place = Place::Bottle;
                    run.block(call.code, self, inside)?;
                    self.place = Place::Class;
                }
                // `bottle :unneeded`, as it was written before.
                _ => {}
            },
            "service" => {
                let inside = block.ok_or_else(|| Refusal::word("service"))?;
                // It is looked at in the end: its paths have the version.
                run.define("\u{1}service", Vec::new(), inside);
            }
            "define_method" => match (call.args.as_slice(), block) {
                ([Value::Symbol(name)], Some(inside)) => run.define(name, Vec::new(), inside),
                _ => return Err(Refusal::word("define_method")),
            },
            "skip_clean" => {
                for what in call.args.iter().cloned().flat_map(Value::list) {
                    let path = match what {
                        Value::Symbol(kind) if kind == "la" => None,
                        Value::Text(path) => match Spot::new(&path, true) {
                            Some(Spot::Keg(path)) => Some(path),
                            _ => return Err(climbs()),
                        },
                        _ => return Err(Refusal::word("skip_clean")),
                    };
                    self.untouched.push(Action::Untouched { path });
                }
            }
            "post_install_steps" => {
                let block = call.block.ok_or_else(|| Refusal::word(call.name))?;
                let mut steps = Steps::new(Bases {
                    path: None,
                    source: Some("prefix"),
                    target: Some("prefix"),
                });
                run.block(call.code, &mut steps, block.inside)?;
                for step in &steps.made {
                    match super::steps::command(step) {
                        Some(Command::Own(program)) => {
                            if !self.runs.contains(&program) {
                                self.runs.push(program);
                            }
                        }
                        Some(Command::Other(line)) => {
                            self.note(&format!("once it is installed, its formula runs `{line}`"));
                        }
                        None => {}
                    }
                }
                self.after.extend(steps.made);
            }
            "odie" | "onoe" | "raise" => {
                return Err(Refusal::said(
                    "its authors do not publish it for this system",
                ));
            }
            "ohai" | "opoo" | "puts" | "private" | "public" => {}
            // What can be left out is there when nothing is asked.
            "option" if let Some(Value::Text(name)) = call.args.first() => {
                let name = name.strip_prefix("without-");
                self.recommended.extend(name.map(str::to_owned));
            }
            word if ASIDE.contains(&word) => {}
            _ => return Ok(None),
        }
        Ok(Some(Value::Nil))
    }

    fn depends_on(&mut self, call: &Called<'_>) -> Answer<()> {
        let (given, options) = Value::options(&call.args);
        for value in given {
            match value {
                Value::Text(_) => {
                    let name = published(value)?;
                    self.push("stable_dependencies", name);
                }
                Value::Symbol(system) => match system.as_str() {
                    "macos" if self.system.tag.is_linux() => {
                        self.put("incompatible", true.into());
                    }
                    "linux" if !self.system.tag.is_linux() => {
                        self.put("incompatible", true.into());
                    }
                    "macos" | "linux" | "xcode" => {}
                    _ => return Err(Refusal::word(&format!("depends_on :{system}"))),
                },
                Value::Constant(name) => match needs::lack(name, call.code, self.system)? {
                    Some(lack) if lack.fatal => return Err(Refusal::said(&lack.message)),
                    Some(lack) => self.notes.push(lack.message),
                    None => {}
                },
                _ => return Err(Refusal::word("depends_on")),
            }
        }
        for (name, tags) in options {
            match name {
                Value::Text(name) => {
                    let tags = tags.clone().list();
                    // A formula can ask for options of what it needs: nobody has any now.
                    let is = |tag: &str| tags.contains(&Value::Symbol(tag.to_owned()));
                    if is("recommended") {
                        self.recommended.push(name.clone());
                    }
                    let tags = published(&Value::List(tags))?;
                    self.push("stable_dependencies", json!({name.as_str(): tags}));
                }
                Value::Symbol(what) => {
                    let wants = tags.clone().list();
                    let fits = match what.as_str() {
                        "arch" => wants.iter().all(|arch| match arch {
                            Value::Symbol(arch) => match arch.as_str() {
                                "arm64" | "aarch64" | "arm" => self.system.is_arm(),
                                "x86_64" | "intel" => !self.system.is_arm(),
                                _ => false,
                            },
                            _ => false,
                        }),
                        "macos" => match (self.system.tag.macos(), wants.first()) {
                            // On Linux, it is a macOS that is old enough.
                            (None, _) => true,
                            (Some(here), Some(Value::Symbol(least))) => {
                                let least = tag::macos_major(least);
                                here >= least.ok_or_else(|| Refusal::word("depends_on macos:"))?
                            }
                            _ => return Err(Refusal::word("depends_on macos:")),
                        },
                        "xcode" => true,
                        _ => return Err(Refusal::word(&format!("depends_on {what}:"))),
                    };
                    if !fits {
                        self.put("incompatible", true.into());
                    }
                }
                _ => return Err(Refusal::word("depends_on")),
            }
        }
        Ok(())
    }

    fn bottle_word(&mut self, call: &Called<'_>) -> Answer<Option<Value>> {
        let (given, options) = Value::options(&call.args);
        match (call.name, given) {
            ("root_url", [Value::Text(root)]) if options.is_empty() => {
                self.bottle.root = Some(address(root)?);
            }
            // One that has to be asked in another way.
            ("root_url", _) => self.bottle.root = Some(String::new()),
            ("rebuild" | "revision", [Value::Number(number)]) => {
                let number = u32::try_from(*number).map_err(|_| Refusal::word(call.name))?;
                self.bottle.rebuild = number;
            }
            ("cellar", [cellar]) => {
                self.bottle.cellar = published(cellar)?.as_str().map(str::to_owned);
            }
            ("prefix" | "manifest_sha256", _) => {}
            ("sha256", []) => {
                let mut cellar = self.bottle.cellar.clone();
                for (key, value) in options {
                    match (key, value) {
                        (Value::Symbol(key), value) if key == "cellar" => {
                            cellar = published(value)?.as_str().map(str::to_owned);
                        }
                        // As it was written before: `sha256 "…" => :catalina`.
                        (Value::Text(sum), Value::Symbol(tag))
                        | (Value::Symbol(tag), Value::Text(sum)) => {
                            let cellar = cellar.clone().unwrap_or_else(|| usual_cellar(tag));
                            self.bottle.files.push((tag.clone(), cellar, digest(sum)?));
                        }
                        _ => return Err(Refusal::word("sha256")),
                    }
                }
            }
            _ => return Ok(None),
        }
        Ok(Some(Value::Nil))
    }

    /// `run`, `keep_alive`… as the catalog has them.
    fn service_word(&mut self, call: &Called<'_>) -> Answer<Option<Value>> {
        if call.args.is_empty() {
            let own = call.name.strip_prefix("opt_").unwrap_or(call.name);
            return Ok(match directory(own, self.name) {
                // What it runs goes on with the next version.
                Some(below) if call.name != "name" => {
                    Some(Value::Path(joined(&self.opt(self.name), &below)))
                }
                _ if call.name == "std_service_path_env" => {
                    let root = self.system.root();
                    Some(Value::Text(format!(
                        "{root}/bin:{root}/sbin:/usr/bin:/bin:/usr/sbin:/sbin"
                    )))
                }
                _ => self.common(call)?,
            });
        }
        let (given, options) = Value::options(&call.args);
        let all = |values: &[(Value, Value)]| published(&Value::Map(values.to_vec()));
        match (call.name, given) {
            ("run", [command]) => {
                let command = command.clone().list();
                let command = command.iter().map(|word| Ok(Value::Text(word.text()?)));
                let command = Value::List(command.collect::<Answer<_>>()?);
                self.put("service_run_args", json!([published(&command)?]));
            }
            ("run", []) => {
                let mut systems = Map::new();
                for (system, command) in options {
                    let command = Value::List(command.clone().list());
                    systems.insert(format!(":{}", system.text()?), published(&command)?);
                }
                self.put("service_run_kwargs", systems.into());
            }
            ("name", []) => {
                let names = all(options)?;
                self.put("service_name_args", names);
            }
            (word, given) => {
                const KNOWN: [&str; 20] = [
                    "run_type",
                    "interval",
                    "cron",
                    "working_dir",
                    "root_dir",
                    "input_path",
                    "log_path",
                    "error_log_path",
                    "require_root",
                    "launch_only_once",
                    "macos_legacy_timers",
                    "restart_delay",
                    "throttle_interval",
                    "stop_timeout",
                    "nice",
                    "process_type",
                    "keep_alive",
                    "environment_variables",
                    "sockets",
                    "service_name",
                ];
                if !KNOWN.contains(&word) {
                    return Ok(None);
                }
                let value = match given {
                    [Value::Text(socket)]
                        if word == "sockets" && !crate::service::is_socket(socket) =>
                    {
                        return Err(Refusal::said("its service has a socket that is not one"));
                    }
                    [value] => published(value)?,
                    [] => all(options)?,
                    _ => return Err(Refusal::word(word)),
                };
                self.push("service_args", json!([word, value]));
            }
        }
        Ok(Some(Value::Nil))
    }

    /// What `install` does with the files that are unpacked.
    fn install_word(&mut self, run: &mut Run<'_>, call: &Called<'_>) -> Answer<Option<Value>> {
        if let (Some(here), Some(block)) = (self.system.is_for(call)?, call.block) {
            if here {
                run.block(call.code, self, block.inside)?;
            }
            return Ok(Some(Value::Nil));
        }
        // What the program prints for a shell.
        let prints = |args: &[Value]| {
            let words = args.iter().flat_map(|arg| arg.clone().list());
            let mut words = words.filter_map(|word| word.text().ok());
            words.any(|word| word.contains("completion"))
        };
        let one = |value: &Value| self.spot(value);
        match (call.name, call.args.as_slice()) {
            ("with_env", _) if call.block.is_some() => {
                let block = call.block.ok_or_else(|| Refusal::word(call.name))?;
                run.block(call.code, self, block.inside)?;
            }
            ("cd" | "chdir", [directory]) if call.block.is_some() => {
                let block = call.block.ok_or_else(|| Refusal::word(call.name))?;
                self.inside(run, call, directory, block.inside)?;
            }
            // FERRO signs nothing, and leaves no mark on what it downloads.
            ("system", [Value::Text(program), Value::Text(option), ..])
                if program.ends_with("codesign") && option == "--remove-signature" => {}
            ("system", [Value::Text(program), options @ ..])
                if program.ends_with("xattr")
                    && options.contains(&Value::Text("com.apple.quarantine".to_owned())) => {}
            ("system", [Value::Path(program), args @ ..])
                if program.starts_with(&self.keg()?) && prints(args) =>
            {
                self.unmade = true;
                self.note(UNMADE);
            }
            ("`" | "shell_output", [line]) if prints(std::slice::from_ref(line)) => {
                self.note(UNMADE);
                return Ok(Some(Value::Thing("printed", String::new())));
            }
            ("ohai" | "opoo" | "puts" | "print", _) => {}
            ("odie" | "onoe" | "raise", _) => {
                return Err(Refusal::said("it stops there on this system"));
            }
            ("system" | "quiet_system" | "exec", _) => {
                return Err(Refusal::said(
                    "it is compiled, or made, by commands of its formula (`system`)",
                ));
            }
            ("generate_completions_from_executable", _) => self.note(UNMADE),
            ("mkdir_p" | "mkdir", [path]) => {
                let spot = one(path)?;
                self.actions.push(Action::Directory { spot });
                if let Some(block) = call.block {
                    self.inside(run, call, path, block.inside)?;
                }
            }
            ("mv" | "cp" | "cp_r", [from, to]) => {
                // `cp_r "x/.", y`: what is in it.
                let inside = match from {
                    Value::Text(path) | Value::Path(path) if call.name == "cp_r" => path
                        .strip_suffix("/.")
                        .map(|path| Value::Text(path.to_owned())),
                    _ => None,
                };
                let from = match &inside {
                    Some(directory) => Files {
                        only: Some(Only::Inside),
                        ..self.files(directory)?
                    },
                    None => self.files(from)?,
                };
                let action = Action::Move {
                    from,
                    to: one(to)?,
                    keep: call.name != "mv",
                };
                self.actions.push(action);
            }
            ("rm" | "rm_f" | "rm_r" | "rm_rf", files) => {
                for file in files.iter().cloned().flat_map(Value::list) {
                    let files = self.files(&file)?;
                    self.actions.push(Action::Remove { files });
                }
            }
            ("chmod" | "chmod_R", [mode, files]) => {
                let program = match mode {
                    Value::Number(mode) => Some(mode & 0o111 != 0),
                    Value::Text(mode) => makes_programs(mode)?,
                    _ => return Err(Refusal::word("chmod")),
                };
                let Some(program) = program else {
                    return Ok(Some(Value::Nil));
                };
                for file in files.clone().list() {
                    let files = self.files(&file)?;
                    self.actions.push(Action::Program { files, program });
                }
            }
            ("touch", [file]) => {
                let path = self.in_keg(file)?;
                self.write(path, String::new(), false)?;
            }
            ("ln_s" | "ln_sf", [from, to]) => {
                let spot = self.in_keg(to)?;
                let (to, name) = spot.rsplit_once('/').unwrap_or(("", &spot));
                let from = match from {
                    Value::Text(path) if !path.starts_with('/') => Target::Beside(path.clone()),
                    from => Target::Own(self.files(from)?),
                };
                self.actions.push(Action::Link {
                    from,
                    to: to.to_owned(),
                    name: Some(name.to_owned()),
                });
            }
            ("inreplace", [file, rest @ ..]) => {
                let (rest, options) = Value::options(rest);
                let must = options.is_empty();
                let files = file.clone().list();
                for file in files {
                    let spot = self.files(&file)?;
                    match (rest, call.block) {
                        ([before, after], None) => {
                            let (before, pattern) = sought(before)?;
                            self.actions.push(Action::Replace {
                                files: spot,
                                before,
                                after: after.text()?,
                                must,
                                pattern,
                                once: false,
                            });
                        }
                        ([], Some(block)) => {
                            let Files {
                                spot,
                                pattern: false,
                                ..
                            } = spot
                            else {
                                return Err(Refusal::word("inreplace"));
                            };
                            self.changes = Some(spot);
                            let text = Value::Thing("text", String::new());
                            run.each(call.code, self, block, vec![text])?;
                            self.changes = None;
                        }
                        _ => return Err(Refusal::word("inreplace")),
                    }
                }
            }
            _ => return Ok(None),
        }
        Ok(Some(Value::Nil))
    }

    /// `cd "src" do … end`
    fn inside(
        &mut self,
        run: &mut Run<'_>,
        call: &Called<'_>,
        directory: &Value,
        inside: Span,
    ) -> Answer<()> {
        let Spot::Build(path) = self.spot(directory)? else {
            return Err(Refusal::word(call.name));
        };
        let before = std::mem::replace(&mut self.within, vec![path]);
        let done = run.block(call.code, self, inside);
        self.within = before;
        done.map(drop)
    }

    fn note(&mut self, note: &str) {
        if !self.notes.iter().any(|n| n == note) {
            self.notes.push(note.to_owned());
        }
    }

    fn after_word(&mut self, call: &Called<'_>) -> Answer<Option<Value>> {
        match (call.name, call.args.as_slice()) {
            ("ohai" | "opoo" | "puts" | "print", _) => {}
            ("mkdir_p" | "mkdir", [path @ (Value::Path(_) | Value::Text(_))]) => {
                self.step(&path.text()?, "mkdir_p", json!({}))?;
            }
            ("touch", [path @ (Value::Path(_) | Value::Text(_))]) => {
                self.step(&path.text()?, "touch", json!({}))?;
            }
            _ => return Ok(None),
        }
        Ok(Some(Value::Nil))
    }

    /// What a method of a path does.
    fn path_method(&mut self, path: &str, call: &Called<'_>) -> Answer<Option<Value>> {
        let given = call.args.as_slice();
        let on = Value::Path(path.to_owned());
        let nil = Ok(Some(Value::Nil));
        if matches!(call.name, "exist?" | "exists?" | "file?" | "directory?") && given.is_empty() {
            return self.exists(&on).map(Some);
        }
        match (self.place, call.name, given) {
            (Place::Install, "write" | "atomic_write", [Value::Thing("printed", _)]) => {}
            (Place::After, "mkpath", []) => self.step(path, "mkdir_p", json!({}))?,
            (Place::After, "write" | "atomic_write", [Value::Text(text)]) => {
                if text.contains("{{") {
                    return Err(Refusal::said("it writes what would be read as a step"));
                }
                // A configuration can have been changed since: it stays.
                let kept = path.starts_with(&format!("{}/etc/", self.system.root()));
                let step = json!({"content": text, "overwrite": !kept});
                self.step(path, "write", step)?;
            }
            (Place::Install, "install", [_, ..]) => {
                let to = self.in_keg(&on)?;
                self.install(&to, call)?;
            }
            (Place::Install, "install_symlink", [_, ..]) => {
                let to = self.in_keg(&on)?;
                self.link(&to, call)?;
            }
            (Place::Install, "mkpath", []) => {
                let spot = self.spot(&on)?;
                self.actions.push(Action::Directory { spot });
            }
            (Place::Install, "write" | "atomic_write", [Value::Text(text)]) => {
                let path = self.in_keg(&on)?;
                self.write(path, text.clone(), false)?;
            }
            (Place::Install, "chmod", [mode]) => {
                let called = Called {
                    code: call.code,
                    name: "chmod",
                    args: vec![mode.clone(), on],
                    block: None,
                };
                let Value::Number(mode) = called.args[0] else {
                    return Err(Refusal::word("chmod"));
                };
                let files = self.files(&called.args[1])?;
                let program = mode & 0o111 != 0;
                self.actions.push(Action::Program { files, program });
            }
            (Place::Install, "make_symlink" | "make_relative_symlink", [target]) => {
                let spot = self.in_keg(&on)?;
                let (to, name) = spot.rsplit_once('/').unwrap_or(("", &spot));
                self.actions.push(Action::Link {
                    from: Target::Own(self.files(target)?),
                    to: to.to_owned(),
                    name: Some(name.to_owned()),
                });
            }
            (Place::Install, "write_exec_script", targets) => {
                let to = self.in_keg(&on)?;
                for target in targets.iter().cloned().flat_map(Value::list) {
                    if let Value::Files { .. } = target {
                        let action = Action::Scripts {
                            from: self.files(&target)?,
                            to: to.clone(),
                            root: self.keg()?,
                        };
                        self.actions.push(action);
                        continue;
                    }
                    let target = target.text()?;
                    let name = target.rsplit('/').next().unwrap_or_default();
                    self.write(format!("{to}/{name}"), exec_script(&target), true)?;
                }
            }
            (Place::Install, "write_env_script", [target, rest @ ..]) => {
                let (args, env) = Value::options(rest);
                let args = match args {
                    [] => String::new(),
                    [Value::List(args)] => {
                        let args = args.iter().map(Value::text);
                        args.collect::<Answer<Vec<_>>>()?.join(" ")
                    }
                    [args] => args.text()?,
                    _ => return Err(Refusal::word(call.name)),
                };
                let mut text = "#!/bin/bash\n".to_owned();
                for (name, value) in env {
                    text += &format!("{}=\"{}\" ", name.text()?, value.text()?);
                }
                text += &format!("exec \"{}\" {args} \"$@\"\n", target.text()?);
                let path = self.in_keg(&on)?;
                self.write(path, text, true)?;
            }
            _ => return Ok(None),
        }
        nil
    }

    /// Whether something is in the shared directories, or will be in the others.
    fn exists(&self, file: &Value) -> Answer<Value> {
        let root = self.system.root();
        let path = file.text().unwrap_or_default();
        let shared = ["etc", "var"]
            .iter()
            .any(|d| path.starts_with(&format!("{root}/{d}/")));
        match shared {
            true => Ok(Value::Bool(std::path::Path::new(&path).exists())),
            false if self.place == Place::Install => Ok(Value::There(self.files(file)?, true)),
            false => Err(Refusal::said(
                "it looks at the files that are there to decide",
            )),
        }
    }

    /// The compiled package of its tap for this system, and its address.
    fn poured(&self) -> Option<(String, String, String)> {
        let root = self
            .bottle
            .root
            .as_deref()
            .filter(|root| !root.is_empty())?;
        let here = self.system.tag;
        let arm = |tag: &str| tag.starts_with("arm64_");
        let age = |tag: &str| tag::macos_major(tag.strip_prefix("arm64_").unwrap_or(tag));
        let files = &self.bottle.files;
        let named = |name: &str| files.iter().find(|(tag, ..)| tag == name);
        // As Homebrew: the one of this system, or of the last macOS before it.
        let older = || {
            let here_is = here.macos()?;
            let same = files.iter().filter(|(tag, ..)| {
                arm(tag) == self.system.is_arm() && age(tag).is_some_and(|tag| tag <= here_is)
            });
            same.max_by_key(|(tag, ..)| age(tag))
        };
        let (tag, cellar, sha256) = named(here.as_str())
            .or_else(older)
            .or_else(|| named("all"))?;
        let _ = root;
        Some((tag.clone(), cellar.clone(), sha256.clone()))
    }

    fn finish(mut self, code: &Code<'_>, run: &mut Run<'_>) -> Answer<Package> {
        let stable = self.stable()?;
        self.put("stable_version", stable.into());
        if let Some(inside) = run.method_of("\u{1}service") {
            self.place = Place::Service;
            run.block(code, &mut self, inside)?;
        }
        if let Some(inside) = run.method_of("caveats") {
            self.place = Place::Caveats;
            // Only shown: it does not prevent anything.
            match run
                .block(code, &mut self, inside)
                .and_then(|text| published(&text))
            {
                Ok(Json::String(text)) => self.put("caveats", text.into()),
                Ok(_) => {}
                Err(_) => {
                    self.note("what its formula says to the user is computed: it is not shown")
                }
            }
        }
        if let Some(inside) = run.method_of("post_install") {
            self.place = Place::After;
            run.block(code, &mut self, inside)?;
        }
        let after = std::mem::take(&mut self.after);
        if !after.is_empty() {
            self.put("post_install_steps", after.into());
        }
        let source = match self.poured() {
            Some((tag, cellar, sha256)) => {
                self.put("bottle_checksum", sha256.into());
                self.put("bottle_cellar", cellar.into());
                self.put("bottle_tag", tag.into());
                let rebuild = self.bottle.rebuild;
                self.put("bottle_rebuild", rebuild.into());
                None
            }
            None => Some(self.taken_apart(code, run)?),
        };
        let raw = Json::Object(std::mem::take(&mut self.raw));
        let formula = api::formula(self.name, &raw, self.system.tag)
            .map_err(|why| Refusal::said(&format!("its file cannot be used: {why}")))?;
        let source = match source {
            Some(source) => source,
            None => {
                let root = self.bottle.root.take().unwrap_or_default();
                let packages = ["https://ghcr.io/v2/", "https://ghcr.io/"]
                    .iter()
                    .find_map(|start| root.strip_prefix(start));
                let url = match packages {
                    Some(packages) => formula.bottle_url(&format!("https://ghcr.io/v2/{packages}")),
                    None => formula.bottle_file(root.trim_end_matches('/'), self.system.tag),
                };
                let url = url.ok_or_else(|| Refusal::said("it has no compiled package"))?;
                Source::Bottle { url }
            }
        };
        if !self.runs.is_empty() {
            let own = self.runs.join("`, `");
            self.note(&format!(
                "once it is installed, its formula runs its own `{own}`"
            ));
        }
        Ok(Package {
            formula,
            source,
            notes: self.notes,
        })
    }

    /// What `install` does with what is downloaded.
    fn taken_apart(&mut self, code: &Code<'_>, run: &mut Run<'_>) -> Answer<Source> {
        if let Some(why) = self.away.take() {
            return Err(why);
        }
        if self.git {
            return Err(Refusal::said(
                "its files are taken from Git, and it is not published compiled for this system",
            ));
        }
        let (Some(url), Some(sha256)) = (self.url.clone(), self.sha256.clone()) else {
            return Err(match self.url {
                Some(_) => Refusal::said("its file does not say the SHA-256 of what is downloaded"),
                None => Refusal::said("its authors do not publish it for this system"),
            });
        };
        if self.patched {
            return Err(Refusal::said(
                "its sources are changed before it is compiled (`patch`)",
            ));
        }
        let inside = run.method_of("install");
        let inside =
            inside.ok_or_else(|| Refusal::said("its file does not say what it installs"))?;
        self.place = Place::Install;
        run.block(code, self, inside)?;
        if self.actions.is_empty() {
            return Err(Refusal::said("its file installs nothing"));
        }
        self.actions.append(&mut self.untouched);
        let path = url.split(['?', '#']).next().unwrap_or_default();
        let file = path.rsplit('/').next().unwrap_or_default().to_owned();
        Ok(Source::Archive {
            url,
            sha256,
            file: file.replace("%20", " "),
            whole: self.whole,
            actions: std::mem::take(&mut self.actions),
        })
    }
}

fn climbs() -> Refusal {
    Refusal::said("it names a file outside of its own directory")
}

/// What is replaced in a file, and whether it is a pattern.
fn sought(value: &Value) -> Answer<(String, bool)> {
    match value {
        Value::Pattern(pattern) => Ok((pattern.clone(), true)),
        value => Ok((value.text()?, false)),
    }
}

/// The new name of a file.
fn plain_name(value: &Value) -> Answer<String> {
    let name = value.text()?;
    match Spot::new(&name, true).is_some() && !name.is_empty() {
        true => Ok(name),
        false => Err(climbs()),
    }
}

impl Words for Reader<'_> {
    fn word(&mut self, run: &mut Run<'_>, call: &Called<'_>) -> Answer<Option<Value>> {
        let own = match self.place {
            Place::Class => self.class_word(run, call)?,
            Place::Bottle => self.bottle_word(call)?,
            Place::Service => self.service_word(call)?,
            Place::Install => self.install_word(run, call)?,
            Place::After => self.after_word(call)?,
            Place::Caveats => None,
        };
        match own {
            Some(value) => Ok(Some(value)),
            None => self.common(call),
        }
    }

    fn there(&self, files: &Value) -> Answer<Value> {
        self.exists(files)
    }

    fn fork(&mut self, part: Fork<'_>) -> Answer<()> {
        if self.place != Place::Install {
            return Err(Refusal::said(
                "it looks at the files that are there to decide",
            ));
        }
        match part {
            Fork::Then => {
                let before = std::mem::take(&mut self.actions);
                self.forks.push((before, Vec::new()));
            }
            Fork::Otherwise => {
                if let Some(fork) = self.forks.last_mut() {
                    fork.1 = std::mem::take(&mut self.actions);
                }
            }
            Fork::End(files, there) => {
                let otherwise = std::mem::take(&mut self.actions);
                let (before, then) = self.forks.pop().unwrap_or_default();
                self.actions = before;
                self.actions.push(Action::If {
                    files: files.clone(),
                    there,
                    then,
                    otherwise,
                });
            }
        }
        Ok(())
    }

    fn stop(&mut self, refusal: &Refusal) {
        let why = refusal.to_string();
        self.actions = vec![Action::Stop { why }];
    }

    fn method(
        &mut self,
        run: &mut Run<'_>,
        on: &Value,
        call: &Called<'_>,
    ) -> Answer<Option<Value>> {
        match (on, call.name, call.args.as_slice()) {
            (Value::Path(path), ..) => self.path_method(path, call),
            (
                Value::Constant(files),
                "exist?" | "exists?" | "file?" | "directory?",
                [file @ (Value::Path(_) | Value::Text(_))],
            ) if matches!(files.as_str(), "File" | "Dir" | "Pathname") => {
                self.exists(file).map(Some)
            }
            (Value::Constant(files), "executable?", [Value::Files { .. }]) if files == "File" => {
                Ok(Some(Value::Thing("programs", String::new())))
            }
            (Value::Constant(utils), "safe_popen_read" | "popen_read", args)
                if utils == "Utils" =>
            {
                let printed = Called {
                    code: call.code,
                    name: "`",
                    args: vec![Value::List(args.to_vec())],
                    block: None,
                };
                self.install_word(run, &printed)
            }
            (Value::Constant(dir), "chdir", [directory]) if dir == "Dir" => match call.block {
                Some(block) if self.place == Place::Install => {
                    self.inside(run, call, directory, block.inside)?;
                    Ok(Some(Value::Nil))
                }
                _ => Ok(None),
            },
            (Value::Constant(tools), name, _)
                if tools == "FileUtils" && self.place == Place::Install =>
            {
                let plain = Called {
                    code: call.code,
                    name,
                    args: call.args.clone(),
                    block: call.block,
                };
                self.install_word(run, &plain)
            }
            // `Dir["*.bundle"].each do |bundle|`: all of them at once, if there are some.
            (Value::Files { .. }, "each", []) if self.place == Place::Install => {
                let block = call.block.ok_or_else(|| Refusal::word("each"))?;
                let files = self.files(on)?;
                self.fork(Fork::Then)?;
                let done = run.each(call.code, self, block, vec![on.clone()]);
                self.fork(Fork::Otherwise)?;
                self.fork(Fork::End(&files, true))?;
                done?;
                Ok(Some(Value::Nil))
            }
            (
                Value::Files {
                    pattern,
                    only: None,
                },
                "select",
                [],
            ) => {
                let block = call.block.ok_or_else(|| Refusal::word("select"))?;
                match run.each(call.code, self, block, vec![on.clone()])? {
                    Value::Thing("programs", _) => Ok(Some(Value::Files {
                        pattern: pattern.clone(),
                        only: Some(Only::Programs),
                    })),
                    _ => Err(Refusal::word("select")),
                }
            }
            (Value::Thing("stable", _), "url", []) => Ok(self.url.clone().map(Value::Text)),
            (Value::Thing("stable", _), "version", []) => Ok(Some(Value::Version(self.stable()?))),
            (Value::Thing("build", _), "with?" | "without?", [name]) => {
                let has = self.recommended.contains(&name.text()?);
                Ok(Some(Value::Bool(has == (call.name == "with?"))))
            }
            (Value::Thing("build", _), "head?" | "bottle?" | "any_args_or_options?", []) => {
                Ok(Some(Value::Bool(false)))
            }
            (Value::Thing("build", _), "stable?", []) => Ok(Some(Value::Bool(true))),
            (Value::Thing("text", _), "gsub!" | "sub!" | "gsub", [before, after, ..]) => {
                let spot = self
                    .changes
                    .clone()
                    .ok_or_else(|| Refusal::word(call.name))?;
                let (before, pattern) = sought(before)?;
                self.actions.push(Action::Replace {
                    files: Files {
                        spot,
                        pattern: false,
                        only: None,
                    },
                    before,
                    after: after.text()?,
                    must: true,
                    pattern,
                    once: call.name == "sub!",
                });
                Ok(Some(Value::Nil))
            }
            // Another package: only where it is.
            (Value::Thing("formula", name), word, []) => {
                let own = word.strip_prefix("opt_").unwrap_or(word);
                let short = name.rsplit('/').next().unwrap_or_default();
                Ok(directory(own, short).map(|below| {
                    Value::Path(match below.as_str() {
                        "" => self.opt(short),
                        below => joined(&self.opt(short), below),
                    })
                }))
            }
            _ => Ok(None),
        }
    }
}
