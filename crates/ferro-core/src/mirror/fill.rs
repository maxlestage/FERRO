//! Bringing a mirror to what was planned, and checking the one there is.

use std::collections::{BTreeMap, BTreeSet};
use std::fs::{self, File};
use std::io::{ErrorKind, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::mpsc;
use std::time::Duration;

use ferro_brew::Tag;
use ferro_cache::ArtifactCache;
use ferro_downloader::{Ask, DownloadError, Downloader, Mirror};
use ferro_installer::Progress;
use ferro_security::{Sha256Hex, hash_file, printable, verify_file};
use serde::Serialize;

use super::plan::{Binary, MirrorPlan, brew_catalog};
use super::{
    Counted, DOCUMENT, Document, FORMAT, FileThere, LOCK, LeftOut, Made, MirrorSystem, PARTIAL,
    Piece, document_in, files_in, io_error, refused, whole,
};
use crate::catalog::{ARCHIVE, Publisher};
use crate::{Error, Ferro, Published};

/// So many files in a row that no server gave: there is no network.
const GONE: usize = 5;
/// The largest signature that is read.
const SIGNATURE: usize = 4 * 1024 * 1024;

/// What was done of a mirror.
#[derive(Clone, PartialEq, Debug, Serialize)]
pub struct MirrorDone {
    pub directory: PathBuf,
    pub systems: Vec<MirrorSystem>,
    /// What was brought, from the cache of FERRO or from the network.
    pub brought: Counted,
    pub removed: Counted,
    /// What was planned and could not be had: the next time may do it.
    pub missed: Vec<LeftOut>,
    /// What there is to say that the plan did not.
    pub notes: Vec<String>,
}

/// What `ferro mirror verify` found.
#[derive(Clone, PartialEq, Debug, Default, Serialize)]
pub struct MirrorCheck {
    pub directory: PathBuf,
    /// Whether all it says it has is there, and is what it says.
    pub good: bool,
    /// The files that are what they must be.
    pub files: Counted,
    pub problems: Vec<String>,
    /// Files that nothing it says needs.
    pub unneeded: Counted,
    pub notes: Vec<String>,
}

/// What came of a file.
enum Came {
    /// It was there already.
    Kept(u64),
    Brought(u64),
    /// It is not there, and why.
    Missing(String),
}

enum Said {
    Bytes(usize, u64, Option<u64>),
    Ended(usize, Result<Came, Error>),
}

/// The files of a mirror that is being written.
struct Room<'a> {
    directory: &'a Path,
    downloader: &'a Downloader,
    cache: Option<ArtifactCache>,
}

impl Room<'_> {
    /// Where a file is while it is not whole.
    fn aside(&self, name: &str) -> PathBuf {
        self.directory.join(PARTIAL).join(name)
    }

    /// The file is there, whole and on the disk, once this returns.
    fn bring(&self, piece: &Piece, told: &mut dyn FnMut(u64, Option<u64>)) -> Result<Came, Error> {
        let digest = &piece.digest;
        let to = self.directory.join(Mirror::file(digest));
        if to.is_file() {
            if hash_file(&to).is_ok_and(|there| there == *digest) {
                return Ok(Came::Kept(size(&to)));
            }
            tracing::warn!(
                "the file of {} in the mirror is damaged: it is replaced",
                piece.of
            );
        }
        let aside = self.aside(digest.as_str());
        let cached = self.cache.as_ref().and_then(|cache| cache.lookup(digest));
        if let Some(cached) = cached {
            if let Err(error) = copy(&cached, &aside) {
                return missing_or(error, &aside);
            }
        } else if let Err(error) = self.download(piece, &aside, told) {
            return match error {
                DownloadError::Io { path, source } => missing_or(source, Path::new(&path)),
                DownloadError::Stopped => Err(DownloadError::Stopped.into()),
                error => Ok(Came::Missing(error.to_string())),
            };
        }
        // Read once more from the disk: another one may have written there too.
        if verify_file(&aside, digest).is_err() {
            let _ = fs::remove_file(&aside);
            return Ok(Came::Missing(
                "what its server gives is not, or is no longer, the file that is signed".to_owned(),
            ));
        }
        settle(&aside, &to)?;
        Ok(Came::Brought(size(&to)))
    }

    fn download(
        &self,
        piece: &Piece,
        to: &Path,
        told: &mut dyn FnMut(u64, Option<u64>),
    ) -> Result<(), DownloadError> {
        let headers: Vec<(&str, String)> = (piece.headers.iter())
            .map(|(name, value)| (name.as_str(), value.clone()))
            .collect();
        let ask = Ask {
            headers: &headers,
            resume: true,
            ..Ask::default()
        };
        self.downloader
            .ask_known(&piece.url, &piece.digest, &ask, to, told)
            .map(|_| ())
    }

    /// Puts a small file in place of the one there may be, on the disk.
    fn put(&self, name: &str, content: &[u8]) -> Result<(), Error> {
        let to = self.directory.join(name);
        if super::content(&to).is_ok_and(|there| there == content) {
            return Ok(());
        }
        let aside = self.aside(&name.replace('/', "-"));
        ferro_platform::write_flushed(&aside, content).map_err(io_error("write", &aside))?;
        settle(&aside, &to)
    }

    /// Writes to the disk the names made in these directories.
    fn flush(&self, names: &[&str]) -> Result<(), Error> {
        let mut directories = vec![self.directory.to_path_buf()];
        for name in names {
            let above = Path::new(name).ancestors().skip(1);
            directories.extend(above.map(|above| self.directory.join(above)));
        }
        ferro_platform::flush_alone(directories.iter().map(PathBuf::as_path))
            .map_err(io_error("write to the disk", self.directory))
    }
}

fn size(path: &Path) -> u64 {
    fs::metadata(path).map_or(0, |meta| meta.len())
}

/// A copy with nothing but what the file holds: disks for everyone have no permissions.
fn copy(from: &Path, to: &Path) -> std::io::Result<()> {
    let mut from = File::open(from)?;
    let mut to = File::create(to)?;
    let mut buffer = vec![0; 256 * 1024];
    loop {
        match std::io::Read::read(&mut from, &mut buffer) {
            Ok(0) => return Ok(()),
            Ok(read) => to.write_all(&buffer[..read])?,
            Err(error) if error.kind() == ErrorKind::Interrupted => {}
            Err(error) => return Err(error),
        }
    }
}

/// Gives a whole file its name, once it is on the disk.
fn settle(aside: &Path, to: &Path) -> Result<(), Error> {
    if let Some(above) = to.parent() {
        fs::create_dir_all(above).map_err(io_error("create", above))?;
    }
    let file = File::options().write(true).open(aside);
    file.and_then(|file| ferro_platform::flush_file(&file))
        .and_then(|()| fs::rename(aside, to))
        .map_err(io_error("write", to))
}

/// A disk may refuse one file, and take the others: 4 GB is the most FAT has room for.
fn missing_or(error: std::io::Error, path: &Path) -> Result<Came, Error> {
    if error.kind() == ErrorKind::FileTooLarge {
        let _ = fs::remove_file(path);
        return Ok(Came::Missing(
            "it is larger than what a file can be on the disk of the mirror".to_owned(),
        ));
    }
    Err(io_error("write", path)(error))
}

/// Held by the only FERRO that writes a mirror; `None` where the disk has no locks.
pub(super) fn alone(directory: &Path) -> Result<Option<File>, Error> {
    let path = directory.join(LOCK);
    let file = File::create(&path).map_err(io_error("write", &path))?;
    let mut locked = file.try_lock();
    // A program that is being started holds for a moment the files of the one that starts it.
    for _ in 0..20 {
        if !matches!(locked, Err(fs::TryLockError::WouldBlock)) {
            break;
        }
        std::thread::sleep(Duration::from_millis(50));
        locked = file.try_lock();
    }
    match locked {
        Ok(()) => Ok(Some(file)),
        Err(fs::TryLockError::WouldBlock) => Err(refused(format!(
            "another FERRO is writing {}: try again when it is done",
            directory.display()
        ))),
        Err(fs::TryLockError::Error(error)) => {
            tracing::warn!(
                "nothing keeps another FERRO from writing {} at the same time: {error}",
                directory.display()
            );
            Ok(None)
        }
    }
}

impl Ferro {
    /// Does what a plan says: files first, then the catalogs that name them. `prune`: the
    /// files that nothing needs any more go. Stopped at any moment, the mirror is what it
    /// was, with some files more, and the next time goes on from there.
    pub fn mirror_fill(
        &self,
        plan: MirrorPlan,
        prune: bool,
        progress: &mut dyn Progress,
    ) -> Result<MirrorDone, Error> {
        self.mirror_fill_by(plan, prune, progress, &Publisher::of_ferro())
    }

    pub(crate) fn mirror_fill_by(
        &self,
        plan: MirrorPlan,
        prune: bool,
        progress: &mut dyn Progress,
        publisher: &Publisher,
    ) -> Result<MirrorDone, Error> {
        let directory = plan.directory.as_path();
        fs::create_dir_all(directory).map_err(io_error("create", directory))?;
        let _alone = alone(directory)?;
        if document_in(directory)? != plan.before {
            return Err(refused(format!(
                "another FERRO changed {} meanwhile: run this again",
                directory.display()
            )));
        }
        let downloader = self.mirror_downloader(directory)?;
        let cache = self.config.cache.enabled;
        let room = Room {
            directory,
            downloader: &downloader,
            cache: cache.then(|| ArtifactCache::new(self.paths.cache())),
        };
        let partial = directory.join(PARTIAL);
        fs::create_dir_all(&partial).map_err(io_error("create", &partial))?;

        // First what is asked for: what was begun can be finished without being told again.
        let mut document = Document {
            format: FORMAT,
            asked: plan.asked.clone(),
            made: plan.before.as_ref().and_then(|before| before.made.clone()),
        };
        room.put(DOCUMENT, &written(&document)?)?;
        room.flush(&[])?;

        let mut done = MirrorDone {
            directory: directory.to_path_buf(),
            systems: plan.systems.clone(),
            brought: Counted::default(),
            removed: Counted::default(),
            missed: Vec::new(),
            notes: Vec::new(),
        };
        let mut missing: BTreeMap<String, String> = BTreeMap::new();
        let mut there: BTreeMap<String, u64> = BTreeMap::new();
        let came = self.mirror_bring(&room, &plan.pieces, progress)?;
        for (piece, came) in plan.pieces.iter().zip(came) {
            let digest = piece.digest.to_string();
            match came {
                Came::Kept(bytes) => drop(there.insert(digest, bytes)),
                Came::Brought(bytes) => {
                    done.brought.add(Some(bytes));
                    there.insert(digest, bytes);
                }
                Came::Missing(why) => {
                    missing.insert(digest, format!("{}: {why}", piece.of));
                }
            }
        }
        for piece in &plan.pieces {
            if there.contains_key(piece.digest.as_str())
                && let Err(why) = self.mirror_attest(&room, piece, &mut done.notes)?
            {
                missing.insert(piece.digest.to_string(), format!("{}: {why}", piece.of));
            }
        }
        for piece in &plan.pieces {
            let Some(cask) = &piece.cask else { continue };
            let file = directory.join(Mirror::file(&piece.digest));
            if let Some(tool) = ferro_brew::caskroom::may_need(&file, cask.as_deref()) {
                done.notes.push(format!(
                    "opening {} takes a program that not every system has: name homebrew/{tool} \
                     to have it in the mirror",
                    piece.of
                ));
            }
        }
        let mut catalogs = plan.catalogs.clone();
        for binary in &plan.binaries {
            if binary.there {
                continue;
            }
            match self.mirror_ferro(&room, binary, publisher) {
                Ok((files, bytes)) => {
                    catalogs.extend(files);
                    done.brought.add(Some(bytes));
                }
                Err(Error::SelfUpdate(why)) => {
                    let left = LeftOut {
                        name: format!("FERRO {}", binary.published.version),
                        why,
                    };
                    forget_ferro(&mut done.systems, binary, &left, plan.before.as_ref());
                    done.missed.push(left);
                }
                Err(error) => return Err(error),
            }
        }

        // Said to be there: what is, with all it needs.
        for system in &mut done.systems {
            let (mut whole, mut left) = (Vec::new(), Vec::new());
            for package in std::mem::take(&mut system.packages) {
                match package.files.iter().find_map(|file| missing.get(file)) {
                    None => whole.push(package),
                    Some(why) => left.push(LeftOut {
                        name: package.name,
                        why: why.clone(),
                    }),
                }
            }
            for left in &left {
                if !done.missed.contains(left) {
                    done.missed.push(left.clone());
                }
            }
            system.packages = whole;
            system.left_out.extend(left);
        }
        // On the disk, all of them, before anything gives them.
        ferro_platform::flush(
            &[&directory.join("sha256"), &directory.join("attestations")],
            &[directory],
        )
        .map_err(io_error("write to the disk", directory))?;
        // What announces FERRO comes back after what it announces.
        for (name, content) in &catalogs {
            if name.starts_with(super::FERRO)
                && name.ends_with(".tar.gz.json")
                && super::content(&directory.join(name)).is_ok_and(|there| there != *content)
            {
                let _ = fs::remove_file(directory.join(name));
                room.flush(&[name])?;
            }
        }
        for (name, content) in &catalogs {
            room.put(name, content)?;
        }
        let names: Vec<&str> = catalogs.iter().map(|(name, _)| name.as_str()).collect();
        room.flush(&names)?;

        let used: BTreeSet<&String> = (done.systems.iter())
            .flat_map(|system| &system.packages)
            .flat_map(|package| &package.files)
            .collect();
        let of = |digest: &str| plan.pieces.iter().find(|p| p.digest.as_str() == digest);
        let files = there.iter().filter(|(digest, _)| used.contains(digest));
        let files = files.map(|(digest, bytes)| {
            let of = of(digest).map(|piece| piece.of.clone()).unwrap_or_default();
            (digest.clone(), FileThere { bytes: *bytes, of })
        });
        document.made = Some(Made {
            on: crate::today(),
            by: crate::VERSION.to_owned(),
            official: plan.official.clone(),
            systems: said(&done.systems),
            files: files.collect(),
        });
        room.put(DOCUMENT, &written(&document)?)?;
        room.flush(&[])?;

        if prune && !done.missed.is_empty() {
            done.notes.push(
                "nothing was removed: what could not be had may only be there in an older version"
                    .to_owned(),
            );
        } else if prune {
            let kept: BTreeSet<&str> = plan.pieces.iter().map(|p| p.digest.as_str()).collect();
            done.removed = forget(directory, &kept);
        }
        if done.missed.is_empty() {
            let _ = fs::remove_dir_all(&partial);
        }
        done.notes.dedup();
        Ok(done)
    }

    /// Brings files, several at a time. What came of each, in their order.
    fn mirror_bring(
        &self,
        room: &Room<'_>,
        pieces: &[Piece],
        progress: &mut dyn Progress,
    ) -> Result<Vec<Came>, Error> {
        let count = pieces.len();
        let parallel = (self.config.download.parallel as usize).clamp(1, count.max(1));
        let missing = |piece: &&Piece| !room.directory.join(Mirror::file(&piece.digest)).exists();
        let to_bring = pieces.iter().filter(missing).count();
        if to_bring > 0 {
            progress.prefetching(to_bring, parallel);
        }
        let (next, silent) = (AtomicUsize::new(0), AtomicUsize::new(0));
        let halt = AtomicBool::new(false);
        let mut came: Vec<Option<Came>> = Vec::new();
        came.resize_with(count, || None);
        let mut failure = None;
        std::thread::scope(|scope| {
            let (sender, receiver) = mpsc::channel();
            for _ in 0..parallel {
                let sender = sender.clone();
                let (next, halt) = (&next, &halt);
                scope.spawn(move || {
                    loop {
                        let i = next.fetch_add(1, Ordering::Relaxed);
                        if i >= count
                            || halt.load(Ordering::Relaxed)
                            || room.downloader.is_stopped()
                        {
                            break;
                        }
                        let ended = room.bring(&pieces[i], &mut |received, total| {
                            let _ = sender.send(Said::Bytes(i, received, total));
                        });
                        let _ = sender.send(Said::Ended(i, ended));
                    }
                });
            }
            drop(sender);
            for said in receiver {
                match said {
                    Said::Bytes(i, received, total) => {
                        progress.receiving(&pieces[i].of, received, total);
                    }
                    Said::Ended(i, Err(error)) => {
                        halt.store(true, Ordering::Relaxed);
                        progress.prefetched(&pieces[i].of, false);
                        failure.get_or_insert(error);
                    }
                    Said::Ended(i, Ok(ended)) => {
                        match &ended {
                            Came::Kept(_) => {}
                            Came::Brought(_) => {
                                silent.store(0, Ordering::Relaxed);
                                progress.prefetched(&pieces[i].of, true);
                            }
                            Came::Missing(why) => {
                                progress.prefetched(&pieces[i].of, false);
                                if silent.fetch_add(1, Ordering::Relaxed) + 1 >= GONE {
                                    halt.store(true, Ordering::Relaxed);
                                    failure.get_or_insert(refused(format!(
                                        "{GONE} files in a row could not be had, the last one, {}: \
                                         {why}. What the mirror gave before, it still gives: run \
                                         this again to go on",
                                        pieces[i].of
                                    )));
                                }
                            }
                        }
                        came[i] = Some(ended);
                    }
                }
            }
        });
        let done = came.iter().filter(|came| came.is_some()).count();
        self.go_on(done, count)?;
        match failure {
            Some(error) => Err(error),
            None => Ok(came.into_iter().flatten().collect()),
        }
    }

    /// The build attestations of a file of FERRO's packages, looked for, checked and put
    /// beside it. The inner error: it must not be used.
    fn mirror_attest(
        &self,
        room: &Room<'_>,
        piece: &Piece,
        notes: &mut Vec<String>,
    ) -> Result<Result<(), String>, Error> {
        let Some((formula, declared)) = &piece.attested else {
            return Ok(Ok(()));
        };
        let sha256 = piece.digest.as_str();
        let place = declared.clone();
        let place = place.or_else(|| ferro_attest::published_at(&piece.url, sha256));
        let Some(place) = place else {
            return Ok(Ok(()));
        };
        let name = Mirror::attestation(sha256);
        let there = room.directory.join(&name);
        // Asked once: the servers of the projects count the questions.
        if super::content(&there).is_ok_and(|text| text == NONE.as_bytes()) {
            return Ok(Ok(()));
        }
        let kept = self.attestation_file(sha256);
        let text = super::content(&there).or_else(|_| super::content(&kept));
        let text = match text {
            Ok(text) => text,
            Err(_) => {
                let to = room.aside("attestation");
                let received = room.downloader.download(&place, &to, &mut |_, _| {});
                let text = fs::read(&to).unwrap_or_default();
                let _ = fs::remove_file(&to);
                match received {
                    Ok(_) => text,
                    Err(DownloadError::Status { status: 404, .. }) => {
                        room.put(&name, NONE.as_bytes())?;
                        return Ok(Ok(()));
                    }
                    Err(DownloadError::Stopped) => return Err(DownloadError::Stopped.into()),
                    Err(error) => {
                        notes.push(format!(
                            "the build attestation of {} is not in the mirror: {error}",
                            piece.of
                        ));
                        return Ok(Ok(()));
                    }
                }
            }
        };
        let read = String::from_utf8_lossy(&text);
        let artifact = room.directory.join(Mirror::file(&piece.digest));
        match crate::attest::judged(formula, sha256, &read, &artifact) {
            Ok(()) => {
                room.put(&name, &text)?;
                Ok(Ok(()))
            }
            Err(why) => {
                let _ = fs::remove_file(&there);
                Ok(Err(format!("its build attestation is refused: {why}")))
            }
        }
    }

    /// FERRO for a system, with its signature: what is to be put in the mirror, and its size.
    fn mirror_ferro(
        &self,
        room: &Room<'_>,
        binary: &Binary,
        publisher: &Publisher,
    ) -> Result<(Vec<(String, Vec<u8>)>, u64), Error> {
        let Binary {
            published, text, ..
        } = binary;
        let failed = |why: String| Error::SelfUpdate(why);
        let fetch = |name: &str| -> Result<Vec<u8>, Error> {
            let url = format!("{}/{name}", published.source);
            let to = room.aside(name);
            let received = room.downloader.download(&url, &to, &mut |_, _| {});
            received.map_err(|error| match error {
                DownloadError::Stopped => error.into(),
                error => failed(error.to_string()),
            })?;
            let content = fs::read(&to).map_err(io_error("read", &to))?;
            let _ = fs::remove_file(&to);
            Ok(content)
        };
        let archive = published.archive.as_str();
        let digest = Sha256Hex::parse(&published.sha256).map_err(|e| failed(e.to_string()))?;
        let content = fetch(archive)?;
        let signature = fetch(&format!("{archive}.sigstore.json"))?;
        judged(published, &content, &signature, publisher).map_err(failed)?;
        let bytes = content.len() as u64;
        let at = |extension: &str| format!("{}/{archive}{extension}", super::FERRO);
        Ok((
            vec![
                (at(""), content),
                (at(".sigstore.json"), signature),
                (at(".sha256"), format!("{digest}  {archive}\n").into_bytes()),
                (at(".json"), text.clone()),
            ],
            bytes,
        ))
    }

    /// Reads all that the mirror in `directory` says it has, and changes nothing.
    pub fn mirror_verify(
        &self,
        directory: &Path,
        progress: &mut dyn Progress,
    ) -> Result<MirrorCheck, Error> {
        self.mirror_verify_by(directory, progress, &Publisher::of_ferro())
    }

    pub(crate) fn mirror_verify_by(
        &self,
        directory: &Path,
        progress: &mut dyn Progress,
        publisher: &Publisher,
    ) -> Result<MirrorCheck, Error> {
        let directory = whole(directory)?;
        let shown = directory.display();
        let document = document_in(&directory)?;
        let document = document.ok_or_else(|| refused(format!("there is none in {shown}")))?;
        let made = document.made.ok_or_else(|| {
            refused(format!(
                "the one in {shown} was never finished: `ferro mirror update {shown}`"
            ))
        })?;
        let mut check = MirrorCheck {
            directory: directory.clone(),
            ..MirrorCheck::default()
        };
        let count = made.files.len();
        for (i, (digest, file)) in made.files.iter().enumerate() {
            self.go_on(i, count)?;
            progress.receiving(&file.of, i as u64, Some(count as u64));
            let parsed = Sha256Hex::parse(digest);
            let path = parsed
                .as_ref()
                .map(|digest| directory.join(Mirror::file(digest)));
            let there = path
                .ok()
                .filter(|path| path.is_file())
                .map(|path| hash_file(&path));
            let problem = match (there, parsed) {
                (Some(Ok(there)), Ok(digest)) if there == digest => {
                    check.files.add(Some(file.bytes));
                    continue;
                }
                (Some(Ok(_)), _) => "damaged".to_owned(),
                (Some(Err(error)), _) => printable(&error.to_string(), 300),
                (None, _) => "missing".to_owned(),
            };
            check
                .problems
                .push(format!("{} ({digest}): {problem}", file.of));
        }
        for (digest, _, bytes) in files_in(&directory) {
            if !made.files.contains_key(digest.as_str()) {
                check.unneeded.add(Some(bytes));
            }
        }
        let read =
            |name: &str| super::content(&directory.join(name)).map_err(|e| format!("{name}: {e}"));
        for system in &made.systems {
            let Some(tag) = Tag::parse(&system.system) else {
                check
                    .problems
                    .push(format!("`{}` is not a system", system.system));
                continue;
            };
            if system.homebrew.is_some() {
                let name = brew_catalog(&tag);
                let signed = read(&name).and_then(|document| {
                    let signed = self.brew_store(&tag).signed(&document);
                    signed.map_err(|e| format!("{name}: {e}"))
                });
                check.problems.extend(signed.err());
            }
            if system.ferro.is_some() {
                let archive = crate::selfupdate::archive_of(tag.platform());
                let at = |extension: &str| format!("{}/{archive}{extension}", super::FERRO);
                let whole = || -> Result<(), String> {
                    let mut published: Published = serde_json::from_slice(&read(&at(".json"))?)
                        .map_err(|e| format!("{}: {e}", at(".json")))?;
                    published.archive.clone_from(&archive);
                    let (content, signature) = (read(&at(""))?, read(&at(".sigstore.json"))?);
                    judged(&published, &content, &signature, publisher)
                        .map_err(|why| format!("{}: {why}", at("")))
                };
                let problem = whole().err();
                check
                    .problems
                    .extend(problem.filter(|it| !check.problems.contains(it)));
            }
        }
        if let Some(official) = &made.official {
            let name = format!("{}/{ARCHIVE}", super::FERRO);
            let signed = || {
                let attestation = read(&format!("{name}.sigstore.json"))?;
                let attestation = String::from_utf8_lossy(&attestation).into_owned();
                crate::catalog::signed(&read(&name)?, &attestation, publisher)
                    .map_err(|why| format!("{name}: {why}"))
            };
            match signed() {
                Err(problem) => check.problems.push(problem),
                Ok(catalog) if catalog.header.expired(ferro_db::now()) => {
                    check.notes.push(format!(
                        "the official catalog there expired on {}: a new machine uses the one of \
                         its FERRO, until this mirror is updated",
                        printable(&official.expires, 40)
                    ));
                }
                Ok(_) => {}
            }
        }
        check.good = check.problems.is_empty();
        Ok(check)
    }
}

/// Written when a project said that it has no attestation of a file: that it was not asked is
/// another thing.
pub(super) const NONE: &str = "{\"attestations\":[]}";

/// Whether an archive is FERRO, as its CI made it.
fn judged(
    published: &Published,
    content: &[u8],
    signature: &[u8],
    publisher: &Publisher,
) -> Result<(), String> {
    let digest = ferro_security::hash_reader(content).map_err(|e| e.to_string())?;
    if !published.sha256.eq_ignore_ascii_case(digest.as_str()) {
        return Err("it does not have the SHA-256 published with it".to_owned());
    }
    if signature.len() > SIGNATURE {
        return Err("its signature is too large".to_owned());
    }
    let signature = std::str::from_utf8(signature).map_err(|e| e.to_string())?;
    publisher
        .signer
        .attested(&published.archive, content, signature, &publisher.trust)
        .map(|_| ())
        .map_err(|why| format!("its signature is refused: {why}"))
}

fn written(document: &Document) -> Result<Vec<u8>, Error> {
    serde_json::to_vec_pretty(document).map_err(|e| refused(e.to_string()))
}

/// What is written of the systems: a reason can name an address, which is only told.
fn said(systems: &[MirrorSystem]) -> Vec<MirrorSystem> {
    let mut systems = systems.to_vec();
    for left in systems.iter_mut().flat_map(|system| &mut system.left_out) {
        if left.why.contains("://") || left.why.contains(" /") {
            left.why = "it could not be had that day".to_owned();
        }
    }
    systems
}

/// FERRO could not be had for a system: the one that is there stays.
fn forget_ferro(
    systems: &mut [MirrorSystem],
    binary: &Binary,
    left: &LeftOut,
    before: Option<&Document>,
) {
    let of =
        |system: &str| Tag::parse(system).map(|tag| crate::selfupdate::archive_of(tag.platform()));
    let before = before.and_then(|before| before.made.as_ref());
    for system in systems {
        if of(&system.system).as_ref() == Some(&binary.published.archive) {
            let before = before.into_iter().flat_map(|made| &made.systems);
            let mut before = before.filter(|it| it.system == system.system);
            system.ferro = before.next().and_then(|it| it.ferro.clone());
            system.left_out.push(left.clone());
        }
    }
}

/// Removes the files whose digest is not in `kept`, and their attestations.
fn forget(directory: &Path, kept: &BTreeSet<&str>) -> Counted {
    let mut removed = Counted::default();
    for (digest, path, bytes) in files_in(directory) {
        if !kept.contains(digest.as_str()) && fs::remove_file(&path).is_ok() {
            removed.add(Some(bytes));
            let _ = path.parent().map(fs::remove_dir);
        }
    }
    let attestations = fs::read_dir(directory.join("attestations"));
    for entry in attestations.into_iter().flatten().flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        if let Some(digest) = name.strip_suffix(".json")
            && Sha256Hex::parse(digest).is_ok()
            && !kept.contains(digest)
        {
            let _ = fs::remove_file(entry.path());
        }
    }
    removed
}
