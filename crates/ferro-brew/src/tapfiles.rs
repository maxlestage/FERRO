//! Where the file of a package of another tap is published: the repository the tap was taken
//! from, and the places of it where Homebrew looks for a formula or a cask. Nothing is asked
//! here.

use std::path::Path;

use crate::tapversion::Sort;
use crate::{survey, valid_name};

/// A repository of GitHub: `acme/homebrew-tools`.
#[derive(Clone, PartialEq, Eq, PartialOrd, Ord, Debug)]
pub struct Repository(String);

impl Repository {
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// The directory of `tap` (`acme/tools`) in the Homebrew whose code is in `homebrew`.
fn directory(homebrew: &Path, tap: &str) -> Option<std::path::PathBuf> {
    let (user, repo) = tap.split_once('/')?;
    let user = homebrew.join("Library/Taps").join(user);
    let mut names = ["homebrew-", "linuxbrew-"].iter();
    names.find_map(|before| {
        let path = user.join(format!("{before}{repo}"));
        path.is_dir().then_some(path)
    })
}

/// The repository of `tap`: the one it was taken from when that is recorded, else the one
/// `brew tap` takes. `None` when it is not one of GitHub.
pub fn repository(homebrew: Option<&Path>, tap: &str) -> Option<Repository> {
    let (user, repo) = tap.split_once('/')?;
    if !(valid_name(user) && valid_name(repo)) {
        return None;
    }
    let directory = homebrew.and_then(|homebrew| directory(homebrew, tap));
    match directory.and_then(|directory| survey::remote(&directory)) {
        Some(address) => on_github(&address),
        None => Some(Repository(format!("{user}/homebrew-{repo}"))),
    }
}

/// `https://github.com/acme/homebrew-tools.git`, and the forms of it that Git takes.
fn on_github(address: &str) -> Option<Repository> {
    let starts = [
        "https://github.com/",
        "http://github.com/",
        "git://github.com/",
        "ssh://git@github.com/",
        "git@github.com:",
    ];
    let path = starts.iter().find_map(|start| {
        let begins = address.get(..start.len())?;
        begins
            .eq_ignore_ascii_case(start)
            .then(|| &address[start.len()..])
    })?;
    let path = path.trim_end_matches('/');
    let path = path.strip_suffix(".git").unwrap_or(path);
    let (user, repo) = path.split_once('/')?;
    (valid_name(user) && valid_name(repo)).then(|| Repository(path.to_owned()))
}

/// The files of the tap that can be that of `name`, the likeliest first: the one it was
/// installed from (`installed_from`), those that are in the copy of the tap that is here, then
/// the others.
pub fn files(
    homebrew: Option<&Path>,
    tap: &str,
    name: &str,
    sort: Sort,
    installed_from: Option<&str>,
) -> Vec<String> {
    let first = name.chars().next().unwrap_or('_').to_ascii_lowercase();
    let mut all = match sort {
        Sort::Formula => vec![
            format!("Formula/{name}.rb"),
            format!("{name}.rb"),
            format!("HomebrewFormula/{name}.rb"),
            format!("Formula/{first}/{name}.rb"),
        ],
        Sort::Cask => vec![
            format!("Casks/{name}.rb"),
            format!("Casks/{first}/{name}.rb"),
        ],
    };
    if let Some(directory) = homebrew.and_then(|homebrew| directory(homebrew, tap)) {
        // In the same order otherwise.
        all.sort_by_key(|file| !directory.join(file).is_file());
    }
    let within = installed_from.and_then(|path| {
        let (_, path) = path.split_once("/Library/Taps/")?;
        let mut parts = path.splitn(3, '/').skip(2);
        parts.next().filter(|path| is_plain(path, name))
    });
    if let Some(within) = within {
        all.retain(|file| file != within);
        all.insert(0, within.to_owned());
    }
    all
}

/// Whether `path` is one that a tap can have for `name`: a receipt can say anything.
fn is_plain(path: &str, name: &str) -> bool {
    path.split('/').count() <= 6
        && path.split('/').all(valid_name)
        && path.rsplit('/').next() == Some(&format!("{name}.rb"))
}

#[cfg(test)]
mod tests {
    use ferro_testkit::TempDir;

    use super::*;

    #[test]
    fn the_repository_is_the_one_recorded_else_the_usual_one() {
        let dir = TempDir::new("tap-files");
        let of = |tap: &str| {
            let found = repository(Some(dir.path()), tap);
            found.map(|repository| repository.as_str().to_owned())
        };
        assert_eq!(of("acme/tools").as_deref(), Some("acme/homebrew-tools"));
        for bad in ["acme", "../tools", "acme/tools/more", "a b/c", "/", "acme/"] {
            assert_eq!(of(bad), None, "{bad}");
        }
        let git = dir.path().join("Library/Taps/acme/homebrew-tools/.git");
        std::fs::create_dir_all(&git).unwrap();
        for (address, expected) in [
            ("https://github.com/Other/tap", Some("Other/tap")),
            ("https://github.com/other/tap.git/", Some("other/tap")),
            ("https://me:secret@github.com/other/tap", Some("other/tap")),
            ("git@github.com:other/tap.git", Some("other/tap")),
            ("ssh://git@github.com/other/tap.git", Some("other/tap")),
            ("https://gitlab.com/other/tap", None),
            ("https://github.com.example.com/other/tap", None),
            ("https://github.com/other/../tap", None),
            ("https://github.com/other/tap?x", None),
            ("/home/me/tap", None),
        ] {
            let text = format!("[core]\n\tbare = false\n[remote \"origin\"]\n\turl = {address}\n");
            std::fs::write(git.join("config"), text).unwrap();
            assert_eq!(of("acme/tools").as_deref(), expected, "{address}");
        }
    }

    #[test]
    fn the_file_it_was_installed_from_comes_first() {
        let dir = TempDir::new("tap-places");
        let of =
            |sort, from: Option<&str>| files(Some(dir.path()), "acme/tools", "app", sort, from);
        let usual = [
            "Formula/app.rb",
            "app.rb",
            "HomebrewFormula/app.rb",
            "Formula/a/app.rb",
        ];
        assert_eq!(of(Sort::Formula, None), usual);
        assert_eq!(of(Sort::Cask, None), ["Casks/app.rb", "Casks/a/app.rb"]);
        let taps = "/opt/homebrew/Library/Taps/acme/homebrew-tools";
        let from = format!("{taps}/Formula/deep/app.rb");
        let found = of(Sort::Formula, Some(&from));
        assert_eq!((found[0].as_str(), found.len()), ("Formula/deep/app.rb", 5));
        let from = format!("{taps}/app.rb");
        let found = of(Sort::Formula, Some(&from));
        assert_eq!((found[0].as_str(), found.len()), ("app.rb", 4));
        for bad in ["/../../x/app.rb", "/Formula/other.rb", "/a?b/app.rb", ""] {
            assert_eq!(of(Sort::Formula, Some(&format!("{taps}{bad}"))), usual);
        }
        let here = dir
            .path()
            .join("Library/Taps/acme/homebrew-tools/HomebrewFormula");
        std::fs::create_dir_all(&here).unwrap();
        std::fs::write(here.join("app.rb"), "").unwrap();
        assert_eq!(of(Sort::Formula, None)[0], usual[2]);
    }
}
