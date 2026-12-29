//! The policy, once this FERRO is the only one changing the installation: another command, or
//! a person, may have changed its file since a plan was made.

use ferro_brew::cask::CaskEntry;
use ferro_brew::plan::Plan as BrewPlan;

use super::{Asked, Policies};
use crate::{CaskPlan, Error, Ferro, Plan, PlanStep};

impl Ferro {
    /// Reads the files of the policies again. What was planned before is asked about again if
    /// one of them says something else.
    pub(crate) fn policy_again(&mut self) {
        let policies = Policies::read(&self.paths);
        if policies != self.policies {
            let told = self.policy_warning();
            self.policies = policies;
            self.policy_moved = true;
            if let Some(warning) = self
                .policy_warning()
                .filter(|now| Some(now) != told.as_ref())
            {
                tracing::warn!("{warning}");
            }
        }
    }

    /// Says, once for a command that installs, what there is to say of the policy that is
    /// followed.
    fn notice(&self) {
        if !self.policy_noticed.replace(true)
            && let Some(notice) = self.followed_notice()
        {
            tracing::warn!("{notice}");
        }
    }

    /// Refuses the plan that a policy changed since does not let in, before anything changes.
    pub(crate) fn still_allowed(&self, plan: &Plan) -> Result<(), Error> {
        self.notice();
        if !self.policy_moved {
            return Ok(());
        }
        for step in &plan.steps {
            let needed = !step.explicit && self.has_a_use(plan, step)?;
            let refused = self.policy_refusal(&step.registry, &step.formula, step.build, needed)?;
            if let Some(reason) = refused {
                return Err(Error::Policy {
                    name: step.formula.package.name.clone(),
                    reason,
                });
            }
        }
        for name in &plan.now_asked {
            self.check_ask_for(name)?;
        }
        Ok(())
    }

    /// Whether a package that nobody asks for is there, or is there for something.
    fn has_a_use(&self, plan: &Plan, step: &PlanStep) -> Result<bool, Error> {
        let name = &step.formula.package.name;
        let mut others = plan.steps.iter().map(|step| &step.formula);
        Ok(others.any(|formula| crate::plan::needs(formula, name))
            || self.db.installed(name)?.is_some()
            || !self.db.dependents(name)?.is_empty())
    }

    /// The same for the packages of Homebrew.
    pub(crate) fn brew_still_allowed(&self, plan: &BrewPlan) -> Result<(), Error> {
        self.notice();
        match self.policy_moved {
            true => self.brew_plan_allowed(plan),
            false => Ok(()),
        }
    }

    /// The same for its applications, and for the packages they need.
    pub(crate) fn casks_still_allowed(&self, plan: &CaskPlan) -> Result<(), Error> {
        self.notice();
        if !self.policy_moved {
            return Ok(());
        }
        self.brew_plan_allowed(&plan.packages)?;
        for step in &plan.steps {
            let there = self.cask_installed(&step.cask.token)?;
            let needed = !step.on_request || there.is_some_and(|here| !here.on_request);
            let tap = step.file.as_ref().map(|file| file.tap.as_str());
            self.cask_allowed(tap, &step.cask, needed)?;
        }
        Ok(())
    }

    /// Refuses an application that the policy does not let in.
    pub(crate) fn cask_allowed(
        &self,
        tap: Option<&str>,
        cask: &CaskEntry,
        needed: bool,
    ) -> Result<(), ferro_brew::BrewError> {
        let asked = Asked {
            registry: tap.unwrap_or(super::HOMEBREW),
            others: &self.brew_other_names(&self.policies(), &cask.token, true),
            ..Asked::application(&cask.token, &cask.version, needed)
        };
        let digest = crate::brewcask::has_digest(cask);
        let refused = self.brew_settings().forbids_cask_of(tap, cask);
        let refused = refused.or_else(|| tap.and_then(|tap| self.brew_tap_refusal(tap)));
        let refused = refused.or_else(|| self.brew_refusal(asked));
        match refused.or_else(|| self.vendor_refusal().filter(|_| !digest)) {
            Some(reason) => Err(ferro_brew::BrewError::Unavailable {
                name: cask.token.clone(),
                reason,
            }),
            None => Ok(()),
        }
    }
}
