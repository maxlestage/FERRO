//! `ferro brew …`: the packages of Homebrew, with the words of its own command, so
//! that habits and scripts go on.

use std::collections::HashSet;
use std::ffi::OsString;
use std::io::IsTerminal;
use std::process::ExitCode;

use ferro_core::homebrew::brewfile::{Brewfile, FormulaEntry, Restart};
use ferro_core::homebrew::cask::Greedy;
use ferro_core::homebrew::index::{Hit, Index};
use ferro_core::homebrew::look::{Pattern, Where};
use ferro_core::homebrew::plan::{Mode, Plan, other_tap};
use ferro_core::homebrew::store::Refreshed;
use ferro_core::homebrew::version::compare;
use ferro_core::homebrew::{BrewError, Consent, Fate, Installed};
use ferro_core::{
    BrewDone, BrewInfo, BrewOutdated, BrewShadow, BrewStatus, BundleGap, BundleNeeds, CaskOptions,
    CaskOutdated, CaskPlan, Elsewhere, Error, Ferro, Kind, LastIntel, Leaving, RetiredState,
    Retirement, last_intel_told,
};
use serde_json::{Value, json};

use crate::administrator;
use crate::args::{
    BrewBundleCommand, BrewCommand, BrewGreedy, BrewKind, BrewListed, BrewOnly, CaskArgs,
};
use crate::brewalias;
use crate::brewask;
use crate::brewbundle;
use crate::brewexec;
use crate::brewjson;
use crate::brewlinkage;
use crate::brewonly;
use crate::brewpages;
use crate::brewsay;
use crate::brewservices;
use crate::brewsync;
use crate::brewtaps;
use crate::cask;
use crate::othertap;
use crate::output::{NOTHING_NEWER, Output, size};

/// The options of `brew` that are commands (`brew --prefix jq`), as commands of ours.
pub fn as_ferro(arguments: impl Iterator<Item = OsString>) -> Vec<OsString> {
    let mut arguments: Vec<OsString> = arguments.collect();
    // After options of FERRO, as in `ferro --json brew …`.
    let options = arguments.iter().skip(1);
    let options = options.take_while(|a| a.to_str().is_some_and(|a| a.starts_with('-')));
    let at = options.count() + 2;
    if arguments.get(at - 1).is_some_and(|a| a == "brew")
        && let Some(first) = arguments.get_mut(at)
    {
        let given = first.to_str().unwrap_or_default().to_owned();
        let command = match first.to_str() {
            Some("--prefix") => "prefix",
            Some("--cellar") => "cellar",
            Some("--caskroom") => "caskroom",
            Some("--cache") => "cache",
            Some("--repository" | "--repo") => "repository",
            Some("--taps") => {
                *first = "repository".into();
                arguments.insert(at + 1, "--taps".into());
                return arguments;
            }
            Some("--version" | "-v") => "version",
            Some("-S") => "search",
            Some("up" | "update-if-needed") => "update",
            // There is no repository to put back: the catalog is taken again.
            Some("update-reset") => {
                *first = "update".into();
                arguments.truncate(at + 1);
                return arguments;
            }
            Some("config" | "--config") => "status",
            Some("ln") => "link",
            Some("instal") => "install",
            Some("uninstal") => "uninstall",
            Some("post_install") => "postinstall",
            Some("exec" | "x") => return exec_words(arguments, at),
            Some("doctor" | "dr") => {
                arguments.retain(|a| a != "-D" && a != "--audit-debug");
                in_our_words(&mut arguments, at);
                arguments.remove(at - 1);
                arguments[at - 1] = "doctor".into();
                return arguments;
            }
            Some("vulns") => {
                without_summary_width(&mut arguments, at + 1);
                vulns_filters(&mut arguments, at + 1);
                let more = arguments.iter().skip(at + 1).filter_map(|a| a.to_str());
                let mut options = more.filter(|a| a.starts_with('-'));
                let known = [
                    "--severity",
                    "--fix-available",
                    "--no-fix-available",
                    "--brewfile",
                    "-d",
                    "--deps",
                    "--list-skipped",
                    "-j",
                    "--json",
                    "-h",
                    "--help",
                    "-q",
                    "--quiet",
                ];
                if let Some(option) =
                    options.find(|a| !known.contains(&a.split('=').next().unwrap_or_default()))
                {
                    let option = option.split('=').next().unwrap_or_default();
                    let asked = format!("vulns {option}");
                    arguments.splice(at.., ["not-here", "--", &asked].map(OsString::from));
                    return arguments;
                }
                // It always looks at what they need, and says what it did not check.
                arguments.retain(|a| a != "-d" && a != "--deps" && a != "--list-skipped");
                for option in arguments.iter_mut().skip(at + 1) {
                    if *option == "-j" {
                        *option = "--json".into();
                    }
                }
                arguments.splice(
                    at - 1..=at,
                    ["audit", "--vulnerabilities"].map(OsString::from),
                );
                if arguments.iter().skip(at).any(|a| a == "--json") {
                    arguments.insert(at + 1, "--as-homebrew".into());
                }
                return arguments;
            }
            _ => given.as_str(),
        };
        if not_here(command).is_some() {
            arguments.splice(at..at, ["not-here", "--"].map(OsString::from));
            return arguments;
        }
        if brewalias::program(command).is_some() && !is_command(command) {
            arguments.splice(at..at, ["own", "--"].map(OsString::from));
            return arguments;
        }
        if !command.is_empty() {
            *first = command.to_owned().into();
        }
        // Those after the name of a command that it runs are its own.
        if !matches!(command, "bundle" | "own" | "not-here") {
            in_our_words(&mut arguments, at);
        }
        let command = arguments[at].to_string_lossy().into_owned();
        let command = command.as_str();
        // What scripts say, and is always so here: a list has one name a line, no old download
        // is kept.
        let idle: &[&str] = match command {
            "list" | "ls" => &["-1"],
            // It has nothing else than compiled packages, and asks only what has to be accepted.
            "install" | "reinstall" | "upgrade" | "fetch" => &[
                "--force-bottle",
                "--no-ask",
                "--display-times",
                "--keep-tmp",
                "--retry",
                // Those compiled from the newest sources are not of the catalog: they stay.
                "--fetch-HEAD",
            ],
            "cache" => &["--force-bottle"],
            "outdated" => &["--fetch-HEAD"],
            // A service is stopped once the system says so.
            "services" => &["--no-wait"],
            // The whole catalog is asked for each time.
            "update" => &["--force", "-f", "--auto-update"],
            "tap" => &["--force", "-f", "--repair", "--custom-remote"],
            _ => &[],
        };
        if matches!(command, "info" | "abv" | "outdated")
            && let Some(at) = arguments
                .iter()
                .position(|a| a == "--json=v1" || a == "--json=v2")
        {
            let format = arguments[at].to_string_lossy()["--json=".len()..].to_owned();
            arguments.splice(at..=at, ["--json", "--as", &format].map(OsString::from));
        }
        let command = command.to_owned();
        if command == "upgrade" && as_brew() {
            // An option that was not chosen, as Cork gives it: `brew upgrade ""`.
            arguments.retain(|a| !a.is_empty());
        }
        if matches!(&*command, "tap-info" | "trust") {
            for option in arguments.iter_mut().filter(|a| *a == "--json=v1") {
                *option = "--json".into();
            }
        }
        if command == "which-formula" {
            // FERRO has an option of this name, about what it would do.
            for option in arguments.iter_mut().filter(|a| *a == "--explain") {
                *option = "--how".into();
            }
        }
        if command == "services" {
            // Their list is always whole.
            let whole = ["list", "ls", "--all"];
            if arguments
                .iter()
                .skip(at + 1)
                .all(|a| whole.iter().any(|word| a == word))
            {
                arguments.retain(|a| a != "--all");
            }
        }
        if command == "bundle" {
            return bundle_words(arguments, at + 1);
        }
        let given = arguments.iter().skip(at + 1).filter_map(|a| a.to_str());
        let given = given.take_while(|a| *a != "--");
        let refused = given.map(|a| a.split('=').next().unwrap_or_default());
        let refused = { refused }.find(|a| option_not_here(&command, a).is_some());
        if let Some(option) = refused {
            let asked = format!("{command} {option}");
            arguments.splice(at.., ["not-here", "--", &asked].map(OsString::from));
            return arguments;
        }
        arguments.retain(|a| !a.to_str().is_some_and(|a| idle.contains(&a)));
    }
    arguments
}

/// `-d` or `--debug`, `link -f`, `services stop --max-wait 5`: as FERRO says it.
fn in_our_words(arguments: &mut Vec<OsString>, at: usize) {
    let command = arguments[at].to_string_lossy().into_owned();
    let command = command.as_str();
    let end = arguments.iter().skip(at).position(|a| a == "--");
    let mut end = end.map_or(arguments.len(), |end| at + end);
    let mut detail = false;
    let mut next = at + 1;
    while next < end {
        let given = arguments[next].to_string_lossy().into_owned();
        let taken = match given.as_str() {
            "--debug" => 1,
            "-d" if command != "desc" => 1,
            "--max-wait" if command == "services" => 2.min(end - next),
            wait if command == "services" && wait.starts_with("--max-wait=") => 1,
            "-f" if command == "link" => {
                arguments[next] = "--force".into();
                0
            }
            _ => 0,
        };
        detail |= taken == 1 && matches!(given.as_str(), "-d" | "--debug");
        arguments.drain(next..next + taken);
        end -= taken;
        next += usize::from(taken == 0);
    }
    let told = ["-v", "--verbose", "-q", "--quiet"];
    if detail && !arguments[..end].iter().any(|a| told.iter().any(|t| a == t)) {
        arguments.insert(at + 1, "--verbose".into());
    }
}

/// `vulns -s high --fix-type=released`: in the words of `ferro audit`. The other types are
/// about corrections that no version has, which FERRO does not read: they stay, refused.
fn vulns_filters(arguments: &mut Vec<OsString>, from: usize) {
    let mut at = from;
    while at < arguments.len() {
        let kind = match arguments[at].to_str().unwrap_or_default() {
            "-s" => {
                arguments[at] = "--severity".into();
                None
            }
            "--fix-type" => {
                let kind = arguments.get(at + 1).and_then(|a| a.to_str());
                kind.map(|kind| (kind.to_lowercase(), 2))
            }
            option => {
                let kind = option.strip_prefix("--fix-type=");
                kind.map(|kind| (kind.to_lowercase(), 1))
            }
        };
        let said = kind.and_then(|(kind, words)| match kind.as_str() {
            "released" => Some(("--fix-available", words)),
            "unreleased" => Some(("--no-fix-available", words)),
            _ => None,
        });
        if let Some((option, words)) = said {
            arguments.splice(at..at + words, [OsString::from(option)]);
        }
        at += 1;
    }
}

/// `vulns --max-summary 60`: what is known is always said whole.
fn without_summary_width(arguments: &mut Vec<OsString>, from: usize) {
    let is_width = |a: &OsString| a == "--max-summary" || a == "-m";
    while let Some(option) = arguments.iter().skip(from).position(is_width) {
        let option = from + option;
        arguments.drain(option..(option + 2).min(arguments.len()));
    }
    arguments.retain(|a| {
        let a = a.to_str().unwrap_or_default();
        !a.starts_with("--max-summary=")
    });
}

/// `exec --formulae=jq,yq -- ./script.sh`: its options are before the command, which has its own.
fn exec_words(mut arguments: Vec<OsString>, at: usize) -> Vec<OsString> {
    let mut next = at + 1;
    while let Some(option) = arguments.get(next).and_then(|a| a.to_str()) {
        if !option.starts_with('-') || option == "--" {
            break;
        }
        let name = option.split('=').next().unwrap_or_default();
        if option_not_here("exec", name).is_some() {
            let asked = format!("exec {name}");
            arguments.splice(at.., ["not-here", "--", &asked].map(OsString::from));
            break;
        }
        let of_two = option == "--formulae" || option == "--with";
        if let Some(list) = option.strip_prefix("--formulae") {
            arguments[next] = format!("--with{list}").into();
        }
        next += 1 + usize::from(of_two);
    }
    arguments
}

/// Whether a word is a command of `brew` already, here or in Homebrew.
pub fn is_command(word: &str) -> bool {
    // Those that `as_ferro` turns into others.
    let turned = [
        "up",
        "update-if-needed",
        "update-reset",
        "config",
        "ln",
        "instal",
        "uninstal",
        "post_install",
        "doctor",
        "dr",
        "vulns",
    ];
    turned.contains(&word)
        || not_here(word).is_some()
        || commands(true).iter().any(|command| command == word)
}

/// What to say of a command that Homebrew has and FERRO does not; `None` for any other word.
fn not_here(command: &str) -> Option<&'static str> {
    Some(match command {
        "completions" => "`ferro completions` prints those of a shell",
        "cat" | "formula" | "log" => {
            "it reads the formulas of Homebrew, programs in Ruby that FERRO does not have: \
             `ferro brew info` says what is known of a package"
        }
        "--env" | "sh" => "it gives a command the environment Homebrew makes for it",
        "as-brew-user" | "as-console-user" | "gist-logs" | "mcp-server" | "setup-ruby"
        | "update-report" | "vendor-install" | "version-install" | "which-update" => {
            "it is about Homebrew itself"
        }
        "advisory-match"
        | "audit"
        | "benchmark"
        | "bottle"
        | "bump"
        | "bump-cask-pr"
        | "bump-compatibility-version"
        | "bump-formula-pr"
        | "bump-python-resources-pr"
        | "bump-revision"
        | "bump-unversioned-casks"
        | "cask-ci"
        | "contributions"
        | "create"
        | "debugger"
        | "determine-test-runners"
        | "developer"
        | "dispatch-build-bottle"
        | "edit"
        | "extract"
        | "find-appcast"
        | "formula-analytics"
        | "formula-python-resources"
        | "generate-advisories-api"
        | "generate-analytics-api"
        | "generate-bottle-ci-matrix"
        | "generate-cask-api"
        | "generate-cask-ci-matrix"
        | "generate-cask-feeds"
        | "generate-cask-token"
        | "generate-formula-api"
        | "generate-formula-feeds"
        | "generate-internal-api"
        | "generate-man-completions"
        | "generate-vulns-advisories"
        | "generate-zap"
        | "install-bundler-gems"
        | "irb"
        | "lgtm"
        | "livecheck"
        | "pr-automerge"
        | "pr-publish"
        | "pr-pull"
        | "pr-upload"
        | "prof"
        | "readall"
        | "release"
        | "rubocop"
        | "ruby"
        | "rubydoc"
        | "sandbox-exec"
        | "style"
        | "tap-new"
        | "test"
        | "test-bot"
        | "tests"
        | "typecheck"
        | "unbottled"
        | "unpack"
        | "update-license-data"
        | "update-maintainers"
        | "update-perl-resources"
        | "update-portable-ruby"
        | "update-python-resources"
        | "update-sponsors"
        | "update-test"
        | "vendor-gems" => {
            "it is for those who write Homebrew and its formulas; those of FERRO have `ferro \
             formula`"
        }
        _ => return None,
    })
}

/// The words of `brew bundle`, from `at`: what is always so here is left out, and what it does
/// not have is told. Those of the command that `exec` runs are its own.
fn bundle_words(mut arguments: Vec<OsString>, at: usize) -> Vec<OsString> {
    let end = arguments
        .iter()
        .skip(at)
        .position(|a| a == "exec" || a == "--");
    let end = end.map_or(arguments.len(), |end| at + end);
    // It has no file of versions, and nothing of Windows.
    let idle = |option: &str| {
        let what = option.strip_prefix("--no-").unwrap_or_default();
        let what = what.strip_prefix("dump-").unwrap_or(what);
        let what = what.strip_prefix("cleanup-").unwrap_or(what);
        matches!(what, "lock" | "winget")
    };
    let mut kept: Vec<OsString> = arguments.drain(at..end).collect();
    kept.retain(|a| !a.to_str().is_some_and(idle));
    let runs = kept.iter().any(|a| a == "sh") || arguments.get(at).is_some_and(|a| a == "exec");
    let own = arguments.iter().skip(at + 1).filter_map(|a| a.to_str());
    // Up to the command itself: `exec --check make --services`.
    let own = own.take_while(|a| a.starts_with('-') && *a != "--");
    let words = kept.iter().filter_map(|a| a.to_str()).chain(own);
    let mut options = words.map(|w| w.split('=').next().unwrap_or_default());
    let refused = options
        .find(|option| runs && matches!(*option, "--services" | "--sandbox" | "--deny-network"));
    if let Some(option) = refused {
        let asked = format!("bundle {option}");
        arguments.splice(at - 1.., ["not-here", "--", &asked].map(OsString::from));
        return arguments;
    }
    arguments.splice(at..at, kept);
    arguments
}

/// The same of an option of a command that FERRO has.
fn option_not_here(command: &str, option: &str) -> Option<&'static str> {
    let sources = "FERRO installs the packages that Homebrew compiled, and compiles none of its \
                   formulas, which are programs in Ruby";
    let runs = "the catalog says what a package needs to run, and nothing of what it takes to \
                compile or to test it";
    Some(match (command, option) {
        ("vulns", "--fix-type") => {
            "it knows the corrections that a version has, and not those that are only in the \
             sources: `--fix-available` and `--no-fix-available` tell the first ones apart"
        }
        ("vulns", _) => "`ferro audit --vulnerabilities` says all that it knows",
        ("info", "--analytics" | "--days" | "--category") => {
            "https://formulae.brew.sh/analytics/ has these figures"
        }
        ("info", "--github") => "`ferro brew home` opens the web page of a package",
        ("fetch", "--all-platforms" | "--bottle-tag" | "--os" | "--arch") => {
            "it downloads what this machine can install"
        }
        ("link", "--HEAD") => sources,
        ("cache", "-s" | "--build-from-source" | "--HEAD") => sources,
        ("cache", "--os" | "--arch" | "--bottle-tag") => {
            "it downloads what this machine can install"
        }
        ("fetch", "--test") => runs,
        ("info", "--variations") | ("deps", "--os" | "--arch") => {
            "its catalog says what is so on this machine, and not on the others"
        }
        ("services", "--file") => "a service is started as its package describes it",
        ("services", "--sudo-service-user") => {
            "a service runs as the user who starts it, or as root"
        }
        ("install" | "reinstall", "--zap") => {
            "`ferro brew uninstall --zap` removes all the files of an application, and `ferro \
             brew install` puts it back"
        }
        ("exec", "--sandbox" | "--deny-network") => {
            "it runs a command as your shell would, with other packages"
        }
        (
            "install" | "reinstall" | "upgrade" | "fetch",
            "-s"
            | "--build-from-source"
            | "--HEAD"
            | "--build-bottle"
            | "--bottle-arch"
            | "--cc"
            | "-i"
            | "--interactive"
            | "-g"
            | "--git"
            | "--debug-symbols",
        ) if !(command == "upgrade" && option == "-g") => sources,
        ("install", "--fetch-HEAD") => sources,
        ("install", "--include-test") => runs,
        (
            "deps" | "uses",
            "--include-optional"
            | "--include-implicit"
            | "--include-requirements"
            | "--skip-recommended"
            | "--HEAD",
        ) => "a package is compiled already, without options, at its last version",
        ("install", "--ignore-dependencies" | "--skip-cask-deps")
        | ("reinstall" | "upgrade", "--skip-cask-deps") => {
            "a package without what it needs does not work"
        }
        (
            "search",
            "--pull-request" | "--open" | "--closed" | "--alpine" | "--repology" | "--macports"
            | "--fink" | "--opensuse" | "--fedora" | "--archlinux" | "--debian" | "--ubuntu",
        ) => "it searches the catalog of Homebrew, and no other place",
        ("bundle", "--services") => "`ferro brew services run` starts one until the next login",
        ("bundle", "--sandbox" | "--deny-network") => {
            "it runs a command as your shell would, with other variables"
        }
        _ => return None,
    })
}

/// Whether it was called under the name `brew` (see `ferro_brew::shellenv::shim`).
pub fn as_brew() -> bool {
    std::env::var_os("FERRO_AS_BREW").is_some()
}

/// What `brew` answers to words it does not know: programs look for `Unknown command` to know
/// whether it has one.
pub fn not_understood(error: &clap::Error, words: &[OsString]) -> ExitCode {
    use clap::error::{ContextKind, ContextValue, ErrorKind};
    if !error.use_stderr() {
        error.exit();
    }
    let unknown = match error.get(ContextKind::InvalidSubcommand) {
        Some(ContextValue::String(word)) if error.kind() == ErrorKind::InvalidSubcommand => {
            // `brew services nothere` has another answer.
            let first = words.iter().skip(1).find(|word| {
                let word = word.to_string_lossy();
                word != "brew" && !word.starts_with('-')
            });
            first.filter(|first| *first == word.as_str())
        }
        _ => None,
    };
    let text = match unknown {
        Some(word) => format!("Error: Unknown command: brew {}\n", word.to_string_lossy()),
        None => {
            let text = error.render().to_string();
            text.replacen("error:", "Error:", 1)
        }
    };
    let _ = std::io::Write::write_all(&mut crate::output::Warnings, text.as_bytes());
    ExitCode::FAILURE
}

pub fn run(
    ferro: &mut Ferro,
    command: &BrewCommand,
    kind: &BrewKind,
    out: &mut Output,
) -> Result<ExitCode, Error> {
    match command {
        BrewCommand::Bundle {
            command,
            file,
            global,
            yes,
            with,
        } => {
            let asked = brewbundle::Asked {
                path: &ferro.brewfile_path(file.as_deref(), *global),
                kind,
                with,
                yes: *yes,
            };
            let command = command.as_ref().unwrap_or(&BrewBundleCommand::Install);
            return brewbundle::run(ferro, command, &asked, out);
        }
        BrewCommand::Status => {
            let status = ferro.brew_status()?;
            show_status(ferro, &status, out);
        }
        BrewCommand::Install {
            packages,
            force,
            overwrite,
            dry_run,
            last_intel,
            only_dependencies,
            as_dependency,
            skip_link,
            skip_post_install,
            casks,
        } => {
            let options = Asked {
                force: *force,
                overwrite: *overwrite,
                dry_run: *dry_run,
                only_dependencies: *only_dependencies,
                as_dependency: *as_dependency,
                skip_link: *skip_link,
                skip_steps: *skip_post_install,
                last_intel: *last_intel,
                ..Asked::of(casks)
            };
            in_its_place(ferro, packages, kind, &options, out)?;
            install(ferro, packages, Mode::Install, kind, &options, out)?;
        }
        BrewCommand::Reinstall {
            packages,
            force,
            overwrite,
            last_intel,
            casks,
        } => {
            let options = Asked {
                force: *force,
                overwrite: *overwrite,
                last_intel: *last_intel,
                ..Asked::of(casks)
            };
            if as_brew() {
                return reinstall_as_brew(ferro, packages, kind, &options, out);
            }
            install(ferro, packages, Mode::Reinstall, kind, &options, out)?;
        }
        BrewCommand::Upgrade {
            packages,
            dry_run,
            force,
            overwrite,
            greedy,
            only,
            no_quit,
            casks,
        } => {
            let options = Asked {
                dry_run: *dry_run,
                leave_open: *no_quit,
                force: *force,
                overwrite: *overwrite,
                greedy: greedy.into(),
                ..Asked::of(casks)
            };
            if let Some(mut chosen) = brewonly::chosen(ferro, only, packages, kind, out)? {
                if packages.is_empty() {
                    // Those that are held at their version stay, as when all are upgraded.
                    let held = ferro.brew_outdated()?.into_iter().filter(|o| o.pinned);
                    let held: Vec<String> = held.map(|o| o.name).collect();
                    let is_held = |name: &String| held.contains(name);
                    let left: Vec<String> = chosen.extract_if(.., |name| is_held(name)).collect();
                    if !left.is_empty() {
                        out.warning(&format!(
                            "vulnerable, and pinned at their version: {}",
                            left.join(", ")
                        ));
                    }
                }
                if chosen.is_empty() {
                    out.json_only(&json!({
                        "installed": [], "already_installed": [], "plan": [], "warnings": [],
                    }));
                    out.line(crate::output::NOTHING_NEWER);
                    return Ok(ExitCode::SUCCESS);
                }
                install(ferro, &chosen, Mode::Upgrade, kind, &options, out)?;
                return Ok(ExitCode::SUCCESS);
            }
            // Homebrew upgrades those that are there before it says that the others are not.
            let (there, absent) = match as_brew() && !kind.cask {
                true => present(ferro, packages, kind)?,
                false => (packages.clone(), Vec::new()),
            };
            if !there.is_empty() && !absent.is_empty() {
                install(ferro, &there, Mode::Upgrade, kind, &options, out)?;
                return Err(are_absent(&absent));
            }
            install(ferro, packages, Mode::Upgrade, kind, &options, out)?;
            if packages.is_empty() {
                othertap::say_all(ferro, kind, out)?;
            }
        }
        BrewCommand::Uninstall {
            packages,
            ignore_dependencies,
            force,
            zap,
            dry_run,
            yes,
        } => {
            let removal = Removal {
                ignore_dependencies: *ignore_dependencies,
                force: *force,
                zap: *zap,
                yes: *yes,
            };
            if *dry_run {
                show_removal(ferro, packages, kind, removal, out)?;
                return Ok(ExitCode::SUCCESS);
            }
            // Homebrew removes those that are there before it says that the others are not:
            // scripts count on it. Of applications alone, it removes all or none.
            let (there, absent) = match as_brew() && !removal.force && !kind.cask {
                true => present(ferro, packages, kind)?,
                false => (packages.clone(), Vec::new()),
            };
            let (packages, absent) = match there.is_empty() {
                true => (packages, Vec::new()),
                false => (&there, absent),
            };
            let agreed = agree_removal(ferro, packages, kind, removal, out);
            let removed = match agreed {
                Ok(None) => Ok(()),
                Ok(Some(accepted)) => remove(ferro, packages, kind, removal, accepted, out),
                Err(error) => Err(error),
            };
            removed.map_err(|error| still_needed(ferro, packages, error))?;
            if !absent.is_empty() {
                return Err(are_absent(&absent));
            }
        }
        BrewCommand::Update => {
            let (refreshed, news) = ferro.brew_update_with_news()?;
            let count = ferro.brew_index()?.len()?;
            let of = ferro.brew_mirrored().map(|day| format!(" of {day}"));
            let mirrored = format!("{}, from the mirror", of.unwrap_or_default());
            let (new, state) = match refreshed {
                Refreshed::New => (true, ""),
                Refreshed::Same => (false, ", nothing new since the last time"),
                Refreshed::Mirrored => (true, &*mirrored),
                Refreshed::NotNewer => (false, ", the ones here: the mirror has nothing newer"),
                Refreshed::Older => (
                    false,
                    ", the ones here: the catalog served now is older, and is not taken",
                ),
                Refreshed::Gone => (
                    false,
                    ", the ones here: no catalog is published for Intel Macs",
                ),
            };
            if out.json {
                out.json(&json!({
                    "name": "homebrew",
                    "packages": count,
                    "changed": new,
                    "new_formulae": news.formulae,
                    "new_casks": news.casks,
                }));
            } else if as_brew() && !new {
                // The words that programs look for, to know that nothing changed.
                out.note("Already up-to-date.");
                if refreshed != Refreshed::Same {
                    out.hint(&format!("{count} packages{state}"));
                }
            } else {
                if as_brew() {
                    out.note("Updated 2 taps (homebrew/core and homebrew/cask).");
                } else {
                    out.done("homebrew", &format!("{count} packages{state}"));
                }
                if ferro.brew_tells_news() {
                    brewsay::news(ferro, &news, out)?;
                }
                if as_brew() {
                    let casks = ferro.cask_outdated(Greedy::default())?;
                    let casks = casks.into_iter().map(|cask| cask.name).collect();
                    let packages = ferro.brew_outdated()?;
                    let packages = packages.into_iter().map(|package| package.name).collect();
                    for line in brewsay::behind(packages, casks) {
                        out.note(&line);
                    }
                }
            }
        }
        BrewCommand::List {
            packages,
            pinned: true,
            versions,
            ..
        } => {
            let (packages, casks) = cask::split_installed(ferro, packages, kind)?;
            let some = !packages.is_empty() || !casks.is_empty();
            let mut pinned: Vec<(String, String)> = Vec::new();
            if !kind.cask {
                for package in ferro.brew_list()? {
                    let named = !some || packages.contains(&package.keg.name);
                    let version = package.pinned.filter(|_| named);
                    pinned.extend(version.map(|version| (package.keg.name, version)));
                }
            }
            if !kind.formula {
                for cask in ferro.cask_list()? {
                    let named = !some || casks.contains(&cask.token);
                    let version = cask.pinned.filter(|_| named);
                    pinned.extend(version.map(|version| (cask.token, version)));
                }
            }
            let pinned = pinned.into_iter().map(|(name, version)| match versions {
                true => format!("{name} {version}"),
                false => name,
            });
            names(&pinned.collect::<Vec<_>>(), out);
        }
        BrewCommand::List {
            packages, listed, ..
        } if listed.long && packages.is_empty() => brewask::long(ferro, listed, kind, out)?,
        BrewCommand::List {
            packages,
            versions,
            listed,
            ..
        } => list(ferro, packages, *versions, listed, kind, out)?,
        BrewCommand::Leaves {
            installed_on_request,
            installed_as_dependency,
        } => brewask::leaves(ferro, *installed_on_request, *installed_as_dependency, out)?,
        BrewCommand::Info {
            packages,
            sizes: true,
            ..
        } => brewask::sizes(ferro, packages, kind, out)?,
        BrewCommand::Info {
            packages, format, ..
        } if out.json && (format.is_some() || as_brew()) => {
            let format = format.as_deref().unwrap_or("v1");
            let index = index_or_receipts(ferro, out);
            out.json(&brewjson::info(
                ferro,
                index.as_ref(),
                packages,
                kind,
                format,
            )?);
        }
        BrewCommand::Info {
            packages,
            installed: false,
            ..
        } if packages.is_empty() && !out.json => brewask::summary(ferro, out)?,
        BrewCommand::Info { packages, .. } => {
            let names = match packages.is_empty() {
                true => installed_names(ferro, kind)?,
                false => packages.clone(),
            };
            let mut said = Vec::new();
            for (at, name) in names.iter().enumerate() {
                if at > 0 {
                    out.line("");
                }
                let (_, casks) = cask::split(ferro, std::slice::from_ref(name), kind)?;
                let Some(cask) = casks.first() else {
                    let info = ferro.brew_info(name)?;
                    let mut known = info_json(&info);
                    let here = info.installed.as_ref().filter(|_| !info.elsewhere);
                    let here = here.map(|package| ferro.brew_shadows(&package.keg.name));
                    if let Some(shadows) = here.transpose()?.filter(|all| !all.is_empty()) {
                        known["shadowed"] = json!(shadows);
                    }
                    said.push(known);
                    if !out.json {
                        show_info(ferro, &info, out)?;
                    }
                    continue;
                };
                let info = ferro.cask_info(cask)?;
                said.push(cask::info_json(&info));
                if !out.json {
                    cask::show_info(&info, out);
                }
            }
            match (out.json, packages.len()) {
                (false, _) => {}
                (true, 1) => out.json(&said[0]),
                (true, _) => out.json(&said),
            }
        }
        BrewCommand::Desc {
            packages,
            search: false,
            name: false,
            description: false,
        } => {
            descriptions(ferro, packages, kind, out)?;
        }
        BrewCommand::Desc {
            packages,
            name,
            description,
            ..
        } => {
            let at = match (name, description) {
                (true, _) => Where::Names,
                (_, true) => Where::Descriptions,
                _ => Where::Both,
            };
            brewask::described(ferro, &packages.join(" "), at, kind, out)?;
        }
        BrewCommand::Home { packages } => brewpages::home(ferro, packages, kind, out)?,
        BrewCommand::Source { packages } => brewpages::source(ferro, packages, out)?,
        BrewCommand::Docs => brewpages::docs(ferro, out),
        BrewCommand::Options { packages, .. } => {
            for name in packages {
                ferro.brew_info(name)?;
            }
            out.json_only(&json!([]));
            if !as_brew() {
                out.hint("The packages of Homebrew are compiled already: they have no options.");
            }
        }
        BrewCommand::Command { commands } => {
            for word in commands {
                let program = match brewalias::program(word) {
                    Some(program) if !is_command(word) => Some(program),
                    _ if is_command(word) && not_here(word).is_none() => {
                        std::env::current_exe().ok()
                    }
                    _ => None,
                };
                let Some(program) = program else {
                    let unknown = format!("Unknown command: brew {word}");
                    return Err(BrewError::Refused(unknown).into());
                };
                out.line(&program.display().to_string());
            }
        }
        BrewCommand::Migrate {
            packages, dry_run, ..
        } => {
            let mut renamed = Vec::new();
            for name in packages {
                renamed.extend(ferro.brew_new_name(name)?.map(|_| name.clone()));
            }
            if renamed.is_empty() {
                out.hint("They have the names that Homebrew gives them.");
                return Ok(ExitCode::SUCCESS);
            }
            let upgrade = BrewCommand::Upgrade {
                packages: renamed,
                dry_run: *dry_run,
                force: false,
                overwrite: false,
                greedy: BrewGreedy::default(),
                only: BrewOnly::default(),
                no_quit: false,
                casks: CaskArgs::default(),
            };
            return run(ferro, &upgrade, kind, out);
        }
        BrewCommand::Search { query, desc } => {
            let query = &query.join(" ");
            let (hits, casks) = match (desc, Pattern::expression(query)) {
                (true, _) => brewask::look(ferro, query, Where::Descriptions, kind)?,
                (_, Some(_)) => brewask::look(ferro, query, Where::Names, kind)?,
                _ => search(ferro, query, 50, kind)?,
            };
            if out.json {
                out.json(&hits_json(&hits, &casks));
            } else if as_brew() && !std::io::stdout().is_terminal() {
                // The names alone, as scripts read them.
                hits.iter()
                    .chain(&casks)
                    .for_each(|hit| out.line(&hit.name));
            } else {
                for hit in &hits {
                    out.line(&match state(hit) {
                        Some(state) => format!("{}  ({state})", hit_line(hit)),
                        None => hit_line(hit),
                    });
                }
                for hit in &casks {
                    out.line(&marked(hit, "cask"));
                }
                let refused = ferro.brew_refused(query, !kind.cask, !kind.formula);
                match refused {
                    Some(why) => not_offered(query, &why, out),
                    None if hits.is_empty() && casks.is_empty() => {
                        out.hint("No package of Homebrew matches.");
                        ferro.brew_misspelt(query).iter().for_each(|m| out.hint(m));
                    }
                    None => {}
                }
            }
        }
        BrewCommand::Outdated {
            packages,
            greedy,
            only,
            format,
        } => {
            let greedy = Greedy::from(greedy);
            let is_script = !packages.is_empty();
            let chosen = brewonly::chosen(ferro, only, packages, kind, out)?;
            let some = chosen.is_some() || !packages.is_empty();
            let packages = chosen.as_ref().unwrap_or(packages);
            let (named, named_casks) = cask::split_installed(ferro, packages, kind)?;
            let mut outdated = match kind.cask {
                true => Vec::new(),
                false => ferro.brew_outdated()?,
            };
            let mut casks = match kind.formula {
                true => Vec::new(),
                false => ferro.cask_outdated(greedy)?,
            };
            let named = named.iter().map(|name| ferro.brew_name(name));
            let named = named.collect::<Result<Vec<_>, _>>()?;
            let is_named = |kind: Kind, name: &str| match kind {
                Kind::Package => named.iter().any(|named| named == name),
                Kind::Cask => {
                    let mut names = named_casks.iter();
                    names.any(|named| named.rsplit('/').next() == Some(name))
                }
            };
            let of_these = some.then_some(&is_named as othertap::Wanted<'_>);
            let elsewhere = othertap::compared(ferro, kind, greedy, of_these)?;
            if some {
                outdated.retain(|o| is_named(Kind::Package, &o.name));
                casks.retain(|o| is_named(Kind::Cask, &o.name));
            }
            if out.json && (format.is_some() || as_brew()) {
                out.json(&brewjson::outdated(ferro, &outdated, &casks, &elsewhere)?);
            } else {
                let mut lasts = match kind.cask {
                    true => Vec::new(),
                    false => ferro.brew_lasts()?,
                };
                lasts.retain(|l| !some || is_named(Kind::Package, &l.name));
                let over = !lasts.is_empty() || ferro.brew_is_void();
                show_outdated(&outdated, &casks, &elsewhere, over, out);
                say_lasts(&lasts, out);
                othertap::say(&elsewhere, out);
                mirrored(ferro, out);
            }
            let none = outdated.is_empty() && casks.is_empty() && elsewhere.newer.is_empty();
            if is_script && !none {
                return Ok(ExitCode::FAILURE);
            }
        }
        BrewCommand::Deps(options) => brewask::deps(ferro, options, kind, out)?,
        BrewCommand::Fetch { packages, deps, .. } => {
            let (packages, casks) = cask::split(ferro, packages, kind)?;
            let fetched = ferro.brew_fetch(&packages, &casks, *deps, out)?;
            for one in &fetched {
                let what = format!(
                    "{} is there ({})",
                    one.version,
                    crate::output::size(one.size)
                );
                out.done(&one.name, &what);
                out.note(&format!("  {}", one.path.display()));
            }
            out.json_only(&json!({ "fetched": fetched }));
            out.hint("Kept until `ferro cleanup`: installing them downloads them no more.");
        }
        BrewCommand::Verify { packages, deps, .. } => {
            let made = ferro.brew_attest(packages, *deps, &mut |one| match (
                &one.attestation,
                &one.problem,
            ) {
                (Some(by), _) => out.done(&one.name, &format!("{}, made by {by}", one.version)),
                (None, why) => out.warning(&format!(
                    "{} {} has no attestation that holds: {}",
                    one.name,
                    one.version,
                    why.as_deref().unwrap_or("nobody knows")
                )),
            })?;
            out.json_only(&json!({ "verified": made }));
            if made.iter().any(|one| one.refused) {
                return Ok(ExitCode::FAILURE);
            }
        }
        BrewCommand::Formulae => names(&ferro.brew_index()?.names()?, out),
        BrewCommand::Casks => names(&ferro.brew_index()?.tokens()?, out),
        BrewCommand::WhichFormula {
            commands,
            how: true,
        } => {
            for command in commands {
                match brewexec::explain(ferro, command)? {
                    Some(text) => out.line(&text),
                    None => return Ok(ExitCode::FAILURE),
                }
            }
        }
        BrewCommand::CommandNotFoundInit { shell } => {
            return brewexec::not_found_init(shell.as_deref(), out);
        }
        BrewCommand::Exec { with, command } => return brewexec::exec(ferro, with, command, out),
        BrewCommand::Tab {
            packages,
            installed_on_request: asked,
            ..
        } => {
            let (packages, casks) = cask::split_installed(ferro, packages, kind)?;
            let said = match asked {
                true => "installed on request",
                false => "installed for what needs it",
            };
            for name in &packages {
                out.done(name, said_of(ferro.brew_ask_for(name, *asked)?, said));
            }
            for name in &casks {
                out.done(name, said_of(ferro.cask_ask_for(name, *asked)?, said));
            }
            let all: Vec<_> = packages.iter().chain(&casks).collect();
            out.json_only(&json!({ "packages": all, "installed_on_request": asked }));
        }
        BrewCommand::PyenvSync => brewsync::sync(ferro, &brewsync::PYENV, out)?,
        BrewCommand::NodenvSync => brewsync::sync(ferro, &brewsync::NODENV, out)?,
        BrewCommand::RbenvSync => brewsync::sync(ferro, &brewsync::RBENV, out)?,
        BrewCommand::WhichFormula { commands, .. } => {
            let index = ferro.brew_index()?;
            let mut found = Vec::new();
            let mut none = false;
            for command in commands {
                let by = index.providers(command)?;
                if by.is_empty() {
                    none = true;
                    out.hint(&format!(
                        "No package of Homebrew has the command {command}."
                    ));
                }
                found.extend(by);
            }
            names(&found, out);
            if none {
                return Ok(ExitCode::FAILURE);
            }
        }
        BrewCommand::Commands { include_aliases } => {
            let mut all = commands(*include_aliases);
            all.extend(brewalias::names());
            names(&all, out);
        }
        BrewCommand::Alias { name, edit } => {
            return brewalias::alias(ferro, name.as_deref(), *edit, is_command, out);
        }
        BrewCommand::Unalias { names } => brewalias::unalias(ferro, names)?,
        BrewCommand::Own { command, rest } => return brewalias::run(ferro, command, rest, out),
        BrewCommand::NotHere { command, .. } => {
            let why = match command.split_once(' ') {
                Some((command, option)) => option_not_here(command, option),
                None => not_here(command),
            };
            let why = why.unwrap_or("it is not known");
            let status = ferro.brew_status()?;
            let back = match (status.retired, status.homebrew) {
                (true, _) => ". Homebrew does it, once `ferro brew restore` has put it back",
                (_, true) => ". Homebrew, which is here, does it with its own `brew`",
                _ => "",
            };
            let is = match command.contains(' ') {
                true => "is not something FERRO does",
                false => "is not a command of FERRO",
            };
            let why = format!("`brew {command}` {is}; {why}{back}");
            return Err(BrewError::Refused(why).into());
        }
        BrewCommand::Missing { packages, hide } => {
            if brewask::missing(ferro, packages, hide, kind, out)? {
                return Ok(ExitCode::FAILURE);
            }
        }
        BrewCommand::Linkage(options) => {
            if brewlinkage::run(ferro, options, out)? {
                return Ok(ExitCode::FAILURE);
            }
        }
        BrewCommand::Uses(options) => brewask::uses(ferro, options, kind, out)?,
        BrewCommand::Autoremove { dry_run } => {
            let orphans = ferro.brew_orphans()?;
            let orphans: Vec<String> = orphans.into_iter().map(|p| p.keg.name).collect();
            let as_brew = as_brew() && !out.json;
            if as_brew {
                brewsay::autoremove(&orphans, *dry_run, out);
            }
            if *dry_run || orphans.is_empty() {
                if !as_brew {
                    names(&orphans, out);
                }
                if orphans.is_empty() {
                    out.hint("No unused dependency.");
                }
            } else {
                let (removed, left) = ferro.brew_autoremove()?;
                uninstalled(&removed, out);
                out.left(&left);
                if out.json {
                    let removed: Vec<Value> = removed.iter().map(package_json).collect();
                    out.json(&json!({ "uninstalled": removed, "left": left }));
                }
                if !left.is_empty() {
                    return Ok(ExitCode::FAILURE);
                }
            }
        }
        BrewCommand::Cleanup {
            packages,
            dry_run,
            prune_prefix,
            scrub,
            prune,
        } => {
            let all = packages.is_empty();
            // The names as Homebrew has its downloads: without their source.
            let short = |name: &String| name.rsplit('/').next().unwrap_or_default().to_owned();
            let named: Vec<String> = packages.iter().map(short).collect();
            let there = match as_brew() {
                // Homebrew says nothing of those that are not there.
                true => present(ferro, packages, kind)?.0,
                false => packages.clone(),
            };
            let none_there = !all && there.is_empty();
            let packages = &there;
            // Nothing is kept of the applications that were there before.
            let (packages, casks) = cask::split_installed(ferro, packages, kind)?;
            let nothing = *prune_prefix || packages.is_empty() && !casks.is_empty() || none_there;
            // `brew` says what it frees: it is weighed while it is there.
            let mut weighed = match as_brew() && !out.json && !nothing {
                true => {
                    let old = ferro.brew_cleanup_of(&packages, true)?;
                    let cellar = ferro.brew_place()?.prefix.cellar().to_path_buf();
                    let weigh = |(name, version): &(String, String)| {
                        let keg = cellar.join(name).join(version);
                        let (files, bytes) = brewsay::weight(&keg);
                        (keg, files, bytes)
                    };
                    old.iter().map(weigh).collect()
                }
                false => Vec::new(),
            };
            let removed = match nothing {
                true => Vec::new(),
                false => ferro.brew_cleanup_of(&packages, *dry_run)?,
            };
            let halves = match all && !nothing {
                true => {
                    if as_brew() && !out.json {
                        let found = ferro.brew_clear(true)?.into_iter();
                        weighed.extend(found.map(|path| {
                            let (files, bytes) = brewsay::weight(&path);
                            (path, files, bytes)
                        }));
                    }
                    ferro.brew_clear(*dry_run)?
                }
                false => Vec::new(),
            };
            let pruned = match all {
                true => ferro.brew_prune(*dry_run)?,
                false => Vec::new(),
            };
            let downloads = match prune_prefix {
                true => Vec::new(),
                false => {
                    let only = (!all).then_some(&*named);
                    ferro.brew_clear_downloads(*scrub, *prune, only, *dry_run)?
                }
            };
            // Its own as well: who asks for this wants the room.
            let own = match all && !prune_prefix && (*scrub || *prune == Some(0)) {
                true => Some(ferro.cleanup(*prune == Some(0), *dry_run)?),
                false => None,
            };
            if !out.json {
                brewsay::pruned(ferro, &pruned, *dry_run, out)?;
            }
            if as_brew() && !out.json {
                weighed.extend(downloads.iter().map(|one| (one.path.clone(), 1, one.bytes)));
                let own = own.iter().filter(|own| own.cache_files > 0);
                weighed.extend(own.map(|own| (ferro.paths().cache(), own.cache_files, own.bytes)));
            }
            if out.json {
                let said = json!({
                    "removed": removed,
                    "left_halfway": halves,
                    "downloads": downloads,
                    "own_cache": own,
                    "pruned": pruned,
                    "dry_run": dry_run,
                });
                out.json(&said);
            } else if !weighed.is_empty() {
                brewsay::cleanup(&weighed, *dry_run, out);
            } else {
                for (name, version) in &removed {
                    let verb = if *dry_run { "would go" } else { "removed" };
                    out.line(&format!("{name} {version}  {verb}"));
                }
                for path in &halves {
                    let verb = if *dry_run { "would go" } else { "removed" };
                    let path = path.display();
                    out.line(&format!("{path}  {verb}: Homebrew left it halfway"));
                }
                if !downloads.is_empty() {
                    let count = brewsay::counted(downloads.len(), "download", "downloads");
                    let bytes = downloads.iter().map(|one| one.bytes).sum();
                    let verb = if *dry_run { "would go" } else { "removed" };
                    let bytes = size(bytes);
                    out.line(&format!("Homebrew's cache: {count} {verb}, {bytes}"));
                }
                if let Some(own) = &own {
                    out.cleanup(own, *dry_run);
                }
                let nothing = removed.is_empty() && pruned.is_empty() && halves.is_empty();
                if nothing && downloads.is_empty() && own.is_none() {
                    out.hint(match prune_prefix {
                        true => "No link leads nowhere.",
                        false => "No previous version is left.",
                    });
                }
            }
        }
        BrewCommand::Switch { package, version } => {
            let package = ferro.brew_switch(package, version)?;
            told(&package, "is the version in use", out);
            if out.json {
                out.json(&package_json(&package));
            }
        }
        BrewCommand::Pin { packages } => {
            pin(ferro, packages, kind, true, out)?;
        }
        BrewCommand::Unpin { packages } => {
            pin(ferro, packages, kind, false, out)?;
        }
        BrewCommand::Link {
            packages,
            overwrite,
            dry_run: true,
            ..
        } => brewask::linking(ferro, packages, Some(*overwrite), out)?,
        BrewCommand::Unlink {
            packages,
            dry_run: true,
        } => brewask::linking(ferro, packages, None, out)?,
        BrewCommand::Link {
            packages,
            overwrite,
            force,
            ..
        } => {
            let mut linked = Vec::new();
            for name in packages {
                match ferro.brew_not_linked(name, *force)? {
                    Some(why) => out.warning(&why),
                    None => linked.push(name.clone()),
                }
            }
            let link = |name: &str| {
                let others = ferro.brew_unlinked_for(name)?;
                let linked = ferro.brew_link(name, true, *overwrite);
                if linked.is_ok() {
                    for other in &others {
                        out.done(other, "unlinked");
                    }
                }
                if let Err(Error::Homebrew(error)) = &linked
                    && let (BrewError::Occupied { name, .. }, false) = (&**error, *overwrite)
                {
                    out.advise(&format!(
                        "`ferro brew link --overwrite {name}` replaces what is in the way; \
                         `--dry-run` with it shows what."
                    ));
                }
                linked
            };
            each(&linked, link, "linked", out)?;
        }
        BrewCommand::Unlink { packages, .. } => {
            let unlink = |name: &str| ferro.brew_link(name, false, false);
            each(packages, unlink, "unlinked", out)?;
        }
        BrewCommand::Postinstall { packages } => {
            let mut done = Vec::new();
            for package in packages {
                let messages = ferro.brew_postinstall(package)?;
                for message in &messages {
                    out.line(message);
                }
                out.done(package, "done again");
                done.push(json!({ "name": package, "messages": messages }));
            }
            if out.json {
                out.json(&done);
            }
        }
        BrewCommand::Services { command } => {
            return brewservices::run(ferro, command.as_ref(), out);
        }
        BrewCommand::Prefix { unbrewed: true, .. } => brewask::unbrewed(ferro, out)?,
        BrewCommand::Prefix {
            packages,
            installed,
            ..
        } => {
            let prefix = ferro.brew_place()?.prefix;
            if *installed {
                for name in packages {
                    if ferro.brew_installed(name)?.is_none() {
                        return Err(BrewError::NotInstalled { name: name.clone() }.into());
                    }
                }
            }
            let opt = |name: &String| Ok(prefix.opt(&ferro.brew_name(name)?));
            let of_some = packages.iter().map(opt).collect::<Result<_, Error>>()?;
            paths(prefix.root(), of_some, out);
        }
        BrewCommand::Cellar { packages } => {
            let prefix = ferro.brew_place()?.prefix;
            let rack = |name: &String| Ok(prefix.rack(&ferro.brew_name(name)?));
            let of_some = packages.iter().map(rack).collect::<Result<_, Error>>()?;
            paths(prefix.cellar(), of_some, out);
        }
        BrewCommand::Caskroom { applications } => {
            let caskroom = ferro.brew_place()?.prefix.root().join("Caskroom");
            let token = |name: &String| match ferro_core::full_name(name) {
                Some((_, token)) => caskroom.join(token),
                None => caskroom.join(name),
            };
            let of_some = applications.iter().map(token);
            paths(&caskroom, of_some.collect(), out);
        }
        BrewCommand::Cache { packages } if packages.is_empty() => {
            path(&ferro.paths().cache(), out);
        }
        BrewCommand::Cache { packages } => {
            let (packages, casks) = cask::split(ferro, packages, kind)?;
            let mut paths = Vec::new();
            for (names, is_cask) in [(&packages, false), (&casks, true)] {
                for name in names {
                    paths.push(ferro.brew_cached(name, is_cask)?);
                }
            }
            self::paths(&ferro.paths().cache(), paths, out);
        }
        BrewCommand::Analytics { state } => match state.as_deref() {
            Some("on") => {
                return Err(BrewError::Refused(
                    "FERRO has no analytics: it sends nothing to anyone".to_owned(),
                )
                .into());
            }
            _ => out.note("FERRO sends nothing to anyone."),
        },
        BrewCommand::Repository { tap, taps } => {
            let status = ferro.brew_status()?;
            let root = status.place.prefix.root().to_path_buf();
            let repository = status.survey.repository.unwrap_or(root);
            match tap {
                Some(tap) => path(&brewtaps::place(&repository, tap)?, out),
                None if *taps => path(&repository.join("Library/Taps"), out),
                None => path(&repository, out),
            }
        }
        BrewCommand::Version => {
            let index = ferro.brew_index()?;
            let homebrew = index.homebrew_version();
            if out.json {
                out.json(&json!({ "homebrew": homebrew, "ferro": ferro_core::VERSION }));
            } else {
                out.line(&format!(
                    "Homebrew {homebrew} (its packages, by FERRO {})",
                    ferro_core::VERSION
                ));
            }
        }
        BrewCommand::Tap {
            name: Some(name),
            address,
        } => brewtaps::tap(ferro, name, address.as_deref(), out)?,
        BrewCommand::Tap { .. } => names(&ferro.brew_taps()?, out),
        BrewCommand::Untap { names, force } => brewtaps::untap(ferro, names, *force, out)?,
        BrewCommand::TapInfo { names, .. } => brewtaps::info(ferro, names, out)?,
        BrewCommand::Trust { names, kind } => brewtaps::trust(*kind, names, out)?,
        BrewCommand::Untrust { names, kind } => brewtaps::untrust(ferro, *kind, names, out)?,
        BrewCommand::Shellenv { shell } => {
            let shell = shell.clone().or_else(|| {
                let shell = std::env::var("SHELL").ok()?;
                shell.rsplit('/').next().map(str::to_owned)
            });
            let text = ferro.brew_shellenv(&shell.unwrap_or_default())?;
            if out.json {
                out.json(&json!({ "shellenv": text }));
            }
            out.line(text.trim_end());
        }
        BrewCommand::Setup { yes } => return setup(ferro, *yes, out),
        BrewCommand::Retire { yes } => return retire(ferro, *yes, out),
        BrewCommand::Restore => {
            let restored = ferro.brew_restore()?;
            if out.json {
                out.json(&json!({ "restored": restored }));
            } else {
                out.done("homebrew", "is back as it was; the packages did not move");
            }
        }
    }
    Ok(ExitCode::SUCCESS)
}

/// What was asked with a removal.
#[derive(Clone, Copy, Debug, Default)]
pub struct Removal {
    pub ignore_dependencies: bool,
    pub force: bool,
    pub zap: bool,
    pub yes: bool,
}

/// Has accepted, before anything is removed, what removing the applications among `names`
/// runs; `None`: it was not.
pub fn agree_removal(
    ferro: &mut Ferro,
    names: &[String],
    kind: &BrewKind,
    removal: Removal,
    out: &Output,
) -> Result<Option<Accepted>, Error> {
    put_right(ferro, false, out)?;
    let (_, casks) = to_remove(ferro, names, kind, removal)?;
    cask::agree_removal(ferro, &casks, removal, out)
}

/// The commands `ferro brew` has, by name.
fn commands(aliases: bool) -> Vec<String> {
    let mut all = <crate::args::Cli as clap::CommandFactory>::command();
    let brew = all.find_subcommand_mut("brew");
    let brew = brew.into_iter().flat_map(|brew| brew.get_subcommands());
    let shown = brew.filter(|command| !command.is_hide_set());
    let mut names = Vec::new();
    for command in shown {
        names.push(command.get_name().to_owned());
        let others = command.get_all_aliases().filter(|_| aliases);
        names.extend(others.map(str::to_owned));
    }
    names.sort();
    names
}

/// Says what [`remove`] would take away, or why it would be refused, and changes nothing.
pub fn show_removal(
    ferro: &mut Ferro,
    names: &[String],
    kind: &BrewKind,
    removal: Removal,
    out: &Output,
) -> Result<(), Error> {
    put_right(ferro, true, out)?;
    let (packages, casks) = to_remove(ferro, names, kind, removal)?;
    let mut plan = cask::show_removal(ferro, &casks, removal, out)?;
    for package in ferro.brew_removal(&packages, removal.ignore_dependencies)? {
        let (name, version) = (package.full_name(), package.keg.version.to_string());
        let mut versions = package.others.clone();
        versions.push(version.clone());
        out.note(&format!("  {name} {}", versions.join(", ")));
        plan.push(json!({ "name": name, "version": version, "versions": versions }));
    }
    would_go(plan, out);
    Ok(())
}

/// The end of what a dry run of a removal says.
pub fn would_go(plan: Vec<Value>, out: &Output) {
    if out.json {
        out.json(&json!({ "dry_run": true, "plan": plan, "uninstalled": [] }));
        return;
    }
    out.note(&match plan.len() {
        1 => "Dry run: this would be removed, nothing was changed.".to_owned(),
        count => format!("Dry run: these {count} would be removed, nothing was changed."),
    });
}

/// Those of `names` that are installed, and those that are not.
fn present(
    ferro: &Ferro,
    names: &[String],
    kind: &BrewKind,
) -> Result<(Vec<String>, Vec<String>), Error> {
    let (mut there, mut absent) = (Vec::new(), Vec::new());
    for name in names {
        let is_package = !kind.cask && ferro.brew_installed(name)?.is_some();
        let is_there = is_package || !kind.formula && ferro.cask_installed(name)?.is_some();
        if is_there { &mut there } else { &mut absent }.push(name.clone());
    }
    Ok((there, absent))
}

fn are_absent(names: &[String]) -> Error {
    let error = match names {
        [name] => BrewError::NotInstalled { name: name.clone() },
        names => {
            let each = names.iter().map(|name| format!("{name} is not installed"));
            BrewError::Refused(each.collect::<Vec<_>>().join("\n"))
        }
    };
    error.into()
}

/// The packages and the applications among `names`; with `--force`, only those that are here.
fn to_remove(
    ferro: &Ferro,
    names: &[String],
    kind: &BrewKind,
    removal: Removal,
) -> Result<(Vec<String>, Vec<String>), Error> {
    let (mut packages, casks) = cask::split_installed(ferro, names, kind)?;
    if removal.force {
        let there = ferro.brew_place()?.prefix;
        packages.retain(|name| {
            let name = ferro.brew_name(name);
            name.is_ok_and(|name| there.installed(&name).is_some())
        });
    } else {
        not_pinned(ferro, &packages, &casks)?;
    }
    Ok((packages, casks))
}

/// Whoever pinned a package wants it as it is: nothing is removed when one of them is.
fn not_pinned(ferro: &Ferro, packages: &[String], casks: &[String]) -> Result<(), Error> {
    let mut held = Vec::new();
    for name in packages {
        let here = ferro.brew_installed(name)?;
        held.extend(here.and_then(|here| Some((here.keg.name, here.pinned?))));
    }
    for name in casks {
        let here = ferro.cask_installed(name)?;
        held.extend(here.and_then(|here| Some((here.token, here.pinned?))));
    }
    if held.is_empty() {
        return Ok(());
    }
    let each = held.iter().map(|(name, version)| match as_brew() {
        true => format!("{name} is pinned. You must unpin it to uninstall."),
        false => format!("{name} is kept at version {version}"),
    });
    let mut said = each
        .collect::<Vec<_>>()
        .join(if as_brew() { "\n" } else { ", " });
    if !as_brew() {
        let names: Vec<&str> = held.iter().map(|(name, _)| name.as_str()).collect();
        let names = names.join(" ");
        said = format!("{said}: `ferro unpin {names}` first");
    }
    Err(BrewError::Refused(said).into())
}

/// What came with packages that are gone, and that nothing needs any more: it goes too under the
/// name of `brew`, as Homebrew does; otherwise it is told.
fn orphans_go(ferro: &mut Ferro, out: &Output) -> Result<(), Error> {
    let orphans = ferro.brew_orphans()?;
    let orphans: Vec<String> = orphans.into_iter().map(|p| p.keg.name).collect();
    if orphans.is_empty() || out.json {
        return Ok(());
    }
    if !as_brew() {
        let (are, them) = match orphans.len() {
            1 => ("package is", "it"),
            _ => ("packages are", "them"),
        };
        out.hint(&format!(
            "{} {are} needed by nothing any more: `ferro autoremove` removes {them}.",
            orphans.len()
        ));
        return Ok(());
    }
    if ferro.brew_autoremoves() {
        brewsay::autoremove(&orphans, false, out);
        let (removed, left) = ferro.brew_autoremove()?;
        uninstalled(&removed, out);
        out.left(&left);
    }
    Ok(())
}

/// Why something is not removed, in the words of `brew` under its name: programs that call it
/// read there who needs it.
fn still_needed(ferro: &Ferro, named: &[String], error: Error) -> Error {
    let Error::BrewNeeded { name, needed_by } = &error else {
        return error;
    };
    if !as_brew() {
        return error;
    }
    let keg = ferro.brew_place().ok();
    let keg = keg.and_then(|place| place.prefix.installed(name));
    let what = keg.map_or_else(|| name.clone(), |p| p.keg.path.display().to_string());
    BrewError::Refused(brewsay::needed(&what, named, needed_by)).into()
}

/// Removes packages and applications, of which `accepted` was.
pub fn remove(
    ferro: &mut Ferro,
    names: &[String],
    kind: &BrewKind,
    removal: Removal,
    accepted: Accepted,
    out: &Output,
) -> Result<(), Error> {
    let (packages, casks) = to_remove(ferro, names, kind, removal)?;
    let mut removed = Vec::new();
    if !casks.is_empty() {
        let casks = cask::uninstall(ferro, &casks, removal, accepted, out)?;
        removed.extend(casks.iter().map(|c| json!(c)));
    }
    if !packages.is_empty() {
        let force = removal.ignore_dependencies;
        removed.extend(uninstall(ferro, &packages, force, out)?);
    }
    if out.json {
        out.json(&json!({ "uninstalled": removed }));
    } else {
        out.summary(removed.len(), "removed");
    }
    if !packages.is_empty() || !casks.is_empty() {
        orphans_go(ferro, out)?;
    }
    Ok(())
}

/// What was asked with an installation.
#[derive(Clone, Debug, Default)]
pub struct Asked {
    /// An application whose place is taken comes all the same.
    pub force: bool,
    /// The files in the way of the links of a package leave their place.
    pub overwrite: bool,
    pub dry_run: bool,
    pub yes: bool,
    /// What Homebrew last compiled for Intel Macs too.
    pub last_intel: bool,
    pub greedy: Greedy,
    /// What the packages need, and not them.
    pub only_dependencies: bool,
    /// As what another one needs.
    pub as_dependency: bool,
    /// Without the links of those that are named.
    pub skip_link: bool,
    /// Without what finishes their installation.
    pub skip_steps: bool,
    pub require_sha: bool,
    pub adopt: bool,
    /// Without closing the applications that are open.
    pub leave_open: bool,
    /// With or without the commands of applications, whatever Homebrew was told.
    pub binaries: bool,
    pub no_binaries: bool,
    /// The directories and the languages chosen for applications.
    pub places: Vec<(String, String)>,
    /// What was accepted before anything was done, when there are several things to do.
    pub agreed: Option<Agreed>,
}

impl From<&BrewGreedy> for Greedy {
    fn from(asked: &BrewGreedy) -> Greedy {
        Greedy {
            latest: asked.greedy || asked.greedy_latest,
            auto_updates: asked.greedy || asked.greedy_auto_updates,
        }
    }
}

/// What was accepted, by application.
pub type Accepted = Vec<(String, Consent)>;

/// What was accepted of all that a command is to do. Each part is planned again when its turn
/// comes, and does not ask again.
#[derive(Clone, Debug, Default)]
pub struct Agreed {
    /// Those that were last compiled for Intel Macs, shown with all that comes with them.
    lasts: Vec<String>,
    /// The applications whose commands were accepted, and these commands: programs of their
    /// vendors, and what only an administrator can do.
    pub vendors: Accepted,
    /// The applications stay as they are: it was not accepted.
    pub declined: bool,
    /// The same for these alone: the applications of a Brewfile are asked about one by one.
    pub refused: Vec<String>,
    /// Those whose commands were refused together, each time.
    pub kept_out: Vec<Vec<String>>,
    /// Those of a Brewfile that could not be installed, and why.
    pub failed: Vec<BundleGap>,
}

/// Has accepted, before anything is done, all that has to be: of `packages`, and of the
/// applications `casks`; `None`: there is nothing to do of these.
pub fn agree(
    ferro: &Ferro,
    packages: Option<&[String]>,
    casks: Option<&[String]>,
    mode: Mode,
    asked: &Asked,
    out: &Output,
) -> Result<Agreed, Error> {
    let mut agreed = Agreed::default();
    if let Some(packages) = packages {
        let plan = planned(ferro, packages, mode, asked)?;
        let lasts = ferro_core::lasts(&plan).into_iter();
        agreed.lasts = lasts.map(|formula| formula.name.clone()).collect();
        if !asked.dry_run && !agreed.lasts.is_empty() {
            show_plan(ferro, &plan, None, out)?;
            accept_lasts(&plan, asked, out)?;
        }
    }
    if let Some(casks) = casks {
        let plan = cask::planned(ferro, casks, mode, &cask::options(asked, out))?;
        if !asked.dry_run && !asked.yes {
            cask::agree(ferro, &plan, mode, &mut agreed, out)?;
        }
    }
    Ok(agreed)
}

impl Asked {
    /// Whether what `plan` brings of the last ones was shown and accepted already.
    fn has_agreed(&self, plan: &Plan) -> bool {
        let agreed = self.agreed.as_ref().filter(|a| !a.lasts.is_empty());
        let mut lasts = ferro_core::lasts(plan).into_iter();
        !self.dry_run
            && agreed.is_some_and(|agreed| lasts.all(|last| agreed.lasts.contains(&last.name)))
    }

    fn of(casks: &CaskArgs) -> Asked {
        Asked {
            yes: casks.yes,
            adopt: casks.adopt,
            require_sha: casks.require_sha,
            binaries: casks.binaries,
            no_binaries: casks.no_binaries,
            places: casks.chosen(),
            ..Asked::default()
        }
    }
}

/// Installs again as Homebrew does: at the version of today, and none that is pinned.
fn reinstall_as_brew(
    ferro: &mut Ferro,
    names: &[String],
    kind: &BrewKind,
    asked: &Asked,
    out: &mut Output,
) -> Result<ExitCode, Error> {
    ferro.brew_put_right()?;
    ferro.brew_reinstall_latest();
    let (_, casks) = cask::split_installed(ferro, names, kind)?;
    let mut free = Vec::new();
    let mut pinned = false;
    for name in names {
        let version = match casks.contains(name) {
            true => ferro.cask_installed(name)?.and_then(|cask| cask.pinned),
            false => ferro.brew_installed(name)?.and_then(|here| here.pinned),
        };
        if version.is_some() {
            pinned = true;
            // As a failure of one that does not keep the others from it.
            out.error(&BrewError::Refused(format!(
                "{name} is pinned: `brew unpin {name}` lets it be installed again"
            )));
        } else {
            free.push(name.clone());
        }
    }
    if !free.is_empty() || !pinned {
        install(ferro, &free, Mode::Reinstall, kind, asked, out)?;
    }
    Ok(match pinned {
        true => ExitCode::FAILURE,
        false => ExitCode::SUCCESS,
    })
}

/// Before a plan is made: what an interruption left is put back in order, unless nothing is
/// to change, and it is only told.
fn put_right(ferro: &mut Ferro, dry_run: bool, out: &Output) -> Result<(), Error> {
    if !dry_run {
        return ferro.brew_put_right();
    }
    if ferro.brew_is_interrupted()? {
        out.warning(
            "an operation was interrupted, or is under way: what is shown is without it, and \
             the next command that changes something puts it right first",
        );
    }
    Ok(())
}

/// What it comes to, with what Homebrew last compiled for Intel Macs when that is asked for.
pub fn planned(ferro: &Ferro, names: &[String], mode: Mode, asked: &Asked) -> Result<Plan, Error> {
    if asked.only_dependencies {
        let mut needed: Vec<String> = Vec::new();
        for name in names {
            needed.extend(ferro.brew_needs_of(name)?.direct);
        }
        let mut seen = std::collections::HashSet::new();
        // One that is named is not installed for another one either.
        let named = names.iter().map(|name| ferro.brew_name(name));
        seen.extend(named.collect::<Result<Vec<_>, _>>()?);
        needed.retain(|name| seen.insert(name.clone()));
        return ferro.brew_plan_as_needed(&needed);
    }
    let mut plan = match (asked.last_intel, asked.as_dependency) {
        _ if asked.skip_link => ferro.brew_plan_unlinked(names, mode, asked.as_dependency)?,
        (true, _) => ferro.brew_plan_last(names, mode)?,
        (_, true) => ferro.brew_plan_as_needed(names)?,
        _ => ferro.brew_plan(names, mode)?,
    };
    if asked.skip_steps {
        // Not those that they need: theirs are run, as with Homebrew.
        for name in names {
            plan.steps_later.push(ferro.brew_name(name)?);
        }
        let has = |name: &String| {
            let mut steps = plan.steps.iter().map(|step| &step.formula);
            steps.any(|formula| formula.name == *name && !formula.steps.is_empty())
        };
        plan.steps_later = plan
            .steps_later
            .iter()
            .filter(|name| has(name))
            .cloned()
            .collect();
    }
    Ok(plan)
}

/// Says what of a plan was last compiled for Intel Macs, and has it accepted, whoever asked
/// for it: what comes with it is not known before.
fn accept_lasts(plan: &Plan, asked: &Asked, out: &Output) -> Result<(), Error> {
    let lasts = ferro_core::lasts(plan);
    let Some(day) = lasts.first().and_then(|formula| formula.last.as_ref()) else {
        return Ok(());
    };
    let are = match (lasts.len(), plan.steps.len()) {
        (1, 1) => "It is the last one".to_owned(),
        (1, all) => format!("1 of these {all} packages is the last one"),
        (some, all) if some == all => format!("These {all} packages are the last ones"),
        (some, all) => format!("{some} of these {all} packages are the last ones"),
    };
    let (get, them) = match lasts.len() {
        1 => ("it gets", "it"),
        _ => ("they get", "them"),
    };
    out.warning(&format!(
        "{are} Homebrew compiled for Intel Macs, as of {day}: {get} no corrections any more, \
         not even of security. Once installed, `ferro audit --vulnerabilities` says what is \
         known against {them}"
    ));
    out.note(
        "Each file comes from Homebrew, and is checked by the SHA-256 its formula gave that day. \
         FERRO made this list from these formulas: it is not signed by Homebrew.",
    );
    if asked.dry_run || asked.yes || out.ask("Install all the same?") {
        return Ok(());
    }
    Err(BrewError::Refused(
        "nothing was installed: what was last compiled for Intel Macs is to be accepted (`--yes` \
         accepts)"
            .to_owned(),
    )
    .into())
}

/// Takes out of what is to be installed what is there already and has a newer version, whose
/// user told Homebrew not to upgrade it so (`HOMEBREW_NO_INSTALL_UPGRADE`).
fn stay_as_they_are(
    ferro: &mut Ferro,
    packages: &mut Vec<String>,
    casks: &mut Vec<String>,
    dry_run: bool,
    out: &Output,
) -> Result<(), Error> {
    let program = if as_brew() { "brew" } else { "ferro brew" };
    let told = |name: &str, here: &str, next: &str| {
        out.line(&format!("{name} {here} is already installed"));
        out.hint(&format!("To upgrade to {next}: `{program} upgrade {name}`"));
    };
    let mut staying = Vec::new();
    for old in ferro.brew_outdated()? {
        let is_it = |name: &String| ferro.brew_name(name).is_ok_and(|name| name == old.name);
        if packages.extract_if(.., |name| is_it(name)).count() > 0 {
            told(&old.name, &old.installed, &old.available);
            staying.push(old.name);
        }
    }
    for old in ferro.cask_outdated(Greedy::default())? {
        let is_it = |name: &String| name.rsplit('/').next() == Some(&old.name);
        if casks.extract_if(.., |name| is_it(name)).count() > 0 {
            told(&old.name, &old.installed, &old.available);
        }
    }
    if !dry_run {
        for name in &staying {
            ferro.brew_ask_for(name, true)?;
        }
    }
    Ok(())
}

/// Installs, installs again or upgrades, and shows it.
pub fn install(
    ferro: &mut Ferro,
    names: &[String],
    mode: Mode,
    kind: &BrewKind,
    asked: &Asked,
    out: &mut Output,
) -> Result<(), Error> {
    // The packages of FERRO's own registries may have been first.
    out.go_on()?;
    put_right(ferro, asked.dry_run, out)?;
    let all = names.is_empty();
    // A name that only a source the user added has.
    let names = &match mode {
        Mode::Upgrade => names.to_vec(),
        _ => ferro.brew_in_full(names)?,
    };
    let (mut packages, mut casks) = match mode {
        Mode::Upgrade => cask::split_installed(ferro, names, kind)?,
        _ => cask::split(ferro, names, kind)?,
    };
    if mode == Mode::Install && !asked.only_dependencies && !ferro.brew_install_upgrades() {
        stay_as_they_are(ferro, &mut packages, &mut casks, asked.dry_run, out)?;
        if packages.is_empty() && casks.is_empty() {
            out.json_only(&plan_json(&Plan::default(), &[]));
            return Ok(());
        }
    }
    if let (true, Some(token)) = (asked.only_dependencies, casks.first()) {
        return Err(BrewError::Refused(format!(
            "`--only-dependencies` is for packages, and {token} is an application: `ferro brew \
             deps {token}` names what it needs"
        ))
        .into());
    }
    let mut said = json!({});
    let any = !packages.is_empty() || (all && !kind.cask);
    let elsewhere = match mode == Mode::Upgrade && !all {
        true => othertap::of_named(ferro, &packages, &casks, asked.greedy, out)?,
        false => Elsewhere::default(),
    };
    let all_casks = casks.is_empty();
    let more = !all_casks || (all && !kind.formula && !ferro.cask_list()?.is_empty());
    if more {
        out.then(match all_casks {
            true => vec!["the applications".to_owned()],
            false => casks.clone(),
        });
    }
    // Once the packages are there, it is too late to have nothing changed.
    let agreed = match any && more && asked.agreed.is_none() {
        // What cannot be known of the applications does not keep the packages back.
        true if all => agree(ferro, None, Some(&casks), mode, asked, out).ok(),
        true => Some(agree(
            ferro,
            Some(&packages),
            Some(&casks),
            mode,
            asked,
            out,
        )?),
        false => asked.agreed.clone(),
    };
    let asked = &Asked {
        agreed,
        ..asked.clone()
    };
    if any {
        let plan = planned(ferro, &packages, mode, asked)?;
        if !asked.has_agreed(&plan) {
            show_plan(ferro, &plan, asked.dry_run.then_some(mode), out)?;
            accept_lasts(&plan, asked, out)?;
        }
        let done = if asked.dry_run {
            Vec::new()
        } else {
            out.stoppable(step_names(&plan), |out| {
                ferro.brew_install(&plan, asked.overwrite, out)
            })?
        };
        out.unfinished(done.iter().filter(|package| package.unfinished));
        if !asked.dry_run && !out.json {
            let nothing = done.is_empty() && mode == Mode::Upgrade;
            // The applications come after: what is said of all must be true of them too.
            let next = match nothing && (!casks.is_empty() || (all && !kind.formula)) {
                true => {
                    let options = CaskOptions {
                        greedy: asked.greedy,
                        ..CaskOptions::default()
                    };
                    // An error is told when they are upgraded.
                    ferro.cask_plan(&casks, mode, &options).unwrap_or_default()
                }
                false => CaskPlan::default(),
            };
            // The same words as `ferro outdated`.
            let over = nothing
                && match all {
                    // A warning told of those that stay as they are.
                    true => !plan.warnings.is_empty() || gets_nothing_newer(ferro),
                    false => {
                        let lasts = ferro.brew_lasts()?;
                        let is_last = |name: &String| lasts.iter().any(|last| last.name == *name);
                        let last = plan.already.iter().any(|(name, _)| is_last(name));
                        last || !plan.over.is_empty() || !next.over.is_empty()
                    }
                };
            if next.steps.is_empty() {
                let nothing = match over {
                    true => NOTHING_NEWER,
                    false => othertap::up_to_date(ferro, &packages),
                };
                show_done(&done, mode, nothing, out);
            }
            show_path(ferro, &done, out)?;
            if !plan.steps_later.is_empty() && !done.is_empty() {
                let program = if as_brew() { "brew" } else { "ferro brew" };
                out.hint(&format!(
                    "Their installation is not finished, as asked. To do it: `{program} \
                     postinstall {}`",
                    plan.steps_later.join(" ")
                ));
            }
            if asked.skip_link && !done.is_empty() {
                let program = if as_brew() { "brew" } else { "ferro brew" };
                out.hint(&format!(
                    "Their commands are not linked, as asked. To do it: `{program} link {}`",
                    packages.join(" ")
                ));
            }
        }
        said = plan_json(&plan, &done);
    }
    if more {
        out.go_on()?;
        said["casks"] = cask::install(ferro, &casks, mode, asked, !any, out)?;
    }
    othertap::say(&elsewhere, out);
    if out.json {
        out.json(&said);
    }
    Ok(())
}

/// The packages, then the applications, that `query` finds.
pub fn search(
    ferro: &Ferro,
    query: &str,
    limit: usize,
    kind: &BrewKind,
) -> Result<(Vec<Hit>, Vec<Hit>), Error> {
    let packages = match kind.cask {
        true => Vec::new(),
        false => ferro.brew_search(query, limit)?,
    };
    let casks = match kind.formula {
        true => Vec::new(),
        false => ferro.cask_search(query, limit)?,
    };
    Ok((packages, casks))
}

/// The state of a package that still installs, but will not for long.
fn state(hit: &Hit) -> Option<&'static str> {
    if hit.last.is_some() {
        return Some("the last one for Intel Macs");
    }
    // The others are not found.
    hit.retired.as_ref().map(|_| "deprecated")
}

/// A result of a search, and where it is from.
pub fn marked(hit: &Hit, from: &str) -> String {
    match state(hit) {
        Some(state) => format!("{}  ({from}, {state})", hit_line(hit)),
        None => format!("{}  ({from})", hit_line(hit)),
    }
}

/// Why the package that has exactly the name looked for is not among the results.
pub fn not_offered(query: &str, why: &str, out: &Output) {
    let name = query.trim().to_lowercase();
    out.warning(&format!("{name} is not offered: {why}"));
}

pub fn hits_json(packages: &[Hit], casks: &[Hit]) -> Vec<Value> {
    let casks = casks.iter().map(|hit| {
        let mut hit = hit_json(hit);
        hit["kind"] = "cask".into();
        hit
    });
    packages.iter().map(hit_json).chain(casks).collect()
}

/// How to run the commands just installed, when the shell does not find them.
fn show_path(ferro: &Ferro, done: &[BrewDone], out: &Output) -> Result<(), Error> {
    if ferro.brew_hidden(done)? {
        out.hint(
            "To run them by their name, put `eval \"$(ferro brew shellenv)\"` in the file of \
             your shell (fish: `ferro brew shellenv fish | source`).",
        );
    }
    for package in done.iter().filter(|package| package.on_request) {
        for shadow in ferro.brew_shadows(&package.name)? {
            out.hint(&format!("{shadow}. {}.", instead(&shadow)));
        }
    }
    Ok(())
}

/// How to have the commands of the package run.
fn instead(shadow: &BrewShadow) -> String {
    match shadow.version {
        Some(_) => {
            let program = if as_brew() { "brew" } else { "ferro brew" };
            format!("To switch: `{program} link {}`", shadow.package)
        }
        None => format!(
            "For the shell to find these first, put {} ahead of {} on the PATH",
            shadow.own.display(),
            shadow.directory.display()
        ),
    }
}

pub fn uninstall(
    ferro: &mut Ferro,
    packages: &[String],
    force: bool,
    out: &Output,
) -> Result<Vec<Value>, Error> {
    let removed = ferro.brew_uninstall(packages, force)?;
    uninstalled(&removed, out);
    Ok(removed.iter().map(package_json).collect())
}

fn uninstalled(removed: &[Installed], out: &Output) {
    for package in removed {
        let done = format!("{} uninstalled", package.keg.version);
        out.done(&package.keg.name, &done);
    }
}

/// The packages of a plan, as they are said to be done or not.
pub fn step_names(plan: &Plan) -> Vec<String> {
    let packages = plan.steps.iter().map(|step| &step.formula);
    packages
        .map(|f| format!("{} {}", f.name, f.version))
        .collect()
}

/// Says that something stays as it is. Under the name of `brew`, not where the programs that
/// call it look: they take whatever is printed there for a change.
pub fn unchanged(out: &Output, text: &str) {
    match as_brew() {
        true => out.hint(text),
        false => out.note(text),
    }
}

/// `dry`: nothing is done, and this is what would be.
pub fn show_plan(ferro: &Ferro, plan: &Plan, dry: Option<Mode>, out: &Output) -> Result<(), Error> {
    for (name, version) in &plan.already {
        if !plan.over.contains(name) {
            unchanged(out, &format!("  {name} {version} is already installed"));
        }
    }
    for warning in &plan.warnings {
        out.warning(warning);
    }
    if plan.steps.is_empty() {
        return Ok(());
    }
    if let Some(mode) = dry.filter(|_| as_brew()) {
        let asked = brewsay::rows(plan, true);
        brewsay::would(mode, ("formula", "formulae"), &asked, out);
        brewsay::would_for_others(&asked, &brewsay::rows(plan, false), out);
        return Ok(());
    }
    if as_brew() {
        let asked = brewsay::rows(plan, true);
        brewsay::would_for_others(&asked, &brewsay::rows(plan, false), out);
        let names: Vec<&str> = plan.steps.iter().map(|s| &*s.formula.name).collect();
        brewsay::fetching(&names, out);
        return Ok(());
    }
    for step in &plan.steps {
        let formula = &step.formula;
        let from = match (formula.last.is_some(), step.theirs()) {
            (true, _) => "homebrew, the last one for Intel Macs",
            (_, Some(theirs)) => &theirs.file.tap,
            _ => "homebrew",
        };
        let mut line = format!("  {} {} ({from})", formula.name, formula.version);
        if !step.on_request {
            line.push_str(", dependency");
        }
        if let Some(old) = &step.replaces {
            line.push_str(&format!(", replaces {old}"));
        }
        out.note(&line);
    }
    let place = ferro.brew_place()?;
    out.step(&format!("In {}", place.prefix.root().display()));
    if dry.is_some() {
        out.note(&format!(
            "Dry run: {} package(s) would be installed, nothing was changed.",
            plan.steps.len()
        ));
    }
    Ok(())
}

/// `nothing`: what is said when there is nothing newer.
fn show_done(done: &[BrewDone], mode: Mode, nothing: &str, out: &Output) {
    for package in done {
        let mut detail = match &package.replaces {
            Some(old) => format!("{old} → {}", package.version),
            None => format!("{} installed", package.version),
        };
        if package.on_request && !package.commands.is_empty() && package.commands.len() <= 6 {
            detail.push_str(&format!(": {}", package.commands.join(", ")));
        }
        out.done(&package.name, &detail);
        for note in &package.notes {
            out.note(&format!("    {note}"));
        }
    }
    for package in done.iter().filter(|p| p.on_request) {
        if let Some(caveats) = &package.caveats {
            out.note(&format!("\n{}", out.paint_bold(&package.name)));
            for line in caveats.trim().lines() {
                out.note(&format!("  {line}"));
            }
        }
    }
    match (done.len(), mode) {
        (0, Mode::Upgrade) => unchanged(out, nothing),
        (0, _) => {}
        (n, Mode::Upgrade) => out.summary(n, "upgraded or installed"),
        (n, _) => out.summary(n, "installed"),
    }
}

pub fn plan_json(plan: &Plan, done: &[BrewDone]) -> Value {
    let steps: Vec<Value> = plan
        .steps
        .iter()
        .map(|step| {
            json!({
                "name": step.formula.name,
                "version": step.formula.version,
                "replaces": step.replaces,
                "on_request": step.on_request,
                "described_on": match step.theirs() {
                    None => step.kept.as_ref().map(|kept| kept.day()),
                    Some(_) => None,
                },
                "tap": step.theirs().map(|theirs| &theirs.file.tap),
                "last_intel": step.formula.last,
            })
        })
        .collect();
    let already: Vec<Value> = plan
        .already
        .iter()
        .map(|(name, version)| json!({ "name": name, "version": version }))
        .collect();
    json!({
        "plan": steps,
        "already_installed": already,
        "warnings": plan.warnings,
        "installed": done,
    })
}

/// With what they need by the names of today.
pub fn packages_json(ferro: &Ferro, packages: &[Installed]) -> Result<Vec<Value>, Error> {
    let packages = packages.iter().map(|package| {
        let mut said = package_json(package);
        said["dependencies"] = json!(ferro.brew_needs(package)?);
        Ok(said)
    });
    packages.collect()
}

pub fn package_json(package: &Installed) -> Value {
    let said = json!({
        "name": package.keg.name,
        "version": package.keg.version,
        "path": package.keg.path,
        "on_request": package.receipt.on_request(),
        "linked": package.linked,
        "pinned": package.pinned,
        "previous": package.others,
        "dependencies": package.receipt.dependencies(),
        "source": "homebrew",
    });
    othertap::with_tap(said, other_tap(package))
}

fn list(
    ferro: &Ferro,
    packages: &[String],
    versions: bool,
    listed: &BrewListed,
    kind: &BrewKind,
    out: &Output,
) -> Result<(), Error> {
    let versions = versions || listed.multiple;
    if packages.is_empty() {
        let all = match kind.cask {
            true => Vec::new(),
            false => brewask::listed(ferro, listed)?,
        };
        let mut casks = match kind.formula || listed.is_of_packages() {
            true => Vec::new(),
            false => ferro.cask_list()?,
        };
        if listed.by_time {
            casks.sort_by_key(|cask| std::cmp::Reverse(cask.time));
        }
        if listed.reversed {
            casks.reverse();
        }
        if out.json {
            let casks = casks.iter().map(cask::json);
            out.json(
                &packages_json(ferro, &all)?
                    .into_iter()
                    .chain(casks)
                    .collect::<Vec<_>>(),
            );
            return Ok(());
        }
        for package in &all {
            let name = match listed.full_name {
                true => package.full_name(),
                false => package.keg.name.clone(),
            };
            if versions {
                let others = package.others.iter().map(String::as_str);
                let mut versions: Vec<&str> = std::iter::once(package.keg.version.as_str())
                    .chain(others)
                    .collect();
                if as_brew() {
                    versions.sort_by(|a, b| compare(a, b));
                }
                out.line(&format!("{name} {}", versions.join(" ")));
            } else {
                out.line(&name);
            }
        }
        for cask in &casks {
            let version = cask.version.as_deref().filter(|_| versions);
            let tap = cask.tap.as_deref().filter(|tap| *tap != "homebrew/cask");
            let name = match tap.filter(|_| listed.full_name) {
                Some(tap) => format!("{tap}/{}", cask.token),
                None => cask.token.clone(),
            };
            out.line(format!("{name} {}", version.unwrap_or_default()).trim_end());
        }
        if all.is_empty() && casks.is_empty() {
            out.hint(match listed.is_of_packages() {
                true => "No installed package is one of these.",
                false => "No package of Homebrew is installed.",
            });
        }
        return Ok(());
    }
    let (packages, casks) = cask::split_installed(ferro, packages, kind)?;
    // Of all those named: one answer, once it is known that they are all there.
    let mut files = Vec::new();
    let mut found = Vec::new();
    let mut found_casks = Vec::new();
    for name in &casks {
        let cask = ferro
            .cask_installed(name)?
            .ok_or_else(|| BrewError::NotInstalled { name: name.clone() })?;
        if versions {
            found_casks.push(cask);
            continue;
        }
        files.extend(cask.artifacts.iter().map(Value::to_string));
    }
    for name in &packages {
        let package = ferro
            .brew_installed(name)?
            .ok_or_else(|| BrewError::NotInstalled { name: name.clone() })?;
        if versions {
            found.push(package);
            continue;
        }
        let first = files.len();
        let mut stack = vec![package.keg.path];
        while let Some(directory) = stack.pop() {
            for entry in std::fs::read_dir(&directory)
                .into_iter()
                .flatten()
                .flatten()
            {
                if entry.file_type().is_ok_and(|t| t.is_dir()) {
                    stack.push(entry.path());
                } else {
                    files.push(entry.path().display().to_string());
                }
            }
        }
        files[first..].sort();
    }
    if !versions {
        names(&files, out);
    } else if out.json {
        let casks = found_casks.iter().map(cask::json);
        out.json(
            &packages_json(ferro, &found)?
                .into_iter()
                .chain(casks)
                .collect::<Vec<_>>(),
        );
    }
    for cask in &found_casks {
        let version = cask.version.as_deref().unwrap_or("?");
        out.line(&format!("{} {version}", cask.token));
    }
    for package in &found {
        out.line(&format!("{} {}", package.keg.name, package.keg.version));
    }
    Ok(())
}

pub fn installed_names(ferro: &Ferro, kind: &BrewKind) -> Result<Vec<String>, Error> {
    let mut names = Vec::new();
    if !kind.cask {
        names.extend(ferro.brew_list()?.into_iter().map(|p| p.keg.name));
    }
    if !kind.formula {
        names.extend(ferro.cask_list()?.into_iter().map(|c| c.token));
    }
    Ok(names)
}

/// The `description` or the `homepage` of packages and applications.
fn descriptions(
    ferro: &Ferro,
    names: &[String],
    kind: &BrewKind,
    out: &Output,
) -> Result<(), Error> {
    let (packages, casks) = cask::split(ferro, names, kind)?;
    let mut said = Vec::new();
    for name in &packages {
        let info = ferro.brew_info(name)?;
        said.push((info.formula.name, info.formula.description, info.from));
    }
    for name in &casks {
        let info = ferro.cask_info(name)?;
        said.push((info.cask.token, info.cask.description, info.from));
    }
    if as_brew() {
        said.sort_by(|a, b| a.0.cmp(&b.0));
    }
    let json = said
        .iter()
        .map(|(name, text, _)| json!({ "name": name, "description": text }));
    out.json_only(&json.collect::<Vec<_>>());
    for (name, text, from) in &said {
        out.line(&match from {
            Some(from) => format!(
                "{name}: not known, it comes from {}",
                othertap::source(from)
            ),
            None => format!("{name}: {text}"),
        });
    }
    Ok(())
}

/// The catalog; without one, what the receipts of the packages say is used, and it is told.
pub fn index_or_receipts(ferro: &Ferro, out: &Output) -> Option<Index> {
    let index = ferro.brew_index();
    index
        .map_err(|error| {
            out.warning(&format!(
                "{error}: what each package was installed with is shown"
            ))
        })
        .ok()
}

/// What the package `name` needs itself; as it was when it was installed, if the catalog
/// does not have it.
pub fn dependencies(
    ferro: &Ferro,
    index: Option<&Index>,
    name: &str,
) -> Result<Vec<String>, Error> {
    let known = index.map(|index| index.get(name)).transpose()?.flatten();
    let known = known.or_else(|| Some(ferro.brew_info(name).ok()?.formula));
    Ok(known.map(|f| f.dependencies).unwrap_or_default())
}

/// What each package needs, by its name.
pub type NeedsOf<'a> = &'a dyn Fn(&str) -> Result<Vec<String>, Error>;

/// With what was `seen`, a part that was shown already is not shown again.
pub fn show_tree(
    needs: NeedsOf<'_>,
    needed: &[String],
    (before, above): (&str, &mut Vec<String>),
    mut seen: Option<&mut HashSet<String>>,
    out: &Output,
) -> Result<(), Error> {
    for (at, name) in needed.iter().enumerate() {
        let last = at + 1 == needed.len();
        // Some packages take each other to be compiled.
        let circular = above.contains(name);
        let is_new = (seen.as_deref_mut()).is_none_or(|seen| seen.insert(name.clone()));
        out.line(&format!(
            "{before}{} {name}{}",
            if last { "└──" } else { "├──" },
            match (circular, is_new) {
                (true, _) => " (CIRCULAR DEPENDENCY)",
                (_, true) => "",
                (_, false) => " (PRUNED)",
            }
        ));
        if is_new && !circular {
            let before = format!("{before}{}", if last { "    " } else { "│   " });
            above.push(name.clone());
            let next = (before.as_str(), &mut *above);
            show_tree(needs, &needs(name)?, next, seen.as_deref_mut(), out)?;
            above.pop();
        }
    }
    Ok(())
}

pub fn tree_json(
    needs: NeedsOf<'_>,
    name: &str,
    needed: &[String],
    above: &mut Vec<String>,
) -> Result<Value, Error> {
    let mut all = Vec::new();
    above.push(name.to_owned());
    for name in needed {
        all.push(match above.contains(name) {
            true => json!({ "name": name, "dependencies": [], "circular": true }),
            false => tree_json(needs, name, &needs(name)?, above)?,
        });
    }
    above.pop();
    Ok(json!({ "name": name, "dependencies": all }))
}

pub fn names(names: &[String], out: &Output) {
    if out.json {
        out.json(&names);
    }
    for name in names {
        out.line(name);
    }
}

/// Where each package named is, or where they all are when none was.
fn paths(all: &std::path::Path, of_some: Vec<std::path::PathBuf>, out: &Output) {
    match of_some.as_slice() {
        [] => path(all, out),
        [one] => path(one, out),
        several if out.json => out.json(&json!({ "paths": several })),
        several => several.iter().for_each(|one| path(one, out)),
    }
}

fn path(path: &std::path::Path, out: &Output) {
    if out.json {
        out.json(&json!({ "path": path }));
    } else {
        out.line(&path.display().to_string());
    }
}

fn told(package: &Installed, what: &str, out: &Output) {
    let detail = format!("{} {what}", package.keg.version);
    out.done(&package.keg.name, &detail);
}

/// Does the same to each package. With `--json`, one answer: the package, or a list
/// when several are named.
/// What to say of what may have been so already.
fn said_of(changed: bool, said: &'static str) -> &'static str {
    match (changed, said) {
        (true, said) => said,
        (false, "installed on request") => "installed on request already",
        _ => "installed for what needs it already",
    }
}

/// Holds packages and applications at their version, or no longer.
fn pin(
    ferro: &mut Ferro,
    names: &[String],
    kind: &BrewKind,
    held: bool,
    out: &mut Output,
) -> Result<(), Error> {
    let what = if held { "pinned" } else { "no longer pinned" };
    let (packages, casks) = cask::split_installed(ferro, names, kind)?;
    let mut done = Vec::new();
    let mut result = Ok(());
    for (name, is_cask) in packages
        .iter()
        .map(|name| (name, false))
        .chain(casks.iter().map(|name| (name, true)))
    {
        let one = match is_cask {
            true => pin_cask(ferro, name, held, what, out),
            false => ferro.brew_pin(name, held).map(|package| {
                told(&package, what, out);
                package_json(&package)
            }),
        };
        match one {
            Ok(one) => done.push(one),
            Err(error) => {
                result = Err(error);
                break;
            }
        }
    }
    match done.as_slice() {
        _ if !out.json => {}
        [] => {}
        [one] if names.len() == 1 => out.json(one),
        all => out.json(&all),
    }
    result
}

fn pin_cask(
    ferro: &mut Ferro,
    name: &str,
    held: bool,
    what: &str,
    out: &Output,
) -> Result<Value, Error> {
    let cask = ferro.cask_pin(name, held)?;
    let version = cask.version.unwrap_or_default();
    out.done(&cask.token, &format!("{version} {what}"));
    let entry = match ferro.brew_known()? {
        Some(index) if held => index.cask(&cask.token)?,
        _ => None,
    };
    if entry.is_some_and(|entry| entry.auto_updates) {
        out.warning(&format!(
            "{} updates itself: FERRO leaves it alone, and it may still do so",
            cask.token
        ));
    }
    Ok(json!({ "name": cask.token, "version": version, "pinned": cask.pinned }))
}

fn each(
    names: &[String],
    mut act: impl FnMut(&str) -> Result<Installed, Error>,
    what: &str,
    out: &Output,
) -> Result<(), Error> {
    let mut done = Vec::new();
    let mut result = Ok(());
    for name in names {
        match act(name) {
            Ok(package) => {
                told(&package, what, out);
                done.push(package_json(&package));
            }
            Err(error) => {
                result = Err(error);
                break;
            }
        }
    }
    match done.as_slice() {
        _ if !out.json => {}
        [] => {}
        [package] if names.len() == 1 => out.json(package),
        packages => out.json(&packages),
    }
    result
}

/// That nothing newer is known may only be the age of the mirror.
pub fn mirrored(ferro: &Ferro, out: &Output) {
    if let Some(day) = ferro.brew_mirrored().filter(|_| !out.json) {
        out.hint(&format!(
            "Compared with Homebrew's catalog of {day}, from the mirror: only it was asked."
        ));
    }
}

/// `elsewhere`: what is of other taps than Homebrew's own. `over`: without anything newer, not
/// all is up to date.
pub fn show_outdated(
    outdated: &[BrewOutdated],
    casks: &[CaskOutdated],
    elsewhere: &Elsewhere,
    over: bool,
    out: &Output,
) {
    if out.json {
        out.json(&othertap::with_all_rows(
            outdated_json(outdated, casks, &[]),
            elsewhere,
        ));
        return;
    }
    for package in outdated {
        let mut line = format!(
            "{:<14} {} → {}",
            package.name, package.installed, package.available
        );
        if package.last_intel {
            line.push_str(match package.compiled {
                true => "  (needs what is not compiled for Intel Macs)",
                false => "  (not compiled for Intel Macs)",
            });
        }
        if package.pinned {
            line.push_str("  (pinned)");
        }
        out.line(&line);
    }
    for cask in casks {
        out.line(&cask::outdated_line(cask));
    }
    othertap::show_newer(elsewhere, out);
    if outdated.is_empty() && casks.is_empty() && elsewhere.newer.is_empty() {
        out.hint(match over {
            true => NOTHING_NEWER,
            false => othertap::nothing_newer(&elsewhere.rest),
        });
    }
}

/// Says which installed packages get nothing newer, being the last ones for Intel Macs: they
/// are never up to date.
pub fn say_lasts(lasts: &[LastIntel], out: &Output) {
    if let Some(told) = last_intel_told(lasts).filter(|_| !out.json) {
        out.warning(&told);
    }
}

/// The rows of `ferro outdated --json` for Homebrew: what has a newer version, then what gets
/// none any more. What is only deprecated has none: it would be taken for an upgrade.
pub fn outdated_json(
    outdated: &[BrewOutdated],
    casks: &[CaskOutdated],
    leaving: &[Leaving],
) -> Vec<Value> {
    let retired = |mut row: Value, kind: Kind| {
        let mut leaving = leaving.iter().filter(|p| p.kind == kind);
        if let Some(package) = leaving.find(|p| row["name"] == p.name) {
            row["retired"] = json!(package.retired);
        }
        row
    };
    let rows = outdated.iter().map(|p| retired(json!(p), Kind::Package));
    let casks_rows = casks.iter().map(|cask| {
        let mut row = json!(cask);
        row["kind"] = "cask".into();
        retired(row, Kind::Cask)
    });
    let over = leaving.iter().filter(|package| {
        package.retired.is_over()
            && match package.kind {
                Kind::Package => outdated.iter().all(|o| o.name != package.name),
                Kind::Cask => casks.iter().all(|o| o.name != package.name),
            }
    });
    let over = over.map(|package| {
        let mut row = json!({
            "name": package.name,
            "installed": package.version,
            "available": null,
            "pinned": package.pinned,
            "source": "homebrew",
            "retired": package.retired,
        });
        if package.kind == Kind::Cask {
            row["kind"] = "cask".into();
        }
        row
    });
    rows.chain(casks_rows).chain(over).collect()
}

/// Whether something installed gets nothing newer from Homebrew any more, or nobody knows.
pub fn gets_nothing_newer(ferro: &Ferro) -> bool {
    let leaving = ferro.on_their_way_out().unwrap_or_default();
    leaving.iter().any(|package| package.retired.is_over())
        || ferro.brew_lasts().is_ok_and(|lasts| !lasts.is_empty())
        || ferro.brew_is_void()
}

/// `ferro upgrade`: those that get nothing newer any more, unless the plan named them. The
/// upgrade is done: that this cannot be known is not a failure.
pub fn say_over(ferro: &Ferro, out: &Output) {
    say_lasts(&ferro.brew_lasts().unwrap_or_default(), out);
    let over = ferro.over().unwrap_or_default();
    if !over.is_empty() {
        let get = match over.len() {
            1 => "1 package gets".to_owned(),
            several => format!("{several} packages get"),
        };
        out.hint(&format!(
            "{get} nothing newer from Homebrew any more: {}. `ferro outdated` says why.",
            over.join(", ")
        ));
    }
}

pub fn info_json(info: &BrewInfo) -> Value {
    let said = json!({
        "source": "homebrew",
        "package": info.formula,
        "installed": info.installed.as_ref().map(package_json),
        "refusal": info.refusal,
        "needs": info.closure,
    });
    let mut said = said;
    if let Some((version, day)) = &info.last_intel {
        said["last_intel"] = json!({ "version": version, "day": day });
    }
    let said = othertap::with_tap(said, othertap::tap(info.from.as_deref()));
    let said = with_kept(said, info.kept.as_deref());
    with_retired(said, info.retired.as_ref())
}

/// The day of the catalog that describes a package, when it is not the one there is now.
pub fn with_kept(mut said: Value, kept: Option<&str>) -> Value {
    if let Some(day) = kept {
        said["described_on"] = json!(day);
    }
    said
}

/// The row that says so.
pub fn kept_row(kept: Option<&str>) -> String {
    let said = kept.map(|day| format!("as Homebrew's catalog of {day} did"));
    said.unwrap_or_default()
}

/// What `ferro info --json` says of a package on its way out, and the day of the catalog it
/// is from. Nothing is added for the others.
pub fn with_retired(mut said: Value, retired: Option<&(Retirement, String)>) -> Value {
    if let Some((retired, catalog)) = retired {
        said["retired"] = json!(retired);
        said["catalog"] = json!(catalog);
    }
    said
}

/// The row `State` of `ferro info`: empty when there is nothing to say, or when the refusal
/// to install it says it already. `elsewhere`: what is installed under this `name` is
/// another package, and the row must not be read as if it were about that one.
pub fn state_row(
    name: &str,
    retired: Option<&(Retirement, String)>,
    refusal: Option<&str>,
    elsewhere: bool,
) -> String {
    match retired {
        Some((retired, _))
            if retired.state == RetiredState::Deprecated
                || refusal.is_none_or(|refusal| !refusal.contains(&retired.because)) =>
        {
            match elsewhere {
                true => format!("Homebrew's own {name}: {retired}"),
                false => retired.to_string(),
            }
        }
        _ => String::new(),
    }
}

pub fn show_info(ferro: &Ferro, info: &BrewInfo, out: &Output) -> Result<(), Error> {
    let formula = &info.formula;
    out.line(&format!(
        "{} {}  ({})",
        out.paint_bold(&formula.name),
        formula.version,
        info.from.as_deref().map_or("homebrew", othertap::source)
    ));
    if !formula.description.is_empty() {
        out.line(&formula.description);
    }
    let row = |name: &str, value: &str| {
        if !value.is_empty() {
            out.line(&format!("  {name:<13} {value}"));
        }
    };
    row("Homepage", &formula.homepage);
    row("Licence", formula.license.as_deref().unwrap_or_default());
    row("Commands", &formula.executables.join(", "));
    row("Other names", &formula.aliases.join(", "));
    row("Needs", &formula.dependencies.join(", "));
    if info.closure.len() > formula.dependencies.len() {
        row("In all", &format!("{} packages", info.closure.len()));
    }
    row(
        "Not linked",
        formula.keg_only.as_deref().unwrap_or_default(),
    );
    match &info.installed {
        Some(package) if info.elsewhere => {
            let from = other_tap(package).unwrap_or_else(|| "file".to_owned());
            row("Installed", &othertap::another(&package.keg.version, &from));
        }
        Some(package) => {
            row("Installed", &package.keg.version);
            row("In", &package.keg.path.display().to_string());
            row("Kept", &package.others.join(", "));
            let by = ferro.brew_made_by(&package.keg);
            row("Made by", &by.map(|by| by.to_string()).unwrap_or_default());
            row("Needed by", &ferro.brew_uses(&package.keg.name)?.join(", "));
            for shadow in ferro.brew_shadows(&package.keg.name)? {
                row("On the PATH", &format!("{shadow}. {}", instead(&shadow)));
            }
        }
        None => row("Installed", "no"),
    }
    if let Some(from) = &info.from {
        let theirs = info.namesake.then(|| format!("homebrew/{}", formula.name));
        othertap::source_rows(from, theirs.as_deref(), row);
    }
    let refusal = info.refusal.as_deref();
    let state = state_row(
        &formula.name,
        info.retired.as_ref(),
        refusal,
        info.elsewhere,
    );
    row("State", &state);
    row("Described", &kept_row(info.kept.as_deref()));
    if let Some((version, day)) = &info.last_intel {
        let here = info.installed.as_ref();
        let here = here.is_some_and(|here| here.keg.version == *version);
        let have = match here {
            true => "it is the one here, and gets no corrections any more".to_owned(),
            false => format!("`ferro brew install --last-intel {}`", formula.name),
        };
        row(
            "Intel Macs",
            &format!("{version} is the last one compiled for them ({day}): {have}"),
        );
    }
    if let Some(refusal) = refusal {
        out.warning(refusal);
    }
    if let Some(caveats) = &formula.caveats {
        out.line("");
        for line in caveats.trim().lines() {
            out.line(&format!("  {line}"));
        }
    }
    Ok(())
}

/// What Homebrew was told, and whether FERRO follows it.
fn show_settings(ferro: &Ferro, out: &Output) {
    let told = ferro.brew_settings().all();
    // Those of the shell are for Homebrew's own use most of the time (`HOMEBREW_CELLAR`).
    let told: Vec<_> = told
        .filter(|(name, _, file)| file.is_some() || Ferro::brew_follows(name))
        .collect();
    if told.is_empty() {
        return;
    }
    let mut files: Vec<Option<&std::path::Path>> = told.iter().map(|(_, _, file)| *file).collect();
    files.sort_unstable();
    files.dedup();
    for file in files {
        let place = file.map_or_else(
            || "by this shell".to_owned(),
            |f| format!("in {}", f.display()),
        );
        out.line(&format!("\nWhat Homebrew was told {place}:"));
        for (name, value, _) in told.iter().filter(|(_, _, of)| *of == file) {
            // An address can hold a password.
            let value = match value.contains('@') || name.ends_with("_TOKEN") {
                true => "(not shown)",
                false => value,
            };
            let followed = match Ferro::brew_follows(name) {
                true => "",
                false => "  (for Homebrew only)",
            };
            out.line(&format!("  {name}={value}{followed}"));
        }
    }
}

fn show_status(ferro: &Ferro, status: &BrewStatus, out: &Output) {
    let survey = &status.survey;
    let place = &status.place;
    if as_brew() && !out.json {
        brewsay::config(ferro, out);
    }
    if out.json {
        let told = ferro
            .brew_settings()
            .all()
            .filter(|(name, _, _)| Ferro::brew_follows(name));
        let told: Vec<String> = told.map(|(name, _, _)| name).collect();
        out.json(&json!({
            "prefix": place.prefix.root(),
            "homebrew": status.homebrew,
            "retired": status.retired,
            "passed_over": place.passed_over,
            "survey": survey,
            "told": told,
        }));
        return;
    }
    out.line(&format!(
        "{}  {}",
        out.paint_bold("Packages in"),
        place.prefix.root().display()
    ));
    let what = if status.retired {
        "Homebrew was put aside: `brew` calls FERRO (`ferro brew restore` puts it back)"
    } else if status.homebrew {
        "Homebrew is here too: both work on the same packages"
    } else if place.is_private(&ferro.paths().root) {
        "FERRO's own directory: there is no Homebrew here"
    } else {
        "Without Homebrew"
    };
    out.line(&format!("  {what}"));
    for (path, why) in &place.passed_over {
        out.warning(&format!("{} is not used: {why}", path.display()));
    }
    let asked = survey.formulas.iter().filter(|f| f.on_request).count();
    out.line(&format!(
        "  {} packages, {asked} asked for; {} applications; {} other sources",
        survey.formulas.len(),
        survey.casks.len(),
        survey
            .taps
            .iter()
            .filter(|t| !t.name.starts_with("homebrew/"))
            .count(),
    ));
    show_settings(ferro, out);
    let mut said = false;
    for formula in &survey.formulas {
        let fate = match &formula.fate {
            Fate::Followed | Fate::Unknown => continue,
            Fate::Renamed { to } => format!("is now called {to}"),
            Fate::MovedToCask { to } => format!("is now the application {to}"),
            Fate::Held { reason } => format!("stays as it is: {reason}"),
        };
        if !said {
            out.line("\nTo know:");
            said = true;
        }
        out.line(&format!("  {} {} {fate}", formula.name, formula.version));
    }
    for (paths, what) in [
        (&survey.incomplete, "left by an interrupted installation"),
        (&survey.dangling, "link that leads nowhere"),
    ] {
        for path in paths {
            out.line(&format!("  {}  {what}", path.display()));
        }
    }
}

pub fn hit_json(hit: &Hit) -> Value {
    let mut said = json!({
        "name": hit.name,
        "version": hit.version,
        "description": hit.description,
        "source": "homebrew",
    });
    if let Some(retired) = &hit.retired {
        said["retired"] = json!(retired);
    }
    if let Some(day) = &hit.last {
        said["last_intel"] = json!(day);
    }
    said
}

pub fn hit_line(hit: &Hit) -> String {
    format!("{:<20} {:<12} {}", hit.name, hit.version, hit.description)
}

fn setup(ferro: &mut Ferro, yes: bool, out: &mut Output) -> Result<ExitCode, Error> {
    let Some(setup) = ferro.brew_setup()? else {
        let place = ferro.brew_place()?;
        let prefix = place.prefix.root();
        if out.json {
            out.json(&json!({ "prefix": prefix, "changed": false }));
        }
        let detail = format!("the packages are in {} already", prefix.display());
        out.done("homebrew", &detail);
        return Ok(ExitCode::SUCCESS);
    };
    if !setup.services.is_empty() || !setup.staying.is_empty() {
        for name in &setup.services {
            out.line(&format!(
                "The service of {name} stops: once it is there, `ferro brew services start \
                 {name}` starts it again."
            ));
        }
        if !setup.staying.is_empty() {
            out.line("What the packages keep stays where it is, for you to copy:");
            for path in &setup.staying {
                out.line(&format!("  {}", path.display()));
            }
        }
        // The command is a question already.
        if setup.command.is_empty() && !yes && !out.ask("Move the packages?") {
            if out.json {
                out.json(&json!({ "prefix": setup.prefix, "changed": false }));
            }
            out.line("Nothing was changed.");
            return Ok(ExitCode::FAILURE);
        }
    }
    if !setup.command.is_empty() {
        let line = setup.command.join(" ");
        out.line(&format!(
            "Compiled packages of Homebrew are made for {}. This prepares it, once:\n\n  {line}\n",
            setup.prefix.display()
        ));
        if !yes && !out.ask("Run it?") {
            if out.json {
                out.json(
                    &json!({ "prefix": setup.prefix, "changed": false, "command": setup.command }),
                );
            }
            out.line("Nothing was changed. Run it yourself, then `ferro brew setup` again.");
            return Ok(ExitCode::FAILURE);
        }
        let run = || shell(&line, out);
        let said = administrator::line(&line, out.json);
        if !shown(&said, administrator::on_standard_error, run)? {
            return Err(BrewError::Refused(format!("this command failed: {line}")).into());
        }
    }
    if !setup.moving.is_empty() {
        out.step(&format!(
            "Installing again there: {}",
            setup.moving.join(", ")
        ));
    }
    let moved = out.stoppable(setup.moving.clone(), |out| {
        ferro.brew_move(&setup.prefix, out)
    })?;
    if out.json {
        out.json(&json!({
            "prefix": setup.prefix,
            "changed": true,
            "installed": moved.packages,
            "casks": moved.casks,
            "services_stopped": setup.services,
            "staying": setup.staying,
            "left": moved.left,
        }));
        return Ok(ExitCode::SUCCESS);
    }
    show_done(&moved.packages, Mode::Install, NOTHING_NEWER, out);
    if !moved.casks.is_empty() {
        out.done("applications", &moved.casks.join(", "));
    }
    for why in &moved.left {
        out.warning(why);
    }
    out.done(
        "homebrew",
        &format!("the packages go to {}", setup.prefix.display()),
    );
    out.hint("`eval \"$(ferro brew shellenv)\"` in the file of your shell puts them on the PATH.");
    Ok(ExitCode::SUCCESS)
}

/// Half of what people install from Homebrew works only in its default place, which a new
/// machine does not have: says so before anything is done, and has it prepared when somebody
/// can accept it. An error when it is not.
pub fn in_its_place(
    ferro: &mut Ferro,
    names: &[String],
    kind: &BrewKind,
    asked: &Asked,
    out: &mut Output,
) -> Result<(), Error> {
    let (packages, casks) = cask::split(ferro, names, kind)?;
    let only = ferro.brew_out_of_place(&packages, &casks)?;
    let Some(setup) = (!only.is_empty()).then(|| ferro.brew_setup()).transpose()? else {
        return Ok(());
    };
    let Some(prepared) = setup else {
        return Ok(());
    };
    let place = prepared.prefix.display().to_string();
    let why = match only.as_slice() {
        [one] => format!("{one} works only in {place}"),
        [first, rest @ ..] => {
            format!("{first} and {} others work only in {place}", rest.len())
        }
        [] => return Ok(()),
    };
    if !(asked.dry_run || asked.yes) && out.can_ask() {
        out.line(&format!("{why}, the place of Homebrew's packages."));
        if self::setup(ferro, false, out)? == ExitCode::SUCCESS {
            return Ok(());
        }
    }
    let what = match names {
        [one] => one.clone(),
        several => several.join(", "),
    };
    Err(BrewError::Refused(format!(
        "{what} cannot be installed yet: {why}. `ferro brew setup` prepares this place, once"
    ))
    .into())
}

/// What a Brewfile has done once everything it lists is installed, for whoever stops before:
/// its commands are not run by the next `ferro brew bundle`, for packages that are there.
fn after_a_bundle(file: &Brewfile, needs: &BundleNeeds) -> Vec<String> {
    let serves = |entry: &&FormulaEntry| {
        let restarts = entry.restart_service;
        entry.start_service == Some(true) || restarts.is_some_and(|r| r != Restart::No)
    };
    let services = file.formulas.iter().filter(serves);
    let services = services.map(|entry| format!("the service of {}", entry.name));
    let commands = needs.commands.iter();
    let commands = commands.map(|(_, name, command)| format!("the command for {name}: {command}"));
    let others = file.others.iter();
    let others = others.map(|other| format!("{} {}", other.kind, other.name));
    services.chain(commands).chain(others).collect()
}

/// Runs a command once `line`, that shows it, is written; what cannot be shown is not run.
fn shown(
    line: &str,
    to: impl Fn(&str) -> std::io::Result<()>,
    run: impl FnOnce() -> bool,
) -> Result<bool, Error> {
    to(line).map_err(|source| Error::Io {
        action: "show",
        path: "the command to run".to_owned(),
        source,
    })?;
    Ok(run())
}

/// Runs a command the user accepted; whether it succeeded. With `--json`, standard
/// output is for the answer of FERRO alone.
fn shell(line: &str, out: &Output) -> bool {
    let mut command = std::process::Command::new("sh");
    command.args(["-c", line]);
    if out.json {
        command.stdout(std::io::stderr());
    }
    command.status().is_ok_and(|status| status.success())
}

/// Less than that of old downloads is not worth a word.
const WORTH_SAYING: u64 = 50_000_000;

fn retire(ferro: &mut Ferro, yes: bool, out: &Output) -> Result<ExitCode, Error> {
    let findings = ferro.brew_check_retire()?;
    let left = ferro.brew_left_behind()?;
    for finding in &findings {
        let mut text = finding.message.clone();
        for path in finding.paths.iter().take(10) {
            text.push_str(&format!("\n    {}", path.display()));
        }
        if finding.paths.len() > 10 {
            text.push_str(&format!("\n    and {} more", finding.paths.len() - 10));
        }
        out.warning(&text);
    }
    if !left.is_empty() {
        let mut text = "once Homebrew is aside, nobody updates these any more, unless they do it \
                        themselves:"
            .to_owned();
        for one in &left {
            text.push_str(&format!("\n    {one}"));
        }
        out.warning(&text);
    }
    if !yes && out.json {
        return Err(BrewError::Refused(
            "Homebrew is put aside only if you accept it: `--yes`".to_owned(),
        )
        .into());
    }
    if !yes {
        out.line(
            "Homebrew's own code goes aside, `brew` calls FERRO, and the packages do not move. \
             `ferro brew restore` puts it back.",
        );
        if !out.ask("Put Homebrew aside?") {
            out.line("Nothing was changed (`--yes` accepts).");
            return Ok(ExitCode::FAILURE);
        }
    }
    let retired = ferro.brew_retire()?;
    if out.json {
        let mut said = json!({ "directory": retired.directory, "shim": retired.shim });
        if !left.is_empty() {
            said["not_updated"] = json!(left);
        }
        out.json(&said);
    } else {
        out.done(
            "homebrew",
            &format!("is aside, in {}", retired.directory.display()),
        );
        let downloads = ferro.brew_clear_downloads(false, Some(0), None, true)?;
        let bytes = downloads.iter().map(|one| one.bytes).sum();
        if bytes >= WORTH_SAYING {
            out.hint(&format!(
                "What it downloaded takes {}, and serves nobody any more: \
                 `ferro brew cleanup --prune=all` removes it.",
                size(bytes)
            ));
        }
    }
    Ok(ExitCode::SUCCESS)
}

/// Whether all that a Brewfile lists is there. `said`: tells what is not.
pub fn bundle_check(
    ferro: &Ferro,
    file: &Brewfile,
    upgrade: &dyn Fn(&str) -> bool,
    said: bool,
    out: &Output,
) -> Result<ExitCode, Error> {
    let needs = ferro.brew_bundle_needs(file, upgrade)?;
    if out.json && said {
        out.json(&json!({
            "satisfied": needs.gaps.is_empty(),
            "missing": needs.gaps,
            "skipped": needs.skipped,
        }));
    } else if said {
        show_skipped(&needs.skipped, out);
        show_gaps(&needs.gaps, out);
        if needs.gaps.is_empty() {
            out.line("Everything the Brewfile lists is there.");
        }
    }
    Ok(if needs.gaps.is_empty() {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    })
}

/// Installs, or brings up to date, what a Brewfile lists. `newer`: what other programs
/// installed is brought up to date too.
pub fn bundle_install(
    ferro: &mut Ferro,
    file: &Brewfile,
    (upgrade, newer): (&dyn Fn(&str) -> bool, bool),
    yes: bool,
    out: &mut Output,
) -> Result<ExitCode, Error> {
    put_right(ferro, false, out)?;
    for refused in ferro.brew_bundle_taps(file)? {
        out.warning(&refused);
    }
    let file = &ferro.brew_bundle_in_full(file)?;
    bundle_in_its_place(ferro, file, yes, out)?;
    let needs = ferro.brew_bundle_needs(file, upgrade)?;
    // All that is to be accepted, before anything changes: the plan takes away the links of
    // the packages that an entry says are in the way.
    let mut agreed = cask::agree_bundle(ferro, &needs, yes, out)?;
    let run: Vec<bool> = needs
        .commands
        .iter()
        .map(|(line, package, command)| {
            yes || out.can_ask()
                && !agreed.refused.contains(package)
                && !agreed.has_failed(package)
                && {
                    out.line(&format!(
                        "Line {line} asks to run, once {package} is there:\n\n  {command}\n"
                    ));
                    out.ask("Run it?")
                }
        })
        .collect();
    let plan = ferro.brew_bundle_plan(file, &needs)?;
    show_plan(ferro, &plan, None, out)?;
    out.then(needs.casks.iter().map(|cask| cask.name.clone()).collect());
    out.last(after_a_bundle(file, &needs));
    let done = out.stoppable(step_names(&plan), |out| {
        ferro.brew_install(&plan, false, out)
    })?;
    if !out.json {
        show_done(&done, Mode::Install, NOTHING_NEWER, out);
    }
    out.go_on()?;
    let casks = cask::bundle(ferro, &needs, yes, &mut agreed, out)?;
    out.go_on()?;
    out.last(Vec::new());
    let changed: Vec<String> = done.iter().map(|d| d.name.clone()).collect();
    let (said, unsettled) = ferro.brew_bundle_settle(file, &changed)?;
    for line in &said {
        out.note(&format!("  {line}"));
    }
    show_skipped(&needs.skipped, out);
    let mut left = needs.gaps;
    // Looked at again, now that what installs them may be here.
    left.retain(|gap| !file.others.iter().any(|other| other.line == gap.line));
    left.retain(|gap| {
        !gap.possible
            || agreed
                .refused
                .iter()
                .any(|name| gap.what.starts_with(&format!("{name} ")))
    });
    left.extend(unsettled);
    left.extend(agreed.failed.iter().cloned());
    for ((line, package, command), run) in needs.commands.iter().zip(run) {
        out.line(&format!("For {package}: {command}"));
        if !run || agreed.refused.contains(package) || agreed.has_failed(package) {
            out.line("It was not run.");
            left.push(BundleGap {
                line: *line,
                what: format!("{package}: this command was not run: {command}"),
                possible: false,
            });
            continue;
        }
        let run = || shell(command, out);
        let went_well = match administrator::of_a_brewfile(command, out.json) {
            Some(line) => shown(&line, administrator::on_standard_error, run)?,
            None => run(),
        };
        if !went_well {
            left.push(BundleGap {
                line: *line,
                what: format!("{package}: this command failed: {command}"),
                possible: false,
            });
        }
    }
    let others = others_of_a_bundle(ferro, file, newer, &mut left, out)?;
    left.sort_by_key(|gap| gap.line);
    if out.json {
        out.json(&json!({
            "installed": done, "casks": casks, "settled": said, "others": others, "left": left,
            "skipped": needs.skipped,
        }));
    } else {
        show_gaps(&left, out);
        if left.is_empty() {
            out.done("bundle", "everything the Brewfile lists is there");
        }
    }
    Ok(if left.is_empty() {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    })
}

/// Has the other programs install what `file` lists of theirs. What they could not goes to
/// `left`.
fn others_of_a_bundle(
    ferro: &Ferro,
    file: &Brewfile,
    newer: bool,
    left: &mut Vec<BundleGap>,
    out: &mut Output,
) -> Result<Vec<Value>, Error> {
    if file.others.is_empty() {
        return Ok(Vec::new());
    }
    let (steps, gaps) = ferro.brew_bundle_others(file, newer)?;
    left.extend(gaps);
    let mut done = Vec::new();
    for step in steps {
        out.go_on()?;
        out.line(&format!("Line {}: {}", step.line, step.typed()));
        if step.run(out.json) {
            done.push(json!({ "kind": step.kind, "name": step.name }));
        } else {
            left.push(BundleGap {
                line: step.line,
                what: format!(
                    "{} {}: this command failed: {}",
                    step.kind,
                    step.name,
                    step.typed()
                ),
                possible: false,
            });
        }
    }
    done.dedup();
    Ok(done)
}

/// The same for a Brewfile. Refused, what works where the packages are is installed, and the
/// rest is left to the user.
fn bundle_in_its_place(
    ferro: &mut Ferro,
    file: &Brewfile,
    yes: bool,
    out: &mut Output,
) -> Result<(), Error> {
    let mut only = Vec::new();
    let packages: Vec<String> = file.formulas.iter().map(|f| f.name.clone()).collect();
    let casks: Vec<String> = file.casks.iter().map(|c| c.token.clone()).collect();
    for name in &packages {
        // Those of other sources are told of later.
        only.extend(ferro.brew_out_of_place(std::slice::from_ref(name), &[]));
    }
    only.extend(ferro.brew_out_of_place(&[], &casks));
    if only.iter().all(Vec::is_empty) {
        return Ok(());
    }
    let Some(prepared) = ferro.brew_setup()? else {
        return Ok(());
    };
    let place = prepared.prefix.display();
    out.note(&format!(
        "Some of what the Brewfile lists works only in {place}."
    ));
    if yes || !out.can_ask() {
        out.hint("`ferro brew setup` prepares this place, once: it is left out until then.");
    } else {
        // Refused: the rest is installed all the same.
        let _ = setup(ferro, false, out)?;
    }
    Ok(())
}

fn show_skipped(skipped: &[BundleGap], out: &Output) {
    for one in skipped {
        out.line(&format!("  line {}: {}: left out", one.line, one.what));
    }
}

fn show_gaps(gaps: &[BundleGap], out: &Output) {
    for gap in gaps {
        let left = if gap.possible { "" } else { "  (left to you)" };
        out.line(&format!("  line {}: {}{left}", gap.line, gap.what));
    }
}

#[cfg(test)]
mod tests {
    use std::io::ErrorKind;

    use ferro_core::{
        BrewOutdated, BundleNeeds, CaskOutdated, Kind, Leaving, RetiredState, Retirement,
    };
    use serde_json::json;

    use super::{administrator, after_a_bundle, as_ferro, outdated_json, shown};

    #[test]
    fn what_needs_the_administrator_is_shown_before_it_runs_or_does_not_run() {
        let done = std::cell::RefCell::new(Vec::new());
        let note = |line: &str| {
            done.borrow_mut().push(line.to_owned());
            Ok(())
        };
        let run = || {
            done.borrow_mut().push("runs".to_owned());
            true
        };
        let command = "sudo install -d /opt/homebrew";
        for json in [true, false] {
            assert!(shown(&administrator::line(command, json), note, run).unwrap());
        }
        shown(command, |_| Err(ErrorKind::BrokenPipe.into()), run).unwrap_err();
        assert_eq!(
            done.take(),
            [
                r#"{"administrator":"sudo install -d /opt/homebrew"}"#,
                "runs",
                "Running as the administrator: sudo install -d /opt/homebrew",
                "runs"
            ]
        );
    }

    #[test]
    fn what_a_brewfile_does_last_is_known_before() {
        let text = "brew \"jq\", postinstall: \"make all\"\nbrew \"redis\", restart_service: true\nbrew \"bc\"\n";
        let file = ferro_core::homebrew::brewfile::parse(text, true, false).unwrap();
        let needs = BundleNeeds {
            commands: vec![(1, "jq".into(), "make all".into())],
            ..BundleNeeds::default()
        };
        let after = ["the service of redis", "the command for jq: make all"];
        assert_eq!(after_a_bundle(&file, &needs), after);
    }

    #[test]
    fn a_package_has_one_row_of_outdated() {
        let leaving = |name: &str, kind: Kind, state: RetiredState| Leaving {
            name: name.into(),
            called: name.into(),
            version: Some("1".into()),
            kind,
            pinned: true,
            retired: Retirement {
                state,
                since: None,
                disabled_on: None,
                because: "is old".into(),
                replacement: None,
                replacement_state: None,
            },
            needed_by: Vec::new(),
        };
        let packages = [BrewOutdated {
            compiled: true,
            name: "tool".into(),
            installed: "1".into(),
            available: "2".into(),
            pinned: false,
            last_intel: false,
        }];
        let casks = [CaskOutdated {
            name: "app".into(),
            installed: "1".into(),
            available: "2".into(),
            pinned: false,
        }];
        let rows = outdated_json(
            &packages,
            &casks,
            &[
                leaving("app", Kind::Cask, RetiredState::Disabled),
                leaving("aging", Kind::Package, RetiredState::Deprecated),
                // Not the package of this name.
                leaving("tool", Kind::Cask, RetiredState::Gone),
                leaving("tool", Kind::Package, RetiredState::Disabled),
            ],
        );
        let retired = |state: &str| json!({ "state": state, "because": "is old" });
        let row = |name: &str, state: &str| {
            json!({
                "name": name, "installed": "1", "available": "2", "pinned": false,
                "retired": retired(state),
            })
        };
        let mut app = row("app", "disabled");
        app["kind"] = "cask".into();
        let gone = json!({
            "name": "tool", "installed": "1", "available": null, "pinned": true,
            "source": "homebrew", "kind": "cask", "retired": retired("gone"),
        });
        assert_eq!(rows, [row("tool", "disabled"), app, gone]);
    }

    #[test]
    fn the_options_of_brew_are_commands() {
        let read = |line: &str| -> String {
            let words = as_ferro(line.split(' ').map(Into::into));
            let words: Vec<&str> = words.iter().filter_map(|w| w.to_str()).collect();
            words.join(" ")
        };
        assert_eq!(read("ferro brew --prefix jq"), "ferro brew prefix jq");
        assert_eq!(read("ferro brew --repo"), "ferro brew repository");
        assert_eq!(read("ferro brew doctor"), "ferro doctor");
        let asked = "ferro brew doctor -D check_missing_deps";
        assert_eq!(read(asked), "ferro doctor check_missing_deps");
        assert_eq!(
            read("ferro brew doctor --list-checks"),
            "ferro doctor --list-checks"
        );
        assert_eq!(
            read("ferro brew vulns --deps jq"),
            "ferro audit --vulnerabilities jq"
        );
        assert_eq!(
            read("ferro brew vulns -j jq"),
            "ferro audit --vulnerabilities --as-homebrew --json jq"
        );
        assert_eq!(
            read("ferro brew vulns --fix-type=released -s high jq"),
            "ferro audit --vulnerabilities --fix-available --severity high jq"
        );
        assert_eq!(
            read("ferro brew vulns --fix-type Unreleased --severity=low"),
            "ferro audit --vulnerabilities --no-fix-available --severity=low"
        );
        assert_eq!(
            read("ferro brew vulns --fix-type none jq"),
            "ferro brew not-here -- vulns --fix-type"
        );
        assert_eq!(read("ferro brew list -1"), "ferro brew list");
        assert_eq!(
            read("ferro brew install -d --retry jq"),
            "ferro brew install --verbose jq"
        );
        assert_eq!(
            read("ferro brew install --debug -v jq"),
            "ferro brew install -v jq"
        );
        assert_eq!(read("ferro brew desc -d jq"), "ferro brew desc -d jq");
        assert_eq!(read("ferro brew ln -f jq"), "ferro brew link --force jq");
        assert_eq!(
            read("ferro brew services stop --max-wait 5 jq --no-wait"),
            "ferro brew services stop jq"
        );
        assert_eq!(
            read("ferro brew exec jq --debug"),
            "ferro brew exec jq --debug"
        );
        assert_eq!(
            read("ferro brew --cache --os=linux jq"),
            "ferro brew not-here -- cache --os"
        );
        assert_eq!(
            read("ferro brew services list --all"),
            "ferro brew services list"
        );
        assert_eq!(
            read("ferro brew services stop --all"),
            "ferro brew services stop --all"
        );
        assert_eq!(
            read("ferro brew cleanup -s --prune=all"),
            "ferro brew cleanup -s --prune=all"
        );
        assert_eq!(read("ferro brew up"), "ferro brew update");
        assert_eq!(
            read("ferro brew info --json=v2 jq"),
            "ferro brew info --json --as v2 jq"
        );
        assert_eq!(read("ferro brew --cache"), "ferro brew cache");
        assert_eq!(
            read("ferro brew install --force x"),
            "ferro brew install --force x"
        );
        assert_eq!(read("ferro install --prefix"), "ferro install --prefix");
        assert_eq!(read("ferro brew"), "ferro brew");
    }

    #[test]
    fn the_other_names_of_the_subcommands_of_services_are_known() {
        use clap::Parser;
        // The aliases of services/subcommand/*.rb.
        let words =
            "launch load s l relaunch reload r unload terminate term t u k i clean cl rm ls";
        let refused: Vec<&str> = words
            .split(' ')
            .filter(|word| {
                let bare = matches!(*word, "clean" | "cl" | "rm" | "ls");
                let mut line = vec!["ferro", "brew", "services", word];
                line.extend((!bare).then_some("jq"));
                let words = as_ferro(line.into_iter().map(Into::into));
                crate::args::Cli::try_parse_from(words).is_err()
            })
            .collect();
        assert_eq!(refused, [""; 0]);
    }
}
