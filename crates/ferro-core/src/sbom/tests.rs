use std::collections::HashSet;

use ferro_registry::RegistrySet;
use ferro_testkit::TempDir;
use serde_json::json;

use super::*;

const PUBLIC: &str = "https://example.org/a.tar.gz";

fn id_of(kind: Kind, name: &str) -> String {
    match kind {
        Kind::Ferro => name.to_owned(),
        Kind::Formula => format!("homebrew/{name}"),
        Kind::Cask => format!("homebrew/cask/{name}"),
    }
}

fn found(kind: Kind, name: &str, version: &str, needs: Option<&[&str]>) -> Found {
    let mut component = Component::new(kind, name, Some(version));
    component.origin = "the registry of FERRO".to_owned();
    component.purl = Some(purl::brew("homebrew/core", name, Some(version)));
    if needs.is_some() {
        component.told = Told::Direct;
    }
    Found {
        id: id_of(kind, name),
        component,
        needs: (needs.into_iter().flatten())
            .map(|n| id_of(kind, n))
            .collect(),
    }
}

fn remote(url: &str) -> Remote {
    Remote {
        sha256: Some("cd".repeat(32)),
        ..Remote::new(url)
    }
}

/// `app`, asked for, needs `lib` and `gone`; nothing is known of what `old` needs; an
/// older `lib` is still there.
fn some_packages() -> Vec<Found> {
    let mut app = found(Kind::Formula, "app", "1.0", Some(&["lib", "gone", "app"]));
    app.component.asked = Some(true);
    app.component.license = Some("MIT OR LicenseRef-Homebrew-public-domain".to_owned());
    app.component.url = Some(PUBLIC.to_owned());
    app.component.sha256 = Some("ab".repeat(32));
    app.component.proof = Proof::Verified;
    app.component.built = Some(false);
    app.component.supplier = Some("Homebrew");
    let patch = |name: &str, url: Option<&str>, kind, always| Patch {
        name: name.to_owned(),
        url: url.map(str::to_owned),
        sha256: None,
        kind,
        resolves: Vec::new(),
        always,
    };
    let diff = "https://example.org/a.diff";
    app.component.made = Some(Made {
        source: Some(remote("https://example.org/source.tar.gz")),
        recorded: true,
        patches: vec![
            Patch {
                resolves: vec![
                    "CVE-2026-7598".to_owned(),
                    "https://example.org/7".to_owned(),
                ],
                ..patch(diff, Some(diff), Some("backport"), true)
            },
            patch(
                "https://example.org/b",
                Some("https://example.org/b"),
                None,
                true,
            ),
            patch("the file p/c", None, Some("cherry-pick"), true),
            patch("the file p/linux", None, Some("unofficial"), false),
        ],
        resources: vec!["more".to_owned()],
        defined: true,
    });
    let mut older = found(Kind::Formula, "lib", "1.0_a", Some(&[]));
    older.id = beside(&older.id, "1.0_a");
    let mut library = found(Kind::Formula, "lib", "1.0+a", Some(&[]));
    library.component.license = Some("Our own".to_owned());
    library.component.built = Some(true);
    library.component.url = Some(PUBLIC.to_owned());
    library.component.sha256 = Some("ef".repeat(32));
    let mut application = found(Kind::Cask, "app", "2.0", Some(&[]));
    application.component.application = true;
    application.component.purl = None;
    application.needs = vec!["homebrew/lib".to_owned()];
    vec![
        app,
        library,
        older,
        found(Kind::Formula, "old", "3", None),
        application,
    ]
}

fn inventory(named: Option<Vec<usize>>) -> Inventory {
    let (components, tops) = settle(some_packages(), named);
    Inventory {
        components,
        tops,
        platform: "linux x86_64".to_owned(),
        created: "2026-12-23T12:00:00Z".to_owned(),
        lacks: None,
    }
}

fn texts<'a>(value: &'a Value, key: &str) -> Vec<&'a str> {
    let items = value.as_array().into_iter().flatten();
    items.filter_map(|item| item[key].as_str()).collect()
}

/// What the official schema of SPDX 2.3 asks for, and that references lead somewhere.
fn check_spdx(document: &Value) {
    assert_eq!(document["spdxVersion"], "SPDX-2.3");
    assert_eq!(document["dataLicense"], "CC0-1.0");
    assert_eq!(document["SPDXID"], "SPDXRef-DOCUMENT");
    assert!(!document["name"].as_str().unwrap().is_empty());
    let namespace = document["documentNamespace"].as_str().unwrap();
    assert!(namespace.starts_with("https://") && !namespace.contains('#'));
    let info = &document["creationInfo"];
    let created = info["created"].as_str().unwrap();
    assert!(created.len() == 20 && created.ends_with('Z') && &created[10..11] == "T");
    assert!(
        info["creators"][0]
            .as_str()
            .unwrap()
            .starts_with("Tool: ferro-")
    );
    let packages = document["packages"].as_array().unwrap();
    let mut ids: HashSet<&str> = ["SPDXRef-DOCUMENT", "NONE", "NOASSERTION"].into();
    let own = texts(&document["hasExtractedLicensingInfos"], "licenseId");
    for package in packages {
        let id = package["SPDXID"].as_str().unwrap();
        let name = id.strip_prefix("SPDXRef-").unwrap();
        assert!(
            name.bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"-.".contains(&b)),
            "{id}"
        );
        assert!(ids.insert(id), "{id} twice");
        for key in [
            "name",
            "downloadLocation",
            "licenseDeclared",
            "copyrightText",
        ] {
            assert!(!package[key].as_str().unwrap().is_empty(), "{id}: {key}");
        }
        assert_eq!(package["filesAnalyzed"], false);
        let declared = package["licenseDeclared"].as_str().unwrap();
        assert!(declared == "NOASSERTION" || license::expression(declared).is_some());
        assert!(license::own(declared).all(|l| own.contains(&l)), "{id}");
        for sum in package["checksums"].as_array().into_iter().flatten() {
            assert_eq!(sum["algorithm"], "SHA256");
            assert_eq!(sum["checksumValue"].as_str().unwrap().len(), 64);
        }
        for purl in texts(&package["externalRefs"], "referenceLocator") {
            assert!(purl.starts_with("pkg:"));
        }
    }
    let relations = document["relationships"].as_array().unwrap();
    assert!(
        relations
            .iter()
            .any(|r| r["relationshipType"] == "DESCRIBES")
    );
    for relation in relations {
        for end in ["spdxElementId", "relatedSpdxElement"] {
            assert!(ids.contains(relation[end].as_str().unwrap()), "{relation}");
        }
    }
}

/// The same for CycloneDX 1.6.
fn check_cyclonedx(document: &Value) {
    assert_eq!(document["bomFormat"], "CycloneDX");
    assert_eq!(document["specVersion"], "1.6");
    let serial = document["serialNumber"].as_str().unwrap();
    let uuid = serial.strip_prefix("urn:uuid:").unwrap();
    let lengths: Vec<usize> = uuid.split('-').map(str::len).collect();
    assert_eq!(lengths, [8, 4, 4, 4, 12]);
    assert!(
        uuid.bytes()
            .all(|b| b == b'-' || b.is_ascii_digit() || b.is_ascii_lowercase())
    );
    assert!(uuid[14..].starts_with('8') && uuid[19..].starts_with(['8', '9', 'a', 'b']));
    let root = document["metadata"]["component"]["bom-ref"]
        .as_str()
        .unwrap();
    let mut ids: HashSet<&str> = [root].into();
    for component in document["components"].as_array().unwrap() {
        assert_eq!(component["type"], "application");
        assert!(component["name"].is_string());
        let id = component["bom-ref"].as_str().unwrap();
        assert!(ids.insert(id), "{id} twice");
        for license in component["licenses"].as_array().into_iter().flatten() {
            let declared = license["expression"].as_str();
            assert!(match declared {
                Some(text) => license::expression(text).is_some(),
                None => license["license"]["name"].is_string(),
            });
        }
        for reference in component["externalReferences"]
            .as_array()
            .into_iter()
            .flatten()
        {
            assert!(reference["url"].is_string() && reference["type"].is_string());
        }
    }
    let mut seen = HashSet::new();
    for dependency in document["dependencies"].as_array().unwrap() {
        let from = dependency["ref"].as_str().unwrap();
        assert!(ids.contains(from) && seen.insert(from), "{from}");
        let to = dependency["dependsOn"].as_array().unwrap();
        assert!(to.iter().all(|to| ids.contains(to.as_str().unwrap())));
    }
    for composition in document["compositions"].as_array().unwrap() {
        for of in ["assemblies", "dependencies"] {
            let refs = composition[of].as_array().into_iter().flatten();
            assert!(refs.into_iter().all(|r| ids.contains(r.as_str().unwrap())));
        }
    }
}

#[test]
fn an_spdx_document_has_what_its_schema_asks_for() {
    let document = spdx::document(&inventory(None));
    check_spdx(&document);
    assert!(spdx::is_ours(&document) && !cyclonedx::is_ours(&document));
    let packages = document["packages"].as_array().unwrap();
    // `+` and `_` are no characters of an identifier.
    assert_eq!(
        texts(&document["packages"], "SPDXID"),
        [
            "SPDXRef-brew-app-1.0",
            "SPDXRef-brew-lib-1.0-a",
            "SPDXRef-brew-lib-1.0-a-2",
            "SPDXRef-brew-old-3",
            "SPDXRef-cask-app-2.0",
        ]
    );
    let app = &packages[0];
    assert_eq!(app["downloadLocation"], PUBLIC);
    assert_eq!(app["checksums"][0]["checksumValue"], "ab".repeat(32));
    assert_eq!(app["supplier"], "Organization: Homebrew");
    let story = app["sourceInfo"].as_str().unwrap();
    for said in [
        "Compiled by Homebrew, downloaded by FERRO",
        "Compiled from https://example.org/source.tar.gz (SHA-256 cdcd",
        "changed by patches: https://example.org/a.diff (backport; for CVE-2026-7598, https://example.org/7); https://example.org/b; the file p/c (cherry-pick).",
        "for some cases only (a system, an option), and it is not known whether they were used: the file p/linux (unofficial).",
        "also names other sources, whose addresses are not given here: more.",
    ] {
        assert!(story.contains(said), "{said}\n{story}");
    }
    assert_eq!(app["comment"], "Package of Homebrew, asked for by name.");
    let library = &packages[1];
    assert_eq!(library["licenseDeclared"], "NOASSERTION");
    assert!(
        library["licenseComments"]
            .as_str()
            .unwrap()
            .contains("\"Our own\"")
    );
    let old = &packages[3];
    assert_eq!(old["downloadLocation"], "NOASSERTION");
    assert_eq!(old["supplier"], "NOASSERTION");
    assert_eq!(old.get("checksums"), None);
    // Its record does not say how it was installed, nor if it was asked for.
    let story = old["sourceInfo"].as_str().unwrap();
    assert!(story.starts_with("How it was installed is not recorded."));
    let comment = old["comment"].as_str().unwrap();
    assert!(comment.contains("does not say if it was asked for"));
    assert_eq!(packages[4]["primaryPackagePurpose"], "APPLICATION");
    assert_eq!(packages[4].get("externalRefs"), None);

    let relations = document["relationships"].as_array().unwrap();
    let of = |from: &str, kind: &str| -> Vec<&str> {
        relations
            .iter()
            .filter(|r| r["spdxElementId"] == from && r["relationshipType"] == kind)
            .filter_map(|r| r["relatedSpdxElement"].as_str())
            .collect()
    };
    // Asked for, or needed by nothing.
    assert_eq!(
        of("SPDXRef-DOCUMENT", "DESCRIBES"),
        [
            "SPDXRef-brew-app-1.0",
            "SPDXRef-brew-lib-1.0-a-2",
            "SPDXRef-brew-old-3",
            "SPDXRef-cask-app-2.0",
        ]
    );
    // Known, not all there, none, not known: four different things.
    assert_eq!(
        of("SPDXRef-brew-app-1.0", "DEPENDS_ON"),
        ["SPDXRef-brew-lib-1.0-a", "NOASSERTION"]
    );
    assert!(
        relations
            .iter()
            .any(|r| r["comment"] == "It also needs gone, which is not installed.")
    );
    assert_eq!(of("SPDXRef-brew-lib-1.0-a", "DEPENDS_ON"), ["NONE"]);
    assert_eq!(of("SPDXRef-brew-old-3", "DEPENDS_ON"), ["NOASSERTION"]);
    assert_eq!(
        of("SPDXRef-cask-app-2.0", "DEPENDS_ON"),
        ["SPDXRef-brew-lib-1.0-a"]
    );
}

#[test]
fn a_cyclonedx_document_has_what_its_schema_asks_for() {
    let document = cyclonedx::document(&inventory(None));
    check_cyclonedx(&document);
    assert!(cyclonedx::is_ours(&document) && !spdx::is_ours(&document));
    let app = &document["components"][0];
    assert_eq!(app["hashes"][0]["content"], "ab".repeat(32));
    assert_eq!(
        texts(&app["externalReferences"], "type"),
        ["distribution", "source-distribution"]
    );
    // The kind each is of; not one whose kind is not said, nor one that may not be used.
    assert_eq!(
        app["pedigree"]["patches"],
        json!([
            { "type": "backport", "diff": { "url": "https://example.org/a.diff" }, "resolves": [
                { "type": "security", "id": "CVE-2026-7598" },
                { "type": "defect", "id": "https://example.org/7" },
            ] },
            { "type": "cherry-pick" },
        ])
    );
    let notes = app["pedigree"]["notes"].as_str().unwrap();
    assert!(notes.contains("https://example.org/b;") && notes.contains("the file p/linux"));
    let has = |package: &Value, name: &str| texts(&package["properties"], "name").contains(&name);
    assert!(has(app, "ferro:asked-for") && has(app, "ferro:built-on-the-machine"));
    let old = &document["components"][3];
    assert!(!has(old, "ferro:asked-for") && !has(old, "ferro:built-on-the-machine"));
    // The digest of the sources is with their address only.
    let library = &document["components"][1];
    assert_eq!(library.get("hashes"), None);
    assert_eq!(
        library["externalReferences"][0]["type"],
        "source-distribution"
    );
    assert_eq!(library["licenses"][0]["license"]["name"], "Our own");
    let dependencies = document["dependencies"].as_array().unwrap();
    assert!(dependencies.iter().all(|d| d["ref"] != "brew-old-3"));
    assert_eq!(
        dependencies[0],
        json!({ "ref": "installed",
                "dependsOn": ["brew-app-1.0", "brew-lib-1.0-a-2", "brew-old-3", "cask-app-2.0"] })
    );
    assert_eq!(
        document["compositions"][1],
        json!({ "aggregate": "unknown", "dependencies": ["brew-old-3"] })
    );
    assert_eq!(
        document["compositions"][2],
        json!({ "aggregate": "incomplete", "dependencies": ["brew-app-1.0"] })
    );
}

#[test]
fn the_packages_named_come_with_what_they_need() {
    let all = inventory(Some(vec![4]));
    let names: Vec<&str> = all.components.iter().map(|c| c.id.as_str()).collect();
    assert_eq!(names, ["brew-lib-1.0-a", "cask-app-2.0"]);
    assert_eq!(all.tops, [1]);
    check_spdx(&spdx::document(&all));
    check_cyclonedx(&cyclonedx::document(&all));
    // Nothing installed is a document too.
    let nothing = Inventory {
        components: Vec::new(),
        tops: Vec::new(),
        ..all
    };
    check_spdx(&spdx::document(&nothing));
    check_cyclonedx(&cyclonedx::document(&nothing));
}

/// How the needs of a package are known is told, link by link.
#[test]
fn needs_that_are_not_recorded_are_told_apart() {
    for (told, said) in [
        (Told::All, "does not tell what it needs itself"),
        (Told::Published, "the catalog of Homebrew says"),
    ] {
        let mut all = inventory(None);
        all.components[4].told = told;
        let document = spdx::document(&all);
        check_spdx(&document);
        let story = document["packages"][4]["sourceInfo"].as_str().unwrap();
        assert!(story.contains(said), "{story}");
        let relations = document["relationships"].as_array().unwrap().iter();
        let of: Vec<_> = relations
            .filter(|r| r["spdxElementId"] == "SPDXRef-cask-app-2.0")
            .map(|r| {
                (
                    r["relatedSpdxElement"].as_str().unwrap(),
                    r["comment"].is_string(),
                )
            })
            .collect();
        assert_eq!(
            of,
            [("SPDXRef-brew-lib-1.0-a", true), ("NOASSERTION", false)]
        );
        let document = cyclonedx::document(&all);
        check_cyclonedx(&document);
        let dependencies = document["dependencies"].as_array().unwrap();
        assert!(
            dependencies
                .contains(&json!({ "ref": "cask-app-2.0", "dependsOn": ["brew-lib-1.0-a"] }))
        );
        assert_eq!(
            document["compositions"][1],
            json!({ "aggregate": "unknown", "dependencies": ["brew-old-3", "cask-app-2.0"] })
        );
    }
}

#[test]
fn a_document_that_is_not_complete_says_so() {
    let all = Inventory {
        lacks: Some(ASIDE),
        ..inventory(None)
    };
    let document = spdx::document(&all);
    check_spdx(&document);
    assert!(document["comment"].as_str().unwrap().contains(ASIDE));
    let document = cyclonedx::document(&all);
    check_cyclonedx(&document);
    let compositions = document["compositions"].as_array().unwrap();
    assert!(
        compositions.contains(&json!({ "aggregate": "incomplete", "dependencies": ["installed"] }))
    );
    assert_eq!(document["metadata"]["properties"][1]["value"], ASIDE);
}

/// `git+https://…@<revision>#<path>` in SPDX, of the type `vcs` in CycloneDX.
#[test]
fn a_repository_is_told_from_a_file() {
    let mut all = inventory(None);
    let repository = |url: &str, revision: Option<&str>, branch: Option<&str>| Remote {
        vcs: Some(Vcs {
            tool: "git".to_owned(),
            revision: revision.map(str::to_owned),
            tag: revision.map(|_| "v1".to_owned()),
            branch: branch.map(str::to_owned),
            path: branch.map(|_| "ofl/abeezee".to_owned()),
        }),
        ..Remote::new(url)
    };
    let fonts = repository("https://github.com/google/fonts.git", None, Some("main"));
    let fonts = fonts.address();
    assert_eq!(
        fonts,
        "git+https://github.com/google/fonts.git@refs/heads/main#ofl/abeezee"
    );
    all.components[4].url = Some(fonts.clone());
    let made = all.components[0].made.as_mut().unwrap();
    made.source = Some(repository("https://example.org/a.git", Some("f353"), None));
    let document = spdx::document(&all);
    check_spdx(&document);
    let packages = &document["packages"];
    assert_eq!(packages[4]["downloadLocation"], fonts);
    let story = |i: usize| packages[i]["sourceInfo"].as_str().unwrap();
    assert!(
        story(4).contains("whose commit is not recorded"),
        "{}",
        story(4)
    );
    assert!(story(0).contains("Compiled from git+https://example.org/a.git@f353 (tag v1)."));
    let document = cyclonedx::document(&all);
    check_cyclonedx(&document);
    let references = |i: usize| document["components"][i]["externalReferences"].clone();
    assert_eq!(references(4), json!([{ "type": "vcs", "url": fonts }]));
    assert_eq!(texts(&references(0), "type"), ["distribution", "vcs"]);
}

#[test]
fn a_document_is_made_again_identical_but_for_its_date() {
    let mut first = inventory(None);
    for write in [spdx::document, cyclonedx::document] {
        first.created = "2026-12-23T12:00:00Z".to_owned();
        let one = write(&first);
        assert_eq!(one, write(&inventory(None)));
        // Another date is another document, with an identifier of its own.
        first.created = "2026-12-24T12:00:00Z".to_owned();
        let other = write(&first);
        let id = |d: &Value| (d["documentNamespace"].clone(), d["serialNumber"].clone());
        assert_ne!(id(&one), id(&other));
        assert_eq!(one["packages"], other["packages"]);
        assert_eq!(one["components"], other["components"]);
        assert!(is_sbom(one.to_string().as_bytes()));
    }
    assert!(!is_sbom(b"{}") && !is_sbom(b"mine"));
    // Of another tool.
    assert!(!is_sbom(
        br#"{"spdxVersion":"SPDX-2.3","creationInfo":{"creators":["Tool: syft-1.58.0"]}}"#
    ));
}

#[test]
fn only_public_addresses_are_told() {
    let private = Private {
        home: Some("/home/ada".to_owned()),
        login: Some("ada".to_owned()),
    };
    let dotted = Private {
        home: None,
        login: Some("jean.dupont".to_owned()),
    };
    for text in [
        "https://gitlab.com/jean.dupont/a",
        "https://gitlab.com/Jean.Dupont/a",
        "https://example.org/@jean.dupont",
        "jean.dupont/tools",
    ] {
        assert!(dotted.names(text), "{text}");
    }
    assert!(!dotted.names("https://gitlab.com/jean.duponts/a"));
    for (url, known, public) in [
        (PUBLIC, false, true),
        ("https://example.org/get?os=mac", true, true),
        ("https://example.org/get?token=1", false, false),
        ("https://github.com/ada/tool/x.tar.gz", false, false),
        ("https://github.com/ada/tool/x.tar.gz", true, true),
        ("https://github.com/adapter/x.tar.gz", false, true),
        ("https://ada:secret@example.org/a", true, false),
        ("http://127.0.0.1:8080/a", true, false),
        ("https://[::1]/a", true, false),
        ("https://localhost/a", true, false),
        ("https://forge/a", true, false),
        ("https://forge.corp/a", false, false),
        ("https://nas.local./a", false, false),
        ("https://git.corp.acme.com/a", false, false),
        ("https://nexus.INTERNAL.acme.com/a", false, false),
        ("https://nas.home.arpa/a", false, false),
        ("https://build01.tail1234.ts.net/a", false, false),
        ("https://git.acme.com:8443/a", false, false),
        ("https://corporate.example.org/a", false, true),
        ("https://github.com/Ada/tool/x.tar.gz", false, false),
        ("https://github.com/@ada/x.tar.gz", false, false),
        ("file:///home/ada/a", true, false),
        ("/home/ada/a", true, false),
    ] {
        assert_eq!(private.may_tell(url, known), public, "{url} {known}");
    }
}

#[test]
fn a_package_of_homebrew_is_described_from_its_own_files() {
    let dir = TempDir::new("sbom-keg");
    let prefix = Prefix::new(dir.path());
    let keg = prefix.keg("jq", "1.8.2_1");
    std::fs::create_dir_all(keg.path.join(".brew")).unwrap();
    let definition = "class Jq < Formula\n  homepage \"https://jqlang.github.io/jq/\"\n";
    std::fs::write(keg.path.join(".brew/jq.rb"), definition).unwrap();
    let archive = json!({"packages": [
        {"SPDXID": "SPDXRef-Archive-jq-src", "licenseConcluded": "MIT",
         "downloadLocation": "https://example.org/jq.tar.gz"},
        {"SPDXID": "SPDXRef-Bottle-jq", "downloadLocation": format!("{BOTTLES}jq/blobs/x")},
    ]});
    std::fs::write(keg.path.join("sbom.spdx.json"), archive.to_string()).unwrap();
    let sourced = |c: &Component| c.made.as_ref().is_some_and(|made| made.source.is_some());
    let private = Private::default();
    let read = |receipt: Value, recorded: Option<&str>| {
        let path = keg.path.join("INSTALL_RECEIPT.json");
        std::fs::write(path, receipt.to_string()).unwrap();
        let recorded = recorded.map(|url| Remote {
            url: url.to_owned(),
            sha256: Some("ab".repeat(32)),
            vcs: None,
        });
        formula(&prefix.installed("jq").unwrap(), recorded, &private)
    };
    let core = json!({"poured_from_bottle": true, "source": {"tap": "homebrew/core"}});

    // Installed by FERRO, from Homebrew's own server.
    let c = read(core.clone(), Some(&format!("{BOTTLES}jq/blobs/y")));
    assert_eq!(c.purl.as_deref(), Some("pkg:brew/jq@1.8.2_1"));
    assert_eq!(c.license.as_deref(), Some("MIT"));
    assert_eq!(c.homepage.as_deref(), Some("https://jqlang.github.io/jq/"));
    assert_eq!((c.proof, c.supplier), (Proof::Verified, Some("Homebrew")));
    assert!(sourced(&c) && !c.withheld && c.url.unwrap().ends_with("/y"));
    // From a mirror, which is someone's.
    let c = read(core.clone(), Some("https://mirror.example.org/jq"));
    assert!(c.url.is_none() && c.sha256.is_some() && c.withheld);
    // By Homebrew, which wrote where it took it.
    let c = read(core, None);
    assert_eq!(c.proof, Proof::Noted);
    assert!(c.url.unwrap().ends_with("/x"));
    // Compiled there: what was downloaded is the sources.
    let c = read(
        json!({"poured_from_bottle": false, "source": {"tap": "acme/tools"}}),
        None,
    );
    assert_eq!(c.url.as_deref(), Some("https://example.org/jq.tar.gz"));
    assert_eq!(c.purl.as_deref(), Some("pkg:brew/acme/tools/jq@1.8.2_1"));
    assert!(c.built == Some(true) && c.supplier.is_none() && !sourced(&c));
    // Compiled by the owner of another source, not by Homebrew.
    let c = read(
        json!({"poured_from_bottle": true, "source": {"tap": "acme/tools"}}),
        None,
    );
    assert!(c.supplier.is_none() && !c.story().contains("Compiled by Homebrew"));
    assert!(c.story().starts_with("Package published compiled"));
    // Nothing says it comes from Homebrew.
    let c = read(json!({"poured_from_bottle": true}), None);
    assert!(!c.story().contains("Compiled by Homebrew"));
    assert_eq!((c.purl, c.supplier), (None, None));
    // Damaged: neither compiled here nor asked for, as far as is known; what is noted of
    // its sources is not what was downloaded.
    let c = read(json!("damaged"), Some(&format!("{BOTTLES}jq/blobs/y")));
    assert_eq!((c.built, c.asked, c.supplier), (None, None, None));
    assert!(sourced(&c) && !c.story().contains("on the machine"));
    // What a private source says of its patches is not told, but counted.
    std::fs::write(
        keg.path.join(".brew/jq.rb"),
        "class Jq < Formula\n  desc \"Tool of ada\"\n  patch do\n    url \"https://git.corp.acme.com/x.patch\"\n  end\n  \
         patch do\n    file \"Patches/ada/x.patch\"\n  end\nend\n",
    )
    .unwrap();
    std::fs::remove_file(keg.path.join("sbom.spdx.json")).unwrap();
    let ada = Private {
        login: Some("ada".to_owned()),
        ..Private::default()
    };
    let c = formula(&prefix.installed("jq").unwrap(), None, &ada);
    let story = c.story();
    assert!(c.withheld && c.description.is_none());
    assert!(
        story.contains("one that is not given here; one that is not given here"),
        "{story}"
    );
    assert!(story.contains("The sources it was compiled from are not recorded."));
    // Written once for several: no address, and not counted as one.
    std::fs::write(
        keg.path.join(".brew/jq.rb"),
        "class Jq < Formula\n  %w[1 2].each do |p|\n    patch :p0 do\n      \
         url \"https://example.org/jq-#{p}\"\n      type :cherry_pick\n    end\n  end\nend\n",
    )
    .unwrap();
    let c = formula(&prefix.installed("jq").unwrap(), None, &Private::default());
    let patches = &c.made.as_ref().unwrap().patches;
    assert_eq!(
        (patches.len(), &patches[0].url, patches[0].kind),
        (1, &None, None)
    );
    assert!(c.story().contains(
        "one or more (cherry-pick) whose names its formula computes, https://example.org/jq-#{p}"
    ));
    // A source named after the user is not told.
    let ada = Private {
        login: Some("ada".to_owned()),
        ..Private::default()
    };
    let mut c = Component::new(Kind::Formula, "x", None);
    tap(&mut c, Some("ada/tools"), "homebrew/core", &ada);
    assert_eq!(
        (c.purl, c.origin.as_str()),
        (None, "another source of Homebrew")
    );
}

#[test]
fn every_official_licence_is_an_expression() {
    let registries = RegistrySet::load(std::path::Path::new("/nowhere"));
    let mut count = 0;
    for (_, formula) in registries.formulas() {
        let text = formula.package.license.as_deref().unwrap_or_default();
        assert!(license::expression(text).is_some(), "{text}");
        count += 1;
    }
    assert!(count > 100);
}
