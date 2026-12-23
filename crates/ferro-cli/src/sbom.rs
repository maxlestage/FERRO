//! `ferro sbom`.

use std::io::{Error as IoError, ErrorKind, Write};
use std::os::unix::fs::FileTypeExt;
use std::path::{Path, PathBuf};

use ferro_core::homebrew::fs::write_atomically;
use ferro_core::{Error, Ferro, SbomFormat, is_sbom};
use serde_json::json;

use crate::output::Output;

#[derive(Debug, Clone, Copy, PartialEq, Eq, clap::ValueEnum)]
pub enum Format {
    /// SPDX 2.3
    Spdx,
    /// CycloneDX 1.6
    Cyclonedx,
}

/// The date to write instead of now, for a file that can be made again identical: see
/// reproducible-builds.org/specs/source-date-epoch.
fn date() -> Result<Option<i64>, Error> {
    let Some(text) = std::env::var_os("SOURCE_DATE_EPOCH").filter(|text| !text.is_empty()) else {
        return Ok(None);
    };
    let text = text.to_string_lossy();
    let date = text.parse();
    date.map(Some)
        .map_err(|_| Error::SourceDate(text.into_owned()))
}

/// Writes all of `text`. Whoever reads it may stop before the end: that is no error, but
/// a document cut short for another reason is.
fn deliver(mut to: impl Write, text: &str) -> std::io::Result<()> {
    match to.write_all(text.as_bytes()).and_then(|()| to.flush()) {
        Err(error) if error.kind() != ErrorKind::BrokenPipe => Err(error),
        _ => Ok(()),
    }
}

/// Writes `text` where `file` leads: over a former bill of materials only, in one step;
/// straight into what is no file (a pipe, `>(gzip > x.gz)`).
fn save(file: &Path, text: &str) -> Result<(), Error> {
    let failed = |source| Error::Io {
        action: "write",
        path: file.display().to_string(),
        source,
    };
    let refused = |kind, why| Err(failed(IoError::new(kind, why)));
    let meta = match std::fs::metadata(file) {
        Err(error) if error.kind() == ErrorKind::NotFound => {
            if file.symlink_metadata().is_ok() {
                return refused(ErrorKind::NotFound, "it is a link to a file that is gone");
            }
            return Ok(write_atomically(file, text.as_bytes())?);
        }
        meta => meta.map_err(failed)?,
    };
    let kind = meta.file_type();
    if kind.is_fifo() || kind.is_char_device() {
        let pipe = std::fs::OpenOptions::new().write(true).open(file);
        return pipe.and_then(|pipe| deliver(pipe, text)).map_err(failed);
    }
    if !kind.is_file() {
        return refused(ErrorKind::InvalidInput, "it is not a file");
    }
    // What a link leads to is what is read, and what is replaced.
    let real = file.canonicalize().map_err(failed)?;
    if !is_sbom(&std::fs::read(&real).map_err(failed)?) {
        let why = "it is there already, and is no SBOM of FERRO";
        return refused(ErrorKind::AlreadyExists, why);
    }
    Ok(write_atomically(&real, text.as_bytes())?)
}

/// Writes the bill of materials to `file`, or shows it.
pub fn run(
    ferro: &Ferro,
    packages: &[String],
    format: Format,
    file: Option<&Path>,
    out: &Output,
) -> Result<(), Error> {
    let (format, title) = match format {
        Format::Spdx => (SbomFormat::Spdx, "SPDX 2.3"),
        Format::Cyclonedx => (SbomFormat::CycloneDx, "CycloneDX 1.6"),
    };
    let sbom = ferro.sbom(packages, format, date()?)?;
    let shown = ["-", "/dev/stdout", "/dev/fd/1"].map(Path::new);
    match file.filter(|file| !shown.contains(file)) {
        // JSON, asked for or not.
        None => deliver(std::io::stdout().lock(), &sbom.text).map_err(|source| Error::Io {
            action: "write",
            path: "the result".to_owned(),
            source,
        })?,
        Some(file) => {
            save(file, &sbom.text)?;
            let count = match sbom.packages {
                1 => "1 package".to_owned(),
                n => format!("{n} packages"),
            };
            let name = file.display().to_string();
            out.done(&name, &format!("written ({title}, {count})"));
            out.json_only(&json!({
                "file": name,
                "format": title,
                "packages": sbom.packages,
                "addresses_left_out": sbom.withheld,
                "homebrew_left_out": left_out(&sbom.passed_over),
            }));
        }
    }
    if !sbom.withheld.is_empty() {
        out.hint(&format!(
            "Addresses that are not public, and what names you, were left out: {}.",
            sbom.withheld.join(", ")
        ));
    }
    hint_left_out(&sbom.passed_over, out);
    Ok(())
}

/// The Homebrews whose packages are not shown, and why, as JSON.
pub fn left_out(passed_over: &[(PathBuf, String)]) -> serde_json::Value {
    let one = |(path, why): &(PathBuf, String)| json!({ "path": path.display().to_string(), "reason": why });
    passed_over.iter().map(one).collect()
}

/// The same, in words.
pub fn hint_left_out(passed_over: &[(PathBuf, String)], out: &Output) {
    for (path, why) in passed_over {
        out.hint(&format!(
            "The packages of the Homebrew in {} are not in it: {why}.",
            path.display()
        ));
    }
}
