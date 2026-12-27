//! What a change would do, before anything is done.

use ferro_core::homebrew::plan::{Mode, Plan as BrewPlan, other_tap};
use ferro_core::homebrew::service::State;
use ferro_core::{
    CaskOptions, CaskPlan, Error, Ferro, InstallOptions, NotCompared, Plan, Target, Unfollowed,
    look_at_all,
};
use ferro_messages::{Card, Change, How, Id, Kind, Reason, Source, Trouble, Want};

use crate::lists::id;
use crate::trouble;

/// A plan, as it is shown and as the engine does it.
#[derive(Clone, PartialEq, Debug)]
pub(crate) struct Planned {
    pub(crate) want: Want,
    /// One after the other.
    pub(crate) parts: Vec<Part>,
    /// What is true of all of them.
    warnings: Vec<String>,
    elsewhere: Vec<Trouble>,
    prefix: Option<String>,
    command: String,
}

/// What the engine does at once.
#[derive(Clone, PartialEq, Debug)]
pub(crate) struct Part {
    pub(crate) act: Act,
    pub(crate) changes: Vec<Change>,
    warnings: Vec<String>,
}

#[derive(Clone, PartialEq, Debug)]
pub(crate) enum Act {
    /// The packages of FERRO's registries.
    Own(Box<Plan>),
    /// Those of Homebrew.
    Packages(Box<BrewPlan>),
    /// Its applications, and the packages they need.
    Applications(Box<CaskPlan>),
    Remove(Id),
    Service {
        id: Id,
        start: bool,
    },
}

/// Why there is no plan.
#[derive(Debug)]
pub(crate) enum Refusal {
    /// The Homebrew in this directory would be followed, and nobody agreed to that.
    Homebrew(String),
    Trouble(Trouble),
    Error(Error),
}

impl From<Error> for Refusal {
    fn from(error: Error) -> Refusal {
        Refusal::Error(error)
    }
}

impl From<Trouble> for Refusal {
    fn from(trouble: Trouble) -> Refusal {
        Refusal::Trouble(trouble)
    }
}

impl Part {
    fn new(act: Act, changes: Vec<Change>, warnings: Vec<String>) -> Part {
        Part {
            act,
            changes,
            warnings,
        }
    }

    /// Whether `other` does nothing that this one, which was shown, does not say.
    pub(crate) fn covers(&self, other: &Part) -> bool {
        std::mem::discriminant(&self.act) == std::mem::discriminant(&other.act)
            && other.changes.iter().all(|c| self.changes.contains(c))
            && other.warnings.iter().all(|w| self.warnings.contains(w))
    }
}

impl Planned {
    pub(crate) fn changes(&self) -> impl Iterator<Item = &Change> {
        self.parts.iter().flat_map(|part| &part.changes)
    }

    pub(crate) fn card(&self, changed: bool) -> Card {
        let mut warnings: Vec<String> = Vec::new();
        let of_parts = self.parts.iter().flat_map(|part| &part.warnings);
        for warning in of_parts.chain(&self.warnings) {
            if !warnings.contains(warning) {
                warnings.push(warning.clone());
            }
        }
        Card {
            want: self.want.clone(),
            changes: self.changes().cloned().collect(),
            prefix: self.prefix.clone(),
            warnings,
            elsewhere: self.elsewhere.clone(),
            command: self.command.clone(),
            changed,
        }
    }
}

/// The options of every application: nothing asks for a password, nor runs a program of its
/// maker. The engine then refuses, before anything is downloaded.
pub(crate) fn options() -> CaskOptions {
    CaskOptions::default()
}

pub(crate) fn prefix(ferro: &Ferro) -> Result<String, Error> {
    Ok(ferro.brew_place()?.prefix.root().display().to_string())
}

/// The Homebrew that is there and that FERRO does not take care of. The engine follows all of
/// it once it installed one of its packages.
pub(crate) fn unfollowed(ferro: &Ferro) -> Result<Option<String>, Error> {
    if !ferro.brew_enabled() || ferro.brew_adopted()? {
        return Ok(None);
    }
    let place = ferro.brew_place()?;
    let theirs = place.homebrew.is_some() && !place.is_private(&ferro.paths().root);
    Ok(theirs.then(|| place.prefix.root().display().to_string()))
}

/// Refuses what would make FERRO follow a Homebrew without anyone having agreed to it.
fn followed(ferro: &Ferro) -> Result<(), Refusal> {
    if !ferro.brew_enabled() {
        return Err(Error::HomebrewDisabled.into());
    }
    match unfollowed(ferro)? {
        Some(prefix) => Err(Refusal::Homebrew(prefix)),
        None => Ok(()),
    }
}

/// What `want` comes to.
pub(crate) fn plan(ferro: &Ferro, want: &Want) -> Result<Planned, Refusal> {
    let mut planned = Planned {
        want: want.clone(),
        parts: Vec::new(),
        warnings: Vec::new(),
        elsewhere: Vec::new(),
        prefix: None,
        command: String::new(),
    };
    match want {
        Want::Install(id) => {
            let target = match id.source {
                Source::Ferro => Some([of_a_registry(&id.name)?]),
                Source::Homebrew => None,
            };
            planned.command = format!("ferro install {}", to_install(ferro, id)?);
            let part = match (&target, id.kind) {
                (Some(target), _) => {
                    let plan = ferro.plan_install(target, InstallOptions::default())?;
                    own(ferro, plan, &id.name, &planned.command)?
                }
                (None, kind) => {
                    followed(ferro)?;
                    for (path, why) in ferro.brew_place()?.passed_over {
                        let path = path.display();
                        let text = format!("the Homebrew of {path} is not used: {why}");
                        planned.warnings.push(text);
                    }
                    planned
                        .warnings
                        .extend(ferro.withdrawn_elsewhere(&id.name, "homebrew"));
                    theirs(ferro, &id.name, kind, Mode::Install, &planned.command)?
                }
            };
            planned.parts.push(part);
        }
        Want::Upgrade(id) => {
            planned.command = format!("ferro upgrade {}", installed(ferro, id)?);
            let part = match (id.source, id.kind) {
                (Source::Ferro, _) => {
                    let plan = ferro.plan_upgrade(std::slice::from_ref(&id.name))?;
                    own(ferro, plan, &id.name, &planned.command)?
                }
                (_, kind) => {
                    // It was when it was shown, and may have been put aside since.
                    followed(ferro)?;
                    theirs(ferro, &id.name, kind, Mode::Upgrade, &planned.command)?
                }
            };
            planned.parts.push(part);
        }
        Want::UpgradeAll => upgrade_all(ferro, &mut planned)?,
        Want::Remove(id) => {
            let (id, version, warnings) = removal(ferro, id)?;
            planned.command = uninstall(ferro, &id)?;
            let change = Change {
                id: id.clone(),
                how: How::Remove { version },
                asked: true,
            };
            let part = Part::new(Act::Remove(id), vec![change], warnings);
            planned.parts.push(part);
        }
        Want::Start(id) | Want::Stop(id) => {
            let start = matches!(want, Want::Start(_));
            let verb = if start { "start" } else { "stop" };
            planned.command = format!("ferro services {verb} {}", installed(ferro, id)?);
            let change = Change {
                id: id.clone(),
                how: if start { How::Start } else { How::Stop },
                asked: true,
            };
            let act = Act::Service {
                id: id.clone(),
                start,
            };
            planned.parts.push(Part::new(act, vec![change], Vec::new()));
        }
    }
    let theirs = |change: &Change| change.id.source == Source::Homebrew;
    if planned.changes().any(theirs) {
        planned.prefix = Some(prefix(ferro)?);
    }
    Ok(planned)
}

/// A package that a registry has. The file of a formula, which can have anything downloaded,
/// is not shown as one: it is for whoever can read it first.
fn of_a_registry(name: &str) -> Result<Target, Refusal> {
    match Target::parse(name)? {
        Target::File(_) => {
            let text = format!("{name} is a file: it is installed with `ferro install`, once read");
            Err(trouble::failed(Some(name), text).into())
        }
        package => Ok(package),
    }
}

/// The name of a package of Homebrew, without its source: `jq` for `homebrew/core/jq`.
fn bare(id: &Id) -> String {
    let name = &id.name;
    match id.source {
        Source::Ferro => name.clone(),
        Source::Homebrew => name.rsplit('/').next().unwrap_or(name).to_owned(),
    }
}

/// What to type for this package, and not another one of this name.
fn to_install(ferro: &Ferro, id: &Id) -> Result<String, Error> {
    let name = &bare(id);
    // Without Homebrew's catalog, it is said in full.
    let taken = ferro.brew_takes(name).unwrap_or_default();
    Ok(match (id.source, id.kind) {
        (Source::Ferro, _) if taken.is_none() => name.clone(),
        (Source::Ferro, _) => match Target::parse(name)? {
            Target::Package(spec) if spec.registry.is_none() => {
                format!("{}/{name}", ferro.registries().find(&spec)?.registry)
            }
            _ => name.clone(),
        },
        (_, Kind::Application) => format!("homebrew/cask/{name}"),
        _ if taken.as_ref() == Some(name) => name.clone(),
        _ => format!("homebrew/{name}"),
    })
}

/// The same for one that is installed.
fn installed(ferro: &Ferro, id: &Id) -> Result<String, Error> {
    let name = &bare(id);
    let tap = match (id.source, id.kind) {
        (Source::Ferro, _) => return Ok(name.clone()),
        (_, Kind::Package) => ferro.brew_installed(name)?.and_then(|p| other_tap(&p)),
        (_, Kind::Application) => ferro
            .cask_installed(name)?
            .and_then(|cask| cask.other_tap().map(str::to_owned)),
    };
    Ok(match (tap, id.kind) {
        (Some(tap), _) => format!("{tap}/{name}"),
        (_, Kind::Application) => format!("homebrew/cask/{name}"),
        _ if ferro.brew_owns(name)?.as_ref() == Some(name) => name.clone(),
        _ => format!("homebrew/{name}"),
    })
}

fn change(id: Id, version: &str, replaces: Option<&String>, asked: bool) -> Change {
    let how = match replaces {
        Some(from) => How::Replace {
            from: from.clone(),
            to: version.to_owned(),
        },
        None => How::Install {
            version: version.to_owned(),
        },
    };
    Change { id, how, asked }
}

fn keep(name: &str, source: Source) -> Change {
    Change {
        id: id(name, source, Kind::Package),
        how: How::Keep,
        asked: true,
    }
}

fn already(name: &str, version: &str) -> String {
    format!("{name} {version} is already installed")
}

fn left_alone(name: &str, version: &str) -> String {
    format!("{name} is pinned at {version}: left alone")
}

/// What a plan says besides what it does.
fn said(plan: &Plan) -> Vec<String> {
    let mut said: Vec<String> = plan.withdrawn.iter().map(|w| w.line()).collect();
    said.extend(Unfollowed::lines(&plan.unfollowed));
    said.extend(plan.notes.iter().cloned());
    for (name, version) in &plan.already_installed {
        if !plan.now_asked.contains(name) {
            said.push(already(name, version));
        }
    }
    said.extend(plan.held.iter().map(|(name, at)| left_alone(name, at)));
    said
}

/// The packages of FERRO's registries. A build is not agreed to here: what it runs is to be
/// read first.
fn own(ferro: &Ferro, plan: Plan, name: &str, command: &str) -> Result<Part, Refusal> {
    let builds: Vec<&str> = plan
        .builds()
        .map(|step| step.formula.package.name.as_str())
        .collect();
    if !builds.is_empty() {
        let are = if builds.len() == 1 { "is" } else { "are" };
        return Err(Trouble {
            reason: Reason::Build,
            name: Some(name.to_owned()),
            text: format!("{} {are} built from source", builds.join(", ")),
            commands: vec![command.to_owned()],
        }
        .into());
    }
    let mut changes = Vec::new();
    let mut warnings = said(&plan);
    for step in &plan.steps {
        let package = &step.formula.package;
        let (name, version) = (package.name.as_str(), package.version.as_str());
        let id = id(name, Source::Ferro, Kind::Package);
        changes.push(change(id, version, step.replaces.as_ref(), step.explicit));
        for text in step.formula.added_texts() {
            warnings.push(format!("{name} adds {text}, written by its formula"));
        }
        let Some(from) = &step.replaces else {
            continue;
        };
        for file in ferro.projects_holding(name, from, version) {
            let file = file.display();
            warnings.push(format!("{name} {from} stays beside it: {file} asks for it"));
        }
    }
    let now = plan.now_asked.iter();
    changes.extend(now.map(|name| keep(name, Source::Ferro)));
    Ok(Part::new(Act::Own(Box::new(plan)), changes, warnings))
}

/// What a plan for Homebrew's packages does, and says.
fn packages(plan: &BrewPlan) -> (Vec<Change>, Vec<String>) {
    let mut changes = Vec::new();
    let mut warnings = plan.warnings.clone();
    for (name, version) in &plan.already {
        if !plan.over.contains(name) && !plan.to_keep.contains(name) {
            warnings.push(already(name, version));
        }
    }
    for step in &plan.steps {
        let formula = &step.formula;
        let id = id(&formula.name, Source::Homebrew, Kind::Package);
        let replaces = step.replaces.as_ref();
        changes.push(change(id, &formula.version, replaces, step.on_request));
        if !step.unlink.is_empty() {
            warnings.push(format!(
                "the commands of {} replace those of {}, which stays",
                formula.name,
                step.unlink.join(", ")
            ));
        }
    }
    let kept = plan.to_keep.iter();
    changes.extend(kept.map(|name| keep(name, Source::Homebrew)));
    (changes, warnings)
}

fn applications(plan: CaskPlan) -> Part {
    let (mut changes, mut warnings) = packages(&plan.packages);
    warnings.extend(plan.warnings.iter().cloned());
    for (name, version) in &plan.already {
        if !plan.over.contains(name) {
            warnings.push(already(name, version));
        }
    }
    for step in &plan.steps {
        let cask = &step.cask;
        let id = id(&cask.token, Source::Homebrew, Kind::Application);
        let replaces = step.replaces.as_ref();
        changes.push(change(id, &cask.version, replaces, step.on_request));
    }
    Part::new(Act::Applications(Box::new(plan)), changes, warnings)
}

/// A package or an application of Homebrew.
fn theirs(
    ferro: &Ferro,
    name: &str,
    kind: Kind,
    mode: Mode,
    command: &str,
) -> Result<Part, Refusal> {
    let names = [name.to_owned()];
    let part = match kind {
        Kind::Package => ferro.brew_plan(&names, mode).map(|plan| {
            let (changes, warnings) = packages(&plan);
            Part::new(Act::Packages(Box::new(plan)), changes, warnings)
        }),
        Kind::Application => ferro.cask_plan(&names, mode, &options()).map(applications),
    };
    part.map_err(|error| refused(error, name, command))
}

/// Why `name` cannot be changed from here.
fn refused(error: Error, name: &str, command: &str) -> Refusal {
    let trouble = trouble::of(&error, Some(name), command);
    match trouble.reason {
        Reason::Failed => Refusal::Error(error),
        _ => Refusal::Trouble(trouble),
    }
}

/// Everything that can be brought up to date from here, FERRO's packages first, then
/// Homebrew's, then the applications; and why the rest cannot.
fn upgrade_all(ferro: &Ferro, planned: &mut Planned) -> Result<(), Refusal> {
    let command = |name: &str| format!("ferro upgrade {name}");
    let plan = ferro.plan_upgrade(&[])?;
    let all = said(&plan);
    let mut outdated = ferro.outdated()?;
    // Why is among what is said.
    outdated.retain(|package| package.pinned.is_none() && !plan.leaves(&package.name));
    match own(ferro, plan, "", "") {
        Ok(part) => planned.parts.push(part),
        Err(Refusal::Trouble(_)) => {
            // Some are built from source: the others do not wait for them. What is said of
            // those that do not change (withdrawn, pinned) is not lost with this plan.
            planned.warnings.extend(all);
            let names = outdated.into_iter();
            let names = names.map(|package| package.name).collect();
            let plan = |names: &[String]| {
                let named = names.join(" ");
                own(ferro, ferro.plan_upgrade(names)?, &named, &command(&named))
            };
            sift(names, plan, planned)?;
        }
        Err(refusal) => return Err(refusal),
    }
    if ferro.brew_adopted()? {
        // Those of them that cannot be are told in its warnings.
        match ferro.brew_plan(&[], Mode::Upgrade) {
            Ok(plan) => {
                let (changes, mut warnings) = packages(&plan);
                // Otherwise it would seem that there is nothing else.
                warnings.extend(ferro.brew_left_old()?);
                let act = Act::Packages(Box::new(plan));
                planned.parts.push(Part::new(act, changes, warnings));
            }
            Err(error) => {
                let text = trouble::text(&error);
                let text = format!("the packages of Homebrew: {text}");
                planned.elsewhere.push(trouble::failed(None, text));
            }
        }
        if !ferro.cask_list()?.is_empty() {
            applications_outdated(ferro, planned)?;
        }
        let elsewhere = ferro.brew_elsewhere(&look_at_all(true))?;
        let newer = elsewhere.newer.iter();
        let newer = newer.map(|one| format!("{}: {}", one.name, one.told()));
        planned.warnings.extend(newer);
        planned.warnings.extend(elsewhere.notes);
        let (theirs, others) = NotCompared::told(&elsewhere.rest);
        let theirs = theirs.map(|names| format!("{names}, from other sources than Homebrew's own"));
        let rest = theirs.into_iter().chain(others);
        let rest = rest.map(|names| format!("not compared: {names}"));
        planned.warnings.extend(rest);
    }
    planned
        .parts
        .retain(|part| !part.changes.is_empty() || !part.warnings.is_empty());
    planned.command = "ferro upgrade".to_owned();
    if !planned.elsewhere.is_empty() {
        // Without those that are left out here.
        let asked: Vec<String> = planned
            .changes()
            .filter(|c| c.asked || matches!(c.how, How::Replace { .. }))
            .map(|c| installed(ferro, &c.id))
            .collect::<Result<_, _>>()?;
        planned.command = command(&asked.join(" "));
    }
    Ok(())
}

fn applications_outdated(ferro: &Ferro, planned: &mut Planned) -> Result<(), Refusal> {
    let outdated = match ferro.cask_outdated(false) {
        Ok(outdated) => outdated,
        Err(error) => {
            let text = trouble::text(&error);
            let text = format!("the applications of Homebrew: {text}");
            planned.elsewhere.push(trouble::failed(None, text));
            return Ok(());
        }
    };
    let mut names = Vec::new();
    for cask in outdated {
        match cask.pinned {
            true => planned
                .warnings
                .push(left_alone(&cask.name, &cask.installed)),
            false => names.push(cask.name),
        }
    }
    let plan = |names: &[String]| {
        let plan = ferro.cask_plan(names, Mode::Upgrade, &options());
        plan.map(applications).map_err(|error| {
            let command = format!("ferro upgrade homebrew/cask/{}", names.join(" "));
            trouble::of(&error, names.first().map(String::as_str), &command).into()
        })
    };
    sift(names, plan, planned)
}

/// Plans what can be of `names`: what is refused is told, and does not keep the rest away.
fn sift(
    names: Vec<String>,
    plan: impl Fn(&[String]) -> Result<Part, Refusal>,
    planned: &mut Planned,
) -> Result<(), Refusal> {
    if names.is_empty() {
        return Ok(());
    }
    if let Ok(part) = plan(&names) {
        planned.parts.push(part);
        return Ok(());
    }
    let mut good = Vec::new();
    for name in names {
        match plan(std::slice::from_ref(&name)) {
            Ok(_) => good.push(name),
            Err(Refusal::Trouble(trouble)) => planned.elsewhere.push(trouble),
            Err(Refusal::Error(error)) => {
                let trouble = trouble::failed(Some(&name), trouble::text(&error));
                planned.elsewhere.push(trouble);
            }
            Err(refusal) => return Err(refusal),
        }
    }
    if !good.is_empty() {
        planned.parts.push(plan(&good)?);
    }
    Ok(())
}

fn uninstall(ferro: &Ferro, id: &Id) -> Result<String, Error> {
    Ok(format!("ferro uninstall {}", installed(ferro, id)?))
}

/// What is removed when `id` is: under its own name, that `id` can call otherwise, its
/// version, and what there is to say.
fn removal(ferro: &Ferro, id: &Id) -> Result<(Id, String, Vec<String>), Refusal> {
    let name = &id.name;
    let mut warnings = Vec::new();
    let stopped = || "its service is stopped".to_owned();
    let missing = || trouble::failed(Some(name), format!("{name} is not installed"));
    let needed = |by: &[String]| {
        let by = by.join(", ");
        trouble::failed(
            Some(name),
            format!("{name} is needed by {by}: remove what needs it first"),
        )
    };
    let called = |name: String| Id { name, ..id.clone() };
    let (found, version) = match (id.source, id.kind) {
        (Source::Ferro, _) => {
            let (Some(package), kept) = ferro.versions(name)? else {
                return Err(missing().into());
            };
            let by = ferro.why(name)?.needed_by;
            if !by.is_empty() {
                return Err(needed(&by).into());
            }
            if !kept.is_empty() {
                let versions: Vec<String> = kept.into_iter().map(|p| p.version).collect();
                let mut trouble = trouble::failed(
                    Some(name),
                    format!("other versions of {name} are kept beside it: they are removed first",),
                );
                let commands = versions
                    .iter()
                    .map(|v| format!("ferro uninstall {name}@{v}"));
                trouble.commands = commands.collect();
                return Err(trouble.into());
            }
            let services = ferro.services()?;
            if services
                .iter()
                .any(|s| s.package == *name && s.state != "stopped")
            {
                warnings.push(stopped());
            }
            (id.clone(), package.version)
        }
        (_, Kind::Package) => match ferro.brew_removal(std::slice::from_ref(name), false) {
            Ok(packages) => {
                let package = packages.into_iter().next().ok_or_else(missing)?;
                let services = ferro.brew_services()?;
                let mut services = services.iter().filter(|s| s.name == package.keg.name);
                if services.any(|s| s.state != State::NotRegistered) {
                    warnings.push(stopped());
                }
                if !package.others.is_empty() {
                    let others = package.others.join(", ");
                    warnings.push(format!("its older versions go too: {others}"));
                }
                (called(package.keg.name), package.keg.version)
            }
            Err(Error::BrewNeeded { needed_by, .. }) => return Err(needed(&needed_by).into()),
            Err(error) => return Err(error.into()),
        },
        _ => {
            let cask = ferro.cask_installed(name)?.ok_or_else(missing)?;
            // What would need the administrator, or a program of its maker, is known now.
            let can = ferro.cask_can_go(name, &options());
            let found = called(cask.token);
            if let Err(error) = can {
                return Err(refused(error, &found.name, &uninstall(ferro, &found)?));
            }
            (found, cask.version.unwrap_or_default())
        }
    };
    Ok((found, version, warnings))
}

/// Whether a change is in place.
pub(crate) fn is_done(ferro: &Ferro, change: &Change) -> Result<bool, Error> {
    let name = &change.id.name;
    let version = || {
        Ok::<_, Error>(match (change.id.source, change.id.kind) {
            (Source::Ferro, _) => ferro.installed(name)?.map(|package| package.version),
            (_, Kind::Package) => {
                let prefix = ferro.brew_place()?.prefix;
                prefix.installed(name).map(|package| package.keg.version)
            }
            // `installed`, and not under another name.
            _ => {
                let casks = ferro.cask_list()?;
                let cask = casks.into_iter().find(|cask| cask.token == *name);
                cask.map(|cask| cask.version.unwrap_or_default())
            }
        })
    };
    Ok(match &change.how {
        How::Install { version: to } | How::Replace { to, .. } => version()?.as_ref() == Some(to),
        How::Remove { .. } => version()?.is_none(),
        // Asked of what is there: only their failure says that they are not.
        How::Keep | How::Start | How::Stop => true,
    })
}
