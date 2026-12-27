//! What installing or removing a cask runs that the user has to accept first: the programs
//! of its vendor, and what only an administrator can do.

use super::{CaskEntry, formula_instead};
use crate::BrewError;
use crate::caskroom::{self, Context, Order, plain};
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
}

impl Consent {
    /// All that is run, in order.
    pub fn runs(&self) -> Vec<String> {
        [&self.removal[..], &self.commands[..]].concat()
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
        removal: seen.commands(),
        commands: Vec::new(),
    };
    (!consent.removal.is_empty()).then_some(consent)
}
