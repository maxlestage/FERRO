//! The patterns of Homebrew's formulas, as Ruby reads them: `*` without the hidden
//! files, `?`, `[a-z]`, `{a,b}`, and `**/` for any depth.

use std::fs;
use std::path::{Path, PathBuf};

const SPECIAL: [char; 6] = ['*', '?', '[', '{', '}', '\\'];

/// Whether `text` is a pattern, not only a path.
pub(crate) fn is_pattern(text: &str) -> bool {
    text.contains(['*', '?', '[', '{'])
}

/// `text` as a pattern that matches only itself.
pub(crate) fn escape(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        if SPECIAL.contains(&c) || c == ']' {
            out.push('\\');
        }
        out.push(c);
    }
    out
}

/// What matches an absolute `pattern`, broken links included, sorted for each of its
/// alternatives. Links to directories are not followed by `**`.
pub(crate) fn glob(pattern: &str) -> Vec<PathBuf> {
    let mut found = Vec::new();
    for alternative in braces(pattern) {
        let parts: Vec<&str> = alternative.split('/').filter(|p| !p.is_empty()).collect();
        let mut matches = Vec::new();
        walk(Path::new("/"), &parts, &mut matches);
        matches.sort();
        for path in matches {
            if !found.contains(&path) {
                found.push(path);
            }
        }
    }
    found
}

/// `a{b,c}d` as `abd` and `acd`. A brace that is not closed is an ordinary character.
fn braces(pattern: &str) -> Vec<String> {
    let (mut depth, mut start, mut cuts) = (0_u32, 0, Vec::new());
    let mut chars = pattern.char_indices();
    while let Some((at, c)) = chars.next() {
        match c {
            '\\' => {
                chars.next();
            }
            '{' => {
                if depth == 0 {
                    start = at;
                    cuts = vec![at];
                }
                depth += 1;
            }
            ',' if depth == 1 => cuts.push(at),
            '}' if depth == 1 => {
                cuts.push(at);
                return cuts
                    .windows(2)
                    .flat_map(|cut| {
                        let middle = &pattern[cut[0] + 1..cut[1]];
                        braces(&format!(
                            "{}{middle}{}",
                            &pattern[..start],
                            &pattern[at + 1..]
                        ))
                    })
                    .collect();
            }
            '}' if depth > 1 => depth -= 1,
            _ => {}
        }
    }
    vec![pattern.to_owned()]
}

fn walk(directory: &Path, parts: &[&str], found: &mut Vec<PathBuf>) {
    let Some((part, rest)) = parts.split_first() else {
        return;
    };
    if *part == "**" && !rest.is_empty() {
        walk(directory, rest, found);
        for (path, name) in entries(directory) {
            if !name.starts_with('.') && crate::fs::is_real_dir(&path) {
                walk(&path, parts, found);
            }
        }
        return;
    }
    let matches: Vec<PathBuf> = if part.contains(['*', '?', '[', '\\']) {
        let pattern: Vec<char> = part.chars().collect();
        entries(directory)
            .into_iter()
            // Hidden files only for a pattern that starts with the dot.
            .filter(|(_, name)| !name.starts_with('.') || part.starts_with('.'))
            .filter(|(_, name)| matches(&pattern, &name.chars().collect::<Vec<_>>()))
            .map(|(path, _)| path)
            .collect()
    } else {
        vec![directory.join(part)]
    };
    for path in matches {
        if rest.is_empty() {
            if crate::fs::present(&path) {
                found.push(path);
            }
        } else if path.is_dir() {
            walk(&path, rest, found);
        }
    }
}

fn entries(directory: &Path) -> Vec<(PathBuf, String)> {
    fs::read_dir(directory)
        .into_iter()
        .flatten()
        .flatten()
        .map(|entry| {
            let name = entry.file_name().to_string_lossy().into_owned();
            (entry.path(), name)
        })
        .collect()
}

/// Whether a name matches one part of a pattern.
fn matches(pattern: &[char], name: &[char]) -> bool {
    let Some((first, rest)) = pattern.split_first() else {
        return name.is_empty();
    };
    match first {
        '*' => (0..=name.len()).any(|at| matches(rest, &name[at..])),
        '?' => !name.is_empty() && matches(rest, &name[1..]),
        '[' => match (name.split_first(), class(rest)) {
            (Some((c, name)), Some((set, rest))) => set(*c) && matches(rest, name),
            (Some((c, name)), None) => *c == '[' && matches(rest, name),
            (None, _) => false,
        },
        first => {
            let (literal, rest) = match (first, rest.split_first()) {
                ('\\', Some((escaped, rest))) => (escaped, rest),
                _ => (first, rest),
            };
            name.first() == Some(literal) && matches(rest, &name[1..])
        }
    }
}

/// The set that starts `pattern`, after its `[`, and what follows its `]`.
fn class(pattern: &[char]) -> Option<(impl Fn(char) -> bool, &[char])> {
    let end = pattern.iter().skip(1).position(|c| *c == ']')? + 1;
    let (set, rest) = (&pattern[..end], &pattern[end + 1..]);
    let (negated, set) = match set.split_first() {
        Some(('^' | '!', set)) if !set.is_empty() => (true, set),
        _ => (false, set),
    };
    let contains = move |c: char| {
        let mut at = 0;
        while at < set.len() {
            if at + 2 < set.len() && set[at + 1] == '-' {
                if (set[at]..=set[at + 2]).contains(&c) {
                    return true;
                }
                at += 3;
            } else {
                if set[at] == c {
                    return true;
                }
                at += 1;
            }
        }
        false
    };
    Some((move |c| contains(c) != negated, rest))
}

#[cfg(test)]
mod tests {
    use ferro_testkit::TempDir;

    use super::*;

    #[test]
    fn patterns_find_what_ruby_finds() {
        let dir = TempDir::new("brew-glob");
        // A prefix may have such a name: it is not a pattern.
        let root = dir.path().join("a[b]{c,d}");
        for file in [
            "man1/npm.1",
            "man1/npm-ls.1",
            "man1/npx.1",
            "man1/package-lock.1",
            "man1/other.1",
            "scripts/common/activate",
            "scripts/posix/deep/activate.csh",
            "scripts/.hidden/x",
            "scripts/.dot",
        ] {
            let path = root.join(file);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, "").unwrap();
        }
        std::os::unix::fs::symlink("nowhere", root.join("man1/npm-broken")).unwrap();
        std::os::unix::fs::symlink("../man1", root.join("scripts/link")).unwrap();
        let find = |pattern: &str| -> Vec<String> {
            glob(&format!("{}/{pattern}", escape(root.to_str().unwrap())))
                .iter()
                .map(|p| p.strip_prefix(&root).unwrap().display().to_string())
                .collect()
        };
        assert_eq!(
            find("man1/{npm,npx,package-}*"),
            [
                "man1/npm-broken",
                "man1/npm-ls.1",
                "man1/npm.1",
                "man1/npx.1",
                "man1/package-lock.1"
            ]
        );
        assert_eq!(find("man1/{npx,none}*"), ["man1/npx.1"]);
        assert!(find("man1/{no,none}*").is_empty());
        assert_eq!(find("{none,man1/other.1}"), ["man1/other.1"]);
        assert_eq!(find("man1/n[a-p]m.?"), ["man1/npm.1"]);
        assert_eq!(find("man1/n?[^m].1"), ["man1/npx.1"]);
        assert_eq!(find("{man1/{npx,other}.1,man1/npx.1}").len(), 2);
        // Neither hidden files nor what a link leads to.
        assert_eq!(
            find("scripts/**/*"),
            [
                "scripts/common",
                "scripts/common/activate",
                "scripts/link",
                "scripts/posix",
                "scripts/posix/deep",
                "scripts/posix/deep/activate.csh"
            ]
        );
        assert_eq!(find("scripts/.d*"), ["scripts/.dot"]);
        assert!(is_pattern("a*") && !is_pattern("a]b"));
    }
}
