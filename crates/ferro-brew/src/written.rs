//! What Homebrew wrote in a package about itself, when it was made: its definition
//! (`.brew/<name>.rb`) and its own bill of materials (`sbom.spdx.json`), which says
//! from which sources it was compiled. Both are about the version that is there, which
//! the catalog no longer has once it is newer.

use std::path::Path;

use serde_json::Value;

use crate::survey::{installed_version, read_json};
use crate::{Prefix, valid_name};

/// The bill of materials of Homebrew, in a package.
const SBOM: &str = "sbom.spdx.json";

/// A file on the network, and its SHA-256.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Remote {
    pub url: String,
    pub sha256: Option<String>,
}

/// What is known of a package from its own files. `None`, or empty: they do not say.
#[derive(Clone, PartialEq, Eq, Debug, Default)]
pub struct Written {
    pub description: Option<String>,
    pub homepage: Option<String>,
    pub license: Option<String>,
    /// What was downloaded to install it, as noted by the Homebrew that installed it.
    pub download: Option<Remote>,
    /// The sources it was compiled from.
    pub source: Option<Remote>,
    /// Changes made to these sources.
    pub patches: Vec<Remote>,
}

/// An address, and a digest if it is one.
fn remote(url: Option<&Value>, sha256: Option<&Value>) -> Option<Remote> {
    let url = url?.as_str().filter(|url| url.contains("://"))?;
    let sha256 = sha256.and_then(Value::as_str);
    let digest = |text: &&str| text.len() == 64 && text.bytes().all(|b| b.is_ascii_hexdigit());
    Some(Remote {
        url: url.to_owned(),
        sha256: sha256.filter(digest).map(str::to_ascii_lowercase),
    })
}

/// The text of a line `  word "text"` of a definition in Ruby: only what is written as
/// it is, without anything to compute.
fn stanza(definition: &str, word: &str) -> Option<String> {
    definition.lines().find_map(|line| {
        let text = line.strip_prefix("  ")?.strip_prefix(word)?;
        let text = text.strip_prefix(" \"")?.trim_end().strip_suffix('"')?;
        (!text.is_empty() && !text.contains(['"', '\\', '#'])).then(|| text.to_owned())
    })
}

/// What the package in `keg` says of itself.
pub fn of_keg(keg: &Path) -> Written {
    let definitions = std::fs::read_dir(keg.join(".brew")).into_iter().flatten();
    let definition = definitions
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| path.extension().is_some_and(|e| e == "rb"))
        .min()
        .and_then(|path| std::fs::read_to_string(path).ok())
        .unwrap_or_default();
    let mut written = Written {
        description: stanza(&definition, "desc"),
        homepage: stanza(&definition, "homepage"),
        license: stanza(&definition, "license"),
        ..Written::default()
    };
    let sbom = read_json(&keg.join(SBOM));
    let packages = sbom.get("packages").and_then(Value::as_array);
    for package in packages.into_iter().flatten() {
        let id = package.get("SPDXID").and_then(Value::as_str);
        let id = id.unwrap_or_default();
        let sum = package
            .get("checksums")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .find(|sum| sum.get("algorithm").and_then(Value::as_str) == Some("SHA256"))
            .and_then(|sum| sum.get("checksumValue"));
        let found = remote(package.get("downloadLocation"), sum);
        if id.starts_with("SPDXRef-Archive-") {
            written.source = found;
            let license = package.get("licenseConcluded").and_then(Value::as_str);
            if let Some(license) = license.filter(|l| !matches!(*l, "NOASSERTION" | "NONE" | "")) {
                written.license = Some(license.to_owned());
            }
        } else if id.starts_with("SPDXRef-Patch-") {
            written.patches.extend(found);
        } else if id.starts_with("SPDXRef-Bottle-") {
            written.download = found;
        }
    }
    written
}

/// What Homebrew kept of the definition of the installed cask `token`. FERRO keeps less
/// of it there.
pub fn of_cask(prefix: &Prefix, token: &str) -> Written {
    let room = prefix.root().join("Caskroom").join(token);
    let saved = valid_name(token).then(|| installed_version(&room, token));
    let Some((_, file)) = saved.flatten() else {
        return Written::default();
    };
    let shown = file.to_string_lossy();
    if shown.ends_with(".rb") {
        let definition = std::fs::read_to_string(&file).unwrap_or_default();
        return Written {
            description: stanza(&definition, "desc"),
            homepage: stanza(&definition, "homepage"),
            ..Written::default()
        };
    }
    if shown.ends_with(".internal.json") {
        return Written::default();
    }
    let saved = read_json(&file);
    let text = |key: &str| {
        let text = saved.get(key).and_then(Value::as_str);
        text.filter(|t| !t.is_empty()).map(str::to_owned)
    };
    // Other files for other systems: it does not say which one was taken.
    let varies = saved.get("variations").and_then(Value::as_object);
    let varies = varies.is_some_and(|all| {
        let mut all = all.values();
        all.any(|one| one.get("url").is_some() || one.get("sha256").is_some())
    });
    Written {
        description: text("desc"),
        homepage: text("homepage"),
        download: remote(saved.get("url"), saved.get("sha256")).filter(|_| !varies),
        ..Written::default()
    }
}

#[cfg(test)]
mod tests {
    use ferro_testkit::TempDir;
    use serde_json::json;

    use super::*;

    #[test]
    fn a_package_says_what_it_was_made_from() {
        let dir = TempDir::new("written");
        let keg = dir.path();
        assert_eq!(of_keg(keg), Written::default());
        std::fs::create_dir(keg.join(".brew")).unwrap();
        let definition = "class Jq < Formula\n  desc \"It says \\\"hello\\\"\"\n  \
                          homepage \"https://jqlang.github.io/jq/\"\n  license \"MIT\"\n  \
                          resource \"x\" do\n    homepage \"https://other.example/\"\n  end\nend\n";
        std::fs::write(keg.join(".brew/jq.rb"), definition).unwrap();
        let written = of_keg(keg);
        assert_eq!(written.description, None);
        assert_eq!(
            written.homepage.as_deref(),
            Some("https://jqlang.github.io/jq/")
        );
        assert_eq!(written.license.as_deref(), Some("MIT"));

        let digest = "AB".repeat(32);
        let sums = json!([{"algorithm": "SHA256", "checksumValue": digest}]);
        let sbom = json!({"packages": [
            {"SPDXID": "SPDXRef-Archive-jq-src", "licenseConcluded": "MIT AND ICU",
             "downloadLocation": "https://example.org/jq.tar.gz", "checksums": sums},
            {"SPDXID": "SPDXRef-Patch-jq-0", "downloadLocation": "https://example.org/a.diff"},
            {"SPDXID": "SPDXRef-Patch-jq-1", "downloadLocation": "NOASSERTION"},
            {"SPDXID": "SPDXRef-Compiler", "downloadLocation": "https://example.org/gcc"},
            {"SPDXID": "SPDXRef-Bottle-jq", "downloadLocation": "https://ghcr.io/jq",
             "checksums": [{"algorithm": "SHA256", "checksumValue": "short"}]},
        ]});
        std::fs::write(keg.join(SBOM), sbom.to_string()).unwrap();
        let written = of_keg(keg);
        assert_eq!(written.license.as_deref(), Some("MIT AND ICU"));
        let source = written.source.unwrap();
        assert_eq!(source.url, "https://example.org/jq.tar.gz");
        assert_eq!(source.sha256, Some("ab".repeat(32)));
        assert_eq!(written.patches.len(), 1);
        assert_eq!(written.download.unwrap().sha256, None);

        // Damaged: as if it were not there.
        std::fs::write(keg.join(SBOM), "{").unwrap();
        assert_eq!(of_keg(keg).license.as_deref(), Some("MIT"));
    }

    #[test]
    fn a_cask_says_what_was_downloaded() {
        let dir = TempDir::new("written-cask");
        let prefix = Prefix::new(dir.path());
        assert_eq!(of_cask(&prefix, "zed"), Written::default());
        let casks = dir
            .path()
            .join("Caskroom/zed/.metadata/1.0/20261223000000.000/Casks");
        std::fs::create_dir_all(&casks).unwrap();
        let mut saved = json!({"homepage": "https://zed.dev/", "url": "https://zed.dev/1.dmg",
            "sha256": "ab".repeat(32), "variations": {"tahoe": {"caveats": "x"}}});
        std::fs::write(casks.join("zed.json"), saved.to_string()).unwrap();
        let written = of_cask(&prefix, "zed");
        assert_eq!(written.homepage.as_deref(), Some("https://zed.dev/"));
        assert_eq!(written.download.unwrap().sha256, Some("ab".repeat(32)));
        // One file for Apple's processors, another for Intel's.
        saved["variations"]["tahoe"]["url"] = json!("https://zed.dev/intel.dmg");
        std::fs::write(casks.join("zed.json"), saved.to_string()).unwrap();
        assert_eq!(of_cask(&prefix, "zed").download, None);
    }
}
