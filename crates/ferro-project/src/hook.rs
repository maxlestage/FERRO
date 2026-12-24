//! What the shell hook does at each prompt: say what the `PATH` must become for the
//! directory the shell is in, and nothing at all when nothing changed.

use std::path::{Path, PathBuf};

use ferro_config::Paths;
use ferro_security::Hasher;

use crate::{Env, known, path_with, tools};

/// What a shell must change, having arrived in a directory.
#[derive(Clone, PartialEq, Eq, Debug, Default)]
pub struct Hook {
    /// The new `PATH`, when it is not the one the shell has.
    pub path: Option<Vec<PathBuf>>,
    /// The new state to remember (see [`Env::state`]), when it changed; empty: none.
    pub state: Option<String>,
    /// What to tell the user, once: a version that is not installed, a file that
    /// cannot be read.
    pub notes: Vec<String>,
}

impl Hook {
    /// Nothing changed: the shell has nothing to evaluate.
    pub fn is_empty(&self) -> bool {
        self.path.is_none() && self.state.is_none()
    }
}

/// The hook for a shell in `directory`, whose `PATH` is `path` and which remembers
/// the state `previous` (empty: none).
pub fn hook(paths: &Paths, directory: &Path, path: &[PathBuf], previous: &str) -> Hook {
    let mut notes = Vec::new();
    let env = match tools(directory) {
        Ok(tools) => Env::of(paths, tools),
        Err(error) => {
            notes.push(error.to_string());
            Env::default()
        }
    };
    let commands = match env.directory(paths) {
        Ok(commands) => commands,
        Err(error) => {
            notes.push(format!(
                "the commands of this directory's versions could not be prepared: {error}"
            ));
            None
        }
    };
    for missing in env.missing() {
        notes.push(format!(
            "{} {} is not installed ({} asks for it): `ferro install` installs it",
            missing.tool.name,
            missing.tool.want,
            missing.tool.file.display()
        ));
    }
    notes.extend(env.warnings());
    // A problem is part of the state: it is told once, not at every prompt.
    let mut state = env.state();
    if !notes.is_empty() {
        let mut hasher = Hasher::new();
        hasher.update(state.as_bytes());
        for note in &notes {
            hasher.update(note.as_bytes());
        }
        state = format!("!{}", &hasher.finish().as_str()[..15]);
    }
    let wanted = path_with(path.to_vec(), paths, commands.as_deref());
    let changed = state != previous;
    if changed {
        // Seen in use: an upgrade keeps the versions these files ask for.
        let mut files: Vec<&Path> = env.tools.iter().map(|t| t.tool.file.as_path()).collect();
        files.sort();
        files.dedup();
        for file in files {
            known::remember(paths, file);
        }
    }
    Hook {
        path: (wanted != path).then_some(wanted),
        state: changed.then_some(state),
        notes: if changed { notes } else { Vec::new() },
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use std::fs;

    use ferro_testkit::TempDir;

    use super::*;
    use crate::PROJECT_FILE;

    #[test]
    fn the_hook_speaks_only_when_something_changes() {
        let dir = TempDir::new("hook");
        let paths = Paths::at(dir.path().join("ferro"));
        paths.ensure().unwrap();
        for (version, link) in [("2.0.0", "tool"), ("1.0.0", "tool@1.0.0")] {
            let file = paths.package_dir("tool", version).join("tool");
            fs::create_dir_all(file.parent().unwrap()).unwrap();
            fs::write(&file, version).unwrap();
            ferro_platform::symlink(&file, &paths.bin().join(link)).unwrap();
        }
        let project = dir.path().join("project");
        fs::create_dir_all(project.join("src")).unwrap();
        let outside = dir.path().to_path_buf();
        let usr = PathBuf::from("/usr/bin");

        // Outside any project: bin/ is put on the PATH, once.
        let first = hook(&paths, &outside, std::slice::from_ref(&usr), "");
        let path = first.path.clone().unwrap();
        assert_eq!(path, [paths.bin(), usr.clone()]);
        assert!(first.state.is_none() && first.notes.is_empty());
        assert!(hook(&paths, &outside, &path, "").is_empty());

        // In the project, and under it: the version asked for comes first.
        fs::write(project.join(PROJECT_FILE), "[tools]\ntool = \"1\"\n").unwrap();
        let inside = hook(&paths, &project.join("src"), &path, "");
        let (inside_path, state) = (inside.path.unwrap(), inside.state.unwrap());
        assert_eq!(inside_path.len(), 3);
        assert_eq!(
            fs::read_to_string(inside_path[0].join("tool")).unwrap(),
            "1.0.0"
        );
        assert!(inside_path[0].starts_with(paths.tools()) && inside.notes.is_empty());
        assert!(hook(&paths, &project, &inside_path, &state).is_empty());
        assert_eq!(known(&paths), [project.join(PROJECT_FILE)]);

        // The file changes: a version that is not installed is said once.
        fs::write(project.join(PROJECT_FILE), "[tools]\ntool = \"3\"\n").unwrap();
        let missing = hook(&paths, &project, &inside_path, &state);
        assert_eq!(missing.path.as_deref(), Some(path.as_slice()));
        assert!(
            missing.notes[0].contains("tool 3 is not installed"),
            "{:?}",
            missing.notes
        );
        let told = missing.state.unwrap();
        assert!(hook(&paths, &project, &path, &told).is_empty());

        // Leaving the project: the PATH and the state go back.
        let left = hook(&paths, &outside, &inside_path, &state);
        assert_eq!(left.path.as_deref(), Some(path.as_slice()));
        assert_eq!(left.state.as_deref(), Some(""));

        // A file that cannot be read is said once too, and changes nothing.
        fs::write(project.join(PROJECT_FILE), "[tools]\ntool = 1\n").unwrap();
        let broken = hook(&paths, &project, &path, "");
        assert!(broken.path.is_none() && broken.notes[0].contains("in quotes"));
        assert!(hook(&paths, &project, &path, &broken.state.unwrap()).is_empty());
    }
}
