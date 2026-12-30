//! `ferro services`: packages that run in the background, through the service
//! manager of the system (see `ferro-services`).

use std::path::PathBuf;

use ferro_model::{Formula, InstalledPackage};
use ferro_services::{Hardening, Manager, Restart, ServiceError, Spec, State};
use serde::Serialize;

use crate::{Error, Ferro};

/// A service of an installed package.
#[derive(Clone, PartialEq, Eq, Debug, Serialize)]
pub struct ServiceInfo {
    pub package: String,
    pub version: String,
    /// The command, as it runs.
    pub command: Vec<String>,
    pub restart: String,
    /// `running`, `failed` (started, not running now) or `stopped`.
    pub state: String,
    /// The file the service manager reads.
    pub file: PathBuf,
    pub log: PathBuf,
    /// How its manager confines it (`full` or `basic`), once started; `None`
    /// when it is not, or was started by a FERRO older than 0.31.
    pub hardening: Option<String>,
}

/// What a service never sees, in the home directory: keys and credentials.
const SECRETS: [&str; 11] = [
    ".ssh",
    ".gnupg",
    ".aws",
    ".azure",
    ".config/gcloud",
    ".config/gh",
    ".kube",
    ".docker/config.json",
    ".netrc",
    ".cargo/credentials.toml",
    "Library/Keychains",
];

pub(crate) fn refused(package: &str, reason: &str) -> Error {
    Error::ServiceRefused(format!("the service of {package} cannot start: {reason}"))
}

/// What is said of a service that goes on against the policy.
pub(crate) fn breaks(package: &str, reason: &str) -> String {
    format!(
        "the service of {package} goes on, as it was started before: {reason}. `ferro services stop {package}` stops it"
    )
}

impl Ferro {
    /// The name the service of `package` has for the service manager: the package
    /// itself in the default environment, `<profile>-<package>` in an isolated
    /// profile (two profiles can run the same package).
    pub(crate) fn service_name(&self, package: &str) -> String {
        match &self.paths.profile {
            Some(profile) => format!("{profile}-{package}"),
            None => package.to_owned(),
        }
    }

    /// The service manager of this system (reachable or not).
    pub fn service_manager(&self) -> Manager {
        let home = std::env::var_os("HOME").map_or_else(|| self.paths.root.clone(), PathBuf::from);
        Manager::for_system(&home)
    }

    fn installed_service(&self, name: &str) -> Result<(InstalledPackage, Formula), Error> {
        let package = self.db.installed(name)?.ok_or_else(|| {
            Error::Install(ferro_installer::InstallError::NotInstalled {
                name: name.to_owned(),
            })
        })?;
        let formula = package
            .formula
            .as_deref()
            .and_then(|text| ferro_formula::parse_kept(text, name).ok())
            .filter(|formula| formula.service.is_some())
            .ok_or_else(|| Error::NoService(name.to_owned()))?;
        Ok((package, formula))
    }

    /// How the service of a package runs: its command through `~/.ferro/bin` (so
    /// that an upgrade keeps it working), in `~/.ferro/var/<package>`.
    fn spec(&self, package: &InstalledPackage, formula: &Formula) -> Option<Spec> {
        let service = formula.service.as_ref()?;
        let (program, args) = service.command.split_first()?;
        let home = std::env::var_os("HOME").map_or_else(|| self.paths.root.clone(), PathBuf::from);
        Some(Spec {
            package: self.service_name(&package.name),
            description: package.description.clone(),
            program: self.paths.bin().join(program),
            args: args.to_vec(),
            restart: Restart::parse(&service.restart),
            environment: service.environment.clone(),
            directory: self.paths.root.join("var").join(&package.name),
            log: self.paths.logs().join(format!("{}.log", package.name)),
            hardening: match self.config.services.hardening {
                ferro_config::ServiceHardening::Full => Hardening::Full,
                ferro_config::ServiceHardening::Basic => Hardening::Basic,
            },
            secrets: SECRETS.iter().map(|path| home.join(path)).collect(),
            home,
        })
    }

    fn describe_service(
        &self,
        manager: &Manager,
        package: &InstalledPackage,
        formula: &Formula,
    ) -> Option<ServiceInfo> {
        let spec = self.spec(package, formula)?;
        let mut command = vec![spec.program.display().to_string()];
        command.extend(spec.args.iter().cloned());
        Some(ServiceInfo {
            state: manager.state(&self.service_name(&package.name)).to_string(),
            file: manager.file(&self.service_name(&package.name)),
            restart: formula
                .service
                .as_ref()
                .map(|s| s.restart.clone())
                .unwrap_or_default(),
            package: package.name.clone(),
            version: package.version.clone(),
            command,
            log: spec.log,
            hardening: manager
                .hardening(&self.service_name(&package.name))
                .map(|h| h.to_string()),
        })
    }

    /// The installed packages that have a service, and what each one is doing.
    pub fn services(&self) -> Result<Vec<ServiceInfo>, Error> {
        let manager = self.service_manager();
        let mut services = Vec::new();
        for package in self.db.all_installed()? {
            let Some(formula) = package
                .formula
                .as_deref()
                .and_then(|text| ferro_formula::parse_kept(text, &package.name).ok())
            else {
                continue;
            };
            if let Some(info) = self.describe_service(&manager, &package, &formula) {
                services.push(info);
            }
        }
        Ok(services)
    }

    /// The service of a package, and the file the manager would read for it.
    pub fn service_info(&self, name: &str) -> Result<(ServiceInfo, String), Error> {
        let (package, formula) = self.installed_service(name)?;
        let manager = self.service_manager();
        let spec = self
            .spec(&package, &formula)
            .ok_or_else(|| Error::NoService(name.to_owned()))?;
        let info = self
            .describe_service(&manager, &package, &formula)
            .ok_or_else(|| Error::NoService(name.to_owned()))?;
        Ok((info, manager.render(&spec)))
    }

    /// Starts the service of a package (restarts it when it runs), now and at every
    /// login, until it is stopped.
    pub fn service_start(&mut self, name: &str) -> Result<ServiceInfo, Error> {
        if let Some(reason) = self.policy_service_refusal() {
            return Err(refused(name, &reason));
        }
        // Another FERRO could be replacing the package, or removing it.
        self.lock()?;
        let (package, formula) = self.installed_service(name)?;
        let manager = self.service_manager();
        manager.available()?;
        let spec = self
            .spec(&package, &formula)
            .ok_or_else(|| Error::NoService(name.to_owned()))?;
        // What the policy requires is not given up for what this system can do.
        let not_hardened = self.policy_not_hardened();
        let least = match not_hardened {
            Some(_) => Hardening::Full,
            None => Hardening::Basic,
        };
        let hardening =
            manager
                .start(&spec, least)
                .map_err(|error| match (error, &not_hardened) {
                    (ServiceError::NotHardened(_), Some(reason)) => refused(name, reason),
                    (error, _) => error.into(),
                })?;
        if hardening != spec.hardening {
            tracing::warn!(
                package = name,
                "this system gives services no namespace: started with the {hardening} hardening only"
            );
        }
        self.service_info(name).map(|(info, _)| info)
    }

    /// Stops the service of a package: it no longer starts at login. Whatever another FERRO
    /// does meanwhile, and where nothing can be written too.
    pub fn service_stop(&self, name: &str) -> Result<ServiceInfo, Error> {
        let (package, formula) = self.installed_service(name)?;
        let manager = self.service_manager();
        if manager.file(&self.service_name(name)).is_file() {
            manager.available()?;
            manager.stop(&self.service_name(name))?;
        }
        self.describe_service(&manager, &package, &formula)
            .ok_or_else(|| Error::NoService(name.to_owned()))
    }

    /// Before a package goes: its service, if FERRO started it, is stopped.
    pub(crate) fn stop_service_of(&self, name: &str) -> Result<(), Error> {
        let manager = self.service_manager();
        if manager.file(&self.service_name(name)).is_file() {
            manager.available()?;
            manager.stop(&self.service_name(name))?;
        }
        Ok(())
    }

    /// After a package was installed again (an upgrade): its service, if FERRO
    /// started it, starts again with the new version.
    pub(crate) fn refresh_service_of(&self, package: &InstalledPackage) {
        let manager = self.service_manager();
        if manager.state(&self.service_name(&package.name)) == State::Stopped {
            return;
        }
        let refreshed = self
            .installed_service(&package.name)
            .ok()
            .and_then(|(package, formula)| self.spec(&package, &formula))
            // Without its new version it would run the old one: refusing would only be worse.
            .map(|spec| manager.start(&spec, Hardening::Basic));
        let given = match refreshed {
            Some(Err(error)) => {
                tracing::warn!(package = package.name, %error, "the service could not be restarted");
                return;
            }
            Some(Ok(given)) => given,
            None => return,
        };
        let less = || {
            self.policy_not_hardened()
                .filter(|_| given != Hardening::Full)
        };
        if let Some(reason) = self.policy_service_refusal().or_else(less) {
            tracing::warn!("{}", breaks(&package.name, &reason));
        }
    }
}
