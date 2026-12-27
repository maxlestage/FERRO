//! What installing a cask runs that the user has to accept first: the programs of its
//! vendor, and what only an administrator can do.

use std::path::Path;

use serde_json::Value;

use super::{CaskEntry, CaskSystem, applies, below, for_everyone, formula_instead, quoted};
use crate::BrewError;
use crate::caskroom::numbers;

/// What the user is asked to accept, all at once.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Consent {
    /// Which application, from where, and what is special about it.
    reason: String,
    /// What is run, as the user would type it.
    pub commands: Vec<String>,
    /// Programs that FERRO does not see through are among them, and what they do is not
    /// undone. Else FERRO only does, as the administrator, what it does everywhere.
    pub vendor: bool,
}

impl Consent {
    /// What is said when nobody accepted.
    pub(super) fn refusal(self) -> BrewError {
        BrewError::NeedsConsent {
            reason: self.reason,
            commands: self.commands,
        }
    }
}

/// What installing `cask` runs that the user has to accept; `None` when there is nothing.
pub fn consent(cask: &CaskEntry, system: &CaskSystem<'_>) -> Option<Consent> {
    let words = Words::of(cask, system);
    let mut commands = Vec::new();
    let (mut package, mut installer, mut runs, mut moves) = (false, false, false, false);
    for (stanza, args) in cask.stanzas() {
        match stanza {
            "pkg" => {
                package = true;
                let file = args.get(0).and_then(Value::as_str);
                commands.extend(
                    file.map(|file| format!("sudo installer -pkg {} -target /", words.word(file))),
                );
            }
            "installer" => {
                installer = true;
                commands.extend(args.get(0).and_then(|args| words.installer(args)));
            }
            "preflight_steps" | "postflight_steps" => {
                let groups = args.as_array().into_iter().flatten();
                let steps = groups.filter_map(|group| group.get("steps")?.as_array());
                for step in steps.flatten().filter(|step| applies(step, system)) {
                    let Some(command) = words.step(step) else {
                        continue;
                    };
                    runs |= step.get("type").and_then(Value::as_str) == Some("run");
                    commands.push(command);
                }
            }
            _ => {
                let args = args.as_array().map(Vec::as_slice).unwrap_or_default();
                if let Some(target) = for_everyone(stanza, args, system) {
                    moves = true;
                    let source = args.first().and_then(Value::as_str).unwrap_or_default();
                    commands.extend(words.moving(source, &target));
                }
            }
        }
    }
    let what = if package {
        "is an installer package of macOS, which runs with an administrator's rights"
    } else if installer {
        "is installed by a program of its vendor"
    } else if runs {
        "runs a program of its vendor when it is installed"
    } else if moves {
        "goes in /Library, which only an administrator can change"
    } else if !commands.is_empty() {
        "needs an administrator's rights when it is installed"
    } else {
        return None;
    };
    let instead = formula_instead(&cask.token)
        .map(|formula| format!(" (the formula {formula} does without it)"));
    Some(Consent {
        reason: format!(
            "{} ({}) {what}{}",
            cask.token,
            cask.urls.first().unwrap_or(&cask.homepage),
            instead.unwrap_or_default()
        ),
        commands,
        vendor: package || installer || runs,
    })
}

/// What the words of the catalog stand for: the user reads the real paths, not Homebrew's
/// names for them.
struct Words {
    words: Vec<(&'static str, String)>,
    staged: String,
}

impl Words {
    fn of(cask: &CaskEntry, system: &CaskSystem<'_>) -> Words {
        let prefix = system.prefix.root().display().to_string();
        let appdir = system.appdir.display().to_string();
        let room = format!("{prefix}/Caskroom/{}", cask.token);
        let staged = format!("{room}/{}", cask.version);
        let (major, minor) = numbers(&cask.version);
        Words {
            words: vec![
                ("$HOMEBREW_PREFIX", prefix.clone()),
                ("$APPDIR", appdir.clone()),
                ("/$HOME", "~".to_owned()),
                ("{{HOMEBREW_PREFIX}}", prefix),
                ("{{appdir}}", appdir),
                ("{{caskroom_path}}", room),
                ("{{staged_path}}", staged.clone()),
                ("{{token}}", cask.token.clone()),
                ("{{version}}", cask.version.clone()),
                ("{{version.major}}", major),
                ("{{version.major_minor}}", minor),
            ],
            staged,
        }
    }

    fn filled(&self, text: &str) -> String {
        let replace = |text: String, (word, by): &(&str, String)| text.replace(word, by);
        self.words.iter().fold(text.to_owned(), replace)
    }

    /// An argument, or a path of a stanza, as it is typed.
    fn word(&self, text: &str) -> String {
        path(&self.filled(text), text.starts_with("/$HOME"))
    }

    fn list<'a>(&'a self, value: Option<&'a Value>) -> impl Iterator<Item = String> + 'a {
        let list = value.and_then(Value::as_array).into_iter().flatten();
        list.filter_map(Value::as_str).map(|word| self.word(word))
    }

    fn installer(&self, args: &Value) -> Option<String> {
        if let Some(file) = args.get("manual").and_then(Value::as_str) {
            return Some(format!("open {}", self.word(file)));
        }
        let script = args.get("script")?;
        let program = script.get("executable").unwrap_or(script).as_str()?;
        let words = std::iter::once(self.word(program)).chain(self.list(script.get("args")));
        let sudo = script.get("sudo") == Some(&Value::Bool(true));
        Some(typed(sudo, words))
    }

    /// The path of a step, as it is typed.
    fn place(&self, location: &Value) -> String {
        let text = location.get("path").and_then(Value::as_str);
        let text = self.filled(text.unwrap_or_default());
        let base = match location.get("base").and_then(Value::as_str) {
            None | Some("absolute") => return path(&text, text.starts_with('~')),
            Some("staged_path") => self.staged.clone(),
            Some("homebrew_prefix") => self.filled("{{HOMEBREW_PREFIX}}"),
            Some("home") => "~".to_owned(),
            Some(base) => self.filled(&format!("{{{{{base}}}}}")),
        };
        let whole = match text.as_str() {
            "." | "" => base.clone(),
            text => format!("{base}/{text}"),
        };
        path(&whole, base == "~")
    }

    /// What a step runs, if it runs something the user has to accept.
    fn step(&self, step: &Value) -> Option<String> {
        let text = |field: &str| step.get(field).and_then(Value::as_str);
        // `if_needed` too.
        let sudo = step
            .get("sudo")
            .is_some_and(|sudo| *sudo != Value::Bool(false));
        let command = match text("type")? {
            "run" => {
                let env = step.get("env").and_then(Value::as_object);
                let env = env.into_iter().flatten().filter_map(|(name, value)| {
                    Some(quoted(&format!("{name}={}", self.filled(value.as_str()?))))
                });
                let mut words: Vec<String> = env.collect();
                if sudo && !words.is_empty() {
                    words.insert(0, "/usr/bin/env".to_owned());
                }
                words.push(self.place(step.get("command")?));
                typed(sudo, words.into_iter().chain(self.list(step.get("args"))))
            }
            "set_ownership" => {
                let owner = match text("user") {
                    Some(user) => user.to_owned(),
                    None => "\"$USER\"".to_owned(),
                };
                let group = text("group").unwrap_or("staff");
                let all = match step.get("non_recursive") == Some(&Value::Bool(true)) {
                    true => "",
                    false => "-R ",
                };
                let paths = step.get("paths").and_then(Value::as_array)?;
                let paths: Vec<String> = paths.iter().map(|at| self.place(at)).collect();
                format!(
                    "sudo /usr/sbin/chown {all}-- {owner}:{group} {}",
                    paths.join(" ")
                )
            }
            "terminate_process" if sudo => {
                let how = match text("match") {
                    Some("full") => "/usr/bin/pkill -f",
                    _ => "/usr/bin/killall",
                };
                format!("sudo {how} {}", quoted(text("name")?))
            }
            _ => return None,
        };
        let guards = step.get("guards").and_then(Value::as_array);
        let conditions = guards.into_iter().flatten().filter_map(|guard| {
            let is = match guard.get("condition")?.as_str()? {
                "if_exists" => "is there",
                "unless_exists" => "is not there",
                _ => return None,
            };
            Some(format!("{} {is}", self.place(guard)))
        });
        let conditions: Vec<String> = conditions.collect();
        Some(match conditions.is_empty() {
            true => command,
            false => format!("{command}   # if {}", conditions.join(" and ")),
        })
    }

    /// What puts something where only an administrator can.
    fn moving(&self, source: &str, target: &str) -> Vec<String> {
        let source = match below(source, "$HOMEBREW_PREFIX") {
            Some(_) => self.filled(source),
            None => format!("{}/{source}", self.staged),
        };
        let parent = Path::new(target).parent().unwrap_or(Path::new("/"));
        let make = format!(
            "sudo /bin/mkdir -p -- {}",
            quoted(&parent.to_string_lossy())
        );
        let mut commands = Vec::new();
        commands.extend((!parent.is_dir()).then_some(make));
        commands.push(format!(
            "sudo /bin/mv -- {} {}",
            quoted(&source),
            quoted(target)
        ));
        commands
    }
}

fn typed(sudo: bool, words: impl Iterator<Item = String>) -> String {
    let sudo = sudo.then(|| "sudo".to_owned());
    sudo.into_iter().chain(words).collect::<Vec<_>>().join(" ")
}

/// A path as a shell reads it back, the user's home directory and patterns included.
fn path(text: &str, at_home: bool) -> String {
    let rest = text.strip_prefix('~').filter(|_| at_home);
    let word = |text: &str| {
        let parts = text.split('*').map(|part| match part {
            "" => String::new(),
            part => quoted(part),
        });
        match text {
            "" => quoted(""),
            _ => parts.collect::<Vec<_>>().join("*"),
        }
    };
    match rest {
        None => word(text),
        Some("") => "\"$HOME\"".to_owned(),
        Some(rest) => format!("\"$HOME\"/{}", word(rest.trim_start_matches('/'))),
    }
}
