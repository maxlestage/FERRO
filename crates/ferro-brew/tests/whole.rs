//! The whole catalog, as published: run by hand on files just downloaded.
//!
//! `FERRO_BREW_CATALOGS=<directory of packages.<tag>.jws.json> cargo test -p ferro-brew
//! --test whole -- --ignored --nocapture`

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::Path;
use std::time::Instant;

use ferro_brew::cask::{self, CaskEntry, CaskSystem};
use ferro_brew::caskroom::{self, Context, Order, Places};
use ferro_brew::plan::{self, System};
use ferro_brew::{BrewError, Catalog, Index, Prefix, Tag, jws, leaving, survey, version};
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

        let today = format_date(catalog.generated_at);
        told(&index, &catalog, &today);
        refused(&catalog, &tag, macos.map(|_| (26, 2)), &today);
    }
}

/// What is refused in the default place, and how often for each reason.
fn refused(catalog: &Catalog, tag: &Tag, macos: Option<(u32, u32)>, today: &str) {
    let prefix = Prefix::new(Path::new(tag.default_prefix()));
    let system = System {
        prefix: &prefix,
        tag,
        needs: ferro_brew::runtime::Needs::default(),
        today,
        command_line_tools: true,
        xcode: Some("26.2".into()),
        held: HashMap::new(),
        moving: HashMap::new(),
    };
    let of_casks = CaskSystem {
        linux: macos.is_none(),
        macos,
        arm: macos.is_some(),
        prefix: &prefix,
        today,
    };
    let formulas = (catalog.formulas.iter()).map(|f| (&f.name, plan::refusal(f, &system)));
    let casks = (catalog.casks.iter()).map(|c| {
        let refusal = cask::refusal(c, &of_casks);
        (&c.token, refusal.or_else(|| refused_there(c, &of_casks)))
    });
    // Control: what changes a place of the system.
    let step = serde_json::json!({"type": "touch", "path": {"path": "/etc/x"}});
    let bad = CaskEntry {
        token: "bad".into(),
        version: "1".into(),
        artifacts: vec![serde_json::json!({"uninstall_postflight_steps": [{"steps": [step]}]})],
        ..CaskEntry::default()
    };
    assert!(kept_there(&bad, &of_casks).is_some());
    // What Homebrew disabled can be there already.
    let here = (catalog.casks.iter()).filter(|c| !of_casks.linux || !cask::is_only_for_macos(c));
    let kept = here.map(|c| (&c.token, kept_there(c, &of_casks)));
    for (kind, all) in [
        ("formulas", formulas.collect::<Vec<_>>()),
        ("casks", casks.collect()),
        ("installed casks", kept.collect()),
    ] {
        let mut reasons: BTreeMap<String, Vec<&String>> = BTreeMap::new();
        for (name, refusal) in &all {
            let Some(refusal) = refusal else { continue };
            let reason = refusal.to_string().replace(name.as_str(), "…");
            reasons.entry(reason).or_default().push(name);
        }
        let mut reasons: Vec<_> = reasons.into_iter().collect();
        reasons.sort_by_key(|(_, names)| std::cmp::Reverse(names.len()));
        let refused: usize = reasons.iter().map(|(_, names)| names.len()).sum();
        println!("{tag}: {refused} of {} {kind} refused", all.len());
        for (reason, names) in reasons {
            let some: Vec<&str> = names.iter().take(4).map(|name| name.as_str()).collect();
            println!("  {:5}  {reason}  ({})", names.len(), some.join(", "));
        }
    }
}

/// Why a cask that is there could not be removed, with all that it leaves.
fn kept_there(cask: &CaskEntry, system: &CaskSystem<'_>) -> Option<BrewError> {
    let installed = survey::Cask {
        token: cask.token.clone(),
        version: Some(cask.version.clone()),
        artifacts: cask.artifacts.clone(),
        ..survey::Cask::default()
    };
    with_a_machine(system, |context| {
        caskroom::can_be_removed(context, &installed).err()
    })
}

/// Why a cask cannot be put on a new machine, by who accepts all that it does.
fn refused_there(cask: &CaskEntry, system: &CaskSystem<'_>) -> Option<BrewError> {
    let order = Order {
        token: &cask.token,
        version: &cask.version,
        artifacts: &cask.artifacts,
        rename: &cask.rename,
        tap: "homebrew/cask",
        arch: if system.arm { "arm64" } else { "x86_64" },
        ..Order::default()
    };
    with_a_machine(system, |context| caskroom::check(context, &order).err())
}

fn with_a_machine<T>(system: &CaskSystem<'_>, work: impl FnOnce(&Context<'_>) -> T) -> T {
    let home = Path::new("/nowhere/ada");
    let places = Places::new(home, system.linux, None);
    let context = Context {
        prefix: system.prefix,
        places: &places,
        home,
        user: "ada",
        linux: system.linux,
        runner: &caskroom::System,
        library: Path::new("/Library"),
        administrator: true,
        vendor_programs: true,
        leave_open: false,
        no_commands: false,
        zap: true,
        host: None,
    };
    work(&context)
}

/// Every deprecated or disabled formula and cask is told in a sentence, in words rather than
/// in the keywords of Homebrew, and a search marks those that still install.
fn told(index: &Index, catalog: &Catalog, today: &str) {
    let formulas = catalog.formulas.iter().map(|formula| {
        let retired = leaving::formula(index, formula, today);
        (&formula.name, retired, formula.is_deprecated(today))
    });
    let casks = catalog.casks.iter().map(|cask| {
        let retired = leaving::cask(index, cask, today);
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
