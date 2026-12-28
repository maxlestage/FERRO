//! What a shell must run to use the prefix, as `brew shellenv` prints it, and the
//! small program FERRO puts at `bin/brew` once Homebrew's own is put aside: lines of
//! `~/.zprofile`, scripts and other tools go on calling it.

use std::io::Read;
use std::path::Path;

use crate::Prefix;

/// How the program that replaces `brew` is recognized.
const MARK: &str = "ferro-brew-shim";

/// The same text as Homebrew's for the shell called `shell` (`zsh`, `-zsh`, `fish`…;
/// any other name takes the commands of `sh`). Nothing when `path`, the present
/// `PATH`, starts with the prefix already.
pub fn shellenv(prefix: &Prefix, repository: &Path, shell: &str, path: &str) -> String {
    let p = prefix.root().display();
    let c = prefix.cellar().display();
    let r = repository.display();
    if format!("{path}:").starts_with(&format!("{p}/bin:{p}/sbin:")) {
        return String::new();
    }
    let shell = shell.strip_prefix('-').unwrap_or(shell);
    match shell {
        "fish" => format!(
            r#"set --global --export HOMEBREW_PREFIX "{p}";
set --global --export HOMEBREW_CELLAR "{c}";
set --global --export HOMEBREW_REPOSITORY "{r}";
fish_add_path --global --move --path "{p}/bin" "{p}/sbin";
if test -n "$MANPATH"; set --global --export MANPATH (string replace --regex '^:*(.*?):*$' ':$1' -- "$MANPATH"); end;
if not set --query INFOPATH; set INFOPATH ''; end; set --global --export INFOPATH "{p}/share/info" $INFOPATH;
"#
        ),
        "csh" | "tcsh" => format!(
            r#"setenv HOMEBREW_PREFIX {p};
setenv HOMEBREW_CELLAR {c};
setenv HOMEBREW_REPOSITORY {r};
setenv PATH "{p}/bin:{p}/sbin:$PATH";
test ${{?MANPATH}} -eq 1 && test -n "${{MANPATH}}" && setenv MANPATH :`printf '%s' "${{MANPATH}}" | /usr/bin/sed -e 's/^:*//' -e 's/:*$//'`;
test ${{?INFOPATH}} -eq 1 || setenv INFOPATH '';
setenv INFOPATH "{p}/share/info:${{INFOPATH}}";
"#
        ),
        "pwsh" | "pwsh-preview" => format!(
            r#"[System.Environment]::SetEnvironmentVariable('HOMEBREW_PREFIX','{p}',[System.EnvironmentVariableTarget]::Process)
[System.Environment]::SetEnvironmentVariable('HOMEBREW_CELLAR','{c}',[System.EnvironmentVariableTarget]::Process)
[System.Environment]::SetEnvironmentVariable('HOMEBREW_REPOSITORY','{r}',[System.EnvironmentVariableTarget]::Process)
[System.Environment]::SetEnvironmentVariable('PATH',$('{p}/bin:{p}/sbin:'+$ENV:PATH),[System.EnvironmentVariableTarget]::Process)
if (${{ENV:MANPATH}}) {{ [System.Environment]::SetEnvironmentVariable('MANPATH',(':'+${{ENV:MANPATH}}.Trim(':')),[System.EnvironmentVariableTarget]::Process) }}
[System.Environment]::SetEnvironmentVariable('INFOPATH',('{p}/share/info:'+${{ENV:INFOPATH}}),[System.EnvironmentVariableTarget]::Process)
"#
        ),
        _ => {
            let completions = if shell == "zsh" {
                format!("fpath[1,0]=\"{p}/share/zsh/site-functions\";\nexport FPATH;\n")
            } else {
                String::new()
            };
            format!(
                r#"export HOMEBREW_PREFIX="{p}";
export HOMEBREW_CELLAR="{c}";
export HOMEBREW_REPOSITORY="{r}";
{completions}export PATH="{p}/bin:{p}/sbin${{PATH+:$PATH}}";
[ -z "${{MANPATH-}}" ] || {{ export MANPATH="${{MANPATH%"${{MANPATH##*[!:]}}"}}"; export MANPATH=":${{MANPATH#"${{MANPATH%%[!:]*}}"}}"; }};
export INFOPATH="{p}/share/info:${{INFOPATH:-}}";
"#
            )
        }
    }
}

/// The program put at `bin/brew`: it hands everything over to `ferro`. Should FERRO
/// be gone, it still sets the PATH, so that shells start as before, and says how to
/// have Homebrew back.
pub fn shim(ferro: &Path) -> String {
    let ferro = ferro.display().to_string().replace('\'', r"'\''");
    format!(
        r#"#!/bin/sh
# {MARK}: written by FERRO, which manages the packages of this prefix.
# `ferro brew restore` puts Homebrew back.
ferro='{ferro}'
[ -x "$ferro" ] || ferro=$(command -v ferro)
if [ -n "$ferro" ]; then
  FERRO_AS_BREW=1 exec "$ferro" brew "$@"
fi
prefix=$(cd "$(dirname "$0")/.." && pwd -P)
case "${{1-}}" in
  shellenv)
    if [ "${{2-}}" = fish ]; then
      echo "fish_add_path --global --move --path \"$prefix/bin\" \"$prefix/sbin\";"
    else
      echo "export PATH=\"$prefix/bin:$prefix/sbin\${{PATH+:\$PATH}}\";"
    fi
    ;;
  --prefix)
    echo "$prefix${{2:+/opt/$2}}"
    ;;
  *)
    echo "brew: FERRO, which replaced Homebrew here, is no longer on this machine." >&2
    echo "The packages still work. Install FERRO again to manage them, or put Homebrew" >&2
    echo "back by hand: it is in $prefix/.ferro-retired-* (or in $prefix/var)," >&2
    echo "where the file \`journal\` says what goes where." >&2
    exit 1
    ;;
esac
"#
    )
}

/// Where a prefix has the completions of `brew`, and the shell each is for.
pub const COMPLETIONS: [(&str, &str); 3] = [
    ("etc/bash_completion.d/brew", "bash"),
    ("share/zsh/site-functions/_brew", "zsh"),
    ("share/fish/vendor_completions.d/brew.fish", "fish"),
];

/// What has a shell complete the words of `program` (`ferro` or `brew`), which is asked for
/// them each time: the names of packages are among them.
pub fn completion(program: &str, shell: &str) -> Option<String> {
    let (first, script) = match shell {
        "bash" => ("# Completion of PROGRAM", BASH),
        "zsh" => ("#compdef PROGRAM", ZSH),
        "fish" => ("# Completion of PROGRAM", FISH),
        _ => return None,
    };
    let text = format!("{first}\n# {MARK}: written by FERRO.\n{script}");
    Some(text.replace("PROGRAM", program))
}

/// Of the bash of macOS too, which is 3.2. It takes `python@3` for three words, so the line is
/// read again, and it only wants what comes after the last of these signs.
const BASH: &str = r#"_PROGRAM() {
  local line="${COMP_LINE:0:COMP_POINT}" IFS=$' \t' now start said
  local words
  read -r -a words <<< "$line"
  case "$line" in *[[:space:]]) words[${#words[@]}]="" ;; esac
  now="${words[${#words[@]}-1]}"
  start="${now%"${now##*[@:=]}"}"
  COMPREPLY=()
  while IFS=$'\t' read -r said _; do
    case "$said" in
      :files | "") ;;
      "$now"*) COMPREPLY[${#COMPREPLY[@]}]="${said#"$start"}" ;;
    esac
  done < <(PROGRAM complete-words "${words[@]:1}" 2>/dev/null)
}
complete -o default -F _PROGRAM PROGRAM
"#;

const ZSH: &str = r#"_PROGRAM() {
  local line value about
  local -a found
  while IFS= read -r line; do
    [[ $line == :files ]] && { _files; return }
    value="${line%%$'\t'*}"
    about="${line#"$value"}"
    found+=("${value//:/\\:}${about:+:${about#$'\t'}}")
  done < <(PROGRAM complete-words "${(@Q)words[2,CURRENT]}" 2>/dev/null)
  _describe PROGRAM found
}
if [ "$funcstack[1]" = "_PROGRAM" ]; then _PROGRAM "$@"; else compdef _PROGRAM PROGRAM; fi
"#;

const FISH: &str = r#"function __PROGRAM_words
    set -l words (commandline -opc)
    set -l now (commandline -ct)
    test -n "$now"; or set now ''
    set -l found (PROGRAM complete-words $words[2..-1] $now 2>/dev/null)
    if test "$found[1]" = ':files'
        __fish_complete_path $now
    else
        printf '%s\n' $found
    end
end
complete -c PROGRAM -f -a '(__PROGRAM_words)'
"#;

/// Whether the program at `path` is the one of [`shim`], and not Homebrew's, or what
/// [`completion`] gave.
pub fn is_shim(path: &Path) -> bool {
    let mut start = Vec::new();
    std::fs::File::open(path)
        .and_then(|file| file.take(256).read_to_end(&mut start))
        .is_ok()
        && String::from_utf8_lossy(&start)
            .lines()
            .nth(1)
            .is_some_and(|line| line.starts_with(&format!("# {MARK}")))
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::os::unix::fs::PermissionsExt;
    use std::process::Command;

    use ferro_testkit::TempDir;

    use super::*;

    fn env(shell: &str, path: &str) -> String {
        shellenv(
            &Prefix::new(Path::new("/opt/homebrew")),
            Path::new("/opt/homebrew"),
            shell,
            path,
        )
    }

    #[test]
    fn shells_are_told_what_homebrew_told_them() {
        assert_eq!(
            env("bash", "/usr/bin:/bin"),
            r#"export HOMEBREW_PREFIX="/opt/homebrew";
export HOMEBREW_CELLAR="/opt/homebrew/Cellar";
export HOMEBREW_REPOSITORY="/opt/homebrew";
export PATH="/opt/homebrew/bin:/opt/homebrew/sbin${PATH+:$PATH}";
[ -z "${MANPATH-}" ] || { export MANPATH="${MANPATH%"${MANPATH##*[!:]}"}"; export MANPATH=":${MANPATH#"${MANPATH%%[!:]*}"}"; };
export INFOPATH="/opt/homebrew/share/info:${INFOPATH:-}";
"#
        );
        assert_eq!(env("-zsh", ""), env("zsh", ""));
        assert!(env("zsh", "").contains(
            "fpath[1,0]=\"/opt/homebrew/share/zsh/site-functions\";\nexport FPATH;\nexport PATH="
        ));
        assert!(env("fish", "").contains("' ':$1' -- \"$MANPATH\"); end;"));
        assert!(
            env("tcsh", "").contains("setenv INFOPATH \"/opt/homebrew/share/info:${INFOPATH}\";")
        );
        assert!(env("pwsh", "").contains("'/opt/homebrew/bin:/opt/homebrew/sbin:'+$ENV:PATH)"));
        // Only when it comes first is there nothing to do.
        assert_eq!(env("zsh", "/opt/homebrew/bin:/opt/homebrew/sbin"), "");
        assert_eq!(env("zsh", "/opt/homebrew/bin:/opt/homebrew/sbin:/bin"), "");
        assert!(!env("zsh", "/bin:/opt/homebrew/bin:/opt/homebrew/sbin").is_empty());
        assert!(!env("zsh", "/opt/homebrew/bin").is_empty());
    }

    #[test]
    fn what_is_printed_sets_the_path() {
        let script = format!(
            "{}\nprintf '%s|%s|%s' \"$PATH\" \"$MANPATH\" \"$INFOPATH\"",
            env("sh", "")
        );
        let output = Command::new("/bin/sh")
            .args(["-c", &script])
            .env("PATH", "/usr/bin")
            .env("MANPATH", "::/man:")
            .env_remove("INFOPATH")
            .output()
            .unwrap();
        assert_eq!(
            String::from_utf8_lossy(&output.stdout),
            "/opt/homebrew/bin:/opt/homebrew/sbin:/usr/bin|:/man|/opt/homebrew/share/info:"
        );
    }

    #[test]
    fn the_shim_hands_over_and_survives_ferro() {
        let dir = TempDir::new("brew-shim");
        let root = dir.path();
        fs::create_dir_all(root.join("p/bin")).unwrap();
        let program = |path: &Path, text: &str| {
            fs::write(path, text).unwrap();
            fs::set_permissions(path, fs::Permissions::from_mode(0o755)).unwrap();
        };
        let ferro = root.join("it's ferro");
        let brew = root.join("p/bin/brew");
        program(&brew, &shim(&ferro));
        assert!(is_shim(&brew) && !is_shim(&root.join("none")));
        let run = |args: &[&str]| {
            let output = Command::new("/bin/sh")
                .arg(&brew)
                .args(args)
                .env("PATH", "/usr/bin:/bin")
                .output()
                .unwrap();
            let text = |bytes: &[u8]| String::from_utf8_lossy(bytes).trim().to_owned();
            (
                output.status.code(),
                text(&output.stdout),
                text(&output.stderr),
            )
        };
        let prefix = root.join("p").display().to_string();
        assert_eq!(run(&["--prefix"]).1, prefix);
        assert_eq!(run(&["--prefix", "jq"]).1, format!("{prefix}/opt/jq"));
        assert_eq!(
            run(&["shellenv", "zsh"]).1,
            format!("export PATH=\"{prefix}/bin:{prefix}/sbin${{PATH+:$PATH}}\";")
        );
        let (code, _, problem) = run(&["install", "jq"]);
        assert_eq!(code, Some(1));
        assert!(
            problem.contains(&format!("{prefix}/.ferro-retired-*")),
            "{problem}"
        );

        program(&ferro, "#!/bin/sh\nprintf '%s,' \"$@\"");
        assert!(!is_shim(&ferro));
        assert_eq!(run(&["install", "a b"]).1, "brew,install,a b,");
    }
}
