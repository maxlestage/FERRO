//! Several versions of a package side by side: the active one (its commands under
//! their names) and versions kept beside it (`<command>@<version>`), switched with
//! `ferro switch`.

use ferro_cache::ArtifactCache;
use ferro_downloader::Options as DownloadOptions;
use ferro_installer::{Installer, Progress, Request};
use ferro_model::{InstalledPackage, PackageSpec};

use crate::{Error, Ferro};

impl Ferro {
    /// Installs the version `spec` names (`node@22.11.0`) beside the active one.
    pub fn install_side_by_side(
        &mut self,
        spec: &str,
        progress: &mut dyn Progress,
    ) -> Result<InstalledPackage, Error> {
        self.lock()?;
        let parsed = PackageSpec::parse(spec)?;
        if parsed.version.is_none() {
            return Err(Error::NoVersion(spec.to_owned()));
        }
        let found = self.registries.find(&parsed)?;
        let formula = found.formula.clone();
        let registry = found.registry.to_owned();
        let name = formula.package.name.clone();
        let version = formula.package.version.clone();
        if formula.binary_for(self.platform).is_none() {
            return Err(Error::SideBySideBuild { name, version });
        }
        if let Some(reason) = self.policy_refusal(&registry, &formula, false)? {
            return Err(Error::Policy { name, reason });
        }
        let downloader = self.downloader()?;
        let cache = self
            .config
            .cache
            .enabled
            .then(|| ArtifactCache::new(self.paths.cache()));
        let installer = Installer::new(&self.paths, &downloader, cache, self.platform);
        let signed_by = self
            .registries
            .verified()
            .iter()
            .find(|(n, _)| *n == registry)
            .map(|(_, verified)| verified.key.clone());
        let request = Request {
            formula: &formula,
            registry: &registry,
            explicit: true,
            force: false,
            upgrade: false,
            reverts: None,
            build: false,
            signed_by: signed_by.as_deref(),
        };
        Ok(installer.install_side_by_side(&mut self.db, request, progress)?)
    }

    /// The active version of a package, and the versions kept beside it.
    pub fn versions(
        &self,
        name: &str,
    ) -> Result<(Option<InstalledPackage>, Vec<InstalledPackage>), Error> {
        Ok((self.db.installed(name)?, self.db.kept_versions(name)?))
    }

    /// Makes a kept version the active one (refused while the package is pinned).
    /// Returns the new active version and the one now kept.
    pub fn switch(
        &mut self,
        name: &str,
        version: &str,
    ) -> Result<(InstalledPackage, InstalledPackage), Error> {
        self.lock()?;
        if let Some(pinned) = self.db.pinned(name)? {
            return Err(Error::Pinned {
                name: name.to_owned(),
                version: pinned,
            });
        }
        let downloader = ferro_downloader::Downloader::new(DownloadOptions::default())?;
        let installer = Installer::new(&self.paths, &downloader, None, self.platform);
        let switched = installer.switch(&mut self.db, name, version)?;
        // A service of the package now runs the active version.
        self.refresh_service_of(&switched.0);
        Ok(switched)
    }

    /// Removes a version kept side by side.
    pub fn remove_kept(&mut self, name: &str, version: &str) -> Result<InstalledPackage, Error> {
        self.lock()?;
        let downloader = ferro_downloader::Downloader::new(DownloadOptions::default())?;
        let installer = Installer::new(&self.paths, &downloader, None, self.platform);
        Ok(installer.remove_kept(&mut self.db, name, version)?)
    }
}
