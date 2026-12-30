//! Who made the compiled packages of Homebrew: each is published with an attestation signed
//! by the CI that built it (Sigstore), in its own manifest on the registry. It is asked with the
//! package, needs no account, and is verified here, by the rules Homebrew has itself.
//!
//! A false one stops everything. One that is missing does too, where Homebrew publishes one for
//! each of its packages; `security.attestations` and `HOMEBREW_NO_VERIFY_ATTESTATIONS` say
//! otherwise.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use ferro_attest::{AttestError, Attestation, Digests, TrustRoot};
use ferro_brew::elsewhere::{Source, Theirs};
use ferro_brew::{BrewFormula, Tag};
use ferro_config::{Attestations, HomebrewSettings};
use ferro_downloader::{Ask, DownloadError, Downloader, Mirror, Small};
use serde_json::Value;

use crate::mirror::NONE;
use crate::{Error, Ferro};

/// The largest manifest that is read.
const LARGEST: usize = 16 << 20;

const GITHUB: &str = "https://token.actions.githubusercontent.com";

/// The oldest macOS Homebrew still compiles for: before, there may be nothing better than a
/// package that was published without an attestation.
const COMPILED_FOR: u32 = 15;

/// Who signs for a repository. Its numbers stay when it is renamed: nobody else takes its place.
struct Signers {
    repository: &'static str,
    id: &'static str,
    owner: &'static str,
    workflows: &'static [&'static str],
    /// The branches, and until when each signed.
    branches: [(&'static str, Option<i64>); 2],
}

const CORE: Signers = Signers {
    repository: "https://github.com/Homebrew/homebrew-core",
    id: "52855516",
    owner: "1503512",
    workflows: &[
        "publish-commit-bottles.yml",
        "dispatch-build-bottle.yml",
        "dispatch-rebottle.yml",
        "create-replacement-pr.yml",
    ],
    // It left `master` on 9 November 2026.
    branches: [("main", None), ("master", Some(1_794_268_800))],
};

/// Those that were published before Homebrew signed them were attested all at once, before
/// 14 March 2024.
const BEFORE: Signers = Signers {
    repository: "https://github.com/trailofbits/homebrew-brew-verify",
    id: "754716714",
    owner: "2314423",
    workflows: &["backfill_signatures.yml"],
    branches: [
        ("main", Some(1_710_374_400)),
        ("backfill", Some(1_710_374_400)),
    ],
};

impl Signers {
    fn made(&self, by: &Attestation) -> bool {
        let is = |said: &Option<String>, wanted: &str| said.as_deref() == Some(wanted);
        is(&by.repository, self.repository)
            && is(&by.repository_id, self.id)
            && is(&by.owner_id, self.owner)
            && is(&by.runner, "github-hosted")
            && self.branches.iter().any(|(branch, until)| {
                let reference = format!("refs/heads/{branch}");
                is(&by.reference, &reference)
                    && until.is_none_or(|until| by.logged_at <= until)
                    && self.workflows.iter().any(|workflow| {
                        by.signer
                            == format!(
                                "{}/.github/workflows/{workflow}@{reference}",
                                self.repository
                            )
                    })
            })
    }
}

/// A compiled package, as its attestation is to name it.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Bottle<'a> {
    pub name: &'a str,
    pub version: &'a str,
    /// `None` when it is not known any more.
    pub rebuild: Option<u32>,
    /// The system it was made for: `arm64_tahoe`, `all`.
    pub tag: Option<&'a str>,
    pub sha256: &'a str,
    /// The repository of the tap that made it; `None` for Homebrew's own.
    pub tap: Option<&'a str>,
    /// It is the one Homebrew has now: those before were published without an attestation
    /// until December 2026.
    pub current: bool,
}

impl<'a> Bottle<'a> {
    /// What is downloaded for `formula`, if it was compiled by a tap.
    pub fn of(
        formula: &'a BrewFormula,
        theirs: Option<&'a Theirs>,
        tag: &'a Tag,
    ) -> Option<Bottle<'a>> {
        if theirs.is_some_and(|theirs| matches!(theirs.source, Source::Archive { .. })) {
            return None;
        }
        let bottle = formula.bottle.as_ref()?;
        Some(Bottle {
            name: &formula.name,
            version: &formula.version,
            rebuild: Some(formula.rebuild),
            tag: Some(bottle.tag.as_deref().unwrap_or(tag.as_str())),
            sha256: &bottle.sha256,
            // A tap can have a formula of its own for a package that Homebrew compiled.
            tap: (theirs.filter(|theirs| !is_of_homebrew(theirs.source.url())))
                .map(|theirs| theirs.file.repository.as_str()),
            current: theirs.is_none(),
        })
    }

    /// The same file, for whichever system: what is kept of it is kept once.
    fn of_any_system(self) -> Bottle<'a> {
        Bottle {
            rebuild: None,
            tag: None,
            ..self
        }
    }

    /// Whether `name` is the one of this package.
    fn is_named(&self, name: &str) -> bool {
        let rest = name.strip_prefix(&format!("{}--{}.", self.name, self.version));
        let Some((tag, rest)) = rest.and_then(|rest| rest.split_once(".bottle")) else {
            return false;
        };
        // One for all systems is attested by the names of those it was found the same for.
        let is_for = match self.tag {
            None | Some("all") => !tag.is_empty() && !tag.contains('.'),
            Some(wanted) => tag == wanted,
        };
        let Some(rebuild) = rest.strip_suffix(".tar.gz") else {
            return false;
        };
        let number = |text: &str| text.strip_prefix('.').and_then(|n| n.parse::<u32>().ok());
        let rebuild = match rebuild {
            "" => Some(0),
            rebuild => number(rebuild),
        };
        is_for
            && match (self.rebuild, self.tag) {
                (Some(wanted), tag) if tag != Some("all") => rebuild == Some(wanted),
                _ => rebuild.is_some(),
            }
    }

    /// The same, as those of before are named: with the digest of its address first.
    fn was_named(&self, name: &str) -> bool {
        let usual = HomebrewSettings::default().bottles;
        let image = self.name.replace('@', "/").replace('+', "x");
        let address = format!("{usual}/{image}/blobs/sha256:{}", self.sha256);
        // Reading what is in memory does not fail.
        let Ok(address) = ferro_security::hash_reader(address.as_bytes()) else {
            return false;
        };
        let named = name.strip_prefix(&format!("{address}--"));
        named.is_some_and(|name| {
            let all = self.tag == Some("all");
            self.is_named(name) && (!all || name.contains(".all.bottle"))
        })
    }

    /// The attestation of `text` that says who made it, or why there is none that holds.
    pub fn judge(&self, text: &str, trust: &TrustRoot) -> Result<Attestation, Found> {
        let wrong = |why: &str| Found::False(why.to_owned());
        let digests =
            Digests::sha256_hex(self.sha256).ok_or_else(|| wrong("its digest cannot be read"))?;
        // One of a kind to come is no proof, and is not a false one.
        let (verified, problems) = ferro_attest::verify_all(text, &digests, trust)
            .map_err(|error| Found::Unread(error.to_string()))?;
        let unread = |problem: &AttestError| {
            matches!(
                problem,
                AttestError::Unsupported(_) | AttestError::Malformed(_)
            )
        };
        if verified.is_empty() && !problems.is_empty() && problems.iter().all(unread) {
            return Err(Found::Unread(problems[0].to_string()));
        }
        let mut why = problems.first().map(ToString::to_string);
        for by in verified {
            let provenance = by.predicate.as_deref() == Some("https://slsa.dev/provenance/v1");
            let (made, named) = match self.tap {
                _ if !provenance || by.issuer.as_deref() != Some(GITHUB) => (false, false),
                None if BEFORE.made(&by) => (true, by.names.iter().any(|n| self.was_named(n))),
                None => (
                    CORE.made(&by),
                    by.names.iter().any(|name| self.is_named(name)),
                ),
                Some(tap) => (
                    by.from_repository(&format!("https://github.com/{tap}")),
                    by.names.iter().any(|name| self.is_named(name)),
                ),
            };
            if made && named {
                return Ok(by);
            }
            why = Some(match made {
                true => "it is about another package".to_owned(),
                false => format!(
                    "it is signed by {by}, not by what compiles the packages of {}",
                    self.tap.unwrap_or("Homebrew")
                ),
            });
        }
        Err(Found::False(
            why.unwrap_or_else(|| "it says nothing".to_owned()),
        ))
    }
}

/// What there is to say of who made a package.
#[derive(Debug)]
pub(crate) enum Found {
    By(Box<Attestation>),
    /// It was published without one.
    Nothing,
    /// The one it has does not hold.
    False(String),
    /// The one it has is of a kind that FERRO does not know.
    Unread(String),
    /// Nobody could be asked.
    Unreached(String),
    /// It was not looked for.
    NotAsked,
}

impl std::fmt::Display for Found {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Found::By(by) => write!(f, "made by {by}"),
            Found::Nothing => f.write_str("it was published without one"),
            Found::False(why) => write!(f, "it is refused: {why}"),
            Found::Unread(why) => write!(f, "{why}: a newer FERRO may (`ferro self update`)"),
            Found::Unreached(why) => write!(f, "it could not be asked for: {why}"),
            Found::NotAsked => f.write_str("it was not asked for"),
        }
    }
}

/// Whether the registry of Homebrew, and nothing else, is asked for a package.
pub(crate) fn usual(urls: &[String], downloader: &Downloader) -> bool {
    !downloader.has_mirror() && urls.iter().all(|url| is_of_homebrew(url))
}

fn is_of_homebrew(url: &str) -> bool {
    let registry = HomebrewSettings::default().bottles;
    (url.strip_prefix(&registry)).is_some_and(|rest| rest.starts_with('/'))
}

/// A place for what comes, of this process and of this very look-up alone.
fn place_for(tmp: &Path, sha256: &str) -> PathBuf {
    static COUNT: AtomicU64 = AtomicU64::new(0);
    let (of, count) = (std::process::id(), COUNT.fetch_add(1, Ordering::Relaxed));
    tmp.join(format!("attested-{sha256}-{of}-{count}.json"))
}

/// How the attestations of the packages of Homebrew are looked for, and where they are kept.
pub(crate) struct Proofs {
    mode: Attestations,
    /// Who wants one of each package, when one is.
    required_by: String,
    kept: PathBuf,
    tmp: PathBuf,
    trust: TrustRoot,
    /// Homebrew publishes one for each package it compiles for this system.
    each: bool,
    /// Where the files of the taps are read.
    taps: String,
}

impl Proofs {
    /// What the registry has beside the package, or what is kept of it.
    pub fn find(&self, bottle: &Bottle<'_>, urls: &[String], downloader: &Downloader) -> Found {
        if self.mode == Attestations::Off {
            return Found::NotAsked;
        }
        if let Some(by) = self.known(bottle) {
            return Found::By(Box::new(by));
        }
        let file = place_for(&self.tmp, bottle.sha256);
        let mirrored = Mirror::attestation(bottle.sha256);
        let mut found = Found::Unreached("the mirror of the packages has none".to_owned());
        if let Ok(Some(_)) = downloader.from_mirror(&mirrored, LARGEST, &file) {
            let text = std::fs::read_to_string(&file).unwrap_or_default();
            // One that proves nothing is what whoever writes there made of it.
            if let Ok(by) = bottle.of_any_system().judge(&text, &self.trust) {
                let _ = std::fs::remove_file(&file);
                self.keep(bottle, &text);
                return Found::By(Box::new(by));
            }
            if text == NONE {
                found = Found::Nothing;
            }
        }
        for url in urls {
            let Some((image, _)) = url.split_once("/blobs/") else {
                continue;
            };
            let now = match published(image, bottle, downloader, &file) {
                Ok(Some(text)) => match bottle.judge(&text, &self.trust) {
                    Ok(by) => {
                        self.keep(bottle, &text);
                        Found::By(Box::new(by))
                    }
                    Err(found) => found,
                },
                Ok(None) => Found::Nothing,
                Err(error) => Found::Unreached(error.to_string()),
            };
            // What a mirror does not have, or has wrong, is asked where it comes from.
            match now {
                Found::By(_) => {
                    found = now;
                    break;
                }
                Found::Unreached(_) if !matches!(found, Found::Unreached(_)) => {}
                _ => found = now,
            }
        }
        let _ = std::fs::remove_file(&file);
        found
    }

    /// The same, for who asks for them.
    pub fn asked(mut self) -> Proofs {
        if self.mode == Attestations::Off {
            self.mode = Attestations::Check;
        }
        self
    }

    /// The one that was kept, verified again.
    pub fn known(&self, bottle: &Bottle<'_>) -> Option<Attestation> {
        let text = std::fs::read_to_string(self.file(bottle)).ok()?;
        bottle.of_any_system().judge(&text, &self.trust).ok()
    }

    /// Whether `text` says who made it.
    pub fn holds(&self, bottle: &Bottle<'_>, text: &str) -> bool {
        bottle.of_any_system().judge(text, &self.trust).is_ok()
    }

    /// Whether one is looked for of a package that is in the cache: it was, when it came.
    pub fn asks_again(&self) -> bool {
        self.mode == Attestations::Required
    }

    /// Whether each current package of this system has one.
    pub fn of_each(&self) -> bool {
        self.each
    }

    fn file(&self, bottle: &Bottle<'_>) -> PathBuf {
        kept_at(&self.kept, bottle.sha256)
    }

    fn keep(&self, bottle: &Bottle<'_>, text: &str) {
        let file = self.file(bottle);
        let made = file.parent().map(std::fs::create_dir_all).transpose();
        if let Err(error) = made.and_then(|_| std::fs::write(&file, text)) {
            tracing::debug!("the attestation of {} is not kept: {error}", bottle.name);
        }
    }

    /// The refusal of a package that nobody can have attested, when one is wanted.
    pub fn none(&self, name: &str) -> Error {
        Error::NotAttested {
            name: name.to_owned(),
            reason: "it is not a package that a tap compiled".to_owned(),
            required_by: self.required_by.clone(),
        }
    }

    /// Refuses a package without one when its tap says that each of its own has one: its
    /// `attestations.json` does, as `brew tap-new` writes it.
    pub fn settle_with_its_tap(
        &self,
        bottle: &Bottle<'_>,
        found: &Found,
        downloader: &Downloader,
    ) -> Result<(), Error> {
        let Some(tap) = bottle.tap else {
            return Ok(());
        };
        if matches!(found, Found::By(_) | Found::NotAsked) {
            return Ok(());
        }
        let address = format!("{}/{tap}/HEAD/attestations.json", self.taps);
        let time = Duration::from_secs(10);
        let mut answers = downloader.first_of(vec![vec![address]], 1, 1 << 16, time);
        let Some(Small::Found { content, .. }) = answers.pop() else {
            return Ok(());
        };
        let said: Value = serde_json::from_slice(&content).unwrap_or_default();
        match said.get("required") {
            Some(Value::Bool(true)) => Err(Error::NotAttested {
                name: bottle.name.to_owned(),
                reason: found.to_string(),
                required_by: format!("{tap} says that each of its packages has one"),
            }),
            _ => Ok(()),
        }
    }

    /// Whether what was `found` lets the package in. `usual`: the registry of Homebrew is
    /// what was asked, and nothing stands between it and this machine.
    pub fn settle(&self, bottle: &Bottle<'_>, found: &Found, usual: bool) -> Result<(), Error> {
        let name = bottle.name.to_owned();
        let lacks = |reason: String, required_by: String| {
            Err(Error::NotAttested {
                name: name.clone(),
                reason,
                required_by,
            })
        };
        let of_each = || {
            "Homebrew publishes one with each of its current packages: `ferro update` first, if \
             it was long ago; `ferro config set security.attestations off` installs them without"
                .to_owned()
        };
        let must = usual && self.each && bottle.tap.is_none() && bottle.current;
        let reason = match found {
            Found::NotAsked => return Ok(()),
            Found::By(by) => {
                tracing::info!(package = name, %by, "build attestation verified");
                return Ok(());
            }
            Found::False(problem) => {
                return Err(Error::Attestation {
                    name,
                    problem: problem.clone(),
                });
            }
            Found::Nothing | Found::Unread(_) | Found::Unreached(_) => found.to_string(),
        };
        match self.mode {
            Attestations::Required => lacks(reason, self.required_by.clone()),
            _ if must => lacks(reason, of_each()),
            _ => {
                tracing::info!(package = name, "no build attestation: {reason}");
                Ok(())
            }
        }
    }
}

fn kept_at(directory: &Path, sha256: &str) -> PathBuf {
    directory.join(format!("{}.json", sha256.to_ascii_lowercase()))
}

/// The attestation that `image` (`https://ghcr.io/v2/homebrew/core/jq`) has in the manifest of
/// this very package: `None` when there is none.
fn published(
    image: &str,
    bottle: &Bottle<'_>,
    downloader: &Downloader,
    file: &Path,
) -> Result<Option<String>, DownloadError> {
    let ask = |reference: &str, kind: &str| -> Result<Option<Value>, DownloadError> {
        let accept = format!("application/vnd.oci.image.{kind}.v1+json");
        let wanted = Ask {
            accept: Some(&accept),
            limit: Some(LARGEST),
            ..Ask::default()
        };
        let url = format!("{image}/manifests/{reference}");
        match downloader.ask(&url, &wanted, file, &mut |_, _| {}) {
            Ok(_) => {}
            Err(DownloadError::Status { status: 404, .. }) => return Ok(None),
            Err(error) => return Err(error),
        }
        let text = std::fs::read(file).unwrap_or_default();
        // The page of who stands in between, such as the one to log in: not its answer.
        let read = serde_json::from_slice(&text).map_err(|_| DownloadError::Network {
            url,
            message: "what it answers cannot be read".to_owned(),
        })?;
        Ok(Some(read))
    };
    let rebuild = match bottle.rebuild.unwrap_or(0) {
        0 => String::new(),
        rebuild => format!("-{rebuild}"),
    };
    let Some(index) = ask(&format!("{}{rebuild}", bottle.version), "index")? else {
        return Ok(None);
    };
    let Some(own) = own_manifest(&index, bottle) else {
        return Ok(None);
    };
    let manifest = ask(own, "manifest")?.unwrap_or_default();
    let text = manifest.pointer("/annotations/sh.brew.attestation");
    Ok(text.and_then(Value::as_str).map(str::to_owned))
}

/// Which manifest of `index` is about this package. Several systems can have the very same
/// file, each with its own: the digest alone does not tell.
fn own_manifest<'i>(index: &'i Value, bottle: &Bottle<'_>) -> Option<&'i str> {
    fn said<'m>(manifest: &'m Value, what: &str) -> Option<&'m str> {
        manifest.get("annotations")?.get(what)?.as_str()
    }
    let all = index.get("manifests")?.as_array()?;
    let of_file = |manifest: &&Value| {
        let digest = said(manifest, "sh.brew.bottle.digest");
        digest.is_some_and(|digest| digest.eq_ignore_ascii_case(bottle.sha256))
    };
    let of_system = |manifest: &&Value| {
        let name = said(manifest, "org.opencontainers.image.ref.name");
        let name = name.and_then(|name| name.strip_prefix(bottle.version)?.strip_prefix('.'));
        let tag = name.and_then(|name| name.split('.').next());
        tag.is_some() && tag == bottle.tag
    };
    let mut same = all.iter().filter(of_file);
    let own = same.clone().find(of_system).or_else(|| same.next())?;
    let digest = own.get("digest")?.as_str()?;
    let hex = digest.strip_prefix("sha256:")?;
    (hex.len() == 64 && hex.bytes().all(|b| b.is_ascii_hexdigit())).then_some(digest)
}

impl Ferro {
    pub(crate) fn brew_proofs(&self, tag: &Tag) -> Proofs {
        let (mode, required_by) = self.attestations();
        let without = self.brew_settings().is_set("NO_VERIFY_ATTESTATIONS");
        Proofs {
            mode: match mode {
                Attestations::Check if without => Attestations::Off,
                mode => mode,
            },
            required_by,
            kept: self.paths.cache().join("attestations"),
            tmp: self.paths.tmp(),
            trust: TrustRoot::sigstore(),
            taps: self.config.homebrew.taps.clone(),
            each: tag.is_linux()
                || (tag.as_str().starts_with("arm64_") && tag.macos() >= Some(COMPILED_FOR)),
        }
    }
}

#[cfg(test)]
mod tests;
