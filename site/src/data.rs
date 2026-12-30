//! What the site says that does not depend on the language: the commands and their
//! sample sessions, the modules of the engine, the links.

/// A package of the official catalog of FERRO (see `build.rs`).
#[derive(Clone, Copy, Debug)]
pub struct Package {
    pub name: &'static str,
    pub version: &'static str,
    pub description: &'static str,
    pub license: &'static str,
    pub homepage: &'static str,
    pub categories: &'static [&'static str],
    /// The commands it puts on the PATH.
    pub commands: &'static [&'static str],
    /// The platforms (`macos x86_64`…) where it is built from source.
    pub built: &'static [&'static str],
}

include!(concat!(env!("OUT_DIR"), "/catalog.rs"));

/// The repository of the project.
pub const AUTHOR: &str = "Maxime Nathan Lestage";
pub const YEAR: &str = "2026";

/// The sections of the home page, in order: their anchors.
pub const SECTIONS: [&str; 19] = [
    "vision",
    "features",
    "commands",
    "catalog",
    "demo",
    "install",
    "resolver",
    "formula",
    "taps",
    "security",
    "services",
    "performance",
    "bundle",
    "versions",
    "architecture",
    "ecosystem",
    "platforms",
    "history",
    "faq",
];

/// A line printed by a command.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Kind {
    /// The `FERRO` banner.
    Brand,
    /// A step in progress (`Resolving packages...`).
    Step,
    /// A success, written after a check mark.
    Ok,
    /// Plain output.
    Text,
    /// Secondary output.
    Dim,
    /// The summary, in bold.
    Sum,
}

#[derive(Clone, Copy, Debug)]
pub struct Line(pub Kind, pub &'static str);

/// A command of the CLI with an illustrative session.
#[derive(Clone, Copy, Debug)]
pub struct Command {
    pub name: &'static str,
    pub run: &'static str,
    pub out: &'static [Line],
}

use Kind::{Brand, Dim, Ok, Step, Sum, Text};

/// The eighteen commands of the explorer, in the order of the reference table. The
/// sessions are written as FERRO prints them (`ferro` 0.36, official catalog).
pub const COMMANDS: [Command; 18] = [
    Command {
        name: "install",
        run: "ferro install ripgrep fd bat",
        out: &[
            Line(Brand, "FERRO"),
            Line(Step, "Resolving packages..."),
            Line(Step, "Downloading 3 artifacts, 3 at a time..."),
            Line(Step, "Downloaded and verified fd"),
            Line(Step, "Downloaded and verified ripgrep"),
            Line(Step, "Downloaded and verified bat"),
            Line(Step, "Installing ripgrep..."),
            Line(Ok, "ripgrep   16.0.0 installed"),
            Line(Ok, "fd        10.5.2 installed"),
            Line(Ok, "bat       0.27.0 installed"),
            Line(Sum, "3 packages installed successfully."),
        ],
    },
    Command {
        name: "uninstall",
        run: "ferro uninstall fd",
        out: &[
            Line(Ok, "fd        10.5.2 uninstalled"),
            Line(Sum, "1 package removed."),
        ],
    },
    Command {
        name: "update",
        run: "ferro update",
        out: &[
            Line(Step, "Refreshing the registries..."),
            Line(Ok, "community    28 formula(s), signature verified"),
        ],
    },
    Command {
        name: "upgrade",
        run: "ferro upgrade",
        out: &[
            Line(Step, "Looking for newer versions..."),
            Line(Text, "  jq 1.8.2 (official), replaces 1.8.1"),
            Line(Step, "Verifying integrity of jq..."),
            Line(Ok, "jq        1.8.1 → 1.8.2"),
            Line(Sum, "1 package upgraded."),
        ],
    },
    Command {
        name: "search",
        run: "ferro search python",
        out: &[
            Line(
                Text,
                "ruff    0.17.6    An extremely fast Python linter and code formatter",
            ),
            Line(
                Text,
                "uv      0.13.10   An extremely fast Python package and project manager",
            ),
            Line(Dim, "2 packages"),
        ],
    },
    Command {
        name: "info",
        run: "ferro info ripgrep",
        out: &[
            Line(Sum, "ripgrep 16.0.0"),
            Line(Text, "Recursively search directories for a regex pattern"),
            Line(Dim, "License:       Unlicense OR MIT"),
            Line(Dim, "Registry:      official"),
            Line(Dim, "Platforms:     macos, linux · x86_64, aarch64"),
            Line(Dim, "Commands:      rg"),
        ],
    },
    Command {
        name: "list",
        run: "ferro list",
        out: &[
            Line(Text, "bat       0.27.0"),
            Line(Text, "fzf       0.75.0"),
            Line(Text, "ripgrep   16.0.0"),
            Line(Dim, "3 packages installed"),
        ],
    },
    Command {
        name: "outdated",
        run: "ferro outdated",
        out: &[
            Line(Text, "jq        1.8.1 → 1.8.2"),
            Line(Dim, "Run `ferro upgrade` to upgrade them."),
        ],
    },
    Command {
        name: "doctor",
        run: "ferro doctor",
        out: &[
            Line(Ok, "database       intact, schema 7"),
            Line(Ok, "packages       3 installed, every command in place"),
            Line(
                Ok,
                "build isolation bubblewrap: no network, writes only in the build directory",
            ),
            Line(Sum, "Your system is ready to forge."),
        ],
    },
    Command {
        name: "cleanup",
        run: "ferro cleanup",
        out: &[
            Line(Ok, "2 leftover(s) of interrupted operations removed"),
            Line(Ok, "3 cached artifact(s) removed"),
            Line(Sum, "18.3 MB freed."),
        ],
    },
    Command {
        name: "autoremove",
        run: "ferro autoremove",
        out: &[
            Line(Ok, "oniguruma 6.9.10 uninstalled"),
            Line(Sum, "1 package removed."),
        ],
    },
    Command {
        name: "pin",
        run: "ferro pin jq",
        out: &[
            Line(Ok, "jq        pinned at 1.8.2"),
            Line(Dim, "`ferro upgrade` leaves it alone."),
        ],
    },
    Command {
        name: "unpin",
        run: "ferro unpin jq",
        out: &[Line(Ok, "jq        unpinned")],
    },
    Command {
        name: "services",
        run: "ferro services start web",
        out: &[
            Line(
                Ok,
                "web       started (running), log in ~/.ferro/logs/web.log",
            ),
            Line(Dim, "systemd (user) on Linux, launchd on macOS"),
        ],
    },
    Command {
        name: "tap",
        run: "ferro tap add community https://example.org/registry.git --key ed25519:…",
        out: &[
            Line(Step, "Fetching https://example.org/registry.git..."),
            Line(Ok, "community    added, 28 formula(s), signed (version 4)"),
        ],
    },
    Command {
        name: "config",
        run: "ferro config list",
        out: &[
            Line(Text, "download.retries               3"),
            Line(Text, "build.sandbox                  auto"),
            Line(Text, "security.require_signatures    false"),
        ],
    },
    Command {
        name: "history",
        run: "ferro history",
        out: &[
            Line(Text, "#3   install   bat 0.27.0       done"),
            Line(Text, "#2   install   fd 10.5.2        done"),
            Line(Text, "#1   install   ripgrep 16.0.0   done"),
        ],
    },
    Command {
        name: "rollback",
        run: "ferro rollback",
        out: &[
            Line(Text, "Undoing #3: install bat 0.27.0"),
            Line(Ok, "bat       0.27.0 uninstalled"),
            Line(Sum, "Operation #3 undone."),
        ],
    },
];

/// The modules of the engine, in the order of the architecture table.
pub const MODULES: [&str; 14] = [
    "ferro-cli",
    "ferro-core",
    "ferro-resolver",
    "ferro-installer",
    "ferro-downloader",
    "ferro-registry",
    "ferro-formula",
    "ferro-build",
    "ferro-cache",
    "ferro-security",
    "ferro-services",
    "ferro-config",
    "ferro-db",
    "ferro-platform",
];

/// The products of the ecosystem.
pub const PRODUCTS: [&str; 7] = [
    "CLI", "Registry", "Formula", "Build", "Security", "Bundle", "TUI",
];

/// The commands of the repositories section.
pub const TAP_COMMANDS: [&str; 4] = [
    "ferro tap add community https://example.org/registry.git --key ed25519:…",
    "ferro tap verify community",
    "ferro tap policy community --builds deny",
    "ferro tap sign ./my-registry --key signing.key",
];

/// The commands of the services section.
pub const SERVICE_COMMANDS: [&str; 5] = [
    "ferro services list",
    "ferro services start web",
    "ferro services stop web",
    "ferro services restart web",
    "ferro services info web",
];

/// The two addresses of the site, and so of its installation script: GitHub Pages
/// first, Cloudflare R2 as its mirror (the script and the binaries only).
pub const PRIMARY_ORIGIN: &str = "https://maxlestage.github.io/FERRO";
pub const MIRROR_ORIGIN: &str = "https://pub-0c43905aeb2a4cc093abb9c25e9df233.r2.dev";

/// The other address, for a page served from `origin`.
pub fn other_origin(origin: &str) -> &'static str {
    if origin.trim_end_matches('/') == PRIMARY_ORIGIN {
        MIRROR_ORIGIN
    } else {
        PRIMARY_ORIGIN
    }
}

/// The usage guide: the anchor of each section and its commands, in the order of
/// `Guide::sections` (the same in every language).
pub const GUIDE: [(&str, &[&str]); 25] = [
    (
        "start",
        &[
            "ferro doctor",
            "ferro search grep",
            "ferro info ripgrep",
            "ferro install ripgrep",
            "rg --version",
            "ferro list --versions",
        ],
    ),
    (
        "find",
        &[
            "ferro search json",
            "ferro search --category search",
            "ferro search",
            "ferro info jq",
        ],
    ),
    (
        "install",
        &[
            "ferro install ripgrep fd bat",
            "ferro install deno@2",
            "ferro install community/tool",
            "ferro install ./tool.toml",
            "ferro install bat --dry-run",
        ],
    ),
    (
        "homebrew",
        &[
            "ferro install wget",
            "ferro install homebrew/jq",
            "ferro brew install --cask zed",
            "ferro brew search editor",
            "ferro upgrade",
        ],
    ),
    (
        "takeover",
        &[
            "ferro brew status",
            "ferro brew services",
            "ferro brew bundle dump",
            "ferro brew bundle",
            "ferro brew tap acme/tools",
            "ferro brew retire",
            "ferro brew restore",
        ],
    ),
    (
        "remove",
        &[
            "ferro uninstall fd",
            "ferro autoremove --dry-run",
            "ferro autoremove",
        ],
    ),
    (
        "upgrade",
        &[
            "ferro update",
            "ferro outdated",
            "ferro list --released",
            "ferro upgrade",
            "ferro upgrade ripgrep",
            "ferro pin deno",
            "ferro pins",
            "ferro unpin deno",
        ],
    ),
    (
        "build",
        &[
            "ferro install tokei --build-from-source",
            "ferro install tokei --build-from-source --yes",
            "ferro config get build.sandbox",
            "ferro reproduce tokei",
        ],
    ),
    (
        "versions",
        &[
            "ferro install go@<version> --side-by-side",
            "ferro versions go",
            "ferro switch go <version>",
            "ferro uninstall go@<version>",
        ],
    ),
    (
        "directory",
        &[
            "ferro use go@<version>",
            "ferro use --global go@<version>",
            "ferro activate",
            "ferro current",
            "ferro install",
            "ferro exec -- go build",
        ],
    ),
    (
        "undo",
        &[
            "ferro history",
            "ferro rollback --dry-run",
            "ferro rollback",
            "ferro rollback --transaction 12",
        ],
    ),
    (
        "environments",
        &[
            "ferro bundle export",
            "ferro bundle diff",
            "ferro bundle import",
            "ferro bundle sync --prune",
            "ferro profile save work",
            "ferro profile use work",
            "ferro profile use",
        ],
    ),
    (
        "recovery",
        &[
            "ferro snapshot create",
            "ferro snapshot list",
            "ferro snapshot restore --dry-run",
            "ferro snapshot export work --format json",
            "ferro rollback ripgrep",
            "ferro rollback --all",
            "ferro clean --dry-run",
            "ferro clean --deep",
        ],
    ),
    (
        "profiles",
        &[
            "ferro profile create research --description \"Experiments\"",
            "ferro profile switch research",
            "ferro --profile default list",
            "ferro profile list",
            "ferro profile switch default",
            "ferro profile delete research",
        ],
    ),
    (
        "policies",
        &[
            "ferro policy test --file team.toml",
            "ferro policy apply team.toml",
            "ferro policy follow company",
            "ferro policy show",
            "ferro policy clear",
        ],
    ),
    (
        "registries",
        &[
            "ferro tap add community https://example.org/registry.git --key ed25519:…",
            "ferro tap list",
            "ferro tap info community",
            "ferro tap policy community --builds deny",
            "ferro update community",
            "ferro tap remove community",
        ],
    ),
    (
        "publish",
        &[
            "ferro formula new tool --version 1.1.0 --output my-registry/formulas/tool/tool-1.1.0.toml",
            "ferro formula check my-registry --run",
            "ferro formula bump my-registry --run",
            "ferro key generate signing.key",
            "ferro tap sign my-registry --key signing.key",
            "ferro tap withdraw my-registry tool@1.1.0 --severity dangerous --instead 1.1.1 --reason \"…\"",
        ],
    ),
    (
        "services",
        &[
            "ferro services list",
            "ferro services start web",
            "ferro services info web",
            "ferro services stop web",
        ],
    ),
    (
        "check",
        &[
            "ferro doctor",
            "ferro audit",
            "ferro audit --deep",
            "ferro audit --vulnerabilities",
            "ferro info ripgrep",
            "ferro sbom --output machine.spdx.json",
        ],
    ),
    (
        "integrity",
        &[
            "ferro verify",
            "ferro verify --deep",
            "ferro verify --package ripgrep",
            "ferro quarantine inspect ripgrep",
            "ferro quarantine ripgrep",
            "ferro quarantine restore ripgrep",
        ],
    ),
    (
        "understand",
        &[
            "ferro why bat",
            "ferro why --tree bat",
            "ferro graph",
            "ferro graph --format dot",
            "ferro graph --upgrade",
            "ferro install ripgrep --explain",
            "ferro uninstall fd --explain",
            "ferro doctor --fix",
        ],
    ),
    (
        "settings",
        &[
            "ferro config list",
            "ferro config set download.parallel 8",
            "ferro config set security.attestations required",
            "ferro config reset",
        ],
    ),
    (
        "terminal",
        &[
            "ferro ui",
            "ferro desktop",
            "ferro completions zsh > ~/.zfunc/_ferro",
            "ferro list --json",
            "ferro upgrade --verbose",
        ],
    ),
    (
        "formulas",
        &[
            "ferro formula new tool",
            "ferro formula digest https://example.org/tool-1.0.0.tar.gz",
            "ferro formula check tool.toml",
            "ferro install ./tool.toml",
        ],
    ),
    (
        "cleanup",
        &[
            "ferro cleanup --dry-run",
            "ferro cleanup",
            "ferro cache info",
            "ferro version",
            "ferro self update",
        ],
    ),
];

/// The binaries the CI builds (`dl/ferro-<asset>.tar.gz` and its `.sha256`), in the
/// order of `Get::platforms`.
pub const ASSETS: [&str; 4] = [
    "macos-aarch64",
    "macos-x86_64",
    "linux-x86_64",
    "linux-aarch64",
];

/// How to get FERRO: its binary, downloaded and checked by the installation script.
pub const GET_COMMANDS: [&str; 3] = [
    "curl -fsSL https://maxlestage.github.io/FERRO/install.sh | sh",
    "echo 'export PATH=\"$HOME/.ferro/bin:$PATH\"' >> ~/.profile",
    "ferro doctor",
];

/// Versions per directory: the commands shown beside the session.
pub const VERSION_COMMANDS: [&str; 5] = [
    "ferro use go@1.26",
    "ferro use --global go",
    "eval \"$(ferro activate zsh)\"",
    "ferro current",
    "ferro exec -- go build",
];

/// The `ferro.toml` of the session: `(key, value)` lines, a section with an empty
/// value.
pub const PROJECT_FILE: [(&str, &str); 3] = [
    ("[tools]", ""),
    ("go", "\"1.26\""),
    ("ripgrep", "\"latest\""),
];

/// What a line of the session is.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Shell {
    /// A command typed in a directory.
    Typed(&'static str),
    /// What FERRO answers.
    Done,
    /// What the command prints, its version brought out.
    Version(&'static str),
}

/// A shell with the hook (zsh: it follows as soon as the directory changes), moving
/// between a project and the rest of the machine, as `ferro` 0.36 and `go version`
/// print it.
pub const VERSION_SESSION: [(Shell, &str); 9] = [
    (Shell::Typed("~/code/api"), "ferro use go@1.26"),
    (Shell::Done, "✓ go 1.26.3 is used in ~/code/api"),
    (Shell::Typed("~/code/api"), "go version"),
    (
        Shell::Version("go1.26.3"),
        "go version go1.26.3 linux/amd64",
    ),
    (Shell::Typed("~/code/api"), "cd ~"),
    (Shell::Typed("~"), "go version"),
    (
        Shell::Version("go1.27.4"),
        "go version go1.27.4 linux/amd64",
    ),
    (Shell::Typed("~"), "cd code/api && go version"),
    (
        Shell::Version("go1.26.3"),
        "go version go1.26.3 linux/amd64",
    ),
];

pub const BUNDLE_COMMANDS: [&str; 3] = [
    "ferro bundle export",
    "ferro bundle import",
    "ferro bundle sync --prune",
];

/// The other sites of the author.
pub const SAME_AUTHOR: [(&str, &str); 6] = [
    ("Rythme", "https://maxlestage.github.io/Rythme/"),
    ("Facile", "https://maxlestage.github.io/Facile/"),
    ("RYVEX", "https://maxlestage.github.io/RYVEX/"),
    ("VYRON", "https://maxlestage.github.io/VYRON/"),
    ("HOSTRIX", "https://maxlestage.github.io/HOSTRIX/"),
    ("RUNIX", "https://maxlestage.github.io/RUNIX/"),
];

/// The anchors of the paragraphs of the legal page, in their order.
pub const LEGAL_IDS: [&str; 7] = [
    "publisher",
    "hosting",
    "privacy",
    "storage",
    "property",
    "licence",
    "project",
];

/// What this site is built with: the other projects of the author, and egui for the
/// interactive demo. Without an address, the name alone: its site is not online.
pub const BUILT_WITH: [(&str, &str); 6] = [
    ("Paquets", ""),
    ("Active", ""),
    ("Vitesse", ""),
    ("Securite", ""),
    ("Memoire", ""),
    ("egui", "https://www.egui.rs/"),
];
