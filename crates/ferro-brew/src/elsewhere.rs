//! What a formula or a cask of another tap (`hashicorp/tap/vault`) installs, read in its file
//! without running it. These files are programs in Ruby, but nearly all of them only say where
//! an archive is for each system, what its SHA-256 is, and which of its files go where: that is
//! read here, for one system. What is out of this frame is refused with the reason and the
//! line: nothing is guessed, and nothing is left out in silence.
//!
//! A formula comes to a [`BrewFormula`], with what is to be downloaded and done
//! ([`Package`]); a cask to the same [`CaskEntry`] as those of Homebrew's own catalog, so that
//! all that is checked of these is checked of it.

mod cask;
mod eval;
mod formula;
pub mod keg;
mod needs;
mod place;
mod steps;
mod syntax;

use serde_json::{Map, Value as Json};

use crate::tapversion::{self, Sort};
use crate::{BrewFormula, CaskEntry, Prefix, Tag, valid_name};
use eval::{Answer, Called, Value};
pub(crate) use place::prepared;
pub use place::{refusal, step};
use syntax::Code;

/// Where what is downloaded is unpacked, in the paths of a formula. No path has it.
const BUILD: &str = "/\u{1}build";

/// Why a file cannot be followed. It shows one word of the file at most.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Refusal {
    /// 0: nowhere in particular.
    line: u32,
    why: String,
}

impl std::fmt::Display for Refusal {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self.line {
            0 => f.write_str(&self.why),
            line => write!(f, "{} (line {line} of its file)", self.why),
        }
    }
}

impl std::error::Error for Refusal {}

impl Refusal {
    fn form(line: u32) -> Refusal {
        Refusal {
            line,
            why: "its file is not written in the usual form".to_owned(),
        }
    }

    fn said(why: &str) -> Refusal {
        Refusal {
            line: 0,
            why: why.to_owned(),
        }
    }

    /// A word that is not known here.
    fn word(word: &str) -> Refusal {
        let word = ferro_security::printable(word, 60);
        Refusal::said(&format!("its file runs `{word}`, which only Ruby can do"))
    }

    /// The same, at this line when it had none.
    fn at(mut self, line: u32) -> Refusal {
        if self.line == 0 {
            self.line = line;
        }
        self
    }

    fn nowhere(mut self) -> Refusal {
        self.line = 0;
        self
    }
}

impl From<tapversion::Unknown> for Refusal {
    fn from(why: tapversion::Unknown) -> Refusal {
        Refusal::said(&why.to_string())
    }
}

/// The text of a file of the same tap, from where it is in it: `require/macfuse.rb`.
pub type Beside<'a> = &'a dyn Fn(&str) -> Option<String>;

/// The system a file is read for.
#[derive(Clone)]
pub struct System<'a> {
    pub tag: &'a Tag,
    pub prefix: &'a Prefix,
    /// The processor has these instructions (Intel): some programs are published twice.
    pub avx2: bool,
    /// What `sw_vers` says (`26.4.1`), on macOS.
    pub macos: Option<&'a str>,
    /// Where the file is in its tap, and what gives the others. `None` for a package that is
    /// installed: what it asks of the machine was looked at then.
    pub tap: Option<(&'a str, Beside<'a>)>,
}

impl std::fmt::Debug for System<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let mut told = f.debug_struct("System");
        told.field("tag", self.tag).field("prefix", self.prefix);
        told.field("macos", &self.macos).finish_non_exhaustive()
    }
}

impl System<'_> {
    fn is_arm(&self) -> bool {
        self.tag.as_str().starts_with("arm64_")
    }

    fn root(&self) -> String {
        self.prefix.root().to_string_lossy().into_owned()
    }

    fn cellar(&self) -> String {
        self.prefix.cellar().to_string_lossy().into_owned()
    }

    /// `on_arch_conditional arm: "a", intel: "b"`, and the one for systems.
    fn conditional(&self, call: &Called<'_>) -> Answer<Option<Value>> {
        let linux = self.tag.is_linux();
        let here = match call.name {
            "on_arch_conditional" if self.is_arm() => "arm",
            "on_arch_conditional" => "intel",
            "on_system_conditional" if linux => "linux",
            "on_system_conditional" => "macos",
            _ => return Ok(None),
        };
        let ([], options) = Value::options(&call.args) else {
            return Err(Refusal::word(call.name));
        };
        let found = options
            .iter()
            .find(|(key, _)| *key == Value::Symbol(here.to_owned()));
        Ok(Some(found.map_or(Value::Nil, |(_, value)| value.clone())))
    }

    /// Whether the block `on_…` is for this system; `None` when it is not such a word.
    fn is_for(&self, call: &Called<'_>) -> Answer<Option<bool>> {
        let Some(name) = call.name.strip_prefix("on_") else {
            return Ok(None);
        };
        if name.ends_with("_conditional") {
            return Ok(None);
        }
        let odd = || Refusal::word(call.name);
        let bound = |here: u32, named: u32, args: &[Value]| match args {
            [] => Ok(here == named),
            [Value::Symbol(bound)] if bound == "or_newer" => Ok(here >= named),
            [Value::Symbol(bound)] if bound == "or_older" => Ok(here <= named),
            _ => Err(odd()),
        };
        Ok(Some(match (name, call.args.as_slice()) {
            ("macos", []) => !self.tag.is_linux(),
            ("linux", []) => self.tag.is_linux(),
            ("arm", []) => self.is_arm(),
            ("intel", []) => !self.is_arm(),
            ("system", given) => {
                let (names, options) = Value::options(given);
                let linux = names.contains(&Value::Symbol("linux".to_owned()));
                match (options, self.tag.macos()) {
                    (_, None) => linux,
                    ([(_, Value::Symbol(version))], Some(here)) => {
                        let (version, args) = match version.rsplit_once("_or_") {
                            Some((version, more)) => {
                                (version, vec![Value::Symbol(format!("or_{more}"))])
                            }
                            None => (version.as_str(), Vec::new()),
                        };
                        let named = crate::tag::macos_major(version).ok_or_else(odd)?;
                        bound(here, named, &args)?
                    }
                    ([], Some(_)) => names.contains(&Value::Symbol("macos".to_owned())),
                    _ => return Err(odd()),
                }
            }
            (name, args) => {
                // Before those that Homebrew still publishes for: older than any here.
                const OLDER: [&str; 6] = [
                    "catalina",
                    "mojave",
                    "high_sierra",
                    "sierra",
                    "el_capitan",
                    "yosemite",
                ];
                let named = match OLDER.contains(&name) {
                    true => 10,
                    false => crate::tag::macos_major(name).ok_or_else(odd)?,
                };
                match self.tag.macos() {
                    Some(here) => bound(here, named, args)?,
                    None => false,
                }
            }
        }))
    }
}

/// The file of a package or of an application in a tap.
#[derive(Clone, PartialEq, Eq, Debug, Default, serde::Serialize, serde::Deserialize)]
pub struct TapFile {
    /// `acme/tools`.
    pub tap: String,
    /// The repository it was read in: `acme/homebrew-tools`.
    pub repository: String,
    /// Where it is in it: `Formula/app.rb`.
    pub path: String,
    /// The same in the copy of the tap that Homebrew has, or would have.
    pub place: String,
    pub text: String,
}

/// What a package of another tap is made from.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Theirs {
    pub file: TapFile,
    pub source: Source,
    /// See [`Package::notes`].
    pub notes: Vec<String>,
}

/// The compiled package that a tap publishes, or what its formula takes apart.
#[derive(Clone, PartialEq, Eq, Debug)]
pub enum Source {
    /// A package made by Homebrew, at an address of the tap: it is put in place as those of
    /// homebrew/core.
    Bottle { url: String },
    /// What the authors of the program publish.
    Archive {
        url: String,
        sha256: String,
        /// Its name once it is downloaded.
        file: String,
        /// It is not unpacked, whatever it is.
        whole: bool,
        actions: Vec<keg::Action>,
    },
}

impl Source {
    pub fn url(&self) -> &str {
        match self {
            Source::Bottle { url } | Source::Archive { url, .. } => url,
        }
    }
}

/// A formula of another tap, for one system.
#[derive(Clone, PartialEq, Debug)]
pub struct Package {
    pub formula: BrewFormula,
    pub source: Source,
    /// What is not done as its formula says, to tell the user.
    pub notes: Vec<String>,
}

/// What a file of a tap is.
#[derive(Clone, PartialEq, Debug)]
pub enum Item {
    Package(Box<Package>),
    Application(Box<CaskEntry>),
}

/// Reads the file `text` of the formula, or of the cask, `name`, for `system`.
pub fn read(name: &str, text: &str, system: &System<'_>) -> Answer<Item> {
    if text.len() > tapversion::LARGEST {
        return Err(tapversion::Unknown::Large.into());
    }
    if !valid_name(name) {
        return Err(Refusal::said("its name cannot be a package's"));
    }
    let code = Code::new(text)?;
    match sort(&code)? {
        Sort::Formula => formula::read(name, &code, system).map(|p| Item::Package(Box::new(p))),
        Sort::Cask => cask::read(name, &code, system).map(|c| Item::Application(Box::new(c))),
    }
}

/// Which of the two a file is, from its first statement that says it.
fn sort(code: &Code<'_>) -> Answer<Sort> {
    use crate::tapversion::tokens::What;
    for statement in code.statements(code.all()) {
        match code.what(statement.from) {
            What::Word("class") => return Ok(Sort::Formula),
            What::Word("cask") => return Ok(Sort::Cask),
            _ => {}
        }
    }
    Err(tapversion::Unknown::Neither.into())
}

/// A value as the catalog writes it: `:symbol`, `\:text`.
fn published(value: &Value) -> Answer<Json> {
    Ok(match value {
        Value::Nil => Json::Null,
        Value::Bool(value) => (*value).into(),
        Value::Number(number) => (*number).into(),
        Value::Symbol(name) => format!(":{name}").into(),
        Value::Text(text) | Value::Version(text) | Value::Path(text) => {
            if text.contains(BUILD) {
                return Err(Refusal::said("it keeps the path where it is unpacked"));
            }
            match text.starts_with([':', '\\']) {
                true => format!("\\{text}").into(),
                false => text.clone().into(),
            }
        }
        Value::Macos(version) => version.to_string().into(),
        Value::List(items) => Json::Array(items.iter().map(published).collect::<Answer<_>>()?),
        Value::Map(items) => {
            let mut map = Map::new();
            for (key, value) in items {
                let key = published(key)?;
                let key = key.as_str().ok_or_else(|| Refusal::word("=>"))?.to_owned();
                map.insert(key, published(value)?);
            }
            Json::Object(map)
        }
        Value::Files { .. } | Value::There(..) => return Err(Refusal::word("Dir")),
        Value::Pattern(_) => return Err(Refusal::said("it has a pattern, which is not read here")),
        Value::Constant(name) => return Err(Refusal::word(name)),
        Value::Thing(..) => return Err(Refusal::said("what it names is not known here")),
    })
}

/// The only argument of a word, which is a text.
fn one_text(call: &Called<'_>) -> Answer<String> {
    match call.args.as_slice() {
        [value @ (Value::Text(_) | Value::Version(_) | Value::Path(_))] => value.text(),
        _ => Err(Refusal::word(call.name)),
    }
}

/// `deprecate! date: "2026-01-01", because: :discontinued`.
fn retired(call: &Called<'_>) -> Answer<Json> {
    match call.args.as_slice() {
        [options @ Value::Map(_)] => published(options),
        _ => Err(Refusal::word(call.name)),
    }
}

/// An address that can be asked: `https`, on one line, or a server of this machine itself.
fn address(url: &str) -> Answer<String> {
    let starts = ["https://", "http://127.0.0.1:"];
    let fine = starts.iter().any(|start| url.starts_with(start))
        && !url.chars().any(|c| c.is_control() || c == ' ');
    match fine {
        true => Ok(url.to_owned()),
        false => Err(Refusal::said("its address is not one in `https`")),
    }
}

fn digest(text: &str) -> Answer<String> {
    match text.len() == 64 && text.bytes().all(|b| b.is_ascii_hexdigit()) {
        true => Ok(text.to_ascii_lowercase()),
        false => Err(Refusal::said("its SHA-256 is not one")),
    }
}

#[cfg(test)]
mod tests;
