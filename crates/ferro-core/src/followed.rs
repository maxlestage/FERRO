//! A package stays with the registry it came from. When that one gives nothing of it any
//! more, FERRO says so, why, and what can be done; it never takes another registry's
//! package of the same name by itself.

use std::collections::BTreeSet;
use std::fmt;

use ferro_model::{Formula, InstalledPackage, PackageName, PackageSpec, TapKind, parse_version};
use ferro_registry::{Found, OFFICIAL_REGISTRY, is_registry};
use serde::Serialize;

use crate::{Error, Ferro, InstallOptions, Target};

/// Why nothing comes any more from the registry of an installed package.
#[derive(Clone, PartialEq, Eq, Debug, Serialize)]
#[serde(rename_all = "snake_case", tag = "why", content = "problem")]
pub enum Lost {
    /// The registry was removed.
    Removed,
    /// It is there and is not used, for this reason. What it has is not known: no other
    /// is suggested in its place.
    Aside(String),
    NotOffered,
}

/// An installed package that no longer gets newer versions.
#[derive(Clone, PartialEq, Eq, Debug, Serialize)]
pub struct Unfollowed {
    pub name: String,
    pub version: String,
    pub registry: String,
    #[serde(flatten)]
    pub lost: Lost,
    /// The registries that have a package of this name.
    pub others: Vec<String>,
}

fn quoted(names: &[String], and: &str) -> String {
    let names: Vec<String> = names.iter().map(|name| format!("`{name}`")).collect();
    names.join(and)
}

/// Why it cannot be installed from its registry, and what can be.
impl fmt::Display for Unfollowed {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let (name, registry) = (&self.name, &self.registry);
        write!(f, "`{name}` was installed from the registry `{registry}`, ")?;
        let again = "it cannot be installed again from there";
        match &self.lost {
            Lost::Removed => write!(f, "which was removed: {again}")?,
            Lost::NotOffered => write!(f, "which no longer offers it: {again}")?,
            Lost::Aside(why) => write!(
                f,
                "which is not used: {why}. It cannot be installed again from there until that is put right"
            )?,
        }
        match self.replacement() {
            Some(replacement) => write!(f, ". {replacement}"),
            None => Ok(()),
        }
    }
}

impl Unfollowed {
    fn replacement(&self) -> Option<String> {
        let (name, other) = (&self.name, self.others.first()?);
        Some(format!(
            "`ferro install --force {other}/{name}` would put the `{name}` of {} in its place",
            quoted(&self.others, " or ")
        ))
    }

    /// Why its files cannot be put back, and what can be done.
    fn not_put_back(&self) -> String {
        let registry = &self.registry;
        let why = match &self.lost {
            Lost::Removed => format!("its registry `{registry}` was removed"),
            Lost::NotOffered => format!("its registry `{registry}` no longer offers it"),
            Lost::Aside(why) => format!("its registry `{registry}` is not used: {why}"),
        };
        match self.replacement() {
            Some(replacement) => format!("{why}. {replacement}"),
            None if matches!(self.lost, Lost::Aside(_)) => why,
            None => format!("{why}: `ferro uninstall {}` removes it", self.name),
        }
    }

    /// What is said of all these packages: a line for each registry and reason.
    pub fn lines(all: &[Unfollowed]) -> Vec<String> {
        let mut groups: Vec<Vec<&Unfollowed>> = Vec::new();
        for one in all {
            let same = |group: &&mut Vec<&Unfollowed>| {
                let first = group[0];
                (&first.registry, &first.lost) == (&one.registry, &one.lost)
                    && first.others.first() == one.others.first()
            };
            match groups.iter_mut().find(same) {
                Some(group) => group.push(one),
                None => groups.push(vec![one]),
            }
        }
        groups.iter().map(|group| Unfollowed::line(group)).collect()
    }

    fn line(group: &[&Unfollowed]) -> String {
        let first = group[0];
        let (alone, registry) = (group.len() == 1, &first.registry);
        let names: Vec<&str> = group.iter().map(|one| one.name.as_str()).collect();
        let their = if alone { "its" } else { "their" };
        let line = format!("{}: ", names.join(", "));
        let line = match &first.lost {
            Lost::Removed => {
                format!("{line}no longer upgraded, {their} registry `{registry}` was removed")
            }
            Lost::NotOffered => format!(
                "{line}no longer upgraded, {their} registry `{registry}` no longer offers {}",
                if alone { "it" } else { "them" }
            ),
            Lost::Aside(why) => {
                format!("{line}not upgraded, {their} registry `{registry}` is not used: {why}")
            }
        };
        let Some(other) = first.others.first() else {
            return line;
        };
        let names: Vec<String> = names.iter().map(|name| format!("{other}/{name}")).collect();
        format!(
            "{line}. `ferro install --force {}` would put {} of `{other}` in {} place",
            names.join(" "),
            if alone { "that" } else { "those" },
            their
        )
    }
}

impl Ferro {
    /// The installed packages whose registry gives nothing of them any more. One installed
    /// from a formula file never had any.
    pub fn unfollowed(&self) -> Result<Vec<Unfollowed>, Error> {
        let mut all = Vec::new();
        for package in self.db.all_installed()? {
            all.extend(self.unfollowed_one(&package)?);
        }
        Ok(all)
    }

    pub(crate) fn unfollowed_one(
        &self,
        package: &InstalledPackage,
    ) -> Result<Option<Unfollowed>, Error> {
        let mut having = self.having(&package.name);
        if package.registry == "file" || having.remove(&package.registry) {
            return Ok(None);
        }
        let lost = self.lost(package)?;
        Ok(Some(Unfollowed {
            name: package.name.clone(),
            version: package.version.clone(),
            registry: package.registry.clone(),
            others: match lost {
                Lost::Aside(_) => Vec::new(),
                _ => having.into_iter().collect(),
            },
            lost,
        }))
    }

    /// The registries in use that have a package `name`.
    fn having(&self, name: &str) -> BTreeSet<String> {
        let all = self.registries.formulas();
        all.filter(|(_, formula)| formula.package.name == name)
            .map(|(registry, _)| registry.to_owned())
            .collect()
    }

    /// Why the registry of a package does not have what is looked for in it.
    fn lost(&self, package: &InstalledPackage) -> Result<Lost, Error> {
        let (name, registry) = (&package.name, &package.registry);
        if registry == OFFICIAL_REGISTRY {
            return Ok(self
                .official_aside(name)
                .map_or(Lost::NotOffered, Lost::Aside));
        }
        let directory = self.paths.registries().join(registry);
        let tap = self.db.tap(registry)?;
        if tap.is_none() && std::fs::symlink_metadata(&directory).is_err() {
            return Ok(Lost::Removed);
        }
        if !is_registry(&directory) {
            return Ok(Lost::Aside(match tap {
                Some(tap) if tap.kind == TapKind::Local => {
                    format!("there is no registry in {} any more", tap.source)
                }
                _ => format!("its files are missing (`ferro update {registry}`)"),
            }));
        }
        let mut used = self.registries.registries().into_iter();
        if !used.any(|(known, _)| known == registry) {
            let problem = match &tap {
                Some(tap) if tap.key.is_some() => match self.check(tap) {
                    Err(Error::Untrusted { problem, .. }) => {
                        format!("it no longer verifies, {problem} (`ferro tap verify {registry}`)")
                    }
                    Err(error) => error.to_string(),
                    Ok(_) => "it could not be read".to_owned(),
                },
                _ => "it is not signed, and security.require_signatures is on".to_owned(),
            };
            return Ok(Lost::Aside(problem));
        }
        // One that is left out alone.
        let place = directory.join("formulas").join(name).display().to_string();
        let left_out = [
            format!("{place}/"),
            format!("{place}.toml"),
            format!("the formula of `{name}`"),
        ];
        let mut problems = self.registries.warnings().iter();
        Ok(
            match problems.any(|w| left_out.iter().any(|text| w.contains(text))) {
                true => Lost::Aside(format!(
                    "its formula of `{name}` cannot be used (`ferro tap info {registry}`)"
                )),
                false => Lost::NotOffered,
            },
        )
    }

    /// The formula a user asks for: of an installed package, the one of the registry it
    /// came from, unless another is named.
    pub(crate) fn find_its(&self, spec: &PackageSpec) -> Result<Found, Error> {
        let installed = self.db.installed(spec.name.as_str())?;
        let Some(package) = installed.filter(|p| spec.registry.is_none() && p.registry != "file")
        else {
            return Ok(self.registries.find(spec)?);
        };
        if let Some(unfollowed) = self.unfollowed_one(&package)? {
            return Err(Error::NoLongerOffered(unfollowed));
        }
        Ok(self.registries.find(&PackageSpec {
            registry: Some(package.registry),
            ..spec.clone()
        })?)
    }

    /// To install a package again: the formula FERRO kept of the installed version, when
    /// what is `offered` has none that answers `spec`. The package was accepted with it from
    /// a registry; one that is not used now, or that signatures are required of, is not got
    /// round this way.
    pub(crate) fn kept_formula(
        &self,
        spec: &PackageSpec,
        offered: &[(String, Formula)],
    ) -> Result<Option<(String, Formula)>, Error> {
        let name = spec.name.as_str();
        let Some(package) = self.db.installed(name)? else {
            return Ok(None);
        };
        let pinned = self.db.pinned(name)?.is_some();
        let answers = |version: &str| match pinned {
            true => version == package.version,
            false => parse_version(version)
                .is_ok_and(|v| spec.version.is_none_or(|wanted| wanted.matches(&v))),
        };
        if offered.iter().any(|(_, f)| answers(&f.package.version)) {
            return Ok(None);
        }
        let registry = &package.registry;
        let unfollowed = self.unfollowed_one(&package)?;
        if registry != "file" {
            let lost = match &unfollowed {
                Some(unfollowed) => unfollowed.lost.clone(),
                None => self.lost(&package)?,
            };
            if matches!(lost, Lost::Aside(_))
                || unfollowed.as_ref().is_some_and(|u| !u.others.is_empty())
            {
                return Err(Error::NoLongerOffered(unfollowed.unwrap_or(Unfollowed {
                    name: name.to_owned(),
                    version: package.version.clone(),
                    registry: registry.clone(),
                    lost,
                    others: Vec::new(),
                })));
            }
            if self.config.security.require_signatures
                && registry != OFFICIAL_REGISTRY
                && package.signed_by.is_none()
            {
                return Err(Error::Policy {
                    name: name.to_owned(),
                    reason: format!(
                        "it came from `{registry}`, which was not signed, and security.require_signatures is on"
                    ),
                });
            }
        }
        let kept = package.formula.as_deref();
        let kept = kept.and_then(|text| ferro_formula::parse(text, name).ok());
        match (kept, unfollowed) {
            (Some(formula), _) if answers(&package.version) => {
                Ok(Some((package.registry, formula)))
            }
            (_, Some(unfollowed)) => Err(Error::NoLongerOffered(unfollowed)),
            _ => Ok(None),
        }
    }

    /// The keys that signed a formula its registry no longer has, as they were recorded with
    /// the package installed from it.
    pub(crate) fn signed_before(&self, registry: &str, formula: &Formula) -> Option<String> {
        let name = formula.package.name.as_str();
        let package = self.db.installed(name).ok()??;
        let version = &formula.package.version;
        let mut all = self.registries.formulas();
        let offered = all.any(|(known, f)| {
            known == registry && f.package.name == name && f.package.version == *version
        });
        let same = package.registry == registry
            && package.formula.as_deref() == Some(&*ferro_formula::to_toml(formula));
        (same && !offered).then_some(package.signed_by).flatten()
    }

    /// What puts the files of an installed package back; `Err`: why nothing does, and what
    /// can be done.
    pub(crate) fn put_back(&self, package: &InstalledPackage) -> Result<String, String> {
        let name = &package.name;
        let force = InstallOptions {
            force: true,
            ..InstallOptions::default()
        };
        let plan = PackageName::new(name)
            .map_err(Error::from)
            .and_then(|name| {
                let spec = PackageSpec {
                    registry: None,
                    name,
                    version: None,
                };
                self.plan_install(&[Target::Package(spec)], force)
            });
        match plan {
            Ok(_) => Ok(format!("`ferro install --force {name}` puts them back")),
            Err(Error::NoLongerOffered(unfollowed)) => Err(unfollowed.not_put_back()),
            Err(error) => Err(error.to_string()),
        }
    }

    /// What a formula needs and cannot have: an installed package that is too old for it,
    /// and that gets nothing newer.
    pub(crate) fn out_of_reach(
        &self,
        formula: &Formula,
    ) -> Result<Option<(String, Unfollowed)>, Error> {
        for text in &formula.dependencies.packages {
            let Ok(wanted) = ferro_model::Dependency::parse(text) else {
                continue;
            };
            if let Some(package) = self.db.installed(wanted.name.as_str())?
                && !parse_version(&package.version).is_ok_and(|v| wanted.accepts(&v))
                && let Some(unfollowed) = self.unfollowed_one(&package)?
            {
                return Ok(Some((
                    format!("it needs {text}, and {unfollowed}"),
                    unfollowed,
                )));
            }
        }
        Ok(None)
    }
}
