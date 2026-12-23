//! Programs of others, ended with what they started.

use std::collections::BTreeSet;
use std::process::{Command, Stdio};

use rustix::process::{Pid, Signal, kill_process, kill_process_group};

/// Ends the group of processes `leader` leads, and the programs it started that went to a
/// group of their own. One that let its parent end first is only found in the group.
pub fn end_all(leader: u32) {
    let below = descendants(leader);
    if let Some(pid) = pid(leader) {
        let _ = kill_process_group(pid, Signal::KILL);
    }
    for child in below.into_iter().filter_map(pid) {
        let _ = kill_process(child, Signal::KILL);
    }
}

fn pid(number: u32) -> Option<Pid> {
    // 0 and 1 would be this group, and the first process of the system.
    i32::try_from(number)
        .ok()
        .filter(|number| *number > 1)
        .and_then(Pid::from_raw)
}

/// The processes under `parent`, as `ps` lists them; none when it does not answer.
fn descendants(parent: u32) -> Vec<u32> {
    let listed = Command::new("ps")
        .args(["-A", "-o", "pid=,ppid="])
        .env_clear()
        .env("PATH", "/bin:/usr/bin")
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output();
    let text = listed.map(|o| o.stdout).unwrap_or_default();
    under(parent, &String::from_utf8_lossy(&text))
}

fn under(parent: u32, listed: &str) -> Vec<u32> {
    let pairs: Vec<(u32, u32)> = listed
        .lines()
        .filter_map(|line| {
            let mut numbers = line.split_whitespace().map(str::parse);
            Some((numbers.next()?.ok()?, numbers.next()?.ok()?))
        })
        .collect();
    let mut seen = BTreeSet::from([parent]);
    let mut found = Vec::new();
    let mut next = 0;
    let mut of = parent;
    loop {
        for (child, _) in pairs.iter().filter(|(_, above)| *above == of) {
            if seen.insert(*child) {
                found.push(*child);
            }
        }
        let Some(child) = found.get(next) else {
            return found;
        };
        of = *child;
        next += 1;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_children_of_children_are_found() {
        let listed = "1 0\n 20 1\n 21 20\n 22 21\n 30 1\n 31 30\nnot a line\n 20 22\n";
        assert_eq!(under(20, listed), [21, 22]);
        assert_eq!(under(99, listed), [0; 0]);
    }

    #[test]
    fn neither_this_group_nor_the_system_is_ever_ended() {
        assert!(pid(0).is_none() && pid(1).is_none() && pid(u32::MAX).is_none());
        assert!(pid(2).is_some());
    }
}
