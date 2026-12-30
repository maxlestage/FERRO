//! The shells FERRO hooks into: the script `ferro activate` prints, and what the hook
//! prints at each prompt for the shell to evaluate.

use std::ffi::OsString;
use std::path::{Path, PathBuf};

use ferro_config::Paths;
use ferro_core::project;

/// What the shell remembers of the versions of the directory it is in.
const STATE: &str = "__FERRO_ENV";
/// Set by `ferro activate`: the hook is there.
const ACTIVE: &str = "__FERRO_SHELL";

#[derive(Debug, Clone, Copy, PartialEq, Eq, clap::ValueEnum)]
pub enum Shell {
    Bash,
    Zsh,
    Fish,
}

impl Shell {
    pub fn name(self) -> &'static str {
        match self {
            Shell::Bash => "bash",
            Shell::Zsh => "zsh",
            Shell::Fish => "fish",
        }
    }

    pub fn parse(name: &str) -> Option<Shell> {
        [Shell::Bash, Shell::Zsh, Shell::Fish]
            .into_iter()
            .find(|shell| shell.name() == name)
    }

    /// The shell of the user, from `SHELL`.
    pub fn detect() -> Option<Shell> {
        let shell = std::env::var_os("SHELL")?;
        Shell::parse(Path::new(&shell).file_name()?.to_str()?)
    }

    /// The line that activates the hook, and the file to put it in.
    pub fn activation(self) -> (String, &'static str) {
        match self {
            Shell::Bash => ("eval \"$(ferro activate bash)\"".to_owned(), "~/.bashrc"),
            Shell::Zsh => ("eval \"$(ferro activate zsh)\"".to_owned(), "~/.zshrc"),
            Shell::Fish => (
                "ferro activate fish | source".to_owned(),
                "~/.config/fish/config.fish",
            ),
        }
    }

    /// A word of the shell that is exactly `text`.
    pub fn quote(self, text: &str) -> String {
        match self {
            // Inside single quotes, fish reads `\\` and `\'`.
            Shell::Fish => format!("'{}'", text.replace('\\', "\\\\").replace('\'', "\\'")),
            Shell::Bash | Shell::Zsh => format!("'{}'", text.replace('\'', "'\\''")),
        }
    }

    /// The hook: a function the shell runs before each prompt (and, where the shell
    /// can, as soon as the directory changes), which evaluates what `ferro
    /// hook-env` prints. `ferro` is the file of this FERRO.
    pub fn script(self, ferro: &Path) -> String {
        let ferro = self.quote(&ferro.display().to_string());
        match self {
            Shell::Bash => format!(
                "export {ACTIVE}=bash\n\
                 _ferro_hook() {{\n  local previous=$?\n  eval \"$({ferro} hook-env bash)\"\n  return $previous\n}}\n\
                 case \";${{PROMPT_COMMAND:-}};\" in\n  *_ferro_hook*) ;;\n  *) PROMPT_COMMAND=\"_ferro_hook${{PROMPT_COMMAND:+;$PROMPT_COMMAND}}\" ;;\nesac\n\
                 _ferro_hook\n"
            ),
            Shell::Zsh => format!(
                "export {ACTIVE}=zsh\n\
                 _ferro_hook() {{\n  local previous=$?\n  eval \"$({ferro} hook-env zsh)\"\n  return $previous\n}}\n\
                 typeset -ag precmd_functions chpwd_functions\n\
                 (( ${{precmd_functions[(I)_ferro_hook]}} )) || precmd_functions=(_ferro_hook $precmd_functions)\n\
                 (( ${{chpwd_functions[(I)_ferro_hook]}} )) || chpwd_functions=(_ferro_hook $chpwd_functions)\n\
                 _ferro_hook\n"
            ),
            Shell::Fish => format!(
                "set -gx {ACTIVE} fish\n\
                 function __ferro_hook --on-variable PWD --on-event fish_prompt\n    {ferro} hook-env fish | source\nend\n\
                 __ferro_hook\n"
            ),
        }
    }

    /// The commands that give the shell its new `PATH` and state.
    fn commands(self, hook: &project::Hook) -> String {
        let mut commands = String::new();
        if let Some(path) = &hook.path {
            match self {
                Shell::Fish => {
                    let entries: Option<Vec<String>> = path
                        .iter()
                        .map(|entry| entry.to_str().map(|entry| self.quote(entry)))
                        .collect();
                    if let Some(entries) = entries {
                        commands.push_str(&format!("set -gx PATH {};\n", entries.join(" ")));
                    }
                }
                Shell::Bash | Shell::Zsh => {
                    // A PATH that is not text is left alone.
                    if let Some(path) = std::env::join_paths(path)
                        .ok()
                        .and_then(|path| path.into_string().ok())
                    {
                        commands.push_str(&format!("export PATH={};\n", self.quote(&path)));
                    }
                }
            }
        }
        match (self, hook.state.as_deref()) {
            (_, None) => {}
            (Shell::Fish, Some("")) => commands.push_str(&format!("set -e {STATE};\n")),
            (_, Some("")) => commands.push_str(&format!("unset {STATE};\n")),
            (Shell::Fish, Some(state)) => {
                commands.push_str(&format!("set -gx {STATE} {};\n", self.quote(state)));
            }
            (_, Some(state)) => {
                commands.push_str(&format!("export {STATE}={};\n", self.quote(state)));
            }
        }
        commands
    }
}

/// Whether the shell this FERRO runs in has the hook.
pub fn active() -> bool {
    std::env::var_os(ACTIVE).is_some_and(|shell| !shell.is_empty())
}

/// The `PATH` of this process, entry by entry.
pub fn current_path() -> Vec<PathBuf> {
    std::env::split_paths(&std::env::var_os("PATH").unwrap_or_default()).collect()
}

/// `ferro hook-env <shell>`, at each prompt: prints what the shell must evaluate
/// (nothing when nothing changed) and, on standard error, what the user must know.
/// It never fails: a prompt is not the place for an error.
pub fn hook_env(shell: Shell) {
    let (Ok(paths), Ok(here)) = (Paths::resolve(), std::env::current_dir()) else {
        return;
    };
    // `FERRO_PROFILE` may name one that is not there: a command says so.
    if paths.profile.is_some() && !paths.root.is_dir() {
        return;
    }
    let previous = std::env::var(STATE).unwrap_or_default();
    let hook = project::hook(&paths, &here, &current_path(), &previous);
    for note in &hook.notes {
        // They quote the files of the directory, which anyone may have written.
        eprintln!("ferro: {}", ferro_security::printable_lines(note));
    }
    crate::output::say(&shell.commands(&hook));
}

/// The first of `path` that holds the executable `program`; `program` itself when
/// it is a path already.
pub fn find_program(program: &str, path: &[PathBuf]) -> Option<PathBuf> {
    if program.contains('/') {
        return Some(PathBuf::from(program));
    }
    path.iter()
        .map(|directory| directory.join(program))
        .find(|file| ferro_platform::is_executable(file))
}

/// `path` as the value of `PATH`.
pub fn join(path: &[PathBuf]) -> OsString {
    std::env::join_paths(path).unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn words_are_quoted_for_each_shell() {
        assert_eq!(Shell::Bash.quote("/a b/it's"), "'/a b/it'\\''s'");
        assert_eq!(Shell::Fish.quote("/a b/it's\\"), "'/a b/it\\'s\\\\'");
        assert_eq!(Shell::parse("zsh"), Some(Shell::Zsh));
        assert_eq!(Shell::parse("tcsh"), None);
    }

    #[test]
    fn the_shell_is_told_what_changed_and_nothing_else() {
        let hook = project::Hook {
            path: Some(vec![PathBuf::from("/f/tools/k"), PathBuf::from("/usr/bin")]),
            state: Some("abc".to_owned()),
            notes: Vec::new(),
        };
        assert_eq!(
            Shell::Zsh.commands(&hook),
            "export PATH='/f/tools/k:/usr/bin';\nexport __FERRO_ENV='abc';\n"
        );
        assert_eq!(
            Shell::Fish.commands(&hook),
            "set -gx PATH '/f/tools/k' '/usr/bin';\nset -gx __FERRO_ENV 'abc';\n"
        );
        let left = project::Hook {
            path: None,
            state: Some(String::new()),
            notes: Vec::new(),
        };
        assert_eq!(Shell::Bash.commands(&left), "unset __FERRO_ENV;\n");
        assert_eq!(Shell::Fish.commands(&left), "set -e __FERRO_ENV;\n");
        assert_eq!(Shell::Bash.commands(&project::Hook::default()), "");
    }

    #[test]
    fn each_script_installs_the_hook_once() {
        let ferro = Path::new("/home/u/.ferro/bin/ferro");
        for shell in [Shell::Bash, Shell::Zsh, Shell::Fish] {
            let script = shell.script(ferro);
            assert!(
                script.contains(&format!(
                    "'/home/u/.ferro/bin/ferro' hook-env {}",
                    shell.name()
                )),
                "{script}"
            );
            assert!(script.contains(&format!(
                "__FERRO_SHELL{}",
                match shell {
                    Shell::Fish => " fish",
                    Shell::Bash => "=bash",
                    Shell::Zsh => "=zsh",
                }
            )));
            assert!(shell.activation().0.contains(shell.name()));
        }
    }
}
