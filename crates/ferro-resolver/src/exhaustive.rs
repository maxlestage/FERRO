//! Small catalogs made at random: what is decided is compared with what trying everything finds.

use std::collections::{BTreeMap, BTreeSet};

use ferro_model::{Dependency, VersionReq, parse_version};

use super::*;

/// What a version needs: names, and requirements (an empty one: any version).
type Needs = Vec<(String, String)>;

#[derive(Default, Clone, Debug)]
struct Catalog {
    versions: Vec<(String, u64, Needs)>,
    /// Version, pinned, needs.
    installed: BTreeMap<String, (u64, bool, Needs)>,
}

fn version(number: u64) -> Version {
    parse_version(&format!("{number}.0.0")).unwrap()
}

fn dependencies(needs: &Needs) -> Vec<Dependency> {
    let one = |(name, req): &(String, String)| Dependency::parse(format!("{name} {req}").trim());
    needs.iter().map(|need| one(need).unwrap()).collect()
}

impl Provider for Catalog {
    type Error = String;
    fn candidates(&self, name: &str) -> Result<Vec<Candidate>, String> {
        let all = self.versions.iter().enumerate();
        Ok(all
            .filter(|(_, (other, ..))| other == name)
            .map(|(key, (_, number, needs))| Candidate {
                version: version(*number),
                dependencies: dependencies(needs),
                key,
            })
            .collect())
    }
    fn installed(&self, name: &str) -> Option<Installed> {
        let (number, pinned, needs) = self.installed.get(name)?;
        Some(Installed {
            version: version(*number),
            pinned: *pinned,
            dependencies: dependencies(needs),
        })
    }
    fn installed_names(&self) -> Vec<String> {
        self.installed.keys().cloned().collect()
    }
}

/// Versions that satisfy everybody, found by trying every one of them.
fn by_trying(catalog: &Catalog, asked: &[String], upgrade: bool) -> Option<BTreeMap<String, u64>> {
    let mut names: BTreeSet<&String> = catalog.versions.iter().map(|v| &v.0).collect();
    names.extend(catalog.installed.keys());
    let names: Vec<&String> = names.into_iter().collect();
    let options: Vec<Vec<(u64, &Needs)>> = (names.iter())
        .map(|name| {
            let here = catalog.installed.get(*name);
            let mut options: Vec<(u64, &Needs)> = here.iter().map(|i| (i.0, &i.2)).collect();
            if !here.is_some_and(|i| i.1) {
                let older = |number| upgrade && here.is_some_and(|i| number <= i.0);
                let all = catalog.versions.iter().filter(|v| v.0 == **name);
                let all = all.filter(|v| !(asked.contains(name) && older(v.1)));
                options.extend(all.map(|v| (v.1, &v.2)));
            }
            options
        })
        .collect();
    let mut at = vec![0; names.len()];
    loop {
        let mut chosen: BTreeMap<&str, (u64, &Needs)> = BTreeMap::new();
        let mut waiting: Vec<&str> = asked.iter().map(String::as_str).collect();
        let mut whole = true;
        while let Some(name) = waiting.pop() {
            if chosen.contains_key(name) {
                continue;
            }
            let index = names.iter().position(|other| *other == name);
            let Some(option) = index.and_then(|index| options[index].get(at[index])) else {
                whole = false;
                break;
            };
            chosen.insert(name, *option);
            waiting.extend(option.1.iter().map(|need| need.0.as_str()));
        }
        let others = catalog.installed.iter();
        let others = others.filter(|(name, _)| !chosen.contains_key(name.as_str()));
        let needs = chosen.values().map(|option| option.1);
        let mut needs = needs.chain(others.map(|(_, i)| &i.2)).flatten();
        let agrees = |(name, req): &(String, String)| {
            let option = chosen.get(name.as_str());
            req.is_empty()
                || option.is_none_or(|o| VersionReq::parse(req).unwrap().matches(&version(o.0)))
        };
        if whole && needs.all(agrees) {
            let chosen = chosen.into_iter();
            return Some(chosen.map(|(name, o)| (name.to_owned(), o.0)).collect());
        }
        let mut index = 0;
        loop {
            if index == names.len() {
                return None;
            }
            at[index] += 1;
            if at[index] < options[index].len() {
                break;
            }
            at[index] = 0;
            index += 1;
        }
    }
}

/// The same numbers each time.
struct Random(u64);

impl Random {
    fn below(&mut self, limit: u64) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 >> 11) % limit
    }

    fn shuffle<T>(&mut self, all: &mut [T]) {
        for index in (1..all.len()).rev() {
            all.swap(index, self.below(index as u64 + 1) as usize);
        }
    }

    fn names(&mut self, count: u64) -> Vec<String> {
        let mut names: Vec<String> = (0..count)
            .filter(|_| self.below(3) == 0)
            .map(|number| format!("p{number}"))
            .collect();
        self.shuffle(&mut names);
        names
    }

    /// A catalog, some of which is installed as FERRO would have done it, and what is asked for.
    fn world(&mut self) -> (Catalog, Vec<String>, bool) {
        let count = 3 + self.below(3);
        let mut order: Vec<u64> = (0..count).collect();
        self.shuffle(&mut order);
        let mut catalog = Catalog::default();
        for (rank, name) in order.iter().enumerate() {
            for number in 1..=1 + self.below(3) {
                let mut needs = Needs::new();
                for other in &order[rank + 1..] {
                    if self.below(2) == 0 {
                        let req = match self.below(5) {
                            0 => String::new(),
                            1 => "^1".to_owned(),
                            2 => "^2".to_owned(),
                            3 => ">=2".to_owned(),
                            _ => format!("^{number}"),
                        };
                        needs.push((format!("p{other}"), req));
                    }
                }
                self.shuffle(&mut needs);
                catalog.versions.push((format!("p{name}"), number, needs));
            }
        }
        if self.below(4) > 0 {
            let before = self.names(count);
            for (name, number) in by_trying(&catalog, &before, false).unwrap_or_default() {
                let mut all = catalog.versions.iter();
                let found = all.find(|v| v.0 == name && v.1 == number).unwrap();
                let here = (number, self.below(12) == 0, found.2.clone());
                catalog.installed.insert(name, here);
            }
        }
        let mut asked = self.names(count);
        if asked.is_empty() {
            asked.push(format!("p{}", self.below(count)));
        }
        (catalog, asked, self.below(2) == 0)
    }
}

fn decided(
    catalog: &Catalog,
    asked: &[String],
    upgrade: bool,
) -> Result<BTreeMap<String, u64>, Failure<String>> {
    let one = |name: &String| Request {
        name: name.clone(),
        req: None,
        mode: if upgrade {
            Mode::Upgrade
        } else {
            Mode::Install
        },
    };
    let requests: Vec<Request> = asked.iter().map(one).collect();
    let resolution = resolve(catalog, &requests, true)?;
    let all = resolution.decisions.into_iter();
    Ok(all.map(|d| (d.name, d.version.major)).collect())
}

#[test]
fn what_exists_is_found_and_nothing_else() {
    let mut random = Random(0x9e37_79b9_7f4a_7c15);
    for _ in 0..20_000 {
        let (catalog, asked, upgrade) = random.world();
        let decided = decided(&catalog, &asked, upgrade);
        let exists = by_trying(&catalog, &asked, upgrade);
        assert_eq!(
            decided.is_ok(),
            exists.is_some(),
            "{asked:?}, upgrade: {upgrade}, in {catalog:#?}\ndecided: {decided:?}\nexists: {exists:?}"
        );
    }
}

/// `app` needs `ssl` and `git`; `git` needs a newer `curl`, which needs a newer `ssl`. The `curl`
/// that is installed holds the `ssl` that is: it is replaced first, although nothing said so when
/// `ssl` was looked at.
#[test]
fn a_package_waits_for_the_one_that_holds_it() {
    let needs = |list: &[(&str, &str)]| -> Needs {
        let one = |(name, req): &(&str, &str)| ((*name).to_owned(), (*req).to_owned());
        list.iter().map(one).collect()
    };
    let mut catalog = Catalog::default();
    for (name, number, list) in [
        ("ssl", 1, needs(&[])),
        ("ssl", 3, needs(&[])),
        ("curl", 1, needs(&[("ssl", "^1")])),
        ("curl", 2, needs(&[("ssl", "^3")])),
        ("git", 1, needs(&[("curl", ">=2")])),
        ("app", 1, needs(&[("ssl", ""), ("git", "")])),
        ("new", 1, needs(&[("ssl", "^3")])),
    ] {
        catalog.versions.push((name.to_owned(), number, list));
    }
    let old = needs(&[("ssl", "^1")]);
    catalog
        .installed
        .insert("ssl".to_owned(), (1, false, needs(&[])));
    catalog
        .installed
        .insert("curl".to_owned(), (1, false, old.clone()));
    let asked = ["app".to_owned()];
    let done = decided(&catalog, &asked, false).unwrap();
    assert_eq!((done["ssl"], done["curl"]), (3, 2));
    // Nobody asked for another `curl`: it is not replaced for the needs of another package, and
    // what is in the way is said.
    let said = decided(&catalog, &["new".to_owned()], false).unwrap_err();
    assert!(said.to_string().contains("curl 1"), "{said}");
    // One that is pinned stays.
    catalog.installed.insert("curl".to_owned(), (1, true, old));
    assert!(decided(&catalog, &asked, false).is_err());
}
