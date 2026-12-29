//! Which version a formula or a cask of another tap has, read as text: nothing of it is run,
//! and nothing else of it is looked at. Strangers write these files. What is not in the usual
//! form, or is computed, is [`Unknown`]: better nothing than a wrong version.
//!
//! A version counts when it is there for every system, or when all of them have the same.

pub(crate) mod tokens;

use serde::{Deserialize, Serialize};

use crate::valid_name;
use tokens::{Token, What};

/// The longest file that is read. The longest of Homebrew's own has a quarter of it.
pub const LARGEST: usize = 512 * 1024;
/// More blocks than that, one in another, are nobody's formula.
const DEEPEST: usize = 64;
const LONGEST_VERSION: usize = 100;

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Sort {
    Formula,
    Cask,
}

/// What a file says of itself.
#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize)]
pub struct Found {
    #[serde(rename = "kind")]
    pub sort: Sort,
    /// As it is written there: the class of a formula (`GitDelta`), the token of a cask.
    pub name: String,
    /// Without the revision. `latest`: the vendor of the cask gives none.
    pub version: String,
    pub revision: u32,
    pub version_scheme: u32,
    /// The application updates itself.
    pub auto_updates: bool,
}

impl Found {
    /// The version with its revision, as an installed package has it.
    pub fn full_version(&self) -> String {
        crate::version::join(&self.version, self.revision)
    }

    /// Whether its version can be shown: what was kept of it can have been changed.
    pub fn is_sound(&self) -> bool {
        usable(&self.version) || (self.sort == Sort::Cask && self.version == "latest")
    }

    /// Whether it is about the package, or the application, `name`.
    pub fn is_of(&self, name: &str) -> bool {
        match self.sort {
            Sort::Cask => self.name == name,
            Sort::Formula => self.name.eq_ignore_ascii_case(&class(name)),
        }
    }
}

/// Why nobody can tell the version without running the file. It holds nothing of what the
/// file says.
#[derive(Clone, Copy, PartialEq, Eq, Debug, thiserror::Error)]
pub enum Unknown {
    #[error("its file is too large")]
    Large,
    #[error("line {0} of its file is not in the usual form")]
    Form(u32),
    #[error("its file is neither a formula nor a cask in the usual form")]
    Neither,
    #[error("its file has several of them")]
    Several,
    #[error("its version is computed, line {0} of its file")]
    Computed(u32),
    #[error("its version is not the same for every system")]
    Differs,
    #[error("it only has a development version")]
    Head,
    #[error("its file does not say its version")]
    Unsaid,
}

/// Whether `text` can be shown and compared as a version.
pub fn usable(text: &str) -> bool {
    text.len() <= LONGEST_VERSION
        && text.starts_with(|c: char| c.is_ascii_alphanumeric())
        && text.bytes().any(|b| b.is_ascii_digit())
        && text
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b".,:-_+~".contains(&b))
}

/// The class Homebrew wants in the file of the formula `name`, but for its case: `git-delta`
/// is in `GitDelta`, `go@1.26` in `GoAT126`.
fn class(name: &str) -> String {
    let name = match name.rsplit_once('@') {
        Some((before, after)) if after.starts_with(|c: char| c.is_ascii_digit()) => {
            format!("{before}AT{after}")
        }
        _ => name.to_owned(),
    };
    name.replace('+', "x").replace(['-', '_', '.'], "")
}

/// Reads a formula or a cask.
pub fn read(text: &str) -> Result<Found, Unknown> {
    if text.len() > LARGEST {
        return Err(Unknown::Large);
    }
    let tokens = tokens::tokens(text).map_err(Unknown::Form)?;
    let mut reader = Reader::new(&tokens);
    reader.run()?;
    reader.found()
}

/// Where a line is, for what it says of the version.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Place {
    /// Around the formula or the cask.
    Outside,
    /// In it, for every system or for some.
    Inside,
    /// In something else of it: a method, another source, its tests.
    Beside,
    /// In a block nobody knows here: a version there cannot be told.
    Strange,
}

/// A block, or a bracket, that is open.
#[derive(Debug)]
struct Frame {
    /// `None`: a block, that `end` closes.
    closed_by: Option<u8>,
    place: Place,
    /// The branch it is in: see [`Reader::branches`].
    branch: usize,
    /// It is a loop whose `do` is still to come, on the same line.
    awaits_do: bool,
}

/// A version, or an address, that counts.
#[derive(Debug)]
struct Said<T> {
    what: T,
    line: u32,
    branch: usize,
    /// It is there only `if` something, on the same line.
    sometimes: bool,
}

struct Reader<'a> {
    tokens: &'a [Token<'a>],
    at: usize,
    frames: Vec<Frame>,
    /// Each branch, by the one it is in; the first is what is there for every system.
    branches: Vec<usize>,
    /// The class of the formula, or the token of the cask.
    name: Option<(Sort, &'a str)>,
    versions: Vec<Said<&'a str>>,
    /// The version that Homebrew finds in each address, when it can be told here.
    addresses: Vec<Said<Option<&'a str>>>,
    revisions: Vec<Said<u32>>,
    schemes: Vec<Said<u32>>,
    has_head: bool,
    auto_updates: bool,
}

/// What a formula or a cask has that is about something else than its own version.
const BESIDE: [&str; 18] = [
    "bottle",
    "caveats",
    "devel",
    "fails_with",
    "go_resource",
    "head",
    "livecheck",
    "patch",
    "pour_bottle?",
    "postflight",
    "post_install",
    "preflight",
    "resource",
    "service",
    "test",
    "uninstall_postflight",
    "uninstall_preflight",
    "url",
];

/// The words after which another statement begins.
const BEFORE_ANOTHER: [&str; 5] = ["begin", "do", "else", "ensure", "then"];

/// Whether the word that comes after `before` is a name, whatever the word.
fn names(before: What<'_>) -> bool {
    matches!(
        before,
        What::Sign(b'.' | b':') | What::Word("def" | "alias")
    )
}

/// Whether what comes after `before` belongs to it, and is not an `if` after a statement.
fn asks_for_more(before: What<'_>) -> bool {
    match before {
        What::Sign(sign) => !matches!(sign, b')' | b']' | b'}'),
        What::Word(word) => tokens::is_open_ended(word),
        What::Label(_) => true,
        _ => false,
    }
}

impl<'a> Reader<'a> {
    fn new(tokens: &'a [Token<'a>]) -> Reader<'a> {
        Reader {
            tokens,
            at: 0,
            frames: Vec::new(),
            branches: vec![0],
            name: None,
            versions: Vec::new(),
            addresses: Vec::new(),
            revisions: Vec::new(),
            schemes: Vec::new(),
            has_head: false,
            auto_updates: false,
        }
    }

    fn what(&self, at: usize) -> What<'a> {
        self.tokens.get(at).map_or(What::Line, |token| token.what)
    }

    fn line(&self, at: usize) -> u32 {
        let token = self.tokens.get(at).or(self.tokens.last());
        token.map_or(1, |token| token.line)
    }

    fn place(&self) -> Place {
        self.frames.last().map_or(Place::Outside, |f| f.place)
    }

    fn branch(&self) -> usize {
        self.frames.last().map_or(0, |f| f.branch)
    }

    fn new_branch(&mut self, within: usize) -> usize {
        self.branches.push(within);
        self.branches.len() - 1
    }

    fn open(&mut self, closed_by: Option<u8>, place: Place, branch: usize) -> Result<(), Unknown> {
        if self.frames.len() == DEEPEST {
            return Err(Unknown::Form(self.line(self.at)));
        }
        self.frames.push(Frame {
            closed_by,
            place,
            branch,
            awaits_do: false,
        });
        Ok(())
    }

    fn close(&mut self, with: Option<u8>) -> Result<(), Unknown> {
        match self.frames.pop() {
            Some(frame) if frame.closed_by == with => Ok(()),
            _ => Err(Unknown::Form(self.line(self.at))),
        }
    }

    /// Whether what is at `at` ends a statement: a line that the next one goes on with a dot
    /// does not.
    fn ends(&self, at: usize) -> bool {
        match self.what(at) {
            What::Line => !matches!(self.what(at + 1), What::Sign(b'.')),
            What::Sign(b';') => true,
            _ => false,
        }
    }

    /// Goes through the file once.
    fn run(&mut self) -> Result<(), Unknown> {
        // Whether a statement begins here, its first word, and what was just before.
        let mut begins = true;
        let mut first = "";
        let mut before = What::Line;
        while self.at < self.tokens.len() {
            let what = self.what(self.at);
            if begins {
                first = "";
                if let What::Word(word) = what {
                    first = word;
                    self.statement(word)?;
                }
            }
            let named = names(before);
            let mut next = false;
            match what {
                What::Line => {
                    let bracket = self.frames.last().and_then(|f| f.closed_by);
                    let goes_on = match before {
                        What::Sign(sign) => !matches!(sign, b')' | b']' | b'}' | b';'),
                        _ => false,
                    };
                    next = begins || (self.ends(self.at) && !goes_on);
                    next &= !matches!(bracket, Some(b')' | b']'));
                    if next && let Some(frame) = self.frames.last_mut() {
                        frame.awaits_do = false;
                    }
                }
                What::Sign(b';') => next = true,
                What::Sign(b'(') => self.open(Some(b')'), Place::Beside, 0)?,
                What::Sign(b'[') => self.open(Some(b']'), Place::Beside, 0)?,
                What::Sign(b'{') => {
                    // `on_macos { … }` is a block too, and nobody writes it so.
                    let place = match self.place() {
                        Place::Inside | Place::Strange => Place::Strange,
                        _ => Place::Beside,
                    };
                    self.open(Some(b'}'), place, 0)?;
                    next = true;
                }
                What::Sign(sign @ (b')' | b']' | b'}')) => self.close(Some(sign))?,
                // The names a block gives to what it is about.
                What::Sign(b'|') if begins => {
                    while !matches!(self.what(self.at + 1), What::Sign(b'|') | What::Line) {
                        self.at += 1;
                    }
                    self.at += 1;
                    next = true;
                }
                What::Word(word) if !named => next = self.keyword(word, first, begins, before)?,
                _ => {}
            }
            before = if next { What::Line } else { self.what(self.at) };
            begins = next;
            self.at += 1;
        }
        match self.frames.is_empty() {
            true => Ok(()),
            false => Err(Unknown::Form(self.line(self.at))),
        }
    }

    /// What a word opens or closes; returns whether a statement begins after it.
    fn keyword(
        &mut self,
        word: &str,
        first: &'a str,
        begins: bool,
        before: What<'_>,
    ) -> Result<bool, Unknown> {
        // `x if y` closes nothing, `x = if y` does.
        let opens = begins
            || match before {
                What::Line | What::Label(_) => true,
                What::Sign(sign) => !matches!(sign, b')' | b']' | b'}'),
                What::Word(word) => tokens::is_open_ended(word),
                _ => false,
            };
        let (place, branch) = (self.place(), self.branch());
        let block = |usual| match place {
            Place::Inside if begins => usual,
            Place::Strange => Place::Strange,
            _ => Place::Beside,
        };
        match word {
            "if" | "unless" | "case" if opens || word == "case" => {
                let branch = self.new_branch(branch);
                self.open(None, block(Place::Inside), branch)?;
            }
            "while" | "until" | "for" if opens || word == "for" => {
                self.open(None, block(Place::Strange), branch)?;
                if let Some(frame) = self.frames.last_mut() {
                    frame.awaits_do = true;
                }
            }
            "begin" => self.open(None, block(Place::Strange), branch)?,
            "do" => {
                if let Some(frame) = self.frames.last_mut()
                    && std::mem::take(&mut frame.awaits_do)
                {
                    return Ok(true);
                }
                self.block(first)?;
            }
            "def" => {
                if !self.is_short_method() {
                    self.open(None, Place::Beside, 0)?;
                }
            }
            "module" => {
                let place = match place {
                    Place::Outside => Place::Outside,
                    _ => Place::Beside,
                };
                self.open(None, place, 0)?;
            }
            "class" => self.class()?,
            "elsif" | "else" | "when" | "ensure" | "rescue" => {
                let line = self.line(self.at);
                match self.frames.last() {
                    Some(frame) if frame.closed_by.is_none() => {}
                    // `x rescue y`.
                    _ if word == "rescue" => return Ok(false),
                    _ => return Err(Unknown::Form(line)),
                }
                if begins && word != "rescue" && place == Place::Inside {
                    let branch = self.new_branch(self.branches[branch]);
                    if let Some(frame) = self.frames.last_mut() {
                        frame.branch = branch;
                    }
                }
            }
            "end" => self.close(None)?,
            _ => {}
        }
        Ok(BEFORE_ANOTHER.contains(&word))
    }

    /// The block of a statement that begins with `first`.
    fn block(&mut self, first: &'a str) -> Result<(), Unknown> {
        let (place, branch) = (self.place(), self.branch());
        let (place, branch) = match place {
            Place::Outside if first == "cask" => (Place::Inside, 0),
            Place::Outside | Place::Beside => (Place::Beside, 0),
            _ if BESIDE.contains(&first) || first.ends_with("_steps") => (Place::Beside, 0),
            Place::Strange => (Place::Strange, branch),
            Place::Inside if first == "stable" => (Place::Inside, branch),
            // `on_macos`, `on_arm`, `on_ventura :or_newer`; the language of a cask.
            Place::Inside if first.starts_with("on_") || first == "language" => {
                (Place::Inside, self.new_branch(branch))
            }
            Place::Inside => (Place::Strange, branch),
        };
        self.open(None, place, branch)
    }

    /// `def name = …`, which no `end` closes.
    fn is_short_method(&self) -> bool {
        // Far more than any of them: what a stranger writes is not read twice.
        const FARTHEST: usize = 100;
        let mut depth = 0u32;
        let mut named = false;
        for at in self.at + 1..self.at + FARTHEST {
            match self.what(at) {
                What::Sign(b'(') => depth += 1,
                What::Sign(b')') => depth = depth.saturating_sub(1),
                What::Line | What::Sign(b';') => return false,
                // `def name=(value)` is the method that gives it a value.
                What::Sign(b'=') if depth == 0 => {
                    return named && self.tokens[at].spaced;
                }
                What::Word(_) => named = true,
                _ => {}
            }
        }
        false
    }

    /// `class Name < Formula` is the formula; another class is something it uses.
    fn class(&mut self) -> Result<(), Unknown> {
        let at = self.at;
        let name = match (self.what(at + 1), self.what(at + 2), self.what(at + 3)) {
            (What::Word(name), What::Sign(b'<'), What::Word("Formula")) => name,
            _ => return self.open(None, Place::Beside, 0),
        };
        if self.place() != Place::Outside || !self.ends(at + 4) {
            return self.open(None, Place::Beside, 0);
        }
        self.is(Sort::Formula, name)?;
        self.open(None, Place::Inside, 0)
    }

    fn is(&mut self, sort: Sort, name: &'a str) -> Result<(), Unknown> {
        match self.name.replace((sort, name)) {
            Some(_) => Err(Unknown::Several),
            None => Ok(()),
        }
    }

    /// What a statement says of the version, when it is one that does.
    fn statement(&mut self, word: &'a str) -> Result<(), Unknown> {
        let at = self.at;
        match (self.place(), word) {
            (Place::Outside, "cask") => {
                let (What::Text(token), What::Word("do")) = (self.what(at + 1), self.what(at + 2))
                else {
                    return Err(Unknown::Form(self.line(at)));
                };
                self.is(Sort::Cask, token)
            }
            (Place::Strange, "version") => Err(Unknown::Computed(self.line(at))),
            (Place::Strange, "url") => {
                self.say(None, at, |reader| &mut reader.addresses);
                Ok(())
            }
            (Place::Inside, "version") => {
                let (version, end) = match (self.what(at + 1), self.what(at + 2)) {
                    (What::Text(version), _) => (version, at + 2),
                    (What::Symbol("latest"), _) => ("latest", at + 2),
                    (What::Sign(b'('), What::Text(version)) => (version, at + 4),
                    _ => return Err(Unknown::Computed(self.line(at))),
                };
                if !self.is_over(end) {
                    return Err(Unknown::Computed(self.line(at)));
                }
                self.say(version, end, |reader| &mut reader.versions);
                Ok(())
            }
            (Place::Inside, "revision" | "version_scheme") => {
                let (number, end) = (self.what(at + 1), at + 2);
                let number = match number {
                    What::Number(number) if self.is_over(end) => number.parse().ok(),
                    _ => None,
                };
                let number = number.ok_or(Unknown::Computed(self.line(at)))?;
                self.say(number, end, |reader| match word {
                    "revision" => &mut reader.revisions,
                    _ => &mut reader.schemes,
                });
                Ok(())
            }
            (Place::Inside, "url") => {
                self.address();
                Ok(())
            }
            (Place::Inside, "auto_updates") => {
                self.auto_updates |= matches!(self.what(at + 1), What::Word("true"));
                Ok(())
            }
            (Place::Inside, "head") => {
                self.has_head = true;
                Ok(())
            }
            _ => Ok(()),
        }
    }

    /// Whether a statement stops at `at`, but for an `if` after it.
    fn is_over(&self, at: usize) -> bool {
        self.ends(at) || matches!(self.what(at), What::Word("if" | "unless"))
    }

    /// Notes what a statement, which stops at `end`, says.
    fn say<T>(&mut self, what: T, end: usize, to: impl Fn(&mut Self) -> &mut Vec<Said<T>>) {
        let said = Said {
            what,
            line: self.line(self.at),
            branch: self.branch(),
            sometimes: matches!(self.what(end), What::Word("if" | "unless")),
        };
        to(self).push(said);
    }

    /// `url "…", tag: "v1.2"`. Known only when nothing is done to either text (`.sub(…)`, `+`,
    /// another text), and when every option has its name: `**options` can hold a tag.
    fn address(&mut self) {
        let mut at = self.at + 1;
        let bracket = self.what(at) == What::Sign(b'(');
        at += usize::from(bracket);
        // Between brackets, a line that ends is nothing.
        let past_line = |at: usize| at + usize::from(bracket && self.what(at) == What::Line);
        at = past_line(at);
        // Whether an argument stops at `at`.
        let stops = |at: usize| match self.what(past_line(at)) {
            What::Sign(b',') => true,
            What::Sign(b')') => bracket,
            _ => !bracket && self.is_over(at),
        };
        let mut known = stops(at + 1);
        let mut address = match self.what(at) {
            What::Text(address) => version_of_address(address),
            _ => None,
        };
        let mut depth = 0u32;
        // To its end, over the lines it goes on to. Where another statement begins, it ends:
        // each address would read all of those that come after it otherwise.
        while at < self.tokens.len() {
            let before = self.what(at - 1);
            match self.what(at) {
                What::Word(word) if BEFORE_ANOTHER.contains(&word) && !names(before) => {
                    known = false;
                    break;
                }
                What::Word("if" | "unless") if depth == 0 && !names(before) => {
                    known &= stops(at) && !asks_for_more(before);
                    break;
                }
                What::Sign(b')') if bracket && depth == 0 => {
                    at += 1;
                    known &= self.is_over(at);
                    break;
                }
                What::Sign(b'(' | b'[' | b'{') => depth += 1,
                What::Sign(b')' | b']' | b'}') => depth = depth.saturating_sub(1),
                What::Sign(b',') if depth == 0 => {
                    let next = at + 1 + usize::from(self.what(at + 1) == What::Line);
                    // One more after the last argument.
                    if bracket && self.what(next) == What::Sign(b')') {
                        at = next;
                        continue;
                    }
                    let (option, value) = match (self.what(next), self.what(next + 1)) {
                        (What::Label(option), _) => (option, next + 1),
                        // As it was written before: `:tag => "v1.2"`.
                        (What::Symbol(option), What::Sign(b'~')) => (option, next + 2),
                        _ => {
                            known = false;
                            break;
                        }
                    };
                    if option == "tag" {
                        address = match self.what(value) {
                            What::Text(tag) if stops(value + 1) => version_of_tag(tag),
                            _ => None,
                        };
                    }
                }
                What::Sign(b';') => break,
                What::Line if depth == 0 && !bracket => match before {
                    What::Sign(b')' | b']' | b'}') if self.ends(at) => break,
                    What::Sign(_) => {}
                    _ if self.ends(at) => {
                        known &= !asks_for_more(before);
                        break;
                    }
                    _ => {}
                },
                _ => {}
            }
            at += 1;
        }
        let address = address.filter(|_| known);
        self.say(address, at, |reader| &mut reader.addresses);
    }

    /// A number that must be the same for every system, `0` when there is none.
    fn number(&self, all: &[Said<u32>]) -> Result<u32, Unknown> {
        let Some(first) = all.first() else {
            return Ok(0);
        };
        let everywhere = |said: &Said<u32>| said.branch == 0 && !said.sometimes;
        match all.iter().all(|said| said.what == first.what) && all.iter().any(everywhere) {
            true => Ok(first.what),
            false => Err(Unknown::Differs),
        }
    }

    /// What all of it comes to.
    fn found(&self) -> Result<Found, Unknown> {
        let (sort, name) = self.name.ok_or(Unknown::Neither)?;
        if !valid_name(name) {
            return Err(Unknown::Neither);
        }
        let mut version: Option<&str> = None;
        let mut take = |other: &'a str| match version.replace(other) {
            Some(first) if first != other => Err(Unknown::Differs),
            _ => Ok(()),
        };
        for said in &self.versions {
            if !(usable(said.what) || (sort == Sort::Cask && said.what == "latest")) {
                return Err(Unknown::Computed(said.line));
            }
            take(said.what)?;
        }
        // Homebrew finds the version of a formula in its address when it is not said.
        let mut said_in = vec![false; self.branches.len()];
        for said in self.versions.iter().filter(|said| !said.sometimes) {
            said_in[said.branch] = true;
        }
        let is_said = |mut branch: usize| {
            while branch != 0 && !said_in[branch] {
                branch = self.branches[branch];
            }
            said_in[branch]
        };
        for said in &self.addresses {
            if sort == Sort::Formula && !is_said(said.branch) {
                take(said.what.ok_or(Unknown::Computed(said.line))?)?;
            }
        }
        let version = version.ok_or(match self.has_head {
            true => Unknown::Head,
            false => Unknown::Unsaid,
        })?;
        Ok(Found {
            sort,
            name: name.to_owned(),
            version: version.to_owned(),
            revision: self.number(&self.revisions)?,
            version_scheme: self.number(&self.schemes)?,
            auto_updates: self.auto_updates,
        })
    }
}

/// `1.2.3` at the end of `text`, after something without any digit; at least two numbers.
fn version_at_end(text: &str) -> Option<&str> {
    let version = &text[text.find(|c: char| c.is_ascii_digit())?..];
    let numbers = version.split('.');
    let plain = |number: &str| !number.is_empty() && number.bytes().all(|b| b.is_ascii_digit());
    (numbers.clone().count() > 1 && numbers.clone().all(plain)).then_some(version)
}

/// The version of a tag: `v1.2.3`, `cli-1.2.3`. Not that of `v1.2.3-beta`, where what
/// Homebrew makes of it takes all its rules.
pub(crate) fn version_of_tag(tag: &str) -> Option<&str> {
    let before = tag.rsplit('/').next()?;
    version_at_end(before).filter(|v| usable(v))
}

/// The name of a file without what an archive, or a program, ends with.
fn without_ending(file: &str) -> Option<&str> {
    const ENDINGS: &str = ".tar.gz .tar.xz .tar.bz2 .tar.zst .tar.lz .tar .tgz .txz .tbz .tbz2 \
        .zip .gz .xz .bz2 .zst .7z .jar .dmg .pkg .deb .rpm .exe";
    let mut endings = ENDINGS.split_whitespace();
    endings.find_map(|ending| file.strip_suffix(ending))
}

/// The version that is in a path, when there is no other one.
fn only_version(path: &str) -> Option<&str> {
    // What can follow a version and is no part of it, as it begins: a system, a processor, a
    // kind of file.
    const ASIDE: &str = "linux darwin mac osx apple win unknown musl gnu amd64 x86 x64 64bit \
        i386 i686 386 arm aarch64 universal src source orig dist bin all any noarch full release \
        static standalone cli";
    let mut only = None;
    for place in path.split('/') {
        let place = without_ending(place).unwrap_or(place);
        let mut pieces = place.split(['-', '_', '@']).peekable();
        while let Some(piece) = pieces.next() {
            let piece = piece.strip_prefix(['v', 'V']).unwrap_or(piece);
            let after = piece.trim_start_matches(|c: char| c.is_ascii_digit() || c == '.');
            let version = piece[..piece.len() - after.len()].trim_end_matches('.');
            if version.starts_with('.') || version_at_end(version).is_none() {
                continue;
            }
            let next = match after {
                "" => pieces.peek().copied().unwrap_or_default(),
                after => after,
            };
            let next = next.to_ascii_lowercase();
            let mut aside = ASIDE.split_whitespace();
            if !(next.is_empty() || aside.any(|known| next.starts_with(known)))
                || only.replace(version).is_some_and(|other| other != version)
            {
                return None;
            }
        }
    }
    only.filter(|version| usable(version))
}

/// The version that Homebrew finds in an address, where nothing else can be one: a release of
/// GitHub under a tag that is a version, the sources of a tag, `name-1.2.3.tar.gz`; else the
/// only version that is in it.
pub(crate) fn version_of_address(address: &str) -> Option<&str> {
    let (_, path) = address.split_once("://")?;
    // `R16B`, a version of Erlang, and `2026-12-24` come before the others.
    let erlang = |w: &[u8]| {
        matches!(w[0], b'_' | b'-') && w[1].eq_ignore_ascii_case(&b'r') && w[2].is_ascii_digit()
    };
    let date = |w: &[u8]| (0..7).all(|at| w[at].is_ascii_digit() != (at == 4)) && w[4] == b'-';
    if path.contains(['?', '#', '%', ' '])
        || path.as_bytes().windows(3).any(erlang)
        || path.as_bytes().windows(7).any(date)
    {
        return None;
    }
    let (rest, file) = path.rsplit_once('/')?;
    let github = path.strip_prefix("github.com/");
    if github.is_some()
        && let Some((repository, tag)) = rest.rsplit_once('/')
        && repository.ends_with("/releases/download")
    {
        let before = tag.trim_end_matches(|c: char| c.is_ascii_digit() || c == '.');
        if matches!(before, "" | "v" | "V" | "r" | "v_" | "r_") {
            return version_of_tag(tag);
        }
    }
    if let Some(name) = without_ending(file) {
        let source = rest.ends_with("/archive") || rest.ends_with("/archive/refs/tags");
        let version = match name.rsplit_once('-') {
            _ if github.is_some() && source => Some(name),
            // `name-1.2-3.4` can be read in several ways.
            Some((name, version)) => {
                let numbered = |part: &str| part.starts_with(|c: char| c.is_ascii_digit());
                let plain = numbered(version) && !name.split(['-', '.']).any(numbered);
                plain.then_some(version)
            }
            None => None,
        };
        if let Some(version) = version.and_then(version_of_tag) {
            return Some(version);
        }
    }
    // Not the host.
    only_version(path.split_once('/')?.1)
}

#[cfg(test)]
mod tests;
