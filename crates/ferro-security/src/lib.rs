//! Integrity and authenticity: SHA-256 digests, computed and compared, and Ed25519
//! signatures.
//!
//! A digest proves that a file is the one the formula describes, not who published
//! it: a [signature](signature) says who did.

pub mod signature;

pub use signature::{PublicKey, SecretKey, Signature, SignatureError};

use std::fmt;
use std::fs::File;
use std::io::{self, Read};
use std::path::Path;

use sha2::{Digest, Sha256};

/// Whether a terminal shows this character, rather than obeys it, and whether it leaves the
/// direction of the text as it is.
pub fn is_plain(c: char) -> bool {
    match c {
        // What turns the text around, then what is not seen.
        '\u{61c}' | '\u{200b}'..='\u{200f}' | '\u{2028}'..='\u{202e}' => false,
        '\u{2060}'..='\u{206f}' | '\u{ad}' | '\u{34f}' | '\u{115f}'..='\u{1160}' => false,
        '\u{17b4}'..='\u{17b5}' | '\u{180b}'..='\u{180f}' | '\u{3164}' => false,
        '\u{fe00}'..='\u{fe0f}' | '\u{feff}' | '\u{ffa0}' => false,
        '\u{fff0}'..='\u{fffb}' | '\u{e0000}'..='\u{e0fff}' => false,
        c => !c.is_control(),
    }
}

/// Text of others, on one line, without anything a terminal obeys, nor what turns the
/// direction of the text around; at most `limit` characters.
pub fn printable(text: &str, limit: usize) -> String {
    let clean: String = text
        .chars()
        .take(limit * 8)
        .map(|c| if is_plain(c) { c } else { ' ' })
        .collect();
    let mut line = String::new();
    for word in clean.split_whitespace() {
        if !line.is_empty() {
            line.push(' ');
        }
        line.push_str(word);
    }
    if line.chars().count() > limit {
        line = line.chars().take(limit.saturating_sub(1)).collect();
        line.truncate(line.trim_end().len());
        line.push('…');
    }
    line
}

/// The same for a text of several lines, which stay as they are.
pub fn printable_lines(text: &str) -> String {
    let shown = |c: &char| is_plain(*c) || matches!(c, '\n' | '\t');
    text.chars().filter(shown).collect()
}

#[derive(Debug, thiserror::Error)]
pub enum SecurityError {
    #[error("`{0}` is not a SHA-256 digest: 64 hexadecimal characters are expected")]
    InvalidDigest(String),
    #[error("integrity check failed for {path}: expected sha256 {expected}, got {actual}")]
    Mismatch {
        path: String,
        expected: Sha256Hex,
        actual: Sha256Hex,
    },
    #[error("cannot read {path}: {source}")]
    Io {
        path: String,
        #[source]
        source: io::Error,
    },
}

/// A SHA-256 digest, as 64 lowercase hexadecimal characters.
#[derive(Clone, PartialEq, Eq, Hash, Debug)]
pub struct Sha256Hex(String);

impl Sha256Hex {
    pub fn parse(text: &str) -> Result<Self, SecurityError> {
        let text = text.trim();
        if text.len() == 64 && text.bytes().all(|b| b.is_ascii_hexdigit()) {
            Ok(Sha256Hex(text.to_ascii_lowercase()))
        } else {
            Err(SecurityError::InvalidDigest(text.to_owned()))
        }
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for Sha256Hex {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

/// Computes a digest piece by piece, e.g. while a file is downloaded.
#[derive(Default)]
pub struct Hasher(Sha256);

impl fmt::Debug for Hasher {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Hasher")
    }
}

impl Hasher {
    pub fn new() -> Self {
        Hasher(Sha256::new())
    }

    pub fn update(&mut self, bytes: &[u8]) {
        self.0.update(bytes);
    }

    pub fn finish(self) -> Sha256Hex {
        let mut hex = String::with_capacity(64);
        for byte in self.0.finalize() {
            hex.push(char::from_digit(u32::from(byte >> 4), 16).unwrap_or('0'));
            hex.push(char::from_digit(u32::from(byte & 0xf), 16).unwrap_or('0'));
        }
        Sha256Hex(hex)
    }
}

/// The digest of everything `reader` yields.
pub fn hash_reader(mut reader: impl Read) -> io::Result<Sha256Hex> {
    let mut hasher = Hasher::new();
    let mut buffer = vec![0u8; 64 * 1024];
    loop {
        let read = reader.read(&mut buffer)?;
        if read == 0 {
            return Ok(hasher.finish());
        }
        hasher.update(&buffer[..read]);
    }
}

/// The digest of a file.
pub fn hash_file(path: &Path) -> Result<Sha256Hex, SecurityError> {
    let io = |source| SecurityError::Io {
        path: path.display().to_string(),
        source,
    };
    hash_reader(File::open(path).map_err(io)?).map_err(io)
}

/// The digest of a file of a package, if it is one: `None` for a pipe, a socket or a device,
/// which are never waited for.
pub fn hash_plain_file(path: &Path) -> Result<Option<Sha256Hex>, SecurityError> {
    use std::os::unix::fs::OpenOptionsExt;
    let io = |source| SecurityError::Io {
        path: path.display().to_string(),
        source,
    };
    // Looked at before, as opening a device may do something, and after: it may have changed.
    if !std::fs::metadata(path).map_err(io)?.is_file() {
        return Ok(None);
    }
    let without_waiting = rustix::fs::OFlags::NONBLOCK.bits().cast_signed();
    let mut options = File::options();
    let file = options.read(true).custom_flags(without_waiting).open(path);
    let file = file.map_err(io)?;
    match file.metadata().map_err(io)?.is_file() {
        true => hash_reader(file).map(Some).map_err(io),
        false => Ok(None),
    }
}

/// What is recorded, in place of a digest, of what is neither a file nor a link.
pub const NOT_A_FILE: &str = "not a file";

/// Its SHA-512, in hexadecimal: for the vendors who publish no other.
pub fn sha512_of(path: &Path) -> io::Result<String> {
    let mut hasher = sha2::Sha512::new();
    let mut file = File::open(path)?;
    let mut buffer = vec![0; 64 * 1024];
    loop {
        match file.read(&mut buffer)? {
            0 => break,
            read => hasher.update(&buffer[..read]),
        }
    }
    let digest = hasher.finalize();
    Ok(digest.iter().map(|byte| format!("{byte:02x}")).collect())
}

/// Checks that a file has the expected digest.
pub fn verify_file(path: &Path, expected: &Sha256Hex) -> Result<(), SecurityError> {
    let actual = hash_file(path)?;
    if &actual == expected {
        Ok(())
    } else {
        Err(SecurityError::Mismatch {
            path: path.display().to_string(),
            expected: expected.clone(),
            actual,
        })
    }
}

/// A file of a directory and what it holds: `path` uses `/`, relative to the
/// directory; `digest` is the SHA-256 of a file, `link:<target>` for a symbolic
/// link (never followed), or [`NOT_A_FILE`].
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct TreeEntry {
    pub path: String,
    pub digest: String,
}

/// Every file and link under `directory`, sorted by path. The files are hashed on
/// several threads when there are many of them (a toolchain has thousands).
pub fn digest_tree(directory: &Path) -> Result<Vec<TreeEntry>, SecurityError> {
    let io = |path: &Path| {
        let path = path.display().to_string();
        move |source| SecurityError::Io { path, source }
    };
    let mut entries = Vec::new();
    // The files to hash: their place in `entries`, and their path on the disk.
    let mut files = Vec::new();
    let mut pending = vec![(String::new(), directory.to_path_buf())];
    while let Some((prefix, path)) = pending.pop() {
        for entry in std::fs::read_dir(&path).map_err(io(&path))? {
            let entry = entry.map_err(io(&path))?;
            let name = entry.file_name().to_string_lossy().into_owned();
            let relative = if prefix.is_empty() {
                name
            } else {
                format!("{prefix}/{name}")
            };
            let kind = entry.file_type().map_err(io(&entry.path()))?;
            if kind.is_symlink() {
                let target = std::fs::read_link(entry.path()).map_err(io(&entry.path()))?;
                entries.push(TreeEntry {
                    path: relative,
                    digest: format!("link:{}", target.display()),
                });
            } else if kind.is_dir() {
                pending.push((relative, entry.path()));
            } else {
                files.push((entries.len(), entry.path()));
                entries.push(TreeEntry {
                    path: relative,
                    digest: String::new(),
                });
            }
        }
    }
    for (index, digest) in hash_files(&files)? {
        entries[index].digest = match digest {
            Some(digest) => digest.to_string(),
            None => NOT_A_FILE.to_owned(),
        };
    }
    entries.sort_by(|a, b| a.path.cmp(&b.path));
    Ok(entries)
}

/// The digests of `files` (each with a number of the caller), on up to eight
/// threads when there are enough of them to be worth it.
fn hash_files(
    files: &[(usize, std::path::PathBuf)],
) -> Result<Vec<(usize, Option<Sha256Hex>)>, SecurityError> {
    let threads = std::thread::available_parallelism()
        .map_or(1, usize::from)
        .min(8)
        .min(files.len() / 32)
        .max(1);
    if threads == 1 {
        return files
            .iter()
            .map(|(index, path)| Ok((*index, hash_plain_file(path)?)))
            .collect();
    }
    // Each thread takes the next file: a few large ones do not hold one thread back
    // while the others wait.
    let next = std::sync::atomic::AtomicUsize::new(0);
    std::thread::scope(|scope| {
        let workers: Vec<_> = (0..threads)
            .map(|_| {
                scope.spawn(|| {
                    let mut digests = Vec::new();
                    loop {
                        let at = next.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                        let Some((index, path)) = files.get(at) else {
                            return Ok(digests);
                        };
                        digests.push((*index, hash_plain_file(path)?));
                    }
                })
            })
            .collect();
        let mut digests = Vec::with_capacity(files.len());
        for worker in workers {
            digests.extend(worker.join().expect("a hashing thread panicked")?);
        }
        Ok(digests)
    })
}

/// Why an address is refused.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum UrlError {
    #[error("`{0}` is not a download address: `https://host/path` is expected")]
    Malformed(String),
    #[error("`{0}` is not secure: FERRO only downloads over HTTPS")]
    Insecure(String),
    #[error("`{0}` carries a user name or a password: credentials do not belong in addresses")]
    Credentials(String),
}

/// The host of an address, lowercase, without port or credentials.
pub fn url_host(url: &str) -> Option<String> {
    let (_, rest) = url.split_once("://")?;
    let authority = rest.split(['/', '?', '#']).next()?;
    let authority = authority.rsplit('@').next()?;
    let host = match authority.strip_prefix('[') {
        Some(rest) => format!("[{}]", rest.split_once(']')?.0),
        None => authority.split(':').next()?.to_owned(),
    };
    (!host.is_empty()).then(|| host.to_ascii_lowercase())
}

/// Checks that FERRO may download from `url`: HTTPS only. Plain HTTP is accepted for
/// this machine alone (`localhost`, `127.0.0.1`, `[::1]`), where nobody is in the
/// middle: a registry being developed, or a test.
pub fn check_url(url: &str) -> Result<(), UrlError> {
    let malformed = || UrlError::Malformed(url.to_owned());
    // A backslash is read as `/` by some: the host would not be the one that is seen.
    if url
        .chars()
        .any(|c| c.is_whitespace() || c.is_control() || c == '\\')
    {
        return Err(malformed());
    }
    let (scheme, rest) = url.split_once("://").ok_or_else(malformed)?;
    let authority = rest.split(['/', '?', '#']).next().unwrap_or("");
    if authority.contains('@') {
        return Err(UrlError::Credentials(url.to_owned()));
    }
    // The host, without the port: `[::1]:8080` keeps its brackets.
    let host = match authority.strip_prefix('[') {
        Some(rest) => match rest.split_once(']') {
            Some((inside, _)) => format!("[{inside}]"),
            None => return Err(malformed()),
        },
        None => authority.split(':').next().unwrap_or("").to_owned(),
    };
    if host.is_empty() {
        return Err(malformed());
    }
    match scheme.to_ascii_lowercase().as_str() {
        "https" => Ok(()),
        "http" if matches!(host.as_str(), "localhost" | "127.0.0.1" | "[::1]") => Ok(()),
        "http" => Err(UrlError::Insecure(url.to_owned())),
        _ => Err(malformed()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Nobody writes in the pipe: opening it would never return.
    #[test]
    fn a_pipe_in_a_package_is_not_waited_for() {
        let root = std::env::temp_dir().join(format!("ferro-pipe-{}", std::process::id()));
        std::fs::create_dir_all(&root).unwrap();
        let pipe = root.join("pipe");
        let made = std::process::Command::new("mkfifo").arg(&pipe).status();
        assert!(made.unwrap().success());
        let (tree, digest) = (digest_tree(&root).unwrap(), hash_plain_file(&pipe).unwrap());
        std::fs::remove_dir_all(&root).unwrap();
        assert_eq!((tree.len(), &*tree[0].digest), (1, NOT_A_FILE));
        assert_eq!(digest, None);
    }

    /// Some read `\\` as `/`: the host is not the one that is seen.
    #[test]
    fn an_address_has_no_backslash() {
        assert!(check_url("https://example.org\\.github.com/x").is_err());
    }

    #[test]
    fn only_https_and_this_machine_are_accepted() {
        for ok in [
            "https://example.org/a.tar.gz",
            "HTTPS://example.org",
            "http://127.0.0.1:8080/a",
            "http://localhost/a",
            "http://[::1]:9/a",
        ] {
            assert_eq!(check_url(ok), Ok(()), "{ok}");
        }
        for (bad, insecure) in [
            ("http://example.org/a.tar.gz", true),
            ("http://127.0.0.1.example.org/a", true),
            ("http://localhost.example.org/a", true),
            ("ftp://example.org/a", false),
            ("file:///etc/passwd", false),
            ("example.org/a", false),
            ("https:///a", false),
            ("https://exa mple.org/a", false),
            ("", false),
        ] {
            let error = check_url(bad).unwrap_err();
            assert_eq!(
                matches!(error, UrlError::Insecure(_)),
                insecure,
                "{bad}: {error}"
            );
        }
        assert!(matches!(
            check_url("https://user:secret@example.org/a"),
            Err(UrlError::Credentials(_))
        ));
        // A host that only looks local.
        assert!(check_url("http://127.0.0.1@example.org/a").is_err());
        assert_eq!(
            url_host("https://GitHub.com:443/a?b").as_deref(),
            Some("github.com")
        );
        assert_eq!(url_host("http://[::1]:9/a").as_deref(), Some("[::1]"));
        assert_eq!(url_host("nothing"), None);
    }

    const EMPTY: &str = "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855";
    const ABC: &str = "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad";

    #[test]
    fn digests_match_the_known_vectors() {
        assert_eq!(hash_reader(&b""[..]).unwrap().as_str(), EMPTY);
        assert_eq!(hash_reader(&b"abc"[..]).unwrap().as_str(), ABC);
        let mut hasher = Hasher::new();
        hasher.update(b"a");
        hasher.update(b"bc");
        assert_eq!(hasher.finish().as_str(), ABC);
    }

    #[test]
    fn digests_are_parsed_strictly() {
        assert_eq!(Sha256Hex::parse(&ABC.to_uppercase()).unwrap().as_str(), ABC);
        for bad in [
            "",
            "abc",
            "REPLACE_WITH_VERIFIED_HASH",
            &ABC[1..],
            &format!("{ABC}0"),
            &ABC.replace('b', "g"),
        ] {
            assert!(Sha256Hex::parse(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn a_tree_is_digested_file_by_file() {
        let root = std::env::temp_dir().join(format!("ferro-tree-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("bin/deep")).unwrap();
        std::fs::write(root.join("bin/tool"), "abc").unwrap();
        std::fs::write(root.join("bin/deep/empty"), "").unwrap();
        #[cfg(unix)]
        std::os::unix::fs::symlink("bin/tool", root.join("alias")).unwrap();
        let tree = digest_tree(&root).unwrap();
        let shown: Vec<(&str, &str)> = tree
            .iter()
            .map(|e| (e.path.as_str(), e.digest.as_str()))
            .collect();
        let mut expected = vec![("bin/deep/empty", EMPTY), ("bin/tool", ABC)];
        #[cfg(unix)]
        expected.insert(0, ("alias", "link:bin/tool"));
        assert_eq!(shown, expected);
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn a_large_tree_is_digested_on_several_threads_like_on_one() {
        let root = std::env::temp_dir().join(format!("ferro-big-tree-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        for n in 0..500 {
            let dir = root.join(format!("d{}", n % 7));
            std::fs::create_dir_all(&dir).unwrap();
            std::fs::write(dir.join(format!("f{n}")), "x".repeat(n * 13)).unwrap();
        }
        let tree = digest_tree(&root).unwrap();
        assert_eq!(tree.len(), 500);
        assert!(tree.windows(2).all(|w| w[0].path < w[1].path));
        for entry in &tree {
            let one = hash_file(&root.join(&entry.path)).unwrap();
            assert_eq!(entry.digest, one.to_string(), "{}", entry.path);
        }
        // A file that cannot be read is an error, not a missing digest.
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let locked = root.join("d3/f3");
            std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o000)).unwrap();
            // root reads anything: only check when the file is really unreadable.
            if std::fs::read(&locked).is_err() {
                assert!(digest_tree(&root).is_err());
            }
            std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o644)).unwrap();
        }
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn a_modified_file_is_refused() {
        let path = std::env::temp_dir().join(format!("ferro-security-{}", std::process::id()));
        std::fs::write(&path, "abc").unwrap();
        let expected = Sha256Hex::parse(ABC).unwrap();
        verify_file(&path, &expected).unwrap();
        std::fs::write(&path, "abd").unwrap();
        let error = verify_file(&path, &expected).unwrap_err();
        assert!(matches!(error, SecurityError::Mismatch { .. }), "{error}");
        assert!(error.to_string().contains(ABC));
        std::fs::remove_file(&path).unwrap();
        assert!(matches!(
            verify_file(&path, &expected),
            Err(SecurityError::Io { .. })
        ));
    }
}
