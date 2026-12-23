//! The name a macOS library has for the programs linked with it (`LC_ID_DYLIB`).

const MAGIC_64: u32 = 0xfeed_facf;
const FAT_MAGIC: u32 = 0xcafe_babe;
const LC_SEGMENT_64: u32 = 0x19;
const LC_ID_DYLIB: u32 = 0xd;
const HEADER: usize = 32;

fn u32_at(bytes: &[u8], at: usize) -> Option<u32> {
    let bytes = bytes.get(at..at.checked_add(4)?)?;
    Some(u32::from_le_bytes(bytes.try_into().ok()?))
}

fn size_at(bytes: &[u8], at: usize) -> Option<usize> {
    usize::try_from(u32_at(bytes, at)?).ok()
}

/// The library with another name, in each architecture it has. `None` when it is not
/// one, or when there is no room for the name: nothing after it can move.
pub(super) fn with_id(library: &[u8], id: &str) -> Option<Vec<u8>> {
    let mut out = library.to_vec();
    if u32_at(library, 0)?.swap_bytes() == FAT_MAGIC {
        // The table of a fat file is big-endian.
        let big = |at: usize| usize::try_from(u32_at(library, at)?.swap_bytes()).ok();
        for index in 0..big(4)? {
            let entry = 8 + index * 20;
            let (start, size) = (big(entry + 8)?, big(entry + 12)?);
            let range = start..start.checked_add(size)?;
            let changed = slice(library.get(range.clone())?, id)?;
            out.get_mut(range)?.copy_from_slice(&changed);
        }
        return Some(out);
    }
    out.copy_from_slice(&slice(library, id)?);
    Some(out)
}

fn slice(library: &[u8], id: &str) -> Option<Vec<u8>> {
    if u32_at(library, 0)? != MAGIC_64 {
        return None;
    }
    let (count, size) = (u32_at(library, 16)?, size_at(library, 20)?);
    let end = HEADER
        .checked_add(size)
        .filter(|end| *end <= library.len())?;
    let mut commands = Vec::with_capacity(size + id.len());
    // The commands may grow up to the content of the first section.
    let (mut room, mut found, mut at) = (library.len(), false, HEADER);
    for _ in 0..count {
        let length = size_at(library, at + 4)?;
        let command = library.get(at..at.checked_add(length)?)?;
        if length < 8 || at + length > end {
            return None;
        }
        match u32_at(command, 0)? {
            LC_ID_DYLIB => {
                found = true;
                // The command, where the name starts, a date and two versions.
                let mut new = command.get(..24)?.to_vec();
                new[8..12].copy_from_slice(&24_u32.to_le_bytes());
                new.extend(id.as_bytes());
                new.push(0);
                new.resize(new.len().next_multiple_of(8), 0);
                let length = u32::try_from(new.len()).ok()?;
                new[4..8].copy_from_slice(&length.to_le_bytes());
                commands.extend(new);
            }
            kind => {
                if kind == LC_SEGMENT_64 {
                    for section in 0..size_at(command, 64)? {
                        let offset = size_at(command, 72 + section * 80 + 48)?;
                        // Zero: a section that is not in the file.
                        if offset > 0 {
                            room = room.min(offset);
                        }
                    }
                }
                commands.extend(command);
            }
        }
        at += length;
    }
    let new_end = HEADER + commands.len();
    if !found || at != end || new_end > room {
        return None;
    }
    let mut out = library.to_vec();
    out[20..24].copy_from_slice(&u32::try_from(commands.len()).ok()?.to_le_bytes());
    out.get_mut(HEADER..new_end)?.copy_from_slice(&commands);
    if new_end < end {
        out[new_end..end].fill(0);
    }
    Some(out)
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;

    /// A library with a segment, a name and one more command, and `room` bytes before
    /// its content.
    pub(crate) fn library(id: &str, room: usize) -> Vec<u8> {
        let words =
            |words: &[u32]| -> Vec<u8> { words.iter().flat_map(|w| w.to_le_bytes()).collect() };
        let mut name = id.as_bytes().to_vec();
        name.resize((name.len() + 1).next_multiple_of(8), 0);
        let size = 152 + 24 + name.len() + 16;
        let content = HEADER + size + room;
        let mut out = words(&[MAGIC_64, 0x100_000c, 0, 6, 3, size as u32, 0, 0]);
        let mut segment = words(&[LC_SEGMENT_64, 152]);
        segment.resize(64, 0);
        segment.extend(words(&[1, 0]));
        segment.resize(72 + 48, 0);
        segment.extend(words(&[content as u32]));
        segment.resize(152, 0);
        out.extend(segment);
        out.extend(words(&[LC_ID_DYLIB, 24 + name.len() as u32, 24, 1, 2, 3]));
        out.extend(name);
        out.extend(words(&[0x1b, 16, 7, 8]));
        out.resize(content, 0);
        out.extend(b"content");
        out
    }

    #[test]
    fn a_library_gets_another_name() {
        let old = "/opt/homebrew/lib/a.dylib";
        for new in ["/x", "/opt/homebrew/opt/ruby@4.0/lib/libruby.4.0.dylib"] {
            let changed = with_id(&library(old, 64), new).unwrap();
            assert_eq!(changed.len(), library(old, 64).len());
            // Exactly the library that would have been built with this name.
            let grown = library(new, 0).len() - 7;
            assert_eq!(
                changed[HEADER + 152..grown],
                library(new, 0)[HEADER + 152..grown]
            );
            assert!(changed.ends_with(b"content"));
        }
        // No room, not a library, cut short.
        assert_eq!(with_id(&library(old, 0), &"x".repeat(80)), None);
        assert_eq!(with_id(b"#!/bin/sh\necho", "x"), None);
        let whole = library(old, 0);
        for length in 0..HEADER + 180 {
            assert_eq!(with_id(&whole[..length], "x"), None, "{length}");
        }

        // More commands announced than there are.
        for size in [whole.len() as u32, u32::MAX] {
            let mut odd = library(old, 64);
            odd[20..24].copy_from_slice(&size.to_le_bytes());
            assert_eq!(with_id(&odd, "x"), None, "{size}");
        }

        // Two architectures.
        let one = library(old, 64);
        let mut fat: Vec<u8> = [FAT_MAGIC, 1, 0, 0, 64, one.len() as u32, 0]
            .iter()
            .flat_map(|w| w.to_be_bytes())
            .collect();
        fat.resize(64, 0);
        fat.extend(&one);
        let changed = with_id(&fat, "/x").unwrap();
        assert_eq!(changed[64..], with_id(&one, "/x").unwrap());
        assert_eq!(changed[..64], fat[..64]);
    }
}
