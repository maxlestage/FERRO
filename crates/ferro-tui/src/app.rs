//! The state of the interface. It knows nothing of the terminal: keys come in, and what the
//! session tells; what to ask it comes out.

use std::cell::Cell;
use std::collections::BTreeSet;

use ferro_session::messages::{
    Ask, End, Found, Homebrew, Id, Lists, Note, Row, Service, Source, Step, Tell, Want, What,
};
use ratatui::crossterm::event::{KeyCode, KeyModifiers};

use crate::texts::{self, Said, megabytes};

/// The views, in the order of their tabs.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum View {
    Updates,
    Installed,
    Find,
    Services,
}

impl View {
    pub(crate) const ALL: [View; 4] = [View::Updates, View::Installed, View::Find, View::Services];

    pub(crate) fn title(self) -> &'static str {
        match self {
            View::Updates => "Updates",
            View::Installed => "Installed",
            View::Find => "Find",
            View::Services => "Services",
        }
    }
}

/// A line of a view.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Item {
    pub id: Id,
    /// It has a newer version, is installed (Find), or runs (Services).
    pub mark: &'static str,
    pub version: String,
    pub source: String,
    /// What fits on its line, notes first.
    pub detail: String,
    /// All there is to say, for the one that is selected.
    pub full: String,
}

fn item(row: &Row, view: View) -> Item {
    let short: Vec<&str> = row
        .notes
        .iter()
        .map(|note| texts::what(note.what))
        .collect();
    let mut full: Vec<String> = row.notes.iter().map(|note| note.text.clone()).collect();
    if row.needed_by > 0 {
        full.push(format!("needed by {}", row.needed_by));
    }
    if !row.about.is_empty() {
        full.push(row.about.clone());
    }
    Item {
        id: row.id.clone(),
        mark: match (view, row.installed, &row.newer) {
            (View::Find, true, _) => "✓",
            (View::Updates | View::Installed, _, Some(_)) => "↑",
            _ => " ",
        },
        version: match &row.newer {
            Some(newer) => format!("{} → {newer}", row.version),
            None => row.version.clone(),
        },
        source: texts::source(row).to_owned(),
        detail: match short.is_empty() {
            true => row.about.clone(),
            false => short.join(", "),
        },
        full: full.join(" · "),
    }
}

fn service(service: &Service) -> Item {
    Item {
        id: service.id.clone(),
        mark: if service.running { "●" } else { " " },
        version: service.version.clone(),
        source: match service.id.source {
            Source::Ferro => "FERRO".to_owned(),
            Source::Homebrew => "Homebrew".to_owned(),
        },
        detail: service.state.clone(),
        full: service.state.clone(),
    }
}

/// What is over the lists, and has the keys.
#[derive(Clone, PartialEq, Debug)]
pub struct Dialog {
    pub title: String,
    pub body: Vec<Said>,
    /// The first one refuses, and is the one Enter presses until another is chosen.
    pub answers: Vec<String>,
    pub focus: usize,
    /// The first line that is seen: the drawing knows how far it can go.
    pub(crate) scroll: Cell<usize>,
    /// Whether letters are keys (`y`, `n`, those that move). Not when it came over a text that
    /// was being typed: the rest of it would agree to what was not read.
    letters: bool,
    about: About,
}

#[derive(Clone, PartialEq, Debug)]
enum About {
    /// Whether FERRO takes care of Homebrew, to do this or for itself.
    Homebrew(Option<Want>),
    Plan {
        number: u64,
        want: Want,
        changes: usize,
    },
    /// Only to be read.
    Nothing,
}

impl Dialog {
    fn new(title: String, body: Vec<Said>, answers: Vec<String>, about: About) -> Dialog {
        Dialog {
            title,
            body,
            answers,
            focus: 0,
            scroll: Cell::new(0),
            letters: true,
            about,
        }
    }

    fn told(title: impl Into<String>, body: Vec<Said>) -> Dialog {
        let close = vec!["Close".to_owned()];
        Dialog::new(title.into(), body, close, About::Nothing)
    }
}

/// What was agreed to, being done.
#[derive(Clone, PartialEq, Debug)]
pub struct Work {
    want: Want,
    /// How many changes were agreed to.
    of: usize,
    /// Those that are being put in place, or are.
    begun: BTreeSet<String>,
    /// Downloaded together, and how many of them are there.
    together: usize,
    ready: usize,
    /// What was received of those that are coming, the oldest first.
    coming: Vec<(String, u64, Option<u64>)>,
    last: Option<(String, Step)>,
    waiting: bool,
    /// Why a download is being tried again.
    again: Option<String>,
    stopping: bool,
    /// What the engine warned of meanwhile: what is left to do by hand, for one.
    warned: Vec<String>,
}

impl Work {
    fn new(want: Want, of: usize) -> Work {
        Work {
            want,
            of,
            begun: BTreeSet::new(),
            together: 0,
            ready: 0,
            coming: Vec::new(),
            last: None,
            waiting: false,
            again: None,
            stopping: false,
            warned: Vec::new(),
        }
    }

    /// A removal and a service are done at once.
    fn can_stop(&self) -> bool {
        self.waiting
            || matches!(
                self.want,
                Want::Install(_) | Want::Upgrade(_) | Want::UpgradeAll
            )
    }

    fn step(&mut self, package: String, step: Step) {
        (self.waiting, self.again) = (false, None);
        match step {
            Step::Install => {
                self.coming.clear();
                self.begun.insert(package.clone());
            }
            Step::Ready => {
                self.ready += usize::from(self.coming.iter().any(|(name, ..)| *name == package));
                self.coming.retain(|(name, ..)| *name != package);
            }
            Step::Download | Step::Verify | Step::Remove => {}
        }
        self.last = Some((package, step));
    }

    fn bytes(&mut self, package: String, received: u64, total: Option<u64>) {
        self.again = None;
        match self.coming.iter_mut().find(|(name, ..)| *name == package) {
            Some(known) => (known.1, known.2) = (received, total),
            None => self.coming.push((package, received, total)),
        }
    }

    /// What it is at: a line, then one for each of the others that are coming.
    pub(crate) fn lines(&self) -> Vec<String> {
        if self.waiting {
            return vec![
                "Another FERRO is changing this installation. This will start when it is done."
                    .to_owned(),
            ];
        }
        let mut coming = self.coming.iter().map(|(name, received, total)| {
            let received = megabytes(*received);
            match total {
                Some(total) => format!("{name} · {received} of {} MB", megabytes(*total)),
                None => format!("{name} · {received} MB"),
            }
        });
        let of = |at: usize, of: usize| match of > 1 {
            true => format!(" {} of {of}", at.min(of)),
            false => String::new(),
        };
        let first = match (coming.next(), &self.last) {
            (Some(first), _) => {
                format!("Downloading{} · {first}", of(self.ready + 1, self.together))
            }
            (None, Some((name, Step::Install))) => {
                format!("Installing{} · {name}", of(self.begun.len(), self.of))
            }
            (None, Some((name, Step::Remove))) => format!("Uninstalling {name}"),
            (None, Some((name, Step::Verify))) => format!("Verifying {name}"),
            (None, Some((name, Step::Download))) => format!("Downloading {name}"),
            (None, _) if self.together > 0 => {
                format!("Downloading {}", texts::count(self.together, "package"))
            }
            _ => "Working…".to_owned(),
        };
        let mut lines = vec![match self.stopping {
            true => format!("Stopping after this package. {first}"),
            false => first,
        }];
        lines.extend(self.again.clone());
        lines.extend(coming);
        lines
    }
}

/// The state of the interface.
#[derive(Debug)]
pub struct App {
    pub view: View,
    pub lists: Option<Lists>,
    pub found: Found,
    /// The line selected in each view.
    selected: [usize; 4],
    /// What the lists are filtered by (`/`).
    pub filter: String,
    /// What is looked for in Find, and the number of the last search.
    pub search: String,
    pub(crate) searches: u64,
    /// The first one is to be installed as soon as they are found.
    install_found: bool,
    /// Typing one of them.
    pub typing: bool,
    pub dialog: Option<Dialog>,
    /// Asked for, and not planned yet.
    planning: Option<Want>,
    pub work: Option<Work>,
    /// The result of the last action, or why it failed.
    pub message: Option<String>,
    /// What the engine warned of, each once.
    pub warnings: Vec<String>,
    /// Those said since everything was looked at again (`r`).
    said: BTreeSet<String>,
    /// Whether one of them was not read yet.
    pub(crate) unread: bool,
    /// How the last work ended.
    last: Option<(String, Vec<Said>)>,
    /// What to ask the session.
    pub asks: Vec<Ask>,
    /// Out as soon as what is going on ends.
    leaving: bool,
    pub quit: bool,
    /// To say once the terminal is given back.
    pub farewell: Vec<String>,
}

impl Default for App {
    fn default() -> App {
        App::new()
    }
}

impl App {
    pub fn new() -> App {
        let mut app = App {
            view: View::Updates,
            lists: None,
            found: Found::default(),
            selected: [0; 4],
            filter: String::new(),
            search: String::new(),
            searches: 0,
            install_found: false,
            typing: false,
            dialog: None,
            planning: None,
            work: None,
            message: None,
            warnings: Vec::new(),
            said: BTreeSet::new(),
            unread: false,
            last: None,
            asks: Vec::new(),
            leaving: false,
            quit: false,
            farewell: Vec::new(),
        };
        app.look();
        app
    }

    /// Asks for everything again.
    fn look(&mut self) {
        self.asks.push(Ask::Lists);
        self.look_for();
    }

    fn look_for(&mut self) {
        self.searches += 1;
        self.asks.push(Ask::Search {
            number: self.searches,
            text: self.search.clone(),
        });
    }

    /// Whether an answer is awaited: it comes soon, or the progress is to be shown.
    pub(crate) fn expects(&self) -> bool {
        self.work.is_some()
            || self.planning.is_some()
            || self.is_searching()
            || self.found.partial
            || self.lists.as_ref().is_none_or(|lists| !lists.complete)
    }

    pub(crate) fn is_searching(&self) -> bool {
        self.found.number != self.searches
    }

    // ----- The lists ---------------------------------------------------------------------

    fn rows(&self) -> &[Row] {
        self.lists.as_ref().map_or(&[], |lists| &lists.installed)
    }

    /// What is to be looked at: a newer version, or one that must not stay.
    fn is_update(row: &Row) -> bool {
        let withdrawn = row.notes.iter().any(|note| note.what == What::Withdrawn);
        row.newer.is_some() || withdrawn
    }

    pub(crate) fn count(&self, view: View) -> Option<usize> {
        let lists = self.lists.as_ref()?;
        match view {
            View::Updates if !lists.complete || lists.unknown.is_some() => None,
            View::Updates => Some(self.rows().iter().filter(|r| App::is_update(r)).count()),
            View::Installed => Some(lists.installed.len()),
            View::Find => None,
            View::Services => Some(lists.services.len()),
        }
    }

    /// The lines of the current view, as filtered.
    pub fn items(&self) -> Vec<Item> {
        self.items_of(self.view)
    }

    fn items_of(&self, view: View) -> Vec<Item> {
        if view == View::Find {
            let rows = self.found.rows.iter();
            return rows.map(|row| item(row, View::Find)).collect();
        }
        let filter = self.filter.to_lowercase();
        let is_in = |item: &Item| {
            filter.is_empty()
                || item.id.name.contains(&filter)
                || item.full.to_lowercase().contains(&filter)
        };
        if view == View::Services {
            let services = self.lists.iter().flat_map(|lists| &lists.services);
            return services.map(service).filter(is_in).collect();
        }
        let updates = view == View::Updates;
        let rows = self.rows().iter();
        rows.filter(|row| !updates || App::is_update(row))
            .map(|row| item(row, view))
            .filter(is_in)
            .collect()
    }

    /// Which of `count` lines is selected.
    pub(crate) fn at(&self, count: usize) -> usize {
        self.selected[self.view as usize].min(count.saturating_sub(1))
    }

    /// What is selected in `view`.
    fn id(&self, view: View) -> Option<Id> {
        let items = self.items_of(view);
        let at = self.selected[view as usize].min(items.len().checked_sub(1)?);
        Some(items.get(at)?.id.clone())
    }

    /// Selects it again, wherever it is now: others came before it.
    fn stay(&mut self, view: View, on: Option<&Id>) {
        let items = self.items_of(view);
        if let Some(at) = items.iter().position(|item| Some(&item.id) == on) {
            self.selected[view as usize] = at;
        }
    }

    fn row(&self) -> Option<&Row> {
        let id = &self.id(self.view)?;
        let rows = match self.view {
            View::Find => &self.found.rows,
            _ => self.rows(),
        };
        rows.iter().find(|row| row.id == *id)
    }

    fn select(&mut self, delta: isize) {
        let count = self.items().len();
        let at = self.at(count).saturating_add_signed(delta);
        self.selected[self.view as usize] = at.min(count.saturating_sub(1));
    }

    fn switch(&mut self, delta: isize) {
        let next = (self.view as isize + delta).rem_euclid(View::ALL.len() as isize);
        self.view = View::ALL[next as usize];
    }

    // ----- What the session tells --------------------------------------------------------

    pub fn hear(&mut self, tell: Tell) {
        match tell {
            Tell::Lists(lists) => {
                // In each view: which one is shown when they come changes nothing.
                let on = View::ALL.map(|view| (view, self.id(view)));
                self.lists = Some(lists);
                on.iter()
                    .for_each(|(view, on)| self.stay(*view, on.as_ref()));
            }
            // Not of a text that is no longer there.
            Tell::Found(found) if found.number != self.searches => {}
            // For those that are at the other end of a pipe.
            Tell::Hello(_) | Tell::NotUnderstood(_) => {}
            Tell::Found(found) => {
                // Told again, with those of Homebrew among the others.
                let same = self.found.number == found.number && !self.install_found;
                let on = self.id(View::Find).filter(|_| same);
                self.found = found;
                self.stay(View::Find, on.as_ref());
                // Those of Homebrew may still come before the first one, unless it is the one
                // that was named.
                let first = self.found.rows.first();
                let named = first.is_some_and(|row| row.id.name.eq_ignore_ascii_case(&self.search));
                if self.install_found && (named || !self.found.partial) {
                    self.install_found = false;
                    self.message = None;
                    self.install();
                }
            }
            Tell::Homebrew { prefix } => {
                let want = self.planning.take();
                self.work = None;
                self.ask_about_homebrew(&prefix, want);
            }
            Tell::Followed => {
                self.message = Some("FERRO takes care of Homebrew's packages.".to_owned());
                self.asks.push(Ask::Lists);
                if let Some(want) = self.planning.clone() {
                    self.asks.push(Ask::Plan(want));
                }
            }
            Tell::Plan { number, card } => {
                self.planning = None;
                self.work = None;
                self.message = None;
                let about = About::Plan {
                    number,
                    want: card.want.clone(),
                    changes: card.changes.len(),
                };
                let (title, answers) = (texts::question(&card.want), texts::answers(&card));
                self.dialog = Some(Dialog::new(title, texts::card(&card), answers, about));
            }
            Tell::Trouble(trouble) => {
                self.planning = None;
                self.message = None;
                let (title, mut body) = texts::trouble(&trouble);
                let warned = self.work.take().map(|work| work.warned);
                body.extend(warned.into_iter().flatten().map(Said::Warning));
                self.dialog = Some(Dialog::told(title, body));
                self.out();
            }
            Tell::Waiting => {
                let text = "Another FERRO is changing this installation. This will go on when it \
                            is done.";
                match &mut self.work {
                    Some(work) => work.waiting = true,
                    None => self.message = Some(text.to_owned()),
                }
            }
            Tell::Together(count) => {
                if let Some(work) = &mut self.work {
                    (work.together, work.ready, work.waiting) = (count, 0, false);
                }
            }
            Tell::Step { package, step } => {
                if let Some(work) = &mut self.work {
                    work.step(package, step);
                }
            }
            Tell::Bytes {
                package,
                received,
                total,
            } => {
                if let Some(work) = &mut self.work {
                    work.bytes(package, received, total);
                }
            }
            Tell::Again(text) => {
                if let Some(work) = &mut self.work {
                    work.again = Some(text);
                }
            }
            Tell::End(end) => self.ended(&end),
            Tell::Warning(text) => {
                if let Some(work) = &mut self.work
                    && !work.warned.contains(&text)
                {
                    work.warned.push(text.clone());
                }
                if self.said.insert(text.clone()) {
                    self.warnings.retain(|warning| *warning != text);
                    self.warnings.push(text);
                    self.unread = true;
                }
            }
        }
        if let Some(dialog) = &mut self.dialog
            && std::mem::take(&mut self.typing)
        {
            dialog.letters = false;
        }
        // A question that nobody will read is refused.
        if self.leaving && self.dialog.is_some() {
            self.quit = true;
        }
    }

    fn ended(&mut self, end: &End) {
        self.planning = None;
        let sentence = texts::ended(end);
        let work = self.work.take();
        let warnings = work.as_ref().map_or(&[][..], |work| &work.warned);
        let warned = !warnings.is_empty();
        let (body, more) = texts::report(end, warnings);
        if work.is_some() {
            self.look();
            self.last = Some((sentence.clone(), body.clone()));
        }
        self.message = Some(sentence.clone());
        // `w` reads the warnings, but not once this is left.
        if more || (warned && self.leaving) {
            self.dialog = Some(Dialog::told(sentence, body));
        }
        self.out();
    }

    /// Leaves, if that waited for what just ended. How it ended is said outside.
    fn out(&mut self) {
        if !self.leaving {
            return;
        }
        self.quit = true;
        self.farewell = match self.dialog.take() {
            Some(dialog) => {
                let body = dialog.body.iter().map(|said| said.text().to_owned());
                std::iter::once(dialog.title.clone()).chain(body).collect()
            }
            None => self.message.take().into_iter().collect(),
        };
    }

    // ----- The keys ----------------------------------------------------------------------

    /// Handles a key.
    pub fn press(&mut self, key: KeyCode, modifiers: KeyModifiers) {
        if modifiers.contains(KeyModifiers::CONTROL) {
            if key == KeyCode::Char('c') {
                self.interrupt();
            }
            return;
        }
        self.install_found = false;
        if self.dialog.is_some() {
            return self.press_dialog(key);
        }
        if self.typing {
            return self.type_key(key);
        }
        if key == KeyCode::Esc && (self.work.is_some() || self.planning.is_some()) {
            return self.stop();
        }
        if self.planning.is_some() && matches!(key, KeyCode::Char('/' | 'q')) {
            // A question comes: what is typed meanwhile would answer it.
            return;
        }
        if self.work.is_none() && self.planning.is_none() {
            self.message = None;
        }
        match key {
            KeyCode::Char('q') | KeyCode::Esc => match self.work.is_some() {
                // By mistake, most often: what was agreed to is not left for that.
                true => {
                    let text = "FERRO is at work: Esc stops it, Ctrl+C stops it and quits.";
                    self.message = Some(text.to_owned());
                }
                false => self.quit = true,
            },
            KeyCode::Tab | KeyCode::Right | KeyCode::Char('l') => self.switch(1),
            KeyCode::BackTab | KeyCode::Left | KeyCode::Char('h') => self.switch(-1),
            KeyCode::Down | KeyCode::Char('j') => self.select(1),
            KeyCode::Up | KeyCode::Char('k') => self.select(-1),
            KeyCode::PageDown => self.select(10),
            KeyCode::PageUp => self.select(-10),
            KeyCode::Home => self.select(isize::MIN),
            KeyCode::End => self.select(isize::MAX),
            KeyCode::Char('/') => self.typing = true,
            KeyCode::Char('r') => {
                // What is still true is said again.
                self.said.clear();
                self.unread = false;
                self.asks.push(Ask::Retry);
                self.look();
            }
            KeyCode::Char('w') => self.tell_all(),
            KeyCode::Char('f') => self.homebrew(),
            KeyCode::Char('U') => self.want(Want::UpgradeAll),
            KeyCode::Enter => match self.view {
                View::Updates | View::Installed => self.upgrade(),
                View::Find => self.install(),
                View::Services => self.service(),
            },
            KeyCode::Char('u') if matches!(self.view, View::Updates | View::Installed) => {
                self.upgrade();
            }
            KeyCode::Char('d') if matches!(self.view, View::Updates | View::Installed) => {
                if let Some(id) = self.row().map(|row| row.id.clone()) {
                    self.want(Want::Remove(id));
                }
            }
            KeyCode::Char('i') if self.view == View::Find => self.install(),
            KeyCode::Char('s') if self.view == View::Services => self.service(),
            _ => {}
        }
    }

    /// Text that was pasted: never taken for keys.
    pub fn paste(&mut self, text: &str) {
        if self.typing && self.dialog.is_none() {
            for c in text.chars().filter(|c| !c.is_control()) {
                self.type_key(KeyCode::Char(c));
            }
        }
    }

    fn interrupt(&mut self) {
        self.leaving = true;
        match self.work.is_some() || self.planning.is_some() {
            true => self.stop(),
            false => self.quit = true,
        }
    }

    fn stop(&mut self) {
        // Whatever is on the screen: the session knows whether it began.
        self.asks.push(Ask::Stop);
        let Some(work) = &mut self.work else {
            return;
        };
        if work.can_stop() {
            work.stopping = true;
        } else if self.leaving {
            self.message = Some("Quitting once this is done…".to_owned());
        } else {
            self.message = Some("This is not stopped in the middle.".to_owned());
        }
    }

    fn type_key(&mut self, key: KeyCode) {
        let text = match self.view {
            View::Find => &mut self.search,
            _ => &mut self.filter,
        };
        match key {
            KeyCode::Enter | KeyCode::Esc => {
                self.typing = false;
                return;
            }
            KeyCode::Down => return self.select(1),
            KeyCode::Up => return self.select(-1),
            KeyCode::Backspace => {
                if text.pop().is_none() {
                    return;
                }
            }
            KeyCode::Char(c) => text.push(c),
            _ => return,
        }
        self.selected[self.view as usize] = 0;
        if self.view == View::Find {
            self.look_for();
        }
    }

    fn press_dialog(&mut self, key: KeyCode) {
        let Some(dialog) = &mut self.dialog else {
            return;
        };
        let last = dialog.answers.len() - 1;
        let scroll = |by: isize| {
            dialog
                .scroll
                .set(dialog.scroll.get().saturating_add_signed(by))
        };
        // The letters of a text that was being typed do nothing: not even move the choice, that
        // the Enter which ends it would make.
        let key = match key {
            KeyCode::Char('l') if dialog.letters => KeyCode::Right,
            KeyCode::Char('h') if dialog.letters => KeyCode::Left,
            KeyCode::Char('j') if dialog.letters => KeyCode::Down,
            KeyCode::Char('k') if dialog.letters => KeyCode::Up,
            KeyCode::Char(_) if !dialog.letters => return,
            key => key,
        };
        match key {
            KeyCode::Down => scroll(1),
            KeyCode::Up => scroll(-1),
            KeyCode::PageDown => scroll(8),
            KeyCode::PageUp => scroll(-8),
            KeyCode::Right | KeyCode::Tab => {
                dialog.focus = (dialog.focus + 1) % (last + 1);
            }
            KeyCode::Left | KeyCode::BackTab => {
                dialog.focus = (dialog.focus + last) % (last + 1);
            }
            KeyCode::Char('y' | 'Y' | 'o' | 'O') if last > 0 => {
                self.answer(true);
            }
            KeyCode::Enter => {
                let yes = dialog.focus > 0;
                self.answer(yes);
            }
            KeyCode::Esc => self.answer(false),
            KeyCode::Char('n' | 'N' | 'q') => self.answer(false),
            _ => {}
        }
    }

    fn answer(&mut self, yes: bool) {
        let Some(dialog) = self.dialog.take() else {
            return;
        };
        match (dialog.about, yes) {
            (About::Nothing, _) => {}
            (_, false) if dialog.answers.len() > 1 => {
                self.message = Some("Cancelled. Nothing was changed.".to_owned());
            }
            (_, false) => {}
            (About::Homebrew(want), true) => {
                self.planning = want;
                self.message = Some("Looking at what Homebrew installed…".to_owned());
                self.asks.push(Ask::Follow);
            }
            (
                About::Plan {
                    number,
                    want,
                    changes,
                },
                true,
            ) => {
                self.work = Some(Work::new(want, changes));
                self.asks.push(Ask::Go { plan: number });
            }
        }
    }

    // ----- What is asked for -------------------------------------------------------------

    /// Asks what it would do. Nothing is done before it was shown and agreed to.
    fn want(&mut self, want: Want) {
        if self.work.is_some() || self.planning.is_some() {
            let text = "One thing at a time: Esc stops what is going on.";
            self.message = Some(text.to_owned());
            return;
        }
        self.message = Some(texts::planning(&want));
        self.planning = Some(want.clone());
        self.asks.push(Ask::Plan(want));
    }

    fn upgrade(&mut self) {
        let Some(row) = self.row() else {
            return;
        };
        let (id, newer) = (row.id.clone(), row.newer.is_some());
        // Not up to date: nobody can tell.
        let told = |note: &&Note| {
            matches!(
                note.what,
                What::Withdrawn | What::Unfollowed | What::InItsTap
            )
        };
        let told = row.notes.iter().find(told);
        match (newer, told) {
            (true, _) => self.want(Want::Upgrade(id)),
            (false, Some(note)) => self.message = Some(note.text.clone()),
            (false, None) => {
                let theirs = id.source == Source::Homebrew;
                self.message = Some(match &self.lists {
                    Some(lists) if theirs && !lists.complete => {
                        "Newer versions are being looked for…".to_owned()
                    }
                    Some(lists) if theirs && lists.unknown.is_some() => {
                        format!("{}.", texts::UNKNOWN)
                    }
                    _ => format!("{} is up to date.", id.name),
                });
            }
        }
    }

    fn install(&mut self) {
        // The line that is selected is about to be another one: that one is meant.
        if self.is_searching() {
            self.message = Some(format!("Looking for {}…", self.search));
            self.install_found = true;
            return;
        }
        let Some(row) = self.row() else {
            return;
        };
        let (id, installed) = (row.id.clone(), row.installed);
        match installed {
            true => self.message = Some(format!("{} is already installed.", id.name)),
            false => self.want(Want::Install(id)),
        }
    }

    fn service(&mut self) {
        let items = self.items();
        let Some(item) = items.get(self.at(items.len())) else {
            return;
        };
        let id = item.id.clone();
        let services = self.lists.iter().flat_map(|lists| &lists.services);
        let running = services.into_iter().any(|s| s.id == id && s.running);
        self.want(match running {
            true => Want::Stop(id),
            false => Want::Start(id),
        });
    }

    /// Where the Homebrew is that FERRO does not follow.
    pub(crate) fn unfollowed(&self) -> Option<&str> {
        match &self.lists.as_ref()?.homebrew {
            Homebrew::There { prefix } => Some(prefix),
            _ => None,
        }
    }

    fn homebrew(&mut self) {
        if let Some(prefix) = self.unfollowed().map(str::to_owned)
            && self.work.is_none()
            && self.planning.is_none()
        {
            self.ask_about_homebrew(&prefix, None);
        }
    }

    fn ask_about_homebrew(&mut self, prefix: &str, want: Option<Want>) {
        self.message = None;
        let (title, body, answers) = texts::homebrew(prefix);
        self.dialog = Some(Dialog::new(title, body, answers, About::Homebrew(want)));
    }

    /// How the last work ended, and every warning.
    fn tell_all(&mut self) {
        let mut body = Vec::new();
        if let Some((sentence, more)) = &self.last {
            body.push(Said::Strong(sentence.clone()));
            body.extend(more.iter().cloned());
        }
        // Those of the last work are said already.
        let warnings = self.warnings.iter().cloned().map(Said::Warning);
        let others: Vec<Said> = warnings.filter(|said| !body.contains(said)).collect();
        body.extend(others);
        if body.is_empty() {
            self.message = Some("Nothing was done, and there is no warning.".to_owned());
            return;
        }
        self.unread = false;
        self.dialog = Some(Dialog::told("What was done and said", body));
    }

    /// The keys of the moment, the most useful first: a narrow terminal cuts the end.
    pub(crate) fn help(&self) -> &'static str {
        if let Some(dialog) = &self.dialog {
            return match dialog.answers.len() {
                1 => "Enter close · ↑↓ read",
                _ => "←→ choose · Enter answer · Esc cancel · ↑↓ read",
            };
        }
        if self.typing {
            return match self.view {
                View::Find => "type a name · ↑↓ move · Enter done",
                _ => "type to filter · ↑↓ move · Enter done",
            };
        }
        if let Some(work) = &self.work {
            return match work.can_stop() {
                true => "Esc stop after this package · ←→ views · Ctrl+C stop and quit",
                false => "←→ views · Ctrl+C quit once this is done",
            };
        }
        if self.planning.is_some() {
            return "Esc stop looking · ←→ views";
        }
        match self.view {
            View::Updates => {
                "u update · U all · ←→ views · / filter · d uninstall · w messages · q quit"
            }
            View::Installed => {
                "u update · d uninstall · / filter · ←→ views · r look again · q quit"
            }
            View::Find => "/ search · i install · ←→ views · ↑↓ move · w messages · q quit",
            View::Services => "s start/stop · ←→ views · / filter · ↑↓ move · q quit",
        }
    }
}
