//! What the interface looks like.

use ratatui::Frame;
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{
    Block, Borders, Cell, Clear, HighlightSpacing, Paragraph, Row, Table, TableState,
};

use ferro_session::messages::{Lists, What};

use crate::app::{App, Dialog, View};
use crate::texts::{self, Said};

/// The colors, or none. What they say is always written too.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Theme {
    pub colors: bool,
}

impl Theme {
    fn color(self, color: Color) -> Style {
        match self.colors {
            true => Style::new().fg(color),
            false => Style::new(),
        }
    }

    fn accent(self) -> Style {
        self.color(Color::Rgb(255, 120, 40))
            .add_modifier(Modifier::BOLD)
    }

    fn quiet(self) -> Style {
        self.color(Color::DarkGray)
    }

    fn warning(self) -> Style {
        self.color(Color::Yellow)
    }
}

/// How many cells a text takes.
fn width(text: &str) -> usize {
    Span::raw(text).width()
}

/// Cuts a text between its words in lines of at most `most` cells; a word that is longer is
/// cut where it has to.
pub(crate) fn wrap(text: &str, most: usize) -> Vec<String> {
    let most = most.max(1);
    let mut lines = Vec::new();
    for text in text.lines() {
        let indent = text.len() - text.trim_start().len();
        let mut line = text[..indent].to_owned();
        let mut any = false;
        for word in text.split_whitespace() {
            if any && width(&line) + 1 + width(word) > most {
                lines.push(std::mem::take(&mut line));
                any = false;
            }
            if any {
                line.push(' ');
            }
            for c in word.chars() {
                if width(&line) + width(c.encode_utf8(&mut [0; 4])) > most {
                    lines.push(std::mem::take(&mut line));
                }
                line.push(c);
            }
            any = true;
        }
        lines.push(line);
    }
    if lines.is_empty() {
        lines.push(String::new());
    }
    lines
}

/// Paints the interface.
pub fn draw(frame: &mut Frame, app: &App, theme: Theme) {
    let area = frame.area();
    let status = status(app, area);
    let [tabs, body, below, help] = Layout::vertical([
        Constraint::Length(1),
        Constraint::Min(3),
        Constraint::Length(status.len() as u16),
        Constraint::Length(1),
    ])
    .areas(area);
    draw_tabs(frame, app, theme, tabs);
    draw_list(frame, app, theme, body);
    frame.render_widget(Paragraph::new(status.join("\n")), below);
    let keys = Line::from(fitting(app.help(), area.width.into())).style(theme.quiet());
    if let Some(dialog) = &app.dialog {
        draw_dialog(
            frame,
            dialog,
            theme,
            Rect {
                height: area.height - 1,
                ..area
            },
        );
    }
    frame.render_widget(Paragraph::new(keys), help);
}

/// The keys there is room for; the last one, which leaves, is always one of them.
fn fitting(help: &str, most: usize) -> String {
    let mut keys: Vec<&str> = help.split(" · ").collect();
    while keys.len() > 1 && width(&keys.join(" · ")) > most {
        keys.remove(keys.len() - 2);
    }
    keys.join(" · ")
}

/// What is going on, or was just said.
fn status(app: &App, area: Rect) -> Vec<String> {
    let most = usize::from(area.width);
    let mut lines = Vec::new();
    if app.typing {
        let text = if app.view == View::Find {
            &app.search
        } else {
            &app.filter
        };
        lines.push(format!("/{text}_"));
    }
    if let Some(work) = &app.work {
        let all = work.lines();
        // The others that are coming, where there is room for them.
        let room = usize::from(area.height / 8);
        lines.extend(wrap(&all[0], most));
        lines.extend(
            all.iter()
                .skip(1)
                .take(room)
                .map(|line| format!("  {line}")),
        );
    }
    if let Some(message) = &app.message {
        lines.extend(wrap(message, most));
    } else if let Some(warning) = app.warnings.last()
        && app.unread
        && app.work.is_none()
    {
        let more = match app.warnings.len() {
            1 => "w reads it".to_owned(),
            all => format!("w reads all {all}"),
        };
        let more = format!(" ({more})");
        let mut text: String = warning.replace('\n', " ");
        let room = most.saturating_sub(width(&more) + 2);
        if width(&text) > room {
            while width(&text) + 1 > room && text.pop().is_some() {}
            text.push('…');
        }
        lines.push(format!("! {text}{more}"));
    }
    if lines.is_empty() {
        lines.push(String::new());
    }
    lines.truncate(usize::from(area.height / 3).max(1));
    lines
}

fn draw_tabs(frame: &mut Frame, app: &App, theme: Theme, area: Rect) {
    let mut spans = vec![Span::styled("FERRO", theme.accent()), Span::raw(" ")];
    for view in View::ALL {
        let title = match app.count(view) {
            Some(count) => format!("{} {count}", view.title()),
            None => view.title().to_owned(),
        };
        // Said by the brackets too: some terminals show neither colors nor bold.
        spans.push(match view == app.view {
            true => Span::styled(format!("[{title}]"), theme.accent()),
            false => Span::raw(format!(" {title} ")),
        });
    }
    frame.render_widget(Paragraph::new(Line::from(spans)), area);
}

fn draw_list(frame: &mut Frame, app: &App, theme: Theme, area: Rect) {
    let mut block = Block::new().borders(Borders::ALL);
    let typed = if app.view == View::Find {
        &app.search
    } else {
        &app.filter
    };
    if !typed.is_empty() {
        let what = if app.view == View::Find {
            "search"
        } else {
            "filter"
        };
        let more = match app.view == View::Find && app.is_searching() {
            true => "…",
            false => "",
        };
        block = block.title(format!(" {what}: {typed}{more} "));
    }
    let items = app.items();
    let at = app.at(items.len());
    let bottom = if app.view == View::Find && app.found.more {
        Some(" there are others: type more of the name ".to_owned())
    } else if matches!(app.view, View::Updates | View::Installed) && app.unfollowed().is_some() {
        Some(" Homebrew's packages are not followed: f ".to_owned())
    } else {
        None
    };
    if let Some(bottom) = bottom {
        block = block.title_bottom(bottom);
    }
    if items.len() > 1 {
        let place = format!(" {} of {} ", at + 1, items.len());
        block = block.title_bottom(Line::from(place).right_aligned());
    }
    let inner = block.inner(area);
    frame.render_widget(block, area);
    let mut above = Vec::new();
    for note in notes(app) {
        above.extend(wrap(&note, inner.width.into()));
    }
    above.truncate(usize::from(inner.height / 3));
    if items.is_empty() {
        let text = nothing(app);
        above.extend(wrap(text, inner.width.into()));
        frame.render_widget(Paragraph::new(above.join("\n")), inner);
        return;
    }
    // All there is to say of the selected one, below the list.
    let mut full = wrap(&items[at].full, inner.width.into());
    let most = if inner.height < 12 { 2 } else { 4 };
    if full.len() > most {
        full.truncate(most);
        full[most - 1].push('…');
    }
    let [notes, list, detail] = Layout::vertical([
        Constraint::Length(above.len() as u16),
        Constraint::Min(1),
        Constraint::Length(full.len() as u16),
    ])
    .areas(inner);
    frame.render_widget(Paragraph::new(above.join("\n")), notes);
    frame.render_widget(Paragraph::new(full.join("\n")).style(theme.quiet()), detail);

    // Only the lines that are seen: there can be thousands.
    let height = usize::from(list.height).max(1);
    let top = at
        .saturating_sub(height / 2)
        .min(items.len().saturating_sub(height));
    let seen = &items[top..items.len().min(top + height)];
    let longest = |of: fn(&crate::app::Item) -> &str, most: usize| {
        let widths = seen.iter().map(|item| width(of(item)));
        widths.max().unwrap_or(0).min(most) as u16
    };
    let third = usize::from(list.width / 3);
    let widths = [
        Constraint::Length(1),
        Constraint::Length(longest(|i| &i.id.name, third)),
        Constraint::Length(longest(|i| &i.version, third)),
        Constraint::Length(longest(|i| &i.source, 11)),
        Constraint::Min(4),
    ];
    let rows = seen.iter().map(|item| {
        let cells = [
            item.mark,
            &item.id.name,
            &item.version,
            &item.source,
            &item.detail,
        ];
        Row::new(cells.map(|text| Cell::from(text.to_owned())))
    });
    let table = Table::new(rows, widths)
        .highlight_symbol(">")
        .highlight_spacing(HighlightSpacing::Always)
        .row_highlight_style(Style::new().add_modifier(Modifier::REVERSED));
    let mut state = TableState::new().with_selected(Some(at - top));
    frame.render_stateful_widget(table, list, &mut state);
}

/// What there is to know of a whole list.
fn notes(app: &App) -> Vec<String> {
    match app.view {
        View::Find if app.found.partial && !app.is_searching() => {
            vec!["Homebrew's catalog is being downloaded: more may come…".to_owned()]
        }
        View::Find => app.found.notes.iter().map(|n| format!("! {n}")).collect(),
        View::Updates => {
            let unknown = app.lists.as_ref().and_then(|lists| lists.unknown.as_ref());
            let note = unknown.map(|why| format!("! {} ({why})", texts::UNKNOWN));
            note.into_iter().collect()
        }
        _ => Vec::new(),
    }
}

/// Whether this is said of something that is installed.
fn is_said(lists: &Lists, what: What) -> bool {
    let mut notes = lists.installed.iter().flat_map(|row| &row.notes);
    notes.any(|note| note.what == what)
}

/// Why a list is empty.
fn nothing(app: &App) -> &'static str {
    let Some(lists) = &app.lists else {
        return "Reading the installation…";
    };
    match app.view {
        View::Find if app.is_searching() => "Looking…",
        View::Find => "No package matches.",
        _ if !app.filter.is_empty() => "Nothing matches.",
        View::Services => "No installed package has a service.",
        _ if lists.installed.is_empty() => "No package is installed: see Find.",
        _ if !lists.complete => "Looking for newer versions…",
        _ if lists.unknown.is_some() => "No other update is known.",
        _ if is_said(lists, What::InItsTap) => {
            "Some have a newer version that only Homebrew can install: see Installed."
        }
        _ if is_said(lists, What::Unfollowed) => {
            "Nothing to upgrade. Some are not followed: see Installed."
        }
        _ => "Everything is up to date.",
    }
}

fn draw_dialog(frame: &mut Frame, dialog: &Dialog, theme: Theme, area: Rect) {
    let across = area.width.min(76);
    let inside = usize::from(across.saturating_sub(4));
    let mut lines: Vec<Line> = Vec::new();
    for said in &dialog.body {
        let (mark, style) = match said {
            Said::Plain(_) => ("", Style::new()),
            Said::Strong(_) => ("", Style::new().add_modifier(Modifier::BOLD)),
            Said::Warning(_) => ("! ", theme.warning()),
            Said::Command(_) => ("  ", theme.accent()),
        };
        let room = inside.saturating_sub(mark.len());
        for (at, line) in wrap(said.text(), room).into_iter().enumerate() {
            let mark = if at == 0 { mark } else { &"  "[..mark.len()] };
            lines.push(Line::from(format!("{mark}{line}")).style(style));
        }
    }
    // The borders, the line above the answers, and the answers.
    let height = area.height.min(lines.len() as u16 + 4);
    let place = Rect {
        x: area.x + (area.width - across) / 2,
        y: area.y + (area.height - height) / 2,
        width: across,
        height,
    };
    frame.render_widget(Clear, place);
    let seen = usize::from(height.saturating_sub(4)).max(1);
    let last = lines.len().saturating_sub(seen);
    dialog.scroll.set(dialog.scroll.get().min(last));
    let top = dialog.scroll.get();
    let mut block = Block::new()
        .borders(Borders::ALL)
        .border_style(theme.accent())
        .title(format!(" {} ", dialog.title));
    if last > 0 {
        let to = (top + seen).min(lines.len());
        let where_ = format!(" ↑↓ {}-{to} of {} ", top + 1, lines.len());
        block = block.title_bottom(Line::from(where_).right_aligned());
    }
    let inner = block.inner(place);
    frame.render_widget(block, place);
    let inner = Rect {
        x: inner.x + 1,
        width: inner.width.saturating_sub(2),
        ..inner
    };
    let [text, _, answers] = Layout::vertical([
        Constraint::Min(1),
        Constraint::Length(1),
        Constraint::Length(1),
    ])
    .areas(inner);
    let lines: Vec<Line> = lines.into_iter().skip(top).take(seen).collect();
    frame.render_widget(Paragraph::new(lines), text);
    let mut spans = Vec::new();
    for (at, answer) in dialog.answers.iter().enumerate() {
        // Which one Enter presses is written too.
        spans.push(match at == dialog.focus {
            true => Span::styled(
                format!(">[ {answer} ]"),
                Style::new().add_modifier(Modifier::REVERSED),
            ),
            false => Span::raw(format!(" [ {answer} ]")),
        });
        spans.push(Span::raw(" "));
    }
    frame.render_widget(Paragraph::new(Line::from(spans)), answers);
}
