//! `ferro desktop`: FERRO Desktop, the window on the packages of this machine. It is a program
//! of its own, which the CI of FERRO builds and signs as it does FERRO, published next to it
//! and verified the same way ([`crate::selfupdate`]).
//!
//! It is put where the applications of the user are, never where those of everybody are:
//! `~/Applications/FERRO.app` on macOS; on Linux the program in FERRO's home and its entry in
//! the menu of applications (`~/.local/share/applications`). An application of the same name
//! that is not FERRO's is left alone.

use std::io;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use ferro_attest::{Attestation, TrustRoot};
use ferro_model::{Arch, Os, Platform, Version};
use serde::Serialize;

use crate::{Error, Ferro, Published, Signer};

/// The program, in what is published and once installed.
const PROGRAM: &str = "ferro-desktop";
/// The application, on macOS.
const APPLICATION: &str = "FERRO.app";
/// Its entry in the menu, on Linux: the name the window gives itself is `ferro`.
const ENTRY: &str = "ferro.desktop";

/// FERRO Desktop, as it is installed here.
#[derive(Clone, PartialEq, Eq, Debug, Serialize)]
pub struct Desktop {
    pub version: String,
    /// What to open: the application on macOS, the program on Linux.
    pub path: PathBuf,
}

/// What `ferro desktop` installed.
#[derive(Clone, PartialEq, Eq, Debug, Serialize)]
pub struct DesktopInstalled {
    /// The version it takes the place of.
    pub from: Option<String>,
    #[serde(flatten)]
    pub desktop: Desktop,
    pub source: String,
    pub attestation: Attestation,
}

/// Where each file goes.
pub(crate) struct Places {
    /// What is opened, and replaced in one step.
    whole: PathBuf,
    program: PathBuf,
    /// On Linux: the entry in the menu, and its picture.
    entry: Option<(PathBuf, PathBuf)>,
}

impl Places {
    fn found(&self) -> Option<Desktop> {
        Some(Desktop {
            version: version_of(&self.program).ok()?,
            path: self.whole.clone(),
        })
    }
}

fn failed(problem: impl Into<String>) -> Error {
    Error::Desktop(problem.into())
}

fn at(action: &'static str, path: &Path) -> impl FnOnce(io::Error) -> Error {
    let path = path.display().to_string();
    move |source| Error::Io {
        action,
        path,
        source,
    }
}

impl Ferro {
    /// The name of the archive of FERRO Desktop for this machine, if it is published for it.
    pub fn desktop_archive(&self) -> Result<String, Error> {
        match self.platform {
            Platform {
                os: Os::Macos,
                arch: Arch::X86_64,
            } => Err(failed(
                "it is not published for the Macs with an Intel processor; `ferro ui` is the \
                 interface in the terminal",
            )),
            Platform { os, arch } => Ok(format!(
                "{PROGRAM}-{}-{}.tar.gz",
                os.as_str(),
                arch.as_str()
            )),
        }
    }

    fn desktop_places(&self) -> Places {
        let data = std::env::var_os("XDG_DATA_HOME").map(PathBuf::from);
        self.desktop_places_in(&crate::brew::home(), data)
    }

    /// `data`: `XDG_DATA_HOME`, for Linux.
    pub(crate) fn desktop_places_in(&self, home: &Path, data: Option<PathBuf>) -> Places {
        match self.platform.os {
            Os::Macos => {
                let whole = home.join("Applications").join(APPLICATION);
                Places {
                    program: whole.join("Contents/MacOS").join(PROGRAM),
                    whole,
                    entry: None,
                }
            }
            Os::Linux => {
                let whole = self.paths.base.join("desktop");
                let data = data.filter(|data| data.is_absolute());
                let data = data.unwrap_or_else(|| home.join(".local/share"));
                Places {
                    program: whole.join(PROGRAM),
                    entry: Some((
                        data.join("applications").join(ENTRY),
                        whole.join("ferro.png"),
                    )),
                    whole,
                }
            }
        }
    }

    /// FERRO Desktop, if it is installed: what it says it is.
    pub fn desktop(&self) -> Option<Desktop> {
        self.desktop_places().found()
    }

    /// The one published for this machine, and whether it is newer than the one installed.
    pub fn desktop_check(&self, sources: &[String]) -> Result<(Published, bool), Error> {
        let archive = self.desktop_archive()?;
        let (published, version) =
            (self.published(archive, "FERRO Desktop", sources)).map_err(of_the_desktop)?;
        let here = self
            .desktop()
            .and_then(|here| Version::parse(&here.version).ok());
        let newer = here.is_none_or(|here| here < version);
        Ok((published, newer))
    }

    /// Downloads the one published, verifies it (SHA-256, signature of FERRO's CI, version) and
    /// puts it where the applications of the user are. `engine`: the FERRO its entry in the
    /// menu names.
    pub fn desktop_install(
        &self,
        published: &Published,
        signer: &Signer,
        engine: &Path,
    ) -> Result<DesktopInstalled, Error> {
        let places = self.desktop_places();
        self.desktop_install_in(&places, published, signer, &TrustRoot::sigstore(), engine)
    }

    pub(crate) fn desktop_install_in(
        &self,
        places: &Places,
        published: &Published,
        signer: &Signer,
        trust: &TrustRoot,
        engine: &Path,
    ) -> Result<DesktopInstalled, Error> {
        let from = places.found().map(|here| here.version);
        // FERRO's home holds nothing but what is FERRO's.
        let elsewhere = !places.whole.starts_with(&self.paths.base);
        if elsewhere && places.whole.symlink_metadata().is_ok() && !places.program.is_file() {
            return Err(failed(format!(
                "{} is there and is not FERRO Desktop: move it, then run this again; nothing was \
                 replaced",
                places.whole.display()
            )));
        }
        let installed = self.signed(published, signer, trust, |unpacked, attestation| {
            let new = match self.platform.os {
                Os::Macos => unpacked.join(APPLICATION),
                Os::Linux => unpacked.to_owned(),
            };
            let inside = (places.program.strip_prefix(&places.whole)).unwrap_or(Path::new(PROGRAM));
            let program = new.join(inside);
            if !program.is_file() {
                return Err(failed("the archive does not hold FERRO Desktop"));
            }
            let said = version_of(&program).map_err(|why| {
                failed(format!(
                    "the one downloaded does not run on this machine: {why}"
                ))
            })?;
            if said != published.version {
                return Err(failed(format!(
                    "the one downloaded says it is {said}, not {}: nothing was replaced",
                    published.version
                )));
            }
            replace(&new, &places.whole)?;
            Ok(DesktopInstalled {
                from,
                desktop: Desktop {
                    version: said,
                    path: places.whole.clone(),
                },
                source: published.source.clone(),
                attestation,
            })
        });
        let installed = installed.map_err(of_the_desktop)?;
        if let Some((entry, picture)) = &places.entry {
            let text = entry_text(&places.program, engine, picture);
            let directory = entry.parent().unwrap_or(Path::new("/"));
            std::fs::create_dir_all(directory).map_err(at("create", directory))?;
            std::fs::write(entry, text).map_err(at("write", entry))?;
        }
        Ok(installed)
    }

    /// Takes FERRO Desktop away, and says where it was. The packages stay as they are.
    pub fn desktop_remove(&self) -> Result<Option<PathBuf>, Error> {
        self.desktop_remove_from(self.desktop_places())
    }

    pub(crate) fn desktop_remove_from(&self, places: Places) -> Result<Option<PathBuf>, Error> {
        if !places.program.is_file() {
            return Ok(None);
        }
        ferro_platform::remove_tree(&places.whole).map_err(at("delete", &places.whole))?;
        if let Some((entry, _)) = &places.entry {
            match std::fs::remove_file(entry) {
                Err(error) if error.kind() != io::ErrorKind::NotFound => {
                    return Err(at("delete", entry)(error));
                }
                _ => {}
            }
        }
        Ok(Some(places.whole))
    }

    /// Opens it, talking to `engine`. The window lives on without this program.
    pub fn desktop_open(&self, desktop: &Desktop, engine: &Path) -> Result<(), Error> {
        use std::os::unix::process::CommandExt;
        let mut open = match self.platform.os {
            Os::Macos => {
                let mut open = Command::new("/usr/bin/open");
                open.arg(&desktop.path).arg("--args");
                open
            }
            // A group of its own: the Ctrl+C of this terminal is not for it.
            Os::Linux => {
                let mut open = Command::new(desktop.path.join(PROGRAM));
                open.process_group(0);
                open
            }
        };
        open.arg("--engine").arg(engine);
        open.stdin(Stdio::null()).stdout(Stdio::null());
        let cannot = |why: String| failed(format!("it cannot be opened: {why}"));
        if self.platform.os == Os::Macos {
            let done = open.output().map_err(|error| cannot(error.to_string()))?;
            return match done.status.success() {
                true => Ok(()),
                false => Err(cannot(first_line(&done.stderr))),
            };
        }
        // What it says when it cannot start is read from a file: a pipe that nobody holds any
        // more would stop it later.
        let said = self
            .paths
            .tmp()
            .join(format!("desktop-{}", std::process::id()));
        let file = std::fs::File::create(&said).map_err(at("write", &said))?;
        open.stderr(file);
        let started = open.spawn();
        let ended = started.and_then(|mut window| {
            for _ in 0..15 {
                std::thread::sleep(std::time::Duration::from_millis(100));
                if let Some(status) = window.try_wait()? {
                    return Ok(Some(status));
                }
            }
            Ok(None)
        });
        let words = std::fs::read(&said).unwrap_or_default();
        let _ = std::fs::remove_file(&said);
        match ended.map_err(|error| cannot(error.to_string()))? {
            Some(status) if !status.success() => Err(cannot(first_line(&words))),
            _ => Ok(()),
        }
    }
}

/// The errors of what is published are those of `ferro self update`.
fn of_the_desktop(error: Error) -> Error {
    match error {
        Error::SelfUpdate(why) => Error::Desktop(why),
        other => other,
    }
}

fn first_line(words: &[u8]) -> String {
    let words = String::from_utf8_lossy(words);
    let line = words.lines().find(|line| !line.trim().is_empty());
    let line = line.unwrap_or("it says nothing").trim();
    // Said once.
    line.strip_prefix("FERRO Desktop: ")
        .unwrap_or(line)
        .to_owned()
}

/// What `<program> --version` answers: `ferro-desktop 0.101.0`.
fn version_of(program: &Path) -> Result<String, String> {
    let mut asked = Command::new(program);
    asked.arg("--version").stdin(Stdio::null());
    let mut tries = 0..20;
    // One just written may still be held by a program that was being started meanwhile.
    let output = loop {
        match asked.output() {
            Err(error)
                if error.kind() == io::ErrorKind::ExecutableFileBusy && tries.next().is_some() =>
            {
                std::thread::sleep(std::time::Duration::from_millis(50));
            }
            other => break other.map_err(|error| error.to_string())?,
        }
    };
    let said = String::from_utf8_lossy(&output.stdout);
    match said.trim().strip_prefix(PROGRAM).map(str::trim) {
        Some(version) if output.status.success() && Version::parse(version).is_ok() => {
            Ok(version.to_owned())
        }
        _ => Err(first_line(&output.stderr)),
    }
}

/// Puts the directory `new` in the place of `whole`: copied next to it, then two renames, and
/// what was there back if the second one fails.
fn replace(new: &Path, whole: &Path) -> Result<(), Error> {
    let directory = whole.parent().unwrap_or(Path::new("/"));
    std::fs::create_dir_all(directory).map_err(at("create", directory))?;
    let beside = |what: &str| directory.join(format!(".ferro-desktop.{what}"));
    let (staged, old) = (beside("new"), beside("old"));
    for left in [&staged, &old] {
        if left.symlink_metadata().is_ok() {
            ferro_platform::remove_tree(left).map_err(at("delete", left))?;
        }
    }
    let put = (|| {
        copy(new, &staged).map_err(at("write", &staged))?;
        ferro_platform::flush(&[&staged], &[]).map_err(at("write to the disk", &staged))?;
        let before = whole.symlink_metadata().is_ok();
        if before {
            std::fs::rename(whole, &old).map_err(at("move", whole))?;
        }
        std::fs::rename(&staged, whole).map_err(|error| {
            if before {
                let _ = std::fs::rename(&old, whole);
            }
            at("write", whole)(error)
        })
    })();
    // One that is open keeps the files it has.
    for left in [&staged, &old] {
        let _ = ferro_platform::remove_tree(left);
    }
    put
}

/// Copies a directory, its links as they are and its permissions.
fn copy(from: &Path, to: &Path) -> io::Result<()> {
    std::fs::create_dir(to)?;
    for entry in std::fs::read_dir(from)? {
        let entry = entry?;
        let (from, to) = (entry.path(), to.join(entry.file_name()));
        let kind = entry.file_type()?;
        if kind.is_dir() {
            copy(&from, &to)?;
        } else if kind.is_symlink() {
            std::os::unix::fs::symlink(std::fs::read_link(&from)?, &to)?;
        } else {
            std::fs::copy(&from, &to)?;
        }
    }
    Ok(())
}

/// The entry of the menu (the Desktop Entry Specification of freedesktop.org).
fn entry_text(program: &Path, engine: &Path, picture: &Path) -> String {
    format!(
        "[Desktop Entry]\nType=Application\nName=FERRO\n\
         Comment=The packages of this machine\n\
         Comment[fr]=Les paquets de cette machine\n\
         Comment[es]=Los paquetes de esta máquina\n\
         Exec={} --engine {}\nIcon={}\nTerminal=false\n\
         Categories=System;PackageManager;\nStartupWMClass=ferro\n",
        quoted(program),
        quoted(engine),
        picture.display(),
    )
}

/// A path as `Exec` wants it: between quotes, what the specification reserves escaped twice, as
/// a string then as an argument, and `%` doubled.
fn quoted(path: &Path) -> String {
    let mut text = String::from("\"");
    for letter in path.to_string_lossy().chars() {
        match letter {
            '\\' => text.push_str(r"\\\\"),
            '"' | '`' | '$' => {
                text.push_str(r"\\");
                text.push(letter);
            }
            '%' => text.push_str("%%"),
            letter => text.push(letter),
        }
    }
    text.push('"');
    text
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_entry_of_the_menu_starts_the_program_wherever_it_is() {
        let text = entry_text(
            Path::new("/home/a b/.ferro/desktop/ferro-desktop"),
            Path::new("/odd/$x\"100%\\ferro"),
            Path::new("/p.png"),
        );
        let exec = text.lines().find(|line| line.starts_with("Exec=")).unwrap();
        assert_eq!(
            exec,
            r#"Exec="/home/a b/.ferro/desktop/ferro-desktop" --engine "/odd/\\$x\\"100%%\\\\ferro""#
        );
        assert!(text.starts_with("[Desktop Entry]\n") && text.contains("\nIcon=/p.png\n"));
    }

    #[test]
    fn a_directory_takes_the_place_of_another_whole() {
        let dir = ferro_testkit::TempDir::new("desktop-replace");
        let (new, whole) = (dir.path().join("new"), dir.path().join("a/FERRO.app"));
        std::fs::create_dir_all(new.join("in")).unwrap();
        std::fs::write(new.join("in/file"), "2").unwrap();
        std::os::unix::fs::symlink("in/file", new.join("link")).unwrap();
        replace(&new, &whole).unwrap();
        std::fs::write(whole.join("left"), "").unwrap();
        replace(&new, &whole).unwrap();
        assert_eq!(std::fs::read_to_string(whole.join("link")).unwrap(), "2");
        assert!(whole.join("link").is_symlink() && !whole.join("left").exists());
        let names = std::fs::read_dir(dir.path().join("a")).unwrap().count();
        assert_eq!(names, 1, "nothing left beside");
    }
}
