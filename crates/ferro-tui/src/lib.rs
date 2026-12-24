//! `ferro ui`: the packages, installed and available, and the services, in the
//! terminal. Everything it does goes through `ferro-core`, as the command line does,
//! and asks first.
//!
//! The state of the interface ([`App`]) knows nothing of the terminal: keys come in,
//! actions to confirm and run come out. [`draw`] paints it; [`run`] ties both to a
//! real terminal.
//!
//! The installation is opened to be read, and for each action, then left: while the
//! interface is there, other commands can change it, and what they changed is seen.

use std::collections::BTreeMap;
use std::panic::resume_unwind;
use std::sync::mpsc::{Receiver, Sender, channel};
use std::time::Duration;

use ferro_config::Paths;
use ferro_core::{Error, Ferro, InstallOptions, Progress, ServiceInfo, Step, Stop, Target};
use ratatui::Frame;
use ratatui::crossterm::event::{self, KeyCode, KeyEvent, KeyModifiers};
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{
    Block, Borders, Cell, Clear, Paragraph, Row, Table, TableState, Tabs, Wrap,
};

/// The views, in the order of their tabs.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum View {
    Installed,
    Available,
    Services,
}

impl View {
    const ALL: [View; 3] = [View::Installed, View::Available, View::Services];

    fn index(self) -> usize {
        match self {
            View::Installed => 0,
            View::Available => 1,
            View::Services => 2,
        }
    }

    fn title(self) -> &'static str {
        match self {
            View::Installed => "Installed",
            View::Available => "Available",
            View::Services => "Services",
        }
    }
}

/// A line of a view.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Item {
    pub name: String,
    pub version: String,
    /// What is shown after the version: the description, a newer version, a state.
    pub detail: String,
    /// Installed (Available), a newer version exists (Installed), running (Services).
    pub flag: bool,
}

/// What the user asked for, to confirm then run.
#[derive(Clone, PartialEq, Eq, Debug)]
pub enum Action {
    Install(String),
    Uninstall(String),
    Upgrade(String),
    StartService(String),
    StopService(String),
}

impl Action {
    fn question(&self) -> String {
        match self {
            Action::Install(name) => format!("Install {name}?"),
            Action::Uninstall(name) => format!("Uninstall {name}?"),
            Action::Upgrade(name) => format!("Upgrade {name}?"),
            Action::StartService(name) => format!("Start the service of {name}?"),
            Action::StopService(name) => format!("Stop the service of {name}?"),
        }
    }

    /// Whether it looks at a [`Stop`].
    fn can_stop(&self) -> bool {
        matches!(self, Action::Install(_) | Action::Upgrade(_))
    }
}

/// The action that is running.
#[derive(Clone, Debug)]
struct Work {
    can_stop: bool,
    stop: Stop,
}

/// The state of the interface.
#[derive(Debug)]
pub struct App {
    pub view: View,
    pub installed: Vec<Item>,
    pub available: Vec<Item>,
    pub services: Vec<Item>,
    /// The line selected in each view.
    selected: [usize; 3],
    /// What the lists are filtered by (`/`).
    pub filter: String,
    /// Typing the filter.
    pub filtering: bool,
    /// An action waiting for `y` or `n`.
    pub confirm: Option<Action>,
    /// The result of the last action, or why it failed.
    pub message: Option<String>,
    working: Option<Work>,
    pub quit: bool,
}

impl App {
    pub fn new(installed: Vec<Item>, available: Vec<Item>, services: Vec<Item>) -> App {
        App {
            view: View::Installed,
            installed,
            available,
            services,
            selected: [0; 3],
            filter: String::new(),
            filtering: false,
            confirm: None,
            message: None,
            working: None,
            quit: false,
        }
    }

    /// What FERRO knows now.
    pub fn load(paths: &Paths) -> Result<App, Error> {
        let mut app = App::new(Vec::new(), Vec::new(), Vec::new());
        app.reload(paths)?;
        Ok(app)
    }

    /// Reads everything again (after an action), keeping the view and the filter.
    pub fn reload(&mut self, paths: &Paths) -> Result<(), Error> {
        let ferro = Ferro::open(paths.clone())?;
        let outdated = ferro.outdated().unwrap_or_default();
        let withdrawn = ferro.withdrawn().unwrap_or_default();
        self.installed = ferro
            .list()?
            .into_iter()
            .map(|package| {
                let newer = outdated.iter().find(|o| o.name == package.name);
                let mut withdrawn = withdrawn.iter().filter(|w| !w.kept);
                let withdrawn = withdrawn.find(|w| w.name == package.name);
                Item {
                    detail: match (withdrawn, newer) {
                        (Some(withdrawn), _) => format!("withdrawn: {}", withdrawn.remedy),
                        (None, Some(newer)) => format!("{} available", newer.available),
                        (None, None) => package.description.clone(),
                    },
                    flag: newer.is_some(),
                    name: package.name,
                    version: package.version,
                }
            })
            .collect();
        self.available = ferro
            .search("", None)?
            .into_iter()
            .map(|result| Item {
                name: result.found.formula.package.name.clone(),
                version: result.found.formula.package.version.clone(),
                detail: result.found.formula.package.description.clone(),
                flag: result.installed.is_some(),
            })
            .collect();
        self.services = ferro.services()?.into_iter().map(service_item).collect();
        for (view, selected) in View::ALL.iter().zip(self.selected.iter_mut()) {
            let count = match view {
                View::Installed => self.installed.len(),
                View::Available => self.available.len(),
                View::Services => self.services.len(),
            };
            *selected = (*selected).min(count.saturating_sub(1));
        }
        Ok(())
    }

    /// The lines of the current view, as filtered.
    pub fn visible(&self) -> Vec<&Item> {
        let items = match self.view {
            View::Installed => &self.installed,
            View::Available => &self.available,
            View::Services => &self.services,
        };
        let filter = self.filter.to_lowercase();
        items
            .iter()
            .filter(|item| {
                filter.is_empty()
                    || item.name.contains(&filter)
                    || item.detail.to_lowercase().contains(&filter)
            })
            .collect()
    }

    /// The selected line of the current view.
    pub fn selected(&self) -> Option<&Item> {
        let visible = self.visible();
        visible
            .get(self.selected[self.view.index()].min(visible.len().saturating_sub(1)))
            .copied()
    }

    fn select(&mut self, delta: isize) {
        let count = self.visible().len();
        let index = &mut self.selected[self.view.index()];
        *index = if count == 0 {
            0
        } else {
            index.saturating_add_signed(delta).min(count - 1)
        };
    }

    fn switch(&mut self, delta: isize) {
        let next = (self.view.index() as isize + delta).rem_euclid(View::ALL.len() as isize);
        self.view = View::ALL[next as usize];
    }

    /// An action begins: until [`ended`](Self::ended), keys only ask it to stop.
    fn begin(&mut self, action: &Action) -> Stop {
        let work = Work {
            can_stop: action.can_stop(),
            stop: Stop::default(),
        };
        let stop = work.stop.clone();
        self.working = Some(work);
        self.message = Some("Working…".to_owned());
        stop
    }

    /// What the action is at, unless it was asked to stop: that stays shown.
    fn at(&mut self, message: String) {
        if self.working.as_ref().is_some_and(|w| !w.stop.asked()) {
            self.message = Some(message);
        }
    }

    fn ended(&mut self, message: String) {
        self.working = None;
        self.message = Some(message);
    }

    /// Handles a key. Returns the action to run once it was confirmed.
    pub fn on_key(&mut self, key: KeyCode, modifiers: KeyModifiers) -> Option<Action> {
        let interrupt = modifiers.contains(KeyModifiers::CONTROL) && key == KeyCode::Char('c');
        self.quit |= interrupt;
        if let Some(work) = &self.working {
            if interrupt || (work.can_stop && key == KeyCode::Esc) {
                work.stop.ask();
                self.message = Some(match (work.can_stop, interrupt) {
                    (true, false) => "Stopping after this package…".to_owned(),
                    (true, true) => "Stopping after this package, to quit…".to_owned(),
                    (false, _) => "Quitting once this is done…".to_owned(),
                });
            }
            return None;
        }
        if interrupt {
            self.message = None;
            return None;
        }
        if let Some(action) = self.confirm.take() {
            return match key {
                KeyCode::Char('y' | 'Y' | 'o' | 'O') | KeyCode::Enter => Some(action),
                _ => {
                    self.message = Some("Cancelled.".to_owned());
                    None
                }
            };
        }
        if self.filtering {
            match key {
                KeyCode::Enter | KeyCode::Esc => self.filtering = false,
                KeyCode::Backspace => {
                    self.filter.pop();
                }
                KeyCode::Char(c) => self.filter.push(c),
                _ => {}
            }
            self.select(0);
            return None;
        }
        self.message = None;
        let selected = self.selected().cloned();
        let ask = |action: Action| Some(action);
        let wanted = match (key, self.view, selected) {
            (KeyCode::Char('q') | KeyCode::Esc, ..) => {
                self.quit = true;
                None
            }
            (KeyCode::Tab | KeyCode::Right | KeyCode::Char('l'), ..) => {
                self.switch(1);
                None
            }
            (KeyCode::BackTab | KeyCode::Left | KeyCode::Char('h'), ..) => {
                self.switch(-1);
                None
            }
            (KeyCode::Down | KeyCode::Char('j'), ..) => {
                self.select(1);
                None
            }
            (KeyCode::Up | KeyCode::Char('k'), ..) => {
                self.select(-1);
                None
            }
            (KeyCode::Char('/'), ..) => {
                self.filtering = true;
                None
            }
            (KeyCode::Char('i'), View::Available, Some(item)) if !item.flag => {
                ask(Action::Install(item.name))
            }
            (KeyCode::Char('i'), View::Available, Some(item)) => {
                self.message = Some(format!("{} is already installed.", item.name));
                None
            }
            (KeyCode::Char('d'), View::Installed, Some(item)) => ask(Action::Uninstall(item.name)),
            (KeyCode::Char('u'), View::Installed, Some(item)) if item.flag => {
                ask(Action::Upgrade(item.name))
            }
            (KeyCode::Char('u'), View::Installed, Some(item)) => {
                self.message = Some(format!("{} is up to date.", item.name));
                None
            }
            (KeyCode::Char('s'), View::Services, Some(item)) if item.flag => {
                ask(Action::StopService(item.name))
            }
            (KeyCode::Char('s'), View::Services, Some(item)) => {
                ask(Action::StartService(item.name))
            }
            _ => None,
        };
        // Nothing runs before it is confirmed.
        self.confirm = wanted;
        None
    }

    /// The keys of the current view.
    fn help(&self) -> &'static str {
        if let Some(work) = &self.working {
            return match work.can_stop {
                true => "Esc stop after this package · Ctrl+C the same, then quit",
                false => "Ctrl+C quit once this is done",
            };
        }
        if self.filtering {
            return "type to filter · Enter done · Esc done";
        }
        match self.view {
            View::Installed => "↑↓ move · ←→ views · / filter · u upgrade · d uninstall · q quit",
            View::Available => "↑↓ move · ←→ views · / filter · i install · q quit",
            View::Services => "↑↓ move · ←→ views · / filter · s start/stop · q quit",
        }
    }
}

fn service_item(service: ServiceInfo) -> Item {
    Item {
        flag: service.state == "running",
        detail: service.state,
        name: service.package,
        version: service.version,
    }
}

/// Tells what an action is at.
struct Telling {
    to: Sender<String>,
    /// What was received of each of the packages downloaded together, and their number.
    received: BTreeMap<String, u64>,
    together: usize,
}

impl Telling {
    fn tell(&self, message: String) {
        // Nobody listens any more: the action goes on.
        let _ = self.to.send(message);
    }
}

impl Progress for Telling {
    fn step(&mut self, package: &str, step: Step) {
        self.tell(match step {
            Step::Download => format!("Downloading {package}…"),
            Step::Verify => format!("Verifying {package}…"),
            Step::Build => format!("Building {package}…"),
            Step::Install => format!("Installing {package}…"),
            Step::Cached | Step::Extract => return,
        });
    }

    fn downloading(&mut self, package: &str, received: u64, total: Option<u64>) {
        self.tell(match total.filter(|total| *total > 0) {
            Some(total) => format!(
                "Downloading {package}: {}%",
                received.min(total) * 100 / total
            ),
            None => format!("Downloading {package}: {}", megabytes(received)),
        });
    }

    fn prefetching(&mut self, count: usize, _: usize) {
        self.together = count;
        self.tell(format!("Downloading {count} packages…"));
    }

    fn receiving(&mut self, package: &str, received: u64, _: Option<u64>) {
        self.received.insert(package.to_owned(), received);
        let all = megabytes(self.received.values().sum());
        self.tell(format!("Downloading {} packages: {all}", self.together));
    }
}

fn megabytes(bytes: u64) -> String {
    format!("{:.1} MB", bytes as f64 / 1_048_576.0)
}

/// Runs a confirmed action, telling `to` what it is at; returns what to tell the user.
/// The installation is opened for it alone: what was published or installed meanwhile is
/// known, and nothing is held once it is done.
pub fn perform(paths: &Paths, action: &Action, stop: Stop, to: Sender<String>) -> String {
    let mut telling = Telling {
        to,
        received: BTreeMap::new(),
        together: 0,
    };
    let done = Ferro::open(paths.clone()).and_then(|mut ferro| {
        // One action is what `ferro rollback --all` undoes.
        ferro.start_batch();
        ferro.set_stop(stop);
        run_action(&mut ferro, action, &mut telling)
    });
    done.unwrap_or_else(|error| match error {
        Error::Stopped { done, of } => {
            format!("Stopped, as asked: {done} of {of} package(s) done.")
        }
        error => format!("Not done: {error}"),
    })
}

fn run_action(
    ferro: &mut Ferro,
    action: &Action,
    progress: &mut dyn Progress,
) -> Result<String, Error> {
    match action {
        Action::Install(name) => Target::parse(name)
            .and_then(|target| ferro.plan_install(&[target], InstallOptions::default()))
            .and_then(|plan| {
                if plan.builds().next().is_some() {
                    return Ok(format!(
                        "{name} is built from source: run `ferro install {name}`, which shows the build and asks for it."
                    ));
                }
                let installed = ferro.install(&plan, progress)?;
                Ok(format!("{} package(s) installed.", installed.len()))
            }),
        Action::Uninstall(name) => ferro.uninstall(name, false).map(|p| format!("{} {} uninstalled.", p.name, p.version)),
        Action::Upgrade(name) => ferro.plan_upgrade(std::slice::from_ref(name)).and_then(|plan| {
            if plan.builds().next().is_some() {
                return Ok(format!("The new version of {name} is built from source: run `ferro upgrade {name}`."));
            }
            let upgraded = ferro.install(&plan, progress)?;
            Ok(format!("{} package(s) upgraded.", upgraded.len()))
        }),
        Action::StartService(name) => ferro.service_start(name).map(|s| format!("{name}: {}.", s.state)),
        Action::StopService(name) => ferro.service_stop(name).map(|_| format!("{name}: stopped.")),
    }
}

/// Paints the interface.
pub fn draw(frame: &mut Frame, app: &App) {
    let [tabs, body, status, help] = Layout::vertical([
        Constraint::Length(3),
        Constraint::Min(3),
        Constraint::Length(1),
        Constraint::Length(1),
    ])
    .areas(frame.area());
    let accent = Style::new()
        .fg(Color::Rgb(255, 120, 40))
        .add_modifier(Modifier::BOLD);

    let titles: Vec<String> = View::ALL
        .iter()
        .map(|view| {
            let count = match view {
                View::Installed => app.installed.len(),
                View::Available => app.available.len(),
                View::Services => app.services.len(),
            };
            format!("{} ({count})", view.title())
        })
        .collect();
    frame.render_widget(
        Tabs::new(titles)
            .select(app.view.index())
            .highlight_style(accent)
            .block(
                Block::new()
                    .borders(Borders::ALL)
                    .title(Span::styled(" FERRO ", accent)),
            ),
        tabs,
    );

    let visible = app.visible();
    let rows = visible.iter().map(|item| {
        let mark = match (app.view, item.flag) {
            (View::Installed, true) => "↑",
            (View::Available, true) => "✓",
            (View::Services, true) => "●",
            _ => " ",
        };
        Row::new(vec![
            Cell::from(mark),
            Cell::from(item.name.clone()),
            Cell::from(item.version.clone()),
            Cell::from(item.detail.clone()),
        ])
    });
    let mut state = TableState::new();
    if !visible.is_empty() {
        state.select(Some(app.selected[app.view.index()].min(visible.len() - 1)));
    }
    let empty = match app.view {
        View::Installed => "No package is installed: see Available.",
        View::Available => "No package matches.",
        View::Services => "No installed package has a service.",
    };
    let title = if app.filter.is_empty() {
        String::new()
    } else {
        format!(" filter: {} ", app.filter)
    };
    if visible.is_empty() {
        frame.render_widget(
            Paragraph::new(empty).block(Block::new().borders(Borders::ALL).title(title)),
            body,
        );
    } else {
        let table = Table::new(
            rows,
            [
                Constraint::Length(1),
                Constraint::Length(16),
                Constraint::Length(10),
                Constraint::Min(10),
            ],
        )
        .row_highlight_style(Style::new().add_modifier(Modifier::REVERSED))
        .block(Block::new().borders(Borders::ALL).title(title));
        frame.render_stateful_widget(table, body, &mut state);
    }

    let message = if app.filtering {
        format!("/{}", app.filter)
    } else {
        app.message.clone().unwrap_or_default()
    };
    frame.render_widget(Paragraph::new(message), status);
    frame.render_widget(
        Paragraph::new(Line::from(app.help()).style(Style::new().fg(Color::DarkGray))),
        help,
    );

    if let Some(action) = &app.confirm {
        let area = centered(frame.area(), 44, 5);
        frame.render_widget(Clear, area);
        frame.render_widget(
            Paragraph::new(vec![
                Line::from(action.question()),
                Line::from(""),
                Line::from("y: yes · any other key: no"),
            ])
            .wrap(Wrap { trim: true })
            .block(Block::new().borders(Borders::ALL).border_style(accent)),
            area,
        );
    }
}

fn centered(area: Rect, width: u16, height: u16) -> Rect {
    let width = width.min(area.width);
    let height = height.min(area.height);
    Rect {
        x: area.x + (area.width - width) / 2,
        y: area.y + (area.height - height) / 2,
        width,
        height,
    }
}

/// Does an action, as [`perform`] does, while `turn` paints the interface and gives it the
/// keys, again and again.
fn work(
    app: &mut App,
    action: &Action,
    perform: impl FnOnce(Stop, Sender<String>) -> String + Send,
    mut turn: impl FnMut(&mut App) -> Result<(), Error>,
) -> Result<(), Error> {
    let stop = app.begin(action);
    let (to, told): (_, Receiver<String>) = channel();
    let (message, painted) = std::thread::scope(|scope| {
        let work = scope.spawn(|| perform(stop.clone(), to));
        let mut painted = Ok(());
        while !work.is_finished() && painted.is_ok() {
            if let Some(last) = told.try_iter().last() {
                app.at(last);
            }
            painted = turn(app);
        }
        if painted.is_err() {
            stop.ask();
        }
        // A panic is told already, on a terminal that is no longer the interface's: it ends
        // here too.
        let message = work.join().unwrap_or_else(|panic| resume_unwind(panic));
        (message, painted)
    });
    app.ended(message);
    painted
}

/// Another blank everywhere, for the next frame to be painted whole: only what changed
/// from one to the next is. Clearing the terminal asks it where its cursor is, and some do
/// not answer.
fn cover(frame: &mut Frame) {
    for cell in &mut frame.buffer_mut().content {
        cell.reset();
        cell.set_symbol("\u{a0}");
    }
}

/// Runs the interface in the terminal until the user quits.
pub fn run(paths: &Paths) -> Result<(), Error> {
    let mut app = App::load(paths)?;
    let io = |source: std::io::Error| Error::Io {
        action: "use",
        path: "the terminal".to_owned(),
        source,
    };
    // The key pressed, if there is one before the end of `within`.
    let pressed = |within: Duration| -> Result<Option<KeyEvent>, Error> {
        if !event::poll(within).map_err(io)? {
            return Ok(None);
        }
        let event = event::read().map_err(io)?;
        Ok(event.as_key_press_event())
    };
    let mut terminal = ratatui::init();
    let result = (|| -> Result<(), Error> {
        while !app.quit {
            terminal.draw(|frame| draw(frame, &app)).map_err(io)?;
            let Some(key) = pressed(Duration::from_secs(3600))? else {
                continue;
            };
            let Some(action) = app.on_key(key.code, key.modifiers) else {
                continue;
            };
            let perform = |stop, to| perform(paths, &action, stop, to);
            work(&mut app, &action, perform, |app| {
                terminal.draw(|frame| draw(frame, app)).map_err(io)?;
                if let Some(key) = pressed(Duration::from_millis(50))? {
                    app.on_key(key.code, key.modifiers);
                }
                Ok(())
            })?;
            if app.quit {
                break;
            }
            if let Err(error) = app.reload(paths) {
                let done = app.message.take().unwrap_or_default();
                app.message = Some(format!("{done} The lists are as before: {error}"));
            }
            // A warning may have been written over the interface.
            terminal.draw(cover).map_err(io)?;
        }
        Ok(())
    })();
    ratatui::restore();
    // Quitting was asked while an action was running: how it ended is said here.
    if let Some(message) = app.message.filter(|_| app.quit) {
        println!("{message}");
    }
    result
}

#[cfg(test)]
mod tests {
    use ratatui::Terminal;
    use ratatui::backend::TestBackend;

    use super::*;

    fn item(name: &str, version: &str, detail: &str, flag: bool) -> Item {
        Item {
            name: name.to_owned(),
            version: version.to_owned(),
            detail: detail.to_owned(),
            flag,
        }
    }

    fn app() -> App {
        App::new(
            vec![
                item("jq", "1.8.1", "1.8.2 available", true),
                item("ripgrep", "16.0.0", "Search", false),
            ],
            vec![
                item("bat", "0.27.0", "A cat clone", false),
                item("jq", "1.8.2", "JSON", true),
            ],
            vec![item("web", "1.0.0", "running", true)],
        )
    }

    fn press(app: &mut App, keys: &[KeyCode]) -> Option<Action> {
        let mut last = None;
        for key in keys {
            last = app.on_key(*key, KeyModifiers::NONE);
        }
        last
    }

    #[test]
    fn actions_are_asked_for_then_confirmed() {
        let mut app = app();
        // Upgrade the selected one: asked, not run.
        assert_eq!(press(&mut app, &[KeyCode::Char('u')]), None);
        assert_eq!(app.confirm, Some(Action::Upgrade("jq".to_owned())));
        assert_eq!(
            press(&mut app, &[KeyCode::Char('y')]),
            Some(Action::Upgrade("jq".to_owned()))
        );
        // Refused with any other key.
        press(&mut app, &[KeyCode::Down, KeyCode::Char('d')]);
        assert_eq!(app.confirm, Some(Action::Uninstall("ripgrep".to_owned())));
        assert_eq!(press(&mut app, &[KeyCode::Char('n')]), None);
        assert_eq!(
            (app.confirm.as_ref(), app.message.as_deref()),
            (None, Some("Cancelled."))
        );
        // Up to date: nothing to ask.
        press(&mut app, &[KeyCode::Char('u')]);
        assert_eq!(app.confirm, None);
        assert!(app.message.as_deref().unwrap().contains("up to date"));
    }

    #[test]
    fn views_filters_and_services() {
        let mut app = app();
        press(&mut app, &[KeyCode::Tab]);
        assert_eq!(app.view, View::Available);
        press(&mut app, &[KeyCode::Char('i')]);
        assert_eq!(app.confirm, Some(Action::Install("bat".to_owned())));
        press(&mut app, &[KeyCode::Esc]);
        // Already installed: said so.
        press(&mut app, &[KeyCode::Down, KeyCode::Char('i')]);
        assert!(
            app.message
                .as_deref()
                .unwrap()
                .contains("already installed")
        );
        // Filter.
        press(
            &mut app,
            &[
                KeyCode::Char('/'),
                KeyCode::Char('c'),
                KeyCode::Char('a'),
                KeyCode::Enter,
            ],
        );
        assert_eq!(app.visible().len(), 1);
        assert_eq!(app.selected().unwrap().name, "bat");
        press(
            &mut app,
            &[
                KeyCode::Char('/'),
                KeyCode::Backspace,
                KeyCode::Backspace,
                KeyCode::Esc,
            ],
        );
        assert_eq!(app.visible().len(), 2);
        // Services: a running one is stopped.
        press(&mut app, &[KeyCode::Right, KeyCode::Char('s')]);
        assert_eq!(app.confirm, Some(Action::StopService("web".to_owned())));
        // Around the tabs, and out.
        press(&mut app, &[KeyCode::Esc, KeyCode::Tab]);
        assert_eq!(app.view, View::Installed);
        press(&mut app, &[KeyCode::Char('q')]);
        assert!(app.quit);
        let mut app = self::app();
        app.on_key(KeyCode::Char('c'), KeyModifiers::CONTROL);
        assert!(app.quit);
    }

    #[test]
    fn the_interface_is_drawn() {
        let mut app = app();
        let mut terminal = Terminal::new(TestBackend::new(80, 16)).unwrap();
        terminal.draw(|frame| draw(frame, &app)).unwrap();
        let screen = format!("{:?}", terminal.backend().buffer());
        assert!(
            screen.contains("Installed (2)") && screen.contains("Services (1)"),
            "{screen}"
        );
        assert!(screen.contains("1.8.2 available") && screen.contains("q quit"));
        press(&mut app, &[KeyCode::Char('d')]);
        terminal.draw(|frame| draw(frame, &app)).unwrap();
        let screen = format!("{:?}", terminal.backend().buffer());
        assert!(screen.contains("Uninstall jq?"), "{screen}");
        // Small terminals too.
        let mut small = Terminal::new(TestBackend::new(30, 8)).unwrap();
        small.draw(|frame| draw(frame, &app)).unwrap();
    }

    /// An action, without a terminal: what it tells, and the end.
    fn act(paths: &Paths, app: &mut App, action: Action) -> (Vec<String>, String) {
        let mut told = Vec::new();
        let perform = |stop, to| perform(paths, &action, stop, to);
        work(app, &action, perform, |app| {
            told.extend(app.message.clone());
            std::thread::sleep(Duration::from_millis(2));
            Ok(())
        })
        .unwrap();
        told.dedup();
        app.reload(paths).unwrap();
        (told, app.message.clone().unwrap())
    }

    struct World {
        _dir: ferro_testkit::TempDir,
        server: ferro_testkit::TestServer,
        paths: Paths,
    }

    impl World {
        fn new() -> World {
            let dir = ferro_testkit::TempDir::new("tui");
            World {
                paths: Paths::at(dir.path().join("ferro")),
                _dir: dir,
                server: ferro_testkit::TestServer::start(),
            }
        }

        fn publish(&self, name: &str, needs: &[&str]) {
            let registries = self.paths.registries();
            ferro_testkit::publish_tool(&self.server, &registries, "test", name, "1.0.0", needs);
        }
    }

    #[test]
    fn what_was_written_over_it_goes() {
        let app = app();
        let mut terminal = Terminal::new(TestBackend::new(80, 16)).unwrap();
        terminal.draw(|frame| draw(frame, &app)).unwrap();
        let screen = terminal.backend().buffer().clone();
        // Not through the terminal of the interface, which knows nothing of it.
        let mut warning = ratatui::buffer::Cell::default();
        warning.set_symbol("W");
        let cells = (0..80).map(|x| (x, 7, &warning));
        ratatui::backend::Backend::draw(terminal.backend_mut(), cells).unwrap();
        terminal.draw(|frame| draw(frame, &app)).unwrap();
        assert_ne!(*terminal.backend().buffer(), screen);
        terminal.draw(cover).unwrap();
        terminal.draw(|frame| draw(frame, &app)).unwrap();
        assert_eq!(*terminal.backend().buffer(), screen);
    }

    #[test]
    fn it_loads_and_acts_on_a_real_installation() {
        let world = World::new();
        let paths = &world.paths;
        world.publish("tool", &[]);
        let mut app = App::load(paths).unwrap();
        assert!(app.installed.is_empty());
        assert!(app.available.iter().any(|i| i.name == "tool"));
        let (_, message) = act(paths, &mut app, Action::Install("tool".to_owned()));
        assert_eq!(message, "1 package(s) installed.");
        assert_eq!(app.installed[0].name, "tool");
        assert!(app.available.iter().any(|i| i.name == "tool" && i.flag));
        let (_, message) = act(paths, &mut app, Action::Uninstall("tool".to_owned()));
        assert!(message.contains("uninstalled"), "{message}");
        let (_, message) = act(paths, &mut app, Action::Uninstall("tool".to_owned()));
        assert!(message.starts_with("Not done"), "{message}");
    }

    #[test]
    fn others_can_work_while_it_is_there_and_it_sees_what_they_did() {
        let world = World::new();
        let paths = &world.paths;
        world.publish("tool", &[]);
        let mut app = App::load(paths).unwrap();
        act(paths, &mut app, Action::Install("tool".to_owned()));
        // The interface is still there, and another command installs.
        world.publish("other", &[]);
        world.publish("third", &[]);
        let mut ferro = Ferro::open(paths.clone()).unwrap();
        let target = Target::parse("other").unwrap();
        let plan = ferro.plan_install(&[target], InstallOptions::default());
        ferro
            .install(&plan.unwrap(), &mut ferro_core::Silent)
            .unwrap();
        drop(ferro);
        // What was published since the beginning can be installed.
        let (_, message) = act(paths, &mut app, Action::Install("third".to_owned()));
        assert_eq!(message, "1 package(s) installed.");
        let names: Vec<&str> = app.installed.iter().map(|i| i.name.as_str()).collect();
        assert_eq!(names, ["other", "third", "tool"]);
    }

    #[test]
    fn it_says_what_it_is_at_and_is_asked_to_stop() {
        let world = World::new();
        let paths = &world.paths;
        world.publish("base", &[]);
        world.publish("tool", &["base"]);
        let path = "/tool-1.0.0.tar.gz";
        world.server.hold_after(path, 100);
        let mut app = App::load(paths).unwrap();
        let action = Action::Install("tool".to_owned());
        let mut told = Vec::new();
        let begun = std::time::Instant::now();
        let perform = |stop, to| perform(paths, &action, stop, to);
        work(&mut app, &action, perform, |app| {
            if begun.elapsed() > Duration::from_secs(30) {
                world.server.release(path);
            }
            told.extend(app.message.clone());
            assert!(app.help().starts_with("Esc stop"), "{}", app.help());
            // Other keys wait.
            app.on_key(KeyCode::Char('q'), KeyModifiers::NONE);
            if world.server.hits(path) > 0 && told.iter().any(|m| m.ends_with("MB")) {
                app.on_key(KeyCode::Esc, KeyModifiers::NONE);
                let message = app.message.as_deref();
                assert_eq!(message, Some("Stopping after this package…"));
            }
            std::thread::sleep(Duration::from_millis(2));
            Ok(())
        })
        .unwrap();
        assert!(!app.quit && app.working.is_none());
        assert_eq!(
            app.message.as_deref(),
            Some("Stopped, as asked: 0 of 2 package(s) done.")
        );
        assert!(told.contains(&"Downloading 2 packages: 0.0 MB".to_owned()));
        world.server.release(path);
        let (_, message) = act(paths, &mut app, action);
        assert_eq!(message, "2 package(s) installed.");
        // Together: one action is undone at once.
        let mut ferro = Ferro::open(paths.clone()).unwrap();
        ferro
            .rollback_batch(false, &mut ferro_core::Silent)
            .unwrap();
        assert!(ferro.list().unwrap().is_empty());
    }

    #[test]
    fn a_panic_of_the_action_ends_the_interface() {
        let mut app = app();
        let action = Action::Install("bat".to_owned());
        let ended = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            work(&mut app, &action, |_, _| panic!("trial"), |_| Ok(()))
        }));
        let panic = ended.unwrap_err();
        assert_eq!(panic.downcast_ref::<&str>(), Some(&"trial"));
    }

    #[test]
    fn ctrl_c_quits_once_the_action_ended() {
        let mut app = app();
        let stop = app.begin(&Action::Uninstall("jq".to_owned()));
        app.on_key(KeyCode::Esc, KeyModifiers::NONE);
        assert!(!stop.asked() && !app.quit);
        app.on_key(KeyCode::Char('c'), KeyModifiers::CONTROL);
        assert!(stop.asked() && app.quit);
        assert_eq!(app.message.as_deref(), Some("Quitting once this is done…"));
        app.ended("jq 1.8.1 uninstalled.".to_owned());
        assert_eq!(app.message.as_deref(), Some("jq 1.8.1 uninstalled."));
    }
}
