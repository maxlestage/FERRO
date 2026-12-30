//! What can go wrong, across the engine.

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error(transparent)]
    Homebrew(Box<ferro_brew::BrewError>),
    #[error("Homebrew publishes no packages for this system")]
    NoHomebrew,
    #[error("Unknown check '{0}'. `doctor --list-checks` lists the available checks")]
    UnknownCheck(String),
    #[error(
        "the packages of Homebrew are turned off, by FERRO_HOMEBREW=0 or by the settings (`ferro config set homebrew.enabled true` turns them on)"
    )]
    HomebrewDisabled,
    #[error("{name} is not installed, unless it is in the Homebrew of {}, which this user cannot read", path.display())]
    OtherHomebrew {
        name: String,
        path: std::path::PathBuf,
    },
    #[error("{name} is needed by {}: remove them too, or use `ferro brew uninstall --ignore-dependencies`", needed_by.join(", "))]
    BrewNeeded {
        name: String,
        needed_by: Vec<String>,
    },
    /// An operation on several packages that failed after some of them.
    #[error("only a part was done: {} {what}", done.join(", "))]
    BrewPartly {
        done: Vec<String>,
        what: &'static str,
        source: Box<Error>,
    },
    /// The same for applications, of which some failed, but not the others.
    #[error("{}{}", failed.iter().map(|(name, why)| format!("{name} was not {what}: {why}")).collect::<Vec<_>>().join("\n"), others(done, what))]
    CasksPartly {
        done: Vec<crate::CaskDone>,
        failed: Vec<(String, Error)>,
        what: &'static str,
    },
    /// Files that packages are to come back from: which packages, and why. `gone`: to try
    /// again would not help.
    #[error("nothing was changed: {}. {}", missing.iter().map(|(name, why)| format!("{name} cannot come back: {why}")).collect::<Vec<_>>().join("; "), without(missing))]
    BrewNotHad {
        missing: Vec<(String, String)>,
        gone: bool,
    },
    /// Something else kept packages from coming back, whichever they are: a full disk.
    #[error("nothing was changed: {0}")]
    BrewUnchanged(String),
    /// As it was asked to (see [`crate::Ferro::set_stop`]): `done` packages of the `of` are
    /// in place, the first ones of the plan, and nothing of the others is.
    #[error("stopped, as asked: {done} of {of} package{} done", if *of == 1 { "" } else { "s" })]
    Stopped { done: usize, of: usize },
    #[error(transparent)]
    Name(#[from] ferro_model::NameError),
    #[error(transparent)]
    Platform(#[from] ferro_platform::PlatformError),
    #[error(transparent)]
    Config(#[from] ferro_config::ConfigError),
    #[error(transparent)]
    Db(#[from] ferro_db::DbError),
    #[error(transparent)]
    Registry(#[from] ferro_registry::RegistryError),
    #[error(transparent)]
    Formula(#[from] ferro_formula::FormulaError),
    #[error(transparent)]
    Install(#[from] ferro_installer::InstallError),
    #[error(transparent)]
    Download(#[from] ferro_downloader::DownloadError),
    #[error("nothing can be said about vulnerabilities: {service} could not be asked{last}")]
    NoAdvisories {
        service: String,
        last: String,
        #[source]
        source: ferro_downloader::DownloadError,
    },
    #[error(
        "nothing can be said about vulnerabilities: the answer of {service} cannot be read: {what}"
    )]
    AdvisoriesUnreadable { service: String, what: String },
    #[error(transparent)]
    Cache(#[from] ferro_cache::CacheError),
    #[error(
        "{name} has versions kept side by side ({}): `ferro switch {name} <version>` or `ferro uninstall {name}@<version>` first",
        versions.join(", ")
    )]
    KeptVersions { name: String, versions: Vec<String> },
    #[error("`{0}` names no version: say which one, `{0}@<version>`")]
    NoVersion(String),
    #[error("operation #{id} ({action}) cannot be undone: it changed versions kept side by side")]
    NotUndoable { id: i64, action: String },
    #[error("{0} is already in quarantine: `ferro quarantine restore {0}` first")]
    AlreadyQuarantined(String),
    #[error("{0} is not in quarantine (`ferro quarantine list`)")]
    NotQuarantined(String),
    #[error("no snapshot named `{0}`: `ferro snapshot list` shows them")]
    UnknownSnapshot(String),
    #[error(
        "there is already a snapshot named `{0}`: choose another name, or `ferro snapshot remove {0}` first"
    )]
    SnapshotExists(String),
    #[error(
        "there is no isolated profile named `{0}`: `ferro profile list` shows them, `ferro profile create {0}` creates it"
    )]
    UnknownEnvironment(String),
    #[error("there is already a profile named `{0}`")]
    ProfileExists(String),
    #[error("`{0}` is in use, or is the default environment: switch to another profile first")]
    ProfileInUse(String),
    #[error("no profile named `{0}`: `ferro profile list` shows them")]
    UnknownProfile(String),
    #[error(transparent)]
    Project(#[from] ferro_project::ProjectError),
    #[error(
        "no ferro.toml in {0} or above asks for a version: name the packages to install, or `ferro use <package>@<version>` to choose the versions of this directory"
    )]
    NoProjectFile(String),
    #[error(
        "say which shell: `ferro activate bash`, `ferro activate zsh` or `ferro activate fish`"
    )]
    NoShell,
    #[error("`{0}` is not a command FERRO installed (`ferro list` shows the packages)")]
    UnknownCommand(String),
    #[error("no Ferrofile.toml in {0} or any directory above: name a profile")]
    NoProjectProfile(String),
    #[error("{name} {version} does not support {platform} (it supports {supported})")]
    Unsupported {
        name: String,
        version: String,
        platform: ferro_model::Platform,
        supported: String,
    },
    #[error("{message}")]
    Conflict { message: String },
    #[error(
        "nothing was installed: the builds from source were not accepted (answer `y`, or run again with --yes)"
    )]
    BuildNotAccepted,
    #[error("{name} cannot be built from source: its formula has no [source] and [build]")]
    NotBuildable { name: String },
    #[error(
        "building from source is turned off (`ferro config set build.enabled true` turns it on): {name} has no precompiled binary for this machine"
    )]
    BuildsDisabled { name: String },
    #[error("{name} cannot be built again: {reason}")]
    CannotReproduce { name: String, reason: String },
    #[error(
        "nothing was built: builds are isolated, and cannot be here: {reason}. To build without isolation, with your rights: `ferro config set build.sandbox auto`"
    )]
    NoIsolation { reason: String },
    #[error(
        "nothing was run: test commands are programs of others, run without network and without anything of yours, and FERRO cannot isolate them here: {reason}. To run them with your rights all the same: --allow-no-isolation"
    )]
    TestsNotIsolated { reason: String },
    #[error("{name} has no build attestation FERRO can verify ({reason}), and {required_by}")]
    NotAttested {
        name: String,
        reason: String,
        /// The setting, or the policy.
        required_by: String,
    },
    #[error("the date `{0}` of SOURCE_DATE_EPOCH is not a number of seconds since 1970")]
    SourceDate(String),
    #[error("portable bundle: {0}")]
    Pack(String),
    #[error("mirror: {0}")]
    Mirror(String),
    #[error("the official catalog downloaded cannot be trusted: {0}")]
    Catalog(String),
    #[error("ferro self update: {0}")]
    SelfUpdate(String),
    #[error("FERRO Desktop: {0}")]
    Desktop(String),
    #[error("nothing was installed: the build attestation of {name} is refused: {problem}")]
    Attestation { name: String, problem: String },
    #[error("{name} depends on `{dependency}`, which no registry provides")]
    MissingDependency { name: String, dependency: String },
    #[error("these packages depend on each other in a circle: {}", chain.join(" → "))]
    Cycle { chain: Vec<String> },
    #[error("{name} is pinned at {version}: `ferro unpin {name}` first")]
    Pinned { name: String, version: String },
    #[error(
        "{name} {installed} is installed, which is not `{wanted}`: install that version first, then pin it"
    )]
    PinMismatch {
        name: String,
        installed: String,
        wanted: String,
    },
    #[error(transparent)]
    Signature(#[from] ferro_security::SignatureError),
    #[error("registry `{name}` cannot be trusted: {problem}")]
    Untrusted {
        name: String,
        problem: ferro_registry::TrustError,
    },
    #[error("{0}")]
    Keys(ferro_registry::TrustError),
    #[error("cannot sign {directory}: {problem}")]
    Sign {
        directory: String,
        problem: ferro_registry::TrustError,
    },
    #[error(
        "registry `{0}` is not signed, and security.require_signatures is on: add it with --key <public key>"
    )]
    SignatureRequired(String),
    #[error("bundle {origin}: {problem}")]
    Bundle { origin: String, problem: String },
    #[error("{name} {version} of the bundle cannot be reproduced: {problem}")]
    BundleChanged {
        name: String,
        version: String,
        problem: String,
    },
    #[error("--explain explains `install`, `upgrade` and `uninstall`, not `{0}`")]
    NotExplained(String),
    #[error("`ferro ui` needs a terminal: the other commands work without one")]
    NoTerminal,
    #[error(
        "`ferro session` is for programs that show the packages: they talk to it, there is nothing to type here. In a terminal, use `ferro ui`"
    )]
    OnlyForPrograms,
    #[error(transparent)]
    Service(#[from] ferro_services::ServiceError),
    #[error("{0} has no service: its formula has no [service]")]
    NoService(String),
    #[error("the policy {origin} cannot be used: {problem}")]
    PolicyFile { origin: String, problem: String },
    #[error("{0}")]
    ServiceRefused(String),
    #[error("cannot withdraw anything in {directory}: {problem}")]
    Withdraw {
        directory: String,
        problem: ferro_registry::TrustError,
    },
    #[error("{name} {version} cannot be the active version: {reason}")]
    NotActive {
        name: String,
        version: String,
        reason: String,
    },
    #[error("`{name} = \"{want}\"` is not written in {file}: {reason}")]
    NotWritten {
        name: String,
        want: String,
        file: String,
        reason: String,
    },
    #[error("{name} cannot be installed: {reason}")]
    Policy { name: String, reason: String },
    #[error("`{0}` is not a host name (e.g. github.com)")]
    InvalidHost(String),
    #[error("registry `{0}` is not signed: it was added without --key")]
    TapNotSigned(String),
    #[error("{0} already exists: FERRO does not overwrite a key")]
    KeyExists(String),
    #[error("there is already a registry named `{0}`")]
    TapExists(String),
    #[error(
        "there is already a registry named `{name}`, that `ferro tap add` did not record: {path}. Move it away first"
    )]
    TapNotAdded { name: String, path: String },
    #[error("registry `{name}` cannot be added: {reason}")]
    TapRefused { name: String, reason: String },
    #[error("`{0}` is a name FERRO keeps for itself: choose another one")]
    TapReserved(String),
    #[error("there is no registry named `{0}` (see `ferro tap list`)")]
    UnknownTap(String),
    #[error("registry `{name}` is not used: {why}")]
    TapAside { name: String, why: String },
    #[error("the official registry is part of FERRO: it cannot be removed")]
    OfficialTap,
    #[error("{origin} is not a FERRO registry: it has no `formulas/` directory")]
    NotARegistry { origin: String },
    #[error("`{0}` is neither an HTTPS address nor a directory of this machine")]
    TapSource(String),
    #[error(
        "{name} is still used by {}: uninstall {} first, or use --force (they stay installed, but will no longer be upgraded)",
        packages.join(", "),
        if packages.len() == 1 { "it" } else { "them" }
    )]
    TapInUse { name: String, packages: Vec<String> },
    #[error("{0}")]
    NoLongerOffered(Box<crate::Unfollowed>),
    /// A `ferro.toml`, `ferro use`, `--side-by-side`: the version is in another registry.
    #[error(
        "`{name}` was installed from the registry `{registry}`, which has no version `{version}`. `{command} {other}/{name}@{version}` installs the one of `{other}`, which is another package"
    )]
    Elsewhere {
        name: String,
        registry: String,
        version: String,
        other: String,
        /// The one that takes it from there.
        command: &'static str,
    },
    /// `ferro doctor --fix`: each package is put back on its own.
    #[error("{}not put back: {}", match done.as_slice() {
        [] => String::new(),
        done => format!("installed: {}; ", done.join(", ")),
    }, left.join("; "))]
    NotAllPutBack {
        done: Vec<String>,
        left: Vec<String>,
    },
    #[error("cannot fetch {origin}: {message}")]
    Git { origin: String, message: String },
    #[error(transparent)]
    Archive(#[from] ferro_archive::ArchiveError),
    #[error("{}", not_updated(*.failed, .policy.as_deref()))]
    UpdateFailed {
        failed: usize,
        /// What failed of the policy that is followed.
        policy: Option<String>,
    },
    #[error("there is nothing to roll back: no operation is left to undo")]
    NothingToRollBack,
    #[error("there is nothing to roll back for {0}: no operation of it is left to undo")]
    NothingToRollBackFor(String),
    #[error("there is no operation #{0} in the history (see `ferro history`)")]
    UnknownTransaction(i64),
    #[error("operation #{id} {status}: it changed nothing, there is nothing to undo")]
    NotCommitted { id: i64, status: &'static str },
    #[error("operation #{id} was already rolled back by #{by}")]
    AlreadyRolledBack { id: i64, by: i64 },
    #[error(
        "operation #{id} was made by an older FERRO, which did not keep what it changed: it cannot be undone"
    )]
    NoSnapshot { id: i64 },
    #[error("{file}: {problem}")]
    NotPublishable { file: String, problem: String },
    #[error(
        "operation #{id} cannot be undone: FERRO does not have the formula of {name} {version}, which was installed by FERRO 0.3 or older (`ferro install {name}` installs it again from its registry)"
    )]
    NoFormula {
        id: i64,
        name: String,
        version: String,
    },
    #[error(
        "{name} needs {}, which is not installed any more: `ferro install {}` first",
        .needs.join(", "), .needs.join(" ")
    )]
    NeedsGone { name: String, needs: Vec<String> },
    #[error("{name} changed since operation #{id} ({now}): undo the later operations first")]
    ChangedSince { id: i64, name: String, now: String },
    #[error(
        "{0} was left halfway by an installation that was stopped: \
         `ferro brew reinstall {0}` installs it again"
    )]
    Halfway(String),
    #[error(
        "the last command left as it is what it replaced: {name} {version} is beside {kept}, and \
         `ferro switch {name} {kept}` goes back to it{before}"
    )]
    BesideSince {
        id: i64,
        name: String,
        version: String,
        kept: String,
        before: String,
    },
    #[error("{0} changed since this was decided, and nothing was done: run the command again")]
    Outdated(String),
    #[error("another FERRO is changing this installation: try again when it is done")]
    Busy,
    #[error("cannot {action} {path}: {source}")]
    Io {
        action: &'static str,
        path: String,
        #[source]
        source: std::io::Error,
    },
}

impl From<ferro_brew::BrewError> for Error {
    fn from(error: ferro_brew::BrewError) -> Error {
        Error::Homebrew(Box::new(error))
    }
}

fn not_updated(failed: usize, policy: Option<&str>) -> String {
    let registries = match failed {
        0 => None,
        1 => Some("1 registry".to_owned()),
        _ => Some(format!("{failed} registries")),
    };
    let registries = registries.map(|registries| {
        format!("{registries} could not be refreshed (they keep their previous formulas)")
    });
    let said = registries.into_iter().chain(policy.map(str::to_owned));
    said.collect::<Vec<_>>().join("; ")
}

/// The applications that did not fail with the others.
fn others(done: &[crate::CaskDone], what: &str) -> String {
    let names: Vec<&str> = done.iter().map(|done| &*done.name).collect();
    match names.is_empty() {
        true => String::new(),
        false => format!("\n{what} all the same: {}", names.join(", ")),
    }
}

/// How to have the others all the same.
fn without(missing: &[(String, String)]) -> String {
    match missing {
        [(name, _)] => format!("`--without {name}` leaves it out"),
        [(name, _), ..] => {
            format!("`--without {name}`, and the same for each, leaves them out")
        }
        [] => String::new(),
    }
}
