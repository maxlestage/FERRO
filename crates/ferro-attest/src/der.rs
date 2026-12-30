//! Just enough DER to read X.509 certificates and public keys: tags, lengths,
//! values. Nothing is interpreted beyond what the verification needs.

use crate::AttestError;

pub const BOOLEAN: u8 = 0x01;
pub const INTEGER: u8 = 0x02;
pub const BIT_STRING: u8 = 0x03;
pub const OCTET_STRING: u8 = 0x04;
pub const OID: u8 = 0x06;
pub const UTF8_STRING: u8 = 0x0c;
pub const SEQUENCE: u8 = 0x30;
pub const UTC_TIME: u8 = 0x17;
pub const GENERALIZED_TIME: u8 = 0x18;

/// One element: its tag, its value, and the whole encoding (tag and length included).
#[derive(Clone, Copy, Debug)]
pub struct Element<'a> {
    pub tag: u8,
    pub value: &'a [u8],
    pub raw: &'a [u8],
}

impl<'a> Element<'a> {
    /// The elements inside a constructed one.
    pub fn children(&self) -> Reader<'a> {
        Reader::new(self.value)
    }

    pub fn expect(self, tag: u8, what: &str) -> Result<Element<'a>, AttestError> {
        if self.tag == tag {
            Ok(self)
        } else {
            Err(bad(format!("{what}: unexpected DER tag {:#04x}", self.tag)))
        }
    }
}

/// Reads elements one after the other.
#[derive(Clone, Copy, Debug)]
pub struct Reader<'a> {
    rest: &'a [u8],
}

impl<'a> Reader<'a> {
    pub fn new(bytes: &'a [u8]) -> Reader<'a> {
        Reader { rest: bytes }
    }

    /// The next element, if any is left.
    pub fn next_element(&mut self) -> Result<Option<Element<'a>>, AttestError> {
        if self.rest.is_empty() {
            return Ok(None);
        }
        let input = self.rest;
        let truncated = || bad("truncated DER".to_owned());
        let tag = input[0];
        if tag & 0x1f == 0x1f {
            return Err(bad("DER tags of several bytes are not used here".to_owned()));
        }
        let first = *input.get(1).ok_or_else(truncated)?;
        let (length, header) = if first < 0x80 {
            (first as usize, 2)
        } else {
            let count = (first & 0x7f) as usize;
            if count == 0 || count > 4 {
                return Err(bad("unsupported DER length".to_owned()));
            }
            let bytes = input.get(2..2 + count).ok_or_else(truncated)?;
            let length = bytes.iter().fold(0usize, |n, b| (n << 8) | *b as usize);
            (length, 2 + count)
        };
        let end = header.checked_add(length).ok_or_else(truncated)?;
        let raw = input.get(..end).ok_or_else(truncated)?;
        self.rest = &input[end..];
        Ok(Some(Element {
            tag,
            value: &raw[header..],
            raw,
        }))
    }

    /// The next element, which must be there.
    pub fn take(&mut self, what: &str) -> Result<Element<'a>, AttestError> {
        self.next_element()?
            .ok_or_else(|| bad(format!("{what} is missing")))
    }

    /// The next element when it has this tag (optional fields).
    pub fn take_if(&mut self, tag: u8) -> Result<Option<Element<'a>>, AttestError> {
        let mut copy = *self;
        match copy.next_element()? {
            Some(element) if element.tag == tag => {
                *self = copy;
                Ok(Some(element))
            }
            _ => Ok(None),
        }
    }
}

/// The encoding of an element.
pub fn element(tag: u8, value: &[u8]) -> Vec<u8> {
    let mut raw = vec![tag];
    match value.len() {
        short @ 0..0x80 => raw.push(short as u8),
        long => {
            let bytes = long.to_be_bytes();
            let zeros = bytes.iter().take_while(|byte| **byte == 0).count();
            raw.push(0x80 | (bytes.len() - zeros) as u8);
            raw.extend_from_slice(&bytes[zeros..]);
        }
    }
    raw.extend_from_slice(value);
    raw
}

/// An object identifier, written with dots (`1.2.840.10045.4.3.2`).
pub fn oid(value: &[u8]) -> Result<String, AttestError> {
    let Some((&first, rest)) = value.split_first() else {
        return Err(bad("empty object identifier".to_owned()));
    };
    let mut parts = vec![(first / 40).min(2) as u64];
    parts.push(first as u64 - parts[0] * 40);
    let mut current: u64 = 0;
    for &byte in rest {
        current = current
            .checked_mul(128)
            .ok_or_else(|| bad("object identifier too long".to_owned()))?
            | (byte & 0x7f) as u64;
        if byte & 0x80 == 0 {
            parts.push(current);
            current = 0;
        }
    }
    Ok(parts
        .iter()
        .map(u64::to_string)
        .collect::<Vec<_>>()
        .join("."))
}

/// A UTCTime or GeneralizedTime, in seconds since 1970 (UTC).
pub fn time(element: Element<'_>) -> Result<i64, AttestError> {
    let text = std::str::from_utf8(element.value).map_err(|_| bad("time is not text".into()))?;
    let text = text
        .strip_suffix('Z')
        .ok_or_else(|| bad(format!("time `{text}` is not in UTC")))?;
    let digits = match element.tag {
        UTC_TIME => 2,
        GENERALIZED_TIME => 4,
        _ => return Err(bad("expected a time".to_owned())),
    };
    let short = || bad(format!("time `{text}` cannot be read"));
    let (year, rest) = text.split_at_checked(digits).ok_or_else(short)?;
    let year = match (digits, number(year)?) {
        (2, year @ ..50) => 2000 + year,
        (2, year) => 1900 + year,
        (_, year) => year,
    };
    let field = |range: std::ops::Range<usize>| number(rest.get(range).ok_or_else(short)?);
    Ok(unix(
        year,
        field(0..2)?,
        field(2..4)?,
        field(4..6)?,
        field(6..8)?,
        field(8..10)?,
    ))
}

/// An RFC 3339 time (`2021-01-12T11:53:27Z`, fractions of a second ignored), in
/// seconds since 1970.
pub fn rfc3339(text: &str) -> Result<i64, AttestError> {
    let invalid = || bad(format!("`{text}` is not an RFC 3339 time"));
    let date = text.get(..10).ok_or_else(invalid)?;
    let clock = text.get(11..19).ok_or_else(invalid)?;
    if !text.ends_with('Z') {
        return Err(invalid());
    }
    let d: Vec<&str> = date.split('-').collect();
    let c: Vec<&str> = clock.split(':').collect();
    if d.len() != 3 || c.len() != 3 {
        return Err(invalid());
    }
    Ok(unix(
        number(d[0])?,
        number(d[1])?,
        number(d[2])?,
        number(c[0])?,
        number(c[1])?,
        number(c[2])?,
    ))
}

fn number(text: &str) -> Result<i64, AttestError> {
    text.parse()
        .map_err(|_| bad(format!("`{text}` is not a number")))
}

/// Seconds since 1970 of a civil date (proleptic Gregorian calendar, UTC).
fn unix(year: i64, month: i64, day: i64, hour: i64, minute: i64, second: i64) -> i64 {
    let y = if month <= 2 { year - 1 } else { year };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let mp = (month + 9) % 12;
    let doy = (153 * mp + 2) / 5 + day - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let days = era * 146_097 + doe - 719_468;
    days * 86_400 + hour * 3_600 + minute * 60 + second
}

pub(crate) fn bad(problem: String) -> AttestError {
    AttestError::Malformed(problem)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn times_are_read_in_utc() {
        assert_eq!(rfc3339("1970-01-01T00:00:00Z").unwrap(), 0);
        assert_eq!(rfc3339("2021-01-12T11:53:27Z").unwrap(), 1_610_452_407);
        assert_eq!(rfc3339("2022-12-31T23:59:59.999Z").unwrap(), 1_672_531_199);
        let utc = Element {
            tag: UTC_TIME,
            value: b"241014162345Z",
            raw: b"",
        };
        assert_eq!(time(utc).unwrap(), 1_728_923_025);
        assert!(rfc3339("2021-01-12 11:53:27").is_err());
    }

    #[test]
    fn a_time_that_is_none_is_refused() {
        let read = |tag: u8, value: &[u8]| {
            time(Element {
                tag,
                value,
                raw: b"",
            })
        };
        for value in [
            "Z",
            "5Z",
            "20Z",
            "a\u{e9}Z",
            "2410141623\u{e9}Z",
            "24101416Z",
            "",
        ] {
            assert!(read(UTC_TIME, value.as_bytes()).is_err(), "{value}");
            assert!(read(GENERALIZED_TIME, value.as_bytes()).is_err(), "{value}");
        }
        assert_eq!(
            read(GENERALIZED_TIME, b"20241014162345Z").unwrap(),
            1_728_923_025
        );
        assert_eq!(read(UTC_TIME, b"700101000000Z").unwrap(), 0);
    }

    #[test]
    fn object_identifiers_are_written_with_dots() {
        // 1.2.840.10045.4.3.2: ecdsa-with-SHA256.
        assert_eq!(
            oid(&[0x2a, 0x86, 0x48, 0xce, 0x3d, 0x04, 0x03, 0x02]).unwrap(),
            "1.2.840.10045.4.3.2"
        );
    }
}
