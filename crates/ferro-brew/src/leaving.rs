//! What is on its way out of Homebrew: deprecated, or disabled, according to its catalog.
//! What is to replace it is looked at too: it may be on its way out itself. All this is only
//! told: when what replaces it cannot be read, its name is told alone.

use ferro_model::{ReplacementState, RetiredState, Retirement};

use crate::api::{BrewFormula, Retired};
use crate::{BrewError, CaskEntry, CaskLookup, Index, Lookup};

/// What Homebrew says of a package on its way out, on `today` (`2026-12-23`).
pub fn formula(index: &Index, formula: &BrewFormula, today: &str) -> Option<Retirement> {
    let (deprecated, disabled) = (formula.deprecated.clone(), formula.disabled.clone());
    looked_at(index, leaving(deprecated, disabled, today), false, today)
}

/// The same for an application.
pub fn cask(index: &Index, cask: &CaskEntry, today: &str) -> Option<Retirement> {
    let (deprecated, disabled) = (cask.deprecated.clone(), cask.disabled.clone());
    looked_at(index, leaving(deprecated, disabled, today), true, today)
}

/// The dates and the reasons alone, on `today`.
pub fn leaving(
    deprecated: Option<Retired>,
    disabled: Option<Retired>,
    today: &str,
) -> Option<Retirement> {
    let began = |retired: &Retired| retired.date.as_str() <= today;
    let day = |date: &String| Some(date.clone()).filter(|d| !d.is_empty());
    // Homebrew often names the replacement in only one of the two.
    let named = |retired: &Option<Retired>| retired.as_ref()?.replacement.clone();
    let (first, last) = (named(&deprecated), named(&disabled));
    let (state, since, because, disabled_on, replacement) = match (deprecated, disabled) {
        (_, Some(why)) if began(&why) => (
            RetiredState::Disabled,
            day(&why.date),
            why.because,
            None,
            last.or(first),
        ),
        (Some(why), disabled) => {
            if !began(&why) {
                return None;
            }
            (
                RetiredState::Deprecated,
                day(&why.date),
                why.because,
                disabled.and_then(|d| day(&d.date)),
                first.or(last),
            )
        }
        (None, Some(why)) => (
            RetiredState::Deprecated,
            None,
            why.because,
            day(&why.date),
            last,
        ),
        (None, None) => return None,
    };
    Some(Retirement {
        state,
        since,
        disabled_on,
        because,
        replacement,
        replacement_state: None,
    })
}

/// Why what Homebrew disabled does not install.
pub(crate) fn refused(disabled: &Retired) -> String {
    let instead = disabled.replacement.as_ref();
    let instead = instead.map(|r| format!("; use {r} instead"));
    format!(
        "Homebrew disabled it on {} because it {}{}",
        disabled.date,
        disabled.because,
        instead.unwrap_or_default()
    )
}

/// Names the replacement as the commands take it, and says what is wrong with it. `cask`:
/// it is that of an application.
fn looked_at(
    index: &Index,
    retirement: Option<Retirement>,
    cask: bool,
    today: &str,
) -> Option<Retirement> {
    let mut retirement = retirement?;
    if let Some(name) = &retirement.replacement {
        let (name, state) = replacement(index, name, cask, today);
        retirement.replacement = Some(name);
        retirement.replacement_state = state;
    }
    Some(retirement)
}

/// What the commands call `name`, which replaces a package, or an application (`cask`),
/// and what is wrong with it, if anything. `homebrew/cask/<name>` and
/// `homebrew/core/<name>` can only be one of the two.
pub fn replacement(
    index: &Index,
    name: &str,
    cask: bool,
    today: &str,
) -> (String, Option<ReplacementState>) {
    looked_for(index, name, cask, today).unwrap_or_else(|_| (name.to_owned(), None))
}

fn looked_for(
    index: &Index,
    name: &str,
    cask: bool,
    today: &str,
) -> Result<(String, Option<ReplacementState>), BrewError> {
    let called = |name: &str, application: bool| match (application, cask) {
        (true, false) => format!("homebrew/cask/{name}"),
        (false, true) => format!("homebrew/{name}"),
        _ => name.to_owned(),
    };
    let only = [("homebrew/cask/", true), ("homebrew/core/", false)];
    let mut only = only.into_iter();
    let only = only.find_map(|(from, kind)| Some((name.strip_prefix(from)?, kind)));
    let (name, kinds) = match only {
        Some((name, kind)) => (name, vec![kind]),
        None => (name, vec![cask, !cask]),
    };
    // Exactly this name first, of either kind: that of a package can also be the former
    // name of an application (`aws-vault`, which `aws-vault-binary` had).
    for exactly in [true, false] {
        for &application in &kinds {
            let found = match application {
                true => cask_state(index, name, exactly, today)?,
                false => formula_state(index, name, exactly, today)?,
            };
            if let Some(state) = found {
                return Ok((called(name, application), state));
            }
        }
    }
    // One FERRO could not read is there, and nothing more is known of it.
    for &application in &kinds {
        if index.unread(name, application)? {
            return Ok((called(name, application), None));
        }
    }
    let name = match kinds.as_slice() {
        [kind] => called(name, *kind),
        _ => name.to_owned(),
    };
    Ok((name, Some(ReplacementState::Missing)))
}

fn state(deprecated: bool, disabled: bool) -> Option<ReplacementState> {
    match (deprecated, disabled) {
        (_, true) => Some(ReplacementState::Disabled),
        (true, _) => Some(ReplacementState::Deprecated),
        _ => None,
    }
}

/// What is wrong with the package `name`; `None` when there is none. `exactly`: not by
/// another name of it.
fn formula_state(
    index: &Index,
    name: &str,
    exactly: bool,
    today: &str,
) -> Result<Option<Option<ReplacementState>>, BrewError> {
    let found = match exactly {
        true => index.get(name)?,
        false => match index.resolve(name)? {
            Lookup::Formula(found) | Lookup::Renamed { formula: found, .. } => Some(*found),
            Lookup::Cask(_) | Lookup::Unknown => None,
        },
    };
    Ok(found.map(|f| state(f.is_deprecated(today), f.is_disabled(today))))
}

/// The same for the application `name`.
fn cask_state(
    index: &Index,
    name: &str,
    exactly: bool,
    today: &str,
) -> Result<Option<Option<ReplacementState>>, BrewError> {
    let found = match exactly {
        true => index.cask(name)?,
        false => match index.resolve_cask(name)? {
            CaskLookup::Cask(found) | CaskLookup::Renamed { cask: found, .. } => Some(*found),
            CaskLookup::Formula(_) | CaskLookup::Unknown => None,
        },
    };
    Ok(found.map(|c| state(c.is_deprecated(today), c.is_disabled(today))))
}

#[cfg(test)]
mod tests {
    use ferro_model::{Arch, Os, Platform};
    use ferro_testkit::TempDir;

    use super::*;
    use crate::{Catalog, Tag};

    const TODAY: &str = "2026-12-24";

    fn why(date: &str, because: &str, other: Option<&str>) -> Option<Retired> {
        Some(Retired {
            date: date.into(),
            because: because.into(),
            replacement: other.map(Into::into),
        })
    }

    fn package(name: &str) -> BrewFormula {
        BrewFormula {
            name: name.into(),
            version: "1".into(),
            ..BrewFormula::default()
        }
    }

    fn application(token: &str) -> CaskEntry {
        CaskEntry {
            token: token.into(),
            version: "1".into(),
            ..CaskEntry::default()
        }
    }

    /// `good`, `aging` (deprecated) and `over` (disabled), as packages and, with `-app`, as
    /// applications; `vault` is a package, and the former name of the application `vault-app`.
    /// `moved` is a disabled package and a good application, `back` the opposite.
    fn index() -> (TempDir, Index) {
        let past = || why("2026-01-01", "is discontinued", None);
        let pairs = |all: &[(&str, &str)]| {
            let all = all.iter();
            all.map(|(a, b)| ((*a).to_owned(), (*b).to_owned()))
                .collect()
        };
        let mut formulas = ["good", "aging", "over", "vault", "moved", "back"].map(package);
        formulas[1].deprecated = past();
        formulas[2].disabled = past();
        formulas[4].disabled = past();
        let mut casks = [
            "good-app",
            "aging-app",
            "over-app",
            "vault-app",
            "moved",
            "back",
        ]
        .map(application);
        casks[1].deprecated = past();
        casks[2].disabled = past();
        casks[3].deprecated = past();
        casks[5].disabled = past();
        let catalog = Catalog {
            formulas: formulas.to_vec(),
            casks: casks.to_vec(),
            aliases: pairs(&[("fine", "good"), ("past", "over"), ("odd", "strange")]),
            unread: ["strange".to_owned()].into(),
            unread_casks: ["strange-app".to_owned()].into(),
            renames: pairs(&[("former", "aging")]),
            cask_renames: pairs(&[("vault", "vault-app"), ("former-app", "over-app")]),
            ..Catalog::default()
        };
        let tag = Tag::of(Platform::new(Os::Linux, Arch::X86_64), None).unwrap();
        let dir = TempDir::new("brew-leaving");
        let path = dir.path().join("index.db");
        Index::write(&path, &catalog, &tag).unwrap();
        let index = Index::open(&path, &tag).unwrap().unwrap();
        (dir, index)
    }

    #[test]
    fn a_day_changes_what_is_said_and_not_the_one_before() {
        let said = |deprecated: Option<&str>, disabled: Option<&str>| {
            let why = |date: Option<&str>| date.and_then(|d| why(d, "is discontinued", None));
            let retired = leaving(why(deprecated), why(disabled), TODAY);
            retired.map(|retired| retired.to_string())
        };
        let told = |state: &str| Some(format!("{state}: it is discontinued"));
        let last = |state: &str, day: &str| {
            Some(format!(
                "{state}: it is discontinued; it will no longer install from {day}"
            ))
        };
        assert_eq!(said(None, None), None);
        // A deprecation to come, whatever follows it.
        assert_eq!(said(Some("2026-12-25"), None), None);
        assert_eq!(said(Some("2026-12-25"), Some("2027-12-25")), None);
        let since = |day: &str| told(&format!("deprecated since {day}"));
        assert_eq!(said(Some("2026-12-24"), None), since("2026-12-24"));
        assert_eq!(said(Some("2026-12-23"), None), since("2026-12-23"));
        assert_eq!(
            said(Some("2026-01-01"), Some("2026-12-25")),
            last("deprecated since 2026-01-01", "2026-12-25")
        );
        for day in ["2026-12-24", "2026-12-23"] {
            let disabled = told(&format!("disabled since {day}"));
            assert_eq!(said(Some("2026-01-01"), Some(day)), disabled);
            assert_eq!(said(None, Some(day)), disabled);
        }
        // Only the day it will no longer install is published.
        assert_eq!(
            said(None, Some("2030-06-22")),
            last("deprecated", "2030-06-22")
        );
        assert_eq!(said(Some(""), None), told("deprecated"));
        assert_eq!(said(None, Some("")), told("disabled"));
    }

    #[test]
    fn a_replacement_is_that_of_the_deprecation_or_of_the_disabling() {
        let named = |first: Option<&str>, last: Option<&str>, day: &str| {
            let deprecated = why("2026-01-01", "is discontinued", first);
            let disabled = why(day, "is discontinued", last);
            leaving(deprecated, disabled, TODAY).unwrap().replacement
        };
        for day in ["2027-01-01", "2026-06-01"] {
            assert_eq!(named(None, Some("b"), day).as_deref(), Some("b"));
            assert_eq!(named(Some("a"), None, day).as_deref(), Some("a"));
            assert_eq!(named(None, None, day), None);
        }
        let both = |day: &str| named(Some("a"), Some("b"), day);
        assert_eq!(both("2027-01-01").as_deref(), Some("a"));
        // As the refusal to install it says.
        assert_eq!(both("2026-06-01").as_deref(), Some("b"));
    }

    #[test]
    fn a_replacement_is_looked_at_before_it_is_named() {
        let (dir, index) = index();
        let of_package = |other: &str| {
            let retired = BrewFormula {
                deprecated: why("2026-01-01", "is not maintained", Some(other)),
                ..package("old")
            };
            let retired = formula(&index, &retired, TODAY).unwrap();
            let start = "deprecated since 2026-01-01: it is not maintained; ";
            let said = retired.to_string();
            assert_eq!(
                format!("deprecated since 2026-01-01: {}", retired.tail()),
                said
            );
            said.strip_prefix(start).unwrap().to_owned()
        };
        for (other, said) in [
            ("good", "good replaces it"),
            ("fine", "fine replaces it"),
            ("aging", "aging replaces it, but is deprecated too"),
            ("former", "former replaces it, but is deprecated too"),
            ("over", "over replaces it, but is disabled"),
            ("lost", "lost replaces it, but is not in Homebrew's catalog"),
            // FERRO could not read them: they are there, and that is all it knows.
            ("strange", "strange replaces it"),
            ("odd", "odd replaces it"),
            ("strange-app", "homebrew/cask/strange-app replaces it"),
            ("good-app", "homebrew/cask/good-app replaces it"),
            (
                "aging-app",
                "homebrew/cask/aging-app replaces it, but is deprecated too",
            ),
            (
                "former-app",
                "homebrew/cask/former-app replaces it, but is disabled",
            ),
            ("homebrew/core/good", "good replaces it"),
            (
                "homebrew/cask/good-app",
                "homebrew/cask/good-app replaces it",
            ),
            (
                "homebrew/cask/good",
                "homebrew/cask/good replaces it, but is not in Homebrew's catalog",
            ),
        ] {
            assert_eq!(of_package(other), said);
        }
        let of_application = |other: &str| {
            let retired = CaskEntry {
                disabled: why("2026-01-01", "is discontinued", Some(other)),
                ..application("vault-app")
            };
            let retired = cask(&index, &retired, TODAY).unwrap();
            retired.tail()
        };
        for (other, said) in [
            ("good-app", "good-app replaces it"),
            ("over-app", "over-app replaces it, but is disabled"),
            // Not itself, by its former name.
            ("vault", "homebrew/vault replaces it"),
            ("aging", "homebrew/aging replaces it, but is deprecated too"),
            ("lost", "lost replaces it, but is not in Homebrew's catalog"),
        ] {
            let said = format!("it is discontinued; {said}");
            assert_eq!(of_application(other), said);
        }

        // The index is damaged where what replaces it is: its name is told alone.
        let db = rusqlite::Connection::open(dir.path().join("index.db")).unwrap();
        db.execute_batch(
            "UPDATE formula SET data = '{' WHERE name = 'aging';
             UPDATE cask SET data = '{' WHERE token = 'over-app';",
        )
        .unwrap();
        assert_eq!(of_package("aging"), "aging replaces it");
        assert_eq!(
            of_application("over-app"),
            "it is discontinued; over-app replaces it"
        );
    }

    #[test]
    fn what_could_not_be_read_is_known_to_be_there() {
        let (_dir, index) = index();
        let unread = |name: &str, cask: bool| index.unread(name, cask).unwrap();
        assert!(unread("strange", false) && unread("odd", false));
        assert!(unread("strange-app", true));
        assert!(!unread("strange", true) && !unread("strange-app", false));
        for name in ["good", "fine", "lost", ""] {
            assert!(!unread(name, false) && !unread(name, true), "{name}");
        }
        // It cannot be used for all that.
        for name in ["strange", "odd"] {
            assert_eq!(index.resolve(name).unwrap(), Lookup::Unknown);
        }
        let application = index.resolve_cask("strange-app").unwrap();
        assert_eq!(application, CaskLookup::Unknown);
        assert!(index.search("strange", TODAY, 9).unwrap().is_empty());
    }

    #[test]
    fn a_search_marks_what_will_not_install_for_long() {
        let (_dir, index) = index();
        let marks = |hits: Vec<crate::Hit>| -> Vec<(String, bool)> {
            hits.into_iter()
                .map(|h| (h.name, h.retired.is_some()))
                .collect()
        };
        // Those disabled are not found.
        let casks = marks(index.search_casks("-app", TODAY, 9).unwrap());
        let found = |name: &str, marked: bool| (name.to_owned(), marked);
        assert_eq!(
            casks,
            [
                found("good-app", false),
                found("aging-app", true),
                found("vault-app", true)
            ]
        );
        // The day before, it was not deprecated yet.
        let before = marks(index.search_casks("aging", "2025-12-31", 9).unwrap());
        assert_eq!(before, [found("aging-app", false)]);

        let refused = |name: &str, kinds| index.refused(name, kinds, TODAY).unwrap();
        let both = (true, true);
        let said = "Homebrew disabled it on 2026-01-01 because it is discontinued";
        assert_eq!(refused("over", both).as_deref(), Some(said));
        assert_eq!(refused(" Over ", both).as_deref(), Some(said));
        assert_eq!(refused("over-app", both).as_deref(), Some(said));
        assert_eq!(refused("moved", (true, false)).as_deref(), Some(said));
        assert_eq!(refused("back", (false, true)).as_deref(), Some(said));
        assert_eq!(refused("over", (false, true)), None);
        assert_eq!(refused("over-app", (true, false)), None);
        // Another name of it, a part of it, or one that is offered.
        for name in [
            "past",
            "former-app",
            "ove",
            "good",
            "aging",
            "vault",
            "lost",
            "",
            "moved",
            "back",
        ] {
            assert_eq!(refused(name, both), None, "{name}");
        }
        assert_eq!(index.refused("over", both, "2025-12-31").unwrap(), None);
    }
}
