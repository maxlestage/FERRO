//! The last catalog Homebrew had for Intel Macs, for which it no longer compiles: that of the
//! evening of 27 August 2026. The bottles it names are still served, and never corrected.
//!
//! Homebrew keeps no signed catalog of that day. This one was made again from the text of its
//! formulas, at the last commit that has these bottles (`scripts/last-intel.sh` makes it, and
//! says how): that a digest is that of Homebrew's file is the word of FERRO, not a signature of
//! Homebrew.
//!
//! It takes the place of nothing: it is beside the catalog of today ([`Index::with_last`]), and
//! what is in it is given only to who asks for it ([`Index::taking_last`]).

use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use ferro_security::Hasher;
use serde_json::{Map, Value};

use crate::{BrewError, Catalog, Index, Tag};

/// In the program for these Macs alone: it is of no use to the others.
#[cfg(all(target_os = "macos", target_arch = "x86_64"))]
const EMBEDDED: Option<&[u8]> = Some(include_bytes!("../data/last-intel.json.xz"));
#[cfg(not(all(target_os = "macos", target_arch = "x86_64")))]
const EMBEDDED: Option<&[u8]> = None;

/// When it was made, in seconds since 1970: that of the last commit it is made from.
pub const MADE: i64 = 1_787_864_664;

/// Far more than it takes.
const LARGEST: u64 = 64 << 20;

/// The oldest macOS it is for.
pub const OLDEST: u32 = 14;

/// Reads it for `tag`: what a macOS has of its own is in `on`, by its name.
pub fn read(compressed: &[u8], tag: &Tag) -> Result<Catalog, BrewError> {
    let unread = |why: String| BrewError::Catalog(format!("the last one for Intel Macs: {why}"));
    let text = ferro_archive::unxz(compressed, LARGEST).map_err(|e| unread(e.to_string()))?;
    let mut document: Value = serde_json::from_slice(&text).map_err(|e| unread(e.to_string()))?;
    document["metadata"]["bottle_tag"] = tag.as_str().into();
    let formulas = document["formulae"].as_object_mut();
    for formula in formulas.into_iter().flat_map(Map::values_mut) {
        let Some(formula) = formula.as_object_mut() else {
            continue;
        };
        let mut own = formula.remove("on").unwrap_or_default();
        let own = own.get_mut(tag.as_str()).and_then(Value::as_object_mut);
        formula.extend(own.map(std::mem::take).unwrap_or_default());
        formula.retain(|_, value| !value.is_null());
    }
    let mut catalog = Catalog::read(&document.to_string(), tag)?;
    let day = ferro_model::format_date(catalog.generated_at);
    for formula in &mut catalog.formulas {
        formula.last = Some(day.clone());
    }
    Ok(catalog)
}

/// Where its index is. Another FERRO can have another one, whose index is not this one.
pub(crate) fn file(directory: &Path, tag: &Tag) -> PathBuf {
    static NAMED: OnceLock<Option<String>> = OnceLock::new();
    let digest = NAMED.get_or_init(|| {
        let mut hasher = Hasher::new();
        hasher.update(EMBEDDED?);
        Some(hasher.finish().to_string()[..8].to_owned())
    });
    let mark = digest.as_ref().map(|digest| format!("-{digest}"));
    directory.join(format!("{tag}.last{}.db", mark.unwrap_or_default()))
}

/// The index of it, made the first time; `None` when there is none for this system. That it
/// cannot be made or read does not keep anybody from the catalog of today.
pub(crate) fn open(directory: &Path, tag: &Tag) -> Option<Index> {
    let path = file(directory, tag);
    let known = Index::open(&path, tag).ok().flatten();
    let compressed = match known {
        Some(index) => return Some(index),
        None => EMBEDDED.filter(|_| tag.is_intel_mac() && tag.macos() >= Some(OLDEST))?,
    };
    let made = read(compressed, tag).and_then(|catalog| {
        Index::write(&path, &catalog, tag)?;
        forget_others(directory, &path);
        Index::open(&path, tag)
    });
    made.unwrap_or_else(|error| {
        tracing::warn!("what Homebrew last compiled for Intel Macs is not known: {error}");
        None
    })
}

/// The same, beside a catalog made at `today`. One from before has these bottles itself: there
/// is nothing that is the last.
pub(crate) fn beside(today: i64, directory: &Path, tag: &Tag) -> Option<Index> {
    match today >= MADE {
        true => open(directory, tag),
        false => None,
    }
}

/// Removes the index an earlier FERRO made of another one, or for the macOS this Mac had.
fn forget_others(directory: &Path, kept: &Path) {
    let entries = std::fs::read_dir(directory).into_iter().flatten().flatten();
    for path in entries.map(|entry| entry.path()) {
        let name = path.file_name().unwrap_or_default().to_string_lossy();
        let made = name
            .strip_suffix(".db")
            .and_then(|name| name.split_once('.'));
        let made = made.is_some_and(|(tag, rest)| {
            rest.starts_with("last-") && Tag::parse(tag).is_some_and(|tag| tag.is_intel_mac())
        });
        if made && path != kept {
            let _ = std::fs::remove_file(&path);
        }
    }
}

#[cfg(test)]
mod tests {
    use ferro_testkit::TempDir;

    use super::*;
    use crate::service::Service;
    use crate::{Lookup, Prefix};

    const FILE: &[u8] = include_bytes!("../data/last-intel.json.xz");

    /// The file that is in the program for Intel Macs, which no other test there reads.
    #[test]
    fn the_file_of_the_program_is_read_on_each_macos() {
        let licence = include_str!("../data/last-intel.LICENSE.txt");
        let text = ferro_archive::unxz(FILE, LARGEST).unwrap();
        let document: Value = serde_json::from_slice(&text).unwrap();
        // Whoever has the program has the notice too.
        assert_eq!(document["metadata"]["licence"], licence);
        assert!(licence.contains("Homebrew contributors"));

        let mut bottles = Vec::new();
        for tag in ["sonoma", "sequoia", "tahoe"] {
            let tag = Tag::parse(tag).unwrap();
            let catalog = read(FILE, &tag).unwrap();
            assert_eq!(catalog.problems, [""; 0], "{tag}");
            assert_eq!(catalog.homebrew_version, "6.0.20");
            assert_eq!(catalog.generated_at, MADE);
            assert!(catalog.formulas.len() > 8_000);
            let named = |name: &str| catalog.formulas.iter().find(|f| f.name == name).unwrap();
            assert_eq!(named("ffmpeg").version, "9.0.1_1");
            let all = catalog.formulas.iter();
            assert!(all.clone().all(|f| f.last.as_deref() == Some("2026-08-27")));
            // Each is one of a file, and what it needs is there too.
            assert!(all.clone().all(|f| f.bottle.is_some()));
            let names: std::collections::HashSet<_> = all.clone().map(|f| &f.name).collect();
            let needs = all.clone().flat_map(|f| &f.dependencies);
            let missing: Vec<_> = needs.filter(|need| !names.contains(need)).collect();
            assert!(missing.len() < 40, "{missing:?}");
            // The file of an old macOS still serves.
            assert!(named("tcc").bottle.is_some());
            // The folder of the user has its place in a service: nothing else expands it.
            let prefix = Prefix::new(Path::new("/usr/local"));
            let home = Path::new("/Users/marie");
            let services = all.filter_map(|f| {
                let service = Service::read(f, &prefix, home, false)?;
                Some((&*f.name, format!("{service:?}")))
            });
            let services: Vec<_> = services.collect();
            assert!(services.len() > 300);
            for (name, service) in &services {
                assert!(!service.contains("$HOME"), "{name}: {service}");
            }
            let of_user = services.iter().filter(|(_, s)| s.contains("/Users/marie"));
            assert!(of_user.count() > 5);
            // This one is compiled for each macOS.
            bottles.push(named("bioperl").bottle.clone().unwrap().sha256);
        }
        bottles.dedup();
        assert_eq!(bottles.len(), 3);
    }

    #[test]
    fn its_index_is_made_once_and_is_not_that_of_another_program() {
        let dir = TempDir::new("last-intel");
        let tag = Tag::parse("sonoma").unwrap();
        let catalog = read(FILE, &tag).unwrap();
        let other = dir.path().join("sonoma.last-0.db");
        // This Mac had another macOS then.
        let before = dir.path().join("ventura.last-0.db");
        let today = dir.path().join("sonoma.db");
        let mine = file(dir.path(), &tag);
        for path in [&other, &before, &today, &mine] {
            Index::write(path, &catalog, &tag).unwrap();
        }
        forget_others(dir.path(), &mine);
        assert!(!other.exists() && !before.exists() && today.exists() && mine.exists());
        let index = open(dir.path(), &tag).unwrap();
        assert!(matches!(index.resolve("node@latest"), Ok(Lookup::Unknown)));
        assert!(index.get("ffmpeg").unwrap().unwrap().last.is_some());
        // That of a Mac is not for another system.
        let linux = Tag::parse("x86_64_linux").unwrap();
        assert!(EMBEDDED.is_some() || open(&dir.path().join("none"), &tag).is_none());
        assert!(open(&dir.path().join("none"), &linux).is_none());
    }

    #[test]
    fn what_a_macos_has_of_its_own_takes_the_place_of_the_rest() {
        let formula = r#"{"stable_version": "1", "bottle_checksum": "@", "caveats": "old",
            "on": {"tahoe": {"caveats": null, "bottle_checksum": "%"}}}"#;
        let formula = formula.replace('@', &"a".repeat(64));
        let formula = formula.replace('%', &"b".repeat(64));
        let text = format!(
            r#"{{"metadata": {{"bottle_tag": "sonoma", "homebrew_version": "6", "generated_at": 9}},
                "formulae": {{"tool": {formula}}}}}"#
        );
        let mut packed = ferro_testkit::xz(text.as_bytes());
        let of = |tag: &str| {
            let catalog = read(&packed, &Tag::parse(tag).unwrap()).unwrap();
            let tool = catalog.formulas[0].clone();
            (tool.bottle.unwrap().sha256[..1].to_owned(), tool.caveats)
        };
        assert_eq!(of("sonoma"), ("a".to_owned(), Some("old".to_owned())));
        assert_eq!(of("tahoe"), ("b".to_owned(), None));
        packed.truncate(packed.len() / 2);
        let error = read(&packed, &Tag::parse("tahoe").unwrap()).unwrap_err();
        assert!(error.to_string().contains("for Intel Macs"), "{error}");
    }
}
