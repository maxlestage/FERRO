//! What packages still need once they are in place. A change of the prefix that is
//! interrupted is undone by its journal; one that was done stays, and what comes after
//! it (its steps, the caches it shares) would be forgotten. So it is written before the
//! first package is touched, crossed off as it is done, and what is left is done by the
//! next FERRO that changes the prefix.

use std::fs;
use std::io::Write;
use std::path::PathBuf;
use std::time::SystemTime;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::fs::{failed, remove_any};
use crate::{BrewError, Prefix};

/// A package about to be put in place.
#[derive(Clone, PartialEq, Debug, Serialize, Deserialize)]
pub struct Task {
    pub name: String,
    pub version: String,
    /// As in [`crate::BrewFormula::steps`].
    pub steps: Vec<Value>,
    /// Where its bottle is from, and its digest.
    pub url: String,
    pub sha256: String,
}

#[derive(Serialize, Deserialize)]
struct Start {
    since: SystemTime,
    tasks: Vec<Task>,
}

/// The packages being installed together. The file goes away with [`Unfinished::end`]
/// only.
#[derive(Debug)]
pub struct Unfinished {
    path: PathBuf,
    file: fs::File,
    since: SystemTime,
}

fn path(prefix: &Prefix) -> PathBuf {
    prefix.staging().join("unfinished")
}

impl Unfinished {
    /// To call with [`crate::pour::lock`] held, before anything is put in place.
    pub fn begin(prefix: &Prefix, tasks: Vec<Task>) -> Result<Unfinished, BrewError> {
        let path = path(prefix);
        let start = || {
            let mut file = fs::File::create(&path)?;
            // The time that files get, which is a little behind that of the clock: what is
            // made in the first moments would pass for what was there before.
            let since = file.metadata()?.modified()?;
            let mut line = serde_json::to_vec(&Start { since, tasks })?;
            line.push(b'\n');
            file.write_all(&line)?;
            ferro_platform::flush_file(&file)?;
            Ok((file, since))
        };
        match start() {
            Ok((file, since)) => Ok(Unfinished { path, file, since }),
            Err(error) => Err(failed("write", &path)(error)),
        }
    }

    /// When it began: what is more recent in a package was made here.
    pub fn since(&self) -> SystemTime {
        self.since
    }

    /// The steps of `name` are done. They would only be done again if this could not be
    /// written.
    pub fn done(&mut self, name: &str) {
        let _ = writeln!(self.file, "{name}");
    }

    pub fn end(self) {
        let _ = remove_any(&self.path);
    }
}

/// The packages an interrupted installation had put in place, with the steps left to do
/// for each, and when it had begun. `None` when nothing was interrupted.
pub fn left(prefix: &Prefix) -> Option<(SystemTime, Vec<Task>)> {
    let text = fs::read_to_string(path(prefix)).ok()?;
    let (start, done) = text.split_once('\n')?;
    let start: Start = serde_json::from_str(start).ok()?;
    let mut tasks = start.tasks;
    tasks.retain(|task| {
        let keg = prefix.active(&task.name);
        keg.is_some_and(|keg| keg.version == task.version)
    });
    for task in &mut tasks {
        if done.lines().any(|name| name == task.name) {
            task.steps.clear();
        }
    }
    Some((start.since, tasks))
}

/// Forgets what an interruption left: it was done, or was not even begun.
pub fn forget(prefix: &Prefix) -> Result<(), BrewError> {
    let path = path(prefix);
    remove_any(&path).map_err(failed("remove", &path))
}

#[cfg(test)]
mod tests {
    use ferro_testkit::TempDir;

    use super::*;

    #[test]
    fn what_was_not_done_is_known_after_an_interruption() {
        let dir = TempDir::new("brew-unfinished");
        let prefix = Prefix::new(dir.path());
        fs::create_dir_all(prefix.staging()).unwrap();
        let task = |name: &str, version: &str| Task {
            name: name.to_owned(),
            version: version.to_owned(),
            steps: vec![serde_json::json!({"type": "touch"})],
            url: String::new(),
            sha256: String::new(),
        };
        for (name, version) in [("a", "1"), ("b", "1"), ("c", "1")] {
            let keg = prefix.keg(name, version).path;
            fs::create_dir_all(&keg).unwrap();
            fs::write(keg.join(crate::receipt::FILE), "{}").unwrap();
        }
        assert_eq!(left(&prefix), None);
        // `c` was not replaced yet, `d` was not there.
        let tasks = vec![
            task("a", "1"),
            task("b", "1"),
            task("c", "2"),
            task("d", "1"),
        ];
        let mut unfinished = Unfinished::begin(&prefix, tasks).unwrap();
        unfinished.done("a");
        let since = unfinished.since();
        drop(unfinished);
        let finished = Task {
            steps: Vec::new(),
            ..task("a", "1")
        };
        let expected = vec![finished, task("b", "1")];
        assert_eq!(left(&prefix), Some((since, expected)));

        // Nothing was put in place before the list was whole.
        fs::write(path(&prefix), "{\"since\":").unwrap();
        assert_eq!(left(&prefix), None);
        forget(&prefix).unwrap();
        Unfinished::begin(&prefix, Vec::new()).unwrap().end();
        assert!(!path(&prefix).exists());
    }
}
