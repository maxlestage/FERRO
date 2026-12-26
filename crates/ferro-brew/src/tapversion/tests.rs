use std::time::{Duration, Instant};

use serde_json::{Value, json};

use super::*;

const FIXTURES: &str = include_str!("../../tests/fixtures/tap-versions.txt");

/// Each: what it is about, the file, what is read in it.
fn fixtures() -> Vec<(&'static str, &'static str, Value)> {
    let parts = FIXTURES.split("\n=== ").skip(1);
    let parts = parts.map(|part| {
        let (title, rest) = part.split_once('\n').unwrap();
        let (file, read) = rest.split_once("\n--- ").unwrap();
        (title, file, serde_json::from_str(read).unwrap())
    });
    parts.collect()
}

fn said(text: &str) -> Value {
    match read(text) {
        Ok(found) => json!(found),
        Err(why) => json!({ "unknown": why.to_string() }),
    }
}

#[test]
fn the_version_is_read_in_each_form_or_said_to_be_unknown() {
    let all = fixtures();
    assert!(all.len() > 25, "{}", all.len());
    for (title, file, expected) in all {
        assert_eq!(said(file), expected, "{title}");
        // The ends of lines of another system.
        assert_eq!(said(&file.replace('\n', "\r\n")), expected, "{title}, CRLF");
    }
}

#[test]
fn a_file_is_of_the_package_it_names() {
    let of = |text: &str, name: &str| read(text).unwrap().is_of(name);
    let formula = |class: &str| format!("class {class} < Formula\n version \"1\"\nend\n");
    for (class, name) in [
        ("Vault", "vault"),
        ("GitDelta", "git-delta"),
        ("PhpAT81", "php@8.1"),
        ("Libsigcxx", "libsigc++"),
        ("Foo2Bar", "foo2-bar"),
    ] {
        assert!(of(&formula(class), name), "{class} {name}");
        assert!(!of(&formula(class), "other"));
    }
    let cask = "cask \"tool\" do\n version \"1\"\nend\n";
    assert!(of(cask, "tool") && !of(cask, "tools"));
    let found = read(&formula("Tool")).unwrap();
    assert_eq!(found.full_version(), "1");
    let found = Found {
        revision: 2,
        ..found
    };
    assert_eq!(found.full_version(), "1_2");
}

#[test]
fn only_what_can_be_shown_is_a_version() {
    for text in ["1", "v1.2", "2026-12-24", "1.2,3:4", "0.1+git~b_1"] {
        assert!(usable(text), "{text}");
    }
    let long = "1".repeat(LONGEST_VERSION + 1);
    for text in [
        "", "latest", ".1", "-1", "1 2", "1\n2", "1\u{7}", "1é", "1/2", "1;x", &long,
    ] {
        assert!(!usable(text), "{text:?}");
        let file = format!("class Tool < Formula\n version \"{text}\"\nend\n");
        assert!(read(&file).is_err(), "{text:?}");
    }
}

/// Numbers that are always the same: a failure can be seen again.
struct Dice(u64);

impl Dice {
    fn below(&mut self, most: usize) -> usize {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        usize::try_from(self.0 % most as u64).unwrap()
    }
}

#[test]
fn whatever_is_in_a_file_it_is_read_or_refused() {
    let pieces = [
        "\"",
        "'",
        "`",
        "#{",
        "}",
        "{",
        "(",
        ")",
        "[",
        "]",
        "|",
        "\\",
        "/",
        "%w[",
        "%r{",
        "%",
        "?",
        ":",
        "::",
        "<<~A\n",
        "<<A\n",
        "A\n",
        "\n",
        ";",
        "\0",
        "\u{1b}[2J",
        "é",
        "\u{202e}",
        "$",
        "@",
        "=begin\n",
        "=end\n",
        "__END__\n",
        " do\n",
        "\nend\n",
        " if ",
        "def x",
        " = ",
        "class ",
        "Formula\n",
        "cask \"x\" do\n",
        "version \"1.0\"\n",
        "url \"https://github.com/",
        "tag:",
        "revision 9999999999\n",
        "else\n",
        "while x do ",
        "\r\n",
        ",",
        ".",
        "1",
    ];
    let files: Vec<&str> = fixtures().into_iter().map(|(_, file, _)| file).collect();
    let mut dice = Dice(0x2026_1224);
    let start = Instant::now();
    let mut read_well = 0;
    for _ in 0..20_000 {
        let mut chars: Vec<char> = files[dice.below(files.len())].chars().collect();
        for _ in 0..=dice.below(6) {
            let at = dice.below(chars.len() + 1);
            match dice.below(9) {
                0 => chars.truncate(at.max(1)),
                1..=4 => drop(chars.drain(at..(at + dice.below(30)).min(chars.len()))),
                _ => drop(chars.splice(at..at, pieces[dice.below(pieces.len())].chars())),
            }
        }
        let text: String = chars.into_iter().collect();
        match read(&text) {
            Ok(found) => {
                read_well += 1;
                let shown = usable(&found.version) || found.version == "latest";
                assert!(shown && valid_name(&found.name), "{found:?}");
            }
            // What is said of it holds nothing of the file.
            Err(why) => assert!(why.to_string().is_ascii()),
        }
    }
    assert!(read_well > 500, "{read_well}");
    assert!(start.elapsed() < Duration::from_secs(60));
}

#[test]
fn the_largest_file_takes_no_time() {
    let body = |piece: &str| {
        let head = "class Tool < Formula\n";
        // An end that what looks for it from everywhere would find.
        let end = " = 1\n";
        let times = (LARGEST - head.len() - end.len()) / piece.len();
        head.to_owned() + &piece.repeat(times) + end
    };
    for piece in [
        "def a(def b(",
        "def a ",
        "url \"x\",\n",
        "url (\n",
        "on_arm do\n",
        "on_arm do\nend\n",
        "if x\nelse\n",
        "\"#{",
        "<<~A ",
        "x <<~A\nA\n",
        "%w[",
        "/",
        "|",
        "(",
        "\"\\",
        "version \"1\"\n",
        "do |",
        "=begin\n",
        "on_arm do\nurl \"x\"\nend\n",
        "tag: ",
        "é",
        "a\n",
        "?",
        "$",
        "1.",
        "def x ( ",
        "end\n",
        "url \"a\" ",
        "url then ",
        "url else ",
        "url ensure ",
        "url begin ",
        "if x then url else ",
        "url .then ",
    ] {
        let start = Instant::now();
        let _ = read(&body(piece));
        // Without optimizations, on a busy machine: what takes the square of it takes hours.
        assert!(start.elapsed() < Duration::from_secs(10), "{piece:?}");
    }
    // A long one that each address before it would read again.
    let many = "url then ".repeat(28_000) + "url tag: '" + &"1.".repeat(125_000) + "1'";
    let start = Instant::now();
    let _ = read(&("class Tool < Formula\n".to_owned() + &many + "\nend\n"));
    assert!(start.elapsed() < Duration::from_secs(10));
    let large = " ".repeat(LARGEST + 1);
    assert_eq!(read(&large), Err(Unknown::Large));
}
