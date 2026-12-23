//! The default configuration a package comes with: `.bottle/etc` and `.bottle/var` in
//! its bottle, copied to the prefix. A file the user changed is never touched: the new
//! default is written beside it (`nginx.conf.default`).

use std::fs;
use std::io;
use std::os::unix::fs::{MetadataExt, PermissionsExt, chown};
use std::path::{Path, PathBuf};

use crate::fs::{Journal, copy_file, failed, is_real_dir, present};
use crate::{BrewError, Keg, Prefix};

/// Copies the defaults of `keg`; returns those written beside a file the user changed.
///
/// The previous version of the package must still be in the `Cellar`: its own defaults
/// tell a file nobody changed, which is updated, from the user's.
pub fn install(
    prefix: &Prefix,
    keg: &Keg,
    journal: &mut Journal,
) -> Result<Vec<PathBuf>, BrewError> {
    let bottle = keg.path.join(".bottle");
    let mut beside = Vec::new();
    // Directories before what is in them; the empty ones count too.
    let mut stack: Vec<PathBuf> = ["var", "etc"]
        .iter()
        .map(|d| bottle.join(d))
        .filter(|d| d.is_dir())
        .collect();
    while let Some(source) = stack.pop() {
        let Ok(relative) = source.strip_prefix(&bottle) else {
            continue;
        };
        let target = prefix.root().join(relative);
        // A link to a directory is one too, but what is in it is not copied.
        if source.is_dir() {
            journal
                .create_dir_all(&target)
                .map_err(failed("create", &target))?;
            if is_real_dir(&source) {
                stack.extend(children(&source).map_err(failed("read", &source))?);
            }
            continue;
        }
        if let Some(parent) = target.parent() {
            journal
                .create_dir_all(parent)
                .map_err(failed("create", parent))?;
        }
        if let Some(written) = file(prefix, keg, relative, &source, &target, journal)? {
            beside.push(written);
        }
    }
    Ok(beside)
}

/// The entries of a directory, last first: they are taken from the end.
fn children(directory: &Path) -> io::Result<Vec<PathBuf>> {
    let mut paths = fs::read_dir(directory)?
        .map(|entry| entry.map(|e| e.path()))
        .collect::<io::Result<Vec<_>>>()?;
    paths.sort_by(|a, b| b.cmp(a));
    Ok(paths)
}

fn file(
    prefix: &Prefix,
    keg: &Keg,
    relative: &Path,
    source: &Path,
    target: &Path,
    journal: &mut Journal,
) -> Result<Option<PathBuf>, BrewError> {
    let content = fs::read(source).map_err(failed("read", source))?;
    if !present(target) {
        replace(source, target, journal).map_err(failed("write", target))?;
        return Ok(None);
    }
    if same(target, &content) {
        return Ok(None);
    }
    if untouched(prefix, keg, relative, target) {
        // The user may keep the file elsewhere, with a link to it here.
        let real = target.canonicalize().map_err(failed("read", target))?;
        match replace(source, &real, journal) {
            // On another disk it cannot be put aside, to be put back if the installation
            // fails.
            Err(e) if e.kind() == io::ErrorKind::CrossesDevices => {}
            result => return result.map(|()| None).map_err(failed("write", target)),
        }
    }
    let mut name = target.as_os_str().to_owned();
    name.push(".default");
    let beside = PathBuf::from(name);
    if same(&beside, &content) {
        return Ok(None);
    }
    let written = match replace(source, &beside, journal) {
        // Only a former default: it can be lost.
        Err(e) if e.kind() == io::ErrorKind::CrossesDevices => {
            fs::remove_file(&beside).and_then(|()| copy_file(source, &beside))
        }
        result => result,
    };
    written.map_err(failed("write", &beside))?;
    Ok(Some(beside))
}

fn same(path: &Path, content: &[u8]) -> bool {
    fs::metadata(path).is_ok_and(|m| m.is_file() && m.len() == content.len() as u64)
        && fs::read(path).is_ok_and(|found| found == content)
}

/// Whether `target` is still the default of another version of the package.
fn untouched(prefix: &Prefix, keg: &Keg, relative: &Path, target: &Path) -> bool {
    let Ok(current) = fs::read(target) else {
        return false;
    };
    fs::read_dir(prefix.rack(&keg.name))
        .into_iter()
        .flatten()
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| *path != keg.path && path.is_dir())
        .any(|path| same(&path.join(".bottle").join(relative), &current))
}

fn replace(source: &Path, target: &Path, journal: &mut Journal) -> io::Result<()> {
    let former = match target.symlink_metadata() {
        Ok(meta) if meta.is_dir() => return Err(io::ErrorKind::IsADirectory.into()),
        Ok(meta) if meta.is_file() => Some(meta),
        _ => None,
    };
    journal.remove(target)?;
    journal.created(target);
    copy_file(source, target)?;
    let Some(meta) = former else {
        return Ok(());
    };
    // It may be the user a server runs as; only root can say so.
    let _ = chown(target, Some(meta.uid()), Some(meta.gid()));
    fs::set_permissions(target, fs::Permissions::from_mode(meta.mode() & 0o7777))
}

#[cfg(test)]
mod tests {
    use std::os::unix::fs::symlink;

    use ferro_testkit::TempDir;

    use super::*;
    use crate::fs::is_link;

    fn write(path: PathBuf, content: &str) {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, content).unwrap();
    }

    #[test]
    fn a_configuration_the_user_changed_is_kept() {
        let dir = TempDir::new("brew-defaults");
        let prefix = Prefix::new(&dir.path().join("prefix"));
        prefix.prepare().unwrap();
        let etc = prefix.root().join("etc");
        let read = |name: &str| fs::read_to_string(etc.join(name)).unwrap();
        let backup = || Journal::new(dir.path().join("backup"));

        let old = prefix.keg("nginx", "1.0");
        for name in ["same", "updated", "changed", "linked", "gone"] {
            write(old.path.join(".bottle/etc/nginx").join(name), "one");
        }
        write(old.path.join(".bottle/etc/nginx/secret"), "one");
        fs::set_permissions(
            old.path.join(".bottle/etc/nginx/secret"),
            fs::Permissions::from_mode(0o600),
        )
        .unwrap();
        fs::create_dir_all(old.path.join(".bottle/var/run/nginx/empty")).unwrap();
        let mut journal = backup();
        assert!(install(&prefix, &old, &mut journal).unwrap().is_empty());
        journal.commit();
        assert_eq!(read("nginx/same"), "one");
        assert!(prefix.root().join("var/run/nginx/empty").is_dir());
        let mode = |name: &str| {
            let meta = fs::metadata(etc.join(name)).unwrap();
            meta.permissions().mode() & 0o777
        };
        assert_eq!(mode("nginx/secret"), 0o600);

        write(etc.join("nginx/changed"), "mine");
        fs::remove_file(etc.join("nginx/gone")).unwrap();
        fs::set_permissions(etc.join("nginx/updated"), fs::Permissions::from_mode(0o640)).unwrap();
        // A file the user keeps elsewhere, and a link that leads nowhere.
        fs::rename(etc.join("nginx/linked"), dir.path().join("linked")).unwrap();
        symlink(dir.path().join("linked"), etc.join("nginx/linked")).unwrap();
        symlink("nowhere", etc.join("nginx/broken")).unwrap();

        let new = prefix.keg("nginx", "2.0");
        write(new.path.join(".bottle/etc/nginx/same"), "one");
        for name in ["updated", "changed", "linked", "gone", "broken", "deep/new"] {
            write(new.path.join(".bottle/etc/nginx").join(name), "two");
        }
        symlink("updated", new.path.join(".bottle/etc/nginx/alias")).unwrap();
        symlink("deep", new.path.join(".bottle/etc/nginx/dir")).unwrap();
        let mut journal = backup();
        let beside = install(&prefix, &new, &mut journal).unwrap();
        assert_eq!(
            beside,
            [
                etc.join("nginx/broken.default"),
                etc.join("nginx/changed.default")
            ]
        );
        assert_eq!(
            (read("nginx/changed"), read("nginx/changed.default")),
            ("mine".into(), "two".into())
        );
        for name in ["updated", "gone", "deep/new", "alias", "linked"] {
            assert_eq!(read(&format!("nginx/{name}")), "two", "{name}");
        }
        assert_eq!(mode("nginx/updated"), 0o640);
        assert!(is_link(&etc.join("nginx/linked")) && !is_link(&etc.join("nginx/alias")));
        // As in the bottle, but empty.
        assert!(is_real_dir(&etc.join("nginx/dir")) && !etc.join("nginx/dir/new").exists());

        assert!(journal.undo().is_empty());
        for name in ["updated", "linked"] {
            assert_eq!(read(&format!("nginx/{name}")), "one", "{name}");
        }
        assert_eq!(read("nginx/changed"), "mine");
        for name in ["gone", "deep", "changed.default", "broken.default"] {
            assert!(!present(&etc.join("nginx").join(name)), "{name}");
        }

        // Nothing new to say the second time.
        let mut journal = backup();
        assert_eq!(install(&prefix, &new, &mut journal).unwrap().len(), 2);
        assert!(install(&prefix, &new, &mut journal).unwrap().is_empty());
        journal.commit();
        // A package without defaults.
        let mut journal = backup();
        let other = prefix.keg("jq", "1");
        assert!(install(&prefix, &other, &mut journal).unwrap().is_empty());
        // The user has a directory where a file goes.
        fs::create_dir(etc.join("file")).unwrap();
        write(other.path.join(".bottle/etc/file"), "x");
        assert_eq!(
            install(&prefix, &other, &mut journal).unwrap(),
            [etc.join("file.default")]
        );
    }

    /// `etc` may be a volume of its own: nothing there can be put aside.
    #[test]
    fn a_configuration_on_another_disk_is_kept_too() {
        let dir = TempDir::new("brew-defaults-disk");
        let other = Path::new("/dev/shm");
        let disk = |path: &Path| fs::metadata(path).map(|m| m.dev()).ok();
        if disk(other).is_none() || disk(other) == disk(dir.path()) {
            return;
        }
        let etc = other.join(format!("ferro-defaults-test-{}", std::process::id()));
        fs::create_dir(&etc).unwrap();
        let prefix = Prefix::new(&dir.path().join("prefix"));
        fs::create_dir(prefix.root()).unwrap();
        symlink(&etc, prefix.root().join("etc")).unwrap();
        let mut found = Vec::new();
        for (version, content) in [("1", "one"), ("2", "two"), ("3", "three")] {
            let keg = prefix.keg("a", version);
            write(keg.path.join(".bottle/etc/same"), content);
            write(keg.path.join(".bottle/etc/changed"), content);
            let mut journal = Journal::new(dir.path().join("backup"));
            found.push(install(&prefix, &keg, &mut journal).map_err(|e| e.to_string()));
            write(etc.join("changed"), "mine");
        }
        let read = |name: &str| fs::read_to_string(etc.join(name)).unwrap_or_default();
        let now = ["same", "same.default", "changed", "changed.default"].map(read);
        fs::remove_dir_all(&etc).unwrap();
        let file = |name: &str| prefix.root().join("etc").join(name);
        let beside = vec![file("changed.default"), file("same.default")];
        assert_eq!(found, [Ok(Vec::new()), Ok(beside.clone()), Ok(beside)]);
        assert_eq!(now, ["one", "three", "mine", "three"]);
    }

    #[test]
    fn a_configuration_keeps_its_owner() {
        let dir = TempDir::new("brew-defaults-owner");
        let prefix = Prefix::new(&dir.path().join("prefix"));
        let mut journal = Journal::new(dir.path().join("backup"));
        let file = prefix.root().join("etc/redis.conf");
        for (version, content) in [("1", "one"), ("2", "two")] {
            let keg = prefix.keg("redis", version);
            write(keg.path.join(".bottle/etc/redis.conf"), content);
            install(&prefix, &keg, &mut journal).unwrap();
            // Only root can give a file to the user a server runs as.
            if chown(&file, Some(1234), Some(1234)).is_err() {
                return;
            }
        }
        let keg = prefix.keg("redis", "3");
        write(keg.path.join(".bottle/etc/redis.conf"), "three");
        install(&prefix, &keg, &mut journal).unwrap();
        assert_eq!(fs::read_to_string(&file).unwrap(), "three");
        assert_eq!(fs::metadata(&file).unwrap().uid(), 1234);
    }
}
