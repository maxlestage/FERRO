//! What a mirror is to have, found without changing it.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use ferro_brew::runtime::{self, Needs};
use ferro_brew::{BrewError, CaskSystem, Index, Lookup, Prefix, Tag, cask, plan as brewplan};
use ferro_config::Attestations;
use ferro_db::Database;
use ferro_downloader::{DownloadError, Downloader, Mirror};
use ferro_model::{PackageSpec, Platform, Version};
use ferro_registry::{Catalog, OFFICIAL_REGISTRY, RegistrySet};
use ferro_security::Sha256Hex;
use serde::Serialize;

use super::{
    Asked, Counted, DOCUMENT, Document, LARGEST, LeftOut, Maker, MirrorPackage, MirrorSystem,
    Named, OfficialThere, Piece, Work, document_in, expired, files_in, fill, io_error, refused,
    whole,
};
use crate::brew::made_on;
use crate::catalog::{self, ARCHIVE, Publisher};
use crate::{Asker, Error, Ferro, InstallOptions, Published, Target, today};

/// What to put in a mirror.
#[derive(Clone, Debug, Default)]
pub struct MirrorAsk {
    /// It must not exist yet; otherwise it must, and this is added to what was asked of it.
    pub create: bool,
    /// None, for a new one: what is installed.
    pub packages: Vec<String>,
    /// None, for a new one: this one.
    pub systems: Vec<String>,
    /// Those it is no longer for: what only they needed goes away.
    pub without: Vec<String>,
}

/// What making a mirror, or bringing it up to date, comes to.
#[derive(Debug, Serialize)]
pub struct MirrorPlan {
    pub directory: PathBuf,
    pub systems: Vec<MirrorSystem>,
    /// Files that are there already.
    pub there: Counted,
    pub download: Counted,
    /// Files that nothing asked for needs any more.
    pub unneeded: Counted,
    /// The systems it is no longer for.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub without: Vec<String>,
    /// What only they needed, which goes whatever else is there to do.
    pub leaving: Counted,
    /// The bytes that can still be written there, when it is known.
    pub room: Option<u64>,
    pub notes: Vec<String>,
    /// What was asked for the last time, and no longer is: it is not installed here now.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub dropped: Vec<String>,
    /// Why nothing is removed this time, whatever is asked: files that seem to be of no use may
    /// be the last there are.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub uncertain: Vec<String>,
    /// What could not be had already, and the next time may.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub missed: Vec<LeftOut>,
    #[serde(skip)]
    pub(super) asked: Asked,
    /// What the mirror said then.
    #[serde(skip)]
    pub(super) before: Option<Document>,
    /// The systems of each file, as far as they are known.
    #[serde(skip)]
    pub(super) known: BTreeMap<String, Vec<String>>,
    /// The files to remove, by their name in the mirror: what announces others first.
    #[serde(skip)]
    pub(super) going: Vec<String>,
    #[serde(skip)]
    pub(super) pieces: Vec<Piece>,
    /// Catalogs, by their name in the mirror: put there once their files are.
    #[serde(skip)]
    pub(super) catalogs: Vec<Named>,
    #[serde(skip)]
    pub(super) official: Option<OfficialThere>,
    #[serde(skip)]
    pub(super) binaries: Vec<Binary>,
    /// The catalogs, until this goes.
    #[serde(skip)]
    _work: Work,
}

/// FERRO, as it is published for a system.
#[derive(Debug)]
pub(super) struct Binary {
    pub published: Published,
    /// What announces it, as it is published.
    pub text: Vec<u8>,
    /// The mirror has this one already.
    pub there: bool,
}

/// What is asked for, sorted by where it comes from.
#[derive(Debug, Default)]
struct Names {
    ferro: Vec<PackageSpec>,
    formulas: Vec<String>,
    casks: Vec<String>,
}

impl Names {
    fn of(asked: &[String]) -> Result<Names, Error> {
        let mut names = Names::default();
        for name in asked {
            if let Some(token) = name.strip_prefix("homebrew/cask/") {
                names.casks.push(token.to_owned());
            } else if let Some(name) = name.strip_prefix("homebrew/") {
                names.formulas.push(name.to_owned());
            } else {
                names.ferro.push(PackageSpec::parse(name)?);
            }
        }
        Ok(names)
    }

    fn homebrew(&self) -> bool {
        !self.formulas.is_empty() || !self.casks.is_empty()
    }
}

/// The files to have, each once.
#[derive(Default)]
struct Pieces {
    all: Vec<Piece>,
    known: BTreeSet<String>,
}

impl Pieces {
    /// Returns its digest.
    fn add(&mut self, piece: Piece) -> String {
        let digest = piece.digest.to_string();
        if self.known.insert(digest.clone()) {
            self.all.push(piece);
        }
        digest
    }
}

/// What there is to say of a plan.
#[derive(Debug, Default)]
struct Told {
    notes: Vec<String>,
    uncertain: Vec<String>,
    missed: Vec<LeftOut>,
}

/// Where a system is described from.
struct Ground<'a> {
    downloader: &'a Downloader,
    /// Who has what FERRO publishes.
    askers: &'a [Asker],
    directory: &'a Path,
    work: &'a Path,
}

impl Ferro {
    /// The mirror to make the one in `directory` from, if there is another one: never itself.
    pub(super) fn mirror_from(&self, directory: &Path) -> Result<Option<Mirror>, Error> {
        let real = |path: &Path| path.canonicalize().unwrap_or_else(|_| path.to_path_buf());
        let own = &self.config.download.mirror;
        let itself = match own.contains("://") {
            false => !own.is_empty() && real(Path::new(own)) == real(directory),
            // The same one behind an address says the same of itself.
            true => {
                let file = format!("mirror-{}.json", std::process::id());
                let file = self.paths.tmp().join(file);
                let said = self.downloader()?.from_mirror(DOCUMENT, LARGEST, &file)?;
                let said = said.and_then(|_| super::content(&file).ok());
                let _ = std::fs::remove_file(&file);
                said.is_some() && said == super::content(&directory.join(DOCUMENT)).ok()
            }
        };
        if !itself {
            return Ok(self.mirror());
        }
        if self.config.download.mirror_only {
            return Err(refused(
                "nothing but this very mirror may be asked: `ferro config set \
                 download.mirror_only false` lets the network be used",
            ));
        }
        Ok(None)
    }

    /// What to do for the mirror in `directory` to have what `ask` says. Nothing is written
    /// there, and only catalogs are downloaded.
    pub fn mirror_plan(&self, directory: &Path, ask: &MirrorAsk) -> Result<MirrorPlan, Error> {
        self.mirror_plan_by(directory, ask, &Publisher::of_ferro())
    }

    pub(crate) fn mirror_plan_by(
        &self,
        directory: &Path,
        ask: &MirrorAsk,
        publisher: &Publisher,
    ) -> Result<MirrorPlan, Error> {
        let directory = whole(directory)?;
        let before = document_in(&directory)?;
        let shown = directory.display();
        match (&before, ask.create) {
            (Some(_), true) => {
                return Err(refused(format!(
                    "there is one in {shown} already: `ferro mirror update {shown}` brings it up \
                     to date, or finishes it"
                )));
            }
            (None, false) => {
                return Err(refused(format!(
                    "there is none in {shown}: `ferro mirror create {shown}` makes one"
                )));
            }
            (None, true) => is_free(&directory)?,
            (Some(_), false) => {}
        }
        let from = self.mirror_from(&directory)?;
        let downloader = self.downloader()?.with_mirror(from.clone());
        let askers = self.askers(self.patience(), from)?;
        let work = format!("mirror-{}", std::process::id());
        let work = Work::new(self.paths.tmp().join(work))?;
        let mut told = Told::default();

        let mut asked = before.clone().map(|b| b.asked).unwrap_or_default();
        asked.installed |= ask.create && ask.packages.is_empty();
        let tags = self.mirror_systems(&mut asked, ask, before.as_ref())?;
        for name in self.mirror_names(&ask.packages)? {
            if !asked.packages.contains(&name) {
                asked.packages.push(name);
            }
        }
        let mut wanted = asked.packages.clone();
        let mut aside = Vec::new();
        if asked.installed {
            wanted.extend(self.mirror_installed(&mut aside)?);
            wanted.sort();
            wanted.dedup();
        }
        if wanted.is_empty() {
            return Err(refused(
                "nothing is installed here: name the packages it is to have",
            ));
        }
        let names = Names::of(&wanted)?;
        if names.homebrew() && !self.brew_enabled() {
            return Err(Error::HomebrewDisabled);
        }

        let ground = Ground {
            downloader: &downloader,
            askers: &askers,
            directory: &directory,
            work: &work.0,
        };
        let mut catalogs = Vec::new();
        let (catalog, official) =
            self.mirror_official(&ground, publisher, &mut catalogs, &mut told);
        let (mut pieces, mut systems) = (Pieces::default(), Vec::new());
        for tag in &tags {
            let mut system = MirrorSystem {
                system: tag.to_string(),
                ..MirrorSystem::default()
            };
            if !names.ferro.is_empty() {
                let registries = self.mirror_registries(catalog.as_ref())?;
                let platform = tag.platform();
                let fresh = self.mirror_fresh(registries, platform)?;
                fresh.mirror_own(&names.ferro, &mut system, &mut pieces, &mut told.notes);
            }
            if names.homebrew() {
                self.mirror_brew(
                    &ground,
                    tag,
                    &names,
                    &mut system,
                    &mut pieces,
                    (&mut catalogs, &mut told),
                )?;
                if ask.create
                    && tag.is_linux()
                    && !system.packages.iter().any(|p| p.name == "homebrew/gcc")
                {
                    let note = "on a Linux whose C library is older than the one Homebrew \
                                compiles with, its packages also need homebrew/glibc and \
                                homebrew/gcc: name them if you have such a system";
                    told.notes.push(note.to_owned());
                }
            }
            system.left_out.extend(aside.iter().cloned());
            systems.push(system);
        }
        if ask.create
            && systems.iter().all(|system| system.packages.is_empty())
            && let Some(none) = systems.iter().find(|system| system.without)
        {
            return Err(refused(format!(
                "there is nothing to put in it: {}",
                none.left_out.first().map_or("", |left| &left.why)
            )));
        }

        let mut platforms: Vec<Platform> = Vec::new();
        for platform in tags.iter().map(Tag::platform) {
            if !platforms.contains(&platform) {
                platforms.push(platform);
            }
        }
        let mut binaries = Vec::new();
        for platform in platforms {
            let read = self.mirror_binary(&ground, platform, publisher, &mut told);
            let of = tags.iter().zip(&mut systems);
            let of = of.filter(|(tag, _)| tag.platform() == platform);
            match read {
                Ok((version, binary)) => {
                    of.for_each(|(_, system)| system.ferro = Some(version.clone()));
                    binaries.extend(binary);
                }
                Err(left) => of.for_each(|(_, system)| system.left_out.push(left.clone())),
            }
        }
        wanted.extend(aside.into_iter().map(|left| left.name));
        let dropped = compared(before.as_ref(), &wanted, &mut systems);
        for left in systems.iter().flat_map(|system| &system.left_out) {
            if left.older {
                told.uncertain
                    .push(format!("{} is no longer to be had", left.name));
            }
        }
        let mut said = BTreeSet::new();
        told.notes.retain(|note| said.insert(note.clone()));
        told.uncertain.retain(|why| said.insert(why.clone()));

        let there: BTreeMap<String, u64> = files_in(&directory)
            .into_iter()
            .map(|(digest, _, bytes)| (digest.to_string(), bytes))
            .collect();
        let sure = told.uncertain.is_empty() && told.missed.is_empty();
        let known = attributed(before.as_ref(), &systems, &pieces.all, &there, sure);
        let (without, going) = before.as_ref().map_or_else(Default::default, |before| {
            let gone = before.systems().filter(|it| !asked.systems.contains(it));
            let gone: BTreeSet<&String> = gone.collect();
            let going = match gone.is_empty() {
                true => Vec::new(),
                false => left_behind(
                    &directory,
                    &gone,
                    &asked.systems,
                    &tags,
                    &known,
                    &pieces.known,
                ),
            };
            (gone.into_iter().cloned().collect::<Vec<_>>(), going)
        });
        told.notes.extend(not_ours(&directory, &without, &tags));

        let mut plan = MirrorPlan {
            room: ferro_platform::room(existing(&directory)),
            directory,
            systems,
            there: Counted::default(),
            download: Counted::default(),
            unneeded: Counted::default(),
            without,
            leaving: Counted::default(),
            notes: told.notes,
            dropped,
            uncertain: told.uncertain,
            missed: told.missed,
            asked,
            before,
            known,
            going,
            pieces: pieces.all,
            catalogs,
            official,
            binaries,
            _work: work,
        };
        self.mirror_weigh(&mut plan, &there, &downloader);
        Ok(plan)
    }

    /// Counts what is there, what is to be downloaded and what is no longer needed.
    fn mirror_weigh(
        &self,
        plan: &mut MirrorPlan,
        there: &BTreeMap<String, u64>,
        downloader: &Downloader,
    ) {
        let mut missing = Vec::new();
        for piece in &plan.pieces {
            match there.get(piece.digest.as_str()) {
                Some(bytes) => plan.there.add(Some(*bytes)),
                None => missing.push((piece.url.clone(), piece.headers.clone())),
            }
        }
        for Binary {
            published, there, ..
        } in &plan.binaries
        {
            if !there {
                let url = format!("{}/{}", published.source, published.archive);
                missing.push((url, Vec::new()));
            }
        }
        // Each is one question: more of them than files that are prepared together.
        let parallel = (self.config.download.parallel as usize).saturating_mul(4);
        for bytes in downloader.sizes(missing, parallel) {
            plan.download.add(bytes);
        }
        let needed: BTreeSet<&str> = plan.pieces.iter().map(|p| p.digest.as_str()).collect();
        for name in &plan.going {
            let there = std::fs::symlink_metadata(plan.directory.join(name));
            if !is_attestation(name)
                && let Ok(there) = there
            {
                plan.leaving.add(Some(there.len()));
            }
        }
        let going: BTreeSet<&str> = (plan.going.iter())
            .filter_map(|name| name.rsplit('/').next())
            .collect();
        let mut unknown = 0;
        for (digest, bytes) in there {
            if !needed.contains(digest.as_str()) && !going.contains(digest.as_str()) {
                plan.unneeded.add(Some(*bytes));
                unknown += usize::from(!plan.known.contains_key(digest));
            }
        }
        if !plan.without.is_empty() && unknown > 0 {
            plan.notes.push(format!(
                "which systems {unknown} of its files are for is not known, as a FERRO of before \
                 brought them: some may be for {} alone, and only `--prune` removes them",
                plan.without.join(", ")
            ));
        }
    }

    /// The systems of a mirror, with those named now, and without those that are taken away.
    fn mirror_systems(
        &self,
        asked: &mut Asked,
        ask: &MirrorAsk,
        before: Option<&Document>,
    ) -> Result<Vec<Tag>, Error> {
        for name in &ask.systems {
            if Tag::parse(name).is_none() {
                let all: Vec<String> = Tag::all().map(|tag| tag.to_string()).collect();
                return Err(refused(format!(
                    "`{name}` is not a system: they are {}",
                    all.join(", ")
                )));
            }
            if !asked.systems.contains(name) {
                asked.systems.push(name.clone());
            }
        }
        for name in &ask.without {
            if ask.systems.contains(name) {
                return Err(refused(format!("`{name}` is both to add and to take away")));
            }
            // Taken away already, by one that did not finish: its files may be there.
            let had = before.is_some_and(|before| before.systems().any(|it| it == name));
            if !had && !asked.systems.contains(name) {
                return Err(refused(format!(
                    "it is not for `{name}`: it is for {}",
                    asked.systems.join(", ")
                )));
            }
            asked.systems.retain(|system| system != name);
        }
        if asked.systems.is_empty() && !ask.without.is_empty() {
            return Err(refused(
                "it would be for no system: remove its directory instead, or name another one with \
                 `--system`",
            ));
        }
        if asked.systems.is_empty() {
            let here = Tag::of(self.platform, self.macos_version().as_deref());
            let here = here.ok_or(Error::NoHomebrew)?;
            asked.systems.push(here.to_string());
        }
        let read = |name: &String| {
            Tag::parse(name).ok_or_else(|| {
                refused(format!(
                    "it is for `{name}`, a system this FERRO does not know"
                ))
            })
        };
        asked.systems.iter().map(read).collect()
    }

    /// The whole names of what the user asks for, as a machine that has nothing yet takes
    /// them: from FERRO's registries first.
    fn mirror_names(&self, texts: &[String]) -> Result<Vec<String>, Error> {
        let mut names = Vec::new();
        for text in texts {
            if text.ends_with(".toml") {
                return Err(refused(format!(
                    "{text} is a file: a mirror has the packages of registries"
                )));
            }
            let own = PackageSpec::parse(text).map_err(Error::from);
            let own = own.map(|spec| self.registries.line_of(&spec).unwrap_or(spec));
            let own = own.and_then(|spec| Ok((self.registries.find(&spec)?, spec)));
            let name = match own {
                Ok((found, spec)) if !text.starts_with("homebrew/") => PackageSpec {
                    registry: Some(found.registry),
                    ..spec
                }
                .to_string(),
                own => {
                    let elsewhere = text.contains('/') && !text.starts_with("homebrew/");
                    let theirs = match elsewhere || !self.brew_enabled() {
                        true => None,
                        false => Some(self.mirror_name_at_homebrew(text)),
                    };
                    match (theirs, own) {
                        (Some(Ok(name)), _) => name,
                        // FERRO's has the package, in other versions: they are named.
                        (Some(Err(_)), Err(error)) if is_another_version(&error) => {
                            return Err(error);
                        }
                        (Some(Err(error)), _) | (None, Err(error)) => return Err(error),
                        // `homebrew/…`, which no registry of FERRO is called.
                        (None, Ok(_)) => return Err(Error::HomebrewDisabled),
                    }
                }
            };
            names.push(name);
        }
        Ok(names)
    }

    fn mirror_name_at_homebrew(&self, text: &str) -> Result<String, Error> {
        let index = self.brew_index()?;
        let cask = |token: &str| -> Result<String, Error> {
            let token = Ferro::cask_entry(&index, token)?.token;
            Ok(format!("homebrew/cask/{token}"))
        };
        if let Some(token) = text.strip_prefix("homebrew/cask/") {
            return cask(token);
        }
        let name = text.strip_prefix("homebrew/").unwrap_or(text);
        let name = name.strip_prefix("core/").unwrap_or(name);
        match index.resolve(name)? {
            Lookup::Formula(formula) | Lookup::Renamed { formula, .. } => {
                Ok(format!("homebrew/{}", formula.name))
            }
            Lookup::Cask(token) => cask(&token),
            Lookup::Unknown => cask(name),
        }
    }

    /// The whole names of what the user installed here. `aside`: those a mirror cannot have.
    fn mirror_installed(&self, aside: &mut Vec<LeftOut>) -> Result<Vec<String>, Error> {
        let mut names = Vec::new();
        for package in self.db.all_installed()?.into_iter().filter(|p| p.explicit) {
            if self
                .registries
                .registries()
                .iter()
                .any(|(name, _)| *name == package.registry)
            {
                names.push(format!("{}/{}", package.registry, package.name));
            } else {
                let name = format!("{}/{}", package.registry, package.name);
                let why = format!("it comes from no registry (`{}`)", package.registry);
                aside.push(LeftOut::new(name, why));
            }
        }
        if !self.brew_enabled() {
            return Ok(names);
        }
        for here in self.brew_list()? {
            if !here.receipt.on_request() {
                continue;
            }
            if brewplan::is_published(&here) {
                names.push(format!("homebrew/{}", here.keg.name));
            } else {
                let name = format!("homebrew/{}", here.keg.name);
                aside.push(LeftOut::new(name, brewplan::why_other(&here)));
            }
        }
        for here in self.cask_list()?.into_iter().filter(|here| here.on_request) {
            if here.is_published() {
                names.push(format!("homebrew/cask/{}", here.token));
            } else {
                aside.push(LeftOut::new(
                    format!("homebrew/cask/{}", here.token),
                    "it does not come from Homebrew's own catalog",
                ));
            }
        }
        Ok(names)
    }

    // ----- FERRO's own packages ----------------------------------------------------------

    /// The official catalog published now, which goes in the mirror with what it says: the one
    /// a new machine is to follow. When there is none to have, the one of the mirror stays, and
    /// says what the packages are; else the one in use here does.
    fn mirror_official(
        &self,
        ground: &Ground<'_>,
        publisher: &Publisher,
        catalogs: &mut Vec<Named>,
        told: &mut Told,
    ) -> (Option<Catalog>, Option<OfficialThere>) {
        let there = fill::official_in(ground.directory, publisher);
        let newest = there.as_ref().map_or(0, |there| there.header.version);
        let here = self.official().version.unwrap_or(publisher.embedded);
        let received = match self.mirror_latest(ground, publisher, told) {
            None => None,
            Some(received) if received.catalog.header.version >= here.max(newest) => Some(received),
            Some(_) => {
                told.uncertain
                    .push("the official catalog published now is an older one".to_owned());
                told.notes.push(
                    "the official catalog published now is older than the one here: it is not taken"
                        .to_owned(),
                );
                None
            }
        };
        let Some(received) = received else {
            return match there {
                Ok(there) => {
                    let official = OfficialThere::of(&there);
                    told.notes.push(format!(
                        "FERRO's catalog stays the one that is there, the {}, of {}",
                        official.version, there.header.created
                    ));
                    let over = expired(&official);
                    // No machine takes that one, so it does not say what they need.
                    let used = over.is_none().then_some(there);
                    told.notes.extend(over);
                    (used, Some(official))
                }
                Err(_) => (None, None),
            };
        };
        let header = &received.catalog.header;
        let there = OfficialThere::of(&received.catalog);
        let digest = ferro_security::hash_reader(&*received.archive).ok();
        let announced = serde_json::json!({
            "version": header.version,
            "sha256": digest.as_ref().map(Sha256Hex::as_str),
            "created": header.created,
            "expires": header.expires,
        });
        // What announces it goes last.
        for (name, content) in [
            (ARCHIVE.to_owned(), received.archive),
            (format!("{ARCHIVE}.sigstore.json"), received.bundle),
            (
                format!("{ARCHIVE}.json"),
                announced.to_string().into_bytes(),
            ),
        ] {
            catalogs.push((format!("{}/{name}", super::FERRO), content));
        }
        (Some(received.catalog), Some(there))
    }

    /// The newest catalog of those that are published, if one can be had.
    fn mirror_latest(
        &self,
        ground: &Ground<'_>,
        publisher: &Publisher,
        told: &mut Told,
    ) -> Option<catalog::Received> {
        if !catalog::wanted(self.config.registry.official, publisher.embedded) {
            return None;
        }
        let mut problems = Vec::new();
        for asker in ground.askers {
            let published = catalog::published(&asker.downloader, publisher, ground.work);
            let published = published.unwrap_or_else(|problem| {
                problems.push(problem);
                Vec::new()
            });
            for announced in published {
                match catalog::received(asker, &announced, publisher, ground.work) {
                    Ok(received) => return Some(received),
                    Err(problem) => problems.push(problem),
                }
            }
        }
        let why = match problems.is_empty() {
            true => "none is published".to_owned(),
            false => problems.join("; "),
        };
        told.uncertain
            .push("the official catalog of today could not be had".to_owned());
        told.notes
            .push(format!("the official catalog is not taken: {why}"));
        if !problems.is_empty() {
            let name = "the official catalog of today";
            told.missed.push(LeftOut::new(name, why));
        }
        None
    }

    /// The registries here, with this official catalog.
    fn mirror_registries(&self, catalog: Option<&Catalog>) -> Result<RegistrySet, Error> {
        let load = match catalog {
            // The embedded one is the same.
            Some(it) if it.header.version == ferro_registry::EMBEDDED_VERSION => (None, None),
            Some(it) => (Some(it.clone()), None),
            None => catalog::load(&self.paths, &self.config),
        };
        crate::load_registries_with(&self.paths, &self.config, &self.db, load)
    }

    /// A FERRO that has nothing installed, on `platform`.
    fn mirror_fresh(&self, registries: RegistrySet, platform: Platform) -> Result<Ferro, Error> {
        let mut config = self.config.clone();
        config.security.attestations = Attestations::Check;
        let db = Database::in_memory()?;
        Ok(Ferro {
            registries,
            stop: self.stop.clone(),
            ..Ferro::bare(self.paths.clone(), config, db, platform)
        })
    }

    /// The files of packages of FERRO's registries, on the platform of this one.
    fn mirror_own(
        &self,
        specs: &[PackageSpec],
        system: &mut MirrorSystem,
        pieces: &mut Pieces,
        notes: &mut Vec<String>,
    ) {
        for spec in specs {
            match self.mirror_package(spec, pieces, notes) {
                Ok(package) => system.packages.push(package),
                Err(error) => {
                    let left = LeftOut::new(spec.to_string(), error.to_string());
                    system.left_out.push(left);
                }
            }
        }
    }

    fn mirror_package(
        &self,
        spec: &PackageSpec,
        pieces: &mut Pieces,
        notes: &mut Vec<String>,
    ) -> Result<MirrorPackage, Error> {
        let target = Target::Package(spec.clone());
        let plan = self.plan_install(&[target], InstallOptions::default())?;
        let mut files = Vec::new();
        let mut version = String::new();
        for step in &plan.steps {
            let package = &step.formula.package;
            if step.explicit {
                version.clone_from(&package.version);
            }
            let (url, sha256, declared) =
                crate::attest::artifact_of(self, &step.formula, step.build).ok_or_else(|| {
                    Error::NotBuildable {
                        name: package.name.clone(),
                    }
                })?;
            let digest = Sha256Hex::parse(&sha256).map_err(ferro_installer::InstallError::from)?;
            files.push(pieces.add(Piece {
                digest,
                url,
                headers: Vec::new(),
                of: format!("{} {}", package.name, package.version),
                attested: Some(Maker::Project(Box::new(step.formula.clone()), declared)),
                cask: None,
            }));
            let cargo = step.formula.build.as_ref().filter(|_| step.build);
            if cargo.is_some_and(|build| build.system == "cargo") {
                notes.push(format!(
                    "{} is built with Cargo, which downloads its dependencies by itself: they are \
                     not in the mirror",
                    package.name
                ));
            }
            if step.registry != OFFICIAL_REGISTRY {
                notes.push(format!(
                    "the registry `{}` itself is not in the mirror: a new machine needs it too",
                    step.registry
                ));
            }
        }
        for name in &plan.missing_dependencies {
            notes.push(format!(
                "{spec} needs {name}, which no registry has: it is not in the mirror"
            ));
        }
        Ok(MirrorPackage {
            name: spec.to_string(),
            version,
            files,
        })
    }

    /// The version of FERRO the mirror is to have for `platform`, and what is published of it
    /// when that is the one. The error: there will be none.
    fn mirror_binary(
        &self,
        ground: &Ground<'_>,
        platform: Platform,
        publisher: &Publisher,
        told: &mut Told,
    ) -> Result<(String, Option<Binary>), LeftOut> {
        let archive = crate::selfupdate::archive_of(platform);
        let there = fill::ferro_in(ground.directory, &archive, publisher);
        let version = |published: &Published| Version::parse(&published.version).ok();
        let (why, answered) = match self.mirror_published(ground, &archive, publisher) {
            Ok((published, text)) => {
                let older = there.as_ref().is_ok_and(|there| {
                    there.sha256 != published.sha256 && version(there) > version(&published)
                });
                if !older {
                    let same = there.is_ok_and(|there| {
                        there.sha256 == published.sha256 && there.version == published.version
                    });
                    self.mirror_before(&published, told);
                    let binary = Binary {
                        text,
                        there: same,
                        published,
                    };
                    return Ok((binary.published.version.clone(), Some(binary)));
                }
                ("an older one is published now".to_owned(), true)
            }
            Err(refusal) => refusal,
        };
        let name = format!("FERRO itself for {platform}");
        let stays = there.map(|there| there.version);
        if !answered {
            told.uncertain
                .push(format!("{name} could not be had of today"));
            let why = match &stays {
                Ok(version) => format!("{why}. The {version} that is there stays"),
                Err(_) => why.clone(),
            };
            told.missed
                .push(LeftOut::new(format!("{name}, the one of today,"), why));
        } else if let Ok(version) = &stays {
            told.notes
                .push(format!("{name} stays the {version} that is there: {why}"));
        }
        stays
            .map(|version| (version, None))
            .map_err(|_| LeftOut::new(name, why))
    }

    /// What is published of FERRO, and as it is written. The error: why there is none, and
    /// whether that is the answer of all those who were asked.
    fn mirror_published(
        &self,
        ground: &Ground<'_>,
        archive: &str,
        publisher: &Publisher,
    ) -> Result<(Published, Vec<u8>), (String, bool)> {
        let mut problems = Vec::new();
        let mut answered = true;
        for asker in ground.askers {
            for base in &publisher.sources {
                let url = format!("{base}/{archive}.json");
                let to = ground.work.join("binary");
                let read = catalog::receive(&asker.downloader, &url, &to, 64 * 1024);
                let text = match read {
                    Ok(text) => text,
                    Err(error) => {
                        answered &= matches!(error, DownloadError::Status { status: 404, .. });
                        problems.push(error.to_string());
                        continue;
                    }
                };
                match serde_json::from_slice::<Published>(&text) {
                    Ok(published) if Sha256Hex::parse(&published.sha256).is_ok() => {
                        let published = Published {
                            sha256: published.sha256.to_ascii_lowercase(),
                            source: base.clone(),
                            archive: archive.to_owned(),
                            mirrored: asker.mirrored,
                            ..published
                        };
                        return Ok((published, text));
                    }
                    Ok(_) => problems.push(format!("{url}: its SHA-256 cannot be read")),
                    Err(error) => problems.push(format!("{url}: {error}")),
                }
                answered = false;
            }
        }
        Err((problems.join("; "), answered))
    }

    /// The first FERRO of a new machine may not know this mirror yet.
    fn mirror_before(&self, published: &Published, told: &mut Told) {
        let version = |text: &str| Version::parse(text).ok();
        if version(&published.version) < version(crate::VERSION) {
            told.notes.push(format!(
                "FERRO {} is the one published now, and this one is {}: if it does not know \
                 `download.mirror` yet, a machine that has nothing cannot begin with it. Update \
                 this mirror once a newer one is published",
                published.version,
                crate::VERSION
            ));
        }
    }

    // ----- Homebrew ----------------------------------------------------------------------

    /// The packages and applications of Homebrew for a system, with its catalog.
    fn mirror_brew(
        &self,
        ground: &Ground<'_>,
        tag: &Tag,
        names: &Names,
        system: &mut MirrorSystem,
        pieces: &mut Pieces,
        (catalogs, told): (&mut Vec<Named>, &mut Told),
    ) -> Result<(), Error> {
        let store = self.brew_store(tag);
        let api = &self.config.homebrew.api;
        let place = brew_catalog(tag);
        let there = super::content(&ground.directory.join(&place));
        let there = there
            .ok()
            .and_then(|it| store.signed(&it).ok().map(|catalog| (it, catalog)));
        let (document, catalog) =
            match (store.published(ground.downloader, api, ground.work), there) {
                // The one of the mirror is newer for a while after a publication.
                (Ok(Some(published)), Some(there))
                    if there.1.generated_at > published.1.generated_at =>
                {
                    there
                }
                (Ok(Some(published)), _) => published,
                (none, there) => {
                    let name = format!("Homebrew's catalog of today for {tag}");
                    let (why, gone) = match none {
                        Err(error) => (error.to_string(), false),
                        Ok(_) => ("it is no longer published".to_owned(), true),
                    };
                    told.uncertain.push(format!("{name} could not be had"));
                    if !gone {
                        told.missed.push(LeftOut::new(&*name, &*why));
                    }
                    let Some((document, catalog)) = there else {
                        let formulas = names.formulas.iter().map(|it| format!("homebrew/{it}"));
                        let casks = names.casks.iter().map(|it| format!("homebrew/cask/{it}"));
                        let why = format!("{name} could not be had: {why}");
                        let left = formulas.chain(casks);
                        system
                            .left_out
                            .extend(left.map(|name| LeftOut::new(name, &*why)));
                        system.without = true;
                        return Ok(());
                    };
                    // The very case a mirror is for: it goes on with what it has.
                    told.notes.push(format!(
                        "{name} could not be had ({why}): the one of the mirror serves, of {}",
                        ferro_model::format_date(catalog.generated_at)
                    ));
                    (document, catalog)
                }
            };
        let file = ground.work.join(format!("{tag}.db"));
        Index::write(&file, &catalog, tag)?;
        drop(catalog);
        let index = Index::open(&file, tag)?.ok_or(Error::NoHomebrew)?;
        system.homebrew = Some(made_on(&index));
        catalogs.push((place, document));

        // As in Homebrew's own place, where everything works: whether a package does in
        // another one is for the machine that installs it to say.
        let prefix = Prefix::new(Path::new(tag.default_prefix()));
        let today = today();
        let here = Tag::of(self.platform, self.macos_version().as_deref());
        let on = brewplan::System {
            prefix: &prefix,
            tag,
            needs: match here.as_ref() == Some(tag) {
                true => self.brew_lacks(),
                false => Needs::default(),
            },
            today: &today,
            command_line_tools: true,
            xcode: Some(String::new()),
            held: std::collections::HashMap::new(),
            moving: std::collections::HashMap::new(),
        };
        for name in &names.formulas {
            let asked = format!("homebrew/{name}");
            let found = match index.resolve(name) {
                Ok(Lookup::Formula(formula) | Lookup::Renamed { formula, .. }) => self
                    .mirror_formulas(&index, &on, std::slice::from_ref(&formula.name), pieces)
                    .map(|files| (formula.version, files)),
                Ok(Lookup::Cask(token)) => Err(BrewError::Cask { name: token }),
                Ok(Lookup::Unknown) => Err(BrewError::Missing {
                    name: name.clone(),
                    needed_by: None,
                }),
                Err(error) => Err(error),
            };
            system.put(asked, found);
        }
        // No application is installed there.
        let nowhere = Prefix::new(&ground.work.join("nowhere"));
        let machine = CaskSystem {
            linux: tag.is_linux(),
            macos: tag.macos().map(|major| (major, 0)),
            arm: tag.platform().arch == ferro_model::Arch::Aarch64,
            prefix: &nowhere,
            today: &today,
        };
        for token in &names.casks {
            let found = self.mirror_cask(&index, &on, &machine, token, (pieces, &mut told.notes));
            system.put(format!("homebrew/cask/{token}"), found);
        }
        Ok(())
    }

    /// The files of these packages and of all they need, or why one of them cannot be.
    fn mirror_formulas(
        &self,
        index: &Index,
        on: &brewplan::System<'_>,
        names: &[String],
        pieces: &mut Pieces,
    ) -> Result<Vec<String>, BrewError> {
        let order = runtime::implicit(index, &on.needs, index.closure(names)?)?;
        let mut all = Vec::new();
        for formula in &order {
            if let Some(refusal) = brewplan::refusal(formula, on) {
                return Err(refusal);
            }
            let url = formula.bottle_url(&self.config.homebrew.bottles);
            let digest = formula
                .bottle
                .as_ref()
                .map(|bottle| Sha256Hex::parse(&bottle.sha256));
            let (Some(url), Some(Ok(digest))) = (url, digest) else {
                return Err(BrewError::Bottle {
                    name: formula.name.clone(),
                    problem: "its digest cannot be read".to_owned(),
                });
            };
            all.push(Piece {
                digest,
                url,
                headers: Vec::new(),
                of: format!("{} {}", formula.name, formula.version),
                attested: Some(Maker::Homebrew(Box::new(formula.clone()), on.tag.clone())),
                cask: None,
            });
        }
        Ok(all.into_iter().map(|piece| pieces.add(piece)).collect())
    }

    fn mirror_cask(
        &self,
        index: &Index,
        on: &brewplan::System<'_>,
        machine: &CaskSystem<'_>,
        token: &str,
        (pieces, notes): (&mut Pieces, &mut Vec<String>),
    ) -> Result<(String, Vec<String>), BrewError> {
        let languages = crate::user_languages();
        let mut all = Vec::new();
        let mut needed = Vec::new();
        let mut version = String::new();
        for cask in cask::installable(index, token, machine)? {
            if let Some(language) = cask.language(&languages) {
                notes.push(format!(
                    "{} is published by language: it is in the mirror in that of this machine, \
                     `{language}`, and serves those who have the same",
                    cask.token
                ));
            }
            let cask = cask.localised(&languages)?;
            if let Some(refusal) = cask::refusal(&cask, machine) {
                return Err(refusal);
            }
            let unavailable = |reason: &str| BrewError::Unavailable {
                name: cask.token.clone(),
                reason: reason.to_owned(),
            };
            if cask.url_specs.branch.is_some() {
                return Err(unavailable(
                    "its files are taken from a repository as it is that day, without a digest \
                     that says which they are",
                ));
            }
            let digest = cask.sha256.as_deref().ok_or_else(|| {
                unavailable(
                    "Homebrew publishes no digest for it: nothing would say that what is in a \
                     mirror is the right file",
                )
            })?;
            let digest = Sha256Hex::parse(digest);
            let digest = digest.map_err(|_| unavailable("its digest cannot be read"))?;
            let url = cask.address();
            let url = url.ok_or_else(|| unavailable("it has no address"))?;
            let headers = crate::brewcask::headers(&cask).into_iter();
            all.push(Piece {
                digest,
                url,
                headers: headers
                    .map(|(name, value)| (name.to_owned(), value))
                    .collect(),
                of: format!("{} {}", cask.token, cask.version),
                attested: None,
                cask: Some(cask.container.and_then(|container| container.kind)),
            });
            needed.extend(cask.depends_on.formulas);
            version = cask.version;
        }
        let mut files = Vec::new();
        if !needed.is_empty() {
            files = self.mirror_formulas(index, on, &needed, pieces)?;
        }
        files.extend(all.into_iter().map(|piece| pieces.add(piece)));
        Ok((version, files))
    }
}

impl MirrorSystem {
    fn put(&mut self, name: String, found: Result<(String, Vec<String>), BrewError>) {
        match found {
            Ok((version, files)) => self.packages.push(MirrorPackage {
                name,
                version,
                files,
            }),
            Err(error) => self.left_out.push(LeftOut::new(name, error.to_string())),
        }
    }
}

impl OfficialThere {
    fn of(catalog: &Catalog) -> OfficialThere {
        OfficialThere {
            version: catalog.header.version,
            expires: catalog.header.expires.clone(),
        }
    }
}

/// Compares with what the mirror had: marks, among what is left out now, what it had once, and
/// returns what it had that is no longer wanted.
fn compared(
    before: Option<&Document>,
    wanted: &[String],
    systems: &mut [MirrorSystem],
) -> Vec<String> {
    let mut dropped = BTreeSet::new();
    let before = before.and_then(|before| before.made.as_ref());
    for system in before.iter().flat_map(|made| &made.systems) {
        let packages = system.packages.iter().map(|package| &package.name);
        let left = system.left_out.iter().filter(|left| left.older);
        for name in packages.chain(left.map(|left| &left.name)) {
            if !wanted.contains(name) && !name.starts_with("FERRO itself") {
                dropped.insert(name.clone());
            }
            let now = systems.iter_mut().filter(|now| now.system == system.system);
            for left in now.flat_map(|now| &mut now.left_out) {
                left.older |= left.name == *name;
            }
        }
    }
    dropped.into_iter().collect()
}

/// The systems each file is for, or was: what was known, with what this plan says. A file that a
/// FERRO of before brought is only known once every system the mirror had was looked at with it:
/// each needs it now, or another file for the same version of the same thing.
fn attributed(
    before: Option<&Document>,
    systems: &[MirrorSystem],
    pieces: &[Piece],
    there: &BTreeMap<String, u64>,
    sure: bool,
) -> BTreeMap<String, Vec<String>> {
    let mut known = before
        .map(|before| before.known.clone())
        .unwrap_or_default();
    let of: BTreeMap<&str, &str> = (pieces.iter())
        .map(|piece| (piece.digest.as_str(), piece.of.as_str()))
        .collect();
    let of = |digest: &String| of.get(digest.as_str()).copied().unwrap_or_default();
    let mut needed: BTreeMap<&String, Vec<String>> = BTreeMap::new();
    // What each system has, whatever its file is.
    let mut things = BTreeSet::new();
    for system in systems {
        for digest in system.packages.iter().flat_map(|package| &package.files) {
            things.insert((&system.system, of(digest)));
            let by = needed.entry(digest).or_default();
            if !by.contains(&system.system) {
                by.push(system.system.clone());
            }
        }
    }
    let all: BTreeSet<&String> = before.iter().flat_map(|before| before.systems()).collect();
    for (digest, by) in needed {
        let looked_at = || sure && all.iter().all(|it| things.contains(&(*it, of(digest))));
        if let Some(systems) = known.get_mut(digest) {
            let new = by.into_iter().filter(|it| !systems.contains(it));
            let new: Vec<String> = new.collect();
            systems.extend(new);
        } else if !there.contains_key(digest) || looked_at() {
            known.insert(digest.clone(), by);
        }
    }
    known
}

/// The files that only the systems that are `gone` needed: neither those of now (`needed`), nor
/// those of before that another one had too.
fn left_behind(
    directory: &Path,
    gone: &BTreeSet<&String>,
    asked: &[String],
    tags: &[Tag],
    known: &BTreeMap<String, Vec<String>>,
    needed: &BTreeSet<String>,
) -> Vec<String> {
    let platforms: BTreeSet<String> = tags.iter().map(archive_for).collect();
    let mut names = Vec::new();
    for system in gone {
        let archive = Tag::parse(system).map(|tag| archive_for(&tag));
        if let Some(archive) = archive.filter(|archive| !platforms.contains(archive)) {
            let endings = [".json", "", ".sigstore.json", ".sha256"];
            names.extend(endings.map(|ending| format!("{}/{archive}{ending}", super::FERRO)));
        }
        // Of a system this FERRO does not know too: its name leads nowhere else.
        if system
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_')
        {
            names.push(catalog_of(system));
        }
    }
    // Two systems have the same FERRO.
    let mut said = BTreeSet::new();
    names.retain(|name| said.insert(name.clone()));
    names.retain(|name| std::fs::symlink_metadata(directory.join(name)).is_ok());
    for (digest, systems) in known {
        let theirs = !systems.is_empty() && !systems.iter().any(|it| asked.contains(it));
        if let Ok(digest) = Sha256Hex::parse(digest)
            && theirs
            && !needed.contains(digest.as_str())
        {
            names.push(Mirror::attestation(digest.as_str()));
            names.push(Mirror::file(&digest));
        }
    }
    names
}

fn archive_for(tag: &Tag) -> String {
    crate::selfupdate::archive_of(tag.platform())
}

/// Said of a system this FERRO does not know, which is taken away: which FERRO is for it cannot
/// be told.
fn not_ours(directory: &Path, without: &[String], tags: &[Tag]) -> Option<String> {
    let strange: Vec<&str> = (without.iter())
        .filter(|system| Tag::parse(system).is_none())
        .map(String::as_str)
        .collect();
    if strange.is_empty() {
        return None;
    }
    let ours: BTreeSet<String> = Tag::all()
        .chain(tags.iter().cloned())
        .map(|it| archive_for(&it))
        .collect();
    let entries = std::fs::read_dir(directory.join(super::FERRO))
        .into_iter()
        .flatten()
        .flatten();
    let mut left: Vec<String> = entries
        .map(|entry| entry.file_name().to_string_lossy().into_owned())
        .filter(|name| {
            name.starts_with("ferro-") && name.ends_with(".tar.gz") && !ours.contains(name)
        })
        .map(|name| ferro_security::printable(&name, 100))
        .collect();
    left.sort();
    (!left.is_empty()).then(|| {
        format!(
            "this FERRO does not know {}: ferro/{} may be for it, and is for you to remove",
            strange.join(", "),
            left.join(", ferro/")
        )
    })
}

pub(super) fn is_attestation(name: &str) -> bool {
    name.starts_with("attestations/")
}

/// The name of the catalog of Homebrew in a mirror.
pub(super) fn brew_catalog(tag: &Tag) -> String {
    let url = ferro_brew::api::catalog_url(super::HOMEBREW, tag);
    url.trim_start_matches('/').to_owned()
}

/// The same, for the name of a system.
fn catalog_of(system: &str) -> String {
    format!("{}/internal/packages.{system}.jws.json", super::HOMEBREW)
}

/// Whether a new mirror can be made there: it would be hard to tell its files from others.
fn is_free(directory: &Path) -> Result<(), Error> {
    let entries = match std::fs::read_dir(directory) {
        Ok(entries) => entries,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(e) => return Err(io_error("read", directory)(e)),
    };
    // Hidden: what systems write by themselves on the disks they see.
    let other = entries.flatten().find(|entry| {
        let name = entry.file_name().to_string_lossy().into_owned();
        !name.starts_with('.') && name != super::LOCK
    });
    match other {
        Some(entry) => Err(refused(format!(
            "{} is not empty (there is {}): name a new directory",
            directory.display(),
            entry.file_name().display()
        ))),
        None => Ok(()),
    }
}

/// The nearest directory that exists.
fn existing(path: &Path) -> &Path {
    path.ancestors().find(|p| p.is_dir()).unwrap_or(path)
}

fn is_another_version(error: &Error) -> bool {
    matches!(
        error,
        Error::Registry(ferro_registry::RegistryError::NoSuchVersion { .. })
    )
}
