use ferro_downloader::Options;
use ferro_testkit::{TempDir, TestServer};
use serde_json::json;

use super::*;

/// Attestations of real packages, as the registry of Homebrew has them.
const TREE: &str =
    include_str!("../../../ferro-attest/tests/fixtures/homebrew-tree-2.3.2.arm64_tahoe.json");
const YARN: &str =
    include_str!("../../../ferro-attest/tests/fixtures/homebrew-yarn-1.22.22.all.json");
/// Of those that were attested afterwards.
const FIGLET: &str =
    include_str!("../../../ferro-attest/tests/fixtures/homebrew-figlet-2.2.5.x86_64_linux.json");

const fn bottle(name: &'static str) -> Bottle<'static> {
    let (version, rebuild, tag, sha256) = match name.as_bytes() {
        b"tree" => (
            "2.3.2",
            0,
            "arm64_tahoe",
            "d1967d2ed08717f963addb249ea6b8ca11c26ecb59efba34f2860853a06bedc7",
        ),
        b"yarn" => (
            "1.22.22",
            1,
            "all",
            "edb63a1b15d560263270324b63bee4c2aa8145197636a755436cc14424fc1e12",
        ),
        _ => (
            "2.2.5",
            0,
            "x86_64_linux",
            "94ef53c9339ca8a3da5a92168fde47b97bdb992c8dfe6b6603f79bbe07a8acff",
        ),
    };
    Bottle {
        name,
        version,
        rebuild: Some(rebuild),
        tag: Some(tag),
        sha256,
        tap: None,
        current: true,
    }
}

#[test]
fn the_ci_of_homebrew_made_its_packages() {
    let trust = TrustRoot::sigstore();
    let judge = |bottle: Bottle<'_>, text: &str| bottle.judge(text, &trust);
    for (name, text) in [("tree", TREE), ("yarn", YARN), ("figlet", FIGLET)] {
        let there = bottle(name);
        let by = judge(there, text).unwrap();
        assert!(by.names.iter().any(|n| n.contains(name)), "{by:?}");
        // As it is asked of a package that is installed.
        let since = Bottle {
            rebuild: None,
            tag: None,
            ..there
        };
        judge(since, text).unwrap();
        for other in [
            Bottle {
                version: "9",
                ..there
            },
            Bottle {
                name: "other",
                ..there
            },
            Bottle {
                tap: Some("acme/homebrew-tools"),
                ..there
            },
            Bottle {
                sha256: bottle(if name == "tree" { "yarn" } else { "tree" }).sha256,
                ..there
            },
        ] {
            assert!(judge(other, text).is_err(), "{other:?}");
        }
    }
    for other in [
        Bottle {
            tag: Some("arm64_sequoia"),
            ..bottle("tree")
        },
        Bottle {
            rebuild: Some(1),
            ..bottle("tree")
        },
    ] {
        let why = judge(other, TREE).unwrap_err();
        assert!(matches!(why, Found::False(why) if why == "it is about another package"));
    }
    // Signed by those that come after the ones this FERRO knows.
    let mut later: Value = serde_json::from_str(TREE).unwrap();
    let log = "/verificationMaterial/tlogEntries/0/logId/keyId";
    *later.pointer_mut(log).unwrap() = "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA=".into();
    let found = judge(bottle("tree"), &later.to_string()).unwrap_err();
    assert!(matches!(found, Found::Unread(_)), "{found:?}");
    // Without a time of its own, as those of the logs to come; or cut short.
    let mut later: Value = serde_json::from_str(TREE).unwrap();
    let entry = later.pointer_mut("/verificationMaterial/tlogEntries/0");
    let entry = entry.unwrap().as_object_mut().unwrap();
    entry.remove("inclusionPromise");
    for text in [later.to_string(), TREE[..900].to_owned()] {
        let found = judge(bottle("tree"), &text).unwrap_err();
        assert!(matches!(found, Found::Unread(_)), "{found:?}");
    }
    let mut forged: Value = serde_json::from_str(TREE).unwrap();
    forged["dsseEnvelope"]["payload"] = "eyJfdHlwZSI6ImZvcmdlZCJ9".into();
    for text in [forged.to_string(), "{}".to_owned(), "<html>".to_owned()] {
        assert!(judge(bottle("tree"), &text).is_err(), "{text}");
    }
}

#[test]
fn only_its_own_workflows_and_branches_sign_for_homebrew() {
    let trust = TrustRoot::sigstore();
    let genuine = bottle("tree").judge(TREE, &trust).unwrap();
    assert!(CORE.made(&genuine) && !BEFORE.made(&genuine));
    let before = bottle("figlet").judge(FIGLET, &trust).unwrap();
    assert!(BEFORE.made(&before) && !CORE.made(&before));
    let refused = |change: &dyn Fn(&mut Attestation)| {
        let mut by = genuine.clone();
        change(&mut by);
        !CORE.made(&by)
    };
    assert!(refused(&|by| by.repository_id = Some("1".to_owned())));
    assert!(refused(&|by| by.owner_id = None));
    assert!(refused(&|by| by.runner = Some("self-hosted".to_owned())));
    assert!(refused(&|by| {
        by.signer = by.signer.replace("publish-commit-bottles", "tests");
    }));
    assert!(refused(&|by| {
        by.reference = Some("refs/heads/other".to_owned());
    }));
    // Too late for that branch.
    let late = |at: i64| {
        let mut by = genuine.clone();
        by.signer = by.signer.replace("heads/main", "heads/master");
        by.reference = Some("refs/heads/master".to_owned());
        by.logged_at = at;
        CORE.made(&by)
    };
    assert!(late(1_794_268_800) && !late(1_794_268_801));
}

fn proofs(dir: &TempDir, mode: Attestations) -> Proofs {
    std::fs::create_dir_all(dir.path().join("tmp")).unwrap();
    Proofs {
        mode,
        required_by: "a rule wants it".to_owned(),
        kept: dir.path().join("attestations"),
        tmp: dir.path().join("tmp"),
        trust: TrustRoot::sigstore(),
        each: true,
        taps: String::new(),
    }
}

/// One that says so signs them all: without, someone took it away.
#[test]
fn a_tap_can_want_one_of_each_of_its_packages() {
    let (dir, server) = (TempDir::new("wanted"), TestServer::start());
    let options = Options {
        retries: 0,
        ..Options::default()
    };
    let downloader = Downloader::new(options).unwrap();
    let check = Proofs {
        taps: server.url("/raw"),
        ..proofs(&dir, Attestations::Check)
    };
    let theirs = Bottle {
        tap: Some("acme/homebrew-tools"),
        ..bottle("tree")
    };
    let settle =
        |bottle: &Bottle<'_>, found: &Found| check.settle_with_its_tap(bottle, found, &downloader);
    settle(&theirs, &Found::Nothing).unwrap();
    for (said, wanted) in [
        ("{\"required\": true}", true),
        ("{\"required\": false}", false),
        ("[]", false),
        ("true", false),
        ("{", false),
    ] {
        let path = "/raw/acme/homebrew-tools/HEAD/attestations.json";
        server.serve(path, said.as_bytes().to_vec());
        for found in [Found::Nothing, Found::Unreached("no network".to_owned())] {
            let refused = settle(&theirs, &found).map_err(|error| error.to_string());
            assert_eq!(refused.is_err(), wanted, "{said}: {refused:?}");
        }
        settle(&theirs, &Found::NotAsked).unwrap();
        settle(&bottle("tree"), &Found::Nothing).unwrap();
    }
}

#[test]
fn it_is_asked_of_the_registry_then_kept() {
    let (dir, server) = (TempDir::new("proofs"), TestServer::start());
    let downloader = Downloader::new(Options {
        retries: 0,
        ..Options::default()
    });
    let downloader = downloader.unwrap();
    let tree = bottle("tree");
    let own = format!("sha256:{}", "b".repeat(64));
    let index = |digest: &str| {
        json!({"manifests": [
            {"digest": "sha256:other", "annotations": {"sh.brew.bottle.digest": "c"}},
            {"digest": digest, "annotations": {"sh.brew.bottle.digest": tree.sha256}},
        ]})
    };
    let at = |image: &str, text: Option<&str>, digest: &str| {
        let manifests = format!("/v2/{image}/manifests");
        server.serve(&format!("{manifests}/2.3.2"), index(digest).to_string());
        let annotations = text.map(|text| json!({"sh.brew.attestation": text}));
        let manifest = json!({"annotations": annotations});
        server.serve(&format!("{manifests}/{own}"), manifest.to_string());
        vec![server.url(&format!("/v2/{image}/blobs/sha256:{}", tree.sha256))]
    };
    let without = proofs(&dir, Attestations::Check);
    let find = |urls: &[String]| without.find(&tree, urls, &downloader);

    let bare = at("bare", None, &own);
    assert!(matches!(find(&bare), Found::Nothing));
    assert!(matches!(
        find(&at("odd", Some(TREE), "sha256:../x")),
        Found::Nothing
    ));
    assert!(matches!(
        find(&at("wrong", Some(YARN), &own)),
        Found::False(_)
    ));
    let named = vec![server.url("/bottles/tree-2.3.2.arm64_tahoe.bottle.tar.gz")];
    assert!(matches!(find(&named), Found::Unreached(_)));
    let off = proofs(&dir, Attestations::Off);
    assert!(matches!(
        off.find(&tree, &bare, &downloader),
        Found::NotAsked
    ));
    assert!(without.known(&tree).is_none());

    // The mirror has none: where it comes from does.
    let mut urls = bare.clone();
    urls.extend(at("good", Some(TREE), &own));
    assert!(matches!(find(&urls), Found::By(_)));
    let asked = server.asked_with("/v2/good/manifests/2.3.2", "accept");
    assert_eq!(asked, ["application/vnd.oci.image.index.v1+json"]);
    // It is not asked twice.
    assert!(matches!(find(&bare), Found::By(_)));
    std::fs::write(without.file(&tree), YARN).unwrap();
    assert!(matches!(find(&bare), Found::Nothing));
}

#[test]
fn one_file_for_several_systems_has_an_attestation_for_each() {
    let tree = bottle("tree");
    let digest = |n: &str| format!("sha256:{}", n.repeat(64));
    let of = |name: &str, n: &str| {
        let annotations = json!({
            "org.opencontainers.image.ref.name": name,
            "sh.brew.bottle.digest": tree.sha256,
        });
        json!({"digest": digest(n), "annotations": annotations})
    };
    let sequoia = of("2.3.2.arm64_sequoia", "a");
    let both = json!({"manifests": [sequoia, of("2.3.2.arm64_tahoe", "b")]});
    assert_eq!(own_manifest(&both, &tree), Some(digest("b").as_str()));
    let rebuilt = json!({"manifests": [sequoia, of("2.3.2.arm64_tahoe.1", "c")]});
    assert_eq!(own_manifest(&rebuilt, &tree), Some(digest("c").as_str()));
    // Said otherwise, or not at all: what it proves is verified in any case.
    let other = json!({"manifests": [sequoia]});
    assert_eq!(own_manifest(&other, &tree), Some(digest("a").as_str()));
    assert_eq!(own_manifest(&json!({"manifests": []}), &tree), None);
}

#[test]
fn a_tap_can_have_what_homebrew_compiled() {
    let formula = |of: &str| {
        let bottle = ferro_brew::api::Bottle {
            cellar: ":any".to_owned(),
            sha256: bottle("tree").sha256.to_owned(),
            tag: None,
        };
        let formula = BrewFormula {
            name: "tree".to_owned(),
            version: "2.3.2".to_owned(),
            bottle: Some(bottle),
            ..BrewFormula::default()
        };
        let url = format!("https://ghcr.io/v2/{of}/tree/blobs/sha256:0");
        let theirs = Theirs {
            file: ferro_brew::elsewhere::TapFile {
                repository: "acme/homebrew-tools".to_owned(),
                ..Default::default()
            },
            source: Source::Bottle { url },
            notes: Vec::new(),
        };
        (formula, theirs)
    };
    let tag = Tag::parse("arm64_tahoe").unwrap();
    let trust = TrustRoot::sigstore();
    let (tree, theirs) = formula("homebrew/core");
    let own = Bottle::of(&tree, Some(&theirs), &tag).unwrap();
    assert!(own.tap.is_none() && !own.current, "{own:?}");
    own.judge(TREE, &trust).unwrap();
    for of in ["acme/tools", "homebrew/core-of-another"] {
        let (tree, theirs) = formula(of);
        let other = Bottle::of(&tree, Some(&theirs), &tag).unwrap();
        assert_eq!(other.tap, Some("acme/homebrew-tools"));
        assert!(matches!(other.judge(TREE, &trust), Err(Found::False(_))));
    }
    assert!(Bottle::of(&tree, None, &tag).unwrap().current);
}

#[test]
fn what_is_missing_stops_only_where_each_package_has_one() {
    let dir = TempDir::new("settle");
    let (tree, unreached) = (bottle("tree"), Found::Unreached("no network".to_owned()));
    let check = proofs(&dir, Attestations::Check);
    let settle = |found: &Found, usual: bool| check.settle(&tree, found, usual);
    settle(&Found::NotAsked, true).unwrap();
    let unread = Found::Unread("of a kind to come".to_owned());
    for found in [&Found::Nothing, &unreached, &unread] {
        let error = settle(found, true).unwrap_err().to_string();
        assert!(error.contains("security.attestations off"), "{error}");
        // A mirror may not have what is beside the packages.
        settle(found, false).unwrap();
        let theirs = Bottle {
            tap: Some("acme/homebrew-tools"),
            ..tree
        };
        check.settle(&theirs, found, true).unwrap();
        let old = Proofs {
            each: false,
            ..proofs(&dir, Attestations::Check)
        };
        old.settle(&tree, found, true).unwrap();
        let strict = proofs(&dir, Attestations::Required);
        let error = strict.settle(&theirs, found, false).unwrap_err();
        assert!(error.to_string().contains("a rule wants it"), "{error}");
    }
    // Those before were published without one until December 2026.
    let before = Bottle {
        current: false,
        ..tree
    };
    check.settle(&before, &Found::Nothing, true).unwrap();
    let strict = proofs(&dir, Attestations::Required);
    assert!(strict.settle(&before, &Found::Nothing, true).is_err());
    let forged = Found::False("it is forged".to_owned());
    assert!(check.settle(&before, &forged, true).is_err());
    let error = settle(&forged, false).unwrap_err().to_string();
    assert!(error.contains("it is forged"), "{error}");
}
