//! What a policy can name: the packages of `[packages]` and the registries of `[registries]`.
//! A name that nothing can have protects nothing, and is told of when the policy is read,
//! as a rule on versions that means nothing is.

use super::HOMEBREW;
use ferro_registry::RESERVED;

/// Why a pattern of `[packages]` can cover no package, and what to write.
pub(super) fn package_problem(pattern: &str) -> Option<String> {
    let said = |why: &str| Some(format!("packages: `{pattern}` covers no package: {why}"));
    if pattern.trim().is_empty() {
        return said("its name is missing. `*` is any package");
    }
    if pattern.contains(',') {
        return said("each name is between its own quotes (`[\"node\", \"xz\"]`)");
    }
    if pattern.contains(['<', '>', '=', '^', '~']) {
        return said("versions are refused in `versions.deny` (`openssl <3`)");
    }
    let (registry, rest) = match pattern.split_once('/') {
        Some((registry, rest)) => (Some(registry), rest),
        None => (None, pattern),
    };
    if let Some(problem) = registry.and_then(reserved) {
        return said(&format!("of its registry, {problem}"));
    }
    let mut name = rest;
    if let Some((kind, called)) = rest.split_once('/') {
        let registry = registry.unwrap_or_default();
        if !super::matches(registry, HOMEBREW) {
            return said(&match kind {
                _ if called.contains('/') => "write `<registry>/<name>`".to_owned(),
                "core" | "cask" => {
                    format!("only `{HOMEBREW}` has `{kind}/`, write `{registry}/{called}`")
                }
                _ => format!(
                    "a package of another tap of Homebrew is named alone (`{called}`), and its tap in `[registries]` (`{registry}/{kind}`)"
                ),
            });
        }
        if !matches!(kind, "core" | "cask") {
            return said(&format!(
                "Homebrew has its packages in `{registry}/core/…` and its applications in `{registry}/cask/…`"
            ));
        }
        name = called;
    }
    if let Some(problem) = registry.and_then(misnamed) {
        return said(&format!("of its registry, {problem}"));
    }
    if name.is_empty() {
        return said(&format!(
            "its name is missing. `{pattern}*` is any package of it"
        ));
    }
    if let Some(problem) = misnamed(name) {
        return said(&problem);
    }
    if name.contains(|c: char| c.is_ascii_uppercase()) {
        return said(&format!(
            "their names have no capital, write `{}`",
            match pattern.strip_suffix(name) {
                Some(before) => format!("{before}{}", name.to_ascii_lowercase()),
                None => name.to_ascii_lowercase(),
            }
        ));
    }
    let start = name.strip_suffix('*').unwrap_or(name);
    let ends = name.ends_with('@');
    if ends || !(start.is_empty() || ferro_brew::valid_name(start)) {
        return said(
            "a name is made of letters, digits, `+`, `-`, `_`, `.` and `@` (`node`, `node@22`)",
        );
    }
    None
}

/// Why a pattern of `[registries]` can cover no registry, and what to write. One put there by
/// hand has the name of its directory, which can be nearly anything.
pub(super) fn registry_problem(pattern: &str) -> Option<String> {
    let said = |why: &str| Some(format!("registries: `{pattern}` covers no registry: {why}"));
    if pattern.trim().is_empty() {
        return said("its name is missing. `*` is any registry");
    }
    if let Some(problem) = misnamed(pattern).or_else(|| reserved(pattern)) {
        return said(&problem);
    }
    if let Some((_, of)) = pattern.split_once('/') {
        // Only the taps of Homebrew have two parts.
        if of.contains('/') {
            return said("a tap of Homebrew has a name in two parts (`acme/tools`)");
        }
        if matches!(pattern, "homebrew/core" | "homebrew/cask") {
            return said(
                "all that Homebrew publishes itself is of registry `homebrew`; its applications alone are `homebrew/cask/*` in `[packages]`",
            );
        }
        if pattern.contains(|c: char| c.is_ascii_uppercase()) {
            let written = pattern.to_ascii_lowercase();
            return said(&format!(
                "the taps of Homebrew have no capital, write `{written}`"
            ));
        }
    }
    None
}

/// The registries that FERRO names itself have no capital. One put there by hand could be called
/// so, but it is not the one that is meant.
fn reserved(name: &str) -> Option<String> {
    let written = name.to_ascii_lowercase();
    let meant = written != name && RESERVED.contains(&&*written);
    meant.then(|| format!("it has no capital, write `{written}`"))
}

/// What no name has, of a package nor of a registry.
fn misnamed(name: &str) -> Option<String> {
    let trimmed = name.trim();
    if trimmed != name && !trimmed.is_empty() {
        return Some(format!(
            "there is a space around the name, write `{trimmed}`"
        ));
    }
    let start = name.strip_suffix('*').unwrap_or(name);
    if start.contains('*') {
        return Some("`*` can only be at the end (`font-*`)".to_owned());
    }
    if name.is_empty() {
        return Some("the name is missing".to_owned());
    }
    name.contains(char::is_control)
        .then(|| "a name has no control character".to_owned())
}

#[cfg(test)]
mod tests {
    use crate::Policy;

    fn read(section: &str, list: &str, pattern: &str) -> Result<Policy, String> {
        let written = toml::Value::String(pattern.to_owned());
        let text = format!("# Ours.\n[{section}]\n{list} = [\"zed\", {written}]\n");
        Policy::parse(&text, "team.toml").map_err(|error| error.to_string())
    }

    #[test]
    fn a_name_that_nothing_can_have_is_told_of() {
        for (section, pattern, hint) in [
            ("packages", "openssl <3", "`versions.deny` (`openssl <3`)"),
            ("packages", "node=21", "`versions.deny`"),
            ("packages", "node, xz", "between its own quotes"),
            ("packages", "*ssl", "only be at the end"),
            ("packages", "font-*-nerd", "only be at the end"),
            ("packages", "*/*ssl", "only be at the end"),
            ("packages", "Git", "write `git`"),
            ("packages", "Mine/Git", "write `Mine/git`"),
            ("packages", "Homebrew/wget", "write `homebrew`"),
            ("packages", "Homebrew/*", "write `homebrew`"),
            ("packages", "Homebrew/core/wget", "write `homebrew`"),
            ("packages", "OFFICIAL/*", "write `official`"),
            ("packages", "", "`*` is any package"),
            ("packages", " ", "`*` is any package"),
            ("packages", "node ", "write `node`"),
            ("packages", "company/", "`company/*` is any package of it"),
            ("packages", "/node", "the name is missing"),
            ("packages", "node@", "`node@22`"),
            ("packages", "[a-z]", "letters, digits"),
            ("packages", "node js", "letters, digits"),
            ("packages", "homebrew/casks/zed", "`homebrew/cask/…`"),
            ("packages", "homebrew/Cask/zed", "`homebrew/cask/…`"),
            ("packages", "official/core/zed", "write `official/zed`"),
            ("packages", "a/b/c/d", "`<registry>/<name>`"),
            ("packages", "acme/tools/zed", "named alone (`zed`)"),
            ("packages", "homebrew/core/a/b", "letters, digits"),
            ("registries", "", "`*` is any registry"),
            ("registries", "Homebrew", "write `homebrew`"),
            ("registries", "Official", "write `official`"),
            ("registries", "FILE", "write `file`"),
            ("registries", "company ", "write `company`"),
            ("registries", "*company", "only be at the end"),
            ("registries", "homebrew/core", "is of registry `homebrew`"),
            ("registries", "homebrew/cask", "`homebrew/cask/*`"),
            ("registries", "Acme/Tools", "write `acme/tools`"),
            ("registries", "a/b/c", "in two parts"),
        ] {
            for list in ["allow", "deny"] {
                let refused = read(section, list, pattern).unwrap_err();
                assert!(
                    refused.contains(&format!("`{pattern}` covers no")),
                    "{refused}"
                );
                assert!(
                    refused.contains("team.toml") && refused.contains("line 3: "),
                    "{refused}"
                );
                assert!(refused.contains(hint), "{pattern}: {refused}");
            }
        }
    }

    /// What is in place already and does something stays a policy.
    #[test]
    fn a_name_that_something_can_have_is_kept() {
        for pattern in [
            "*",
            "node",
            "node@22",
            "node@*",
            "font-*",
            "7zip",
            "gtk+",
            "libsigc++@2",
            "a.b_c",
            "company/*",
            "Mine/tool",
            "My tools/tool",
            "*/tool",
            "comp*/tool",
            "homebrew/cask",
            "homebrew/cask/zed",
            "homebrew/core/*",
            "homebrew/cask/font-*",
            "*/cask/zed",
            "file/*",
        ] {
            for list in ["allow", "deny"] {
                read("packages", list, pattern).unwrap();
            }
        }
        for pattern in [
            "*",
            "official",
            "company",
            "Company",
            "Mine*",
            "Homebrew-mirror",
            "My tools",
            "été",
            "file",
            "homebrew",
            "acme/tools",
            "acme/*",
            "homebrew/cask-fonts",
            "homebrew/*",
            "a@b,c<d",
        ] {
            for list in ["allow", "deny"] {
                read("registries", list, pattern).unwrap();
            }
        }
    }
}
