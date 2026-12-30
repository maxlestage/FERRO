//! What Homebrew was told (its variables, its `brew.env`), followed by who takes its place.

use std::ops::RangeInclusive;
use std::path::{Path, PathBuf};

use ferro_brew::api::BrewFormula;
use ferro_brew::cask::Greedy;
use ferro_brew::halfway;
use ferro_brew::prefix::Prefix;
use ferro_brew::settings::{SYSTEM, Settings, Sources};
use ferro_brew::tag::Tag;
use ferro_config::HomebrewSettings;
use ferro_downloader::{Downloader, Proxies};

use crate::Ferro;
use crate::brew::home;

/// Those that FERRO follows: the others are about how Homebrew works itself.
const FOLLOWED: [&str; 41] = [
    "ALLOWED_TAPS",
    "API_DOMAIN",
    "ARTIFACT_DOMAIN",
    "ARTIFACT_DOMAIN_NO_FALLBACK",
    "BOTTLE_DOMAIN",
    "CASK_OPTS",
    "CLEANUP_MAX_AGE_DAYS",
    "COLOR",
    "CURL_RETRIES",
    "DOCKER_REGISTRY_BASIC_AUTH_TOKEN",
    "DOCKER_REGISTRY_TOKEN",
    "DOWNLOAD_CONCURRENCY",
    "EDITOR",
    "FORBIDDEN_CASKS",
    "FORBIDDEN_CASK_ARTIFACTS",
    "FORBIDDEN_FORMULAE",
    "FORBIDDEN_LICENSES",
    "FORBIDDEN_OWNER",
    "FORBIDDEN_OWNER_CONTACT",
    "FORBIDDEN_TAPS",
    "FORBID_CASKS",
    "INSTALL_BADGE",
    "NO_AUTOREMOVE",
    "NO_AUTO_UPDATE",
    "NO_CLEANUP_FORMULAE",
    "NO_COLOR",
    "NO_EMOJI",
    "NO_INSTALL_CLEANUP",
    "NO_INSTALL_UPGRADE",
    "NO_PATH_SHADOW_CHECK",
    "NO_SUDO",
    "NO_UPDATE_REPORT_NEW",
    "NO_UPGRADE_AUTO_UPDATES_CASKS",
    "NO_UPGRADE_QUIT_CASKS",
    "NO_VERIFY_ATTESTATIONS",
    "PREFIX",
    "SYSTEM_ENV_TAKES_PRIORITY",
    "UPGRADE_GREEDY",
    "UPGRADE_GREEDY_CASKS",
    // Always so here.
    "NO_ANALYTICS",
    "NO_ENV_HINTS",
];

/// Where the compiled packages are, the first to ask being the first.
#[derive(Clone, PartialEq, Eq, Debug)]
pub(crate) struct Addresses(Vec<Address>);

#[derive(Clone, PartialEq, Eq, Debug)]
struct Address {
    base: String,
    /// By the names of the files, and not as a registry has them.
    files: bool,
}

impl Addresses {
    /// `own`: the one of FERRO's settings.
    fn new(settings: &Settings, own: &str) -> Addresses {
        let theirs = HomebrewSettings::default().bottles;
        let plain = |base: &str| Address {
            base: base.trim_end_matches('/').to_owned(),
            files: false,
        };
        // What FERRO was told itself comes first.
        if own != theirs {
            return Addresses(vec![plain(own)]);
        }
        let mut all = Vec::new();
        if let Some(domain) = address(settings, "BOTTLE_DOMAIN") {
            all.push(Address {
                files: !domain.starts_with("https://ghcr.io/v2/"),
                ..plain(domain)
            });
        }
        if let Some(domain) = address(settings, "ARTIFACT_DOMAIN") {
            let domain = domain.trim_end_matches('/');
            all.push(plain(&registry(domain)));
        }
        if alone(settings) {
            return Addresses(all);
        }
        all.push(plain(&theirs));
        Addresses(all)
    }

    /// Those of the package of `formula`, whose catalog is the one of `tag`.
    pub(crate) fn of(&self, formula: &BrewFormula, tag: &Tag) -> Vec<String> {
        let one = |address: &Address| match address.files {
            true => formula.bottle_file(&address.base, tag),
            false => formula.bottle_url(&address.base),
        };
        self.0.iter().filter_map(one).collect()
    }
}

/// An address that `name` says and that can be used: what is downloaded from there is checked,
/// and who listens is not to know what is asked.
fn address<'a>(settings: &'a Settings, name: &str) -> Option<&'a str> {
    let said = settings.get(name)?;
    let is = ferro_config::is_address(said) && !said.contains(['@', '?', '#']);
    if !is {
        // It is not shown: it may hold a password.
        tracing::warn!(
            "`HOMEBREW_{name}` is not followed: a mirror is an https address, without a password"
        );
    }
    is.then_some(said)
}

/// `own`, or what Homebrew was told when it is still the `usual` one; within what FERRO accepts.
fn number(own: u32, usual: u32, said: Option<&str>, within: RangeInclusive<u32>) -> u32 {
    let said = said.filter(|_| own == usual);
    let said = said.and_then(|said| said.trim().parse::<u32>().ok());
    said.map_or(own, |said| said.clamp(*within.start(), *within.end()))
}

/// Where the registry of Homebrew is on this mirror, which may say it itself.
fn registry(domain: &str) -> String {
    match domain
        .split_once("://")
        .is_some_and(|(_, rest)| rest.split('/').any(|part| part == "v2"))
    {
        true => format!("{domain}/homebrew/core"),
        false => format!("{domain}/v2/homebrew/core"),
    }
}

/// Whether nobody but the mirror is to be asked, even when it cannot be used.
fn alone(settings: &Settings) -> bool {
    settings.is_set("ARTIFACT_DOMAIN") && settings.is_set("ARTIFACT_DOMAIN_NO_FALLBACK")
}

impl Ferro {
    /// Where Homebrew keeps what it downloads.
    pub(crate) fn brew_cache(&self) -> Option<PathBuf> {
        let own = |name: &str| std::env::var_os(name).map(PathBuf::from);
        let cache = (self.brew_settings().get("CACHE").map(PathBuf::from))
            .or_else(|| match cfg!(target_os = "macos") {
                true => Some(home().join("Library/Caches/Homebrew")),
                false => own("XDG_CACHE_HOME").map(|cache| cache.join("Homebrew")),
            })
            .unwrap_or_else(|| home().join(".cache/Homebrew"));
        cache.is_absolute().then_some(cache)
    }

    /// Makes Homebrew look again at the libraries of a package that changed.
    pub(crate) fn brew_look_again(&self, prefix: &Prefix, name: &str) {
        if let Some(cache) = self.brew_cache()
            && let Err(error) = halfway::forget_linkage(&cache, prefix, name)
        {
            tracing::debug!("{name}: {error}");
        }
    }

    /// What Homebrew was told here.
    pub fn brew_settings(&self) -> &Settings {
        self.brew_told.get_or_init(|| {
            let prefix = self
                .brew_place()
                .map(|place| place.prefix.root().to_owned());
            let set = |name: &str| std::env::var_os(name).filter(|value| !value.is_empty());
            let config = set("XDG_CONFIG_HOME").or_else(|| set("HOMEBREW_XDG_CONFIG_HOME"));
            let config = config.map(PathBuf::from);
            Settings::read(&Sources {
                system: Path::new(SYSTEM),
                prefix: &prefix.unwrap_or_else(|_| self.paths.root.clone()),
                home: &home(),
                config: config.as_deref().filter(|config| config.is_absolute()),
                environment: std::env::vars_os()
                    .filter_map(|(name, value)| {
                        Some((name.into_string().ok()?, value.into_string().ok()?))
                    })
                    .collect(),
            })
        })
    }

    /// Whether FERRO follows a variable of Homebrew (`HOMEBREW_CASK_OPTS`).
    pub fn brew_follows(name: &str) -> bool {
        let name = name.strip_prefix("HOMEBREW_").unwrap_or(name);
        name.starts_with("BUNDLE_") || FOLLOWED.contains(&name)
    }

    /// The proxies of the files of Homebrew, those of the environment for what they do not say.
    pub(crate) fn brew_proxies(&self) -> Proxies {
        let settings = self.brew_settings();
        let names = ["http_proxy", "https_proxy", "all_proxy", "no_proxy"];
        if names.iter().all(|name| settings.proxy(name).is_none()) {
            return Proxies::default();
        }
        let of = |name: &str| {
            let said = settings.proxy(name).map(str::to_owned);
            said.or_else(|| {
                let upper = || std::env::var(name.to_uppercase());
                std::env::var(name).or_else(|_| upper()).ok()
            })
        };
        Proxies {
            http: of("http_proxy"),
            https: of("https_proxy"),
            all: of("all_proxy"),
            none: of("no_proxy"),
        }
    }

    /// Tells the mirror of the registry of Homebrew who asks, when Homebrew does.
    pub(crate) fn brew_known_to(&self, downloader: Downloader) -> Downloader {
        let settings = self.brew_settings();
        let bearer = settings.get("DOCKER_REGISTRY_TOKEN");
        let basic = settings.get("DOCKER_REGISTRY_BASIC_AUTH_TOKEN");
        let says = match (bearer, basic) {
            (Some(token), _) => format!("Bearer {token}"),
            (None, Some(token)) if token != "none" => format!("Basic {token}"),
            _ => return downloader,
        };
        let Some(domain) = address(settings, "ARTIFACT_DOMAIN") else {
            return downloader;
        };
        let start = format!("{}/", registry(domain.trim_end_matches('/')));
        downloader.with_authorization(start, says)
    }

    pub(crate) fn brew_addresses(&self) -> Addresses {
        Addresses::new(self.brew_settings(), &self.config.homebrew.bottles)
    }

    /// Where to ask for the file of an application that is at `url`, and whether the last one
    /// is its vendor.
    pub(crate) fn brew_artifact(&self, url: &str) -> (Vec<String>, bool) {
        let settings = self.brew_settings();
        let first = address(settings, "ARTIFACT_DOMAIN");
        let first = first.map(|domain| format!("{}/{url}", domain.trim_end_matches('/')));
        let last = (!alone(settings)).then(|| url.to_owned());
        let vendor = last.is_some();
        (first.into_iter().chain(last).collect(), vendor)
    }

    /// Whether what nothing needs any more goes with the packages that are uninstalled, when it
    /// is done as Homebrew does.
    pub fn brew_autoremoves(&self) -> bool {
        !self.brew_settings().is_true("NO_AUTOREMOVE")
    }

    /// How many packages of Homebrew are prepared at the same time.
    pub(crate) fn brew_parallel(&self) -> usize {
        let said = self.brew_settings().get("DOWNLOAD_CONCURRENCY");
        // `auto` is what FERRO does.
        number(self.config.download.parallel, 4, said, 1..=16) as usize
    }

    /// How many times what is downloaded is tried again.
    pub(crate) fn brew_retries(&self) -> u32 {
        let said = self.brew_settings().get("CURL_RETRIES");
        number(self.config.download.retries, 3, said, 0..=10)
    }

    /// Whether what is installed and asked for again is brought up to date.
    pub fn brew_install_upgrades(&self) -> bool {
        !self.brew_settings().is_true("NO_INSTALL_UPGRADE")
    }

    /// Whether an application is also upgraded when it updates itself, or has no version.
    pub(crate) fn brew_greedy(&self, greedy: Greedy, token: &str) -> Greedy {
        let settings = self.brew_settings();
        let named = || settings.list("UPGRADE_GREEDY_CASKS").contains(&token);
        match settings.is_true("UPGRADE_GREEDY") || named() {
            true => Greedy::from(true),
            false => greedy,
        }
    }

    /// Where to ask for the catalog, the first being the first.
    pub(crate) fn brew_catalogs(&self) -> Vec<String> {
        let (own, theirs) = (&self.config.homebrew.api, HomebrewSettings::default().api);
        let said = match *own == theirs {
            true => address(self.brew_settings(), "API_DOMAIN"),
            false => None,
        };
        let said = said.map(|said| said.trim_end_matches('/').to_owned());
        let said = said.filter(|said| said != own);
        said.into_iter().chain([own.clone()]).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_homebrew_was_told_counts_when_ferro_was_told_nothing() {
        let usual = ferro_config::Config::default().download;
        assert_eq!((usual.parallel, usual.retries), (4, 3));
        let of = |own, said| number(own, 4, said, 1..=16);
        assert_eq!(of(4, None), 4);
        assert_eq!(of(4, Some("8")), 8);
        assert_eq!(of(4, Some("0")), 1);
        assert_eq!(of(4, Some("99")), 16);
        assert_eq!(of(4, Some("auto")), 4);
        assert_eq!(of(2, Some("8")), 2);
    }

    #[test]
    fn packages_are_asked_where_homebrew_was_told() {
        let formula = BrewFormula {
            name: "python@3.14".to_owned(),
            version: "3.14.2_1".to_owned(),
            rebuild: 2,
            bottle: Some(ferro_brew::api::Bottle {
                sha256: "ab".to_owned(),
                cellar: ":any".to_owned(),
                tag: None,
            }),
            ..BrewFormula::default()
        };
        let tag: Tag = Tag::parse("arm64_tahoe").unwrap();
        let of = |own: &str, said: &[(&str, &str)]| {
            let nowhere = Path::new("/nowhere");
            let environment = said
                .iter()
                .map(|(name, value)| (format!("HOMEBREW_{name}"), (*value).to_owned()));
            let settings = Settings::read(&Sources {
                system: nowhere,
                prefix: nowhere,
                home: nowhere,
                config: None,
                environment: environment.collect(),
            });
            Addresses::new(&settings, own).of(&formula, &tag)
        };
        let theirs = HomebrewSettings::default().bottles;
        let usual = "https://ghcr.io/v2/homebrew/core/python/3.14/blobs/sha256:ab";
        assert_eq!(of(&theirs, &[]), [usual]);
        assert_eq!(
            of(
                &theirs,
                &[("BOTTLE_DOMAIN", "https://mirror.example/bottles/")]
            ),
            [
                "https://mirror.example/bottles/python%403.14-3.14.2_1.arm64_tahoe.bottle.2.tar.gz",
                usual
            ]
        );
        let within = "homebrew/core/python/3.14/blobs/sha256:ab";
        let first = format!("https://a.example/v2/{within}");
        let domain = ("ARTIFACT_DOMAIN", "https://a.example/");
        assert_eq!(of(&theirs, &[domain]), [&first, usual]);
        let within_one = [("ARTIFACT_DOMAIN", "https://a.example/v2/ghcr-io")];
        let first_of = format!("https://a.example/v2/ghcr-io/{within}");
        assert_eq!(of(&theirs, &within_one), [&first_of, usual]);
        let alone = [domain, ("ARTIFACT_DOMAIN_NO_FALLBACK", "1")];
        assert_eq!(of(&theirs, &alone), [first]);
        // One that cannot be used does not send to the usual one what is not to go there.
        let unusable = ("ARTIFACT_DOMAIN", "https://me:secret@a.example");
        assert_eq!(of(&theirs, &[unusable]), [usual]);
        assert_eq!(of(&theirs, &[unusable, alone[1]]), [""; 0]);
        // Neither what is not one, nor when FERRO was told another.
        assert_eq!(
            of(&theirs, &[("BOTTLE_DOMAIN", "http://a.example")]),
            [usual]
        );
        let own = of(
            "https://own.example",
            &[("BOTTLE_DOMAIN", "https://a.example")],
        );
        assert_eq!(own, ["https://own.example/python/3.14/blobs/sha256:ab"]);
    }
}
