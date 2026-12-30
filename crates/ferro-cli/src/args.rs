//! The commands and their options.

use std::sync::LazyLock;

use clap::{Parser, Subcommand};

/// What `ferro version`, `--version` and `-V` print after the name.
pub static VERSION: LazyLock<String> = LazyLock::new(|| {
    format!(
        "{} ({})",
        ferro_core::VERSION,
        crate::ferro_platform_description()
    )
});

#[derive(Debug, Parser)]
#[command(
    name = "ferro",
    about = "FERRO — the Rust-native package manager. Forge your environment.",
    version = VERSION.as_str(),
    arg_required_else_help = true,
    propagate_version = false
)]
pub struct Cli {
    /// Only show errors
    #[arg(short, long, global = true, conflicts_with = "verbose")]
    pub quiet: bool,
    /// Show what FERRO does, step by step
    #[arg(short, long, global = true)]
    pub verbose: bool,
    /// Print the result as JSON
    #[arg(long, global = true)]
    pub json: bool,
    /// Run in this isolated profile (`default`: the default environment), without
    /// switching to it
    #[arg(long, global = true, value_name = "NAME")]
    pub profile: Option<String>,
    /// Explain what `install`, `upgrade` or `uninstall` would do, step by step and
    /// why, and change nothing
    #[arg(long, global = true)]
    pub explain: bool,
    #[command(subcommand)]
    pub command: Command,
}

/// How to install a completion script, shown by `ferro completions --help`.
const COMPLETIONS_HELP: &str = "Install it:
  bash   ferro completions bash > ~/.local/share/bash-completion/completions/ferro
  zsh    ferro completions zsh > ~/.zfunc/_ferro   (with fpath+=(~/.zfunc) before compinit)
  fish   ferro completions fish > ~/.config/fish/completions/ferro.fish";

/// How the versions of a directory work, shown by `ferro use --help`.
const USE_HELP: &str = "ferro.toml, in the directory:
  [tools]
  go = \"1.26\"        the newest 1.26.x installed
  ripgrep = \"latest\"  the newest installed

It holds for the directory and those under it; the nearest ferro.toml decides.
With the shell hook (`ferro activate`), the commands follow as you change directory;
without it, `ferro exec -- <command>` runs a command with them.";

/// How to install the hook, shown by `ferro activate --help`.
const ACTIVATE_HELP: &str = "Once, in the file of your shell:
  bash   eval \"$(ferro activate bash)\"       in ~/.bashrc
  zsh    eval \"$(ferro activate zsh)\"        in ~/.zshrc
  fish   ferro activate fish | source          in ~/.config/fish/config.fish

It also puts ~/.ferro/bin on the PATH: it replaces the line that did.";

#[derive(Debug, Subcommand)]
pub enum Command {
    /// Install packages; without any, the versions this directory asks for (ferro.toml)
    Install {
        /// Packages (`ripgrep`, `node@22`, `community/git`) or formula files (`./tool.toml`)
        packages: Vec<String>,
        /// Install again what is installed; replace files FERRO does not know
        #[arg(long, requires = "packages")]
        force: bool,
        /// Install without the dependencies, and report the missing ones
        #[arg(long, requires = "packages")]
        no_dependencies: bool,
        /// Show what would be installed, and change nothing
        #[arg(long)]
        dry_run: bool,
        /// Build the packages from source, even when they have a binary
        #[arg(long, requires = "packages")]
        build_from_source: bool,
        /// Accept the builds from source without asking
        #[arg(short, long)]
        yes: bool,
        /// On an Intel Mac, also take from Homebrew what it no longer compiles for these
        /// Macs, at the last version it compiled: nothing corrects it any more
        #[arg(long, requires = "packages", conflicts_with_all = ["side_by_side", "build_from_source"])]
        last_intel: bool,
        /// Install the versions named (`node@22.11.0`) beside the active ones:
        /// their commands are `<command>@<version>`
        #[arg(long, requires = "packages", conflicts_with_all = ["force", "no_dependencies", "dry_run"])]
        side_by_side: bool,
    },
    /// Choose the version of a package this directory uses: written to its
    /// ferro.toml, installed if it is not (--global: the version used everywhere else)
    #[command(arg_required_else_help = true, after_help = USE_HELP)]
    Use {
        /// `go@1.26`, `go@1`, `ripgrep` (the newest), `community/git@2`
        #[arg(required = true)]
        packages: Vec<String>,
        /// Make it the active version instead: the one every directory uses unless
        /// its ferro.toml says otherwise
        #[arg(short, long)]
        global: bool,
        /// Accept the builds from source without asking
        #[arg(short, long)]
        yes: bool,
    },
    /// Stop choosing the version of a package here (takes it out of ferro.toml)
    #[command(arg_required_else_help = true)]
    Unuse {
        #[arg(required = true)]
        packages: Vec<String>,
    },
    /// The versions this directory uses, and the ferro.toml that asks for each
    Current,
    /// The file a command runs in this directory
    #[command(arg_required_else_help = true)]
    Which { command: String },
    /// Run a command with the versions of this directory, or with those given:
    /// `ferro exec go@1.26 -- go version`
    #[command(visible_alias = "x", arg_required_else_help = true)]
    Exec {
        /// Versions for this run only (`go@1.26`), installed if they are not
        #[arg(value_name = "PACKAGE@VERSION")]
        packages: Vec<String>,
        /// The command and its arguments, after `--`
        #[arg(last = true, required = true, value_name = "COMMAND")]
        command: Vec<String>,
        /// Accept the builds from source without asking
        #[arg(short, long)]
        yes: bool,
    },
    /// Print the shell hook that makes the versions follow the directory
    #[command(after_help = ACTIVATE_HELP)]
    Activate {
        /// bash, zsh or fish (by default, the one of `SHELL`)
        #[arg(value_enum)]
        shell: Option<crate::shell::Shell>,
    },
    /// What the shell hook evaluates at each prompt
    #[command(hide = true)]
    HookEnv {
        #[arg(value_enum)]
        shell: crate::shell::Shell,
    },
    /// Remove installed packages (`name@version`: a version kept side by side)
    #[command(visible_aliases = ["remove", "rm"], arg_required_else_help = true)]
    Uninstall {
        #[arg(required = true)]
        packages: Vec<String>,
        /// Remove even when other packages need it
        #[arg(long)]
        force: bool,
        /// Show what would be removed, and what that runs, and change nothing
        #[arg(short = 'n', long)]
        dry_run: bool,
        /// Accept what removing an application runs (a program of its own, commands of the
        /// administrator), which is shown, without asking
        #[arg(long)]
        yes: bool,
    },
    /// List the installed packages
    #[command(visible_alias = "ls")]
    List {
        /// Show the versions
        #[arg(long)]
        versions: bool,
        /// Show what each package needs, and which were installed as dependencies
        #[arg(long)]
        dependencies: bool,
        /// Show the day each version was published, the oldest first, of the packages asked
        /// for by name (with --dependencies: of all)
        #[arg(long)]
        released: bool,
    },
    /// Show what is known about a package
    Info {
        /// A package (`ripgrep`) or a formula file (`./tool.toml`)
        package: String,
    },
    /// Search the registries
    Search {
        /// Words of a name or a description; nothing lists every package
        query: Option<String>,
        /// Only the packages of a category (`search`, `json`…)
        #[arg(long)]
        category: Option<String>,
    },
    /// List the installed packages that have a newer version
    Outdated,
    /// Upgrade installed packages to their newest version
    Upgrade {
        /// The packages to upgrade; none (or --all) upgrades everything
        packages: Vec<String>,
        /// Upgrade every installed package
        #[arg(long, conflicts_with = "packages")]
        all: bool,
        /// Show what would be upgraded, and change nothing
        #[arg(long)]
        dry_run: bool,
        /// Accept the builds from source without asking
        #[arg(short, long)]
        yes: bool,
    },
    /// The packages of Homebrew, and Homebrew itself: install them, take over from it,
    /// give it back. Every command of `brew` people use works here
    #[command(arg_required_else_help = true)]
    Brew {
        #[command(flatten)]
        kind: BrewKind,
        #[command(subcommand)]
        command: BrewCommand,
    },
    /// Hold a package at its installed version (`node`, or `node@22` to check it)
    #[command(arg_required_else_help = true)]
    Pin { package: String },
    /// Release a pinned package
    #[command(arg_required_else_help = true)]
    Unpin { package: String },
    /// List the pinned packages
    Pins,
    /// Remove the dependencies nothing needs any more
    Autoremove {
        /// Show what would be removed, and change nothing
        #[arg(long)]
        dry_run: bool,
    },
    /// Remove leftovers of interrupted operations and unused cached artifacts
    Cleanup {
        /// Also remove the cached artifacts of installed packages
        #[arg(long)]
        all: bool,
        /// Show what would be removed, and change nothing
        #[arg(long)]
        dry_run: bool,
    },
    /// Manage the cache of downloaded artifacts
    Cache {
        #[command(subcommand)]
        command: CacheCommand,
    },
    /// Refresh the official catalog and the registries added with `ferro tap add`
    Update {
        /// One registry; none refreshes them all
        tap: Option<String>,
    },
    /// Write down the environment, and reproduce it elsewhere (Ferrofile.toml)
    Bundle {
        #[command(subcommand)]
        command: BundleCommand,
    },
    /// Keep a copy of packages, to install them without the servers they come from
    #[command(after_help = MIRROR_HELP)]
    Mirror {
        #[command(subcommand)]
        command: MirrorCommand,
    },
    /// The active version of a package, and the versions kept beside it
    #[command(arg_required_else_help = true)]
    Versions { package: String },
    /// Make a version kept side by side the active one
    #[command(arg_required_else_help = true)]
    Switch { package: String, version: String },
    /// Save environments under a name, and switch between them
    Profile {
        #[command(subcommand)]
        command: ProfileCommand,
    },
    /// Run packages in the background (systemd on Linux, launchd on macOS)
    Services {
        #[command(subcommand)]
        command: ServicesCommand,
    },
    /// Write and check formulas
    Formula {
        #[command(subcommand)]
        command: FormulaCommand,
    },
    /// Create signing keys, for registries you publish
    Key {
        #[command(subcommand)]
        command: KeyCommand,
    },
    /// Add, list and remove registries
    Tap {
        #[command(subcommand)]
        command: TapCommand,
    },
    /// Undo the last operation, the last of a package, the whole last command (--all),
    /// or the one given. For packages of Homebrew, always the whole last command. Nothing older
    /// is undone in its place: it is named with --transaction
    Rollback {
        /// Undo the last operation of this package
        #[arg(conflicts_with_all = ["transaction", "all"])]
        package: Option<String>,
        /// The number of the operation to undo (see `ferro history`); with --all, every
        /// operation of the command that did it
        #[arg(long, value_name = "ID")]
        transaction: Option<i64>,
        /// Undo every operation of the last command (an installation of several
        /// packages, an upgrade, a sync)
        #[arg(long)]
        all: bool,
        /// Leave this package of Homebrew, or application, as it is, and what cannot come back
        /// without it (repeatable)
        #[arg(long, value_name = "PACKAGE")]
        without: Vec<String>,
        /// Show what would be done, and change nothing
        #[arg(long)]
        dry_run: bool,
        /// Accept a build from source, and what changes of Homebrew's, without asking
        #[arg(short, long)]
        yes: bool,
    },
    /// Verify what is installed: every file against its SHA-256, commands,
    /// dependencies, trust (--deep: against the registry, and the attestation again)
    Verify {
        /// The packages to verify; none verifies them all
        packages: Vec<String>,
        /// A package to verify (the same as naming it)
        #[arg(long = "package", value_name = "PACKAGE")]
        package: Vec<String>,
        /// Also against the artifact of the registry, verified again, and the build
        /// attestation verified again (downloads what is not cached)
        #[arg(long)]
        deep: bool,
        /// Also run the test commands of their formulas, isolated (no network, nothing of
        /// yours), and look at what processor their programs are made for
        #[arg(long)]
        run: bool,
        /// Accept that these programs run with your rights where FERRO cannot isolate them
        #[arg(long, requires = "run")]
        allow_no_isolation: bool,
    },
    /// Build a package twice from its source and compare, file by file: does this
    /// source always give the same package, and is the installed one it?
    #[command(arg_required_else_help = true)]
    Reproduce {
        /// The packages, or formula files, to build; an installed one, built from
        /// source, is taken in its version and compared too
        #[arg(required = true)]
        packages: Vec<String>,
        /// Accept the builds without asking
        #[arg(short, long)]
        yes: bool,
        /// When both builds agree, write the package in this directory, as an archive to
        /// publish: `ferro formula binaries` writes in the formula where it is
        #[arg(long, value_name = "DIRECTORY")]
        pack: Option<std::path::PathBuf>,
    },
    /// Keep a package that is no longer what was installed from running, until it
    /// is looked at: `ferro quarantine <package>`, `inspect`, `restore`, `list`
    #[command(args_conflicts_with_subcommands = true)]
    Quarantine {
        #[command(subcommand)]
        command: Option<QuarantineCommand>,
        /// The package to put in quarantine
        package: Option<String>,
        /// Why (by default, what `ferro verify` found)
        #[arg(long)]
        reason: Option<String>,
    },
    /// The rules of this environment (policy.toml), or those of a company, carried by its
    /// registry: registries, packages, versions, attestations, platforms, builds, services
    Policy {
        #[command(subcommand)]
        command: PolicyCommand,
    },
    /// Snapshots of the whole environment: packages at their versions, registries,
    /// pins, running services, the machine
    Snapshot {
        #[command(subcommand)]
        command: SnapshotCommand,
    },
    /// Remove what is not needed, counted first: leftovers, unused artifacts,
    /// orphan dependencies, old snapshots (--deep: more)
    Clean {
        /// Show what would go and the space it holds, and remove nothing
        #[arg(long)]
        dry_run: bool,
        /// Also the artifacts of installed packages, the build cache and build logs
        #[arg(long)]
        deep: bool,
        /// Remove without asking
        #[arg(short, long)]
        yes: bool,
    },
    /// Show the history of operations
    History {
        /// How many operations to show
        #[arg(long, default_value_t = 20)]
        limit: u32,
    },
    /// Check the installation and its environment (PATH, duplicates, dependencies,
    /// permissions, disk, leftovers, architecture), and propose corrections
    Doctor {
        /// Only these checks (see `--list-checks`)
        #[arg(value_name = "CHECK")]
        checks: Vec<String>,
        /// The names of the checks, and nothing else
        #[arg(long, conflicts_with_all = ["checks", "fix", "report"])]
        list_checks: bool,
        /// Apply the corrections FERRO proposes, after showing them
        #[arg(long)]
        fix: bool,
        /// Apply them without asking
        #[arg(short, long, requires = "fix")]
        yes: bool,
        /// Write what someone who helps needs to know, without what is your own (login,
        /// addresses, private registries), to read and give yourself; `-`: show it
        #[arg(
            long,
            value_name = "FILE",
            num_args = 0..=1,
            default_missing_value = "ferro-report.md",
            conflicts_with_all = ["fix", "checks"]
        )]
        report: Option<std::path::PathBuf>,
    },
    /// Why a package is installed: what needs it, where it comes from, what its
    /// removal would touch
    #[command(arg_required_else_help = true)]
    Why {
        package: String,
        /// The tree of what it needs
        #[arg(long, conflicts_with = "reverse")]
        tree: bool,
        /// The tree of what needs it
        #[arg(long)]
        reverse: bool,
    },
    /// What needs what among all that is installed, and what stands out: dependencies
    /// shared, missing, in a circle, on their way out
    Graph(GraphArgs),
    /// Check that installed packages are what was installed, and where they come from
    Audit {
        /// The packages to audit; none audits them all
        packages: Vec<String>,
        /// Also compare with the artifact of their registry, verified again (from
        /// the cache, or downloaded): finds a change hidden in FERRO's database too
        #[arg(long)]
        deep: bool,
        /// Instead, list the known vulnerabilities of what is installed, dependencies
        /// and packages of Homebrew included. Asks OSV (https://osv.dev) about the public
        /// projects of the packages: it is told their names, not the versions installed,
        /// and nothing about packages of your own registries, taps or files. Exits with 3
        /// when there are some
        #[arg(long, conflicts_with = "deep")]
        vulnerabilities: bool,
        /// With `--vulnerabilities --json`: the packages of Homebrew alone, in the form of
        /// `brew vulns --json`; exits with 1 when there are some
        #[arg(long, requires = "vulnerabilities")]
        as_homebrew: bool,
        /// With `--vulnerabilities`: also what a Brewfile lists (`./Brewfile` by default), and
        /// is installed
        #[arg(
            long,
            value_name = "FILE",
            num_args = 0..=1,
            require_equals = true,
            default_missing_value = "Brewfile",
            requires = "vulnerabilities"
        )]
        brewfile: Option<std::path::PathBuf>,
        /// With `--vulnerabilities`: only those rated so, or worse, and those nobody rated
        #[arg(long, value_name = "LEVEL", requires = "vulnerabilities", ignore_case = true,
              value_parser = ["low", "medium", "high", "critical"])]
        severity: Option<String>,
        /// With `--vulnerabilities`: only those that a published version corrects, or is
        /// said to
        #[arg(
            long,
            requires = "vulnerabilities",
            conflicts_with = "no_fix_available"
        )]
        fix_available: bool,
        /// With `--vulnerabilities`: only those that no published version is said to correct
        #[arg(long, requires = "vulnerabilities")]
        no_fix_available: bool,
    },
    /// Write what is installed as a bill of materials (SBOM) that others read: every
    /// package, version, licence, address, SHA-256 and dependency
    Sbom {
        /// The packages to write, with all they need; none writes everything
        packages: Vec<String>,
        /// The standard to follow
        #[arg(long, value_enum, default_value = "spdx")]
        format: crate::sbom::Format,
        /// The file to write (`x.spdx.json`, `x.cdx.json`), instead of showing it
        #[arg(short, long, value_name = "FILE")]
        output: Option<std::path::PathBuf>,
    },
    /// Watch the installed packages: report, as it happens, a file changed, gone or
    /// added, a command that leads elsewhere, a package installed, upgraded or
    /// removed
    Watch {
        /// The packages to watch (all of them by default)
        packages: Vec<String>,
        /// Seconds between two looks
        #[arg(long, default_value_t = 5, value_parser = clap::value_parser!(u64).range(1..))]
        interval: u64,
        /// Look once and stop (exit code 1 when an installed file is not what was
        /// installed)
        #[arg(long)]
        once: bool,
        /// Put a package whose files change in quarantine at once
        #[arg(long)]
        quarantine: bool,
    },
    /// The environment variables FERRO gives a shell here, each with its reason;
    /// written out for a shell, or compared
    Env {
        #[command(subcommand)]
        command: Option<EnvCommand>,
    },
    /// Conflicts between the installed packages (commands, dependencies, pins,
    /// registries), or with the packages given, before installing them
    Conflict {
        /// Packages to check before installing them
        packages: Vec<String>,
    },
    /// Read and change the settings
    Config {
        #[command(subcommand)]
        command: ConfigCommand,
    },
    /// The interactive interface in the terminal: packages, upgrades, services
    Ui,
    /// The window on the packages: installs FERRO Desktop, which FERRO's CI built and signed,
    /// then opens it
    Desktop {
        /// Only say whether a newer FERRO Desktop is published
        #[arg(long, conflicts_with_all = ["remove", "no_open", "yes"])]
        check: bool,
        /// Take FERRO Desktop away; the packages stay
        #[arg(long, conflicts_with = "no_open")]
        remove: bool,
        /// Install it, or update it, without opening it
        #[arg(long)]
        no_open: bool,
        /// Do not ask before installing it
        #[arg(short, long)]
        yes: bool,
    },
    /// The packages for an interface that is another program: it asks and is told through
    /// pipes, one JSON message a line
    #[command(hide = true)]
    Session,
    /// FERRO itself: update it to the binary its CI built and signed
    #[command(name = "self")]
    FerroSelf {
        #[command(subcommand)]
        command: SelfCommand,
    },
    /// Show the version of FERRO
    Version,
    /// Print the completion script of a shell (bash, zsh, fish, elvish, powershell)
    #[command(arg_required_else_help = true, after_help = COMPLETIONS_HELP)]
    Completions {
        /// The shell
        shell: clap_complete::Shell,
        /// For the words of `brew` (bash, zsh, fish)
        #[arg(long)]
        brew: bool,
    },
}

/// The kind of what is trusted.
#[derive(Clone, Copy, Debug, clap::Args)]
#[group(multiple = false)]
pub struct TrustKind {
    /// Sources alone
    #[arg(long, alias = "taps")]
    pub tap: bool,
    /// Packages alone
    #[arg(long, alias = "formulae")]
    pub formula: bool,
    /// Applications alone
    #[arg(long, alias = "casks")]
    pub cask: bool,
    /// Commands alone
    #[arg(long, alias = "commands")]
    pub command: bool,
}

#[derive(Debug, clap::Args)]
pub struct GraphArgs {
    /// Only these packages and what they need
    pub packages: Vec<String>,
    /// What needs them, rather than what they need
    #[arg(long, requires = "packages")]
    pub reverse: bool,
    /// Draw the whole graph, however long it is
    #[arg(long)]
    pub tree: bool,
    /// Write it for Graphviz (dot) or Mermaid, or as JSON
    #[arg(long, value_enum, conflicts_with = "tree")]
    pub format: Option<GraphFormat>,
    /// What upgrading them (all that is outdated, without any) changes for the others
    #[arg(long, conflicts_with_all = ["reverse", "tree", "format"])]
    pub upgrade: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, clap::ValueEnum)]
pub enum GraphFormat {
    Dot,
    Mermaid,
    Json,
}

#[derive(Debug, Subcommand)]
pub enum TapCommand {
    /// Every registry, with its formulas
    List,
    /// Add a registry: a Git repository or an archive (HTTPS), or a directory
    #[command(arg_required_else_help = true)]
    Add {
        /// Its name, used to choose it (`ferro install <name>/<package>`)
        name: String,
        /// `https://…/registry.git`, `https://…/registry.tar.gz`, or a directory
        source: String,
        /// The public key it is signed with (`ed25519:…`): it is used only while its
        /// signature holds. Several `--key`: it must be signed by as many of them as
        /// `--threshold` says
        #[arg(long, value_name = "PUBLIC_KEY")]
        key: Vec<String>,
        /// How many of the keys must have signed it (all of them by default)
        #[arg(long, value_name = "N", requires = "key")]
        threshold: Option<usize>,
    },
    /// Check the signature of a signed registry now
    #[command(arg_required_else_help = true)]
    Verify { name: String },
    /// Show or change the trust policy of a registry
    #[command(arg_required_else_help = true)]
    Policy {
        name: String,
        /// Whether its formulas may be built from source
        #[arg(long, value_name = "allow|deny", value_parser = ["allow", "deny"])]
        builds: Option<String>,
        /// The hosts its artifacts may come from, comma-separated (their subdomains
        /// too); `any` for any HTTPS host
        #[arg(long, value_name = "HOSTS", value_delimiter = ',')]
        hosts: Option<Vec<String>>,
        /// `declared`: its artifacts must come from the repository their formula
        /// declares (or the package registry the project publishes to); `any`: from
        /// anywhere its hosts allow
        #[arg(long, value_name = "any|declared", value_parser = ["any", "declared"])]
        provenance: Option<String>,
    },
    /// Change the keys a registry is signed with (it must verify with the new ones)
    #[command(arg_required_else_help = true)]
    Key {
        name: String,
        /// The new public keys (`ed25519:…`)
        #[arg(required_unless_present = "remove", conflicts_with = "remove")]
        key: Vec<String>,
        /// How many of the keys must have signed it (all of them by default)
        #[arg(long, value_name = "N", conflicts_with = "remove")]
        threshold: Option<usize>,
        /// Make the registry unsigned again
        #[arg(long)]
        remove: bool,
    },
    /// Sign a registry you publish (writes ferro-registry.toml and ferro-registry.sig)
    #[command(arg_required_else_help = true)]
    Sign {
        /// The registry: a directory with `formulas/`
        directory: std::path::PathBuf,
        /// The file of the secret key (`ferro key generate`)
        #[arg(long, value_name = "FILE")]
        key: std::path::PathBuf,
        /// How many days the signature is valid: sign again before
        #[arg(long, default_value_t = 90, value_parser = clap::value_parser!(u32).range(1..=3650))]
        days: u32,
        /// Add this key's signature to the registry (or to the delegation) as it is
        /// signed (for several keys), instead of signing it anew
        #[arg(long, conflicts_with = "days")]
        add: bool,
        /// Sign the manifest of this delegation, with its delegated key
        #[arg(long, value_name = "NAME")]
        delegation: Option<String>,
    },
    /// Withdraw a version, or a package, of a registry you publish: it is refused from
    /// then on, and those who have it are told why (sign the registry afterwards)
    #[command(arg_required_else_help = true)]
    Withdraw {
        /// The registry: a directory with `formulas/`
        directory: std::path::PathBuf,
        /// `<package>@<version>`, or `<package>` for all of it
        package: String,
        /// Why, for those who have it: one line, without any address
        #[arg(long, value_name = "TEXT", required_unless_present = "undo")]
        reason: Option<String>,
        /// `broken`: it does not work as it should; `dangerous`: it harms who has it
        #[arg(long, value_name = "broken|dangerous", value_parser = ["broken", "dangerous"], default_value = "broken")]
        severity: String,
        /// The version to use in its place: one of this package that the registry offers
        #[arg(long, value_name = "VERSION")]
        instead: Option<String>,
        /// Take the withdrawal back (its formula is to be put back by hand)
        #[arg(long, conflicts_with_all = ["reason", "severity", "instead"])]
        undo: bool,
    },
    /// Delegate packages of a registry you publish to another key (signs the
    /// registry with your key)
    #[command(arg_required_else_help = true)]
    Delegate {
        /// The registry: a directory with `formulas/`
        directory: std::path::PathBuf,
        /// The name of the delegation (lowercase letters, digits and -)
        name: String,
        /// The public key the packages are delegated to (`ed25519:…`); several
        /// `--to`: as many of them as `--threshold` says must sign
        #[arg(long, value_name = "PUBLIC_KEY", required_unless_present = "remove")]
        to: Vec<String>,
        /// How many of the keys must sign (all of them by default)
        #[arg(long, value_name = "N", requires = "to")]
        threshold: Option<usize>,
        /// A delegation of this delegation (signed with one of its keys), instead of
        /// the registry's keys
        #[arg(long, value_name = "DELEGATION")]
        under: Option<String>,
        /// The packages, comma-separated: names, or prefixes ending with `*`
        #[arg(long, value_delimiter = ',', required_unless_present = "remove")]
        packages: Vec<String>,
        /// Remove the delegation: its packages are signed by the registry's keys again
        #[arg(long, conflicts_with_all = ["to", "packages"])]
        remove: bool,
        /// The file of the registry's secret key
        #[arg(long, value_name = "FILE")]
        key: std::path::PathBuf,
        /// How many days the signature is valid: sign again before
        #[arg(long, default_value_t = 90, value_parser = clap::value_parser!(u32).range(1..=3650))]
        days: u32,
    },
    /// Announce new keys for a registry you publish: signed by the keys it
    /// replaces, then by the new ones (`--add`); its users follow it
    #[command(arg_required_else_help = true)]
    Rotate {
        /// The registry: a directory with `formulas/`
        directory: std::path::PathBuf,
        /// The new public keys (`ed25519:…`)
        #[arg(long, value_name = "PUBLIC_KEY", required_unless_present = "add")]
        to: Vec<String>,
        /// How many of the new keys must sign (all of them by default)
        #[arg(long, value_name = "N", requires = "to")]
        threshold: Option<usize>,
        /// Add this key's signature to the last rotation
        #[arg(long, conflicts_with_all = ["to", "threshold"])]
        add: bool,
        /// The file of the secret key that signs
        #[arg(long, value_name = "FILE")]
        key: std::path::PathBuf,
    },
    /// Remove a registry (the packages installed from it stay)
    #[command(arg_required_else_help = true)]
    Remove {
        name: String,
        /// Remove it even while packages installed from it remain
        #[arg(long)]
        force: bool,
    },
    /// What is known about a registry
    #[command(arg_required_else_help = true)]
    Info { name: String },
    /// Refresh the registries (the same as `ferro update`)
    Update { name: Option<String> },
}

const MIRROR_HELP: &str = "\
A mirror is a directory of plain files, on a disk or on a static server of yours. A FERRO
uses one once it is told where it is:

  ferro config set download.mirror /media/disk/mirror      before the network
  ferro config set download.mirror_only true               instead of the network";

#[derive(Debug, Subcommand)]
pub enum MirrorCommand {
    /// Make a mirror in a new directory
    #[command(arg_required_else_help = true)]
    Create {
        directory: std::path::PathBuf,
        /// Packages (`ripgrep`, `homebrew/cmake`, `homebrew/cask/firefox`), with all they
        /// need; without any, what is installed here
        packages: Vec<String>,
        /// For this system (`arm64_tahoe`, `x86_64_linux`), and not this one; can be repeated
        #[arg(long, value_name = "SYSTEM")]
        system: Vec<String>,
        /// Show what would be downloaded, and write nothing there
        #[arg(long)]
        dry_run: bool,
        /// Download without asking
        #[arg(short, long)]
        yes: bool,
    },
    /// Bring a mirror to the versions of today, or finish what was interrupted
    #[command(arg_required_else_help = true)]
    Update {
        directory: std::path::PathBuf,
        /// Packages to add to those it has
        packages: Vec<String>,
        /// A system to add to those it is for; can be repeated
        #[arg(long, value_name = "SYSTEM")]
        system: Vec<String>,
        /// A system it is no longer for: what only that one needed is removed; can be repeated
        #[arg(long, value_name = "SYSTEM")]
        without_system: Vec<String>,
        /// Also remove the files that nothing needs any more
        #[arg(long)]
        prune: bool,
        /// Show what would be downloaded, and change nothing
        #[arg(long)]
        dry_run: bool,
        /// Download without asking
        #[arg(short, long)]
        yes: bool,
    },
    /// What a mirror has, and what it lacks
    #[command(arg_required_else_help = true)]
    Show {
        /// A directory, or an https address
        mirror: String,
    },
    /// Read every file and signature of a mirror (exit code 1 when one is not good)
    #[command(arg_required_else_help = true)]
    Verify { directory: std::path::PathBuf },
}

#[derive(Debug, Subcommand)]
pub enum BundleCommand {
    /// Write the installed packages, their versions and registries to a bundle
    Export {
        /// The bundle to write (`-`: the standard output)
        #[arg(default_value = "Ferrofile.toml")]
        file: std::path::PathBuf,
    },
    /// Install the packages of a bundle, at their versions (adds its registries)
    #[command(alias = "install")]
    Import {
        #[arg(default_value = "Ferrofile.toml")]
        file: std::path::PathBuf,
        /// Show what would be done, and change nothing
        #[arg(long)]
        dry_run: bool,
        /// Accept the builds from source without asking
        #[arg(short, long)]
        yes: bool,
    },
    /// Compare the installed packages with a bundle (exit code 1 when they differ)
    Diff {
        #[arg(default_value = "Ferrofile.toml")]
        file: std::path::PathBuf,
    },
    /// Write a portable bundle: the bundle, every artifact and its attestation, in
    /// one file that installs without a network (`bundle import <file>`)
    Pack {
        /// The file to write
        #[arg(short, long, default_value = "ferro-bundle.tar.gz")]
        output: std::path::PathBuf,
        /// The artifacts of the four platforms, not only those of this machine
        #[arg(long)]
        all_platforms: bool,
    },
    /// Make the installed packages those of a bundle
    Sync {
        #[arg(default_value = "Ferrofile.toml")]
        file: std::path::PathBuf,
        /// Also remove the packages the bundle does not have
        #[arg(long)]
        prune: bool,
        /// Show what would be done, and change nothing
        #[arg(long)]
        dry_run: bool,
        /// Accept the builds from source without asking
        #[arg(short, long)]
        yes: bool,
    },
}

#[derive(Debug, Subcommand)]
pub enum ProfileCommand {
    /// The isolated profiles (* the one in use), then the saved environments
    List,
    /// Create an isolated profile: its own packages, versions, settings, registries
    /// and services
    #[command(arg_required_else_help = true)]
    Create {
        name: String,
        /// What it is for
        #[arg(long, default_value = "")]
        description: String,
    },
    /// Use an isolated profile from now on (`default`: the default environment)
    #[command(arg_required_else_help = true)]
    Switch { name: String },
    /// The isolated profile in use
    Current,
    /// Delete an isolated profile and everything it installed (its services stopped)
    #[command(arg_required_else_help = true)]
    Delete {
        name: String,
        /// Delete without asking
        #[arg(short, long)]
        yes: bool,
    },
    /// Save the environment as it is under a name
    #[command(arg_required_else_help = true)]
    Save { name: String },
    /// Make a profile the environment: install its packages at their versions and
    /// remove the others; without a name, the Ferrofile.toml of the project
    Use {
        name: Option<String>,
        /// Keep the installed packages the profile does not have
        #[arg(long)]
        keep: bool,
        /// Show what would be done, and change nothing
        #[arg(long)]
        dry_run: bool,
        /// Accept the builds from source without asking
        #[arg(short, long)]
        yes: bool,
    },
    /// Compare the environment with a profile (exit code 1 when they differ)
    Diff { name: Option<String> },
    /// Print a profile (a bundle)
    Show { name: Option<String> },
    /// Forget a saved profile (the installed packages stay)
    #[command(arg_required_else_help = true)]
    Remove { name: String },
}

#[derive(Debug, Subcommand)]
pub enum PolicyCommand {
    /// The policies in force, that of the machine (/etc/ferro/policy.toml), the one that is
    /// followed and that of this environment, and where they come from
    Show,
    /// Check the policies in force (or --file alone) against all that is here: the packages, those
    /// of Homebrew, the versions kept, the services (exit code 1 when something breaks it)
    Test {
        #[arg(long)]
        file: Option<std::path::PathBuf>,
    },
    /// Make a policy file the policy of this environment (a machine, a profile, a team)
    #[command(arg_required_else_help = true)]
    Apply {
        file: std::path::PathBuf,
        /// Apply it even when something here breaks it (it stays, and is reported by
        /// `ferro policy test` and `ferro doctor`)
        #[arg(long)]
        force: bool,
    },
    /// Remove the policy of this environment (that of the machine and the one that is followed
    /// stay)
    Clear,
    /// Put in force, for every profile, the policy that a signed registry carries
    /// (formulas/RULES.policy); `ferro update` then takes the newer ones
    #[command(arg_required_else_help = true)]
    Follow {
        /// A registry added with `ferro tap add --key`
        registry: String,
        /// Accept these rules and these keys without asking
        #[arg(short, long)]
        yes: bool,
    },
    /// Stop following the policy of a registry, whichever it is
    Unfollow {
        /// Do not ask
        #[arg(short, long)]
        yes: bool,
    },
}

#[derive(Debug, Subcommand)]
pub enum QuarantineCommand {
    /// Verify a package deeply and show the report, changing nothing
    #[command(arg_required_else_help = true)]
    Inspect { package: String },
    /// Take a package out of quarantine: its commands and permissions back
    #[command(arg_required_else_help = true)]
    Restore { package: String },
    /// The packages in quarantine
    List,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, clap::ValueEnum)]
pub enum SnapshotFormat {
    Toml,
    Json,
}

#[derive(Debug, Subcommand)]
pub enum SnapshotCommand {
    /// Take a snapshot of the environment (by default named after the date)
    Create { name: Option<String> },
    /// The saved snapshots, the most recent first
    List,
    /// Print a snapshot
    #[command(arg_required_else_help = true)]
    Show { name: String },
    /// Make the environment what a snapshot says (a name, or --file), and start its
    /// services again
    Restore {
        name: Option<String>,
        /// A snapshot (or bundle) file, from this machine or another one
        #[arg(long, conflicts_with = "name")]
        file: Option<std::path::PathBuf>,
        /// Leave this package of Homebrew, or application, as it is, and what cannot come back
        /// without it (repeatable)
        #[arg(long, value_name = "PACKAGE")]
        without: Vec<String>,
        /// Show what would change, and change nothing
        #[arg(long)]
        dry_run: bool,
        /// Accept the builds from source, and what changes of Homebrew's, without asking
        #[arg(short, long)]
        yes: bool,
    },
    /// Write a snapshot as TOML or JSON (to a file with -o)
    #[command(arg_required_else_help = true)]
    Export {
        name: String,
        #[arg(long, value_enum, default_value = "toml")]
        format: SnapshotFormat,
        #[arg(short, long)]
        output: Option<std::path::PathBuf>,
    },
    /// Forget a snapshot (the installed packages stay)
    #[command(arg_required_else_help = true)]
    Remove { name: String },
}

#[derive(Debug, Subcommand)]
pub enum ServicesCommand {
    /// The installed packages that have a service, and what each one is doing
    List,
    /// What the service of a package runs, and the file of the service manager
    #[command(arg_required_else_help = true)]
    Info { package: String },
    /// Start a service, now and at every login
    #[command(arg_required_else_help = true)]
    Start { package: String },
    /// Stop a service: it no longer starts at login
    #[command(arg_required_else_help = true)]
    Stop { package: String },
    /// Start a service again
    #[command(arg_required_else_help = true)]
    Restart { package: String },
}

#[derive(Debug, Subcommand)]
pub enum EnvCommand {
    /// The variables, the directories on the PATH and the versions of a directory
    Show {
        /// The directory (the current one by default)
        #[arg(long)]
        dir: Option<std::path::PathBuf>,
    },
    /// Write the variables for a shell, a .env file or as JSON
    Export {
        #[arg(long)]
        dir: Option<std::path::PathBuf>,
        /// sh, bash, zsh, fish, dotenv or json
        #[arg(long, default_value = "sh", value_parser = ["sh", "bash", "zsh", "fish", "dotenv", "json"])]
        format: String,
    },
    /// Compare with the environment of this shell, or of another directory (exit
    /// code 1 when they differ)
    Diff {
        #[arg(long)]
        dir: Option<std::path::PathBuf>,
        /// The other directory
        #[arg(long)]
        with: Option<std::path::PathBuf>,
    },
}

#[derive(Debug, Subcommand)]
pub enum SelfCommand {
    /// Replace this ferro with the newest binary published (GitHub Pages, then its
    /// mirror), after checking its SHA-256 and that FERRO's CI signed it
    Update {
        /// Only say whether a newer FERRO is published
        #[arg(long)]
        check: bool,
        /// Install the published binary even when it is not newer
        #[arg(long)]
        force: bool,
        /// Do not ask before replacing it
        #[arg(short, long)]
        yes: bool,
    },
}

#[derive(Debug, Subcommand)]
pub enum FormulaCommand {
    /// Check formulas (files, or a directory such as a whole registry): can they be
    /// published? Every problem is said
    #[command(arg_required_else_help = true)]
    #[command(group = clap::ArgGroup::new("further").args(["deep", "run"]).multiple(true))]
    Check {
        #[arg(value_name = "FILE OR DIRECTORY")]
        files: Vec<std::path::PathBuf>,
        /// Also download what they give on every platform: its SHA-256, its commands, its
        /// processor, its build attestation
        #[arg(long)]
        deep: bool,
        /// Also install each one aside, in a home that is thrown away, and run its test
        /// commands, isolated: no network, nothing of yours (--deep is done too)
        #[arg(long)]
        run: bool,
        /// With --run, build from source what has no binary for this machine
        #[arg(long, requires = "run")]
        build: bool,
        /// Ask what the official registry asks: the four platforms, a licence, a homepage,
        /// a repository its artifacts come from, a test command
        #[arg(long)]
        strict: bool,
        /// Only download and run what is not the same in this registry
        #[arg(long, value_name = "DIRECTORY OR ADDRESS", requires = "further")]
        against: Option<String>,
        /// With --run, an added registry that its packages need, beside the official one
        #[arg(long, value_name = "NAME", requires = "run")]
        with: Vec<String>,
        /// Accept that these programs run with your rights where FERRO cannot isolate them
        #[arg(long, requires = "run")]
        allow_no_isolation: bool,
    },
    /// Write a new formula to fill in (<name>.toml)
    #[command(arg_required_else_help = true)]
    New {
        name: String,
        /// Its version
        #[arg(long, default_value = "0.1.0")]
        version: String,
        /// Where to write it (default: <name>.toml)
        #[arg(short, long)]
        output: Option<std::path::PathBuf>,
    },
    /// The SHA-256 of an artifact: a file, or an HTTPS address (downloaded)
    #[command(arg_required_else_help = true)]
    Digest { source: String },
    /// Write in a formula where the archives of `ferro reproduce --pack` are published: they
    /// replace all those it had at this address
    #[command(arg_required_else_help = true)]
    Binaries {
        #[arg(value_name = "FORMULA")]
        file: std::path::PathBuf,
        /// The archives, one for each machine; none: those of this address are taken out
        #[arg(value_name = "ARCHIVE")]
        archives: Vec<std::path::PathBuf>,
        /// The address of the directory they are published in
        #[arg(long, value_name = "https://…")]
        at: String,
    },
    /// Bring formulas (files, or a directory) to the latest release of their project: the
    /// new version in their artifacts' addresses, each artifact downloaded and its SHA-256
    /// recomputed, the formula checked before it is written
    #[command(arg_required_else_help = true)]
    Bump {
        #[arg(value_name = "FILE OR DIRECTORY")]
        files: Vec<std::path::PathBuf>,
        /// This version rather than the latest release (one formula)
        #[arg(long)]
        version: Option<String>,
        /// Only say which formulas have a newer release
        #[arg(long, conflicts_with = "run")]
        check: bool,
        /// Install each new formula aside and run its test commands, isolated: one that
        /// fails is left as it was
        #[arg(long)]
        run: bool,
        /// With --run, build from source what has no binary for this machine
        #[arg(long, requires = "run")]
        build: bool,
        /// With --run, an added registry that its packages need, beside the official one
        #[arg(long, value_name = "NAME", requires = "run")]
        with: Vec<String>,
        /// Accept that these programs run with your rights where FERRO cannot isolate them
        #[arg(long, requires = "run")]
        allow_no_isolation: bool,
        /// Change no formula: ask the project of each package of a registry when its latest
        /// release was, and whether it is archived, moved or gone, and write it in
        /// formulas/PROJECTS.health
        #[arg(long, conflicts_with_all = ["version", "check", "run", "build", "with", "allow_no_isolation"])]
        health: bool,
    },
}

#[derive(Debug, Subcommand)]
pub enum KeyCommand {
    /// Create a signing key in a new file, and show its public key
    #[command(arg_required_else_help = true)]
    Generate { file: std::path::PathBuf },
    /// Show the public key of a signing key
    #[command(arg_required_else_help = true)]
    Public { file: std::path::PathBuf },
}

#[derive(Debug, Subcommand)]
pub enum CacheCommand {
    /// How much the cache holds
    Info,
    /// Every cached artifact, and the package it belongs to
    List,
    /// Remove the artifacts no installed package uses
    Clean,
    /// Remove every cached artifact
    Clear,
}

#[derive(Debug, Subcommand)]
pub enum ConfigCommand {
    /// Show every setting
    List,
    /// Show one setting
    Get { key: String },
    /// Change a setting
    Set { key: String, value: String },
    /// Put every setting back to its default
    Reset,
    /// Show where the configuration file is
    Path,
}

/// `ferro brew …`, with the words of Homebrew.
#[derive(Debug, Subcommand)]
pub enum BrewCommand {
    /// Install what a Brewfile lists, check it, or write one of this machine
    Bundle {
        #[command(subcommand)]
        command: Option<BrewBundleCommand>,
        /// The Brewfile (`./Brewfile` by default)
        #[arg(long, global = true, value_name = "FILE")]
        file: Option<std::path::PathBuf>,
        /// The one of the user, `~/.Brewfile`
        #[arg(short, long, global = true, conflicts_with = "file")]
        global: bool,
        /// Run the commands the file asks for, and what its applications run, without asking
        #[arg(short, long, global = true)]
        yes: bool,
        #[command(flatten)]
        with: BrewBundleWith,
    },
    /// What FERRO finds of Homebrew here, and what it does with each package
    Status,
    /// Install packages, with all they need
    #[command(arg_required_else_help = true)]
    Install {
        #[arg(required = true)]
        packages: Vec<String>,
        /// Also an application whose place is taken: what is there is moved aside, and kept
        #[arg(short, long)]
        force: bool,
        /// Replace the files in the way of its links (they are kept aside)
        #[arg(long)]
        overwrite: bool,
        /// Show what would be installed, and change nothing
        #[arg(short = 'n', long)]
        dry_run: bool,
        /// What these packages need, and not them
        #[arg(long, conflicts_with_all = ["last_intel", "as_dependency"])]
        only_dependencies: bool,
        /// As what another one needs: `ferro brew autoremove` removes them when nothing does
        #[arg(long, conflicts_with = "last_intel")]
        as_dependency: bool,
        /// Leave their commands out of the prefix: `ferro brew link` puts them there later
        #[arg(long, conflicts_with = "last_intel")]
        skip_link: bool,
        /// Leave what finishes their installation for later: `ferro brew postinstall` does it
        #[arg(long)]
        skip_post_install: bool,
        /// On an Intel Mac, also take what Homebrew no longer compiles for these Macs, at
        /// the last version it compiled: nothing corrects it any more
        #[arg(long)]
        last_intel: bool,
        #[command(flatten)]
        casks: CaskArgs,
    },
    /// Install packages again
    #[command(arg_required_else_help = true)]
    Reinstall {
        #[arg(required = true)]
        packages: Vec<String>,
        /// Also an application whose place is taken: what is there is moved aside, and kept
        #[arg(short, long)]
        force: bool,
        /// Replace the files in the way of its links (they are kept aside)
        #[arg(long)]
        overwrite: bool,
        /// Also those that are the last ones Homebrew compiled for Intel Macs
        #[arg(long)]
        last_intel: bool,
        #[command(flatten)]
        casks: CaskArgs,
    },
    /// Remove packages, with every version of them
    #[command(visible_aliases = ["remove", "rm"], arg_required_else_help = true)]
    Uninstall {
        #[arg(required = true)]
        packages: Vec<String>,
        /// Remove even when other packages need it
        #[arg(long)]
        ignore_dependencies: bool,
        /// Every version goes, as always here, and one that is not there is no error
        #[arg(short, long)]
        force: bool,
        /// Also remove what an application left behind; what it wrote for you goes to the trash
        #[arg(long)]
        zap: bool,
        /// Show what would be removed, and what that runs, and change nothing
        #[arg(short = 'n', long)]
        dry_run: bool,
        /// Accept what removing an application runs (a program of its own, commands of the
        /// administrator), which is shown, without asking
        #[arg(long)]
        yes: bool,
    },
    /// Upgrade packages to the version Homebrew publishes; none: all of them
    Upgrade {
        packages: Vec<String>,
        /// Show what would be upgraded, and change nothing
        #[arg(short = 'n', long)]
        dry_run: bool,
        /// Also an application whose place is taken: what is there is moved aside, and kept
        #[arg(short, long)]
        force: bool,
        /// Replace the files in the way of its links (they are kept aside)
        #[arg(long)]
        overwrite: bool,
        #[command(flatten)]
        greedy: BrewGreedy,
        #[command(flatten)]
        only: BrewOnly,
        /// Do not close the applications that are open: they are the old ones until they are
        /// opened again
        #[arg(long)]
        no_quit: bool,
        #[command(flatten)]
        casks: CaskArgs,
    },
    /// Download the catalog of Homebrew again
    Update,
    /// List the installed packages, or the files of some
    #[command(visible_alias = "ls")]
    List {
        packages: Vec<String>,
        /// Show the versions
        #[arg(long)]
        versions: bool,
        /// Only those held at their version
        #[arg(long)]
        pinned: bool,
        #[command(flatten)]
        listed: BrewListed,
    },
    /// The installed packages nothing else needs
    Leaves {
        /// Only those that were asked for
        #[arg(short = 'r', long)]
        installed_on_request: bool,
        /// Only those that came for another one, which is gone
        #[arg(short = 'p', long, conflicts_with = "installed_on_request")]
        installed_as_dependency: bool,
    },
    /// Show what is known about a package
    #[command(visible_alias = "abv")]
    Info {
        packages: Vec<String>,
        /// The place that these take on the disk, or all that is installed
        #[arg(long)]
        sizes: bool,
        /// All that is installed
        #[arg(long, conflicts_with = "packages")]
        installed: bool,
        /// With `--json`: as Homebrew's command says it (also `--json=v2`)
        #[arg(long = "as", value_name = "FORMAT", value_parser = ["v1", "v2"], requires = "json")]
        format: Option<String>,
    },
    /// Say in a line what packages are
    #[command(arg_required_else_help = true)]
    Desc {
        packages: Vec<String>,
        /// Those whose name or description has these words, or matches `/an expression/`
        #[arg(short, long, conflicts_with_all = ["name", "description"])]
        search: bool,
        /// The same in the names alone
        #[arg(short, long, conflicts_with = "description")]
        name: bool,
        /// The same in the descriptions alone
        #[arg(short, long)]
        description: bool,
    },
    /// Show the web page of packages (of Homebrew, without any)
    #[command(visible_alias = "homepage")]
    Home { packages: Vec<String> },
    /// Show where the sources of packages are (those of Homebrew, without any)
    Source { packages: Vec<String> },
    /// Show where the documentation of Homebrew is
    Docs,
    /// The options that packages can be compiled with: none, they are compiled already
    Options {
        packages: Vec<String>,
        /// Those of all that is installed
        #[arg(long)]
        installed: bool,
        /// All on one line
        #[arg(long)]
        compact: bool,
    },
    /// The program that does a command (exit code 1 when there is no such command)
    #[command(arg_required_else_help = true)]
    Command { commands: Vec<String> },
    /// Give the packages that changed their name in Homebrew the new one, with the version
    /// that is published under it
    #[command(arg_required_else_help = true)]
    Migrate {
        packages: Vec<String>,
        /// Show what would be done, and change nothing
        #[arg(short = 'n', long)]
        dry_run: bool,
        /// Accepted as with Homebrew: only what comes from it has a new name here
        #[arg(short, long)]
        force: bool,
    },
    /// Search the catalog of Homebrew: words, or `/a regular expression/` for the names
    Search {
        #[arg(required = true)]
        query: Vec<String>,
        /// In the descriptions alone
        #[arg(long)]
        desc: bool,
    },
    /// List the packages that have a newer version (exit code 1 when one of those named has)
    Outdated {
        packages: Vec<String>,
        #[command(flatten)]
        greedy: BrewGreedy,
        #[command(flatten)]
        only: BrewOnly,
        /// With `--json`: as Homebrew's command says it (also `--json=v2`)
        #[arg(long = "as", value_name = "FORMAT", value_parser = ["v1", "v2"], requires = "json")]
        format: Option<String>,
    },
    /// All that a package or an application needs, itself left out; of several, what they all
    /// need
    Deps(BrewDeps),
    /// Download packages and applications without installing them: checked, and kept for
    /// their installation
    #[command(arg_required_else_help = true)]
    Fetch {
        #[arg(required = true)]
        packages: Vec<String>,
        /// All they need too
        #[arg(long)]
        deps: bool,
        /// Accepted for the scripts that say it: what is there already is checked each time,
        /// and downloaded again when it is not what it must be
        #[arg(short, long)]
        force: bool,
    },
    /// Who made the compiled packages that Homebrew publishes: the attestation signed by its CI,
    /// verified on this machine, before anything is downloaded (exit code 1 when one is refused)
    #[command(arg_required_else_help = true)]
    Verify {
        #[arg(required = true)]
        packages: Vec<String>,
        /// All they need too
        #[arg(long)]
        deps: bool,
        /// Accepted for the scripts that say it: each is verified again in any case
        #[arg(short, long)]
        force: bool,
    },
    /// The name of every package of the catalog
    Formulae,
    /// The name of every application and font of the catalog
    Casks,
    /// The packages that bring a command (exit code 1 when there is none)
    #[command(arg_required_else_help = true)]
    WhichFormula {
        #[arg(required = true)]
        commands: Vec<String>,
        /// Say how to install it (also `--explain`); nothing, and exit code 1, when it is
        /// installed or nothing has it
        #[arg(long)]
        how: bool,
    },
    /// Have your shell say which package has a command that is not there (`bash`, `zsh`, `fish`)
    CommandNotFoundInit { shell: Option<String> },
    /// Run a command with the packages it takes, installed if they are not: `ferro brew exec
    /// jq .`, or `ferro brew exec --formulae=jq,yq -- ./script.sh`
    #[command(visible_alias = "x", arg_required_else_help = true)]
    Exec {
        /// The packages (also `--formulae`); without any, the one that brings the command
        #[arg(long, value_name = "PACKAGES", value_delimiter = ',')]
        with: Vec<String>,
        #[arg(required = true, trailing_var_arg = true, allow_hyphen_values = true)]
        command: Vec<std::ffi::OsString>,
    },
    /// Say that installed packages and applications are wanted for themselves, or only for what
    /// needs them: `autoremove` takes these away once nothing does
    #[command(arg_required_else_help = true)]
    Tab {
        #[arg(required = true)]
        packages: Vec<String>,
        #[arg(long, required_unless_present = "no_installed_on_request")]
        installed_on_request: bool,
        #[arg(long, conflicts_with = "installed_on_request")]
        no_installed_on_request: bool,
    },
    /// Have pyenv find the versions of Python that are installed
    PyenvSync,
    /// The same for nodenv and Node.js
    NodenvSync,
    /// The same for rbenv and Ruby
    RbenvSync,
    /// The commands `ferro brew` has
    Commands {
        /// Their other names too
        #[arg(long)]
        include_aliases: bool,
    },
    /// Your own words for `brew` (`brew alias up2='upgrade --greedy'`, then `brew up2`), kept
    /// where Homebrew keeps them
    Alias {
        /// The name to show, or `<name>=<command>` to add one: a `!` before the command runs
        /// another program than `brew`
        name: Option<String>,
        /// Open it, or all of them, in your editor
        #[arg(long)]
        edit: bool,
    },
    /// Remove some of these words
    #[command(arg_required_else_help = true)]
    Unalias { names: Vec<String> },
    /// One the user added
    #[command(hide = true)]
    Own {
        command: String,
        #[arg(trailing_var_arg = true, allow_hyphen_values = true)]
        rest: Vec<std::ffi::OsString>,
    },
    /// One Homebrew has, and FERRO does not
    #[command(hide = true)]
    NotHere {
        command: String,
        #[arg(trailing_var_arg = true, allow_hyphen_values = true)]
        rest: Vec<String>,
    },
    /// The installed packages without all that they need (exit code 1 when there is one)
    Missing {
        packages: Vec<String>,
        /// As if these were not installed
        #[arg(long, value_name = "NAMES", value_delimiter = ',')]
        hide: Vec<String>,
    },
    /// The libraries that the programs of the installed packages load, and those that are not
    /// there
    Linkage(BrewLinkage),
    /// The installed packages and applications that need this one; of several, those that need
    /// them all
    #[command(arg_required_else_help = true)]
    Uses(BrewUses),
    /// Remove the dependencies nothing needs any more
    Autoremove {
        #[arg(short = 'n', long)]
        dry_run: bool,
    },
    /// Remove the versions kept to go back to, of all packages or of some; and, of all, the
    /// links that lead nowhere
    Cleanup {
        packages: Vec<String>,
        /// Only the links that lead nowhere, and the empty directories
        #[arg(long, conflicts_with = "packages")]
        prune_prefix: bool,
        /// Remove the downloads of what is not installed too, those of the latest versions
        /// included
        #[arg(short = 's', long)]
        scrub: bool,
        /// Remove the downloads that are older, whatever they are; `all`: all of them
        #[arg(long, value_name = "DAYS", value_parser = days)]
        prune: Option<u64>,
        #[arg(short = 'n', long)]
        dry_run: bool,
    },
    /// Go back to a version still there (the one before an upgrade)
    Switch { package: String, version: String },
    /// Hold packages at their version
    #[command(arg_required_else_help = true)]
    Pin { packages: Vec<String> },
    /// Release pinned packages
    #[command(arg_required_else_help = true)]
    Unpin { packages: Vec<String> },
    /// Put the commands and libraries of packages in the prefix
    #[command(arg_required_else_help = true)]
    Link {
        packages: Vec<String>,
        /// Replace the files in the way (they are kept aside)
        #[arg(long)]
        overwrite: bool,
        /// Also those that are not linked by default
        #[arg(long)]
        force: bool,
        /// Show what would be linked, and what is in the way, and change nothing
        #[arg(short = 'n', long)]
        dry_run: bool,
    },
    /// Take the commands and libraries of packages out of the prefix
    #[command(arg_required_else_help = true)]
    Unlink {
        packages: Vec<String>,
        /// Show the links that would go, and change nothing
        #[arg(short = 'n', long)]
        dry_run: bool,
    },
    /// Do again what is done once a package is in place
    #[command(arg_required_else_help = true)]
    Postinstall { packages: Vec<String> },
    /// Run packages in the background
    Services {
        #[command(subcommand)]
        command: Option<BrewServicesCommand>,
    },
    /// Where the packages are, or where some are (also `--prefix`)
    Prefix {
        packages: Vec<String>,
        /// Fail when one of them is not installed
        #[arg(long, requires = "packages")]
        installed: bool,
        /// The files there that come from no package
        #[arg(long, conflicts_with_all = ["packages", "installed"])]
        unbrewed: bool,
    },
    /// Where the versions of the packages are, or of some (also `--cellar`)
    Cellar { packages: Vec<String> },
    /// Where applications are kept (also `--caskroom`)
    Caskroom { applications: Vec<String> },
    /// Where downloads are kept, or those of some (also `--cache`)
    Cache { packages: Vec<String> },
    /// FERRO sends nothing to anyone: accepted for the scripts that say `off`
    Analytics {
        #[arg(value_parser = ["on", "off", "state"])]
        state: Option<String>,
    },
    /// Where Homebrew's own code is, or a source added to it (also `--repository`)
    Repository {
        tap: Option<String>,
        /// Where its sources are (also `ferro brew --taps`)
        #[arg(long, conflicts_with = "tap")]
        taps: bool,
    },
    /// The version of the catalog of Homebrew, and of FERRO (also `--version`)
    Version,
    /// The sources of packages other than Homebrew's own, or add one (`acme/tools`): what it
    /// has is then found by its name
    Tap {
        name: Option<String>,
        /// Where it is on GitHub, when its name does not say it
        address: Option<String>,
    },
    /// Take away a source that was added
    #[command(arg_required_else_help = true)]
    Untap {
        names: Vec<String>,
        /// Uninstall what came from it first
        #[arg(short, long)]
        force: bool,
    },
    /// What is known of these sources, or of some
    TapInfo {
        names: Vec<String>,
        /// Those that are here: what it does without any name
        #[arg(long, conflicts_with = "names")]
        installed: bool,
    },
    /// Accepted for the scripts that say it: FERRO runs no program of these sources
    Trust {
        names: Vec<String>,
        #[command(flatten)]
        kind: TrustKind,
    },
    /// Accepted too: there is nothing to take back
    Untrust {
        names: Vec<String>,
        #[command(flatten)]
        kind: TrustKind,
    },
    /// What to evaluate to have the packages on the PATH
    Shellenv { shell: Option<String> },
    /// Prepare the place where every package of Homebrew works, once, as root
    Setup {
        /// Run the command without asking
        #[arg(short, long)]
        yes: bool,
    },
    /// Put Homebrew itself aside: its command then calls FERRO; nothing is deleted
    Retire {
        /// Without asking, even if some things still use it
        #[arg(short, long)]
        yes: bool,
    },
    /// Put Homebrew back as it was
    Restore,
}

/// What of Homebrew a command is about; both when nothing is said.
#[derive(Clone, Debug, Default, clap::Args)]
pub struct BrewKind {
    /// Only the packages (Homebrew's "formulae")
    #[arg(
        long,
        visible_alias = "formulae",
        alias = "brews",
        global = true,
        conflicts_with = "cask"
    )]
    pub formula: bool,
    /// Only the applications and fonts (Homebrew's "casks")
    #[arg(long, visible_alias = "casks", global = true)]
    pub cask: bool,
}

/// Which installed packages are listed, and how.
#[derive(Clone, Copy, Debug, Default, clap::Args)]
pub struct BrewListed {
    /// Those of other sources with their source (`acme/tools/app`)
    #[arg(long)]
    pub full_name: bool,
    /// Only those that were asked for
    #[arg(long = "installed-on-request", conflicts_with = "not_on_request")]
    pub on_request: bool,
    /// Only those that came because another one needs them
    #[arg(
        long = "no-installed-on-request",
        visible_alias = "installed-as-dependency"
    )]
    pub not_on_request: bool,
    /// Only those that came compiled
    #[arg(long = "poured-from-bottle", conflicts_with = "built")]
    pub poured: bool,
    /// Only those that were compiled here
    #[arg(long = "built-from-source")]
    pub built: bool,
    /// Only those of which several versions are there, with these versions
    #[arg(long)]
    pub multiple: bool,
    /// With the day, the owner and the rights of each, as `ls -l`
    #[arg(short = 'l')]
    pub long: bool,
    /// The last installed first
    #[arg(short = 't')]
    pub by_time: bool,
    /// In the opposite order
    #[arg(short = 'r')]
    pub reversed: bool,
}

impl BrewListed {
    /// Whether it is about packages alone: applications do not say as much.
    pub fn is_of_packages(&self) -> bool {
        self.on_request || self.not_on_request || self.poured || self.built || self.multiple
    }
}

/// The applications that are left alone unless it is asked.
#[derive(Clone, Copy, Debug, Default, clap::Args)]
pub struct BrewGreedy {
    /// Also the applications that update themselves, or have no version
    #[arg(short, long)]
    pub greedy: bool,
    /// Also those that have no version
    #[arg(long)]
    pub greedy_latest: bool,
    /// Also those that update themselves
    #[arg(long)]
    pub greedy_auto_updates: bool,
}

/// Some of those that have a newer version.
#[derive(Clone, Debug, Default, clap::Args)]
pub struct BrewOnly {
    /// Only the packages with a known vulnerability (asks the service of
    /// `ferro audit --vulnerabilities`)
    #[arg(long)]
    pub vulnerable: bool,
    /// Only the vulnerabilities at or above this rating, and those that have none
    #[arg(
        long,
        value_name = "RATING",
        value_parser = ["low", "medium", "high", "critical"],
        requires = "vulnerable"
    )]
    pub severity: Option<String>,
    /// Only if the one that is named is installed in a version below this one
    #[arg(
        long,
        alias = "min-version",
        value_name = "VERSION",
        requires = "packages"
    )]
    pub minimum_version: Option<String>,
}

#[derive(Clone, Debug, Default, clap::Args)]
pub struct BrewDeps {
    #[arg(required_unless_present_any = ["installed", "brewfile"])]
    pub packages: Vec<String>,
    /// Those that a Brewfile lists too (`./Brewfile` by default)
    #[arg(
        long,
        value_name = "FILE",
        num_args = 0..=1,
        require_equals = true,
        default_missing_value = "Brewfile"
    )]
    pub brewfile: Option<std::path::PathBuf>,
    /// What needs what, as a tree
    #[arg(
        long,
        conflicts_with_all = ["missing", "union", "direct", "for_each", "topological"]
    )]
    pub tree: bool,
    /// Each part of the tree once
    #[arg(long, requires = "tree")]
    pub prune: bool,
    /// What needs what, as a graph in the language of Graphviz, which draws it (`dot -Tsvg`)
    #[arg(
        long,
        alias = "dot",
        overrides_with = "graph",
        conflicts_with_all = ["tree", "missing", "union", "for_each", "topological", "annotate"]
    )]
    pub graph: bool,
    /// Those that are installed alone; with no package, what each installed one needs
    #[arg(long, conflicts_with = "missing")]
    pub installed: bool,
    /// Those that are not installed alone
    #[arg(long)]
    pub missing: bool,
    /// Those it asks for itself alone
    #[arg(short = '1', long, aliases = ["1", "declared"])]
    pub direct: bool,
    /// Of several packages, what any of them needs
    #[arg(long)]
    pub union: bool,
    /// Of several packages, a line for each
    #[arg(long, conflicts_with = "union")]
    pub for_each: bool,
    /// In the order they are installed
    #[arg(short = 'n', long)]
    pub topological: bool,
    /// Those of other sources with their source (`acme/tools/app`)
    #[arg(long)]
    pub full_name: bool,
    /// What it takes to compile them too: FERRO installs them compiled, and needs none of it
    #[arg(long)]
    pub include_build: bool,
    /// What it takes to test them too
    #[arg(long)]
    pub include_test: bool,
    /// Say of each one what it is for, when it is not to run
    #[arg(long, conflicts_with_all = ["tree", "for_each"])]
    pub annotate: bool,
}

#[derive(Debug, clap::Args)]
pub struct BrewLinkage {
    /// All of them by default
    pub packages: Vec<String>,
    /// Only what is wrong, with the exit code 1 when there is something
    #[arg(long)]
    pub test: bool,
    /// With `--test`: also the libraries whose place depends on the program that loads them
    #[arg(long, requires = "test")]
    pub strict: bool,
    /// Each library, with the files that load it
    #[arg(long, conflicts_with = "test")]
    pub reverse: bool,
    /// Accepted for Homebrew's sake: FERRO always reads the files
    #[arg(long)]
    pub cached: bool,
}

#[derive(Clone, Debug, Default, clap::Args)]
pub struct BrewUses {
    #[arg(required = true)]
    pub packages: Vec<String>,
    /// Those that need it through others too
    #[arg(long)]
    pub recursive: bool,
    /// Those that are installed: what `ferro brew uses` says unless it is told otherwise
    #[arg(long, conflicts_with_all = ["missing", "all"])]
    pub installed: bool,
    /// All those of the catalog, installed or not
    #[arg(long, visible_alias = "eval-all")]
    pub all: bool,
    /// Those of the catalog that are not installed
    #[arg(long, conflicts_with = "all")]
    pub missing: bool,
    /// Those that take it to be compiled too
    #[arg(long, conflicts_with = "recursive")]
    pub include_build: bool,
    /// Those that take it to be tested too
    #[arg(long, conflicts_with = "recursive")]
    pub include_test: bool,
}

/// How applications are installed.
#[derive(Clone, Debug, Default, clap::Args)]
pub struct CaskArgs {
    /// Take over an application that is there already, when it is the same
    #[arg(long)]
    pub adopt: bool,
    /// Where applications go, instead of `/Applications`
    #[arg(long, value_name = "DIRECTORY")]
    pub appdir: Option<String>,
    /// The language of an application that has several (`fr`, `pt-BR`), best first
    #[arg(long, value_name = "LANGUAGES", value_delimiter = ',', value_parser = language)]
    pub language: Vec<String>,
    /// Refuse an application whose vendor gives no digest to check it by
    #[arg(long)]
    pub require_sha: bool,
    /// Install an application without the commands it has for the terminal
    #[arg(long, conflicts_with = "binaries")]
    pub no_binaries: bool,
    /// Install these commands, whatever `HOMEBREW_CASK_OPTS` says
    #[arg(long)]
    pub binaries: bool,
    /// Let applications run the programs of their vendors, and what needs an administrator, without asking
    #[arg(short, long)]
    pub yes: bool,
    #[command(flatten)]
    pub places: Box<CaskPlaces>,
}

/// Where an application puts the rest of what it has.
#[derive(Clone, Debug, Default, clap::Args)]
#[command(next_help_heading = "Where applications put what they have")]
pub struct CaskPlaces {
    /// Where AppImages go
    #[arg(long, value_name = "DIRECTORY")]
    pub appimagedir: Option<String>,
    /// Where keyboard layouts go
    #[arg(long, value_name = "DIRECTORY")]
    pub keyboard_layoutdir: Option<String>,
    /// Where color pickers go
    #[arg(long, value_name = "DIRECTORY")]
    pub colorpickerdir: Option<String>,
    /// Where panes of the settings go
    #[arg(long, value_name = "DIRECTORY")]
    pub prefpanedir: Option<String>,
    /// Where Quick Look plug-ins go
    #[arg(long, value_name = "DIRECTORY")]
    pub qlplugindir: Option<String>,
    /// Where Spotlight importers go
    #[arg(long, value_name = "DIRECTORY")]
    pub mdimporterdir: Option<String>,
    /// Where dictionaries go
    #[arg(long, value_name = "DIRECTORY")]
    pub dictionarydir: Option<String>,
    /// Where fonts go
    #[arg(long, value_name = "DIRECTORY")]
    pub fontdir: Option<String>,
    /// Where services go
    #[arg(long, value_name = "DIRECTORY")]
    pub servicedir: Option<String>,
    /// Where input methods go
    #[arg(long, value_name = "DIRECTORY")]
    pub input_methoddir: Option<String>,
    /// Where plug-ins of browsers go
    #[arg(long, value_name = "DIRECTORY")]
    pub internet_plugindir: Option<String>,
    /// Where Audio Unit plug-ins go
    #[arg(long, value_name = "DIRECTORY")]
    pub audio_unit_plugindir: Option<String>,
    /// Where VST plug-ins go
    #[arg(long, value_name = "DIRECTORY")]
    pub vst_plugindir: Option<String>,
    /// Where VST3 plug-ins go
    #[arg(long, value_name = "DIRECTORY")]
    pub vst3_plugindir: Option<String>,
    /// Where screen savers go
    #[arg(long, value_name = "DIRECTORY")]
    pub screen_saverdir: Option<String>,
}

impl CaskArgs {
    /// The places and the languages that are chosen, by the names Homebrew keeps them under.
    pub fn chosen(&self) -> Vec<(String, String)> {
        let places = &self.places;
        let languages = self.language.join(",");
        let languages = Some(languages).filter(|languages| !languages.is_empty());
        let chosen = [
            ("languages", &languages),
            ("appdir", &self.appdir),
            ("appimagedir", &places.appimagedir),
            ("keyboard_layoutdir", &places.keyboard_layoutdir),
            ("colorpickerdir", &places.colorpickerdir),
            ("prefpanedir", &places.prefpanedir),
            ("qlplugindir", &places.qlplugindir),
            ("mdimporterdir", &places.mdimporterdir),
            ("dictionarydir", &places.dictionarydir),
            ("fontdir", &places.fontdir),
            ("servicedir", &places.servicedir),
            ("input_methoddir", &places.input_methoddir),
            ("internet_plugindir", &places.internet_plugindir),
            ("audio_unit_plugindir", &places.audio_unit_plugindir),
            ("vst_plugindir", &places.vst_plugindir),
            ("vst3_plugindir", &places.vst3_plugindir),
            ("screen_saverdir", &places.screen_saverdir),
        ];
        let chosen = chosen.into_iter();
        chosen
            .filter_map(|(key, value)| Some((key.to_owned(), value.clone()?)))
            .collect()
    }
}

/// A language, for clap.
/// `30`, or `all`.
fn days(text: &str) -> Result<u64, String> {
    match text {
        "all" => Ok(0),
        _ => (text.parse()).map_err(|_| "a number of days, or `all`".to_owned()),
    }
}

fn language(name: &str) -> Result<String, String> {
    match ferro_core::is_language(name) {
        true => Ok(name.to_owned()),
        false => Err("a language is written `fr`, `pt-BR` or `zh-Hant`".to_owned()),
    }
}

/// What is asked with `ferro brew bundle`, whatever its command.
#[derive(Clone, Debug, Default, clap::Args)]
pub struct BrewBundleWith {
    /// Leave the packages already there at their version
    #[arg(long, global = true, conflicts_with = "upgrade")]
    pub no_upgrade: bool,
    /// Bring them up to date, whatever `HOMEBREW_BUNDLE_NO_UPGRADE` says
    #[arg(long, global = true)]
    pub upgrade: bool,
    /// Bring these up to date at least
    #[arg(
        long,
        alias = "upgrade-formula",
        global = true,
        value_name = "NAMES",
        value_delimiter = ','
    )]
    pub upgrade_formulae: Vec<String>,
    /// Install what the file lists first
    #[arg(long, global = true)]
    pub install: bool,
    /// Once installed, remove what the file does not list, after asking
    #[arg(long, global = true)]
    pub cleanup: bool,
    /// The same, without asking
    #[arg(long, global = true)]
    pub force_cleanup: bool,
    /// Remove what applications leave behind too
    #[arg(long, global = true)]
    pub zap: bool,
    /// Do it without asking: replace the file, remove what it does not list
    #[arg(short, long, global = true)]
    pub force: bool,
    #[command(flatten)]
    pub entries: BrewEntries,
}

/// Which entries of a Brewfile are meant, with `--formula` and `--cask`.
#[derive(Clone, Debug, Default, clap::Args)]
#[command(next_help_heading = "Entries")]
pub struct BrewEntries {
    /// All of them
    #[arg(long, global = true)]
    pub all: bool,
    /// The sources
    #[arg(long, alias = "taps", global = true)]
    pub tap: bool,
    /// The applications of the App Store
    #[arg(long, global = true)]
    pub mas: bool,
    /// The extensions of Visual Studio Code
    #[arg(long, global = true)]
    pub vscode: bool,
    /// The programs of Go
    #[arg(long, global = true)]
    pub go: bool,
    /// The programs of Cargo
    #[arg(long, global = true)]
    pub cargo: bool,
    /// The tools of uv
    #[arg(long, global = true)]
    pub uv: bool,
    /// The packages of Flatpak
    #[arg(long, global = true)]
    pub flatpak: bool,
    /// The packages of WinGet
    #[arg(long, global = true)]
    pub winget: bool,
    /// The extensions of kubectl
    #[arg(long, global = true)]
    pub krew: bool,
    /// The packages of npm
    #[arg(long, global = true)]
    pub npm: bool,
    /// All but the packages
    #[arg(long, aliases = ["no-dump-brew", "no-cleanup-brew"], global = true)]
    pub no_formula: bool,
    /// All but the applications
    #[arg(long, aliases = ["no-dump-cask", "no-cleanup-cask"], global = true)]
    pub no_cask: bool,
    /// All but the sources
    #[arg(long, aliases = ["no-dump-tap", "no-cleanup-tap"], global = true)]
    pub no_tap: bool,
    /// All but the applications of the App Store
    #[arg(long, aliases = ["no-dump-mas", "no-cleanup-mas"], global = true)]
    pub no_mas: bool,
    /// All but the extensions of Visual Studio Code
    #[arg(long, aliases = ["no-dump-vscode", "no-cleanup-vscode"], global = true)]
    pub no_vscode: bool,
    /// All but the programs of Go
    #[arg(long, aliases = ["no-dump-go", "no-cleanup-go"], global = true)]
    pub no_go: bool,
    /// All but the programs of Cargo
    #[arg(long, aliases = ["no-dump-cargo", "no-cleanup-cargo"], global = true)]
    pub no_cargo: bool,
    /// All but the tools of uv
    #[arg(long, aliases = ["no-dump-uv", "no-cleanup-uv"], global = true)]
    pub no_uv: bool,
    /// All but the packages of Flatpak
    #[arg(long, aliases = ["no-dump-flatpak", "no-cleanup-flatpak"], global = true)]
    pub no_flatpak: bool,
    /// All but the extensions of kubectl
    #[arg(long, aliases = ["no-dump-krew", "no-cleanup-krew"], global = true)]
    pub no_krew: bool,
    /// All but the packages of npm
    #[arg(long, aliases = ["no-dump-npm", "no-cleanup-npm"], global = true)]
    pub no_npm: bool,
}

/// A command run with what a Brewfile lists.
#[derive(Clone, Copy, Debug, Default, clap::Args)]
pub struct BrewBundleRun {
    /// Only when all that the file lists is there
    #[arg(long)]
    pub check: bool,
    /// Without the variables that look like secrets
    #[arg(long)]
    pub no_secrets: bool,
}

#[derive(Debug, Subcommand)]
pub enum BrewBundleCommand {
    /// Install and upgrade what the file lists
    Install,
    /// The same, whatever `HOMEBREW_BUNDLE_NO_UPGRADE` says
    Upgrade,
    /// Say what is missing (exit code 1 when something is)
    Check,
    /// Write down what is installed here
    Dump {
        /// Do not say above each what it is
        #[arg(long)]
        no_describe: bool,
        /// Say above each what it is, as without this option
        #[arg(long, conflicts_with = "no_describe")]
        describe: bool,
        /// Do not ask for the services that run to be started
        #[arg(long)]
        no_restart: bool,
    },
    /// The packages the file lists
    List,
    /// Remove what is installed here and that the file does not list
    Cleanup,
    /// Add packages to the file, or with `--cask`, `--tap`… something else
    #[command(arg_required_else_help = true)]
    Add {
        #[arg(required = true)]
        names: Vec<String>,
        /// Do not say above each what it is
        #[arg(long)]
        no_describe: bool,
        /// Say above each what it is, as without this option
        #[arg(long, conflicts_with = "no_describe")]
        describe: bool,
    },
    /// Take entries out of the file
    #[command(arg_required_else_help = true)]
    Remove {
        #[arg(required = true)]
        names: Vec<String>,
    },
    /// Open the file in your editor
    Edit,
    /// Run a command that finds what the file lists before anything else
    #[command(arg_required_else_help = true)]
    Exec {
        #[command(flatten)]
        with: BrewBundleRun,
        #[arg(required = true, trailing_var_arg = true, allow_hyphen_values = true)]
        command: Vec<String>,
    },
    /// The same with your shell
    Sh {
        #[command(flatten)]
        with: BrewBundleRun,
    },
    /// The variables of `exec`, for `eval`
    Env {
        #[command(flatten)]
        with: BrewBundleRun,
    },
}

#[derive(Debug, Subcommand)]
pub enum BrewServicesCommand {
    /// The packages that run in the background, and what they are doing
    #[command(aliases = ["ls"])]
    List,
    /// All that is known of some services
    #[command(arg_required_else_help = true)]
    #[command(aliases = ["i"])]
    Info {
        #[command(flatten)]
        which: BrewServicesNamed,
    },
    /// Start at once, and at each login
    #[command(arg_required_else_help = true)]
    #[command(aliases = ["launch", "load", "s", "l"])]
    Start {
        #[command(flatten)]
        which: BrewServicesNamed,
    },
    /// Start at once, and not at the next login
    #[command(arg_required_else_help = true)]
    Run {
        #[command(flatten)]
        which: BrewServicesNamed,
    },
    /// Stop, and no longer start at login
    #[command(arg_required_else_help = true)]
    #[command(aliases = ["unload", "terminate", "term", "t", "u"])]
    Stop {
        #[command(flatten)]
        which: BrewServicesNamed,
        /// Start again at the next login all the same
        #[arg(long)]
        keep: bool,
    },
    /// Stop, and start again at the next login
    #[command(arg_required_else_help = true)]
    #[command(aliases = ["k"])]
    Kill {
        #[command(flatten)]
        which: BrewServicesNamed,
    },
    /// Stop and start again
    #[command(arg_required_else_help = true)]
    #[command(aliases = ["relaunch", "reload", "r"])]
    Restart {
        #[command(flatten)]
        which: BrewServicesNamed,
    },
    /// Take away the services of packages that are gone
    #[command(aliases = ["clean", "cl", "rm"])]
    Cleanup,
}

/// Services by the names of their packages.
#[derive(Clone, Debug, Default, clap::Args)]
pub struct BrewServicesNamed {
    #[arg(required_unless_present = "all")]
    pub packages: Vec<String>,
    /// Every one there is
    #[arg(long, conflicts_with = "packages")]
    pub all: bool,
}

impl From<String> for BrewServicesNamed {
    fn from(package: String) -> BrewServicesNamed {
        BrewServicesNamed {
            packages: vec![package],
            all: false,
        }
    }
}

#[cfg(test)]
mod tests {
    use clap::CommandFactory;

    use super::*;

    #[test]
    fn the_command_line_is_consistent() {
        Cli::command().debug_assert();
    }

    #[test]
    fn registry_commands_are_parsed() {
        assert!(matches!(
            Cli::try_parse_from([
                "ferro",
                "tap",
                "add",
                "community",
                "https://example.org/r.git"
            ])
            .unwrap()
            .command,
            Command::Tap {
                command: TapCommand::Add { .. }
            }
        ));
        assert!(Cli::try_parse_from(["ferro", "tap", "add", "community"]).is_err());
        assert!(matches!(
            Cli::try_parse_from(["ferro", "update"]).unwrap().command,
            Command::Update { tap: None }
        ));
        assert!(matches!(
            Cli::try_parse_from(["ferro", "rollback", "--transaction", "12"])
                .unwrap()
                .command,
            Command::Rollback {
                package: None,
                transaction: Some(12),
                all: false,
                dry_run: false,
                yes: false,
                ..
            }
        ));
        assert!(Cli::try_parse_from(["ferro", "rollback", "--transaction", "x"]).is_err());
        assert!(matches!(
            Cli::try_parse_from(["ferro", "rollback", "git"]).unwrap().command,
            Command::Rollback { package: Some(ref p), all: false, .. } if p == "git"
        ));
        assert!(Cli::try_parse_from(["ferro", "rollback", "git", "--all"]).is_err());
        assert!(matches!(
            Cli::try_parse_from(["ferro", "clean", "--deep", "--dry-run"])
                .unwrap()
                .command,
            Command::Clean {
                deep: true,
                dry_run: true,
                yes: false
            }
        ));
    }

    #[test]
    fn registries_take_several_keys_and_co_signatures() {
        let parsed = Cli::try_parse_from([
            "ferro",
            "tap",
            "add",
            "team",
            "/r",
            "--key",
            "ed25519:a",
            "--key",
            "ed25519:b",
            "--threshold",
            "1",
        ])
        .unwrap();
        assert!(matches!(
            parsed.command,
            Command::Tap {
                command: TapCommand::Add { ref key, threshold: Some(1), .. }
            } if key.len() == 2
        ));
        // A threshold needs keys.
        assert!(
            Cli::try_parse_from(["ferro", "tap", "add", "t", "/r", "--threshold", "1"]).is_err()
        );
        assert!(matches!(
            Cli::try_parse_from(["ferro", "tap", "key", "t", "ed25519:a", "ed25519:b"])
                .unwrap()
                .command,
            Command::Tap {
                command: TapCommand::Key { ref key, threshold: None, remove: false, .. }
            } if key.len() == 2
        ));
        assert!(matches!(
            Cli::try_parse_from(["ferro", "tap", "sign", "/r", "--key", "k", "--add"])
                .unwrap()
                .command,
            Command::Tap {
                command: TapCommand::Sign { add: true, .. }
            }
        ));
        assert!(
            Cli::try_parse_from([
                "ferro", "tap", "sign", "/r", "--key", "k", "--add", "--days", "9"
            ])
            .is_err()
        );
    }

    #[test]
    fn delegations_are_parsed() {
        assert!(matches!(
            Cli::try_parse_from([
                "ferro", "tap", "delegate", "/r", "team", "--to", "ed25519:t", "--packages",
                "lib*,tool", "--key", "root.key",
            ])
            .unwrap()
            .command,
            Command::Tap {
                command: TapCommand::Delegate { ref packages, remove: false, .. }
            } if packages.len() == 2
        ));
        assert!(matches!(
            Cli::try_parse_from([
                "ferro", "tap", "delegate", "/r", "team", "--remove", "--key", "k"
            ])
            .unwrap()
            .command,
            Command::Tap {
                command: TapCommand::Delegate {
                    remove: true,
                    ref to,
                    ..
                }
            } if to.is_empty()
        ));
        assert!(matches!(
            Cli::try_parse_from([
                "ferro", "tap", "rotate", "/r", "--to", "ed25519:a", "--to", "ed25519:b",
                "--threshold", "2", "--key", "old.key",
            ])
            .unwrap()
            .command,
            Command::Tap {
                command: TapCommand::Rotate { ref to, threshold: Some(2), add: false, .. }
            } if to.len() == 2
        ));
        assert!(matches!(
            Cli::try_parse_from(["ferro", "tap", "rotate", "/r", "--add", "--key", "new.key"])
                .unwrap()
                .command,
            Command::Tap {
                command: TapCommand::Rotate { add: true, .. }
            }
        ));
        assert!(Cli::try_parse_from(["ferro", "tap", "rotate", "/r", "--key", "k"]).is_err());
        assert!(matches!(
            Cli::try_parse_from([
                "ferro",
                "tap",
                "delegate",
                "/r",
                "png",
                "--to",
                "ed25519:p",
                "--packages",
                "libpng*",
                "--under",
                "team",
                "--key",
                "a.key",
            ])
            .unwrap()
            .command,
            Command::Tap {
                command: TapCommand::Delegate { under: Some(_), .. }
            }
        ));
        // Neither a key to delegate to nor --remove.
        assert!(
            Cli::try_parse_from(["ferro", "tap", "delegate", "/r", "team", "--key", "k"]).is_err()
        );
        assert!(matches!(
            Cli::try_parse_from([
                "ferro",
                "tap",
                "sign",
                "/r",
                "--key",
                "k",
                "--delegation",
                "team"
            ])
            .unwrap()
            .command,
            Command::Tap {
                command: TapCommand::Sign {
                    delegation: Some(_),
                    add: false,
                    ..
                }
            }
        ));
        // A co-signature of a delegation.
        assert!(matches!(
            Cli::try_parse_from([
                "ferro",
                "tap",
                "sign",
                "/r",
                "--key",
                "k",
                "--delegation",
                "t",
                "--add"
            ])
            .unwrap()
            .command,
            Command::Tap {
                command: TapCommand::Sign {
                    delegation: Some(_),
                    add: true,
                    ..
                }
            }
        ));
    }

    #[test]
    fn maintenance_commands_are_parsed() {
        assert!(matches!(
            Cli::try_parse_from(["ferro", "upgrade"]).unwrap().command,
            Command::Upgrade { all: false, .. }
        ));
        assert!(Cli::try_parse_from(["ferro", "upgrade", "git", "--all"]).is_err());
        assert!(Cli::try_parse_from(["ferro", "pin"]).is_err());
        assert!(matches!(
            Cli::try_parse_from(["ferro", "search", "--category", "json"])
                .unwrap()
                .command,
            Command::Search { query: None, .. }
        ));
        assert!(matches!(
            Cli::try_parse_from(["ferro", "cache", "clean"])
                .unwrap()
                .command,
            Command::Cache {
                command: CacheCommand::Clean
            }
        ));
    }

    #[test]
    fn versions_of_a_directory_are_parsed() {
        assert!(matches!(
            Cli::try_parse_from(["ferro", "use", "go@1.26", "jq", "-g"]).unwrap().command,
            Command::Use { ref packages, global: true, yes: false } if packages.len() == 2
        ));
        assert!(Cli::try_parse_from(["ferro", "use"]).is_err());
        match Cli::try_parse_from(["ferro", "x", "go@1.26", "--", "go", "build", "-v"])
            .unwrap()
            .command
        {
            Command::Exec {
                packages, command, ..
            } => {
                assert_eq!(packages, ["go@1.26"]);
                assert_eq!(command, ["go", "build", "-v"]);
            }
            other => panic!("{other:?}"),
        }
        assert!(matches!(
            Cli::try_parse_from(["ferro", "exec", "--", "make"]).unwrap().command,
            Command::Exec { ref packages, .. } if packages.is_empty()
        ));
        assert!(Cli::try_parse_from(["ferro", "exec", "go@1.26"]).is_err());
        assert!(matches!(
            Cli::try_parse_from(["ferro", "activate", "fish"])
                .unwrap()
                .command,
            Command::Activate {
                shell: Some(crate::shell::Shell::Fish)
            }
        ));
        assert!(matches!(
            Cli::try_parse_from(["ferro", "activate"]).unwrap().command,
            Command::Activate { shell: None }
        ));
        assert!(Cli::try_parse_from(["ferro", "activate", "tcsh"]).is_err());
        assert!(matches!(
            Cli::try_parse_from(["ferro", "hook-env", "bash"])
                .unwrap()
                .command,
            Command::HookEnv { .. }
        ));
    }

    #[test]
    fn commands_and_options_are_parsed() {
        let cli =
            Cli::try_parse_from(["ferro", "install", "git", "ripgrep", "--dry-run", "--json"])
                .unwrap();
        assert!(cli.json && !cli.quiet);
        match cli.command {
            Command::Install {
                packages,
                dry_run,
                force,
                ..
            } => {
                assert_eq!(packages, ["git", "ripgrep"]);
                assert!(dry_run && !force);
            }
            other => panic!("{other:?}"),
        }
        // Without packages: the versions of the directory. Options about packages
        // need some.
        assert!(matches!(
            Cli::try_parse_from(["ferro", "install"]).unwrap().command,
            Command::Install { ref packages, .. } if packages.is_empty()
        ));
        assert!(Cli::try_parse_from(["ferro", "install", "--force"]).is_err());
        assert!(Cli::try_parse_from(["ferro", "install", "--side-by-side"]).is_err());
        assert!(Cli::try_parse_from(["ferro", "--quiet", "--verbose", "list"]).is_err());
        assert!(Cli::try_parse_from(["ferro", "frobnicate"]).is_err());
        assert!(matches!(
            Cli::try_parse_from(["ferro", "config", "set", "ui.color", "never"])
                .unwrap()
                .command,
            Command::Config {
                command: ConfigCommand::Set { .. }
            }
        ));
    }
}
