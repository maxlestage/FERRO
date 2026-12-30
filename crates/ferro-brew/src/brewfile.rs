//! `Brewfile`: the list of what a machine has, which `brew bundle` reads as a program
//! in Ruby. FERRO reads those that are only a list, conditions on the system
//! included, and refuses the others rather than skipping what it does not follow.

use std::collections::{BTreeMap, BTreeSet};

use serde_json::{Map, Value};

use crate::survey::{Fate, Formula, Reason, Survey};
use crate::valid_name;

/// What a Brewfile asks for on one system.
#[derive(Clone, PartialEq, Debug, Default)]
pub struct Brewfile {
    pub taps: Vec<TapEntry>,
    pub formulas: Vec<FormulaEntry>,
    pub casks: Vec<CaskEntry>,
    /// What FERRO does not install: extensions of editors, packages of languages…
    pub others: Vec<OtherEntry>,
}

/// `tap "user/repo", "https://…"`
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct TapEntry {
    pub line: usize,
    pub name: String,
    /// May hold `#{ENV.fetch("NAME")}`, as it is written.
    pub url: Option<String>,
}

/// `brew "name", …`
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct FormulaEntry {
    pub line: usize,
    /// `jq`, or `user/repo/name`.
    pub name: String,
    /// `HEAD`, or options to compile it with, without their dashes.
    pub args: Vec<String>,
    pub link: Option<Link>,
    pub restart_service: Option<Restart>,
    pub start_service: Option<bool>,
    /// To unlink before it is installed.
    pub conflicts_with: Vec<String>,
    /// A command of the shell to run afterwards: to show to the user first.
    pub postinstall: Option<String>,
    /// Where to write its version.
    pub version_file: Option<String>,
    pub pin: bool,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Link {
    Yes,
    No,
    /// Even over files of others.
    Overwrite,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Restart {
    No,
    /// When it was installed or upgraded.
    Changed,
    Always,
}

/// `cask "token", …`
#[derive(Clone, PartialEq, Debug)]
pub struct CaskEntry {
    pub line: usize,
    pub token: String,
    /// `user/repo`, when it says one.
    pub tap: Option<String>,
    /// Its own arguments and those of the `cask_args` before it (`appdir`…).
    pub args: BTreeMap<String, Value>,
    /// Upgraded even if it does so by itself.
    pub greedy: bool,
    pub postinstall: Option<String>,
    pub pin: bool,
}

/// `vscode "publisher.extension"`, `mas "Name", id: 123`…
#[derive(Clone, PartialEq, Debug)]
pub struct OtherEntry {
    pub line: usize,
    pub kind: String,
    pub name: String,
    pub options: BTreeMap<String, Value>,
}

/// Why a Brewfile is refused.
#[derive(Clone, PartialEq, Eq, Debug, thiserror::Error)]
#[error("line {line}: {problem}")]
pub struct BrewfileError {
    pub line: usize,
    pub problem: String,
}

pub const OTHERS: [&str; 9] = [
    "mas", "vscode", "go", "npm", "krew", "cargo", "uv", "flatpak", "winget",
];

/// Lists in lists, deeper than any Brewfile has.
const DEPTH: usize = 16;

/// An entry where it is written, whatever the system it is for.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Written {
    /// `tap`, `brew`, `cask` or one of the others.
    pub kind: String,
    /// As in [`Brewfile`].
    pub name: String,
    /// Its lines, the first being 1.
    pub first: usize,
    pub last: usize,
}

#[derive(Clone, PartialEq, Debug)]
enum Token {
    /// `brew`, `OS.mac?`
    Word(String),
    /// `args:`
    Key(String),
    Text(String),
    /// `:changed`
    Symbol(String),
    Number(i64),
    /// One of `()[]{},`
    Mark(char),
    /// `=>`
    Arrow,
    /// The end of a line, or `;`.
    End,
}

fn ruby(line: usize, what: &str) -> BrewfileError {
    BrewfileError {
        line,
        problem: format!(
            "`{what}` is Ruby code, which FERRO does not run: only lists of packages are read"
        ),
    }
}

fn problem<T>(line: usize, problem: impl Into<String>) -> Result<T, BrewfileError> {
    Err(BrewfileError {
        line,
        problem: problem.into(),
    })
}

/// Adds the tokens of `text`, each with its line, up to what cannot be one.
fn read_tokens(text: &str, tokens: &mut Vec<(usize, Token)>) -> Result<(), BrewfileError> {
    let chars: Vec<char> = text.chars().collect();
    let word = |c: char| c.is_ascii_alphanumeric() || c == '_';
    let mut line = 1;
    let mut at = 0;
    while let Some(&c) = chars.get(at) {
        let next = chars.get(at + 1).copied();
        let start = line;
        let token = match c {
            '\n' => {
                line += 1;
                at += 1;
                Token::End
            }
            ';' => {
                at += 1;
                Token::End
            }
            c if c.is_whitespace() => {
                at += 1;
                continue;
            }
            // A line that goes on.
            '\\' if next == Some('\n') => {
                line += 1;
                at += 2;
                continue;
            }
            '#' => {
                while chars.get(at).is_some_and(|c| *c != '\n') {
                    at += 1;
                }
                continue;
            }
            '(' | ')' | '[' | ']' | '{' | '}' | ',' => {
                at += 1;
                Token::Mark(c)
            }
            '=' if next == Some('>') => {
                at += 2;
                Token::Arrow
            }
            '"' | '\'' => {
                let text = string(&chars, &mut at, &mut line)?;
                if chars.get(at) == Some(&':') && chars.get(at + 1) != Some(&':') {
                    at += 1;
                    Token::Key(text)
                } else {
                    Token::Text(text)
                }
            }
            ':' if next.is_some_and(word) => {
                at += 1;
                let from = at;
                while chars.get(at).is_some_and(|c| word(*c)) {
                    at += 1;
                }
                Token::Symbol(chars[from..at].iter().collect())
            }
            c if c.is_ascii_digit() => {
                let from = at;
                while chars.get(at).is_some_and(|c| word(*c)) {
                    at += 1;
                }
                let digits: String = chars[from..at].iter().filter(|c| **c != '_').collect();
                match digits.parse() {
                    Ok(number) => Token::Number(number),
                    Err(_) => return problem(line, format!("`{digits}` is not a number")),
                }
            }
            c if word(c) => {
                let from = at;
                loop {
                    while chars.get(at).is_some_and(|c| word(*c)) {
                        at += 1;
                    }
                    // `OS.mac?`, `Hardware::CPU.arm?`
                    let step = match (chars.get(at), chars.get(at + 1)) {
                        (Some('.'), _) => 1,
                        (Some(':'), Some(':')) => 2,
                        _ => break,
                    };
                    if !chars.get(at + step).is_some_and(|c| word(*c)) {
                        break;
                    }
                    at += step;
                }
                if chars.get(at) == Some(&'?') {
                    at += 1;
                }
                let text: String = chars[from..at].iter().collect();
                if chars.get(at) == Some(&':') && chars.get(at + 1) != Some(&':') {
                    at += 1;
                    Token::Key(text)
                } else {
                    Token::Word(text)
                }
            }
            other => return Err(ruby(line, &other.to_string())),
        };
        tokens.push((start, token));
    }
    tokens.push((line, Token::End));
    Ok(())
}

/// A string that starts at `at`, without its quotes.
fn string(chars: &[char], at: &mut usize, line: &mut usize) -> Result<String, BrewfileError> {
    let start = *line;
    let quote = chars[*at];
    let mut text = String::new();
    *at += 1;
    while let Some(&c) = chars.get(*at) {
        *at += 1;
        let next = chars.get(*at).copied();
        match c {
            c if c == quote => return Ok(text),
            '\\' if quote == '\'' => match next {
                Some(escaped @ ('\'' | '\\')) => {
                    text.push(escaped);
                    *at += 1;
                }
                _ => text.push('\\'),
            },
            '\\' => {
                text.push(match next {
                    Some('n') => '\n',
                    Some('t') => '\t',
                    Some(escaped @ ('"' | '\'' | '\\' | '#' | '$' | '@')) => escaped,
                    other => {
                        let other = other.unwrap_or(' ');
                        return problem(*line, format!("`\\{other}` is not read in a string"));
                    }
                });
                *at += 1;
            }
            // Left as it is written: whoever uses it says what the variable holds.
            '#' if quote == '"' && next == Some('{') => match variable(&chars[*at - 1..]) {
                Some(length) => {
                    text.extend(&chars[*at - 1..*at - 1 + length]);
                    *at += length - 1;
                }
                None => return Err(ruby(*line, "#{…}")),
            },
            // `"#$HOME"`: a variable of Ruby too.
            '#' if quote == '"' && matches!(next, Some('$' | '@')) => {
                return Err(ruby(*line, if next == Some('$') { "#$" } else { "#@" }));
            }
            '\n' => {
                *line += 1;
                text.push('\n');
            }
            c => text.push(c),
        }
    }
    problem(start, "this string does not end")
}

/// The length of `#{ENV.fetch("NAME")}`, if `chars` starts with it.
fn variable(chars: &[char]) -> Option<usize> {
    let start: Vec<char> = "#{ENV.fetch(".chars().collect();
    let rest = chars.strip_prefix(start.as_slice())?;
    let quote = *rest.first().filter(|c| matches!(c, '"' | '\''))?;
    let name = rest[1..]
        .iter()
        .take_while(|c| c.is_ascii_alphanumeric() || **c == '_')
        .count();
    let end = [quote, ')', '}'];
    (name > 0 && rest[1 + name..].starts_with(&end)).then_some(start.len() + 1 + name + end.len())
}

/// The arguments of a line: those in order, and those with a name.
#[derive(Default)]
struct Arguments {
    values: Vec<Value>,
    options: Map<String, Value>,
}

struct Parser {
    tokens: Vec<(usize, Token)>,
    at: usize,
    linux: bool,
    arm: bool,
    /// The entries read so far, those for another system included.
    written: Vec<Written>,
}

impl Parser {
    fn line(&self) -> usize {
        self.tokens
            .get(self.at)
            .or(self.tokens.last())
            .map_or(1, |(line, _)| *line)
    }

    fn peek(&self) -> Option<&Token> {
        self.tokens.get(self.at).map(|(_, token)| token)
    }

    fn next(&mut self) -> Option<Token> {
        let token = self.peek().cloned();
        self.at += 1;
        token
    }

    fn take(&mut self, token: &Token) -> bool {
        let found = self.peek() == Some(token);
        self.at += usize::from(found);
        found
    }

    fn skip_ends(&mut self) {
        while self.take(&Token::End) {}
    }

    /// `OS.mac?` and the three others, nothing else.
    fn condition(&mut self) -> Result<bool, BrewfileError> {
        let line = self.line();
        match self.next() {
            Some(Token::Word(word)) => match word.as_str() {
                "OS.mac?" => Ok(!self.linux),
                "OS.linux?" => Ok(self.linux),
                "Hardware::CPU.arm?" => Ok(self.arm),
                "Hardware::CPU.intel?" => Ok(!self.arm),
                other => Err(ruby(line, other)),
            },
            _ => Err(ruby(line, "if")),
        }
    }

    fn end_of_line(&mut self) -> Result<(), BrewfileError> {
        let line = self.line();
        match self.next() {
            Some(Token::End) | None => Ok(()),
            Some(token) => Err(ruby(line, &shown(&token))),
        }
    }

    fn arguments(&mut self) -> Result<Arguments, BrewfileError> {
        let mut arguments = Arguments::default();
        let closed = self.take(&Token::Mark('('));
        loop {
            if closed {
                self.skip_ends();
                if self.take(&Token::Mark(')')) {
                    break;
                }
            }
            if let Some((key, value)) = self.pair(0)? {
                arguments.options.insert(key, value);
            } else {
                match self.value(0)? {
                    Value::Object(options) => arguments.options.extend(options),
                    value => arguments.values.push(value),
                }
            }
            if closed {
                self.skip_ends();
            }
            if self.take(&Token::Mark(',')) {
                self.skip_ends();
                continue;
            }
            if closed && !self.take(&Token::Mark(')')) {
                return problem(self.line(), "a `)` is missing");
            }
            break;
        }
        Ok(arguments)
    }

    /// `key: value` or `:key => value`; `None` for a value alone.
    fn pair(&mut self, depth: usize) -> Result<Option<(String, Value)>, BrewfileError> {
        let key = match self.peek() {
            Some(Token::Key(key)) => key.clone(),
            Some(Token::Symbol(key) | Token::Text(key))
                if matches!(self.tokens.get(self.at + 1), Some((_, Token::Arrow))) =>
            {
                let key = key.clone();
                self.at += 1;
                key
            }
            _ => return Ok(None),
        };
        self.at += 1;
        self.skip_ends();
        Ok(Some((key, self.value(depth)?)))
    }

    fn value(&mut self, depth: usize) -> Result<Value, BrewfileError> {
        let line = self.line();
        if depth > DEPTH {
            return problem(line, "too many lists inside one another");
        }
        Ok(match self.next() {
            Some(Token::Text(text) | Token::Symbol(text)) => Value::String(text),
            Some(Token::Number(number)) => Value::from(number),
            Some(Token::Word(word)) => match word.as_str() {
                "true" => Value::Bool(true),
                "false" => Value::Bool(false),
                "nil" => Value::Null,
                other => return Err(ruby(line, other)),
            },
            Some(Token::Mark('[')) => {
                let mut items = Vec::new();
                self.items(']', |parser| {
                    items.push(parser.value(depth + 1)?);
                    Ok(())
                })?;
                Value::Array(items)
            }
            Some(Token::Mark('{')) => {
                let mut map = Map::new();
                self.items('}', |parser| {
                    let line = parser.line();
                    let Some((key, value)) = parser.pair(depth + 1)? else {
                        return problem(line, "a name is missing in `{ name: value }`");
                    };
                    map.insert(key, value);
                    Ok(())
                })?;
                Value::Object(map)
            }
            Some(Token::End) | None => return problem(line, "something is missing at the end"),
            Some(token) => return Err(ruby(line, &shown(&token))),
        })
    }

    /// Items between commas, up to `close`.
    fn items(
        &mut self,
        close: char,
        mut item: impl FnMut(&mut Parser) -> Result<(), BrewfileError>,
    ) -> Result<(), BrewfileError> {
        let start = self.line();
        loop {
            self.skip_ends();
            if self.take(&Token::Mark(close)) {
                return Ok(());
            }
            if self.peek().is_none() {
                return problem(start, format!("a `{close}` is missing"));
            }
            item(self)?;
            self.skip_ends();
            if !self.take(&Token::Mark(',')) {
                return if self.take(&Token::Mark(close)) {
                    Ok(())
                } else {
                    problem(self.line(), format!("a `{close}` is missing"))
                };
            }
        }
    }
}

fn shown(token: &Token) -> String {
    match token {
        Token::Word(text) => text.clone(),
        Token::Key(text) => format!("{text}:"),
        Token::Text(text) => format!("\"{text}\""),
        Token::Symbol(text) => format!(":{text}"),
        Token::Number(number) => number.to_string(),
        Token::Mark(mark) => mark.to_string(),
        Token::Arrow => "=>".to_owned(),
        Token::End => "end of line".to_owned(),
    }
}

/// An `if` that is open.
struct Block {
    line: usize,
    /// Whether what is read now counts.
    active: bool,
    /// Whether one of its branches did.
    taken: bool,
    closing: bool,
}

impl Brewfile {
    /// All its entries as they are in the file: what each is, and its name.
    pub fn in_order(&self) -> Vec<(String, String)> {
        let mut all: Vec<(usize, &str, String)> = Vec::new();
        all.extend(self.taps.iter().map(|e| (e.line, "tap", e.name.clone())));
        all.extend({ self.formulas.iter() }.map(|e| (e.line, "brew", e.name.clone())));
        all.extend(self.casks.iter().map(|e| (e.line, "cask", e.full_name())));
        all.extend({ self.others.iter() }.map(|e| (e.line, e.kind.as_str(), e.name.clone())));
        all.sort_by_key(|(line, ..)| *line);
        let all = all.into_iter();
        all.map(|(_, kind, name)| (kind.to_owned(), name)).collect()
    }

    /// Without what the variables of Homebrew say to leave out: each kind with its names.
    pub fn leave_out(&mut self, skipped: impl Fn(&str) -> Option<String>) {
        let names = |kind: &str| -> Vec<String> {
            let names = skipped(&format!("HOMEBREW_BUNDLE_{kind}_SKIP")).unwrap_or_default();
            names.split_whitespace().map(str::to_lowercase).collect()
        };
        let [brews, casks, taps] = ["BREW", "CASK", "TAP"].map(names);
        self.formulas.retain(|e| !brews.contains(&e.name));
        self.casks
            .retain(|e| !casks.contains(&e.token) && !casks.contains(&e.full_name()));
        self.taps.retain(|e| !taps.contains(&e.name));
        let number = |e: &OtherEntry| e.options.get("id").map(Value::to_string);
        self.others.retain(|e| {
            let left = names(&e.kind.to_uppercase());
            !left.contains(&e.name.to_lowercase())
                && !number(e).is_some_and(|id| left.contains(&id))
        });
    }
}

impl CaskEntry {
    /// With its source, when that is not Homebrew's own: `acme/tools/app`.
    pub fn full_name(&self) -> String {
        match &self.tap {
            Some(tap) => format!("{tap}/{}", self.token),
            None => self.token.clone(),
        }
    }
}

/// Reads a Brewfile for one system. What is for another system is read too, and must
/// be right, but left out.
pub fn parse(text: &str, linux: bool, arm: bool) -> Result<Brewfile, BrewfileError> {
    parsed(text, linux, arm).map(|(brewfile, _)| brewfile)
}

/// The entries of a Brewfile for all systems, in their order.
pub fn written(text: &str) -> Result<Vec<Written>, BrewfileError> {
    parsed(text, false, true).map(|(_, written)| written)
}

/// `text` without the entries of `gone`, some of [`written`]. A line of comment that is what
/// `describes` an entry goes with it, as `brew bundle add` and `dump` write it.
pub fn without(
    text: &str,
    gone: &[Written],
    describes: &dyn Fn(&Written) -> Option<String>,
) -> Result<String, BrewfileError> {
    let lines: Vec<&str> = text.split_inclusive('\n').collect();
    let mut dropped = BTreeSet::new();
    for entry in gone {
        dropped.extend(entry.first..=entry.last);
        let above = entry.first - 1;
        let comment = above
            .checked_sub(1)
            .and_then(|at| lines[at].trim().strip_prefix('#'));
        if comment.is_some_and(|c| describes(entry).is_some_and(|d| d.trim() == c.trim())) {
            dropped.insert(above);
        }
    }
    let kept = (1..)
        .zip(&lines)
        .filter(|(line, _)| !dropped.contains(line));
    let kept: String = kept.map(|(_, text)| *text).collect();
    // An entry that shares its lines with something else: all is read again.
    let left: Vec<Written> = { written(text)?.into_iter() }
        .filter(|entry| !gone.contains(entry))
        .collect();
    let same = written(&kept).is_ok_and(|now| {
        now.len() == left.len() && { now.iter().zip(&left) }
            .all(|(a, b)| (&a.kind, &a.name) == (&b.kind, &b.name))
    });
    match (same, gone.first()) {
        (false, Some(entry)) => problem(
            entry.first,
            format!(
                "`{}` is not alone on its line: it is left to you to take it away",
                entry.name
            ),
        ),
        _ => Ok(kept),
    }
}

/// One more entry, with what describes it above it.
pub fn entry_line(kind: &str, name: &str, description: Option<&str>) -> String {
    let mut line = String::new();
    for described in description.into_iter().flat_map(str::lines) {
        line.push_str(&format!("# {described}\n"));
    }
    line.push_str(&format!("{kind} {}\n", quoted(name)));
    line
}

fn parsed(text: &str, linux: bool, arm: bool) -> Result<(Brewfile, Vec<Written>), BrewfileError> {
    let mut tokens = Vec::new();
    let unreadable = read_tokens(text, &mut tokens).err();
    let mut parser = Parser {
        tokens,
        at: 0,
        linux,
        arm,
        written: Vec::new(),
    };
    let result = read(&mut parser);
    match unreadable {
        // The first problem of the file is the one to say.
        Some(problem) if result.is_ok() || parser.at >= parser.tokens.len() => Err(problem),
        _ => result.map(|brewfile| (brewfile, parser.written)),
    }
}

fn read(parser: &mut Parser) -> Result<Brewfile, BrewfileError> {
    let mut brewfile = Brewfile::default();
    let mut cask_args = Map::new();
    let mut blocks: Vec<Block> = Vec::new();
    loop {
        parser.skip_ends();
        let line = parser.line();
        let word = match parser.next() {
            None => break,
            Some(Token::Word(word)) => word,
            Some(token) => return Err(ruby(line, &shown(&token))),
        };
        match word.as_str() {
            "if" | "unless" => {
                let active = parser.condition()? == (word == "if");
                parser.end_of_line()?;
                blocks.push(Block {
                    line,
                    active,
                    taken: active,
                    closing: false,
                });
            }
            "elsif" | "else" | "end" => {
                let condition = word == "elsif" && parser.condition()?;
                parser.end_of_line()?;
                let Some(block) = blocks.last_mut() else {
                    return problem(line, format!("`{word}` without its `if`"));
                };
                if word == "end" {
                    blocks.pop();
                    continue;
                }
                if block.closing {
                    return problem(line, format!("`{word}` after `else`"));
                }
                block.closing = word == "else";
                block.active = !block.taken && (block.closing || condition);
                block.taken |= block.active;
            }
            call if OTHERS.contains(&call)
                || matches!(call, "tap" | "brew" | "cask" | "cask_args") =>
            {
                let arguments = parser.arguments()?;
                let mut active = blocks.iter().all(|b| b.active);
                if parser.take(&Token::Word("if".to_owned())) {
                    active &= parser.condition()?;
                } else if parser.take(&Token::Word("unless".to_owned())) {
                    active &= !parser.condition()?;
                }
                parser.end_of_line()?;
                // Of the end of its line, or of the last word of the file.
                let last = parser.tokens.get(parser.at - 1).or(parser.tokens.last());
                let last = last.map_or(line, |(line, _)| *line);
                let mut read = Brewfile::default();
                let mut args = cask_args.clone();
                entry(&mut read, &mut args, call, line, arguments)?;
                parser
                    .written
                    .extend(read.in_order().into_iter().map(|(kind, name)| Written {
                        kind,
                        name,
                        first: line,
                        last,
                    }));
                if active {
                    cask_args = args;
                    brewfile.taps.append(&mut read.taps);
                    brewfile.formulas.append(&mut read.formulas);
                    brewfile.casks.append(&mut read.casks);
                    // Those that this system never has: as Homebrew, not even said.
                    let linux = parser.linux;
                    read.others.retain(|other| match &*other.kind {
                        "mas" => !linux,
                        "flatpak" => linux,
                        "winget" => false,
                        _ => true,
                    });
                    brewfile.others.append(&mut read.others);
                }
            }
            other => return Err(ruby(line, other)),
        }
    }
    match blocks.last() {
        Some(block) => problem(block.line, "the `end` of this `if` is missing"),
        None => Ok(brewfile),
    }
}

/// The options of an entry, taken one by one: one that is left is not known.
struct Options<'a> {
    line: usize,
    of: &'a str,
    left: Map<String, Value>,
}

impl Options<'_> {
    fn wrong<T>(&self, key: &str, wanted: &str) -> Result<T, BrewfileError> {
        problem(
            self.line,
            format!("`{key}` of {} must be {wanted}", self.of),
        )
    }

    /// `nil` is as good as nothing.
    fn take(&mut self, key: &str) -> Option<Value> {
        self.left.remove(key).filter(|v| !v.is_null())
    }

    fn bool(&mut self, key: &str) -> Result<Option<bool>, BrewfileError> {
        match self.take(key) {
            None => Ok(None),
            Some(Value::Bool(value)) => Ok(Some(value)),
            Some(_) => self.wrong(key, "true or false"),
        }
    }

    fn string(&mut self, key: &str) -> Result<Option<String>, BrewfileError> {
        match self.take(key) {
            None => Ok(None),
            Some(Value::String(value)) => Ok(Some(value)),
            Some(_) => self.wrong(key, "a text"),
        }
    }

    fn strings(&mut self, key: &str) -> Result<Vec<String>, BrewfileError> {
        let texts = match self.take(key) {
            None => return Ok(Vec::new()),
            Some(Value::Array(items)) => items
                .into_iter()
                .map(|item| match item {
                    Value::String(text) => Some(text),
                    _ => None,
                })
                .collect(),
            Some(_) => None,
        };
        match texts {
            Some(texts) => Ok(texts),
            None => self.wrong(key, "a list of texts"),
        }
    }

    fn finish(self) -> Result<(), BrewfileError> {
        match self.left.keys().next() {
            Some(key) => problem(self.line, format!("`{key}` is not known for {}", self.of)),
            None => Ok(()),
        }
    }
}

fn entry(
    brewfile: &mut Brewfile,
    cask_args: &mut Map<String, Value>,
    call: &str,
    line: usize,
    arguments: Arguments,
) -> Result<(), BrewfileError> {
    let mut values = arguments.values.into_iter();
    let mut options = Options {
        line,
        of: call,
        left: arguments.options,
    };
    if call == "cask_args" {
        if values.next().is_some() {
            return problem(line, "`cask_args` takes `name: value` only");
        }
        cask_args.extend(options.left);
        return Ok(());
    }
    let name = match values.next() {
        Some(Value::String(name)) => name,
        _ => return problem(line, format!("`{call}` needs a name between quotes")),
    };
    let url = match values.next() {
        None => None,
        Some(Value::String(url)) if call == "tap" => Some(url),
        // `tap "x", nil`
        Some(Value::Null) if call == "tap" => None,
        Some(_) => return problem(line, format!("`{call}` takes one name only")),
    };
    if values.next().is_some() {
        return problem(line, format!("`{call}` has too many arguments"));
    }
    let wrong = || problem(line, format!("`{name}` is not a name that `{call}` takes"));
    match call {
        "tap" => {
            // Whom the user trusts to run their Ruby: FERRO runs none.
            options.take("trusted");
            options.take("force_auto_update");
            options.finish()?;
            let Some(name) = tap_name(&name) else {
                return wrong();
            };
            brewfile.taps.push(TapEntry { line, name, url });
        }
        "brew" => {
            let (tap, formula) = match split(&name) {
                Some(split) => split,
                None => return wrong(),
            };
            let name = match tap.as_deref() {
                None | Some("homebrew/core" | "homebrew/homebrew") => formula,
                Some(tap) => format!("{tap}/{formula}"),
            };
            options.take("trusted");
            let link = match options.take("link") {
                None => None,
                Some(Value::Bool(true)) => Some(Link::Yes),
                Some(Value::Bool(false)) => Some(Link::No),
                Some(Value::String(text)) if text == "overwrite" => Some(Link::Overwrite),
                Some(_) => return options.wrong("link", "true, false or :overwrite"),
            };
            let restart_service = match options.take("restart_service") {
                None => None,
                Some(Value::Bool(false)) => Some(Restart::No),
                Some(Value::Bool(true)) => Some(Restart::Changed),
                Some(Value::String(text)) if text == "changed" => Some(Restart::Changed),
                Some(Value::String(text)) if text == "always" => Some(Restart::Always),
                Some(_) => {
                    return options.wrong("restart_service", "true, false, :changed or :always");
                }
            };
            let entry = FormulaEntry {
                line,
                name,
                args: options.strings("args")?,
                link,
                restart_service,
                start_service: options.bool("start_service")?,
                conflicts_with: options.strings("conflicts_with")?,
                postinstall: options.string("postinstall")?,
                version_file: options.string("version_file")?,
                pin: options.bool("pin")?.unwrap_or(false),
            };
            options.finish()?;
            brewfile.formulas.push(entry);
        }
        "cask" => {
            let (tap, token) = match split(&name) {
                Some(split) => split,
                None => return wrong(),
            };
            options.take("trusted");
            let mut args = cask_args.clone();
            match options.take("args") {
                None => {}
                Some(Value::Object(own)) => args.extend(own),
                Some(_) => return options.wrong("args", "`{ name: value }`"),
            }
            let entry = CaskEntry {
                line,
                token,
                tap: tap.filter(|t| t != "homebrew/cask"),
                args: args.into_iter().collect(),
                greedy: options.bool("greedy")?.unwrap_or(false),
                postinstall: options.string("postinstall")?,
                pin: options.bool("pin")?.unwrap_or(false),
            };
            options.finish()?;
            brewfile.casks.push(entry);
        }
        kind => {
            if kind == "mas" && !options.left.get("id").is_some_and(Value::is_i64) {
                return problem(line, "`mas` needs the number of the application: `id: 123`");
            }
            brewfile.others.push(OtherEntry {
                line,
                kind: kind.to_owned(),
                name,
                options: options.left.into_iter().collect(),
            });
        }
    }
    Ok(())
}

/// `User/homebrew-Repo` as `user/repo`.
pub fn tap_name(name: &str) -> Option<String> {
    let name = name.to_lowercase();
    let (user, repo) = name.split_once('/')?;
    let repo = repo.strip_prefix("homebrew-").unwrap_or(repo);
    (valid_name(user) && valid_name(repo)).then(|| format!("{user}/{repo}"))
}

/// `user/repo/name` or `name`, in lower case: the tap, if any, and the name.
fn split(name: &str) -> Option<(Option<String>, String)> {
    let name = name.to_lowercase();
    let (tap, name) = match name.rsplit_once('/') {
        Some((tap, name)) => (Some(tap_name(tap)?), name),
        None => (None, name.as_str()),
    };
    valid_name(name).then(|| (tap, name.to_owned()))
}

/// A text as Ruby reads it back.
pub fn quoted(text: &str) -> String {
    let mut out = String::from("\"");
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '"' | '\\' => out.extend(['\\', c]),
            '\n' => out.push_str("\\n"),
            '\t' => out.push_str("\\t"),
            '#' if matches!(chars.peek(), Some('{' | '$' | '@')) => out.push_str("\\#"),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

/// What a Brewfile that is written has.
#[allow(missing_debug_implementations)]
pub struct Dumped<'a> {
    pub taps: bool,
    pub formulas: bool,
    pub casks: bool,
    /// The names of the services that are running.
    pub services: &'a [String],
    /// What says, above it, what a `brew` or a `cask` is.
    pub describe: &'a dyn Fn(&str, &str) -> Option<String>,
    pub trusted: &'a Trusted,
    /// The home directory, which has another name on another machine: written `~`.
    pub home: &'a std::path::Path,
}

/// What the user lets run among the sources that are not Homebrew's own (`brew trust`): FERRO
/// runs none, and writes it down for the Homebrew that will.
#[derive(Clone, PartialEq, Eq, Debug, Default)]
pub struct Trusted {
    pub taps: Vec<String>,
    pub formulas: Vec<String>,
    pub casks: Vec<String>,
    pub commands: Vec<String>,
}

impl Trusted {
    /// From the file of Homebrew (`trust.json`): nothing when it is not there.
    pub fn read(file: &std::path::Path) -> Trusted {
        let text = std::fs::read(file).unwrap_or_default();
        let said: Value = serde_json::from_slice(&text).unwrap_or_default();
        let list = |key: &str| {
            let names = said
                .get(key)
                .and_then(Value::as_array)
                .into_iter()
                .flatten();
            let names = names.filter_map(Value::as_str);
            names.map(|name| name.trim().to_lowercase()).collect()
        };
        Trusted {
            taps: list("trustedtaps"),
            formulas: list("trustedformulae"),
            casks: list("trustedcasks"),
            commands: list("trustedcommands"),
        }
    }

    /// The end of the line of a tap; `written`: the packages and applications that have a line
    /// of their own.
    fn of_tap(&self, name: &str, remote: Option<&str>, written: &[String]) -> String {
        let plain = |address: &str| {
            let address = address.trim_end_matches('/');
            address.trim_end_matches(".git").to_lowercase()
        };
        let remote = remote.map(plain);
        let is = |said: &str| said == name || remote.as_deref() == Some(&*plain(said));
        if self.taps.iter().any(|tap| is(tap)) {
            return ", trusted: true".to_owned();
        }
        let part = |key: &str, trusted: &[String]| {
            let mut items: Vec<&str> = trusted
                .iter()
                .filter_map(|entry| entry.rsplit_once('/'))
                .filter(|(tap, item)| is(tap) && !written.contains(&format!("{name}/{item}")))
                .map(|(_, item)| item)
                .collect();
            items.sort_unstable();
            items.dedup();
            let items: Vec<String> = items.into_iter().map(quoted).collect();
            (!items.is_empty()).then(|| format!("{key}: [{}]", items.join(", ")))
        };
        let parts = [
            part("formulae", &self.formulas),
            part("casks", &self.casks),
            part("commands", &self.commands),
        ];
        let parts: Vec<String> = parts.into_iter().flatten().collect();
        match parts.is_empty() {
            true => String::new(),
            false => format!(", trusted: {{ {} }}", parts.join(", ")),
        }
    }
}

/// The name of an application, with its source when that is not Homebrew's own.
fn cask_name(cask: &crate::survey::Cask) -> String {
    match cask.tap.as_deref() {
        None | Some("homebrew/cask") => cask.token.clone(),
        Some(tap) => format!("{tap}/{}", cask.token),
    }
}

/// A Brewfile of what a Homebrew has, as `brew bundle dump` writes it: what was asked
/// for, without what it needs.
pub fn dump(survey: &Survey, dumped: &Dumped<'_>) -> String {
    let mut lines: Vec<String> = Vec::new();
    let describe = |lines: &mut Vec<String>, kind: &str, name: &str| {
        let text = (dumped.describe)(kind, name).unwrap_or_default();
        lines.extend(text.lines().map(|line| format!("# {line}")));
    };
    let trusted = dumped.trusted;
    let asked = survey.formulas.iter().filter(|f| f.on_request);
    let asked = asked.filter(|_| dumped.formulas).map(full_name);
    let casks = survey.casks.iter().filter(|_| dumped.casks);
    let written: Vec<String> = asked.chain(casks.map(cask_name)).collect();
    for tap in survey.taps.iter().filter(|_| dumped.taps) {
        let default = tap
            .name
            .split_once('/')
            .map(|(user, repo)| format!("https://github.com/{user}/homebrew-{repo}"));
        let mut line = format!("tap {}", quoted(&tap.name));
        let other = tap.remote.as_ref();
        if let Some(remote) = other.filter(|remote| Some(*remote) != default.as_ref()) {
            line.push_str(&format!(", {}", quoted(remote)));
        }
        let remote = tap.remote.as_deref().or(default.as_deref());
        line.push_str(&trusted.of_tap(&tap.name, remote, &written));
        lines.push(line);
    }
    for formula in needed_first(&survey.formulas) {
        if !formula.on_request || !dumped.formulas {
            continue;
        }
        let name = full_name(formula);
        if let Fate::Held {
            reason: Reason::File,
        } = &formula.fate
        {
            lines.push(format!(
                "# {name} {} was installed from a file, which cannot be written here",
                formula.version
            ));
            continue;
        }
        let mut line = format!("brew {}", quoted(&name));
        let mut args: BTreeSet<String> = formula
            .options
            .iter()
            .map(|o| o.trim_start_matches('-').to_owned())
            .collect();
        if formula.version.starts_with("HEAD") {
            args.insert("HEAD".to_owned());
        }
        if !args.is_empty() {
            let args: Vec<String> = args.iter().map(|a| quoted(a)).collect();
            line.push_str(&format!(", args: [{}]", args.join(", ")));
        }
        if dumped.services.contains(&formula.name) {
            line.push_str(", restart_service: :changed");
        }
        if let Some(link) = formula.link {
            line.push_str(&format!(", link: {link}"));
        }
        if formula.pinned.is_some() {
            line.push_str(", pin: true");
        }
        if trusted.formulas.contains(&name) {
            line.push_str(", trusted: true");
        }
        describe(&mut lines, "brew", &name);
        lines.push(line);
    }
    for cask in survey.casks.iter().filter(|_| dumped.casks) {
        let name = cask_name(cask);
        let mut line = format!("cask {}", quoted(&name));
        let args: Vec<String> = cask
            .chosen
            .iter()
            .map(|(key, value)| {
                // The option has another name than what is kept of it.
                let key = if key == "languages" { "language" } else { key };
                let word = key.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_');
                let key = if word { key.to_owned() } else { quoted(key) };
                let below = std::path::Path::new(value).strip_prefix(dumped.home).ok();
                let below = below.and_then(|below| below.to_str());
                let value = match below.filter(|_| key.ends_with("dir")) {
                    Some("") => "~".to_owned(),
                    Some(below) => format!("~/{below}"),
                    None => value.clone(),
                };
                format!("{key}: {}", quoted(&value))
            })
            .collect();
        if !args.is_empty() {
            line.push_str(&format!(", args: {{ {} }}", args.join(", ")));
        }
        if cask.pinned.is_some() {
            line.push_str(", pin: true");
        }
        if trusted.casks.contains(&name) {
            line.push_str(", trusted: true");
        }
        describe(&mut lines, "cask", &name);
        lines.push(line);
    }
    lines.push(String::new());
    lines.join("\n")
}

fn full_name(formula: &Formula) -> String {
    match formula.tap.as_deref() {
        None | Some("homebrew/core") => formula.name.clone(),
        Some(tap) => format!("{tap}/{}", formula.name),
    }
}

/// Those of Homebrew first, by name, each after those it needs.
fn needed_first(formulas: &[Formula]) -> Vec<&Formula> {
    let by_name: BTreeMap<&str, &Formula> = formulas.iter().map(|f| (f.name.as_str(), f)).collect();
    let mut sorted: Vec<&Formula> = formulas.iter().collect();
    sorted.sort_by_key(|f| (full_name(f).contains('/'), full_name(f)));
    let mut order = Vec::new();
    let mut seen = BTreeSet::new();
    // What is needed is put above what needs it, on a stack of its own: a receipt can
    // say that two packages need each other.
    let mut stack: Vec<(&Formula, bool)> = sorted.into_iter().rev().map(|f| (f, false)).collect();
    while let Some((formula, ready)) = stack.pop() {
        if ready {
            order.push(formula);
        } else if seen.insert(&formula.name) {
            stack.push((formula, true));
            let needed = formula.dependencies.iter().rev();
            stack.extend(
                needed
                    .filter_map(|d| by_name.get(d.as_str()))
                    .map(|f| (*f, false)),
            );
        }
    }
    order
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;
    use crate::survey::{Cask, Tap};

    fn accepted(text: &str) -> Brewfile {
        parse(text, true, false).unwrap()
    }

    fn refused(text: &str) -> (usize, String) {
        let error = parse(text, true, false).unwrap_err();
        (error.line, error.problem)
    }

    #[test]
    fn a_list_is_read() {
        let file = accepted(
            r##"
# frozen_string_literal: true
cask_args appdir: "~/Applications", require_sha: true
tap "Acme/homebrew-tools"
tap "acme/private", "https://#{ENV.fetch("TOKEN")}@github.com/acme/x.git", trusted: true
tap 'acme/more', trusted: { formulae: ["a", "b"] } # why
brew "jq"
brew "homebrew/core/Hello", pin: true, trusted: true
brew("acme/tools/foo", args: ["with-x", "HEAD"], link: :overwrite,
  restart_service: :always, start_service: false,
  conflicts_with: ["bar"], postinstall: "echo \"done\"; ${HOMEBREW_PREFIX}/bin/foo",
  version_file: ".foo-version"
)
brew "nginx", :restart_service => true, link: false; brew "curl", { link: true }
cask "firefox", args: { appdir: "/x", "no-quarantine": nil }, greedy: true
cask "acme/tools/thing",
     pin: true
vscode "publisher.ext"
uv "tool[extra]", with: ["pkg"]
"##,
        );
        assert_eq!(file.taps[0].name, "acme/tools");
        assert_eq!(file.taps[0].line, 4);
        assert_eq!(
            file.taps[1].url.as_deref(),
            Some(r##"https://#{ENV.fetch("TOKEN")}@github.com/acme/x.git"##)
        );
        assert_eq!(file.taps.len(), 3);
        let names: Vec<_> = file.formulas.iter().map(|f| f.name.as_str()).collect();
        assert_eq!(names, ["jq", "hello", "acme/tools/foo", "nginx", "curl"]);
        assert!(file.formulas[1].pin);
        let foo = &file.formulas[2];
        assert_eq!(foo.line, 9);
        assert_eq!(foo.args, ["with-x", "HEAD"]);
        assert_eq!(foo.link, Some(Link::Overwrite));
        assert_eq!(foo.restart_service, Some(Restart::Always));
        assert_eq!(foo.start_service, Some(false));
        assert_eq!(foo.conflicts_with, ["bar"]);
        assert_eq!(
            foo.postinstall.as_deref(),
            Some("echo \"done\"; ${HOMEBREW_PREFIX}/bin/foo")
        );
        assert_eq!(foo.version_file.as_deref(), Some(".foo-version"));
        assert_eq!(file.formulas[3].restart_service, Some(Restart::Changed));
        assert_eq!(file.formulas[3].link, Some(Link::No));
        assert_eq!(file.formulas[4].link, Some(Link::Yes));
        assert_eq!(file.casks[0].args["appdir"], "/x");
        assert_eq!(file.casks[0].args["require_sha"], true);
        assert!(file.casks[0].greedy);
        assert_eq!(file.casks[1].args["appdir"], "~/Applications");
        assert_eq!(file.casks[1].token, "thing");
        assert_eq!(file.casks[1].tap.as_deref(), Some("acme/tools"));
        assert!(file.casks[1].pin);
        assert_eq!(file.others.len(), 2);
        assert_eq!(file.others[1].options["with"], json!(["pkg"]));
    }

    #[test]
    fn conditions_on_the_system_are_followed() {
        let text = r#"
brew "a" if OS.mac?
brew "b" unless OS.mac?
brew "c" if Hardware::CPU.arm?
if OS.linux?
  brew "d"
  if Hardware::CPU.intel?
    brew "e"
  else
    brew "f"
  end
elsif OS.mac?
  cask_args appdir: "/x"
  brew "g"
else
  brew "h"
end
cask "i"
mas "Xcode", id: 497_799_835
"#;
        let names = |linux, arm| {
            let file = parse(text, linux, arm).unwrap();
            let names: Vec<String> = file.formulas.into_iter().map(|f| f.name).collect();
            (names.concat(), file.casks[0].args.len(), file.others.len())
        };
        assert_eq!(names(true, false), ("bde".to_owned(), 0, 0));
        assert_eq!(names(true, true), ("bcdf".to_owned(), 0, 0));
        assert_eq!(names(false, true), ("acg".to_owned(), 1, 1));
        let file = parse(text, false, true).unwrap();
        assert_eq!(file.others[0].options["id"], 497_799_835);
    }

    #[test]
    fn what_the_variables_of_homebrew_name_is_left_out() {
        let text = "tap \"a/b\"\nbrew \"jq\"\nbrew \"wget\"\ncask \"app\"\nmas \"X\", id: 12\n";
        let mut file = parse(text, false, true).unwrap();
        file.leave_out(|name| match name {
            "HOMEBREW_BUNDLE_BREW_SKIP" => Some("wget  JQ".to_owned()),
            "HOMEBREW_BUNDLE_MAS_SKIP" => Some("12".to_owned()),
            _ => None,
        });
        let left: Vec<String> = file.in_order().into_iter().map(|(_, name)| name).collect();
        assert_eq!(left, ["a/b", "app"]);
    }

    #[test]
    fn code_is_refused_where_it_is() {
        for (text, line, what) in [
            ("brew \"a\"\nsystem \"rm\"", 2, "`system`"),
            ("ENV[\"X\"] = \"y\"", 1, "`ENV`"),
            ("\n\n%w[a b].each { |x| brew x }", 3, "`%`"),
            ("brew \"a\", args: [%w[a b]]", 1, "`%`"),
            ("[\"a\"].each do |x|\nend", 1, "`[`"),
            ("brew \"a#{x}\"", 1, "`#{…}`"),
            ("brew \"a#{ENV[\"HOME\"]}\"", 1, "`#{…}`"),
            ("brew \"a\", postinstall: \"#$HOME/x\"", 1, "`#$`"),
            ("brew name", 1, "`name`"),
            ("brew \"a\" if File.exist?(\"x\")", 1, "`File.exist?`"),
            ("if OS.mac? && true\nend", 1, "`&`"),
            ("brew \"a\" + \"b\"", 1, "`+`"),
            ("brew \"a\", args: [x]", 1, "`x`"),
            ("require \"json\"", 1, "`require`"),
            ("x = 1", 1, "`=`"),
            // Not the quote that opens nothing, further on.
            ("puts 1\n# it's\nputs <<~X\n  it's\nX", 1, "`puts`"),
            ("brew \"a\" brew \"b\"", 1, "`brew`"),
        ] {
            let (at, problem) = refused(text);
            assert_eq!(at, line, "{text}");
            assert!(problem.contains(what), "{text}: {problem}");
            assert!(problem.contains("Ruby"), "{problem}");
        }
    }

    #[test]
    fn mistakes_are_said() {
        for (text, line, what) in [
            ("brew \"a", 1, "does not end"),
            ("brew \"a\",\n\n  args: [\"x\"", 3, "`]` is missing"),
            ("brew(\"a\"", 1, "`)` is missing"),
            ("brew", 1, "missing"),
            ("brew 3", 1, "needs a name"),
            ("brew \"a\", \"b\"", 1, "one name only"),
            ("brew \"a\", colour: 1", 1, "`colour` is not known"),
            ("brew \"a\", args: \"x\"", 1, "list of texts"),
            ("brew \"a\", link: :maybe", 1, ":overwrite"),
            ("brew \"../../x\"", 1, "not a name"),
            ("brew \"./x.rb\"", 1, "not a name"),
            ("tap \"acme\"", 1, "not a name"),
            ("cask \"a b\"", 1, "not a name"),
            ("mas \"X\"", 1, "id: 123"),
            ("brew \"a\"\nif OS.mac?\nbrew \"b\"", 2, "`end`"),
            ("end", 1, "without its `if`"),
            ("if OS.mac?\nelse\nelse\nend", 3, "after `else`"),
            ("brew \"\\u0041\"", 1, "`\\u`"),
            // What is for another system must be right too.
            ("brew \"a\", x: 1 if OS.mac?", 1, "not known"),
        ] {
            let (at, problem) = refused(text);
            assert_eq!(at, line, "{text}: {problem}");
            assert!(problem.contains(what), "{text}: {problem}");
        }
        let deep = format!("brew \"a\", args: {}", "[".repeat(100_000));
        assert!(refused(&deep).1.contains("too many"));
        let error = parse("x", true, false).unwrap_err();
        assert!(error.to_string().starts_with("line 1: `x` is Ruby"));
    }

    #[test]
    fn what_is_written_is_read_back() {
        let formula = |name: &str, tap: Option<&str>, needs: &[&str]| Formula {
            name: name.to_owned(),
            version: "1.0".to_owned(),
            others: Vec::new(),
            tap: tap.map(str::to_owned),
            on_request: true,
            linked: true,
            link: None,
            pinned: None,
            compiled: false,
            options: Vec::new(),
            time: None,
            dependencies: needs.iter().map(|n| (*n).to_owned()).collect(),
            offered: None,
            fate: Fate::Followed,
        };
        let core = Some("homebrew/core");
        let mut jq = formula("jq", core, &["zlib", "oniguruma"]);
        jq.pinned = Some("1.0".to_owned());
        jq.link = Some(false);
        let mut library = formula("oniguruma", core, &[]);
        library.on_request = false;
        let mut foo = formula("foo", Some("acme/tools"), &["foo2"]);
        foo.version = "HEAD-1a2b".to_owned();
        foo.options = vec!["--with-bar".to_owned()];
        let foo2 = formula("foo2", Some("acme/tools"), &["foo"]);
        let mut file = formula("local", None, &[]);
        file.fate = Fate::Held {
            reason: Reason::File,
        };
        let tap = |name: &str, remote: Option<&str>| Tap {
            name: name.to_owned(),
            path: None,
            remote: remote.map(str::to_owned),
            installed: 1,
            commands: Vec::new(),
        };
        let survey = Survey {
            formulas: vec![foo, foo2, jq, file, library, formula("zlib", core, &[])],
            casks: vec![
                Cask {
                    token: "app".to_owned(),
                    chosen: [
                        ("appdir".to_owned(), "~/A \"b\" #{x}".to_owned()),
                        ("languages".to_owned(), "fr,en".to_owned()),
                    ]
                    .into(),
                    pinned: Some("1".to_owned()),
                    ..Cask::default()
                },
                Cask {
                    token: "other".to_owned(),
                    tap: Some("acme/tools".to_owned()),
                    ..Cask::default()
                },
            ],
            taps: vec![
                tap("acme/more", Some("https://github.com/acme/homebrew-more")),
                tap("acme/tools", Some("https://git.example.com/t.git")),
            ],
            ..Survey::default()
        };
        let nothing = Trusted::default();
        let mut dumped = Dumped {
            taps: true,
            formulas: true,
            casks: true,
            services: &["zlib".to_owned()],
            describe: &|_, _| None,
            trusted: &nothing,
            home: std::path::Path::new("/Users/me"),
        };
        let text = dump(&survey, &dumped);
        assert_eq!(
            text,
            r##"tap "acme/more"
tap "acme/tools", "https://git.example.com/t.git"
brew "zlib", restart_service: :changed
brew "jq", link: false, pin: true
# local 1.0 was installed from a file, which cannot be written here
brew "acme/tools/foo2"
brew "acme/tools/foo", args: ["HEAD", "with-bar"]
cask "app", args: { appdir: "~/A \"b\" \#{x}", language: "fr,en" }, pin: true
cask "acme/tools/other"
"##
        );
        let back = accepted(&text);
        assert_eq!(
            back.taps[1].url.as_deref(),
            Some("https://git.example.com/t.git")
        );
        assert_eq!(back.formulas[1].link, Some(Link::No));
        assert_eq!(back.formulas[3].args, ["HEAD", "with-bar"]);
        assert_eq!(back.casks[0].args["appdir"], "~/A \"b\" #{x}");
        assert_eq!(back.casks[1].tap.as_deref(), Some("acme/tools"));
        assert_eq!(dump(&Survey::default(), &dumped), "");
        // What is trusted is said, once.
        let dir = ferro_testkit::TempDir::new("brew-trusted");
        let file = dir.path().join("trust.json");
        assert_eq!(Trusted::read(&file), Trusted::default());
        let said = r#"{
            "trustedtaps": ["https://github.com/Acme/homebrew-more.git"],
            "trustedformulae": ["acme/tools/foo", "acme/tools/absent"],
            "trustedcasks": ["acme/tools/other", "else/where/x"]
        }"#;
        std::fs::write(&file, said).unwrap();
        let trusted = Trusted::read(&file);
        dumped.trusted = &trusted;
        let text = dump(&survey, &dumped);
        for line in [
            r#"tap "acme/more", trusted: true"#,
            r#"tap "acme/tools", "https://git.example.com/t.git", trusted: { formulae: ["absent"] }"#,
            r#"brew "acme/tools/foo", args: ["HEAD", "with-bar"], trusted: true"#,
            r#"cask "acme/tools/other", trusted: true"#,
        ] {
            assert!(
                text.lines().any(|written| written == line),
                "{line}: {text}"
            );
        }
        assert_eq!(accepted(&text).taps.len(), 2);
        dumped.trusted = &nothing;
        // Only the applications, each with what it is.
        (dumped.taps, dumped.formulas) = (false, false);
        dumped.describe = &|kind, name| Some(format!("The {kind} {name}"));
        let casks = dump(&survey, &dumped);
        assert!(
            casks.starts_with("# The cask app\ncask \"app\", args"),
            "{casks}"
        );
        assert!(casks.ends_with("# The cask acme/tools/other\ncask \"acme/tools/other\"\n"));
    }
}
