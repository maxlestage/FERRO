//! Opening what was downloaded, whatever it is: an archive, an image of a disk, a file
//! alone, one in another. Told by its content, never by its name.

use std::fs;
use std::io::{self, Read, Seek, SeekFrom};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::PermissionsExt;
use std::path::{Component, Path, PathBuf};
use std::time::Duration;

use ferro_archive::{Compression, InPrefix, Limits, Listed};

use super::artifact::matching;
use super::run::{Call, find, system_path};
use super::{Context, Order, record, uninstall};
use crate::BrewError;
use crate::fs::{copy_all, failed, is_link, is_real_dir, normalize, present, remove_any};

/// Some applications (games, sound libraries) are very large; the digest of what was
/// downloaded was checked, when there is one.
const LIMITS: Limits = Limits {
    max_entries: 1_000_000,
    max_bytes: 100 * 1024 * 1024 * 1024,
};

/// How many archives there may be one in the other.
const DEPTH: u32 = 5;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Format {
    /// An image of a disk, for macOS.
    Dmg,
    Tar(Packing),
    /// One file, compressed.
    Single(Packing),
    Zip,
    /// Opened by a program that not every machine has.
    Other(Tool),
    /// Not an archive, or one to use as it is (`.pkg`, `.jar`).
    Plain,
    /// The copy of a repository.
    Directory,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Packing {
    None,
    Known(Compression),
    Other(Tool),
}

/// A program that opens an archive, and the formula that has it.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
struct Tool {
    formula: &'static str,
    program: &'static str,
    /// For the user: `a RAR archive`.
    what: &'static str,
}

const fn tool(formula: &'static str, program: &'static str, what: &'static str) -> Tool {
    Tool {
        formula,
        program,
        what,
    }
}

const BZIP2: Tool = tool("bzip2", "bzip2", "a file compressed with bzip2");
const ZSTD: Tool = tool("zstd", "zstd", "a file compressed with Zstandard");
const LZIP: Tool = tool("lzip", "lzip", "a file compressed with lzip");
const LZMA: Tool = tool("xz", "unlzma", "a file compressed with LZMA");
const SEVEN: Tool = tool("p7zip", "7zr", "a 7-Zip archive");
const RAR: Tool = tool("libarchive", "bsdtar", "a RAR archive");
const CAB: Tool = tool("cabextract", "cabextract", "a cabinet of Windows");
const UNAR: Tool = tool("unar", "unar", "an archive that opens itself");
const LHA: Tool = tool("lha", "lha", "an LHA archive");

/// The first bytes, as many as there are.
fn head(mut content: impl Read, length: u64) -> io::Result<Vec<u8>> {
    let mut bytes = Vec::new();
    content.by_ref().take(length).read_to_end(&mut bytes)?;
    Ok(bytes)
}

fn is_tar(head: &[u8]) -> bool {
    head.get(257..262) == Some(b"ustar")
}

/// The end of every image of a disk.
fn is_dmg(file: &mut fs::File) -> io::Result<bool> {
    if file.metadata()?.len() < 512 {
        return Ok(false);
    }
    file.seek(SeekFrom::End(-512))?;
    let trailer = head(&mut *file, 4)?;
    file.rewind()?;
    Ok(trailer == b"koly")
}

fn format(path: &Path) -> io::Result<Format> {
    if path.is_dir() {
        return Ok(Format::Directory);
    }
    let mut file = fs::File::open(path)?;
    // Before the rest: its first bytes are often those of a compressed file.
    if is_dmg(&mut file)? {
        return Ok(Format::Dmg);
    }
    let bytes = head(&mut file, 512)?;
    let compressed = |compression| -> Format {
        let inside = ferro_archive::decompress(path, compression)
            .ok()
            .and_then(|content| head(content, 512).ok());
        match inside.is_some_and(|bytes| is_tar(&bytes)) {
            true => Format::Tar(Packing::Known(compression)),
            false => Format::Single(Packing::Known(compression)),
        }
    };
    // Whether there is a `tar` in it is seen once it is decompressed.
    let other = |tool| Ok(Format::Single(Packing::Other(tool)));
    Ok(match bytes.as_slice() {
        b if is_tar(b) => Format::Tar(Packing::None),
        [0x1f, 0x8b, ..] => compressed(Compression::Gzip),
        [0xfd, b'7', b'z', b'X', b'Z', 0, ..] => compressed(Compression::Xz),
        [b'B', b'Z', b'h', b'1'..=b'9', ..] => return other(BZIP2),
        [0x28, 0xb5, 0x2f, 0xfd, ..] => return other(ZSTD),
        [b'L', b'Z', b'I', b'P', ..] => return other(LZIP),
        [b']', 0, 0, 0x80, 0, ..] => return other(LZMA),
        [b'P', b'K', 3, 4, ..] | [b'P', b'K', 5, 6, ..] => {
            // A document or a Java program: as it is.
            let first = bytes.get(30..).unwrap_or_default();
            let document = [&b"[Content_Types].xml"[..], b"_rels/.rels"];
            let java = || {
                let entries = ferro_archive::list_zip(path).unwrap_or_default();
                let manifest = Path::new("META-INF/MANIFEST.MF");
                entries.iter().any(|entry| entry.path == manifest)
            };
            match document.iter().any(|name| first.starts_with(name)) || java() {
                true => Format::Plain,
                false => Format::Zip,
            }
        }
        [b'7', b'z', 0xbc, 0xaf, 0x27, 0x1c, ..] => Format::Other(SEVEN),
        [b'R', b'a', b'r', b'!', ..] => Format::Other(RAR),
        [b'M', b'S', b'C', b'F', ..] => Format::Other(CAB),
        // A program of Windows is of no use here but for what is in it (old fonts).
        [b'M', b'Z', ..] if opens_itself(path)? => Format::Other(UNAR),
        [b'S', b't', b'u', b'f', b'f', b'I', b't', ..] => Format::Other(UNAR),
        [_, _, b'-', b'l', b'h' | b'z', _, b'-', ..] => Format::Other(LHA),
        _ => Format::Plain,
    })
}

/// Whether a program of Windows has an archive after its own code.
fn opens_itself(path: &Path) -> io::Result<bool> {
    let bytes = head(fs::File::open(path)?, 2 * 1024 * 1024)?;
    let marks = [&b"MSCF\0\0\0\0"[..], b"Rar!\x1a\x07", b"7z\xbc\xaf\x27\x1c"];
    Ok(marks
        .iter()
        .any(|mark| bytes.windows(mark.len()).any(|window| window == *mark)))
}

/// The format of the outer archive, which the catalog may impose.
fn told(path: &Path, kind: Option<&str>) -> Result<Format, BrewError> {
    match kind {
        Some("naked") => Ok(Format::Plain),
        Some("dmg") => Ok(Format::Dmg),
        Some("zip") => Ok(Format::Zip),
        _ => format(path).map_err(failed("read", path)),
    }
}

/// The formula that has the program needed to open `archive`, when the machine has
/// none; to install first.
pub fn needs(context: &Context<'_>, archive: &Path, kind: Option<&str>) -> Option<&'static str> {
    let tool = opener(archive, kind)?;
    program(context, tool).is_none().then_some(tool.formula)
}

/// The same for any machine, which may have none.
pub fn may_need(archive: &Path, kind: Option<&str>) -> Option<&'static str> {
    opener(archive, kind).map(|tool| tool.formula)
}

fn opener(archive: &Path, kind: Option<&str>) -> Option<Tool> {
    match told(archive, kind).ok()? {
        Format::Other(tool)
        | Format::Tar(Packing::Other(tool))
        | Format::Single(Packing::Other(tool)) => Some(tool),
        _ => None,
    }
}

fn program(context: &Context<'_>, tool: Tool) -> Option<PathBuf> {
    let own = context.prefix.opt(tool.formula).join("bin");
    find(tool.program, std::iter::once(own).chain(system_path()))
}

/// The work of opening one download.
struct Opener<'a> {
    context: &'a Context<'a>,
    token: &'a str,
    /// A directory for what is not kept.
    scratch: &'a Path,
    next: u32,
    notes: Vec<String>,
}

/// Opens `archive` in the new directory `to`, as Homebrew would: also the archive that
/// is in it, and the names it changes. Returns what the user should know.
pub(super) fn open(
    context: &Context<'_>,
    order: &Order<'_>,
    archive: &Path,
    to: &Path,
    scratch: &Path,
) -> Result<Vec<String>, BrewError> {
    let mut opener = Opener {
        context,
        token: order.token,
        scratch,
        next: 0,
        notes: Vec::new(),
    };
    let format = told(archive, order.container_type)?;
    let name = safe_name(order.file_name)
        .ok_or_else(|| opener.refused(format!("`{}` is not a name", order.file_name)))?;
    match order.container_nested {
        None => opener.open(archive, format, name, to, DEPTH)?,
        Some(nested) => {
            let outer = opener.directory()?;
            opener.extract(archive, format, name, &outer)?;
            let inner = inside(&outer, nested)
                .filter(|path| path.exists())
                .ok_or_else(|| {
                    opener.refused(format!("`{nested}` is not in what was downloaded"))
                })?;
            let name = inner
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or("content");
            let format = told(&inner, None)?;
            opener.open(&inner, format, name, to, DEPTH)?;
        }
    }
    for (from, new) in order.rename {
        opener.rename(to, from, new)?;
    }
    Ok(opener.notes)
}

/// Opens `archive`, what the authors of the package `name` publish, in the new directory `to`:
/// without any program of this machine. `whole`: as it is, whatever it is.
pub(crate) fn unpack(
    name: &str,
    archive: &Path,
    (file, whole): (&str, bool),
    to: &Path,
) -> Result<(), BrewError> {
    let refused = |problem: String| BrewError::Bottle {
        name: name.to_owned(),
        problem,
    };
    let broken = |error: ferro_archive::ArchiveError| refused(error.to_string());
    let file = safe_name(file).ok_or_else(|| refused(format!("`{file}` is not a name")))?;
    fs::create_dir_all(to).map_err(failed("create", to))?;
    let format = match whole {
        true => Format::Plain,
        false => format(archive).map_err(failed("read", archive))?,
    };
    let options = ferro_archive::Options {
        strip_components: 0,
        limits: LIMITS,
        hard_links: true,
        prefix: None,
        dates: false,
    };
    match format {
        Format::Plain | Format::Directory => {
            let target = to.join(file);
            fs::copy(archive, &target).map_err(failed("write", &target))?;
        }
        Format::Zip => {
            ferro_archive::extract(archive, ferro_model::ArchiveFormat::Zip, to, &options)
                .map_err(broken)?;
        }
        Format::Tar(Packing::None) => {
            let content = fs::File::open(archive).map_err(failed("open", archive))?;
            ferro_archive::extract_tar(content, to, &options).map_err(broken)?;
        }
        Format::Tar(Packing::Known(kind)) => {
            let content = ferro_archive::decompress(archive, kind).map_err(broken)?;
            ferro_archive::extract_tar(content, to, &options).map_err(broken)?;
        }
        Format::Single(Packing::Known(kind)) => single(archive, kind, file, to)?,
        Format::Dmg => return Err(refused("it is an image of a disk".to_owned())),
        Format::Tar(Packing::Other(tool))
        | Format::Single(Packing::Other(tool))
        | Format::Other(tool) => {
            let what = tool.what;
            let why = format!("it is {what}, which FERRO does not open for a package");
            return Err(refused(why));
        }
        Format::Single(Packing::None) => {}
    }
    Ok(())
}

/// The name a compressed file had before.
fn uncompressed(name: &str) -> String {
    match name.rsplit_once('.') {
        Some((stem, "gz" | "xz" | "bz2" | "zst" | "lz" | "lzma")) if !stem.is_empty() => {
            stem.to_owned()
        }
        Some((stem, "tgz" | "txz" | "tbz" | "tbz2")) if !stem.is_empty() => {
            format!("{stem}.tar")
        }
        _ => name.to_owned(),
    }
}

/// One file, under the name it had before it was compressed.
fn single(archive: &Path, kind: Compression, name: &str, to: &Path) -> Result<(), BrewError> {
    let stored = match kind {
        Compression::Gzip => stored_name(archive),
        Compression::Xz => None,
    };
    let target = to.join(stored.unwrap_or_else(|| uncompressed(name)));
    let write = || -> io::Result<u64> {
        let content = ferro_archive::decompress(archive, kind).map_err(io::Error::other)?;
        let mut file = fs::File::create(&target)?;
        io::copy(&mut content.take(LIMITS.max_bytes), &mut file)
    };
    write().map_err(failed("write", &target))?;
    Ok(())
}

/// The name of a file alone.
fn safe_name(name: &str) -> Option<&str> {
    let name = name.rsplit('/').next()?;
    (!matches!(name, "" | "." | "..") && !name.contains('\0')).then_some(name)
}

/// `path` in `root`, when it is really there and not elsewhere through a link.
fn inside(root: &Path, path: &str) -> Option<PathBuf> {
    let full = normalize(&root.join(path));
    if full == root || !full.starts_with(root) {
        return None;
    }
    // The parent of what may not be there.
    let real = full.parent()?.canonicalize().ok()?;
    let whole = real.starts_with(root.canonicalize().ok()?);
    whole.then_some(full)
}

impl Opener<'_> {
    fn refused(&self, reason: String) -> BrewError {
        BrewError::Unavailable {
            name: self.token.to_owned(),
            reason,
        }
    }

    /// A new directory for what is not kept.
    fn directory(&mut self) -> Result<PathBuf, BrewError> {
        self.next += 1;
        let path = self.scratch.join(format!("part-{}", self.next));
        fs::create_dir_all(&path).map_err(failed("create", &path))?;
        Ok(path)
    }

    /// Opens an archive, then the one that is alone in it.
    fn open(
        &mut self,
        archive: &Path,
        format: Format,
        name: &str,
        to: &Path,
        depth: u32,
    ) -> Result<(), BrewError> {
        self.extract(archive, format, name, to)?;
        if format == Format::Plain || format == Format::Directory {
            return Ok(());
        }
        let mut entries = fs::read_dir(to).map_err(failed("read", to))?.flatten();
        let (Some(only), None) = (entries.next(), entries.next()) else {
            return Ok(());
        };
        if !only.file_type().is_ok_and(|t| t.is_file()) {
            return Ok(());
        }
        let path = only.path();
        let format = told(&path, None)?;
        if format == Format::Plain {
            return Ok(());
        }
        if depth == 0 {
            return Err(self.refused("it has too many archives one in the other".to_owned()));
        }
        let aside = self.directory()?.join(only.file_name());
        fs::rename(&path, &aside).map_err(failed("move", &path))?;
        let name = only.file_name().to_string_lossy().into_owned();
        self.open(&aside, format, &name, to, depth - 1)
    }

    fn extract(
        &mut self,
        archive: &Path,
        format: Format,
        name: &str,
        to: &Path,
    ) -> Result<(), BrewError> {
        fs::create_dir_all(to).map_err(failed("create", to))?;
        let broken = |error: ferro_archive::ArchiveError| BrewError::Bottle {
            name: self.token.to_owned(),
            problem: error.to_string(),
        };
        let options = ferro_archive::Options {
            strip_components: 0,
            limits: LIMITS,
            // Hard links and absolute ones, which applications have; not one that
            // climbs out.
            hard_links: true,
            prefix: Some(InPrefix { levels: 0 }),
            dates: false,
        };
        match format {
            Format::Plain => {
                let target = to.join(name);
                fs::copy(archive, &target).map_err(failed("write", &target))?;
            }
            Format::Directory => {
                for entry in fs::read_dir(archive).map_err(failed("read", archive))? {
                    let entry = entry.map_err(failed("read", archive))?;
                    if entry.file_name() != ".git" {
                        let target = to.join(entry.file_name());
                        copy_all(&entry.path(), &target).map_err(failed("write", &target))?;
                    }
                }
            }
            Format::Zip => {
                let entries = ferro_archive::list_zip(archive).map_err(broken)?;
                if self.context.linux || !has_bundles(&entries) {
                    ferro_archive::extract(archive, ferro_model::ArchiveFormat::Zip, to, &options)
                        .map_err(broken)?;
                } else {
                    self.straight(&entries)?;
                    // It puts back the attributes of the files, which the others leave
                    // in files of their own.
                    let ditto = Call::new("/usr/bin/ditto").args(["-x", "-k"]);
                    if self.context.must(&ditto.args([archive, to])).is_err() {
                        self.empty(to)?;
                        let unzip = Call::new("/usr/bin/unzip").args(["-qq", "-o"]);
                        let unzip = unzip.args([archive, "-d".as_ref(), to]);
                        self.context.must(&unzip)?;
                        let _ = remove_any(&to.join("__MACOSX"));
                    }
                }
            }
            Format::Tar(packing) => {
                let content = || -> Result<Box<dyn Read>, BrewError> {
                    Ok(match packing {
                        Packing::Known(kind) => {
                            ferro_archive::decompress(archive, kind).map_err(broken)?
                        }
                        _ => Box::new(fs::File::open(archive).map_err(failed("open", archive))?),
                    })
                };
                let bundles = !self.context.linux && {
                    let entries = ferro_archive::list_tar(content()?).map_err(broken)?;
                    has_bundles(&entries) && {
                        self.straight(&entries)?;
                        true
                    }
                };
                if bundles {
                    let tar = Call::new("/usr/bin/tar").args(["--no-same-owner", "-x", "-f"]);
                    self.context.must(&tar.args([archive, "-C".as_ref(), to]))?;
                } else {
                    ferro_archive::extract_tar(content()?, to, &options).map_err(broken)?;
                }
            }
            Format::Single(packing) => self.decompress(archive, packing, name, to)?,
            Format::Other(tool) => {
                let to_text = to.display();
                let args: Vec<std::ffi::OsString> = match tool.program {
                    "7zr" => ["x", "-y", "-bd", "-bso0", "-spd"]
                        .map(Into::into)
                        .into_iter()
                        .chain([archive.into(), format!("-o{to_text}").into()])
                        .collect(),
                    "bsdtar" => vec![
                        "-x".into(),
                        "-f".into(),
                        archive.into(),
                        "-C".into(),
                        to.into(),
                    ],
                    "cabextract" => vec![
                        "-q".into(),
                        "-d".into(),
                        to.into(),
                        "--".into(),
                        archive.into(),
                    ],
                    "lha" => vec![format!("xq2w={to_text}").into(), archive.into()],
                    _ => [
                        "-force-overwrite",
                        "-quiet",
                        "-no-directory",
                        "-output-directory",
                    ]
                    .map(Into::into)
                    .into_iter()
                    .chain([to.into(), "--".into(), archive.into()])
                    .collect(),
                };
                let program = self.program(tool)?;
                self.context.must(&Call::new(program).args(args))?;
            }
            Format::Dmg => self.image(archive, to)?,
        }
        self.clean(to, to, format == Format::Dmg)
    }

    fn program(&self, tool: Tool) -> Result<PathBuf, BrewError> {
        program(self.context, tool).ok_or_else(|| {
            self.refused(format!(
                "it is {}, which the formula `{}` opens: install it first",
                tool.what, tool.formula
            ))
        })
    }

    fn empty(&self, directory: &Path) -> Result<(), BrewError> {
        remove_any(directory)
            .and_then(|()| fs::create_dir(directory))
            .map_err(failed("create", directory))
    }

    /// One file, under the name it had before it was compressed.
    fn decompress(
        &mut self,
        archive: &Path,
        packing: Packing,
        name: &str,
        to: &Path,
    ) -> Result<(), BrewError> {
        match packing {
            Packing::Known(kind) => single(archive, kind, name, to)?,
            Packing::Other(tool) => {
                // They want the extension they know.
                let extension = match tool.program {
                    "bzip2" => "bz2",
                    "zstd" => "zst",
                    "lzip" => "lz",
                    _ => "lzma",
                };
                let copy = to.join(format!("{}.{extension}", uncompressed(name)));
                fs::copy(archive, &copy).map_err(failed("write", &copy))?;
                let program = self.program(tool)?;
                let call = Call::new(program).args(if tool == ZSTD {
                    &["-d", "-q", "--rm", "--"][..]
                } else if tool == LZMA {
                    &["-q", "--"][..]
                } else {
                    &["-d", "-q", "--"][..]
                });
                self.context.must(&call.args([&copy]))?;
            }
            Packing::None => {}
        }
        Ok(())
    }

    /// Checks what a program that does not check will extract.
    fn straight(&self, entries: &[Listed]) -> Result<(), BrewError> {
        // Two names that differ by their capitals are the same on most Macs.
        let folded = |path: &Path| PathBuf::from(path.to_string_lossy().to_lowercase());
        let links: std::collections::HashSet<PathBuf> = entries
            .iter()
            .filter(|entry| entry.link)
            .map(|entry| folded(&entry.path))
            .collect();
        for entry in entries {
            let safe = entry
                .path
                .components()
                .all(|part| matches!(part, Component::Normal(_) | Component::CurDir));
            let through = |path: PathBuf| path.ancestors().skip(1).any(|dir| links.contains(dir));
            if !safe || through(folded(&entry.path)) {
                return Err(BrewError::Bottle {
                    name: self.token.to_owned(),
                    problem: format!("`{}` would be written out of it", entry.path.display()),
                });
            }
        }
        Ok(())
    }

    /// Refuses the links that leave `root` for the user's own files, and makes sure
    /// that what is there can be moved and removed.
    fn clean(&self, root: &Path, directory: &Path, image: bool) -> Result<(), BrewError> {
        for entry in fs::read_dir(directory).map_err(failed("read", directory))? {
            let path = entry.map_err(failed("read", directory))?.path();
            let meta = path.symlink_metadata().map_err(failed("read", &path))?;
            if meta.is_symlink() {
                let target = fs::read_link(&path).map_err(failed("read", &path))?;
                let full = normalize(&path.parent().unwrap_or(root).join(&target));
                if image && uninstall::system_directory(&full) {
                    // The one to drag the application on.
                    fs::remove_file(&path).map_err(failed("remove", &path))?;
                    continue;
                }
                let own = [self.context.home, self.context.prefix.root()];
                // Where it really leads, through other links.
                let through = || {
                    let real = |path: &Path| path.canonicalize().ok();
                    let (Some(end), Some(root)) = (real(&path), real(root)) else {
                        return false;
                    };
                    !end.starts_with(root)
                        && own
                            .iter()
                            .any(|dir| real(dir).is_some_and(|d| end.starts_with(d)))
                };
                let leaves = if target.is_absolute() {
                    (full.exists() && own.iter().any(|dir| full.starts_with(dir))) || through()
                } else {
                    !full.starts_with(root) || through()
                };
                if leaves {
                    return Err(BrewError::Bottle {
                        name: self.token.to_owned(),
                        problem: format!(
                            "its link `{}` leads out of it, to `{}`",
                            path.strip_prefix(root).unwrap_or(&path).display(),
                            target.display()
                        ),
                    });
                }
                continue;
            }
            let mode = meta.permissions().mode();
            let needed = if meta.is_dir() { 0o700 } else { 0o600 };
            if mode & needed != needed {
                fs::set_permissions(&path, fs::Permissions::from_mode(mode | needed))
                    .map_err(failed("change the permissions of", &path))?;
            }
            if meta.is_dir() {
                self.clean(root, &path, image)?;
            }
        }
        Ok(())
    }

    /// The files of an image of a disk.
    fn image(&mut self, archive: &Path, to: &Path) -> Result<(), BrewError> {
        if self.context.linux {
            return Err(self.refused("it is a disk image (`.dmg`), which only macOS opens".into()));
        }
        let mounts = self.directory()?;
        let attach = |file: &Path| {
            Call::new("/usr/bin/hdiutil")
                .args(["attach", "-plist", "-nobrowse", "-readonly", "-mountrandom"])
                .args([mounts.as_path(), file])
                // Leaves the text of a licence, and declines it.
                .input("qn\n")
        };
        let run = |call: &Call| self.context.runner.run(call);
        let started = |e: io::Error| self.refused(format!("`hdiutil` cannot be run: {e}"));
        let mut answer = run(&attach(archive)).map_err(started)?;
        if !answer.success && !answer.stdout.trim().is_empty() {
            // The copy of an image has no licence to show.
            let copy = mounts.with_extension("cdr");
            let convert = Call::new("/usr/bin/hdiutil")
                .args(["convert", "-quiet", "-format", "UDTO", "-o"])
                .args([copy.as_path(), archive]);
            self.context.must(&convert)?;
            answer = run(&attach(&copy)).map_err(started)?;
            self.notes.push(format!(
                "the disk image of {} has a licence agreement: using it is accepting the terms of its vendor",
                self.token
            ));
        }
        // Even after a failure, one of its volumes may be there.
        let volumes = uninstall::plist_strings(&answer.stdout, "mount-point");
        let copied = if !answer.success {
            Err(self.refused(format!(
                "its disk image cannot be opened: {}",
                answer.problem()
            )))
        } else if volumes.is_empty() {
            Err(self.refused("its disk image has no files".to_owned()))
        } else {
            volumes
                .iter()
                .try_for_each(|volume| self.volume(Path::new(volume), to))
        };
        for volume in &volumes {
            self.eject(volume);
        }
        copied
    }

    fn volume(&self, volume: &Path, to: &Path) -> Result<(), BrewError> {
        let entries = fs::read_dir(volume).map_err(failed("read", volume))?;
        for entry in entries {
            let entry = entry.map_err(failed("read", volume))?;
            let (path, name) = (entry.path(), entry.file_name());
            let noise = VOLUME_FILES
                .iter()
                .any(|file| name.as_bytes() == file.as_bytes());
            let shortcut = is_link(&path)
                && fs::read_link(&path).is_ok_and(|target| uninstall::system_directory(&target));
            if noise || shortcut {
                continue;
            }
            let target = to.join(&name);
            if is_link(&path) {
                let link = fs::read_link(&path).map_err(failed("read", &path))?;
                std::os::unix::fs::symlink(link, &target).map_err(failed("link", &target))?;
                continue;
            }
            self.context
                .must(&Call::new("/usr/bin/ditto").args([&path, &target]))?;
        }
        Ok(())
    }

    /// Lets a volume go; a program that looks at it (Spotlight) may hold it a moment.
    fn eject(&mut self, volume: &str) {
        let eject = Call::new("/usr/sbin/diskutil").args(["eject", volume]);
        let force = Call::new("/usr/sbin/diskutil").args(["unmount", "force", volume]);
        for call in [&eject, &eject, &force] {
            if self
                .context
                .runner
                .run(call)
                .is_ok_and(|answer| answer.success)
            {
                return;
            }
            self.context.runner.wait(Duration::from_secs(1));
        }
        self.notes
            .push(format!("the disk image at {volume} could not be ejected"));
    }

    /// Changes the name of something, to one that does not change with the version.
    fn rename(&self, root: &Path, from: &str, to: &str) -> Result<(), BrewError> {
        let directories = from.ends_with('/');
        let from = from.trim_end_matches('/');
        let found = if from.contains('*') {
            let mut found = matching(root, from);
            found.retain(|path| !directories || is_real_dir(path));
            found
        } else {
            vec![root.join(from)]
        };
        let Some(source) = found.into_iter().find(|path| present(path)) else {
            return Ok(());
        };
        let refused = || self.refused(format!("it moves `{from}` to `{to}`, out of it"));
        let relative = source.strip_prefix(root).ok().and_then(Path::to_str);
        inside(root, relative.unwrap_or_default()).ok_or_else(refused)?;
        let target = normalize(&root.join(to.trim_end_matches('/')));
        if target == source {
            return Ok(());
        }
        if target == root || !target.starts_with(root) {
            return Err(refused());
        }
        let parent = target.parent().unwrap_or(root);
        fs::create_dir_all(parent).map_err(failed("create", parent))?;
        inside(root, to.trim_end_matches('/')).ok_or_else(refused)?;
        fs::rename(&source, &target).map_err(failed("move", &source))
    }
}

/// What a volume has for itself, not for the user.
const VOLUME_FILES: [&str; 15] = [
    ".background",
    ".com.apple.timemachine.donotpresent",
    ".com.apple.timemachine.supported",
    ".DocumentRevisions-V100",
    ".DS_Store",
    ".fseventsd",
    ".MobileBackups",
    ".Spotlight-V100",
    ".TemporaryItems",
    ".Trashes",
    ".VolumeIcon.icns",
    ".HFS+ Private Directory Data\r",
    ".HFS+ Private Data\r",
    "Desktop DB",
    "Desktop DF",
];

/// Whether an archive was made by macOS, with attributes to put back.
fn has_bundles(entries: &[Listed]) -> bool {
    const BUNDLES: [&str; 12] = [
        "app",
        "bundle",
        "component",
        "framework",
        "kext",
        "plugin",
        "prefPane",
        "qlgenerator",
        "saver",
        "service",
        "vst",
        "vst3",
    ];
    entries.iter().any(|entry| {
        entry.path.components().any(|part| {
            let part = Path::new(part.as_os_str());
            part == Path::new("__MACOSX")
                || part
                    .extension()
                    .is_some_and(|e| BUNDLES.iter().any(|b| e == *b))
        })
    })
}

/// The name a file had when `gzip` compressed it.
fn stored_name(archive: &Path) -> Option<String> {
    let file = fs::File::open(archive).ok()?;
    let mut decoder = flate2::read::GzDecoder::new(file);
    let _ = decoder.read(&mut [0; 1]);
    let name = String::from_utf8(decoder.header()?.filename()?.to_vec()).ok()?;
    safe_name(&name).map(str::to_owned)
}

/// Says that files come from the Internet, on macOS, which then checks them before they
/// are used. As Homebrew does: with the mark of what was downloaded if it has one, and
/// so that an application runs from where it is.
pub(super) fn quarantine(
    context: &Context<'_>,
    archive: &Path,
    root: &Path,
    now: Duration,
) -> Result<(), BrewError> {
    if context.linux {
        return Ok(());
    }
    let read =
        Call::new("/usr/bin/xattr").args(["-p".as_ref(), QUARANTINE.as_ref(), archive.as_os_str()]);
    let known = context
        .runner
        .run(&read)
        .ok()
        .filter(|answer| answer.success);
    let known = known.and_then(|answer| {
        let (flags, rest) = answer.stdout.trim().split_once(';')?;
        let flags = u32::from_str_radix(flags, 16).ok()?;
        Some(format!("{:04x};{rest}", flags | 0x0100))
    });
    let mark = known.unwrap_or_else(|| format!("0181;{:x};FERRO;{}", now.as_secs(), identifier()));
    let mut files = Vec::new();
    gather(root, &mut files).map_err(failed("read", root))?;
    let call = Call::new("/usr/bin/xargs")
        .args(["-0", "--", "/usr/bin/xattr", "-w", QUARANTINE, &mark])
        .input(files);
    context.must(&call).map(drop)
}

pub(super) const QUARANTINE: &str = "com.apple.quarantine";

/// The mark of one directory put on another, which stays from a version to the next.
pub(super) fn copy_quarantine(context: &Context<'_>, from: &Path, to: &Path) {
    let read =
        Call::new("/usr/bin/xattr").args(["-p".as_ref(), QUARANTINE.as_ref(), from.as_os_str()]);
    if let Ok(answer) = context.runner.run(&read)
        && answer.success
    {
        let write = Call::new("/usr/bin/xattr").args(["-w", QUARANTINE, answer.stdout.trim()]);
        let _ = context.runner.run(&write.args([to]));
    }
}

/// Everything in a directory but the links, each path ended by a NUL.
pub(super) fn gather(path: &Path, out: &mut Vec<u8>) -> io::Result<()> {
    for entry in fs::read_dir(path)? {
        let path = entry?.path();
        let meta = path.symlink_metadata()?;
        if meta.is_symlink() {
            continue;
        }
        out.extend_from_slice(path.as_os_str().as_bytes());
        out.push(0);
        if meta.is_dir() {
            gather(&path, out)?;
        }
    }
    Ok(())
}

/// A random identifier, as `uuidgen` writes it.
fn identifier() -> String {
    use ring::rand::{SecureRandom, SystemRandom};
    let mut bytes = [0; 16];
    // Without chance it is only the same mark for several files.
    let _ = SystemRandom::new().fill(&mut bytes);
    bytes[6] = bytes[6] & 0x0f | 0x40;
    bytes[8] = bytes[8] & 0x3f | 0x80;
    let text: String = bytes.iter().map(|byte| format!("{byte:02X}")).collect();
    [
        &text[..8],
        &text[8..12],
        &text[12..16],
        &text[16..20],
        &text[20..],
    ]
    .join("-")
}

/// The one file that was downloaded, under the name the cask gives it: a server may
/// call it otherwise.
pub(super) fn only_file(staged: &Path, wanted: &str) -> Result<(), BrewError> {
    let target = staged.join(record::expand(wanted, staged));
    if wanted.contains('/') || present(&target) {
        return Ok(());
    }
    let mut entries = fs::read_dir(staged)
        .map_err(failed("read", staged))?
        .flatten();
    match (entries.next(), entries.next()) {
        (Some(only), None) if only.file_type().is_ok_and(|t| t.is_file()) => {
            fs::rename(only.path(), &target).map_err(failed("move", &target))
        }
        _ => Ok(()),
    }
}
