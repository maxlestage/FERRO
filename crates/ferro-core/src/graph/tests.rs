use std::fs;

use ferro_brew::api::Retired;
use ferro_brew::leaving::leaving;
use ferro_testkit::TempDir;

use super::*;

/// A graph where `a>b` says that `a` needs `b`; all of `there` is installed.
fn graph(there: &[&str], links: &[&str]) -> Graph {
    let packages = there.iter().map(|id| GraphPackage {
        installed: true,
        version: Some("1.0".into()),
        ..GraphPackage::missing(id)
    });
    let links = links.iter().enumerate().map(|(place, link)| {
        let (from, to) = link.split_once('>').unwrap();
        Link {
            from: from.into(),
            to: to.into(),
            requirement: None,
            accepted: true,
            place,
        }
    });
    Graph::new(packages.collect(), links.collect())
}

fn drawn(tree: &Tree) -> String {
    let below: Vec<String> = tree.children.iter().map(drawn).collect();
    let mark = if tree.repeated { "*" } else { "" };
    match below.is_empty() {
        true => format!("{}{mark}", tree.name),
        false => format!("{}({})", tree.name, below.join(" ")),
    }
}

fn ids<'a>(packages: impl IntoIterator<Item = &'a GraphPackage>) -> Vec<&'a str> {
    packages.into_iter().map(|p| p.id.as_str()).collect()
}

fn package(name: &str, version: &str, needs: &[&str]) -> InstalledPackage {
    let needs: Vec<String> = needs.iter().map(|n| format!("{n:?}")).collect();
    let formula = format!(
        "schema = 1\n\n[package]\nname = \"{name}\"\nversion = \"{version}\"\n\
         description = \"d\"\nlicense = \"MIT\"\n\n[platform]\nos = [\"macos\", \"linux\"]\n\
         arch = [\"x86_64\", \"aarch64\"]\n\n[source]\ntype = \"archive\"\n\
         url = \"https://example.com/a.tar.gz\"\nsha256 = \"{}\"\n\n\
         [dependencies]\npackages = [{}]\n\n[build]\nsystem = \"make\"\n\n[install]\nartifacts = [\"out/{name}\"]\nbin = [\"{name}\"]\n",
        "0".repeat(64),
        needs.join(", ")
    );
    ferro_formula::parse(&formula, name).unwrap();
    InstalledPackage {
        name: name.into(),
        version: version.into(),
        description: String::new(),
        license: None,
        homepage: None,
        registry: "test".into(),
        source_url: String::new(),
        sha256: String::new(),
        explicit: true,
        installed_at: 0,
        bins: Vec::new(),
        dependencies: Vec::new(),
        formula: Some(formula),
        built: false,
        signed_by: None,
        attestation: None,
        made_with: None,
        files: Vec::new(),
    }
}

#[test]
fn a_diamond_is_shared_and_drawn_once() {
    let graph = graph(
        &["app", "left", "right", "base", "deep"],
        &[
            "app>left",
            "app>right",
            "left>base",
            "right>base",
            "base>deep",
        ],
    );
    assert_eq!(ids(graph.roots()), ["app"]);
    let tree = drawn(&graph.tree("app", false, false));
    assert_eq!(tree, "app(left(base(deep)) right(base*))");
    let tree = drawn(&graph.tree("deep", true, false));
    assert_eq!(tree, "deep(base(left(app) right(app)))");
    let summary = graph.summary();
    let base = Shared {
        package: "base".into(),
        needed_by: 3,
        directly: 2,
    };
    assert_eq!(summary.shared, [base]);
    assert!(summary.cycles.is_empty() && summary.missing.is_empty());

    // `ferro why` marks what has nothing under it too.
    let twice = |leaves| {
        let tree = graph.tree("app", false, leaves);
        let right = &tree.children[1].children[0];
        assert_eq!(right.name, "base");
        right.repeated
    };
    assert!(twice(true) && twice(false));
    let bare = self::graph(&["a", "b", "c"], &["a>b", "a>c", "b>c"]);
    assert_eq!(drawn(&bare.tree("a", false, true)), "a(b(c) c*)");
    assert_eq!(drawn(&bare.tree("a", false, false)), "a(b(c) c)");

    let part = graph.around(&["left".to_owned()], false);
    assert_eq!(ids(&part.packages), ["base", "deep", "left"]);
    assert_eq!(part.links.len(), 2);
    let part = graph.around(&["left".to_owned()], true);
    assert_eq!(ids(&part.packages), ["app", "left"]);
}

#[test]
fn a_circle_is_found_and_does_not_hang() {
    let links = ["a>b", "b>c", "c>a", "c>out", "self>self", "top>b"];
    let graph = graph(&["a", "b", "c", "out", "self", "top"], &links);
    let summary = graph.summary();
    assert_eq!(summary.cycles, [vec!["a", "b", "c"], vec!["self"]]);
    // All are met, those in a circle too.
    assert_eq!(ids(graph.roots()), ["self", "top"]);
    let tree = drawn(&graph.tree("a", false, false));
    assert_eq!(tree, "a(b(c(a* out)))");
    let shared = summary.shared.iter().find(|s| s.package == "b").unwrap();
    assert_eq!(shared.needed_by, 3);
}

#[test]
fn what_is_missing_or_refused_is_told() {
    let graph = own(&[
        package("app", "1.0.0", &["library <2", "nowhere"]),
        package("library", "2.1.0", &[]),
        package("other", "1.0.0", &["library", "nowhere"]),
    ]);
    let summary = graph.summary();
    let missing = Needed {
        package: "nowhere".into(),
        needed_by: vec!["app".into(), "other".into()],
    };
    assert_eq!(summary.missing, [missing]);
    assert!(graph.tree("nowhere", false, false).version.is_none());
    assert_eq!(summary.refused.len(), 1);
    let refused = &summary.refused[0];
    assert_eq!(
        (refused.from.as_str(), refused.requirement.as_deref()),
        ("app", Some("<2"))
    );

    // Of a part, what needs it outside is still said.
    let part = graph.around(&["nowhere".to_owned()], false);
    let summary = graph.summary().about(&part);
    assert_eq!(summary.missing[0].needed_by, ["app", "other"]);
    assert!(summary.refused.is_empty() && summary.shared.is_empty());
    let part = graph.around(&["other".to_owned()], false);
    assert_eq!(graph.summary().about(&part).refused[0].from, "app");

    // Trees keep the order of the formula.
    let part = own(&[package("z", "1.0.0", &["y", "x"])]);
    assert_eq!(drawn(&part.tree("z", false, true)), "z(y x)");
    assert_eq!(part.links[0].to, "x");

    // Without its formula, only the names are known.
    let mut old = package("old", "1.0.0", &[]);
    (old.formula, old.dependencies) = (None, vec!["library".into()]);
    // `ferro conflict` says nothing of what it cannot read.
    assert!(written(&old).is_none() && requirements(&old).len() == 1);
    let graph = own(&[old, package("library", "2.1.0", &[])]);
    assert!(graph.links[0].accepted && graph.links[0].requirement.is_none());
}

/// A prefix of Homebrew with these packages: `(name, asked for, what it needs)`.
fn prefix(dir: &TempDir, packages: &[(&str, bool, &[&str])]) -> Prefix {
    let prefix = Prefix::new(dir.path());
    for (name, asked, needs) in packages {
        let keg = prefix.cellar().join(name).join("1.0");
        fs::create_dir_all(&keg).unwrap();
        let needs = needs.iter().map(
            |n| serde_json::json!({ "full_name": n, "version": "1.0", "declared_directly": true }),
        );
        let receipt = serde_json::json!({
            "installed_on_request": asked,
            "runtime_dependencies": needs.collect::<Vec<_>>(),
        });
        fs::write(keg.join("INSTALL_RECEIPT.json"), receipt.to_string()).unwrap();
    }
    prefix
}

#[test]
fn the_origins_are_told_apart() {
    let dir = TempDir::new("graph");
    let prefix = prefix(
        &dir,
        &[("tool", true, &["library"]), ("library", false, &[])],
    );
    let cask = Cask {
        token: "tool".into(),
        version: Some("9".into()),
        on_request: true,
        needed: Some([
            vec![("user/tap/library".into(), true)],
            vec![("lost".into(), true)],
        ]),
        ..Cask::default()
    };
    let (installed, casks) = (prefix.all(), [cask]);
    let names = Names::new(&prefix, None, &installed, &casks).unwrap();
    let theirs = homebrew(&names, &installed, &[], &casks).unwrap();
    let graph = own(&[package("tool", "3.0.0", &[])]).and(theirs);
    let origins = graph.packages.iter().map(|p| (p.id.as_str(), p.origin()));
    let expected = [
        ("homebrew/cask/lost", Some("homebrew cask")),
        ("homebrew/cask/tool", Some("homebrew cask")),
        ("homebrew/library", Some("homebrew")),
        ("homebrew/tool", Some("homebrew")),
        ("tool", None),
    ];
    assert_eq!(origins.collect::<Vec<_>>(), expected);
    // FERRO's own first, the applications last.
    assert_eq!(
        ids(graph.roots()),
        ["tool", "homebrew/tool", "homebrew/cask/tool"]
    );
    assert_eq!(graph.summary().shared[0].package, "homebrew/library");
    assert_eq!(graph.summary().missing[0].package, "homebrew/cask/lost");
    assert!(!graph.package("homebrew/library").unwrap().explicit);
}

#[test]
fn exports_are_stable_and_escaped() {
    let mut graph = own(&[
        package("app", "1.0.0", &["library >=1, <2"]),
        package("library", "2.0.0", &[]),
    ]);
    // What a formula may hold and a drawing must not read.
    let odd = r#"1"]; \ <b>_x_</b> #35; end"#;
    graph.packages[1].version = Some(format!("{odd}\n"));
    let expected = r##"digraph ferro {
  rankdir=LR;
  node [shape=box, style=filled, fontname="sans-serif"];
  "app" [label="app\n1.0.0", fillcolor="#ffe0c2", penwidth=2];
  "library" [label="library\n1\"]; \\ <b>_x_</b> #35; end ", fillcolor="#ffe0c2", penwidth=2];
  "app" -> "library" [label=">=1, <2", color="#c62828"];
}
"##;
    assert_eq!(graph.dot(), expected);
    let expected = "flowchart LR
  p0[\"app<br/>1.0.0\"]
  p1[\"library<br/>1#34;#93;#59; #92; #60;b#62;#95;x#95;#60;/b#62; #35;35#59; end \"]
  p0 -.->|\"#62;#61;1, #60;2\"| p1
  classDef ferro fill:#ffe0c2,stroke:#8a5a2b,color:#1d1d1f
  class p0,p1 ferro
";
    assert_eq!(graph.mermaid(), expected);
    // The order they are given in changes nothing.
    let mut packages = graph.packages.clone();
    packages.reverse();
    assert_eq!(Graph::new(packages, graph.links.clone()).dot(), graph.dot());
    let empty = Graph::default();
    assert!(empty.dot().starts_with("digraph") && empty.mermaid() == "flowchart LR\n");
}

#[test]
fn a_retirement_is_told_with_its_dates() {
    let day = |date: &str, other: Option<&str>| {
        Some(Retired {
            date: date.into(),
            because: "is not maintained".into(),
            replacement: other.map(Into::into),
        })
    };
    let said = |deprecated, disabled| {
        leaving(deprecated, disabled, "2026-12-23").map(|retired| retired.to_string())
    };
    assert_eq!(said(None, None), None);
    // To come, and far: nothing to say yet.
    assert_eq!(said(day("2027-01-01", None), day("2028-01-01", None)), None);
    assert_eq!(
        said(day("2026-01-01", Some("new")), day("2027-01-01", None)).unwrap(),
        "deprecated since 2026-01-01: it is not maintained; it will no longer install \
         from 2027-01-01; new replaces it"
    );
    assert_eq!(
        said(day("2025-01-01", None), day("2026-01-01", None)).unwrap(),
        "disabled since 2026-01-01: it is not maintained"
    );
}

#[test]
fn hundreds_of_packages_are_quick() {
    let names: Vec<String> = (0..600).map(|n| format!("p{n:03}")).collect();
    let mut links = Vec::new();
    for n in 0..600 {
        for step in [1, 7, 31] {
            if n + step < 600 {
                links.push(format!("p{n:03}>p{:03}", n + step));
            }
        }
    }
    let names: Vec<&str> = names.iter().map(String::as_str).collect();
    let links: Vec<&str> = links.iter().map(String::as_str).collect();
    let graph = graph(&names, &links);
    let start = std::time::Instant::now();
    assert_eq!(graph.summary().shared[0].needed_by, 599);
    assert_eq!(graph.roots().len(), 1);
    graph.tree("p000", false, false);
    // Far more than it takes: a way tried again and again would never end.
    assert!(start.elapsed().as_secs() < 20);
}

#[test]
fn the_way_from_those_asked_for_is_the_shortest() {
    let mut graph = graph(
        &["git", "tool", "curl", "openssl", "pcre2", "lost"],
        &[
            "git>curl",
            "git>pcre2",
            "tool>pcre2",
            "pcre2>curl",
            "curl>openssl",
            "openssl>curl",
        ],
    );
    for package in &mut graph.packages {
        package.explicit = ["git", "tool"].contains(&package.name.as_str());
    }
    let up = graph.ways(true);
    let expected = [
        vec!["git", "curl", "openssl"],
        vec!["tool", "pcre2", "curl", "openssl"],
    ];
    assert_eq!(graph.chains("openssl", &up), expected);
    assert!(graph.chains("git", &up).is_empty() && graph.chains("lost", &up).is_empty());
}

#[test]
fn the_versions_kept_beside_have_their_own_needs() {
    let mut old = package("tool", "1.0.0", &["left"]);
    let new = InstalledPackage {
        explicit: true,
        ..package("tool", "2.0.0", &["right"])
    };
    old.explicit = false;
    let both = own_with(&[new], &[old]);
    let links: Vec<_> = both.links.iter().map(|l| (&*l.from, &*l.to)).collect();
    assert_eq!(links, [("tool", "right"), ("tool@1.0.0", "left")]);
    let old = both.package("tool@1.0.0").unwrap();
    assert!(old.beside && old.explicit);
}
