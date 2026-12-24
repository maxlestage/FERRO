//! Shared by `build.rs`, which reads the official registry, and by its test.

use std::path::{Path, PathBuf};

/// The directories of the packages in `formulas`, in order. A plain file there, such as
/// what the projects say of themselves (`projects.health`), is not one.
pub fn packages_of(formulas: &Path) -> Vec<PathBuf> {
    let mut packages: Vec<_> = std::fs::read_dir(formulas)
        .map(|dir| dir.flatten().map(|entry| entry.path()).collect())
        .unwrap_or_default();
    packages.retain(|path| path.is_dir());
    packages.sort();
    packages
}
