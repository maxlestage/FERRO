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

pub struct Texts {
    // ----- Page -----
    pub meta_title: &'static str,
    pub meta_description: &'static str,
    pub skip: &'static str,
    pub brand_aria: &'static str,
    pub nav_aria: &'static str,
    pub menu: &'static str,
    pub lang_aria: &'static str,
    /// Features, Commands, Security, Architecture, Ecosystem.
    pub nav: [&'static str; 5],
    pub nav_demo: &'static str,
    pub github: &'static str,
    pub status: &'static str,
    pub loader: &'static str,

    // ----- Hero -----
    pub hero_eyebrow: &'static str,
    pub tagline: &'static str,
    pub motto: [&'static str; 4],
    pub hero_lead: &'static str,
    pub cta_explore: &'static str,
    pub cta_github: &'static str,
    pub scroll: &'static str,
    pub term_title: &'static str,
    pub term_replay: &'static str,
    pub preview: &'static str,

    // ----- Vision -----
    pub vision: Head,
    pub vision_more: &'static str,
    pub pillars: [(&'static str, &'static str); 4],
    /// Commands, engine modules, platforms, Rust, other runtimes.
    pub stats: [&'static str; 5],

    // ----- Sections -----
    pub features: Head,
    pub feature_list: [(&'static str, &'static str); 12],
    pub commands: Head,
    pub command_list: [&'static str; 18],
    pub commands_aria: &'static str,
    pub demo: Head,
    pub demo_points: [&'static str; 3],
    pub demo_cta: &'static str,
    pub demo_page_title: &'static str,
    pub demo_loading: &'static str,
    pub demo_failed: &'static str,
    pub install: Head,
    pub sources: [(&'static str, &'static str); 5],
    pub steps: [&'static str; 4],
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
    pub services: Head,
    /// Running, stopped.
    pub service_states: [&'static str; 2],
    pub services_note: &'static str,
    pub performance: Head,
    pub performance_list: [&'static str; 9],
    pub downloads: &'static str,
    pub bundle: Head,
    pub bundle_list: [(&'static str, &'static str); 3],
    pub architecture: Head,
    pub module_roles: [&'static str; 14],
    pub ecosystem: Head,
    pub product_roles: [&'static str; 7],
    pub platforms: Head,
    pub platform_list: [(&'static str, &'static str, &'static str); 3],

    // ----- Call to action -----
    pub cta_title: &'static str,
    pub cta_text: &'static str,
    pub cta_follow: &'static str,
    pub top: &'static str,

    // ----- Footer -----
    pub footer_about: &'static str,
    /// Product, Engine, Project, Commands, Built with, Legal, App.
    pub footer_cols: [&'static str; 7],
    pub footer_project: [&'static str; 4],
    pub footer_built: &'static str,
    pub footer_legal: &'static str,
    pub footer_sitemap: &'static str,
    pub footer_privacy: &'static str,
    pub footer_app: [&'static str; 3],
    pub footer_languages: &'static str,
    pub footer_rights: &'static str,
    pub footer_disclaimer: &'static str,
    pub footer_made: &'static str,

    // ----- Legal page -----
    pub legal_title: &'static str,
    pub legal_lead: &'static str,
    pub legal: [Legal; 6],
    pub back_home: &'static str,

    // ----- Not found -----
    pub nf_title: &'static str,
    pub nf_text: &'static str,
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
        "Architecture",
        "Ecosystem",
    ],
    nav_demo: "Demo",
    github: "GitHub",
    status: "In development",
    loader: "Heating the forge",

    hero_eyebrow: "The Rust-native package manager",
    tagline: "Forge your environment.",
    motto: ["Fast.", "Reliable.", "Secure.", "Native."],
    hero_lead: "Install, update and manage your tools, apps, libraries and services straight from the terminal. One native engine, 100% Rust, for macOS and Linux.",
    cta_explore: "Explore FERRO",
    cta_github: "View on GitHub",
    scroll: "Scroll",
    term_title: "terminal — ferro",
    term_replay: "Replay",
    preview: "Interface preview, for illustration",

    vision: Head {
        label: "Vision",
        title: "A package manager built for developers.",
        lead: "FERRO is a modern package manager, written entirely in Rust, that simplifies installing, managing, updating and removing software on macOS and Linux.",
    },
    vision_more: "Inspired by the features and the simplicity of Homebrew, FERRO aims to go further: a native Rust architecture, smart dependency management, reproducible installs, an extensible repository system, stronger security and a particularly smooth experience. Any developer should get the tools they need in seconds, without handling downloads, paths, versions, dependencies or builds by hand.",
    pillars: [
        (
            "Fast",
            "Prebuilt binaries first, parallel downloads and a smart cache: your tools are ready in seconds.",
        ),
        (
            "Reliable",
            "A resolver that guarantees a coherent installation, with a history of operations and rollback.",
        ),
        (
            "Secure",
            "Every download is verified: cryptographic hashes, signatures and transparent install scripts.",
        ),
        (
            "Native",
            "One engine written in Rust. No Python, Ruby or Node.js needed to run it.",
        ),
    ],
    stats: [
        "commands",
        "engine modules",
        "platforms",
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
            "Add or remove any software with one command. Downloads, paths and links are handled for you.",
        ),
        (
            "Automatic dependencies",
            "Missing dependencies are found and installed; the ones nothing uses any more can be removed.",
        ),
        (
            "Global or single updates",
            "Upgrade everything at once or one package at a time, after seeing what is outdated.",
        ),
        (
            "Catalog search",
            "Search a catalog of packages and read their details before installing anything.",
        ),
        (
            "Version management",
            "Pin a version, unpin it later, and keep your versions under control.",
        ),
        (
            "Binaries or source",
            "Verified prebuilt binaries when they exist, automatic compilation from source otherwise.",
        ),
        (
            "Service management",
            "Start, stop and restart background services, such as databases, from the same tool.",
        ),
        (
            "Smart cache",
            "Archives already downloaded are reused, and interrupted downloads resume.",
        ),
        (
            "Conflict detection",
            "Version conflicts are detected before anything is written to disk.",
        ),
        (
            "Cleanup",
            "Obsolete versions and stale files are removed on demand, or automatically.",
        ),
        (
            "Repositories and community",
            "Official, community, private or local repositories, each with its priority.",
        ),
        (
            "Cryptographic verification",
            "Hashes and signatures are checked for every package, every time.",
        ),
    ],
    commands: Head {
        label: "Commands",
        title: "Eighteen commands, one vocabulary.",
        lead: "A simple, readable and modern command line. Pick a command to see it at work.",
    },
    command_list: [
        "Install software",
        "Remove software",
        "Update the repositories and the packages",
        "Upgrade the installed software",
        "Search for software",
        "Show the information of a package",
        "List the installed packages",
        "Find the outdated versions",
        "Diagnose problems",
        "Clean up old files",
        "Remove the unused dependencies",
        "Lock a version",
        "Unlock a version",
        "Manage services",
        "Add or manage repositories",
        "Configure FERRO",
        "Show the history of operations",
        "Return to a previous state when possible",
    ],
    commands_aria: "Commands of FERRO",
    demo: Head {
        label: "Interactive demo",
        title: "Try FERRO without installing anything.",
        lead: "A simulated FERRO, right in your browser: browse a catalog, install packages, start services, and see the command behind every action.",
    },
    demo_points: [
        "A graphical desk drawn with egui, in Rust and WebAssembly",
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
        lead: "FERRO prefers prebuilt binaries when they are available and verified, to speed installations up, and compiles from source when it has to.",
    },
    sources: [
        (
            "Prebuilt binaries",
            "Optimized binaries, downloaded and installed.",
        ),
        ("Source build", "Automatic compilation when necessary."),
        (
            "Archives",
            ".tar.gz, .tar.xz, .zip and other common formats.",
        ),
        ("Git", "Sources fetched from repositories."),
        (
            "Native packages",
            "Platform formats and mechanisms, where relevant.",
        ),
    ],
    steps: ["Resolve", "Download", "Verify", "Install"],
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
        lead: "Each package is described by a Formula. Write your own and distribute your software through public or private repositories.",
    },
    formula_fields: [
        "Name",
        "Version",
        "Description",
        "Official URL",
        "Sources",
        "Cryptographic hash",
        "Dependencies",
        "Build instructions",
        "Install instructions",
        "Configuration",
        "Tests",
        "Platform metadata",
        "Compatible architectures",
        "Licenses",
    ],
    formula_note: "Illustrative example: the final format may change.",
    taps: Head {
        label: "Repositories",
        title: "Tap into any source of packages.",
        lead: "An extensible system of repositories, synchronized into a fast local index.",
    },
    tap_list: [
        "Official repository",
        "Community repositories",
        "Private repositories",
        "Local repositories",
        "Git repositories",
        "Configurable priority",
        "Local index",
        "Synchronization",
        "Signed and verified metadata",
    ],
    security: Head {
        label: "Security",
        title: "Security is a core component.",
        lead: "From the source to your disk, every step is verified and logged.",
    },
    security_list: [
        "SHA-256 and modern cryptographic algorithms",
        "Signature verification",
        "Protection against malicious archives",
        "Source verification",
        "Permission control",
        "Transparent install scripts",
        "Isolated build processes when possible",
        "Detection of suspicious changes",
        "Logging of operations",
        "Handling of security errors",
        "Prevention of unauthorized installations",
    ],
    verified: "Integrity verified",
    services: Head {
        label: "Services",
        title: "Your services, one command away.",
        lead: "A simple manager to start, stop and watch services.",
    },
    service_states: ["running", "stopped"],
    services_note: "On macOS it builds on launchd, and on Linux on the systems available, such as systemd, without imposing a single service manager.",
    performance: Head {
        label: "Cache and performance",
        title: "Designed to skip useless work.",
        lead: "What is already there is never downloaded, unpacked or built twice.",
    },
    performance_list: [
        "Smart cache",
        "Parallel downloads",
        "File reuse",
        "Optimized local index",
        "Detection of archives already downloaded",
        "Configurable automatic cleanup",
        "Fast installation",
        "Storage space management",
        "Resumable downloads",
    ],
    downloads: "Parallel downloads",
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
    architecture: Head {
        label: "Architecture",
        title: "100% Rust, module by module.",
        lead: "The application code and the engine are written entirely in Rust, as components that each have one job.",
    },
    module_roles: [
        "User interface",
        "Central engine",
        "Dependency resolution",
        "Package installation",
        "Downloads",
        "Index management",
        "Recipe execution",
        "Compilation",
        "Temporary storage and cache",
        "Verification, signatures and security",
        "Service management",
        "Configuration",
        "Local package database",
        "macOS and Linux adaptation",
    ],
    ecosystem: Head {
        label: "Ecosystem",
        title: "What FERRO could become.",
        lead: "The ambition: a complete ecosystem around one package manager.",
    },
    product_roles: [
        "The package manager",
        "The package catalog",
        "The recipe system",
        "The build engine",
        "Verification and security",
        "Reproducible environments",
        "An interactive interface in the terminal",
    ],
    platforms: Head {
        label: "Platforms",
        title: "macOS and Linux first.",
        lead: "FERRO starts where developers work every day.",
    },
    platform_list: [
        ("macOS", "First target", "Services through launchd."),
        (
            "Linux",
            "First target",
            "Services through systemd and the other systems available.",
        ),
        (
            "Windows",
            "Later phase",
            "Could be considered once macOS and Linux are solid.",
        ),
    ],

    cta_title: "Forge your environment.",
    cta_text: "A modern package manager, entirely in Rust, with a philosophy built on performance, security, simplicity and reproducibility.",
    cta_follow: "Follow the project on GitHub",
    top: "Back to top",

    footer_about: "FERRO is a package manager for macOS and Linux, written entirely in Rust. Fast, reliable, secure, native.",
    footer_cols: [
        "Product",
        "Engine",
        "Project",
        "Commands",
        "Built with",
        "Legal",
        "App",
    ],
    footer_project: [
        "GitHub repository",
        "Report an issue",
        "Source of this site",
        "Author",
    ],
    footer_built: "This site is written in Rust only, with the Paquets framework and its family of crates. Its interactive demo is drawn with egui.",
    footer_legal: "Legal notice and privacy",
    footer_sitemap: "Sitemap",
    footer_privacy: "No cookies, no tracking",
    footer_app: [
        "Installable: add FERRO to your home screen from your browser menu.",
        "Works offline once visited.",
        "Three languages: English, French, Spanish.",
    ],
    footer_languages: "Languages",
    footer_rights: "All rights reserved.",
    footer_disclaimer: "FERRO is an independent project, not affiliated with Homebrew. The names and trademarks mentioned belong to their owners.",
    footer_made: "Forged in Rust",

    legal_title: "Legal notice and privacy",
    legal_lead: "Who publishes this site, where it is hosted and what happens to your data: nothing is collected.",
    legal: [
        Legal {
            title: "Publisher",
            text: "This site is published by Maxime Nathan Lestage, the author of the FERRO project. You can reach him through his GitHub profile or the issues of the project's repository.",
        },
        Legal {
            title: "Hosting",
            text: "The site is served by Heroku (Salesforce, Inc., San Francisco, United States) and, as static files, by GitHub Pages (GitHub, Inc., San Francisco, United States).",
        },
        Legal {
            title: "Personal data",
            text: "This site uses no cookies, no trackers and no audience measurement, and it has no form and no account. It loads nothing from third-party servers. As for any website, the hosts may process technical data such as IP addresses in their logs to deliver the pages.",
        },
        Legal {
            title: "Offline storage",
            text: "To work offline and be installable, the site keeps a copy of its pages on your device (a service worker and its cache). Nothing leaves your device. You can remove that copy at any time by clearing the site data in your browser.",
        },
        Legal {
            title: "Intellectual property",
            text: "The texts, the visual identity and the code of this site belong to their author. FERRO is an independent project, not affiliated with Homebrew; the names and trademarks mentioned belong to their owners.",
        },
        Legal {
            title: "State of the project",
            text: "FERRO is in development. This site presents the vision and the planned features of the project; they may change before they are released.",
        },
    ],
    back_home: "Back to the home page",

    nf_title: "This page was not forged yet.",
    nf_text: "The address you followed does not exist, or no longer exists.",
    pick_language: "Choose your language",
};

pub const FR: Texts = Texts {
    meta_title: "FERRO — Le gestionnaire de paquets natif Rust",
    meta_description: "FERRO est un gestionnaire de paquets moderne pour macOS et Linux, entièrement écrit en Rust : installations rapides, résolution intelligente des dépendances, environnements reproductibles et sécurité dès la conception.",
    skip: "Aller au contenu",
    brand_aria: "FERRO, accueil",
    nav_aria: "Navigation principale",
    menu: "Menu",
    lang_aria: "Langue",
    nav: [
        "Fonctionnalités",
        "Commandes",
        "Sécurité",
        "Architecture",
        "Écosystème",
    ],
    nav_demo: "Démo",
    github: "GitHub",
    status: "En développement",
    loader: "La forge chauffe",

    hero_eyebrow: "Le gestionnaire de paquets natif Rust",
    tagline: "Forgez votre environnement.",
    motto: ["Rapide.", "Fiable.", "Sécurisé.", "Natif."],
    hero_lead: "Installez, mettez à jour et gérez vos outils, applications, bibliothèques et services directement depuis le terminal. Un moteur natif, 100 % Rust, pour macOS et Linux.",
    cta_explore: "Découvrir FERRO",
    cta_github: "Voir sur GitHub",
    scroll: "Défiler",
    term_title: "terminal — ferro",
    term_replay: "Rejouer",
    preview: "Aperçu de l'interface, à titre d'illustration",

    vision: Head {
        label: "Vision",
        title: "Un gestionnaire de paquets pensé pour les développeurs.",
        lead: "FERRO est un gestionnaire de paquets moderne, entièrement développé en Rust, qui simplifie l'installation, la gestion, la mise à jour et la suppression de logiciels sur macOS et Linux.",
    },
    vision_more: "Inspiré par les fonctionnalités et la simplicité de Homebrew, FERRO vise à aller plus loin : une architecture native Rust, une gestion intelligente des dépendances, des installations reproductibles, un système de dépôts extensible, une sécurité renforcée et une expérience particulièrement fluide. Chaque développeur doit obtenir les outils dont il a besoin en quelques secondes, sans gérer à la main les téléchargements, les chemins, les versions, les dépendances ou les compilations.",
    pillars: [
        (
            "Rapide",
            "Binaires précompilés en priorité, téléchargements parallèles et cache intelligent : vos outils sont prêts en quelques secondes.",
        ),
        (
            "Fiable",
            "Un moteur de résolution qui garantit une installation cohérente, avec un historique des opérations et un retour en arrière.",
        ),
        (
            "Sécurisé",
            "Chaque téléchargement est vérifié : empreintes cryptographiques, signatures et scripts d'installation transparents.",
        ),
        (
            "Natif",
            "Un seul moteur écrit en Rust. Ni Python, ni Ruby, ni Node.js pour le faire fonctionner.",
        ),
    ],
    stats: [
        "commandes",
        "modules du moteur",
        "plateformes",
        "Rust",
        "runtime Python, Ruby ou Node.js",
    ],

    features: Head {
        label: "Fonctionnalités",
        title: "Tout ce qu'un gestionnaire de paquets doit faire.",
        lead: "Outils, applications, bibliothèques et services : une seule ligne de commande pour tout.",
    },
    feature_list: [
        (
            "Installer et désinstaller",
            "Ajoutez ou supprimez un logiciel en une commande. Téléchargements, chemins et liens sont gérés pour vous.",
        ),
        (
            "Dépendances automatiques",
            "Les dépendances manquantes sont trouvées et installées ; celles que plus rien n'utilise peuvent être supprimées.",
        ),
        (
            "Mises à jour globales ou ciblées",
            "Mettez tout à niveau d'un coup ou un paquet à la fois, après avoir vu ce qui est obsolète.",
        ),
        (
            "Recherche dans le catalogue",
            "Cherchez dans un catalogue de paquets et lisez leurs détails avant d'installer quoi que ce soit.",
        ),
        (
            "Gestion des versions",
            "Bloquez une version, débloquez-la plus tard, et gardez la main sur vos versions.",
        ),
        (
            "Binaires ou sources",
            "Des binaires précompilés vérifiés quand ils existent, une compilation automatique depuis les sources sinon.",
        ),
        (
            "Gestion des services",
            "Démarrez, arrêtez et redémarrez des services en arrière-plan, comme des bases de données, avec le même outil.",
        ),
        (
            "Cache intelligent",
            "Les archives déjà téléchargées sont réutilisées, et les téléchargements interrompus reprennent.",
        ),
        (
            "Détection des conflits",
            "Les conflits de versions sont détectés avant toute écriture sur le disque.",
        ),
        (
            "Nettoyage",
            "Les versions obsolètes et les fichiers périmés sont supprimés à la demande, ou automatiquement.",
        ),
        (
            "Dépôts et communauté",
            "Dépôts officiel, communautaires, privés ou locaux, chacun avec sa priorité.",
        ),
        (
            "Vérification cryptographique",
            "Les empreintes et les signatures sont contrôlées pour chaque paquet, à chaque fois.",
        ),
    ],
    commands: Head {
        label: "Commandes",
        title: "Dix-huit commandes, un seul vocabulaire.",
        lead: "Une ligne de commande simple, lisible et moderne. Choisissez une commande pour la voir à l'œuvre.",
    },
    command_list: [
        "Installer un logiciel",
        "Supprimer un logiciel",
        "Mettre à jour les dépôts et les paquets",
        "Mettre à niveau les logiciels installés",
        "Rechercher un logiciel",
        "Afficher les informations d'un paquet",
        "Lister les paquets installés",
        "Identifier les versions obsolètes",
        "Diagnostiquer les problèmes",
        "Nettoyer les anciens fichiers",
        "Supprimer les dépendances inutilisées",
        "Bloquer une version",
        "Retirer le verrouillage d'une version",
        "Gérer les services",
        "Ajouter ou gérer des dépôts",
        "Configurer FERRO",
        "Afficher l'historique des opérations",
        "Revenir à un état précédent si possible",
    ],
    commands_aria: "Commandes de FERRO",
    demo: Head {
        label: "Démo interactive",
        title: "Essayez FERRO sans rien installer.",
        lead: "Un FERRO simulé, directement dans votre navigateur : parcourez un catalogue, installez des paquets, démarrez des services, et voyez la commande derrière chaque geste.",
    },
    demo_points: [
        "Une interface graphique dessinée avec egui, en Rust et WebAssembly",
        "Chaque geste affiche sa commande ferro",
        "Rien n'est installé : c'est une simulation",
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
            "Des binaires optimisés, téléchargés et installés.",
        ),
        (
            "Compilation source",
            "Une compilation automatique lorsque c'est nécessaire.",
        ),
        (
            "Archives",
            ".tar.gz, .tar.xz, .zip et les autres formats courants.",
        ),
        ("Git", "Les sources récupérées depuis des dépôts."),
        (
            "Paquets natifs",
            "Les formats et mécanismes propres aux plateformes, lorsque c'est pertinent.",
        ),
    ],
    steps: ["Résoudre", "Télécharger", "Vérifier", "Installer"],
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
        lead: "Chaque paquet est décrit par une Formula. Écrivez les vôtres et distribuez vos logiciels via des dépôts publics ou privés.",
    },
    formula_fields: [
        "Nom",
        "Version",
        "Description",
        "URL officielle",
        "Sources",
        "Empreinte cryptographique",
        "Dépendances",
        "Instructions de compilation",
        "Instructions d'installation",
        "Configuration",
        "Tests",
        "Métadonnées de plateforme",
        "Architectures compatibles",
        "Licences",
    ],
    formula_note: "Exemple illustratif : le format final peut évoluer.",
    taps: Head {
        label: "Dépôts",
        title: "Branchez-vous sur n'importe quelle source de paquets.",
        lead: "Un système de dépôts extensible, synchronisé dans un index local rapide.",
    },
    tap_list: [
        "Dépôt officiel",
        "Dépôts communautaires",
        "Dépôts privés",
        "Dépôts locaux",
        "Dépôts Git",
        "Priorité configurable",
        "Index local",
        "Synchronisation",
        "Métadonnées signées et vérifiées",
    ],
    security: Head {
        label: "Sécurité",
        title: "La sécurité est une composante centrale.",
        lead: "De la source jusqu'à votre disque, chaque étape est vérifiée et journalisée.",
    },
    security_list: [
        "SHA-256 et algorithmes cryptographiques modernes",
        "Vérification des signatures",
        "Protection contre les archives malveillantes",
        "Vérification des sources",
        "Contrôle des permissions",
        "Scripts d'installation transparents",
        "Compilation isolée lorsque c'est possible",
        "Détection des modifications suspectes",
        "Journalisation des opérations",
        "Gestion des erreurs de sécurité",
        "Prévention des installations non autorisées",
    ],
    verified: "Intégrité vérifiée",
    services: Head {
        label: "Services",
        title: "Vos services, à une commande près.",
        lead: "Un gestionnaire simple pour démarrer, arrêter et surveiller des services.",
    },
    service_states: ["en marche", "arrêté"],
    services_note: "Sur macOS, il s'appuie sur launchd, et sur Linux sur les systèmes disponibles, comme systemd, sans imposer un seul gestionnaire de services.",
    performance: Head {
        label: "Cache et performances",
        title: "Conçu pour éviter le travail inutile.",
        lead: "Ce qui est déjà là n'est jamais téléchargé, décompressé ni compilé deux fois.",
    },
    performance_list: [
        "Cache intelligent",
        "Téléchargements parallèles",
        "Réutilisation des fichiers",
        "Index local optimisé",
        "Détection des archives déjà téléchargées",
        "Nettoyage automatique configurable",
        "Installation rapide",
        "Gestion de l'espace de stockage",
        "Téléchargements reprenables",
    ],
    downloads: "Téléchargements parallèles",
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
    architecture: Head {
        label: "Architecture",
        title: "100 % Rust, module par module.",
        lead: "Le code applicatif et le moteur sont entièrement écrits en Rust, en composants qui ont chacun un seul rôle.",
    },
    module_roles: [
        "Interface utilisateur",
        "Moteur central",
        "Résolution des dépendances",
        "Installation des paquets",
        "Téléchargements",
        "Gestion des index",
        "Exécution des recettes",
        "Compilation",
        "Stockage temporaire et cache",
        "Vérification, signatures et sécurité",
        "Gestion des services",
        "Configuration",
        "Base locale des paquets",
        "Adaptation macOS et Linux",
    ],
    ecosystem: Head {
        label: "Écosystème",
        title: "Ce que FERRO pourrait devenir.",
        lead: "L'ambition : un écosystème complet autour d'un seul gestionnaire de paquets.",
    },
    product_roles: [
        "Le gestionnaire de paquets",
        "Le catalogue de paquets",
        "Le système de recettes",
        "Le moteur de compilation",
        "Vérification et sécurité",
        "Environnements reproductibles",
        "Une interface interactive dans le terminal",
    ],
    platforms: Head {
        label: "Plateformes",
        title: "macOS et Linux d'abord.",
        lead: "FERRO commence là où les développeurs travaillent tous les jours.",
    },
    platform_list: [
        ("macOS", "Première cible", "Services via launchd."),
        (
            "Linux",
            "Première cible",
            "Services via systemd et les autres systèmes disponibles.",
        ),
        (
            "Windows",
            "Phase ultérieure",
            "Pourrait être envisagé une fois macOS et Linux solides.",
        ),
    ],

    cta_title: "Forgez votre environnement.",
    cta_text: "Un gestionnaire de paquets moderne, entièrement en Rust, avec une philosophie axée sur la performance, la sécurité, la simplicité et la reproductibilité.",
    cta_follow: "Suivre le projet sur GitHub",
    top: "Retour en haut",

    footer_about: "FERRO est un gestionnaire de paquets pour macOS et Linux, entièrement écrit en Rust. Rapide, fiable, sécurisé, natif.",
    footer_cols: [
        "Produit",
        "Moteur",
        "Projet",
        "Commandes",
        "Construit avec",
        "Légal",
        "Application",
    ],
    footer_project: [
        "Dépôt GitHub",
        "Signaler un problème",
        "Code source de ce site",
        "Auteur",
    ],
    footer_built: "Ce site est écrit uniquement en Rust, avec le framework Paquets et sa famille de crates. Sa démo interactive est dessinée avec egui.",
    footer_legal: "Mentions légales et confidentialité",
    footer_sitemap: "Plan du site",
    footer_privacy: "Aucun cookie, aucun traceur",
    footer_app: [
        "Installable : ajoutez FERRO à votre écran d'accueil depuis le menu de votre navigateur.",
        "Fonctionne hors ligne après une première visite.",
        "Trois langues : anglais, français, espagnol.",
    ],
    footer_languages: "Langues",
    footer_rights: "Tous droits réservés.",
    footer_disclaimer: "FERRO est un projet indépendant, sans lien avec Homebrew. Les noms et marques cités appartiennent à leurs propriétaires.",
    footer_made: "Forgé en Rust",

    legal_title: "Mentions légales et confidentialité",
    legal_lead: "Qui publie ce site, où il est hébergé et ce que deviennent vos données : rien n'est collecté.",
    legal: [
        Legal {
            title: "Éditeur",
            text: "Ce site est publié par Maxime Nathan Lestage, auteur du projet FERRO. Vous pouvez le joindre par son profil GitHub ou par les tickets du dépôt du projet.",
        },
        Legal {
            title: "Hébergement",
            text: "Le site est servi par Heroku (Salesforce, Inc., San Francisco, États-Unis) et, sous forme de fichiers statiques, par GitHub Pages (GitHub, Inc., San Francisco, États-Unis).",
        },
        Legal {
            title: "Données personnelles",
            text: "Ce site n'utilise ni cookie, ni traceur, ni mesure d'audience, et ne comporte ni formulaire ni compte. Il ne charge rien depuis des serveurs tiers. Comme pour tout site web, les hébergeurs peuvent traiter des données techniques, telles que les adresses IP, dans leurs journaux pour délivrer les pages.",
        },
        Legal {
            title: "Stockage hors ligne",
            text: "Pour fonctionner hors ligne et être installable, le site garde une copie de ses pages sur votre appareil (un service worker et son cache). Rien ne quitte votre appareil. Vous pouvez supprimer cette copie à tout moment en effaçant les données du site dans votre navigateur.",
        },
        Legal {
            title: "Propriété intellectuelle",
            text: "Les textes, l'identité visuelle et le code de ce site appartiennent à leur auteur. FERRO est un projet indépendant, sans lien avec Homebrew ; les noms et marques cités appartiennent à leurs propriétaires.",
        },
        Legal {
            title: "État du projet",
            text: "FERRO est en cours de développement. Ce site présente la vision et les fonctionnalités prévues du projet ; elles peuvent évoluer avant leur publication.",
        },
    ],
    back_home: "Retour à l'accueil",

    nf_title: "Cette page n'a pas encore été forgée.",
    nf_text: "L'adresse que vous avez suivie n'existe pas, ou n'existe plus.",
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
        "Arquitectura",
        "Ecosistema",
    ],
    nav_demo: "Demo",
    github: "GitHub",
    status: "En desarrollo",
    loader: "Calentando la forja",

    hero_eyebrow: "El gestor de paquetes nativo de Rust",
    tagline: "Forja tu entorno.",
    motto: ["Rápido.", "Fiable.", "Seguro.", "Nativo."],
    hero_lead: "Instala, actualiza y gestiona tus herramientas, aplicaciones, bibliotecas y servicios directamente desde la terminal. Un motor nativo, 100 % Rust, para macOS y Linux.",
    cta_explore: "Descubrir FERRO",
    cta_github: "Ver en GitHub",
    scroll: "Desplazar",
    term_title: "terminal — ferro",
    term_replay: "Repetir",
    preview: "Vista previa de la interfaz, a modo de ilustración",

    vision: Head {
        label: "Visión",
        title: "Un gestor de paquetes pensado para desarrolladores.",
        lead: "FERRO es un gestor de paquetes moderno, desarrollado íntegramente en Rust, que simplifica la instalación, la gestión, la actualización y la eliminación de software en macOS y Linux.",
    },
    vision_more: "Inspirado en las funciones y la sencillez de Homebrew, FERRO aspira a ir más lejos: una arquitectura nativa en Rust, una gestión inteligente de las dependencias, instalaciones reproducibles, un sistema de repositorios extensible, una seguridad reforzada y una experiencia especialmente fluida. Cada desarrollador debe obtener las herramientas que necesita en segundos, sin gestionar a mano las descargas, las rutas, las versiones, las dependencias ni las compilaciones.",
    pillars: [
        (
            "Rápido",
            "Binarios precompilados primero, descargas en paralelo y una caché inteligente: tus herramientas están listas en segundos.",
        ),
        (
            "Fiable",
            "Un motor de resolución que garantiza una instalación coherente, con historial de operaciones y vuelta atrás.",
        ),
        (
            "Seguro",
            "Cada descarga se verifica: huellas criptográficas, firmas y scripts de instalación transparentes.",
        ),
        (
            "Nativo",
            "Un único motor escrito en Rust. Sin Python, Ruby ni Node.js para hacerlo funcionar.",
        ),
    ],
    stats: [
        "comandos",
        "módulos del motor",
        "plataformas",
        "Rust",
        "runtime de Python, Ruby o Node.js",
    ],

    features: Head {
        label: "Funciones",
        title: "Todo lo que un gestor de paquetes debe hacer.",
        lead: "Herramientas, aplicaciones, bibliotecas y servicios: una sola línea de comandos para todo.",
    },
    feature_list: [
        (
            "Instalar y desinstalar",
            "Añade o elimina cualquier software con un comando. Las descargas, las rutas y los enlaces se gestionan por ti.",
        ),
        (
            "Dependencias automáticas",
            "Las dependencias que faltan se encuentran y se instalan; las que ya nadie usa pueden eliminarse.",
        ),
        (
            "Actualizaciones globales o individuales",
            "Actualiza todo de una vez o un paquete cada vez, después de ver qué está obsoleto.",
        ),
        (
            "Búsqueda en el catálogo",
            "Busca en un catálogo de paquetes y lee sus detalles antes de instalar nada.",
        ),
        (
            "Gestión de versiones",
            "Fija una versión, libérala más tarde y mantén tus versiones bajo control.",
        ),
        (
            "Binarios o código fuente",
            "Binarios precompilados verificados cuando existen, compilación automática desde el código fuente si no.",
        ),
        (
            "Gestión de servicios",
            "Inicia, detén y reinicia servicios en segundo plano, como bases de datos, con la misma herramienta.",
        ),
        (
            "Caché inteligente",
            "Los archivos ya descargados se reutilizan, y las descargas interrumpidas se reanudan.",
        ),
        (
            "Detección de conflictos",
            "Los conflictos de versiones se detectan antes de escribir nada en el disco.",
        ),
        (
            "Limpieza",
            "Las versiones obsoletas y los archivos caducados se eliminan bajo demanda, o automáticamente.",
        ),
        (
            "Repositorios y comunidad",
            "Repositorios oficial, comunitarios, privados o locales, cada uno con su prioridad.",
        ),
        (
            "Verificación criptográfica",
            "Las huellas y las firmas se comprueban en cada paquete, cada vez.",
        ),
    ],
    commands: Head {
        label: "Comandos",
        title: "Dieciocho comandos, un solo vocabulario.",
        lead: "Una línea de comandos sencilla, legible y moderna. Elige un comando para verlo en acción.",
    },
    command_list: [
        "Instalar un software",
        "Eliminar un software",
        "Actualizar los repositorios y los paquetes",
        "Actualizar el software instalado",
        "Buscar un software",
        "Mostrar la información de un paquete",
        "Listar los paquetes instalados",
        "Identificar las versiones obsoletas",
        "Diagnosticar problemas",
        "Limpiar los archivos antiguos",
        "Eliminar las dependencias sin usar",
        "Fijar una versión",
        "Liberar una versión",
        "Gestionar los servicios",
        "Añadir o gestionar repositorios",
        "Configurar FERRO",
        "Mostrar el historial de operaciones",
        "Volver a un estado anterior si es posible",
    ],
    commands_aria: "Comandos de FERRO",
    demo: Head {
        label: "Demo interactiva",
        title: "Prueba FERRO sin instalar nada.",
        lead: "Un FERRO simulado, directamente en tu navegador: recorre un catálogo, instala paquetes, inicia servicios y mira el comando detrás de cada gesto.",
    },
    demo_points: [
        "Una interfaz gráfica dibujada con egui, en Rust y WebAssembly",
        "Cada gesto muestra su comando ferro",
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
            "Binarios optimizados, descargados e instalados.",
        ),
        (
            "Compilación del código",
            "Una compilación automática cuando es necesaria.",
        ),
        (
            "Archivos",
            ".tar.gz, .tar.xz, .zip y los demás formatos habituales.",
        ),
        ("Git", "El código fuente obtenido desde repositorios."),
        (
            "Paquetes nativos",
            "Los formatos y mecanismos propios de cada plataforma, cuando procede.",
        ),
    ],
    steps: ["Resolver", "Descargar", "Verificar", "Instalar"],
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
        lead: "Cada paquete se describe con una Formula. Escribe las tuyas y distribuye tu software mediante repositorios públicos o privados.",
    },
    formula_fields: [
        "Nombre",
        "Versión",
        "Descripción",
        "URL oficial",
        "Fuentes",
        "Huella criptográfica",
        "Dependencias",
        "Instrucciones de compilación",
        "Instrucciones de instalación",
        "Configuración",
        "Pruebas",
        "Metadatos de plataforma",
        "Arquitecturas compatibles",
        "Licencias",
    ],
    formula_note: "Ejemplo ilustrativo: el formato final puede cambiar.",
    taps: Head {
        label: "Repositorios",
        title: "Conéctate a cualquier fuente de paquetes.",
        lead: "Un sistema de repositorios extensible, sincronizado en un índice local rápido.",
    },
    tap_list: [
        "Repositorio oficial",
        "Repositorios comunitarios",
        "Repositorios privados",
        "Repositorios locales",
        "Repositorios Git",
        "Prioridad configurable",
        "Índice local",
        "Sincronización",
        "Metadatos firmados y verificados",
    ],
    security: Head {
        label: "Seguridad",
        title: "La seguridad es un componente central.",
        lead: "Desde la fuente hasta tu disco, cada paso se verifica y se registra.",
    },
    security_list: [
        "SHA-256 y algoritmos criptográficos modernos",
        "Verificación de firmas",
        "Protección contra archivos maliciosos",
        "Verificación de las fuentes",
        "Control de permisos",
        "Scripts de instalación transparentes",
        "Compilación aislada cuando es posible",
        "Detección de cambios sospechosos",
        "Registro de las operaciones",
        "Gestión de los errores de seguridad",
        "Prevención de instalaciones no autorizadas",
    ],
    verified: "Integridad verificada",
    services: Head {
        label: "Servicios",
        title: "Tus servicios, a un comando de distancia.",
        lead: "Un gestor sencillo para iniciar, detener y vigilar servicios.",
    },
    service_states: ["en marcha", "detenido"],
    services_note: "En macOS se apoya en launchd, y en Linux en los sistemas disponibles, como systemd, sin imponer un único gestor de servicios.",
    performance: Head {
        label: "Caché y rendimiento",
        title: "Diseñado para evitar el trabajo inútil.",
        lead: "Lo que ya está ahí nunca se descarga, se descomprime ni se compila dos veces.",
    },
    performance_list: [
        "Caché inteligente",
        "Descargas en paralelo",
        "Reutilización de archivos",
        "Índice local optimizado",
        "Detección de archivos ya descargados",
        "Limpieza automática configurable",
        "Instalación rápida",
        "Gestión del espacio de almacenamiento",
        "Descargas reanudables",
    ],
    downloads: "Descargas en paralelo",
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
    architecture: Head {
        label: "Arquitectura",
        title: "100 % Rust, módulo a módulo.",
        lead: "El código de la aplicación y el motor están escritos íntegramente en Rust, en componentes con una sola tarea cada uno.",
    },
    module_roles: [
        "Interfaz de usuario",
        "Motor central",
        "Resolución de dependencias",
        "Instalación de paquetes",
        "Descargas",
        "Gestión de índices",
        "Ejecución de recetas",
        "Compilación",
        "Almacenamiento temporal y caché",
        "Verificación, firmas y seguridad",
        "Gestión de servicios",
        "Configuración",
        "Base de datos local de paquetes",
        "Adaptación a macOS y Linux",
    ],
    ecosystem: Head {
        label: "Ecosistema",
        title: "Lo que FERRO podría llegar a ser.",
        lead: "La ambición: un ecosistema completo alrededor de un único gestor de paquetes.",
    },
    product_roles: [
        "El gestor de paquetes",
        "El catálogo de paquetes",
        "El sistema de recetas",
        "El motor de compilación",
        "Verificación y seguridad",
        "Entornos reproducibles",
        "Una interfaz interactiva en la terminal",
    ],
    platforms: Head {
        label: "Plataformas",
        title: "macOS y Linux primero.",
        lead: "FERRO empieza donde los desarrolladores trabajan cada día.",
    },
    platform_list: [
        ("macOS", "Primer objetivo", "Servicios mediante launchd."),
        (
            "Linux",
            "Primer objetivo",
            "Servicios mediante systemd y los demás sistemas disponibles.",
        ),
        (
            "Windows",
            "Fase posterior",
            "Podría plantearse cuando macOS y Linux sean sólidos.",
        ),
    ],

    cta_title: "Forja tu entorno.",
    cta_text: "Un gestor de paquetes moderno, íntegramente en Rust, con una filosofía centrada en el rendimiento, la seguridad, la sencillez y la reproducibilidad.",
    cta_follow: "Seguir el proyecto en GitHub",
    top: "Volver arriba",

    footer_about: "FERRO es un gestor de paquetes para macOS y Linux, escrito íntegramente en Rust. Rápido, fiable, seguro, nativo.",
    footer_cols: [
        "Producto",
        "Motor",
        "Proyecto",
        "Comandos",
        "Construido con",
        "Legal",
        "Aplicación",
    ],
    footer_project: [
        "Repositorio en GitHub",
        "Informar de un problema",
        "Código fuente de este sitio",
        "Autor",
    ],
    footer_built: "Este sitio está escrito solo en Rust, con el framework Paquets y su familia de crates. Su demo interactiva está dibujada con egui.",
    footer_legal: "Aviso legal y privacidad",
    footer_sitemap: "Mapa del sitio",
    footer_privacy: "Sin cookies, sin rastreadores",
    footer_app: [
        "Instalable: añade FERRO a tu pantalla de inicio desde el menú de tu navegador.",
        "Funciona sin conexión tras la primera visita.",
        "Tres idiomas: inglés, francés, español.",
    ],
    footer_languages: "Idiomas",
    footer_rights: "Todos los derechos reservados.",
    footer_disclaimer: "FERRO es un proyecto independiente, sin relación con Homebrew. Los nombres y marcas citados pertenecen a sus propietarios.",
    footer_made: "Forjado en Rust",

    legal_title: "Aviso legal y privacidad",
    legal_lead: "Quién publica este sitio, dónde se aloja y qué ocurre con tus datos: no se recoge nada.",
    legal: [
        Legal {
            title: "Editor",
            text: "Este sitio lo publica Maxime Nathan Lestage, autor del proyecto FERRO. Puedes contactar con él a través de su perfil de GitHub o de las incidencias del repositorio del proyecto.",
        },
        Legal {
            title: "Alojamiento",
            text: "El sitio lo sirve Heroku (Salesforce, Inc., San Francisco, Estados Unidos) y, como archivos estáticos, GitHub Pages (GitHub, Inc., San Francisco, Estados Unidos).",
        },
        Legal {
            title: "Datos personales",
            text: "Este sitio no utiliza cookies, rastreadores ni medición de audiencia, y no tiene formularios ni cuentas. No carga nada desde servidores de terceros. Como en cualquier sitio web, los alojadores pueden tratar datos técnicos, como las direcciones IP, en sus registros para entregar las páginas.",
        },
        Legal {
            title: "Almacenamiento sin conexión",
            text: "Para funcionar sin conexión y ser instalable, el sitio guarda una copia de sus páginas en tu dispositivo (un service worker y su caché). Nada sale de tu dispositivo. Puedes eliminar esa copia en cualquier momento borrando los datos del sitio en tu navegador.",
        },
        Legal {
            title: "Propiedad intelectual",
            text: "Los textos, la identidad visual y el código de este sitio pertenecen a su autor. FERRO es un proyecto independiente, sin relación con Homebrew; los nombres y marcas citados pertenecen a sus propietarios.",
        },
        Legal {
            title: "Estado del proyecto",
            text: "FERRO está en desarrollo. Este sitio presenta la visión y las funciones previstas del proyecto; pueden cambiar antes de su publicación.",
        },
    ],
    back_home: "Volver al inicio",

    nf_title: "Esta página aún no se ha forjado.",
    nf_text: "La dirección que has seguido no existe, o ya no existe.",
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
}
