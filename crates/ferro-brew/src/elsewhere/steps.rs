//! The steps of an installation as a file writes them (`postflight_steps do … end`), as the
//! catalog of Homebrew has them.

use serde_json::{Map, Value as Json, json};

use super::eval::{Answer, Called, Run, Value, Words};
use super::{Refusal, published};

/// Where the paths of a step start from when it does not say.
#[derive(Clone, Copy, Debug)]
pub(super) struct Bases {
    pub path: Option<&'static str>,
    pub source: Option<&'static str>,
    pub target: Option<&'static str>,
}

/// The steps that a block says.
pub(super) struct Steps {
    bases: Bases,
    guards: Vec<Json>,
    pub made: Vec<Json>,
}

impl Steps {
    pub fn new(bases: Bases) -> Steps {
        Steps {
            bases,
            guards: Vec::new(),
            made: Vec::new(),
        }
    }

    fn guarded(&mut self, run: &mut Run<'_>, call: &Called<'_>, mut guard: Json) -> Answer<()> {
        let block = call.block.ok_or_else(|| Refusal::word(call.name))?;
        guard["id"] = (self.made.len() + self.guards.len() + 1).to_string().into();
        self.guards.push(guard);
        let done = run.block(call.code, self, block.inside);
        self.guards.pop();
        done.map(drop)
    }
}

/// `path`, from `base`, or from the usual one when it does not say where it is.
fn place(path: &Value, base: Option<&Value>, usual: Option<&str>) -> Answer<Json> {
    let path = path.text()?;
    let whole = path.starts_with(['/', '~']) || path.starts_with("{{");
    let base = match base {
        Some(Value::Symbol(base) | Value::Text(base)) => Some(base.as_str()),
        Some(Value::Nil) | None => usual.filter(|_| !whole),
        Some(_) => return Err(Refusal::word("base")),
    };
    Ok(match base {
        Some(base) => json!({"path": path, "base": base}),
        None => json!({"path": path}),
    })
}

/// A value inside a step: without the marks of the catalog, which are for the rest.
fn plain(value: &Value) -> Answer<Json> {
    Ok(match value {
        Value::List(items) => Json::Array(items.iter().map(plain).collect::<Answer<_>>()?),
        Value::Map(items) => {
            let mut map = Map::new();
            for (key, value) in items {
                map.insert(key.text()?, plain(value)?);
            }
            Json::Object(map)
        }
        Value::Symbol(name) => name.clone().into(),
        other => published(other)?,
    })
}

/// What a step runs, to be shown before.
pub(super) enum Command {
    /// A program of the package.
    Own(String),
    /// Another one, with all that it is given.
    Other(String),
}

pub(super) fn command(step: &Json) -> Option<Command> {
    (step["type"] == "run").then_some(())?;
    let path = step["command"]["path"].as_str()?;
    let base = step["command"]["base"].as_str();
    if let Some("prefix" | "opt_prefix" | "bin" | "sbin" | "lib" | "libexec" | "share") = base
        && !path.contains("..")
    {
        return Some(Command::Own(path.to_owned()));
    }
    let mut line = match base {
        Some(base) => format!("{{{{{base}}}}}/{path}"),
        None => path.to_owned(),
    };
    for arg in step["args"].as_array().into_iter().flatten() {
        let arg = arg.as_str().unwrap_or_default();
        let plain = |c: char| c.is_ascii_alphanumeric() || "-_=+./:,@{}".contains(c);
        line.push(' ');
        match !arg.is_empty() && arg.chars().all(plain) {
            true => line.push_str(arg),
            false => line.push_str(&format!("{arg:?}")),
        }
    }
    Some(Command::Other(line))
}

impl Words for Steps {
    fn word(&mut self, run: &mut Run<'_>, call: &Called<'_>) -> Answer<Option<Value>> {
        let known = |name: &str| Ok(Some(Value::Text(format!("{{{{{name}}}}}"))));
        let on = |system: &str| json!({"condition": "on", "value": system});
        let (given, options) = Value::options(&call.args);
        let option = |name: &str| {
            let found = options
                .iter()
                .find(|(key, _)| key.text().is_ok_and(|k| k == name));
            found.map(|(_, value)| value)
        };
        let yes = |name: &str, usual: bool| option(name).map_or(usual, Value::is_true);
        let bases = self.bases;
        // Those that take a base of their own, and the options that are kept as they are.
        let mut step = Map::new();
        let mut allowed: Vec<&str> = Vec::new();
        let one = |path: &Value| place(path, option("base"), bases.path);
        let several = |paths: &Value| -> Answer<Json> {
            let paths = paths.clone().list();
            Ok(Json::Array(paths.iter().map(one).collect::<Answer<_>>()?))
        };
        let from = |path: &Value| place(path, option("source_base"), bases.source);
        let to = |path: &Value| place(path, option("target_base"), bases.target);
        let mut put = |name: &str, value: Json| {
            // As in the catalog, which leaves out what is empty or false.
            let nothing = match &value {
                Json::Null | Json::Bool(false) => true,
                Json::Array(items) => items.is_empty(),
                Json::Object(items) => items.is_empty(),
                _ => false,
            };
            if !nothing {
                step.insert(name.to_owned(), value);
            }
        };
        match (call.name, given) {
            ("version" | "token" | "formula_name" | "arch", []) if options.is_empty() => {
                return known(call.name);
            }
            ("on_macos", []) => {
                return self
                    .guarded(run, call, on("macos"))
                    .map(|()| Some(Value::Nil));
            }
            ("on_linux", []) => {
                return self
                    .guarded(run, call, on("linux"))
                    .map(|()| Some(Value::Nil));
            }
            ("if_path_exists" | "unless_path_exists", [path]) => {
                let mut guard = one(path)?;
                guard["condition"] = match call.name {
                    "if_path_exists" => "if_exists",
                    _ => "unless_exists",
                }
                .into();
                return self.guarded(run, call, guard).map(|()| Some(Value::Nil));
            }
            ("mkdir_p" | "mkdir" | "touch", [path]) => {
                put("path", one(path)?);
                allowed.push("base");
            }
            ("move" | "mv" | "copy" | "move_contents", [source, target]) => {
                put("source", from(source)?);
                put("target", to(target)?);
                allowed.extend(["source_base", "target_base"]);
                if call.name != "move_contents" {
                    put("source_glob", yes("source_glob", false).into());
                    allowed.extend(["source_glob", "overwrite"]);
                }
                match call.name {
                    "copy" => {
                        put("recursive", yes("recursive", false).into());
                        allowed.push("recursive");
                        if !yes("overwrite", true) {
                            step.insert("overwrite".to_owned(), false.into());
                        }
                    }
                    "move" | "mv" => put("overwrite", yes("overwrite", true).into()),
                    _ => {}
                }
            }
            ("remove", [paths]) => {
                put("paths", several(paths)?);
                put("recursive", yes("recursive", false).into());
                put("sudo", yes("sudo", false).into());
                for name in ["symlink_target_contains", "content_contains"] {
                    put(name, option(name).map_or(Ok(Json::Null), plain)?);
                    allowed.push(name);
                }
                allowed.extend(["base", "recursive", "sudo"]);
            }
            ("write" | "write_file", [path, Value::Text(content)]) => {
                let mut content = content.clone();
                let newline = call.name == "write" || yes("append_newline", false);
                if newline && !content.ends_with('\n') {
                    content.push('\n');
                }
                put("path", one(path)?);
                put("content", content.into());
                put(
                    "overwrite",
                    yes("overwrite", call.name == "write_file").into(),
                );
                allowed.extend(["base", "overwrite", "append_newline"]);
            }
            ("symlink" | "ln_s" | "ln_sf", [source, target]) => {
                put("source", from(source)?);
                put("target", to(target)?);
                let force = yes("force", call.name == "ln_sf") || yes("overwrite", false);
                put("force", force.into());
                let goes = yes("uninstall", false) || yes("remove_on_uninstall", false);
                put("uninstall", goes.into());
                put("source_glob", yes("source_glob", false).into());
                put("sudo", yes("sudo", false).into());
                allowed.extend([
                    "source_base",
                    "target_base",
                    "force",
                    "overwrite",
                    "uninstall",
                    "remove_on_uninstall",
                    "source_glob",
                    "sudo",
                ]);
            }
            ("set_permissions", [paths, permissions]) => {
                put("paths", several(paths)?);
                put("permissions", permissions.text()?.into());
                put("non_recursive", (!yes("recursive", true)).into());
                allowed.extend(["base", "recursive"]);
            }
            ("set_ownership", [paths]) => {
                put("paths", several(paths)?);
                put("user", option("user").map_or(Ok(Json::Null), plain)?);
                put("group", option("group").map_or(Ok(Json::Null), plain)?);
                put("non_recursive", (!yes("recursive", true)).into());
                allowed.extend(["base", "recursive", "user", "group"]);
            }
            ("run", [command]) => {
                put("command", place(command, option("base"), None)?);
                let args = option("args").cloned().unwrap_or(Value::Nil).list();
                let args = args.iter().map(|arg| Ok(arg.text()?.into()));
                put("args", Json::Array(args.collect::<Answer<_>>()?));
                put("env", option("env").map_or(Ok(Json::Null), plain)?);
                put("sudo", yes("sudo", false).into());
                put("allow_failure", (!yes("must_succeed", true)).into());
                put("network_access", yes("network_access", false).into());
                for name in ["stdin_path", "stdout_path", "chdir"] {
                    if let Some(path) = option(name).filter(|path| **path != Value::Nil) {
                        put(name, place(path, None, bases.path)?);
                    }
                    allowed.push(name);
                }
                // What Homebrew's sandbox lets it write in: there is none here.
                allowed.extend(["writable_paths", "writable_base"]);
                allowed.extend([
                    "base",
                    "args",
                    "env",
                    "sudo",
                    "must_succeed",
                    "network_access",
                    "print_stdout",
                    "print_stderr",
                ]);
            }
            ("inreplace", [path, before, after]) => {
                put("path", one(path)?);
                match before {
                    Value::Pattern(pattern) => {
                        put("before", pattern.clone().into());
                        put("regexp", true.into());
                    }
                    before => put("before", before.text()?.into()),
                }
                put("after", after.text()?.into());
                put("skip_audit", (!yes("audit_result", true)).into());
                put("first_only", (!yes("global", true)).into());
                allowed.extend(["base", "audit_result", "global"]);
            }
            ("terminate_process", [name]) => {
                put("name", name.text()?.into());
                for name in ["match", "notices", "attempts", "failure_message"] {
                    put(name, option(name).map_or(Ok(Json::Null), plain)?);
                    allowed.push(name);
                }
                for name in ["sudo", "must_succeed"] {
                    put(name, yes(name, false).into());
                    allowed.push(name);
                }
            }
            ("warn", [message]) => put("message", message.text()?.into()),
            _ => return Ok(None),
        }
        for (key, _) in options {
            let key = key.text()?;
            if !allowed.contains(&key.as_str()) {
                return Err(Refusal::word(&format!("{} {key}:", call.name)));
            }
        }
        let kind = match call.name {
            "mv" => "move",
            "ln_s" | "ln_sf" => "symlink",
            "write_file" => "write",
            "mkdir" => "mkdir_p",
            name => name,
        };
        step.insert("type".to_owned(), kind.into());
        if !self.guards.is_empty() {
            step.insert("guards".to_owned(), self.guards.clone().into());
        }
        self.made.push(Json::Object(step));
        Ok(Some(Value::Nil))
    }

    fn method(&mut self, _: &mut Run<'_>, on: &Value, call: &Called<'_>) -> Answer<Option<Value>> {
        // `version.major`: filled when the step is done.
        Ok(match (on, call.name) {
            (Value::Text(version), "major" | "major_minor") if version == "{{version}}" => {
                Some(Value::Text(format!("{{{{version.{}}}}}", call.name)))
            }
            (Value::Text(version), "to_s") if version == "{{version}}" => Some(on.clone()),
            _ => None,
        })
    }
}
