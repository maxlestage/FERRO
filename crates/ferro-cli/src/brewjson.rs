//! What Homebrew's own command says with `--json=v1` and `--json=v2`, for the scripts
//! that read it (<https://docs.brew.sh/Querying-Brew>). FERRO's own `--json` says it
//! in its own way.

use ferro_core::homebrew::api::BOTTLES;
use ferro_core::homebrew::cask::CaskEntry;
use ferro_core::homebrew::plan::is_another;
use ferro_core::homebrew::survey::Cask;
use ferro_core::homebrew::version::{compare, split};
use ferro_core::homebrew::{BrewError, BrewFormula, Index, Installed, Lookup, Receipt, Retired};
use ferro_core::{BrewOutdated, CaskOutdated, Elsewhere, Error, Ferro, Kind, look_at_all, today};
use serde_json::{Value, json};

use crate::args::BrewKind;
use crate::{cask, othertap};

/// `brew info --json=v1` (packages only) or `v2`. Without names, all that is installed.
/// Without a catalog, what is known here of what is installed.
pub fn info(
    ferro: &Ferro,
    index: Option<&Index>,
    names: &[String],
    kind: &BrewKind,
    version: &str,
) -> Result<Value, Error> {
    let all = ferro.brew_list()?;
    let (packages, casks) = if names.is_empty() {
        let packages = all.iter().map(|p| p.keg.name.clone());
        let casks = ferro.cask_list()?.into_iter().map(|c| c.token);
        (
            packages.filter(|_| !kind.cask).collect(),
            casks.filter(|_| !kind.formula).collect(),
        )
    } else {
        cask::split(ferro, names, kind)?
    };
    let outdated = match index {
        Some(_) => ferro.brew_outdated()?,
        None => Vec::new(),
    };
    // As the last `outdated` found it: nobody is asked here.
    let elsewhere = ferro.brew_elsewhere(&look_at_all(false))?;
    let is_behind = |kind: Kind, name: &str| {
        let mut newer = elsewhere.newer.iter();
        newer.any(|one| one.kind == kind && one.name == name)
    };
    let tag = ferro.brew_catalog_tag().ok();
    let prefix = ferro.brew_place()?.prefix;
    let prefix = prefix.root().to_string_lossy().into_owned();
    let mut formulae = Vec::new();
    for name in &packages {
        let here = |name: &str| all.iter().find(|p| p.keg.name == name);
        let called = ferro.brew_called(name)?;
        let name = called.as_ref().unwrap_or(name);
        // The catalog has another one under this name.
        let other = here(name).filter(|here| is_another(here));
        let known = match (other, index) {
            (None, Some(index)) => index.resolve(name)?,
            _ => Lookup::Unknown,
        };
        let (formula, installed) = match known {
            Lookup::Formula(formula) | Lookup::Renamed { formula, .. } => {
                let installed = here(name).or_else(|| here(&formula.name));
                (*formula, installed.filter(|here| !is_another(here)))
            }
            // Of another source, or no longer published: what its receipt says.
            Lookup::Cask(_) | Lookup::Unknown => {
                let called = ferro.brew_installed(name)?.map(|p| p.keg.name);
                let Some(installed) = called.and_then(|name| here(&name)) else {
                    // Without a catalog, that is what there is to say.
                    ferro.brew_info(name)?;
                    return Err(BrewError::Missing {
                        name: name.clone(),
                        needed_by: None,
                    }
                    .into());
                };
                let known = match (other, ferro.brew_info(name)) {
                    // As it was described when Homebrew still published it.
                    (None, Ok(info)) => info.formula,
                    (None, Err(_)) => BrewFormula::default(),
                    (Some(_), info) => BrewFormula {
                        dependencies: info?.formula.dependencies,
                        ..BrewFormula::default()
                    },
                };
                let formula = BrewFormula {
                    name: installed.keg.name.clone(),
                    version: installed.keg.version.clone(),
                    ..known
                };
                (formula, Some(installed))
            }
        };
        let old = match other {
            Some(here) => is_behind(Kind::Package, &here.keg.name),
            None => outdated.iter().any(|o| o.name == formula.name),
        };
        let mut said = package(&formula, installed, old);
        if let (Value::Object(said), Some(tag)) = (&mut said, &tag) {
            let published = match other {
                None => index
                    .map(|index| index.as_published(&formula.name))
                    .transpose()?,
                Some(_) => None,
            };
            published
                .unwrap_or_default()
                .add_to(&formula, said, BOTTLES, tag);
            if let Some(service) = said.get_mut("service") {
                placed(service, &prefix);
            }
        }
        formulae.push(said);
    }
    if version == "v1" {
        return Ok(formulae.into());
    }
    let outdated = match casks.is_empty() || index.is_none() {
        true => Vec::new(),
        false => ferro.cask_outdated(false)?,
    };
    let mut entries = Vec::new();
    for name in &casks {
        let info = match ferro.cask_info(name) {
            Ok(info) => info,
            // Nothing is kept of it: what its receipt says.
            Err(error) => {
                let here = ferro.cask_installed(name)?;
                let Some(here) = here.filter(Cask::is_published) else {
                    return Err(error);
                };
                let entry = CaskEntry {
                    token: here.token.clone(),
                    version: here.version.clone().unwrap_or_default(),
                    artifacts: here.artifacts.clone(),
                    ..CaskEntry::default()
                };
                entries.push(application(&entry, Some(&here), false));
                continue;
            }
        };
        let old = match info.from {
            Some(_) => is_behind(Kind::Cask, &info.cask.token),
            None => outdated.iter().any(|o| o.name == info.cask.token),
        };
        let installed = info.installed.as_ref().filter(|_| !info.elsewhere);
        let mut said = application(&info.cask, installed, old);
        if let Some(tap) = othertap::tap(info.from.as_deref()) {
            said["full_token"] = json!(format!("{tap}/{}", info.cask.token));
            said["tap"] = json!(tap);
        }
        entries.push(said);
    }
    Ok(json!({ "formulae": formulae, "casks": entries }))
}

fn package(formula: &BrewFormula, installed: Option<&Installed>, outdated: bool) -> Value {
    let (stable, revision) = split(&formula.version);
    let tap = installed
        .and_then(|i| i.receipt.tap())
        .unwrap_or_else(|| "homebrew/core".to_owned());
    let full_name = match tap.as_str() {
        "homebrew/core" => formula.name.clone(),
        tap => format!("{tap}/{}", formula.name),
    };
    let mut said = json!({
        "name": formula.name,
        "full_name": full_name,
        "tap": tap,
        "oldnames": [],
        "aliases": formula.aliases,
        "versioned_formulae": formula.versioned,
        "desc": formula.description,
        "license": formula.license.as_ref().map(|license| in_spdx(license)),
        "homepage": formula.homepage,
        "versions": {
            "stable": stable,
            "head": null,
            "bottle": formula.bottle.is_some(),
        },
        "revision": revision,
        "version_scheme": formula.version_scheme,
        "keg_only": formula.keg_only.is_some(),
        "keg_only_reason": formula.keg_only.as_ref()
            .map(|reason| json!({ "reason": reason, "explanation": "" })),
        "options": [],
        "build_dependencies": [],
        "dependencies": formula.dependencies,
        "test_dependencies": [],
        "recommended_dependencies": [],
        "optional_dependencies": [],
        "requirements": [],
        "conflicts_with": formula.conflicts.iter().map(|(name, _)| name).collect::<Vec<_>>(),
        "conflicts_with_reasons": formula.conflicts.iter().map(|(_, why)| why).collect::<Vec<_>>(),
        "link_overwrite": formula.link_overwrite,
        "caveats": formula.caveats.as_ref()
            .map(|text| text.replace("$HOMEBREW_CELLAR", "$HOMEBREW_PREFIX/Cellar")),
        "installed": installed.map(kegs).unwrap_or_default(),
        "linked_keg": installed.filter(|i| i.linked).map(|i| &i.keg.version),
        "pinned": installed.is_some_and(|i| i.pinned.is_some()),
        "outdated": outdated,
        "executables": formula.executables,
    });
    retired(
        &mut said,
        "deprecated",
        "deprecation",
        formula.deprecated.as_ref(),
    );
    retired(&mut said, "disabled", "disable", formula.disabled.as_ref());
    said
}

/// The paths of this machine, in place of what the catalog has for them.
fn placed(value: &mut Value, prefix: &str) {
    match value {
        Value::String(text) if text.contains("$HOMEBREW_PREFIX") => {
            *text = text.replace("$HOMEBREW_PREFIX", prefix);
        }
        Value::Array(items) => items.iter_mut().for_each(|item| placed(item, prefix)),
        Value::Object(map) => map.values_mut().for_each(|item| placed(item, prefix)),
        _ => {}
    }
}

/// Every version there, oldest first as Homebrew has them.
fn kegs(installed: &Installed) -> Vec<Value> {
    let rack = installed.keg.path.parent();
    let others = installed.others.iter().filter_map(|version| {
        let receipt = Receipt::read(&rack?.join(version));
        Some((version, receipt.unwrap_or_default()))
    });
    let current = (&installed.keg.version, installed.receipt.clone());
    let mut all: Vec<(&String, Receipt)> = others.chain([current]).collect();
    all.sort_by(|a, b| compare(a.0, b.0));
    let all = all.into_iter().map(|(version, receipt)| {
        let written = receipt.as_value();
        let materials = rack.map(|rack| rack.join(version).join("sbom.spdx.json"));
        json!({
            "sbom": materials.filter(|file| file.is_file()),
            "version": version,
            "used_options": receipt.options(),
            "built_as_bottle": written["built_as_bottle"],
            "poured_from_bottle": written["poured_from_bottle"],
            "time": written["time"],
            "runtime_dependencies": written["runtime_dependencies"],
            "installed_as_dependency": !receipt.on_request(),
            "installed_on_request": receipt.on_request(),
        })
    });
    all.collect()
}

fn application(cask: &CaskEntry, installed: Option<&Cask>, outdated: bool) -> Value {
    let mut said = json!({
        "token": cask.token,
        "full_token": cask.token,
        "old_tokens": cask.old_tokens,
        "tap": "homebrew/cask",
        "name": cask.names,
        "desc": cask.description,
        "homepage": cask.homepage,
        "url": cask.urls.first(),
        "version": cask.version,
        "installed": installed.and_then(|i| i.version.as_ref()),
        "installed_time": installed.and_then(|i| i.time),
        "pinned": installed.is_some_and(|i| i.pinned.is_some()),
        "pinned_version": installed.and_then(|i| i.pinned.as_ref()),
        "outdated": outdated,
        "sha256": cask.sha256.as_deref().unwrap_or("no_check"),
        "artifacts": cask.artifacts,
        "caveats": cask.caveats,
        "depends_on": {
            "formula": cask.depends_on.formulas,
            "cask": cask.depends_on.casks,
        },
        "conflicts_with": match cask.conflicts.is_empty() {
            true => Value::Null,
            false => json!({ "cask": cask.conflicts }),
        },
        "auto_updates": cask.auto_updates.then_some(true),
    });
    retired(
        &mut said,
        "deprecated",
        "deprecation",
        cask.deprecated.as_ref(),
    );
    retired(&mut said, "disabled", "disable", cask.disabled.as_ref());
    said
}

/// Whether it is on its way out, under `state`; since when and why, under names that
/// start with `noun`.
fn retired(said: &mut Value, state: &str, noun: &str, why: Option<&Retired>) {
    said[state] = json!(why.is_some_and(|w| w.date <= today()));
    said[format!("{noun}_date")] = json!(why.map(|w| &w.date));
    said[format!("{noun}_reason")] = json!(why.map(|w| &w.because));
    said[format!("{noun}_replacement_formula")] = json!(why.and_then(|w| w.replacement.as_ref()));
}

/// `brew outdated --json`: only `v2` is left.
pub fn outdated(
    ferro: &Ferro,
    packages: &[BrewOutdated],
    casks: &[CaskOutdated],
    elsewhere: &Elsewhere,
) -> Result<Value, Error> {
    let package = |name: &str, called: String, here: &str, available: &str, pinned: bool| {
        let installed = ferro.brew_installed(name)?;
        let others = installed.iter().flat_map(|i| i.others.iter());
        let mut versions: Vec<&str> = others.map(String::as_str).collect();
        versions.push(here);
        Ok::<_, Error>(json!({
            "name": called,
            "installed_versions": versions,
            "current_version": available,
            "pinned": pinned,
            "pinned_version": installed.as_ref().and_then(|i| i.pinned.as_ref()),
        }))
    };
    let cask = |name: &str, installed: &str, available: &str| {
        json!({
            "name": name,
            "installed_versions": [installed],
            "current_version": available,
        })
    };
    let mut formulae = Vec::new();
    for o in packages {
        let called = o.name.clone();
        formulae.push(package(
            &o.name,
            called,
            &o.installed,
            &o.available,
            o.pinned,
        )?);
    }
    let casks = casks.iter();
    let mut casks: Vec<Value> = casks
        .map(|o| cask(&o.name, &o.installed, &o.available))
        .collect();
    for o in &elsewhere.newer {
        match o.kind {
            // Homebrew says the tap of a package, and not that of an application.
            Kind::Package => {
                let called = o.full_name();
                let row = package(&o.name, called, &o.installed, &o.available, o.pinned)?;
                formulae.push(othertap::with_day(row, o));
            }
            Kind::Cask => {
                let row = cask(&o.name, &o.installed, &o.available);
                casks.push(othertap::with_day(row, o));
            }
        }
    }
    let mut said = json!({ "formulae": formulae, "casks": casks });
    // Homebrew does not have this one: its own command knows how to compare them.
    if !elsewhere.rest.is_empty() {
        said["not_compared"] = othertap::with_rows(Vec::new(), &elsewhere.rest).into();
    }
    Ok(said)
}

/// What has no name of its own there, as Homebrew's command writes it.
fn in_spdx(license: &str) -> String {
    ["public domain", "cannot represent"]
        .iter()
        .fold(license.to_owned(), |license, words| {
            let name = format!("LicenseRef-Homebrew-{}", words.replace(' ', "-"));
            license.replace(words, &name)
        })
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use ferro_core::homebrew::{Keg, Origin};

    use super::*;

    #[test]
    fn a_package_is_said_as_homebrew_does() {
        let formula = BrewFormula {
            name: "tool".to_owned(),
            version: "1.2_3".to_owned(),
            dependencies: vec!["library".to_owned()],
            deprecated: Some(Retired {
                date: "2026-01-01".to_owned(),
                because: "is not maintained".to_owned(),
                replacement: Some("other".to_owned()),
            }),
            disabled: Some(Retired {
                date: "9999-01-01".to_owned(),
                because: "is not maintained".to_owned(),
                replacement: None,
            }),
            ..BrewFormula::default()
        };
        let origin = Origin {
            time: 12,
            ..Origin::default()
        };
        let installed = Installed {
            halfway: false,
            keg: Keg {
                name: "tool".to_owned(),
                version: "1.2_2".to_owned(),
                path: PathBuf::from("/nowhere/Cellar/tool/1.2_2"),
            },
            receipt: Receipt::poured(&formula, &origin),
            linked: true,
            pinned: None,
            others: vec!["1.2_10".to_owned()],
        };
        let said = package(&formula, Some(&installed), true);
        assert_eq!(said["versions"]["stable"], "1.2");
        assert_eq!(
            (&said["revision"], &said["tap"]),
            (&json!(3), &json!("homebrew/core"))
        );
        // Every version there, oldest first.
        assert_eq!(said["installed"][0]["version"], "1.2_2");
        assert_eq!(said["installed"][0]["time"], 12);
        assert_eq!(said["installed"][0]["installed_as_dependency"], true);
        assert_eq!(said["installed"][1]["version"], "1.2_10");
        assert_eq!(said["linked_keg"], "1.2_2");
        assert_eq!(
            (&said["outdated"], &said["pinned"]),
            (&json!(true), &json!(false))
        );
        // Its last day is still to come.
        assert_eq!(
            (&said["deprecated"], &said["disabled"]),
            (&json!(true), &json!(false))
        );
        assert_eq!(said["deprecation_replacement_formula"], "other");
        assert_eq!(said["disable_date"], "9999-01-01");

        let absent = package(&formula, None, false);
        assert_eq!(
            (&absent["installed"], &absent["linked_keg"]),
            (&json!([]), &Value::Null)
        );
    }
}
