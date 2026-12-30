//! What a cask puts on the machine, read from what Homebrew publishes (`{"app":
//! ["X.app"]}`) or from its receipt, and put in its place.

use std::fs;
use std::io::ErrorKind;
use std::os::unix::fs::{MetadataExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::time::Duration;

use serde_json::Value;

use super::foresight::{Foreseen, Leaving, is_closed, with, written};
use super::run::{Answer, Call, find, quoted, system_path};
use super::{Context, Order, Work, approval, container, record, steps, uninstall};
use crate::fs::{
    failed, is_executable, is_link, is_real_dir, normalize, present, resolved, takes_files,
    writable,
};
use crate::{BrewError, glob};

/// A kind of file with a place of its own.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) struct Kind {
    pub stanza: &'static str,
    /// For the user.
    pub name: &'static str,
    /// The entry of `config.json` that says where they go.
    place: Option<&'static str>,
}

const fn kind(stanza: &'static str, name: &'static str, place: &'static str) -> Kind {
    Kind {
        stanza,
        name,
        place: Some(place),
    }
}

/// Those that are moved to their place.
const MOVED: [Kind; 18] = [
    kind("app", "application", "appdir"),
    kind("suite", "suite of applications", "appdir"),
    kind("app_image", "AppImage", "appimagedir"),
    kind("font", "font", "fontdir"),
    kind("qlplugin", "Quick Look plugin", "qlplugindir"),
    kind("mdimporter", "Spotlight plugin", "mdimporterdir"),
    kind("prefpane", "preference pane", "prefpanedir"),
    kind("screen_saver", "screen saver", "screen_saverdir"),
    kind("service", "service", "servicedir"),
    kind("dictionary", "dictionary", "dictionarydir"),
    kind("colorpicker", "color picker", "colorpickerdir"),
    kind("input_method", "input method", "input_methoddir"),
    kind("internet_plugin", "Internet plugin", "internet_plugindir"),
    kind(
        "audio_unit_plugin",
        "Audio Unit plugin",
        "audio_unit_plugindir",
    ),
    kind("vst_plugin", "VST plugin", "vst_plugindir"),
    kind("vst3_plugin", "VST3 plugin", "vst3_plugindir"),
    kind("keyboard_layout", "keyboard layout", "keyboard_layoutdir"),
    Kind {
        stanza: "artifact",
        name: "file",
        place: None,
    },
];

/// Those a link leads to, with the directory of the prefix the link is in.
const LINKED: [Kind; 6] = [
    kind("binary", "command", "bin"),
    kind("manpage", "manual page", "share/man"),
    kind(
        "bash_completion",
        "completion for Bash",
        "etc/bash_completion.d",
    ),
    kind(
        "zsh_completion",
        "completion for Zsh",
        "share/zsh/site-functions",
    ),
    kind(
        "fish_completion",
        "completion for fish",
        "share/fish/vendor_completions.d",
    ),
    kind(
        "pwsh_completion",
        "completion for PowerShell",
        "share/pwsh/completions",
    ),
];

const WRAPPER: Kind = kind("command_wrapper", "command", "bin");

/// Whether an artifact is to be installed: the user may do without the commands.
pub(super) fn is_wanted(context: &Context<'_>, artifact: &Artifact<'_>) -> bool {
    !(context.no_commands
        && matches!(artifact, Artifact::Linked { kind, .. }
            if matches!(kind.stanza, "binary" | "command_wrapper")))
}

/// When the steps of a cask are done.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum Phase {
    Preflight,
    Postflight,
    UninstallPreflight,
    UninstallPostflight,
}

/// A program a cask has run, to install or remove something.
#[derive(Clone, PartialEq, Eq, Debug)]
pub(super) struct Script {
    pub executable: String,
    pub args: Vec<String>,
    pub input: String,
    pub sudo: bool,
    pub must_succeed: bool,
}

/// Completions a program writes itself.
#[derive(Clone, PartialEq, Eq, Debug)]
pub(super) struct Generated {
    command: Vec<String>,
    base_name: String,
    format: Option<String>,
    shells: Vec<String>,
}

#[derive(Clone, PartialEq, Debug)]
pub(super) enum Artifact<'a> {
    /// At `target`; at `source`, in the Caskroom, a link to it.
    Moved {
        kind: Kind,
        source: PathBuf,
        target: PathBuf,
    },
    Linked {
        kind: Kind,
        source: PathBuf,
        target: PathBuf,
        /// Of a command written by the cask, which is then at `source`.
        content: Option<(String, u32)>,
    },
    Written {
        path: PathBuf,
        content: String,
    },
    Completions(Generated),
    Pkg {
        path: PathBuf,
        untrusted: bool,
        choices: Option<&'a Value>,
    },
    Installer(Script),
    /// One the user has to open.
    Manual(PathBuf),
    Steps {
        phase: Phase,
        steps: Vec<&'a Value>,
    },
    Uninstall(&'a Value),
    Zap(&'a Value),
    Nothing,
}

/// Where the files of a cask are and are read from.
#[derive(Clone, Copy, Debug)]
pub(super) struct Site<'a> {
    pub token: &'a str,
    pub version: &'a str,
    pub only_path: Option<&'a str>,
}

/// What went wrong, for the user.
pub(super) type Attempt<T = ()> = Result<T, String>;

/// A value of the catalog that is a text or a list of them.
pub(super) fn texts(value: &Value) -> Vec<&str> {
    match value {
        Value::String(text) => vec![text],
        Value::Array(items) => items.iter().flat_map(texts).collect(),
        _ => Vec::new(),
    }
}

fn odd(artifact: &Value) -> String {
    format!("this version of FERRO does not understand `{artifact}`")
}

/// The name without what follows its last dot.
fn stem(name: &str) -> &str {
    match name.rsplit_once('.') {
        Some((stem, _)) if !stem.is_empty() => stem,
        _ => name,
    }
}

/// The section of a manual page: `x.1`, `x.1.gz`.
fn section(name: &str) -> Option<&str> {
    let name = name.strip_suffix(".gz").unwrap_or(name);
    let (_, section) = name.rsplit_once('.')?;
    let known = matches!(section.as_bytes(), [b'1'..=b'8' | b'n' | b'l']);
    known.then_some(section)
}

/// The name of a completion where the shell looks for it.
pub(super) fn completion(stanza: &str, name: &str) -> String {
    match stanza {
        "bash_completion" => stem(name).to_owned(),
        "zsh_completion" if !name.starts_with('_') => format!("_{}", stem(name)),
        "fish_completion" if !name.ends_with(".fish") => format!("{}.fish", stem(name)),
        "pwsh_completion" if !(name.starts_with('_') && name.ends_with(".ps1")) => {
            format!("_{}.ps1", stem(name))
        }
        _ => name.to_owned(),
    }
}

/// Whether a path of the catalog stays where it says.
fn straight(path: &str) -> bool {
    !path.is_empty() && !path.contains('\0') && path.split('/').all(|part| part != "..")
}

impl<'a> Artifact<'a> {
    /// Reads one, with its paths. An unknown one is an error: what is installed would
    /// not be all there is.
    pub(super) fn read(
        context: &Context<'_>,
        site: Site<'_>,
        artifact: &'a Value,
    ) -> Attempt<Artifact<'a>> {
        let map = artifact.as_object().ok_or_else(|| odd(artifact))?;
        let mut stanzas = map.iter().filter(|(key, _)| *key != "target");
        let (stanza, value) = stanzas.next().ok_or_else(|| odd(artifact))?;
        if stanzas.next().is_some() {
            return Err(odd(artifact));
        }
        let staged = context.staged(site.token, site.version);
        let steps = |phase| {
            let groups = value.as_array().into_iter().flatten();
            let steps = groups.flat_map(|g| g.get("steps").and_then(Value::as_array).into_iter());
            Ok(Artifact::Steps {
                phase,
                steps: steps.flatten().collect(),
            })
        };
        let items = value.as_array().map_or(&[][..], Vec::as_slice);
        let options = items.iter().find(|item| item.is_object());
        let option = |key: &str| options.and_then(|o| o.get(key)?.as_str());
        let first = items.first().and_then(Value::as_str);
        match stanza.as_str() {
            "uninstall" => return Ok(Artifact::Uninstall(value)),
            "zap" => return Ok(Artifact::Zap(value)),
            "stage_only" => return Ok(Artifact::Nothing),
            "preflight_steps" => return steps(Phase::Preflight),
            "postflight_steps" => return steps(Phase::Postflight),
            "uninstall_preflight_steps" => return steps(Phase::UninstallPreflight),
            "uninstall_postflight_steps" => return steps(Phase::UninstallPostflight),
            "preflight" | "postflight" | "uninstall_preflight" | "uninstall_postflight" => {
                return Err("it has code only Homebrew can run".to_owned());
            }
            "installer" => {
                let value = options.ok_or_else(|| odd(artifact))?;
                if let Some(manual) = value.get("manual").and_then(Value::as_str) {
                    let manual = context.replaced(manual);
                    return match straight(&manual) {
                        true => Ok(Artifact::Manual(staged.join(manual))),
                        false => Err(odd(artifact)),
                    };
                }
                let script = value.get("script").and_then(|script| match script {
                    // `script: "x", args: […]`
                    Value::String(_) if value.get("args").is_some() => {
                        let mut script = Script::read(context, value)?;
                        script.executable = context.replaced(value.get("script")?.as_str()?);
                        Some(script)
                    }
                    script => Script::read(context, script),
                });
                return script.map(Artifact::Installer).ok_or_else(|| odd(artifact));
            }
            _ => {}
        }
        let first = context.replaced(first.ok_or_else(|| odd(artifact))?);
        let target = option("target")
            .filter(|t| !t.is_empty())
            .map(|t| context.replaced(t));
        if !straight(&first) || target.as_deref().is_some_and(|t| !straight(t)) {
            return Err(format!("the path in `{artifact}` is not one it may use"));
        }
        let base = match site.only_path {
            Some(only) => staged.join(only),
            None => staged.clone(),
        };
        let source = normalize(&base.join(&first));
        let name = |path: &str| -> String {
            let path = path.trim_end_matches('/');
            path.rsplit('/').next().unwrap_or(path).to_owned()
        };
        // `home` and absolute targets win over the directory of the kind.
        let at = |directory: &Path, name: &str| {
            normalize(&directory.join(record::expand(name, context.home)))
        };
        if let Some(kind) = MOVED.iter().find(|kind| kind.stanza == stanza) {
            let target = target.unwrap_or_else(|| name(&first));
            let directory = match kind.place {
                Some(place) => context.places.get(place).ok_or_else(|| {
                    format!("it has a {}, which this system has no place for", kind.name)
                })?,
                None => PathBuf::new(),
            };
            let target = at(&directory, &target);
            // All that it has, moved as a whole, can only be taken away: see [`check`].
            let inside = source.starts_with(&staged);
            if !target.is_absolute() || !(inside || source.starts_with(context.appdir())) {
                return Err(odd(artifact));
            }
            if context.protected(&target) {
                return Err(format!("it would replace {}", target.display()));
            }
            return Ok(Artifact::Moved {
                kind: *kind,
                source,
                target,
            });
        }
        if let Some(kind) = LINKED.iter().find(|kind| kind.stanza == stanza) {
            let mut directory = context.prefix.root().join(kind.place.unwrap_or_default());
            let target = match kind.stanza {
                "binary" => target.unwrap_or_else(|| name(&first)),
                "manpage" => {
                    let page = name(&first);
                    let section = section(&page)
                        .ok_or_else(|| format!("`{page}` does not say its section"))?;
                    directory.push(format!("man{section}"));
                    page
                }
                stanza => completion(stanza, &name(&target.unwrap_or(first))),
            };
            return Ok(Artifact::Linked {
                kind: *kind,
                source,
                target: at(&directory, &target),
                content: None,
            });
        }
        match stanza.as_str() {
            "command_wrapper" => {
                let command = name(&first);
                if command != first {
                    return Err(odd(artifact));
                }
                let content = wrapper(context, options).ok_or_else(|| odd(artifact))?;
                let bin = context.prefix.root().join("bin");
                Ok(Artifact::Linked {
                    kind: WRAPPER,
                    source: staged.join(".homebrew-command-wrappers").join(&command),
                    target: at(&bin, &target.unwrap_or(command)),
                    content: Some(content),
                })
            }
            "generated_script" => match option("content") {
                Some(content) if source.starts_with(&staged) => Ok(Artifact::Written {
                    path: source,
                    content: context.replaced(content),
                }),
                _ => Err(odd(artifact)),
            },
            "generate_completions_from_executable" => {
                let command: Vec<String> = items
                    .iter()
                    .filter_map(Value::as_str)
                    .map(|word| context.replaced(word))
                    .collect();
                let shells = options.and_then(|o| o.get("shells")).map(texts);
                let format = option("shell_parameter_format").map(str::to_owned);
                if option("base_name").is_some_and(|name| name.contains('/')) {
                    return Err(odd(artifact));
                }
                Ok(Artifact::Completions(Generated {
                    base_name: option("base_name").map_or_else(|| name(&first), str::to_owned),
                    shells: match shells {
                        Some(shells) => shells.into_iter().map(str::to_owned).collect(),
                        None => ["bash", "zsh", "fish"].map(str::to_owned).to_vec(),
                    },
                    command,
                    format,
                }))
            }
            "pkg" => Ok(Artifact::Pkg {
                path: source,
                untrusted: options.and_then(|o| o.get("allow_untrusted")) == Some(&true.into()),
                choices: options.and_then(|o| o.get("choices")),
            }),
            unknown => Err(format!(
                "it has a `{unknown}`, which this version of FERRO does not know"
            )),
        }
    }
}

impl Script {
    /// `{"executable": "x", "args": ["y"], "sudo": true}`, or its name alone.
    pub(super) fn read(context: &Context<'_>, value: &Value) -> Option<Script> {
        let flag = |key: &str, default| value.get(key).map_or(default, |v| *v == Value::Bool(true));
        let list = |key: &str| -> Vec<String> {
            let words = value.get(key).map(texts).unwrap_or_default();
            words
                .into_iter()
                .map(|word| context.replaced(word))
                .collect()
        };
        let executable = value
            .as_str()
            .or_else(|| value.get("executable")?.as_str())
            .or_else(|| value.get("script")?.as_str())?;
        Some(Script {
            executable: context.replaced(executable),
            args: list("args"),
            input: list("input").concat(),
            sudo: flag("sudo", false),
            must_succeed: flag("must_succeed", true),
        })
    }

    /// Where it is: in what the cask has, or on the machine.
    pub(super) fn path(&self, context: &Context<'_>, staged: &Path) -> Option<PathBuf> {
        let path = record::expand(&self.executable, context.home);
        let own = staged.join(&path);
        if own.exists() {
            return Some(own);
        }
        let name = self.executable.as_str();
        (!name.contains('/')).then(|| find(name, system_path()))?
    }

    pub(super) fn call(&self, context: &Context<'_>, path: &Path) -> Call {
        Call {
            env: vec![("PATH".to_owned(), context.path())],
            ..Call::new(path)
                .args(&self.args)
                .input(self.input.as_str())
                .root(self.sudo)
        }
    }
}

/// The text of a command that starts another, and its mode.
fn wrapper(context: &Context<'_>, options: Option<&Value>) -> Option<(String, u32)> {
    let options = options?;
    if let Some(content) = options.get("content").and_then(Value::as_str) {
        return Some((context.replaced(content), 0o755));
    }
    let executable = context.replaced(options.get("executable")?.as_str()?);
    let mut text = "#!/bin/bash\n".to_owned();
    for (name, value) in options
        .get("env")
        .and_then(Value::as_object)
        .into_iter()
        .flatten()
    {
        let value = match value {
            Value::String(value) => context.replaced(value),
            value => value.to_string(),
        };
        text.push_str(&format!("{name}=\"{value}\" "));
    }
    let args = options.get("args").map(texts).unwrap_or_default();
    let args: Vec<String> = args
        .iter()
        .map(|arg| quoted(&context.replaced(arg)))
        .collect();
    text.push_str(&format!(
        "exec \"{executable}\" {} \"$@\"\n",
        args.join(" ")
    ));
    Some((text, 0o555))
}

/// What is where something is to go.
enum Found {
    Nothing,
    /// Already as it should be.
    Same,
    /// Of this cask, but another one.
    Ours,
    /// Of a formula, which keeps it: as Homebrew does, the cask is installed without.
    Formula(String),
    /// Nobody said it could be replaced.
    Other(Option<String>),
}

fn found(context: &Context<'_>, token: &str, source: &Path, target: &Path) -> Found {
    if !present(target) {
        return Found::Nothing;
    }
    let owner = context.owner(target);
    if is_link(target) {
        let leads = resolved(target);
        if leads == source {
            return Found::Same;
        }
        match owner {
            Some((name, true)) if name == token => return Found::Ours,
            Some((name, false)) if leads.exists() => return Found::Formula(name),
            // What it led to is gone, and nobody installed here has it.
            None | Some((_, false)) if !leads.exists() => return Found::Ours,
            Some((name, true)) if !leads.exists() && !context.room(&name).exists() => {
                return Found::Ours;
            }
            _ => {}
        }
    }
    Found::Other(context.owner(target).map(|(name, _)| name))
}

/// Whether two names are those of the same thing: `Foo.app` and `foo.app`, on most Macs.
fn same_place(a: &Path, b: &Path) -> bool {
    use std::os::unix::fs::MetadataExt;
    let lower = |path: &Path| path.to_string_lossy().to_lowercase();
    lower(a) == lower(b)
        && match (a.symlink_metadata(), b.symlink_metadata()) {
            (Ok(a), Ok(b)) => (a.dev(), a.ino()) == (b.dev(), b.ino()),
            _ => false,
        }
}

fn occupied(token: &str, target: &Path, owner: Option<String>) -> BrewError {
    BrewError::Occupied {
        name: token.to_owned(),
        path: target.display().to_string(),
        owner,
    }
}

/// Whether what is at `target`, which `token` did not put there, can be put aside for it.
fn replaceable(context: &Context<'_>, token: &str, target: &Path) -> Result<(), BrewError> {
    if let Some((owner, _)) = context.owner(target) {
        return Err(occupied(token, target, Some(owner)));
    }
    let closed = !writable(target.parent().unwrap_or(target)) || is_held(target);
    match closed || context.is_for_everyone(target) || context.protected(target) {
        false => Ok(()),
        true => Err(BrewError::Unavailable {
            name: token.to_owned(),
            reason: format!(
                "{} is there already, and only an administrator can change it: remove it first",
                target.display()
            ),
        }),
    }
}

/// Whether the place of each thing is free, before anything is downloaded; the same is
/// looked at again when it is installed. `replaced`: what an older version put there,
/// which will leave.
pub(super) fn check(
    context: &Context<'_>,
    order: &Order<'_>,
    artifact: &Artifact<'_>,
    replaced: &[PathBuf],
) -> Result<(), BrewError> {
    let token = order.token;
    let unavailable = |reason: String| BrewError::Unavailable {
        name: token.to_owned(),
        reason,
    };
    match artifact {
        Artifact::Moved {
            source,
            target,
            kind,
        } => {
            if *source == context.staged(token, order.version) {
                return Err(unavailable("it would be moved as a whole".to_owned()));
            }
            // The same place, to a disk that does not tell capitals apart.
            let is_here = |old: &PathBuf| old == target || same_place(old, target);
            if !replaced.iter().any(is_here) && present(target) && !order.adopt {
                if order.replace {
                    replaceable(context, token, target)?;
                    return Ok(());
                }
                let owner = match found(context, token, source, target) {
                    Found::Other(owner) => owner,
                    Found::Formula(name) => Some(name),
                    _ => None,
                };
                return Err(occupied(token, target, owner));
            }
            let everyone = context.is_for_everyone(target);
            if everyone && context.administrator {
                return Ok(());
            }
            if everyone {
                return Err(unavailable(format!(
                    "its {} goes in {}, which only an administrator can change, and it was not \
                     allowed",
                    kind.name,
                    target.parent().unwrap_or(target).display()
                )));
            }
            if !writable(target.parent().unwrap_or(target)) {
                return Err(unavailable(format!(
                    "its {} goes in {}, which only an administrator can change",
                    kind.name,
                    target.parent().unwrap_or(target).display()
                )));
            }
            Ok(())
        }
        Artifact::Linked { source, target, .. } if !replaced.contains(target) => {
            match found(context, token, source, target) {
                Found::Other(owner) => Err(occupied(token, target, owner)),
                _ => Ok(()),
            }
        }
        Artifact::Pkg { path, .. } if !context.administrator => Err(BrewError::NeedsRoot {
            reason: format!("{token} has a package of macOS, which only an administrator installs"),
            commands: vec![pkg(context, path, false, None).typed()],
        }),
        Artifact::Installer(script) if !context.vendor_programs => Err(unavailable(format!(
            "it is installed by a program of its own (`{}`), which was not allowed to run",
            script.executable
        ))),
        Artifact::Installer(script) if script.sudo && !context.administrator => {
            Err(unavailable(format!(
                "its installer (`{}`) must run as the administrator",
                script.executable
            )))
        }
        _ => Ok(()),
    }
}

/// Whether what is there is what the cask that has `source` moved there.
pub(super) fn is_theirs(context: &Context<'_>, source: &Path, target: &Path) -> bool {
    // Older versions of Homebrew linked an AppImage instead of moving it. Its cask may have
    // another name since.
    (is_link(target) && context.current(&resolved(target)) == *source)
        || (is_link(source) && resolved(source) == *target)
}

/// Whether what is there is a directory that this user cannot move, wherever it is: what goes
/// to another directory is changed itself.
pub(super) fn is_held(path: &Path) -> bool {
    is_real_dir(path) && !ferro_platform::may_write(path)
}

/// What installs a package of macOS, with what is chosen of it in the file `choices`.
fn pkg(context: &Context<'_>, path: &Path, untrusted: bool, choices: Option<&Path>) -> Call {
    let names = ["LOGNAME", "USER", "USERNAME"];
    let call = Call::new("/usr/sbin/installer");
    let mut call = call.args(["-pkg".as_ref(), path, "-target".as_ref(), "/".as_ref()]);
    if untrusted {
        call = call.args(["-allowUntrusted"]);
    }
    if let Some(file) = choices {
        call = call.args(["-applyChoiceChangesXML".as_ref(), file]);
    }
    Call {
        env: names
            .map(|name| (name.to_owned(), context.user.to_owned()))
            .to_vec(),
        ..call.root(true)
    }
}

/// What is chosen of a package, when it says something.
fn chosen(choices: Option<&Value>) -> Option<&Value> {
    choices.filter(|choices| choices.as_array().is_none_or(|all| !all.is_empty()))
}

/// Makes a directory where only the administrator can.
fn making(directory: &Path) -> Call {
    Call::new("/bin/mkdir")
        .args(["-p".as_ref(), "--".as_ref(), directory])
        .root(true)
}

/// Whether a link is where only the administrator puts one: `/usr/local/bin`, not the prefix.
fn is_out_of_reach(context: &Context<'_>, link: &Path) -> bool {
    !link.starts_with(context.prefix.root()) && !writable(link.parent().unwrap_or(link))
}

/// Whether the link at `target` is the one of the cask, or of another version of it.
fn is_our_link(context: &Context<'_>, token: &str, source: &Path, target: &Path) -> bool {
    is_link(target)
        && (resolved(target) == *source
            || matches!(context.owner(target), Some((name, true)) if name == token))
}

/// What putting one thing in place runs, in `seen`. `before`: what the version that leaves
/// runs, of which a link that stays the same takes its part away.
pub(super) fn foresee(
    context: &Context<'_>,
    (token, staged): (&str, &Path),
    artifact: &Artifact<'_>,
    adopt: bool,
    (leaving, before): (&Leaving, &mut Foreseen),
    seen: &mut Foreseen,
) {
    match artifact {
        Artifact::Pkg {
            path,
            untrusted,
            choices,
        } => {
            (seen.package, seen.needed) = (true, true);
            let choices = chosen(*choices);
            let file = choices.map(|_| Path::new("choices.xml"));
            let line = context.line(&pkg(context, path, *untrusted, file));
            seen.now.push(match choices {
                Some(choices) => with(&line, &format!("choices.xml: {}", written(choices))),
                None => line,
            });
        }
        Artifact::Installer(script) => {
            (seen.installer, seen.needed) = (true, true);
            let path = script.path(context, staged);
            let path = path
                .unwrap_or_else(|| staged.join(record::expand(&script.executable, context.home)));
            seen.now.push(context.line(&script.call(context, &path)));
        }
        Artifact::Manual(path) => {
            (seen.installer, seen.needed) = (true, true);
            seen.now.push(Call::new("open").args([path]).shown());
        }
        Artifact::Moved { source, target, .. } => {
            // There already: it is taken over as it is, or it is in the way.
            let stays = present(target) && !leaving.places.contains(target);
            if leaving.kept.contains(target) || !context.is_for_everyone(target) || (stays && adopt)
            {
                return;
            }
            (seen.everyone, seen.needed) = (true, true);
            let parent = target.parent().unwrap_or(target);
            seen.now
                .extend((!parent.is_dir()).then(|| making(parent).typed()));
            seen.now.push(super::moving(source, target).typed());
        }
        Artifact::Linked { source, target, .. } if is_out_of_reach(context, target) => {
            let removal = steps::unlinking(target).typed();
            let leaves = before.later.contains(&removal);
            match found(context, token, source, target) {
                Found::Same => return before.later.retain(|command| *command != removal),
                _ if leaves => {}
                Found::Ours => seen.later.push(removal),
                Found::Nothing => {}
                Found::Formula(_) | Found::Other(_) => return,
            }
            seen.links = true;
            let parent = target.parent().unwrap_or(target);
            seen.later
                .extend((!parent.is_dir()).then(|| making(parent).typed()));
            seen.later.push(steps::linking(source, target).typed());
        }
        _ => {}
    }
}

/// What taking one thing away runs. `keep`: directories that are filled again.
pub(super) fn foresee_removal(
    context: &Context<'_>,
    token: &str,
    artifact: &Artifact<'_>,
    keep: &[PathBuf],
    seen: &mut Foreseen,
) {
    match artifact {
        Artifact::Moved { source, target, .. } => {
            if present(target)
                && is_theirs(context, source, target)
                && !context.protected(target)
                && !keep.contains(target)
            {
                foresee_taking(context, target, seen);
            }
        }
        Artifact::Linked { source, target, .. }
            if is_out_of_reach(context, target) && is_our_link(context, token, source, target) =>
        {
            seen.later.push(steps::unlinking(target).typed());
        }
        _ => {}
    }
}

/// What [`Work::take_away`] runs.
pub(super) fn foresee_taking(context: &Context<'_>, path: &Path, seen: &mut Foreseen) {
    if context.is_for_everyone(path) {
        let aside = super::moving(path, &context.prefix.staging()).typed();
        seen.now
            .push(with(&aside, "aside, and removed once all is done"));
        seen.needed = true;
    } else if is_closed(path) {
        seen.needed = true;
        seen.now.push(giving(context, path).typed());
    }
}

/// Gives something to the user, for it to be moved.
fn giving(context: &Context<'_>, path: &Path) -> Call {
    let user = Path::new(context.user);
    Call::new("/usr/sbin/chown")
        .args(["-R".as_ref(), "--".as_ref(), user, path])
        .root(true)
}

impl Work<'_> {
    /// Puts one thing in place. The bundles whose directory an older version left, to
    /// be filled again, are in `kept`.
    pub(super) fn install(
        &mut self,
        artifact: &Artifact<'_>,
        order: &Order<'_>,
        kept: &[PathBuf],
    ) -> Result<(), BrewError> {
        match artifact {
            _ if !self.upgrade => {}
            Artifact::Pkg { .. } | Artifact::Installer(_) => self.settle()?,
            Artifact::Moved { target, .. } | Artifact::Linked { target, .. }
                if self.in_the_way(target) =>
            {
                self.make_room(target)?;
            }
            _ => {}
        }
        match artifact {
            Artifact::Moved {
                kind,
                source,
                target,
            } => {
                if !present(source) {
                    return Err(self.refused(format!(
                        "the {} `{}` is not in what was downloaded",
                        kind.name,
                        source
                            .strip_prefix(&self.staged)
                            .unwrap_or(source)
                            .display()
                    )));
                }
                if kind.stanza == "app" {
                    open_to_all(source, !target.starts_with(self.context.home))
                        .map_err(failed("change the permissions of", source))?;
                }
                if kind.stanza == "app_image" {
                    executable(source)?;
                }
                let refilled = kept.contains(target) && is_real_dir(target);
                if present(target) && !refilled && order.replace && !order.adopt {
                    self.set_aside(target)?;
                }
                if refilled {
                    self.refill(source, target)?;
                } else if present(target) && (order.adopt || !order.replace) {
                    self.adopt(source, target, order.adopt, order.auto_updates)?;
                } else if self.context.is_for_everyone(target) {
                    self.make_parent_as_root(target)?;
                    self.move_as_root(source, target)?;
                } else {
                    self.make_parent(target)?;
                    let moved = self.journal.rename(source, target);
                    moved.map_err(|e| self.context.denied(target, "move", e))?;
                }
                let allowed = self.allowed.iter().find(|(path, _)| path == target);
                let known = allowed.map(|(_, requirement)| requirement.as_deref());
                let problem = match known {
                    None => None,
                    Some(None) => Some("the older version has no signature to compare it with"),
                    Some(Some(requirement)) => {
                        let same = approval::inherit(self.context, target, requirement);
                        (!same).then_some("its signature is not that of the older version")
                    }
                };
                if let Some(problem) = problem {
                    self.notes.push(format!(
                        "macOS asks again before it opens {}: {problem}",
                        target.display()
                    ));
                }
                self.link(target, source)?;
                self.placed.push((kind.stanza, target.clone()));
                Ok(())
            }
            Artifact::Linked {
                kind,
                source,
                target,
                content,
            } => {
                if let Some((content, mode)) = content {
                    self.write(source, content, *mode)?;
                }
                if !source.exists() {
                    return Err(self.refused(format!(
                        "the {} `{}` is not in what was downloaded",
                        kind.name,
                        source
                            .strip_prefix(&self.staged)
                            .unwrap_or(source)
                            .display()
                    )));
                }
                if kind.stanza == "binary" && source.is_file() && !is_executable(source) {
                    executable(source)?;
                }
                self.link_command(kind, source, target)
            }
            Artifact::Written { path, content } => self.write(path, content, 0o755),
            Artifact::Completions(generated) => {
                self.generate(generated);
                Ok(())
            }
            Artifact::Pkg {
                path,
                untrusted,
                choices,
            } => {
                if !path.exists() {
                    return Err(self.refused(format!(
                        "the package `{}` is not in what was downloaded",
                        path.strip_prefix(&self.staged).unwrap_or(path).display()
                    )));
                }
                let mut file = None;
                if let Some(choices) = chosen(*choices) {
                    let path = file.insert(self.aside.join("choices.xml"));
                    fs::write(&*path, plist(choices)).map_err(failed("write", path))?;
                }
                let call = pkg(self.context, path, *untrusted, file.as_deref());
                self.context.must(&call).map(drop)
            }
            Artifact::Installer(script) => {
                let path = script.path(self.context, &self.staged).ok_or_else(|| {
                    self.refused(format!(
                        "its installer `{}` is not there",
                        script.executable
                    ))
                })?;
                if path.starts_with(&self.staged) {
                    // The one of the system was told, before this was downloaded.
                    let name = script.executable.as_str();
                    if !name.contains('/') && find(name, system_path()).is_some() {
                        return Err(self.refused(format!(
                            "its installer `{name}` is the name of a program of this system too"
                        )));
                    }
                    executable(&path)?;
                }
                self.context
                    .must(&script.call(self.context, &path))
                    .map(drop)
            }
            Artifact::Manual(path) => {
                self.notes.push(format!(
                    "{} only has an installer to open yourself:\n  {}",
                    self.token,
                    Call::new("open").args([path]).shown()
                ));
                Ok(())
            }
            Artifact::Steps { .. }
            | Artifact::Uninstall(_)
            | Artifact::Zap(_)
            | Artifact::Nothing => Ok(()),
        }
    }

    pub(super) fn refused(&self, reason: String) -> BrewError {
        BrewError::Unavailable {
            name: self.token.to_owned(),
            reason,
        }
    }

    fn make_parent(&mut self, target: &Path) -> Result<(), BrewError> {
        let parent = target.parent().unwrap_or(target);
        self.journal
            .create_dir_all(parent)
            .map_err(failed("create", parent))
    }

    /// The same, where only the administrator can.
    fn make_parent_as_root(&mut self, target: &Path) -> Result<(), BrewError> {
        let parent = target.parent().unwrap_or(target);
        let missing: Vec<&Path> = parent.ancestors().take_while(|dir| !dir.is_dir()).collect();
        if missing.is_empty() {
            return Ok(());
        }
        let back = Call::new("/bin/rmdir").args(["--"]).args(missing);
        self.rooted(making(parent), back)
    }

    fn write(&mut self, path: &Path, content: &str, mode: u32) -> Result<(), BrewError> {
        self.make_parent(path)?;
        self.journal
            .write(path, content.as_bytes())
            .and_then(|()| fs::set_permissions(path, fs::Permissions::from_mode(mode)))
            .map_err(failed("write", path))
    }

    fn link(&mut self, source: &Path, target: &Path) -> Result<(), BrewError> {
        self.journal
            .symlink(source, target)
            .map_err(failed("link", target))
    }

    /// Puts the content of a bundle in the directory an older version had: macOS
    /// forgets what the user allowed an application whose directory goes away.
    fn refill(&mut self, source: &Path, target: &Path) -> Result<(), BrewError> {
        let mut children: Vec<PathBuf> = fs::read_dir(source)
            .and_then(|entries| entries.map(|e| e.map(|e| e.path())).collect())
            .map_err(failed("read", source))?;
        children.sort();
        for child in children {
            let to = target.join(child.file_name().unwrap_or_default());
            let moved = self.journal.rename(&child, &to);
            moved.map_err(|e| self.context.denied(target, "change", e))?;
        }
        if !self.context.linux {
            container::copy_quarantine(self.context, source, target);
        }
        self.journal
            .remove(source)
            .map_err(failed("remove", source))
    }

    /// Makes room for what is installed over what the user had: it is kept.
    fn set_aside(&mut self, target: &Path) -> Result<(), BrewError> {
        replaceable(self.context, self.token, target)?;
        let directory = crate::pour::replaced(self.context.prefix);
        let to = directory.join(target.file_name().unwrap_or_default());
        self.journal
            .create_dir_all(&directory)
            .map_err(failed("create", &directory))?;
        let moved = self.journal.rename(target, &to);
        moved.map_err(|e| self.context.denied(target, "move", e))?;
        self.notes.push(format!(
            "{} was there already: it was moved to {}",
            target.display(),
            to.display()
        ));
        Ok(())
    }

    /// Takes over what the user had installed by hand, when it is the same.
    fn adopt(
        &mut self,
        source: &Path,
        target: &Path,
        adopt: bool,
        updates_itself: bool,
    ) -> Result<(), BrewError> {
        let owner = self.context.owner(target).map(|(name, _)| name);
        if !adopt || is_link(target) || owner.is_some() {
            return Err(occupied(self.token, target, owner));
        }
        if let Err(difference) = same(self.context, source, target, updates_itself) {
            return Err(BrewError::Refused(format!(
                "{} cannot be taken over by {}: {difference}",
                target.display(),
                self.token
            )));
        }
        self.adopted.push(target.to_path_buf());
        self.journal
            .remove(source)
            .map_err(failed("remove", source))
    }

    fn link_command(&mut self, kind: &Kind, source: &Path, target: &Path) -> Result<(), BrewError> {
        // The link of the older version, which the administrator is to remove.
        let leaving = self.unlinked.iter().any(|path| path == target);
        let parent = target.parent().unwrap_or(target);
        let closed = is_out_of_reach(self.context, target);
        match found(self.context, self.token, source, target) {
            Found::Same if leaving => {
                let removal = steps::unlinking(target);
                self.older.retain(|(call, _)| *call != removal);
                self.unlinked.retain(|path| path != target);
                return Ok(());
            }
            Found::Same => return Ok(()),
            _ if leaving => {}
            Found::Ours if closed => self.later(steps::unlinking(target), false),
            Found::Formula(name) => {
                self.notes.push(format!(
                    "the {} {} stays the one of {name}",
                    kind.name,
                    target.display()
                ));
                return Ok(());
            }
            Found::Other(owner) => return Err(occupied(self.token, target, owner)),
            Found::Ours => self
                .journal
                .remove(target)
                .map_err(failed("remove", target))?,
            Found::Nothing => {}
        }
        if closed {
            if !parent.is_dir() {
                self.later(making(parent), false);
            }
            self.later(steps::linking(source, target), false);
            return Ok(());
        }
        self.make_parent(target)?;
        self.link(source, target)
    }

    /// Has a program of the cask write its completions. Without them it works as well:
    /// a failure is only told.
    fn generate(&mut self, generated: &Generated) {
        let program = generated.command.first().map_or("", String::as_str);
        let own = self.staged.join(program);
        for shell in &generated.shells {
            let stanza = format!("{shell}_completion");
            let Some(kind) = LINKED.iter().find(|kind| kind.stanza == stanza) else {
                continue;
            };
            let place = kind.place.unwrap_or_default();
            let name = completion(kind.stanza, &generated.base_name);
            let target = self.context.prefix.root().join(place).join(name);
            let mut call = Call::new(if own.exists() {
                &own
            } else {
                Path::new(program)
            })
            .args(&generated.command[1..])
            .within(Duration::from_secs(10));
            call.clean = true;
            call.env = vec![
                (
                    "PATH".to_owned(),
                    "/usr/bin:/bin:/usr/sbin:/sbin".to_owned(),
                ),
                // Not the user's: nothing of theirs is to be read or written.
                ("HOME".to_owned(), self.aside.display().to_string()),
                ("SHELL".to_owned(), shell.clone()),
            ];
            parameter(&mut call, generated.format.as_deref(), shell, program);
            let answer = match self.context.runner.run(&call) {
                Ok(answer) if answer.success && !answer.stdout.trim().is_empty() => Ok(answer),
                Ok(Answer { success: true, .. }) => Err("it wrote nothing".to_owned()),
                Ok(answer) => Err(answer.problem()),
                Err(error) => Err(error.to_string()),
            };
            let free = !present(&target) || self.replaced.contains(&target);
            let result = answer.and_then(|answer| match free {
                true => self
                    .write(&target, &answer.stdout, 0o644)
                    .map_err(|e| e.to_string()),
                false => Err(format!("{} is there already", target.display())),
            });
            if let Err(problem) = result {
                self.notes
                    .push(format!("no {} for `{program}`: {problem}", kind.name));
            }
        }
    }

    /// Takes one thing away, before the directory of the cask is. `keep`: directories of
    /// bundles that the next version fills again.
    pub(super) fn remove(
        &mut self,
        artifact: &Artifact<'_>,
        keep: &[PathBuf],
    ) -> Result<(), BrewError> {
        match artifact {
            Artifact::Moved {
                source,
                target,
                kind,
            } => {
                if kind.stanza == "app_image" {
                    self.remove_desktop_entries()?;
                }
                if !present(target) {
                    self.notes
                        .push(format!("{} was not there any more", target.display()));
                    return Ok(());
                }
                if !is_theirs(self.context, source, target) {
                    self.notes.push(format!(
                        "{} stays: it is not what {} put there",
                        target.display(),
                        self.token
                    ));
                    return Ok(());
                }
                if self.context.protected(target) {
                    return Err(BrewError::Refused(format!(
                        "{} is a place of the system: {} cannot be what put it there",
                        target.display(),
                        self.token
                    )));
                }
                let stays = keep.contains(target)
                    && is_real_dir(target)
                    && ferro_platform::may_write(target);
                // macOS can refuse all the same. What takes the administrator then was not
                // told: it is filled again, or it fails.
                let rooted = self.context.is_for_everyone(target) || is_closed(target);
                if !stays || !(rooted || takes_files(target)) {
                    return self.take_away(target);
                }
                let aside = self.aside.join(format!("bundle-{}", self.placed.len()));
                self.placed.push((kind.stanza, target.clone()));
                fs::create_dir_all(&aside).map_err(failed("create", &aside))?;
                let children: Vec<PathBuf> = fs::read_dir(target)
                    .and_then(|entries| entries.map(|e| e.map(|e| e.path())).collect())
                    .map_err(failed("read", target))?;
                for child in children {
                    let to = aside.join(child.file_name().unwrap_or_default());
                    let moved = self.journal.rename(&child, &to);
                    moved.map_err(|e| self.context.denied(target, "change", e))?;
                }
                Ok(())
            }
            Artifact::Linked { source, target, .. } => {
                if !is_our_link(self.context, self.token, source, target) {
                    if present(target) && !matches!(self.context.owner(target), Some((_, false))) {
                        self.notes.push(format!(
                            "{} stays: it is not what {} put there",
                            target.display(),
                            self.token
                        ));
                    }
                    return Ok(());
                }
                if is_out_of_reach(self.context, target) {
                    self.later(steps::unlinking(target), false);
                    self.unlinked.push(target.clone());
                    return Ok(());
                }
                self.journal
                    .remove(target)
                    .map_err(failed("remove", target))
            }
            Artifact::Completions(generated) => {
                for shell in &generated.shells {
                    let stanza = format!("{shell}_completion");
                    let Some(kind) = LINKED.iter().find(|kind| kind.stanza == stanza) else {
                        continue;
                    };
                    let name = completion(kind.stanza, &generated.base_name);
                    let directory = self
                        .context
                        .prefix
                        .root()
                        .join(kind.place.unwrap_or_default());
                    let target = directory.join(name);
                    if target.is_file() && !is_link(&target) {
                        self.journal
                            .remove(&target)
                            .map_err(failed("remove", &target))?;
                    }
                }
                Ok(())
            }
            _ => Ok(()),
        }
    }

    /// Takes something away through the journal. What belongs to the administrator is
    /// first given to the user, when that is allowed.
    pub(super) fn take_away(&mut self, path: &Path) -> Result<(), BrewError> {
        if self.context.administrator && self.context.is_for_everyone(path) {
            let aside = self.aside.join(format!("root-{}", self.rooted.len()));
            self.move_as_root(path, &aside)?;
            // It goes with the directory of the operation, but for what is not the user's.
            let me = fs::metadata(self.context.home).map(|meta| meta.uid()).ok();
            if !steps::owned(&aside, me) {
                self.later(uninstall::remove(&aside), false);
            }
            // Its directory stays, even empty: nothing tells whether it was made for it.
            return Ok(());
        }
        let error = match self.journal.remove(path) {
            Ok(()) => return Ok(()),
            Err(error) => error,
        };
        if error.kind() != ErrorKind::PermissionDenied || error.raw_os_error() == Some(1) {
            return Err(self.context.denied(path, "remove", error));
        }
        let own = giving(self.context, path);
        // Only what was shown before is done as the administrator.
        if !self.context.administrator || !is_closed(path) {
            return Err(BrewError::NeedsRoot {
                reason: format!("{} has files that are not yours", path.display()),
                commands: vec![own.shown()],
            });
        }
        self.context.must(&own)?;
        self.journal
            .remove(path)
            .map_err(|e| self.context.denied(path, "remove", e))
    }

    /// The entries Homebrew makes in the menu of a Linux desktop for an AppImage.
    fn remove_desktop_entries(&mut self) -> Result<(), BrewError> {
        let entries = fs::read_dir(&self.staged).into_iter().flatten().flatten();
        for entry in entries {
            let link = entry.path();
            let target = resolved(&link);
            let menu = target.extension().is_some_and(|e| e == "desktop")
                && target
                    .parent()
                    .is_some_and(|dir| dir.ends_with("applications"));
            if is_link(&link) && menu && present(&target) {
                self.journal
                    .remove(&target)
                    .map_err(failed("remove", &target))?;
            }
        }
        Ok(())
    }

    /// Tells the system about what was put in place. It finds out by itself in the end:
    /// a failure does not matter.
    pub(super) fn announce(&self) {
        let placed = |stanza: &str| self.placed.iter().any(|(kind, _)| *kind == stanza);
        let quiet = |call: Call| {
            let call = call.within(Duration::from_secs(60));
            if let Err(error) = self.context.runner.run(&call) {
                tracing::debug!("`{}`: {error}", call.shown());
            }
        };
        if self.context.linux {
            if placed("font")
                && let Some(cache) = find("fc-cache", system_path())
            {
                quiet(Call::new(cache));
            }
            return;
        }
        if placed("qlplugin") {
            quiet(Call::new("/usr/bin/qlmanage").args(["-r"]));
        }
        for (_, target) in self.placed.iter().filter(|(kind, _)| *kind == "mdimporter") {
            quiet(Call::new("/usr/bin/mdimport").args(["-r".as_ref(), target.as_path()]));
        }
    }
}

/// What a shell is called for a program that writes completions, in its own manner.
fn parameter(call: &mut Call, format: Option<&str>, shell: &str, program: &str) {
    let named = if shell == "pwsh" { "powershell" } else { shell };
    let mut add = |words: &[&str]| call.args.extend(words.iter().map(Into::into));
    match format {
        None => add(&[named]),
        Some("arg") => add(&[&format!("--shell={named}")]),
        Some("clap") => call.env.push(("COMPLETE".to_owned(), named.to_owned())),
        Some("click") => {
            let name = program.rsplit('/').next().unwrap_or(program);
            let name = name.to_uppercase().replace('-', "_");
            call.env
                .push((format!("_{name}_COMPLETE"), format!("{named}_source")));
        }
        Some("cobra") => add(&["completion", named]),
        Some("flag") => add(&[&format!("--{named}")]),
        Some("none") => {}
        Some("typer") => {
            add(&["--show-completion", named]);
            let name = "_TYPER_COMPLETE_TEST_DISABLE_SHELL_DETECTION";
            call.env.push((name.to_owned(), "1".to_owned()));
        }
        Some(prefix) => add(&[&format!("{prefix}{shell}")]),
    }
}

/// `chmod +x`.
pub(super) fn executable(path: &Path) -> Result<(), BrewError> {
    let change = || {
        let mode = fs::metadata(path)?.permissions().mode();
        if mode & 0o111 == 0o111 {
            return Ok(());
        }
        fs::set_permissions(path, fs::Permissions::from_mode(mode | 0o111))
    };
    change().map_err(failed("change the permissions of", path))
}

/// What others may do with an application: nothing to it, and use it when it is where
/// all the users look.
fn open_to_all(path: &Path, shared: bool) -> std::io::Result<()> {
    let meta = path.symlink_metadata()?;
    if meta.is_symlink() {
        return Ok(());
    }
    let mode = meta.permissions().mode() & 0o7777;
    let mut new = mode & !0o022;
    if shared {
        new |= 0o444;
        if meta.is_dir() || mode & 0o111 != 0 {
            new |= 0o111;
        }
    }
    if new != mode {
        fs::set_permissions(path, fs::Permissions::from_mode(new))?;
    }
    if meta.is_dir() {
        for entry in fs::read_dir(path)? {
            open_to_all(&entry?.path(), shared)?;
        }
    }
    Ok(())
}

/// The versions of a bundle: the one that is shown, and the number of its build.
pub(super) fn versions(context: &Context<'_>, bundle: &Path) -> (Option<String>, Option<String>) {
    let read = |key| info(context, bundle, key);
    (read("CFBundleShortVersionString"), read("CFBundleVersion"))
}

/// A text of the `Info.plist` of a bundle.
fn info(context: &Context<'_>, bundle: &Path, key: &str) -> Option<String> {
    let file = bundle.join("Contents/Info.plist");
    let bytes = fs::read(&file).ok()?;
    let text = if bytes.starts_with(b"bplist") {
        let call = Call::new("/usr/bin/plutil").args(["-convert", "xml1", "-o", "-", "--"]);
        context.must(&call.args([&file])).ok()?.stdout
    } else {
        String::from_utf8(bytes).ok()?
    };
    uninstall::plist_string(&text, key).or_else(|| number(&text, key))
}

/// The number an `Info.plist` has in the place of a text, as some write their version.
fn number(text: &str, key: &str) -> Option<String> {
    let (_, value) = text.split_once(&format!("<key>{key}</key>"))?;
    let value = value.trim_start();
    if let Some(whole) = value.strip_prefix("<integer>") {
        let (whole, _) = whole.split_once("</integer>")?;
        return whole.trim().parse::<i64>().ok().map(|n| n.to_string());
    }
    let (real, _) = value.strip_prefix("<real>")?.split_once("</real>")?;
    // `2` and `2.0` are the same one.
    real.trim().parse::<f64>().ok().map(|n| format!("{n:?}"))
}

/// Whether what is at `target` is what `source` would put there; else why not.
fn same(
    context: &Context<'_>,
    source: &Path,
    target: &Path,
    updates_itself: bool,
) -> Result<(), String> {
    let name = |bundle| info(context, bundle, "CFBundleIdentifier");
    let (new, old) = (name(source), name(target));
    if new != old {
        return Err("it is another application".to_owned());
    }
    // One that updates itself is of any version.
    if updates_itself && new.is_some() {
        return Ok(());
    }
    let ((new, new_build), (old, old_build)) =
        (versions(context, source), versions(context, target));
    if let (Some(new), Some(old)) = (&new, &old) {
        if new != old {
            return Err(format!("it is version {old}, not {new}"));
        }
        let build = |build: Option<String>| build.unwrap_or_else(|| "none".to_owned());
        return match new_build == old_build {
            true => Ok(()),
            false => Err(format!(
                "it is build {} of version {old}, not build {}",
                build(old_build),
                build(new_build)
            )),
        };
    }
    match differs(source, target) {
        Ok(None) => Ok(()),
        Ok(Some(path)) => Err(format!("{} is not the same", path.display())),
        Err(error) => Err(error.to_string()),
    }
}

/// The first difference between two files or directories.
fn differs(a: &Path, b: &Path) -> std::io::Result<Option<PathBuf>> {
    let different = Ok(Some(b.to_path_buf()));
    let (first, second) = (
        a.symlink_metadata()?,
        match b.symlink_metadata() {
            Ok(meta) => meta,
            Err(_) => return different,
        },
    );
    if first.file_type() != second.file_type() {
        return different;
    }
    if first.is_symlink() {
        return if fs::read_link(a)? == fs::read_link(b)? {
            Ok(None)
        } else {
            different
        };
    }
    if first.is_dir() {
        let names = |dir: &Path| -> std::io::Result<Vec<_>> {
            let mut names = fs::read_dir(dir)?
                .map(|entry| entry.map(|e| e.file_name()))
                .filter(|name| !name.as_ref().is_ok_and(|n| n == ".DS_Store"))
                .collect::<std::io::Result<Vec<_>>>()?;
            names.sort();
            Ok(names)
        };
        let list = names(a)?;
        if list != names(b)? {
            return different;
        }
        for name in list {
            if let Some(path) = differs(&a.join(&name), &b.join(&name))? {
                return Ok(Some(path));
            }
        }
        return Ok(None);
    }
    if first.len() != second.len() || !same_content(a, b)? {
        return different;
    }
    Ok(None)
}

fn same_content(a: &Path, b: &Path) -> std::io::Result<bool> {
    use std::io::Read;
    let (mut a, mut b) = (fs::File::open(a)?, fs::File::open(b)?);
    let (mut one, mut two) = (Vec::new(), Vec::new());
    loop {
        one.clear();
        two.clear();
        (&mut a).take(1 << 20).read_to_end(&mut one)?;
        (&mut b).take(1 << 20).read_to_end(&mut two)?;
        if one != two {
            return Ok(false);
        }
        if one.is_empty() {
            return Ok(true);
        }
    }
}

/// A value as the XML of a property list, for the choices of an installer.
fn plist(value: &Value) -> String {
    fn escaped(text: &str) -> String {
        text.replace('&', "&amp;")
            .replace('<', "&lt;")
            .replace('>', "&gt;")
    }
    fn write(value: &Value, out: &mut String) {
        match value {
            Value::Null => {}
            Value::Bool(true) => out.push_str("<true/>\n"),
            Value::Bool(false) => out.push_str("<false/>\n"),
            Value::Number(n) if n.is_f64() => out.push_str(&format!("<real>{n}</real>\n")),
            Value::Number(n) => out.push_str(&format!("<integer>{n}</integer>\n")),
            Value::String(text) => {
                out.push_str(&format!("<string>{}</string>\n", escaped(text)));
            }
            Value::Array(items) => {
                out.push_str("<array>\n");
                items.iter().for_each(|item| write(item, out));
                out.push_str("</array>\n");
            }
            Value::Object(map) => {
                out.push_str("<dict>\n");
                for (key, value) in map {
                    out.push_str(&format!("<key>{}</key>\n", escaped(key)));
                    write(value, out);
                }
                out.push_str("</dict>\n");
            }
        }
    }
    let mut out = "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<!DOCTYPE plist PUBLIC \
                   \"-//Apple//DTD PLIST 1.0//EN\" \
                   \"http://www.apple.com/DTDs/PropertyList-1.0.dtd\">\n<plist version=\"1.0\">\n"
        .to_owned();
    write(value, &mut out);
    out.push_str("</plist>\n");
    out
}

/// The path of the first file that matches, for a name with `*`.
pub(super) fn matching(directory: &Path, pattern: &str) -> Vec<PathBuf> {
    let root = glob::escape(&directory.display().to_string());
    glob::glob(&format!("{root}/{pattern}"))
}
