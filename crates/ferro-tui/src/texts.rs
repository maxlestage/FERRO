//! The words of the interface, for the facts a session tells.

use ferro_session::messages::{
    Card, Change, End, How, Kind, Reason, Row, Source, Trouble, Want, What,
};

/// A line of a text, and what it is.
#[derive(Clone, PartialEq, Eq, Debug)]
pub enum Said {
    Plain(String),
    /// To be seen first.
    Strong(String),
    Warning(String),
    /// To type in a terminal: never cut nor changed.
    Command(String),
}

impl Said {
    pub fn text(&self) -> &str {
        match self {
            Said::Plain(text) | Said::Strong(text) | Said::Warning(text) | Said::Command(text) => {
                text
            }
        }
    }
}

fn plain(text: impl Into<String>) -> Said {
    Said::Plain(text.into())
}

/// Its catalog could not be had.
pub const UNKNOWN: &str = "The newer versions of Homebrew's are not known: r tries again";

/// `1 package`, `3 packages`.
pub fn count(number: usize, what: &str) -> String {
    let s = if number == 1 { "" } else { "s" };
    format!("{number} {what}{s}")
}

pub fn megabytes(bytes: u64) -> String {
    format!("{:.1}", bytes as f64 / 1_048_576.0)
}

/// Where a package comes from.
pub fn source(row: &Row) -> &str {
    match (row.id.source, row.id.kind) {
        (Source::Ferro, _) => row.registry.as_deref().unwrap_or("FERRO"),
        (Source::Homebrew, Kind::Package) => "Homebrew",
        (Source::Homebrew, Kind::Application) => "Application",
    }
}

pub fn what(what: What) -> &'static str {
    match what {
        What::Withdrawn => "withdrawn",
        What::Pinned => "pinned",
        What::Leaving => "on its way out",
        What::Held => "held",
        What::Unfollowed => "not followed",
        What::InItsTap => "newer in its tap",
        What::Elsewhere => "in a terminal",
    }
}

/// `node 26.1 → 26.2`: a change that is to be made, or that was.
fn change(change: &Change) -> String {
    let name = &change.id.name;
    match &change.how {
        How::Install { version } => format!("+ {name} {version}"),
        How::Replace { from, to } => format!("↑ {name} {from} → {to}"),
        How::Remove { version } => format!("- {name} {version}"),
        How::Keep => format!("= {name} is there as a dependency: it will count as asked for"),
        How::Start => format!("  the service of {name} starts, now and at each login"),
        How::Stop => format!("  the service of {name} stops, and starts no more at login"),
    }
}

/// What was done, in a few words.
fn done(change: &Change) -> String {
    let name = &change.id.name;
    match &change.how {
        How::Install { version } => format!("{name} {version} installed"),
        How::Replace { from, to } => format!("{name} {from} → {to}"),
        How::Remove { version } => format!("{name} {version} uninstalled"),
        How::Keep => format!("{name} counts as asked for"),
        How::Start => format!("the service of {name} started"),
        How::Stop => format!("the service of {name} stopped"),
    }
}

/// The question a plan asks.
pub fn question(want: &Want) -> String {
    match want {
        Want::Install(id) => format!("Install {}?", id.name),
        Want::Upgrade(id) => format!("Update {}?", id.name),
        Want::UpgradeAll => "Update everything?".to_owned(),
        Want::Remove(id) => format!("Uninstall {}?", id.name),
        Want::Start(id) => format!("Start the service of {}?", id.name),
        Want::Stop(id) => format!("Stop the service of {}?", id.name),
    }
}

/// What is being prepared, before there is a plan.
pub fn planning(want: &Want) -> String {
    match want {
        Want::Install(id) => format!("Looking at what installing {} means…", id.name),
        Want::Upgrade(id) => format!("Looking at what updating {} means…", id.name),
        Want::UpgradeAll => "Looking at what updating everything means…".to_owned(),
        Want::Remove(id) => format!("Looking at what uninstalling {} means…", id.name),
        Want::Start(id) | Want::Stop(id) => format!("Looking at the service of {}…", id.name),
    }
}

/// The two answers to a plan; the first one refuses.
pub fn answers(card: &Card) -> Vec<String> {
    if card.changes.is_empty() {
        return vec!["Close".to_owned()];
    }
    let packages = |verb: &str| match card.changes.len() {
        1 => verb.to_owned(),
        number => format!("{verb} {}", things(number, &card.changes)),
    };
    let yes = match card.want {
        Want::Install(_) => packages("Install"),
        Want::Upgrade(_) | Want::UpgradeAll => packages("Update"),
        Want::Remove(_) => "Uninstall".to_owned(),
        Want::Start(_) => "Start".to_owned(),
        Want::Stop(_) => "Stop".to_owned(),
    };
    vec!["Cancel".to_owned(), yes]
}

/// `44 packages`, `2 applications`, or `5 packages and applications`.
fn things(number: usize, changes: &[Change]) -> String {
    let applications = changes.iter().filter(|c| c.id.kind == Kind::Application);
    match applications.count() {
        0 => count(number, "package"),
        all if all == number => count(number, "application"),
        _ => format!("{number} packages and applications"),
    }
}

/// A plan, in full.
pub fn card(card: &Card) -> Vec<Said> {
    let mut said = Vec::new();
    if card.changed {
        let text = "The plan changed meanwhile. Here is the new one.";
        said.push(Said::Strong(text.to_owned()));
    }
    let changes = &card.changes;
    if changes.is_empty() {
        said.push(plain(match card.elsewhere.is_empty() {
            true => "There is nothing to do.",
            false => "There is nothing that can be done from here.",
        }));
    } else if let Some(summary) = summary(card) {
        said.push(plain(summary));
    }
    if let Some(prefix) = card.prefix.as_ref().filter(|_| !changes.is_empty()) {
        let from = match changes.iter().all(|c| c.id.source == Source::Homebrew) {
            true => "From Homebrew, in",
            false => "Those of Homebrew are in",
        };
        said.push(plain(format!("{from} {prefix}")));
    }
    if matches!(&card.want, Want::Remove(id) if id.kind == Kind::Application) {
        said.push(plain("Your documents are not touched."));
    }
    said.extend(card.warnings.iter().cloned().map(Said::Warning));
    for trouble in &card.elsewhere {
        said.extend(elsewhere(trouble));
    }
    if !changes.is_empty() {
        said.push(plain("The same in a terminal:"));
        said.push(Said::Command(card.command.clone()));
        said.push(plain(""));
        said.extend(changes.iter().map(|c| plain(change(c))));
    }
    said
}

/// `44 packages: ffmpeg 8.1, and 43 that it needs`; nothing when the list says as much.
fn summary(card: &Card) -> Option<String> {
    let changes = &card.changes;
    let counted = things(changes.len(), changes);
    match &card.want {
        Want::Install(id) | Want::Upgrade(id) if changes.len() > 1 => {
            let own = changes.iter().find(|c| c.id == *id || c.asked)?;
            let version = match &own.how {
                How::Install { version } | How::Replace { to: version, .. } => version,
                _ => return Some(counted),
            };
            let name = &own.id.name;
            let others = match changes.len() - 1 {
                1 => "1 other that goes with it".to_owned(),
                others => format!("{others} others that go with it"),
            };
            Some(format!("{counted}: {name} {version}, and {others}"))
        }
        Want::UpgradeAll => Some(counted),
        _ => None,
    }
}

/// What is not done from here, in the list of a plan.
fn elsewhere(trouble: &Trouble) -> Vec<Said> {
    let name = trouble.name.as_deref().unwrap_or_default();
    let why = match trouble.reason {
        Reason::Administrator => format!("Left out: {name} needs the administrator."),
        Reason::Maker => format!("Left out: a program of its maker installs {name}."),
        Reason::Build => format!("Left out: {name} is built from source."),
        Reason::Failed if name.is_empty() => format!("Left out: {}", trouble.text),
        Reason::Failed => format!("Left out: {name}. {}", trouble.text),
    };
    let mut said = vec![Said::Warning(why)];
    said.extend(trouble.commands.iter().cloned().map(Said::Command));
    said
}

/// Why nothing is done.
pub fn trouble(trouble: &Trouble) -> (String, Vec<Said>) {
    let (title, more) = match trouble.reason {
        Reason::Administrator => (
            "This needs the administrator.",
            "FERRO never asks for a password here. In a terminal:",
        ),
        Reason::Maker => (
            "This runs a program of its maker.",
            "FERRO does not see what it changes, and does not run it here. In a terminal:",
        ),
        Reason::Build => (
            "This is built from source.",
            "What the build runs is to be read first. In a terminal:",
        ),
        Reason::Failed => ("Not done.", "In a terminal:"),
    };
    let mut said = vec![plain(trouble.text.clone())];
    if !trouble.commands.is_empty() {
        said.push(plain(""));
        said.push(plain(more));
        said.extend(trouble.commands.iter().cloned().map(Said::Command));
    }
    (title.to_owned(), said)
}

/// How it ended, in one sentence.
pub fn ended(end: &End) -> String {
    let (number, of) = (end.done.len(), end.done.len() + end.left.len());
    let installs = |c: &Change| matches!(c.how, How::Install { .. } | How::Replace { .. });
    match (end.stopped, number) {
        (true, 0) => "Stopped. Nothing was changed.".to_owned(),
        (true, 1) => format!(
            "Stopped after 1 of {}. It is installed.",
            count(of, "package")
        ),
        (true, _) => format!(
            "Stopped after {number} of {}. Those {number} are installed.",
            count(of, "package")
        ),
        (false, 0) => "Not done. Nothing was changed.".to_owned(),
        (false, _) if number < of => {
            format!("Done in part: {number} of {}.", count(of, "package"))
        }
        (false, 1..=2) => {
            let done: Vec<String> = end.done.iter().map(done).collect();
            format!("Done: {}.", done.join(", "))
        }
        (false, _) if end.done.iter().all(installs) => {
            format!("Done: {} installed.", things(number, &end.done))
        }
        (false, _) => format!("Done: {}.", count(number, "change")),
    }
}

/// What was done and what was not, and what there is to know; `true` when the sentence of
/// [`ended`] does not say it all. What was warned of meanwhile comes after why it failed.
pub fn report(end: &End, warnings: &[String]) -> (Vec<Said>, bool) {
    let mut said = Vec::new();
    for trouble in &end.troubles {
        said.push(Said::Warning(trouble.text.clone()));
        if !trouble.commands.is_empty() {
            said.push(plain("In a terminal:"));
            said.extend(trouble.commands.iter().cloned().map(Said::Command));
        }
    }
    said.extend(warnings.iter().cloned().map(Said::Warning));
    said.extend(end.notes.iter().cloned().map(plain));
    // Stopped before anything was done, there is only that to say.
    let nothing = end.stopped && end.done.is_empty();
    let more = said.len() > warnings.len() || (!end.left.is_empty() && !nothing);
    if !end.left.is_empty() && !end.done.is_empty() || end.done.len() > 2 {
        said.push(plain(""));
    }
    said.extend(end.done.iter().map(|c| plain(format!("✓ {}", done(c)))));
    if !end.left.is_empty() {
        said.push(Said::Strong(match end.done.is_empty() {
            true => "Not done:".to_owned(),
            false => "Not done, as it was before:".to_owned(),
        }));
        said.extend(end.left.iter().map(|c| plain(change(c))));
    }
    (said, more)
}

/// The question about a Homebrew that is there already.
pub fn homebrew(prefix: &str) -> (String, Vec<Said>, Vec<String>) {
    (
        "You already have Homebrew.".to_owned(),
        vec![
            plain(format!("It is in {prefix}.")),
            plain(
                "FERRO can keep up to date what it installed. Nothing is moved, removed or \
                 installed again. Homebrew stays, and works as before.",
            ),
        ],
        vec!["Not now".to_owned(), "Let FERRO take care of it".to_owned()],
    )
}
