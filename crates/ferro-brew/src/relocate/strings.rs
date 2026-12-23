//! The paths compiled in programs, overwritten without changing the size of anything.

use regex::bytes::Regex;

/// Homebrew's limit: beyond, it is not a path but data that happens to hold one.
const LONGEST: usize = 16 * 1024;

/// Where `wanted` is in `bytes`.
fn positions<'a>(bytes: &'a [u8], wanted: &str) -> impl Iterator<Item = usize> + 'a {
    let literal =
        Regex::new(&format!("(?-u){}", regex::escape(wanted))).expect("an escaped expression");
    let mut from = 0;
    std::iter::from_fn(move || {
        let found = literal.find_at(bytes, from)?;
        from = found.end();
        Some(found.start())
    })
}

/// Each string of `bytes` (between two NULs) that holds the path `built` gets
/// `prefix` in its place, which is not longer; `None` if there is none.
///
/// The rules are those of Homebrew, and so is what it leaves alone: `node` holds a
/// snapshot of its own memory, which would break.
pub fn overwrite(bytes: &[u8], built: &str, prefix: &str) -> Option<Vec<u8>> {
    debug_assert!(prefix.len() <= built.len());
    let mut new: Option<Vec<u8>> = None;
    let mut done = 0;
    for position in positions(bytes, built) {
        if position < done {
            continue;
        }
        let start = bytes[..position]
            .iter()
            .rposition(|b| *b == 0)
            .map_or(0, |p| p + 1);
        let end = bytes[position..]
            .iter()
            .position(|b| *b == 0)
            .map_or(bytes.len(), |p| position + p);
        done = end;
        let string = &bytes[start..end];
        if !is_text(string) {
            continue;
        }
        let patched = keeping_length(string, built, prefix);
        new.get_or_insert_with(|| bytes.to_vec())[start..end].copy_from_slice(&patched);
    }
    new
}

fn is_text(string: &[u8]) -> bool {
    string.len() <= LONGEST
        && std::str::from_utf8(string).is_ok_and(|s| {
            !s.chars()
                .any(|c| c.is_control() && !matches!(c, '\t' | '\n' | '\r'))
        })
}

fn keeping_length(string: &[u8], built: &str, prefix: &str) -> Vec<u8> {
    // `/x////////lib`: what follows stays where it is. Perl keeps the lengths too.
    let padded = format!("{prefix:/<width$}", width = built.len());
    let mut new = string.to_vec();
    let mut others = false;
    for position in positions(string, built) {
        let end = position + built.len();
        if matches!(string.get(end), None | Some(b'/' | b':')) {
            new[position..end].copy_from_slice(padded.as_bytes());
        } else {
            others = true;
        }
    }
    if !others {
        return new;
    }
    let mut new = Vec::with_capacity(string.len());
    let mut from = 0;
    for position in positions(string, built) {
        new.extend_from_slice(&string[from..position]);
        new.extend_from_slice(prefix.as_bytes());
        from = position + built.len();
    }
    new.extend_from_slice(&string[from..]);
    new.resize(string.len(), 0);
    new
}

/// [`overwrite`] for an ELF program, and the short paths its instructions hold.
pub fn overwrite_program(bytes: &[u8], built: &str, prefix: &str) -> Option<Vec<u8>> {
    let mut new = overwrite(bytes, built, prefix);
    if bytes.get(18..20) == Some(&[62, 0]) {
        let current = new.as_deref().unwrap_or(bytes);
        if let Some(patched) = in_instructions(current, built, prefix) {
            new = Some(patched);
        }
    }
    new
}

/// Compilers copy a short constant eight bytes at a time, in instructions
/// (`movabs $imm64, %reg`): the path is there in slices.
fn in_instructions(bytes: &[u8], built: &str, prefix: &str) -> Option<Vec<u8>> {
    use super::bytes::{at, u16, u32, u64};
    let old = format!("{built}/");
    let padded = format!("{prefix:/<width$}/", width = built.len());
    let mut expression = String::from("(?s-u)");
    for (i, slice) in old.as_bytes().chunks(8).enumerate() {
        if i > 0 {
            expression.push_str(".{0,32}?");
        }
        expression.push_str(r"[\x48\x49][\xb8-\xbf](");
        for byte in slice {
            expression.push_str(&format!(r"\x{byte:02x}"));
        }
        expression.push(')');
    }
    let expression = Regex::new(&expression).ok()?;
    let sections = || -> Result<Vec<(usize, usize)>, String> {
        let (table, count) = (at(u64(bytes, 40)?)?, usize::from(u16(bytes, 60)?));
        let mut found = Vec::new();
        for i in 0..count {
            let section = table + 64 * i;
            let (kind, flags) = (u32(bytes, section + 4)?, u64(bytes, section + 8)?);
            // Executable, and really in the file.
            if flags & 4 != 0 && kind != 8 {
                let start = at(u64(bytes, section + 24)?)?;
                found.push((start, start + at(u64(bytes, section + 32)?)?));
            }
        }
        Ok(found)
    };
    let mut new: Option<Vec<u8>> = None;
    for (start, end) in sections().ok()? {
        let Some(code) = bytes.get(start..end) else {
            continue;
        };
        for found in expression.captures_iter(code) {
            for (i, slice) in padded.as_bytes().chunks(8).enumerate() {
                let Some(group) = found.get(i + 1) else {
                    continue;
                };
                new.get_or_insert_with(|| bytes.to_vec())
                    [start + group.start()..start + group.end()]
                    .copy_from_slice(slice);
            }
        }
    }
    new
}

/// The path `built` in a plain text, replaced by `prefix` whatever its length. Only
/// for a prefix that cannot be anything else: `/usr/local` is an ordinary path.
pub fn replace(bytes: &[u8], built: &str, prefix: &str) -> Option<Vec<u8>> {
    if built == "/usr/local" || std::str::from_utf8(bytes).is_err() {
        return None;
    }
    let mut new = Vec::new();
    let mut from = 0;
    for position in positions(bytes, built) {
        let before = position.checked_sub(1).map(|p| bytes[p]);
        let end = position + built.len();
        let whole = !before.is_some_and(|b| b.is_ascii_alphanumeric())
            && bytes.get(end).is_none_or(|b| {
                b.is_ascii_whitespace() || matches!(b, b'/' | b':' | b'"' | b'\'' | b',')
            });
        if whole {
            new.extend_from_slice(&bytes[from..position]);
            new.extend_from_slice(prefix.as_bytes());
            from = end;
        }
    }
    if from == 0 {
        return None;
    }
    new.extend_from_slice(&bytes[from..]);
    Some(new)
}

#[cfg(test)]
mod tests {
    use super::*;

    const B: &str = "/opt/homebrew";

    #[test]
    fn a_string_keeps_its_length() {
        let done = overwrite(
            b"a\0/opt/homebrew/lib:/opt/homebrew/etc:/opt/homebrew\0z",
            B,
            "/p",
        );
        assert_eq!(
            done.unwrap(),
            format!("a\0/p{0}/lib:/p{0}/etc:/p{0}\0z", "/".repeat(11)).into_bytes()
        );
        // Followed by something else: padded at the end.
        let done = overwrite(b"/opt/homebrew-x/opt/homebrew/y\0", B, "/p").unwrap();
        assert_eq!(&done[..8], b"/p-x/p/y");
        assert!(done[8..].iter().all(|b| *b == 0));
        assert_eq!(done.len(), 31);
        assert_eq!(overwrite(b"nothing\0", B, "/p"), None);
    }

    #[test]
    fn what_is_not_a_path_is_left_alone() {
        assert_eq!(overwrite(b"\x01/opt/homebrew/x\0", B, "/p"), None);
        assert_eq!(
            overwrite("\u{85}/opt/homebrew/x\0".as_bytes(), B, "/p"),
            None
        );
        assert_eq!(overwrite(b"\xff/opt/homebrew/x\0", B, "/p"), None);
        let mut long = b"/opt/homebrew/".to_vec();
        long.resize(LONGEST, b'a');
        assert!(overwrite(&long, B, "/p").is_some());
        long.push(b'a');
        assert_eq!(overwrite(&long, B, "/p"), None);
    }

    #[test]
    fn a_plain_text_takes_a_path_of_any_length() {
        let long = "/a/much/longer/prefix/than/that";
        let done = replace(
            b"dir=/opt/homebrew/etc,x/opt/homebrew/y,/opt/homebrews",
            B,
            long,
        );
        assert_eq!(
            done.unwrap(),
            format!("dir={long}/etc,x/opt/homebrew/y,/opt/homebrews").into_bytes()
        );
        assert_eq!(replace(b"/usr/local/bin", "/usr/local", "/p"), None);
    }

    #[test]
    fn a_path_in_the_instructions_is_found() {
        let built = "/home/linuxbrew/.linuxbrew";
        let text = format!("{built}/");
        let mut code = Vec::new();
        for slice in text.as_bytes().chunks(8) {
            code.extend_from_slice(&[0x48, 0xb8]);
            code.extend_from_slice(slice);
            code.resize(code.len() + 8 - slice.len(), b'e');
            code.extend_from_slice(&[0x48, 0x89, 0x07]);
        }
        // An ELF header, one executable section, the code.
        let mut file = vec![0u8; 128];
        file[40..48].copy_from_slice(&64u64.to_le_bytes());
        file[60..62].copy_from_slice(&1u16.to_le_bytes());
        file[18] = 62;
        file[68..72].copy_from_slice(&1u32.to_le_bytes());
        file[72..80].copy_from_slice(&4u64.to_le_bytes());
        file[88..96].copy_from_slice(&128u64.to_le_bytes());
        file[96..104].copy_from_slice(&(code.len() as u64).to_le_bytes());
        file.extend_from_slice(&code);
        let done = overwrite_program(&file, built, "/root/.ferro").unwrap();
        assert_eq!(done.len(), file.len());
        let mut found = Vec::new();
        for i in 0..4 {
            found.extend_from_slice(&done[128 + i * 13 + 2..128 + i * 13 + 10]);
        }
        assert_eq!(&found[..27], b"/root/.ferro///////////////");
        assert_eq!(&found[27..], b"eeeee");
    }
}
