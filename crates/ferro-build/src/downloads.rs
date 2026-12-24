//! What builds share: the crates they downloaded, and nothing a build wrote. Each build
//! has a Cargo cache of its own, thrown away with it. FERRO copies into it the crates it
//! has already, and copies the new ones back once they are fetched, before any code of
//! the package runs.
//!
//! Cargo does not check again a crate it finds in its cache: FERRO does, both ways,
//! against the SHA-256 `Cargo.lock` gives for it. The index of a registry and the
//! repositories of Git dependencies have no digest to be checked against: each build
//! fetches its own.

use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};

use ferro_security::{Hasher, Sha256Hex};
use toml::Table;

/// The crates kept, for all the builds: `<registry>/<SHA-256>.crate`, where the registry
/// is called as Cargo does (`index.crates.io-1949cf8c6b5b557f`).
#[derive(Clone, Copy, Debug)]
pub(crate) struct Downloads<'a> {
    pub directory: &'a Path,
    /// The Cargo cache of the build.
    pub cargo_home: &'a Path,
    /// The directory of its sources, where `Cargo.lock` is.
    pub sources: &'a Path,
}

/// A file this large is no crate, nor a `Cargo.lock`.
const LARGEST: u64 = 256 * 1024 * 1024;

/// A package of `Cargo.lock`: the name of its file, and the digest it must have.
struct Locked {
    file: String,
    digest: Sha256Hex,
}

impl Downloads<'_> {
    /// Gives the build the crates of its `Cargo.lock` that are kept already.
    pub fn give(&self) {
        let locked = self.locked();
        for registry in names(self.directory) {
            let kept = self.directory.join(&registry);
            let cache = self.cargo_home.join("registry/cache").join(&registry);
            for Locked { file, digest } in &locked {
                let source = kept.join(format!("{digest}.crate"));
                if !source.exists() {
                    continue;
                }
                match verified(&source, digest) {
                    Some(data) => {
                        let _ = fs::create_dir_all(&cache);
                        let _ = fs::write(cache.join(file), data);
                    }
                    // Not what it is called: the build downloads it.
                    None => {
                        let _ = fs::remove_file(&source);
                    }
                }
            }
        }
    }

    /// Keeps the crates the build has fetched, those only whose digest is known.
    pub fn keep(&self) {
        let locked = self.locked();
        let Ok(home) = self.cargo_home.canonicalize() else {
            return;
        };
        let cache = home.join("registry/cache");
        for registry in names(&cache) {
            let kept = self.directory.join(&registry);
            for Locked { file, digest } in &locked {
                let (source, target) = (
                    cache.join(&registry).join(file),
                    kept.join(format!("{digest}.crate")),
                );
                // No link on the way: it stays inside the cache of the build.
                if target.exists() || source.canonicalize().ok().as_ref() != Some(&source) {
                    continue;
                }
                let Some(data) = verified(&source, digest) else {
                    continue;
                };
                let aside = kept.join(format!(".{}", std::process::id()));
                let _ = fs::create_dir_all(&kept)
                    .and_then(|()| fs::write(&aside, data))
                    .and_then(|()| fs::rename(&aside, &target));
            }
        }
    }

    fn locked(&self) -> Vec<Locked> {
        let text = regular(&self.sources.join("Cargo.lock"))
            .and_then(|data| String::from_utf8(data).ok())
            .unwrap_or_default();
        let table: Table = text.parse().unwrap_or_default();
        let packages = table.get("package").and_then(|p| p.as_array());
        let locked = packages.into_iter().flatten().filter_map(|package| {
            let text = |key: &str| package.get(key)?.as_str();
            let file = format!("{}-{}.crate", text("name")?, text("version")?);
            let digest = Sha256Hex::parse(text("checksum")?).ok()?;
            is_name(&file).then_some(Locked { file, digest })
        });
        locked.collect()
    }
}

/// The directories of `directory`, those with a plain name.
fn names(directory: &Path) -> Vec<String> {
    let entries = fs::read_dir(directory).into_iter().flatten().flatten();
    let mut names: Vec<String> = entries
        .filter(|entry| entry.file_type().is_ok_and(|kind| kind.is_dir()))
        .filter_map(|entry| entry.file_name().into_string().ok())
        .filter(|name| is_name(name))
        .collect();
    names.sort();
    names
}

fn is_name(name: &str) -> bool {
    let plain = |b: u8| b.is_ascii_alphanumeric() || b"-_.+".contains(&b);
    !name.is_empty() && !name.starts_with('.') && name.bytes().all(plain)
}

/// The content of a file that is one, and not a link nor a pipe a build left there.
fn regular(path: &Path) -> Option<Vec<u8>> {
    let meta = fs::symlink_metadata(path).ok()?;
    if !meta.is_file() || meta.len() > LARGEST {
        return None;
    }
    let mut data = Vec::new();
    let file = fs::File::open(path).ok()?;
    file.take(LARGEST).read_to_end(&mut data).ok()?;
    Some(data)
}

/// The content of `path`, when it is the one of `digest`.
fn verified(path: &Path, digest: &Sha256Hex) -> Option<Vec<u8>> {
    let data = regular(path)?;
    let mut hasher = Hasher::new();
    hasher.update(&data);
    (hasher.finish() == *digest).then_some(data)
}

/// Where the crates of all the builds are kept, in FERRO's directory. FERRO 0.40 and
/// older shared a whole Cargo cache there, that any build could write: it goes away.
pub fn shared_downloads(root: &Path) -> PathBuf {
    let cache = root.join("build-cache");
    let _ = fs::remove_dir_all(cache.join("cargo"));
    cache.join("crates")
}

#[cfg(test)]
mod tests {
    use ferro_testkit::{TempDir, sha256};

    use super::*;

    #[test]
    fn only_crates_whose_digest_is_known_go_from_a_build_to_another() {
        let dir = TempDir::new("downloads");
        let kept = dir.path().join("kept");
        let build = |name: &str| {
            let place = dir.path().join(name);
            fs::create_dir_all(place.join("cargo/registry/cache/host-1")).unwrap();
            fs::create_dir_all(place.join("src")).unwrap();
            let package = |name: &str, digest: &str| {
                format!(
                    "[[package]]\nname = \"{name}\"\nversion = \"1.0.0\"\nchecksum = \"{digest}\"\n"
                )
            };
            let lock = [
                package("good", &sha256(b"good")),
                package("bad", &sha256(b"what it should be")),
                package("linked", &sha256(b"outside")),
                package("../up", &sha256(b"good")),
            ];
            fs::write(place.join("src/Cargo.lock"), lock.concat()).unwrap();
            place
        };
        let give_or_keep = |place: &Path, keep: bool| {
            let (home, sources) = (place.join("cargo"), place.join("src"));
            let downloads = Downloads {
                directory: &kept,
                cargo_home: &home,
                sources: &sources,
            };
            if keep {
                downloads.keep()
            } else {
                downloads.give()
            }
        };
        let one = build("one");
        let cache = one.join("cargo/registry/cache/host-1");
        fs::write(cache.join("good-1.0.0.crate"), "good").unwrap();
        fs::write(cache.join("bad-1.0.0.crate"), "changed by the build").unwrap();
        fs::write(cache.join("unlocked-1.0.0.crate"), "x").unwrap();
        fs::write(dir.path().join("secret"), "outside").unwrap();
        std::os::unix::fs::symlink(dir.path().join("secret"), cache.join("linked-1.0.0.crate"))
            .unwrap();
        fs::create_dir_all(one.join("cargo/registry/src/host-1/good-1.0.0")).unwrap();
        give_or_keep(&one, true);
        let good = kept.join(format!("host-1/{}.crate", sha256(b"good")));
        assert_eq!(fs::read(&good).unwrap(), b"good");
        assert_eq!(fs::read_dir(kept.join("host-1")).unwrap().count(), 1);

        let two = build("two");
        give_or_keep(&two, false);
        let given = two.join("cargo/registry/cache/host-1");
        assert_eq!(fs::read(given.join("good-1.0.0.crate")).unwrap(), b"good");
        assert_eq!(fs::read_dir(&given).unwrap().count(), 1);

        // Changed where it is kept: neither given nor kept any longer.
        fs::write(&good, "evil").unwrap();
        let three = build("three");
        give_or_keep(&three, false);
        let given = three.join("cargo/registry/cache/host-1");
        assert_eq!(fs::read_dir(given).unwrap().count(), 0);
        assert!(!good.exists());
    }
}
