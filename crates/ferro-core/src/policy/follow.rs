//! The policy of a signed registry, followed by all the profiles of a home (`ferro policy
//! follow`): that of a company whose machines have no tool to place `/etc/ferro/policy.toml`.
//!
//! What is kept is one file, `<base>/policy/followed.json`: the rules, and what says whose they
//! are. It is replaced by `ferro policy follow` and by `ferro update`, and by nothing else: the
//! registry can go, change hands or expire, the rules stay. Whoever owns the file can remove
//! it, so that nothing is signed there and nothing is verified when it is read.

use std::collections::BTreeSet;
use std::fs::{self, File};
use std::io::{ErrorKind, Read};
use std::path::Path;

use ferro_config::Paths;
use ferro_model::{PackageName, Tap, TapKind, format_date, parse_date};
use ferro_registry::{RESERVED, Seen, TrustError, Verified, carried, manifest};
use serde::{Deserialize, Serialize};

use super::machine::{InForce, belongs_to_another, is_absent, put};
use super::{Policy, PolicyCheck};
use crate::taps::{TapUpdate, classify, key_set};
use crate::{Error, Ferro};

/// The form of the file.
const SCHEMA: u32 = 1;

/// The longest file that is read: the longest policy, each of its lines written with one more
/// character, and what is said of it.
const MOST: u64 = 3 * 1024 * 1024;

/// After that many days without a look at the registry, it is said.
const DAYS_WITHOUT_A_LOOK: i64 = 7;

/// The policy that is followed: which registry signed it, and when.
#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize)]
pub struct Followed {
    schema: u32,
    /// The name the registry had where it was followed.
    pub name: String,
    /// The address, or the directory, it is read from.
    pub source: String,
    /// The keys it must be signed with, rotations included.
    pub keys: String,
    /// Those that rotations replaced since it is followed: what they signed before is older.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    former: Vec<String>,
    /// The last rotation that led to `keys` (0: none that is known).
    #[serde(default, skip_serializing_if = "none_is_known")]
    rotation: u64,
    /// The version of the registry that these rules are of.
    pub version: u64,
    pub signed_at: String,
    pub expires: String,
    /// When the registry was last seen to say the same.
    pub looked_at: i64,
    #[serde(rename = "policy")]
    text: String,
}

fn none_is_known(rotation: &u64) -> bool {
    *rotation == 0
}

/// What `ferro policy follow` would put in force, shown before it is.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Following {
    pub followed: Followed,
    pub policy: Policy,
    /// The one it takes the place of, whichever registry it is of.
    pub before: Option<Followed>,
    /// The rules that change, when the one before can be read.
    pub changes: RuleChanges,
    /// What is here and breaks it.
    pub check: PolicyCheck,
    /// It refuses the registry it comes from.
    pub refuses_itself: bool,
}

/// The rules that one policy has and not another, each as `versions.deny: node@21`.
#[derive(Clone, PartialEq, Eq, Debug, Default, Serialize)]
pub struct RuleChanges {
    pub added: Vec<String>,
    pub removed: Vec<String>,
}

/// How the look of `ferro update` at the policy that is followed went.
#[derive(Clone, PartialEq, Eq, Debug, Serialize)]
pub struct PolicyUpdate {
    /// The name the registry had where it was followed. `None`: its file does not say it.
    pub name: Option<String>,
    /// The version in force after it. `None`: what is here cannot be used.
    pub version: Option<u64>,
    pub signed_at: Option<String>,
    pub expires: Option<String>,
    /// Why the registry gives no newer one: the one that was here stays.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    pub changes: RuleChanges,
}

impl PolicyUpdate {
    /// What failed, in a few words, if it did.
    pub fn failure(&self) -> Option<String> {
        self.error.as_ref()?;
        Some(match (&self.name, self.version) {
            (Some(name), Some(_)) => {
                format!("the policy of {name} could not be renewed (the one that is here stays)")
            }
            _ => "the policy that is followed cannot be used (`ferro policy show` says why)"
                .to_owned(),
        })
    }
}

/// What the file comes to.
#[derive(Clone, PartialEq, Eq, Debug, Default)]
pub(crate) struct Carried {
    /// Which registry it is of, when the file says it.
    pub(super) of: Option<Followed>,
    pub(super) held: InForce,
}

impl Carried {
    pub(super) fn read(file: &Path) -> Carried {
        if is_none(file) {
            return Carried::default();
        }
        match Followed::read(file) {
            Ok(followed) => Carried {
                held: match followed.policy() {
                    Ok(policy) => InForce::Read(policy),
                    Err(problem) => InForce::Unusable(problem),
                },
                of: Some(followed),
            },
            Err(problem) => Carried {
                of: None,
                held: InForce::Unusable(problem),
            },
        }
    }
}

impl Followed {
    /// Reads the file, and refuses one that FERRO did not write.
    fn read(file: &Path) -> Result<Followed, String> {
        let unreadable = |e: std::io::Error| format!("it cannot be read ({e})");
        // One that never ends would stop every command.
        if !fs::metadata(file).map_err(unreadable)?.is_file() {
            return Err("it cannot be read (it is not a file)".to_owned());
        }
        let mut text = String::new();
        let opened = File::open(file).map_err(unreadable)?;
        let read = opened.take(MOST + 1).read_to_string(&mut text);
        if read.map_err(unreadable)? as u64 > MOST {
            return Err("it is too long for a policy".to_owned());
        }
        /// What says how the rest is to be read.
        #[derive(Deserialize)]
        struct First {
            schema: u32,
        }
        let damaged = |e: serde_json::Error| {
            let problem = ferro_security::printable(&e.to_string(), 300);
            format!("it is not as FERRO wrote it ({problem})")
        };
        let first: First = serde_json::from_str(&text).map_err(damaged)?;
        if first.schema != SCHEMA {
            return Err("it was written by a newer FERRO (`ferro self update`)".to_owned());
        }
        let read: Followed = serde_json::from_str(&text).map_err(damaged)?;
        match read.is_plain() && key_set(&read.keys).is_ok() {
            true => Ok(read),
            false => Err("it is not as FERRO wrote it".to_owned()),
        }
    }

    /// Whether it can be shown as it is, and its name can be that of a directory.
    fn is_plain(&self) -> bool {
        let named = PackageName::new(&self.name).is_ok() && !RESERVED.contains(&&*self.name);
        let mut dates = [&self.signed_at, &self.expires].into_iter();
        named
            && dates.all(|date| parse_date(date).map(format_date).as_ref() == Some(date))
            && ferro_security::printable(&self.source, 4_000) == self.source
    }

    /// What `verified` says of the registry `name`, with the policy that it carries: read
    /// again, so that what is kept is what was signed.
    fn of(
        name: &str,
        source: &str,
        directory: &Path,
        verified: &Verified,
        looked_at: i64,
    ) -> Result<(Followed, Policy), String> {
        let text = carried::signed_text(directory, verified)?
            .ok_or_else(|| format!("it carries no policy ({})", carried::PLACE))?;
        let followed = Followed {
            schema: SCHEMA,
            name: name.to_owned(),
            source: source.to_owned(),
            keys: verified.trusted.clone(),
            former: Vec::new(),
            rotation: verified.rotation,
            version: verified.version,
            signed_at: verified.signed_at.clone(),
            expires: verified.expires.clone(),
            looked_at,
            text,
        };
        if !followed.is_plain() {
            return Err("its address, or a date of its manifest, cannot be shown".to_owned());
        }
        let policy = followed.policy()?;
        Ok((followed, policy))
    }

    fn policy(&self) -> Result<Policy, String> {
        match Policy::parse(&self.text, &self.name) {
            Ok(policy) => Ok(Policy {
                carried: true,
                ..policy
            }),
            Err(Error::PolicyFile { problem, .. }) => Err(problem),
            Err(error) => Err(error.to_string()),
        }
    }

    /// What was seen of its registry, `version` being the oldest one that is taken.
    fn seen(&self, version: u64) -> Seen {
        Seen {
            version,
            rotation: self.rotation,
            ..Seen::default()
        }
    }

    /// Whether the registry has expired: nothing newer was signed since, or was seen here.
    pub fn has_expired(&self) -> bool {
        parse_date(&self.expires).is_none_or(|day| ferro_db::now() >= day)
    }

    /// Whether it is long since anybody looked, or nobody can tell: a clock put back.
    fn is_forgotten(&self) -> bool {
        let days = ferro_db::now().saturating_sub(self.looked_at) / 86_400;
        !(-1..DAYS_WITHOUT_A_LOOK).contains(&days)
    }

    /// Whether it is of the same registry, signed by the same keys.
    fn is_of(&self, other: &Followed) -> bool {
        (&self.name, &self.source, &self.keys) == (&other.name, &other.source, &other.keys)
    }

    /// Notes that it comes after `before`, whose keys and then `retired` were replaced by its own.
    fn comes_after(&mut self, before: &Followed, retired: &[String]) {
        for keys in before.former.iter().chain(retired) {
            if *keys != self.keys && !self.former.contains(keys) {
                self.former.push(keys.clone());
            }
        }
    }

    /// Whether it is an older version of what `here` says: signed by its keys, or by some that
    /// rotations put before or after them.
    fn is_older_than(&self, here: &Followed) -> bool {
        self.version < here.version
            && (self.keys == here.keys
                || here.former.contains(&self.keys)
                || self.former.contains(&here.keys))
    }
}

impl RuleChanges {
    pub fn between(before: Option<&Policy>, after: &Policy) -> RuleChanges {
        let default = Policy::default();
        let (before, after) = (rules(before.unwrap_or(&default)), rules(after));
        RuleChanges {
            added: after.difference(&before).cloned().collect(),
            removed: before.difference(&after).cloned().collect(),
        }
    }

    pub fn is_empty(&self) -> bool {
        self.added.is_empty() && self.removed.is_empty()
    }
}

/// Each rule of a policy, on a line.
fn rules(policy: &Policy) -> BTreeSet<String> {
    let mut rules = BTreeSet::new();
    let mut add = |rule: String| rules.insert(ferro_security::printable(&rule, 300));
    for (section, value) in toml::Table::try_from(policy).unwrap_or_default() {
        let toml::Value::Table(section_rules) = value else {
            add(format!("{section} = {value}"));
            continue;
        };
        for (rule, value) in section_rules {
            match value {
                toml::Value::Array(list) => {
                    for one in list {
                        let one = one.as_str().map_or_else(|| one.to_string(), str::to_owned);
                        add(format!("{section}.{rule}: {one}"));
                    }
                }
                value => {
                    add(format!("{section}.{rule} = {value}"));
                }
            }
        }
    }
    rules
}

/// The lock of the policy that is followed: each profile has a lock of its own, and this file
/// is for all of them. It is held for a moment, never while the network is waited for.
fn hold(file: &Path) -> Result<File, Error> {
    let path = file.with_file_name("lock");
    let io = |source| Error::Io {
        action: "lock",
        path: path.display().to_string(),
        source,
    };
    // What another account (`sudo ferro`) would leave here, its owner could not replace.
    belongs_to_another(file).map_err(io)?;
    if let Some(directory) = path.parent() {
        ferro_config::create_private(directory).map_err(io)?;
    }
    let lock = ferro_platform::open_lock(&path).map_err(io)?;
    for _ in 0..100 {
        match lock.try_lock() {
            Ok(()) => return Ok(lock),
            Err(fs::TryLockError::WouldBlock) => {
                std::thread::sleep(std::time::Duration::from_millis(50));
            }
            Err(fs::TryLockError::Error(source)) => return Err(io(source)),
        }
    }
    Err(Error::Busy)
}

/// Whether no policy is followed. A file where its directory would be holds none, as when that
/// directory is deleted.
fn is_none(file: &Path) -> bool {
    is_absent(file) || file.parent().is_some_and(Path::is_file)
}

/// Where it is written before it takes the place of the other: always the same, since only one
/// FERRO writes at a time, so that an interruption leaves one at most.
/// Removes what an interruption left beside the file, whose lock is held.
fn remove_unfinished(file: &Path) {
    let beside = file
        .parent()
        .and_then(|directory| fs::read_dir(directory).ok());
    for entry in beside.into_iter().flatten().flatten() {
        let name = entry.file_name();
        let name = name.to_string_lossy();
        // The first is that of a FERRO of before.
        if name == ".followed.tmp"
            || (name.starts_with(".followed.json.") && name.ends_with(".tmp"))
        {
            let _ = fs::remove_file(entry.path()).or_else(|_| fs::remove_dir(entry.path()));
        }
    }
}

/// For all to read, as the database says the same: whoever else uses this home is asked by the
/// policy too.
fn write(file: &Path, followed: &Followed) -> Result<(), Error> {
    let written = serde_json::to_string_pretty(followed).map_err(std::io::Error::other);
    let written = written.and_then(|text| put(file, &text, 0o644, |new| take_place(new, file)));
    let written = written.and_then(|()| ferro_platform::flush_alone(file.parent()));
    written.map_err(|source| Error::Io {
        action: "write",
        path: file.display().to_string(),
        source,
    })?;
    remove_unfinished(file);
    Ok(())
}

/// Puts a whole file where the policy is. An empty directory there, which is not of FERRO, trades
/// places with it: at no moment is there nothing, which would be no policy.
fn take_place(new: &Path, file: &Path) -> std::io::Result<()> {
    if !super::is_directory(file) {
        return fs::rename(new, file);
    }
    let stays = |_| std::io::Error::other(super::A_DIRECTORY);
    if fs::read_dir(file)?.next().is_some() {
        return Err(stays(ErrorKind::DirectoryNotEmpty.into()));
    }
    // Where a disk cannot, it stays.
    ferro_platform::exchange(new, file).map_err(stays)?;
    // Something was put in it since.
    if let Err(error) = fs::remove_dir(new) {
        ferro_platform::exchange(new, file)?;
        return Err(stays(error));
    }
    Ok(())
}

/// Makes room where FERRO writes: a directory there is not its own. An empty one goes, and what
/// is in another is left to whoever put it there.
fn no_directory(file: &Path) -> Result<(), Error> {
    if !super::is_directory(file) {
        return Ok(());
    }
    fs::remove_dir(file).map_err(|_| super::a_directory(file))
}

fn unusable(origin: String, problem: impl Into<String>) -> Error {
    Error::PolicyFile {
        origin,
        problem: problem.into(),
    }
}

impl Ferro {
    /// The policy that is followed: which registry it is of, when its file says it, and what it
    /// comes to.
    pub fn followed_policy(&self) -> (Option<&Followed>, &InForce) {
        let followed = &self.policies.followed;
        (followed.of.as_ref(), &followed.held)
    }

    /// Why nobody knows what it allows, if it is so.
    pub(crate) fn followed_unusable(&self) -> Option<Error> {
        let (of, held) = self.followed_policy();
        let InForce::Unusable(problem) = held else {
            return None;
        };
        let file = self.paths.followed_policy()?;
        let name = of.map(|followed| &*followed.name);
        let blocked =
            super::is_directory(&file) && fs::read_dir(&file).is_ok_and(|mut d| d.next().is_some());
        let way_out = match self.can_be_followed_here(name) {
            _ if belongs_to_another(&file).is_err() => {
                "Only the owner of this home can put it right: `ferro policy follow`, or `ferro policy unfollow`".to_owned()
            }
            true => format!(
                "`ferro policy follow {}` puts it right, `ferro policy unfollow` removes it",
                name.unwrap_or("<registry>")
            ),
            // Nor can a registry be added while nobody knows what is allowed.
            false => "The registry it is of is not in this profile: `ferro policy unfollow` removes it, then `ferro tap add` and `ferro policy follow` put it back".to_owned(),
        };
        let way_out = match blocked {
            true => format!("Move away what is there first. {way_out}"),
            false => way_out,
        };
        Some(unusable(
            file.display().to_string(),
            format!("{problem}. {way_out}"),
        ))
    }

    /// Whether this profile has the registry `name`, or any when it is not known, signed and
    /// with a policy.
    fn can_be_followed_here(&self, name: Option<&str>) -> bool {
        let taps = self.db.taps().unwrap_or_default();
        taps.iter().any(|tap| {
            let place = self.paths.registries().join(&tap.name);
            tap.key.is_some()
                && name.is_none_or(|name| name == tap.name)
                && place.join(carried::PLACE).exists()
        })
    }

    /// What to say, when something is installed, of a policy that is followed and that nobody
    /// has renewed, or looked at, for long. It holds all the same.
    pub fn followed_notice(&self) -> Option<String> {
        let (Some(followed), InForce::Read(policy)) = self.followed_policy() else {
            return None;
        };
        let named = policy.named();
        if followed.has_expired() {
            return Some(policy.signed(&format!(
                "{named} is that of a registry that expired on {}, and still holds: `ferro update` takes a newer one, once it is signed again",
                followed.expires
            )));
        }
        followed.is_forgotten().then(|| {
            format!(
                "{named} was last looked at on {}, and still holds: `ferro update` looks for a newer one",
                format_date(followed.looked_at)
            )
        })
    }

    /// The policy that the registry `name`, signed and added here, carries: what would be in
    /// force, and what it would change. The registry is taken as it is here.
    pub fn policy_to_follow(&self, name: &str) -> Result<Following, Error> {
        let tap = self.signed_tap(name)?;
        let directory = self.paths.registries().join(name);
        let verified = self.check(&tap)?;
        let looked_at = match tap.kind {
            TapKind::Local => ferro_db::now(),
            _ => tap.updated_at,
        };
        let taken = Followed::of(name, &tap.source, &directory, &verified, looked_at);
        let (mut followed, policy) =
            taken.map_err(|problem| unusable(format!("of {name}"), problem))?;
        let (before, held) = self.followed_policy();
        // Its rotations may lead from the keys that were accepted to its own.
        if let Some(here) = before
            && let Ok(keys) = key_set(&here.keys)
            && let seen = here.seen(0)
            && let Ok(after) = manifest::verify_with(&directory, &keys, &seen, ferro_db::now())
            && after.trusted == followed.keys
        {
            followed.comes_after(here, &after.retired);
        }
        // Other keys start from their own version: whoever stole one could have signed the
        // highest there is.
        if let Some(here) = before
            && followed.is_older_than(here)
        {
            let (is, was) = (followed.version, here.version);
            let problem = match here.source == followed.source {
                true => format!(
                    "version {was} is followed, and the registry is here in version {is}: `ferro update` refreshes it. To go back to an older one, `ferro policy unfollow` first"
                ),
                false => format!(
                    "it is in version {is}, and the same keys signed version {was} of the one that is followed, of {} ({}): it could be an older copy of it. If it is another registry, `ferro policy unfollow` first, then follow this one",
                    here.name, here.source
                ),
            };
            return Err(unusable(format!("of {name}"), problem));
        }
        Ok(Following {
            changes: RuleChanges::between(held.policy(), &policy),
            check: self.policy_check(Some(&policy))?,
            refuses_itself: policy.registries.refusal(name).is_some(),
            before: before.cloned(),
            followed,
            policy,
        })
    }

    fn signed_tap(&self, name: &str) -> Result<Tap, Error> {
        // What FERRO publishes itself tells nobody what to install.
        if RESERVED.contains(&name) {
            return Err(unusable(
                format!("of {name}"),
                "only a registry added with `ferro tap add` and its key is followed",
            ));
        }
        let tap = self.db.tap(name)?;
        let tap = tap.ok_or_else(|| Error::UnknownTap(name.to_owned()))?;
        match tap.key {
            Some(_) => Ok(tap),
            None => Err(Error::TapNotSigned(name.to_owned())),
        }
    }

    /// Puts in force the policy that was `shown`, for all the profiles, unless something
    /// changed since.
    pub fn policy_follow(&mut self, shown: &Following) -> Result<(), Error> {
        self.lock()?;
        let name = &shown.followed.name;
        let of = || format!("of {name}");
        let changed = || unusable(of(), "it changed since it was shown: do it again");
        let file = self.paths.followed_policy().ok_or_else(changed)?;
        let _lock = hold(&file)?;
        self.policies.followed = Carried::read(&file);
        let now = self.policy_to_follow(name)?;
        let before = |following: &Following| {
            let before = following.before.as_ref();
            before.map(|b| (b.name.clone(), b.keys.clone(), b.version, b.text.clone()))
        };
        if !now.followed.is_of(&shown.followed)
            || now.followed.version != shown.followed.version
            || now.followed.text != shown.followed.text
            || before(&now) != before(shown)
        {
            return Err(changed());
        }
        let mut followed = now.followed;
        // Another profile may have looked since this one did.
        if let Some(here) = &now.before
            && here.is_of(&followed)
            && here.version == followed.version
        {
            followed.looked_at = followed.looked_at.max(here.looked_at);
        }
        write(&file, &followed)?;
        let detail = format!("{name}, version {}", followed.version);
        self.policy_changed("policy-follow", Some(&detail));
        self.policy_again();
        Ok(())
    }

    /// Follows no policy any more. Returns whether one was followed, usable or not.
    pub fn policy_unfollow(&mut self) -> Result<bool, Error> {
        self.lock()?;
        let Some(file) = self.paths.followed_policy().filter(|file| !is_none(file)) else {
            return Ok(false);
        };
        let _lock = hold(&file)?;
        let name = Carried::read(&file).of.map(|followed| followed.name);
        let io = |source| Error::Io {
            action: "remove",
            path: file.display().to_string(),
            source,
        };
        match fs::remove_file(&file) {
            Ok(()) => {}
            _ if super::is_directory(&file) => no_directory(&file)?,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(false),
            Err(error) => return Err(io(error)),
        }
        remove_unfinished(&file);
        ferro_platform::flush_alone(file.parent()).map_err(io)?;
        self.policy_changed("policy-unfollow", name.as_deref());
        self.policy_again();
        Ok(true)
    }

    /// Whether `name` is that of the registry whose policy is followed.
    pub(crate) fn follows(&self, name: &str) -> bool {
        let (of, _) = self.followed_policy();
        of.is_some_and(|followed| followed.name == name)
    }

    /// Whether a policy is followed, and its file does not say of which registry.
    pub(crate) fn follows_nobody_knows_what(&self) -> bool {
        matches!(self.followed_policy(), (None, InForce::Unusable(_)))
    }

    /// Whether `tap` is that registry, under any name.
    pub(crate) fn follows_what_is_at(&self, tap: &Tap) -> bool {
        let (of, _) = self.followed_policy();
        of.is_some_and(|followed| followed.source == tap.source)
    }

    /// Looks at the registry whose policy is followed, once those of this profile were
    /// refreshed: `taps`, with how it went in `report`, `silent` being those that did not answer.
    /// All that can go wrong leaves the policy that is here in force.
    pub(crate) fn update_followed(
        &mut self,
        taps: &[Tap],
        silent: &BTreeSet<String>,
        report: &mut Vec<TapUpdate>,
    ) {
        let Some(file) = self.paths.followed_policy() else {
            return;
        };
        let read = Carried::read(&file);
        let Some(here) = read.of else {
            // Which registry it was of, nobody knows.
            if let Some(unusable) = self.followed_unusable() {
                report.push(TapUpdate {
                    kind: TapKind::Local,
                    policy: Some(PolicyUpdate {
                        name: None,
                        version: None,
                        signed_at: None,
                        expires: None,
                        error: Some(ferro_security::printable(&unusable.to_string(), 2_000)),
                        changes: RuleChanges::default(),
                    }),
                    ..TapUpdate::named("policy/followed.json".to_owned())
                });
            }
            return;
        };
        // Those of this profile at the same address, each with a key and a version of its own.
        let same = |update: &TapUpdate| {
            let mut taps = taps.iter();
            taps.any(|tap| tap.name == update.name && tap.source == here.source)
        };
        let refreshed = |update: &TapUpdate| same(update) && update.error.is_none();
        let first = report.iter().position(same);
        let good = report.iter().position(refreshed);
        let is_silent = |update: &TapUpdate| silent.contains(&update.name);
        let looked = match (good, first) {
            (Some(good), _) => {
                let directory = self.paths.registries().join(&report[good].name);
                self.renew(&file, &here, &directory)
            }
            // Asked for once: it would not answer more now.
            (None, Some(first)) if report.iter().filter(|update| same(update)).all(is_silent) => {
                Err(report[first].error.clone().unwrap_or_default())
            }
            // What this profile refuses, the keys that are kept here may accept.
            _ => self.fetch_and_renew(&file, &here),
        };
        let at = good.or(first);
        let mut update = match looked {
            Ok(Some(now)) => {
                let before = read.held.policy();
                let after = now.policy().unwrap_or_default();
                PolicyUpdate {
                    changes: RuleChanges::between(before, &after),
                    name: Some(now.name),
                    version: Some(now.version),
                    signed_at: Some(now.signed_at),
                    expires: Some(now.expires),
                    error: None,
                }
            }
            // No policy is followed any more, or that of another registry is.
            Ok(None) => return,
            Err(problem) => PolicyUpdate {
                name: Some(here.name.clone()),
                version: Some(here.version),
                signed_at: Some(here.signed_at.clone()),
                expires: Some(here.expires.clone()),
                error: Some(ferro_security::printable(&problem, 2_000)),
                changes: RuleChanges::default(),
            },
        };
        self.policy_again();
        // It could not be put right.
        if let Some(unusable) = self.followed_unusable() {
            let unusable = ferro_security::printable(&unusable.to_string(), 2_000);
            let problem = update.error.take();
            (update.version, update.signed_at, update.expires) = (None, None, None);
            update.error = Some(problem.map_or(unusable.clone(), |p| format!("{p}; {unusable}")));
        }
        match at {
            Some(at) => report[at].policy = Some(update),
            None => report.push(TapUpdate {
                kind: kind_of(&here.source),
                policy: Some(update),
                ..TapUpdate::named(here.name)
            }),
        }
    }

    /// The registry is not one of this profile, or it has another address here: it is fetched
    /// for its policy alone, and nothing else of it is kept.
    fn fetch_and_renew(&self, file: &Path, here: &Followed) -> Result<Option<Followed>, String> {
        let kind = kind_of(&here.source);
        if kind == TapKind::Local {
            return self.renew(file, here, Path::new(&here.source));
        }
        // Nothing but an address that can be added is asked for.
        classify(&here.source).map_err(|e| e.to_string())?;
        let fetched = self.fetch(&here.name, kind, &here.source);
        let fetched = fetched.map_err(|e| e.to_string())?;
        let renewed = self.renew(file, here, &fetched);
        let _ = fs::remove_dir_all(&fetched);
        renewed
    }

    /// Takes the policy of the registry in `directory`, if it is one that can be: signed by the
    /// keys kept here, no older than the one here, and readable. `here`: as it was before the
    /// network was waited for. `None`: it is not followed any more.
    fn renew(
        &self,
        file: &Path,
        here: &Followed,
        directory: &Path,
    ) -> Result<Option<Followed>, String> {
        let _lock = hold(file).map_err(|e| e.to_string())?;
        // Another profile may have taken a newer one, or followed another registry.
        let now = Carried::read(file).of;
        let Some(now) = now.filter(|now| (&now.name, &now.source) == (&here.name, &here.source))
        else {
            return Ok(None);
        };
        let keys = key_set(&now.keys).map_err(|e| e.to_string())?;
        let today = ferro_db::now();
        let seen = now.seen(now.version);
        let verified = match manifest::verify_with(directory, &keys, &seen, today) {
            Ok(verified) => verified,
            Err(TrustError::Rollback { .. }) if now.version > here.version => {
                return Ok(Some(now));
            }
            Err(error @ (TrustError::Signature(_) | TrustError::NotEnoughSignatures { .. })) => {
                return Err(format!(
                    "{error}. If its keys changed, and you know the new ones, `ferro tap add --key` and `ferro policy follow {}` take them",
                    now.name
                ));
            }
            Err(error) => return Err(error.to_string()),
        };
        let taken = Followed::of(&now.name, &now.source, directory, &verified, today);
        let (mut new, _) = taken.map_err(|problem| {
            format!(
                "that of version {} is not taken: {problem}",
                verified.version
            )
        })?;
        new.comes_after(&now, &verified.retired);
        write(file, &new).map_err(|e| e.to_string())?;
        Ok(Some(new))
    }
}

/// How a source that was recorded is read.
fn kind_of(source: &str) -> TapKind {
    match source.contains("://") {
        true => classify(source).map_or(TapKind::Git, |(kind, _)| kind),
        false => TapKind::Local,
    }
}

/// Checks the policy that the registry in `directory` carries, before it is signed by the keys
/// of the registry or by those of `delegation`: everybody who follows it would refuse one that
/// cannot be used.
pub(crate) fn check_carried(directory: &Path, delegation: Option<&str>) -> Result<(), Error> {
    let signs = carried::delegation(directory);
    // What the keys of the registry sign is not the matter of a delegation.
    match delegation.is_some() && signs.as_deref() != delegation {
        true => Ok(()),
        false => can_be_followed(directory, signs.as_deref()),
    }
}

/// The same, before `packages` are delegated under `name`, by the keys of the registry or by
/// those of the delegation `parent`.
pub(crate) fn check_delegated(
    directory: &Path,
    name: &str,
    packages: &[String],
    parent: Option<&str>,
) -> Result<(), Error> {
    let before = carried::delegation(directory).filter(|signs| signs != name);
    let signs = match carried::is_in(packages) {
        true => Some(name),
        false => before.as_deref(),
    };
    match parent.is_some() && signs.is_none() {
        true => Ok(()),
        false => can_be_followed(directory, signs),
    }
}

fn can_be_followed(directory: &Path, signs: Option<&str>) -> Result<(), Error> {
    let origin = || directory.join(carried::PLACE).display().to_string();
    match carried_problem(directory, signs) {
        Some(problem) => Err(unusable(origin(), problem)),
        None => Ok(()),
    }
}

/// Why nobody could follow the policy that the registry in `directory` carries, if it carries
/// one. `signs`: the delegation that signs it, if one does.
pub(crate) fn carried_problem(directory: &Path, signs: Option<&str>) -> Option<String> {
    let text = match carried::text_of(directory) {
        Ok(text) => text?,
        Err(problem) => return Some(problem),
    };
    if let Some(name) = signs {
        return Some(carried::not_by(name));
    }
    match Policy::parse(&text, carried::PLACE) {
        Ok(_) => None,
        Err(Error::PolicyFile { problem, .. }) => Some(problem),
        Err(error) => Some(error.to_string()),
    }
}

/// The one of `paths`, where it is looked for.
pub(super) fn read(paths: &Paths) -> Carried {
    let file = paths.followed_policy();
    file.map_or_else(Carried::default, |file| Carried::read(&file))
}
