//! What is said of versions, from answers OSV gave (recorded in December 2026, without
//! their links).

use super::bounds::{Nothing, Range, Said, Stop, names, plain};
use super::entry::{Entry, Raw, Reading, Verdict, printable};
use super::project::{Project, projects};
use super::*;
use serde::Deserialize;
use serde_json::{Value, json};

const XZ: &str = include_str!("fixtures/xz.json");
const JQ: &str = include_str!("fixtures/jq.json");
const RIPGREP: &str = include_str!("fixtures/ripgrep.json");
const CURL: &str = include_str!("fixtures/curl.json");
const LLAMA: &str = include_str!("fixtures/llama.json");
/// Entries whose bounds are not plain versions; most of their lists of versions, and the
/// packages of distributions they name, are left out.
const BOUNDS: &str = include_str!("fixtures/bounds.json");

fn project(address: &str) -> Project {
    projects("", &[address]).remove(0)
}

fn read(raw: &Value, project: &Project) -> Option<Entry> {
    match Entry::read(&Raw::deserialize(raw).unwrap(), project) {
        Reading::Entry(entry) => Some(*entry),
        _ => None,
    }
}

/// An entry of [`BOUNDS`] about a project.
fn bounded(id: &str, project: &Project) -> Entry {
    let mut entries = entries(BOUNDS, project).into_iter();
    entries.find(|entry| entry.id == id).unwrap()
}

/// What the entry `id` says of each version, about the project at an address.
fn says(id: &str, address: &str, expected: &[(&str, Verdict)]) {
    let entry = bounded(
        id,
        &Project::repository(address.trim_start_matches("https://")),
    );
    for (version, expected) in expected {
        assert_eq!(
            verdict(&entry, version),
            *expected,
            "{id} {version}: {entry:?}"
        );
    }
}

/// The entries of an answer about a project.
fn entries(answer: &str, project: &Project) -> Vec<Entry> {
    let answer: Value = serde_json::from_str(answer).unwrap();
    let entries = answer["vulns"].as_array().unwrap();
    entries.iter().filter_map(|e| read(e, project)).collect()
}

fn known(project: &Project, entries: Vec<Entry>) -> BTreeMap<Project, Known> {
    BTreeMap::from([(project.clone(), Known::of(project, entries))])
}

/// `version` installed and `available` published, of a package of `project`.
fn installed(project: &Project, version: &str, available: Option<&str>) -> Subject {
    let mut subject = Needs::default().subject("tool", version, Source::Homebrew, false);
    subject.projects = vec![project.clone()];
    subject.upstream = version.to_owned();
    subject.upgrade = available.map(str::to_owned);
    subject.checked.available = available.map(str::to_owned);
    subject.current = available.is_none();
    subject
}

fn ids(findings: &[Finding]) -> Vec<&str> {
    findings.iter().map(|f| f.id.as_str()).collect()
}

#[test]
fn a_version_is_told_from_the_ones_around_it() {
    let xz = project("https://github.com/tukaani-project/xz/releases");
    let known = known(&xz, entries(XZ, &xz));
    let found = |version: &str| {
        let checked = check(installed(&xz, version, Some("5.8.5")), &known);
        ids(&checked.vulnerabilities).join(" ")
    };
    assert_eq!(found("5.2.5"), "");
    assert_eq!(found("5.4.0"), "CVE-2025-31115");
    assert_eq!(found("5.6.0"), "CVE-2024-3094 CVE-2025-31115");
    assert_eq!(found("5.6.2"), "CVE-2025-31115");
    assert_eq!(found("5.8.1"), "");

    let checked = check(installed(&xz, "5.6.1", Some("5.8.5")), &known);
    assert_eq!(checked.status, VulnerabilityStatus::Vulnerable);
    let backdoor = &checked.vulnerabilities[0];
    assert_eq!(backdoor.severity, Some(Severity::Critical));
    assert_eq!(backdoor.aliases, ["GHSA-rxwq-x6h5-x525"]);
    assert_eq!(backdoor.last_affected.as_deref(), Some("5.6.1"));
    assert_eq!(backdoor.url, "https://osv.dev/vulnerability/CVE-2024-3094");
    let decoder = &checked.vulnerabilities[1];
    assert_eq!(decoder.fixed.as_deref(), Some("5.8.1"));
    assert!(decoder.corrected_by_upgrade);
    // The version available is not enough.
    let checked = check(installed(&xz, "5.6.1", Some("5.8.0")), &known);
    assert!(checked.vulnerabilities[0].corrected_by_upgrade);
    assert!(!checked.vulnerabilities[1].corrected_by_upgrade);
}

#[test]
fn entries_about_the_same_vulnerability_are_one() {
    let curl = project("https://github.com/curl/curl.git");
    let both = known(&curl, entries(CURL, &curl));
    let checked = check(installed(&curl, "8.10.0", None), &both);
    let [found] = checked.vulnerabilities.as_slice() else {
        panic!("{checked:?}");
    };
    assert_eq!(found.id, "CVE-2025-0167");
    assert!(found.aliases.contains(&"CURL-CVE-2025-0167".to_owned()));
    assert_eq!(found.fixed.as_deref(), Some("8.12.0"));
    assert_eq!(found.summary, "netrc and default credential leak");
    // Without a CVE, the names they share tell, through others too.
    let (a, b) = (entry("GHSA-a", &[]), entry("GHSA-b", &[]));
    let c = entry("RUSTSEC-1", &["GHSA-a", "GHSA-b"]);
    let d = entry("GO-1", &["GHSA-b"]);
    assert_eq!(Vulnerability::all(&[&a, &b, &c, &d]).len(), 1);
    assert_eq!(Vulnerability::all(&[&a, &b]).len(), 2);
}

fn entry(id: &str, aliases: &[&str]) -> Entry {
    Entry {
        id: id.to_owned(),
        aliases: aliases.iter().map(|a| (*a).to_owned()).collect(),
        summary: String::new(),
        severity: None,
        vectors: Vec::new(),
        spans: Vec::new(),
        versions: "1.0".to_owned(),
        others: String::new(),
    }
}

#[test]
fn vulnerabilities_reported_together_are_not_one() {
    // Five of rsync share a name: 3.2.3 has all of them but the first.
    let rsync = project("https://github.com/RsyncProject/rsync");
    let both = known(&rsync, entries(BOUNDS, &rsync));
    let checked = check(installed(&rsync, "3.2.3", None), &both);
    assert_eq!(ids(&checked.vulnerabilities), ["CVE-2024-12085"]);
    let aliases = &checked.vulnerabilities[0].aliases;
    assert_eq!(aliases, &["GHSA-p5pg-x43v-mvqj"]);
    let checked = check(installed(&rsync, "3.3.0", None), &both);
    assert_eq!(checked.vulnerabilities.len(), 2);

    // An entry about several is not told twice, and is not lost when it is alone.
    let several = entry("GHSA-x", &["CVE-1", "CVE-2"]);
    let one = entry("CVE-1", &["GHSA-x"]);
    let found = |entries: &[&Entry], corrected: &[&str]| {
        let entries = entries.iter().map(|e| (*e).clone()).collect();
        let mut subject = installed(&rsync, "1.0", None);
        subject.corrected = corrected.iter().map(|id| (*id).to_owned()).collect();
        let checked = check(subject, &known(&rsync, entries));
        ids(&checked.vulnerabilities).join(" ")
    };
    assert_eq!(found(&[&several, &one], &[]), "CVE-1");
    assert_eq!(found(&[&several], &[]), "GHSA-x");
    // Correcting one of the two is not enough.
    assert_eq!(found(&[&several], &["CVE-1"]), "GHSA-x");
    assert_eq!(found(&[&several], &["CVE-1", "CVE-2"]), "");
    assert_eq!(found(&[&several], &["GHSA-x"]), "");
}

#[test]
fn a_registry_of_a_language_knows_its_own_packages() {
    let crates = projects("ripgrep", &[]).remove(0);
    let known = known(&crates, entries(RIPGREP, &crates));
    let old = check(installed(&crates, "12.1.1", None), &known);
    assert_eq!(ids(&old.vulnerabilities), ["CVE-2021-3013"]);
    let now = check(installed(&crates, "15.1.0", None), &known);
    assert_eq!(now.status, VulnerabilityStatus::NothingKnown);
    // The same answer says nothing of another project.
    let other = project("https://github.com/a/b");
    assert!(entries(RIPGREP, &other).is_empty());
}

#[test]
fn the_reports_of_robots_are_apart() {
    let jq = project("https://github.com/jqlang/jq");
    let known = known(&jq, entries(JQ, &jq));
    let checked = check(installed(&jq, "1.8.1", None), &known);
    assert_eq!(checked.status, VulnerabilityStatus::NothingKnown);
    assert_eq!(ids(&checked.to_confirm), ["OSV-2024-396"]);
    let checked = check(installed(&jq, "1.6", None), &known);
    assert!(checked.to_confirm.is_empty());
}

#[test]
fn what_cannot_be_compared_is_not_a_good_answer() {
    let llama = project("https://github.com/ggml-org/llama.cpp");
    // `b7824` corrects it: that says nothing of 1.2.0, and all of b7000.
    let builds = known(&llama, entries(LLAMA, &llama));
    let checked = check(installed(&llama, "1.2.0", None), &builds);
    assert_eq!(checked.reason, Some(NotChecked::NoVersions));
    assert_eq!(checked.not_compared, 1);
    let old = check(installed(&llama, "7000", None), &builds);
    assert_eq!(ids(&old.vulnerabilities), ["CVE-2026-33298"]);

    let nothing = known(&llama, Vec::new());
    let checked = check(installed(&llama, "1.2.0", None), &nothing);
    assert_eq!(checked.status, VulnerabilityStatus::NotChecked);
    assert_eq!(checked.reason, Some(NotChecked::NothingOnProject));
    let mut unknown = installed(&llama, "1.2.0", None);
    unknown.projects.clear();
    let checked = check(unknown, &builds);
    assert_eq!(checked.reason, Some(NotChecked::NoProject));
    let checked = check(installed(&llama, "nightly", None), &builds);
    assert_eq!(checked.reason, Some(NotChecked::Unversioned));
}

#[test]
fn a_patch_of_the_formula_corrects_the_version_it_is_in() {
    let xz = project("https://github.com/tukaani-project/xz");
    let known = known(&xz, entries(XZ, &xz));
    let patched = |id: &str, available: Option<&str>| {
        let mut subject = installed(&xz, "5.4.0", available);
        subject.corrected = vec![id.to_owned()];
        check(subject, &known)
    };
    for id in ["CVE-2025-31115", "GHSA-6cc8-p5mm-29w2"] {
        let checked = patched(id, None);
        assert_eq!(checked.status, VulnerabilityStatus::NothingKnown);
        assert_eq!(checked.patched, ["CVE-2025-31115"]);
        // An older revision has not that patch: the upgrade (`5.4.0_1`) brings it.
        let checked = patched(id, Some("5.4.0"));
        assert!(checked.vulnerabilities[0].corrected_by_upgrade);
    }
    assert_eq!(patched("CVE-2000-1", None).vulnerabilities.len(), 1);
}

/// An entry about `github.com/a/tool` with this given apart, not tied to its tags.
fn untied(range: Value) -> Entry {
    let raw = json!({
        "id": "CVE-2026-1",
        "affected": [{ "ranges": [{ "type": "GIT", "repo": "https://github.com/a/tool" }],
                       "versions": ["0.1"] }],
        "database_specific": { "unresolved_ranges": [{ "extracted_events": [range] }] },
    });
    read(&raw, &project("https://github.com/a/tool")).unwrap()
}

/// An entry about `github.com/a/tool` with these ranges.
fn ranged(ranges: Value) -> Entry {
    let raw = json!({
        "id": "CVE-2026-1",
        "affected": [{ "ranges": [{
            "type": "GIT",
            "repo": "https://github.com/A/Tool.git",
            "events": [{ "introduced": "0" }],
            "database_specific": { "extracted_events": ranges },
        }]}],
    });
    read(&raw, &project("https://github.com/a/tool")).unwrap()
}

fn verdict(entry: &Entry, version: &str) -> Verdict {
    let corrections: Vec<&String> = entry.corrections().collect();
    entry.judge(version, &corrections)
}

#[test]
fn ranges_are_read_with_care() {
    let range = |from: &str, kind: &str, to: &str| json!({ "source": "CPE_RANGE", "range": [{ "introduced": from }, { kind: to }] });
    // Tags as projects write them.
    let tags = ranged(json!([range("tool-1_2_0", "fixed", "v1.3.0")]));
    for (version, expected) in [
        ("1.1.9", Verdict::Clear),
        ("1.2", Verdict::Affected),
        ("1.3.0-rc1", Verdict::Affected),
        ("1.3", Verdict::Clear),
    ] {
        assert_eq!(verdict(&tags, version), expected, "{version}");
    }
    // A letter counts.
    let letters = ranged(json!([range("1.1.1", "last_affected", "1.1.1k")]));
    assert_eq!(verdict(&letters, "1.1.1k"), Verdict::Affected);
    assert_eq!(verdict(&letters, "1.1.1w"), Verdict::Clear);
    // The correction of its own branch counts, unless the range starts after it.
    let branches = ranged(json!([
        range("0", "fixed", "9.0.72"),
        range("0", "fixed", "10.1.6"),
    ]));
    assert_eq!(verdict(&branches, "9.0.71"), Verdict::Affected);
    assert_eq!(verdict(&branches, "9.0.125"), Verdict::Clear);
    assert_eq!(verdict(&branches, "9.1.0"), Verdict::Affected);
    assert_eq!(verdict(&branches, "10.0.0"), Verdict::Affected);
    let again = ranged(json!([
        range("0", "fixed", "9.0.72"),
        range("9.0.80", "fixed", "10.1.6"),
    ]));
    assert_eq!(verdict(&again, "9.0.125"), Verdict::Affected);
    let wildcard = ranged(json!([range("2.0", "fixed", "6.*")]));
    assert_eq!(verdict(&wildcard, "5.9"), Verdict::Affected);
    assert_eq!(verdict(&wildcard, "6.1"), Verdict::Clear);
    let wildcard = ranged(json!([range("2.0", "last_affected", "6.*")]));
    assert_eq!(verdict(&wildcard, "6.1"), Verdict::Affected);
    assert_eq!(verdict(&wildcard, "7.0"), Verdict::Clear);
    // Another component's numbers are not the project's.
    let other = ranged(json!([range("0", "fixed", "Fixed in gzip 1.12")]));
    assert_eq!(verdict(&other, "5.2"), Verdict::Unknown);
    // Commits, links and the versions of a system are not its versions.
    for ranges in [
        json!([range("0", "last_affected", "88f01a7")]),
        json!([{ "source": "REFERENCES_TAG", "range": [{ "fixed": "9.0" }] }]),
        json!([{ "source": "CPE_STRING", "cpe": "cpe:2.3:o:debian:debian_linux:8.0:*",
                 "range": [{ "introduced": "0" }, { "last_affected": "8.0" }] }]),
        json!([{ "source": "DESCRIPTION", "range": [{ "introduced": "1.0" }] }]),
        json!("nonsense"),
    ] {
        let verdict = verdict(&ranged(ranges.clone()), "3.0");
        let not_compared = matches!(verdict, Verdict::Unknown | Verdict::Silent);
        assert!(not_compared, "{ranges} {verdict:?}");
    }
}

const IN: Verdict = Verdict::Affected;
const OUT: Verdict = Verdict::Clear;
const UNKNOWN: Verdict = Verdict::Unknown;

#[test]
fn what_osv_could_not_tie_to_a_tag_is_read_too() {
    says(
        "CVE-2026-120664",
        "https://github.com/openssl/openssl",
        &[
            ("3.5.10", IN),
            ("3.5.11", OUT),
            ("4.1.1", IN),
            ("4.1.2", OUT),
        ],
    );
    // An older start does not replace the one that is given.
    let sqlite = "https://github.com/sqlite/sqlite";
    let versions = [("3.40.0", OUT), ("3.43.1", IN), ("3.43.2", OUT)];
    says("CVE-2024-0232", sqlite, &versions);
    // "EIA-608 with a size of 3" is no version.
    let gstreamer = "https://gitlab.freedesktop.org/gstreamer/gstreamer";
    let versions = [("1.24.9", IN), ("1.28.5", OUT)];
    says("CVE-2024-47539", gstreamer, &versions);
    // The versions of NGINX Plus (`R36 P2`) are not those of nginx, and all since
    // 0.6.18 but the last two branches have it.
    says(
        "CVE-2026-123634",
        "https://github.com/nginx/nginx",
        &[
            ("1.29.0", IN),
            ("1.30.6", IN),
            ("1.30.7", OUT),
            ("1.31.11", OUT),
        ],
    );
}

#[test]
fn what_osv_could_not_tie_to_a_tag_may_be_a_mistake() {
    let of = |source: &str, range: Value| untied(json!({ "source": source, "range": range }));
    // Of the same numbers, it is believed; of others, nobody knows; and any number is
    // found in a story.
    let field = of("AFFECTED_FIELD", json!([{ "fixed": "3.5.2" }]));
    assert_eq!(verdict(&field, "3.5.1"), IN);
    assert_eq!(verdict(&field, "3.5.2"), OUT);
    assert_eq!(verdict(&field, "2.0"), UNKNOWN);
    let since = json!([{ "introduced": "1.0" }, { "fixed": "3.5.2" }]);
    assert_eq!(verdict(&of("AFFECTED_FIELD", since), "2.0"), IN);
    for story in ["571", "256mb", "63"] {
        let story = of("DESCRIPTION", json!([{ "last_affected": story }]));
        assert_eq!(verdict(&story, "2.0"), OUT);
    }
    // One end for each branch.
    let branches = ["7.5.35", "8.0.39", "8.4.2"]
        .map(|v| json!([{ "introduced": "*" }, { "last_affected": v }]));
    let branches: Vec<Value> = branches
        .iter()
        .flat_map(|b| b.as_array().unwrap().clone())
        .collect();
    let branches = of("AFFECTED_FIELD", branches.into());
    for (version, expected) in [
        ("8.0.39", IN),
        ("8.0.46", OUT),
        ("8.4.2", IN),
        ("8.4.3", OUT),
    ] {
        assert_eq!(verdict(&branches, version), expected, "{version}");
    }
}

#[test]
fn a_version_is_not_before_a_day() {
    let days = ranged(json!([{ "source": "CPE_RANGE", "range": [{ "fixed": "2026.4.30" }] }]));
    for (version, expected) in [("0.22.4", UNKNOWN), ("2026.4.1", IN), ("2026.5.1", OUT)] {
        assert_eq!(verdict(&days, version), expected, "{version}");
    }
    let before = ranged(json!([{ "source": "CPE_RANGE", "range": [{ "fixed": "1.5" }] }]));
    assert_eq!(verdict(&before, "2026.5.1"), OUT);
}

#[test]
fn an_older_line_is_not_the_main_one() {
    let magick = "https://github.com/ImageMagick/ImageMagick6";
    // "Before 7.1.1-6" is not said of 6.9; "before 6.9.12-84" is.
    says(
        "CVE-2023-1906",
        magick,
        &[("6.9.12-83", IN), ("6.9.12-84", OUT)],
    );
}

#[test]
fn what_is_of_another_product_is_not_said_of_this_one() {
    let entry = |cpes: Value, other: &str| {
        let ours = json!({ "type": "GIT", "repo": "https://github.com/a/tool" });
        let raw = json!({
            "id": "CVE-2026-1",
            "affected": [{ "ranges": [ours, { "type": "GIT", "repo": other }],
                           "versions": ["1.0"] }],
            "database_specific": { "unresolved_ranges": [{
                "cpes": cpes,
                "extracted_events": [{ "source": "CPE_RANGE", "range": [{ "fixed": "2.5" }] }],
            }]},
        });
        read(&raw, &project("https://github.com/a/tool")).unwrap()
    };
    let ours = "https://github.com/a/tool.git";
    let cpe = |name: &str| json!([format!("cpe:2.3:{name}:*:*")]);
    for (cpes, other, expected) in [
        (Value::Null, ours, IN),
        (Value::Null, "https://github.com/a/other", UNKNOWN),
        (cpe("a:someone:tool"), "https://github.com/a/other", IN),
        (cpe("a:someone:tool_server"), ours, UNKNOWN),
        (cpe("a:someone:program"), ours, OUT),
        (cpe("o:debian:debian_linux"), ours, OUT),
    ] {
        assert_eq!(
            verdict(&entry(cpes.clone(), other), "2.0"),
            expected,
            "{cpes}"
        );
    }
}

#[test]
fn the_portable_versions_of_openssh_are_those_of_openssh() {
    let openssh = "https://github.com/openssh/openssh-portable";
    says(
        "CVE-2025-26465",
        openssh,
        &[("9.8p1", IN), ("9.9p2", OUT), ("6.7p1", OUT)],
    );
    says("CVE-2025-32728", openssh, &[("9.9p1", IN), ("10.0p1", OUT)]);
    says(
        "CVE-2023-51767",
        openssh,
        &[("9.8p1", UNKNOWN), ("10.0p2", UNKNOWN), ("10.1p1", OUT)],
    );
    // For others, a patch after the last version concerned may correct it, or not.
    let last = ranged(json!([{ "source": "CPE_RANGE", "range": [{ "last_affected": "1.2" }] }]));
    for (version, expected) in [
        ("1.2", IN),
        ("1.2p1", UNKNOWN),
        ("1.2-3", UNKNOWN),
        ("1.2.1", OUT),
        ("1.20", OUT),
    ] {
        assert_eq!(verdict(&last, version), expected, "{version}");
    }
}

#[test]
fn a_bound_that_is_a_sentence_is_understood_or_said_not_to_be() {
    let exactly = |v: &str| Range::Exactly(v.to_owned());
    let before = |v: &str| Range::Between(None, Stop::Before(v.to_owned()));
    let up_to = |v: &str| Range::Between(None, Stop::At(v.to_owned()));
    let from = |a: &str, b: &str| Range::Between(Some(a.to_owned()), Stop::At(b.to_owned()));
    let since = |a: &str, b: &str| Range::Between(Some(a.to_owned()), Stop::Before(b.to_owned()));
    let said = |text: &str, address: &str| {
        let names = names(address);
        super::bounds::read(text, &names[0], &names)
    };
    // Each was found in an entry.
    for (address, text, expected) in [
        ("curl/curl", "curl-8_10_0", vec![exactly("8.10.0")]),
        (
            "nats-io/nats-server",
            "< < 2.11.15",
            vec![before("2.11.15")],
        ),
        (
            "systemd/systemd",
            "Fixed in systemd v252-rc1",
            vec![before("252-rc1")],
        ),
        (
            "ImageMagick/ImageMagick",
            "Fixed in ImageMagick 6.9.12-26, ImageMagick 7.1.0-11",
            vec![before("6.9.12-26"), before("7.1.0-11")],
        ),
        (
            "samba-team/samba",
            "Versions prior to samba 4.16.4, samba 4.15.9",
            vec![before("4.16.4"), before("4.15.9")],
        ),
        (
            "samba-team/samba",
            "Affects samba since 4.17.0, Fixed samba 4.17.2.",
            vec![since("4.17.0", "4.17.2")],
        ),
        (
            "openssl/openssl",
            "Fixed in OpenSSL 3.0.3 (Affected 3.0.0,3.0.1,3.0.2)",
            vec![exactly("3.0.0"), exactly("3.0.1"), exactly("3.0.2")],
        ),
        (
            "openssl/openssl",
            "Fixed in OpenSSL 3.0.6 (Affected 3.0.0-3.0.5)",
            vec![from("3.0.0", "3.0.5")],
        ),
        (
            "PCRE2Project/pcre2",
            "Fixed in pcre2-10.40.",
            vec![before("10.40")],
        ),
        ("a/b", ">= 4.3.0 < 4.9.4", vec![since("4.3.0", "4.9.4")]),
        (
            "a/b",
            "<= 1.3.2, < 1.3.3",
            vec![up_to("1.3.2"), before("1.3.3")],
        ),
        ("a/b", "= 0.11.0", vec![exactly("0.11.0")]),
        ("a/b", "1.10.0 to 1.14.1", vec![from("1.10.0", "1.14.1")]),
        ("a/b", "v1.29.0 - v1.29.3", vec![from("1.29.0", "1.29.3")]),
        (
            "a/b",
            "All versions from 0.0.1 to 3.0.25",
            vec![from("0.0.1", "3.0.25")],
        ),
        ("a/b", "2.6 and earlier", vec![up_to("2.6")]),
        (
            "a/b",
            "version 2.1 or later",
            vec![Range::Since("2.1".to_owned())],
        ),
        (
            "apache/tomcat",
            "Apache Tomcat 9 9.0.30 to 9.0.64",
            vec![from("9.0.30", "9.0.64")],
        ),
        ("a/b", "6.*", vec![Range::Branch("6".to_owned())]),
        ("krb5/krb5", "5-1.16", vec![exactly("1.16")]),
        (
            "curl/curl",
            "curl 4.9 to and include curl 7.82.0 are affected",
            vec![from("4.9", "7.82.0")],
        ),
    ] {
        let ranges = Said::Ranges {
            ranges: expected,
            ours: true,
        };
        assert_eq!(said(text, address), ranges, "{text}");
    }
    // Of a part of the project, or of another.
    for text in [
        "cranelift-codegen: >= 0.93.0, < 0.93.1",
        "github.com/moby/moby/v2/daemon < 2.0.0-beta.14",
        "@contentauth/c2pa-web@0.13.4",
        "Oracle Java SE:8u391",
        "Fixed in gzip 1.12",
    ] {
        let said = said(text, "a/b");
        assert!(
            !matches!(said, Said::Ranges { ours: true, .. }),
            "{text}: {said:?}"
        );
    }
    for text in [
        "2.6.4, 2.2.21, 1.10.27",
        ">= 3.0.0, 3.5.0",
        "15 SP6",
        "R32 P7",
        "?",
        "<=",
        "not affected 1.2",
        "Affected: 7.0.0, Fixed: 7.2.0-rc0",
        "1.22.4 and 8dddb9ad2009705dfc3e50d59d7c56fc7314cfc3",
        "1.0 is good (see 2.0)",
        &"1.0, ".repeat(200),
    ] {
        assert_eq!(said(text, "a/b"), Said::NotUnderstood, "{text}");
    }
    for text in ["Commit d20315b", "Master Commit 767a105", "88f01a7"] {
        assert_eq!(said(text, "a/b"), Said::Commit, "{text}");
    }
    assert_eq!(said("*", "a/b"), Said::Nothing(Nothing::Any));
    assert_eq!(said("0", "a/b"), Said::Nothing(Nothing::Zero));

    // In whole entries. OSV lists 2.11.15, which it read in `< < 2.11.15`.
    let nats = "https://github.com/nats-io/nats-server";
    let versions = [("2.11.14", IN), ("2.11.15", OUT), ("2.12.5", IN)];
    says("CVE-2026-33218", nats, &versions);
    let magick = "https://github.com/ImageMagick/ImageMagick";
    says(
        "CVE-2023-1906",
        magick,
        &[("7.1.0-19", IN), ("7.1.1-6", OUT)],
    );
}

#[test]
fn a_bound_of_zero_gives_no_version() {
    let gnutls = "https://gitlab.com/gnutls/gnutls";
    for id in ["CVE-2025-14831", "CVE-2026-42015"] {
        says(id, gnutls, &[("3.8.9", UNKNOWN), ("3.9.0", UNKNOWN)]);
    }
    let glibc = "https://sourceware.org/git/glibc";
    says("CVE-2026-121757", glibc, &[("2.41", IN), ("2.0", OUT)]);
}

#[test]
fn an_entry_filed_under_a_copy_of_the_repository_counts() {
    let gstreamer = "https://gitlab.freedesktop.org/gstreamer/gstreamer.git";
    says(
        "CVE-2026-73434",
        gstreamer,
        &[("1.28.5", IN), ("1.28.6", OUT)],
    );
    for (one, other) in [
        (
            "https://git.ffmpeg.org/ffmpeg.git",
            "https://github.com/FFmpeg/FFmpeg",
        ),
        (
            "https://gitlab.gnome.org/GNOME/glib",
            "https://github.com/gnome/glib",
        ),
        (
            "https://git.samba.org/rsync.git",
            "https://github.com/RsyncProject/rsync",
        ),
    ] {
        for (one, other) in [(one, other), (other, one)] {
            let of = |address: &str| Project::repository(&super::project::place(address));
            assert!(of(one).is_same(&of(other)), "{one} {other}");
        }
    }
    let git = project("https://github.com/git/git");
    assert!(!git.is_same(&project("https://github.com/git-for-windows/git")));
}

#[test]
fn a_version_that_is_listed_is_concerned() {
    // The ranges it gives stop before.
    let picoclaw = "https://github.com/sipeed/picoclaw";
    says(
        "CVE-2026-16081",
        picoclaw,
        &[("0.3.1", IN), ("0.2.9", IN), ("0.3.2", OUT)],
    );
    // Unless it is one of a part with its own numbers.
    let raw = json!({
        "id": "CVE-2026-1",
        "affected": [{ "ranges": [{ "type": "GIT", "repo": "https://github.com/a/tool" }],
                       "versions": ["v1.0.0", "cmd/helper/v1.6.2", "@scope/part@1.7.0"] }],
    });
    let entry = read(&raw, &project("https://github.com/a/tool")).unwrap();
    for (version, expected) in [
        ("1.0", IN),
        ("1.6.2", UNKNOWN),
        ("1.7", UNKNOWN),
        ("2", OUT),
    ] {
        assert_eq!(verdict(&entry, version), expected, "{version}");
    }
}

#[test]
fn a_list_of_several_repositories_is_not_of_each() {
    let of = |events: Value| {
        let ours = json!({ "type": "GIT", "repo": "https://github.com/a/tool",
            "database_specific": { "extracted_events": [{ "source": "CPE_RANGE", "range": events }] } });
        let raw = json!({
            "id": "CVE-2026-1",
            "affected": [{ "ranges": [ours, { "type": "GIT", "repo": "https://github.com/a/b" }],
                           "versions": ["v1.22.0", "tool-1.4"] }],
        });
        read(&raw, &project("https://github.com/a/tool")).unwrap()
    };
    let entry = of(json!([{ "introduced": "0" }, { "fixed": "1.3" }]));
    for (version, expected) in [
        ("1.2", IN),
        ("1.4", IN),
        ("1.22.0", UNKNOWN),
        ("1.23.0", OUT),
    ] {
        assert_eq!(verdict(&entry, version), expected, "{version}");
    }
    let unread = of(json!([]));
    assert_eq!(verdict(&unread, "1.22.0"), UNKNOWN);
    // Nor does it say what the commits of this one come to.
    let commit = "9b4c6e1f0a2d3b5c7e8f9a0b1c2d3e4f5a6b7c8d";
    let ranges = json!([
        { "source": "CPE_RANGE", "range": [{ "introduced": "0" }, { "fixed": "1.3" }] },
        { "source": "REFERENCES", "range": [{ "introduced": "0" }, { "fixed": commit }] },
    ]);
    let raw = json!({
        "id": "CVE-2026-2",
        "affected": [{
            "ranges": [
                { "type": "GIT", "repo": "https://github.com/a/tool",
                  "database_specific": { "extracted_events": ranges } },
                { "type": "GIT", "repo": "https://github.com/a/b" },
            ],
            "versions": ["v1.22.0"],
        }],
    });
    let both = read(&raw, &project("https://github.com/a/tool")).unwrap();
    assert_eq!(verdict(&both, "2.0"), UNKNOWN);
}

#[test]
fn a_tag_of_another_part_of_the_repository_is_not_of_this_one() {
    // The daemon has its own numbers: 2.3.5 of it is not that of the client.
    let miniupnp = project("https://github.com/miniupnp/miniupnp");
    let raw = json!({
        "id": "CVE-2026-110656",
        "affected": [{
            "ranges": [{ "type": "GIT", "repo": "https://github.com/miniupnp/miniupnp",
                "database_specific": { "extracted_events": [{ "source": "AFFECTED_FIELD",
                    "range": [{ "introduced": "0" }, { "last_affected": "2.3.3" }] }] } }],
            "versions": ["miniupnpd_2_3_5", "miniupnpc_2_3_3"],
        }],
    });
    let entry = read(&raw, &miniupnp).unwrap();
    for (version, expected) in [("2.3.3", IN), ("2.3.5", UNKNOWN), ("2.3.6", OUT)] {
        assert_eq!(verdict(&entry, version), expected, "{version}");
    }
}

#[test]
fn a_letter_is_a_correction_of_its_branch() {
    // ProFTPD: "before 1.3.10", and corrected in 1.3.9b.
    let raw = json!({
        "id": "CVE-2026-53994",
        "affected": [{
            "ranges": [{ "type": "GIT", "repo": "https://github.com/a/b",
                "database_specific": { "extracted_events": [{ "source": "CPE_RANGE",
                    "range": [{ "introduced": "0" }, { "fixed": "1.3.9b" }] }] } }],
            "database_specific": { "unresolved_ranges": [{ "source": "AFFECTED_FIELD",
                "extracted_events": [{ "fixed": "1.3.10" }] }] },
        }],
    });
    let entry = read(&raw, &project("https://github.com/a/b")).unwrap();
    for (version, expected) in [("1.3.9a", IN), ("1.3.9b", OUT), ("1.3.9g", OUT)] {
        assert_eq!(verdict(&entry, version), expected, "{version}");
    }
}

#[test]
fn an_identifier_needs_no_digit() {
    let openclaw = Project::new("npm", "openclaw");
    let entry = bounded("GHSA-hwpq-rrpf-pgcq", &openclaw);
    assert_eq!(verdict(&entry, "2026.2.24"), IN);
    assert_eq!(verdict(&entry, "2026.2.25"), OUT);
}

#[test]
fn capitals_do_not_make_another_crate() {
    let entry = bounded("GHSA-c25x-cm9x-qqgx", &Project::new("crates.io", "deno"));
    assert_eq!(verdict(&entry, "1.32.0"), IN);
    let python = Project::new("PyPI", "zope.interface");
    assert!(python.is("PyPI", "Zope_Interface") && !python.is("npm", "zope.interface"));
    assert!(!Project::new("npm", "a-b").is("npm", "A_b"));
}

#[test]
fn a_range_nobody_ended_is_ended_by_what_is_known() {
    let raw = |known: Value| {
        json!({ "id": "GHSA-a", "affected": [{
            "package": { "ecosystem": "npm", "name": "tool" },
            "ranges": [{ "type": "SEMVER", "events": [{ "introduced": "0" }] }],
            "database_specific": known }] })
    };
    let npm = Project::new("npm", "tool");
    let entry = |known| read(&raw(known), &npm).unwrap();
    let ended = entry(json!({ "last_known_affected_version_range": "<= 1.2.3" }));
    assert_eq!(verdict(&ended, "1.2.3"), IN);
    assert_eq!(verdict(&ended, "1.2.4"), OUT);
    assert_eq!(verdict(&entry(Value::Null), "9.0"), IN);
}

#[test]
fn what_was_not_compared_is_counted() {
    let gnutls = project("https://gitlab.com/gnutls/gnutls");
    let mut both = known(&gnutls, entries(BOUNDS, &gnutls));
    let checked = check(installed(&gnutls, "3.8.9", None), &both);
    assert_eq!(checked.status, VulnerabilityStatus::NotChecked);
    assert_eq!((checked.known, checked.not_compared), (2, 2));
    let answer = both.get_mut(&gnutls).unwrap();
    answer.entries.push(entry("CVE-1", &[]));
    let checked = check(installed(&gnutls, "3.8.9", None), &both);
    assert_eq!(checked.status, VulnerabilityStatus::CheckedInPart);
    // Those that could not be read count too, alone or not.
    let answer = both.get_mut(&gnutls).unwrap();
    answer.entries.clear();
    answer.unreadable = 3;
    let checked = check(installed(&gnutls, "3.8.9", None), &both);
    assert_eq!(checked.reason, Some(NotChecked::Unreadable));
    both.get_mut(&gnutls)
        .unwrap()
        .entries
        .push(entry("CVE-1", &[]));
    let checked = check(installed(&gnutls, "3.8.9", None), &both);
    assert_eq!(checked.status, VulnerabilityStatus::CheckedInPart);
}

#[test]
fn many_ranges_take_no_time() {
    let bound = |n: usize| json!({ "source": "CPE_STRING", "range": [{ "introduced": format!("1.{n}") }, { "last_affected": format!("1.{n}") }] });
    let entry = ranged((0..60_000).map(bound).collect());
    assert!(entry.spans.len() < 6000);
    // What was left out is not said to be clear.
    assert_eq!(verdict(&entry, "9.0"), UNKNOWN);
}

#[test]
fn what_others_wrote_cannot_act_on_the_terminal() {
    assert_eq!(
        printable("a\u{1b}[31mred\r\n\tb\u{202e}c\u{9b}2J", 100),
        "a [31mred b c 2J"
    );
    assert_eq!(printable(&"é".repeat(500), 10).chars().count(), 10);
    // All that turns the text around, and what is not seen.
    let turns = "\u{61c}\u{200e}\u{200f}\u{202a}\u{202b}\u{202c}\u{202d}\u{202e}\u{2066}\u{2067}\u{2068}\u{2069}";
    let unseen = "\u{ad}\u{115f}\u{1160}\u{180e}\u{200b}\u{2060}\u{3164}\u{feff}\u{fff9}\u{fffb}\u{e0001}\u{e007f}";
    for c in turns.chars().chain(unseen.chars()) {
        assert_eq!(printable(&format!("a{c}b"), 100), "a b", "{:x}", c as u32);
    }
    assert_eq!(plain("1.0\u{1b}[2J", ""), None);
    let raw = |id: &str| {
        json!({ "id": id, "summary": "x\u{7}y", "aliases": ["CVE-2026-2", "\u{1b}]0;1"],
            "severity": [{ "type": "CVSS_V3", "score": "\u{1b}1" }],
            "affected": [{ "package": { "ecosystem": "crates.io", "name": "ripgrep" },
                           "versions": ["1.0"] }] })
    };
    let ripgrep = projects("ripgrep", &[]).remove(0);
    let entry = read(&raw("CVE-2026-1"), &ripgrep).unwrap();
    assert_eq!(entry.summary, "x y");
    assert_eq!(entry.aliases, ["CVE-2026-2"]);
    assert_eq!((entry.severity, entry.vectors[0].as_str()), (None, "1"));
    for id in ["", "CVE-\u{1b}1", "V8-FRESHNESS", &"1".repeat(200)] {
        assert!(read(&raw(id), &ripgrep).is_none(), "{id:?}");
    }
    let mut withdrawn = raw("CVE-2026-1");
    withdrawn["withdrawn"] = "2026-01-01T00:00:00Z".into();
    assert!(read(&withdrawn, &ripgrep).is_none());
}

#[test]
fn a_package_nobody_asked_for_says_why_it_is_there() {
    let mut needs = Needs::default();
    let named = |names: &[&str]| names.iter().map(|n| (*n).to_owned()).collect::<Vec<_>>();
    needs.add("git", true, named(&["curl", "pcre2"]));
    needs.add("curl", false, named(&["openssl"]));
    needs.add("openssl", false, named(&["curl"]));
    needs.add("lost", false, named(&[]));
    assert_eq!(needs.because("openssl"), ["git", "curl", "openssl"]);
    assert!(needs.because("git").is_empty());
    assert!(needs.because("lost").is_empty());
    let all: Vec<String> = needs.closure(named(&["curl"])).into_iter().collect();
    assert_eq!(all, ["curl", "openssl"]);
}
