//! What `build.rs` takes for a package.

#![allow(clippy::unwrap_used)]

#[path = "../formulas.rs"]
mod formulas;

#[test]
fn a_file_beside_the_packages_is_not_one() {
    let dir = std::env::temp_dir().join(format!("ferro-site-formulas-{}", std::process::id()));
    for package in ["tool", "other"] {
        std::fs::create_dir_all(dir.join(package)).unwrap();
    }
    std::fs::write(dir.join("PROJECTS.health"), "schema = 1\n").unwrap();
    let found = formulas::packages_of(&dir);
    std::fs::remove_dir_all(&dir).unwrap();
    assert_eq!(found, [dir.join("other"), dir.join("tool")]);
    assert!(formulas::packages_of(&dir).is_empty());
}
