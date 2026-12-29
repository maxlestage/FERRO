//! What someone needs to publish a package they compiled: `ferro reproduce --pack`, which
//! writes the archive once two builds agree, and `ferro formula binaries`, which writes in the
//! formula where it is. The CI of FERRO compiles this way what no project publishes
//! (`scripts/made.sh`).

use std::path::{Path, PathBuf};

use ferro_installer::Tried;
use ferro_model::{Formula, Platform};
use serde::Serialize;

use crate::bump::{put, unfit};
use crate::check::formula_of;
use crate::tested::Work;
use crate::{Error, Ferro};

/// The archive of a package that was compiled here.
#[derive(Clone, PartialEq, Eq, Debug, Serialize)]
pub struct Archived {
    pub file: PathBuf,
    pub sha256: String,
    pub platform: Platform,
}

fn io(action: &'static str, path: &Path) -> impl FnOnce(std::io::Error) -> Error {
    let path = path.display().to_string();
    move |source| Error::Io {
        action,
        path,
        source,
    }
}

/// How the archive of a package is called, for a machine.
fn called(formula: &Formula, platform: Platform) -> String {
    let package = &formula.package;
    format!(
        "{}-{}-{}-{}.tar.gz",
        package.name, package.version, platform.os, platform.arch
    )
}

impl Ferro {
    /// The archive of the package that `tried` holds, in `directory`: its files, the texts of
    /// its licence, and where its source is.
    pub(crate) fn pack(
        &self,
        formula: &Formula,
        tried: &Tried,
        directory: &Path,
    ) -> Result<Archived, Error> {
        for notice in &tried.notices {
            let Some(name) = notice.file_name() else {
                continue;
            };
            let to = tried.package.join(name);
            if to.symlink_metadata().is_err() {
                std::fs::copy(notice, &to).map_err(io("write", &to))?;
            }
        }
        let source = formula.source.as_ref();
        let text = |value: Option<&String>| value.cloned().unwrap_or_default();
        let package = &formula.package;
        let source = format!(
            "{} {}, compiled by FERRO from this source:\n{}\nSHA-256 {}\n",
            package.name,
            package.version,
            text(source.and_then(|s| s.url.as_ref())),
            text(source.and_then(|s| s.sha256.as_ref())),
        );
        let to = tried.package.join("SOURCE.txt");
        if to.symlink_metadata().is_err() {
            std::fs::write(&to, source).map_err(io("write", &to))?;
        }
        std::fs::create_dir_all(directory).map_err(io("create", directory))?;
        let file = directory.join(called(formula, self.platform));
        ferro_archive::create_package(&file, &tried.package)
            .map_err(ferro_installer::InstallError::from)?;
        Ok(Archived {
            sha256: self.artifact_digest(&file.display().to_string())?.0,
            file,
            platform: self.platform,
        })
    }

    /// Writes in the formula of `file` that these archives are what is published under the
    /// address `at`, and nothing else: without any, those that were are taken out.
    pub fn formula_binaries(
        &self,
        file: &Path,
        archives: &[PathBuf],
        at: &str,
    ) -> Result<Vec<Archived>, Error> {
        let (text, formula) = formula_of(file)?;
        let refused = |problem: String| Error::NotPublishable {
            file: file.display().to_string(),
            problem,
        };
        let at = format!("{}/", at.trim_end_matches('/'));
        if !at.starts_with("https://") {
            return Err(refused(format!("`{at}` is not an HTTPS address")));
        }
        let mut packed = Vec::new();
        let mut blocks = String::new();
        for archive in archives {
            let name = archive.file_name().unwrap_or_default().to_string_lossy();
            let mut platforms = Platform::ALL.into_iter();
            let Some(platform) = platforms.find(|&p| called(&formula, p) == name) else {
                return Err(refused(format!(
                    "`{name}` is not an archive of {} {} (`{}`)",
                    formula.package.name,
                    formula.package.version,
                    called(&formula, self.platform)
                )));
            };
            let sha256 = self.artifact_digest(&archive.display().to_string())?.0;
            blocks.push_str(&format!(
                "[[binary]]\nos = \"{}\"\narch = \"{}\"\nurl = \"{at}{name}\"\nsha256 = \"{sha256}\"\n\n",
                platform.os, platform.arch
            ));
            packed.push(Archived {
                file: archive.clone(),
                sha256,
                platform,
            });
        }
        let written = with_blocks(&text, &at, &blocks);
        let checked = ferro_formula::parse(&written, &file.display().to_string())?;
        for archive in &packed {
            let work = Work::new(self.paths.tmp().join(format!("binary-{}", archive.sha256)))?;
            let binary = checked.binary_for(archive.platform);
            let problem = binary.and_then(|b| unfit(&checked, b, &archive.file, &work.0));
            if let Some(problem) = problem {
                return Err(refused(format!("{}: {problem}", archive.file.display())));
            }
        }
        if written != text {
            put(file, &written, Some(file)).map_err(io("write", file))?;
        }
        Ok(packed)
    }
}

/// `text`, a formula, with `blocks` in place of its `[[binary]]` of the address `at`.
fn with_blocks(text: &str, at: &str, blocks: &str) -> String {
    let lines: Vec<&str> = text.split_inclusive('\n').collect();
    let mut out = String::with_capacity(text.len() + blocks.len());
    let mut left = Some(blocks);
    let mut line = 0;
    while line < lines.len() {
        let start = line;
        line += 1;
        match lines[start].trim() {
            "[[binary]]" => {
                let ends = |text: &&str| text.trim().is_empty() || text.starts_with('[');
                while line < lines.len() && !ends(&lines[line]) {
                    line += 1;
                }
                let block = lines[start..line].concat();
                let theirs = block.lines().any(|line| {
                    let value = line.split_once('=').filter(|(key, _)| key.trim() == "url");
                    value.is_some_and(|(_, url)| url.trim().trim_matches('"').starts_with(at))
                });
                if theirs {
                    // With the empty line that was after it.
                    if lines.get(line).is_some_and(|line| line.trim().is_empty()) {
                        line += 1;
                    }
                    continue;
                }
                out.push_str(&block);
            }
            "[install]" => {
                out.push_str(left.take().unwrap_or_default());
                out.push_str(lines[start]);
            }
            _ => out.push_str(lines[start]),
        }
    }
    if let Some(blocks) = left.filter(|blocks| !blocks.is_empty()) {
        out.push('\n');
        out.push_str(blocks.trim_end_matches('\n'));
        out.push('\n');
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_binaries_of_an_address_are_replaced_and_no_other() {
        let of = |url: &str| format!("[[binary]]\nos = \"linux\"\nurl = \"{url}\"\n\n");
        let (theirs, old) = (of("https://a.org/1"), of("https://b.org/made/1"));
        let text = |blocks: &str| format!("# why\n[build]\n\n{blocks}[install]\nbin = [\"a\"]\n");
        let new = of("https://b.org/made/2");
        let at = "https://b.org/made/";
        let both = text(&(theirs.clone() + &old));
        assert_eq!(with_blocks(&both, at, &new), text(&(theirs.clone() + &new)));
        assert_eq!(with_blocks(&both, at, ""), text(&theirs));
        assert_eq!(with_blocks(&text(""), at, &new), text(&new));
        assert_eq!(with_blocks(&text(&new), at, &new), text(&new));
        let end = "[build]\nsystem = \"make\"\n";
        let put = with_blocks(end, at, &new);
        assert_eq!(
            put,
            format!("{end}\n{}", new.trim_end_matches('\n').to_owned() + "\n")
        );
        assert_eq!(with_blocks(&put, at, "").trim_end(), end.trim_end());
    }
}
