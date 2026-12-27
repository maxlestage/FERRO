//! `ferro audit --vulnerabilities` from end to end: a catalog of Homebrew, packages in a
//! prefix, and a service made here that answers what OSV did.

use ferro_config::Paths;
use ferro_testkit::{TempDir, TestServer};
use serde_json::{Value, json};

use super::super::*;
use super::publish;
use crate::{Checked, HomebrewLooked, NotChecked, Owner, Severity, VulnerabilityStatus};

const XZ: &str = include_str!("../../vulns/fixtures/xz.json");
const BATCH: &str = "/v1/querybatch";
const QUERY: &str = "/v1/query";

struct World {
    dir: TempDir,
    server: TestServer,
}

impl World {
    /// `app` (asked for) needs `xz` 5.6.0 and `quiet`; `mine` is from a tap; `lost` left
    /// the catalog.
    fn new() -> (World, Ferro) {
        let world = World {
            dir: TempDir::new("vulnerabilities"),
            server: TestServer::start(),
        };
        let mut ferro = Ferro::open(Paths::at(world.dir.path().join("ferro"))).unwrap();
        let prefix = world.dir.path().join("prefix").display().to_string();
        for (key, value) in [
            ("homebrew.prefix", prefix.as_str()),
            ("homebrew.api", "http://127.0.0.1:9"),
            ("security.advisories", &world.server.url("")),
            ("download.retries", "0"),
        ] {
            ferro.set_config(key, value).unwrap();
        }
        world.keg("app", "1.0", true, "homebrew/core", &["xz", "quiet"]);
        world.keg("xz", "5.6.0", false, "homebrew/core", &[]);
        world.keg("quiet", "2.0", false, "homebrew/core", &[]);
        world.keg("lost", "1.0", true, "homebrew/core", &[]);
        world.keg("mine", "1.0", true, "Someone/Secret", &["xz"]);
        let formula = |name: &str, version: &str, source: &str| BrewFormula {
            name: name.into(),
            version: version.into(),
            source: source.into(),
            ..BrewFormula::default()
        };
        let forge = "https://github.com";
        publish(
            &ferro,
            vec![
                formula("app", "1.0", "https://example.com/app-1.0.tar.gz"),
                formula("quiet", "2.0", &format!("{forge}/a/quiet/archive/v2.0.zip")),
                formula(
                    "xz",
                    "5.8.1",
                    &format!("{forge}/tukaani-project/xz/releases/download/v5.8.1/x.tgz"),
                ),
            ],
            &[],
        );
        (world, ferro)
    }

    fn keg(&self, name: &str, version: &str, asked: bool, tap: &str, needs: &[&str]) {
        let keg = self.dir.path().join("prefix/Cellar").join(name);
        let keg = keg.join(version);
        std::fs::create_dir_all(&keg).unwrap();
        let needs: Vec<Value> = needs
            .iter()
            .map(|n| json!({ "full_name": n, "declared_directly": true }))
            .collect();
        let receipt = json!({
            "installed_on_request": asked,
            "runtime_dependencies": needs,
            "source": { "tap": tap },
        });
        std::fs::write(keg.join("INSTALL_RECEIPT.json"), receipt.to_string()).unwrap();
    }

    /// The service knows `xz`, and nothing of `quiet`: the names come sorted.
    fn answers(&self) {
        let some = json!({ "results": [{}, { "vulns": [{ "id": "CVE-2024-3094" }] }] });
        self.server.serve(BATCH, some.to_string());
        self.server.answer_to(QUERY, "tukaani-project/xz", XZ);
    }
}

/// Without the packages of the Homebrew the machine of these tests may have.
fn ours(packages: Vec<Checked>) -> Vec<Checked> {
    let ours = packages.into_iter().filter(|p| p.other_homebrew.is_none());
    ours.collect()
}

#[test]
fn what_is_known_of_each_package_and_what_is_not() {
    let (world, ferro) = World::new();
    world.answers();
    let report = ferro.vulnerabilities(&[]).unwrap();
    let packages = ours(report.packages.clone());
    let states: Vec<_> = packages
        .iter()
        .map(|p| (p.name.as_str(), p.status, p.reason))
        .collect();
    let not = VulnerabilityStatus::NotChecked;
    assert_eq!(
        states,
        [
            ("app", not, Some(NotChecked::NoProject)),
            ("lost", not, Some(NotChecked::NotInCatalog)),
            ("mine", not, Some(NotChecked::Private)),
            ("quiet", not, Some(NotChecked::NothingOnProject)),
            ("xz", VulnerabilityStatus::Vulnerable, None),
        ]
    );
    let xz = &packages[4];
    assert_eq!((xz.source, xz.asked), (Owner::Homebrew, false));
    assert_eq!(xz.needed_by, ["app", "mine"]);
    assert_eq!(xz.because, ["app", "xz"]);
    assert_eq!(xz.available.as_deref(), Some("5.8.1"));
    let backdoor = &xz.vulnerabilities[0];
    assert_eq!(backdoor.id, "CVE-2024-3094");
    assert_eq!(backdoor.severity, Some(Severity::Critical));
    // "Up to 5.6.1": whether 5.8.1 has it is not said. What 5.8.1 corrects is.
    assert_eq!(backdoor.corrected_by_upgrade, None);
    assert_eq!(xz.vulnerabilities[1].corrected_by_upgrade, Some(true));

    // The service was told the names of public projects, and nothing else.
    let batch: Value = serde_json::from_str(&world.server.sent(BATCH)[0]).unwrap();
    assert_eq!(
        batch,
        json!({ "queries": [
            { "package": { "ecosystem": "GIT", "name": "https://github.com/a/quiet" } },
            { "package": { "ecosystem": "GIT", "name": "https://github.com/tukaani-project/xz" } },
        ]})
    );
    assert_eq!(world.server.sent(QUERY).len(), 1);
    for sent in world.server.sent(QUERY) {
        assert!(!sent.contains("5.6.0") && !sent.contains("ecret"), "{sent}");
    }

    // Its answer is used again: nothing more is asked.
    assert_eq!(ferro.vulnerabilities(&[]).unwrap(), report);
    assert_eq!(world.server.hits(BATCH), 1);
    // A package given by its name comes with what it needs.
    let named = ferro.vulnerabilities(&["app".to_owned()]).unwrap();
    let named = ours(named.packages);
    let names: Vec<_> = named.iter().map(|p| p.name.as_str()).collect();
    assert_eq!(names, ["app", "quiet", "xz"]);
    let error = ferro.vulnerabilities(&["absent".to_owned()]).unwrap_err();
    assert!(error.to_string().contains("absent"), "{error}");
}

#[test]
fn a_package_that_left_the_catalog_is_still_asked_about() {
    let (world, ferro) = World::new();
    let lost = || {
        let packages = ours(ferro.vulnerabilities(&[]).unwrap().packages);
        packages.into_iter().find(|p| p.name == "lost").unwrap()
    };
    let formula = BrewFormula {
        name: "lost".into(),
        version: "1.0".into(),
        source: "https://github.com/a/lost/archive/v1.0.zip".into(),
        ..BrewFormula::default()
    };
    publish(&ferro, vec![formula], &[]);
    // Another catalog is about to come.
    assert!(ferro.brew_update().is_err());
    publish(&ferro, Vec::new(), &[]);
    let found = json!({ "results": [{ "vulns": [{ "id": "CVE-2024-3094" }] }] });
    world.server.serve(BATCH, found.to_string());
    world.server.answer_to(QUERY, "a/lost", XZ);
    let lost = lost();
    assert_ne!(lost.reason, Some(NotChecked::NotInCatalog), "{lost:?}");
    assert!(world.server.sent(BATCH)[0].contains("github.com/a/lost"));
}

#[test]
fn an_answer_in_pages_is_read_to_its_end() {
    let (world, ferro) = World::new();
    world.answers();
    let whole: Value = serde_json::from_str(XZ).unwrap();
    // The second page, whose question has the token, is looked for first.
    let second = json!({ "vulns": [whole["vulns"][1]] });
    let first = json!({ "vulns": [whole["vulns"][0], 7], "next_page_token": "more" });
    let server = TestServer::start();
    let batch = json!({ "results": [{}, { "next_page_token": "x" }] });
    server.serve(BATCH, batch.to_string());
    server.answer_to(QUERY, "\"page_token\":\"more\"", second.to_string());
    server.serve(QUERY, first.to_string());
    let mut ferro = ferro;
    let address = server.url("");
    ferro.set_config("security.advisories", &address).unwrap();
    let report = ferro.vulnerabilities(&["xz".to_owned()]);
    // One name only is asked for here: the answer has one too many, and is refused.
    let error = report.unwrap_err().to_string();
    assert!(error.contains("cannot be read"), "{error}");
    let report = ferro.vulnerabilities(&[]).unwrap();
    let xz = report.packages.iter().find(|p| p.name == "xz").unwrap();
    assert_eq!(xz.vulnerabilities.len(), 2);
    // What is not an entry is counted, not forgotten; and that answer is not kept.
    assert_eq!(xz.unreadable, 1);
    // (Asked for alone, it is refused as above.)
    assert!(ferro.vulnerabilities(&[]).is_err());
    assert_eq!(server.hits(BATCH), 3);
}

#[test]
fn the_last_page_may_be_empty() {
    // The service cuts its answers without knowing whether more follows.
    let whole: Value = serde_json::from_str(XZ).unwrap();
    let first = json!({ "vulns": whole["vulns"], "next_page_token": "more" });
    let some = json!({ "results": [{}, { "vulns": [{ "id": "CVE-2024-3094" }] }] });
    let cut = json!({ "results": [{}, { "next_page_token": "x" }] });
    for (batch, first, found) in [
        (&some, first.to_string(), 2),
        // Nothing was listed: it had no time to look.
        (&cut, "{}".to_owned(), 0),
    ] {
        let (world, ferro) = World::new();
        world.server.serve(BATCH, batch.to_string());
        world
            .server
            .answer_to(QUERY, "\"page_token\":\"more\"", "{}");
        world.server.serve(QUERY, first);
        let report = ferro.vulnerabilities(&[]).unwrap();
        let packages = ours(report.packages);
        let xz = packages.iter().find(|p| p.name == "xz").unwrap();
        assert_eq!(xz.vulnerabilities.len(), found, "{batch}");
        if found == 0 {
            assert_eq!(xz.reason, Some(NotChecked::NothingOnProject));
        }
    }
}

#[test]
fn an_error_with_the_status_of_a_success_is_one() {
    let some = json!({ "results": [{}, { "vulns": [{ "id": "CVE-2024-3094" }] }] });
    let more = json!({ "vulns": [], "next_page_token": "more" });
    let announced = |answer: &str| (some.to_string(), answer.to_owned());
    for (batch, answer) in [
        announced("{}"),
        announced(r#"{"code":13,"message":"internal"}"#),
        announced(r#"{"vulns":[]}"#),
        announced(r#"{"vulns":null}"#),
        announced(r#"{"vulns":{}}"#),
        announced("[[],\"\"]"),
        // It never ends.
        (some.to_string(), more.to_string()),
        (
            json!({ "results": [null, null] }).to_string(),
            XZ.to_owned(),
        ),
        (json!({ "results": [{}] }).to_string(), XZ.to_owned()),
        (
            json!({ "results": [{}, {}, {}] }).to_string(),
            XZ.to_owned(),
        ),
        (json!({ "code": 13 }).to_string(), XZ.to_owned()),
    ] {
        let (world, ferro) = World::new();
        world.server.serve(BATCH, batch.clone());
        world.server.serve(QUERY, answer.clone());
        let error = ferro.vulnerabilities(&[]).unwrap_err().to_string();
        assert!(
            error.contains("cannot be read"),
            "{batch} {answer}: {error}"
        );
        let kept = std::fs::read_dir(ferro.paths().cache().join("advisories"));
        assert_eq!(kept.map_or(0, Iterator::count), 0, "{batch} {answer}");
    }
}

#[test]
fn an_entry_about_something_else_is_counted() {
    let (world, ferro) = World::new();
    let some = json!({ "results": [{}, { "vulns": [{ "id": "CVE-2024-3094" }] }] });
    world.server.serve(BATCH, some.to_string());
    let other = r#"{"vulns":[{"id":"CVE-2026-1","aliases":null,"affected":[{"ranges":[
        {"type":"GIT","repo":"https://github.com/a/b"}]}]},{"id":"?"}]}"#;
    world.server.answer_to(QUERY, "tukaani-project/xz", other);
    let report = ferro.vulnerabilities(&["xz".into(), "quiet".into()]);
    let packages = report.unwrap().packages;
    let xz = packages.iter().find(|p| p.name == "xz").unwrap();
    assert_eq!(xz.unreadable, 2);
    assert_eq!(xz.reason, Some(NotChecked::Unreadable));
}

#[test]
fn an_application_comes_with_the_packages_it_needs() {
    let (world, ferro) = World::new();
    world.answers();
    // Named as a formula it needs.
    let room = world.dir.path().join("prefix/Caskroom/quiet");
    std::fs::create_dir_all(room.join("3.0")).unwrap();
    let saved = room.join(".metadata/3.0/20260101000000.000/Casks");
    std::fs::create_dir_all(&saved).unwrap();
    std::fs::write(saved.join("quiet.json"), "{}").unwrap();
    let receipt = json!({ "runtime_dependencies": { "formula": [
        { "full_name": "homebrew/core/quiet" }, { "full_name": "lost" }] } });
    std::fs::write(
        room.join(".metadata/INSTALL_RECEIPT.json"),
        receipt.to_string(),
    )
    .unwrap();
    world.keg("lost", "1.0", false, "homebrew/core", &["xz"]);
    let report = ferro.vulnerabilities(&[]).unwrap();
    let of = |name: &str, source: Owner| {
        let mut packages = report.packages.iter();
        packages.find(|p| p.name == name && p.source == source)
    };
    let quiet = of("quiet", Owner::Homebrew).unwrap();
    assert!(quiet.needed_by.contains(&"quiet (application)".to_owned()));
    let lost = of("lost", Owner::Homebrew).unwrap();
    assert_eq!(lost.because, ["quiet (application)", "lost"]);
    let cask = of("quiet", Owner::Application).unwrap();
    assert_eq!(cask.reason, Some(NotChecked::Application));
}

#[test]
fn a_damaged_receipt_does_not_say_where_a_package_comes_from() {
    let (world, ferro) = World::new();
    let cellar = world.dir.path().join("prefix/Cellar");
    std::fs::write(cellar.join("quiet/2.0/INSTALL_RECEIPT.json"), "{").unwrap();
    std::fs::write(cellar.join("lost/1.0/INSTALL_RECEIPT.json"), "").unwrap();
    world.keg("mine", "1.0", true, "Someone/Secret", &[]);
    let names = ["quiet", "lost", "mine"].map(str::to_owned);
    let report = ferro.vulnerabilities(&names).unwrap();
    let reasons: Vec<_> = report.packages.iter().map(|p| p.reason.unwrap()).collect();
    let unknown = NotChecked::UnknownOrigin;
    assert_eq!(reasons, [unknown, NotChecked::Private, unknown]);
    // Nobody was told of them.
    assert!(world.server.sent(BATCH).is_empty());
}

#[test]
fn homebrew_turned_off_is_said() {
    let (_world, mut ferro) = World::new();
    ferro.set_config("homebrew.enabled", "false").unwrap();
    let report = ferro.vulnerabilities(&[]).unwrap();
    assert_eq!(report.homebrew, HomebrewLooked::TurnedOff);
    assert!(report.packages.is_empty());
    let error = ferro.vulnerabilities(&["xz".to_owned()]).unwrap_err();
    assert!(matches!(error, Error::HomebrewDisabled), "{error}");
}

#[test]
fn a_question_is_not_sent_elsewhere() {
    let (world, ferro) = World::new();
    world.answers();
    let elsewhere = TestServer::start();
    let address = elsewhere.serve("/taken", r#"{"results":[{},{}]}"#);
    world.server.redirect(BATCH, &address);
    assert!(ferro.vulnerabilities(&[]).is_err());
    assert_eq!(elsewhere.hits("/taken"), 0);
}

#[test]
fn without_an_answer_nothing_is_said() {
    let (world, ferro) = World::new();
    // The service fails.
    world.answers();
    world.server.fail_first(BATCH, 1);
    let error = ferro.vulnerabilities(&[]).unwrap_err().to_string();
    assert!(error.contains("nothing can be said"), "{error}");
    // It answers something else.
    let (world, ferro) = World::new();
    world.server.serve(BATCH, "<html>");
    let error = ferro.vulnerabilities(&[]).unwrap_err().to_string();
    assert!(error.contains("cannot be read"), "{error}");

    // An answer of the day is enough without it; one that is older is not.
    let (world, mut ferro) = World::new();
    world.answers();
    ferro.vulnerabilities(&[]).unwrap();
    world.server.fail_first(BATCH, 1);
    ferro.vulnerabilities(&[]).unwrap();
    let cache = ferro.paths().cache().join("advisories");
    for file in std::fs::read_dir(&cache).unwrap().flatten() {
        let mut answer: Value =
            serde_json::from_slice(&std::fs::read(file.path()).unwrap()).unwrap();
        answer["at"] = 1_700_000_000.into();
        std::fs::write(file.path(), answer.to_string()).unwrap();
    }
    let error = ferro.vulnerabilities(&[]).unwrap_err().to_string();
    assert!(error.contains("2023-11-14"), "{error}");
    // Asked again, it is.
    assert!(ferro.vulnerabilities(&[]).is_ok());
    // The answers of a service are not those of another.
    let other = "http://127.0.0.1:9";
    ferro.set_config("security.advisories", other).unwrap();
    assert!(ferro.vulnerabilities(&[]).is_err());
}

#[test]
fn packages_of_ones_own_are_named_to_nobody() {
    let (world, ferro) = World::new();
    let report = ferro.vulnerabilities(&["mine".to_owned()]);
    // `mine` needs xz, which is public: that alone is asked for.
    assert!(report.is_err());
    let sent = world.server.sent(BATCH);
    assert!(!sent[0].contains("mine") && !sent[0].contains("ecret"));
    std::fs::remove_dir_all(world.dir.path().join("prefix/Cellar/xz")).unwrap();
    let report = ferro.vulnerabilities(&["mine".to_owned()]).unwrap();
    assert_eq!(report.packages.len(), 1);
    assert_eq!(report.asked_at, None);
    assert_eq!(world.server.hits(BATCH), 1);
}

#[test]
fn a_package_that_cannot_be_upgraded_is_said_to_stay() {
    let (world, ferro) = World::new();
    world.answers();
    let retired = |date: &str| {
        let retired = ferro_brew::Retired {
            date: date.into(),
            because: "is not maintained".into(),
            replacement: None,
        };
        let xz = BrewFormula {
            disabled: Some(retired),
            source: "https://github.com/tukaani-project/xz/archive/v5.8.1.tar.gz".into(),
            ..super::formula(&world.server, "xz", "5.8.1", &[])
        };
        publish(&ferro, vec![xz], &[]);
        let packages = ferro.vulnerabilities(&[]).unwrap().packages;
        packages.into_iter().find(|p| p.name == "xz").unwrap()
    };
    world
        .server
        .serve(BATCH, r#"{"results":[{"vulns":[{"id":"CVE-2024-3094"}]}]}"#);
    let disabled = retired("2020-01-01");
    let held = disabled.held.unwrap();
    assert!(held.contains("disabled"), "{held}");
    // The version is still told, and what is known of it.
    assert_eq!(disabled.available.as_deref(), Some("5.8.1"));
    // From a day to come, it can be installed, where the packages of Homebrew work.
    if cfg!(target_os = "macos") || !missing_runtime().any() {
        assert_eq!(retired("2999-01-01").held, None);
    }
}
