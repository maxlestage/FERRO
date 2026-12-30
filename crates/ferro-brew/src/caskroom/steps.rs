//! The steps of a cask (`preflight_steps`, `postflight_steps`…): the same as those of
//! formulas ([`crate::steps`]), with paths of their own and a few more kinds.

use std::fs;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::time::Duration;

use serde_json::{Value, json};

use super::artifact::{Attempt, Phase, Site, texts};
use super::foresight::Foreseen;
use super::run::{Call, find, system_path, word};
use super::{Context, Rooted, Work};
use crate::cask::is_in_tmp;
use crate::fs::{copy_all, failed, is_real_dir, present, writable};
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
        apart: false,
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
    let home = context.home.display().to_string();
    let room = format!("Caskroom/{}", site.token);
    let (major, minor) = numbers(site.version);
    let words = [
        ("{{staged_path}}", "{{prefix}}".to_owned()),
        (
            "{{caskroom_path}}",
            format!("{{{{HOMEBREW_PREFIX}}}}/{room}"),
        ),
        ("{{appdir}}", appdir.clone()),
        ("{{user_home}}", home.clone()),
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
    if glob::is_pattern(&home) && text.contains("{{user_home}}") {
        return Err(format!("the name of {home} has characters it cannot use"));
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

/// Whether a step copies what a directory has, and not itself.
fn is_whole(step: &Value) -> bool {
    let source = step.get("source").and_then(|source| source.get("path"));
    let source = source.and_then(Value::as_str);
    source.is_some_and(|path| path.ends_with("/."))
}

/// The kinds that change files, and where they say which ones.
fn written(step: &Value) -> Option<&Value> {
    match kind(step) {
        "mkdir_p" | "touch" | "write" | "inreplace" => step.get("path"),
        "move" | "move_contents" | "copy" | "symlink" => step.get("target"),
        "run" => step.get("stdout_path"),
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
            "set_ownership" => {
                let paths = step.get("paths").and_then(Value::as_array);
                for location in paths.into_iter().flatten() {
                    for path in runner.paths(location).map_err(problem)? {
                        may_give(context, site.token, &path, flag(&step, "non_recursive"))
                            .map_err(problem)?;
                    }
                }
            }
            "run" | "terminate_process" | "move_contents" | "delete_keychain_certificate" => {}
            _ => {
                let mut plain = step.clone();
                if let Some(map) = plain.as_object_mut() {
                    map.remove("sudo");
                    map.remove("content_contains");
                }
                steps::check(&[plain], context.linux).map_err(|e| problem(e.problem))?;
            }
        }
        // What a program prints is written by FERRO, whoever ran it.
        let own = |_: &&Value| !flag(&step, "sudo") || kind(&step) == "run";
        if let Some(location) = written(&step).filter(own) {
            let temporary = std::env::temp_dir();
            // On macOS, `/var` is a link.
            let real = temporary.canonicalize();
            let real = real.as_deref().unwrap_or(&temporary);
            let (home, appdir) = (context.home, context.appdir());
            let own = [home, context.prefix.root(), appdir, &temporary, real];
            let path = runner.path(location).map_err(problem)?;
            let inside = |dir: &Path| path != dir && path.starts_with(dir);
            let told = kind(&step) == "touch" && path.to_str().is_some_and(is_in_tmp);
            // Everybody writes there: what another put in its place is left alone.
            if told && path.symlink_metadata().is_ok_and(|there| !there.is_file()) {
                return Err(problem(format!("{} is not a file", path.display())));
            }
            if !told && !own.iter().any(|dir| inside(dir)) {
                return Err(problem(format!(
                    "it changes {}, which is not a place for casks",
                    path.display()
                )));
            }
        }
    }
    Ok(())
}

/// Whether the owner of something can change: not of what is not only the cask's. Those of
/// `/usr/local` can alone, without what they hold.
fn may_give(context: &Context<'_>, token: &str, path: &Path, alone: bool) -> Attempt {
    let real = path.canonicalize().unwrap_or_else(|_| path.to_path_buf());
    for path in [path, &real] {
        let below = |path: &Path| path.parent().is_some_and(|up| up.starts_with("/usr/local"));
        if context.protected(path) && !(alone && below(path)) {
            return Err(format!("{} is not only for it", path.display()));
        }
        if let Some((name, _)) = context.owner(path).filter(|(name, _)| name != token) {
            return Err(format!("{} is of {name}", path.display()));
        }
    }
    Ok(())
}

/// What a `run` step runs, with nothing between it and what it is given. `there`: only a
/// program that this system has.
fn program(context: &Context<'_>, runner: &Runner<'_>, step: &Value, there: bool) -> Attempt<Call> {
    let location = step.get("command").ok_or("it does not say its command")?;
    let name = location.get("path").and_then(Value::as_str);
    // A program of the system, by its name.
    let bare = name.filter(|name| location.get("base").is_none() && !name.contains('/'));
    let command = match bare {
        Some(name) => match find(name, system_path()) {
            None if there => return Err(format!("this system has no `{name}`")),
            found => found.unwrap_or_else(|| PathBuf::from(name)),
        },
        None => runner.path(location)?,
    };
    let args = step.get("args").map(texts).unwrap_or_default();
    let args = args.into_iter().map(|word| runner.text(word));
    let args = args.collect::<Attempt<Vec<_>>>()?;
    let sudo = flag(step, "sudo");
    let env = step.get("env").and_then(Value::as_object);
    let mut set = Vec::new();
    for (name, value) in env.into_iter().flatten() {
        let value = value.as_str().ok_or("a variable it sets is not a text")?;
        set.push((name.clone(), runner.text(value)?));
    }
    // As for the installers of vendors; `sudo` has its own.
    if !sudo && !set.iter().any(|(name, _)| name == "PATH") {
        set.push(("PATH".to_owned(), context.path()));
    }
    let one = |key: &str| step.get(key).map(|at| runner.path(at)).transpose();
    Ok(Call {
        env: set,
        directory: one("chdir")?,
        reads: one("stdin_path")?,
        ..Call::new(command).args(args).root(sudo)
    })
}

/// Has the administrator change the owner of things. `alone`: not of what they hold.
fn give(owner: &str, paths: &[impl AsRef<std::ffi::OsStr>], alone: bool) -> Call {
    let recursive = (!alone).then_some("-R");
    let call = Call::new("/usr/sbin/chown").args(recursive);
    call.args(["--", owner]).args(paths).root(true)
}

/// Who a `set_ownership` step gives to: the user, when it does not say.
fn receiver(context: &Context<'_>, step: &Value) -> String {
    let text = |key: &str| step.get(key).and_then(Value::as_str);
    let user = text("user").unwrap_or(context.user);
    format!("{user}:{}", text("group").unwrap_or("staff"))
}

/// What ends the program that a step is about; `None`: without a name, it would be every
/// program, and `-u ada` would be all those of somebody.
fn ending(step: &Value) -> Option<Call> {
    let text = |key: &str| step.get(key).and_then(Value::as_str).unwrap_or_default();
    let name = text("name");
    if name.trim().is_empty() || name.starts_with('-') {
        return None;
    }
    Some(match text("match") {
        "full" => Call::new("/usr/bin/pkill").args(["-f", name]),
        _ => Call::new("/usr/bin/killall").args([name]),
    })
}

/// Links one thing to another, where only the administrator can.
pub(super) fn linking(source: &Path, target: &Path) -> Call {
    let link = Call::new("/bin/ln").args(["-n", "-s", "--"]);
    link.args([source, target]).root(true)
}

/// Takes one file or link away, where only the administrator can.
pub(super) fn unlinking(path: &Path) -> Call {
    let remove = Call::new("/bin/rm").args(["-f", "--"]);
    remove.args([path]).root(true)
}

/// Whether only the administrator puts something at `path`, or takes it away.
fn is_closed(path: &Path) -> bool {
    !writable(path.parent().unwrap_or(path))
}

/// What a step removes, of what is there.
fn removed(runner: &Runner<'_>, step: &Value) -> Attempt<Vec<PathBuf>> {
    let mut found = Vec::new();
    let paths = step.get("paths").and_then(Value::as_array);
    for location in paths.into_iter().flatten() {
        found.extend(runner.paths(location)?);
    }
    found.retain(|path| present(path));
    found.retain(|path| meant(step, path) && (flag(step, "recursive") || !is_real_dir(path)));
    Ok(found)
}

/// What the steps of a stanza run that the user has to accept, or that only the
/// administrator can do, in `seen`.
pub(super) fn foresee(
    context: &Context<'_>,
    site: Site<'_>,
    phase: Phase,
    steps: &[&Value],
    seen: &mut Foreseen,
) {
    let keg = stand_in(context, site);
    let formula = formula(context, &keg);
    let mut runner = Runner::new(&formula);
    let removal = matches!(
        phase,
        Phase::UninstallPreflight | Phase::UninstallPostflight
    );
    for step in steps {
        // What cannot be read is refused, and not run.
        let Ok(step) = translated(context, site, step) else {
            continue;
        };
        let guards = step.get("guards").and_then(Value::as_array);
        let (systems, others): (Vec<Value>, Vec<Value>) = guards
            .into_iter()
            .flatten()
            .cloned()
            .partition(|guard| guard.get("condition").is_some_and(|is| is == "on"));
        if !runner.allowed(&systems).unwrap_or(false) {
            continue;
        }
        // What is there now can have changed by then.
        let is = |guard: &Value| match guard.get("condition").and_then(Value::as_str) {
            Some("if_exists") => "is there",
            _ => "is not there",
        };
        let mut unless = None;
        let sudo = flag(&step, "sudo");
        let one = |key: &str| runner.path(step.get(key)?).ok();
        let (mut now, mut later) = (Vec::new(), Vec::new());
        match kind(&step) {
            "run" => {
                seen.programs = true;
                now.extend(program(context, &runner, &step, false).map(|call| context.line(&call)));
            }
            "set_ownership" if !removal => {
                let paths = step.get("paths").and_then(Value::as_array);
                let paths = paths.into_iter().flatten();
                let paths: Vec<String> = paths.filter_map(|at| shown(&runner, at)).collect();
                let alone = flag(&step, "non_recursive");
                let owner = receiver(context, &step);
                let command = give(&owner, &[""; 0], alone).typed();
                now.push(format!("{command} {}", paths.join(" ")));
                if step.get("user").is_none() && step.get("group").is_none() {
                    unless = Some(format!("unless it is {}'s already", context.user));
                }
            }
            "terminate_process" if sudo => {
                later.extend(ending(&step).map(|call| call.root(true).typed()));
            }
            "symlink" if sudo => {
                if let (Some(source), Some(target)) = (one("source"), one("target"))
                    && is_closed(&target)
                {
                    seen.links = true;
                    later.push(linking(&source, &target).typed());
                }
            }
            "remove" if sudo => {
                let mut paths = removed(&runner, &step).unwrap_or_default();
                paths.retain(|path| is_closed(path) && !context.protected(path));
                later.extend(paths.iter().map(|path| unlinking(path).typed()));
            }
            "delete_keychain_certificate" => {
                let calls = certificates(context, &runner, &step).unwrap_or_default();
                later.extend(calls.into_iter().map(|call| call.root(true).typed()));
            }
            _ => {}
        }
        seen.needed |= matches!(kind(&step), "run" | "set_ownership" | "terminate_process")
            && !(now.is_empty() && later.is_empty());
        let when = others.iter().filter_map(|guard| {
            Some(format!(
                "{} {}",
                shown(&runner, &without_a_condition(guard))?,
                is(guard)
            ))
        });
        let when = when.collect::<Vec<_>>().join(" and ");
        let when = [(!when.is_empty()).then(|| format!("if {when}")), unless];
        let when = when.into_iter().flatten().collect::<Vec<_>>().join(", ");
        let said = |command: String| match when.is_empty() {
            true => command,
            false => format!("{command}   # {when}"),
        };
        seen.now.extend(now.into_iter().map(said));
        seen.later.extend(later.into_iter().map(said));
    }
}

/// The path of a condition.
fn without_a_condition(guard: &Value) -> Value {
    let mut guard = guard.clone();
    if let Some(map) = guard.as_object_mut() {
        map.remove("condition");
        map.remove("id");
    }
    guard
}

/// The path a step is about, or the pattern, as the user would type it.
fn shown(runner: &Runner<'_>, location: &Value) -> Option<String> {
    let Some(pattern) = runner.pattern(location).ok()? else {
        return Some(word(&runner.path(location).ok()?.to_string_lossy()));
    };
    let mut out = String::new();
    let mut rest = pattern.as_str();
    while let Some(at) = rest.find(['*', '?', '[', ']', '{', '}']) {
        if at > 0 {
            out.push_str(&word(&rest[..at]));
        }
        out.push_str(&rest[at..=at]);
        rest = &rest[at + 1..];
    }
    if !rest.is_empty() {
        out.push_str(&word(rest));
    }
    Some(out)
}

/// What removes the certificates that a step is about, of those it had the system trust.
fn certificates(context: &Context<'_>, runner: &Runner<'_>, step: &Value) -> Attempt<Vec<Call>> {
    let name = step.get("name").and_then(Value::as_str).unwrap_or_default();
    // Only that one: others may have the same name.
    let file = match step.get("matching_certificate") {
        Some(location) => Some(runner.path(location)?),
        None => None,
    };
    // Without a name, it would be all of them.
    if name.trim().is_empty() || file.as_ref().is_some_and(|file| !file.exists()) {
        return Ok(Vec::new());
    }
    let print = |file: &Path| -> Option<String> {
        let call = Call::new("/usr/bin/openssl").args([
            "x509",
            "-fingerprint",
            "-sha256",
            "-noout",
            "-in",
        ]);
        let answer = context.runner.run(&call.args([file])).ok()?;
        let (_, print) = answer.stdout.lines().next()?.split_once('=')?;
        Some(print.trim().replace(':', ""))
    };
    let wanted = match file.as_deref().map(print) {
        Some(None) => return Ok(Vec::new()),
        wanted => wanted.flatten(),
    };
    let security = || Call::new("/usr/bin/security");
    let find = security().args(["find-certificate", "-a", "-c", name, "-Z"]);
    let listed = context.runner.run(&find).unwrap_or_default();
    let hashes = listed.stdout.lines().filter_map(|line| {
        let hash = line.trim().strip_prefix("SHA-256 hash:")?.trim();
        let is_it = wanted.as_ref().is_none_or(|w| w.eq_ignore_ascii_case(hash));
        is_it.then_some(hash)
    });
    Ok(hashes
        .map(|hash| security().args(["delete-certificate", "-Z", hash]))
        .collect())
}

/// The links that steps made when the cask was installed, if they are still the same.
fn links(context: &Context<'_>, site: Site<'_>, steps: &[&Value]) -> Vec<PathBuf> {
    let keg = stand_in(context, site);
    let formula = formula(context, &keg);
    let runner = Runner::new(&formula);
    let link = |step: &&Value| {
        // What cannot be read was not done.
        let step = translated(context, site, step).ok()?;
        if kind(&step) != "symlink" || !flag(&step, "uninstall") {
            return None;
        }
        let one = |key: &str| runner.path(step.get(key)?).ok();
        let (source, target) = (one("source")?, one("target")?);
        let same = fs::read_link(&target).is_ok_and(|found| context.current(&found) == source);
        same.then_some(target)
    };
    steps.iter().filter_map(link).collect()
}

/// What only the administrator removes of the links that steps made.
pub(super) fn foresee_links(
    context: &Context<'_>,
    site: Site<'_>,
    steps: &[&Value],
    seen: &mut Foreseen,
) {
    let links = links(context, site, steps).into_iter();
    let closed = links.filter(|link| is_closed(link));
    seen.later
        .extend(closed.map(|link| unlinking(&link).typed()));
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
        let place = written(step).map(|location| runner.path(location));
        let place = place.transpose()?;
        self.make_way(step, place.as_deref())?;
        if let Some(path) = place.filter(|_| kind(step) != "move") {
            let source = match kind(step) {
                "copy" => Some(one("source")?),
                _ => None,
            };
            self.keep(step, &path, source.as_deref())?;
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
                let call = program(self.context, runner, step, true)?;
                match self.context.must(&call) {
                    Err(error) if !flag(step, "allow_failure") => Err(error.to_string()),
                    Err(error) => {
                        self.notes.push(error.to_string());
                        Ok(())
                    }
                    Ok(answer) => match step.get("stdout_path") {
                        Some(path) => {
                            let path = runner.path(path)?;
                            let parent = path.parent().unwrap_or(&path);
                            self.journal
                                .create_dir_all(parent)
                                .map_err(because("create", parent))?;
                            fs::write(&path, answer.stdout).map_err(because("write", &path))
                        }
                        None => Ok(()),
                    },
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
            "copy" if is_whole(step) => {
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
                let me = fs::metadata(self.context.home).map(|m| m.uid()).ok();
                let mine = step.get("user").is_none()
                    && step.get("group").is_none()
                    && paths.iter().all(|path| owned(path, me));
                // What is about to go is given to the user only if it has to be.
                if removal || mine || paths.is_empty() {
                    return Ok(());
                }
                let alone = flag(step, "non_recursive");
                for path in &paths {
                    may_give(self.context, self.token, path, alone)?;
                }
                self.give(&receiver(self.context, step), &paths, alone)
            }
            "delete_keychain_certificate" => {
                for call in certificates(self.context, runner, step)? {
                    self.later(call, false);
                }
                Ok(())
            }
            "symlink" if flag(step, "sudo") => {
                let (source, target) = (one("source")?, one("target")?);
                if !is_closed(&target) {
                    return self.plain(runner, index, step);
                }
                self.later(linking(&source, &target), false);
                Ok(())
            }
            "remove" => {
                let paths = removed(runner, step)?;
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

    /// What the older version still has to remove is removed before the new one writes there:
    /// it would go with it.
    fn make_way(&mut self, step: &Value, place: Option<&Path>) -> Attempt {
        if !self.upgrade {
            return Ok(());
        }
        let done = match place {
            // Nobody knows where a program writes, but for what it prints.
            _ if kind(step) == "run" => match self.trash.is_empty() && self.older.is_empty() {
                true => Ok(()),
                false => self.settle(),
            },
            Some(place)
                if self.in_the_way(place)
                    || self.trash.iter().any(|old| old.starts_with(place)) =>
            {
                self.make_room(place)
            }
            _ => Ok(()),
        };
        done.map_err(|error| error.to_string())
    }

    /// Prepares what a step writes at `path` to be as it was if the rest fails.
    fn keep(&mut self, step: &Value, path: &Path, source: Option<&Path>) -> Attempt {
        // A copy goes in the directory that is there.
        let inside = source.filter(|_| !is_whole(step) && path.is_dir());
        if let Some(name) = inside.and_then(Path::file_name) {
            return self.keep(step, &path.join(name), None);
        }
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
            // Added to what is there: the whole of it is changed at once.
            "copy" if is_real_dir(path) && !self.context.protected(path) => {
                let copy = self.aside.join("copy");
                copy_all(path, &copy).map_err(because("copy", path))?;
                self.journal.remove(path).map_err(because("move", path))?;
                self.journal
                    .rename(&copy, path)
                    .map_err(because("move", &copy))?;
            }
            // It is itself replaced, when it is a link.
            "copy"
                if crate::fs::is_link(path)
                    && step.get("overwrite") != Some(&Value::Bool(false)) =>
            {
                self.journal.remove(path).map_err(because("remove", path))?;
                self.journal.created(path);
            }
            "copy" if path.is_file() && step.get("overwrite") != Some(&Value::Bool(false)) => {
                let content = fs::read(path).map_err(because("read", path))?;
                self.journal
                    .write_to_change(path, &content)
                    .map_err(because("write", path))?;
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
        if !is_closed(path) {
            return self.journal.remove(path).map_err(because("remove", path));
        }
        self.later(unlinking(path), false);
        Ok(())
    }

    /// Changes the owner of things, which a failure of the rest gives back.
    fn give(&mut self, owner: &str, paths: &[PathBuf], alone: bool) -> Attempt {
        let before: Vec<_> = paths.iter().map(|path| owners(path, alone)).collect();
        let given = self.context.must(&give(owner, paths, alone));
        for (path, before) in paths.iter().zip(before) {
            // Refused, or stopped half-way.
            if given.is_err() && owners(path, alone) == before {
                continue;
            }
            // What was just put there was the user's, and is to be removed.
            let own = path.starts_with(&self.staged)
                || (self.placed.iter().any(|(_, placed)| placed == path)
                    && !self.adopted.contains(path));
            let back = match before.split_first() {
                _ if own => self.context.user.to_owned(),
                Some(((user, group), rest)) if rest.iter().all(|one| *one == (*user, *group)) => {
                    format!("{user}:{group}")
                }
                _ => {
                    self.stays.push(format!(
                        "{} belongs to {owner} now, and its files belonged to several",
                        path.display()
                    ));
                    continue;
                }
            };
            self.rooted.push(Rooted {
                mark: self.journal.mark(),
                back: give(&back, std::slice::from_ref(path), alone),
                moved: None,
            });
        }
        given.map(drop).map_err(|e| e.to_string())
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
        let Some(call) = ending(step) else {
            return;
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

    /// Removes the links a step made when the cask was installed, if they are still
    /// the same.
    pub(super) fn undo_links(&mut self, site: Site<'_>, steps: &[&Value]) -> Result<(), BrewError> {
        for link in links(self.context, site, steps) {
            self.unlink(&link).map_err(BrewError::Refused)?;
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
pub(super) fn owned(path: &Path, user: Option<u32>) -> bool {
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

/// Who each thing there belongs to, the first one first. `alone`: without what it holds.
fn owners(path: &Path, alone: bool) -> Vec<(u32, u32)> {
    let mut found = Vec::new();
    let mut left = vec![path.to_path_buf()];
    while let Some(path) = left.pop() {
        let Ok(meta) = path.symlink_metadata() else {
            continue;
        };
        found.push((meta.uid(), meta.gid()));
        if meta.is_dir() && !alone {
            let entries = fs::read_dir(&path).into_iter().flatten().flatten();
            let mut entries: Vec<PathBuf> = entries.map(|entry| entry.path()).collect();
            entries.sort();
            left.extend(entries);
        }
    }
    found
}
