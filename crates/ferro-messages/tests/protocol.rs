//! What the two ends of `ferro session` agreed on: each may be of another version of FERRO.

#![allow(clippy::unwrap_used)]

use std::collections::BTreeSet;

use ferro_messages::{Ask, Homebrew, How, Kind, PROTOCOL, Reason, Source, Step, Tell, Want, What};
use serde::de::DeserializeOwned;
use serde_json::Value;

/// Messages of this protocol. Lines are added to it, and none is changed or removed: the
/// other end still writes them. A change that needs one raises [`PROTOCOL`], and begins
/// another file.
const SAMPLES: &str = include_str!("protocol-1.jsonl");

/// The messages of `side`: `ask` or `tell`.
fn samples(side: &str) -> Vec<Value> {
    let lines = SAMPLES
        .lines()
        .map(|line| serde_json::from_str(line).unwrap());
    lines
        .filter_map(|mut line: Value| line.as_object_mut().unwrap().remove(side))
        .collect()
}

/// The names of all the variants of `T`: it says them of one that it does not know.
fn names<T: DeserializeOwned>() -> Vec<String> {
    let Err(error) = serde_json::from_str::<T>("\"?\"") else {
        panic!("it takes anything")
    };
    let said = error.to_string();
    let names = said.split('`').skip(1).step_by(2).skip(1);
    names.map(str::to_owned).collect()
}

/// The name of a variant.
fn name(value: &Value) -> &str {
    match value {
        Value::String(name) => name,
        value => value.as_object().unwrap().keys().next().unwrap(),
    }
}

/// Whether `now` says all that `sample` does.
fn says(now: &Value, sample: &Value) -> bool {
    match (now, sample) {
        (Value::Object(now), Value::Object(sample)) => sample
            .iter()
            .all(|(key, value)| now.get(key).is_some_and(|now| says(now, value))),
        (Value::Array(now), Value::Array(sample)) => {
            now.len() == sample.len() && now.iter().zip(sample).all(|(now, old)| says(now, old))
        }
        _ => now == sample,
    }
}

/// Fields of a later version, wherever there are fields: a message has one key, its name.
fn with_more(value: &Value) -> Value {
    match value {
        Value::Object(fields) => {
            let mut more: serde_json::Map<_, _> = fields
                .iter()
                .map(|(key, value)| (key.clone(), with_more(value)))
                .collect();
            if more.len() > 1 {
                more.insert("later".to_owned(), serde_json::json!({ "is": [1] }));
            }
            more.into()
        }
        Value::Array(values) => values.iter().map(with_more).collect(),
        value => value.clone(),
    }
}

fn is_still_understood<T: DeserializeOwned + serde::Serialize>(side: &str) {
    for sample in samples(side) {
        let read = serde_json::from_value::<T>(sample.clone());
        let now = read.unwrap_or_else(|e| panic!("{e}: the protocol changed, for {sample}"));
        let now = serde_json::to_value(now).unwrap();
        assert!(says(&now, &sample), "the protocol changed: {sample}\n{now}");
        let later = serde_json::from_value::<T>(with_more(&sample)).unwrap();
        assert_eq!(serde_json::to_value(later).unwrap(), now);
    }
}

#[test]
fn the_messages_of_this_protocol_are_still_understood() {
    assert_eq!(PROTOCOL, 1, "the samples are those of the protocol before");
    is_still_understood::<Ask>("ask");
    is_still_understood::<Tell>("tell");
}

/// Otherwise nothing would tell that it changed.
#[test]
fn there_is_a_sample_of_every_message() {
    let of = |side| -> BTreeSet<String> {
        let samples = samples(side);
        samples.iter().map(|m| name(m).to_owned()).collect()
    };
    let all = |names: Vec<String>| BTreeSet::from_iter(names);
    assert_eq!(of("ask"), all(names::<Ask>()));
    assert_eq!(of("tell"), all(names::<Tell>()));
    let asks = samples("ask");
    let wants = asks.iter().filter_map(|ask| ask.get("plan"));
    let wants: BTreeSet<String> = wants.map(|want| name(want).to_owned()).collect();
    assert_eq!(wants, all(names::<Want>()));
}

/// Whoever is told another one does not understand the whole message.
#[test]
fn a_choice_has_the_same_values_as_when_the_protocol_was_raised() {
    let choices = [
        (names::<Source>(), "ferro homebrew"),
        (names::<Kind>(), "package application"),
        (names::<Homebrew>(), "none there followed"),
        (
            names::<What>(),
            "withdrawn pinned leaving held unfollowed in_its_tap elsewhere",
        ),
        (names::<How>(), "install replace remove keep start stop"),
        (names::<Step>(), "download verify ready install remove"),
        (names::<Reason>(), "administrator maker build failed"),
    ];
    for (now, agreed) in choices {
        assert_eq!(now.join(" "), agreed, "raise the protocol");
        let said = |name: &str| SAMPLES.contains(&format!("\"{name}\""));
        assert!(agreed.split(' ').all(said), "no sample of one of {agreed}");
    }
}

fn keys(value: &Value, found: &mut BTreeSet<String>) {
    match value {
        Value::Object(fields) => {
            found.extend(fields.keys().cloned());
            fields.values().for_each(|value| keys(value, found));
        }
        Value::Array(values) => values.iter().for_each(|value| keys(value, found)),
        _ => {}
    }
}

/// What is asked is one of a few things, about a package: never a command, nor a file.
#[test]
fn nothing_that_is_asked_is_a_command_to_run() {
    let mut said = BTreeSet::new();
    for ask in samples("ask") {
        // As it is written now, with what the samples do not have.
        let ask: Ask = serde_json::from_value(ask).unwrap();
        keys(&serde_json::to_value(ask).unwrap(), &mut said);
    }
    for name in names::<Ask>().iter().chain(&names::<Want>()) {
        said.remove(name);
    }
    let said: Vec<String> = said.into_iter().collect();
    assert_eq!(said, ["kind", "name", "number", "source", "text"]);
    for ask in [
        r#"{"run": "rm -rf /"}"#,
        r#"{"plan": {"run": "rm -rf /"}}"#,
        r#"{"go": {"command": "ferro install jq"}}"#,
    ] {
        serde_json::from_str::<Ask>(ask).unwrap_err();
    }
}

/// A window contains the messages, and not the engine. With `serde` alone, nothing of FERRO
/// can come with them.
#[test]
fn the_messages_depend_on_nothing_of_ferro() {
    let manifest = include_str!("../Cargo.toml");
    let tables = manifest
        .split("\n[")
        .filter_map(|table| table.split_once("]\n"));
    let needs: Vec<_> = tables
        .filter(|(name, _)| name.contains("dependencies"))
        .map(|(name, lines)| (name, lines.trim()))
        .collect();
    assert_eq!(
        needs,
        [
            ("dependencies", "serde.workspace = true"),
            ("dev-dependencies", "serde_json.workspace = true"),
        ]
    );
}
