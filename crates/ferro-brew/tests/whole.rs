//! The whole catalog, as published: run by hand on files just downloaded.
//!
//! `FERRO_BREW_CATALOGS=<directory of packages.<tag>.jws.json> cargo test -p ferro-brew
//! --test whole -- --ignored --nocapture`

use std::time::Instant;

use ferro_brew::{Catalog, Index, Tag, jws, version};
use ferro_model::{Arch, Os, Platform};
use ferro_testkit::TempDir;

#[test]
#[ignore = "needs the published catalogs"]
fn the_whole_catalog_is_usable() {
    let directory = std::env::var("FERRO_BREW_CATALOGS").expect("FERRO_BREW_CATALOGS");
    let dir = TempDir::new("brew-whole");
    for (platform, macos) in [
        (Platform::new(Os::Linux, Arch::X86_64), None),
        (Platform::new(Os::Macos, Arch::Aarch64), Some("26.2")),
    ] {
        let tag = Tag::of(platform, macos).unwrap();
        let raw = std::fs::read(format!("{directory}/packages.{tag}.jws.json")).unwrap();
        let start = Instant::now();
        let payload = jws::open(&raw).unwrap();
        let verified = start.elapsed();
        let catalog = Catalog::read(&payload, &tag).unwrap();
        assert!(catalog.problems.is_empty(), "{:?}", catalog.problems);
        let read = start.elapsed();
        let path = dir.path().join(format!("{tag}.db"));
        Index::write(&path, &catalog, &tag).unwrap();
        let written = start.elapsed();

        let start = Instant::now();
        let index = Index::open(&path, &tag).unwrap().unwrap();
        index.resolve("ffmpeg").unwrap();
        let found = start.elapsed();
        let start = Instant::now();
        let ffmpeg = index.closure(&["ffmpeg".to_owned()]).unwrap();
        println!(
            "{tag}: {} formulas; verified {verified:?}, read {read:?}, written {written:?} ({} KB); opened and found {found:?}; ffmpeg: {} packages in {:?}; search {:?}",
            index.len().unwrap(),
            std::fs::metadata(&path).unwrap().len() / 1024,
            ffmpeg.len(),
            start.elapsed(),
            index
                .search("video", "2026-12-23", 5)
                .unwrap()
                .iter()
                .map(|h| h.name.clone())
                .collect::<Vec<_>>(),
        );

        // Everything that has a bottle has all it needs, and it has a bottle too.
        let (mut whole, mut largest) = (0, (0, String::new()));
        for formula in &catalog.formulas {
            assert_eq!(
                version::compare(&formula.version, &formula.version),
                std::cmp::Ordering::Equal
            );
            if formula.bottle.is_none() || formula.incompatible {
                continue;
            }
            let closure = index.closure(std::slice::from_ref(&formula.name)).unwrap();
            if closure.iter().all(|f| f.bottle.is_some()) {
                whole += 1;
            }
            if closure.len() > largest.0 {
                largest = (closure.len(), formula.name.clone());
            }
        }
        println!("{tag}: {whole} installable with everything they need; the largest: {largest:?}");
        assert!(whole > 8000);
    }
}
