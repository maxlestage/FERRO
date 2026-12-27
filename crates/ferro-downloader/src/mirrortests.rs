use std::time::Duration;

use ferro_testkit::{TempDir, TestServer, sha256};

use super::*;
use crate::{Options, Small};

/// A mirror in a directory, a server where things are published, and where they are received.
struct Two {
    dir: TempDir,
    published: TestServer,
}

fn digest(content: &str) -> Sha256Hex {
    Sha256Hex::parse(&sha256(content.as_bytes())).unwrap()
}

fn downloader(mirror: Option<Mirror>) -> Downloader {
    let options = Options {
        timeout: Duration::from_secs(5),
        retries: 0,
    };
    Downloader::new(options).unwrap().with_mirror(mirror)
}

impl Two {
    fn new() -> Two {
        let two = Two {
            dir: TempDir::new("mirror"),
            published: TestServer::start(),
        };
        fs::create_dir_all(two.dir.path().join("mirror")).unwrap();
        two
    }

    fn put(&self, name: &str, content: &str) {
        let file = self.dir.path().join("mirror").join(name);
        fs::create_dir_all(file.parent().unwrap()).unwrap();
        fs::write(file, content).unwrap();
    }

    fn mirror(&self, only: bool) -> Mirror {
        let place = self.dir.path().join("mirror");
        Mirror::new(place.to_str().unwrap(), only)
            .unwrap()
            .with(&self.published.url("/api/"), "homebrew")
    }

    /// What is received of the file whose content is `tool`.
    fn known(&self, downloader: &Downloader) -> Result<String, String> {
        let url = self.published.url("/tool");
        let to = self.dir.path().join("received/tool");
        let file = downloader
            .known(&url, &digest("tool"), &to, &mut |_, _| {})
            .map_err(|e| e.of("jq").to_string())?;
        assert_eq!(file.path, to);
        let left = fs::read_dir(to.parent().unwrap()).unwrap();
        assert_eq!(left.count(), 1, "nothing beside it");
        let content = fs::read_to_string(&to).unwrap();
        assert_eq!(file.sha256, digest(&content));
        Ok(content)
    }

    fn named(&self, downloader: &Downloader, name: &str) -> Result<(String, bool), String> {
        let url = self.published.url(name);
        let to = self.dir.path().join("received/catalog");
        let ask = Ask {
            etag: Some("\"here\""),
            ..Ask::default()
        };
        let answer = downloader.ask(&url, &ask, &to, &mut |_, _| {});
        match answer.map_err(|e| e.to_string())? {
            Answer::File {
                from,
                etag,
                mirrored,
                ..
            } => {
                assert_eq!(from, url);
                assert!(!mirrored || etag.is_none());
                Ok((fs::read_to_string(&to).unwrap(), mirrored))
            }
            Answer::Unchanged => Err("unchanged".to_owned()),
        }
    }
}

#[test]
fn a_file_with_a_digest_comes_from_the_mirror_first() {
    let two = Two::new();
    two.published.serve("/tool", "tool");
    // It does not have it: it is not said to be anywhere else than where it is published.
    assert_eq!(
        two.known(&downloader(Some(two.mirror(false)))).unwrap(),
        "tool"
    );
    assert_eq!(two.published.hits("/tool"), 1);
    let error = two.known(&downloader(Some(two.mirror(true)))).unwrap_err();
    let mirror = two.dir.path().join("mirror");
    let mirror = mirror.display();
    for said in [
        &*two.published.url("/tool"),
        &format!("the mirror {mirror} does not have it"),
        &format!("`ferro mirror update {mirror} jq`"),
    ] {
        assert!(error.contains(said), "{error}");
    }

    two.put(&Mirror::file(&digest("tool")), "tool");
    for only in [false, true] {
        assert_eq!(
            two.known(&downloader(Some(two.mirror(only)))).unwrap(),
            "tool"
        );
    }
    assert_eq!(two.published.hits("/tool"), 1);
}

#[test]
fn a_mirror_that_lies_is_not_believed() {
    let two = Two::new();
    two.published.serve("/tool", "tool");
    two.put(&Mirror::file(&digest("tool")), "something else");
    let error = two.known(&downloader(Some(two.mirror(true)))).unwrap_err();
    assert!(error.contains("has a wrong one"), "{error}");
    assert!(!two.dir.path().join("received/tool").exists());
    assert_eq!(
        two.known(&downloader(Some(two.mirror(false)))).unwrap(),
        "tool"
    );
    // What is asked follows the rule of all addresses, whatever the mirror has.
    let to = two.dir.path().join("received/tool");
    let refused = downloader(Some(two.mirror(false))).known(
        "https://me:secret@example.com/tool",
        &digest("tool"),
        &to,
        &mut |_, _| {},
    );
    assert!(matches!(refused, Err(DownloadError::Url(_))), "{refused:?}");
}

#[test]
fn a_catalog_comes_from_the_mirror_when_it_cannot_be_had() {
    let two = Two::new();
    let name = "/api/internal/one.json";
    let old = |only| two.named(&downloader(Some(two.mirror(only))), name);
    assert!(old(false).unwrap_err().contains("404"));
    assert!(old(true).unwrap_err().contains("does not have it"));
    two.put("homebrew/internal/one.json", "old");
    assert_eq!(old(false).unwrap(), ("old".to_owned(), true));
    two.published.serve(name, "new");
    assert_eq!(old(false).unwrap(), ("new".to_owned(), false));
    let asked = two.published.asked().len();
    assert_eq!(old(true).unwrap(), ("old".to_owned(), true));
    assert_eq!(two.published.asked().len(), asked);
    // What is published elsewhere, or leads out of the directory, is not in the mirror.
    two.put("other.json", "other");
    for elsewhere in ["/other.json", "/api/../other.json", "/apiother.json"] {
        let answer = two.named(&downloader(Some(two.mirror(false))), elsewhere);
        assert!(answer.is_err(), "{elsewhere}: {answer:?}");
    }
}

#[test]
fn nothing_else_is_asked_when_only_the_mirror_may_be() {
    let two = Two::new();
    let url = two.published.serve("/other", "other");
    let nowhere = Mirror::new("", true);
    assert!(Mirror::new("", false).is_none());
    for mirror in [Some(two.mirror(true)), nowhere] {
        let downloader = downloader(mirror);
        let to = two.dir.path().join("received/other");
        let refused = |error: DownloadError| {
            assert!(matches!(error, DownloadError::MirrorOnly { .. }), "{error}");
        };
        refused(downloader.download(&url, &to, &mut |_, _| {}).unwrap_err());
        refused(downloader.resolve(&url).unwrap_err());
        refused(downloader.modified(&url).unwrap_err());
        let questions = vec![(url.clone(), "{}".to_owned())];
        let posted = downloader.post(questions, 1, 100, |_, _| Ok::<(), DownloadError>(()));
        refused(posted.unwrap_err());
        let small = downloader.first_of(vec![vec![url.clone()]], 1, 100, Duration::from_secs(5));
        assert!(matches!(
            small[..],
            [Small::Failed(DownloadError::MirrorOnly { .. })]
        ));
        assert_eq!(downloader.sizes(vec![(url.clone(), Vec::new())], 1), [None]);
    }
    assert!(two.published.asked().is_empty());
}

#[test]
fn a_mirror_that_is_not_there_changes_nothing() {
    let two = Two::new();
    two.published.serve("/tool", "tool");
    let gone = two.dir.path().join("unplugged");
    let gone = |only| downloader(Mirror::new(gone.to_str().unwrap(), only));
    assert_eq!(two.known(&gone(false)).unwrap(), "tool");
    let error = two.known(&gone(true)).unwrap_err();
    assert!(error.contains("unplugged is not there"), "{error}");

    // A server is not waited for again and again.
    let server = TestServer::start();
    let place = Mirror::file(&digest("tool"));
    server.refuse(&format!("/{place}"), 500);
    let broken = downloader(Mirror::new(&server.url("/"), false));
    for _ in 0..2 {
        assert_eq!(two.known(&broken).unwrap(), "tool");
    }
    assert_eq!(server.asked().len(), 1);
    // One that does not have it can have the next one.
    let server = TestServer::start();
    let there = downloader(Mirror::new(&server.url("/"), false));
    assert_eq!(two.known(&there).unwrap(), "tool");
    server.serve(&format!("/{place}"), "tool");
    let asked = two.published.asked().len();
    assert_eq!(two.known(&there).unwrap(), "tool");
    assert_eq!(two.published.asked().len(), asked);
}

/// One command has several downloaders, and waits once for a mirror that says nothing.
#[test]
fn a_mirror_that_says_nothing_is_waited_for_once() {
    let two = Two::new();
    two.published.serve("/tool", "tool");
    let server = TestServer::start();
    let place = format!("/{}", Mirror::file(&digest("tool")));
    server.serve(&place, "tool");
    server.hold(&place);
    let state = MirrorState::default();
    let asker = |only| {
        let options = Options {
            timeout: Duration::from_secs(1),
            retries: 3,
        };
        let mirror = Mirror::new(&server.url("/"), only).unwrap().sharing(&state);
        Downloader::new(options).unwrap().with_mirror(Some(mirror))
    };
    for _ in 0..3 {
        assert_eq!(two.known(&asker(false)).unwrap(), "tool");
    }
    assert_eq!(server.hits(&place), 1);
    // To have it put there would change nothing.
    let error = two.known(&asker(true)).unwrap_err();
    assert!(error.contains("does not answer"), "{error}");
    assert!(!error.contains("ferro mirror update"), "{error}");
    server.release(&place);
}

/// What is under a digest is only known once it is read, and there may be no end to it.
#[test]
fn a_file_too_large_does_not_keep_the_right_one_from_coming() {
    let two = Two::new();
    two.published.serve("/tool", "tool");
    let name = Mirror::file(&digest("tool"));
    two.put(&name, "");
    let file = two.dir.path().join("mirror").join(&name);
    let file = File::options().write(true).open(file).unwrap();
    file.set_len(LARGEST as u64 + 1).unwrap();
    assert_eq!(
        two.known(&downloader(Some(two.mirror(false)))).unwrap(),
        "tool"
    );

    // A disk that is full before its end.
    #[cfg(target_os = "linux")]
    {
        file.set_len(100).unwrap();
        fs::remove_dir_all(two.dir.path().join("received")).unwrap();
        fs::create_dir(two.dir.path().join("received")).unwrap();
        let part = two.dir.path().join("received/tool.mirror.part");
        std::os::unix::fs::symlink("/dev/full", part).unwrap();
        assert_eq!(
            two.known(&downloader(Some(two.mirror(false)))).unwrap(),
            "tool"
        );
        assert_eq!(two.published.hits("/tool"), 2);
    }
}

#[test]
fn a_file_of_a_mirror_is_read_within_its_limit() {
    let two = Two::new();
    let to = two.dir.path().join("received/one");
    let read = |limit| {
        let found = downloader(Some(two.mirror(false))).from_mirror("one.json", limit, &to);
        found.unwrap().map(|file| file.bytes)
    };
    assert_eq!(read(100), None);
    two.put("one.json", "12345");
    assert_eq!((read(5), read(4)), (Some(5), None));
    fs::create_dir(two.dir.path().join("mirror/directory")).unwrap();
    let directory = downloader(Some(two.mirror(false))).from_mirror("directory", 5, &to);
    assert_eq!(directory.unwrap(), None);
}

#[test]
fn sizes_are_told_without_the_files() {
    let two = Two::new();
    let there = two.published.serve("/tool", "tool");
    let gone = two.published.url("/gone");
    let ask = |url: &str| {
        (
            url.to_owned(),
            vec![("User-Agent".to_owned(), "one".to_owned())],
        )
    };
    let sizes = downloader(None).sizes(vec![ask(&there), ask(&gone), ask(&there)], 2);
    assert_eq!(sizes, [Some(4), None, Some(4)]);
    assert_eq!(
        two.published.asked_with("/tool", "user-agent"),
        ["one", "one"]
    );
}
