//! Package addresses (`pkg:brew/jq@1.8.2`), as the specification of Package-URL has
//! them, with the types it has.

use std::fmt::Write as _;

/// Percent-encoded, but for what the specification leaves as it is.
fn encoded(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for byte in text.bytes() {
        if byte.is_ascii_alphanumeric() || b".-_~:".contains(&byte) {
            out.push(char::from(byte));
        } else {
            let _ = write!(out, "%{byte:02X}");
        }
    }
    out
}

/// `pkg:type/namespace/name@version`.
fn written(kind: &str, namespace: &str, name: &str, version: Option<&str>) -> String {
    let mut out = format!("pkg:{kind}/");
    for part in namespace.split('/').filter(|part| !part.is_empty()) {
        let _ = write!(out, "{}/", encoded(part));
    }
    out.push_str(&encoded(name));
    if let Some(version) = version {
        let _ = write!(out, "@{}", encoded(version));
    }
    out
}

/// A package of Homebrew. Its own catalog is the one meant when none is named.
pub fn brew(tap: &str, name: &str, version: Option<&str>) -> String {
    let tap = tap.to_lowercase();
    let namespace = if tap == "homebrew/core" { "" } else { &tap };
    written("brew", namespace, &name.to_lowercase(), version)
}

/// The package of a language `url` is, when it comes from the registry of that language
/// itself: scanners know it by that name.
fn of_registry(url: &str, version: &str) -> Option<String> {
    if let Some(path) = url.strip_prefix("https://static.crates.io/crates/") {
        let (name, file) = path.split_once('/')?;
        return (file == format!("{name}-{version}.crate"))
            .then(|| written("cargo", "", name, Some(version)));
    }
    let path = url.strip_prefix("https://registry.npmjs.org/")?;
    let (full, file) = path.split_once("/-/")?;
    let (scope, name) = full.rsplit_once('/').unwrap_or(("", full));
    let scoped = scope.is_empty() || (scope.starts_with('@') && !scope.contains('/'));
    (scoped && file == format!("{name}-{version}.tgz"))
        .then(|| written("npm", scope, name, Some(version)))
}

/// A package of FERRO's: no type is made for its registries, so it is known by the file
/// it was installed from.
pub fn ferro(name: &str, version: &str, url: Option<&str>, sha256: &str) -> String {
    if let Some(purl) = url.and_then(|url| of_registry(url, version)) {
        return purl;
    }
    let mut out = written("generic", "", name, Some(version));
    let _ = write!(out, "?checksum=sha256:{}", encoded(sha256));
    if let Some(url) = url {
        let _ = write!(out, "&download_url={}", encoded(url));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The examples of the specification, first.
    #[test]
    fn addresses_are_those_of_the_specification() {
        for (tap, name, version, purl) in [
            (
                "homebrew/core",
                "sqlite",
                "3.43.2",
                "pkg:brew/sqlite@3.43.2",
            ),
            (
                "homebrew/core",
                "postgresql@12",
                "12.17",
                "pkg:brew/postgresql%4012@12.17",
            ),
            (
                "homebrew/cask",
                "firefox",
                "120.0",
                "pkg:brew/homebrew/cask/firefox@120.0",
            ),
            (
                "Some-org/some-tap",
                "some-app",
                "1.2.3",
                "pkg:brew/some-org/some-tap/some-app@1.2.3",
            ),
            ("homebrew/core", "gtk+", "1.0,b", "pkg:brew/gtk%2B@1.0%2Cb"),
        ] {
            assert_eq!(brew(tap, name, Some(version)), purl);
        }
        assert_eq!(brew("homebrew/core", "go", None), "pkg:brew/go");
        assert_eq!(
            ferro(
                "openssl",
                "1.1.10g",
                Some("https://openssl.org/source/openssl-1.1.0g.tar.gz"),
                "de4d501267da"
            ),
            "pkg:generic/openssl@1.1.10g?checksum=sha256:de4d501267da&download_url=\
             https:%2F%2Fopenssl.org%2Fsource%2Fopenssl-1.1.0g.tar.gz"
        );
        assert_eq!(
            ferro("a", "1", None, "ab"),
            "pkg:generic/a@1?checksum=sha256:ab"
        );
    }

    #[test]
    fn a_package_of_a_language_has_its_name_there() {
        let purl = |name, version, url| ferro(name, version, Some(url), "ab");
        assert_eq!(
            purl(
                "delta",
                "0.25.0",
                "https://static.crates.io/crates/git-delta/git-delta-0.25.0.crate"
            ),
            "pkg:cargo/git-delta@0.25.0"
        );
        assert_eq!(
            purl("x", "1.0", "https://registry.npmjs.org/@acme/x/-/x-1.0.tgz"),
            "pkg:npm/%40acme/x@1.0"
        );
        // Another version, or another place.
        for url in [
            "https://static.crates.io/crates/x/x-2.0.crate",
            "https://registry.npmjs.org/a/b/x/-/x-1.0.tgz",
            "https://registry.npmjs.org.example.org/x/-/x-1.0.tgz",
        ] {
            assert!(purl("x", "1.0", url).starts_with("pkg:generic/x@1.0?"));
        }
    }
}
