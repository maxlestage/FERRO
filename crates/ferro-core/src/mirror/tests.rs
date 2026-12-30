//! Mirrors through the engine: made-up catalogs, signed as the real ones are, on a local
//! server that then no longer answers.

use std::collections::BTreeSet;
use std::fs;

use ferro_attest::TrustRoot;
use ferro_brew::Tag;
use ferro_brew::plan::Mode;
use ferro_config::Paths;
use ferro_testkit::{
    CATALOG_KEY_ID, Entry, Sigstore, TempDir, TestServer, Workflow, catalog_key, sha256,
    signed_catalog, tar_gz, tool_archive, tool_formula,
};
use serde_json::{Map, Value, json};

use super::fill::NONE;
use super::*;
use crate::catalog::{ARCHIVE, Publisher};
use crate::{CaskOptions, InstallOptions, Silent, Stop, Target};

/// The attestations of a real package of npm (sigstore-js 5.0.1).
const NPM_TARBALL: &[u8] =
    include_bytes!("../../../ferro-attest/tests/fixtures/sigstore-5.0.1.tgz");
const NPM_ATTESTATIONS: &str =
    include_str!("../../../ferro-attest/tests/fixtures/npm-sigstore-5.0.1.json");

/// Homebrew, a vendor and FERRO, all on one server.
struct World {
    dir: TempDir,
    server: TestServer,
    sigstore: Sigstore,
    formulas: Map<String, Value>,
    casks: Map<String, Value>,
    /// The packages of FERRO's own catalog, by name.
    own: BTreeMap<String, String>,
    /// How many times it was all published.
    times: u32,
    /// The version of the FERRO that is published.
    ferro: String,
    /// For how many days the official catalog can be taken.
    days: i64,
}

impl World {
    fn new() -> World {
        World {
            dir: TempDir::new("mirror"),
            server: TestServer::start(),
            sigstore: Sigstore::new(1),
            formulas: Map::new(),
            casks: Map::new(),
            own: BTreeMap::new(),
            times: 0,
            ferro: "999.0.0".to_owned(),
            days: 45,
        }
    }

    /// What most of them need: a package of each kind, two with a dependency.
    fn full() -> World {
        let mut world = World::new();
        world.package("base", "1.0", &[]);
        world.package("app", "1.0", &["base"]);
        world.font("1.0");
        world.own("library", "1.0.0", &[]);
        world.own("tool", "1.0.0", &["library"]);
        world.publish();
        world
    }

    fn mirror(&self) -> PathBuf {
        self.dir.path().join("disk/mirror")
    }

    /// A package of Homebrew, with one command of its name. Returns the path of its archive.
    fn package(&mut self, name: &str, version: &str, needs: &[&str]) -> String {
        let archive = tar_gz(&[Entry::bin(
            &format!("{name}/{version}/bin/{name}"),
            &format!("#!/bin/sh\necho {name} {version}\n"),
        )]);
        let digest = sha256(&archive);
        let path = format!("/bottles/{name}/blobs/sha256:{digest}");
        self.server.serve(&path, archive);
        self.formulas.insert(
            name.to_owned(),
            json!({
                "desc": format!("the {name} of the tests"),
                "stable_version": version,
                "stable_dependencies": needs,
                "executables": [name],
                "bottle_cellar": ":any",
                "bottle_checksum": digest,
            }),
        );
        path
    }

    /// An application every system can have. Returns the path of its archive.
    fn font(&mut self, version: &str) -> String {
        let archive = tar_gz(&[Entry::file("fonts/Test.ttf", version)]);
        let digest = sha256(&archive);
        let path = format!("/vendor/{version}.tar.gz");
        let url = self.server.serve(&path, archive);
        self.casks.insert(
            "font-test".to_owned(),
            json!({
                "version": version,
                "url_args": [url],
                "sha256": digest,
                "raw_artifacts": [[":font", ["fonts/Test.ttf"]]],
            }),
        );
        path
    }

    /// A package of FERRO's catalog. Returns the path of its archive.
    fn own(&mut self, name: &str, version: &str, needs: &[&str]) -> String {
        let archive = tool_archive(name, version);
        let path = format!("/{name}-{version}.tar.gz");
        let url = self.server.serve(&path, archive.clone());
        let formula = tool_formula(name, version, &url, &sha256(&archive), needs);
        self.own.insert(name.to_owned(), formula);
        path
    }

    /// The catalog of Homebrew for a system, as it is now.
    fn brew_catalog(&self, tag: &Tag) -> Vec<u8> {
        self.brew_catalog_of(tag, &self.formulas)
    }

    fn brew_catalog_of(&self, tag: &Tag, formulas: &Map<String, Value>) -> Vec<u8> {
        let payload = json!({
            "metadata": {
                "homebrew_version": "7.0.0",
                "bottle_tag": tag.as_str(),
                // A day later each time.
                "generated_at": 1_798_000_000 + i64::from(self.times) * 86_400,
            },
            "formulae": formulas,
            "casks": self.casks,
        });
        signed_catalog(&payload.to_string())
    }

    /// The three catalogs, as they are now, and a FERRO for each system.
    fn publish(&mut self) {
        self.times += 1;
        for tag in Tag::all() {
            let path = format!("/api/{}", plan::brew_catalog(&tag));
            let path = path.replacen("homebrew/", "", 1);
            self.server.serve(&path, self.brew_catalog(&tag));
            let archive = crate::selfupdate::archive_of(tag.platform());
            let binary = tar_gz(&[Entry::bin(
                "ferro",
                &format!("#!/bin/sh\n# {}\n", self.times),
            )]);
            let announced = json!({ "version": self.ferro, "sha256": sha256(&binary) });
            for (name, content) in self.signed(&archive, binary, &announced) {
                self.server.serve(&format!("/dl/{name}"), content);
            }
        }
        for (name, content) in self.official() {
            self.server.serve(&format!("/dl/{name}"), content);
        }
    }

    /// The official catalog as it is now: its files, as they are published.
    fn official(&self) -> Vec<(String, Vec<u8>)> {
        let day = |days: i64| ferro_model::format_date(ferro_db::now() + days * 86_400);
        let version = 90_000 + u64::from(self.times);
        let header = format!(
            "kind = \"ferro-catalog\"\nschema = 1\nversion = {version}\ncreated = \"{}\"\nexpires = \"{}\"\n",
            day(self.days - 45),
            day(self.days),
        );
        let mut entries = vec![Entry::file("catalog.toml", &header)];
        entries.extend(
            (self.own.iter())
                .map(|(name, text)| Entry::file(&format!("formulas/{name}/{name}.toml"), text)),
        );
        let catalog = tar_gz(&entries);
        let announced = json!({ "version": version, "sha256": sha256(&catalog) });
        self.signed(ARCHIVE, catalog, &announced)
    }

    /// What the CI of FERRO publishes of a file.
    fn signed(&self, name: &str, content: Vec<u8>, announced: &Value) -> Vec<(String, Vec<u8>)> {
        let ci = Workflow {
            repository: "https://github.com/maxlestage/FERRO".to_owned(),
            path: ".github/workflows/ci.yml".to_owned(),
            branch: "master".to_owned(),
        };
        let signature = self.sigstore.attest(name, &content, &ci);
        let digest = sha256(&content);
        vec![
            (name.to_owned(), content),
            (format!("{name}.sigstore.json"), signature.into_bytes()),
            (
                format!("{name}.sha256"),
                format!("{digest}  {name}\n").into_bytes(),
            ),
            (format!("{name}.json"), announced.to_string().into_bytes()),
        ]
    }

    /// Who publishes FERRO: here, or where it really is, which nobody ever asks.
    fn publisher(&self, here: bool) -> Publisher {
        Publisher {
            sources: match here {
                true => vec![self.server.url("/dl")],
                false => Ferro::self_sources(),
            },
            signer: crate::Signer::default(),
            trust: TrustRoot::parse(&self.sigstore.trusted_root()).unwrap(),
            embedded: 30_000,
        }
    }

    /// A machine that has nothing yet.
    fn machine(&self, name: &str) -> Ferro {
        let root = self.dir.path().join(name);
        let mut ferro = Ferro::open(Paths::at(root.clone())).unwrap();
        for (key, value) in [
            ("homebrew.prefix", root.display().to_string()),
            ("homebrew.api", self.server.url("/api")),
            ("homebrew.bottles", self.server.url("/bottles")),
            ("registry.official", "published".to_owned()),
            ("download.retries", "0".to_owned()),
        ] {
            ferro.set_config(key, &value).unwrap();
        }
        ferro.brew_key = Some(ferro_brew::jws::Key::new(CATALOG_KEY_ID, &catalog_key()));
        // Whatever the one of these tests lacks.
        ferro.brew_runtime = Some(ferro_brew::runtime::Needs::default());
        ferro
    }

    /// The machine that keeps the mirror, with the catalog of the day.
    fn keeper(&self) -> Ferro {
        let mut ferro = self.machine("keeper");
        let updated = ferro.update_official_from(&self.publisher(true));
        assert!(updated.notes.is_empty(), "{updated:?}");
        ferro
    }

    /// A machine that has nothing but the mirror in `place`.
    fn alone(&self, name: &str, place: &Path) -> Ferro {
        let mut ferro = self.machine(name);
        let place = place.display().to_string();
        ferro.set_config("download.mirror", &place).unwrap();
        ferro.set_config("download.mirror_only", "true").unwrap();
        ferro
    }

    fn plan(&self, ferro: &Ferro, ask: &MirrorAsk) -> Result<MirrorPlan, Error> {
        ferro.mirror_plan_by(&self.mirror(), ask, &self.publisher(true))
    }

    /// `ferro mirror create` or `update`.
    fn fill(&self, ferro: &Ferro, ask: &MirrorAsk) -> Result<MirrorDone, Error> {
        let plan = self.plan(ferro, ask)?;
        ferro.mirror_fill_by(plan, false, &mut Silent, &self.publisher(true))
    }

    fn check(&self, ferro: &Ferro) -> MirrorCheck {
        let publisher = self.publisher(true);
        let check = ferro.mirror_verify_by(&self.mirror(), &mut Silent, &publisher);
        check.unwrap()
    }
}

fn create(packages: &[&str]) -> MirrorAsk {
    MirrorAsk {
        create: true,
        packages: packages.iter().map(|&name| name.to_owned()).collect(),
        ..MirrorAsk::default()
    }
}

fn update() -> MirrorAsk {
    MirrorAsk::default()
}

const ALL: &[&str] = &["tool", "app", "font-test"];

fn brew(ferro: &mut Ferro, name: &str) -> Result<Vec<String>, Error> {
    let plan = ferro.brew_plan(&[name.to_owned()], Mode::Install)?;
    let done = ferro.brew_install(&plan, false, &mut Silent)?;
    Ok(done.into_iter().map(|it| it.name).collect())
}

fn own(ferro: &mut Ferro, name: &str) -> Result<Vec<String>, Error> {
    let target = Target::parse(name)?;
    let plan = ferro.plan_install(&[target], InstallOptions::default())?;
    let done = ferro.install(&plan, &mut Silent)?;
    Ok(done.into_iter().map(|it| it.name).collect())
}

/// Every file of a directory, by its name there.
fn files(directory: &Path) -> Vec<(String, Vec<u8>)> {
    fn into(directory: &Path, above: &str, all: &mut Vec<(String, Vec<u8>)>) {
        for entry in fs::read_dir(directory).unwrap().flatten() {
            let name = format!("{above}{}", entry.file_name().display());
            let kind = entry.file_type().unwrap();
            assert!(!kind.is_symlink(), "{name}: some disks have no links");
            match kind.is_dir() {
                true => into(&entry.path(), &format!("{name}/"), all),
                false => all.push((name, fs::read(entry.path()).unwrap())),
            }
        }
    }
    let mut all = Vec::new();
    into(directory, "", &mut all);
    all.sort();
    all
}

fn names(system: &MirrorSystem) -> Vec<&str> {
    system.packages.iter().map(|it| it.name.as_str()).collect()
}

#[test]
fn a_new_machine_lives_on_a_mirror_alone() {
    let mut world = World::full();
    world.package("other", "1.0", &[]);
    world.publish();
    let keeper = world.keeper();
    let plan = world.plan(&keeper, &create(ALL)).unwrap();
    assert_eq!(
        names(&plan.systems[0]),
        ["official/tool", "homebrew/app", "homebrew/cask/font-test"]
    );
    // Two archives of each side, the font and FERRO; nothing there before one agrees.
    assert_eq!((plan.download.files, plan.download.unknown), (6, 0));
    assert!(plan.download.bytes > 0 && !world.mirror().exists());
    let publisher = world.publisher(true);
    let done = keeper.mirror_fill_by(plan, false, &mut Silent, &publisher);
    let done = done.unwrap();
    assert_eq!((done.brought.files, done.missed.len()), (6, 0), "{done:?}");
    assert!(world.check(&keeper).good);

    // The disk is on another machine, and nobody else is there.
    world.server.leave();
    let asked = world.server.asked().len();
    let place = world.dir.path().join("elsewhere");
    fs::rename(world.mirror(), &place).unwrap();
    let mut ferro = world.alone("new", &place);
    let publisher = world.publisher(false);
    let updated = ferro.update_official_from(&publisher);
    assert!(updated.notes.is_empty(), "{updated:?}");
    assert_eq!(own(&mut ferro, "tool").unwrap(), ["library", "tool"]);
    assert_eq!(brew(&mut ferro, "app").unwrap(), ["base", "app"]);
    let fonts = world.dir.path().join("fonts");
    let options = CaskOptions {
        places: vec![("fontdir".to_owned(), fonts.display().to_string())],
        ..CaskOptions::default()
    };
    let font = ["font-test".to_owned()];
    let plan = ferro.cask_plan(&font, Mode::Install, &options).unwrap();
    ferro.cask_install(&plan, &options, &mut Silent).unwrap();
    assert_eq!(fs::read_to_string(fonts.join("Test.ttf")).unwrap(), "1.0");
    let root = world.dir.path().join("new");
    let said = std::process::Command::new("/bin/sh")
        .arg(root.join("bin/app"))
        .output();
    assert_eq!(said.unwrap().stdout, b"app 1.0\n");

    // FERRO itself is there too, signed.
    let found = ferro.self_check(&Ferro::self_sources()).unwrap();
    assert_eq!(found.published.version, "999.0.0");

    // What it does not have is said, with the way to have it.
    let error = brew(&mut ferro, "other").unwrap_err().to_string();
    assert!(error.contains("does not have it"), "{error}");
    let way = format!("`ferro mirror update {} homebrew/other`", place.display());
    assert!(error.contains(&way), "{error}");
    // Nor a catalog for this system, had it been made for another one.
    fs::remove_dir_all(place.join(HOMEBREW)).unwrap();
    let mut ferro = world.alone("another", &place);
    let error = brew(&mut ferro, "app").unwrap_err().to_string();
    let way = format!("--system {}`", ferro.brew_tag().unwrap());
    assert!(error.contains(&way), "{error}");
    assert_eq!(world.server.asked().len(), asked, "somebody was asked");
}

/// With the network allowed, one's own copy serves when a server no longer answers.
#[test]
fn a_build_and_the_texts_of_a_formula_go_through_a_mirror() {
    let mut world = World::new();
    let archive = tool_archive("tool", "1.0.0.1+2");
    // The name of the file has the `+` of the version, written as addresses write it or not.
    let url = world
        .server
        .serve("/tool-1.0.0.1+2.tar.gz", archive.clone());
    let formula = tool_formula("tool", "1.0.0.1+2", &url, &sha256(&archive), &[]);
    let text = "\n[[install.file]]\npath = \"bin/NOTE\"\ntext = \"for you\\n\"\n";
    world.own.insert("tool".to_owned(), formula + text);
    world.own("tool2.0", "2.0.5", &[]);
    world.publish();
    let keeper = world.keeper();
    // The name of a line is its package, as it is to install.
    let plan = world.plan(&keeper, &create(&["tool@2.0"])).unwrap();
    assert_eq!(names(&plan.systems[0]), ["official/tool2.0"]);
    drop(plan);
    // The one that is asked for, or none.
    let refused = world
        .plan(&keeper, &create(&["tool@1.0.0.1+9"]))
        .unwrap_err();
    assert!(refused.to_string().contains("1.0.0.1+2"), "{refused}");
    let done = world.fill(&keeper, &create(&["tool@1.0.0.1+2"])).unwrap();
    assert!(done.missed.is_empty(), "{done:?}");
    assert!(world.check(&keeper).good);
    // What it was made for is read again.
    let plan = world.plan(&keeper, &update()).unwrap();
    assert_eq!(names(&plan.systems[0]), ["official/tool@1.0.0.1+2"]);
    assert_eq!(plan.download.files, 0);
    drop(plan);

    world.server.leave();
    let mut alone = world.alone("alone", &world.mirror());
    let updated = alone.update_official_from(&world.publisher(false));
    assert!(updated.notes.is_empty(), "{updated:?}");
    assert_eq!(own(&mut alone, "tool@1.0.0.1+2").unwrap(), ["tool"]);
    let package = alone.paths().package_dir("tool", "1.0.0.1+2");
    assert_eq!(
        fs::read_to_string(package.join("bin/NOTE")).unwrap(),
        "for you\n"
    );
}

#[test]
fn a_mirror_takes_over_from_servers_that_are_gone() {
    let world = World::full();
    world.fill(&world.keeper(), &create(&["app"])).unwrap();
    world.server.leave();
    let mut ferro = world.alone("new", &world.mirror());
    ferro.set_config("download.mirror_only", "false").unwrap();
    assert_eq!(brew(&mut ferro, "app").unwrap(), ["base", "app"]);
    // It is said, each time, that it may not be the last one.
    let said = |ferro: &Ferro| ferro.brew_left_old().unwrap().unwrap_or_default();
    assert!(said(&ferro).contains("only the mirror"), "{}", said(&ferro));
    ferro.brew_access.retry();
    ferro.brew_update().unwrap();
    assert!(said(&ferro).contains("only the mirror"), "{}", said(&ferro));
    // Asked first: the copy may be old. The files, which cannot be, are not asked for.
    let asked = world.server.asked();
    let bottles = asked.iter().filter(|path| path.contains("/blobs/"));
    // The sizes and the files, for the mirror.
    assert_eq!(bottles.count(), 4, "{asked:?}");

    // Without a mirror, as before.
    let mut ferro = world.machine("without");
    assert!(brew(&mut ferro, "app").is_err());
}

#[test]
fn a_mirror_that_lies_gives_nothing() {
    let world = World::full();
    let keeper = world.keeper();
    world.fill(&keeper, &create(ALL)).unwrap();
    let digest = |name: &str| world.formulas[name]["bottle_checksum"].as_str().unwrap();
    let base = Sha256Hex::parse(digest("base")).unwrap();
    let file = world.mirror().join(Mirror::file(&base));
    // Another genuine archive, under the digest of this one.
    let app = Sha256Hex::parse(digest("app")).unwrap();
    fs::copy(world.mirror().join(Mirror::file(&app)), &file).unwrap();

    let mut ferro = world.alone("new", &world.mirror());
    let error = brew(&mut ferro, "app").unwrap_err().to_string();
    assert!(error.contains("has a wrong one"), "{error}");
    assert!(ferro.brew_list().unwrap().is_empty());
    let check = world.check(&keeper);
    assert_eq!(check.problems, [format!("base 1.0 ({base}): damaged")]);
    // With a network, the right one comes from it.
    ferro.set_config("download.mirror_only", "false").unwrap();
    assert_eq!(brew(&mut ferro, "app").unwrap(), ["base", "app"]);
    // And the mirror is put right.
    let plan = world.plan(&keeper, &update()).unwrap();
    let publisher = world.publisher(true);
    let done = keeper.mirror_fill_by(plan, false, &mut Silent, &publisher);
    assert_eq!(done.unwrap().brought.files, 1);
    assert!(world.check(&keeper).good);

    // A catalog that says something else than what was signed.
    let tag = ferro.brew_tag().unwrap();
    let catalog = world.mirror().join(plan::brew_catalog(&tag));
    let text = fs::read_to_string(&catalog).unwrap();
    fs::write(&catalog, text.replace("the base of", "THE BASE OF")).unwrap();
    let mut ferro = world.alone("another", &world.mirror());
    let error = brew(&mut ferro, "app").unwrap_err().to_string();
    assert!(error.contains("signature"), "{error}");
    let archive = world.mirror().join("ferro").join(ARCHIVE);
    fs::write(&archive, tar_gz(&[Entry::file("catalog.toml", "")])).unwrap();
    let updated = ferro.update_official_from(&world.publisher(false));
    assert_eq!(updated.notes.len(), 1, "{updated:?}");
    assert!(!ferro.official().published);
    assert_eq!(world.check(&keeper).problems.len(), 2);
}

/// A pipe never ends: whoever reads one waits for ever.
#[test]
fn what_is_not_a_file_in_a_mirror_is_not_waited_for() {
    let world = World::full();
    let keeper = world.keeper();
    world.fill(&keeper, &create(&["tool", "app"])).unwrap();
    let digest = world.formulas["base"]["bottle_checksum"].as_str().unwrap();
    let file = Mirror::file(&Sha256Hex::parse(digest).unwrap());
    let tag = keeper.brew_tag().unwrap();
    let catalog = plan::brew_catalog(&tag);
    let archive = format!("{FERRO}/{}", crate::selfupdate::archive_of(tag.platform()));
    let all = [file, catalog, archive.clone(), format!("{archive}.json")];
    for name in &all {
        let path = world.mirror().join(name);
        fs::remove_file(&path).unwrap();
        let made = std::process::Command::new("mkfifo").arg(&path).status();
        assert!(made.unwrap().success());
    }
    assert_eq!(world.check(&keeper).problems.len(), 3);
    let done = world.fill(&keeper, &update()).unwrap();
    assert!(done.missed.is_empty(), "{done:?}");
    assert!(world.check(&keeper).good);
    for name in &all {
        assert!(world.mirror().join(name).is_file(), "{name}");
    }

    let document = world.mirror().join(DOCUMENT);
    fs::remove_file(&document).unwrap();
    let made = std::process::Command::new("mkfifo").arg(&document).status();
    assert!(made.unwrap().success());
    assert!(world.plan(&keeper, &update()).is_err());
}

#[test]
fn an_older_mirror_never_takes_the_place_of_what_is_here() {
    let mut world = World::full();
    world
        .fill(&world.keeper(), &create(&["app", "tool"]))
        .unwrap();
    world.package("app", "2.0", &["base"]);
    world.own("tool", "2.0.0", &["library"]);
    world.publish();
    let mut ferro = world.machine("new");
    ferro.update_official_from(&world.publisher(true));
    ferro.brew_update().unwrap();
    let version = |ferro: &Ferro| {
        let index = ferro.brew_index().unwrap();
        let ferro_brew::Lookup::Formula(formula) = index.resolve("app").unwrap() else {
            panic!("it is a package");
        };
        (formula.version, ferro.official().version)
    };
    assert_eq!(version(&ferro), ("2.0".to_owned(), Some(90_002)));

    world.server.leave();
    let place = world.mirror().display().to_string();
    ferro.set_config("download.mirror", &place).unwrap();
    let refreshed = ferro.brew_update().unwrap();
    assert_eq!(refreshed, ferro_brew::store::Refreshed::NotNewer);
    ferro.set_config("download.mirror_only", "true").unwrap();
    let refreshed = ferro.brew_update().unwrap();
    assert_eq!(refreshed, ferro_brew::store::Refreshed::NotNewer);
    let updated = ferro.update_official_from(&world.publisher(false));
    assert!(updated.notes[0].contains("older"), "{updated:?}");
    assert_eq!(version(&ferro), ("2.0".to_owned(), Some(90_002)));
    // The version asked for is not there: the older one is not given for it.
    let error = brew(&mut ferro, "app").unwrap_err().to_string();
    assert!(error.contains("does not have it"), "{error}");
    let error = own(&mut ferro, "tool").unwrap_err().to_string();
    assert!(error.contains("does not have it"), "{error}");
    assert!(ferro.brew_list().unwrap().is_empty());
}

/// Stopped while files come, the first time and later: what the mirror gave, it still gives.
#[test]
fn what_was_begun_is_finished_by_the_next_one() {
    let mut world = World::full();
    let mut keeper = world.keeper();
    keeper.set_config("download.parallel", "1").unwrap();
    let stopped = |world: &World, keeper: &mut Ferro, ask: &MirrorAsk, path: &str| {
        world.server.hold_after(path, 20);
        let plan = world.plan(keeper, ask).unwrap();
        let before = world.server.hits(path);
        let stop = Stop::default();
        keeper.set_stop(stop.clone());
        let done = std::thread::scope(|scope| {
            scope.spawn(|| {
                while world.server.hits(path) == before {
                    std::thread::sleep(std::time::Duration::from_millis(5));
                }
                stop.ask();
            });
            keeper.mirror_fill_by(plan, false, &mut Silent, &world.publisher(true))
        });
        world.server.release(path);
        keeper.set_stop(Stop::default());
        assert!(matches!(done, Err(Error::Stopped { .. })), "{done:?}");
    };
    let path = world.package("app", "1.5", &["base"]);
    world.publish();
    stopped(&world, &mut keeper, &create(&["app"]), &path);
    let info = keeper.mirror_show(&world.mirror().display().to_string());
    let info = info.unwrap();
    assert_eq!(
        (info.made_on, info.asked),
        (None, vec!["homebrew/app".to_owned()])
    );
    // It announces nothing that it does not have.
    assert!(!world.mirror().join(HOMEBREW).exists());
    assert!(!world.mirror().join(FERRO).exists());
    let error = world.plan(&keeper, &create(&["app"])).unwrap_err();
    assert!(error.to_string().contains("ferro mirror update"), "{error}");
    let done = world.fill(&keeper, &update()).unwrap();
    // `base` was there; `app` and FERRO were not.
    assert_eq!((done.brought.files, done.missed.len()), (2, 0), "{done:?}");
    assert!(!world.mirror().join(PARTIAL).exists());

    let path = world.package("app", "2.0", &["base"]);
    world.publish();
    stopped(&world, &mut keeper, &update(), &path);
    assert!(world.check(&keeper).good);
    let mut ferro = world.alone("new", &world.mirror());
    assert_eq!(brew(&mut ferro, "app").unwrap(), ["base", "app"]);
    let app = ferro.brew_installed("app").unwrap().unwrap();
    assert_eq!(app.keg.version, "1.5");
}

#[test]
fn two_do_not_write_the_same_one() {
    let mut world = World::full();
    let keeper = world.keeper();
    let first = world.plan(&keeper, &create(&["tool"])).unwrap();
    let second = world.plan(&keeper, &create(&["tool"])).unwrap();
    let publisher = world.publisher(true);
    fs::create_dir_all(world.mirror()).unwrap();
    let held = fill::alone(&world.mirror()).unwrap();
    let error = world.fill(&keeper, &create(&["tool"])).unwrap_err();
    assert!(
        error.to_string().contains("another FERRO is writing"),
        "{error}"
    );
    drop(held);
    keeper
        .mirror_fill_by(first, false, &mut Silent, &publisher)
        .unwrap();
    // It was planned for a mirror that is no longer this one.
    let error = keeper.mirror_fill_by(second, false, &mut Silent, &publisher);
    let error = error.unwrap_err().to_string();
    assert!(error.contains("meanwhile"), "{error}");
    assert!(world.check(&keeper).good);

    // Read while another one brings it to the next version, any number of times.
    world.own("tool", "2.0.0", &["library"]);
    world.publish();
    let writer = world.machine("writer");
    std::thread::scope(|scope| {
        let written = scope.spawn(|| {
            let writer = writer;
            world.fill(&writer, &update()).unwrap()
        });
        let mut turn = 0;
        while !written.is_finished() || turn == 0 {
            let mut reader = world.alone(&format!("reader-{turn}"), &world.mirror());
            let updated = reader.update_official_from(&world.publisher(false));
            // Between two of its files, the catalog is not taken; what is taken is whole.
            if updated.notes.is_empty() {
                assert_eq!(own(&mut reader, "tool").unwrap(), ["library", "tool"]);
            }
            turn += 1;
        }
    });
}

#[test]
fn what_could_not_be_had_is_said_and_never_announced() {
    let mut world = World::full();
    let gone = world.package("lost", "1.0", &[]);
    world.package("needs-it", "1.0", &["lost"]);
    world.publish();
    let keeper = world.keeper();
    world.fill(&keeper, &create(&["app"])).unwrap();
    let archive = world.server.refuse(&gone, 404);
    let ask = MirrorAsk {
        packages: vec!["needs-it".to_owned(), "tool".to_owned()],
        ..update()
    };
    let plan = world.plan(&keeper, &ask).unwrap();
    assert_eq!(plan.download.unknown, 1);
    let publisher = world.publisher(true);
    let done = keeper.mirror_fill_by(plan, true, &mut Silent, &publisher);
    let done = done.unwrap();
    assert_eq!(done.missed.len(), 1, "{done:?}");
    assert_eq!(done.missed[0].name, "homebrew/needs-it");
    assert!(done.missed[0].why.contains("404"), "{done:?}");
    assert_eq!(names(&done.systems[0]), ["official/tool", "homebrew/app"]);
    // Told, and not written: it is the address of someone's server.
    let text = fs::read_to_string(world.mirror().join(DOCUMENT)).unwrap();
    assert!(
        !text.contains(&archive) && text.contains("homebrew/needs-it"),
        "{text}"
    );
    assert!(done.notes[0].contains("nothing was removed"), "{done:?}");
    assert!(world.check(&keeper).good);

    // The server gives something else now: it is not taken either.
    world.server.refuse(&gone, 200);
    world.server.serve(&gone, "something else");
    let done = world.fill(&keeper, &update()).unwrap();
    assert!(done.missed[0].why.contains("signed"), "{done:?}");
    // The same file as before, once it is back.
    world.package("lost", "1.0", &[]);
    let done = world.fill(&keeper, &update()).unwrap();
    assert_eq!((done.brought.files, done.missed.len()), (1, 0), "{done:?}");
}

/// Files that are gone for good do not keep the others from being brought up to date.
#[test]
fn many_files_that_are_gone_do_not_stop_the_rest() {
    let mut world = World::full();
    let gone: Vec<String> = (0..8)
        .map(|i| world.package(&format!("lost{i}"), "1.0", &[]))
        .collect();
    world.publish();
    let keeper = world.keeper();
    for path in &gone {
        world.server.refuse(path, 404);
    }
    let mut packages: Vec<String> = (0..8).map(|i| format!("lost{i}")).collect();
    packages.push("app".to_owned());
    let packages: Vec<&str> = packages.iter().map(String::as_str).collect();
    let done = world.fill(&keeper, &create(&packages)).unwrap();
    assert_eq!(done.missed.len(), 8, "{done:?}");
    assert_eq!(names(&done.systems[0]), ["homebrew/app"]);
    world.fill(&keeper, &update()).unwrap();
}

/// A FERRO is announced by its SHA-256: beside another one, it would be taken for a false one.
#[test]
fn what_announces_ferro_goes_before_what_it_announces() {
    let mut world = World::full();
    let keeper = world.keeper();
    world.fill(&keeper, &create(&["tool"])).unwrap();
    let there = world.mirror().join(FERRO);
    let file = |end: &str| there.join(format!("{ARCHIVE}{end}"));
    assert!(file(".json").is_file());
    // The disk refuses the next one.
    fs::remove_file(file("")).unwrap();
    fs::create_dir_all(file("").join("in the way")).unwrap();
    world.publish();
    assert!(world.fill(&keeper, &update()).is_err());
    assert!(!file(".json").exists());
    fs::remove_dir_all(file("")).unwrap();
    world.fill(&keeper, &update()).unwrap();
    assert!(file(".json").is_file() && world.check(&keeper).good);
}

/// Whoever is given the disk learns nothing of whose it was, and any disk can hold it.
#[test]
fn a_mirror_says_nothing_of_who_made_it() {
    let world = World::full();
    let mut keeper = world.keeper();
    let secret = world.server.url("/bottles");
    keeper.set_config("homebrew.bottles", &secret).unwrap();
    own(&mut keeper, "tool").unwrap();
    // Nothing named: what is installed.
    let done = world.fill(&keeper, &create(&[])).unwrap();
    assert_eq!(names(&done.systems[0]), ["official/tool"]);
    let place = world.dir.path().display().to_string();
    let mut seen = BTreeSet::new();
    for (name, content) in files(&world.mirror()) {
        assert!(seen.insert(name.to_lowercase()), "{name} is there twice");
        let plain = |c: char| c.is_ascii_alphanumeric() || "-_./".contains(c);
        assert!(name.chars().all(plain), "{name}: not every disk takes it");
        if name.starts_with("sha256/") {
            continue;
        }
        let content = String::from_utf8_lossy(&content);
        assert!(!content.contains(&place), "{name} says where it was made");
        if name == DOCUMENT {
            assert!(!content.contains("://"), "{content}");
        }
    }

    // Installed since: the next one has it too.
    brew(&mut keeper, "base").unwrap();
    let done = world.fill(&keeper, &update()).unwrap();
    assert_eq!(names(&done.systems[0]), ["official/tool", "homebrew/base"]);
}

#[test]
fn a_mirror_can_be_for_other_systems() {
    let world = World::full();
    let keeper = world.keeper();
    let mut ask = create(ALL);
    ask.systems = ["arm64_tahoe", "x86_64_linux"].map(str::to_owned).into();
    let done = world.fill(&keeper, &ask).unwrap();
    let systems: Vec<&str> = done.systems.iter().map(|it| it.system.as_str()).collect();
    assert_eq!(systems, ["arm64_tahoe", "x86_64_linux"]);
    for system in &done.systems {
        assert_eq!(system.packages.len(), 3, "{system:?}");
        assert_eq!(system.ferro.as_deref(), Some("999.0.0"));
    }
    for name in [
        "homebrew/internal/packages.arm64_tahoe.jws.json",
        "homebrew/internal/packages.x86_64_linux.jws.json",
        "ferro/ferro-macos-aarch64.tar.gz",
        "ferro/ferro-linux-x86_64.tar.gz",
    ] {
        assert!(world.mirror().join(name).is_file(), "{name}");
    }
    ask.create = false;
    ask.systems = vec!["amiga".to_owned()];
    let error = world.plan(&keeper, &ask).unwrap_err().to_string();
    assert!(error.contains("`amiga` is not a system"), "{error}");
}

#[test]
fn only_what_nothing_needs_is_removed() {
    let mut world = World::full();
    let keeper = world.keeper();
    world.fill(&keeper, &create(&["app"])).unwrap();
    world.package("app", "2.0", &["base"]);
    world.publish();
    let done = world.fill(&keeper, &update()).unwrap();
    assert_eq!((done.brought.files, done.removed.files), (2, 0));
    let plan = world.plan(&keeper, &update()).unwrap();
    assert_eq!((plan.there.files, plan.unneeded.files), (2, 1));
    let publisher = world.publisher(true);
    let done = keeper.mirror_fill_by(plan, true, &mut Silent, &publisher);
    let done = done.unwrap();
    assert_eq!((done.brought.files, done.removed.files), (0, 1));
    let check = world.check(&keeper);
    assert!(check.good && check.unneeded.files == 0, "{check:?}");
    assert_eq!(check.files.files, 2);
}

#[test]
fn a_directory_that_is_not_a_mirror_is_left_as_it_is() {
    let world = World::full();
    let keeper = world.keeper();
    let error = world.plan(&keeper, &update()).unwrap_err().to_string();
    assert!(error.contains("there is none in"), "{error}");
    fs::create_dir_all(world.mirror()).unwrap();
    // What a system writes on the disks it sees keeps nobody from using them.
    fs::write(world.mirror().join(".DS_Store"), "").unwrap();
    world.plan(&keeper, &create(&["tool"])).unwrap();
    fs::write(world.mirror().join("holidays.jpg"), "").unwrap();
    let error = world.plan(&keeper, &create(&["tool"])).unwrap_err();
    assert!(error.to_string().contains("holidays.jpg"), "{error}");
    fs::remove_file(world.mirror().join("holidays.jpg")).unwrap();
    let next = r#"{ "format": 2, "asked": 3 }"#;
    fs::write(world.mirror().join(DOCUMENT), next).unwrap();
    let error = world.plan(&keeper, &update()).unwrap_err().to_string();
    assert!(error.contains("format 2"), "{error}");
}

/// A mirror is not made from itself, nor does it need a network when there is another one.
#[test]
fn a_mirror_is_made_from_another_one() {
    let world = World::full();
    let mut keeper = world.keeper();
    world.fill(&keeper, &create(&["app"])).unwrap();
    let place = world.mirror().display().to_string();
    keeper.set_config("download.mirror", &place).unwrap();
    let digest = world.formulas["base"]["bottle_checksum"].as_str().unwrap();
    let file = Mirror::file(&Sha256Hex::parse(digest).unwrap());
    fs::write(world.mirror().join(&file), "damaged").unwrap();
    assert_eq!(world.fill(&keeper, &update()).unwrap().brought.files, 1);
    assert!(world.check(&keeper).good);

    keeper.set_config("download.mirror_only", "true").unwrap();
    let error = world.plan(&keeper, &update()).unwrap_err().to_string();
    assert!(error.contains("this very mirror"), "{error}");
    let copy = world.dir.path().join("copy");
    world.server.leave();
    let asked = world.server.asked().len();
    let publisher = world.publisher(false);
    let plan = keeper.mirror_plan_by(&copy, &create(&["app"]), &publisher);
    let done = keeper.mirror_fill_by(plan.unwrap(), false, &mut Silent, &publisher);
    let done = done.unwrap();
    assert!(done.missed.is_empty(), "{done:?}");
    assert_eq!(world.server.asked().len(), asked);
    assert!(copy.join(&file).is_file());
}

/// A package whose attestations are published apart from it, by `repository`.
fn attested(world: &mut World, repository: &str, attestations: &str) {
    let url = world.server.serve("/sigstore.tgz", NPM_TARBALL.to_vec());
    let place = world.server.serve("/attested.json", attestations);
    let formula = tool_formula("signed", "5.0.1", &url, &sha256(NPM_TARBALL), &[]);
    let formula = formula
        .replace(
            "license = ",
            &format!("repository = \"{repository}\"\nlicense = "),
        )
        .replace(
            "strip_components = 1\n",
            &format!("strip_components = 1\nattestation = \"{place}\"\n"),
        )
        .replace("bin/signed", "dist/index.js");
    world.own.insert("signed".to_owned(), formula);
    world.publish();
}

const PROJECT: &str = "https://github.com/sigstore/sigstore-js";

#[test]
fn attestations_come_with_the_files_and_are_checked_again() {
    let mut world = World::new();
    attested(&mut world, PROJECT, NPM_ATTESTATIONS);
    let keeper = world.keeper();
    world.fill(&keeper, &create(&["signed"])).unwrap();
    let file = Mirror::attestation(&sha256(NPM_TARBALL));
    let file = world.mirror().join(file);

    // A mirror that says there is none is not the project, which is asked.
    let genuine = fs::read(&file).unwrap();
    fs::write(&file, NONE).unwrap();
    let mut ferro = world.machine("connected");
    ferro.update_official_from(&world.publisher(true));
    let place = world.mirror().display().to_string();
    ferro.set_config("download.mirror", &place).unwrap();
    own(&mut ferro, "signed").unwrap();
    let installed = ferro.db.installed("signed").unwrap().unwrap();
    assert!(installed.attestation.is_some());
    fs::write(&file, genuine).unwrap();

    world.server.leave();
    let strict = |name: &str| {
        let mut ferro = world.alone(name, &world.mirror());
        ferro.update_official_from(&world.publisher(false));
        let required = "required";
        ferro.set_config("security.attestations", required).unwrap();
        ferro
    };
    let mut ferro = strict("new");
    own(&mut ferro, "signed").unwrap();
    let installed = ferro.db.installed("signed").unwrap().unwrap();
    assert!(installed.attestation.unwrap().contains(PROJECT));

    // Another statement under the same signature, or none: it is refused as from elsewhere.
    let mut forged: Value = serde_json::from_str(NPM_ATTESTATIONS).unwrap();
    for attestation in forged["attestations"].as_array_mut().unwrap() {
        attestation["bundle"]["dsseEnvelope"]["payload"] = "eyJfdHlwZSI6ImZvcmdlZCJ9".into();
    }
    fs::write(&file, forged.to_string()).unwrap();
    let error = own(&mut strict("forged"), "signed").unwrap_err();
    assert!(matches!(error, Error::Attestation { .. }), "{error}");
    fs::write(&file, NONE).unwrap();
    let error = own(&mut strict("none"), "signed").unwrap_err();
    assert!(matches!(error, Error::NotAttested { .. }), "{error}");
}

#[test]
fn a_file_whose_attestation_is_refused_is_not_in_the_mirror() {
    let mut world = World::new();
    attested(
        &mut world,
        "https://github.com/someone/else",
        NPM_ATTESTATIONS,
    );
    let keeper = world.keeper();
    let done = world.fill(&keeper, &create(&["signed"])).unwrap();
    assert!(done.missed[0].why.contains("sigstore-js"), "{done:?}");
    assert!(done.systems[0].packages.is_empty());

    // A project that has none is asked once.
    let mut world = World::new();
    attested(&mut world, PROJECT, "");
    world.server.refuse("/attested.json", 404);
    let keeper = world.keeper();
    for _ in 0..2 {
        let ask = MirrorAsk {
            create: !world.mirror().exists(),
            packages: vec!["signed".to_owned()],
            ..update()
        };
        assert!(world.fill(&keeper, &ask).unwrap().missed.is_empty());
    }
    assert_eq!(world.server.hits("/attested.json"), 1);
}

mod faults;

const TWO: [&str; 2] = ["arm64_tahoe", "x86_64_linux"];

impl World {
    /// Makes the archive of a package of Homebrew another one for a system. Returns its digest.
    fn only_for(&self, tag: &str, name: &str, version: &str) -> String {
        let archive = tar_gz(&[Entry::bin(
            &format!("{name}/{version}/bin/{name}"),
            &format!("#!/bin/sh\necho {name} {version} on {tag}\n"),
        )]);
        let digest = sha256(&archive);
        let path = format!("/bottles/{name}/blobs/sha256:{digest}");
        self.server.serve(&path, archive);
        let tag = Tag::parse(tag).unwrap();
        let mut formulas = self.formulas.clone();
        formulas[name]["bottle_checksum"] = json!(digest);
        let path = format!("/api/{}", plan::brew_catalog(&tag));
        let path = path.replacen("homebrew/", "", 1);
        self.server
            .serve(&path, self.brew_catalog_of(&tag, &formulas));
        digest
    }
}

fn without(systems: &[&str]) -> MirrorAsk {
    MirrorAsk {
        without: systems.iter().map(|&name| name.to_owned()).collect(),
        ..update()
    }
}

/// The names of the files of a mirror but `mirror.json`, and of those of its catalogs.
fn there(world: &World) -> BTreeSet<String> {
    let all = files(&world.mirror()).into_iter().map(|(name, _)| name);
    all.filter(|name| !name.starts_with("mirror.")).collect()
}

#[test]
fn a_mirror_can_be_rid_of_a_system() {
    let mut world = World::full();
    let keeper = world.keeper();
    let old = world.only_for(TWO[1], "app", "1.0");
    let mut ask = create(ALL);
    ask.systems = TWO.map(str::to_owned).into();
    world.fill(&keeper, &ask).unwrap();
    let first = there(&world);
    // An update keeps the files of before, those of both systems.
    world.package("app", "2.0", &["base"]);
    world.publish();
    let new = world.only_for(TWO[1], "app", "2.0");
    world.fill(&keeper, &update()).unwrap();
    let all = there(&world);
    assert!(all.is_superset(&first));

    let plan = world.plan(&keeper, &without(&TWO[1..])).unwrap();
    assert_eq!(plan.without, TWO[1..]);
    // Two of `app`, the catalog, and FERRO with what goes with it.
    assert_eq!((plan.leaving.files, plan.download.files), (7, 0));
    assert_eq!(plan.unneeded.files, 1, "that of the other system stays");
    let done = keeper.mirror_fill_by(plan, false, &mut Silent, &world.publisher(true));
    let done = done.unwrap();
    assert_eq!((done.removed.files, done.systems.len()), (7, 1));
    let mut gone: BTreeSet<String> = [&old, &new]
        .map(|digest| Mirror::file(&Sha256Hex::parse(digest).unwrap()))
        .into();
    gone.extend([&old, &new].map(|digest| Mirror::attestation(digest)));
    gone.insert("homebrew/internal/packages.x86_64_linux.jws.json".to_owned());
    for ending in ["", ".json", ".sha256", ".sigstore.json"] {
        gone.insert(format!("ferro/ferro-linux-x86_64.tar.gz{ending}"));
    }
    assert_eq!(&all - &there(&world), gone);
    assert!(world.check(&keeper).good);
    let info = keeper.mirror_show(&world.mirror().display().to_string());
    assert_eq!(info.unwrap().systems.len(), 1);

    // Nothing is left to do, nor said to be.
    let plan = world.plan(&keeper, &update()).unwrap();
    assert_eq!((plan.without.len(), plan.leaving.files), (0, 0));
    for (ask, why) in [
        (without(&TWO[1..]), "it is for arm64_tahoe"),
        (without(&TWO[..1]), "for no system"),
        (
            MirrorAsk {
                systems: vec![TWO[1].to_owned()],
                ..without(&TWO[1..])
            },
            "both to add and to take away",
        ),
    ] {
        let error = world.plan(&keeper, &ask).unwrap_err().to_string();
        assert!(error.contains(why), "{error}");
    }
    // One takes the place of the other.
    let ask = MirrorAsk {
        systems: vec![TWO[1].to_owned()],
        ..without(&TWO[..1])
    };
    world.fill(&keeper, &ask).unwrap();
    assert!(world.check(&keeper).good);
    let now = there(&world);
    let old = Sha256Hex::parse(&old).unwrap();
    let old = [Mirror::file(&old), Mirror::attestation(old.as_str())];
    assert!(now.is_superset(&(&gone - &BTreeSet::from(old))));
    assert!(!now.contains("ferro/ferro-macos-aarch64.tar.gz"));
}

/// The same FERRO is for two systems, and so are most files of FERRO's own.
#[test]
fn what_another_system_needs_stays() {
    let world = World::full();
    let keeper = world.keeper();
    let mut ask = create(ALL);
    ask.systems = ["arm64_tahoe", "arm64_sequoia"].map(str::to_owned).into();
    world.fill(&keeper, &ask).unwrap();
    let all = there(&world);
    // What could not be had today is no reason to keep what nobody wants.
    let api = |system: &str| format!("/api/internal/packages.{system}.jws.json");
    world.server.refuse(&api("arm64_tahoe"), 503);
    let done = world.fill(&keeper, &without(&["arm64_sequoia"])).unwrap();
    assert_eq!((done.removed.files, done.missed.len()), (1, 1), "{done:?}");
    let catalog = "homebrew/internal/packages.arm64_sequoia.jws.json";
    assert_eq!(&all - &there(&world), BTreeSet::from([catalog.to_owned()]));
    assert!(world.check(&keeper).good);
}

#[test]
fn a_system_that_is_half_taken_away_is_by_the_next_update() {
    let mut world = World::full();
    let mut keeper = world.keeper();
    let its = world.only_for(TWO[1], "app", "1.0");
    let its = world
        .mirror()
        .join(Mirror::file(&Sha256Hex::parse(&its).unwrap()));
    let mut ask = create(ALL);
    ask.systems = TWO.map(str::to_owned).into();
    world.fill(&keeper, &ask).unwrap();

    // Stopped before anything is removed: it still gives what it gave, for both.
    let path = world.package("app", "2.0", &["base"]);
    world.publish();
    world.server.hold_after(&path, 20);
    let plan = world.plan(&keeper, &without(&TWO[1..])).unwrap();
    let before = world.server.hits(&path);
    let stop = Stop::default();
    keeper.set_stop(stop.clone());
    let stopped = std::thread::scope(|scope| {
        scope.spawn(|| {
            while world.server.hits(&path) == before {
                std::thread::sleep(std::time::Duration::from_millis(5));
            }
            stop.ask();
        });
        keeper.mirror_fill_by(plan, false, &mut Silent, &world.publisher(true))
    });
    assert!(matches!(stopped, Err(Error::Stopped { .. })), "{stopped:?}");
    world.server.release(&path);
    keeper.set_stop(Stop::default());
    assert!(world.check(&keeper).good && its.is_file());

    // Something cannot be removed.
    let catalog = world
        .mirror()
        .join("homebrew/internal/packages.x86_64_linux.jws.json");
    let aside = world.dir.path().join("aside");
    fs::rename(&catalog, &aside).unwrap();
    fs::create_dir_all(catalog.join("in the way")).unwrap();
    let done = world.fill(&keeper, &update()).unwrap();
    assert!(!its.exists() && catalog.is_dir());
    assert!(
        done.notes.iter().any(|note| note.contains("tries again")),
        "{:?}",
        done.notes
    );
    assert!(world.check(&keeper).good);

    // The same as a power cut there: `mirror.json` no longer names the system.
    fs::remove_dir_all(&catalog).unwrap();
    fs::rename(&aside, &catalog).unwrap();
    // Named again, or not: it is known.
    let plan = world.plan(&keeper, &without(&TWO[1..])).unwrap();
    assert_eq!((plan.without.len(), plan.leaving.files), (1, 1));
    world.fill(&keeper, &update()).unwrap();
    assert!(!catalog.exists() && world.check(&keeper).good);
    let plan = world.plan(&keeper, &update()).unwrap();
    assert!(plan.without.is_empty());
}

/// Makes a mirror one that a FERRO of before made.
fn as_before(world: &World) {
    edit(world, |document| {
        document.as_object_mut().unwrap().remove("known").unwrap();
    });
}

fn edit(world: &World, change: impl FnOnce(&mut Value)) {
    let file = world.mirror().join(DOCUMENT);
    let mut document: Value = serde_json::from_slice(&fs::read(&file).unwrap()).unwrap();
    change(&mut document);
    fs::write(&file, document.to_string()).unwrap();
}

fn for_two(packages: &[&str]) -> MirrorAsk {
    MirrorAsk {
        systems: TWO.map(str::to_owned).into(),
        ..create(packages)
    }
}

/// Nothing tells which files of such a mirror are for one system alone: they are not guessed.
#[test]
fn a_mirror_of_a_ferro_of_before_keeps_the_files_until_they_are_pruned() {
    let world = World::full();
    let keeper = world.keeper();
    let its = world.only_for(TWO[1], "app", "1.0");
    let its = world
        .mirror()
        .join(Mirror::file(&Sha256Hex::parse(&its).unwrap()));
    world.fill(&keeper, &for_two(ALL)).unwrap();
    as_before(&world);
    let publisher = world.publisher(true);
    let plan = world.plan(&keeper, &without(&TWO[1..])).unwrap();
    assert_eq!((plan.leaving.files, plan.unneeded.files), (5, 1));
    let told = |notes: &[String], what: &str| notes.iter().any(|note| note.contains(what));
    assert!(
        told(&plan.notes, "which systems 1 of its files"),
        "{:?}",
        plan.notes
    );
    let done = keeper.mirror_fill_by(plan, false, &mut Silent, &publisher);
    assert_eq!(done.unwrap().removed.files, 5);
    assert!(its.is_file());
    let plan = world.plan(&keeper, &update()).unwrap();
    let done = keeper.mirror_fill_by(plan, true, &mut Silent, &publisher);
    assert_eq!(done.unwrap().removed.files, 1);
    assert!(!its.exists() && world.check(&keeper).good);

    // Once both systems were looked at, each with its own file, it is known.
    world
        .fill(
            &keeper,
            &MirrorAsk {
                create: false,
                ..for_two(&[])
            },
        )
        .unwrap();
    as_before(&world);
    world.fill(&keeper, &update()).unwrap();
    let plan = world.plan(&keeper, &without(&TWO[1..])).unwrap();
    assert_eq!((plan.leaving.files, plan.unneeded.files), (6, 0));
    assert!(!told(&plan.notes, "which systems"), "{:?}", plan.notes);
}

/// The first update by a FERRO that notes the systems does not know who needed a file before.
#[test]
fn a_file_that_another_system_may_have_needed_stays() {
    let mut world = World::full();
    let keeper = world.keeper();
    world.fill(&keeper, &for_two(ALL)).unwrap();
    as_before(&world);
    let app = world.formulas["app"]["bottle_checksum"].clone();
    let app = Mirror::file(&Sha256Hex::parse(app.as_str().unwrap()).unwrap());
    // Homebrew no longer has it for the Mac.
    let tag = Tag::parse(TWO[0]).unwrap();
    let formulas = world.formulas.clone();
    world.formulas.remove("app");
    let path = format!("/api/{}", plan::brew_catalog(&tag));
    let catalog = world.brew_catalog(&tag);
    world
        .server
        .serve(&path.replacen("homebrew/", "", 1), catalog);
    world.formulas = formulas;
    world.fill(&keeper, &update()).unwrap();

    let plan = world.plan(&keeper, &without(&TWO[1..])).unwrap();
    assert!(!plan.going.contains(&app));
    assert!(
        plan.notes
            .iter()
            .any(|note| note.contains("which systems 2 of its files")),
        "{:?}",
        plan.notes
    );
    let done = keeper.mirror_fill_by(plan, true, &mut Silent, &world.publisher(true));
    let done = done.unwrap();
    assert!(world.mirror().join(app).is_file());
    // Some were: what is said is about the others.
    assert_eq!(done.removed.files, 5);
    let said = |what: &str| done.notes.iter().any(|note| note.starts_with(what));
    assert!(
        said("nothing else was removed, as") && !said("nothing was"),
        "{:?}",
        done.notes
    );
}

/// A file is noted before it is brought: an interruption does not make it one nobody knows.
#[test]
fn what_was_brought_before_an_interruption_is_known() {
    let world = World::full();
    let keeper = world.keeper();
    let its = world.only_for(TWO[1], "app", "1.0");
    let its = Mirror::file(&Sha256Hex::parse(&its).unwrap());
    let plan = world.plan(&keeper, &for_two(ALL)).unwrap();
    // The names of FERRO's files cannot be written: it stops once the others are there.
    fs::create_dir_all(world.mirror()).unwrap();
    fs::write(world.mirror().join(FERRO), "in the way").unwrap();
    keeper
        .mirror_fill_by(plan, false, &mut Silent, &world.publisher(true))
        .unwrap_err();
    fs::remove_file(world.mirror().join(FERRO)).unwrap();
    assert!(world.mirror().join(&its).is_file());
    let done = world.fill(&keeper, &without(&TWO[1..])).unwrap();
    assert!(!world.mirror().join(&its).exists(), "{done:?}");
    assert!(world.check(&keeper).good);
}

#[test]
fn a_system_that_this_ferro_does_not_know_goes_too() {
    let world = World::full();
    let keeper = world.keeper();
    world.fill(&keeper, &create(ALL)).unwrap();
    // As a newer one wrote it, with nothing that is only for that system but its catalog.
    edit(&world, |document| {
        let name = json!("arm64_later");
        document["asked"]["systems"]
            .as_array_mut()
            .unwrap()
            .push(name.clone());
        let systems = document["made"]["systems"].as_array_mut().unwrap();
        let mut later = systems[0].clone();
        later["system"] = name.clone();
        systems.push(later);
        for (_, systems) in document["known"].as_object_mut().unwrap() {
            systems.as_array_mut().unwrap().push(name.clone());
        }
    });
    let catalog = world
        .mirror()
        .join("homebrew/internal/packages.arm64_later.jws.json");
    let theirs = world.mirror().join("ferro/ferro-macos-later.tar.gz");
    fs::write(&catalog, "{}").unwrap();
    fs::write(&theirs, "").unwrap();
    let done = world.fill(&keeper, &without(&["arm64_later"])).unwrap();
    assert!(!catalog.exists() && done.removed.files == 1);
    assert!(theirs.exists());
    assert!(
        done.notes
            .iter()
            .any(|note| note.contains("ferro/ferro-macos-later.tar.gz may be")),
        "{:?}",
        done.notes
    );
    // With nothing at all to remove, it is over too.
    edit(&world, |document| {
        document["leaving"] = json!(["../../arm64_later"])
    });
    world.fill(&keeper, &update()).unwrap();
    let plan = world.plan(&keeper, &update()).unwrap();
    assert!(plan.without.is_empty(), "{:?}", plan.without);
}

/// Others may write in `mirror.json`.
#[test]
fn a_digest_in_capitals_is_the_same_file() {
    let world = World::full();
    let keeper = world.keeper();
    world.fill(&keeper, &for_two(ALL)).unwrap();
    edit(&world, |document| {
        let known = document["known"].as_object_mut().unwrap();
        let names: Vec<String> = known.keys().cloned().collect();
        for name in names {
            known.remove(&name);
            known.insert(name.to_ascii_uppercase(), json!([TWO[1]]));
        }
    });
    let done = world.fill(&keeper, &without(&TWO[1..])).unwrap();
    assert_eq!(done.removed.files, 5);
    assert!(world.check(&keeper).good);
}
