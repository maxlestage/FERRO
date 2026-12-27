//! The versions a directory asks for (`ferro.toml`, read by `ferro-project`), as the
//! engine provides them: a version that is not installed is installed like any
//! other, as the active one when the package is new, beside the active one
//! otherwise; and an upgrade keeps the versions directories still ask for.

use std::path::PathBuf;

use ferro_model::{InstalledPackage, PackageName, PackageSpec, parse_version};
use ferro_project::Want;

use crate::plan::Asking;
use crate::{Error, Ferro, InstallOptions, Plan, Target};

/// How the version of a package a directory asks for gets there.
#[derive(Clone, PartialEq, Eq, Debug)]
pub enum Provision {
    /// Installed already: the active version, or one kept beside it.
    Present {
        package: Box<InstalledPackage>,
        active: bool,
    },
    /// The package is not installed: an ordinary installation, dependencies first.
    Install(Plan),
    /// Another version is active: this one is installed beside it.
    Beside(Plan),
}

impl Ferro {
    /// What it takes for a version of `name` that answers `want` to be installed:
    /// nothing when one is, from `registry` if it is named (the newest of them is used, one
    /// that was withdrawn only when no other answers), an installation otherwise, of the
    /// newest version the registries have that answers.
    pub fn plan_tool(
        &self,
        registry: Option<&str>,
        name: &str,
        want: &Want,
    ) -> Result<Provision, Error> {
        let name = PackageName::new(name)?;
        let active = self.db.installed(name.as_str())?;
        let kept = self.db.kept_versions(name.as_str())?;
        let here = || {
            let active = active.iter().map(|package| (package, true));
            active.chain(kept.iter().map(|package| (package, false)))
        };
        let present = here()
            .filter(|(package, _)| registry.is_none_or(|named| package.registry == named))
            .filter(|(package, _)| want.accepts(&package.version))
            .max_by_key(|(package, _)| {
                let good = self.withdrawal_of(package).is_none();
                (good, parse_version(&package.version).ok())
            });
        if let Some((package, active)) = present {
            return Ok(Provision::Present {
                package: Box::new(package.clone()),
                active,
            });
        }
        let spec = PackageSpec {
            registry: registry.map(str::to_owned),
            name,
            version: match want {
                Want::Latest => None,
                Want::Version(version) => Some(*version),
            },
        };
        if active.is_none() {
            // A version of this package, whose commands are those the directory runs:
            // `python3.14`, the package of a line, has no `python3`.
            self.policy_usable()?;
            let options = InstallOptions::default();
            let plan = self.install_plan(&[Target::Package(spec)], options, Asking::REALLY)?;
            return Ok(Provision::Install(plan));
        }
        // The exact version the registries give for what was asked.
        let found = self.find_its(&spec, "ferro use")?;
        let version = found.formula.package.version;
        // Only one of each version can be there.
        if let Some((other, active)) = here().find(|(package, _)| package.version == version) {
            let (from, name) = (found.registry, &spec.name);
            let how = match active {
                true => format!("`ferro install --force {from}/{name}@{version}` replaces it"),
                false => format!("`ferro uninstall {name}@{version}` removes it"),
            };
            let message = format!(
                "the {name} {version} that is here comes from registry `{}`, and not from `{from}`: {how}",
                other.registry
            );
            return Err(Error::Conflict { message });
        }
        let exact = match &spec.registry {
            Some(registry) => format!("{registry}/{}@{version}", spec.name),
            None => format!("{}@{version}", spec.name),
        };
        Ok(Provision::Beside(self.plan_side_by_side(&exact)?))
    }

    /// The `ferro.toml` files in use that ask for `version` of `name` and that
    /// `replacement` would not answer: replacing the one by the other would take
    /// their version away.
    pub fn projects_holding(&self, name: &str, version: &str, replacement: &str) -> Vec<PathBuf> {
        ferro_project::known(&self.paths)
            .into_iter()
            .filter(|file| {
                let Some(directory) = file.parent() else {
                    return false;
                };
                ferro_project::tools(directory)
                    .unwrap_or_default()
                    .iter()
                    .any(|tool| {
                        tool.file == *file
                            && tool.name == name
                            && tool.want.accepts(version)
                            && !tool.want.accepts(replacement)
                    })
            })
            .collect()
    }
}
