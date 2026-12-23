//! What the cache keeps.

use super::*;

/// The cache is the same for every environment: what one of them needs stays.
#[test]
fn the_cache_keeps_what_every_environment_needs() {
    let world = World::new();
    world.publish("tool", "1.0.0", &[]);
    world.publish("lone", "1.0.0", &[]);
    let mut ferro = world.ferro();
    install(&mut ferro, &["tool"], InstallOptions::default()).unwrap();
    let work = Paths::profile(&world.paths().base, "work");
    let mut other = Ferro::open(work.clone()).unwrap();
    let kept = |ferro: &Ferro| {
        let all = ferro.cache_entries().unwrap().into_iter();
        all.map(|entry| entry.package).collect::<Vec<_>>()
    };
    assert_eq!(kept(&other), [Some("tool 1.0.0, in default".to_owned())]);
    assert_eq!(other.cleanup(false, false).unwrap().cache_files, 0);
    assert!(other.plan_clean(false).unwrap().is_empty());
    let formula = world
        .paths()
        .registries()
        .join("test/formulas/lone/lone-1.0.0.toml");
    install(
        &mut other,
        &[formula.to_str().unwrap()],
        InstallOptions::default(),
    )
    .unwrap();
    // Over its limit too.
    other.config.cache.max_size_mb = 1;
    let filler = vec![b'x'; 1_200_000];
    let digest = ferro_testkit::sha256(&filler);
    let place = world.dir.path().join("filler");
    std::fs::write(&place, filler).unwrap();
    let digest = ferro_security::Sha256Hex::parse(&digest).unwrap();
    let cache = ArtifactCache::new(ferro.paths().cache());
    cache.store(&place, &digest).unwrap();
    assert_eq!(other.trim_cache().unwrap().files, 1);
    assert_eq!(kept(&other).len(), 2);

    // What cannot be read may need anything.
    cache.store(&place, &digest).unwrap();
    std::fs::write(work.db_file(), "damaged").unwrap();
    ferro.config.cache.max_size_mb = 1;
    assert_eq!(ferro.trim_cache().unwrap().files, 0);
    assert_eq!(ferro.cleanup(false, false).unwrap().cache_files, 0);
    assert!(ferro.plan_clean(false).unwrap().is_empty());
    // All of it is what was asked for.
    assert_eq!(ferro.cleanup(true, false).unwrap().cache_files, 3);
}
