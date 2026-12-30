//! In which order packages are decided, and how fast it is known that nothing works.

use std::cell::Cell;
use std::collections::HashMap;

use ferro_model::{Dependency, Version, parse_version};

use super::*;

#[derive(Default)]
struct Catalog {
    versions: Vec<(String, Version, Vec<Dependency>)>,
    installed: HashMap<String, Installed>,
    asked: Cell<u64>,
}

const MOST: u64 = 20_000;

fn deps(list: &[&str]) -> Vec<Dependency> {
    list.iter().map(|d| Dependency::parse(d).unwrap()).collect()
}

impl Catalog {
    fn add(&mut self, name: &str, version: &str, needs: &[&str]) {
        let version = parse_version(version).unwrap();
        self.versions.push((name.to_owned(), version, deps(needs)));
    }
    fn here(&mut self, name: &str, version: &str, needs: &[&str]) {
        let installed = Installed {
            version: parse_version(version).unwrap(),
            pinned: false,
            dependencies: deps(needs),
        };
        self.installed.insert(name.to_owned(), installed);
    }
}

impl Provider for Catalog {
    type Error = String;
    fn candidates(&self, name: &str) -> Result<Vec<Candidate>, String> {
        self.asked.set(self.asked.get() + 1);
        if self.asked.get() > MOST {
            return Err(format!("still looking after {MOST} questions"));
        }
        let all = self.versions.iter().enumerate();
        Ok(all
            .filter(|(_, (n, _, _))| n == name)
            .map(|(key, (_, version, dependencies))| Candidate {
                version: version.clone(),
                dependencies: dependencies.clone(),
                key,
            })
            .collect())
    }
    fn installed(&self, name: &str) -> Option<Installed> {
        self.installed.get(name).cloned()
    }
    fn installed_names(&self) -> Vec<String> {
        self.installed.keys().cloned().collect()
    }
}

fn upgrade(names: &[&str]) -> Vec<Request> {
    let one = |name: &&str| Request {
        name: (*name).to_owned(),
        req: None,
        mode: Mode::Upgrade,
    };
    names.iter().map(one).collect()
}

fn chosen(catalog: &Catalog, names: &[&str]) -> Vec<String> {
    let resolution = resolve(catalog, &upgrade(names), true).unwrap();
    let all = resolution.decisions.iter();
    let mut all: Vec<String> = all.map(|d| format!("{} {}", d.name, d.version)).collect();
    all.sort();
    all
}

/// An application and its library go to 2 together: whichever is named first.
#[test]
fn an_upgrade_does_not_depend_on_the_order_of_the_names() {
    let mut catalog = Catalog::default();
    for version in ["1.0.0", "2.0.0"] {
        catalog.add("base", version, &[]);
    }
    catalog.add("tool", "1.0.0", &["base ^1"]);
    catalog.add("tool", "2.0.0", &["base ^2"]);
    catalog.here("base", "1.0.0", &[]);
    catalog.here("tool", "1.0.0", &["base ^1"]);
    assert_eq!(
        chosen(&catalog, &["tool", "base"]),
        ["base 2.0.0", "tool 2.0.0"]
    );
    // The order of `ferro upgrade`, by name.
    assert_eq!(
        chosen(&catalog, &["base", "tool"]),
        ["base 2.0.0", "tool 2.0.0"]
    );
}

/// Ten libraries of six versions each, and one need that nothing answers.
#[test]
fn what_cannot_be_is_said_without_trying_everything() {
    let mut catalog = Catalog::default();
    let names: Vec<String> = (0..10).map(|n| format!("lib{n}")).collect();
    for name in &names {
        for version in 1..=6 {
            catalog.add(name, &format!("1.{version}.0"), &[]);
        }
    }
    catalog.add("last", "1.0.0", &[]);
    let mut needs: Vec<&str> = names.iter().map(String::as_str).collect();
    needs.push("last >=2");
    catalog.add("app", "1.0.0", &needs);
    let request = Request {
        name: "app".to_owned(),
        req: None,
        mode: Mode::Install,
    };
    let failure = resolve(&catalog, &[request], true).unwrap_err().to_string();
    assert!(failure.contains("no version of last"), "{failure}");
}
