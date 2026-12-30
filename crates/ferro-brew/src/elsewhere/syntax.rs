//! The part of Ruby that the files of other taps are written in: statements, blocks, texts and
//! calls. A file is only cut in statements at first; what is in one is read when it is come to,
//! so that what is for another system, or for the tests of a package, is never looked at.

use super::Refusal;
use crate::tapversion::tokens::{self, Token, What};

/// More brackets and calls than that, one in another, are nobody's formula.
const DEEPEST: usize = 48;
/// The most methods one after the other, or things that are added.
const LONGEST: usize = 500;

/// A stretch of tokens: a statement, or the inside of a block.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) struct Span {
    pub from: usize,
    pub to: usize,
}

/// A file cut in tokens, with what closes each thing that is open.
#[derive(Debug)]
pub(super) struct Code<'a> {
    tokens: Vec<Token<'a>>,
    /// For what opens (`do`, `if`, `(`…), where it is closed.
    closes: Vec<Option<usize>>,
    /// Whether a statement ends there.
    ends: Vec<bool>,
}

#[derive(Clone, PartialEq, Debug)]
pub(super) enum Part {
    Text(String),
    /// `#{…}`
    Code(String),
}

#[derive(Clone, PartialEq, Debug)]
pub(super) enum Expr {
    Nil,
    Bool(bool),
    Number(i64),
    Text(Vec<Part>),
    Symbol(String),
    /// `Hardware::CPU`
    Constant(String),
    List(Vec<Expr>),
    Map(Vec<(Expr, Expr)>),
    /// `/^v/`, as this program reads it.
    Pattern(String),
    /// A text run by the shell.
    Command(Vec<Part>),
    /// What is not read here.
    Strange(&'static str),
    Call(Box<Call>),
    Binary(&'static str, Box<Expr>, Box<Expr>),
    Not(Box<Expr>),
    /// `a ? b : c`
    Either(Box<[Expr; 3]>),
    /// `*list`
    All(Box<Expr>),
}

#[derive(Clone, PartialEq, Debug)]
pub(super) struct Call {
    pub on: Option<Expr>,
    pub name: String,
    /// The options (`key: value`) are the last one, a [`Expr::Map`].
    pub args: Vec<Expr>,
    pub block: Option<Block>,
}

#[derive(Clone, PartialEq, Debug)]
pub(super) struct Block {
    pub params: Vec<String>,
    pub inside: Span,
}

/// `if`, `elsif`, `else`: the condition, `None` for the last one, and what is done.
pub(super) type Branch = (Option<Span>, Span);

/// What a `case` is about, and its branches.
pub(super) type Whens = (Option<Span>, Vec<(Option<Vec<Span>>, Span)>);

/// Whether the word that comes after `before` is a name, whatever the word.
fn names(before: What<'_>) -> bool {
    matches!(
        before,
        What::Sign(b'.' | b':') | What::Word("def" | "alias")
    )
}

/// Whether what comes after `before` belongs to it.
fn asks_for_more(before: What<'_>) -> bool {
    match before {
        What::Line | What::Label(_) => true,
        What::Sign(sign) => !matches!(sign, b')' | b']' | b'}'),
        What::Word(word) => tokens::is_open_ended(word),
        _ => false,
    }
}

impl<'a> Code<'a> {
    pub fn new(text: &'a str) -> Result<Code<'a>, Refusal> {
        let tokens = tokens::tokens(text).map_err(Refusal::form)?;
        let mut code = Code {
            closes: vec![None; tokens.len()],
            ends: vec![false; tokens.len()],
            tokens,
        };
        code.match_up()?;
        Ok(code)
    }

    pub fn all(&self) -> Span {
        Span {
            from: 0,
            to: self.tokens.len(),
        }
    }

    pub fn what(&self, at: usize) -> What<'a> {
        self.tokens.get(at).map_or(What::Line, |token| token.what)
    }

    pub fn source(&self, at: usize) -> &'a str {
        self.tokens.get(at).map_or("", |token| token.source)
    }

    pub fn line(&self, at: usize) -> u32 {
        let token = self.tokens.get(at).or(self.tokens.last());
        token.map_or(1, |token| token.line)
    }

    fn form(&self, at: usize) -> Refusal {
        Refusal::form(self.line(at))
    }

    /// Finds what closes what, and where statements end.
    fn match_up(&mut self) -> Result<(), Refusal> {
        /// Something open: its token, the sign that closes it (`None`: `end`), and whether
        /// its `do` is still to come.
        struct Open(usize, Option<u8>, bool);
        let mut open: Vec<Open> = Vec::new();
        let (mut begins, mut before) = (true, What::Line);
        let mut at = 0;
        while at < self.tokens.len() {
            let what = self.what(at);
            let named = names(before);
            let mut next = false;
            let mut opened = None;
            match what {
                What::Line => {
                    let within = open.last().and_then(|o| o.1);
                    let goes_on = !begins && asks_for_more(before);
                    let follows = matches!(self.what(at + 1), What::Sign(b'.'));
                    if !matches!(within, Some(b')' | b']')) && !goes_on && !follows {
                        next = true;
                        self.ends[at] = true;
                        if let Some(open) = open.last_mut() {
                            open.2 = false;
                        }
                    }
                }
                What::Sign(b';') => {
                    self.ends[at] = true;
                    next = true;
                }
                What::Sign(b'(') => opened = Some((Some(b')'), false)),
                What::Sign(b'[') => opened = Some((Some(b']'), false)),
                What::Sign(b'{') => {
                    opened = Some((Some(b'}'), false));
                    next = true;
                }
                What::Sign(sign @ (b')' | b']' | b'}')) => match open.pop() {
                    Some(Open(from, Some(by), _)) if by == sign => self.closes[from] = Some(at),
                    _ => return Err(self.form(at)),
                },
                // The names a block gives to what it is about.
                What::Sign(b'|') if begins => {
                    while !matches!(self.what(at + 1), What::Sign(b'|') | What::Line) {
                        at += 1;
                    }
                    at += 1;
                    next = true;
                }
                What::Word(word) if !named => {
                    let opens = begins || asks_for_more(before);
                    match word {
                        "if" | "unless" if opens => opened = Some((None, false)),
                        "while" | "until" if opens => opened = Some((None, true)),
                        "for" => opened = Some((None, true)),
                        "case" | "begin" | "class" | "module" => opened = Some((None, false)),
                        "def" if !self.is_short_method(at) => opened = Some((None, false)),
                        "do" => match open.last_mut() {
                            Some(open) if open.2 => open.2 = false,
                            _ => opened = Some((None, false)),
                        },
                        "end" => match open.pop() {
                            Some(Open(from, None, _)) => self.closes[from] = Some(at),
                            _ => return Err(self.form(at)),
                        },
                        _ => {}
                    }
                    next = matches!(word, "begin" | "do" | "else" | "ensure" | "then")
                        && (word != "do" || opened.is_some() || begins);
                }
                _ => {}
            }
            if let Some((by, awaits)) = opened {
                if open.len() == DEEPEST {
                    return Err(self.form(at));
                }
                open.push(Open(at, by, awaits));
            }
            before = if next { What::Line } else { self.what(at) };
            begins = next;
            at += 1;
        }
        match open.first() {
            Some(open) => Err(self.form(open.0)),
            None => Ok(()),
        }
    }

    /// `def name = …`, which no `end` closes.
    fn is_short_method(&self, at: usize) -> bool {
        let mut at = at + 2;
        let mut depth = 0_u32;
        while depth > 0 || self.what(at) == What::Sign(b'(') {
            match self.what(at) {
                What::Sign(b'(') => depth += 1,
                What::Sign(b')') => depth = depth.saturating_sub(1),
                _ if at >= self.tokens.len() => return false,
                _ => {}
            }
            at += 1;
        }
        self.what(at) == What::Sign(b'=') && self.tokens[at].spaced
    }

    /// The statements of a block.
    pub fn statements(&self, within: Span) -> Vec<Span> {
        let mut found = Vec::new();
        let mut from = within.from;
        let mut at = from;
        while at < within.to {
            if self.ends[at] || (at == from && self.what(at) == What::Line) {
                if at > from {
                    found.push(Span { from, to: at });
                }
                from = at + 1;
            } else if let Some(end) = self.closes[at] {
                at = end;
            }
            at += 1;
        }
        if from < within.to {
            found.push(Span {
                from,
                to: within.to,
            });
        }
        found
    }

    /// Where the thing that opens at `at` is closed.
    pub fn closed(&self, at: usize) -> Option<usize> {
        self.closes.get(at).copied().flatten()
    }

    /// The branches of the `if` that begins at `at`.
    pub fn branches(&self, at: usize) -> Result<Vec<Branch>, Refusal> {
        let end = self.closed(at).ok_or_else(|| self.form(at))?;
        let mut branches = Vec::new();
        let mut from = at;
        while from < end {
            let otherwise = self.what(from) == What::Word("else");
            // To the end of the condition, then of what is done.
            let mut body = from + 1;
            while !otherwise && !self.ends[body] && self.what(body) != What::Word("then") {
                body = self.closed(body).unwrap_or(body) + 1;
                if body >= end {
                    return Err(self.form(from));
                }
            }
            let condition = Span {
                from: from + 1,
                to: body,
            };
            let mut to = body + usize::from(!otherwise);
            let start = to;
            while to < end && !matches!(self.what(to), What::Word("elsif" | "else")) {
                to = self.closed(to).unwrap_or(to) + 1;
            }
            let inside = Span { from: start, to };
            branches.push(((!otherwise).then_some(condition), inside));
            from = to;
        }
        Ok(branches)
    }

    /// The `case` that begins at `at`: what it is about, then the values of each `when`
    /// (`None`: `else`) and what is done.
    pub fn whens(&self, at: usize) -> Result<Whens, Refusal> {
        let end = self.closed(at).ok_or_else(|| self.form(at))?;
        let mut from = at + 1;
        let is_branch = |at: usize| matches!(self.what(at), What::Word("when" | "else"));
        while from < end && !is_branch(from) {
            from = self.closed(from).unwrap_or(from) + 1;
        }
        let mut about = Span {
            from: at + 1,
            to: from,
        };
        while about.to > about.from && self.what(about.to - 1) == What::Line {
            about.to -= 1;
        }
        let mut branches = Vec::new();
        while from < end {
            let mut values = Vec::new();
            let mut body = from + 1;
            if self.what(from) == What::Word("when") {
                let mut start = body;
                while !self.ends[body] && self.what(body) != What::Word("then") {
                    if self.what(body) == What::Sign(b',') {
                        values.push(Span {
                            from: start,
                            to: body,
                        });
                        start = body + 1;
                    }
                    body = self.closed(body).unwrap_or(body) + 1;
                    if body >= end {
                        return Err(self.form(from));
                    }
                }
                values.push(Span {
                    from: start,
                    to: body,
                });
                body += 1;
            }
            let otherwise = values.is_empty();
            let mut to = body;
            while to < end && !is_branch(to) {
                to = self.closed(to).unwrap_or(to) + 1;
            }
            let inside = Span { from: body, to };
            branches.push(((!otherwise).then_some(values), inside));
            from = to;
        }
        let about = (about.to > about.from).then_some(about);
        Ok((about, branches))
    }

    /// What `begin … rescue … end` does when nothing goes wrong.
    pub fn begun(&self, at: usize) -> Result<Span, Refusal> {
        let end = self.closed(at).ok_or_else(|| self.form(at))?;
        let mut to = at + 1;
        while to < end && !matches!(self.what(to), What::Word("rescue" | "ensure" | "else")) {
            to = self.closed(to).unwrap_or(to) + 1;
        }
        // What comes after `else` and `ensure` would be done too.
        let mut rest = to;
        while rest < end {
            if matches!(self.what(rest), What::Word("ensure" | "else")) {
                return Err(self.form(rest));
            }
            rest = self.closed(rest).unwrap_or(rest) + 1;
        }
        Ok(Span { from: at + 1, to })
    }

    /// `x if y`, `x unless y`: what is done, whether it is `if`, and the condition.
    pub fn modifier(&self, of: Span) -> Option<(Span, bool, Span)> {
        let mut at = of.from;
        while at < of.to {
            let before = match at > of.from {
                true => self.what(at - 1),
                false => What::Line,
            };
            if let What::Word(word @ ("if" | "unless")) = self.what(at)
                && !names(before)
                && !asks_for_more(before)
            {
                let done = Span {
                    from: of.from,
                    to: at,
                };
                let condition = Span {
                    from: at + 1,
                    to: of.to,
                };
                return Some((done, word == "if", condition));
            }
            at = self.closed(at).unwrap_or(at) + 1;
        }
        None
    }

    /// Reads one expression, which takes all of `of`.
    pub fn expression(&self, of: Span) -> Result<Expr, Refusal> {
        let mut parser = Parser {
            code: self,
            at: of.from,
            to: of.to,
            depth: 0,
        };
        parser.lines();
        let expression = parser.any()?;
        parser.lines();
        match parser.at == of.to {
            true => Ok(expression),
            false => Err(self.form(parser.at)),
        }
    }
}

struct Parser<'c, 'a> {
    code: &'c Code<'a>,
    at: usize,
    to: usize,
    depth: usize,
}

/// The operators, those that bind the least first.
const LEVELS: [&[&str]; 7] = [
    &["or", "and"],
    &["||"],
    &["&&"],
    &["==", "!=", "=~", "!~", "<=>"],
    &["<", "<=", ">", ">="],
    &["<<", "+", "-"],
    &["*", "/", "%"],
];

impl Parser<'_, '_> {
    fn what(&self) -> What<'_> {
        match self.at < self.to {
            true => self.code.what(self.at),
            false => What::Line,
        }
    }

    fn source(&self) -> &str {
        match self.at < self.to {
            true => self.code.source(self.at),
            false => "",
        }
    }

    fn is_spaced(&self, at: usize) -> bool {
        self.code.tokens.get(at).is_some_and(|token| token.spaced)
    }

    fn odd(&self) -> Refusal {
        self.code.form(self.at.min(self.to))
    }

    /// Passes over the ends of lines that end nothing.
    fn lines(&mut self) {
        while self.at < self.to && self.what() == What::Line {
            self.at += 1;
        }
    }

    fn expect(&mut self, sign: u8) -> Result<(), Refusal> {
        match self.what() == What::Sign(sign) {
            true => {
                self.at += 1;
                Ok(())
            }
            false => Err(self.odd()),
        }
    }

    fn any(&mut self) -> Result<Expr, Refusal> {
        self.depth += 1;
        if self.depth > DEEPEST {
            return Err(self.odd());
        }
        let value = self.whole();
        self.depth -= 1;
        value
    }

    fn whole(&mut self) -> Result<Expr, Refusal> {
        let first = self.level(0)?;
        if self.source() != "?" || self.what() != What::Sign(b'~') {
            return Ok(first);
        }
        self.at += 1;
        self.lines();
        // `a ? b : c`, where `b :` can be taken for an option.
        let second = match self.what() {
            What::Label(name) => {
                let name = name.to_owned();
                self.at += 1;
                Expr::Call(Box::new(Call {
                    on: None,
                    name,
                    args: Vec::new(),
                    block: None,
                }))
            }
            _ => {
                let second = self.any()?;
                self.lines();
                if self.source() != ":" {
                    return Err(self.odd());
                }
                self.at += 1;
                second
            }
        };
        self.lines();
        let third = self.any()?;
        Ok(Expr::Either(Box::new([first, second, third])))
    }

    fn level(&mut self, level: usize) -> Result<Expr, Refusal> {
        let Some(operators) = LEVELS.get(level) else {
            return self.unary();
        };
        let mut left = self.level(level + 1)?;
        for _ in 0..LONGEST {
            let source = self.source();
            let is_word = matches!(self.what(), What::Word(_));
            let Some(operator) = operators.iter().find(|o| **o == source) else {
                return Ok(left);
            };
            if !is_word && !matches!(self.what(), What::Sign(b'~' | b'<')) {
                return Ok(left);
            }
            self.at += 1;
            self.lines();
            let right = self.level(level + 1)?;
            left = Expr::Binary(operator, Box::new(left), Box::new(right));
        }
        Err(self.odd())
    }

    fn unary(&mut self) -> Result<Expr, Refusal> {
        self.depth += 1;
        if self.depth > DEEPEST {
            return Err(self.odd());
        }
        let value = self.signed();
        self.depth -= 1;
        value
    }

    fn signed(&mut self) -> Result<Expr, Refusal> {
        let sign = self.what() == What::Sign(b'~');
        match self.source() {
            "!" if sign => {
                self.at += 1;
                Ok(Expr::Not(Box::new(self.unary()?)))
            }
            "not" => {
                self.at += 1;
                Ok(Expr::Not(Box::new(self.level(1)?)))
            }
            "*" if sign => {
                self.at += 1;
                Ok(Expr::All(Box::new(self.unary()?)))
            }
            "-" if sign => {
                self.at += 1;
                match self.unary()? {
                    Expr::Number(number) => Ok(Expr::Number(-number)),
                    _ => Err(self.odd()),
                }
            }
            _ => self.postfix(),
        }
    }

    /// A value, and the methods called on it.
    fn postfix(&mut self) -> Result<Expr, Refusal> {
        let mut value = self.primary()?;
        for _ in 0..LONGEST {
            // The next line can go on with it.
            let mut next = self.at;
            while next < self.to && self.code.what(next) == What::Line {
                next += 1;
            }
            if next < self.to && self.code.what(next) == What::Sign(b'.') {
                self.at = next;
            }
            match self.what() {
                What::Sign(b'.') => {
                    self.at += 1;
                    let name = match self.what() {
                        What::Word(name) | What::Label(name) => name.to_owned(),
                        _ => return Err(self.odd()),
                    };
                    // `x.a? b : c`: the name takes the mark, `x.a ? b : c` does not.
                    let label = matches!(self.what(), What::Label(_));
                    self.at += 1;
                    value = match label {
                        true => return Err(self.odd()),
                        false => self.call(Some(value), name)?,
                    };
                }
                What::Sign(b':') => {
                    self.at += 1;
                    let (Expr::Constant(first), What::Word(name)) = (&value, self.what()) else {
                        return Err(self.odd());
                    };
                    let name = format!("{first}::{name}");
                    self.at += 1;
                    value = Expr::Constant(name);
                }
                What::Sign(b'[') if !self.is_spaced(self.at) => {
                    let args = self.arguments(b']')?;
                    value = Expr::Call(Box::new(Call {
                        on: Some(value),
                        name: "[]".to_owned(),
                        args,
                        block: None,
                    }));
                }
                _ => return Ok(value),
            }
        }
        Err(self.odd())
    }

    /// The arguments between brackets, from the one that opens them.
    fn arguments(&mut self, close: u8) -> Result<Vec<Expr>, Refusal> {
        self.at += 1;
        let args = self.list(Some(close))?;
        self.expect(close)?;
        Ok(args)
    }

    /// Values between commas, until `close`, or the end of the statement.
    fn list(&mut self, close: Option<u8>) -> Result<Vec<Expr>, Refusal> {
        let (mut items, mut options) = (Vec::new(), Vec::new());
        loop {
            if close.is_some() {
                self.lines();
            }
            if close.is_some_and(|close| self.what() == What::Sign(close)) {
                break;
            }
            let key = match self.what() {
                What::Label(name) => {
                    let name = Expr::Symbol(name.to_owned());
                    self.at += 1;
                    Some(name)
                }
                _ => None,
            };
            if let Some(key) = key {
                self.lines();
                let value = self.any()?;
                options.push((key, value));
            } else {
                let value = self.any()?;
                // `"key": value`.
                let is_key = self.source() == ":" && !self.is_spaced(self.at);
                if self.source() == "=>" || is_key {
                    self.at += 1;
                    self.lines();
                    let given = self.any()?;
                    options.push((value, given));
                } else {
                    items.push(value);
                }
            }
            let at = self.at;
            if close.is_some() {
                self.lines();
            }
            if self.what() != What::Sign(b',') {
                if close.is_none() {
                    self.at = at;
                }
                break;
            }
            self.at += 1;
            self.lines();
        }
        if !options.is_empty() {
            items.push(Expr::Map(options));
        }
        Ok(items)
    }

    /// Whether an argument begins here, after a name without brackets.
    fn argument_begins(&self) -> bool {
        if self.at >= self.to || !self.is_spaced(self.at) {
            return false;
        }
        let tight = !self.is_spaced(self.at + 1);
        match self.what() {
            What::Text(_) | What::Other | What::Symbol(_) | What::Label(_) | What::Number(_) => {
                true
            }
            What::Word("end" | "rescue") => false,
            What::Word(word) => word == "not" || !tokens::is_open_ended(word),
            What::Sign(b'[' | b'(') => true,
            What::Sign(b'~') => matches!(self.source(), "*" | "-" | "!" | "->") && tight,
            _ => false,
        }
    }

    /// A call: its arguments and its block come after its name.
    fn call(&mut self, on: Option<Expr>, name: String) -> Result<Expr, Refusal> {
        let args = match self.what() {
            What::Sign(b'(') if !self.is_spaced(self.at) => self.arguments(b')')?,
            _ if self.argument_begins() => self.list(None)?,
            _ => Vec::new(),
        };
        let block = match self.what() {
            What::Word("do") | What::Sign(b'{') if self.at < self.to => {
                let end = self.code.closed(self.at).ok_or_else(|| self.odd())?;
                let mut from = self.at + 1;
                let mut params = Vec::new();
                if self.code.what(from) == What::Sign(b'|') {
                    from += 1;
                    while from < end && self.code.what(from) != What::Sign(b'|') {
                        if let What::Word(name) = self.code.what(from) {
                            params.push(name.to_owned());
                        }
                        from += 1;
                    }
                    from += 1;
                }
                self.at = end + 1;
                Some(Block {
                    params,
                    inside: Span {
                        from: from.min(end),
                        to: end,
                    },
                })
            }
            _ => None,
        };
        Ok(Expr::Call(Box::new(Call {
            on,
            name,
            args,
            block,
        })))
    }

    fn primary(&mut self) -> Result<Expr, Refusal> {
        if self.at >= self.to {
            return Err(self.odd());
        }
        let at = self.at;
        self.at += 1;
        Ok(match self.code.what(at) {
            What::Text(_) | What::Other => self.text(at)?,
            What::Symbol(name) => {
                let source = self.code.source(at);
                let mark = source.ends_with(['?', '!']);
                Expr::Symbol(match mark {
                    true => source[1..].to_owned(),
                    false => name.to_owned(),
                })
            }
            What::Number(number) => {
                let plain = number.replace('_', "");
                let octal = plain.len() > 1 && plain.starts_with('0');
                let read = match plain.strip_prefix("0o").or(plain.strip_prefix('0')) {
                    Some(digits) if octal => i64::from_str_radix(digits, 8),
                    _ => plain.parse(),
                };
                match read {
                    Ok(number) => Expr::Number(number),
                    Err(_) => Expr::Strange("a number"),
                }
            }
            What::Sign(b'(') => {
                self.lines();
                let inside = self.any()?;
                self.lines();
                self.expect(b')')?;
                inside
            }
            What::Sign(b'[') => {
                self.at = at;
                Expr::List(self.arguments(b']')?)
            }
            What::Sign(b'{') => {
                self.at = at;
                match self.arguments(b'}')?.as_mut_slice() {
                    [] => Expr::Map(Vec::new()),
                    [Expr::Map(items)] => Expr::Map(std::mem::take(items)),
                    _ => return Err(self.code.form(at)),
                }
            }
            What::Word("nil") => Expr::Nil,
            What::Word("true") => Expr::Bool(true),
            What::Word("false") => Expr::Bool(false),
            What::Word(word) if tokens::is_open_ended(word) || word == "end" => {
                return Err(self.code.form(at));
            }
            What::Word(name) => {
                let constant = name.starts_with(|c: char| c.is_ascii_uppercase());
                let called = self.at < self.to
                    && self.what() == What::Sign(b'(')
                    && !self.is_spaced(self.at);
                match constant && !called {
                    true => Expr::Constant(name.to_owned()),
                    false => self.call(None, name.to_owned())?,
                }
            }
            _ => return Err(self.code.form(at)),
        })
    }

    /// What a text says, and those that follow it: `"a" "b"` is one.
    fn text(&mut self, at: usize) -> Result<Expr, Refusal> {
        let mut value = self.quoted(at)?;
        while let Expr::Text(all) = &mut value
            && self.at < self.to
            && matches!(self.source().bytes().next(), Some(b'"' | b'\''))
        {
            let next = self.at;
            self.at += 1;
            match self.quoted(next)? {
                Expr::Text(more) => all.extend(more),
                _ => return Err(self.code.form(next)),
            }
        }
        Ok(value)
    }

    /// What a text says, without its quotes.
    fn quoted(&self, at: usize) -> Result<Expr, Refusal> {
        let token = self.code.tokens[at];
        let source = token.source;
        if let Some(document) = token.document {
            let raw = source.contains('\'');
            let lines = match source.starts_with("<<~") {
                true => unindented(document),
                false => document.to_owned(),
            };
            return Ok(Expr::Text(
                parts(&lines, !raw, None).ok_or(self.code.form(at))?,
            ));
        }
        let mut letters = source.bytes();
        let (first, second) = (letters.next(), letters.next());
        let inside = |start: usize| source.get(start..source.len().max(start + 1) - 1);
        let quoted = |start: usize, computes: bool| -> Option<Expr> {
            let quote = source.as_bytes().last().copied();
            Some(Expr::Text(parts(inside(start)?, computes, quote)?))
        };
        match (first, second) {
            (Some(b'"'), _) => quoted(1, true),
            (Some(b'\''), _) => quoted(1, false),
            (Some(b'%'), Some(b'q')) => quoted(3, false),
            (Some(b'%'), Some(b'Q')) => quoted(3, true),
            (Some(b'%'), Some(b'(' | b'[' | b'{' | b'<' | b'|' | b'!')) => quoted(2, true),
            (Some(b'%'), Some(kind @ (b'w' | b'i'))) => inside(3).map(|words| {
                let words = words.split_whitespace().map(str::to_owned);
                Expr::List(match kind {
                    b'i' => words.map(Expr::Symbol).collect(),
                    _ => words
                        .map(|word| Expr::Text(vec![Part::Text(word)]))
                        .collect(),
                })
            }),
            (Some(b'%'), Some(b'W')) => inside(3).and_then(|words| {
                let words = words.split_whitespace();
                let words = words.map(|word| Some(Expr::Text(parts(word, true, None)?)));
                words.collect::<Option<_>>().map(Expr::List)
            }),
            (Some(b':'), Some(b'"' | b'\'')) => inside(2).map(|name| Expr::Symbol(name.to_owned())),
            (Some(b'/'), _) => Some(pattern(source, 1)),
            (Some(b'%'), Some(b'r')) => Some(pattern(source, 3)),
            (Some(b'`'), _) => {
                inside(1).and_then(|line| Some(Expr::Command(parts(line, true, None)?)))
            }
            (Some(b'%'), Some(b'x')) => Some(Expr::Strange("a command")),
            // A name like another, once it has a value.
            (Some(b'@'), _) => Some(Expr::Call(Box::new(Call {
                on: None,
                name: source.to_owned(),
                args: Vec::new(),
                block: None,
            }))),
            (Some(b'$'), _) => Some(Expr::Strange("a variable of its own")),
            _ => None,
        }
        .ok_or(self.code.form(at))
    }
}

/// A pattern of Ruby, which begins at `start`, for the expressions of this program: they say
/// the same things, but for a few.
fn pattern(source: &str, start: usize) -> Expr {
    let strange = Expr::Strange("a pattern");
    let end = source.trim_end_matches(|c: char| c.is_ascii_alphanumeric());
    let options = &source[end.len()..];
    let Some(inside) = source.get(start..end.len().max(start + 1) - 1) else {
        return strange;
    };
    // `^` and `$` are those of each line. `\Z` and `\h` are something else, or nothing, here.
    let mut set = "m".to_owned();
    for option in options.chars() {
        match option {
            'i' | 'x' => set.push(option),
            'm' => set.push('s'),
            'o' | 'n' | 'u' => {}
            _ => return strange,
        }
    }
    let odd = ["#{", "\\Z", "\\h", "\\H", "\\G", "\\K", "\\R"];
    let text = format!("(?{set}){}", inside.replace("\\/", "/"));
    match !odd.iter().any(|odd| inside.contains(odd)) && regex::Regex::new(&text).is_ok() {
        true => Expr::Pattern(text),
        false => strange,
    }
}

/// The lines of a document, without what all of them begin with.
fn unindented(document: &str) -> String {
    let blank = |line: &str| line.trim().is_empty();
    let indent = |line: &str| line.len() - line.trim_start_matches([' ', '\t']).len();
    let lines = document.lines().filter(|line| !blank(line));
    let common = lines.map(indent).min().unwrap_or(0);
    let mut out = String::with_capacity(document.len());
    for line in document.split_inclusive('\n') {
        let cut = common.min(indent(line));
        out.push_str(&line[cut..]);
    }
    out
}

/// What is between quotes: what is written as it is, and what is computed. `quote` is what
/// closes it.
fn parts(text: &str, computes: bool, quote: Option<u8>) -> Option<Vec<Part>> {
    let mut found = Vec::new();
    let mut plain = String::new();
    let mut rest = text;
    while let Some(c) = rest.chars().next() {
        rest = &rest[c.len_utf8()..];
        match c {
            '\\' => {
                let escaped = rest.chars().next()?;
                rest = &rest[escaped.len_utf8()..];
                match (computes, escaped) {
                    (false, '\\') if quote.is_some() => plain.push('\\'),
                    (false, c) if quote.is_some_and(|q| char::from(q) == c) => plain.push(c),
                    // In a document without quotes, each is itself.
                    (false, c) => plain.extend(['\\', c]),
                    (true, 'n') => plain.push('\n'),
                    (true, 't') => plain.push('\t'),
                    (true, 's') => plain.push(' '),
                    (true, 'r') => plain.push('\r'),
                    (true, 'e') => plain.push('\u{1b}'),
                    (true, '\n') => {}
                    // By their numbers: nobody needs them in a formula.
                    (true, c) if c.is_ascii_alphanumeric() => return None,
                    (true, c) => plain.push(c),
                }
            }
            '#' if computes && rest.starts_with('{') => {
                let end = computed(&rest[1..])?;
                if !plain.is_empty() {
                    found.push(Part::Text(std::mem::take(&mut plain)));
                }
                found.push(Part::Code(rest[1..=end].to_owned()));
                rest = &rest[end + 2..];
            }
            c => plain.push(c),
        }
    }
    if !plain.is_empty() {
        found.push(Part::Text(plain));
    }
    Some(found)
}

/// Where what is computed ends: at the `}` that nothing in it opened.
fn computed(text: &str) -> Option<usize> {
    let mut depth = 0_u32;
    let mut quote = None;
    let mut escaped = false;
    for (at, byte) in text.bytes().enumerate() {
        match (quote, byte) {
            _ if std::mem::take(&mut escaped) => {}
            (Some(_), b'\\') => escaped = true,
            (Some(open), byte) if byte == open => quote = None,
            (Some(_), _) => {}
            (None, b'"' | b'\'') => quote = Some(byte),
            (None, b'{') => depth += 1,
            (None, b'}') if depth == 0 => return Some(at),
            (None, b'}') => depth -= 1,
            _ => {}
        }
    }
    None
}
