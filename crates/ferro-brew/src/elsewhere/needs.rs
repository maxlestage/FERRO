//! The conditions a formula writes itself, as a class of its file:
//!
//! ```ruby
//! class NewMacOSRequirement < Requirement
//!   fatal true
//!   satisfy(build_env: false) { OS.mac? && MacOS.full_version >= "26.4" }
//!   def message = "It requires macOS 26.4 or newer."
//! end
//! ```
//!
//! What it asks for is followed as the rest of the file; a word that is not here is refused. The
//! class can be in another file of the tap, which the formula names with `require_relative`.

use std::path::Path;

use super::eval::{Answer, Called, Run, Value, Words};
use super::syntax::{Code, Span};
use super::{Refusal, System};
use crate::tapversion::{self, tokens::What};

/// What such a condition says of this system.
#[derive(Debug, Default)]
pub(super) struct Need {
    satisfied: Option<Satisfied>,
    fatal: bool,
}

/// When it is; what is computed is only known once the whole class is read.
#[derive(Clone, Copy, Debug)]
enum Satisfied {
    Said(bool),
    When(Span),
}

/// Something that is not as a formula needs it.
pub(super) struct Lack {
    pub message: String,
    /// Homebrew installs nothing without it.
    pub fatal: bool,
}

/// What is between `class Name < Requirement` and its `end`.
fn class(name: &str, code: &Code<'_>) -> Option<Span> {
    let mut found = None;
    for statement in code.statements(code.all()) {
        let at = statement.from;
        let is = matches!(code.what(at), What::Word("class"))
            && matches!(code.what(at + 1), What::Word(class) if class == name)
            && code.source(at + 2) == "<"
            && matches!(code.what(at + 3), What::Word("Requirement"));
        // Twice, it would be both at once.
        if is && found.is_some() {
            return None;
        }
        if is {
            found = Some(Span {
                from: at + 4,
                to: statement.to - 1,
            });
        }
    }
    found
}

/// The files of the tap that this one, which is at `path`, says it needs.
fn others(path: &str, code: &Code<'_>) -> Vec<String> {
    let mut others = Vec::new();
    for statement in code.statements(code.all()) {
        let at = statement.from;
        if let (What::Word("require_relative"), What::Text(other)) =
            (code.what(at), code.what(at + 1))
            && let Some(other) = beside(path, other)
        {
            others.push(other);
        }
    }
    others
}

/// Where `other` is, as a file at `path` names it; never outside of the tap.
fn beside(path: &str, other: &str) -> Option<String> {
    let mut parts: Vec<&str> = path.split('/').collect();
    parts.pop();
    for part in other.split('/') {
        match part {
            "." => {}
            ".." => {
                parts.pop()?;
            }
            part if crate::valid_name(part) => parts.push(part),
            _ => return None,
        }
    }
    let file = parts.join("/");
    Some(match file.ends_with(".rb") {
        true => file,
        false => file + ".rb",
    })
}

/// What is lacking here of the condition `name` of this file, or of those it needs.
pub(super) fn lack(name: &str, code: &Code<'_>, system: &System<'_>) -> Answer<Option<Lack>> {
    let Some((path, tap)) = system.tap else {
        return Ok(None);
    };
    if let Some(inside) = class(name, code) {
        return lacking(name, code, inside, system);
    }
    for other in others(path, code) {
        let text = tap(&other).filter(|text| text.len() <= tapversion::LARGEST);
        let text = text.ok_or_else(|| {
            Refusal::said(&format!(
                "it needs {other} of its tap, which cannot be read"
            ))
        })?;
        let within = |why: Refusal| Refusal::said(&format!("{other} of its tap: {}", why.why));
        let code = Code::new(&text).map_err(within)?;
        if let Some(inside) = class(name, &code) {
            return lacking(name, &code, inside, system).map_err(within);
        }
    }
    Err(Refusal::word("depends_on"))
}

fn lacking(name: &str, code: &Code<'_>, inside: Span, system: &System<'_>) -> Answer<Option<Lack>> {
    let (mut need, mut run) = (Need::default(), Run::new(code, system));
    run.block(code, &mut need, inside)?;
    let satisfied = match need.satisfied {
        Some(Satisfied::Said(is)) => is,
        Some(Satisfied::When(inside)) => match run.block(code, &mut need, inside)? {
            Value::Bool(is) => is,
            _ => return Err(Refusal::word("satisfy")),
        },
        // It never says when it is.
        None => return Err(Refusal::word("depends_on")),
    };
    match satisfied {
        true => Ok(None),
        false => {
            let said = run.method_of("message");
            let said = said.map(|inside| run.block(code, &mut need, inside));
            let message = match said.transpose()? {
                Some(value) => value.text()?.trim().to_owned(),
                None => format!("it needs {name}"),
            };
            Ok(Some(Lack {
                message,
                fatal: need.fatal,
            }))
        }
    }
}

/// What this machine has at `path`.
fn is_there(asked: &str, path: &str) -> Option<Value> {
    let path = Path::new(path);
    if !path.is_absolute() {
        return None;
    }
    Some(Value::Bool(match asked {
        "exist?" | "exists?" => path.exists(),
        "file?" => path.is_file(),
        "directory?" => path.is_dir(),
        "symlink?" => path.is_symlink(),
        _ => return None,
    }))
}

impl Words for Need {
    fn word(&mut self, _: &mut Run<'_>, call: &Called<'_>) -> Answer<Option<Value>> {
        match (call.name, call.args.as_slice()) {
            ("fatal", [Value::Bool(fatal)]) => self.fatal = *fatal,
            // Of use to what is compiled, or said by the message.
            ("env" | "cask" | "download", _) => {}
            ("self", []) => return Ok(Some(Value::Thing("need", String::new()))),
            ("satisfy", args) => {
                let (given, options) = Value::options(args);
                // How it is asked for changes nothing to what it is.
                let known = |(name, _): &(Value, Value)| *name == Value::Symbol("build_env".into());
                if !options.iter().all(known) {
                    return Ok(None);
                }
                self.satisfied = Some(match (given, call.block) {
                    ([Value::Bool(is)], None) => Satisfied::Said(*is),
                    ([], Some(block)) => Satisfied::When(block.inside),
                    _ => return Ok(None),
                });
            }
            _ => return Ok(None),
        }
        Ok(Some(Value::Nil))
    }

    fn method(
        &mut self,
        run: &mut Run<'_>,
        on: &Value,
        call: &Called<'_>,
    ) -> Answer<Option<Value>> {
        match (on, call.name, call.args.as_slice()) {
            (Value::Thing("need", _), "class", []) => Ok(Some(on.clone())),
            (Value::Thing("need", _), name, args) => {
                run.does(self, &format!("self.{name}"), args.to_vec())
            }
            (Value::Constant(files), asked, [Value::Text(path) | Value::Path(path)])
                if matches!(files.as_str(), "File" | "Dir" | "FileTest") =>
            {
                Ok(is_there(asked, path))
            }
            (Value::Path(path), asked, []) => Ok(is_there(asked, path)),
            _ => Ok(None),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::beside;

    #[test]
    fn another_file_is_never_outside_of_the_tap() {
        let at = |other: &str| beside("Formula/a/app.rb", other);
        assert_eq!(at("../../require/fuse").unwrap(), "require/fuse.rb");
        assert_eq!(at("./fuse.rb").unwrap(), "Formula/a/fuse.rb");
        for other in ["../../../fuse", "/etc/fuse", "", "a//b", "..", "../.."] {
            assert!(
                at(other).is_none_or(|at| at == "Formula.rb" || at == ".rb"),
                "{other}"
            );
        }
    }
}
