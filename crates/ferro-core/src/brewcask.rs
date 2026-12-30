//! The casks of Homebrew: applications, fonts and commands published by their vendors.
//!
//! As for the packages, nothing is kept in FERRO's database: a cask is installed when
//! its directory in the `Caskroom` says so, whoever installed it.

use std::collections::{BTreeMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use ferro_brew::cask::{self, CaskEntry, CaskSystem, Greedy};
use ferro_brew::caskroom::{self, Context, Done, Order, Places, Runner};
use ferro_brew::elsewhere::TapFile;
use ferro_brew::plan::{Mode, Plan};
use ferro_brew::survey::{self, Cask};
use ferro_brew::{BrewError, CaskLookup, Consent, Hit, Index, Prefix, leaving, pour};
use ferro_cache::ArtifactCache;
use ferro_downloader::{Answer, Ask};
use ferro_installer::{Progress, Step};
use ferro_model::{Arch, Os, Retirement, TransactionStatus};
use ferro_security::Sha256Hex;

use crate::brew::{Place, home, made_on, today};
use crate::brewaccess::{NO_CATALOG, unusable};
use crate::brewback::{Before, Undoes};
use crate::brewkept::{has_now, put_back};
use crate::graph::Kind;
use crate::othertap::{cask_of_homebrew, full_name};
use crate::{Error, Ferro, health};
use ferro_brew::settings::{Settings, shell_words};

/// What the user accepts, and wants, for casks.
#[derive(Clone, Debug, Default)]
pub struct CaskOptions {
    /// `sudo` may ask for their password.
    pub administrator: bool,
    /// The programs of the vendor may be run.
    pub vendor_programs: bool,
    /// Take over an application that is there already, when it is the same.
    pub adopt: bool,
    /// Put aside one that is there already, that nobody installed here.
    pub replace: bool,
    /// Also those that update themselves, or have no version.
    pub greedy: Greedy,
    /// Something needs them, and they go with it: nobody asks for them by name.
    pub needed: bool,
    /// Refuse those whose vendor gives no digest to check them by.
    pub require_digest: bool,
    /// Homebrew was told never to ask for the administrator (`HOMEBREW_NO_SUDO`).
    pub no_sudo: bool,
    /// An upgrade does not close the applications that are open.
    pub leave_open: bool,
    /// The commands of an application are not linked in the prefix.
    pub no_commands: bool,
    /// What the applications made for the user goes with them, as their vendor says.
    pub zap: bool,
    /// Those that are pinned go too.
    pub unpin: bool,
    /// They are, whatever `HOMEBREW_CASK_OPTS` says.
    pub commands: bool,
    /// Directories to use (`appdir`, `fontdir`).
    pub places: Vec<(String, String)>,
    /// What the user accepted, by application, when they were asked about it: any other
    /// command is refused, even if it came to be needed since.
    pub accepted: Option<Vec<(String, Consent)>>,
}

impl CaskOptions {
    /// An installed cask as its removal sees it.
    fn free(&self, cask: &Cask) -> Cask {
        Cask {
            pinned: cask.pinned.clone().filter(|_| !self.unpin),
            ..cask.clone()
        }
    }

    /// Refuses what an application runs, when that was not accepted.
    fn accepts(&self, name: &str, consent: Option<Consent>) -> Result<(), BrewError> {
        let Some(consent) = consent else {
            return Ok(());
        };
        // What is not needed is left to type when nobody accepts it.
        let asks = consent.runs().iter().any(|run| run.starts_with("sudo "));
        if self.no_sudo && asks && (consent.needed || self.administrator) {
            return Err(BrewError::Unavailable {
                name: name.to_owned(),
                reason: "it needs the administrator, and `HOMEBREW_NO_SUDO` says never to ask"
                    .to_owned(),
            });
        }
        if !self.administrator && consent.needed {
            return Err(consent.refusal());
        }
        let Some(accepted) = &self.accepted else {
            return Ok(());
        };
        let own = accepted.iter().filter(|(of, _)| of == name);
        match consent.beyond(own.map(|(_, consent)| consent)) {
            None => Ok(()),
            Some(new) => Err(BrewError::Refused(format!(
                "{name} stays as it is: it would run something else than what was accepted \
                 ({new}). Type the command again to be asked"
            ))),
        }
    }
}

/// A cask to install or upgrade.
#[derive(Clone, PartialEq, Debug)]
pub struct CaskStep {
    /// In the language of the user.
    pub cask: CaskEntry,
    pub replaces: Option<String>,
    /// The name it is installed under, when Homebrew gave it another one since.
    pub former: Option<String>,
    pub on_request: bool,
    /// The version of Homebrew that made the catalog it is from, when that is not the one
    /// there is now, but an older one: it was kept for the version that is installed.
    pub kept: Option<String>,
    /// Its file, when it is of another tap than Homebrew's own.
    pub file: Option<TapFile>,
    /// What it runs that the user has to accept first, if anything.
    pub consent: Option<Consent>,
}

/// What installing or upgrading casks comes to.
#[derive(Clone, PartialEq, Debug, Default)]
pub struct CaskPlan {
    /// The packages they need, first.
    pub packages: Plan,
    pub steps: Vec<CaskStep>,
    /// Asked for, and there already.
    pub already: Vec<(String, String)>,
    /// Those of them that will get nothing newer: a warning says why.
    pub over: Vec<String>,
    pub warnings: Vec<String>,
}

/// Why the cask `of` is refused, when it can be because of something it needs.
fn because_of(error: Error, of: &str) -> Error {
    let Error::Homebrew(error) = error else {
        return error;
    };
    match *error {
        BrewError::Unavailable { name, reason } | BrewError::Dependency { name, reason, .. }
            if name != of =>
        {
            let of = of.to_owned();
            BrewError::Dependency { name, of, reason }.into()
        }
        error => error.into(),
    }
}

impl CaskPlan {
    pub fn is_empty(&self) -> bool {
        self.steps.is_empty()
    }
}

/// A cask that has a newer version.
#[derive(Clone, PartialEq, Eq, Debug, serde::Serialize)]
pub struct CaskOutdated {
    pub name: String,
    pub installed: String,
    pub available: String,
    pub pinned: bool,
}

/// A cask put in place.
#[derive(Clone, PartialEq, Eq, Debug, serde::Serialize)]
pub struct CaskDone {
    pub name: String,
    pub version: String,
    pub replaces: Option<String>,
    pub notes: Vec<String>,
    /// The commands left to type, as the administrator.
    pub remaining: Vec<String>,
    pub caveats: Option<String>,
    /// What it took of its vendor's programs, and of the administrator: what is left to type
    /// is among them.
    pub runs: Vec<String>,
}

/// What is known about a cask.
#[derive(Clone, PartialEq, Debug)]
pub struct CaskInfo {
    pub cask: CaskEntry,
    pub installed: Option<Cask>,
    /// The version the installed one brought itself to since, when it did.
    pub moved_to: Option<String>,
    /// Why it cannot be installed here.
    pub refusal: Option<String>,
    /// Why it is on its way out, if it is, and the day of the catalog that says it.
    pub retired: Option<(Retirement, String)>,
    /// The one of this name that is installed comes from another source: it is another
    /// application, of which the catalog says nothing.
    pub elsewhere: bool,
    /// Where the one that is described comes from (`acme/tools`, or `file`), when it is the
    /// one that is installed and not one of Homebrew's catalog.
    pub from: Option<String>,
    /// The catalog has another one of the same name.
    pub namesake: bool,
    /// See [`BrewInfo::kept`](crate::BrewInfo::kept).
    pub kept: Option<String>,
}

/// An installed application to put back at its version.
struct Again {
    here: Cask,
    entry: CaskEntry,
    /// See [`CaskStep::kept`].
    kept: Option<String>,
    /// Where its description is from.
    said: String,
}

/// Where casks are installed, and for whom.
pub(crate) struct Ground {
    prefix: Prefix,
    places: Places,
    home: PathBuf,
    user: String,
    linux: bool,
    host: Option<String>,
    options: CaskOptions,
    runner: Arc<dyn Runner + Send + Sync>,
}

impl Ground {
    /// The languages to take an application in, best first.
    fn spoken(&self, here: Option<&Cask>) -> Vec<String> {
        match here {
            Some(here) => self.places.keeping(&here.chosen).spoken(),
            None => self.places.spoken(),
        }
    }

    pub(crate) fn context(&self) -> Context<'_> {
        Context {
            prefix: &self.prefix,
            places: &self.places,
            home: &self.home,
            user: &self.user,
            linux: self.linux,
            library: Path::new("/Library"),
            runner: &*self.runner,
            administrator: self.options.administrator && !self.options.no_sudo,
            leave_open: self.options.leave_open,
            no_commands: self.options.no_commands,
            zap: self.options.zap,
            vendor_programs: self.options.vendor_programs,
            host: self.host.as_deref(),
        }
    }
}

/// What was downloaded for a cask.
pub(crate) struct Fetched {
    path: PathBuf,
    /// Whether it goes once the cask is prepared.
    temporary: bool,
    name: String,
    digest: Option<String>,
}

impl Drop for Fetched {
    fn drop(&mut self) {
        if self.temporary {
            let _ = match self.path.is_dir() {
                true => std::fs::remove_dir_all(&self.path),
                false => std::fs::remove_file(&self.path),
            };
        }
    }
}

/// The languages of the user, as macOS names them (`fr-FR`), best first.
pub fn user_languages() -> Vec<String> {
    languages(!cfg!(target_os = "macos"))
}

pub(crate) fn languages(linux: bool) -> Vec<String> {
    if linux {
        let names = ["LC_ALL", "LC_MESSAGES", "LANG"];
        let set = names.iter().filter_map(|name| std::env::var(name).ok());
        let first = set.into_iter().find(|value| !value.is_empty());
        return first
            .map(|value| {
                value
                    .split(['.', '@'])
                    .next()
                    .unwrap_or("")
                    .replace('_', "-")
            })
            .filter(|language| !matches!(language.as_str(), "" | "C" | "POSIX"))
            .into_iter()
            .collect();
    }
    let answer = std::process::Command::new("/usr/bin/defaults")
        .args(["read", "-g", "AppleLanguages"])
        .output();
    let answer = answer.map(|output| String::from_utf8_lossy(&output.stdout).into_owned());
    // ( "fr-FR", "en-US" ), one a line, with quotes or not.
    answer
        .unwrap_or_default()
        .lines()
        .map(|line| {
            line.trim_matches([' ', ',', '"', '(', ')', '\t'])
                .to_owned()
        })
        .filter(|language| !language.is_empty())
        .collect()
}

/// The languages to take an application in, best first: those chosen for the one that is
/// `here`, that of `HOMEBREW_CASK_OPTS`, then those of the user.
pub(crate) fn wanted_languages(
    settings: &Settings,
    linux: bool,
    here: Option<&Cask>,
) -> Vec<String> {
    let mut places = Places::new(&home(), linux, None).languages(&languages(linux));
    if let Some(set) = settings.get("CASK_OPTS") {
        places = places.options(set);
    }
    match here {
        Some(here) => places.keeping(&here.chosen).spoken(),
        None => places.spoken(),
    }
}

/// Says what there is to know of these when the operation fails further on: what is left to do
/// by hand is not lost with those that did not come.
fn tell(done: &[CaskDone]) {
    for cask in done {
        for note in &cask.notes {
            tracing::warn!("{}: {note}", cask.name);
        }
        if !cask.remaining.is_empty() {
            tracing::warn!(
                "{} is not finished. To type yourself, as the administrator:\n    {}",
                cask.name,
                cask.remaining.join("\n    ")
            );
        }
    }
}

/// The applications that an installed one needs.
fn needed_by(index: Option<&Index>, cask: &Cask) -> Result<Vec<String>, Error> {
    // The catalog says nothing of what another one of this name needs.
    let index = index.filter(|_| cask.is_published());
    let current = index.map(|index| index.cask(&cask.token)).transpose()?;
    Ok(match (current.flatten(), &cask.needed) {
        (Some(current), _) => current.depends_on.casks,
        // What it needed when it was installed.
        (None, Some([_, casks])) => casks.iter().map(|(name, _)| name.clone()).collect(),
        (None, None) => Vec::new(),
    })
}

/// What an operation on several applications comes to, of which some `failed` and kept none
/// of the others from being `what`.
fn ended(
    done: Vec<CaskDone>,
    mut failed: Vec<(String, Error)>,
    what: &'static str,
) -> Result<Vec<CaskDone>, Error> {
    match failed.pop() {
        None => Ok(done),
        Some((_, error)) if done.is_empty() && failed.is_empty() => Err(error),
        Some(last) => {
            failed.push(last);
            Err(Error::CasksPartly { done, failed, what })
        }
    }
}

/// The name of what `from` gives, as Homebrew finds it: the artifacts of a cask that is
/// not an archive are named after it.
fn file_name(from: &str, disposition: Option<&str>) -> String {
    let base = |name: &str| {
        let name = name.rsplit(['/', '\\']).next().unwrap_or_default().trim();
        (!matches!(name, "" | "." | "..") && !name.contains('\0')).then(|| name.to_owned())
    };
    if let Some(name) = disposition.and_then(presented).and_then(|n| base(&n)) {
        return name;
    }
    let from = from.split('#').next().unwrap_or(from);
    let (address, query) = from.split_once('?').unwrap_or((from, ""));
    let path = address.split_once("://").map_or(address, |(_, rest)| rest);
    let path = path.split_once('/').map_or("", |(_, path)| path);
    let query: Vec<(&str, String)> = query
        .split('&')
        .filter_map(|pair| pair.split_once('='))
        .map(|(key, value)| (key, decoded(&value.replace('+', " "))))
        .collect();
    let given = query
        .iter()
        .find(|(key, _)| *key == "response-content-disposition");
    if let Some(name) = given.and_then(|(_, v)| presented(v)).and_then(|n| base(&n)) {
        return name;
    }
    let segments: Vec<String> = path
        .split('/')
        .filter(|segment| !segment.is_empty())
        .map(decoded)
        .collect();
    let all = segments.iter().chain(query.iter().map(|(_, value)| value));
    let named = all
        .rev()
        .filter_map(|part| base(part))
        .find(|name| has_extension(name));
    named
        .or_else(|| segments.last().and_then(|last| base(last)))
        .unwrap_or_else(|| "download".to_owned())
}

/// Whether what follows the last dot is an extension, and not the end of a version.
fn has_extension(name: &str) -> bool {
    let Some((stem, extension)) = name.rsplit_once('.') else {
        return false;
    };
    if stem.is_empty() || extension.is_empty() {
        return false;
    }
    let digits = |text: &str| text.starts_with(|c: char| c.is_ascii_digit());
    let version =
        digits(extension) && stem.ends_with(|c: char| c.is_ascii_digit()) && extension != "7z";
    !version
}

/// The name in a `Content-Disposition`.
fn presented(header: &str) -> Option<String> {
    let mut plain = None;
    for part in header.split(';').skip(1) {
        let (key, value) = part.split_once('=')?;
        let value = value.trim().trim_matches('"');
        match key.trim().to_ascii_lowercase().as_str() {
            // `UTF-8''name`
            "filename*" => return Some(decoded(value.rsplit('\'').next().unwrap_or(value))),
            "filename" => plain = Some(value.to_owned()),
            _ => {}
        }
    }
    plain
}

/// Without its `%20`.
fn decoded(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        let hex = |b: u8| char::from(b).to_digit(16);
        if let [b'%', high, low, ..] = bytes[i..]
            && let (Some(high), Some(low)) = (hex(high), hex(low))
        {
            out.push((high * 16 + low) as u8);
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// A path for an address, each part of it protected.
pub(crate) fn encoded(path: &str) -> String {
    let mut out = String::with_capacity(path.len());
    for byte in path.bytes() {
        if byte.is_ascii_alphanumeric() || b"/-_.~".contains(&byte) {
            out.push(byte.into());
        } else {
            out.push_str(&format!("%{byte:02X}"));
        }
    }
    out
}

/// Who asks: FERRO, for an application of Homebrew's catalog. A few vendors (Warp) keep an
/// address for Homebrew, and answer 404 there to what does not begin with its name.
const FOR_HOMEBREW: &str = concat!(
    "Homebrew/7 (compatible; ferro/",
    env!("CARGO_PKG_VERSION"),
    ")"
);

/// What some vendors want to be told by a browser; the others are told who asks.
fn agent(cask: &CaskEntry) -> String {
    match cask.url_specs.user_agent.as_deref() {
        None => FOR_HOMEBREW,
        Some(":fake" | ":browser") => {
            "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/605.1.15 (KHTML, like \
             Gecko) Version/27.0 Safari/605.1.15"
        }
        Some(":curl") => "curl/8.7.1",
        Some(other) => other,
    }
    .to_owned()
}

/// What is said to the server of a cask.
pub(crate) fn headers(cask: &CaskEntry) -> Vec<(&str, String)> {
    let specs = &cask.url_specs;
    let mut headers = vec![
        ("Accept-Language", "en".to_owned()),
        ("User-Agent", agent(cask)),
    ];
    headers.extend(specs.referer.clone().map(|referer| ("Referer", referer)));
    if !specs.cookies.is_empty() {
        let cookies = specs
            .cookies
            .iter()
            .map(|(key, value)| format!("{key}={value}"));
        headers.push(("Cookie", cookies.collect::<Vec<_>>().join(";")));
    }
    let own = specs.headers.iter();
    let own = own.filter_map(|header| header.split_once(':'));
    headers.extend(own.map(|(name, value)| (name.trim(), value.trim().to_owned())));
    headers
}

impl Ferro {
    fn cask_ground(&self, mut options: CaskOptions) -> Result<Ground, Error> {
        let place = self.brew_place()?;
        let (home, linux) = (home(), place.tag.is_linux());
        let data = std::env::var_os("XDG_DATA_HOME").map(PathBuf::from);
        let data = data.filter(|data| data.is_absolute());
        let mut places = Places::new(&home, linux, data.as_deref()).languages(&languages(linux));
        let settings = self.brew_settings();
        if let Some(set) = settings.get("CASK_OPTS") {
            places = places.options(set);
            let words = shell_words(set);
            options.require_digest |= words.iter().any(|word| word == "--require-sha");
            // The last one wins, as for Homebrew.
            let mut said = words.iter().rev().map(String::as_str);
            let said = said.find(|word| matches!(*word, "--binaries" | "--no-binaries"));
            options.no_commands |= !options.commands && said == Some("--no-binaries");
        }
        options.no_sudo |= settings.is_set("NO_SUDO");
        options.leave_open |= settings.is_true("NO_UPGRADE_QUIT_CASKS");
        for (key, path) in &options.places {
            places = places.choose(key, path)?;
        }
        Ok(Ground {
            prefix: place.prefix,
            places,
            home,
            user: std::env::var("USER").unwrap_or_default(),
            linux,
            host: std::env::var("__CFBundleIdentifier").ok(),
            options,
            runner: self.runner.clone(),
        })
    }

    /// What runs the programs that applications need: the caller sees each before it runs,
    /// those as the administrator among them ([`Call::root`]). Without one, they are run and
    /// nothing is said.
    ///
    /// [`Call::root`]: ferro_brew::caskroom::Call::root
    pub fn set_runner(&mut self, runner: Arc<dyn Runner + Send + Sync>) {
        self.runner = runner;
    }

    /// Does `work` with what decides whether a cask can be installed here.
    pub(crate) fn cask_system<T>(
        &self,
        place: &Place,
        work: impl FnOnce(&CaskSystem<'_>) -> Result<T, Error>,
    ) -> Result<T, Error> {
        let today = today();
        let version = self.macos_version();
        let version = version.as_deref().and_then(|text| {
            let mut numbers = text.trim().split('.').map(str::parse);
            let major = numbers.next()?.ok()?;
            Some((major, numbers.next().and_then(Result::ok).unwrap_or(0)))
        });
        work(&CaskSystem {
            linux: self.platform.os == Os::Linux,
            macos: version,
            arm: self.platform.arch == Arch::Aarch64,
            prefix: &place.prefix,
            today: &today,
        })
    }

    /// The same as [`Self::brew_ask_for`], of an application.
    pub fn cask_ask_for(&mut self, name: &str, asked: bool) -> Result<bool, Error> {
        self.lock()?;
        let place = self.brew_place()?;
        let _alone = self.brew_settle(&place)?;
        let Some(here) = self.cask_installed(name)? else {
            return Err(BrewError::NotInstalled { name: name.into() }.into());
        };
        if here.on_request == asked {
            return Ok(false);
        }
        caskroom::ask_for(&place.prefix, &here.token, asked)?;
        Ok(true)
    }

    /// Holds an application at its version, for FERRO and for Homebrew, or no longer.
    pub fn cask_pin(&mut self, name: &str, held: bool) -> Result<Cask, Error> {
        self.lock()?;
        let place = self.brew_place()?;
        let _alone = self.brew_settle(&place)?;
        let need = || Error::from(BrewError::NotInstalled { name: name.into() });
        let here = self.cask_installed(name)?.ok_or_else(need)?;
        let version = here.version.as_deref().ok_or_else(need)?;
        pour::pin_cask(&place.prefix, &here.token, version, held)?;
        self.cask_installed(&here.token)?.ok_or_else(need)
    }

    /// The casks installed here, by FERRO or by Homebrew.
    pub fn cask_list(&self) -> Result<Vec<Cask>, Error> {
        Ok(Self::casks_in(&self.brew_place()?.prefix))
    }

    pub(crate) fn casks_in(prefix: &Prefix) -> Vec<Cask> {
        let rooms = std::fs::read_dir(prefix.root().join("Caskroom"));
        let mut casks: Vec<Cask> = rooms
            .into_iter()
            .flatten()
            .flatten()
            .filter_map(|room| room.file_name().into_string().ok())
            .filter_map(|token| caskroom::installed(prefix, &token))
            .collect();
        casks.sort_by(|a, b| a.token.cmp(&b.token));
        casks
    }

    /// The installed cask `name`, under its name of today or a former one.
    pub fn cask_installed(&self, name: &str) -> Result<Option<Cask>, Error> {
        let mut here = self.cask_there(name)?;
        if let Some(cask) = here.as_mut().filter(|c| c.halfway && c.is_published())
            && let Some(entry) = self
                .brew_known()?
                .and_then(|index| index.cask(&cask.token).transpose())
                .transpose()?
        {
            let ground = self.cask_ground(CaskOptions::default())?;
            let entry = entry.localised(&ground.spoken(Some(cask)))?;
            caskroom::complete(&ground.context(), cask, &entry.artifacts);
        }
        Ok(here)
    }

    /// The same, as what is written of it says.
    fn cask_there(&self, name: &str) -> Result<Option<Cask>, Error> {
        if !self.brew_enabled() {
            return Ok(None);
        }
        let token = cask_of_homebrew(name).unwrap_or(name);
        let place = self.brew_place()?;
        if let Some((tap, token)) = full_name(name) {
            let of_tap = |here: &Cask| here.other_tap() == Some(tap.as_str());
            return Ok(caskroom::installed(&place.prefix, token).filter(of_tap));
        }
        let current = caskroom::current_name(&place.prefix, token);
        if let Some(cask) = caskroom::installed(&place.prefix, &current) {
            return Ok(Some(cask));
        }
        let Some(index) = self.brew_known()? else {
            return Ok(None);
        };
        Ok(match index.resolve_cask(token)? {
            CaskLookup::Cask(cask) | CaskLookup::Renamed { cask, .. } => {
                std::iter::once(&cask.token)
                    .chain(&cask.old_tokens)
                    .filter_map(|token| caskroom::installed(&place.prefix, token))
                    // One of another tap can have the name that this one had.
                    .find(Cask::is_published)
            }
            _ => None,
        })
    }

    fn cask_need(&self, name: &str) -> Result<Cask, Error> {
        self.brew_not_theirs(name)?;
        let missing = || BrewError::NotInstalled {
            name: name.to_owned(),
        };
        Ok(self.cask_installed(name)?.ok_or_else(missing)?)
    }

    /// Whether Homebrew has a cask of this name, and no package.
    pub fn cask_has(&self, name: &str) -> Result<bool, Error> {
        let found = self.brew_index()?.resolve_cask(name)?;
        Ok(matches!(
            found,
            CaskLookup::Cask(_) | CaskLookup::Renamed { .. }
        ))
    }

    pub fn cask_search(&self, query: &str, limit: usize) -> Result<Vec<Hit>, Error> {
        Ok(self.brew_index()?.search_casks(query, &today(), limit)?)
    }

    pub(crate) fn cask_entry(index: &Index, name: &str) -> Result<CaskEntry, Error> {
        match index.resolve_cask(name)? {
            CaskLookup::Cask(cask) | CaskLookup::Renamed { cask, .. } => Ok(*cask),
            CaskLookup::Formula(formula) => Err(BrewError::Unavailable {
                name: name.to_owned(),
                reason: format!("it is the package {formula} now"),
            }
            .into()),
            CaskLookup::Unknown if index.is_void()? => Err(unusable(NO_CATALOG)),
            CaskLookup::Unknown => Err(BrewError::Missing {
                name: name.to_owned(),
                needed_by: None,
            }
            .into()),
        }
    }

    /// What is known of the application `name`: the one that is installed, else the one of
    /// Homebrew's catalog, which `homebrew/cask/<name>` always is.
    pub fn cask_info(&self, name: &str) -> Result<CaskInfo, Error> {
        if let Some(info) = self.cask_other_info(name)? {
            return Ok(info);
        }
        let place = self.brew_place()?;
        let found = self.brew_index().and_then(|index| {
            let cask = Self::cask_entry(&index, name)?;
            Ok((index, cask))
        });
        let (index, cask) = match found {
            Ok(found) => found,
            Err(error) => return self.cask_kept_info(name)?.ok_or(error),
        };
        let installed = self.cask_installed(&cask.token)?;
        let languages = wanted_languages(
            self.brew_settings(),
            place.tag.is_linux(),
            installed.as_ref(),
        );
        let cask = cask.localised(&languages)?;
        let refusal = self.cask_system(&place, |system| Ok(cask::refusal(&cask, system)))?;
        let retired = leaving::cask(&index, &cask, &today());
        Ok(CaskInfo {
            from: None,
            namesake: false,
            kept: None,
            retired: retired.map(|retired| (retired, made_on(&index))),
            elsewhere: installed.as_ref().is_some_and(|here| {
                !health::is_homebrews(health::cask_source(here).as_deref(), Kind::Cask)
            }),
            moved_to: self.cask_moved_to(installed.as_ref()),
            installed,
            refusal: refusal.map(|error| error.to_string()),
            cask,
        })
    }

    /// The version an installed application brought itself to, when it is another one.
    pub(crate) fn cask_moved_to(&self, here: Option<&Cask>) -> Option<String> {
        let ground = self.cask_ground(CaskOptions::default()).ok()?;
        caskroom::moved_to(&ground.context(), here?)
    }

    /// The same of an installed application that the catalog there is does not describe, as
    /// it was described when it did.
    fn cask_kept_info(&self, name: &str) -> Result<Option<CaskInfo>, Error> {
        let here = self.cask_installed(name)?.filter(Cask::is_published);
        let Some((here, version)) = here.and_then(|c| Some((c.clone(), c.version?))) else {
            return Ok(None);
        };
        let Some(kept) = self.brew_kept::<CaskEntry>(&here.token, &version) else {
            return Ok(None);
        };
        let languages = wanted_languages(
            self.brew_settings(),
            self.brew_place()?.tag.is_linux(),
            Some(&here),
        );
        Ok(Some(CaskInfo {
            kept: Some(kept.day()),
            cask: kept.entry.localised(&languages)?,
            moved_to: self.cask_moved_to(Some(&here)),
            installed: Some(here),
            refusal: None,
            retired: None,
            elsewhere: false,
            from: None,
            namesake: false,
        }))
    }

    /// The installed casks that have a newer version. `greedy`: also those that update
    /// themselves, and those whose vendor gives no version.
    pub fn cask_outdated(&self, greedy: impl Into<Greedy>) -> Result<Vec<CaskOutdated>, Error> {
        self.cask_outdated_in(&self.brew_index()?, greedy.into())
    }

    /// The same with this catalog, without any network.
    pub(crate) fn cask_outdated_in(
        &self,
        index: &Index,
        greedy: Greedy,
    ) -> Result<Vec<CaskOutdated>, Error> {
        let today = today();
        let ground = self.cask_ground(CaskOptions::default())?;
        let mut outdated = Vec::new();
        for installed in self.cask_list()? {
            // Those of another source are not compared with Homebrew's.
            if !installed.is_published() {
                continue;
            }
            let entry = match index.resolve_cask(&installed.token)? {
                CaskLookup::Cask(cask) | CaskLookup::Renamed { cask, .. } => cask,
                _ => continue,
            };
            let greedy = self.brew_greedy(greedy, &entry.token);
            let is_late = || self.cask_is_late(&ground, &installed, &entry, greedy);
            if entry.is_disabled(&today)
                || !cask::is_outdated(&installed, &entry, greedy) && !is_late()
            {
                continue;
            }
            // What updates itself may be there already.
            if entry.auto_updates
                && caskroom::ahead(&ground.context(), &installed, &entry.version).is_some()
            {
                continue;
            }
            outdated.push(CaskOutdated {
                name: installed.token,
                installed: installed.version.unwrap_or_else(|| "?".to_owned()),
                available: entry.version,
                pinned: installed.pinned.is_some(),
            });
        }
        Ok(outdated)
    }

    /// Whether an application that updates itself did not, and is older than what is published:
    /// it is upgraded as the others, unless its user told Homebrew not to.
    fn cask_is_late(&self, ground: &Ground, here: &Cask, entry: &CaskEntry, asked: Greedy) -> bool {
        let of_app = |artifact: &&serde_json::Value| artifact.get("app").is_some();
        entry.auto_updates
            && !asked.auto_updates
            && !(self.brew_settings()).is_set("NO_UPGRADE_AUTO_UPDATES_CASKS")
            && cask::is_outdated(here, entry, true)
            && entry.version != "latest"
            && entry.artifacts.iter().filter(of_app).count() == 1
            && caskroom::behind(&ground.context(), here, &entry.version)
            && caskroom::ahead(&ground.context(), here, &entry.version).is_none()
    }

    /// Whether this application, which is asked for by its name, is to be brought up to date.
    fn cask_has_newer(&self, ground: &Ground, index: &Index, here: &Cask) -> Result<bool, Error> {
        let entry = Self::cask_entry(index, &here.token)?;
        let greedy = Greedy::default();
        Ok(!entry.is_disabled(&today())
            && (cask::is_outdated(here, &entry, greedy)
                || self.cask_is_late(ground, here, &entry, greedy)))
    }

    /// Whether an application that updates itself is at `version` already, or after it.
    pub(crate) fn cask_is_ahead(&self, here: &Cask, version: &str) -> Result<bool, Error> {
        let ground = self.cask_ground(CaskOptions::default())?;
        Ok(caskroom::ahead(&ground.context(), here, version).is_some())
    }

    /// What installing or upgrading `names` comes to. For an upgrade, no name means all
    /// that is outdated and not pinned.
    pub fn cask_plan(
        &self,
        names: &[String],
        mode: Mode,
        options: &CaskOptions,
    ) -> Result<CaskPlan, Error> {
        self.policy_usable()?;
        let index = match self.brew_index() {
            Ok(index) => index,
            // What is installed can be put back without it, when enough was kept.
            Err(error) => {
                let ground = self.cask_ground(options.clone())?;
                let mut again = mode == Mode::Reinstall;
                for name in names {
                    again = again && self.cask_again(None, &ground, name)?.is_some();
                }
                return match again {
                    true => self.cask_plan_from(None, names, mode, options),
                    false => Err(error),
                };
            }
        };
        let mut plan = self.cask_plan_with(&index, names, mode, options)?;
        if mode == Mode::Upgrade {
            // Only told: a plan is made without it.
            let _ = self.cask_over(&index, &mut plan);
        }
        Ok(plan)
    }

    /// Says of those Homebrew disabled at the version they have that they stay there, and
    /// why, as for the packages.
    fn cask_over(&self, index: &Index, plan: &mut CaskPlan) -> Result<(), Error> {
        let today = today();
        for (token, _) in &plan.already {
            let entry = index.cask(token)?.filter(|c| c.is_disabled(&today));
            let Some(disabled) = entry.and_then(|c| c.disabled) else {
                continue;
            };
            // What comes from another source is another application.
            if self
                .cask_installed(token)?
                .is_some_and(|c| c.is_published())
            {
                let why = survey::Reason::Disabled {
                    because: disabled.because,
                    replacement: disabled.replacement,
                };
                plan.warnings.push(format!("{token} stays as it is: {why}"));
                plan.over.push(token.clone());
            }
        }
        Ok(())
    }

    /// The same with this catalog, without any network.
    pub(crate) fn cask_plan_with(
        &self,
        index: &Index,
        names: &[String],
        mode: Mode,
        options: &CaskOptions,
    ) -> Result<CaskPlan, Error> {
        self.cask_plan_from(Some(index), names, mode, options)
    }

    /// The same, for what can also be done without a catalog.
    fn cask_plan_from(
        &self,
        index: Option<&Index>,
        names: &[String],
        mode: Mode,
        options: &CaskOptions,
    ) -> Result<CaskPlan, Error> {
        let place = self.brew_place()?;
        let ground = self.cask_ground(options.clone())?;
        let mut plan = CaskPlan::default();
        let mut wanted: Vec<String> = names.to_vec();
        let all = names.is_empty() && mode == Mode::Upgrade;
        if let (true, Some(index)) = (all, index) {
            for cask in self.cask_outdated_in(index, options.greedy)? {
                match cask.pinned {
                    true => plan.warnings.push(format!(
                        "{} is pinned at {}: left alone",
                        cask.name, cask.installed
                    )),
                    false => wanted.push(cask.name),
                }
            }
            match self.brew_tap_casks_behind(options.greedy) {
                Ok(newer) => {
                    for one in newer {
                        match one.pinned {
                            true => plan.warnings.push(format!(
                                "{} is pinned at {}: left alone",
                                one.full_name(),
                                one.installed
                            )),
                            false => wanted.push(one.full_name()),
                        }
                    }
                }
                Err(error) => {
                    tracing::warn!("what comes from other sources stays as it is: {error}");
                }
            }
        }
        // Each with what it brings: one that is refused brings nothing.
        let mut parts = Vec::new();
        for name in &wanted {
            match self.cask_steps(&place, index, &ground, name, mode) {
                Err(error) if all => plan.warnings.push(error.to_string()),
                part => parts.push((name, part?)),
            }
        }
        plan.packages = match self.cask_packages(index, parts.iter().map(|(_, part)| part)) {
            Err(_) if all => {
                // Only those whose packages cannot be there are left.
                let mut good = Vec::new();
                for (name, part) in parts {
                    match self.cask_packages(index, [&part]) {
                        Ok(_) => good.push((name, part)),
                        Err(error) => plan.warnings.push(because_of(error, name).to_string()),
                    }
                }
                parts = good;
                self.cask_packages(index, parts.iter().map(|(_, part)| part))?
            }
            // The one the user named, when there is one.
            packages => packages.map_err(|error| match &parts[..] {
                [(name, _)] => because_of(error, name),
                _ => error,
            })?,
        };
        for (_, part) in parts {
            plan.already.extend(part.already);
            plan.over.extend(part.over);
            for step in part.steps {
                match plan
                    .steps
                    .iter_mut()
                    .find(|s| s.cask.token == step.cask.token)
                {
                    Some(there) => there.on_request |= step.on_request,
                    None => plan.steps.push(step),
                }
            }
            for warning in part.warnings {
                if !plan.warnings.contains(&warning) {
                    plan.warnings.push(warning);
                }
            }
        }
        Ok(plan)
    }

    /// The packages these casks need that are not there.
    fn cask_packages<'a>(
        &self,
        index: Option<&Index>,
        parts: impl IntoIterator<Item = &'a CaskPlan>,
    ) -> Result<Plan, Error> {
        let mut needed: Vec<String> = Vec::new();
        for step in parts.into_iter().flat_map(|part| &part.steps) {
            for name in &step.cask.depends_on.formulas {
                if !needed.contains(name) && self.brew_installed(name)?.is_none() {
                    needed.push(name.clone());
                }
            }
        }
        match (index, needed.first()) {
            (Some(index), _) => self.brew_plan_needed(index, &needed),
            (None, None) => Ok(Plan::default()),
            (None, Some(name)) => Err(BrewError::Unavailable {
                name: name.clone(),
                reason: "Homebrew's catalog is not here".to_owned(),
            }
            .into()),
        }
    }

    /// Packages that something needs: not asked for by name.
    fn brew_plan_needed(&self, index: &Index, names: &[String]) -> Result<Plan, Error> {
        if names.is_empty() {
            return Ok(Plan::default());
        }
        self.brew_plan_for(index, names, Mode::Install, true)
    }

    /// What `name` comes to: itself, after the casks it needs that are not there.
    fn cask_steps(
        &self,
        place: &Place,
        index: Option<&Index>,
        ground: &Ground,
        name: &str,
        mode: Mode,
    ) -> Result<CaskPlan, Error> {
        let mut plan = CaskPlan::default();
        let theirs = match self.brew_tap_cask(name, mode) {
            Ok(theirs) => theirs,
            // It goes on as it is.
            Err(error) if mode != Mode::Reinstall => {
                let Some(here) = self.cask_installed(name)? else {
                    return Err(error);
                };
                let (token, why) = (here.token, crate::brewtaps::reason(&error));
                plan.warnings.push(format!("{token} stays as it is: {why}"));
                if mode == Mode::Upgrade {
                    plan.over.push(token.clone());
                }
                plan.already.push((token, here.version.unwrap_or_default()));
                return Ok(plan);
            }
            Err(error) => return Err(error),
        };
        if theirs.is_none()
            && let Some(plan) = self.cask_stays(index, name, mode)?
        {
            return Ok(plan);
        }
        let from = theirs.as_ref().map(|theirs| theirs.file.clone());
        let again = match mode {
            Mode::Reinstall if theirs.is_none() => self.cask_again(index, ground, name)?,
            _ => None,
        };
        let (casks, present, upgrade, kept) = if let Some(again) = again {
            plan.warnings.push(again.said);
            for need in &again.entry.depends_on.casks {
                if self.cask_installed(need)?.is_none() {
                    plan.warnings
                        .push(format!("{name} needs {need}, which is not installed"));
                }
            }
            let cask = again.entry.localised(&ground.spoken(Some(&again.here)))?;
            self.cask_system(place, |system| match cask::refusal(&cask, system) {
                Some(error) => Err(error.into()),
                None => Ok(()),
            })?;
            (vec![cask], Some(again.here), true, again.kept)
        } else if let Some(theirs) = theirs {
            let index = index.ok_or(Error::NoHomebrew)?;
            let cask = theirs.cask;
            if let Some(here) = &theirs.here {
                if mode != Mode::Reinstall && !self.cask_goes_on(ground, here, &cask)? {
                    let version = here.version.clone().unwrap_or_default();
                    plan.already.push((cask.token, version));
                    return Ok(plan);
                }
                if here.pinned.is_some() && here.version.as_ref() != Some(&cask.version) {
                    let version = here.version.as_deref().unwrap_or("?");
                    let reason = format!(
                        "it is pinned at {version}: `ferro unpin {}` releases it",
                        cask.token
                    );
                    let name = name.to_owned();
                    return Err(BrewError::Unavailable { name, reason }.into());
                }
            }
            let mut casks = Vec::new();
            for need in &cask.depends_on.casks {
                if self.cask_installed(need)?.is_none() {
                    let needed = self
                        .cask_system(place, |system| Ok(cask::installable(index, need, system)?));
                    let needed = needed.map_err(|error| because_of(error, name))?;
                    for need in needed {
                        casks.push(need.localised(&ground.spoken(None))?);
                    }
                }
            }
            let cask = cask.localised(&ground.spoken(theirs.here.as_ref()))?;
            self.cask_system(place, |system| match cask::refusal(&cask, system) {
                Some(error) => Err(error.into()),
                None => Ok(()),
            })?;
            let upgrade = theirs.here.is_some();
            casks.push(cask);
            let made = index.homebrew_version().to_owned();
            (casks, theirs.here, upgrade, Some(made))
        } else {
            let index = index.ok_or(Error::NoHomebrew)?;
            let token = Self::cask_entry(index, name)?.token;
            let present = self.cask_installed(&token)?;
            let half = present
                .as_ref()
                .filter(|c| c.halfway && c.pinned.is_none() && c.is_published());
            let half = match half {
                Some(_) => !Self::cask_entry(index, &token)?.is_disabled(&today()),
                None => false,
            };
            if half {
                plan.warnings.push(format!(
                    "{token} was left halfway by an installation that was stopped: it is installed \
                     again"
                ));
            }
            let upgrade = match (&present, mode) {
                (Some(_), _) if half => true,
                (None, Mode::Upgrade) => {
                    return Err(BrewError::NotInstalled { name: token }.into());
                }
                (Some(cask), Mode::Upgrade) => {
                    let entry = Self::cask_entry(index, &token)?;
                    // Named: also when it updates itself.
                    if !cask::is_outdated(cask, &entry, true) {
                        let version = cask.version.clone().unwrap_or_default();
                        plan.already.push((token, version));
                        return Ok(plan);
                    }
                    if entry.auto_updates
                        && let Some(version) =
                            caskroom::ahead(&ground.context(), cask, &entry.version)
                    {
                        plan.already.push((token, version));
                        return Ok(plan);
                    }
                    true
                }
                // As a package that is not up to date.
                (Some(cask), Mode::Install)
                    if cask.pinned.is_none() && self.cask_has_newer(ground, index, cask)? =>
                {
                    true
                }
                (Some(cask), Mode::Install) => {
                    let version = cask.version.clone().unwrap_or_default();
                    plan.already.push((token, version));
                    return Ok(plan);
                }
                (Some(_), Mode::Reinstall) => true,
                (None, _) => false,
            };
            let casks = self.cask_system(place, |system| {
                let casks = cask::installable(index, &token, system)?;
                let languages = ground.spoken(present.as_ref());
                let localised = casks.iter().map(|cask| cask.localised(&languages));
                let casks = localised.collect::<Result<Vec<_>, _>>()?;
                // The one of this language can ask for something else.
                match casks.iter().find_map(|cask| cask::refusal(cask, system)) {
                    Some(error) => Err(error.into()),
                    None => Ok(casks),
                }
            })?;
            (casks, present, upgrade, None)
        };
        let token = casks.last().map(|cask| cask.token.clone());
        let token = token.unwrap_or_default();
        for cask in casks {
            let asked = cask.token == token;
            // One that another needed stays so when it is upgraded.
            let needed = !asked || present.as_ref().is_some_and(|here| !here.on_request);
            let refused = |error: BrewError| because_of(error.into(), &token);
            let from = from.clone().filter(|_| asked);
            let tap = from.as_ref().map(|file| file.tap.as_str());
            self.cask_allowed(tap, &cask, needed).map_err(refused)?;
            for other in &cask.conflicts {
                if self.cask_installed(other)?.is_some() {
                    return Err(refused(BrewError::Unavailable {
                        name: cask.token,
                        reason: format!("it cannot be there together with {other}"),
                    }));
                }
            }
            let before = present.as_ref().and_then(|here| here.version.as_ref());
            if let Some(before) = before
                && (asked && mode == Mode::Reinstall && !self.brew_latest)
                && from.is_none()
                && !(cask.auto_updates || *before == cask.version)
            {
                plan.warnings.push(format!(
                    "{token}: nothing kept here can put {before} back, so {} takes its place",
                    cask.version
                ));
            }
            let retired = index.filter(|_| kept.is_none());
            let retired = retired.and_then(|index| leaving::cask(index, &cask, &today()));
            if let Some(retired) = retired {
                plan.warnings.push(format!(
                    "{} is on its way out of Homebrew: {}",
                    cask.token,
                    retired.tail()
                ));
            }
            if !has_digest(&cask) {
                let by = match ground.options.require_digest {
                    true => Some("--require-sha asks for one"),
                    false if self.config.security.require_signatures => {
                        Some("security.require_signatures is on")
                    }
                    false => None,
                };
                if let Some(by) = by {
                    return Err(refused(BrewError::Unavailable {
                        name: cask.token,
                        reason: format!("its vendor gives no digest to check it by, and {by}"),
                    }));
                }
                plan.warnings.push(format!(
                    "{}: no digest is published for it, so only its address (HTTPS) says that it \
                     is the right file",
                    cask.token
                ));
            }
            let mut step = CaskStep {
                replaces: match (&present, asked && upgrade) {
                    (Some(cask), true) => cask.version.clone(),
                    _ => None,
                },
                former: present
                    .as_ref()
                    .filter(|here| asked && upgrade && here.token != cask.token)
                    .map(|here| here.token.clone()),
                on_request: asked && !ground.options.needed,
                kept: kept.clone().filter(|_| asked),
                file: from,
                consent: None,
                cask,
            };
            let consent = self.cask_consent(&step, ground);
            let accepted = ground.options.accepts(&step.cask.token, consent.clone());
            accepted.map_err(|error| match error {
                BrewError::NeedsConsent { reason, .. } if !asked => {
                    let (name, of) = (step.cask.token.clone(), token.clone());
                    BrewError::Dependency { name, of, reason }.into()
                }
                error => refused(error),
            })?;
            step.consent = consent;
            let order = self.cask_order(&step, ground);
            caskroom::check(&ground.context(), &order).map_err(refused)?;
            plan.steps.push(step);
        }
        Ok(plan)
    }

    /// What puts the installed application `name` back at the version it has, when the
    /// catalog of today does not. One that updates itself takes the version of today.
    fn cask_again(
        &self,
        index: Option<&Index>,
        ground: &Ground,
        name: &str,
    ) -> Result<Option<Again>, Error> {
        let Some(here) = self.cask_installed(name)?.filter(Cask::is_published) else {
            return Ok(None);
        };
        let (token, Some(version)) = (here.token.clone(), here.version.clone()) else {
            return Ok(None);
        };
        let today = today();
        let current = index.map(|i| i.resolve_cask(&token)).transpose()?;
        let now = match &current {
            Some(CaskLookup::Cask(cask)) => {
                let disabled = cask.disabled.as_ref().filter(|_| cask.is_disabled(&today));
                match disabled {
                    Some(disabled) if cask.version == version => {
                        let why = leaving::refused(disabled);
                        return Ok(Some(Again {
                            said: format!("{token} {version} is only put back: {why}"),
                            entry: CaskEntry {
                                disabled: None,
                                ..(**cask).clone()
                            },
                            kept: None,
                            here,
                        }));
                    }
                    None if cask.version == version || cask.auto_updates => return Ok(None),
                    None if self.brew_latest && self.cask_installs(ground, cask)? => {
                        return Ok(None);
                    }
                    Some(_) => "Homebrew has disabled it since".to_owned(),
                    None => has_now(&token, &cask.version),
                }
            }
            Some(CaskLookup::Renamed { cask, .. }) => {
                format!("it is called {} now (`ferro upgrade {token}`)", cask.token)
            }
            Some(_) => "Homebrew no longer publishes it".to_owned(),
            None => "its catalog of today cannot be had".to_owned(),
        };
        let Some(kept) = self.cask_kept(&here) else {
            return Ok(None);
        };
        if kept.entry.auto_updates
            && let Some(newer) = caskroom::ahead(&ground.context(), &here, &version)
            && newer != version
        {
            return Err(BrewError::Unavailable {
                name: token,
                reason: format!("it brought itself to {newer}, and only {version} is known here"),
            }
            .into());
        }
        Ok(Some(Again {
            said: put_back(&token, &version, &kept.day(), &now),
            kept: Some(kept.homebrew_version),
            entry: CaskEntry {
                disabled: None,
                ..kept.entry
            },
            here,
        }))
    }

    /// A step in the language of the user, once it is known that nothing is in its way here:
    /// without a password nor a program of the vendor, which nobody accepted. `going`: those
    /// that leave their places first.
    pub(crate) fn cask_fits(
        &self,
        place: &Place,
        step: CaskStep,
        options: CaskOptions,
        going: &[Cask],
    ) -> Result<CaskStep, Error> {
        let ground = self.cask_ground(options)?;
        let here = self.cask_installed(&step.cask.token)?;
        let cask = step.cask.localised(&ground.spoken(here.as_ref()))?;
        self.cask_system(place, |system| match cask::refusal(&cask, system) {
            Some(error) => Err(error.into()),
            None => Ok(()),
        })?;
        let tap = step.file.as_ref().map(|file| file.tap.as_str());
        self.cask_allowed(tap, &cask, !step.on_request)?;
        let step = CaskStep { cask, ..step };
        let consent = self.cask_consent(&step, &ground);
        ground.options.accepts(&step.cask.token, consent)?;
        caskroom::check_without(&ground.context(), &self.cask_order(&step, &ground), going)?;
        Ok(step)
    }

    /// Of the directories chosen for an application, those that are not the ones of here.
    pub(crate) fn cask_elsewhere(
        &self,
        places: &BTreeMap<String, String>,
    ) -> Result<BTreeMap<String, String>, Error> {
        let usual = self.cask_ground(CaskOptions::default())?.places;
        let mut elsewhere = BTreeMap::new();
        for (key, path) in places.iter().filter(|(key, _)| *key != "languages") {
            let chosen = usual.clone().choose(key, path)?.get(key);
            if chosen != usual.get(key) {
                let chosen = chosen.unwrap_or_default();
                elsewhere.insert(key.clone(), chosen.display().to_string());
            }
        }
        Ok(elsewhere)
    }

    /// Whether the version of the catalog can be installed here.
    fn cask_installs(&self, ground: &Ground, cask: &CaskEntry) -> Result<bool, Error> {
        let place = self.brew_place()?;
        let here = self.cask_installed(&cask.token)?;
        let cask = cask.localised(&ground.spoken(here.as_ref()))?;
        if self.cask_system(&place, |system| Ok(cask::refusal(&cask, system).is_some()))? {
            return Ok(false);
        }
        let step = CaskStep {
            cask,
            replaces: None,
            former: None,
            on_request: true,
            kept: None,
            file: None,
            consent: None,
        };
        let consent = self.cask_consent(&step, ground);
        Ok(ground.options.accepts(&step.cask.token, consent).is_ok())
    }

    /// What a step runs that the user has to accept, from what is here now.
    fn cask_consent(&self, step: &CaskStep, ground: &Ground) -> Option<Consent> {
        let order = self.cask_order(step, ground);
        cask::consent(&step.cask, &ground.context(), &order)
    }

    /// The order of a step, but for what is only known once it is downloaded.
    fn cask_order<'a>(&self, step: &'a CaskStep, ground: &Ground) -> Order<'a> {
        let cask = &step.cask;
        let arch = match self.platform.arch {
            Arch::Aarch64 => "arm64",
            Arch::X86_64 => "x86_64",
        };
        let container = cask.container.as_ref();
        Order {
            token: &cask.token,
            former: step.former.as_deref(),
            version: &cask.version,
            artifacts: &cask.artifacts,
            rename: &cask.rename,
            container_nested: container.and_then(|c| c.nested.as_deref()),
            container_type: container.and_then(|c| c.kind.as_deref()),
            only_path: cask.url_specs.only_path.as_deref(),
            auto_updates: cask.auto_updates,
            tap: step
                .file
                .as_ref()
                .map_or("homebrew/cask", |f| f.tap.as_str()),
            tap_file: step.file.as_ref().map(|file| file.place.as_str()),
            on_request: step.on_request,
            arch,
            now: SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap_or(Duration::ZERO),
            adopt: ground.options.adopt,
            replace: ground.options.replace,
            ..Order::default()
        }
    }

    /// Installs what a plan says: the packages it needs, then each cask, downloaded and
    /// checked before anything changes for any of them. When it stops, as asked, the
    /// packages are counted with the casks, before them.
    pub fn cask_install(
        &mut self,
        plan: &CaskPlan,
        options: &CaskOptions,
        progress: &mut dyn Progress,
    ) -> Result<Vec<CaskDone>, Error> {
        self.cask_install_with(plan, options, Vec::new(), &Undoes::default(), progress)
    }

    /// The same. `fetched`: their files, when they were downloaded already.
    pub(crate) fn cask_install_with(
        &mut self,
        plan: &CaskPlan,
        options: &CaskOptions,
        mut fetched: Vec<Fetched>,
        undoes: &Undoes,
        progress: &mut dyn Progress,
    ) -> Result<Vec<CaskDone>, Error> {
        if plan.is_empty() {
            return Ok(Vec::new());
        }
        let first = plan.packages.steps.len();
        let of = first + plan.steps.len();
        self.go_on(0, of)?;
        self.lock()?;
        self.casks_still_allowed(plan)?;
        if first > 0 {
            let installed = self.brew_install(&plan.packages, false, progress);
            installed.map_err(|error| match error {
                Error::Stopped { done, .. } => Error::Stopped { done, of },
                error => error,
            })?;
        }
        let ground = self.cask_ground(options.clone())?;
        // Of an upgrade, one that fails keeps none of the others back.
        let upgrades = plan.steps.iter().any(|step| step.replaces.is_some());
        let goes_on = upgrades && !undoes.goes_back && !undoes.whole;
        let mut failed: Vec<(String, Error)> = Vec::new();
        let mut steps: Vec<&CaskStep> = plan.steps.iter().take(fetched.len()).collect();
        for step in &plan.steps[fetched.len()..] {
            self.go_on(first, of)?;
            let file = self.cask_fetch(&step.cask, step.file.as_ref(), progress);
            match file.map_err(|error| self.or_stopped(error, first, of)) {
                Ok(file) => {
                    fetched.push(file);
                    steps.push(step);
                }
                Err(error) if goes_on && !matches!(error, Error::Stopped { .. }) => {
                    failed.push((step.cask.token.clone(), error));
                }
                Err(error) => return Err(error),
            }
        }
        self.go_on(first, of)?;
        // Some archives need a program that this system does not have.
        let mut tools: Vec<String> = Vec::new();
        for (step, file) in steps.iter().zip(&fetched) {
            let kind = step.cask.container.as_ref().and_then(|c| c.kind.as_deref());
            let context = ground.context();
            if let Some(formula) = caskroom::needs(&context, &file.path, kind)
                && !tools.iter().any(|tool| tool == formula)
            {
                tools.push(formula.to_owned());
            }
        }
        if !tools.is_empty() {
            let tools = self.brew_plan_needed(&self.brew_index()?, &tools)?;
            self.brew_install(&tools, false, progress)
                .map_err(|error| self.or_stopped(error, first, of))?;
        }
        let place = self.brew_place()?;
        place.prefix.prepare()?;
        let _alone = pour::lock(&place.prefix)?;
        self.brew_recover(&place)?;
        let tokens = plan.steps.iter().map(|step| Some(step.cask.token.clone()));
        let formers = plan.steps.iter().map(|step| step.former.clone());
        let tokens: Vec<String> = tokens.chain(formers).flatten().collect();
        let _locks = survey::casks_locked(&place.prefix, &tokens)?;
        let index = match self.brew_known() {
            Ok(index) => index,
            Err(_) if plan.steps.iter().all(|step| step.kept.is_some()) => None,
            Err(error) => return Err(error),
        };
        self.cask_keep_steps(index.as_ref(), plan)?;
        let mut done: Vec<CaskDone> = Vec::new();
        let mut failure = None;
        for (step, file) in steps.into_iter().zip(fetched) {
            let before = first + done.len();
            if let Err(stopped) = self.go_on(before, of) {
                failure = Some(stopped);
                break;
            }
            let cask = &step.cask;
            let needs = |(name, _): &&(String, Error)| cask.depends_on.casks.contains(name);
            if let Some((needed, _)) = failed.iter().find(needs) {
                let error = BrewError::Refused(format!("it needs {needed}"));
                failed.push((cask.token.clone(), error.into()));
                continue;
            }
            let (action, title) = match step.replaces {
                Some(_) if undoes.goes_back => ("brew-switch", "put back"),
                Some(_) => ("brew-upgrade", "upgraded"),
                None => ("brew-install", "installed"),
            };
            // Accepted as it was shown: under the name it has until then.
            let ready = self.cask_accepted(step, &ground).and_then(|runs| {
                self.cask_rename(&place, step)?;
                Ok(runs)
            });
            let runs = match ready {
                Ok(runs) => runs,
                Err(error) if goes_on => {
                    failed.push((cask.token.clone(), error));
                    continue;
                }
                Err(error) => {
                    failure = Some(error);
                    break;
                }
            };
            let found = Before::of_application(&place.prefix, &cask.token);
            let undoing = undoes.applications.contains_key(&cask.token);
            let found = found.asking(step.on_request).undoing(undoing);
            let found = found.whole(undoes.whole);
            let id = self.brew_begin(action, (&cask.token, &cask.version), &found)?;
            tracing::debug!("{}: about to be {title}", cask.token);
            match self.cask_put(&place, index.as_ref(), &ground, step, &file, progress) {
                Ok(result) => {
                    self.cask_remember(cask, file.digest.as_deref());
                    if undoes.pinned_applications.get(&cask.token) == Some(&cask.version)
                        && let Err(error) =
                            pour::pin_cask(&place.prefix, &cask.token, &cask.version, true)
                    {
                        tracing::warn!("{} is not pinned: {error}", cask.token);
                    }
                    let detail = step.replaces.as_ref().map(|v| format!("from {v}"));
                    let undone = undoes.applications.get(&cask.token);
                    self.brew_done(id, detail.as_deref(), undone)?;
                    done.push(CaskDone {
                        name: cask.token.clone(),
                        version: cask.version.clone(),
                        replaces: result.previous,
                        notes: result.notes,
                        remaining: result.remaining,
                        runs,
                        caveats: cask.caveats.as_ref().map(|text| {
                            let prefix = place.prefix.root().to_string_lossy();
                            text.replace("$HOMEBREW_PREFIX", &prefix)
                        }),
                    });
                }
                Err(error) => {
                    let detail = error.to_string();
                    let status = TransactionStatus::Failed;
                    self.db.finish(id, status, Some(&detail))?;
                    let error = self.or_stopped(error, before, of);
                    if goes_on && !matches!(error, Error::Stopped { .. }) {
                        failed.push((cask.token.clone(), error));
                        continue;
                    }
                    failure = Some(error);
                    break;
                }
            }
        }
        for step in &plan.steps {
            let is_done = done.iter().any(|done| done.name == step.cask.token);
            if let Some(file) = step.file.as_ref().filter(|_| is_done) {
                self.brew_tap_remember(file, &step.cask.token, &step.cask.version);
            }
        }
        if !done.is_empty() && !self.brew_adopted()? {
            self.brew_adopt()?;
        }
        if let Some(index) = &index {
            self.brew_keep_all(index);
        }
        if failure.is_none() && failed.is_empty() {
            self.brew_sweep(&place);
        }
        if let Err(error) = self.trim_cache() {
            tracing::warn!("the cache could not be trimmed: {error}");
        }
        let Some(error) = failure else {
            return ended(done, failed, "upgraded");
        };
        for (name, error) in &failed {
            tracing::warn!("{name}: {error}");
        }
        tell(&done);
        Err(error)
    }

    /// Keeps what is known of the applications about to be put in place, in every language.
    fn cask_keep_steps(&self, index: Option<&Index>, plan: &CaskPlan) -> Result<(), Error> {
        let mut current = Vec::new();
        // What another tap has is not to be mixed with what Homebrew has under the same name.
        for step in plan.steps.iter().filter(|step| step.file.is_none()) {
            let (token, version) = (&step.cask.token, &step.cask.version);
            match index.filter(|_| step.kept.is_none()) {
                Some(index) => current.extend(index.cask(token)?.filter(|c| c.version == *version)),
                None => {
                    let kept = self.brew_kept::<CaskEntry>(token, version).is_some();
                    let index = index.filter(|_| !kept);
                    let entry = index.map(|index| index.cask(token)).transpose()?.flatten();
                    current.extend(entry.filter(|c| c.version == *version));
                    self.brew_keep_other::<CaskEntry>(token, version);
                }
            }
        }
        if let Some(index) = index {
            self.brew_keep(index, current);
        }
        Ok(())
    }

    fn cask_put(
        &self,
        place: &Place,
        index: Option<&Index>,
        ground: &Ground,
        step: &CaskStep,
        file: &Fetched,
        progress: &mut dyn Progress,
    ) -> Result<Done, Error> {
        let cask = &step.cask;
        let context = ground.context();
        // What it needs, as it is installed.
        let mut casks = Vec::new();
        for token in &cask.depends_on.casks {
            if let Some(needed) = self.cask_installed(token)? {
                casks.push((needed.token, needed.version.unwrap_or_default(), true));
            }
        }
        // Under the names they have: a cask can say `icu4c` for `icu4c@79`.
        let mut direct = Vec::new();
        for name in &cask.depends_on.formulas {
            direct.extend(self.brew_installed(name)?.map(|needed| needed.keg.name));
        }
        let mut formulas = Vec::new();
        for name in self.cask_needs(place, index, &direct)? {
            if let Some(needed) = place.prefix.installed(&name) {
                let direct = direct.contains(&name);
                formulas.push((name, needed.keg.version, direct));
            }
        }
        let order = Order {
            file_name: &file.name,
            digest: file.digest.as_deref(),
            homebrew_version: match (&step.kept, index) {
                (Some(version), _) => version,
                (None, Some(index)) => index.homebrew_version(),
                (None, None) => return Err(Error::NoHomebrew),
            },
            casks: &casks,
            formulas: &formulas,
            ..self.cask_order(step, ground)
        };
        progress.step(&cask.token, Step::Extract);
        let staged = caskroom::stage(&context, &order, &file.path)?;
        progress.step(&cask.token, Step::Install);
        Ok(match self.cask_installed(&cask.token)? {
            Some(_) => caskroom::upgrade(&context, &order, staged)?,
            None => caskroom::install(&context, &order, staged)?,
        })
    }

    /// What a step runs, if it is what the user accepted: things can have changed since they
    /// were asked.
    fn cask_accepted(&self, step: &CaskStep, ground: &Ground) -> Result<Vec<String>, Error> {
        let consent = self.cask_consent(step, ground);
        let runs = consent.as_ref().map(Consent::runs).unwrap_or_default();
        ground.options.accepts(&step.cask.token, consent)?;
        Ok(runs)
    }

    /// Gives an application its new name in Homebrew's catalog.
    fn cask_rename(&mut self, place: &Place, step: &CaskStep) -> Result<(), Error> {
        let (now, version) = (&step.cask.token, step.replaces.as_deref());
        let former = step.former.as_ref();
        // It may have it since the plan was made.
        let former = former.filter(|former| caskroom::installed(&place.prefix, former).is_some());
        let Some(former) = former else {
            return Ok(());
        };
        let id = self
            .db
            .begin("brew-rename", now, version.unwrap_or_default())?;
        let renamed = caskroom::rename(&place.prefix, former, now);
        let (status, detail) = match &renamed {
            Ok(()) => (TransactionStatus::Committed, format!("from {former}")),
            Err(error) => (TransactionStatus::Failed, error.to_string()),
        };
        self.db.finish(id, status, Some(&detail))?;
        renamed?;
        // For the version it had to come back, once it is upgraded.
        if let Some(version) = version {
            self.cask_keep_as(former, now, version);
        }
        self.cask_forget(former);
        self.brew_unkeep::<CaskEntry>(former);
        Ok(())
    }

    /// All that the packages `direct` bring: as the catalog says, or as their receipts do
    /// when it does not know them.
    fn cask_needs(
        &self,
        place: &Place,
        index: Option<&Index>,
        direct: &[String],
    ) -> Result<Vec<String>, Error> {
        match index.map(|index| index.closure(direct)) {
            Some(Ok(all)) => return Ok(all.into_iter().map(|f| f.name).collect()),
            Some(Err(error)) if !matches!(error, BrewError::Missing { .. }) => {
                return Err(error.into());
            }
            _ => {}
        }
        let mut all = Vec::new();
        for name in direct {
            if let Some(package) = place.prefix.installed(name) {
                all.extend(place.prefix.dependencies(&package));
            }
            all.push(name.clone());
        }
        let mut seen = HashSet::new();
        all.retain(|name| seen.insert(name.clone()));
        Ok(all)
    }

    /// Downloads a cask and checks it against its digest, when it has one.
    pub(crate) fn cask_fetch(
        &self,
        cask: &CaskEntry,
        from: Option<&TapFile>,
        progress: &mut dyn Progress,
    ) -> Result<Fetched, Error> {
        let token = &cask.token;
        let theirs = from.is_some();
        let refused = |reason: String| BrewError::Unavailable {
            name: token.clone(),
            reason,
        };
        let url = cask.address();
        let url = &url.ok_or_else(|| refused("it has no address".to_owned()))?;
        let downloads = self.paths.downloads();
        if cask.url_specs.branch.is_some() {
            return self.cask_fetch_files(cask, url, progress);
        }
        let digest = cask.sha256.as_deref().map(Sha256Hex::parse).transpose();
        let digest = digest.map_err(|_| refused("its digest cannot be read".to_owned()))?;
        let cache = self.config.cache.enabled;
        let cache = cache.then(|| ArtifactCache::new(self.paths.cache()));
        if let (Some(digest), Some(cache)) = (&digest, &cache)
            && let Some(path) = cache.lookup(digest)
        {
            progress.step(token, Step::Cached);
            return Ok(Fetched {
                path,
                temporary: false,
                name: file_name(url, None),
                digest: Some(digest.to_string()),
            });
        }
        progress.step(token, Step::Download);
        let headers = headers(cask);
        let ask = Ask {
            headers: &headers,
            // An application is large: what came of it before serves.
            resume: digest.is_some(),
            ..Ask::default()
        };
        let path = downloads.join(match &digest {
            Some(digest) => digest.to_string(),
            None => format!("{token}.{}", std::process::id()),
        });
        let downloader = self.downloader()?;
        let mut told = |received, total| progress.downloading(token, received, total);
        let (urls, _) = self.brew_artifact(url);
        if urls.is_empty() {
            let why = "the mirror of `HOMEBREW_ARTIFACT_DOMAIN` cannot be used";
            return Err(refused(why.to_owned()).into());
        }
        let mut urls = urls.iter().peekable();
        let answer = loop {
            let url = urls.next().map_or("", String::as_str);
            let answer = match &digest {
                Some(digest) => downloader.ask_known(url, digest, &ask, &path, &mut told),
                None => downloader.ask(url, &ask, &path, &mut told),
            };
            // What a mirror does not have, or has wrong, is asked where it comes from.
            let wrong = |answer: &Answer| match (answer, &digest) {
                (Answer::File { file, .. }, Some(digest)) => file.sha256 != *digest,
                _ => false,
            };
            match answer {
                Ok(answer) if urls.peek().is_some() && wrong(&answer) => {
                    tracing::warn!("{url} is not what Homebrew signed: not used");
                    let _ = std::fs::remove_file(&path);
                }
                Err(error) if urls.peek().is_some() => tracing::debug!("{url}: {error}"),
                answer => break answer,
            }
        };
        let answer = answer.map_err(|error| match cask.languages.is_empty() {
            true => match from {
                Some(file) => error.of(&format!("{}/{token}", file.tap)),
                None => error.of(&format!("homebrew/cask/{token}")),
            },
            false => error.of_languages(),
        })?;
        let Answer::File {
            file,
            from,
            disposition,
            ..
        } = answer
        else {
            return Err(refused("its server sent nothing".to_owned()).into());
        };
        let fetched = Fetched {
            path: path.clone(),
            temporary: true,
            name: file_name(&from, disposition.as_deref()),
            digest: Some(file.sha256.to_string()),
        };
        progress.step(token, Step::Verify);
        if let Some(digest) = &digest {
            if file.sha256 != *digest {
                let said = match theirs {
                    true => "its cask says",
                    false => "Homebrew signed",
                };
                return Err(BrewError::Bottle {
                    name: token.clone(),
                    problem: format!("its SHA-256 is {}, and {} {digest}", file.sha256, said),
                }
                .into());
            }
            if let Some(cache) = &cache
                && let Err(error) = cache.store(&path, digest)
            {
                tracing::warn!("{token} is not kept: {error}");
            }
        }
        Ok(fetched)
    }

    /// The files of a cask that are in a repository of GitHub, one by one: no need of
    /// Git, nor of the rest of the repository.
    fn cask_fetch_files(
        &self,
        cask: &CaskEntry,
        url: &str,
        progress: &mut dyn Progress,
    ) -> Result<Fetched, Error> {
        let token = &cask.token;
        let refused = |reason: &str| BrewError::Unavailable {
            name: token.clone(),
            reason: reason.to_owned(),
        };
        if !self.brew_artifact(url).1 {
            let why = "its files are on GitHub, and `HOMEBREW_ARTIFACT_DOMAIN_NO_FALLBACK` says to \
                       ask nobody but the mirror";
            return Err(refused(why).into());
        }
        let repository = url
            .strip_prefix("https://github.com/")
            .and_then(|rest| rest.strip_suffix(".git"))
            .ok_or_else(|| refused("it is in a repository that is not on GitHub"))?;
        let branch = cask.url_specs.branch.as_deref().unwrap_or("HEAD");
        let within = cask.url_specs.only_path.as_deref().unwrap_or_default();
        let mut files: Vec<&str> = Vec::new();
        for (stanza, value) in cask.stanzas() {
            if matches!(stanza, "zap" | "uninstall") {
                continue;
            }
            let source = value.as_array().and_then(|v| v.first()?.as_str());
            let source = source.filter(|s| !s.starts_with(['/', '$', '~', ':']));
            let source = source.filter(|s| s.split('/').all(|part| part != ".."));
            files.push(source.ok_or_else(|| refused("its files are not all named"))?);
        }
        let directory = self.paths.downloads();
        let directory = directory.join(format!("{token}.{}", std::process::id()));
        let fetched = Fetched {
            path: directory.clone(),
            temporary: true,
            name: repository.rsplit('/').next().unwrap_or(token).to_owned(),
            digest: None,
        };
        let downloader = self.downloader()?;
        progress.step(token, Step::Download);
        for file in files {
            let path = Path::new(within).join(file);
            let address = format!(
                "https://raw.githubusercontent.com/{repository}/{}/{}",
                encoded(branch),
                encoded(&path.to_string_lossy())
            );
            downloader.download(&address, &directory.join(&path), &mut |received, total| {
                progress.downloading(token, received, total);
            })?;
        }
        Ok(fetched)
    }

    /// The casks that uninstalling `names` removes, unless others need them.
    pub fn cask_removal(&self, names: &[String], force: bool) -> Result<Vec<Cask>, Error> {
        let mut casks: Vec<Cask> = Vec::new();
        for name in names {
            let cask = self.cask_need(name)?;
            if !casks.iter().any(|c| c.token == cask.token) {
                casks.push(cask);
            }
        }
        if !force {
            let index = self.brew_known()?;
            let going = |token: &str| casks.iter().any(|c| c.token == token);
            for other in self.cask_list()? {
                let needs = needed_by(index.as_ref(), &other)?;
                let needed = casks.iter().find(|cask| needs.contains(&cask.token));
                if let Some(cask) = needed.filter(|_| !going(&other.token)) {
                    return Err(Error::BrewNeeded {
                        name: cask.token.clone(),
                        needed_by: vec![other.token],
                    });
                }
            }
        }
        Ok(casks)
    }

    /// What removing these casks runs, for the user to accept: programs of their vendors,
    /// and what only an administrator can do.
    pub fn cask_removal_runs(
        &self,
        casks: &[Cask],
        (zap, unpin): (bool, bool),
    ) -> Result<Vec<(String, Consent)>, Error> {
        let options = CaskOptions {
            zap,
            unpin,
            ..CaskOptions::default()
        };
        let ground = self.cask_ground(options)?;
        let context = ground.context();
        let runs = casks.iter().filter_map(|cask| {
            let consent = cask::removal(&context, &ground.options.free(cask))?;
            Some((cask.token.clone(), consent))
        });
        Ok(runs.collect())
    }

    /// Whether an installed cask can be removed with these options: otherwise
    /// [`cask_uninstall`](Self::cask_uninstall) says the same, and touches nothing.
    pub fn cask_can_go(&self, name: &str, options: &CaskOptions) -> Result<(), Error> {
        let ground = self.cask_ground(options.clone())?;
        let cask = ground.options.free(&self.cask_need(name)?);
        Ok(caskroom::can_be_removed(&ground.context(), &cask)?)
    }

    /// Removes installed casks. `zap`: what they wrote for the user goes to the trash
    /// too.
    pub fn cask_uninstall(
        &mut self,
        names: &[String],
        zap: bool,
        force: bool,
        options: &CaskOptions,
    ) -> Result<Vec<CaskDone>, Error> {
        self.cask_uninstall_with(names, (zap, force), options, &Undoes::default())
    }

    pub(crate) fn cask_uninstall_with(
        &mut self,
        names: &[String],
        (zap, force): (bool, bool),
        options: &CaskOptions,
        undoes: &Undoes,
    ) -> Result<Vec<CaskDone>, Error> {
        self.lock()?;
        let index = self.brew_known().ok().flatten();
        let ground = self.cask_ground(options.clone())?;
        let _alone = pour::lock(&ground.prefix)?;
        self.brew_recover(&self.brew_place()?)?;
        let casks = self.cask_removal(names, force)?;
        let going: Vec<String> = casks.iter().map(|c| c.token.clone()).collect();
        let _locks = survey::casks_locked(&ground.prefix, &going)?;
        let ground = Ground {
            options: CaskOptions {
                zap,
                ..ground.options
            },
            ..ground
        };
        let context = ground.context();
        // Things can have changed since the user was asked. When nobody was, what is not
        // allowed is refused, or left for the user to type.
        let runs = |cask: &Cask| -> Result<Vec<String>, BrewError> {
            let runs = cask::removal(&context, &options.free(cask));
            if options.accepted.is_some() {
                ground.options.accepts(&cask.token, runs.clone())?;
            }
            Ok(runs.map(|runs| runs.removal).unwrap_or_default())
        };
        // All of them, before the first one goes.
        for cask in &casks {
            caskroom::can_be_removed(&context, &options.free(cask))?;
            runs(cask)?;
        }
        let goes_on = !undoes.goes_back && !undoes.whole;
        let mut done: Vec<CaskDone> = Vec::new();
        let mut failed: Vec<(String, Error)> = Vec::new();
        for cask in &casks {
            // It is still needed by one that is still there.
            let of_failed = casks
                .iter()
                .filter(|c| failed.iter().any(|(f, _)| *f == c.token));
            let mut keeping = None;
            for other in of_failed {
                if needed_by(index.as_ref(), other)?.contains(&cask.token) {
                    keeping = Some(other.token.clone());
                }
            }
            if let Some(other) = keeping.filter(|_| !force) {
                let error = BrewError::Refused(format!("{other}, which is still there, needs it"));
                failed.push((cask.token.clone(), error.into()));
                continue;
            }
            // What removes the others can change it too.
            let result = runs(cask)
                .map_err(Error::from)
                .and_then(|runs| self.cask_remove(index.as_ref(), &ground, cask, runs, undoes));
            match result {
                Ok(removed) => done.push(removed),
                Err(error) => {
                    failed.push((cask.token.clone(), error));
                    if !goes_on {
                        break;
                    }
                }
            }
        }
        ended(done, failed, "removed")
    }

    fn cask_remove(
        &mut self,
        index: Option<&Index>,
        ground: &Ground,
        cask: &Cask,
        runs: Vec<String>,
        undoes: &Undoes,
    ) -> Result<CaskDone, Error> {
        let undone = undoes.applications.get(&cask.token);
        let version = cask.version.clone().unwrap_or_default();
        // For it to come back.
        if let Some(index) = index.filter(|_| cask.is_published()) {
            self.cask_keep_here(index, cask);
        }
        let before = Before::of_application(&ground.prefix, &cask.token);
        let before = before.undoing(undone.is_some()).whole(undoes.whole);
        let id = self.brew_begin("brew-uninstall", (&cask.token, &version), &before)?;
        let prefix = &ground.prefix;
        let pinned = cask.pinned.as_ref().filter(|_| ground.options.unpin);
        let hold = |held| match pinned {
            Some(at) => pour::pin_cask(prefix, &cask.token, at, held),
            None => Ok(()),
        };
        let removed = hold(false)
            .and_then(|()| caskroom::uninstall(&ground.context(), &ground.options.free(cask)));
        let removed = match removed {
            Ok(removed) => removed,
            Err(error) => {
                if let Err(problem) = hold(true) {
                    tracing::warn!("{} is not pinned any more: {problem}", cask.token);
                }
                let failed = TransactionStatus::Failed;
                self.db.finish(id, failed, Some(&error.to_string()))?;
                return Err(error.into());
            }
        };
        self.brew_done(id, None, undone)?;
        self.cask_forget(&cask.token);
        self.brew_unkeep::<CaskEntry>(&cask.token);
        Ok(CaskDone {
            name: cask.token.clone(),
            version,
            replaces: None,
            notes: removed.notes,
            remaining: removed.remaining,
            caveats: None,
            runs,
        })
    }
}

pub(crate) fn has_digest(cask: &CaskEntry) -> bool {
    cask.sha256.is_some()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_file_is_named_as_homebrew_does() {
        for (from, disposition, name) in [
            ("https://a.org/x/Tool-1.2.dmg", None, "Tool-1.2.dmg"),
            ("https://a.org/x/Tool%20Pro.zip?a=b#c", None, "Tool Pro.zip"),
            ("https://a.org/get?file=Tool.dmg&os=mac", None, "Tool.dmg"),
            (
                "https://a.org/bin.macosx12arm64/p4",
                None,
                "bin.macosx12arm64",
            ),
            ("https://a.org/v/1.2.3", None, "1.2.3"),
            ("https://a.org/", None, "download"),
            (
                "https://a.org/x",
                Some("attachment; filename=\"A b.pkg\""),
                "A b.pkg",
            ),
            ("https://a.org/x", Some("attachment; filename=../../b"), "b"),
            (
                "https://a.org/x",
                Some("attachment; filename=a; filename*=UTF-8''%C3%A9.dmg"),
                "é.dmg",
            ),
            (
                "https://a.org/f/1?response-content-disposition=attachment%3B%20filename%3DB.dmg",
                None,
                "B.dmg",
            ),
        ] {
            assert_eq!(file_name(from, disposition), name, "{from}");
        }
        assert_eq!(encoded("ofl/a/A[wght].ttf"), "ofl/a/A%5Bwght%5D.ttf");
    }

    /// Warp answers 404 to what does not begin with the name of Homebrew.
    #[test]
    fn the_servers_of_vendors_know_that_it_is_for_homebrew() {
        assert!(FOR_HOMEBREW.starts_with("Homebrew/7 (compatible; ferro/"));
        let mut cask = CaskEntry::default();
        let agent = |cask: &CaskEntry| {
            let headers = headers(cask);
            let mut agents = headers.iter().filter(|(name, _)| *name == "User-Agent");
            let agent = agents.next().unwrap().1.clone();
            assert!(agents.next().is_none());
            agent
        };
        assert_eq!(agent(&cask), FOR_HOMEBREW);
        cask.url_specs.user_agent = Some("Tool/2".to_owned());
        assert_eq!(agent(&cask), "Tool/2");
    }
}
