//! `ferro graph`: all that is installed and what needs what, FERRO's own packages and
//! those of Homebrew. It is read once, then everything is worked out in memory: the
//! trees of `ferro why`, what is shared, missing, in a circle, on its way out.

use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::fmt::{self, Write as _};

use ferro_brew::api::Retired;
use ferro_brew::survey::Cask;
use ferro_brew::{CaskLookup, Index, Lookup, Prefix};
use ferro_model::{Dependency, InstalledPackage, parse_version};
use serde::Serialize;

use crate::brew::today;
use crate::{Error, Ferro, Tree};

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Source {
    Ferro,
    Homebrew,
}

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    Package,
    /// An application, a font or a command of a vendor (Homebrew).
    Cask,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum RetiredState {
    /// It still installs, but will not for long.
    Deprecated,
    /// It no longer installs.
    Disabled,
    /// Where it came from does not have it any more.
    Gone,
}

/// Why a package is on its way out, as published: FERRO guesses nothing.
#[derive(Clone, PartialEq, Eq, Debug, Serialize)]
pub struct Retirement {
    pub state: RetiredState,
    /// Since when (`2026-12-23`), if it is said.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub since: Option<String>,
    /// The day it will no longer install, when it is only deprecated.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub disabled_on: Option<String>,
    /// What follows "it".
    pub because: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub replacement: Option<String>,
}

impl fmt::Display for Retirement {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self.state {
            RetiredState::Deprecated => "deprecated",
            RetiredState::Disabled => "disabled",
            RetiredState::Gone => "no longer published",
        })?;
        if let Some(since) = &self.since {
            write!(f, " since {since}")?;
        }
        write!(f, ": it {}", self.because)?;
        if let Some(day) = &self.disabled_on {
            write!(f, "; it will no longer install from {day}")?;
        }
        match &self.replacement {
            Some(other) => write!(f, "; {other} replaces it"),
            None => Ok(()),
        }
    }
}

/// A package of the graph.
#[derive(Clone, PartialEq, Eq, Debug, Serialize)]
pub struct GraphPackage {
    /// Its name as the commands take it, which tells the origins apart: `jq`,
    /// `homebrew/jq`, `homebrew/cask/zed`.
    pub id: String,
    pub name: String,
    pub version: Option<String>,
    pub source: Source,
    pub kind: Kind,
    /// The registry it came from, or the source of Homebrew (`homebrew/core`).
    pub registry: Option<String>,
    /// `false`: others need it, and it is not there.
    pub installed: bool,
    /// Asked for by the user, rather than pulled in as a dependency.
    pub explicit: bool,
    pub pinned: bool,
    /// Nothing needs it any more: `ferro autoremove` removes it.
    pub unneeded: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub retired: Option<Retirement>,
}

impl GraphPackage {
    /// The package of this id, not installed.
    fn missing(id: &str) -> GraphPackage {
        let (source, kind, name) = match id.strip_prefix("homebrew/") {
            Some(rest) => match rest.strip_prefix("cask/") {
                Some(token) => (Source::Homebrew, Kind::Cask, token),
                None => (Source::Homebrew, Kind::Package, rest),
            },
            None => (Source::Ferro, Kind::Package, id),
        };
        GraphPackage {
            id: id.to_owned(),
            name: name.to_owned(),
            version: None,
            source,
            kind,
            registry: None,
            installed: false,
            explicit: false,
            pinned: false,
            unneeded: false,
            retired: None,
        }
    }

    /// Where it comes from, when it is not from FERRO's registries.
    pub fn origin(&self) -> Option<&'static str> {
        match (self.source, self.kind) {
            (Source::Ferro, _) => None,
            (Source::Homebrew, Kind::Package) => Some("homebrew"),
            (Source::Homebrew, Kind::Cask) => Some("homebrew cask"),
        }
    }

    /// Its version; `?` when what was written about it is damaged.
    fn shown(&self) -> Option<&str> {
        self.installed
            .then(|| self.version.as_deref().unwrap_or("?"))
    }
}

/// `from` needs `to`.
#[derive(Clone, PartialEq, Eq, PartialOrd, Ord, Debug, Serialize)]
pub struct Link {
    pub from: String,
    pub to: String,
    /// The versions it accepts, when it says so.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub requirement: Option<String>,
    /// Whether the installed version is one of them.
    pub accepted: bool,
}

/// A package several others need.
#[derive(Clone, PartialEq, Eq, Debug, Serialize)]
pub struct Shared {
    pub package: String,
    /// How many need it, directly or through others.
    pub needed_by: usize,
    pub directly: usize,
}

/// A package, and those that need it directly.
#[derive(Clone, PartialEq, Eq, Debug, Serialize)]
pub struct Needed {
    pub package: String,
    pub needed_by: Vec<String>,
}

/// What stands out in a graph.
#[derive(Clone, PartialEq, Eq, Debug, Default, Serialize)]
pub struct Summary {
    /// The most shared first.
    pub shared: Vec<Shared>,
    pub unneeded: Vec<String>,
    /// Packages that need each other: each leads to the next, the last to the first.
    pub cycles: Vec<Vec<String>>,
    pub missing: Vec<Needed>,
    /// Installed at a version that the one that needs them does not accept.
    pub refused: Vec<Link>,
    /// Deprecated, disabled or gone.
    pub retired: Vec<Needed>,
}

#[derive(Clone, PartialEq, Eq, Debug, Default, Serialize)]
pub struct Graph {
    /// By id.
    pub packages: Vec<GraphPackage>,
    pub links: Vec<Link>,
    /// The day Homebrew made the catalog that says what is on its way out; `None`:
    /// it was not needed, or there is none yet.
    pub catalog: Option<String>,
}

/// For each package, those it leads to.
pub(crate) type Ways<'a> = BTreeMap<&'a str, Vec<&'a str>>;

/// All that `start` leads to, itself only if it is in a circle.
pub(crate) fn reach<'a>(start: &str, ways: &Ways<'a>) -> BTreeSet<&'a str> {
    let mut found = BTreeSet::new();
    let mut waiting: Vec<&str> = ways.get(start).cloned().unwrap_or_default();
    while let Some(next) = waiting.pop() {
        if found.insert(next) {
            waiting.extend(ways.get(next).into_iter().flatten());
        }
    }
    found
}

impl Graph {
    pub fn new(mut packages: Vec<GraphPackage>, mut links: Vec<Link>) -> Graph {
        links.sort();
        links.dedup_by(|a, b| a.from == b.from && a.to == b.to);
        let there: BTreeSet<&str> = packages.iter().map(|p| p.id.as_str()).collect();
        let missing: BTreeSet<&str> = links
            .iter()
            .map(|link| link.to.as_str())
            .filter(|to| !there.contains(to))
            .collect();
        let missing: Vec<_> = missing.into_iter().map(GraphPackage::missing).collect();
        packages.extend(missing);
        packages.sort_by(|a, b| a.id.cmp(&b.id));
        Graph {
            packages,
            links,
            catalog: None,
        }
    }

    fn and(mut self, other: Graph) -> Graph {
        self.packages.extend(other.packages);
        self.links.extend(other.links);
        Graph::new(self.packages, self.links)
    }

    pub fn is_empty(&self) -> bool {
        self.packages.is_empty()
    }

    pub fn package(&self, id: &str) -> Option<&GraphPackage> {
        let at = self.packages.binary_search_by(|p| p.id.as_str().cmp(id));
        at.ok().map(|at| &self.packages[at])
    }

    /// What each needs; `reverse`: what needs each.
    pub(crate) fn ways(&self, reverse: bool) -> Ways<'_> {
        let mut ways = Ways::new();
        for link in &self.links {
            let (from, to) = match reverse {
                true => (&link.to, &link.from),
                false => (&link.from, &link.to),
            };
            ways.entry(from).or_default().push(to);
        }
        ways
    }

    /// Only these packages and what they need (`reverse`: what needs them).
    pub fn around(&self, ids: &[String], reverse: bool) -> Graph {
        let ways = self.ways(reverse);
        let mut kept: BTreeSet<&str> = ids.iter().map(String::as_str).collect();
        for id in ids {
            kept.extend(reach(id, &ways));
        }
        let packages = self.packages.iter();
        let links = self.links.iter();
        Graph {
            packages: packages
                .filter(|p| kept.contains(p.id.as_str()))
                .cloned()
                .collect(),
            links: links
                .filter(|l| kept.contains(l.from.as_str()) && kept.contains(l.to.as_str()))
                .cloned()
                .collect(),
            catalog: self.catalog.clone(),
        }
    }

    /// Where to begin for every package to be met: those nothing needs, and one of
    /// each circle nothing leads to. FERRO's own first.
    pub fn roots(&self) -> Vec<&GraphPackage> {
        let (needs, needed_by) = (self.ways(false), self.ways(true));
        let mut met = BTreeSet::new();
        let mut roots = Vec::new();
        for circles in [false, true] {
            for package in &self.packages {
                let id = package.id.as_str();
                let free = !needed_by.contains_key(id);
                if met.contains(id) || !(free || circles) {
                    continue;
                }
                met.insert(id);
                met.extend(reach(id, &needs));
                roots.push(package);
            }
        }
        roots.sort_by(|a, b| (a.source, a.kind, &a.name).cmp(&(b.source, b.kind, &b.name)));
        roots
    }

    /// The tree of what a package needs (`reverse`: of what needs it).
    pub fn tree(&self, id: &str, reverse: bool) -> Tree {
        self.trees(&[id], reverse).remove(0)
    }

    /// The trees of several packages: what one shows is not shown again in the next.
    pub fn trees(&self, ids: &[&str], reverse: bool) -> Vec<Tree> {
        fn grow<'a>(
            graph: &'a Graph,
            id: &'a str,
            ways: &Ways<'a>,
            seen: &mut BTreeSet<&'a str>,
        ) -> Tree {
            let below = ways.get(id).map_or(&[][..], Vec::as_slice);
            let repeated = !seen.insert(id);
            let package = graph.package(id);
            Tree {
                name: package.map_or(id, |p| &p.name).to_owned(),
                version: package.and_then(|p| p.shown()).map(str::to_owned),
                children: match repeated {
                    true => Vec::new(),
                    false => below
                        .iter()
                        .map(|next| grow(graph, next, ways, seen))
                        .collect(),
                },
                repeated: repeated && !below.is_empty(),
            }
        }
        let ways = self.ways(reverse);
        let mut seen = BTreeSet::new();
        ids.iter()
            .map(|id| grow(self, id, &ways, &mut seen))
            .collect()
    }

    pub fn summary(&self) -> Summary {
        let (needs, needed_by) = (self.ways(false), self.ways(true));
        let direct = |id: &str| needed_by.get(id).cloned().unwrap_or_default();
        let owned = |ids: Vec<&str>| ids.into_iter().map(str::to_owned).collect();
        let mut summary = Summary::default();
        let mut circled: BTreeSet<&str> = BTreeSet::new();
        for package in &self.packages {
            let id = package.id.as_str();
            let users = direct(id);
            let needed = || Needed {
                package: id.to_owned(),
                needed_by: owned(users.clone()),
            };
            if !package.installed {
                summary.missing.push(needed());
                continue;
            }
            if package.retired.is_some() {
                summary.retired.push(needed());
            }
            if package.unneeded {
                summary.unneeded.push(id.to_owned());
            }
            if users.len() > 1 {
                let mut all = reach(id, &needed_by);
                all.remove(id);
                summary.shared.push(Shared {
                    package: id.to_owned(),
                    needed_by: all.len(),
                    directly: users.len(),
                });
            }
            if !circled.contains(id)
                && let Some(cycle) = circle(id, &needs)
            {
                circled.extend(cycle.iter().copied());
                summary.cycles.push(owned(cycle));
            }
        }
        // The names decide between equals: they are in order.
        summary
            .shared
            .sort_by_key(|s| std::cmp::Reverse((s.needed_by, s.directly)));
        let refused = self.links.iter().filter(|link| !link.accepted);
        summary.refused = refused.cloned().collect();
        summary
    }

    /// The graph for Graphviz.
    pub fn dot(&self) -> String {
        let mut text = String::from(
            "digraph ferro {\n  rankdir=LR;\n  node [shape=box, style=filled, fontname=\"sans-serif\"];\n",
        );
        for package in &self.packages {
            let mut options = match (package.installed, package.origin()) {
                (false, _) => "style=dashed, color=\"#c62828\"".to_owned(),
                (_, None) => "fillcolor=\"#ffe0c2\"".to_owned(),
                (_, Some("homebrew")) => "fillcolor=\"#e3ebf6\"".to_owned(),
                _ => "shape=component, fillcolor=\"#e5f2e3\"".to_owned(),
            };
            if package.explicit {
                options.push_str(", penwidth=2");
            }
            if package.retired.is_some() {
                options.push_str(", color=\"#c62828\"");
            }
            let lines: Vec<String> = self.label(package).iter().map(|l| dot(l)).collect();
            let label = lines.join("\\n");
            let _ = writeln!(
                text,
                "  \"{}\" [label=\"{label}\", {options}];",
                dot(&package.id)
            );
        }
        for link in &self.links {
            let _ = write!(text, "  \"{}\" -> \"{}\"", dot(&link.from), dot(&link.to));
            let mut options = Vec::new();
            if let Some(requirement) = &link.requirement {
                options.push(format!("label=\"{}\"", dot(requirement)));
            }
            if !link.accepted {
                options.push("color=\"#c62828\"".to_owned());
            }
            if !options.is_empty() {
                let _ = write!(text, " [{}]", options.join(", "));
            }
            text.push_str(";\n");
        }
        text.push_str("}\n");
        text
    }

    /// The graph for Mermaid.
    pub fn mermaid(&self) -> String {
        let mut text = String::from("flowchart LR\n");
        let mut classes: BTreeMap<&str, Vec<String>> = BTreeMap::new();
        for (at, package) in self.packages.iter().enumerate() {
            let label: Vec<String> = self.label(package).iter().map(|l| mermaid(l)).collect();
            let _ = writeln!(text, "  p{at}[\"{}\"]", label.join("<br/>"));
            let class = match (package.installed, package.origin()) {
                (false, _) => "missing",
                (_, None) => "ferro",
                (_, Some("homebrew")) => "homebrew",
                _ => "cask",
            };
            classes.entry(class).or_default().push(format!("p{at}"));
            if package.retired.is_some() {
                classes.entry("retired").or_default().push(format!("p{at}"));
            }
        }
        let place = |id: &str| {
            let at = self.packages.binary_search_by(|p| p.id.as_str().cmp(id));
            at.unwrap_or_default()
        };
        for link in &self.links {
            let arrow = if link.accepted { "-->" } else { "-.->" };
            let label = match &link.requirement {
                Some(requirement) => format!("|\"{}\"|", mermaid(requirement)),
                None => String::new(),
            };
            let (from, to) = (place(&link.from), place(&link.to));
            let _ = writeln!(text, "  p{from} {arrow}{label} p{to}");
        }
        for (class, style) in [
            ("ferro", "fill:#ffe0c2,stroke:#8a5a2b,color:#1d1d1f"),
            ("homebrew", "fill:#e3ebf6,stroke:#4a6289,color:#1d1d1f"),
            ("cask", "fill:#e5f2e3,stroke:#4c7a46,color:#1d1d1f"),
            (
                "missing",
                "fill:#ffffff,stroke:#c62828,stroke-dasharray:4,color:#c62828",
            ),
            ("retired", "stroke:#c62828"),
        ] {
            if let Some(members) = classes.get(class) {
                let _ = writeln!(text, "  classDef {class} {style}");
                let _ = writeln!(text, "  class {} {class}", members.join(","));
            }
        }
        text
    }

    /// What a drawing says of a package.
    fn label(&self, package: &GraphPackage) -> Vec<String> {
        let mut lines = vec![package.name.clone()];
        lines.push(match package.shown() {
            Some(version) => version.to_owned(),
            None => "not installed".to_owned(),
        });
        lines.extend(package.origin().map(str::to_owned));
        if let Some(retired) = &package.retired {
            lines.push(match retired.state {
                RetiredState::Deprecated => "deprecated".to_owned(),
                RetiredState::Disabled => "disabled".to_owned(),
                RetiredState::Gone => "no longer published".to_owned(),
            });
        }
        lines
    }
}

/// The shortest way from `start` back to itself.
fn circle<'a>(start: &'a str, needs: &Ways<'a>) -> Option<Vec<&'a str>> {
    let mut before: BTreeMap<&str, &str> = BTreeMap::new();
    let mut waiting = VecDeque::from([start]);
    while let Some(at) = waiting.pop_front() {
        for &next in needs.get(at).into_iter().flatten() {
            if next == start {
                let mut way = vec![at];
                while let Some(&previous) = way.last().and_then(|last| before.get(last)) {
                    way.push(previous);
                }
                way.reverse();
                return Some(way);
            }
            if !before.contains_key(next) {
                before.insert(next, at);
                waiting.push_back(next);
            }
        }
    }
    None
}

/// `text` in a string of Graphviz.
fn dot(text: &str) -> String {
    let mut out = String::new();
    for c in text.chars() {
        match c {
            '"' | '\\' => out.extend(['\\', c]),
            c if c.is_control() => out.push(' '),
            c => out.push(c),
        }
    }
    out
}

/// `text` in a label of Mermaid, which reads HTML and Markdown there.
fn mermaid(text: &str) -> String {
    let mut out = String::new();
    for c in text.chars() {
        match c {
            c if c.is_alphanumeric() || " .-+@/:,".contains(c) => out.push(c),
            c if c.is_control() => out.push(' '),
            c => {
                let _ = write!(out, "#{};", u32::from(c));
            }
        }
    }
    out
}

/// What the formula of an installed package asks for, as it is written and as it is
/// read; only names when FERRO did not keep the formula.
pub(crate) fn requirements(package: &InstalledPackage) -> Vec<(String, Dependency)> {
    let formula = package.formula.as_deref();
    let formula = formula.and_then(|text| ferro_formula::parse(text, &package.name).ok());
    let wanted = match &formula {
        Some(formula) => &formula.dependencies.packages,
        None => &package.dependencies,
    };
    let read = |text: &String| Some((text.clone(), Dependency::parse(text).ok()?));
    wanted.iter().filter_map(read).collect()
}

/// FERRO's own packages.
pub(crate) fn own(installed: &[InstalledPackage]) -> Graph {
    let versions: BTreeMap<&str, &str> = installed
        .iter()
        .map(|p| (p.name.as_str(), p.version.as_str()))
        .collect();
    let mut packages = Vec::new();
    let mut links = Vec::new();
    for package in installed {
        packages.push(GraphPackage {
            version: Some(package.version.clone()),
            registry: Some(package.registry.clone()),
            installed: true,
            explicit: package.explicit,
            ..GraphPackage::missing(&package.name)
        });
        for (_, wanted) in requirements(package) {
            let name = wanted.name.as_str();
            let version = versions.get(name).and_then(|v| parse_version(v).ok());
            links.push(Link {
                from: package.name.clone(),
                to: name.to_owned(),
                accepted: version.is_none_or(|v| wanted.accepts(&v)),
                requirement: wanted.req.map(|req| req.to_string()),
            });
        }
    }
    Graph::new(packages, links)
}

/// The packages of Homebrew in `prefix`, and these applications.
pub(crate) fn homebrew(prefix: &Prefix, casks: &[Cask]) -> Graph {
    let link = |from: &str, to: String| Link {
        from: from.to_owned(),
        to,
        requirement: None,
        accepted: true,
    };
    // `user/repo/name` is installed as `name`.
    let short = |name: &String| name.rsplit('/').next().unwrap_or(name).to_owned();
    let mut packages = Vec::new();
    let mut links = Vec::new();
    for package in prefix.all() {
        let id = format!("homebrew/{}", package.keg.name);
        for name in prefix.direct_dependencies(&package) {
            links.push(link(&id, format!("homebrew/{name}")));
        }
        let tap = package.receipt.tap();
        packages.push(GraphPackage {
            version: Some(package.keg.version),
            registry: Some(tap.unwrap_or_else(|| "homebrew/core".to_owned())),
            installed: true,
            explicit: package.receipt.on_request(),
            pinned: package.pinned.is_some(),
            ..GraphPackage::missing(&id)
        });
    }
    for cask in casks {
        let id = format!("homebrew/cask/{}", cask.token);
        for name in &cask.direct {
            let name = prefix.current_name(short(name));
            links.push(link(&id, format!("homebrew/{name}")));
        }
        for name in &cask.casks {
            links.push(link(&id, format!("homebrew/cask/{}", short(name))));
        }
        let tap = cask.tap.clone();
        packages.push(GraphPackage {
            version: cask.version.clone(),
            registry: Some(tap.unwrap_or_else(|| "homebrew/cask".to_owned())),
            installed: true,
            explicit: cask.on_request,
            pinned: cask.pinned.is_some(),
            ..GraphPackage::missing(&id)
        });
    }
    Graph::new(packages, links)
}

/// What Homebrew says of a package on its way out, on `today`.
fn leaving(
    deprecated: Option<Retired>,
    disabled: Option<Retired>,
    today: &str,
) -> Option<Retirement> {
    let began = |retired: &Retired| retired.date.as_str() <= today;
    let day = |date: &String| Some(date.clone()).filter(|d| !d.is_empty());
    let (state, since, why, disabled_on) = match (deprecated, disabled) {
        (_, Some(why)) if began(&why) => (RetiredState::Disabled, day(&why.date), why, None),
        (Some(why), disabled) => {
            if !began(&why) {
                return None;
            }
            let last = disabled.and_then(|d| day(&d.date));
            (RetiredState::Deprecated, day(&why.date), why, last)
        }
        (None, Some(why)) => (RetiredState::Deprecated, None, why.clone(), day(&why.date)),
        (None, None) => return None,
    };
    Some(Retirement {
        state,
        since,
        disabled_on,
        because: why.because,
        replacement: why.replacement,
    })
}

fn gone(because: String, replacement: Option<String>) -> Option<Retirement> {
    Some(Retirement {
        state: RetiredState::Gone,
        since: None,
        disabled_on: None,
        because,
        replacement,
    })
}

/// What Homebrew's catalog says of the future of a package.
fn retirement(
    package: &GraphPackage,
    index: &Index,
    today: &str,
) -> Result<Option<Retirement>, Error> {
    let unknown = || gone("is not in Homebrew's catalog any more".to_owned(), None);
    let registry = package.registry.as_deref();
    Ok(match package.kind {
        // Those of another source are not compared with Homebrew's.
        Kind::Package if registry == Some("homebrew/core") => match index.resolve(&package.name)? {
            Lookup::Formula(f) | Lookup::Renamed { formula: f, .. } => {
                leaving(f.deprecated, f.disabled, today)
            }
            Lookup::Cask(token) => gone(
                "is an application for Homebrew now".to_owned(),
                Some(format!("homebrew/cask/{token}")),
            ),
            Lookup::Unknown => unknown(),
        },
        Kind::Cask if registry == Some("homebrew/cask") => {
            match index.resolve_cask(&package.name)? {
                CaskLookup::Cask(cask) | CaskLookup::Renamed { cask, .. } => {
                    leaving(cask.deprecated, cask.disabled, today)
                }
                CaskLookup::Formula(name) => gone(
                    "is a package for Homebrew now".to_owned(),
                    Some(format!("homebrew/{name}")),
                ),
                CaskLookup::Unknown => unknown(),
            }
        }
        _ => None,
    })
}

impl Ferro {
    /// All that is installed and what needs what, without any network. A Homebrew
    /// FERRO does not take care of is left out, unless a package of `named` is its.
    pub fn graph(&self, named: &[String]) -> Result<Graph, Error> {
        let installed = self.db.all_installed()?;
        let mut graph = own(&installed);
        let pins: BTreeSet<String> = self.db.pins()?.into_iter().map(|(name, ..)| name).collect();
        let unneeded = self.plan_autoremove()?.into_iter().map(|p| p.name);
        let mut unneeded: BTreeSet<String> = unneeded.collect();
        for package in &mut graph.packages {
            package.pinned = pins.contains(&package.id);
        }
        // A registry that could not be read says nothing of its packages.
        let known = self.registries.registries();
        for package in &installed {
            if known.iter().any(|(name, _)| *name == package.registry)
                && self.newest(package)?.is_none()
                && let Some(found) = graph.packages.iter_mut().find(|p| p.id == package.name)
            {
                let registry = &package.registry;
                found.retired = gone(
                    format!("has no formula FERRO can use in the registry `{registry}` any more"),
                    None,
                );
            }
        }
        let theirs = |name: &String| graph.package(name).is_none();
        if !self.brew_enabled() || !(self.brew_adopted()? || named.iter().any(theirs)) {
            return Ok(graph.marked(&unneeded));
        }
        let mut homebrew = homebrew(&self.brew_place()?.prefix, &self.cask_list()?);
        if homebrew.is_empty() {
            return Ok(graph.marked(&unneeded));
        }
        let orphans = self.brew_orphans()?.into_iter();
        unneeded.extend(orphans.map(|p| format!("homebrew/{}", p.keg.name)));
        let index = self.brew_known()?;
        if let Some(index) = &index {
            let today = today();
            for package in homebrew.packages.iter_mut().filter(|p| p.installed) {
                package.retired = retirement(package, index, &today)?;
            }
        }
        let mut graph = graph.and(homebrew).marked(&unneeded);
        graph.catalog = index.map(|index| ferro_model::format_date(index.generated_at()));
        Ok(graph)
    }

    /// The id in `graph` of a package given by any of its names.
    pub fn graph_id(&self, graph: &Graph, name: &str) -> Result<String, Error> {
        if graph.package(name).is_some() {
            return Ok(name.to_owned());
        }
        let homebrew = name.strip_prefix("homebrew/");
        if homebrew.is_some() && !self.brew_enabled() {
            return Err(Error::HomebrewDisabled);
        }
        let mut ids = Vec::new();
        if let Some(package) = self.brew_owns(name)? {
            ids.push(format!("homebrew/{package}"));
        }
        let token = homebrew.unwrap_or(name);
        let token = token.strip_prefix("cask/").unwrap_or(token);
        if let Some(cask) = self.cask_installed(token)? {
            ids.push(format!("homebrew/cask/{}", cask.token));
        }
        // One that others need, and that is not there.
        ids.push(format!("homebrew/{name}"));
        let found = ids.into_iter().find(|id| graph.package(id).is_some());
        found.ok_or_else(|| {
            Error::Install(ferro_installer::InstallError::NotInstalled {
                name: name.to_owned(),
            })
        })
    }
}

impl Graph {
    fn marked(mut self, unneeded: &BTreeSet<String>) -> Graph {
        for package in &mut self.packages {
            package.unneeded = unneeded.contains(&package.id);
        }
        self
    }
}

#[cfg(test)]
mod tests;
