//! What a screen asks of a session of FERRO ([`Ask`]), and what it is told ([`Tell`]).
//!
//! They are facts, not sentences: each screen has its own words. Only what the engine says
//! of a package in particular (a warning, why something was refused) comes as a text. The
//! engine is not here, and must not be: a screen can be a program that does not contain it.
//!
//! `ferro session` sends them as JSON, one a line. Whoever has another version of them
//! ignores the fields it does not know, and passes over the messages it does not know.

use serde::{Deserialize, Serialize};

/// Raised by a change that the version before does not understand: a message or a field that
/// goes, takes another name or another form, a new field that has to be there, another value
/// where there is a choice of them ([`Reason`], [`What`]…). A new message, or a new field that
/// can be missing, is none.
pub const PROTOCOL: u32 = 1;

/// Where a package comes from.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Debug, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Source {
    /// A registry of FERRO.
    Ferro,
    Homebrew,
}

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Debug, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    Package,
    /// An application, a font…: a "cask" of Homebrew.
    Application,
}

/// Which package: the same name can be FERRO's, Homebrew's, and that of an application.
#[derive(Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Debug, Serialize, Deserialize)]
pub struct Id {
    pub name: String,
    pub source: Source,
    pub kind: Kind,
}

/// What a screen asks.
#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Ask {
    /// Who answers: [`Tell::Hello`].
    Hello,
    /// What is installed, and what has a newer version: [`Tell::Lists`].
    Lists,
    /// The packages `text` finds: [`Tell::Found`], with the same number.
    Search { number: u64, text: String },
    /// What just could not be reached is tried again by what is asked next. Otherwise it is
    /// left alone for some minutes.
    Retry,
    /// What this would do: [`Tell::Plan`], [`Tell::Homebrew`] or [`Tell::Trouble`].
    /// Nothing changes.
    Plan(Want),
    /// Does the plan that was shown: [`Tell::End`]. If it would not be the same any more,
    /// nothing is done, and the new one is told.
    Go { plan: u64 },
    /// Whatever is being planned or done stops at the next moment where nothing is left half
    /// done.
    Stop,
    /// FERRO takes care of the packages of the Homebrew that is there: [`Tell::Followed`].
    Follow,
}

/// A change someone wants.
#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Want {
    Install(Id),
    Upgrade(Id),
    /// Everything that has a newer version and is not pinned.
    UpgradeAll,
    Remove(Id),
    /// The service of a package.
    Start(Id),
    Stop(Id),
}

/// What a session tells.
#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Tell {
    Hello(Hello),
    /// Of a line that is no message, why. Nothing was done of it.
    NotUnderstood(String),
    Lists(Lists),
    Found(Found),
    /// Homebrew is there and FERRO does not follow it: installing or updating one of its
    /// packages would make it follow them all. Nothing is planned before [`Ask::Follow`].
    Homebrew {
        prefix: String,
    },
    Followed,
    /// What would be done, waiting for [`Ask::Go`] with this number.
    Plan {
        number: u64,
        card: Card,
    },
    /// What was asked cannot be planned.
    Trouble(Trouble),
    /// Another FERRO, or Homebrew, is changing this installation: what was agreed to starts
    /// when it is done.
    Waiting,
    /// This many packages are about to be downloaded, several at a time.
    Together(usize),
    Step {
        package: String,
        step: Step,
    },
    /// Of the package that is being downloaded.
    Bytes {
        package: String,
        received: u64,
        total: Option<u64>,
    },
    /// A download failed, and is tried again: true for now only. If it fails for good, what
    /// needed it says so.
    Again(String),
    End(End),
    /// Something to know, about nothing in particular that was asked.
    Warning(String),
}

/// Who answers.
#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize)]
pub struct Hello {
    /// [`PROTOCOL`], of the one that answers.
    pub protocol: u32,
    pub version: String,
    /// The directory of the installation.
    pub home: String,
    /// Those of the user (`fr-FR`), best first; none is known when this is empty.
    pub languages: Vec<String>,
}

/// What is installed.
#[derive(Clone, PartialEq, Eq, Debug, Default, Serialize, Deserialize)]
pub struct Lists {
    pub installed: Vec<Row>,
    pub services: Vec<Service>,
    pub homebrew: Homebrew,
    /// Whether these are the newer versions of now. Otherwise the catalog of Homebrew is being
    /// downloaded, and the lists are told again once it is there.
    pub complete: bool,
    /// Why the newer versions of Homebrew's packages are not known.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unknown: Option<String>,
}

#[derive(Clone, PartialEq, Eq, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Homebrew {
    /// None is there, or its packages are turned off.
    #[default]
    None,
    /// There is one, and FERRO leaves its packages alone.
    There { prefix: String },
    /// Its packages are in the lists.
    Followed { prefix: String },
}

/// A package of a list.
#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize)]
pub struct Row {
    pub id: Id,
    /// The registry, when it is not FERRO's official one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub registry: Option<String>,
    /// The version that is installed, or offered.
    pub version: String,
    pub installed: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub newer: Option<String>,
    /// What there is to know before anything else.
    #[serde(default)]
    pub notes: Vec<Note>,
    pub about: String,
    /// How many installed packages need it.
    #[serde(default)]
    pub needed_by: usize,
}

#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize)]
pub struct Note {
    pub what: What,
    pub text: String,
}

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum What {
    /// Its registry withdrew this version.
    Withdrawn,
    /// Kept at its version by the user.
    Pinned,
    /// Homebrew deprecated or disabled it.
    Leaving,
    /// Something of this machine keeps its newer version away.
    Held,
    /// Nobody tells FERRO of its newer versions.
    Unfollowed,
    /// The tap it comes from has a newer version, which FERRO did not install before 0.103.
    InItsTap,
    /// Its newer version is not installed from here: see [`Reason`].
    Elsewhere,
}

/// The service of an installed package.
#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize)]
pub struct Service {
    pub id: Id,
    pub version: String,
    pub running: bool,
    pub state: String,
}

#[derive(Clone, PartialEq, Eq, Debug, Default, Serialize, Deserialize)]
pub struct Found {
    pub number: u64,
    pub rows: Vec<Row>,
    /// There are others: a longer text finds them.
    pub more: bool,
    /// The catalog of Homebrew is being downloaded: the same search is told again, with the
    /// same number, once it is there.
    #[serde(default)]
    pub partial: bool,
    /// Why what was looked for may not be there.
    pub notes: Vec<String>,
}

/// What would be done.
#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize)]
pub struct Card {
    pub want: Want,
    /// In the order they are made. None: there is nothing to do.
    pub changes: Vec<Change>,
    /// The directory of Homebrew's packages, when some of them change.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub prefix: Option<String>,
    pub warnings: Vec<String>,
    /// What cannot be done from here, and is left out.
    pub elsewhere: Vec<Trouble>,
    /// The same, for a terminal.
    pub command: String,
    /// Another plan was agreed to: things changed meanwhile, and this is the new one.
    pub changed: bool,
}

#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize)]
pub struct Change {
    pub id: Id,
    pub how: How,
    /// Asked for by name, and not because something needs it.
    pub asked: bool,
}

#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum How {
    Install {
        version: String,
    },
    Replace {
        from: String,
        to: String,
    },
    Remove {
        version: String,
    },
    /// It is there because another one needs it, and will count as asked for.
    Keep,
    Start,
    Stop,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Step {
    Download,
    Verify,
    /// Downloaded and verified, ahead of its turn.
    Ready,
    Install,
    Remove,
}

/// Why something is not done, or was not.
#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize)]
pub struct Trouble {
    pub reason: Reason,
    /// What it is about, when it is one package.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    /// As the engine says it.
    pub text: String,
    /// What to type in a terminal.
    pub commands: Vec<String>,
}

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Reason {
    /// Only the administrator can do it.
    Administrator,
    /// A program of its maker does it, and FERRO does not see what that changes.
    Maker,
    /// It is built from source: what the build runs is to be read first.
    Build,
    /// It was refused, or it failed.
    Failed,
}

/// How what was agreed to ended.
#[derive(Clone, PartialEq, Eq, Debug, Default, Serialize, Deserialize)]
pub struct End {
    /// What is in place now, whatever went wrong after.
    pub done: Vec<Change>,
    /// What was agreed to and is not.
    pub left: Vec<Change>,
    /// It stopped because it was asked to.
    pub stopped: bool,
    pub notes: Vec<String>,
    pub troubles: Vec<Trouble>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_message_is_one_line_and_what_is_unknown_in_it_is_ignored() {
        let id = Id {
            name: "jq".to_owned(),
            source: Source::Homebrew,
            kind: Kind::Package,
        };
        let told = Tell::Plan {
            number: 3,
            card: Card {
                want: Want::Install(id.clone()),
                changes: vec![Change {
                    id,
                    how: How::Install {
                        version: "1.8".to_owned(),
                    },
                    asked: true,
                }],
                prefix: Some("/opt/homebrew".to_owned()),
                warnings: vec!["two\nlines".to_owned()],
                elsewhere: Vec::new(),
                command: "ferro install jq".to_owned(),
                changed: false,
            },
        };
        let line = serde_json::to_string(&told).unwrap();
        assert!(!line.contains('\n'), "{line}");
        assert_eq!(serde_json::from_str::<Tell>(&line).unwrap(), told);
        // Of a newer FERRO.
        let ask = r#"{"search": {"number": 1, "text": "jq", "new": true}}"#;
        assert_eq!(
            serde_json::from_str::<Ask>(ask).unwrap(),
            Ask::Search {
                number: 1,
                text: "jq".to_owned()
            }
        );
    }
}
