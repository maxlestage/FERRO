//! Programs of others, ended with what they started.

use std::collections::BTreeSet;
use std::io;
use std::os::unix::process::ExitStatusExt;
use std::process::{Command, ExitStatus, Output, Stdio};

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

/// Whether Ctrl+C ended this program. The terminal sends it to the programs FERRO runs as
/// well as to FERRO, which first finishes what it has begun: a program that was at work
/// for that is run again.
pub fn is_interrupted(status: ExitStatus) -> bool {
    status.signal() == Some(Signal::INT.as_raw())
}

/// Whether the program of this number still runs, whoever started it.
pub fn is_running(number: i32) -> bool {
    let process = rustix::process::Pid::from_raw(number);
    let asked = process.map(rustix::process::test_kill_process);
    matches!(asked, Some(Ok(()) | Err(rustix::io::Errno::PERM)))
}

/// What a program answers, run again if Ctrl+C ended it (see [`is_interrupted`]).
pub fn output(command: &mut Command) -> io::Result<Output> {
    let output = command.output()?;
    match is_interrupted(output.status) {
        true => command.output(),
        false => Ok(output),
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
    fn a_program_ended_by_ctrl_c_is_run_again_once() {
        ferro_testkit::hear_ctrl_c();
        let run = |script: &str| {
            let mut command = Command::new("/bin/sh");
            let output = output(command.args(["-c", script])).unwrap();
            (output.status.code(), output.stdout)
        };
        let marker = std::env::temp_dir().join(format!("ferro-again-{}", std::process::id()));
        let _ = std::fs::remove_file(&marker);
        let shown = marker.display();
        let first = format!("[ -e '{shown}' ] || {{ : > '{shown}'; kill -INT $$; }}; echo done");
        assert_eq!(run(&first), (Some(0), b"done\n".to_vec()));
        std::fs::remove_file(&marker).unwrap();
        // One that always ends so, or that fails by itself, is not insisted on.
        assert_eq!(run("kill -INT $$"), (None, Vec::new()));
        assert_eq!(run("echo once; exit 3"), (Some(3), b"once\n".to_vec()));
    }

    /// What a script leaves in the background ignores Ctrl+C, and so do its programs.
    #[test]
    fn the_test_before_passes_in_the_background_too() {
        let mut shell = Command::new("/bin/sh");
        let test = "processes::tests::a_program_ended_by_ctrl_c_is_run_again_once";
        let output = shell
            .args(["-c", "trap '' INT; exec \"$0\" --exact \"$1\""])
            .arg(std::env::current_exe().unwrap())
            .arg(test)
            .output()
            .unwrap();
        let said = String::from_utf8_lossy(&output.stdout);
        assert!(
            output.status.success() && said.contains("1 passed"),
            "{said}"
        );
    }

    #[test]
    fn neither_this_group_nor_the_system_is_ever_ended() {
        assert!(pid(0).is_none() && pid(1).is_none() && pid(u32::MAX).is_none());
        assert!(pid(2).is_some());
    }
}
