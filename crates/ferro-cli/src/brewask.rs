//! What `ferro brew` is asked and only answers: what is installed, what needs what, and what
//! the catalog has. With the options scripts give to `brew`.

use std::cell::RefCell;
use std::collections::{BTreeMap, HashSet};
use std::path::PathBuf;
use std::process::{Command, Stdio};

use ferro_core::homebrew::index::Hit;
use ferro_core::homebrew::look::{Pattern, Where};
use ferro_core::homebrew::plan::is_another;
use ferro_core::homebrew::{BrewError, BrewFormula, Index, Installed, Lookup, Tag};
use ferro_core::{Among, BrewNeeds, Error, Ferro, Kind};
use serde_json::json;

use crate::args::{BrewDeps, BrewKind, BrewListed, BrewUses};
use crate::brew::{as_brew, index_or_receipts, installed_names, names, show_tree, tree_json};
use crate::brewsay;
use crate::cask;
use crate::output::{Output, size};

/// The packages `listed` asks for, in the order it asks for.
pub fn listed(ferro: &Ferro, options: &BrewListed) -> Result<Vec<Installed>, Error> {
    let mut all = ferro.brew_list()?;
    let wanted = |package: &Installed| {
        let receipt = &package.receipt;
        let kinds = [
            (options.on_request, receipt.on_request()),
            (options.not_on_request, !receipt.on_request()),
            (options.poured, receipt.poured_from_bottle()),
            (options.built, !receipt.poured_from_bottle()),
            (options.multiple, !package.others.is_empty()),
        ];
        kinds.iter().all(|(asked, is)| !asked || *is)
    };
    all.retain(wanted);
    if options.by_time {
        // Homebrew goes by the day its directory changed: those that came together too are in
        // the order they came.
        let changed = |package: &Installed| {
            let rack = package.keg.path.parent()?.metadata();
            rack.and_then(|meta| meta.modified()).ok()
        };
        all.sort_by_cached_key(|package| {
            let time = (!as_brew()).then(|| package.receipt.time());
            std::cmp::Reverse((time, changed(package)))
        });
    }
    if options.reversed {
        all.reverse();
    }
    Ok(all)
}

/// The installed packages nothing else needs.
pub fn leaves(
    ferro: &Ferro,
    on_request: bool,
    as_dependency: bool,
    out: &Output,
) -> Result<(), Error> {
    let mut leaves = ferro.brew_leaves()?;
    leaves.retain(|package| match package.receipt.on_request() {
        true => !as_dependency,
        false => !on_request,
    });
    // As Homebrew says it: one from another source with its source.
    let leaves: Vec<String> = leaves.iter().map(Installed::full_name).collect();
    names(&leaves, out);
    Ok(())
}

/// What packages and applications need.
pub fn deps(ferro: &Ferro, options: &BrewDeps, kind: &BrewKind, out: &Output) -> Result<(), Error> {
    let mut asked = options.packages.clone();
    if let Some(file) = &options.brewfile {
        let file = ferro.brewfile(&ferro.brewfile_path(Some(file), false))?;
        if !kind.cask {
            asked.extend(file.formulas.into_iter().map(|entry| entry.name));
        }
        if !kind.formula {
            asked.extend(file.casks.into_iter().map(|entry| entry.token));
        }
        if asked.is_empty() {
            return Ok(());
        }
    }
    let made = Made::of(ferro, options.include_build, options.include_test)?;
    if asked.is_empty() && (options.tree || options.graph) {
        asked = ferro.brew_list()?.into_iter().map(|p| p.keg.name).collect();
        if asked.is_empty() {
            return Ok(());
        }
    }
    if asked.is_empty() {
        return deps_of_all(ferro, made.as_ref(), out);
    }
    if options.graph {
        return graph(ferro, &asked, (kind, options.direct), made.as_ref(), out);
    }
    if options.tree {
        return trees(ferro, &asked, (kind, options.prune), made.as_ref(), out);
    }
    let (packages, casks) = cask::split(ferro, &asked, kind)?;
    let needs_of = |name: &String| match casks.contains(name) {
        true => ferro.cask_needs_of(name),
        false => ferro.brew_needs_of(name),
    };
    // In the order they were named.
    let is_named = |name: &&String| packages.contains(name) || casks.contains(name);
    let named: Vec<&String> = asked.iter().filter(is_named).collect();
    let named = match named.len() == asked.len() {
        true => named,
        // Under another spelling (`homebrew/cask/…`).
        false => packages.iter().chain(&casks).collect(),
    };
    let mut all = named
        .into_iter()
        .map(|name| {
            let needs = needs_of(name)?;
            match &made {
                Some(made) if !casks.contains(name) => made.add_to(needs),
                _ => Ok(needs),
            }
        })
        .collect::<Result<Vec<_>, _>>()?;
    let here = match options.installed || options.missing || options.full_name {
        true => Here::of(ferro)?,
        false => Here::default(),
    };
    for BrewNeeds { direct, all, .. } in &mut all {
        if options.direct {
            all.retain(|name| direct.contains(name));
        }
        if options.installed {
            all.retain(|name| here.names.contains(name));
        }
        if options.missing {
            all.retain(|name| !here.names.contains(name));
        }
    }
    let shown = |mut needed: Vec<String>| {
        if !options.topological {
            needed.sort();
        }
        if options.full_name {
            needed.iter_mut().for_each(|name| here.name_in_full(name));
        }
        needed
    };
    if options.for_each {
        if as_brew() {
            all.sort_by(|a, b| a.name.cmp(&b.name));
        }
        let mut said = serde_json::Map::new();
        for needs in all {
            let needed = shown(needs.all);
            out.line(format!("{}: {}", needs.name, needed.join(" ")).trim_end());
            said.insert(needs.name, json!(needed));
        }
        out.json_only(&said);
        return Ok(());
    }
    let mut all = all.into_iter().map(|needs| needs.all);
    let mut needed = all.next().unwrap_or_default();
    for other in all {
        match options.union {
            true => needed.extend(other),
            false => needed.retain(|name| other.contains(name)),
        }
    }
    let mut seen = HashSet::new();
    needed.retain(|name| seen.insert(name.clone()));
    let needed = shown(needed);
    match &made {
        Some(made) if options.annotate => names(&made.annotated(&needed), out),
        _ => names(&needed, out),
    }
    Ok(())
}

/// What it takes to compile packages, and to test them, besides what they need to run.
struct Made {
    index: Index,
    tag: Tag,
    build: bool,
    test: bool,
    /// What each one that was found is for.
    why: RefCell<BTreeMap<String, For>>,
}

/// What a package is for, to those that name it.
#[derive(Clone, Copy)]
struct For {
    /// To be compiled, for all of them.
    build: bool,
    /// To be tested, for one of them.
    test: bool,
}

impl Made {
    fn of(ferro: &Ferro, build: bool, test: bool) -> Result<Option<Made>, Error> {
        if !build && !test {
            return Ok(None);
        }
        let index = ferro.brew_index()?;
        if index.is_dated() {
            return Err(BrewError::Refused(
                "the catalog here is of an earlier FERRO, and does not say what it takes to \
                 compile a package: `ferro update` brings one that does"
                    .to_owned(),
            )
            .into());
        }
        Ok(Some(Made {
            index,
            tag: ferro.brew_catalog_tag()?,
            build,
            test,
            why: RefCell::default(),
        }))
    }

    /// Those that `formula` names itself, by their real names, and what each is for.
    fn direct(&self, formula: &BrewFormula, test: bool) -> Result<Vec<(String, For)>, Error> {
        let mut all = Vec::new();
        let published = self.index.as_published(&formula.name)?;
        for one in published.names(formula, &self.tag) {
            let why = For {
                build: one.is("build"),
                test: one.is("test"),
            };
            if !one.runs() && !(why.build && self.build) && !(why.test && test) {
                continue;
            }
            let name = match self.index.resolve(&one.name)? {
                Lookup::Formula(found) | Lookup::Renamed { formula: found, .. } => found.name,
                Lookup::Cask(_) | Lookup::Unknown => one.name,
            };
            all.push((name, why));
        }
        Ok(all)
    }

    fn add_to(&self, mut needs: BrewNeeds) -> Result<BrewNeeds, Error> {
        let Some(formula) = self.index.get(&needs.name)? else {
            return Ok(needs);
        };
        needs.direct = self.direct_of(&needs.name, needs.direct, self.test)?;
        let mut seen = HashSet::from([needs.name.clone()]);
        let mut all = Vec::new();
        self.gather(&formula, self.test, &mut seen, &mut all)?;
        needs.all.retain(|name| !seen.contains(name));
        needs.all.extend(all);
        Ok(needs)
    }

    /// Each one after what it takes itself.
    fn gather(
        &self,
        formula: &BrewFormula,
        test: bool,
        seen: &mut HashSet<String>,
        all: &mut Vec<String>,
    ) -> Result<(), Error> {
        for (name, reason) in self.direct(formula, test)? {
            {
                let mut why = self.why.borrow_mut();
                let of_all = why.entry(name.clone()).or_insert(reason);
                of_all.build &= reason.build;
                of_all.test |= reason.test;
            }
            if !seen.insert(name.clone()) {
                continue;
            }
            if let Some(formula) = self.index.get(&name)? {
                // How something else is tested says nothing of this one.
                self.gather(&formula, false, seen, all)?;
            }
            all.push(name);
        }
        Ok(())
    }

    /// `direct`, with what it takes to compile `name` too. `test`: and to test it.
    fn direct_of(&self, name: &str, direct: Vec<String>, test: bool) -> Result<Vec<String>, Error> {
        let Some(formula) = self.index.get(name)? else {
            return Ok(direct);
        };
        let named = self
            .direct(&formula, test)?
            .into_iter()
            .map(|(name, _)| name);
        let mut seen = HashSet::new();
        let all = named.chain(direct);
        Ok(all.filter(|name| seen.insert(name.clone())).collect())
    }

    /// How Homebrew draws that `name` takes `need`, when it is not to run.
    fn drawn(&self, name: &str, need: &str, test: bool) -> Result<&'static str, Error> {
        let Some(formula) = self.index.get(name)? else {
            return Ok("");
        };
        let all = self.direct(&formula, test)?;
        let why = all.iter().find(|(other, _)| other == need);
        Ok(match why.map(|(_, why)| (why.build, why.test)) {
            Some((true, true)) => " [style = dotted, arrowhead = empty] # :build, :test",
            Some((true, false)) => " [style = dotted] # :build",
            Some((false, true)) => " [arrowhead = empty] # :test",
            _ => "",
        })
    }

    fn annotated(&self, names: &[String]) -> Vec<String> {
        let why = self.why.borrow();
        let of = |name: &String| {
            let why = why.get(name);
            let build = why.is_some_and(|why| why.build).then_some(" [build]");
            let test = why.is_some_and(|why| why.test).then_some(" [test]");
            [Some(name.as_str()), build, test]
                .into_iter()
                .flatten()
                .collect()
        };
        names.iter().map(of).collect()
    }

    /// The packages of the catalog that name `wanted` to be compiled or tested.
    fn takers(&self, wanted: &str) -> Result<Vec<String>, Error> {
        let mut found = Vec::new();
        for name in self.index.names()? {
            let Some(formula) = self.index.get(&name)? else {
                continue;
            };
            let named = self.direct(&formula, self.test)?;
            if named
                .iter()
                .any(|(name, why)| (why.build || why.test) && name == wanted)
            {
                found.push(name);
            }
        }
        Ok(found)
    }
}

/// `info` alone: how many packages there are, and their room.
pub fn summary(ferro: &Ferro, out: &Output) -> Result<(), Error> {
    if as_brew() {
        let cellar = ferro.brew_place()?.prefix.cellar().to_path_buf();
        let kegs = ferro.brew_list()?.len();
        let (files, bytes) = brewsay::weight(&cellar);
        let s = if kegs == 1 { "" } else { "s" };
        out.line(&format!(
            "{kegs} keg{s}, {} files, {}",
            brewsay::grouped(files),
            brewsay::size(bytes)
        ));
        return Ok(());
    }
    let (mut kegs, mut bytes) = (0, 0);
    for installed in ferro.brew_list()? {
        kegs += 1 + installed.others.len();
        bytes += ferro.brew_size(&installed.keg.name)?;
    }
    let s = if kegs == 1 { "" } else { "s" };
    out.line(&format!("{kegs} keg{s}, {}", size(bytes)));
    Ok(())
}

/// What is installed, by name.
#[derive(Default)]
struct Here {
    names: HashSet<String>,
    /// Those of other sources, whose full name has their source.
    elsewhere: Vec<(String, String)>,
}

impl Here {
    fn of(ferro: &Ferro) -> Result<Here, Error> {
        let packages = ferro.brew_list()?;
        let elsewhere = packages.iter().filter(|package| is_another(package));
        Ok(Here {
            elsewhere: elsewhere
                .map(|package| (package.keg.name.clone(), package.full_name()))
                .collect(),
            names: packages
                .into_iter()
                .map(|package| package.keg.name)
                .chain(ferro.cask_list()?.into_iter().map(|cask| cask.token))
                .collect(),
        })
    }

    fn name_in_full(&self, name: &mut String) {
        if let Some((_, full)) = self.elsewhere.iter().find(|(short, _)| short == name) {
            name.clone_from(full);
        }
    }
}

/// What each installed package needs.
fn deps_of_all(ferro: &Ferro, made: Option<&Made>, out: &Output) -> Result<(), Error> {
    let mut all = serde_json::Map::new();
    let index = index_or_receipts(ferro, out);
    let here = Here::of(ferro)?;
    for installed in ferro.brew_list()? {
        let mut needs = ferro.brew_needs_now(index.as_ref(), &installed)?;
        let name = installed.keg.name;
        if let Some(made) = made {
            let all = BrewNeeds {
                name: name.clone(),
                direct: Vec::new(),
                all: needs,
            };
            needs = made.add_to(all)?.all;
            needs.retain(|name| here.names.contains(name));
        }
        if made.is_some() || as_brew() {
            needs.sort();
        }
        out.line(&format!("{name}: {}", needs.join(" ")));
        all.insert(name, json!(needs));
    }
    out.json_only(&all);
    Ok(())
}

/// What `name` needs itself, the packages and then the applications; the catalog says the rest.
fn needs_itself(
    ferro: &Ferro,
    name: &str,
    casks: &[String],
    made: Option<&Made>,
) -> Result<(String, Vec<String>, Vec<String>), Error> {
    Ok(match casks.first() {
        Some(cask) => {
            let entry = ferro.cask_info(cask)?.cask;
            (
                entry.token,
                entry.depends_on.formulas,
                entry.depends_on.casks,
            )
        }
        None => {
            let formula = ferro.brew_info(name)?.formula;
            let direct = match made {
                Some(made) => made.direct_of(&formula.name, formula.dependencies, made.test)?,
                None => formula.dependencies,
            };
            (formula.name, direct, Vec::new())
        }
    })
}

/// What needs what, as Graphviz reads it: each package once, before those it needs.
fn graph(
    ferro: &Ferro,
    named: &[String],
    (kind, only_direct): (&BrewKind, bool),
    made: Option<&Made>,
    out: &Output,
) -> Result<(), Error> {
    let index = ferro.brew_index().ok();
    let mut edges: Vec<(String, Vec<String>)> = Vec::new();
    let mut seen = HashSet::new();
    let mut named = named.to_vec();
    if as_brew() {
        named.sort();
    }
    // The next one is the last: those a package needs come before what is beside it.
    let mut next: Vec<(String, bool)> = named.iter().rev().map(|n| (n.clone(), true)).collect();
    while let Some((name, is_named)) = next.pop() {
        let (name, packages, casks) = match is_named {
            true => {
                let (_, casks) = cask::split(ferro, std::slice::from_ref(&name), kind)?;
                needs_itself(ferro, &name, &casks, made)?
            }
            false if seen.contains(&name) => continue,
            false => {
                let direct = crate::brew::dependencies(ferro, index.as_ref(), &name)?;
                let direct = match made {
                    Some(made) => made.direct_of(&name, direct, false)?,
                    None => direct,
                };
                (name, direct, Vec::new())
            }
        };
        if !seen.insert(name.clone()) {
            continue;
        }
        if !only_direct {
            next.extend(casks.iter().rev().map(|name| (name.clone(), true)));
            next.extend(packages.iter().rev().map(|name| (name.clone(), false)));
        }
        edges.push((name, [packages, casks].concat()));
    }
    if out.json {
        let all = edges.into_iter().map(|(name, needs)| (name, json!(needs)));
        out.json(&all.collect::<serde_json::Map<_, _>>());
        return Ok(());
    }
    out.line("digraph {");
    for (name, needs) in &edges {
        for need in needs {
            let why = match made {
                Some(made) => made.drawn(name, need, made.test && named.contains(name))?,
                None => "",
            };
            out.line(&format!("  \"{name}\" -> \"{need}\"{why}"));
        }
    }
    out.line("}");
    out.hint("Graphviz draws it: add `| dot -Tsvg > graph.svg`.");
    Ok(())
}

/// A tree for each of those that are named.
fn trees(
    ferro: &Ferro,
    named: &[String],
    (kind, prune): (&BrewKind, bool),
    made: Option<&Made>,
    out: &Output,
) -> Result<(), Error> {
    let index = ferro.brew_index().ok();
    let mut said = Vec::new();
    for (at, name) in named.iter().enumerate() {
        let (_, casks) = cask::split(ferro, std::slice::from_ref(name), kind)?;
        let (name, direct, casks) = needs_itself(ferro, name, &casks, made)?;
        let needs = |name: &str| match casks.iter().any(|cask| cask == name) {
            true => {
                let needs = ferro.cask_info(name)?.cask.depends_on;
                Ok([needs.formulas, needs.casks].concat())
            }
            false => {
                let direct = crate::brew::dependencies(ferro, index.as_ref(), name)?;
                match made {
                    Some(made) => made.direct_of(name, direct, false),
                    None => Ok(direct),
                }
            }
        };
        let direct = [direct, casks.clone()].concat();
        if out.json {
            said.push(tree_json(&needs, &name, &direct, &mut Vec::new())?);
        } else {
            if at > 0 {
                out.line("");
            }
            out.line(&name);
            let mut seen = HashSet::from([name.clone()]);
            let mut above = vec![name.clone()];
            let seen = prune.then_some(&mut seen);
            show_tree(&needs, &direct, ("", &mut above), seen, out)?;
            if as_brew() && at + 1 == named.len() {
                out.line("");
            }
        }
    }
    match said.as_slice() {
        [one] => out.json_only(one),
        several => out.json_only(&several),
    }
    Ok(())
}

/// What needs all of those that are named.
pub fn uses(ferro: &Ferro, options: &BrewUses, kind: &BrewKind, out: &Output) -> Result<(), Error> {
    let among = match options {
        BrewUses { missing: true, .. } => Among::NotInstalled,
        BrewUses { all: true, .. } => Among::Catalog,
        BrewUses {
            installed: false, ..
        } if as_brew() => Among::Catalog,
        _ => Among::Installed,
    };
    // `--formula` and `--cask` say which of the answers are wanted.
    let (packages, casks) = cask::split(ferro, &options.packages, &BrewKind::default())?;
    let packages = packages.iter().map(|name| (Kind::Package, name.as_str()));
    let named = packages.chain(casks.iter().map(|name| (Kind::Cask, name.as_str())));
    let made = Made::of(ferro, options.include_build, options.include_test)?;
    let here = match made {
        Some(_) => Here::of(ferro)?,
        None => Here::default(),
    };
    let mut found: Option<Vec<(Kind, String)>> = None;
    for one in named {
        let of_it = ferro.brew_dependents(one, options.recursive, among);
        let mut of_it = match of_it {
            // Homebrew says so, and that nothing uses it: scripts ask it of what is gone.
            Err(Error::Homebrew(error))
                if as_brew() && matches!(*error, BrewError::Missing { .. }) =>
            {
                out.warning(&error.to_string());
                Vec::new()
            }
            of_it => of_it?,
        };
        if as_brew() && among == Among::Installed && !options.recursive {
            // What Homebrew reads in its receipts has what each package needs through others
            // too: only the applications are asked for what they name themselves.
            let through = ferro.brew_dependents(one, true, among)?;
            let through = through.into_iter().filter(|(of, _)| *of == Kind::Package);
            of_it.retain(|(of, _)| *of == Kind::Cask);
            of_it.splice(0..0, through);
        }
        if let (Some(made), (Kind::Package, name)) = (&made, one) {
            let real = made
                .index
                .get(name)?
                .map_or_else(|| name.to_owned(), |f| f.name);
            for taker in made.takers(&real)? {
                let taker = (Kind::Package, taker);
                let is_here = here.names.contains(&taker.1);
                let fits = match among {
                    Among::Catalog => true,
                    Among::Installed => is_here,
                    Among::NotInstalled => !is_here,
                };
                if fits && !of_it.contains(&taker) {
                    of_it.push(taker);
                }
            }
            of_it.sort_by(|a, b| (a.0 != Kind::Package, &a.1).cmp(&(b.0 != Kind::Package, &b.1)));
        }
        found = Some(match found {
            Some(mut found) => {
                found.retain(|node| of_it.contains(node));
                found
            }
            None => of_it,
        });
    }
    let mut found = found.unwrap_or_default();
    found.retain(|(of, _)| match of {
        Kind::Package => !kind.cask,
        Kind::Cask => !kind.formula,
    });
    let found: Vec<String> = found.into_iter().map(|(_, name)| name).collect();
    names(&found, out);
    Ok(())
}

/// The packages, then the applications, whose name or description matches.
pub fn look(
    ferro: &Ferro,
    text: &str,
    at: Where,
    kind: &BrewKind,
) -> Result<(Vec<Hit>, Vec<Hit>), Error> {
    let pattern = Pattern::read(text)?;
    let of = |left_out: bool, kind| match left_out {
        true => Ok(Vec::new()),
        false => ferro.brew_look(&pattern, at, kind),
    };
    Ok((of(kind.cask, Kind::Package)?, of(kind.formula, Kind::Cask)?))
}

/// The same, each with its description, as `brew desc --search` shows it.
pub fn described(
    ferro: &Ferro,
    text: &str,
    at: Where,
    kind: &BrewKind,
    out: &Output,
) -> Result<(), Error> {
    let (packages, casks) = look(ferro, text, at, kind)?;
    if out.json {
        out.json(&crate::brew::hits_json(&packages, &casks));
        return Ok(());
    }
    // As Homebrew's command separates them.
    let parts = [
        ("Formulae", &packages, kind.cask),
        ("Casks", &casks, kind.formula),
    ];
    let parts = parts.iter().filter(|(_, _, left_out)| !left_out);
    for (at, (title, hits, _)) in parts.enumerate() {
        if as_brew() {
            if at > 0 {
                out.line("");
            }
            out.line(&format!("==> {title}"));
        }
        for hit in *hits {
            out.line(&format!("{}: {}", hit.name, hit.description));
        }
    }
    if packages.is_empty() && casks.is_empty() {
        out.hint("No package of Homebrew matches.");
        ferro.brew_misspelt(text).iter().for_each(|m| out.hint(m));
    }
    Ok(())
}

/// The installed packages and applications without all that they need. `hidden`: as if these
/// were not there.
pub fn missing(
    ferro: &Ferro,
    named: &[String],
    hidden: &[String],
    kind: &BrewKind,
    out: &Output,
) -> Result<bool, Error> {
    let mut found = serde_json::Map::new();
    let index = index_or_receipts(ferro, out);
    let packages = ferro.brew_list()?;
    let casks = ferro.cask_list()?;
    // `acme/tools/app` is `app` here.
    let called = |name: &String| {
        let called = ferro.brew_called(name)?.unwrap_or(name.clone());
        Ok(called.rsplit('/').next().unwrap_or_default().to_owned())
    };
    let named = named.iter().map(called);
    let named = named.collect::<Result<Vec<_>, Error>>()?;
    let is_named = |name: &String| named.is_empty() || named.contains(name);
    let is_there = |name: &str| {
        !hidden.iter().any(|hidden| hidden == name)
            && (packages.iter().any(|package| package.keg.name == name)
                || casks.iter().any(|cask| cask.token == name))
    };
    let mut say = |name: &String, mut needed: Vec<String>| {
        needed.retain(|need| !is_there(need));
        if !needed.is_empty() {
            out.line(&format!("{name}: {}", needed.join(" ")));
            found.insert(name.clone(), json!(needed));
        }
    };
    for installed in packages.iter().filter(|_| !kind.cask) {
        if is_named(&installed.keg.name) {
            say(
                &installed.keg.name,
                ferro.brew_needs_now(index.as_ref(), installed)?,
            );
        }
    }
    for cask in casks.iter().filter(|_| !kind.formula) {
        if is_named(&cask.token) {
            say(&cask.token, cask.dependencies.clone());
        }
    }
    out.json_only(&found);
    Ok(!found.is_empty())
}

/// The place that `asked` take on the disk, or all that is installed, the largest first.
pub fn sizes(
    ferro: &Ferro,
    asked: &[String],
    kind: &BrewKind,
    out: &mut Output,
) -> Result<(), Error> {
    let of_all = asked.is_empty();
    let asked = match of_all {
        true => installed_names(ferro, kind)?,
        false => asked.to_vec(),
    };
    let (packages, casks) = cask::split_installed(ferro, &asked, kind)?;
    if as_brew() && !out.json {
        let prefix = ferro.brew_place()?.prefix;
        let weigh = |directory: PathBuf, names: &[String]| {
            let weight = |name: &String| (name.clone(), brewsay::weight(&directory.join(name)).1);
            let mut all: Vec<_> = names.iter().map(weight).collect();
            all.sort_by_key(|(_, bytes)| std::cmp::Reverse(*bytes));
            all
        };
        let cellar = prefix.cellar().to_path_buf();
        brewsay::sizes("Formulae sizes:", &weigh(cellar, &packages), out);
        let caskroom = prefix.root().join("Caskroom");
        brewsay::sizes("Casks sizes:", &weigh(caskroom, &casks), out);
        return Ok(());
    }
    let of = |(name, bytes): (&String, Result<u64, Error>)| Ok((name.clone(), bytes?));
    let packages = packages
        .iter()
        .map(|name| of((name, ferro.brew_size(name))));
    let casks = casks.iter().map(|name| of((name, ferro.cask_size(name))));
    let mut all = packages.chain(casks).collect::<Result<Vec<_>, Error>>()?;
    all.sort_by(|(a, more), (b, less)| less.cmp(more).then_with(|| a.cmp(b)));
    let total: u64 = all.iter().map(|(_, bytes)| bytes).sum();
    if out.json {
        let each = all.iter();
        let each = each.map(|(name, bytes)| json!({ "name": name, "bytes": bytes }));
        out.json(&json!({ "sizes": each.collect::<Vec<_>>(), "total": total }));
        return Ok(());
    }
    if all.len() > 1 {
        all.push(("Total".to_owned(), total));
    }
    let width = all.iter().map(|(name, _)| name.chars().count()).max();
    for (name, bytes) in &all {
        out.line(&format!(
            "{name:<width$}  {:>9}",
            size(*bytes),
            width = width.unwrap_or(0)
        ));
    }
    Ok(())
}

/// What `link` would link, or `unlink` take away when `replace` is not said: `replace`, that
/// what is in the way would leave its place.
pub fn linking(
    ferro: &Ferro,
    asked: &[String],
    replace: Option<bool>,
    out: &mut Output,
) -> Result<(), Error> {
    let mut said = Vec::new();
    for name in asked {
        let preview = ferro.brew_link_preview(name, replace.is_some())?;
        let (links, occupied) = (&preview.links, &preview.occupied);
        let titles = match replace {
            None => ["Would remove:", ""],
            Some(true) => ["Would link:", "Would remove:"],
            Some(false) => ["Would link:", "In the way (`--overwrite` replaces it):"],
        };
        said.push(json!({ "name": name, "links": links, "in_the_way": occupied }));
        if links.is_empty() && occupied.is_empty() {
            let is = if replace.is_some() {
                "linked"
            } else {
                "unlinked"
            };
            out.note(&format!("{name} is {is} already."));
        }
        for (title, places) in titles.iter().zip([links, occupied]) {
            if !places.is_empty() {
                out.line(title);
            }
            for place in places {
                out.line(&place.display().to_string());
            }
        }
    }
    if out.json {
        out.json(&said);
    }
    Ok(())
}

/// `list -l`: the directories of the packages, then of the applications, as `ls -l` lists them.
pub fn long(
    ferro: &Ferro,
    options: &BrewListed,
    kind: &BrewKind,
    out: &Output,
) -> Result<(), Error> {
    let prefix = ferro.brew_place()?.prefix;
    let caskroom = prefix.root().join("Caskroom");
    let mut order = "-l".to_owned();
    order.extend(options.reversed.then_some('r'));
    order.extend(options.by_time.then_some('t'));
    let mut lines = Vec::new();
    for (directory, asked) in [(prefix.cellar(), !kind.cask), (&*caskroom, !kind.formula)] {
        if asked && directory.is_dir() {
            let mut ls = Command::new("ls");
            lines.extend(said(ls.arg(&order).arg(directory))?);
        }
    }
    names(&lines, out);
    Ok(())
}

/// `--prefix --unbrewed`: the files in the prefix that no package put there. What programs
/// write in it themselves is left out, as Homebrew does.
pub fn unbrewed(ferro: &Ferro, out: &Output) -> Result<(), Error> {
    const OF_PROGRAMS: [&str; 26] = [
        "*/.keepme",
        ".github/*",
        "bin/brew",
        "bin/ferro",
        "completions/zsh/_brew",
        "docs/*",
        "lib/gdk-pixbuf-2.0/*",
        "lib/gio/*",
        "lib/node_modules/*",
        "lib/python[23].[0-9]/*",
        "lib/python3.[0-9][0-9]/*",
        "lib/pypy/*",
        "lib/pypy3/*",
        "lib/ruby/gems/[12].*",
        "lib/ruby/site_ruby/[12].*",
        "lib/ruby/vendor_ruby/[12].*",
        "manpages/brew.1",
        "share/pypy/*",
        "share/pypy3/*",
        "share/info/dir",
        "share/man/whatis",
        "share/mime/*",
        "texlive/*",
        "Homebrew/*",
        "*/.DS_Store",
        ".DS_Store",
    ];
    let prefix = ferro.brew_place()?.prefix;
    let mut directories = Vec::new();
    for entry in std::fs::read_dir(prefix.root())
        .into_iter()
        .flatten()
        .flatten()
    {
        let name = entry.file_name().to_string_lossy().into_owned();
        let others = ["Library", "Cellar", "Caskroom", ".git", "etc", "var"];
        if entry.path().is_dir() && !others.contains(&name.as_str()) {
            directories.push(name);
        }
    }
    if directories.is_empty() {
        return Ok(());
    }
    directories.sort();
    let mut find = Command::new("find");
    find.current_dir(prefix.root()).args(directories);
    find.args(["-type", "f"]);
    for path in OF_PROGRAMS {
        find.args(["!", "-path", path]);
    }
    names(&said(&mut find)?, out);
    Ok(())
}

/// The lines that a program of the system answers.
fn said(command: &mut Command) -> Result<Vec<String>, Error> {
    let output = command
        .stdin(Stdio::null())
        .stderr(Stdio::inherit())
        .output();
    let output = output.map_err(|source| Error::Io {
        action: "run",
        path: command.get_program().to_string_lossy().into_owned(),
        source,
    })?;
    let text = String::from_utf8_lossy(&output.stdout);
    Ok(text.lines().map(str::to_owned).collect())
}
