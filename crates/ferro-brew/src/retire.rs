//! Puts Homebrew's own code aside, and puts it back. The packages, the applications,
//! their settings and their data never move, and nothing is ever deleted: everything
//! is renamed, on the same disk, into one directory with a journal that says what
//! goes where, written before each move. Whenever this is interrupted,
//! [`restore`] finds its way back.

use std::collections::BTreeSet;
use std::fs::{self, File, OpenOptions};
use std::io::{Read, Write};
use std::os::unix::fs::{MetadataExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::process::Command;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::fs::{failed, is_link, is_real_dir, present, remove_any, resolved};
use crate::survey::{self, Fate, Reason};
use crate::{BrewError, Homebrew, Keg, Prefix, discover, shellenv};

const DIRECTORY: &str = ".ferro-retired-";
const JOURNAL: &str = "journal";
/// The program for `bin/brew`, while it is written.
const SHIM: &str = "brew";

/// What belongs to Homebrew's code at the root of its repository, when that is the
/// prefix itself (Macs with an Apple processor), besides what [`tracked`] says.
const OWN: [&str; 12] = [
    ".dockerignore",
    ".editorconfig",
    ".gitattributes",
    ".github",
    ".gitignore",
    "CHANGELOG.md",
    "LICENSE.txt",
    "README.md",
    "completions",
    "docs",
    "manpages",
    "package",
];

/// The directories of a prefix that are not Homebrew's code, whatever it has in them.
const SHARED: [&str; 12] = [
    "bin",
    "etc",
    "include",
    "lib",
    "libexec",
    "opt",
    "sbin",
    "share",
    "var",
    "Caskroom",
    "Cellar",
    "Frameworks",
];

/// Where Homebrew puts links to its own manual and completions, and to those of the
/// taps: a link to nothing there makes zsh complain each time it starts.
const LINKED: [&str; 5] = [
    "etc/bash_completion.d",
    "share/doc",
    "share/man/man1",
    "share/zsh/site-functions",
    "share/fish/vendor_completions.d",
];

/// Something to know before Homebrew is put aside.
#[derive(Clone, PartialEq, Eq, Debug, Serialize)]
pub struct Finding {
    /// Not to be ignored: something would stop working, or it cannot be done.
    pub blocking: bool,
    pub message: String,
    pub paths: Vec<PathBuf>,
}

/// What was put aside.
#[derive(Clone, PartialEq, Eq, Debug, Serialize)]
pub struct Retired {
    /// Where it all is now.
    pub directory: PathBuf,
    /// Where each thing was, and where it is.
    pub moved: Vec<(PathBuf, PathBuf)>,
    /// Whether something answers to `brew`.
    pub shim: bool,
}

/// A line of the journal, written before what it says is done.
#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
enum Step {
    Move {
        from: PathBuf,
        to: PathBuf,
    },
    /// The program put at `bin/brew`, or what completes its words.
    Shim {
        at: PathBuf,
    },
    /// Nothing is missing.
    Done {},
}

fn blocking(message: impl Into<String>, paths: Vec<PathBuf>) -> Finding {
    Finding {
        blocking: true,
        message: message.into(),
        paths,
    }
}

fn warning(message: impl Into<String>, paths: Vec<PathBuf>) -> Finding {
    Finding {
        blocking: false,
        ..blocking(message, paths)
    }
}

/// All that is worth knowing before [`retire`]. Reads the files of the packages that
/// could mention Homebrew's code: this can take a few seconds.
pub fn check(brew: &Homebrew) -> Result<Vec<Finding>, BrewError> {
    let mut findings = impossible(brew);
    let Some(repository) = &brew.repository else {
        return Ok(findings);
    };
    let mentions = mentions(brew, repository);
    if !mentions.is_empty() {
        findings.push(blocking(
            "these files use Homebrew's own code, which will not be there any more",
            mentions,
        ));
    }

    let survey = survey::survey(brew, None, "")?;
    let mut broken = Vec::new();
    for formula in survey.formulas.iter().filter(|f| f.on_request) {
        for dir in ["bin", "sbin"] {
            for path in children(&brew.prefix.opt(&formula.name).join(dir)) {
                if !fs::metadata(&path).is_ok_and(|m| m.permissions().mode() & 0o111 != 0) {
                    broken.push(path);
                }
            }
        }
    }
    if !broken.is_empty() {
        findings.push(warning("these commands do not work already", broken));
    }
    let held = |wanted: fn(&Reason) -> bool| -> Vec<String> {
        survey
            .formulas
            .iter()
            .filter(|f| matches!(&f.fate, Fate::Held { reason } if wanted(reason)))
            .map(|f| f.name.clone())
            .collect()
    };
    let root = held(|r| matches!(r, Reason::Root { .. }));
    if !root.is_empty() {
        findings.push(warning(
            format!(
                "these run as services of root and go on doing so; upgrading them needs `sudo`: {}",
                root.join(", ")
            ),
            Vec::new(),
        ));
    }
    for tap in survey.taps.iter().filter(|t| !t.commands.is_empty()) {
        findings.push(warning(
            format!(
                "the commands that {} adds to `brew` will no longer work: {}",
                tap.name,
                tap.commands.join(", ")
            ),
            tap.path.iter().cloned().collect(),
        ));
    }
    Ok(findings)
}

/// What makes it impossible, whatever the user says.
fn impossible(brew: &Homebrew) -> Vec<Finding> {
    let root = brew.prefix.root();
    let mut findings = Vec::new();
    if let Some(unfinished) = unfinished(&brew.prefix) {
        findings.push(blocking(
            "Homebrew was being put aside and this was interrupted: restore it first",
            vec![unfinished],
        ));
        return findings;
    }
    let Some(repository) = &brew.repository else {
        findings.push(blocking("Homebrew's code is no longer here", Vec::new()));
        return findings;
    };
    if repository == root && root == Path::new("/usr/local") {
        findings.push(blocking(
            "this Homebrew is laid out as it was years ago, among other software: run `brew update` first",
            Vec::new(),
        ));
    }
    if repository != root && brew.prefix.cellar().starts_with(repository) {
        findings.push(blocking(
            "the packages are among Homebrew's own code: move them to `Cellar` in the prefix first",
            vec![brew.prefix.cellar().to_path_buf()],
        ));
    }
    // What another user makes here, root included, its owner could neither restore nor
    // lock any more.
    if discover::user().is_some_and(|user| user != brew.owner) {
        findings.push(blocking(
            format!(
                "this Homebrew belongs to another user (number {}): do this as that user",
                brew.owner
            ),
            Vec::new(),
        ));
    }
    let unwritable = discover::unwritable(&brew.prefix);
    if !unwritable.is_empty() {
        findings.push(blocking(
            "these directories cannot be written by this user",
            unwritable,
        ));
    }
    let busy = survey::busy(&brew.prefix);
    if !busy.is_empty() {
        findings.push(blocking(
            BrewError::Busy(busy.join(", ")).to_string(),
            Vec::new(),
        ));
    }
    let running = running(repository);
    if !running.is_empty() {
        findings.push(blocking(
            format!("Homebrew is running: {}", running.join(", ")),
            Vec::new(),
        ));
    }
    findings
}

fn children(dir: &Path) -> Vec<PathBuf> {
    let mut paths: Vec<PathBuf> = fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .map(|entry| entry.path())
        .collect();
    paths.sort();
    paths
}

/// The programs running from Homebrew's code.
fn running(repository: &Path) -> Vec<String> {
    let library = repository.join("Library/Homebrew").display().to_string();
    let mut lines: Vec<String> = Vec::new();
    if cfg!(target_os = "linux") {
        for process in children(Path::new("/proc")) {
            let number = process.file_name().and_then(|n| n.to_str()).unwrap_or("");
            if !number.bytes().all(|b| b.is_ascii_digit()) {
                continue;
            }
            let program = fs::read_link(process.join("exe")).unwrap_or_default();
            let words = fs::read(process.join("cmdline")).unwrap_or_default();
            let words = String::from_utf8_lossy(&words).replace('\0', " ");
            lines.push(format!("{number} {} {words}", program.display()));
        }
    } else if let Ok(output) = Command::new("/bin/ps")
        .args(["-axo", "pid=,args="])
        .output()
    {
        let text = String::from_utf8_lossy(&output.stdout);
        lines.extend(text.lines().map(|l| l.trim().to_owned()));
    }
    let me = format!("{} ", std::process::id());
    lines
        .into_iter()
        .filter(|line| line.contains(&library) && !line.starts_with(&me))
        .filter_map(|line| Some(format!("process {}", line.split_whitespace().next()?)))
        .collect()
}

/// The files of packages and settings that name Homebrew's code by its path.
fn mentions(brew: &Homebrew, repository: &Path) -> Vec<PathBuf> {
    // Where the code is the prefix itself, everything mentions the prefix.
    let needle = if repository == brew.prefix.root() {
        format!("{}/Library/", repository.display())
    } else {
        format!("{}/", repository.display())
    };
    let needle = needle.as_bytes();
    let mut found = Vec::new();
    for name in brew.prefix.names() {
        for keg in brew.prefix.kegs(&name) {
            match written_at_install(&keg) {
                Some(files) => {
                    found.extend(files.into_iter().filter(|f| contains(f, needle)));
                }
                None => search(&keg.path, needle, &mut found),
            }
        }
    }
    search(&brew.prefix.root().join("etc"), needle, &mut found);
    // Homebrew's own links go with it.
    let own: BTreeSet<PathBuf> = links(brew, repository).into_iter().collect();
    found.retain(|path| !own.contains(path));
    found
}

/// The only files of a downloaded package where paths of this machine were written:
/// those its receipt lists, and those of its service. `None`: any of them, it was
/// compiled here or its receipt is too old to say.
fn written_at_install(keg: &Keg) -> Option<Vec<PathBuf>> {
    let receipt = keg.receipt()?;
    if !receipt.poured_from_bottle() {
        return None;
    }
    let receipt = receipt.as_value();
    let changed = receipt.get("changed_files")?.as_array()?;
    let mut files: Vec<PathBuf> = changed
        .iter()
        .filter_map(Value::as_str)
        .map(|file| keg.path.join(file))
        .collect();
    files.extend(children(&keg.path).into_iter().filter(|p| !is_note(p)));
    files.sort();
    files.dedup();
    Some(files)
}

/// What only says where a package comes from: its receipt, its list of components.
fn is_note(path: &Path) -> bool {
    path.file_name()
        .is_some_and(|n| n == crate::receipt::FILE || n == "sbom.spdx.json" || n == ".brew")
}

fn search(dir: &Path, needle: &[u8], found: &mut Vec<PathBuf>) {
    let mut stack = vec![dir.to_path_buf()];
    while let Some(dir) = stack.pop() {
        for path in children(&dir) {
            if is_note(&path) {
                continue;
            }
            if is_real_dir(&path) {
                stack.push(path);
            } else if contains(&path, needle) {
                found.push(path);
            }
        }
    }
    found.sort();
}

/// Whether a file, or the target of a link, contains `needle`.
fn contains(path: &Path, needle: &[u8]) -> bool {
    let has = |bytes: &[u8]| bytes.windows(needle.len()).any(|w| w == needle);
    if is_link(path) {
        return has(resolved(path).as_os_str().as_encoded_bytes());
    }
    // A pipe or a socket would never end.
    if !path.is_file() {
        return false;
    }
    let Ok(mut file) = File::open(path) else {
        return false;
    };
    let mut buffer = vec![0; 1 << 16];
    let mut kept = 0;
    // In pieces, each with the end of the one before.
    while let Ok(read) = file.read(&mut buffer[kept..]) {
        if read == 0 {
            return false;
        }
        let end = kept + read;
        if has(&buffer[..end]) {
            return true;
        }
        kept = (needle.len() - 1).min(end);
        buffer.copy_within(end - kept..end, 0);
    }
    false
}

/// Homebrew's links in the prefix, `bin/brew` first, even when it is its program
/// itself.
fn links(brew: &Homebrew, repository: &Path) -> Vec<PathBuf> {
    let root = brew.prefix.root();
    let real = repository.canonicalize().ok();
    let inside = |path: &Path| {
        let target = resolved(path);
        if repository == root {
            // Everything is in the prefix: only what the code has counts.
            return ["bin/brew", "completions", "docs", "manpages", "Library"]
                .iter()
                .any(|own| target.starts_with(repository.join(own)));
        }
        target.starts_with(repository)
            || real.as_ref().is_some_and(|real| {
                let parent = target.parent().and_then(|p| p.canonicalize().ok());
                parent.is_some_and(|p| p.starts_with(real))
            })
    };
    let command = root.join("bin/brew");
    let mut links: Vec<PathBuf> = LINKED
        .iter()
        .flat_map(|dir| children(&root.join(dir)))
        .filter(|path| is_link(path) && inside(path))
        .collect();
    if present(&command) && inside(&command) && !shellenv::is_shim(&command) {
        links.insert(0, command);
    }
    links
}

/// The names at the root of the files Git follows in `repository`, read in its index.
/// Empty when it cannot be read: Homebrew then leaves a few files behind, which do
/// nothing.
fn tracked(repository: &Path) -> BTreeSet<String> {
    let bytes = fs::read(repository.join(".git/index")).unwrap_or_default();
    let number = |at: usize, size: usize| -> Option<usize> {
        let bytes = bytes.get(at..at + size)?;
        Some(bytes.iter().fold(0, |n, b| (n << 8) | usize::from(*b)))
    };
    let mut names = BTreeSet::new();
    // The two usual formats; the third shortens the names, and is only on request.
    if !bytes.starts_with(b"DIRC") || !matches!(number(4, 4), Some(2 | 3)) {
        return names;
    }
    let mut at = 12;
    for _ in 0..number(8, 4).unwrap_or(0) {
        // Dates, sizes and the digest of the content, then flags, one of which says
        // that there are more.
        let Some(flags) = number(at + 60, 2) else {
            break;
        };
        let start = at + 62 + if flags & 0x4000 == 0 { 0 } else { 2 };
        let Some(name) = bytes
            .get(start..)
            .and_then(|rest| rest.split(|b| *b == 0).next())
        else {
            break;
        };
        // Filled with zeros, one at least, up to a multiple of eight.
        at += (start - at + name.len() + 8) / 8 * 8;
        let first = name.split(|b| *b == b'/').next().unwrap_or(name);
        if let Ok(first) = std::str::from_utf8(first)
            && !matches!(first, "" | "." | "..")
        {
            names.insert(first.to_owned());
        }
    }
    names
}

/// What to move, in this order: the command first, so that nobody runs half of
/// Homebrew, and its code last.
fn plan(brew: &Homebrew, repository: &Path, aside: &Path, whole: bool) -> Vec<(PathBuf, PathBuf)> {
    let root = brew.prefix.root();
    let mut moves: Vec<(PathBuf, PathBuf)> = links(brew, repository)
        .into_iter()
        .filter_map(|path| {
            let to = aside.join("prefix").join(path.strip_prefix(root).ok()?);
            Some((path, to))
        })
        .collect();
    let to = aside.join("Homebrew");
    if repository == root {
        let mut own = tracked(repository);
        own.extend(OWN.iter().map(|name| (*name).to_owned()));
        own.retain(|name| !SHARED.contains(&name.as_str()) && name != "Library");
        // What makes it a Homebrew goes last.
        let last = ["Library".to_owned(), ".git".to_owned()];
        moves.extend(
            own.into_iter()
                .chain(last)
                .map(|name| (root.join(&name), to.join(&name)))
                .filter(|(from, _)| present(from)),
        );
    } else if whole {
        moves.push((repository.to_path_buf(), to));
    } else {
        moves.extend(children(repository).into_iter().filter_map(|from| {
            let to = to.join(from.file_name()?);
            Some((from, to))
        }));
    }
    moves
}

/// Puts Homebrew's code aside, in `.ferro-retired-<now>` in the prefix (in its `var`
/// when the prefix itself cannot be written, as `/usr/local`), and `shim` in place of
/// its command, if any. It refuses what is impossible; what [`check`] finds besides
/// is for the caller to show. If it fails, everything is put back.
pub fn retire(brew: &Homebrew, shim: Option<&str>, now: &str) -> Result<Retired, BrewError> {
    if let Some(finding) = impossible(brew).into_iter().next() {
        let mut message = finding.message;
        for path in finding.paths {
            message.push_str(&format!("\n  {}", path.display()));
        }
        return Err(BrewError::Refused(message));
    }
    if now.is_empty() || !now.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-') {
        return Err(BrewError::Refused(format!(
            "`{now}` cannot name a directory"
        )));
    }
    // Held until the end, for `brew update` not to change what is being moved.
    let _lock = survey::update_locked(&brew.prefix)?;
    let root = brew.prefix.root();
    let mut answers = discover::writable(&[root, above(brew)]).into_iter();
    let base = if answers.next() == Some(true) {
        root.to_path_buf()
    } else {
        root.join("var")
    };
    let whole = answers.next() == Some(true);
    let aside = base.join(format!("{DIRECTORY}{now}"));
    if present(&aside) {
        return Err(BrewError::Refused(format!(
            "{} is there already",
            aside.display()
        )));
    }
    put_aside(brew, shim, &aside, whole, &mut || Ok(())).map_err(|problem| {
        let journal = aside.join(JOURNAL);
        if !journal.is_file() {
            remove_empty(&aside);
            return problem;
        }
        match put_back(root, &journal, &mut || Ok(())) {
            Ok(_) => problem,
            Err(other) => BrewError::Refused(format!(
                "{problem}; and Homebrew could not be put back: {other}"
            )),
        }
    })
}

/// The directory that must be written in to move the repository as one.
fn above(brew: &Homebrew) -> &Path {
    brew.repository
        .as_deref()
        .and_then(Path::parent)
        .unwrap_or(Path::new("/"))
}

/// `at_each_step` is called wherever a crash would leave the work half done.
fn put_aside(
    brew: &Homebrew,
    shim: Option<&str>,
    aside: &Path,
    whole: bool,
    at_each_step: &mut dyn FnMut() -> Result<(), BrewError>,
) -> Result<Retired, BrewError> {
    let root = brew.prefix.root();
    let Some(repository) = &brew.repository else {
        return Err(BrewError::Refused(
            "Homebrew's code is no longer here".to_owned(),
        ));
    };
    let moves = plan(brew, repository, aside, whole);
    let command = root.join("bin/brew");
    if shim.is_some() && present(&command) && !moves.iter().any(|(from, _)| *from == command) {
        return Err(BrewError::Refused(format!(
            "{} is not Homebrew's: it stays where it is",
            command.display()
        )));
    }
    // Between two disks nothing can be renamed, and copying could stop half-way.
    let base = aside.parent().unwrap_or(root);
    let disk = |path: &Path| path.symlink_metadata().ok().map(|m| m.dev());
    if let Some((from, _)) = moves.iter().find(|(from, _)| disk(from) != disk(base)) {
        return Err(BrewError::Refused(format!(
            "{} is on another disk than {}: it cannot be put aside in one step",
            from.display(),
            base.display()
        )));
    }

    fs::create_dir(aside).map_err(failed("create", aside))?;
    let mut journal = Journal::create(&aside.join(JOURNAL), root)?;
    let mut write = |step: &Step| journal.write(step);
    at_each_step()?;
    for (from, to) in &moves {
        write(&Step::Move {
            from: from.clone(),
            to: to.clone(),
        })?;
        at_each_step()?;
        if let Some(parent) = to.parent() {
            fs::create_dir_all(parent).map_err(failed("create", parent))?;
        }
        at_each_step()?;
        fs::rename(from, to).map_err(failed("move", from))?;
        at_each_step()?;
    }
    let mut made_here = Vec::new();
    if let Some(text) = shim {
        made_here.push((command, text.to_owned(), 0o755));
        // Only in the place of those of Homebrew: its user has them.
        for (place, shell) in shellenv::COMPLETIONS {
            let place = root.join(place);
            let was_there = moves.iter().any(|(from, _)| *from == place);
            if let (true, Some(text)) = (was_there, shellenv::completion("brew", shell)) {
                made_here.push((place, text, 0o644));
            }
        }
    }
    for (at, text, mode) in made_here {
        // Made aside, then put in place whole, and able to run.
        let made = aside.join(SHIM);
        fs::write(&made, text)
            .and_then(|()| fs::set_permissions(&made, fs::Permissions::from_mode(mode)))
            .map_err(failed("write", &made))?;
        at_each_step()?;
        write(&Step::Shim { at: at.clone() })?;
        at_each_step()?;
        fs::rename(&made, &at).map_err(failed("write", &at))?;
        at_each_step()?;
    }
    write(&Step::Done {})?;
    Ok(Retired {
        directory: aside.to_path_buf(),
        moved: moves,
        shim: shim.is_some(),
    })
}

/// The journal of a retirement: a line of JSON for each step, with paths from the
/// prefix, which can then be moved, or read by a person.
struct Journal<'a> {
    path: PathBuf,
    file: File,
    root: &'a Path,
}

impl<'a> Journal<'a> {
    fn create(path: &Path, root: &'a Path) -> Result<Journal<'a>, BrewError> {
        let file = OpenOptions::new()
            .append(true)
            .create_new(true)
            .open(path)
            .map_err(failed("create", path))?;
        // Its name too must be on the disk, and that of its directory. Not every disk
        // can be asked this: then it is as good as it gets.
        for dir in path.ancestors().skip(1).take(2) {
            let _ = ferro_platform::flush_alone([dir]);
        }
        Ok(Journal {
            path: path.to_path_buf(),
            file,
            root,
        })
    }

    fn write(&mut self, step: &Step) -> Result<(), BrewError> {
        let short = |path: &Path| path.strip_prefix(self.root).unwrap_or(path).to_path_buf();
        let step = match step {
            Step::Move { from, to } => Step::Move {
                from: short(from),
                to: short(to),
            },
            Step::Shim { at } => Step::Shim { at: short(at) },
            Step::Done {} => Step::Done {},
        };
        let mut line =
            serde_json::to_string(&step).map_err(|e| BrewError::Refused(e.to_string()))?;
        line.push('\n');
        // On the disk before the move it announces, even if the machine stops.
        self.file
            .write_all(line.as_bytes())
            .and_then(|()| ferro_platform::flush_file(&self.file))
            .map_err(failed("write", &self.path))
    }
}

fn read_journal(path: &Path, root: &Path) -> Result<Vec<Step>, BrewError> {
    // As bytes: a crash can cut the last line inside a letter.
    let text = fs::read(path).map_err(failed("read", path))?;
    let full = |path: PathBuf| root.join(path);
    let mut lines: Vec<&[u8]> = text.split(|b| *b == b'\n').collect();
    let cut = lines.pop_if(|last| last.is_empty()).is_none();
    let mut steps = Vec::new();
    for (number, line) in lines.iter().enumerate() {
        steps.push(match serde_json::from_slice(line) {
            Ok(Step::Move { from, to }) => Step::Move {
                from: full(from),
                to: full(to),
            },
            Ok(Step::Shim { at }) => Step::Shim { at: full(at) },
            Ok(Step::Done {}) => Step::Done {},
            // The last line, cut by a crash: what it announces was not done.
            Err(_) if cut && number + 1 == lines.len() => break,
            Err(error) => {
                return Err(BrewError::Refused(format!(
                    "{}, line {}: {error}",
                    path.display(),
                    number + 1
                )));
            }
        });
    }
    Ok(steps)
}

/// The directories where Homebrew was put aside in this prefix, the last one last.
fn asides(prefix: &Prefix) -> Vec<PathBuf> {
    let mut found: Vec<PathBuf> = [prefix.root().to_path_buf(), prefix.root().join("var")]
        .iter()
        .flat_map(|dir| children(dir))
        .filter(|path| {
            path.file_name()
                .is_some_and(|n| n.as_encoded_bytes().starts_with(DIRECTORY.as_bytes()))
                && is_real_dir(path)
        })
        .collect();
    found.sort_by(|a, b| a.file_name().cmp(&b.file_name()));
    found
}

/// Where Homebrew's code is when it was put aside in this prefix, the last one first.
pub fn put_aside_code(prefix: &Prefix) -> Vec<PathBuf> {
    let code = asides(prefix).into_iter().rev();
    code.map(|dir| dir.join("Homebrew")).collect()
}

fn journals(prefix: &Prefix) -> Vec<PathBuf> {
    asides(prefix)
        .into_iter()
        .map(|dir| dir.join(JOURNAL))
        .filter(|journal| journal.is_file())
        .collect()
}

/// A retirement, or a restoration, that did not reach its end.
fn unfinished(prefix: &Prefix) -> Option<PathBuf> {
    let journal = journals(prefix).pop()?;
    let steps = read_journal(&journal, prefix.root()).unwrap_or_default();
    let finished = steps.last() == Some(&Step::Done {})
        && steps.iter().all(|step| match step {
            Step::Move { to, .. } => present(to),
            _ => true,
        });
    (!finished).then_some(journal)
}

/// Puts the Homebrew last put aside back where it was, even if either was
/// interrupted: what is in place already is left there. Says what was put back.
pub fn restore(prefix: &Prefix) -> Result<Vec<PathBuf>, BrewError> {
    if let Some(journal) = journals(prefix).pop() {
        return put_back(prefix.root(), &journal, &mut || Ok(()));
    }
    // Stopped before the first line, or after the last thing was put back.
    let emptied = asides(prefix)
        .iter()
        .filter(|dir| remove_empty(dir))
        .count();
    if emptied > 0 {
        return Ok(Vec::new());
    }
    Err(BrewError::Refused(format!(
        "no Homebrew was put aside in {}",
        prefix.root().display()
    )))
}

fn put_back(
    root: &Path,
    journal: &Path,
    at_each_step: &mut dyn FnMut() -> Result<(), BrewError>,
) -> Result<Vec<PathBuf>, BrewError> {
    let steps = read_journal(journal, root)?;

    // Before anything moves: whatever came in between is the user's, and stays.
    let ours = |path: &Path| {
        let shim = steps
            .iter()
            .any(|s| matches!(s, Step::Shim { at } if at == path));
        shim && shellenv::is_shim(path)
    };
    let mut taken: Vec<String> = Vec::new();
    for step in &steps {
        if let Step::Move { from, to } = step
            && present(to)
            && present(from)
            && !ours(from)
            && !(is_real_dir(to) && is_real_dir(from) && children(from).is_empty())
        {
            taken.push(from.display().to_string());
        }
    }
    if !taken.is_empty() {
        return Err(BrewError::Refused(format!(
            "there is something else now where Homebrew was: {}. Move it away, then restore again",
            taken.join(", ")
        )));
    }

    // What the last line announces may never have been done; the rest is somewhere.
    let lost: Vec<String> = steps
        .iter()
        .take(steps.len().saturating_sub(1))
        .filter_map(|step| match step {
            Step::Move { from, to } if !present(to) && !present(from) => {
                Some(to.display().to_string())
            }
            _ => None,
        })
        .collect();
    if !lost.is_empty() {
        return Err(BrewError::Refused(format!(
            "Homebrew cannot be put back, a part of it is no longer there: {}. Install it again, or remove {} to forget it",
            lost.join(", "),
            journal.parent().unwrap_or(root).display()
        )));
    }

    let mut restored = Vec::new();
    for step in steps.iter().rev() {
        match step {
            Step::Done {} => {}
            Step::Shim { at } => {
                if shellenv::is_shim(at) {
                    fs::remove_file(at).map_err(failed("remove", at))?;
                }
                at_each_step()?;
            }
            Step::Move { from, to } => {
                if !present(to) {
                    continue;
                }
                if let Some(parent) = from.parent() {
                    fs::create_dir_all(parent).map_err(failed("create", parent))?;
                }
                at_each_step()?;
                fs::rename(to, from).map_err(failed("move", to))?;
                restored.push(from.clone());
                at_each_step()?;
            }
        }
    }

    // Only the directories made for the moves are left, all empty.
    let aside = journal.parent().unwrap_or(root);
    remove_any(&aside.join(SHIM)).map_err(failed("remove", aside))?;
    fs::remove_file(journal).map_err(failed("remove", journal))?;
    at_each_step()?;
    remove_empty(aside);
    restored.reverse();
    Ok(restored)
}

/// Removes a directory with only empty directories inside; `false` when there is
/// anything else, which stays.
fn remove_empty(dir: &Path) -> bool {
    let mut empty = true;
    for path in children(dir) {
        empty &= is_real_dir(&path) && remove_empty(&path);
    }
    empty && fs::remove_dir(dir).is_ok()
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;
    use std::os::unix::fs::symlink;

    use ferro_testkit::TempDir;

    use super::*;

    const NOW: &str = "20261223-101500";

    fn write(path: &Path, text: &str) {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
    }

    fn link(target: &str, path: &Path) {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        symlink(target, path).unwrap();
    }

    /// The index of Git, with these files in it.
    fn git_index(repository: &Path, files: &[&str]) {
        let mut bytes = b"DIRC\0\0\0\x02\0\0\0".to_vec();
        bytes.push(u8::try_from(files.len()).unwrap());
        for file in files {
            bytes.extend([0xff; 60]);
            bytes.extend([0, u8::try_from(file.len()).unwrap()]);
            bytes.extend(file.as_bytes());
            bytes.push(0);
            while !(bytes.len() - 12).is_multiple_of(8) {
                bytes.push(0);
            }
        }
        fs::write(repository.join(".git/index"), bytes).unwrap();
    }

    /// A prefix with a package, an application, settings and data, and Homebrew's code
    /// in `Homebrew` or in the prefix itself.
    fn homebrew(root: &Path, same: bool) -> Homebrew {
        let prefix = Prefix::new(root);
        prefix.prepare().unwrap();
        let code = if same {
            root.to_path_buf()
        } else {
            root.join("Homebrew")
        };
        write(&code.join("Library/Homebrew/brew.sh"), "code");
        write(
            &code.join("Library/Taps/acme/homebrew-tools/cmd/brew-hi.rb"),
            "ruby",
        );
        write(&code.join(".git/config"), "git");
        git_index(
            &code,
            &["bin/brew", "docs/README.md", ".tool/settings", "NOTES"],
        );
        write(&code.join(".tool/settings"), "tool");
        write(&code.join("NOTES"), "notes");
        write(&code.join("bin/brew"), "#!/bin/bash\n");
        write(&code.join("completions/bash/brew"), "complete");
        write(&code.join("docs/README.md"), "docs");
        write(&code.join("manpages/brew.1"), "man");
        write(&code.join("README.md"), "readme");
        let up = if same { "" } else { "Homebrew/" };
        if !same {
            link("../Homebrew/bin/brew", &root.join("bin/brew"));
        }
        link(
            &format!("../../{up}completions/bash/brew"),
            &root.join("etc/bash_completion.d/brew"),
        );
        link(&format!("../../{up}docs"), &root.join("share/doc/homebrew"));
        link(
            &format!("../../../{up}manpages/brew.1"),
            &root.join("share/man/man1/brew.1"),
        );
        let keg = root.join("Cellar/jq/1.8.2");
        write(
            &keg.join("INSTALL_RECEIPT.json"),
            r#"{"poured_from_bottle":true,"changed_files":["lib/jq.pc"],"source":{"tap":"homebrew/core"}}"#,
        );
        write(&keg.join("bin/jq"), "program");
        fs::set_permissions(keg.join("bin/jq"), fs::Permissions::from_mode(0o755)).unwrap();
        write(&keg.join("lib/jq.pc"), "nothing");
        link("../Cellar/jq/1.8.2", &root.join("opt/jq"));
        link("../Cellar/jq/1.8.2/bin/jq", &root.join("bin/jq"));
        // A manual of another, and a file of the user with a name Homebrew uses.
        link(
            "../../../Cellar/jq/1.8.2/lib/jq.pc",
            &root.join("share/man/man1/jq.1"),
        );
        write(&root.join("share/zsh/site-functions/_brew"), "mine");
        write(&root.join("Caskroom/font/1/f.ttf"), "font");
        write(&root.join("etc/redis.conf"), "conf");
        write(&root.join("var/mysql/data"), "data");
        Homebrew {
            caskroom: root.join("Caskroom"),
            repository: Some(code),
            arch: None,
            owner: fs::metadata(root).unwrap().uid(),
            default: false,
            prefix,
        }
    }

    /// Every path under `root`, with what it holds.
    fn tree(root: &Path) -> BTreeMap<PathBuf, String> {
        let mut all = BTreeMap::new();
        let mut stack = children(root);
        while let Some(path) = stack.pop() {
            let holds = if is_link(&path) {
                format!("-> {}", fs::read_link(&path).unwrap().display())
            } else if path.is_dir() {
                stack.extend(children(&path));
                "dir".to_owned()
            } else {
                String::from_utf8_lossy(&fs::read(&path).unwrap()).into_owned()
            };
            all.insert(path.strip_prefix(root).unwrap().to_path_buf(), holds);
        }
        // Locks are files that stay.
        all.retain(|path, _| !path.starts_with("var/homebrew/locks"));
        all
    }

    fn shim() -> String {
        shellenv::shim(Path::new("/nowhere/ferro"))
    }

    #[test]
    fn what_git_follows_is_read_in_its_index() {
        let dir = TempDir::new("brew-git-index");
        fs::create_dir(dir.path().join(".git")).unwrap();
        assert!(tracked(dir.path()).is_empty());
        // Names of every length, for the zeros that follow them.
        let names: Vec<String> = (1..=17).map(|n| "a".repeat(n)).collect();
        let names: Vec<&str> = names.iter().map(String::as_str).collect();
        git_index(dir.path(), &names);
        assert!(tracked(dir.path()).iter().eq(names.iter()));
        let index = dir.path().join(".git/index");
        let bytes = fs::read(&index).unwrap();
        for length in 0..bytes.len() {
            fs::write(&index, &bytes[..length]).unwrap();
            assert!(tracked(dir.path()).len() <= names.len());
        }
    }

    #[test]
    fn homebrew_goes_aside_and_comes_back() {
        for same in [false, true] {
            let dir = TempDir::new("brew-retire");
            let root = dir.path();
            let brew = homebrew(root, same);
            let before = tree(root);
            let retired = retire(&brew, Some(&shim()), NOW).unwrap();
            assert!(retired.shim);
            assert_eq!(retired.directory, root.join(format!("{DIRECTORY}{NOW}")));
            // None of its code left, all the rest where it was.
            for gone in [
                "Library",
                ".git",
                "README.md",
                "docs",
                "NOTES",
                ".tool",
                "Homebrew",
                "share/doc/homebrew",
                "share/man/man1/brew.1",
            ] {
                assert!(!present(&root.join(gone)), "{gone}");
            }
            assert!(shellenv::is_shim(&root.join("bin/brew")));
            // Tab completes the words of `brew` where it did, and nowhere else.
            let completes = root.join("etc/bash_completion.d/brew");
            assert!(shellenv::is_shim(&completes));
            assert!(!present(&root.join("share/fish")));
            for kept in [
                "Cellar/jq/1.8.2/bin/jq",
                "opt/jq",
                "bin/jq",
                "etc/redis.conf",
                "var/mysql/data",
                "Caskroom/font/1/f.ttf",
                "share/zsh/site-functions/_brew",
                "share/man/man1/jq.1",
            ] {
                assert_eq!(tree(root)[Path::new(kept)], before[Path::new(kept)]);
            }
            let code = retired.directory.join("Homebrew");
            assert!(code.join("Library/Taps/acme/homebrew-tools").is_dir());

            // Not twice.
            let again = Homebrew {
                repository: None,
                ..brew.clone()
            };
            assert!(retire(&again, None, "x").is_err());

            let restored = restore(&brew.prefix).unwrap();
            assert_eq!(restored.len(), retired.moved.len());
            assert_eq!(restored[0], root.join("bin/brew"));
            assert_eq!(tree(root), before);
            assert!(restore(&brew.prefix).is_err());
        }
    }

    /// Runs `work`, stopped at its `n`th step as by a crash; `true` once it goes to its
    /// end.
    fn stopped(
        n: usize,
        work: impl FnOnce(&mut dyn FnMut() -> Result<(), BrewError>) -> Result<(), BrewError>,
    ) -> bool {
        let mut steps = 0;
        let mut fuse = || {
            steps += 1;
            if steps > n {
                return Err(BrewError::Refused("stopped".to_owned()));
            }
            Ok(())
        };
        match work(&mut fuse) {
            Ok(()) => true,
            Err(BrewError::Refused(why)) if why == "stopped" => false,
            Err(other) => panic!("{other}"),
        }
    }

    #[test]
    fn whenever_it_stops_it_can_be_restored() {
        // In the prefix or not, moved as one directory or by its content.
        for (same, whole, base) in [(false, true, ""), (true, true, ""), (false, false, "var")] {
            let dir = TempDir::new("brew-retire-stop");
            let root = dir.path();
            let brew = homebrew(root, same);
            let before = tree(root);
            let aside = root.join(base).join(format!("{DIRECTORY}{NOW}"));
            let mut n = 0;
            loop {
                let finished = stopped(n, |fuse| {
                    put_aside(&brew, Some(&shim()), &aside, whole, fuse).map(|_| ())
                });
                assert_eq!(unfinished(&brew.prefix).is_none(), finished);
                if !finished {
                    // Nothing else is started over it.
                    let refused = retire(&brew, None, "other").unwrap_err().to_string();
                    assert!(refused.contains("interrupted"), "{refused}");
                }
                restore(&brew.prefix).unwrap();
                assert_eq!(tree(root), before, "stopped at step {n}");
                if finished {
                    break;
                }
                n += 1;
            }
            assert!(n > 15, "{n}");
        }
    }

    #[test]
    fn a_restoration_that_stops_can_go_on() {
        for same in [false, true] {
            let dir = TempDir::new("brew-restore-stop");
            let root = dir.path();
            let brew = homebrew(root, same);
            let before = tree(root);
            for n in 0.. {
                let retired = retire(&brew, Some(&shim()), NOW).unwrap();
                let journal = retired.directory.join(JOURNAL);
                let finished = stopped(n, |fuse| put_back(root, &journal, fuse).map(|_| ()));
                if finished {
                    assert_eq!(tree(root), before);
                    break;
                }
                restore(&brew.prefix).unwrap();
                assert_eq!(tree(root), before, "stopped at step {n}");
            }
        }
    }

    #[test]
    fn the_end_of_the_journal_may_be_missing() {
        let dir = TempDir::new("brew-journal-cut");
        let root = dir.path();
        let brew = homebrew(root, false);
        let before = tree(root);
        let journal = retire(&brew, None, NOW).unwrap().directory.join(JOURNAL);
        assert!(!present(&root.join("bin/brew")));
        let mut text = fs::read_to_string(&journal).unwrap();
        assert!(text.starts_with(&format!(
            r#"{{"move":{{"from":"bin/brew","to":"{DIRECTORY}{NOW}/prefix/bin/brew"}}}}"#
        )));
        text.push_str(r#"{"move":{"from":"Cel"#);
        fs::write(&journal, &text).unwrap();
        restore(&brew.prefix).unwrap();
        assert_eq!(tree(root), before);

        // Damaged elsewhere, it is not guessed.
        let journal = retire(&brew, None, NOW).unwrap().directory.join(JOURNAL);
        let text = fs::read_to_string(&journal).unwrap();
        fs::write(&journal, format!("?\n{text}")).unwrap();
        let problem = restore(&brew.prefix).unwrap_err().to_string();
        assert!(problem.contains("line 1"), "{problem}");
    }

    #[test]
    fn what_came_in_between_is_not_overwritten() {
        let dir = TempDir::new("brew-restore-taken");
        let root = dir.path();
        let brew = homebrew(root, false);
        retire(&brew, Some(&shim()), NOW).unwrap();
        // Homebrew was installed again.
        write(&root.join("Homebrew/Library/Homebrew/brew.sh"), "new");
        let during = tree(root);
        let problem = restore(&brew.prefix).unwrap_err().to_string();
        assert!(problem.contains(&root.join("Homebrew").display().to_string()));
        assert_eq!(tree(root), during);
        // An empty directory is nothing.
        fs::remove_dir_all(root.join("Homebrew")).unwrap();
        fs::create_dir(root.join("Homebrew")).unwrap();
        restore(&brew.prefix).unwrap();
        assert!(root.join("Homebrew/Library/Homebrew/brew.sh").is_file());
    }

    #[test]
    fn a_failure_puts_everything_back() {
        let dir = TempDir::new("brew-retire-fail");
        let root = dir.path();
        let brew = homebrew(root, false);
        // An older one, finished, is not touched by the failure of the next.
        fs::create_dir_all(root.join(format!("{DIRECTORY}20250101/Homebrew"))).unwrap();
        write(
            &root.join(format!("{DIRECTORY}20250101/{JOURNAL}")),
            "{\"done\":{}}\n",
        );
        // Another program at `bin/brew`.
        fs::remove_file(root.join("bin/brew")).unwrap();
        write(&root.join("bin/brew"), "other");
        let before = tree(root);
        let problem = retire(&brew, Some(&shim()), NOW).unwrap_err().to_string();
        assert!(problem.contains("not Homebrew's"), "{problem}");
        assert_eq!(tree(root), before);
        assert!(retire(&brew, None, "../x").is_err());
        assert!(retire(&brew, None, "20250101").is_err());
        assert_eq!(tree(root), before);
        // Without a program in its place it can go on, and leaves that file.
        retire(&brew, None, NOW).unwrap();
        assert_eq!(fs::read_to_string(root.join("bin/brew")).unwrap(), "other");
    }

    #[test]
    fn what_matters_is_said_before() {
        let dir = TempDir::new("brew-retire-check");
        let root = dir.path();
        let mut brew = homebrew(root, false);
        let findings = check(&brew).unwrap();
        assert!(findings.iter().all(|f| !f.blocking), "{findings:?}");
        assert!(findings[0].message.contains("acme/tools adds to `brew`"));

        // A file listed in the receipt, one of a package compiled here, settings.
        let mention = format!("x={}/Homebrew/Library/Homebrew/shims", root.display());
        let pc = root.join("Cellar/jq/1.8.2/lib/jq.pc");
        write(&pc, &mention);
        write(&root.join("Cellar/jq/1.8.2/lib/not-listed"), &mention);
        let foo = root.join("Cellar/foo/1.0");
        write(
            &foo.join("INSTALL_RECEIPT.json"),
            &format!(r#"{{"source":{{"tap":"acme/tools","path":"{mention}"}}}}"#),
        );
        // Across the pieces a file is read in.
        write(
            &foo.join("libexec/foo"),
            &format!("{}{mention}", "-".repeat((1 << 16) - 20)),
        );
        write(&foo.join(".brew/foo.rb"), &mention);
        write(&root.join("etc/tool.conf"), &mention);
        let findings = check(&brew).unwrap();
        let blocking: Vec<_> = findings.iter().filter(|f| f.blocking).collect();
        assert_eq!(blocking.len(), 1, "{findings:?}");
        assert_eq!(
            blocking[0].paths,
            [foo.join("libexec/foo"), pc, root.join("etc/tool.conf")]
        );
        let left = crate::left::left(&brew, None, "", &|_| false).unwrap();
        let left: Vec<String> = left.iter().map(ToString::to_string).collect();
        assert!(
            left.contains(&"foo 1.0: from acme/tools, which FERRO does not read".to_owned()),
            "{left:?}"
        );
        let left = crate::left::left(&brew, None, "", &|tap| tap == "acme/tools").unwrap();
        assert!(!left.iter().any(|left| left.name == "foo"), "{left:?}");

        // Homebrew at work: refused, whatever is said.
        let lock = survey::locked(&brew.prefix, &["jq".to_owned()]).unwrap();
        let problem = retire(&brew, None, NOW).unwrap_err().to_string();
        assert!(problem.contains("working on jq"), "{problem}");
        drop(lock);

        brew.prefix = Prefix::with_cellar(root, &root.join("Homebrew/Cellar"));
        let problem = retire(&brew, None, NOW).unwrap_err().to_string();
        assert!(problem.contains("among Homebrew's own code"), "{problem}");
    }

    #[test]
    fn the_links_of_taps_go_and_come_back_too() {
        for same in [false, true] {
            let dir = TempDir::new("brew-retire-taps");
            let root = dir.path();
            let brew = homebrew(root, same);
            let up = if same { "" } else { "Homebrew/" };
            let tap = format!("../../../{up}Library/Taps/acme/homebrew-tools");
            let zsh = root.join("share/zsh/site-functions/_brew_hi");
            let bash = root.join("etc/bash_completion.d/brew-hi");
            link(&format!("{tap}/completions/zsh/_brew_hi"), &zsh);
            link(
                &format!("{}/completions/bash/brew-hi", &tap["../".len()..]),
                &bash,
            );
            let before = tree(root);
            assert!(check(&brew).unwrap().iter().all(|f| !f.blocking));
            retire(&brew, Some(&shim()), NOW).unwrap();
            assert!(!present(&zsh) && !present(&bash));
            assert!(present(&root.join("share/man/man1/jq.1")));
            restore(&brew.prefix).unwrap();
            assert_eq!(tree(root), before);
        }
    }

    #[test]
    fn what_is_lost_is_said_before_anything_moves() {
        let dir = TempDir::new("brew-restore-lost");
        let root = dir.path();
        let brew = homebrew(root, false);
        let aside = retire(&brew, Some(&shim()), NOW).unwrap().directory;
        fs::remove_dir_all(aside.join("Homebrew")).unwrap();
        let during = tree(root);
        let problem = restore(&brew.prefix).unwrap_err().to_string();
        assert!(problem.contains(&aside.join("Homebrew").display().to_string()));
        assert_eq!(tree(root), during);
    }

    #[test]
    fn an_empty_directory_where_a_link_was_is_said_first() {
        let dir = TempDir::new("brew-restore-empty");
        let root = dir.path();
        let brew = homebrew(root, false);
        retire(&brew, Some(&shim()), NOW).unwrap();
        fs::create_dir(root.join("share/doc/homebrew")).unwrap();
        let during = tree(root);
        let problem = restore(&brew.prefix).unwrap_err().to_string();
        assert!(problem.contains("something else now"), "{problem}");
        assert_eq!(tree(root), during);
    }

    #[test]
    fn a_line_cut_inside_a_letter_is_only_a_line_cut() {
        let dir = TempDir::new("brew-journal-letter");
        let root = dir.path();
        let brew = homebrew(root, false);
        let before = tree(root);
        let journal = retire(&brew, None, NOW).unwrap().directory.join(JOURNAL);
        let mut bytes = fs::read(&journal).unwrap();
        bytes.extend(b"{\"move\":{\"from\":\"\xc3");
        fs::write(&journal, bytes).unwrap();
        restore(&brew.prefix).unwrap();
        assert_eq!(tree(root), before);
    }

    #[test]
    fn only_its_owner_puts_it_aside() {
        let dir = TempDir::new("brew-retire-owner");
        let mut brew = homebrew(dir.path(), false);
        let before = tree(dir.path());
        brew.owner += 1;
        let problem = retire(&brew, None, NOW).unwrap_err().to_string();
        assert!(problem.contains("another user"), "{problem}");
        assert_eq!(tree(dir.path()), before);
        assert!(!present(&dir.path().join("var/homebrew/locks")));
    }
}
