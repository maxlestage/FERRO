//! A key that a registry was signed with, and is no more.

use std::fs;
use std::path::PathBuf;

use ferro_security::SecretKey;
use ferro_testkit::TempDir;

use crate::manifest::{cosign_rotation, rotate, sign, verify, verify_with};
use crate::{KeySet, Seen, TrustError};

const NOW: i64 = 1_795_896_300;

fn formula(version: &str) -> String {
    let zeros = "0".repeat(64);
    ferro_testkit::tool_formula("tool", version, "https://example.org/t.tar.gz", &zeros, &[])
}

fn registry(name: &str) -> (TempDir, PathBuf) {
    let dir = TempDir::new(name);
    let at = dir.path().join("registry");
    fs::create_dir_all(at.join("formulas/tool")).unwrap();
    fs::write(at.join("formulas/tool/1.toml"), formula("1.0.0")).unwrap();
    (dir, at)
}

fn key() -> SecretKey {
    SecretKey::generate().unwrap()
}

/// Two maintainers, each of whom can sign; the key of the first is stolen, and the registry
/// goes to that of the second alone. The thief serves the registry without that last rotation.
#[test]
fn a_key_that_was_taken_away_does_not_come_back() {
    let (_dir, at) = registry("taken-away");
    let (first, second) = (key(), key());
    let either = KeySet::new(vec![first.public(), second.public()], 1).unwrap();
    let alone = KeySet::from(second.public());

    rotate(&at, &first, &either, NOW).unwrap();
    cosign_rotation(&at, &second).unwrap();
    rotate(&at, &second, &alone, NOW).unwrap();
    sign(&at, &second, 30, NOW).unwrap();
    // Those who follow the registry trust the second one alone, and record it.
    let seen = verify(&at, &KeySet::from(first.public()), 0, NOW).unwrap();
    assert_eq!(seen.trusted, alone.to_string());

    // The thief has the first key alone.
    fs::remove_file(at.join("rotations/2.toml")).unwrap();
    fs::remove_file(at.join("rotations/2.sig")).unwrap();
    fs::write(at.join("formulas/tool/2.toml"), formula("2.0.0")).unwrap();
    sign(&at, &first, 30, NOW).unwrap();
    let known = Seen {
        version: seen.version,
        rotation: seen.rotation,
        ..Seen::default()
    };
    assert_eq!(seen.rotation, 2);
    let result = verify_with(&at, &alone, &known, NOW);
    assert!(
        result.is_err(),
        "accepted, signed by the key that was taken away: {:?}",
        result.map(|v| (
            v.key == first.public().to_string(),
            v.version,
            v.trusted == either.to_string()
        ))
    );
}

/// A rotation of somebody else's keys, put beside by a mirror, is not one that was followed:
/// the next one of the registry could not be passed over.
#[test]
fn the_rotations_of_others_are_not_counted() {
    let (_dir, at) = registry("others-rotation");
    let (first, second, other) = (key(), key(), key());
    let (first_only, second_only) = (KeySet::from(first.public()), KeySet::from(second.public()));
    sign(&at, &first, 30, NOW).unwrap();
    rotate(&at, &other, &KeySet::from(other.public()), NOW).unwrap();
    assert_eq!(verify(&at, &first_only, 0, NOW).unwrap().rotation, 0);

    fs::remove_dir_all(at.join("rotations")).unwrap();
    rotate(&at, &first, &second_only, NOW).unwrap();
    cosign_rotation(&at, &second).unwrap();
    sign(&at, &second, 30, NOW).unwrap();
    assert_eq!(verify(&at, &first_only, 0, NOW).unwrap().rotation, 1);
    // Added with the new key: this one led to it.
    assert_eq!(verify(&at, &second_only, 0, NOW).unwrap().rotation, 1);
}

/// The same without any rotation left out of the registry: a control.
#[test]
fn without_rotations_the_key_is_refused() {
    let (_dir, at) = registry("taken-away-control");
    let (first, second) = (key(), key());
    sign(&at, &first, 30, NOW).unwrap();
    let result = verify(&at, &KeySet::from(second.public()), 0, NOW);
    assert!(matches!(result, Err(TrustError::Signature(_))));
}
