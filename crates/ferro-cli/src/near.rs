//! After « there is no such package »: what the person may have meant.

use ferro_core::{Error, Ferro};

use crate::output::Output;

/// Tells it once `error` is.
pub fn advise(ferro: &Ferro, error: &Error, out: &Output) {
    let Some((name, near)) = ferro.brew_unknown(error) else {
        return;
    };
    if !near.versions.is_empty() {
        out.advise(&format!("Homebrew has {}.", listed(&near.versions, "and")));
    } else if !near.providers.is_empty() {
        let of = listed(&near.providers, "and");
        out.advise(&format!("`{name}` is a command of {of}, in Homebrew."));
    } else if !near.close.is_empty() {
        out.advise(&format!("Did you mean {}?", listed(&near.close, "or")));
    } else if near.holding > 0 {
        out.advise(&format!(
            "`ferro brew search {name}` shows those that have it in their name: {}.",
            near.holding
        ));
    }
}

/// `a, b or c`.
fn listed(names: &[String], word: &str) -> String {
    match names {
        [first @ .., last] if !first.is_empty() => {
            format!("{} {word} {last}", first.join(", "))
        }
        _ => names.concat(),
    }
}
