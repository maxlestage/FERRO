//! The `ferro.toml` files FERRO has seen in use: what lets an upgrade keep the
//! versions they ask for, instead of taking them away.

use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};

use ferro_config::Paths;

/// Notes that `file` is in use. Costs one small read when it is already known.
pub fn remember(paths: &Paths, file: &Path) {
    let list = paths.projects_file();
    let Some(line) = file.to_str().filter(|line| !line.contains('\n')) else {
        return;
    };
    let known = fs::read_to_string(&list).unwrap_or_default();
    if known.lines().any(|known| known == line) {
        return;
    }
    if let Some(parent) = list.parent() {
        let _ = fs::create_dir_all(parent);
    }
    // One line, appended in one write: two shells do not mix theirs.
    if let Ok(mut file) = fs::OpenOptions::new().create(true).append(true).open(&list) {
        let _ = file.write_all(format!("{line}\n").as_bytes());
    }
}

/// The files seen in use that still exist.
pub fn known(paths: &Paths) -> Vec<PathBuf> {
    fs::read_to_string(paths.projects_file())
        .unwrap_or_default()
        .lines()
        .map(PathBuf::from)
        .filter(|file| file.is_file())
        .collect()
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use ferro_testkit::TempDir;

    use super::*;

    #[test]
    fn files_in_use_are_remembered_once_while_they_exist() {
        let dir = TempDir::new("known");
        let paths = Paths::at(dir.path().join("ferro"));
        assert!(known(&paths).is_empty());
        let file = dir.path().join("ferro.toml");
        fs::write(&file, "").unwrap();
        remember(&paths, &file);
        remember(&paths, &file);
        remember(&paths, &dir.path().join("gone/ferro.toml"));
        assert_eq!(known(&paths), std::slice::from_ref(&file));
        assert_eq!(
            fs::read_to_string(paths.projects_file())
                .unwrap()
                .lines()
                .count(),
            2
        );
        fs::remove_file(&file).unwrap();
        assert!(known(&paths).is_empty());
    }
}
