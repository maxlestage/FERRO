//! Why two builds of the same source gave two contents of a file. A cause is said when
//! it can be shown: what it explains is put aside in both files, and if nothing else is
//! left, it was that and nothing else. Otherwise the place of what is left is given,
//! and no cause is made up for it.

use std::ops::Range;

use serde::Serialize;

use crate::toolchain::Record;

/// What makes two contents different.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Cause {
    /// Where it was built.
    Path,
    /// When it was built.
    Time,
    /// The name of a temporary file of the compiler.
    TemporaryName,
    /// The identifier the linker gives a program, a digest of what it holds.
    BuildId,
    /// The same lines, in another order.
    Order,
}

impl Cause {
    pub fn describe(self) -> &'static str {
        match self {
            Cause::Path => "the path of its build directory",
            Cause::Time => "the time of its build",
            Cause::TemporaryName => "the name of a temporary file of the compiler",
            Cause::BuildId => "the build identifier written by the linker",
            Cause::Order => "the order of its lines",
        }
    }
}

/// What is known of the difference between two contents.
#[derive(Clone, PartialEq, Eq, Debug, Default, Serialize)]
pub struct Explanation {
    /// What was found to differ.
    pub causes: Vec<Cause>,
    /// Nothing else differs: the causes are all there is.
    pub complete: bool,
    /// Where the first difference without a cause is.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub place: Option<Location>,
}

/// The first difference left, on each side.
#[derive(Clone, PartialEq, Eq, Debug, Serialize)]
pub struct Location {
    /// `line 12`, or `byte 4096, in .rodata`.
    pub at: String,
    pub first: String,
    pub second: String,
}

/// Seconds since the Unix epoch, from the start of a build to its end.
pub(crate) type Window = Range<u64>;

/// What a cause leaves in a content: the places of it, in the first (`false`) or in the
/// second one.
type Find<'a> = &'a dyn Fn(&[u8], bool) -> Vec<Range<usize>>;

/// The two contents, what was explained taken out of them.
struct Pair {
    first: Vec<u8>,
    second: Vec<u8>,
    /// Nothing moved: a place in them is a place in the files.
    in_place: bool,
}

/// What takes the place of a cause in both files: not the same for each cause, nor for
/// each directory of a build, so that one never stands for another.
const PATH: u8 = 1;
const TIME: u8 = 0x10;
const NAME: u8 = 0x11;
const ID: u8 = 0x12;
const ZIP: u8 = 0x13;

/// Explains the difference between two contents, from the records of their builds.
pub fn explain(
    first: &[u8],
    second: &[u8],
    records: (Option<&Record>, Option<&Record>),
) -> Explanation {
    let mut pair = Pair {
        first: first.to_vec(),
        second: second.to_vec(),
        in_place: true,
    };
    let mut causes = Vec::new();
    if let (Some(one), Some(other)) = records {
        let windows = (window(one), window(other));
        // Before the paths: they are known by the directory they are in.
        pair.aside(Cause::TemporaryName, NAME, &mut causes, &|data, side| {
            let record = if side { other } else { one };
            temporary_names(data, record.paths.get(1).map(String::as_str))
        });
        // Each directory with its counterpart: one in the place of another is something
        // else, that the place of the build does not explain.
        for (marker, (mine, theirs)) in (PATH..).zip(one.paths.iter().zip(&other.paths)) {
            pair.aside(Cause::Path, marker, &mut causes, &|data, side| {
                let mut found = places(data, if side { theirs } else { mine }.as_bytes());
                // `/tmp/build-2` is not in `/tmp/build`.
                let goes_on = |b: &u8| b.is_ascii_alphanumeric() || b"-_".contains(b);
                found.retain(|place| !data.get(place.end).is_some_and(goes_on));
                found
            });
        }
        pair.aside(Cause::Time, TIME, &mut causes, &|data, side| {
            times(data, if side { &windows.1 } else { &windows.0 })
        });
        pair.aside(Cause::Time, ZIP, &mut causes, &|data, side| {
            let window = if side { &windows.1 } else { &windows.0 };
            let made = |at: &u64| at + 1 >= window.start && *at < window.end;
            let dates = zip_dates(data).into_iter();
            dates.filter(|(_, at)| made(at)).map(|d| d.0).collect()
        });
        pair.binary_times(&windows, &mut causes);
    }
    pair.aside(Cause::BuildId, ID, &mut causes, &|data, _| {
        identifiers(data)
    });
    // In a text only: the bytes of a program between two zeros are not lines, and two
    // numbers that trade places change what it does.
    let text = is_text(first) && is_text(second);
    if text && pair.first != pair.second && same_lines(&pair.first, &pair.second) {
        causes.push(Cause::Order);
        return Explanation {
            causes,
            complete: true,
            place: None,
        };
    }
    let complete = pair.first == pair.second;
    if !complete {
        // It follows from what is left, and says nothing more.
        causes.retain(|cause| *cause != Cause::BuildId);
    }
    let place = (!complete).then(|| {
        if pair.in_place {
            locate(&pair.first, &pair.second)
        } else if is_text(first) && is_text(second) {
            // Taking a path out moves no line.
            locate_line(&pair.first, &pair.second)
        } else {
            locate(first, second)
        }
    });
    Explanation {
        causes,
        complete,
        place,
    }
}

impl Pair {
    /// Takes out of both contents what `find` finds, when that is not the same in both.
    fn aside(&mut self, cause: Cause, marker: u8, causes: &mut Vec<Cause>, find: Find<'_>) {
        if self.first == self.second {
            return;
        }
        let (one, other) = (find(&self.first, false), find(&self.second, true));
        let texts = |data: &[u8], found: &[Range<usize>]| -> Vec<Vec<u8>> {
            found.iter().map(|r| data[r.clone()].to_vec()).collect()
        };
        let (mine, theirs) = (texts(&self.first, &one), texts(&self.second, &other));
        // Each has its counterpart, written the same way: otherwise nothing says that
        // what is in one file stands for what is in the other.
        let alike = |(a, b): (&Vec<u8>, &Vec<u8>)| marker != TIME || shape(a) == shape(b);
        if mine == theirs || mine.len() != theirs.len() || !mine.iter().zip(&theirs).all(alike) {
            return;
        }
        // Replaced by as many bytes when both have the same lengths: nothing moves.
        let lengths = |found: &[Range<usize>]| -> Vec<usize> {
            found.iter().map(ExactSizeIterator::len).collect()
        };
        let keep = lengths(&one) == lengths(&other);
        self.in_place &= keep;
        self.first = replaced(&self.first, &one, marker, keep);
        self.second = replaced(&self.second, &other, marker, keep);
        if !causes.contains(&cause) {
            causes.push(cause);
        }
    }

    /// The dates written as numbers, in archives, compressed files and programs: four
    /// bytes that differ, and are in each file a moment of its own build.
    fn binary_times(&mut self, windows: &(Window, Window), causes: &mut Vec<Cause>) {
        if self.first.len() != self.second.len() {
            return;
        }
        let mut at = 0;
        while let Some(found) = first_difference(&self.first[at..], &self.second[at..]) {
            let index = at + found;
            at = index + 1;
            let number = |data: &[u8], start: usize, little: bool| {
                let bytes: [u8; 4] = data.get(start..start + 4)?.try_into().ok()?;
                Some(u64::from(if little {
                    u32::from_le_bytes(bytes)
                } else {
                    u32::from_be_bytes(bytes)
                }))
            };
            let date = (index.saturating_sub(3)..=index).find(|&start| {
                [true, false].into_iter().any(|little| {
                    number(&self.first, start, little).is_some_and(|n| windows.0.contains(&n))
                        && number(&self.second, start, little)
                            .is_some_and(|n| windows.1.contains(&n))
                })
            });
            if let Some(start) = date {
                self.first[start..start + 4].fill(TIME);
                self.second[start..start + 4].fill(TIME);
                at = start + 4;
                if !causes.contains(&Cause::Time) {
                    causes.push(Cause::Time);
                }
            }
        }
    }
}

/// `data` without the ranges found, each replaced by one byte, or by as many as it had.
fn replaced(data: &[u8], found: &[Range<usize>], marker: u8, keep: bool) -> Vec<u8> {
    let mut result = Vec::with_capacity(data.len());
    let mut end = 0;
    for range in found {
        result.extend(&data[end..range.start]);
        result.resize(result.len() + if keep { range.len() } else { 1 }, marker);
        end = range.end;
    }
    result.extend(&data[end..]);
    result
}

/// The moments of a build, a little wider: clocks are read before and after.
pub(crate) fn window(record: &Record) -> Window {
    record.started_at.saturating_sub(1)..record.finished_at + 2
}

/// Every place of `needle`, from left to right.
fn places(data: &[u8], needle: &[u8]) -> Vec<Range<usize>> {
    let mut found = Vec::new();
    let Some((&head, rest)) = needle.split_first() else {
        return found;
    };
    let mut at = 0;
    while let Some(next) = data[at..].iter().position(|b| *b == head) {
        let start = at + next;
        if data[start + 1..].starts_with(rest) {
            found.push(start..start + needle.len());
            at = start + needle.len();
        } else {
            at = start + 1;
        }
    }
    found
}

/// Ranges in order, without those that begin inside another.
fn in_order(mut found: Vec<Range<usize>>) -> Vec<Range<usize>> {
    found.sort_by_key(|r| (r.start, std::cmp::Reverse(r.end)));
    let mut end = 0;
    found.retain(|r| {
        let apart = r.start >= end;
        end = end.max(r.end);
        apart
    });
    found
}

/// How a moment is written: `0:0:0` for `16:24:05`, `a 0 0` for `Dec 23 2026`.
fn shape(moment: &[u8]) -> Vec<u8> {
    let mut shape: Vec<u8> = moment
        .iter()
        .map(|b| match b {
            b if b.is_ascii_digit() => b'0',
            b if b.is_ascii_alphabetic() => b'a',
            b => *b,
        })
        .collect();
    shape.dedup();
    shape
}

/// The dates of `day` (days since the Unix epoch) as programs write them.
pub(crate) fn dates(day: u64) -> Vec<String> {
    const MONTHS: [&str; 12] = [
        "January",
        "February",
        "March",
        "April",
        "May",
        "June",
        "July",
        "August",
        "September",
        "October",
        "November",
        "December",
    ];
    let iso = ferro_model::format_date(i64::try_from(day * 86_400).unwrap_or(0));
    let mut parts = iso.split('-');
    let (Some(year), Some(month), Some(date)) = (parts.next(), parts.next(), parts.next()) else {
        return Vec::new();
    };
    let name = MONTHS[month.parse::<usize>().unwrap_or(1).clamp(1, 12) - 1];
    let short = &name[..3];
    let plain = date.trim_start_matches('0');
    vec![
        format!("{year}/{month}/{date}"),
        format!("{year}{month}{date}"),
        // `__DATE__`, `date`.
        format!("{short} {plain:>2} {year}"),
        format!("{short} {plain:>2}"),
        format!("{short} {date}"),
        format!("{name} {plain}, {year}"),
        format!("{date} {short} {year}"),
        format!("{plain} {name} {year}"),
        iso,
    ]
}

/// The dates of the files in a `.zip` and all that is one (`.jar`, `.whl`…): where they
/// are, and the seconds since the Unix epoch, to two seconds, when the clock of the build
/// is that of Greenwich, as FERRO's builds are told.
pub(crate) fn zip_dates(data: &[u8]) -> Vec<(Range<usize>, u64)> {
    // Of a file, then of its entry in the list at the end.
    let heads: [(&[u8], usize); 2] = [(b"PK\x03\x04", 10), (b"PK\x01\x02", 12)];
    let mut found: Vec<(Range<usize>, u64)> = Vec::new();
    for (head, offset) in heads {
        for place in places(data, head) {
            let start = place.start + offset;
            let Some(value) = word(data, start) else {
                continue;
            };
            let bits = |from: u32, count: u32| (value >> from) as u64 & ((1 << count) - 1);
            let (seconds, minutes, hours) = (bits(0, 5) * 2, bits(5, 6), bits(11, 5));
            let (day, month, year) = (bits(16, 5), bits(21, 4), 1980 + bits(25, 7));
            if day == 0 || !(1..=12).contains(&month) || hours > 23 || minutes > 59 {
                continue;
            }
            let at = days(year, month, day) * 86_400 + hours * 3_600 + minutes * 60 + seconds;
            found.push((start..start + 4, at));
        }
    }
    found.sort_by_key(|(range, _)| range.start);
    found.dedup_by(|b, a| b.0.start < a.0.end);
    found
}

/// Days from the Unix epoch to a date after it.
fn days(year: u64, month: u64, day: u64) -> u64 {
    // Years that begin in March: the day that is not always there comes last.
    let (year, month) = match month {
        1 | 2 => (year - 1, month + 9),
        _ => (year, month - 3),
    };
    let leap = year / 4 - year / 100 + year / 400;
    year * 365 + leap + (month * 153 + 2) / 5 + day - 1 - 719_468
}

/// The moments of a build written as text: seconds since 1970, times of the day, dates.
pub(crate) fn times(data: &[u8], window: &Window) -> Vec<Range<usize>> {
    let mut found = Vec::new();
    // Not every day of a long life: a record that is wrong would find any date.
    for day in (window.start / 86_400..=window.end / 86_400).take(3) {
        for date in dates(day) {
            found.extend(places(data, date.as_bytes()));
        }
    }
    let of_day = |hours: u64, minutes: u64, seconds: Range<u64>| {
        let day = window.start / 86_400;
        [day, day + 1].into_iter().any(|day| {
            let minute = day * 86_400 + hours * 3_600 + minutes * 60;
            minute + seconds.start < window.end && minute + seconds.end > window.start
        })
    };
    let number = |range: Range<usize>| -> Option<u64> {
        std::str::from_utf8(data.get(range)?).ok()?.parse().ok()
    };
    let mut at = 0;
    while at < data.len() {
        if !data[at].is_ascii_digit() {
            at += 1;
            continue;
        }
        let length = data[at..].iter().take_while(|b| b.is_ascii_digit()).count();
        let end = at + length;
        // `:42`, two digits after a separator.
        let pair = |from: usize| {
            (data.get(from) == Some(&b':')
                && data.get(from + 3).is_none_or(|b| !b.is_ascii_digit()))
            .then(|| number(from + 1..from + 3))
            .flatten()
        };
        let mut moment = match length {
            2 => match (number(at..end), pair(end), pair(end + 3)) {
                (Some(h), Some(m), Some(s)) if of_day(h, m, s..s + 1) => Some(end + 6),
                (Some(h), Some(m), None) if of_day(h, m, 0..60) => Some(end + 3),
                _ => None,
            },
            // `162405`, after the date.
            6 | 14 => {
                let time = end - 6;
                match (
                    number(time..time + 2),
                    number(time + 2..time + 4),
                    number(time + 4..end),
                ) {
                    (Some(h), Some(m), Some(s))
                        if (length == 14 || at > 0 && b"T-_ ".contains(&data[at - 1]))
                            && of_day(h, m, s..s + 1) =>
                    {
                        Some(end)
                    }
                    _ => None,
                }
            }
            // Seconds, or thousandths, millionths, billionths of them.
            9..=10 | 13 | 16 | 19 => {
                let unit = 10_u64.pow(match length {
                    13 => 3,
                    16 => 6,
                    19 => 9,
                    _ => 0,
                });
                number(at..end)
                    .is_some_and(|n| window.contains(&(n / unit)))
                    .then_some(end)
            }
            _ => None,
        };
        // The fraction of its seconds goes with it, when it is surely one: after a comma,
        // or in any number of digits, it may be the value that follows in a list.
        if let Some(stop) = moment
            && stop != end + 3
            && let Some(separator @ (b'.' | b',')) = data.get(stop)
        {
            let digits = data[stop + 1..]
                .iter()
                .take_while(|b| b.is_ascii_digit())
                .count();
            if match separator {
                b'.' => [3, 6, 7, 9].contains(&digits),
                _ => length == 2 && [3, 6, 9].contains(&digits),
            } {
                moment = Some(stop + 1 + digits);
            }
        }
        if let Some(stop) = moment {
            found.push(at..stop);
        }
        at = moment.unwrap_or(end);
    }
    in_order(found)
}

/// `cc7Qx2Lp.o` of GCC, `rustc4dF9kQ/` of rustc: six letters taken at random. Only where
/// a compiler puts them: right after the temporary directory of the build, or as the
/// whole name of a file among the symbols of a program. `ccserver.example.com` is not one.
fn temporary_names(data: &[u8], directory: Option<&str>) -> Vec<Range<usize>> {
    // What GCC makes on its way.
    const KINDS: [&str; 13] = [
        "o",
        "s",
        "i",
        "ii",
        "c",
        "cc",
        "res",
        "ld",
        "le",
        "lto.o",
        "ltrans0.o",
        "ltrans0.ltrans.o",
        "wpa.o",
    ];
    let mut found = Vec::new();
    for (prefix, compiler) in [("cc", true), ("rustc", false)] {
        for start in places(data, prefix.as_bytes()) {
            let name = start.end..start.end + 6;
            let random = data
                .get(name.clone())
                .is_some_and(|n| n.iter().all(u8::is_ascii_alphanumeric));
            if !random {
                continue;
            }
            let (before, after) = (&data[..start.start], &data[name.end..]);
            let end = after
                .iter()
                .position(|b| !b.is_ascii_alphanumeric() && *b != b'.')
                .unwrap_or(after.len());
            let whole = |kind: &&str| after[..end].strip_prefix(b".") == Some(kind.as_bytes());
            let exact = match compiler {
                true => KINDS.iter().any(whole),
                false => after.first() == Some(&b'/'),
            };
            let in_directory = directory.is_some_and(|directory| {
                before
                    .strip_suffix(b"/")
                    .is_some_and(|before| before.ends_with(directory.as_bytes()))
            });
            let symbol = || {
                compiler
                    && before.last() == Some(&0)
                    && after.get(end) == Some(&0)
                    && section(data, start.start).as_deref() == Some(".strtab")
            };
            if exact && (in_directory || symbol()) {
                found.push(name);
            }
        }
    }
    in_order(found)
}

/// The identifiers of a program: the build ID of ELF, the UUID of Mach-O and the
/// signature that covers it. The linker makes them from everything else.
fn identifiers(data: &[u8]) -> Vec<Range<usize>> {
    let mut found = Vec::new();
    if data.starts_with(b"\x7fELF") {
        // A note: the length of its name (`GNU`), that of the identifier, its type.
        for note in places(data, b"\x03\0\0\0GNU\0") {
            let Some(head) = note.start.checked_sub(8) else {
                continue;
            };
            let length = word(data, note.start - 4).unwrap_or(0);
            if word(data, head) == Some(4) && (8..=64).contains(&length) {
                found.push(note.end..(note.end + length).min(data.len()));
            }
        }
    } else if data.starts_with(b"\xcf\xfa\xed\xfe") {
        let mut at = 32;
        for _ in 0..word(data, 16).unwrap_or(0).min(4_096) {
            let (Some(command), Some(size)) = (word(data, at), word(data, at + 4)) else {
                break;
            };
            match command {
                0x1b => found.push(at + 8..(at + 24).min(data.len())),
                0x1d => {
                    if let (Some(start), Some(length)) = (word(data, at + 8), word(data, at + 12)) {
                        let start = start.min(data.len());
                        found.push(start..start.saturating_add(length).min(data.len()));
                    }
                }
                _ => {}
            }
            at += size.max(8);
        }
        found.retain(|r| r.start < r.end);
    }
    in_order(found)
}

/// Four bytes of a program, as a number.
fn word(data: &[u8], at: usize) -> Option<usize> {
    let bytes = data.get(at..at.checked_add(4)?)?.try_into().ok()?;
    usize::try_from(u32::from_le_bytes(bytes)).ok()
}

/// Whether both hold the same lines, in any order.
fn same_lines(first: &[u8], second: &[u8]) -> bool {
    fn sorted(data: &[u8]) -> Vec<&[u8]> {
        let mut lines: Vec<&[u8]> = data.split(|b| *b == b'\n').collect();
        lines.sort_unstable();
        lines
    }
    first.len() == second.len() && sorted(first) == sorted(second)
}

fn first_difference(first: &[u8], second: &[u8]) -> Option<usize> {
    first
        .iter()
        .zip(second)
        .position(|(a, b)| a != b)
        .or_else(|| (first.len() != second.len()).then(|| first.len().min(second.len())))
}

fn is_text(data: &[u8]) -> bool {
    !data.contains(&0) && std::str::from_utf8(data).is_ok()
}

/// The first difference of two files, for people.
fn locate(first: &[u8], second: &[u8]) -> Location {
    if is_text(first) && is_text(second) {
        return locate_line(first, second);
    }
    let at = first_difference(first, second).unwrap_or(0);
    let section = section(first, at).map_or_else(String::new, |s| format!(", in {s}"));
    Location {
        at: format!("byte {at}{section}"),
        first: around(first, at),
        second: around(second, at),
    }
}

fn locate_line(first: &[u8], second: &[u8]) -> Location {
    let lines = |data: &[u8]| -> Vec<String> {
        String::from_utf8_lossy(data)
            .replace('\u{1}', "…")
            .split('\n')
            .map(|line| line.chars().take(120).collect())
            .collect()
    };
    let (one, other) = (lines(first), lines(second));
    let at = (0..one.len().max(other.len()))
        .find(|&n| one.get(n) != other.get(n))
        .unwrap_or(0);
    let line = |lines: &[String]| {
        lines
            .get(at)
            .map_or_else(|| "(the end of the file)".to_owned(), Clone::clone)
    };
    Location {
        at: format!("line {}", at + 1),
        first: line(&one),
        second: line(&other),
    }
}

/// What is at a place: the text there when it is one, the bytes otherwise.
fn around(data: &[u8], at: usize) -> String {
    let printable = |b: &u8| (0x20..0x7f).contains(b);
    if at >= data.len() {
        return "(the end of the file)".to_owned();
    }
    let before = data[..at]
        .iter()
        .rev()
        .take(24)
        .take_while(|b| printable(b))
        .count();
    let after = data[at..]
        .iter()
        .take(40)
        .take_while(|b| printable(b))
        .count();
    if after > 0 && before + after >= 6 {
        return format!(
            "\"{}\"",
            String::from_utf8_lossy(&data[at - before..at + after])
        );
    }
    let bytes = data[at..].iter().take(8).map(|b| format!("{b:02x}"));
    bytes.collect::<Vec<_>>().join(" ")
}

/// The section of a 64-bit ELF program a byte of the file belongs to.
fn section(data: &[u8], at: usize) -> Option<String> {
    if !data.starts_with(b"\x7fELF\x02\x01") {
        return None;
    }
    let long = |at: usize| -> Option<usize> {
        let bytes = data.get(at..at.checked_add(8)?)?.try_into().ok()?;
        usize::try_from(u64::from_le_bytes(bytes)).ok()
    };
    let half = |at: usize| {
        Some(usize::from(u16::from_le_bytes(
            data.get(at..at + 2)?.try_into().ok()?,
        )))
    };
    let (table, size, count, names) = (long(0x28)?, half(0x3a)?, half(0x3c)?, half(0x3e)?);
    let header = |index: usize| table.checked_add(index.checked_mul(size)?);
    let texts = long(header(names)? + 0x18)?;
    for index in 0..count {
        let head = header(index)?;
        let (start, length) = (long(head + 0x18)?, long(head + 0x20)?);
        // `.bss` has no bytes in the file.
        if word(data, head + 4)? != 8 && (start..start.saturating_add(length)).contains(&at) {
            let name = data.get(texts.checked_add(word(data, head)?)?..)?;
            let name: Vec<u8> = name.iter().take_while(|b| **b != 0).copied().collect();
            return Some(String::from_utf8_lossy(&name).into_owned());
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use super::*;

    /// 23 December 2026, 16:24:05 UTC.
    const NOON: u64 = 1_798_043_045;

    fn record(paths: &[&str], started_at: u64) -> Record {
        Record {
            ferro: String::new(),
            system: String::new(),
            builder: "make".to_owned(),
            tools: Vec::new(),
            variables: BTreeMap::new(),
            settings: BTreeMap::new(),
            packages: Vec::new(),
            executables: None,
            isolation: None,
            jobs: 1,
            source_date: 0,
            paths: paths.iter().map(|p| (*p).to_owned()).collect(),
            started_at,
            finished_at: started_at + 5,
        }
    }

    fn explained(first: &[u8], second: &[u8]) -> Explanation {
        let one = record(&["/tmp/one", "/tmp/one-tmp"], NOON);
        let other = record(&["/tmp/two-b", "/tmp/two-b-tmp"], NOON + 60);
        explain(first, second, (Some(&one), Some(&other)))
    }

    fn proved(causes: &[Cause]) -> Explanation {
        Explanation {
            causes: causes.to_vec(),
            complete: true,
            place: None,
        }
    }

    #[test]
    fn a_cause_is_said_when_nothing_else_differs() {
        for (first, second, causes) in [
            ("in /tmp/one/src", "in /tmp/two-b/src", &[Cause::Path][..]),
            ("at 16:24:06", "at 16:25:07", &[Cause::Time]),
            ("at 16:24", "at 16:25", &[Cause::Time]),
            ("at 16:24:06.123", "at 16:25:07.994", &[Cause::Time]),
            ("16:24:06,123 x", "16:25:07,994 x", &[Cause::Time]),
            (
                "t=1798043046.1234567",
                "t=1798043107.123456",
                &[Cause::Time],
            ),
            ("20261223T162406Z", "20261223T162507Z", &[Cause::Time]),
            ("20261223162406", "20261223162507", &[Cause::Time]),
            ("t=1798043046;", "t=1798043107;", &[Cause::Time]),
            ("t=1798043046123;", "t=1798043107456;", &[Cause::Time]),
            (
                "/tmp/one at 16:24:06",
                "/tmp/two-b at 16:25:07",
                &[Cause::Path, Cause::Time],
            ),
            (
                "/tmp/one-tmp/cca1B2c3.o",
                "/tmp/two-b-tmp/ccZ9y8X7.o",
                &[Cause::TemporaryName, Cause::Path],
            ),
            (
                "/tmp/one-tmp/rustca1B2c3/list",
                "/tmp/two-b-tmp/rustcZ9y8X7/list",
                &[Cause::TemporaryName, Cause::Path],
            ),
            ("b\na\nc\n", "a\nb\nc\n", &[Cause::Order]),
        ] {
            let found = explained(first.as_bytes(), second.as_bytes());
            assert_eq!(found, proved(causes), "{first} / {second}");
        }
        // Four bytes in a binary, as in the header of a `.gz`.
        let binary = |seconds: u64| {
            let mut data = b"\x1f\x8b\x08\0".to_vec();
            data.extend(u32::try_from(seconds).unwrap().to_le_bytes());
            data.extend(b"\0\x03rest");
            data
        };
        assert_eq!(
            explained(&binary(NOON + 1), &binary(NOON + 61)),
            proved(&[Cause::Time])
        );
    }

    /// The dates of a `.zip`: 23 December 2026, 16:24:06, then a minute later.
    #[test]
    fn the_dates_in_an_archive_are_those_of_its_build() {
        let zip = |minutes: u32, name: &str| {
            let date = (46 << 25 | 12 << 21 | 23 << 16) | (16 << 11 | minutes << 5 | 3_u32);
            let mut data = b"PK\x03\x04\x14\0\0\0\0\0".to_vec();
            data.extend(date.to_le_bytes());
            data.extend(name.as_bytes());
            data.extend(b"PK\x01\x02\x14\x03\x14\0\0\0\0\0");
            data.extend(date.to_le_bytes());
            data
        };
        let dates = zip_dates(&zip(24, "a"));
        assert_eq!(dates, [(10..14, NOON + 1), (27..31, NOON + 1)]);
        assert_eq!(
            explained(&zip(24, "a"), &zip(25, "a")),
            proved(&[Cause::Time])
        );
        let found = explained(&zip(24, "a"), &zip(25, "b"));
        assert_eq!((found.causes, found.complete), (vec![Cause::Time], false));
        // Not the moment of the builds, and an archive that is cut.
        assert!(!explained(&zip(24, "a"), &zip(40, "a")).complete);
        assert_eq!(zip_dates(b"PK\x03\x04\x14\0\0\0\0\0\x01\x02"), []);
        assert_eq!((days(1970, 1, 1), days(2000, 3, 1)), (0, 11_017));
        assert_eq!(days(2026, 12, 23), NOON / 86_400);
    }

    #[test]
    fn what_is_not_explained_is_shown_and_nothing_is_made_up() {
        // A time of the day of neither build.
        let found = explained(b"one\nat 03:12:00\n", b"one\nat 03:12:01\n");
        assert_eq!((found.complete, found.causes.len()), (false, 0));
        let place = found.place.unwrap();
        assert_eq!(
            (
                place.at.as_str(),
                place.first.as_str(),
                place.second.as_str()
            ),
            ("line 2", "at 03:12:00", "at 03:12:01")
        );
        // A path, and something else: both are said.
        let found = explained(b"/tmp/one\nx=1\n", b"/tmp/two-b\nx=2\n");
        assert_eq!(
            (found.complete, &found.causes[..]),
            (false, &[Cause::Path][..])
        );
        assert_eq!(found.place.unwrap().at, "line 2");
        // Without the records of the builds, neither path nor time can be shown.
        let found = explain(b"in /tmp/one", b"in /tmp/two-b", (None, None));
        assert!(!found.complete && found.causes.is_empty());
        // A file that is longer, and bytes.
        let found = explained(b"\0\x01\x02", b"\0\x01\x02\x03");
        let place = found.place.unwrap();
        assert_eq!(place.at, "byte 3");
        assert_eq!(
            (place.first.as_str(), place.second.as_str()),
            ("(the end of the file)", "03")
        );
    }

    /// What looks like a cause and is not: said to be nothing known.
    #[test]
    fn what_only_looks_like_a_cause_is_not_one() {
        let program = |one: u32, other: u32| {
            let mut data = b"\x7fELF\x02\x01\0\0".to_vec();
            for number in [one, 7, other, 9] {
                data.extend(number.to_le_bytes());
            }
            data
        };
        let elf = |kind: &str| [b"\x7fELF\x02\x01\0", kind.as_bytes(), b"\0"].concat();
        for (first, second) in [
            // Two numbers of a program that trade places.
            (program(1, 2), program(2, 1)),
            // Lines of a program, which may be numbers of it.
            (elf("\nx\ny\n"), elf("\ny\nx\n")),
            // Names that begin like those of a compiler.
            (
                b"url=https://ccserver.example.com/x".to_vec(),
                b"url=https://ccmalice.example.com/x".to_vec(),
            ),
            (b"cca1B2c3.o".to_vec(), b"ccZ9y8X7.o".to_vec()),
            (
                b"/tmp/one-tmp/ccserver.example".to_vec(),
                b"/tmp/one-tmp/ccmalice.example".to_vec(),
            ),
            (elf("ccserver.o"), elf("ccmalice.o")),
            // The build directory in one, the temporary one in the other.
            (
                b"in /tmp/one/plugins".to_vec(),
                b"in /tmp/two-b-tmp/plugins".to_vec(),
            ),
            (
                b"/tmp/one then /tmp/one-tmp".to_vec(),
                b"/tmp/two-b-tmp then /tmp/two-b".to_vec(),
            ),
            // Two moments that are not written the same way.
            (b"at 16:24:06".to_vec(), b"at 1798043107".to_vec()),
            // A time, then a value of its own.
            (b"1798043046,48213".to_vec(), b"1798043107,1922".to_vec()),
            (b"[1798043046,482]".to_vec(), b"[1798043107,192]".to_vec()),
            (b"1798043046.48213".to_vec(), b"1798043107.1922".to_vec()),
            (b"16:24,482".to_vec(), b"16:24,192".to_vec()),
            (b"16:24.482".to_vec(), b"16:25.192".to_vec()),
            (b"16:24:06,48213".to_vec(), b"16:25:07,1922".to_vec()),
        ] {
            let found = explained(&first, &second);
            let shown = String::from_utf8_lossy(&first).into_owned();
            assert!(!found.complete, "{shown}: {found:?}");
            assert!(found.place.is_some(), "{shown}");
        }
        // The same for two builds that saw the same paths, isolated.
        let seen = ["/ferro/build", "/ferro/tmp"];
        let (one, other) = (record(&seen, NOON), record(&seen, NOON + 60));
        let found = explain(
            b"in /ferro/build/plugins",
            b"in /ferro/tmp/plugins",
            (Some(&one), Some(&other)),
        );
        assert!(!found.complete && found.causes.is_empty(), "{found:?}");
    }

    #[test]
    fn the_identifiers_of_programs_follow_from_the_rest() {
        let elf = |id: u8| {
            let mut data = b"\x7fELF\x02\x01".to_vec();
            data.extend([0; 10]);
            data.extend(b"\x04\0\0\0\x14\0\0\0\x03\0\0\0GNU\0");
            data.extend([id; 20]);
            data.extend(b"code");
            data
        };
        assert_eq!(explained(&elf(1), &elf(2)), proved(&[Cause::BuildId]));
        let mach = |id: u8| {
            let mut data = b"\xcf\xfa\xed\xfe".to_vec();
            data.extend([0; 12]);
            // Two commands: the UUID, then a signature of 4 bytes at 72.
            data.extend(2_u32.to_le_bytes());
            data.extend([0; 12]);
            data.extend([0x1b_u32, 24].map(u32::to_le_bytes).concat());
            data.extend([id; 16]);
            data.extend([0x1d_u32, 16, 72, 4].map(u32::to_le_bytes).concat());
            data.extend([id; 4]);
            data.extend(b"code");
            data
        };
        assert_eq!(explained(&mach(1), &mach(2)), proved(&[Cause::BuildId]));
        // Lengths that lie break nothing.
        let mut broken = mach(1);
        broken[36..40].fill(0xff);
        broken[16..20].fill(0xff);
        assert!(!explained(&broken, &mach(2)).complete);
    }

    #[test]
    fn the_section_of_a_program_is_named() {
        let own = std::fs::read(std::env::current_exe().unwrap()).unwrap_or_default();
        if !own.starts_with(b"\x7fELF\x02\x01") {
            eprintln!("no program of Linux to read: test skipped");
            return;
        }
        let text = b"a sentence only this test holds";
        let at = places(&own, text)[0].start;
        assert!(section(&own, at).unwrap().contains("rodata"));
        assert!(around(&own, at).contains("a sentence only this"));
    }
}
