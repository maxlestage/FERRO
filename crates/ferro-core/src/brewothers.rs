//! What a Brewfile lists that another program installs: extensions of VS Code, programs of
//! Cargo, Go, npm and uv, plugins of kubectl, applications of the App Store and of Flatpak.
//! FERRO asks this program what is there, and has it install the rest, as Homebrew does.

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use ferro_brew::brewfile::OtherEntry;
use serde_json::Value;

/// Those that can be written down and installed: WinGet is of Windows.
pub const KINDS: [&str; 8] = [
    "mas", "vscode", "go", "npm", "krew", "cargo", "uv", "flatpak",
];

/// The days a version of npm is left to be looked at before it is taken, as in Homebrew.
const AGE: &str = "--min-release-age=1";

/// One that is here, as its own program says.
#[derive(Clone, PartialEq, Eq, Debug, Default)]
pub struct Here {
    pub name: String,
    /// The number of an application of the App Store.
    pub id: Option<i64>,
    /// Where it was taken from, when it is not where they usually are.
    pub source: Option<String>,
    /// What was added to a tool of uv.
    pub with: Vec<String>,
}

/// What brings an entry here, or brings it up to date.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct OtherStep {
    pub line: usize,
    pub kind: String,
    pub name: String,
    pub program: PathBuf,
    /// What it is given, and what else when that failed.
    pub ways: Vec<Vec<String>>,
}

impl OtherStep {
    /// What is run, as it would be typed.
    pub fn typed(&self) -> String {
        let program = self.program.file_name().unwrap_or_default();
        let mut words = vec![program.to_string_lossy().into_owned()];
        words.extend(self.ways[0].iter().map(|word| {
            let plain = |c: char| c.is_ascii_alphanumeric() || "@/._-+=:".contains(c);
            match word.chars().all(plain) {
                true => word.clone(),
                false => format!("'{}'", word.replace('\'', "'\\''")),
            }
        }));
        words.join(" ")
    }

    /// Runs it, from the directory of the user: what is in the current one (the settings of a
    /// project) has no say in what is installed for all of them. `aside`: what it writes is not
    /// the answer of FERRO. Returns whether it went well.
    pub fn run(&self, aside: bool) -> bool {
        self.ways.iter().any(|way| {
            let mut command = of(&self.program);
            command.args(way);
            if aside {
                command.stdout(std::io::stderr());
            }
            if self.kind != "krew" {
                return command.status().is_ok_and(|status| status.success());
            }
            // For it, a plugin that is up to date is a failure.
            let run = command.stderr(Stdio::piped()).spawn();
            let done = run.and_then(std::process::Child::wait_with_output);
            done.is_ok_and(|done| {
                let said = String::from_utf8_lossy(&done.stderr);
                eprint!("{said}");
                done.status.success() || said.contains("newest version is already installed")
            })
        })
    }
}

/// Why nothing installs those of `kind`, when no program that does is here.
pub fn no_program(kind: &str) -> String {
    match kind {
        "vscode" => "none of `code`, `codium` and `cursor` is on the PATH".to_owned(),
        "flatpak" => "`flatpak` is not here, and comes with your system".to_owned(),
        _ if package(kind).is_some() => "what installs it is not here".to_owned(),
        kind => format!("FERRO does not know what installs a {kind}"),
    }
}

/// `program`, to be run where nothing changes what it does, with what is beside it first.
fn of(program: &Path) -> Command {
    let mut command = Command::new(program);
    command.current_dir(crate::brew::home());
    let beside = program.parent().map(Path::to_path_buf);
    let path = std::env::var_os("PATH").unwrap_or_default();
    let path = beside.into_iter().chain(std::env::split_paths(&path));
    if let Ok(path) = std::env::join_paths(path) {
        command.env("PATH", path);
    }
    command
}

/// The program that installs those of `kind`, in the directories `path`.
pub fn program(kind: &str, path: &[PathBuf]) -> Option<PathBuf> {
    let names: &[&str] = match kind {
        "vscode" => &["code", "codium", "cursor", "code-insiders"],
        "krew" => &["kubectl-krew"],
        "mas" => &["mas"],
        "go" => &["go"],
        "npm" => &["npm"],
        "cargo" => &["cargo"],
        "uv" => &["uv"],
        "flatpak" => &["flatpak"],
        _ => &[],
    };
    names.iter().find_map(|name| {
        let mut files = path.iter().map(|directory| directory.join(name));
        files.find(|file| file.is_absolute() && ferro_platform::is_executable(file))
    })
}

/// The package of Homebrew that has this program; `None`: none has.
pub fn package(kind: &str) -> Option<&'static str> {
    Some(match kind {
        "mas" => "mas",
        "go" => "go",
        "npm" => "node",
        "cargo" => "rust",
        "uv" => "uv",
        "krew" => "krew",
        _ => return None,
    })
}

/// What `program` answers; `Err`: why nothing.
fn answer(program: &Path, args: &[&str]) -> Result<String, String> {
    let mut command = of(program);
    let done = command.args(args).stdin(Stdio::null()).output();
    let done = done.map_err(|error| error.to_string())?;
    match done.status.success() {
        true => Ok(String::from_utf8_lossy(&done.stdout).into_owned()),
        false => {
            let said = String::from_utf8_lossy(&done.stderr);
            let first = said.lines().map(str::trim).find(|line| !line.is_empty());
            Err(first.unwrap_or("it failed").to_owned())
        }
    }
}

/// Those of `kind` that are here, in the order of their names.
pub fn installed(kind: &str, program: &Path) -> Result<Vec<Here>, String> {
    let ask = |args: &[&str]| answer(program, args);
    let mut all: Vec<Here> = match kind {
        "vscode" => extensions(&ask(&["--list-extensions"])?),
        "krew" => {
            let named = |line: &str| Here {
                name: line.trim().to_owned(),
                ..Here::default()
            };
            let list = match ask(&["list"]) {
                // It was never used.
                Err(why) if why.contains("not initialized") => String::new(),
                list => list?,
            };
            // For a person, it is a table, with a title.
            let names = list
                .lines()
                .filter(|line| !line.contains(char::is_whitespace));
            names.filter(|name| !name.is_empty()).map(named).collect()
        }
        "mas" => applications(&ask(&["list"])?),
        "cargo" => crates(&ask(&["install", "--list"])?),
        "uv" => tools(&ask(&[
            "tool",
            "list",
            "--show-with",
            "--show-extras",
            "--show-version-specifiers",
        ])?),
        "npm" => modules(Path::new(ask(&["root", "-g"])?.trim())),
        "go" => {
            let places = ask(&["env", "GOBIN", "GOPATH"])?;
            let mut places = places.lines();
            let bin = places.next().unwrap_or_default();
            let bin = match (bin, places.next().unwrap_or_default()) {
                // The first of them, as `go install` does.
                ("", path) => match std::env::split_paths(path).next() {
                    Some(path) => path.join("bin"),
                    None => return Ok(Vec::new()),
                },
                (bin, _) => PathBuf::from(bin),
            };
            match bin.is_dir() {
                true => programs(&ask(&["version", "-m", &bin.display().to_string()])?),
                false => Vec::new(),
            }
        }
        "flatpak" => flatpaks(
            &ask(&["list", "--app", "--columns=application,origin"])?,
            &ask(&["remote-list", "--columns=name,url"]).unwrap_or_default(),
        ),
        _ => Vec::new(),
    };
    all.sort_by_key(|here| (here.name.to_lowercase(), here.id));
    all.dedup();
    Ok(all)
}

fn extensions(list: &str) -> Vec<Here> {
    let plain = |c: char| c.is_ascii_alphanumeric() || "-._".contains(c);
    let names = list.lines().map(str::trim);
    // It says other things too: the machine it is connected to.
    let names = names.filter(|name| name.contains('.') && name.chars().all(plain));
    let named = |name: &str| Here {
        name: name.to_lowercase(),
        ..Here::default()
    };
    names.map(named).collect()
}

/// `497799835  Xcode  (27.1)`
fn applications(list: &str) -> Vec<Here> {
    let one = |line: &str| {
        let (id, rest) = line.trim().split_once(char::is_whitespace)?;
        let (name, _version) = rest.trim().rsplit_once(char::is_whitespace)?;
        let name = name.chars().filter(|c| !c.is_control());
        Some(Here {
            name: name.collect::<String>().trim().to_owned(),
            id: Some(id.parse().ok()?),
            ..Here::default()
        })
    };
    list.lines().filter_map(one).collect()
}

/// `ripgrep v15.1.0:`, `tool v1.0.0 (https://github.com/acme/tool?branch=main#1a2b3c4d):`, then
/// their commands, further on the right.
fn crates(list: &str) -> Vec<Here> {
    let one = |line: &str| {
        let line = line.strip_suffix(':')?;
        let (name, rest) = line.split_once(" v")?;
        if name.contains(char::is_whitespace) || name.is_empty() {
            return None;
        }
        let from = rest.split_once(" (").map(|(_, from)| from);
        let from = from.and_then(|from| from.strip_suffix(')'));
        Some(Here {
            name: name.to_owned(),
            source: from.and_then(repository),
            ..Here::default()
        })
    };
    list.lines().filter_map(one).collect()
}

/// The address of a repository, as an entry of Cargo writes it: without the commit. `None`: it
/// is of this machine only.
fn repository(source: &str) -> Option<String> {
    let source = source.trim();
    let source = source.split_once('#').map_or(source, |(source, _)| source);
    let schemes = ["https://", "http://", "ssh://", "git://"];
    let known = schemes.iter().any(|scheme| source.starts_with(scheme));
    known.then(|| source.to_owned())
}

/// `ruff v0.14.0 [required: >=0.14] [extras: a, b] [with: x, y>=2]`, then its commands.
fn tools(list: &str) -> Vec<Here> {
    let one = |line: &str| {
        let (name, rest) = line.split_once(" v")?;
        if !name.starts_with(|c: char| c.is_ascii_alphanumeric())
            || name.contains(char::is_whitespace)
        {
            return None;
        }
        let said = |what: &str| {
            let (_, rest) = rest.split_once(&format!("[{what}:"))?;
            Some(rest.split_once(']')?.0.trim())
        };
        let name = match said("extras").filter(|extras| !extras.is_empty()) {
            None => name.to_owned(),
            Some(extras) => format!("{name}[{}]", listed(extras).join(",")),
        };
        let from = said("required").filter(|from| {
            let from = from.strip_prefix("git+").unwrap_or(from);
            from.contains("://") && !from.starts_with("file:")
        });
        Some(Here {
            name,
            id: None,
            source: from.map(str::to_owned),
            with: said("with").map(additions).unwrap_or_default(),
        })
    };
    list.lines().filter_map(one).collect()
}

fn listed(words: &str) -> Vec<String> {
    let words = words.split(',').map(|word| word.trim().to_owned());
    let mut words: Vec<String> = words.filter(|word| !word.is_empty()).collect();
    words.sort();
    words.dedup();
    words
}

/// What was added to a tool: `x>=1, <2, y` is two of them.
fn additions(words: &str) -> Vec<String> {
    let mut all: Vec<String> = Vec::new();
    for word in words
        .split(", ")
        .map(str::trim)
        .filter(|word| !word.is_empty())
    {
        match all.last_mut() {
            Some(last) if word.starts_with(['<', '>', '=', '!', '~']) => {
                last.push_str(&format!(", {word}"));
            }
            // It lists `name address` or `namefile:///…`, and is given `name @ address`.
            _ => all.push(match word.split_once(' ') {
                Some((name, address)) if address.contains("://") && !address.starts_with('@') => {
                    format!("{name} @ {address}")
                }
                None if word.find("file://").is_some_and(|at| at > 0) => {
                    word.replacen("file://", " @ file://", 1)
                }
                _ => word.to_owned(),
            }),
        }
    }
    all.sort();
    all.dedup();
    all
}

/// The modules in a directory of npm, those with an owner (`@acme/tool`) too.
pub fn modules(root: &Path) -> Vec<Here> {
    let inside = |directory: &Path| {
        let entries = std::fs::read_dir(directory).into_iter().flatten().flatten();
        let names = entries.filter_map(|entry| entry.file_name().into_string().ok());
        names.collect::<Vec<String>>()
    };
    let mut names = Vec::new();
    for name in inside(root) {
        match name.starts_with('@') {
            true => {
                let of = inside(&root.join(&name)).into_iter();
                names.extend(of.map(|one| format!("{name}/{one}")));
            }
            false => names.push(name),
        }
    }
    // It comes with Node.js.
    names.retain(|name| name != "npm");
    names.retain(|name| root.join(name).join("package.json").is_file());
    let named = |name| Here {
        name,
        ..Here::default()
    };
    names.into_iter().map(named).collect()
}

/// What `go version -m` says of each program: `\tpath\tgolang.org/x/tools/gopls`.
fn programs(said: &str) -> Vec<Here> {
    let paths = said
        .lines()
        .filter_map(|line| line.strip_prefix("\tpath\t"));
    // Made from files, and not from a package.
    let paths = paths.filter(|path| *path != "command-line-arguments");
    let named = |path: &str| Here {
        name: path.trim().to_owned(),
        ..Here::default()
    };
    paths.map(named).collect()
}

/// `org.gimp.GIMP\tflathub`, and where each of these sources is.
fn flatpaks(list: &str, remotes: &str) -> Vec<Here> {
    let remotes: Vec<_> = remotes.lines().filter_map(|l| l.split_once('\t')).collect();
    let one = |line: &str| {
        let (name, origin) = line.trim().split_once('\t').unwrap_or((line.trim(), ""));
        let is_usual = ["", "flathub"].contains(&origin);
        let address = remotes.iter().find(|(name, _)| *name == origin);
        Here {
            name: name.to_owned(),
            source: (!is_usual).then(|| match address {
                Some((_, address)) => format!("{origin} {}", address.trim()),
                None => origin.to_owned(),
            }),
            ..Here::default()
        }
    };
    let all = list.lines().filter(|line| line.contains('.'));
    all.map(one).collect()
}

/// The line of a Brewfile for one that is here.
pub fn line(kind: &str, here: &Here, quoted: impl Fn(&str) -> String) -> String {
    let mut line = format!("{kind} {}", quoted(&here.name));
    if let Some(id) = here.id {
        line.push_str(&format!(", id: {id}"));
    }
    if !here.with.is_empty() {
        let with: Vec<String> = here.with.iter().map(|one| quoted(one)).collect();
        line.push_str(&format!(", with: [{}]", with.join(", ")));
    }
    match &here.source {
        None => {}
        Some(source) if kind == "flatpak" => match source.split_once(' ') {
            // Made for this application alone, by what installed it.
            Some((name, address)) if name.ends_with("-origin") => {
                line.push_str(&format!(", remote: {}", quoted(address)));
            }
            Some((name, address)) => line.push_str(&format!(
                ", remote: {}, url: {}",
                quoted(name),
                quoted(address)
            )),
            None => line.push_str(&format!(", remote: {}", quoted(source))),
        },
        Some(source) => line.push_str(&format!(", source: {}", quoted(source))),
    }
    line
}

fn text<'a>(entry: &'a OtherEntry, key: &str) -> Option<&'a str> {
    entry.options.get(key).and_then(Value::as_str)
}

fn with(entry: &OtherEntry) -> Vec<String> {
    let with = entry.options.get("with").and_then(Value::as_array);
    let with = with.into_iter().flatten().filter_map(Value::as_str);
    with.map(|one| one.trim().to_owned()).collect()
}

/// As Python compares the names: `Foo_Bar[b,a]` is `foo-bar`, with `a` and `b`.
fn normal(name: &str) -> (String, Vec<String>) {
    let (name, extras) = name.split_once('[').unwrap_or((name, ""));
    let parts = name.trim().split(['-', '_', '.']);
    let parts: Vec<&str> = parts.filter(|part| !part.is_empty()).collect();
    let extras = listed(extras.trim_end_matches(']'));
    (parts.join("-").to_lowercase(), extras)
}

/// Whether what `entry` asks for is among those that are `here`.
pub fn is_there(entry: &OtherEntry, here: &[Here]) -> bool {
    let name = entry.name.as_str();
    here.iter().any(|here| match &*entry.kind {
        "mas" => here.id == entry.options.get("id").and_then(Value::as_i64),
        "vscode" => here.name.eq_ignore_ascii_case(name),
        // `tool@v2` is a version of it.
        "go" => here.name == name.split('@').next().unwrap_or(name),
        "npm" => {
            let version = name.get(1..).and_then(|rest| rest.find('@'));
            here.name == version.map_or(name, |at| &name[..=at])
        }
        // Of the usual index, it says the name alone.
        "krew" => here.name == name.strip_prefix("default/").unwrap_or(name),
        "cargo" => here.name == name && text(entry, "source").and_then(repository) == here.source,
        "uv" => {
            let source = text(entry, "source").map(str::trim);
            normal(&here.name) == normal(name)
                && source == here.source.as_deref()
                && (with(entry).iter()).all(|one| here.with.contains(one))
        }
        _ => here.name == name,
    })
}

/// What brings `entry` here, given to its program; `there`: it is, and is brought up to date.
/// `Err`: what FERRO leaves to the user in it.
pub fn ways(entry: &OtherEntry, there: bool) -> Result<Vec<Vec<String>>, String> {
    let name = entry.name.trim();
    let strange = |word: &str| {
        word.is_empty()
            || word.starts_with('-')
            || word.contains(|c: char| c.is_control() || c.is_whitespace())
    };
    // The name of an application is only for the person.
    if entry.kind != "mas" && strange(name) {
        return Err("this is not a name".to_owned());
    }
    let known: &[&str] = match &*entry.kind {
        "mas" => &["id"],
        "cargo" => &["source"],
        "uv" => &["with", "source"],
        "flatpak" => &["remote", "url"],
        _ => &[],
    };
    if let Some(key) = entry
        .options
        .keys()
        .find(|key| !known.contains(&key.as_str()))
    {
        return Err(format!("FERRO does not know its option `{key}`"));
    }
    let words = |words: &[&str]| {
        words
            .iter()
            .map(|&word| word.to_owned())
            .collect::<Vec<_>>()
    };
    let source = text(entry, "source").map(str::trim);
    if source.is_some_and(strange) {
        return Err("this is not a source".to_owned());
    }
    Ok(vec![match &*entry.kind {
        "mas" => {
            let id = entry.options.get("id").and_then(Value::as_i64);
            let id = id
                .filter(|id| *id > 0)
                .ok_or("it has no number")?
                .to_string();
            match there {
                true => words(&["upgrade", &id]),
                // One that was never on this account is got first.
                false => return Ok(vec![words(&["install", &id]), words(&["get", &id])]),
            }
        }
        "vscode" => match there {
            true => words(&["--install-extension", name, "--force"]),
            false => words(&["--install-extension", name]),
        },
        "go" if name.contains('@') => words(&["install", name]),
        "go" => words(&["install", &format!("{name}@latest")]),
        "npm" => words(&["install", AGE, "--ignore-scripts", "-g", name]),
        "krew" => match there {
            true => words(&["upgrade", name.rsplit('/').next().unwrap_or(name)]),
            false => words(&["install", name]),
        },
        "cargo" => {
            let mut all = words(&["install", "--locked"]);
            if let Some(source) = source {
                let address = repository(source).ok_or(
                    "its source is not the address of a \
                                                        repository",
                )?;
                let (url, which) = address.split_once('?').unwrap_or((&address, ""));
                all.extend(words(&["--git", url]));
                if !which.is_empty() {
                    let (key, value) = which.split_once('=').unwrap_or((which, ""));
                    if !["branch", "tag", "rev"].contains(&key) || value.is_empty() {
                        return Err(format!(
                            "its source has `{which}`: neither a branch, a \
                                            tag nor a revision"
                        ));
                    }
                    all.push(format!("--{key}={value}"));
                }
            }
            all.push(name.to_owned());
            all
        }
        "uv" if there => words(&["tool", "upgrade", &normal(name).0]),
        "uv" => {
            let bare = source.map(|source| source.strip_prefix("git+").unwrap_or(source));
            if bare.is_some_and(|source| !source.contains("://") || source.starts_with("file:")) {
                return Err("its source is not an address".to_owned());
            }
            let mut all = words(&["tool", "install", source.unwrap_or(name)]);
            for one in with(entry) {
                all.push(format!("--with={one}"));
            }
            all
        }
        "flatpak" if there => words(&["update", "-y", "--noninteractive", name]),
        "flatpak" => {
            let remote = text(entry, "remote").unwrap_or("flathub");
            if strange(remote) || text(entry, "url").is_some_and(strange) {
                return Err("this is not a source".to_owned());
            }
            if remote.contains("://") {
                // It says who signs it; of a bare address, nothing does.
                if !remote.starts_with("https://") || !remote.ends_with(".flatpakref") {
                    return Err("its source does not say who signs it".to_owned());
                }
                return Ok(vec![words(&["install", "-y", "--system", remote])]);
            }
            words(&["install", "-y", "--system", remote, name])
        }
        kind => return Err(format!("FERRO does not know what installs a {kind}")),
    }])
}

/// The names of the sources that Flatpak has here.
pub fn sources(program: &Path) -> Vec<String> {
    let said = answer(program, &["remote-list", "--columns=name"]).unwrap_or_default();
    said.lines().map(|line| line.trim().to_owned()).collect()
}

/// The source that an application of Flatpak needs to be added first, if any: its name and its
/// address. `here`: those that are.
pub fn remote(entry: &OtherEntry, here: &[String]) -> Result<Option<Vec<String>>, String> {
    let name = text(entry, "remote").unwrap_or("flathub");
    let Some(url) = text(entry, "url").filter(|_| !here.iter().any(|one| one == name)) else {
        return Ok(None);
    };
    if !url.starts_with("https://") || !url.ends_with(".flatpakrepo") {
        return Err(format!(
            "its source, {name}, is not here, and {url} does not say who signs it: add it with \
             `flatpak remote-add`"
        ));
    }
    let words = ["remote-add", "--if-not-exists", "--system", name, url];
    Ok(Some(words.map(str::to_owned).to_vec()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(line: &str) -> OtherEntry {
        let file = ferro_brew::brewfile::parse(line, line.starts_with("flatpak"), true).unwrap();
        file.others[0].clone()
    }

    /// What is listed is written down as the entry that is there.
    #[test]
    fn what_programs_list_is_read_and_written_as_entries() {
        let written = |kind: &str, here: &[Here]| {
            let lines = here
                .iter()
                .map(|one| line(kind, one, ferro_brew::brewfile::quoted));
            let lines: Vec<String> = lines.collect();
            for line in &lines {
                assert!(is_there(&entry(line), here), "{line}");
            }
            lines
        };
        let list = "ripgrep v15.1.0:\n    rg\n\
                    tool v1.0.0 (https://github.com/acme/tool?branch=main#1a2b3c4d):\n    tool\n\
                    mine v0.1.0 (/home/me/mine):\n    mine\n";
        let lines = [
            "cargo \"ripgrep\"",
            "cargo \"tool\", source: \"https://github.com/acme/tool?branch=main\"",
            "cargo \"mine\"",
        ];
        assert_eq!(written("cargo", &crates(list)), lines);
        assert!(!is_there(&entry("cargo \"tool\""), &crates(list)));

        let list = "497799835  Xcode               (27.1)\n\
                    1295203466  Windows App, really (11.2.5)\nWarning: nothing\n";
        let lines = [
            "mas \"Xcode\", id: 497799835",
            "mas \"Windows App, really\", id: 1295203466",
        ];
        assert_eq!(written("mas", &applications(list)), lines);

        let list = "ruff v0.14.0 [required: >=0.14]\n- ruff\n\
                    Black v25.1.0 [extras: jupyter, d] [with: b>=1, <2, a]\n- black\n\
                    mine v1 [required: git+https://github.com/acme/mine]\n- mine\n\
                    here v1 [required: file:///home/me/here]\n- here\n";
        let lines = [
            "uv \"ruff\"",
            "uv \"Black[d,jupyter]\", with: [\"a\", \"b>=1, <2\"]",
            "uv \"mine\", source: \"git+https://github.com/acme/mine\"",
            "uv \"here\"",
        ];
        let here = tools(list);
        assert_eq!(written("uv", &here), lines);
        assert!(is_there(
            &entry("uv \"black[jupyter,d]\", with: [\"a\"]"),
            &here
        ));
        assert!(!is_there(&entry("uv \"black\""), &here));
        assert!(!is_there(&entry("uv \"ruff\", with: [\"x\"]"), &here));

        let list =
            "Extensions installed on WSL: Ubuntu:\nrust-lang.Rust-Analyzer\nms-python.python\n";
        let lines = [
            "vscode \"rust-lang.rust-analyzer\"",
            "vscode \"ms-python.python\"",
        ];
        assert_eq!(written("vscode", &extensions(list)), lines);

        let list = "/home/me/go/bin/gopls: go1.26\n\tpath\tgolang.org/x/tools/gopls\n\tmod\tx\tv1\n\
                    /home/me/go/bin/mine: go1.26\n\tpath\tcommand-line-arguments\n";
        let here = programs(list);
        assert_eq!(written("go", &here), ["go \"golang.org/x/tools/gopls\""]);
        assert!(is_there(
            &entry("go \"golang.org/x/tools/gopls@v0.20.0\""),
            &here
        ));

        let list = "org.gimp.GIMP\tflathub\norg.acme.App\tacme\n";
        let here = flatpaks(
            list,
            "flathub\thttps://dl.flathub.org/repo/\nacme\thttps://acme.org/repo/\n",
        );
        let lines = [
            "flatpak \"org.gimp.GIMP\"",
            "flatpak \"org.acme.App\", remote: \"acme\", url: \"https://acme.org/repo/\"",
        ];
        assert_eq!(written("flatpak", &here), lines);

        let npm = |name: &str| Here {
            name: name.to_owned(),
            ..Here::default()
        };
        let here = [npm("@acme/tool"), npm("eslint")];
        for (name, there) in [
            ("@acme/tool", true),
            ("@acme/tool@2", true),
            ("eslint@9", true),
            ("@acme", false),
            ("tool", false),
        ] {
            assert_eq!(
                is_there(&entry(&format!("npm \"{name}\"")), &here),
                there,
                "{name}"
            );
        }
    }

    #[test]
    fn what_installs_an_entry_is_what_its_program_reads() {
        for (line, there, typed) in [
            ("mas \"Two words\", id: 12", false, "install 12 | get 12"),
            ("mas \"Two words\", id: 12", true, "upgrade 12"),
            ("vscode \"a.b\"", false, "--install-extension a.b"),
            ("vscode \"a.b\"", true, "--install-extension a.b --force"),
            (
                "go \"example.com/x\"",
                false,
                "install example.com/x@latest",
            ),
            ("go \"example.com/x@v2\"", true, "install example.com/x@v2"),
            (
                "npm \"@a/b\"",
                false,
                "install --min-release-age=1 --ignore-scripts -g @a/b",
            ),
            ("krew \"mine/ctx\"", false, "install mine/ctx"),
            ("krew \"mine/ctx\"", true, "upgrade ctx"),
            ("cargo \"x\"", true, "install --locked x"),
            (
                "cargo \"x\", source: \"https://a.b/x?tag=v1\"",
                false,
                "install --locked --git https://a.b/x --tag=v1 x",
            ),
            (
                "uv \"x[y]\", with: [\"z>=1\"]",
                false,
                "tool install x[y] --with=z>=1",
            ),
            ("uv \"X_y[y]\"", true, "tool upgrade x-y"),
            (
                "uv \"x\", source: \"git+https://a.b/x\"",
                false,
                "tool install git+https://a.b/x",
            ),
            (
                "flatpak \"a.b.C\"",
                false,
                "install -y --system flathub a.b.C",
            ),
            (
                "flatpak \"a.b.C\", remote: \"https://a.b/c.flatpakref\"",
                false,
                "install -y --system https://a.b/c.flatpakref",
            ),
        ] {
            let ways = ways(&entry(line), there).unwrap();
            let ways: Vec<String> = ways.iter().map(|way| way.join(" ")).collect();
            assert_eq!(ways.join(" | "), typed, "{line}");
        }
        // No entry says more to the program than its name.
        for line in [
            "npm \"--registry=https://evil.example\"",
            "npm \"a b\"",
            "go \"\"",
            "vscode \"a.b\", force: true",
            "cargo \"x\", source: \"../x\"",
            "cargo \"x\", source: \"https://a.b/x?config=1\"",
            "cargo \"x\", source: \"--config=x\"",
            "uv \"x\", source: \"file:///x\"",
            "uv \"x\", source: \"git+file:///x\"",
            "flatpak \"a.b.C\", remote: \"https://a.b/repo\"",
            "flatpak \"a.b.C\", remote: \"--user\"",
            "mas \"x\", id: 0",
        ] {
            ways(&entry(line), false).unwrap_err();
        }
        let entry = entry("flatpak \"a.b.C\", remote: \"x\", url: \"https://a.b/repo\"");
        remote(&entry, &["y".to_owned()]).unwrap_err();
        assert_eq!(remote(&entry, &["x".to_owned()]), Ok(None));
    }
}
