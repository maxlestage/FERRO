//! `ferro formula check` and `verify --run`, with programs that behave and others that do
//! not.

use std::path::{Path, PathBuf};
use std::time::Duration;

use ferro_build::Isolation;
use ferro_testkit::{Entry, TempDir, TestServer, sha256, tar_gz, tool_formula};

use super::*;

/// A registry being written, and the FERRO of its maintainer.
struct World {
    dir: TempDir,
    server: TestServer,
}

/// The header of a program for a system and a processor: ELF or Mach-O.
fn program(os: &str, arch: &str) -> Vec<u8> {
    let mut header = vec![0; 64];
    if os == "macos" {
        header[..4].copy_from_slice(&[0xcf, 0xfa, 0xed, 0xfe]);
        let cpu: u32 = match arch {
            "aarch64" => 0x0100_000c,
            _ => 0x0100_0007,
        };
        header[4..8].copy_from_slice(&cpu.to_le_bytes());
    } else {
        header[..7].copy_from_slice(b"\x7fELF\x02\x01\x01");
        header[18] = if arch == "aarch64" { 183 } else { 62 };
    }
    header
}

impl World {
    fn new() -> World {
        World {
            dir: TempDir::new("check"),
            server: TestServer::start(),
        }
    }

    fn paths(&self) -> Paths {
        let machine = self.dir.path().join("etc/ferro/policy.toml");
        Paths::at(self.dir.path().join("ferro")).with_machine_policy(machine)
    }

    fn ferro(&self) -> Ferro {
        Ferro::open(self.paths()).unwrap()
    }

    fn registry(&self) -> PathBuf {
        self.dir.path().join("registry")
    }

    /// Writes the formula of `name` 1.0.0, whose program is `script` (a shell script) and
    /// whose test commands are `commands`.
    fn write(&self, name: &str, script: &str, needs: &[&str], commands: &[&str]) -> PathBuf {
        let archive = tar_gz(&[Entry::bin(
            &format!("{name}-1.0.0/bin/{name}"),
            &format!("#!/bin/sh\n{script}\n"),
        )]);
        let url = self
            .server
            .serve(&format!("/{name}.tar.gz"), archive.clone());
        let formula = tool_formula(name, "1.0.0", &url, &sha256(&archive), needs);
        self.write_text(
            name,
            &format!("{formula}\n[test]\ncommands = {commands:?}\n"),
        )
    }

    fn write_text(&self, name: &str, text: &str) -> PathBuf {
        let directory = self.registry().join("formulas").join(name);
        std::fs::create_dir_all(&directory).unwrap();
        let file = directory.join(format!("{name}.toml"));
        std::fs::write(&file, text).unwrap();
        file
    }

    fn check(&self, options: &CheckOptions) -> Vec<FormulaCheck> {
        self.ferro()
            .check_formulas(&[self.registry()], options, &mut Silent)
            .unwrap()
    }

    /// Nothing of the check is left, and nothing was installed nor written in the history.
    fn is_as_it_was(&self) {
        let ferro = self.ferro();
        assert!(ferro.list().unwrap().is_empty());
        assert!(ferro.history(10).unwrap().is_empty());
        for directory in [
            self.paths().tmp(),
            self.paths().packages(),
            self.paths().bin(),
        ] {
            let left: Vec<_> = std::fs::read_dir(&directory).unwrap().collect();
            assert!(left.is_empty(), "{left:?}");
        }
    }
}

fn deep() -> CheckOptions {
    CheckOptions {
        deep: true,
        ..CheckOptions::default()
    }
}

/// Where FERRO cannot isolate, the tests accept it, as a user would.
fn run() -> CheckOptions {
    CheckOptions {
        run: true,
        trying: Trying {
            without_isolation: Isolation::detect().is_err(),
            limit: Duration::from_secs(20),
        },
        ..deep()
    }
}

fn of<'a>(checks: &'a [FormulaCheck], name: &str) -> &'a FormulaCheck {
    let mut found = checks.iter();
    let found = found.find(|check| check.file.contains(&format!("/{name}/")));
    found.unwrap_or_else(|| panic!("no {name}"))
}

/// What is tried is not kept: no policy is asked, neither the one that is followed nor the one of
/// the machine, whose copy stays what it is.
#[test]
fn a_formula_is_tried_whatever_the_policies() {
    let world = World::new();
    world.write("good", "echo good", &[], &["good"]);
    world.is_as_it_was();
    let machine = world.paths().machine_policy.unwrap();
    std::fs::create_dir_all(machine.parent().unwrap()).unwrap();
    let rules = "[packages]\ndeny = [\"*\"]\n";
    for text in [rules, "[future]\n"] {
        std::fs::write(&machine, text).unwrap();
        std::fs::write(world.paths().policy_file(), text).unwrap();
        let followed = world.paths().followed_policy().unwrap();
        std::fs::create_dir_all(followed.parent().unwrap()).unwrap();
        std::fs::write(&followed, "nobody knows what it allows").unwrap();
        let checks = world.check(&run());
        assert!(of(&checks, "good").valid, "{checks:?}");
        assert!(followed.exists());
        let copy = std::fs::read_to_string(world.paths().machine_policy_copy());
        assert_eq!(copy.unwrap(), rules);
    }
}

#[test]
fn a_whole_registry_is_checked_and_every_problem_said() {
    let world = World::new();
    world.write("good", "echo good", &[], &["good"]);
    world.write_text("broken", "schema = 1\n[package\n");
    let moved = std::fs::read_to_string(world.write("moved", "", &[], &[])).unwrap();
    world.write_text(
        "other",
        &moved.replace("version = \"1.0.0\"", "version = \"0.9.0\""),
    );
    // Two files of the same version; one that is withdrawn too; a withdrawal that does not
    // read; one put where nothing reads it.
    let good = std::fs::read_to_string(world.write("twice", "", &[], &[])).unwrap();
    let formulas = world.registry().join("formulas");
    std::fs::write(formulas.join("twice/twice-1.0.0.toml"), good).unwrap();
    world.write("gone", "", &[], &[]);
    let withdrawal = |name: &str| {
        format!(
            "schema = 1\nname = \"{name}\"\nversion = \"1.0.0\"\ndate = \"2026-12-23\"\nseverity = \"broken\"\nreason = \"it crashes\"\n"
        )
    };
    std::fs::write(formulas.join("gone/1.0.0.withdrawn"), withdrawal("gone")).unwrap();
    std::fs::create_dir(formulas.join("older")).unwrap();
    std::fs::write(formulas.join("older/1.0.0.withdrawn"), withdrawal("older")).unwrap();
    std::fs::write(formulas.join("older/2.0.0.withdrawn"), withdrawal("older")).unwrap();
    std::fs::copy(formulas.join("good/good.toml"), formulas.join("good.toml")).unwrap();
    // Of a later FERRO, and of no one.
    std::fs::write(formulas.join("REGISTRY.toml"), "schema = 1\n").unwrap();
    std::fs::write(formulas.join("good/README.md"), "read me").unwrap();

    let checks = world.check(&CheckOptions::default());
    let said = |file: &str| {
        let mut found = checks.iter();
        let check = found.find(|check| check.file.ends_with(file)).unwrap();
        assert_eq!(check.valid, check.problems.is_empty(), "{check:?}");
        check.problems.join("; ")
    };
    assert_eq!(checks.len(), 11, "{checks:#?}");
    for good in [
        "good/good.toml",
        "moved/moved.toml",
        "older/1.0.0.withdrawn",
    ] {
        assert_eq!(said(good), "");
    }
    assert!(said("broken/broken.toml").contains("is not a valid formula"));
    assert!(said("twice/twice.toml").contains("only one of them would be used"));
    assert!(said("gone/gone.toml").contains("is withdrawn by formulas/gone/1.0.0.withdrawn"));
    assert!(said("older/2.0.0.withdrawn").contains("is written in formulas/older/1.0.0.withdrawn"));
    assert!(said("formulas/good.toml").contains("is not read there"));
    // Used for now, and said.
    let other = of(&checks, "other");
    let misplaced = &other.notes[0];
    assert!(other.valid && misplaced.contains("belongs in formulas/moved/"));
    // The same for the directory of formulas, or that of a package.
    let mut ferro = world.ferro();
    let mut count = |directory: PathBuf| {
        let options = CheckOptions::default();
        let checks = ferro.check_formulas(&[directory], &options, &mut Silent);
        checks.unwrap().len()
    };
    assert_eq!(count(formulas.clone()), 11);
    assert_eq!(count(formulas.join("older")), 2);
    // Nothing to check is not a registry in order.
    let empty = world.dir.path().join("empty");
    std::fs::create_dir(&empty).unwrap();
    let options = CheckOptions::default();
    let checks = ferro
        .check_formulas(&[empty], &options, &mut Silent)
        .unwrap();
    assert!(checks[0].problems[0].contains("there is no formula in it"));
}

#[test]
fn a_registry_that_follows_the_rules_is_held_to_them() {
    let world = World::new();
    world.write("tool", "", &[], &["tool"]);
    let strict = CheckOptions {
        strict: true,
        ..CheckOptions::default()
    };
    assert!(world.check(&CheckOptions::default())[0].valid);
    let asked = world.check(&strict);
    assert!(
        asked[0]
            .problems
            .contains(&"no package.repository".to_owned()),
        "{asked:?}"
    );
    // It says so itself.
    let settings = world.registry().join("registry.toml");
    std::fs::write(&settings, "rules = \"strict\"\n").unwrap();
    assert_eq!(world.check(&CheckOptions::default()), asked);
    // What cannot be read asks for something nobody checks.
    std::fs::write(&settings, "rules = \"sctrict\"\n").unwrap();
    let checks = world.check(&CheckOptions::default());
    assert!(
        !checks[0].valid && checks[0].file.ends_with("registry.toml"),
        "{checks:?}"
    );
}

#[test]
fn what_a_formula_gives_is_downloaded_and_compared() {
    let world = World::new();
    world.write("good", "echo good", &[], &["good"]);
    let changed = world.write("changed", "echo changed", &[], &[]);
    world.server.serve("/changed.tar.gz", "something else");
    let missing = world.write("missing", "", &[], &[]);
    let text = std::fs::read_to_string(&missing).unwrap();
    std::fs::write(
        &missing,
        text.replace("bin = [\"bin/missing\"]", "bin = [\"bin/absent\"]"),
    )
    .unwrap();
    // One address of four gives nothing.
    let gone = world.write("gone", "", &[], &[]);
    let text = std::fs::read_to_string(&gone).unwrap();
    std::fs::write(&gone, text.replacen("/gone.tar.gz", "/nowhere.tar.gz", 1)).unwrap();
    // The Mac files are those of the other processor.
    let mut swapped = String::from(
        "schema = 1\n[package]\nname = \"swapped\"\nversion = \"1.0.0\"\ndescription = \"A tool\"\n[platform]\nos = [\"macos\", \"linux\"]\narch = [\"x86_64\", \"aarch64\"]\n[install]\nbin = [\"bin/swapped\"]\n",
    );
    for (os, arch, holds) in [
        ("macos", "x86_64", "aarch64"),
        ("macos", "aarch64", "x86_64"),
        ("linux", "x86_64", "x86_64"),
        ("linux", "aarch64", "aarch64"),
    ] {
        let program = program(os, holds);
        let digest = sha256(&program);
        let url = world
            .server
            .serve(&format!("/swapped-{os}-{arch}"), program);
        swapped.push_str(&format!(
            "[[binary]]\nos = \"{os}\"\narch = \"{arch}\"\nurl = \"{url}\"\nsha256 = \"{digest}\"\nformat = \"binary\"\n"
        ));
    }
    world.write_text("swapped", &swapped);

    // By its text alone, everything is in order.
    assert!(
        world
            .check(&CheckOptions::default())
            .iter()
            .all(|check| check.valid)
    );
    let checks = world.check(&deep());
    let problems = |name: &str| of(&checks, name).problems.clone();
    assert_eq!(problems("good"), [""; 0]);
    // The four platforms have the same address here: it is asked once.
    assert_eq!(of(&checks, "good").artifacts[0].platforms.len(), 4);
    assert_eq!(world.server.hits("/good.tar.gz"), 1);
    let said = problems("changed");
    assert!(
        said.len() == 1 && said[0].contains("is not, or is no longer"),
        "{said:?}"
    );
    assert!(said[0].contains(&sha256(b"something else")), "{said:?}");
    assert!(
        problems("missing")[0].contains("absent"),
        "{:?}",
        problems("missing")
    );
    let said = problems("gone");
    assert!(said.len() == 1 && said[0].contains("404"), "{said:?}");
    let said = problems("swapped").join("\n");
    assert!(
        said.contains("for macos x86_64") && said.contains("for macos aarch64"),
        "{said}"
    );
    assert!(
        said.contains("made for macOS ARM64") && !said.contains("for linux"),
        "{said}"
    );
    world.is_as_it_was();
    // Nothing is kept either.
    let kept = ArtifactCache::new(world.paths().cache()).entries();
    assert!(kept.is_empty() && changed.exists());
}

/// A real package of npm, and its real attestations.
#[test]
fn a_false_attestation_and_one_that_is_not_there_are_problems() {
    let package = include_bytes!("../../ferro-attest/tests/fixtures/sigstore-5.0.1.tgz");
    let attestations = include_str!("../../ferro-attest/tests/fixtures/npm-sigstore-5.0.1.json");
    let world = World::new();
    let url = world.server.serve("/sigstore-5.0.1.tgz", package.to_vec());
    for (name, repository, served) in [
        ("true", "sigstore/sigstore-js", Some(attestations)),
        ("false", "someone/else", Some(attestations)),
        ("none", "sigstore/sigstore-js", None),
    ] {
        let place = format!("/{name}.json");
        if let Some(served) = served {
            world.server.serve(&place, served);
        }
        let place = world.server.url(&place);
        let mut text = format!(
            "schema = 1\n[package]\nname = \"{name}\"\nversion = \"5.0.1\"\ndescription = \"A tool\"\nrepository = \"https://github.com/{repository}\"\n[platform]\nos = [\"macos\", \"linux\"]\narch = [\"x86_64\", \"aarch64\"]\n[install]\nbin = [\"dist/index.js\"]\n"
        );
        for platform in Platform::ALL {
            text.push_str(&format!(
                "[[binary]]\nos = \"{}\"\narch = \"{}\"\nurl = \"{url}\"\nsha256 = \"{}\"\nstrip_components = 1\nattestation = \"{place}\"\n",
                platform.os,
                platform.arch,
                sha256(package)
            ));
        }
        world.write_text(name, &text);
    }
    // One at a time: what was fetched for an artifact is kept, by its SHA-256.
    let mut said = Vec::new();
    for name in ["true", "false", "none"] {
        let file = world
            .registry()
            .join(format!("formulas/{name}/{name}.toml"));
        let _ = std::fs::remove_dir_all(world.paths().cache());
        let mut checks = (world.ferro())
            .check_formulas(&[file], &deep(), &mut Silent)
            .unwrap();
        said.push(checks.remove(0));
    }
    let [good, bad, none] = &said[..] else {
        panic!()
    };
    assert!(good.valid, "{good:?}");
    let attested = good.artifacts[0].attested.as_deref().unwrap();
    assert!(attested.contains("sigstore/sigstore-js"), "{attested}");
    assert!(
        bad.problems[0].contains("not in https://github.com/someone/else"),
        "{bad:?}"
    );
    assert!(
        none.problems[0].contains("which the formula names"),
        "{none:?}"
    );
}

#[test]
fn test_commands_are_run_in_a_home_that_is_thrown_away() {
    let world = World::new();
    // A comma, quotes, what another package gives, and a home of its own to write in.
    world.write(
        "good",
        "library && echo \"$1|$2\" && echo x > \"$HOME/x\" && ls \"$HOME\"",
        &["library"],
        &["good a,b 'c, d'", "good --version"],
    );
    world.write("library", "echo from the library", &[], &["library"]);
    world.write(
        "fails",
        "echo this went wrong; exit 3",
        &[],
        &["fails", "fails again"],
    );
    // The system has it, and the shell too.
    world.write("other", "echo other", &[], &["env", "test -d /", "/bin/ls"]);
    world.write("none", "echo none", &[], &[]);
    let checks = world.check(&run());
    let tests = |name: &str| of(&checks, name).tests.clone().unwrap();
    let good = tests("good");
    assert!(of(&checks, "good").valid, "{good:?}");
    let commands: Vec<&str> = good.tests.iter().map(|t| t.command.as_str()).collect();
    assert_eq!(commands, ["good a,b 'c, d'", "good --version"]);
    assert_eq!(good.tests[0].said, "from the library");
    assert_eq!(
        of(&checks, "fails").problems,
        [
            "`fails`: it ended with code 3: this went wrong",
            "`fails again`: it ended with code 3: this went wrong"
        ]
    );
    let other = &of(&checks, "other").problems;
    assert_eq!(other.len(), 3, "{other:?}");
    for (problem, first) in other.iter().zip(["env", "test", "/bin/ls"]) {
        assert!(problem.contains(&format!("`{first}` is not a command of the package")));
    }
    let none = tests("none").not_run.unwrap();
    assert!(
        of(&checks, "none").valid && none.contains("no test command"),
        "{none}"
    );
    world.is_as_it_was();
}

/// What each argument of a command is, seen by the program.
#[test]
fn a_command_is_given_to_the_shell_as_it_is_written() {
    let world = World::new();
    let shows = "for argument; do echo \"[$argument]\"; done | tr '\\n' ' '";
    world.write("tool", shows, &[], &["tool a,b 'c, d' \"e f\" | cat"]);
    let checks = world.check(&run());
    let tests = checks[0].tests.as_ref().unwrap();
    assert_eq!(tests.tests[0].said, "[a,b] [c, d] [e f]", "{checks:?}");
}

#[test]
fn a_command_that_never_ends_is_ended() {
    let world = World::new();
    world.write("hangs", "echo started; sleep 300", &[], &["hangs"]);
    let options = run();
    let options = CheckOptions {
        trying: Trying {
            limit: Duration::from_secs(1),
            ..options.trying
        },
        ..options
    };
    let started = std::time::Instant::now();
    let checks = world.check(&options);
    assert!(started.elapsed() < Duration::from_secs(60));
    assert_eq!(
        checks[0].problems,
        ["`hangs`: still running after 1 seconds: it was ended: started"]
    );
    world.is_as_it_was();
}

#[test]
fn a_command_reaches_neither_the_network_nor_the_files_of_the_user() {
    if let Err(reason) = Isolation::detect() {
        eprintln!("no isolation on this system ({reason}): test skipped");
        return;
    }
    let world = World::new();
    let answers = world.server.serve("/told", "told");
    world.write(
        "calls",
        &format!("curl --fail --silent --show-error --max-time 5 {answers}"),
        &[],
        &["calls"],
    );
    let (outside, secret) = (
        world.dir.path().join("outside"),
        world.dir.path().join("secret"),
    );
    std::fs::write(&secret, "secret").unwrap();
    world.write(
        "writes",
        &format!("echo x > '{}'; echo x > /usr/outside", outside.display()),
        &[],
        &["writes"],
    );
    world.write(
        "reads",
        &format!("cat '{}'", secret.display()),
        &[],
        &["reads"],
    );
    // Its own files are not to be changed either.
    world.write("changes", "echo x >> \"$0\"", &[], &["changes"]);
    let checks = world.check(&run());
    for name in ["calls", "writes", "reads", "changes"] {
        assert_eq!(of(&checks, name).problems.len(), 1, "{checks:#?}");
    }
    assert_eq!(world.server.hits("/told"), 0);
    assert!(!outside.exists());
    world.is_as_it_was();
}

/// Without isolation, nothing is downloaded nor run until the user accepts it.
#[test]
fn without_isolation_nothing_runs_unless_it_is_accepted() {
    let world = World::new();
    world.write("tool", "echo tool", &[], &["tool"]);
    let asked = |without_isolation| CheckOptions {
        trying: Trying {
            without_isolation,
            ..Trying::default()
        },
        ..run()
    };
    let mut ferro = world.ferro();
    let mut check =
        |options: &CheckOptions| ferro.check_formulas(&[world.registry()], options, &mut Silent);
    if Isolation::detect().is_ok() {
        assert!(check(&asked(false)).unwrap()[0].valid);
    } else {
        let error = check(&asked(false)).unwrap_err().to_string();
        assert!(error.contains("--allow-no-isolation"), "{error}");
        assert_eq!(world.server.hits("/tool.tar.gz"), 0);
    }
    assert!(check(&asked(true)).unwrap()[0].valid);
}

#[test]
fn what_needs_a_build_is_built_only_when_it_is_asked() {
    let world = World::new();
    let makefile = "all:\n\tmkdir -p out\n\tprintf '#!/bin/sh\\necho built\\n' > out/made\n\tchmod +x out/made\n";
    let made = |name: &str, makefile: &str| {
        let file = ferro_testkit::publish_source(
            &world.server,
            &world.registry(),
            (name, "1.0.0"),
            &[(Entry::file("Makefile", makefile), 0)],
            "system = \"make\"",
            &["out/made"],
        );
        let text = std::fs::read_to_string(&file).unwrap();
        let text = text.replace(&format!("bin = [\"{name}\"]"), "bin = [\"made\"]");
        std::fs::write(&file, format!("{text}\n[test]\ncommands = [\"made\"]\n")).unwrap();
    };
    made("made", makefile);
    made("unmade", "all:\n\techo this does not build; exit 1\n");
    let checks = world.check(&run());
    let why = of(&checks, "made").tests.as_ref().unwrap().not_run.clone();
    assert!(
        of(&checks, "made").valid && why.unwrap().contains("--build"),
        "{checks:?}"
    );
    if ferro_build::tool_version("make", "--version").is_none() {
        return;
    }
    let checks = world.check(&CheckOptions {
        build: true,
        ..run()
    });
    let made = of(&checks, "made");
    assert_eq!(
        made.tests.as_ref().unwrap().tests[0].said,
        "built",
        "{made:?}"
    );
    // Its sources were downloaded once: twice in all, with the check before.
    assert_eq!(world.server.hits("/made-1.0.0-src.tar.gz"), 2);
    // The log outlives the home it was made in.
    let said = &of(&checks, "unmade").problems[0];
    let log = said.rsplit(' ').next().unwrap();
    let log = std::fs::read_to_string(log).unwrap_or_else(|e| panic!("{said}: {e}"));
    assert!(log.contains("this does not build"), "{log}");
    world.is_as_it_was();
}

/// By its directory, or its address: what it has already is not looked at again.
#[test]
fn what_another_registry_has_is_not_downloaded_again() {
    let world = World::new();
    let same = world.write("same", "echo same", &[], &["same"]);
    let changed = world.write("changed", "echo changed", &[], &["changed"]);
    let published = world.dir.path().join("published");
    let archived: Vec<Entry> = [(&same, "same"), (&changed, "changed")]
        .map(|(file, name)| {
            let text = std::fs::read_to_string(file).unwrap();
            let path = format!("formulas/{name}/{name}.toml");
            let to = published.join(&path);
            std::fs::create_dir_all(to.parent().unwrap()).unwrap();
            std::fs::write(to, &text).unwrap();
            Entry::file(&path, &text)
        })
        .to_vec();
    let address = world.server.serve("/registry.tar.gz", tar_gz(&archived));
    let text = std::fs::read_to_string(&changed).unwrap();
    std::fs::write(&changed, text.replace("The changed tool", "Another text")).unwrap();
    world.server.serve("/same.tar.gz", "never asked for");
    for (times, against) in [published.display().to_string(), address]
        .into_iter()
        .enumerate()
    {
        let checks = world.check(&CheckOptions {
            against: Some(against),
            ..run()
        });
        let same = of(&checks, "same");
        assert!(
            same.valid && same.unchanged && same.tests.is_none(),
            "{same:?}"
        );
        let changed = of(&checks, "changed");
        assert!(changed.valid && !changed.unchanged && changed.tests.is_some());
        assert_eq!(world.server.hits("/same.tar.gz"), 0);
        assert_eq!(world.server.hits("/changed.tar.gz"), times + 1);
        world.is_as_it_was();
    }
    let nowhere = CheckOptions {
        against: Some(world.dir.path().display().to_string()),
        ..deep()
    };
    let refused = world.ferro();
    let refused = { refused }.check_formulas(&[world.registry()], &nowhere, &mut Silent);
    assert!(matches!(refused, Err(Error::NotARegistry { .. })));
}

/// What a formula needs is found where those who add its registry would find it.
#[test]
fn a_dependency_the_registry_does_not_have_is_said() {
    let world = World::new();
    world.write("tool", "echo tool", &["nowhere"], &["tool"]);
    let checks = world.check(&run());
    let said = &checks[0].problems[0];
    assert!(
        said.contains("cannot be installed") && said.contains("nowhere"),
        "{said}"
    );
}

// ----- ferro verify --run ---------------------------------------------------------------

fn publish(world: &World, name: &str, script: &str, commands: &[&str]) {
    let file = world.write(name, script, &[], commands);
    let to = world.paths().registries().join("test/formulas").join(name);
    std::fs::create_dir_all(&to).unwrap();
    std::fs::rename(file, to.join("formula.toml")).unwrap();
}

fn verify(ferro: &mut Ferro, names: &[&str]) -> Vec<PackageTests> {
    let names: Vec<String> = names.iter().map(|&name| name.to_owned()).collect();
    let report = ferro.verify(&names, false, &mut Silent).unwrap();
    ferro.verify_tests(&names, &report, run().trying).unwrap()
}

#[test]
fn the_commands_of_installed_packages_are_run() {
    let world = World::new();
    publish(&world, "first", "echo first $1", &["first a,b", "first c"]);
    publish(&world, "second", "echo oops; exit 1", &["second"]);
    publish(&world, "third", "echo third", &[]);
    publish(&world, "touched", "echo touched", &["touched"]);
    // Through a link, as where /home is one: the commands lead there by that name.
    let link = world.dir.path().join("link");
    std::fs::create_dir(world.dir.path().join("real")).unwrap();
    std::os::unix::fs::symlink(world.dir.path().join("real"), &link).unwrap();
    let paths = Paths::at(link.join("ferro"));
    paths.ensure().unwrap();
    let registries = world.paths().registries();
    std::fs::remove_dir(paths.registries()).unwrap();
    std::os::unix::fs::symlink(registries, paths.registries()).unwrap();
    let mut ferro = Ferro::open(paths.clone()).unwrap();
    let names = ["first", "second", "third", "touched"];
    let targets: Vec<Target> = names.map(|n| Target::parse(n).unwrap()).to_vec();
    let plan = ferro
        .plan_install(&targets, InstallOptions::default())
        .unwrap();
    ferro.install(&plan, &mut Silent).unwrap();
    let ran = world.dir.path().join("ran");
    let changed = format!("#!/bin/sh\necho x > '{}'\n", ran.display());
    std::fs::write(
        paths.package_dir("touched", "1.0.0").join("bin/touched"),
        changed,
    )
    .unwrap();

    let all = verify(&mut ferro, &[]);
    let of = |name: &str| all.iter().find(|tests| tests.name == name).unwrap();
    assert_eq!(
        all.iter().map(|t| t.name.as_str()).collect::<Vec<_>>(),
        names
    );
    let first = of("first");
    assert!(first.passed(), "{first:?}");
    let said: Vec<&str> = first.tests.iter().map(|test| test.said.as_str()).collect();
    assert_eq!(said, ["first a,b", "first c"]);
    let problem = of("second").tests[0].problem.as_deref();
    assert_eq!(problem, Some("it ended with code 1: oops"));
    assert!(!of("second").passed() && of("third").not_run.is_some());
    // What was changed since is not run.
    assert!(of("touched").tests.is_empty() && !of("touched").passed());
    assert!(
        of("touched")
            .not_run
            .as_deref()
            .unwrap()
            .contains("no longer what was installed")
    );
    // Only those that are named.
    assert_eq!(verify(&mut ferro, &["first"]).len(), 1);
    assert_eq!(std::fs::read_dir(paths.tmp()).unwrap().count(), 0);
}

#[test]
fn a_program_for_another_processor_is_found() {
    let world = World::new();
    let here = ferro_platform::current_platform().unwrap();
    let other = match here.arch.to_string().as_str() {
        "x86_64" => "aarch64",
        _ => "x86_64",
    };
    let wrong = program(&here.os.to_string(), other);
    let url = world.server.serve("/wrong", wrong.clone());
    let text = tool_formula("wrong", "1.0.0", &url, &sha256(&wrong), &[]);
    let text = text.replace("strip_components = 1", "format = \"binary\"");
    let to = world.paths().registries().join("test/formulas/wrong");
    std::fs::create_dir_all(&to).unwrap();
    std::fs::write(to.join("wrong.toml"), text).unwrap();
    let mut ferro = world.ferro();
    let targets = [Target::parse("wrong").unwrap()];
    let plan = ferro
        .plan_install(&targets, InstallOptions::default())
        .unwrap();
    ferro.install(&plan, &mut Silent).unwrap();
    let tests = verify(&mut ferro, &[]);
    assert_eq!(tests[0].programs, 1);
    assert!(!tests[0].passed() && tests[0].foreign[0].contains("`wrong` is made for"));
}

// ----- ferro formula bump, on directories -------------------------------------------------

/// A project whose latest release is 1.6.0, and whose program is `script`.
fn release(world: &World, name: &str, script: &str) {
    let project = format!("/github.com/someone/{name}/releases");
    let page = format!("{project}/tag/v1.6.0");
    world.server.serve(&page, "release page");
    let latest = format!("{project}/latest");
    world.server.redirect(&latest, &world.server.url(&page));
    let archive = tar_gz(&[Entry::bin(
        &format!("{name}-1.6.0/bin/{name}"),
        &format!("#!/bin/sh\n{script}\n"),
    )]);
    let file = format!("{project}/download/v1.6.0/{name}-1.6.0.tar.gz");
    world.server.serve(&file, archive);
}

/// The formula of an older version of it, in `file`.
fn older(world: &World, name: &str, version: &str, file: &str) -> PathBuf {
    let url = format!(
        "https://github.com/someone/{name}/releases/download/v{version}/{name}-{version}.tar.gz"
    );
    let text = tool_formula(name, version, &url, &"0".repeat(64), &[]).replace(
        "license =",
        &format!("repository = \"https://github.com/someone/{name}\"\nlicense ="),
    );
    let written = world.write_text(name, &format!("{text}\n[test]\ncommands = [\"{name}\"]\n"));
    let to = written.with_file_name(file);
    std::fs::rename(&written, &to).unwrap();
    to
}

fn bump(world: &World, paths: &[PathBuf], options: &BumpOptions) -> Vec<Bump> {
    let mirror = world.server.url("");
    let mut told = 0;
    let mut ferro = world.ferro();
    // They would be looked for at the real address.
    ferro.set_config("security.attestations", "off").unwrap();
    let bumps = ferro
        .formula_bumps(paths, options, Some(&mirror), &mut Silent, |_| told += 1)
        .unwrap();
    assert_eq!(told, bumps.len());
    bumps
}

fn statuses(bumps: &[Bump]) -> Vec<(&str, &str)> {
    let mut all: Vec<_> = bumps.iter().map(|b| (b.name.as_str(), b.status)).collect();
    all.sort_unstable();
    all
}

#[test]
fn a_new_version_is_written_beside_the_older_ones() {
    let world = World::new();
    release(&world, "tool", "echo tool 1.6.0");
    release(&world, "single", "echo single 1.6.0");
    let first = older(&world, "tool", "1.4.0", "tool-1.4.0.toml");
    let second = older(&world, "tool", "1.5.0", "tool-1.5.0.toml");
    let single = older(&world, "single", "1.5.0", "single.toml");
    let before = [&first, &second].map(|file| std::fs::read(file).unwrap());
    let broken = world.write_text("broken", "schema = 1\n[package\n");

    let bumps = bump(&world, &[world.registry()], &BumpOptions::default());
    // The one that cannot be read is said, and stops nothing.
    assert_eq!(
        statuses(&bumps),
        [("", "error"), ("single", "updated"), ("tool", "updated")]
    );
    let error = bumps.iter().find(|bump| bump.status == "error").unwrap();
    assert!(error.file == broken.display().to_string() && error.reason.is_some());
    let new = second.with_file_name("tool-1.6.0.toml");
    assert_eq!(
        bumps.iter().find_map(|b| b.written.clone()),
        Some(new.display().to_string())
    );
    let tool = ferro_formula::load(&new).unwrap();
    assert!(tool.package.version == "1.6.0" && tool.binaries[0].url.contains("/v1.6.0/"));
    assert_eq!(
        [&first, &second].map(|file| std::fs::read(file).unwrap()),
        before
    );
    assert_eq!(
        std::fs::read_dir(first.parent().unwrap()).unwrap().count(),
        3
    );
    // A file for all versions is written again.
    assert_eq!(
        ferro_formula::load(&single).unwrap().package.version,
        "1.6.0"
    );
    assert_eq!(
        std::fs::read_dir(single.parent().unwrap()).unwrap().count(),
        1
    );

    let again = bump(&world, &[world.registry()], &BumpOptions::default());
    assert_eq!(
        statuses(&again),
        [("", "error"), ("single", "current"), ("tool", "current")]
    );
    // An older one named itself: said, and nothing is written over what is there.
    let named = bump(
        &world,
        &[first.clone(), new.clone()],
        &BumpOptions::default(),
    );
    assert_eq!(statuses(&named), [("tool", "current"), ("tool", "skipped")]);
    let kept = std::fs::read(&new).unwrap();
    let alone = bump(&world, &[first], &BumpOptions::default());
    assert!(alone[0].status == "skipped" && alone[0].reason.as_ref().unwrap().contains("is there"));
    assert_eq!(std::fs::read(&new).unwrap(), kept);
}

/// What is at the address of a version changed after it was published: never written down
/// in silence.
#[test]
fn the_sha256_of_the_same_version_is_never_corrected() {
    let world = World::new();
    release(&world, "tool", "echo tool");
    let file = older(&world, "tool", "1.6.0", "tool.toml");
    let before = std::fs::read(&file).unwrap();
    let asked = BumpOptions {
        version: Some("1.6.0".to_owned()),
        ..BumpOptions::default()
    };
    for options in [BumpOptions::default(), asked] {
        let bumps = bump(&world, std::slice::from_ref(&file), &options);
        assert_eq!(statuses(&bumps), [("tool", "current")]);
        assert_eq!(std::fs::read(&file).unwrap(), before);
    }
}

#[test]
fn a_new_version_that_fails_its_test_is_not_written() {
    let world = World::new();
    release(&world, "good", "echo good 1.6.0");
    release(&world, "bad", "echo a library is missing; exit 127");
    let good = older(&world, "good", "1.5.0", "good.toml");
    let beside = older(&world, "bad", "1.4.0", "bad-1.4.0.toml");
    let bad = older(&world, "bad", "1.5.0", "bad.toml");
    let before = [&bad, &beside].map(|file| std::fs::read(file).unwrap());
    let options = BumpOptions {
        run: true,
        trying: run().trying,
        ..BumpOptions::default()
    };
    let bumps = bump(&world, &[world.registry()], &options);
    assert_eq!(
        statuses(&bumps),
        [("bad", "failed"), ("good", "updated")],
        "{bumps:?}"
    );
    let failed = bumps.iter().find(|bump| bump.status == "failed").unwrap();
    let reason = failed.reason.as_deref().unwrap();
    assert!(
        reason.contains("1.6.0: `bad`: it ended with code 127: a library is missing"),
        "{reason}"
    );
    assert_eq!(
        [&bad, &beside].map(|file| std::fs::read(file).unwrap()),
        before
    );
    assert_eq!(std::fs::read_dir(bad.parent().unwrap()).unwrap().count(), 2);
    assert_eq!(ferro_formula::load(&good).unwrap().package.version, "1.6.0");
    world.is_as_it_was();
}

/// A formula whose latest release is beside it, or a newer version: neither lost nor written
/// twice.
#[test]
fn a_formula_named_alone_is_bumped_with_the_others_of_its_package_in_view() {
    let world = World::new();
    release(&world, "tool", "echo tool 1.6.0");
    release(&world, "other", "echo other 1.6.0");
    // The latest is there under another name; what is newer is not the latest.
    older(&world, "tool", "1.6.0", "latest-one.toml");
    let first = older(&world, "tool", "1.4.0", "tool.toml");
    older(&world, "other", "1.5.0", "other-1.5.0.toml");
    let second = older(&world, "other", "1.4.0", "other.toml");
    let before = [&first, &second].map(|file| std::fs::read(file).unwrap());
    for (wanted, first_says) in [(None, "is newer"), (Some("1.6.0"), "is there already")] {
        let options = BumpOptions {
            version: wanted.map(str::to_owned),
            ..BumpOptions::default()
        };
        let bumps = bump(&world, std::slice::from_ref(&first), &options);
        let reason = bumps[0].reason.as_deref().unwrap();
        assert!(
            bumps[0].status == "skipped"
                && reason.contains(first_says)
                && reason.contains("latest-one.toml"),
            "{bumps:?}"
        );
    }
    let bumps = bump(
        &world,
        std::slice::from_ref(&second),
        &BumpOptions::default(),
    );
    let reason = bumps[0].reason.as_deref().unwrap();
    assert!(reason.contains("1.5.0 is there"), "{reason}");
    assert_eq!(
        [&first, &second].map(|file| std::fs::read(file).unwrap()),
        before
    );
}

#[test]
fn a_link_never_stands_for_the_formula_it_leads_to() {
    let world = World::new();
    release(&world, "tool", "echo tool 1.6.0");
    let file = older(&world, "tool", "1.4.0", "tool-1.4.0.toml");
    let link = file.with_file_name("latest.toml");
    std::os::unix::fs::symlink("tool-1.4.0.toml", &link).unwrap();
    let before = std::fs::read(&file).unwrap();
    let written = file.with_file_name("tool-1.6.0.toml");
    for given in [world.registry(), link.clone()] {
        let bumps = bump(&world, &[given], &BumpOptions::default());
        assert_eq!(statuses(&bumps), [("tool", "updated")]);
        assert_eq!(std::fs::read(&file).unwrap(), before);
        std::fs::remove_file(&written).unwrap();
    }
    // One of a directory is not followed: what it leads to may be anywhere.
    let elsewhere = world.dir.path().join("elsewhere");
    std::fs::create_dir(&elsewhere).unwrap();
    std::fs::rename(&file, elsewhere.join("tool-1.4.0.toml")).unwrap();
    std::fs::remove_file(&link).unwrap();
    std::os::unix::fs::symlink(elsewhere.join("tool-1.4.0.toml"), &link).unwrap();
    bump(&world, &[world.registry()], &BumpOptions::default());
    assert_eq!(std::fs::read_dir(&elsewhere).unwrap().count(), 1);
    std::fs::rename(elsewhere.join("tool-1.4.0.toml"), &file).unwrap();
    std::fs::remove_file(&link).unwrap();
    std::os::unix::fs::symlink("tool-1.4.0.toml", &link).unwrap();
    // Nor does it hide what is wrong with the file.
    std::fs::write(&file, "schema = 1\n[package\n").unwrap();
    let checks = world.check(&CheckOptions::default());
    let problems: Vec<&String> = checks.iter().flat_map(|check| &check.problems).collect();
    assert_eq!(problems.len(), 2, "{problems:?}");
    assert!(problems[0].contains("is a link") && problems[1].contains("tool-1.4.0.toml"));
}

/// Its new text takes the place of the old one at once: a full disk, or a computer turned
/// off, leaves one of them, whole.
#[test]
fn a_formula_is_replaced_and_never_written_over() {
    let world = World::new();
    release(&world, "tool", "echo tool 1.6.0");
    let file = older(&world, "tool", "1.4.0", "tool.toml");
    let before = std::fs::read(&file).unwrap();
    let same_file = world.dir.path().join("kept");
    std::fs::hard_link(&file, &same_file).unwrap();
    assert_eq!(
        statuses(&bump(
            &world,
            std::slice::from_ref(&file),
            &BumpOptions::default()
        )),
        [("tool", "updated")]
    );
    assert_eq!(std::fs::read(&same_file).unwrap(), before);
    assert_eq!(
        std::fs::read_dir(file.parent().unwrap()).unwrap().count(),
        1
    );
}

/// The same registry is as good on a machine that its formulas are not for.
#[test]
fn what_has_nothing_for_this_machine_is_not_run_and_not_refused() {
    let world = World::new();
    let here = ferro_platform::current_platform().unwrap();
    let file = world.write("tool", "echo tool", &[], &["tool"]);
    world.write("needs", "echo needs", &["tool"], &["needs"]);
    let text = std::fs::read_to_string(&file).unwrap();
    let mine = format!("os = \"{}\"\narch = \"{}\"\n", here.os, here.arch);
    let (before, after) = text.split_once(&format!("[[binary]]\n{mine}")).unwrap();
    let after = &after[after.find("\n[").unwrap()..];
    std::fs::write(&file, format!("{before}{after}")).unwrap();
    for build in [false, true] {
        let checks = world.check(&CheckOptions { build, ..run() });
        for (name, why) in [
            (
                "tool",
                format!("it has neither a binary nor a build for {here}"),
            ),
            (
                "needs",
                format!("it needs tool, which has neither a binary nor a build for {here}"),
            ),
        ] {
            let check = of(&checks, name);
            assert!(check.valid, "{check:?}");
            let said = check.tests.as_ref().unwrap().not_run.clone();
            assert_eq!(said, Some(why));
        }
    }
    world.is_as_it_was();
}

/// By its file, one of a registry is what it is with the others.
#[test]
fn a_file_checked_alone_is_looked_at_in_its_registry() {
    let world = World::new();
    let good = world.write("tool", "", &[], &[]);
    let formulas = world.registry().join("formulas/tool");
    let write = |version: &str, instead: &str| {
        let withdrawal = formulas.join(format!("{version}.withdrawn"));
        let text = format!(
            "schema = 1\nname = \"tool\"\nversion = \"{version}\"\ndate = \"2026-12-23\"\nseverity = \"broken\"\nreason = \"it crashes\"\n{instead}"
        );
        std::fs::write(&withdrawal, text).unwrap();
        withdrawal
    };
    let check = |file: &Path| {
        let mut ferro = world.ferro();
        let options = CheckOptions::default();
        let checks = ferro.check_formulas(&[file.to_path_buf()], &options, &mut Silent);
        checks.unwrap().remove(0).problems
    };
    let withdrawal = write("0.9.0", "instead = \"1.0.0\"\n");
    assert_eq!(check(&withdrawal), [""; 0]);
    write("0.9.0", "instead = \"3.0.0\"\n");
    assert!(check(&withdrawal)[0].contains("no such version of tool"));
    // Two that do not go together: said of the one that is asked about, whichever it is.
    std::fs::remove_file(&withdrawal).unwrap();
    let withdrawal = write("1.0.0", "");
    for file in [&withdrawal, &good] {
        let said = check(file);
        assert!(
            said.len() == 1 && said[0].contains("is withdrawn by"),
            "{said:?}"
        );
    }
    std::fs::remove_file(&withdrawal).unwrap();
    let twin = formulas.join("twin.toml");
    std::fs::copy(&good, &twin).unwrap();
    for (file, start) in [
        (&good, "formulas/tool/tool.toml is"),
        (&twin, "formulas/tool/twin.toml is"),
    ] {
        let said = check(file);
        assert!(said.len() == 1 && said[0].starts_with(start), "{said:?}");
    }
    // Once when both are.
    let checks = world.check(&CheckOptions::default());
    assert_eq!(
        checks
            .iter()
            .map(|check| check.problems.len())
            .sum::<usize>(),
        1
    );
}

/// What `ferro tap sign` refuses, or what those who trust the registry would.
#[test]
fn a_registry_that_cannot_be_signed_or_is_to_sign_again_says_so() {
    let world = World::new();
    let file = world.write("tool", "", &[], &[]);
    let registry = world.registry();
    let key = world.dir.path().join("key");
    crate::generate_key(&key).unwrap();
    let whole = || world.check(&CheckOptions::default());
    let sign = || crate::sign_registry(&registry, &key, 30);
    assert_eq!(whole().len(), 1);
    sign().unwrap();
    assert_eq!(whole().len(), 1);
    // A formula changed since: nothing is wrong with it.
    let text = std::fs::read_to_string(&file).unwrap();
    std::fs::write(&file, format!("# changed\n{text}")).unwrap();
    let checks = whole();
    let about = &checks[0];
    assert!(
        checks.len() == 2 && about.registry && about.valid,
        "{checks:?}"
    );
    assert!(about.file.ends_with("ferro-registry.toml"));
    assert!(
        about.notes[0].contains("formulas/tool/tool.toml was changed since"),
        "{about:?}"
    );
    // Nothing of that for a formula alone.
    let alone = (world.ferro())
        .check_formulas(&[file], &CheckOptions::default(), &mut Silent)
        .unwrap();
    assert_eq!(alone.len(), 1);
    // Delegated, and not signed there yet: with whose command.
    sign().unwrap();
    let team = ferro_security::SecretKey::generate()
        .unwrap()
        .public()
        .to_string();
    let packages = ["tool".to_owned()];
    crate::delegate_registry(&registry, &key, "team", Some(&team), &packages, None, 30).unwrap();
    let said = whole()[0].notes[0].clone();
    assert!(
        said.contains("`ferro tap sign --delegation team`"),
        "{said}"
    );

    // A manifest that does not read keeps it from being signed.
    std::fs::write(registry.join("ferro-registry.toml"), "schema = \n").unwrap();
    assert!(sign().is_err());
    let checks = whole();
    assert!(!checks[0].valid && checks[0].registry, "{checks:?}");
    assert!(checks[0].problems[0].contains("ferro-registry.toml is not valid"));
    std::fs::remove_file(registry.join("ferro-registry.toml")).unwrap();
    std::fs::remove_file(registry.join("ferro-registry.sig")).unwrap();

    // Names that no manifest can have: whoever adds the registry would refuse all of it.
    for name in ["a\\b.toml", "a\\b.md"] {
        let bad = registry.join("formulas/tool").join(name);
        std::fs::write(&bad, "read me").unwrap();
        let error = sign().unwrap_err().to_string();
        assert!(error.contains("cannot have a name with a `\\`"), "{error}");
        let checks = whole();
        let said: Vec<&String> = checks.iter().flat_map(|check| &check.problems).collect();
        assert!(
            said.len() == 1 && said[0].contains("with a `\\`"),
            "{said:?}"
        );
        std::fs::remove_file(bad).unwrap();
    }
    // And a pipe would keep everyone waiting.
    let pipe = registry.join("formulas/tool/pipe.toml");
    let made = std::process::Command::new("mkfifo").arg(&pipe).status();
    if made.is_ok_and(|status| status.success()) {
        assert!(sign().unwrap_err().to_string().contains("not a plain file"));
        let checks = whole();
        let said: Vec<&String> = checks.iter().flat_map(|check| &check.problems).collect();
        assert!(said.len() == 1 && said[0].contains("pipe.toml: it is not a plain file"));
    }
}

/// A registry may be made to be added beside another: nothing is wrong with it, and it is
/// tried with that one when it is named.
#[test]
fn what_another_added_registry_has_is_said_and_can_be_used() {
    let world = World::new();
    publish(&world, "base", "echo base", &["base"]);
    std::fs::remove_dir_all(world.registry()).unwrap();
    let file = world.write("needs", "base", &["base"], &["needs"]);
    let checks = world.check(&run());
    let why = checks[0].tests.as_ref().unwrap().not_run.clone().unwrap();
    assert!(
        checks[0].valid && why.contains("`test` has it here (--with test uses it)"),
        "{why}"
    );
    assert!(
        why.contains("neither this registry nor the official one"),
        "{why}"
    );
    let with = vec!["test".to_owned()];
    let checks = world.check(&CheckOptions {
        with: with.clone(),
        ..run()
    });
    assert_eq!(
        checks[0].tests.as_ref().unwrap().tests[0].said,
        "base",
        "{checks:?}"
    );
    // One that is not there, before anything is downloaded.
    let unknown = CheckOptions {
        with: vec!["nowhere".to_owned()],
        ..run()
    };
    let mut ferro = world.ferro();
    let refused = ferro.check_formulas(&[world.registry()], &unknown, &mut Silent);
    assert!(matches!(refused, Err(Error::UnknownTap(name)) if name == "nowhere"));

    // The same when it is brought to its latest release.
    std::fs::remove_file(file).unwrap();
    release(&world, "needs", "base");
    let file = older(&world, "needs", "1.5.0", "needs.toml");
    let text = std::fs::read_to_string(&file).unwrap();
    std::fs::write(
        &file,
        text.replace("packages = []", "packages = [\"base\"]"),
    )
    .unwrap();
    let before = std::fs::read(&file).unwrap();
    for (with, note) in [(Vec::new(), true), (with, false)] {
        std::fs::write(&file, &before).unwrap();
        let options = BumpOptions {
            run: true,
            with,
            trying: run().trying,
            ..BumpOptions::default()
        };
        let bumps = bump(&world, std::slice::from_ref(&file), &options);
        assert_eq!(statuses(&bumps), [("needs", "updated")], "{bumps:?}");
        assert_eq!(bumps[0].note.is_some(), note, "{bumps:?}");
    }
}

mod health;
mod met;
