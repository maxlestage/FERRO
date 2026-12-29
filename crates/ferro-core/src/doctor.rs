//! `ferro doctor`: checks that the installation is healthy, and says what to do when
//! it is not.

use ferro_cache::ArtifactCache;
use ferro_model::{InstalledPackage, TransactionStatus};

use crate::graph::kept_id;
use crate::{Ferro, WithdrawalSeverity, WithdrawnPackage, is_inside};

#[derive(Clone, Copy, PartialEq, Eq, Debug, serde::Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Status {
    Ok,
    /// Works, but deserves attention.
    Warning,
    /// Broken.
    Failure,
}

/// The result of one check.
#[derive(Clone, PartialEq, Eq, Debug, serde::Serialize)]
pub struct Check {
    pub name: &'static str,
    pub status: Status,
    pub detail: String,
    /// What to do about it: the correction `ferro doctor --fix` applies, or advice.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub fix: Option<String>,
    /// The correction itself, when FERRO can apply it.
    #[serde(skip)]
    pub action: Option<crate::Fix>,
}

impl Check {
    pub(crate) fn new(name: &'static str, status: Status, detail: impl Into<String>) -> Check {
        Check {
            name,
            status,
            detail: detail.into(),
            fix: None,
            action: None,
        }
    }

    fn with(mut self, fix: crate::Fix) -> Check {
        self.fix = Some(fix.describe());
        self.action = Some(fix);
        self
    }
}

/// What [`Ferro::doctor`] looks at. Some are only told when there is something to say.
pub const CHECKS: [&str; 38] = [
    "system",
    "directories",
    "profile",
    "configuration",
    "database",
    "PATH",
    "registries",
    "taps",
    "signatures",
    "policy",
    "withdrawn",
    "packages",
    "followed",
    "projects",
    "leaving",
    "missing",
    "links",
    "shell",
    "halfway",
    "unlinked",
    "libraries",
    "last-intel",
    "official-catalog",
    "homebrew-catalog",
    "conflicts",
    "unmanaged",
    "dependencies",
    "architecture",
    "permissions",
    "leftovers",
    "disk",
    "transactions",
    "recovered",
    "quarantine",
    "cache",
    "build-tools",
    "build-isolation",
    "services",
];

/// The check called `name`: as FERRO calls it, or as Homebrew calls the one that looks at the
/// same thing.
pub fn check_named(name: &str) -> Option<&'static str> {
    let name = name.to_lowercase().replace(['_', ' '], "-");
    let name = name.strip_prefix("check-").unwrap_or(&name);
    let name = match name {
        "missing-deps" => "missing",
        "for-broken-symlinks" => "links",
        "for-unlinked-but-not-keg-only" => "unlinked",
        "deprecated-disabled" | "cask-deprecated-disabled" | "deleted-formula" => "leaving",
        "user-path-1" | "user-path-2" | "user-path-3" | "brew-path" => "shell",
        "exist-directories" | "access-directories" => "directories",
        name => name,
    };
    CHECKS
        .into_iter()
        .find(|check| check.eq_ignore_ascii_case(name))
}

impl Ferro {
    /// Every check, in the order they are shown.
    pub fn doctor(&self) -> Vec<Check> {
        let checks = self.every_check();
        for check in &checks {
            debug_assert!(check_named(check.name).is_some(), "{}", check.name);
        }
        checks
    }

    fn every_check(&self) -> Vec<Check> {
        let mut checks = vec![Check::new(
            "system",
            Status::Ok,
            format!("{} is supported", self.platform),
        )];

        // Directories: present and writable by this user.
        let unusable: Vec<String> = self
            .paths
            .directories()
            .into_iter()
            .filter(|(_, dir)| !dir.is_dir() || !ferro_platform::is_writable(dir))
            .map(|(_, dir)| dir.display().to_string())
            .collect();
        checks.push(if unusable.is_empty() {
            Check::new(
                "directories",
                Status::Ok,
                format!("{} is in place and writable", self.paths.root.display()),
            )
        } else {
            Check::new(
                "directories",
                Status::Failure,
                format!("missing or not writable: {}", unusable.join(", ")),
            )
            .with(crate::Fix::CreateDirectories)
        });

        checks.push(Check::new(
            "profile",
            Status::Ok,
            match &self.paths.profile {
                Some(name) => format!("isolated profile {name} ({})", self.paths.root.display()),
                None => "the default environment".to_owned(),
            },
        ));
        checks.push(Check::new(
            "configuration",
            Status::Ok,
            if self.paths.config_file().is_file() {
                format!("{} is valid", self.paths.config_file().display())
            } else {
                "default settings (no config.toml yet)".to_owned()
            },
        ));

        checks.push(match self.db.check_integrity() {
            Ok(Ok(())) => Check::new(
                "database",
                Status::Ok,
                format!(
                    "intact, schema {}",
                    self.db.schema_version().unwrap_or_default()
                ),
            ),
            Ok(Err(report)) => {
                Check::new("database", Status::Failure, format!("damaged: {report}"))
            }
            Err(error) => Check::new("database", Status::Failure, error.to_string()),
        });

        // The commands are only found when bin/ is on the PATH.
        let bin = self.paths.bin();
        checks.push(if ferro_platform::path_contains(&bin)
            || ferro_platform::path_contains(&self.paths.active_bin())
        {
            Check::new("PATH", Status::Ok, format!("{} is on your PATH", bin.display()))
        } else {
            Check::new(
                "PATH",
                Status::Warning,
                format!(
                    "{0} is not on your PATH: add `export PATH=\"{0}:$PATH\"` to your shell profile",
                    if self.paths.profile.is_some() {
                        self.paths.active_bin()
                    } else {
                        bin.clone()
                    }
                    .display()
                ),
            )
        });

        let registries = self.registries.registries();
        let formulas: usize = registries.iter().map(|(_, count)| count).sum();
        checks.push(if self.registries.warnings().is_empty() {
            Check::new(
                "registries",
                Status::Ok,
                format!(
                    "{} registr{}, {formulas} formulas",
                    registries.len(),
                    if registries.len() == 1 { "y" } else { "ies" }
                ),
            )
        } else {
            Check::new(
                "registries",
                Status::Warning,
                format!(
                    "{} problem(s): {}",
                    self.registries.warnings().len(),
                    self.registries.warnings().join("; ").replace('\n', " ")
                ),
            )
        });

        checks.push(self.check_official());
        if let Some(day) = self.brew_mirrored() {
            let of = format!("of {day}, from the mirror: only it was asked");
            checks.push(Check::new("homebrew catalog", Status::Ok, of));
        }
        checks.extend(self.check_withdrawn());

        // A registry added with `ferro tap add` whose files are gone.
        let broken_taps: Vec<String> = self
            .db
            .taps()
            .unwrap_or_default()
            .into_iter()
            .filter(|tap| !ferro_registry::is_registry(&self.paths.registries().join(&tap.name)))
            .map(|tap| format!("{} ({})", tap.name, tap.source))
            .collect();
        if !broken_taps.is_empty() {
            checks.push(Check::new(
                "taps",
                Status::Warning,
                format!(
                    "unreadable: {}: run `ferro update`, or `ferro tap remove` them",
                    broken_taps.join(", ")
                ),
            ));
        }

        // Signed registries: each signature holds, and none expires soon.
        let signed: Vec<_> = self
            .db
            .taps()
            .unwrap_or_default()
            .into_iter()
            .filter(|tap| tap.key.is_some())
            .collect();
        if !signed.is_empty() || self.config.security.require_signatures {
            let soon = ferro_db::now() + 14 * 86_400;
            let mut invalid = Vec::new();
            let mut expiring = Vec::new();
            for tap in &signed {
                match self.check(tap) {
                    Ok(verified) => {
                        if ferro_model::parse_date(&verified.expires).is_some_and(|at| at <= soon) {
                            expiring.push(format!("{} (until {})", tap.name, verified.expires));
                        }
                    }
                    Err(error) => invalid.push(format!("{}: {error}", tap.name)),
                }
            }
            let required = if self.config.security.require_signatures {
                ", unsigned registries are not used"
            } else {
                ""
            };
            checks.push(if !invalid.is_empty() {
                Check::new(
                    "signatures",
                    Status::Failure,
                    format!("not used, the signature fails: {}", invalid.join("; ")),
                )
            } else if !expiring.is_empty() {
                Check::new(
                    "signatures",
                    Status::Warning,
                    format!(
                        "expiring within 14 days, the registry must be signed again: {}",
                        expiring.join(", ")
                    ),
                )
            } else {
                Check::new(
                    "signatures",
                    Status::Ok,
                    format!(
                        "{} signed registr{} verified{required}",
                        signed.len(),
                        if signed.len() == 1 { "y" } else { "ies" }
                    ),
                )
            });
        }

        checks.push(self.check_packages());
        checks.extend(self.check_followed());
        checks.extend(self.check_projects());
        checks.extend(self.check_leaving());
        checks.extend(self.check_brew_kegs());
        checks.extend(self.check_libraries());
        checks.extend(self.check_last_intel());
        checks.extend(self.check_brew_gone());
        checks.extend(self.diagnose());

        // An operation that never finished: FERRO was interrupted.
        let interrupted: Vec<String> = self
            .db
            .history(200)
            .unwrap_or_default()
            .into_iter()
            .filter(|record| record.status == TransactionStatus::Started)
            .map(|record| format!("#{} {} {}", record.id, record.action, record.package))
            .collect();
        let leftovers = std::fs::read_dir(self.paths.tmp())
            .map(|entries| entries.flatten().count())
            .unwrap_or(0);
        checks.push(if interrupted.is_empty() && leftovers == 0 {
            Check::new("transactions", Status::Ok, "no interrupted operation")
        } else {
            Check::with(Check::new(
                "transactions",
                Status::Warning,
                format!(
                    "{} interrupted operation(s){}, {leftovers} leftover(s) in {}: run `ferro cleanup`, then the operation again",
                    interrupted.len(),
                    if interrupted.is_empty() { String::new() } else { format!(" ({})", interrupted.join(", ")) },
                    self.paths.tmp().display()
                ),
            ), crate::Fix::Cleanup)
        });

        let recovered = self.paths.recovered();
        if std::fs::read_dir(&recovered).is_ok_and(|mut entries| entries.next().is_some()) {
            checks.push(Check::new(
                "recovered",
                Status::Warning,
                format!(
                    "files an interruption left, or that `--force` took the place of, are kept in {}: take what you need, then remove it",
                    recovered.display()
                ),
            ));
        }

        // The tools packages may be built with.
        let tools: Vec<String> = [
            ("cargo", "--version"),
            ("make", "--version"),
            ("cmake", "--version"),
            ("meson", "--version"),
        ]
        .into_iter()
        .filter_map(|(tool, flag)| ferro_build::tool_version(tool, flag).map(|_| tool.to_owned()))
        .collect();
        checks.push(Check::new(
            "build tools",
            Status::Ok,
            match (self.config.build.enabled, tools.is_empty()) {
                (false, _) => "building from source is turned off".to_owned(),
                (true, true) => "none found: only precompiled packages can be installed".to_owned(),
                (true, false) => tools.join(", "),
            },
        ));
        if self.config.build.enabled {
            let sandbox = self.config.build.sandbox;
            checks.push(match (sandbox, ferro_build::Isolation::detect()) {
                (ferro_config::Sandbox::Off, _) => Check::new(
                    "build isolation",
                    Status::Warning,
                    "off (build.sandbox): builds run with your rights".to_owned(),
                ),
                (_, Ok(isolation)) => Check::new(
                    "build isolation",
                    Status::Ok,
                    format!(
                        "{isolation}: no network, writes only in the build directory, reads only the system and its toolchains"
                    ),
                ),
                (ferro_config::Sandbox::Required, Err(reason)) => Check::new(
                    "build isolation",
                    Status::Warning,
                    format!(
                        "unavailable ({reason}): packages are not built from source{} (precompiled ones install as usual)",
                        if cfg!(target_os = "linux") {
                            " until bubblewrap is installed"
                        } else {
                            ""
                        }
                    ),
                ),
                (ferro_config::Sandbox::Auto, Err(reason)) => Check::new(
                    "build isolation",
                    Status::Warning,
                    format!(
                        "unavailable ({reason}): builds run with your rights{}",
                        if cfg!(target_os = "linux") {
                            "; install bubblewrap to isolate them"
                        } else {
                            ""
                        }
                    ),
                ),
            });
        }

        // Services: only when an installed package has one.
        if let Ok(services) = self.services()
            && !services.is_empty()
        {
            let manager = self.service_manager();
            let failed: Vec<&str> = services
                .iter()
                .filter(|s| s.state == "failed")
                .map(|s| s.package.as_str())
                .collect();
            checks.push(match manager.available() {
                Err(error) => Check::new(
                    "services",
                    Status::Warning,
                    format!("{} package(s) have a service, and {error}", services.len()),
                ),
                Ok(()) if !failed.is_empty() => Check::new(
                    "services",
                    Status::Failure,
                    format!(
                        "not running: {} (see `ferro services info`)",
                        failed.join(", ")
                    ),
                ),
                Ok(()) => Check::new(
                    "services",
                    Status::Ok,
                    format!(
                        "{manager}: {} running, {} stopped",
                        services.iter().filter(|s| s.state == "running").count(),
                        services.iter().filter(|s| s.state == "stopped").count()
                    ),
                ),
            });
        }

        let usage = ArtifactCache::new(self.paths.cache()).usage();
        checks.push(Check::new(
            "cache",
            Status::Ok,
            format!(
                "{} artifact(s), {:.1} MB{}",
                usage.files,
                usage.bytes as f64 / 1_048_576.0,
                if self.config.cache.enabled {
                    ""
                } else {
                    " (disabled)"
                }
            ),
        ));
        checks
    }

    /// The installed versions their registry withdrew. FERRO takes none of them away: there
    /// is nothing for `--fix`.
    fn check_withdrawn(&self) -> Option<Check> {
        let withdrawn = match self.withdrawn() {
            Ok(withdrawn) => withdrawn,
            Err(error) => {
                return Some(Check::new("withdrawn", Status::Failure, error.to_string()));
            }
        };
        let dangerous =
            |w: &WithdrawnPackage| w.withdrawal.severity == WithdrawalSeverity::Dangerous;
        let status = match withdrawn.iter().any(dangerous) {
            true => Status::Failure,
            false => Status::Warning,
        };
        let told: Vec<String> = withdrawn.iter().map(WithdrawnPackage::line).collect();
        (!told.is_empty()).then(|| Check::new("withdrawn", status, told.join("; ")))
    }

    /// The packages that get no newer version any more, if any. Those that were withdrawn
    /// are told apart.
    fn check_followed(&self) -> Option<Check> {
        let unfollowed = self.unfollowed().unwrap_or_default();
        (!unfollowed.is_empty()).then(|| {
            let detail = crate::Unfollowed::lines(&unfollowed).join("; ");
            Check::new("followed", Status::Warning, detail)
        })
    }

    /// Every installed package has its files, and every command leads to them.
    fn check_packages(&self) -> Check {
        let packages = match self.db.all_installed() {
            Ok(packages) => packages,
            Err(error) => return Check::new("packages", Status::Failure, error.to_string()),
        };
        let kept = match self.db.all_kept() {
            Ok(kept) => kept,
            Err(error) => return Check::new("packages", Status::Failure, error.to_string()),
        };
        let mut problems = Vec::new();
        let mut broken: Vec<&InstalledPackage> = Vec::new();
        for (at, package) in packages.iter().chain(&kept).enumerate() {
            let directory = self.paths.package_dir(&package.name, &package.version);
            let mut damaged = |problem: String| {
                // A version kept beside is not installed again with the others.
                if at < packages.len() {
                    problems.push(format!("{}: {problem}", package.name));
                    if broken.last().is_none_or(|last| last.name != package.name) {
                        broken.push(package);
                    }
                } else {
                    let id = kept_id(package);
                    problems.push(format!(
                        "{id} (kept beside): {problem} (`ferro uninstall {id}` removes it)"
                    ));
                }
            };
            if !directory.is_dir() {
                damaged("its files are missing".to_owned());
                continue;
            }
            // In quarantine, its commands are off the PATH on purpose.
            let quarantined = self.db.quarantine(&package.name).ok().flatten().is_some();
            for command in package.bins.iter().filter(|_| !quarantined) {
                let link = self.paths.bin().join(command);
                let target = std::fs::read_link(&link).ok();
                let healthy = target.as_ref().is_some_and(|t| is_inside(t, &directory))
                    && ferro_platform::is_executable(&link);
                if !healthy {
                    damaged(format!("the command `{command}` is broken"));
                }
            }
        }
        if problems.is_empty() {
            Check::new(
                "packages",
                Status::Ok,
                if kept.is_empty() {
                    format!("{} installed, every command in place", packages.len())
                } else {
                    format!(
                        "{} installed and {} version(s) kept beside them, every command in place",
                        packages.len(),
                        kept.len()
                    )
                },
            )
        } else {
            let mut detail = problems.join("; ");
            let (mut again, mut commands) = (Vec::new(), Vec::new());
            let mut stuck = String::new();
            // What was withdrawn is told with what to do: it is not installed again.
            broken.retain(|package| self.withdrawal_of(package).is_none());
            for package in broken {
                match self.put_back(package) {
                    Ok(what) => {
                        again.push(package.name.clone());
                        commands.push(what);
                    }
                    Err(why) => stuck.push_str(&format!("; {}: {why}", package.name)),
                }
            }
            if !again.is_empty() {
                detail.push_str(&format!(
                    " (reinstall with `ferro install --force {}`)",
                    commands.join(" ")
                ));
            }
            detail.push_str(&stuck);
            let check = Check::new("packages", Status::Failure, detail);
            if again.is_empty() {
                check
            } else {
                check.with(crate::Fix::Reinstall(again))
            }
        }
    }
}
