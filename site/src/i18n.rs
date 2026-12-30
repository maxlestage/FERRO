//! The languages of the site (English, French, Spanish): every text. The language of a
//! page comes from its URL (`/en/`, `/fr/`, `/es/`).
//!
//! Each language is a [`Texts`] constant: forgetting a translation is a compile error.

#[derive(Clone, Copy, PartialEq, Eq, Debug, Hash)]
pub enum Lang {
    En,
    Fr,
    Es,
}

impl Lang {
    /// In the order of the selector.
    pub const ALL: [Lang; 3] = [Lang::En, Lang::Fr, Lang::Es];

    pub fn code(self) -> &'static str {
        self.pick(["en", "fr", "es"])
    }

    pub fn name(self) -> &'static str {
        self.pick(["English", "Français", "Español"])
    }

    /// The Open Graph locale.
    pub fn locale(self) -> &'static str {
        self.pick(["en_US", "fr_FR", "es_ES"])
    }

    /// Picks the value of this language in `[en, fr, es]`.
    pub fn pick<T: Copy>(self, values: [T; 3]) -> T {
        values[match self {
            Lang::En => 0,
            Lang::Fr => 1,
            Lang::Es => 2,
        }]
    }

    /// `en`, `fr` or `es` exactly.
    pub fn parse(code: &str) -> Option<Lang> {
        Lang::ALL.into_iter().find(|l| l.code() == code)
    }

    /// The language of a tag such as `fr-CA` or `ES`.
    pub fn from_tag(tag: &str) -> Option<Lang> {
        Lang::parse(&tag.get(..2)?.to_ascii_lowercase())
    }

    pub fn texts(self) -> &'static Texts {
        self.pick([&EN, &FR, &ES])
    }
}

/// The preferred supported language of an `Accept-Language` header, English by default.
pub fn pick_lang(header: &str) -> Lang {
    let mut ranked: Vec<(Lang, f32)> = header
        .split(',')
        .filter_map(|part| {
            let mut pieces = part.trim().split(";q=");
            let lang = Lang::from_tag(pieces.next()?)?;
            let q = pieces
                .next()
                .and_then(|q| q.trim().parse().ok())
                .unwrap_or(1.0);
            Some((lang, q))
        })
        .collect();
    // Stable: equal weights keep the order of the header.
    ranked.sort_by(|a, b| b.1.total_cmp(&a.1));
    ranked.first().map_or(Lang::En, |r| r.0)
}

/// The heading of a section: a short label, the title and a lead paragraph.
pub struct Head {
    pub label: &'static str,
    pub title: &'static str,
    pub lead: &'static str,
}

/// A titled paragraph of the legal page.
pub struct Legal {
    pub title: &'static str,
    pub text: &'static str,
}

/// Installing FERRO, from the site itself: its buttons and its page.
#[derive(Debug)]
pub struct Get {
    /// The button of the navigation.
    pub nav: &'static str,
    /// The main button.
    pub cta: &'static str,
    /// Under the command of the first screen.
    pub hero_note: &'static str,
    pub copy: &'static str,
    pub copied: &'static str,
    pub title: &'static str,
    pub lead: &'static str,
    /// Three steps: run the script, the `PATH`, check.
    pub steps: [(&'static str, &'static str); 3],
    pub window_title: &'static str,
    pub window: &'static str,
    /// What its picture shows.
    pub window_picture: &'static str,
    pub script_title: &'static str,
    pub script: [&'static str; 4],
    pub platforms_title: &'static str,
    pub platforms_lead: &'static str,
    /// In the order macOS Apple Silicon, macOS Intel, Linux x86_64, Linux ARM64.
    pub platforms: [&'static str; 4],
    pub archive: &'static str,
    pub update_title: &'static str,
    pub update: &'static str,
    pub uninstall_title: &'static str,
    pub uninstall: &'static str,
    /// Before the other address of the same script.
    pub elsewhere: &'static str,
    pub requirements: &'static str,
}

/// The usage guide: every task, step by step, with its commands.
#[derive(Debug)]
pub struct Guide {
    pub nav: &'static str,
    pub title: &'static str,
    pub lead: &'static str,
    pub contents: &'static str,
    /// Title and explanation of each section, in the order of `data::GUIDE`.
    pub sections: [(&'static str, &'static str); 25],
    pub more: &'static str,
}

pub struct Texts {
    // ----- Page -----
    pub meta_title: &'static str,
    pub meta_description: &'static str,
    pub skip: &'static str,
    pub brand_aria: &'static str,
    pub nav_aria: &'static str,
    pub menu: &'static str,
    pub lang_aria: &'static str,
    /// Features, Commands, Security, Catalog, Architecture.
    pub nav: [&'static str; 5],
    pub nav_demo: &'static str,
    pub status: &'static str,
    pub loader: &'static str,

    // ----- Hero -----
    pub hero_eyebrow: &'static str,
    pub tagline: &'static str,
    pub motto: [&'static str; 4],
    pub hero_lead: &'static str,
    pub cta_explore: &'static str,
    pub scroll: &'static str,
    pub term_title: &'static str,
    pub term_replay: &'static str,
    pub preview: &'static str,

    // ----- Vision -----
    pub vision: Head,
    pub vision_more: &'static str,
    pub pillars: [(&'static str, &'static str); 4],
    /// Commands, Rust crates, official packages, Rust, other runtimes.
    pub stats: [&'static str; 5],

    // ----- Sections -----
    pub features: Head,
    pub feature_list: [(&'static str, &'static str); 12],
    pub commands: Head,
    pub command_list: [&'static str; 18],
    pub commands_aria: &'static str,
    pub catalog: Head,
    pub catalog_search: &'static str,
    /// The descriptions of the official packages in this language, by name; the
    /// formula's own (English) when a package is not listed.
    pub catalog_descriptions: &'static [(&'static str, &'static str)],
    pub catalog_packages: &'static str,
    pub catalog_empty: &'static str,
    pub catalog_commands: &'static str,
    pub catalog_license: &'static str,
    /// Followed by the platforms where a package is built from source.
    pub catalog_built: &'static str,
    pub demo: Head,
    pub demo_points: [&'static str; 3],
    pub demo_cta: &'static str,
    pub demo_page_title: &'static str,
    pub demo_loading: &'static str,
    pub demo_failed: &'static str,
    pub install: Head,
    pub sources: [(&'static str, &'static str); 5],
    pub steps: [&'static str; 4],
    pub get_title: &'static str,
    pub get_note: &'static str,
    /// Installing FERRO: the buttons, the commands to copy, and its page.
    pub get: Get,
    /// The usage guide.
    pub guide: Guide,
    pub resolver: Head,
    pub resolver_list: [&'static str; 8],
    pub resolver_aria: &'static str,
    pub formula: Head,
    pub formula_fields: [&'static str; 14],
    pub formula_note: &'static str,
    pub taps: Head,
    pub tap_list: [&'static str; 9],
    pub security: Head,
    pub security_list: [&'static str; 11],
    pub verified: &'static str,
    pub limits_title: &'static str,
    pub limits: [&'static str; 5],
    pub services: Head,
    /// Running, stopped.
    pub service_states: [&'static str; 2],
    pub services_note: &'static str,
    pub performance: Head,
    pub performance_list: [&'static str; 9],
    pub downloads: &'static str,
    pub bundle: Head,
    pub bundle_list: [(&'static str, &'static str); 3],
    pub versions: Head,
    pub versions_list: [&'static str; 5],
    pub versions_note: &'static str,
    pub architecture: Head,
    pub module_roles: [&'static str; 14],
    pub ecosystem: Head,
    pub product_roles: [&'static str; 7],
    pub roadmap_title: &'static str,
    /// Phase, state, what it is.
    pub roadmap: [(&'static str, &'static str, &'static str); 32],
    pub platforms: Head,
    pub platform_list: [(&'static str, &'static str, &'static str); 3],
    pub history: Head,
    /// Version, what it brought.
    pub history_list: [(&'static str, &'static str); 118],
    pub faq: Head,
    /// Question, answer.
    pub faq_list: [(&'static str, &'static str); 8],

    // ----- Call to action -----
    pub cta_title: &'static str,
    pub cta_text: &'static str,
    pub top: &'static str,

    // ----- Footer -----
    pub footer_about: &'static str,
    /// Product, Engine, Resources, Commands, Built with, Legal, App, Same author.
    pub footer_cols: [&'static str; 8],
    pub footer_project: [&'static str; 4],
    /// The installation script, among the resources.
    pub footer_script: &'static str,
    pub footer_built: &'static str,
    pub footer_legal: &'static str,
    pub footer_sitemap: &'static str,
    pub footer_privacy: &'static str,
    pub footer_app: [&'static str; 2],
    /// Installing the site as an app: the title, then each device and what to do.
    pub footer_install: &'static str,
    pub footer_install_how: [(&'static str, &'static str); 3],
    pub footer_languages: &'static str,
    pub footer_rights: &'static str,
    pub footer_disclaimer: &'static str,
    pub footer_made: &'static str,
    /// Followed by the name of the author.
    pub footer_signature: &'static str,

    // ----- Legal page -----
    pub legal_title: &'static str,
    pub legal_lead: &'static str,
    pub legal: [Legal; 7],
    pub back_home: &'static str,

    // ----- Not found -----
    pub nf_title: &'static str,
    pub nf_text: &'static str,

    // ----- Offline -----
    pub offline_title: &'static str,
    pub offline_text: &'static str,
    pub offline_retry: &'static str,
    pub pick_language: &'static str,
}

pub const EN: Texts = Texts {
    meta_title: "FERRO — The Rust-native package manager",
    meta_description: "FERRO is a modern package manager for macOS and Linux, written entirely in Rust: fast installs, smart dependency resolution, reproducible environments and security by design.",
    skip: "Skip to content",
    brand_aria: "FERRO, home",
    nav_aria: "Main navigation",
    menu: "Menu",
    lang_aria: "Language",
    nav: [
        "Features",
        "Commands",
        "Security",
        "Catalog",
        "Architecture",
    ],
    nav_demo: "Demo",
    status: concat!(
        "Version 0.121 · ",
        env!("CATALOG_COUNT"),
        " packages, and Homebrew's"
    ),
    loader: "Heating the forge",

    hero_eyebrow: "The Rust-native package manager",
    tagline: "Forge your environment.",
    motto: ["Fast.", "Reliable.", "Secure.", "Native."],
    hero_lead: "Install, update and manage your tools, apps, libraries and services straight from the terminal. One native engine, 100% Rust, for macOS and Linux.",
    cta_explore: "Explore FERRO",
    scroll: "Scroll",
    term_title: "terminal — ferro",
    term_replay: "Replay",
    preview: "Interface preview, for illustration",

    vision: Head {
        label: "Vision",
        title: "A package manager built for developers.",
        lead: "FERRO is a modern package manager, written entirely in Rust, that simplifies installing, managing, updating and removing software on macOS and Linux.",
    },
    vision_more: "Inspired by the features and the simplicity of Homebrew, FERRO goes further where it matters: every operation is a transaction that can be rolled back, registries are signed, builds from source are isolated, and a whole environment can be written down and reproduced elsewhere. Any developer gets the tools they need in seconds, without handling downloads, paths, versions, dependencies or builds by hand.",
    pillars: [
        (
            "Fast",
            "Prebuilt binaries first, verified artifacts kept in a cache, interrupted downloads resumed: your tools are ready in seconds.",
        ),
        (
            "Reliable",
            "A resolver that chooses coherent versions, transactions that undo themselves on failure, a history and a rollback for every operation.",
        ),
        (
            "Secure",
            "SHA-256 for every artifact, Ed25519 signatures for registries, isolated builds, and an audit of what was installed.",
        ),
        (
            "Native",
            "One engine written in Rust. No Python, Ruby or Node.js needed to run it.",
        ),
    ],
    stats: [
        "commands",
        "Rust crates",
        "official packages",
        "Rust",
        "Python, Ruby or Node.js runtime",
    ],
    features: Head {
        label: "Features",
        title: "Everything a package manager should do.",
        lead: "Tools, applications, libraries and services: one command line for all of them.",
    },
    feature_list: [
        (
            "Install and uninstall",
            "Add or remove software with one command. Downloads, paths and links are handled for you.",
        ),
        (
            "Automatic dependencies",
            "Dependencies are resolved and installed first; the ones nothing needs anymore can be removed.",
        ),
        (
            "Global or single updates",
            "Upgrade everything at once or one package at a time, after seeing what is outdated.",
        ),
        (
            "Catalog search",
            "Search the catalog by name, description or category, and read a package before installing it.",
        ),
        (
            "Version management",
            "Pin a version, unpin it later, and require versions in formulas (openssl >= 3).",
        ),
        (
            "Binaries or source",
            "Verified prebuilt binaries when they exist, an isolated build from source otherwise, shown before it runs.",
        ),
        (
            "Service management",
            "Start, stop and restart background services, through systemd or launchd, for your user.",
        ),
        (
            "Cache",
            "Verified artifacts are kept and checked again before reuse; interrupted downloads resume.",
        ),
        (
            "Conflict detection",
            "Version conflicts are found and explained before anything is written to disk.",
        ),
        (
            "Cleanup",
            "Leftovers, unused dependencies and cached files are removed on demand.",
        ),
        (
            "Registries",
            "Official, community, private or local registries, signed with Ed25519, each with its trust policy.",
        ),
        (
            "Audit",
            "Every installed file is compared with its recorded SHA-256, and every package says where it comes from.",
        ),
    ],
    commands: Head {
        label: "Commands",
        title: "Eighteen essential commands, one vocabulary.",
        lead: "A simple, readable and modern command line. Pick a command to see it at work.",
    },
    command_list: [
        "Install software",
        "Remove software",
        "Refresh the registries",
        "Upgrade the installed software",
        "Search for software",
        "Show the information of a package",
        "List the installed packages",
        "Find the outdated versions",
        "Diagnose problems",
        "Clean up old files",
        "Remove the unused dependencies",
        "Pin a version",
        "Unpin a version",
        "Manage services",
        "Add or manage registries",
        "Configure FERRO",
        "Show the history of operations",
        "Return to a previous state when possible",
    ],
    commands_aria: "FERRO commands",
    catalog: Head {
        label: "Catalog",
        title: concat!(
            env!("CATALOG_COUNT"),
            " packages, verified on four platforms."
        ),
        lead: "The official catalog, built into ferro and refreshed by ferro update: every artifact checked against its SHA-256, every package installed and run by the CI on macOS and Linux, Intel and ARM.",
    },
    catalog_search: "Search packages…",
    // Those whose own description names a site this one does not.
    catalog_descriptions: &[
        (
            "actionlint",
            "A static checker for the workflow files of Actions",
        ),
        (
            "gh",
            "The site of code repositories on the command line: pull requests, issues, releases and workflows",
        ),
    ],
    catalog_packages: "packages",
    catalog_empty: "No package matches: try another word.",
    catalog_commands: "Commands:",
    catalog_license: "License:",
    catalog_built: "Built from source on",
    demo: Head {
        label: "Interactive demo",
        title: "Try FERRO without installing anything.",
        lead: "A simulated FERRO, right in your browser: browse a catalog, install packages, start services, and see the command behind every action.",
    },
    demo_points: [
        "A graphical interface drawn with egui, in Rust and WebAssembly",
        "Every action shows its ferro command",
        "Nothing is installed: it is a simulation",
    ],
    demo_cta: "Open the demo",
    demo_page_title: "FERRO — Interactive demo",
    demo_loading: "Lighting the forge…",
    demo_failed: "This demo needs WebGL, which this browser does not provide. The rest of the site works without it.",
    install: Head {
        label: "Smart installation",
        title: "One command, several ways to install.",
        lead: "FERRO prefers prebuilt binaries when they are available and verified, to speed up installations, and compiles from source when it has to.",
    },
    sources: [
        (
            "Prebuilt binaries",
            "Published by the projects, verified with SHA-256, installed.",
        ),
        (
            "Builds from source",
            "Cargo, Make, CMake or Meson, isolated, after showing the commands.",
        ),
        (
            "Archives",
            "tar.gz, tar.xz, zip, crates.io packages and bare executables.",
        ),
        (
            "Formula files",
            "Install straight from a .toml file of your own.",
        ),
        (
            "Registries",
            "Git, archive or local directory, signed or not.",
        ),
    ],
    steps: ["Resolve", "Download", "Verify", "Install"],
    get_title: "Get FERRO",
    get_note: "No Rust, no Cargo, no root: the script downloads the binary for your machine (macOS or Linux, x86_64 or ARM64), checks its SHA-256 and puts it in ~/.ferro/bin. Then ferro self update updates FERRO, signed by its CI. FERRO is proprietary software.",
    get: Get {
        nav: "Install",
        cta: "Install FERRO",
        hero_note: "One command, from this site · macOS and Linux, x86_64 and ARM64 · no Rust, no Cargo, no root",
        copy: "Copy",
        copied: "Copied",
        title: "Install FERRO",
        lead: "One command in a terminal: the script comes from this site, downloads the binary for your machine from the same place, checks it and puts it in your home directory.",
        steps: [
            (
                "Run the installation script",
                "In a terminal, on macOS or Linux. The address is this site's own: FERRO installs itself through its own channel.",
            ),
            (
                "Put ferro on your PATH",
                "Once, in ~/.profile (or ~/.bashrc, ~/.zshrc), then open a new terminal.",
            ),
            (
                "Check, and install a first package",
                "ferro doctor checks the installation; then ferro install ripgrep, for example.",
            ),
        ],
        window_title: "Prefer a window?",
        window: "Once FERRO is installed, ferro desktop installs its window, FERRO Desktop, puts it among your applications and opens it. Its SHA-256 and the signature of FERRO's CI are checked first. It shows what is installed, what can be updated, a search and the services, and shows the plan before any change. For Macs with Apple silicon and for Linux; ferro desktop --remove takes it away, and the packages stay.",
        window_picture: "FERRO Desktop: a search for \u{201c}video\u{201d}, with the packages of FERRO and Homebrew and an Install button for each.",
        script_title: "What the script does",
        script: [
            "It finds your system (macOS or Linux) and your processor (x86_64 or ARM64).",
            "It downloads the matching FERRO binary from this site (/dl).",
            "It checks its SHA-256, and that it runs on your machine; otherwise it stops and changes nothing.",
            "It puts it in ~/.ferro/bin: nothing elsewhere, no root, no sudo.",
        ],
        platforms_title: "Or by hand",
        platforms_lead: "The same binaries, built and tested by the CI: download the one for your machine, check it with shasum -a 256 -c, extract it and put ferro in a directory on your PATH.",
        platforms: [
            "macOS · Apple Silicon",
            "macOS · Intel",
            "Linux · x86_64",
            "Linux · ARM64",
        ],
        archive: "Archive",
        update_title: "Update",
        update: "ferro self update installs the newest FERRO once it has checked its SHA-256 and that FERRO's CI signed it; the previous binary is kept. Running the script again also works. Your packages and settings stay; ferro version says which one you have.",
        uninstall_title: "Uninstall",
        uninstall: "Stop the services you started (ferro services list), then remove ~/.ferro, with everything FERRO installed, and the PATH line.",
        elsewhere: "If this address does not answer, the same script is also at:",
        requirements: "Needs curl, tar and a terminal. FERRO is proprietary software.",
    },
    guide: Guide {
        nav: "Guide",
        title: "Using FERRO",
        lead: "Everything FERRO does, task by task: what to type, and what happens. Each command can be copied; ferro help <command> tells the rest.",
        contents: "Contents",
        sections: [
            (
                "First steps",
                "Once FERRO is installed, check the installation, find a package, read what is known about it, install it and use it: its command is on your PATH at once. ferro list shows what is installed.",
            ),
            (
                "Find a package",
                "ferro search looks through every registry: the names first, then the categories, then the descriptions; without words, it lists every package. ferro info gives the description, the license, the platforms, the dependencies and the artifact for your machine with its SHA-256.",
            ),
            (
                "Install",
                "Name one package or several: their dependencies are installed first, each once, and every artifact is checked by SHA-256 before anything is put in place. A version can be asked for (deno@2 is any 2.x.y), a registry too (community/tool), or a formula file. --dry-run shows the plan and changes nothing. If an installation fails, nothing is left behind.",
            ),
            (
                "The packages of Homebrew",
                "A name FERRO's registries do not have is looked for in the catalog of Homebrew: ferro install wget installs it with all it needs, without Homebrew or Ruby. The catalog is used only if Homebrew's signature on it is genuine, and each package only if its SHA-256 is the one published. ferro brew install --cask installs applications and fonts, where Homebrew puts them; a vendor's own installer runs only if you accept it.",
            ),
            (
                "Take over from Homebrew",
                "On a machine that has Homebrew, nothing has to be installed again. ferro brew status shows its packages and what FERRO does with each one; ferro upgrade upgrades them with the others, and ferro brew services lists those that run in the background. ferro brew bundle dump writes all you have in a Brewfile, with the extensions of VS Code and the tools of npm, Cargo, Go or uv; ferro brew bundle installs what such a file lists, on another machine for instance. ferro brew tap adds a source other than Homebrew's own. When you are ready, ferro brew retire puts Homebrew aside, without deleting anything, and the brew command calls FERRO: your scripts go on working. ferro brew restore puts it back.",
            ),
            (
                "Remove",
                "ferro uninstall removes the links, the files and the record of a package; a package that another one needs is kept unless you add --force. ferro autoremove then removes the dependencies nothing needs anymore; --dry-run shows them first.",
            ),
            (
                "Stay up to date",
                "ferro update refreshes the official catalog, signed by FERRO's CI, and the registries you added; it says what changed: new versions, withdrawn ones, new keys. ferro outdated lists what has a newer version; ferro upgrade upgrades everything, or the packages named, and puts the previous version back if an upgrade fails. ferro outdated also names what is on its way out, why and until when; FERRO removes nothing by itself. ferro list --released gives the day the installed versions were published, when it is known. ferro pin holds a package at its version, ferro unpin releases it.",
            ),
            (
                "Build from source",
                "When a package has no binary for your machine, or with --build-from-source, FERRO builds it: it shows the commands and asks first (--yes accepts). The build runs isolated, without network access except to fetch its Cargo dependencies, writes only to its own directory and reads only the system and its toolchains. Where the system cannot isolate it, nothing is built unless you allow it (build.sandbox). ferro reproduce builds a package twice, in another directory, at another time and with another number of jobs, and compares the results file by file, then the installed one with them; a difference is explained when it can be proved.",
            ),
            (
                "Several versions at once",
                "A package has one active version and can keep others beside it, with their commands named <command>@<version>. --side-by-side installs one without touching the active one; ferro versions lists them, ferro switch changes which one is active, ferro uninstall <name>@<version> removes a kept one.",
            ),
            (
                "A version per directory",
                "ferro use go@1.26 chooses the version of a package for the directory you are in and those under it: it writes it to the ferro.toml of the directory (to commit with the project) and installs it if it is not installed. Add the shell hook once (ferro activate, one line in your shell's startup file) and the commands follow as you change directory, with nothing between the shell and the command. ferro use --global chooses the version used everywhere else, in a freshly cloned project, ferro install installs what it asks for, ferro current shows the versions in use here, and ferro exec runs a command with them where there is no hook (a script, a CI job).",
            ),
            (
                "History and undo",
                "Every operation is recorded. ferro history lists them; ferro rollback undoes the last one (an installation is removed, an upgrade goes back to the previous version, a removal is installed again), --transaction undoes a specific one, and --dry-run shows it first. For Homebrew's packages, it undoes the last command as a whole, with what came or went for them; what cannot come back is said first.",
            ),
            (
                "Reproduce an environment",
                "ferro bundle export writes your packages, their exact versions, their registries and pins to Ferrofile.toml; ferro bundle import reproduces exactly that on another machine or in CI, or changes nothing; diff compares, sync --prune aligns. A saved environment is a bundle under a name: ferro profile save, then ferro profile use; without a name, use takes the Ferrofile.toml of the project you are in. ferro bundle pack writes a portable bundle, artifacts included: ferro bundle import installs it without a network.",
            ),
            (
                "Snapshots and recovery",
                "ferro snapshot create writes the whole environment down: packages at their versions, registries and keys, pins, running services, the machine. ferro snapshot restore brings it back exactly, or changes nothing, and starts its services again; --file restores one taken on another machine, export writes it as TOML or JSON. ferro rollback <package> undoes the last operation of a package, ferro rollback --all every operation of the last command. ferro clean counts what can go before anything goes, then asks. Homebrew's packages and applications are part of it: each comes back at the same version, or stays as it is with the reason.",
            ),
            (
                "Isolated profiles",
                "ferro profile create research makes a whole environment of its own: its packages and versions, settings, registries, policy and services; only the cache of verified artifacts is shared. ferro profile switch research uses it from now on, ferro --profile production runs one command in another profile; put ~/.ferro/active/bin on your PATH to follow the profile in use. ferro profile list shows them, delete removes one with everything it installed.",
            ),
            (
                "Policies",
                "ferro policy apply team.toml writes the rules of an environment or a team: registries and packages allowed or denied, versions and pre-releases, signed registries and build attestations required, processors and systems, builds, services and their hardening. They are checked before every installation, upgrade, restoration and rollback; ferro policy test lists the installed packages that break one, and a refusal always says which rule refused. For a whole machine, an administrator puts the same file in /etc/ferro/policy.toml. For many machines, a signed registry carries it: ferro policy follow company.",
            ),
            (
                "Other registries",
                "A registry is a directory of formulas: a Git repository, an archive or a folder on your machine. ferro tap add adds one; with --key, FERRO accepts it only if signed by that key, and refuses an older or expired version. ferro tap policy can forbid builds from source for it or limit the hosts of its artifacts. Two registries with the same package: choose with registry/package. A registry can withdraw a version that proves broken or dangerous: FERRO then refuses to install it, and tells those who have it why and what to run; what is installed keeps working. If another registry has the package too, FERRO does not take it silently: it gives the command that chooses it.",
            ),
            (
                "Publish a registry",
                "ferro formula new writes a formula to fill in; with the version in the name of its file, the older ones stay beside the new. ferro formula check my-registry --run says whether the registry can be published: it downloads what each formula gives for the four platforms, checks its SHA-256, its commands and its processor, then installs it aside and runs its test commands, without a network, with nothing of yours in view, 60 seconds at most. ferro formula bump brings the directory to the latest versions and keeps the older ones; with --run it writes only what passes its tests. ferro tap sign signs the whole, again after each change; ferro tap withdraw withdraws a version, with the reason and the one to take instead. Installing a package runs none of its test commands.",
            ),
            (
                "Services",
                "A package whose formula has a service can run in the background, handed to the service manager of your user (systemd or launchd, never as root): ferro services start runs it now and at every login, stop stops it and unregisters it. It is confined by the manager: it reads what your user can, keys and credentials aside, and writes only to its own directory and its log.",
            ),
            (
                "Check",
                "ferro doctor checks the system, the directories, the database, the PATH, the registries and the installed packages. ferro audit compares the installed files with what was recorded at installation; --deep also with the artifact of their registry, checked again; --vulnerabilities lists the vulnerabilities known of what is installed, Homebrew's packages included, and says what it could not check: it asks the public service OSV about the projects, never without being asked to. ferro info shows where a package comes from: its registry, its signing key and, when its project publishes one, its verified build attestation. ferro sbom writes what is installed as a bill of materials, SPDX or CycloneDX, for a customer, an auditor or a scanner: versions, licences, addresses, SHA-256, dependencies, and neither your name nor your machine's.",
            ),
            (
                "Prove and quarantine",
                "ferro verify proves the state of every package: each file against its SHA-256, the missing and unexpected ones, commands, dependencies, trust, with what was expected and what was found; --deep compares with the artifact of the registry and verifies the attestation again. ferro quarantine keeps a changed package from running: its commands off the PATH, its files no longer executable, its service stopped, an incident report written; inspect looks first, restore puts it back, installing it again ends it. ferro watch reports such a change as it happens; --quarantine acts at once.",
            ),
            (
                "Understand and repair",
                "ferro why says why a package is installed: asked for or a dependency, the chain that brought it, what needs it and what its removal would break; --tree draws what it needs, --reverse what needs it. ferro graph draws all that is installed, FERRO's packages and Homebrew's, with what is shared, missing or on its way out; --format writes it for Graphviz or Mermaid, --upgrade tells what an upgrade changes for the others. --explain describes an installation, an upgrade or a removal before it runs, with the reason for each step, and does nothing. ferro doctor --fix applies the corrections the diagnosis proposes, after showing them, and never removes a file FERRO did not install. ferro conflict finds and explains conflicts between commands, dependencies, pins and registries; ferro env shows the variables FERRO gives your shell, and why.",
            ),
            (
                "Settings",
                "ferro config list shows every setting and its value; ferro config set changes one, ferro config reset puts them all back. Among them: download.parallel (packages prepared at once), cache.max_size_mb, build.sandbox, security.require_signatures, security.attestations (check, required or off), services.hardening.",
            ),
            (
                "In the terminal",
                "ferro ui is an interactive interface: what can be updated, what is installed, a search and the services, with the packages of Homebrew beside those of FERRO. A few keys install, update and uninstall; what will change is shown before, with the same command to type. ferro desktop does the same in a window. ferro completions writes the completion script for bash, zsh, fish, elvish or PowerShell. Every command takes --json for scripts, -q to say less and -v to say what it does.",
            ),
            (
                "Write a formula",
                "A formula is a TOML file that describes a package: its versions, its binaries per platform with their SHA-256, or how to build it. ferro formula new writes one to fill in, ferro formula digest gives the SHA-256 of an artifact, ferro formula check validates it, and ferro install ./tool.toml installs from it.",
            ),
            (
                "Clean up",
                "ferro cleanup removes what interrupted operations left and the cached artifacts nothing needs anymore (neither an installed package nor a recent rollback); --dry-run shows what would go and the space freed. ferro cache info tells the size of the cache. ferro self update updates FERRO itself, once its signature is checked.",
            ),
        ],
        more: "Every command, every option and every format, in detail: ferro help, and ferro help <command>.",
    },
    resolver: Head {
        label: "Dependencies",
        title: "An engine that resolves the whole tree.",
        lead: "FERRO builds the dependency graph, orders it and guarantees a coherent installation.",
    },
    resolver_list: [
        "Identifies dependencies automatically",
        "Installs the missing dependencies",
        "Detects version conflicts",
        "Avoids redundant installations",
        "Finds the unused dependencies",
        "Handles circular dependencies",
        "Resolves dependency trees",
        "Guarantees a coherent installation",
    ],
    resolver_aria: "A dependency graph being resolved",
    formula: Head {
        label: "Formulas",
        title: "A recipe for every package.",
        lead: "Each package is described by a formula. Write your own and distribute your software through public or private registries.",
    },
    formula_fields: [
        "Name",
        "Version",
        "Description",
        "Homepage",
        "License",
        "Platforms",
        "Binaries per platform",
        "SHA-256 of each artifact",
        "Dependencies and versions",
        "Sources",
        "Build system",
        "Commands",
        "Service",
        "Tests",
    ],
    formula_note: "The real formula of Go, as in the official registry (one of its four binaries shown).",
    taps: Head {
        label: "Registries",
        title: "Tap into any source of packages.",
        lead: "An extensible system of registries, synchronized into a fast local index.",
    },
    tap_list: [
        "Official registry, built into ferro and refreshed between versions",
        "Community registries",
        "Private registries",
        "Local directories",
        "Git repositories and archives",
        "Ed25519 signatures, checked on every read",
        "Protection against rollback attacks and expired signatures",
        "Trust policy: builds, hosts",
        "Key rotation",
    ],
    security: Head {
        label: "Security",
        title: "Security is a core component.",
        lead: "From the source to your disk, every step is verified and logged.",
    },
    security_list: [
        "SHA-256 of every artifact, checked again from the cache",
        "Registries signed with Ed25519",
        "Protection against malicious archives",
        "HTTPS only, no credentials in addresses",
        "No setuid, no world-writable files",
        "Build commands shown and accepted before they run",
        "Isolated builds: no network, no writes outside (bubblewrap, sandbox-exec)",
        "Audit of installed files (ferro audit)",
        "History of every operation",
        "Transactions undone on failure",
        "Trust policies per registry",
    ],
    verified: "Integrity verified",
    limits_title: "What FERRO does not guarantee",
    limits: [
        "An isolated build reads the programs of the system and its toolchains, nothing else. But a directory on your PATH is readable, with everything in it.",
        "A registry added without a key is trusted as you trust its author and its server.",
        "If as many keys of a registry as its threshold are stolen together, the thief can announce keys of their own: keep them apart.",
        "The deep audit also compares files with the registry. But nothing run from a compromised account can be trusted, FERRO included.",
        "A service reads what your user can, keys and credentials aside: it writes only its own directory.",
    ],
    services: Head {
        label: "Services",
        title: "Your services, one command away.",
        lead: "A simple manager to start, stop and watch services.",
    },
    service_states: ["running", "stopped"],
    services_note: "On macOS FERRO writes a launchd agent, on Linux a systemd unit, for your user only: the service starts at login, restarts as the formula says, and logs to ~/.ferro/logs.",
    performance: Head {
        label: "Cache and performance",
        title: "Designed to skip useless work.",
        lead: "What is already there is not downloaded again, and what is downloaded is verified once more before use. Measured on 24 official packages (237 MB) in a cloud container: 22.7 to 28.8 s one after the other, 14.5 to 17.1 s four at a time (0.17). In a later side-by-side run: 10.7 to 13.5 s with 0.18 where 0.17 takes 12.7 to 15.9 s, and 7.2 to 7.7 s from the cache instead of 9.2 to 9.8 s.",
    },
    performance_list: [
        "Cache of verified artifacts",
        "Reuse after a fresh SHA-256 check",
        "Resumable downloads",
        "Retries with a time limit",
        "Official index built into the binary",
        "Parallel build jobs",
        "Crates downloaded once, checked again for each build",
        "A cache bounded in size (cache.max_size_mb)",
        "Downloads and extraction in parallel, 4 at a time by default",
    ],
    downloads: "Downloaded, verified, cached",
    bundle: Head {
        label: "Reproducible environments",
        title: "Your whole setup, on another machine.",
        lead: "Export the list of your installed software, with its versions and compatible settings, then recreate that environment on another computer.",
    },
    bundle_list: [
        (
            "Export",
            "Write your installed packages and their versions to a file.",
        ),
        (
            "Import",
            "Recreate the same environment on another machine.",
        ),
        ("Sync", "Keep both environments in step over time."),
    ],
    versions: Head {
        label: "Versions per directory",
        title: "The right version, in every directory.",
        lead: "Say once which version of a tool a project uses: FERRO writes it to the project's ferro.toml, installs it if needed, and your shell switches as you change directory. Nothing stands between the shell and the command.",
    },
    versions_list: [
        "ferro use go@1.26 chooses the version for a directory and those under it, and installs it if needed",
        "One line in your shell, once (bash, zsh or fish): the commands follow as you change directory",
        "ferro.toml is committed with the project: ferro install gives a fresh clone its versions",
        "Everywhere else, the active version: ferro use --global changes it",
        "An upgrade keeps the versions your projects still ask for",
    ],
    versions_note: "The hook runs before each prompt and reads only files and links: under a millisecond beyond starting a process, measured. A command then starts exactly as fast as without FERRO. A ferro.toml installs nothing and runs nothing on its own; without the hook, ferro exec runs a command with the versions of the directory.",
    architecture: Head {
        label: "Architecture",
        title: "100% Rust, crate by crate.",
        lead: concat!(
            env!("CRATE_COUNT"),
            " crates, each with one job: the binary, the engine, the resolver, the installer, the build engine, security, services, the interface in the terminal…"
        ),
    },
    module_roles: [
        "Command line: arguments, output, JSON",
        "The engine: plans, operations, registries",
        "Choosing versions: requirements, conflicts",
        "Transactional installation and removal",
        "HTTPS downloads: time limits, retries, resume",
        "Finding formulas: official and added registries",
        "Reading and checking formulas",
        "Builds from source, isolated",
        "Verified artifacts, kept by SHA-256",
        "SHA-256, Ed25519, address policy",
        "Services: systemd and launchd",
        "Directories and settings",
        "The local state, in SQLite",
        "What depends on the operating system",
    ],
    ecosystem: Head {
        label: "Status",
        title: "FERRO takes over from Homebrew, recovers, proves what it installed, watches over it, works offline and updates itself, signed.",
        lead: concat!(
            "Version 0.121: the whole specification is implemented, from the installer to the interface in the terminal, with ",
            env!("CATALOG_COUNT"),
            " official packages kept up to date by the CI, binaries of FERRO signed by its CI and ferro self update, watching, conflicts explained and bundles that install offline, this site, measured performance work, two further security phases, profiles, versions chosen per directory, and an installation without Cargo. What FERRO still cannot guarantee is said below."
        ),
    },
    product_roles: [
        concat!(
            env!("COMMAND_COUNT"),
            " commands, text or JSON output, completions for five shells"
        ),
        concat!(
            env!("CATALOG_COUNT"),
            " official packages, community registries, signed or not"
        ),
        "FFM formulas, written and checked with ferro formula",
        "Cargo, Make, CMake, Meson, isolated",
        "SHA-256, Ed25519, audit, trust policies",
        "Export, import, diff and sync an environment",
        "ferro ui: updates, packages, search and services",
    ],
    roadmap_title: "The last phases",
    roadmap: [
        (
            "11 · Catalog",
            "Done",
            concat!(
                env!("CATALOG_COUNT"),
                " official packages, each verified and installed by the CI on four platforms, brought to their latest release every week."
            ),
        ),
        (
            "12 · Site v2",
            "Done",
            "This site, true to FERRO as it is: catalog, FAQ, history, limits.",
        ),
        (
            "13 · Performance",
            "Done",
            "Downloaded four at a time, extracted ahead on several threads, a cache bounded in size. Every gain measured.",
        ),
        (
            "14 · Security",
            "Done",
            "Builds no longer see your home directory, registries signed by several keys, provenance of sources, delegated keys.",
        ),
        (
            "15 · Profiles",
            "Done",
            "Environments saved under a name or per project, several versions of a package side by side.",
        ),
        (
            "16 · Installation",
            "Done",
            "One command, without Rust or Cargo: binaries built and tested by the CI, checked by SHA-256.",
        ),
        (
            "17 · Limits lifted",
            "Done",
            "Builds that read only what they need, build attestations, delegations with several keys, deep audit, hardened services.",
        ),
        (
            "18 · Install, in plain sight",
            "Done",
            "An Install button on every page, the site's own install command ready to copy, a page of its own.",
        ),
        (
            "19 · Usage guide",
            "Done",
            "Every task, step by step, with its commands to copy, in three languages.",
        ),
        (
            "20 · FERRO, signed",
            "Done",
            "Every binary signed by the CI with Sigstore; ferro self update installs only what the CI of FERRO signed.",
        ),
        (
            "21 · Catalog",
            "Done",
            "92 packages, each installed and run on four platforms, brought to their latest release every week by the CI.",
        ),
        (
            "23 · Intelligence",
            "Done",
            "doctor looks around FERRO and proposes fixes; why explains each package; --explain tells each step before it runs.",
        ),
        (
            "24 · Recovery",
            "Done",
            "Snapshots of the whole environment, rollback by package or by command, clean that counts before anything goes.",
        ),
        (
            "26 · Integrity",
            "Done",
            "verify proves the state of every package, expected and found; quarantine keeps a changed package from running.",
        ),
        (
            "25 and 27 · Profiles and policies",
            "Done",
            "Isolated profiles, each a whole environment; policies in a file, checked before every operation.",
        ),
        (
            "28 · Per directory",
            "Done",
            "ferro use chooses the version of a package for a directory; with the shell hook, the commands follow as you change directory.",
        ),
        (
            "22 · Second mirror",
            "Done",
            "The script and the signed binaries also on Cloudflare R2: installing and updating work even when the website does not answer.",
        ),
        (
            "29 · Watch",
            "Done",
            "ferro watch reports, as it happens, an installed file changed, gone or added; --quarantine acts at once.",
        ),
        (
            "30 · Environment",
            "Done",
            "ferro env shows the variables FERRO gives a shell and why, writes them out and compares them.",
        ),
        (
            "31 · Offline",
            "Done",
            "ferro bundle pack: formulas, artifacts and attestations in one file that installs without a network.",
        ),
        (
            "32 · Conflicts",
            "Done",
            "ferro conflict finds and explains conflicts between commands, dependencies, pins and registries.",
        ),
        (
            "33 · Homebrew",
            "Done",
            "The packages, applications and fonts of Homebrew with all they need, and a Homebrew already there taken over, without reinstalling.",
        ),
        (
            "34 · Real Macs",
            "Done",
            "Tried beside a real Homebrew on Intel and Apple silicon Macs; an operation cut by a power failure (tried on Linux) leaves the old state or the new, whole.",
        ),
        (
            "35 · Vulnerabilities",
            "Done",
            "ferro audit --vulnerabilities lists those known of what is installed, Homebrew's packages included, and says what it could not check.",
        ),
        (
            "36 · Graph",
            "Done",
            "ferro graph shows what needs what, what is on its way out, and what an upgrade changes for the others.",
        ),
        (
            "37 · Shared files",
            "Done",
            "The same package in two profiles takes its room once, on a disk that can (APFS, Btrfs, XFS).",
        ),
        (
            "38 · Reproducible builds",
            "Done",
            "ferro reproduce builds a package twice, compares every file, then compares with the one installed.",
        ),
        (
            "39 · SBOM",
            "Done",
            "ferro sbom writes what is installed as SPDX or CycloneDX, for the tools that read them.",
        ),
        (
            "40 · Registries",
            "Done",
            "A registry is checked by one command before it is published, and can withdraw a version that proves dangerous. Several maintainers who must agree will come with the second one.",
        ),
        (
            "41 · Package health",
            "Done",
            "What Homebrew deprecates or disables is told before an installation and after it, with its last day and what replaces it. ferro info gives the latest release of the project of a package, and its day; ferro list --released, the day of what is installed. Since 0.102, those whose project is archived or gone are told too, once it is sure.",
        ),
        (
            "42 · FERRO Desktop",
            "Done",
            "A window for FERRO, installed by ferro desktop and signed by its CI: what is installed, what can be updated, what can be found, the services, and the plan before any change. It talks to the ferro you have.",
        ),
        (
            "43 · Central policies",
            "Done",
            "The same rules for many machines: a file for the whole machine, or a signed registry that is followed once and carries them. Neither loosens the other, and a refusal says which one refuses.",
        ),
    ],
    platforms: Head {
        label: "Platforms",
        title: "macOS and Linux first.",
        lead: "FERRO starts where developers work every day.",
    },
    platform_list: [
        (
            "macOS",
            "Supported",
            "Intel and Apple Silicon; services through launchd.",
        ),
        (
            "Linux",
            "Supported",
            "x86_64 and ARM64; services through systemd.",
        ),
        (
            "Windows",
            "Not planned",
            "FERRO is made for macOS and Linux.",
        ),
    ],
    history: Head {
        label: "History",
        title: "One version after another, one feature at a time.",
        lead: "What each version of FERRO brought. Nothing to choose: the installation script always installs the latest one.",
    },
    history_list: [
        (
            "0.1",
            "Install, uninstall, list, info; SHA-256, safe extraction, transactions, SQLite, doctor.",
        ),
        (
            "0.2",
            "search, outdated, upgrade, pin, autoremove, cleanup, cache.",
        ),
        (
            "0.3",
            "Registries: tap with Git, archives and directories; update.",
        ),
        ("0.4", "A snapshot of every operation, and rollback."),
        (
            "0.5",
            "The resolver: version requirements, conflicts explained.",
        ),
        (
            "0.6",
            "Builds from source: Cargo, Make, CMake, Meson, shown and accepted.",
        ),
        ("0.7", "Registries signed with Ed25519; keys."),
        (
            "0.8",
            "Provenance, ferro audit, dependencies audited in CI.",
        ),
        (
            "0.9",
            "Isolated builds: bubblewrap on Linux, sandbox-exec on macOS.",
        ),
        ("0.10", "Trust policies per registry; key rotation."),
        ("0.11", "Bundles: export, import, diff, sync."),
        (
            "0.12",
            "Completions for five shells; formula new, check, digest.",
        ),
        ("0.13", "Services, through systemd and launchd."),
        ("0.14", "ferro ui, the interface in the terminal."),
        ("0.15", "The catalog grows: 11 packages."),
        ("0.16", "26 official packages."),
        ("0.17", "Artifacts downloaded several at a time."),
        (
            "0.18",
            "Packages extracted ahead; faster extraction and digests.",
        ),
        (
            "0.19",
            "A cache bounded in size, least recently used out first.",
        ),
        ("0.20", "Builds no longer see your home directory."),
        (
            "0.21",
            "Registries trusted with several keys and a threshold.",
        ),
        (
            "0.22",
            "Provenance of sources, checked against the declared repository.",
        ),
        (
            "0.23",
            "Delegated keys: packages signed by another key, alone.",
        ),
        ("0.24", "Saved environments: under a name or per project."),
        (
            "0.25",
            "Several versions of a package side by side; the original roadmap is complete.",
        ),
        (
            "0.26",
            "Installation without Cargo: one command, binaries checked by SHA-256.",
        ),
        (
            "0.27",
            "Builds read only the system and their toolchains; isolation required by default.",
        ),
        ("0.28", "Versions side by side can be built from source."),
        (
            "0.29",
            "Delegations with several keys, delegating further; key rotations announced by the registry.",
        ),
        (
            "0.30",
            "Build attestations verified offline, bound to the declared repository.",
        ),
        (
            "0.31",
            "Deep audit against the registry, services hardened by their manager, the site's licenses audited.",
        ),
        (
            "0.32",
            "FERRO explains itself: doctor looks around it and proposes fixes, why, --explain.",
        ),
        (
            "0.33",
            "Snapshots of the whole environment, rollback by package or by command, clean that counts first.",
        ),
        (
            "0.34",
            "verify proves the state of every package; quarantine keeps a changed one from running.",
        ),
        (
            "0.35",
            "Isolated profiles, each a whole environment; policies in a file, checked before every operation.",
        ),
        (
            "0.36",
            "Versions per directory: ferro use writes ferro.toml, the shell hook makes the commands follow, an upgrade keeps the versions in use.",
        ),
        (
            "0.37",
            "Binaries of FERRO signed by its CI and ferro self update; 92 packages, kept up to date every week by the CI (ferro formula bump).",
        ),
        (
            "0.38",
            "ferro watch, ferro env, ferro conflict, and portable bundles that install without a network (ferro bundle pack).",
        ),
        (
            "0.39",
            "The packages of Homebrew: installed without Homebrew or Ruby, from its signed catalog; ferro brew takes over from a Homebrew already there, and can put it back.",
        ),
        (
            "0.40",
            "Tried on real Macs, Intel and Apple silicon, beside a real Homebrew that checked the result; after a power cut (tried on Linux), the old state or the new, whole; 124 packages, Node.js, CMake and kubectl among them, taken from their vendors.",
        ),
        (
            "0.40.1",
            "A security correction for signed registries: a key trusted with some packages can no longer publish others. Update FERRO if you use a registry that delegates packages.",
        ),
        (
            "0.44",
            "Know what is installed: known vulnerabilities (ferro audit --vulnerabilities), the graph of dependencies (ferro graph), an SBOM (ferro sbom), and packages built twice and compared (ferro reproduce). The official catalog is refreshed by ferro update, and profiles share the room of their packages where the disk can.",
        ),
        (
            "0.45",
            "Registries: ferro formula check says whether one can be published, and tries its packages isolated; a dangerous version can be withdrawn, and those who have it are told what to run; ferro formula bump brings a whole directory up to date.",
        ),
        (
            "0.46",
            "Packages on their way out: what Homebrew deprecates, disables or no longer publishes is told by info, search, install, outdated, upgrade, update and doctor.",
        ),
        (
            "0.47",
            "The latest release of each project: ferro info gives it with its day, for the packages of a registry that has asked their projects. ferro formula bump --health asks them, and tells whoever looks after the registry which ones are archived, moved or gone.",
        ),
        (
            "0.48",
            "The day of what is installed: ferro list --released puts the packages in the order of the day their version was published, the oldest first. It says when, not whether a project is looked after: a finished tool has no reason to change. Homebrew publishes no such day: its packages are only counted.",
        ),
        (
            "0.49",
            "Ctrl+C stops an installation cleanly: the package being put in place is finished, the others are not begun, what was downloaded serves again, and FERRO says what is done and what is not. Downloads that run together each say where they are. ferro ui no longer keeps other commands from installing. For the applications of Homebrew, every command run as the administrator is shown first.",
        ),
        (
            "0.50",
            "ferro ui starts with what can be updated, and has the packages and applications of Homebrew beside those of FERRO. Before any change it shows the plan: what is installed, replaced or removed, every warning, and the same command for the terminal; what was shown is what is done. Downloads are followed as they come, Esc stops between two packages, and the end says what was done and what was not. What needs the administrator is not done there: the command to type is given. A shared bundle no longer decides which registry its packages come from: FERRO checks it. ferro uninstall homebrew/cask/docker removes the application, not the package of the same name.",
        ),
        (
            "0.51",
            "ferro policy keeps what it promises: every command that installs, switches, adds or starts something asks the rules, for the packages and services of Homebrew too, and a rule means the same for all. deny = [\"node\"] covers node@22 as well; allow_needed lets in what an allowed package needs. A policy that cannot be read refuses what it would have been asked, says at which line, and stops nothing else. ferro policy test looks at everything that is here, and says what it could not judge. ferro upgrade leaves aside what the policy refuses and upgrades the rest; and a version kept beside is only put in use if it is the one announced. Written policies become a little stricter: run ferro policy test once after the update.",
        ),
        (
            "0.52",
            "What Homebrew installed from another source than its own catalog is no longer taken for the package of the same name in that catalog: info, install, upgrade, audit and the others say where it comes from, and leave it as it is. ferro outdated and ferro ui tell when that source has a newer version, read as text in its public repository; Homebrew still installs it. FERRO looks this up at most once a day, and ferro config set homebrew.taps off turns it off. Every week, a second reader, written in Rythme, checks what FERRO reads of the 200 most installed ones.",
        ),
        (
            "0.53",
            "One policy for a whole machine: the rules an administrator puts in /etc/ferro/policy.toml hold for every account, profile and FERRO home. They are asked along with those of each environment, and neither loosens the other. A refusal says which of the two refuses, and whom to ask. If a new file cannot be read, the last one that could be holds. A folder placed by hand under the name official, homebrew or file no longer passes for one of FERRO's sources.",
        ),
        (
            "0.54",
            "The rules of a company, without a tool to place files: a signed registry carries the policy, each person follows it once with ferro policy follow, and it holds for all their profiles. ferro update takes the newer rules and says what changed; no other command looks for them. A network that is away, a registry that is gone, expired or signed by someone else: the rules that are there stay. ferro uninstall checks every name before it removes anything.",
        ),
        (
            "0.55",
            "What a graphical application will need: the session of ferro ui, plan before any change included, can now serve another program, which only exchanges data with FERRO. That program cannot ask for a command, an administrator or a file, and the policies hold there too. There is no window yet. In ferro ui, an application that only an administrator can remove is told of before the yes. SQLite and the other components are up to date.",
        ),
        (
            "0.56",
            "Taking over from Homebrew, further: FERRO keeps, with each package of Homebrew that is installed, what the signed catalog said of that version. Putting it back, finishing it, checking it or starting its service works even when Homebrew has moved on, dropped the package or does not answer. A package that only Ruby can finish is refused before it is installed, and lists say where each one comes from.",
        ),
        (
            "0.57",
            "A copy of your own: ferro mirror create puts on a disk or a server the packages, the applications, the catalogs and FERRO itself, for the systems you choose. A new machine installs from it without any network, or when Homebrew's servers no longer answer. Nothing in it is trusted because it is there: signatures, digests and rules are checked as they are from the network.",
        ),
        (
            "0.58",
            "The languages, straight from those who publish them: Python (the newest, and 3.12 to 3.15 side by side), OpenJDK, rustup and the .NET SDK, on Mac and Linux, without Homebrew. 132 packages in FERRO's own registry. A new build of the same Python, with newer libraries, comes as an ordinary upgrade.",
        ),
        (
            "0.59",
            "Coming back, for Homebrew's packages too: ferro rollback undoes the last command as a whole, with the packages it brought or took away, and a snapshot puts packages and applications back at the same version. The plan is shown first, and what cannot come back is said before anything changes. On Intel Macs, a package Homebrew no longer compiles is named when FERRO has its own.",
        ),
        (
            "0.60",
            "For Intel Macs, which Homebrew no longer compiles for: with --last-intel, FERRO installs the last version it made for them, of August 2026. Only when you ask for it, each time, and after a clear warning: these versions get no corrections any more. FERRO's own packages, which are current, are proposed first, and ferro audit --vulnerabilities says what is known against the others.",
        ),
        (
            "0.61",
            "OrbStack, Google Cloud, macFUSE, VirtualBox, Parallels, KiCad, GraalVM: 54 more applications of Homebrew install on Macs with an Apple processor. They finish by running a program of their vendor, or put files in a protected directory: FERRO shows every command, and asks before it runs any. A bundle now asks all its questions first, then installs without stopping; what you refuse is left out, and said.",
        ),
        (
            "0.62",
            "FERRO starts on a Mac that has nothing else: until 0.61.1, its program for macOS needed a library of Homebrew, and did not start without it. The 200 packages most asked of Homebrew were installed for real on a Mac with an Apple processor: all work but one, which Homebrew itself has disabled. An application that does not answer no longer holds up its removal, a name such as python@3.14 is understood by nearly every command, and on a new Mac, what works only in the folder of Homebrew is installed after one question, which prepares that folder.",
        ),
        (
            "0.63",
            "The scripts written for brew go on with FERRO: it answers brew deps, uses, leaves, list, desc and search with the options they give, and says why when it does not have one. The services of packages can run without starting again at each login, all be stopped at once, and those of packages that are gone be taken away. A package you asked for is still one you asked for after it was upgraded for another one.",
        ),
        (
            "0.64",
            "A Brewfile is changed, cleaned up and used from FERRO: ferro brew bundle add and remove write in it and leave the rest as it is, cleanup removes what it does not list and shows it first, and exec runs a command that finds what it lists. FERRO also follows the variables of Homebrew for these files, and what a Brewfile lists no longer goes with the package it had come with.",
        ),
        (
            "0.65",
            "An application that its vendor publishes in several languages is installed in the one you choose, with ferro brew install --language, and stays in it when it is upgraded, even when Homebrew had installed it. Its fonts, its plug-ins and the rest go where you say too. ferro brew link and unlink --dry-run show the links first, and info --sizes says the place that everything takes.",
        ),
        (
            "0.66",
            "What you, or the administrator of the machine, told Homebrew goes on counting. FERRO reads the same brew.env files, in the same order: the packages, applications and licences that are forbidden are refused, with who forbids them and in which file; the mirrors and the proxies of a company serve; and HOMEBREW_NO_SUDO refuses what needs the administrator. ferro brew bundle also knows what other sources installed, and ferro brew config shows all these settings.",
        ),
        (
            "0.67",
            "The words you added to brew go on working. The shortcuts made with brew alias stay in the same files, that Homebrew finds again if it comes back; ferro brew alias and unalias add and remove them. Your own brew-name programs answer to brew name as before.",
        ),
        (
            "0.68",
            "Only what is dangerous, if you like. ferro brew upgrade --vulnerable upgrades the packages with a known vulnerability and leaves the others alone; those of which nothing can be told are named. With --no-quit, an application is upgraded without closing it.",
        ),
        (
            "0.69",
            "Run a tool without thinking about installing it: ferro brew exec jq installs it if it is not here, then runs it. Your shell can name the package that has a command it does not find, in bash, zsh and fish. And pyenv, nodenv and rbenv find the versions that FERRO installed, as with Homebrew.",
        ),
        (
            "0.70",
            "Press Tab and FERRO completes package names too: those of the catalogs to install, those of your machine to uninstall, in bash, zsh and fish. And once Homebrew is put aside, Tab still completes the words of brew.",
        ),
        (
            "0.71",
            "Your other tools go on with FERRO: Ansible, Salt, topgrade and oh-my-zsh call brew, and FERRO now gives the answers they wait for. They no longer report a change when nothing changed, and topgrade updates applications again.",
        ),
        (
            "0.72",
            "Hold an application at its version: ferro pin visual-studio-code. Homebrew holds it too, and what you held with Homebrew, FERRO already does. And with FERRO as brew, Raycast can show what an installation would do.",
        ),
        (
            "0.73",
            "An application without the commands it adds to the terminal: ferro brew install --cask --no-binaries. The colors you chose for Homebrew are followed, and brew vulns --json answers as Homebrew does.",
        ),
        (
            "0.74",
            "Cork, Applite and WailBrew, the applications that show Homebrew in windows, go on with FERRO as brew: under this name, it says what it does in the words they follow.",
        ),
        (
            "0.75",
            "brew update tells which packages and applications are new, and brew vulns, like ferro audit --vulnerabilities, keeps only the severe ones or those that a version corrects. pyinfra, Chef and Puppet go on with FERRO as brew.",
        ),
        (
            "0.76",
            "ferro brew linkage tells whether every library that the installed programs load is there, as brew linkage does, and an installation says so when a program would not start. On Linux, some programs of Homebrew, such as Neovim, start again: FERRO wrote one of their paths wrong.",
        ),
        (
            "0.77",
            "ferro doctor names the programs of Homebrew that may not start, for want of a library, and says how to put them right. Upgrading a library names the packages that stay as they are and do not find it any more.",
        ),
        (
            "0.78",
            "Every option of brew's manual has its answer: it does what it does there, or FERRO says why it does not. brew install --debug, brew list -l, brew deps --tree --prune and others no longer stop a script.",
        ),
        (
            "0.79",
            "brew doctor also names what an installed package needs and is missing, the links that lead nowhere and the packages that are not linked. A check can be asked for by its name, and brew cleanup removes the broken links.",
        ),
        (
            "0.80",
            "brew home, brew source and brew docs open the right page in your browser. brew command says whether a command is there, as scripts ask, and brew migrate gives a renamed package its new name.",
        ),
        (
            "0.81",
            "A name Homebrew does not have is answered with what you probably meant: the right spelling, the versions there are, or the package that has this command. Two versions of one tool installed together no longer get in each other's way.",
        ),
        (
            "0.82",
            "When some of the packages you ask for cannot be installed, FERRO names them all at once, with the reason of each, and gives you the command for the rest. The lines of a Brewfile that are left to you come with what to do.",
        ),
        (
            "0.83",
            "A slip in the name of a package is understood by every command: to remove, upgrade or start something, FERRO looks for what you meant among what is installed. A search that finds nothing suggests the closest name.",
        ),
        (
            "0.84",
            "Coming from Homebrew, you can type its commands from habit: ferro answers with the exact line that does the same, options included. ferro rm, remove and ls work as they do there.",
        ),
        (
            "0.85",
            "When Homebrew's server says nothing, FERRO no longer waits for minutes: after 5 seconds it goes on with the catalog it already has, says so, and the next commands do not wait at all.",
        ),
        (
            "0.86",
            "On a network that no longer answers (a train, a hotel, a firewall), an installation, self update or audit --vulnerabilities gives up in about a minute instead of several, and says in a few words which server does not answer.",
        ),
        (
            "0.87",
            "A download that is cut again and again goes on from where it stopped until it is whole, as long as it moves forward. And when a company's proxy, or the login page of a hotel, stands in the way, FERRO says so in plain words, at once, with what to do.",
        ),
        (
            "0.88",
            "Applications and scripts that read what Homebrew says of a package now get every field from FERRO, with the same words: compared one by one with the real Homebrew. FERRO also answers what a package is compiled and tested with.",
        ),
        (
            "0.89",
            "A pinned package is no longer uninstalled by mistake, a script knows when the last step of an installation failed, and the brew command cleans up after an uninstallation as Homebrew does. Checked by having FERRO and the real Homebrew take turns on the same 127 packages.",
        ),
        (
            "0.90",
            "FERRO and Homebrew can work at the same moment without leaving anything wrong. When Homebrew puts its own copy inside a package that FERRO has just installed, ferro doctor says it and ferro brew cleanup removes it, with what an interrupted Homebrew had left. And Homebrew no longer relies on what it remembered of a package that FERRO has changed.",
        ),
        (
            "0.91",
            "FERRO takes over from a Homebrew that was stopped in the middle of its work. A package that it left halfway is recognized and installed again, where it was believed to be there and might not start; a version unlinked for an upgrade that never ended comes back in its place. Checked by killing the real Homebrew at different moments of an installation and of an upgrade.",
        ),
        (
            "0.92",
            "Applications and fonts too are taken over from a Homebrew that was stopped: one without its receipt, or with the receipt of the version before, is installed again, or removed, where it was said to be there already and could not be removed. What an interrupted upgrade put aside is cleared. Checked with a real Homebrew stopped at different moments.",
        ),
        (
            "0.93",
            "Called under the name brew, FERRO answers scripts more like Homebrew does: the versions from the oldest to the newest, the dependencies of what is installed in order, the file of a service that was not started yet, the sizes and the counts of files, and descriptions searched whatever separates the words. 94 questions were put to both on the same machine; what still differs is mostly the presentation, and is known.",
        ),
        (
            "0.94",
            "What Homebrew downloaded is cleaned too: once FERRO works in its place, nobody else did it. ferro brew cleanup follows the rules of Homebrew, with -s and --prune, and says what it frees; putting Homebrew aside says how much its old downloads take. Under the name brew, uninstall removes the packages that are there even when another name of the list is not. 122 commands that install, remove, link or clean were given to both on two copies of the same installation, and the files left were compared after each.",
        ),
        (
            "0.95",
            "An application that updates itself is upgraded with the others when it did not do it: Homebrew does so by default now, and FERRO follows the same rule. It reads the version of the application on your Mac, compares it with the one Homebrew publishes, and leaves it alone when nothing is sure; HOMEBREW_NO_UPGRADE_AUTO_UPDATES_CASKS leaves them all to it. The rule was compared with the code of Homebrew on 48,000 versions. HOMEBREW_NO_INSTALL_UPGRADE is followed too, ferro brew install upgrades an application that is late as it does a package, and under the name brew, upgrade brings up to date the packages that are there even when another name of the list is not.",
        ),
        (
            "0.96",
            "ferro brew info says when an application updated itself since it was installed, and to which version. The rule of 0.95 is now tried on a real Mac at each change of these trials: an application is made older, found late, upgraded, then made newer and left alone.",
        ),
        (
            "0.97",
            "Three more options of Homebrew. ferro brew install --skip-link leaves the commands of a package out of the prefix, also when it conflicts with one that is there. ferro brew deps --graph writes what needs what for Graphviz: Homebrew sends the graph to a web site that draws it, and FERRO sends it nowhere. ferro audit --vulnerabilities --brewfile looks at the packages a Brewfile lists. All the options Homebrew documents for its commands, 1,377 in all, were gone through: FERRO takes those that make sense for packages already compiled, and says why for each of the others.",
        ),
        (
            "0.98",
            "FERRO tells when another program comes before a command you just installed. The shell runs the first one it finds: /usr/bin/git can stay ahead of the git of Homebrew, or the node of node ahead of that of node@24. The installation and ferro info say which one runs and how to have the other, as Homebrew does. HOMEBREW_NO_PATH_SHADOW_CHECK turns it off.",
        ),
        (
            "0.99",
            "ferro doctor looks at whether your shell finds the packages of Homebrew. It says so when their directory is not on your PATH, when the system comes before it and runs its own commands instead, with their names, or when brew leads to another program than the one you expect. This is what the doctor of Homebrew looks at, and its names for these checks are understood.",
        ),
        (
            "0.101",
            "FERRO has a window. ferro desktop installs FERRO Desktop, which the CI of FERRO built and signed, puts it among your applications and opens it: what is installed, what can be updated, what can be found, the services. Nothing is changed before you have seen the plan and agreed to it. It is in English, French and Spanish, in the dark and in the light, and it talks to the ferro you already have. For Macs with Apple silicon and for Linux.",
        ),
        (
            "0.102",
            "FERRO tells you when the project of something you installed is over. When its authors have archived it, or when it cannot be found any more, ferro outdated, info, search, install, doctor and the window say so, with the day and what replaces it when that is known. It is said only once it is sure: seen on three days, over two weeks. Nothing is removed because of it: what you have goes on working.",
        ),
        (
            "0.103",
            "FERRO installs from the other sources of Homebrew too, those of companies and projects: ferro install hashicorp/tap/vault, by its full name, or by its short one after ferro brew tap. A program in Ruby describes each package there: FERRO reads it without running it, and refuses, with the line, what it cannot follow. The SHA-256 is checked, ferro upgrade and ferro rollback work as for the others, and Homebrew finds everything as if it had installed it. Of the 200 most installed, FERRO can follow 176 on a Mac with Apple Silicon.",
        ),
        (
            "0.104",
            "FERRO compiles for you what no project publishes ready to use for your machine: its CI makes it twice from the original source, keeps it only when both results are the same, signs it, and tries it on each kind of machine before offering it. No compiler is needed on yours any more, and anyone can compile it again and compare. Those who keep a registry can do the same: ferro reproduce --pack makes the archive, ferro formula binaries writes it in the formula.",
        ),
        (
            "0.105",
            "The sources of Homebrew rename their packages, or leave them to Homebrew: FERRO now follows what they say. The former name of a package installs the new one; for what went elsewhere, FERRO gives the command to go on with it, instead of saying that it is not found. ferro brew install --skip-post-install leaves the end of an installation for later, in an image for instance, ferro brew --taps says where the sources are, and two more settings of Homebrew count: how many downloads at the same time, and how many more tries. The installation page of the site shows the window of FERRO as it is.",
        ),
        (
            "0.106",
            "More packages of other sources are followed to the end. What a source asks of the machine with a condition of its own, a version of macOS or macFUSE for instance, is looked at before anything is downloaded, and FERRO tells what is missing in the words of its authors: sshfs, ntfs-3g and thirty others of gromgit/fuse can now be installed. A package whose sources are in Git is installed when its authors publish it compiled. Of what people install most from other sources, FERRO follows 94 % of the formulas and 99 % of the applications on a Mac with Apple Silicon.",
        ),
        (
            "0.107",
            "FERRO proves who made each package of Homebrew. While a package is downloaded, FERRO asks for the attestation signed by the CI that compiled it, and verifies it on your machine, with no account and no other program. A false one stops everything before anything changes, and so does a missing one where Homebrew publishes one for each package. ferro info says who made a package, ferro brew verify asks it before you install it, and a mirror carries these proofs to machines without a network. A policy that requires attestations now lets the packages of Homebrew in, when they have one.",
        ),
        (
            "0.108",
            "FERRO is stricter with what comes from other sources than Homebrew's own. What their recipes do once a package is installed can change only the package itself and its settings: one that would write elsewhere, in your files or in another package, is refused before anything is downloaded, even through a link hidden in its archive. The commands that such a recipe runs are shown before you say yes. A recipe written to never end, or to fill the memory, is refused too. Some recipes are read more exactly: the version of macOS that they ask for, the files that they ask to leave alone, the links that they make.",
        ),
        (
            "0.109",
            "FERRO is sturdier when things go wrong. A rollback after an upgrade says how to go back when the older version is still there, and does not undo something else in its place. When another command changes your packages while FERRO asks you a question, it stops instead of doing what is no longer true. The new version of an application keeps what it writes where the older one left its files. Running the installation command again never puts an older FERRO in place of a newer one, and the version before stays at hand. A file that changes on its server while it is downloaded is downloaded again from the start, and an archive made to fill the memory, or whose links lead out of it one through another, is refused.",
        ),
        (
            "0.110",
            "FERRO takes over from Homebrew without losing anything. When it moves your packages to the usual place, the applications follow, a move that was interrupted is finished by running the same command again, and FERRO names what stays behind before it starts: services that stop, databases, settings that you changed. It also cleans up with more care: on an old Linux it no longer removes the libraries that your other packages need. A package built on your machine comes back built the same way after a rollback or from a snapshot. And the files of a project you just downloaded can no longer write what they like in your terminal.",
        ),
        (
            "0.111",
            "FERRO now installs everything a Brewfile lists, as Homebrew does. Extensions of VS Code, tools of npm, Cargo, Go and uv, plugins of kubectl, applications of the App Store and of Flatpak: each is installed by its own program, whose command is shown, and that program comes with the rest when it is missing. The same command writes down what you have, ready for another machine. When FERRO moves your packages to the usual place, it goes on after an interruption without changing what you had asked for or held at a version, and it refuses to leave behind a place that you chose yourself. The check for known vulnerabilities reads some corrections better.",
        ),
        (
            "0.112",
            "Applications of Homebrew are followed more closely. One that fails no longer keeps the others from being upgraded or removed: FERRO goes on, then says which one failed and why. An application that Homebrew renamed takes its new name at its next upgrade, and the former name still leads to it. Removing one with everything it left behind now does all that its vendor says, services and files of the system included, and shows it first. An upgrade no longer removes at its end what the installer of the new version has just put in place. If a removal is interrupted, the next command says what is left to do.",
        ),
        (
            "0.113",
            "Going back, and upgrades of applications, are more careful. When FERRO undoes a command, a package never comes back without what it needs, and if something fails on the way, it says all that had already come back. An upgrade that also gave an application its new name can be undone like any other. An upgrade never puts in the trash, nor asks you to delete, a file that the new version has just written. An application that another one needs is no longer removed without a word, wherever that other one is from. After an interruption, or a disk that was full, FERRO knows all that is left to do.",
        ),
        (
            "0.114",
            "What you have is safer. Cleaning no longer removes a version compiled here from the newest sources, nor one that something else still needs. Restoring a snapshot no longer removes an application that has another name since. ferro brew link --force and --overwrite are two options, as in Homebrew: the first links what is not linked by default, the second replaces what is in the way. A file or an application that gives its place is never lost: it is moved aside, and FERRO says where. An application held at its version can be removed with --force.",
        ),
        (
            "0.115",
            "ferro brew bundle does all that a Brewfile says. A package that is not linked is linked, and ferro brew bundle check says when one is not. pin: true holds the version that is there instead of upgrading it first. link: false installs a package beside those it conflicts with. What cannot be done no longer stops the rest of the file. The cleanup keeps what something else says it still needs. Applications follow their line too: pin, require_sha, no_binaries; one that is there already is taken over, and one that fails does not stop the others. A link you made into an application is never replaced without being asked, and the service of a package that is gone can be stopped.",
        ),
        (
            "0.116",
            "FERRO follows the recipe of every application of Homebrew that macOS 26 can have on Apple silicon, but for three that their authors keep behind a form, and knows how to remove them all. A service whose package chooses its own name can be stopped, and goes on under its new name after an upgrade. What comes from other sources is read as Homebrew reads it in more cases: the parts of a version, lists that grow, hidden files, patterns that find nothing. ferro brew services knows the other names of its commands, as unload or reload, and stop --all leaves the services started by root.",
        ),
        (
            "0.117",
            "A package that Homebrew renamed without a new version no longer holds the other upgrades back, and it is still found by all the names it had. Before it uninstalls a package, FERRO asks the catalog what the others need when their receipt is too old to say it. autoremove keeps what a package compiled here was compiled with. ferro brew services info says that a service at rest is loaded when it is.",
        ),
        (
            "0.118",
            "A download that is cut while the file changes on its server is taken again from the start: two versions of a file are never joined. The installation script gives an Apple silicon Mac its own FERRO also from a terminal that Rosetta translates, works where the temporary directory runs no program, and what root installs belongs to root. ferro quarantine ends a quarantine that was stopped halfway, and ferro doctor says when a package can still be run. ferro rollback says what is missing instead of putting back a package without what it needs.",
        ),
        (
            "0.119",
            "Security: on Linux, the source of a package built with Cargo could get a program of its own run while its dependencies were downloaded, with the network; nothing of it runs before that is over now. ferro exec puts the versions asked for before the commands of the system, and leaves the standard output to the command. A misspelt FERRO_PROFILE is refused, the profile in use cannot be deleted from another one, and ferro doctor --fix removes nothing while another ferro installs. ferro use respects a ferro.toml that is a link. FERRO is ready for the packages that Homebrew is about to build under a longer path.",
        ),
        (
            "0.120",
            "Security: a registry whose keys changed cannot be brought back to a key that was taken away by hiding its last rotation, and a formula cannot disguise the commands that are shown before a build. An address that climbs out of the declared repository is told as coming from elsewhere. ferro upgrade no longer depends on the names of the packages: a library and what needs it are upgraded together, and when nothing can work it is said at once. Archives with a large file are no longer refused by mistake, and a small one cannot fill the disk with directories. A signature that is interrupted leaves the registry as it was. ferro verify and ferro watch no longer wait forever for a pipe left in a package.",
        ),
        (
            "0.121",
            "What is published is checked once more on its way: nothing that the CI of FERRO did not sign, nor anything older than what is online, reaches the site. ferro install and ferro upgrade find versions that work in cases where they said there were none: when a package that is installed holds another one, and is itself to be replaced. A registry may start the numbers of its key rotations again. A package installed long ago can still be switched and rolled back when its formula would be refused today. In ferro ui, the end of a word being typed no longer agrees to a question that came meanwhile. A package of Homebrew built in a longer path never keeps it without a word. FERRO_PROFILE can name the profile that ferro profile create is about to make. A profile that is chosen is written at once, and an offline bundle of more than 4 GB can be opened.",
        ),
    ],
    faq: Head {
        label: "FAQ",
        title: "Questions people ask.",
        lead: "Short answers, true to FERRO 0.121.",
    },
    faq_list: [
        (
            "Is FERRO free software?",
            "No. FERRO is proprietary: all rights reserved. No right to use, copy, modify or distribute it is granted without the written permission of its author.",
        ),
        (
            "Does FERRO replace Homebrew?",
            "It can. FERRO installs the compiled packages of Homebrew, its applications and its fonts without Homebrew, and takes over those already on your machine where they are. ferro brew retire puts Homebrew aside, ferro brew restore puts it back. Those of other sources (taps) are installed by their full name: FERRO reads their file without running it, and refuses, with the reason, what it cannot follow. On Intel Macs, for which Homebrew no longer compiles new versions, FERRO installs its own current packages and, only if you ask with --last-intel, the last ones Homebrew made, which get no corrections any more. FERRO is an independent project, not affiliated with Homebrew.",
        ),
        (
            "Which systems does it run on?",
            "macOS and Linux, on Intel (x86_64) and ARM (Apple Silicon, ARM64). Windows is not planned.",
        ),
        (
            "Does it need root?",
            "Never. Everything lives in ~/.ferro, with your rights; services run for your user.",
        ),
        (
            "How do I know I got the right file?",
            "Every artifact has a SHA-256 in its formula, downloads are HTTPS only, and a registry can be signed with Ed25519: a changed file, an old copy or an expired signature is refused.",
        ),
        (
            "What if an installation fails halfway?",
            "Every installation is a transaction: on failure, what was done is undone and the previous version is put back. Any operation can be undone later with ferro rollback.",
        ),
        (
            "Can I add my own packages?",
            "Yes: ferro formula new writes a formula to fill in, ferro formula check --run checks it and tries it, and a directory, a Git repository or an archive of formulas becomes a registry with ferro tap add; ferro tap sign signs it.",
        ),
        (
            "Are builds from source safe?",
            "Their commands are shown and must be accepted; they run isolated, without network and without writing outside their directory, and they read only the programs of the system and their toolchains: nothing from your home directory. Where builds cannot be isolated, nothing is built unless you allow it.",
        ),
    ],
    cta_title: "Forge your environment.",
    cta_text: "A modern package manager, entirely in Rust, with a philosophy built on performance, security, simplicity and reproducibility.",
    top: "Back to top",

    footer_about: "FERRO is a package manager for macOS and Linux, written entirely in Rust. Fast, reliable, secure, native.",
    footer_cols: [
        "Product",
        "Engine",
        "Resources",
        "Commands",
        "Built with",
        "Legal",
        "App",
        "By the same author",
    ],
    footer_project: ["Install FERRO", "Usage guide", "Interactive demo", "Status"],
    footer_script: "Installation script",
    footer_built: "This site is written in Rust only, with the Paquets framework and its family of crates. Its interactive demo is drawn with egui.",
    footer_legal: "Legal notice and privacy",
    footer_sitemap: "Sitemap",
    footer_privacy: "No cookies, no tracking",
    footer_app: [
        "Add this site to your home screen: it opens in its own window, like an app.",
        "Works offline once visited.",
    ],
    footer_install: "Install the app",
    footer_install_how: [
        (
            "iPhone and iPad",
            "In Safari, tap Share, then “Add to Home Screen”.",
        ),
        ("Android", "In Chrome, open the ⋮ menu, then “Install app”."),
        (
            "Computer",
            "In Chrome or Edge, click the install icon in the address bar.",
        ),
    ],
    footer_languages: "Languages",
    footer_rights: "All rights reserved.",
    footer_disclaimer: "FERRO is an independent project, not affiliated with Homebrew. The names and trademarks quoted belong to their owners.",
    footer_made: "Forged in Rust",
    footer_signature: "Designed and developed by",

    legal_title: "Legal notice and privacy",
    legal_lead: "Who publishes this site, where it is hosted and what happens to your data: nothing is collected.",
    legal: [
        Legal {
            title: "Publisher",
            text: "This site is published by Maxime Nathan Lestage, the author of the FERRO project.",
        },
        Legal {
            title: "Hosting",
            text: "The site and the binaries of FERRO are served, as static files, by GitHub Pages (GitHub, Inc., 88 Colin P. Kelly Jr. Street, San Francisco, CA 94107, United States); a copy of the installation script and of the binaries is served by Cloudflare R2 (Cloudflare, Inc., San Francisco, United States).",
        },
        Legal {
            title: "Personal data",
            text: "This site uses no cookies, no trackers and no audience measurement, and it has no form and no account. It loads nothing from third-party servers. As for any website, the hosts may process technical data such as IP addresses in their logs to deliver the pages. When the site runs on a server of its own rather than as static files, each download of FERRO is counted: which archive, whether by the installation script or by ferro self update, and when; no address and no identifier is kept.",
        },
        Legal {
            title: "Offline storage",
            text: "To work offline and be installable, the site keeps a copy of its pages on your device (a service worker and its cache). It also remembers, until you close the tab, that the opening animation has played. Nothing leaves your device. You can remove that copy at any time by clearing the site data in your browser.",
        },
        Legal {
            title: "Intellectual property",
            text: "The texts, the visual identity and the code of this site belong to their author. FERRO is an independent project, not affiliated with Homebrew; the names and trademarks mentioned belong to their owners.",
        },
        Legal {
            title: "Licence",
            text: "All rights reserved. The code of FERRO and of this site may not be copied, modified or reused without the written permission of its author. The third-party components keep their own licences.",
        },
        Legal {
            title: "State of the project",
            text: "FERRO is in development. This site describes FERRO as it is today; its features may change in later versions.",
        },
    ],
    back_home: "Back to the home page",

    nf_title: "This page has not been forged yet.",
    nf_text: "The address you followed does not exist, or no longer exists.",
    offline_title: "You are offline.",
    offline_text: "This page is not saved on your device yet. Check your connection, then try again. The pages you have already opened can still be read.",
    offline_retry: "Try again",
    pick_language: "Choose your language",
};

pub const FR: Texts = Texts {
    meta_title: "FERRO — Le gestionnaire de paquets natif en Rust",
    meta_description: "FERRO est un gestionnaire de paquets moderne pour macOS et Linux, entièrement écrit en Rust : installations rapides, résolution intelligente des dépendances, environnements reproductibles et sécurité dès la conception.",
    skip: "Aller au contenu",
    brand_aria: "FERRO, accueil",
    nav_aria: "Navigation principale",
    menu: "Menu",
    lang_aria: "Langue",
    nav: [
        "Fonctionnalités",
        "Commandes",
        "Sécurité",
        "Catalogue",
        "Architecture",
    ],
    nav_demo: "Démo",
    status: concat!(
        "Version 0.121 · ",
        env!("CATALOG_COUNT"),
        " paquets, et ceux de Homebrew"
    ),
    loader: "La forge chauffe",

    hero_eyebrow: "Le gestionnaire de paquets natif en Rust",
    tagline: "Forgez votre environnement.",
    motto: ["Rapide.", "Fiable.", "Sécurisé.", "Natif."],
    hero_lead: "Installez, mettez à jour et gérez vos outils, applications, bibliothèques et services directement depuis le terminal. Un moteur natif, 100 % Rust, pour macOS et Linux.",
    cta_explore: "Découvrir FERRO",
    scroll: "Défiler",
    term_title: "terminal — ferro",
    term_replay: "Rejouer",
    preview: "Aperçu de l'interface, à titre d'illustration",

    vision: Head {
        label: "Vision",
        title: "Un gestionnaire de paquets pensé pour les développeurs.",
        lead: "FERRO est un gestionnaire de paquets moderne, entièrement développé en Rust, qui simplifie l'installation, la gestion, la mise à jour et la suppression de logiciels sur macOS et Linux.",
    },
    vision_more: "Inspiré par les fonctionnalités et la simplicité de Homebrew, FERRO va plus loin là où ça compte : chaque opération est une transaction qu'on peut annuler, les registres sont signés, les compilations depuis les sources sont isolées, et un environnement entier peut être décrit dans un fichier puis reproduit ailleurs. Chaque développeur obtient ses outils en quelques secondes, sans gérer à la main téléchargements, chemins, versions, dépendances ou compilations.",
    pillars: [
        (
            "Rapide",
            "Les binaires précompilés d'abord, les artefacts vérifiés gardés en cache, les téléchargements interrompus repris : vos outils sont prêts en quelques secondes.",
        ),
        (
            "Fiable",
            "Un résolveur qui choisit des versions cohérentes, des transactions qui s'annulent en cas d'échec, un historique et un retour en arrière pour chaque opération.",
        ),
        (
            "Sûr",
            "SHA-256 pour chaque artefact, signatures Ed25519 pour les registres, compilations isolées et audit de ce qui est installé.",
        ),
        (
            "Natif",
            "Un seul moteur écrit en Rust. Ni Python, ni Ruby, ni Node.js pour le faire tourner.",
        ),
    ],
    stats: [
        "commandes",
        "crates Rust",
        "paquets officiels",
        "Rust",
        "environnement Python, Ruby ou Node.js",
    ],
    features: Head {
        label: "Fonctionnalités",
        title: "Tout ce qu'un gestionnaire de paquets doit faire.",
        lead: "Outils, applications, bibliothèques et services : une seule ligne de commande pour tout.",
    },
    feature_list: [
        (
            "Installer et désinstaller",
            "Ajoutez ou retirez un logiciel d'une commande. Téléchargements, chemins et liens sont gérés pour vous.",
        ),
        (
            "Dépendances automatiques",
            "Les dépendances sont résolues et installées d'abord ; celles dont plus rien n'a besoin peuvent être retirées.",
        ),
        (
            "Mises à jour globales ou ciblées",
            "Mettez tout à niveau d'un coup ou un paquet à la fois, après avoir vu ce qui n'est plus à jour.",
        ),
        (
            "Recherche dans le catalogue",
            "Cherchez par nom, description ou catégorie, et lisez la fiche d'un paquet avant de l'installer.",
        ),
        (
            "Gestion des versions",
            "Épinglez une version, libérez-la plus tard, et exigez des versions dans les formules (openssl >= 3).",
        ),
        (
            "Binaires ou sources",
            "Des binaires précompilés vérifiés quand ils existent, sinon une compilation isolée depuis les sources, montrée avant d'être lancée.",
        ),
        (
            "Gestion des services",
            "Démarrez, arrêtez et redémarrez des services en arrière-plan, via systemd ou launchd, pour votre utilisateur.",
        ),
        (
            "Cache",
            "Les artefacts vérifiés sont gardés et revérifiés avant d'être réutilisés ; les téléchargements interrompus reprennent.",
        ),
        (
            "Détection des conflits",
            "Les conflits de versions sont trouvés et expliqués avant que rien ne soit écrit sur le disque.",
        ),
        (
            "Nettoyage",
            "Restes, dépendances inutiles et fichiers en cache sont retirés à la demande.",
        ),
        (
            "Registres",
            "Registres officiel, communautaires, privés ou locaux, signés en Ed25519, chacun avec sa politique de confiance.",
        ),
        (
            "Audit",
            "Chaque fichier installé est comparé à son SHA-256 enregistré, et chaque paquet dit d'où il vient.",
        ),
    ],
    commands: Head {
        label: "Commandes",
        title: "Dix-huit commandes essentielles, un seul vocabulaire.",
        lead: "Une ligne de commande simple, lisible et moderne. Choisissez une commande pour la voir à l'œuvre.",
    },
    command_list: [
        "Installer un logiciel",
        "Supprimer un logiciel",
        "Mettre à jour les registres",
        "Mettre à niveau les logiciels installés",
        "Rechercher un logiciel",
        "Afficher les informations d'un paquet",
        "Lister les paquets installés",
        "Identifier les versions obsolètes",
        "Diagnostiquer les problèmes",
        "Nettoyer les anciens fichiers",
        "Supprimer les dépendances inutilisées",
        "Épingler une version",
        "Libérer une version",
        "Gérer les services",
        "Ajouter ou gérer des registres",
        "Configurer FERRO",
        "Afficher l'historique des opérations",
        "Revenir à un état précédent si possible",
    ],
    commands_aria: "Commandes de FERRO",
    catalog: Head {
        label: "Catalogue",
        title: concat!(
            env!("CATALOG_COUNT"),
            " paquets, vérifiés sur quatre plateformes."
        ),
        lead: "Le catalogue officiel, intégré à ferro et rafraîchi par ferro update : chaque artefact vérifié par son SHA-256, chaque paquet installé et exécuté par la CI sur macOS et Linux, Intel et ARM.",
    },
    catalog_search: "Chercher un paquet…",
    catalog_descriptions: &[
        (
            "actionlint",
            "Un vérificateur statique des fichiers de workflows (Actions)",
        ),
        (
            "age",
            "Un outil de chiffrement de fichiers simple, moderne et sûr",
        ),
        (
            "asdf",
            "Gérer les versions de nombreux outils et langages avec des extensions",
        ),
        (
            "ast-grep",
            "Chercher, vérifier et réécrire du code selon sa structure",
        ),
        (
            "atuin",
            "Un historique du shell magique, synchronisé et consultable",
        ),
        ("azcopy", "Copier des données vers et depuis Azure Storage"),
        (
            "bat",
            "Un clone de cat avec coloration syntaxique et intégration Git",
        ),
        (
            "biome",
            "Un formateur et analyseur de code rapide pour JavaScript, TypeScript, JSON et CSS",
        ),
        (
            "bottom",
            "Un moniteur graphique des processus et du système, dans le terminal",
        ),
        (
            "buf",
            "Une boîte à outils pour analyser, formater et générer du code à partir de Protocol Buffers",
        ),
        (
            "bun",
            "Un environnement d'exécution JavaScript rapide, avec bundler, lanceur de tests et gestionnaire de paquets",
        ),
        ("caddy", "Un serveur web rapide avec HTTPS automatique"),
        (
            "ccache",
            "Un cache de compilation, pour recompiler plus vite le C et le C++",
        ),
        (
            "chezmoi",
            "Gère vos fichiers de configuration (dotfiles) sur plusieurs machines, en toute sécurité",
        ),
        ("cloudflared", "Le client de Cloudflare Tunnel"),
        (
            "cmake",
            "Un générateur de systèmes de compilation multiplateforme, avec CTest et CPack",
        ),
        (
            "colima",
            "Des moteurs de conteneurs sur macOS et Linux, presque sans réglage",
        ),
        (
            "cosign",
            "Signe et vérifie des conteneurs et d'autres artefacts",
        ),
        (
            "croc",
            "Envoie des fichiers d'un ordinateur à un autre, facilement et en toute sécurité",
        ),
        (
            "delta",
            "Un afficheur avec coloration syntaxique pour git, diff et grep",
        ),
        (
            "deno",
            "Un environnement d'exécution moderne pour JavaScript et TypeScript",
        ),
        (
            "difftastic",
            "Un outil de diff structurel qui comprend la syntaxe",
        ),
        (
            "direnv",
            "Charge et décharge des variables d'environnement selon le dossier courant",
        ),
        ("dive", "Explore les couches d'une image Docker"),
        (
            "docker",
            "Le client Docker : construire et lancer des conteneurs avec un moteur Docker",
        ),
        (
            "docker-buildx",
            "Construire des images de conteneurs avec BuildKit, pour plusieurs plateformes",
        ),
        (
            "docker-compose",
            "Définir et lancer des applications faites de plusieurs conteneurs",
        ),
        ("doctl", "L'outil en ligne de commande de DigitalOcean"),
        ("dotnet", "Le SDK .NET pour C# et F#, à support long"),
        (
            "dprint",
            "Une plateforme de formatage de code configurable et extensible par greffons",
        ),
        (
            "dua-cli",
            "Visualise l'occupation du disque et supprime les données inutiles, rapidement",
        ),
        (
            "duf",
            "L'occupation et l'espace libre des disques, avec un affichage plus lisible",
        ),
        (
            "dust",
            "Une version plus intuitive de du, pour voir ce qui prend de la place",
        ),
        ("eza", "Un remplaçant moderne de ls"),
        ("fd", "Une alternative simple, rapide et agréable à find"),
        ("flyctl", "L'outil en ligne de commande de Fly.io"),
        (
            "fnm",
            "Un gestionnaire de versions de Node.js, simple et rapide",
        ),
        (
            "fzf",
            "Un sélecteur à recherche approximative en ligne de commande",
        ),
        (
            "gh",
            "Le site des dépôts de code depuis la ligne de commande : demandes de fusion, tickets, versions publiées",
        ),
        (
            "git-cliff",
            "Un générateur de journal des modifications pour Git, très personnalisable",
        ),
        (
            "git-lfs",
            "Une extension de Git pour versionner les gros fichiers",
        ),
        (
            "gitleaks",
            "Trouve les secrets dans les dépôts Git et les fichiers",
        ),
        (
            "gitui",
            "Une interface ultrarapide pour Git, dans le terminal",
        ),
        (
            "glab",
            "GitLab en ligne de commande : demandes de fusion, tickets et pipelines",
        ),
        (
            "glow",
            "Affiche du Markdown en ligne de commande, avec style",
        ),
        ("go", "Le langage Go : compilateur et outils"),
        (
            "golangci-lint",
            "Un lanceur rapide d'analyseurs de code pour Go",
        ),
        (
            "goreleaser",
            "Compile, empaquette et publie des versions, simplement",
        ),
        (
            "grype",
            "Un détecteur de vulnérabilités pour les images de conteneurs et les systèmes de fichiers",
        ),
        ("gum", "Un outil pour des scripts shell élégants"),
        ("helm", "Le gestionnaire de paquets de Kubernetes"),
        (
            "herdr",
            "Un multiplexeur de terminal pour les agents de code",
        ),
        ("hexyl", "Un visualiseur hexadécimal en ligne de commande"),
        (
            "hyperfine",
            "Un outil de mesure de performances en ligne de commande",
        ),
        (
            "jaq",
            "Un clone de jq axé sur la justesse, la rapidité et la simplicité",
        ),
        (
            "jj",
            "Un gestionnaire de versions compatible avec Git, simple et puissant",
        ),
        ("jq", "Un outil de traitement JSON en ligne de commande"),
        (
            "just",
            "Une façon pratique d'enregistrer et de lancer les commandes d'un projet",
        ),
        (
            "k6",
            "Un outil de tests de charge, programmable en JavaScript",
        ),
        (
            "k9s",
            "Une interface en terminal pour gérer des clusters Kubernetes",
        ),
        (
            "kubeconform",
            "Un validateur rapide de manifestes Kubernetes",
        ),
        (
            "kubectl",
            "L'outil en ligne de commande de Kubernetes, pour parler à n'importe quel cluster",
        ),
        (
            "kustomize",
            "Adapter des manifestes Kubernetes sans modèles de texte",
        ),
        (
            "lazydocker",
            "Une interface simple pour Docker et Docker Compose, dans le terminal",
        ),
        ("lazygit", "Une interface simple pour git, dans le terminal"),
        ("lf", "Un gestionnaire de fichiers dans le terminal"),
        (
            "lima",
            "Des machines virtuelles Linux, avec partage de fichiers et redirection de ports automatiques",
        ),
        (
            "lsd",
            "La commande ls nouvelle génération, avec couleurs et icônes",
        ),
        ("mdbook", "Crée des livres à partir de fichiers Markdown"),
        (
            "micro",
            "Un éditeur de texte moderne et intuitif, dans le terminal",
        ),
        (
            "miller",
            "Comme awk, sed, cut, join et sort, pour CSV, TSV et JSON",
        ),
        (
            "mise",
            "Outils de développement, variables d'environnement et tâches, en un seul outil",
        ),
        (
            "mkcert",
            "Créer des certificats de développement reconnus par la machine, sans configuration",
        ),
        (
            "moor",
            "Un afficheur agréable à utiliser, pensé pour les humains",
        ),
        (
            "neovim",
            "Un éditeur de texte dérivé de Vim, axé sur l'extensibilité et la facilité d'utilisation",
        ),
        (
            "ninja",
            "Un petit système de compilation pensé pour la vitesse",
        ),
        (
            "node",
            "L'environnement d'exécution JavaScript Node.js, avec npm et npx",
        ),
        (
            "nushell",
            "Un nouveau type de shell, construit autour de données structurées",
        ),
        (
            "oha",
            "Un générateur de charge HTTP avec une interface dans le terminal",
        ),
        (
            "openjdk",
            "Le kit de développement Java (Eclipse Temurin), à support long",
        ),
        (
            "opentofu",
            "Décrit et provisionne une infrastructure cloud sous forme de code",
        ),
        (
            "oras",
            "Déposer et récupérer tout type d'artefact dans les registres de conteneurs",
        ),
        (
            "ouch",
            "Compression et décompression sans douleur, dans le terminal",
        ),
        (
            "ov",
            "Un afficheur pour le terminal, riche en fonctionnalités",
        ),
        ("pandoc", "Un convertisseur de documents universel"),
        (
            "pastel",
            "Génère, analyse, convertit et manipule des couleurs",
        ),
        (
            "pnpm",
            "Un gestionnaire de paquets JavaScript rapide et économe en espace disque",
        ),
        (
            "powershell",
            "Un shell et un langage de script bâtis sur .NET",
        ),
        ("procs", "Un remplaçant moderne de ps"),
        ("protoc", "Le compilateur de Protocol Buffers"),
        (
            "python",
            "Le langage Python, dans sa dernière version, avec pip",
        ),
        ("python3.12", "Le langage Python, version 3.12, avec pip"),
        ("python3.13", "Le langage Python, version 3.13, avec pip"),
        ("python3.14", "Le langage Python, version 3.14, avec pip"),
        ("python3.15", "Le langage Python, version 3.15, avec pip"),
        (
            "rclone",
            "Synchronise fichiers et dossiers avec le stockage dans le cloud",
        ),
        (
            "ripgrep",
            "Cherche récursivement un motif (regex) dans des dossiers",
        ),
        (
            "rtk",
            "Raccourcir la sortie des commandes avant qu'un agent de code ne la lise",
        ),
        (
            "ruff",
            "Un analyseur de code et formateur Python extrêmement rapide",
        ),
        (
            "rustup",
            "L'installateur des outils Rust, avec rustc et cargo",
        ),
        (
            "rythme",
            "Un langage de programmation simple, avec de l'aide partout",
        ),
        ("sccache", "Un cache de compilation partagé, comme ccache"),
        ("sd", "Une commande intuitive de recherche et remplacement"),
        (
            "shellcheck",
            "Un outil d'analyse statique pour les scripts shell",
        ),
        ("shfmt", "Un formateur de scripts shell"),
        ("sops", "Un outil simple et souple pour gérer des secrets"),
        (
            "starship",
            "L'invite minimale, rapide et personnalisable pour tous les shells",
        ),
        (
            "step",
            "Une boîte à outils pour travailler avec une infrastructure à clés publiques",
        ),
        ("stylua", "Un formateur de code Lua aux choix tranchés"),
        (
            "syft",
            "Génère une nomenclature logicielle (SBOM) à partir d'images de conteneurs et de systèmes de fichiers",
        ),
        (
            "tailspin",
            "Un outil de coloration des fichiers de journaux",
        ),
        (
            "task",
            "Un lanceur de tâches, alternative plus simple à Make",
        ),
        (
            "tealdeer",
            "Des pages de manuel simplifiées, écrites par la communauté (tldr)",
        ),
        (
            "television",
            "Un sélecteur à recherche approximative rapide et personnalisable, pour le terminal",
        ),
        (
            "tmux",
            "Un multiplexeur de terminal : plusieurs terminaux en un, qui restent ouverts",
        ),
        ("tokei", "Compte les lignes de code d'un projet, rapidement"),
        ("tree", "Affiche le contenu des dossiers sous forme d'arbre"),
        (
            "tree-sitter",
            "Générer et tester des analyseurs syntaxiques pour les langages de programmation",
        ),
        (
            "trivy",
            "Trouve les vulnérabilités, erreurs de configuration et secrets dans les conteneurs et le code",
        ),
        ("typos", "Un correcteur orthographique pour le code source"),
        (
            "typst",
            "Un système de composition de documents à balisage, puissant et facile à apprendre",
        ),
        (
            "uv",
            "Un gestionnaire de paquets et de projets Python extrêmement rapide",
        ),
        (
            "vale",
            "Un correcteur de style pour la prose, qui comprend la syntaxe",
        ),
        (
            "wasmtime",
            "Un environnement d'exécution rapide et sûr pour WebAssembly",
        ),
        (
            "watchexec",
            "Lance une commande quand des fichiers changent",
        ),
        (
            "xh",
            "Un outil simple et rapide pour envoyer des requêtes HTTP",
        ),
        (
            "yazi",
            "Un gestionnaire de fichiers rapide, dans le terminal",
        ),
        (
            "yq",
            "Un outil portable de traitement YAML, JSON et XML en ligne de commande",
        ),
        (
            "yt-dlp",
            "Télécharger le son et la vidéo de milliers de sites",
        ),
        (
            "zellij",
            "Un espace de travail et multiplexeur pour le terminal",
        ),
        (
            "zola",
            "Un générateur de sites statiques rapide, en un seul binaire",
        ),
        (
            "zoxide",
            "Une commande cd plus futée, qui apprend vos habitudes",
        ),
    ],
    catalog_packages: "paquets",
    catalog_empty: "Aucun paquet ne correspond : essayez un autre mot.",
    catalog_commands: "Commandes :",
    catalog_license: "Licence :",
    catalog_built: "Compilé depuis les sources sur",
    demo: Head {
        label: "Démo interactive",
        title: "Essayez FERRO sans rien installer.",
        lead: "Un FERRO simulé, directement dans votre navigateur : parcourez un catalogue, installez des paquets, démarrez des services, et voyez la commande derrière chaque geste.",
    },
    demo_points: [
        "Une interface graphique dessinée avec egui, en Rust et WebAssembly",
        "Chaque geste affiche sa commande ferro",
        "Rien n'est installé : c'est une simulation",
    ],
    demo_cta: "Ouvrir la démo",
    demo_page_title: "FERRO — Démo interactive",
    demo_loading: "La forge s'allume…",
    demo_failed: "Cette démo a besoin de WebGL, que ce navigateur ne fournit pas. Le reste du site fonctionne sans.",
    install: Head {
        label: "Installation intelligente",
        title: "Une commande, plusieurs façons d'installer.",
        lead: "FERRO privilégie les binaires précompilés lorsqu'ils sont disponibles et vérifiés, pour accélérer les installations, et compile depuis les sources quand il le faut.",
    },
    sources: [
        (
            "Binaires précompilés",
            "Publiés par les projets, vérifiés par SHA-256, installés.",
        ),
        (
            "Compilation depuis les sources",
            "Cargo, Make, CMake ou Meson, isolée, après avoir montré les commandes.",
        ),
        (
            "Archives",
            "tar.gz, tar.xz, zip, paquets de crates.io et exécutables bruts.",
        ),
        (
            "Fichiers de formule",
            "Installez directement depuis votre propre fichier .toml.",
        ),
        ("Registres", "Git, archive ou dossier local, signés ou non."),
    ],
    steps: ["Résoudre", "Télécharger", "Vérifier", "Installer"],
    get_title: "Obtenir FERRO",
    get_note: "Ni Rust, ni Cargo, ni root : le script télécharge le binaire adapté à votre machine (macOS ou Linux, x86_64 ou ARM64), vérifie son SHA-256 et le place dans ~/.ferro/bin. Ensuite, ferro self update met FERRO à jour, signé par sa CI. FERRO est un logiciel propriétaire.",
    get: Get {
        nav: "Installer",
        cta: "Installer FERRO",
        hero_note: "Une commande, depuis ce site · macOS et Linux, x86_64 et ARM64 · ni Rust, ni Cargo, ni root",
        copy: "Copier",
        copied: "Copié",
        title: "Installer FERRO",
        lead: "Une commande dans un terminal : le script vient de ce site, y télécharge le binaire adapté à votre machine, le vérifie et le place dans votre dossier personnel.",
        steps: [
            (
                "Lancez le script d'installation",
                "Dans un terminal, sous macOS ou Linux. L'adresse est celle de ce site : FERRO s'installe par son propre canal.",
            ),
            (
                "Mettez ferro dans votre PATH",
                "Une fois, dans ~/.profile (ou ~/.bashrc, ~/.zshrc), puis ouvrez un nouveau terminal.",
            ),
            (
                "Vérifiez, et installez un premier paquet",
                "ferro doctor vérifie l'installation ; ensuite ferro install ripgrep, par exemple.",
            ),
        ],
        window_title: "Plutôt une fenêtre ?",
        window: "Une fois FERRO installé, ferro desktop installe sa fenêtre, FERRO Desktop, la range parmi vos applications et l'ouvre. Son SHA-256 et la signature de la CI de FERRO sont vérifiés d'abord. Elle montre ce qui est installé, ce qui peut être mis à jour, une recherche et les services, et présente le plan avant tout changement. Pour les Mac Apple silicon et pour Linux ; ferro desktop --remove la retire, et les paquets restent.",
        window_picture: "FERRO Desktop\u{a0}: une recherche de «\u{a0}video\u{a0}», avec les paquets de FERRO et de Homebrew et un bouton Installer pour chacun.",
        script_title: "Ce que fait le script",
        script: [
            "Il repère votre système (macOS ou Linux) et votre processeur (x86_64 ou ARM64).",
            "Il télécharge le binaire de FERRO correspondant depuis ce site (/dl).",
            "Il vérifie son SHA-256 et s'assure qu'il fonctionne sur votre machine ; sinon il s'arrête sans rien changer.",
            "Il le place dans ~/.ferro/bin : rien ailleurs, ni root, ni sudo.",
        ],
        platforms_title: "Ou à la main",
        platforms_lead: "Les mêmes binaires, construits et testés par la CI : téléchargez celui qui correspond à votre machine, vérifiez-le avec shasum -a 256 -c, extrayez-le et placez ferro dans un dossier de votre PATH.",
        platforms: [
            "macOS · Apple Silicon",
            "macOS · Intel",
            "Linux · x86_64",
            "Linux · ARM64",
        ],
        archive: "Archive",
        update_title: "Mettre à jour",
        update: "ferro self update installe le FERRO le plus récent après avoir vérifié son SHA-256 et que la CI de FERRO l'a signé ; l'ancien binaire est gardé. Relancer le script marche aussi. Vos paquets et réglages sont conservés ; ferro version indique la version installée.",
        uninstall_title: "Désinstaller",
        uninstall: "Arrêtez les services que vous avez lancés (ferro services list), puis supprimez ~/.ferro, avec tout ce que FERRO a installé, et la ligne du PATH.",
        elsewhere: "Si cette adresse ne répond pas, le même script se trouve aussi à :",
        requirements: "Il faut curl, tar et un terminal. FERRO est un logiciel propriétaire.",
    },
    guide: Guide {
        nav: "Guide",
        title: "Utiliser FERRO",
        lead: "Tout ce que fait FERRO, tâche par tâche : ce qu'il faut taper, et ce qui se passe. Chaque commande se copie ; ferro help <commande> dit le reste.",
        contents: "Sommaire",
        sections: [
            (
                "Premiers pas",
                "Une fois FERRO installé, vérifiez l'installation, trouvez un paquet, lisez ce qu'on en sait, installez-le et servez-vous-en : sa commande est aussitôt dans votre PATH. ferro list montre ce qui est installé.",
            ),
            (
                "Trouver un paquet",
                "ferro search parcourt tous les registres : les noms d'abord, puis les catégories, puis les descriptions ; sans mot-clé, il liste tous les paquets. ferro info donne la description, la licence, les plateformes, les dépendances et l'artefact destiné à votre machine avec son SHA-256.",
            ),
            (
                "Installer",
                "Nommez un paquet ou plusieurs : leurs dépendances sont installées d'abord, chacune une fois, et chaque artefact est vérifié par SHA-256 avant que rien ne soit mis en place. On peut demander une version (deno@2 : n'importe quelle 2.x.y), un registre (community/tool), ou un fichier de formule. --dry-run montre le plan sans rien changer. Si une installation échoue, rien ne reste.",
            ),
            (
                "Les paquets de Homebrew",
                "Un nom que les registres de FERRO n'ont pas est cherché dans le catalogue de Homebrew : ferro install wget l'installe avec tout ce qu'il lui faut, sans Homebrew ni Ruby. Le catalogue ne sert que si la signature de Homebrew est authentique, et chaque paquet que si son SHA-256 est celui publié. ferro brew install --cask installe les applications et les polices, là où Homebrew les met ; l'installateur d'un éditeur ne se lance que si vous l'acceptez.",
            ),
            (
                "Prendre la suite de Homebrew",
                "Sur une machine qui a Homebrew, rien n'est à réinstaller. ferro brew status montre ses paquets et ce que FERRO fait de chacun ; ferro upgrade les met à niveau avec les autres, et ferro brew services liste ceux qui tournent en arrière-plan. ferro brew bundle dump écrit tout ce que vous avez dans un Brewfile, avec les extensions de VS Code et les outils de npm, Cargo, Go ou uv ; ferro brew bundle installe ce que liste un tel fichier, sur une autre machine par exemple. ferro brew tap ajoute une autre source que celles de Homebrew. Quand vous êtes prêt, ferro brew retire met Homebrew de côté, sans rien supprimer, et la commande brew appelle FERRO : vos scripts continuent de marcher. ferro brew restore le remet.",
            ),
            (
                "Supprimer",
                "ferro uninstall retire les liens, les fichiers et l'enregistrement d'un paquet ; un paquet dont un autre a besoin est gardé, sauf avec --force. ferro autoremove retire ensuite les dépendances dont plus rien n'a besoin ; --dry-run les montre d'abord.",
            ),
            (
                "Rester à jour",
                "ferro update rafraîchit le catalogue officiel, signé par la CI de FERRO, et les registres que vous avez ajoutés ; il dit ce qui a changé : nouvelles versions, versions retirées, nouvelles clés. ferro outdated liste ce qui a une version plus récente ; ferro upgrade met tout à niveau, ou les paquets nommés, et remet la version précédente si une mise à niveau échoue. ferro outdated nomme aussi ce qui est sur le départ, pourquoi et jusqu'à quand ; FERRO ne supprime rien de lui-même. ferro list --released donne le jour où les versions installées ont été publiées, quand il est connu. ferro pin épingle un paquet à sa version, ferro unpin le libère.",
            ),
            (
                "Compiler depuis les sources",
                "Quand un paquet n'a pas de binaire pour votre machine, ou avec --build-from-source, FERRO le compile : il montre les commandes et demande d'abord (--yes accepte). La compilation est isolée, sans réseau sauf pour ses dépendances Cargo, n'écrit que dans son propre dossier et ne lit que le système et ses chaînes d'outils. Là où le système ne peut pas l'isoler, rien n'est compilé sans votre accord (build.sandbox). ferro reproduce compile un paquet deux fois, dans un autre dossier, à un autre moment et avec un autre nombre de tâches, et compare les résultats fichier par fichier, puis celui qui est installé ; une différence est expliquée quand elle peut être prouvée.",
            ),
            (
                "Plusieurs versions à la fois",
                "Un paquet a une version active et peut en garder d'autres à côté, avec leurs commandes nommées <commande>@<version>. --side-by-side en installe une sans toucher l'active ; ferro versions les liste, ferro switch change la version active, ferro uninstall <nom>@<version> en retire une gardée.",
            ),
            (
                "Une version par dossier",
                "ferro use go@1.26 choisit la version d'un paquet pour le dossier où vous êtes et ceux qu'il contient : il l'écrit dans le ferro.toml du dossier (à versionner avec le projet) et l'installe si elle ne l'est pas. Ajoutez le hook du shell une fois (ferro activate, une ligne dans le fichier de démarrage de votre shell) et les commandes suivent quand vous changez de dossier, sans rien entre le shell et la commande. ferro use --global choisit la version utilisée partout ailleurs, ferro install installe ce que demande un projet tout juste cloné, ferro current montre les versions utilisées ici, et ferro exec lance une commande avec elles là où il n'y a pas de hook (un script, une CI).",
            ),
            (
                "Historique et retour en arrière",
                "Chaque opération est enregistrée. ferro history les liste ; ferro rollback annule la dernière (une installation est retirée, une mise à niveau revient à la version précédente, un paquet supprimé est réinstallé), --transaction en annule une précise, et --dry-run la montre d'abord. Pour les paquets de Homebrew, il annule la dernière commande en entier, avec ce qu'elle avait apporté ou retiré ; ce qui ne peut pas revenir est dit d'abord.",
            ),
            (
                "Reproduire un environnement",
                "ferro bundle export écrit vos paquets, leurs versions exactes, leurs registres et leurs épinglages dans Ferrofile.toml ; ferro bundle import reproduit exactement cela sur une autre machine ou dans une CI, ou ne change rien ; diff compare, sync --prune aligne. Un environnement enregistré est un bundle nommé : ferro profile save, puis ferro profile use ; sans nom, use prend le Ferrofile.toml du projet où vous êtes. ferro bundle pack écrit un bundle portable, artefacts compris : ferro bundle import l'installe sans réseau.",
            ),
            (
                "Instantanés et récupération",
                "ferro snapshot create note tout l'environnement : paquets à leur version, registres et clés, épinglages, services actifs, machine. ferro snapshot restore le rétablit exactement, ou ne change rien, et relance ses services ; --file en restaure un pris sur une autre machine, export l'écrit en TOML ou en JSON. ferro rollback <paquet> annule la dernière opération d'un paquet, ferro rollback --all toutes celles de la dernière commande. ferro clean compte ce qui peut partir avant que rien ne parte, puis demande. Les paquets et applications de Homebrew en font partie : chacun revient à la même version, ou reste tel quel avec la raison.",
            ),
            (
                "Profils isolés",
                "ferro profile create research crée un environnement complet à part : ses paquets et versions, ses réglages, registres, politique et services ; seul le cache des artefacts vérifiés est partagé. ferro profile switch research l'utilise désormais, ferro --profile production lance une commande dans un autre profil ; mettez ~/.ferro/active/bin dans votre PATH pour suivre le profil en cours. ferro profile list les montre, delete en supprime un avec tout ce qu'il a installé.",
            ),
            (
                "Politiques",
                "ferro policy apply equipe.toml écrit les règles d'un environnement ou d'une équipe : registres et paquets autorisés ou interdits, versions et préversions, registres signés et attestations de compilation exigés, processeurs et systèmes, compilations, services et leur durcissement. Elles sont vérifiées avant chaque installation, mise à niveau, restauration et retour en arrière ; ferro policy test liste les paquets installés qui en enfreignent une, et un refus dit toujours quelle règle a refusé. Pour toute une machine, un administrateur pose le même fichier dans /etc/ferro/policy.toml. Pour beaucoup de machines, un registre signé le porte : ferro policy follow entreprise.",
            ),
            (
                "D'autres registres",
                "Un registre est un dossier de formules : un dépôt Git, une archive ou un dossier de votre machine. ferro tap add en ajoute un ; avec --key, FERRO ne l'accepte que signé par cette clé, et refuse une version plus ancienne ou expirée. ferro tap policy peut lui interdire les compilations depuis les sources ou limiter les hôtes de ses artefacts. Si deux registres ont le même paquet, choisissez avec registre/paquet. Un registre peut retirer une version qui se révèle cassée ou dangereuse : FERRO refuse alors de l'installer, et dit à ceux qui l'ont pourquoi et quelle commande lancer ; ce qui est installé continue de fonctionner. Si un autre registre propose aussi le paquet, FERRO ne le prend pas en silence : il donne la commande qui le choisit.",
            ),
            (
                "Publier un registre",
                "ferro formula new écrit une formule à compléter ; avec la version dans le nom du fichier, les anciennes restent à côté de la nouvelle. ferro formula check mon-registre --run dit si le registre peut être publié : il télécharge ce que chaque formule donne pour les quatre plateformes, vérifie son SHA-256, ses commandes et son processeur, puis l'installe à part et lance ses commandes de test, sans réseau, sans rien voir de vos fichiers, 60 secondes au plus. ferro formula bump amène le dossier aux dernières versions et garde les anciennes ; avec --run, il n'écrit que ce qui passe ses tests. ferro tap sign signe l'ensemble, de nouveau après chaque changement ; ferro tap withdraw retire une version, avec la raison et celle à prendre à la place. Installer un paquet ne lance aucune de ses commandes de test.",
            ),
            (
                "Services",
                "Un paquet dont la formule a un service peut tourner en arrière-plan, confié au gestionnaire de services de votre utilisateur (systemd ou launchd, jamais en root) : ferro services start le lance maintenant et à chaque connexion, stop l'arrête et le désinscrit. Il est confiné par le gestionnaire : il lit ce que votre utilisateur peut lire, clés et identifiants à part, et n'écrit que dans son dossier et son journal.",
            ),
            (
                "Vérifier",
                "ferro doctor vérifie le système, les dossiers, la base de données, le PATH, les registres et les paquets installés. ferro audit compare les fichiers installés à ce qui a été enregistré lors de l'installation ; --deep aussi à l'artefact de leur registre, revérifié ; --vulnerabilities liste les vulnérabilités connues de ce qui est installé, paquets de Homebrew compris, et dit ce qui n'a pas pu être vérifié : il interroge le service public OSV sur les projets, jamais sans qu'on le lui demande. ferro info dit d'où vient un paquet : son registre, sa clé de signature et, quand son projet en publie une, son attestation de compilation vérifiée. ferro sbom écrit ce qui est installé sous forme de nomenclature logicielle, SPDX ou CycloneDX, pour un client, un auditeur ou un scanner : versions, licences, adresses, SHA-256, dépendances, sans votre nom ni celui de votre machine.",
            ),
            (
                "Prouver et mettre en quarantaine",
                "ferro verify prouve l'état de chaque paquet : chaque fichier face à son SHA-256, les fichiers manquants ou inattendus, commandes, dépendances, confiance, avec ce qui était attendu et ce qui a été trouvé ; --deep compare à l'artefact du registre et revérifie l'attestation. ferro quarantine empêche un paquet modifié de s'exécuter : ses commandes retirées du PATH, ses fichiers non exécutables, son service arrêté, un rapport d'incident écrit ; inspect regarde d'abord, restore remet tout en place, le réinstaller y met fin. ferro watch signale un tel changement sur le moment ; --quarantine agit aussitôt.",
            ),
            (
                "Comprendre et réparer",
                "ferro why dit pourquoi un paquet est installé : demandé ou dépendance, la chaîne qui l'a amené, ce qui en a besoin et ce que sa suppression casserait ; --tree dessine ce dont il a besoin, --reverse ce qui a besoin de lui. ferro graph dessine tout ce qui est installé, les paquets de FERRO et ceux de Homebrew, avec ce qui est partagé, absent ou en voie de disparition ; --format l'écrit pour Graphviz ou Mermaid, --upgrade dit ce qu'une mise à niveau change pour les autres. --explain décrit une installation, une mise à niveau ou une suppression avant qu'elle n'ait lieu, avec la raison de chaque étape, sans rien faire. ferro doctor --fix applique les corrections que le diagnostic propose, après les avoir montrées, et ne supprime jamais un fichier que FERRO n'a pas installé. ferro conflict trouve et explique les conflits entre commandes, dépendances, épinglages et registres ; ferro env montre les variables que FERRO donne à votre shell, et pourquoi.",
            ),
            (
                "Réglages",
                "ferro config list montre chaque réglage et sa valeur ; ferro config set en change un, ferro config reset les réinitialise tous. Parmi eux : download.parallel (paquets préparés à la fois), cache.max_size_mb, build.sandbox, security.require_signatures, security.attestations (check, required ou off), services.hardening.",
            ),
            (
                "Dans le terminal",
                "ferro ui est une interface interactive : ce qui peut être mis à jour, ce qui est installé, une recherche et les services, avec les paquets de Homebrew à côté de ceux de FERRO. Quelques touches installent, mettent à jour et désinstallent ; ce qui va changer est montré avant, avec la même commande à taper. ferro desktop fait de même dans une fenêtre. ferro completions écrit le script de complétion pour bash, zsh, fish, elvish ou PowerShell. Chaque commande accepte --json pour les scripts, -q pour en dire moins et -v pour dire ce qu'elle fait.",
            ),
            (
                "Écrire une formule",
                "Une formule est un fichier TOML qui décrit un paquet : ses versions, ses binaires par plateforme avec leur SHA-256, ou comment le compiler. ferro formula new en écrit une à remplir, ferro formula digest donne le SHA-256 d'un artefact, ferro formula check la valide, et ferro install ./tool.toml installe le paquet qu'elle décrit.",
            ),
            (
                "Faire le ménage",
                "ferro cleanup retire ce que des opérations interrompues ont laissé et les artefacts en cache dont plus rien n'a besoin (ni un paquet installé, ni un retour en arrière récent) ; --dry-run montre ce qui partirait et la place libérée. ferro cache info donne la taille du cache. ferro self update met FERRO lui-même à jour, une fois sa signature vérifiée.",
            ),
        ],
        more: "Chaque commande, chaque option et chaque format, en détail : ferro help, et ferro help <commande>.",
    },
    resolver: Head {
        label: "Dépendances",
        title: "Un moteur qui résout tout l'arbre.",
        lead: "FERRO construit le graphe des dépendances, l'ordonne et garantit une installation cohérente.",
    },
    resolver_list: [
        "Identifie automatiquement les dépendances",
        "Installe les dépendances manquantes",
        "Détecte les conflits de versions",
        "Évite les installations redondantes",
        "Repère les dépendances inutilisées",
        "Gère les dépendances circulaires",
        "Résout les arbres de dépendances",
        "Garantit une installation cohérente",
    ],
    resolver_aria: "Un graphe de dépendances en cours de résolution",
    formula: Head {
        label: "Formules",
        title: "Une recette pour chaque paquet.",
        lead: "Chaque paquet est décrit par une formule. Écrivez les vôtres et distribuez vos logiciels via des registres publics ou privés.",
    },
    formula_fields: [
        "Nom",
        "Version",
        "Description",
        "Site",
        "Licence",
        "Plateformes",
        "Binaires par plateforme",
        "SHA-256 de chaque artefact",
        "Dépendances et versions",
        "Sources",
        "Système de compilation",
        "Commandes",
        "Service",
        "Tests",
    ],
    formula_note: "La vraie formule de Go, telle qu'elle figure dans le registre officiel (un binaire montré sur quatre).",
    taps: Head {
        label: "Registres",
        title: "Branchez-vous sur n'importe quelle source de paquets.",
        lead: "Un système de registres extensible, synchronisé dans un index local rapide.",
    },
    tap_list: [
        "Registre officiel, intégré à ferro et rafraîchi entre deux versions",
        "Registres communautaires",
        "Registres privés",
        "Dossiers locaux",
        "Dépôts Git et archives",
        "Signatures Ed25519, vérifiées à chaque lecture",
        "Protection contre le retour à d'anciennes versions et les signatures expirées",
        "Politique de confiance : compilations, hôtes",
        "Rotation des clés",
    ],
    security: Head {
        label: "Sécurité",
        title: "La sécurité est une composante centrale.",
        lead: "De la source jusqu'à votre disque, chaque étape est vérifiée et journalisée.",
    },
    security_list: [
        "SHA-256 de chaque artefact, revérifié à la sortie du cache",
        "Registres signés en Ed25519",
        "Protection contre les archives malveillantes",
        "HTTPS uniquement, pas d'identifiants dans les adresses",
        "Pas de setuid, pas de fichiers modifiables par tous",
        "Commandes de compilation montrées et acceptées avant d'être exécutées",
        "Compilations isolées : ni réseau, ni écriture ailleurs (bubblewrap, sandbox-exec)",
        "Audit des fichiers installés (ferro audit)",
        "Historique de chaque opération",
        "Transactions annulées en cas d'échec",
        "Politiques de confiance par registre",
    ],
    verified: "Intégrité vérifiée",
    limits_title: "Ce que FERRO ne garantit pas",
    limits: [
        "Une compilation isolée lit les programmes du système et ses chaînes d'outils, rien d'autre : mais un dossier de votre PATH est lisible avec tout ce qu'il contient.",
        "Un registre ajouté sans clé ne mérite que la confiance que vous accordez à son auteur et à son serveur.",
        "Si l'on vole ensemble autant de clés d'un registre que l'exige son seuil, le voleur peut annoncer ses propres clés : gardez-les séparées.",
        "L'audit approfondi compare aussi les fichiers au registre : mais rien de ce qui tourne sur un compte compromis n'est fiable, FERRO compris.",
        "Un service lit ce que votre utilisateur peut lire, clés et identifiants à part : il n'écrit que dans son propre dossier.",
    ],
    services: Head {
        label: "Services",
        title: "Vos services, en une seule commande.",
        lead: "Un gestionnaire simple pour démarrer, arrêter et surveiller des services.",
    },
    service_states: ["en marche", "arrêté"],
    services_note: "Sur macOS, FERRO écrit un agent launchd, sur Linux une unité systemd, pour votre utilisateur seulement : le service démarre à l'ouverture de session, redémarre comme le dit la formule et écrit son journal dans ~/.ferro/logs.",
    performance: Head {
        label: "Cache et performances",
        title: "Pensé pour éviter le travail inutile.",
        lead: "Ce qui est déjà là n'est pas retéléchargé, et ce qui est téléchargé est revérifié avant usage. Mesuré sur 24 paquets officiels (237 Mo) dans un conteneur cloud : de 22,7 à 28,8 s l'un après l'autre, de 14,5 à 17,1 s quatre à la fois (0.17). Côte à côte ensuite : de 10,7 à 13,5 s avec 0.18 là où 0.17 met de 12,7 à 15,9 s, et de 7,2 à 7,7 s depuis le cache au lieu de 9,2 à 9,8 s.",
    },
    performance_list: [
        "Cache d'artefacts vérifiés",
        "Réutilisation après un nouveau contrôle SHA-256",
        "Téléchargements avec reprise",
        "Nouvelles tentatives avec délai maximal",
        "Index officiel intégré au binaire",
        "Compilations en parallèle",
        "Crates téléchargés une fois, revérifiés à chaque compilation",
        "Un cache de taille bornée (cache.max_size_mb)",
        "Téléchargement et extraction en parallèle, 4 à la fois par défaut",
    ],
    downloads: "Téléchargé, vérifié, en cache",
    bundle: Head {
        label: "Environnements reproductibles",
        title: "Tout votre environnement, sur une autre machine.",
        lead: "Exportez la liste de vos logiciels installés, avec leurs versions et leurs paramètres compatibles, puis recréez cet environnement sur un autre ordinateur.",
    },
    bundle_list: [
        (
            "Exporter",
            "Écrivez vos paquets installés et leurs versions dans un fichier.",
        ),
        (
            "Importer",
            "Recréez le même environnement sur une autre machine.",
        ),
        (
            "Synchroniser",
            "Gardez les deux environnements alignés dans le temps.",
        ),
    ],
    versions: Head {
        label: "Versions par dossier",
        title: "La bonne version, dans chaque dossier.",
        lead: "Dites une fois quelle version d'un outil un projet utilise : FERRO l'écrit dans le ferro.toml du projet, l'installe au besoin, et votre shell bascule quand vous changez de dossier. Rien ne s'intercale entre le shell et la commande.",
    },
    versions_list: [
        "ferro use go@1.26 choisit la version pour un dossier et ceux qu'il contient, et l'installe au besoin",
        "Une ligne dans votre shell, une fois (bash, zsh ou fish) : les commandes suivent quand vous changez de dossier",
        "ferro.toml se versionne avec le projet : ferro install donne ses versions à un clone tout neuf",
        "Partout ailleurs, la version active : ferro use --global la change",
        "Une mise à niveau garde les versions que vos projets demandent encore",
    ],
    versions_note: "Le hook tourne avant chaque invite et ne lit que des fichiers et des liens : moins d'une milliseconde de plus que le lancement d'un processus, mesuré. Une commande démarre ensuite exactement aussi vite que sans FERRO. Un ferro.toml n'installe rien et n'exécute rien de lui-même ; sans le hook, ferro exec lance une commande avec les versions du dossier.",
    architecture: Head {
        label: "Architecture",
        title: "100 % Rust, crate par crate.",
        lead: concat!(
            env!("CRATE_COUNT"),
            " crates, chacune avec un seul rôle : le binaire, le moteur, le résolveur, l'installateur, le moteur de compilation, la sécurité, les services, l'interface dans le terminal…"
        ),
    },
    module_roles: [
        "Ligne de commande : arguments, affichage, JSON",
        "Le moteur : plans, opérations, registres",
        "Choix des versions : contraintes, conflits",
        "Installation et suppression transactionnelles",
        "Téléchargements HTTPS : délais, reprises, tentatives",
        "Trouver les formules : registres officiel et ajoutés",
        "Lire et vérifier les formules",
        "Compilations depuis les sources, isolées",
        "Artefacts vérifiés, rangés par SHA-256",
        "SHA-256, Ed25519, politique des adresses",
        "Services : systemd et launchd",
        "Dossiers et réglages",
        "L'état local, en SQLite",
        "Ce qui dépend du système",
    ],
    ecosystem: Head {
        label: "Où en est FERRO",
        title: "FERRO prend la suite de Homebrew, se rétablit, prouve ce qu'il a installé, le surveille, marche hors ligne et se met à jour, signé.",
        lead: concat!(
            "Version 0.121 : tout le cahier des charges est réalisé, de l'installateur à l'interface dans le terminal, avec ",
            env!("CATALOG_COUNT"),
            " paquets officiels tenus à jour par la CI, des binaires de FERRO signés par sa CI et ferro self update, la surveillance, les conflits expliqués et des bundles qui s'installent hors ligne, ce site, un travail de performances mesuré, deux phases de sécurité supplémentaires, des profils, des versions choisies par dossier et une installation sans Cargo. Ce que FERRO ne peut toujours pas garantir est indiqué plus bas."
        ),
    },
    product_roles: [
        concat!(
            env!("COMMAND_COUNT"),
            " commandes, sortie texte ou JSON, complétion pour cinq shells"
        ),
        concat!(
            env!("CATALOG_COUNT"),
            " paquets officiels, registres communautaires, signés ou non"
        ),
        "Formules FFM, écrites et vérifiées avec ferro formula",
        "Cargo, Make, CMake, Meson, isolés",
        "SHA-256, Ed25519, audit, politiques de confiance",
        "Exporter, importer, comparer et synchroniser un environnement",
        "ferro ui : mises à jour, paquets, recherche et services",
    ],
    roadmap_title: "Les dernières phases",
    roadmap: [
        (
            "11 · Catalogue",
            "Fait",
            concat!(
                env!("CATALOG_COUNT"),
                " paquets officiels, chacun vérifié et installé par la CI sur quatre plateformes, amené chaque semaine à sa dernière version."
            ),
        ),
        (
            "12 · Site v2",
            "Fait",
            "Ce site, fidèle à FERRO tel qu'il est : catalogue, FAQ, historique, limites.",
        ),
        (
            "13 · Performances",
            "Fait",
            "Paquets téléchargés quatre à la fois, extraits à l'avance sur plusieurs fils, un cache de taille bornée. Chaque gain mesuré.",
        ),
        (
            "14 · Sécurité",
            "Fait",
            "Les compilations ne voient plus votre dossier personnel, registres signés par plusieurs clés, provenance des sources, clés déléguées.",
        ),
        (
            "15 · Profils",
            "Fait",
            "Des environnements enregistrés sous un nom ou par projet, plusieurs versions d'un paquet côte à côte.",
        ),
        (
            "16 · Installation",
            "Fait",
            "Une commande, sans Rust ni Cargo : des binaires construits et testés par la CI, vérifiés par SHA-256.",
        ),
        (
            "17 · Limites levées",
            "Fait",
            "Des compilations qui ne lisent que le nécessaire, attestations de compilation, délégations à plusieurs clés, audit approfondi, services durcis.",
        ),
        (
            "18 · Installer, en évidence",
            "Fait",
            "Un bouton Installer sur chaque page, la commande d'installation du site prête à copier, une page dédiée.",
        ),
        (
            "19 · Guide d'utilisation",
            "Fait",
            "Chaque tâche, pas à pas, avec ses commandes à copier, en trois langues.",
        ),
        (
            "20 · FERRO signé",
            "Fait",
            "Chaque binaire signé par la CI avec Sigstore ; ferro self update n'installe que ce que la CI de FERRO a signé.",
        ),
        (
            "21 · Catalogue",
            "Fait",
            "92 paquets, chacun installé et exécuté sur quatre plateformes, amenés chaque semaine à leur dernière version par la CI.",
        ),
        (
            "23 · Intelligence",
            "Fait",
            "doctor regarde autour de FERRO et propose des corrections ; why explique chaque paquet ; --explain dit chaque étape avant qu'elle n'ait lieu.",
        ),
        (
            "24 · Récupération",
            "Fait",
            "Instantanés de tout l'environnement, retour en arrière par paquet ou par commande, nettoyage qui compte avant que rien ne parte.",
        ),
        (
            "26 · Intégrité",
            "Fait",
            "verify prouve l'état de chaque paquet, attendu et trouvé ; la quarantaine empêche un paquet modifié de s'exécuter.",
        ),
        (
            "25 et 27 · Profils et politiques",
            "Fait",
            "Profils isolés, chacun un environnement complet ; politiques dans un fichier, vérifiées avant chaque opération.",
        ),
        (
            "28 · Par dossier",
            "Fait",
            "ferro use choisit la version d'un paquet pour un dossier ; avec le hook du shell, les commandes suivent quand on change de dossier.",
        ),
        (
            "22 · Second miroir",
            "Fait",
            "Le script et les binaires signés aussi sur Cloudflare R2 : installer et mettre à jour marchent même quand le site ne répond pas.",
        ),
        (
            "29 · Surveillance",
            "Fait",
            "ferro watch signale sur le moment un fichier installé modifié, disparu ou ajouté ; --quarantine agit aussitôt.",
        ),
        (
            "30 · Environnement",
            "Fait",
            "ferro env montre les variables que FERRO donne à un shell et pourquoi, les écrit et les compare.",
        ),
        (
            "31 · Hors ligne",
            "Fait",
            "ferro bundle pack : formules, artefacts et attestations dans un fichier qui s'installe sans réseau.",
        ),
        (
            "32 · Conflits",
            "Fait",
            "ferro conflict trouve et explique les conflits entre commandes, dépendances, épinglages et registres.",
        ),
        (
            "33 · Homebrew",
            "Fait",
            "Les paquets, applications et polices de Homebrew avec tout ce qu'il leur faut, et la suite d'un Homebrew déjà là, sans rien réinstaller.",
        ),
        (
            "34 · De vrais Mac",
            "Fait",
            "Essayé à côté d'un vrai Homebrew sur des Mac Intel et Apple silicon ; une opération coupée par une panne de courant (essayé sous Linux) laisse l'ancien état ou le nouveau, entier.",
        ),
        (
            "35 · Vulnérabilités",
            "Fait",
            "ferro audit --vulnerabilities liste celles que l'on connaît de ce qui est installé, paquets de Homebrew compris, et dit ce qu'il n'a pas pu vérifier.",
        ),
        (
            "36 · Graphe",
            "Fait",
            "ferro graph montre qui a besoin de quoi, ce qui est sur le départ, et ce qu'une mise à jour change pour les autres.",
        ),
        (
            "37 · Fichiers partagés",
            "Fait",
            "Le même paquet dans deux profils n'occupe sa place qu'une fois, sur un disque qui le permet (APFS, Btrfs, XFS).",
        ),
        (
            "38 · Compilations comparées",
            "Fait",
            "ferro reproduce compile un paquet deux fois, compare chaque fichier, puis compare avec celui qui est installé.",
        ),
        (
            "39 · SBOM",
            "Fait",
            "ferro sbom écrit ce qui est installé en SPDX ou CycloneDX, pour les outils qui les lisent.",
        ),
        (
            "40 · Registres",
            "Fait",
            "Un registre se vérifie en une commande avant d'être publié, et peut retirer une version qui se révèle dangereuse. Plusieurs responsables qui doivent être d'accord viendront avec le deuxième.",
        ),
        (
            "41 · Santé des paquets",
            "Fait",
            "Ce que Homebrew déprécie ou désactive est dit avant l'installation et après, avec le dernier jour et ce qui le remplace. ferro info donne la dernière version publiée par le projet d'un paquet, et son jour ; ferro list --released, le jour de ce qui est installé. Depuis la 0.102, ceux dont le projet est archivé ou introuvable sont signalés aussi, une fois que c'est certain.",
        ),
        (
            "42 · FERRO Desktop",
            "Fait",
            "Une fenêtre pour FERRO, installée par ferro desktop et signée par sa CI : ce qui est installé, ce qui peut être mis à jour, ce que l'on peut chercher, les services, et le plan avant tout changement. Elle parle au ferro que vous avez.",
        ),
        (
            "43 · Règles centrales",
            "Fait",
            "Les mêmes règles pour plusieurs machines : un fichier pour toute la machine, ou un registre signé que l'on suit une fois et qui les apporte. Aucune n'assouplit l'autre, et un refus dit laquelle refuse.",
        ),
    ],
    platforms: Head {
        label: "Plateformes",
        title: "macOS et Linux d'abord.",
        lead: "FERRO commence là où les développeurs travaillent tous les jours.",
    },
    platform_list: [
        (
            "macOS",
            "Pris en charge",
            "Intel et Apple Silicon ; services via launchd.",
        ),
        (
            "Linux",
            "Pris en charge",
            "x86_64 et ARM64 ; services via systemd.",
        ),
        (
            "Windows",
            "Non prévu",
            "FERRO est fait pour macOS et Linux.",
        ),
    ],
    history: Head {
        label: "Historique",
        title: "Une version après l'autre, une fonctionnalité à la fois.",
        lead: "Ce que chaque version de FERRO a apporté. Rien à choisir : le script d'installation installe toujours la dernière.",
    },
    history_list: [
        (
            "0.1",
            "Installer, désinstaller, lister, afficher les informations ; SHA-256, extraction sûre, transactions, SQLite, doctor.",
        ),
        (
            "0.2",
            "search, outdated, upgrade, pin, autoremove, cleanup, cache.",
        ),
        (
            "0.3",
            "Registres : tap avec Git, archives et dossiers ; update.",
        ),
        ("0.4", "Un instantané de chaque opération, et rollback."),
        (
            "0.5",
            "Le résolveur : contraintes de version, conflits expliqués.",
        ),
        (
            "0.6",
            "Compilation depuis les sources : Cargo, Make, CMake, Meson, montrée et acceptée.",
        ),
        ("0.7", "Registres signés en Ed25519 ; clés."),
        (
            "0.8",
            "Provenance, ferro audit, dépendances auditées par la CI.",
        ),
        (
            "0.9",
            "Compilations isolées : bubblewrap sous Linux, sandbox-exec sous macOS.",
        ),
        (
            "0.10",
            "Politiques de confiance par registre ; rotation des clés.",
        ),
        ("0.11", "Bundles : export, import, diff, sync."),
        (
            "0.12",
            "Complétion pour cinq shells ; formula new, check, digest.",
        ),
        ("0.13", "Services, via systemd et launchd."),
        ("0.14", "ferro ui, l'interface dans le terminal."),
        ("0.15", "Le catalogue grandit : 11 paquets."),
        ("0.16", "26 paquets officiels."),
        ("0.17", "Artefacts téléchargés plusieurs à la fois."),
        (
            "0.18",
            "Paquets extraits à l'avance ; extraction et empreintes plus rapides.",
        ),
        (
            "0.19",
            "Un cache de taille bornée, le moins récemment utilisé part d'abord.",
        ),
        (
            "0.20",
            "Les compilations ne voient plus votre dossier personnel.",
        ),
        (
            "0.21",
            "Registres de confiance à plusieurs clés, avec un seuil.",
        ),
        ("0.22", "Provenance des sources, comparée au dépôt déclaré."),
        (
            "0.23",
            "Clés déléguées : des paquets signés par une autre clé, seule.",
        ),
        (
            "0.24",
            "Profils : des environnements enregistrés sous un nom ou par projet.",
        ),
        (
            "0.25",
            "Plusieurs versions d'un paquet côte à côte ; la feuille de route est terminée.",
        ),
        (
            "0.26",
            "Installation sans Cargo : une commande, des binaires vérifiés par SHA-256.",
        ),
        (
            "0.27",
            "Les compilations ne lisent que le système et leurs chaînes d'outils ; isolation exigée par défaut.",
        ),
        (
            "0.28",
            "Les versions côte à côte se compilent aussi depuis les sources.",
        ),
        (
            "0.29",
            "Délégations à plusieurs clés, qui délèguent plus loin ; rotation des clés annoncée par le registre.",
        ),
        (
            "0.30",
            "Attestations de compilation vérifiées hors ligne, liées au dépôt déclaré.",
        ),
        (
            "0.31",
            "Audit approfondi face au registre, services durcis par leur gestionnaire, licences du site auditées.",
        ),
        (
            "0.32",
            "FERRO s'explique : doctor regarde autour de lui et propose des corrections, why, --explain.",
        ),
        (
            "0.33",
            "Instantanés de tout l'environnement, retour en arrière par paquet ou par commande, nettoyage qui compte d'abord.",
        ),
        (
            "0.34",
            "verify prouve l'état de chaque paquet ; la quarantaine empêche un paquet modifié de s'exécuter.",
        ),
        (
            "0.35",
            "Profils isolés, chacun un environnement complet ; politiques dans un fichier, vérifiées avant chaque opération.",
        ),
        (
            "0.36",
            "Des versions par dossier : ferro use écrit ferro.toml, le hook du shell fait suivre les commandes, une mise à niveau garde les versions utilisées.",
        ),
        (
            "0.37",
            "Des binaires de FERRO signés par sa CI et ferro self update ; 92 paquets, tenus à jour chaque semaine par la CI (ferro formula bump).",
        ),
        (
            "0.38",
            "ferro watch, ferro env, ferro conflict, et des bundles portables qui s'installent sans réseau (ferro bundle pack).",
        ),
        (
            "0.39",
            "Les paquets de Homebrew : installés sans Homebrew ni Ruby, depuis son catalogue signé ; ferro brew prend la suite d'un Homebrew déjà là, et sait le remettre.",
        ),
        (
            "0.40",
            "Essayé sur de vrais Mac, Intel et Apple silicon, à côté d'un vrai Homebrew qui a contrôlé le résultat ; après une coupure de courant (essayée sous Linux), l'ancien état ou le nouveau, entier ; 124 paquets, dont Node.js, CMake et kubectl, pris chez leurs éditeurs.",
        ),
        (
            "0.40.1",
            "Une correction de sécurité pour les registres signés : une clé à qui l'on confie certains paquets ne peut plus en publier d'autres. Mettez FERRO à jour si vous utilisez un registre qui délègue des paquets.",
        ),
        (
            "0.44",
            "Savoir ce qui est installé : les vulnérabilités connues (ferro audit --vulnerabilities), le graphe des dépendances (ferro graph), un inventaire SBOM (ferro sbom), et des paquets compilés deux fois et comparés (ferro reproduce). Le catalogue officiel est rafraîchi par ferro update, et les profils partagent la place de leurs paquets quand le disque le permet.",
        ),
        (
            "0.45",
            "Registres : ferro formula check dit si l'un d'eux peut être publié, et essaie ses paquets isolés ; une version dangereuse peut être retirée, et ceux qui l'ont apprennent quelle commande lancer ; ferro formula bump met à jour tout un dossier.",
        ),
        (
            "0.46",
            "Les paquets sur le départ : ce que Homebrew déprécie, désactive ou ne publie plus est dit par info, search, install, outdated, upgrade, update et doctor.",
        ),
        (
            "0.47",
            "La dernière version de chaque projet : ferro info la donne avec son jour, pour les paquets d'un registre qui a interrogé leurs projets. ferro formula bump --health les interroge, et dit à qui s'occupe du registre lesquels sont archivés, déplacés ou introuvables.",
        ),
        (
            "0.48",
            "Le jour de ce qui est installé : ferro list --released range les paquets selon le jour où leur version a été publiée, du plus ancien au plus récent. Il dit quand, pas si un projet est suivi : un outil terminé n'a aucune raison de changer. Homebrew ne publie pas ce jour : ses paquets sont seulement comptés.",
        ),
        (
            "0.49",
            "Ctrl+C arrête proprement une installation : le paquet en cours de mise en place est terminé, les autres ne sont pas commencés, ce qui est téléchargé sert encore, et FERRO dit ce qui est fait et ce qui ne l'est pas. Les téléchargements menés ensemble disent chacun où ils en sont. ferro ui n'empêche plus les autres commandes d'installer. Pour les applications de Homebrew, chaque commande lancée en administrateur est d'abord montrée.",
        ),
        (
            "0.50",
            "ferro ui commence par ce qui peut être mis à jour, et montre les paquets et les applications de Homebrew à côté de ceux de FERRO. Avant tout changement, il montre ce qui va être installé, remplacé ou enlevé, chaque avertissement et la même commande pour le terminal ; ce qui a été montré est ce qui est fait. Les téléchargements se suivent pendant qu'ils arrivent, Échap arrête entre deux paquets, et la fin dit ce qui est fait et ce qui ne l'est pas. Ce qui demande l'administrateur n'y est pas fait : la commande à taper est donnée. Un bundle partagé ne décide plus de quel registre viennent ses paquets : FERRO le vérifie. ferro uninstall homebrew/cask/docker retire l'application, et non le paquet du même nom.",
        ),
        (
            "0.51",
            "ferro policy tient ce qu'elle promet : chaque commande qui installe, change de version, ajoute ou démarre quelque chose interroge les règles, pour les paquets et les services de Homebrew aussi, et une règle veut dire la même chose pour tous. deny = [\"node\"] couvre aussi node@22 ; allow_needed laisse venir ce dont un paquet permis a besoin. Une politique illisible refuse ce qu'on lui aurait demandé, dit à quelle ligne, et n'arrête rien d'autre. ferro policy test regarde tout ce qui est là, et dit ce qu'il n'a pas pu juger. ferro upgrade laisse de côté ce que la politique refuse et met à niveau le reste ; et une version gardée à côté n'est mise en service que si c'est bien celle annoncée. Les politiques déjà écrites deviennent un peu plus strictes : lancez ferro policy test une fois après la mise à jour.",
        ),
        (
            "0.52",
            "Ce que Homebrew a installé d'une autre source que son propre catalogue n'est plus pris pour le paquet du même nom dans ce catalogue : info, install, upgrade, audit et les autres disent d'où il vient, et le laissent tel quel. ferro outdated et ferro ui disent quand cette source a une version plus récente, lue comme du texte dans son dépôt public ; c'est encore Homebrew qui l'installe. FERRO cherche cela une fois par jour au plus, et ferro config set homebrew.taps off l'arrête. Chaque semaine, un second lecteur, écrit en Rythme, vérifie ce que FERRO lit des 200 les plus installés.",
        ),
        (
            "0.53",
            "Une seule politique pour toute une machine : les règles qu'un administrateur pose dans /etc/ferro/policy.toml valent pour chaque compte, chaque profil et chaque dossier de FERRO. Elles s'ajoutent à celles de chaque environnement, et aucune n'assouplit l'autre. Un refus dit laquelle des deux refuse, et à qui s'adresser. Si un nouveau fichier est illisible, le dernier qui a pu être lu reste en vigueur. Un dossier posé à la main sous le nom official, homebrew ou file ne passe plus pour une source de FERRO.",
        ),
        (
            "0.54",
            "Les règles d'une entreprise, sans outil pour poser des fichiers : un registre signé porte la politique, chacun la suit une fois avec ferro policy follow, et elle vaut pour tous ses profils. ferro update prend les nouvelles règles et dit ce qui a changé ; aucune autre commande ne les cherche. Un réseau absent, un registre disparu, expiré ou signé par quelqu'un d'autre : les règles qui sont là restent. ferro uninstall vérifie tous les noms avant de retirer quoi que ce soit.",
        ),
        (
            "0.55",
            "Ce qu'il faudra à une application graphique : la session de ferro ui, avec son plan avant tout changement, peut maintenant servir un autre programme, qui n'échange que des données avec FERRO. Ce programme ne peut demander ni une commande, ni un administrateur, ni un fichier, et les politiques y valent aussi. Il n'y a pas encore de fenêtre. Dans ferro ui, une application que seul un administrateur peut retirer est signalée avant le oui. SQLite et les autres composants sont à jour.",
        ),
        (
            "0.56",
            "Prendre la suite de Homebrew, plus loin : FERRO garde, avec chaque paquet de Homebrew installé, ce que le catalogue signé disait de cette version. Le remettre, le terminer, le vérifier ou démarrer son service marche même quand Homebrew est passé à la suivante, a retiré le paquet ou ne répond pas. Un paquet que seul du Ruby peut terminer est refusé avant d'être installé, et les listes disent d'où vient chacun.",
        ),
        (
            "0.57",
            "Une copie à soi : ferro mirror create met sur un disque ou un serveur les paquets, les applications, les catalogues et FERRO lui-même, pour les systèmes de votre choix. Une machine neuve s'installe à partir d'elle sans aucun réseau, ou quand les serveurs de Homebrew ne répondent plus. Rien n'y est cru parce qu'il y est : signatures, empreintes et règles sont vérifiées comme depuis le réseau.",
        ),
        (
            "0.58",
            "Les langages, pris chez ceux qui les publient : Python (la dernière version, et 3.12 à 3.15 côte à côte), OpenJDK, rustup et le SDK .NET, sur Mac et Linux, sans Homebrew. 132 paquets dans le registre propre à FERRO. Une nouvelle compilation du même Python, avec des bibliothèques plus récentes, arrive comme une mise à jour ordinaire.",
        ),
        (
            "0.59",
            "Revenir en arrière, aussi avec les paquets de Homebrew : ferro rollback annule la dernière commande en entier, avec les paquets qu'elle avait apportés ou retirés, et un instantané remet les paquets et les applications à la même version. Le plan est montré d'abord, et ce qui ne peut pas revenir est dit avant que rien ne change. Sur les Mac Intel, quand Homebrew ne compile plus un paquet et que FERRO a le sien, il le dit.",
        ),
        (
            "0.60",
            "Pour les Mac Intel, pour lesquels Homebrew ne compile plus : avec --last-intel, FERRO installe la dernière version qu'il avait faite pour eux, d'août 2026. Seulement quand on le demande, à chaque fois, et après un avertissement clair : ces versions ne reçoivent plus de correctifs. Les paquets propres à FERRO, eux à jour, sont proposés d'abord, et ferro audit --vulnerabilities dit ce qu'on connaît contre les autres.",
        ),
        (
            "0.61",
            "OrbStack, Google Cloud, macFUSE, VirtualBox, Parallels, KiCad, GraalVM : 54 applications de Homebrew de plus s'installent sur les Mac à processeur Apple. Elles finissent par lancer un programme de leur éditeur, ou mettent des fichiers dans un dossier protégé : FERRO montre chaque commande, et demande avant d'en lancer une. Un bundle pose maintenant toutes ses questions d'abord, puis installe sans s'arrêter ; ce que vous refusez est laissé de côté, et c'est dit.",
        ),
        (
            "0.62",
            "FERRO démarre sur un Mac qui n'a rien d'autre : jusqu'à la 0.61.1, son programme pour macOS avait besoin d'une bibliothèque de Homebrew, et ne démarrait pas sans elle. Les 200 paquets les plus demandés à Homebrew ont été installés pour de vrai sur un Mac à processeur Apple : tous marchent sauf un, que Homebrew lui-même a désactivé. Une application qui ne répond pas ne bloque plus sa désinstallation, un nom comme python@3.14 est compris par presque toutes les commandes, et sur un Mac neuf, ce qui ne marche que dans le dossier de Homebrew s'installe après une seule question, qui prépare ce dossier.",
        ),
        (
            "0.63",
            "Les scripts écrits pour brew continuent avec FERRO : il répond à brew deps, uses, leaves, list, desc et search avec les options qu'ils donnent, et dit pourquoi quand il n'en a pas une. Les services des paquets peuvent tourner sans être relancés à chaque ouverture de session, s'arrêter tous d'un coup, et ceux des paquets disparus se retirer. Un paquet que vous avez demandé reste un paquet demandé après avoir été mis à niveau pour un autre.",
        ),
        (
            "0.64",
            "Un Brewfile se modifie, se nettoie et s'utilise depuis FERRO : ferro brew bundle add et remove y écrivent sans toucher au reste, cleanup retire ce qu'il ne liste pas et le montre d'abord, et exec lance une commande qui trouve ce qu'il liste. FERRO suit aussi les variables de Homebrew pour ces fichiers, et ce qu'un Brewfile liste ne part plus avec le paquet qui l'avait amené.",
        ),
        (
            "0.65",
            "Une application que son éditeur publie en plusieurs langues s'installe dans celle que vous choisissez, avec ferro brew install --language, et la garde à sa mise à jour, même quand Homebrew l'avait installée. Ses polices, ses modules et le reste vont aussi où vous le dites. ferro brew link et unlink --dry-run montrent d'abord les liens, et info --sizes dit la place que prend chaque chose.",
        ),
        (
            "0.66",
            "Ce que vous, ou l'administrateur de la machine, avez dit à Homebrew continue de compter. FERRO lit les mêmes fichiers brew.env, dans le même ordre : les paquets, les applications et les licences interdits sont refusés, avec qui les interdit et dans quel fichier ; les miroirs et les proxys d'une entreprise servent ; et HOMEBREW_NO_SUDO refuse ce qui demande l'administrateur. ferro brew bundle connaît aussi ce que d'autres sources ont installé, et ferro brew config montre tous ces réglages.",
        ),
        (
            "0.67",
            "Les mots que vous avez ajoutés à brew continuent de marcher. Les raccourcis faits avec brew alias restent dans les mêmes fichiers, que Homebrew retrouve s'il revient ; ferro brew alias et unalias en ajoutent et en retirent. Vos propres programmes brew-nom répondent à brew nom comme avant.",
        ),
        (
            "0.68",
            "Seulement ce qui est dangereux, si vous voulez. ferro brew upgrade --vulnerable met à jour les paquets qui ont une faille connue et laisse les autres tranquilles ; ceux dont on ne peut rien dire sont nommés. Avec --no-quit, une application est mise à jour sans être fermée.",
        ),
        (
            "0.69",
            "Lancez un outil sans penser à l'installer : ferro brew exec jq l'installe s'il n'est pas là, puis le lance. Votre terminal peut nommer le paquet qui apporte une commande introuvable, en bash, zsh et fish. Et pyenv, nodenv et rbenv trouvent les versions que FERRO a installées, comme avec Homebrew.",
        ),
        (
            "0.70",
            "Appuyez sur Tab et FERRO complète aussi les noms de paquets : ceux des catalogues pour installer, ceux de votre machine pour désinstaller, en bash, zsh et fish. Et une fois Homebrew mis de côté, Tab complète toujours les mots de brew.",
        ),
        (
            "0.71",
            "Vos autres outils continuent avec FERRO : Ansible, Salt, topgrade et oh-my-zsh appellent brew, et FERRO leur donne maintenant les réponses qu'ils attendent. Ils n'annoncent plus de changement quand rien n'a changé, et topgrade met de nouveau les applications à jour.",
        ),
        (
            "0.72",
            "Gardez une application à sa version : ferro pin visual-studio-code. Homebrew la garde aussi, et ce que vous gardiez avec Homebrew, FERRO le garde déjà. Et avec FERRO à la place de brew, Raycast peut montrer ce que ferait une installation.",
        ),
        (
            "0.73",
            "Une application sans les commandes qu'elle ajoute au terminal : ferro brew install --cask --no-binaries. Les couleurs que vous aviez choisies pour Homebrew sont suivies, et brew vulns --json répond comme Homebrew.",
        ),
        (
            "0.74",
            "Cork, Applite et WailBrew, les applications qui montrent Homebrew dans des fenêtres, continuent avec FERRO à la place de brew : sous ce nom, il dit ce qu'il fait avec les mots qu'elles suivent.",
        ),
        (
            "0.75",
            "brew update annonce les paquets et les applications qui sont nouveaux ; brew vulns, comme ferro audit --vulnerabilities, peut ne garder que les failles graves ou celles qu'une version corrige. pyinfra, Chef et Puppet continuent avec FERRO à la place de brew.",
        ),
        (
            "0.76",
            "ferro brew linkage dit si toutes les bibliothèques que chargent les programmes installés sont là, comme brew linkage, et une installation prévient quand un programme ne démarrerait pas. Sous Linux, certains programmes de Homebrew, comme Neovim, démarrent à nouveau : FERRO écrivait mal l'un de leurs chemins.",
        ),
        (
            "0.77",
            "ferro doctor nomme les programmes de Homebrew qui risquent de ne pas démarrer, faute d'une bibliothèque, et dit comment les réparer. La mise à jour d'une bibliothèque nomme les paquets qui restent tels quels et ne la trouvent plus.",
        ),
        (
            "0.78",
            "Chaque option du manuel de brew a sa réponse : elle fait ce qu'elle fait là-bas, ou FERRO dit pourquoi il ne la fait pas. brew install --debug, brew list -l, brew deps --tree --prune et d'autres n'arrêtent plus un script.",
        ),
        (
            "0.79",
            "brew doctor nomme aussi ce qui manque à un paquet installé, les liens qui ne mènent nulle part et les paquets non reliés. Un contrôle peut être demandé par son nom, et brew cleanup retire les liens cassés.",
        ),
        (
            "0.80",
            "brew home, brew source et brew docs ouvrent la bonne page dans votre navigateur. brew command dit si une commande existe, comme le demandent des scripts, et brew migrate donne son nouveau nom à un paquet renommé.",
        ),
        (
            "0.81",
            "Un nom que Homebrew n'a pas reçoit une réponse utile : la bonne orthographe, les versions qui existent, ou le paquet qui a cette commande. Deux versions d'un même outil installées ensemble ne se gênent plus.",
        ),
        (
            "0.82",
            "Quand certains des paquets demandés ne peuvent pas être installés, FERRO les nomme tous d'un coup, avec la raison de chacun, et vous donne la commande pour les autres. Les lignes d'un Brewfile qui vous sont laissées disent quoi faire.",
        ),
        (
            "0.83",
            "Une faute dans le nom d'un paquet est comprise par toutes les commandes : pour retirer, mettre à jour ou démarrer quelque chose, FERRO cherche ce que vous vouliez dire parmi ce qui est installé. Une recherche sans résultat propose le nom le plus proche.",
        ),
        (
            "0.84",
            "Vous venez de Homebrew et tapez ses commandes par habitude : ferro répond avec la ligne exacte qui fait la même chose, options comprises. ferro rm, remove et ls fonctionnent comme chez lui.",
        ),
        (
            "0.85",
            "Quand le serveur de Homebrew ne répond pas, FERRO n'attend plus plusieurs minutes : au bout de 5 secondes, il continue avec le catalogue qu'il a déjà, le dit, et les commandes suivantes n'attendent pas du tout.",
        ),
        (
            "0.86",
            "Sur un réseau qui ne répond plus (train, hôtel, pare-feu), une installation, « self update » ou « audit --vulnerabilities » renonce en une minute environ au lieu de plusieurs, et dit en quelques mots quel serveur ne répond pas.",
        ),
        (
            "0.87",
            "Un téléchargement sans cesse coupé reprend où il s'était arrêté jusqu'à être entier, tant qu'il avance. Et quand le proxy d'une entreprise ou la page de connexion d'un hôtel fait obstacle, FERRO le dit clairement, tout de suite, avec ce qu'il faut faire.",
        ),
        (
            "0.88",
            "Les applications et les scripts qui lisent ce que Homebrew dit d'un paquet reçoivent maintenant de FERRO tous les champs, avec les mêmes mots : comparés un à un avec le vrai Homebrew. FERRO répond aussi avec quoi un paquet est compilé et testé.",
        ),
        (
            "0.89",
            "Un paquet épinglé n'est plus désinstallé par erreur, un script sait quand la dernière étape d'une installation a échoué, et la commande brew fait le ménage après une désinstallation, comme Homebrew. Vérifié en faisant travailler FERRO et le vrai Homebrew tour à tour sur les mêmes 127 paquets.",
        ),
        (
            "0.90",
            "FERRO et Homebrew peuvent travailler au même moment sans rien laisser de travers. Quand Homebrew met sa propre copie à l'intérieur d'un paquet que FERRO vient d'installer, ferro doctor le dit et ferro brew cleanup l'enlève, avec ce qu'un Homebrew interrompu avait laissé. Et Homebrew ne se fie plus à ce qu'il avait retenu d'un paquet que FERRO a changé.",
        ),
        (
            "0.91",
            "FERRO prend la suite d'un Homebrew arrêté en plein travail. Un paquet laissé à moitié posé est reconnu et installé de nouveau, alors qu'il passait pour présent et pouvait ne pas démarrer ; un paquet retiré du chemin pour une mise à niveau jamais finie y revient. Vérifié en tuant le vrai Homebrew à différents moments d'une installation et d'une mise à niveau.",
        ),
        (
            "0.92",
            "Les applications et les polices sont reprises elles aussi d'un Homebrew arrêté : sans son reçu, ou avec celui de la version précédente, l'une d'elles est installée de nouveau ou enlevée, alors qu'elle passait pour présente et ne pouvait pas être retirée. Ce qu'une mise à niveau interrompue avait mis de côté est nettoyé. Vérifié avec un vrai Homebrew arrêté à différents moments.",
        ),
        (
            "0.93",
            "Appelé sous le nom brew, FERRO répond aux scripts davantage comme Homebrew : les versions de la plus ancienne à la plus récente, les dépendances de ce qui est installé dans l'ordre, le fichier d'un service pas encore démarré, les tailles et les nombres de fichiers, et des descriptions où l'on cherche quel que soit ce qui sépare les mots. 94 questions ont été posées aux deux sur la même machine ; ce qui diffère encore tient surtout à la présentation, et est connu.",
        ),
        (
            "0.94",
            "Les téléchargements de Homebrew sont nettoyés aussi : une fois FERRO à sa place, plus personne ne le faisait. ferro brew cleanup suit les règles de Homebrew, avec -s et --prune, et dit ce qu'il libère ; mettre Homebrew de côté dit quelle place prennent ses vieux téléchargements. Sous le nom brew, uninstall retire les paquets présents même quand un autre nom de la liste ne l'est pas. 122 commandes qui installent, retirent, lient ou nettoient ont été données aux deux sur deux copies de la même installation, et les fichiers restants comparés après chacune.",
        ),
        (
            "0.95",
            "Une application qui se met à jour seule est mise à jour avec les autres quand elle ne l'a pas fait : Homebrew le fait désormais par défaut, et FERRO suit la même règle. Il lit la version de l'application sur votre Mac, la compare à celle que publie Homebrew, et n'y touche pas quand rien n'est sûr ; HOMEBREW_NO_UPGRADE_AUTO_UPDATES_CASKS les laisse toutes faire. La règle a été comparée au code de Homebrew sur 48 000 versions. HOMEBREW_NO_INSTALL_UPGRADE est suivi aussi, ferro brew install met à jour une application en retard comme il le fait d'un paquet, et sous le nom brew, upgrade met à jour les paquets présents même quand un autre nom de la liste ne l'est pas.",
        ),
        (
            "0.96",
            "ferro brew info dit quand une application s'est mise à jour seule depuis son installation, et à quelle version. La règle de la 0.95 est désormais essayée sur un vrai Mac à chaque changement de ces essais : une application est vieillie, trouvée en retard, mise à jour, puis rendue plus récente et laissée telle quelle.",
        ),
        (
            "0.97",
            "Trois options de Homebrew en plus. ferro brew install --skip-link laisse les commandes d'un paquet hors du préfixe, même s'il est en conflit avec un paquet présent. ferro brew deps --graph écrit ce qui a besoin de quoi pour Graphviz : Homebrew envoie ce graphe à un site qui le dessine, FERRO ne l'envoie nulle part. ferro audit --vulnerabilities --brewfile examine les paquets que liste un Brewfile. Toutes les options que Homebrew documente pour ses commandes, 1 377 au total, ont été passées en revue : FERRO prend celles qui ont un sens pour des paquets déjà compilés, et dit pourquoi pour chacune des autres.",
        ),
        (
            "0.98",
            "FERRO dit quand un autre programme passe avant une commande que vous venez d'installer. Le terminal lance la première qu'il trouve : /usr/bin/git peut rester devant le git de Homebrew, ou le node de node devant celui de node@24. L'installation et ferro info disent laquelle se lance et comment avoir l'autre, comme Homebrew. HOMEBREW_NO_PATH_SHADOW_CHECK désactive ce contrôle.",
        ),
        (
            "0.99",
            "ferro doctor regarde si votre terminal trouve les paquets de Homebrew. Il le dit quand leur dossier n'est pas dans votre PATH, quand le système passe avant et lance ses propres commandes à la place, en les nommant, ou quand brew mène à un autre programme que celui attendu. C'est ce que regarde le doctor de Homebrew, et les noms qu'il donne à ces contrôles sont compris.",
        ),
        (
            "0.101",
            "FERRO a une fenêtre. ferro desktop installe FERRO Desktop, que la CI de FERRO a construit et signé, le range parmi vos applications et l'ouvre : ce qui est installé, ce qui peut être mis à jour, ce que l'on peut chercher, les services. Rien ne change avant que vous ayez vu le plan et accepté. Elle est en français, en anglais et en espagnol, sombre ou claire, et parle au ferro que vous avez déjà. Pour les Mac Apple silicon et pour Linux.",
        ),
        (
            "0.102",
            "FERRO prévient quand le projet d'un paquet installé est terminé. Quand ses auteurs l'ont archivé, ou quand on ne le trouve plus, ferro outdated, info, search, install, doctor et la fenêtre le disent, avec la date et ce qui le remplace quand on le sait. Ce n'est dit qu'une fois certain : vu trois jours différents, sur deux semaines. Rien n'est retiré pour autant : ce que vous avez continue de marcher.",
        ),
        (
            "0.103",
            "FERRO installe aussi depuis les autres sources de Homebrew, celles des entreprises et des projets : ferro install hashicorp/tap/vault, par son nom complet, ou par son nom court après ferro brew tap. Un programme en Ruby y décrit chaque paquet : FERRO le lit sans l'exécuter, et refuse, en montrant la ligne, ce qu'il ne sait pas suivre. Le SHA-256 est contrôlé, ferro upgrade et ferro rollback marchent comme pour les autres, et Homebrew retrouve tout comme s'il l'avait installé. Sur les 200 plus installés, FERRO sait en suivre 176 sur un Mac Apple Silicon.",
        ),
        (
            "0.104",
            "FERRO compile pour vous ce qu'aucun projet ne publie tout prêt pour votre machine : sa CI le fabrique deux fois depuis la source d'origine, ne le garde que si les deux résultats sont identiques, le signe, et l'essaie sur chaque sorte de machine avant de le proposer. Plus besoin de compilateur chez vous, et chacun peut recompiler et comparer. Ceux qui tiennent un registre peuvent faire de même : ferro reproduce --pack prépare l'archive, ferro formula binaries l'inscrit dans la formule.",
        ),
        (
            "0.105",
            "Les sources de Homebrew renomment leurs paquets, ou les laissent à Homebrew : FERRO suit maintenant ce qu'elles disent. L'ancien nom d'un paquet installe le nouveau ; pour ce qui est parti ailleurs, FERRO donne la commande pour continuer, au lieu de dire qu'il est introuvable. ferro brew install --skip-post-install laisse la fin d'une installation pour plus tard, dans une image par exemple, ferro brew --taps dit où sont les sources, et deux réglages de plus de Homebrew comptent : combien de téléchargements à la fois, et combien de nouveaux essais. La page d'installation du site montre la fenêtre de FERRO telle qu'elle est.",
        ),
        (
            "0.106",
            "Davantage de paquets des autres sources sont suivis jusqu'au bout. Ce qu'une source demande à la machine avec une condition à elle, une version de macOS ou macFUSE par exemple, est regardé avant tout téléchargement, et FERRO dit ce qui manque avec les mots de ses auteurs : sshfs, ntfs-3g et trente autres de gromgit/fuse peuvent maintenant être installés. Un paquet dont les sources sont dans Git est installé quand ses auteurs le publient compilé. De ce que l'on installe le plus depuis les autres sources, FERRO suit 94 % des formules et 99 % des applications sur un Mac Apple Silicon.",
        ),
        (
            "0.107",
            "FERRO prouve qui a fait chaque paquet de Homebrew. Pendant qu'un paquet se télécharge, FERRO demande l'attestation signée par la CI qui l'a compilé, et la vérifie sur votre machine, sans compte ni autre programme. Une fausse arrête tout avant le moindre changement, et une absente aussi, là où Homebrew en publie une pour chaque paquet. ferro info dit qui a fait un paquet, ferro brew verify le demande avant de l'installer, et un miroir apporte ces preuves aux machines sans réseau. Une règle qui exige des attestations laisse maintenant entrer les paquets de Homebrew qui en ont une.",
        ),
        (
            "0.108",
            "FERRO est plus strict avec ce qui vient d'autres sources que celle de Homebrew. Ce que leurs recettes font une fois le paquet installé ne peut changer que le paquet lui-même et ses réglages : une recette qui écrirait ailleurs, dans vos fichiers ou dans un autre paquet, est refusée avant tout téléchargement, même en passant par un lien caché dans son archive. Les commandes qu'une telle recette lance sont montrées avant votre oui. Une recette écrite pour ne jamais finir, ou pour remplir la mémoire, est refusée aussi. Des recettes sont lues plus justement : la version de macOS qu'elles demandent, les fichiers qu'elles demandent de laisser tels quels, les liens qu'elles font.",
        ),
        (
            "0.109",
            "FERRO tient mieux quand quelque chose tourne mal. Un retour en arrière après une mise à jour dit comment revenir quand l'ancienne version est encore là, et n'annule pas autre chose à la place. Quand une autre commande change vos paquets pendant que FERRO vous pose une question, il s'arrête au lieu de faire ce qui n'est plus vrai. La nouvelle version d'une application garde ce qu'elle écrit là où l'ancienne laissait ses fichiers. Relancer la commande d'installation ne met jamais un FERRO plus ancien à la place d'un plus récent, et la version d'avant reste à portée de main. Un fichier qui change sur son serveur pendant son téléchargement est repris depuis le début, et une archive faite pour remplir la mémoire, ou dont les liens mènent dehors l'un par l'autre, est refusée.",
        ),
        (
            "0.110",
            "FERRO prend la suite de Homebrew sans rien perdre. Quand il déménage vos paquets à l'emplacement habituel, les applications suivent, un déménagement interrompu se finit en relançant la même commande, et FERRO nomme ce qui reste derrière avant de commencer : les services qui s'arrêtent, les bases de données, les réglages que vous avez changés. Il nettoie aussi avec plus de soin : sur un vieux Linux, il ne retire plus les bibliothèques dont vos autres paquets ont besoin. Un paquet compilé sur votre machine revient compilé de la même façon après un retour en arrière ou depuis un instantané. Et les fichiers d'un projet que vous venez de télécharger ne peuvent plus écrire ce qu'ils veulent dans votre terminal.",
        ),
        (
            "0.111",
            "FERRO installe maintenant tout ce que liste un Brewfile, comme Homebrew. Extensions de VS Code, outils de npm, Cargo, Go et uv, greffons de kubectl, applications de l'App Store et de Flatpak : chacun est installé par son propre programme, dont la commande est montrée, et ce programme vient avec le reste quand il manque. La même commande écrit ce que vous avez, prêt pour une autre machine. Quand FERRO déménage vos paquets à l'emplacement habituel, il reprend après une interruption sans changer ce que vous aviez demandé ou épinglé, et il refuse d'abandonner un emplacement que vous avez choisi. La recherche de vulnérabilités connues lit mieux certaines corrections.",
        ),
        (
            "0.112",
            "Les applications de Homebrew sont suivies de plus près. Celle qui échoue n'empêche plus les autres d'être mises à jour ou retirées : FERRO continue, puis dit laquelle a échoué et pourquoi. Une application que Homebrew a renommée prend son nouveau nom à sa prochaine mise à jour, et l'ancien nom y mène toujours. En retirer une avec tout ce qu'elle a laissé fait maintenant tout ce que dit son éditeur, services et fichiers du système compris, et le montre d'abord. Une mise à jour ne retire plus à la fin ce que l'installateur de la nouvelle version vient de poser. Si un retrait est interrompu, la commande suivante dit ce qu'il reste à faire.",
        ),
        (
            "0.113",
            "Les retours en arrière et les mises à jour d'applications sont plus prudents. Quand FERRO annule une commande, un paquet ne revient jamais sans ce dont il a besoin, et si quelque chose échoue en route, il dit tout ce qui était déjà revenu. Une mise à jour qui a aussi donné son nouveau nom à une application s'annule comme les autres. Une mise à jour ne met jamais à la corbeille, et ne vous demande jamais de supprimer, un fichier que la nouvelle version vient d'écrire. Une application dont une autre a besoin n'est plus retirée sans un mot, d'où que vienne cette autre. Après une interruption, ou un disque plein, FERRO sait tout ce qu'il reste à faire.",
        ),
        (
            "0.114",
            "Ce que vous avez est mieux protégé. Le nettoyage ne supprime plus une version compilée ici depuis les dernières sources, ni une version dont autre chose a encore besoin. Restaurer un instantané ne retire plus une application qui a changé de nom depuis. ferro brew link --force et --overwrite sont deux options, comme dans Homebrew : la première lie ce qui ne l'est pas d'office, la seconde remplace ce qui gêne. Un fichier ou une application qui cède sa place n'est jamais perdu : il est mis de côté, et FERRO dit où. Une application épinglée à sa version peut être retirée avec --force.",
        ),
        (
            "0.115",
            "ferro brew bundle fait tout ce que dit un Brewfile. Un paquet qui n'est pas lié le devient, et ferro brew bundle check dit quand il ne l'est pas. pin: true garde la version présente au lieu de la mettre d'abord à jour. link: false installe un paquet à côté de ceux avec lesquels il est en conflit. Ce qui ne peut pas être fait n'arrête plus le reste du fichier. Le nettoyage garde ce dont autre chose dit avoir encore besoin. Les applications suivent aussi leur ligne : pin, require_sha, no_binaries ; celle qui est déjà là est reprise, et celle qui échoue n'arrête pas les autres. Un lien que vous avez fait vers une application n'est jamais remplacé sans que vous le demandiez, et le service d'un paquet disparu peut être arrêté.",
        ),
        (
            "0.116",
            "FERRO suit la recette de toutes les applications de Homebrew que macOS 26 peut avoir sur Apple silicon, sauf trois que leurs auteurs gardent derrière un formulaire, et sait toutes les retirer. Un service dont le paquet choisit lui-même le nom peut être arrêté, et continue sous son nouveau nom après une mise à jour. Ce qui vient d'autres sources est lu comme le lit Homebrew dans davantage de cas : les parties d'une version, les listes qui s'allongent, les fichiers cachés, les motifs qui ne trouvent rien. ferro brew services connaît les autres noms de ses commandes, comme unload ou reload, et stop --all laisse les services lancés par root.",
        ),
        (
            "0.117",
            "Un paquet que Homebrew a renommé sans nouvelle version ne retient plus les autres mises à jour, et on le trouve encore par tous les noms qu'il a eus. Avant de désinstaller un paquet, FERRO demande au catalogue ce dont les autres ont besoin quand leur reçu est trop ancien pour le dire. autoremove garde ce qui a servi à compiler un paquet sur la machine. ferro brew services info dit qu'un service au repos est chargé quand il l'est.",
        ),
        (
            "0.118",
            "Un téléchargement coupé pendant que le fichier change sur son serveur est repris depuis le début : deux versions d'un fichier ne sont jamais recollées. Le script d'installation donne à un Mac Apple silicon son propre FERRO même depuis un terminal traduit par Rosetta, fonctionne là où le dossier temporaire n'exécute aucun programme, et ce que root installe appartient à root. ferro quarantine termine une quarantaine arrêtée à mi-chemin, et ferro doctor dit quand un paquet peut encore être lancé. ferro rollback dit ce qui manque au lieu de remettre un paquet sans ce dont il a besoin.",
        ),
        (
            "0.119",
            "Sécurité : sous Linux, la source d'un paquet construit avec Cargo pouvait faire exécuter un programme à elle pendant le téléchargement de ses dépendances, avec le réseau ; plus rien d'elle ne s'exécute avant la fin de cette étape. ferro exec place les versions demandées avant les commandes du système, et laisse la sortie standard à la commande. Un FERRO_PROFILE mal écrit est refusé, le profil en usage ne se supprime plus depuis un autre, et ferro doctor --fix n'enlève rien pendant qu'un autre ferro installe. ferro use respecte un ferro.toml qui est un lien. FERRO est prêt pour les paquets que Homebrew s'apprête à compiler sous un chemin allongé.",
        ),
        (
            "0.120",
            "Sécurité : un registre qui a changé de clés ne peut plus être ramené à une clé retirée en cachant son dernier changement, et une formule ne peut plus maquiller les commandes montrées avant une compilation. Une adresse qui remonte hors du dépôt déclaré est dite venir d'ailleurs. ferro upgrade ne dépend plus du nom des paquets : une bibliothèque et ce qui en a besoin sont mis à jour ensemble, et quand rien ne peut convenir c'est dit tout de suite. Les archives qui contiennent un gros fichier ne sont plus refusées à tort, et une petite ne peut plus remplir le disque de dossiers. Une signature interrompue laisse le registre comme il était. ferro verify et ferro watch n'attendent plus sans fin un tube laissé dans un paquet.",
        ),
        (
            "0.121",
            "Ce qui est publié est vérifié une fois de plus en chemin : rien que la CI de FERRO n'ait signé, ni rien de plus ancien que ce qui est en ligne, n'arrive sur le site. ferro install et ferro upgrade trouvent des versions qui conviennent là où ils disaient qu'il n'y en avait pas : quand un paquet installé en retient un autre et doit lui-même être remplacé. Un registre peut recommencer la numérotation de ses changements de clés. Un paquet installé depuis longtemps peut toujours changer de version ou revenir en arrière, même si sa formule serait refusée aujourd'hui. Dans ferro ui, la fin d'un mot en cours de frappe n'accepte plus une question arrivée entre-temps. Un paquet de Homebrew compilé dans un chemin plus long ne le garde jamais sans le dire. FERRO_PROFILE peut nommer le profil que ferro profile create va créer. Un profil choisi est écrit d'un coup, et un lot hors ligne de plus de 4 Go peut être ouvert.",
        ),
    ],
    faq: Head {
        label: "FAQ",
        title: "Les questions qu'on se pose.",
        lead: "Des réponses courtes, fidèles à FERRO 0.121.",
    },
    faq_list: [
        (
            "FERRO est-il un logiciel libre ?",
            "Non. FERRO est un logiciel propriétaire : tous droits réservés. Aucun droit d'utilisation, de copie, de modification ou de distribution n'est accordé sans l'autorisation écrite de son auteur.",
        ),
        (
            "FERRO remplace-t-il Homebrew ?",
            "Il le peut. FERRO installe les paquets compilés de Homebrew, ses applications et ses polices sans Homebrew, et reprend ceux de votre machine là où ils sont. ferro brew retire met Homebrew de côté, ferro brew restore le remet. Ceux des autres sources (taps) s'installent par leur nom complet : FERRO lit leur fichier sans l'exécuter, et refuse, en disant pourquoi, ce qu'il ne sait pas suivre. Sur les Mac Intel, pour lesquels Homebrew ne compile plus de nouvelles versions, FERRO installe ses propres paquets à jour et, seulement si vous le demandez avec --last-intel, les derniers que Homebrew avait faits, qui ne reçoivent plus de correctifs. FERRO est un projet indépendant, sans lien avec Homebrew.",
        ),
        (
            "Sur quels systèmes fonctionne-t-il ?",
            "macOS et Linux, sur Intel (x86_64) et ARM (Apple Silicon, ARM64). Windows n'est pas prévu.",
        ),
        (
            "Faut-il les droits root ?",
            "Jamais. Tout vit dans ~/.ferro, avec vos droits ; les services tournent pour votre utilisateur.",
        ),
        (
            "Comment savoir que j'ai le bon fichier ?",
            "Chaque artefact a un SHA-256 dans sa formule, les téléchargements se font en HTTPS uniquement, et un registre peut être signé en Ed25519 : un fichier modifié, une ancienne copie ou une signature expirée sont refusés.",
        ),
        (
            "Et si une installation échoue en cours de route ?",
            "Chaque installation est une transaction : en cas d'échec, ce qui a été fait est défait et la version précédente remise en place. Toute opération peut être annulée plus tard avec ferro rollback.",
        ),
        (
            "Puis-je ajouter mes propres paquets ?",
            "Oui : ferro formula new écrit une formule à compléter, ferro formula check --run la vérifie et l'essaie, et un dossier, un dépôt Git ou une archive de formules devient un registre avec ferro tap add ; ferro tap sign le signe.",
        ),
        (
            "Les compilations depuis les sources sont-elles sûres ?",
            "Leurs commandes sont montrées et doivent être acceptées ; elles tournent isolées, sans réseau et sans écrire hors de leur dossier, et ne lisent que les programmes du système et leurs chaînes d'outils : rien de votre dossier personnel. Là où une compilation ne peut pas être isolée, rien n'est compilé sans votre accord.",
        ),
    ],
    cta_title: "Forgez votre environnement.",
    cta_text: "Un gestionnaire de paquets moderne, entièrement en Rust, avec une philosophie axée sur la performance, la sécurité, la simplicité et la reproductibilité.",
    top: "Retour en haut de la page",

    footer_about: "FERRO est un gestionnaire de paquets pour macOS et Linux, entièrement écrit en Rust. Rapide, fiable, sécurisé, natif.",
    footer_cols: [
        "Produit",
        "Moteur",
        "Ressources",
        "Commandes",
        "Construit avec",
        "Légal",
        "Application",
        "Du même auteur",
    ],
    footer_project: [
        "Installer FERRO",
        "Guide d'utilisation",
        "Démo interactive",
        "Où en est FERRO",
    ],
    footer_script: "Script d'installation",
    footer_built: "Ce site est écrit uniquement en Rust, avec le framework Paquets et sa famille de crates. Sa démo interactive est dessinée avec egui.",
    footer_legal: "Mentions légales et confidentialité",
    footer_sitemap: "Plan du site",
    footer_privacy: "Aucun cookie, aucun traceur",
    footer_app: [
        "Ajoutez ce site à votre écran d'accueil : il s'ouvre dans sa propre fenêtre, comme une application.",
        "Fonctionne hors ligne après une première visite.",
    ],
    footer_install: "Installer l'application",
    footer_install_how: [
        (
            "iPhone et iPad",
            "Dans Safari, touchez Partager, puis « Sur l'écran d'accueil ».",
        ),
        (
            "Android",
            "Dans Chrome, ouvrez le menu ⋮, puis « Installer l'application ».",
        ),
        (
            "Ordinateur",
            "Dans Chrome ou Edge, cliquez sur l'icône d'installation dans la barre d'adresse.",
        ),
    ],
    footer_languages: "Langues",
    footer_rights: "Tous droits réservés.",
    footer_disclaimer: "FERRO est un projet indépendant, sans lien avec Homebrew. Les noms et marques cités appartiennent à leurs propriétaires.",
    footer_made: "Forgé en Rust",
    footer_signature: "Conçu et développé par",

    legal_title: "Mentions légales et confidentialité",
    legal_lead: "Qui publie ce site, où il est hébergé et ce que deviennent vos données : rien n'est collecté.",
    legal: [
        Legal {
            title: "Éditeur",
            text: "Ce site est publié par Maxime Nathan Lestage, auteur du projet FERRO.",
        },
        Legal {
            title: "Hébergement",
            text: "Le site et les binaires de FERRO sont servis, sous forme de fichiers statiques, par GitHub Pages (GitHub, Inc., 88 Colin P. Kelly Jr. Street, San Francisco, CA 94107, États-Unis) ; une copie du script d'installation et des binaires est servie par Cloudflare R2 (Cloudflare, Inc., San Francisco, États-Unis).",
        },
        Legal {
            title: "Données personnelles",
            text: "Ce site n'utilise ni cookie, ni traceur, ni mesure d'audience, et ne comporte ni formulaire ni compte. Il ne charge rien depuis des serveurs tiers. Comme pour tout site web, les hébergeurs peuvent traiter des données techniques, telles que les adresses IP, dans leurs journaux pour délivrer les pages. Quand le site tourne sur son propre serveur et non en fichiers statiques, chaque téléchargement de FERRO est compté : quelle archive, par le script d'installation ou par ferro self update, et quand ; aucune adresse ni aucun identifiant n'est gardé.",
        },
        Legal {
            title: "Stockage hors ligne",
            text: "Pour fonctionner hors ligne et être installable, le site garde une copie de ses pages sur votre appareil (un service worker et son cache). Il retient aussi, jusqu'à la fermeture de l'onglet, que l'animation d'ouverture a été jouée. Rien ne quitte votre appareil. Vous pouvez supprimer cette copie à tout moment en effaçant les données du site dans votre navigateur.",
        },
        Legal {
            title: "Propriété intellectuelle",
            text: "Les textes, l'identité visuelle et le code de ce site appartiennent à leur auteur. FERRO est un projet indépendant, sans lien avec Homebrew ; les noms et marques cités appartiennent à leurs propriétaires.",
        },
        Legal {
            title: "Licence",
            text: "Tous droits réservés. Le code de FERRO et de ce site ne peut être ni copié, ni modifié, ni réutilisé sans l'autorisation écrite de son auteur. Les composants tiers gardent leur propre licence.",
        },
        Legal {
            title: "État du projet",
            text: "FERRO est en cours de développement. Ce site décrit FERRO tel qu'il est aujourd'hui ; ses fonctionnalités peuvent changer dans les prochaines versions.",
        },
    ],
    back_home: "Retour à l'accueil",

    nf_title: "Cette page n'a pas encore été forgée.",
    nf_text: "L'adresse que vous avez suivie n'existe pas, ou n'existe plus.",
    offline_title: "Vous êtes hors ligne.",
    offline_text: "Cette page n'est pas encore gardée sur votre appareil. Vérifiez votre connexion, puis réessayez. Les pages que vous avez déjà ouvertes restent lisibles.",
    offline_retry: "Réessayer",
    pick_language: "Choisissez votre langue",
};

pub const ES: Texts = Texts {
    meta_title: "FERRO — El gestor de paquetes nativo de Rust",
    meta_description: "FERRO es un gestor de paquetes moderno para macOS y Linux, escrito íntegramente en Rust: instalaciones rápidas, resolución inteligente de dependencias, entornos reproducibles y seguridad desde el diseño.",
    skip: "Ir al contenido",
    brand_aria: "FERRO, inicio",
    nav_aria: "Navegación principal",
    menu: "Menú",
    lang_aria: "Idioma",
    nav: [
        "Funciones",
        "Comandos",
        "Seguridad",
        "Catálogo",
        "Arquitectura",
    ],
    nav_demo: "Demo",
    status: concat!(
        "Versión 0.121 · ",
        env!("CATALOG_COUNT"),
        " paquetes, y los de Homebrew"
    ),
    loader: "Calentando la forja",

    hero_eyebrow: "El gestor de paquetes nativo de Rust",
    tagline: "Forja tu entorno.",
    motto: ["Rápido.", "Fiable.", "Seguro.", "Nativo."],
    hero_lead: "Instala, actualiza y gestiona tus herramientas, aplicaciones, bibliotecas y servicios directamente desde la terminal. Un motor nativo, 100 % Rust, para macOS y Linux.",
    cta_explore: "Descubrir FERRO",
    scroll: "Desplazar",
    term_title: "terminal — ferro",
    term_replay: "Repetir",
    preview: "Vista previa de la interfaz, a modo de ilustración",

    vision: Head {
        label: "Visión",
        title: "Un gestor de paquetes pensado para desarrolladores.",
        lead: "FERRO es un gestor de paquetes moderno, desarrollado íntegramente en Rust, que simplifica la instalación, la gestión, la actualización y la eliminación de software en macOS y Linux.",
    },
    vision_more: "Inspirado en las funciones y la sencillez de Homebrew, FERRO va más allá donde importa: cada operación es una transacción que se puede deshacer, los registros están firmados, las compilaciones desde el código fuente están aisladas y un entorno entero se puede describir en un archivo y reproducir en otra parte. Cualquier desarrollador obtiene sus herramientas en segundos, sin gestionar a mano descargas, rutas, versiones, dependencias ni compilaciones.",
    pillars: [
        (
            "Rápido",
            "Primero los binarios precompilados, los artefactos verificados en caché, las descargas interrumpidas reanudadas: tus herramientas listas en segundos.",
        ),
        (
            "Fiable",
            "Un resolutor que elige versiones coherentes, transacciones que se deshacen si fallan, un historial y una vuelta atrás para cada operación.",
        ),
        (
            "Seguro",
            "SHA-256 para cada artefacto, firmas Ed25519 para los registros, compilaciones aisladas y auditoría de lo instalado.",
        ),
        (
            "Nativo",
            "Un solo motor escrito en Rust. Sin Python, Ruby ni Node.js para ejecutarlo.",
        ),
    ],
    stats: [
        "comandos",
        "crates de Rust",
        "paquetes oficiales",
        "Rust",
        "entorno Python, Ruby o Node.js",
    ],
    features: Head {
        label: "Funciones",
        title: "Todo lo que un gestor de paquetes debe hacer.",
        lead: "Herramientas, aplicaciones, bibliotecas y servicios: una sola línea de comandos para todo.",
    },
    feature_list: [
        (
            "Instalar y desinstalar",
            "Añade o quita software con un comando. Descargas, rutas y enlaces se gestionan por ti.",
        ),
        (
            "Dependencias automáticas",
            "Las dependencias se resuelven e instalan primero; las que ya nada necesita se pueden quitar.",
        ),
        (
            "Actualizaciones globales o puntuales",
            "Actualiza todo de una vez o paquete a paquete, tras ver lo que está desactualizado.",
        ),
        (
            "Búsqueda en el catálogo",
            "Busca por nombre, descripción o categoría, y lee la ficha de un paquete antes de instalarlo.",
        ),
        (
            "Gestión de versiones",
            "Fija una versión, libérala después y exige versiones en las fórmulas (openssl >= 3).",
        ),
        (
            "Binarios o código fuente",
            "Binarios precompilados verificados cuando existen; si no, una compilación aislada, mostrada antes de ejecutarse.",
        ),
        (
            "Gestión de servicios",
            "Inicia, detén y reinicia servicios en segundo plano, mediante systemd o launchd, para tu usuario.",
        ),
        (
            "Caché",
            "Los artefactos verificados se guardan y se vuelven a comprobar antes de reutilizarse; las descargas interrumpidas se reanudan.",
        ),
        (
            "Detección de conflictos",
            "Los conflictos de versiones se encuentran y explican antes de escribir nada en el disco.",
        ),
        (
            "Limpieza",
            "Restos, dependencias inútiles y archivos en caché se eliminan cuando lo pidas.",
        ),
        (
            "Registros",
            "Registro oficial y registros comunitarios, privados o locales, firmados con Ed25519, cada uno con su política de confianza.",
        ),
        (
            "Auditoría",
            "Cada archivo instalado se compara con su SHA-256 registrado, y cada paquete dice de dónde viene.",
        ),
    ],
    commands: Head {
        label: "Comandos",
        title: "Dieciocho comandos esenciales, un solo vocabulario.",
        lead: "Una línea de comandos sencilla, legible y moderna. Elige un comando para verlo en acción.",
    },
    command_list: [
        "Instalar un programa",
        "Eliminar un programa",
        "Actualizar los registros y los paquetes",
        "Actualizar el software instalado",
        "Buscar un programa",
        "Mostrar la información de un paquete",
        "Listar los paquetes instalados",
        "Identificar las versiones obsoletas",
        "Diagnosticar problemas",
        "Limpiar los archivos antiguos",
        "Eliminar las dependencias sin usar",
        "Fijar una versión",
        "Liberar una versión",
        "Gestionar los servicios",
        "Añadir o gestionar registros",
        "Configurar FERRO",
        "Mostrar el historial de operaciones",
        "Volver a un estado anterior si es posible",
    ],
    commands_aria: "Comandos de FERRO",
    catalog: Head {
        label: "Catálogo",
        title: concat!(
            env!("CATALOG_COUNT"),
            " paquetes, verificados en cuatro plataformas."
        ),
        lead: "El catálogo oficial, integrado en ferro y renovado con ferro update: cada artefacto comprobado con su SHA-256, cada paquete instalado y ejecutado por la CI en macOS y Linux, Intel y ARM.",
    },
    catalog_search: "Buscar un paquete…",
    catalog_descriptions: &[
        (
            "actionlint",
            "Un verificador estático de los archivos de workflows (Actions)",
        ),
        (
            "age",
            "Una herramienta de cifrado de archivos sencilla, moderna y segura",
        ),
        (
            "asdf",
            "Gestionar las versiones de muchas herramientas y lenguajes con extensiones",
        ),
        (
            "ast-grep",
            "Buscar, revisar y reescribir código según su estructura",
        ),
        (
            "atuin",
            "Un historial de la shell mágico, sincronizado y con búsqueda",
        ),
        ("azcopy", "Copiar datos hacia y desde Azure Storage"),
        (
            "bat",
            "Un clon de cat con resaltado de sintaxis e integración con Git",
        ),
        (
            "biome",
            "Un formateador y analizador de código (linter) rápido para JavaScript, TypeScript, JSON y CSS",
        ),
        (
            "bottom",
            "Un monitor gráfico de procesos y del sistema, en la terminal",
        ),
        (
            "buf",
            "Un conjunto de herramientas para analizar, formatear y generar código a partir de Protocol Buffers",
        ),
        (
            "bun",
            "Un entorno de ejecución de JavaScript rápido, con empaquetador, ejecutor de pruebas y gestor de paquetes",
        ),
        ("caddy", "Un servidor web rápido con HTTPS automático"),
        (
            "ccache",
            "Una caché de compilación, para recompilar más rápido el C y el C++",
        ),
        (
            "chezmoi",
            "Gestiona tus archivos de configuración (dotfiles) en varias máquinas, de forma segura",
        ),
        ("cloudflared", "El cliente de Cloudflare Tunnel"),
        (
            "cmake",
            "Un generador de sistemas de compilación multiplataforma, con CTest y CPack",
        ),
        (
            "colima",
            "Motores de contenedores en macOS y Linux, casi sin configuración",
        ),
        ("cosign", "Firma y verifica contenedores y otros artefactos"),
        (
            "croc",
            "Envía archivos entre dos ordenadores, de forma fácil y segura",
        ),
        (
            "delta",
            "Un paginador con resaltado de sintaxis para git, diff y grep",
        ),
        (
            "deno",
            "Un entorno de ejecución moderno para JavaScript y TypeScript",
        ),
        (
            "difftastic",
            "Una herramienta de diff estructural que entiende la sintaxis",
        ),
        (
            "direnv",
            "Carga y descarga variables de entorno según la carpeta actual",
        ),
        ("dive", "Explora las capas de una imagen de Docker"),
        (
            "docker",
            "El cliente de Docker: construir y ejecutar contenedores con un motor Docker",
        ),
        (
            "docker-buildx",
            "Construir imágenes de contenedores con BuildKit, para varias plataformas",
        ),
        (
            "docker-compose",
            "Definir y ejecutar aplicaciones hechas de varios contenedores",
        ),
        (
            "doctl",
            "La herramienta de línea de comandos de DigitalOcean",
        ),
        (
            "dotnet",
            "El SDK de .NET para C# y F#, con soporte a largo plazo",
        ),
        (
            "dprint",
            "Una plataforma de formateo de código configurable y ampliable con plugins",
        ),
        (
            "dua-cli",
            "Muestra el uso del disco y borra los datos que sobran, rápidamente",
        ),
        (
            "duf",
            "El uso y el espacio libre de los discos, con una salida más clara",
        ),
        (
            "dust",
            "Una versión más intuitiva de du, para ver qué ocupa espacio",
        ),
        ("eza", "Un sustituto moderno de ls"),
        ("fd", "Una alternativa sencilla, rápida y cómoda a find"),
        ("flyctl", "La herramienta de línea de comandos de Fly.io"),
        (
            "fnm",
            "Un gestor de versiones de Node.js, sencillo y rápido",
        ),
        ("fzf", "Un buscador difuso para la línea de comandos"),
        (
            "gh",
            "El sitio de los repositorios de código desde la línea de comandos: solicitudes de fusión, incidencias, versiones publicadas",
        ),
        (
            "git-cliff",
            "Un generador de registros de cambios para Git, muy personalizable",
        ),
        (
            "git-lfs",
            "Una extensión de Git para versionar los archivos grandes",
        ),
        (
            "gitleaks",
            "Encuentra secretos en repositorios Git y archivos",
        ),
        ("gitui", "Una interfaz rapidísima para Git, en la terminal"),
        (
            "glab",
            "GitLab en la línea de comandos: solicitudes de fusión, incidencias y pipelines",
        ),
        (
            "glow",
            "Muestra Markdown en la línea de comandos, con estilo",
        ),
        ("go", "El lenguaje Go: compilador y herramientas"),
        (
            "golangci-lint",
            "Un ejecutor rápido de analizadores de código (linters) para Go",
        ),
        (
            "goreleaser",
            "Compila, empaqueta y publica versiones, de forma sencilla",
        ),
        (
            "grype",
            "Un escáner de vulnerabilidades para imágenes de contenedores y sistemas de archivos",
        ),
        ("gum", "Una herramienta para scripts de shell vistosos"),
        ("helm", "El gestor de paquetes de Kubernetes"),
        ("herdr", "Un multiplexor de terminal para agentes de código"),
        ("hexyl", "Un visor hexadecimal para la línea de comandos"),
        (
            "hyperfine",
            "Una herramienta de medición de rendimiento en la línea de comandos",
        ),
        (
            "jaq",
            "Un clon de jq centrado en la corrección, la velocidad y la sencillez",
        ),
        (
            "jj",
            "Un sistema de control de versiones compatible con Git, sencillo y potente",
        ),
        ("jq", "Un procesador de JSON en la línea de comandos"),
        (
            "just",
            "Una forma práctica de guardar y ejecutar los comandos de un proyecto",
        ),
        (
            "k6",
            "Una herramienta de pruebas de carga, programable en JavaScript",
        ),
        (
            "k9s",
            "Una interfaz de terminal para gestionar clústeres de Kubernetes",
        ),
        (
            "kubeconform",
            "Un validador rápido de manifiestos de Kubernetes",
        ),
        (
            "kubectl",
            "La herramienta de línea de comandos de Kubernetes, para hablar con cualquier clúster",
        ),
        (
            "kustomize",
            "Adaptar manifiestos de Kubernetes sin plantillas",
        ),
        (
            "lazydocker",
            "Una interfaz sencilla para Docker y Docker Compose, en la terminal",
        ),
        ("lazygit", "Una interfaz sencilla para git, en la terminal"),
        ("lf", "Un gestor de archivos en la terminal"),
        (
            "lima",
            "Máquinas virtuales Linux, con archivos compartidos y redirección de puertos automáticos",
        ),
        (
            "lsd",
            "El comando ls de nueva generación, con colores e iconos",
        ),
        ("mdbook", "Crea libros a partir de archivos Markdown"),
        (
            "micro",
            "Un editor de texto moderno e intuitivo, en la terminal",
        ),
        (
            "miller",
            "Como awk, sed, cut, join y sort, para CSV, TSV y JSON",
        ),
        (
            "mise",
            "Herramientas de desarrollo, variables de entorno y tareas, en una sola herramienta",
        ),
        (
            "mkcert",
            "Crear certificados de desarrollo en los que confía la máquina, sin configuración",
        ),
        ("moor", "Un paginador cómodo de usar, pensado para personas"),
        (
            "neovim",
            "Un editor de texto basado en Vim, centrado en la extensibilidad y la facilidad de uso",
        ),
        (
            "ninja",
            "Un pequeño sistema de compilación pensado para la velocidad",
        ),
        (
            "node",
            "El entorno de ejecución de JavaScript Node.js, con npm y npx",
        ),
        (
            "nushell",
            "Un nuevo tipo de shell, basado en datos estructurados",
        ),
        (
            "oha",
            "Un generador de carga HTTP con interfaz en la terminal",
        ),
        (
            "openjdk",
            "El kit de desarrollo de Java (Eclipse Temurin), con soporte a largo plazo",
        ),
        (
            "opentofu",
            "Declara y aprovisiona infraestructura en la nube como código",
        ),
        (
            "oras",
            "Guardar y obtener cualquier artefacto en los registros de contenedores",
        ),
        (
            "ouch",
            "Compresión y descompresión sin complicaciones, en la terminal",
        ),
        ("ov", "Un paginador para la terminal, con muchas funciones"),
        ("pandoc", "Un conversor universal de documentos"),
        ("pastel", "Genera, analiza, convierte y manipula colores"),
        (
            "pnpm",
            "Un gestor de paquetes de JavaScript rápido y que ahorra espacio en disco",
        ),
        (
            "powershell",
            "Una shell y un lenguaje de scripts construidos sobre .NET",
        ),
        ("procs", "Un sustituto moderno de ps"),
        ("protoc", "El compilador de Protocol Buffers"),
        (
            "python",
            "El lenguaje Python, en su última versión, con pip",
        ),
        ("python3.12", "El lenguaje Python, versión 3.12, con pip"),
        ("python3.13", "El lenguaje Python, versión 3.13, con pip"),
        ("python3.14", "El lenguaje Python, versión 3.14, con pip"),
        ("python3.15", "El lenguaje Python, versión 3.15, con pip"),
        (
            "rclone",
            "Sincroniza archivos y carpetas con el almacenamiento en la nube",
        ),
        (
            "ripgrep",
            "Busca recursivamente un patrón (regex) en carpetas",
        ),
        (
            "rtk",
            "Acortar la salida de los comandos antes de que la lea un agente de código",
        ),
        (
            "ruff",
            "Un analizador de código (linter) y formateador de Python extremadamente rápido",
        ),
        (
            "rustup",
            "El instalador de las herramientas de Rust, con rustc y cargo",
        ),
        (
            "rythme",
            "Un lenguaje de programación sencillo, con ayuda en todas partes",
        ),
        (
            "sccache",
            "Una caché de compilación compartida, como ccache",
        ),
        ("sd", "Un comando intuitivo para buscar y reemplazar"),
        (
            "shellcheck",
            "Una herramienta de análisis estático para scripts de shell",
        ),
        ("shfmt", "Un formateador de scripts de shell"),
        (
            "sops",
            "Una herramienta sencilla y flexible para gestionar secretos",
        ),
        (
            "starship",
            "El indicador de línea de comandos (prompt) mínimo, rápido y personalizable para cualquier shell",
        ),
        (
            "step",
            "Un conjunto de herramientas para trabajar con una infraestructura de clave pública",
        ),
        (
            "stylua",
            "Un formateador de código Lua con un estilo definido",
        ),
        (
            "syft",
            "Genera una lista de materiales de software (SBOM) a partir de imágenes de contenedores y sistemas de archivos",
        ),
        ("tailspin", "Un resaltador de archivos de registro (logs)"),
        (
            "task",
            "Un ejecutor de tareas, una alternativa más sencilla a Make",
        ),
        (
            "tealdeer",
            "Páginas de manual simplificadas, escritas por la comunidad (tldr)",
        ),
        (
            "television",
            "Un buscador difuso rápido y personalizable, para la terminal",
        ),
        (
            "tmux",
            "Un multiplexor de terminal: varias terminales en una, que siguen abiertas",
        ),
        (
            "tokei",
            "Cuenta las líneas de código de un proyecto, rápidamente",
        ),
        (
            "tree",
            "Muestra el contenido de las carpetas en forma de árbol",
        ),
        (
            "tree-sitter",
            "Generar y probar analizadores sintácticos para lenguajes de programación",
        ),
        (
            "trivy",
            "Encuentra vulnerabilidades, errores de configuración y secretos en contenedores y código",
        ),
        ("typos", "Un corrector ortográfico para el código fuente"),
        (
            "typst",
            "Un sistema de composición tipográfica basado en marcado, potente y fácil de aprender",
        ),
        (
            "uv",
            "Un gestor de paquetes y proyectos de Python extremadamente rápido",
        ),
        (
            "vale",
            "Un corrector de estilo para textos, que entiende la sintaxis",
        ),
        (
            "wasmtime",
            "Un entorno de ejecución rápido y seguro para WebAssembly",
        ),
        ("watchexec", "Ejecuta un comando cuando cambian archivos"),
        (
            "xh",
            "Una herramienta sencilla y rápida para enviar peticiones HTTP",
        ),
        ("yazi", "Un gestor de archivos rápido, en la terminal"),
        (
            "yq",
            "Un procesador portátil de YAML, JSON y XML en la línea de comandos",
        ),
        ("yt-dlp", "Descargar el audio y el vídeo de miles de sitios"),
        (
            "zellij",
            "Un espacio de trabajo y multiplexor para la terminal",
        ),
        (
            "zola",
            "Un generador de sitios estáticos rápido, en un único binario",
        ),
        (
            "zoxide",
            "Un comando cd más listo, que aprende tus costumbres",
        ),
    ],
    catalog_packages: "paquetes",
    catalog_empty: "Ningún paquete coincide: prueba con otra palabra.",
    catalog_commands: "Comandos:",
    catalog_license: "Licencia:",
    catalog_built: "Compilado desde el código fuente en",
    demo: Head {
        label: "Demo interactiva",
        title: "Prueba FERRO sin instalar nada.",
        lead: "Un FERRO simulado, directamente en tu navegador: recorre un catálogo, instala paquetes, inicia servicios y mira el comando detrás de cada acción.",
    },
    demo_points: [
        "Una interfaz gráfica dibujada con egui, en Rust y WebAssembly",
        "Cada acción muestra su comando ferro",
        "No se instala nada: es una simulación",
    ],
    demo_cta: "Abrir la demo",
    demo_page_title: "FERRO — Demo interactiva",
    demo_loading: "Encendiendo la forja…",
    demo_failed: "Esta demo necesita WebGL, que este navegador no ofrece. El resto del sitio funciona sin él.",
    install: Head {
        label: "Instalación inteligente",
        title: "Un comando, varias formas de instalar.",
        lead: "FERRO prefiere los binarios precompilados cuando están disponibles y verificados, para acelerar las instalaciones, y compila desde el código fuente cuando hace falta.",
    },
    sources: [
        (
            "Binarios precompilados",
            "Publicados por los proyectos, verificados con SHA-256, instalados.",
        ),
        (
            "Compilación desde el código fuente",
            "Cargo, Make, CMake o Meson, aislada, tras mostrar los comandos.",
        ),
        (
            "Archivos comprimidos",
            "tar.gz, tar.xz, zip, paquetes de crates.io y ejecutables sueltos.",
        ),
        (
            "Archivos de fórmula",
            "Instala directamente desde un archivo .toml propio.",
        ),
        (
            "Registros",
            "Git, archivo comprimido o carpeta local, firmados o no.",
        ),
    ],
    steps: ["Resolver", "Descargar", "Verificar", "Instalar"],
    get_title: "Obtener FERRO",
    get_note: "Sin Rust, sin Cargo, sin root: el script descarga el binario de tu máquina (macOS o Linux, x86_64 o ARM64), comprueba su SHA-256 y lo pone en ~/.ferro/bin. Después, ferro self update actualiza FERRO, firmado por su CI. FERRO es software propietario.",
    get: Get {
        nav: "Instalar",
        cta: "Instalar FERRO",
        hero_note: "Un comando, desde este sitio · macOS y Linux, x86_64 y ARM64 · sin Rust, sin Cargo, sin root",
        copy: "Copiar",
        copied: "Copiado",
        title: "Instalar FERRO",
        lead: "Un comando en una terminal: el script viene de este sitio, descarga desde él el binario de tu máquina, lo comprueba y lo pone en tu carpeta personal.",
        steps: [
            (
                "Ejecuta el script de instalación",
                "En una terminal, en macOS o Linux. La dirección es la de este sitio: FERRO se instala por su propio canal.",
            ),
            (
                "Pon ferro en tu PATH",
                "Una vez, en ~/.profile (o ~/.bashrc, ~/.zshrc), y abre una terminal nueva.",
            ),
            (
                "Comprueba, e instala un primer paquete",
                "ferro doctor comprueba la instalación; después ferro install ripgrep, por ejemplo.",
            ),
        ],
        window_title: "¿Prefiere una ventana?",
        window: "Con FERRO ya instalado, ferro desktop instala su ventana, FERRO Desktop, la pone entre sus aplicaciones y la abre. Antes se comprueban su SHA-256 y la firma de la CI de FERRO. Muestra lo que está instalado, lo que se puede actualizar, una búsqueda y los servicios, y enseña el plan antes de cualquier cambio. Para los Mac con Apple silicon y para Linux; ferro desktop --remove la quita, y los paquetes se quedan.",
        window_picture: "FERRO Desktop: una búsqueda de «video», con los paquetes de FERRO y de Homebrew y un botón Instalar para cada uno.",
        script_title: "Lo que hace el script",
        script: [
            "Detecta tu sistema (macOS o Linux) y tu procesador (x86_64 o ARM64).",
            "Descarga el binario de FERRO correspondiente desde este sitio (/dl).",
            "Comprueba su SHA-256, y que funciona en tu máquina; si no, se detiene sin cambiar nada.",
            "Lo pone en ~/.ferro/bin: nada en otro lugar, sin root, sin sudo.",
        ],
        platforms_title: "O a mano",
        platforms_lead: "Los mismos binarios, construidos y probados por la CI: descarga el de tu máquina, compruébalo con shasum -a 256 -c, extráelo y pon ferro en una carpeta de tu PATH.",
        platforms: [
            "macOS · Apple Silicon",
            "macOS · Intel",
            "Linux · x86_64",
            "Linux · ARM64",
        ],
        archive: "Archivo",
        update_title: "Actualizar",
        update: "ferro self update instala el FERRO más reciente tras comprobar su SHA-256 y que la CI de FERRO lo firmó; el binario anterior se conserva. Volver a ejecutar el script también funciona. Tus paquetes y ajustes se conservan; ferro version dice cuál tienes.",
        uninstall_title: "Desinstalar",
        uninstall: "Detén los servicios que iniciaste (ferro services list) y borra ~/.ferro, con todo lo que FERRO instaló, y la línea del PATH.",
        elsewhere: "Si esta dirección no responde, el mismo script también está en:",
        requirements: "Hacen falta curl, tar y una terminal. FERRO es software propietario.",
    },
    guide: Guide {
        nav: "Guía",
        title: "Usar FERRO",
        lead: "Todo lo que hace FERRO, tarea por tarea: qué escribir y qué pasa. Cada comando se puede copiar; ferro help <comando> cuenta el resto.",
        contents: "Índice",
        sections: [
            (
                "Primeros pasos",
                "Una vez instalado FERRO, comprueba la instalación, busca un paquete, lee lo que se sabe de él, instálalo y úsalo: su comando está en tu PATH al momento. ferro list muestra lo que está instalado.",
            ),
            (
                "Buscar un paquete",
                "ferro search recorre todos los registros: primero los nombres, luego las categorías, luego las descripciones; sin palabras, lista todos los paquetes. ferro info da la descripción, la licencia, las plataformas, las dependencias y el artefacto de tu máquina con su SHA-256.",
            ),
            (
                "Instalar",
                "Nombra uno o varios paquetes: sus dependencias se instalan primero, cada una solo una vez, y cada artefacto se comprueba por SHA-256 antes de poner nada en su sitio. Se puede pedir una versión (deno@2 es cualquier 2.x.y), un registro (community/tool) o un archivo de fórmula. --dry-run muestra el plan sin cambiar nada. Si una instalación falla, no queda nada.",
            ),
            (
                "Los paquetes de Homebrew",
                "Un nombre que los registros de FERRO no tienen se busca en el catálogo de Homebrew: ferro install wget lo instala con todo lo que necesita, sin Homebrew ni Ruby. El catálogo solo se usa si la firma de Homebrew es auténtica, y cada paquete solo si su SHA-256 es el publicado. ferro brew install --cask instala aplicaciones y fuentes, donde Homebrew las pone; el instalador de un fabricante solo se ejecuta si lo aceptas.",
            ),
            (
                "Tomar el relevo de Homebrew",
                "En una máquina que tiene Homebrew, no hay que reinstalar nada. ferro brew status muestra sus paquetes y lo que FERRO hace con cada uno; ferro upgrade los actualiza con los demás, y ferro brew services lista los que funcionan en segundo plano. ferro brew bundle dump escribe todo lo que tienes en un Brewfile, con las extensiones de VS Code y las herramientas de npm, Cargo, Go o uv; ferro brew bundle instala lo que lista un archivo así, por ejemplo en otra máquina. ferro brew tap añade una fuente distinta de las de Homebrew. Cuando quieras, ferro brew retire aparta Homebrew, sin borrar nada, y el comando brew llama a FERRO: tus scripts siguen funcionando. ferro brew restore lo devuelve.",
            ),
            (
                "Eliminar",
                "ferro uninstall quita los enlaces, los archivos y la entrada en la base de datos de un paquete; un paquete que otro necesita se conserva, salvo con --force. ferro autoremove quita después las dependencias que ya nada necesita; --dry-run las muestra antes.",
            ),
            (
                "Mantenerse al día",
                "ferro update refresca el catálogo oficial, firmado por la CI de FERRO, y los registros que añadiste; dice qué ha cambiado: versiones nuevas, versiones retiradas, claves nuevas. ferro outdated lista lo que tiene una versión más nueva; ferro upgrade actualiza todo, o los paquetes nombrados, y vuelve a la versión anterior si una actualización falla. ferro outdated nombra también lo que va a desaparecer, por qué y hasta cuándo; FERRO no quita nada por sí mismo. ferro list --released da el día en que se publicaron las versiones instaladas, cuando se conoce. ferro pin fija un paquete en su versión, ferro unpin lo libera.",
            ),
            (
                "Compilar desde el código fuente",
                "Cuando un paquete no tiene binario para tu máquina, o con --build-from-source, FERRO lo compila: muestra los comandos y pregunta antes (--yes acepta). La compilación está aislada, sin red salvo para descargar sus dependencias de Cargo, solo escribe en su propia carpeta y solo lee el sistema y sus cadenas de herramientas. Donde el sistema no puede aislarla, no se compila nada sin tu permiso (build.sandbox). ferro reproduce compila un paquete dos veces, en otra carpeta, en otro momento y con otro número de tareas, y compara los resultados archivo por archivo, y después el instalado; una diferencia se explica cuando se puede demostrar.",
            ),
            (
                "Varias versiones a la vez",
                "Un paquete tiene una versión activa y puede conservar otras al lado, con sus comandos llamados <comando>@<versión>. --side-by-side instala una sin tocar la activa; ferro versions las lista, ferro switch las intercambia, ferro uninstall <nombre>@<versión> quita una conservada.",
            ),
            (
                "Una versión por directorio",
                "ferro use go@1.26 elige la versión de un paquete para el directorio donde estás y los que contiene: la escribe en el ferro.toml del directorio (para versionarlo con el proyecto) y la instala si no lo está. Añade el hook del shell una vez (ferro activate, una línea en el archivo de tu shell) y los comandos siguen al cambiar de directorio, sin nada entre el shell y el comando. ferro use --global elige la versión usada en todas las demás partes, ferro install instala lo que pide un proyecto recién clonado, ferro current muestra las versiones en uso aquí, y ferro exec ejecuta un comando con ellas donde no hay hook (un script, un trabajo de CI).",
            ),
            (
                "Historial y deshacer",
                "Cada operación queda registrada. ferro history las lista; ferro rollback deshace la última (una instalación se quita, una actualización vuelve a la versión anterior, una eliminación se reinstala), --transaction deshace una concreta y --dry-run la muestra antes. Con los paquetes de Homebrew, deshace la última orden entera, con lo que trajo o quitó; lo que no puede volver se dice antes.",
            ),
            (
                "Reproducir un entorno",
                "ferro bundle export escribe tus paquetes, sus versiones exactas, sus registros y sus paquetes fijados en Ferrofile.toml; ferro bundle import reproduce exactamente eso en otra máquina o en una CI, o nada; diff compara, sync --prune alinea. Un entorno guardado es un bundle con nombre: ferro profile save y luego ferro profile use; sin nombre, use toma el Ferrofile.toml del proyecto en el que estás. ferro bundle pack escribe un bundle portable, artefactos incluidos: ferro bundle import lo instala sin red.",
            ),
            (
                "Instantáneas y recuperación",
                "ferro snapshot create anota todo el entorno: paquetes en su versión, registros y claves, paquetes fijados, servicios activos, la máquina. ferro snapshot restore lo restablece exactamente, o no cambia nada, y vuelve a iniciar sus servicios; --file restaura una tomada en otra máquina, export la escribe en TOML o JSON. ferro rollback <paquete> deshace la última operación de un paquete, ferro rollback --all todas las del último comando. ferro clean calcula lo que se puede borrar antes de borrar nada, y luego pregunta. Los paquetes y aplicaciones de Homebrew forman parte de ella: cada uno vuelve a la misma versión, o se queda como está con el motivo.",
            ),
            (
                "Perfiles aislados",
                "ferro profile create research crea un entorno completo aparte: sus paquetes y versiones, ajustes, registros, política y servicios; solo se comparte la caché de artefactos verificados. ferro profile switch research lo usa a partir de ahora, ferro --profile production ejecuta un comando en otro perfil; pon ~/.ferro/active/bin en tu PATH para seguir el perfil en uso. ferro profile list los muestra, delete borra uno con todo lo que instaló.",
            ),
            (
                "Políticas",
                "ferro policy apply equipo.toml escribe las reglas de un entorno o de un equipo: registros y paquetes permitidos o prohibidos, versiones, incluidas las preliminares, registros firmados y atestaciones exigidos, procesadores y sistemas, compilaciones, servicios y su refuerzo. Se comprueban antes de cada instalación, actualización, restauración o vuelta atrás; ferro policy test lista los paquetes instalados que incumplen alguna, y un rechazo siempre dice qué regla lo rechazó. Para toda una máquina, un administrador pone el mismo archivo en /etc/ferro/policy.toml. Para muchas máquinas, lo lleva un registro firmado: ferro policy follow empresa.",
            ),
            (
                "Otros registros",
                "Un registro es una carpeta de fórmulas: un repositorio Git, un archivo comprimido o una carpeta de tu máquina. ferro tap add añade uno; con --key, FERRO solo lo acepta firmado por esa clave, y rechaza una versión más antigua o caducada. ferro tap policy puede prohibirle compilar desde el código fuente o limitar los servidores de sus artefactos. Si dos registros tienen el mismo paquete, elige con registro/paquete. Un registro puede retirar una versión que resulta defectuosa o peligrosa: FERRO se niega entonces a instalarla, y dice a quienes la tienen por qué y qué comando ejecutar; lo que está instalado sigue funcionando. Si otro registro también ofrece el paquete, FERRO no lo toma en silencio: da el comando que lo elige.",
            ),
            (
                "Publicar un registro",
                "ferro formula new escribe una fórmula para completar; con la versión en el nombre del archivo, las anteriores quedan junto a la nueva. ferro formula check mi-registro --run dice si el registro se puede publicar: descarga lo que cada fórmula ofrece para las cuatro plataformas, comprueba su SHA-256, sus comandos y su procesador, y después la instala aparte y ejecuta sus comandos de prueba, sin red, sin ver nada tuyo, 60 segundos como máximo. ferro formula bump lleva la carpeta a las últimas versiones y conserva las anteriores; con --run solo escribe lo que supera sus pruebas. ferro tap sign firma el conjunto, de nuevo tras cada cambio; ferro tap withdraw retira una versión, con el motivo y la que conviene tomar en su lugar. Instalar un paquete no ejecuta ninguno de sus comandos de prueba.",
            ),
            (
                "Servicios",
                "Un paquete cuya fórmula tiene un servicio puede ejecutarse en segundo plano, confiado al gestor de servicios de tu usuario (systemd o launchd, nunca como root): ferro services start lo inicia ahora y en cada inicio de sesión, stop lo detiene y lo da de baja. El gestor lo confina: lee lo que tu usuario puede leer, salvo claves y credenciales, y solo escribe en su carpeta y en su archivo de registro.",
            ),
            (
                "Comprobar",
                "ferro doctor comprueba el sistema, las carpetas, la base de datos, el PATH, los registros y los paquetes instalados. ferro audit compara los archivos instalados con lo que se instaló; --deep también con el artefacto de su registro, comprobado de nuevo; --vulnerabilities enumera las vulnerabilidades conocidas de lo instalado, paquetes de Homebrew incluidos, y dice lo que no se pudo comprobar: pregunta al servicio público OSV por los proyectos, nunca sin que se le pida. ferro info dice de dónde viene un paquete: su registro, su clave de firma y, cuando su proyecto la publica, su atestación de compilación verificada. ferro sbom escribe lo instalado como lista de materiales de software, SPDX o CycloneDX, para un cliente, un auditor o un escáner: versiones, licencias, direcciones, SHA-256, dependencias, sin tu nombre ni el de tu máquina.",
            ),
            (
                "Demostrar y poner en cuarentena",
                "ferro verify demuestra el estado de cada paquete: cada archivo frente a su SHA-256, los que faltan o sobran, comandos, dependencias, confianza, con lo esperado y lo encontrado; --deep compara con el artefacto del registro y vuelve a verificar la atestación. ferro quarantine impide que un paquete modificado se ejecute: sus comandos fuera del PATH, sus archivos no ejecutables, su servicio detenido, un informe del incidente escrito; inspect mira primero, restore lo devuelve todo, reinstalarlo pone fin a la cuarentena. ferro watch avisa de un cambio así en el momento; --quarantine actúa en el acto.",
            ),
            (
                "Entender y reparar",
                "ferro why dice por qué está instalado un paquete: pedido o dependencia, la cadena que lo trajo, qué lo necesita y qué rompería quitarlo; --tree dibuja lo que necesita, --reverse lo que lo necesita. ferro graph dibuja todo lo instalado, los paquetes de FERRO y los de Homebrew, con lo compartido, lo que falta o lo que va a desaparecer; --format lo escribe para Graphviz o Mermaid, --upgrade dice qué cambia una actualización para los demás. --explain describe una instalación, una actualización o una eliminación antes de que ocurra, con la razón de cada paso, sin hacer nada. ferro doctor --fix aplica las correcciones que propone el diagnóstico, tras mostrarlas, y nunca borra un archivo que FERRO no instaló. ferro conflict encuentra y explica los conflictos entre comandos, dependencias, versiones fijadas y registros; ferro env muestra las variables que FERRO da a tu shell, y por qué.",
            ),
            (
                "Ajustes",
                "ferro config list muestra cada ajuste y su valor; ferro config set cambia uno, ferro config reset los restablece todos. Entre ellos: download.parallel (paquetes preparados a la vez), cache.max_size_mb, build.sandbox, security.require_signatures, security.attestations (check, required u off), services.hardening.",
            ),
            (
                "En la terminal",
                "ferro ui es una interfaz interactiva: lo que se puede actualizar, lo que está instalado, una búsqueda y los servicios, con los paquetes de Homebrew junto a los de FERRO. Unas pocas teclas instalan, actualizan y desinstalan; lo que va a cambiar se muestra antes, con la misma orden para escribir. ferro desktop hace lo mismo en una ventana. ferro completions escribe el autocompletado de bash, zsh, fish, elvish o PowerShell. Cada comando acepta --json para los scripts, -q para decir menos y -v para decir lo que hace.",
            ),
            (
                "Escribir una fórmula",
                "Una fórmula es un archivo TOML que describe un paquete: sus versiones, sus binarios por plataforma con su SHA-256, o cómo compilarlo. ferro formula new escribe una para rellenar, ferro formula digest da el SHA-256 de un artefacto, ferro formula check la valida y ferro install ./tool.toml instala a partir de ella.",
            ),
            (
                "Limpiar",
                "ferro cleanup quita lo que dejaron operaciones interrumpidas y los artefactos en caché que ya nada necesita (ni un paquete instalado ni un deshacer reciente); --dry-run muestra lo que se iría y el espacio liberado. ferro cache info da el tamaño de la caché. ferro self update actualiza el propio FERRO, una vez comprobada su firma.",
            ),
        ],
        more: "Cada comando, cada opción y cada formato, en detalle: ferro help, y ferro help <comando>.",
    },
    resolver: Head {
        label: "Dependencias",
        title: "Un motor que resuelve todo el árbol.",
        lead: "FERRO construye el grafo de dependencias, lo ordena y garantiza una instalación coherente.",
    },
    resolver_list: [
        "Identifica las dependencias automáticamente",
        "Instala las dependencias que faltan",
        "Detecta los conflictos de versiones",
        "Evita las instalaciones redundantes",
        "Localiza las dependencias sin usar",
        "Gestiona las dependencias circulares",
        "Resuelve los árboles de dependencias",
        "Garantiza una instalación coherente",
    ],
    resolver_aria: "Un grafo de dependencias en resolución",
    formula: Head {
        label: "Fórmulas",
        title: "Una receta para cada paquete.",
        lead: "Cada paquete se describe con una fórmula. Escribe las tuyas y distribuye tu software mediante registros públicos o privados.",
    },
    formula_fields: [
        "Nombre",
        "Versión",
        "Descripción",
        "Sitio web",
        "Licencia",
        "Plataformas",
        "Binarios por plataforma",
        "SHA-256 de cada artefacto",
        "Dependencias y versiones",
        "Código fuente",
        "Sistema de compilación",
        "Comandos",
        "Servicio",
        "Pruebas",
    ],
    formula_note: "La fórmula real de Go, tal como está en el registro oficial (un binario mostrado de cuatro).",
    taps: Head {
        label: "Registros",
        title: "Conéctate a cualquier fuente de paquetes.",
        lead: "Un sistema de registros extensible, sincronizado en un índice local rápido.",
    },
    tap_list: [
        "Registro oficial, integrado en ferro y renovado entre versiones",
        "Registros comunitarios",
        "Registros privados",
        "Carpetas locales",
        "Repositorios Git y archivos comprimidos",
        "Firmas Ed25519, comprobadas en cada lectura",
        "Protección contra retrocesos y firmas caducadas",
        "Política de confianza: compilaciones, servidores",
        "Cambio de clave",
    ],
    security: Head {
        label: "Seguridad",
        title: "La seguridad es un componente central.",
        lead: "Desde la fuente hasta tu disco, cada paso se verifica y se registra.",
    },
    security_list: [
        "SHA-256 de cada artefacto, comprobado de nuevo al salir de la caché",
        "Registros firmados con Ed25519",
        "Protección contra archivos comprimidos maliciosos",
        "Solo HTTPS, sin credenciales en las direcciones",
        "Sin setuid, sin archivos modificables por todos",
        "Comandos de compilación mostrados y aceptados antes de ejecutarse",
        "Compilaciones aisladas: sin red ni escrituras fuera (bubblewrap, sandbox-exec)",
        "Auditoría de los archivos instalados (ferro audit)",
        "Historial de cada operación",
        "Transacciones deshechas si fallan",
        "Políticas de confianza por registro",
    ],
    verified: "Integridad verificada",
    limits_title: "Lo que FERRO no garantiza",
    limits: [
        "Una compilación aislada lee los programas del sistema y sus cadenas de herramientas, nada más: pero una carpeta de tu PATH es legible con todo lo que contiene.",
        "Un registro añadido sin clave es tan fiable como su autor y su servidor.",
        "Si se roban juntas tantas claves de un registro como su umbral, el ladrón puede anunciar claves propias: guárdalas por separado.",
        "La auditoría profunda también compara los archivos con el registro: pero nada que se ejecute en una cuenta comprometida es fiable, FERRO incluido.",
        "Un servicio lee lo que tu usuario puede leer, salvo claves y credenciales: solo escribe en su propia carpeta.",
    ],
    services: Head {
        label: "Servicios",
        title: "Tus servicios, a un comando de distancia.",
        lead: "Un gestor sencillo para iniciar, detener y vigilar servicios.",
    },
    service_states: ["en marcha", "detenido"],
    services_note: "En macOS FERRO escribe un agente de launchd, en Linux una unidad de systemd, solo para tu usuario: el servicio arranca al iniciar sesión, se reinicia como dice la fórmula y escribe su archivo de registro en ~/.ferro/logs.",
    performance: Head {
        label: "Caché y rendimiento",
        title: "Pensado para evitar trabajo inútil.",
        lead: "Lo que ya está no se vuelve a descargar, y lo descargado se comprueba otra vez antes de usarse. Medido con 24 paquetes oficiales (237 MB) en un contenedor en la nube: de 22,7 a 28,8 s uno tras otro, de 14,5 a 17,1 s de cuatro en cuatro (0.17). En una comparación posterior: de 10,7 a 13,5 s con 0.18 donde 0.17 tarda de 12,7 a 15,9 s, y de 7,2 a 7,7 s desde la caché en lugar de 9,2 a 9,8 s.",
    },
    performance_list: [
        "Caché de artefactos verificados",
        "Reutilización tras una nueva comprobación SHA-256",
        "Descargas reanudables",
        "Reintentos con tiempo límite",
        "Índice oficial integrado en el binario",
        "Compilaciones en paralelo",
        "Crates descargados una vez, comprobados en cada compilación",
        "Una caché de tamaño limitado (cache.max_size_mb)",
        "Descarga y extracción en paralelo, 4 a la vez por defecto",
    ],
    downloads: "Descargado, verificado, en caché",
    bundle: Head {
        label: "Entornos reproducibles",
        title: "Todo tu entorno, en otra máquina.",
        lead: "Exporta la lista de tu software instalado, con sus versiones y sus ajustes compatibles, y recrea ese entorno en otro ordenador.",
    },
    bundle_list: [
        (
            "Exportar",
            "Escribe tus paquetes instalados y sus versiones en un archivo.",
        ),
        ("Importar", "Recrea el mismo entorno en otra máquina."),
        (
            "Sincronizar",
            "Mantén ambos entornos alineados con el tiempo.",
        ),
    ],
    versions: Head {
        label: "Versiones por directorio",
        title: "La versión correcta, en cada directorio.",
        lead: "Di una vez qué versión de una herramienta usa un proyecto: FERRO la escribe en el ferro.toml del proyecto, la instala si hace falta, y tu shell cambia al cambiar de directorio. Nada se interpone entre el shell y el comando.",
    },
    versions_list: [
        "ferro use go@1.26 elige la versión para un directorio y los que contiene, y la instala si hace falta",
        "Una línea en tu shell, una vez (bash, zsh o fish): los comandos siguen al cambiar de directorio",
        "ferro.toml se versiona con el proyecto: ferro install da sus versiones a un clon recién hecho",
        "En todas las demás partes, la versión activa: ferro use --global la cambia",
        "Una actualización conserva las versiones que tus proyectos aún piden",
    ],
    versions_note: "El hook se ejecuta antes de cada prompt y solo lee archivos y enlaces: menos de un milisegundo más que lanzar un proceso, medido. Un comando arranca luego exactamente igual de rápido que sin FERRO. Un ferro.toml no instala nada ni ejecuta nada por sí mismo; sin el hook, ferro exec ejecuta un comando con las versiones del directorio.",
    architecture: Head {
        label: "Arquitectura",
        title: "100 % Rust, crate a crate.",
        lead: concat!(
            env!("CRATE_COUNT"),
            " crates, cada uno con una sola función: el binario, el motor, el resolutor, el instalador, el motor de compilación, la seguridad, los servicios, la interfaz en la terminal…"
        ),
    },
    module_roles: [
        "Línea de comandos: argumentos, salida, JSON",
        "El motor: planes, operaciones, registros",
        "Elección de versiones: requisitos, conflictos",
        "Instalación y eliminación transaccionales",
        "Descargas HTTPS: tiempos, reintentos, reanudación",
        "Encontrar fórmulas: registro oficial y registros añadidos",
        "Leer y comprobar fórmulas",
        "Compilaciones desde el código fuente, aisladas",
        "Artefactos verificados, guardados por SHA-256",
        "SHA-256, Ed25519, política de direcciones",
        "Servicios: systemd y launchd",
        "Carpetas y ajustes",
        "El estado local, en SQLite",
        "Lo que depende del sistema",
    ],
    ecosystem: Head {
        label: "Estado",
        title: "FERRO toma el relevo de Homebrew, se recupera, demuestra lo que instaló, lo vigila, funciona sin conexión y se actualiza, firmado.",
        lead: concat!(
            "Versión 0.121: toda la especificación está realizada, del instalador a la interfaz en la terminal, con ",
            env!("CATALOG_COUNT"),
            " paquetes oficiales mantenidos al día por la CI, binarios de FERRO firmados por su CI y ferro self update, la vigilancia, los conflictos explicados y bundles que se instalan sin conexión, este sitio, un trabajo de rendimiento medido, dos fases de seguridad adicionales, perfiles, versiones elegidas por directorio y una instalación sin Cargo. Lo que FERRO aún no puede garantizar se dice más abajo."
        ),
    },
    product_roles: [
        concat!(
            env!("COMMAND_COUNT"),
            " comandos, salida en texto o JSON, autocompletado para cinco shells"
        ),
        concat!(
            env!("CATALOG_COUNT"),
            " paquetes oficiales, registros comunitarios, firmados o no"
        ),
        "Fórmulas FFM, escritas y comprobadas con ferro formula",
        "Cargo, Make, CMake, Meson, aislados",
        "SHA-256, Ed25519, auditoría, políticas de confianza",
        "Exportar, importar, comparar y sincronizar un entorno",
        "ferro ui: actualizaciones, paquetes, búsqueda y servicios",
    ],
    roadmap_title: "Las últimas fases",
    roadmap: [
        (
            "11 · Catálogo",
            "Hecho",
            concat!(
                env!("CATALOG_COUNT"),
                " paquetes oficiales, cada uno verificado e instalado por la CI en cuatro plataformas, llevado cada semana a su última versión."
            ),
        ),
        (
            "12 · Sitio v2",
            "Hecho",
            "Este sitio, fiel a FERRO tal como es: catálogo, preguntas, historial, límites.",
        ),
        (
            "13 · Rendimiento",
            "Hecho",
            "Descargas de cuatro en cuatro, extracción anticipada en varios hilos, una caché de tamaño limitado. Cada tiempo medido.",
        ),
        (
            "14 · Seguridad",
            "Hecho",
            "Las compilaciones ya no ven tu carpeta personal, registros firmados por varias claves, procedencia del código fuente, claves delegadas.",
        ),
        (
            "15 · Entornos guardados",
            "Hecho",
            "Entornos guardados con un nombre o por proyecto, varias versiones de un paquete a la vez.",
        ),
        (
            "16 · Instalación",
            "Hecho",
            "Un comando, sin Rust ni Cargo: binarios construidos y probados por la CI, comprobados por SHA-256.",
        ),
        (
            "17 · Límites levantados",
            "Hecho",
            "Compilaciones que solo leen lo necesario, atestaciones de compilación, delegaciones con varias claves, auditoría profunda, servicios reforzados.",
        ),
        (
            "18 · Instalar, a la vista",
            "Hecho",
            "Un botón Instalar en cada página, el comando del propio sitio listo para copiar, una página propia.",
        ),
        (
            "19 · Guía de uso",
            "Hecho",
            "Cada tarea, paso a paso, con sus comandos para copiar, en tres idiomas.",
        ),
        (
            "20 · FERRO firmado",
            "Hecho",
            "Cada binario firmado por la CI con Sigstore; ferro self update solo instala lo que firmó la CI de FERRO.",
        ),
        (
            "21 · Catálogo",
            "Hecho",
            "92 paquetes, cada uno instalado y ejecutado en cuatro plataformas, llevados cada semana a su última versión por la CI.",
        ),
        (
            "23 · Inteligencia",
            "Hecho",
            "doctor mira alrededor de FERRO y propone correcciones; why explica cada paquete; --explain cuenta cada paso antes de que ocurra.",
        ),
        (
            "24 · Recuperación",
            "Hecho",
            "Instantáneas de todo el entorno, deshacer por paquete o por comando, limpieza que calcula lo que se borrará antes de borrar nada.",
        ),
        (
            "26 · Integridad",
            "Hecho",
            "verify demuestra el estado de cada paquete, esperado y encontrado; la cuarentena impide que uno modificado se ejecute.",
        ),
        (
            "25 y 27 · Perfiles y políticas",
            "Hecho",
            "Perfiles aislados, cada uno un entorno completo; políticas en un archivo, comprobadas antes de cada operación.",
        ),
        (
            "28 · Por directorio",
            "Hecho",
            "ferro use elige la versión de un paquete para un directorio; con el hook del shell, los comandos siguen al cambiar de directorio.",
        ),
        (
            "22 · Segundo espejo",
            "Hecho",
            "El script y los binarios firmados también en Cloudflare R2: instalar y actualizar funcionan aunque el sitio no responda.",
        ),
        (
            "29 · Vigilancia",
            "Hecho",
            "ferro watch avisa en el momento de un archivo instalado modificado, desaparecido o añadido; --quarantine actúa en el acto.",
        ),
        (
            "30 · Entorno",
            "Hecho",
            "ferro env muestra las variables que FERRO da a una shell y por qué, las escribe y las compara.",
        ),
        (
            "31 · Sin conexión",
            "Hecho",
            "ferro bundle pack: fórmulas, artefactos y atestaciones en un archivo que se instala sin red.",
        ),
        (
            "32 · Conflictos",
            "Hecho",
            "ferro conflict encuentra y explica los conflictos entre comandos, dependencias, versiones fijadas y registros.",
        ),
        (
            "33 · Homebrew",
            "Hecho",
            "Los paquetes, aplicaciones y fuentes de Homebrew con todo lo que necesitan, y el relevo de un Homebrew ya presente, sin reinstalar nada.",
        ),
        (
            "34 · Mac de verdad",
            "Hecho",
            "Probado junto a un Homebrew real en Mac Intel y Apple silicon; una operación cortada por un apagón (probado en Linux) deja el estado anterior o el nuevo, entero.",
        ),
        (
            "35 · Vulnerabilidades",
            "Hecho",
            "ferro audit --vulnerabilities enumera las conocidas de lo instalado, paquetes de Homebrew incluidos, y dice lo que no pudo comprobar.",
        ),
        (
            "36 · Grafo",
            "Hecho",
            "ferro graph muestra qué necesita qué, lo que va a desaparecer y lo que una actualización cambia para los demás.",
        ),
        (
            "37 · Archivos compartidos",
            "Hecho",
            "El mismo paquete en dos perfiles ocupa su sitio una sola vez, en un disco que lo permita (APFS, Btrfs, XFS).",
        ),
        (
            "38 · Compilaciones comparadas",
            "Hecho",
            "ferro reproduce compila un paquete dos veces, compara cada archivo y luego lo compara con el instalado.",
        ),
        (
            "39 · SBOM",
            "Hecho",
            "ferro sbom escribe lo instalado en SPDX o CycloneDX, para las herramientas que los leen.",
        ),
        (
            "40 · Registros",
            "Hecho",
            "Un registro se comprueba con un comando antes de publicarlo, y puede retirar una versión que resulta peligrosa. Varios responsables que deban estar de acuerdo llegarán con el segundo.",
        ),
        (
            "41 · Salud de los paquetes",
            "Hecho",
            "Lo que Homebrew declara obsoleto o desactiva se dice antes de instalar y después, con el último día y lo que lo sustituye. ferro info da la última versión publicada por el proyecto de un paquete, y su día; ferro list --released, el día de lo que está instalado. Desde la 0.102, también se señalan aquellos cuyo proyecto está archivado o ya no se encuentra, una vez que es seguro.",
        ),
        (
            "42 · FERRO Desktop",
            "Hecho",
            "Una ventana para FERRO, instalada por ferro desktop y firmada por su CI: lo que está instalado, lo que se puede actualizar, lo que se puede buscar, los servicios, y el plan antes de cualquier cambio. Habla con el ferro que usted tiene.",
        ),
        (
            "43 · Reglas centrales",
            "Hecho",
            "Las mismas reglas para muchas máquinas: un archivo para toda la máquina, o un registro firmado que se sigue una vez y las trae. Ninguna suaviza a la otra, y un rechazo dice cuál rechaza.",
        ),
    ],
    platforms: Head {
        label: "Plataformas",
        title: "macOS y Linux primero.",
        lead: "FERRO empieza donde los desarrolladores trabajan cada día.",
    },
    platform_list: [
        (
            "macOS",
            "Compatible",
            "Intel y Apple Silicon; servicios mediante launchd.",
        ),
        (
            "Linux",
            "Compatible",
            "x86_64 y ARM64; servicios mediante systemd.",
        ),
        (
            "Windows",
            "No previsto",
            "FERRO está hecho para macOS y Linux.",
        ),
    ],
    history: Head {
        label: "Historial",
        title: "Una versión tras otra, una función cada vez.",
        lead: "Lo que aportó cada versión de FERRO. Nada que elegir: el script de instalación instala siempre la última.",
    },
    history_list: [
        (
            "0.1",
            "Instalar, desinstalar, listar, mostrar información; SHA-256, extracción segura, transacciones, SQLite, doctor.",
        ),
        (
            "0.2",
            "search, outdated, upgrade, pin, autoremove, cleanup, cache.",
        ),
        (
            "0.3",
            "Registros: tap con Git, archivos comprimidos y carpetas; update.",
        ),
        ("0.4", "Una instantánea de cada operación, y rollback."),
        (
            "0.5",
            "El resolutor: requisitos de versión, conflictos explicados.",
        ),
        (
            "0.6",
            "Compilación desde el código fuente: Cargo, Make, CMake, Meson, mostrada y aceptada.",
        ),
        ("0.7", "Registros firmados con Ed25519; claves."),
        (
            "0.8",
            "Procedencia, ferro audit, dependencias auditadas en la CI.",
        ),
        (
            "0.9",
            "Compilaciones aisladas: bubblewrap en Linux, sandbox-exec en macOS.",
        ),
        (
            "0.10",
            "Políticas de confianza por registro; cambio de clave.",
        ),
        ("0.11", "Bundles: export, import, diff, sync."),
        (
            "0.12",
            "Autocompletado para cinco shells; formula new, check, digest.",
        ),
        ("0.13", "Servicios, mediante systemd y launchd."),
        ("0.14", "ferro ui, la interfaz en la terminal."),
        ("0.15", "El catálogo crece: 11 paquetes."),
        ("0.16", "26 paquetes oficiales."),
        ("0.17", "Artefactos descargados varios a la vez."),
        (
            "0.18",
            "Paquetes extraídos por adelantado; extracción y cálculo de huellas más rápidos.",
        ),
        (
            "0.19",
            "Una caché de tamaño limitado, sale primero lo menos usado.",
        ),
        ("0.20", "Las compilaciones ya no ven tu carpeta personal."),
        (
            "0.21",
            "Registros de confianza con varias claves y un umbral.",
        ),
        (
            "0.22",
            "Procedencia del código fuente, comparada con el repositorio declarado.",
        ),
        (
            "0.23",
            "Claves delegadas: paquetes firmados por otra clave, por sí sola.",
        ),
        ("0.24", "Entornos guardados, con un nombre o por proyecto."),
        (
            "0.25",
            "Varias versiones de un paquete a la vez; la hoja de ruta de entonces está completa.",
        ),
        (
            "0.26",
            "Instalación sin Cargo: un comando, binarios comprobados por SHA-256.",
        ),
        (
            "0.27",
            "Las compilaciones solo leen el sistema y sus cadenas de herramientas; aislamiento exigido por defecto.",
        ),
        (
            "0.28",
            "Las versiones a la vez también se compilan desde el código fuente.",
        ),
        (
            "0.29",
            "Delegaciones con varias claves, que delegan más allá; rotación de claves anunciada por el registro.",
        ),
        (
            "0.30",
            "Atestaciones de compilación verificadas sin conexión, ligadas al repositorio declarado.",
        ),
        (
            "0.31",
            "Auditoría profunda frente al registro, servicios reforzados por su gestor, licencias del sitio auditadas.",
        ),
        (
            "0.32",
            "FERRO se explica: doctor mira a su alrededor y repara, why, --explain.",
        ),
        (
            "0.33",
            "Instantáneas de todo el entorno, deshacer por paquete o por comando, limpieza que calcula primero.",
        ),
        (
            "0.34",
            "verify demuestra el estado de cada paquete; la cuarentena impide que uno modificado se ejecute.",
        ),
        (
            "0.35",
            "Perfiles aislados, cada uno un entorno completo; políticas en un archivo, comprobadas antes de cada operación.",
        ),
        (
            "0.36",
            "Versiones por directorio: ferro use escribe ferro.toml, el hook del shell hace que los comandos sigan, una actualización conserva las versiones en uso.",
        ),
        (
            "0.37",
            "Binarios de FERRO firmados por su CI y ferro self update; 92 paquetes, mantenidos al día cada semana por la CI (ferro formula bump).",
        ),
        (
            "0.38",
            "ferro watch, ferro env, ferro conflict y bundles portables que se instalan sin red (ferro bundle pack).",
        ),
        (
            "0.39",
            "Los paquetes de Homebrew: instalados sin Homebrew ni Ruby, desde su catálogo firmado; ferro brew toma el relevo de un Homebrew ya presente, y sabe devolverlo.",
        ),
        (
            "0.40",
            "Probado en Macs reales, Intel y Apple silicon, junto a un Homebrew real que comprobó el resultado; tras un corte de corriente (probado en Linux), el estado anterior o el nuevo, entero; 124 paquetes, entre ellos Node.js, CMake y kubectl, tomados de sus editores.",
        ),
        (
            "0.40.1",
            "Una corrección de seguridad para los registros firmados: una clave a la que se confían ciertos paquetes ya no puede publicar otros. Actualiza FERRO si usas un registro que delega paquetes.",
        ),
        (
            "0.44",
            "Saber qué está instalado: las vulnerabilidades conocidas (ferro audit --vulnerabilities), el grafo de dependencias (ferro graph), un inventario SBOM (ferro sbom), y paquetes compilados dos veces y comparados (ferro reproduce). El catálogo oficial se renueva con ferro update, y los perfiles comparten el espacio de sus paquetes cuando el disco lo permite.",
        ),
        (
            "0.45",
            "Registros: ferro formula check dice si uno se puede publicar, y prueba sus paquetes aislados; una versión peligrosa se puede retirar, y quienes la tienen saben qué comando ejecutar; ferro formula bump actualiza una carpeta entera.",
        ),
        (
            "0.46",
            "Los paquetes que van a desaparecer: lo que Homebrew declara obsoleto, desactiva o deja de publicar lo dicen info, search, install, outdated, upgrade, update y doctor.",
        ),
        (
            "0.47",
            "La última versión de cada proyecto: ferro info la da con su día, para los paquetes de un registro que ha preguntado a sus proyectos. ferro formula bump --health les pregunta, y dice a quien cuida del registro cuáles están archivados, se han movido o ya no se encuentran.",
        ),
        (
            "0.48",
            "El día de lo que está instalado: ferro list --released ordena los paquetes por el día en que se publicó su versión, del más antiguo al más reciente. Dice cuándo, no si un proyecto está atendido: una herramienta terminada no tiene por qué cambiar. Homebrew no publica ese día: sus paquetes solo se cuentan.",
        ),
        (
            "0.49",
            "Ctrl+C detiene una instalación con limpieza: el paquete que se está colocando se termina, los demás no se empiezan, lo descargado vuelve a servir, y FERRO dice qué está hecho y qué no. Las descargas simultáneas dicen cada una por dónde van. ferro ui ya no impide que otras órdenes instalen. Para las aplicaciones de Homebrew, cada orden ejecutada como administrador se muestra antes.",
        ),
        (
            "0.50",
            "ferro ui empieza por lo que se puede actualizar, y muestra los paquetes y las aplicaciones de Homebrew junto a los de FERRO. Antes de cualquier cambio muestra qué se instala, se sustituye o se quita, cada advertencia y la misma orden para la terminal; lo que se mostró es lo que se hace. Las descargas se siguen mientras llegan, Esc detiene entre dos paquetes, y el final dice qué se hizo y qué no. Lo que necesita al administrador no se hace ahí: se da la orden que hay que escribir. Un bundle compartido ya no decide de qué registro vienen sus paquetes: FERRO lo comprueba. ferro uninstall homebrew/cask/docker quita la aplicación, no el paquete del mismo nombre.",
        ),
        (
            "0.51",
            "ferro policy cumple lo que promete: cada orden que instala, cambia de versión, añade o arranca algo consulta las reglas, también para los paquetes y servicios de Homebrew, y una regla significa lo mismo para todos. deny = [\"node\"] cubre también node@22; allow_needed deja entrar lo que necesita un paquete permitido. Una política que no se puede leer rechaza lo que se le habría preguntado, dice en qué línea, y no detiene nada más. ferro policy test mira todo lo que hay, y dice lo que no pudo juzgar. ferro upgrade deja aparte lo que la política rechaza y actualiza el resto; y una versión guardada al lado solo se pone en uso si es la anunciada. Las políticas ya escritas se vuelven un poco más estrictas: ejecute ferro policy test una vez después de actualizar.",
        ),
        (
            "0.52",
            "Lo que Homebrew instaló de otra fuente que su propio catálogo ya no se confunde con el paquete del mismo nombre de ese catálogo: info, install, upgrade, audit y las demás dicen de dónde viene, y lo dejan tal cual. ferro outdated y ferro ui dicen cuándo esa fuente tiene una versión más reciente, leída como texto en su repositorio público; todavía es Homebrew quien la instala. FERRO lo busca como mucho una vez al día, y ferro config set homebrew.taps off lo desactiva. Cada semana, un segundo lector, escrito en Rythme, comprueba lo que FERRO lee de los 200 más instalados.",
        ),
        (
            "0.53",
            "Una sola política para toda una máquina: las reglas que un administrador pone en /etc/ferro/policy.toml valen para cada cuenta, cada perfil y cada carpeta de FERRO. Se suman a las de cada entorno, y ninguna suaviza la otra. Un rechazo dice cuál de las dos rechaza, y a quién dirigirse. Si un archivo nuevo no se puede leer, sigue en vigor el último que se pudo leer. Una carpeta puesta a mano con el nombre official, homebrew o file ya no pasa por una fuente de FERRO.",
        ),
        (
            "0.54",
            "Las reglas de una empresa, sin herramienta para poner archivos: un registro firmado lleva la política, cada persona la sigue una vez con ferro policy follow, y vale para todos sus perfiles. ferro update toma las reglas nuevas y dice qué ha cambiado; ninguna otra orden las busca. Una red ausente, un registro desaparecido, caducado o firmado por otra persona: las reglas que están ahí se quedan. ferro uninstall comprueba todos los nombres antes de quitar nada.",
        ),
        (
            "0.55",
            "Lo que necesitará una aplicación gráfica: la sesión de ferro ui, con su plan antes de cualquier cambio, ya puede servir a otro programa, que solo intercambia datos con FERRO. Ese programa no puede pedir ni una orden, ni un administrador, ni un archivo, y las políticas valen también ahí. Todavía no hay ventana. En ferro ui, una aplicación que solo un administrador puede quitar se señala antes del sí. SQLite y los demás componentes están al día.",
        ),
        (
            "0.56",
            "Tomar el relevo de Homebrew, más lejos: FERRO guarda, con cada paquete de Homebrew instalado, lo que el catálogo firmado decía de esa versión. Volver a ponerlo, terminarlo, comprobarlo o iniciar su servicio funciona incluso cuando Homebrew ha pasado a la siguiente, ha retirado el paquete o no responde. Un paquete que solo Ruby puede terminar se rechaza antes de instalarse, y las listas dicen de dónde viene cada uno.",
        ),
        (
            "0.57",
            "Una copia propia: ferro mirror create pone en un disco o un servidor los paquetes, las aplicaciones, los catálogos y el propio FERRO, para los sistemas que elija. Una máquina nueva se instala a partir de ella sin ninguna red, o cuando los servidores de Homebrew ya no responden. Nada se cree porque esté ahí: firmas, huellas y reglas se comprueban igual que desde la red.",
        ),
        (
            "0.58",
            "Los lenguajes, tomados de quienes los publican: Python (la última versión, y de 3.12 a 3.15 una al lado de otra), OpenJDK, rustup y el SDK de .NET, en Mac y Linux, sin Homebrew. 132 paquetes en el registro propio de FERRO. Una nueva compilación del mismo Python, con bibliotecas más recientes, llega como una actualización corriente.",
        ),
        (
            "0.59",
            "Volver atrás, también con los paquetes de Homebrew: ferro rollback deshace la última orden entera, con los paquetes que trajo o quitó, y una instantánea devuelve los paquetes y las aplicaciones a la misma versión. El plan se muestra primero, y lo que no puede volver se dice antes de que nada cambie. En los Mac Intel, cuando Homebrew ya no compila un paquete y FERRO tiene el suyo, lo dice.",
        ),
        (
            "0.60",
            "Para los Mac Intel, para los que Homebrew ya no compila: con --last-intel, FERRO instala la última versión que hizo para ellos, de agosto de 2026. Solo cuando se pide, cada vez, y tras una advertencia clara: estas versiones ya no reciben correcciones. Los paquetes propios de FERRO, que están al día, se proponen primero, y ferro audit --vulnerabilities dice lo que se conoce contra los demás.",
        ),
        (
            "0.61",
            "OrbStack, Google Cloud, macFUSE, VirtualBox, Parallels, KiCad, GraalVM: 54 aplicaciones más de Homebrew se instalan en los Mac con procesador Apple. Terminan ejecutando un programa de su editor, o ponen archivos en una carpeta protegida: FERRO muestra cada comando, y pregunta antes de ejecutar ninguno. Un bundle hace ahora todas sus preguntas primero y luego instala sin pararse; lo que rechazas se deja aparte, y se dice.",
        ),
        (
            "0.62",
            "FERRO arranca en un Mac que no tiene nada más: hasta la 0.61.1, su programa para macOS necesitaba una biblioteca de Homebrew, y no arrancaba sin ella. Los 200 paquetes más pedidos a Homebrew se instalaron de verdad en un Mac con procesador Apple: todos funcionan menos uno, que el propio Homebrew ha desactivado. Una aplicación que no responde ya no bloquea su desinstalación, un nombre como python@3.14 lo entienden casi todos los comandos, y en un Mac nuevo, lo que solo funciona en la carpeta de Homebrew se instala tras una sola pregunta, que prepara esa carpeta.",
        ),
        (
            "0.63",
            "Los scripts escritos para brew siguen con FERRO: responde a brew deps, uses, leaves, list, desc y search con las opciones que dan, y dice por qué cuando no tiene una. Los servicios de los paquetes pueden funcionar sin arrancar de nuevo en cada inicio de sesión, pararse todos a la vez, y los de paquetes que ya no están retirarse. Un paquete pedido por su nombre sigue siéndolo después de actualizarse para otro.",
        ),
        (
            "0.64",
            "Un Brewfile se modifica, se limpia y se usa desde FERRO: ferro brew bundle add y remove escriben en él sin tocar el resto, cleanup quita lo que no lista y lo muestra antes, y exec ejecuta un comando que encuentra lo que lista. FERRO sigue también las variables de Homebrew para estos archivos, y lo que un Brewfile lista ya no se va con el paquete que lo había traído.",
        ),
        (
            "0.65",
            "Una aplicación que su editor publica en varios idiomas se instala en el que elija, con ferro brew install --language, y lo conserva al actualizarse, incluso cuando la había instalado Homebrew. Sus tipos de letra, sus módulos y lo demás van también donde usted diga. ferro brew link y unlink --dry-run muestran antes los enlaces, e info --sizes dice el espacio que ocupa cada cosa.",
        ),
        (
            "0.66",
            "Lo que usted, o el administrador de la máquina, dijo a Homebrew sigue contando. FERRO lee los mismos archivos brew.env, en el mismo orden: los paquetes, las aplicaciones y las licencias prohibidos se rechazan, con quién los prohíbe y en qué archivo; sirven los espejos y los proxies de una empresa; y HOMEBREW_NO_SUDO rechaza lo que necesita al administrador. ferro brew bundle conoce también lo que instalaron otras fuentes, y ferro brew config muestra todos estos ajustes.",
        ),
        (
            "0.67",
            "Las palabras que usted añadió a brew siguen funcionando. Los atajos hechos con brew alias quedan en los mismos archivos, que Homebrew vuelve a encontrar si regresa; ferro brew alias y unalias los añaden y los quitan. Sus propios programas brew-nombre responden a brew nombre como antes.",
        ),
        (
            "0.68",
            "Solo lo peligroso, si usted quiere. ferro brew upgrade --vulnerable actualiza los paquetes que tienen una vulnerabilidad conocida y deja los demás en paz; nombra aquellos de los que no se puede decir nada. Con --no-quit, una aplicación se actualiza sin cerrarla.",
        ),
        (
            "0.69",
            "Use una herramienta sin pensar en instalarla: ferro brew exec jq la instala si no está y luego la ejecuta. Su terminal puede nombrar el paquete que trae una orden que no encuentra, en bash, zsh y fish. Y pyenv, nodenv y rbenv encuentran las versiones que FERRO instaló, como con Homebrew.",
        ),
        (
            "0.70",
            "Pulse Tab y FERRO completa también los nombres de paquetes: los de los catálogos para instalar, los de su máquina para desinstalar, en bash, zsh y fish. Y con Homebrew ya apartado, Tab sigue completando las palabras de brew.",
        ),
        (
            "0.71",
            "Sus otras herramientas siguen con FERRO: Ansible, Salt, topgrade y oh-my-zsh llaman a brew, y FERRO les da ahora las respuestas que esperan. Ya no anuncian un cambio cuando nada ha cambiado, y topgrade vuelve a actualizar las aplicaciones.",
        ),
        (
            "0.72",
            "Mantenga una aplicación en su versión: ferro pin visual-studio-code. Homebrew también la mantiene, y lo que mantenía con Homebrew, FERRO ya lo mantiene. Y con FERRO en lugar de brew, Raycast puede mostrar lo que haría una instalación.",
        ),
        (
            "0.73",
            "Una aplicación sin los comandos que añade al terminal: ferro brew install --cask --no-binaries. Se siguen los colores que eligió para Homebrew, y brew vulns --json responde como Homebrew.",
        ),
        (
            "0.74",
            "Cork, Applite y WailBrew, las aplicaciones que muestran Homebrew en ventanas, siguen con FERRO en lugar de brew: con ese nombre, dice lo que hace con las palabras que ellas siguen.",
        ),
        (
            "0.75",
            "brew update anuncia los paquetes y las aplicaciones nuevos; brew vulns, como ferro audit --vulnerabilities, puede quedarse solo con las vulnerabilidades graves o con las que una versión corrige. pyinfra, Chef y Puppet siguen con FERRO en lugar de brew.",
        ),
        (
            "0.76",
            "ferro brew linkage dice si están todas las bibliotecas que cargan los programas instalados, como brew linkage, y una instalación avisa cuando un programa no arrancaría. En Linux, algunos programas de Homebrew, como Neovim, vuelven a arrancar: FERRO escribía mal una de sus rutas.",
        ),
        (
            "0.77",
            "ferro doctor nombra los programas de Homebrew que pueden no arrancar por falta de una biblioteca, y dice cómo repararlos. La actualización de una biblioteca nombra los paquetes que se quedan como están y ya no la encuentran.",
        ),
        (
            "0.78",
            "Cada opción del manual de brew tiene su respuesta: hace lo que hace allí, o FERRO dice por qué no la hace. brew install --debug, brew list -l, brew deps --tree --prune y otras ya no detienen un script.",
        ),
        (
            "0.79",
            "brew doctor nombra también lo que le falta a un paquete instalado, los enlaces que no llevan a ninguna parte y los paquetes sin enlazar. Se puede pedir una comprobación por su nombre, y brew cleanup quita los enlaces rotos.",
        ),
        (
            "0.80",
            "brew home, brew source y brew docs abren la página correcta en su navegador. brew command dice si una orden existe, como preguntan algunos scripts, y brew migrate da su nuevo nombre a un paquete renombrado.",
        ),
        (
            "0.81",
            "Un nombre que Homebrew no tiene recibe una respuesta útil: la ortografía correcta, las versiones que hay, o el paquete que tiene esa orden. Dos versiones de una misma herramienta instaladas juntas ya no se estorban.",
        ),
        (
            "0.82",
            "Cuando algunos de los paquetes pedidos no se pueden instalar, FERRO los nombra todos de una vez, con el motivo de cada uno, y le da la orden para los demás. Las líneas de un Brewfile que quedan a su cargo dicen qué hacer.",
        ),
        (
            "0.83",
            "Todas las órdenes entienden un error en el nombre de un paquete: para quitar, actualizar o iniciar algo, FERRO busca lo que quería decir entre lo que está instalado. Una búsqueda sin resultados propone el nombre más parecido.",
        ),
        (
            "0.84",
            "Si viene de Homebrew y escribe sus órdenes por costumbre, ferro responde con la línea exacta que hace lo mismo, opciones incluidas. ferro rm, remove y ls funcionan igual que allí.",
        ),
        (
            "0.85",
            "Cuando el servidor de Homebrew no responde, FERRO ya no espera varios minutos: a los 5 segundos sigue con el catálogo que ya tiene, lo dice, y las órdenes siguientes no esperan nada.",
        ),
        (
            "0.86",
            "En una red que ya no responde (un tren, un hotel, un cortafuegos), una instalación, «self update» o «audit --vulnerabilities» se rinde en un minuto más o menos en lugar de varios, y dice en pocas palabras qué servidor no responde.",
        ),
        (
            "0.87",
            "Una descarga que se corta una y otra vez sigue desde donde se detuvo hasta completarse, mientras avance. Y cuando el proxy de una empresa o la página de acceso de un hotel se interpone, FERRO lo dice con claridad, enseguida, con lo que hay que hacer.",
        ),
        (
            "0.88",
            "Las aplicaciones y los scripts que leen lo que Homebrew dice de un paquete reciben ahora de FERRO todos los campos, con las mismas palabras: comparados uno a uno con el Homebrew real. FERRO responde también con qué se compila y se prueba un paquete.",
        ),
        (
            "0.89",
            "Un paquete fijado ya no se desinstala por error, un script sabe cuándo falló el último paso de una instalación, y el comando brew hace la limpieza después de una desinstalación, como Homebrew. Comprobado haciendo trabajar a FERRO y al Homebrew real por turnos sobre los mismos 127 paquetes.",
        ),
        (
            "0.90",
            "FERRO y Homebrew pueden trabajar al mismo tiempo sin dejar nada mal. Cuando Homebrew pone su propia copia dentro de un paquete que FERRO acaba de instalar, ferro doctor lo dice y ferro brew cleanup la quita, junto con lo que un Homebrew interrumpido había dejado. Y Homebrew ya no se fía de lo que recordaba de un paquete que FERRO ha cambiado.",
        ),
        (
            "0.91",
            "FERRO toma el relevo de un Homebrew detenido en pleno trabajo. Un paquete que quedó a medias se reconoce y se instala de nuevo, cuando antes se daba por presente y podía no arrancar; un paquete retirado para una actualización que nunca terminó vuelve a su sitio. Comprobado matando al Homebrew real en distintos momentos de una instalación y de una actualización.",
        ),
        (
            "0.92",
            "También las aplicaciones y las fuentes se retoman de un Homebrew detenido: sin su recibo, o con el de la versión anterior, se instala de nuevo o se quita, cuando antes se daba por presente y no se podía quitar. Se limpia lo que una actualización interrumpida había apartado. Comprobado con un Homebrew real detenido en distintos momentos.",
        ),
        (
            "0.93",
            "Llamado con el nombre brew, FERRO responde a los scripts de forma más parecida a Homebrew: las versiones de la más antigua a la más reciente, las dependencias de lo instalado en orden, el archivo de un servicio aún no iniciado, los tamaños y las cantidades de archivos, y descripciones en las que se busca sea cual sea lo que separa las palabras. Se hicieron 94 preguntas a ambos en la misma máquina; lo que aún difiere es sobre todo la presentación, y es conocido.",
        ),
        (
            "0.94",
            "También se limpian las descargas de Homebrew: una vez que FERRO ocupa su lugar, nadie más lo hacía. ferro brew cleanup sigue las reglas de Homebrew, con -s y --prune, y dice lo que libera; al apartar Homebrew se dice cuánto ocupan sus descargas antiguas. Con el nombre brew, uninstall quita los paquetes presentes aunque otro nombre de la lista no lo esté. Se dieron a ambos 122 órdenes que instalan, quitan, enlazan o limpian en dos copias de la misma instalación, y se compararon los archivos restantes después de cada una.",
        ),
        (
            "0.95",
            "Una aplicación que se actualiza sola se actualiza con las demás cuando no lo hizo: Homebrew lo hace ahora por defecto, y FERRO sigue la misma regla. Lee la versión de la aplicación en su Mac, la compara con la que publica Homebrew y no la toca cuando nada es seguro; HOMEBREW_NO_UPGRADE_AUTO_UPDATES_CASKS deja que todas lo hagan. La regla se comparó con el código de Homebrew en 48 000 versiones. También se sigue HOMEBREW_NO_INSTALL_UPGRADE, ferro brew install actualiza una aplicación atrasada como hace con un paquete, y con el nombre brew, upgrade actualiza los paquetes presentes aunque otro nombre de la lista no lo esté.",
        ),
        (
            "0.96",
            "ferro brew info dice cuándo una aplicación se actualizó sola desde su instalación, y a qué versión. La regla de la 0.95 se prueba ahora en un Mac real con cada cambio de estas pruebas: una aplicación se envejece, se detecta atrasada, se actualiza, y después se hace más reciente y se deja como está.",
        ),
        (
            "0.97",
            "Tres opciones más de Homebrew. ferro brew install --skip-link deja las órdenes de un paquete fuera del prefijo, también cuando está en conflicto con uno presente. ferro brew deps --graph escribe qué necesita qué para Graphviz: Homebrew envía ese grafo a un sitio que lo dibuja, y FERRO no lo envía a ninguna parte. ferro audit --vulnerabilities --brewfile examina los paquetes que lista un Brewfile. Se repasaron todas las opciones que Homebrew documenta para sus órdenes, 1377 en total: FERRO acepta las que tienen sentido para paquetes ya compilados, y dice por qué con cada una de las demás.",
        ),
        (
            "0.98",
            "FERRO avisa cuando otro programa pasa antes que una orden que acaba de instalar. La terminal ejecuta la primera que encuentra: /usr/bin/git puede seguir delante del git de Homebrew, o el node de node delante del de node@24. La instalación y ferro info dicen cuál se ejecuta y cómo tener la otra, como Homebrew. HOMEBREW_NO_PATH_SHADOW_CHECK desactiva este control.",
        ),
        (
            "0.99",
            "ferro doctor mira si su terminal encuentra los paquetes de Homebrew. Lo dice cuando su carpeta no está en su PATH, cuando el sistema pasa antes y ejecuta sus propias órdenes en su lugar, con sus nombres, o cuando brew lleva a otro programa que el esperado. Es lo que mira el doctor de Homebrew, y se entienden los nombres que da a estos controles.",
        ),
        (
            "0.101",
            "FERRO tiene una ventana. ferro desktop instala FERRO Desktop, que la CI de FERRO construyó y firmó, la pone entre sus aplicaciones y la abre: lo que está instalado, lo que se puede actualizar, lo que se puede buscar, los servicios. Nada cambia antes de que usted haya visto el plan y lo haya aceptado. Está en español, inglés y francés, en oscuro y en claro, y habla con el ferro que usted ya tiene. Para los Mac con Apple silicon y para Linux.",
        ),
        (
            "0.102",
            "FERRO avisa cuando el proyecto de un paquete instalado ha terminado. Cuando sus autores lo han archivado, o cuando ya no se encuentra, ferro outdated, info, search, install, doctor y la ventana lo dicen, con la fecha y lo que lo sustituye cuando se sabe. Solo se dice cuando es seguro: visto tres días distintos, a lo largo de dos semanas. Nada se quita por ello: lo que usted tiene sigue funcionando.",
        ),
        (
            "0.103",
            "FERRO instala también desde las otras fuentes de Homebrew, las de empresas y proyectos: ferro install hashicorp/tap/vault, por su nombre completo, o por el corto después de ferro brew tap. Un programa en Ruby describe allí cada paquete: FERRO lo lee sin ejecutarlo, y rechaza, mostrando la línea, lo que no sabe seguir. El SHA-256 se comprueba, ferro upgrade y ferro rollback funcionan como con los demás, y Homebrew lo encuentra todo como si lo hubiera instalado. De los 200 más instalados, FERRO sabe seguir 176 en un Mac con Apple Silicon.",
        ),
        (
            "0.104",
            "FERRO compila por usted lo que ningún proyecto publica listo para su máquina: su CI lo fabrica dos veces desde la fuente original, solo lo conserva si los dos resultados son idénticos, lo firma, y lo prueba en cada tipo de máquina antes de ofrecerlo. Ya no hace falta un compilador en la suya, y cualquiera puede volver a compilarlo y comparar. Quienes mantienen un registro pueden hacer lo mismo: ferro reproduce --pack prepara el archivo, ferro formula binaries lo inscribe en la fórmula.",
        ),
        (
            "0.105",
            "Las fuentes de Homebrew cambian el nombre de sus paquetes, o los dejan a Homebrew: FERRO sigue ahora lo que dicen. El nombre antiguo de un paquete instala el nuevo; para lo que se fue a otro sitio, FERRO da la orden para continuar, en vez de decir que no lo encuentra. ferro brew install --skip-post-install deja el final de una instalación para más tarde, en una imagen por ejemplo, ferro brew --taps dice dónde están las fuentes, y cuentan dos ajustes más de Homebrew: cuántas descargas a la vez, y cuántos intentos más. La página de instalación del sitio muestra la ventana de FERRO tal como es.",
        ),
        (
            "0.106",
            "Más paquetes de otras fuentes se siguen hasta el final. Lo que una fuente pide a la máquina con una condición propia, una versión de macOS o macFUSE por ejemplo, se mira antes de cualquier descarga, y FERRO dice lo que falta con las palabras de sus autores: sshfs, ntfs-3g y otros treinta de gromgit/fuse ya se pueden instalar. Un paquete cuyas fuentes están en Git se instala cuando sus autores lo publican compilado. De lo que más se instala desde otras fuentes, FERRO sigue el 94 % de las fórmulas y el 99 % de las aplicaciones en un Mac con Apple Silicon.",
        ),
        (
            "0.107",
            "FERRO demuestra quién hizo cada paquete de Homebrew. Mientras un paquete se descarga, FERRO pide la atestación firmada por la CI que lo compiló, y la verifica en su máquina, sin cuenta ni otro programa. Una falsa lo detiene todo antes de cualquier cambio, y una ausente también, allí donde Homebrew publica una para cada paquete. ferro info dice quién hizo un paquete, ferro brew verify lo pregunta antes de instalarlo, y un espejo lleva estas pruebas a las máquinas sin red. Una política que exige atestaciones deja entrar ahora a los paquetes de Homebrew que tienen una.",
        ),
        (
            "0.108",
            "FERRO es más estricto con lo que viene de otras fuentes que la de Homebrew. Lo que sus recetas hacen una vez instalado el paquete solo puede cambiar el paquete mismo y sus ajustes: una receta que escribiría en otro lugar, en sus archivos o en otro paquete, se rechaza antes de descargar nada, incluso a través de un enlace escondido en su archivo. Las órdenes que ejecuta una receta así se muestran antes de su sí. Una receta escrita para no terminar nunca, o para llenar la memoria, también se rechaza. Algunas recetas se leen con más exactitud: la versión de macOS que piden, los archivos que piden dejar tal cual, los enlaces que hacen.",
        ),
        (
            "0.109",
            "FERRO resiste mejor cuando algo sale mal. Una vuelta atrás después de una actualización dice cómo volver cuando la versión anterior sigue ahí, y no deshace otra cosa en su lugar. Cuando otra orden cambia sus paquetes mientras FERRO le hace una pregunta, se detiene en vez de hacer lo que ya no es cierto. La nueva versión de una aplicación conserva lo que escribe donde la anterior dejaba sus archivos. Repetir la orden de instalación nunca pone un FERRO más antiguo en lugar de uno más reciente, y la versión de antes queda a mano. Un archivo que cambia en su servidor mientras se descarga se vuelve a descargar desde el principio, y un archivo comprimido hecho para llenar la memoria, o cuyos enlaces llevan fuera uno a través de otro, se rechaza.",
        ),
        (
            "0.110",
            "FERRO toma el relevo de Homebrew sin perder nada. Cuando traslada sus paquetes al lugar habitual, las aplicaciones los siguen, un traslado interrumpido se termina repitiendo la misma orden, y FERRO nombra lo que se queda atrás antes de empezar: los servicios que se detienen, las bases de datos, los ajustes que usted cambió. También limpia con más cuidado: en un Linux antiguo ya no retira las bibliotecas que sus otros paquetes necesitan. Un paquete compilado en su máquina vuelve compilado de la misma manera tras una vuelta atrás o desde una instantánea. Y los archivos de un proyecto que acaba de descargar ya no pueden escribir lo que quieran en su terminal.",
        ),
        (
            "0.111",
            "FERRO instala ahora todo lo que enumera un Brewfile, como Homebrew. Extensiones de VS Code, herramientas de npm, Cargo, Go y uv, complementos de kubectl, aplicaciones del App Store y de Flatpak: cada una la instala su propio programa, cuya orden se muestra, y ese programa viene con lo demás cuando falta. La misma orden escribe lo que usted tiene, listo para otra máquina. Cuando FERRO traslada sus paquetes al lugar habitual, continúa tras una interrupción sin cambiar lo que usted había pedido o fijado, y se niega a abandonar un lugar que usted eligió. La búsqueda de vulnerabilidades conocidas lee mejor algunas correcciones.",
        ),
        (
            "0.112",
            "Las aplicaciones de Homebrew se siguen más de cerca. La que falla ya no impide que las demás se actualicen o se retiren: FERRO continúa y luego dice cuál falló y por qué. Una aplicación que Homebrew cambió de nombre toma el nuevo en su próxima actualización, y el nombre anterior sigue llevando a ella. Retirar una con todo lo que dejó hace ahora todo lo que dice su editor, servicios y archivos del sistema incluidos, y lo muestra primero. Una actualización ya no retira al final lo que el instalador de la nueva versión acaba de poner. Si una retirada se interrumpe, la orden siguiente dice lo que queda por hacer.",
        ),
        (
            "0.113",
            "Las vueltas atrás y las actualizaciones de aplicaciones son más prudentes. Cuando FERRO deshace una orden, un paquete nunca vuelve sin lo que necesita, y si algo falla por el camino, dice todo lo que ya había vuelto. Una actualización que también dio su nuevo nombre a una aplicación se deshace como las demás. Una actualización nunca pone en la papelera, ni le pide que borre, un archivo que la nueva versión acaba de escribir. Una aplicación que otra necesita ya no se retira sin avisar, venga de donde venga esa otra. Tras una interrupción, o un disco lleno, FERRO sabe todo lo que queda por hacer.",
        ),
        (
            "0.114",
            "Lo que usted tiene está mejor protegido. La limpieza ya no elimina una versión compilada aquí desde las últimas fuentes, ni una que otra cosa aún necesita. Restaurar una instantánea ya no retira una aplicación que ha cambiado de nombre desde entonces. ferro brew link --force y --overwrite son dos opciones, como en Homebrew: la primera enlaza lo que no se enlaza por defecto, la segunda reemplaza lo que estorba. Un archivo o una aplicación que cede su lugar nunca se pierde: se aparta, y FERRO dice dónde. Una aplicación fijada en su versión se puede retirar con --force.",
        ),
        (
            "0.115",
            "ferro brew bundle hace todo lo que dice un Brewfile. Un paquete que no está enlazado se enlaza, y ferro brew bundle check dice cuándo no lo está. pin: true conserva la versión presente en lugar de actualizarla primero. link: false instala un paquete junto a aquellos con los que está en conflicto. Lo que no se puede hacer ya no detiene el resto del archivo. La limpieza conserva lo que otra cosa dice que aún necesita. Las aplicaciones también siguen su línea: pin, require_sha, no_binaries; la que ya está se adopta, y la que falla no detiene a las demás. Un enlace que usted hizo hacia una aplicación nunca se reemplaza sin que lo pida, y el servicio de un paquete desaparecido se puede detener.",
        ),
        (
            "0.116",
            "FERRO sigue la receta de todas las aplicaciones de Homebrew que macOS 26 puede tener en Apple silicon, salvo tres que sus autores guardan detrás de un formulario, y sabe quitarlas todas. Un servicio cuyo paquete elige su propio nombre se puede detener, y sigue con su nuevo nombre después de una actualización. Lo que viene de otras fuentes se lee como lo lee Homebrew en más casos: las partes de una versión, las listas que crecen, los archivos ocultos, los patrones que no encuentran nada. ferro brew services conoce los otros nombres de sus comandos, como unload o reload, y stop --all deja los servicios iniciados por root.",
        ),
        (
            "0.117",
            "Un paquete que Homebrew ha renombrado sin una versión nueva ya no retiene las otras actualizaciones, y todavía se encuentra por todos los nombres que tuvo. Antes de desinstalar un paquete, FERRO pregunta al catálogo qué necesitan los otros cuando su recibo es demasiado antiguo para decirlo. autoremove conserva lo que sirvió para compilar un paquete en la máquina. ferro brew services info dice que un servicio en reposo está cargado cuando lo está.",
        ),
        (
            "0.118",
            "Una descarga que se corta mientras el archivo cambia en su servidor se retoma desde el principio: dos versiones de un archivo nunca se juntan. El script de instalación da a un Mac con Apple silicon su propio FERRO también desde un terminal traducido por Rosetta, funciona donde el directorio temporal no ejecuta programas, y lo que instala root pertenece a root. ferro quarantine termina una cuarentena detenida a medias, y ferro doctor dice cuándo un paquete todavía se puede ejecutar. ferro rollback dice lo que falta en lugar de devolver un paquete sin lo que necesita.",
        ),
        (
            "0.119",
            "Seguridad: en Linux, el código fuente de un paquete compilado con Cargo podía hacer que se ejecutara un programa suyo durante la descarga de sus dependencias, con la red; ahora nada suyo se ejecuta antes de que termine ese paso. ferro exec coloca las versiones pedidas antes de los comandos del sistema, y deja la salida estándar al comando. Un FERRO_PROFILE mal escrito se rechaza, el perfil en uso ya no se borra desde otro, y ferro doctor --fix no quita nada mientras otro ferro instala. ferro use respeta un ferro.toml que es un enlace. FERRO está listo para los paquetes que Homebrew se dispone a compilar bajo una ruta más larga.",
        ),
        (
            "0.120",
            "Seguridad: un registro que cambió de claves ya no puede volver a una clave retirada ocultando su último cambio, y una fórmula ya no puede disfrazar los comandos que se muestran antes de una compilación. Una dirección que sale del repositorio declarado se dice que viene de otra parte. ferro upgrade ya no depende del nombre de los paquetes: una biblioteca y lo que la necesita se actualizan juntas, y cuando nada puede servir se dice enseguida. Los archivos comprimidos que contienen un fichero grande ya no se rechazan por error, y uno pequeño ya no puede llenar el disco de carpetas. Una firma interrumpida deja el registro como estaba. ferro verify y ferro watch ya no esperan sin fin una tubería dejada en un paquete.",
        ),
        (
            "0.121",
            "Lo que se publica se comprueba una vez más por el camino: nada que la CI de FERRO no haya firmado, ni nada más antiguo que lo que está en línea, llega al sitio. ferro install y ferro upgrade encuentran versiones que sirven donde decían que no había ninguna: cuando un paquete instalado retiene a otro y él mismo debe reemplazarse. Un registro puede volver a empezar la numeración de sus cambios de claves. Un paquete instalado hace tiempo siempre puede cambiar de versión o volver atrás, aunque su fórmula se rechazaría hoy. En ferro ui, el final de una palabra que se está escribiendo ya no acepta una pregunta llegada mientras tanto. Un paquete de Homebrew compilado en una ruta más larga nunca la conserva sin decirlo. FERRO_PROFILE puede nombrar el perfil que ferro profile create va a crear. Un perfil elegido se escribe de una vez, y un lote sin conexión de más de 4 GB se puede abrir.",
        ),
    ],
    faq: Head {
        label: "Preguntas",
        title: "Lo que la gente pregunta.",
        lead: "Respuestas breves, fieles a FERRO 0.121.",
    },
    faq_list: [
        (
            "¿FERRO es software libre?",
            "No. FERRO es software propietario: todos los derechos reservados. No se concede ningún derecho de uso, copia, modificación o distribución sin la autorización escrita de su autor.",
        ),
        (
            "¿FERRO sustituye a Homebrew?",
            "Puede hacerlo. FERRO instala los paquetes compilados de Homebrew, sus aplicaciones y sus fuentes sin Homebrew, y toma los que ya están en tu máquina donde están. ferro brew retire aparta Homebrew, ferro brew restore lo devuelve. Los de otras fuentes (taps) se instalan por su nombre completo: FERRO lee su archivo sin ejecutarlo, y rechaza, diciendo por qué, lo que no sabe seguir. En los Mac Intel, para los que Homebrew ya no compila versiones nuevas, FERRO instala sus propios paquetes al día y, solo si lo pides con --last-intel, los últimos que hizo Homebrew, que ya no reciben correcciones. FERRO es un proyecto independiente, sin relación con Homebrew.",
        ),
        (
            "¿En qué sistemas funciona?",
            "macOS y Linux, en Intel (x86_64) y ARM (Apple Silicon, ARM64). Windows no está previsto.",
        ),
        (
            "¿Necesita root?",
            "Nunca. Todo vive en ~/.ferro, con tus permisos; los servicios se ejecutan para tu usuario.",
        ),
        (
            "¿Cómo sé que tengo el archivo correcto?",
            "Cada artefacto tiene un SHA-256 en su fórmula, las descargas son solo por HTTPS y un registro puede firmarse con Ed25519: un archivo modificado, una copia antigua o una firma caducada se rechazan.",
        ),
        (
            "¿Y si una instalación falla a medias?",
            "Cada instalación es una transacción: si falla, se deshace lo hecho y se restaura la versión anterior. Cualquier operación puede deshacerse después con ferro rollback.",
        ),
        (
            "¿Puedo añadir mis propios paquetes?",
            "Sí: ferro formula new escribe una fórmula para completar, ferro formula check --run la comprueba y la prueba, y una carpeta, un repositorio Git o un archivo comprimido de fórmulas se convierte en registro con ferro tap add; ferro tap sign lo firma.",
        ),
        (
            "¿Son seguras las compilaciones desde el código fuente?",
            "Sus comandos se muestran y deben aceptarse; se ejecutan aisladas, sin red y sin escribir fuera de su carpeta, y solo leen los programas del sistema y sus cadenas de herramientas: nada de tu carpeta personal. Donde una compilación no puede aislarse, no se compila nada sin tu permiso.",
        ),
    ],
    cta_title: "Forja tu entorno.",
    cta_text: "Un gestor de paquetes moderno, íntegramente en Rust, con una filosofía centrada en el rendimiento, la seguridad, la sencillez y la reproducibilidad.",
    top: "Volver arriba",

    footer_about: "FERRO es un gestor de paquetes para macOS y Linux, escrito íntegramente en Rust. Rápido, fiable, seguro, nativo.",
    footer_cols: [
        "Producto",
        "Motor",
        "Recursos",
        "Comandos",
        "Construido con",
        "Legal",
        "Aplicación",
        "Del mismo autor",
    ],
    footer_project: [
        "Instalar FERRO",
        "Guía de uso",
        "Demo interactiva",
        "Estado",
    ],
    footer_script: "Script de instalación",
    footer_built: "Este sitio está escrito solo en Rust, con el framework Paquets y su familia de crates. Su demo interactiva está dibujada con egui.",
    footer_legal: "Aviso legal y privacidad",
    footer_sitemap: "Mapa del sitio",
    footer_privacy: "Sin cookies, sin rastreadores",
    footer_app: [
        "Añade este sitio a tu pantalla de inicio: se abre en su propia ventana, como una aplicación.",
        "Funciona sin conexión tras la primera visita.",
    ],
    footer_install: "Instalar la aplicación",
    footer_install_how: [
        (
            "iPhone y iPad",
            "En Safari, toca Compartir y luego «Añadir a pantalla de inicio».",
        ),
        (
            "Android",
            "En Chrome, abre el menú ⋮ y luego «Instalar aplicación».",
        ),
        (
            "Ordenador",
            "En Chrome o Edge, haz clic en el icono de instalación de la barra de direcciones.",
        ),
    ],
    footer_languages: "Idiomas",
    footer_rights: "Todos los derechos reservados.",
    footer_disclaimer: "FERRO es un proyecto independiente, sin relación con Homebrew. Los nombres y marcas citados pertenecen a sus propietarios.",
    footer_made: "Forjado en Rust",
    footer_signature: "Diseñado y desarrollado por",

    legal_title: "Aviso legal y privacidad",
    legal_lead: "Quién publica este sitio, dónde se aloja y qué ocurre con tus datos: no se recoge nada.",
    legal: [
        Legal {
            title: "Titular del sitio",
            text: "Este sitio lo publica Maxime Nathan Lestage, autor del proyecto FERRO.",
        },
        Legal {
            title: "Alojamiento",
            text: "El sitio y los binarios de FERRO los sirve, como archivos estáticos, GitHub Pages (GitHub, Inc., 88 Colin P. Kelly Jr. Street, San Francisco, CA 94107, Estados Unidos); una copia del script de instalación y de los binarios la sirve Cloudflare R2 (Cloudflare, Inc., San Francisco, Estados Unidos).",
        },
        Legal {
            title: "Datos personales",
            text: "Este sitio no utiliza cookies, rastreadores ni medición de audiencia, y no tiene formularios ni cuentas. No carga nada desde servidores de terceros. Como en cualquier sitio web, los proveedores de alojamiento pueden tratar datos técnicos, como las direcciones IP, en sus registros de acceso para entregar las páginas. Cuando el sitio funciona en su propio servidor y no como archivos estáticos, cada descarga de FERRO se cuenta: qué archivo, si por el script de instalación o por ferro self update, y cuándo; no se guarda ninguna dirección ni ningún identificador.",
        },
        Legal {
            title: "Almacenamiento sin conexión",
            text: "Para funcionar sin conexión y ser instalable, el sitio guarda una copia de sus páginas en tu dispositivo (un service worker y su caché). También recuerda, hasta que cierres la pestaña, que la animación de apertura ya se ha mostrado. Nada sale de tu dispositivo. Puedes eliminar esa copia en cualquier momento borrando los datos del sitio en tu navegador.",
        },
        Legal {
            title: "Propiedad intelectual",
            text: "Los textos, la identidad visual y el código de este sitio pertenecen a su autor. FERRO es un proyecto independiente, sin relación con Homebrew; los nombres y marcas citados pertenecen a sus propietarios.",
        },
        Legal {
            title: "Licencia",
            text: "Todos los derechos reservados. El código de FERRO y de este sitio no puede copiarse, modificarse ni reutilizarse sin la autorización escrita de su autor. Los componentes de terceros conservan su propia licencia.",
        },
        Legal {
            title: "Estado del proyecto",
            text: "FERRO está en desarrollo. Este sitio describe FERRO tal como es hoy; sus funciones pueden cambiar en próximas versiones.",
        },
    ],
    back_home: "Volver al inicio",

    nf_title: "Esta página aún no se ha forjado.",
    nf_text: "La dirección que has seguido no existe, o ya no existe.",
    offline_title: "Estás sin conexión.",
    offline_text: "Esta página aún no está guardada en tu dispositivo. Comprueba tu conexión y vuelve a intentarlo. Las páginas que ya has abierto se pueden seguir leyendo.",
    offline_retry: "Reintentar",
    pick_language: "Elige tu idioma",
};

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn picks_the_language_of_the_browser() {
        assert_eq!(pick_lang("fr-FR,fr;q=0.9,en;q=0.8"), Lang::Fr);
        assert_eq!(pick_lang("de,es;q=0.7,en;q=0.9"), Lang::En);
        assert_eq!(pick_lang("es-MX"), Lang::Es);
        assert_eq!(pick_lang(""), Lang::En);
        assert_eq!(pick_lang("de-DE"), Lang::En);
    }

    /// Every text is filled in, and the three languages really differ.
    #[test]
    fn every_language_is_translated() {
        for lang in Lang::ALL {
            let t = lang.texts();
            for text in [t.meta_title, t.meta_description, t.hero_lead, t.cta_text] {
                assert!(!text.trim().is_empty(), "{lang:?}");
            }
            assert!(t.command_list.iter().all(|c| !c.is_empty()));
            assert!(t.legal.iter().all(|l| !l.text.is_empty()));
        }
        assert_ne!(EN.hero_lead, FR.hero_lead);
        assert_ne!(EN.hero_lead, ES.hero_lead);
        assert_ne!(FR.hero_lead, ES.hero_lead);
    }

    /// The version the pages speak of is the one of this FERRO.
    #[test]
    fn the_version_is_the_one_of_ferro() {
        let workspace = include_str!("../../Cargo.toml");
        let version = workspace
            .lines()
            .find_map(|l| l.strip_prefix("version = \""));
        let (version, _) = version.unwrap().rsplit_once('.').unwrap();
        for lang in Lang::ALL {
            let t = lang.texts();
            for text in [t.status, t.ecosystem.lead, t.faq.lead] {
                assert!(text.contains(version), "{lang:?}, not {version}: {text}");
            }
            let last = t.history_list.last().unwrap().0;
            assert_eq!(last, version, "{lang:?}");
        }
    }
}
