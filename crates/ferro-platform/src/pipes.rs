//! The standard input and output, kept for one use.

use std::fs::File;
use std::io;
use std::os::fd::AsFd;

use rustix::fs::{OFlags, fcntl_getfl, fcntl_setfl};

/// Takes the standard input and output for whoever calls, and for nobody else: what this
/// program or those it runs read there from now on is empty, and what they write there is
/// lost. No program inherits the two that are returned. They wait, whatever the program that
/// made them prefers: some hand out pipes that fail when there is nothing to read yet.
pub fn take_pipes() -> io::Result<(File, File)> {
    let input = io::stdin().as_fd().try_clone_to_owned()?;
    let output = io::stdout().as_fd().try_clone_to_owned()?;
    for pipe in [&input, &output] {
        let flags = fcntl_getfl(pipe)?;
        if flags.contains(OFlags::NONBLOCK) {
            fcntl_setfl(pipe, flags - OFlags::NONBLOCK)?;
        }
    }
    let nothing = File::options().read(true).write(true).open("/dev/null")?;
    rustix::stdio::dup2_stdin(&nothing)?;
    rustix::stdio::dup2_stdout(&nothing)?;
    Ok((input.into(), output.into()))
}

/// Leaves the terminal this program was started from, if any: neither it nor those it runs
/// can ask anything there, and Ctrl+C is not for them. The first program of a group stays.
pub fn leave_terminal() {
    let _ = rustix::process::setsid();
}
