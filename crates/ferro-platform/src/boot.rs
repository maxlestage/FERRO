//! Which start of the machine this is: what was written before another start may have
//! lost its end with the power, what was written during this one has not.

use std::sync::LazyLock;
use std::time::Duration;

/// A start of the machine.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Boot {
    /// Of its own to each start.
    pub id: String,
    /// When it was, since 1970.
    pub at: Duration,
}

/// The one the machine is in, where the system says it.
pub fn boot() -> Option<&'static Boot> {
    static BOOT: LazyLock<Option<Boot>> = LazyLock::new(ask);
    BOOT.as_ref()
}

#[cfg(target_os = "linux")]
fn ask() -> Option<Boot> {
    let id = std::fs::read_to_string("/proc/sys/kernel/random/boot_id").ok()?;
    of_linux(&id, &std::fs::read_to_string("/proc/stat").ok()?)
}

#[cfg(not(target_os = "linux"))]
fn ask() -> Option<Boot> {
    let output = std::process::Command::new("/usr/sbin/sysctl")
        .args(["-n", "kern.bootsessionuuid", "kern.boottime"])
        .output()
        .ok()?;
    of_macos(&String::from_utf8(output.stdout).ok()?)
}

fn made(id: &str, seconds: &str) -> Option<Boot> {
    let (id, seconds) = (id.trim(), seconds.trim().parse().ok()?);
    (!id.is_empty()).then(|| Boot {
        id: id.to_owned(),
        at: Duration::from_secs(seconds),
    })
}

#[cfg(any(target_os = "linux", test))]
fn of_linux(id: &str, stat: &str) -> Option<Boot> {
    let line = stat.lines().find_map(|line| line.strip_prefix("btime "))?;
    made(id, line)
}

/// The identifier, then `{ sec = 1766498000, usec = 0 } Tue Dec 23 …`.
#[cfg(any(not(target_os = "linux"), test))]
fn of_macos(said: &str) -> Option<Boot> {
    let (id, time) = said.trim().split_once('\n')?;
    let (seconds, _) = time.split_once("sec = ")?.1.split_once(',')?;
    made(id, seconds)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_start_of_the_machine_is_known() {
        let expected = Boot {
            id: "7F0C-1".into(),
            at: Duration::from_secs(1_766_498_000),
        };
        let linux = of_linux("7F0C-1\n", "cpu 1 2\nbtime 1766498000\nprocesses 5\n");
        assert_eq!(linux.as_ref(), Some(&expected));
        let macos = "7F0C-1\n{ sec = 1766498000, usec = 12 } Tue Dec 23 14:33:20 2026\n";
        assert_eq!(of_macos(macos).as_ref(), Some(&expected));
        assert_eq!(of_linux("", "btime 1"), None);
        assert_eq!(of_macos("nothing"), None);
        assert_eq!(boot(), boot());
    }
}
