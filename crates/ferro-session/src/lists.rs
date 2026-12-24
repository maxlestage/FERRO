//! What is installed, and what a search finds.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::sync::mpsc::{Receiver, Sender};

use ferro_config::Paths;
use ferro_core::homebrew::service::State;
use ferro_core::homebrew::{Fate, Hit};
use ferro_core::{CaskOptions, Error, Ferro, Stop, Target};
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

/// The thread that reads.
pub(crate) struct Reader {
    pub(crate) paths: Paths,
    pub(crate) stop: Stop,
    pub(crate) to: Sender<Tell>,
}

impl Reader {
    pub(crate) fn run(&self, asked: &Receiver<Read>) {
        while let Ok(first) = asked.recv() {
            // Of what was asked meanwhile, only the last is still wanted.
            let (mut lists, mut search) = (false, None);
            for read in std::iter::once(first).chain(asked.try_iter()) {
                match read {
                    Read::Lists => lists = true,
                    Read::Search { number, text } => search = Some((number, text)),
                }
            }
            if let Some((number, text)) = search {
                let mut found = self.open().and_then(|ferro| self::search(&ferro, &text));
                if let Ok(found) = &mut found {
                    found.number = number;
                }
                let found = found.unwrap_or_else(|error| Found {
                    number,
                    notes: vec![trouble::text(&error)],
                    ..Found::default()
                });
                self.tell(Tell::Found(found));
            }
            if lists && let Err(error) = self.lists() {
                let text = trouble::text(&error);
                self.tell(Tell::Warning(format!("the lists are as before: {text}")));
            }
        }
    }

    fn tell(&self, tell: Tell) {
        let _ = self.to.send(tell);
    }

    fn open(&self) -> Result<Ferro, Error> {
        let mut ferro = Ferro::open(self.paths.clone())?;
        ferro.set_stop(self.stop.clone());
        Ok(ferro)
    }

    fn lists(&self) -> Result<(), Error> {
        let ferro = self.open()?;
        for warning in ferro.registries().warnings() {
            self.tell(Tell::Warning(warning.replace('\n', " ")));
        }
        let mut lists = Lists {
            installed: own(&ferro)?,
            services: own_services(&ferro)?,
            homebrew: homebrew(&ferro)?,
            complete: true,
        };
        if matches!(lists.homebrew, Homebrew::Followed { .. }) {
            let theirs = theirs(&ferro)?;
            let at = lists.installed.len();
            lists.installed.extend(theirs);
            lists.services.extend(their_services(&ferro)?);
            // Its catalog may have to be downloaded: what is there is told already.
            lists.complete = false;
            self.tell(Tell::Lists(lists.clone()));
            if let Err(error) = newer(&ferro, &mut lists.installed[at..]) {
                let text = trouble::text(&error);
                self.tell(Tell::Warning(format!(
                    "Homebrew's newer versions are not known: {text}"
                )));
            }
            lists.complete = true;
        }
        self.tell(Tell::Lists(lists));
        Ok(())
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
        let name = package.keg.name;
        let mut notes = notes
            .remove(&(Kind::Package, name.clone()))
            .unwrap_or_default();
        if let Some(version) = &package.pinned {
            notes.push(pinned(&name, version));
        }
        let known = index.as_ref().and_then(|index| index.get(&name).ok()?);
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
        let known = index
            .as_ref()
            .and_then(|index| index.cask(&cask.token).ok()?);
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
        if let Some(at) = find(rows, Kind::Package, &package.name) {
            rows[at].newer = Some(package.available);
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
fn search(ferro: &Ferro, text: &str) -> Result<Found, Error> {
    let text = text.trim();
    let mut found = Found::default();
    let own = ferro.search(text, None)?;
    let mut names = HashMap::<String, usize>::new();
    for result in &own {
        let name = &result.found.formula.package.name;
        *names.entry(name.clone()).or_default() += 1;
    }
    for result in own {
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
            notes: Vec::new(),
            about: formula.description,
            needed_by: 0,
        });
    }
    if text.is_empty() || !ferro.brew_enabled() {
        return Ok(found);
    }
    if let Err(error) = search_homebrew(ferro, text, &mut found) {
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
    let mut add = |hits: Vec<Hit>, kind, installed: &BTreeSet<String>| {
        found.more |= hits.len() == MOST;
        found.rows.extend(hits.into_iter().map(|hit| {
            let retired = hit.retired.map(|r| note(What::Leaving, r.to_string()));
            Row {
                installed: installed.contains(&hit.name),
                id: id(hit.name, Source::Homebrew, kind),
                registry: None,
                version: hit.version,
                newer: None,
                notes: retired.into_iter().collect(),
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
