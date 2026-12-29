//! The window as it is used: what is told and clicked, and what is drawn of it, in every
//! language, on a small window too. There is no screen: the shapes are looked at.

#![allow(clippy::unwrap_used)]

use eframe::egui::{self, Rect, Shape, Vec2};
use ferro_messages::{
    Ask, Card, Change, End, Found, Hello, Homebrew, How, Id, Kind, Lists, Note, PROTOCOL, Reason,
    Row, Service, Source, Step, Tell, Trouble, Want, What,
};

use crate::engine::{Engine, Heard};
use crate::state::{Dialog, Notice, State, View};
use crate::texts::Lang;
use crate::{look, window};

fn id(name: &str) -> Id {
    Id {
        name: name.to_owned(),
        source: Source::Homebrew,
        kind: Kind::Package,
    }
}

fn row(name: &str, newer: Option<&str>, notes: &[What]) -> Row {
    let note = |what: &What| Note {
        what: *what,
        text: "why".to_owned(),
    };
    Row {
        id: id(name),
        registry: None,
        version: "1.0.0".to_owned(),
        installed: true,
        newer: newer.map(str::to_owned),
        notes: notes.iter().map(note).collect(),
        about: "A tool that does what its name says, and is described at some length".to_owned(),
        needed_by: 2,
    }
}

fn change(name: &str) -> Change {
    Change {
        id: id(name),
        how: How::Install {
            version: "1.0.0".to_owned(),
        },
        asked: true,
    }
}

fn card(want: Want, names: &[&str]) -> Card {
    Card {
        want,
        changes: names.iter().map(|name| change(name)).collect(),
        prefix: Some("/opt/homebrew".to_owned()),
        warnings: vec!["it is kept as it is".to_owned()],
        elsewhere: Vec::new(),
        command: "ferro install homebrew/tool".to_owned(),
        changed: false,
    }
}

fn trouble(reason: Reason) -> Trouble {
    Trouble {
        reason,
        name: Some("tool".to_owned()),
        text: "tool could not be installed".to_owned(),
        commands: vec!["ferro install --yes homebrew/a-name-that-is-long-enough".to_owned()],
    }
}

fn lists(rows: Vec<Row>) -> Lists {
    Lists {
        installed: rows,
        services: vec![Service {
            id: id("server"),
            version: "2.0".to_owned(),
            running: true,
            state: "active".to_owned(),
        }],
        homebrew: Homebrew::There {
            prefix: "/opt/homebrew".to_owned(),
        },
        complete: true,
        unknown: None,
    }
}

/// A window that knows what is installed, and has asked for nothing since.
fn ready(lang: Lang) -> State {
    let mut state = State::new(lang);
    state.hear(Tell::Hello(Hello {
        protocol: PROTOCOL,
        version: "0.101.0".to_owned(),
        home: "/home/me/.ferro".to_owned(),
        languages: Vec::new(),
    }));
    state.hear(Tell::Lists(lists(vec![
        row("tool", Some("2.0.0"), &[]),
        row("pinned", Some("2.0.0"), &[What::Pinned]),
        row("gone", None, &[What::Withdrawn]),
        row("quiet", None, &[]),
    ])));
    state.asks.clear();
    state
}

/// `want`, planned and agreed to.
fn working(lang: Lang, want: Want) -> State {
    let mut state = ready(lang);
    state.want(want.clone());
    state.hear(Tell::Plan {
        number: 4,
        card: card(want, &["library", "tool"]),
    });
    state.agree();
    state
}

// ----- What is told and clicked ----------------------------------------------------------

#[test]
fn what_is_to_be_updated_is_counted_and_what_stays_is_not_updated_with_the_rest() {
    let mut state = ready(Lang::En);
    let names =
        |state: &State| -> Vec<String> { state.rows().iter().map(|r| r.id.name.clone()).collect() };
    assert_eq!(names(&state), ["tool", "pinned", "gone"]);
    assert_eq!(state.count(View::Updates), Some(3));
    assert!(state.can_update_all());
    state.filter = " PIN".to_owned();
    assert_eq!(names(&state), ["pinned"]);
    state.filter.clear();

    // Nothing comes with the rest any more.
    state.hear(Tell::Lists(lists(vec![row(
        "pinned",
        Some("2"),
        &[What::Pinned],
    )])));
    assert!(!state.can_update_all());
    // Not counted before it is known.
    let mut partial = lists(vec![row("tool", None, &[])]);
    partial.complete = false;
    state.hear(Tell::Lists(partial));
    assert_eq!(state.count(View::Updates), None);
    assert_eq!(state.count(View::Installed), Some(1));
}

#[test]
fn a_package_is_installed_step_by_step() {
    let want = Want::Install(id("tool"));
    let mut state = ready(Lang::En);
    state.want(want.clone());
    assert_eq!(state.asks, [Ask::Plan(want.clone())]);
    // One at a time.
    state.want(Want::UpgradeAll);
    assert_eq!(state.asks.len(), 1);
    state.hear(Tell::Plan {
        number: 4,
        card: card(want, &["library", "tool"]),
    });
    state.agree();
    assert_eq!(state.asks.pop(), Some(Ask::Go { plan: 4 }));
    assert!(state.dialog.is_none() && !state.is_free());

    let mut last = 0.0;
    let mut hear = |state: &mut State, tell| {
        state.hear(tell);
        let fraction = state.work.as_ref().unwrap().progress().fraction;
        assert!(fraction >= last, "{last} then {fraction}");
        last = fraction;
    };
    let step = |package: &str, step| Tell::Step {
        package: package.to_owned(),
        step,
    };
    let bytes = |package: &str, received| Tell::Bytes {
        package: package.to_owned(),
        received,
        total: Some(100),
    };
    hear(&mut state, Tell::Together(2));
    hear(&mut state, bytes("library", 50));
    hear(&mut state, bytes("tool", 10));
    let progress = state.work.as_ref().unwrap().progress();
    assert_eq!((progress.name, progress.place), ("library", Some((1, 2))));
    assert_eq!(progress.bytes, Some((50, Some(100))));
    hear(&mut state, step("library", Step::Ready));
    hear(&mut state, step("tool", Step::Ready));
    hear(&mut state, step("library", Step::Install));
    hear(&mut state, step("tool", Step::Install));
    let progress = state.work.as_ref().unwrap().progress();
    assert_eq!((progress.name, progress.place), ("tool", Some((2, 2))));

    state.asks.clear();
    let end = End {
        done: vec![change("library"), change("tool")],
        ..End::default()
    };
    state.hear(Tell::End(end.clone()));
    assert_eq!(state.notice, Some(Notice::Ended(end)));
    assert!(state.dialog.is_none(), "a sentence says it all");
    assert!(state.is_free() && state.asks.contains(&Ask::Lists));
}

#[test]
fn a_plan_that_is_refused_changes_nothing() {
    let mut state = ready(Lang::En);
    let want = Want::Remove(id("tool"));
    state.want(want.clone());
    state.asks.clear();
    let card = card(want, &["tool"]);
    state.hear(Tell::Plan { number: 1, card });
    state.refuse();
    assert!(state.asks.is_empty() && state.is_free());
    assert_eq!(state.notice, Some(Notice::Cancelled));
    // A click that is late is of no plan.
    state.agree();
    assert!(state.asks.is_empty() && state.work.is_none());
}

#[test]
fn homebrew_is_followed_once_it_is_agreed_to_then_what_was_wanted_goes_on() {
    let mut state = ready(Lang::En);
    let want = Want::Install(id("tool"));
    state.want(want.clone());
    let prefix = "/opt/homebrew".to_owned();
    state.hear(Tell::Homebrew { prefix });
    state.asks.clear();
    state.agree();
    assert_eq!(state.asks, [Ask::Follow]);
    state.hear(Tell::Followed);
    assert_eq!(state.asks, [Ask::Follow, Ask::Lists, Ask::Plan(want)]);
}

#[test]
fn a_window_that_is_closed_lets_the_package_in_hand_be_finished() {
    assert!(ready(Lang::En).leave());
    let mut state = working(Lang::En, Want::UpgradeAll);
    state.asks.clear();
    assert!(!state.leave() && !state.leave());
    assert_eq!(state.asks, [Ask::Stop], "asked once");
    assert!(!state.quit);
    let stopped = End {
        stopped: true,
        ..End::default()
    };
    state.hear(Tell::End(stopped));
    assert!(state.quit);

    // A session that dies meanwhile does not keep it open.
    let mut state = working(Lang::En, Want::UpgradeAll);
    assert!(!state.leave());
    state.lost("why".to_owned());
    assert!(state.quit && state.leave());
}

#[test]
fn a_removal_is_not_stopped_halfway_and_an_installation_is() {
    let mut state = working(Lang::En, Want::Remove(id("tool")));
    state.stop();
    assert_eq!(state.notice, Some(Notice::NotStopped));
    let mut state = working(Lang::En, Want::Install(id("tool")));
    state.stop();
    assert!(state.work.as_ref().unwrap().stopping);
}

#[test]
fn what_is_found_is_of_the_text_that_is_there() {
    let mut state = ready(Lang::En);
    state.search = "to".to_owned();
    state.look_for();
    state.search = "tool".to_owned();
    state.look_for();
    let numbers: Vec<u64> = (state.asks.iter())
        .map(|ask| match ask {
            Ask::Search { number, .. } => *number,
            _ => 0,
        })
        .collect();
    let found = |number| Found {
        number,
        rows: vec![row("tool", None, &[])],
        ..Found::default()
    };
    state.hear(Tell::Found(found(numbers[0])));
    assert!(state.found.rows.is_empty() && state.is_searching());
    state.hear(Tell::Found(found(numbers[1])));
    assert!(state.found.rows.len() == 1 && !state.is_searching());
}

#[test]
fn a_session_of_another_protocol_is_asked_for_nothing() {
    let mut state = ready(Lang::En);
    state.hear(Tell::Hello(Hello {
        protocol: PROTOCOL + 1,
        version: "9.0.0".to_owned(),
        home: String::new(),
        languages: vec!["de-DE".to_owned(), "es-MX".to_owned()],
    }));
    assert!(!state.is_free());
    assert_eq!(state.lang, Lang::Es, "the first of the user's that it has");
}

/// With `FERRO=<ferro>`: what a real session answers is what the window understands.
#[test]
#[ignore = "needs a FERRO to talk to: FERRO=<ferro> cargo test -- --include-ignored"]
fn a_real_session_is_understood() {
    let ferro = std::env::var_os("FERRO").expect("FERRO=<ferro>");
    let (wake, woken) = std::sync::mpsc::channel();
    let mut engine = Engine::start(ferro.as_ref(), move || {
        let _ = wake.send(());
    })
    .unwrap();
    let mut state = State::new(Lang::En);
    let mut until = |state: &mut State, what: &str, done: &dyn Fn(&State) -> bool| {
        while !done(state) {
            for ask in std::mem::take(&mut state.asks) {
                assert!(engine.ask(&ask), "{what}");
            }
            let wait = std::time::Duration::from_secs(120);
            woken.recv_timeout(wait).expect(what);
            while let Some(heard) = engine.hear() {
                match heard {
                    Heard::Tell(tell) => state.hear(*tell),
                    Heard::Gone(why) => panic!("{what}: {why}"),
                }
            }
            assert!(!state.stranger, "{what}");
        }
    };
    state.search = "ripgrep".to_owned();
    state.look_for();
    until(&mut state, "the lists", &|state| {
        state.hello.is_some() && state.lists.as_ref().is_some_and(|lists| lists.complete)
    });
    until(&mut state, "the search", &|state| !state.is_searching());
    let found = state.found.rows.iter().find(|row| row.id.name == "ripgrep");
    let found = found
        .expect("ripgrep is in the catalog of FERRO")
        .id
        .clone();
    state.want(Want::Install(found));
    until(&mut state, "the plan", &|state| state.dialog.is_some());
    // Homebrew, when it is here, is asked about first; nothing is changed either way.
    let planned =
        matches!(&state.dialog, Some(Dialog::Plan { card, .. }) if !card.changes.is_empty());
    assert!(
        planned || matches!(&state.dialog, Some(Dialog::Homebrew { .. })),
        "{:?}",
        state.dialog
    );
}

// ----- What is drawn ---------------------------------------------------------------------

/// Everything that can be on the window, with a name for each.
fn all(lang: Lang) -> Vec<(String, State)> {
    let mut all = Vec::new();
    for view in View::ALL {
        let mut state = ready(lang);
        state.view = view;
        state.found.rows = vec![
            row("found", None, &[]),
            row("other", None, &[What::Leaving]),
        ];
        state.found.rows[1].installed = false;
        state.warnings = vec!["one thing".to_owned()];
        all.push((format!("{view:?}"), state));
    }
    let mut empty = ready(lang);
    empty.hear(Tell::Lists(Lists {
        complete: true,
        unknown: Some("no network".to_owned()),
        ..Lists::default()
    }));
    all.push(("nothing".to_owned(), empty));
    all.push(("starting".to_owned(), State::new(lang)));
    let mut planning = ready(lang);
    planning.want(Want::UpgradeAll);
    all.push(("planning".to_owned(), planning));
    let mut work = working(lang, Want::Install(id("a-package-with-a-rather-long-name")));
    work.hear(Tell::Together(2));
    work.hear(Tell::Bytes {
        package: "a-package-with-a-rather-long-name".to_owned(),
        received: 12_345_678,
        total: Some(1_234_567_890),
    });
    work.hear(Tell::Again("the server did not answer".to_owned()));
    all.push(("working".to_owned(), work));
    for notice in [
        Notice::Cancelled,
        Notice::Followed,
        Notice::NotStopped,
        Notice::Leaving,
        Notice::Ended(End {
            done: vec![change("tool")],
            ..End::default()
        }),
    ] {
        let mut state = ready(lang);
        state.notice = Some(notice.clone());
        all.push((format!("{notice:?}"), state));
    }
    let wants = [
        Want::Install(id("tool")),
        Want::Upgrade(id("tool")),
        Want::UpgradeAll,
        Want::Remove(id("tool")),
        Want::Start(id("server")),
        Want::Stop(id("server")),
    ];
    let mut dialogs = vec![
        Dialog::Homebrew {
            prefix: "/home/linuxbrew/.linuxbrew".to_owned(),
            want: None,
        },
        Dialog::Warnings,
        Dialog::End {
            end: End {
                done: vec![change("library")],
                left: vec![change("tool")],
                stopped: false,
                notes: vec!["to read".to_owned()],
                troubles: vec![trouble(Reason::Failed)],
            },
            warned: vec!["it said this".to_owned()],
        },
    ];
    dialogs.extend(wants.map(|want| {
        let mut card = card(want, &["tool"; 40]);
        card.changed = true;
        card.elsewhere = vec![trouble(Reason::Maker), trouble(Reason::Build)];
        for (at, change) in card.changes.iter_mut().enumerate() {
            let (from, to) = ("1".to_owned(), "2".to_owned());
            change.how = match at % 6 {
                0 => How::Keep,
                1 => How::Start,
                2 => How::Stop,
                3 => How::Replace { from, to },
                4 => How::Remove { version: from },
                _ => How::Install { version: to },
            };
        }
        Dialog::Plan { number: 1, card }
    }));
    let reasons = [
        Reason::Administrator,
        Reason::Maker,
        Reason::Build,
        Reason::Failed,
    ];
    dialogs.extend(reasons.map(|reason| Dialog::Trouble {
        trouble: trouble(reason),
        warned: vec!["it said this".to_owned()],
    }));
    for dialog in dialogs {
        let mut state = ready(lang);
        state.warnings = vec!["one thing".to_owned()];
        let name = format!("{dialog:?}").chars().take(60).collect();
        state.dialog = Some(dialog);
        all.push((name, state));
    }
    all.push(("absent".to_owned(), State::without(lang, "why".to_owned())));
    all.push(("not found".to_owned(), State::without(lang, String::new())));
    let mut stranger = ready(lang);
    stranger.stranger = true;
    all.push(("stranger".to_owned(), stranger));
    all
}

/// The texts that are drawn, with where each is and where it is cut.
fn texts(shape: &Shape, clip: Rect, found: &mut Vec<(String, Rect, Rect)>) {
    match shape {
        Shape::Vec(shapes) => shapes.iter().for_each(|shape| texts(shape, clip, found)),
        Shape::Text(text) if !text.galley.text().trim().is_empty() => {
            let place = text.galley.rect.translate(text.pos.to_vec2());
            found.push((text.galley.text().to_owned(), place, clip));
        }
        _ => {}
    }
}

fn draw(state: &mut State, size: Vec2, theme: egui::Theme) -> (egui::Context, egui::FullOutput) {
    let ctx = egui::Context::default();
    look::dress(&ctx);
    ctx.set_theme(theme);
    let input = || egui::RawInput {
        screen_rect: Some(Rect::from_min_size(egui::Pos2::ZERO, size)),
        ..egui::RawInput::default()
    };
    // The first ones measure, and what is over the lists comes little by little.
    for _ in 0..3 {
        let output = ctx.run_ui(input(), |ui| window::show(state, ui));
        output.drop_without_applying_deltas();
    }
    let output = ctx.run_ui(input(), |ui| window::show(state, ui));
    (ctx, output)
}

#[test]
fn every_text_can_be_read_in_every_language_on_a_small_window_too() {
    let sizes = [Vec2::new(560.0, 400.0), Vec2::new(980.0, 680.0)];
    let mut looked_at = 0;
    for lang in [Lang::En, Lang::Fr, Lang::Es] {
        for size in sizes {
            for (name, mut state) in all(lang) {
                let theme = match size.x < 600.0 {
                    true => egui::Theme::Light,
                    false => egui::Theme::Dark,
                };
                let (ctx, output) = draw(&mut state, size, theme);
                let screen = Rect::from_min_size(egui::Pos2::ZERO, size);
                let mut found = Vec::new();
                for shape in &output.shapes {
                    texts(&shape.shape, shape.clip_rect, &mut found);
                }
                assert!(found.len() > 1, "{lang:?} {name}: nothing is drawn");
                for (text, place, clip) in found {
                    let what = format!("{lang:?} {size:?} {name}: {text:?} at {place:?}");
                    let font = egui::TextStyle::Body.resolve(&ctx.global_style());
                    let known =
                        |c: char| c.is_whitespace() || ctx.fonts_mut(|f| f.has_glyph(&font, c));
                    assert!(
                        text.chars().all(known),
                        "{what}: a letter is not in the font"
                    );
                    // What scrolls is cut above and below, never on the sides.
                    let clip = clip.intersect(screen);
                    assert!(
                        place.left() >= clip.left() - 1.0 && place.right() <= clip.right() + 1.0,
                        "{what}: cut by {clip:?}"
                    );
                    looked_at += 1;
                }
                output.drop_without_applying_deltas();
            }
        }
    }
    assert!(looked_at > 3000, "{looked_at}");
}
