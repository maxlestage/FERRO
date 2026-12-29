//! What is drawn, and what is clicked.

use eframe::egui::{
    self, Align, Button, Frame, Id as Place, Key, Label, Layout, Margin, Modal, Modifiers, Panel,
    ProgressBar, RichText, ScrollArea, Stroke, TextEdit, Ui, Vec2,
};
use ferro_messages::{Row, Service, Want, What};

use crate::look::{ROUND, colors};
use crate::state::{Dialog, State, View};
use crate::texts::{Absence, Said, Word};

/// The height of a line of a list, without the space after it.
const LINE: f32 = 62.0;

/// What a click asks for, once everything is drawn.
enum Click {
    Want(Want),
    Follow,
}

pub fn show(state: &mut State, ui: &mut Ui) {
    keys(state, ui);
    if state.gone.is_some() || state.stranger {
        return absent(state, ui);
    }
    let ground = colors(ui).side;
    Panel::left("views")
        .exact_size(208.0)
        .resizable(false)
        .frame(Frame::new().fill(ground).inner_margin(Margin::same(16)))
        .show(ui, |ui| views(state, ui));
    if state.work.is_some() || state.planning.is_some() || state.notice.is_some() {
        Panel::bottom("bottom")
            .resizable(false)
            .frame(
                Frame::new()
                    .fill(ground)
                    .inner_margin(Margin::symmetric(20, 14)),
            )
            .show(ui, |ui| bottom(state, ui));
    }
    let margin = Frame::new()
        .fill(colors(ui).ground)
        .inner_margin(Margin::same(20));
    egui::CentralPanel::default()
        .frame(margin)
        .show(ui, |ui| list(state, ui));
    dialog(state, ui);
}

fn keys(state: &mut State, ui: &mut Ui) {
    let pressed = |key| ui.input_mut(|input| input.consume_key(Modifiers::COMMAND, key));
    let (find, refresh) = (pressed(Key::F), pressed(Key::R));
    let views = [Key::Num1, Key::Num2, Key::Num3, Key::Num4].map(pressed);
    if state.dialog.is_some() {
        return;
    }
    if let Some(at) = views.iter().position(|pressed| *pressed) {
        state.view = View::ALL[at];
    }
    if refresh && state.gone.is_none() {
        state.refresh();
    }
    if find {
        ui.memory_mut(|memory| memory.request_focus(Place::unique("text")));
    }
}

fn accent(ui: &Ui, text: impl Into<String>) -> Button<'static> {
    let colors = colors(ui);
    Button::new(RichText::new(text).color(colors.on_fire).strong()).fill(colors.fire)
}

// ----- The side --------------------------------------------------------------------------

fn views(state: &mut State, ui: &mut Ui) {
    let colors = colors(ui);
    ui.add_space(6.0);
    ui.label(
        RichText::new("FERRO")
            .size(26.0)
            .strong()
            .color(colors.fire),
    );
    ui.add_space(14.0);
    for view in View::ALL {
        let is_open = state.view == view;
        let mut text = state.lang.view(view).to_owned();
        if let Some(count @ 1..) = state.count(view) {
            text += &format!("   {count}");
        }
        let mut text = RichText::new(text);
        if is_open {
            text = text.color(colors.on_fire).strong();
        }
        let button = Button::new(text)
            .fill(if is_open { colors.fire } else { colors.side })
            .stroke(Stroke::NONE)
            .right_text("")
            .min_size(Vec2::new(ui.available_width(), 36.0));
        if ui.add(button).clicked() {
            state.view = view;
            state.filter.clear();
        }
    }
    ui.with_layout(Layout::bottom_up(Align::Min), |ui| {
        if let Some(hello) = &state.hello {
            let version = format!("FERRO {}", hello.version);
            let home = hello.home.clone();
            ui.label(RichText::new(version).small().color(colors.muted))
                .on_hover_text(home);
        }
        if ui.button(state.lang.word(Word::Refresh)).clicked() {
            state.refresh();
        }
        if !state.warnings.is_empty() {
            let word = state.lang.word(Word::Messages);
            let text = format!("{word}   {}", state.warnings.len());
            let text = RichText::new(text).color(colors.warning);
            if ui.button(text).clicked() {
                state.dialog = Some(Dialog::Warnings);
            }
        }
    });
}

// ----- The bottom ------------------------------------------------------------------------

fn bottom(state: &mut State, ui: &mut Ui) {
    let colors = colors(ui);
    let lang = state.lang;
    let mut stop = false;
    if let Some(work) = &state.work {
        let progress = work.progress();
        let text = match work.waiting {
            true => lang.waiting().to_owned(),
            false => lang.progress(&progress, work.stopping),
        };
        ui.horizontal(|ui| {
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if work.can_stop() && !work.stopping {
                    stop = ui.button(lang.word(Word::Stop)).clicked();
                }
                ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                    ui.add(Label::new(text).truncate());
                });
            });
        });
        let bar = ProgressBar::new(progress.fraction)
            .desired_height(8.0)
            .fill(colors.fire)
            .corner_radius(ROUND);
        ui.add(bar);
        if let Some(again) = &work.again {
            ui.label(RichText::new(again).small().color(colors.warning));
        }
    } else if let Some(want) = &state.planning {
        ui.horizontal(|ui| {
            ui.spinner();
            ui.label(lang.planning(want));
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                stop = ui.button(lang.word(Word::Cancel)).clicked();
            });
        });
    }
    if let Some(notice) = &state.notice {
        ui.label(lang.notice(notice));
    }
    if stop {
        state.stop();
    }
}

// ----- The lists -------------------------------------------------------------------------

fn list(state: &mut State, ui: &mut Ui) {
    let (lang, view) = (state.lang, state.view);
    let mut click = None;
    ui.horizontal(|ui| {
        ui.heading(lang.view(view));
        if view == View::Updates && state.can_update_all() {
            let all = accent(ui, lang.word(Word::UpdateAll));
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if ui.add(all).clicked() {
                    click = Some(Click::Want(Want::UpgradeAll));
                }
            });
        }
    });
    let text = match view {
        View::Find => &mut state.search,
        _ => &mut state.filter,
    };
    let field = TextEdit::singleline(text)
        .id(Place::unique("text"))
        .hint_text(lang.hint(view))
        .margin(Margin::symmetric(12, 9))
        .desired_width(f32::INFINITY);
    let typed = ui.add(field);
    if typed.changed() && view == View::Find {
        state.look_for();
    }
    ui.add_space(4.0);
    about_homebrew(state, ui, &mut click);

    let is_free = state.is_free();
    let looking = match view {
        View::Find => state.is_searching() && !state.search.trim().is_empty(),
        View::Updates => state.lists.as_ref().is_none_or(|lists| !lists.complete),
        _ => state.lists.is_none(),
    };
    if looking {
        ui.horizontal(|ui| {
            ui.spinner();
            ui.label(match view {
                View::Find => lang.searching(),
                _ => lang.looking(),
            });
        });
    }
    let (rows, services) = match view {
        View::Services => (Vec::new(), state.services()),
        _ => (state.rows(), Vec::new()),
    };
    let count = rows.len() + services.len();
    if count == 0 && !looking {
        ui.add_space(30.0);
        let filtered = view != View::Find && !state.filter.trim().is_empty();
        let searched = !state.search.trim().is_empty();
        let text = lang.nothing(view, filtered, searched);
        ui.vertical_centered(|ui| ui.label(RichText::new(text).weak()));
    }
    if view == View::Find && !looking {
        for note in &state.found.notes {
            ui.label(RichText::new(note).small().weak());
        }
        if state.found.more && count > 0 {
            ui.label(RichText::new(lang.more_found()).small().weak());
        }
    }
    ScrollArea::vertical()
        .id_salt(("list", view as usize))
        .auto_shrink(false)
        .show_rows(ui, LINE, count, |ui, seen| {
            for at in seen {
                let clicked = match (rows.get(at), services.get(at)) {
                    (Some(row), _) => package(state, row, is_free, ui),
                    (None, Some(one)) => service(state, one, is_free, ui),
                    (None, None) => None,
                };
                click = clicked.map(Click::Want).or(click.take());
            }
        });
    match click {
        Some(Click::Want(want)) => state.want(want),
        Some(Click::Follow) => state.ask_about_homebrew(),
        None => {}
    }
}

/// What there is to know of the Homebrew that is here, before the lists.
fn about_homebrew(state: &State, ui: &mut Ui, click: &mut Option<Click>) {
    let (lang, colors) = (state.lang, colors(ui));
    if state.view == View::Find {
        return;
    }
    let frame = Frame::new()
        .fill(colors.raised)
        .corner_radius(ROUND)
        .inner_margin(Margin::symmetric(14, 10));
    if state.left_alone().is_some() {
        frame.show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    let follow = Button::new(lang.word(Word::Follow));
                    if ui.add_enabled(state.is_free(), follow).clicked() {
                        *click = Some(Click::Follow);
                    }
                    ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                        ui.add(Label::new(lang.left_alone()).wrap());
                    });
                });
            });
        });
    } else if let Some(why) = state.lists.as_ref().and_then(|l| l.unknown.as_ref()) {
        frame.show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.label(RichText::new(lang.unknown(why)).color(colors.warning));
        });
    }
}

/// A line: what it is on the left, what can be done with it on the right.
fn line(
    ui: &mut Ui,
    left: impl FnOnce(&mut Ui),
    right: impl FnOnce(&mut Ui) -> Option<Want>,
) -> Option<Want> {
    let colors = colors(ui);
    let frame = Frame::new()
        .fill(colors.card)
        .stroke(Stroke::new(1.0, colors.line))
        .corner_radius(ROUND)
        .inner_margin(Margin::symmetric(14, 8));
    let inner = frame.show(ui, |ui| {
        let size = Vec2::new(ui.available_width(), LINE - 18.0);
        let layout = Layout::right_to_left(Align::Center);
        ui.allocate_ui_with_layout(size, layout, |ui| {
            ui.set_min_size(size);
            let want = right(ui);
            let rest = Vec2::new(ui.available_width(), size.y);
            ui.allocate_ui_with_layout(rest, Layout::top_down(Align::Min), |ui| {
                ui.set_min_width(rest.x);
                ui.spacing_mut().item_spacing.y = 2.0;
                left(ui);
            });
            want
        })
        .inner
    });
    inner.inner
}

fn badge(ui: &mut Ui, text: &str, color: egui::Color32) {
    ui.label(RichText::new(text).small().color(color));
}

fn package(state: &State, row: &Row, is_free: bool, ui: &mut Ui) -> Option<Want> {
    let (lang, colors) = (state.lang, colors(ui));
    let id = &row.id;
    let left = |ui: &mut Ui| {
        ui.horizontal(|ui| {
            ui.label(RichText::new(&id.name).size(16.0).strong());
            match &row.newer {
                Some(newer) => {
                    ui.label(RichText::new(format!("{} → {newer}", row.version)).color(colors.fire))
                }
                None => ui.label(RichText::new(&row.version).weak()),
            };
            badge(ui, &lang.source(row), colors.muted);
            for note in &row.notes {
                ui.label(
                    RichText::new(lang.what(note.what))
                        .small()
                        .color(colors.warning),
                )
                .on_hover_text(&note.text);
            }
        });
        let about = match row.needed_by {
            0 => row.about.clone(),
            count => format!("{}  ·  {}", row.about, lang.needed_by(count)),
        };
        let about = RichText::new(about).small().weak();
        ui.add(Label::new(about).truncate());
    };
    line(ui, left, |ui| {
        let mut want = None;
        let mut button = |ui: &mut Ui, button: Button<'static>, asked: Want| {
            if ui.add_enabled(is_free, button).clicked() {
                want = Some(asked);
            }
        };
        if state.view == View::Find {
            if row.installed {
                badge(ui, lang.word(Word::Installed), colors.good);
            } else {
                let install = accent(ui, lang.word(Word::Install));
                button(ui, install, Want::Install(id.clone()));
            }
            return want;
        }
        if state.view == View::Installed {
            let remove = Button::new(lang.word(Word::Uninstall));
            button(ui, remove, Want::Remove(id.clone()));
        }
        let withdrawn = row.notes.iter().any(|note| note.what == What::Withdrawn);
        if row.newer.is_some() || withdrawn {
            let update = accent(ui, lang.word(Word::Update));
            button(ui, update, Want::Upgrade(id.clone()));
        }
        want
    })
}

fn service(state: &State, service: &Service, is_free: bool, ui: &mut Ui) -> Option<Want> {
    let (lang, colors) = (state.lang, colors(ui));
    let id = &service.id;
    let left = |ui: &mut Ui| {
        ui.horizontal(|ui| {
            ui.label(RichText::new(&id.name).size(16.0).strong());
            ui.label(RichText::new(&service.version).weak());
        });
        let (word, color) = match service.running {
            true => (Word::Running, colors.good),
            false => (Word::Stopped, colors.muted),
        };
        ui.label(RichText::new(lang.word(word)).small().color(color))
            .on_hover_text(&service.state);
    };
    line(ui, left, |ui| {
        let (word, want) = match service.running {
            true => (Word::Stop, Want::Stop(id.clone())),
            false => (Word::Start, Want::Start(id.clone())),
        };
        let button = Button::new(lang.word(word));
        ui.add_enabled(is_free, button).clicked().then_some(want)
    })
}

// ----- What is over the lists ------------------------------------------------------------

fn command(ui: &mut Ui, text: &str, copy: &str) {
    let colors = colors(ui);
    Frame::new()
        .fill(colors.side)
        .stroke(Stroke::new(1.0, colors.line))
        .corner_radius(ROUND)
        .inner_margin(Margin::symmetric(12, 6))
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if ui.button(copy).clicked() {
                        ui.ctx().copy_text(text.to_owned());
                    }
                    ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                        ui.add(Label::new(RichText::new(text).monospace()).wrap());
                    });
                });
            });
        });
}

fn body(ui: &mut Ui, said: &[Said], copy: &str) {
    let colors = colors(ui);
    for said in said {
        match said {
            Said::Plain(text) => {
                ui.add(Label::new(text).wrap());
            }
            Said::Strong(text) => {
                ui.add(Label::new(RichText::new(text).strong()).wrap());
            }
            Said::Warning(text) => {
                let text = RichText::new(format!("!  {text}")).color(colors.warning);
                ui.add(Label::new(text).wrap());
            }
            Said::Change(text) => {
                ui.add(Label::new(RichText::new(text).color(colors.muted)).wrap());
            }
            Said::Command(text) => command(ui, text, copy),
        }
    }
}

fn dialog(state: &mut State, ui: &mut Ui) {
    let lang = state.lang;
    let Some(dialog) = &state.dialog else { return };
    let mut terminal = None;
    let (title, said, yes, no) = match dialog {
        Dialog::Homebrew { prefix, .. } => {
            let (title, said) = lang.homebrew(prefix);
            let yes = Some(lang.word(Word::Follow).to_owned());
            (title, said, yes, Word::NotNow)
        }
        Dialog::Plan { card, .. } => {
            let (yes, no) = match card.changes.is_empty() {
                true => (None, Word::Close),
                false => (Some(lang.yes(card)), Word::Cancel),
            };
            terminal = yes.is_some().then_some(card.command.as_str());
            (lang.question(&card.want), lang.card(card), yes, no)
        }
        Dialog::Trouble { trouble, warned } => {
            let (title, said) = lang.trouble(trouble, warned);
            (title, said, None, Word::Close)
        }
        Dialog::End { end, warned } => {
            let said = lang.report(end, warned);
            (lang.ended(end), said, None, Word::Close)
        }
        Dialog::Warnings => {
            let said = state.warnings.iter().cloned().map(Said::Warning).collect();
            (
                lang.word(Word::Messages).to_owned(),
                said,
                None,
                Word::Close,
            )
        }
    };
    let copy = lang.word(Word::Copy);
    let room = ui.ctx().content_rect().size();
    let (mut agreed, mut refused) = (false, false);
    let frame = Frame::popup(ui.style()).inner_margin(Margin::same(24));
    let shown = Modal::new(Place::unique("dialog"))
        .frame(frame)
        .show(ui.ctx(), |ui| {
            ui.set_width((room.x - 80.0).clamp(260.0, 520.0));
            ui.heading(title);
            ui.add_space(4.0);
            ScrollArea::vertical()
                .max_height((room.y - 260.0).max(80.0))
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    body(ui, &said, copy);
                });
            if let Some(text) = terminal {
                ui.collapsing(lang.word(Word::Terminal), |ui| command(ui, text, copy));
            }
            ui.add_space(8.0);
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if let Some(yes) = yes {
                    let yes = accent(ui, yes);
                    agreed = ui.add(yes).clicked();
                }
                let no = ui.button(lang.word(no));
                // Enter refuses, until someone goes to the other one.
                if ui.memory(|memory| memory.focused().is_none()) {
                    no.request_focus();
                }
                refused = no.clicked();
            });
        });
    if agreed {
        state.agree();
    } else if refused || shown.should_close() {
        state.refuse();
    }
}

/// There is nobody to ask.
fn absent(state: &State, ui: &mut Ui) {
    let why = state.gone.as_deref().unwrap_or_default();
    let absence = match (state.stranger, state.hello.is_none() && why.is_empty()) {
        (true, _) => Absence::Stranger,
        (false, true) => Absence::NotFound,
        (false, false) => Absence::Gone,
    };
    let [title, what, text] = state.lang.absent(absence);
    let margin = Frame::new()
        .fill(colors(ui).ground)
        .inner_margin(Margin::same(40));
    egui::CentralPanel::default().frame(margin).show(ui, |ui| {
        ui.heading(title);
        if !why.is_empty() {
            ui.add(Label::new(RichText::new(why).weak()).wrap());
        }
        ui.add(Label::new(what).wrap());
        command(ui, text, state.lang.word(Word::Copy));
    });
}
