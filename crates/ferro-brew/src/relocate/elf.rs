//! What a Linux program loads: its interpreter and the directories of its libraries,
//! rewritten whatever their length.
//!
//! When the new text does not fit where the old one was, the table of strings is
//! copied to a new segment at the end of the file. The entry that describes it takes
//! the place of a note nothing reads at run time, or, when there is none, the table of
//! segments moves to the end too. No existing address changes.

use super::Recipe;
use super::bytes::{at, text, u16, u32, u64, up, write};
use crate::linkage::Loads;

const LOAD: u32 = 1;
const DYNAMIC: u32 = 2;
const INTERPRETER: u32 = 3;
const NOTE: u32 = 4;
const TABLE: u32 = 6;
const PROPERTY: u32 = 0x6474_e553;

const NEEDED: u64 = 1;
const STRINGS: u64 = 5;
const STRINGS_SIZE: u64 = 10;
const SONAME: u64 = 14;
const RPATH: u64 = 15;
const RUNPATH: u64 = 29;
/// Other entries that name a string.
const NAMING: [u64; 6] = [
    NEEDED,
    SONAME,
    0x7fff_fffd,
    0x7fff_ffff,
    0x6fff_fefc,
    0x6fff_fefb,
];

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
struct Segment {
    kind: u32,
    flags: u32,
    offset: usize,
    address: usize,
    physical: usize,
    in_file: usize,
    in_memory: usize,
    align: usize,
}

impl Segment {
    fn read(b: &[u8], from: usize) -> Result<Segment, String> {
        Ok(Segment {
            kind: u32(b, from)?,
            flags: u32(b, from + 4)?,
            offset: at(u64(b, from + 8)?)?,
            address: at(u64(b, from + 16)?)?,
            physical: at(u64(b, from + 24)?)?,
            in_file: at(u64(b, from + 32)?)?,
            in_memory: at(u64(b, from + 40)?)?,
            align: at(u64(b, from + 48)?)?,
        })
    }

    fn write(&self, b: &mut [u8], to: usize) -> Result<(), String> {
        write(b, to, &self.kind.to_le_bytes())?;
        write(b, to + 4, &self.flags.to_le_bytes())?;
        let numbers = [
            self.offset,
            self.address,
            self.physical,
            self.in_file,
            self.in_memory,
            self.align,
        ];
        for (i, number) in numbers.into_iter().enumerate() {
            write(b, to + 8 + 8 * i, &(number as u64).to_le_bytes())?;
        }
        Ok(())
    }
}

/// An entry of the dynamic table, and where it is in the file.
#[derive(Clone, Copy)]
struct Entry {
    tag: u64,
    value: u64,
    position: usize,
}

/// The program `old` for the prefix of `recipe`; `None` if it holds no path of it.
pub fn relocate(old: &[u8], recipe: &Recipe) -> Result<Option<Vec<u8>>, String> {
    relocate_with(old, recipe, false)
}

/// What it loads, on this kind of processor; `None` if it is not made for it, or loads
/// nothing.
pub fn loads(b: &[u8], arm: bool) -> Result<Option<Loads>, String> {
    let machine = if arm { 183 } else { 62 };
    if b.len() < 64 || b[4] != 2 || b[5] != 1 || !matches!(b[7], 0 | 3) {
        return Ok(None);
    }
    let kind = u16(b, 16)?;
    if !matches!(kind, 2 | 3) || u16(b, 18)? != machine || u16(b, 54)? != 56 {
        return Ok(None);
    }
    let table = at(u64(b, 32)?)?;
    let segments = (0..usize::from(u16(b, 56)?))
        .map(|i| Segment::read(b, table + 56 * i))
        .collect::<Result<Vec<_>, _>>()?;
    let Some(dynamic) = segments.iter().find(|s| s.kind == DYNAMIC) else {
        return Ok(None);
    };
    let mut entries = Vec::new();
    for i in 0..dynamic.in_file / 16 {
        let position = dynamic.offset + 16 * i;
        match u64(b, position)? {
            0 => break,
            tag => entries.push((tag, at(u64(b, position + 8)?)?)),
        }
    }
    let first = |tag: u64| entries.iter().find(|(t, _)| *t == tag).map(|(_, v)| *v);
    let Some(address) = first(STRINGS) else {
        return Ok(None);
    };
    let strings = segments
        .iter()
        .filter(|s| s.kind == LOAD)
        .find(|s| (s.address..s.address.saturating_add(s.in_file)).contains(&address))
        .map(|s| address - s.address + s.offset)
        .ok_or("the file is damaged (its strings are nowhere)")?;
    let string = |value: usize| -> Result<String, String> {
        let string = text(b, strings.saturating_add(value))?;
        Ok(String::from_utf8_lossy(string).into_owned())
    };
    let needed = entries.iter().filter(|(tag, _)| *tag == NEEDED);
    let directories = match first(RUNPATH).or(first(RPATH)) {
        Some(value) => string(value)?,
        None => String::new(),
    };
    Ok(Some(Loads {
        libraries: needed.map(|(_, v)| string(*v)).collect::<Result<_, _>>()?,
        directories: directories
            .split(':')
            .filter(|d| !d.is_empty())
            .map(str::to_owned)
            .collect(),
        runs: segments.iter().any(|s| s.kind == INTERPRETER),
    }))
}

fn relocate_with(
    old: &[u8],
    recipe: &Recipe,
    without_note: bool,
) -> Result<Option<Vec<u8>>, String> {
    // 64 bits, little endian, a program or a library: the rest is data of a
    // cross-compiler.
    if old.len() < 64 || old[4] != 2 || old[5] != 1 || !matches!(old[7], 0 | 3) {
        return Ok(None);
    }
    let (kind, machine) = (u16(old, 16)?, u16(old, 18)?);
    if !matches!(kind, 2 | 3) || !matches!(machine, 62 | 183) || u16(old, 54)? != 56 {
        return Ok(None);
    }
    let table = at(u64(old, 32)?)?;
    let count = usize::from(u16(old, 56)?);
    let mut segments = (0..count)
        .map(|i| Segment::read(old, table + 56 * i))
        .collect::<Result<Vec<_>, _>>()?;
    let first = |kind: u32| segments.iter().find(|s| s.kind == kind).copied();
    let (Some(dynamic), interpreter) = (first(DYNAMIC), first(INTERPRETER)) else {
        return Ok(None);
    };
    let mut entries = Vec::new();
    for i in 0..dynamic.in_file / 16 {
        let position = dynamic.offset + 16 * i;
        let tag = u64(old, position)?;
        if tag == 0 {
            break;
        }
        entries.push(Entry {
            tag,
            value: u64(old, position + 8)?,
            position,
        });
    }
    let entry = |tag: u64| entries.iter().find(|e| e.tag == tag).copied();
    // Guile's compiled files have the form of a library, and no table of strings.
    let (Some(strings), Some(size)) = (entry(STRINGS), entry(STRINGS_SIZE)) else {
        return Ok(None);
    };
    let (strings_address, size) = (at(strings.value)?, at(size.value)?);
    let strings_at = segments
        .iter()
        .find(|s| {
            s.kind == LOAD
                && (s.address..s.address.saturating_add(s.in_file)).contains(&strings_address)
        })
        .map(|s| strings_address - s.address + s.offset)
        .ok_or("the file is damaged (its strings are nowhere)")?;
    let strings_end = strings_at
        .checked_add(size)
        .filter(|end| *end <= old.len())
        .ok_or("the file is damaged (its strings are cut short)")?;

    if entry(RPATH).is_some() && entry(RUNPATH).is_some() {
        return Err("it has two lists of library directories".to_owned());
    }
    let paths = entry(RUNPATH).or(entry(RPATH));
    let old_paths = match paths {
        Some(paths) => Some((
            at(paths.value)?,
            text(&old[..strings_end], strings_at + at(paths.value)?)?,
        )),
        None => None,
    };
    let old_interpreter = match interpreter {
        Some(i) => Some(text(
            old.get(..i.offset.saturating_add(i.in_file))
                .ok_or("the file is damaged (cut short)")?,
            i.offset,
        )?),
        None => None,
    };
    let concerned = |path: &[u8]| path.starts_with(b"@@HOMEBREW_") || recipe.is_built(path);
    if !old_interpreter.is_some_and(concerned)
        && !old_paths.is_some_and(|(_, p)| p.split(|c| *c == b':').any(concerned))
    {
        return Ok(None);
    }

    let mut new = old.to_vec();
    // The directories of libraries: in place when they fit, else (`longer`) elsewhere.
    let mut longer = None;
    if let (Some((value, before)), Some(paths)) = (old_paths, paths) {
        let after = directories(before, recipe);
        let start = strings_at + value;
        // Homebrew leaves an old, longer list crossed out with `X` after this one.
        let mut end = start + before.len() + 1;
        while end < strings_end && old[end] == b'X' {
            end += 1;
        }
        let crossed = end > start + before.len() + 1 && old.get(end) == Some(&0);
        // All of it: an `X` left at the end would be one more letter of the last directory.
        let room = if crossed { end - start } else { before.len() };
        // Another entry may use the end of the same string.
        let shared = entries.iter().any(|e| {
            NAMING.contains(&e.tag) && at(e.value).is_ok_and(|v| v > value && v <= value + room)
        });
        if after == before {
        } else if after.len() <= room && !shared {
            let mut padded = after;
            padded.resize(room, 0);
            write(&mut new, start, &padded)?;
        } else {
            longer = Some(after);
        }
        // A `RUNPATH` does not serve the libraries of its libraries.
        write(&mut new, paths.position, &RPATH.to_le_bytes())?;
    }
    let mut longer_interpreter = None;
    if let (Some(before), Some(segment)) = (old_interpreter, interpreter)
        && concerned(before)
    {
        let mut after = format!("{}/lib/ld.so", recipe.prefix).into_bytes();
        if after.len() < segment.in_file {
            after.resize(segment.in_file, 0);
            write(&mut new, segment.offset, &after)?;
        } else {
            after.push(0);
            longer_interpreter = Some(after);
        }
    }
    if longer.is_none() && longer_interpreter.is_none() {
        return Ok(Some(new));
    }

    // A new segment, at the end of the file and after all the others in memory.
    let loaded = || segments.iter().filter(|s| s.kind == LOAD);
    let page = if machine == 183 { 0x1_0000 } else { 0x1000 };
    let align = loaded().map(|s| s.align).fold(page, usize::max);
    let end = loaded()
        .map(|s| s.address.saturating_add(s.in_memory))
        .max()
        .unwrap_or_default();
    let bias = loaded()
        .next()
        .and_then(|s| s.address.checked_sub(s.offset))
        .ok_or("its first segment cannot be read")?;
    // Homebrew's rule: the note of the processor's features, else the first.
    let property = segments.iter().position(|s| s.kind == PROPERTY);
    let victim = segments
        .iter()
        .position(|s| s.kind == NOTE && property.is_some_and(|p| segments[p].offset == s.offset))
        .or_else(|| segments.iter().position(|s| s.kind == NOTE))
        .or(property)
        .filter(|_| !without_note);

    let mut added = Vec::new();
    if victim.is_none() {
        added.resize(56 * (count + 1), 0);
    }
    let strings_in = added.len();
    if let Some(paths) = &longer {
        added.extend_from_slice(&old[strings_at..strings_end]);
        added.extend_from_slice(paths);
        added.push(0);
        added.resize(up(added.len(), 8), 0);
    }
    let interpreter_in = added.len();
    if let Some(path) = &longer_interpreter {
        added.extend_from_slice(path);
    }
    let (address, offset) = match victim {
        Some(_) => (up(end, align), up(new.len(), align)),
        // Older kernels find the table from its position in the file.
        None => {
            let address = up(end.max(new.len() + bias), align);
            (address, address - bias)
        }
    };
    new.resize(offset, 0);
    new.extend_from_slice(&added);
    if let Some(victim) = victim {
        segments.remove(victim);
    }
    let last = segments
        .iter()
        .rposition(|s| s.kind == LOAD)
        .map_or(0, |i| i + 1);
    segments.insert(
        last,
        Segment {
            kind: LOAD,
            flags: 4,
            offset,
            address,
            physical: address,
            in_file: added.len(),
            in_memory: added.len(),
            align,
        },
    );

    let sections = (at(u64(old, 40)?)?, usize::from(u16(old, 60)?));
    if let Some(paths) = &longer {
        let total = size + paths.len() + 1;
        for entry in &entries {
            let value = match entry.tag {
                STRINGS => address + strings_in,
                STRINGS_SIZE => total,
                RPATH | RUNPATH => size,
                _ => continue,
            };
            write(&mut new, entry.position + 8, &(value as u64).to_le_bytes())?;
        }
        let place = (address + strings_in, offset + strings_in, total);
        section(&mut new, sections, 3, strings_address, place)?;
    }
    if let Some(path) = &longer_interpreter
        && let Some(segment) = segments.iter_mut().find(|s| s.kind == INTERPRETER)
    {
        let place = (
            address + interpreter_in,
            offset + interpreter_in,
            path.len(),
        );
        section(&mut new, sections, 1, segment.address, place)?;
        (segment.address, segment.offset, segment.in_file) = place;
        segment.physical = segment.address;
        segment.in_memory = segment.in_file;
    }
    let mut table = table;
    if victim.is_none() {
        table = offset;
        write(&mut new, 32, &(offset as u64).to_le_bytes())?;
        let count = u16::try_from(segments.len()).map_err(|_| "it has too many segments")?;
        write(&mut new, 56, &count.to_le_bytes())?;
        let size = 56 * segments.len();
        if let Some(own) = segments.iter_mut().find(|s| s.kind == TABLE) {
            (own.offset, own.address, own.physical) = (offset, address, address);
            (own.in_file, own.in_memory) = (size, size);
        }
    }
    for (i, segment) in segments.iter().enumerate() {
        segment.write(&mut new, table + 56 * i)?;
    }
    Ok(Some(new))
}

/// The section of `kind` loaded at `address` is now at `place` (address, offset,
/// size): for the tools that read sections.
fn section(
    b: &mut [u8],
    (table, count): (usize, usize),
    kind: u32,
    address: usize,
    place: (usize, usize, usize),
) -> Result<(), String> {
    for i in 0..count {
        let header = table + 64 * i;
        if u32(b, header + 4)? == kind
            && u64(b, header + 8)? & 2 != 0
            && u64(b, header + 16)? == address as u64
        {
            write(b, header + 16, &(place.0 as u64).to_le_bytes())?;
            write(b, header + 24, &(place.1 as u64).to_le_bytes())?;
            write(b, header + 32, &(place.2 as u64).to_le_bytes())?;
        }
    }
    Ok(())
}

/// The directories where a program finds its libraries: those of the prefix and its
/// own, and always the shared one.
fn directories(before: &[u8], recipe: &Recipe) -> Vec<u8> {
    let shared = format!("{}/lib", recipe.prefix).into_bytes();
    let mut kept: Vec<Vec<u8>> = before
        .split(|c| *c == b':')
        .map(|path| recipe.loaded(path))
        .filter(|path| path.starts_with(recipe.prefix.as_bytes()) || path.starts_with(b"$ORIGIN"))
        .collect();
    if !kept.contains(&shared) {
        kept.push(shared);
    }
    if recipe.name != "gcc" && !recipe.name.starts_with("gcc@") {
        for path in &mut kept {
            // `lib/gcc/15`: the compiler that built it, not the one that is there.
            let digits = path.iter().rev().take_while(|c| c.is_ascii_digit()).count();
            let start = path.len() - digits;
            if digits > 0 && path[..start].ends_with(b"lib/gcc/") {
                path.truncate(start);
                path.extend_from_slice(b"current");
            }
        }
    }
    kept.join(&b':')
}

#[cfg(test)]
mod tests {
    #[cfg(target_os = "linux")]
    use std::{fs, path::Path, process::Command};

    use super::*;
    use crate::relocate::tests::recipe;

    const BUILT: &str = "/home/linuxbrew/.linuxbrew";

    #[test]
    fn directories_follow_the_rules_of_homebrew() {
        let mut recipe = recipe("/p", BUILT, false);
        let list = b"@@HOMEBREW_PREFIX@@/Cellar/jq/1/lib::/tmp/build:$ORIGIN/../lib:/home/linuxbrew/.linuxbrew/opt/z/lib:@@HOMEBREW_PREFIX@@/opt/gcc/lib/gcc/15";
        assert_eq!(
            String::from_utf8(directories(list, &recipe)).unwrap(),
            "/p/Cellar/jq/1/lib:$ORIGIN/../lib:/p/opt/z/lib:/p/opt/gcc/lib/gcc/current:/p/lib"
        );
        recipe.name = "gcc@15".to_owned();
        assert!(directories(list, &recipe).ends_with(b"/gcc/15:/p/lib"));
    }

    #[test]
    fn what_is_not_a_program_is_left_alone() {
        let recipe = recipe("/p", BUILT, false);
        assert_eq!(relocate(b"\x7fELF", &recipe), Ok(None));
        let mut cut = vec![0u8; 64];
        cut[..8].copy_from_slice(b"\x7fELF\x02\x01\x01\0");
        cut[16] = 3;
        cut[18] = 62;
        cut[54] = 56;
        cut[56] = 4;
        assert!(relocate(&cut, &recipe).is_err());
    }

    /// Programs compiled here, whose library is found only through the paths written.
    #[test]
    #[cfg(target_os = "linux")]
    fn a_program_runs_from_a_prefix_of_any_length() {
        if Command::new("cc").arg("--version").output().is_err() {
            return;
        }
        let dir = ferro_testkit::TempDir::new("elf");
        let system = ["/lib64/ld-linux-x86-64.so.2", "/lib/ld-linux-aarch64.so.1"]
            .into_iter()
            .find(|p| Path::new(p).exists());
        let Some(system) = system else { return };
        let source = dir.path().join("src");
        fs::create_dir_all(&source).unwrap();
        fs::write(source.join("lib.c"), "int answer(void) { return 42; }").unwrap();
        fs::write(
            source.join("main.c"),
            "#include <stdio.h>\nint answer(void);\nint main(void) { printf(\"%d\", answer()); return 0; }",
        )
        .unwrap();
        let cc = |arguments: &[&str]| {
            let status = Command::new("cc")
                .current_dir(&source)
                .args(arguments)
                .status();
            assert!(status.unwrap().success(), "{arguments:?}");
        };
        cc(&["-shared", "-fPIC", "-o", "libanswer.so", "lib.c"]);
        let library = fs::read(source.join("libanswer.so")).unwrap();
        for (label, options) in [("pie", &["-pie", "-fPIE"][..]), ("fixed", &["-no-pie"])] {
            let mut arguments = vec![
                "main.c",
                "-o",
                label,
                "-L.",
                "-lanswer",
                "-Wl,-rpath,@@HOMEBREW_PREFIX@@/opt/answer/lib",
                "-Wl,--dynamic-linker=@@HOMEBREW_PREFIX@@/lib/ld.so",
            ];
            arguments.extend(options);
            cc(&arguments);
            let program = fs::read(source.join(label)).unwrap();
            for length in [0, 40, 200] {
                for without_note in [false, true] {
                    let root = dir
                        .path()
                        .join(format!("{label}{}{without_note}", "x".repeat(length)));
                    fs::create_dir_all(root.join("lib")).unwrap();
                    fs::create_dir_all(root.join("opt/answer/lib")).unwrap();
                    fs::write(root.join("opt/answer/lib/libanswer.so"), &library).unwrap();
                    std::os::unix::fs::symlink(system, root.join("lib/ld.so")).unwrap();
                    let recipe = recipe(root.to_str().unwrap(), BUILT, false);
                    let done = relocate_with(&program, &recipe, without_note)
                        .unwrap()
                        .unwrap();
                    let path = root.join("program");
                    fs::copy(source.join(label), &path).unwrap();
                    fs::write(&path, &done).unwrap();
                    let output = ferro_testkit::output(&path);
                    assert_eq!(
                        String::from_utf8_lossy(&output.stdout),
                        "42",
                        "{label} {length} {without_note}: {}",
                        String::from_utf8_lossy(&output.stderr)
                    );
                    // Nothing more to do, and the same result again.
                    assert_eq!(relocate(&done, &recipe), Ok(None));
                }
            }
            // What it loads is read, on this processor alone.
            let arm = cfg!(target_arch = "aarch64");
            let read = loads(&program, arm).unwrap().unwrap();
            assert!(read.runs && read.libraries.contains(&"libanswer.so".to_owned()));
            assert_eq!(
                read.directories,
                ["@@HOMEBREW_PREFIX@@/opt/answer/lib".to_owned()]
            );
            assert_eq!(loads(&program, !arm), Ok(None));
            // Cut anywhere: an error, never a panic.
            for cut in (0..program.len()).step_by(97) {
                let _ = loads(&program[..cut], arm);
            }
            for cut in (0..program.len()).step_by(97) {
                let _ = relocate(&program[..cut], &recipe("/p", BUILT, false));
            }
        }

        // The list of the bottle, then what Homebrew crossed out: the new list takes this room,
        // and has nothing after it, whatever its length.
        let list = "@@HOMEBREW_PREFIX@@/opt/answer/lib";
        for crossed in [60, 61] {
            let paths = format!("-Wl,-rpath,{list}:{}", "X".repeat(crossed));
            cc(&["main.c", "-o", "crossed", "-L.", "-lanswer", &paths]);
            let mut program = fs::read(source.join("crossed")).unwrap();
            let all = format!("{list}:X");
            let found = program.windows(all.len()).position(|w| w == all.as_bytes());
            program[found.unwrap() + list.len()] = 0;
            for length in 1..80 {
                let recipe = recipe(&format!("/{}", "p".repeat(length)), BUILT, false);
                let done = relocate(&program, &recipe).unwrap().unwrap();
                let read = loads(&done, cfg!(target_arch = "aarch64"));
                let wanted = directories(list.as_bytes(), &recipe);
                let read = read.unwrap().unwrap().directories.join(":");
                assert_eq!(read.as_bytes(), wanted, "{crossed} {length}");
            }
        }
    }
}
