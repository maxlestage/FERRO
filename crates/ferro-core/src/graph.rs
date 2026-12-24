//! `ferro graph`: all that is installed and what needs what, FERRO's own packages and
//! those of Homebrew. It is read once, then everything is worked out in memory: the
//! trees of `ferro why`, what is shared, missing, in a circle, on its way out.

use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::fmt::{self, Write as _};
use std::path::PathBuf;

use ferro_brew::api::Retired;
use ferro_brew::cask::CaskEntry;
use ferro_brew::survey::Cask;
use ferro_brew::{CaskLookup, Index, Installed, Lookup, Prefix, caskroom, plan, valid_name};
use ferro_model::{Dependency, InstalledPackage, parse_version};
use serde::Serialize;

use crate::brew::today;
use crate::{Error, Ferro, Lost, Tree};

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
    /// Its registry withdrew it, and says why.
    Withdrawn,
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
            RetiredState::Withdrawn => "withdrawn",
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
    /// The registry it came from, or the source of Homebrew (`homebrew/core`); `file`
    /// for a formula file, `None` when nothing says it.
    pub registry: Option<String>,
    /// `false`: others need it, and it is not there.
    pub installed: bool,
    /// Asked for by the user, rather than pulled in as a dependency.
    pub explicit: bool,
    pub pinned: bool,
    /// Nothing needs it any more: `ferro autoremove` removes it.
    pub unneeded: bool,
    /// Nothing needs it any more, but `ferro autoremove` leaves it, for this reason.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub stays: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub retired: Option<Retirement>,
    /// An old version kept beside the one in use, which nothing leads to. `ferro graph` has
    /// those of FERRO's own packages that need something, or that were withdrawn.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub beside: bool,
}

/// The id of a version of FERRO's own packages kept beside the one in use: how the commands
/// take it.
pub(crate) fn kept_id(package: &InstalledPackage) -> String {
    format!("{}@{}", package.name, package.version)
}

/// The id of an old version of Homebrew kept beside the package `id`.
pub(crate) fn beside(id: &str, version: &str) -> String {
    format!("{id} {version}")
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
            stays: None,
            retired: None,
            beside: false,
        }
    }

    /// Its name in a sentence: an application can have the same as a package.
    pub(crate) fn called(&self) -> String {
        match self.kind {
            Kind::Package => self.name.clone(),
            Kind::Cask => format!("{} (application)", self.name),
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
    /// Its place among what `from` needs, as written there: trees keep that order.
    #[serde(skip)]
    pub place: usize,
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
    /// Those that stay all the same.
    pub stays: Vec<String>,
    /// Packages that need each other: each leads to the next, the last to the first.
    pub cycles: Vec<Vec<String>>,
    pub missing: Vec<Needed>,
    /// Installed at a version that the one that needs them does not accept.
    pub refused: Vec<Link>,
    /// Deprecated, disabled or gone.
    pub retired: Vec<Needed>,
}

impl Summary {
    /// Only what is about the packages of `part`. What needs them is said in full, those
    /// outside of `part` too.
    pub fn about(mut self, part: &Graph) -> Summary {
        let there = |id: &String| part.package(id).is_some();
        self.shared.retain(|shared| there(&shared.package));
        self.unneeded.retain(there);
        self.stays.retain(there);
        self.cycles.retain(|cycle| cycle.iter().any(there));
        self.missing.retain(|needed| there(&needed.package));
        self.refused.retain(|link| there(&link.to));
        self.retired.retain(|needed| there(&needed.package));
        self
    }
}

#[derive(Clone, PartialEq, Eq, Debug, Default, Serialize)]
pub struct Graph {
    /// By id.
    pub packages: Vec<GraphPackage>,
    pub links: Vec<Link>,
    /// The day Homebrew made the catalog that says what is on its way out; `None`:
    /// it was not needed, or there is none yet.
    pub catalog: Option<String>,
    /// The Homebrews of this machine whose packages are not there, and why.
    #[serde(skip)]
    pub passed_over: Vec<(PathBuf, String)>,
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
        links.sort_by(|a, b| (&a.from, &a.to, a.place).cmp(&(&b.from, &b.to, b.place)));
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
            passed_over: Vec::new(),
        }
    }

    pub(crate) fn and(mut self, other: Graph) -> Graph {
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
        let mut links: Vec<&Link> = self.links.iter().collect();
        links.sort_by_key(|link| (&link.from, link.place));
        for link in links {
            let (from, to) = match reverse {
                true => (&link.to, &link.from),
                false => (&link.from, &link.to),
            };
            ways.entry(from).or_default().push(to);
        }
        ways
    }

    /// The shortest way from each package asked for down to `id`, the shortest first.
    /// `up`: what needs each.
    pub(crate) fn chains<'a>(&self, id: &'a str, up: &Ways<'a>) -> Vec<Vec<&'a str>> {
        let mut below: BTreeMap<&str, &str> = BTreeMap::new();
        let mut waiting = VecDeque::from([id]);
        let mut chains = Vec::new();
        while let Some(at) = waiting.pop_front() {
            if at != id && self.package(at).is_some_and(|p| p.explicit) {
                let mut chain = vec![at];
                while let Some(next) = chain.last().and_then(|last| below.get(last)) {
                    chain.push(next);
                }
                chains.push(chain);
            }
            for &user in up.get(at).into_iter().flatten() {
                if user != id && !below.contains_key(user) {
                    below.insert(user, at);
                    waiting.push_back(user);
                }
            }
        }
        chains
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
            passed_over: self.passed_over.clone(),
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

    /// The tree of what a package needs (`reverse`: of what needs it). `leaves`: also
    /// marks what is there again and has nothing under it.
    pub(crate) fn tree(&self, id: &str, reverse: bool, leaves: bool) -> Tree {
        self.grown(&[id], reverse, leaves).remove(0)
    }

    /// The trees of several packages: what one shows is not shown again in the next.
    pub fn trees(&self, ids: &[&str], reverse: bool) -> Vec<Tree> {
        self.grown(ids, reverse, false)
    }

    fn grown(&self, ids: &[&str], reverse: bool, leaves: bool) -> Vec<Tree> {
        fn grow<'a>(
            graph: &'a Graph,
            id: &'a str,
            ways: &Ways<'a>,
            leaves: bool,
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
                        .map(|next| grow(graph, next, ways, leaves, seen))
                        .collect(),
                },
                repeated: repeated && (leaves || !below.is_empty()),
            }
        }
        let ways = self.ways(reverse);
        let mut seen = BTreeSet::new();
        ids.iter()
            .map(|id| grow(self, id, &ways, leaves, &mut seen))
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
            if package.stays.is_some() {
                summary.stays.push(id.to_owned());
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
                RetiredState::Withdrawn => "withdrawn".to_owned(),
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

fn read(wanted: &[String]) -> Vec<(String, Dependency)> {
    let read = |text: &String| Some((text.clone(), Dependency::parse(text).ok()?));
    wanted.iter().filter_map(read).collect()
}

/// What the formula of an installed package asks for, as it is written and as it is
/// read; `None` when FERRO did not keep the formula.
pub(crate) fn written(package: &InstalledPackage) -> Option<Vec<(String, Dependency)>> {
    let formula = ferro_formula::parse(package.formula.as_deref()?, &package.name).ok()?;
    Some(read(&formula.dependencies.packages))
}

/// The same; only names when FERRO did not keep the formula.
pub(crate) fn requirements(package: &InstalledPackage) -> Vec<(String, Dependency)> {
    written(package).unwrap_or_else(|| read(&package.dependencies))
}

/// FERRO's own packages.
pub(crate) fn own(installed: &[InstalledPackage]) -> Graph {
    own_with(installed, &[])
}

/// The same, with the versions `kept` beside them.
pub(crate) fn own_with(installed: &[InstalledPackage], kept: &[InstalledPackage]) -> Graph {
    let versions: BTreeMap<&str, &str> = installed
        .iter()
        .map(|p| (p.name.as_str(), p.version.as_str()))
        .collect();
    let mut packages = Vec::new();
    let mut links = Vec::new();
    let asked: BTreeMap<&str, bool> = installed
        .iter()
        .map(|p| (p.name.as_str(), p.explicit))
        .collect();
    let all = installed.iter().map(|p| (p.name.clone(), p));
    let kept = kept.iter().map(|p| (kept_id(p), p));
    for (id, package) in all.chain(kept) {
        packages.push(GraphPackage {
            version: Some(package.version.clone()),
            registry: Some(package.registry.clone()),
            installed: true,
            // The one in use says whether it was asked for.
            explicit: *asked
                .get(package.name.as_str())
                .unwrap_or(&package.explicit),
            beside: id != package.name,
            ..GraphPackage::missing(&id)
        });
        for (place, (_, wanted)) in requirements(package).into_iter().enumerate() {
            let name = wanted.name.as_str();
            let version = versions.get(name).and_then(|v| parse_version(v).ok());
            links.push(Link {
                from: id.clone(),
                to: name.to_owned(),
                accepted: version.is_none_or(|v| wanted.accepts(&v)),
                requirement: wanted.req.map(|req| req.to_string()),
                place,
            });
        }
    }
    Graph::new(packages, links)
}

/// How what a package needs is known.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Told {
    /// Its record says what it needs, and what its formula names itself.
    Direct,
    /// Its record, an old one, has all that is needed, without telling: what a package
    /// it needs already leads to is not linked to it.
    All,
    /// Its record does not say: Homebrew's catalog does, for the version published now.
    Published,
    Unknown,
}

/// What a package needs, by id, and whether its formula is known to name each itself.
type Needs = Vec<(String, bool)>;

/// What is installed under each name of Homebrew: the name of a receipt, of the catalog or
/// of a person may be an alias or a former one. Every name goes through here before it is
/// compared with another, or drawn.
pub(crate) struct Names<'a> {
    prefix: &'a Prefix,
    index: Option<&'a Index>,
    packages: BTreeSet<&'a str>,
    casks: BTreeSet<&'a str>,
    /// The former names packages still have here, by those of the catalog.
    former: BTreeMap<String, &'a str>,
}

impl<'a> Names<'a> {
    pub fn new(
        prefix: &'a Prefix,
        index: Option<&'a Index>,
        packages: &'a [Installed],
        casks: &'a [Cask],
    ) -> Result<Names<'a>, Error> {
        let mut names = Names {
            prefix,
            index,
            packages: packages.iter().map(|p| p.keg.name.as_str()).collect(),
            casks: casks.iter().map(|c| c.token.as_str()).collect(),
            former: BTreeMap::new(),
        };
        if let Some(index) = index {
            let known = index.names()?;
            for package in packages.iter().filter(|p| plan::is_published(p)) {
                let name = package.keg.name.as_str();
                if known.binary_search_by(|n| n.as_str().cmp(name)).is_err()
                    && let Lookup::Renamed { formula, .. } = index.resolve(name)?
                {
                    names.former.insert(formula.name, name);
                }
            }
        }
        Ok(names)
    }

    /// The id of the package `name`, which can be `user/repo/name`: the one installed
    /// under any of its names, or else the one of the catalog.
    pub fn package(&self, name: &str) -> Result<String, Error> {
        let id = |name: &str| format!("homebrew/{name}");
        // `user/repo/name` is installed as `name`.
        let short = name.rsplit('/').next().unwrap_or(name);
        let here = self.prefix.current_name(short.to_owned());
        if self.packages.contains(here.as_str()) || !valid_name(short) {
            return Ok(id(&here));
        }
        if let Some(keg) = self.prefix.owner(&self.prefix.opt(short))
            && self.packages.contains(keg.name.as_str())
        {
            return Ok(id(&keg.name));
        }
        // The catalog is about homebrew/core only.
        let foreign = name.contains('/') && !name.starts_with("homebrew/core/");
        let Some(index) = self.index.filter(|_| !foreign) else {
            return Ok(id(&here));
        };
        Ok(match index.resolve(short)? {
            Lookup::Formula(f) | Lookup::Renamed { formula: f, .. } => {
                let there = self.packages.contains(f.name.as_str());
                match self.former.get(&f.name).filter(|_| !there) {
                    Some(former) => id(former),
                    None => id(&f.name),
                }
            }
            Lookup::Cask(token) if self.casks.contains(token.as_str()) => {
                id(&format!("cask/{token}"))
            }
            _ => id(&here),
        })
    }

    /// The same for the cask `name`.
    pub fn cask(&self, name: &str) -> Result<String, Error> {
        let id = |token: &str| format!("homebrew/cask/{token}");
        let short = name.rsplit('/').next().unwrap_or(name);
        let here = caskroom::current_name(self.prefix, short);
        let foreign = name.contains('/') && !name.starts_with("homebrew/cask/");
        let Some(index) = self.index.filter(|_| !foreign) else {
            return Ok(id(&here));
        };
        if self.casks.contains(here.as_str()) {
            return Ok(id(&here));
        }
        Ok(match index.resolve_cask(short)? {
            CaskLookup::Cask(cask) | CaskLookup::Renamed { cask, .. } => {
                let mut called = std::iter::once(&cask.token).chain(&cask.old_tokens);
                let there = called.find(|token| self.casks.contains(token.as_str()));
                id(there.unwrap_or(&cask.token))
            }
            CaskLookup::Formula(name) => {
                let package = self.package(&name)?;
                match self.is_installed(&package) {
                    true => package,
                    false => id(&here),
                }
            }
            CaskLookup::Unknown => id(&here),
        })
    }

    pub fn is_installed(&self, id: &str) -> bool {
        let name = id.strip_prefix("homebrew/").unwrap_or(id);
        match name.strip_prefix("cask/") {
            Some(token) => self.casks.contains(token),
            None => self.packages.contains(name),
        }
    }

    /// The ids of what a package needs, as its receipt has them, and whether its formula
    /// is known to name each itself; `None` when it does not say.
    pub fn needed(&self, package: &Installed) -> Result<Option<Needs>, Error> {
        let Some(needed) = package.receipt.needed() else {
            return Ok(None);
        };
        let ids = needed.into_iter();
        let ids = ids.map(|(name, direct)| Ok((self.package(&name)?, direct)));
        ids.collect::<Result<_, Error>>().map(Some)
    }

    /// The same for a cask: packages, then casks.
    pub fn cask_needed(&self, cask: &Cask) -> Result<Option<Needs>, Error> {
        let Some([packages, casks]) = &cask.needed else {
            return Ok(None);
        };
        let mut ids = Vec::new();
        for (name, direct) in packages {
            ids.push((self.package(name)?, *direct));
        }
        for (name, direct) in casks {
            ids.push((self.cask(name)?, *direct));
        }
        Ok(Some(ids))
    }

    /// What the catalog says a package of Homebrew's own needs.
    fn published(&self, package: &Installed) -> Result<Needs, Error> {
        let name = package.keg.name.as_str();
        let Some(index) = self.index.filter(|_| plan::is_published(package)) else {
            return Ok(Vec::new());
        };
        let formula = match index.resolve(name)? {
            Lookup::Formula(formula) if formula.name == name => formula,
            Lookup::Renamed { formula, .. } => formula,
            _ => return Ok(Vec::new()),
        };
        let needs = formula.dependencies.iter();
        needs.map(|need| Ok((self.package(need)?, true))).collect()
    }

    /// What the catalog says a cask of Homebrew's own needs.
    pub fn cask_published(&self, cask: &Cask) -> Result<Needs, Error> {
        let Some(index) = self.index.filter(|_| cask.is_published()) else {
            return Ok(Vec::new());
        };
        let entry = match index.resolve_cask(&cask.token)? {
            CaskLookup::Cask(entry) | CaskLookup::Renamed { cask: entry, .. } => entry,
            _ => return Ok(Vec::new()),
        };
        Ok(self
            .cask_entry(&entry)?
            .into_iter()
            .map(|id| (id, true))
            .collect())
    }

    /// The ids of what a cask of the catalog needs.
    pub fn cask_entry(&self, entry: &CaskEntry) -> Result<Vec<String>, Error> {
        let mut ids = Vec::new();
        for name in &entry.depends_on.formulas {
            ids.push(self.package(name)?);
        }
        for name in &entry.depends_on.casks {
            ids.push(self.cask(name)?);
        }
        Ok(ids)
    }
}

/// What these packages of Homebrew, and these applications, need: how it is known, by id,
/// and the links. What a receipt says nothing of is taken from the catalog, as
/// `ferro autoremove` does.
pub(crate) fn needs(
    names: &Names<'_>,
    installed: &[(String, &Installed)],
    casks: &[Cask],
) -> Result<(BTreeMap<String, Told>, Vec<Link>), Error> {
    let mut known = BTreeMap::new();
    let mut needs: Vec<(String, Needs)> = Vec::new();
    let mut add = |id: String, said: Option<Needs>, direct: bool, published: Needs| {
        let told = match &said {
            Some(_) if direct => Told::Direct,
            Some(_) => Told::All,
            None if published.is_empty() => Told::Unknown,
            None => Told::Published,
        };
        known.insert(id.clone(), told);
        needs.push((id, said.unwrap_or(published)));
    };
    for (id, package) in installed {
        let said = names.needed(package)?;
        let published = match said {
            Some(_) => Needs::new(),
            None => names.published(package)?,
        };
        add(id.clone(), said, package.receipt.tells_direct(), published);
    }
    for cask in casks {
        let said = names.cask_needed(cask)?;
        let published = match said {
            Some(_) => Needs::new(),
            None => names.cask_published(cask)?,
        };
        let id = format!("homebrew/cask/{}", cask.token);
        add(id, said, cask.tells_direct, published);
    }
    let links = linked(&needs);
    Ok((known, links))
}

/// The versions of these packages kept beside the one in use, each with its own receipt.
pub(crate) fn kept(prefix: &Prefix, installed: &[Installed]) -> Vec<Installed> {
    let kept = installed.iter().flat_map(|package| {
        package.others.iter().map(|version| {
            let keg = prefix.keg(&package.keg.name, version);
            Installed {
                receipt: keg.receipt().unwrap_or_default(),
                keg,
                linked: false,
                pinned: None,
                others: Vec::new(),
            }
        })
    });
    kept.collect()
}

/// These packages, and the versions `kept` beside them, by id.
pub(crate) fn by_id<'a>(
    installed: &'a [Installed],
    kept: &'a [Installed],
) -> Vec<(String, &'a Installed)> {
    let id = |package: &Installed| format!("homebrew/{}", package.keg.name);
    let all = installed.iter().map(|p| (id(p), p));
    all.chain(kept.iter().map(|p| (beside(&id(p), &p.keg.version), p)))
        .collect()
}

/// These packages of Homebrew, the versions `kept` beside them, and these applications.
pub(crate) fn homebrew(
    names: &Names<'_>,
    installed: &[Installed],
    kept: &[Installed],
    casks: &[Cask],
) -> Result<Graph, Error> {
    let mut packages = Vec::new();
    let all = by_id(installed, kept);
    let (_, links) = needs(names, &all, casks)?;
    for (at, (id, package)) in all.iter().enumerate() {
        // The one in use says whether it was asked for.
        let name = &package.keg.name;
        let in_use = match installed.get(at) {
            Some(package) => package,
            None => installed
                .iter()
                .find(|p| p.keg.name == *name)
                .unwrap_or(package),
        };
        packages.push(GraphPackage {
            version: Some(package.keg.version.clone()),
            registry: match package.receipt.from_file() {
                true => Some("file".to_owned()),
                false => package.receipt.tap(),
            },
            installed: true,
            explicit: in_use.receipt.on_request(),
            pinned: package.pinned.is_some(),
            beside: at >= installed.len(),
            ..GraphPackage::missing(id)
        });
    }
    for cask in casks {
        let id = format!("homebrew/cask/{}", cask.token);
        packages.push(GraphPackage {
            version: cask.version.clone(),
            registry: match cask.from_file {
                true => Some("file".to_owned()),
                false => cask.tap.clone(),
            },
            installed: true,
            explicit: cask.on_request,
            pinned: cask.pinned.is_some(),
            ..GraphPackage::missing(&id)
        });
    }
    Ok(Graph::new(packages, links))
}

/// The links of what receipts say. What a formula names by an alias is not said to be
/// named by it, and an old receipt says it of nothing: what no link leads to is needed by
/// the package itself.
fn linked(needs: &[(String, Needs)]) -> Vec<Link> {
    let mut ways = Ways::new();
    for (from, needed) in needs {
        let direct = needed.iter().filter(|(to, direct)| *direct && to != from);
        ways.insert(from, direct.map(|(to, _)| to.as_str()).collect());
    }
    let count: BTreeMap<&str, usize> = needs
        .iter()
        .map(|(id, needed)| (id.as_str(), needed.len()))
        .collect();
    // Those that need the least first: what they lead to is known when others need them.
    let mut order: Vec<_> = needs.iter().collect();
    order.sort_by_key(|(_, needed)| needed.len());
    for (from, needed) in order {
        let mut met = reach(from, &ways);
        let mut left: Vec<&str> = needed.iter().map(|(to, _)| to.as_str()).collect();
        left.retain(|to| to != from && !met.contains(to));
        // Those that need the most first: they lead to others.
        left.sort_by_key(|to| std::cmp::Reverse(count.get(to).copied()));
        for to in left {
            if met.insert(to) {
                met.extend(reach(to, &ways));
                ways.entry(from).or_default().push(to);
            }
        }
    }
    let mut links = Vec::new();
    for (from, needed) in ways {
        links.extend(needed.into_iter().enumerate().map(|(place, to)| Link {
            from: from.to_owned(),
            to: to.to_owned(),
            requirement: None,
            accepted: true,
            place,
        }));
    }
    links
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
    let registry = package.registry.as_deref();
    let ours = match package.kind {
        Kind::Package => "homebrew/core",
        Kind::Cask => "homebrew/cask",
    };
    // What comes from another source, or a file, is another package. When nothing says
    // where it comes from, it is taken for Homebrew's, as for an upgrade; but not to be in
    // its catalog proves nothing then.
    if registry.is_some_and(|registry| registry != ours) {
        return Ok(None);
    }
    let gone = |because: &str, replacement: Option<String>| {
        let gone = gone(because.to_owned(), replacement);
        gone.filter(|_| registry.is_some())
    };
    let unknown = || gone("is not in Homebrew's catalog any more", None);
    Ok(match package.kind {
        Kind::Package => match index.resolve(&package.name)? {
            // An alias leads to another package.
            Lookup::Formula(f) if f.name != package.name => None,
            Lookup::Formula(f) | Lookup::Renamed { formula: f, .. } => {
                leaving(f.deprecated, f.disabled, today)
            }
            Lookup::Cask(token) => gone(
                "is an application for Homebrew now",
                Some(format!("homebrew/cask/{token}")),
            ),
            Lookup::Unknown => unknown(),
        },
        Kind::Cask => match index.resolve_cask(&package.name)? {
            CaskLookup::Cask(cask) | CaskLookup::Renamed { cask, .. } => {
                leaving(cask.deprecated, cask.disabled, today)
            }
            CaskLookup::Formula(name) => gone(
                "is a package for Homebrew now",
                Some(format!("homebrew/{name}")),
            ),
            CaskLookup::Unknown => unknown(),
        },
    })
}

impl Ferro {
    /// All that is installed and what needs what, without any network. A Homebrew
    /// FERRO does not take care of is left out, unless a package of `named` is its.
    pub fn graph(&self, named: &[String]) -> Result<Graph, Error> {
        let installed = self.db.all_installed()?;
        let mut kept = self.db.all_kept()?;
        kept.retain(|p| !p.dependencies.is_empty() || self.withdrawal_of(p).is_some());
        let mut graph = own_with(&installed, &kept);
        let pins: BTreeSet<String> = self.db.pins()?.into_iter().map(|(name, ..)| name).collect();
        let plan = self.plan_autoremove()?;
        let unneeded = plan.removed.into_iter().map(|p| p.name);
        let mut unneeded: BTreeSet<String> = unneeded.collect();
        let mut stays: BTreeMap<String, String> =
            plan.left.into_iter().map(|p| (p.name, p.reason)).collect();
        for package in &mut graph.packages {
            package.pinned = pins.contains(&package.id);
            package.stays = stays.remove(&package.id);
        }
        let there = installed.iter().map(|p| (p.name.clone(), p));
        for (id, package) in there.chain(kept.iter().map(|p| (kept_id(p), p))) {
            if let Some(withdrawal) = self.withdrawal_of(package)
                && let Some(found) = graph.packages.iter_mut().find(|p| p.id == id)
            {
                let (severity, reason) = (withdrawal.severity.as_str(), &withdrawal.reason);
                let instead = withdrawal.instead.as_ref();
                found.retired = Some(Retirement {
                    state: RetiredState::Withdrawn,
                    since: Some(withdrawal.date.clone()),
                    disabled_on: None,
                    because: format!(
                        "is {severity} according to the registry `{}`: \"{reason}\"",
                        package.registry
                    ),
                    replacement: instead.map(|version| format!("{}@{version}", package.name)),
                });
            }
        }
        // A registry that is not used says nothing of its packages. What was withdrawn is not
        // among them.
        for lost in self.unfollowed()? {
            if lost.lost == Lost::NotOffered
                && let Some(found) = graph.packages.iter_mut().find(|p| p.id == lost.name)
            {
                let registry = &lost.registry;
                found.retired = gone(
                    format!("has no formula FERRO can use in the registry `{registry}` any more"),
                    None,
                );
            }
        }
        let theirs = |name: &String| graph.package(name).is_none_or(|p| !p.installed);
        let adopted = self.brew_adopted()?;
        if !self.brew_enabled() {
            return Ok(graph.marked(&unneeded));
        }
        if !(adopted || named.iter().any(theirs)) {
            // Those named are all there.
            if named.is_empty()
                && let Ok(place) = self.brew_place()
            {
                graph.passed_over = self.brew_passed_over(&place, false)?;
            }
            return Ok(graph.marked(&unneeded));
        }
        let place = self.brew_place()?;
        let passed_over = match named.is_empty() {
            true => self.brew_passed_over(&place, true)?,
            false => Vec::new(),
        };
        let prefix = place.prefix;
        let (installed, casks) = (prefix.all(), self.cask_list()?);
        if installed.is_empty() && casks.is_empty() {
            graph.passed_over = passed_over;
            return Ok(graph.marked(&unneeded));
        }
        let index = self.brew_known()?;
        let names = Names::new(&prefix, index.as_ref(), &installed, &casks)?;
        let mut homebrew = homebrew(&names, &installed, &[], &casks)?;
        // `ferro autoremove` leaves a Homebrew alone that FERRO does not take care of.
        if adopted {
            let orphans = self.brew_orphans()?.into_iter();
            unneeded.extend(orphans.map(|p| format!("homebrew/{}", p.keg.name)));
        }
        if let Some(index) = &index {
            let today = today();
            for package in homebrew.packages.iter_mut().filter(|p| p.installed) {
                package.retired = retirement(package, index, &today)?;
            }
        }
        let mut graph = graph.and(homebrew).marked(&unneeded);
        graph.catalog = index.map(|index| ferro_model::format_date(index.generated_at()));
        graph.passed_over = passed_over;
        Ok(graph)
    }

    /// The packages and the applications of the Homebrew FERRO uses, and what needs what.
    pub(crate) fn brew_graph(&self) -> Result<Graph, Error> {
        let prefix = self.brew_place()?.prefix;
        let (installed, casks) = (prefix.all(), self.cask_list()?);
        let index = self.brew_known()?;
        let names = Names::new(&prefix, index.as_ref(), &installed, &casks)?;
        homebrew(&names, &installed, &[], &casks)
    }

    /// The id in `graph` of a package given by any of its names.
    pub fn graph_id(&self, graph: &Graph, name: &str) -> Result<String, Error> {
        let there = |id: &String| graph.package(id).is_some_and(|p| p.installed);
        let own = name.to_owned();
        if there(&own) {
            return Ok(own);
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
        ids.push(own);
        if self.brew_enabled() && valid_name(token) {
            let prefix = self.brew_place()?.prefix;
            let index = self.brew_known()?;
            let (installed, casks) = (prefix.all(), self.cask_list()?);
            let names = Names::new(&prefix, index.as_ref(), &installed, &casks)?;
            ids.extend([names.package(token)?, names.cask(token)?]);
        }
        let found = ids.iter().find(|id| there(id));
        let found = found.or_else(|| ids.iter().find(|id| graph.package(id).is_some()));
        let found = found.cloned();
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
