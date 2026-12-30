//! A package of another tap in a plan, then in the `Cellar`.

use std::fs;
use std::path::{Path, PathBuf};

use super::{Package, Source, TapFile, Theirs, keg};
use crate::caskroom::container;
use crate::fs::{failed, is_real_dir, remove_any};
use crate::plan::{self, Kept, Mode, Plan, Step, System};
use crate::pour::Linking;
use crate::relocate::Recipe;
use crate::{BrewError, BrewFormula, Installed, leaving};

/// What puts `package`, which `file` describes, in place, once what `kept` says that it needs
/// is there: after the steps of `plan`. `None` when there is nothing to do, as `here` has this
/// version or a later one. `asked`: by its name, not for another one that needs it.
pub fn step(
    package: Package,
    file: TapFile,
    (mode, asked): (Mode, bool),
    kept: Kept,
    system: &System<'_>,
    plan: &Plan,
) -> Result<Option<Step>, BrewError> {
    let Package {
        formula,
        source,
        notes,
    } = package;
    let refused = |reason: String| BrewError::Unavailable {
        name: formula.name.clone(),
        reason,
    };
    let here = system.prefix.installed(&formula.name);
    if let Some(here) = &here {
        let from = plan::other_tap(here);
        if from.as_deref() != Some(&file.tap) {
            let from = match from {
                None if here.receipt.from_file() => "a file".to_owned(),
                from => from.unwrap_or_else(|| "Homebrew's own catalog".to_owned()),
            };
            return Err(refused(format!(
                "one of this name is here, from {from}: `ferro uninstall {}` first",
                formula.name
            )));
        }
        let newer = plan::is_behind(here, &formula.version, formula.version_scheme);
        if !newer && mode != Mode::Reinstall {
            return Ok(None);
        }
        if here.pinned.is_some() && here.keg.version != formula.version {
            return Err(refused(format!(
                "it is pinned at {}: `ferro unpin {}` releases it",
                here.keg.version, formula.name
            )));
        }
    }
    if let Some(error) = refusal(&formula, &source, system) {
        return Err(error);
    }
    let mut linking = match &here {
        Some(here) if here.linked => Linking::Full,
        Some(_) => Linking::OptOnly,
        None if formula.keg_only.is_none() => Linking::Full,
        None => Linking::OptOnly,
    };
    if linking == Linking::Full {
        for (other, why) in &formula.conflicts {
            let other = other.rsplit('/').next().unwrap_or(other);
            let comes = plan.steps.iter().any(|step| step.formula.name == other);
            let is_linked = |other: Installed| other.linked;
            if !comes && !system.prefix.installed(other).is_some_and(is_linked) {
                continue;
            }
            if asked && here.is_none() {
                return Err(refused(format!(
                    "it conflicts with {other}, which is installed ({why}): remove one of them, \
                     or `ferro brew unlink {other}`"
                )));
            }
            linking = Linking::OptOnly;
        }
    }
    let on_request = here.as_ref().map(|here| here.receipt.on_request());
    Ok(Some(Step {
        on_request: match mode {
            Mode::Install => asked || on_request == Some(true),
            _ => on_request.unwrap_or(asked),
        },
        replaces: here
            .map(|here| here.keg.version)
            .filter(|version| *version != formula.version),
        linking,
        unlink: Vec::new(),
        kept: Some(Kept {
            theirs: Some(Box::new(Theirs {
                file,
                source,
                notes,
            })),
            ..kept
        }),
        formula,
    }))
}

/// Why it cannot be installed, or `None`.
pub fn refusal(formula: &BrewFormula, source: &Source, system: &System<'_>) -> Option<BrewError> {
    let refused = |reason: String| {
        Some(BrewError::Unavailable {
            name: formula.name.clone(),
            reason,
        })
    };
    if let Some(disabled) = formula.disabled.as_ref()
        && formula.is_disabled(system.today)
    {
        return refused(leaving::refused(disabled));
    }
    if formula.incompatible {
        return refused("it is for another system or processor".to_owned());
    }
    // Known before anything changes, and not once it is in place.
    let keg = system.prefix.keg(&formula.name, &formula.version);
    let context = crate::steps::Context::new(system.prefix, &keg, system.tag.is_linux());
    if let Err(error) = crate::steps::check_another(&context, &formula.steps) {
        return refused(error.to_string());
    }
    match source {
        Source::Bottle { .. } => Recipe::new(formula, &[], system.prefix, system.tag).err(),
        Source::Archive { .. } => None,
    }
}

/// Makes the package `keg` of the verified `archive`, in the directory of an operation.
pub(crate) fn prepared(
    formula: &BrewFormula,
    theirs: &Theirs,
    archive: &Path,
    directory: &Path,
) -> Result<PathBuf, BrewError> {
    let path = directory
        .join("new")
        .join(&formula.name)
        .join(&formula.version);
    if let Source::Archive {
        file,
        whole,
        actions,
        ..
    } = &theirs.source
    {
        let build = directory.join("build");
        container::unpack(&formula.name, archive, (file, *whole), &build)?;
        keg::make(&formula.name, actions, &build, &path)?;
        remove_any(&build).map_err(failed("remove", &build))?;
    }
    // As in every package Homebrew installs: what it was made by.
    let copies = path.join(".brew");
    let copy = copies.join(format!("{}.rb", formula.name));
    // Never through a link that it came with.
    if !is_real_dir(&path) {
        return Err(BrewError::Bottle {
            name: formula.name.clone(),
            problem: "it does not have its own directory".to_owned(),
        });
    }
    if !is_real_dir(&copies) {
        remove_any(&copies).map_err(failed("replace", &copies))?;
    }
    remove_any(&copy).map_err(failed("replace", &copy))?;
    fs::create_dir_all(&copies).map_err(failed("create", &copies))?;
    fs::write(&copy, &theirs.file.text).map_err(failed("write", &copy))?;
    Ok(path)
}
