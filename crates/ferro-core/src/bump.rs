//! `ferro formula bump`: a formula brought to the latest release of its project.
//! The latest release is the one GitHub's `releases/latest` leads to (pre-releases
//! never are); its version replaces the old one in the formula and in the addresses
//! of its artifacts, each artifact is downloaded and its SHA-256 recomputed, and the
//! new formula is checked before it is written. Nothing is written when any
//! artifact cannot be downloaded: the formula stays as it was.
//!
//! The CI runs it on the official registry every week (`.github/workflows/catalog.yml`).

use std::collections::HashMap;
use std::path::Path;

use ferro_model::parse_version;
use serde::Serialize;

use crate::{Error, Ferro};

/// What became of a formula.
#[derive(Clone, PartialEq, Eq, Debug, Serialize)]
pub struct Bump {
    pub name: String,
    pub from: String,
    /// The latest version found (the same as `from` when up to date).
    pub to: Option<String>,
    /// `updated`, `available` (with `--check`), `current` or `skipped`.
    pub status: &'static str,
    /// Why it was skipped.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    /// How many artifacts were downloaded and their SHA-256 recomputed.
    pub artifacts: usize,
}

/// The version a release tag names: from its first digit (`v1.2.3`, `jq-1.8.1`,
/// `bun-v1.3.0`, `@biomejs/biome@2.3.1`).
pub fn tag_version(tag: &str) -> Option<String> {
    let start = tag.find(|c: char| c.is_ascii_digit())?;
    let version = &tag[start..];
    parse_version(version).ok().map(|_| version.to_owned())
}

/// `owner/name` of a GitHub repository address.
fn github_repository(address: &str) -> Option<String> {
    let rest = address
        .strip_prefix("https://github.com/")?
        .trim_end_matches('/')
        .trim_end_matches(".git");
    let mut parts = rest.split('/');
    let (owner, name) = (parts.next()?, parts.next()?);
    (!owner.is_empty() && !name.is_empty() && parts.next().is_none())
        .then(|| format!("{owner}/{name}"))
}

fn percent_decode(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%'
            && i + 2 < bytes.len()
            && let Ok(byte) = u8::from_str_radix(&text[i + 1..i + 3], 16)
        {
            out.push(byte);
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// The value of a `key = "value"` line, if it is one.
fn string_value<'a>(line: &'a str, key: &str) -> Option<&'a str> {
    let rest = line.trim_start().strip_prefix(key)?.trim_start();
    let rest = rest.strip_prefix('=')?.trim();
    rest.strip_prefix('"')?.strip_suffix('"')
}

impl Ferro {
    /// Brings the formula in `file` to the latest release of its project (or to
    /// `wanted`). `github` is where GitHub is (`https://github.com`). With `check`,
    /// only says whether a newer release exists.
    pub fn formula_bump(
        &self,
        file: &Path,
        wanted: Option<&str>,
        check: bool,
        github: &str,
    ) -> Result<Bump, Error> {
        let text = std::fs::read_to_string(file).map_err(|source| Error::Io {
            action: "read",
            path: file.display().to_string(),
            source,
        })?;
        let formula = ferro_formula::parse(&text, &file.display().to_string())?;
        let name = formula.package.name.as_str().to_owned();
        let old = formula.package.version.clone();
        let skipped = |reason: String| Bump {
            name: name.clone(),
            from: old.clone(),
            to: None,
            status: "skipped",
            reason: Some(reason),
            artifacts: 0,
        };

        // The latest release.
        let new = match wanted {
            Some(version) => version.to_owned(),
            None => {
                let Some(repository) = formula
                    .package
                    .repository
                    .as_deref()
                    .and_then(github_repository)
                else {
                    return Ok(skipped(
                        "its repository is not on GitHub: its releases cannot be followed"
                            .to_owned(),
                    ));
                };
                let latest = format!(
                    "{}/{repository}/releases/latest",
                    github.trim_end_matches('/')
                );
                let page = match self.downloader()?.resolve(&latest) {
                    Ok(page) => page,
                    Err(error) => return Ok(skipped(format!("no latest release: {error}"))),
                };
                let tag = page
                    .split(['?', '#'])
                    .next()
                    .and_then(|p| p.split_once("/releases/tag/"))
                    .map(|(_, tag)| percent_decode(tag));
                match tag.as_deref().and_then(tag_version) {
                    Some(version) => version,
                    None => {
                        return Ok(skipped(format!(
                            "its latest release ({}) names no version",
                            tag.unwrap_or(page)
                        )));
                    }
                }
            }
        };
        let (Ok(old_parsed), Ok(new_parsed)) = (parse_version(&old), parse_version(&new)) else {
            return Ok(skipped(format!("`{old}` or `{new}` is not a version")));
        };
        if new_parsed <= old_parsed && wanted.is_none() {
            return Ok(Bump {
                to: Some(old.clone()),
                status: "current",
                ..skipped(String::new())
            }
            .without_reason());
        }
        if check {
            return Ok(Bump {
                to: Some(new),
                status: "available",
                ..skipped(String::new())
            }
            .without_reason());
        }

        // The formula rewritten: its version, then each artifact and its SHA-256.
        let downloader = self.downloader()?;
        let mut digests: HashMap<String, String> = HashMap::new();
        let mut lines: Vec<String> = Vec::new();
        let mut in_package = false;
        let mut pending: Option<String> = None;
        for line in text.lines() {
            let trimmed = line.trim();
            if trimmed.starts_with('[') {
                in_package = trimmed == "[package]";
                if let Some(url) = pending.take() {
                    return Ok(skipped(format!("{url} has no sha256 line after it")));
                }
            }
            if in_package && string_value(line, "version").is_some() {
                lines.push(line.replacen(&format!("\"{old}\""), &format!("\"{new}\""), 1));
                continue;
            }
            if let Some(url) = string_value(line, "url") {
                let moved = url.replace(&old, &new);
                if !digests.contains_key(&moved) {
                    let target = self
                        .paths
                        .tmp()
                        .join(format!("bump-{name}-{}", digests.len()));
                    let downloaded = match downloader.download(&moved, &target, &mut |_, _| {}) {
                        Ok(downloaded) => downloaded,
                        Err(error) => {
                            let _ = std::fs::remove_file(&target);
                            return Ok(skipped(format!("{new}: {error}")));
                        }
                    };
                    let _ = std::fs::remove_file(&target);
                    digests.insert(moved.clone(), downloaded.sha256.to_string());
                }
                lines.push(line.replace(url, &moved));
                pending = Some(moved);
                continue;
            }
            if string_value(line, "sha256").is_some()
                && let Some(url) = pending.take()
            {
                let old_digest = string_value(line, "sha256").unwrap_or_default();
                lines.push(line.replace(old_digest, &digests[&url]));
                continue;
            }
            if let Some(attestation) = string_value(line, "attestation") {
                lines.push(line.replace(attestation, &attestation.replace(&old, &new)));
                continue;
            }
            lines.push(line.to_owned());
        }
        let mut rewritten = lines.join("\n");
        if text.ends_with('\n') {
            rewritten.push('\n');
        }
        let checked = ferro_formula::parse(&rewritten, &file.display().to_string())?;
        if checked.package.version != new {
            return Ok(skipped(format!(
                "its version line could not be changed to {new}"
            )));
        }
        std::fs::write(file, rewritten).map_err(|source| Error::Io {
            action: "write",
            path: file.display().to_string(),
            source,
        })?;
        Ok(Bump {
            name,
            from: old,
            to: Some(new),
            status: "updated",
            reason: None,
            artifacts: digests.len(),
        })
    }
}

impl Bump {
    fn without_reason(mut self) -> Bump {
        self.reason = None;
        self
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_tag_names_a_version() {
        assert_eq!(tag_version("v1.2.3").as_deref(), Some("1.2.3"));
        assert_eq!(tag_version("jq-1.8.1").as_deref(), Some("1.8.1"));
        assert_eq!(tag_version("bun-v1.3.0").as_deref(), Some("1.3.0"));
        assert_eq!(
            tag_version("@biomejs/biome@2.3.1").as_deref(),
            Some("2.3.1")
        );
        assert_eq!(tag_version("16.0.0").as_deref(), Some("16.0.0"));
        assert_eq!(tag_version("latest"), None);
        assert_eq!(tag_version("v1.2.3.4.5"), None);
    }

    #[test]
    fn only_github_repositories_are_followed() {
        assert_eq!(
            github_repository("https://github.com/BurntSushi/ripgrep").as_deref(),
            Some("BurntSushi/ripgrep")
        );
        assert_eq!(
            github_repository("https://github.com/a/b.git/").as_deref(),
            Some("a/b")
        );
        assert_eq!(github_repository("https://gitlab.com/a/b"), None);
        assert_eq!(github_repository("https://github.com/a"), None);
        assert_eq!(
            percent_decode("%40biomejs%2Fbiome%402.3.1"),
            "@biomejs/biome@2.3.1"
        );
    }
}
