//! What a mirror is to have, found without changing it.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use ferro_brew::runtime::{self, Needs};
use ferro_brew::{BrewError, CaskSystem, Index, Lookup, Prefix, Tag, cask, plan as brewplan};
use ferro_config::Attestations;
use ferro_db::Database;
use ferro_downloader::Downloader;
use ferro_model::{PackageSpec, Platform};
use ferro_registry::{Catalog, OFFICIAL_REGISTRY, RegistrySet};
use ferro_security::Sha256Hex;
use serde::Serialize;

use super::{
    Asked, Counted, Document, LeftOut, MirrorPackage, MirrorSystem, OfficialThere, Piece, Work,
    document_in, files_in, io_error, refused, whole,
};
use crate::brew::made_on;
use crate::catalog::{self, ARCHIVE, Publisher};
use crate::{Error, Ferro, InstallOptions, Published, Target, today};

/// What to put in a mirror.
#[derive(Clone, Debug, Default)]
pub struct MirrorAsk {
    /// It must not exist yet; otherwise it must, and this is added to what was asked of it.
    pub create: bool,
    /// None, for a new one: what is installed.
    pub packages: Vec<String>,
    /// None, for a new one: this one.
    pub systems: Vec<String>,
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
    /// The bytes that can still be written there, when it is known.
    pub room: Option<u64>,
    pub notes: Vec<String>,
    #[serde(skip)]
    pub(super) asked: Asked,
    /// What the mirror said then.
    #[serde(skip)]
    pub(super) before: Option<Document>,
    #[serde(skip)]
    pub(super) pieces: Vec<Piece>,
    /// Catalogs, by their name in the mirror: put there once their files are.
    #[serde(skip)]
    pub(super) catalogs: Vec<(String, Vec<u8>)>,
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

/// Where a system is described from.
struct Ground<'a> {
    downloader: &'a Downloader,
    directory: &'a Path,
    work: &'a Path,
}

impl Ferro {
    /// Who downloads for the mirror in `directory`: never from itself.
    pub(super) fn mirror_downloader(&self, directory: &Path) -> Result<Downloader, Error> {
        let real = |path: &Path| path.canonicalize().unwrap_or_else(|_| path.to_path_buf());
        let own = &self.config.download.mirror;
        let itself = !own.is_empty() && real(Path::new(own)) == real(directory);
        let downloader = self.downloader()?;
        if !itself {
            return Ok(downloader);
        }
        if downloader.is_mirror_only() {
            return Err(refused(
                "nothing but this very mirror may be asked: `ferro config set \
                 download.mirror_only false` lets the network be used",
            ));
        }
        Ok(downloader.with_mirror(None))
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
        let downloader = self.mirror_downloader(&directory)?;
        let work = format!("mirror-{}", std::process::id());
        let work = Work::new(self.paths.tmp().join(work))?;
        let mut notes = Vec::new();

        let mut asked = before.clone().map(|b| b.asked).unwrap_or_default();
        asked.installed |= ask.create && ask.packages.is_empty();
        let tags = self.mirror_systems(&mut asked, &ask.systems)?;
        for name in self.mirror_names(&ask.packages)? {
            if !asked.packages.contains(&name) {
                asked.packages.push(name);
            }
        }
        let mut wanted = asked.packages.clone();
        if asked.installed {
            wanted.extend(self.mirror_installed(&mut notes)?);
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
            directory: &directory,
            work: &work.0,
        };
        let mut catalogs = Vec::new();
        let (catalog, official) =
            self.mirror_official(&ground, publisher, &mut catalogs, &mut notes);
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
                fresh.mirror_own(&names.ferro, &mut system, &mut pieces, &mut notes);
            }
            if names.homebrew() {
                self.mirror_brew(
                    &ground,
                    tag,
                    &names,
                    &mut system,
                    &mut pieces,
                    &mut catalogs,
                )?;
                if ask.create
                    && tag.is_linux()
                    && !system.packages.iter().any(|p| p.name == "homebrew/gcc")
                {
                    let note = "on a Linux whose C library is older than the one Homebrew \
                                compiles with, its packages also need homebrew/glibc and \
                                homebrew/gcc: name them if you have such a system";
                    notes.push(note.to_owned());
                }
            }
            systems.push(system);
        }
        notes.dedup();

        let mut platforms: Vec<Platform> = Vec::new();
        for platform in tags.iter().map(Tag::platform) {
            if !platforms.contains(&platform) {
                platforms.push(platform);
            }
        }
        let mut binaries = Vec::new();
        for platform in platforms {
            let read = self.mirror_binary(&ground, platform, publisher);
            let of = tags.iter().zip(&mut systems);
            let of = of.filter(|(tag, _)| tag.platform() == platform);
            match read {
                Ok(binary) => {
                    let version = &binary.published.version;
                    of.for_each(|(_, system)| system.ferro = Some(version.clone()));
                    binaries.push(binary);
                }
                Err(why) => {
                    let name = format!("FERRO itself for {platform}");
                    of.for_each(|(_, system)| {
                        system.left_out.push(LeftOut {
                            name: name.clone(),
                            why: why.clone(),
                        });
                    });
                }
            }
        }

        let mut plan = MirrorPlan {
            room: ferro_platform::room(existing(&directory)),
            directory,
            systems,
            there: Counted::default(),
            download: Counted::default(),
            unneeded: Counted::default(),
            notes,
            asked,
            before,
            pieces: pieces.all,
            catalogs,
            official,
            binaries,
            _work: work,
        };
        self.mirror_weigh(&mut plan, &downloader);
        Ok(plan)
    }

    /// Counts what is there, what is to be downloaded and what is no longer needed.
    fn mirror_weigh(&self, plan: &mut MirrorPlan, downloader: &Downloader) {
        let there: BTreeMap<String, u64> = files_in(&plan.directory)
            .into_iter()
            .map(|(digest, _, bytes)| (digest.to_string(), bytes))
            .collect();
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
        for (digest, bytes) in &there {
            if !needed.contains(digest.as_str()) {
                plan.unneeded.add(Some(*bytes));
            }
        }
    }

    /// The systems of a mirror, with those named now.
    fn mirror_systems(&self, asked: &mut Asked, named: &[String]) -> Result<Vec<Tag>, Error> {
        for name in named {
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
            let own = own.and_then(|spec| Ok((self.registries.find(&spec)?, spec)));
            let name = match own {
                Ok((found, spec)) if !text.starts_with("homebrew/") => PackageSpec {
                    registry: Some(found.registry),
                    ..spec
                }
                .to_string(),
                own => {
                    let elsewhere = text.contains('/') && !text.starts_with("homebrew/");
                    if let (Err(error), true) = (own, elsewhere || !self.brew_enabled()) {
                        return Err(error);
                    }
                    self.mirror_name_at_homebrew(text)?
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

    /// The whole names of what the user installed here.
    fn mirror_installed(&self, notes: &mut Vec<String>) -> Result<Vec<String>, Error> {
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
                notes.push(format!(
                    "{} is left out: it comes from no registry (`{}`)",
                    package.name, package.registry
                ));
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
                notes.push(format!(
                    "{} is left out: {}",
                    here.keg.name,
                    brewplan::why_other(&here)
                ));
            }
        }
        for here in self.cask_list()?.into_iter().filter(|here| here.on_request) {
            if here.is_published() {
                names.push(format!("homebrew/cask/{}", here.token));
            } else {
                notes.push(format!(
                    "{} is left out: it does not come from Homebrew's own catalog",
                    here.token
                ));
            }
        }
        Ok(names)
    }

    // ----- FERRO's own packages ----------------------------------------------------------

    /// The official catalog published now, which goes in the mirror with what it says: the one
    /// a new machine is to follow. When there is none to have, the one in use here says what
    /// the packages are.
    fn mirror_official(
        &self,
        ground: &Ground<'_>,
        publisher: &Publisher,
        catalogs: &mut Vec<(String, Vec<u8>)>,
        notes: &mut Vec<String>,
    ) -> (Option<Catalog>, Option<OfficialThere>) {
        if !catalog::wanted(self.config.registry.official, publisher.embedded) {
            return (None, None);
        }
        let latest = || -> Result<catalog::Received, String> {
            let mut problems = Vec::new();
            for announced in catalog::published(ground.downloader, publisher, ground.work)? {
                match catalog::received(ground.downloader, &announced, publisher, ground.work) {
                    Ok(received) => return Ok(received),
                    Err(problem) => problems.push(problem),
                }
            }
            Err(match problems.is_empty() {
                true => "none is published".to_owned(),
                false => problems.join("; "),
            })
        };
        let here = self.official().version.unwrap_or(publisher.embedded);
        let received = match latest() {
            Ok(received) if received.catalog.header.version >= here => received,
            Ok(_) => {
                notes.push("the official catalog published now is older than the one here: it is not taken".to_owned());
                return (None, None);
            }
            Err(problem) => {
                notes.push(format!("the official catalog is not taken: {problem}"));
                return (None, None);
            }
        };
        let header = &received.catalog.header;
        let there = OfficialThere {
            version: header.version,
            expires: header.expires.clone(),
        };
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
                Err(error) => system.left_out.push(LeftOut {
                    name: spec.to_string(),
                    why: error.to_string(),
                }),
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
                attested: Some((step.formula.clone(), declared)),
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

    /// FERRO as it is published for `platform`, and whether the mirror has it.
    fn mirror_binary(
        &self,
        ground: &Ground<'_>,
        platform: Platform,
        publisher: &Publisher,
    ) -> Result<Binary, String> {
        let archive = crate::selfupdate::archive_of(platform);
        let mut problems = Vec::new();
        for base in &publisher.sources {
            let url = format!("{base}/{archive}.json");
            match catalog::receive(
                ground.downloader,
                &url,
                &ground.work.join("binary"),
                64 * 1024,
            ) {
                Err(error) => problems.push(error.to_string()),
                Ok(text) => {
                    let mut published: Published =
                        serde_json::from_slice(&text).map_err(|e| format!("{url}: {e}"))?;
                    let digest = Sha256Hex::parse(&published.sha256).map_err(|e| e.to_string())?;
                    published.source.clone_from(base);
                    let there = ground.directory.join(super::FERRO);
                    let here = super::content(&there.join(&archive)).ok();
                    let here = here.and_then(|it| ferro_security::hash_reader(&*it).ok());
                    let announced = super::content(&there.join(format!("{archive}.json")));
                    let said = |text: Vec<u8>| serde_json::from_slice::<Published>(&text).ok();
                    let said = announced.ok().and_then(said);
                    let there = here.is_some_and(|here| here == digest)
                        && said
                            .is_some_and(|said| said.sha256.eq_ignore_ascii_case(digest.as_str()));
                    published.archive = archive;
                    return Ok(Binary {
                        published,
                        text,
                        there,
                    });
                }
            }
        }
        Err(problems.join("; "))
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
        catalogs: &mut Vec<(String, Vec<u8>)>,
    ) -> Result<(), Error> {
        let store = self.brew_store(tag);
        let api = &self.config.homebrew.api;
        let (mut document, mut catalog) = store.published(ground.downloader, api, ground.work)?;
        let place = brew_catalog(tag);
        // The one of the mirror is newer for a while after a publication.
        if let Ok(here) = super::content(&ground.directory.join(&place))
            && let Ok(newer) = store.signed(&here)
            && newer.generated_at > catalog.generated_at
        {
            (document, catalog) = (here, newer);
        }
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
                true => runtime::missing_runtime(),
                false => Needs::default(),
            },
            today: &today,
            command_line_tools: true,
            held: std::collections::HashMap::new(),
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
            can_sudo: true,
            prefix: &nowhere,
            today: &today,
        };
        for token in &names.casks {
            let found = self.mirror_cask(&index, &on, &machine, token, pieces);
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
                attested: None,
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
        pieces: &mut Pieces,
    ) -> Result<(String, Vec<String>), BrewError> {
        let languages = crate::user_languages();
        let mut all = Vec::new();
        let mut needed = Vec::new();
        let mut version = String::new();
        for cask in cask::installable(index, token, machine)? {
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
            let url = cask.urls.first();
            let url = url.ok_or_else(|| unavailable("it has no address"))?;
            let headers = crate::brewcask::headers(&cask).into_iter();
            all.push(Piece {
                digest,
                url: url.clone(),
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
            Err(error) => self.left_out.push(LeftOut {
                name,
                why: error.to_string(),
            }),
        }
    }
}

/// The name of the catalog of Homebrew in a mirror.
pub(super) fn brew_catalog(tag: &Tag) -> String {
    let url = ferro_brew::api::catalog_url(super::HOMEBREW, tag);
    url.trim_start_matches('/').to_owned()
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
