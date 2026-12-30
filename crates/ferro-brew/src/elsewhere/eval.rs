//! What a file of another tap comes to on one system. The words of Ruby itself are done here
//! (`if`, texts, versions, paths); those of a formula or of a cask are done by its [`Words`].
//! A word that nobody knows is a refusal: what it does cannot be guessed.

use std::collections::HashMap;

use super::keg::{Files, Only};
use super::syntax::{Block, Branch, Call, Code, Expr, Part, Span};
use super::{Refusal, System};
use crate::glob;
use crate::{tag, version};

/// Far more than any file needs: a method that calls itself ends.
const STEPS: u32 = 20_000;
const DEEPEST: usize = 40;
/// The longest text that is made.
const LONGEST: usize = 1024 * 1024;
/// All that is made, one thing after the other.
const HEAVIEST: usize = 128 * LONGEST;

pub(super) type Answer<T> = Result<T, Refusal>;

#[derive(Clone, PartialEq, Debug)]
pub(super) enum Value {
    Nil,
    Bool(bool),
    Number(i64),
    Text(String),
    Symbol(String),
    Version(String),
    /// Absolute, or a place of [`super::BUILD`].
    Path(String),
    /// The files of what is unpacked that a pattern finds: known only then.
    Files {
        pattern: String,
        only: Option<Only>,
    },
    /// Whether a file will be there, or not, once it is unpacked.
    There(Files, bool),
    Pattern(String),
    List(Vec<Value>),
    Map(Vec<(Value, Value)>),
    /// The version of macOS.
    Macos(u32),
    Constant(String),
    /// Something with methods of its own, by name.
    Thing(&'static str, String),
}

/// A call, once its arguments are known.
pub(super) struct Called<'c> {
    pub code: &'c Code<'c>,
    pub name: &'c str,
    pub args: Vec<Value>,
    pub block: Option<&'c Block>,
}

/// The words of a formula, or of a cask.
pub(super) trait Words {
    /// A word alone, with what it is given; `None` when it is not one of its own.
    fn word(&mut self, run: &mut Run<'_>, call: &Called<'_>) -> Answer<Option<Value>>;

    /// What is asked of a value; `None` when it is not one of its own.
    fn method(&mut self, run: &mut Run<'_>, on: &Value, call: &Called<'_>)
    -> Answer<Option<Value>>;

    /// What comes next is only done if a file is there, or is not, or is done in any case.
    fn fork(&mut self, _: Fork<'_>) -> Answer<()> {
        Err(Refusal::said(
            "it looks at the files that are there to decide",
        ))
    }

    /// What is done in this case cannot be followed.
    fn stop(&mut self, _: &Refusal) {}

    /// Whether there will be such a file.
    fn there(&self, _: &Value) -> Answer<Value> {
        Err(depends())
    }

    /// Whether it reads an application, whose version is cut in another way.
    fn is_cask(&self) -> bool {
        false
    }
}

fn depends() -> Refusal {
    Refusal::said("it looks at the files that are there to decide")
}

/// The parts of what depends on a file that is not there yet.
pub(super) enum Fork<'f> {
    Then,
    Otherwise,
    /// The file, and whether it has to be there for the first part.
    End(&'f Files, bool),
}

pub(super) struct Run<'s> {
    pub system: &'s System<'s>,
    /// The whole file: its methods are there.
    file: &'s Code<'s>,
    names: Vec<HashMap<String, Value>>,
    /// The methods the file has: their parameters, and what they do.
    methods: HashMap<String, (Vec<String>, Span)>,
    steps: u32,
    depth: usize,
    /// How much was made until now.
    made: usize,
    /// The blocks of the method that is being done, one in the other, and whether one of them
    /// ended it (`return`).
    blocks: usize,
    leaves: bool,
}

/// What a block comes to, and whether it said so (`return`).
type Ended = (Value, bool);

impl Value {
    pub fn is_true(&self) -> bool {
        !matches!(self, Value::Nil | Value::Bool(false))
    }

    /// As in a text.
    pub fn text(&self) -> Answer<String> {
        Ok(match self {
            Value::Nil => String::new(),
            Value::Bool(value) => value.to_string(),
            Value::Number(number) => number.to_string(),
            Value::Text(text) | Value::Symbol(text) | Value::Version(text) | Value::Path(text) => {
                text.clone()
            }
            Value::Macos(version) => version.to_string(),
            _ => return Err(Refusal::said("what it writes in a text is not known here")),
        })
    }

    /// The options at the end of the arguments.
    pub fn options(args: &[Value]) -> (&[Value], &[(Value, Value)]) {
        match args.split_last() {
            Some((Value::Map(options), before)) => (before, options),
            _ => (args, &[]),
        }
    }

    pub fn list(self) -> Vec<Value> {
        match self {
            Value::List(items) => items,
            Value::Nil => Vec::new(),
            other => vec![other],
        }
    }
}

impl<'s> Run<'s> {
    pub fn new(file: &'s Code<'s>, system: &'s System<'s>) -> Run<'s> {
        Run {
            system,
            file,
            names: vec![HashMap::new()],
            methods: HashMap::new(),
            steps: 0,
            depth: 0,
            made: 0,
            blocks: 0,
            leaves: false,
        }
    }

    /// What the file itself says to do for `name`.
    pub fn method_of(&self, name: &str) -> Option<Span> {
        self.methods.get(name).map(|(_, inside)| *inside)
    }

    pub fn define(&mut self, name: &str, params: Vec<String>, inside: Span) {
        self.methods.insert(name.to_owned(), (params, inside));
    }

    fn step(&mut self) -> Answer<()> {
        self.steps += 1;
        match self.steps > STEPS {
            true => Err(Refusal::said("it never ends")),
            false => Ok(()),
        }
    }

    /// Does what a block says; what it comes to is what its last statement does.
    pub fn block(&mut self, code: &Code<'_>, words: &mut dyn Words, inside: Span) -> Answer<Value> {
        self.blocks += 1;
        let done = self.run(code, words, inside);
        self.blocks -= 1;
        let (value, returns) = done?;
        // From a block, it is the whole method that is left.
        self.leaves = returns && self.blocks > 0;
        Ok(value)
    }

    /// As deep as anything can be in another.
    fn deeper<T>(&mut self, does: impl FnOnce(&mut Self) -> Answer<T>) -> Answer<T> {
        self.depth += 1;
        if self.depth > DEEPEST * 4 {
            return Err(Refusal::said("it never ends"));
        }
        let done = does(self);
        self.depth -= 1;
        done
    }

    /// Adds what was made to the rest.
    fn weigh(&mut self, value: &Value) -> Answer<()> {
        fn weight(value: &Value) -> usize {
            // A small one takes room too: a list of numbers is not light.
            size_of::<Value>()
                + match value {
                    Value::Text(text) | Value::Path(text) | Value::Version(text) => text.len(),
                    Value::List(items) => items.iter().map(weight).sum(),
                    Value::Map(items) => items.iter().map(|(k, v)| weight(k) + weight(v)).sum(),
                    _ => 0,
                }
        }
        self.made += weight(value);
        match self.made > HEAVIEST {
            true => Err(Refusal::said("it writes a text without end")),
            false => Ok(()),
        }
    }

    fn run(&mut self, code: &Code<'_>, words: &mut dyn Words, inside: Span) -> Answer<Ended> {
        let mut last = Value::Nil;
        for statement in code.statements(inside) {
            let line = code.line(statement.from);
            self.step()?;
            let (value, returns) = self
                .statement(code, words, statement)
                .map_err(|refusal| refusal.at(line))?;
            if returns || self.leaves {
                return Ok((value, true));
            }
            last = value;
        }
        Ok((last, false))
    }

    fn condition(&mut self, code: &Code<'_>, words: &mut dyn Words, of: Span) -> Answer<Value> {
        let condition = code.expression(of)?;
        let value = self.value(code, words, &condition)?;
        decided(words, value)
    }

    /// The first branch whose condition holds. `wanted`: the first one is an `if`.
    fn branches(
        &mut self,
        code: &Code<'_>,
        words: &mut dyn Words,
        branches: &[Branch],
        wanted: bool,
    ) -> Answer<Ended> {
        self.deeper(|run| run.branch(code, words, branches, wanted))
    }

    fn branch(
        &mut self,
        code: &Code<'_>,
        words: &mut dyn Words,
        branches: &[Branch],
        wanted: bool,
    ) -> Answer<Ended> {
        let Some(((condition, inside), rest)) = branches.split_first() else {
            return Ok((Value::Nil, false));
        };
        let holds = match condition {
            Some(condition) => self.condition(code, words, *condition)?,
            None => return self.run(code, words, *inside),
        };
        match holds {
            Value::There(files, there) => self.forked(
                words,
                &files,
                there == wanted,
                |run, words, first| match first {
                    true => run.run(code, words, *inside),
                    false => run.branches(code, words, rest, true),
                },
            ),
            holds if holds.is_true() == wanted => self.run(code, words, *inside),
            _ => self.branches(code, words, rest, true),
        }
    }

    /// Follows both ways, when only the files that are unpacked tell which one it is.
    fn forked(
        &mut self,
        words: &mut dyn Words,
        files: &Files,
        there: bool,
        mut way: impl FnMut(&mut Self, &mut dyn Words, bool) -> Answer<Ended>,
    ) -> Answer<Ended> {
        let names = self.names.clone();
        for first in [true, false] {
            words.fork(match first {
                true => Fork::Then,
                false => Fork::Otherwise,
            })?;
            let done = way(self, words, first);
            self.leaves = false;
            let depends = || Refusal::said("it looks at the files that are there to decide");
            let done = match done {
                Ok((_, true)) => Err(depends()),
                // What follows would not be the same.
                Ok(_) if self.names != names => Err(depends()),
                done => done,
            };
            if let Err(refusal) = done {
                words.stop(&refusal);
                self.names.clone_from(&names);
            }
        }
        words.fork(Fork::End(files, there))?;
        Ok((Value::Nil, false))
    }

    /// `case … when … end`
    fn case(&mut self, code: &Code<'_>, words: &mut dyn Words, at: usize) -> Answer<Ended> {
        let (about, branches) = code.whens(at)?;
        let about = match about {
            Some(about) => Some(self.condition(code, words, about)?),
            None => None,
        };
        for (values, inside) in branches {
            let mut holds = values.is_none();
            for value in values.into_iter().flatten() {
                let value = self.condition(code, words, value)?;
                if matches!(value, Value::There(..)) {
                    return Err(Refusal::said(
                        "it looks at the files that are there to decide",
                    ));
                }
                holds = holds
                    || match &about {
                        Some(about) => self.is_case(about, value)?,
                        None => value.is_true(),
                    };
            }
            if holds {
                return self.run(code, words, inside);
            }
        }
        Ok((Value::Nil, false))
    }

    fn is_case(&self, about: &Value, value: Value) -> Answer<bool> {
        match (about, &value) {
            (Value::Text(text) | Value::Version(text), Value::Pattern(pattern)) => {
                Ok(regex(pattern)?.is_match(text))
            }
            (_, Value::Pattern(_) | Value::Constant(_)) => Err(Refusal::word("when")),
            _ => Ok(self.binary("==", about.clone(), value)?.is_true()),
        }
    }

    fn statement(&mut self, code: &Code<'_>, words: &mut dyn Words, of: Span) -> Answer<Ended> {
        self.deeper(|run| run.stated(code, words, of))
    }

    fn stated(&mut self, code: &Code<'_>, words: &mut dyn Words, of: Span) -> Answer<Ended> {
        use crate::tapversion::tokens::What;
        let first = code.what(of.from);
        let whole = |at: usize| code.closed(at) == Some(of.to - 1);
        match first {
            What::Word("if" | "unless") if whole(of.from) => {
                let branches = code.branches(of.from)?;
                return self.branches(code, words, &branches, first == What::Word("if"));
            }
            What::Word("case") if whole(of.from) => return self.case(code, words, of.from),
            What::Word("begin") if whole(of.from) => {
                return self.run(code, words, code.begun(of.from)?);
            }
            // A method is kept by its place in the file.
            What::Word("def") if !std::ptr::addr_eq(code, self.file) => {
                return Err(Refusal::word("def"));
            }
            What::Word("def") => {
                self.note_method(code, of);
                return Ok((Value::Nil, false));
            }
            _ => {}
        }
        if let Some((done, wanted, condition)) = code.modifier(of) {
            return match self.condition(code, words, condition)? {
                Value::There(files, there) => self.forked(
                    words,
                    &files,
                    there == wanted,
                    |run, words, first| match first {
                        true => run.statement(code, words, done),
                        false => Ok((Value::Nil, false)),
                    },
                ),
                holds if holds.is_true() == wanted => self.statement(code, words, done),
                _ => Ok((Value::Nil, false)),
            };
        }
        let after = |more: usize| Span {
            from: of.from + more,
            to: of.to,
        };
        match first {
            What::Word("return") if of.to == of.from + 1 => return Ok((Value::Nil, true)),
            What::Word("return") => {
                let value = code.expression(after(1))?;
                return Ok((self.value(code, words, &value)?, true));
            }
            What::Word(
                name @ ("case" | "while" | "until" | "for" | "begin" | "class" | "module"),
            ) => {
                return Err(Refusal::word(name));
            }
            What::Word(_) | What::Other if of.to > of.from + 2 => {
                let name = code.source(of.from);
                let sign = code.source(of.from + 1);
                if matches!(sign, "=" | "+=" | "||=") {
                    let value = self.statement(code, words, after(2))?.0;
                    let before = self.name(name).cloned();
                    let value = match (sign, before) {
                        ("+=", Some(before)) => self.binary("+", before, value)?,
                        ("+=", None) => return Err(Refusal::word(name)),
                        ("||=", Some(before)) if is_one_found(&before) => one_or(before, value)?,
                        ("||=", Some(before)) if before.is_true() => before,
                        _ => value,
                    };
                    self.set(name, value.clone());
                    return Ok((value, false));
                }
            }
            _ => {}
        }
        // `ENV["x"] = "y"`: what surrounds a program that is not run here.
        if first == What::Word("ENV") {
            return Ok((Value::Nil, false));
        }
        let expression = code.expression(of)?;
        Ok((self.value(code, words, &expression)?, false))
    }

    /// `def name(a, b) … end`.
    fn note_method(&mut self, code: &Code<'_>, of: Span) {
        use crate::tapversion::tokens::What;
        let What::Word(name) = code.what(of.from + 1) else {
            return;
        };
        let (mut name, mut from) = (name.to_owned(), of.from + 2);
        let mut params = Vec::new();
        if code.source(from) == "." {
            // `def self.name`, kept with `self.`: only a condition asks its class.
            let What::Word(own) = code.what(from + 1) else {
                return;
            };
            name = format!("{name}.{own}");
            from += 2;
        }
        if code.what(from) == What::Sign(b'(')
            && let Some(end) = code.closed(from)
        {
            for at in from + 1..end {
                if let What::Word(name) = code.what(at) {
                    params.push(name.to_owned());
                }
            }
            from = end + 1;
        }
        let to = code.closed(of.from).unwrap_or(of.to);
        self.define(&name, params, Span { from, to });
    }

    pub fn name(&self, name: &str) -> Option<&Value> {
        self.names.last().and_then(|names| names.get(name))
    }

    pub fn set(&mut self, name: &str, value: Value) {
        if let Some(names) = self.names.last_mut() {
            names.insert(name.to_owned(), value);
        }
    }

    pub fn value(&mut self, code: &Code<'_>, words: &mut dyn Words, of: &Expr) -> Answer<Value> {
        self.step()?;
        let value = self.deeper(|run| run.valued(code, words, of))?;
        self.weigh(&value)?;
        Ok(value)
    }

    fn valued(&mut self, code: &Code<'_>, words: &mut dyn Words, of: &Expr) -> Answer<Value> {
        Ok(match of {
            Expr::Nil => Value::Nil,
            Expr::Bool(value) => Value::Bool(*value),
            Expr::Number(number) => Value::Number(*number),
            Expr::Symbol(name) => Value::Symbol(name.clone()),
            Expr::Constant(name) => match self.name(name) {
                Some(value) => value.clone(),
                None => match name.as_str() {
                    "HOMEBREW_PREFIX" => Value::Path(self.system.root()),
                    "HOMEBREW_CELLAR" => Value::Path(self.system.cellar()),
                    _ => Value::Constant(name.clone()),
                },
            },
            Expr::Pattern(pattern) => Value::Pattern(pattern.clone()),
            Expr::Command(parts) => {
                let line = self.value(code, words, &Expr::Text(parts.clone()))?;
                let called = Called {
                    code,
                    name: "`",
                    args: vec![line],
                    block: None,
                };
                let value = words.word(self, &called)?;
                value.ok_or_else(|| Refusal::said("it has a command, which is not read here"))?
            }
            Expr::Strange(what) => {
                return Err(Refusal::said(&format!(
                    "it has {what}, which is not read here"
                )));
            }
            Expr::Text(parts) => {
                let mut text = String::new();
                for part in parts {
                    match part {
                        Part::Text(part) => text.push_str(part),
                        Part::Code(inside) => {
                            text.push_str(&self.computed(words, inside)?.text()?);
                        }
                    }
                    if text.len() > LONGEST {
                        return Err(Refusal::said("it writes a text without end"));
                    }
                }
                Value::Text(text)
            }
            Expr::List(items) => Value::List(self.values(code, words, items)?),
            Expr::Map(items) => Value::Map(
                items
                    .iter()
                    .map(|(key, value)| {
                        Ok((
                            self.value(code, words, key)?,
                            self.value(code, words, value)?,
                        ))
                    })
                    .collect::<Answer<_>>()?,
            ),
            Expr::All(list) => self.value(code, words, list)?,
            Expr::Not(value) => match self.decision(code, words, value)? {
                Value::There(files, there) => Value::There(files, !there),
                value => Value::Bool(!value.is_true()),
            },
            Expr::Either(three) => {
                let [first, second, third] = &**three;
                let first = self.decision(code, words, first)?;
                if matches!(first, Value::There(..)) {
                    return Err(Refusal::said(
                        "it looks at the files that are there to decide",
                    ));
                }
                match first.is_true() {
                    true => self.value(code, words, second)?,
                    false => self.value(code, words, third)?,
                }
            }
            Expr::Binary(operator, left, right) => {
                let variable = (*operator == "<<").then(|| added_to(left)).flatten();
                let mut left = self.value(code, words, left)?;
                if matches!(*operator, "&&" | "and") {
                    left = decided(words, left)?;
                }
                match *operator {
                    "||" | "or" if is_one_found(&left) => {
                        let right = self.value(code, words, right)?;
                        one_or(left, right)?
                    }
                    // `file.exist? && …`: the file decides, if nothing else does.
                    "&&" | "and" | "||" | "or" if matches!(left, Value::There(..)) => {
                        let right = self.value(code, words, right)?;
                        let is_and = matches!(*operator, "&&" | "and");
                        match right {
                            Value::There(..) => {
                                return Err(Refusal::said(
                                    "it looks at the files that are there to decide",
                                ));
                            }
                            right if right.is_true() == is_and => left,
                            right => right,
                        }
                    }
                    "&&" | "and" if !left.is_true() => left,
                    "||" | "or" if left.is_true() => left,
                    "&&" | "and" | "||" | "or" => self.value(code, words, right)?,
                    operator => {
                        let right = self.value(code, words, right)?;
                        let value = self.binary(operator, left, right)?;
                        // It is the variable itself that grows.
                        match variable {
                            Some(To::Name(name)) if self.name(name).is_some() => {
                                self.set(name, value.clone());
                            }
                            Some(_) => return Err(Refusal::word("<<")),
                            None => {}
                        }
                        value
                    }
                }
            }
            Expr::Call(call) => self.call(code, words, call)?,
        })
    }

    /// The value of what is to be true or not.
    fn decision(&mut self, code: &Code<'_>, words: &mut dyn Words, of: &Expr) -> Answer<Value> {
        let value = self.value(code, words, of)?;
        decided(words, value)
    }

    /// What is computed in a text.
    fn computed(&mut self, words: &mut dyn Words, inside: &str) -> Answer<Value> {
        let nowhere = |refusal: Refusal| refusal.nowhere();
        let code = Code::new(inside).map_err(nowhere)?;
        let expression = code.expression(code.all()).map_err(nowhere)?;
        self.value(&code, words, &expression).map_err(nowhere)
    }

    fn values(
        &mut self,
        code: &Code<'_>,
        words: &mut dyn Words,
        items: &[Expr],
    ) -> Answer<Vec<Value>> {
        let mut values = Vec::with_capacity(items.len());
        for item in items {
            let value = self.value(code, words, item)?;
            match item {
                Expr::All(_) => values.extend(value.list()),
                _ => values.push(value),
            }
        }
        Ok(values)
    }

    fn binary(&self, operator: &str, left: Value, right: Value) -> Answer<Value> {
        use Value::{List, Macos, Path, Text, Version};
        let odd = || {
            Refusal::said(&format!(
                "`{operator}` is not between two things known here"
            ))
        };
        // Whether they are the same is not known here.
        let unknown = |value: &Value| {
            use Value::{Constant, Files, There, Thing};
            matches!(value, Constant(_) | Files { .. } | There(..) | Thing(..))
        };
        if matches!(operator, "==" | "!=") && (unknown(&left) || unknown(&right)) {
            return Err(odd());
        }
        if matches!((operator, &left), ("==" | "!=", Macos(_)))
            && right != Value::Nil
            && self.compare(&left, &right).is_none()
        {
            return Err(odd());
        }
        Ok(match (operator, left, right) {
            ("==", left, right) => Value::Bool(
                self.compare(&left, &right)
                    .map_or_else(|| left == right, std::cmp::Ordering::is_eq),
            ),
            ("!=", left, right) => {
                let same = self.binary("==", left, right)?;
                Value::Bool(!same.is_true())
            }
            ("<" | "<=" | ">" | ">=", left, right) => {
                let order = self.compare(&left, &right).ok_or_else(odd)?;
                Value::Bool(match operator {
                    "<" => order.is_lt(),
                    "<=" => order.is_le(),
                    ">" => order.is_gt(),
                    _ => order.is_ge(),
                })
            }
            ("/", Path(path), right @ (Text(_) | Version(_) | Path(_))) => {
                Path(joined(&path, &right.text()?))
            }
            ("+", Path(path), Text(more)) => Path(joined(&path, &more)),
            ("+", Text(left), right @ (Text(_) | Version(_) | Path(_))) => {
                Text(left + &right.text()?)
            }
            ("<<", Text(left), Text(right)) => Text(left + &right),
            ("+", List(mut left), List(right)) => {
                left.extend(right);
                List(left)
            }
            ("+", Value::Number(left), Value::Number(right)) => {
                Value::Number(left.checked_add(right).ok_or_else(odd)?)
            }
            (_, Macos(_), _) => return Err(odd()),
            _ => return Err(odd()),
        })
    }

    /// `None` when neither comes before the other.
    fn compare(&self, left: &Value, right: &Value) -> Option<std::cmp::Ordering> {
        use Value::{Macos, Number, Symbol, Text, Version};
        match (left, right) {
            (Macos(here), Symbol(name)) => Some(here.cmp(&tag::macos_major(name)?)),
            // It is without what follows, as for Homebrew: 13 comes before 13.3.
            (Macos(here), Text(text) | Version(text)) => {
                text.split('.').next()?.parse::<u32>().ok()?;
                Some(version::compare(&here.to_string(), text))
            }
            (Macos(here), Number(number)) => Some(i64::from(*here).cmp(number)),
            (Version(left), Number(right)) => Some(version::compare(left, &right.to_string())),
            (Number(left), Number(right)) => Some(left.cmp(right)),
            (Version(left), Version(right) | Text(right)) => Some(version::compare(left, right)),
            _ => None,
        }
    }

    fn call(&mut self, code: &Code<'_>, words: &mut dyn Words, call: &Call) -> Answer<Value> {
        let on = match &call.on {
            Some(on) => Some(self.value(code, words, on)?),
            None => None,
        };
        // A name that was given a value.
        if on.is_none()
            && call.args.is_empty()
            && call.block.is_none()
            && let Some(value) = self.name(&call.name)
        {
            return Ok(value.clone());
        }
        let args = self.values(code, words, &call.args)?;
        let called = Called {
            code,
            name: &call.name,
            args,
            block: call.block.as_ref(),
        };
        let Some(on) = on else {
            if let Some((params, inside)) = self.methods.get(&call.name).cloned() {
                return self.own(words, params, inside, called.args);
            }
            return match words.word(self, &called)? {
                Some(value) => Ok(value),
                None => Err(Refusal::word(&call.name)),
            };
        };
        if on == Value::Constant("ENV".to_owned()) {
            return Err(Refusal::said("it depends on the environment (`ENV`)"));
        }
        if let Some(value) = words.method(self, &on, &called)? {
            return Ok(value);
        }
        self.method(code, words, on, &called)
    }

    /// Calls the method `name` of the file, when it has it.
    pub fn does(
        &mut self,
        words: &mut dyn Words,
        name: &str,
        args: Vec<Value>,
    ) -> Answer<Option<Value>> {
        match self.methods.get(name).cloned() {
            Some((params, inside)) => self.own(words, params, inside, args).map(Some),
            None => Ok(None),
        }
    }

    /// Calls a method of the file.
    fn own(
        &mut self,
        words: &mut dyn Words,
        params: Vec<String>,
        inside: Span,
        args: Vec<Value>,
    ) -> Answer<Value> {
        if params.len() != args.len() || self.names.len() == DEEPEST {
            return Err(Refusal::said(
                "one of its methods is not called as it is written",
            ));
        }
        // The names of the file (`VERSION`) are those of all.
        let mut names: HashMap<String, Value> = self.names[0]
            .iter()
            .filter(|(name, _)| name.starts_with(|c: char| c.is_ascii_uppercase()))
            .map(|(name, value)| (name.clone(), value.clone()))
            .collect();
        names.extend(params.into_iter().zip(args));
        self.names.push(names);
        let blocks = std::mem::take(&mut self.blocks);
        let value = self.run(self.file, words, inside);
        self.blocks = blocks;
        self.leaves = false;
        self.names.pop();
        Ok(value?.0)
    }

    /// Does a block once for a value.
    pub fn each(
        &mut self,
        code: &Code<'_>,
        words: &mut dyn Words,
        block: &Block,
        values: Vec<Value>,
    ) -> Answer<Value> {
        // Those of the block hide those of the same name around it, and only in there.
        let hidden = self.names.last().cloned().unwrap_or_default();
        for (name, value) in block.params.iter().zip(values) {
            self.set(name, value);
        }
        let done = self.block(code, words, block.inside);
        for name in &block.params {
            if let Some(value) = hidden.get(name) {
                self.set(name, value.clone());
            }
        }
        done
    }

    /// The methods that texts, versions, lists and paths have.
    fn method(
        &mut self,
        code: &Code<'_>,
        words: &mut dyn Words,
        on: Value,
        call: &Called<'_>,
    ) -> Answer<Value> {
        use Value::{Constant, List, Macos, Map, Number, Path, Text, Version};
        let unknown = || Refusal::word(call.name);
        let given = call.args.as_slice();
        let words_of = |value: &Value| -> Answer<String> {
            match value {
                Text(text) | Version(text) => Ok(text.clone()),
                _ => Err(unknown()),
            }
        };
        Ok(match (&on, call.name, given) {
            (Value::Files { .. }, "any?" | "present?", []) => words.there(&on)?,
            (Value::Files { .. }, "empty?" | "none?" | "blank?", []) => opposite(words.there(&on)?),
            (on, "nil?", []) if is_one_found(on) => opposite(words.there(on)?),
            (_, "nil?", []) => Value::Bool(on == Value::Nil),
            (_, "present?", []) => Value::Bool(match &on {
                Text(text) => !text.trim().is_empty(),
                List(items) => !items.is_empty(),
                on => on.is_true(),
            }),
            (_, "freeze" | "dup", []) => on,
            (Constant(name), method, given) => self.constant(name, method, given)?,
            (Macos(_), "to_s" | "major", []) => on,
            (Version(version), method, [])
                if let Some(value) = of_version(version, method, words.is_cask()) =>
            {
                value
            }
            (Text(text) | Version(text) | Value::Symbol(text), "to_s" | "to_str", []) => {
                Text(text.clone())
            }
            (Path(path), "to_s" | "to_str", []) => Text(path.clone()),
            (Path(_), "to_path" | "to_pathname" | "expand_path" | "cleanpath", []) => on,
            (Path(path), "parent" | "dirname", []) => Path(
                path.rsplit_once('/')
                    .map_or("", |(before, _)| before)
                    .to_owned(),
            ),
            (Path(path), "basename", []) => {
                Text(path.rsplit('/').next().unwrap_or_default().to_owned())
            }
            (Path(path), "join", [more]) => Path(joined(path, &more.text()?)),
            (Text(text) | Version(text), "to_sym", []) => Value::Symbol(text.clone()),
            (Text(text) | Version(text), method, [Value::Pattern(pattern), rest @ ..]) => {
                let pattern = regex(pattern)?;
                if let ("sub" | "gsub", [with]) = (method, rest)
                    && (text.len() + 1).saturating_mul(words_of(with)?.len()) > LONGEST
                {
                    return Err(Refusal::said("it writes a text without end"));
                }
                match (method, rest) {
                    ("sub", [with]) => Text(
                        pattern
                            .replacen(text, 1, &*replacement(&words_of(with)?))
                            .into(),
                    ),
                    ("gsub", [with]) => Text(
                        pattern
                            .replace_all(text, &*replacement(&words_of(with)?))
                            .into(),
                    ),
                    ("match?", []) => Value::Bool(pattern.is_match(text)),
                    ("[]" | "slice", part) => {
                        let part = match part {
                            [] => 0,
                            [Number(part)] => usize::try_from(*part).map_err(|_| unknown())?,
                            _ => return Err(unknown()),
                        };
                        let found = pattern.captures(text);
                        let found =
                            found.and_then(|found| Some(found.get(part)?.as_str().to_owned()));
                        found.map_or(Value::Nil, Text)
                    }
                    _ => return Err(unknown()),
                }
            }
            (Text(text) | Version(text) | Value::Symbol(text), _, _)
                if let Some(value) = of_text(text, call.name, given, &words_of)? =>
            {
                value
            }
            (Map(items), "[]" | "fetch", [key]) => {
                let found = items.iter().find(|(name, _)| name == key);
                match found {
                    Some((_, value)) => value.clone(),
                    None if call.name == "[]" => Value::Nil,
                    None => return Err(unknown()),
                }
            }
            (List(items), "each", []) if call.block.is_some() => {
                let block = call.block.ok_or_else(unknown)?;
                for item in items.clone() {
                    self.step()?;
                    self.each(code, words, block, vec![item])?;
                    if self.leaves {
                        break;
                    }
                }
                on
            }
            (Map(items), "each", []) if call.block.is_some() => {
                let block = call.block.ok_or_else(unknown)?;
                for (key, value) in items.clone() {
                    self.step()?;
                    self.each(code, words, block, vec![key, value])?;
                    if self.leaves {
                        break;
                    }
                }
                on
            }
            (List(items), method, given) => {
                let nth = |at: usize| items.get(at).cloned().unwrap_or(Value::Nil);
                match (method, given) {
                    ("first", []) => nth(0),
                    ("second", []) => nth(1),
                    ("third", []) => nth(2),
                    ("fourth", []) => nth(3),
                    ("last", []) => items.last().cloned().unwrap_or(Value::Nil),
                    ("[]" | "fetch", [Number(at)]) => {
                        let len = i64::try_from(items.len()).unwrap_or(i64::MAX);
                        let at = if *at < 0 { len + *at } else { *at };
                        usize::try_from(at).map_or(Value::Nil, nth)
                    }
                    ("empty?", []) => Value::Bool(items.is_empty()),
                    ("include?", [item]) => Value::Bool(items.contains(item)),
                    ("compact", []) => List(
                        items
                            .iter()
                            .filter(|i| **i != Value::Nil)
                            .cloned()
                            .collect(),
                    ),
                    ("join", given) => {
                        let between = match given {
                            [] => String::new(),
                            [between] => words_of(between)?,
                            _ => return Err(unknown()),
                        };
                        let mut text = String::new();
                        for (at, item) in items.iter().enumerate() {
                            if at > 0 {
                                text.push_str(&between);
                            }
                            text.push_str(&item.text()?);
                            if text.len() > LONGEST {
                                return Err(Refusal::said("it writes a text without end"));
                            }
                        }
                        Text(text)
                    }
                    _ => return Err(unknown()),
                }
            }
            (
                Value::Files {
                    pattern,
                    only: None,
                },
                "first" | "last",
                [],
            ) => Value::Files {
                pattern: pattern.clone(),
                only: Some(match call.name {
                    "first" => Only::First,
                    _ => Only::Last,
                }),
            },
            _ => return Err(unknown()),
        })
    }

    /// What a file asks of the machine.
    fn constant(&self, name: &str, method: &str, given: &[Value]) -> Answer<Value> {
        let system = self.system;
        let arm = system.is_arm();
        let linux = system.tag.is_linux();
        let yes = |value: bool| Ok(Value::Bool(value));
        match (name, method, given) {
            ("OS", "mac?", []) => yes(!linux),
            ("OS", "linux?", []) => yes(linux),
            ("OS", "kernel_name", []) => Ok(Value::Text(match linux {
                true => "Linux".to_owned(),
                false => "Darwin".to_owned(),
            })),
            ("Hardware::CPU", "arm?" | "arm64?", []) => yes(arm),
            ("Hardware::CPU", "intel?" | "x86_64?", []) => yes(!arm),
            ("Hardware::CPU", "is_64_bit?" | "is_64_bit", []) => yes(true),
            (
                "Hardware::CPU",
                "is_32_bit?" | "ppc?" | "ppc64le?" | "in_rosetta2?" | "virtualized?",
                [],
            ) => yes(false),
            ("Hardware::CPU", "physical_cpu_arm64?", []) => yes(arm),
            ("Hardware::CPU", "avx2?", []) => yes(!arm && system.avx2),
            ("Hardware::CPU", "arch" | "type" | "family", []) => Ok(Value::Symbol(
                match (method, arm) {
                    ("arch", true) => "arm64",
                    ("arch", false) => "x86_64",
                    ("type", true) => "arm",
                    ("type", false) => "intel",
                    _ => return Err(Refusal::word(method)),
                }
                .to_owned(),
            )),
            ("MacOS" | "OS::Mac", "version", []) => match system.tag.macos() {
                Some(version) => Ok(Value::Macos(version)),
                None => Err(Refusal::said("it wants a version of macOS")),
            },
            ("MacOS" | "OS::Mac", "full_version", []) => match system.macos {
                Some(version) => Ok(Value::Version(version.trim().to_owned())),
                None => Err(Refusal::said("it wants a version of macOS")),
            },
            ("Dir", "[]" | "glob", patterns) if !patterns.is_empty() => {
                let mut found = Vec::new();
                for pattern in patterns {
                    let (Value::Text(pattern) | Value::Path(pattern)) = pattern else {
                        return Err(Refusal::word(method));
                    };
                    found.push(Value::Files {
                        pattern: pattern.clone(),
                        only: None,
                    });
                }
                match found.len() {
                    1 => Ok(found.remove(0)),
                    _ => Ok(Value::List(found)),
                }
            }
            ("Pathname", "new", [Value::Text(path) | Value::Path(path)])
                if path.starts_with('/') =>
            {
                Ok(Value::Path(path.clone()))
            }
            ("Formula", "[]", [Value::Text(formula)]) if crate::valid_name(formula) => {
                Ok(Value::Thing("formula", formula.clone()))
            }
            _ => Err(Refusal::word(&format!("{name}.{method}"))),
        }
    }
}

/// `path/more`; `more` alone when it is one by itself.
pub(super) fn joined(path: &str, more: &str) -> String {
    match more.starts_with('/') {
        true => more.to_owned(),
        false => format!("{}/{more}", path.trim_end_matches('/')),
    }
}

/// A pattern that was read already.
pub(super) fn regex(pattern: &str) -> Answer<regex::Regex> {
    regex::Regex::new(pattern)
        .map_err(|_| Refusal::said("it has a pattern, which is not read here"))
}

/// What a pattern is replaced with (`\1`), as this program writes it.
pub(super) fn replacement(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut letters = text.chars().peekable();
    while let Some(letter) = letters.next() {
        match (letter, letters.peek()) {
            ('\\', Some(digit)) if digit.is_ascii_digit() => {
                out.push_str(&format!("${{{digit}}}"));
                letters.next();
            }
            ('$', _) => out.push_str("$$"),
            _ => out.push(letter),
        }
    }
    out
}

/// What `<<` adds to.
enum To<'e> {
    Name(&'e str),
    Other,
}

/// `None` for a text that nothing else has.
fn added_to(left: &Expr) -> Option<To<'_>> {
    match left {
        Expr::Text(_) | Expr::List(_) => None,
        Expr::Binary("<<", left, _) => added_to(left),
        Expr::Call(call) if call.on.is_none() && call.args.is_empty() && call.block.is_none() => {
            Some(To::Name(&call.name))
        }
        _ => Some(To::Other),
    }
}

/// Whether it is the first file, or the last, that a pattern finds: there may be none.
fn is_one_found(value: &Value) -> bool {
    let only = match value {
        Value::Files { only, .. } => *only,
        _ => None,
    };
    matches!(only, Some(Only::First | Only::Last))
}

/// `value` where it is to be true or not.
fn decided(words: &dyn Words, value: Value) -> Answer<Value> {
    match is_one_found(&value) {
        true => words.there(&value),
        false => Ok(value),
    }
}

fn opposite(value: Value) -> Value {
    match value {
        Value::There(files, there) => Value::There(files, !there),
        value => Value::Bool(!value.is_true()),
    }
}

/// `Dir["a-*"].first || "a"`: the first of `{a-*,a}`.
fn one_or(first: Value, other: Value) -> Answer<Value> {
    let own = |path: &str| !path.starts_with('/');
    let other = match other {
        Value::Text(path) if own(&path) => glob::escape(&path),
        Value::Files {
            pattern,
            only: Some(Only::First),
        } if own(&pattern) => pattern,
        _ => return Err(depends()),
    };
    match first {
        Value::Files {
            pattern,
            only: Some(Only::First),
        } if own(&pattern) => Ok(Value::Files {
            pattern: format!("{{{pattern},{other}}}"),
            only: Some(Only::First),
        }),
        _ => Err(depends()),
    }
}

/// What Homebrew makes of a version.
fn of_version(version: &str, method: &str, is_cask: bool) -> Option<Value> {
    let parts: Vec<String> = match is_cask {
        true => version
            .split(['.', ',', ':'])
            .take_while(|part| !part.is_empty())
            .map(str::to_owned)
            .collect(),
        false => version::parts(version),
    };
    let part = |at: usize| parts.get(at).map_or("", String::as_str);
    let numbers = |most: usize| parts[..most.min(parts.len())].join(".");
    let (before, after) = version.split_once(',').unwrap_or((version, ""));
    let made = match method {
        "major" => part(0).to_owned(),
        "minor" => part(1).to_owned(),
        "patch" => part(2).to_owned(),
        "major_minor" => numbers(2),
        "major_minor_patch" => numbers(3),
        "minor_patch" if is_cask => [part(1), part(2)].join(".").trim_matches('.').to_owned(),
        "before_comma" => before.to_owned(),
        "after_comma" => after.to_owned(),
        "no_dots" => version.replace('.', ""),
        "no_hyphens" => version.replace('-', ""),
        "no_underscores" => version.replace('_', ""),
        "no_dividers" => version.replace(['.', '-', '_'], ""),
        "dots_to_hyphens" => version.replace('.', "-"),
        "dots_to_underscores" => version.replace('.', "_"),
        "hyphens_to_dots" => version.replace('-', "."),
        "hyphens_to_underscores" => version.replace('-', "_"),
        "underscores_to_dots" => version.replace('_', "."),
        "underscores_to_hyphens" => version.replace('_', "-"),
        "csv" => {
            let parts = version
                .split(',')
                .map(|part| Value::Version(part.to_owned()));
            return Some(Value::List(parts.collect()));
        }
        "latest?" => return Some(Value::Bool(version == "latest")),
        "head?" => return Some(Value::Bool(false)),
        _ => return None,
    };
    Some(Value::Version(made))
}

/// What Ruby makes of a text.
fn of_text(
    text: &str,
    method: &str,
    given: &[Value],
    words: &dyn Fn(&Value) -> Answer<String>,
) -> Answer<Option<Value>> {
    let made = match (method, given) {
        ("downcase", []) => text.to_lowercase(),
        ("upcase", []) => text.to_uppercase(),
        ("capitalize", []) => {
            let mut letters = text.chars();
            let first = letters.next().map(|c| c.to_uppercase().to_string());
            first.unwrap_or_default() + &letters.as_str().to_lowercase()
        }
        ("strip", []) => text.trim().to_owned(),
        ("chomp", []) => text.trim_end_matches(['\n', '\r']).to_owned(),
        ("chomp" | "delete_suffix", [end]) => {
            text.strip_suffix(&*words(end)?).unwrap_or(text).to_owned()
        }
        ("delete_prefix", [start]) => text
            .strip_prefix(&*words(start)?)
            .unwrap_or(text)
            .to_owned(),
        ("sub", [from, to]) => text.replacen(&*words(from)?, &words(to)?, 1),
        ("gsub", [from, to]) => text.replace(&*words(from)?, &words(to)?),
        ("tr", [from, to]) => {
            let (from, to) = (words(from)?, words(to)?);
            let (mut one, mut other) = (from.chars(), to.chars());
            match (one.next(), one.next(), other.next(), other.next()) {
                (Some(from), None, Some(to), None) => text.replace(from, &to.to_string()),
                _ => return Err(Refusal::word("tr")),
            }
        }
        ("empty?", []) => return Ok(Some(Value::Bool(text.is_empty()))),
        ("start_with?", [start]) => {
            return Ok(Some(Value::Bool(text.starts_with(&*words(start)?))));
        }
        ("end_with?", [end]) => return Ok(Some(Value::Bool(text.ends_with(&*words(end)?)))),
        ("include?", [part]) => return Ok(Some(Value::Bool(text.contains(&*words(part)?)))),
        ("split", [between]) => {
            let between = words(between)?;
            let parts = text
                .split(&*between)
                .map(|part| Value::Text(part.to_owned()));
            return Ok(Some(Value::List(parts.collect())));
        }
        _ => return Ok(None),
    };
    Ok(Some(Value::Text(made)))
}
