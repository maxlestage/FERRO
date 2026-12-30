//! What is large beside what is read of an archive, and what nothing counted.

use std::fs;

use ferro_testkit::{Entry, TempDir, tar_gz};

use super::*;

const MB: usize = 1024 * 1024;

fn big(path: &str) -> Entry {
    Entry::File {
        path: path.to_owned(),
        data: vec![7; 5 * MB],
        mode: 0o755,
    }
}

fn unpacked(entries: &[Entry], options: &Options) -> (TempDir, Result<Summary, ArchiveError>) {
    let dir = TempDir::new("large");
    let archive = dir.path().join("archive");
    fs::write(&archive, tar_gz(entries)).unwrap();
    let out = dir.path().join("out");
    let result = extract(&archive, ArchiveFormat::TarGz, &out, options);
    (dir, result)
}

/// An application of a Mac in a `.tar.gz`, with a program of 5 MB: it is listed before
/// `/usr/bin/tar` extracts it.
#[test]
fn a_tar_with_a_large_file_is_listed() {
    let entries = [
        big("Tool.app/Contents/MacOS/tool"),
        Entry::file("README", "x"),
    ];
    let dir = TempDir::new("large-list");
    let archive = dir.path().join("archive");
    fs::write(&archive, tar_gz(&entries)).unwrap();
    let listed = list_tar(decompress(&archive, Compression::Gzip).unwrap());
    assert_eq!(listed.map_err(|e| e.to_string()).unwrap().len(), 2);
}

/// `strip_components = 1` leaves out what is beside the directory of the program.
#[test]
fn a_large_file_that_is_left_out_does_not_matter() {
    let entries = [big("CHANGELOG"), Entry::bin("tool-1.0/tool", "x")];
    let options = Options {
        strip_components: 1,
        ..Options::default()
    };
    let (dir, result) = unpacked(&entries, &options);
    result.map_err(|e| e.to_string()).unwrap();
    assert!(dir.path().join("out/tool").is_file());
}

/// The directories that an entry implies are counted by nobody.
#[test]
fn the_directories_that_are_implied_are_limited_too() {
    let deep = "d/".repeat(400);
    let encoder = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::best());
    let mut builder = tar::Builder::new(encoder);
    for n in 0..50 {
        let mut header = tar::Header::new_gnu();
        header.set_size(0);
        header.set_mode(0o644);
        let name = format!("{n}/{deep}f");
        builder.append_data(&mut header, name, io::empty()).unwrap();
    }
    let archive = builder.into_inner().unwrap().finish().unwrap();
    let size = archive.len();
    let options = Options {
        limits: Limits {
            max_entries: 100,
            max_bytes: 1000,
        },
        ..Options::default()
    };
    let dir = TempDir::new("deep");
    let out = dir.path().join("out");
    fs::write(dir.path().join("archive"), archive).unwrap();
    let result = extract(
        &dir.path().join("archive"),
        ArchiveFormat::TarGz,
        &out,
        &options,
    );
    let mut made = 0;
    let mut left = vec![dir.path().join("out")];
    while let Some(directory) = left.pop() {
        for entry in fs::read_dir(directory).unwrap().flatten() {
            made += 1;
            if entry.path().is_dir() {
                left.push(entry.path());
            }
        }
    }
    assert!(
        made <= 100,
        "{size} bytes, 50 entries for a limit of 100: {made} files and directories made, {result:?}"
    );
}
