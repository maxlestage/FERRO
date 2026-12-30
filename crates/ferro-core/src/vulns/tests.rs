//! What is said of versions, from answers OSV gave (recorded in December 2026, without
//! their links, but for those to the advisories of the projects).

use super::bounds::{Nothing, Range, Said, Stop, names, plain};
use super::entry::{Entry, Raw, Reading};
use super::judge::{
    Because, Branches, Case, End, Judgement, Of, Start, Statement, Unknown, Verdict, Voice, Word,
};
use super::project::{Project, modules, projects};
use super::*;
use ferro_security::printable;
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
    let found: Vec<(&str, Verdict)> = expected
        .iter()
        .map(|(version, _)| (*version, judge(&[&entry], version).verdict))
        .collect();
    assert_eq!(found, expected, "{id}");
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
    let mut subject = Subject::new("tool", version, Owner::Homebrew, false);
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
    assert_eq!(decoder.corrected_by_upgrade, Some(true));
    // The version available is not enough.
    let checked = check(installed(&xz, "5.6.1", Some("5.8.0")), &known);
    assert_eq!(checked.vulnerabilities[0].corrected_by_upgrade, None);
    assert_eq!(checked.vulnerabilities[1].corrected_by_upgrade, Some(false));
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
        statements: Vec::new(),
        gaps: Vec::new(),
        foreign: Vec::new(),
        commits: false,
        named: String::new(),
        vague: false,
        notice: None,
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
    // The project has published nothing about it: the others do not clear 15.1.
    let now = check(installed(&crates, "15.1.0", None), &known);
    assert_eq!(now.status, VulnerabilityStatus::NotChecked);
    assert_eq!(now.reason, Some(NotChecked::NoVersions));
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
        assert!(checked.vulnerabilities.is_empty());
        assert_eq!(checked.patched, ["CVE-2025-31115"]);
        // An older revision has not that patch: the upgrade (`5.4.0_1`) brings it.
        let checked = patched(id, Some("5.4.0"));
        assert_eq!(checked.vulnerabilities[0].corrected_by_upgrade, Some(true));
    }
    assert_eq!(patched("CVE-2000-1", None).vulnerabilities.len(), 1);
}

/// Where `github.com/a/tool` publishes its advisories.
const PUBLISHED: &str = "https://github.com/a/tool/security/advisories/GHSA-aaaa-aaaa-aaaa";

/// An entry about `github.com/a/tool` with this given apart, not tied to its tags. The
/// project published it, as those of [`ranged`].
fn untied(range: Value) -> Entry {
    let raw = json!({
        "id": "CVE-2026-1",
        "affected": [{ "ranges": [{ "type": "GIT", "repo": "https://github.com/a/tool" }],
                       "versions": ["0.1"] }],
        "references": [{ "url": PUBLISHED }],
        "database_specific": { "cna_assigner": "GitHub_M",
                               "unresolved_ranges": [{ "extracted_events": [range] }] },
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
        "references": [{ "url": PUBLISHED }],
        "database_specific": { "cna_assigner": "GitHub_M" },
    });
    read(&raw, &project("https://github.com/a/tool")).unwrap()
}

/// What entries about one vulnerability, and no other, say of a version.
fn judge(entries: &[&Entry], version: &str) -> Judgement {
    Case::new(entries.to_vec(), Branches::of(entries)).judge(version)
}

fn verdict(entry: &Entry, version: &str) -> Verdict {
    judge(&[entry], version).verdict
}

#[test]
fn ranges_are_read_with_care() {
    let range = |from: &str, kind: &str, to: &str| json!({ "source": "AFFECTED_FIELD", "range": [{ "introduced": from }, { kind: to }] });
    // Tags as projects write them.
    let tags = ranged(json!([range("tool-1_2_0", "fixed", "v1.3.0")]));
    for (version, expected) in [
        ("1.1.9", Verdict::Unknown),
        ("1.2", Verdict::Affected),
        ("1.3.0-rc1", Verdict::Affected),
        ("1.3", Verdict::Clear),
    ] {
        assert_eq!(verdict(&tags, version), expected, "{version}");
    }
    // A letter counts.
    let letters = ranged(json!([range("1.1.1", "last_affected", "1.1.1k")]));
    assert_eq!(verdict(&letters, "1.1.1k"), Verdict::Affected);
    assert_eq!(verdict(&letters, "1.1.1w"), Verdict::Unknown);
    // Two ends, and no start: the second may be said of 9.0 too. It accuses the versions
    // that come before the end of their own branch, and lets none be clear.
    let branches = ranged(json!([
        range("0", "fixed", "9.0.72"),
        range("0", "fixed", "10.1.6"),
    ]));
    assert_eq!(verdict(&branches, "9.0.71"), Verdict::Affected);
    assert_eq!(verdict(&branches, "9.0.125"), Verdict::Unknown);
    // Whether 9.1 is a branch of its own is not said.
    assert_eq!(verdict(&branches, "9.1.0"), Verdict::Unknown);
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
    assert_eq!(verdict(&wildcard, "7.0"), Verdict::Unknown);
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
        assert_eq!(verdict, Verdict::Unknown, "{ranges}");
    }
}

fn not(why: Unknown) -> Because {
    Because::Not(why)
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
    // Red Hat says "before 3.43.2", and the NIST that it starts at 3.43.0. Neither is the
    // project.
    let sqlite = "https://github.com/sqlite/sqlite";
    let versions = [("3.40.0", UNKNOWN), ("3.43.1", IN), ("3.43.2", UNKNOWN)];
    says("CVE-2024-0232", sqlite, &versions);
    // "EIA-608 with a size of 3" is no version.
    let gstreamer = "https://gitlab.freedesktop.org/gstreamer/gstreamer";
    let versions = [("1.24.9", IN), ("1.28.5", UNKNOWN)];
    says("CVE-2024-47539", gstreamer, &versions);
    // The versions of NGINX Plus (`R36 P2`) are not those of nginx; and "all since
    // 0.6.18" is of something the entry does not name.
    says(
        "CVE-2026-123634",
        "https://github.com/nginx/nginx",
        &[
            ("1.29.0", IN),
            ("1.30.6", IN),
            ("1.30.7", UNKNOWN),
            ("1.31.11", UNKNOWN),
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
        assert_eq!(verdict(&story, "2.0"), UNKNOWN);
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
        ("8.0.46", UNKNOWN),
        ("8.4.2", IN),
        ("8.4.3", UNKNOWN),
    ] {
        assert_eq!(verdict(&branches, version), expected, "{version}");
    }
}

#[test]
fn a_version_is_not_before_a_day() {
    let days = ranged(json!([{ "source": "AFFECTED_FIELD", "range": [{ "fixed": "2026.4.30" }] }]));
    for (version, expected) in [("0.22.4", UNKNOWN), ("2026.4.1", IN), ("2026.5.1", OUT)] {
        assert_eq!(verdict(&days, version), expected, "{version}");
    }
    let before = ranged(json!([{ "source": "CPE_RANGE", "range": [{ "fixed": "1.5" }] }]));
    assert_eq!(verdict(&before, "2026.5.1"), UNKNOWN);
}

#[test]
fn an_older_line_is_not_the_main_one() {
    let magick = "https://github.com/ImageMagick/ImageMagick6";
    // "Before 7.1.1-6" is not said of 6.9; "before 6.9.12-84" is.
    says(
        "CVE-2023-1906",
        magick,
        &[("6.9.12-83", IN), ("6.9.12-84", UNKNOWN)],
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
        (cpe("a:someone:program"), ours, UNKNOWN),
        (cpe("o:debian:debian_linux"), ours, UNKNOWN),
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
        &[("9.8p1", IN), ("9.9p2", UNKNOWN), ("6.7p1", UNKNOWN)],
    );
    says(
        "CVE-2025-32728",
        openssh,
        &[("9.9p1", IN), ("10.0p1", UNKNOWN)],
    );
    says(
        "CVE-2023-51767",
        openssh,
        &[("9.8p1", UNKNOWN), ("10.0p2", UNKNOWN), ("10.1p1", UNKNOWN)],
    );
    // For others, a patch after the last version concerned may correct it, or not.
    let last = ranged(json!([{ "source": "CPE_RANGE", "range": [{ "last_affected": "1.2" }] }]));
    for (version, expected) in [
        ("1.2", IN),
        ("1.2p1", UNKNOWN),
        ("1.2-3", UNKNOWN),
        ("1.2.1", UNKNOWN),
        ("1.20", UNKNOWN),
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
        // Two ends: of the same versions, or of two branches?
        "<= 1.3.2, < 1.3.3",
        "<= 3.0.0, < 3.4.5",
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
        &[("7.1.0-19", IN), ("7.1.1-6", UNKNOWN)],
    );
}

#[test]
fn a_bound_of_zero_gives_no_version() {
    let gnutls = "https://gitlab.com/gnutls/gnutls";
    for id in ["CVE-2025-14831", "CVE-2026-42015"] {
        says(id, gnutls, &[("3.8.9", UNKNOWN), ("3.9.0", UNKNOWN)]);
    }
    let glibc = "https://sourceware.org/git/glibc";
    // "2.1 or later" is the word of the project; but 2.1 is the first of 2.1.1, 2.1.2...
    says("CVE-2026-121757", glibc, &[("2.41", IN), ("2.0", UNKNOWN)]);
}

#[test]
fn an_entry_filed_under_a_copy_of_the_repository_counts() {
    let gstreamer = "https://gitlab.freedesktop.org/gstreamer/gstreamer.git";
    says(
        "CVE-2026-73434",
        gstreamer,
        &[("1.28.5", IN), ("1.28.6", UNKNOWN)],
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
        &[("0.3.1", IN), ("0.2.9", IN), ("0.3.2", UNKNOWN)],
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
        ("2", UNKNOWN),
    ] {
        assert_eq!(verdict(&entry, version), expected, "{version}");
    }
}

#[test]
fn a_list_of_several_repositories_is_not_of_each() {
    let of = |events: Value| {
        let ours = json!({ "type": "GIT", "repo": "https://github.com/a/tool",
            "database_specific": { "extracted_events": [{ "source": "AFFECTED_FIELD", "range": events }] } });
        let raw = json!({
            "id": "CVE-2026-1",
            "affected": [{ "ranges": [ours, { "type": "GIT", "repo": "https://github.com/a/b" }],
                           "versions": ["v1.22.0", "tool-1.4"] }],
            "references": [{ "url": PUBLISHED }],
            "database_specific": { "cna_assigner": "GitHub_M" },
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
        { "source": "AFFECTED_FIELD", "range": [{ "introduced": "0" }, { "fixed": "1.3" }] },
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
        "references": [{ "url": PUBLISHED }],
        "database_specific": { "cna_assigner": "GitHub_M" },
    });
    let both = read(&raw, &project("https://github.com/a/tool")).unwrap();
    // The version is said too: the commit is the same correction.
    assert_eq!(verdict(&both, "2.0"), OUT);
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
    for (version, expected) in [("2.3.3", IN), ("2.3.5", UNKNOWN), ("2.3.6", UNKNOWN)] {
        assert_eq!(verdict(&entry, version), expected, "{version}");
    }
}

#[test]
fn a_letter_is_a_correction_of_its_branch() {
    // ProFTPD: "before 1.3.10" by an advisory, and corrected in 1.3.9b by the NIST, whose
    // word does not clear, nor silence the other.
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
    for (version, expected) in [
        ("1.3.9a", IN),
        ("1.3.9b", UNKNOWN),
        ("1.3.9g", UNKNOWN),
        ("1.3.10", UNKNOWN),
    ] {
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
    assert_eq!(
        judge(&[&ended], "1.2.4").because,
        not(Unknown::NoCorrection)
    );
    assert_eq!(verdict(&entry(Value::Null), "9.0"), IN);
}

#[test]
fn what_was_not_compared_is_counted() {
    let gnutls = project("https://gitlab.com/gnutls/gnutls");
    let mut both = known(&gnutls, entries(BOUNDS, &gnutls));
    let checked = check(installed(&gnutls, "3.8.9", None), &both);
    assert_eq!(checked.status, VulnerabilityStatus::NotChecked);
    assert_eq!((checked.known, checked.not_compared), (2, 2));
    let corrected = json!([{ "source": "AFFECTED_FIELD", "range": [{ "fixed": "3.0" }] }]);
    let corrected = Entry {
        id: "CVE-1".to_owned(),
        ..ranged(corrected)
    };
    let answer = both.get_mut(&gnutls).unwrap();
    answer.entries.push(corrected.clone());
    let checked = check(installed(&gnutls, "3.8.9", None), &both);
    assert_eq!(checked.status, VulnerabilityStatus::CheckedInPart);
    // Those that could not be read count too, alone or not.
    let answer = both.get_mut(&gnutls).unwrap();
    answer.entries.clear();
    answer.unreadable = 3;
    let checked = check(installed(&gnutls, "3.8.9", None), &both);
    assert_eq!(checked.reason, Some(NotChecked::Unreadable));
    both.get_mut(&gnutls).unwrap().entries.push(corrected);
    let checked = check(installed(&gnutls, "3.8.9", None), &both);
    assert_eq!(checked.status, VulnerabilityStatus::CheckedInPart);
}

#[test]
fn many_ranges_take_no_time() {
    let bound = |n: usize| json!({ "source": "CPE_STRING", "range": [{ "introduced": format!("1.{n}") }, { "last_affected": format!("1.{n}") }] });
    let entry = ranged((0..60_000).map(bound).collect());
    assert!(entry.statements.len() < 6000);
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

/// Entries that were judged wrongly once, for the reason the test that reads them says;
/// most of their lists of versions are left out.
const JUDGED: &str = include_str!("fixtures/judged.json");

/// What the entries of [`JUDGED`] with one of these names say of each version, together,
/// about the projects of a package.
fn judged(ids: &[&str], name: &str, address: &str, expected: &[(&str, Because)]) {
    let projects = projects(name, &[address]);
    let asked = modules(name, &[address]).into_iter().chain(projects);
    let all: Vec<Entry> = asked.flat_map(|p| entries(JUDGED, &p)).collect();
    let all: Vec<&Entry> = all.iter().collect();
    let of_these = |entry: &&Entry| ids.contains(&entry.id.as_str());
    let these: Vec<&Entry> = all.iter().copied().filter(of_these).collect();
    assert!(!these.is_empty(), "{ids:?} of {name}");
    let case = Case::new(these.clone(), Branches::of(&all));
    let found: Vec<(&str, Because)> = expected
        .iter()
        // Whose word it is matters less than the range.
        .map(|(version, _)| match case.judge(version).because {
            Because::Within(statement) => (*version, within(statement.until)),
            because => (*version, because),
        })
        .collect();
    assert_eq!(found, expected, "{ids:?} of {name}");
}

fn within(until: End) -> Because {
    Because::Within(Statement {
        from: Start::Unsaid,
        until,
        voice: Voice::Text,
        of: Of::Project,
        line: None,
    })
}

fn before(version: &str) -> Because {
    within(End::Fixed(version.to_owned()))
}

fn up_to(version: &str) -> Because {
    within(End::Last(version.to_owned()))
}

fn corrected(version: &str) -> Because {
    Because::CorrectedIn(version.to_owned())
}

#[test]
fn a_version_that_is_not_listed_is_not_clear_when_only_commits_are_given() {
    // The tags of a branch do not have the commit that corrects the main one.
    judged(
        &["CVE-2026-75146"],
        "ffmpeg",
        "https://github.com/FFmpeg/FFmpeg",
        &[("8.1.2", not(Unknown::CommitsOnly))],
    );
    judged(
        &["CVE-2026-92925"],
        "redis",
        "https://github.com/redis/redis",
        &[("8.8.1", not(Unknown::CommitsOnly))],
    );
}

#[test]
fn the_versions_of_a_system_neither_clear_nor_accuse() {
    // Red Hat 7 and OpenShift 4 are no versions of binutils.
    let binutils = "https://sourceware.org/git/binutils-gdb.git";
    judged(
        &["CVE-2026-4647"],
        "binutils",
        binutils,
        &[
            ("2.46.1", not(Unknown::CommitsOnly)),
            ("7.0", not(Unknown::CommitsOnly)),
        ],
    );
    // Nor is FreeBSD 8.3 one of PHP, where "7.x before 7.0.8" has it.
    judged(
        &["CVE-2016-5766"],
        "php",
        "https://github.com/php/php-src",
        &[
            ("7.0.7", not(Unknown::CommitsOnly)),
            ("8.3.0", not(Unknown::CommitsOnly)),
            ("8.4", not(Unknown::CommitsOnly)),
        ],
    );
}

#[test]
fn no_range_erases_another() {
    // The NIST starts at 2.10.2 what the project says of all.
    judged(
        &["CVE-2026-27587"],
        "caddy",
        "https://github.com/caddyserver/caddy",
        &[
            ("2.9.1", before("2.11.1")),
            ("2.10.0", before("2.11.1")),
            ("2.11.1", corrected("2.11.1")),
        ],
    );
    // Two bounds of one sentence: "<= 3.0.0, < 3.4.5".
    judged(
        &["CVE-2025-54386"],
        "traefik",
        "https://github.com/traefik/traefik",
        &[("3.0.4", not(Unknown::NotRead))],
    );
}

#[test]
fn a_range_that_ends_before_it_starts_says_nothing() {
    // "serve s3 before 1.74.4" was read "from 3".
    judged(
        &["CVE-2026-79781"],
        "rclone",
        "https://github.com/rclone/rclone",
        &[
            ("1.73.5", before("1.74.4")),
            ("1.74.4", not(Unknown::NotConfirmed)),
        ],
    );
    judged(
        &["CVE-2026-154428"],
        "libgit2",
        "https://github.com/libgit2/libgit2",
        &[("1.8.7", before("1.8.8"))],
    );
}

#[test]
fn of_two_corrections_of_a_branch_the_last_one_counts() {
    judged(
        &["CVE-2025-1861", "BIT-php-2025-1861"],
        "php",
        "https://github.com/php/php-src",
        &[
            ("8.1.31", before("8.1.32")),
            ("8.1.32", not(Unknown::NotConfirmed)),
        ],
    );
}

#[test]
fn a_correction_is_named_only_when_it_is_judged_clear() {
    // 3.4.4 is in the entry, and does not correct all of it.
    let haproxy = project("https://github.com/haproxy/haproxy");
    let all = entries(JUDGED, &haproxy);
    let case = Case::new(all.iter().collect(), Branches::of(&Vec::from_iter(&all)));
    // Nor 3.4.10, which somebody else than the project gives: it is told apart.
    let (proved, said) = case.fixed("3.4.3");
    assert_eq!((proved, said.join(" ")), (None, "3.4.10 3.5.1".to_owned()));
    assert_eq!(case.judge("3.4.10").verdict, UNKNOWN);
    assert_eq!(case.judge("3.4.4").verdict, IN);
}

#[test]
fn the_versions_of_a_distribution_are_not_compared() {
    // "Before 2.12.7+dfsg+really2.9.14-0.4ubuntu0.3" is of a package of Ubuntu.
    judged(
        &["CVE-2025-9714"],
        "libxml2",
        "https://gitlab.gnome.org/GNOME/libxml2",
        &[
            ("2.9.14", before("2.10.0")),
            ("2.12.7", not(Unknown::NotConfirmed)),
        ],
    );
}

#[test]
fn a_correction_of_another_branch_corrects_nothing() {
    // PostgreSQL 16 was corrected in 16.2, which this entry leaves out.
    judged(
        &["BIT-postgresql-2024-0985"],
        "postgresql",
        "https://github.com/postgres/postgres",
        &[
            ("16.1", not(Unknown::OtherBranches)),
            ("15.5", before("15.6.0")),
            ("15.6", not(Unknown::NotConfirmed)),
        ],
    );
    // The NIST wrote 4.2.1 for what is corrected in 4.22 and 4.23: the other entries
    // tell that 4.2 is a branch.
    judged(
        &["CVE-2026-4480"],
        "samba",
        "https://github.com/samba-team/samba",
        &[
            ("4.15.0", not(Unknown::OtherBranches)),
            ("4.2.0", before("4.2.1")),
        ],
    );
}

#[test]
fn the_first_version_of_a_branch_is_not_a_correction_of_the_one_before() {
    // Django corrected it in 6.0.9 and 6.1.2, and its entry forgets the second: 6.1 is
    // the first version of 6.1, not a version of 6 that comes after 6.0.9. Another entry,
    // which corrects 6.0 and 6.1, tells that its branches have two numbers.
    judged(
        &["CVE-2026-15830"],
        "django",
        "https://github.com/django/django",
        &[
            ("6.0.8", before("6.0.9")),
            ("6.0.9", corrected("6.0.9")),
            ("6.1", not(Unknown::OtherBranches)),
            ("6.1.1", not(Unknown::OtherBranches)),
        ],
    );
    // Where the second number is the one of the correction, it stays so, with the zero
    // Bitnami adds to it.
    let ends = |ends: [&str; 2]| {
        let range = |end| json!({ "source": "AFFECTED_FIELD", "range": [{ "fixed": end }] });
        ranged(ends.map(range).to_vec().into())
    };
    for (entry, version) in [
        (ends(["16.2", "15.6"]), "16.3"),
        (ends(["16.2.0", "15.6.0"]), "16.3"),
        (ends(["1.1.1k", "1.1.0l"]), "1.1.1w"),
    ] {
        assert_eq!(verdict(&entry, version), OUT, "{version}: {entry:?}");
    }
    // A project may have branches of three numbers, and later of two.
    let both = [
        ends(["1.0.2u", "1.1.1k"]),
        ends(["1.1.0l", "1.1.1k"]),
        ends(["3.0.7", "3.5.9"]),
    ];
    let all = Vec::from_iter(&both);
    let case = Case::new(vec![&both[2]], Branches::of(&all));
    assert_eq!(case.judge("3.5.10").verdict, OUT);
    assert_eq!(case.judge("3.6").verdict, UNKNOWN);
    // Corrected in the first version of a branch, 6.0: of 6.1, nothing is said.
    let both = [ends(["5.2.9", "6.0"]), ends(["6.0.9", "6.1.2"])];
    let all = Vec::from_iter(&both);
    let case = Case::new(vec![&both[0]], Branches::of(&all));
    assert_eq!(case.judge("6.0").verdict, OUT);
    assert_eq!(case.judge("6.1").verdict, UNKNOWN);
}

#[test]
fn the_last_version_known_to_have_it_does_not_correct_it() {
    // "8.0.35 and prior and 8.2.0 and prior": the second is not said of 8.0.
    judged(
        &["CVE-2024-20960"],
        "mysql",
        "https://github.com/mysql/mysql-server",
        &[
            ("8.0.35", up_to("8.0.35")),
            ("8.0.46", not(Unknown::NoCorrection)),
            ("8.2.0", up_to("8.2.0")),
        ],
    );
    // "8.4.3 and prior" does not say since when; the NIST does.
    judged(
        &["CVE-2025-21499"],
        "mysql",
        "https://github.com/mysql/mysql-server",
        &[
            ("8.0.46", not(Unknown::Disagreement)),
            ("8.4.3", up_to("8.4.3")),
        ],
    );
}

#[test]
fn what_is_filed_under_a_project_may_be_of_another() {
    // A tool of F5 for Kubernetes; and a recorder named Crystal.
    judged(
        &["CVE-2026-22549"],
        "kubernetes-cli",
        "https://github.com/kubernetes/kubernetes",
        &[("1.38.0", not(Unknown::NotRead))],
    );
    judged(
        &["CVE-2016-5675"],
        "crystal",
        "https://github.com/crystal-lang/crystal",
        &[("1.22.3", not(Unknown::OtherNumbers))],
    );
}

#[test]
fn a_module_of_go_speaks_of_its_own_line() {
    // `/v4` says "all versions" of what 0.6.1 corrected, and nobody read it.
    judged(
        &["GO-2023-1962", "GHSA-wp7w-vx86-vj9h"],
        "podman",
        "https://github.com/containers/podman",
        &[
            ("4.4.0", not(Unknown::NoCorrection)),
            ("0.6.0", before("0.6.1")),
            ("0.6.1", not(Unknown::NotConfirmed)),
        ],
    );
    judged(
        &["GHSA-6rw3-3whw-jvjj"],
        "git-lfs",
        "https://github.com/git-lfs/git-lfs",
        // The module without a number starts at 2.12.1, and does not say where it ends.
        &[
            ("3.1.2", before("3.1.3")),
            ("3.8.1", not(Unknown::NoCorrection)),
        ],
    );
}

#[test]
fn whether_an_upgrade_corrects_it_may_not_be_known() {
    let gnutls = project("https://gitlab.com/gnutls/gnutls");
    let known = known(&gnutls, entries(JUDGED, &gnutls));
    let checked = check(installed(&gnutls, "3.6.0", Some("3.8.14")), &known);
    let [found] = checked.vulnerabilities.as_slice() else {
        panic!("{checked:?}");
    };
    // It is never "still has it" for want of an answer.
    assert_ne!(found.corrected_by_upgrade, Some(false), "{found:?}");
}

#[test]
fn clear_needs_a_proof_and_every_statement() {
    let range = |source: &str, range: Value| json!({ "source": source, "range": range });
    let fixed = |source: &str, from: &str, to: &str| {
        range(source, json!([{ "introduced": from }, { "fixed": to }]))
    };
    // Nothing is stated: nothing is known, of any version.
    let nothing = entry("CVE-1", &[]);
    let nothing = Entry {
        versions: String::new(),
        ..nothing
    };
    assert_eq!(
        judge(&[&nothing], "9.0").because,
        not(Unknown::NothingStated)
    );
    assert_eq!(
        judge(&[&entry("CVE-1", &[])], "9.0").because,
        not(Unknown::ListOnly)
    );
    // A start is a proof by the word of the project only.
    let since = ranged(json!([fixed("AFFECTED_FIELD", "2.0", "2.5")]));
    assert_eq!(
        judge(&[&since], "1.9").because,
        not(Unknown::StartNotConfirmed)
    );
    // One part that is not read is enough to say nothing.
    let own = fixed("AFFECTED_FIELD", "0", "1.5");
    assert_eq!(
        judge(&[&ranged(json!([own]))], "2.0").because,
        corrected("1.5")
    );
    let unread = range("AFFECTED_FIELD", json!([{ "fixed": "see the notes" }]));
    let both = ranged(json!([own, unread]));
    assert_eq!(judge(&[&both], "2.0").because, not(Unknown::NotRead));
    assert_eq!(verdict(&both, "1.0"), IN);
    // The NIST alone clears nothing.
    let nist = ranged(json!([fixed("CPE_RANGE", "0", "1.5")]));
    assert_eq!(judge(&[&nist], "2.0").because, not(Unknown::NotConfirmed));
    // The project that accuses wins; the NIST alone does not, against the project.
    let advisory = |to| fixed("AFFECTED_FIELD", "0", to);
    let accused = ranged(json!([advisory("2.5"), fixed("CPE_RANGE", "0", "1.5")]));
    assert_eq!(verdict(&accused, "2.0"), IN);
    let doubted = ranged(json!([advisory("1.5"), fixed("CPE_RANGE", "0", "2.5")]));
    assert_eq!(
        judge(&[&doubted], "2.0").because,
        not(Unknown::Disagreement)
    );
}

#[test]
fn a_hostile_entry_takes_neither_memory_nor_time() {
    // Two million names, of which fifty are kept, and counted.
    let names = vec!["GHSA-aaaa"; 200_000];
    let mut raw = json!({ "id": "CVE-2026-1", "aliases": names,
        "affected": [{ "ranges": [{ "type": "GIT", "repo": "https://github.com/a/tool" }] }] });
    let tool = project("https://github.com/a/tool");
    let entry = read(&raw, &tool).unwrap();
    assert_eq!(entry.aliases.len(), 50);
    assert!(
        entry.aliases.capacity() < 200,
        "{}",
        entry.aliases.capacity()
    );
    let bare = Entry {
        aliases: Vec::new(),
        ..entry.clone()
    };
    assert!(entry.weight() >= bare.weight() + 50 * "GHSA-aaaa".len());

    // As many ranges as an answer can hold, in the place where they are not limited by
    // the service: those above the limit are said not to be read.
    let range = |from: usize, n: usize, end: &str| json!({ "source": "AFFECTED_FIELD", "range": [{ "introduced": format!("{from}.{n}") }, { "fixed": end }] });
    let known: Vec<Value> = (0..5000).map(|n| range(6, n, "9.9")).collect();
    let left: Vec<Value> = (0..30_000).map(|n| range(1, n, "9.9")).collect();
    raw["affected"][0]["ranges"][0]["database_specific"] = json!({ "extracted_events": known });
    raw["database_specific"] = json!({ "unresolved_ranges": [{ "extracted_events": left }] });
    let start = std::time::Instant::now();
    let entry = read(&raw, &tool).unwrap();
    assert!(entry.statements.len() <= 5000);
    assert_eq!(judge(&[&entry], "9.9").because, not(Unknown::NotRead));
    let case = Case::new(vec![&entry], Branches::of(&[&entry]));
    assert_eq!(case.judge("7.0").verdict, IN);
    assert_eq!(case.fixed("7.0").0, None);
    // It takes a second without optimization; comparing each with each took minutes.
    assert!(start.elapsed().as_secs() < 30, "{:?}", start.elapsed());
}

const NGINX: &str = "https://github.com/nginx/nginx";
const OTP: &str = "https://github.com/erlang/otp";

#[test]
fn the_first_branch_that_is_supported_is_not_where_it_started() {
    // "Earlier, unsupported Django series were not evaluated and may also be affected."
    let ids = ["CVE-2026-111211", "CVE-2026-87975", "CVE-2026-15830"];
    let django = project("https://github.com/django/django");
    let all = entries(JUDGED, &django);
    assert_eq!(all.len(), ids.len());
    let found = all.iter().find(|entry| entry.id == ids[0]).unwrap();
    assert!(found.vague);
    let start = found.statements.iter().find_map(Statement::start).unwrap();
    assert_eq!(start, "5.2");
    let start = not(Unknown::StartNotConfirmed);
    judged(
        &ids[..1],
        "django",
        "https://github.com/django/django",
        &[
            ("4.2.18", start.clone()),
            ("5.0.14", start.clone()),
            ("5.1.8", start),
        ],
    );
    // The number is enough: 5.2 is the first of a branch, whatever the text says.
    let silent: Vec<Entry> = all
        .iter()
        .map(|entry| Entry {
            vague: false,
            ..entry.clone()
        })
        .collect();
    let all = Vec::from_iter(&silent);
    let one = all.iter().find(|entry| entry.id == ids[0]).unwrap();
    let case = Case::new(vec![one], Branches::of(&all));
    for version in ["4.2.18", "5.0.14", "5.1.8"] {
        assert_eq!(case.judge(version).verdict, UNKNOWN, "{version}");
    }
}

#[test]
fn a_start_inside_a_branch_is_the_word_of_the_project() {
    let range = |from: &str, to: &str| json!({ "source": "AFFECTED_FIELD", "range": [{ "introduced": from }, { "fixed": to }] });
    let entry = ranged(json!([range("2.4.60", "2.4.69")]));
    assert_eq!(
        judge(&[&entry], "2.4.59").because,
        Because::BeforeStart("2.4.60".to_owned())
    );
    for first in ["2.4.0", "2.4"] {
        let entry = ranged(json!([range(first, "2.4.69")]));
        assert_eq!(verdict(&entry, "2.3.9"), UNKNOWN, "{first}");
    }
    // One entry says it, and its text that it may be older.
    let vague = Entry {
        vague: true,
        ..entry
    };
    assert_eq!(verdict(&vague, "2.4.59"), UNKNOWN);
}

/// What [`JUDGED`] says of the vulnerability with these identifiers.
fn these(ids: &[&str], name: &str, address: &str) -> Vec<Entry> {
    let projects = projects(name, &[address]);
    let all = projects.iter().flat_map(|p| entries(JUDGED, p));
    let these: Vec<Entry> = all.filter(|e| ids.contains(&e.id.as_str())).collect();
    assert_eq!(these.len(), ids.len(), "{ids:?}");
    these
}

/// What each source says of `version`: `entry by until`.
fn sides(entries: &[&Entry], version: &str) -> (String, Vec<String>, Vec<String>) {
    let sides = Case::new(entries.to_vec(), Branches::of(entries)).sides(version);
    let told = |words: Vec<Word>| {
        let words = words.into_iter().map(|word| {
            let until = word.range.map(|range| range.until);
            let until = until.as_ref().and_then(End::version).unwrap_or("-");
            format!("{} {:?} {until}", word.entry, word.by)
        });
        words.collect()
    };
    (sides.about, told(sides.affected), told(sides.not_affected))
}

#[test]
fn a_range_another_source_ends_on_the_branch_is_a_disagreement() {
    // nginx.org: "Vulnerable: 0.1.17-1.31.0". Bitnami ends at 1.24.0, and the NIST does not.
    let nginx = these(&["CVE-2026-9256", "BIT-nginx-2026-9256"], "nginx", NGINX);
    let nginx = Vec::from_iter(&nginx);
    for version in ["1.18.0", "1.26.3", "1.28.0"] {
        assert_eq!(judge(&nginx, version).verdict, IN, "{version}");
    }
    let judged = judge(&nginx, "1.24.0");
    assert_eq!(judged.because, not(Unknown::Disagreement));
    let (about, affected, others) = sides(&nginx, "1.24.0");
    assert_eq!(about, "1.24.0");
    assert_eq!(affected, ["CVE-2026-9256 Nist 1.30.2"]);
    assert_eq!(others, ["BIT-nginx-2026-9256 Bitnami 1.24.0"]);

    // The changelog of Python: corrected in 3.12.14. The NIST only has the correction of
    // 3.13, Bitnami those of all the branches.
    let cpython = "https://github.com/python/cpython";
    let ids = ["CVE-2026-7210", "BIT-python-2026-7210"];
    let python = these(&ids, "python@3.12", cpython);
    let python = Vec::from_iter(&python);
    for version in ["3.10.21", "3.12.13", "3.13.13", "3.14.5"] {
        assert_eq!(judge(&python, version).verdict, IN, "{version}");
    }
    for version in ["3.10.22", "3.11.18", "3.12.14", "3.12.16"] {
        let because = judge(&python, version).because;
        assert_eq!(because, not(Unknown::Disagreement), "{version}");
    }
    // They agree there, and neither is the project.
    let because = judge(&python, "3.13.18").because;
    assert_eq!(because, not(Unknown::NotConfirmed));
    // Here it is Bitnami that has the wider range, and the one that is right.
    let ids = ["CVE-2025-12781", "BIT-python-2025-12781"];
    let python = these(&ids, "python@3.13", cpython);
    let python = Vec::from_iter(&python);
    let judged = judge(&python, "3.13.18");
    assert_eq!(judged.because, not(Unknown::Disagreement));
    let (_, affected, others) = sides(&python, "3.13.18");
    assert_eq!(affected, ["BIT-python-2025-12781 Bitnami 3.15.0"]);
    assert_eq!(others, ["CVE-2025-12781 Nist 3.13.10"]);
}

#[test]
fn the_word_of_the_project_decides_when_the_others_disagree() {
    let range = |source: &str, from: &str, to: &str| json!({ "source": source, "range": [{ "introduced": from }, { "fixed": to }] });
    let wide = |source| ranged(json!([range(source, "0", "3.13.14")]));
    let ends = |source| {
        let ranges = [("0", "3.12.14"), ("3.13.0", "3.13.14")];
        ranged(json!(ranges.map(|(from, to)| range(source, from, to))))
    };
    let (project, nist) = ("AFFECTED_FIELD", "CPE_RANGE");
    // The project has it, whoever says that it was corrected.
    assert_eq!(judge(&[&wide(project), &ends(nist)], "3.12.16").verdict, IN);
    // The project corrected it: nobody's range accuses it any more, nor is forgotten.
    for (project, nist) in [(ends(project), wide(nist)), (ends(project), ends(nist))] {
        let judged = judge(&[&project, &nist], "3.12.16");
        let expected = match nist.statements.len() {
            1 => not(Unknown::Disagreement),
            _ => corrected("3.12.14"),
        };
        assert_eq!(judged.because, expected);
    }
    let (about, affected, others) = sides(&[&ends(project), &wide(nist)], "3.12.16");
    assert_eq!(about, "3.12.16");
    assert_eq!(affected, ["CVE-2026-1 Nist 3.13.14"]);
    assert_eq!(others, ["CVE-2026-1 Project 3.12.14"]);
    // One source that says both does not disagree with itself, and clears nothing.
    let corrected = || range(project, "0", "3.12.14");
    for more in [
        range(project, "0", "3.13.14"),
        range(project, "3.10.0", "*"),
    ] {
        let both = ranged(json!([corrected(), more, range(nist, "3.13.0", "3.13.14")]));
        assert_eq!(judge(&[&both], "3.12.16").because, not(Unknown::NotRead));
    }
    // "From OTP 27.3.4.17 before 28.0, from 28.5.0.6 before 29.0, and from 29.0.6 onward",
    // with the numbers of a part of OTP next to them ("from 17.0.6 onward").
    let otp = these(&["CVE-2026-133565"], "erlang", OTP);
    let otp = Vec::from_iter(&otp);
    for (version, expected) in [
        ("26.2.5.15", UNKNOWN),
        ("27.3.4.20", IN),
        ("28.0.3", UNKNOWN),
        ("28.5.0.9", IN),
        ("29.0.4", UNKNOWN),
        ("29.0.6", IN),
        ("29.2.1", IN),
    ] {
        let judged = judge(&otp, version);
        assert_eq!(judged.verdict, expected, "{version}: {judged:?}");
        assert_ne!(judged.because, not(Unknown::Disagreement), "{version}");
    }
    // Grafana: "11.6.0 (inclusive) to 11.6.14 (exclusive). 11.5 and below are not affected".
    // The NIST has "before 11.6.0", and "from 11.6.14 to 12.0.0".
    let address = "https://github.com/grafana/grafana";
    let grafana = these(&["CVE-2026-27876"], "grafana", address);
    let grafana = Vec::from_iter(&grafana);
    assert_eq!(judge(&grafana, "11.6.13").verdict, IN);
    for version in ["10.0.0", "11.6.20"] {
        let because = judge(&grafana, version).because;
        assert_eq!(because, not(Unknown::Disagreement), "{version}");
    }
    // "From 8.5.0 to 11.6.14", next to "from 11.6.14 to 11.6.14+security-04", is one range.
    let since = ranged(json!([range(nist, "3.10.0", "3.13.0")]));
    let build = ranged(json!([range(project, "3.13.0", "3.13.14")]));
    assert_eq!(judge(&[&since, &build], "3.12.16").verdict, IN);
    // One that ends in the middle of the range of the project only ends too early.
    for from in ["0", "3.13.0"] {
        let further = ranged(json!([range(project, from, "3.15.0")]));
        assert_eq!(judge(&[&wide(nist), &further], "3.12.16").verdict, IN);
    }
    // One that ends in another branch says nothing of this one.
    let other = ranged(json!([range(nist, "3.14.0", "3.14.6")]));
    assert_eq!(judge(&[&wide(nist), &other], "3.12.16").verdict, IN);
    assert_eq!(judge(&[&wide(nist), &ends(nist)], "3.12.13").verdict, IN);
}

#[test]
fn bitnami_alone_clears_nothing() {
    // nginx.org: "Vulnerable: 1.25.0-1.31.6". Bitnami leaves 1.29 out.
    judged(
        &["BIT-nginx-2026-95101"],
        "nginx",
        NGINX,
        &[
            ("1.29.0", not(Unknown::NotConfirmed)),
            ("1.29.8", not(Unknown::NotConfirmed)),
        ],
    );
}

#[test]
fn a_correction_that_is_accused_proves_nothing() {
    // The NIST wrote 27.3.4 for 27.3.4.15, and the list of OSV has 27.3.4.
    let both = ["CVE-2026-42792", "EEF-CVE-2026-42792"];
    let otp = project(OTP);
    let all = entries(JUDGED, &otp);
    let these = all.iter().filter(|e| both.contains(&e.id.as_str()));
    let mut these: Vec<Entry> = these.cloned().collect();
    assert_eq!(these.len(), 2);
    let unknown = |these: &[Entry]| {
        for version in ["27.3.4.1", "27.3.4.5", "27.3.4.14"] {
            let judged = judge(&Vec::from_iter(these), version);
            assert_eq!(judged.verdict, UNKNOWN, "{version}: {judged:?}");
        }
    };
    assert_eq!(judge(&Vec::from_iter(&these), "27.3.4").verdict, IN);
    unknown(&these);
    // The sentence that names 27.3.4.15 is enough, and so is the list.
    let texts = these.clone();
    these.iter_mut().for_each(|entry| entry.named.clear());
    unknown(&these);
    these = texts;
    for entry in &mut these {
        entry.versions.clear();
    }
    unknown(&these);
    // Even when the project itself is said to give that correction.
    let fixed = json!([{ "source": "AFFECTED_FIELD", "range": [{ "introduced": "0" }, { "fixed": "1.5" }] }]);
    let own = ranged(fixed);
    assert_eq!(verdict(&own, "1.5.2"), OUT);
    let list = Entry {
        versions: "1.5".to_owned(),
        ..entry("GHSA-a", &["CVE-2026-1"])
    };
    assert_eq!(
        judge(&[&own, &list], "1.5.2").because,
        not(Unknown::Disagreement)
    );
    let (about, affected, others) = sides(&[&own, &list], "1.5.2");
    assert_eq!((about.as_str(), affected.len()), ("1.5", 1));
    assert_eq!(affected, ["GHSA-a List -"]);
    assert_eq!(others, ["CVE-2026-1 Project 1.5"]);
}

#[test]
fn a_bound_that_is_cut_is_not_a_version() {
    // "Before 0.50." is of 0.50.1.
    judged(
        &["CVE-2026-77358"],
        "cpp-httplib",
        "https://github.com/yhirose/cpp-httplib",
        &[
            ("0.50.0", not(Unknown::NotRead)),
            ("0.50.1", not(Unknown::NotRead)),
        ],
    );
}

#[test]
fn the_images_of_a_version_are_that_version() {
    // `v1.19.2-elixir-slim` is an image of 1.19.2, which corrects it.
    let gleam = "https://github.com/gleam-lang/gleam";
    judged(
        &["CVE-2026-103061"],
        "gleam",
        gleam,
        &[
            ("1.19.1", Because::Listed),
            ("1.19.0", before("1.19.2")),
            ("1.19.2", corrected("1.19.2")),
        ],
    );
    let all = entries(JUDGED, &project(gleam));
    let all = Vec::from_iter(&all);
    let fixed = Case::new(all.clone(), Branches::of(&all)).fixed("1.19.1");
    assert_eq!(fixed.0.as_deref(), Some("1.19.2"));
}

#[test]
fn a_commit_that_corrects_it_is_an_end() {
    // "All versions", and the commit of the correction: 0.65 is before the alphas of 1.0,
    // the only ones the project says to have it.
    let ids = ["PYSEC-2023-154", "GHSA-7ch3-7pp7-7cpq", "CVE-2023-40570"];
    let because = |version: &str| {
        let pypi = Project::new("PyPI", "datasette");
        let git = project("https://github.com/simonw/datasette");
        let all: Vec<Entry> = [pypi, git]
            .iter()
            .flat_map(|project| entries(JUDGED, project))
            .collect();
        assert!(ids.iter().all(|id| all.iter().any(|entry| entry.id == *id)));
        judge(&Vec::from_iter(&all), version)
    };
    assert_eq!(because("0.65.7").verdict, UNKNOWN);
    assert_eq!(because("1.0a3").verdict, IN);
    // By itself, it does not say that nothing corrects it.
    let pypi = Project::new("PyPI", "datasette");
    let alone = entries(JUDGED, &pypi);
    let alone = alone.iter().find(|entry| entry.id == ids[0]).unwrap();
    assert_eq!(
        judge(&[alone], "0.65.7").because,
        not(Unknown::NoCorrection)
    );
}

#[test]
fn what_is_unmaintained_is_not_vulnerable() {
    let component = Project::new("crates.io", "cargo-component");
    let known = known(&component, entries(JUDGED, &component));
    let checked = check(installed(&component, "0.21.1", None), &known);
    assert_eq!(checked.vulnerabilities, []);
    assert_eq!(checked.known, 0);
    // It says nothing of its vulnerabilities either.
    assert_eq!(checked.reason, Some(NotChecked::NothingOnProject));
    let [notice] = checked.notices.as_slice() else {
        panic!("{checked:?}");
    };
    assert_eq!(notice.id, "RUSTSEC-2025-0174");
    assert_eq!(notice.kind, "unmaintained");
    assert_eq!(notice.summary, "cargo-component is unmaintained");
}

#[test]
fn a_correction_that_is_not_proved_is_told_all_the_same() {
    let nist =
        json!([{ "source": "CPE_RANGE", "range": [{ "introduced": "0" }, { "fixed": "8.21.0" }] }]);
    let entry = ranged(nist);
    let tool = project("https://github.com/a/tool");
    let known = known(&tool, vec![entry]);
    let found = |available: &str| {
        let checked = check(installed(&tool, "8.10.0", Some(available)), &known);
        checked.vulnerabilities[0].clone()
    };
    let after = found("8.24.0");
    assert_eq!(after.fixed, None);
    assert_eq!(after.said_fixed, ["8.21.0"]);
    assert_eq!(after.corrected_by_upgrade, None);
    assert!(after.upgrade_is_said_to);
    let before = found("8.20.0");
    assert!(!before.upgrade_is_said_to);
    assert_eq!(before.corrected_by_upgrade, Some(false));
}

#[test]
fn gdb_is_not_numbered_as_binutils() {
    let shared = "https://sourceware.org/git/binutils-gdb.git";
    assert_eq!(projects("gdb", &[shared]), []);
    assert!(!projects("binutils", &[shared]).is_empty());
}

#[test]
fn what_is_not_asked_of_a_package_of_ferro_is_known() {
    // The repository tmux publishes its binaries in has no entry.
    let builds = "https://github.com/tmux/tmux-builds";
    let asked = projects("tmux", &[builds]);
    assert_eq!(asked, [project("https://github.com/tmux/tmux")]);
    assert_eq!(project::language("rtk"), Some("crates.io"));
    assert_eq!(project::language("jq"), None);
}

#[test]
fn an_authority_speaks_for_its_own_programs() {
    // OpenSSL writes 3.0.7 of itself, in an entry also filed under Node.js.
    let of = |repository: &str, authority: &str| {
        let raw = json!({
            "id": "CVE-2026-1",
            "affected": [{ "ranges": [{ "type": "GIT", "repo": repository,
                "database_specific": { "extracted_events": [{ "source": "AFFECTED_FIELD",
                    "range": [{ "introduced": "0" }, { "fixed": "3.0.7" }] }] } }] }],
            "database_specific": { "cna_assigner": authority },
        });
        verdict(&read(&raw, &project(repository)).unwrap(), "3.0.8")
    };
    assert_eq!(of("https://github.com/openssl/openssl", "openssl"), OUT);
    assert_eq!(of("https://github.com/nodejs/node", "openssl"), UNKNOWN);
    assert_eq!(of(OTP, "EEF"), OUT);
    assert_eq!(of("https://github.com/benoitc/hackney", "EEF"), UNKNOWN);
    // GitHub writes for whoever published an advisory there: which one is to be seen.
    assert_eq!(of("https://github.com/a/tool", "GitHub_M"), UNKNOWN);
}

/// What an entry says is corrected is not where it starts.
#[test]
fn what_is_fixed_in_a_branch_ends_there() {
    for text in [
        "Fixed in 2.1.x",
        "Fixed in 2.1 and later",
        "Fixed since 2.1",
    ] {
        let range = json!([{ "introduced": text }, { "last_affected": text }]);
        let entry = ranged(json!([{ "source": "AFFECTED_FIELD", "range": range }]));
        for version in ["1.2.0", "2.0.0"] {
            let said = judge(&[&entry], version);
            assert!(
                !matches!(
                    said,
                    Judgement {
                        verdict: Verdict::Clear,
                        ..
                    }
                ),
                "{text}, {version}: {said:?}"
            );
        }
        let said = judge(&[&entry], "2.1.4");
        assert!(
            !matches!(
                said,
                Judgement {
                    verdict: Verdict::Affected,
                    ..
                }
            ),
            "{text}: {said:?}"
        );
    }
}

/// A build is a version however long its number is, and any text is only a text.
#[test]
fn the_number_of_a_build_is_not_a_commit() {
    let names = names("a/tool");
    let read = |text: &str| super::bounds::read(text, &names[0], &names);
    for build in ["b8492", "b10123", "b999999"] {
        assert!(matches!(read(build), Said::Ranges { .. }), "{build}");
    }
    for commit in [
        "b10123f",
        "b28ec5463ec5",
        "v0.0.0-20260107132229-b28ec5463ec5",
    ] {
        assert!(matches!(read(commit), Said::Commit), "{commit}");
    }
    read("v1-\u{2014}aaaaaaaaaaaaa-b28ec5463ec5");
}
