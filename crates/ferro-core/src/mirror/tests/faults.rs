//! Mirrors that are false, old, damaged or written by someone else, and servers that are gone
//! while one is brought up to date.

use std::os::unix::fs::symlink;

use super::*;
use crate::Status;

/// The attestations of another package of npm.
const OTHERS: &str =
    include_str!("../../../../ferro-attest/tests/fixtures/npm-sigstore-3.0.0.json");

impl World {
    /// `ferro mirror update --prune`.
    fn pruned(&self, ferro: &Ferro) -> MirrorDone {
        let plan = self.plan(ferro, &update()).unwrap();
        let publisher = self.publisher(true);
        let done = ferro.mirror_fill_by(plan, true, &mut Silent, &publisher);
        done.unwrap()
    }

    /// What the addresses of FERRO answer from now on.
    fn ferro_answers(&self, status: u16) {
        for tag in Tag::all() {
            let archive = crate::selfupdate::archive_of(tag.platform());
            for name in [archive.as_str(), ARCHIVE] {
                for end in ["", ".json", ".sigstore.json", ".sha256"] {
                    self.server.refuse(&format!("/dl/{name}{end}"), status);
                }
            }
        }
    }

    /// The path of the catalog of Homebrew for a system.
    fn api(tag: &Tag) -> String {
        plan::brew_catalog(tag).replacen("homebrew/", "/api/", 1)
    }

    fn here(&self) -> Tag {
        self.machine("here").brew_tag().unwrap()
    }

    /// A machine with a network, and this mirror.
    fn connected(&self, name: &str) -> Ferro {
        let mut ferro = self.machine(name);
        ferro.update_official_from(&self.publisher(true));
        let place = self.mirror().display().to_string();
        ferro.set_config("download.mirror", &place).unwrap();
        ferro
    }
}

/// `text`, without what proves when it was signed: nobody can check it any more.
fn emptied(text: &str) -> String {
    let mut text: Value = serde_json::from_str(text).unwrap();
    for attestation in text["attestations"].as_array_mut().unwrap() {
        attestation["bundle"]["verificationMaterial"]["tlogEntries"] = json!([]);
    }
    text.to_string()
}

#[test]
fn an_attestation_of_a_mirror_counts_only_when_it_proves_the_project() {
    let mut world = World::new();
    attested(&mut world, PROJECT, NPM_ATTESTATIONS);
    let name = Mirror::attestation(&sha256(NPM_TARBALL));
    let file = world.mirror().join(name);
    fs::create_dir_all(file.parent().unwrap()).unwrap();
    // None that can be checked, or that of another package: the project has the right one.
    for (i, false_one) in [emptied(NPM_ATTESTATIONS), OTHERS.to_owned()]
        .iter()
        .enumerate()
    {
        fs::write(&file, false_one).unwrap();
        let mut ferro = world.connected(&format!("strict-{i}"));
        let required = "required";
        ferro.set_config("security.attestations", required).unwrap();
        own(&mut ferro, "signed").unwrap();
        let kept = fs::read(ferro.attestation_file(&sha256(NPM_TARBALL))).unwrap();
        assert!(kept == NPM_ATTESTATIONS.as_bytes(), "{i}: it was kept");
    }

    // The project does not answer: what the mirror says is no proof, and stays nowhere.
    world.server.refuse("/attested.json", 503);
    fs::write(&file, OTHERS).unwrap();
    let mut ferro = world.connected("blocked");
    let error = own(&mut ferro, "signed").unwrap_err().to_string();
    assert!(error.contains("the one of the mirror"), "{error}");
    fs::write(&file, emptied(NPM_ATTESTATIONS)).unwrap();
    ferro
        .set_config("security.attestations", "required")
        .unwrap();
    assert!(own(&mut ferro, "signed").is_err());
    assert!(!ferro.attestation_file(&sha256(NPM_TARBALL)).exists());
    world.server.refuse("/attested.json", 200);
    ferro.set_config("download.mirror", "").unwrap();
    own(&mut ferro, "signed").unwrap();
}

#[test]
fn a_mirror_does_not_hide_that_a_package_is_of_another_project() {
    let mut world = World::new();
    let other = "https://github.com/someone/else";
    attested(&mut world, other, NPM_ATTESTATIONS);
    let name = Mirror::attestation(&sha256(NPM_TARBALL));
    let file = world.mirror().join(name);
    fs::create_dir_all(file.parent().unwrap()).unwrap();
    fs::write(&file, emptied(NPM_ATTESTATIONS)).unwrap();
    let error = own(&mut world.connected("new"), "signed").unwrap_err();
    assert!(error.to_string().contains("not in"), "{error}");

    // True, and of a project that is not the one of this package.
    world.server.refuse("/attested.json", 503);
    fs::write(&file, NPM_ATTESTATIONS).unwrap();
    let error = own(&mut world.connected("true"), "signed").unwrap_err();
    assert!(error.to_string().contains("not in"), "{error}");

    // Whoever writes a mirror can attest anything in a repository of theirs.
    let formula = world.own["signed"].replace(&format!("repository = \"{other}\"\n"), "");
    world.own.insert("signed".to_owned(), formula);
    world.publish();
    world.server.refuse("/attested.json", 404);
    fs::write(&file, NPM_ATTESTATIONS).unwrap();
    let mut ferro = world.connected("undeclared");
    own(&mut ferro, "signed").unwrap();
    let installed = ferro.db.installed("signed").unwrap().unwrap();
    assert_eq!(installed.attestation, None);
}

/// The case a mirror is made for, from end to end.
#[test]
fn a_catalog_that_is_no_longer_published_is_the_one_of_the_mirror() {
    let mut world = World::full();
    let here = world.here();
    let mut others = Tag::all().filter(|tag| *tag != here);
    let (other, never) = (others.next().unwrap(), others.next().unwrap());
    let mut keeper = world.keeper();
    let mut ask = create(ALL);
    ask.systems = vec![here.to_string(), other.to_string()];
    world.fill(&keeper, &ask).unwrap();
    let day = |done: &MirrorDone, at: usize| done.systems[at].homebrew.clone().unwrap();
    let before = day(&world.fill(&keeper, &update()).unwrap(), 0);

    // Later, one of the two systems is no longer published.
    world.package("app", "2.0", &["base"]);
    world.own("later", "1.0.0", &[]);
    world.publish();
    world.server.refuse(&World::api(&other), 404);
    let done = world.fill(&keeper, &update()).unwrap();
    assert!(done.missed.is_empty(), "{done:?}");
    assert_eq!(day(&done, 1), before);
    assert!(day(&done, 0) > before, "{done:?}");
    assert_eq!(done.systems[0].packages[1].version, "2.0");
    assert_eq!(done.systems[1].packages[1].version, "1.0");
    let said = done.notes.join("\n");
    assert!(
        said.contains("no longer published") && said.contains(&before),
        "{said}"
    );

    // An older one for a while, as after a publication: it does not come back.
    let last = day(&done, 0);
    world.times -= 1;
    let old = world.brew_catalog(&here);
    world.times += 1;
    world.server.serve(&World::api(&here), old);
    let done = world.fill(&keeper, &update()).unwrap();
    assert_eq!(day(&done, 0), last);

    // Then none is. FERRO's own packages still come, and nothing that is there goes.
    for tag in Tag::all() {
        world.server.refuse(&World::api(&tag), 404);
    }
    keeper.update_official_from(&world.publisher(true));
    let ask = MirrorAsk {
        packages: vec!["later".to_owned()],
        systems: vec![never.to_string()],
        ..update()
    };
    let done = world.fill(&keeper, &ask).unwrap();
    let there = ["official/tool", "homebrew/app", "homebrew/cask/font-test"];
    let mut there = there.to_vec();
    there.push("official/later");
    let mut found = names(&done.systems[0]);
    found.sort_unstable();
    there.sort_unstable();
    assert_eq!(found, there);
    assert_eq!(day(&done, 0), last);
    // The system that never had one has the rest.
    assert_eq!(names(&done.systems[2]), ["official/tool", "official/later"]);
    let left: Vec<&str> = (done.systems[2].left_out.iter())
        .map(|left| left.name.as_str())
        .collect();
    assert_eq!(left, ["homebrew/app", "homebrew/cask/font-test"]);
    assert_eq!(world.pruned(&keeper).removed.files, 0);
    // One that did not answer may the next time: that one is a failure.
    world.server.refuse(&World::api(&here), 503);
    let done = world.fill(&keeper, &update()).unwrap();
    assert_eq!(done.missed.len(), 1, "{done:?}");
    assert!(names(&done.systems[0]).contains(&"homebrew/app"));
    assert!(world.check(&keeper).good);

    world.server.leave();
    let mut ferro = world.alone("new", &world.mirror());
    ferro.update_official_from(&world.publisher(false));
    assert_eq!(brew(&mut ferro, "app").unwrap(), ["base", "app"]);
    assert_eq!(own(&mut ferro, "later").unwrap(), ["later"]);

    // Nothing to begin with: there is no mirror to make.
    let publisher = world.publisher(true);
    let copy = world.dir.path().join("copy");
    let error = keeper.mirror_plan_by(&copy, &create(&["app"]), &publisher);
    let error = error.unwrap_err().to_string();
    assert!(error.contains("nothing to put in it"), "{error}");
}

/// Others may write on the disk of a mirror: what its names lead to is not written, nor
/// removed.
#[test]
fn a_link_in_a_mirror_leads_to_nothing() {
    let world = World::full();
    let keeper = world.keeper();
    world.fill(&keeper, &create(&["app"])).unwrap();
    let mirror = world.mirror();
    let outside = world.dir.path().join("outside");
    let digest = sha256(b"precious");
    let precious = [
        "note.txt".to_owned(),
        format!("{}/{digest}", &digest[..2]),
        format!("sha256/{}/{digest}", &digest[..2]),
        format!("{digest}.json"),
    ];
    for name in &precious {
        let file = outside.join(name);
        fs::create_dir_all(file.parent().unwrap()).unwrap();
        fs::write(file, "precious").unwrap();
    }
    let intact = |of: &str| {
        for name in &precious {
            let content = fs::read(outside.join(name)).unwrap_or_default();
            assert_eq!(content, b"precious", "{of}: {name}");
        }
    };
    let bucket = fs::read_dir(mirror.join("sha256")).unwrap().next().unwrap();
    let bucket = format!("sha256/{}", bucket.unwrap().file_name().display());
    for name in [
        "sha256",
        "attestations",
        "homebrew",
        "homebrew/internal",
        "ferro",
        "partial",
        &bucket,
    ] {
        let (place, aside) = (mirror.join(name), world.dir.path().join("aside"));
        let there = fs::rename(&place, &aside).is_ok();
        symlink(&outside, &place).unwrap();
        let plan = world.plan(&keeper, &update()).unwrap();
        let done = keeper.mirror_fill_by(plan, true, &mut Silent, &world.publisher(true));
        intact(name);
        let error = done.unwrap_err().to_string();
        assert!(error.contains("is a link"), "{name}: {error}");
        fs::remove_file(&place).unwrap();
        if there {
            fs::rename(&aside, &place).unwrap();
        }
    }

    let lock = mirror.join(LOCK);
    let _ = fs::remove_file(&lock);
    symlink(outside.join("note.txt"), &lock).unwrap();
    assert!(world.fill(&keeper, &update()).is_err());
    intact(LOCK);
    fs::remove_file(&lock).unwrap();

    // What was begun, by a name that leads elsewhere.
    let base = world.formulas["base"]["bottle_checksum"].as_str().unwrap();
    fs::remove_file(mirror.join(Mirror::file(&Sha256Hex::parse(base).unwrap()))).unwrap();
    let partial = mirror.join(PARTIAL);
    fs::create_dir_all(&partial).unwrap();
    symlink(
        outside.join("note.txt"),
        partial.join(format!("{base}.part")),
    )
    .unwrap();
    fs::hard_link(outside.join("note.txt"), partial.join(DOCUMENT)).unwrap();
    let done = world.fill(&keeper, &update()).unwrap();
    assert_eq!((done.brought.files, done.missed.len()), (1, 0), "{done:?}");
    intact(PARTIAL);
    assert!(world.check(&keeper).good);
}

#[test]
fn nothing_is_removed_that_may_be_the_last_there_is() {
    let mut world = World::full();
    let mut keeper = world.keeper();
    world.fill(&keeper, &create(&["app", "tool"])).unwrap();
    // Homebrew has it no more, and says so in a catalog of today.
    let app = world.formulas.remove("app").unwrap();
    world.publish();
    for _ in 0..2 {
        let done = world.pruned(&keeper);
        assert_eq!(done.removed.files, 0, "{done:?}");
        assert!(done.missed.is_empty() && done.systems[0].left_out[0].older);
        assert!(done.notes.join("\n").contains("homebrew/app"), "{done:?}");
    }
    // What the mirror never had keeps nothing.
    world.formulas.insert("app".to_owned(), app);
    world.publish();
    let mut plan = world.plan(&keeper, &update()).unwrap();
    assert!(plan.uncertain.is_empty(), "{:?}", plan.uncertain);
    world.package("none", "1.0", &[]);
    world.publish();
    keeper.brew_update().unwrap();
    world.formulas.remove("none");
    world.publish();
    let ask = MirrorAsk {
        packages: vec!["homebrew/none".to_owned()],
        ..update()
    };
    plan = world.plan(&keeper, &ask).unwrap();
    assert_eq!(plan.systems[0].left_out.len(), 1);
    assert!(plan.uncertain.is_empty(), "{:?}", plan.uncertain);

    // FERRO's servers are gone: the catalog of the mirror may name what the one here does not.
    world.package("app", "2.0", &["base"]);
    world.publish();
    world.fill(&keeper, &update()).unwrap();
    world.ferro_answers(503);
    let done = world.pruned(&keeper);
    assert_eq!(done.removed.files, 0, "{done:?}");
    world.ferro_answers(200);
    world.publish();
    keeper.update_official_from(&world.publisher(true));
    assert_eq!(world.pruned(&keeper).removed.files, 1);
}

/// A mirror of what is installed, brought up to date by a machine that has something else.
#[test]
fn what_is_no_longer_installed_is_named_before_it_goes() {
    let world = World::full();
    let mut keeper = world.keeper();
    own(&mut keeper, "library").unwrap();
    brew(&mut keeper, "app").unwrap();
    world.fill(&keeper, &create(&[])).unwrap();
    let mut second = world.machine("second");
    second.update_official_from(&world.publisher(true));
    own(&mut second, "library").unwrap();
    let plan = world.plan(&second, &update()).unwrap();
    assert_eq!(plan.dropped, ["homebrew/app"]);
    assert_eq!(plan.unneeded.files, 2);
}

#[test]
fn what_a_mirror_has_of_ferro_stays_when_its_servers_are_gone() {
    let world = World::full();
    let keeper = world.keeper();
    let made = world.fill(&keeper, &create(&["tool", "app"])).unwrap();
    let show = || {
        let info = keeper.mirror_show(&world.mirror().display().to_string());
        info.unwrap()
    };
    let official = show().official;
    assert!(official.is_some());
    // No answer: the next time may have one, and this one says that it failed.
    world.ferro_answers(503);
    let done = world.fill(&keeper, &update()).unwrap();
    assert_eq!(done.missed.len(), 2, "{done:?}");
    assert_eq!(done.systems, made.systems);
    assert_eq!(show().official, official);
    assert!(world.check(&keeper).good);
    // Still looked at.
    let archive = crate::selfupdate::archive_of(world.here().platform());
    fs::write(world.mirror().join(FERRO).join(&archive), "").unwrap();
    assert_eq!(world.check(&keeper).problems.len(), 1);
}

#[test]
fn what_is_damaged_is_found_and_put_right() {
    let mut world = World::new();
    attested(&mut world, PROJECT, NPM_ATTESTATIONS);
    world.package("app", "1.0", &[]);
    world.publish();
    let keeper = world.keeper();
    world.fill(&keeper, &create(&["signed", "app"])).unwrap();
    let old = world.brew_catalog(&world.here());
    world.publish();
    world.fill(&keeper, &update()).unwrap();
    assert!(world.check(&keeper).good);
    let mirror = world.mirror();
    let archive = crate::selfupdate::archive_of(world.here().platform());
    let attestation = Mirror::attestation(&sha256(NPM_TARBALL));
    let cut = fs::read(mirror.join(format!("{FERRO}/{ARCHIVE}.json"))).unwrap();
    let empty = emptied(NPM_ATTESTATIONS);
    let other = json!({ "version": 1, "sha256": sha256(b"another") }).to_string();
    for (name, content) in [
        (format!("{FERRO}/{archive}.sigstore.json"), Some(&b"{}"[..])),
        (format!("{FERRO}/{archive}.sha256"), None),
        (format!("{FERRO}/{ARCHIVE}.json"), Some(&cut[..20])),
        (format!("{FERRO}/{ARCHIVE}.json"), Some(other.as_bytes())),
        (attestation.clone(), Some(OTHERS.as_bytes())),
        (attestation.clone(), Some(empty.as_bytes())),
        (attestation.clone(), Some(NONE.as_bytes())),
        (attestation, None),
        // Homebrew signed it, another day.
        (plan::brew_catalog(&world.here()), Some(&old[..])),
    ] {
        let file = mirror.join(&name);
        match content {
            Some(content) => fs::write(&file, content).unwrap(),
            None => fs::remove_file(&file).unwrap(),
        }
        let check = world.check(&keeper);
        assert_eq!(check.problems.len(), 1, "{name}: {check:?}");
        // The project is asked once whether it has any, and that is what is written.
        if content == Some(NONE.as_bytes()) {
            fs::remove_file(&file).unwrap();
        }
        let done = world.fill(&keeper, &update()).unwrap();
        assert!(done.missed.is_empty(), "{name}: {done:?}");
        let check = world.check(&keeper);
        assert!(check.good, "{name}: {check:?}");
    }
}

/// The first address of FERRO is out of reach: the second one knows better than a mirror.
#[test]
fn the_mirror_is_asked_after_all_the_addresses() {
    let mut world = World::full();
    let keeper = world.keeper();
    world.fill(&keeper, &create(&["tool"])).unwrap();
    world.ferro = "999.1.0".to_owned();
    world.publish();
    let gone = TestServer::start();
    gone.leave();
    let mut publisher = world.publisher(true);
    let there = publisher.sources[0].clone();
    publisher.sources = vec![gone.url("/dl"), there.clone()];
    let sources = &publisher.sources;
    // The mirror has a copy of what the first address published: only the settings can give
    // another one than FERRO's own.
    let from_there = |name: &str| {
        let mut ferro = world.connected(name);
        ferro.set_config("homebrew.api", &gone.url("/dl")).unwrap();
        ferro
    };
    for file in fs::read_dir(world.mirror().join(FERRO)).unwrap() {
        let file = file.unwrap();
        let to = world.mirror().join(HOMEBREW).join(file.file_name());
        fs::create_dir_all(to.parent().unwrap()).unwrap();
        fs::copy(file.path(), to).unwrap();
    }
    let checked = |ferro: &Ferro, sources: &[String]| {
        let found = ferro.self_check(sources).unwrap().published;
        (found.version, found.mirrored)
    };
    let ferro = from_there("new");
    assert_eq!(checked(&ferro, sources), ("999.1.0".to_owned(), false));
    assert_eq!(checked(&ferro, &sources[..1]), ("999.0.0".to_owned(), true));

    // The same goes for its catalog.
    let mut ferro = from_there("other");
    ferro.update_official_from(&publisher);
    assert_eq!(ferro.official().version, Some(90_002));
    assert_eq!(ferro.official().source.unwrap(), there);
    let mut ferro = world.alone("alone", &world.mirror());
    ferro.update_official_from(&world.publisher(false));
    assert_eq!(ferro.official().version, Some(90_001));
    assert!(ferro.official().source.unwrap().contains("from the mirror"));
}

/// One of any size may be there: it is not read whole to know that it is false.
#[test]
fn a_catalog_of_a_mirror_that_is_too_large_is_left_there() {
    let world = World::full();
    world.fill(&world.keeper(), &create(&["app"])).unwrap();
    let catalog = world.mirror().join(plan::brew_catalog(&world.here()));
    let file = fs::File::create(catalog).unwrap();
    file.set_len(512 * 1024 * 1024 + 1).unwrap();
    let ferro = world.alone("new", &world.mirror());
    let error = ferro.brew_update().unwrap_err().to_string();
    assert!(error.contains("does not have it"), "{error}");
}

#[test]
fn the_day_of_the_catalog_of_a_mirror_is_known() {
    let world = World::full();
    let made = world.fill(&world.keeper(), &create(&["app"])).unwrap();
    let day = made.systems[0].homebrew.clone();
    let mut ferro = world.alone("new", &world.mirror());
    assert_eq!(ferro.brew_mirrored(), None);
    let refreshed = ferro.brew_update().unwrap();
    assert_eq!(refreshed, ferro_brew::store::Refreshed::Mirrored);
    assert_eq!(ferro.brew_mirrored(), day);
    let checks = ferro.doctor();
    let check = checks.iter().find(|check| check.name == "homebrew catalog");
    let check = check.unwrap();
    assert!(check.status == Status::Ok && check.detail.contains(&day.unwrap()));
    // Read once a day, as the one that is published.
    let hits = |world: &World| world.server.hits(&World::api(&world.here()));
    assert!(!ferro.brew_to_download().unwrap());
    // It says nothing of what is published: once that can be asked for, it is.
    let before = hits(&world);
    ferro.set_config("download.mirror_only", "false").unwrap();
    assert!(ferro.brew_to_download().unwrap());
    ferro.brew_index().unwrap();
    assert_eq!((hits(&world), ferro.brew_mirrored()), (before + 1, None));
}

/// Anybody may have written `mirror.json`.
#[test]
fn what_a_mirror_says_of_itself_does_not_command_the_terminal() {
    let world = World::full();
    let keeper = world.keeper();
    world.fill(&keeper, &create(&["tool"])).unwrap();
    let file = world.mirror().join(DOCUMENT);
    let mut document: Value = serde_json::from_slice(&fs::read(&file).unwrap()).unwrap();
    let packages = document["asked"]["packages"].as_array_mut().unwrap();
    packages.push("homebrew/\u{1b}[2J".into());
    let files = document["made"]["files"].as_object_mut().unwrap();
    for name in ["\u{1b}[31mred", "other"] {
        files.insert(name.to_owned(), json!({ "bytes": 1u64 << 63, "of": "x" }));
    }
    fs::write(&file, document.to_string()).unwrap();
    let info = keeper.mirror_show(&world.mirror().display().to_string());
    let info = info.unwrap();
    assert_eq!(info.files.bytes, u64::MAX);
    let check = world.check(&keeper);
    let plain = |text: &String| !text.contains('\u{1b}');
    assert!(info.asked.iter().all(plain) && check.problems.iter().all(plain));
    let plan = world.plan(&keeper, &update()).unwrap();
    let mut left = plan.systems[0].left_out.iter();
    assert!(left.all(|left| plain(&left.name)));
    document["asked"]["systems"] = json!(["\u{1b}[2J"]);
    fs::write(&file, document.to_string()).unwrap();
    let error = world.plan(&keeper, &update()).unwrap_err().to_string();
    assert!(plain(&error), "{error}");
}

/// The one of the mirror is the first a new machine has: it has to know mirrors.
#[test]
fn an_older_ferro_in_a_mirror_is_told() {
    let mut world = World::full();
    let told = |world: &World| {
        let plan = world.plan(&world.machine("keeper"), &create(&["app"]));
        plan.unwrap().notes.join("\n").contains("FERRO 0.1.0")
    };
    assert!(!told(&world));
    world.ferro = "0.1.0".to_owned();
    world.publish();
    assert!(told(&world));
}

#[test]
fn an_attestation_that_could_not_be_had_is_not_forgotten() {
    let mut world = World::new();
    attested(&mut world, PROJECT, NPM_ATTESTATIONS);
    world.server.refuse("/attested.json", 403);
    let keeper = world.keeper();
    let done = world.fill(&keeper, &create(&["signed"])).unwrap();
    assert_eq!(done.missed.len(), 1, "{done:?}");
    // The package is there: a machine that does not require one can have it.
    assert_eq!(names(&done.systems[0]), ["official/signed"]);
    let notes = || {
        let info = keeper.mirror_show(&world.mirror().display().to_string());
        let (shown, check) = (info.unwrap().notes, world.check(&keeper));
        assert!(check.good && shown == check.notes, "{check:?}");
        shown
    };
    assert!(notes()[0].contains("required"), "{:?}", notes());
    // The file of another system, of the same package: it is said once.
    let file = world.mirror().join(DOCUMENT);
    let before = fs::read(&file).unwrap();
    let mut document: Value = serde_json::from_slice(&before).unwrap();
    let files = document["made"]["files"].as_object_mut().unwrap();
    let one = files.values().next().unwrap().clone();
    files.insert(sha256(b"another"), one);
    fs::write(&file, document.to_string()).unwrap();
    let info = keeper.mirror_show(&world.mirror().display().to_string());
    assert_eq!(info.unwrap().notes.len(), 1);
    fs::write(&file, before).unwrap();
    world.server.refuse("/attested.json", 200);
    assert!(world.fill(&keeper, &update()).unwrap().missed.is_empty());
    assert!(notes().is_empty());
}

#[test]
fn a_directory_in_the_place_of_a_file_stops_only_that_file() {
    let world = World::full();
    let keeper = world.keeper();
    world.fill(&keeper, &create(&["app", "tool"])).unwrap();
    let base = world.formulas["base"]["bottle_checksum"].as_str().unwrap();
    let file = Mirror::file(&Sha256Hex::parse(base).unwrap());
    let file = world.mirror().join(file);
    fs::remove_file(&file).unwrap();
    fs::create_dir(&file).unwrap();
    let done = world.fill(&keeper, &update()).unwrap();
    assert!(done.missed.is_empty() && file.is_file(), "{done:?}");
    fs::remove_file(&file).unwrap();
    fs::create_dir_all(file.join("something")).unwrap();
    let done = world.fill(&keeper, &update()).unwrap();
    assert!(done.missed[0].why.contains("remove it"), "{done:?}");
    assert_eq!(names(&done.systems[0]), ["official/tool"]);
    // Whose disk it is stays unsaid.
    let text = fs::read_to_string(world.mirror().join(DOCUMENT)).unwrap();
    assert!(!text.contains(&world.dir.path().display().to_string()));
}

#[test]
fn a_mirror_is_itself_behind_its_address_too() {
    let world = World::full();
    let mut keeper = world.keeper();
    world.fill(&keeper, &create(&["app"])).unwrap();
    let address = world.server.serve_tree("/mine", &world.mirror());
    keeper.set_config("download.mirror", &address).unwrap();
    keeper.set_config("download.mirror_only", "true").unwrap();
    let error = world.plan(&keeper, &update()).unwrap_err().to_string();
    assert!(error.contains("this very mirror"), "{error}");
    keeper.set_config("download.mirror_only", "false").unwrap();
    let asked = world.server.asked().len();
    world.fill(&keeper, &update()).unwrap();
    let asked = world.server.asked().split_off(asked);
    let mine = asked.iter().filter(|path| path.starts_with("/mine/"));
    assert!(
        mine.clone().all(|path| path.ends_with(DOCUMENT)),
        "{asked:?}"
    );
}

/// No machine takes a catalog of FERRO after 45 days.
#[test]
fn a_catalog_of_ferro_that_expired_is_told_with_what_to_do() {
    let mut world = World::full();
    let keeper = world.keeper();
    world.fill(&keeper, &create(&["tool"])).unwrap();
    world.days = -1;
    let old = world.official();
    let ferro = world.mirror().join(FERRO);
    for (name, content) in &old {
        fs::write(ferro.join(name), content).unwrap();
    }
    let file = world.mirror().join(DOCUMENT);
    let mut document: Value = serde_json::from_slice(&fs::read(&file).unwrap()).unwrap();
    let day = ferro_model::format_date(ferro_db::now() - 86_400);
    document["made"]["official"]["expires"] = day.into();
    fs::write(&file, document.to_string()).unwrap();
    let info = keeper.mirror_show(&world.mirror().display().to_string());
    let check = world.check(&keeper);
    for notes in [&info.unwrap().notes, &check.notes] {
        assert!(notes[0].contains("expired on"), "{notes:?}");
        assert!(notes[0].contains("`ferro mirror update`"), "{notes:?}");
    }
    assert!(check.good);
    let mut ferro = world.alone("new", &world.mirror());
    let updated = ferro.update_official_from(&world.publisher(false));
    assert!(
        updated.notes[0].contains("`ferro mirror update`"),
        "{updated:?}"
    );
    // With the servers gone too, it stays, and it is said again.
    world.ferro_answers(503);
    let done = world.fill(&keeper, &update()).unwrap();
    assert!(done.notes.join("\n").contains("expired on"), "{done:?}");
}

#[test]
fn an_application_by_language_is_there_in_one() {
    let mut world = World::full();
    let digest = world.casks["font-test"]["sha256"].clone();
    let font = world.casks.get_mut("font-test").unwrap();
    font["language_variations"] = json!([
        { ":languages": ["en"], ":default": true, ":overrides": { "sha256": digest } },
    ]);
    world.publish();
    let done = world
        .fill(&world.keeper(), &create(&["font-test"]))
        .unwrap();
    assert!(done.notes.join("\n").contains("`en`"), "{done:?}");
    let file = Mirror::file(&Sha256Hex::parse(digest.as_str().unwrap()).unwrap());
    fs::remove_file(world.mirror().join(file)).unwrap();
    // The command that adds a package would add it in the same one.
    let ferro = world.alone("new", &world.mirror());
    let options = CaskOptions::default();
    let font = ["font-test".to_owned()];
    let plan = ferro.cask_plan(&font, Mode::Install, &options).unwrap();
    let error = { ferro }.cask_install(&plan, &options, &mut Silent);
    let error = error.unwrap_err().to_string();
    assert!(error.contains("by language"), "{error}");
    assert!(!error.contains("ferro mirror update"), "{error}");
}
