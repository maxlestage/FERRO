//! What the rules on versions mean, the same for the packages of FERRO's registries and for
//! those of Homebrew. Versions are compared in their order alone, pre-releases included:
//! `<3` covers 3.0.0-rc.1, which a requirement of a formula does not.

use std::cmp::Ordering;

use ferro_brew::version;
use ferro_model::{VersionSpec, parse_version};

/// A rule of `versions.deny`: `node@21`, `openssl <3`, `xz >=5.6.0, <5.6.2`, `openssl@3 <3.5`.
#[derive(Clone, PartialEq, Eq, Debug)]
pub(super) struct VersionRule {
    name: String,
    /// All must hold. None: any version.
    bounds: Vec<Bound>,
}

#[derive(Clone, PartialEq, Eq, Debug)]
struct Bound {
    side: Side,
    of: String,
}

#[derive(Clone, PartialEq, Eq, Debug)]
enum Side {
    /// `@3.12`, `=3.12`, `3.12.*`: 3.12 and all of 3.12.x.
    In,
    Before,
    UpTo,
    /// After it, and after all that it covers: `>3.12` begins with 3.13.
    After,
    From,
    /// `^3.12`, `~3.12`: from it on, while these first numbers stay the same.
    Near(String),
}

/// Whether a rule covers a version.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum Covers {
    Yes,
    No,
    /// The package is the one it names, and its version (`latest`) says nothing.
    Unknown,
}

impl VersionRule {
    /// `None` when it means nothing.
    pub(super) fn parse(rule: &str) -> Option<VersionRule> {
        let rule = rule.trim();
        let end =
            |c: char| c.is_whitespace() || matches!(c, ',' | '<' | '>' | '=' | '^' | '~' | '*');
        let (head, tail) = rule.split_at(rule.find(end).unwrap_or(rule.len()));
        // `node@21` is a version of `node`; followed by a requirement, `openssl@3` is the
        // package of Homebrew that has this name.
        let (name, wanted, at) = match head.split_once('@') {
            Some((name, version))
                if version.is_empty()
                    || tail.trim_start().starts_with(',')
                    || (tail.is_empty() || tail.starts_with('*')) =>
            {
                (name, format!("{version}{tail}"), true)
            }
            _ => match tail.trim_start().strip_prefix('@') {
                Some(version) => (head, version.to_owned(), true),
                None => (head, tail.to_owned(), false),
            },
        };
        let wanted = wanted.trim();
        let named =
            ferro_brew::valid_name(name) && !name.contains(|c: char| c.is_ascii_uppercase());
        if !named || (at && wanted.is_empty()) {
            return None;
        }
        let bounds = match wanted {
            "" | "*" | "x" | "X" => Vec::new(),
            wanted => {
                // Without its sign, what follows a comma would be the rest of a version, which
                // Homebrew has, or a second version: a rule that holds for none.
                let signed = |bound: &str| bound.trim().starts_with(['<', '>', '=', '^', '~']);
                if !wanted.split(',').skip(1).all(signed) {
                    return None;
                }
                let bounds = wanted.split(',').map(|bound| Bound::parse(bound, at));
                bounds.collect::<Option<Vec<_>>>()?
            }
        };
        let name = name.to_owned();
        Some(VersionRule { name, bounds })
    }

    pub(super) fn covers(&self, name: &str, version: &str, homebrew: bool) -> Covers {
        if !is_named(&self.name, name) {
            return Covers::No;
        }
        if self.bounds.is_empty() {
            return Covers::Yes;
        }
        if !version.starts_with("HEAD") && !version.contains(|c: char| c.is_ascii_digit()) {
            return Covers::Unknown;
        }
        let version = bare(version);
        match self.bounds.iter().all(|b| b.holds(version, homebrew)) {
            true => Covers::Yes,
            false => Covers::No,
        }
    }
}

/// Whether `package` is the one a rule calls `name`: `node` is also the `node@22` of Homebrew.
pub(super) fn is_named(name: &str, package: &str) -> bool {
    let versioned = package.strip_prefix(name);
    versioned.is_some_and(|rest| rest.is_empty() || rest.starts_with('@'))
}

/// A version without the `v` that many projects write before it.
fn bare(version: &str) -> &str {
    let number = version.strip_prefix(['v', 'V']);
    let number = number.filter(|n| n.starts_with(|c: char| c.is_ascii_digit()));
    number.unwrap_or(version)
}

impl Bound {
    fn parse(text: &str, at: bool) -> Option<Bound> {
        const SIDES: [(&str, Side); 5] = [
            ("<=", Side::UpTo),
            (">=", Side::From),
            ("<", Side::Before),
            (">", Side::After),
            ("=", Side::In),
        ];
        let text = text.trim();
        let side = SIDES
            .into_iter()
            .find_map(|(sign, side)| Some((side, text.strip_prefix(sign)?)));
        let near = text.strip_prefix(['^', '~']);
        let mut of = side
            .as_ref()
            .map(|(_, of)| *of)
            .or(near)
            .unwrap_or(text)
            .trim();
        let mut any = false;
        while let Some(before) = [".*", ".x", ".X"]
            .iter()
            .find_map(|end| of.strip_suffix(end))
        {
            (of, any) = (before, true);
        }
        of = bare(of);
        let known = |c: char| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_' | '+' | ':');
        let digit = |c: char| c.is_ascii_digit();
        if !of.starts_with(|c: char| c.is_ascii_alphanumeric())
            || !of.contains(digit)
            || !of.chars().all(known)
        {
            return None;
        }
        let side = match side {
            Some((side, _)) => side,
            None if near.is_none() && (at || any) => Side::In,
            None => Side::Near(kept(of, text.starts_with('~'))?),
        };
        let of = of.to_owned();
        Some(Bound { side, of })
    }

    fn holds(&self, version: &str, homebrew: bool) -> bool {
        let of = &self.of;
        let order = || order(version, of, homebrew);
        match &self.side {
            Side::In => is_in(version, of, homebrew),
            Side::Before => order().is_lt(),
            Side::UpTo => order().is_le() || is_in(version, of, homebrew),
            Side::After => order().is_gt() && !is_in(version, of, homebrew),
            Side::From => order().is_ge(),
            Side::Near(kept) => order().is_ge() && is_in(version, kept, homebrew),
        }
    }
}

/// The first numbers of `version` that `~` keeps (two), or `^` (up to one that is not zero).
fn kept(version: &str, tilde: bool) -> Option<String> {
    let numbers = version
        .split(|c: char| !c.is_ascii_digit() && c != '.')
        .next()?;
    let numbers: Vec<&str> = numbers.split('.').take_while(|n| !n.is_empty()).collect();
    let count = match tilde {
        true => numbers.len().min(2),
        false => (numbers.iter().position(|n| n.contains(|c| c != '0')))
            .map_or(numbers.len(), |first| first + 1),
    };
    (count > 0).then(|| numbers[..count].join("."))
}

/// Whether it begins with a year and a month: `2026-12-03`, `2026-12`.
fn is_dated(version: &str) -> bool {
    let mut parts = version.split('-');
    let year = parts.next().unwrap_or_default();
    let month = parts.next().unwrap_or_default();
    let digits = |part: &str| part.chars().all(|c| c.is_ascii_digit());
    let is_month = |month: &str| month.len() <= 2 && matches!(month.parse(), Ok(1..=12));
    year.len() == 4 && digits(year) && digits(month) && is_month(month)
}

/// Whether a `-` follows fewer than three numbers: `2026-12-03`, `1.2-3`. The first would be read
/// as a pre-release of 2026.0.0.
fn is_short(version: &str) -> bool {
    let end = version.find(['-', '+']).unwrap_or(version.len());
    let (numbers, rest) = version.split_at(end);
    rest.starts_with('-') && numbers.split('.').count() < 3
}

/// The order of Homebrew is that of its versions, and of those that are not like FERRO's.
fn order(a: &str, b: &str, homebrew: bool) -> Ordering {
    let homebrew = homebrew || is_short(a) || is_short(b);
    match (parse_version(a), parse_version(b)) {
        (Ok(a), Ok(b)) if !homebrew => a.cmp(&b),
        _ => version::compare(a, b),
    }
}

/// Whether `version` is `of`, or one of its versions: 3.12.4 is in `3.12`, and 1.0.0_1, a
/// revision of Homebrew, in `1.0.0`.
fn is_in(version: &str, of: &str, homebrew: bool) -> bool {
    if !homebrew
        && !is_short(version)
        && let Ok(version) = parse_version(version)
    {
        if let Ok(of) = VersionSpec::parse(of) {
            return of.matches(&version);
        }
        // 2.0.0-rc.1 is one of `2.0.0-rc`, which its text says below.
        if let Ok(of) = parse_version(of)
            && (of == version || of.pre.is_empty())
        {
            return of == version;
        }
    }
    let version = match version::split(of) {
        (_, 0) => version::split(version).0,
        _ => version,
    };
    let begins = version.strip_prefix(of).is_some_and(|rest| {
        // Not 3.12 for `3.1`.
        let cut = |of: char, next: char| {
            of.is_ascii_digit() && next.is_ascii_digit()
                || of.is_ascii_alphabetic() && next.is_ascii_alphabetic()
        };
        let next = of.chars().last().zip(rest.chars().next());
        next.is_none_or(|(of, next)| !cut(of, next))
    });
    begins || version::compare(version, of).is_eq()
}

/// Whether a version says that it comes before a release. A `-` does not say it for Homebrew,
/// whose 1.6.0-641 follows 1.6.0; it does for FERRO's packages, but in a date (2026-12-03).
pub(super) fn is_prerelease(version: &str, homebrew: bool) -> bool {
    let digits = |part: &str| part.chars().all(|c| c.is_ascii_digit());
    let date = version.split('-').count() == 3 && version.split('-').all(digits);
    let date = date || is_dated(version);
    if !homebrew && !date && parse_version(version).is_ok_and(|v| !v.pre.is_empty()) {
        return true;
    }
    const WORDS: [&str; 6] = ["alpha", "beta", "rc", "nightly", "canary", "snapshot"];
    let version = version.to_ascii_lowercase();
    let mut words = version.split(|c: char| !c.is_ascii_alphabetic());
    // `pre1`, `preview`; `dev`, `develop`.
    words.any(|word| WORDS.contains(&word) || word.starts_with("pre") || word.starts_with("dev"))
}

#[cfg(test)]
mod tests {
    use ferro_model::Dependency;

    use super::*;

    fn covers(rule: &str, name: &str, version: &str, homebrew: bool) -> Covers {
        let parsed = VersionRule::parse(rule).unwrap_or_else(|| panic!("{rule}"));
        parsed.covers(name, version, homebrew)
    }

    #[test]
    fn a_rule_covers_what_it_says() {
        // For FERRO's packages and Homebrew's alike.
        for (rule, covered, others) in [
            (
                "tool@1.0.0",
                &["1.0.0"][..],
                &["1.0.1", "1.0.10", "0.9"][..],
            ),
            (
                "tool@3.12",
                &["3.12", "3.12.0", "3.12.11"],
                &["3.14.2", "3.1.2", "3.120"],
            ),
            ("tool@21", &["21.7.3", "21"], &["22.0.0", "210", "2.1"]),
            ("tool =3.12", &["3.12.4"], &["3.13"]),
            ("tool 3.12.*", &["3.12.4"], &["3.13"]),
            ("tool <3", &["2.9", "3.0.0-rc.1", "0.1"], &["3.0.0", "3.1"]),
            (
                "tool >=5.6.0, <5.6.2",
                &["5.6.0", "5.6.1"],
                &["5.5.9", "5.6.2", "5.8"],
            ),
            ("tool <=3.12", &["3.12.4", "3.12", "2"], &["3.13"]),
            ("tool >3.12", &["3.13", "4"], &["3.12.4", "3.12", "3.11"]),
            ("tool >2.9", &["3.0.0-rc.1"], &["2.9.4"]),
            ("tool 3.12", &["3.12", "3.14.2"], &["3.11", "4.0"]),
            ("tool ^0.3", &["0.3.9"], &["0.2", "0.4"]),
            ("tool ~1.2.3", &["1.2.9"], &["1.2.2", "1.3"]),
            ("tool", &["0.1", "9", "latest"], &[]),
            ("tool *", &["0.1", "9-beta", "latest"], &[]),
            ("tool@<2", &["1.9"], &["2"]),
            ("tool@21, <21.5", &["21.4.9"], &["21.5", "20"]),
            // As its project writes it.
            ("tool@v1.2", &["1.2.9", "v1.2.9"], &["1.3.0", "v1.3"]),
            ("tool <v2", &["1.9", "v1.9"], &["2.0", "v2.0"]),
            ("tool >=v1.2, <V2", &["1.2"], &["1.1", "2.0"]),
            ("tool@1.2", &["v1.2.9"], &["v1.3"]),
            // A date is no pre-release of its year.
            (
                "tool <2026-12",
                &["2026-11-01", "2025-12-31", "2026-11"],
                &["2026-12-03", "2026-12", "2027-01-01"],
            ),
            (
                "tool <=2026-12",
                &["2026-11-01", "2026-12-03", "2026-12"],
                &["2027-01-01"],
            ),
            (
                "tool@2026-12",
                &["2026-12-03", "2026-12", "2026-12-03-2"],
                &["2026-11-01", "2026-1-2", "2027-12-03"],
            ),
            (
                "tool >2026-12",
                &["2027-01-01"],
                &["2026-11-01", "2026-12-03"],
            ),
            (
                "tool >=2026-12",
                &["2026-12-03", "2026-12", "2027-01-01"],
                &["2026-11-01"],
            ),
            ("tool <=2026-12-03", &["2026-12-03"], &["2026-12-04"]),
            ("tool <2026-12-03", &["2026-12-02"], &["2026-12-03"]),
            ("tool ^2026", &["2026-12-03", "2026-01-01"], &["2027-01-01"]),
            ("tool@2026", &["2026-12-03"], &["2027-01-01"]),
            ("tool <2026", &["2025-12-31"], &["2026-01-01"]),
            ("tool >2025", &["2026-01-01"], &["2025-12-31"]),
            ("tool <3", &["2.9"], &["2026-12-03"]),
            // Nor is what follows a version that is not made of three numbers.
            ("tool >=1.2", &["1.2-3", "1.2"], &["1.1-9", "1.1"]),
            ("tool ^1.2", &["1.2-3", "1.3-1"], &["1.1-9", "2.0-1"]),
            ("tool <1.2", &["1.1-9"], &["1.2-3"]),
            ("tool@1.2", &["1.2-3", "1.2-3.1"], &["1.3-1", "1.20-3"]),
            ("tool >1.2-3", &["1.2-4", "1.3"], &["1.2-3", "1.2"]),
            (
                "tool >=2026",
                &["2026-49", "2026-1203", "2026-12.1"],
                &["2025-49"],
            ),
            ("tool ^2026", &["2026-49"], &["2025-49", "2027-1"]),
            ("tool >=20261203", &["20261203-1"], &["20261202-9"]),
            ("tool <=1.2-rc", &["1.2-rc", "1.2-beta"], &["1.2"]),
            ("tool <2.0.0", &["2.0-rc.1", "2-beta"], &["2.0-3"]),
            // Those of a release that is not out yet.
            (
                "tool@2.0.0-rc",
                &["2.0.0-rc.1", "2.0.0-rc"],
                &["2.0.0", "2.0.0-beta.1", "2.0.1-rc.1"],
            ),
            ("tool@2.0.0-rc.1", &["2.0.0-rc.1"], &["2.0.0-rc.10"]),
            (
                "tool <=2.0.0-rc",
                &["2.0.0-rc.1", "2.0.0-beta.1", "1.9"],
                &["2.0.0", "2.0.1"],
            ),
            ("tool >2.0.0-rc", &["2.0.0"], &["2.0.0-rc.1", "1.9"]),
            (
                "tool >=2.0.0-rc",
                &["2.0.0-rc.1", "2.0.0"],
                &["2.0.0-beta.1"],
            ),
        ] {
            for homebrew in [false, true] {
                for version in covered {
                    let found = covers(rule, "tool", version, homebrew);
                    assert_eq!(found, Covers::Yes, "{rule}: {version}, {homebrew}");
                }
                for version in others {
                    let found = covers(rule, "tool", version, homebrew);
                    assert_eq!(found, Covers::No, "{rule}: {version}, {homebrew}");
                }
                assert_eq!(covers(rule, "tools", "1.0.0", homebrew), Covers::No);
            }
        }
        // The versions only Homebrew has.
        for (rule, version, expected) in [
            ("tool <99999999", "3.3.1_1", Covers::Yes),
            ("tool@1.0.0", "1.0.0_1", Covers::Yes),
            ("tool@1.0.0_1", "1.0.0_1", Covers::Yes),
            ("tool@1.0.0_1", "1.0.0_2", Covers::No),
            ("tool@1.0.0_1", "1.0.0", Covers::No),
            ("tool <=5.6.1", "5.6.1_1", Covers::Yes),
            ("tool >5.6.1", "5.6.1_1", Covers::No),
            ("tool <=1.0.0_1", "1.0.0_2", Covers::No),
            ("tool <1.6.0", "1.6.0-641", Covers::No),
            ("tool@5.2.11", "5.2.11.3", Covers::Yes),
            ("tool <10.6p2", "10.6p1", Covers::Yes),
            ("tool <10.6p2", "10.6p2", Covers::No),
            ("tool@10.6", "10.6p2", Covers::Yes),
            ("tool <2026g", "2026f", Covers::Yes),
            ("tool <r3300", "r3222", Covers::Yes),
            ("tool@1.2.3", "1.2.3,4567", Covers::Yes),
            ("tool <3", "HEAD-1a2b3c4", Covers::No),
            ("tool <3", "latest", Covers::Unknown),
            ("tool@3", "latest", Covers::Unknown),
        ] {
            let found = covers(rule, "tool", version, true);
            assert_eq!(found, expected, "{rule}: {version}");
        }
        // A formula of FERRO's with a version that Homebrew's order alone reads.
        assert_eq!(covers("tool <1.8.0_2", "tool", "1.8.0", false), Covers::Yes);
        assert_eq!(covers("tool@3.8", "tool", "3.8a", false), Covers::Yes);
        assert_eq!(covers("tool@3.8a", "tool", "3.8b", false), Covers::No);
    }

    #[test]
    fn a_name_is_also_that_of_its_versions() {
        for (rule, name, version, expected) in [
            ("node <23", "node@22", "22.22.3", Covers::Yes),
            ("node@21", "node@21", "21.7.3", Covers::Yes),
            ("node@21", "node@22", "22.22.3", Covers::No),
            ("node", "node-build", "5", Covers::No),
            ("openssl@3 <3.5", "openssl@3", "3.4.1", Covers::Yes),
            ("openssl@3<3.5", "openssl@3", "3.4.1", Covers::Yes),
            ("openssl@3 <3.5", "openssl@3", "3.6.0", Covers::No),
            ("openssl@3 <3.5", "openssl@3.0", "3.0.9", Covers::No),
            ("openssl@3 <3.5", "openssl", "3.4.1", Covers::No),
            ("python@3.12 *", "python@3.12", "3.12.1", Covers::Yes),
        ] {
            assert_eq!(
                covers(rule, name, version, true),
                expected,
                "{rule}: {name}"
            );
        }
    }

    #[test]
    fn a_rule_that_means_nothing_is_refused() {
        for rule in [
            "",
            "@",
            "node@",
            "node <",
            "node <latest",
            "node@latest",
            "<3",
            "Node <3",
            "node <3 4",
            "node <3,",
            "node ,<3",
            "node *, <3",
            "node =>3",
            "node !3",
            "company/node <3",
            "node ^r5",
            "node@v",
            // The rest of a version of Homebrew, or a second one: together they hold for none.
            "node@1.2.3,4567",
            "node =1.2.3,4567",
            "node <=1.2.3,4567",
            "node 1.2.3,4567",
            "node@1.2.3,2026-01-01",
            "node@21, 22",
            "node@3.*.2",
            "node~",
            "lib* <3",
        ] {
            assert_eq!(VersionRule::parse(rule), None, "{rule}");
        }
    }

    /// Policies are written already: none is refused, nor covers less, but for `name@version`,
    /// which was read as `name ^version`.
    #[test]
    fn a_rule_written_before_covers_as_much() {
        let numbers = [
            "0",
            "1",
            "0.0",
            "0.3",
            "1.0",
            "1.2",
            "0.0.0",
            "0.0.3",
            "0.3.1",
            "1.0.0",
            "1.2.0",
            "1.2.3",
            "2.0.1",
            "1.2.3-rc.1",
            "1.0.0-beta",
            "1.*",
            "1.2.*",
            "1.2.x",
        ];
        let versions = [
            "0.0.0",
            "0.0.3",
            "0.0.4",
            "0.3.0",
            "0.3.1",
            "0.4.0",
            "1.0.0",
            "1.0.1",
            "1.2.0",
            "1.2.3",
            "1.2.4",
            "1.3.0",
            "2.0.0",
            "2.0.1",
            "2.1.0",
            "10.0.0",
            "1.0.0-alpha",
            "1.0.0-beta",
            "1.2.3-rc.1",
            "1.2.3-rc.2",
            "2.0.0-rc.1",
            "3.8a",
        ];
        let mut rules = vec!["tool".to_owned(), "tool *".to_owned(), "tool *".to_owned()];
        for sign in ["", "=", "<", "<=", ">", ">=", "^", "~"] {
            for number in numbers {
                rules.push(format!("tool {sign}{number}"));
                rules.push(format!(
                    "tool{} {sign} {number}, >=0.3",
                    if sign.is_empty() { " " } else { "" }
                ));
                rules.push(format!("tool@{sign}{number}"));
            }
        }
        for rule in rules {
            let Ok(before) = Dependency::parse(&rule.replacen('@', " ", 1)) else {
                continue;
            };
            let now = VersionRule::parse(&rule).unwrap_or_else(|| panic!("{rule}"));
            let narrower = rule.starts_with("tool@") && rule.as_bytes()[5].is_ascii_digit();
            for version in versions {
                let parsed = parse_version(version).unwrap();
                let then = before.accepts(&parsed);
                let now = now.covers("tool", version, false) == Covers::Yes;
                if !narrower {
                    assert!(now || !then, "{rule}: {version}");
                    // More, but for the pre-releases alone.
                    assert!(then || !now || !parsed.pre.is_empty(), "{rule}: {version}");
                }
            }
        }
    }

    /// Run by hand, as `ferro-brew/tests/whole.rs` is.
    #[test]
    #[ignore = "needs the published catalogs"]
    fn nothing_of_the_whole_catalog_escapes() {
        use ferro_brew::{Catalog, Tag, jws};
        use ferro_model::{Arch, Os, Platform};
        let directory = std::env::var("FERRO_BREW_CATALOGS").expect("FERRO_BREW_CATALOGS");
        let tag = Tag::of(Platform::new(Os::Macos, Arch::Aarch64), Some("26.2")).unwrap();
        let raw = std::fs::read(format!("{directory}/packages.{tag}.jws.json")).unwrap();
        let catalog = Catalog::read(&jws::open(&raw).unwrap(), &tag).unwrap();
        let formulas = catalog.formulas.iter().map(|f| (&f.name, &f.version));
        let casks = catalog.casks.iter().map(|c| (&c.token, &c.version));
        let (mut all, mut unknown, mut commas) = (0, 0, 0);
        for (name, version) in formulas.chain(casks) {
            all += 1;
            assert_eq!(
                covers(&format!("{name} *"), name, version, true),
                Covers::Yes
            );
            if version == "latest" {
                unknown += 1;
                let rule = format!("{name} <1");
                assert_eq!(covers(&rule, name, version, true), Covers::Unknown);
                continue;
            }
            let mut rules = vec![format!("{name} ={version}")];
            // A comma separates two requirements: such a version is refused, and is to be
            // written without what follows it.
            if version.contains(',') {
                commas += 1;
                for rule in [&rules[0], &format!("{name} <={version}")] {
                    assert_eq!(VersionRule::parse(rule), None, "{rule}");
                }
                rules.clear();
            }
            let written = version.split(',').next().unwrap_or_default();
            if !name.contains('@') {
                rules.push(format!("{name}@{written}"));
            }
            for sign in ["=", "<="] {
                rules.push(format!("{name} {sign}{written}"));
            }
            for rule in rules {
                assert_eq!(
                    covers(&rule, name, version, true),
                    Covers::Yes,
                    "{rule}: {version}"
                );
            }
            if let Some((family, _)) = name.split_once('@') {
                let rule = format!("{family}@{written}");
                assert_eq!(
                    covers(&rule, name, version, true),
                    Covers::Yes,
                    "{rule}: {version}"
                );
            }
        }
        println!("{all} versions, {unknown} of which tell nothing");
        assert!(all > 16_000 && commas > 800);
    }

    #[test]
    fn a_prerelease_says_so() {
        for version in [
            "3.0.0-rc.1",
            "2.0.0-beta1",
            "1.4rc5",
            "1.0pre4",
            "0.99.beta20",
            "1956Beta",
            "1.4-SNAPSHOT",
            "4.0.0-preview28",
            "2021.04.30-develop",
            "0.11.13-dev.2",
            "7.2.4-nightly.3",
            "8.12.50-23.BETA",
            "1.0.8,rc.1",
        ] {
            for homebrew in [false, true] {
                assert!(is_prerelease(version, homebrew), "{version}");
            }
        }
        for version in [
            "2026-12-03",
            "1.6.0-641",
            "10.6p2",
            "3.8a",
            "1.8.7-r2",
            "2.1.5-procursus8",
            "r3222",
            "2026f",
            "latest",
            "0.16.2-gitlab.72",
            "1.8.2_1",
        ] {
            assert!(!is_prerelease(version, true), "{version}");
        }
        // A package of FERRO's registries that has something after its numbers comes before
        // them, whatever it says. A date does not.
        for version in [
            "2.0.0-next.1",
            "1.0.0-M2",
            "1.0-M2",
            "1.0.0-a1",
            "1.0.0-unstable.3",
            "1.6.0-641",
            "3-1",
        ] {
            assert!(is_prerelease(version, false), "{version}");
        }
        for version in [
            "2026-12",
            "2026-12-03-2",
            "2026-12-03",
            "2026.12.3",
            "3.8a",
            "1.0.0",
            "1.0.0+1",
            "latest",
        ] {
            assert!(!is_prerelease(version, false), "{version}");
        }
    }
}
