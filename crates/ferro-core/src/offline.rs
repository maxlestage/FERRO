//! Portable bundles: an environment that installs without a network. `ferro bundle
//! pack` writes one `.tar.gz` holding
//!
//! - `Ferrofile.toml`: the bundle, every package with its exact formula;
//! - `artifacts/<sha256>`: the artifact of each package (for this machine, or for
//!   the four platforms with `--all-platforms`), named by its SHA-256;
//! - `attestations/<sha256>.json`: the build attestations FERRO verified, kept.
//!
//! `ferro bundle import` (and `sync`, `diff`) read it like a bundle file: each
//! artifact is checked against its name before it joins the cache, attestations are
//! verified again offline, and the installation downloads nothing. Its registries
//! are not added: the formulas travel with it. The packages of Homebrew are not in it:
//! `ferro bundle pack` names those it leaves out.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use ferro_cache::ArtifactCache;
use ferro_security::Sha256Hex;
use serde::Serialize;

use crate::{Bundle, Error, Ferro};

/// The name of the bundle inside a portable bundle.
const INSIDE: &str = "Ferrofile.toml";

/// What a portable bundle holds.
#[derive(Clone, PartialEq, Eq, Debug, Serialize)]
pub struct Packed {
    pub file: PathBuf,
    pub packages: usize,
    pub artifacts: usize,
    pub attestations: usize,
    /// Its size, in bytes.
    pub bytes: u64,
    /// The platforms it installs on.
    pub platforms: Vec<String>,
    /// The installed packages and applications of Homebrew: they are not in it.
    pub left_out: Vec<String>,
}

/// Whether a file is a portable bundle (a gzip file), rather than a bundle.
pub fn is_portable(path: &Path) -> bool {
    use std::io::Read;
    let mut magic = [0u8; 2];
    std::fs::File::open(path)
        .and_then(|mut f| f.read_exact(&mut magic))
        .is_ok()
        && magic == [0x1f, 0x8b]
}

impl Ferro {
    /// Writes the environment as a portable bundle to `output`.
    pub fn bundle_pack(&self, output: &Path, all_platforms: bool) -> Result<Packed, Error> {
        let io = |action: &'static str, path: &Path, source| Error::Io {
            action,
            path: path.display().to_string(),
            source,
        };
        let mut bundle = self.bundle_export()?;
        let installed = self.db.all_installed()?;
        let downloader = self.downloader()?;
        let cache = ArtifactCache::new(self.paths.cache());
        // Every artifact, by digest: where it is, or where to download it from.
        let mut artifacts: BTreeMap<String, String> = BTreeMap::new();
        for package in &mut bundle.packages {
            let record = installed
                .iter()
                .find(|p| p.name == package.name)
                .ok_or_else(|| Error::Pack(format!("{} is no longer installed", package.name)))?;
            let text = record.formula.clone().ok_or_else(|| {
                Error::Pack(format!(
                    "{} was installed by a FERRO too old to keep its formula: install it again",
                    package.name
                ))
            })?;
            let formula = ferro_formula::parse_kept(&text, &package.name)?;
            if all_platforms {
                for binary in &formula.binaries {
                    artifacts.insert(binary.sha256.to_ascii_lowercase(), binary.url.clone());
                }
                if let Some(source) = &formula.source
                    && let (Some(url), Some(sha256)) = (&source.url, &source.sha256)
                {
                    artifacts.insert(sha256.to_ascii_lowercase(), url.clone());
                }
            } else if !record.sha256.is_empty() {
                artifacts.insert(
                    record.sha256.to_ascii_lowercase(),
                    record.source_url.clone(),
                );
            }
            package.formula = Some(text);
        }

        let mut entries: Vec<(String, PathBuf)> = Vec::new();
        let mut attestations = 0;
        for (sha256, url) in &artifacts {
            let digest = Sha256Hex::parse(sha256).map_err(|e| Error::Pack(e.to_string()))?;
            let path = match cache.lookup(&digest) {
                Some(path) => path,
                None => {
                    let file = self.paths.tmp().join(format!("pack-{sha256}"));
                    let downloaded = downloader.known(url, &digest, &file, &mut |_, _| {})?;
                    if downloaded.sha256 != digest {
                        let _ = std::fs::remove_file(&file);
                        return Err(Error::Pack(format!(
                            "{url} does not have the SHA-256 of its formula any more"
                        )));
                    }
                    let stored = cache
                        .store(&file, &digest)
                        .map_err(|e| Error::Pack(e.to_string()))?;
                    let _ = std::fs::remove_file(&file);
                    stored
                }
            };
            entries.push((format!("artifacts/{sha256}"), path));
            let kept = self.attestation_file(sha256);
            if kept.is_file() {
                entries.push((format!("attestations/{sha256}.json"), kept));
                attestations += 1;
            }
        }

        let platforms = if all_platforms {
            ferro_model::Platform::ALL
                .iter()
                .map(|p| p.to_string())
                .collect()
        } else {
            vec![self.platform.to_string()]
        };
        bundle.platform = (!all_platforms).then(|| self.platform.to_string());
        bundle.ferro = Some(crate::VERSION.to_owned());
        let text = bundle.to_toml().replacen(
            "# A FERRO bundle:",
            "# A portable FERRO bundle (`ferro bundle import` installs it without a network). As a bundle:",
            1,
        );
        let inside = self
            .paths
            .tmp()
            .join(format!("pack-{}.toml", std::process::id()));
        std::fs::write(&inside, text).map_err(|e| io("write", &inside, e))?;
        entries.insert(0, (INSIDE.to_owned(), inside.clone()));
        let written = ferro_archive::create_tar_gz(output, &entries);
        let _ = std::fs::remove_file(&inside);
        written.map_err(|e| Error::Pack(e.to_string()))?;
        Ok(Packed {
            file: output.to_owned(),
            packages: bundle.packages.len(),
            artifacts: artifacts.len(),
            attestations,
            bytes: std::fs::metadata(output).map(|m| m.len()).unwrap_or(0),
            platforms,
            left_out: self.brew_left_out(),
        })
    }

    /// What is installed from Homebrew, which a portable bundle does not hold.
    fn brew_left_out(&self) -> Vec<String> {
        if !self.brew_enabled() {
            return Vec::new();
        }
        let packages = self.brew_list().unwrap_or_default();
        let casks = self.cask_list().unwrap_or_default();
        packages
            .into_iter()
            .map(|package| package.keg.name)
            .chain(casks.into_iter().map(|cask| cask.token))
            .collect()
    }

    /// Opens a portable bundle: its artifacts checked and put in the cache, its
    /// attestations kept; returns the bundle (its registries left out: the formulas
    /// travel with it).
    pub fn bundle_unpack(&self, file: &Path) -> Result<Bundle, Error> {
        if !self.config.cache.enabled {
            return Err(Error::Pack(
                "a portable bundle installs from the cache, which is turned off (`ferro config set cache.enabled true`)".to_owned(),
            ));
        }
        let work = self
            .paths
            .tmp()
            .join(format!("unpack-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&work);
        let result = (|| {
            // What it holds is compressed already: one of ten gigabytes holds little more.
            let size = std::fs::metadata(file).map_or(0, |meta| meta.len());
            let mut options = ferro_archive::Options::default();
            let most = options.limits.max_bytes;
            options.limits.max_bytes = most.max(size.saturating_mul(8));
            let format = ferro_model::ArchiveFormat::TarGz;
            ferro_archive::extract(file, format, &work, &options)
                .map_err(|e| Error::Pack(format!("{}: {e}", file.display())))?;
            let mut bundle = Bundle::load(&work.join(INSIDE))?;
            let cache = ArtifactCache::new(self.paths.cache());
            for entry in std::fs::read_dir(work.join("artifacts"))
                .into_iter()
                .flatten()
                .flatten()
            {
                let name = entry.file_name().to_string_lossy().into_owned();
                let digest = Sha256Hex::parse(&name).map_err(|_| {
                    Error::Pack(format!("`artifacts/{name}` is not named by a SHA-256"))
                })?;
                let actual = ferro_security::hash_file(&entry.path())
                    .map_err(|e| Error::Pack(e.to_string()))?;
                if actual != digest {
                    return Err(Error::Pack(format!(
                        "`artifacts/{name}` does not have the SHA-256 it is named by: the bundle is damaged, nothing was installed"
                    )));
                }
                cache
                    .store(&entry.path(), &digest)
                    .map_err(|e| Error::Pack(e.to_string()))?;
            }
            for entry in std::fs::read_dir(work.join("attestations"))
                .into_iter()
                .flatten()
                .flatten()
            {
                let name = entry.file_name().to_string_lossy().into_owned();
                if let Some(sha256) = name.strip_suffix(".json")
                    && Sha256Hex::parse(sha256).is_ok()
                {
                    let kept = self.attestation_file(sha256);
                    if let Some(parent) = kept.parent() {
                        let _ = std::fs::create_dir_all(parent);
                    }
                    let _ = std::fs::copy(entry.path(), &kept);
                }
            }
            if bundle.packages.iter().any(|p| p.formula.is_none()) {
                return Err(Error::Pack(
                    "a package of this bundle has no formula: it is not a portable bundle"
                        .to_owned(),
                ));
            }
            bundle.taps.clear();
            Ok(bundle)
        })();
        let _ = std::fs::remove_dir_all(&work);
        result
    }
}
