//! `ferro formula bump --health`, with projects that answer as they do, badly, or not at all.

use std::io::Read as _;

use ferro_registry::projects::PLACE;

use super::*;

const SECRET: &str = "ghs_this-token-is-for-one-host";

/// A formula of `name`, whose artifacts are at `url` (`{v}`: its version).
fn formula(world: &World, name: &str, version: &str, repository: &str, url: &str) {
    let url = url.replace("{v}", version);
    let text = tool_formula(name, version, &url, &"0".repeat(64), &[]);
    let repository = format!("repository = \"{repository}\"\nlicense =");
    world.write_text(name, &text.replace("license =", &repository));
}

/// One whose project is `github.com/acme/<name>`.
fn on_github(world: &World, name: &str) {
    let repository = format!("https://github.com/acme/{name}");
    let url = format!("{repository}/releases/download/v{{v}}/{name}.tar.gz");
    formula(world, name, "1.0.0", &repository, &url);
}

fn api(name: &str) -> String {
    format!("/api.github.com/repos/acme/{name}")
}

/// What GitHub says of `github.com/acme/<name>`.
fn github(world: &World, name: &str, archived: bool, release: Option<(&str, &str)>) {
    let answer = format!(
        r#"{{"id":1,"name":"{name}","full_name":"acme/{name}","private":false,"archived":{archived}}}"#
    );
    world.server.serve(&api(name), answer);
    let latest = format!("{}/releases/latest", api(name));
    match release {
        Some((tag, on)) => {
            let answer = format!(
                r#"{{"tag_name":"{tag}","draft":false,"prerelease":false,"published_at":"{on}T14:24:16Z","assets":[]}}"#
            );
            world.server.serve(&latest, answer);
            world.server.refuse(&latest, 200);
        }
        None => {
            world.server.refuse(&latest, 404);
        }
    }
}

fn answers(world: &World, name: &str, status: u16) {
    world.server.refuse(&api(name), status);
}

fn ask(world: &World, today: &str) -> ProjectsLook {
    let mut ferro = world.ferro();
    // Once is enough to be refused.
    ferro.set_config("download.retries", "0").unwrap();
    let mirror = world.server.url("");
    ferro
        .look_at_projects(&world.registry(), today, Some(SECRET), Some(&mirror))
        .unwrap()
}

#[test]
fn the_languages_say_their_versions_and_the_lines_they_have_ended() {
    let world = World::new();
    let server = &world.server;
    let project = |path: &str| {
        let answer = format!(r#"{{"full_name":"{path}","archived":false}}"#);
        server.serve(&format!("/api.github.com/repos/{path}"), answer);
    };
    let python = "https://github.com/astral-sh/python-build-standalone";
    project("astral-sh/python-build-standalone");
    let file = "cpython-{v}-x86_64-apple-darwin-install_only_stripped.tar.gz";
    let url = format!("{python}/releases/download/20261124/{file}");
    formula(&world, "python", "3.15.2+20261124", python, &url);
    formula(&world, "python3.10", "3.10.20+20261124", python, &url);
    let mut sums = String::new();
    for platform in [
        "aarch64-apple-darwin",
        "x86_64-apple-darwin",
        "x86_64-unknown-linux-gnu",
        "aarch64-unknown-linux-gnu",
    ] {
        let version = "3.15.3+20261215";
        sums.push_str(&format!(
            "00  cpython-{version}-{platform}-install_only_stripped.tar.gz\n"
        ));
    }
    let latest =
        "/github.com/astral-sh/python-build-standalone/releases/latest/download/SHA256SUMS";
    server.serve(latest, sums);
    server.serve(
        "/peps.python.org/api/release-cycle.json",
        r#"{"3.15":{"status":"bugfix","end_of_life":"2031-10"},
            "3.10":{"status":"end-of-life","end_of_life":"2026-10-01"}}"#,
    );

    let jdk = "https://github.com/adoptium/temurin25-binaries";
    project("adoptium/temurin25-binaries");
    let at = |tag: &str, file: &str| {
        format!("{jdk}/releases/download/jdk-{tag}/OpenJDK25U-jdk_x64_mac_hotspot_{file}.tar.gz")
    };
    formula(
        &world,
        "openjdk",
        "25.0.4.1+1",
        jdk,
        &at("25.0.4.1%2B1", "25.0.4.1_1"),
    );
    server.serve(
        "/api.adoptium.net/v3/info/release_names",
        r#"{"releases":["jdk-25.0.5.1+2","jdk-25.0.5+8"]}"#,
    );
    let file = at("25.0.5.1%2B2", "25.0.5.1_2").replace("https:/", "");
    server.serve(&file, "");
    server.answer_with(&file, "Last-Modified", "Wed, 18 Nov 2026 21:05:53 GMT");

    let looks = ask(&world, "2026-12-28");
    let ended = |name: &str| look(&looks, name).ended.clone();
    assert_eq!(ended("python3.10").as_deref(), Some("2026-10-01"));
    assert!(ended("python").is_none() && ended("openjdk").is_none());
    // GitHub has nothing to do with it.
    server.refuse(
        "/api.github.com/repos/astral-sh/python-build-standalone",
        403,
    );
    let refused = ask(&world, "2026-12-28");
    assert!(look(&refused, "python3.10").ended.is_some());
    let unknown = look(&looks, "python3.10").unknown.as_deref();
    assert!(unknown.unwrap().contains("names no version"), "{unknown:?}");
    let lines = lines(&world);
    assert_eq!(
        lines[..2],
        [
            r#""openjdk" = { repository = "https://github.com/adoptium/temurin25-binaries", newest = "25.0.5.1+2", released = "2026-11-18", by = "file" }"#,
            r#""python" = { repository = "https://github.com/astral-sh/python-build-standalone", latest = "3.15.3+20261215", released = "2026-12-15" }"#,
        ],
        "{looks:#?}"
    );
}

fn file(world: &World) -> PathBuf {
    world.registry().join(PLACE)
}

fn text(world: &World) -> String {
    std::fs::read_to_string(file(world)).unwrap()
}

/// The lines of the packages.
fn lines(world: &World) -> Vec<String> {
    let text = text(world);
    let (_, packages) = text.split_once("[packages]\n").unwrap();
    packages.lines().map(str::to_owned).collect()
}

fn look<'a>(looks: &'a ProjectsLook, name: &str) -> &'a ProjectLook {
    looks.packages.iter().find(|p| p.name == name).unwrap()
}

#[test]
fn each_place_says_the_day_of_the_latest_release() {
    let world = World::new();
    let server = &world.server;
    on_github(&world, "mkcert");
    github(&world, "mkcert", false, Some(("v1.4.4", "2022-04-26")));
    // No release there, which is not to be missing.
    on_github(&world, "quiet");
    github(&world, "quiet", false, None);

    let gitlab = "https://gitlab.com/group/sub/glab";
    let at_gitlab = format!("{gitlab}/-/releases/v{{v}}/downloads/glab.tar.gz");
    formula(&world, "glab", "1.140.0", gitlab, &at_gitlab);
    let project = "/gitlab.com/api/v4/projects/group%2Fsub%2Fglab";
    // As it answered on 24 December 2026: it does not say whether it is archived.
    server.serve(project, r#"{"path_with_namespace":"group/sub/glab"}"#);
    let release = r#"{"tag_name":"v1.141.0","released_at":"2026-12-22T09:12:44.123Z"}"#;
    let page = server.serve(&format!("{project}/releases/v1.141.0"), release);
    server.redirect(&format!("{project}/releases/permalink/latest"), &page);

    // The vendors, whose repository is asked for the rest only.
    let vendor = |name: &str, version: &str, url: &str| {
        let repository = format!("https://github.com/acme/{name}");
        formula(&world, name, version, &repository, url);
        github(&world, name, false, Some(("v0.0.1", "2001-01-01")));
    };
    let node = "https://nodejs.org/dist/v{v}/node-v{v}-linux-x64.tar.xz";
    vendor("node", "26.9.0", node);
    let files = r#"["linux-arm64","linux-x64","osx-arm64-tar","osx-x64-tar"]"#;
    server.serve(
        "/nodejs.org/dist/index.json",
        format!(
            r#"[{{"version":"v27.0.0","date":"2026-12-20","files":{files},"lts":false}},
                {{"version":"v26.15.1","date":"2026-12-10","files":{files},"lts":"Lithium"}},
                {{"version":"v26.9.0","date":"2026-09-01","files":{files},"lts":"Lithium"}}]"#
        ),
    );
    let docker = "https://download.docker.com/linux/static/stable/x86_64/docker-{v}.tgz";
    vendor("docker", "29.9.0", docker);
    server.serve(
        "/download.docker.com/linux/static/stable/x86_64/",
        r#"<a href="docker-29.10.1.tgz">docker-29.10.1.tgz</a>          2026-11-24 21:22:26       75MB
<a href="docker-29.10.2.tgz">docker-29.10.2.tgz</a>          2026-12-10 21:08:29       75MB
<a href="docker-29.10.2.tgz.sha256">docker-29.10.2.tgz.sha256</a>   2026-12-11 21:08:29        85B
"#,
    );
    let put_there = |file: &str, when: &str| {
        server.serve(file, "");
        server.answer_with(file, "Last-Modified", when);
    };
    vendor(
        "kubectl",
        "1.37.0",
        "https://dl.k8s.io/release/v{v}/bin/linux/amd64/kubectl.tar.gz",
    );
    server.serve("/dl.k8s.io/release/stable.txt", "v1.38.0");
    put_there(
        "/dl.k8s.io/release/v1.38.0/bin/linux/amd64/kubectl.tar.gz",
        "Wed, 16 Dec 2026 16:25:21 GMT",
    );
    vendor(
        "helm",
        "4.3.3",
        "https://get.helm.sh/helm-v{v}-linux-amd64.tar.gz",
    );
    server.serve("/get.helm.sh/helm-latest-version", "v4.3.3\n");
    put_there(
        "/get.helm.sh/helm-v4.3.3-linux-amd64.tar.gz",
        "Sun, 06 Dec 2026 22:15:58 GMT",
    );
    // Its source is on a host that is not asked.
    formula(
        &world,
        "go",
        "1.27.4",
        "https://go.googlesource.com/go",
        "https://go.dev/dl/go{v}.linux-amd64.tar.gz",
    );
    server.serve(
        "/go.dev/dl/",
        r#"[{"version":"go1.28rc1","stable":false},{"version":"go1.27.5","stable":true}]"#,
    );
    put_there(
        "/dl.google.com/go/go1.27.5.linux-amd64.tar.gz",
        "Tue, 08 Dec 2026 16:47:09 GMT",
    );
    server.redirect(
        "/go.dev/dl/go1.27.5.linux-amd64.tar.gz",
        &server.url("/dl.google.com/go/go1.27.5.linux-amd64.tar.gz"),
    );
    // Nobody to ask.
    formula(
        &world,
        "own",
        "1.0.0",
        "https://example.org/own",
        "https://example.org/own-{v}.tar.gz",
    );

    let looks = ask(&world, "2026-12-28");
    assert_eq!((looks.answered, looks.packages.len()), (8, 9), "{looks:#?}");
    assert!(looks.written && !looks.signed);
    let own = look(&looks, "own").unknown.as_deref();
    assert!(own.unwrap().starts_with("not asked: "), "{own:?}");
    assert!(
        text(&world).contains("schema = 1\nchecked = \"2026-12-28\"\n"),
        "{}",
        text(&world)
    );
    assert_eq!(
        lines(&world),
        [
            r#""docker" = { repository = "https://github.com/acme/docker", latest = "29.10.2", released = "2026-12-10", by = "file" }"#,
            r#""glab" = { repository = "https://gitlab.com/group/sub/glab", latest = "1.141.0", released = "2026-12-22" }"#,
            r#""go" = { repository = "https://go.googlesource.com/go", latest = "1.27.5", released = "2026-12-08", by = "file" }"#,
            r#""helm" = { repository = "https://github.com/acme/helm", latest = "4.3.3", released = "2026-12-06", by = "file" }"#,
            r#""kubectl" = { repository = "https://github.com/acme/kubectl", latest = "1.38.0", released = "2026-12-16", by = "file" }"#,
            r#""mkcert" = { repository = "https://github.com/acme/mkcert", latest = "1.4.4", released = "2022-04-26" }"#,
            r#""node" = { repository = "https://github.com/acme/node", latest = "26.15.1", released = "2026-12-10" }"#,
            r#""quiet" = { repository = "https://github.com/acme/quiet" }"#,
        ]
    );
    // No formula changed.
    let checks = world.check(&CheckOptions::default());
    assert!(checks.iter().all(|check| check.valid), "{checks:#?}");
    assert_eq!(of(&checks, "docker").version.as_deref(), Some("29.9.0"));
}

#[test]
fn what_does_not_answer_adds_nothing_and_clears_nothing() {
    let world = World::new();
    for name in ["old", "gone", "still"] {
        on_github(&world, name);
    }
    let release = Some(("v1.0.0", "2022-04-26"));
    github(&world, "old", true, release);
    github(&world, "still", false, release);
    ask(&world, "2026-12-07");
    assert!(lines(&world)[0].starts_with("\"gone\"") && lines(&world)[0].contains("missing"));
    let known = lines(&world);

    let known_of = |name: &str| known.iter().find(|l| l.starts_with(&format!("\"{name}\"")));
    let unknown = |why: &str, today: &str| {
        // Something else changed, so that it is written.
        let day = today.replace("-12-", "-11-");
        github(&world, "still", false, Some(("v1.0.0", &day)));
        let looks = ask(&world, today);
        assert!(looks.written && looks.answered == 1, "{why}: {looks:#?}");
        for name in ["old", "gone"] {
            let dated = known_of(name)
                .unwrap()
                .replace(" }", ", checked = \"2026-12-07\" }");
            assert!(lines(&world).contains(&dated), "{why}: {:?}", lines(&world));
            let said = look(&looks, name).unknown.as_ref().unwrap();
            assert!(said.starts_with("not known this time: "), "{said}");
            assert!(look(&looks, name).not_found.is_none());
        }
    };
    for (day, status) in (8..).zip([401, 403, 429, 451, 500, 503]) {
        answers(&world, "old", status);
        answers(&world, "gone", status);
        unknown(&status.to_string(), &format!("2026-12-{day:02}"));
    }
    for name in ["old", "gone"] {
        answers(&world, name, 200);
        world.server.serve(&api(name), "<html>Sorry</html>");
    }
    unknown("a page", "2026-12-20");
    world.server.serve(&api("old"), "{}");
    world.server.serve(&api("gone"), "[]");
    unknown("another document", "2026-12-21");

    // A good answer clears them, although the release is not known: that one keeps its day.
    let latest = format!("{}/releases/latest", api("old"));
    github(&world, "old", false, release);
    world.server.refuse(&latest, 500);
    github(&world, "gone", false, None);
    let looks = ask(&world, "2026-12-22");
    assert_eq!(
        lines(&world)[..2],
        [
            r#""gone" = { repository = "https://github.com/acme/gone" }"#,
            r#""old" = { repository = "https://github.com/acme/old", latest = "1.0.0", released = "2022-04-26", checked = "2026-12-07" }"#,
        ]
    );
    let why = look(&looks, "old").unknown.as_ref().unwrap();
    assert!(
        why.ends_with("/repos/acme/old/releases/latest answered 500"),
        "{why}"
    );
}

/// A service that takes the question and says nothing.
#[test]
fn nobody_waits_for_a_service_that_does_not_answer() {
    let world = World::new();
    on_github(&world, "tool");
    let silent = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let mirror = format!("http://{}", silent.local_addr().unwrap());
    std::thread::spawn(move || {
        for mut stream in silent.incoming().flatten() {
            std::thread::spawn(move || stream.read_to_end(&mut Vec::new()));
        }
    });
    let mut ferro = world.ferro();
    // Whatever the settings, a hundred projects must not take the night.
    let mut config = ferro.config.clone();
    config.download.timeout_secs = 300;
    config.download.retries = 9;
    let asked = crate::bumphealth::briefly(&config);
    assert_eq!((asked.timeout, asked.retries), (Duration::from_secs(20), 1));
    ferro.set_config("download.retries", "0").unwrap();
    ferro.set_config("download.timeout_secs", "1").unwrap();
    let registry = world.registry();
    let looks = ferro.look_at_projects(&registry, "2026-12-28", None, Some(&mirror));
    let looks = looks.unwrap();
    assert!(looks.packages[0].unknown.is_some() && looks.packages[0].not_found.is_none());
    // Nothing is known of anything: there is nothing to write.
    assert!(!looks.written && !file(&world).exists());
}

#[test]
fn what_is_seen_archived_or_not_found_is_sure_after_three_days_and_two_weeks() {
    let world = World::new();
    on_github(&world, "old");
    on_github(&world, "gone");
    github(&world, "old", true, None);
    let since = |today: &str| {
        let looks = ask(&world, today);
        let (old, gone) = (look(&looks, "old").clone(), look(&looks, "gone").clone());
        assert_eq!(gone.not_found, Some(404));
        assert_eq!(old.archived, gone.missing);
        assert_eq!(old.archived_since, gone.missing_since);
        (old.archived.len(), old.archived_since)
    };
    // Three times on one day are one.
    for _ in 0..3 {
        assert_eq!(since("2026-12-07"), (1, None));
    }
    assert_eq!(since("2026-12-14"), (2, None));
    assert_eq!(since("2026-12-20"), (2, None));
    let sure = (3, Some("2026-12-07".to_owned()));
    assert_eq!(since("2026-12-21"), sure);
    let before = text(&world);
    assert_eq!(since("2026-12-28"), sure);
    assert_eq!(text(&world), before);

    // It is there again, and no longer archived.
    github(&world, "old", false, None);
    github(&world, "gone", false, None);
    let looks = ask(&world, "2026-12-29");
    assert!(
        looks
            .packages
            .iter()
            .all(|p| p.archived.is_empty() && p.missing.is_empty())
    );
    assert!(!text(&world).contains("2026-12-07"));
    // Gone for good, as some say it.
    answers(&world, "gone", 410);
    let looks = ask(&world, "2026-12-30");
    assert_eq!(look(&looks, "gone").missing, ["2026-12-30"]);
}

#[test]
fn many_repositories_not_found_together_are_not_believed() {
    let world = World::new();
    for name in ["a", "b", "c", "d", "before"] {
        on_github(&world, name);
        github(&world, name, false, Some(("v1.0.0", "2022-04-26")));
    }
    answers(&world, "before", 404);
    ask(&world, "2026-12-07");
    let known = lines(&world);
    for name in ["a", "b", "c", "d"] {
        answers(&world, name, 404);
    }
    let looks = ask(&world, "2026-12-14");
    assert_eq!((looks.not_written, looks.answered), (4, 0));
    assert!(!looks.written);
    assert_eq!(lines(&world), known);
    // Three may be so.
    answers(&world, "d", 200);
    let looks = ask(&world, "2026-12-14");
    assert_eq!((looks.not_written, looks.answered), (0, 5));
    let missing = lines(&world);
    assert_eq!(missing.iter().filter(|l| l.contains("missing")).count(), 4);
    assert!(!missing[0].contains("latest"), "its release went with it");
}

#[test]
fn a_repository_that_moved_is_said_and_what_was_written_by_hand_stays() {
    let world = World::new();
    on_github(&world, "tool");
    github(&world, "tool", true, Some(("v1.0.0", "2022-04-26")));
    ask(&world, "2026-12-07");
    let by_hand = text(&world).replace(" }\n", ", instead = \"homebrew/other\" }\n");
    std::fs::write(file(&world), by_hand).unwrap();

    // As GitHub does: it answers at another address, with another name.
    let elsewhere = r#"{"full_name":"new-owner/tool","archived":true}"#;
    let elsewhere = world
        .server
        .serve("/api.github.com/repositories/42", elsewhere);
    world.server.redirect(&api("tool"), &elsewhere);
    let looks = ask(&world, "2026-12-14");
    let moved = look(&looks, "tool").moved.as_deref();
    assert_eq!(moved, Some("https://github.com/new-owner/tool"));
    let line = &lines(&world)[0];
    assert!(
        line.contains("\"2026-12-14\"") && line.ends_with("instead = \"homebrew/other\" }"),
        "{line}"
    );
    // It says nothing else of it: only the maintainer can tell whether it is the same.
    assert!(!text(&world).contains("new-owner"));

    // The address corrected, what was said of the old one is forgotten.
    let new = "https://github.com/New-Owner/tool";
    formula(&world, "tool", "1.0.0", new, &format!("{new}/{{v}}.tar.gz"));
    let project = "/api.github.com/repos/New-Owner/tool";
    // Not before the new one answers, though.
    let before = text(&world);
    world.server.refuse(project, 500);
    assert!(!ask(&world, "2026-12-20").written);
    assert_eq!(text(&world), before);
    world.server.refuse(project, 200);
    world
        .server
        .serve(project, r#"{"full_name":"new-owner/tool","archived":true}"#);
    let looks = ask(&world, "2026-12-21");
    // The same name, but for its capitals.
    assert_eq!(look(&looks, "tool").moved, None);
    assert_eq!(
        lines(&world),
        [
            r#""tool" = { repository = "https://github.com/New-Owner/tool", archived = ["2026-12-21"], instead = "homebrew/other" }"#
        ]
    );
}

#[test]
fn a_quiet_week_changes_not_one_byte() {
    use std::os::unix::fs::{MetadataExt, PermissionsExt};
    let world = World::new();
    on_github(&world, "tool");
    on_github(&world, "other");
    let release = Some(("v1.0.0", "2022-04-26"));
    github(&world, "tool", false, release);
    github(&world, "other", false, release);
    assert!(ask(&world, "2026-12-07").written);
    let (before, inode) = (text(&world), file(&world).metadata().unwrap().ino());
    // Even when one does not answer.
    answers(&world, "other", 500);
    for today in ["2026-12-07", "2026-12-14", "2026-12-27"] {
        assert!(!ask(&world, today).written, "{today}");
        assert_eq!(text(&world), before);
        assert_eq!(file(&world).metadata().unwrap().ino(), inode);
    }
    std::fs::set_permissions(file(&world), PermissionsExt::from_mode(0o640)).unwrap();
    // Three weeks old: that it is still so says something.
    assert!(ask(&world, "2026-12-28").written);
    assert!(text(&world).contains("checked = \"2026-12-28\"\n"));
    assert!(lines(&world)[0].ends_with("checked = \"2026-12-07\" }"));
    assert!(!lines(&world)[1].contains("checked"));
    let mode = file(&world).metadata().unwrap().permissions().mode();
    assert_eq!(mode & 0o777, 0o640);
    let beside = file(&world).parent().unwrap().read_dir().unwrap().count();
    assert_eq!(beside, 3, "nothing is left beside it");
}

#[test]
fn the_token_goes_to_the_api_of_github_and_nowhere_else() {
    let world = World::new();
    let elsewhere = TestServer::start();
    on_github(&world, "tool");
    github(&world, "tool", false, Some(("v1.0.0", "2022-04-26")));
    on_github(&world, "away");
    github(&world, "away", false, None);
    let latest = format!("{}/releases/latest", api("away"));
    let answer = r#"{"tag_name":"v2.0.0","published_at":"2026-01-02T00:00:00Z"}"#;
    let to = elsewhere.serve("/release", answer);
    world.server.refuse(&latest, 200);
    world.server.redirect(&latest, &to);
    let lab = "https://gitlab.com/acme/lab";
    formula(&world, "lab", "1.0.0", lab, &format!("{lab}/{{v}}.tar.gz"));
    // Its name is the beginning of the right one, and of another host.
    let near = "https://api.github.com.example.org/helm";
    formula(
        &world,
        "helm",
        "1.0.0",
        near,
        "https://get.helm.sh/helm-v{v}.tar.gz",
    );
    world
        .server
        .serve("/get.helm.sh/helm-latest-version", "v1.0.0");
    let file_of_helm = "/get.helm.sh/helm-v1.0.0.tar.gz";
    world.server.serve(file_of_helm, "");
    let looks = ask(&world, "2026-12-28");
    assert_eq!(look(&looks, "away").latest.as_deref(), Some("2.0.0"));

    let asked = world.server.asked();
    let mut with = 0;
    for path in &asked {
        let sent = world.server.asked_with(path, "authorization");
        if path.starts_with("/api.github.com/") {
            assert_eq!(sent, [format!("Bearer {SECRET}")], "{path}");
            with += 1;
        } else {
            assert_eq!(sent, [""; 0], "{path}");
        }
    }
    assert_eq!((with, asked.len()), (4, 7), "{asked:?}");
    // Redirected to another host, it is not given to it.
    assert_eq!(elsewhere.hits("/release"), 1);
    assert_eq!(elsewhere.asked_with("/release", "authorization"), [""; 0]);

    // Nor to anyone who reads what was said, or what was written.
    let said = format!("{looks:?}{}", serde_json::to_string(&looks).unwrap());
    assert!(!said.contains(SECRET));
    let mut pending = vec![world.dir.path().to_path_buf()];
    while let Some(directory) = pending.pop() {
        for entry in directory.read_dir().unwrap().flatten() {
            match entry.file_type().unwrap().is_dir() {
                true => pending.push(entry.path()),
                false => {
                    let held = std::fs::read(entry.path()).unwrap();
                    let held = String::from_utf8_lossy(&held).into_owned();
                    assert!(!held.contains(SECRET), "{:?}", entry.path());
                }
            }
        }
    }
    // Without one, nothing is said of who asks.
    let mirror = world.server.url("");
    let before = world.server.asked_with(&api("tool"), "authorization").len();
    let ferro = world.ferro();
    let looks = ferro.look_at_projects(&world.registry(), "2026-12-28", None, Some(&mirror));
    assert!(looks.unwrap().answered > 0);
    let after = world.server.asked_with(&api("tool"), "authorization").len();
    assert_eq!(before, after);
}

#[test]
fn a_file_that_cannot_be_read_is_not_written_again() {
    let world = World::new();
    on_github(&world, "tool");
    let ferro = world.ferro();
    let mirror = world.server.url("");
    let asking = || {
        let looks = ferro.look_at_projects(&world.registry(), "2026-12-28", None, Some(&mirror));
        looks.unwrap_err().to_string()
    };
    for text in ["schema = 2\n", "schema = 1\nchecked = \"2026-1"] {
        std::fs::write(file(&world), text).unwrap();
        let error = asking();
        assert!(
            error.contains("cannot read") && error.contains(PLACE),
            "{error}"
        );
        assert_eq!(std::fs::read_to_string(file(&world)).unwrap(), text);
    }
    assert_eq!(world.server.asked(), [""; 0]);
    std::fs::remove_dir_all(world.registry().join("formulas")).unwrap();
    assert!(asking().contains("is not a FERRO registry"));
}

#[test]
fn a_formula_that_cannot_be_read_does_not_lose_what_was_known() {
    let world = World::new();
    for name in ["tool", "other"] {
        on_github(&world, name);
        github(&world, name, false, Some(("v1.0.0", "2022-04-26")));
    }
    // The newest version speaks for the package.
    let of_old = "https://github.com/acme/former";
    let older = tool_formula(
        "tool",
        "0.9.0",
        "https://example.org/t.tar.gz",
        &"0".repeat(64),
        &[],
    )
    .replace(
        "license =",
        &format!("repository = \"{of_old}\"\nlicense ="),
    );
    std::fs::write(world.registry().join("formulas/tool/0.9.toml"), older).unwrap();
    ask(&world, "2026-12-07");
    assert!(lines(&world)[1].contains("acme/tool"));

    let broken = world.registry().join("formulas/other/other.toml");
    let good = std::fs::read(&broken).unwrap();
    std::fs::write(&broken, "schema = 1\n[package\n").unwrap();
    github(&world, "tool", false, Some(("v1.1.0", "2026-12-10")));
    let looks = ask(&world, "2026-12-14");
    assert!(looks.warnings.len() == 1 && looks.written);
    assert!(lines(&world)[0].ends_with("released = \"2022-04-26\", checked = \"2026-12-07\" }"));
    // It is there no more: neither is its line.
    std::fs::write(&broken, good).unwrap();
    std::fs::remove_dir_all(broken.parent().unwrap()).unwrap();
    assert!(ask(&world, "2026-12-15").written);
    assert_eq!(lines(&world).len(), 1);
}

#[test]
fn the_vendor_of_a_package_says_its_release_when_its_repository_is_gone() {
    let world = World::new();
    formula(
        &world,
        "kubectl",
        "1.38.0",
        "https://github.com/acme/kubectl",
        "https://dl.k8s.io/release/v{v}/kubectl.tar.gz",
    );
    world
        .server
        .serve("/dl.k8s.io/release/stable.txt", "v1.38.0");
    let there = "/dl.k8s.io/release/v1.38.0/kubectl.tar.gz";
    world.server.serve(there, "");
    // No day: it is not made up.
    let looks = ask(&world, "2026-12-07");
    let why = look(&looks, "kubectl").unknown.as_deref();
    assert_eq!(why, Some("not known this time: no day is given for 1.38.0"));
    let when = "Wed, 16 Dec 2026 16:25:21 GMT";
    world.server.answer_with(there, "Last-Modified", when);
    ask(&world, "2026-12-21");
    assert_eq!(
        lines(&world),
        [
            r#""kubectl" = { repository = "https://github.com/acme/kubectl", latest = "1.38.0", released = "2026-12-16", by = "file", missing = ["2026-12-07", "2026-12-21"] }"#
        ]
    );
}

#[test]
fn the_check_reads_what_is_said_of_the_projects() {
    let world = World::new();
    on_github(&world, "tool");
    on_github(&world, "other");
    let write = |packages: &str| {
        let text = format!("schema = 1\nchecked = \"2026-12-28\"\n[packages]\n{packages}");
        std::fs::write(file(&world), text).unwrap();
    };
    let line = |name: &str, more: &str| {
        format!("{name} = {{ repository = \"https://github.com/acme/{name}\"{more} }}\n")
    };
    let check = |path: PathBuf| {
        let options = CheckOptions::default();
        let checks = world.ferro().check_formulas(&[path], &options, &mut Silent);
        checks.unwrap()
    };
    let registry = || check(world.registry());
    let without = registry();
    write(&(line("tool", ", instead = \"other\"") + &line("other", ", instead = \"homebrew/x\"")));
    assert_eq!(registry(), without, "nothing to say of it");

    write(&(line("tool", ", instead = \"absent\"") + &line("former", "")));
    let checks = registry();
    assert!(checks.iter().all(|check| check.valid), "{checks:#?}");
    let about = &checks[0];
    assert!(about.file.ends_with(PLACE) && !about.to_sign());
    assert_eq!(
        about.notes,
        [
            "formulas/PROJECTS.health is about `former`, which this registry does not have",
            "formulas/PROJECTS.health says to use `absent` in place of `tool`: this registry does not have it",
        ]
    );
    // Of one formula, only what keeps the file from being read.
    let alone = world.registry().join("formulas/tool/tool.toml");
    assert_eq!(check(alone.clone()).len(), 1);

    write("tool = 3\n");
    for checks in [registry(), check(alone)] {
        let wrong: Vec<_> = checks.iter().filter(|check| !check.valid).collect();
        assert!(
            wrong.len() == 1 && wrong[0].file.ends_with(PLACE),
            "{wrong:?}"
        );
    }
    // A link is said once.
    std::fs::rename(file(&world), world.dir.path().join("elsewhere")).unwrap();
    std::os::unix::fs::symlink("../../elsewhere", file(&world)).unwrap();
    let checks = registry();
    let wrong: Vec<_> = checks.iter().filter(|check| !check.valid).collect();
    assert_eq!(wrong.len(), 1, "{wrong:?}");
    assert!(wrong[0].problems[0].contains("link"), "{wrong:?}");
}

/// It is signed with the formulas, and refused if it changes.
#[test]
fn the_file_is_signed_with_the_registry() {
    let world = World::new();
    on_github(&world, "tool");
    github(&world, "tool", false, Some(("v1.0.0", "2022-04-26")));
    let key = world.dir.path().join("key");
    let public = crate::generate_key(&key).unwrap().to_string();
    crate::sign_registry(&world.registry(), &key, 30).unwrap();
    let mut ferro = world.ferro();
    let source = world.registry().display().to_string();
    let added = ferro.tap_add("acme", &source, Some(&public)).unwrap();
    assert_eq!(added.projects, None);

    let looks = ask(&world, "2026-12-28");
    assert!(looks.written && looks.signed);
    let info = || world.ferro().tap_info("acme").unwrap();
    assert!(matches!(
        info().signature,
        Some(crate::SignatureStatus::Invalid { .. })
    ));
    assert_eq!(info().projects, None, "what is not signed says nothing");
    crate::sign_registry(&world.registry(), &key, 30).unwrap();
    let known = crate::TapProjects::Known {
        checked: "2026-12-28".to_owned(),
        packages: 1,
    };
    assert_eq!(info().projects, Some(known));
}

/// The reason nothing is known of `name` this time.
fn unknown<'a>(looks: &'a ProjectsLook, name: &str) -> &'a str {
    look(looks, name).unknown.as_deref().unwrap()
}

/// One repository, several things published: `releases/latest` is any of them.
#[test]
fn the_release_of_another_thing_of_the_repository_is_not_that_of_the_package() {
    let world = World::new();
    let repository = "https://github.com/acme/tool";
    let of = |tag: &str| format!("{repository}/releases/download/{tag}/tool.tar.gz");
    formula(&world, "tool", "5.8.3", repository, &of("tool%2Fv{v}"));
    github(&world, "tool", false, Some(("tool/v5.9.0", "2026-10-08")));
    ask(&world, "2026-12-07");
    let known = r#""tool" = { repository = "https://github.com/acme/tool", latest = "5.9.0", released = "2026-10-08""#;
    assert_eq!(lines(&world), [format!("{known} }}")]);

    // Older or newer than the package, it is of something else, and the maintainer knows.
    for tag in ["lib/v0.22.0", "v9.0.0"] {
        github(&world, "tool", true, Some((tag, "2026-12-13")));
        let looks = ask(&world, "2026-12-14");
        assert_eq!(
            unknown(&looks, "tool"),
            format!(
                "not known this time: its latest release ({tag}) may be of something else: its formula has tool/v5.8.3"
            )
        );
        // The rest was answered.
        let line = &lines(&world)[0];
        assert!(
            line.starts_with(known) && line.contains("archived"),
            "{line}"
        );
        assert!(line.ends_with("checked = \"2026-12-07\" }"), "{line}");
    }

    // However the address is written, and whatever is there.
    let parsed = |repository: &str, url: &str| {
        formula(&world, "tool", "5.8.3", repository, url);
        let file = world.registry().join("formulas/tool/tool.toml");
        crate::check::formula_of(&file).unwrap().1
    };
    let release = crate::bump::released_version;
    let lab = "https://gitlab.com/acme/tool";
    for (repository, url) in [
        (repository, of("tool/v{v}")),
        ("https://github.com/Acme/Tool.git", of("tool/v{v}")),
        (
            repository,
            format!("{repository}/archive/refs/tags/tool/v{{v}}.tar.gz"),
        ),
        (
            repository,
            format!("{repository}/archive/tool/v{{v}}.tar.gz"),
        ),
        (
            lab,
            format!("{lab}/-/releases/tool%2Fv{{v}}/downloads/tool.tar.gz"),
        ),
        (lab, format!("{lab}/-/archive/tool%2Fv{{v}}/tool.tar.gz")),
    ] {
        let formula = parsed(repository, &url);
        assert_eq!(release("tool/v5.8.4", &formula).as_deref(), Ok("5.8.4"));
        assert!(release("lib/v5.8.4", &formula).is_err(), "{url}");
    }
    // A digit in what precedes the version is not the version.
    let formula = parsed(repository, &of("b3sum-{v}"));
    assert_eq!(release("b3sum-6.0.0", &formula).as_deref(), Ok("6.0.0"));
    assert!(release("b2sum-6.0.0", &formula).is_err());
    // Its addresses do not say: every tag will do.
    for url in [
        "https://example.org/tool-{v}.tar.gz".to_owned(),
        of("stable"),
        // Nor do those of another repository, or of a branch.
        "https://github.com/acme/tool-builds/releases/download/tool-{v}/tool.tar.gz".to_owned(),
        "https://github.com/acme/made/releases/download/tool-{v}/tool.tar.gz".to_owned(),
        format!("{repository}/archive/refs/heads/tool/v{{v}}.tar.gz"),
        // Written by mistake.
        of("%a\u{20ac}"),
    ] {
        let formula = parsed(repository, &url);
        assert_eq!(release("lib/v6.0.0", &formula).as_deref(), Ok("6.0.0"));
    }
}

#[test]
fn a_release_without_a_version_is_not_the_end_of_the_releases() {
    let world = World::new();
    on_github(&world, "tool");
    github(&world, "tool", false, Some(("v1.2.3", "2026-01-01")));
    ask(&world, "2026-12-07");
    let known = lines(&world);
    for tag in ["nightly", "v1.2.3.4.5"] {
        github(&world, "tool", false, Some((tag, "2026-12-13")));
        let looks = ask(&world, "2026-12-14");
        assert_eq!(
            unknown(&looks, "tool"),
            format!("not known this time: its latest release ({tag}) names no version")
        );
        assert!(!look(&looks, "tool").answered && !looks.written);
        assert_eq!(lines(&world), known);
    }
}

/// What a project calls its release, or the address in a formula, must not cost the others
/// their lines.
#[test]
fn what_the_file_does_not_take_is_not_written_there() {
    let world = World::new();
    let release = Some(("v1.0.0", "2022-04-26"));
    for name in ["tool", "other"] {
        on_github(&world, name);
        github(&world, name, false, release);
    }
    ask(&world, "2026-12-07");
    let by_hand = text(&world).replace(" }\n", ", instead = \"homebrew/x\" }\n");
    std::fs::write(file(&world), by_hand).unwrap();
    let known = lines(&world);
    let long = format!("v2.0.0-{}", "a".repeat(100));
    github(&world, "tool", false, Some((&long, "2026-12-13")));
    github(&world, "other", false, Some(("v1.1.0", "2026-12-13")));
    let looks = ask(&world, "2026-12-14");
    let why = unknown(&looks, "tool");
    assert!(
        why.starts_with("not written down: `2.0.0-aaa")
            && why.ends_with("is not written as a version"),
        "{why}"
    );
    assert!(looks.written && looks.answered == 1);
    assert!(lines(&world)[0].contains("latest = \"1.1.0\""));
    let dated = known[1].replace(", instead", ", checked = \"2026-12-07\", instead");
    assert_eq!(lines(&world)[1], dated);
    // The next week, as if nothing had been.
    github(&world, "tool", false, Some(("v2.0.1", "2026-12-20")));
    assert_eq!(ask(&world, "2026-12-21").answered, 2);
    assert!(lines(&world)[1].contains("latest = \"2.0.1\""));

    // `formula check` takes these addresses.
    let good = lines(&world);
    for odd in [
        "https://gitlab.com/acme/o'tool",
        "https://gitlab.com/acme/o`tool",
        "HTTPS://go.googlesource.com/go",
    ] {
        formula(
            &world,
            "tool",
            "1.0.0",
            odd,
            "https://go.dev/dl/go{v}.tar.gz",
        );
        let name = odd.trim_start_matches("https://gitlab.com/acme/");
        let project = format!("/gitlab.com/api/v4/projects/acme%2F{name}");
        let answer = format!(r#"{{"path_with_namespace":"acme/{name}"}}"#);
        world.server.serve(&project, answer);
        let page = r#"[{"version":"go1.27.5","stable":true}]"#;
        world.server.serve("/go.dev/dl/", page);
        let its = "/go.dev/dl/go1.27.5.tar.gz";
        world.server.serve(its, "");
        let when = "Tue, 08 Dec 2026 16:47:09 GMT";
        world.server.answer_with(its, "Last-Modified", when);
        assert!(
            world
                .check(&CheckOptions::default())
                .iter()
                .all(|c| c.valid)
        );
        let looks = ask(&world, "2026-12-22");
        let why = unknown(&looks, "tool");
        let expected = format!("not written down: `{odd}` is not the address of a repository");
        assert_eq!(why, expected);
        // What was known of the former address is not said of this one.
        assert_eq!(look(&looks, "tool").latest, None);
        assert!(!looks.written);
        assert_eq!(lines(&world), good, "{odd}");
    }
}

/// The last guard: whatever makes the whole of it unreadable, what was there stays.
#[test]
fn a_file_that_could_not_be_read_back_is_not_written() {
    let world = World::new();
    on_github(&world, "tool");
    github(&world, "tool", false, Some(("v1.0.0", "2022-04-26")));
    // The lines of formulas that cannot be read are kept, each with a day more.
    let broken = world.registry().join("formulas/other/other.toml");
    std::fs::create_dir_all(broken.parent().unwrap()).unwrap();
    std::fs::write(broken, "schema = 1\n[package\n").unwrap();
    let mut before = "schema = 1\nchecked = \"2026-12-07\"\n[packages]\n".to_owned();
    for number in 0.. {
        let line =
            format!("p{number} = {{ repository = \"https://github.com/acme/p{number}\" }}\n");
        if before.len() + line.len() > 1024 * 1024 {
            break;
        }
        before.push_str(&line);
    }
    std::fs::write(file(&world), &before).unwrap();
    let mirror = world.server.url("");
    let ferro = world.ferro();
    let looks = ferro.look_at_projects(&world.registry(), "2026-12-14", None, Some(&mirror));
    let error = looks.unwrap_err().to_string();
    assert!(
        error.contains("cannot write") && error.contains("larger than"),
        "{error}"
    );
    assert_eq!(text(&world), before);
}

#[test]
fn a_package_withdrawn_until_a_better_version_is_there_keeps_its_line() {
    let world = World::new();
    for name in ["tool", "other"] {
        on_github(&world, name);
        github(&world, name, true, Some(("v1.0.0", "2022-04-26")));
    }
    ask(&world, "2026-12-07");
    let by_hand = text(&world).replace(" }\n", ", instead = \"homebrew/x\" }\n");
    std::fs::write(file(&world), by_hand).unwrap();
    let formula = world.registry().join("formulas/tool/tool.toml");
    let withdrawal = world.registry().join("formulas/tool/1.0.0.withdrawn");
    let better = std::fs::read(&formula).unwrap();
    std::fs::remove_file(&formula).unwrap();
    let why = "schema = 1\nname = \"tool\"\nversion = \"1.0.0\"\ndate = \"2026-12-10\"\nseverity = \"broken\"\nreason = \"it loses data\"\n";
    std::fs::write(&withdrawal, why).unwrap();
    let looks = ask(&world, "2026-12-14");
    assert!(looks.written && looks.packages.len() == 1, "{looks:?}");
    assert_eq!(
        lines(&world)[1],
        r#""tool" = { repository = "https://github.com/acme/tool", latest = "1.0.0", released = "2022-04-26", archived = ["2026-12-07"], checked = "2026-12-07", instead = "homebrew/x" }"#
    );
    // Nobody is invited to remove it by hand.
    let checks = world.check(&CheckOptions::default());
    assert!(
        checks.iter().all(|check| check.notes.is_empty()),
        "{checks:?}"
    );

    std::fs::remove_file(&withdrawal).unwrap();
    std::fs::write(&formula, better).unwrap();
    ask(&world, "2026-12-21");
    let line = &lines(&world)[1];
    assert!(
        line.contains(r#"archived = ["2026-12-07", "2026-12-21"], instead = "homebrew/x""#),
        "{line}"
    );
    // Neither a formula nor a withdrawal: it is not of this registry any more.
    std::fs::remove_dir_all(formula.parent().unwrap()).unwrap();
    ask(&world, "2026-12-28");
    assert_eq!(lines(&world).len(), 1);
}

/// `formulas/*` names it with the packages.
#[test]
fn the_file_can_be_named_and_is_not_a_formula() {
    let world = World::new();
    on_github(&world, "tool");
    github(&world, "tool", false, Some(("v1.0.0", "2022-04-26")));
    ask(&world, "2026-12-28");
    let check = |paths: &[PathBuf]| {
        let options = CheckOptions::default();
        let checks = world.ferro().check_formulas(paths, &options, &mut Silent);
        checks.unwrap()
    };
    let all: Vec<PathBuf> = (world.registry().join("formulas").read_dir().unwrap())
        .map(|entry| entry.unwrap().path())
        .collect();
    assert_eq!(all.len(), 2);
    for (paths, count) in [(vec![file(&world)], 1), (all.clone(), 2)] {
        let checks = check(&paths);
        assert_eq!(checks.len(), count);
        let about: Vec<_> = checks.iter().filter(|c| c.about_projects()).collect();
        assert!(about.len() == 1 && about[0].notes.is_empty(), "{checks:?}");
        assert!(checks.iter().all(|check| check.valid), "{checks:?}");
        let look = BumpOptions {
            check: true,
            ..BumpOptions::default()
        };
        world.server.redirect(
            "/github.com/acme/tool/releases/latest",
            &world
                .server
                .serve("/github.com/acme/tool/releases/tag/v1.0.0", ""),
        );
        let bumps = bump(&world, &paths, &look);
        assert_eq!(bumps.len(), count - 1);
        assert!(
            bumps.iter().all(|bump| bump.status == "current"),
            "{bumps:?}"
        );
    }

    // What is wrong with it is said once, and what is only to be known too.
    let absent = text(&world).replace("\"tool\"", "\"absent\"");
    std::fs::write(file(&world), absent).unwrap();
    for paths in [
        vec![file(&world)],
        all.clone(),
        vec![world.registry(), file(&world)],
    ] {
        let checks = check(&paths);
        let said: Vec<_> = checks.iter().flat_map(|check| &check.notes).collect();
        assert!(
            said.len() == 1 && said[0].contains("`absent`"),
            "{checks:?}"
        );
    }
    let elsewhere = world.dir.path().join("elsewhere");
    std::fs::write(file(&world), "schema = 2\n").unwrap();
    for link in [false, true] {
        if link {
            std::fs::rename(file(&world), &elsewhere).unwrap();
            std::os::unix::fs::symlink(&elsewhere, file(&world)).unwrap();
        }
        for paths in [vec![file(&world)], all.clone(), vec![world.registry()]] {
            let checks = check(&paths);
            let said: Vec<_> = checks.iter().flat_map(|check| &check.problems).collect();
            let why = if link {
                "link"
            } else {
                "schema 2 needs a newer ferro"
            };
            assert!(said.len() == 1 && said[0].contains(why), "{checks:?}");
        }
    }
}

/// It speaks of every package: whoever signs a part of them does not sign it.
#[test]
fn no_delegation_but_that_of_everything_signs_the_file() {
    for pattern in ["p*", "pro*", "projects.health", "*"] {
        let world = World::new();
        on_github(&world, "tool");
        github(&world, "tool", false, Some(("v1.0.0", "2022-04-26")));
        let registry = world.registry();
        let of = |name: &str| {
            let key = world.dir.path().join(name);
            let public = crate::generate_key(&key).unwrap().to_string();
            (key, public)
        };
        let ((key, public), (theirs, team)) = (of("key"), of("theirs"));
        crate::sign_registry(&registry, &key, 30).unwrap();
        let packages = [pattern.to_owned()];
        crate::delegate_registry(&registry, &key, "team", Some(&team), &packages, None, 30)
            .unwrap();
        crate::sign_delegation(&registry, &theirs, "team", 30).unwrap();
        let mut ferro = world.ferro();
        let source = registry.display().to_string();
        ferro.tap_add("acme", &source, Some(&public)).unwrap();

        let looks = ask(&world, "2026-12-28");
        let everything = pattern == "*";
        let delegation = looks.delegation.as_deref();
        assert_eq!(delegation, everything.then_some("team"), "{pattern}");
        // As it is told to.
        let sign = |theirs_too: bool| match theirs_too {
            true => crate::sign_delegation(&registry, &theirs, "team", 30).unwrap(),
            false => crate::sign_registry(&registry, &key, 30).unwrap(),
        };
        sign(everything);
        let valid = || {
            let info = world.ferro().tap_info("acme").unwrap();
            let valid = matches!(info.signature, Some(crate::SignatureStatus::Valid { .. }));
            assert_eq!(valid, info.projects.is_some() && info.formulas == 1);
            valid
        };
        assert!(valid(), "{pattern}");
        // The team says nothing of a package it was not given.
        let false_facts = text(&world).replace("1.0.0", "9.9.9");
        std::fs::write(file(&world), false_facts).unwrap();
        sign(true);
        assert_eq!(valid(), everything, "{pattern}");
    }
}
