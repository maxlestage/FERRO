//! The links that put a package in the prefix, made and removed exactly as Homebrew
//! does: `opt/<name>` for the others that need it, and its commands, libraries and
//! data in `bin`, `lib`, `share`… A directory that only one package has is a single
//! link; the day another package has it too, it becomes a real directory with a link
//! to each file of both.

use std::collections::BTreeSet;
use std::ffi::{OsStr, OsString};
use std::fs::{self, FileType};
use std::io;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::sync::LazyLock;

use regex::bytes::Regex;

use crate::fs::{Journal, failed, is_link, is_real_dir, present, relative, resolved};
use crate::prefix::DIRECTORIES;
use crate::{BrewError, BrewFormula, Keg, Prefix, Receipt, api, caskroom};

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub struct Options {
    /// What is in the way is removed, whoever it belongs to. A directory that is not
    /// empty stays, and is a conflict.
    pub overwrite: bool,
}

/// What linking a package did.
#[derive(Clone, PartialEq, Eq, Debug, Default)]
pub struct Links {
    /// The links made in the prefix, those of other packages remade included.
    pub made: usize,
    /// The files that were in the way and that the package may replace: where each
    /// was, and where it is now.
    pub replaced: Vec<(PathBuf, PathBuf)>,
}

/// Something in the way of a link.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Conflict {
    pub path: PathBuf,
    /// The package it belongs to, if any.
    pub owner: Option<Keg>,
}

impl Conflict {
    fn new(prefix: &Prefix, path: &Path) -> Conflict {
        Conflict {
            path: path.to_path_buf(),
            owner: prefix.owner(path),
        }
    }
}

/// Why linking stops.
enum Stop {
    Conflict(Conflict),
    Failed(BrewError),
}

impl From<BrewError> for Stop {
    fn from(error: BrewError) -> Stop {
        Stop::Failed(error)
    }
}

/// What becomes of something found in a package.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Action {
    /// A real directory in the prefix, which many packages fill.
    Real,
    /// One link, for a directory and all it has.
    Whole,
    /// A directory that is not linked, nor what it has.
    SkipDir,
    SkipFile,
    /// A page of `info`, linked, or the menu of these pages, which is not.
    Info,
}

/// What to do with a path relative to one of the directories below.
type Rule = fn(&[u8]) -> Action;

/// The directories of a package that are linked, in Homebrew's order.
const LINKED: [(&str, Rule); 7] = [
    ("etc", always_real),
    ("bin", commands),
    ("sbin", commands),
    ("include", include),
    ("share", share),
    ("lib", lib),
    ("Frameworks", frameworks),
];

/// The directories where a package may have links to remove.
const UNLINKED: [&str; 8] = [
    "bin",
    "etc",
    "include",
    "lib",
    "sbin",
    "share",
    "var",
    "Frameworks",
];

/// The directories of `share` that are always real.
const SHARE: [&str; 33] = [
    "aclocal",
    "cps",
    "doc",
    "info",
    "java",
    "locale",
    "man",
    "man/man1",
    "man/man2",
    "man/man3",
    "man/man4",
    "man/man5",
    "man/man6",
    "man/man7",
    "man/man8",
    "man/cat1",
    "man/cat2",
    "man/cat3",
    "man/cat4",
    "man/cat5",
    "man/cat6",
    "man/cat7",
    "man/cat8",
    "applications",
    "gnome",
    "gnome/help",
    "icons",
    "mime",
    "mime/packages",
    "mime-info",
    "pixmaps",
    "postgresql",
    "sounds",
];

/// The directories of `lib` that are always real.
const LIB: [&str; 6] = ["cps", "pkgconfig", "cmake", "dtrace", "ghc", "php"];

// Homebrew's own expressions, kept as they are: that of the languages has no anchor,
// and so covers `man/man1p` and `locale/ast` too, which matters.
type Expression = LazyLock<Option<Regex>>;
static INFO: Expression =
    LazyLock::new(|| Regex::new(r"(?-u)info/(?:[^.].*?\.info(?:\.gz)?|dir)$").ok());
static ICON_CACHE: Expression =
    LazyLock::new(|| Regex::new(r"(?-u)^icons/.*/icon-theme\.cache$").ok());
static SHARE_REAL: Expression = LazyLock::new(|| {
    Regex::new(concat!(
        r"(?-u)(?:locale|man)/(?:[a-z]{2}|C|POSIX)(?:_[A-Z]{2})?(?:\.[a-zA-Z\-0-9]+(?:@.+)?)?",
        r"|^icons/|^zsh|^fish|^pwsh|^lua/|^guile/|^postgresql@[0-9]+|^pypy",
    ))
    .ok()
});
static LIB_REAL: Expression = LazyLock::new(|| {
    Regex::new(concat!(
        r"(?-u)^gdk-pixbuf|^gio|^lua|^mecab|^node|^ocaml|^perl5|^postgresql@[0-9]+",
        r"|^pypy|^python[23]\.[0-9]+|^R|^ruby",
    ))
    .ok()
});
static POSTGRESQL: Expression = LazyLock::new(|| Regex::new(r"(?-u)^postgresql@[0-9]+").ok());
static FRAMEWORK: Expression =
    LazyLock::new(|| Regex::new(r"(?-u)[^/]*\.framework(/Versions)?$").ok());

fn matches(expression: &Expression, path: &[u8]) -> bool {
    expression.as_ref().is_some_and(|e| e.is_match(path))
}

fn real_if(real: bool) -> Action {
    if real { Action::Real } else { Action::Whole }
}

fn always_real(_: &[u8]) -> Action {
    Action::Real
}

fn commands(_: &[u8]) -> Action {
    Action::SkipDir
}

fn include(path: &[u8]) -> Action {
    real_if(matches(&POSTGRESQL, path))
}

fn share(path: &[u8]) -> Action {
    if matches(&INFO, path) {
        Action::Info
    } else if path == b"locale/locale.alias" || matches(&ICON_CACHE, path) {
        Action::SkipFile
    } else {
        real_if(matches(&SHARE_REAL, path) || SHARE.iter().any(|p| p.as_bytes() == path))
    }
}

fn lib(path: &[u8]) -> Action {
    if path == b"charset.alias" {
        Action::SkipFile
    } else {
        real_if(matches(&LIB_REAL, path) || LIB.iter().any(|p| p.as_bytes() == path))
    }
}

fn frameworks(path: &[u8]) -> Action {
    real_if(matches(&FRAMEWORK, path))
}

/// The prefix being linked into, for good or to see what would happen.
trait Target {
    fn prefix(&self) -> &Prefix;
    /// Whether `place` is a directory of the prefix itself, which is just gone into.
    fn is_open(&self, place: &Path) -> bool;
    /// When `place` is a link to a directory of a package, makes it a real directory
    /// with the same content, and says so.
    fn split(&mut self, place: &Path) -> Result<bool, Stop>;
    /// Makes a real directory; `false`: do not go on inside.
    fn make_dir(&mut self, place: &Path) -> Result<bool, Stop>;
    fn link(&mut self, place: &Path, file: &Path) -> Result<(), Stop>;
}

/// The entries of a directory, sorted by name as Homebrew goes through them. One that
/// cannot be read is empty.
fn entries(dir: &Path) -> Vec<(OsString, FileType)> {
    let mut entries: Vec<_> = fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|entry| Some((entry.file_name(), entry.file_type().ok()?)))
        .collect();
    entries.sort_by(|a, b| a.0.cmp(&b.0));
    entries
}

/// Links what `dir`, a directory of a package, has to `place`, its place in the
/// prefix. `below` is the path so far from where `rule` starts.
fn link_dir(
    target: &mut impl Target,
    dir: &Path,
    place: &Path,
    below: &Path,
    rule: Rule,
) -> Result<(), Stop> {
    for (name, kind) in entries(dir) {
        let source = dir.join(&name);
        let place = place.join(&name);
        let below = below.join(&name);
        let action = rule(below.as_os_str().as_bytes());
        if kind.is_symlink() || kind.is_file() {
            let left_out = action == Action::SkipFile || (action == Action::Info && name == "dir");
            if !left_out && !never_linked(target.prefix(), &source, &place) {
                target.link(&place, &source)?;
            }
        } else if kind.is_dir() {
            if !target.is_open(&place) {
                // Applications for macOS are opened, not run from the PATH.
                if source.extension() == Some(OsStr::new("app")) || action == Action::SkipDir {
                    continue;
                }
                // Already right: not a link to share.
                if action != Action::Real && leads_to(&place, &source) {
                    continue;
                }
                if !target.split(&place)? {
                    if action != Action::Real {
                        target.link(&place, &source)?;
                        continue;
                    }
                    if !target.make_dir(&place)? {
                        continue;
                    }
                }
            }
            link_dir(target, &source, &place, &below, rule)?;
        }
    }
    Ok(())
}

/// Links a package in the seven directories.
fn link_all(target: &mut impl Target, keg: &Keg) -> Result<(), Stop> {
    for (name, rule) in LINKED {
        let dir = keg.path.join(name);
        if is_real_dir(&dir) {
            let place = target.prefix().root().join(name);
            link_dir(target, &dir, &place, Path::new(""), rule)?;
        }
    }
    Ok(())
}

/// Whether `place` is a command of a package from FERRO's own registries, in the
/// directory they share: it stays, and the one of Homebrew is run through `opt`.
pub fn is_ferro(prefix: &Prefix, place: &Path) -> bool {
    is_link(place) && resolved(place).starts_with(prefix.root().join("packages"))
}

/// Whether a file of a package has no place in the prefix, whatever the rules.
fn never_linked(prefix: &Prefix, file: &Path, place: &Path) -> bool {
    if file.file_name() == Some(OsStr::new(".DS_Store")) {
        return true;
    }
    // Python writes these again, and they would be in the way the next time.
    let compiled = file.extension().is_some_and(|e| e == "pyc" || e == "pyo");
    if compiled && file.to_string_lossy().contains("/site-packages/") {
        return true;
    }
    let end = resolved(file);
    if end == place || is_ferro(prefix, place) {
        return true;
    }
    // The same file of another package, through `opt`: the other one links it.
    let (Ok(below), Ok(in_opt)) = (
        place.strip_prefix(prefix.root()),
        end.strip_prefix(prefix.root().join("opt")),
    ) else {
        return false;
    };
    let mut parts = in_opt.components();
    parts
        .next()
        .is_some_and(|name| !name.as_os_str().as_bytes().starts_with(b"."))
        && parts.as_path() == below
}

fn leads_to(link: &Path, target: &Path) -> bool {
    is_link(link) && resolved(link) == target
}

/// A link of the prefix that a second package needs as a directory.
enum Shared {
    /// It leads to this directory of a package.
    Directory(PathBuf),
    /// It leads nowhere.
    Broken,
    /// It is not a link, or the user's own, which is left as it is.
    No,
}

fn shared(prefix: &Prefix, place: &Path) -> Shared {
    if !is_link(place) {
        return Shared::No;
    }
    // One step only: a link to a link is a file here, wherever it leads in the end.
    let directory = resolved(place);
    match directory.symlink_metadata() {
        Err(error) if error.kind() == io::ErrorKind::NotFound => Shared::Broken,
        Ok(meta) if meta.is_dir() && prefix.owner(&directory).is_some() => {
            Shared::Directory(directory)
        }
        _ => Shared::No,
    }
}

/// Whether `place` is a link into a package, whose directories are not to be written in.
fn is_in_package(prefix: &Prefix, place: &Path) -> bool {
    is_link(place) && prefix.owner(place).is_some()
}

/// Whether what is at `path`, if anything, leads nowhere: it is replaced without a word.
/// Not so for `lib` itself: its disk may only not be there today.
fn is_free(prefix: &Prefix, path: &Path) -> bool {
    !present(path) || (leads_nowhere(path) && path.parent() != Some(prefix.root()))
}

/// Whether a directory has something in it, or may have.
fn is_full(dir: &Path) -> bool {
    is_real_dir(dir) && !fs::read_dir(dir).is_ok_and(|mut entries| entries.next().is_none())
}

/// What stands where `dir` or one of the directories above it should be.
fn obstacle(dir: &Path) -> Option<&Path> {
    let first = dir.ancestors().find(|path| present(path))?;
    (!first.is_dir()).then_some(first)
}

/// A link to something a cask installed, which the link of a formula replaces: in the
/// `Caskroom`, or in an application that left a link there.
fn is_cask_link(prefix: &Prefix, path: &Path) -> bool {
    if !is_link(path) {
        return false;
    }
    let caskroom = prefix.root().join("Caskroom");
    let to = resolved(path);
    if to.starts_with(&caskroom) {
        return true;
    }
    // In the application that a cask left a link to, as one of the commands of the cask: the
    // others are links of the user.
    let Some(name) = path.file_name().and_then(|name| name.to_str()) else {
        return false;
    };
    let lists = |room: &Path| {
        let token = room.file_name().and_then(|token| token.to_str());
        let cask = token.and_then(|token| caskroom::installed(prefix, token));
        cask.is_some_and(|cask| {
            // An older Homebrew did not write what it made.
            let links = caskroom::links(&cask.artifacts);
            cask.artifacts.is_empty() || links.iter().any(|link| link == name)
        })
    };
    fn leads(directory: &Path, to: &Path, depth: u32) -> bool {
        let entries = fs::read_dir(directory).into_iter().flatten().flatten();
        entries.map(|entry| entry.path()).any(|path| {
            (is_link(&path) && to.starts_with(resolved(&path)))
                || (depth > 0 && is_real_dir(&path) && leads(&path, to, depth - 1))
        })
    }
    // A package has most of the links there are.
    if prefix.owner(path).is_some() {
        return false;
    }
    let rooms = fs::read_dir(&caskroom).into_iter().flatten().flatten();
    let mut rooms = rooms.map(|room| room.path());
    // The former name of a cask is a link too.
    rooms.any(|room| is_real_dir(&room) && leads(&room, &to, 3) && lists(&room))
}

/// Links for good.
struct Linker<'a> {
    prefix: &'a Prefix,
    formula: Option<&'a BrewFormula>,
    overwrite: bool,
    backups: &'a Path,
    journal: &'a mut Journal,
    links: Links,
    /// The directory of the last link made, and whether `..` leads from it where it
    /// should: the next one is most often there too, of the thousands a package has.
    last: Option<(PathBuf, bool)>,
}

impl Linker<'_> {
    /// Takes away what is at `path`, if it may be.
    fn free(&mut self, path: &Path) -> Result<(), Stop> {
        let is_top = path.parent() == Some(self.prefix.root());
        let overwrite = self.overwrite && !is_top && !is_full(path);
        // What another package has, or an empty directory, is not lost.
        let theirs = is_in_package(self.prefix, path) || is_real_dir(path);
        if is_free(self.prefix, path) || (overwrite && theirs) {
            return Ok(self.journal.remove(path).map_err(failed("replace", path))?);
        }
        if is_top || !(overwrite || self.may_replace(path)) {
            return Err(Stop::Conflict(Conflict::new(self.prefix, path)));
        }
        let kept = self
            .backups
            .join(path.strip_prefix(self.prefix.root()).unwrap_or(path));
        let mut keep = || {
            if let Some(parent) = kept.parent() {
                self.journal.create_dir_all(parent)?;
            }
            self.journal.remove(&kept)?;
            self.journal.rename(path, &kept)
        };
        keep().map_err(failed("set aside", path))?;
        self.links.replaced.push((path.to_path_buf(), kept));
        Ok(())
    }

    /// Whether the package says that it replaces `path`, or a version of it under
    /// another name (`gcc` and `gcc@15`) has it.
    fn may_replace(&self, path: &Path) -> bool {
        if is_cask_link(self.prefix, path) {
            return true;
        }
        self.formula
            .is_some_and(|formula| replaces(self.prefix, formula, path))
    }

    fn directory(&mut self, dir: &Path) -> Result<(), Stop> {
        if is_in_package(self.prefix, dir) {
            self.free(dir)?;
        } else if dir.is_dir() {
            return Ok(());
        } else if let Some(obstacle) = obstacle(dir) {
            self.free(obstacle)?;
        }
        let made = self.journal.create_dir_all(dir);
        Ok(made.map_err(failed("create", dir))?)
    }
}

impl Target for Linker<'_> {
    fn prefix(&self) -> &Prefix {
        self.prefix
    }

    fn is_open(&self, place: &Path) -> bool {
        is_real_dir(place)
    }

    fn split(&mut self, place: &Path) -> Result<bool, Stop> {
        let directory = match shared(self.prefix, place) {
            Shared::Directory(directory) => directory,
            Shared::Broken => {
                self.free(place)?;
                return Ok(false);
            }
            Shared::No => return Ok(false),
        };
        self.journal
            .remove(place)
            .map_err(failed("replace", place))?;
        link_dir(self, &directory, place, Path::new(""), always_real)?;
        Ok(true)
    }

    fn make_dir(&mut self, place: &Path) -> Result<bool, Stop> {
        self.directory(place).map(|()| true)
    }

    fn link(&mut self, place: &Path, file: &Path) -> Result<(), Stop> {
        if present(place) {
            if leads_to(place, file) {
                return Ok(());
            }
            self.free(place)?;
        }
        let parent = place.parent().unwrap_or(self.prefix.root());
        let mut target = relative(parent, file);
        let known = self.last.as_ref().filter(|(last, _)| last == parent);
        let direct = match known {
            Some((_, direct)) => *direct,
            None => {
                self.directory(parent)?;
                // From a directory that the user put elsewhere, `..` leads elsewhere too.
                let direct = parent.join(&target).exists();
                // A link of the package that leads nowhere says nothing of the others.
                if direct || file.exists() {
                    self.last = Some((parent.to_path_buf(), direct));
                }
                direct
            }
        };
        if !direct && file.exists() {
            target = file.to_path_buf();
        }
        self.journal
            .symlink(&target, place)
            .map_err(failed("link", place))?;
        self.links.made += 1;
        Ok(())
    }
}

/// Says what linking would do, without doing it.
struct Rehearsal<'a> {
    prefix: &'a Prefix,
    /// The version of the package that is linked now, which would be unlinked first.
    current: Option<Keg>,
    /// The links that would become directories, and where they lead.
    splits: Vec<(PathBuf, PathBuf)>,
    conflicts: Vec<Conflict>,
    missing: Vec<PathBuf>,
}

impl Rehearsal<'_> {
    fn run<'a>(prefix: &'a Prefix, keg: &Keg) -> Result<Rehearsal<'a>, BrewError> {
        let mut rehearsal = Rehearsal {
            prefix,
            current: prefix
                .linked(&keg.name)
                .filter(|version| *version != keg.version)
                .map(|version| prefix.keg(&keg.name, &version)),
            splits: Vec::new(),
            conflicts: Vec::new(),
            missing: Vec::new(),
        };
        match link_all(&mut rehearsal, keg) {
            Ok(()) | Err(Stop::Conflict(_)) => Ok(rehearsal),
            Err(Stop::Failed(error)) => Err(error),
        }
    }

    /// The file of the other package that a link at `place` would lead to, if `place`
    /// is in a link that would become a directory.
    fn behind(&self, place: &Path) -> Option<PathBuf> {
        self.splits.iter().find_map(|(link, directory)| {
            let below = place.strip_prefix(link).ok()?;
            // With nothing below, joining would add a `/` to the path.
            Some(directory.join(below).components().collect())
        })
    }

    fn conflict(&mut self, path: &Path) {
        let conflict = Conflict::new(self.prefix, path);
        let known = self.conflicts.last() == Some(&conflict);
        let replaced = self.current.is_some() && conflict.owner == self.current;
        if !known && !replaced && !is_cask_link(self.prefix, path) {
            self.conflicts.push(conflict);
        }
    }
}

impl Target for Rehearsal<'_> {
    fn prefix(&self) -> &Prefix {
        self.prefix
    }

    fn is_open(&self, place: &Path) -> bool {
        match self.behind(place) {
            Some(file) => is_real_dir(&file),
            None => is_real_dir(place),
        }
    }

    fn split(&mut self, place: &Path) -> Result<bool, Stop> {
        // In a link already split, there are only links to files.
        if self.behind(place).is_some() {
            return Ok(false);
        }
        let Shared::Directory(directory) = shared(self.prefix, place) else {
            return Ok(false);
        };
        self.splits.push((place.to_path_buf(), directory));
        Ok(true)
    }

    fn make_dir(&mut self, place: &Path) -> Result<bool, Stop> {
        if is_in_package(self.prefix, place) {
            self.conflict(place);
            return Ok(false);
        }
        if place.is_dir() {
            return Ok(true);
        }
        match obstacle(place) {
            Some(path) if !is_free(self.prefix, path) => {
                self.conflict(path);
                Ok(false)
            }
            _ => Ok(true),
        }
    }

    fn link(&mut self, place: &Path, file: &Path) -> Result<(), Stop> {
        let there = match self.behind(place) {
            Some(other) if other == file => return Ok(()),
            Some(other) => other.exists() && !never_linked(self.prefix, &other, place),
            None if leads_to(place, file) => return Ok(()),
            None => !is_free(self.prefix, place),
        };
        if there {
            self.conflict(place);
        } else if let Some(path) = place.parent().and_then(obstacle)
            && !is_free(self.prefix, path)
        {
            self.conflict(path);
        } else {
            self.missing.push(place.to_path_buf());
        }
        Ok(())
    }
}

/// Links a package in the prefix: `opt` first, which stays even if something is in the
/// way of the rest, then its files, then the record that says it is linked. On a
/// conflict nothing else is left. A version of the package still linked is unlinked
/// before.
///
/// `backups` is where the files that `formula` may replace go, under the path they had
/// in the prefix: a directory on the same disk.
pub fn link(
    prefix: &Prefix,
    keg: &Keg,
    formula: Option<&BrewFormula>,
    options: &Options,
    backups: &Path,
    journal: &mut Journal,
) -> Result<Result<Links, Conflict>, BrewError> {
    if let Some(version) = prefix.linked(&keg.name)
        && version != keg.version
    {
        unlink(prefix, &prefix.keg(&keg.name, &version), journal)?;
    }
    optlink(prefix, keg, journal)?;
    let mark = journal.mark();
    let mut linker = Linker {
        prefix,
        formula,
        overwrite: options.overwrite,
        backups,
        journal,
        links: Links::default(),
        last: None,
    };
    let result = link_all(&mut linker, keg);
    let links = linker.links;
    let result = result.and_then(|()| {
        let record = prefix.linked_record(&keg.name);
        Ok(point(&record, keg, journal)?)
    });
    let stop = match result {
        Ok(()) => return Ok(Ok(links)),
        Err(stop) => stop,
    };
    for problem in journal.undo_to(mark) {
        tracing::warn!("{} is left partly linked: {problem}", keg.name);
    }
    match stop {
        Stop::Conflict(conflict) => Ok(Err(conflict)),
        Stop::Failed(error) => Err(error),
    }
}

/// Makes `record` a link to a package, in place of what is there; a directory with
/// something in it is not Homebrew's, and is refused.
fn point(record: &Path, keg: &Keg, journal: &mut Journal) -> Result<(), BrewError> {
    if leads_to(record, &keg.path) {
        return Ok(());
    }
    let parent = record.parent().unwrap_or(Path::new("/"));
    let mut make = || {
        if is_full(record) {
            return Err(io::ErrorKind::DirectoryNotEmpty.into());
        }
        journal.create_dir_all(parent)?;
        journal.remove(record)?;
        journal.symlink(&relative(parent, &keg.path), record)
    };
    make().map_err(failed("link", record))
}

/// The links of a directory of records (`opt`, `var/homebrew/linked`).
fn records(dir: &Path) -> impl Iterator<Item = PathBuf> {
    entries(dir)
        .into_iter()
        .filter(|(_, kind)| kind.is_symlink())
        .map(move |(name, _)| dir.join(name))
}

/// Puts a package in `opt`, under its name, its aliases, and the other names it
/// already has there (former names, aliases of another version).
pub fn optlink(prefix: &Prefix, keg: &Keg, journal: &mut Journal) -> Result<(), BrewError> {
    // Not a link to nothing in place of a good one.
    fs::read_dir(&keg.path).map_err(failed("read", &keg.path))?;
    let receipt = keg.receipt().unwrap_or_default();
    remove_old_aliases(prefix, keg, &receipt.aliases(), journal)?;
    point(&prefix.opt(&keg.name), keg, journal)?;
    for alias in receipt.aliases() {
        if alias != keg.name && !is_taken(prefix, keg, &receipt, &alias) {
            point(&prefix.opt(&alias), keg, journal)?;
        }
    }
    let rack = prefix.rack(&keg.name);
    for record in records(&prefix.root().join("opt")) {
        if record.is_dir() && resolved(&record).parent() == Some(&rack) {
            point(&record, keg, journal)?;
        }
    }
    Ok(())
}

/// Whether an alias is now another package's: `python3` went from `python@3.14` to
/// `python@3.15`, and the receipt of the older still has it. The one installed last
/// has the list of today.
fn is_taken(prefix: &Prefix, keg: &Keg, receipt: &Receipt, alias: &str) -> bool {
    let place = prefix.opt(alias);
    if is_real_dir(&place) || !prefix.kegs(alias).is_empty() {
        return true;
    }
    prefix
        .owner(&place)
        .filter(|owner| owner.name != keg.name)
        .and_then(|owner| owner.receipt())
        .is_some_and(|other| {
            other.time() > receipt.time() && other.aliases().iter().any(|a| a == alias)
        })
}

/// Removes the aliases of a package from `opt`, and those it had with another version
/// (`ruby@3.4` once `ruby` is 4.0). Those with a version in their name that it still
/// has stay.
fn remove_old_aliases(
    prefix: &Prefix,
    keg: &Keg,
    aliases: &[String],
    journal: &mut Journal,
) -> Result<(), BrewError> {
    let versioned = |name: &str| {
        name.char_indices()
            .any(|(at, c)| c == '@' && at > 0 && at + 1 < name.len())
    };
    let mut remove_if = |record: PathBuf, is_ours: &dyn Fn(&Path) -> bool| {
        let gone = is_link(&record)
            && match record.canonicalize() {
                Ok(target) => is_ours(&target),
                Err(_) => true,
            };
        if gone {
            journal.remove(&record).map_err(failed("remove", &record))?;
        }
        Ok(())
    };
    let name = keg.name.as_str();
    for alias in aliases.iter().filter(|a| *a != name && !versioned(a)) {
        for place in [Prefix::opt, Prefix::linked_record] {
            let ours = place(prefix, name).canonicalize().ok();
            remove_if(place(prefix, alias), &|target| {
                ours.as_deref() == Some(target)
            })?;
        }
    }
    let Ok(rack) = prefix.rack(name).canonicalize() else {
        return Ok(());
    };
    for record in records(&prefix.root().join("opt")) {
        let Some(other) = record.file_name().and_then(OsStr::to_str) else {
            continue;
        };
        let is_version = other
            .strip_prefix(name)
            .is_some_and(|rest| rest.starts_with('@'));
        if !is_version || (record.exists() && aliases.iter().any(|a| a == other)) {
            continue;
        }
        for place in [Prefix::opt, Prefix::linked_record] {
            remove_if(place(prefix, other), &|target| {
                target.parent() == Some(&rack)
            })?;
        }
    }
    Ok(())
}

/// The directories that stay even when empty.
fn is_kept(prefix: &Prefix, dir: &Path) -> bool {
    let is = |name: &str| dir == prefix.root().join(name);
    DIRECTORIES.iter().any(|name| is(name)) || (cfg!(target_os = "macos") && is("Frameworks"))
}

/// Removes the links of a package from the prefix, and says how many. They are found
/// from its files, which must still be there: only a link to the very file it stands
/// for is removed. `opt` keeps it.
pub fn unlink(prefix: &Prefix, keg: &Keg, journal: &mut Journal) -> Result<usize, BrewError> {
    let (dirs, links) = linked(prefix, keg);
    journal
        .remove_links(&links)
        .map_err(|(path, error)| failed("remove", &path)(error))?;
    // The names of another version that is in use are its own.
    if prefix.in_opt(&keg.name).is_none_or(|v| v == keg.version) {
        let aliases = keg.receipt().unwrap_or_default().aliases();
        remove_old_aliases(prefix, keg, &aliases, journal)?;
    }
    let record = prefix.linked_record(&keg.name);
    if leads_to(&record, &keg.path) {
        journal.remove(&record).map_err(failed("remove", &record))?;
    }
    for dir in dirs.iter().rev().filter(|dir| !is_kept(prefix, dir)) {
        // Through the link of another package, it is a directory of that one.
        if prefix.owner(dir).is_none() {
            journal.remove_empty_dir(dir);
        }
    }
    Ok(links.len())
}

/// The links of a package that [`unlink`] removes, without changing anything.
pub fn links(prefix: &Prefix, keg: &Keg) -> Vec<PathBuf> {
    linked(prefix, keg).1
}

/// The directories of the prefix that a package has something in, and its links.
fn linked(prefix: &Prefix, keg: &Keg) -> (Vec<PathBuf>, Vec<PathBuf>) {
    let (mut dirs, mut links) = (Vec::new(), Vec::new());
    for name in UNLINKED {
        let dir = keg.path.join(name);
        if dir.exists() {
            let place = prefix.root().join(name);
            unlink_at(&dir, &place, &mut dirs, &mut links);
        }
    }
    (dirs, links)
}

/// Adds the link at `place` to `links` if it leads to `source`, else those inside; the
/// directories gone through are added to `dirs`.
fn unlink_at(source: &Path, place: &Path, dirs: &mut Vec<PathBuf>, links: &mut Vec<PathBuf>) {
    if is_link(place) {
        if resolved(place) == source {
            links.push(place.to_path_buf());
            return;
        }
    } else if place.is_dir() {
        dirs.push(place.to_path_buf());
    } else {
        return;
    }
    if is_real_dir(source) {
        for (name, _) in entries(source) {
            unlink_at(&source.join(&name), &place.join(&name), dirs, links);
        }
    }
}

/// Removes the links that lead into `places`, where an operation had put something that
/// is not there any more: a power cut may keep a link and not the journal that said it
/// was about to be made. To call once the journal is undone. Returns the directories they
/// were in.
pub(crate) fn sweep_lost(prefix: &Prefix, places: &BTreeSet<PathBuf>) -> BTreeSet<PathBuf> {
    let mut changed = BTreeSet::new();
    let root = prefix.root();
    let gone: Vec<&PathBuf> = places.iter().filter(|place| !present(place)).collect();
    if gone.is_empty() {
        return changed;
    }
    let mut stack: Vec<PathBuf> = LINKED.iter().map(|(name, _)| root.join(name)).collect();
    stack.extend(["opt", "var/homebrew/linked", "var/homebrew/pinned"].map(|d| root.join(d)));
    while let Some(directory) = stack.pop() {
        for (entry, kind) in entries(&directory) {
            let path = directory.join(entry);
            if kind.is_dir() {
                stack.push(path);
            } else if kind.is_symlink() {
                let target = resolved(&path);
                if gone.iter().any(|place| target.starts_with(place)) {
                    let _ = fs::remove_file(&path);
                    changed.insert(directory.clone());
                }
            }
        }
    }
    changed
}

/// Removes what else says that a package is installed, once unlinked and before or
/// after its files go: its names in `opt`, its record, its pin. Another version that
/// stays does not take its place.
pub fn forget(prefix: &Prefix, keg: &Keg, journal: &mut Journal) -> Result<(), BrewError> {
    let rack = prefix.rack(&keg.name);
    for dir in ["opt", "var/homebrew/linked", "var/homebrew/pinned"] {
        for record in records(&prefix.root().join(dir)) {
            let target = resolved(&record);
            // Also what an earlier version left behind.
            let ours = target == keg.path || (target.parent() == Some(&rack) && !target.exists());
            if ours {
                journal.remove(&record).map_err(failed("remove", &record))?;
            }
        }
    }
    Ok(())
}

/// All that is in the way of linking a package, without changing anything.
pub fn conflicts(prefix: &Prefix, keg: &Keg) -> Result<Vec<Conflict>, BrewError> {
    Ok(Rehearsal::run(prefix, keg)?.conflicts)
}

/// The same, but for what `formula` may take the place of: `keg` may still be where it was
/// prepared.
pub fn conflicts_of(
    prefix: &Prefix,
    keg: &Keg,
    formula: &BrewFormula,
) -> Result<Vec<Conflict>, BrewError> {
    let mut conflicts = conflicts(prefix, keg)?;
    conflicts.retain(|conflict| !replaces(prefix, formula, &conflict.path));
    Ok(conflicts)
}

/// The links that a linked package should have and has not. A place taken by something
/// else is not one: it is among its [`conflicts`].
pub fn missing(prefix: &Prefix, keg: &Keg) -> Result<Vec<PathBuf>, BrewError> {
    let mut missing: Vec<PathBuf> = [prefix.opt(&keg.name), prefix.linked_record(&keg.name)]
        .into_iter()
        .filter(|record| resolved(record) != keg.path)
        .collect();
    let aliases = keg.receipt().unwrap_or_default().aliases();
    missing.extend(
        aliases
            .iter()
            .map(|alias| prefix.opt(alias))
            .filter(|place| !place.exists()),
    );
    missing.append(&mut Rehearsal::run(prefix, keg)?.missing);
    Ok(missing)
}

/// Removes the links that lead nowhere and the empty directories, whoever made them,
/// and says which. Nothing is, when the packages themselves are not there: their disk may
/// only be away, and every link is broken.
pub fn prune(prefix: &Prefix) -> Result<Vec<PathBuf>, BrewError> {
    let (mut removed, dirs) = broken(prefix);
    for link in &removed {
        fs::remove_file(link).map_err(failed("remove", link))?;
    }
    // Those inside a directory come after it.
    let mut journal = Journal::new(prefix.staging());
    for dir in dirs.into_iter().rev() {
        journal.remove_empty_dir(&dir);
        if !present(&dir) {
            removed.push(dir);
        }
    }
    Ok(removed)
}

/// The links that lead nowhere, which [`prune`] removes.
pub fn broken_links(prefix: &Prefix) -> Vec<PathBuf> {
    let mut links = broken(prefix).0;
    links.sort();
    links
}

/// What [`prune`] would remove: these links, then the directories that are empty without them.
pub fn prunable(prefix: &Prefix) -> Vec<PathBuf> {
    let (mut gone, dirs) = broken(prefix);
    gone.sort();
    for dir in dirs.into_iter().rev() {
        let left = entries(&dir).into_iter().map(|(name, _)| name);
        let mut left = left.filter(|name| name != ".DS_Store" && !gone.contains(&dir.join(name)));
        if left.next().is_none() && fs::read_dir(&dir).is_ok() {
            gone.push(dir);
        }
    }
    gone
}

/// The links that lead nowhere, and all the directories where links are made.
fn broken(prefix: &Prefix) -> (Vec<PathBuf>, Vec<PathBuf>) {
    let (mut links, mut dirs) = (Vec::new(), Vec::new());
    if !prefix.cellar().is_dir() {
        return (links, dirs);
    }
    let mut stack: Vec<PathBuf> = DIRECTORIES
        .iter()
        .chain(&["Frameworks", "libexec"])
        .map(|name| prefix.root().join(name))
        .filter(|dir| is_real_dir(dir))
        .collect();
    let tops = stack.clone();
    while let Some(dir) = stack.pop() {
        for (name, kind) in entries(&dir) {
            let path = dir.join(name);
            if kind.is_dir() && !tops.contains(&path) {
                stack.push(path.clone());
                dirs.push(path);
            } else if kind.is_symlink() && leads_nowhere(&path) {
                links.push(path);
            }
        }
    }
    // The former names of applications.
    let caskroom = prefix.root().join("Caskroom");
    let former = entries(&caskroom)
        .into_iter()
        .map(|(name, kind)| (caskroom.join(name), kind));
    let former = former.filter(|(path, kind)| kind.is_symlink() && leads_nowhere(path));
    links.extend(former.map(|(path, _)| path));
    (links, dirs)
}

/// Whether a link is surely broken, and not only out of this user's reach.
fn leads_nowhere(link: &Path) -> bool {
    match fs::metadata(link) {
        Ok(_) => false,
        Err(error) => error.kind() != io::ErrorKind::PermissionDenied,
    }
}

/// Whether `formula` says that it replaces `path`, or a version of it under another name has it.
fn replaces(prefix: &Prefix, formula: &BrewFormula, path: &Path) -> bool {
    // Another user's file was not put there by a package manager.
    let user = |path: &Path| fs::metadata(path).ok().map(|m| m.uid());
    if user(path).is_none() || user(path) != user(prefix.cellar()) {
        return false;
    }
    let owner = prefix.owner(path);
    if let Some(owner) = &owner
        && owner.receipt().and_then(|r| r.tap()).is_none()
    {
        return false;
    }
    let below = path.strip_prefix(prefix.root()).unwrap_or(path);
    formula
        .link_overwrite
        .iter()
        .any(|allowed| covers(allowed, below))
        || owner.is_some_and(|owner| {
            owner.name != formula.name
                && stem(&owner.name) == stem(&formula.name)
                && (!owner.name.contains('@') || formula.versioned.contains(&owner.name))
        })
}

/// Whether an entry of `link_overwrite` covers a path: the path itself, a directory
/// above it, or a pattern where `*` is anything, `/` included.
fn covers(allowed: &str, path: &Path) -> bool {
    let pattern = regex::escape(allowed).replace(r"\*", ".*");
    (!allowed.is_empty() && path.starts_with(allowed))
        || Regex::new(&format!("^(?s:{pattern})$"))
            .is_ok_and(|pattern| pattern.is_match(path.as_os_str().as_bytes()))
}

/// The name of a formula without its version, `None` if it has no `@`: `node` for
/// `node@24`, `ffmpeg-full` for `ffmpeg@8-full`.
fn unversioned(name: &str) -> Option<String> {
    if !name.contains('@') {
        return None;
    }
    let (short, full) = match name.strip_suffix("-full") {
        Some(short) => (short, "-full"),
        None => (name, ""),
    };
    let base = match short.rsplit_once('@') {
        Some((base, version))
            if !version.is_empty() && version.bytes().all(|b| b.is_ascii_digit() || b == b'.') =>
        {
            base
        }
        _ => short,
    };
    Some(format!("{base}{full}"))
}

/// What all the versions of a formula have in common in their names.
fn stem(name: &str) -> String {
    let base = unversioned(name).unwrap_or_else(|| name.to_owned());
    match base.strip_suffix("-full") {
        Some(short) => short.to_owned(),
        None => base,
    }
}

/// The other versions of a formula that Homebrew has under names of their own (`node`,
/// `node@22`, `ffmpeg-full`), sorted. `all` is every name of the catalog, `aliases`
/// gives the name behind another (`openssl` is `openssl@4`).
///
/// Before one is linked, those of its family that are linked are unlinked: all if it is
/// not linked by default itself, else only those that are not.
pub fn family(name: &str, all: &[String], aliases: &dyn Fn(&str) -> Option<String>) -> Vec<String> {
    let versioned: Vec<(&String, Option<String>)> = all
        .iter()
        .filter(|other| other.contains('@'))
        .map(|other| (other, unversioned(other)))
        .collect();
    let mut family = BTreeSet::new();
    let mut pending = vec![name.to_owned()];
    while let Some(current) = pending.pop() {
        let base = unversioned(&current);
        let prefix = base.as_deref().unwrap_or(&current);
        let twin = match current.strip_suffix("-full") {
            Some(short) => short.to_owned(),
            None => format!("{current}-full"),
        };
        let mut related: Vec<String> = versioned
            .iter()
            .filter(|(_, base)| base.as_deref() == Some(prefix))
            .map(|(other, _)| (*other).clone())
            .collect();
        related.extend(all.contains(&twin).then_some(twin));
        related.extend(base.and_then(|base| {
            if all.contains(&base) {
                Some(base)
            } else {
                aliases(&base)
            }
        }));
        for other in related {
            if other != name && family.insert(other.clone()) {
                pending.push(other);
            }
        }
    }
    family.into_iter().collect()
}

/// Whether a formula that is not linked by default is linked all the same, at its first
/// installation: a version asked for by name (`node@22`) when none of its `family` is
/// here. `keg_only` says why a formula is not linked by default, as
/// [`BrewFormula::keg_only`]; `installed`, whether some version of it is here.
pub fn auto_link(
    name: &str,
    on_request: bool,
    family: &[String],
    keg_only: &dyn Fn(&str) -> Option<String>,
    installed: &dyn Fn(&str) -> bool,
) -> bool {
    let is_version = keg_only(name).is_some_and(|reason| reason.starts_with(api::VERSIONED));
    let base = unversioned(name);
    on_request
        && is_version
        && !installed(name)
        && !family.iter().any(|other| {
            installed(other) || (Some(other) == base.as_ref() && keg_only(other).is_some())
        })
}

#[cfg(test)]
mod tests {
    use std::os::unix::fs::symlink;

    use ferro_testkit::TempDir;

    use super::*;

    mod users;

    fn prefix(dir: &TempDir) -> Prefix {
        let prefix = Prefix::new(dir.path());
        prefix.prepare().unwrap();
        prefix
    }

    /// Creates files; `a -> b` is a link, `a/` an empty directory.
    fn fill(root: &Path, files: &[&str]) {
        for file in files {
            let (path, target) = match file.split_once(" -> ") {
                Some((path, target)) => (root.join(path), Some(target)),
                None => (root.join(file), None),
            };
            if file.ends_with('/') {
                fs::create_dir_all(&path).unwrap();
                continue;
            }
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            match target {
                Some(target) => symlink(target, &path).unwrap(),
                None => fs::write(&path, *file).unwrap(),
            }
        }
    }

    fn keg_with(prefix: &Prefix, name: &str, version: &str, receipt: &str, files: &[&str]) -> Keg {
        let keg = prefix.keg(name, version);
        fill(&keg.path, files);
        fs::create_dir_all(&keg.path).unwrap();
        fs::write(keg.path.join(crate::receipt::FILE), receipt).unwrap();
        keg
    }

    fn keg(prefix: &Prefix, name: &str, files: &[&str]) -> Keg {
        let receipt = r#"{"source":{"tap":"homebrew/core"}}"#;
        keg_with(prefix, name, "1.0", receipt, files)
    }

    fn journal(prefix: &Prefix) -> Journal {
        Journal::new(prefix.staging().join("journal"))
    }

    fn attempt(
        prefix: &Prefix,
        keg: &Keg,
        formula: Option<&BrewFormula>,
        overwrite: bool,
    ) -> Result<Links, Conflict> {
        let options = Options { overwrite };
        let mut journal = journal(prefix);
        let backups = prefix.root().join("Backup");
        let result = link(prefix, keg, formula, &options, &backups, &mut journal).unwrap();
        journal.commit();
        result
    }

    /// Links a package, and says how many links it took.
    fn linked(prefix: &Prefix, keg: &Keg) -> usize {
        assert_eq!(conflicts(prefix, keg).unwrap(), []);
        let made = attempt(prefix, keg, None, false).unwrap().made;
        assert_eq!(missing(prefix, keg).unwrap(), Vec::<PathBuf>::new());
        assert_eq!(conflicts(prefix, keg).unwrap(), []);
        made
    }

    fn unlinked(prefix: &Prefix, keg: &Keg) -> usize {
        let mut journal = journal(prefix);
        let removed = unlink(prefix, keg, &mut journal).unwrap();
        journal.commit();
        removed
    }

    /// Everything in the prefix but the packages: `path`, `path/` or `path -> target`.
    fn tree(prefix: &Prefix) -> Vec<String> {
        fn add(root: &Path, dir: &Path, all: &mut Vec<String>) {
            for (name, kind) in entries(dir) {
                let path = dir.join(name);
                let shown = path.strip_prefix(root).unwrap().display().to_string();
                if shown == "Cellar" {
                    continue;
                }
                if kind.is_symlink() {
                    let target = fs::read_link(&path).unwrap();
                    all.push(format!("{shown} -> {}", target.display()));
                } else if kind.is_dir() {
                    all.push(format!("{shown}/"));
                    add(root, &path, all);
                } else {
                    all.push(shown);
                }
            }
        }
        let mut all = Vec::new();
        add(prefix.root(), prefix.root(), &mut all);
        all
    }

    fn target(prefix: &Prefix, path: &str) -> String {
        fs::read_link(prefix.root().join(path))
            .map(|target| target.display().to_string())
            .unwrap_or_default()
    }

    #[test]
    fn the_rules_are_those_of_homebrew() {
        use Action::{Info, Real, SkipDir, SkipFile, Whole};
        let cases: [(Rule, &str, Action); 44] = [
            (always_real, "bash_completion.d", Real),
            (commands, "sub", SkipDir),
            (include, "openssl", Whole),
            (include, "postgresql@17", Real),
            (include, "postgresql@17/server", Real),
            (include, "postgresql@x", Whole),
            (share, "info/jq.info", Info),
            (share, "info/a/b.info.gz", Info),
            (share, "info/dir", Info),
            (share, "info/.info", Whole),
            (share, "info", Real),
            (share, "locale/locale.alias", SkipFile),
            (share, "icons/hicolor/icon-theme.cache", SkipFile),
            (share, "icons/hicolor/16x16", Real),
            (share, "man/man1", Real),
            // Not in the list, but two lower case letters are a language.
            (share, "man/man1p", Real),
            (share, "man/zh_CN/man1", Real),
            (share, "locale/uz@cyrillic", Real),
            (share, "locale/C", Real),
            (share, "locale/POSIX", Real),
            (share, "locale/8x", Whole),
            (share, "zsh/site-functions", Real),
            (share, "fish", Real),
            (share, "lua", Whole),
            (share, "lua/5.5", Real),
            (share, "guile/site", Real),
            (share, "doc", Real),
            (share, "doc/git", Whole),
            (share, "mime/packages", Real),
            (share, "glib-2.0", Whole),
            (lib, "charset.alias", SkipFile),
            (lib, "pkgconfig", Real),
            (lib, "cmake", Real),
            (lib, "cmake/OpenSSL", Whole),
            (lib, "php/build", Whole),
            (lib, "python3.14/site-packages/pip", Real),
            (lib, "python", Whole),
            (lib, "R", Real),
            (lib, "node_modules", Real),
            (lib, "girepository-1.0", Whole),
            (frameworks, "Python.framework", Real),
            (frameworks, "Python.framework/Versions", Real),
            (frameworks, "Python.framework/Versions/3.14", Whole),
            (frameworks, "Other", Whole),
        ];
        for (rule, path, action) in cases {
            assert_eq!(rule(path.as_bytes()), action, "{path}");
        }
    }

    #[test]
    fn a_package_is_linked_and_unlinked() {
        let dir = TempDir::new("brew-link");
        let prefix = prefix(&dir);
        let before = tree(&prefix);
        let jq = keg(
            &prefix,
            "jq",
            &[
                "README",
                "bin/jq",
                "bin/sub/not-linked",
                "etc/bash_completion.d/jq",
                "Frameworks/A.framework/Versions/1/A",
                "lib/foo/.DS_Store",
                "lib/foo/1",
                "lib/flink -> foo",
                "lib/pkgconfig/jq.pc",
                "lib/python3.14/site-packages/jq/a.py",
                "lib/python3.14/site-packages/jq/a.pyc",
                "lib/python3.14/other.pyc",
                "libexec/tool",
                "share/App.app/Contents",
                "share/info/dir",
                "share/info/jq.info",
                "share/man/man1/jq.1",
                "var/log/jq",
            ],
        );
        assert_eq!(linked(&prefix, &jq), 10);
        let mut expected: Vec<&str> = vec![
            "Frameworks/",
            "Frameworks/A.framework/",
            "Frameworks/A.framework/Versions/",
            "Frameworks/A.framework/Versions/1 -> ../../../Cellar/jq/1.0/Frameworks/A.framework/Versions/1",
            "bin/",
            "bin/jq -> ../Cellar/jq/1.0/bin/jq",
            "etc/",
            "etc/bash_completion.d/",
            "etc/bash_completion.d/jq -> ../../Cellar/jq/1.0/etc/bash_completion.d/jq",
            "include/",
            "lib/",
            "lib/flink -> ../Cellar/jq/1.0/lib/flink",
            "lib/foo -> ../Cellar/jq/1.0/lib/foo",
            "lib/pkgconfig/",
            "lib/pkgconfig/jq.pc -> ../../Cellar/jq/1.0/lib/pkgconfig/jq.pc",
            "lib/python3.14/",
            "lib/python3.14/other.pyc -> ../../Cellar/jq/1.0/lib/python3.14/other.pyc",
            "lib/python3.14/site-packages/",
            "lib/python3.14/site-packages/jq/",
            "lib/python3.14/site-packages/jq/a.py -> ../../../../Cellar/jq/1.0/lib/python3.14/site-packages/jq/a.py",
            "opt/",
            "opt/jq -> ../Cellar/jq/1.0",
            "sbin/",
            "share/",
            "share/info/",
            "share/info/jq.info -> ../../Cellar/jq/1.0/share/info/jq.info",
            "share/man/",
            "share/man/man1/",
            "share/man/man1/jq.1 -> ../../../Cellar/jq/1.0/share/man/man1/jq.1",
            "var/",
            "var/homebrew/",
            "var/homebrew/linked/",
            "var/homebrew/linked/jq -> ../../../Cellar/jq/1.0",
        ];
        expected.sort_unstable();
        let mut now = tree(&prefix);
        now.sort_unstable();
        assert_eq!(now, expected);
        // Linking again only makes what is missing.
        assert_eq!(linked(&prefix, &jq), 0);
        fs::remove_file(prefix.root().join("bin/jq")).unwrap();
        assert_eq!(
            missing(&prefix, &jq).unwrap(),
            [prefix.root().join("bin/jq")]
        );
        assert_eq!(linked(&prefix, &jq), 1);

        // `opt` stays, and so does what is not the package's.
        fs::write(prefix.root().join("lib/python3.14/mine"), "").unwrap();
        assert_eq!(unlinked(&prefix, &jq), 10);
        let mut left = tree(&prefix);
        for own in [
            "lib/python3.14/",
            "lib/python3.14/mine",
            "opt/jq -> ../Cellar/jq/1.0",
        ] {
            let at = left.iter().position(|path| path == own).unwrap();
            left.remove(at);
        }
        assert_eq!(left, before);
        assert_eq!(prefix.in_opt("jq").as_deref(), Some("1.0"));
    }

    #[test]
    fn a_shared_directory_is_split_between_packages() {
        let dir = TempDir::new("brew-link");
        let prefix = prefix(&dir);
        let gettext = keg(
            &prefix,
            "gettext",
            &[
                "share/gettext/ABOUT",
                "share/gettext/m4/a",
                "share/gettext/its -> m4",
            ],
        );
        let glib = keg(&prefix, "glib", &["share/gettext/xml/b", "share/gettext/c"]);
        assert_eq!(linked(&prefix, &gettext), 1);
        let before = tree(&prefix);
        let mut undone = journal(&prefix);
        link(
            &prefix,
            &glib,
            None,
            &Options::default(),
            dir.path(),
            &mut undone,
        )
        .unwrap()
        .unwrap();
        assert_eq!(undone.undo(), Vec::<String>::new());
        assert_eq!(tree(&prefix), before);

        // Three links of gettext made again, two of glib.
        assert_eq!(linked(&prefix, &glib), 5);
        let own = |path: &str| target(&prefix, &format!("share/gettext/{path}"));
        assert_eq!(own(""), "");
        assert_eq!(own("ABOUT"), "../../Cellar/gettext/1.0/share/gettext/ABOUT");
        assert_eq!(
            own("m4/a"),
            "../../../Cellar/gettext/1.0/share/gettext/m4/a"
        );
        assert_eq!(own("its"), "../../Cellar/gettext/1.0/share/gettext/its");
        assert_eq!(own("xml"), "../../Cellar/glib/1.0/share/gettext/xml");
        assert_eq!(missing(&prefix, &gettext).unwrap(), Vec::<PathBuf>::new());
        assert_eq!(unlinked(&prefix, &glib), 2);
        assert_eq!(unlinked(&prefix, &gettext), 3);
        assert!(!prefix.root().join("share/gettext").exists());
    }

    #[test]
    fn a_conflict_leaves_only_the_opt_link() {
        let dir = TempDir::new("brew-link");
        let prefix = prefix(&dir);
        let a = keg(&prefix, "a", &["bin/x", "lib/foo/1", "lib/bar/x -> 1"]);
        let b = keg(
            &prefix,
            "b",
            &["bin/a0", "bin/x", "lib/bar/x/y", "lib/foo/2"],
        );
        linked(&prefix, &a);
        let mut before = tree(&prefix);
        let conflict = attempt(&prefix, &b, None, false).unwrap_err();
        assert_eq!(conflict.path, prefix.root().join("bin/x"));
        assert_eq!(conflict.owner.as_ref(), Some(&a));
        // The dry run goes on, into the directory that would be shared.
        let all = conflicts(&prefix, &b).unwrap();
        assert_eq!(all[0], conflict);
        let paths: Vec<_> = all.into_iter().map(|c| c.path).collect();
        // `lib/bar/x` leads nowhere: it would be replaced.
        assert_eq!(paths, [prefix.root().join("bin/x")]);
        fs::write(a.path.join("lib/bar/1"), "").unwrap();
        assert_eq!(
            conflicts(&prefix, &b).unwrap()[1].path,
            prefix.root().join("lib/bar/x")
        );
        before.push("opt/b -> ../Cellar/b/1.0".to_owned());
        before.sort_unstable();
        let mut after = tree(&prefix);
        after.sort_unstable();
        assert_eq!(after, before);
        assert_eq!(prefix.linked("b"), None);

        // By force, but not a directory with something in it.
        fs::remove_dir_all(b.path.join("lib")).unwrap();
        attempt(&prefix, &b, None, true).unwrap();
        assert_eq!(target(&prefix, "bin/x"), "../Cellar/b/1.0/bin/x");
        let c = keg(&prefix, "c", &["lib/mine"]);
        fill(prefix.root(), &["lib/mine/file"]);
        let conflict = attempt(&prefix, &c, None, true).unwrap_err();
        assert_eq!(conflict.path, prefix.root().join("lib/mine"));
        assert_eq!(conflict.owner, None);
    }

    #[test]
    fn a_file_in_place_of_a_directory_is_a_conflict() {
        let dir = TempDir::new("brew-link");
        let prefix = prefix(&dir);
        fill(prefix.root(), &["share/man", "etc/a.d"]);
        let c = keg(&prefix, "c", &["share/man/man1/c.1", "etc/a.d/c", "bin/c"]);
        let found: Vec<_> = conflicts(&prefix, &c)
            .unwrap()
            .into_iter()
            .map(|c| c.path)
            .collect();
        let expected = [
            prefix.root().join("etc/a.d"),
            prefix.root().join("share/man"),
        ];
        assert_eq!(found, expected);
        assert_eq!(
            attempt(&prefix, &c, None, false).unwrap_err().path,
            expected[0]
        );
        assert!(!prefix.root().join("bin/c").exists());
        attempt(&prefix, &c, None, true).unwrap();
        assert!(prefix.root().join("share/man/man1/c.1").exists());

        // A directory of the prefix itself is never replaced: `lib` on a disk that is
        // not there today.
        fs::remove_dir(prefix.root().join("lib")).unwrap();
        symlink("/nonexistent/disk", prefix.root().join("lib")).unwrap();
        let d = keg(&prefix, "d", &["lib/d", "lib/pkgconfig/d.pc"]);
        let expected = Conflict {
            path: prefix.root().join("lib"),
            owner: None,
        };
        assert_eq!(
            conflicts(&prefix, &d).unwrap(),
            std::slice::from_ref(&expected)
        );
        assert_eq!(attempt(&prefix, &d, None, true).unwrap_err(), expected);
    }

    #[test]
    fn what_the_user_arranged_is_kept() {
        let dir = TempDir::new("brew-link");
        let prefix = prefix(&dir);
        // Manuals on another disk, a directory made by hand, a link that leads nowhere.
        fill(
            prefix.root(),
            &["ext/man/", "share/man -> ../ext/man", "bin/sub/"],
        );
        fill(prefix.root(), &["lib/foo -> nowhere"]);
        let c = keg(
            &prefix,
            "c",
            &["share/man/man1/c.1", "bin/sub/in", "lib/foo/1"],
        );
        assert_eq!(linked(&prefix, &c), 3);
        assert!(is_link(&prefix.root().join("ext/man/man1/c.1")));
        assert_eq!(
            target(&prefix, "bin/sub/in"),
            "../../Cellar/c/1.0/bin/sub/in"
        );
        assert_eq!(target(&prefix, "lib/foo"), "../Cellar/c/1.0/lib/foo");
        assert_eq!(unlinked(&prefix, &c), 3);
        assert!(is_link(&prefix.root().join("share/man")));

        // A link made by a step to a directory elsewhere in a package is split in place.
        let d = keg(&prefix, "d", &["libexec/data/1"]);
        let e = keg(&prefix, "e", &["share/data/2"]);
        fill(
            prefix.root(),
            &["share/data -> ../Cellar/d/1.0/libexec/data"],
        );
        linked(&prefix, &d);
        assert_eq!(linked(&prefix, &e), 2);
        assert_eq!(
            target(&prefix, "share/data/1"),
            "../../Cellar/d/1.0/libexec/data/1"
        );
    }

    #[test]
    fn links_of_a_package_out_of_it() {
        let dir = TempDir::new("brew-link");
        let prefix = prefix(&dir);
        let up = "../../../..";
        let bar = keg(&prefix, "bar", &["lib/x", "lib/w"]);
        linked(&prefix, &bar);
        let files = [
            // To its own place in the prefix, to the same file of another through `opt`.
            format!("etc/clang -> {up}/etc/clang"),
            format!("lib/x -> {up}/opt/bar/lib/x"),
            format!("lib/y -> {up}/opt/bar/lib/x"),
            "lib/pkgconfig -> example".to_owned(),
        ];
        let files: Vec<&str> = files.iter().map(String::as_str).collect();
        let foo = keg(&prefix, "foo", &files);
        assert_eq!(linked(&prefix, &foo), 2);
        assert_eq!(target(&prefix, "lib/x"), "../Cellar/bar/1.0/lib/x");
        assert_eq!(target(&prefix, "lib/y"), "../Cellar/foo/1.0/lib/y");
        assert_eq!(
            target(&prefix, "lib/pkgconfig"),
            "../Cellar/foo/1.0/lib/pkgconfig"
        );
        // Not through `opt`: in the way.
        let direct = format!("lib/w -> {up}/Cellar/bar/1.0/lib/w");
        let baz = keg(&prefix, "baz", &[&direct]);
        let conflict = attempt(&prefix, &baz, None, false).unwrap_err();
        assert_eq!(conflict.owner, Some(bar));
    }

    #[test]
    fn a_formula_replaces_the_files_it_says() {
        let dir = TempDir::new("brew-link");
        let prefix = prefix(&dir);
        let site = "lib/python3.14/site-packages";
        let new = [format!("{site}/pip/a.py"), format!("{site}/other")];
        let new: Vec<&str> = new.iter().map(String::as_str).collect();
        fill(prefix.root(), &new);
        let python = keg(&prefix, "python@3.14", &new);
        let mut formula = BrewFormula {
            name: "python@3.14".to_owned(),
            versioned: vec!["python@3.13".to_owned()],
            link_overwrite: vec![format!("{site}/pip*")],
            ..BrewFormula::default()
        };
        // Something it may not replace: what was set aside comes back.
        let before = tree(&prefix);
        let conflict = attempt(&prefix, &python, Some(&formula), false).unwrap_err();
        assert_eq!(conflict.path, prefix.root().join(site).join("other"));
        fs::remove_file(prefix.opt("python@3.14")).unwrap();
        assert_eq!(tree(&prefix), before);
        formula.link_overwrite.push(format!("{site}/other/"));
        let links = attempt(&prefix, &python, Some(&formula), false).unwrap();
        let kept = prefix.root().join("Backup").join(new[0]);
        assert!(
            links
                .replaced
                .contains(&(prefix.root().join(new[0]), kept.clone()))
        );
        assert_eq!((links.replaced.len(), links.made), (2, 2));
        assert_eq!(fs::read_to_string(kept).unwrap(), new[0]);

        // Another version under its own name, but not a stranger, nor what a package of
        // unknown origin has.
        let old = keg(&prefix, "python@3.13", &["bin/2to3"]);
        linked(&prefix, &old);
        let owned = keg(&prefix, "python@3.14", &["bin/2to3"]);
        assert_eq!(
            attempt(&prefix, &owned, Some(&formula), false)
                .unwrap()
                .replaced
                .len(),
            1
        );
        fs::remove_file(prefix.root().join("bin/2to3")).unwrap();
        fs::write(old.path.join(crate::receipt::FILE), "{}").unwrap();
        linked(&prefix, &old);
        assert!(attempt(&prefix, &owned, Some(&formula), false).is_err());
        fs::remove_file(prefix.root().join("bin/2to3")).unwrap();
        linked(&prefix, &keg(&prefix, "other", &["bin/2to3"]));
        assert!(attempt(&prefix, &owned, Some(&formula), false).is_err());

        // A cask gives way.
        fs::remove_file(prefix.root().join("bin/2to3")).unwrap();
        fill(
            prefix.root(),
            &["Caskroom/py/1/2to3", "bin/2to3 -> ../Caskroom/py/1/2to3"],
        );
        assert_eq!(conflicts(&prefix, &owned).unwrap(), []);
        assert!(attempt(&prefix, &owned, None, false).is_ok());
    }

    #[test]
    fn patterns_of_files_to_replace() {
        let covers = |allowed: &str, path: &str| covers(allowed, Path::new(path));
        assert!(covers("bin/x", "bin/x") && !covers("bin/x", "bin/xy"));
        assert!(covers("lib/gio/", "lib/gio/modules") && covers("lib/gio", "lib/gio"));
        assert!(covers("include/ggml*", "include/ggml/a.h") && !covers("*.h", "a.hpp"));
        assert!(covers("lib/a.b*c", "lib/a.b/x/c") && !covers("lib/a.b*c", "lib/axb/c"));
        assert!(!covers("", "bin/x") && !covers("/", "bin/x"));
    }

    #[test]
    fn aliases_follow_the_version_in_use() {
        let dir = TempDir::new("brew-link");
        let prefix = prefix(&dir);
        let old = keg_with(
            &prefix,
            "ruby",
            "3.4",
            r#"{"aliases":["ruby@3.4","rb","../x"]}"#,
            &["bin/ruby", "lib/gone"],
        );
        let new = keg_with(
            &prefix,
            "ruby",
            "4.0",
            r#"{"aliases":["ruby@4.0","rb"]}"#,
            &["bin/ruby", "lib/new"],
        );
        linked(&prefix, &old);
        assert_eq!(target(&prefix, "opt/ruby@3.4"), "../Cellar/ruby/3.4");
        // A former name that a migration left, and another package of the family.
        fill(prefix.root(), &["opt/matz -> ../Cellar/ruby/3.4"]);
        let other = keg(&prefix, "ruby@3.3", &["bin/ruby3.3"]);
        linked(&prefix, &other);
        // Straight from one to the other: nothing of the older is left.
        assert_eq!(linked(&prefix, &new), 2);
        for name in ["ruby", "ruby@4.0", "rb", "matz"] {
            assert_eq!(
                target(&prefix, &format!("opt/{name}")),
                "../Cellar/ruby/4.0"
            );
        }
        assert_eq!(target(&prefix, "opt/ruby@3.3"), "../Cellar/ruby@3.3/1.0");
        assert!(!present(&prefix.opt("ruby@3.4")) && !present(&prefix.root().join("lib/gone")));
        assert_eq!(prefix.linked("ruby").as_deref(), Some("4.0"));

        unlinked(&prefix, &new);
        assert!(!present(&prefix.opt("rb")) && present(&prefix.opt("ruby@4.0")));
        fill(
            prefix.root(),
            &[
                "var/homebrew/pinned/matz -> ../../../Cellar/ruby/4.0",
                "var/homebrew/pinned/ruby@3.3 -> ../../../Cellar/ruby@3.3/1.0",
            ],
        );
        let mut journal = journal(&prefix);
        forget(&prefix, &new, &mut journal).unwrap();
        journal.commit();
        let left: Vec<_> = tree(&prefix)
            .into_iter()
            .filter(|path| path.contains(" -> ") && !path.contains("ruby@3.3"))
            .collect();
        assert_eq!(left, Vec::<String>::new());
        assert_eq!(prefix.pinned("ruby@3.3").as_deref(), Some("1.0"));
    }

    #[test]
    fn an_alias_that_moved_to_another_package_is_left_to_it() {
        let dir = TempDir::new("brew-link");
        let prefix = prefix(&dir);
        let version = |name: &str, time: u32, aliases: &str| {
            let receipt = format!(r#"{{"time":{time},"aliases":[{aliases}]}}"#);
            keg_with(&prefix, name, "1", &receipt, &[])
        };
        let old = version("python@3.14", 1, r#""python3","py""#);
        let new = version("python@3.15", 2, r#""python3""#);
        let named = version("py", 1, "");
        let mut journal = journal(&prefix);
        for keg in [&old, &named, &new, &old] {
            optlink(&prefix, keg, &mut journal).unwrap();
        }
        assert_eq!(target(&prefix, "opt/python3"), "../Cellar/python@3.15/1");
        assert_eq!(target(&prefix, "opt/py"), "../Cellar/py/1");
        // A directory with something in it is not ours to remove.
        fs::remove_file(prefix.opt("py")).unwrap();
        fill(prefix.root(), &["opt/py/file"]);
        assert!(optlink(&prefix, &named, &mut journal).is_err());
        assert!(prefix.opt("py").join("file").exists());
    }

    #[test]
    fn broken_links_and_empty_directories_are_pruned() {
        let dir = TempDir::new("brew-link");
        let prefix = prefix(&dir);
        fill(
            prefix.root(),
            &[
                "bin/ok -> ../file",
                "bin/broken -> nowhere",
                "file",
                "lib/a/b/broken -> nowhere",
                "lib/a/c/.DS_Store",
                "lib/kept/file",
                "opt/gone -> ../Cellar/gone/1",
                "etc/mine -> mine",
                "var/data/empty/",
            ],
        );
        let found = broken_links(&prefix);
        assert_eq!(found.len(), 4, "{found:?}");
        assert!(found.iter().all(|link| present(link)));
        let mut would = prunable(&prefix);
        let mut removed = prune(&prefix).unwrap();
        would.sort();
        removed.sort();
        assert_eq!(removed, would);
        assert_eq!(removed.len(), 7);
        for gone in ["bin/broken", "lib/a", "opt/gone", "etc/mine"] {
            assert!(removed.contains(&prefix.root().join(gone)), "{gone}");
            assert!(!present(&prefix.root().join(gone)), "{gone}");
        }
        for kept in [
            "bin/ok",
            "lib/kept/file",
            "include",
            "var/homebrew/linked",
            "var/data/empty",
        ] {
            assert!(present(&prefix.root().join(kept)), "{kept}");
        }
        assert_eq!(prune(&prefix).unwrap(), Vec::<PathBuf>::new());
    }

    #[test]
    fn a_family_is_all_the_versions_of_a_formula() {
        let all: Vec<String> = [
            "ffmpeg",
            "ffmpeg-full",
            "ffmpeg@7",
            "ffmpeg@7-full",
            "gcc",
            "gcc@15",
            "node",
            "node@22",
            "node@24",
            "openssl@3",
            "openssl@4",
            "python-tk@3.14",
            "python@3.14",
            "nodeenv",
            "x@y",
        ]
        .map(str::to_owned)
        .to_vec();
        let aliases = |name: &str| (name == "openssl").then(|| "openssl@4".to_owned());
        let of = |name: &str| family(name, &all, &aliases);
        assert_eq!(of("node"), ["node@22", "node@24"]);
        assert_eq!(of("node@22"), ["node", "node@24"]);
        assert_eq!(of("openssl@3"), ["openssl@4"]);
        assert_eq!(of("openssl@4"), ["openssl@3"]);
        assert_eq!(of("python@3.14"), Vec::<String>::new());
        assert_eq!(of("ffmpeg@7"), ["ffmpeg", "ffmpeg-full", "ffmpeg@7-full"]);
        assert_eq!(of("x@y"), Vec::<String>::new());
        assert_eq!(stem("ffmpeg@7-full"), "ffmpeg");
        assert_eq!(unversioned("x@y").as_deref(), Some("x@y"));
    }

    #[test]
    fn a_version_asked_for_by_name_is_linked_when_alone() {
        let keg_only = |name: &str| match name {
            "node@22" | "libpq@16" => Some(api::VERSIONED.to_owned()),
            "libpq" | "curl" => Some("it conflicts with something".to_owned()),
            _ => None,
        };
        let auto = |name: &str, on_request: bool, others: &[&str], here: &[&str]| {
            let family: Vec<String> = others.iter().map(|n| (*n).to_owned()).collect();
            auto_link(name, on_request, &family, &keg_only, &|n| here.contains(&n))
        };
        assert!(auto("node@22", true, &["node"], &["jq"]));
        assert!(!auto("node@22", false, &["node"], &[]));
        assert!(!auto("node@22", true, &["node"], &["node"]));
        assert!(!auto("node@22", true, &["node"], &["node@22"]));
        // The formula it is a version of is not linked either.
        assert!(!auto("libpq@16", true, &["libpq"], &[]));
        assert!(!auto("curl", true, &[], &[]) && !auto("jq", true, &[], &[]));
    }

    #[test]
    fn unlinking_an_old_version_leaves_the_names_of_the_new_one() {
        let dir = TempDir::new("brew-link");
        let prefix = prefix(&dir);
        let receipt = r#"{"aliases":["ruby@3.4","rb"]}"#;
        let old = keg_with(&prefix, "ruby", "3.4", receipt, &["bin/ruby"]);
        let receipt = r#"{"aliases":["ruby@4.0","rb"]}"#;
        let new = keg_with(&prefix, "ruby", "4.0", receipt, &["bin/ruby"]);
        linked(&prefix, &old);
        linked(&prefix, &new);
        let before = tree(&prefix);
        assert_eq!(unlinked(&prefix, &old), 0);
        let mut journal = journal(&prefix);
        forget(&prefix, &old, &mut journal).unwrap();
        assert_eq!(tree(&prefix), before);

        // Gone: `opt` must not lead to nothing.
        fs::remove_dir_all(&old.path).unwrap();
        assert!(optlink(&prefix, &old, &mut journal).is_err());
        assert_eq!(tree(&prefix), before);
    }

    #[test]
    fn unlinking_can_be_undone() {
        let dir = TempDir::new("brew-link");
        let prefix = prefix(&dir);
        let glib = keg(&prefix, "glib", &["lib/gio/modules/", "bin/gio"]);
        linked(&prefix, &glib);
        let before = tree(&prefix);
        let mut journal = journal(&prefix);
        unlink(&prefix, &glib, &mut journal).unwrap();
        assert!(!prefix.root().join("lib/gio").exists());
        assert_eq!(journal.undo(), Vec::<String>::new());
        assert_eq!(tree(&prefix), before);
    }

    #[test]
    fn the_files_of_another_package_are_not_touched() {
        let dir = TempDir::new("brew-link");
        let prefix = prefix(&dir);
        let a = keg(
            &prefix,
            "a",
            &["share/a/plugins/", "lib/cmake-1/a", "lib/cmake -> cmake-1"],
        );
        linked(&prefix, &a);
        // Not linked: `share/a` leads to the empty directory of the other.
        let b = keg(&prefix, "b", &["share/a/plugins/b"]);
        assert_eq!(unlinked(&prefix, &b), 0);
        assert!(a.path.join("share/a/plugins").exists());

        // A link of a package is a file, even when it leads to a directory: nothing is
        // written through it.
        let c = keg(&prefix, "c", &["lib/cmake/C/c"]);
        let expected = Conflict {
            path: prefix.root().join("lib/cmake"),
            owner: Some(a.clone()),
        };
        assert_eq!(
            conflicts(&prefix, &c).unwrap(),
            std::slice::from_ref(&expected)
        );
        assert_eq!(attempt(&prefix, &c, None, false).unwrap_err(), expected);
        assert!(!present(&a.path.join("lib/cmake-1/C")));
        attempt(&prefix, &c, None, true).unwrap();
        assert!(prefix.root().join("lib/cmake/C/c").exists());
        assert!(!present(&a.path.join("lib/cmake-1/C")));
    }

    #[test]
    fn links_work_in_a_directory_put_elsewhere() {
        let dir = TempDir::new("brew-link");
        let prefix = Prefix::new(&dir.path().join("prefix"));
        prefix.prepare().unwrap();
        fs::create_dir_all(dir.path().join("a/b/c/man")).unwrap();
        fill(prefix.root(), &["share/man -> ../../a/b/c/man"]);
        let c = keg(&prefix, "c", &["share/man/man1/c.1"]);
        linked(&prefix, &c);
        assert!(prefix.root().join("share/man/man1/c.1").exists());
        assert_eq!(unlinked(&prefix, &c), 1);
    }

    #[test]
    fn a_command_of_ferro_stays() {
        let dir = TempDir::new("link-ferro");
        let prefix = prefix(&dir);
        fill(prefix.root(), &["packages/jq/1/bin/jq"]);
        fs::create_dir_all(prefix.root().join("bin")).unwrap();
        let own = Path::new("../packages/jq/1/bin/jq");
        symlink(own, prefix.root().join("bin/jq")).unwrap();
        let theirs = keg(&prefix, "jq", &["bin/jq", "bin/jq-more"]);
        assert_eq!(linked(&prefix, &theirs), 1);
        assert_eq!(fs::read_link(prefix.root().join("bin/jq")).unwrap(), own);
        assert_eq!(
            target(&prefix, "bin/jq-more"),
            "../Cellar/jq/1.0/bin/jq-more"
        );
        assert_eq!(missing(&prefix, &theirs).unwrap(), [] as [PathBuf; 0]);
        unlinked(&prefix, &theirs);
        assert_eq!(fs::read_link(prefix.root().join("bin/jq")).unwrap(), own);
    }

    #[test]
    fn nothing_is_pruned_when_the_packages_are_not_there() {
        let dir = TempDir::new("brew-link");
        let prefix = prefix(&dir);
        linked(&prefix, &keg(&prefix, "jq", &["bin/jq"]));
        let away = dir.path().join("away");
        fs::rename(prefix.cellar(), &away).unwrap();
        symlink("/nonexistent/disk", prefix.cellar()).unwrap();
        assert_eq!(prune(&prefix).unwrap(), Vec::<PathBuf>::new());
        assert!(is_link(&prefix.root().join("bin/jq")));
    }
}
