//! What is said of versions, from answers OSV gave (recorded in December 2026, without
//! their links).

use super::entry::{Entry, Raw, Verdict, plain, printable};
use super::project::{Project, projects};
use super::*;
use serde::Deserialize;
use serde_json::{Value, json};

const XZ: &str = include_str!("fixtures/xz.json");
const JQ: &str = include_str!("fixtures/jq.json");
const RIPGREP: &str = include_str!("fixtures/ripgrep.json");
const CURL: &str = include_str!("fixtures/curl.json");
const LLAMA: &str = include_str!("fixtures/llama.json");

fn project(address: &str) -> Project {
    projects("", &[address]).remove(0)
}

fn read(raw: &Value, project: &Project) -> Option<Entry> {
    Entry::read(&Raw::deserialize(raw).unwrap(), project)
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
    // A name of the first kind only joins what the others were already joined by.
    let entry = |id: &str, aliases: &[&str]| Entry {
        id: id.to_owned(),
        aliases: aliases.iter().map(|a| (*a).to_owned()).collect(),
        summary: String::new(),
        severity: None,
        vectors: Vec::new(),
        spans: Vec::new(),
        versions: Vec::new(),
    };
    let (a, b, c) = (
        entry("A-1", &[]),
        entry("B-1", &[]),
        entry("C-1", &["A-1", "B-1"]),
    );
    let d = entry("D-1", &["B-1"]);
    assert_eq!(same(&[&a, &b, &c, &d]).len(), 1);
    assert_eq!(same(&[&a, &b]).len(), 2);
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
    // Commits, wildcards, links and the versions of a system are not its versions.
    for ranges in [
        json!([range("0", "last_affected", "88f01a7")]),
        json!([range("2.0", "fixed", "6.*")]),
        json!([{ "source": "REFERENCES_TAG", "range": [{ "fixed": "9.0" }] }]),
        json!([{ "source": "CPE_STRING", "cpe": "cpe:2.3:o:debian:debian_linux:8.0:*",
                 "range": [{ "introduced": "0" }, { "last_affected": "8.0" }] }]),
        json!([{ "source": "DESCRIPTION", "range": [{ "introduced": "1.0" }] }]),
        json!("nonsense"),
    ] {
        assert_eq!(
            verdict(&ranged(ranges.clone()), "3.0"),
            Verdict::Unknown,
            "{ranges}"
        );
    }
}

#[test]
fn what_others_wrote_cannot_act_on_the_terminal() {
    assert_eq!(
        printable("a\u{1b}[31mred\r\n\tb\u{202e}c\u{9b}2J", 100),
        "a [31mred b c 2J"
    );
    assert_eq!(printable(&"é".repeat(500), 10).chars().count(), 10);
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
