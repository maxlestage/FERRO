//! Licences, as SPDX writes them: an expression is given as such only if it is one.

/// The identifiers of SPDX, its exceptions after them.
const KNOWN: &str = include_str!("licenses.txt");
/// The version of the list above.
pub const LIST_VERSION: &str = "3.29";
/// More parentheses than that is no licence.
const DEPTH: usize = 32;

/// The identifier called `text`, in any case, written as SPDX does.
fn known(text: &str, exception: bool) -> Option<&'static str> {
    let (licenses, exceptions) = KNOWN.split_once("# Exceptions.")?;
    let list = if exception { exceptions } else { licenses };
    let mut list = list.lines().filter(|line| !line.starts_with('#'));
    list.find(|id| !id.is_empty() && id.eq_ignore_ascii_case(text))
}

/// A licence of someone's own, which a document defines itself.
fn is_own(text: &str) -> bool {
    text.strip_prefix("LicenseRef-").is_some_and(|name| {
        let allowed = |b: u8| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'.');
        !name.is_empty() && name.bytes().all(allowed)
    })
}

struct Reader<'a> {
    words: std::iter::Peekable<std::vec::IntoIter<&'a str>>,
    out: Vec<String>,
}

impl<'a> Reader<'a> {
    fn next_is(&mut self, word: &str) -> bool {
        let found = self.words.next_if_eq(&word).is_some();
        if found {
            self.out.push(word.to_owned());
        }
        found
    }

    /// `a OR b AND c`: which one binds first changes nothing to what is written.
    fn expression(&mut self, depth: usize) -> Option<()> {
        loop {
            if self.next_is("(") {
                if depth == 0 {
                    return None;
                }
                self.expression(depth - 1)?;
                if !self.next_is(")") {
                    return None;
                }
            } else {
                self.license()?;
            }
            if !self.next_is("AND") && !self.next_is("OR") {
                return Some(());
            }
        }
    }

    fn license(&mut self) -> Option<()> {
        let word: &'a str = self.words.next()?;
        let written = if is_own(word) {
            word.to_owned()
        } else if let Some(id) = known(word, false) {
            id.to_owned()
        } else {
            // This version or a later one.
            format!("{}+", known(word.strip_suffix('+')?, false)?)
        };
        self.out.push(written);
        if self.next_is("WITH") {
            let exception = known(self.words.next()?, true)?;
            self.out.push(exception.to_owned());
        }
        Some(())
    }
}

/// `text` as an expression of SPDX, if it is one that every reader understands: known
/// identifiers, operators in capitals.
pub fn expression(text: &str) -> Option<String> {
    let spaced = text.replace('(', " ( ").replace(')', " ) ");
    let words: Vec<&str> = spaced.split_whitespace().collect();
    let mut reader = Reader {
        words: words.into_iter().peekable(),
        out: Vec::new(),
    };
    reader.expression(DEPTH)?;
    if reader.words.next().is_some() {
        return None;
    }
    let text = reader.out.join(" ");
    Some(text.replace("( ", "(").replace(" )", ")"))
}

/// The licences of an expression that are not of the list of SPDX.
pub fn own(expression: &str) -> impl Iterator<Item = &str> {
    expression
        .split([' ', '(', ')'])
        .filter(|word| is_own(word))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_expressions_of_spdx_are_licences() {
        for text in [
            "MIT",
            "MIT OR Apache-2.0",
            "Apache-2.0 WITH LLVM-exception",
            "GPL-2.0+",
            "Apache-2.0+ AND (MIT OR (Zlib AND ISC))",
            "BSD-3-Clause AND LicenseRef-Homebrew-public-domain",
        ] {
            assert_eq!(expression(text).as_deref(), Some(text));
        }
        assert_eq!(
            expression(" ( mit  OR apache-2.0 )").as_deref(),
            Some("(MIT OR Apache-2.0)")
        );
        for text in [
            "",
            "public domain",
            "MIT/Apache-2.0",
            "MIT or Apache-2.0",
            "MIT OR",
            "(MIT",
            "MIT)",
            "MIT ISC",
            "()",
            "LLVM-exception",
            "MIT WITH ISC",
            "LicenseRef-",
            "LicenseRef-a_b",
            "NOASSERTION",
            "# Exceptions.",
            "Homebrew",
        ] {
            assert_eq!(expression(text), None, "{text}");
        }
        assert_eq!(expression(&"(".repeat(100_000)), None);
        let own: Vec<_> = own("(LicenseRef-a OR MIT) AND LicenseRef-b").collect();
        assert_eq!(own, ["LicenseRef-a", "LicenseRef-b"]);
    }
}
