//! `ferro clean`: everything that can go, counted before anything goes. Nothing is
//! removed without being shown first and accepted, and only what FERRO can put back
//! or does not need: leftovers of interrupted operations, cached artifacts nothing
//! needs, dependencies nothing needs any more, snapshots beyond `snapshots.keep`;
//! with `--deep`, the artifacts of installed packages too (downloaded again when
//! needed), FERRO's Cargo cache for builds and the build logs.

use std::fs;
use std::path::PathBuf;

use ferro_cache::ArtifactCache;
use serde::Serialize;

use crate::maintain::{Left, remove, size_of};
use crate::{Error, Ferro};

/// One kind of thing that can go.
#[derive(Clone, PartialEq, Eq, Debug, Serialize)]
pub struct CleanItem {
    /// `leftovers`, `cache`, `orphans`, `snapshots`, `build-cache`, `logs`.
    pub kind: &'static str,
    /// What they are, in a few words.
    pub label: String,
    pub count: usize,
    pub bytes: u64,
}

/// What `ferro clean` would remove.
#[derive(Clone, PartialEq, Eq, Debug, Default, Serialize)]
pub struct CleanPlan {
    pub deep: bool,
    pub items: Vec<CleanItem>,
    /// The dependencies nothing needs any more that stay.
    pub left: Vec<Left>,
    #[serde(skip)]
    orphans: Vec<(String, u64)>,
    #[serde(skip)]
    paths: Vec<PathBuf>,
}

/// What `ferro clean` did.
#[derive(Clone, PartialEq, Eq, Debug, Default, Serialize)]
pub struct Cleaned {
    /// In bytes.
    pub freed: u64,
    pub left: Vec<Left>,
}

impl CleanPlan {
    pub fn total(&self) -> u64 {
        self.items.iter().map(|item| item.bytes).sum()
    }

    pub fn is_empty(&self) -> bool {
        self.items.iter().all(|item| item.count == 0)
    }
}

impl Ferro {
    /// What can go, and how much space it holds.
    pub fn plan_clean(&self, deep: bool) -> Result<CleanPlan, Error> {
        let mut plan = CleanPlan {
            deep,
            ..CleanPlan::default()
        };
        let push = |plan: &mut CleanPlan, kind, label: String, count: usize, bytes| {
            if count > 0 {
                plan.items.push(CleanItem {
                    kind,
                    label,
                    count,
                    bytes,
                });
            }
        };

        // Leftovers of interrupted operations, unfinished downloads.
        let leftovers: Vec<PathBuf> = [self.paths.tmp(), self.paths.downloads()]
            .iter()
            .flat_map(|dir| {
                fs::read_dir(dir)
                    .into_iter()
                    .flatten()
                    .flatten()
                    .map(|e| e.path())
            })
            .filter(|path| !ferro_installer::is_displaced(path))
            .collect();
        let bytes = leftovers.iter().map(|p| size_of(p)).sum();
        push(
            &mut plan,
            "leftovers",
            "leftovers of interrupted operations".to_owned(),
            leftovers.len(),
            bytes,
        );

        // Cached artifacts: those nothing needs, or all of them.
        let kept = self.kept_digests()?;
        let (count, bytes) = ArtifactCache::new(self.paths.cache())
            .entries()
            .into_iter()
            .filter(|(digest, _, _)| deep || kept.lets_go(digest))
            .fold((0, 0), |(c, b), (_, _, bytes)| (c + 1, b + bytes));
        push(
            &mut plan,
            "cache",
            if deep {
                "downloaded artifacts, those of installed packages included (downloaded again when needed)".to_owned()
            } else {
                "downloaded artifacts nothing needs".to_owned()
            },
            count,
            bytes,
        );

        // Dependencies nothing needs any more.
        let orphans = self.plan_autoremove()?;
        plan.left = orphans.left;
        plan.orphans = orphans
            .removed
            .into_iter()
            .map(|p| {
                let bytes = size_of(&self.paths.package_dir(&p.name, &p.version));
                (p.name, bytes)
            })
            .collect();
        let names: Vec<&str> = plan.orphans.iter().map(|(name, _)| name.as_str()).collect();
        let label = format!("dependencies nothing needs any more ({})", names.join(", "));
        let (count, bytes) = (names.len(), plan.orphans.iter().map(|(_, b)| b).sum());
        push(&mut plan, "orphans", label, count, bytes);

        // Snapshots beyond those kept.
        let expired = self.snapshots_expired()?;
        let bytes = expired.iter().map(|s| size_of(&s.path)).sum();
        push(
            &mut plan,
            "snapshots",
            format!(
                "snapshots beyond the {} most recent (snapshots.keep)",
                self.config.snapshots.keep
            ),
            expired.len(),
            bytes,
        );
        plan.paths.extend(expired.into_iter().map(|s| s.path));

        if deep {
            let build_cache = self.paths.root.join("build-cache");
            if build_cache.exists() {
                push(
                    &mut plan,
                    "build-cache",
                    "the Cargo cache of builds from source (fetched again when needed)".to_owned(),
                    1,
                    size_of(&build_cache),
                );
                plan.paths.push(build_cache);
            }
            let logs: Vec<PathBuf> = fs::read_dir(self.paths.logs())
                .into_iter()
                .flatten()
                .flatten()
                .map(|e| e.path())
                .filter(|p| {
                    let name = p.file_name().unwrap_or_default().to_string_lossy();
                    name.starts_with("build-") || name.starts_with("reproduce-")
                })
                .collect();
            let bytes = logs.iter().map(|p| size_of(p)).sum();
            push(
                &mut plan,
                "logs",
                "logs of past builds".to_owned(),
                logs.len(),
                bytes,
            );
            plan.paths.extend(logs);
        }
        Ok(plan)
    }

    /// Removes what the plan shows.
    pub fn clean(&mut self, plan: &CleanPlan) -> Result<Cleaned, Error> {
        let mut freed = 0;
        // What cannot be removed is said at the end: the rest is, all the same.
        let mut failed = None;
        // Leftovers and the cache, as `ferro cleanup` does (all of the cache: --deep).
        match self.cleanup(plan.deep, false) {
            Ok(report) => freed += report.bytes,
            Err(error @ Error::Io { .. }) => failed = Some(error),
            Err(error) => return Err(error),
        }
        // First, what needs no room on the disk to be removed.
        for path in &plan.paths {
            let bytes = size_of(path);
            ferro_platform::make_removable(path);
            match remove(path) {
                Ok(()) => freed += bytes,
                Err(error) => {
                    failed.get_or_insert(error);
                }
            }
        }
        let mut left = plan.left.clone();
        if !plan.orphans.is_empty() {
            // Those that were shown, and no other.
            let shown: Vec<&str> = plan.orphans.iter().map(|(name, _)| name.as_str()).collect();
            let done = self.autoremove_of(Some(&shown))?;
            for (name, bytes) in &plan.orphans {
                if done.removed.iter().any(|p| p.name == *name) {
                    freed += bytes;
                }
            }
            left = done.left;
        }
        match failed {
            Some(error) => Err(error),
            None => Ok(Cleaned { freed, left }),
        }
    }
}
