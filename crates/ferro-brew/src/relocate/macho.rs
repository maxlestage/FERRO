//! What a program of macOS loads, and its signature.
//!
//! The names are rewritten in the header, in the room linkers leave there; then the
//! program is signed again, without a key ("ad hoc"), as Homebrew does itself: Apple
//! silicon stops a program whose pages are not those signed.

use std::collections::BTreeMap;

use ring::digest::{SHA1_FOR_LEGACY_USE_ONLY, SHA256, digest};

use super::bytes::{at, read, text, u32, u64, up, write};
use super::{Recipe, strings};
use crate::linkage::Loads;

/// The commands that name a library or a directory, and where their text starts.
const NAMING: [(u32, usize); 7] = [
    (0xc, 24),
    (0xd, 24),
    (0x8000_0018, 24),
    (0x8000_001f, 24),
    (0x20, 24),
    (0x8000_0023, 24),
    (0x8000_001c, 12),
];
/// Its own name, a library it starts without, a directory of libraries.
const IDENTITY: u32 = 0xd;
const WEAK: u32 = 0x8000_0018;
const DIRECTORY: u32 = 0x8000_001c;
const SEGMENT: u32 = 0x19;
const UUID: u32 = 0x1b;
const SIGNATURE: u32 = 0x1d;
const VERSION_MIN: u32 = 0x24;
const BUILD_VERSION: u32 = 0x32;

const HEADER: usize = 32;
const PAGE: usize = 4096;
const ARM64: u32 = 0x0100_000c;
const X86_64: u32 = 0x0100_0007;

const EXECUTABLE: u32 = 2;

fn big(b: &[u8], from: usize) -> Result<u32, String> {
    read(b, from).map(u32::from_be_bytes)
}

fn number(value: usize) -> Result<u32, String> {
    u32::try_from(value).map_err(|_| "it is too large".to_owned())
}

pub fn is_macho(b: &[u8]) -> bool {
    match b.get(..4) {
        Some([0xcf, 0xfa, 0xed, 0xfe]) => true,
        // A Java class starts the same way; its version is above any number of
        // architectures.
        Some([0xca, 0xfe, 0xba, 0xbe | 0xbf]) => big(b, 4).is_ok_and(|n| n <= 20),
        _ => false,
    }
}

/// The program `old`, whose file is called `name`, for the prefix of `recipe`; `None`
/// if it holds no path of it. Also whether Apple's `codesign` has to sign it.
pub fn relocate(
    old: &[u8],
    name: &str,
    recipe: &Recipe,
) -> Result<Option<(Vec<u8>, bool)>, String> {
    let mut codesign = false;
    if old[0] == 0xcf {
        let new = slice(old, name, recipe, &mut codesign)?;
        return Ok(new.map(|new| (new, codesign)));
    }
    // Several programs in one file, one for each processor.
    let wide = old[3] == 0xbf;
    let size = if wide { 32 } else { 20 };
    let count = big(old, 4)? as usize;
    let mut new = old.get(..8 + size * count).ok_or("cut short")?.to_vec();
    let mut changed = false;
    for i in 0..count {
        let entry = 8 + size * i;
        let (offset, length, align) = if wide {
            let offset = u64::from_be_bytes(read(old, entry + 8)?);
            let length = u64::from_be_bytes(read(old, entry + 16)?);
            (at(offset)?, at(length)?, big(old, entry + 24)?)
        } else {
            (
                big(old, entry + 8)? as usize,
                big(old, entry + 12)? as usize,
                big(old, entry + 16)?,
            )
        };
        let part = offset
            .checked_add(length)
            .and_then(|end| old.get(offset..end))
            .ok_or("the file is damaged (cut short)")?;
        let done = if part.starts_with(&[0xcf, 0xfa, 0xed, 0xfe]) {
            slice(part, name, recipe, &mut codesign)?
        } else {
            None
        };
        changed |= done.is_some();
        let part = done.as_deref().unwrap_or(part);
        let start = up(new.len(), 1 << align.min(24));
        new.resize(start, 0);
        new.extend_from_slice(part);
        if wide {
            write(&mut new, entry + 8, &(start as u64).to_be_bytes())?;
            write(&mut new, entry + 16, &(part.len() as u64).to_be_bytes())?;
        } else {
            write(&mut new, entry + 8, &number(start)?.to_be_bytes())?;
            write(&mut new, entry + 12, &number(part.len())?.to_be_bytes())?;
        }
    }
    Ok(changed.then_some((new, codesign)))
}

/// What it loads, on this kind of processor; `None` if it is not made for it, or is no
/// program and no library.
pub fn loads(b: &[u8], arm: bool) -> Result<Option<Loads>, String> {
    let wanted = if arm { ARM64 } else { X86_64 };
    let mut part = b;
    if b.first() == Some(&0xca) {
        let wide = b.get(3) == Some(&0xbf);
        let size = if wide { 32 } else { 20 };
        let mut found = None;
        for i in 0..big(b, 4)? as usize {
            let entry = 8 + size * i;
            if big(b, entry)? == wanted {
                found = Some(match wide {
                    true => at(u64::from_be_bytes(read(b, entry + 8)?))?,
                    false => big(b, entry + 8)? as usize,
                });
            }
        }
        let Some(from) = found else { return Ok(None) };
        part = b.get(from..).ok_or("the file is damaged (cut short)")?;
    }
    let kind = u32(part, 12)?;
    if !part.starts_with(&[0xcf, 0xfa, 0xed, 0xfe])
        || u32(part, 4)? != wanted
        || !matches!(kind, EXECUTABLE | 6 | 8)
    {
        return Ok(None);
    }
    let mut loads = Loads {
        runs: kind == EXECUTABLE,
        ..Loads::default()
    };
    for (command, position, size) in Header::read(part)?.commands {
        let bytes = &part[position..position + size];
        let name = || -> Result<String, String> {
            let name = text(bytes, u32(bytes, 8)? as usize)?;
            Ok(String::from_utf8_lossy(name).into_owned())
        };
        match command {
            DIRECTORY => loads.directories.push(name()?),
            WEAK | IDENTITY => {}
            // The newer way to say that it may not be there.
            _ if NAMING.iter().any(|(c, _)| *c == command) => {
                let weak = u32(bytes, 12)? == 0x1a74_1800 && u32(bytes, 24)? & 1 == 1;
                if !weak {
                    loads.libraries.push(name()?);
                }
            }
            _ => {}
        }
    }
    Ok(Some(loads))
}

fn slice(
    old: &[u8],
    name: &str,
    recipe: &Recipe,
    codesign: &mut bool,
) -> Result<Option<Vec<u8>>, String> {
    let kind = u32(old, 12)?;
    let runs = matches!(kind, 2 | 6 | 8);
    let mut new = if runs { rename(old, recipe)? } else { None };
    if recipe.overwrites() {
        let current = new.as_deref().unwrap_or(old);
        if let Some(patched) = strings::overwrite(current, &recipe.built, &recipe.prefix) {
            new = Some(patched);
        }
    }
    let Some(new) = new else { return Ok(None) };
    let signed = Header::read(&new)?.signature.is_some();
    if u32(&new, 4)? == ARM64 && (runs || signed) {
        return sign(new, name).map(Some);
    }
    *codesign |= signed;
    Ok(Some(new))
}

struct Section {
    name: Vec<u8>,
    offset: usize,
    size: usize,
}

struct Segment {
    name: Vec<u8>,
    /// Where its command is.
    command: usize,
    memory: usize,
    offset: usize,
    size: usize,
    sections: Vec<Section>,
}

struct Header {
    count: u32,
    /// The commands: number, position, size.
    commands: Vec<(u32, usize, usize)>,
    /// Where they end.
    end: usize,
    /// Where what they describe starts: the room between the two is free.
    contents: usize,
    segments: Vec<Segment>,
    uuid: Option<[u8; 16]>,
    /// The oldest macOS it runs on.
    minimum: Option<u32>,
    /// Its command, and where the signature is.
    signature: Option<(usize, usize, usize)>,
}

impl Header {
    fn read(b: &[u8]) -> Result<Header, String> {
        let count = u32(b, 16)?;
        let mut header = Header {
            count,
            commands: Vec::new(),
            end: HEADER + u32(b, 20)? as usize,
            contents: b.len(),
            segments: Vec::new(),
            uuid: None,
            minimum: None,
            signature: None,
        };
        let mut position = HEADER;
        let mut built_for = None;
        for _ in 0..count {
            let (command, size) = (u32(b, position)?, u32(b, position + 4)? as usize);
            if size < 8 || position + size > header.end || header.end > b.len() {
                return Err("the file is damaged (its commands are cut short)".to_owned());
            }
            header.commands.push((command, position, size));
            match command {
                SEGMENT => header.segment(b, position)?,
                UUID => header.uuid = Some(read(b, position + 8)?),
                VERSION_MIN => header.minimum = Some(u32(b, position + 8)?),
                BUILD_VERSION if u32(b, position + 8)? == 1 => {
                    built_for = built_for.or(Some(u32(b, position + 12)?));
                }
                SIGNATURE => {
                    let (from, size) = (u32(b, position + 8)?, u32(b, position + 12)?);
                    header.signature = Some((position, from as usize, size as usize));
                }
                _ => {}
            }
            position += size;
        }
        header.minimum = header.minimum.or(built_for);
        Ok(header)
    }

    fn segment(&mut self, b: &[u8], command: usize) -> Result<(), String> {
        let name = |from: usize| -> Result<Vec<u8>, String> {
            let name: [u8; 16] = read(b, from)?;
            Ok(text(&name, 0)?.to_vec())
        };
        let mut segment = Segment {
            name: name(command + 8)?,
            command,
            memory: at(u64(b, command + 32)?)?,
            offset: at(u64(b, command + 40)?)?,
            size: at(u64(b, command + 48)?)?,
            sections: Vec::new(),
        };
        let count = u32(b, command + 64)? as usize;
        for i in 0..count {
            let from = command + 72 + 80 * i;
            let section = Section {
                name: name(from)?,
                size: at(u64(b, from + 40)?)?,
                offset: u32(b, from + 48)? as usize,
            };
            // Zeros are not in the file.
            let zeros = matches!(u32(b, from + 64)? & 0xff, 1 | 0xc | 0x12);
            if section.size > 0 && !zeros {
                self.contents = self.contents.min(section.offset);
            }
            segment.sections.push(section);
        }
        if count == 0 && segment.offset > 0 && segment.size > 0 {
            self.contents = self.contents.min(segment.offset);
        }
        self.segments.push(segment);
        Ok(())
    }

    /// The content of the `Info.plist` it holds.
    fn information<'b>(&self, b: &'b [u8]) -> Option<&'b [u8]> {
        let text = self.segments.iter().find(|s| s.name == b"__TEXT")?;
        let section = text.sections.iter().find(|s| s.name == b"__info_plist")?;
        b.get(section.offset..section.offset.checked_add(section.size)?)
    }
}

/// Rewrites the names it loads.
fn rename(old: &[u8], recipe: &Recipe) -> Result<Option<Vec<u8>>, String> {
    let header = Header::read(old)?;
    let mut commands = Vec::with_capacity(header.end);
    let mut changed = false;
    for (command, position, size) in &header.commands {
        let bytes = &old[*position..position + size];
        if let Some((_, fixed)) = NAMING.iter().find(|(c, _)| c == command) {
            let name = text(bytes, u32(bytes, 8)? as usize)?;
            if name.starts_with(b"@@HOMEBREW_") || recipe.is_built(name) {
                let name = recipe.loaded(name);
                let length = up(fixed + name.len() + 1, 8);
                let start = commands.len();
                commands.extend_from_slice(&command.to_le_bytes());
                commands.extend_from_slice(&number(length)?.to_le_bytes());
                commands.extend_from_slice(&number(*fixed)?.to_le_bytes());
                commands.extend_from_slice(bytes.get(12..*fixed).ok_or("cut short")?);
                commands.extend_from_slice(&name);
                commands.resize(start + length, 0);
                changed = true;
                continue;
            }
        }
        commands.extend_from_slice(bytes);
    }
    if !changed {
        return Ok(None);
    }
    let end = HEADER + commands.len();
    if end > header.contents {
        return Err(format!(
            "there is no room in its header for the paths of {}",
            recipe.prefix
        ));
    }
    let mut new = old.to_vec();
    write(&mut new, 20, &number(commands.len())?.to_le_bytes())?;
    commands.resize(commands.len().max(header.end - HEADER), 0);
    write(&mut new, HEADER, &commands)?;
    Ok(Some(new))
}

/// The name a signature gives to a program.
fn identifier(b: &[u8], header: &Header, name: &str) -> Vec<u8> {
    let information = header.information(b).and_then(|plist| {
        let expression = regex::bytes::Regex::new(
            r"(?s-u)<key>\s*CFBundleIdentifier\s*</key>\s*<string>\s*([^<]+?)\s*</string>",
        )
        .expect("a valid expression");
        Some(expression.captures(plist)?[1].to_vec())
    });
    if let Some(identifier) = information {
        return identifier;
    }
    let stem = match name.rfind('.') {
        Some(dot) if dot > 0 => &name[..dot],
        _ => name,
    };
    if stem.contains('.') {
        return stem.as_bytes().to_vec();
    }
    let unique = match header.uuid {
        Some(uuid) => hex(&[b"UUID", &uuid[..]].concat()),
        None => {
            let commands = [&b[..28], &b[HEADER..header.end]].concat();
            hex(digest(&SHA1_FOR_LEGACY_USE_ONLY, &commands).as_ref())
        }
    };
    format!("{stem}-{unique}").into_bytes()
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// Signs a program without a key, keeping what its signature granted it.
fn sign(mut b: Vec<u8>, name: &str) -> Result<Vec<u8>, String> {
    let header = Header::read(&b)?;
    let identifier = identifier(&b, &header, name);
    // The parts of the signature besides the list of its pages.
    let mut parts: BTreeMap<u32, Vec<u8>> = BTreeMap::new();
    let (mut flags, mut granted, mut runtime) = (2u32, 0u64, 0u32);
    let command = match header.signature {
        Some((command, from, size)) if size > 0 => {
            let end = from.checked_add(size).filter(|end| *end <= b.len());
            let end = end.ok_or("its signature is cut short")?;
            if b.len() - end > 15 || b[end..].iter().any(|c| *c != 0) {
                return Err("something follows its signature".to_owned());
            }
            let old = Signature::read(&b[from..end])?;
            if let Some(directory) = old.directory()
                && big(directory, 12)? & 0x2_0000 == 0
            {
                flags = big(directory, 12)? | 2;
                let version = big(directory, 8)?;
                if version >= 0x2_0400 {
                    granted = u64::from_be_bytes(read(directory, 80)?);
                }
                if version >= 0x2_0500 {
                    runtime = big(directory, 88)?;
                }
                let kept = old
                    .parts
                    .iter()
                    .filter(|(slot, _)| matches!(slot, 2 | 5 | 7));
                parts = kept.map(|(slot, part)| (*slot, part.to_vec())).collect();
            }
            b.truncate(from);
            command
        }
        Some((command, _, _)) => command,
        None => {
            if header.end + 16 > header.contents {
                return Err("there is no room in its header for a signature".to_owned());
            }
            write(&mut b, header.end, &SIGNATURE.to_le_bytes())?;
            write(&mut b, header.end + 4, &16u32.to_le_bytes())?;
            write(&mut b, header.end + 8, &[0; 8])?;
            write(&mut b, 16, &(header.count + 1).to_le_bytes())?;
            let size = number(header.end + 16 - HEADER)?;
            write(&mut b, 20, &size.to_le_bytes())?;
            header.end
        }
    };
    b.resize(up(b.len(), 16), 0);
    let limit = b.len();
    parts.entry(2).or_insert_with(|| {
        [
            &0xfade_0c01u32.to_be_bytes()[..],
            &[0, 0, 0, 12, 0, 0, 0, 0],
        ]
        .concat()
    });
    let mut hashed = parts.clone();
    if let Some(information) = header.information(&b) {
        hashed.insert(1, information.to_vec());
    }
    if u32(&b, 12)? == EXECUTABLE {
        granted |= 1;
    } else {
        granted &= !1;
    }
    let first = header.segments.iter().find(|s| s.name == b"__TEXT");
    let directory = Directory {
        flags,
        granted,
        runtime,
        identifier: identifier.into_iter().filter(|c| *c != 0).collect(),
        hashed,
        limit,
        text: first.map_or((0, 0), |s| (s.offset, s.size)),
    };
    // Before macOS 10.11.4, two lists: one with the older digest.
    let older = header.minimum.is_some_and(|v| v < 0x000a_0b04);
    let sizes: Vec<bool> = if older {
        vec![true, false]
    } else {
        vec![false]
    };
    let length = 12
        + 8 * (sizes.len() + parts.len() + 1)
        + sizes
            .iter()
            .map(|sha1| directory.length(*sha1))
            .sum::<usize>()
        + parts.values().map(Vec::len).sum::<usize>()
        + 8;
    let room = up(length, 16);

    // What describes the signature is in the first page, which is signed too.
    write(&mut b, command + 8, &number(limit)?.to_le_bytes())?;
    write(&mut b, command + 12, &number(room)?.to_le_bytes())?;
    let last = header.segments.iter().find(|s| s.name == b"__LINKEDIT");
    let last = last.ok_or("it has no __LINKEDIT")?;
    let size = (limit + room)
        .checked_sub(last.offset)
        .ok_or("the file is damaged (cut short)")?;
    write(&mut b, last.command + 48, &(size as u64).to_le_bytes())?;
    if size > last.memory {
        let page = if u32(&b, 4)? == ARM64 { 0x4000 } else { 0x1000 };
        write(
            &mut b,
            last.command + 32,
            &(up(size, page) as u64).to_le_bytes(),
        )?;
    }

    let mut blobs: BTreeMap<u32, Vec<u8>> = BTreeMap::new();
    for (i, sha1) in sizes.iter().enumerate() {
        let slot = if i == 0 { 0 } else { 0x1000 };
        blobs.insert(slot, directory.write(&b, *sha1)?);
    }
    blobs.extend(parts);
    blobs.insert(0x1_0000, [0xfa, 0xde, 0x0b, 0x01, 0, 0, 0, 8].to_vec());
    let mut index = Vec::new();
    let mut content = Vec::new();
    let start = 12 + 8 * blobs.len();
    for (slot, blob) in &blobs {
        index.extend_from_slice(&slot.to_be_bytes());
        index.extend_from_slice(&number(start + content.len())?.to_be_bytes());
        content.extend_from_slice(blob);
    }
    debug_assert_eq!(start + content.len(), length);
    b.extend_from_slice(&0xfade_0cc0u32.to_be_bytes());
    b.extend_from_slice(&number(start + content.len())?.to_be_bytes());
    b.extend_from_slice(&number(blobs.len())?.to_be_bytes());
    b.extend_from_slice(&index);
    b.extend_from_slice(&content);
    b.resize(limit + room, 0);
    Ok(b)
}

/// A signature there is already.
struct Signature<'a> {
    parts: Vec<(u32, &'a [u8])>,
}

impl<'a> Signature<'a> {
    fn read(b: &'a [u8]) -> Result<Signature<'a>, String> {
        if big(b, 0)? != 0xfade_0cc0 {
            return Err("its signature cannot be read".to_owned());
        }
        let mut parts = Vec::new();
        for i in 0..(big(b, 8)? as usize).min(64) {
            let (slot, from) = (big(b, 12 + 8 * i)?, big(b, 16 + 8 * i)? as usize);
            let length = big(b, from + 4)? as usize;
            let part = b.get(from..from + length);
            parts.push((slot, part.ok_or("its signature is cut short")?));
        }
        Ok(Signature { parts })
    }

    /// The list of its pages, the one with SHA-256 if there are two.
    fn directory(&self) -> Option<&'a [u8]> {
        let mut found = self
            .parts
            .iter()
            .map(|(_, part)| *part)
            .filter(|part| part.starts_with(&[0xfa, 0xde, 0x0c, 0x02]) && part.len() >= 44);
        let first = found.clone().next();
        found.find(|part| part[37] == 2).or(first)
    }
}

/// The list of the pages of a program, each with its digest.
struct Directory {
    flags: u32,
    granted: u64,
    runtime: u32,
    identifier: Vec<u8>,
    hashed: BTreeMap<u32, Vec<u8>>,
    limit: usize,
    text: (usize, usize),
}

impl Directory {
    fn fixed(&self) -> usize {
        if self.runtime == 0 { 88 } else { 96 }
    }

    fn special(&self) -> usize {
        self.hashed.keys().max().map_or(0, |n| *n as usize)
    }

    fn length(&self, sha1: bool) -> usize {
        let digests = self.special() + self.limit.div_ceil(PAGE);
        self.fixed() + self.identifier.len() + 1 + digests * if sha1 { 20 } else { 32 }
    }

    fn write(&self, b: &[u8], sha1: bool) -> Result<Vec<u8>, String> {
        let (algorithm, size, kind) = if sha1 {
            (&SHA1_FOR_LEGACY_USE_ONLY, 20usize, 1u8)
        } else {
            (&SHA256, 32, 2)
        };
        let version: u32 = if self.runtime == 0 {
            0x2_0400
        } else {
            0x2_0500
        };
        let digests = self.fixed() + self.identifier.len() + 1 + self.special() * size;
        let mut out = Vec::with_capacity(self.length(sha1));
        for value in [
            0xfade_0c02,
            number(self.length(sha1))?,
            version,
            self.flags,
            number(digests)?,
            number(self.fixed())?,
            number(self.special())?,
            number(self.limit.div_ceil(PAGE))?,
            number(self.limit)?,
        ] {
            out.extend_from_slice(&value.to_be_bytes());
        }
        out.extend_from_slice(&[size as u8, kind, 0, 12]);
        out.extend_from_slice(&[0; 24]);
        out.extend_from_slice(&(self.text.0 as u64).to_be_bytes());
        out.extend_from_slice(&(self.text.1 as u64).to_be_bytes());
        out.extend_from_slice(&self.granted.to_be_bytes());
        if self.runtime != 0 {
            out.extend_from_slice(&self.runtime.to_be_bytes());
            out.extend_from_slice(&[0; 4]);
        }
        out.extend_from_slice(&self.identifier);
        out.push(0);
        for slot in (1..=self.special() as u32).rev() {
            match self.hashed.get(&slot) {
                Some(part) => out.extend_from_slice(digest(algorithm, part).as_ref()),
                None => out.resize(out.len() + size, 0),
            }
        }
        for page in b[..self.limit].chunks(PAGE) {
            out.extend_from_slice(digest(algorithm, page).as_ref());
        }
        Ok(out)
    }
}
