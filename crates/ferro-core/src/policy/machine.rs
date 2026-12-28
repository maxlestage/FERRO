//! The policies in force: that of the machine (`/etc/ferro/policy.toml`), which holds for every
//! account, profile and `FERRO_HOME` of it, the one [followed](super::follow), for every profile
//! of a home, and that of the environment. Each is asked and the first refusal wins, so that
//! none can loosen another.
//!
//! The last file of the machine that could be read is kept with the settings of the user: a
//! typing error of its administrator stops nobody, and lifts no rule.

use std::fs::{self, OpenOptions};
use std::io::{self, ErrorKind, Write};
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use ferro_config::Paths;

use super::follow::{self, Carried};
use super::{MOST, Policy};
use crate::{Error, Ferro};

/// What the file of a policy comes to.
#[derive(Clone, PartialEq, Eq, Debug, Default)]
pub enum InForce {
    /// There is none.
    #[default]
    Absent,
    Read(Policy),
    /// It cannot be used: the last one that could be holds in its place.
    Kept {
        policy: Policy,
        problem: String,
    },
    /// It cannot be used, and nobody knows what it allows: nothing is installed nor started.
    Unusable(String),
}

impl InForce {
    pub(super) fn of(file: &Path) -> InForce {
        if is_absent(file) {
            return InForce::Absent;
        }
        // One that never ends would stop every command.
        if fs::metadata(file).is_ok_and(|meta| !meta.is_file()) {
            return InForce::Unusable("it cannot be read (it is not a file)".into());
        }
        match Policy::load(file) {
            Ok(policy) => InForce::Read(policy),
            Err(Error::PolicyFile { problem, .. }) => InForce::Unusable(problem),
            Err(error) => InForce::Unusable(error.to_string()),
        }
    }

    /// That of the machine, whose `copy` follows it.
    fn of_machine(file: &Path, copy: &Path) -> InForce {
        let read = InForce::of(file);
        match read {
            InForce::Absent => {
                if fs::remove_file(copy).is_ok()
                    && let Some(directory) = copy.parent()
                {
                    // Only when nothing else is in it.
                    let _ = fs::remove_dir(directory);
                }
                InForce::Absent
            }
            InForce::Read(policy) => {
                // Where nothing can be written, it is read and holds all the same.
                if let Err(error) = keep(copy, &policy.text) {
                    tracing::debug!("{} was not written: {error}", copy.display());
                }
                InForce::Read(policy)
            }
            InForce::Unusable(problem) => {
                let last = ferro_platform::read_ordinary(copy, MOST).ok();
                let last = last.and_then(|text| String::from_utf8(text).ok());
                // It is asked about under the name of the one it is a copy of.
                let origin = file.display().to_string();
                match last.and_then(|text| Policy::parse(&text, &origin).ok()) {
                    Some(policy) => InForce::Kept { policy, problem },
                    None => InForce::Unusable(problem),
                }
            }
            kept @ InForce::Kept { .. } => kept,
        }
    }

    /// The rules that hold, if they are known and there are some.
    pub fn policy(&self) -> Option<&Policy> {
        match self {
            InForce::Read(policy) | InForce::Kept { policy, .. } => Some(policy),
            InForce::Absent | InForce::Unusable(_) => None,
        }
    }

    /// Why its file cannot be used, if it cannot.
    pub fn problem(&self) -> Option<&str> {
        match self {
            InForce::Kept { problem, .. } | InForce::Unusable(problem) => Some(problem),
            InForce::Absent | InForce::Read(_) => None,
        }
    }
}

/// Whether there is no file, as opposed to one that cannot be reached: a link that leads
/// nowhere, for the file or for a directory on the way to it, is not the absence of a policy.
pub(super) fn is_absent(file: &Path) -> bool {
    for place in file.ancestors() {
        match fs::symlink_metadata(place) {
            Ok(there) => {
                return place != file && (!there.is_symlink() || fs::metadata(place).is_ok());
            }
            Err(error) if error.kind() == ErrorKind::NotFound => {}
            Err(_) => return false,
        }
    }
    true
}

/// Writes the copy in one step, for this user alone: the file of the machine may not be for
/// all to read. Several FERRO can do it at once, each profile having its own lock. Another
/// account that uses this home (`sudo ferro`) leaves it alone: its owner could neither read
/// nor replace what it would write.
fn keep(copy: &Path, text: &str) -> io::Result<()> {
    if ferro_platform::read_ordinary(copy, MOST).is_ok_and(|there| there == text.as_bytes()) {
        return Ok(());
    }
    belongs_to_another(copy)?;
    if let Some(directory) = copy.parent() {
        ferro_config::create_private(directory)?;
    }
    put(copy, text, 0o600, |new| fs::rename(new, copy))
}

/// Refuses to write `file`, of `<base>/policy/`, in the home of another account.
pub(super) fn belongs_to_another(file: &Path) -> io::Result<()> {
    let base = file.ancestors().nth(2).map(fs::metadata);
    match base.is_some_and(|base| base.is_ok_and(|base| !ferro_platform::is_mine(&base))) {
        true => Err(io::Error::other("this home belongs to another account")),
        false => Ok(()),
    }
}

/// Makes a new file beside `file`, under a name that nothing has: neither another FERRO, nor what
/// an interruption left, nor a link.
pub(super) fn beside<T>(
    file: &Path,
    make: impl Fn(&Path) -> io::Result<T>,
) -> io::Result<(PathBuf, T)> {
    static LAST: AtomicU64 = AtomicU64::new(0);
    let name = file.file_name().unwrap_or_default().to_string_lossy();
    let mut tries = 0;
    loop {
        let number = LAST.fetch_add(1, Ordering::Relaxed);
        let new = file.with_file_name(format!(".{name}.{}-{number}.tmp", std::process::id()));
        match make(&new) {
            Err(error) if error.kind() == ErrorKind::AlreadyExists && tries < 100 => tries += 1,
            made => return Ok((new, made?)),
        }
    }
}

/// Writes `file` whole beside its place, with `mode`, or less if the umask says so, for
/// `take_place` to put it there in one step.
pub(super) fn put(
    file: &Path,
    text: &str,
    mode: u32,
    take_place: impl Fn(&Path) -> io::Result<()>,
) -> io::Result<()> {
    let (new, mut opened) = beside(file, |new| {
        let mut options = OpenOptions::new();
        options.write(true).create_new(true).mode(mode).open(new)
    })?;
    let put = opened
        .write_all(text.as_bytes())
        .and_then(|()| ferro_platform::flush_file(&opened))
        .and_then(|()| take_place(&new));
    if put.is_err() {
        let _ = fs::remove_file(&new);
    }
    put
}

/// All that hold here.
#[derive(Clone, PartialEq, Eq, Debug, Default)]
pub(crate) struct Policies {
    pub(super) machine: InForce,
    pub(super) followed: Carried,
    pub(super) environment: InForce,
}

impl Policies {
    pub(crate) fn read(paths: &Paths) -> Policies {
        let machine = paths.machine_policy.as_deref();
        Policies {
            machine: machine.map_or(InForce::Absent, |file| {
                InForce::of_machine(file, &paths.machine_policy_copy())
            }),
            followed: follow::read(paths),
            environment: InForce::of(&paths.policy_file()),
        }
    }

    /// Those whose rules are known. The one of the machine first, whoever is refused cannot
    /// change it, then the one of a company.
    pub(super) fn known(&self) -> impl Iterator<Item = &Policy> {
        [&self.machine, &self.followed.held, &self.environment]
            .into_iter()
            .filter_map(InForce::policy)
    }

    /// The first refusal, with whom to ask.
    pub(crate) fn first(&self, why: impl Fn(&Policy) -> Option<String>) -> Option<String> {
        self.known()
            .find_map(|policy| why(policy).map(|reason| policy.signed(&reason)))
    }
}

impl Ferro {
    /// The policies in force whose rules are known, that of the machine first.
    pub fn policies(&self) -> Vec<&Policy> {
        self.policies.known().collect()
    }

    /// What the policy of the machine comes to, and its file. `None` for a home that has none,
    /// such as the one where a formula is tried.
    pub fn machine_policy(&self) -> Option<(&Path, &InForce)> {
        let file = self.paths.machine_policy.as_deref()?;
        Some((file, &self.policies.machine))
    }

    /// The rules of the environment alone, if it has some that can be read.
    pub fn environment_policy(&self) -> Option<&Policy> {
        self.policies.environment.policy()
    }

    /// What to say, at each command, of a policy of the machine that holds although its file
    /// cannot be used.
    pub fn policy_warning(&self) -> Option<String> {
        let (file, in_force) = self.machine_policy()?;
        let InForce::Kept { policy, problem } = in_force else {
            return None;
        };
        Some(format!(
            "the policy of this machine, {}, cannot be used: {problem}. The last one that could be read holds in its place: ask the administrator of this machine{}",
            file.display(),
            policy
                .contact
                .as_ref()
                .map_or_else(String::new, |contact| format!(" ({contact})")),
        ))
    }

    /// Why nothing is known of what the policy of the machine allows, if it is so.
    pub(crate) fn machine_unusable(&self) -> Option<Error> {
        match self.machine_policy()? {
            (file, InForce::Unusable(problem)) => Some(Error::PolicyFile {
                origin: file.display().to_string(),
                problem: format!(
                    "{problem}. It holds for the whole machine, and none that could be read is kept here: ask the administrator of this machine"
                ),
            }),
            _ => None,
        }
    }

    /// The lists of two policies in force that allow nothing together.
    pub fn policies_apart(&self) -> Vec<String> {
        let known = self.policies();
        let mut told = Vec::new();
        for (at, one) in known.iter().enumerate() {
            for other in &known[at + 1..] {
                told.extend(between(one, other));
            }
        }
        told
    }
}

fn between(one: &Policy, other: &Policy) -> Vec<String> {
    let mut told = Vec::new();
    for (list, apart) in [
        (
            "registries.allow",
            apart(&one.registries.allow, &other.registries.allow, share),
        ),
        (
            "packages.allow",
            apart(&one.packages.allow, &other.packages.allow, share_packages),
        ),
    ] {
        if apart {
            told.push(format!(
                "`{list}` of {} and of {} have nothing in common: nothing passes both",
                one.named(),
                other.named()
            ));
        }
    }
    told
}

/// Whether two lists say something each, and nothing can be in both.
fn apart(one: &[String], other: &[String], share: impl Fn(&str, &str) -> bool) -> bool {
    let mut pairs = one.iter().flat_map(|a| other.iter().map(move |b| (a, b)));
    !one.is_empty() && !other.is_empty() && !pairs.any(|(a, b)| share(a, b))
}

/// Whether a name can be what both patterns say.
fn share(one: &str, other: &str) -> bool {
    match (one.strip_suffix('*'), other.strip_suffix('*')) {
        (Some(one), Some(other)) => one.starts_with(other) || other.starts_with(one),
        (Some(one), None) => other.starts_with(one),
        (None, Some(other)) => one.starts_with(other),
        (None, None) => one == other,
    }
}

/// The same for packages, whose registry can be said.
fn share_packages(one: &str, other: &str) -> bool {
    let registry = |pattern: &'_ str| pattern.split_once('/').map(|(from, _)| from.to_owned());
    let same = match (registry(one), registry(other)) {
        (Some(one), Some(other)) => share(&one, &other),
        _ => true,
    };
    let name = |pattern: &str| pattern.rfind('/').map_or(0, |at| at + 1);
    same && share(&one[name(one)..], &other[name(other)..])
}
