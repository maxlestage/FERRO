//! What the site says that does not depend on the language: the commands and their
//! sample sessions, the modules of the engine, the links.

/// The repository of the project.
pub const REPO: &str = "https://github.com/maxlestage/FERRO";
pub const ISSUES: &str = "https://github.com/maxlestage/FERRO/issues";
pub const SITE_SOURCE: &str = "https://github.com/maxlestage/FERRO/tree/master/site";
pub const AUTHOR: &str = "Maxime Nathan Lestage";
pub const AUTHOR_URL: &str = "https://github.com/maxlestage";
pub const YEAR: &str = "2026";

/// The sections of the home page, in order: their anchors.
pub const SECTIONS: [&str; 15] = [
    "vision",
    "features",
    "commands",
    "demo",
    "install",
    "resolver",
    "formula",
    "taps",
    "security",
    "services",
    "performance",
    "bundle",
    "architecture",
    "ecosystem",
    "platforms",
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

/// The eighteen commands, in the order of the reference table.
pub const COMMANDS: [Command; 18] = [
    Command {
        name: "install",
        run: "ferro install git ripgrep fd",
        out: &[
            Line(Brand, "FERRO"),
            Line(Step, "Resolving packages..."),
            Line(Step, "Downloading packages..."),
            Line(Step, "Verifying integrity..."),
            Line(Step, "Installing packages..."),
            Line(Ok, "git       installed"),
            Line(Ok, "ripgrep   installed"),
            Line(Ok, "fd        installed"),
            Line(Sum, "3 packages installed successfully."),
        ],
    },
    Command {
        name: "uninstall",
        run: "ferro uninstall wget",
        out: &[
            Line(Step, "Removing wget..."),
            Line(Ok, "wget      uninstalled"),
            Line(Sum, "1 package removed."),
        ],
    },
    Command {
        name: "update",
        run: "ferro update",
        out: &[
            Line(Step, "Syncing repositories..."),
            Line(Ok, "official    up to date"),
            Line(Ok, "community   index refreshed"),
            Line(Sum, "Repositories are up to date."),
        ],
    },
    Command {
        name: "upgrade",
        run: "ferro upgrade",
        out: &[
            Line(Step, "Checking installed packages..."),
            Line(Step, "Downloading packages..."),
            Line(Step, "Verifying integrity..."),
            Line(Ok, "git   upgraded"),
            Line(Ok, "fd    upgraded"),
            Line(Sum, "2 packages upgraded."),
        ],
    },
    Command {
        name: "search",
        run: "ferro search python",
        out: &[
            Line(Step, "Searching the catalog..."),
            Line(Text, "python      The Python language"),
            Line(Text, "pyenv       Python version manager"),
            Line(Text, "pipx        Run Python apps in isolation"),
            Line(Dim, "3 results"),
        ],
    },
    Command {
        name: "info",
        run: "ferro info ripgrep",
        out: &[
            Line(Sum, "ripgrep"),
            Line(Text, "Search directories for a regex pattern"),
            Line(Dim, "License       Unlicense OR MIT"),
            Line(Dim, "Depends on    pcre2"),
            Line(Dim, "Platforms     macOS, Linux"),
        ],
    },
    Command {
        name: "list",
        run: "ferro list",
        out: &[
            Line(Text, "fd"),
            Line(Text, "git"),
            Line(Text, "ripgrep"),
            Line(Dim, "3 packages installed"),
        ],
    },
    Command {
        name: "outdated",
        run: "ferro outdated",
        out: &[
            Line(Step, "Comparing versions..."),
            Line(Text, "git    a newer version is available"),
            Line(Text, "node   a newer version is available"),
            Line(Dim, "Run `ferro upgrade` to update them."),
        ],
    },
    Command {
        name: "doctor",
        run: "ferro doctor",
        out: &[
            Line(Step, "Checking your system..."),
            Line(Ok, "PATH is configured"),
            Line(Ok, "Cache is healthy"),
            Line(Ok, "No broken links"),
            Line(Sum, "Your system is ready to forge."),
        ],
    },
    Command {
        name: "cleanup",
        run: "ferro cleanup",
        out: &[
            Line(Step, "Looking for old files..."),
            Line(Ok, "Old versions removed"),
            Line(Ok, "Stale downloads removed"),
            Line(Sum, "Disk space reclaimed."),
        ],
    },
    Command {
        name: "autoremove",
        run: "ferro autoremove",
        out: &[
            Line(Step, "Looking for unused dependencies..."),
            Line(Ok, "2 unused dependencies removed"),
        ],
    },
    Command {
        name: "pin",
        run: "ferro pin node",
        out: &[
            Line(Ok, "node pinned to its current version"),
            Line(Dim, "It will be skipped by `ferro upgrade`."),
        ],
    },
    Command {
        name: "unpin",
        run: "ferro unpin node",
        out: &[
            Line(Ok, "node unpinned"),
            Line(Dim, "It will follow upgrades again."),
        ],
    },
    Command {
        name: "services",
        run: "ferro services start postgresql",
        out: &[
            Line(Step, "Starting postgresql..."),
            Line(Ok, "postgresql   started"),
        ],
    },
    Command {
        name: "tap",
        run: "ferro tap add https://github.com/example/ferro-repo",
        out: &[
            Line(Step, "Fetching the repository..."),
            Line(Step, "Verifying metadata..."),
            Line(Ok, "example/ferro-repo   tapped"),
        ],
    },
    Command {
        name: "config",
        run: "ferro config",
        out: &[
            Line(Text, "Shows and edits the settings of FERRO:"),
            Line(Dim, "cache, repositories, cleanup, downloads."),
        ],
    },
    Command {
        name: "history",
        run: "ferro history",
        out: &[
            Line(Text, "#3   install git ripgrep fd"),
            Line(Text, "#2   tap community"),
            Line(Text, "#1   update"),
            Line(Dim, "3 operations"),
        ],
    },
    Command {
        name: "rollback",
        run: "ferro rollback",
        out: &[
            Line(Step, "Rolling back operation #3..."),
            Line(Ok, "Previous state restored"),
        ],
    },
];

/// The modules of the engine, in the order of the architecture table.
pub const MODULES: [&str; 14] = [
    "CLI",
    "Core",
    "Resolver",
    "Installer",
    "Downloader",
    "Registry",
    "Formula Engine",
    "Build Engine",
    "Cache",
    "Security",
    "Services",
    "Config",
    "Database",
    "Platform",
];

/// The products of the ecosystem.
pub const PRODUCTS: [&str; 7] = [
    "CLI", "Registry", "Formula", "Build", "Security", "Bundle", "TUI",
];

/// The commands of the repositories section.
pub const TAP_COMMANDS: [&str; 4] = [
    "ferro tap community",
    "ferro tap add https://github.com/example/ferro-repo",
    "ferro tap list",
    "ferro tap remove community",
];

/// The commands of the services section.
pub const SERVICE_COMMANDS: [&str; 5] = [
    "ferro services list",
    "ferro services start postgresql",
    "ferro services stop postgresql",
    "ferro services restart redis",
    "ferro services status nginx",
];

pub const BUNDLE_COMMANDS: [&str; 3] = [
    "ferro bundle export",
    "ferro bundle import",
    "ferro bundle sync",
];

/// An illustrative formula, in TOML: `(key, value)` lines, sections with an empty value.
pub const FORMULA: [(&str, &str); 21] = [
    ("[formula]", ""),
    ("name", "\"ripgrep\""),
    ("version", "\"14.1.1\""),
    ("description", "\"Search directories for a regex pattern\""),
    ("homepage", "\"https://example.com/ripgrep\""),
    ("license", "\"Unlicense OR MIT\""),
    ("[source]", ""),
    ("url", "\"https://example.com/ripgrep-14.1.1.tar.gz\""),
    ("sha256", "\"…\""),
    ("[dependencies]", ""),
    ("build", "[\"rust\"]"),
    ("runtime", "[\"pcre2\"]"),
    ("[build]", ""),
    ("run", "[\"cargo build --release\"]"),
    ("[install]", ""),
    ("bin", "[\"target/release/rg\"]"),
    ("[test]", ""),
    ("run", "[\"rg --version\"]"),
    ("[platforms]", ""),
    ("os", "[\"macos\", \"linux\"]"),
    ("arch", "[\"arm64\", \"x86_64\"]"),
];

/// What this site is built with: the other projects of the author, and egui for the
/// interactive demo.
pub const BUILT_WITH: [(&str, &str); 7] = [
    ("Paquets", "https://paquets-90dfc06b6fea.herokuapp.com/"),
    ("Active", "https://active-c1883a966650.herokuapp.com/"),
    ("Vitesse", "https://vitesse-f16135654c3d.herokuapp.com/"),
    ("Securite", "https://securite-2db4c1994be7.herokuapp.com/"),
    ("Memoire", "https://memoire-7f4525f1fdaf.herokuapp.com/"),
    ("Nuage DB", "https://github.com/maxlestage/Nuage"),
    ("egui", "https://github.com/emilk/egui"),
];
