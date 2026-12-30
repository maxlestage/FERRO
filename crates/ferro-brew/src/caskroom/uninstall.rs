//! What a cask says is to be done when it is removed (`uninstall`), besides taking away
//! what was put in place: close the application, stop its services, remove the files it
//! made. What cannot be undone comes last, once the rest is done.

use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::Duration;

use serde_json::Value;

use super::artifact::{self, Artifact, Attempt, Script, executable, is_held, texts};
use super::foresight::{Foreseen, Given, is_closed, with};
use super::run::{Call, word};
use super::{Context, Rooted, Work, protected, record, steps};
use crate::fs::{failed, is_real_dir, present, remove_any, writable};
use crate::{BrewError, Prefix, glob};

/// Homebrew's order, but for the last two: they are done when all the rest is.
const BEFORE: [&str; 9] = [
    "early_script",
    "launchctl",
    "quit",
    "signal",
    "login_item",
    "kext",
    "script",
    "pkgutil",
    "delete",
];

const RUNNING: &str = "'use strict';
ObjC.import('stdlib')
function run(argv) {
  try {
    if (Application(argv[0]).running()) { $.exit(0) }
  } catch (err) { }
  $.exit(1)
}";

const QUIT: &str = "'use strict';
ObjC.import('stdlib')
function run(argv) {
  var app = Application(argv[0])
  try {
    app.quit()
  } catch (err) {
    if (app.running()) { $.exit(1) }
  }
  $.exit(0)
}";

const ALL_RUNNING: &str = "'use strict';
ObjC.import('AppKit')
function run() {
  var apps = $.NSWorkspace.sharedWorkspace.runningApplications
  var ids = []
  for (var i = 0; i < apps.count; i++) {
    var id = apps.objectAtIndex(i).bundleIdentifier
    if (!id.isNil()) { ids.push(ObjC.unwrap(id)) }
  }
  return ids.join('\\n')
}";

const TRASH: &str = "'use strict';
ObjC.import('Foundation')
ObjC.import('stdlib')
function run(argv) {
  var url = $.NSURL.fileURLWithPath(argv[0])
  var manager = $.NSFileManager.defaultManager
  $.exit(manager.trashItemAtURLResultingItemURLError(url, null, null) ? 0 : 1)
}";

fn script(text: &str, argument: &str) -> Call {
    Call::new("/usr/bin/osascript")
        .args(["-l", "JavaScript", "-e", text, argument])
        .within(ANSWER)
}

/// How long an application may take to close: it may ask what to do with a document. One
/// that answers nothing is not waited for longer than that in all.
const ANSWER: Duration = Duration::from_secs(10);

/// The directives of a stanza, whatever their form.
fn groups(value: &Value) -> impl Iterator<Item = &serde_json::Map<String, Value>> {
    let list = value
        .as_array()
        .map_or(std::slice::from_ref(value), Vec::as_slice);
    list.iter().filter_map(Value::as_object)
}

fn values<'a>(value: &'a Value, directive: &str) -> Vec<&'a Value> {
    groups(value)
        .filter_map(|group| group.get(directive))
        .collect()
}

/// The scripts of a stanza; there may be several in a list.
fn scripts(context: &Context<'_>, value: &Value, directive: &str) -> Vec<Script> {
    values(value, directive)
        .into_iter()
        .filter_map(|script| Script::read(context, script))
        .collect()
}

/// Refuses, before anything is touched, a removal that could only be done in part:
/// what is left would no longer have what removes it.
pub(super) fn check(
    context: &Context<'_>,
    token: &str,
    staged: &Path,
    value: &Value,
) -> Result<(), BrewError> {
    for script in ["early_script", "script"]
        .iter()
        .flat_map(|directive| scripts(context, value, directive))
    {
        let Some(path) = script.path(context, staged) else {
            continue;
        };
        if script.sudo && !context.administrator {
            return Err(BrewError::Refused(format!(
                "{token} is removed by a program of its own, as the administrator, which was \
                 not allowed: {}",
                context.line(&script.call(context, &path))
            )));
        }
        if !context.vendor_programs {
            return Err(BrewError::Refused(format!(
                "{token} is removed by a program of its own, which was not allowed to run: {}",
                context.line(&script.call(context, &path))
            )));
        }
    }
    if context.linux || context.administrator {
        return Ok(());
    }
    let packages: Vec<String> = values(value, "pkgutil")
        .into_iter()
        .flat_map(texts)
        .map(|pattern| packages(context, pattern))
        .collect::<Result<Vec<_>, _>>()?
        .concat();
    if packages.is_empty() {
        return Ok(());
    }
    Err(BrewError::Refused(format!(
        "{token} was installed by a package of macOS ({}): only an administrator can remove \
         it, which was not allowed",
        packages.join(", ")
    )))
}

/// What of an installed cask only an administrator can delete, when none is allowed and the
/// next version goes in the same place, at `next`: it must be gone before.
pub(super) fn held(
    context: &Context<'_>,
    artifacts: &[Artifact<'_>],
    next: &[PathBuf],
) -> Option<PathBuf> {
    if context.administrator {
        return None;
    }
    let stanzas = artifacts.iter().filter_map(|artifact| match artifact {
        Artifact::Uninstall(value) => Some(*value),
        _ => None,
    });
    let patterns = stanzas
        .flat_map(|value| values(value, "delete"))
        .flat_map(texts);
    let mut found = patterns
        .filter_map(|pattern| paths(context, pattern).ok())
        .flat_map(|(paths, _)| paths);
    found.find(|path| {
        let closed = path.parent().is_some_and(|dir| !writable(dir)) || is_held(path);
        closed && !is_own(path, artifacts) && next.iter().any(|target| target.starts_with(path))
    })
}

/// Whether it is one of the applications of the cask, which are taken away with the rest.
fn is_own(path: &Path, artifacts: &[Artifact<'_>]) -> bool {
    let mut artifacts = artifacts.iter();
    artifacts.any(|a| matches!(a, Artifact::Moved { target, .. } if target == path))
}

/// Whether a pattern says something, and is not about everything.
fn precise(pattern: &str) -> bool {
    pattern.contains(char::is_alphanumeric)
}

/// The installed packages of macOS an expression matches.
fn packages(context: &Context<'_>, pattern: &str) -> Result<Vec<String>, BrewError> {
    if !precise(pattern) {
        return Ok(Vec::new());
    }
    let call = Call::new("/usr/sbin/pkgutil").args([format!("--pkgs={pattern}")]);
    // It fails when there is none.
    let answer = context
        .runner
        .run(&call)
        .map_err(failed("run", &call.program))?;
    Ok(answer.stdout.lines().map(str::to_owned).collect())
}

/// `pattern` with its `*`, as a regular expression for whole names.
fn wildcard(pattern: &str) -> Option<regex::Regex> {
    if !precise(pattern) {
        return None;
    }
    let pattern = regex::escape(pattern).replace("\\*", ".*");
    regex::Regex::new(&format!("(?i)^{pattern}$")).ok()
}

/// The running services: their number, and their name.
fn services(context: &Context<'_>) -> Result<Vec<(String, String)>, BrewError> {
    let listed = context.must(&Call::new("/bin/launchctl").args(["list"]))?;
    let line = |line: &str| {
        let mut fields = line.split_whitespace();
        let (process, name) = (fields.next()?, fields.nth(1)?);
        let running = process.parse::<u32>().is_ok_and(|p| p != 0);
        running.then(|| (process.to_owned(), name.to_owned()))
    };
    Ok(listed.stdout.lines().skip(1).filter_map(line).collect())
}

const SERVICES: [&str; 2] = ["Library/LaunchAgents", "Library/LaunchDaemons"];

/// What the administrator does of a service that is for all the users; whether it matters
/// not that it fails.
fn stopping(context: &Context<'_>, service: &str) -> Vec<(Call, bool)> {
    let file = format!("{service}.plist");
    let files = SERVICES.map(|place| Path::new("/").join(place).join(&file));
    let files: Vec<&PathBuf> = files.iter().filter(|path| present(path)).collect();
    let launchctl = |args: &[&str]| Call::new("/bin/launchctl").args(args);
    let print = launchctl(&["print", &format!("system/{service}")]);
    let runs = || context.runner.run(&print).is_ok_and(|a| a.success);
    let mut calls = Vec::new();
    if !files.is_empty() || runs() {
        calls.push((launchctl(&["remove", service]), true));
    }
    calls.extend(files.into_iter().map(|path| (remove(path), false)));
    calls
}

/// What the administrator does to remove an extension of the system.
fn extension(context: &Context<'_>, name: &str) -> Result<Vec<Call>, BrewError> {
    let mut calls = Vec::new();
    let list = Call::new("/usr/sbin/kextstat").args(["-l", "-b", name]);
    if !context.must(&list)?.stdout.trim().is_empty() {
        calls.push(Call::new("/sbin/kextunload").args(["-b", name]));
    }
    let find = Call::new("/usr/sbin/kextfind").args(["-b", name]);
    for path in context.must(&find)?.stdout.lines() {
        let path = Path::new(path);
        if path.starts_with("/Library/Extensions") && !context.protected(path) {
            calls.push(remove(path));
        }
    }
    Ok(calls)
}

/// What the directives of a stanza run, in `seen`: see [`Work::directives`].
pub(super) fn foresee(
    context: &Context<'_>,
    staged: &Path,
    value: &Value,
    artifacts: &[Artifact<'_>],
    seen: &mut Foreseen,
) {
    // More than one reads, of a package that has thousands.
    const MANY: usize = 12;
    let later = |seen: &mut Foreseen, call: Call| {
        let call = call.root(true).typed();
        // `uninstall` and `zap` can say the same.
        if !seen.later.contains(&call) {
            seen.later.push(call);
        }
    };
    let delete = |seen: &mut Foreseen, path: &Path| {
        if is_out_of_reach(path) {
            later(seen, remove(path));
        }
    };
    let all = |patterns: &[&str]| {
        let found = patterns.iter().filter_map(|p| paths(context, p).ok());
        found.flat_map(|(paths, _)| paths).collect::<Vec<_>>()
    };
    for directive in BEFORE {
        let found = values(value, directive);
        let words: Vec<&str> = found.iter().flat_map(|value| texts(value)).collect();
        match directive {
            "early_script" | "script" => {
                for script in scripts(context, value, directive) {
                    if let Some(path) = script.path(context, staged) {
                        (seen.programs, seen.needed) = (true, true);
                        seen.now.push(context.line(&script.call(context, &path)));
                    }
                }
            }
            "launchctl" if !context.linux => {
                let mut names = Vec::new();
                for service in words {
                    if service.contains('*') {
                        let Some(pattern) = wildcard(service) else {
                            continue;
                        };
                        let running = services(context).unwrap_or_default().into_iter();
                        names.extend(running.map(|(_, n)| n).filter(|n| pattern.is_match(n)));
                    } else if service.contains('/') {
                        for path in all(&[service]) {
                            delete(seen, &path);
                        }
                    } else {
                        names.push(service.to_owned());
                    }
                }
                for name in names {
                    for place in SERVICES {
                        let path = context.home.join(place).join(format!("{name}.plist"));
                        if present(&path) {
                            artifact::foresee_taking(context, &path, seen);
                        }
                    }
                    for (call, _) in stopping(context, &name) {
                        later(seen, call);
                    }
                }
            }
            "kext" if !context.linux => {
                for name in words {
                    for call in extension(context, name).unwrap_or_default() {
                        later(seen, call);
                    }
                }
            }
            "pkgutil" if !context.linux => {
                let ids = words.into_iter().filter_map(|p| packages(context, p).ok());
                for id in ids.flatten() {
                    seen.needed = true;
                    for (mut call, _) in package(context, &id).unwrap_or_default() {
                        let input = call.input.strip_suffix(b"\0");
                        let Some(input) = input.map(<[u8]>::to_vec) else {
                            later(seen, call);
                            continue;
                        };
                        let paths = input.split(|byte| *byte == 0).map(<[u8]>::to_vec);
                        let paths: BTreeSet<_> = paths.collect();
                        let count = paths.len();
                        let whole = call.clone().root(true).typed();
                        call.input.clear();
                        let alone = call.root(true).typed();
                        let shown = match count <= MANY {
                            true => whole,
                            false => with(
                                &alone,
                                &format!(
                                    "given {count} paths, of `pkgutil --files {}`, .DS_Store \
                                     in them included",
                                    word(&id)
                                ),
                            ),
                        };
                        if seen.later.contains(&shown) {
                            continue;
                        }
                        seen.later.push(shown.clone());
                        seen.given.push(Given {
                            shown,
                            to: (alone, id.clone()),
                            paths,
                        });
                    }
                }
            }
            "delete" => {
                for path in all(&words) {
                    if !is_own(&path, artifacts) {
                        delete(seen, &path);
                    }
                }
            }
            _ => {}
        }
    }
}

/// Whether only the administrator removes something: its directory is closed, or it is one
/// that is; or it is somebody else's, where each one only removes their own.
fn is_out_of_reach(path: &Path) -> bool {
    use std::os::unix::fs::MetadataExt;
    if is_closed(path) {
        return true;
    }
    let shared = |meta: fs::Metadata| meta.mode() & 0o1000 != 0 && !ferro_platform::is_mine(&meta);
    let own = path
        .symlink_metadata()
        .is_ok_and(|meta| ferro_platform::is_mine(&meta));
    !own && path
        .parent()
        .and_then(|dir| dir.metadata().ok())
        .is_some_and(shared)
}

/// Removes what a package of macOS installed, from the list the system kept; whether it
/// matters not that it fails.
fn package(context: &Context<'_>, id: &str) -> Result<Vec<(Call, bool)>, BrewError> {
    let pkgutil = |args: [&str; 2]| Call::new("/usr/sbin/pkgutil").args(args);
    let info = context.must(&pkgutil(["--pkg-info-plist", id]))?.stdout;
    let list = context.must(&pkgutil(["--files", id]))?.stdout;
    let place = plist_string(&info, "volume").zip(plist_string(&info, "install-location"));
    let Some((volume, location)) = place else {
        return Err(BrewError::Refused(format!(
            "macOS does not say where the package {id} is installed"
        )));
    };
    let root = Path::new(&volume).join(location.trim_start_matches('/'));
    let (mut files, mut directories) = (Vec::new(), Vec::new());
    for line in list.lines().filter(|line| !line.is_empty()) {
        let path = root.join(line);
        if line.split('/').any(|part| part == "..") || context.protected(&path) {
            continue;
        }
        if is_real_dir(&path) {
            // There or not: the Finder makes one when it wants.
            files.push(path.join(".DS_Store"));
            directories.push(path);
        } else if present(&path) {
            files.push(path);
        }
    }
    if !context.protected(&root) && is_real_dir(&root) {
        directories.push(root);
    }
    directories.sort_by_key(|path| std::cmp::Reverse(path.components().count()));
    let each = |paths: &[PathBuf], args: &[&str]| {
        use std::os::unix::ffi::OsStrExt;
        let mut input = Vec::new();
        for path in paths {
            input.extend_from_slice(path.as_os_str().as_bytes());
            input.push(0);
        }
        Call::new("/usr/bin/xargs").args(args).input(input)
    };
    let mut calls = Vec::new();
    if !files.is_empty() {
        let call = each(&files, &["-0", "--", "/bin/rm", "-f", "--"]);
        calls.push((call, false));
    }
    if !directories.is_empty() {
        // Those that other packages use are not empty: they stay.
        let call = each(&directories, &["-0", "-n", "1", "--", "/bin/rmdir", "--"]);
        calls.push((call, true));
    }
    calls.push((pkgutil(["--forget", id]), false));
    Ok(calls)
}

impl Work<'_> {
    /// Does what a stanza says, up to what cannot be undone. `zap`: it is about what the
    /// user did with the application, which goes to the trash.
    pub(super) fn directives(
        &mut self,
        value: &Value,
        artifacts: &[Artifact<'_>],
        zap: bool,
    ) -> Result<(), BrewError> {
        // An application that is named here too is taken away with the rest, through the
        // journal, and not once the next one is in its place.
        let own = |path: &PathBuf| is_own(path, artifacts);
        for directive in BEFORE {
            let found = values(value, directive);
            let words = || found.iter().flat_map(|value| texts(value));
            let mac = !self.context.linux;
            match directive {
                "early_script" | "script" => {
                    for script in scripts(self.context, value, directive) {
                        self.script(&script)?;
                    }
                }
                "launchctl" if mac => {
                    for service in words() {
                        self.stop_service(service)?;
                    }
                }
                "quit" | "signal" if self.upgrade && self.context.leave_open => {}
                "quit" if mac => {
                    for application in words() {
                        self.quit(application)?;
                    }
                }
                "signal" if mac => {
                    // A signal only says to end: an application is about to start again.
                    let asked = values(value, "on_upgrade");
                    if self.upgrade && !asked.into_iter().flat_map(texts).any(|d| d == "signal") {
                        continue;
                    }
                    let words: Vec<&str> = words().collect();
                    for [signal, application] in words.as_chunks().0 {
                        self.signal(signal, application)?;
                    }
                }
                "login_item" if mac && !self.upgrade && !found.is_empty() => {
                    let apps = artifacts.iter().filter_map(|artifact| match artifact {
                        Artifact::Moved { kind, target, .. } if kind.stanza == "app" => {
                            Some(("path", target.display().to_string()))
                        }
                        _ => None,
                    });
                    let names = words().map(|name| ("name", name.to_owned()));
                    for (kind, item) in apps.chain(names).collect::<Vec<_>>() {
                        self.login_item(kind, &item);
                    }
                }
                "kext" if mac => {
                    for name in words() {
                        for call in extension(self.context, name)? {
                            self.later(call, false);
                        }
                    }
                }
                "pkgutil" if mac => {
                    for pattern in words() {
                        for id in packages(self.context, pattern)? {
                            for (call, quiet) in package(self.context, &id)? {
                                self.later(call, quiet);
                            }
                        }
                    }
                }
                "delete" => {
                    let mut paths = self.paths(&words().collect::<Vec<_>>());
                    paths.retain(|path| !own(path));
                    for path in paths {
                        match zap && !is_out_of_reach(&path) {
                            true => self.trash.push(path),
                            false => self.delete(&path)?,
                        }
                    }
                }
                _ => {}
            }
        }
        let trash = values(value, "trash").into_iter().flat_map(texts);
        let mut trash = self.paths(&trash.collect::<Vec<_>>());
        trash.retain(|path| !own(path));
        // What Homebrew wrote for the cask itself: it goes with the rest, and comes back with
        // it.
        let room = self.context.room(self.token);
        for path in trash.extract_if(.., |path| path.starts_with(&room)) {
            self.journal
                .remove(&path)
                .map_err(failed("remove", &path))?;
        }
        let known = |path: &PathBuf| self.trash.contains(path);
        trash.retain(|path| !known(path));
        self.trash.extend(trash);
        let directories = values(value, "rmdir").into_iter().flat_map(texts);
        self.empty.extend(directories.map(str::to_owned));
        Ok(())
    }

    fn script(&mut self, script: &Script) -> Result<(), BrewError> {
        let Some(path) = script.path(self.context, &self.staged) else {
            self.notes.push(format!(
                "`{}`, which should remove a part of {}, is not there",
                script.executable, self.token
            ));
            return Ok(());
        };
        if path.starts_with(&self.staged) {
            executable(&path)?;
        }
        let call = script.call(self.context, &path);
        match self.context.must(&call) {
            Ok(_) => Ok(()),
            Err(error) if script.must_succeed => Err(error),
            Err(error) => {
                self.notes.push(error.to_string());
                Ok(())
            }
        }
    }

    fn stop_service(&mut self, service: &str) -> Result<(), BrewError> {
        if service.contains('*') {
            let Some(pattern) = wildcard(service) else {
                return Ok(());
            };
            for (_, name) in services(self.context)? {
                if pattern.is_match(&name) {
                    self.stop_service(&name)?;
                }
            }
            return Ok(());
        }
        let launchctl = |args: &[&str]| Call::new("/bin/launchctl").args(args);
        // By its file: some casks give that.
        if service.contains('/') {
            let own = self.paths(&[service]);
            for path in own {
                let unload = launchctl(&["unload", "-w", "--"]).args([&path]);
                let _ = self.context.runner.run(&unload);
                self.delete(&path)?;
            }
            return Ok(());
        }
        let succeeds = |call: &Call| self.context.runner.run(call).is_ok_and(|a| a.success);
        if succeeds(&launchctl(&["list", service])) && succeeds(&launchctl(&["remove", service])) {
            self.context.runner.wait(Duration::from_secs(1));
        }
        for place in SERVICES {
            let path = self
                .context
                .home
                .join(place)
                .join(format!("{service}.plist"));
            if present(&path) {
                self.take_away(&path)?;
            }
        }
        for (call, quiet) in stopping(self.context, service) {
            self.later(call, quiet);
        }
        Ok(())
    }

    /// Whether the user is at the screen, not in a remote session: nothing answers there.
    fn at_the_screen(&self) -> bool {
        let who = self.context.runner.run(&Call::new("/usr/bin/who"));
        let user = self.context.user;
        who.is_ok_and(|answer| {
            answer.stdout.lines().any(|line| {
                let mut fields = line.split_whitespace();
                fields.next() == Some(user) && fields.next() == Some("console")
            })
        })
    }

    fn running(&self, application: &str) -> bool {
        let answer = self.context.runner.run(&script(RUNNING, application));
        answer.is_ok_and(|answer| answer.success)
    }

    fn quit(&mut self, application: &str) -> Result<(), BrewError> {
        if application.contains('*') {
            let Some(pattern) = wildcard(application).filter(|_| self.at_the_screen()) else {
                return Ok(());
            };
            let mut call = script(ALL_RUNNING, "");
            call.args.pop();
            let running = self.context.must(&call)?.stdout;
            for name in running
                .lines()
                .map(str::trim)
                .filter(|n| pattern.is_match(n))
            {
                self.quit(name)?;
            }
            return Ok(());
        }
        if !self.running(application) {
            return Ok(());
        }
        if self
            .context
            .host
            .is_some_and(|host| host.eq_ignore_ascii_case(application))
        {
            self.notes.push(format!(
                "{application} was not closed: this command runs in it. Close it when you can"
            ));
            return Ok(());
        }
        if !self.at_the_screen() {
            self.notes.push(format!(
                "{application} is open, and could not be closed from here"
            ));
            return Ok(());
        }
        let end = self.context.runner.now() + ANSWER;
        for _ in 0..20 {
            let left = end.saturating_duration_since(self.context.runner.now());
            if left.is_zero() {
                break;
            }
            let asked = script(QUIT, application).within(left.max(Duration::from_secs(1)));
            let asked = self.context.runner.run(&asked);
            if asked.is_ok_and(|answer| answer.success) && !self.running(application) {
                if self.upgrade {
                    self.reopen.push(application.to_owned());
                }
                return Ok(());
            }
            self.context.runner.wait(Duration::from_millis(500));
        }
        self.notes.push(format!(
            "{application} did not close: close it yourself. (System Settings > Privacy & \
             Security > Automation says whether the terminal may do it)"
        ));
        Ok(())
    }

    fn signal(&mut self, signal: &str, application: &str) -> Result<(), BrewError> {
        let name = signal.trim_start_matches('-').trim_start_matches("SIG");
        let known = !name.is_empty() && name.bytes().all(|b| b.is_ascii_alphanumeric());
        let pattern = regex::escape(application).replace("\\*", ".*");
        let pattern = regex::Regex::new(&format!(r"^(?:application\.)?{pattern}(?:\.\d+){{0,2}}$"));
        let (Ok(pattern), true) = (pattern, known) else {
            return Ok(());
        };
        if self
            .context
            .host
            .is_some_and(|host| host.eq_ignore_ascii_case(application))
        {
            return Ok(());
        }
        let processes: Vec<String> = services(self.context)?
            .into_iter()
            .filter(|(_, name)| pattern.is_match(name))
            .map(|(process, _)| process)
            .collect();
        if processes.is_empty() {
            return Ok(());
        }
        let kill = Call::new("/bin/kill").args([format!("-{name}")]);
        // One of them may have ended by itself.
        let _ = self.context.runner.run(&kill.args(&processes));
        self.context.runner.wait(Duration::from_secs(3));
        Ok(())
    }

    fn login_item(&mut self, kind: &str, item: &str) {
        let quoted = item.replace('\\', "\\\\").replace('"', "\\\"");
        let text = format!(
            "tell application \"System Events\" to delete every login item whose {kind} is \"{quoted}\""
        );
        let call = Call::new("/usr/bin/osascript")
            .args(["-e", &text])
            .within(Duration::from_secs(30));
        if !self
            .context
            .runner
            .run(&call)
            .is_ok_and(|answer| answer.success)
        {
            self.notes.push(format!(
                "`{item}` may still be opened when you log in: see System Settings > General > Login Items"
            ));
        }
    }

    /// Something to do as the administrator, when all the rest is done. `quiet`: that
    /// it fails says nothing.
    pub(super) fn later(&mut self, call: Call, quiet: bool) {
        let later = (call.root(true), quiet);
        // Two packages can share a directory: it is empty once both are gone.
        if removes_empty(&later.0) {
            self.later.retain(|other| *other != later);
        }
        // `uninstall` and `zap` can say the same.
        if !self.later.contains(&later) {
            self.later.push(later);
        }
    }

    fn delete(&mut self, path: &Path) -> Result<(), BrewError> {
        if is_out_of_reach(path) {
            self.later(remove(path), false);
            self.leaving.push(path.to_path_buf());
            return Ok(());
        }
        match self.journal.remove(path) {
            // Nobody accepted that it takes the administrator: it was not known.
            Err(e) if e.kind() == std::io::ErrorKind::PermissionDenied => {
                self.untold.push(remove(path).root(true).typed());
                Ok(())
            }
            result => result.map_err(failed("remove", path)),
        }
    }

    /// The paths of a directive that are there and that may go.
    fn paths(&mut self, patterns: &[&str]) -> Vec<PathBuf> {
        let mut found = Vec::new();
        for pattern in patterns {
            match paths(self.context, pattern) {
                Ok((paths, kept)) => {
                    found.extend(paths);
                    self.notes.extend(kept.iter().map(|path| {
                        format!(
                            "{} stays: it is not only for {}",
                            path.display(),
                            self.token
                        )
                    }));
                }
                Err(problem) => self.notes.push(problem),
            }
        }
        found
    }

    /// Has the password asked while everything can still be as it was.
    pub(super) fn authorize(&self) -> Result<(), BrewError> {
        let mut all = self.older.iter().chain(&self.later);
        if !self.context.administrator || all.all(|(_, quiet)| *quiet) {
            return Ok(());
        }
        let nothing = Call::new("/usr/bin/true").root(true);
        self.context.must(&nothing).map(drop)
    }

    /// Whether what is left of the older version is where something is to be put.
    pub(super) fn in_the_way(&self, target: &Path) -> bool {
        let mut places = self.leaving.iter().chain(&self.trash);
        places.any(|place| target.starts_with(place))
    }

    /// The same, for the new version to be put at `target`. Without the administrator, what
    /// only it can remove elsewhere is left for the user to type.
    pub(super) fn make_room(&mut self, target: &Path) -> Result<(), BrewError> {
        let leaving = self.leaving.iter().any(|place| target.starts_with(place));
        if self.context.administrator || self.older.is_empty() || leaving {
            return self.settle();
        }
        self.throw_away_now();
        Ok(())
    }

    /// Removes the older version up to its end, as Homebrew does, before the new one
    /// has a program put its files in the same places. There is no way back from it, but
    /// for the links.
    pub(super) fn settle(&mut self) -> Result<(), BrewError> {
        if !self.context.administrator && !self.older.is_empty() {
            let commands = std::mem::take(&mut self.older);
            return Err(BrewError::NeedsRoot {
                reason: format!(
                    "the older version of {} has files that only an administrator can remove",
                    self.token
                ),
                commands: commands.iter().map(|(call, _)| call.typed()).collect(),
            });
        }
        self.authorize()?;
        for (call, quiet) in std::mem::take(&mut self.older) {
            let link = call
                .args
                .last()
                .map(PathBuf::from)
                .filter(|_| call.program == Path::new(RM));
            let link = link.and_then(|link| Some((fs::read_link(&link).ok()?, link)));
            let done = self.context.must(&call);
            match (&done, link) {
                (_, Some((source, link))) => {
                    if !present(&link) {
                        self.rooted.push(Rooted {
                            mark: self.journal.mark(),
                            back: steps::linking(&source, &link),
                            moved: None,
                        });
                    }
                }
                (Ok(_), None) if removes(&call) => self.gone = true,
                (Ok(_), None) => {
                    let done = format!("`{}` was run already", call.shown());
                    self.stays.push(done);
                }
                (Err(_), None) if removes(&call) && !quiet => self.stays.push(format!(
                    "`{}` may have removed something before it failed",
                    call.shown()
                )),
                (Err(_), None) => {}
            }
            if !quiet {
                done?;
            }
        }
        self.leaving.clear();
        self.unlinked.clear();
        self.throw_away_now();
        Ok(())
    }

    /// As at the end, while the rest can still fail.
    fn throw_away_now(&mut self) {
        for path in self.throw_away() {
            self.stays
                .push(format!("{} was removed already", path.display()));
        }
    }

    /// What the older version left for the end comes before what the new one does.
    pub(super) fn older_first(&mut self) {
        let newer = std::mem::replace(&mut self.later, std::mem::take(&mut self.older));
        for (call, quiet) in newer {
            self.later(call, quiet);
        }
    }

    /// Writes what is left to do once there is no way back, for an interruption to be told
    /// of it: nothing else would know it, for a cask that is gone. See [`left`].
    pub(super) fn write_left(&self) -> Result<(), BrewError> {
        let calls = self.later.iter().filter(|(_, quiet)| !quiet);
        let calls = calls.map(|(call, _)| call.typed());
        let left = Left {
            commands: self.untold.iter().cloned().chain(calls).collect(),
            trash: self.trash.clone(),
        };
        let path = self.aside.join(LEFT);
        if left.commands.is_empty() && left.trash.is_empty() {
            return remove_any(&path).map_err(failed("remove", &path));
        }
        let text = serde_json::to_vec(&left).unwrap_or_default();
        crate::fs::write_atomically(&path, &text)
    }

    /// What is done once there is no way back: what needs the administrator, then the
    /// files of the user go to the trash and empty directories go away. Returns the
    /// commands left for the user to type.
    pub(super) fn finish(&mut self) -> Vec<String> {
        loop {
            // What is not done yet is in it, and what the user is to type: an interruption is
            // told what is left.
            if let Err(error) = self.write_left() {
                tracing::warn!("{error}");
            }
            if self.later.is_empty() {
                break;
            }
            let (call, quiet) = self.later.remove(0);
            if !self.context.administrator {
                self.untold.push(call.typed());
                continue;
            }
            if let Err(error) = self.context.must(&call)
                && !quiet
            {
                self.notes.push(error.to_string());
                self.untold.push(call.typed());
            }
        }
        self.throw_away();
        std::mem::take(&mut self.untold)
    }

    /// Returns what went away.
    fn throw_away(&mut self) -> Vec<PathBuf> {
        let mut gone = Vec::new();
        for path in std::mem::take(&mut self.trash) {
            if !present(&path) {
                continue;
            }
            if trash(self.context, &path) {
                if self.context.zap {
                    let note = format!("{} is in the trash", path.display());
                    self.notes.push(note);
                }
                gone.push(path);
            } else {
                self.notes
                    .push(format!("{} could not be put in the trash", path.display()));
            }
        }
        let patterns = std::mem::take(&mut self.empty);
        for path in self.paths(&patterns.iter().map(String::as_str).collect::<Vec<_>>()) {
            remove_empty(&path);
            gone.extend((!present(&path)).then_some(path));
        }
        gone
    }
}

const RM: &str = "/bin/rm";

/// In the directory of an operation: see [`Work::write_left`].
const LEFT: &str = "left.json";

/// What is left to do of an operation that cannot be undone any more.
#[derive(Default, serde::Serialize, serde::Deserialize)]
struct Left {
    commands: Vec<String>,
    trash: Vec<PathBuf>,
}

/// What the operation of `directory` had left to do when it was interrupted, for the user.
pub(crate) fn left(directory: &Path) -> Vec<String> {
    let Ok(text) = fs::read(directory.join(LEFT)) else {
        return Vec::new();
    };
    let left: Left = serde_json::from_slice(&text).unwrap_or_default();
    let mut notes = Vec::new();
    if !left.commands.is_empty() {
        notes.push(format!(
            "it was not finished. To type yourself, as the administrator, what is not done \
             yet:\n    {}",
            left.commands.join("\n    ")
        ));
    }
    let paths = left.trash.iter().filter(|path| present(path));
    notes.extend(paths.map(|path| format!("{} was not put in the trash", path.display())));
    notes
}

/// Whether a command removes files, or the empty directories of a package.
fn removes(call: &Call) -> bool {
    call.program == Path::new(RM) || call.program == Path::new("/usr/bin/xargs")
}

/// Whether a command only removes directories, and those that are empty.
fn removes_empty(call: &Call) -> bool {
    call.program == Path::new("/usr/bin/xargs") && call.args.iter().any(|arg| arg == "/bin/rmdir")
}

pub(super) fn remove(path: &Path) -> Call {
    Call::new(RM).args(["-r".as_ref(), "-f".as_ref(), "--".as_ref(), path])
}

/// What a path of a cask, `~` and `*` included, is on this machine; apart, what is
/// protected.
pub(super) fn paths(context: &Context<'_>, pattern: &str) -> Attempt<(Vec<PathBuf>, Vec<PathBuf>)> {
    let pattern = context.replaced(pattern);
    let strange = || format!("`{pattern}` is not a whole path: nothing was done to it");
    let home = context.home.to_str().ok_or_else(strange)?;
    let full = match pattern.strip_prefix('~') {
        Some(rest) if rest.is_empty() || rest.starts_with('/') => {
            format!("{}{rest}", glob::escape(home))
        }
        _ => pattern.clone(),
    };
    let relative = full.split('/').any(|part| part == "." || part == "..");
    if !full.starts_with('/') || relative || full.contains('\0') {
        return Err(strange());
    }
    let mut found = if glob::is_pattern(&pattern) {
        glob::glob(&full)
    } else {
        vec![record::expand(&pattern, context.home)]
    };
    found.retain(|path| present(path));
    // `~/Library/Caches/*` is what all the applications have, not this one.
    let last = pattern.trim_end_matches('/').rsplit('/').next();
    let all = glob::is_pattern(&pattern) && last.is_some_and(|name| !precise(name));
    let shared = |path: &Path| all && path.parent().is_none_or(|dir| context.protected(dir));
    Ok(found
        .into_iter()
        .partition(|path| !context.protected(path) && !shared(path)))
}

/// Whether `path` is one of the directories of the system, however it is written: a Mac
/// makes no difference between `/library` and `/Library`.
pub(crate) fn is_of_the_system(path: &str) -> bool {
    protected::SYSTEM
        .iter()
        .any(|dir| dir.eq_ignore_ascii_case(path))
}

pub(super) fn system_directory(path: &Path) -> bool {
    protected::SYSTEM.iter().any(|dir| Path::new(dir) == path)
}

/// Whether `path` is of the system, of the user or of the prefix rather than of a cask.
pub(super) fn is_protected(context: &Context<'_>, path: &Path) -> bool {
    // On most Macs `/applications` is `/Applications`.
    let same = |a: &Path, b: &Path| a.as_os_str().eq_ignore_ascii_case(b.as_os_str());
    let real = |path: &Path| -> Option<PathBuf> {
        Some(path.parent()?.canonicalize().ok()?.join(path.file_name()?))
    };
    let home = context.home;
    let root = context.prefix.root();
    let held = [home, root, context.prefix.cellar(), &root.join("Caskroom")]
        .map(|dir| dir.canonicalize().unwrap_or_else(|_| dir.to_path_buf()));
    let homes = [home, held[0].as_path()];
    std::iter::once(path.to_path_buf())
        .chain(real(path))
        .any(|path| {
            system_directory(&path)
            || protected::SYSTEM.iter().any(|dir| same(Path::new(dir), &path))
            || homes.iter().any(|home| {
                protected::HOME.iter().any(|dir| same(&home.join(dir), &path))
                    || protected::CONTAINERS.iter().any(|dir| {
                        let place = home.join(dir);
                        path.ancestors().any(|above| same(&place, above))
                    })
            })
            // Where the user has all the applications, or all the fonts.
            || context.places.directories().any(|dir| dir.starts_with(&path) || same(dir, &path))
            || Prefix::directories().any(|dir| root.join(dir) == path)
            // One that holds the user's files, or all the packages.
            || held.iter().any(|dir| dir.starts_with(&path))
            || [home, root].iter().any(|dir| dir.starts_with(&path))
        })
}

/// Puts something in the trash of the user; whether it could be.
pub(super) fn trash(context: &Context<'_>, path: &Path) -> bool {
    if !context.linux {
        let call = script(TRASH, &path.display().to_string());
        return context.runner.run(&call).is_ok_and(|answer| answer.success);
    }
    let directory = context.places.data(context.home).join("Trash");
    let (files, notes) = (directory.join("files"), directory.join("info"));
    let name = path.file_name().unwrap_or_default().to_string_lossy();
    let put = || -> std::io::Result<()> {
        fs::create_dir_all(&files)?;
        fs::create_dir_all(&notes)?;
        let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH);
        let ([y, m, d], [h, min, s]) = record::date(now.unwrap_or_default().as_secs());
        let note = format!(
            "[Trash Info]\nPath={}\nDeletionDate={y:04}-{m:02}-{d:02}T{h:02}:{min:02}:{s:02}\n",
            percent(&path.to_string_lossy())
        );
        for number in 0.. {
            let name = match number {
                0 => name.to_string(),
                number => format!("{name}.{number}"),
            };
            let (to, info) = (files.join(&name), notes.join(format!("{name}.trashinfo")));
            if present(&to) || present(&info) {
                continue;
            }
            fs::write(&info, note)?;
            return crate::fs::move_any(path, &to).inspect_err(|_| {
                let _ = fs::remove_file(&info);
            });
        }
        Ok(())
    };
    put().is_ok()
}

/// A path as in the address of a file.
fn percent(path: &str) -> String {
    let mut out = String::with_capacity(path.len());
    for byte in path.bytes() {
        if byte.is_ascii_alphanumeric() || b"-_.~/!$&'()*+,;=:@".contains(&byte) {
            out.push(char::from(byte));
        } else {
            out.push_str(&format!("%{byte:02X}"));
        }
    }
    out
}

/// Removes a directory that has nothing but empty ones; whether it could be.
fn remove_empty(path: &Path) -> bool {
    if !is_real_dir(path) {
        return false;
    }
    let Ok(entries) = fs::read_dir(path) else {
        return false;
    };
    let noise = path.join(".DS_Store");
    let mut children: Vec<PathBuf> = entries.flatten().map(|entry| entry.path()).collect();
    children.retain(|child| *child != noise);
    // Nothing goes when something stays.
    children.iter().all(|child| is_real_dir(child))
        && children.iter().all(|child| remove_empty(child))
        && remove_any(&noise).is_ok()
        && fs::remove_dir(path).is_ok()
}

/// The text after `key` in a property list, as macOS writes it.
pub(crate) fn plist_string(text: &str, key: &str) -> Option<String> {
    plist_strings(text, key).into_iter().next()
}

/// All of them, for a key that is there several times.
pub(super) fn plist_strings(text: &str, key: &str) -> Vec<String> {
    let mark = format!("<key>{key}</key>");
    text.match_indices(&mark)
        .filter_map(|(at, _)| {
            let value = text[at + mark.len()..]
                .trim_start()
                .strip_prefix("<string>")?;
            let (value, _) = value.split_once("</string>")?;
            Some(
                value
                    .replace("&lt;", "<")
                    .replace("&gt;", ">")
                    .replace("&quot;", "\"")
                    .replace("&apos;", "'")
                    .replace("&amp;", "&"),
            )
        })
        .collect()
}
