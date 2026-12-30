//! Packages and applications of Homebrew downloaded ahead of their installation, as
//! `brew fetch` does: checked, then kept in the cache, where the installation finds them.

use std::path::PathBuf;

use ferro_brew::cask::{self, CaskEntry};
use ferro_brew::index::{Index, Lookup};
use ferro_brew::plan::{self, Plan};
use ferro_brew::pour::Linking;
use ferro_brew::{BrewError, BrewFormula, runtime};
use ferro_cache::ArtifactCache;
use ferro_installer::{Progress, Step};
use ferro_security::Sha256Hex;

use crate::brew::today;
use crate::brewattest::{Bottle, Found, usual};
use crate::brewcask::wanted_languages;
use crate::{Error, Ferro};
use ferro_model::Os;

/// What was downloaded, or was there already.
#[derive(Clone, PartialEq, Eq, Debug, serde::Serialize)]
pub struct BrewFetched {
    pub name: String,
    pub version: String,
    /// It is an application, or a font.
    pub cask: bool,
    pub path: PathBuf,
    pub sha256: String,
    pub size: u64,
}

/// Who made a package that Homebrew publishes.
#[derive(Clone, PartialEq, Eq, Debug, serde::Serialize)]
pub struct BrewMade {
    pub name: String,
    pub version: String,
    pub sha256: String,
    pub attestation: Option<ferro_attest::Attestation>,
    /// Why it is not known.
    pub problem: Option<String>,
    /// It would not be installed for this.
    pub refused: bool,
}

impl Ferro {
    /// Who made these packages, and all they need when `needs`: verified now, without
    /// downloading them.
    pub fn brew_attest(
        &self,
        packages: &[String],
        needs: bool,
        done: &mut dyn FnMut(&BrewMade),
    ) -> Result<Vec<BrewMade>, Error> {
        let index = self.brew_index()?;
        let formulas = self.packages_to_fetch(&index, packages, needs)?;
        let (tag, downloader) = (self.brew_tag()?, self.downloader()?);
        let (proofs, addresses) = (self.brew_proofs(&tag).asked(), self.brew_addresses());
        let mut all = Vec::new();
        for formula in &formulas {
            self.go_on(all.len(), formulas.len())?;
            let Some(bottle) = Bottle::of(formula, None, &tag) else {
                continue;
            };
            let urls = addresses.of(formula, &tag);
            let found = proofs.find(&bottle, &urls, &downloader);
            let refused = proofs.settle(&bottle, &found, usual(&urls, &downloader));
            let (attestation, problem) = match found {
                Found::By(by) => (Some(*by), None),
                found => (None, Some(found.to_string())),
            };
            let made = BrewMade {
                name: formula.name.clone(),
                version: formula.version.clone(),
                sha256: bottle.sha256.to_owned(),
                attestation,
                problem,
                refused: refused.is_err(),
            };
            done(&made);
            all.push(made);
        }
        Ok(all)
    }

    /// Downloads these packages and these applications, and all they need when `needs`.
    /// Whether each can be had is seen before the first download.
    pub fn brew_fetch(
        &mut self,
        packages: &[String],
        casks: &[String],
        needs: bool,
        progress: &mut dyn Progress,
    ) -> Result<Vec<BrewFetched>, Error> {
        self.policy_usable()?;
        if !self.config.cache.enabled {
            return Err(refused(
                "the cache is off, and nothing downloaded would be kept (`ferro config set \
                 cache.enabled true`)",
            ));
        }
        let index = self.brew_index()?;
        let casks = self.casks_to_fetch(&index, casks, needs)?;
        let mut packages = packages.to_vec();
        if needs {
            let of_casks = casks.iter().flat_map(|cask| &cask.depends_on.formulas);
            packages.extend(of_casks.cloned());
        }
        let formulas = self.packages_to_fetch(&index, &packages, needs)?;
        self.lock()?;
        let mut done = Vec::new();
        let of = formulas.len() + casks.len();
        for formula in &formulas {
            self.go_on(done.len(), of)?;
            let kept = self.brew_fetch_one(formula, progress);
            done.push(kept.map_err(|error| self.or_stopped(error, done.len(), of))?);
        }
        for cask in &casks {
            self.go_on(done.len(), of)?;
            let fetched = self.cask_fetch(cask, None, progress);
            fetched.map_err(|error| self.or_stopped(error, done.len(), of))?;
            let digest = cask.sha256.as_deref().unwrap_or_default();
            done.push(self.kept(&cask.token, &cask.version, true, digest)?);
        }
        if let Err(error) = self.trim_cache() {
            tracing::warn!("the cache could not be trimmed: {error}");
        }
        Ok(done)
    }

    /// Where the download of a package or of an application is kept, once it is there.
    pub fn brew_cached(&self, name: &str, is_cask: bool) -> Result<PathBuf, Error> {
        let index = self.brew_index()?;
        let digest = match is_cask {
            true => {
                let cask = Self::cask_entry(&index, name)?;
                let cask = cask.localised(&wanted_languages(
                    self.brew_settings(),
                    self.platform.os == Os::Linux,
                    None,
                ))?;
                cask.sha256
            }
            false => self
                .formula_to_fetch(&index, name)?
                .bottle
                .map(|b| b.sha256),
        };
        let digest = digest.as_deref().map(Sha256Hex::parse);
        match digest {
            Some(Ok(digest)) => Ok(ArtifactCache::new(self.paths.cache()).path(&digest)),
            _ => Err(BrewError::Unavailable {
                name: name.to_owned(),
                reason: "nothing says what its download must be: it is not kept".to_owned(),
            }
            .into()),
        }
    }

    fn formula_to_fetch(&self, index: &Index, name: &str) -> Result<BrewFormula, Error> {
        let name = &self.brew_short(name)?;
        match index.resolve(name)? {
            Lookup::Formula(formula) | Lookup::Renamed { formula, .. } => Ok(*formula),
            Lookup::Cask(name) => Err(BrewError::Cask { name }.into()),
            Lookup::Unknown => Err(BrewError::Missing {
                name: name.clone(),
                needed_by: None,
            }
            .into()),
        }
    }

    /// Those that can be installed here, as for their installation.
    fn packages_to_fetch(
        &self,
        index: &Index,
        names: &[String],
        needs: bool,
    ) -> Result<Vec<BrewFormula>, Error> {
        let mut formulas: Vec<BrewFormula> = Vec::new();
        for name in names {
            let formula = self.formula_to_fetch(index, name)?;
            if !formulas.iter().any(|f| f.name == formula.name) {
                formulas.push(formula);
            }
        }
        let asked: Vec<String> = formulas.iter().map(|f| f.name.clone()).collect();
        if needs && !asked.is_empty() {
            formulas = runtime::implicit(index, &self.brew_lacks(), index.closure(&asked)?)?;
        }
        let place = self.brew_place()?;
        let today = today();
        let system = self.brew_system(&place, Some(index), &today)?;
        if let Some(error) = formulas.iter().find_map(|f| plan::refusal(f, &system)) {
            return Err(error.into());
        }
        // The policy is asked as for an installation.
        let steps = formulas.iter().map(|formula| plan::Step {
            formula: formula.clone(),
            on_request: asked.contains(&formula.name),
            replaces: None,
            linking: Linking::Full,
            unlink: Vec::new(),
            kept: None,
        });
        self.brew_plan_allowed(&Plan {
            steps: steps.collect(),
            ..Plan::default()
        })?;
        Ok(formulas)
    }

    fn casks_to_fetch(
        &self,
        index: &Index,
        names: &[String],
        needs: bool,
    ) -> Result<Vec<CaskEntry>, Error> {
        let place = self.brew_place()?;
        let mut casks: Vec<CaskEntry> = Vec::new();
        for name in names {
            let token = Self::cask_entry(index, name)?.token;
            let mut found = self.cask_system(&place, |system| {
                Ok(cask::installable(index, &token, system)?)
            })?;
            found.retain(|cask| needs || cask.token == token);
            for cask in found {
                let cask = cask.localised(&wanted_languages(
                    self.brew_settings(),
                    self.platform.os == Os::Linux,
                    None,
                ))?;
                self.cask_allowed(None, &cask, cask.token != token)?;
                if cask.sha256.is_none() || cask.url_specs.branch.is_some() {
                    return Err(BrewError::Unavailable {
                        name: cask.token,
                        reason: "nothing says what its download must be: it cannot be checked, \
                                 and is only downloaded to be installed"
                            .to_owned(),
                    }
                    .into());
                }
                if !casks.iter().any(|c| c.token == cask.token) {
                    casks.push(cask);
                }
            }
        }
        Ok(casks)
    }

    fn brew_fetch_one(
        &self,
        formula: &BrewFormula,
        progress: &mut dyn Progress,
    ) -> Result<BrewFetched, Error> {
        let name = &formula.name;
        let cache = ArtifactCache::new(self.paths.cache());
        let tag = self.brew_tag()?;
        let bottle = crate::brew::Bottles {
            downloader: &self.downloader()?,
            cache: Some(&cache),
            downloads: &self.paths.downloads(),
            addresses: self.brew_addresses(),
            tag: &tag,
            proofs: self.brew_proofs(&tag),
        };
        // Both the steps and the bytes are told to the same one.
        let progress = std::cell::RefCell::new(progress);
        let tell = |step: Step| progress.borrow_mut().step(name, step);
        let archive = bottle.get(formula, None, true, &tell, &mut |received, total| {
            progress.borrow_mut().downloading(name, received, total);
        })?;
        if archive.downloaded {
            cache.store(&archive.path, &archive.digest)?;
            let _ = std::fs::remove_file(&archive.path);
        }
        self.kept(name, &formula.version, false, archive.digest.as_str())
    }

    /// What the cache has now.
    fn kept(
        &self,
        name: &str,
        version: &str,
        cask: bool,
        digest: &str,
    ) -> Result<BrewFetched, Error> {
        let digest = Sha256Hex::parse(digest)
            .map_err(|_| refused(&format!("the digest of {name} cannot be read")))?;
        let path = ArtifactCache::new(self.paths.cache()).path(&digest);
        let size = std::fs::metadata(&path)
            .map_err(|error| refused(&format!("{name} could not be kept in the cache: {error}")))?;
        Ok(BrewFetched {
            name: name.to_owned(),
            version: version.to_owned(),
            cask,
            path,
            sha256: digest.to_string(),
            size: size.len(),
        })
    }
}

fn refused(why: &str) -> Error {
    BrewError::Refused(why.to_owned()).into()
}
