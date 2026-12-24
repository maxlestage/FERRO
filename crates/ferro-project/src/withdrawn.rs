//! The installed versions that their registry withdrew, noted in a small file when the
//! registries are read: what answers at every prompt opens neither them nor the database.

use std::fs;
use std::io;

use ferro_config::Paths;

/// An installed version that was withdrawn, and what its registry says of it.
#[derive(Clone, PartialEq, Eq, PartialOrd, Ord, Debug)]
pub struct WithdrawnVersion {
    pub name: String,
    pub version: String,
    /// One line, to follow the name and the version.
    pub told: String,
}

/// Notes `all` that is installed and withdrawn; written only when it changed, and no file
/// when there is none.
pub fn note_withdrawn(paths: &Paths, mut all: Vec<WithdrawnVersion>) -> io::Result<()> {
    all.sort();
    let lines = all
        .iter()
        .map(|w| format!("{}\t{}\t{}\n", w.name, w.version, w.told.replace('\n', " ")));
    let text: String = lines.collect();
    let file = paths.withdrawn_file();
    let known = match fs::read_to_string(&file) {
        Ok(known) => Some(known),
        Err(error) if error.kind() == io::ErrorKind::NotFound => None,
        // Whatever is there is replaced.
        Err(_) => Some(String::new()),
    };
    match known {
        None if text.is_empty() => Ok(()),
        Some(_) if text.is_empty() => fs::remove_file(&file),
        Some(known) if known == text => Ok(()),
        _ => {
            // Made aside, then moved: a shell never reads half of it.
            let aside = file.with_extension(std::process::id().to_string());
            let written = fs::write(&aside, text).and_then(|()| fs::rename(&aside, &file));
            written.inspect_err(|_| drop(fs::remove_file(&aside)))
        }
    }
}

/// What was noted.
pub(crate) fn withdrawn(paths: &Paths) -> Vec<WithdrawnVersion> {
    let text = fs::read_to_string(paths.withdrawn_file()).unwrap_or_default();
    let all = text.lines().filter_map(|line| {
        let mut parts = line.splitn(3, '\t').map(str::to_owned);
        Some(WithdrawnVersion {
            name: parts.next()?,
            version: parts.next()?,
            told: parts.next()?,
        })
    });
    all.collect()
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use ferro_testkit::TempDir;

    use super::*;

    #[test]
    fn what_was_withdrawn_is_noted_while_there_is_some() {
        let dir = TempDir::new("withdrawn");
        let paths = Paths::at(dir.path().join("ferro"));
        paths.ensure().unwrap();
        let one = |version: &str| WithdrawnVersion {
            name: "tool".to_owned(),
            version: version.to_owned(),
            told: "registry `acme` withdrew it: \"a\tb\"".to_owned(),
        };
        note_withdrawn(&paths, Vec::new()).unwrap();
        assert!(!paths.withdrawn_file().exists() && withdrawn(&paths).is_empty());
        note_withdrawn(&paths, vec![one("1.1.0"), one("1.0.0")]).unwrap();
        assert_eq!(withdrawn(&paths), [one("1.0.0"), one("1.1.0")]);
        let written = || fs::metadata(paths.withdrawn_file()).unwrap().modified();
        let before = written().unwrap();
        note_withdrawn(&paths, vec![one("1.0.0"), one("1.1.0")]).unwrap();
        assert_eq!(written().unwrap(), before);
        assert_eq!(fs::read_dir(paths.state()).unwrap().count(), 1);
        note_withdrawn(&paths, Vec::new()).unwrap();
        assert!(!paths.withdrawn_file().exists());
    }
}
