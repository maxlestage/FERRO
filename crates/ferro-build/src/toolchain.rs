//! What a build was made with, written down: the system, the compiler, the linker, the
//! build tools and their versions, the variables that count. Kept with the package, and
//! compared when two builds are not the same.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::{Step, System};

/// The variables of the user a build keeps and that change what it makes.
const COUNTED: [&str; 5] = [
    "CC",
    "CXX",
    "PKG_CONFIG_PATH",
    "SDKROOT",
    "MACOSX_DEPLOYMENT_TARGET",
];

/// A tool of a build, and what it says of its version.
#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize)]
pub struct Tool {
    pub name: String,
    pub version: String,
}

/// A FERRO package a build used.
#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize)]
pub struct Package {
    pub name: String,
    pub version: String,
    /// The digest of all its files.
    pub digest: String,
}

/// How a build was made.
#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize)]
pub struct Record {
    /// The version of FERRO, which sets the conditions of a build.
    pub ferro: String,
    /// `linux x86_64, Ubuntu 24.04.1 LTS`.
    pub system: String,
    /// The build system: `cargo`, `make`…
    pub builder: String,
    pub tools: Vec<Tool>,
    pub variables: BTreeMap<String, String>,
    /// The settings of Cargo of the user it was given: their names, each with the start
    /// of a digest of its value. No credential, nor any value.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub settings: BTreeMap<String, String>,
    /// The packages its formula depends on, and those they depend on.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub packages: Vec<Package>,
    /// The files it made executable; `None` before its files are collected.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub executables: Option<Vec<String>>,
    /// `None`: with the rights of the user.
    pub isolation: Option<String>,
    pub jobs: usize,
    /// The date the build was told, that of its source.
    pub source_date: u64,
    /// Where the build saw its directory, its temporary directory, its Cargo cache and
    /// its home.
    pub paths: Vec<String>,
    /// Seconds since the Unix epoch.
    pub started_at: u64,
    pub finished_at: u64,
}

/// Something that is not the same in two builds.
#[derive(Clone, PartialEq, Eq, Debug, Serialize)]
pub struct Change {
    pub what: String,
    pub first: String,
    pub second: String,
}

/// The number of parallel jobs, among [the changes](Record::changes).
pub const JOBS: &str = "parallel jobs";

impl Record {
    /// What is not the same in the toolchain of `other`.
    pub fn changes(&self, other: &Record) -> Vec<Change> {
        let isolated = |record: &Record| {
            let how = record.isolation.as_deref().unwrap_or("none");
            // The version of the sandbox makes nothing of a package.
            how.split(' ').next().unwrap_or(how).to_owned()
        };
        let fixed = |record: &Record| {
            let mut all = BTreeMap::from([
                ("ferro".to_owned(), record.ferro.clone()),
                ("system".to_owned(), record.system.clone()),
                ("isolation".to_owned(), isolated(record)),
                (JOBS.to_owned(), record.jobs.to_string()),
            ]);
            all.extend(record.variables.clone());
            all.extend(record.settings.iter().map(|(name, digest)| {
                let value = match digest.as_str() {
                    "" => "set".to_owned(),
                    digest => format!("set (its value: {digest})"),
                };
                (format!("setting of Cargo {name}"), value)
            }));
            all.extend(record.packages.iter().map(|p| {
                let digest = p.digest.get(..12).unwrap_or(&p.digest);
                let value = format!("{} (its files: {digest})", p.version);
                (format!("package {}", p.name), value)
            }));
            let tools = record.tools.iter();
            all.extend(tools.map(|t| (t.name.clone(), t.version.clone())));
            all
        };
        let (first, second) = (fixed(self), fixed(other));
        let mut names: Vec<&String> = first.keys().chain(second.keys()).collect();
        names.sort();
        names.dedup();
        let value = |all: &BTreeMap<String, String>, name: &String| {
            all.get(name)
                .map_or_else(|| "none".to_owned(), Clone::clone)
        };
        names
            .into_iter()
            .map(|name| Change {
                what: name.clone(),
                first: value(&first, name),
                second: value(&second, name),
            })
            .filter(|change| change.first != change.second)
            .collect()
    }
}

/// The variables of the user that count, as they are.
pub(crate) fn counted() -> BTreeMap<String, String> {
    let value = |name: &str| Some((name.to_owned(), std::env::var(name).ok()?));
    COUNTED.into_iter().filter_map(value).collect()
}

/// Asks the tools a build of this kind uses for their versions, from inside the build:
/// what is written down is what the build finds, in its directory (`rust-toolchain.toml`)
/// and with its variables.
pub(crate) fn question(system: System) -> Step {
    // One line for each tool that is there: its name, a tab, the first line it says.
    let mut script = String::from(
        "ask() { name=$1; shift; command -v \"$1\" >/dev/null 2>&1 || return 0; \
         printf '%s\\t%s\\n' \"$name\" \"$(\"$@\" 2>&1 </dev/null | head -n 1)\"; }\n",
    );
    let rust = "ask cargo cargo --version\nask rustc rustc --version\n";
    let make = "ask make make --version\n";
    let cmake = "ask cmake cmake --version\nask ninja ninja --version\n";
    let meson = "ask meson meson --version\n";
    script.push_str(&match system {
        System::Cargo => rust.to_owned(),
        System::Make => make.to_owned(),
        System::Cmake => format!("{cmake}{make}"),
        System::Meson => format!("{meson}ask ninja ninja --version\n"),
        System::Custom => format!("{rust}{make}{cmake}{meson}"),
    });
    script.push_str(if cfg!(target_os = "macos") {
        // Without the developer tools, asking them would open a window to install them.
        "xcode-select -p >/dev/null 2>&1 || exit 0\n\
         ask cc ${CC:-cc} --version\nask c++ ${CXX:-c++} --version\nask ld ld -v\n\
         ask sdk xcrun --show-sdk-version\nask macos sw_vers -productVersion\n"
    } else {
        "ask cc ${CC:-cc} --version\nask c++ ${CXX:-c++} --version\nask ld ld --version\n\
         ask ar ar --version\nask libc ldd --version\n"
    });
    Step::shell(&script)
}

/// The answers to [`question`].
pub(crate) fn answers(text: &str) -> Vec<Tool> {
    text.lines()
        .filter_map(|line| line.split_once('\t'))
        .map(|(name, version)| Tool {
            name: name.to_owned(),
            version: version.trim().to_owned(),
        })
        .collect()
}

/// The system, as it calls itself.
pub(crate) fn system() -> String {
    let platform = format!("{} {}", std::env::consts::OS, std::env::consts::ARCH);
    let release = std::fs::read_to_string("/etc/os-release").unwrap_or_default();
    match release.lines().find_map(|l| l.strip_prefix("PRETTY_NAME=")) {
        Some(name) => format!("{platform}, {}", name.trim_matches('"')),
        None => platform,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn record() -> Record {
        Record {
            ferro: "1.0.0".to_owned(),
            system: "linux x86_64".to_owned(),
            builder: "make".to_owned(),
            tools: answers("cc\tcc 13.3.0\nld\tGNU ld 2.42\nnot an answer\n"),
            variables: BTreeMap::new(),
            settings: BTreeMap::new(),
            packages: Vec::new(),
            executables: None,
            isolation: Some("bubblewrap 0.9.0".to_owned()),
            jobs: 4,
            source_date: 0,
            paths: Vec::new(),
            started_at: 0,
            finished_at: 1,
        }
    }

    #[test]
    fn only_what_makes_a_package_is_a_change() {
        let first = record();
        assert_eq!(first.tools.len(), 2);
        let mut second = record();
        second.started_at = 100;
        second.paths.push("/x".to_owned());
        second.isolation = Some("bubblewrap 0.10.0".to_owned());
        second.executables = Some(Vec::new());
        assert_eq!(first.changes(&second), []);
        // The packages and the settings it was made with count, the same version of a
        // package with other files too.
        let package = |digest: &str| Package {
            name: "gen".to_owned(),
            version: "1.0.0".to_owned(),
            digest: digest.repeat(32),
        };
        let (mut one, mut other) = (record(), record());
        one.packages.push(package("ab"));
        other.packages.push(package("cd"));
        other
            .settings
            .insert("build.rustflags".to_owned(), "0123".to_owned());
        let changed: Vec<String> = one.changes(&other).into_iter().map(|c| c.what).collect();
        assert_eq!(changed, ["package gen", "setting of Cargo build.rustflags"]);
        second.jobs = 1;
        second.tools = answers("cc\tcc 14.1.0\nld\tGNU ld 2.42\n");
        second.variables = BTreeMap::from([("CC".to_owned(), "gcc-14".to_owned())]);
        second.isolation = None;
        let changes: Vec<_> = first
            .changes(&second)
            .into_iter()
            .map(|c| format!("{}: {} → {}", c.what, c.first, c.second))
            .collect();
        assert_eq!(
            changes,
            [
                "CC: none → gcc-14",
                "cc: cc 13.3.0 → cc 14.1.0",
                "isolation: bubblewrap → none",
                "parallel jobs: 4 → 1"
            ]
        );
    }
}
