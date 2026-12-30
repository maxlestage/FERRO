//! The casks of Homebrew: applications, fonts and commands that their vendors publish,
//! installed, upgraded and removed as Homebrew does, in its `Caskroom`. What is on disk
//! is what it would have written, so that either program can go on from the other.
//!
//! As for the packages ([`crate::pour`]), what was downloaded is prepared aside
//! ([`stage`]) and put in place through a journal: a failure or an interruption leaves
//! everything as it was ([`crate::pour::recover`]). Except what only the vendor's own
//! programs or the administrator do, which nothing can undo.
//!
//! The caller holds [`crate::pour::lock`], and [`crate::survey::casks_locked`].

mod approval;
mod artifact;
pub(crate) mod container;
mod foresight;
mod moved;
mod protected;
mod record;
mod run;
mod steps;
mod uninstall;

use std::path::{Path, PathBuf};
use std::time::Duration;

use serde_json::Value;

use crate::fs::{Journal, failed, is_link, is_real_dir, present, remove_any, resolved, writable};
use crate::survey::{self, Cask};
use crate::{BrewError, Prefix, Receipt, valid_name};
use artifact::{Artifact, Phase, Site};

pub use container::{may_need, needs};
pub use foresight::{Foreseen, Given, foresee, foresee_removal};
pub use moved::{any, relocate};
pub use record::Places;
pub(crate) use run::word;
pub use run::{Answer, Call, Runner, System, plain};
pub(crate) use uninstall::is_of_the_system;
pub(crate) use uninstall::left;
pub(crate) use uninstall::plist_string;

/// A cask to install, as the catalog has it for this machine.
#[derive(Clone, Copy, Debug, Default)]
pub struct Order<'a> {
    pub token: &'a str,
    /// The name it is still installed under, if it had another one.
    pub former: Option<&'a str>,
    pub version: &'a str,
    /// As Homebrew publishes them (`{"app": ["X.app"]}`), in their order, their
    /// placeholders (`$APPDIR`) not replaced.
    pub artifacts: &'a [Value],
    /// Names to change in what was downloaded: from, to.
    pub rename: &'a [(String, String)],
    /// The archive to open that is in the one that was downloaded.
    pub container_nested: Option<&'a str>,
    /// `naked`, `zip`, `dmg`: the format, when it is not to be found out.
    pub container_type: Option<&'a str>,
    /// The name of the downloaded file.
    pub file_name: &'a str,
    /// The only directory of a repository that matters.
    pub only_path: Option<&'a str>,
    /// Whether the application updates itself.
    pub auto_updates: bool,
    /// The SHA-256 of what was downloaded, kept for the casks whose version is `latest`.
    pub digest: Option<&'a str>,
    /// `homebrew/cask`.
    pub tap: &'a str,
    /// Its file in the copy of this tap, when that is not Homebrew's own.
    pub tap_file: Option<&'a str>,
    pub tap_git_head: Option<&'a str>,
    /// The version of Homebrew the catalog comes from.
    pub homebrew_version: &'a str,
    /// Asked for by name, not only needed by another cask.
    pub on_request: bool,
    /// `arm64` or `x86_64`.
    pub arch: &'a str,
    /// Since 1970.
    pub now: Duration,
    /// The casks it needs, as installed: name, version, asked for directly.
    pub casks: &'a [(String, String, bool)],
    /// The formulas it needs: name, version with revision, asked for directly.
    pub formulas: &'a [(String, String, bool)],
    /// Take over an application that is there already, when it is the same.
    pub adopt: bool,
    /// Put aside what is there already, that nobody installed here.
    pub replace: bool,
}

/// Where and for whom casks are installed, and what they may do.
#[derive(Clone, Copy, Debug)]
pub struct Context<'a> {
    pub prefix: &'a Prefix,
    pub places: &'a Places,
    /// The user's home directory, and name.
    pub home: &'a Path,
    pub user: &'a str,
    pub linux: bool,
    pub runner: &'a dyn Runner,
    /// Where a Mac has what is for all its users: `/Library`.
    pub library: &'a Path,
    /// The user accepts that `sudo` asks for their password. Otherwise what needs it is
    /// refused, or left for them to type when the rest does without.
    pub administrator: bool,
    /// The user accepts that programs of the vendor are run to install or remove.
    pub vendor_programs: bool,
    /// An upgrade does not close the applications that are open.
    pub leave_open: bool,
    /// The commands of an application are not linked in the prefix.
    pub no_commands: bool,
    /// What a removal takes away is also what the application made for its user, that its
    /// vendor says can go.
    pub zap: bool,
    /// The application this runs in (`__CFBundleIdentifier`): never closed.
    pub host: Option<&'a str>,
}

/// What was done, for the user.
#[derive(Clone, PartialEq, Eq, Debug, Default)]
pub struct Done {
    /// The version there was before.
    pub previous: Option<String>,
    /// What to know.
    pub notes: Vec<String>,
    /// The commands that are left to type, as the administrator.
    pub remaining: Vec<String>,
}

/// A cask ready to be put in place.
#[derive(Debug)]
pub struct Staged {
    /// The directory of this operation in [`Prefix::staging`].
    directory: PathBuf,
    /// What was downloaded, opened.
    path: PathBuf,
    /// What to know about it.
    pub notes: Vec<String>,
    /// What it could not undo is still in it.
    keep: bool,
}

impl Drop for Staged {
    fn drop(&mut self) {
        if !self.keep {
            let _ = remove_any(&self.directory);
        }
    }
}

impl<'a> Context<'a> {
    /// `Caskroom/<token>`.
    fn room(&self, token: &str) -> PathBuf {
        self.prefix.root().join("Caskroom").join(token)
    }

    /// Where Homebrew keeps what was downloaded, and links to where it went.
    fn staged(&self, token: &str, version: &str) -> PathBuf {
        self.room(token).join(version)
    }

    fn appdir(&self) -> &'a Path {
        self.places.directory("appdir")
    }

    /// The placeholders of the catalog, in the order Homebrew replaces them.
    fn replaced(&self, text: &str) -> String {
        if !text.contains('$') {
            return text.to_owned();
        }
        let path = |path: &Path| path.display().to_string();
        text.replace("/$HOME", &path(self.home))
            .replace("$HOMEBREW_PREFIX", &path(self.prefix.root()))
            .replace("$HOMEBREW_CELLAR", &path(self.prefix.cellar()))
            .replace("$APPDIR", &path(self.appdir()))
    }

    /// The `PATH` of the programs of a vendor.
    fn path(&self) -> String {
        let root = self.prefix.root().display();
        format!("{root}/bin:{root}/sbin:/usr/bin:/bin:/usr/sbin:/sbin")
    }

    /// Whether a place is in the directories of all the users, where only an administrator
    /// puts something: Homebrew does it with `sudo`.
    fn is_for_everyone(&self, path: &Path) -> bool {
        let parent = path.parent().unwrap_or(path);
        let real = |path: &Path| path.canonicalize().unwrap_or_else(|_| path.to_path_buf());
        let mut above = parent.ancestors().filter(|dir| dir.is_dir());
        let there = above.next().unwrap_or(parent);
        !self.linux
            && parent != self.library
            && parent.starts_with(self.library)
            && real(there).starts_with(real(self.library))
            && !writable(parent)
    }

    /// Where a path in the `Caskroom` is now, if its cask had another name.
    fn current(&self, path: &Path) -> PathBuf {
        let caskroom = self.prefix.root().join("Caskroom");
        let now = || {
            let rest = path.strip_prefix(&caskroom).ok()?;
            let former = rest.components().next()?.as_os_str().to_str()?;
            let rest = rest.strip_prefix(former).ok()?;
            let now = current_name(self.prefix, former);
            Some(caskroom.join(now).join(rest))
        };
        now().unwrap_or_else(|| path.to_path_buf())
    }

    fn protected(&self, path: &Path) -> bool {
        uninstall::is_protected(self, path)
    }

    /// What put `path` there, and whether it is a cask.
    fn owner(&self, path: &Path) -> Option<(String, bool)> {
        let caskroom = self.prefix.root().join("Caskroom");
        let of = |path: &Path| -> Option<(String, bool)> {
            let homes = [
                (self.prefix.cellar().to_path_buf(), false),
                (self.prefix.root().join("opt"), false),
                (caskroom.clone(), true),
            ];
            homes.iter().find_map(|(home, cask)| {
                let real = home.canonicalize().unwrap_or_else(|_| home.clone());
                let rest = path
                    .strip_prefix(home)
                    .or_else(|_| path.strip_prefix(&real));
                let name = rest.ok()?.components().next()?.as_os_str().to_str()?;
                Some(match cask {
                    // Linked when it had another name.
                    true => (current_name(self.prefix, name), true),
                    false => (name.to_owned(), false),
                })
            })
        };
        if is_link(path) {
            return of(&resolved(path)).or_else(|| of(&path.canonicalize().ok()?));
        }
        // A cask has a link to what it moved elsewhere, not deep in what it downloaded.
        fn leads(directory: &Path, to: &Path, depth: u32) -> bool {
            let entries = std::fs::read_dir(directory).into_iter().flatten().flatten();
            entries.map(|entry| entry.path()).any(|path| {
                (is_link(&path) && resolved(&path) == to)
                    || (depth > 0 && is_real_dir(&path) && leads(&path, to, depth - 1))
            })
        }
        let rooms = std::fs::read_dir(&caskroom).into_iter().flatten().flatten();
        rooms
            .filter(|room| is_real_dir(&room.path()) && leads(&room.path(), path, 4))
            .find_map(|room| Some((room.file_name().into_string().ok()?, true)))
    }

    /// Runs a program that must succeed.
    fn must(&self, call: &Call) -> Result<Answer, BrewError> {
        let failed =
            |problem: String| BrewError::Refused(format!("`{}` failed: {problem}", call.shown()));
        match self.runner.run(call) {
            Ok(answer) if answer.success => Ok(answer),
            Ok(answer) => Err(failed(answer.problem())),
            Err(error) => Err(failed(error.to_string())),
        }
    }

    /// Why something could not be done to `path`: macOS protects the applications from
    /// the programs the user did not allow.
    fn denied(&self, path: &Path, action: &'static str, error: std::io::Error) -> BrewError {
        const NOT_PERMITTED: i32 = 1;
        if !self.linux && error.raw_os_error() == Some(NOT_PERMITTED) {
            return BrewError::Refused(format!(
                "macOS does not let the terminal {action} {}: allow it in System Settings > \
                 Privacy & Security > App Management, then try again",
                path.display()
            ));
        }
        failed(action, path)(error)
    }
}

/// What is being done to a cask.
struct Work<'a> {
    context: &'a Context<'a>,
    token: &'a str,
    /// The directory of the version at hand.
    staged: PathBuf,
    journal: Journal,
    /// A directory of this operation.
    aside: PathBuf,
    upgrade: bool,
    notes: Vec<String>,
    /// What went where, by stanza.
    placed: Vec<(&'static str, PathBuf)>,
    /// What was there already, and is now of the cask.
    adopted: Vec<PathBuf>,
    /// The places the older version had.
    replaced: Vec<PathBuf>,
    /// For the end: see [`Work::finish`].
    trash: Vec<PathBuf>,
    empty: Vec<String>,
    later: Vec<(Call, bool)>,
    /// The part of it that is of the older version: see [`Work::settle`].
    older: Vec<(Call, bool)>,
    /// What takes the administrator too, but was not told before: it is left for the user.
    untold: Vec<String>,
    /// What `later` removes: files, and links.
    leaving: Vec<PathBuf>,
    unlinked: Vec<PathBuf>,
    /// Files of the older version were removed for good: see [`Work::settle`].
    gone: bool,
    /// What a failure does not put back, for the user.
    stays: Vec<String>,
    /// What the administrator did, undone by these, each at its place in the journal.
    rooted: Vec<Rooted>,
    /// The applications that were closed.
    reopen: Vec<String>,
    /// Those of the older version its user allowed, by the place of the new one, and what
    /// their signature requires, if it can be used.
    allowed: Vec<(PathBuf, Option<String>)>,
}

/// What undoes something that the administrator did.
struct Rooted {
    /// What the journal had by then: the rest is undone before.
    mark: usize,
    back: Call,
    /// For a move, what goes back, and to where nothing may be.
    moved: Option<(PathBuf, PathBuf)>,
}

/// Whether `version` can be the name of a directory of the Caskroom.
pub fn valid_version(version: &str) -> bool {
    !version.is_empty()
        && version.len() <= 200
        && !version.starts_with('.')
        && version
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b".,:-_+ ".contains(&b))
}

/// The name a cask has here, when `token` is a former one: a link in the `Caskroom` leads
/// from one to the other.
pub fn current_name(prefix: &Prefix, token: &str) -> String {
    let caskroom = prefix.root().join("Caskroom");
    let room = caskroom.join(token);
    if valid_name(token) && is_link(&room) {
        let target = resolved(&room);
        if let Some(name) = target.file_name().and_then(|n| n.to_str())
            && target.parent() == Some(&caskroom)
            && is_real_dir(&target)
        {
            return name.to_owned();
        }
    }
    token.to_owned()
}

/// Gives an installed cask the name Homebrew has for it now, as `brew` does: its directory
/// has this name, and the former one leads there, for what was linked under it.
pub fn rename(prefix: &Prefix, former: &str, name: &str) -> Result<(), BrewError> {
    let missing = || BrewError::NotInstalled {
        name: former.to_owned(),
    };
    let cask = installed(prefix, former).ok_or_else(missing)?;
    let caskroom = prefix.root().join("Caskroom");
    let (from, to) = (caskroom.join(former), caskroom.join(name));
    if !valid_name(name) || cask.pinned.is_some() || installed(prefix, name).is_some() {
        return Err(BrewError::Refused(format!(
            "{former} is now called {name}, and cannot take this name here: it is pinned, or \
             there is a {name} already"
        )));
    }
    crate::pour::in_a_journal(prefix, name, |journal| {
        if present(&to) {
            // A link, or what an interruption left.
            journal.remove(&to).map_err(failed("remove", &to))?;
        }
        journal.rename(&from, &to).map_err(failed("move", &from))?;
        let mut links = crate::pour::links_to(&caskroom, &from);
        links.push(from.clone());
        for link in links {
            journal
                .remove(&link)
                .and_then(|()| journal.symlink(Path::new(name), &link))
                .map_err(failed("write", &link))?;
        }
        for (path, renamed, text) in survey::definitions(&to, former, name) {
            journal.remove(&path).map_err(failed("remove", &path))?;
            journal
                .write(&renamed, &text)
                .map_err(failed("write", &renamed))?;
        }
        Ok(())
    })
}

/// Writes down that the user asked for an installed cask, or that it only came for others.
pub fn ask_for(prefix: &Prefix, token: &str, asked: bool) -> Result<(), BrewError> {
    let records = prefix.root().join("Caskroom").join(token).join(".metadata");
    let Some(mut receipt) = Receipt::read(&records) else {
        return Err(BrewError::Refused(format!(
            "what is written of {token} cannot be read"
        )));
    };
    receipt.set_on_request(asked);
    receipt.write(&records)
}

/// The cask `token` as it is installed, whoever installed it.
pub fn installed(prefix: &Prefix, token: &str) -> Option<Cask> {
    let room = prefix.root().join("Caskroom").join(token);
    // A link is the former name of a cask.
    let there = valid_name(token) && is_real_dir(&room) && is_real_dir(&room.join(".metadata"));
    there.then(|| survey::cask(prefix, &room))
}

/// The names of the links that a cask makes in the prefix, for the commands, the manual pages
/// and the completions that `artifacts` lists.
pub(crate) fn links(artifacts: &[Value]) -> Vec<String> {
    let of = |artifact: &Value| -> Option<String> {
        let (stanza, value) = artifact.as_object()?.iter().next()?;
        let is_page = stanza == "manpage";
        if !is_page && stanza != "binary" && !stanza.ends_with("_completion") {
            return None;
        }
        let values = value
            .as_array()
            .map_or(std::slice::from_ref(value), Vec::as_slice);
        let target = values
            .iter()
            .find_map(|value| value.get("target")?.as_str());
        let name = target.or_else(|| values.first()?.as_str())?;
        let name = Path::new(name).file_name()?.to_str()?;
        Some(artifact::completion(stanza, name))
    };
    artifacts.iter().filter_map(of).collect()
}

/// Says what there is to remove of a cask that was left halfway, whose receipt does not:
/// `artifacts`, of the catalog. Homebrew does the same.
pub fn complete(context: &Context<'_>, cask: &mut Cask, artifacts: &[Value]) {
    if cask.halfway && cask.artifacts.is_empty() {
        cask.artifacts = record::uninstall_artifacts(context, artifacts);
    }
}

/// The cask that `order` replaces, with what there is to remove of it.
fn replaced(context: &Context<'_>, order: &Order<'_>) -> Option<Cask> {
    let former = || installed(context.prefix, order.former?);
    let mut cask = installed(context.prefix, order.token).or_else(former)?;
    complete(context, &mut cask, order.artifacts);
    Some(cask)
}

/// What Homebrew puts aside for the time of an upgrade, and leaves when it is stopped.
fn put_aside(context: &Context<'_>, token: &str) -> Vec<PathBuf> {
    let places = [context.room(token), record::directory(context, token)];
    let entries = places.iter().filter_map(|dir| std::fs::read_dir(dir).ok());
    let entries = entries.flatten().flatten().map(|entry| entry.path());
    entries
        .filter(|path| {
            path.extension().is_some_and(|kind| kind == "upgrading") && is_real_dir(path)
        })
        .collect()
}

/// Everything of an order, read; an error says what FERRO cannot do.
fn read<'a>(context: &Context<'_>, order: &Order<'a>) -> Result<Vec<Artifact<'a>>, BrewError> {
    let refused = |reason: String| BrewError::Unavailable {
        name: order.token.to_owned(),
        reason,
    };
    if !valid_name(order.token) || !valid_version(order.version) {
        return Err(refused(format!(
            "`{}` cannot be the name of a directory",
            order.version
        )));
    }
    let site = Site {
        token: order.token,
        version: order.version,
        only_path: order.only_path,
    };
    let artifacts = order.artifacts.iter();
    let mut artifacts: Vec<Artifact<'a>> = artifacts
        .map(|artifact| Artifact::read(context, site, artifact))
        .collect::<Result<_, _>>()
        .map_err(refused)?;
    artifacts.retain(|artifact| artifact::is_wanted(context, artifact));
    for artifact in &artifacts {
        if let Artifact::Steps { phase, steps } = artifact {
            steps::check(context, site, *phase, steps).map_err(refused)?;
        }
    }
    Ok(artifacts)
}

/// What an installed cask has, and what could not be understood of it.
fn read_installed<'a>(
    context: &Context<'_>,
    cask: &'a Cask,
    version: &str,
    only_path: Option<&str>,
) -> (Vec<Artifact<'a>>, Vec<String>) {
    let site = Site {
        token: &cask.token,
        version,
        only_path,
    };
    let mut notes = Vec::new();
    let artifacts = cask.artifacts.iter().filter_map(|artifact| {
        Artifact::read(context, site, artifact)
            .map_err(|problem| notes.push(format!("a part of {} may stay: {problem}", cask.token)))
            .ok()
    });
    (artifacts.collect(), notes)
}

/// Where the applications go.
fn applications(artifacts: &[Artifact<'_>]) -> Vec<PathBuf> {
    let applications = artifacts.iter().filter_map(|artifact| match artifact {
        Artifact::Moved { kind, target, .. } if kind.stanza == "app" => Some(target.clone()),
        _ => None,
    });
    applications.collect()
}

/// Refuses, before anything is touched, to remove a cask that could only be in part.
fn removable(
    context: &Context<'_>,
    site: Site<'_>,
    artifacts: &[Artifact<'_>],
) -> Result<(), BrewError> {
    let staged = context.staged(site.token, site.version);
    for artifact in artifacts {
        match artifact {
            Artifact::Uninstall(value) => uninstall::check(context, site.token, &staged, value)?,
            Artifact::Zap(value) if context.zap => {
                uninstall::check(context, site.token, &staged, value)?;
            }
            Artifact::Steps {
                phase: phase @ (Phase::UninstallPreflight | Phase::UninstallPostflight),
                steps,
            } => steps::check(context, site, *phase, steps).map_err(|problem| {
                BrewError::Refused(format!("{} cannot be removed: {problem}", site.token))
            })?,
            // Told before anything is touched, as for a package of macOS.
            Artifact::Moved { source, target, .. }
                if !context.administrator
                    && present(target)
                    && artifact::is_theirs(context, source, target)
                    && (artifact::is_held(target) || context.is_for_everyone(target)) =>
            {
                return Err(of_the_administrator(site.token, target));
            }
            _ => {}
        }
    }
    Ok(())
}

/// The directory of a repository an installed cask was made from.
fn only_path(context: &Context<'_>, token: &str, version: &str) -> Option<String> {
    let versioned = record::directory(context, token).join(version);
    let latest = std::fs::read_dir(versioned)
        .ok()?
        .flatten()
        .map(|e| e.path())
        .max()?;
    let text = std::fs::read(latest.join("Casks").join(format!("{token}.json"))).ok()?;
    let saved: Value = serde_json::from_slice(&text).ok()?;
    let only = saved.get("url_specs")?.get("only_path")?.as_str()?;
    Some(only.to_owned())
}

fn targets(artifacts: &[Artifact<'_>]) -> Vec<PathBuf> {
    artifacts
        .iter()
        .filter_map(|artifact| match artifact {
            Artifact::Moved { target, .. } | Artifact::Linked { target, .. } => {
                Some(target.clone())
            }
            _ => None,
        })
        .collect()
}

/// The directories of bundles that come again.
fn kept(artifacts: &[Artifact<'_>], next: &[Artifact<'_>]) -> Vec<PathBuf> {
    let bundle = |artifact: &Artifact<'_>| match artifact {
        Artifact::Moved { kind, target, .. } => Some((*kind, target.clone())),
        _ => None,
    };
    let next: Vec<_> = next.iter().filter_map(bundle).collect();
    let mut kept: Vec<_> = artifacts.iter().filter_map(bundle).collect();
    kept.retain(|bundle| next.contains(bundle) && is_real_dir(&bundle.1));
    kept.into_iter().map(|(_, target)| target).collect()
}

/// Moves something as the administrator.
fn moving(from: &Path, to: &Path) -> Call {
    Call::new("/bin/mv")
        .args(["--".as_ref(), from, to])
        .root(true)
}

/// The version that is there, and what it has.
#[derive(Debug)]
struct Old<'a> {
    cask: &'a Cask,
    version: &'a str,
    places: Places,
    only_path: Option<String>,
}

impl<'a> Old<'a> {
    fn of(context: &Context<'_>, cask: &'a Cask) -> Result<Old<'a>, BrewError> {
        let token = &cask.token;
        if let Some(pinned) = &cask.pinned {
            return Err(BrewError::Refused(format!(
                "{token} is kept at version {pinned}: unpin it first"
            )));
        }
        let version = cask.version.as_deref();
        let version = version
            .filter(|v| valid_version(v) && valid_name(token))
            .ok_or_else(|| {
                BrewError::Refused(format!(
                    "what Homebrew wrote about {token} is damaged, in {}: what it installed is not \
                 known",
                    record::directory(context, token).display()
                ))
            })?;
        let old = Old {
            cask,
            version,
            places: context.places.installed(&cask.directories),
            only_path: only_path(context, token, version),
        };
        let staged = context.staged(token, version);
        let entries = std::fs::read_dir(&staged).into_iter().flatten().flatten();
        let moved = entries
            .map(|entry| entry.path())
            .find(|path| is_link(path) && !resolved(path).starts_with(&staged) && path.exists());
        if let Some(path) = moved.filter(|_| cask.artifacts.is_empty()) {
            return Err(BrewError::Refused(format!(
                "what {token} installed is not written in its receipt, but it put {} there: \
                 remove it by hand first",
                resolved(&path).display()
            )));
        }
        Ok(old)
    }

    /// Where its applications are, as it was installed: `context` has its places.
    fn applications(&self, context: &Context<'_>) -> Vec<PathBuf> {
        let only_path = self.only_path.as_deref();
        let (artifacts, _) = read_installed(context, self.cask, self.version, only_path);
        applications(&artifacts)
    }

    fn site(&self) -> Site<'_> {
        Site {
            token: &self.cask.token,
            version: self.version,
            only_path: self.only_path.as_deref(),
        }
    }
}

/// Whether a cask can be installed, or upgraded, before it is downloaded: what it has
/// is understood and allowed, and its places are free.
pub fn check(context: &Context<'_>, order: &Order<'_>) -> Result<(), BrewError> {
    check_without(context, order, &[])
}

/// The same, once the casks `going` are removed.
pub fn check_without(
    context: &Context<'_>,
    order: &Order<'_>,
    going: &[Cask],
) -> Result<(), BrewError> {
    let cask = replaced(context, order);
    let old = cask
        .as_ref()
        .map(|cask| Old::of(context, cask))
        .transpose()?;
    let places = match &cask {
        Some(cask) => context.places.keeping(&cask.chosen),
        None => context.places.clone(),
    };
    let new = Context {
        places: &places,
        ..*context
    };
    let artifacts = read(&new, order)?;
    let mut replaced = Vec::new();
    if let Some(old) = &old {
        replaced = frees(context, old)?;
        let before = before(context, old);
        let (theirs, _) = read_installed(&before, old.cask, old.version, old.only_path.as_deref());
        if let Some(held) = uninstall::held(&before, &theirs, &targets(&artifacts)) {
            return Err(of_the_administrator(order.token, &held));
        }
    }
    for cask in going {
        replaced.extend(frees(context, &Old::of(context, cask)?)?);
    }
    for artifact in &artifacts {
        artifact::check(&new, order, artifact, &replaced)?;
    }
    Ok(())
}

/// The same, with the places an installed cask was put in.
fn before<'a>(context: &Context<'a>, old: &'a Old<'_>) -> Context<'a> {
    Context {
        places: &old.places,
        ..*context
    }
}

/// The refusal to replace, or remove, what only an administrator can.
fn of_the_administrator(token: &str, path: &Path) -> BrewError {
    BrewError::Refused(format!(
        "{token} cannot be replaced nor removed: only an administrator can change {}, which was \
         not allowed",
        path.display()
    ))
}

/// The places that an installed cask leaves when it goes, if it can.
fn frees(context: &Context<'_>, old: &Old<'_>) -> Result<Vec<PathBuf>, BrewError> {
    let before = before(context, old);
    let (removed, _) = read_installed(&before, old.cask, old.version, old.only_path.as_deref());
    removable(&before, old.site(), &removed)?;
    // Not what the user put there since.
    let theirs = removed.iter().filter(|artifact| match artifact {
        Artifact::Moved { source, target, .. } => artifact::is_theirs(context, source, target),
        Artifact::Linked { source, target, .. } => {
            (is_link(target) && resolved(target) == *source)
                || matches!(context.owner(target), Some((name, true)) if name == old.cask.token)
        }
        _ => false,
    });
    Ok(theirs
        .flat_map(|artifact| targets(std::slice::from_ref(artifact)))
        .collect())
}

/// Opens what was downloaded, whose digest was verified, as `order` says: a file, or
/// the directory of a copied repository. Nothing is installed yet; several can be
/// prepared at a time.
pub fn stage(
    context: &Context<'_>,
    order: &Order<'_>,
    archive: &Path,
) -> Result<Staged, BrewError> {
    if !valid_name(order.token) || !valid_version(order.version) {
        read(context, order)?;
    }
    let directory = crate::pour::operation(context.prefix, order.token);
    let mut staged = Staged {
        path: directory.join("new"),
        directory,
        notes: Vec::new(),
        keep: false,
    };
    let scratch = staged.directory.join("parts");
    staged.notes = container::open(context, order, archive, &staged.path, &scratch)?;
    remove_any(&scratch).map_err(failed("remove", &scratch))?;
    let mut sources: Vec<&str> = order
        .artifacts
        .iter()
        .filter(|artifact| {
            let made = [
                "command_wrapper",
                "generated_script",
                "generate_completions_from_executable",
            ];
            made.iter().all(|kind| artifact.get(kind).is_none())
        })
        .filter_map(|artifact| {
            let (_, value) = artifact
                .as_object()?
                .iter()
                .find(|(key, _)| *key != "target")?;
            value.as_array()?.first()?.as_str()
        })
        .filter(|source| !source.starts_with(['$', '/', '~']))
        .collect();
    sources.sort_unstable();
    sources.dedup();
    if let ([source], None) = (sources.as_slice(), order.only_path) {
        container::only_file(&staged.path, source)?;
    }
    container::quarantine(context, archive, &staged.path, order.now)?;
    Ok(staged)
}

/// Puts a prepared cask in place. If it fails, everything is as it was.
pub fn install(
    context: &Context<'_>,
    order: &Order<'_>,
    staged: Staged,
) -> Result<Done, BrewError> {
    if let Some(cask) = installed(context.prefix, order.token)
        && let Some(version) = cask.version
    {
        return Err(BrewError::Refused(format!(
            "{} is installed already, in version {version}",
            order.token
        )));
    }
    put(context, order, staged, None)
}

/// Replaces the version that is installed, whatever it is, by a prepared one. If it
/// fails, the old one is back.
pub fn upgrade(
    context: &Context<'_>,
    order: &Order<'_>,
    staged: Staged,
) -> Result<Done, BrewError> {
    let cask = replaced(context, order).ok_or_else(|| BrewError::NotInstalled {
        name: order.token.to_owned(),
    })?;
    let order = Order {
        // Who asked for it does not change with the version.
        on_request: cask.on_request,
        ..*order
    };
    let old = Old::of(context, &cask)?;
    put(context, &order, staged, Some(&old))
}

fn put(
    context: &Context<'_>,
    order: &Order<'_>,
    mut staged: Staged,
    old: Option<&Old<'_>>,
) -> Result<Done, BrewError> {
    check(context, order)?;
    let places = match old {
        Some(old) => context.places.keeping(&old.cask.chosen),
        None => context.places.clone(),
    };
    let new = Context {
        places: &places,
        ..*context
    };
    let before = Context {
        places: old.map_or(context.places, |old| &old.places),
        ..*context
    };
    let artifacts = read(&new, order)?;
    let notes = std::mem::take(&mut staged.notes);
    // What is in the `Caskroom` is installed, whatever happens to the machine.
    ferro_platform::flush(&[&staged.path], &[])
        .map_err(failed("write to the disk", &staged.path))?;
    let result = journaled(
        &new,
        order.token,
        &mut staged,
        old.is_some(),
        |work, source| {
            work.notes = notes;
            let mut kept = Vec::new();
            if let Some(old) = old {
                // Before they go. The name of an application can change with the version.
                let (theirs, ours) = (old.applications(&before), applications(&artifacts));
                if theirs.len() == ours.len() {
                    let pairs = theirs.iter().zip(ours);
                    work.allowed = pairs
                        .filter_map(|(theirs, ours)| Some((ours, approval::given(&new, theirs)?)))
                        .collect();
                }
                kept = work.leave(&before, old, &artifacts)?;
            }
            work.arrive(order, &artifacts, source, &kept)?;
            for path in put_aside(&new, order.token) {
                work.journal
                    .remove(&path)
                    .map_err(|e| new.denied(&path, "remove", e))?;
            }
            Ok(())
        },
    );
    let mut done = result?;
    done.previous = old.map(|old| old.version.to_owned());
    Ok(done)
}

/// Whether [`uninstall`] would refuse, before it touches anything.
pub fn can_be_removed(context: &Context<'_>, cask: &Cask) -> Result<(), BrewError> {
    let old = Old::of(context, cask)?;
    let before = Context {
        places: &old.places,
        ..*context
    };
    let site = old.site();
    let (artifacts, _) = read_installed(&before, cask, old.version, site.only_path);
    removable(&before, site, &artifacts)
}

/// Removes an installed cask, whoever installed it. The files of the user stay, unless
/// the context says [`zap`](Context::zap).
pub fn uninstall(context: &Context<'_>, cask: &Cask) -> Result<Done, BrewError> {
    let old = Old::of(context, cask)?;
    let before = Context {
        places: &old.places,
        ..*context
    };
    let room = context.room(&cask.token);
    let mut staged = Staged {
        directory: crate::pour::operation(context.prefix, &cask.token),
        path: PathBuf::new(),
        notes: Vec::new(),
        keep: false,
    };
    let mut done = journaled(&before, &cask.token, &mut staged, false, |work, _| {
        work.leave(&before, &old, &[])?;
        work.journal
            .remove(&room)
            .map_err(|e| context.denied(&room, "remove", e))?;
        // The former names of the cask.
        let caskroom = context.prefix.root().join("Caskroom");
        for entry in std::fs::read_dir(caskroom).into_iter().flatten().flatten() {
            let link = entry.path();
            if is_link(&link) && resolved(&link) == room {
                work.journal
                    .remove(&link)
                    .map_err(failed("remove", &link))?;
            }
        }
        Ok(())
    })?;
    done.previous = Some(old.version.to_owned());
    Ok(done)
}

/// What the only application of an installed cask shows now, and what it showed when it was
/// installed as the version `then`.
struct Shown {
    now: (Option<String>, Option<String>),
    recorded: (Option<String>, Option<String>),
    then: String,
}

fn shown(context: &Context<'_>, cask: &Cask) -> Option<Shown> {
    // Whether it is kept at a version changes nothing to the one it has.
    let cask = Cask {
        pinned: None,
        ..cask.clone()
    };
    let old = Old::of(context, &cask).ok()?;
    let before = Context {
        places: &old.places,
        ..*context
    };
    let applications = old.applications(&before);
    let [application] = applications.as_slice() else {
        return None;
    };
    let receipt =
        survey::read_json(&record::directory(context, &cask.token).join(crate::receipt::FILE));
    let recorded = |key: &str| {
        let text = receipt.get("source")?.get(key)?.as_str()?;
        Some(text.to_owned())
    };
    Some(Shown {
        now: artifact::versions(&before, application),
        recorded: (recorded("bundle_short_version"), recorded("bundle_version")),
        then: old.version.to_owned(),
    })
}

/// The version the application of an installed cask brought itself to, when it is the one
/// Homebrew publishes, `version`, or a later one: to replace it would be to go back.
/// Only when that is sure: many applications number their versions in their own way.
pub fn ahead(context: &Context<'_>, cask: &Cask, version: &str) -> Option<String> {
    let Shown {
        now,
        recorded,
        then,
    } = shown(context, cask)?;
    let is_ahead = record::is_ahead(
        (now.0.as_deref()?, now.1.as_deref()),
        (recorded.0.as_deref(), recorded.1.as_deref()),
        &then,
        version,
    );
    is_ahead.then_some(now.0?)
}

/// The version the only application of an installed cask shows, when it is another one than
/// at its installation: it updated itself.
pub fn moved_to(context: &Context<'_>, cask: &Cask) -> Option<String> {
    let Shown { now, recorded, .. } = shown(context, cask)?;
    let (now, then) = (now.0?, recorded.0?);
    (now != then && !matches!(now.as_str(), "" | "0" | "0.0")).then_some(now)
}

/// Whether the application of an installed cask, which updates itself, did not do it: it is
/// older than `version`, as Homebrew judges it.
pub fn behind(context: &Context<'_>, cask: &Cask, version: &str) -> bool {
    shown(context, cask).is_some_and(
        |Shown {
             now,
             recorded,
             then,
         }| {
            record::is_behind(
                (now.0.as_deref(), now.1.as_deref()),
                (recorded.0.as_deref(), recorded.1.as_deref()),
                &then,
                version,
            )
        },
    )
}

/// Does `work` in the directory of an operation: whole, or not at all.
fn journaled<'a>(
    context: &'a Context<'a>,
    token: &'a str,
    staged: &mut Staged,
    upgrade: bool,
    work: impl FnOnce(&mut Work<'a>, &Path) -> Result<(), BrewError>,
) -> Result<Done, BrewError> {
    let mut state = Work {
        context,
        token,
        staged: PathBuf::new(),
        journal: Journal::open(&staged.directory, token)?,
        aside: staged.directory.clone(),
        upgrade,
        notes: Vec::new(),
        placed: Vec::new(),
        adopted: Vec::new(),
        replaced: Vec::new(),
        trash: Vec::new(),
        empty: Vec::new(),
        later: Vec::new(),
        older: Vec::new(),
        untold: Vec::new(),
        leaving: Vec::new(),
        unlinked: Vec::new(),
        gone: false,
        stays: Vec::new(),
        rooted: Vec::new(),
        reopen: Vec::new(),
        allowed: Vec::new(),
    };
    let result = work(&mut state, &staged.path)
        .and_then(|()| state.authorize())
        .and_then(|()| state.write_left())
        .and_then(|()| crate::pour::finished(&mut state.journal, ()));
    let reopen = std::mem::take(&mut state.reopen);
    let reopened = || {
        for application in &reopen {
            let open = Call::new("/usr/bin/open").args(["-g", "-b", application]);
            let _ = context.runner.run(&open);
        }
    };
    if let Err(mut error) = result {
        if state.gone {
            error = BrewError::OlderGone {
                name: token.to_owned(),
                error: error.to_string(),
            };
        }
        let (mut problems, stays) = state.undo();
        reopened();
        // What could not go back is still there.
        staged.keep = !problems.is_empty();
        problems.extend(stays);
        if problems.is_empty() {
            return Err(error);
        }
        return Err(BrewError::NotUndone {
            error: error.to_string(),
            problems,
        });
    }
    let remaining = state.finish();
    state.announce();
    state.journal.commit();
    reopened();
    Ok(Done {
        previous: None,
        notes: state.notes,
        remaining,
    })
}

impl<'a> Work<'a> {
    /// Has the administrator do `call`, which `back` undoes.
    fn rooted(&mut self, call: Call, back: Call) -> Result<(), BrewError> {
        self.context.must(&call.root(true))?;
        self.rooted.push(Rooted {
            mark: self.journal.mark(),
            back: back.root(true),
            moved: None,
        });
        Ok(())
    }

    /// Has the administrator move something to where there is nothing. The journal knows it
    /// too, for an interruption to be told: nothing asks for a password then.
    fn move_as_root(&mut self, from: &Path, to: &Path) -> Result<(), BrewError> {
        let context = self.context;
        let mut refused = None;
        let moved = self.journal.rename_by(from, to, || {
            let done = context.must(&moving(from, to));
            done.map(drop).map_err(|error| {
                refused = Some(error);
                std::io::Error::other("not moved")
            })
        });
        if let Err(error) = moved {
            return Err(refused.unwrap_or_else(|| failed("move", from)(error)));
        }
        self.rooted.push(Rooted {
            mark: self.journal.mark(),
            back: moving(to, from),
            moved: Some((to.to_path_buf(), from.to_path_buf())),
        });
        Ok(())
    }

    /// Undoes all that was done, in reverse. Returns what could not be, then what is not
    /// undone.
    fn undo(mut self) -> (Vec<String>, Vec<String>) {
        for rooted in std::mem::take(&mut self.rooted).into_iter().rev() {
            // What stays is tried again, and told, by the journal.
            let _ = self.journal.undo_to(rooted.mark);
            let moved = rooted.moved.as_ref();
            if moved.is_some_and(|(now, before)| !present(now) || present(before)) {
                continue;
            }
            match self.context.must(&rooted.back) {
                Err(error) if moved.is_none() => self.stays.push(error.to_string()),
                Err(error) => tracing::warn!("{error}"),
                Ok(_) => {}
            }
        }
        (self.journal.undo(), self.stays)
    }

    /// Takes the installed version away; the directories of bundles that `next` fills
    /// again stay, empty, and are returned.
    fn leave(
        &mut self,
        context: &'a Context<'a>,
        old: &Old<'_>,
        next: &[Artifact<'_>],
    ) -> Result<Vec<PathBuf>, BrewError> {
        // Where it was put, which may not be where the next one goes.
        let new = std::mem::replace(&mut self.context, context);
        let site = old.site();
        let (artifacts, notes) = read_installed(context, old.cask, old.version, site.only_path);
        self.notes.extend(notes);
        self.staged = context.staged(self.token, old.version);
        removable(context, site, &artifacts)?;
        let mut kept = kept(&artifacts, next);
        for artifact in &artifacts {
            if let Artifact::Steps { phase, steps } = artifact {
                match phase {
                    Phase::Preflight => self.undo_links(site, steps)?,
                    Phase::UninstallPreflight => self.steps(site, *phase, steps)?,
                    _ => {}
                }
            }
        }
        for artifact in &artifacts {
            match artifact {
                Artifact::Uninstall(value) => self.directives(value, &artifacts, false)?,
                Artifact::Zap(value) if context.zap => self.directives(value, &artifacts, true)?,
                _ => {}
            }
        }
        for artifact in &artifacts {
            match artifact {
                Artifact::Steps {
                    phase: Phase::Postflight,
                    steps,
                } => self.undo_links(site, steps)?,
                Artifact::Steps {
                    phase: phase @ Phase::UninstallPostflight,
                    steps,
                } => self.steps(site, *phase, steps)?,
                artifact => self.remove(artifact, &kept)?,
            }
        }
        // Only those it really emptied.
        kept.retain(|target| self.placed.iter().any(|(_, placed)| placed == target));
        self.placed.clear();
        self.replaced = targets(&artifacts);
        if self.upgrade {
            let metadata = record::directory(context, self.token);
            for path in [self.staged.clone(), metadata.join(old.version)] {
                self.journal
                    .remove(&path)
                    .map_err(failed("remove", &path))?;
            }
        }
        if self.upgrade {
            self.older = std::mem::take(&mut self.later);
        }
        self.context = new;
        Ok(kept)
    }

    /// Puts the new version in place, from `source`.
    fn arrive(
        &mut self,
        order: &Order<'_>,
        artifacts: &[Artifact<'_>],
        source: &Path,
        kept: &[PathBuf],
    ) -> Result<(), BrewError> {
        let context = self.context;
        let site = Site {
            token: order.token,
            version: order.version,
            only_path: order.only_path,
        };
        self.staged = context.staged(order.token, order.version);
        let room = context.room(order.token);
        self.journal
            .create_dir_all(&room)
            .map_err(failed("create", &room))?;
        // What an interruption left, or a version whose definition was lost.
        let metadata = record::directory(context, order.token);
        for path in [self.staged.clone(), metadata.join(order.version)] {
            if present(&path) {
                self.journal
                    .remove(&path)
                    .map_err(failed("remove", &path))?;
            }
        }
        self.journal
            .rename(source, &self.staged)
            .map_err(failed("move", source))?;
        record::definition(context, order, &mut self.journal)?;
        for artifact in artifacts {
            match artifact {
                Artifact::Steps {
                    phase: phase @ (Phase::Preflight | Phase::Postflight),
                    steps,
                } => self.steps(site, *phase, steps)?,
                artifact => self.install(artifact, order, kept)?,
            }
        }
        // While the application says these, it did not update itself.
        let mut apps = self.placed.iter().filter(|(stanza, _)| *stanza == "app");
        let versions = match (apps.next(), apps.next()) {
            (Some((_, app)), None)
                if order.auto_updates
                    && order.version != "latest"
                    && !self.adopted.contains(app) =>
            {
                Some(artifact::versions(context, app))
            }
            _ => None,
        };
        self.older_first();
        record::receipt(context, order, versions, &mut self.journal)
    }
}

#[cfg(test)]
mod tests;
