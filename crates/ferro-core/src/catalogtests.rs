use ferro_testkit::{Entry, Sigstore, TempDir, TestServer, Workflow, tar_gz};

use super::*;

/// The site of FERRO, whose CI is trusted through a Sigstore made up for the test.
struct Site {
    dir: TempDir,
    server: TestServer,
    sigstore: Sigstore,
}

/// A catalog to publish. By default, one that must be accepted.
struct Published {
    version: u64,
    /// What the archive holds, but its header.
    files: Vec<(String, String)>,
    /// The number announced beside it, when it is not its own.
    announced: Option<u64>,
    expires_in_days: i64,
    signed_as: &'static str,
    signer: Workflow,
}

fn ci(branch: &str) -> Workflow {
    Workflow {
        repository: "https://github.com/maxlestage/FERRO".to_owned(),
        path: ".github/workflows/ci.yml".to_owned(),
        branch: branch.to_owned(),
    }
}

/// The official package that the tests take, called jq there: any of them can be withdrawn
/// one day.
fn name() -> String {
    let (file, text) = ferro_registry::OFFICIAL.first().unwrap();
    ferro_formula::parse(text, file).unwrap().package.name
}

/// The formula of jq embedded in FERRO, at another version.
fn jq(version: &str) -> (String, String) {
    let (file, text) = ferro_registry::OFFICIAL.first().unwrap();
    let there = ferro_formula::parse(text, file).unwrap().package;
    let text = text.replace(
        &format!("version = \"{}\"", there.version),
        &format!("version = \"{version}\""),
    );
    let name = there.name;
    (format!("formulas/{name}/{name}.toml"), text)
}

fn catalog(version: u64, of_jq: &str) -> Published {
    Published {
        version,
        files: vec![jq(of_jq)],
        announced: None,
        expires_in_days: 45,
        signed_as: ARCHIVE,
        signer: ci("dev"),
    }
}

impl Published {
    fn archive(&self) -> Vec<u8> {
        let day = |days: i64| ferro_model::format_date(ferro_db::now() + days * 86_400);
        let header = format!(
            "kind = \"ferro-catalog\"\nschema = 1\nversion = {}\ncreated = \"{}\"\nexpires = \"{}\"\n",
            self.version,
            day(self.expires_in_days - 45),
            day(self.expires_in_days),
        );
        let mut entries = vec![Entry::file("catalog.toml", &header)];
        entries.extend(
            self.files
                .iter()
                .map(|(name, text)| Entry::file(name, text)),
        );
        tar_gz(&entries)
    }
}

impl Site {
    fn new() -> Site {
        Site {
            dir: TempDir::new("catalog"),
            server: TestServer::start(),
            sigstore: Sigstore::new(1),
        }
    }

    /// A FERRO that uses the published catalog, although no CI built it.
    fn ferro(&self) -> Ferro {
        let mut ferro = Ferro::open(Paths::at(self.dir.path().join("ferro"))).unwrap();
        ferro.set_config("registry.official", "published").unwrap();
        ferro
    }

    /// Publishes the four files at `place` (`dl`, `r2`).
    fn publish(&self, place: &str, published: &Published) {
        let archive = published.archive();
        let bundle = self
            .sigstore
            .attest(published.signed_as, &archive, &published.signer);
        self.publish_archive(place, published, archive, Some(bundle));
    }

    fn publish_archive(
        &self,
        place: &str,
        published: &Published,
        archive: Vec<u8>,
        bundle: Option<String>,
    ) {
        let digest = ferro_testkit::sha256(&archive);
        let version = published.announced.unwrap_or(published.version);
        let file = |end: &str| format!("/{place}/{ARCHIVE}{end}");
        // `later`: what another FERRO may add there.
        self.server.serve(
            &file(".json"),
            format!("{{\"version\":{version},\"sha256\":\"{digest}\",\"later\":[]}}"),
        );
        self.server.serve(&file(""), archive);
        if let Some(bundle) = bundle {
            self.server.serve(&file(".sigstore.json"), bundle);
        }
    }

    fn publisher(&self, places: &[&str]) -> Publisher {
        Publisher {
            sources: places
                .iter()
                .map(|place| self.server.url(&format!("/{place}")))
                .collect(),
            signer: Signer::default(),
            trust: TrustRoot::parse(&self.sigstore.trusted_root()).unwrap(),
            embedded: 30_000,
        }
    }

    fn update(&self, ferro: &mut Ferro) -> TapUpdate {
        ferro.update_official_from(&self.publisher(&["dl"]))
    }
}

/// The version of jq a FERRO started now would install.
fn jq_of(ferro: &Ferro) -> String {
    let again = Ferro::open(ferro.paths.clone()).unwrap();
    let spec = ferro_model::PackageSpec::parse(&name()).unwrap();
    let found = again.registries().find(&spec).unwrap();
    found.formula.package.version.clone()
}

fn embedded_jq() -> String {
    let set = ferro_registry::RegistrySet::official();
    let spec = ferro_model::PackageSpec::parse(&name()).unwrap();
    set.find(&spec).unwrap().formula.package.version.clone()
}

#[test]
fn a_catalog_published_by_the_ci_is_used_from_then_on() {
    let site = Site::new();
    let mut ferro = site.ferro();
    // Nothing is published yet: as before, and nothing to say.
    let report = site.update(&mut ferro);
    assert!(
        report.notes.is_empty() && report.error.is_none(),
        "{report:?}"
    );
    assert!(!ferro.official().published);
    assert!(!ferro.paths.catalog().exists());

    site.publish("dl", &catalog(40_101, "1.90.0"));
    let report = site.update(&mut ferro);
    assert_eq!(
        (report.formulas, report.notes.len()),
        (Some(1), 0),
        "{report:?}"
    );
    assert!(report.created.is_some());
    assert_eq!(jq_of(&ferro), "1.90.0");
    let official = Ferro::open(ferro.paths.clone()).unwrap().official();
    assert!(official.published && official.refreshed);
    assert_eq!(official.version, Some(40_101));
    assert_eq!(official.source, Some(site.server.url("/dl")));
    let (_, attestation) = ferro.official_verify_by(&site.publisher(&[])).unwrap();
    assert_eq!(attestation.unwrap().subject.as_deref(), Some(ARCHIVE));

    // The same one is not downloaded again.
    site.update(&mut ferro);
    assert_eq!(site.server.hits(&format!("/dl/{ARCHIVE}")), 1);
    assert_eq!(site.server.hits(&format!("/dl/{ARCHIVE}.json")), 3);

    // A newer one, from master; nothing of the previous one stays on the disk.
    let mut newer = catalog(40_201, "1.91.0");
    newer.signer = ci("master");
    site.publish("dl", &newer);
    site.update(&mut ferro);
    assert_eq!(jq_of(&ferro), "1.91.0");
    let files = std::fs::read_dir(ferro.paths.catalog()).unwrap();
    assert_eq!(files.count(), 3);
    assert_eq!(std::fs::read_dir(ferro.paths.tmp()).unwrap().count(), 0);

    // Turned off: the embedded one.
    ferro.set_config("registry.official", "embedded").unwrap();
    assert_eq!(jq_of(&ferro), embedded_jq());
    assert!(ferro.update(None).unwrap().is_empty());
}

/// The published catalog tells nobody what to install, whatever is in it.
#[test]
fn a_catalog_brings_no_policy() {
    let site = Site::new();
    let mut ferro = site.ferro();
    let mut published = catalog(40_101, "1.90.0");
    let place = ferro_registry::carried::PLACE.to_owned();
    let rules = "[packages]\ndeny = [\"*\"]\n";
    published.files.push((place, rules.to_owned()));
    site.publish("dl", &published);
    let report = site.update(&mut ferro);
    assert!(
        report.error.is_none() && report.policy.is_none(),
        "{report:?}"
    );
    assert!(ferro.policies().is_empty());
    assert!(ferro.policy_to_follow(OFFICIAL_REGISTRY).is_err());
}

/// What the projects say travels with the catalog, and never keeps it from being used.
#[test]
fn a_catalog_says_when_the_projects_released_their_latest_version() {
    let site = Site::new();
    let mut ferro = site.ferro();
    let formula = |text: &str| ferro_formula::parse(text, "official").unwrap();
    let (_, text) = jq("1.90.0");
    let repository = formula(&text).package.repository.unwrap();
    let said = |text: String| {
        let mut published = catalog(40_101, "1.90.0");
        let file = ferro_registry::projects::PLACE.to_owned();
        published.files.push((file, text));
        published
    };
    let line = format!(
        "{} = {{ repository = \"{repository}\", latest = \"1.91.0\", released = \"2026-12-20\" }}\n",
        name()
    );
    let file = format!("schema = 1\nchecked = \"2026-12-28\"\n[packages]\n{line}");
    site.publish("dl", &said(file));
    let report = site.update(&mut ferro);
    assert!(report.notes.is_empty(), "{report:?}");
    let target = crate::Target::parse(&name()).unwrap();
    let release = ferro.info(&target).unwrap().release.unwrap();
    assert_eq!(
        (release.version.as_str(), release.on.as_str()),
        ("1.91.0", "2026-12-20")
    );
    assert_eq!(release.checked, "2026-12-28");
    assert_eq!(release.registry_has.as_deref(), Some("1.90.0"));
    let projects = |ferro: &Ferro| ferro.tap_info(OFFICIAL_REGISTRY).unwrap().projects;
    let known = crate::TapProjects::Known {
        checked: "2026-12-28".to_owned(),
        packages: 1,
    };
    assert_eq!(projects(&ferro), Some(known));

    // One of a later FERRO: every formula is there, and only `tap info` speaks of it.
    let mut later = said("schema = 2\n".to_owned());
    later.version = 40_201;
    site.publish("dl", &later);
    let report = site.update(&mut ferro);
    assert!(report.notes.is_empty() && report.formulas == Some(1));
    assert!(ferro.official().unreadable.is_empty());
    assert_eq!(ferro.info(&target).unwrap().release, None);
    assert!(ferro.registries().warnings().is_empty());
    assert!(matches!(
        projects(&ferro),
        Some(crate::TapProjects::Unreadable { problem }) if problem.contains("schema 2")
    ));

    // A catalog without it says nothing.
    site.publish("dl", &catalog(40_301, "1.90.0"));
    site.update(&mut ferro);
    assert_eq!(projects(&ferro), None);
}

/// A version of FERRO's own registry, embedded or not, withdrawn between two versions of
/// FERRO.
#[test]
fn a_catalog_withdraws_a_version() {
    let site = Site::new();
    let mut ferro = site.ferro();
    let version = embedded_jq();
    let mut withdrawn = catalog(40_101, "0.1.0");
    withdrawn.files.push((
        format!("formulas/{0}/{version}.withdrawn", name()),
        format!(
            "schema = 1\nname = \"{}\"\nversion = \"{version}\"\ndate = \"2026-12-23\"\nseverity = \"broken\"\nreason = \"it loses data\"\n",
            name()
        ),
    ));
    let asked = [crate::Target::parse(&format!("{}@{version}", name())).unwrap()];
    let plan = |ferro: &Ferro| ferro.plan_install(&asked, crate::InstallOptions::default());
    plan(&ferro).unwrap();
    site.publish("dl", &withdrawn);
    site.update(&mut ferro);
    let refused = plan(&ferro).unwrap_err().to_string();
    let said = format!("registry `official` withdrew {version} on 2026-12-23 as broken");
    assert!(refused.contains(&said), "{refused}");
    // Known also while the catalog that says so is damaged, and the one embedded is used.
    let state = read_state(&ferro.paths).unwrap().unwrap();
    let [archive, _] = files(&ferro.paths, &state.sha256);
    std::fs::write(&archive, "damaged").unwrap();
    let refused = plan(&Ferro::open(ferro.paths.clone()).unwrap()).unwrap_err();
    assert!(refused.to_string().contains(&said), "{refused}");
    ferro.set_config("registry.official", "embedded").unwrap();
    plan(&Ferro::open(ferro.paths.clone()).unwrap()).unwrap();
    ferro.set_config("registry.official", "published").unwrap();
    // Taken back.
    site.publish("dl", &catalog(40_201, &version));
    site.update(&mut ferro);
    plan(&ferro).unwrap();
}

#[test]
fn a_catalog_that_cannot_be_trusted_changes_nothing() {
    let site = Site::new();
    let mut ferro = site.ferro();
    site.publish("dl", &catalog(40_101, "1.90.0"));
    site.update(&mut ferro);
    let there = std::fs::read(state_file(&ferro.paths)).unwrap();

    let mut refused = |why: &str| {
        let report = site.update(&mut ferro);
        assert!(report.error.is_none(), "{report:?}");
        assert!(
            report.notes.len() == 1 && report.notes[0].contains(why),
            "{why}: {report:?}"
        );
        assert_eq!(
            std::fs::read(state_file(&ferro.paths)).unwrap(),
            there,
            "{why}"
        );
        assert_eq!(jq_of(&ferro), "1.90.0", "{why}");
    };
    let bad = |change: &dyn Fn(&mut Published)| {
        let mut published = catalog(40_201, "6.6.6");
        change(&mut published);
        published
    };

    // Signed, but not by the CI of FERRO on dev or master.
    site.publish("dl", &bad(&|p| p.signer = ci("someone")));
    refused("not by the CI of");
    site.publish(
        "dl",
        &bad(&|p| p.signer.repository = "https://github.com/someone/FERRO".to_owned()),
    );
    refused("not by the CI of");
    site.publish(
        "dl",
        &bad(&|p| p.signer.path = ".github/workflows/other.yml".to_owned()),
    );
    refused("not by the CI of");
    // By the CI, but as another file: the archive of a binary, for instance.
    site.publish("dl", &bad(&|p| p.signed_as = "ferro-linux-x86_64.tar.gz"));
    refused("it was signed as ferro-linux-x86_64.tar.gz");
    // An older one, announced as a new one.
    site.publish(
        "dl",
        &bad(&|p| (p.version, p.announced) = (30_501, Some(40_201))),
    );
    refused("it is catalog 30501, not 40201 as published");
    // Expired, or without anything this FERRO can read.
    site.publish("dl", &bad(&|p| p.expires_in_days = 0));
    refused("it expired on");
    site.publish(
        "dl",
        &bad(&|p| p.files = vec![("formulas/new/new.toml".to_owned(), "schema = 2".to_owned())]),
    );
    refused("can read none of its formulas");

    // By nobody, or by those that only another trust root knows.
    let good = bad(&|_| {});
    let archive = good.archive();
    let other = Sigstore::new(2).attest(ARCHIVE, &archive, &ci("dev"));
    site.publish_archive("dl", &good, archive.clone(), Some(other));
    refused("its signature is refused");
    site.publish_archive("dl", &good, archive.clone(), Some("{}".to_owned()));
    refused("its signature is refused");
    // The signature of another catalog.
    let signature = |published: &Published| {
        site.sigstore
            .attest(ARCHIVE, &published.archive(), &published.signer)
    };
    let another = signature(&catalog(40_201, "1.91.0"));
    site.publish_archive("dl", &good, archive, Some(another));
    refused("its signature is refused");
    // A binary signed under the name of the catalog: it says what it is.
    let binary = tar_gz(&[Entry::bin("ferro", "#!/bin/sh\n")]);
    let signed = site.sigstore.attest(ARCHIVE, &binary, &ci("dev"));
    site.publish_archive("dl", &good, binary, Some(signed));
    refused("not a catalog of FERRO");
    // Not the archive announced.
    site.publish("dl", &good);
    site.server
        .serve(&format!("/dl/{ARCHIVE}"), b"something else".to_vec());
    refused("the SHA-256 published with it");
    // More than a catalog, its signature or what announces it can be.
    let serve = |end: &str, most: usize| {
        let file = format!("/dl/{ARCHIVE}{end}");
        site.server.serve(&file, vec![b' '; most + 1]);
    };
    for (end, most) in ["", ".sigstore.json", ".json"]
        .into_iter()
        .zip([MOST[1], MOST[2], MOST[0]])
    {
        site.publish("dl", &good);
        serve(end, most);
        refused(&format!("{end} answered more than {most} bytes"));
    }
    // What announces it is not readable.
    site.server
        .serve(&format!("/dl/{ARCHIVE}.json"), "<html>".to_owned());
    refused("not refreshed");

    // The same, but as it should be.
    site.publish("dl", &good);
    site.update(&mut ferro);
    assert_eq!(jq_of(&ferro), "6.6.6");
}

#[test]
fn an_older_catalog_never_comes_back() {
    let site = Site::new();
    let mut ferro = site.ferro();
    // Older than the one embedded (30000).
    site.publish("dl", &catalog(29_901, "1.89.0"));
    site.update(&mut ferro);
    assert!(!ferro.paths.catalog().exists());

    site.publish("dl", &catalog(40_201, "1.91.0"));
    site.update(&mut ferro);
    site.publish("dl", &catalog(40_101, "1.90.0"));
    let report = site.update(&mut ferro);
    assert!(report.notes[0].contains("(40101) is older"), "{report:?}");
    assert_eq!(jq_of(&ferro), "1.91.0");
    // Another one under the same number is not a repair of the one here.
    site.publish("dl", &catalog(40_201, "1.92.0"));
    site.update(&mut ferro);
    assert_eq!(jq_of(&ferro), "1.91.0");

    // A FERRO that embeds a newer one uses its own.
    assert!(in_place(&ferro.paths, 40_201).unwrap().is_none());
    assert!(in_place(&ferro.paths, 40_200).unwrap().is_some());
}

#[test]
fn a_catalog_changed_on_the_disk_is_not_used_and_is_downloaded_again() {
    let site = Site::new();
    let mut ferro = site.ferro();
    site.publish("dl", &catalog(40_101, "1.90.0"));
    site.update(&mut ferro);
    let state = read_state(&ferro.paths).unwrap().unwrap();
    let [archive, bundle] = files(&ferro.paths, &state.sha256);
    let warned = |ferro: &Ferro, why: &str| {
        let again = Ferro::open(ferro.paths.clone()).unwrap();
        let warnings = again.registries().warnings().join("; ");
        assert!(warnings.contains(why), "{why}: {warnings}");
        assert_eq!(jq_of(ferro), embedded_jq());
        assert!(again.official_verify_by(&site.publisher(&[])).is_err());
    };

    // Another catalog in its place, as well made as it.
    let other = catalog(40_101, "6.6.6").archive();
    std::fs::write(&archive, other).unwrap();
    warned(&ferro, "it changed since it was downloaded");
    let report = site.update(&mut ferro);
    assert!(report.notes.is_empty(), "{report:?}");
    assert_eq!(jq_of(&ferro), "1.90.0");

    // Files that a power cut or somebody took away.
    std::fs::remove_file(&archive).unwrap();
    warned(&ferro, "No such file");
    // The same number is not enough to take its place.
    site.publish("dl", &catalog(40_101, "6.6.6"));
    site.update(&mut ferro);
    warned(&ferro, "No such file");
    site.publish("dl", &catalog(40_101, "1.90.0"));
    site.update(&mut ferro);
    assert_eq!(jq_of(&ferro), "1.90.0");
    std::fs::write(state_file(&ferro.paths), "{").unwrap();
    warned(&ferro, "state.json");
    site.update(&mut ferro);
    assert_eq!(jq_of(&ferro), "1.90.0");

    // `ferro tap verify official` looks at the signature kept, too.
    std::fs::write(&bundle, "{}").unwrap();
    let error = ferro.official_verify_by(&site.publisher(&[])).unwrap_err();
    assert!(error.to_string().contains("cannot be trusted"), "{error}");

    // Without the directory, the embedded one, and nothing to say.
    std::fs::remove_dir_all(ferro.paths.catalog()).unwrap();
    let again = Ferro::open(ferro.paths.clone()).unwrap();
    assert!(again.registries().warnings().is_empty());
    assert_eq!(jq_of(&ferro), embedded_jq());
}

#[test]
fn the_newest_of_the_addresses_is_used_and_one_is_enough() {
    let site = Site::new();
    let mut ferro = site.ferro();
    let both = site.publisher(&["dl", "r2"]);
    // The first has nothing, the second is behind the first, then ahead of it.
    site.publish("r2", &catalog(40_101, "1.90.0"));
    ferro.update_official_from(&both);
    assert_eq!(jq_of(&ferro), "1.90.0");
    site.publish("dl", &catalog(40_201, "1.91.0"));
    ferro.update_official_from(&both);
    assert_eq!(jq_of(&ferro), "1.91.0");
    // What the newest has cannot be used: the other one can.
    let mut bad = catalog(40_401, "6.6.6");
    bad.signer = ci("someone");
    site.publish("dl", &bad);
    site.publish("r2", &catalog(40_301, "1.92.0"));
    ferro.update_official_from(&both);
    assert_eq!(jq_of(&ferro), "1.92.0");

    // Nobody answers: what is here stays, and nothing fails.
    let mut nobody = site.publisher(&[]);
    nobody.sources = vec!["http://127.0.0.1:9/dl".to_owned()];
    let report = ferro.update_official_from(&nobody);
    assert!(report.error.is_none() && report.notes[0].contains("not refreshed"));
    assert_eq!(report.formulas, Some(1));
    assert_eq!(jq_of(&ferro), "1.92.0");
}

#[test]
fn formulas_for_a_later_ferro_are_told_where_the_catalog_is_looked_at() {
    let site = Site::new();
    let mut ferro = site.ferro();
    let mut published = catalog(40_101, "1.90.0");
    let known = {
        let texts = ferro_registry::OFFICIAL.iter();
        let names = texts.map(|(file, text)| ferro_formula::parse(text, file).unwrap());
        let mut names = names.map(|formula| formula.package.name);
        names.find(|other| *other != name()).unwrap()
    };
    let later = |name: &str| {
        (
            format!("formulas/{name}/{name}.toml"),
            "schema = 2\n".to_owned(),
        )
    };
    published.files.extend([later(&known), later("unheard-of")]);
    site.publish("dl", &published);
    let report = site.update(&mut ferro);
    assert!(
        report.notes[0].starts_with("2 formula(s) of the catalog need a newer ferro")
            && report.notes[0].contains("unheard-of"),
        "{report:?}"
    );
    // The one it embeds is still there, as this FERRO knows it.
    assert_eq!(report.formulas, Some(2));
    let again = Ferro::open(ferro.paths.clone()).unwrap();
    assert!(again.registries().warnings().is_empty());
    let checks = again.doctor();
    let check = checks
        .iter()
        .find(|c| c.name == "official catalog")
        .unwrap();
    assert_eq!(check.status, Status::Warning);
    assert!(check.detail.contains(&known), "{check:?}");

    // A formula that needs one is not at fault: this FERRO cannot try it.
    let archive = tar_gz(&[Entry::bin("tool-1.0.0/bin/tool", "#!/bin/sh\n")]);
    let url = site.server.serve("/tool.tar.gz", archive.clone());
    let digest = ferro_testkit::sha256(&archive);
    let text = ferro_testkit::tool_formula("tool", "1.0.0", &url, &digest, &["unheard-of"]);
    let file = site.dir.path().join("tool.toml");
    std::fs::write(&file, text).unwrap();
    drop((ferro, again));
    let options = crate::CheckOptions {
        run: true,
        trying: crate::Trying {
            without_isolation: true,
            ..crate::Trying::default()
        },
        ..crate::CheckOptions::default()
    };
    let checks = (site.ferro())
        .check_formulas(&[file], &options, &mut crate::Silent)
        .unwrap();
    let why = checks[0].tests.as_ref().unwrap().not_run.as_deref();
    let why = why.unwrap_or_default();
    assert!(
        checks[0].valid && why.contains("`unheard-of` needs a newer ferro"),
        "{checks:?}"
    );
}

#[test]
fn a_ferro_no_ci_built_uses_its_own_catalog_unless_told_otherwise() {
    use OfficialCatalog::{Auto, Embedded, Published};
    assert!(!wanted(Auto, 0) && wanted(Auto, 40_100));
    assert!(wanted(Published, 0) && wanted(Published, 40_100));
    assert!(!wanted(Embedded, 0) && !wanted(Embedded, 40_100));
}

/// A package that only the catalog downloaded has is not gone because that one is set aside.
#[test]
fn a_catalog_set_aside_withdraws_nothing() {
    let site = Site::new();
    let mut ferro = site.ferro();
    ferro.set_config("homebrew.enabled", "false").unwrap();
    let new = |(_, text): (String, String)| {
        let text = text.replacen(&format!("name = \"{}\"", name()), "name = \"new\"", 1);
        ("formulas/new/new.toml".to_owned(), text)
    };
    let mut published = catalog(40_101, "1.90.0");
    published.files.push(new(jq("1.0.0")));
    site.publish("dl", &published);
    site.update(&mut ferro);
    let formula = ferro_formula::parse(&new(jq("1.0.0")).1, "new").unwrap();
    let package = |name: &str| ferro_model::InstalledPackage {
        name: name.to_owned(),
        version: "1.0.0".to_owned(),
        description: String::new(),
        license: None,
        homepage: None,
        registry: OFFICIAL_REGISTRY.to_owned(),
        source_url: String::new(),
        sha256: String::new(),
        explicit: true,
        installed_at: 0,
        formula: Some(ferro_formula::to_toml(&formula)),
        built: false,
        signed_by: None,
        attestation: None,
        made_with: None,
        files: Vec::new(),
        bins: Vec::new(),
        dependencies: Vec::new(),
    };
    for name in ["new", "withdrawn"] {
        ferro.db.record_installed(&package(name)).unwrap();
    }
    let gone = |ferro: &Ferro| {
        let again = Ferro::open(ferro.paths.clone()).unwrap();
        let retired = again.graph(&[]).unwrap().summary().retired;
        let retired: Vec<String> = retired.into_iter().map(|r| r.package).collect();
        let lost = again.unfollowed().unwrap().into_iter();
        let lost: Vec<String> = lost.map(|l| format!("{:?}", l.lost)).collect();
        (retired, lost)
    };
    let steps = |ferro: &Ferro| {
        let target = crate::Target::parse(&name()).unwrap();
        let plan = ferro.plan_install(&[target], crate::InstallOptions::default());
        let explained = ferro.explain_plan(&plan.unwrap());
        explained.steps[0].actions.join("; ")
    };
    assert_eq!(
        gone(&ferro),
        (vec!["withdrawn".into()], vec!["NotOffered".into()])
    );
    let said = steps(&ferro);
    assert!(
        said.contains("catalog 40101 is signed by FERRO's CI"),
        "{said}"
    );
    assert!(!said.contains("built into"), "{said}");

    // Turned off, then damaged.
    ferro.set_config("registry.official", "embedded").unwrap();
    let (retired, lost) = gone(&ferro);
    assert!(
        retired.is_empty() && lost.iter().all(|l| l.contains("left aside")),
        "{lost:?}"
    );
    let again = Ferro::open(ferro.paths.clone()).unwrap();
    assert!(steps(&again).contains("built into ferro"));
    ferro.set_config("registry.official", "published").unwrap();
    let state = read_state(&ferro.paths).unwrap().unwrap();
    let [archive, _] = files(&ferro.paths, &state.sha256);
    std::fs::write(&archive, "damaged").unwrap();
    let (retired, lost) = gone(&ferro);
    assert!(
        retired.is_empty() && lost.iter().all(|l| l.contains("cannot be used")),
        "{lost:?}"
    );
    // Nor is it got round.
    let again = Ferro::open(ferro.paths.clone()).unwrap();
    let force = crate::InstallOptions {
        force: true,
        ..crate::InstallOptions::default()
    };
    let new = crate::Target::parse("new").unwrap();
    let error = again.plan_install(&[new], force).unwrap_err();
    assert!(matches!(error, Error::NoLongerOffered(_)), "{error}");
}
