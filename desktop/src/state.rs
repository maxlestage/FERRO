//! What the window knows. Nothing here draws, nor talks to the session: what it tells comes
//! in, what is clicked comes in, and what to ask it comes out.

use std::collections::BTreeSet;

use ferro_messages::{
    Ask, Card, End, Found, Hello, Homebrew, Lists, PROTOCOL, Row, Service, Step, Tell, Trouble,
    Want, What,
};

use crate::texts::Lang;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum View {
    Updates,
    Installed,
    Find,
    Services,
}

impl View {
    pub const ALL: [View; 4] = [View::Updates, View::Installed, View::Find, View::Services];
}

/// What is over the lists, and is to be answered or closed first.
#[derive(Clone, PartialEq, Debug)]
pub enum Dialog {
    /// Whether FERRO takes care of the packages of Homebrew, to do this or for itself.
    Homebrew {
        prefix: String,
        want: Option<Want>,
    },
    Plan {
        number: u64,
        card: Card,
    },
    Trouble {
        trouble: Trouble,
        warned: Vec<String>,
    },
    /// How it ended, when a sentence does not say it all.
    End {
        end: End,
        warned: Vec<String>,
    },
    Warnings,
}

/// The line at the bottom.
#[derive(Clone, PartialEq, Debug)]
pub enum Notice {
    Cancelled,
    /// FERRO takes care of the packages of Homebrew.
    Followed,
    /// What is being done has no middle to stop at.
    NotStopped,
    /// The window closes once the package in hand is finished.
    Leaving,
    Ended(End),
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
    pub waiting: bool,
    /// Why a download is being tried again.
    pub again: Option<String>,
    pub stopping: bool,
    warned: Vec<String>,
}

/// Where it is, for one line and a bar.
#[derive(Clone, PartialEq, Debug)]
pub struct Progress<'a> {
    pub step: Option<Step>,
    pub name: &'a str,
    /// The third of five; nothing when there is one.
    pub place: Option<(usize, usize)>,
    /// What was received, and of how much.
    pub bytes: Option<(u64, Option<u64>)>,
    pub fraction: f32,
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
    pub fn can_stop(&self) -> bool {
        let long = matches!(
            self.want,
            Want::Install(_) | Want::Upgrade(_) | Want::UpgradeAll
        );
        self.waiting || long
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

    pub fn progress(&self) -> Progress<'_> {
        let place = |at: usize, of: usize| (of > 1).then(|| (at.min(of), of));
        let parts = (self.together + self.of).max(1) as f32;
        let part = |(_, received, total): &(String, u64, Option<u64>)| match total {
            Some(total @ 1..) => (*received as f32 / *total as f32).min(1.0),
            _ => 0.0,
        };
        // Those that are put in place are all downloaded.
        let downloaded = match self.begun.is_empty() {
            true => self.ready as f32 + self.coming.iter().map(part).sum::<f32>(),
            false => self.together as f32,
        };
        let placed = self.begun.len().saturating_sub(1) as f32;
        let fraction = ((downloaded + placed) / parts).clamp(0.0, 1.0);
        match (self.coming.first(), &self.last) {
            (Some((name, received, total)), _) => Progress {
                step: Some(Step::Download),
                name,
                place: place(self.ready + 1, self.together),
                bytes: Some((*received, *total)),
                fraction,
            },
            (None, Some((name, step))) => Progress {
                step: Some(*step),
                name,
                place: match step {
                    Step::Install => place(self.begun.len(), self.of),
                    _ => None,
                },
                bytes: None,
                fraction,
            },
            (None, None) => Progress {
                step: None,
                name: "",
                place: None,
                bytes: None,
                fraction,
            },
        }
    }
}

#[derive(Debug)]
pub struct State {
    pub lang: Lang,
    pub view: View,
    pub hello: Option<Hello>,
    pub lists: Option<Lists>,
    pub found: Found,
    pub search: String,
    searches: u64,
    /// What the lists are filtered by.
    pub filter: String,
    pub dialog: Option<Dialog>,
    /// Asked for, and not planned yet.
    pub planning: Option<Want>,
    pub work: Option<Work>,
    pub notice: Option<Notice>,
    /// What the engine warned of, each once.
    pub warnings: Vec<String>,
    /// The session is not there any more, and what it said.
    pub gone: Option<String>,
    /// The session speaks another language than this window: one of the two is too old.
    pub stranger: bool,
    /// The window closes as soon as what is going on ends.
    leaving: bool,
    pub quit: bool,
    pub asks: Vec<Ask>,
}

impl State {
    pub fn new(lang: Lang) -> State {
        let mut state = State {
            lang,
            view: View::Updates,
            hello: None,
            lists: None,
            found: Found::default(),
            search: String::new(),
            searches: 0,
            filter: String::new(),
            dialog: None,
            planning: None,
            work: None,
            notice: None,
            warnings: Vec::new(),
            gone: None,
            stranger: false,
            leaving: false,
            quit: false,
            asks: vec![Ask::Hello],
        };
        state.look();
        state
    }

    /// There is no session to talk to.
    pub fn without(lang: Lang, why: String) -> State {
        State {
            gone: Some(why),
            asks: Vec::new(),
            ..State::new(lang)
        }
    }

    fn look(&mut self) {
        self.asks.push(Ask::Lists);
        self.look_for();
    }

    pub fn look_for(&mut self) {
        self.searches += 1;
        // A text that was pasted by mistake: what is sent has a limit.
        let text = self.search.trim().chars().take(200).collect();
        let number = self.searches;
        self.asks.push(Ask::Search { number, text });
    }

    /// Everything is looked at again, what could not be reached too.
    pub fn refresh(&mut self) {
        self.warnings.clear();
        self.notice = None;
        self.asks.push(Ask::Retry);
        self.look();
    }

    pub fn is_searching(&self) -> bool {
        self.found.number != self.searches || self.found.partial
    }

    /// Whether what is clicked can be planned.
    pub fn is_free(&self) -> bool {
        self.work.is_none() && self.planning.is_none() && self.gone.is_none() && !self.stranger
    }

    // ----- The lists ---------------------------------------------------------------------

    /// What is to be looked at: a newer version, or one that must not stay.
    fn is_update(row: &Row) -> bool {
        let withdrawn = row.notes.iter().any(|note| note.what == What::Withdrawn);
        row.newer.is_some() || withdrawn
    }

    /// Those that are upgraded with everything else.
    fn comes(row: &Row) -> bool {
        let stays = [What::Pinned, What::Held, What::Elsewhere];
        row.newer.is_some() && !row.notes.iter().any(|note| stays.contains(&note.what))
    }

    pub fn count(&self, view: View) -> Option<usize> {
        let lists = self.lists.as_ref()?;
        let rows = lists.installed.iter();
        match view {
            View::Updates if !lists.complete || lists.unknown.is_some() => None,
            View::Updates => Some(rows.filter(|row| State::is_update(row)).count()),
            View::Installed => Some(lists.installed.len()),
            View::Find => None,
            View::Services => Some(lists.services.len()),
        }
    }

    pub fn can_update_all(&self) -> bool {
        let rows = self.lists.iter().flat_map(|lists| &lists.installed);
        self.is_free() && rows.into_iter().any(State::comes)
    }

    fn is_shown(&self, texts: &[&str]) -> bool {
        let filter = self.filter.trim().to_lowercase();
        filter.is_empty()
            || texts
                .iter()
                .any(|text| text.to_lowercase().contains(&filter))
    }

    /// The lines of the view that is open, as filtered; services have [`State::services`].
    pub fn rows(&self) -> Vec<&Row> {
        if self.view == View::Find {
            return self.found.rows.iter().collect();
        }
        let rows = self.lists.iter().flat_map(|lists| &lists.installed);
        rows.filter(|row| self.view != View::Updates || State::is_update(row))
            .filter(|row| self.is_shown(&[&row.id.name, &row.about]))
            .collect()
    }

    pub fn services(&self) -> Vec<&Service> {
        let services = self.lists.iter().flat_map(|lists| &lists.services);
        services
            .filter(|service| self.is_shown(&[&service.id.name]))
            .collect()
    }

    /// The Homebrew that FERRO leaves alone, and could take care of.
    pub fn left_alone(&self) -> Option<&str> {
        match &self.lists.as_ref()?.homebrew {
            Homebrew::There { prefix } => Some(prefix),
            Homebrew::None | Homebrew::Followed { .. } => None,
        }
    }

    // ----- What is clicked ---------------------------------------------------------------

    pub fn want(&mut self, want: Want) {
        if self.is_free() {
            self.notice = None;
            self.planning = Some(want.clone());
            self.asks.push(Ask::Plan(want));
        }
    }

    pub fn ask_about_homebrew(&mut self) {
        let prefix = self.left_alone().map(str::to_owned);
        if let Some(prefix) = prefix.filter(|_| self.is_free()) {
            self.dialog = Some(Dialog::Homebrew { prefix, want: None });
        }
    }

    /// Closes what is over the lists: nothing is agreed to.
    pub fn refuse(&mut self) {
        let asked = match self.dialog.take() {
            Some(Dialog::Plan { card, .. }) => !card.changes.is_empty(),
            Some(Dialog::Homebrew { .. }) => true,
            _ => false,
        };
        if asked {
            self.notice = Some(Notice::Cancelled);
        }
    }

    pub fn agree(&mut self) {
        match self.dialog.take() {
            Some(Dialog::Plan { number, card }) if !card.changes.is_empty() => {
                self.work = Some(Work::new(card.want, card.changes.len()));
                self.asks.push(Ask::Go { plan: number });
            }
            Some(Dialog::Homebrew { want, .. }) => {
                self.planning = want;
                self.asks.push(Ask::Follow);
            }
            _ => {}
        }
    }

    pub fn stop(&mut self) {
        self.asks.push(Ask::Stop);
        if let Some(work) = &mut self.work {
            match work.can_stop() {
                true => work.stopping = true,
                false => self.notice = Some(Notice::NotStopped),
            }
        }
    }

    /// The window is being closed. Whether it can be now: a package is not left halfway, and
    /// what comes next is not begun.
    pub fn leave(&mut self) -> bool {
        if self.work.is_none() || self.gone.is_some() {
            return true;
        }
        if !std::mem::replace(&mut self.leaving, true) {
            self.stop();
        }
        self.notice = Some(Notice::Leaving);
        false
    }

    // ----- What the session tells --------------------------------------------------------

    pub fn hear(&mut self, tell: Tell) {
        match tell {
            Tell::Hello(hello) => {
                self.stranger = hello.protocol != PROTOCOL;
                if let Some(lang) = Lang::of(&hello.languages) {
                    self.lang = lang;
                }
                self.hello = Some(hello);
            }
            Tell::NotUnderstood(_) => self.stranger = true,
            Tell::Lists(lists) => self.lists = Some(lists),
            // Not of a text that is no longer there.
            Tell::Found(found) if found.number == self.searches => self.found = found,
            Tell::Found(_) => {}
            Tell::Homebrew { prefix } => {
                let want = self.planning.take();
                self.work = None;
                self.dialog = Some(Dialog::Homebrew { prefix, want });
            }
            Tell::Followed => {
                self.notice = Some(Notice::Followed);
                self.asks.push(Ask::Lists);
                self.asks.extend(self.planning.clone().map(Ask::Plan));
            }
            Tell::Plan { number, card } => {
                (self.planning, self.work, self.notice) = (None, None, None);
                self.dialog = Some(Dialog::Plan { number, card });
                // Nobody will answer it.
                self.quit |= self.leaving;
            }
            Tell::Trouble(trouble) => {
                self.planning = None;
                let warned = self.work.take().map_or_else(Vec::new, |work| work.warned);
                self.dialog = Some(Dialog::Trouble { trouble, warned });
                self.quit |= self.leaving;
            }
            Tell::Waiting => {
                if let Some(work) = &mut self.work {
                    work.waiting = true;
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
            Tell::End(end) => self.ended(end),
            Tell::Warning(text) => {
                if let Some(work) = &mut self.work
                    && !work.warned.contains(&text)
                {
                    work.warned.push(text.clone());
                }
                if !self.warnings.contains(&text) {
                    self.warnings.push(text);
                }
            }
        }
    }

    fn ended(&mut self, end: End) {
        self.planning = None;
        if let Some(work) = self.work.take() {
            self.look();
            // Stopped before anything was done, there is only that to say.
            let nothing = end.stopped && end.done.is_empty();
            let more = !end.troubles.is_empty()
                || !end.notes.is_empty()
                || !work.warned.is_empty()
                || (!end.left.is_empty() && !nothing);
            if more {
                let (end, warned) = (end.clone(), work.warned);
                self.dialog = Some(Dialog::End { end, warned });
            }
        }
        self.notice = Some(Notice::Ended(end));
        self.quit |= self.leaving;
    }

    pub fn lost(&mut self, why: String) {
        (self.planning, self.work, self.dialog) = (None, None, None);
        self.gone = Some(why);
        self.quit |= self.leaving;
    }
}
