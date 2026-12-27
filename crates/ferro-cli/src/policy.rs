//! `ferro policy follow` and `unfollow`, and what the other commands say of the policy that is
//! followed.

use std::process::ExitCode;

use ferro_core::{Error, Ferro, Followed, InForce, Policy, PolicyUpdate, RuleChanges};
use serde_json::{Value, json};

use crate::output::{Output, say};

/// The other policies in force, for the commands that change that of an environment and leave
/// them alone: each as `(what it is, how to change it)`.
pub fn others(ferro: &Ferro) -> Vec<(String, &'static str)> {
    let machine = crate::stays(ferro).map(|file| {
        (
            format!("The policy of this machine, {},", file.display()),
            "only its administrator can change it",
        )
    });
    let (of, held) = ferro.followed_policy();
    let followed = (*held != InForce::Absent).then(|| {
        let name = of.map_or("a registry", |followed| &followed.name);
        (
            format!("The policy of {name}, followed by every profile,"),
            "`ferro policy unfollow` removes it",
        )
    });
    machine.into_iter().chain(followed).collect()
}

/// The name of the registry whose policy is followed, for `--json`.
pub fn followed_name(ferro: &Ferro) -> Option<&str> {
    ferro.followed_policy().0.map(|followed| &*followed.name)
}

/// What is known of the policy that is followed, for `--json`.
pub fn followed_json(followed: &Followed, policy: &Policy) -> Value {
    json!({
        "name": followed.name,
        "source": followed.source,
        "keys": followed.keys,
        "version": followed.version,
        "signed_at": followed.signed_at,
        "expires": followed.expires,
        "expired": followed.has_expired(),
        "looked_at": followed.looked_at,
        "policy": policy,
    })
}

/// `version 12, signed on 2026-12-24, valid until 2027-03-24`.
fn version(version: u64, signed_at: &str, expires: &str) -> String {
    format!("version {version}, signed on {signed_at}, valid until {expires}")
}

/// The line above its rules, in `ferro policy show`.
pub fn title(followed: &Followed) -> String {
    let expired = match followed.has_expired() {
        true => " (it has expired, and still holds)",
        false => "",
    };
    format!(
        "# {}, {}{expired}, looked at {}: it holds for every profile",
        followed.name,
        version(followed.version, &followed.signed_at, &followed.expires),
        ago(now().saturating_sub(followed.looked_at))
    )
}

fn now() -> i64 {
    let since = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH);
    since.map_or(0, |since| since.as_secs().try_into().unwrap_or(0))
}

/// `3 hours ago`.
fn ago(seconds: i64) -> String {
    let (count, unit) = match seconds {
        // The clock was put back since, by more than what two clocks differ by.
        ..-3_600 => {
            return "at a time that is still to come (is the clock right?)".to_owned();
        }
        -3_600..120 => return "just now".to_owned(),
        120..7_200 => (seconds / 60, "minutes"),
        7_200..172_800 => (seconds / 3_600, "hours"),
        _ => (seconds / 86_400, "days"),
    };
    format!("{count} {unit} ago")
}

fn changed(changes: &RuleChanges, out: &Output) {
    for rule in &changes.removed {
        out.line(&format!("  - {rule}"));
    }
    for rule in &changes.added {
        out.line(&format!("  + {rule}"));
    }
}

/// `ferro policy follow`: shows whose rules they are and what they change, asks, then puts
/// them in force.
pub fn follow(
    ferro: &mut Ferro,
    registry: &str,
    yes: bool,
    out: &mut Output,
) -> Result<ExitCode, Error> {
    let shown = ferro.policy_to_follow(registry)?;
    let new = &shown.followed;
    out.line(&out.paint_bold(&format!("The policy of {}", new.name)));
    let row = |label: &str, value: &str| out.line(&format!("  {label:<9} {value}"));
    row("From:", &new.source);
    row("Keys:", &new.keys);
    row(
        "Signed:",
        &version(new.version, &new.signed_at, &new.expires),
    );
    if let Some(old) = &shown.before {
        out.line(&format!("\nIt takes the place of that of {}:", old.name));
        row("From:", &old.source);
        row("Keys:", &old.keys);
        row(
            "Signed:",
            &version(old.version, &old.signed_at, &old.expires),
        );
        if old.name == new.name && old.keys != new.keys {
            out.warning(
                "it is signed by other keys than the one followed until now: are they those that its owner gave you?",
            );
        }
        match shown.changes.is_empty() {
            true => out.line("  No rule changes."),
            false => changed(&shown.changes, out),
        }
    }
    if !out.json {
        out.line("");
        say(&shown.policy.to_show());
        out.line(&format!(
            "\nIt holds for every profile of {}, beside the policies that are there: what one of them refuses is refused. `ferro update` takes the newer ones that these keys sign. Whoever owns these files can leave it: `ferro policy unfollow`.",
            ferro.paths().base.display()
        ));
    }
    if shown.refuses_itself {
        out.warning(&format!(
            "it refuses the registry `{registry}` itself: nothing can be installed from it, nor can it be added again while its policy is followed"
        ));
    }
    let check = &shown.check;
    if !check.violations.is_empty() || !check.not_judged.is_empty() {
        out.policy_check(check, 1);
        out.line("What is installed stays, and is reported by `ferro policy test`.");
    }
    if !out.agreed(yes, "Follow it?") {
        return Ok(ExitCode::FAILURE);
    }
    ferro.policy_follow(&shown)?;
    if out.json {
        out.json(&json!({
            "followed": followed_json(new, &shown.policy),
            "before": shown.before.as_ref().map(|old| json!({
                "name": old.name,
                "source": old.source,
                "keys": old.keys,
                "version": old.version,
            })),
            "changes": shown.changes,
            "refuses_itself": shown.refuses_itself,
            "violations": check.violations,
            "not_judged": check.not_judged,
        }));
        return Ok(ExitCode::SUCCESS);
    }
    out.done(
        "policy",
        &format!("that of {} is followed, version {}", new.name, new.version),
    );
    for apart in ferro.policies_apart() {
        out.warning(&apart);
    }
    if let Err(unusable) = ferro.policy_usable() {
        out.warning(&unusable.to_string());
    }
    Ok(ExitCode::SUCCESS)
}

/// `ferro policy unfollow`.
pub fn unfollow(ferro: &mut Ferro, yes: bool, out: &mut Output) -> Result<ExitCode, Error> {
    let (of, held) = ferro.followed_policy();
    let name = of.map(|followed| followed.name.clone());
    if *held == InForce::Absent {
        out.json_only(&json!({ "unfollowed": false, "name": null }));
        out.line("No policy of a registry is followed.");
        return Ok(ExitCode::SUCCESS);
    }
    let whose = name.as_ref().map_or_else(
        || "The policy that is followed, which cannot be read,".to_owned(),
        |name| format!("The policy of {name}"),
    );
    out.line(&format!("{whose} will hold for no profile any more."));
    if !out.agreed(yes, "Stop following it?") {
        return Ok(ExitCode::FAILURE);
    }
    let was = ferro.policy_unfollow()?;
    out.json_only(&json!({ "unfollowed": was, "name": name }));
    out.done("policy", "no policy of a registry is followed any more");
    if let Err(unusable) = ferro.policy_usable() {
        out.warning(&unusable.to_string());
    }
    Ok(ExitCode::SUCCESS)
}

/// What `ferro update` says of the policy that is followed.
pub fn looked_at(out: &Output, update: &PolicyUpdate) {
    let of = update.name.as_ref().map(|name| format!("of {name}: "));
    let of = of.unwrap_or_default();
    let is = match (update.version, &update.signed_at, &update.expires) {
        (Some(number), Some(signed_at), Some(expires)) => version(number, signed_at, expires),
        _ => String::new(),
    };
    if let Some(error) = &update.error {
        out.failed(&format!("{:<12} {of}{error}", "policy"));
        if !is.is_empty() {
            out.line(&format!("  The one that is here stays: {is}."));
        }
        return;
    }
    out.done("policy", &format!("{of}{is}"));
    changed(&update.changes, out);
}
