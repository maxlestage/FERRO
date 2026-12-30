use ferro_testkit::TempDir;
use serde_json::json;

use super::*;

/// A prefix with a package in it, and what is done to them.
struct Place {
    dir: TempDir,
    prefix: Prefix,
    keg: Keg,
    linux: bool,
}

impl Place {
    fn new(name: &str, version: &str) -> Place {
        let dir = TempDir::new("brew-steps");
        // Characters of patterns, which a prefix may have too.
        let prefix = Prefix::new(&dir.path().join("pre [fix]"));
        let keg = prefix.keg(name, version);
        fs::create_dir_all(&keg.path).unwrap();
        Place {
            dir,
            prefix,
            keg,
            linux: true,
        }
    }

    fn run(&self, steps: Value) -> Result<Vec<String>, StepError> {
        let context = Context {
            user: Some("ada".to_owned()),
            home: Some(self.dir.path().join("home")),
            ..Context::new(&self.prefix, &self.keg, self.linux)
        };
        run(&context, steps.as_array().unwrap())
    }

    fn done(&self, steps: Value) -> Vec<String> {
        self.run(steps).unwrap()
    }

    fn problem(&self, step: Value) -> String {
        self.run(json!([step])).unwrap_err().problem
    }

    fn at(&self, path: &str) -> PathBuf {
        self.prefix.root().join(path)
    }

    fn write(&self, path: &str, content: &str) -> PathBuf {
        let path = self.at(path);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, content).unwrap();
        path
    }

    fn script(&self, path: &str, content: &str) {
        let path = self.write(path, &format!("#!/bin/sh\n{content}\n"));
        fs::set_permissions(path, fs::Permissions::from_mode(0o755)).unwrap();
    }

    fn read(&self, path: &str) -> String {
        fs::read_to_string(self.at(path)).unwrap()
    }

    fn target(&self, path: &str) -> PathBuf {
        fs::read_link(self.at(path)).unwrap()
    }
}

fn mode(path: &Path) -> u32 {
    fs::metadata(path).unwrap().permissions().mode() & 0o7777
}

#[test]
fn what_is_not_known_is_an_error() {
    let place = Place::new("a", "1");
    let steps = json!([
        {"type": "mkdir_p", "path": {"base": "var", "path": "a"}},
        {"type": "launch_rocket", "path": {"path": "/moon"}},
        {"type": "mkdir_p", "path": {"base": "var", "path": "b"}},
    ]);
    let error = place.run(steps.clone()).unwrap_err();
    assert_eq!((error.step, error.kind.as_str()), (1, "launch_rocket"));
    assert!(error.problem.contains("`launch_rocket`"), "{error}");
    assert!(place.at("var/a").is_dir() && !place.at("var/b").exists());
    assert_eq!(check(steps.as_array().unwrap(), true), Err(error));

    let path = json!({"path": "/x"});
    for (step, what) in [
        (
            json!({"type": "mkdir_p", "path": path, "sudo": true}),
            "`sudo`",
        ),
        (
            json!({"type": "mkdir_p", "path": {"path": "x", "base": "moon"}}),
            "`moon`",
        ),
        (
            json!({"type": "mkdir_p", "path": {"path": "/x", "why": "?"}}),
            "`why`",
        ),
        (json!({"type": "configure_php", "fast": true}), "`fast`"),
        (json!({"type": "mkdir_p"}), "`path`"),
        (
            json!({"type": "touch", "path": path, "guards": [{"condition": "if_sunny"}]}),
            "if_sunny",
        ),
        (
            json!({"type": "touch", "path": path, "guards": [{"condition": "on", "value": "bsd"}]}),
            "bsd",
        ),
        (
            json!({"type": "mkdir_p", "path": {"path": "relative"}}),
            "relative",
        ),
        (
            json!({"type": "mkdir_p", "path": {"path": "{{moon}}/x"}}),
            "{{moon}}",
        ),
        (
            json!({"type": "mkdir_p", "path": {"path": "x", "base": "formula_opt_prefix"}}),
            "which package",
        ),
        (
            json!({"type": "bootstrap_pypy", "abi_version": "3.10"}),
            "PyPy 3.10",
        ),
        (json!({"path": path}), "`type`"),
        (json!("mkdir"), "cannot be read"),
    ] {
        let problem = place.problem(step.clone());
        assert!(problem.contains(what), "{step}: {problem}");
        assert!(!problem.contains("expected"), "{problem}");
    }

    // One for another system is not read.
    let other = json!([{"type": "launch_rocket",
        "guards": [{"condition": "on", "value": "macos", "id": "1"}]}]);
    assert!(place.done(other.clone()).is_empty());
    check(other.as_array().unwrap(), true).unwrap();
    check(other.as_array().unwrap(), false).unwrap_err();
}

#[test]
fn templates_and_bases_are_the_directories_of_the_package() {
    let place = Place::new("ruby@4.0", "4.0.12_3");
    let root = place.prefix.root().display().to_string();
    let content = "{{HOMEBREW_PREFIX}} {{HOMEBREW_CELLAR}} {{formula_name}} {{version}} \
        {{version.major}} {{version.major_minor}} {{prefix}} {{opt_prefix}} {{pkgetc}} \
        {{pkgshare}} {{user}} {{frameworks}} {{moon}} {{{name}}} {{ {{";
    place.done(json!([
        {"type": "write", "path": {"base": "etc", "path": "x"}, "content": content},
        {"type": "write", "path": {"base": "etc", "path": "x"}, "content": "not again"},
        {"type": "write", "path": {"path": "~/y"}, "content": "\\:ruby", "overwrite": true},
        {"type": "write", "path": {"base": "etc", "path": "empty"}},
    ]));
    let keg = format!("{root}/Cellar/ruby@4.0/4.0.12_3");
    assert_eq!(
        place.read("etc/x"),
        format!(
            "{root} {root}/Cellar ruby@4.0 4.0.12 4 4.0 {keg} {root}/opt/ruby@4.0 \
             {root}/etc/ruby@4.0 {keg}/share/ruby@4.0 ada {{{{frameworks}}}} {{{{moon}}}} \
             {{ruby@4.0}} {{{{ {{{{"
        )
    );
    assert_eq!(
        fs::read_to_string(place.dir.path().join("home/y")).unwrap(),
        ":ruby"
    );
    assert_eq!(place.read("etc/empty"), "");
}

#[test]
fn a_condition_is_looked_at_once() {
    let place = Place::new("mariadb", "1");
    let guard = |condition: &str, path: &str, id: &str| json!([{"condition": condition, "base": "var", "path": path, "id": id}]);
    let step = |name: &str, guards: Value| json!({"type": "mkdir_p", "path": {"base": "var", "path": name}, "guards": guards});
    place.done(json!([
        step("data", guard("unless_exists", "data", "1")),
        // The same block: its condition is still true.
        step("block", guard("unless_exists", "data", "1")),
        // Another one: no longer.
        step("other", guard("unless_exists", "data", "2")),
        step("found", guard("if_exists", "{no,da}ta", "3")),
        step(
            "mac",
            json!([{"condition": "on", "value": "macos", "id": "4"}])
        ),
        step(
            "linux",
            json!([{"condition": "on", "value": "linux", "id": "4"}])
        ),
        step(
            "both",
            json!([{"condition": "on", "value": "linux"},
                            {"condition": "if_exists", "base": "var", "path": "none"}])
        ),
    ]));
    let there = |name: &str| place.at("var").join(name).exists();
    assert!(there("data") && there("block") && there("found") && there("linux"));
    assert!(!there("other") && !there("mac") && !there("both"));
    // Another run looks again.
    fs::remove_dir(place.at("var/block")).unwrap();
    place.done(json!([step("block", guard("unless_exists", "data", "1"))]));
    assert!(!there("block"));
}

#[test]
fn files_move_and_are_copied() {
    let place = Place::new("nginx", "1");
    place.write("Cellar/nginx/1/libexec/html/index", "hello");
    place.write("etc/ssh/key", "one");
    let backup = json!({"type": "move", "source": {"base": "etc", "path": "ssh/key"},
        "target": {"base": "var", "path": "backup"}});
    place.done(json!([
        {"type": "move", "overwrite": true, "source": {"path": "{{libexec}}/html"},
         "target": {"path": "{{var}}/www"}},
        {"type": "mkdir_p", "path": {"base": "var", "path": "backup"}},
        backup,
    ]));
    assert_eq!(place.read("var/www/index"), "hello");
    assert_eq!(place.read("var/backup/key"), "one");
    // The catalog leaves out `overwrite` when it is false.
    let new = place.write("etc/ssh/key", "two");
    assert!(place.problem(backup).contains("there already"));
    assert!(new.exists() && place.read("var/backup/key") == "one");

    // A tree goes in the directory, over what is there; the files of a package are
    // not writable.
    let npm = "Cellar/nginx/1/libexec/npm";
    let source = place.write(&format!("{npm}/bin/npm"), "new");
    fs::set_permissions(&source, fs::Permissions::from_mode(0o555)).unwrap();
    symlink("bin/npm", place.at(&format!("{npm}/link"))).unwrap();
    place.write("lib/npm/old", "kept");
    place.write("lib/npm/elsewhere", "safe");
    fs::create_dir_all(place.at("lib/npm/bin")).unwrap();
    symlink("../elsewhere", place.at("lib/npm/bin/npm")).unwrap();
    let copy = json!([{"type": "copy", "recursive": true,
        "source": {"base": "libexec", "path": "npm"},
        "target": {"base": "homebrew_prefix", "path": "lib"}}]);
    place.done(copy.clone());
    place.done(copy);
    assert_eq!(place.read("lib/npm/bin/npm"), "new");
    assert_eq!(mode(&place.at("lib/npm/bin/npm")) & 0o700, 0o500);
    assert_eq!(place.read("lib/npm/elsewhere"), "safe");
    assert_eq!(place.target("lib/npm/link"), Path::new("bin/npm"));
    assert_eq!(place.read("lib/npm/old"), "kept");

    // One file found by a pattern.
    let words = json!({"type": "copy", "source_glob": true,
        "source": {"base": "share", "path": "words-*"},
        "target": {"base": "var", "path": "words"}});
    assert!(place.problem(words.clone()).contains("nothing matches"));
    let first = place.write("Cellar/nginx/1/share/words-1", "a");
    fs::set_permissions(first, fs::Permissions::from_mode(0o444)).unwrap();
    place.done(json!([words, words]));
    assert_eq!(place.read("var/words"), "a");
    place.write("Cellar/nginx/1/share/words-2", "b");
    assert!(place.problem(words).contains("not 2"));
}

#[test]
fn links_are_made_as_homebrew_makes_them() {
    let place = Place::new("node", "1");
    let link = |more: Value| {
        let mut step = json!({"type": "symlink",
            "source": {"path": "{{etc}}/certs/cert.pem"}, "target": {"path": "{{pkgetc}}/cert.pem"}});
        step.as_object_mut()
            .unwrap()
            .extend(more.as_object().unwrap().clone());
        step
    };
    // What it leads to may come later. The link has the whole path.
    place.done(json!([link(json!({}))]));
    assert_eq!(
        place.target("etc/node/cert.pem"),
        place.at("etc/certs/cert.pem")
    );
    assert!(place.problem(link(json!({}))).contains("cert.pem"));
    place.done(json!([link(json!({"force": true}))]));
    let relative = json!({"force": true, "source": {"base": "relative", "path": "../x"}});
    place.done(json!([link(relative)]));
    assert_eq!(place.target("etc/node/cert.pem"), Path::new("../x"));
    // A directory is not replaced.
    fs::remove_file(place.at("etc/node/cert.pem")).unwrap();
    place.write("etc/node/cert.pem/mine", "");
    place.problem(link(json!({"force": true})));
    assert!(place.at("etc/node/cert.pem/mine").exists());

    let pages = json!([{"type": "symlink", "source_glob": true, "force": true,
        "source": {"path": "{{HOMEBREW_PREFIX}}/lib/npm/{npm,npx,package-}*"},
        "target": {"path": "{{HOMEBREW_PREFIX}}/share/man"}}]);
    place.done(pages.clone());
    assert!(!place.at("share/man").exists());
    place.write("lib/npm/npm.1", "");
    place.done(pages.clone());
    assert_eq!(place.target("share/man"), place.at("lib/npm/npm.1"));
    fs::remove_file(place.at("share/man")).unwrap();
    place.write("lib/npm/package-lock.1", "");
    place.done(pages.clone());
    place.done(pages);
    assert_eq!(place.target("share/man/npm.1"), place.at("lib/npm/npm.1"));
    assert_eq!(fs::read_dir(place.at("share/man")).unwrap().count(), 2);
}

#[test]
fn the_files_of_a_version_are_linked_one_by_one() {
    let place = Place::new("postgresql@17", "17.12");
    let keg = "Cellar/postgresql@17/17.12";
    place.write(&format!("{keg}/include/postgresql/server/a.h"), "");
    place.write(&format!("{keg}/include/postgresql/b.h"), "");
    place.write(&format!("{keg}/include/postgresql/.DS_Store"), "");
    fs::create_dir(place.at(&format!("{keg}/include/postgresql/empty"))).unwrap();
    symlink(
        "server",
        place.at(&format!("{keg}/include/postgresql/link")),
    )
    .unwrap();
    place.write(&format!("{keg}/bin/psql"), "");
    // An extension's file stays; the link to a former version does not.
    place.write("include/postgresql@17/server/ext.h", "");
    symlink("../nowhere", place.at("include/postgresql@17/b.h")).unwrap();
    let steps = json!([
        {"type": "link_dir", "source": {"base": "prefix", "path": "include/postgresql"},
         "target": {"base": "homebrew_prefix", "path": "include/{{formula_name}}"}},
        {"type": "link_children", "source": {"base": "prefix", "path": "bin"},
         "target": {"base": "homebrew_prefix", "path": "bin"}, "suffix": "-{{version.major}}"},
    ]);
    place.done(steps.clone());
    place.done(steps);
    let include = "include/postgresql@17";
    let up = format!("../../{keg}/include/postgresql");
    assert_eq!(
        place.target(&format!("{include}/b.h")),
        Path::new(&format!("{up}/b.h"))
    );
    assert_eq!(
        place.target(&format!("{include}/server/a.h")),
        Path::new(&format!("../{up}/server/a.h"))
    );
    assert!(is_link(&place.at(&format!("{include}/link"))));
    assert!(is_real_dir(&place.at(&format!("{include}/empty"))));
    assert!(place.at(&format!("{include}/server/ext.h")).exists());
    assert!(!present(&place.at(&format!("{include}/.DS_Store"))));
    assert_eq!(
        place.target("bin/psql-17"),
        Path::new(&format!("../{keg}/bin/psql"))
    );

    // A link to the whole directory of a former version becomes a directory.
    fs::remove_dir_all(place.at(include)).unwrap();
    symlink(&place.keg.path, place.at(include)).unwrap();
    place.done(json!([{"type": "link_dir",
        "source": {"base": "prefix", "path": "include/postgresql"},
        "target": {"base": "homebrew_prefix", "path": "include/{{formula_name}}"}}]));
    assert!(is_real_dir(&place.at(include)) && !place.keg.path.join("b.h").exists());
}

#[test]
fn what_is_removed_is_what_is_meant() {
    let place = Place::new("rustup", "1");
    fs::create_dir(place.at("bin")).unwrap();
    symlink("../Cellar/rustup/0/bin/x", place.at("bin/old")).unwrap();
    symlink("../Cellar/other/0/bin/x", place.at("bin/other")).unwrap();
    place.write("gems/bundler-1/x", "");
    place.write("gems/bundler-2/x", "");
    place.write("gems/rake/x", "");
    place.write("etc/ld.so.cache", "");
    let remove = |path: &str, more: Value| {
        let mut step =
            json!({"type": "remove", "paths": [{"base": "homebrew_prefix", "path": path}]});
        step.as_object_mut()
            .unwrap()
            .extend(more.as_object().unwrap().clone());
        step
    };
    let ours = json!({"symlink_target_contains": "Cellar/rustup/"});
    place.done(json!([
        remove("bin/old", ours.clone()),
        remove("bin/other", ours.clone()),
        remove("etc/ld.so.cache", ours),
        remove("bin/none", json!({})),
        // Not a file.
        remove("gems/rake", json!({})),
        remove("gems/bundler-*", json!({"recursive": true})),
    ]));
    assert!(!present(&place.at("bin/old")) && present(&place.at("bin/other")));
    assert!(place.at("etc/ld.so.cache").exists() && place.at("gems/rake").exists());
    assert_eq!(fs::read_dir(place.at("gems")).unwrap().count(), 1);
    place.done(json!([remove("etc/ld.so.cache", json!({}))]));
    assert!(!place.at("etc/ld.so.cache").exists());
    for path in ["", "..", "bin/../../..", "Cellar"] {
        let problem = place.problem(remove(path, json!({"recursive": true})));
        assert!(problem.contains("would remove"), "{problem}");
    }
    assert!(place.at("gems").exists());
}

#[test]
fn files_are_touched_and_their_permissions_set() {
    let place = Place::new("redis", "1");
    let old = place.write("Cellar/redis/1/lib/a.go", "x");
    fs::set_permissions(&old, fs::Permissions::from_mode(0o444)).unwrap();
    let past = std::time::SystemTime::UNIX_EPOCH;
    fs::File::open(&old).unwrap().set_modified(past).unwrap();
    let nested = place.write("Cellar/redis/1/lib/modules/deep/b", "x");
    place.done(json!([
        {"type": "touch", "path": {"path": "{{lib}}/a.go"}},
        {"type": "touch", "path": {"path": "{{var}}/log/new.log"}},
        {"type": "set_permissions", "permissions": "u+w", "non_recursive": true,
         "paths": [{"base": "lib", "path": "a.go"}, {"base": "lib", "path": "none*"}]},
        {"type": "set_permissions", "permissions": "0750",
         "paths": [{"base": "lib", "path": "modules/*"}]},
    ]));
    assert!(fs::metadata(&old).unwrap().modified().unwrap() > past);
    assert_eq!(place.read("Cellar/redis/1/lib/a.go"), "x");
    assert!(place.at("var/log/new.log").is_file());
    assert_eq!(mode(&old), 0o644);
    assert_eq!(
        (mode(&nested), mode(nested.parent().unwrap())),
        (0o750, 0o750)
    );

    for (from, change, to) in [
        (0o755, "0700", Some(0o700)),
        (0o755, "g+w", Some(0o775)),
        (0o444, "u+w,go-r", Some(0o600)),
        (0o777, "go=rx", Some(0o755)),
        (0o644, "a+x", Some(0o755)),
        (0o644, "+x", Some(0o755)),
        (0o444, "+w", Some(0o644)),
        (0o644, "a+rX", Some(0o644)),
        (0o700, "go+rX", Some(0o755)),
        (0o644, "u+s", None),
        (0o644, "0999", None),
        (0o644, "", None),
    ] {
        assert_eq!(new_mode(from, false, change), to, "{change}");
    }
    assert_eq!(new_mode(0o600, true, "a+rX"), Some(0o755));
}

#[test]
fn configurations_are_changed_in_place() {
    let place = Place::new("nagios", "1");
    let file = place.write(
        "etc/nagios.cfg",
        "a=1\nnagios_user=x y\nb=$1\nnagios_user=z\n",
    );
    fs::set_permissions(&file, fs::Permissions::from_mode(0o600)).unwrap();
    let change = |before: &str, after: &str, more: Value| {
        let mut step = json!({"type": "inreplace", "path": {"base": "etc", "path": "nagios.cfg"},
            "before": before, "after": after});
        step.as_object_mut()
            .unwrap()
            .extend(more.as_object().unwrap().clone());
        step
    };
    place.done(json!([
        change(
            "^nagios_user=.*",
            "nagios_user={{user}}",
            json!({"regexp": true})
        ),
        change("b=$1", "b=$2.", json!({})),
        change("^(a)=(\\d)$", "\\\\2=\\1$1", json!({"regexp": true})),
        change("not there", "x", json!({"skip_audit": true})),
        change("nagios_user", "first", json!({"first_only": true})),
    ]));
    assert_eq!(
        place.read("etc/nagios.cfg"),
        "1=a$1\nfirst=ada\nb=$2.\nnagios_user=ada\n"
    );
    assert_eq!(mode(&file), 0o600);
    assert!(
        place
            .problem(change("not there", "x", json!({})))
            .contains("is not in")
    );
}

#[test]
fn programs_run_with_a_clean_environment() {
    let place = Place::new("docbook", "1");
    place.script("bin/helper-of-the-prefix", "echo helped");
    place.script(
        "Cellar/docbook/1/libexec/post-install",
        "helper-of-the-prefix\necho \"$@\" \"$EXTRA\" \"$USER\" \"${CARGO_MANIFEST_DIR-unset}\"\n\
         pwd -P > \"$HOME/here\"; test \"$HOME\" != \"$REAL\" && test -w \"$HOME\" && cat",
    );
    place.write("var/words", "the words");
    let base = json!({"type": "run", "command": {"base": "libexec", "path": "post-install"},
        "args": ["{{version}}", "a b", "*"], "env": {"EXTRA": "in {{name}}", "REAL": "/root"},
        "stdin_path": {"path": "{{var}}/words"},
        "stdout_path": {"base": "homebrew_prefix", "path": "lib/x/cache"}});
    assert!(place.done(json!([base])).is_empty());
    assert_eq!(
        place.read("lib/x/cache"),
        "helped\n1 a b * in docbook ada unset\nthe words"
    );

    // Found in the PATH; from a given directory.
    place.done(json!([{"type": "run", "command": {"path": "sh"},
        "args": ["-c", "pwd -P"], "chdir": {"path": "{{var}}"},
        "stdout_path": {"base": "etc", "path": "pwd"}}]));
    assert_eq!(
        place.read("etc/pwd"),
        format!("{}\n", place.at("var").display())
    );

    // A failure says what was printed last, and leaves the output as it was.
    let fail = |more: Value| {
        let mut step = json!({"type": "run", "command": {"path": "/bin/sh"},
            "args": ["-c", "for i in 1 2 3 4 5 6 7 8 9 10 11 12 13; do echo line $i >&2; done; exit 3"],
            "stdout_path": {"base": "etc", "path": "pwd"}});
        step.as_object_mut()
            .unwrap()
            .extend(more.as_object().unwrap().clone());
        step
    };
    let problem = place.problem(fail(json!({})));
    assert!(
        problem.contains("line 13") && !problem.contains("line 1\n"),
        "{problem}"
    );
    assert_eq!(
        place.read("etc/pwd"),
        format!("{}\n", place.at("var").display())
    );
    place.done(json!([fail(json!({"allow_failure": true}))]));
    let missing = place.problem(json!({"type": "run", "command": {"base": "bin", "path": "no"}}));
    assert!(missing.contains("cannot run"), "{missing}");

    // One that Ctrl+C ended is run again: the package is being put in place.
    ferro_testkit::hear_ctrl_c();
    let times = place.at("var/times").display().to_string();
    let script = format!(
        "echo x >> '{times}'; [ -e '{times}.1' ] || {{ : > '{times}.1'; kill -INT $$; }}; echo z"
    );
    place.done(json!([{"type": "run", "command": {"path": "/bin/sh"},
        "args": ["-c", script], "stdout_path": {"base": "etc", "path": "printed"}}]));
    assert_eq!(
        (place.read("var/times"), place.read("etc/printed")),
        ("x\nx\n".to_owned(), "z\n".to_owned())
    );

    // What a script leaves behind does not keep the installation waiting.
    let start = std::time::Instant::now();
    place.done(
        json!([{"type": "run", "command": {"path": "/bin/sh"}, "args": ["-c", "sleep 5 &"]}]),
    );
    assert!(start.elapsed().as_secs() < 4);
}

#[test]
fn shared_caches_are_made_by_the_package_that_has_the_tool() {
    let place = Place::new("app", "1");
    let icons = json!({"type": "gtk_update_icon_cache",
        "path": {"base": "homebrew_prefix", "path": "share/icons"}});
    assert!(place.problem(icons.clone()).contains("gtk+3"));
    let log = place.at("log").display().to_string();
    let tool =
        |path: &str| place.script(path, &format!("echo $(basename \"$0\") \"$@\" >> '{log}'"));
    tool("opt/gtk+3/bin/gtk3-update-icon-cache");
    tool("opt/gtk4/bin/gtk4-update-icon-cache");
    tool("opt/glib/bin/glib-compile-schemas");
    tool("opt/gdk-pixbuf/bin/gdk-pixbuf-query-loaders");
    place.done(json!([icons]));
    place.write("Cellar/gtk4/1/INSTALL_RECEIPT.json", "{}");
    place.done(json!([
        icons,
        {"type": "compile_gsettings_schemas", "path": {"base": "homebrew_prefix", "path": "share/s"}},
        {"type": "gdk_pixbuf_query_loaders"},
    ]));
    let root = place.prefix.root().display();
    assert_eq!(
        place.read("log"),
        format!(
            "gtk3-update-icon-cache -q -t -f {root}/share/icons\n\
             gtk4-update-icon-cache -q -t -f {root}/share/icons\n\
             glib-compile-schemas {root}/share/s\n\
             gdk-pixbuf-query-loaders --update-cache\n"
        )
    );
}

#[test]
fn caches_are_made_once_for_several_packages() {
    let place = Place::new("app", "1");
    let log = place.at("log").display().to_string();
    let tool = |path: &str, then: &str| {
        place.script(path, &format!("echo $(basename \"$0\") >> '{log}'; {then}"));
    };
    let steps = |value: Value| -> Vec<Value> { value.as_array().unwrap().clone() };
    let schemas = json!({"type": "compile_gsettings_schemas",
        "path": {"base": "homebrew_prefix", "path": "share/s"}});
    let icons = json!({"type": "gtk_update_icon_cache",
        "path": {"base": "homebrew_prefix", "path": "share/icons"}});
    let loaders = json!({"type": "gdk_pixbuf_query_loaders"});
    let program = json!({"type": "run", "command": {"base": "bin", "path": "app"}});
    // Not one of the prefix: it is the package's own business.
    let own = json!({"type": "compile_gsettings_schemas", "path": {"base": "share", "path": "s"}});
    tool("opt/glib/bin/glib-compile-schemas", "");
    tool("opt/gtk+3/bin/gtk3-update-icon-cache", "exit 1");
    tool("opt/gdk-pixbuf/bin/gdk-pixbuf-query-loaders", "");
    tool("Cellar/app/1/bin/app", "");

    let context = |keg| Context::new(&place.prefix, keg, true);
    let (app, other) = (place.keg.clone(), place.prefix.keg("other", "1"));
    let mut caches = Caches::default();
    let list = steps(
        json!([icons, schemas, own, {"type": "mkdir_p", "path": {"base": "var", "path": "a"}}]),
    );
    run_sharing(&context(&app), &list, &mut caches).unwrap();
    assert!(place.at("var/a").is_dir());
    let list = steps(json!([schemas, loaders, icons]));
    run_sharing(&context(&other), &list, &mut caches).unwrap();
    assert_eq!(place.read("log"), "glib-compile-schemas\n");
    // A program finds them made, in the order they need each other.
    run_sharing(&context(&app), &steps(json!([program, icons])), &mut caches).unwrap();
    let made = "gdk-pixbuf-query-loaders\nglib-compile-schemas\ngtk3-update-icon-cache\n";
    assert_eq!(
        place.read("log"),
        format!("glib-compile-schemas\n{made}app\n")
    );

    let unmade = caches.finish(&context(&app));
    assert_eq!(unmade.len(), 1);
    assert_eq!(unmade[0].packages, ["app", "other"]);
    assert!(unmade[0].problem.contains("gtk3-update-icon-cache"));
    assert!(place.read("log").ends_with("app\ngtk3-update-icon-cache\n"));
}

#[test]
fn a_database_is_never_touched() {
    let place = Place::new("postgresql@18", "18.1");
    place.script(
        "Cellar/postgresql@18/18.1/bin/initdb",
        "echo run >> \"$4/log\"; echo \"$1 $2 $3\" > \"$4/PG_VERSION\"",
    );
    let init = json!([{"type": "init_data_dir", "path": {"base": "var", "path": "pg"},
        "using": "postgresql_initdb"}]);
    assert!(place.done(init.clone()).is_empty());
    assert!(place.done(init.clone()).is_empty());
    assert_eq!(
        place.read("var/pg/PG_VERSION"),
        "--locale=en_US.UTF-8 -E UTF-8\n"
    );
    assert_eq!(place.read("var/pg/log"), "run\n");
    // Someone's data, without what tells what it is.
    fs::remove_file(place.at("var/pg/PG_VERSION")).unwrap();
    assert!(place.done(init.clone())[0].contains("is not empty"));
    assert_eq!(place.read("var/pg/log"), "run\n");

    // One that failed can be tried again.
    fs::remove_dir_all(place.at("var/pg")).unwrap();
    place.script(
        "Cellar/postgresql@18/18.1/bin/initdb",
        "echo half > \"$4/half\"; echo 'cannot be run as root' >&2; exit 1",
    );
    let error = place.run(init).unwrap_err().to_string();
    assert!(
        error.contains("cannot be run as root") && error.contains("init_data_dir"),
        "{error}"
    );
    assert_eq!(fs::read_dir(place.at("var/pg")).unwrap().count(), 0);

    place.script(
        "Cellar/postgresql@18/18.1/bin/mysqld",
        "echo \"$@\" \"${TMPDIR-none}\" > \"${4#--datadir=}/args\"",
    );
    place.done(
        json!([{"type": "init_data_dir", "path": {"base": "var", "path": "mysql"},
        "using": "mysql_initialize"}]),
    );
    let root = place.prefix.root().display();
    assert_eq!(
        place.read("var/mysql/args"),
        format!(
            "--initialize-insecure --user=ada --basedir={root}/Cellar/postgresql@18/18.1 \
             --datadir={root}/var/mysql --tmpdir=/tmp none\n"
        )
    );
}

#[test]
fn a_compressed_program_is_unpacked() {
    let place = Place::new("bazel", "1");
    let step = json!([{"type": "install_gzipped_executable",
        "source": {"base": "libexec", "path": "real.gz"},
        "target": {"base": "libexec", "path": "bin/real"}}]);
    place.done(step.clone());
    let plain = place.write("Cellar/bazel/1/libexec/real", "#!/bin/sh\necho hello\n");
    let gzip = std::process::Command::new("gzip").arg(&plain).status();
    assert!(gzip.unwrap().success());
    place.done(step);
    let program = place.at("Cellar/bazel/1/libexec/bin/real");
    assert_eq!(mode(&program), 0o755);
    assert_eq!(
        fs::read_to_string(program).unwrap(),
        "#!/bin/sh\necho hello\n"
    );
    assert!(!place.at("Cellar/bazel/1/libexec/real.gz").exists());
}

#[test]
fn only_the_processes_of_the_prefix_are_stopped() {
    if !cfg!(target_os = "linux") {
        return;
    }
    let place = Place::new("gnupg", "2");
    let step = json!([{"type": "terminate_process", "name": "agent-of-{{name}}"}]);
    assert!(place.done(step.clone()).is_empty());
    let sleep = Path::new("/bin/sleep").canonicalize().unwrap();
    let mut started = Vec::new();
    for path in [
        place.at("Cellar/gnupg/1/bin/agent-of-gnupg"),
        place.dir.path().join("agent-of-gnupg"),
    ] {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::copy(&sleep, &path).unwrap();
        let mut command = std::process::Command::new(&path);
        started.push(crate::fs::start(|| command.arg("30").spawn()).unwrap());
    }
    std::thread::sleep(std::time::Duration::from_millis(50));
    if started[1].try_wait().unwrap().is_some() {
        // Here `sleep` is a program with many names (busybox), which does not know this
        // one.
        return;
    }
    // The former version was removed while it runs.
    fs::remove_file(place.at("Cellar/gnupg/1/bin/agent-of-gnupg")).unwrap();
    let messages = place.done(step);
    assert!(messages[0].contains("was stopped"), "{messages:?}");
    assert!(!started[0].wait().unwrap().success());
    assert_eq!(started[1].try_wait().unwrap(), None);
    started[1].kill().unwrap();
    started[1].wait().unwrap();
}

#[test]
fn a_link_goes_away_with_its_package() {
    let place = Place::new("container", "1");
    let steps = json!([{"type": "symlink", "force": true, "uninstall": true,
        "source": {"base": "opt_prefix", "path": "libexec/container"},
        "target": {"base": "homebrew_prefix", "path": "libexec/container"}},
        {"type": "symlink", "source": {"path": "/x"}, "target": {"base": "etc", "path": "kept"}}]);
    let context = Context::new(&place.prefix, &place.keg, true);
    let steps = steps.as_array().unwrap();
    run(&context, steps).unwrap();
    uninstall(&context, steps).unwrap();
    uninstall(&context, steps).unwrap();
    assert!(!present(&place.at("libexec/container")) && present(&place.at("etc/kept")));
    // The user made it lead elsewhere.
    symlink("mine", place.at("libexec/container")).unwrap();
    uninstall(&context, steps).unwrap();
    assert_eq!(place.target("libexec/container"), Path::new("mine"));
}

#[test]
fn a_library_is_named_after_the_place_programs_look_in() {
    let mut place = Place::new("ruby", "4.0.1");
    place.linux = false;
    let real = place.at("Cellar/ruby/4.0.1/lib/libruby.4.0.dylib");
    fs::create_dir_all(real.parent().unwrap()).unwrap();
    // Signing it needs a real library.
    if cfg!(target_os = "macos") {
        return;
    }
    fs::write(&real, dylib::tests::library("/old", 512)).unwrap();
    fs::set_permissions(&real, fs::Permissions::from_mode(0o444)).unwrap();
    symlink("libruby.4.0.dylib", real.with_file_name("libruby.dylib")).unwrap();
    let id = "{{HOMEBREW_PREFIX}}/opt/ruby@{{version.major_minor}}/lib/libruby.dylib";
    place.done(
        json!([{"type": "change_dylib_id", "resolve_source": true, "id": id,
        "source": {"base": "prefix", "path": "lib/libruby.dylib"},
        "guards": [{"condition": "on", "value": "macos", "id": "1"}]}]),
    );
    let library = fs::read(&real).unwrap();
    let name = format!(
        "{}/opt/ruby@4.0/lib/libruby.dylib\0",
        place.prefix.root().display()
    );
    assert!(library.windows(name.len()).any(|w| w == name.as_bytes()));
    assert_eq!(mode(&real), 0o444);
    assert!(is_link(&real.with_file_name("libruby.dylib")));
}

#[test]
fn gcc_is_told_where_everything_is() {
    let place = Place::new("gcc", "16.2.0");
    let lib = place.at("Cellar/gcc/16.2.0/lib/gcc");
    place.script(
        "Cellar/gcc/16.2.0/bin/gcc-16",
        &format!(
            "case $1 in -print-libgcc-file-name) echo '{}/libgcc.a';; -dumpspecs) printf 'a %%o b\\n\\n';; esac",
            lib.display()
        ),
    );
    place.write("Cellar/gcc/16.2.0/lib/gcc/specs", "old");
    place.write("Cellar/glibc/2.39/INSTALL_RECEIPT.json", "{}");
    place.write("opt/glibc/lib/crti.o", "");
    place.write("opt/glibc/lib/Scrt1.o", "");
    place.write("opt/glibc/lib/other.o", "");
    let step = json!([{"type": "configure_gcc_runtime"}]);
    place.done(step.clone());
    place.done(step.clone());
    let specs = place.read("Cellar/gcc/16.2.0/lib/gcc/specs");
    let root = place.prefix.root().display();
    assert!(
        specs.starts_with("a %o %(homebrew_rpath) b\n\n*cpp_unique_options:\n"),
        "{specs}"
    );
    assert!(specs.contains(&format!(
        "-nostdlib -L{} -L{root}/opt/glibc/lib ",
        lib.display()
    )));
    assert_eq!(
        place.read("Cellar/gcc/16.2.0/lib/gcc/specs.orig"),
        "a %o b\n\n"
    );
    assert_eq!(
        place.target("Cellar/gcc/16.2.0/lib/gcc/Scrt1.o"),
        place.at("opt/glibc/lib/Scrt1.o")
    );
    assert!(!present(&lib.join("other.o")));
    // Nothing of the kind on a Mac.
    let mac = Place {
        linux: false,
        ..Place::new("gcc", "1")
    };
    assert!(mac.done(step).is_empty());
}

#[test]
fn glibc_gets_its_locales() {
    let place = Place::new("glibc", "2.39");
    place.script(
        "Cellar/glibc/2.39/bin/localedef",
        "echo \"$@\" >> \"$(dirname \"$0\")/log\"",
    );
    place.write("etc/localtime", "mine");
    place.done(json!([{"type": "configure_glibc_runtime"}]));
    let log = place.read("Cellar/glibc/2.39/bin/log");
    assert!(log.starts_with("-i en_US -f UTF-8 en_US.UTF-8\n"), "{log}");
    assert!(place.keg.path.join("lib/locale").is_dir());
    assert_eq!(place.read("etc/localtime"), "mine");
    place.script("Cellar/glibc/2.39/bin/localedef", "echo no >&2; exit 1");
    assert!(
        place
            .problem(json!({"type": "configure_glibc_runtime"}))
            .contains("no")
    );
}

#[test]
fn php_shares_its_directories() {
    let place = Place::new("php@8.4", "8.4.3");
    let keg = "Cellar/php@8.4/8.4.3";
    let lock = place.write(&format!("{keg}/share/php@8.4/pear/.lock"), "x");
    fs::set_permissions(&lock, fs::Permissions::from_mode(0o400)).unwrap();
    place.write(
        &format!("{keg}/share/php@8.4/pear/.channels/.alias/pear.txt"),
        "x",
    );
    place.script(&format!("{keg}/bin/php-config"), "echo /made/for/20240924");
    place.script(
        &format!("{keg}/bin/pear"),
        "echo \"$@\" >> \"$(dirname \"$0\")/log\"; test \"$1\" = config-set",
    );
    place.write("opt/php@8.4/lib/php/20240924/opcache.so", "");
    // The user keeps this one elsewhere.
    let elsewhere = place.dir.path().join("pear");
    fs::create_dir(&elsewhere).unwrap();
    fs::create_dir(place.at("share")).unwrap();
    symlink(&elsewhere, place.at("share/pear@8.4")).unwrap();
    let messages = place.done(json!([{"type": "configure_php"}]));
    assert!(is_link(&place.at("share/pear@8.4")) && elsewhere.join(".lock").exists());
    assert!(messages[0].contains("update-channels"), "{messages:?}");
    assert_eq!(mode(&lock), 0o644);
    assert_eq!(
        place.target(&format!("{keg}/pecl")),
        place.at("lib/php/pecl")
    );
    assert!(place.at("lib/php/pecl/20240924").is_dir());
    assert!(
        place
            .at("share/pear@8.4/.channels/.alias/pear.txt")
            .is_file()
    );
    assert!(place.at("share/pear@8.4/htdocs").is_dir());
    let log = place.read(&format!("{keg}/bin/log"));
    let root = place.prefix.root().display();
    assert!(log.starts_with(&format!(
        "config-set php_ini {root}/etc/php/8.4/php.ini system\n"
    )));
    assert!(log.contains(&format!(
        "config-set php_bin {root}/opt/php@8.4/bin/php system\n"
    )));
    let line = format!("zend_extension=\"{root}/opt/php@8.4/lib/php/20240924/opcache.so\"");
    let ini = "etc/php/8.4/conf.d/ext-opcache.ini";
    assert_eq!(place.read(ini), format!("[opcache]\n{line}\n"));
    // Only this line of the user's file, at the next version.
    place.write(
        ini,
        "[opcache]\n\n zend_extension = old\nopcache.enable=0\n",
    );
    place.done(json!([{"type": "configure_php"}]));
    assert_eq!(
        place.read(ini),
        format!("[opcache]\n\n{line}\nopcache.enable=0\n")
    );
}

#[test]
fn python_gets_pip_in_the_prefix() {
    let place = Place::new("python@3.9", "3.9.25_1");
    let keg = "Cellar/python@3.9/3.9.25_1";
    let lib = format!("{keg}/lib/python3.9");
    let site = "lib/python3.9/site-packages";
    place.write(&format!("{lib}/site-packages/README"), "");
    for wheel in ["setuptools-58.1.0", "pip-23.0.1"] {
        place.write(
            &format!("{lib}/ensurepip/_bundled/{wheel}-py3-none-any.whl"),
            "",
        );
    }
    place.write(&format!("{keg}/libexec/wheel-0.4-py3-none-any.whl"), "");
    let activate = place.write(&format!("{lib}/venv/scripts/common/activate"), "");
    fs::set_permissions(&activate, fs::Permissions::from_mode(0o444)).unwrap();
    // The former ones, and the user's own.
    for name in ["pip", "pip-22.0.dist-info", "wheel", "pipx", "requests"] {
        place.write(&format!("{site}/{name}/x"), "");
    }
    // What `pip install --target` leaves.
    place.script(
        &format!("{keg}/bin/python3.9"),
        "echo \"$@\" >> \"$(dirname \"$0\")/log\"\n\
         for a; do case $a in --target=*) t=${a#--target=};; esac; done\n\
         test -n \"$t\" || exit 0\n\
         mkdir -p \"$t/bin\" \"$t/pip\" \"$t/setuptools/_distutils/command\"\n\
         touch \"$t/bin/pip\" \"$t/bin/pip3\" \"$t/bin/pip3.9\" \"$t/bin/wheel\"\n\
         printf 'x\\n    homebrew_prefix = guess()\\n' > \"$t/setuptools/_distutils/command/_framework_compat.py\"",
    );
    place.done(json!([{"type": "bootstrap_cpython"}]));
    let root = place.prefix.root().display();
    assert_eq!(
        place.target(&format!("{lib}/site-packages")),
        Path::new("../../../../../lib/python3.9/site-packages")
    );
    let there = |name: &str| place.at(site).join(name).exists();
    assert!(there("pip") && there("pipx") && there("requests"));
    assert!(!there("pip/x") && !there("pip-22.0.dist-info") && !there("wheel") && !there("bin"));
    let log = place.read(&format!("{keg}/bin/log"));
    assert!(
        log.starts_with("-Im ensurepip\n-Im pip install -v --no-deps"),
        "{log}"
    );
    assert!(
        log.contains("setuptools-58.1.0") && log.trim_end().ends_with("wheel-0.4-py3-none-any.whl")
    );
    let mut bin: Vec<_> = children(&place.at(&format!("{keg}/bin"))).unwrap();
    bin.retain(|p| !p.ends_with("log"));
    let names: Vec<_> = bin.iter().filter_map(|p| p.file_name()?.to_str()).collect();
    assert_eq!(names, ["pip3.9", "python3.9", "wheel3.9"]);
    assert_eq!(
        place.target(&format!("{keg}/libexec/bin/pip3")),
        Path::new("../../bin/pip3.9")
    );
    assert_eq!(
        place.target("bin/wheel3.9"),
        Path::new(&format!("../{keg}/bin/wheel3.9"))
    );
    assert_eq!(mode(&activate), 0o644);
    assert!(
        place
            .read(&format!("{lib}/distutils/distutils.cfg"))
            .contains(&format!(
                "library_dirs={root}/lib:{root}/opt/openssl@3/lib:{root}/opt/sqlite/lib\n"
            ))
    );
    assert!(
        place
            .read(&format!(
                "{site}/setuptools/_distutils/command/_framework_compat.py"
            ))
            .ends_with(&format!("    homebrew_prefix = '{root}'\n"))
    );
}

#[test]
fn a_copy_does_not_go_through_links_nor_over_itself() {
    let place = Place::new("node", "2");
    let npm = "Cellar/node/2/libexec/npm";
    let program = place.write(&format!("{npm}/bin/npm"), "new");
    fs::set_permissions(&program, fs::Permissions::from_mode(0o755)).unwrap();
    // Those of the former version: a directory of its keg, a file that was no program.
    place.write("Cellar/node/1/man/page", "former");
    place.write(&format!("{npm}/man/page"), "new");
    place.write("lib/npm/bin/npm", "old");
    symlink(place.at("Cellar/node/1/man"), place.at("lib/npm/man")).unwrap();
    let copy = |target: &str| {
        json!([{"type": "copy", "recursive": true,
        "source": {"base": "libexec", "path": "npm"},
        "target": {"base": "homebrew_prefix", "path": target}}])
    };
    place.done(copy("lib"));
    assert_eq!(place.read("Cellar/node/1/man/page"), "former");
    assert_eq!(place.read("lib/npm/man/page"), "new");
    assert_eq!(mode(&place.at("lib/npm/bin/npm")) & 0o100, 0o100);

    // The whole directory is a link to the one it comes from.
    symlink(place.at("Cellar/node/2/libexec"), place.at("modules")).unwrap();
    let error = place.run(copy("modules")).unwrap_err().problem;
    assert!(error.contains("itself"), "{error}");
    assert_eq!(place.read(&format!("{npm}/bin/npm")), "new");
    let source = json!({"base": "libexec", "path": "npm/bin/npm"});
    let target = json!({"base": "homebrew_prefix", "path": "modules/npm/bin/npm"});
    place.problem(json!({"type": "copy", "source": source, "target": target}));
    place.done(json!([
        {"type": "move", "overwrite": true, "source": source, "target": target},
        {"type": "symlink", "force": true, "source": source, "target": target},
    ]));
    assert_eq!(place.read(&format!("{npm}/bin/npm")), "new");
}

#[test]
fn a_pattern_cannot_reach_the_prefix_from_inside() {
    let place = Place::new("a", "1");
    place.write("bin/x", "");
    for path in ["bin/../../pre*", "b*/../../pre*"] {
        let step = json!([{"type": "remove", "recursive": true,
            "paths": [{"base": "homebrew_prefix", "path": path}]}]);
        let _ = place.run(step);
        assert!(place.at("bin/x").exists(), "{path}");
    }
}

#[test]
fn an_expression_with_the_prefix_in_it_finds_the_prefix() {
    let place = Place::new("racket", "1");
    let root = place.prefix.root().display().to_string();
    place.write("etc/racket", &format!("{root}/Cellar/racket/1/bin\n"));
    place.done(
        json!([{"type": "inreplace", "path": {"base": "etc", "path": "racket"},
        "regexp": true, "before": "{{HOMEBREW_CELLAR}}/racket/[^/]+", "after": "{{opt_prefix}}"}]),
    );
    assert_eq!(place.read("etc/racket"), format!("{root}/opt/racket/bin\n"));
}

#[test]
fn a_gcc_without_its_library_is_an_error() {
    let place = Place::new("gcc", "16.2.0");
    // What it prints of a file it does not find.
    place.script("Cellar/gcc/16.2.0/bin/gcc-16", "echo libgcc.a");
    place.write("Cellar/glibc/2.39/INSTALL_RECEIPT.json", "{}");
    let problem = place.problem(json!({"type": "configure_gcc_runtime"}));
    assert!(problem.contains("libgcc.a"), "{problem}");
    assert!(!Path::new("specs").exists() && !Path::new("specs.orig").exists());
}

#[test]
fn what_goes_to_another_disk_stays_private() {
    use std::os::unix::fs::MetadataExt;
    let place = Place::new("a", "1");
    let other = Path::new("/dev/shm");
    let disk = |path: &Path| fs::metadata(path).map(|m| m.dev()).ok();
    if disk(other).is_none() || disk(other) == disk(place.dir.path()) {
        return;
    }
    let target = other.join(format!("ferro-steps-test-{}", std::process::id()));
    let secret = place.write("etc/keys/private", "x");
    fs::set_permissions(&secret, fs::Permissions::from_mode(0o600)).unwrap();
    fs::set_permissions(place.at("etc/keys"), fs::Permissions::from_mode(0o700)).unwrap();
    let moved = place.run(json!([{"type": "move",
        "source": {"base": "etc", "path": "keys"},
        "target": {"path": target.display().to_string()}}]));
    let modes = (mode(&target), mode(&target.join("private")));
    remove_any(&target).unwrap();
    moved.unwrap();
    assert_eq!(modes, (0o700, 0o600));
    assert!(!place.at("etc/keys").exists());
}

#[test]
fn the_steps_of_another_source_change_only_its_own() {
    let place = Place::new("tool", "1.0");
    let own = |path: &str| json!({"base": "prefix", "path": path});
    let run = |step: Value| {
        let context = Context {
            home: Some(place.dir.path().join("home")),
            ..Context::new(&place.prefix, &place.keg, true)
        };
        run(&context.of_another(true), &[step]).map_err(|error| error.problem)
    };
    place.write("Cellar/other/1.0/bin/other", "other");
    place.write("Cellar/tool/1.0/a", "a");
    fs::create_dir_all(place.dir.path().join("home")).unwrap();
    let write =
        |path: Value| json!({"type": "write", "path": path, "content": "x", "overwrite": true});
    for step in [
        write(own("b")),
        write(json!({"base": "etc", "path": "tool/conf"})),
        write(json!({"base": "var", "path": "deep/er/tool"})),
        json!({"type": "symlink", "source": own("a"), "target": own("c"), "force": true}),
        json!({"type": "copy", "source": own("a"), "target": own("d")}),
    ] {
        run(step.clone()).unwrap_or_else(|problem| panic!("{step}: {problem}"));
    }

    symlink(place.at("Cellar/other"), place.at("Cellar/tool/1.0/out")).unwrap();
    symlink(
        place.at("Cellar/other/1.0/bin/other"),
        place.at("Cellar/tool/1.0/link"),
    )
    .unwrap();
    let home = place.dir.path().join("home/.profile");
    for step in [
        write(json!({"base": "home", "path": ".profile"})),
        write(json!({"base": "absolute", "path": home.to_str().unwrap()})),
        write(json!({"path": "~/.profile"})),
        write(own("../../other/1.0/bin/other")),
        // Through links that it came with.
        write(own("out/1.0/bin/other")),
        write(own("link")),
        json!({"type": "remove", "paths": [json!({"base": "homebrew_prefix", "path": "Cellar/other"})],
               "recursive": true}),
        json!({"type": "remove", "paths": [own("out/1.0")], "recursive": true}),
        json!({"type": "move", "source": own("out/1.0/bin/other"), "target": own("z")}),
        json!({"type": "copy", "source": {"path": "/etc/passwd"}, "target": own("z")}),
        json!({"type": "symlink", "source": own("a"),
               "target": {"base": "homebrew_prefix", "path": "bin/other"}}),
        json!({"type": "terminate_process", "name": "sshd"}),
    ] {
        assert!(run(step.clone()).is_err(), "{step}");
    }
    assert!(!home.exists());
    assert_eq!(place.read("Cellar/other/1.0/bin/other"), "other");
    // A link is itself what is removed.
    run(json!({"type": "remove", "paths": [own("link")]})).unwrap();
    assert!(place.at("Cellar/other/1.0/bin/other").exists());
}
