//! What is installed, and what a search finds.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::sync::mpsc::{Receiver, Sender};

use ferro_config::Paths;
use ferro_core::homebrew::plan::is_another;
use ferro_core::homebrew::service::State;
use ferro_core::homebrew::{Fate, Hit};
use ferro_core::{BrewAccess, CaskOptions, Error, Ferro, Stop, Target, look_at_all};
use ferro_messages::{
    Found, Homebrew, Id, Kind, Lists, Note, Reason, Row, Service, Source, Tell, What,
};
use ferro_registry::OFFICIAL_REGISTRY;

use crate::plan::{self, unfollowed};
use crate::{Read, trouble};

/// The most packages, then applications, of Homebrew a search shows.
const MOST: usize = 100;

pub(crate) fn id(name: impl Into<String>, source: Source, kind: Kind) -> Id {
    Id {
        name: name.into(),
        source,
        kind,
    }
}

/// Opens the installation to read it.
fn open(paths: &Paths, stop: &Stop, access: &BrewAccess) -> Result<Ferro, Error> {
    let mut ferro = Ferro::open(paths.clone())?;
    ferro.set_stop(stop.clone());
    ferro.share_brew(access.clone());
    Ok(ferro)
}

/// Whether the catalog of Homebrew is to come. What prevents to know it is told by what
/// needs it.
fn to_download(ferro: &Ferro) -> bool {
    ferro.brew_to_download().unwrap_or(false)
}

/// Whether taps are to be asked for the newer versions of what comes from them.
fn taps_to_ask(ferro: &Ferro) -> bool {
    ferro.brew_taps_to_ask().unwrap_or(false)
}

/// The thread that reads. It never waits for the network: the installation is there, and is
/// told at once.
pub(crate) struct Reader {
    pub(crate) paths: Paths,
    pub(crate) stop: Stop,
    pub(crate) access: BrewAccess,
    pub(crate) to: Sender<Tell>,
    /// Asks for the catalog of Homebrew.
    pub(crate) fetch: Sender<()>,
    /// What is to be told again once it is there.
    pub(crate) again: Again,
}

#[derive(Default)]
pub(crate) struct Again {
    /// Whether the catalog was asked for.
    asked: bool,
    lists: bool,
    search: Option<(u64, String)>,
}

impl Reader {
    pub(crate) fn run(mut self, asked: &Receiver<Read>) {
        while let Ok(first) = asked.recv() {
            // Of what was asked meanwhile, only the last is still wanted.
            let (mut lists, mut search, mut fetched) = (false, None, false);
            for read in std::iter::once(first).chain(asked.try_iter()) {
                match read {
                    Read::Lists => lists = true,
                    Read::Search { number, text } => search = Some((number, text)),
                    Read::Fetched => fetched = true,
                    Read::End => return,
                }
            }
            if fetched {
                let again = std::mem::take(&mut self.again);
                lists |= again.lists;
                search = search.or(again.search);
            }
            if let Some((number, text)) = search {
                self.again.search = None;
                if self.search(number, &text, fetched) {
                    self.again.search = Some((number, text));
                    self.fetch();
                }
            }
            if lists {
                match self.lists(fetched) {
                    Ok(told) => {
                        self.again.lists = !told.complete || told.unknown.is_some();
                        if !told.complete {
                            self.fetch();
                        }
                        self.tell(Tell::Lists(told));
                    }
                    Err(error) => {
                        let text = trouble::text(&error);
                        self.tell(Tell::Warning(format!("the lists are as before: {text}")));
                    }
                }
            }
        }
    }

    fn tell(&self, tell: Tell) {
        let _ = self.to.send(tell);
    }

    fn fetch(&mut self) {
        if !std::mem::replace(&mut self.again.asked, true) {
            let _ = self.fetch.send(());
        }
    }

    fn open(&self) -> Result<Ferro, Error> {
        let mut ferro = open(&self.paths, &self.stop, &self.access)?;
        ferro.brew_as_it_is();
        Ok(ferro)
    }

    /// Tells what `text` finds; returns whether the catalog of Homebrew is missing. `fetched`:
    /// it was just asked for, and is what it is.
    fn search(&self, number: u64, text: &str, fetched: bool) -> bool {
        let found = self
            .open()
            .and_then(|ferro| self::search(&ferro, text, fetched));
        let mut found = found.unwrap_or_else(|error| Found {
            notes: vec![trouble::text(&error)],
            ..Found::default()
        });
        found.number = number;
        let partial = found.partial;
        self.tell(Tell::Found(found));
        partial
    }

    fn lists(&self, fetched: bool) -> Result<Lists, Error> {
        let ferro = self.open()?;
        for warning in ferro.registries().warnings() {
            self.tell(Tell::Warning(warning.replace('\n', " ")));
        }
        let warnings = [ferro.policy_warning(), ferro.followed_notice()];
        for warning in warnings.into_iter().flatten() {
            self.tell(Tell::Warning(warning));
        }
        let mut lists = Lists {
            installed: own(&ferro)?,
            services: own_services(&ferro)?,
            homebrew: homebrew(&ferro)?,
            complete: true,
            unknown: None,
        };
        if matches!(lists.homebrew, Homebrew::Followed { .. }) {
            let mut theirs = theirs(&ferro)?;
            lists.services.extend(their_services(&ferro)?);
            // Nothing of it is installed: there is nothing to compare.
            lists.complete =
                fetched || theirs.is_empty() || !(to_download(&ferro) || taps_to_ask(&ferro));
            // With the catalog of yesterday, until the one of today is there.
            let known = newer(&ferro, &mut theirs);
            if lists.complete {
                lists.unknown = match known {
                    // Nothing says that these are the versions of now.
                    Ok(()) if !theirs.is_empty() => ferro.brew_left_old()?,
                    Ok(()) => None,
                    Err(error) => Some(trouble::text(&error)),
                };
            }
            lists.installed.extend(theirs);
        }
        Ok(lists)
    }
}

/// The thread that downloads the catalog of Homebrew for the lists and the searches, and
/// what is asked of the other taps.
pub(crate) struct Fetcher {
    pub(crate) paths: Paths,
    pub(crate) stop: Stop,
    pub(crate) access: BrewAccess,
    pub(crate) to: Sender<Read>,
}

impl Fetcher {
    pub(crate) fn run(&self, asked: &Receiver<()>) {
        while let Ok(()) = asked.recv() {
            // Whoever reads says why there is none.
            if let Ok(ferro) = open(&self.paths, &self.stop, &self.access) {
                let _ = ferro.brew_index();
                if ferro.brew_adopted().unwrap_or(false) {
                    let _ = ferro.brew_elsewhere(&look_at_all(true));
                }
            }
            let _ = self.to.send(Read::Fetched);
        }
    }
}

fn homebrew(ferro: &Ferro) -> Result<Homebrew, Error> {
    if !ferro.brew_enabled() {
        return Ok(Homebrew::None);
    }
    if let Some(prefix) = unfollowed(ferro)? {
        return Ok(Homebrew::There { prefix });
    }
    Ok(match ferro.brew_adopted()? {
        true => Homebrew::Followed {
            prefix: plan::prefix(ferro)?,
        },
        false => Homebrew::None,
    })
}

fn note(what: What, text: impl Into<String>) -> Note {
    Note {
        what,
        text: text.into(),
    }
}

/// How many of them need each.
fn users(needs: impl Iterator<Item = Vec<String>>) -> HashMap<String, usize> {
    let mut users = HashMap::new();
    for name in needs.flat_map(|needs| needs.into_iter().collect::<BTreeSet<_>>()) {
        *users.entry(name).or_default() += 1;
    }
    users
}

/// The packages of FERRO's registries.
fn own(ferro: &Ferro) -> Result<Vec<Row>, Error> {
    let packages = ferro.list()?;
    let users = users(packages.iter().map(|p| p.dependencies.clone()));
    let outdated = ferro.outdated()?;
    let mut notes: BTreeMap<String, Vec<Note>> = BTreeMap::new();
    let mut add = |name: &str, note| notes.entry(name.to_owned()).or_default().push(note);
    for package in ferro.withdrawn()?.iter().filter(|w| !w.kept) {
        add(&package.name, note(What::Withdrawn, package.told()));
    }
    for package in ferro.unfollowed()? {
        add(&package.name, note(What::Unfollowed, package.to_string()));
    }
    for package in ferro.without_project()? {
        let text = package.retired.to_string();
        add(&package.name, note(What::Leaving, text));
    }
    for (name, version, _) in ferro.pins()? {
        let text = format!("pinned at {version}: `ferro unpin {name}` lets it change");
        add(&name, note(What::Pinned, text));
    }
    for package in ferro.quarantined()? {
        let text = format!("in quarantine: {}", package.reason);
        add(&package.name, note(What::Held, text));
    }
    let rows = packages.into_iter().map(|package| Row {
        newer: outdated
            .iter()
            .find(|o| o.name == package.name)
            .map(|o| o.available.clone()),
        notes: notes.remove(&package.name).unwrap_or_default(),
        needed_by: users.get(&package.name).copied().unwrap_or_default(),
        registry: (package.registry != OFFICIAL_REGISTRY).then_some(package.registry),
        id: id(package.name, Source::Ferro, Kind::Package),
        version: package.version,
        installed: true,
        about: package.description,
    });
    Ok(rows.collect())
}

fn own_services(ferro: &Ferro) -> Result<Vec<Service>, Error> {
    let services = ferro.services()?.into_iter().map(|service| Service {
        running: service.state == "running",
        id: id(service.package, Source::Ferro, Kind::Package),
        version: service.version,
        state: service.state,
    });
    Ok(services.collect())
}

/// The packages and the applications of Homebrew, without their newer versions.
fn theirs(ferro: &Ferro) -> Result<Vec<Row>, Error> {
    let prefix = ferro.brew_place()?.prefix;
    let (packages, casks) = (prefix.all(), ferro.cask_list()?);
    let needs = packages.iter().map(|package| prefix.dependencies(package));
    let users = users(needs.chain(casks.iter().map(|cask| cask.dependencies.clone())));
    let mut notes: BTreeMap<(Kind, String), Vec<Note>> = BTreeMap::new();
    let mut add = |kind, name: String, note| notes.entry((kind, name)).or_default().push(note);
    for package in ferro.on_their_way_out()? {
        let kind = match package.kind {
            ferro_core::Kind::Cask => Kind::Application,
            _ => Kind::Package,
        };
        let text = package.retired.to_string();
        add(kind, package.name, note(What::Leaving, text));
    }
    for last in ferro.brew_lasts()? {
        let text = format!(
            "the last one Homebrew compiled for Intel Macs ({}): it gets no corrections any more",
            last.day
        );
        // Not up to date either: nobody follows it any more.
        add(Kind::Package, last.name, note(What::Unfollowed, text));
    }
    // As far as it is known already: nothing waits for the taps here.
    let elsewhere = ferro.brew_elsewhere(&look_at_all(false))?;
    let rest = elsewhere.rest.into_iter().map(|other| {
        let text = format!("not compared with a newer version: {}", other.why);
        (other.kind, other.name, What::Unfollowed, text)
    });
    for (kind, name, what, text) in rest {
        let kind = match kind {
            ferro_core::Kind::Cask => Kind::Application,
            _ => Kind::Package,
        };
        add(kind, name, note(what, text));
    }
    for formula in ferro.brew_status()?.survey.formulas {
        if let Fate::Held { reason } = formula.fate {
            let name = formula.name.clone();
            let known = notes.get(&(Kind::Package, name.clone()));
            // Said already, with more.
            if known.is_none() {
                let text = format!("it stays as it is: {reason}");
                let notes = notes.entry((Kind::Package, name)).or_default();
                notes.push(note(What::Held, text));
            }
        }
    }
    let pinned = |name: &str, version: &str| {
        let own = ferro.installed(name).is_ok_and(|own| own.is_some());
        let name = format!("{}{name}", if own { "homebrew/" } else { "" });
        let text = format!("pinned at {version}: `ferro unpin {name}` lets it change");
        note(What::Pinned, text)
    };
    let index = ferro.brew_known()?;
    let mut rows = Vec::new();
    for package in packages {
        let another = is_another(&package);
        let name = package.keg.name;
        let mut notes = notes
            .remove(&(Kind::Package, name.clone()))
            .unwrap_or_default();
        if let Some(version) = &package.pinned {
            notes.push(pinned(&name, version));
        }
        // What the catalog has under the same name can be another package.
        let index = index.as_ref().filter(|_| !another);
        let known = index.and_then(|index| index.get(&name).ok()?);
        rows.push(Row {
            about: known.map(|formula| formula.description).unwrap_or_default(),
            needed_by: users.get(&name).copied().unwrap_or_default(),
            id: id(name, Source::Homebrew, Kind::Package),
            registry: None,
            version: package.keg.version,
            installed: true,
            newer: None,
            notes,
        });
    }
    for cask in casks {
        let mut notes = notes
            .remove(&(Kind::Application, cask.token.clone()))
            .unwrap_or_default();
        if let Some(version) = &cask.pinned {
            let text = format!("pinned at {version} with Homebrew: left alone");
            notes.push(note(What::Pinned, text));
        }
        let index = index.as_ref().filter(|_| cask.is_published());
        let known = index.and_then(|index| index.cask(&cask.token).ok()?);
        rows.push(Row {
            about: known.map(|cask| cask.description).unwrap_or_default(),
            id: id(cask.token, Source::Homebrew, Kind::Application),
            registry: None,
            version: cask.version.unwrap_or_else(|| "?".to_owned()),
            installed: true,
            newer: None,
            notes,
            needed_by: 0,
        });
    }
    Ok(rows)
}

/// Adds the newer versions of Homebrew's, and those that are not installed from here.
fn newer(ferro: &Ferro, rows: &mut [Row]) -> Result<(), Error> {
    let find = |rows: &mut [Row], kind, name: &str| {
        let mut rows = rows.iter();
        rows.position(|row| row.id.kind == kind && row.id.name == name)
    };
    for package in ferro.brew_outdated()? {
        // The last one compiled for Intel Macs has a newer version, and none to go to.
        if let Some(at) = find(rows, Kind::Package, &package.name)
            && !package.last_intel
        {
            rows[at].newer = Some(package.available);
        }
    }
    // As far as it is known already: nothing waits for the taps here.
    for one in ferro.brew_elsewhere(&look_at_all(false))?.newer {
        let kind = match one.kind {
            ferro_core::Kind::Cask => Kind::Application,
            _ => Kind::Package,
        };
        if let Some(at) = find(rows, kind, &one.name) {
            rows[at].newer = Some(one.available);
        }
    }
    if rows.iter().all(|row| row.id.kind != Kind::Application) {
        return Ok(());
    }
    for cask in ferro.cask_outdated(false)? {
        let Some(at) = find(rows, Kind::Application, &cask.name) else {
            continue;
        };
        rows[at].newer = Some(cask.available);
        if cask.pinned {
            continue;
        }
        let names = std::slice::from_ref(&cask.name);
        let mode = ferro_core::homebrew::plan::Mode::Upgrade;
        if let Err(error) = ferro.cask_plan(names, mode, &CaskOptions::default()) {
            let command = format!("ferro upgrade homebrew/cask/{}", cask.name);
            let trouble = trouble::of(&error, None, &command);
            let text = match trouble.reason {
                Reason::Administrator => format!("needs the administrator: `{command}`"),
                Reason::Maker => format!("a program of its maker installs it: `{command}`"),
                _ => trouble.text,
            };
            rows[at].notes.push(note(What::Elsewhere, text));
        }
    }
    Ok(())
}

fn their_services(ferro: &Ferro) -> Result<Vec<Service>, Error> {
    let services = ferro.brew_services()?.into_iter().map(|service| Service {
        running: matches!(service.state, State::Running { .. } | State::Scheduled),
        id: id(service.name, Source::Homebrew, Kind::Package),
        version: service.version,
        state: service.state.to_string(),
    });
    Ok(services.collect())
}

/// Without any text, all the packages of FERRO's registries: Homebrew has thousands.
/// `fetched`: its catalog was just asked for.
fn search(ferro: &Ferro, text: &str, fetched: bool) -> Result<Found, Error> {
    let text = text.trim();
    let mut found = Found::default();
    let own = ferro.search(text, None)?;
    let mut names = HashMap::<String, usize>::new();
    for result in &own {
        let name = &result.found.formula.package.name;
        *names.entry(name.clone()).or_default() += 1;
    }
    for result in own {
        let retired = result.retired;
        let retired = retired.map(|retired| note(What::Leaving, retired.to_string()));
        let formula = result.found.formula.package;
        let registry = result.found.registry;
        let mut name = formula.name;
        // Several registries have one: the name alone is that of one of them, or of none.
        if names[&name] > 1
            && let Target::Package(spec) = Target::parse(&name)?
        {
            let found = ferro.registries().find(&spec);
            if !found.is_ok_and(|found| found.registry == registry) {
                name = format!("{registry}/{name}");
            }
        }
        found.rows.push(Row {
            id: id(name, Source::Ferro, Kind::Package),
            registry: (registry != OFFICIAL_REGISTRY).then_some(registry),
            version: formula.version,
            installed: result.installed.is_some(),
            newer: None,
            notes: retired.into_iter().collect(),
            about: formula.description,
            needed_by: 0,
        });
    }
    if text.is_empty() || !ferro.brew_enabled() {
        return Ok(found);
    }
    found.partial = !fetched && to_download(ferro);
    if let Err(error) = search_homebrew(ferro, text, &mut found)
        && !found.partial
    {
        let text = trouble::text(&error);
        let note = format!("Homebrew's packages are not searched: {text}");
        found.notes.push(note);
    }
    // The one that was named, wherever it is from.
    found
        .rows
        .sort_by_key(|row| !row.id.name.eq_ignore_ascii_case(text));
    Ok(found)
}

fn search_homebrew(ferro: &Ferro, text: &str, found: &mut Found) -> Result<(), Error> {
    let prefix = ferro.brew_place()?.prefix;
    let packages: BTreeSet<String> = prefix.names().into_iter().collect();
    let casks: BTreeSet<String> = ferro.cask_list()?.into_iter().map(|c| c.token).collect();
    let others = ferro.brew_not_compared()?;
    let mut add = |hits: Vec<Hit>, kind, installed: &BTreeSet<String>| {
        found.more |= hits.len() == MOST;
        found.rows.extend(hits.into_iter().map(|hit| {
            let last = hit.last.map(|day| {
                let how = format!("`ferro brew install --last-intel {}` installs it", hit.name);
                let text = format!("the last one compiled for Intel Macs ({day}): {how}");
                note(What::Leaving, text)
            });
            let retired = hit.retired.map(|r| note(What::Leaving, r.to_string()));
            let retired = last.or(retired);
            // Another one has its name here.
            let mut others = others.iter();
            let other = others.find(|other| {
                let cask = other.kind == ferro_core::Kind::Cask;
                other.another && other.name == hit.name && cask == (kind == Kind::Application)
            });
            let other = other.map(|other| {
                let text = format!("the {} that is installed is not this one: ", other.name);
                note(What::Unfollowed, text + &other.why)
            });
            Row {
                installed: installed.contains(&hit.name) && other.is_none(),
                id: id(hit.name, Source::Homebrew, kind),
                registry: None,
                version: hit.version,
                newer: None,
                notes: retired.into_iter().chain(other).collect(),
                about: hit.description,
                needed_by: 0,
            }
        }));
    };
    add(ferro.brew_search(text, MOST)?, Kind::Package, &packages);
    add(ferro.cask_search(text, MOST)?, Kind::Application, &casks);
    let named = |row: &Row| row.id.name.eq_ignore_ascii_case(text);
    if !found.rows.iter().any(named)
        && let Some(why) = ferro.brew_refused(text, true, true)
    {
        found.notes.push(format!("{text} is not offered: {why}"));
    }
    Ok(())
}
