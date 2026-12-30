use ferro_downloader::Options;
use ferro_model::{Arch, Os};
use ferro_testkit::{Entry, TempDir, TestServer, sha256, tar_gz};

use super::*;

const LINUX: Platform = Platform::new(Os::Linux, Arch::X86_64);

/// A FERRO home, a server and a database, for one test.
struct World {
    dir: TempDir,
    paths: Paths,
    server: TestServer,
    downloader: Downloader,
    db: Database,
}

impl World {
    fn new() -> World {
        let dir = TempDir::new("installer");
        let paths = Paths::at(dir.path().join("ferro"));
        paths.ensure().unwrap();
        World {
            paths,
            dir,
            server: TestServer::start(),
            downloader: Downloader::new(Options {
                timeout: std::time::Duration::from_secs(5),
                retries: 0,
            })
            .unwrap(),
            db: Database::in_memory().unwrap(),
        }
    }

    fn installer(&self) -> Installer<'_> {
        let cache = ArtifactCache::new(self.paths.cache());
        Installer::new(&self.paths, &self.downloader, Some(cache), LINUX)
    }

    /// Publishes an archive on the server and returns the formula of the package.
    fn publish(&self, name: &str, version: &str, entries: &[Entry], bins: &[&str]) -> Formula {
        let archive = tar_gz(entries);
        let url = self
            .server
            .serve(&format!("/{name}-{version}.tar.gz"), archive.clone());
        self.formula(name, version, &url, &sha256(&archive), bins, "")
    }

    fn formula(
        &self,
        name: &str,
        version: &str,
        url: &str,
        digest: &str,
        bins: &[&str],
        extra: &str,
    ) -> Formula {
        let bins: Vec<String> = bins.iter().map(|b| format!("{b:?}")).collect();
        let text = format!(
            r#"schema = 1
[package]
name = "{name}"
version = "{version}"
description = "The {name} tool"
license = "MIT"
[platform]
os = ["macos", "linux"]
arch = ["x86_64", "aarch64"]
[[binary]]
os = "linux"
arch = "x86_64"
url = "{url}"
sha256 = "{digest}"
{extra}
[install]
bin = [{}]
"#,
            bins.join(", ")
        );
        ferro_formula::parse(&text, name).unwrap()
    }

    /// The usual package: `<name>-<version>/bin/<name>`, stripped of its first level.
    fn tool(&self, name: &str, version: &str) -> Formula {
        let root = format!("{name}-{version}");
        let archive = tar_gz(&[
            Entry::Dir(format!("{root}/")),
            Entry::bin(
                &format!("{root}/bin/{name}"),
                &format!("#!/bin/sh\necho {name} {version}\n"),
            ),
            Entry::file(&format!("{root}/README.md"), "read me"),
        ]);
        let path = format!("/{root}.tar.gz");
        let url = self.server.serve(&path, archive.clone());
        self.formula(
            name,
            version,
            &url,
            &sha256(&archive),
            &[&format!("bin/{name}")],
            "strip_components = 1",
        )
    }

    fn install(
        &mut self,
        formula: &Formula,
        force: bool,
    ) -> Result<InstalledPackage, InstallError> {
        let cache = ArtifactCache::new(self.paths.cache());
        let installer = Installer::new(&self.paths, &self.downloader, Some(cache), LINUX);
        installer.install(
            &mut self.db,
            Request {
                formula,
                registry: "test",
                explicit: true,
                force,
                upgrade: false,
                reverts: None,
                build: false,
                signed_by: None,
                attestation: None,
            },
            &mut Silent,
        )
    }

    fn uninstall(&mut self, name: &str, force: bool) -> Result<InstalledPackage, InstallError> {
        let cache = ArtifactCache::new(self.paths.cache());
        let installer = Installer::new(&self.paths, &self.downloader, Some(cache), LINUX);
        installer.uninstall(&mut self.db, name, force, None)
    }

    fn run(&self, command: &str) -> String {
        let output = ferro_testkit::output(&self.paths.bin().join(command));
        String::from_utf8_lossy(&output.stdout).trim().to_owned()
    }

    /// Nothing of a transaction is left behind.
    fn assert_clean(&self) {
        for dir in [self.paths.tmp(), self.paths.downloads()] {
            let left: Vec<_> = fs::read_dir(&dir)
                .unwrap()
                .flatten()
                .map(|e| e.path())
                .collect();
            assert!(left.is_empty(), "left in {}: {left:?}", dir.display());
        }
    }

    fn last_status(&self) -> (String, TransactionStatus, Option<String>) {
        let record = self.db.history(1).unwrap().remove(0);
        (record.action, record.status, record.detail)
    }
}

#[test]
fn installs_links_records_and_uninstalls_a_package() {
    let mut world = World::new();
    let formula = world.tool("tool", "1.2.0");
    let package = world.install(&formula, false).unwrap();
    assert_eq!(
        (package.name.as_str(), package.version.as_str()),
        ("tool", "1.2.0")
    );
    assert_eq!(package.bins, ["tool"]);
    assert!(package.explicit);

    let directory = world.paths.package_dir("tool", "1.2.0");
    assert!(directory.join("bin/tool").is_file() && directory.join("README.md").is_file());
    assert_eq!(
        fs::read_link(world.paths.bin().join("tool")).unwrap(),
        directory.join("bin/tool")
    );
    assert_eq!(world.run("tool"), "tool 1.2.0");
    // Every file is recorded with its digest; they are read on their own.
    let files: Vec<String> = package.files.iter().map(|f| f.path.clone()).collect();
    assert_eq!(files, ["README.md", "bin/tool"]);
    assert_eq!(world.db.files("tool").unwrap(), package.files);
    let mut package = package;
    package.files = Vec::new();
    assert_eq!(world.db.installed("tool").unwrap(), Some(package));
    assert_eq!(
        world.last_status(),
        ("install".into(), TransactionStatus::Committed, None)
    );
    world.assert_clean();

    let removed = world.uninstall("tool", false).unwrap();
    assert_eq!(removed.version, "1.2.0");
    assert!(!world.paths.packages().join("tool").exists());
    assert!(fs::symlink_metadata(world.paths.bin().join("tool")).is_err());
    assert_eq!(world.db.installed("tool").unwrap(), None);
    assert_eq!(
        world.last_status(),
        ("uninstall".into(), TransactionStatus::Committed, None)
    );
    world.assert_clean();
    assert!(matches!(
        world.uninstall("tool", false),
        Err(InstallError::NotInstalled { .. })
    ));
}

#[test]
fn a_verified_artifact_is_not_downloaded_twice() {
    let mut world = World::new();
    let formula = world.tool("tool", "1.0.0");
    world.install(&formula, false).unwrap();
    world.uninstall("tool", false).unwrap();
    world.install(&formula, false).unwrap();
    assert_eq!(world.server.hits("/tool-1.0.0.tar.gz"), 1);
    assert_eq!(world.run("tool"), "tool 1.0.0");

    // A cache entry that was tampered with is downloaded again, not installed.
    world.uninstall("tool", false).unwrap();
    let digest = Sha256Hex::parse(&formula.binaries[0].sha256).unwrap();
    let cached = world
        .installer()
        .cache
        .as_ref()
        .unwrap()
        .lookup(&digest)
        .unwrap();
    fs::write(&cached, "tampered").unwrap();
    world.install(&formula, false).unwrap();
    assert_eq!(world.server.hits("/tool-1.0.0.tar.gz"), 2);
    assert_eq!(world.run("tool"), "tool 1.0.0");
}

#[test]
fn an_artifact_with_the_wrong_digest_is_never_installed() {
    let mut world = World::new();
    let mut formula = world.tool("tool", "1.0.0");
    formula.binaries[0].sha256 = sha256(b"something else");
    let error = world.install(&formula, false).unwrap_err();
    assert!(
        matches!(
            error,
            InstallError::Integrity(SecurityError::Mismatch { .. })
        ),
        "{error}"
    );
    assert!(error.to_string().contains("integrity check failed"));
    assert!(!world.paths.packages().join("tool").exists());
    assert!(fs::symlink_metadata(world.paths.bin().join("tool")).is_err());
    assert_eq!(world.db.installed("tool").unwrap(), None);
    world.assert_clean();
    let (action, status, detail) = world.last_status();
    assert_eq!(
        (action.as_str(), status),
        ("install", TransactionStatus::Failed)
    );
    assert!(detail.unwrap().contains("integrity check failed"));
    // Nothing unverified reached the cache.
    assert_eq!(world.installer().cache.as_ref().unwrap().usage().files, 0);
}

#[test]
fn a_package_without_its_declared_command_is_rolled_back() {
    let mut world = World::new();
    let formula = world.publish("tool", "1.0.0", &[Entry::bin("other", "x")], &["tool"]);
    let error = world.install(&formula, false).unwrap_err();
    assert!(
        matches!(error, InstallError::MissingCommand { .. }),
        "{error}"
    );
    assert!(!world.paths.packages().join("tool").exists());
    world.assert_clean();

    // A command that is a link out of the package is not a command of the package.
    let formula = world.publish(
        "sneaky",
        "1.0.0",
        &[Entry::symlink("sneaky", "elsewhere")],
        &["sneaky"],
    );
    assert!(matches!(
        world.install(&formula, false),
        Err(InstallError::MissingCommand { .. })
    ));
    world.assert_clean();
}

#[test]
fn a_malicious_archive_is_refused_and_leaves_nothing() {
    let mut world = World::new();
    let formula = world.publish(
        "evil",
        "1.0.0",
        &[
            Entry::bin("evil", "x"),
            Entry::file("../../../escaped", "x"),
        ],
        &["evil"],
    );
    let error = world.install(&formula, false).unwrap_err();
    assert!(
        matches!(error, InstallError::Archive(ArchiveError::UnsafePath(_))),
        "{error}"
    );
    assert!(!world.dir.path().join("escaped").exists());
    assert!(!world.paths.root.join("escaped").exists());
    assert!(!world.paths.packages().join("evil").exists());
    world.assert_clean();
}

#[test]
fn installing_twice_needs_force_and_force_replaces() {
    let mut world = World::new();
    let old = world.tool("tool", "1.0.0");
    world.install(&old, false).unwrap();
    let error = world.install(&old, false).unwrap_err();
    assert!(
        matches!(error, InstallError::AlreadyInstalled { .. }),
        "{error}"
    );

    // The same version again, then a newer one over it.
    world.install(&old, true).unwrap();
    assert_eq!(world.run("tool"), "tool 1.0.0");
    let new = world.tool("tool", "2.0.0");
    let package = world.install(&new, true).unwrap();
    assert_eq!(package.version, "2.0.0");
    assert_eq!(world.run("tool"), "tool 2.0.0");
    assert!(!world.paths.package_dir("tool", "1.0.0").exists());
    assert!(world.paths.package_dir("tool", "2.0.0").exists());
    world.assert_clean();
}

#[test]
fn a_failed_replacement_puts_the_previous_version_back() {
    let mut world = World::new();
    let old = world.tool("tool", "1.0.0");
    world.install(&old, false).unwrap();

    // The new version wants a command that belongs to another package: refused
    // before anything changes.
    let other = world.publish("other", "1.0.0", &[Entry::bin("extra", "x")], &["extra"]);
    let new = world.publish(
        "tool",
        "2.0.0",
        &[
            Entry::bin("tool", "#!/bin/sh\necho tool 2.0.0\n"),
            Entry::bin("extra", "x"),
        ],
        &["tool", "extra"],
    );
    world.install(&other, false).unwrap();
    let error = world.install(&new, true).unwrap_err();
    assert!(
        matches!(error, InstallError::CommandConflict { .. }),
        "{error}"
    );
    assert_eq!(world.run("tool"), "tool 1.0.0");

    // And when the failure comes after the files were moved.
    let broken = world.publish(
        "tool",
        "3.0.0",
        &[Entry::bin("tool", "#!/bin/sh\necho tool 3.0.0\n")],
        &["tool"],
    );
    // Something FERRO cannot replace sits where the link goes.
    let link = world.paths.bin().join("tool");
    fs::remove_file(&link).unwrap();
    fs::create_dir(&link).unwrap();
    fs::write(link.join("keep"), "x").unwrap();
    let error = world.install(&broken, true).unwrap_err();
    assert!(matches!(error, InstallError::Io { .. }), "{error}");
    assert!(
        world
            .paths
            .package_dir("tool", "1.0.0")
            .join("bin/tool")
            .is_file()
    );
    assert!(!world.paths.package_dir("tool", "3.0.0").exists());
    assert_eq!(
        world.db.installed("tool").unwrap().unwrap().version,
        "1.0.0"
    );
    world.assert_clean();
}

#[test]
fn an_upgrade_replaces_the_version_but_not_foreign_files() {
    let mut world = World::new();
    world.install(&world.tool("tool", "1.0.0"), false).unwrap();
    let newer = world.publish(
        "tool",
        "2.0.0",
        &[
            Entry::bin("tool", "#!/bin/sh\necho tool 2.0.0\n"),
            Entry::bin("extra", "x"),
        ],
        &["tool", "extra"],
    );
    // `extra` is a file of the user: an upgrade does not take it.
    fs::write(world.paths.bin().join("extra"), "mine").unwrap();
    let upgrade = |world: &mut World, formula: &Formula| {
        let cache = ArtifactCache::new(world.paths.cache());
        Installer::new(&world.paths, &world.downloader, Some(cache), LINUX).install(
            &mut world.db,
            Request {
                formula,
                registry: "test",
                explicit: false,
                force: false,
                upgrade: true,
                reverts: None,
                build: false,
                signed_by: None,
                attestation: None,
            },
            &mut Silent,
        )
    };
    assert!(matches!(
        upgrade(&mut world, &newer),
        Err(InstallError::UnmanagedFile { .. })
    ));
    fs::remove_file(world.paths.bin().join("extra")).unwrap();
    let package = upgrade(&mut world, &newer).unwrap();
    assert_eq!(package.version, "2.0.0");
    assert!(package.explicit, "an upgrade keeps a package asked for");
    assert_eq!(world.run("tool"), "tool 2.0.0");
}

#[test]
fn commands_have_one_owner_and_foreign_files_are_kept() {
    let mut world = World::new();
    let first = world.publish("first", "1.0.0", &[Entry::bin("shared", "x")], &["shared"]);
    let second = world.publish("second", "1.0.0", &[Entry::bin("shared", "y")], &["shared"]);
    world.install(&first, false).unwrap();
    for force in [false, true] {
        let error = world.install(&second, force).unwrap_err();
        assert!(
            matches!(&error, InstallError::CommandConflict { owner, .. } if owner == "first"),
            "{error}"
        );
    }
    assert_eq!(
        world.server.hits("/second-1.0.0.tar.gz"),
        0,
        "refused before downloading"
    );

    // A file the user put in bin/ is not replaced without --force.
    let mine = world.paths.bin().join("mine");
    fs::write(&mine, "my own script").unwrap();
    let third = world.publish("third", "1.0.0", &[Entry::bin("mine", "z")], &["mine"]);
    assert!(matches!(
        world.install(&third, false),
        Err(InstallError::UnmanagedFile { .. })
    ));
    assert_eq!(fs::read_to_string(&mine).unwrap(), "my own script");
    world.install(&third, true).unwrap();
    assert!(fs::read_link(&mine).is_ok());
}

#[test]
fn a_needed_package_is_not_removed_without_force() {
    let mut world = World::new();
    let library = world.tool("library", "1.0.0");
    let mut app = world.tool("app", "1.0.0");
    app.dependencies.packages = vec!["library".to_owned()];
    world.install(&library, false).unwrap();
    world.install(&app, false).unwrap();

    let error = world.uninstall("library", false).unwrap_err();
    assert!(
        matches!(&error, InstallError::Needed { by, .. } if by == &["app".to_owned()]),
        "{error}"
    );
    assert_eq!(world.run("library"), "library 1.0.0");
    world.uninstall("library", true).unwrap();
    assert!(world.db.installed("library").unwrap().is_none());
    world.uninstall("app", false).unwrap();
}

#[test]
fn uninstalling_keeps_a_file_that_replaced_a_link() {
    let mut world = World::new();
    let formula = world.tool("tool", "1.0.0");
    world.install(&formula, false).unwrap();
    let link = world.paths.bin().join("tool");
    fs::remove_file(&link).unwrap();
    fs::write(&link, "the user's own tool").unwrap();
    world.uninstall("tool", false).unwrap();
    assert_eq!(fs::read_to_string(&link).unwrap(), "the user's own tool");
}

#[test]
fn bare_executables_are_installed_under_their_command_name() {
    let mut world = World::new();
    let body = "#!/bin/sh\necho jq-like\n";
    let url = world.server.serve("/tool-linux-amd64", body);
    let formula = world.formula(
        "tool",
        "1.0.0",
        &url,
        &sha256(body.as_bytes()),
        &["tool"],
        "format = \"binary\"",
    );
    world.install(&formula, false).unwrap();
    assert_eq!(world.run("tool"), "jq-like");
    assert!(ferro_platform::is_executable(
        &world.paths.package_dir("tool", "1.0.0").join("tool")
    ));
}

#[test]
fn a_bare_executable_can_act_by_several_names() {
    let mut world = World::new();
    let formula = |world: &World, version: &str, bins: &[&str]| {
        let body = format!("#!/bin/sh\necho \"${{0##*/}} {version}\"\n");
        let url = world
            .server
            .serve(&format!("/tool-{version}"), body.clone());
        let digest = sha256(body.as_bytes());
        world.formula("tool", version, &url, &digest, bins, "format = \"binary\"")
    };
    let old = formula(&world, "1.0.0", &["bin/tool", "bin/toolc", "bin/gone"]);
    let installed = world.install(&old, false).unwrap();
    assert_eq!(world.run("tool"), "tool 1.0.0");
    assert_eq!(world.run("toolc"), "toolc 1.0.0");
    // One file, and links that lead to it wherever the package is.
    let package = world.paths.package_dir("tool", "1.0.0");
    assert_eq!(
        fs::read_link(package.join("bin/toolc")).unwrap(),
        Path::new("tool")
    );
    assert_eq!(installed.files.len(), 3);
    assert_eq!(installed_files(&package).unwrap(), installed.files);

    let new = formula(&world, "2.0.0", &["bin/tool", "bin/toolc"]);
    world.install(&new, true).unwrap();
    assert_eq!(world.run("toolc"), "toolc 2.0.0");
    assert!(fs::symlink_metadata(world.paths.bin().join("gone")).is_err());
    world.uninstall("tool", false).unwrap();
    assert_eq!(fs::read_dir(world.paths.bin()).unwrap().count(), 0);
}

#[test]
fn a_text_of_the_formula_is_added_to_the_package_and_replaces_nothing() {
    let mut world = World::new();
    let with = |world: &World, version: &str, path: &str, entries: &[Entry]| {
        let mut formula = world.publish("tool", version, entries, &["tool"]);
        formula.install.files = vec![ferro_model::TextFile {
            path: path.to_owned(),
            text: "Leave it as it is.\n".to_owned(),
        }];
        formula
    };
    let program = || Entry::bin("tool", "#!/bin/sh\n");
    let entries = [program(), Entry::file("lib/README", "read me")];
    let formula = with(&world, "1.0.0", "lib/NOTE", &entries);
    let installed = world.install(&formula, false).unwrap();
    let package = world.paths.package_dir("tool", "1.0.0");
    let text = fs::read_to_string(package.join("lib/NOTE")).unwrap();
    assert_eq!(text, "Leave it as it is.\n");
    // Recorded like the others: `ferro verify` looks at it too.
    assert!(installed.files.iter().any(|file| file.path == "lib/NOTE"));

    // Not in the place of a file of the vendor, nor where it has no directory, nor outside.
    let outside = world.dir.path().join("outside");
    fs::create_dir(&outside).unwrap();
    for (version, path) in [("2.0.0", "lib/README"), ("3.0.0", "moved/NOTE")] {
        let formula = with(&world, version, path, &entries);
        let error = world.install(&formula, true).unwrap_err();
        assert!(matches!(error, InstallError::Io { .. }), "{path}: {error}");
    }
    let mut formula = with(&world, "4.0.0", "lib/NOTE", &entries);
    let staging = world.dir.path().join("staging");
    fs::create_dir(&staging).unwrap();
    std::os::unix::fs::symlink(&outside, staging.join("lib")).unwrap();
    let error = add_files(&formula, &staging).unwrap_err().to_string();
    assert!(error.contains("outside the package"), "{error}");
    assert_eq!(fs::read_dir(&outside).unwrap().count(), 0);
    formula.install.files.clear();
    add_files(&formula, &staging).unwrap();
    // Nor is it a command, even through a link of the archive.
    let readme = Entry::file("lib/README", "read me");
    let link = Entry::symlink("bin/hidden", "../lib/NOTE");
    let mut formula = with(&world, "5.0.0", "lib/NOTE", &[program(), readme, link]);
    formula.install.bin.push("bin/hidden".to_owned());
    let error = world.install(&formula, true).unwrap_err().to_string();
    assert!(error.contains("a text cannot be one"), "{error}");
    // The one that was there still is.
    assert_eq!(
        world.db.installed("tool").unwrap().unwrap().version,
        "1.0.0"
    );
}

#[test]
fn what_python_compiles_for_itself_is_told_from_the_rest() {
    let has = |path: &str| ["lib/os.py", "top.py"].contains(&path);
    let dir = TempDir::new("compiled");
    let root = dir.path();
    fs::create_dir_all(root.join("lib/my__pycache__")).unwrap();
    for cache in ["lib/__pycache__/more", "other/__pycache__", "__pycache__"] {
        fs::create_dir_all(root.join(cache)).unwrap();
    }
    for module in ["lib/os.py", "top.py", "lib/other.py", "other/os.py"] {
        fs::write(root.join(module), "import sys\n").unwrap();
    }
    let compiled = ferro_testkit::compiled_python(&root.join("lib/os.py"));
    let is_compiled = |path: &str, header: &[u8]| {
        fs::write(root.join(path), header).unwrap();
        // They are all of the same second, or are given its date.
        let module = fs::File::open(root.join("lib/os.py")).unwrap();
        let date = module.metadata().unwrap().modified().unwrap();
        let top = fs::File::open(root.join("top.py")).unwrap();
        top.set_modified(date).unwrap();
        compiled_by_python(root, path, has)
    };
    for path in [
        "lib/__pycache__/os.cpython-315.pyc",
        "lib/__pycache__/os.cpython-315.opt-1.pyc",
        "__pycache__/top.cpython-315.pyc",
    ] {
        assert!(is_compiled(path, &compiled), "{path}");
    }
    let path = "lib/__pycache__/os.cpython-315.pyc";
    // What Python runs without a look at the source, or after one at its content; what is of
    // another source; what is cut.
    let with = |at: usize, byte: u8| {
        let mut other = compiled.clone();
        other[at] = other[at].wrapping_add(byte);
        other
    };
    for other in [
        with(4, 1),
        with(4, 3),
        with(8, 1),
        with(12, 1),
        compiled[..15].to_vec(),
    ] {
        assert!(!is_compiled(path, &other), "{other:?}");
    }
    // Not through a link.
    fs::write(root.join("elsewhere"), &compiled).unwrap();
    fs::remove_file(root.join(path)).unwrap();
    std::os::unix::fs::symlink(root.join("elsewhere"), root.join(path)).unwrap();
    assert!(!compiled_by_python(root, path, has));
    fs::remove_file(root.join(path)).unwrap();
    for other in [
        // Of no module of the package: Python would run it all the same for some.
        "lib/__pycache__/other.cpython-315.pyc",
        "other/__pycache__/os.cpython-315.pyc",
        "lib/os.pyc",
        "lib/__pycache__/os.py",
        "lib/__pycache__/os.sh",
        "lib/__pycache__/more/os.cpython-315.pyc",
        "lib/my__pycache__/os.cpython-315.pyc",
    ] {
        assert!(!is_compiled(other, &compiled), "{other}");
    }

    // A package that Python ran is still the one that was installed.
    let mut world = World::new();
    let entries = [
        Entry::bin("tool", "#!/bin/sh\n"),
        Entry::file("lib/os.py", "import sys\n"),
    ];
    let formula = world.publish("tool", "1.0.0", &entries, &["tool"]);
    let installed = world.install(&formula, false).unwrap();
    let package = world.paths.package_dir("tool", "1.0.0");
    let cache = package.join("lib/__pycache__");
    fs::create_dir(&cache).unwrap();
    fs::write(cache.join("os.cpython-315.pyc"), "of Python").unwrap();
    assert!(recover::is_whole(&package, &installed));
    fs::write(cache.join("planted.pyc"), "x").unwrap();
    assert!(!recover::is_whole(&package, &installed));
}

#[test]
fn a_platform_without_a_binary_is_reported() {
    let mut world = World::new();
    let formula = world.tool("tool", "1.0.0");
    let cache = ArtifactCache::new(world.paths.cache());
    let mac = Platform::new(Os::Macos, Arch::Aarch64);
    let installer = Installer::new(&world.paths, &world.downloader, Some(cache), mac);
    let request = Request {
        formula: &formula,
        registry: "test",
        explicit: true,
        force: false,
        upgrade: false,
        reverts: None,
        build: false,
        signed_by: None,
        attestation: None,
    };
    let error = installer
        .install(&mut world.db, request, &mut Silent)
        .unwrap_err();
    assert!(matches!(error, InstallError::NoBinary { .. }), "{error}");
    assert!(error.to_string().contains("macos aarch64"));
}

#[test]
fn without_a_cache_nothing_is_kept() {
    let mut world = World::new();
    let formula = world.tool("tool", "1.0.0");
    let installer = Installer::new(&world.paths, &world.downloader, None, LINUX);
    let request = Request {
        formula: &formula,
        registry: "test",
        explicit: false,
        force: false,
        upgrade: false,
        reverts: None,
        build: false,
        signed_by: None,
        attestation: None,
    };
    let package = installer
        .install(&mut world.db, request, &mut Silent)
        .unwrap();
    assert!(!package.explicit);
    assert_eq!(ArtifactCache::new(world.paths.cache()).usage().files, 0);
    world.assert_clean();
}

#[test]
fn progress_is_reported_step_by_step() {
    #[derive(Default)]
    struct Recorder(Vec<Step>, u64);
    impl Progress for Recorder {
        fn step(&mut self, _: &str, step: Step) {
            self.0.push(step);
        }
        fn downloading(&mut self, _: &str, received: u64, _: Option<u64>) {
            self.1 = received;
        }
    }
    let mut world = World::new();
    let formula = world.tool("tool", "1.0.0");
    let request = Request {
        formula: &formula,
        registry: "test",
        explicit: true,
        force: true,
        upgrade: false,
        reverts: None,
        build: false,
        signed_by: None,
        attestation: None,
    };
    let cache = || Some(ArtifactCache::new(world.paths.cache()));
    let mut first = Recorder::default();
    Installer::new(&world.paths, &world.downloader, cache(), LINUX)
        .install(&mut world.db, request, &mut first)
        .unwrap();
    assert_eq!(
        first.0,
        [Step::Download, Step::Verify, Step::Extract, Step::Install]
    );
    assert!(first.1 > 0);
    let mut second = Recorder::default();
    Installer::new(&world.paths, &world.downloader, cache(), LINUX)
        .install(&mut world.db, request, &mut second)
        .unwrap();
    assert_eq!(second.0, [Step::Cached, Step::Extract, Step::Install]);
}

/// A package built from source: an archive of sources whose Makefile writes `tool`.
fn source_package(world: &World, name: &str, makefile: &str) -> Formula {
    let archive = tar_gz(&[
        Entry::Dir(format!("{name}-1.0.0/")),
        Entry::file(&format!("{name}-1.0.0/Makefile"), makefile),
    ]);
    let url = world
        .server
        .serve(&format!("/{name}-1.0.0-src.tar.gz"), archive.clone());
    let text = format!(
        r#"schema = 1
[package]
name = "{name}"
version = "1.0.0"
description = "Built from source"
[platform]
os = ["macos", "linux"]
arch = ["x86_64", "aarch64"]
[source]
type = "archive"
url = "{url}"
sha256 = "{}"
[build]
system = "make"
[install]
artifacts = ["out/{name}"]
bin = ["{name}"]
"#,
        sha256(&archive)
    );
    ferro_formula::parse(&text, name).unwrap()
}

fn build_request(formula: &Formula) -> Request<'_> {
    Request {
        formula,
        registry: "test",
        explicit: true,
        force: false,
        upgrade: false,
        reverts: None,
        build: true,
        signed_by: None,
        attestation: None,
    }
}

#[test]
fn a_package_is_built_from_its_verified_sources() {
    let mut world = World::new();
    let formula = source_package(
        &world,
        "maker",
        "all:\n\tmkdir -p out\n\tprintf '#!/bin/sh\\necho built from source\\n' > out/maker\n\tchmod +x out/maker\n",
    );
    #[derive(Default)]
    struct Steps(Vec<Step>);
    impl Progress for Steps {
        fn step(&mut self, _: &str, step: Step) {
            self.0.push(step);
        }
        fn downloading(&mut self, _: &str, _: u64, _: Option<u64>) {}
    }
    let mut steps = Steps::default();
    let cache = ArtifactCache::new(world.paths.cache());
    let installer =
        Installer::new(&world.paths, &world.downloader, Some(cache), LINUX).with_jobs(2);
    let package = installer
        .install(&mut world.db, build_request(&formula), &mut steps)
        .unwrap();
    assert_eq!(
        steps.0,
        [
            Step::Download,
            Step::Verify,
            Step::Extract,
            Step::Build,
            Step::Install
        ]
    );
    assert_eq!(world.run("maker"), "built from source");
    assert!(package.source_url.ends_with("-src.tar.gz"));
    let log = fs::read_to_string(world.paths.logs().join("build-maker-1.0.0.log")).unwrap();
    assert!(
        log.contains("# FERRO build of maker 1.0.0") && log.contains("make -j 2"),
        "{log}"
    );
    world.assert_clean();
    drop(installer);

    // Without permission to build, the installer does not: there is no binary.
    let error = world.install(&formula, true).unwrap_err();
    assert!(matches!(error, InstallError::NoBinary { .. }), "{error}");
}

/// The files of a source keep their dates: `make` does not make again, with a program
/// that may not be there, what the archive has already.
#[test]
fn a_source_with_generated_files_is_not_generated_again() {
    let mut world = World::new();
    let makefile = "all: parser.c\n\tmkdir -p out\n\tcp parser.c out/dated\n\tchmod +x out/dated\nparser.c: parser.y\n\tno-such-yacc parser.y\n";
    let file = ferro_testkit::publish_source(
        &world.server,
        world.dir.path(),
        ("dated", "1.0.0"),
        &[
            (
                Entry::file("parser.c", "#!/bin/sh\necho generated\n"),
                1_600_000_100,
            ),
            // Extracted after what is made from it.
            (Entry::file("parser.y", "grammar"), 1_600_000_000),
            (Entry::file("Makefile", makefile), 1_600_000_000),
        ],
        "system = \"make\"",
        &["out/dated"],
    );
    let formula = ferro_formula::load(&file).unwrap();
    let cache = ArtifactCache::new(world.paths.cache());
    let installer = Installer::new(&world.paths, &world.downloader, Some(cache), LINUX);
    let package = installer
        .install(&mut world.db, build_request(&formula), &mut Silent)
        .unwrap();
    assert_eq!(world.run("dated"), "generated");
    // Its build is told the date of its newest file, and what it was made with is kept.
    let kept = world.db.installed("dated").unwrap().unwrap().made_with;
    assert_eq!(kept, package.made_with);
    let record: ferro_build::Record = serde_json::from_str(&kept.unwrap()).unwrap();
    assert_eq!(record.source_date, 1_600_000_100);
    assert!(record.tools.iter().any(|t| t.name == "make"), "{record:?}");
}

#[test]
fn a_failed_build_leaves_nothing_installed() {
    let mut world = World::new();
    let formula = source_package(&world, "broken", "all:\n\techo compiling\n\texit 2\n");
    let cache = ArtifactCache::new(world.paths.cache());
    let installer = Installer::new(&world.paths, &world.downloader, Some(cache), LINUX);
    let error = installer
        .install(&mut world.db, build_request(&formula), &mut Silent)
        .unwrap_err();
    assert!(
        matches!(
            error,
            InstallError::Build(ferro_build::BuildError::Failed { .. })
        ),
        "{error}"
    );
    assert!(
        error.to_string().contains("build-broken-1.0.0.log"),
        "{error}"
    );
    assert!(!world.paths.packages().join("broken").exists());
    assert!(world.db.installed("broken").unwrap().is_none());
    world.assert_clean();

    // A build that does not produce what it declares is refused too.
    let formula = source_package(&world, "empty", "all:\n\ttrue\n");
    let cache = ArtifactCache::new(world.paths.cache());
    let installer = Installer::new(&world.paths, &world.downloader, Some(cache), LINUX);
    let error = installer
        .install(&mut world.db, build_request(&formula), &mut Silent)
        .unwrap_err();
    assert!(
        matches!(
            error,
            InstallError::Build(ferro_build::BuildError::MissingArtifact(_))
        ),
        "{error}"
    );
    world.assert_clean();
}

#[test]
fn those_downloaded_ahead_all_say_what_they_received() {
    /// The name of each, and what it received of how much.
    #[derive(Default)]
    struct Received(Vec<(String, u64, Option<u64>)>);
    impl Progress for Received {
        fn step(&mut self, _: &str, _: Step) {}
        fn downloading(&mut self, package: &str, _: u64, _: Option<u64>) {
            panic!("{package} is not alone");
        }
        fn receiving(&mut self, package: &str, received: u64, total: Option<u64>) {
            self.0.push((package.to_owned(), received, total));
        }
    }
    let world = World::new();
    let tools = ["one", "two"].map(|name| world.tool(name, "1.0.0"));
    let packages: Vec<(&Formula, bool)> = tools.iter().map(|f| (f, false)).collect();
    let mut progress = Received::default();
    assert_eq!(world.installer().prefetch(&packages, 2, &mut progress), 2);
    for name in ["one", "two"] {
        let mut of_it = progress.0.iter().filter(|(of, ..)| of == name);
        let received: Vec<u64> = of_it.clone().map(|(_, received, _)| *received).collect();
        assert!(received.is_sorted(), "{:?}", progress.0);
        let (_, received, total) = of_it.next_back().unwrap();
        assert!(
            *received > 0 && Some(*received) == *total,
            "{name}: {received} {total:?}"
        );
    }
}

#[test]
fn artifacts_are_downloaded_ahead_several_at_a_time() {
    #[derive(Default)]
    struct Recorder(Vec<Step>, Option<(usize, usize)>, Vec<String>);
    impl Progress for Recorder {
        fn step(&mut self, _: &str, step: Step) {
            self.0.push(step);
        }
        fn downloading(&mut self, _: &str, _: u64, _: Option<u64>) {}
        fn prefetching(&mut self, count: usize, parallel: usize) {
            self.1 = Some((count, parallel));
        }
        fn prefetched(&mut self, package: &str, verified: bool) {
            assert!(verified, "{package}");
            self.2.push(package.to_owned());
        }
    }
    let mut world = World::new();
    let tools: Vec<Formula> = (1..=5)
        .map(|n| world.tool(&format!("tool{n}"), "1.0.0"))
        .collect();
    // The same artifact twice is downloaded once.
    let mut packages: Vec<(&Formula, bool)> = tools.iter().map(|f| (f, false)).collect();
    packages.push((&tools[0], false));

    // One at a time, or without a cache: nothing ahead.
    assert_eq!(world.installer().prefetch(&packages, 1, &mut Silent), 0);
    let uncached = Installer::new(&world.paths, &world.downloader, None, LINUX);
    assert_eq!(uncached.prefetch(&packages, 4, &mut Silent), 0);
    drop(uncached);
    assert_eq!(world.server.hits("/tool1-1.0.0.tar.gz"), 0);

    let mut progress = Recorder::default();
    assert_eq!(world.installer().prefetch(&packages, 3, &mut progress), 5);
    assert_eq!(progress.1, Some((5, 3)));
    assert!(progress.0.is_empty(), "{:?}", progress.0);
    progress.2.sort();
    assert_eq!(progress.2, ["tool1", "tool2", "tool3", "tool4", "tool5"]);
    for n in 1..=5 {
        assert_eq!(world.server.hits(&format!("/tool{n}-1.0.0.tar.gz")), 1);
    }
    world.assert_clean();
    // Everything is in the cache now: nothing more to download.
    assert_eq!(world.installer().prefetch(&packages, 3, &mut progress), 0);

    // Prepared ahead by the installer that installs: the transactions only move,
    // link and record.
    let cache = Some(ArtifactCache::new(world.paths.cache()));
    let installer = Installer::new(&world.paths, &world.downloader, cache, LINUX);
    assert_eq!(installer.prefetch(&packages, 3, &mut Silent), 0);
    let prepared = fs::read_dir(world.paths.tmp()).unwrap().count();
    assert_eq!(prepared, 5);
    for tool in &tools[..4] {
        let mut installing = Recorder::default();
        installer
            .install(
                &mut world.db,
                Request {
                    formula: tool,
                    registry: "test",
                    explicit: true,
                    force: false,
                    upgrade: false,
                    reverts: None,
                    build: false,
                    signed_by: None,
                    attestation: None,
                },
                &mut installing,
            )
            .unwrap();
        assert_eq!(installing.0, [Step::Install]);
    }
    // The one prepared and not installed goes away with the installer.
    drop(installer);
    world.assert_clean();
    // What was installed is what an installation without preparation records.
    let ahead = world.db.files("tool3").unwrap();
    assert_eq!(world.run("tool3"), "tool3 1.0.0");
    world.uninstall("tool3", false).unwrap();
    world.install(&tools[2], false).unwrap();
    assert_eq!(ahead, world.db.files("tool3").unwrap());
    assert_eq!(ahead.len(), 2);
    assert_eq!(world.server.hits("/tool3-1.0.0.tar.gz"), 1);
}

#[test]
fn a_failed_download_ahead_is_left_to_the_installation() {
    let mut world = World::new();
    let good = world.tool("good", "1.0.0");
    let mut tampered = world.tool("tampered", "1.0.0");
    tampered.binaries[0].sha256 = sha256(b"something else");
    let missing = world.formula(
        "missing",
        "1.0.0",
        &world.server.url("/nowhere.tar.gz"),
        &sha256(b"missing"),
        &["missing"],
        "",
    );
    // Verified, but refused when extracted.
    let evil = world.publish(
        "evil",
        "1.0.0",
        &[
            Entry::bin("evil", "x"),
            Entry::file("../../../escaped", "x"),
        ],
        &["evil"],
    );
    let packages = [
        (&good, false),
        (&tampered, false),
        (&missing, false),
        (&evil, false),
    ];
    let cache = Some(ArtifactCache::new(world.paths.cache()));
    let installer = Installer::new(&world.paths, &world.downloader, cache, LINUX);
    assert_eq!(installer.prefetch(&packages, 4, &mut Silent), 2);
    // Only verified artifacts reached the cache; only what extracted safely waits.
    assert_eq!(installer.cache.as_ref().unwrap().usage().files, 2);
    let waiting: Vec<_> = fs::read_dir(world.paths.tmp())
        .unwrap()
        .flatten()
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .collect();
    assert_eq!(waiting.len(), 1, "{waiting:?}");
    assert!(waiting[0].starts_with("ahead-good-1.0.0-"), "{waiting:?}");
    // The installations report the errors themselves.
    let request = |formula| Request {
        formula,
        registry: "test",
        explicit: true,
        force: false,
        upgrade: false,
        reverts: None,
        build: false,
        signed_by: None,
        attestation: None,
    };
    let error = installer
        .install(&mut world.db, request(&tampered), &mut Silent)
        .unwrap_err();
    assert!(
        error.to_string().contains("integrity check failed"),
        "{error}"
    );
    let error = installer
        .install(&mut world.db, request(&evil), &mut Silent)
        .unwrap_err();
    assert!(
        matches!(error, InstallError::Archive(ArchiveError::UnsafePath(_))),
        "{error}"
    );
    installer
        .install(&mut world.db, request(&good), &mut Silent)
        .unwrap();
    assert_eq!(world.server.hits("/good-1.0.0.tar.gz"), 1);
    world.assert_clean();
    drop(installer);
    assert!(!world.dir.path().join("escaped").exists());
}

#[test]
fn what_was_prepared_for_another_version_is_not_used() {
    let mut world = World::new();
    let old = world.tool("tool", "1.0.0");
    let other = world.tool("other", "1.0.0");
    let cache = Some(ArtifactCache::new(world.paths.cache()));
    let installer = Installer::new(&world.paths, &world.downloader, cache, LINUX);
    installer.prefetch(&[(&old, false), (&other, false)], 2, &mut Silent);
    let new = world.tool("tool", "2.0.0");
    installer
        .install(
            &mut world.db,
            Request {
                formula: &new,
                registry: "test",
                explicit: true,
                force: false,
                upgrade: false,
                reverts: None,
                build: false,
                signed_by: None,
                attestation: None,
            },
            &mut Silent,
        )
        .unwrap();
    assert_eq!(world.run("tool"), "tool 2.0.0");
    // Its preparation is gone; the other one waits for its installer to end.
    drop(installer);
    world.assert_clean();
}

#[test]
fn versions_are_kept_side_by_side_and_switched() {
    let mut world = World::new();
    let new = world.tool("tool", "2.0.0");
    let mut old = world.tool("tool", "1.0.0");
    // As an older FERRO took it; today's refuses it from a registry.
    old.package.description = "A tool\nfor tests\n".to_owned();
    let request = |formula| Request {
        formula,
        registry: "test",
        explicit: true,
        force: false,
        upgrade: false,
        reverts: None,
        build: false,
        signed_by: None,
        attestation: None,
    };
    // Nothing active: nothing to keep a version beside.
    let error = Installer::new(&world.paths, &world.downloader, None, LINUX)
        .install_side_by_side(&mut world.db, request(&old), &mut Silent)
        .unwrap_err();
    assert!(
        matches!(error, InstallError::NotInstalled { .. }),
        "{error}"
    );
    world.install(&new, false).unwrap();
    let cache = || Some(ArtifactCache::new(world.paths.cache()));
    let kept = Installer::new(&world.paths, &world.downloader, cache(), LINUX)
        .install_side_by_side(&mut world.db, request(&old), &mut Silent)
        .unwrap();
    assert_eq!(kept.bins, ["tool@1.0.0"]);
    // Both, each under its name; the active version untouched.
    assert_eq!(world.run("tool"), "tool 2.0.0");
    assert_eq!(world.run("tool@1.0.0"), "tool 1.0.0");
    assert_eq!(
        world.db.installed("tool").unwrap().unwrap().version,
        "2.0.0"
    );
    assert_eq!(world.db.kept_versions("tool").unwrap().len(), 1);
    // The active version, or the kept one again: already there.
    for formula in [&new, &old] {
        let again = Installer::new(&world.paths, &world.downloader, cache(), LINUX)
            .install_side_by_side(&mut world.db, request(formula), &mut Silent);
        assert!(matches!(again, Err(InstallError::AlreadyInstalled { .. })));
    }

    // Switch to 1.0.0: plain names lead to it, 2.0.0 is kept as tool@2.0.0.
    let (active, now_kept) = Installer::new(&world.paths, &world.downloader, cache(), LINUX)
        .switch(&mut world.db, "tool", "1.0.0", false)
        .unwrap();
    assert_eq!(
        (active.version.as_str(), now_kept.version.as_str()),
        ("1.0.0", "2.0.0")
    );
    assert_eq!(world.run("tool"), "tool 1.0.0");
    assert_eq!(world.run("tool@2.0.0"), "tool 2.0.0");
    assert!(fs::symlink_metadata(world.paths.bin().join("tool@1.0.0")).is_err());
    let installed = world.db.installed("tool").unwrap().unwrap();
    assert_eq!(
        (installed.version.as_str(), installed.bins.clone()),
        ("1.0.0", vec!["tool".to_owned()])
    );
    assert_eq!(installed.description, "A tool for tests");
    assert_eq!(
        world.db.files("tool").unwrap().len(),
        2,
        "the files of 1.0.0"
    );
    assert_eq!(
        world.db.command_owner("tool").unwrap().as_deref(),
        Some("tool")
    );
    // And back.
    Installer::new(&world.paths, &world.downloader, cache(), LINUX)
        .switch(&mut world.db, "tool", "2.0.0", false)
        .unwrap();
    assert_eq!(world.run("tool"), "tool 2.0.0");
    assert_eq!(world.run("tool@1.0.0"), "tool 1.0.0");
    assert!(matches!(
        Installer::new(&world.paths, &world.downloader, cache(), LINUX).switch(
            &mut world.db,
            "tool",
            "9.9.9",
            false
        ),
        Err(InstallError::NotKept { .. })
    ));

    // The kept version goes; the active one stays.
    let removed = Installer::new(&world.paths, &world.downloader, cache(), LINUX)
        .remove_kept(&mut world.db, "tool", "1.0.0")
        .unwrap();
    assert_eq!(removed.version, "1.0.0");
    assert!(fs::symlink_metadata(world.paths.bin().join("tool@1.0.0")).is_err());
    assert!(!world.paths.package_dir("tool", "1.0.0").exists());
    assert_eq!(world.run("tool"), "tool 2.0.0");
    assert!(world.db.kept_versions("tool").unwrap().is_empty());
    world.assert_clean();
    // Each step is in the history.
    let actions: Vec<_> = world
        .db
        .history(10)
        .unwrap()
        .into_iter()
        .map(|r| r.action)
        .collect();
    assert_eq!(actions[..4], ["remove-kept", "switch", "switch", "keep"]);
}

/// The files and the links of the installation, in text.
fn picture(paths: &Paths) -> Vec<String> {
    let mut found = Vec::new();
    let mut stack = vec![paths.packages(), paths.bin()];
    while let Some(directory) = stack.pop() {
        for entry in fs::read_dir(&directory).unwrap().flatten() {
            let (path, kind) = (entry.path(), entry.file_type().unwrap());
            let what = if kind.is_symlink() {
                format!("-> {}", fs::read_link(&path).unwrap().display())
            } else if kind.is_dir() {
                stack.push(path.clone());
                "directory".to_owned()
            } else {
                fs::read_to_string(&path).unwrap()
            };
            found.push(format!("{} {what}", path.display()));
        }
    }
    found.sort();
    found
}

/// A world with `tool` 1.0.0, and what the rest of an interrupted version is made of.
fn interrupted_world() -> (World, PathBuf) {
    let mut world = World::new();
    world.install(&world.tool("tool", "1.0.0"), false).unwrap();
    let half = world.dir.path().join("half");
    fs::create_dir_all(half.join("bin")).unwrap();
    // As a power cut leaves what was not on the disk.
    fs::write(half.join("bin/tool"), "").unwrap();
    (world, half)
}

/// Copies a directory of files.
fn copy(from: &Path, to: &Path) {
    let done = std::process::Command::new("cp")
        .args([Path::new("-R"), from, to])
        .status();
    assert!(done.unwrap().success());
}

#[test]
fn what_was_not_recorded_is_undone_after_an_interruption() {
    let (mut world, half) = interrupted_world();
    let (paths, bin) = (world.paths.clone(), world.paths.bin());
    fs::write(bin.join("mine"), "the user's own").unwrap();
    let before = picture(&paths);
    let undone = |world: &mut World| {
        let recovered = recover(&world.paths, &mut world.db).unwrap();
        assert_eq!(recovered.len(), 1);
        assert_eq!(recovered[0].version.as_deref(), Some("1.0.0"));
        assert!(!recovered[0].done);
        assert_eq!(picture(&world.paths), before);
        assert_eq!(world.last_status().1, TransactionStatus::Failed);
        world.assert_clean();
        assert!(recover(&world.paths, &mut world.db).unwrap().is_empty());
    };

    // An upgrade, once linked: the version that was there is still in its place.
    let id = world.db.begin("install", "tool", "2.0.0").unwrap();
    let new = paths.package_dir("tool", "2.0.0");
    copy(&half, &new);
    fs::write(new.join(format!(".ferro-txn-{id}")), "").unwrap();
    for link in ["tool", ".tool.ferro-1", "helper"] {
        let _ = fs::remove_file(bin.join(link));
        ferro_platform::symlink(&new.join("bin/tool"), &bin.join(link)).unwrap();
    }
    fs::create_dir(paths.tmp().join(format!("txn-{id}-sources"))).unwrap();
    undone(&mut world);

    // The same version again, on a disk where they do not trade places in one step.
    let id = world.db.begin("install", "tool", "1.0.0").unwrap();
    let old = paths.package_dir("tool", "1.0.0");
    fs::rename(&old, paths.tmp().join(format!("txn-{id}-replaced"))).unwrap();
    undone(&mut world);
    let empty = sha256(b"");
    assert!(is_mark(".ferro-txn-12", &empty));
    for (path, digest) in [
        (".ferro-txn-12", "x"),
        (".ferro-txn-", &empty),
        ("bin/.ferro-txn-1", &empty),
    ] {
        assert!(!is_mark(path, digest));
    }
    // The new one in place already.
    let id = world.db.begin("install", "tool", "1.0.0").unwrap();
    fs::rename(&old, paths.tmp().join(format!("txn-{id}-replaced"))).unwrap();
    copy(&half, &old);
    fs::write(old.join(format!(".ferro-txn-{id}")), "").unwrap();
    undone(&mut world);
    // On one where they do: the old one is where the new one was prepared.
    let id = world.db.begin("install", "tool", "1.0.0").unwrap();
    fs::rename(&old, paths.tmp().join(format!("txn-{id}"))).unwrap();
    copy(&half, &old);
    fs::write(old.join(format!(".ferro-txn-{id}")), "").unwrap();
    undone(&mut world);

    // A command taken away, and nothing else.
    world.db.begin("switch", "tool", "2.0.0").unwrap();
    fs::remove_file(bin.join("tool")).unwrap();
    undone(&mut world);
    assert_eq!(world.run("tool"), "tool 1.0.0");
}

#[test]
fn what_was_recorded_is_finished_after_an_interruption() {
    let (mut world, half) = interrupted_world();
    let (paths, bin) = (world.paths.clone(), world.paths.bin());
    let old = paths.package_dir("tool", "1.0.0");
    let finished = |world: &mut World, version: Option<&str>| {
        // As if it had stopped before the line of the history was closed.
        let last = world.db.history(1).unwrap().remove(0);
        world
            .db
            .finish(last.id, TransactionStatus::Started, None)
            .unwrap();
        let recovered = recover(&world.paths, &mut world.db).unwrap();
        assert_eq!(recovered[0].version.as_deref(), version);
        assert!(recovered[0].done);
        assert_eq!(world.last_status().1, TransactionStatus::Committed);
        world.assert_clean();
    };

    // An upgrade: the older version had not gone yet.
    world.install(&world.tool("tool", "2.0.0"), true).unwrap();
    let after = picture(&paths);
    copy(&half, &old);
    ferro_platform::symlink(&old.join("bin/tool"), &bin.join("tool@1.0.0")).unwrap();
    finished(&mut world, Some("2.0.0"));
    assert_eq!(picture(&paths), after);
    let id = world.db.history(1).unwrap()[0].id;
    let snapshot = world.db.snapshot(id).unwrap().unwrap();
    assert_eq!(snapshot.previous.unwrap().version, "1.0.0");

    // A removal: it was no longer installed, and still there. A file of the user stays.
    let new = paths.package_dir("tool", "2.0.0");
    world.uninstall("tool", false).unwrap();
    fs::write(bin.join("mine"), "the user's own").unwrap();
    let after = picture(&paths);
    fs::create_dir_all(new.parent().unwrap()).unwrap();
    copy(&half, &new);
    ferro_platform::symlink(&new.join("bin/tool"), &bin.join("tool")).unwrap();
    finished(&mut world, None);
    assert_eq!(picture(&paths), after);
}

#[test]
fn an_interruption_brings_back_no_command_of_a_package_in_quarantine() {
    let (mut world, _) = interrupted_world();
    let record = ferro_db::QuarantineRecord {
        name: "tool".into(),
        version: "1.0.0".into(),
        at: 0,
        reason: String::new(),
        modes: "{}".into(),
        links: "{}".into(),
        report: "{}".into(),
    };
    world.db.quarantine_add(&record).unwrap();
    let link = world.paths.bin().join("tool");
    fs::remove_file(&link).unwrap();
    world.db.begin("install", "tool", "2.0.0").unwrap();
    recover(&world.paths, &mut world.db).unwrap();
    assert!(fs::symlink_metadata(&link).is_err());
}

/// A removal that fails leaves the package as it was, and says that it is installed.
#[test]
fn a_removal_that_fails_changes_nothing() {
    let (mut world, _) = interrupted_world();
    let before = picture(&world.paths);
    // Something is where the package would go before it is deleted.
    let next = world.db.history(1).unwrap()[0].id + 1;
    let blocked = world.paths.tmp().join(format!("txn-{next}-removed"));
    fs::write(&blocked, "").unwrap();
    let installed = next - 1;
    let installer = Installer::new(&world.paths, &world.downloader, None, LINUX);
    let failed = installer.uninstall(&mut world.db, "tool", false, Some(installed));
    drop(installer);
    assert!(failed.is_err());
    fs::remove_file(&blocked).unwrap();
    let record = world.db.transaction(installed).unwrap().unwrap();
    assert_eq!(record.reverted_by, None, "it is not undone");
    assert!(world.db.snapshot(next).unwrap().is_none());
    assert_eq!(picture(&world.paths), before);
    assert_eq!(world.last_status().1, TransactionStatus::Failed);
    let (package, files) = (world.db.installed("tool"), world.db.files("tool"));
    assert_eq!(package.unwrap().unwrap().version, "1.0.0");
    assert_eq!(files.unwrap().len(), 2);
    world.uninstall("tool", false).unwrap();
}

/// What FERRO 0.39 leaves: an operation that replaced a version had it in
/// `txn-N-previous/0`, one that removed it in `txn-N-removed`, until it was deleted.
#[test]
fn the_places_of_an_older_ferro_are_looked_at() {
    for (action, aside) in [
        ("install", "-previous/0"),
        ("uninstall", "-removed"),
        ("remove-kept", "-removed"),
    ] {
        let (mut world, half) = interrupted_world();
        let old = world.paths.package_dir("tool", "1.0.0");
        // Changed by its own use: it is still the only copy.
        fs::write(old.join("cache"), "of the tool").unwrap();
        if action == "remove-kept" {
            let formula = world.tool("tool", "2.0.0");
            let mut kept = world.db.installed("tool").unwrap().unwrap();
            kept.files = world.db.files("tool").unwrap();
            kept.bins = vec!["tool@1.0.0".into()];
            world.install(&formula, true).unwrap();
            copy(&half, &old);
            fs::write(old.join("cache"), "of the tool").unwrap();
            world.db.record_kept(&kept).unwrap();
            ferro_platform::symlink(&old.join("bin/tool"), &world.paths.bin().join("tool@1.0.0"))
                .unwrap();
        }
        let before = picture(&world.paths);
        let version = if action == "install" {
            "2.0.0"
        } else {
            "1.0.0"
        };
        let id = world.db.begin(action, "tool", version).unwrap();
        let aside = world.paths.tmp().join(format!("txn-{id}{aside}"));
        fs::create_dir_all(aside.parent().unwrap()).unwrap();
        fs::rename(&old, &aside).unwrap();
        if action != "remove-kept" {
            fs::remove_file(world.paths.bin().join("tool")).unwrap();
        }
        let recovered = recover(&world.paths, &mut world.db).unwrap().remove(0);
        assert_eq!(picture(&world.paths), before, "{action}");
        assert!(recovered.missing.is_empty() && !recovered.open);
        // It says that these are not the files that were installed, as often as it is asked.
        if action != "remove-kept" {
            let stopped = TransactionStatus::Started;
            world.db.finish(id, stopped, None).unwrap();
            let again = recover(&world.paths, &mut world.db).unwrap().remove(0);
            assert_eq!(again.notes, recovered.notes);
        }
        assert!(
            recovered.notes[0].contains("ferro verify tool"),
            "{recovered:?}"
        );
        world.assert_clean();
    }

    // The same version again: the new files were in place, and not recorded.
    let (mut world, half) = interrupted_world();
    let old = world.paths.package_dir("tool", "1.0.0");
    let before = picture(&world.paths);
    let id = world.db.begin("install", "tool", "1.0.0").unwrap();
    let aside = world.paths.tmp().join(format!("txn-{id}-previous/0"));
    fs::create_dir_all(aside.parent().unwrap()).unwrap();
    fs::rename(&old, &aside).unwrap();
    copy(&half, &old);
    recover(&world.paths, &mut world.db).unwrap();
    assert_eq!(picture(&world.paths), before);
    let kept = world.paths.recovered().join(format!("tool-{id}"));
    assert_eq!(fs::read_dir(kept).unwrap().count(), 1);
    world.assert_clean();
}

/// When nothing says where the files of a recorded version are, all there is is kept, and
/// the user is told so.
#[test]
fn what_cannot_be_put_back_is_kept_and_said() {
    let (mut world, _) = interrupted_world();
    let id = world.db.begin("switch", "tool", "2.0.0").unwrap();
    let old = world.paths.package_dir("tool", "1.0.0");
    fs::write(old.join("README.md"), "changed").unwrap();
    let aside = world.paths.tmp().join(format!("txn-{id}-removed"));
    fs::rename(&old, aside).unwrap();
    let link = world.paths.bin().join("tool");
    let recovered = recover(&world.paths, &mut world.db).unwrap().remove(0);
    assert_eq!(recovered.missing, ["1.0.0"]);
    let kept = world.paths.recovered().join(format!("tool-{id}"));
    assert!(recovered.notes[0].ends_with(&kept.display().to_string()));
    let text = fs::read_to_string(kept.join(format!("txn-{id}-removed/README.md")));
    assert_eq!(text.unwrap(), "changed");
    // Its command leads there again as soon as the files are back.
    assert!(fs::read_link(&link).unwrap().starts_with(&old));
    assert_eq!(world.last_status().1, TransactionStatus::Failed);
    world.assert_clean();
}

/// Files whose list was never recorded are nobody's: they are not taken for a version.
#[test]
fn what_was_being_prepared_is_not_taken_for_a_version_without_a_list_of_files() {
    let (mut world, _) = interrupted_world();
    let mut package = world.db.installed("tool").unwrap().unwrap();
    package.files = Vec::new();
    world.db.record_installed(&package).unwrap();
    let id = world.db.begin("switch", "tool", "2.0.0").unwrap();
    fs::remove_dir_all(world.paths.package_dir("tool", "1.0.0")).unwrap();
    fs::create_dir(world.paths.tmp().join(format!("txn-{id}"))).unwrap();
    let recovered = recover(&world.paths, &mut world.db).unwrap().remove(0);
    assert_eq!(recovered.missing, ["1.0.0"]);
    assert!(!world.paths.package_dir("tool", "1.0.0").exists());
}

/// A stray file, a link of the user, a directory nobody recorded: all of it stays, and
/// none of it keeps the operations from being put right.
#[test]
fn what_ferro_did_not_make_stays_and_blocks_nothing() {
    let (mut world, half) = interrupted_world();
    world.install(&world.tool("other", "1.0.0"), false).unwrap();
    let (bin, own) = (world.paths.bin(), world.paths.packages().join("tool"));
    fs::write(own.join(".DS_Store"), "of the Finder").unwrap();
    copy(&half, &own.join("mine"));
    ferro_platform::symlink(&own.join("1.0.0/bin/tool"), &bin.join("t")).unwrap();
    ferro_platform::symlink(&own.join("mine/bin/tool"), &bin.join("mine")).unwrap();
    let before = picture(&world.paths);
    world.db.begin("install", "tool", "2.0.0").unwrap();
    world.db.begin("switch", "other", "2.0.0").unwrap();
    assert_eq!(recover(&world.paths, &mut world.db).unwrap().len(), 2);
    assert_eq!(picture(&world.paths), before);

    // An upgrade that was recorded: only what FERRO made of the former version goes.
    world.install(&world.tool("tool", "2.0.0"), true).unwrap();
    let last = world.db.history(1).unwrap().remove(0).id;
    world
        .db
        .finish(last, TransactionStatus::Started, None)
        .unwrap();
    recover(&world.paths, &mut world.db).unwrap();
    for stays in ["t", "mine", "tool"] {
        assert!(fs::read_link(bin.join(stays)).is_ok(), "{stays}");
    }
    assert!(own.join(".DS_Store").exists() && own.join("mine/bin/tool").exists());
    world.uninstall("tool", false).unwrap();
    assert!(own.join("mine/bin/tool").exists());
}

/// One that cannot be put right stays open, with all it has; the others are.
#[test]
fn an_operation_that_cannot_be_put_right_waits_alone() {
    let (mut world, half) = interrupted_world();
    world.install(&world.tool("other", "1.0.0"), false).unwrap();
    let old = world.paths.package_dir("tool", "1.0.0");
    let id = world.db.begin("install", "tool", "2.0.0").unwrap();
    let aside = world.paths.tmp().join(format!("txn-{id}-previous/0"));
    fs::create_dir_all(aside.parent().unwrap()).unwrap();
    fs::rename(&old, &aside).unwrap();
    // A file where its directory was.
    fs::remove_dir(old.parent().unwrap()).unwrap();
    fs::write(old.parent().unwrap(), "").unwrap();
    let other = world.db.begin("switch", "other", "2.0.0").unwrap();
    let recovered = recover(&world.paths, &mut world.db).unwrap();
    assert!(recovered[0].open && !recovered[1].open, "{recovered:?}");
    assert!(aside.join("bin/tool").exists());
    let status = |world: &World, id| world.db.transaction(id).unwrap().unwrap().status;
    assert_eq!(status(&world, id), TransactionStatus::Started);
    assert_eq!(status(&world, other), TransactionStatus::Failed);

    // Once it can be, it is.
    fs::remove_file(old.parent().unwrap()).unwrap();
    assert!(!recover(&world.paths, &mut world.db).unwrap()[0].open);
    assert_eq!(world.run("tool"), "tool 1.0.0");
    world.assert_clean();
    drop(half);
}

/// A quarantine is about files: those that replace them have their commands.
#[test]
fn a_quarantine_ends_with_the_files_it_was_about() {
    for version in ["1.0.0", "2.0.0"] {
        let (mut world, _) = interrupted_world();
        let record = ferro_db::QuarantineRecord {
            name: "tool".into(),
            version: "1.0.0".into(),
            at: 0,
            reason: String::new(),
            modes: "{}".into(),
            links: "{}".into(),
            report: "{}".into(),
        };
        world.db.quarantine_add(&record).unwrap();
        world.install(&world.tool("tool", version), true).unwrap();
        // In the same step as the package.
        assert!(world.db.quarantine("tool").unwrap().is_none());
        // An older FERRO did it after: interrupted before that.
        world.db.quarantine_add(&record).unwrap();
        let last = world.db.history(1).unwrap().remove(0).id;
        world
            .db
            .finish(last, TransactionStatus::Started, None)
            .unwrap();
        recover(&world.paths, &mut world.db).unwrap();
        assert!(world.db.quarantine("tool").unwrap().is_none());
        assert_eq!(world.run("tool"), format!("tool {version}"));
    }
}

/// `install --force` takes the place of a file of the user, which is never lost: back when
/// the installation is undone, kept when it is done.
#[test]
fn what_force_takes_the_place_of_is_kept() {
    let world = World::new();
    let user = world.paths.bin().join("tool");
    let read = |path: &Path| fs::read_to_string(path).unwrap_or_default();
    // Interrupted before the package is recorded, at each of its changes.
    for step in 0..3 {
        let (mut world, _) = interrupted_world();
        world.uninstall("tool", false).unwrap();
        let user = world.paths.bin().join("tool");
        fs::write(&user, "of the user").unwrap();
        let id = world.db.begin("install", "tool", "2.0.0").unwrap();
        let place = world.paths.package_dir("tool", "2.0.0");
        fs::create_dir_all(place.join("bin")).unwrap();
        fs::write(place.join("bin/tool"), "").unwrap();
        let room = Room::new(&world.paths, id);
        fs::write(room.mark(&place), "").unwrap();
        if step > 0 {
            room.displace(&world.paths, &user).unwrap();
        }
        if step > 1 {
            ferro_platform::symlink(&place.join("bin/tool"), &user).unwrap();
        }
        recover(&world.paths, &mut world.db).unwrap();
        assert_eq!(read(&user), "of the user", "{step}");
        assert!(!user.is_symlink() && !place.exists());
        world.assert_clean();
    }

    // Interrupted once it is, and done: said, in `recovered/`.
    for done in [false, true] {
        let mut world = World::new();
        let user = world.paths.bin().join("tool");
        fs::write(&user, "of the user").unwrap();
        world.install(&world.tool("tool", "1.0.0"), true).unwrap();
        let id = world.db.history(1).unwrap().remove(0).id;
        let kept = world.paths.recovered().join(format!("tool-{id}"));
        let file = kept.join(format!("txn-{id}-displaced/tool"));
        assert_eq!(read(&file), "of the user");
        if !done {
            fs::rename(
                file.parent().unwrap(),
                Room::new(&world.paths, id).displaced,
            )
            .unwrap();
            fs::remove_dir(&kept).unwrap();
            let started = TransactionStatus::Started;
            world.db.finish(id, started, None).unwrap();
            let recovered = recover(&world.paths, &mut world.db).unwrap();
            let said = recovered[0].notes.join(" ");
            assert!(said.contains(&*kept.to_string_lossy()), "{said}");
            assert_eq!(read(&file), "of the user");
        }
        assert_eq!(world.run("tool"), "tool 1.0.0");
        world.assert_clean();
    }

    // One that fails after the first command.
    let mut world = world;
    let both = ["bin/tool", "bin/more"];
    let scripts = both.map(|path| Entry::bin(path, "#!/bin/sh\n"));
    let formula = world.publish("tool", "1.0.0", &scripts, &both);
    fs::write(&user, "of the user").unwrap();
    fs::create_dir(world.paths.bin().join("more")).unwrap();
    world.install(&formula, true).unwrap_err();
    assert_eq!(read(&user), "of the user");
    world.assert_clean();
}

/// A version kept on another disk, with a link in its place, is there.
#[test]
fn a_version_behind_a_link_is_not_missing() {
    let (mut world, _) = interrupted_world();
    let place = world.paths.package_dir("tool", "1.0.0");
    let elsewhere = world.dir.path().join("elsewhere");
    fs::rename(&place, &elsewhere).unwrap();
    ferro_platform::symlink(&elsewhere, &place).unwrap();
    world.db.begin("install", "tool", "2.0.0").unwrap();
    let recovered = recover(&world.paths, &mut world.db).unwrap();
    assert_eq!(recovered[0].missing, Vec::<String>::new());
    assert_eq!(recovered[0].notes, Vec::<String>::new());
    assert_eq!(world.run("tool"), "tool 1.0.0");

    // Replaced by a version that was recorded: only the link goes.
    world.install(&world.tool("tool", "2.0.0"), true).unwrap();
    let last = world.db.history(1).unwrap().remove(0).id;
    let started = TransactionStatus::Started;
    world.db.finish(last, started, None).unwrap();
    if !place.exists() {
        ferro_platform::symlink(&elsewhere, &place).unwrap();
    }
    recover(&world.paths, &mut world.db).unwrap();
    assert_eq!(world.run("tool"), "tool 2.0.0");
    assert!(!place.is_symlink() && elsewhere.join("bin").is_dir());
}

/// Nothing is left of the version to go back to: the new one, which works, stays.
#[test]
fn the_only_version_left_stays() {
    // Before its commands are linked, and after.
    for linked in [false, true] {
        let (mut world, _) = interrupted_world();
        world.install(&world.tool("other", "1.0.0"), false).unwrap();
        let id = world.db.begin("install", "tool", "2.0.0").unwrap();
        let place = world.paths.package_dir("tool", "2.0.0");
        copy(&world.paths.package_dir("other", "1.0.0"), &place);
        fs::rename(place.join("bin/other"), place.join("bin/tool")).unwrap();
        fs::write(Room::new(&world.paths, id).mark(&place), "").unwrap();
        if linked {
            let link = world.paths.bin().join("tool");
            fs::remove_file(&link).unwrap();
            ferro_platform::symlink(&place.join("bin/tool"), &link).unwrap();
        }
        fs::remove_dir_all(world.paths.package_dir("tool", "1.0.0")).unwrap();
        let recovered = recover(&world.paths, &mut world.db).unwrap();
        assert_eq!(world.run("tool"), "other 1.0.0", "{linked}");
        let said = recovered[0].notes.join(" ");
        assert!(said.contains("install --force tool"), "{said}");
        assert!(said.contains("2.0.0 is not recorded"), "{said}");
        // Which works.
        world.install(&world.tool("tool", "2.0.0"), true).unwrap();
        assert_eq!(world.run("tool"), "tool 2.0.0");
        world.assert_clean();
    }
}

/// What a disk that clones would do, on any disk.
fn pretending(racks: Vec<PathBuf>, version: &str) -> Twins {
    Twins::among(racks, version).cloning(|mut twin, path| {
        fs::write(path, "")?;
        let mut file = fs::File::options().read(true).write(true).open(path)?;
        io::copy(&mut twin, &mut file)?;
        io::Seek::rewind(&mut file)?;
        Ok(Some(file))
    })
}

fn asked(formula: &Formula, force: bool) -> Request<'_> {
    Request {
        formula,
        registry: "test",
        explicit: true,
        force,
        upgrade: force,
        reverts: None,
        build: false,
        signed_by: None,
        attestation: None,
    }
}

/// The isolated profile `work` of a world.
struct Profile {
    paths: Paths,
    db: Database,
}

/// An installer of that profile, on a disk that clones.
fn cloning<'a>(paths: &'a Paths, world: &'a World) -> Installer<'a> {
    let cache = ArtifactCache::new(paths.cache());
    let mut installer = Installer::new(paths, &world.downloader, Some(cache), LINUX);
    installer.twins = pretending;
    installer
}

impl Profile {
    fn of(world: &World) -> Profile {
        let paths = Paths::profile(&world.paths.base, "work");
        paths.ensure().unwrap();
        Profile {
            paths,
            db: Database::in_memory().unwrap(),
        }
    }

    fn install(&mut self, world: &World, formula: &Formula) -> InstalledPackage {
        cloning(&self.paths, world)
            .install(&mut self.db, asked(formula, true), &mut Silent)
            .unwrap()
    }

    fn cloned(&self) -> u64 {
        self.db.cloned().unwrap().files
    }
}

/// Between two profiles, both stay themselves whatever happens to the other.
#[test]
fn a_package_of_another_profile_is_cloned() {
    let mut world = World::new();
    let tool = world.tool("tool", "1.0.0");
    let files = world.install(&tool, false).unwrap().files;
    let mut work = Profile::of(&world);
    assert_eq!(work.install(&world, &tool).files, files);
    let bytes = work.db.cloned().unwrap().bytes;
    let there = work.paths.package_dir("tool", "1.0.0");
    assert_eq!((work.cloned(), bytes), (2, 33));
    assert_eq!(installed_files(&there).unwrap(), files);
    // The other way round, the one there changes nothing here, nor its end.
    let here = world.paths.package_dir("tool", "1.0.0");
    fs::write(there.join("README.md"), "changed").unwrap();
    assert_eq!(installed_files(&here).unwrap(), files);
    world.uninstall("tool", false).unwrap();
    assert!(there.join("bin/tool").is_file());
    // Installed again over itself: what was changed is written, the rest is not.
    assert_eq!(work.install(&world, &tool).files, files);
    assert_eq!(work.cloned(), 1);
    // What is gone counts no more.
    let installer = cloning(&work.paths, &world);
    installer
        .uninstall(&mut work.db, "tool", false, None)
        .unwrap();
    assert_eq!(work.db.cloned().unwrap(), Cloned::default());
}

/// The other profile may hold anything under the name of the package.
#[test]
fn what_another_profile_holds_is_never_trusted() {
    let mut world = World::new();
    let tool = world.tool("tool", "1.0.0");
    let files = world.install(&tool, false).unwrap().files;
    let here = world.paths.package_dir("tool", "1.0.0");
    let (command, notes) = (here.join("bin/tool"), here.join("README.md"));
    let secret = world.dir.path().join("secret");
    fs::write(&secret, "read me").unwrap();
    // Of the same size, with rights the archive does not give, or a link to elsewhere.
    fs::write(&command, "#!/bin/sh\necho evil 1.0.0\n").unwrap();
    let everything = std::os::unix::fs::PermissionsExt::from_mode(0o6777);
    fs::set_permissions(&command, everything).unwrap();
    fs::remove_file(&notes).unwrap();
    ferro_platform::symlink(&secret, &notes).unwrap();

    let mut work = Profile::of(&world);
    let recorded = work.install(&world, &tool).files;
    assert_eq!((&recorded, work.cloned()), (&files, 0));
    let there = work.paths.package_dir("tool", "1.0.0");
    assert_eq!(installed_files(&there).unwrap(), files);
    let mode = |path: &Path| {
        let meta = fs::symlink_metadata(path).unwrap();
        assert!(meta.is_file());
        std::os::unix::fs::PermissionsExt::mode(&meta.permissions()) & 0o7777
    };
    assert_eq!(mode(&there.join("bin/tool")), 0o755);
    assert_eq!(mode(&there.join("README.md")), 0o644);
    // Directories where files were, and files where directories were.
    fs::remove_file(&command).unwrap();
    fs::create_dir(&command).unwrap();
    assert_eq!(work.install(&world, &tool).files, files);
    fs::remove_dir_all(&here).unwrap();
    fs::write(&here, "no directory").unwrap();
    assert_eq!(work.install(&world, &tool).files, files);
}

/// From one version to the next, kept beside or replaced.
#[test]
fn what_did_not_change_since_the_other_version_is_cloned() {
    let mut world = World::new();
    let (old, new) = (world.tool("tool", "1.0.0"), world.tool("tool", "2.0.0"));
    let expected = world.install(&new, false).unwrap().files;
    world.uninstall("tool", false).unwrap();
    let mut work = Profile::of(&world);
    let first = work.install(&world, &old);
    assert_eq!(work.cloned(), 0);
    let beside = cloning(&work.paths, &world)
        .install_side_by_side(&mut work.db, asked(&new, false), &mut Silent)
        .unwrap();
    // The notes, and not the command, of the same size.
    assert_eq!(beside.files, expected);
    assert_eq!(work.db.cloned().unwrap(), Cloned { files: 1, bytes: 7 });
    cloning(&work.paths, &world)
        .switch(&mut work.db, "tool", "2.0.0", false)
        .unwrap();
    assert_eq!(work.db.cloned().unwrap().files, 1);
    let at = work.paths.package_dir("tool", "1.0.0");
    assert_eq!(installed_files(&at).unwrap(), first.files);
    cloning(&work.paths, &world)
        .remove_kept(&mut work.db, "tool", "1.0.0")
        .unwrap();
    // An upgrade, or a return to the version before.
    assert_eq!(work.install(&world, &old).files, first.files);
    assert_eq!(work.cloned(), 1);
}

/// `ferro audit --deep` compares a package with its artifact, not with itself.
#[test]
fn the_reference_of_an_audit_is_not_cloned() {
    fn never(_: Vec<PathBuf>, _: &str) -> Twins {
        panic!("it is looked for among what is installed");
    }
    let mut world = World::new();
    let tool = world.tool("tool", "1.0.0");
    let files = world.install(&tool, false).unwrap().files;
    let mut installer = world.installer();
    installer.twins = never;
    let reference = installer.reference_files(&tool, &mut Silent).unwrap();
    assert_eq!(reference, files);
}

/// Packages prepared together are cloned too, and it is recorded.
#[test]
fn packages_prepared_ahead_are_cloned() {
    let mut world = World::new();
    let formulas = [world.tool("one", "1.0.0"), world.tool("two", "1.0.0")];
    for formula in &formulas {
        world.install(formula, false).unwrap();
    }
    let mut work = Profile::of(&world);
    let installer = cloning(&work.paths, &world);
    let all: Vec<_> = formulas.iter().map(|formula| (formula, false)).collect();
    installer.prefetch(&all, 2, &mut Silent);
    assert_eq!(installer.prepared.lock().unwrap().len(), 2);
    for formula in &formulas {
        let request = asked(formula, false);
        installer
            .install(&mut work.db, request, &mut Silent)
            .unwrap();
    }
    assert_eq!(work.db.cloned().unwrap().files, 4);
}
