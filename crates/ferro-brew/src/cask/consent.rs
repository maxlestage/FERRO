//! What installing or removing a cask runs that the user has to accept first: the programs
//! of its vendor, and what only an administrator can do.

use super::{CaskEntry, formula_instead};
use crate::BrewError;
use crate::caskroom::{self, Context, Given, Order, plain};
use crate::survey::Cask;

/// What the user is asked to accept, all at once.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Consent {
    /// Which application, from where, and what is special about it.
    reason: String,
    /// What takes away the version that is there, as the user would type it: it is run
    /// before the rest.
    pub removal: Vec<String>,
    /// What puts the new one in place.
    pub commands: Vec<String>,
    /// Programs that FERRO does not see through are among them, and what they do is not
    /// undone. Else FERRO only does, as the administrator, what it does everywhere.
    pub vendor: bool,
    /// Nothing is done without them. Otherwise, when nobody can be asked, they are left for
    /// the user to type.
    pub needed: bool,
    /// What some of the commands are given.
    given: Vec<Given>,
}

impl Consent {
    /// All that is run, in order.
    pub fn runs(&self) -> Vec<String> {
        [&self.removal[..], &self.commands[..]].concat()
    }

    /// The first command that is not in what was `accepted` of the application. A list of
    /// paths can have become shorter, and nothing else can change.
    pub fn beyond<'a>(&self, accepted: impl Iterator<Item = &'a Consent>) -> Option<String> {
        let accepted: Vec<&Consent> = accepted.collect();
        let known = |run: &String| {
            let mut given = self.given.iter().filter(|given| given.shown == *run);
            let covered = |given: &Given| {
                let mut before = accepted.iter().flat_map(|consent| &consent.given);
                before.any(|before| before.covers(given))
            };
            match given.next() {
                Some(first) => covered(first) && given.all(covered),
                None => accepted.iter().any(|consent| consent.runs().contains(run)),
            }
        };
        self.runs().into_iter().find(|run| !known(run))
    }

    /// What is said when nobody accepted.
    pub fn refusal(self) -> BrewError {
        BrewError::NeedsConsent {
            commands: self.runs(),
            reason: self.reason,
        }
    }
}

/// What `order`, that installs `cask`, runs that the user has to accept, what takes away the
/// version that is there included; `None` when there is nothing.
pub fn consent(cask: &CaskEntry, context: &Context<'_>, order: &Order<'_>) -> Option<Consent> {
    let (before, new) = caskroom::foresee(context, order);
    let what = if new.package {
        "is an installer package of macOS, which runs with an administrator's rights"
    } else if new.installer {
        "is installed by a program of its vendor"
    } else if new.programs {
        "runs a program of its vendor when it is installed"
    } else if before.programs {
        "runs a program of its vendor when the version that is there is taken away"
    } else if new.everyone {
        "goes in /Library, which only an administrator can change"
    } else {
        "needs an administrator's rights when it is installed"
    };
    let instead = formula_instead(&cask.token)
        .map(|formula| format!(" (the formula {formula} does without it)"));
    let consent = Consent {
        reason: format!(
            "{} ({}) {what}{}",
            cask.token,
            plain(cask.urls.first().unwrap_or(&cask.homepage)),
            instead.unwrap_or_default()
        ),
        vendor: before.programs || new.package || new.installer || new.programs,
        needed: before.needed || new.needed,
        given: [&before.given[..], &new.given[..]].concat(),
        removal: before.commands(),
        commands: new.commands(),
    };
    (!consent.runs().is_empty()).then_some(consent)
}

/// What removing an installed cask runs.
pub fn removal(context: &Context<'_>, cask: &Cask) -> Option<Consent> {
    let seen = caskroom::foresee_removal(context, cask);
    let what = match seen.programs {
        true => "runs a program of its vendor when it is removed",
        false => "needs an administrator's rights when it is removed",
    };
    let consent = Consent {
        reason: format!("{} {what}", cask.token),
        vendor: seen.programs,
        needed: seen.needed,
        given: seen.given.clone(),
        removal: seen.commands(),
        commands: Vec::new(),
    };
    (!consent.removal.is_empty()).then_some(consent)
}
