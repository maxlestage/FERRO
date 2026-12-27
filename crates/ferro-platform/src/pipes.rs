//! The standard input and output, kept for one use.

use std::fs::File;
use std::io;
use std::os::fd::AsFd;

/// Takes the standard input and output for whoever calls, and for nobody else: what this
/// program or those it runs read there from now on is empty, and what they write there is
/// lost. No program inherits the two that are returned.
pub fn take_pipes() -> io::Result<(File, File)> {
    let input = io::stdin().as_fd().try_clone_to_owned()?;
    let output = io::stdout().as_fd().try_clone_to_owned()?;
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
