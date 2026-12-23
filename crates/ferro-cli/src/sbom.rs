//! `ferro sbom`.

use std::io::{Error as IoError, ErrorKind};
use std::path::Path;

use ferro_core::homebrew::fs::write_atomically;
use ferro_core::{Error, Ferro, SbomFormat, is_sbom};
use serde_json::json;

use crate::output::{self, Output};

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

/// Writes the bill of materials to `file`, over a former one only, or shows it.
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
    match file.filter(|file| file.as_os_str() != "-") {
        // JSON, asked for or not.
        None => output::say(sbom.text.trim_end()),
        Some(file) => {
            let failed = |source| Error::Io {
                action: "write",
                path: file.display().to_string(),
                source,
            };
            match std::fs::read(file) {
                Ok(there) if !is_sbom(&there) => {
                    return Err(failed(IoError::new(
                        ErrorKind::AlreadyExists,
                        "it is there already, and is no SBOM of FERRO",
                    )));
                }
                Err(error) if error.kind() != ErrorKind::NotFound => return Err(failed(error)),
                _ => {}
            }
            write_atomically(file, sbom.text.as_bytes())?;
            let count = match sbom.packages {
                1 => "1 package".to_owned(),
                n => format!("{n} packages"),
            };
            out.done(
                &file.display().to_string(),
                &format!("written ({title}, {count})"),
            );
            out.json_only(&json!({
                "file": file,
                "format": title,
                "packages": sbom.packages,
                "addresses_left_out": sbom.withheld,
            }));
        }
    }
    if !sbom.withheld.is_empty() {
        out.hint(&format!(
            "Addresses that are not public were left out: {}.",
            sbom.withheld.join(", ")
        ));
    }
    if let Some(prefix) = &sbom.passed_over {
        out.hint(&format!(
            "The packages of the Homebrew in {} are not in it: FERRO does not take care of them \
             (`ferro config set homebrew.prefix {}`).",
            prefix.display(),
            prefix.display()
        ));
    }
    Ok(())
}
