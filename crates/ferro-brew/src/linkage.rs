//! Which libraries the programs of an installed package load, and whether they are there:
//! what `brew linkage` tells.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};

use serde::Serialize;

use crate::fs::normalize;
use crate::prefix::{Installed, Prefix};
use crate::relocate::{elf, macho};
use crate::runtime::library_directories;

/// The libraries that glibc and gcc bring, which every package may load on Linux.
const OF_LINUX: [&str; 18] = [
    "ld-linux-x86-64.so.2",
    "ld-linux-aarch64.so.1",
    "libanl.so.1",
    "libatomic.so.1",
    "libc.so.6",
    "libdl.so.2",
    "libm.so.6",
    "libmvec.so.1",
    "libnss_files.so.2",
    "libpthread.so.0",
    "libresolv.so.2",
    "librt.so.1",
    "libthread_db.so.1",
    "libutil.so.1",
    "libgcc_s.so.1",
    "libgomp.so.1",
    "libstdc++.so.6",
    "libquadmath.so.0",
];

/// What a program names, as it is written in it.
#[derive(Clone, PartialEq, Eq, Debug, Default)]
pub struct Loads {
    /// Without those it starts without.
    pub libraries: Vec<String>,
    /// Where it looks for those that have no path of their own.
    pub directories: Vec<String>,
    /// It is a command, and not a library.
    pub runs: bool,
}

/// A program of either system for this processor; `None` for any other file.
fn loads(path: &Path) -> Option<Loads> {
    let mut start = [0; 8];
    let mut file = fs::File::open(path).ok()?;
    file.read_exact(&mut start).ok()?;
    let is_elf = start.starts_with(b"\x7fELF");
    if !is_elf && !macho::is_macho(&start) {
        return None;
    }
    let mut bytes = start.to_vec();
    file.read_to_end(&mut bytes).ok()?;
    let arm = cfg!(target_arch = "aarch64");
    // A file that cannot be read is data, of tests for instance.
    let read = match is_elf {
        true => elf::loads(&bytes, arm),
        false => macho::loads(&bytes, arm),
    };
    read.ok().flatten()
}

/// What the programs of a package load.
#[derive(Clone, PartialEq, Eq, Debug, Default, Serialize)]
pub struct Linkage {
    pub system: BTreeSet<String>,
    /// By package.
    pub homebrew: BTreeMap<String, BTreeSet<String>>,
    /// Named by `@rpath`, and in none of the directories it stands for.
    pub by_rpath: BTreeSet<String>,
    pub missing: BTreeSet<String>,
    /// Of packages that do not have them, or that are not here.
    pub broken: BTreeMap<String, BTreeSet<String>>,
    /// Packages it does not say it needs.
    pub undeclared: Vec<String>,
    /// Packages that only another one it needs says it needs.
    pub indirect: Vec<String>,
    /// Packages it says it needs, which have no command either.
    pub unused: Vec<String>,
    /// Several versions of the same package: `openssl@3`, `openssl@4`.
    pub conflicting: Vec<String>,
    /// Of the system, on Linux: another one may not have them.
    pub unwanted: BTreeSet<String>,
    pub without_directories: Vec<PathBuf>,
    /// Beside the program that loads the library, which is not known.
    pub beside_program: BTreeSet<String>,
    /// The files that load each library, from the top of the package.
    #[serde(skip)]
    pub used_by: BTreeMap<String, BTreeSet<PathBuf>>,
}

impl Linkage {
    /// Whether something of it may not start.
    pub fn is_broken(&self) -> bool {
        !self.missing.is_empty() || !self.broken.is_empty()
    }

    /// The libraries that are not here.
    pub fn absent(&self) -> Vec<&str> {
        let broken = self.broken.values().flatten();
        self.missing.iter().chain(broken).map(|l| &**l).collect()
    }

    /// What `brew linkage --test` fails for.
    pub fn fails(&self, strict: bool) -> bool {
        let strictly = !self.without_directories.is_empty() || !self.beside_program.is_empty();
        self.is_broken()
            || !self.unwanted.is_empty()
            || !self.conflicting.is_empty()
            || !self.indirect.is_empty()
            || !self.undeclared.is_empty()
            || (strict && strictly)
    }

    pub fn of(prefix: &Prefix, package: &Installed) -> Linkage {
        let mut linkage = Linkage::default();
        for file in files(&package.keg.path) {
            let Some(loads) = loads(&file) else { continue };
            let name = file.strip_prefix(&package.keg.path).unwrap_or(&file);
            let mut named = false;
            for library in &loads.libraries {
                let found = resolved(library, &file, &loads);
                named |= found.starts_with("@rpath/");
                let used_by = linkage.used_by.entry(found).or_default();
                used_by.insert(name.to_owned());
            }
            if named && loads.directories.is_empty() {
                linkage.without_directories.push(file);
            }
        }
        for library in linkage.used_by.keys().cloned().collect::<Vec<_>>() {
            linkage.classify(prefix, library);
        }
        // Files made for other systems too, that these packages are known to bring.
        let extra = match package.keg.name.as_str() {
            "julia" => Some(package.keg.path.join("share/julia/compiled")),
            "cyan" => Some(package.keg.path.join("libexec/lib")),
            _ => None,
        };
        if let Some(extra) = extra
            .as_ref()
            .and_then(|e| e.strip_prefix(&package.keg.path).ok())
        {
            let used_by = &linkage.used_by;
            let missing = &mut linkage.missing;
            missing.retain(|library| !used_by[library].iter().all(|f| f.starts_with(extra)));
        }
        linkage.compare(prefix, package);
        linkage
    }

    fn classify(&mut self, prefix: &Prefix, library: String) {
        if library.starts_with("@rpath") {
            self.by_rpath.insert(library);
        } else if library.starts_with("@executable_path") {
            self.beside_program.insert(library);
        } else if let Some(keg) = prefix.owner(Path::new(&library)) {
            let tap = keg.receipt().and_then(|receipt| receipt.tap());
            let name = match tap {
                Some(tap) if tap != "homebrew/core" => format!("{tap}/{}", keg.name),
                _ => keg.name,
            };
            self.homebrew.entry(name).or_default().insert(library);
        } else if Path::new(&library).is_absolute() && Path::new(&library).exists() {
            self.system.insert(library);
        } else if let Some(package) = package_of(prefix, &library) {
            // Without the one of LLVM, macOS takes its own.
            if !library.ends_with("/opt/llvm/lib/libc++.1.dylib") {
                self.broken.entry(package).or_default().insert(library);
            }
        } else if library.starts_with("/usr/lib/") && library.ends_with(".dylib")
            || library.starts_with("/System/")
        {
            // macOS keeps its own in one file, and not where they are named.
            self.system.insert(library);
        } else if library != "/opt/local/lib/libgcc/libgcc_s.1.dylib" {
            // That one is of another package manager; what names it starts without.
            self.missing.insert(library);
        }
    }

    /// With what the package says it needs.
    fn compare(&mut self, prefix: &Prefix, package: &Installed) {
        let short = |name: &str| name.rsplit('/').next().unwrap_or(name).to_owned();
        if let Some(needed) = package.receipt.needed() {
            let here = |name: &str| prefix.current_name(short(name));
            let direct = package.receipt.tells_direct();
            let all: BTreeMap<String, bool> =
                needed.iter().map(|(name, d)| (here(name), *d)).collect();
            for name in self.homebrew.keys() {
                let own = short(name);
                if own == package.keg.name || (cfg!(target_os = "linux") && own == "gcc") {
                    continue;
                }
                match all.get(&own) {
                    None => self.undeclared.push(name.clone()),
                    Some(false) if direct => self.indirect.push(name.clone()),
                    Some(_) => {}
                }
            }
            for (name, _) in all.iter().filter(|(_, is_direct)| direct && **is_direct) {
                let loaded = self.homebrew.keys().any(|loaded| short(loaded) == *name);
                let has_commands = prefix.opt(name).join("bin").is_dir();
                if !loaded && !has_commands && !self.broken.contains_key(name) {
                    self.unused.push(name.clone());
                }
            }
        }
        let mut lines: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
        for name in self.homebrew.keys().map(|name| short(name)) {
            let line = name.split('@').next().unwrap_or_default().to_owned();
            lines.entry(line).or_default().insert(name);
        }
        let several = lines.into_values().filter(|names| names.len() > 1);
        self.conflicting = several.flatten().collect();
        if cfg!(target_os = "linux") {
            let is_expected = |library: &str| {
                let name = Path::new(library).file_name().and_then(|n| n.to_str());
                name.is_some_and(|name| OF_LINUX.contains(&name))
            };
            let others = self.system.iter().filter(|library| !is_expected(library));
            self.unwanted = others.cloned().collect();
        }
    }
}

/// `openssl@3` in `<prefix>/opt/openssl@3/lib/libssl.3.dylib`.
fn package_of(prefix: &Prefix, library: &str) -> Option<String> {
    let path = Path::new(library);
    let inside = path
        .strip_prefix(prefix.root().join("opt"))
        .or_else(|_| path.strip_prefix(prefix.cellar()))
        .ok()?;
    let mut parts = inside.iter();
    let name = parts.next()?.to_str()?;
    parts.next().is_some().then(|| name.to_owned())
}

/// The real files of a package, but not what its links lead to.
fn files(directory: &Path) -> Vec<PathBuf> {
    let mut files = Vec::new();
    let mut left = vec![directory.to_owned()];
    while let Some(directory) = left.pop() {
        for entry in fs::read_dir(directory).into_iter().flatten().flatten() {
            match entry.file_type() {
                Ok(kind) if kind.is_dir() => left.push(entry.path()),
                Ok(kind) if kind.is_file() => files.push(entry.path()),
                _ => {}
            }
        }
    }
    files.sort_unstable();
    files
}

/// The file that `library` is for the program `file`; its name when there is none.
fn resolved(library: &str, file: &Path, program: &Loads) -> String {
    let beside = file.parent().unwrap_or(Path::new("/"));
    let expanded = |name: &str| -> Option<PathBuf> {
        let after = |prefix: &str| name.strip_prefix(prefix);
        let from = after("@loader_path")
            .or_else(|| after("@executable_path").filter(|_| program.runs))
            .or_else(|| after("$ORIGIN"))
            .or_else(|| after("${ORIGIN}"));
        match from {
            Some(rest) => Some(normalize(&beside.join(rest.trim_start_matches('/')))),
            None => name.starts_with('/').then(|| normalize(Path::new(name))),
        }
    };
    if let Some(rest) = library.strip_prefix("@rpath/") {
        let directories = program.directories.iter().filter_map(|d| expanded(d));
        let mut places = directories.map(|directory| directory.join(rest));
        let found = places.find(|place| place.exists());
        return found.map_or(library.to_owned(), |place| place.display().to_string());
    }
    if library.contains('/') || library.ends_with(".dylib") {
        let place = expanded(library).map(|place| place.display().to_string());
        return place.unwrap_or_else(|| library.to_owned());
    }
    // Linux gives a name, to look for in the directories of the program, then the system's.
    let own = program.directories.iter().filter_map(|d| expanded(d));
    let mut places = own.chain(library_directories().iter().cloned());
    let found = places.find_map(|directory| {
        let place = directory.join(library);
        crate::runtime::is_elf64(&place).then_some(place)
    });
    found.map_or(library.to_owned(), |place| place.display().to_string())
}

#[cfg(test)]
mod tests {
    use std::process::Command;

    use serde_json::json;

    use super::*;

    const LIBRARY: &str = if cfg!(target_os = "macos") {
        "libanswer.dylib"
    } else {
        "libanswer.so"
    };

    /// `app` loads the library of `answer`, both compiled here.
    fn world(dir: &Path, needs: &serde_json::Value) -> Option<Prefix> {
        let there = Command::new("cc").arg("--version").output();
        if !there.is_ok_and(|output| output.status.success()) {
            return None;
        }
        // As the kernel names it.
        let root = dir.canonicalize().unwrap().join("prefix");
        let prefix = Prefix::new(&root);
        for (name, directory) in [("answer", "lib"), ("app", "bin")] {
            let keg = prefix.keg(name, "1").path;
            fs::create_dir_all(keg.join(directory)).unwrap();
            fs::create_dir_all(root.join("opt")).unwrap();
            std::os::unix::fs::symlink(&keg, prefix.opt(name)).unwrap();
            let needs = if name == "app" { needs } else { &json!([]) };
            let receipt = json!({ "runtime_dependencies": needs });
            fs::write(keg.join("INSTALL_RECEIPT.json"), receipt.to_string()).unwrap();
        }
        fs::write(dir.join("lib.c"), "int answer(void) { return 42; }").unwrap();
        let main = "int answer(void);\nint main(void) { return answer() - 42; }";
        fs::write(dir.join("main.c"), main).unwrap();
        let library = prefix.opt("answer").join("lib").join(LIBRARY);
        let library = library.display().to_string();
        let own = match cfg!(target_os = "macos") {
            true => format!("-Wl,-install_name,{library}"),
            false => format!("-Wl,-soname,{LIBRARY}"),
        };
        let paths = format!("-Wl,-rpath,{}", prefix.opt("answer").join("lib").display());
        let app = prefix.keg("app", "1").path.join("bin/app");
        let app = app.display().to_string();
        for arguments in [
            &["-shared", "-fPIC", "-o", &library, "lib.c", &own][..],
            &["main.c", "-o", &app, &library, &paths],
        ] {
            let mut cc = Command::new("cc");
            let status = cc.current_dir(dir).args(arguments).status();
            assert!(status.unwrap().success(), "{arguments:?}");
        }
        Some(prefix)
    }

    #[test]
    fn the_libraries_of_a_program_are_found_or_missed() {
        let dir = ferro_testkit::TempDir::new("linkage");
        let needs = json!([{ "full_name": "answer", "version": "1", "declared_directly": true }]);
        let Some(prefix) = world(dir.path(), &needs) else {
            return;
        };
        let read = |name: &str| Linkage::of(&prefix, &prefix.installed(name).unwrap());
        let linkage = read("app");
        let library = prefix.opt("answer").join("lib").join(LIBRARY);
        let library = library.display().to_string();
        assert!(linkage.homebrew["answer"].contains(&library), "{linkage:?}");
        assert!(!linkage.system.is_empty(), "{linkage:?}");
        assert!(!linkage.fails(true), "{linkage:?}");
        let used_by = &linkage.used_by[&library];
        assert!(used_by.contains(Path::new("bin/app")), "{linkage:?}");
        assert!(!read("answer").fails(true));

        fs::remove_file(&library).unwrap();
        let linkage = read("app");
        assert!(linkage.is_broken() && linkage.fails(false), "{linkage:?}");
        // Linux has only its name.
        let told = match cfg!(target_os = "macos") {
            true => linkage.broken["answer"].contains(&library),
            false => linkage.missing.contains(LIBRARY),
        };
        assert!(told, "{linkage:?}");
    }

    #[test]
    fn what_a_package_does_not_say_it_needs_is_told() {
        let dir = ferro_testkit::TempDir::new("linkage-needs");
        let Some(prefix) = world(dir.path(), &json!([])) else {
            return;
        };
        let read = |needs: &serde_json::Value| {
            let receipt = json!({ "runtime_dependencies": needs }).to_string();
            let keg = prefix.keg("app", "1").path;
            fs::write(keg.join("INSTALL_RECEIPT.json"), receipt).unwrap();
            Linkage::of(&prefix, &prefix.installed("app").unwrap())
        };
        assert_eq!(read(&json!([])).undeclared, ["answer"]);
        let through = json!([
            { "full_name": "other", "version": "1", "declared_directly": true },
            { "full_name": "answer", "version": "1", "declared_directly": false },
        ]);
        let linkage = read(&through);
        assert_eq!(linkage.indirect, ["answer"]);
        assert_eq!(linkage.unused, ["other"]);
        assert!(linkage.fails(false) && !linkage.is_broken());
    }
}
