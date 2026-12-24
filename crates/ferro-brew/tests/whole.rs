//! The whole catalog, as published: run by hand on files just downloaded.
//!
//! `FERRO_BREW_CATALOGS=<directory of packages.<tag>.jws.json> cargo test -p ferro-brew
//! --test whole -- --ignored --nocapture`

use std::collections::BTreeSet;
use std::time::Instant;

use ferro_brew::{Catalog, Index, Tag, jws, leaving, version};
use ferro_model::{Arch, Os, Platform, RetiredState, format_date};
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

        told(&index, &catalog, &format_date(catalog.generated_at));
    }
}

/// Every deprecated or disabled formula and cask is told in a sentence, in words rather than
/// in the keywords of Homebrew, and a search marks those that still install.
fn told(index: &Index, catalog: &Catalog, today: &str) {
    let formulas = catalog.formulas.iter().map(|formula| {
        let retired = leaving::formula(index, formula, today).expect("a readable index");
        (&formula.name, retired, formula.is_deprecated(today))
    });
    let casks = catalog.casks.iter().map(|cask| {
        let retired = leaving::cask(index, cask, today).expect("a readable index");
        (&cask.token, retired, cask.is_deprecated(today))
    });
    let mut marked = [BTreeSet::new(), BTreeSet::new()];
    for (name, retired, deprecated) in formulas.chain(casks) {
        let state = retired.as_ref().map(|r| r.state);
        assert_eq!(
            state == Some(RetiredState::Deprecated),
            deprecated,
            "{name}"
        );
        let Some(retired) = retired else { continue };
        // One word alone would be a keyword.
        assert!(retired.because.contains(' '), "{name}: {retired}");
        assert_ne!(retired.replacement.as_ref(), Some(name), "{retired}");
    }
    let all = usize::MAX;
    let hits = [
        index.search("", today, all).expect("a readable index"),
        index
            .search_casks("", today, all)
            .expect("a readable index"),
    ];
    for (marked, hits) in marked.iter_mut().zip(hits) {
        marked.extend(
            hits.into_iter()
                .filter(|h| h.retired.is_some())
                .map(|h| h.name),
        );
    }
    let formulas = catalog.formulas.iter();
    let formulas = formulas.filter(|f| f.is_deprecated(today) && f.bottle.is_some());
    let formulas = formulas.filter(|f| !f.incompatible).map(|f| f.name.clone());
    let casks = catalog.casks.iter();
    let casks = casks.filter(|c| c.is_deprecated(today) && !c.incompatible);
    let casks = casks.map(|c| c.token.clone());
    assert_eq!(marked, [formulas.collect(), casks.collect()]);
}
