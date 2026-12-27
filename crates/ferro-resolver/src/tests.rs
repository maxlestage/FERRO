use std::collections::HashMap;

use ferro_model::{Dependency, Version, VersionReq};

use super::*;

/// Packages in memory: `(name, version, dependencies)`, and what is installed.
#[derive(Default)]
struct Catalog {
    versions: Vec<(String, Version, Vec<Dependency>)>,
    installed: HashMap<String, Installed>,
}

fn v(text: &str) -> Version {
    ferro_model::parse_version(text).unwrap()
}

fn deps(list: &[&str]) -> Vec<Dependency> {
    list.iter().map(|d| Dependency::parse(d).unwrap()).collect()
}

impl Catalog {
    fn add(mut self, name: &str, version: &str, dependencies: &[&str]) -> Self {
        self.versions
            .push((name.to_owned(), v(version), deps(dependencies)));
        self
    }

    fn installed(mut self, name: &str, version: &str, dependencies: &[&str], pinned: bool) -> Self {
        self.installed.insert(
            name.to_owned(),
            Installed {
                version: v(version),
                pinned,
                dependencies: deps(dependencies),
            },
        );
        self
    }
}

impl Provider for Catalog {
    type Error = String;

    fn candidates(&self, name: &str) -> Result<Vec<Candidate>, String> {
        let found: Vec<Candidate> = self
            .versions
            .iter()
            .enumerate()
            .filter(|(_, (n, _, _))| n == name)
            .map(|(key, (_, version, dependencies))| Candidate {
                version: version.clone(),
                dependencies: dependencies.clone(),
                key,
            })
            .collect();
        if found.is_empty() && !self.installed.contains_key(name) {
            return Err(format!("unknown package {name}"));
        }
        Ok(found)
    }

    fn installed(&self, name: &str) -> Option<Installed> {
        self.installed.get(name).cloned()
    }

    fn installed_names(&self) -> Vec<String> {
        let mut names: Vec<String> = self.installed.keys().cloned().collect();
        names.sort();
        names
    }
}

fn request(name: &str, req: Option<&str>, mode: Mode) -> Request {
    Request {
        name: name.to_owned(),
        req: req.map(|r| Wanted::Req(VersionReq::parse(r).unwrap())),
        mode,
    }
}

fn install(names: &[&str]) -> Vec<Request> {
    names
        .iter()
        .map(|n| request(n, None, Mode::Install))
        .collect()
}

/// `name version action` for each decision, in order.
fn summary(resolution: &Resolution) -> Vec<String> {
    resolution
        .decisions
        .iter()
        .map(|d| {
            let action = match &d.action {
                Action::Keep => "keep".to_owned(),
                Action::Install => "install".to_owned(),
                Action::Replace { from } => format!("replace {from}"),
            };
            format!("{} {} {action}", d.name, d.version)
        })
        .collect()
}

#[test]
fn newest_versions_dependencies_first_each_once() {
    let catalog = Catalog::default()
        .add("app", "1.0.0", &["library", "runtime"])
        .add("app", "2.0.0", &["library", "runtime"])
        .add("library", "1.0.0", &["base"])
        .add("runtime", "1.0.0", &["base"])
        .add("base", "1.0.0", &[])
        .add("base", "1.5.0", &[]);
    let resolution = resolve(&catalog, &install(&["app"]), true).unwrap();
    assert_eq!(
        summary(&resolution),
        [
            "base 1.5.0 install",
            "library 1.0.0 install",
            "runtime 1.0.0 install",
            "app 2.0.0 install"
        ]
    );
    let requested: Vec<bool> = resolution.decisions.iter().map(|d| d.requested).collect();
    assert_eq!(requested, [false, false, false, true]);
}

#[test]
fn requirements_choose_older_versions_when_they_must() {
    let catalog = Catalog::default()
        .add("app", "1.0.0", &["openssl >=1, <2"])
        .add("openssl", "1.1.1", &[])
        .add("openssl", "3.4.0", &[]);
    let resolution = resolve(&catalog, &install(&["app"]), true).unwrap();
    assert_eq!(
        summary(&resolution),
        ["openssl 1.1.1 install", "app 1.0.0 install"]
    );
    // A version asked for is a requirement too.
    let resolution = resolve(
        &catalog,
        &[request("openssl", Some("~1"), Mode::Install)],
        true,
    )
    .unwrap();
    assert_eq!(summary(&resolution), ["openssl 1.1.1 install"]);
}

#[test]
fn a_dead_end_is_left_for_an_older_version() {
    // app 2 needs a library that does not exist in the version it wants: app 1 works.
    let catalog = Catalog::default()
        .add("app", "1.0.0", &["library ^1"])
        .add("app", "2.0.0", &["library ^2"])
        .add("library", "1.4.0", &[]);
    let resolution = resolve(&catalog, &install(&["app"]), true).unwrap();
    assert_eq!(
        summary(&resolution),
        ["library 1.4.0 install", "app 1.0.0 install"]
    );
}

#[test]
fn two_packages_that_cannot_agree_are_a_conflict() {
    let catalog = Catalog::default()
        .add("left", "1.0.0", &["shared <2"])
        .add("right", "1.0.0", &["shared >=2"])
        .add("shared", "1.0.0", &[])
        .add("shared", "2.0.0", &[]);
    let failure = resolve(&catalog, &install(&["left", "right"]), true).unwrap_err();
    let text = failure.to_string();
    assert!(
        matches!(failure, Failure::Conflict { ref package, .. } if package == "shared"),
        "{text}"
    );
    assert!(text.contains("left 1.0.0 needs <2"), "{text}");
    assert!(text.contains("right 1.0.0 needs >=2"), "{text}");
    assert!(text.contains("available: 2.0.0, 1.0.0"), "{text}");
}

#[test]
fn installed_versions_stay_when_they_are_good_enough() {
    let catalog = Catalog::default()
        .add("app", "1.0.0", &["library >=1"])
        .add("library", "1.0.0", &[])
        .add("library", "2.0.0", &[])
        .installed("library", "1.0.0", &[], false);
    let resolution = resolve(&catalog, &install(&["app"]), true).unwrap();
    assert_eq!(
        summary(&resolution),
        ["library 1.0.0 keep", "app 1.0.0 install"]
    );

    // Not good enough: replaced by one that is.
    let catalog = Catalog::default()
        .add("app", "1.0.0", &["library >=2"])
        .add("library", "1.0.0", &[])
        .add("library", "2.0.0", &[])
        .installed("library", "1.0.0", &[], false);
    let resolution = resolve(&catalog, &install(&["app"]), true).unwrap();
    assert_eq!(
        summary(&resolution),
        ["library 2.0.0 replace 1.0.0", "app 1.0.0 install"]
    );
}

#[test]
fn what_installed_packages_need_is_respected() {
    // tool (installed) needs library 1: a new package asking for library 2 cannot
    // have it, unless tool is replaced too.
    let catalog = Catalog::default()
        .add("app", "1.0.0", &["library ^2"])
        .add("library", "1.0.0", &[])
        .add("library", "2.0.0", &[])
        .add("tool", "1.0.0", &["library ^1"])
        .installed("library", "1.0.0", &[], false)
        .installed("tool", "1.0.0", &["library ^1"], false);
    let failure = resolve(&catalog, &install(&["app"]), true)
        .unwrap_err()
        .to_string();
    assert!(
        failure.contains("tool 1.0.0 (installed) needs ^1"),
        "{failure}"
    );
    assert!(failure.contains("app 1.0.0 needs ^2"), "{failure}");

    // A newer tool accepts library 2: upgrading it with app works.
    let catalog = catalog.add("tool", "2.0.0", &["library ^2"]);
    let requests = [
        request("app", None, Mode::Install),
        request("tool", None, Mode::Upgrade),
    ];
    let resolution = resolve(&catalog, &requests, true).unwrap();
    assert_eq!(
        summary(&resolution),
        [
            "library 2.0.0 replace 1.0.0",
            "app 1.0.0 install",
            "tool 2.0.0 replace 1.0.0"
        ]
    );
}

#[test]
fn upgrades_take_the_newest_allowed_and_pins_hold() {
    let catalog = Catalog::default()
        .add("app", "1.0.0", &[])
        .add("app", "1.5.0", &[])
        .add("app", "2.0.0", &[])
        .add("lib", "1.0.0", &[])
        .add("lib", "3.0.0", &[])
        .installed("app", "1.0.0", &[], false)
        .installed("lib", "1.0.0", &[], true);
    let requests = [
        request("app", None, Mode::Upgrade),
        request("lib", None, Mode::Upgrade),
    ];
    let resolution = resolve(&catalog, &requests, true).unwrap();
    assert_eq!(
        summary(&resolution),
        ["app 2.0.0 replace 1.0.0", "lib 1.0.0 keep"]
    );
    let resolution = resolve(&catalog, &[request("app", Some("<2"), Mode::Upgrade)], true).unwrap();
    assert_eq!(summary(&resolution), ["app 1.5.0 replace 1.0.0"]);

    // A pinned package that would have to change is a conflict that says so.
    let catalog = catalog.add("needy", "1.0.0", &["lib >=3"]);
    let failure = resolve(&catalog, &install(&["needy"]), true)
        .unwrap_err()
        .to_string();
    assert!(
        failure.contains("no version of lib") && failure.contains("pinned at 1.0.0"),
        "{failure}"
    );

    // Reinstalling a pinned package keeps its version.
    let resolution = resolve(&catalog, &[request("lib", None, Mode::Reinstall)], true).unwrap();
    assert_eq!(summary(&resolution), ["lib 1.0.0 replace 1.0.0"]);
}

#[test]
fn reinstall_replaces_even_a_good_installed_version() {
    let catalog =
        Catalog::default()
            .add("tool", "1.0.0", &[])
            .installed("tool", "1.0.0", &[], false);
    assert_eq!(
        summary(&resolve(&catalog, &install(&["tool"]), true).unwrap()),
        ["tool 1.0.0 keep"]
    );
    assert_eq!(
        summary(&resolve(&catalog, &[request("tool", None, Mode::Reinstall)], true).unwrap()),
        ["tool 1.0.0 replace 1.0.0"]
    );
}

#[test]
fn cycles_and_unknown_packages_are_reported() {
    let catalog = Catalog::default()
        .add("a", "1.0.0", &["b"])
        .add("b", "1.0.0", &["c"])
        .add("c", "1.0.0", &["a"])
        .add("orphan", "1.0.0", &["nowhere"]);
    assert_eq!(
        resolve(&catalog, &install(&["a"]), true).unwrap_err(),
        Failure::Cycle(vec!["a".into(), "b".into(), "c".into(), "a".into()])
    );
    assert_eq!(
        resolve(&catalog, &install(&["orphan"]), true).unwrap_err(),
        Failure::Provider("unknown package nowhere".into())
    );
    // Without following dependencies, only the package asked for is decided.
    let resolution = resolve(&catalog, &install(&["orphan"]), false).unwrap();
    assert_eq!(summary(&resolution), ["orphan 1.0.0 install"]);
}

#[test]
fn a_version_nobody_has_is_a_conflict_with_what_exists() {
    let catalog = Catalog::default()
        .add("tool", "1.0.0", &[])
        .add("tool", "1.2.0", &[]);
    let failure = resolve(
        &catalog,
        &[request("tool", Some(">=2"), Mode::Install)],
        true,
    )
    .unwrap_err()
    .to_string();
    assert!(
        failure.contains("your request needs >=2") && failure.contains("available: 1.2.0, 1.0.0"),
        "{failure}"
    );
}
