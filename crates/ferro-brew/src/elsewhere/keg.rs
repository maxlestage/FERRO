//! Putting the files of what was unpacked where the formula says: the package it makes is one
//! of the `Cellar` like the others.

use std::fs;
use std::io::Read as _;
use std::os::unix::fs::{PermissionsExt, symlink};
use std::path::{Component, Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::fs::{failed, is_link, normalize, present, relative, remove_any};
use crate::{BrewError, glob};

/// A file or a directory, from where it is unpacked or from the directory of the package.
#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize)]
pub enum Spot {
    Build(String),
    Keg(String),
}

impl Spot {
    /// `None` when it climbs out.
    pub(super) fn new(path: &str, keg: bool) -> Option<Spot> {
        let mut parts = Vec::new();
        for part in Path::new(path).components() {
            match part {
                Component::Normal(part) => parts.push(part.to_str()?),
                Component::CurDir => {}
                _ => return None,
            }
        }
        let path = parts.join("/");
        Some(match keg {
            true => Spot::Keg(path),
            false => Spot::Build(path),
        })
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize, Deserialize)]
pub enum Only {
    First,
    Last,
    /// Those that can be run.
    Programs,
    /// All that is in this directory (`cp_r "x/.", y`).
    Inside,
}

/// One file, or those a pattern finds.
#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize)]
pub struct Files {
    pub spot: Spot,
    pub pattern: bool,
    pub only: Option<Only>,
}

/// Where a link leads.
#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize)]
pub enum Target {
    /// Files of the package.
    Own(Files),
    /// As it is written, from the directory of the link.
    Beside(String),
    /// Another package, through its directory in `opt`.
    Elsewhere(String),
}

/// One thing that `install` does, in its order.
#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize)]
pub enum Action {
    /// Moves them in a directory of the package, under another name if it says one.
    Install {
        from: Vec<Files>,
        to: String,
        name: Option<String>,
    },
    Link {
        from: Target,
        to: String,
        name: Option<String>,
    },
    Write {
        path: String,
        text: String,
        program: bool,
    },
    Directory {
        spot: Spot,
    },
    Move {
        from: Files,
        to: Spot,
        /// A copy: the first one stays.
        keep: bool,
    },
    Remove {
        files: Files,
    },
    /// Whether it can be run.
    Program {
        files: Files,
        program: bool,
    },
    Replace {
        files: Files,
        before: String,
        after: String,
        /// It is an error when nothing is replaced.
        must: bool,
        /// `before` is a pattern, and `after` can have parts of what it finds.
        #[serde(default)]
        pattern: bool,
        /// Only the first one.
        #[serde(default)]
        once: bool,
    },
    /// For each of these files, a program that runs it once it is in `root`.
    Scripts {
        from: Files,
        to: String,
        root: String,
    },
    /// What depends on a file that is there or not.
    If {
        files: Files,
        there: bool,
        then: Vec<Action>,
        otherwise: Vec<Action>,
    },
    /// What is not looked at in the end, or, without a path, the archives of Libtool: it stays
    /// as its authors made it.
    Untouched {
        path: Option<String>,
    },
    /// What cannot be done, when it comes to that.
    Stop {
        why: String,
    },
}

/// The largest file whose text is changed.
const LARGEST: u64 = 16 * 1024 * 1024;

type Attempt<T = ()> = Result<T, String>;

fn because(action: &'static str, path: &Path) -> impl FnOnce(std::io::Error) -> String {
    let error = failed(action, path);
    move |source| error(source).to_string()
}

/// Makes the package `keg` of what is unpacked in `build`. What is not taken stays there.
pub fn make(name: &str, actions: &[Action], build: &Path, keg: &Path) -> Result<(), BrewError> {
    let refused = |problem: String| BrewError::Bottle {
        name: name.to_owned(),
        problem,
    };
    let maker = Maker {
        name: name.to_owned(),
        build: only_directory(build),
        keg: keg.to_path_buf(),
    };
    fs::create_dir_all(keg).map_err(failed("create", keg))?;
    for action in actions {
        maker.perform(action).map_err(refused)?;
    }
    maker.texts_of_its_authors().map_err(refused)?;
    let untouched = actions.iter().filter_map(|action| match action {
        Action::Untouched { path } => Some(path.as_ref().map(|path| normalize(&keg.join(path)))),
        _ => None,
    });
    let untouched: Vec<Option<PathBuf>> = untouched.collect();
    tidy(keg, keg, &untouched).map_err(refused)?;
    Ok(())
}

/// As Homebrew: an archive with one directory alone is taken from inside it.
fn only_directory(build: &Path) -> PathBuf {
    // A Mac leaves hidden files in the archives it makes.
    let hidden = |entry: &fs::DirEntry| entry.file_name().as_encoded_bytes().starts_with(b".");
    let entries = fs::read_dir(build).into_iter().flatten().flatten();
    let mut entries = entries.filter(|entry| !hidden(entry));
    match (entries.next(), entries.next()) {
        (Some(only), None) if only.file_type().is_ok_and(|t| t.is_dir()) => only.path(),
        _ => build.to_path_buf(),
    }
}

struct Maker {
    name: String,
    build: PathBuf,
    keg: PathBuf,
}

impl Maker {
    fn at(&self, spot: &Spot) -> PathBuf {
        match spot {
            Spot::Build(path) => normalize(&self.build.join(path)),
            Spot::Keg(path) => normalize(&self.keg.join(path)),
        }
    }

    /// The same, when no link on the way leads out: an archive can have any.
    fn safe(&self, spot: &Spot) -> Attempt<PathBuf> {
        let path = self.at(spot);
        self.check(&path)?;
        Ok(path)
    }

    /// Refuses a path that is really elsewhere. What is at its end can be a link.
    fn check(&self, path: &Path) -> Attempt {
        let mut roots = [&self.build, &self.keg].into_iter();
        let root = roots.find(|root| path.starts_with(root));
        let is_in = root.is_some_and(|root| {
            // The last directory of it that is there: the others are to be made.
            let mut above = path.ancestors().skip(1).filter(|a| a.starts_with(root));
            let there = above.find(|above| present(above)).unwrap_or(root);
            match (there.canonicalize(), root.canonicalize()) {
                (Ok(there), Ok(root)) => there.starts_with(root),
                _ => false,
            }
        });
        match is_in {
            true => Ok(()),
            false => Err(format!("{} leads out of its directory", path.display())),
        }
    }

    fn find(&self, files: &Files) -> Attempt<Vec<PathBuf>> {
        let (Spot::Build(path) | Spot::Keg(path)) = &files.spot;
        if !files.pattern {
            let found = self.safe(&files.spot)?;
            if files.only == Some(Only::Inside) {
                let entries = fs::read_dir(&found).map_err(because("read", &found))?;
                let mut entries: Vec<PathBuf> = entries.flatten().map(|e| e.path()).collect();
                entries.sort();
                return Ok(entries);
            }
            return match present(&found) {
                true => Ok(vec![found]),
                false => Err(format!(
                    "it does not have `{path}`, which its formula installs"
                )),
            };
        }
        let root = match files.spot {
            Spot::Build(_) => &self.build,
            Spot::Keg(_) => &self.keg,
        };
        let pattern = format!("{}/{path}", glob::escape(&root.to_string_lossy()));
        let mut found = glob::glob(&pattern);
        for path in &found {
            self.check(path)?;
        }
        match files.only {
            Some(Only::First) => found.truncate(1),
            Some(Only::Last) => drop(found.drain(..found.len().saturating_sub(1))),
            Some(Only::Programs) => found.retain(|path| {
                let kind = fs::metadata(path);
                kind.is_ok_and(|kind| kind.is_file() && kind.permissions().mode() & 0o111 != 0)
            }),
            Some(Only::Inside) | None => {}
        }
        match found.is_empty() {
            true => Err(format!(
                "nothing in it is `{path}`, which its formula installs"
            )),
            false => Ok(found),
        }
    }

    fn directory(&self, to: &str) -> Attempt<PathBuf> {
        // The directory itself too: files are to be put in it.
        let path = normalize(&self.keg.join(to));
        self.check(&path.join("x"))?;
        fs::create_dir_all(&path).map_err(because("create", &path))?;
        Ok(path)
    }

    fn perform(&self, action: &Action) -> Attempt {
        match action {
            Action::Install { from, to, name } => {
                let to = self.directory(to)?;
                for files in from {
                    let found = match self.find(files) {
                        // As with Homebrew, which says it too.
                        Err(why) if files.pattern && files.only.is_none() => {
                            tracing::warn!("{}: {why}", self.name);
                            Vec::new()
                        }
                        found => found?,
                    };
                    for file in found {
                        let own = file
                            .file_name()
                            .ok_or("it installs a file without a name")?;
                        let target = match name {
                            Some(name) => to.join(name),
                            None => to.join(own),
                        };
                        self.check(&target)?;
                        take(&file, &target, false)?;
                    }
                }
            }
            Action::Link { from, to, name } => {
                let to = self.directory(to)?;
                // In a directory that is there: `ln_s libexec/"x", bin`.
                let at = |own: Option<&str>| -> Attempt<PathBuf> {
                    let name = name.as_deref().or(own).ok_or("a link has no name")?;
                    let link = normalize(&to.join(name));
                    self.check(&link)?;
                    match crate::fs::is_real_dir(&link) {
                        true => Ok(link.join(own.ok_or("a link has no name")?)),
                        false => Ok(link),
                    }
                };
                let link = |target: &Path, link: PathBuf| -> Attempt {
                    self.check(&link)?;
                    if let Some(parent) = link.parent() {
                        fs::create_dir_all(parent).map_err(because("create", parent))?;
                    }
                    remove_any(&link).map_err(because("remove", &link))?;
                    symlink(target, &link).map_err(because("write", &link))
                };
                let last = |path: &str| path.rsplit('/').next().map(str::to_owned);
                match from {
                    Target::Beside(path) | Target::Elsewhere(path) => {
                        link(Path::new(path), at(last(path).as_deref())?)?;
                    }
                    Target::Own(files) => {
                        for file in self.find(files)? {
                            let place = at(file.file_name().and_then(|n| n.to_str()))?;
                            let from = place.parent().unwrap_or(&to);
                            link(&relative(from, &file), place)?;
                        }
                    }
                }
            }
            Action::Write {
                path,
                text,
                program,
            } => {
                let (to, name) = path.rsplit_once('/').unwrap_or(("", path));
                let path = self.directory(to)?.join(name);
                remove_any(&path).map_err(because("replace", &path))?;
                fs::write(&path, text).map_err(because("write", &path))?;
                if *program {
                    set_program(&path, true)?;
                }
            }
            Action::Directory { spot } => {
                let path = self.at(spot);
                self.check(&path.join("x"))?;
                fs::create_dir_all(&path).map_err(because("create", &path))?;
            }
            Action::Move { from, to, keep } => {
                let to = self.safe(to)?;
                for file in self.find(from)? {
                    let target = match (to.is_dir(), file.file_name()) {
                        (true, Some(name)) => to.join(name),
                        _ => to.clone(),
                    };
                    self.check(&target)?;
                    take(&file, &target, *keep)?;
                }
            }
            Action::Remove { files } => {
                for file in self.find(files).unwrap_or_default() {
                    remove_any(&file).map_err(because("remove", &file))?;
                }
            }
            Action::Program { files, program } => {
                for file in self.find(files)? {
                    if file.is_file() && !is_link(&file) {
                        set_program(&file, *program)?;
                    }
                }
            }
            Action::Replace {
                files,
                before,
                after,
                must,
                pattern,
                once,
            } => {
                let most = usize::from(*once);
                let sought = match pattern {
                    true => super::eval::regex(before),
                    false => super::eval::regex(&regex::escape(before)),
                }
                .map_err(|refusal| refusal.to_string())?;
                let after = match pattern {
                    true => super::eval::replacement(after),
                    false => after.replace('$', "$$"),
                };
                for file in self.find(files)? {
                    if is_link(&file) {
                        return Err("it changes a file through a link".to_owned());
                    }
                    let length = fs::metadata(&file).map_err(because("read", &file))?.len();
                    let text = match length <= LARGEST {
                        true => fs::read_to_string(&file).map_err(because("read", &file))?,
                        false => return Err("it changes a file that is too large".to_owned()),
                    };
                    let is_there = !before.is_empty() && sought.is_match(&text);
                    if !is_there && *must {
                        return Err(format!(
                            "{} does not have what its formula replaces in it",
                            file.file_name().unwrap_or_default().to_string_lossy()
                        ));
                    }
                    if is_there {
                        let mode = fs::metadata(&file).map_err(because("read", &file))?;
                        let text = sought.replacen(&text, most, after.as_str()).into_owned();
                        remove_any(&file).map_err(because("replace", &file))?;
                        fs::write(&file, text).map_err(because("write", &file))?;
                        fs::set_permissions(&file, mode.permissions())
                            .map_err(because("write", &file))?;
                    }
                }
            }
            Action::Scripts { from, to, root } => {
                let to = self.directory(to)?;
                for file in self.find(from)? {
                    let below = file.strip_prefix(&self.keg);
                    let below = below.map_err(|_| "it runs what is not kept")?;
                    let target = Path::new(root).join(below);
                    let name = file.file_name().ok_or("it runs a file without a name")?;
                    let path = to.join(name);
                    remove_any(&path).map_err(because("replace", &path))?;
                    fs::write(&path, exec_script(&target.to_string_lossy()))
                        .map_err(because("write", &path))?;
                    set_program(&path, true)?;
                }
            }
            Action::If {
                files,
                there,
                then,
                otherwise,
            } => {
                let found = self.find(files).is_ok();
                for action in if found == *there { then } else { otherwise } {
                    self.perform(action)?;
                }
            }
            Action::Untouched { .. } => {}
            Action::Stop { why } => return Err(why.clone()),
        }
        Ok(())
    }

    /// Its licence and its notices, which Homebrew takes too when nothing was made of them.
    fn texts_of_its_authors(&self) -> Attempt {
        const NAMES: [&str; 14] = [
            "about",
            "authors",
            "changelog",
            "changes",
            "copying",
            "copyright",
            "history",
            "license",
            "licence",
            "news",
            "notes",
            "notice",
            "readme",
            "todo",
        ];
        const ENDINGS: [&str; 7] = ["", ".md", ".txt", ".html", ".rst", ".markdown", ".org"];
        for entry in fs::read_dir(&self.build).into_iter().flatten().flatten() {
            let name = entry.file_name().to_string_lossy().to_lowercase();
            let of = NAMES.iter().filter_map(|n| name.strip_prefix(n));
            let known = of
                .map(|rest| rest.split('-').next().unwrap_or(rest))
                .any(|rest| ENDINGS.contains(&rest));
            let target = self.keg.join(entry.file_name());
            if known && entry.file_type().is_ok_and(|t| t.is_file()) && !present(&target) {
                take(&entry.path(), &target, false)?;
            }
        }
        Ok(())
    }
}

/// What Homebrew writes to run a program from another directory.
pub(super) fn exec_script(target: &str) -> String {
    format!("#!/bin/bash\nexec \"{target}\" \"$@\"\n")
}

/// Moves, or copies, a file or a directory, which replaces nothing.
fn take(from: &Path, to: &Path, keep: bool) -> Attempt {
    if let Some(parent) = to.parent() {
        fs::create_dir_all(parent).map_err(because("create", parent))?;
    }
    // Not through a link, which can lead anywhere: it is itself what is moved.
    if crate::fs::is_real_dir(to) && crate::fs::is_real_dir(from) {
        // `prefix.install Dir["*"]` after something was put in `bin`.
        for entry in fs::read_dir(from).map_err(because("read", from))? {
            let entry = entry.map_err(because("read", from))?;
            take(&entry.path(), &to.join(entry.file_name()), keep)?;
        }
        return Ok(());
    }
    if present(to) {
        remove_any(to).map_err(because("replace", to))?;
    }
    match keep {
        true => crate::fs::copy_all(from, to).map_err(because("copy", from)),
        false => fs::rename(from, to).map_err(because("move", from)),
    }
}

fn set_program(path: &Path, program: bool) -> Attempt {
    let mode = if program { 0o755 } else { 0o644 };
    fs::set_permissions(path, fs::Permissions::from_mode(mode)).map_err(because("write", path))
}

/// Whether a file is a program: of the system, or of a language.
fn is_program(path: &Path) -> bool {
    let mut first = [0; 4];
    let read = fs::File::open(path).and_then(|mut file| file.read(&mut first));
    match (read, first) {
        (Ok(2..), [b'#', b'!', ..]) => true,
        (Ok(4), [0x7f, b'E', b'L', b'F']) => true,
        // Mach-O, for one processor or several.
        (Ok(4), [0xcf | 0xce, 0xfa, 0xed, 0xfe] | [0xca, 0xfe, 0xba, 0xbe]) => true,
        _ => false,
    }
}

/// Two files that every module of Perl has, and that no package needs.
const OF_PERL: [&str; 2] = ["perllocal.pod", ".packlist"];

/// What Homebrew does to every package it does not take ready-made: nothing can be written in
/// `bin`, `sbin` and `lib`, where programs can be run; no directory is empty and no link leads
/// nowhere, but in `libexec`, which is the program's own.
fn tidy(keg: &Path, directory: &Path, untouched: &[Option<PathBuf>]) -> Attempt {
    let within = |names: &[&str]| {
        names
            .iter()
            .any(|name| directory.starts_with(keg.join(name)))
    };
    let (shared, own) = (within(&["bin", "sbin", "lib"]), within(&["libexec"]));
    for entry in fs::read_dir(directory).map_err(because("read", directory))? {
        let path = entry.map_err(because("read", directory))?.path();
        let kind = fs::symlink_metadata(&path).map_err(because("read", &path))?;
        let is_archive = path.extension().is_some_and(|e| e == "la");
        let stays = |one: &Option<PathBuf>| one.as_ref().map_or(is_archive, |one| *one == path);
        if untouched.iter().any(stays) {
            continue;
        }
        if kind.is_symlink() {
            // An absolute one leads to where the package will be, or out of it.
            let leads = fs::read_link(&path).map_err(because("read", &path))?;
            if !own && leads.is_relative() && !path.exists() {
                fs::remove_file(&path).map_err(because("remove", &path))?;
            }
        } else if kind.is_dir() {
            // What goes in the shared directories stays as it is.
            if path == keg.join(".bottle") {
                continue;
            }
            fs::set_permissions(&path, fs::Permissions::from_mode(0o755))
                .map_err(because("write", &path))?;
            tidy(keg, &path, untouched)?;
            if !own && path != keg.join("libexec") {
                // Fails, as it must, when something is in it.
                let _ = fs::remove_dir(&path);
            }
        } else if kind.is_file() {
            let name = path.file_name().and_then(|name| name.to_str());
            let library = path.extension().is_some_and(|e| e == "la" || e == "tbd");
            if shared && (library || name.is_some_and(|name| OF_PERL.contains(&name))) {
                fs::remove_file(&path).map_err(because("remove", &path))?;
                continue;
            }
            let mode = kind.permissions().mode();
            let mode = match (shared, is_program(&path) || mode & 0o111 != 0) {
                (true, true) => 0o555,
                (true, false) => 0o444,
                // As its authors published it, for who installs it to write alone.
                (false, _) => mode & 0o755 | 0o600,
            };
            fs::set_permissions(&path, fs::Permissions::from_mode(mode))
                .map_err(because("write", &path))?;
        } else {
            return Err(format!(
                "{} is neither a file nor a directory",
                path.display()
            ));
        }
    }
    Ok(())
}
