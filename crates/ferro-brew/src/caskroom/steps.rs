//! The steps of a cask (`preflight_steps`, `postflight_steps`…): the same as those of
//! formulas ([`crate::steps`]), with paths of their own and a few more kinds.

use std::fs;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::time::Duration;

use serde_json::{Value, json};

use super::artifact::{Attempt, Phase, Site, texts, writable};
use super::run::{Call, find, system_path};
use super::{Context, Work};
use crate::fs::{copy_all, failed, is_real_dir, present};
use crate::steps::{self, Runner};
use crate::{BrewError, Keg, glob};

fn because(action: &'static str, path: &Path) -> impl FnOnce(std::io::Error) -> String {
    let error = failed(action, path);
    move |source| error(source).to_string()
}

/// What the paths of the steps are read with: as if the cask were a formula whose
/// files are in its directory.
fn stand_in(context: &Context<'_>, site: Site<'_>) -> Keg {
    Keg {
        name: site.token.to_owned(),
        version: site.version.to_owned(),
        path: context.staged(site.token, site.version),
    }
}

fn formula<'a>(context: &Context<'a>, keg: &'a Keg) -> steps::Context<'a> {
    steps::Context {
        prefix: context.prefix,
        keg,
        linux: context.linux,
        home: Some(context.home.to_path_buf()),
        user: Some(context.user.to_owned()),
        path: std::env::var_os("PATH"),
    }
}

/// The first numbers of a version, separated by anything.
fn numbers(version: &str) -> (String, String) {
    let mut parts = version.split(['.', ',', ':']);
    let major = parts.next().unwrap_or_default().to_owned();
    match parts.next().filter(|minor| !minor.is_empty()) {
        Some(minor) => (major.clone(), format!("{major}.{minor}")),
        None => (major.clone(), major),
    }
}

/// A step with the paths of a formula.
fn translated(context: &Context<'_>, site: Site<'_>, step: &Value) -> Attempt<Value> {
    let appdir = context.appdir().display().to_string();
    let room = format!("Caskroom/{}", site.token);
    let (major, minor) = numbers(site.version);
    let words = [
        ("{{staged_path}}", "{{prefix}}".to_owned()),
        (
            "{{caskroom_path}}",
            format!("{{{{HOMEBREW_PREFIX}}}}/{room}"),
        ),
        ("{{appdir}}", appdir.clone()),
        ("{{token}}", site.token.to_owned()),
        ("{{version}}", site.version.to_owned()),
        ("{{version.major}}", major),
        ("{{version.major_minor}}", minor),
    ];
    fn walk(value: &Value, words: &[(&str, String)], room: &str, appdir: &str) -> Value {
        match value {
            Value::String(text) => {
                let replace = |text: String, (word, by): &(&str, String)| text.replace(word, by);
                Value::String(words.iter().fold(text.clone(), replace))
            }
            Value::Array(items) => items.iter().map(|i| walk(i, words, room, appdir)).collect(),
            Value::Object(map) => {
                let mut map: serde_json::Map<String, Value> = map
                    .iter()
                    .map(|(key, value)| (key.clone(), walk(value, words, room, appdir)))
                    .collect();
                let base = map.get("base").and_then(Value::as_str).unwrap_or_default();
                let from = match base {
                    "staged_path" => ("prefix", None),
                    "caskroom_path" => ("homebrew_prefix", Some(room)),
                    "appdir" => ("absolute", Some(appdir)),
                    _ => return Value::Object(map),
                };
                if let Some(directory) = from.1 {
                    let path = map.get("path").and_then(Value::as_str).unwrap_or_default();
                    map.insert("path".to_owned(), json!(format!("{directory}/{path}")));
                }
                map.insert("base".to_owned(), json!(from.0));
                Value::Object(map)
            }
            other => other.clone(),
        }
    }
    let text = step.to_string();
    if glob::is_pattern(&appdir) && text.contains("appdir") {
        return Err(format!("the name of {appdir} has characters it cannot use"));
    }
    let step = walk(step, &words, &room, &appdir);
    if !text.contains("{{arch}}") {
        return Ok(step);
    }
    // The catalog does not say how the vendor calls the processor: the files do.
    let staged = context.staged(site.token, site.version);
    let path = ["path", "source", "target"]
        .iter()
        .filter_map(|key| step.get(key)?.get("path")?.as_str())
        .find(|path| path.contains("{{arch}}"));
    let names = [
        "x86_64", "arm64", "aarch64", "x64", "amd64", "intel", "x86-64", "arm", "",
    ];
    let name = path.and_then(|path| {
        let there = |name: &&str| staged.join(path.replace("{{arch}}", name)).exists();
        names.into_iter().find(there)
    });
    let name = name.ok_or("it does not say for which processor it is")?;
    Ok(walk(&step, &[("{{arch}}", name.to_owned())], "", ""))
}

fn kind(step: &Value) -> &str {
    step.get("type")
        .and_then(Value::as_str)
        .unwrap_or("without a type")
}

fn flag(step: &Value, key: &str) -> bool {
    // `sudo: "if_needed"` too.
    step.get(key)
        .is_some_and(|value| *value != Value::Bool(false))
}

/// The kinds that change files, and where they say which ones.
fn written(step: &Value) -> Option<&Value> {
    match kind(step) {
        "mkdir_p" | "touch" | "write" | "inreplace" => step.get("path"),
        "move" | "move_contents" | "copy" | "symlink" => step.get("target"),
        _ => None,
    }
}

/// Whether the steps can be done here, before anything is downloaded.
pub(super) fn check(
    context: &Context<'_>,
    site: Site<'_>,
    phase: Phase,
    steps: &[&Value],
) -> Attempt {
    let keg = stand_in(context, site);
    let formula = formula(context, &keg);
    let runner = Runner::new(&formula);
    for step in steps {
        let problem = |problem: String| format!("one of its steps (`{}`): {problem}", kind(step));
        // The files that tell the name of the processor are not there yet.
        let text = step.to_string().replace("{{arch}}", "arch");
        let step: Value = serde_json::from_str(&text).map_err(|e| problem(e.to_string()))?;
        let step = translated(context, site, &step).map_err(problem)?;
        let removal = matches!(
            phase,
            Phase::UninstallPreflight | Phase::UninstallPostflight
        );
        match kind(&step) {
            "run" if !context.vendor_programs => {
                return Err(problem(
                    "it runs a program, which was not allowed".to_owned(),
                ));
            }
            // Not done for a removal, see below.
            "set_ownership" if removal => {}
            "run" if flag(&step, "sudo") && !context.administrator => {
                return Err(problem(
                    "only an administrator can do it, which was not allowed".to_owned(),
                ));
            }
            "set_ownership" if !context.administrator => {
                return Err(problem(
                    "only an administrator can do it, which was not allowed".to_owned(),
                ));
            }
            "run"
            | "set_ownership"
            | "terminate_process"
            | "move_contents"
            | "delete_keychain_certificate" => {}
            _ => {
                let mut plain = step.clone();
                if let Some(map) = plain.as_object_mut() {
                    map.remove("sudo");
                    map.remove("content_contains");
                }
                steps::check(&[plain], context.linux).map_err(|e| problem(e.problem))?;
            }
        }
        if let Some(location) = written(&step).filter(|_| !flag(&step, "sudo")) {
            let own = [context.home, context.prefix.root(), context.appdir()];
            let temporary = std::env::temp_dir();
            let path = runner.path(location).map_err(problem)?;
            let inside = |dir: &Path| path != dir && path.starts_with(dir);
            if !own.iter().any(|dir| inside(dir)) && !inside(&temporary) {
                return Err(problem(format!(
                    "it changes {}, which is not a place for casks",
                    path.display()
                )));
            }
        }
    }
    Ok(())
}

impl Work<'_> {
    /// Does the steps of a stanza, in their order.
    pub(super) fn steps(
        &mut self,
        site: Site<'_>,
        phase: Phase,
        steps: &[&Value],
    ) -> Result<(), BrewError> {
        let keg = stand_in(self.context, site);
        let formula = formula(self.context, &keg);
        let mut runner = Runner::new(&formula);
        for (index, step) in steps.iter().enumerate() {
            let result = translated(self.context, site, step)
                .and_then(|step| self.step(&mut runner, phase, index, &step));
            result.map_err(|problem| {
                BrewError::Refused(format!(
                    "{}, step {} (`{}`): {problem}",
                    self.token,
                    index + 1,
                    kind(step)
                ))
            })?;
        }
        self.notes.append(&mut runner.messages);
        Ok(())
    }

    fn step(
        &mut self,
        runner: &mut Runner<'_>,
        phase: Phase,
        index: usize,
        step: &Value,
    ) -> Attempt {
        let guards = step.get("guards").and_then(Value::as_array);
        if !runner.allowed(guards.map_or(&[], Vec::as_slice))? {
            return Ok(());
        }
        let one = |key: &str| -> Attempt<PathBuf> {
            let location = step
                .get(key)
                .ok_or_else(|| format!("it does not say its {key}"))?;
            if key != "source" || !flag(step, "source_glob") {
                return runner.path(location);
            }
            let mut paths = runner.paths(location)?;
            match (paths.pop(), paths.is_empty()) {
                (Some(path), true) => Ok(path),
                (Some(_), false) => Err(format!("several files match its {key}")),
                (None, _) => Err(format!("nothing matches its {key}")),
            }
        };
        let all = |key: &str| -> Attempt<Vec<PathBuf>> {
            let mut found = Vec::new();
            for location in step
                .get(key)
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
            {
                found.extend(runner.paths(location)?);
            }
            found.retain(|path| present(path));
            Ok(found)
        };
        if let Some(location) = written(step).filter(|_| kind(step) != "move") {
            self.keep(step, &runner.path(location)?)?;
        }
        match kind(step) {
            // Through the journal: it may be what the user has made with the cask.
            "move" => {
                let (source, target) = (one("source")?, one("target")?);
                let target = match source.file_name() {
                    Some(name) if target.is_dir() => target.join(name),
                    _ => target,
                };
                if target == source {
                    return Ok(());
                }
                if present(&target) {
                    if !flag(step, "overwrite") {
                        return Err(format!("{} is there already", target.display()));
                    }
                    if self.context.protected(&target) {
                        return Err(format!("{} is not only for it", target.display()));
                    }
                    self.journal
                        .remove(&target)
                        .map_err(because("remove", &target))?;
                }
                let parent = target.parent().unwrap_or(&target);
                self.journal
                    .create_dir_all(parent)
                    .map_err(because("create", parent))?;
                self.journal
                    .rename(&source, &target)
                    .map_err(because("move", &source))
            }
            "run" => {
                let command = one("command")?;
                let known = command.components().count() > 1 || step["command"]["base"].is_string();
                let command = match known {
                    true => command,
                    false => find(&command.to_string_lossy(), system_path()).unwrap_or(command),
                };
                let mut call = Call::new(command)
                    .args(step.get("args").map(texts).unwrap_or_default())
                    .root(flag(step, "sudo"));
                let env = step.get("env").and_then(Value::as_object);
                call.env = env
                    .into_iter()
                    .flatten()
                    .filter_map(|(name, value)| Some((name.clone(), value.as_str()?.to_owned())))
                    .collect();
                match self.context.must(&call) {
                    Err(error) if !flag(step, "allow_failure") => Err(error.to_string()),
                    _ => Ok(()),
                }
            }
            "terminate_process" => {
                self.terminate(step);
                Ok(())
            }
            "move_contents" => {
                let (source, target) = (one("source")?, one("target")?);
                fs::create_dir_all(&target).map_err(because("create", &target))?;
                let entries = fs::read_dir(&source).map_err(because("read", &source))?;
                for entry in entries.flatten().filter(|entry| entry.path() != target) {
                    let to = target.join(entry.file_name());
                    if present(&to) {
                        return Err(format!("{} is there already", to.display()));
                    }
                    self.journal
                        .rename(&entry.path(), &to)
                        .map_err(because("move", &to))?;
                }
                Ok(())
            }
            // The content of a directory, not itself.
            "copy"
                if step["source"]["path"]
                    .as_str()
                    .is_some_and(|p| p.ends_with("/.")) =>
            {
                let (source, target) = (one("source")?, one("target")?);
                fs::create_dir_all(&target).map_err(because("create", &target))?;
                copy_all(&source.join("."), &target).map_err(because("write", &target))
            }
            "set_ownership" => {
                let removal = matches!(
                    phase,
                    Phase::UninstallPreflight | Phase::UninstallPostflight
                );
                let paths = all("paths")?;
                let user = step.get("user").and_then(Value::as_str);
                let me = fs::metadata(self.context.home).map(|m| m.uid()).ok();
                let mine = user.is_none() && paths.iter().all(|path| owned(path, me));
                // What is about to go is given to the user only if it has to be.
                if removal || mine {
                    return Ok(());
                }
                let group = step.get("group").and_then(Value::as_str).unwrap_or("staff");
                let owner = format!("{}:{group}", user.unwrap_or(self.context.user));
                let mut call = Call::new("/usr/sbin/chown").root(true);
                if !flag(step, "non_recursive") {
                    call = call.args(["-R"]);
                }
                let call = call.args(["--", &owner]).args(&paths);
                self.context
                    .must(&call)
                    .map(drop)
                    .map_err(|e| e.to_string())
            }
            "delete_keychain_certificate" => {
                let name = step.get("name").and_then(Value::as_str);
                let file = match step.get("matching_certificate") {
                    Some(location) => Some(runner.path(location)?),
                    None => None,
                };
                self.certificates(name.unwrap_or_default(), file.as_deref());
                Ok(())
            }
            "symlink" if flag(step, "sudo") => {
                let (source, target) = (one("source")?, one("target")?);
                if writable(target.parent().unwrap_or(&target)) {
                    return self.plain(runner, index, step);
                }
                let link = Call::new("/bin/ln").args(["-n", "-s", "--"]);
                self.later(link.args([&source, &target]), false);
                Ok(())
            }
            "remove" => {
                let mut paths = all("paths")?;
                paths.retain(|path| {
                    meant(step, path) && (flag(step, "recursive") || !is_real_dir(path))
                });
                if let Some(path) = paths.iter().find(|path| self.context.protected(path)) {
                    return Err(format!("{} is not only for it", path.display()));
                }
                for path in paths {
                    if flag(step, "sudo") {
                        self.unlink(&path)?;
                        continue;
                    }
                    match self.journal.remove(&path) {
                        // As Homebrew: this does not keep the rest from being removed.
                        Err(e) if e.kind() == std::io::ErrorKind::PermissionDenied => self
                            .notes
                            .push(format!("{} could not be removed: {e}", path.display())),
                        result => result.map_err(because("remove", &path))?,
                    }
                }
                Ok(())
            }
            _ => self.plain(runner, index, step),
        }
    }

    /// Prepares what a step writes at `path` to be as it was if the rest fails.
    fn keep(&mut self, step: &Value, path: &Path) -> Attempt {
        if !present(path) {
            self.journal.created(path);
            return Ok(());
        }
        // That leaves whole.
        if path.starts_with(&self.staged) {
            return Ok(());
        }
        match kind(step) {
            "symlink" if flag(step, "force") && !is_real_dir(path) => {
                self.journal.remove(path).map_err(because("remove", path))?;
                self.journal.created(path);
            }
            "inreplace" | "write"
                if path.is_file() && (kind(step) == "inreplace" || flag(step, "overwrite")) =>
            {
                // The file a link leads to is the one that changes.
                let real = path.canonicalize().map_err(because("read", path))?;
                let content = fs::read(&real).map_err(because("read", &real))?;
                self.journal
                    .write_to_change(&real, &content)
                    .map_err(because("write", &real))?;
            }
            _ => {}
        }
        Ok(())
    }

    /// A step that formulas have too.
    fn plain(&self, runner: &mut Runner<'_>, index: usize, step: &Value) -> Attempt {
        let mut step = step.clone();
        if let Some(map) = step.as_object_mut() {
            map.remove("sudo");
        }
        runner.step(index, &step).map_err(|error| error.problem)
    }

    fn unlink(&mut self, path: &Path) -> Attempt {
        if writable(path.parent().unwrap_or(path)) {
            return self.journal.remove(path).map_err(because("remove", path));
        }
        let remove = Call::new("/bin/rm").args(["-f", "--"]);
        self.later(remove.args([path]), false);
        Ok(())
    }

    /// Ends a program, which starts again by itself or was started by an installer.
    fn terminate(&mut self, step: &Value) {
        let text = |key: &str| step.get(key).and_then(Value::as_str).unwrap_or_default();
        self.notes.extend(
            step.get("notices")
                .map(texts)
                .unwrap_or_default()
                .into_iter()
                .map(str::to_owned),
        );
        // Without a name, it would be about every program.
        if text("name").trim().is_empty() {
            return;
        }
        let call = if text("match") == "full" {
            Call::new("/usr/bin/pkill").args(["-f", text("name")])
        } else {
            Call::new("/usr/bin/killall").args([text("name")])
        };
        if flag(step, "sudo") {
            return self.later(call, !flag(step, "must_succeed"));
        }
        let attempts = step.get("attempts").and_then(Value::as_u64).unwrap_or(1);
        for attempt in 1..=attempts.clamp(1, 20) {
            if self
                .context
                .runner
                .run(&call)
                .is_ok_and(|answer| answer.success)
            {
                return;
            }
            if attempt < attempts {
                self.context.runner.wait(Duration::from_secs(1));
            }
        }
        if !text("failure_message").is_empty() {
            self.notes.push(text("failure_message").to_owned());
        }
    }

    /// The certificates it had the system trust. `file`: only that one, since others
    /// may have the same name.
    fn certificates(&mut self, name: &str, file: Option<&Path>) {
        // Without a name, it would be all of them.
        if name.trim().is_empty() || file.is_some_and(|file| !file.exists()) {
            return;
        }
        let print = |file: &Path| -> Option<String> {
            let call = Call::new("/usr/bin/openssl").args([
                "x509",
                "-fingerprint",
                "-sha256",
                "-noout",
                "-in",
            ]);
            let answer = self.context.runner.run(&call.args([file])).ok()?;
            let (_, print) = answer.stdout.lines().next()?.split_once('=')?;
            Some(print.trim().replace(':', ""))
        };
        let wanted = match file.map(print) {
            Some(None) => return,
            wanted => wanted.flatten(),
        };
        let security = || Call::new("/usr/bin/security");
        let find = security().args(["find-certificate", "-a", "-c", name, "-Z"]);
        let listed = self.context.runner.run(&find).unwrap_or_default();
        for line in listed.stdout.lines() {
            if let Some(hash) = line.trim().strip_prefix("SHA-256 hash:")
                && wanted
                    .as_ref()
                    .is_none_or(|w| w.eq_ignore_ascii_case(hash.trim()))
            {
                let delete = security().args(["delete-certificate", "-Z", hash.trim()]);
                self.later(delete, false);
            }
        }
    }

    /// Removes the links a step made when the cask was installed, if they are still
    /// the same.
    pub(super) fn undo_links(&mut self, site: Site<'_>, steps: &[&Value]) -> Result<(), BrewError> {
        let keg = stand_in(self.context, site);
        let formula = formula(self.context, &keg);
        let runner = Runner::new(&formula);
        for step in steps {
            // What cannot be read was not done.
            let Ok(step) = translated(self.context, site, step) else {
                continue;
            };
            if kind(&step) != "symlink" || !flag(&step, "uninstall") {
                continue;
            }
            let one = |key: &str| runner.path(step.get(key)?).ok();
            let (Some(source), Some(target)) = (one("source"), one("target")) else {
                continue;
            };
            if fs::read_link(&target).is_ok_and(|found| found == source) {
                self.unlink(&target).map_err(BrewError::Refused)?;
            }
        }
        Ok(())
    }
}

/// Whether a file is one that a step removes, from what it leads to or has.
fn meant(step: &Value, path: &Path) -> bool {
    let text = |key: &str| step.get(key).and_then(Value::as_str);
    let leads = |wanted: &str| {
        fs::read_link(path).is_ok_and(|target| target.to_string_lossy().contains(wanted))
    };
    let has = |wanted: &str| {
        path.is_file()
            && fs::read(path).is_ok_and(|bytes| String::from_utf8_lossy(&bytes).contains(wanted))
    };
    text("symlink_target_contains").is_none_or(leads) && text("content_contains").is_none_or(has)
}

/// Whether everything there belongs to a user.
fn owned(path: &Path, user: Option<u32>) -> bool {
    let Ok(meta) = path.symlink_metadata() else {
        return true;
    };
    if Some(meta.uid()) != user {
        return false;
    }
    !is_real_dir(path)
        || fs::read_dir(path)
            .is_ok_and(|entries| entries.flatten().all(|entry| owned(&entry.path(), user)))
}
