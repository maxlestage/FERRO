//! What the user allowed an application, from a version to the next.
//!
//! macOS asks before it opens for the first time what comes from the Internet. As
//! Homebrew does, the answer is kept when a new version replaces the old one, but only
//! if Apple's `codesign` says that it is of the same author: that it fulfills what the
//! signature of the old one requires of its next versions. The mark of what comes from
//! the Internet stays, so macOS goes on checking the application itself.

use std::path::Path;

use super::container::{QUARANTINE, gather};
use super::{Call, Context};

/// In the mark of a file: its user agreed to open it.
const APPROVED: u32 = 0x0040;

fn mark(context: &Context<'_>, path: &Path) -> Option<String> {
    let read =
        Call::new("/usr/bin/xattr").args(["-p".as_ref(), QUARANTINE.as_ref(), path.as_os_str()]);
    let answer = context.runner.run(&read).ok().filter(|a| a.success)?;
    Some(answer.stdout.trim().to_owned())
}

fn flags(mark: &str) -> Option<(u32, &str)> {
    let (flags, rest) = mark.split_once(';')?;
    Some((u32::from_str_radix(flags, 16).ok()?, rest))
}

/// Whether macOS opens an application without asking: its user agreed, or it has no mark
/// (it replaced itself).
fn opens(context: &Context<'_>, application: &Path) -> bool {
    let list = Call::new("/usr/bin/xattr").args([application]);
    let Some(names) = context.runner.run(&list).ok().filter(|a| a.success) else {
        return false;
    };
    if !names.stdout.lines().any(|name| name.trim() == QUARANTINE) {
        return true;
    }
    let mark = mark(context, application);
    mark.is_some_and(|mark| flags(&mark).is_some_and(|(flags, _)| flags & APPROVED != 0))
}

/// Whether the signature of an application is whole, for all processors and with all it
/// has in it, and fulfills `requirement`.
fn fulfills(context: &Context<'_>, application: &Path, requirement: &str) -> bool {
    // After `=`, the text of a requirement and not the name of a file.
    let call = Call::new("/usr/bin/codesign")
        // Not plain `--strict`, which refuses a colour the user gave it in the Finder.
        .args([
            "--verify",
            "--deep",
            "--strict=symlinks",
            "--all-architectures",
        ])
        .args([format!("-R={requirement}")])
        .args([application]);
    context.runner.run(&call).is_ok_and(|a| a.success)
}

/// For an application its user allowed: what its signature requires of its next versions,
/// if it has one that is whole.
pub(super) fn given(context: &Context<'_>, application: &Path) -> Option<Option<String>> {
    (!context.linux && opens(context, application)).then(|| required(context, application))
}

fn required(context: &Context<'_>, application: &Path) -> Option<String> {
    let read = Call::new("/usr/bin/codesign")
        .args(["-d", "-r-"])
        .args([application]);
    let answer = context.runner.run(&read).ok().filter(|a| a.success)?;
    // `# designated` when the signature leaves it to macOS.
    let requirement = answer.stdout.lines().find_map(|line| {
        let line = line.trim_start_matches("# ");
        line.strip_prefix("designated => ")
    })?;
    // Changed since it was signed, it says nothing of its author.
    fulfills(context, application, requirement).then(|| requirement.to_owned())
}

/// Allows the new version of an application, if it fulfills what the old one requires.
pub(super) fn inherit(context: &Context<'_>, application: &Path, requirement: &str) -> bool {
    if !fulfills(context, application, requirement) {
        return false;
    }
    let mark = mark(context, application);
    let Some((flags, rest)) = mark.as_deref().and_then(flags) else {
        return false;
    };
    let mark = format!("{:04x};{rest}", flags | APPROVED);
    let mut files = Vec::new();
    files.extend_from_slice(application.as_os_str().as_encoded_bytes());
    files.push(0);
    if gather(application, &mut files).is_err() {
        return false;
    }
    let write = Call::new("/usr/bin/xargs")
        .args(["-0", "--", "/usr/bin/xattr", "-w", QUARANTINE, &mark])
        .input(files);
    context.runner.run(&write).is_ok_and(|a| a.success)
}
