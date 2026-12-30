//! Safe extraction of archives (`.tar.gz`, `.tar.xz`, `.zip`).
//!
//! An archive is untrusted input: nothing it contains may be written outside the
//! destination. Every entry is checked before it touches the disk:
//!
//! - absolute paths and `..` are refused;
//! - a symbolic link may only point inside the destination, and nothing is ever
//!   written through a link;
//! - devices and named pipes are refused, and hard links unless they are asked for
//!   (then copied, from a file of the archive only);
//! - permissions are reduced to "executable or not" (no setuid, no world-writable);
//! - the number of entries and the total size are limited (decompression bombs).

use std::cell::Cell;
use std::collections::HashSet;
use std::fs::{self, File};
use std::io::{self, Read, Write};
use std::path::{Component, Path, PathBuf};
use std::rc::Rc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use ferro_model::ArchiveFormat;
use ferro_platform::Twins;

#[derive(Debug, thiserror::Error)]
pub enum ArchiveError {
    #[error("unsafe path in the archive: `{0}` would be written outside the package")]
    UnsafePath(String),
    #[error("unsafe link in the archive: `{entry}` points to `{target}`, outside the package")]
    LinkEscapes { entry: String, target: String },
    #[error("unsafe archive: `{0}` would be written through a symbolic link")]
    ThroughLink(String),
    #[error("unsupported entry in the archive: `{entry}` is a {kind}")]
    UnsupportedEntry { entry: String, kind: &'static str },
    #[error("the archive has more than {0} entries")]
    TooManyEntries(u64),
    #[error("the archive unpacks to more than {0} bytes")]
    TooLarge(u64),
    #[error("the archive is damaged or is not a {format} file: {message}")]
    Corrupt {
        format: &'static str,
        message: String,
    },
    #[error("`binary` artifacts are not archives: there is nothing to extract")]
    NotAnArchive,
    #[error("cannot {action} {path}: {source}")]
    Io {
        action: &'static str,
        path: String,
        #[source]
        source: io::Error,
    },
}

/// What an archive may contain at most.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Limits {
    pub max_entries: u64,
    pub max_bytes: u64,
}

impl Default for Limits {
    fn default() -> Self {
        Limits {
            max_entries: 200_000,
            max_bytes: 4 * 1024 * 1024 * 1024,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub struct Options {
    /// Leading directories of each entry to leave out.
    pub strip_components: u32,
    pub limits: Limits,
    /// Accept a hard link to a file this archive has written before: it becomes a copy
    /// of that file, counted in the limits like any other.
    pub hard_links: bool,
    /// For the packages of Homebrew, made to live in a prefix.
    pub prefix: Option<InPrefix>,
    /// Files keep the dates the archive gives them. For sources: `make` compares them,
    /// and generates again a file that looks older than what it is made from. None is
    /// before 1980 (a `.zip` cannot hold it) nor after the extraction (Ninja would make
    /// everything again without an end).
    pub dates: bool,
}

/// An archive whose destination is a directory of a prefix: `Cellar` in
/// `Cellar/<name>/<version>`. Its links may lead to the shared directories of that
/// prefix (`../../../opt/python/bin/python3`), and its files keep their dates (Guile
/// compares them) and their permissions.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct InPrefix {
    /// How many directories above the destination the prefix is.
    pub levels: u32,
}

/// The directories of a prefix a package may link to.
const SHARED: [&str; 10] = [
    "bin",
    "sbin",
    "lib",
    "libexec",
    "include",
    "share",
    "etc",
    "var",
    "opt",
    "Frameworks",
];

/// What was extracted.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub struct Summary {
    pub files: u64,
    pub bytes: u64,
    /// The date of its newest file, in seconds since the Unix epoch, when the archive
    /// gives dates.
    pub newest: Option<u64>,
}

/// Extracts `archive` into the directory `destination`, created if needed.
pub fn extract(
    archive: &Path,
    format: ArchiveFormat,
    destination: &Path,
    options: &Options,
) -> Result<Summary, ArchiveError> {
    extract_beside(archive, format, destination, options, &mut Twins::none())
}

/// Like [`extract`], where copies of the same files may already be on the disk: those are
/// cloned, once compared with what the archive holds.
pub fn extract_beside(
    archive: &Path,
    format: ArchiveFormat,
    destination: &Path,
    options: &Options,
    twins: &mut Twins,
) -> Result<Summary, ArchiveError> {
    let file = File::open(archive).map_err(|e| io_error("open", archive, e))?;
    let mut extractor = Extractor::new(destination, options, twins)?;
    match format {
        ArchiveFormat::TarGz => {
            extractor.tar(flate2::read::MultiGzDecoder::new(file), "tar.gz")?;
        }
        ArchiveFormat::TarXz => extractor.tar(liblzma::read::XzDecoder::new(file), "tar.xz")?,
        ArchiveFormat::Zip => extractor.zip(file)?,
        ArchiveFormat::Binary => return Err(ArchiveError::NotAnArchive),
    }
    extractor.links_stay()?;
    Ok(extractor.summary)
}

/// Extracts an archive `.tar` that is not compressed, or whose content is read as it is
/// decompressed, into the directory `destination`, created if needed.
pub fn extract_tar(
    archive: impl Read,
    destination: &Path,
    options: &Options,
) -> Result<Summary, ArchiveError> {
    let mut twins = Twins::none();
    let mut extractor = Extractor::new(destination, options, &mut twins)?;
    extractor.tar(archive, "tar")?;
    extractor.links_stay()?;
    Ok(extractor.summary)
}

/// How a file is compressed.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Compression {
    Gzip,
    Xz,
}

/// What a compressed file holds, whatever it is.
pub fn decompress(archive: &Path, compression: Compression) -> Result<Box<dyn Read>, ArchiveError> {
    let file = File::open(archive).map_err(|e| io_error("open", archive, e))?;
    Ok(match compression {
        Compression::Gzip => Box::new(flate2::read::MultiGzDecoder::new(file)),
        Compression::Xz => Box::new(liblzma::read::XzDecoder::new(file)),
    })
}

/// What compressed text in memory holds (`.xz`), of at most `most` bytes.
pub fn unxz(compressed: &[u8], most: u64) -> Result<Vec<u8>, ArchiveError> {
    let mut text = Vec::new();
    let read = liblzma::read::XzDecoder::new(compressed).take(most + 1);
    { read }
        .read_to_end(&mut text)
        .map_err(|e| ArchiveError::Corrupt {
            format: "xz",
            message: e.to_string(),
        })?;
    match text.len() as u64 > most {
        true => Err(ArchiveError::TooLarge(most)),
        false => Ok(text),
    }
}

/// An entry of an archive that is only looked at.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Listed {
    pub path: PathBuf,
    pub link: bool,
}

/// The entries of a `.zip`, for what another program will extract.
pub fn list_zip(archive: &Path) -> Result<Vec<Listed>, ArchiveError> {
    let corrupt = |e: zip::result::ZipError| ArchiveError::Corrupt {
        format: "zip",
        message: e.to_string(),
    };
    let file = File::open(archive).map_err(|e| io_error("open", archive, e))?;
    let mut archive = zip::ZipArchive::new(file).map_err(corrupt)?;
    (0..archive.len())
        .map(|index| {
            // Not decompressed: the method may be one that is not known here.
            let entry = archive.by_index_raw(index).map_err(corrupt)?;
            Ok(Listed {
                path: PathBuf::from(entry.name().map_err(corrupt)?.into_owned()),
                link: entry.is_symlink(),
            })
        })
        .collect()
}

/// The most that the names of one entry can take, with what else is said of it.
const LONGEST: u64 = 4 * 1024 * 1024;

/// What is read of a `.tar`. The names of an entry are read whole in memory before any limit of
/// ours can be looked at, and a small archive can hold one of many gigabytes.
struct Metered<R> {
    inner: R,
    meter: Rc<Meter>,
}

/// What can still be read before the next entry is known, and what the last one holds.
struct Meter {
    left: Cell<u64>,
    held: Cell<u64>,
}

impl<R: Read> Metered<R> {
    fn new(inner: R) -> (Metered<R>, Rc<Meter>) {
        let meter = Rc::new(Meter {
            left: Cell::new(LONGEST),
            held: Cell::new(0),
        });
        let shared = Rc::clone(&meter);
        (Metered { inner, meter }, shared)
    }
}

impl<R: Read> Read for Metered<R> {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        let read = self.inner.read(buffer)?;
        match self.meter.left.get().checked_sub(read as u64) {
            Some(left) => self.meter.left.set(left),
            None => return Err(io::Error::other("the name of an entry is too long")),
        }
        Ok(read)
    }
}

/// The next entry, whose names are not too long. What was not read of the one before is passed
/// over first: it is not a name.
fn next_entry<'a, R: Read>(
    entries: &mut tar::Entries<'a, Metered<R>>,
    meter: &Meter,
) -> Option<io::Result<tar::Entry<'a, Metered<R>>>> {
    let read = u64::MAX - meter.left.get();
    let unread = meter.held.get().saturating_sub(read);
    meter.left.set(LONGEST.saturating_add(unread));
    let entry = entries.next();
    meter.left.set(u64::MAX);
    if let Some(Ok(entry)) = &entry {
        // Of a file with holes, `size` counts the holes too.
        let held = match entry.header().entry_type().is_gnu_sparse() {
            true => entry.header().entry_size().unwrap_or(0),
            false => entry.size(),
        };
        meter.held.set(held);
    }
    entry
}

/// The entries of a `.tar`, see [`extract_tar`].
pub fn list_tar(archive: impl Read) -> Result<Vec<Listed>, ArchiveError> {
    let corrupt = |e: io::Error| ArchiveError::Corrupt {
        format: "tar",
        message: e.to_string(),
    };
    let mut listed = Vec::new();
    let (archive, left) = Metered::new(archive);
    let mut archive = tar::Archive::new(archive);
    let mut entries = archive.entries().map_err(corrupt)?;
    while let Some(entry) = next_entry(&mut entries, &left) {
        let entry = entry.map_err(corrupt)?;
        let kind = entry.header().entry_type();
        // The file a hard link is another name of has to be in the archive too.
        if kind.is_hard_link()
            && let Some(path) = entry.link_name().map_err(corrupt)?
        {
            listed.push(Listed {
                path: path.into_owned(),
                link: false,
            });
        }
        listed.push(Listed {
            path: entry.path().map_err(corrupt)?.into_owned(),
            link: kind.is_symlink(),
        });
    }
    Ok(listed)
}

/// The files of a small `.tar.gz`, in memory, by name and in their order: nothing is
/// written, and names are only names. Anything but files and directories is refused.
pub fn read_tar_gz(archive: &[u8], limits: Limits) -> Result<Vec<(String, Vec<u8>)>, ArchiveError> {
    let corrupt = |e: io::Error| ArchiveError::Corrupt {
        format: "tar.gz",
        message: e.to_string(),
    };
    let (archive, names) = Metered::new(flate2::read::GzDecoder::new(archive));
    let mut archive = tar::Archive::new(archive);
    let mut files = Vec::new();
    let (mut count, mut left) = (0, limits.max_bytes);
    let mut entries = archive.entries().map_err(corrupt)?;
    while let Some(entry) = next_entry(&mut entries, &names) {
        let mut entry = entry.map_err(corrupt)?;
        count += 1;
        if count > limits.max_entries {
            return Err(ArchiveError::TooManyEntries(limits.max_entries));
        }
        let name = String::from_utf8_lossy(&entry.path_bytes()).into_owned();
        match entry.header().entry_type() {
            tar::EntryType::Directory | tar::EntryType::XGlobalHeader => continue,
            tar::EntryType::Regular => {}
            _ => {
                return Err(ArchiveError::UnsupportedEntry {
                    entry: name,
                    kind: "link or special file",
                });
            }
        }
        let mut content = Vec::new();
        // One byte more than what is left, to know that there was more.
        (&mut entry)
            .take(left + 1)
            .read_to_end(&mut content)
            .map_err(corrupt)?;
        left = left
            .checked_sub(content.len() as u64)
            .ok_or(ArchiveError::TooLarge(limits.max_bytes))?;
        files.push((name, content));
    }
    Ok(files)
}

/// Writes a `.tar.gz` holding each file of `entries` under its name: regular files
/// only, readable by everyone, without the owner or the time of the files.
pub fn create_tar_gz(output: &Path, entries: &[(String, PathBuf)]) -> Result<(), ArchiveError> {
    let file = File::create(output).map_err(|e| io_error("create", output, e))?;
    let encoder = flate2::write::GzEncoder::new(file, flate2::Compression::default());
    let mut builder = tar::Builder::new(encoder);
    for (name, path) in entries {
        let mut source = File::open(path).map_err(|e| io_error("open", path, e))?;
        let size = source
            .metadata()
            .map_err(|e| io_error("read", path, e))?
            .len();
        let mut header = tar::Header::new_gnu();
        header.set_size(size);
        header.set_mode(0o644);
        header.set_entry_type(tar::EntryType::Regular);
        header.set_mtime(0);
        builder
            .append_data(&mut header, name, &mut source)
            .map_err(|e| io_error("write", output, e))?;
    }
    builder
        .into_inner()
        .and_then(|encoder| encoder.finish())
        .and_then(|mut file| file.flush())
        .map_err(|e| io_error("write", output, e))?;
    Ok(())
}

/// Writes a `.tar.gz` of the package in `directory`: the same bytes for the same files, whoever
/// makes it and when. Programs stay programs; nothing is kept of the owner or the time.
pub fn create_package(output: &Path, directory: &Path) -> Result<(), ArchiveError> {
    let mut found = Vec::new();
    let mut left = vec![directory.to_path_buf()];
    while let Some(place) = left.pop() {
        for entry in std::fs::read_dir(&place).map_err(|e| io_error("read", &place, e))? {
            let path = entry.map_err(|e| io_error("read", &place, e))?.path();
            match path.is_dir() && !path.is_symlink() {
                true => left.push(path),
                false => found.push(path),
            }
        }
    }
    found.sort();
    let file = File::create(output).map_err(|e| io_error("create", output, e))?;
    let encoder = flate2::GzBuilder::new().write(file, flate2::Compression::best());
    let mut builder = tar::Builder::new(encoder);
    for path in found {
        let name = path.strip_prefix(directory).unwrap_or(&path);
        let mut header = tar::Header::new_gnu();
        header.set_mtime(0);
        let written = if path.is_symlink() {
            let target = std::fs::read_link(&path).map_err(|e| io_error("read", &path, e))?;
            header.set_entry_type(tar::EntryType::Symlink);
            header.set_mode(0o777);
            header.set_size(0);
            builder.append_link(&mut header, name, target)
        } else {
            let source = File::open(&path).map_err(|e| io_error("open", &path, e))?;
            let known = source.metadata().map_err(|e| io_error("read", &path, e))?;
            let program = std::os::unix::fs::PermissionsExt::mode(&known.permissions()) & 0o111;
            header.set_entry_type(tar::EntryType::Regular);
            header.set_mode(if program != 0 { 0o755 } else { 0o644 });
            header.set_size(known.len());
            builder.append_data(&mut header, name, source)
        };
        written.map_err(|e| io_error("write", output, e))?;
    }
    builder
        .into_inner()
        .and_then(|encoder| encoder.finish())
        .and_then(|mut file| file.flush())
        .map_err(|e| io_error("write", output, e))
}

fn io_error(action: &'static str, path: &Path, source: io::Error) -> ArchiveError {
    ArchiveError::Io {
        action,
        path: path.display().to_string(),
        source,
    }
}

/// 1 January 1980, the first date of a `.zip`.
const FIRST_DATE: u64 = 315_532_800;
/// The last second of the year 9999.
const LAST_DATE: u64 = 253_402_300_799;

struct Extractor<'a> {
    /// The destination, without symbolic links in its own path.
    root: PathBuf,
    options: Options,
    entries: u64,
    summary: Summary,
    /// The links that were made, and what they hold.
    links: Vec<(PathBuf, PathBuf)>,
    /// When the extraction started, in seconds since the Unix epoch.
    started: u64,
    /// Directories already checked or created, relative to the destination: real
    /// directories, never links. An entry can neither remove nor replace one (a file
    /// or a link cannot be written over a directory), so they need no new check.
    directories: HashSet<PathBuf>,
    /// The files written, relative to the destination: those a hard link may name.
    /// Kept only when hard links are accepted.
    written: HashSet<PathBuf>,
    /// For copying the data of the files.
    buffer: Vec<u8>,
    twins: &'a mut Twins,
}

impl<'a> Extractor<'a> {
    fn new(
        destination: &Path,
        options: &Options,
        twins: &'a mut Twins,
    ) -> Result<Extractor<'a>, ArchiveError> {
        fs::create_dir_all(destination).map_err(|e| io_error("create", destination, e))?;
        let root = destination
            .canonicalize()
            .map_err(|e| io_error("open", destination, e))?;
        Ok(Extractor {
            root,
            options: *options,
            entries: 0,
            summary: Summary::default(),
            links: Vec::new(),
            started: SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map_or(0, |d| d.as_secs()),
            directories: HashSet::new(),
            written: HashSet::new(),
            buffer: vec![0; 64 * 1024],
            twins,
        })
    }

    /// Counts an entry and returns where it goes, relative to the destination; `None`
    /// when the stripped components are all it had.
    fn place(&mut self, raw: &Path) -> Result<Option<PathBuf>, ArchiveError> {
        self.count()?;
        self.locate(raw)
    }

    /// One more thing on the disk, or one more entry.
    fn count(&mut self) -> Result<(), ArchiveError> {
        self.entries += 1;
        let most = self.options.limits.max_entries;
        match self.entries > most {
            true => Err(ArchiveError::TooManyEntries(most)),
            false => Ok(()),
        }
    }

    fn locate(&self, raw: &Path) -> Result<Option<PathBuf>, ArchiveError> {
        let unsafe_path = || ArchiveError::UnsafePath(raw.display().to_string());
        let mut parts = Vec::new();
        for component in raw.components() {
            match component {
                Component::Normal(part) => parts.push(part),
                Component::CurDir => {}
                Component::ParentDir | Component::RootDir | Component::Prefix(_) => {
                    return Err(unsafe_path());
                }
            }
        }
        // A backslash is an ordinary character here, and a separator elsewhere:
        // refuse the doubt (systemd has such names, in the packages of Homebrew).
        if self.options.prefix.is_none() && raw.as_os_str().as_encoded_bytes().contains(&b'\\') {
            return Err(unsafe_path());
        }
        let kept: PathBuf = parts
            .into_iter()
            .skip(self.options.strip_components as usize)
            .collect();
        Ok((!kept.as_os_str().is_empty()).then_some(kept))
    }

    /// The path on disk of `relative`, after checking that nothing on the way to it is
    /// a symbolic link, and creating its parent directories.
    fn prepare(&mut self, relative: &Path) -> Result<PathBuf, ArchiveError> {
        let through_link = || ArchiveError::ThroughLink(relative.display().to_string());
        let count = relative.components().count();
        let parent = relative.parent().unwrap_or(Path::new(""));
        // Its parents were checked for an earlier entry: only the entry itself is left.
        let known = parent.as_os_str().is_empty() || self.directories.contains(parent);
        let (mut current, mut walked, skip) = if known {
            (self.root.join(parent), parent.to_path_buf(), count - 1)
        } else {
            (self.root.clone(), PathBuf::new(), 0)
        };
        for (index, component) in relative.components().enumerate().skip(skip) {
            current.push(component);
            walked.push(component);
            let last = index + 1 == count;
            match fs::symlink_metadata(&current) {
                // The entry itself may replace a file, never a link; its parents must
                // be real directories.
                Ok(meta) if meta.file_type().is_symlink() => return Err(through_link()),
                Ok(meta) if !last && !meta.is_dir() => return Err(through_link()),
                Ok(_) if !last => {
                    self.directories.insert(walked.clone());
                }
                Ok(_) => {}
                Err(e) if e.kind() == io::ErrorKind::NotFound => {
                    if !last {
                        // Nothing else counts one that is only in the name of a file.
                        self.count()?;
                        fs::create_dir(&current).map_err(|e| io_error("create", &current, e))?;
                        self.directories.insert(walked.clone());
                    }
                }
                Err(e) => return Err(io_error("inspect", &current, e)),
            }
        }
        Ok(current)
    }

    fn directory(&mut self, relative: &Path) -> Result<(), ArchiveError> {
        let path = self.prepare(relative)?;
        if !path.is_dir() {
            fs::create_dir(&path).map_err(|e| io_error("create", &path, e))?;
        }
        self.directories.insert(relative.to_path_buf());
        Ok(())
    }

    fn file(
        &mut self,
        relative: &Path,
        (mut data, size): (impl Read, u64),
        mode: Option<u32>,
        modified: Option<u64>,
    ) -> Result<(), ArchiveError> {
        use std::os::unix::fs::PermissionsExt;
        let path = self.prepare(relative)?;
        let mode = match mode {
            // As Homebrew leaves them: a configuration that holds a password (`redis.conf`)
            // is only for its owner. What others could write, or run as someone else, is not.
            Some(mode) if self.options.prefix.is_some() => mode & 0o755 | 0o400,
            // Executable or not: nothing else of the archive's permissions is kept.
            Some(mode) if mode & 0o111 != 0 => 0o755,
            _ => 0o644,
        };
        let mut file = self
            .twins
            .create(relative, &path, size)
            .map_err(|e| io_error("write", &path, e))?;
        // One byte more than what is left tells a file that is too large.
        let left = self.options.limits.max_bytes - self.summary.bytes;
        let mut limited = (&mut data).take(left + 1);
        let mut written: u64 = 0;
        loop {
            let read = match limited.read(&mut self.buffer) {
                Ok(0) => break,
                Ok(read) => read,
                Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                Err(e) => return Err(io_error("write", &path, e)),
            };
            written += read as u64;
            if written > left {
                return Err(ArchiveError::TooLarge(self.options.limits.max_bytes));
            }
            file.write_all(&self.buffer[..read])
                .map_err(|e| io_error("write", &path, e))?;
        }
        let file = self
            .twins
            .finish(file)
            .map_err(|e| io_error("write", &path, e))?;
        // On the open file: the umask may have taken bits off the mode it was
        // created with.
        file.set_permissions(fs::Permissions::from_mode(mode))
            .map_err(|e| io_error("write", &path, e))?;
        if self.options.prefix.is_some() || self.options.dates {
            let modified = match self.options.dates {
                true => modified.map(|date| self.settled(date)),
                false => modified,
            };
            if let Some(date) =
                modified.and_then(|s| UNIX_EPOCH.checked_add(Duration::from_secs(s)))
            {
                let _ = file.set_modified(date);
            }
        }
        if self.options.hard_links {
            self.written.insert(relative.to_path_buf());
        }
        self.summary.files += 1;
        self.summary.bytes += written;
        Ok(())
    }

    /// The date given to a file of a source, from the one its archive has.
    fn settled(&self, date: u64) -> u64 {
        // A negative number: before 1970.
        let date = if i64::try_from(date).is_ok() { date } else { 0 };
        date.min(self.started).max(FIRST_DATE)
    }

    /// Counts the date of a file, unless it is not one: negative, or after the year 9999.
    fn dated(&mut self, date: Option<u64>) {
        let date = date.filter(|date| *date <= LAST_DATE);
        self.summary.newest = self.summary.newest.max(date);
    }

    fn symlink(&mut self, relative: &Path, target: &Path) -> Result<(), ArchiveError> {
        let escapes = || ArchiveError::LinkEscapes {
            entry: relative.display().to_string(),
            target: target.display().to_string(),
        };
        // A program of the system (`/bin/dash`), said in full: nothing is ever written
        // through a link, here or later.
        if self.options.prefix.is_some()
            && target.is_absolute()
            && target.components().all(|c| c != Component::ParentDir)
        {
            return self.write_link(relative, target);
        }
        // Followed step by step from the directory of the link, the target must
        // never leave the destination.
        self.links
            .push((relative.to_path_buf(), target.to_path_buf()));
        let mut depth = relative.components().count() as i64 - 1;
        let prefix = self.options.prefix.map(|p| -i64::from(p.levels));
        // How deep it is in a shared directory of the prefix, once there.
        let mut shared: Option<u32> = None;
        for component in target.components() {
            match (component, shared) {
                (Component::CurDir, _) => {}
                (Component::Normal(_), Some(below)) => shared = Some(below + 1),
                (Component::ParentDir, Some(below)) if below > 0 => shared = Some(below - 1),
                // Above the destination: only a directory the prefix shares.
                (Component::Normal(part), None) if depth < 0 => {
                    if Some(depth) != prefix || !SHARED.iter().any(|name| part == *name) {
                        return Err(escapes());
                    }
                    shared = Some(0);
                }
                (Component::Normal(_), None) => depth += 1,
                (Component::ParentDir, None) => {
                    depth -= 1;
                    if depth < prefix.unwrap_or(0) {
                        return Err(escapes());
                    }
                }
                _ => return Err(escapes()),
            }
        }
        if target.as_os_str().is_empty() || (depth < 0 && shared.is_none()) {
            return Err(escapes());
        }
        self.write_link(relative, target)
    }

    /// Whether each link still leads nowhere out of the destination, once followed through the
    /// others: one can go through another, whatever came first.
    fn links_stay(&self) -> Result<(), ArchiveError> {
        // The packages of Homebrew lead to one another, and to the system.
        if self.options.prefix.is_some() {
            return Ok(());
        }
        for (relative, target) in &self.links {
            let escapes = || ArchiveError::LinkEscapes {
                entry: relative.display().to_string(),
                target: target.display().to_string(),
            };
            let mut at = relative.parent().unwrap_or(Path::new("")).to_path_buf();
            let mut left: Vec<PathBuf> = vec![target.clone()];
            let mut followed = 0;
            while let Some(path) = left.pop() {
                let mut parts = path.components();
                let Some(part) = parts.next() else {
                    continue;
                };
                left.push(parts.as_path().to_path_buf());
                match part {
                    Component::CurDir => {}
                    Component::ParentDir => {
                        if !at.pop() {
                            return Err(escapes());
                        }
                    }
                    Component::Normal(name) => {
                        at.push(name);
                        if let Ok(next) = fs::read_link(self.root.join(&at)) {
                            followed += 1;
                            // In a circle: it leads nowhere.
                            if followed > 40 {
                                break;
                            }
                            at.pop();
                            left.push(next);
                        }
                    }
                    _ => return Err(escapes()),
                }
            }
        }
        Ok(())
    }

    fn write_link(&mut self, relative: &Path, target: &Path) -> Result<(), ArchiveError> {
        let path = self.prepare(relative)?;
        if fs::symlink_metadata(&path).is_ok() {
            fs::remove_file(&path).map_err(|e| io_error("replace", &path, e))?;
            self.written.remove(relative);
        }
        std::os::unix::fs::symlink(target, &path).map_err(|e| io_error("link", &path, e))?;
        self.summary.files += 1;
        Ok(())
    }

    /// A hard link, as a copy of the file it names (its leading directories left out as
    /// those of the entries are), which this archive must have written before.
    fn hard_link(&mut self, relative: &Path, target: &Path) -> Result<(), ArchiveError> {
        use std::os::unix::fs::PermissionsExt;
        let source = self.locate(target)?.filter(|t| self.written.contains(t));
        let Some(source) = source else {
            return Err(ArchiveError::UnsupportedEntry {
                entry: relative.display().to_string(),
                kind: "hard link to a file that is not in the archive",
            });
        };
        if source == relative {
            return Ok(());
        }
        // Checked again: nothing on the way to it became a link.
        let source = self.prepare(&source)?;
        let file = File::open(&source).map_err(|e| io_error("open", &source, e))?;
        let meta = file
            .metadata()
            .map_err(|e| io_error("inspect", &source, e))?;
        // The same name to a disk that does not tell capitals apart: writing it would empty it.
        let path = self.prepare(relative)?;
        if fs::symlink_metadata(&path).is_ok_and(|there| {
            use std::os::unix::fs::MetadataExt;
            (there.dev(), there.ino()) == (meta.dev(), meta.ino())
        }) {
            return Ok(());
        }
        let modified = meta
            .modified()
            .ok()
            .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
            .map(|d| d.as_secs());
        let data = (file, meta.len());
        self.file(relative, data, Some(meta.permissions().mode()), modified)
    }

    fn tar(&mut self, reader: impl Read, format: &'static str) -> Result<(), ArchiveError> {
        let corrupt = |e: io::Error| ArchiveError::Corrupt {
            format,
            message: e.to_string(),
        };
        let (reader, left) = Metered::new(reader);
        let mut archive = tar::Archive::new(reader);
        let mut entries = archive.entries().map_err(corrupt)?;
        while let Some(entry) = next_entry(&mut entries, &left) {
            let mut entry = entry.map_err(corrupt)?;
            let raw = entry.path().map_err(corrupt)?.into_owned();
            let kind = entry.header().entry_type();
            // Metadata of the archive itself, not a file: `git archive` writes a
            // global PAX header (`pax_global_header`, the commit id).
            if matches!(
                kind,
                tar::EntryType::XGlobalHeader | tar::EntryType::XHeader
            ) {
                continue;
            }
            let unsupported = |kind| ArchiveError::UnsupportedEntry {
                entry: raw.display().to_string(),
                kind,
            };
            let Some(relative) = self.place(&raw)? else {
                continue;
            };
            match kind {
                tar::EntryType::Regular | tar::EntryType::Continuous => {
                    let mode = entry.header().mode().ok();
                    let modified = entry.header().mtime().ok();
                    self.dated(modified);
                    let size = entry.size();
                    self.file(&relative, (&mut entry, size), mode, modified)?;
                }
                tar::EntryType::Directory => self.directory(&relative)?,
                tar::EntryType::Symlink => {
                    let target = entry
                        .link_name()
                        .map_err(corrupt)?
                        .ok_or_else(|| unsupported("symbolic link without a target"))?
                        .into_owned();
                    self.symlink(&relative, &target)?;
                }
                tar::EntryType::Link if self.options.hard_links => {
                    let target = entry
                        .link_name()
                        .map_err(corrupt)?
                        .ok_or_else(|| unsupported("hard link without a target"))?
                        .into_owned();
                    self.hard_link(&relative, &target)?;
                }
                tar::EntryType::Link => return Err(unsupported("hard link")),
                tar::EntryType::Char | tar::EntryType::Block => return Err(unsupported("device")),
                tar::EntryType::Fifo => return Err(unsupported("named pipe")),
                _ => return Err(unsupported("special entry")),
            }
        }
        Ok(())
    }

    fn zip(&mut self, file: File) -> Result<(), ArchiveError> {
        let corrupt = |e: zip::result::ZipError| ArchiveError::Corrupt {
            format: "zip",
            message: e.to_string(),
        };
        let mut archive = zip::ZipArchive::new(file).map_err(corrupt)?;
        for index in 0..archive.len() {
            let mut entry = archive.by_index(index).map_err(corrupt)?;
            let raw = PathBuf::from(entry.name().map_err(corrupt)?.into_owned());
            let Some(relative) = self.place(&raw)? else {
                continue;
            };
            if entry.is_dir() {
                self.directory(&relative)?;
            } else if entry.is_symlink() {
                // The target of a link is its content: a path, so a short text.
                let mut target = String::new();
                (&mut entry)
                    .take(4096)
                    .read_to_string(&mut target)
                    .map_err(|e| ArchiveError::Corrupt {
                        format: "zip",
                        message: e.to_string(),
                    })?;
                self.symlink(&relative, Path::new(&target))?;
            } else {
                let mode = entry.unix_mode();
                let modified = self.options.dates.then(|| zip_date(&entry)).flatten();
                self.dated(modified);
                let size = entry.size();
                self.file(&relative, (&mut entry, size), mode, modified)?;
            }
        }
        Ok(())
    }
}

/// The date of a file of a `.zip`, which has no time zone: read as UTC, so that it is
/// the same on every machine.
fn zip_date<R: Read>(entry: &zip::read::ZipFile<'_, R>) -> Option<u64> {
    let date = entry.last_modified()?;
    let day = format!("{:04}-{:02}-{:02}", date.year(), date.month(), date.day());
    let time =
        u64::from(date.hour()) * 3_600 + u64::from(date.minute()) * 60 + u64::from(date.second());
    Some(u64::try_from(ferro_model::parse_date(&day)?).ok()? + time)
}

#[cfg(test)]
mod sizes;
#[cfg(test)]
mod tests {
    use std::os::unix::fs::PermissionsExt;

    use ferro_testkit::{Entry, TempDir, tar_gz, tar_xz, zip};

    use super::*;

    /// Extracts `bytes` into a new directory next to a file that must stay untouched.
    fn unpack(
        bytes: &[u8],
        format: ArchiveFormat,
        options: &Options,
    ) -> (TempDir, Result<Summary, ArchiveError>) {
        let dir = TempDir::new("archive");
        let archive = dir.path().join("archive");
        fs::write(&archive, bytes).unwrap();
        fs::write(dir.path().join("outside"), "untouched").unwrap();
        let result = extract(&archive, format, &dir.path().join("out"), options);
        assert_eq!(
            fs::read_to_string(dir.path().join("outside")).unwrap(),
            "untouched"
        );
        (dir, result)
    }

    fn mode(path: &Path) -> u32 {
        fs::metadata(path).unwrap().permissions().mode() & 0o7777
    }

    #[test]
    fn an_archive_is_looked_at_before_another_program_opens_it() {
        let entries = [
            Entry::file("a/b", "b"),
            Entry::symlink("a/c", "b"),
            Entry::file("../d", ""),
        ];
        let listed = [("a/b", false), ("a/c", true), ("../d", false)].map(|(path, link)| Listed {
            path: path.into(),
            link,
        });
        let dir = TempDir::new("archive-list");
        let path = dir.path().join("archive");
        fs::write(&path, zip(&entries)).unwrap();
        assert_eq!(list_zip(&path).unwrap(), listed);
        for (bytes, compression) in [
            (tar_gz(&entries), Compression::Gzip),
            (tar_xz(&entries), Compression::Xz),
        ] {
            fs::write(&path, bytes).unwrap();
            assert_eq!(
                list_tar(decompress(&path, compression).unwrap()).unwrap(),
                listed
            );
            let out = dir.path().join("out");
            let tar = decompress(&path, compression).unwrap();
            let error = extract_tar(tar, &out, &Options::default()).unwrap_err();
            assert!(matches!(error, ArchiveError::UnsafePath(_)));
            assert_eq!(fs::read_to_string(out.join("a/b")).unwrap(), "b");
            fs::remove_dir_all(&out).unwrap();
        }
    }

    #[test]
    fn extracts_files_directories_and_links_in_every_format() {
        let entries = [
            Entry::Dir("tool-1.0/".into()),
            Entry::bin("tool-1.0/bin/tool", "#!/bin/sh\necho tool\n"),
            Entry::file("tool-1.0/README.md", "read me"),
            Entry::symlink("tool-1.0/bin/alias", "tool"),
            Entry::symlink("tool-1.0/doc", "./README.md"),
        ];
        for (bytes, format) in [
            (tar_gz(&entries), ArchiveFormat::TarGz),
            (tar_xz(&entries), ArchiveFormat::TarXz),
            (zip(&entries), ArchiveFormat::Zip),
        ] {
            let (dir, result) = unpack(&bytes, format, &Options::default());
            let summary = result.unwrap_or_else(|e| panic!("{format:?}: {e}"));
            assert_eq!(summary.files, 4, "{format:?}");
            let out = dir.path().join("out/tool-1.0");
            assert_eq!(
                fs::read_to_string(out.join("README.md")).unwrap(),
                "read me"
            );
            assert_eq!(mode(&out.join("bin/tool")), 0o755, "{format:?}");
            assert_eq!(mode(&out.join("README.md")), 0o644, "{format:?}");
            assert_eq!(
                fs::read_link(out.join("bin/alias")).unwrap(),
                Path::new("tool")
            );
            assert!(
                fs::read_to_string(out.join("bin/alias"))
                    .unwrap()
                    .contains("echo tool")
            );
        }
    }

    /// Archives made by `git archive` (GitHub, GitLab) start with a global PAX
    /// header: metadata, skipped; the files are extracted.
    #[test]
    fn a_global_pax_header_is_metadata() {
        let mut builder = tar::Builder::new(Vec::new());
        let mut global = tar::Header::new_ustar();
        let comment = b"52 comment=0123456789abcdef0123456789abcdef01234567\n";
        global.set_path("pax_global_header").unwrap();
        global.set_entry_type(tar::EntryType::XGlobalHeader);
        global.set_size(comment.len() as u64);
        global.set_cksum();
        builder.append(&global, &comment[..]).unwrap();
        let mut file = tar::Header::new_ustar();
        file.set_path("tool-1.0/README").unwrap();
        file.set_size(4);
        file.set_mode(0o644);
        file.set_cksum();
        builder.append(&file, &b"read"[..]).unwrap();
        let tar = builder.into_inner().unwrap();
        let mut gz = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
        std::io::Write::write_all(&mut gz, &tar).unwrap();
        let (dir, result) = unpack(
            &gz.finish().unwrap(),
            ArchiveFormat::TarGz,
            &Options::default(),
        );
        assert_eq!(result.unwrap().files, 1);
        assert_eq!(
            fs::read_to_string(dir.path().join("out/tool-1.0/README")).unwrap(),
            "read"
        );
        assert!(!dir.path().join("out/pax_global_header").exists());
    }

    #[test]
    fn leading_directories_can_be_stripped() {
        let bytes = tar_gz(&[
            Entry::Dir("tool-1.0/".into()),
            Entry::bin("tool-1.0/tool", "x"),
            Entry::file("tool-1.0/doc/guide.md", "guide"),
            Entry::symlink("tool-1.0/doc/up", "../tool"),
        ]);
        let options = Options {
            strip_components: 1,
            ..Options::default()
        };
        let (dir, result) = unpack(&bytes, ArchiveFormat::TarGz, &options);
        result.unwrap();
        let out = dir.path().join("out");
        assert!(out.join("tool").is_file() && out.join("doc/guide.md").is_file());
        assert!(!out.join("tool-1.0").exists());
        // After stripping, `../tool` from `doc/` is still inside the package.
        assert_eq!(fs::read_to_string(out.join("doc/up")).unwrap(), "x");
    }

    #[test]
    fn paths_that_leave_the_destination_are_refused() {
        for path in [
            "../outside",
            "a/../../outside",
            "/tmp/ferro-evil",
            "a\\..\\outside",
        ] {
            for (bytes, format) in [
                (tar_gz(&[Entry::file(path, "evil")]), ArchiveFormat::TarGz),
                (zip(&[Entry::file(path, "evil")]), ArchiveFormat::Zip),
            ] {
                let (_dir, result) = unpack(&bytes, format, &Options::default());
                assert!(
                    matches!(result, Err(ArchiveError::UnsafePath(_))),
                    "{path} ({format:?}): {result:?}"
                );
            }
        }
        assert!(!Path::new("/tmp/ferro-evil").exists());
    }

    /// Its name alone would take all the memory.
    #[test]
    fn a_name_without_end_is_refused() {
        let mut header = tar::Header::new_gnu();
        header.set_entry_type(tar::EntryType::GNULongName);
        header.set_path("long").unwrap();
        let long = 64 * 1024 * 1024;
        header.set_size(long);
        header.set_cksum();
        let encoder = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
        let mut builder = tar::Builder::new(encoder);
        builder
            .append(&header, io::repeat(b'a').take(long))
            .unwrap();
        let bytes = builder.into_inner().unwrap().finish().unwrap();
        assert!(bytes.len() < 1024 * 1024);
        let (_dir, result) = unpack(&bytes, ArchiveFormat::TarGz, &Options::default());
        let refused =
            |error: ArchiveError| assert!(error.to_string().contains("too long"), "{error}");
        refused(result.unwrap_err());
        refused(read_tar_gz(&bytes, Limits::default()).unwrap_err());
        refused(list_tar(flate2::read::GzDecoder::new(&bytes[..])).unwrap_err());
    }

    #[test]
    fn links_that_leave_the_destination_are_refused() {
        for target in ["/etc/passwd", "../outside", "a/../../outside", ""] {
            for (bytes, format) in [
                (
                    tar_gz(&[Entry::symlink("link", target)]),
                    ArchiveFormat::TarGz,
                ),
                (zip(&[Entry::symlink("link", target)]), ArchiveFormat::Zip),
            ] {
                let (dir, result) = unpack(&bytes, format, &Options::default());
                assert!(
                    matches!(
                        result,
                        Err(ArchiveError::LinkEscapes { .. }
                            | ArchiveError::UnsupportedEntry { .. })
                    ),
                    "{target:?} ({format:?}): {result:?}"
                );
                assert!(fs::symlink_metadata(dir.path().join("out/link")).is_err());
            }
        }
        // One goes through another, whatever comes first.
        for links in [
            [("a/b/up", "../.."), ("evil", "a/b/up/../x")],
            [("evil", "a/b/up/../x"), ("a/b/up", "../..")],
        ] {
            let bytes = tar_gz(&links.map(|(at, to)| Entry::symlink(at, to)));
            let (_dir, result) = unpack(&bytes, ArchiveFormat::TarGz, &Options::default());
            assert!(
                matches!(result, Err(ArchiveError::LinkEscapes { .. })),
                "{result:?}"
            );
        }
        // Those that stay, or go round in circles, harm nobody.
        let bytes = tar_gz(&[
            Entry::file("a/b/file", "x"),
            Entry::symlink("up", "a/b"),
            Entry::symlink("through", "up/../b/file"),
            Entry::symlink("one", "two"),
            Entry::symlink("two", "one"),
        ]);
        let (_dir, result) = unpack(&bytes, ArchiveFormat::TarGz, &Options::default());
        result.unwrap();

        // Stripping a directory must not let a link climb one level higher.
        let bytes = tar_gz(&[Entry::symlink("pkg/link", "../outside")]);
        let options = Options {
            strip_components: 1,
            ..Options::default()
        };
        let (_dir, result) = unpack(&bytes, ArchiveFormat::TarGz, &options);
        assert!(
            matches!(result, Err(ArchiveError::LinkEscapes { .. })),
            "{result:?}"
        );
    }

    #[test]
    fn nothing_is_written_through_a_link() {
        // A link to a directory inside the package, then a file "inside" the link:
        // the start of an escape.
        let inside = [
            Entry::Dir("real/".into()),
            Entry::symlink("alias", "real"),
            Entry::file("alias/file", "x"),
        ];
        // A link replaced by a file of the same name (a zip cannot repeat a name).
        let replaced = [Entry::symlink("name", "other"), Entry::file("name", "x")];
        for (bytes, format) in [
            (tar_gz(&inside), ArchiveFormat::TarGz),
            (zip(&inside), ArchiveFormat::Zip),
            (tar_gz(&replaced), ArchiveFormat::TarGz),
        ] {
            let (_dir, result) = unpack(&bytes, format, &Options::default());
            assert!(
                matches!(result, Err(ArchiveError::ThroughLink(_))),
                "{format:?}: {result:?}"
            );
        }
    }

    #[test]
    fn a_directory_already_checked_cannot_become_a_link() {
        // `d` is known as a directory once `d/a` is written: a link or a file of the
        // same name cannot take its place, so what follows still lands in `d`.
        for entries in [
            vec![
                Entry::Dir("real/".into()),
                Entry::file("d/a", "x"),
                Entry::symlink("d", "real"),
                Entry::file("d/b", "x"),
            ],
            vec![Entry::file("d/a", "x"), Entry::file("d", "x")],
        ] {
            let (dir, result) =
                unpack(&tar_gz(&entries), ArchiveFormat::TarGz, &Options::default());
            assert!(result.is_err(), "{result:?}");
            let root = dir.path().join("out");
            assert!(!root.join("real/b").exists());
            assert!(fs::symlink_metadata(root.join("d")).unwrap().is_dir());
        }
    }

    #[test]
    fn hard_links_and_special_files_are_refused() {
        for entry in [
            Entry::Hardlink {
                path: "link".into(),
                target: "/etc/passwd".into(),
            },
            Entry::Fifo("pipe".into()),
        ] {
            let (_dir, result) =
                unpack(&tar_gz(&[entry]), ArchiveFormat::TarGz, &Options::default());
            assert!(
                matches!(result, Err(ArchiveError::UnsupportedEntry { .. })),
                "{result:?}"
            );
        }
    }

    /// An entry of a `.tar.gz` made here: its kind, its name, its target or content.
    fn packed(entries: &[(tar::EntryType, &str, &str)]) -> Vec<u8> {
        let encoder = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
        let mut builder = tar::Builder::new(encoder);
        for (kind, name, text) in entries {
            let mut header = tar::Header::new_gnu();
            header.set_entry_type(*kind);
            header.set_mode(0o444);
            header.set_mtime(1_000_000);
            if *kind == tar::EntryType::Regular {
                header.set_size(text.len() as u64);
                builder
                    .append_data(&mut header, name, text.as_bytes())
                    .unwrap();
            } else {
                header.set_size(0);
                builder.append_link(&mut header, name, text).unwrap();
            }
        }
        builder.into_inner().unwrap().finish().unwrap()
    }

    #[test]
    fn a_package_of_a_prefix_may_link_to_what_the_prefix_shares() {
        use tar::EntryType::{Link, Regular, Symlink};
        let options = Options {
            hard_links: true,
            prefix: Some(InPrefix { levels: 1 }),
            ..Options::default()
        };
        let bytes = packed(&[
            (Regular, "perl/5/bin/perl", "#!perl"),
            (Link, "perl/5/bin/perl5", "perl/5/bin/perl"),
            (Regular, "perl/5/lib/a\\x2db.unit", "x"),
            (Symlink, "perl/5/sh", "/bin/dash"),
            (Symlink, "perl/5/etc", "../../../etc/perl"),
            (
                Symlink,
                "perl/5/libexec/python",
                "../../../../opt/python/bin/../bin/python3",
            ),
        ]);
        let (dir, result) = unpack(&bytes, ArchiveFormat::TarGz, &options);
        result.unwrap();
        let root = dir.path().join("out/perl/5");
        assert_eq!(
            fs::read_to_string(root.join("bin/perl5")).unwrap(),
            "#!perl"
        );
        // A copy: changing one, which is made writable first, leaves the other alone.
        let program = root.join("bin/perl");
        fs::set_permissions(&program, fs::Permissions::from_mode(0o644)).unwrap();
        fs::write(&program, "changed").unwrap();
        assert_eq!(
            fs::read_to_string(root.join("bin/perl5")).unwrap(),
            "#!perl"
        );
        let date = fs::metadata(root.join("bin/perl5"))
            .unwrap()
            .modified()
            .unwrap();
        assert_eq!(date, UNIX_EPOCH + Duration::from_secs(1_000_000));
        assert!(root.join("lib/a\\x2db.unit").exists());

        // The same archive, for an ordinary package.
        let (_dir, result) = unpack(&bytes, ArchiveFormat::TarGz, &Options::default());
        assert!(matches!(result, Err(ArchiveError::UnsupportedEntry { .. })));

        for target in [
            "../../..",
            "../../../..",
            "../../../Cellar/other/1/bin/x",
            "../../../db/ferro.db",
            "../../../etc/../../x",
            "../../../etc/../../etc/passwd",
            "../../../../etc/passwd",
            "/usr/../etc/passwd",
        ] {
            let bytes = packed(&[(Symlink, "perl/5/link", target)]);
            let (_dir, result) = unpack(&bytes, ArchiveFormat::TarGz, &options);
            assert!(
                matches!(result, Err(ArchiveError::LinkEscapes { .. })),
                "{target}: {result:?}"
            );
        }
        // A hard link to what the archive did not write, or replaced by a link.
        for entries in [
            &[(Link, "perl/5/x", "/etc/passwd")][..],
            &[(Link, "perl/5/x", "perl/5/none")],
            &[
                (Regular, "perl/5/a", "x"),
                (Symlink, "perl/5/a", "b"),
                (Link, "perl/5/x", "perl/5/a"),
            ],
        ] {
            let (_dir, result) = unpack(&packed(entries), ArchiveFormat::TarGz, &options);
            assert!(result.is_err(), "{entries:?}");
        }
    }

    #[test]
    fn the_files_of_a_source_keep_their_dates_and_those_of_a_package_do_not() {
        let entries = [
            (Entry::file("tool/configure", "made"), 1_600_000_000),
            (Entry::file("tool/configure.ac", "source"), 1_500_000_000),
        ];
        let bytes = ferro_testkit::tar_gz_dated(&entries);
        let date = |dir: &TempDir, name: &str| {
            let meta = fs::metadata(dir.path().join("out").join(name)).unwrap();
            let since = meta.modified().unwrap().duration_since(UNIX_EPOCH);
            since.unwrap().as_secs()
        };
        let sources = Options {
            dates: true,
            ..Options::default()
        };
        let (dir, result) = unpack(&bytes, ArchiveFormat::TarGz, &sources);
        assert_eq!(result.unwrap().newest, Some(1_600_000_000));
        assert_eq!(date(&dir, "tool/configure"), 1_600_000_000);
        assert_eq!(date(&dir, "tool/configure.ac"), 1_500_000_000);
        let (dir, result) = unpack(&bytes, ArchiveFormat::TarGz, &Options::default());
        result.unwrap();
        assert!(date(&dir, "tool/configure") > 1_700_000_000);

        // The dates of a `.zip`: 1 January 1980 when its maker gives none.
        let bytes = zip(&[Entry::file("tool/a", "a")]);
        let (dir, result) = unpack(&bytes, ArchiveFormat::Zip, &sources);
        assert_eq!(result.unwrap().newest, Some(315_532_800));
        assert_eq!(date(&dir, "tool/a"), 315_532_800);
    }

    /// Dates that tools cannot take: Ninja never ends with a source from the future,
    /// Python makes no `.zip` of a file from before 1980, GCC refuses a negative
    /// `SOURCE_DATE_EPOCH`.
    #[test]
    fn the_dates_of_a_source_are_after_1980_and_not_in_the_future() {
        let now = || {
            let since = SystemTime::now().duration_since(UNIX_EPOCH);
            since.unwrap().as_secs()
        };
        let sources = Options {
            dates: true,
            ..Options::default()
        };
        let started = now();
        let bytes = ferro_testkit::tar_gz_dated(&[
            (Entry::file("tool/zero", ""), 0),
            // One day before 1970, as GNU tar writes it.
            (Entry::file("tool/negative", ""), 86_400_u64.wrapping_neg()),
            (Entry::file("tool/later", ""), started + 7_200),
        ]);
        let (dir, result) = unpack(&bytes, ArchiveFormat::TarGz, &sources);
        // What the archive says, the same whenever it is extracted.
        assert_eq!(result.unwrap().newest, Some(started + 7_200));
        let date = |name: &str| {
            let meta = fs::metadata(dir.path().join("out/tool").join(name)).unwrap();
            let since = meta.modified().unwrap().duration_since(UNIX_EPOCH);
            since.unwrap().as_secs()
        };
        assert_eq!(date("zero"), FIRST_DATE);
        assert_eq!(date("negative"), FIRST_DATE);
        assert!((started..=now()).contains(&date("later")));
        // A negative date is not the newest one, nor one after the year 9999.
        for odd in [86_400_u64.wrapping_neg(), LAST_DATE + 1] {
            let bytes = ferro_testkit::tar_gz_dated(&[
                (Entry::file("tool/odd", ""), odd),
                (Entry::file("tool/other", ""), 1_500_000_000),
            ]);
            let (_dir, result) = unpack(&bytes, ArchiveFormat::TarGz, &sources);
            assert_eq!(result.unwrap().newest, Some(1_500_000_000));
        }
    }

    #[test]
    fn a_hard_link_inside_the_archive_becomes_a_copy() {
        use tar::EntryType::{Link, Regular, Symlink};
        let options = Options {
            hard_links: true,
            strip_components: 1,
            ..Options::default()
        };
        let bytes = packed(&[
            (Regular, "tool-1/lib/LICENSE", "MIT"),
            (Link, "tool-1/doc/LICENSE", "tool-1/lib/LICENSE"),
            // A link to a link: a copy of the copy.
            (Link, "tool-1/LICENSE", "./tool-1/doc/LICENSE"),
        ]);
        let (dir, result) = unpack(&bytes, ArchiveFormat::TarGz, &options);
        assert_eq!(
            result.unwrap(),
            Summary {
                files: 3,
                bytes: 9,
                newest: Some(1_000_000)
            }
        );
        let root = dir.path().join("out");
        for name in ["doc/LICENSE", "LICENSE"] {
            let path = root.join(name);
            assert_eq!(fs::read_to_string(&path).unwrap(), "MIT");
            assert_eq!(mode(&path), 0o644, "as any file of a package");
        }
        // Copies: changing one leaves the others alone.
        fs::write(root.join("LICENSE"), "changed").unwrap();
        assert_eq!(fs::read_to_string(root.join("lib/LICENSE")).unwrap(), "MIT");

        // Asked for, or refused.
        let strict = Options {
            hard_links: false,
            ..options
        };
        let (_dir, result) = unpack(&bytes, ArchiveFormat::TarGz, &strict);
        assert!(matches!(result, Err(ArchiveError::UnsupportedEntry { .. })));

        // Out of the destination, not of this archive, not there yet, stripped away,
        // a symbolic link, or behind one.
        for entries in [
            &[(Link, "t/x", "/etc/passwd")][..],
            &[(Link, "t/x", "../outside")],
            &[(Link, "t/x", "t/../../outside")],
            &[(Link, "t/x", "t/none")],
            &[(Link, "t/x", "t/later"), (Regular, "t/later", "x")],
            &[(Regular, "t/a", "x"), (Link, "t/x", "a")],
            &[(Regular, "t/a", "x"), (Link, "t/x", "t")],
            &[
                (Regular, "t/a", "x"),
                (Symlink, "t/l", "a"),
                (Link, "t/x", "t/l"),
            ],
            &[
                (Regular, "t/a", "x"),
                (Symlink, "t/a", "b"),
                (Link, "t/x", "t/a"),
            ],
            &[
                (Regular, "t/d/a", "x"),
                (Symlink, "t/e", "d"),
                (Link, "t/x", "t/e/a"),
            ],
            &[
                (Regular, "t/d/a", "x"),
                (Symlink, "t/e", "d"),
                (Link, "t/e/x", "t/d/a"),
            ],
        ] {
            let (dir, result) = unpack(&packed(entries), ArchiveFormat::TarGz, &options);
            assert!(result.is_err(), "{entries:?}");
            assert!(fs::symlink_metadata(dir.path().join("out/x")).is_err());
        }

        // Copies count: a small archive cannot unpack to a large one.
        let mut bomb = vec![(Regular, "t/a", "0123456789")];
        let names: Vec<String> = (0..20).map(|n| format!("t/{n}")).collect();
        bomb.extend(names.iter().map(|name| (Link, name.as_str(), "t/a")));
        let small = Options {
            limits: Limits {
                max_entries: 100,
                max_bytes: 100,
            },
            ..options
        };
        let (_dir, result) = unpack(&packed(&bomb), ArchiveFormat::TarGz, &small);
        assert!(
            matches!(result, Err(ArchiveError::TooLarge(100))),
            "{result:?}"
        );
    }

    #[test]
    fn dangerous_permissions_are_dropped() {
        let entries = [
            Entry::File {
                path: "setuid".into(),
                data: b"x".to_vec(),
                mode: 0o4777,
            },
            Entry::File {
                path: "writable".into(),
                data: b"x".to_vec(),
                mode: 0o666,
            },
        ];
        let (dir, result) = unpack(&tar_gz(&entries), ArchiveFormat::TarGz, &Options::default());
        result.unwrap();
        assert_eq!(mode(&dir.path().join("out/setuid")), 0o755);
        assert_eq!(mode(&dir.path().join("out/writable")), 0o644);

        let secret = Entry::File {
            path: "secret".into(),
            data: b"x".to_vec(),
            mode: 0o600,
        };
        let options = Options {
            prefix: Some(InPrefix { levels: 1 }),
            ..Options::default()
        };
        let entries = [&entries[..], &[secret]].concat();
        let (dir, result) = unpack(&tar_gz(&entries), ArchiveFormat::TarGz, &options);
        result.unwrap();
        let modes = ["setuid", "writable", "secret"].map(|f| mode(&dir.path().join("out").join(f)));
        assert_eq!(modes, [0o755, 0o644, 0o600]);
    }

    #[test]
    fn archives_that_are_too_big_are_refused() {
        let entries = [
            Entry::file("a", &"x".repeat(600)),
            Entry::file("b", &"y".repeat(600)),
        ];
        let small = Options {
            limits: Limits {
                max_entries: 10,
                max_bytes: 1000,
            },
            ..Options::default()
        };
        for (bytes, format) in [
            (tar_gz(&entries), ArchiveFormat::TarGz),
            (zip(&entries), ArchiveFormat::Zip),
        ] {
            let (_dir, result) = unpack(&bytes, format, &small);
            assert!(
                matches!(result, Err(ArchiveError::TooLarge(1000))),
                "{format:?}: {result:?}"
            );
        }
        let few = Options {
            limits: Limits {
                max_entries: 1,
                max_bytes: 10_000,
            },
            ..Options::default()
        };
        let (_dir, result) = unpack(&tar_gz(&entries), ArchiveFormat::TarGz, &few);
        assert!(
            matches!(result, Err(ArchiveError::TooManyEntries(1))),
            "{result:?}"
        );
    }

    #[test]
    fn damaged_archives_are_reported() {
        for format in [
            ArchiveFormat::TarGz,
            ArchiveFormat::TarXz,
            ArchiveFormat::Zip,
        ] {
            let (_dir, result) = unpack(b"this is not an archive", format, &Options::default());
            assert!(
                matches!(result, Err(ArchiveError::Corrupt { .. })),
                "{format:?}: {result:?}"
            );
        }
        let (_dir, result) = unpack(b"x", ArchiveFormat::Binary, &Options::default());
        assert!(matches!(result, Err(ArchiveError::NotAnArchive)));
    }

    /// What a disk that clones would do, on any disk.
    fn copy(mut twin: &File, path: &Path) -> io::Result<Option<File>> {
        fs::write(path, "")?;
        let mut file = File::options().read(true).write(true).open(path)?;
        io::copy(&mut twin, &mut file)?;
        io::Seek::rewind(&mut file)?;
        Ok(Some(file))
    }

    /// Whatever the other copy holds, what is extracted is what the archive has.
    #[test]
    fn files_already_there_are_cloned_and_the_others_written() {
        let large = "0123456789".repeat(20_000);
        let entries = [
            Entry::Dir("tool/".into()),
            Entry::bin("tool/bin/same", &large),
            Entry::bin("tool/bin/rights", "#!/bin/sh"),
            Entry::file("tool/changed", &large),
            Entry::file("tool/longer", "text"),
            Entry::file("tool/gone", "text"),
            Entry::file("tool/empty", ""),
            Entry::symlink("tool/link", "changed"),
        ];
        let options = Options {
            strip_components: 1,
            ..Options::default()
        };
        for (bytes, format) in [
            (tar_gz(&entries), ArchiveFormat::TarGz),
            (tar_xz(&entries), ArchiveFormat::TarXz),
            (zip(&entries), ArchiveFormat::Zip),
        ] {
            let (dir, result) = unpack(&bytes, format, &options);
            let written = result.unwrap();
            let (old, new) = (dir.path().join("out"), dir.path().join("new"));
            // Read-only, and with more rights than an archive gives.
            let rights = fs::Permissions::from_mode(0o6555);
            fs::set_permissions(old.join("bin/rights"), rights).unwrap();
            let mut changed = large.clone().into_bytes();
            changed[150_000] = b'x';
            fs::write(old.join("changed"), changed).unwrap();
            fs::write(old.join("longer"), "longer text").unwrap();
            fs::remove_file(old.join("gone")).unwrap();

            let mut twins = Twins::new(vec![old.clone()]).cloning(copy);
            let archive = dir.path().join("archive");
            let summary = extract_beside(&archive, format, &new, &options, &mut twins).unwrap();
            assert_eq!(summary, written, "{format:?}");
            assert_eq!((twins.files, twins.bytes), (2, 200_009), "{format:?}");
            for (name, content, rights) in [
                ("bin/same", &*large, 0o755),
                ("bin/rights", "#!/bin/sh", 0o755),
                ("changed", &large, 0o644),
                ("longer", "text", 0o644),
                ("gone", "text", 0o644),
                ("empty", "", 0o644),
            ] {
                assert_eq!(fs::read_to_string(new.join(name)).unwrap(), content);
                assert_eq!(mode(&new.join(name)), rights, "{name}");
            }
            assert_eq!(
                fs::read_link(new.join("link")).unwrap(),
                Path::new("changed")
            );
        }
    }

    /// The limits are those of what the archive holds, cloned or not.
    #[test]
    fn a_clone_counts_in_the_limits() {
        let entries = [Entry::file("a", "0123456789")];
        let options = Options {
            limits: Limits {
                max_entries: 10,
                max_bytes: 9,
            },
            ..Options::default()
        };
        let bytes = tar_gz(&entries);
        let (dir, result) = unpack(&bytes, ArchiveFormat::TarGz, &Options::default());
        result.unwrap();
        let mut twins = Twins::new(vec![dir.path().join("out")]).cloning(copy);
        let archive = dir.path().join("archive");
        let new = dir.path().join("new");
        let format = ArchiveFormat::TarGz;
        let result = extract_beside(&archive, format, &new, &options, &mut twins);
        assert!(matches!(result, Err(ArchiveError::TooLarge(9))));
    }

    #[test]
    fn a_small_archive_is_read_in_memory() {
        let archive = tar_gz(&[
            Entry::file("catalog.toml", "one"),
            Entry::file("formulas/tool/tool.toml", "two"),
        ]);
        let limits = |max_entries, max_bytes| Limits {
            max_entries,
            max_bytes,
        };
        let files = read_tar_gz(&archive, limits(2, 6)).unwrap();
        assert_eq!(files[0], ("catalog.toml".to_owned(), b"one".to_vec()));
        assert_eq!(files[1].0, "formulas/tool/tool.toml");
        assert!(matches!(
            read_tar_gz(&archive, limits(1, 6)),
            Err(ArchiveError::TooManyEntries(1))
        ));
        assert!(matches!(
            read_tar_gz(&archive, limits(2, 5)),
            Err(ArchiveError::TooLarge(5))
        ));
        assert!(read_tar_gz(b"not an archive", Limits::default()).is_err());
        assert!(read_tar_gz(&archive[..archive.len() / 2], Limits::default()).is_err());
        let link = tar_gz(&[Entry::symlink("formulas", "/etc")]);
        assert!(matches!(
            read_tar_gz(&link, Limits::default()),
            Err(ArchiveError::UnsupportedEntry { .. })
        ));
    }
}
