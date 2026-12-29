//! Where the file of a package of another tap is published: the repository the tap was taken
//! from, and the places of it where Homebrew looks for a formula or a cask. Nothing is asked
//! here.

use std::path::PathBuf;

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

/// Why nobody is asked about a tap.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum NoRepository {
    /// Its copy is not here, or does not say where it comes from.
    NotRecorded,
    NotOnGithub,
}

/// The copy of `tap` (`acme/tools`) that Homebrew has. `homebrews`: where its code is, or was
/// put aside.
fn directory(homebrews: &[PathBuf], tap: &str) -> Option<PathBuf> {
    let (user, repo) = tap.split_once('/')?;
    let mut paths = homebrews.iter().flat_map(|homebrew| {
        let user = homebrew.join("Library/Taps").join(user);
        ["homebrew-", "linuxbrew-"].map(|before| user.join(format!("{before}{repo}")))
    });
    paths.find(|path| path.is_dir())
}

/// The repository `tap` was taken from. When that is not recorded, the one that has the usual
/// name can be of someone else: it is not guessed.
pub fn repository(homebrews: &[PathBuf], tap: &str) -> Result<Repository, NoRepository> {
    let is_name = |(user, repo)| valid_name(user) && valid_name(repo);
    let directory = tap.split_once('/').filter(|of| is_name(*of));
    let directory = directory.and_then(|_| self::directory(homebrews, tap));
    let address = directory.and_then(|directory| survey::remote(&directory));
    on_github(&address.ok_or(NoRepository::NotRecorded)?).ok_or(NoRepository::NotOnGithub)
}

/// `https://github.com/acme/homebrew-tools.git`, and the forms of it that Git takes.
pub fn on_github(address: &str) -> Option<Repository> {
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
    homebrews: &[PathBuf],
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
    if let Some(directory) = directory(homebrews, tap) {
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
    fn the_repository_is_the_one_recorded_and_no_other() {
        let dir = TempDir::new("tap-files");
        let (here, aside) = (dir.path().join("here"), dir.path().join("aside"));
        let of = |tap: &str| {
            let found = repository(&[here.clone(), aside.clone()], tap);
            found.map(|repository| repository.as_str().to_owned())
        };
        let taps = |homebrew: &PathBuf| homebrew.join("Library/Taps/acme/homebrew-tools/.git");
        let git = taps(&here);
        std::fs::create_dir_all(&git).unwrap();
        std::fs::write(git.join("config"), "[core]\n\tbare = false\n").unwrap();
        // Local, or not here.
        let not = Err(NoRepository::NotRecorded);
        for tap in [
            "acme/tools",
            "acme/more",
            "acme",
            "../tools",
            "acme/tools/x",
            "",
        ] {
            assert_eq!(of(tap), not, "{tap}");
        }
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
            let expected = expected.map(str::to_owned);
            let expected = expected.ok_or(NoRepository::NotOnGithub);
            assert_eq!(of("acme/tools"), expected, "{address}");
        }
        // Where Homebrew was put aside, when it is not here.
        let kept = taps(&aside);
        std::fs::create_dir_all(kept.parent().unwrap()).unwrap();
        std::fs::rename(&git, &kept).unwrap();
        assert_eq!(of("acme/tools"), not);
        std::fs::remove_dir(git.parent().unwrap()).unwrap();
        assert_eq!(of("acme/tools"), Err(NoRepository::NotOnGithub));
    }

    #[test]
    fn the_file_it_was_installed_from_comes_first() {
        let dir = TempDir::new("tap-places");
        let homebrews = [dir.path().to_owned()];
        let of = |sort, from: Option<&str>| files(&homebrews, "acme/tools", "app", sort, from);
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
