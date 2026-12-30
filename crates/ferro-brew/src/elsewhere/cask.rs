//! The words of a cask. What it says is written as the catalog of Homebrew has it, and read by
//! what reads that one: the same things are known of both, and the same are refused.

use serde_json::{Map, Value as Json, json};

use super::eval::{Answer, Called, Run, Value, Words, joined};
use super::steps::{Bases, Steps};
use super::syntax::{Code, Span};
use super::{Refusal, System, address, digest, one_text, published, retired};
use crate::tapversion;
use crate::tapversion::tokens::What;
use crate::{CaskEntry, tag, valid_version};

struct Reader<'s> {
    system: &'s System<'s>,
    token: &'s str,
    raw: Map<String, Json>,
    version: Option<String>,
    /// `arch arm: "arm64", intel: "x64"`, and `os`.
    arch: Option<String>,
    os: Option<String>,
    artifacts: Vec<Json>,
    renames: Vec<Json>,
    caveats: Vec<String>,
    place: Place,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Place {
    Cask,
    /// `caveats do … end`
    Caveats,
    /// `postflight do … end`: Ruby, of which one command is known.
    Flight,
}

/// What a cask has that is of no use here.
const ASIDE: [&str; 3] = ["autobump!", "livecheck", "no_autobump!"];

/// Reads the cask of `code`.
pub(super) fn read(token: &str, code: &Code<'_>, system: &System<'_>) -> Answer<CaskEntry> {
    let mut reader = Reader {
        system,
        token,
        raw: Map::new(),
        version: None,
        arch: None,
        os: None,
        artifacts: Vec::new(),
        renames: Vec::new(),
        caveats: Vec::new(),
        place: Place::Cask,
    };
    let mut run = Run::new(code, system);
    let inside = block(token, code)?;
    // The options of the address are texts of the version, wherever it is said.
    run.block(code, &mut reader, inside)?;
    reader.finish()
}

/// What is between `cask "token" do` and its `end`.
fn block(token: &str, code: &Code<'_>) -> Answer<Span> {
    let mut found = None;
    for statement in code.statements(code.all()) {
        let at = statement.from;
        match (code.what(at), code.what(at + 1), code.what(at + 2)) {
            (What::Word("cask"), What::Text(name), What::Word("do")) => {
                if name != token {
                    return Err(Refusal::said("its file is about another application"));
                }
                if found.is_some() {
                    return Err(tapversion::Unknown::Several.into());
                }
                found = Some(Span {
                    from: at + 3,
                    to: statement.to - 1,
                });
            }
            (What::Word("require" | "require_relative") | What::Line, ..) => {}
            _ => return Err(tapversion::Unknown::Neither.into()),
        }
    }
    found.ok_or_else(|| tapversion::Unknown::Neither.into())
}

/// The value for this system in `arm: "…", intel: "…"`: for Linux, `x86_64_linux: "…"`.
fn chosen<'v>(options: &'v [(Value, Value)], system: &System<'_>) -> Answer<Option<&'v Value>> {
    let (arm, linux) = (system.is_arm(), system.tag.is_linux());
    let mut found = None;
    for (key, value) in options {
        let fits = match key.text()?.as_str() {
            "arm" => arm && !linux,
            "intel" | "x86_64" => !arm && !linux,
            "arm64_linux" => arm && linux,
            "x86_64_linux" => !arm && linux,
            other => return Err(Refusal::word(&format!("{other}:"))),
        };
        if fits {
            found = Some(value);
        }
    }
    Ok(found)
}

impl Reader<'_> {
    fn put(&mut self, field: &str, value: Json) {
        self.raw.insert(field.to_owned(), value);
    }

    fn version(&self) -> Answer<String> {
        let version = self.version.clone();
        version.ok_or_else(|| Refusal::said("its file does not say its version"))
    }

    /// Where it is unpacked, as the catalog writes it.
    fn staged(&self) -> Answer<String> {
        let version = self.version()?;
        Ok(format!(
            "$HOMEBREW_PREFIX/Caskroom/{}/{version}",
            self.token
        ))
    }

    /// The paths of this machine are those of any other in the catalog.
    fn published(&self, value: &Value) -> Answer<Json> {
        let root = self.system.root();
        fn general(value: Json, root: &str) -> Json {
            match value {
                Json::String(text) if text.starts_with(&format!("{root}/")) => {
                    format!("$HOMEBREW_PREFIX{}", &text[root.len()..]).into()
                }
                Json::Array(items) => items.into_iter().map(|i| general(i, root)).collect(),
                Json::Object(items) => {
                    let items = items.into_iter();
                    items
                        .map(|(key, value)| (key, general(value, root)))
                        .collect()
                }
                other => other,
            }
        }
        Ok(general(published(value)?, &root))
    }

    fn cask_word(&mut self, run: &mut Run<'_>, call: &Called<'_>) -> Answer<Option<Value>> {
        let block = call.block.map(|block| block.inside);
        if let Some(here) = self.system.is_for(call)? {
            let inside = block.ok_or_else(|| Refusal::word(call.name))?;
            if here {
                run.block(call.code, self, inside)?;
            }
            return Ok(Some(Value::Nil));
        }
        if let Some(value) = self.system.conditional(call)? {
            return Ok(Some(value));
        }
        let (given, options) = Value::options(&call.args);
        let nothing = call.args.is_empty() && block.is_none();
        let path = |text: &str| Ok(Some(Value::Path(text.to_owned())));
        match call.name {
            "version" if nothing => return Ok(Some(Value::Version(self.version()?))),
            "token" if nothing => return Ok(Some(Value::Text(self.token.to_owned()))),
            "staged_path" if nothing => return Ok(Some(Value::Path(self.staged()?))),
            "caskroom_path" if nothing => {
                return path(&format!("$HOMEBREW_PREFIX/Caskroom/{}", self.token));
            }
            "appdir" if nothing => return path("$APPDIR"),
            "arch" if nothing => {
                return Ok(Some(match &self.arch {
                    Some(arch) => Value::Text(arch.clone()),
                    None => Value::Nil,
                }));
            }
            "os" if nothing => {
                return Ok(Some(match &self.os {
                    Some(os) => Value::Text(os.clone()),
                    None => Value::Nil,
                }));
            }
            "arch" => {
                // The same on both systems.
                let here = if self.system.is_arm() { "arm" } else { "intel" };
                let found = options
                    .iter()
                    .find(|(k, _)| k.text().is_ok_and(|k| k == here));
                self.arch = found.map(|(_, value)| value.text()).transpose()?;
            }
            "os" => {
                let here = match self.system.tag.is_linux() {
                    true => "linux",
                    false => "macos",
                };
                let found = options
                    .iter()
                    .find(|(k, _)| k.text().is_ok_and(|k| k == here));
                self.os = found.map(|(_, value)| value.text()).transpose()?;
            }
            "version" => {
                let version = match given {
                    [Value::Symbol(latest)] if latest == "latest" => "latest".to_owned(),
                    [Value::Text(version)] => version.clone(),
                    [] => match chosen(options, self.system)? {
                        Some(version) => version.text()?,
                        None => return Ok(Some(Value::Nil)),
                    },
                    _ => return Err(Refusal::word("version")),
                };
                if !valid_version(&version) {
                    return Err(Refusal::said("its version cannot be one"));
                }
                self.put("version", version.clone().into());
                self.version = Some(version);
            }
            "sha256" => {
                let sum = match given {
                    [sum] => Some(sum),
                    _ => chosen(options, self.system)?,
                };
                match sum {
                    Some(Value::Symbol(none)) if none == "no_check" => {
                        self.put("sha256", ":no_check".into());
                    }
                    Some(Value::Text(sum)) => {
                        let sum = digest(sum)?;
                        self.put("sha256", sum.into());
                    }
                    None => {}
                    Some(_) => return Err(Refusal::word("sha256")),
                }
            }
            "url" => {
                let [Value::Text(url)] = given else {
                    return Err(Refusal::word("url"));
                };
                self.put("url_args", json!([address(url)?]));
                let options = published(&Value::Map(options.to_vec()))?;
                self.put("url_kwargs", options);
            }
            "name" => {
                let name = one_text(call)?;
                let names = self.raw.entry("names").or_insert_with(|| json!([]));
                if let Some(names) = names.as_array_mut() {
                    names.push(published(&Value::Text(name))?);
                }
            }
            "desc" | "homepage" => {
                let text = one_text(call)?;
                self.put(call.name, published(&Value::Text(text))?);
            }
            "auto_updates" => self.put("auto_updates", (call.args == [Value::Bool(true)]).into()),
            "depends_on" => {
                let mut needs = match self.raw.remove("depends_on_args") {
                    Some(Json::Object(needs)) => needs,
                    _ => Map::new(),
                };
                for system in given {
                    match system {
                        Value::Symbol(name) if matches!(name.as_str(), "macos" | "linux") => {
                            needs.insert(format!(":{name}"), ":any".into());
                        }
                        _ => return Err(Refusal::word("depends_on")),
                    }
                }
                for (key, value) in options {
                    let key = format!(":{}", key.text()?);
                    let mut value = published(value)?;
                    // `macos: ">= :ventura"`, as it was written before.
                    if key == ":macos"
                        && let Some(text) = value.as_str()
                        && let Some(least) = text.strip_prefix(">= :")
                    {
                        if tag::macos_major(least).is_none() {
                            // Older than any that is here.
                            continue;
                        }
                        value = format!(":{least}").into();
                    }
                    match (needs.get_mut(&key), value) {
                        (Some(Json::Array(all)), Json::Array(more)) => all.extend(more),
                        (Some(Json::Array(all)), more) => all.push(more),
                        (_, Json::Array(all)) => drop(needs.insert(key, all.into())),
                        (_, one) if matches!(key.as_str(), ":formula" | ":cask") => {
                            needs.insert(key, json!([one]));
                        }
                        (_, one) => drop(needs.insert(key, one)),
                    }
                }
                self.put("depends_on_args", needs.into());
            }
            "conflicts_with" => {
                let conflicts = published(&Value::Map(options.to_vec()))?;
                self.put("conflicts_with_args", conflicts);
            }
            "container" => {
                let container = published(&Value::Map(options.to_vec()))?;
                self.put("container_args", container);
            }
            "rename" => {
                let names = given.iter().map(published).collect::<Answer<Vec<_>>>()?;
                self.renames.push(names.into());
            }
            "deprecate!" => {
                let args = retired(call)?;
                self.put("deprecate_args", args);
            }
            "disable!" => {
                let args = retired(call)?;
                self.put("disable_args", args);
            }
            "caveats" => match (block, given) {
                (Some(inside), _) => {
                    self.place = Place::Caveats;
                    let last = run.block(call.code, self, inside);
                    self.place = Place::Cask;
                    if let Value::Text(text) = last? {
                        self.caveats.push(text);
                    }
                }
                (None, [text]) => self.caveats.push(text.text()?),
                _ => return Err(Refusal::word("caveats")),
            },
            "language" if block.is_some() => {
                return Err(Refusal::said("it is not the same for each language"));
            }
            "preflight" | "postflight" | "uninstall_preflight" => {
                let inside = block.ok_or_else(|| Refusal::word(call.name))?;
                let before = self.artifacts.len();
                self.place = Place::Flight;
                let done = run.block(call.code, self, inside);
                self.place = Place::Cask;
                done?;
                // As the steps that this Ruby is a longer way to write.
                let steps: Vec<Json> = self.artifacts.drain(before..).collect();
                if !steps.is_empty() {
                    self.steps(&format!("{}_steps", call.name), steps);
                }
            }
            "preflight_steps"
            | "postflight_steps"
            | "uninstall_preflight_steps"
            | "uninstall_postflight_steps" => {
                let block = call.block.ok_or_else(|| Refusal::word(call.name))?;
                let mut steps = Steps::new(Bases {
                    path: Some("staged_path"),
                    source: Some("staged_path"),
                    target: Some("staged_path"),
                });
                run.block(call.code, &mut steps, block.inside)?;
                self.steps(call.name, steps.made);
            }
            word if ASIDE.contains(&word) => {}
            // It is for the day it is removed: said now, when one can still do without.
            "uninstall_postflight" => self.caveats.push(
                "What its file does once it is removed (`uninstall_postflight`) is code that \
                 only Homebrew can run: FERRO will not do it."
                    .to_owned(),
            ),
            "uninstall" | "zap" if given == [Value::Symbol("not_required".to_owned())] => {}
            "odie" | "raise" => {
                return Err(Refusal::said(
                    "its authors do not publish it for this system",
                ));
            }
            word if crate::cask::is_stanza(word) && block.is_none() => {
                let mut artifact: Vec<Json> = vec![format!(":{word}").into()];
                let args = given.iter().map(|value| self.published(value));
                let args = args.collect::<Answer<Vec<_>>>()?;
                if !args.is_empty() {
                    artifact.push(args.into());
                }
                if !options.is_empty() {
                    artifact.push(self.published(&Value::Map(options.to_vec()))?);
                }
                self.artifacts.push(artifact.into());
            }
            _ => return Ok(None),
        }
        Ok(Some(Value::Nil))
    }

    fn steps(&mut self, stanza: &str, steps: Vec<Json>) {
        let stanza = format!(":{stanza}");
        self.artifacts.push(json!([stanza, {":steps": steps}]));
    }

    /// The command that these blocks are written for: it takes off the mark of what comes from
    /// the network.
    fn flight_word(&mut self, call: &Called<'_>) -> Answer<Option<Value>> {
        let (given, options) = Value::options(&call.args);
        match (call.name, given) {
            ("system_command" | "system_command!", [program]) => {
                let mut step = Map::new();
                let program = program.text()?;
                if !program.starts_with('/') {
                    return Err(Refusal::word(call.name));
                }
                step.insert("type".into(), "run".into());
                step.insert("command".into(), json!({"path": templates(&program)}));
                let mut must = call.name.ends_with('!');
                for (key, value) in options {
                    match (key.text()?.as_str(), value) {
                        ("args", args) => {
                            let args = args.clone().list();
                            let args = args.iter().map(|a| Ok(templates(&a.text()?).into()));
                            let args: Vec<Json> = args.collect::<Answer<_>>()?;
                            step.insert("args".into(), args.into());
                        }
                        ("sudo", Value::Bool(sudo)) => {
                            if *sudo {
                                step.insert("sudo".into(), true.into());
                            }
                        }
                        ("must_succeed", Value::Bool(yes)) => must = *yes,
                        ("print_stderr" | "print_stdout", _) => {}
                        (other, _) => {
                            return Err(Refusal::word(&format!("system_command {other}:")));
                        }
                    }
                }
                if !must {
                    step.insert("allow_failure".into(), true.into());
                }
                self.artifacts.push(step.into());
            }
            ("set_permissions", [paths, permissions]) if options.is_empty() => {
                let paths = paths.clone().list();
                let paths = paths
                    .iter()
                    .map(|path| Ok(json!({"path": templates(&path.text()?)})));
                let paths: Vec<Json> = paths.collect::<Answer<_>>()?;
                self.artifacts.push(json!({
                    "type": "set_permissions",
                    "paths": paths,
                    "permissions": permissions.text()?,
                }));
            }
            ("ohai" | "opoo" | "puts", _) => {}
            ("staged_path" | "appdir" | "version" | "token" | "caskroom_path", []) => {
                return Ok(None);
            }
            _ => return Err(Refusal::word(call.name)),
        }
        Ok(Some(Value::Nil))
    }

    fn finish(mut self) -> Answer<CaskEntry> {
        if let Some(raw) = self.version.take() {
            self.raw.insert("version".to_owned(), raw.into());
        }
        if !self.artifacts.is_empty() {
            let artifacts = std::mem::take(&mut self.artifacts);
            self.put("raw_artifacts", artifacts.into());
        }
        if !self.renames.is_empty() {
            let renames = std::mem::take(&mut self.renames);
            self.put("renames", renames.into());
        }
        if !self.caveats.is_empty() {
            let caveats = published(&Value::Text(self.caveats.join("\n")))?;
            self.put("raw_caveats", caveats);
        }
        let raw = Json::Object(self.raw);
        let mut odd = None;
        let read = CaskEntry::read(self.token, &raw, |field| odd = Some(field.to_owned()));
        let entry =
            read.map_err(|why| Refusal::said(&format!("its file cannot be used: {why}")))?;
        match odd {
            Some(field) => Err(Refusal::word(&field)),
            None => Ok(entry),
        }
    }
}

/// The places that are filled when a step is done.
fn templates(text: &str) -> String {
    let caskroom = "$HOMEBREW_PREFIX/Caskroom/";
    let text = match text.strip_prefix(caskroom) {
        Some(rest) => match rest.splitn(3, '/').collect::<Vec<_>>()[..] {
            [_, _, rest] => format!("{{{{staged_path}}}}/{rest}"),
            [_, _] => "{{staged_path}}".to_owned(),
            _ => "{{caskroom_path}}".to_owned(),
        },
        None => text.to_owned(),
    };
    text.replace("$APPDIR", "{{appdir}}")
        .replace("$HOMEBREW_PREFIX", "{{HOMEBREW_PREFIX}}")
}

impl Words for Reader<'_> {
    fn is_cask(&self) -> bool {
        true
    }

    fn word(&mut self, run: &mut Run<'_>, call: &Called<'_>) -> Answer<Option<Value>> {
        match self.place {
            Place::Cask => self.cask_word(run, call),
            Place::Flight => match self.flight_word(call)? {
                Some(value) => Ok(Some(value)),
                None => self.cask_word(run, call),
            },
            Place::Caveats => match call.name {
                "requires_rosetta" => {
                    self.put("caveats_rosetta", true.into());
                    Ok(Some(Value::Nil))
                }
                "puts" => {
                    self.caveats.push(one_text(call)?);
                    Ok(Some(Value::Nil))
                }
                // Advice of Homebrew that has words of its own.
                "unsigned_accessibility"
                | "path_environment_variable"
                | "zsh_path_helper"
                | "files_in_usr_local"
                | "depends_on_java"
                | "logout"
                | "reboot"
                | "kext"
                | "license"
                | "free_license"
                | "discontinued" => Ok(Some(Value::Nil)),
                _ => self.cask_word(run, call),
            },
        }
    }

    fn method(&mut self, _: &mut Run<'_>, on: &Value, call: &Called<'_>) -> Answer<Option<Value>> {
        match (on, call.name, call.args.as_slice()) {
            // As with Homebrew, which reads the file before anything is unpacked: there are
            // none.
            (Value::Files { .. }, "each", []) if call.block.is_some() => match self.place {
                Place::Flight => Err(Refusal::said(
                    "it does something for each of the files that are there then",
                )),
                _ => Ok(Some(Value::Nil)),
            },
            (Value::Constant(dir), "home", []) if dir == "Dir" => {
                // A command is given it whole: no shell reads what it is given.
                Ok(Some(Value::Path(match self.place {
                    Place::Flight => "{{user_home}}".to_owned(),
                    _ => "~".to_owned(),
                })))
            }
            (Value::Path(path), "join", [more]) => {
                Ok(Some(Value::Path(joined(path, &more.text()?))))
            }
            _ => Ok(None),
        }
    }
}
