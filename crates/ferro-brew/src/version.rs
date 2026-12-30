//! The versions of Homebrew. They are not semver (`2026f`, `10.6p2`, `5.2.11.3`,
//! `r3222`, `1.8.2_1`), and those that look like it do not always compare like it:
//! `1.6.0-641` is newer than `1.6.0`. This is Homebrew's own order (its `version.rb`
//! and `pkg_version.rb`), on the whole version of a package: version and revision.
//!
//! It is not a total order on made-up strings (Homebrew's is not either), so it is a
//! function, not `Ord`.

use std::cmp::Ordering;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Kind {
    Alpha,
    Beta,
    Pre,
    Rc,
    Patch,
    Post,
    Num,
    Str,
}

#[derive(Clone, PartialEq, Eq, Debug)]
struct Token {
    kind: Kind,
    text: String,
}

impl Token {
    /// The digits of a number without its leading zeros: compared by length then
    /// by text, so that no number is too large.
    fn digits(&self) -> &str {
        let start = self
            .text
            .find(|c: char| c.is_ascii_digit())
            .unwrap_or(self.text.len());
        let rest = &self.text[start..];
        let end = rest
            .find(|c: char| !c.is_ascii_digit())
            .unwrap_or(rest.len());
        rest[..end].trim_start_matches('0')
    }

    fn is_zero(&self) -> bool {
        self.digits().is_empty()
    }
}

fn numbers(a: &str, b: &str) -> Ordering {
    a.len().cmp(&b.len()).then_with(|| a.cmp(b))
}

/// The length of the token that starts `text`, and its kind.
fn next_token(text: &str) -> Option<(usize, Kind)> {
    let bytes = text.as_bytes();
    let digits = |from: usize| {
        bytes[from.min(bytes.len())..]
            .iter()
            .take_while(|b| b.is_ascii_digit())
            .count()
    };
    let word =
        |w: &str| bytes.len() >= w.len() && bytes[..w.len()].eq_ignore_ascii_case(w.as_bytes());
    for (long, short, kind) in [("alpha", "a", Kind::Alpha), ("beta", "b", Kind::Beta)] {
        if word(long) {
            return Some((long.len() + digits(long.len()), kind));
        }
        if word(short) && digits(1) > 0 {
            return Some((1 + digits(1), kind));
        }
    }
    for (w, kind) in [("pre", Kind::Pre), ("rc", Kind::Rc), ("p", Kind::Patch)] {
        if word(w) {
            return Some((w.len() + digits(w.len()), kind));
        }
    }
    // `.post3`: any character, then `post` and digits.
    if let Some(first) = text.chars().next()
        && first != '\n'
    {
        let at = first.len_utf8();
        if bytes.len() >= at + 4
            && bytes[at..at + 4].eq_ignore_ascii_case(b"post")
            && digits(at + 4) > 0
        {
            return Some((at + 4 + digits(at + 4), Kind::Post));
        }
    }
    if digits(0) > 0 {
        return Some((digits(0), Kind::Num));
    }
    let letters = bytes.iter().take_while(|b| b.is_ascii_alphabetic()).count();
    (letters > 0).then_some((letters, Kind::Str))
}

/// The parts of the version of a package, as `major` and `minor` give them: `2.0b3` has `2`,
/// `0` and `b3`; a number is without its leading zeros.
pub(crate) fn parts(version: &str) -> Vec<String> {
    let part = |token: Token| match token.kind {
        Kind::Num if token.is_zero() => "0".to_owned(),
        Kind::Num => token.digits().to_owned(),
        _ => token.text,
    };
    tokens(version).into_iter().map(part).collect()
}

fn tokens(version: &str) -> Vec<Token> {
    let mut found = Vec::new();
    let mut rest = version;
    while let Some(first) = rest.chars().next() {
        match next_token(rest) {
            Some((length, kind)) => {
                found.push(Token {
                    kind,
                    text: rest[..length].to_owned(),
                });
                rest = &rest[length..];
            }
            None => rest = &rest[first.len_utf8()..],
        }
    }
    // The releases of Erlang, `R16B03`: the letter is a series, not a beta.
    let bytes = version.as_bytes();
    if bytes.first().is_some_and(|b| b.eq_ignore_ascii_case(&b'r')) {
        let digits = bytes[1..].iter().take_while(|b| b.is_ascii_digit()).count();
        let at = 1 + digits;
        if digits > 0
            && let Some(letter) = bytes.get(at).map(u8::to_ascii_uppercase)
            && matches!(letter, b'A' | b'B')
            && !bytes.get(at + 1).is_some_and(u8::is_ascii_alphabetic)
            && found.len() >= 3
        {
            let revision: String = version[at + 1..]
                .chars()
                .take_while(char::is_ascii_digit)
                .collect();
            let number = if revision.is_empty() {
                "0".to_owned()
            } else {
                revision
            };
            found.splice(
                2..3,
                [
                    Token {
                        kind: Kind::Str,
                        text: char::from(letter).to_string(),
                    },
                    Token {
                        kind: Kind::Num,
                        text: number,
                    },
                ],
            );
        }
    }
    found
}

/// The place of a kind around the end of a version (`None`).
fn rank(kind: Option<Kind>) -> u8 {
    match kind {
        Some(Kind::Alpha) => 0,
        Some(Kind::Beta) => 1,
        Some(Kind::Pre) => 2,
        Some(Kind::Rc) => 3,
        None => 4,
        Some(Kind::Patch | Kind::Post | Kind::Str) => 5,
        Some(Kind::Num) => 6,
    }
}

fn compare_tokens(a: Option<&Token>, b: Option<&Token>) -> Ordering {
    match (a, b) {
        (None, None) => Ordering::Equal,
        (Some(n), None) if n.kind == Kind::Num && n.is_zero() => Ordering::Equal,
        (None, Some(n)) if n.kind == Kind::Num && n.is_zero() => Ordering::Equal,
        (Some(a), Some(b)) if a.kind == b.kind && a.kind != Kind::Str => {
            numbers(a.digits(), b.digits())
        }
        (Some(a), Some(b)) if rank(Some(a.kind)) == 5 && rank(Some(b.kind)) == 5 => {
            a.text.as_bytes().cmp(b.text.as_bytes())
        }
        _ => rank(a.map(|t| t.kind)).cmp(&rank(b.map(|t| t.kind))),
    }
}

fn is_head(version: &str) -> bool {
    version == "HEAD" || version.starts_with("HEAD-")
}

/// `1.8.2_1` as `1.8.2` and its revision, 1.
pub fn split(version: &str) -> (&str, u32) {
    match version.rsplit_once('_') {
        Some((base, revision))
            if !base.is_empty()
                && !revision.is_empty()
                && revision.bytes().all(|b| b.is_ascii_digit()) =>
        {
            match revision.parse() {
                Ok(revision) => (base, revision),
                Err(_) => (version, 0),
            }
        }
        _ => (version, 0),
    }
}

/// `1.8.2` and its revision 1 as `1.8.2_1`.
pub fn join(version: &str, revision: u32) -> String {
    if revision == 0 {
        version.to_owned()
    } else {
        format!("{version}_{revision}")
    }
}

/// Compares two versions of Homebrew, with their revisions.
pub fn compare(a: &str, b: &str) -> Ordering {
    let ((a, a_revision), (b, b_revision)) = (split(a), split(b));
    compare_upstream(a, b).then(a_revision.cmp(&b_revision))
}

fn compare_upstream(a: &str, b: &str) -> Ordering {
    if a == b {
        return Ordering::Equal;
    }
    match (is_head(a), is_head(b)) {
        (true, true) => return Ordering::Equal,
        (true, false) => return Ordering::Greater,
        (false, true) => return Ordering::Less,
        (false, false) => {}
    }
    let (left, right) = (tokens(a), tokens(b));
    let longest = left.len().max(right.len());
    let (mut l, mut r) = (0, 0);
    while l < longest || r < longest {
        let (a, b) = (left.get(l), right.get(r));
        let order = compare_tokens(a, b);
        let number = |t: Option<&Token>| t.is_some_and(|t| t.kind == Kind::Num);
        if order == Ordering::Equal {
            l += 1;
            r += 1;
        } else if number(a) && !number(b) {
            // A trailing or extra zero says nothing: `1.0` is `1`.
            if !a.is_some_and(Token::is_zero) {
                return Ordering::Greater;
            }
            l += 1;
        } else if number(b) && !number(a) {
            if !b.is_some_and(Token::is_zero) {
                return Ordering::Less;
            }
            r += 1;
        } else {
            return order;
        }
    }
    Ordering::Equal
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Answers of Homebrew's own code (`version.rb`, `pkg_version.rb`).
    const ANSWERS: &[(&str, char, &str)] = &[
        ("1.10", '>', "1.9"),
        ("1.0", '=', "1"),
        ("1.0.0", '=', "1"),
        ("8.24.0", '=', "8.24"),
        ("2.4j", '>', "2.4"),
        ("2026f", '>', "2026e"),
        ("2026f", '>', "2026"),
        ("10.6p2", '>', "10.6p1"),
        ("10.6p2", '>', "10.6"),
        ("10.6p2", '<', "10.6.1"),
        ("1.4rc5", '<', "1.4"),
        ("1.4rc5", '>', "1.4beta9"),
        ("1.0b3", '<', "1.0"),
        ("1.0b3", '>', "1.0a9"),
        ("1.0b", '>', "1.0"),
        ("1.0a", '>', "1.0"),
        ("1.0pre4", '<', "1.0rc1"),
        ("1.0pre4", '>', "1.0beta9"),
        ("2.0.0-b.1.6", '>', "2.0.0"),
        ("2.0.0-b.1.6", '>', "2.0.0-b1"),
        ("1.2.0.post0", '>', "1.2.0"),
        ("2.19.4.post3", '<', "2.19.4.post10"),
        ("1.2.0.post0", '<', "1.2.0.1"),
        ("r475", '<', "r1000"),
        ("r3222", '<', "3222"),
        ("svn1113", '>', "r9999"),
        ("1.6.0-641", '>', "1.6.0"),
        ("1.8-1", '=', "1.8.1"),
        ("1.8-1", '>', "1.8"),
        ("2026-12-03", '<', "2026.12.4"),
        ("2026-12-03", '<', "20261203"),
        ("2025-10-15T17-29-55Z", '<', "2025-10-15T17-30-00Z"),
        ("2025-10-15T17-29-55Z", '>', "2025-10-15"),
        ("1.2_git20170615-f752187", '>', "1.2"),
        ("3.0_beta5", '<', "3.0"),
        ("3.1_p1", '>', "3.1"),
        ("20240608.083822.1ed9031", '>', "20240608.083822.0ab1111"),
        ("20261009.b2c2295", '>', "20261009.a9c2295"),
        ("20261009.b2c2295", '<', "20261009"),
        ("0.4-20261218-git-1e71a77", '>', "0.4a"),
        ("0.I-1", '>', "0.H"),
        ("0.I-1", '<', "0.1"),
        ("3.10.0.Final", '>', "3.10.0"),
        ("3.10.0.Final", '<', "3.10.0.final"),
        ("1.5.8.pl02", '=', "1.5.8.pl2"),
        ("4.5ga6", '<', "4.5ga10"),
        ("9.8zb", '>', "9.8z"),
        ("2020-12-R1", '>', "2020-12"),
        ("0.42.10022026121400", '>', "0.42.9"),
        (
            "99999999999999999999999999999999999999991",
            '>',
            "99999999999999999999999999999999999999990",
        ),
        ("R16B-2", '<', "R16B03"),
        ("R16B03", '>', "R16A9"),
        ("1.0_1", '>', "1.0"),
        ("1.0_10", '>', "1.0_9"),
        ("1.0.1", '>', "1.0_9"),
        ("1.0_0", '=', "1.0"),
        ("HEAD", '>', "99999"),
        ("HEAD-abc1234", '=', "HEAD-def5678"),
        ("HEAD-abc1234_1", '>', "HEAD-def5678"),
        ("26.07", '=', "26.7"),
        ("2026.12.14.00", '=', "2026.12.14"),
        ("1.0.preview2", '<', "1.0"),
        ("1.0-alpha", '<', "1.0"),
        ("1.0patch1", '<', "1.0p1"),
        ("59c", '>', "59"),
        ("2.1.5-procursus8", '>', "2.1.5"),
    ];

    #[test]
    fn versions_compare_as_homebrew_compares_them() {
        for (a, order, b) in ANSWERS {
            let expected = match order {
                '<' => Ordering::Less,
                '>' => Ordering::Greater,
                _ => Ordering::Equal,
            };
            assert_eq!(compare(a, b), expected, "{a} {order} {b}");
            assert_eq!(compare(b, a), expected.reverse(), "{b} vs {a}");
        }
    }

    #[test]
    fn the_revision_is_the_last_number_after_an_underscore() {
        assert_eq!(split("1.8.2_1"), ("1.8.2", 1));
        assert_eq!(split("1.8.2"), ("1.8.2", 0));
        assert_eq!(split("3.0_beta5"), ("3.0_beta5", 0));
        assert_eq!(join("1.8.2", 1), "1.8.2_1");
        assert_eq!(join("1.8.2", 0), "1.8.2");
        assert_eq!(compare("été", "1"), Ordering::Less);
    }
}
