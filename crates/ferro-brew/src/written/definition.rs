//! What a definition in Ruby (`.brew/<name>.rb`) says of the sources of a package, read
//! as text: nothing of it is run. Homebrew checks how its definitions are laid out, so
//! the indentation tells what is in what. What is computed there is not known here.

use super::{Origin, Patch, Remote, Vcs};

/// A line of the definition: its indentation, and its text.
type Line<'a> = (usize, &'a str);

/// How the definition is read.
pub(super) struct Definition<'a> {
    lines: Vec<Line<'a>>,
    /// The development version was compiled, not the stable one.
    head: bool,
}

/// The texts between quotes of a line, as they are written.
fn quoted(text: &str) -> Vec<&str> {
    let mut parts = text.split('"');
    parts.next();
    let mut found = Vec::new();
    while let (Some(inside), Some(_)) = (parts.next(), parts.next()) {
        found.push(inside);
    }
    found
}

/// A line without the comment at its end.
fn uncommented(line: &str) -> &str {
    let mut from = 0;
    while let Some(at) = line[from..].find(" #").map(|at| from + at) {
        // Outside of quotes, but for `"a #{b}"`.
        if line[..at].matches('"').count().is_multiple_of(2) {
            return line[..at].trim_end();
        }
        from = at + 2;
    }
    line
}

/// Whether nothing of a text is computed.
fn is_plain(text: &str) -> bool {
    !text.is_empty() && !text.contains(['\\', '#'])
}

/// Whether `text` can be what `written` gives once `#{…}` is computed.
fn gives(written: &str, text: &str) -> bool {
    let mut pieces = Vec::new();
    let mut rest = written;
    while let Some((before, after)) = rest.split_once("#{") {
        pieces.push(before);
        rest = after.split_once('}').map_or("", |(_, after)| after);
    }
    let Some((first, middle)) = pieces.split_first() else {
        return written == text;
    };
    // An address computed from its beginning says nothing.
    let Some(mut left) = text.strip_prefix(first).filter(|_| first.contains("://")) else {
        return false;
    };
    for piece in middle {
        let Some(at) = left.find(piece) else {
            return false;
        };
        left = &left[at + piece.len()..];
    }
    left.ends_with(rest)
}

/// The value of `key: "text"` or `key: :text`.
fn option<'a>(statement: &'a str, key: &str) -> Option<&'a str> {
    let at = statement.find(&format!(" {key}:"))?;
    let value = statement[at + key.len() + 2..].trim_start();
    let end = |text: &'a str, stop: char| text.split(stop).next().filter(|t| is_plain(t));
    match value.strip_prefix('"') {
        Some(text) => end(text, '"'),
        None => {
            let word = value.strip_prefix(':')?;
            word.split(|c: char| !(c.is_ascii_alphanumeric() || c == '_'))
                .next()
        }
    }
}

/// Whether a line begins with this word.
fn is(text: &str, word: &str) -> bool {
    let rest = text.strip_prefix(word);
    rest.is_some_and(|rest| rest.is_empty() || rest.starts_with(' '))
}

impl<'a> Definition<'a> {
    pub fn new(text: &'a str, head: bool) -> Definition<'a> {
        let lines = text.lines().take_while(|line| *line != "__END__");
        let lines = lines.filter_map(|line| {
            let text = uncommented(line).trim();
            let indent = line.len() - line.trim_start().len();
            (!text.is_empty() && !text.starts_with('#')).then_some((indent, text))
        });
        Definition {
            lines: lines.collect(),
            head,
        }
    }

    /// Whether what is on this line is about the version compiled: `None` if not (in
    /// another source, in a method), `false` if only in some cases (`on_linux do`).
    fn applies(&self, at: usize) -> Option<bool> {
        let mut always = true;
        let mut indent = self.lines[at].0;
        for (outer, text) in self.lines[..at].iter().rev() {
            if *outer >= indent {
                continue;
            }
            indent = *outer;
            let others = ["def", "resource", "test", "livecheck", "bottle", "service"];
            if others.iter().any(|word| is(text, word)) {
                return None;
            }
            match *text {
                "stable do" if self.head => return None,
                "head do" if !self.head => return None,
                "stable do" | "head do" => {}
                // One after the other: all are used.
                text if is(text, "class") || text.contains(".each") => {}
                _ => always = false,
            }
        }
        Some(always)
    }

    /// The statement that begins on this line, with the lines it goes on to.
    fn statement(&self, at: usize) -> String {
        let mut text = String::new();
        for (_, line) in &self.lines[at..] {
            text.push_str(line);
            text.push(' ');
            if !line.ends_with(',') {
                break;
            }
        }
        text
    }

    /// The repository `url` is, with what was taken of it. `None`: it is a file.
    pub fn repository(&self, url: &str) -> Option<Vcs> {
        let statement = (0..self.lines.len()).find_map(|at| {
            let (indent, text) = self.lines[at];
            let word = match self.head {
                // `head "…"`, or `url "…"` in `head do`.
                true => match self.lines[..at].iter().rev().find(|(i, _)| *i < indent) {
                    Some((_, "head do")) => "url",
                    _ => "head",
                },
                false => "url",
            };
            let named = is(text, word) && self.applies(at).is_some();
            let statement = named.then(|| self.statement(at))?;
            let named = quoted(&statement).first().is_some_and(|w| gives(w, url));
            named.then_some(statement)
        });
        let statement = statement.unwrap_or_default();
        let said = |key| option(&statement, key);
        let host = url.split_once("://").map_or("", |(_, rest)| rest);
        let tool = match said("using") {
            Some("git") => "git",
            Some("svn") => "svn",
            Some("hg") => "hg",
            Some("bzr") => "bzr",
            _ if url.ends_with(".git") || url.starts_with("git://") => "git",
            _ if url.starts_with("svn") || host.starts_with("svn.") => "svn",
            _ if said("tag").is_some() || said("revision").is_some() => "git",
            _ => return None,
        };
        Some(Vcs {
            tool: tool.to_owned(),
            revision: said("revision").map(str::to_owned),
            tag: said("tag").map(str::to_owned),
            branch: said("branch").map(str::to_owned),
            path: None,
        })
    }

    /// The patches it has, as it names them.
    pub fn patches(&self) -> Vec<Patch> {
        let mut patches = Vec::new();
        for (at, (indent, text)) in self.lines.iter().enumerate() {
            let rest = text.strip_prefix("patch").unwrap_or("x");
            if !(rest.is_empty() || rest.starts_with([' ', '('])) {
                continue;
            }
            let Some(always) = self.applies(at) else {
                continue;
            };
            let new = |origin| Patch {
                origin,
                kind: None,
                resolves: Vec::new(),
                always,
            };
            if !rest.ends_with(" do") {
                patches.push(new(Origin::Inside));
                continue;
            }
            let mut patch = new(Origin::Unnamed);
            let mut first_level = None;
            let inside = self.lines[at + 1..].iter().enumerate();
            for (next, (inner, line)) in inside.take_while(|(_, (inner, _))| inner > indent) {
                let deeper = inner > first_level.get_or_insert(inner);
                let first = quoted(line).first().map(|text| (*text).to_owned());
                let origin = match (line.split(' ').next(), &first) {
                    (Some("url"), Some(url)) => Some(Origin::Address(Remote::new(url))),
                    (Some("file"), Some(file)) => Some(Origin::File(file.clone())),
                    _ => None,
                };
                if let Some(origin) = origin {
                    // One for a system, another for the next.
                    if patch.origin != Origin::Unnamed {
                        patches.push(std::mem::replace(&mut patch, new(Origin::Unnamed)));
                    }
                    patch.origin = origin;
                    patch.always &= !deeper;
                    continue;
                }
                match (line.split(' ').next(), first) {
                    (Some("sha256"), Some(sum)) => {
                        if let Origin::Address(remote) = &mut patch.origin {
                            remote.sha256 = super::digest(&sum);
                        }
                    }
                    (Some("type"), _) => {
                        patch.kind = match line.split_once(':').map(|(_, kind)| kind) {
                            Some("backport") => Some("backport"),
                            Some("cherry_pick") => Some("cherry-pick"),
                            Some("unofficial") => Some("unofficial"),
                            _ => None,
                        };
                    }
                    (Some("resolves"), _) => {
                        let statement = self.statement(at + 1 + next);
                        let ids = quoted(&statement).into_iter().filter(|id| is_plain(id));
                        patch.resolves.extend(ids.map(str::to_owned));
                    }
                    _ => {}
                }
            }
            patches.push(patch);
        }
        patches
    }

    /// The names of the other sources it takes, for the program or its installation.
    pub fn resources(&self) -> Vec<String> {
        let mut names = Vec::new();
        for (at, (_, text)) in self.lines.iter().enumerate() {
            if !(is(text, "resource") && text.ends_with(" do")) || self.applies(at).is_none() {
                continue;
            }
            let name = quoted(text).first().filter(|name| is_plain(name)).copied();
            let name = name.unwrap_or("one whose name is computed").to_owned();
            if !names.contains(&name) {
                names.push(name);
            }
        }
        names
    }
}

/// The patch Homebrew applied from `url`, as one of `patches` describes it, when only one
/// can be it, or when all that can be say the same.
pub(super) fn describe(patches: &[Patch], url: &str) -> (Option<&'static str>, Vec<String>) {
    let same = |patch: &&Patch| matches!(&patch.origin, Origin::Address(r) if gives(&r.url, url));
    let mut found = patches.iter().filter(same);
    let Some(first) = found.next() else {
        return (None, Vec::new());
    };
    let agree = found.all(|p| (p.kind, &p.resolves) == (first.kind, &first.resolves));
    match agree {
        true => (first.kind, first.resolves.clone()),
        false => (None, Vec::new()),
    }
}
