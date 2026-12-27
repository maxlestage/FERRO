//! A made-up terminal, for what `ferro` shows and asks there.

use std::fs::File;
use std::io::Read;
use std::os::unix::ffi::OsStringExt;
use std::process::Command;
use std::sync::mpsc::RecvTimeoutError;
use std::time::Duration;

use rustix::pty::{OpenptFlags, grantpt, openpt, ptsname, unlockpt};
use rustix::termios::{Winsize, tcsetwinsize};

/// How large the terminals are: columns, then lines.
pub const SIZE: (u16, u16) = (60, 15);

/// Runs `command` on a terminal, and calls `at` with all it has shown each time there is
/// more, and with its keyboard. Whether it went well, and what it showed.
pub fn run(mut command: Command, mut at: impl FnMut(&str, &mut File)) -> (bool, String) {
    let ours = openpt(OpenptFlags::RDWR | OpenptFlags::NOCTTY).unwrap();
    grantpt(&ours).unwrap();
    unlockpt(&ours).unwrap();
    let name = ptsname(&ours, Vec::new()).unwrap().into_bytes();
    let theirs = File::options()
        .read(true)
        .write(true)
        .open(std::ffi::OsString::from_vec(name))
        .unwrap();
    let size = Winsize {
        ws_col: SIZE.0,
        ws_row: SIZE.1,
        ws_xpixel: 0,
        ws_ypixel: 0,
    };
    tcsetwinsize(&theirs, size).unwrap();
    command.stdin(theirs.try_clone().unwrap());
    command.stdout(theirs.try_clone().unwrap()).stderr(theirs);
    let mut child = command.spawn().unwrap();
    // One that waits for ever fails, with what it shows.
    let (ended, is_over) = std::sync::mpsc::channel::<()>();
    let id = rustix::process::Pid::from_child(&child);
    let watch = std::thread::spawn(move || {
        if is_over.recv_timeout(Duration::from_secs(60)) == Err(RecvTimeoutError::Timeout) {
            let _ = rustix::process::kill_process(id, rustix::process::Signal::KILL);
        }
    });
    // It keeps the terminal, whose end would never come.
    drop(command);
    let (mut ours, mut shown, mut some) = (File::from(ours), Vec::new(), [0; 4096]);
    let mut keys = ours.try_clone().unwrap();
    // Once nobody writes there: an error on Linux, nothing more to read elsewhere.
    while let Ok(count @ 1..) = ours.read(&mut some) {
        shown.extend_from_slice(&some[..count]);
        at(&String::from_utf8_lossy(&shown), &mut keys);
    }
    drop(ended);
    watch.join().unwrap();
    let shown = String::from_utf8(shown).unwrap();
    (child.wait().unwrap().success(), shown)
}
