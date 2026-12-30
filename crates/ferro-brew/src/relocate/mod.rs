//! Making a bottle one of this prefix.
//!
//! A bottle holds two sorts of paths. *Placeholders* (`@@HOMEBREW_PREFIX@@`), in its
//! text files and in what its programs load ([`elf`], [`macho`]): they become a path
//! of any length. And *strings* compiled in its programs, those of the machine that
//! built it (`/opt/homebrew/etc/...`): these can only be overwritten by a path that is
//! not longer ([`strings`]). When it is, the bottle is refused before anything is
//! downloaded: it would start, and find neither its configuration nor its
//! certificates.
//!
//! Homebrew can also build under a longer prefix than the usual one, to leave room. What says so
//! is not in the bottle, but the prefix itself is, and is known: it is replaced as a whole.
//!
//! No tool is needed: neither `patchelf`, nor `install_name_tool`, nor (on Apple
//! silicon) `codesign`.

pub mod elf;
pub mod macho;
mod strings;

use std::fs;
use std::io::Write;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use ferro_platform::Twins;
use regex::bytes::{Captures, Regex};

use crate::fs::{failed, relative};
use crate::{BrewError, BrewFormula, Need, Prefix, Tag};

/// What the paths of a bottle become.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Recipe {
    prefix: String,
    cellar: String,
    repository: String,
    perl: String,
    java: Option<String>,
    /// The prefix of the machine that built it.
    built: String,
    /// The longer prefix it may have been built in instead.
    padded: Option<String>,
    /// It has strings to overwrite.
    hard_coded: bool,
    name: String,
    version: String,
}

/// What was changed in a package.
#[derive(Clone, PartialEq, Eq, Debug, Default)]
pub struct Relocation {
    /// The files changed, relative to the package, sorted.
    pub files: Vec<PathBuf>,
}

/// The major versions of Perl macOS comes with.
fn system_perl(macos: u32) -> &'static str {
    if macos >= 14 {
        "/usr/bin/perl5.34"
    } else {
        "/usr/bin/perl5.30"
    }
}

impl Recipe {
    /// The recipe of the bottle of `formula` for `prefix`. Refuses a prefix it cannot
    /// work in. `needed`: all that it needs, what it does not name itself too.
    pub fn new(
        formula: &BrewFormula,
        needed: &[Need],
        prefix: &Prefix,
        tag: &Tag,
    ) -> Result<Recipe, BrewError> {
        let refused = |problem: String| BrewError::Relocation {
            name: formula.name.clone(),
            problem,
        };
        let root = prefix
            .root()
            .to_str()
            .ok_or_else(|| refused("the prefix is not valid UTF-8".to_owned()))?;
        if !root.starts_with('/')
            || root.ends_with('/')
            || root.contains(|c: char| c == ':' || c.is_whitespace() || c.is_control())
            || root.contains("@@HOMEBREW_")
        {
            return Err(refused(format!(
                "`{root}` cannot be a prefix: an absolute path without space nor `:` is needed"
            )));
        }
        let bottle = formula
            .bottle
            .as_ref()
            .ok_or_else(|| refused("it has no package for this system".to_owned()))?;
        let hard_coded = bottle.cellar.starts_with('/');
        let built = bottle
            .cellar
            .strip_suffix("/Cellar")
            .filter(|_| hard_coded)
            .unwrap_or(tag.default_prefix())
            .to_owned();
        if root.starts_with(&format!("{built}/")) {
            return Err(refused(format!(
                "a prefix inside {built} cannot work: use {built} itself, or another place"
            )));
        }
        if hard_coded && root.len() > built.len() {
            return Err(BrewError::PrefixTooLong {
                name: formula.name.clone(),
                prefix: root.to_owned(),
                built: built.clone(),
                limit: built.len(),
            });
        }
        // The Perl of the system, unless it asks for the other.
        let mut perls = formula.dependencies.iter().chain([&formula.name]);
        let own_perl = perls.any(|name| name == "perl");
        let perl = match tag.macos() {
            Some(macos) if !own_perl => system_perl(macos).to_owned(),
            _ => format!("{root}/opt/perl/bin/perl"),
        };
        let needed = needed.iter().map(|need| &need.name);
        let mut needed = formula.dependencies.iter().chain(needed);
        let java = needed
            .find(|name| {
                name.strip_prefix("openjdk").is_some_and(|rest| {
                    rest.is_empty()
                        || rest.strip_prefix('@').is_some_and(|v| {
                            v.starts_with(|c: char| c.is_ascii_digit())
                                && v.bytes().all(|b| b.is_ascii_digit() || b == b'.')
                        })
                })
            })
            .map(|name| {
                let home = if tag.is_linux() {
                    ""
                } else {
                    "/openjdk.jdk/Contents/Home"
                };
                format!("{root}/opt/{name}/libexec{home}")
            });
        Ok(Recipe {
            cellar: format!("{root}/Cellar"),
            repository: if tag.default_prefix() == "/opt/homebrew" {
                root.to_owned()
            } else {
                format!("{root}/Homebrew")
            },
            prefix: root.to_owned(),
            perl,
            java,
            built,
            padded: tag.padded_prefix(),
            hard_coded,
            name: formula.name.clone(),
            version: formula.version.clone(),
        })
    }

    /// The one of a bottle built in the longer prefix.
    fn of_padded(&self) -> Option<Recipe> {
        Some(Recipe {
            built: self.padded.clone()?,
            padded: None,
            // Nobody else has this prefix: even where the bottle can be anywhere, what still
            // says it is to be changed.
            hard_coded: true,
            ..self.clone()
        })
    }

    /// Whether a file has the prefix of the machine that built it, in its instructions too.
    fn is_of(&self, bytes: &[u8]) -> bool {
        strings::holds(bytes, &self.built)
            || self.hard_coded && strings::holds_in_instructions(bytes, &self.built)
    }

    /// Whether strings are to be overwritten.
    fn overwrites(&self) -> bool {
        self.hard_coded && self.prefix != self.built
    }

    /// `path`, the name of something loaded, for this prefix.
    fn loaded(&self, path: &[u8]) -> Vec<u8> {
        let mut path = self.placeholders(path).unwrap_or_else(|| path.to_vec());
        if self.is_built(&path) {
            path.splice(..self.built.len(), self.prefix.bytes());
        }
        path
    }

    /// Whether `path` is one of the machine that built it.
    fn is_built(&self, path: &[u8]) -> bool {
        self.prefix != self.built
            && path
                .strip_prefix(self.built.as_bytes())
                .is_some_and(|rest| rest.first() == Some(&b'/'))
    }

    /// `bytes` with every placeholder replaced; `None` if there is none.
    fn placeholders(&self, bytes: &[u8]) -> Option<Vec<u8>> {
        static PLACEHOLDER: OnceLock<Regex> = OnceLock::new();
        let placeholder = PLACEHOLDER.get_or_init(|| {
            Regex::new("(?-u)@@HOMEBREW_(PREFIX|CELLAR|REPOSITORY|LIBRARY|PERL|JAVA)@@")
                .expect("a valid expression")
        });
        if !placeholder.is_match(bytes) {
            return None;
        }
        let replaced = placeholder.replace_all(bytes, |found: &Captures<'_>| {
            match &found[1] {
                b"PREFIX" => self.prefix.clone(),
                b"CELLAR" => self.cellar.clone(),
                b"REPOSITORY" => self.repository.clone(),
                b"LIBRARY" => format!("{}/Library", self.repository),
                b"PERL" => self.perl.clone(),
                // Without Java among what it needs, left as it is, as Homebrew does.
                _ => match &self.java {
                    Some(java) => java.clone(),
                    None => return found[0].to_vec(),
                },
            }
            .into_bytes()
        });
        Some(replaced.into_owned())
    }

    /// The content of a file that is not a program.
    fn text(&self, bytes: &[u8]) -> Option<Vec<u8>> {
        let mut changed = self.placeholders(bytes);
        let current = changed.as_deref().unwrap_or(bytes);
        if !self.overwrites() {
            return changed;
        }
        if current.contains(&0) && !current.starts_with(b"#!") {
            if let Some(patched) = strings::overwrite(current, &self.built, &self.prefix) {
                changed = Some(patched);
            }
        } else if let Some(patched) = strings::replace(current, &self.built, &self.prefix) {
            changed = Some(patched);
        }
        changed
    }
}

/// Changes every path of the package at `keg` (still aside, nobody uses it). `twins`:
/// where the same files, changed in the same way, may already be.
pub fn relocate(keg: &Path, recipe: &Recipe, twins: &mut Twins) -> Result<Relocation, BrewError> {
    let mut relocation = Relocation::default();
    let padded = recipe.of_padded();
    let mut waiting = vec![keg.to_path_buf()];
    while let Some(directory) = waiting.pop() {
        for entry in fs::read_dir(&directory).map_err(failed("list", &directory))? {
            let entry = entry.map_err(failed("list", &directory))?;
            let path = entry.path();
            let kind = entry.file_type().map_err(failed("inspect", &path))?;
            let changed = if kind.is_dir() {
                waiting.push(path.clone());
                false
            } else if kind.is_symlink() {
                match &padded {
                    Some(padded) if link(keg, &path, padded)? => true,
                    _ => link(keg, &path, recipe)?,
                }
            } else if kind.is_file() {
                let name = path.strip_prefix(keg).unwrap_or(&path);
                let old = fs::read(&path).map_err(failed("read", &path))?;
                let recipe = match &padded {
                    Some(padded) if padded.is_of(&old) => padded,
                    _ if is_padded(&old) => {
                        return Err(BrewError::Relocation {
                            name: recipe.name.clone(),
                            problem: format!(
                                "{}: it was built in a way this version of FERRO does not know: \
                                 update FERRO",
                                name.display()
                            ),
                        });
                    }
                    _ => recipe,
                };
                let of_padded = is_padded(&old);
                let changed = file(&path, name, old, recipe, twins)?;
                if of_padded && is_padded(&fs::read(&path).map_err(failed("read", &path))?) {
                    return Err(BrewError::Relocation {
                        name: recipe.name.clone(),
                        problem: format!(
                            "{}: a path of the machine that built it could not be changed",
                            name.display()
                        ),
                    });
                }
                changed
            } else {
                false
            };
            if changed {
                let inside = path.strip_prefix(keg).unwrap_or(&path);
                relocation.files.push(inside.to_path_buf());
            }
        }
    }
    relocation.files.sort();
    Ok(relocation)
}

/// Changes the paths of the file at `path`, which has `old` in it.
fn file(
    path: &Path,
    name: &Path,
    old: Vec<u8>,
    recipe: &Recipe,
    twins: &mut Twins,
) -> Result<bool, BrewError> {
    let refused = |problem: String| BrewError::Relocation {
        name: recipe.name.clone(),
        problem: format!(
            "{}: {problem}",
            path.file_name().unwrap_or_default().to_string_lossy()
        ),
    };
    let mut codesign = false;
    let new = if old.starts_with(b"\x7fELF") {
        let linked = if is_glibc(&recipe.name) {
            None
        } else {
            elf::relocate(&old, recipe).map_err(refused)?
        };
        let current = linked.as_deref().unwrap_or(&old);
        let patched = if recipe.overwrites() {
            strings::overwrite_program(current, &recipe.built, &recipe.prefix)
        } else {
            None
        };
        patched.or(linked)
    } else if macho::is_macho(&old) {
        let name = path.file_name().unwrap_or_default().to_string_lossy();
        let done = macho::relocate(&old, &name, recipe).map_err(refused)?;
        done.map(|(bytes, needs)| {
            codesign = needs;
            bytes
        })
    } else {
        recipe.text(&old)
    };
    let Some(new) = new.filter(|new| *new != old) else {
        return Ok(false);
    };
    replace(path, &new, (name, twins))?;
    if codesign {
        // An Intel Mac refuses the signatures made here for larger files. It is signed
        // in place: most libraries cannot be written, even by their owner.
        let mode = fs::metadata(path).map_err(failed("inspect", path))?;
        let mode = mode.permissions().mode();
        let allow = |mode| {
            fs::set_permissions(path, fs::Permissions::from_mode(mode))
                .map_err(failed("sign", path))
        };
        allow(mode | 0o200)?;
        let mut codesign = std::process::Command::new("/usr/bin/codesign");
        codesign
            .args(["--sign", "-", "--force"])
            .arg("--preserve-metadata=entitlements,requirements,flags,runtime")
            .arg(path);
        let output = ferro_platform::output(&mut codesign)
            .map_err(|e| refused(format!("cannot sign it: {e}")))?;
        allow(mode)?;
        if !output.status.success() {
            let said = String::from_utf8_lossy(&output.stderr);
            return Err(refused(format!("codesign: {}", said.trim())));
        }
    }
    Ok(true)
}

/// Whether a file has the path of a prefix Homebrew made longer than the usual one, to
/// leave room for others. Such a path has to be replaced as a whole: with the usual one, half of
/// it would stay, and nothing would say so.
fn is_padded(bytes: &[u8]) -> bool {
    static PADDED: OnceLock<Regex> = OnceLock::new();
    PADDED
        .get_or_init(|| Regex::new(r"(?-u)/\.brew-padded-").expect("a valid expression"))
        .is_match(bytes)
}

/// Another file with the same mode and date: macOS remembers the signature of the
/// one that was there.
fn replace(
    path: &Path,
    content: &[u8],
    (name, twins): (&Path, &mut Twins),
) -> Result<(), BrewError> {
    let meta = fs::metadata(path).map_err(failed("inspect", path))?;
    let mut aside = path.file_name().unwrap_or_default().to_os_string();
    aside.push(".ferro-new");
    let new = path.with_file_name(aside);
    let written = (|| {
        let mut file = twins.create(name, &new, content.len() as u64)?;
        file.write_all(content)?;
        let file = twins.finish(file)?;
        file.set_permissions(fs::Permissions::from_mode(meta.permissions().mode()))?;
        file.set_modified(meta.modified()?)?;
        drop(file);
        fs::rename(&new, path)
    })();
    written.map_err(|e| {
        let _ = fs::remove_file(&new);
        failed("write", path)(e)
    })
}

/// A link to the prefix of the machine that built it (two bottles have some).
fn link(keg: &Path, path: &Path, recipe: &Recipe) -> Result<bool, BrewError> {
    let target = fs::read_link(path).map_err(failed("read", path))?;
    let Ok(rest) = target.strip_prefix(&recipe.built) else {
        return Ok(false);
    };
    if !target.is_absolute() || recipe.prefix == recipe.built {
        return Ok(false);
    }
    let place = Path::new(&recipe.cellar)
        .join(&recipe.name)
        .join(&recipe.version)
        .join(path.strip_prefix(keg).unwrap_or(path));
    let place = place.parent().unwrap_or(&place);
    let target = relative(place, &Path::new(&recipe.prefix).join(rest));
    fs::remove_file(path).map_err(failed("replace", path))?;
    std::os::unix::fs::symlink(target, path).map_err(failed("write", path))?;
    Ok(true)
}

/// Homebrew's C library: what it loads is itself.
fn is_glibc(name: &str) -> bool {
    name == "glibc" || name.starts_with("glibc@")
}

/// Reading and writing numbers in a program: nothing is assumed about its size.
mod bytes {
    pub fn read<const N: usize>(bytes: &[u8], at: usize) -> Result<[u8; N], String> {
        at.checked_add(N)
            .and_then(|end| bytes.get(at..end))
            .and_then(|slice| slice.try_into().ok())
            .ok_or_else(|| "the file is damaged (cut short)".to_owned())
    }

    pub fn write(bytes: &mut [u8], at: usize, value: &[u8]) -> Result<(), String> {
        at.checked_add(value.len())
            .and_then(|end| bytes.get_mut(at..end))
            .map(|slice| slice.copy_from_slice(value))
            .ok_or_else(|| "the file is damaged (cut short)".to_owned())
    }

    pub fn u16(b: &[u8], at: usize) -> Result<u16, String> {
        read(b, at).map(u16::from_le_bytes)
    }

    pub fn u32(b: &[u8], at: usize) -> Result<u32, String> {
        read(b, at).map(u32::from_le_bytes)
    }

    pub fn u64(b: &[u8], at: usize) -> Result<u64, String> {
        read(b, at).map(u64::from_le_bytes)
    }

    /// A position in the file, as a size.
    pub fn at(value: u64) -> Result<usize, String> {
        usize::try_from(value)
            .ok()
            .filter(|v| *v < isize::MAX as usize / 2)
            .ok_or_else(|| "the file is damaged (a position is out of it)".to_owned())
    }

    /// The string at `at`, without its final NUL.
    pub fn text(b: &[u8], at: usize) -> Result<&[u8], String> {
        let rest = b
            .get(at..)
            .ok_or_else(|| "the file is damaged (cut short)".to_owned())?;
        Ok(rest.split(|c| *c == 0).next().unwrap_or_default())
    }

    /// `value` rounded up to a multiple of `to` (a power of two).
    pub fn up(value: usize, to: usize) -> usize {
        value.div_ceil(to.max(1)) * to.max(1)
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    mod perl;

    pub fn recipe(prefix: &str, built: &str, hard_coded: bool) -> Recipe {
        Recipe {
            prefix: prefix.to_owned(),
            cellar: format!("{prefix}/Cellar"),
            repository: format!("{prefix}/Homebrew"),
            perl: format!("{prefix}/opt/perl/bin/perl"),
            java: None,
            built: built.to_owned(),
            padded: Tag::parse("x86_64_linux").unwrap().padded_prefix(),
            hard_coded,
            name: "tool".to_owned(),
            version: "1.0".to_owned(),
        }
    }

    #[test]
    fn a_text_gets_the_paths_of_the_prefix() {
        let recipe = recipe("/p", "/opt/homebrew", false);
        let text = b"#!@@HOMEBREW_PREFIX@@/bin/sh\n@@HOMEBREW_CELLAR@@/x \xff\0 @@HOMEBREW_PERL@@ @@HOMEBREW_LIBRARY@@ @@HOMEBREW_JAVA@@ /opt/homebrew/etc";
        let done = recipe.text(text).unwrap();
        assert_eq!(
            done,
            b"#!/p/bin/sh\n/p/Cellar/x \xff\0 /p/opt/perl/bin/perl /p/Homebrew/Library @@HOMEBREW_JAVA@@ /opt/homebrew/etc"
        );
        assert_eq!(recipe.text(b"nothing of the sort"), None);
    }

    #[test]
    fn a_bottle_of_an_unknown_longer_prefix_is_refused() {
        let dir = ferro_testkit::TempDir::new("relocate-padded");
        let keg = dir.path().join("tool/1.0");
        fs::create_dir_all(&keg).unwrap();
        let recipe = recipe("/p", "/opt/homebrew", false);
        fs::write(keg.join("tool"), b"\x01\0/opt/homebrew/.brew/lib\0").unwrap();
        assert!(relocate(&keg, &recipe, &mut Twins::none()).is_ok());
        let padded = b"\x01\0/opt/homebrew/.brew-padded-arm64_______/lib\0";
        fs::write(keg.join("tool"), padded).unwrap();
        let error = relocate(&keg, &recipe, &mut Twins::none())
            .unwrap_err()
            .to_string();
        assert!(error.contains("update FERRO"), "{error}");
        assert_eq!(fs::read(keg.join("tool")).unwrap(), padded);
    }

    #[test]
    fn a_bottle_of_the_longer_prefix_gets_the_one_of_the_machine() {
        let usual = "/home/linuxbrew/.linuxbrew";
        let built = Tag::parse("x86_64_linux").unwrap().padded_prefix().unwrap();
        // Also where the bottle says that it can be anywhere.
        for (prefix, anywhere) in [(usual, false), ("/p", false), (usual, true), ("/p", true)] {
            let dir = ferro_testkit::TempDir::new("relocate-longer");
            let keg = dir.path().join("tool/1.0");
            fs::create_dir_all(&keg).unwrap();
            let long = keg.join("data");
            fs::write(&long, format!("\x01\0{built}/etc/tool\0A={built}\0")).unwrap();
            fs::write(keg.join("text"), format!("dir = {built}/etc\n")).unwrap();
            fs::write(keg.join("placeholder"), "@@HOMEBREW_PREFIX@@/etc").unwrap();
            let link = keg.join("link");
            std::os::unix::fs::symlink(format!("{built}/opt/x"), &link).unwrap();
            let program = keg.join("program");
            fs::write(&program, strings::tests::copying(&format!("{built}/"))).unwrap();

            let recipe = recipe(prefix, usual, !anywhere);
            let done = relocate(&keg, &recipe, &mut Twins::none()).unwrap();
            let names = ["data", "link", "placeholder", "program", "text"];
            assert_eq!(done.files, names.map(PathBuf::from));
            let whole = format!("{prefix:/<64}");
            let read = |path: &Path| fs::read(path).unwrap();
            assert_eq!(
                read(&long),
                format!("\x01\0{whole}/etc/tool\0A={whole}\0").as_bytes()
            );
            assert_eq!(
                read(&keg.join("text")),
                format!("dir = {prefix}/etc\n").as_bytes()
            );
            assert_eq!(
                read(&program),
                strings::tests::copying(&format!("{whole}/"))
            );
            // From `Cellar/tool/1.0`.
            assert_eq!(fs::read_link(&link).unwrap(), Path::new("../../../opt/x"));
        }
    }

    #[test]
    fn a_package_keeps_its_modes_and_its_dates() {
        let dir = ferro_testkit::TempDir::new("relocate");
        let keg = dir.path().join("tool/1.0");
        fs::create_dir_all(keg.join("bin")).unwrap();
        let script = keg.join("bin/tool");
        fs::write(&script, "#!@@HOMEBREW_PREFIX@@/bin/sh\n").unwrap();
        fs::write(keg.join("README"), "plain").unwrap();
        fs::set_permissions(&script, fs::Permissions::from_mode(0o555)).unwrap();
        let date = std::time::UNIX_EPOCH + std::time::Duration::from_secs(1_000_000);
        fs::File::open(&script).unwrap().set_modified(date).unwrap();
        std::os::unix::fs::symlink("/opt/homebrew/opt/x/bin/x", keg.join("bin/x")).unwrap();
        std::os::unix::fs::symlink("/bin/dash", keg.join("bin/sh")).unwrap();

        let done = relocate(
            &keg,
            &recipe("/p", "/opt/homebrew", false),
            &mut Twins::none(),
        )
        .unwrap();
        assert_eq!(
            done.files,
            [PathBuf::from("bin/tool"), PathBuf::from("bin/x")]
        );
        assert_eq!(fs::read_to_string(&script).unwrap(), "#!/p/bin/sh\n");
        let meta = fs::metadata(&script).unwrap();
        assert_eq!(meta.permissions().mode() & 0o777, 0o555);
        assert_eq!(meta.modified().unwrap(), date);
        assert_eq!(
            fs::read_link(keg.join("bin/x")).unwrap(),
            Path::new("../../../../opt/x/bin/x")
        );
        assert_eq!(
            fs::read_link(keg.join("bin/sh")).unwrap(),
            Path::new("/bin/dash")
        );
        assert_eq!(fs::read_dir(keg.join("bin")).unwrap().count(), 3);
    }
}
