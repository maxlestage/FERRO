//! `ferro self update`: FERRO replaces itself with the binary its CI built and
//! signed. The binary is downloaded from where `install.sh` downloads it (GitHub
//! Pages first, then its mirror), and nothing is replaced unless:
//!
//! - its SHA-256 is the one published next to it;
//! - its build attestation (a Sigstore bundle, `<archive>.sigstore.json`) is genuine,
//!   is about this very archive, and was made by the CI of FERRO's repository
//!   (`.github/workflows/ci.yml`, on `dev` or `master`), verified offline against
//!   Sigstore's roots of trust shipped in FERRO;
//! - the binary runs here and says it is the version announced.
//!
//! The binary in use is then replaced in one step (a rename), and the one it
//! replaces is kept next to it as `ferro.previous`.

use std::path::{Path, PathBuf};

use ferro_attest::{Attestation, Digests, TrustRoot};
use ferro_config::Paths;
use ferro_model::Version;
use serde::{Deserialize, Serialize};

use crate::{Error, Ferro};

/// Where the binaries of FERRO are published, in order: GitHub Pages, then its mirror
/// (Cloudflare R2).
pub const PUBLISHED_AT: [&str; 2] = [
    "https://maxlestage.github.io/FERRO/dl",
    "https://pub-0c43905aeb2a4cc093abb9c25e9df233.r2.dev/dl",
];

/// Who may sign a binary of FERRO: its CI, in its repository.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Signer {
    pub repository: String,
    /// The identity of the workflow, up to the branch (`…/ci.yml@refs/heads/`).
    pub workflow: String,
    /// The branches it may run on.
    pub branches: Vec<String>,
    pub issuer: String,
}

impl Default for Signer {
    fn default() -> Self {
        Signer {
            repository: "https://github.com/maxlestage/FERRO".to_owned(),
            workflow: "https://github.com/maxlestage/FERRO/.github/workflows/ci.yml@refs/heads/"
                .to_owned(),
            branches: vec!["dev".to_owned(), "master".to_owned()],
            issuer: "https://token.actions.githubusercontent.com".to_owned(),
        }
    }
}

impl Signer {
    /// Who may sign a package that FERRO compiles: another workflow, of the same repository.
    pub(crate) fn of_packages() -> Signer {
        Signer {
            workflow: "https://github.com/maxlestage/FERRO/.github/workflows/made.yml@refs/heads/"
                .to_owned(),
            ..Signer::default()
        }
    }

    /// Whether this verified attestation was made by this signer.
    pub(crate) fn made(&self, attestation: &Attestation) -> bool {
        attestation.from_repository(&self.repository)
            && attestation.issuer.as_deref() == Some(self.issuer.as_str())
            && attestation
                .signer
                .strip_prefix(&self.workflow)
                .is_some_and(|branch| self.branches.iter().any(|b| b == branch))
    }

    /// The attestation, among those of `bundle`, that this signer made of these very bytes
    /// under this name: a file of FERRO is not taken for another one. Why there is none
    /// otherwise.
    pub(crate) fn attested(
        &self,
        name: &str,
        bytes: &[u8],
        bundle: &str,
        trust: &TrustRoot,
    ) -> Result<Attestation, String> {
        let (verified, problems) = ferro_attest::verify_all(bundle, &Digests::of(bytes), trust)
            .map_err(|e| e.to_string())?;
        let mut made = verified.iter().filter(|a| self.made(a)).peekable();
        if made.peek().is_none() {
            return Err(match (verified.first(), problems.first()) {
                (Some(other), _) => {
                    format!(
                        "it is signed by {other}, not by the CI of {}",
                        self.repository
                    )
                }
                (None, Some(problem)) => problem.to_string(),
                (None, None) => "the bundle holds no signature".to_owned(),
            });
        }
        let mut subjects = Vec::new();
        for attestation in made {
            let subject = attestation.subject.as_deref();
            if subject == Some(name) {
                return Ok(attestation.clone());
            }
            subjects.push(subject.unwrap_or("a file without a name"));
        }
        Err(format!(
            "it was signed as {}, not as {name}",
            subjects.join(", ")
        ))
    }
}

/// What is published for this machine (`<archive>.json`, next to the archive).
#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize)]
pub struct Published {
    pub version: String,
    #[serde(default)]
    pub commit: Option<String>,
    pub sha256: String,
    /// The schema of the database it knows; 0.40 and those before do not say.
    #[serde(default)]
    pub schema: Option<u32>,
    /// Where it was found (filled in by FERRO).
    #[serde(default)]
    pub source: String,
    /// The archive (filled in by FERRO).
    #[serde(default)]
    pub archive: String,
    /// None of those addresses had it: it is the one of the mirror, which may be old (filled
    /// in by FERRO).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub mirrored: bool,
}

/// The binary in use and the one published, compared.
#[derive(Clone, PartialEq, Eq, Debug, Serialize)]
pub struct SelfCheck {
    pub current: String,
    pub published: Published,
    /// `newer`, `same` or `older`.
    pub comparison: &'static str,
    /// The published one is older than the database, here or of a profile: it would refuse
    /// it.
    pub refuses_database: bool,
    /// The published one brings the database to a schema that this one refuses.
    pub no_way_back: bool,
}

impl Published {
    /// The schema of the database it knows.
    fn schema(&self, version: &Version) -> u32 {
        let before = if *version < Version::new(0, 34, 0) {
            12
        } else {
            13
        };
        self.schema.unwrap_or(before)
    }
}

/// What `ferro self update` did.
#[derive(Clone, PartialEq, Eq, Debug, Serialize)]
pub struct SelfUpdated {
    pub from: String,
    pub to: String,
    pub binary: PathBuf,
    /// The binary it replaced, kept.
    pub previous: Option<PathBuf>,
    pub source: String,
    pub attestation: Attestation,
}

/// The name of the archive of FERRO for a platform.
pub(crate) fn archive_of(platform: ferro_model::Platform) -> String {
    let (os, arch) = (platform.os.as_str(), platform.arch.as_str());
    format!("ferro-{os}-{arch}.tar.gz")
}

fn failed(problem: impl Into<String>) -> Error {
    Error::SelfUpdate(problem.into())
}

impl Ferro {
    /// The name of the archive of FERRO for this machine (`ferro-linux-x86_64.tar.gz`).
    pub fn self_archive(&self) -> String {
        archive_of(self.platform)
    }

    /// Where to look for the binaries: `FERRO_DOWNLOAD_URL` alone when it is set
    /// (as for `install.sh`), otherwise GitHub Pages and its mirror.
    pub fn self_sources() -> Vec<String> {
        match std::env::var("FERRO_DOWNLOAD_URL") {
            Ok(base) if !base.trim().is_empty() => {
                vec![base.trim().trim_end_matches('/').to_owned()]
            }
            _ => PUBLISHED_AT.iter().map(|s| (*s).to_owned()).collect(),
        }
    }

    /// The binary published for this machine, from the first source that answers,
    /// compared with this one.
    pub fn self_check(&self, sources: &[String]) -> Result<SelfCheck, Error> {
        let (published, version) = self.published(self.self_archive(), "FERRO", sources)?;
        let current = Version::parse(crate::VERSION).map_err(|_| failed("this version"))?;
        let schema = published.schema(&version);
        Ok(SelfCheck {
            current: crate::VERSION.to_owned(),
            comparison: match version.cmp(&current) {
                std::cmp::Ordering::Greater => "newer",
                std::cmp::Ordering::Equal => "same",
                std::cmp::Ordering::Less => "older",
            },
            refuses_database: self.database_schema() > schema,
            no_way_back: schema > ferro_db::SCHEMA,
            published,
        })
    }

    /// What is published under the name of this archive (of `what`, to say that there is
    /// none), from the first source that answers, and its version.
    pub(crate) fn published(
        &self,
        archive: String,
        what: &str,
        sources: &[String],
    ) -> Result<(Published, Version), Error> {
        let mut problems = Vec::new();
        let askers = self.askers(self.patience(), self.mirror())?;
        // All the addresses before the mirror, which would hide those that answer.
        for (asker, base) in
            (askers.iter()).flat_map(|asker| sources.iter().map(move |base| (asker, base)))
        {
            let file = self.paths.tmp().join(format!("{archive}.json"));
            let url = format!("{base}/{archive}.json");
            let read = asker
                .downloader
                .download(&url, &file, &mut |_, _| {})
                .map_err(|e| e.to_string())
                .and_then(|_| std::fs::read_to_string(&file).map_err(|e| e.to_string()));
            let _ = std::fs::remove_file(&file);
            match read.and_then(|text| {
                serde_json::from_str::<Published>(&text).map_err(|e| format!("{url}: {e}"))
            }) {
                Ok(mut published) => {
                    let version = Version::parse(&published.version).map_err(|_| {
                        failed(format!("{url}: `{}` is not a version", published.version))
                    })?;
                    published.source = base.clone();
                    published.archive = archive;
                    published.mirrored = asker.mirrored;
                    return Ok((published, version));
                }
                Err(problem) if asker.mirrored => problems.push(problem),
                Err(problem) => problems.push(format!("{base}: {problem}")),
            }
        }
        Err(failed(format!(
            "no published binary of {what} for {} could be read ({})",
            self.platform,
            problems.join("; ")
        )))
    }

    /// The highest schema of the databases here: this one's, and those of the profiles.
    fn database_schema(&self) -> u32 {
        let base = &self.paths.base;
        let profiles = std::fs::read_dir(self.paths.envs()).into_iter().flatten();
        let profiles = profiles.flatten().map(|entry| {
            let name = entry.file_name().to_string_lossy().into_owned();
            Paths::profile(base, &name)
        });
        std::iter::once(Paths::at(base.clone()))
            .chain(profiles)
            .filter_map(|paths| ferro_db::Database::schema_at(&paths.db_file()))
            .max()
            .unwrap_or_default()
    }

    /// Downloads the published binary, verifies it (SHA-256, signature of FERRO's
    /// CI, version) and puts it in place of `target`.
    pub fn self_update(
        &self,
        published: &Published,
        signer: &Signer,
        target: &Path,
    ) -> Result<SelfUpdated, Error> {
        self.self_update_trusting(published, signer, &TrustRoot::sigstore(), target)
    }

    pub(crate) fn self_update_trusting(
        &self,
        published: &Published,
        signer: &Signer,
        trust: &TrustRoot,
        target: &Path,
    ) -> Result<SelfUpdated, Error> {
        self.signed(published, signer, trust, |unpacked, attestation| {
            let binary = unpacked.join("ferro");
            if !binary.is_file() {
                return Err(failed("the archive does not hold the ferro binary"));
            }
            check_runs(&binary, &published.version)?;
            // Put in place in one step; the binary it replaces kept.
            let previous = replace_executable(&binary, target)?;
            Ok(SelfUpdated {
                from: crate::VERSION.to_owned(),
                to: published.version.clone(),
                binary: target.to_owned(),
                previous,
                source: published.source.clone(),
                attestation,
            })
        })
    }

    /// Downloads what is published, verifies it (SHA-256, signature of FERRO's CI for this
    /// very archive) and gives the directory where it is unpacked, deleted afterwards.
    pub(crate) fn signed<T>(
        &self,
        published: &Published,
        signer: &Signer,
        trust: &TrustRoot,
        then: impl FnOnce(&Path, Attestation) -> Result<T, Error>,
    ) -> Result<T, Error> {
        // All from the same one: they would not go together.
        let askers = self.askers(self.patience(), self.mirror())?;
        let asker = askers
            .iter()
            .find(|asker| asker.mirrored == published.mirrored);
        let downloader = match asker {
            Some(asker) => &asker.downloader,
            None => &self.downloader()?,
        };
        let work = self
            .paths
            .tmp()
            .join(format!("self-update-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&work);
        let io = |action: &'static str, path: &Path, source| Error::Io {
            action,
            path: path.display().to_string(),
            source,
        };
        std::fs::create_dir_all(&work).map_err(|e| io("create", &work, e))?;
        let result = (|| {
            let base = &published.source;
            let archive = work.join(&published.archive);
            let fetch = |name: &str, to: &Path| {
                downloader
                    .download(&format!("{base}/{name}"), to, &mut |_, _| {})
                    .map_err(|e| e.to_string())
            };
            let downloaded = fetch(&published.archive, &archive).map_err(failed)?;
            let digest_file = work.join("sha256");
            fetch(&format!("{}.sha256", published.archive), &digest_file).map_err(failed)?;
            let bundle_file = work.join("sigstore.json");
            fetch(
                &format!("{}.sigstore.json", published.archive),
                &bundle_file,
            )
            .map_err(|e| {
                failed(format!(
                    "its signature could not be downloaded, nothing was replaced ({e})"
                ))
            })?;

            // 1. The SHA-256 published with it.
            let listed =
                std::fs::read_to_string(&digest_file).map_err(|e| io("read", &digest_file, e))?;
            let listed = listed
                .split_whitespace()
                .next()
                .unwrap_or_default()
                .to_ascii_lowercase();
            let actual = downloaded.sha256.as_str();
            if listed != actual || published.sha256.to_ascii_lowercase() != actual {
                return Err(failed(format!(
                    "the download does not have the published SHA-256 (expected {listed}, got {actual}): nothing was replaced"
                )));
            }

            // 2. Signed by FERRO's CI, for this very archive.
            let bytes = std::fs::read(&archive).map_err(|e| io("read", &archive, e))?;
            let text =
                std::fs::read_to_string(&bundle_file).map_err(|e| io("read", &bundle_file, e))?;
            let attestation = signer
                .attested(&published.archive, &bytes, &text, trust)
                .map_err(|why| {
                    failed(format!(
                        "its signature is refused: {why}: nothing was replaced"
                    ))
                })?;

            let unpacked = work.join("unpacked");
            ferro_archive::extract(
                &archive,
                ferro_model::ArchiveFormat::TarGz,
                &unpacked,
                &ferro_archive::Options::default(),
            )
            .map_err(|e| failed(format!("the archive cannot be extracted: {e}")))?;
            // 3. What it holds is for the caller to look at.
            then(&unpacked, attestation)
        })();
        let _ = std::fs::remove_dir_all(&work);
        result
    }
}

/// Runs `binary version --json`: it must answer, with `version`.
pub fn check_runs(binary: &Path, version: &str) -> Result<(), Error> {
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(binary, std::fs::Permissions::from_mode(0o755)).map_err(|source| {
        Error::Io {
            action: "change the permissions of",
            path: binary.display().to_string(),
            source,
        }
    })?;
    let output = std::process::Command::new(binary)
        .args(["version", "--json"])
        .output()
        .map_err(|e| {
            failed(format!(
                "the downloaded binary does not run on this machine: {e}"
            ))
        })?;
    let said: Option<String> = serde_json::from_slice::<serde_json::Value>(&output.stdout)
        .ok()
        .and_then(|v| v.get("version")?.as_str().map(str::to_owned));
    match said {
        Some(said) if said == version => Ok(()),
        Some(said) => Err(failed(format!(
            "the downloaded binary says it is {said}, not {version}: nothing was replaced"
        ))),
        None => Err(failed("the downloaded binary does not run on this machine")),
    }
}

/// Puts `new` in place of `target` with a rename (a running FERRO is never half
/// replaced), and keeps what was there as `<target>.previous`.
pub fn replace_executable(new: &Path, target: &Path) -> Result<Option<PathBuf>, Error> {
    let io = |action: &'static str, path: &Path, source| Error::Io {
        action,
        path: path.display().to_string(),
        source,
    };
    let directory = target.parent().unwrap_or(Path::new("."));
    let name = target
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| "ferro".to_owned());
    // Copied next to the target first: a rename does not cross file systems.
    let staged = directory.join(format!(".{name}.new"));
    std::fs::copy(new, &staged).map_err(|e| {
        let _ = std::fs::remove_file(&staged);
        io("write", &staged, e)
    })?;
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&staged, std::fs::Permissions::from_mode(0o755))
            .map_err(|e| io("change the permissions of", &staged, e))?;
    }
    // On the disk before it takes the place of the other: a power cut leaves a FERRO
    // that starts.
    ferro_platform::flush_alone([&*staged]).map_err(|e| io("write to the disk", &staged, e))?;
    let previous = if target.is_file() {
        let kept = directory.join(format!("{name}.previous"));
        let _ = std::fs::remove_file(&kept);
        std::fs::hard_link(target, &kept)
            .or_else(|_| std::fs::copy(target, &kept).map(|_| ()))
            .map_err(|e| io("keep", &kept, e))?;
        Some(kept)
    } else {
        None
    };
    std::fs::rename(&staged, target).map_err(|e| {
        let _ = std::fs::remove_file(&staged);
        io("replace", target, e)
    })?;
    Ok(previous)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn attestation(repository: &str, signer: &str) -> Attestation {
        Attestation {
            repository: Some(repository.to_owned()),
            signer: signer.to_owned(),
            issuer: Some("https://token.actions.githubusercontent.com".to_owned()),
            commit: None,
            reference: None,
            runner: None,
            run: None,
            predicate: None,
            subject: None,
            names: Vec::new(),
            repository_id: None,
            owner_id: None,
            logged_at: 0,
            log_index: 0,
        }
    }

    #[test]
    fn only_the_ci_of_ferro_signs_ferro() {
        let signer = Signer::default();
        let ci = "https://github.com/maxlestage/FERRO/.github/workflows/ci.yml@refs/heads/";
        assert!(signer.made(&attestation(
            "https://github.com/maxlestage/FERRO",
            &format!("{ci}dev")
        )));
        assert!(signer.made(&attestation(
            "https://github.com/maxlestage/ferro",
            &format!("{ci}master")
        )));
        // What compiles packages signs them, and not FERRO.
        let packages = attestation(
            "https://github.com/maxlestage/FERRO",
            "https://github.com/maxlestage/FERRO/.github/workflows/made.yml@refs/heads/master",
        );
        assert!(Signer::of_packages().made(&packages) && !signer.made(&packages));
        // Another branch, another workflow, another repository, another issuer.
        assert!(!signer.made(&attestation(
            "https://github.com/maxlestage/FERRO",
            &format!("{ci}feature")
        )));
        assert!(!signer.made(&attestation(
            "https://github.com/maxlestage/FERRO",
            "https://github.com/maxlestage/FERRO/.github/workflows/other.yml@refs/heads/dev"
        )));
        assert!(!signer.made(&attestation(
            "https://github.com/someone/FERRO",
            "https://github.com/someone/FERRO/.github/workflows/ci.yml@refs/heads/dev"
        )));
        let mut foreign = attestation("https://github.com/maxlestage/FERRO", &format!("{ci}dev"));
        foreign.issuer = Some("https://accounts.example.org".to_owned());
        assert!(!signer.made(&foreign));
    }

    #[test]
    fn the_binary_is_replaced_in_one_step_and_the_previous_one_kept() {
        let dir = ferro_testkit::TempDir::new("self-replace");
        let target = dir.path().join("ferro");
        std::fs::write(&target, "old").unwrap();
        let new = dir.path().join("downloaded");
        std::fs::write(&new, "new").unwrap();
        let previous = replace_executable(&new, &target).unwrap().unwrap();
        assert_eq!(std::fs::read_to_string(&target).unwrap(), "new");
        assert_eq!(std::fs::read_to_string(&previous).unwrap(), "old");
        assert!(!dir.path().join(".ferro.new").exists());
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(
            std::fs::metadata(&target).unwrap().permissions().mode() & 0o777,
            0o755
        );
    }

    #[test]
    fn a_binary_that_is_not_the_version_announced_is_refused() {
        let dir = ferro_testkit::TempDir::new("self-runs");
        let binary = dir.path().join("ferro");
        std::fs::write(&binary, "#!/bin/sh\necho '{\"version\":\"9.9.9\"}'\n").unwrap();
        assert!(check_runs(&binary, "9.9.9").is_ok());
        let error = check_runs(&binary, "1.0.0").unwrap_err().to_string();
        assert!(error.contains("says it is 9.9.9"), "{error}");
        std::fs::write(&binary, "#!/bin/sh\nexit 1\n").unwrap();
        assert!(check_runs(&binary, "9.9.9").is_err());
    }
}
