//! What a disk that fills up leaves in the cache.

use super::*;

/// `/proc/self/mem` opens, then cannot be read, once the copy was created: as a disk that is
/// full, or an input error, in the middle.
#[cfg(target_os = "linux")]
#[test]
fn a_copy_that_fails_leaves_nothing() {
    let dir = ferro_testkit::TempDir::new("again-cache");
    let cache = ArtifactCache::new(dir.path().join("cache"));
    let digest = Sha256Hex::parse(&"0".repeat(64)).unwrap();
    cache
        .store(Path::new("/proc/self/mem"), &digest)
        .unwrap_err();
    let left: Vec<_> = std::fs::read_dir(dir.path().join("cache"))
        .unwrap()
        .flat_map(|e| {
            let path = e.unwrap().path();
            match path.is_dir() {
                true => std::fs::read_dir(path)
                    .unwrap()
                    .map(|e| e.unwrap().path())
                    .collect(),
                false => vec![path],
            }
        })
        .collect();
    assert!(left.is_empty(), "{left:?}");
}
