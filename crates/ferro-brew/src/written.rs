//! What Homebrew wrote in a package about itself, when it was made: its definition
//! (`.brew/<name>.rb`) and its own bill of materials (`sbom.spdx.json`), which says
//! from which sources it was compiled. Both are about the version that is there, which
//! the catalog no longer has once it is newer.

mod definition;

use std::path::Path;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use self::definition::{Definition, describe};
use crate::survey::{installed_version, read_json};
use crate::{Prefix, Receipt, valid_name};

/// The bill of materials of Homebrew, in a package.
const SBOM: &str = "sbom.spdx.json";

/// What was taken of a repository, when a download is not a file but one of these.
#[derive(Clone, PartialEq, Eq, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Vcs {
    /// `git`, `svn`, `hg` or `bzr`.
    pub tool: String,
    pub revision: Option<String>,
    pub tag: Option<String>,
    pub branch: Option<String>,
    /// The only part of it that was taken.
    pub path: Option<String>,
}

/// A file on the network, and its SHA-256; or a repository.
#[derive(Clone, PartialEq, Eq, Debug, Default)]
pub struct Remote {
    pub url: String,
    pub sha256: Option<String>,
    pub vcs: Option<Vcs>,
}

impl Remote {
    pub fn new(url: &str) -> Remote {
        Remote {
            url: url.to_owned(),
            ..Remote::default()
        }
    }

    /// Its whole address: that of a repository as SPDX writes it,
    /// `git+https://example.org/x.git@<revision>#<path>`.
    pub fn address(&self) -> String {
        let Some(vcs) = &self.vcs else {
            return self.url.clone();
        };
        let mut address = format!("{}+{}", vcs.tool, self.url);
        let branch = vcs.branch.as_ref().map(|name| match vcs.tool.as_str() {
            "git" => format!("refs/heads/{name}"),
            _ => name.clone(),
        });
        if let Some(at) = vcs
            .revision
            .as_ref()
            .or(vcs.tag.as_ref())
            .or(branch.as_ref())
        {
            address.push('@');
            address.push_str(&escaped(at));
        }
        if let Some(path) = &vcs.path {
            address.push('#');
            address.push_str(&escaped(path));
        }
        address
    }
}

/// A part of an address, with what would end it before its time encoded.
fn escaped(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for byte in text.bytes() {
        if byte.is_ascii_alphanumeric() || b"-._~/".contains(&byte) {
            out.push(char::from(byte));
        } else {
            out.push_str(&format!("%{byte:02X}"));
        }
    }
    out
}

/// Where a patch is.
#[derive(Clone, PartialEq, Eq, Debug)]
pub enum Origin {
    Address(Remote),
    /// A file beside the definition, in the source it comes from.
    File(String),
    /// In the definition itself.
    Inside,
    /// Known to exist, and nothing more.
    Unnamed,
}

/// A change made to the sources.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Patch {
    pub origin: Origin,
    /// `backport`, `cherry-pick` or `unofficial`, as its definition says: the words of
    /// CycloneDX.
    pub kind: Option<&'static str>,
    /// What it corrects: `CVE-2026-7598`, the address of a report.
    pub resolves: Vec<String>,
    /// `false`: on some systems, or with some options; whether it was here is not known.
    pub always: bool,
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
    /// Changes made to these sources. Homebrew lists only those that have an address.
    pub patches: Vec<Patch>,
    /// The names of the other sources its definition takes, which Homebrew does not list.
    pub resources: Vec<String>,
    /// Its definition is there: without it, there may be other patches and sources.
    pub defined: bool,
}

/// A SHA-256, if it is one.
fn digest(text: &str) -> Option<String> {
    let is = text.len() == 64 && text.bytes().all(|b| b.is_ascii_hexdigit());
    is.then(|| text.to_ascii_lowercase())
}

/// An address, and a digest if it is one.
fn remote(url: Option<&Value>, sha256: Option<&Value>) -> Option<Remote> {
    let url = url?.as_str().filter(|url| url.contains("://"))?;
    Some(Remote {
        sha256: sha256.and_then(Value::as_str).and_then(digest),
        ..Remote::new(url)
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

/// What the package in `keg`, installed as `receipt` says, tells of itself.
pub fn of_keg(keg: &Path, receipt: &Receipt) -> Written {
    let definitions = std::fs::read_dir(keg.join(".brew")).into_iter().flatten();
    let text = definitions
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| path.extension().is_some_and(|e| e == "rb"))
        .min()
        .and_then(|path| std::fs::read_to_string(path).ok())
        .unwrap_or_default();
    let definition = Definition::new(&text, receipt.is_head());
    let mut written = Written {
        description: stanza(&text, "desc"),
        homepage: stanza(&text, "homepage"),
        license: stanza(&text, "license"),
        resources: definition.resources(),
        defined: !text.is_empty(),
        ..Written::default()
    };
    let defined = definition.patches();
    let sbom = read_json(&keg.join(SBOM));
    let packages = sbom.get("packages").and_then(Value::as_array);
    // Homebrew numbers all the patches, and lists only those that have an address.
    let mut last = None;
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
            written.source = found.map(|source| Remote {
                vcs: definition.repository(&source.url).map(|vcs| Vcs {
                    revision: match receipt.is_head() {
                        true => receipt.commit().map(str::to_owned),
                        false => vcs.revision.clone(),
                    },
                    ..vcs
                }),
                ..source
            });
            let license = package.get("licenseConcluded").and_then(Value::as_str);
            if let Some(license) = license.filter(|l| !matches!(*l, "NOASSERTION" | "NONE" | "")) {
                written.license = Some(license.to_owned());
            }
        } else if id.starts_with("SPDXRef-Patch-") {
            let number = id.rsplit('-').next().and_then(|n| n.parse::<usize>().ok());
            last = last.max(number);
            let origin = found.map_or(Origin::Unnamed, Origin::Address);
            let (kind, resolves) = match &origin {
                Origin::Address(remote) => describe(&defined, &remote.url),
                _ => (None, Vec::new()),
            };
            written.patches.push(Patch {
                origin,
                kind,
                resolves,
                always: true,
            });
        } else if id.starts_with("SPDXRef-Bottle-") {
            written.download = found;
        }
    }
    let lists = packages.is_some();
    let others = defined.into_iter().filter(|patch| match &patch.origin {
        // Homebrew lists all those it applied.
        Origin::Address(_) | Origin::Unnamed => !lists,
        _ => true,
    });
    written.patches.extend(others);
    // A number left out is a patch without an address.
    let numbered = last.map_or(0, |last| last + 1);
    let known = written.patches.len();
    written.patches.extend((known..numbered).map(|_| Patch {
        origin: Origin::Unnamed,
        kind: None,
        resolves: Vec::new(),
        always: true,
    }));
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
    let specs = |key: &str| {
        let value = saved.get("url_specs")?.get(key)?.as_str()?;
        Some(value.trim_start_matches(':').to_owned())
    };
    let mut download = remote(saved.get("url"), saved.get("sha256")).filter(|_| !varies);
    if let Some(download) = &mut download {
        let named = ["branch", "tag", "revision"].map(specs);
        if named.iter().any(Option::is_some) || download.url.ends_with(".git") {
            let [branch, tag, revision] = named;
            download.vcs = Some(Vcs {
                tool: match specs("using").as_deref() {
                    Some(tool @ ("svn" | "hg" | "bzr")) => tool.to_owned(),
                    _ => "git".to_owned(),
                },
                branch,
                tag,
                revision,
                path: specs("only_path"),
            });
        }
    }
    Written {
        description: text("desc"),
        homepage: text("homepage"),
        download,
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
        let poured = Receipt::default();
        assert_eq!(of_keg(keg, &poured), Written::default());
        std::fs::create_dir(keg.join(".brew")).unwrap();
        let definition = "class Jq < Formula\n  desc \"It says \\\"hello\\\"\"\n  \
                          homepage \"https://jqlang.github.io/jq/\"\n  license \"MIT\"\n  \
                          resource \"x\" do\n    homepage \"https://other.example/\"\n  end\nend\n";
        std::fs::write(keg.join(".brew/jq.rb"), definition).unwrap();
        let written = of_keg(keg, &poured);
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
        let written = of_keg(keg, &poured);
        assert_eq!(written.license.as_deref(), Some("MIT AND ICU"));
        let source = written.source.unwrap();
        assert_eq!(source.url, "https://example.org/jq.tar.gz");
        assert_eq!(source.sha256, Some("ab".repeat(32)));
        // One is listed without an address.
        assert_eq!(written.patches.len(), 2);
        assert_eq!(written.patches[1].origin, Origin::Unnamed);
        assert_eq!(
            (written.resources, written.defined),
            (vec!["x".to_owned()], true)
        );
        assert_eq!(written.download.unwrap().sha256, None);

        // Damaged: as if it were not there.
        std::fs::write(keg.join(SBOM), "{").unwrap();
        assert_eq!(of_keg(keg, &poured).license.as_deref(), Some("MIT"));
    }

    /// As `libssh2`, `readline` and `argo` are written.
    const PATCHED: &str = r#"class Tool < Formula
  url "https://example.org/tool.git",
      tag:      "v4.1.8",
      revision: "f35309420c4c"
  head "https://example.org/tool.git", branch: "main"

  # patch do
  patch do
    file "Patches/tool/CVE-2025-15661.patch"
    type :backport # from "main"
    resolves "CVE-2025-15661"
  end
  patch do
    url "https://example.org/a.patch?full_index=1"
    sha256 "7c5fe26b0b58fb3ee3770c8a7648eddec09845fe016eff22b9074451d1a60c34"
    type :backport
    resolves "CVE-2026-7598",
             "https://example.org/bugs/7"
  end
  pairs.each_slice(2) do |p, checksum|
    patch :p0 do
      url "https://example.org/patches/tool83-#{p}"
      sha256 checksum
      type :cherry_pick
    end
  end
  patch :p0, :DATA
  on_linux do
    patch do
      file "Patches/tool/linux.patch"
      type :unofficial
    end
  end
  patch :p2 do
    on_macos do
      file "Patches/tool/macos.patch"
    end
    on_arm do
      url "https://example.org/arm.patch"
    end
  end
  resource "more" do
    url "https://example.org/more.tar.gz"
    patch do
      url "https://example.org/other.patch"
    end
  end
  def install
    system "patch", "x"
  end
end
__END__
patch :DATA
"#;

    #[test]
    fn patches_without_an_address_are_told_too() {
        let dir = TempDir::new("written-patches");
        let keg = dir.path();
        std::fs::create_dir(keg.join(".brew")).unwrap();
        std::fs::write(keg.join(".brew/tool.rb"), PATCHED).unwrap();
        let listed = |n: u32, url: &str| json!({"SPDXID": format!("SPDXRef-Patch-tool-x-{n}"), "downloadLocation": url});
        let write = |packages: Value| {
            let sbom = json!({ "packages": packages });
            std::fs::write(keg.join(SBOM), sbom.to_string()).unwrap();
        };
        let source = json!({"SPDXID": "SPDXRef-Archive-tool-src",
            "downloadLocation": "https://example.org/tool.git"});
        write(json!([
            source,
            listed(1, "https://example.org/a.patch?full_index=1"),
            listed(2, "https://example.org/patches/tool83-001"),
            listed(3, "https://example.org/patches/unknown"),
        ]));
        let written = of_keg(keg, &Receipt::default());
        let told: Vec<_> = written.patches.iter().map(|p| (p.kind, p.always)).collect();
        let expected = [
            (Some("backport"), true),
            (Some("cherry-pick"), true),
            (None, true),
            (Some("backport"), true),
            (None, true),
            (Some("unofficial"), false),
            (None, false),
        ];
        assert_eq!(told, expected);
        let ids = ["CVE-2026-7598", "https://example.org/bugs/7"];
        assert_eq!(written.patches[0].resolves, ids);
        let file = Origin::File("Patches/tool/CVE-2025-15661.patch".into());
        assert_eq!(written.patches[3].origin, file);
        assert_eq!(written.patches[4].origin, Origin::Inside);
        assert_eq!(written.resources, ["more"]);
        let source_of = |written: &Written| written.source.clone().unwrap();
        assert_eq!(
            source_of(&written).address(),
            "git+https://example.org/tool.git@f35309420c4c"
        );
        assert_eq!(source_of(&written).vcs.unwrap().tag.unwrap(), "v4.1.8");

        // The development version: not at the tag of the stable one.
        std::fs::write(
            keg.join(crate::receipt::FILE),
            r#"{"source":{"spec":"head","scm_revision":"abc"}}"#,
        )
        .unwrap();
        let head = of_keg(keg, &Receipt::read(keg).unwrap());
        assert_eq!(
            source_of(&head).address(),
            "git+https://example.org/tool.git@abc"
        );
        assert_eq!(source_of(&head).vcs.unwrap().tag, None);

        // Without its definition, the numbers still tell that some are not listed.
        std::fs::remove_file(keg.join(".brew/tool.rb")).unwrap();
        let written = of_keg(keg, &Receipt::default());
        assert!(!written.defined);
        assert_eq!(written.patches.len(), 4);
        assert_eq!(written.patches[3].origin, Origin::Unnamed);
        let address = source_of(&written).address();
        assert_eq!(address, "git+https://example.org/tool.git");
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
        // A repository, and what was taken of it.
        let saved = json!({"url": "https://github.com/google/fonts.git",
            "url_specs": {"branch": "main", "only_path": "ofl/a b"}});
        std::fs::write(casks.join("zed.json"), saved.to_string()).unwrap();
        assert_eq!(
            of_cask(&prefix, "zed").download.unwrap().address(),
            "git+https://github.com/google/fonts.git@refs/heads/main#ofl/a%20b"
        );
    }
}
