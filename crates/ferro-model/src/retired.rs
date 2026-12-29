use std::fmt;

use serde::Serialize;

#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum RetiredState {
    /// It still installs, but will not for long.
    Deprecated,
    /// It no longer installs.
    Disabled,
    /// Where it came from does not have it any more.
    Gone,
    /// Its registry withdrew it, and says why.
    Withdrawn,
    /// Those who made it closed its project to any change.
    Archived,
    /// Its project is not found any more.
    Missing,
}

/// What is wrong with a replacement: it is not there, or is on its way out too.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum ReplacementState {
    Deprecated,
    Disabled,
    Missing,
}

/// Why a package is on its way out, as published: FERRO guesses nothing.
#[derive(Clone, PartialEq, Eq, Debug, Serialize)]
pub struct Retirement {
    pub state: RetiredState,
    /// Since when (`2026-12-23`), if it is said.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub since: Option<String>,
    /// The day it will no longer install, when it is only deprecated.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub disabled_on: Option<String>,
    /// What follows "it".
    pub because: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub replacement: Option<String>,
    /// Only when the replacement is no good one.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub replacement_state: Option<ReplacementState>,
}

impl Retirement {
    /// The sentence without the state, from "it" on: for what says it in its own words.
    pub fn tail(&self) -> String {
        let mut tail = format!("it {}", self.because);
        if let Some(day) = &self.disabled_on {
            tail.push_str(&format!("; it will no longer install from {day}"));
        }
        if let Some(other) = &self.replacement {
            tail.push_str(&format!("; {other} replaces it"));
            tail.push_str(match self.replacement_state {
                Some(ReplacementState::Deprecated) => ", but is deprecated too",
                Some(ReplacementState::Disabled) => ", but is disabled",
                Some(ReplacementState::Missing) => ", but is not in Homebrew's catalog",
                None => "",
            });
        }
        tail
    }

    /// Whether nothing newer comes any more from where it came from.
    pub fn is_over(&self) -> bool {
        self.state != RetiredState::Deprecated
    }
}

impl fmt::Display for Retirement {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self.state {
            RetiredState::Deprecated => "deprecated",
            RetiredState::Disabled => "disabled",
            RetiredState::Gone => "no longer published",
            RetiredState::Withdrawn => "withdrawn",
            RetiredState::Archived => "archived",
            RetiredState::Missing => "without its project",
        })?;
        if let Some(since) = &self.since {
            write!(f, " since {since}")?;
        }
        write!(f, ": {}", self.tail())
    }
}
