//! Archives built in memory. Headers are written as raw bytes, so that entries a
//! well-behaved tool would never produce (`../escape`, absolute paths) can be made.

use std::io::Write;

/// An entry of an archive.
#[derive(Clone, Debug)]
pub enum Entry {
    File {
        path: String,
        data: Vec<u8>,
        mode: u32,
    },
    Dir(String),
    Symlink {
        path: String,
        target: String,
    },
    /// A hard link (tar only).
    Hardlink {
        path: String,
        target: String,
    },
    /// A named pipe (tar only).
    Fifo(String),
}

impl Entry {
    /// An executable file.
    pub fn bin(path: &str, data: &str) -> Entry {
        Entry::File {
            path: path.to_owned(),
            data: data.as_bytes().to_vec(),
            mode: 0o755,
        }
    }

    /// A regular file.
    pub fn file(path: &str, data: &str) -> Entry {
        Entry::File {
            path: path.to_owned(),
            data: data.as_bytes().to_vec(),
            mode: 0o644,
        }
    }

    pub fn symlink(path: &str, target: &str) -> Entry {
        Entry::Symlink {
            path: path.to_owned(),
            target: target.to_owned(),
        }
    }
}

fn tar_header(path: &str, size: u64, mode: u32, kind: tar::EntryType, link: &str) -> tar::Header {
    let mut header = tar::Header::new_gnu();
    {
        // Written byte for byte: `set_path` would refuse `..`.
        let old = header.as_old_mut();
        old.name[..path.len()].copy_from_slice(path.as_bytes());
        old.linkname[..link.len()].copy_from_slice(link.as_bytes());
    }
    header.set_size(size);
    header.set_mode(mode);
    header.set_mtime(0);
    header.set_entry_type(kind);
    header.set_cksum();
    header
}

fn tar_bytes(entries: &[Entry]) -> Vec<u8> {
    let mut builder = tar::Builder::new(Vec::new());
    for entry in entries {
        let (header, data): (tar::Header, &[u8]) = match entry {
            Entry::File { path, data, mode } => (
                tar_header(path, data.len() as u64, *mode, tar::EntryType::Regular, ""),
                data,
            ),
            Entry::Dir(path) => (
                tar_header(path, 0, 0o755, tar::EntryType::Directory, ""),
                &[],
            ),
            Entry::Symlink { path, target } => (
                tar_header(path, 0, 0o777, tar::EntryType::Symlink, target),
                &[],
            ),
            Entry::Hardlink { path, target } => (
                tar_header(path, 0, 0o644, tar::EntryType::Link, target),
                &[],
            ),
            Entry::Fifo(path) => (tar_header(path, 0, 0o644, tar::EntryType::Fifo, ""), &[]),
        };
        builder.append(&header, data).expect("a tar entry");
    }
    builder.into_inner().expect("a tar archive")
}

/// A `.tar.gz` archive of `entries`.
pub fn tar_gz(entries: &[Entry]) -> Vec<u8> {
    let mut encoder = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
    encoder.write_all(&tar_bytes(entries)).expect("gzip");
    encoder.finish().expect("gzip")
}

/// A `.tar.xz` archive of `entries`.
pub fn tar_xz(entries: &[Entry]) -> Vec<u8> {
    let mut encoder = liblzma::write::XzEncoder::new(Vec::new(), 1);
    encoder.write_all(&tar_bytes(entries)).expect("xz");
    encoder.finish().expect("xz")
}

/// A `.zip` archive of `entries` (files, directories and symbolic links).
pub fn zip(entries: &[Entry]) -> Vec<u8> {
    use zip::write::SimpleFileOptions;
    let mut writer = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
    for entry in entries {
        match entry {
            Entry::File { path, data, mode } => {
                let options = SimpleFileOptions::default().unix_permissions(*mode);
                writer
                    .start_file(path.as_str(), options)
                    .expect("a zip entry");
                writer.write_all(data).expect("zip data");
            }
            Entry::Dir(path) => {
                writer
                    .add_directory(path.as_str(), SimpleFileOptions::default())
                    .expect("a zip directory");
            }
            Entry::Symlink { path, target } => {
                writer
                    .add_symlink(path.as_str(), target.as_str(), SimpleFileOptions::default())
                    .expect("a zip link");
            }
            Entry::Hardlink { .. } | Entry::Fifo(_) => panic!("not a zip entry"),
        }
    }
    writer.finish().expect("a zip archive").into_inner()
}
