//! Another ferro writes at that moment: its turn is waited for, as everywhere else.

use std::time::Duration;

use super::*;

/// The other one has the database for `held`: what `work` gives meanwhile.
fn while_another_writes<T: Send>(
    name: &str,
    work: impl FnOnce(&mut Database) -> Result<T, DbError> + Send,
) -> Result<T, DbError> {
    let path = std::env::temp_dir().join(format!("ferro-again-{name}-{}", std::process::id()));
    let _ = std::fs::remove_file(&path);
    let mut db = Database::open(&path).unwrap();
    // Both tables are there, as after the first installation that cloned a file.
    db.connection.execute(CLONED, []).unwrap();
    db.connection.execute_batch(BEFORE).unwrap();
    let other = Database::open(&path).unwrap();
    let taken = std::sync::Barrier::new(2);
    let result = std::thread::scope(|scope| {
        scope.spawn(|| {
            let other = other;
            other
                .connection
                .execute_batch("BEGIN IMMEDIATE; UPDATE transactions SET detail = 'x'")
                .unwrap();
            taken.wait();
            std::thread::sleep(Duration::from_millis(300));
            other.connection.execute_batch("COMMIT").unwrap();
        });
        taken.wait();
        work(&mut db)
    });
    let _ = std::fs::remove_file(&path);
    result
}

/// Control: a plain change waits.
#[test]
fn control_a_plain_change_waits() {
    while_another_writes("plain", |db| db.begin("install", "tool", "1.0.0")).unwrap();
}

/// What the installer does once the files are in place, nothing being cloned.
#[test]
fn recording_an_installation_waits_for_another_ferro() {
    while_another_writes("together", |db| {
        db.together(|db| {
            db.record_cloned(1, ("tool", "1.0.0"), Cloned::default())?;
            db.begin("install", "tool", "1.0.0")
        })
    })
    .unwrap();
}

/// The first line of an operation on a package of Homebrew.
#[test]
fn opening_an_operation_of_homebrew_waits_for_another_ferro() {
    while_another_writes("before", |db| {
        db.begin_from("install", "tool", "1.0.0", "{}")
    })
    .unwrap();
}
