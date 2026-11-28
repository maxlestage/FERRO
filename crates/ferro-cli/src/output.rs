//! What the user sees: plain lines, with colors on a terminal, or JSON.

use std::io::{IsTerminal, Write};

use ferro_config::{Color, Config};
use ferro_core::{Check, Info, Plan, Progress, Status, Step};
use ferro_model::{InstalledPackage, TransactionRecord, TransactionStatus, format_timestamp};
use serde_json::json;

const ORANGE: &str = "\x1b[1;38;5;208m";
const GREEN: &str = "\x1b[32m";
const YELLOW: &str = "\x1b[33m";
const RED: &str = "\x1b[1;31m";
const DIM: &str = "\x1b[2m";
const BOLD: &str = "\x1b[1m";
const RESET: &str = "\x1b[0m";

#[derive(Debug)]
pub struct Output {
    pub quiet: bool,
    pub json: bool,
    color: bool,
    /// The package whose download is being reported, and the last tenth shown.
    downloading: Option<(String, u64)>,
}

impl Output {
    pub fn new(quiet: bool, json: bool) -> Self {
        Output {
            quiet,
            json,
            color: colors_wanted(Color::Auto),
            downloading: None,
        }
    }

    pub fn configure(&mut self, config: &Config) {
        self.color = colors_wanted(config.ui.color);
    }

    fn paint(&self, style: &str, text: &str) -> String {
        if self.color {
            format!("{style}{text}{RESET}")
        } else {
            text.to_owned()
        }
    }

    /// A line of the result: shown unless JSON was asked for.
    pub fn line(&self, text: &str) {
        if !self.json {
            println!("{text}");
        }
    }

    /// A line about what is going on: left out with `--quiet` and `--json`.
    fn note(&self, text: &str) {
        if !self.quiet && !self.json {
            println!("{text}");
        }
    }

    /// A hint for a person, on standard error: the output stays usable by a script.
    fn hint(&self, text: &str) {
        if !self.quiet && !self.json {
            eprintln!("{text}");
        }
    }

    pub fn json(&self, value: &impl serde::Serialize) {
        match serde_json::to_string_pretty(value) {
            Ok(text) => println!("{text}"),
            Err(error) => eprintln!("error: {error}"),
        }
    }

    /// An error with its causes, on standard error.
    pub fn error(&self, error: &dyn std::error::Error) {
        if self.json {
            let mut causes = Vec::new();
            let mut source = error.source();
            while let Some(cause) = source {
                causes.push(cause.to_string());
                source = cause.source();
            }
            eprintln!(
                "{}",
                json!({ "error": error.to_string(), "causes": causes })
            );
            return;
        }
        eprintln!("{} {error}", self.paint(RED, "error:"));
        let mut source = error.source();
        while let Some(cause) = source {
            eprintln!("  {} {cause}", self.paint(DIM, "caused by:"));
            source = cause.source();
        }
    }

    pub fn banner(&self) {
        self.note(&self.paint(ORANGE, "FERRO"));
    }

    pub fn step(&self, text: &str) {
        self.note(&self.paint(DIM, text));
    }

    /// `✓ name   detail`.
    pub fn done(&self, name: &str, detail: &str) {
        self.note(&format!("{} {name:<12} {detail}", self.paint(GREEN, "✓")));
    }

    pub fn summary(&self, count: usize, verb: &str) {
        let noun = if count == 1 { "package" } else { "packages" };
        self.note(&self.paint(BOLD, &format!("{count} {noun} {verb}.")));
    }

    /// What an installation will do.
    pub fn plan(&self, plan: &Plan, dry_run: bool) {
        for (name, version) in &plan.already_installed {
            self.note(&format!("  {name} {version} is already installed"));
        }
        for step in &plan.steps {
            let package = &step.formula.package;
            let mut line = format!("  {} {} ({})", package.name, package.version, step.registry);
            if !step.explicit {
                line.push_str(", dependency");
            }
            if let Some(old) = &step.replaces {
                line.push_str(&format!(", replaces {old}"));
            }
            self.note(&line);
        }
        if !plan.missing_dependencies.is_empty() && !self.json {
            // Never silent: the packages will be installed without what they need.
            eprintln!(
                "{} installed without these dependencies, which are missing: {}",
                self.paint(YELLOW, "warning:"),
                plan.missing_dependencies.join(", ")
            );
        }
        if dry_run {
            let count = plan.steps.len();
            self.note(&self.paint(
                BOLD,
                &format!(
                    "Dry run: {count} package{} would be installed, nothing was changed.",
                    if count == 1 { "" } else { "s" }
                ),
            ));
        }
    }

    pub fn installed(&self, installed: &[InstalledPackage], plan: &Plan) {
        if installed.is_empty() && !plan.already_installed.is_empty() {
            self.note("Nothing to install.");
            return;
        }
        for package in installed {
            self.done(&package.name, &format!("{} installed", package.version));
        }
        self.summary(installed.len(), "installed successfully");
    }

    pub fn list(&self, packages: &[InstalledPackage], versions: bool, dependencies: bool) {
        for package in packages {
            let mut line = package.name.clone();
            if versions || dependencies {
                line = format!("{:<16} {}", package.name, package.version);
            }
            if dependencies {
                if !package.explicit {
                    line.push_str("  (dependency)");
                }
                if !package.dependencies.is_empty() {
                    line.push_str(&format!("  needs: {}", package.dependencies.join(", ")));
                }
            }
            self.line(line.trim_end());
        }
        if packages.is_empty() {
            self.hint("No package is installed yet: try `ferro install ripgrep`.");
        }
    }

    pub fn info(&self, info: &Info) {
        let package = &info.formula.package;
        self.line(&self.paint(BOLD, &format!("{} {}", package.name, package.version)));
        self.line(&package.description);
        let row = |label: &str, value: String| self.line(&format!("{label:<14} {value}"));
        if let Some(homepage) = &package.homepage {
            row("Homepage:", homepage.clone());
        }
        if let Some(license) = &package.license {
            row("License:", license.clone());
        }
        row("Registry:", info.registry.clone());
        if !package.categories.is_empty() {
            row("Categories:", package.categories.join(", "));
        }
        let os: Vec<String> = info
            .formula
            .platform
            .os
            .iter()
            .map(ToString::to_string)
            .collect();
        let arch: Vec<String> = info
            .formula
            .platform
            .arch
            .iter()
            .map(ToString::to_string)
            .collect();
        row(
            "Platforms:",
            format!("{} · {}", os.join(", "), arch.join(", ")),
        );
        let needs = &info.formula.dependencies.packages;
        row(
            "Dependencies:",
            if needs.is_empty() {
                "none".to_owned()
            } else {
                needs.join(", ")
            },
        );
        row("Commands:", info.formula.install.bin.join(", "));
        match &info.binary {
            Some(binary) => {
                row("Artifact:", binary.url.clone());
                row("SHA-256:", binary.sha256.clone());
            }
            None => row(
                "Artifact:",
                format!("no precompiled binary for {}", info.platform),
            ),
        }
        row(
            "Status:",
            match &info.installed {
                Some(installed) => format!(
                    "installed ({}, {})",
                    installed.version,
                    format_timestamp(installed.installed_at)
                ),
                None => "not installed".to_owned(),
            },
        );
    }

    pub fn history(&self, history: &[TransactionRecord]) {
        for record in history {
            let status = match record.status {
                TransactionStatus::Committed => self.paint(GREEN, "done"),
                TransactionStatus::Failed => self.paint(RED, "failed"),
                TransactionStatus::Started => self.paint(YELLOW, "interrupted"),
            };
            self.line(&format!(
                "#{:<4} {}  {:<9} {} {}  {status}",
                record.id,
                format_timestamp(record.started_at),
                record.action,
                record.package,
                record.version
            ));
            if let Some(detail) = &record.detail {
                self.line(&format!("      {}", self.paint(DIM, detail)));
            }
        }
        if history.is_empty() {
            self.hint("No operation yet.");
        }
    }

    pub fn doctor(&self, checks: &[Check]) {
        for check in checks {
            let mark = match check.status {
                Status::Ok => self.paint(GREEN, "✓"),
                Status::Warning => self.paint(YELLOW, "!"),
                Status::Failure => self.paint(RED, "✗"),
            };
            self.line(&format!("{mark} {:<14} {}", check.name, check.detail));
        }
        let failures = checks
            .iter()
            .filter(|c| c.status == Status::Failure)
            .count();
        let warnings = checks
            .iter()
            .filter(|c| c.status == Status::Warning)
            .count();
        self.line(&self.paint(
            BOLD,
            &match (failures, warnings) {
                (0, 0) => "Your system is ready to forge.".to_owned(),
                (0, w) => format!("Your system is ready to forge, with {w} warning(s)."),
                (f, _) => format!("{f} problem(s) to fix."),
            },
        ));
    }

    pub fn settings(&self, settings: &[(&'static str, String)]) {
        for (key, value) in settings {
            self.line(&format!("{key} = {value}"));
        }
    }
}

/// Colors when they are forced, or when the output is a terminal that wants them.
fn colors_wanted(setting: Color) -> bool {
    match setting {
        Color::Always => true,
        Color::Never => false,
        Color::Auto => std::io::stdout().is_terminal() && std::env::var_os("NO_COLOR").is_none(),
    }
}

impl Progress for Output {
    fn step(&mut self, package: &str, step: Step) {
        self.downloading = None;
        let text = match step {
            Step::Download => format!("Downloading {package}..."),
            Step::Cached => format!("Using the cached artifact of {package}"),
            Step::Verify => format!("Verifying integrity of {package}..."),
            Step::Extract => return,
            Step::Install => format!("Installing {package}..."),
        };
        Output::step(self, &text);
    }

    fn downloading(&mut self, package: &str, received: u64, total: Option<u64>) {
        // A progress line on a terminal only, updated every tenth of the file.
        if self.quiet || self.json || !std::io::stdout().is_terminal() {
            return;
        }
        let Some(total) = total.filter(|t| *t > 0) else {
            return;
        };
        let tenth = received * 10 / total;
        let known = self.downloading.as_ref();
        if known.is_some_and(|(name, shown)| name == package && *shown == tenth) {
            return;
        }
        self.downloading = Some((package.to_owned(), tenth));
        print!(
            "\r  {:>5.1} / {:.1} MB",
            received as f64 / 1_048_576.0,
            total as f64 / 1_048_576.0
        );
        if received >= total {
            println!();
        }
        let _ = std::io::stdout().flush();
    }
}

/// The result of `ferro install`, for `--json`.
pub fn plan_json(plan: &Plan, installed: &[InstalledPackage]) -> serde_json::Value {
    json!({
        "planned": plan.steps.iter().map(|step| json!({
            "name": step.formula.package.name,
            "version": step.formula.package.version,
            "registry": step.registry,
            "explicit": step.explicit,
            "replaces": step.replaces,
        })).collect::<Vec<_>>(),
        "already_installed": plan.already_installed.iter().map(|(name, version)| json!({
            "name": name,
            "version": version,
        })).collect::<Vec<_>>(),
        "missing_dependencies": plan.missing_dependencies,
        "installed": installed,
    })
}

/// The result of `ferro info`, for `--json`.
pub fn info_json(info: &Info) -> serde_json::Value {
    json!({
        "formula": info.formula,
        "registry": info.registry,
        "platform": info.platform,
        "binary": info.binary,
        "installed": info.installed,
    })
}
