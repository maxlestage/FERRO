//! The screens, painted in a buffer, and what each key asks for: without any terminal nor
//! any installation.

use std::time::Instant;

use ferro_session::messages::{
    Ask, Card, Change, End, Found, Homebrew, How, Id, Kind, Lists, Note, Reason, Row, Service,
    Source, Step, Tell, Trouble, Want, What,
};
use ratatui::Terminal;
use ratatui::backend::TestBackend;
use ratatui::crossterm::event::{KeyCode, KeyModifiers};
use ratatui::style::Color;

use super::draw::wrap;
use super::*;

const PLAIN: Theme = Theme { colors: false };

fn painted(app: &App, theme: Theme, width: u16, height: u16) -> ratatui::buffer::Buffer {
    let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
    terminal.draw(|frame| draw(frame, app, theme)).unwrap();
    terminal.backend().buffer().clone()
}

fn screen(app: &App, width: u16, height: u16) -> String {
    let buffer = painted(app, PLAIN, width, height);
    let rows = buffer.content.chunks(usize::from(width));
    let line = |cells: &[ratatui::buffer::Cell]| -> String {
        let line: String = cells.iter().map(|cell| cell.symbol()).collect();
        line.trim_end().to_owned()
    };
    rows.map(line).collect::<Vec<_>>().join("\n")
}

/// Fails with the screen when it does not show one of these.
#[track_caller]
fn shows(app: &App, (width, height): (u16, u16), texts: &[&str]) {
    let screen = screen(app, width, height);
    for text in texts {
        assert!(screen.contains(text), "no {text:?} in\n{screen}");
    }
}

fn id(name: &str, source: Source, kind: Kind) -> Id {
    Id {
        name: name.to_owned(),
        source,
        kind,
    }
}

fn row(name: &str, source: Source, version: &str, newer: Option<&str>) -> Row {
    Row {
        id: id(name, source, Kind::Package),
        registry: (source == Source::Ferro).then(|| "official".to_owned()),
        version: version.to_owned(),
        installed: true,
        newer: newer.map(str::to_owned),
        notes: Vec::new(),
        about: format!("The {name}"),
        needed_by: 0,
    }
}

fn noted(mut row: Row, what: What, text: &str) -> Row {
    row.notes.push(Note {
        what,
        text: text.to_owned(),
    });
    row
}

fn lists() -> Lists {
    let firefox = Row {
        id: id("firefox", Source::Homebrew, Kind::Application),
        ..row("firefox", Source::Homebrew, "150.0", Some("151.0"))
    };
    Lists {
        installed: vec![
            row("ripgrep", Source::Ferro, "14.1", Some("15.0")),
            noted(
                row("oldssl", Source::Ferro, "1.0", None),
                What::Withdrawn,
                "withdrawn: it lets anybody in",
            ),
            Row {
                needed_by: 3,
                ..row("node", Source::Homebrew, "26.1", Some("26.2"))
            },
            noted(
                row("jq", Source::Homebrew, "1.7", Some("1.8")),
                What::Pinned,
                "pinned at 1.7",
            ),
            noted(
                row("xclip", Source::Homebrew, "0.13", None),
                What::Leaving,
                "disabled by Homebrew: is unmaintained",
            ),
            noted(firefox, What::Held, "held: 151.0 came out 2 days ago"),
            row("zsh", Source::Homebrew, "5.9", None),
        ],
        services: vec![Service {
            id: id("redis", Source::Homebrew, Kind::Package),
            version: "8.0".to_owned(),
            running: true,
            state: "running, pid 42".to_owned(),
        }],
        homebrew: Homebrew::Followed {
            prefix: "/opt/homebrew".to_owned(),
        },
        complete: true,
        unknown: None,
    }
}

/// With these lists, and nothing asked for yet.
fn app() -> App {
    let mut app = App::new();
    app.hear(Tell::Lists(lists()));
    app.asks.clear();
    app
}

fn press(app: &mut App, key: KeyCode) {
    app.press(key, KeyModifiers::NONE);
}

fn text(app: &mut App, text: &str) {
    text.chars().for_each(|c| press(app, KeyCode::Char(c)));
}

fn interrupt(app: &mut App) {
    app.press(KeyCode::Char('c'), KeyModifiers::CONTROL);
}

fn installs(name: &str, version: &str, asked: bool) -> Change {
    Change {
        id: id(name, Source::Homebrew, Kind::Package),
        how: How::Install {
            version: version.to_owned(),
        },
        asked,
    }
}

/// The plan of `ffmpeg` with `others` packages that it needs.
fn plan(others: usize) -> Card {
    let mut changes: Vec<Change> = (0..others)
        .map(|n| installs(&format!("lib{n}"), "1.0", false))
        .collect();
    changes.push(installs("ffmpeg", "8.1", true));
    Card {
        want: Want::Install(id("ffmpeg", Source::Homebrew, Kind::Package)),
        changes,
        prefix: Some("/opt/homebrew".to_owned()),
        warnings: vec!["ffmpeg conflicts with ffmpeg-full".to_owned()],
        elsewhere: Vec::new(),
        command: "ferro install ffmpeg".to_owned(),
        changed: false,
    }
}

/// Agreed to, and being done.
fn at_work(others: usize) -> App {
    let mut app = app();
    let card = plan(others);
    app.hear(Tell::Plan { number: 7, card });
    press(&mut app, KeyCode::Char('y'));
    assert_eq!(app.asks, [Ask::Go { plan: 7 }]);
    app.asks.clear();
    app
}

#[test]
fn the_four_views() {
    let mut app = App::new();
    let [Ask::Lists, Ask::Search { number: 1, text }] = &app.asks[..] else {
        panic!("{:?}", app.asks)
    };
    assert_eq!(text, "");
    shows(&app, (80, 24), &["[Updates]", "Reading the installation"]);
    app.hear(Tell::Lists(lists()));
    let wide = (100, 24);
    // What is withdrawn is there too: it must not stay.
    shows(
        &app,
        wide,
        &[
            "FERRO [Updates 5] Installed 7  Find  Services 1",
            "↑ ripgrep 14.1 → 15.0   official",
            "oldssl  1.0",
            "withdrawn",
            "node    26.1 → 26.2   Homebrew",
            "jq      1.7 → 1.8     Homebrew    pinned",
            "firefox 150.0 → 151.0 Application held",
        ],
    );
    let screen = screen(&app, 100, 24);
    assert!(
        !screen.contains("zsh") && !screen.contains("xclip"),
        "{screen}"
    );
    press(&mut app, KeyCode::Tab);
    shows(
        &app,
        wide,
        &["[Installed 7]", "zsh", "on its way out", "1 of 7"],
    );
    // All there is to say of the one selected.
    (0..4).for_each(|_| press(&mut app, KeyCode::Down));
    shows(
        &app,
        wide,
        &["disabled by Homebrew: is unmaintained · The xclip"],
    );
    press(&mut app, KeyCode::Home);
    (0..2).for_each(|_| press(&mut app, KeyCode::Char('j')));
    shows(&app, wide, &["needed by 3 · The node"]);
    press(&mut app, KeyCode::Right);
    assert_eq!(app.view, View::Find);
    shows(&app, wide, &["Looking…"]);
    press(&mut app, KeyCode::Char('l'));
    shows(
        &app,
        wide,
        &["[Services 1]", "● redis 8.0 Homebrew running, pid 42"],
    );
    press(&mut app, KeyCode::Right);
    assert_eq!(app.view, View::Updates);
    press(&mut app, KeyCode::BackTab);
    assert_eq!(app.view, View::Services);
    press(&mut app, KeyCode::Char('h'));
    assert_eq!(app.view, View::Find);

    // Where to begin, on the first view.
    let mut new = App::new();
    new.hear(Tell::Lists(Lists {
        complete: true,
        ..Lists::default()
    }));
    let begin = "No package is installed: see Find.";
    shows(&new, (60, 15), &["[Updates 0]", begin]);

    // Not said before it is known.
    let mut partial = App::new();
    let first = Lists {
        installed: vec![row("zsh", Source::Homebrew, "5.9", None)],
        complete: false,
        ..lists()
    };
    partial.hear(Tell::Lists(first.clone()));
    shows(&partial, wide, &["[Updates]", "Looking for newer versions"]);
    partial.hear(Tell::Lists(Lists {
        complete: true,
        ..first
    }));
    shows(
        &partial,
        wide,
        &["[Updates 0]", "Everything is up to date."],
    );
}

#[test]
fn each_key_asks_for_its_action() {
    let mut app = app();
    let asked = |app: &mut App| -> Option<Want> {
        let want = app.asks.drain(..).find_map(|ask| match ask {
            Ask::Plan(want) => Some(want),
            _ => None,
        });
        // Refused, for the next one.
        if want.is_some() {
            press(app, KeyCode::Esc);
            assert_eq!(app.asks.pop(), Some(Ask::Stop));
            app.hear(Tell::End(End {
                stopped: true,
                ..End::default()
            }));
            assert!(app.dialog.is_none() && !app.quit);
        }
        want
    };
    let ripgrep = id("ripgrep", Source::Ferro, Kind::Package);
    for key in [KeyCode::Char('u'), KeyCode::Enter] {
        press(&mut app, key);
        shows(&app, (80, 24), &["Looking at what updating ripgrep means"]);
        assert_eq!(asked(&mut app), Some(Want::Upgrade(ripgrep.clone())));
    }
    press(&mut app, KeyCode::Char('d'));
    assert_eq!(asked(&mut app), Some(Want::Remove(ripgrep.clone())));
    press(&mut app, KeyCode::Char('U'));
    assert_eq!(asked(&mut app), Some(Want::UpgradeAll));
    // Withdrawn, and nothing newer.
    press(&mut app, KeyCode::Down);
    press(&mut app, KeyCode::Char('u'));
    assert_eq!(asked(&mut app), None);
    shows(&app, (80, 24), &["withdrawn: it lets anybody in"]);

    press(&mut app, KeyCode::Tab);
    press(&mut app, KeyCode::End);
    press(&mut app, KeyCode::Char('u'));
    assert_eq!(asked(&mut app), None);
    shows(&app, (80, 24), &["zsh is up to date."]);
    press(&mut app, KeyCode::Char('d'));
    let zsh = id("zsh", Source::Homebrew, Kind::Package);
    assert_eq!(asked(&mut app), Some(Want::Remove(zsh)));

    app.view = View::Services;
    let redis = id("redis", Source::Homebrew, Kind::Package);
    press(&mut app, KeyCode::Char('s'));
    assert_eq!(asked(&mut app), Some(Want::Stop(redis.clone())));
    let mut stopped = lists();
    stopped.services[0].running = false;
    app.hear(Tell::Lists(stopped));
    press(&mut app, KeyCode::Char('s'));
    assert_eq!(asked(&mut app), Some(Want::Start(redis)));

    press(&mut app, KeyCode::Char('r'));
    assert!(matches!(
        app.asks[..],
        [Ask::Retry, Ask::Lists, Ask::Search { .. }]
    ));
    press(&mut app, KeyCode::Char('q'));
    assert!(app.quit);
}

#[test]
fn the_filter_and_the_search() {
    let mut app = app();
    text(&mut app, "/NODE");
    shows(&app, (80, 24), &["filter: NODE", "/NODE_", "node"]);
    assert_eq!(app.items().len(), 1);
    press(&mut app, KeyCode::Backspace);
    press(&mut app, KeyCode::Enter);
    // `q` is a key again.
    assert!(!app.typing);
    text(&mut app, "/xyz");
    shows(&app, (80, 24), &["Nothing matches."]);
    press(&mut app, KeyCode::Esc);
    assert!(!app.quit);

    app.view = View::Find;
    app.asks.clear();
    text(&mut app, "/jq");
    let [
        Ask::Search { number: 2, .. },
        Ask::Search {
            number: 3,
            text: last,
        },
    ] = &app.asks[..]
    else {
        panic!("{:?}", app.asks)
    };
    assert_eq!(last, "jq");
    let found = |number, name: &str| {
        let rows = vec![
            Row {
                installed: false,
                ..row(name, Source::Homebrew, "1.8", None)
            },
            row("ripgrep", Source::Ferro, "14.1", None),
        ];
        Tell::Found(Found {
            number,
            rows,
            more: true,
            notes: vec!["Homebrew's list was not read: no network".to_owned()],
            partial: false,
        })
    };
    // Of a text that is no longer there.
    app.hear(found(2, "j"));
    shows(&app, (80, 24), &["search: jq… ", "Looking…"]);
    app.hear(found(3, "jq"));
    shows(
        &app,
        (80, 24),
        &[
            "search: jq",
            "! Homebrew's list was not read: no network",
            "✓ ripgrep",
            "there are others: type more of the name",
        ],
    );
    app.asks.clear();
    press(&mut app, KeyCode::Down);
    press(&mut app, KeyCode::Enter);
    press(&mut app, KeyCode::Char('i'));
    assert!(app.asks.is_empty());
    shows(&app, (80, 24), &["ripgrep is already installed."]);
    press(&mut app, KeyCode::Up);
    press(&mut app, KeyCode::Char('i'));
    let jq = id("jq", Source::Homebrew, Kind::Package);
    assert_eq!(app.asks, [Ask::Plan(Want::Install(jq))]);
    // Not the line of an earlier search, that the next one replaces.
    press(&mut app, KeyCode::Esc);
    app.hear(Tell::End(End::default()));
    text(&mut app, "/x");
    press(&mut app, KeyCode::Enter);
    app.asks.clear();
    press(&mut app, KeyCode::Char('i'));
    assert!(app.asks.is_empty());
    shows(&app, (80, 24), &["Looking for jqx…"]);
    app.hear(found(app.found.number + 1, "jqx"));
    let jqx = id("jqx", Source::Homebrew, Kind::Package);
    assert_eq!(app.asks, [Ask::Plan(Want::Install(jqx))]);

    // Pasted, it is a text and not as many keys.
    let mut app = super::App::new();
    app.paste("q");
    assert!(!app.quit && app.search.is_empty());
    app.view = View::Find;
    press(&mut app, KeyCode::Char('/'));
    app.paste("a\nqb");
    assert_eq!(app.search, "aqb");
}

#[test]
fn what_is_here_is_found_before_what_is_downloaded() {
    let mut app = app();
    app.view = View::Find;
    let offered = |name: &str, source| Row {
        installed: false,
        ..row(name, source, "1.0", None)
    };
    let own = ["jql", "jqx"].map(|name| offered(name, Source::Ferro));
    let all = [&[offered("jq", Source::Homebrew)][..], &own[..]].concat();
    let found = |app: &App, rows: &[Row], partial| {
        Tell::Found(Found {
            number: app.searches,
            rows: rows.to_vec(),
            partial,
            ..Found::default()
        })
    };
    text(&mut app, "/jq");
    press(&mut app, KeyCode::Enter);
    let first = found(&app, &own, true);
    app.hear(first.clone());
    assert!(app.expects());
    shows(
        &app,
        (80, 24),
        &[
            "search: jq ",
            "catalog is being downloaded",
            ">  jql",
            "jqx",
        ],
    );
    // It can be installed: the network is not needed for it.
    press(&mut app, KeyCode::Down);
    app.asks.clear();
    // Those that come after it do not take its place under the cursor.
    let last = found(&app, &all, false);
    app.hear(last.clone());
    shows(&app, (80, 24), &["   jq ", ">  jqx"]);
    assert!(!app.expects() && !screen(&app, 80, 24).contains("downloaded"));
    press(&mut app, KeyCode::Char('i'));
    let jqx = id("jqx", Source::Ferro, Kind::Package);
    assert_eq!(app.asks, [Ask::Plan(Want::Install(jqx))]);

    // Asked for before anything was found: the first one of them all is meant, not the first
    // one that comes.
    app.hear(Tell::End(End::default()));
    app.press(KeyCode::Char('r'), KeyModifiers::NONE);
    press(&mut app, KeyCode::Home);
    press(&mut app, KeyCode::Char('i'));
    app.asks.clear();
    let first = found(&app, &own, true);
    app.hear(first);
    assert!(app.asks.is_empty());
    let last = found(&app, &all, false);
    app.hear(last);
    let jq = id("jq", Source::Homebrew, Kind::Package);
    assert_eq!(app.asks, [Ask::Plan(Want::Install(jq))]);
}

#[test]
fn the_lists_are_those_of_now_whatever_is_not_known() {
    let mut app = app();
    app.view = View::Installed;
    press(&mut app, KeyCode::Down);
    // One was removed, and a catalog is awaited.
    let mut less = lists();
    less.installed.remove(0);
    less.complete = false;
    // The same one stays selected, whichever view is shown when they come.
    app.view = View::Find;
    app.hear(Tell::Lists(less.clone()));
    app.view = View::Installed;
    let wide = (80, 24);
    shows(&app, wide, &[" Updates [Installed 6]", ">  oldssl"]);
    assert!(!screen(&app, 80, 24).contains("ripgrep"));

    // It could not be had: that they are up to date is not said.
    (less.complete, less.unknown) = (true, Some("no network".to_owned()));
    less.installed
        .iter_mut()
        .for_each(|row| (row.newer, row.notes) = (None, Vec::new()));
    app.hear(Tell::Lists(less));
    let unknown = "The newer versions of Homebrew's are not known: r tries again";
    press(&mut app, KeyCode::Down);
    press(&mut app, KeyCode::Char('u'));
    shows(&app, wide, &[">  node", unknown]);
    press(&mut app, KeyCode::Up);
    press(&mut app, KeyCode::Char('u'));
    shows(&app, wide, &["oldssl is up to date."]);
    app.view = View::Updates;
    app.message = None;
    let screen = screen(&app, 80, 24);
    assert!(
        screen.contains("[Updates]") && screen.contains(&format!("! {unknown} (no network)")),
        "{screen}"
    );
    assert!(!screen.contains("up to date"), "{screen}");
}

#[test]
fn a_plan_is_read_before_it_is_agreed_to() {
    let mut app = app();
    let card = plan(43);
    app.hear(Tell::Plan { number: 7, card });
    shows(
        &app,
        (80, 24),
        &[
            " Install ffmpeg? ",
            "44 packages: ffmpeg 8.1, and 43 others that go with it",
            "From Homebrew, in /opt/homebrew",
            "! ffmpeg conflicts with ffmpeg-full",
            "The same in a terminal:",
            "  ferro install ffmpeg",
            "+ lib0 1.0",
            "↑↓ 1-",
            ">[ Cancel ]  [ Install 44 packages ]",
        ],
    );
    // All of it can be read, down to the last line and not further.
    (0..200).for_each(|_| press(&mut app, KeyCode::PageDown));
    shows(&app, (80, 24), &["+ ffmpeg 8.1", ">[ Cancel ]", "of 50"]);
    press(&mut app, KeyCode::Up);
    let screen = screen(&app, 80, 24);
    assert!(!screen.contains("+ ffmpeg 8.1"), "{screen}");
    // Neither an unknown key nor Enter agrees.
    press(&mut app, KeyCode::Char('x'));
    press(&mut app, KeyCode::Char('i'));
    assert!(app.dialog.is_some());
    press(&mut app, KeyCode::Enter);
    assert!(app.dialog.is_none() && app.work.is_none() && app.asks.is_empty());
    shows(&app, (80, 24), &["Cancelled. Nothing was changed."]);

    for agree in [&[KeyCode::Right, KeyCode::Enter][..], &[KeyCode::Char('o')]] {
        let card = plan(0);
        app.hear(Tell::Plan { number: 8, card });
        shows(&app, (80, 24), &["[ Install ]"]);
        agree.iter().for_each(|key| press(&mut app, *key));
        assert_eq!(std::mem::take(&mut app.asks), [Ask::Go { plan: 8 }]);
        app.hear(Tell::End(End::default()));
        app.asks.clear();
    }
    for refuse in [KeyCode::Esc, KeyCode::Char('n'), KeyCode::Char('q')] {
        let card = plan(0);
        app.hear(Tell::Plan { number: 9, card });
        press(&mut app, refuse);
        assert!(app.asks.is_empty() && !app.quit && app.dialog.is_none());
    }

    // Changed meanwhile: it is asked again, and a name being typed does not agree.
    let mut app = at_work(1);
    app.view = View::Find;
    text(&mut app, "/p");
    app.asks.clear();
    let card = Card {
        changed: true,
        ..plan(2)
    };
    app.hear(Tell::Plan { number: 8, card });
    shows(
        &app,
        (80, 24),
        &[
            "The plan changed meanwhile. Here is the new one.",
            "3 packages",
        ],
    );
    text(&mut app, "y");
    assert!(app.asks.is_empty() && app.dialog.is_some());
    press(&mut app, KeyCode::Tab);
    press(&mut app, KeyCode::Enter);
    assert_eq!(app.asks, [Ask::Go { plan: 8 }]);
}

#[test]
fn what_a_plan_says_of_each_kind_of_change() {
    let mut app = app();
    let firefox = id("firefox", Source::Homebrew, Kind::Application);
    let left = |name: &str, reason| Trouble {
        reason,
        name: Some(name.to_owned()),
        text: "why".to_owned(),
        commands: vec![format!("ferro upgrade {name}")],
    };
    let card = Card {
        want: Want::UpgradeAll,
        changes: vec![
            Change {
                id: firefox.clone(),
                how: How::Replace {
                    from: "150.0".to_owned(),
                    to: "151.0".to_owned(),
                },
                asked: true,
            },
            Change {
                id: id("libx", Source::Ferro, Kind::Package),
                how: How::Remove {
                    version: "1.0".to_owned(),
                },
                asked: false,
            },
        ],
        warnings: vec!["jq is pinned at 1.7: left alone".to_owned()],
        elsewhere: vec![
            left("docker", Reason::Administrator),
            left("adobe", Reason::Maker),
            left("made", Reason::Build),
        ],
        command: "ferro upgrade homebrew/cask/firefox".to_owned(),
        ..plan(0)
    };
    app.hear(Tell::Plan { number: 1, card });
    shows(
        &app,
        (80, 30),
        &[
            " Update everything? ",
            "2 packages and applications",
            "Those of Homebrew are in /opt/homebrew",
            "! jq is pinned at 1.7: left alone",
            "! Left out: docker needs the administrator.",
            "  ferro upgrade docker",
            "! Left out: a program of its maker installs adobe.",
            "! Left out: made is built from source.",
            "↑ firefox 150.0 → 151.0",
            "- libx 1.0",
        ],
    );
    let card = Card {
        want: Want::Remove(firefox.clone()),
        changes: vec![Change {
            id: firefox,
            how: How::Remove {
                version: "151.0".to_owned(),
            },
            asked: true,
        }],
        ..plan(0)
    };
    app.hear(Tell::Plan { number: 2, card });
    shows(
        &app,
        (80, 24),
        &[
            "Uninstall firefox?",
            "Your documents are not touched.",
            "- firefox 151.0",
        ],
    );
    let card = Card {
        want: Want::UpgradeAll,
        changes: Vec::new(),
        ..plan(0)
    };
    app.hear(Tell::Plan { number: 3, card });
    shows(&app, (80, 24), &["There is nothing to do.", ">[ Close ]"]);
    press(&mut app, KeyCode::Char('y'));
    assert!(app.asks.is_empty() && app.work.is_none());
}

#[test]
fn homebrew_is_asked_about_and_not_now_does_nothing() {
    let mut app = app();
    let there = Homebrew::There {
        prefix: "/opt/homebrew".to_owned(),
    };
    app.hear(Tell::Lists(Lists {
        homebrew: there,
        ..lists()
    }));
    shows(&app, (80, 24), &["Homebrew's packages are not followed: f"]);
    let prefix = "/opt/homebrew".to_owned();
    let asked = Want::UpgradeAll;
    press(&mut app, KeyCode::Char('U'));
    app.asks.clear();
    app.hear(Tell::Homebrew {
        prefix: prefix.clone(),
    });
    shows(
        &app,
        (80, 24),
        &[
            " You already have Homebrew. ",
            "FERRO can keep up to date what it installed. Nothing is moved, removed",
            "or installed again. Homebrew stays, and works as before.",
            ">[ Not now ]  [ Let FERRO take care of it ]",
        ],
    );
    press(&mut app, KeyCode::Enter);
    assert!(app.asks.is_empty() && app.dialog.is_none());
    app.hear(Tell::Followed);
    assert_eq!(app.asks, [Ask::Lists], "what was refused is not planned");

    // Agreed to: what was asked for is planned next.
    app.asks.clear();
    press(&mut app, KeyCode::Char('U'));
    app.hear(Tell::Homebrew { prefix });
    press(&mut app, KeyCode::Char('y'));
    assert_eq!(app.asks.pop(), Some(Ask::Follow));
    app.asks.clear();
    app.hear(Tell::Followed);
    assert_eq!(app.asks, [Ask::Lists, Ask::Plan(asked)]);

    // By itself, from its key.
    app = super::App::new();
    app.hear(Tell::Lists(Lists {
        homebrew: Homebrew::There {
            prefix: String::new(),
        },
        ..lists()
    }));
    press(&mut app, KeyCode::Char('f'));
    press(&mut app, KeyCode::Char('y'));
    assert_eq!(app.asks.last(), Some(&Ask::Follow));
}

#[test]
fn the_work_is_followed_and_stopped() {
    let mut app = at_work(3);
    shows(&app, (80, 24), &["Working…", "Esc stop after this package"]);
    app.hear(Tell::Waiting);
    shows(
        &app,
        (80, 24),
        &["Another FERRO is changing this installation."],
    );
    app.hear(Tell::Together(4));
    shows(&app, (80, 24), &["Downloading 4 packages"]);
    let bytes = |package: &str, received: u64, total| Tell::Bytes {
        package: package.to_owned(),
        received: received << 20,
        total,
    };
    let step = |package: &str, step| Tell::Step {
        package: package.to_owned(),
        step,
    };
    app.hear(bytes("lib0", 1, Some(2 << 20)));
    app.hear(bytes("lib1", 12, Some(31 << 20)));
    app.hear(bytes("lib2", 3, None));
    let all = [
        "Downloading 1 of 4 · lib0 · 1.0 of 2.0 MB",
        "  lib1 · 12.0 of 31.0 MB",
        "  lib2 · 3.0 MB",
    ];
    shows(&app, (80, 24), &all);
    app.hear(step("lib0", Step::Ready));
    shows(
        &app,
        (80, 24),
        &["Downloading 2 of 4 · lib1 · 12.0 of 31.0 MB"],
    );
    app.hear(step("lib0", Step::Install));
    shows(&app, (80, 24), &["Installing 1 of 4 · lib0"]);

    // The lists are read meanwhile, and another action waits its turn.
    press(&mut app, KeyCode::Down);
    press(&mut app, KeyCode::Char('d'));
    assert!(app.asks.is_empty());
    shows(&app, (80, 24), &["2 of 5", "One thing at a time"]);
    press(&mut app, KeyCode::Char('q'));
    assert!(!app.quit);
    shows(
        &app,
        (80, 24),
        &["Esc stops it, Ctrl+C stops it and quits."],
    );
    press(&mut app, KeyCode::Esc);
    assert_eq!(app.asks, [Ask::Stop]);
    shows(
        &app,
        (80, 24),
        &["Stopping after this package. Installing 1 of 4"],
    );
    app.asks.clear();
    app.hear(Tell::End(End {
        done: vec![
            installs("lib0", "1.0", false),
            installs("lib1", "1.0", false),
        ],
        left: vec![
            installs("lib2", "1.0", false),
            installs("ffmpeg", "8.1", true),
        ],
        stopped: true,
        ..End::default()
    }));
    let said = [
        "Stopped after 2 of 4 packages. Those 2 are installed.",
        "✓ lib0 1.0 installed",
        "Not done, as it was before:",
        "+ ffmpeg 8.1",
    ];
    shows(&app, (80, 24), &said);
    assert!(matches!(app.asks[..], [Ask::Lists, Ask::Search { .. }]));
    press(&mut app, KeyCode::Enter);
    assert!(app.dialog.is_none() && !app.quit);
    press(&mut app, KeyCode::Char('w'));
    shows(&app, (80, 24), &said);
}

#[test]
fn how_it_ends_is_said() {
    let mut app = at_work(0);
    app.hear(Tell::End(End {
        done: vec![installs("ffmpeg", "8.1", true)],
        ..End::default()
    }));
    assert!(app.dialog.is_none(), "all went well: a line is enough");
    shows(&app, (80, 24), &["Done: ffmpeg 8.1 installed."]);

    let mut app = at_work(0);
    app.hear(Tell::End(End {
        left: vec![installs("ffmpeg", "8.1", true)],
        troubles: vec![Trouble {
            reason: Reason::Failed,
            name: Some("ffmpeg".to_owned()),
            text: "integrity check failed".to_owned(),
            commands: Vec::new(),
        }],
        ..End::default()
    }));
    shows(
        &app,
        (80, 24),
        &[
            "Not done. Nothing was changed.",
            "! integrity check failed",
            "+ ffmpeg 8.1",
        ],
    );

    // Ctrl+C stops, and quits only then, with the end said outside.
    let mut app = at_work(1);
    interrupt(&mut app);
    assert!(!app.quit && app.asks == [Ask::Stop]);
    app.hear(Tell::End(End {
        left: plan(1).changes,
        stopped: true,
        ..End::default()
    }));
    assert!(app.quit);
    assert_eq!(app.farewell[0], "Stopped. Nothing was changed.");
    // What is left to do by hand is not lost with the screen, nor a warning when all is done.
    for (done, left) in [(1, 1), (2, 0)] {
        let mut app = at_work(1);
        interrupt(&mut app);
        let by_hand = "tool is not finished. To type yourself: sudo rm -r /x";
        app.hear(Tell::Warning(by_hand.to_owned()));
        let changes = plan(1).changes;
        app.hear(Tell::End(End {
            done: changes[..done].to_vec(),
            left: changes[done..].to_vec(),
            stopped: left > 0,
            ..End::default()
        }));
        assert!(app.quit);
        assert_eq!(app.farewell[1], by_hand, "{:?}", app.farewell);
    }
    // Nor when nothing is left to be told but that.
    let mut app = at_work(0);
    app.hear(Tell::Warning("slow server".to_owned()));
    app.hear(Tell::End(End {
        done: vec![installs("ffmpeg", "8.1", true)],
        ..End::default()
    }));
    assert!(app.dialog.is_none());
    press(&mut app, KeyCode::Char('w'));
    let read = screen(&app, 80, 24);
    assert_eq!(read.matches("slow server").count(), 1, "{read}");
    // A removal is not left in the middle.
    let mut app = super::App::new();
    let card = Card {
        want: Want::Remove(id("jq", Source::Homebrew, Kind::Package)),
        ..plan(0)
    };
    app.hear(Tell::Plan { number: 1, card });
    press(&mut app, KeyCode::Char('y'));
    app.asks.clear();
    app.hear(Tell::Step {
        package: "jq".to_owned(),
        step: Step::Remove,
    });
    press(&mut app, KeyCode::Esc);
    shows(&app, (80, 24), &["This is not stopped in the middle."]);
    // The session is asked all the same: it may be waiting again by now.
    assert_eq!(std::mem::take(&mut app.asks), [Ask::Stop]);
    interrupt(&mut app);
    shows(&app, (80, 24), &["Quitting once this is done"]);
    assert!(app.asks == [Ask::Stop] && !app.quit);
    app.hear(Tell::End(End::default()));
    assert!(app.quit);
}

#[test]
fn what_is_not_done_here_gives_its_command() {
    for (reason, title) in [
        (Reason::Administrator, "This needs the administrator."),
        (Reason::Maker, "This runs a program of its maker."),
        (Reason::Build, "This is built from source."),
    ] {
        let mut app = app();
        app.hear(Tell::Trouble(Trouble {
            reason,
            name: Some("tool".to_owned()),
            text: "tool writes in /Library".to_owned(),
            commands: vec!["ferro install homebrew/cask/tool".to_owned()],
        }));
        let command = "  ferro install homebrew/cask/tool";
        shows(&app, (60, 15), &[title, "tool writes in /Library", command]);
        press(&mut app, KeyCode::Char('y'));
        assert!(app.asks.is_empty());
        press(&mut app, KeyCode::Enter);
        assert!(app.dialog.is_none());
    }
}

#[test]
fn the_warnings_of_the_engine_are_in_the_interface() {
    let mut app = app();
    press(&mut app, KeyCode::Char('w'));
    shows(
        &app,
        (80, 24),
        &["Nothing was done, and there is no warning."],
    );
    press(&mut app, KeyCode::Down);
    let long = format!("the registry test is not readable: {}", "very ".repeat(30));
    for _ in 0..2 {
        app.hear(Tell::Warning(long.clone()));
    }
    app.hear(Tell::Warning("another one".to_owned()));
    shows(&app, (80, 24), &["! another one (w reads all 2)"]);
    press(&mut app, KeyCode::Char('w'));
    shows(
        &app,
        (80, 24),
        &["! the registry test is not readable: very", "! another one"],
    );
}

#[test]
fn a_warning_is_on_the_screen_until_it_was_read() {
    let mut app = app();
    let warn = |app: &mut App, text: &str| app.hear(Tell::Warning(text.to_owned()));
    let bottom = |app: &App| screen(app, 80, 24).contains("(w reads ");
    warn(&mut app, "no network");
    assert!(bottom(&app));
    press(&mut app, KeyCode::Char('w'));
    press(&mut app, KeyCode::Enter);
    assert!(!bottom(&app));
    // Said again, it was read already; another one was not.
    warn(&mut app, "no network");
    assert!(!bottom(&app));
    warn(&mut app, "another one");
    shows(&app, (80, 24), &["! another one (w reads all 2)"]);
    // What is still true when everything is looked at again is said again.
    press(&mut app, KeyCode::Char('r'));
    assert!(!bottom(&app));
    warn(&mut app, "no network");
    shows(&app, (80, 24), &["! no network (w reads all 2)"]);
    press(&mut app, KeyCode::Char('w'));
    shows(&app, (80, 24), &["! another one", "! no network"]);
}

#[test]
fn a_download_that_is_tried_again_is_said_while_it_is() {
    let again = || Tell::Again("download failed, trying again: it was cut".to_owned());
    // Nothing is at work: what comes of it is said.
    let mut idle = app();
    idle.hear(again());
    assert!(idle.warnings.is_empty());

    let mut app = at_work(0);
    let bytes = Tell::Bytes {
        package: "ffmpeg".to_owned(),
        received: 1 << 20,
        total: None,
    };
    app.hear(bytes.clone());
    app.hear(again());
    let said = "download failed, trying again: it was cut";
    shows(&app, (80, 24), &["Downloading · ffmpeg", said]);
    app.hear(bytes);
    assert!(!screen(&app, 80, 24).contains(said));
    app.hear(again());
    // Why it is not done is read first, then what was warned of.
    (0..30).for_each(|n| app.hear(Tell::Warning(format!("warning {n}"))));
    app.hear(Tell::End(End {
        left: plan(0).changes,
        troubles: vec![Trouble {
            reason: Reason::Failed,
            name: None,
            text: "the server does not answer".to_owned(),
            commands: Vec::new(),
        }],
        ..End::default()
    }));
    shows(
        &app,
        (60, 15),
        &["! the server does not answer", "! warning 0"],
    );
    assert!(!screen(&app, 80, 24).contains("trying again"));
}

#[test]
fn a_narrow_terminal_shows_what_matters() {
    let small = (60, 15);
    let mut app = app();
    shows(
        &app,
        small,
        &[
            "FERRO [Updates 5] Installed 7  Find  Services 1",
            "ripgrep",
            "14.1 → 15.0",
            "firefox",
            "held",
            "u update · U all · ←→ views · / filter · q quit",
        ],
    );
    for view in View::ALL {
        app.view = view;
        screen(&app, 60, 15);
        // Nor does it fail where there is no room for anything.
        for (width, height) in [(1, 1), (5, 3), (20, 6), (300, 80)] {
            screen(&app, width, height);
        }
    }
    let card = plan(43);
    app.hear(Tell::Plan { number: 1, card });
    let answers = ">[ Cancel ]  [ Install 44 packages ]";
    shows(
        &app,
        small,
        &["Install ffmpeg?", answers, "44 packages:", "↑↓ 1-"],
    );
    for (width, height) in [(1, 2), (5, 3), (20, 6)] {
        screen(&app, width, height);
    }
    let mut work = at_work(1);
    work.hear(Tell::Waiting);
    shows(&work, small, &["This will start", "when it is done."]);
    let mut question = super::App::new();
    question.hear(Tell::Homebrew {
        prefix: "/home/linuxbrew/.linuxbrew".to_owned(),
    });
    shows(
        &question,
        small,
        &[
            "Homebrew stays, and",
            ">[ Not now ]  [ Let FERRO take care of it ]",
        ],
    );
}

#[test]
fn without_colors_nothing_is_lost() {
    let mut app = app();
    let card = plan(1);
    app.hear(Tell::Plan { number: 1, card });
    let colored = |theme| {
        let buffer = painted(&app, theme, 80, 24);
        buffer
            .content
            .iter()
            .any(|cell| cell.fg != Color::Reset || cell.bg != Color::Reset)
    };
    assert!(colored(Theme { colors: true }));
    assert!(!colored(PLAIN));
}

#[test]
fn a_long_list_is_painted_quickly() {
    let mut app = super::App::new();
    let installed = (0..10_000).map(|n| row(&format!("p{n}"), Source::Homebrew, "1", None));
    app.hear(Tell::Lists(Lists {
        installed: installed.collect(),
        ..lists()
    }));
    app.view = View::Installed;
    press(&mut app, KeyCode::End);
    shows(&app, (80, 24), &[">  p9999 1", "10000 of 10000"]);
    press(&mut app, KeyCode::PageUp);
    shows(&app, (80, 24), &[">  p9989 1", "9990 of 10000"]);
    // 20 ms are enough, not optimised. The quickest of several is compared with 50 times that:
    // a machine that does something else is slow for some of them, and not that slow for all.
    let mut times = (0..20).map(|_| {
        let begun = Instant::now();
        drop(screen(&app, 80, 24));
        begun.elapsed()
    });
    assert!(times.any(|time| time.as_secs() < 1));
}

#[test]
fn texts_are_cut_between_words() {
    assert_eq!(wrap("one two three", 7), ["one two", "three"]);
    assert_eq!(wrap("abcdefgh ij", 4), ["abcd", "efgh", "ij"]);
    assert_eq!(wrap("  a b", 9), ["  a b"]);
    assert_eq!(wrap("包管理器 x", 4), ["包管", "理器", "x"]);
    assert_eq!(wrap("a\n\nb", 9), ["a", "", "b"]);
    assert_eq!(wrap("", 9), [""]);
}

/// In another program: this one's other tests panic, and its output is theirs too.
#[test]
fn a_panic_gives_the_terminal_back() {
    let mut command = std::process::Command::new(std::env::current_exe().unwrap());
    command.args(["--exact", "tests::panics", "--ignored", "--nocapture"]);
    let output = command.output().unwrap();
    let said = String::from_utf8(output.stdout).unwrap();
    assert!(output.status.success(), "{said}");
    // Pasting is as it was, before anything is said of the panic.
    let (_, after) = said.split_once("\x1b[?2004h").unwrap();
    let (off, after) = after.split_once("panicked here").unwrap();
    assert!(off.contains("\x1b[?2004l"), "{said:?}");
    assert!(!after.contains('\x1b'), "{said:?}");
}

#[test]
#[ignore = "run by a_panic_gives_the_terminal_back"]
fn panics() {
    std::panic::set_hook(Box::new(|_| println!("panicked here")));
    let screen = Screen::take();
    assert!(!screen.is_given_back());
    let session = std::thread::spawn(|| panic!("of the test"));
    assert!(session.join().is_err());
    assert!(screen.is_given_back());
}

#[test]
fn what_nobody_compares_is_not_said_to_be_up_to_date() {
    let mut app = App::new();
    let told = "not compared with a newer version: it comes from acme/tools";
    app.hear(Tell::Lists(Lists {
        installed: vec![noted(
            row("jq", Source::Homebrew, "1.7", None),
            What::Unfollowed,
            told,
        )],
        ..lists()
    }));
    app.asks.clear();
    let wide = (100, 24);
    shows(&app, wide, &["Nothing to upgrade. Some are not followed"]);
    press(&mut app, KeyCode::Tab);
    press(&mut app, KeyCode::Char('u'));
    assert!(app.asks.is_empty(), "{:?}", app.asks);
    assert_eq!(app.message.as_deref(), Some(told));

    // A newer version that is known is not one that nobody follows.
    let told = "2.2.2 is there in acme/tools: only Homebrew can install it for now";
    let mut app = App::new();
    let jq = row("jq", Source::Homebrew, "1.7", None);
    app.hear(Tell::Lists(Lists {
        installed: vec![noted(jq, What::InItsTap, told)],
        ..lists()
    }));
    app.asks.clear();
    let some = "Some have a newer version that only Homebrew can install: see Installed.";
    shows(&app, wide, &["[Updates 0]", some]);
    press(&mut app, KeyCode::Tab);
    shows(&app, wide, &["newer in its tap", told]);
    press(&mut app, KeyCode::Char('u'));
    assert!(app.asks.is_empty(), "{:?}", app.asks);
    assert_eq!(app.message.as_deref(), Some(told));
}
