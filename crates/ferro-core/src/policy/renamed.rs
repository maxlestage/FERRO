//! The names Homebrew gave to its packages one after the other: a rule written with one of them
//! covers the package all the same.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::SystemTime;

use super::Policy;
use crate::{Error, Ferro};

/// By its former name, the name each has now: the packages, then the applications.
type Names = [BTreeMap<String, String>; 2];

/// When the file of a catalog was written, and its size.
type Written = (SystemTime, u64);

/// The names of the last catalog that was read, and of when it is: a plan asks for hundreds.
#[derive(Debug, Default)]
pub(crate) struct Renamed(Mutex<Option<(Written, Arc<Names>)>>);

impl Ferro {
    /// The other names, now or before, of a package or an application that Homebrew itself
    /// publishes, for policies of which one names some. None as long as its catalog is not here.
    pub(crate) fn brew_other_names(
        &self,
        policies: &[&Policy],
        name: &str,
        application: bool,
    ) -> Vec<String> {
        let unnamed = |policy: &&Policy| {
            let packages = &policy.packages;
            let unnamed = packages.allow.is_empty() && packages.deny.is_empty();
            unnamed && policy.versions.deny.is_empty()
        };
        if policies.iter().all(unnamed) {
            return Vec::new();
        }
        match self.brew_renamed() {
            Ok(Some(names)) => other_names(&names[usize::from(application)], name),
            Ok(None) => Vec::new(),
            Err(error) => {
                tracing::warn!("the former names of {name} are not known: {error}");
                Vec::new()
            }
        }
    }

    fn brew_renamed(&self) -> Result<Option<Arc<Names>>, Error> {
        let store = self.brew_store(&self.brew_tag()?);
        let Ok(meta) = std::fs::metadata(store.index_file()) else {
            return Ok(None);
        };
        let is = (
            meta.modified().unwrap_or(SystemTime::UNIX_EPOCH),
            meta.len(),
        );
        let mut last = self
            .renamed
            .0
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        if let Some((of, names)) = &*last
            && *of == is
        {
            return Ok(Some(names.clone()));
        }
        let Some(index) = store.open()? else {
            return Ok(None);
        };
        let names = Arc::new([index.renamed(false)?, index.renamed(true)?]);
        *last = Some((is, names.clone()));
        Ok(Some(names))
    }
}

fn other_names(renamed: &BTreeMap<String, String>, name: &str) -> Vec<String> {
    let mut all = BTreeSet::from([name]);
    let mut now = name;
    while let Some(next) = renamed.get(now)
        && all.insert(next)
    {
        now = next;
    }
    // Then all that led to it, one from the other.
    loop {
        let before = all.len();
        for (former, now) in renamed {
            if all.contains(now.as_str()) {
                all.insert(former);
            }
        }
        if all.len() == before {
            break;
        }
    }
    all.remove(name);
    all.into_iter().map(str::to_owned).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_that_follow_one_another_are_all_found() {
        let renamed = [
            ("a", "b"),
            ("b", "c"),
            ("z", "c"),
            ("x", "y"),
            ("l", "m"),
            ("m", "l"),
        ];
        let renamed = renamed.map(|(a, b)| (a.to_owned(), b.to_owned())).into();
        for (name, others) in [
            ("c", &["a", "b", "z"][..]),
            ("a", &["b", "c", "z"]),
            ("y", &["x"]),
            ("l", &["m"]),
            ("n", &[]),
        ] {
            assert_eq!(other_names(&renamed, name), others, "{name}");
        }
    }
}
