//! The severity a CVSS vector stands for: the word its specification gives to the score
//! it computes. A vector is what most entries are rated with, without the word.

use std::collections::BTreeMap;

use super::entry::Severity;

/// `None` for a vector that is not whole, or of another version than 3 and 4.
pub fn rating(vector: &str) -> Option<Severity> {
    let score = score(vector)?;
    Some(match score {
        s if s >= 9.0 => Severity::Critical,
        s if s >= 7.0 => Severity::High,
        s if s >= 4.0 => Severity::Medium,
        s if s > 0.0 => Severity::Low,
        _ => Severity::None,
    })
}

fn score(vector: &str) -> Option<f64> {
    let (version, metrics) = vector.split_once('/')?;
    let metrics: Option<BTreeMap<&str, &str>> =
        metrics.split('/').map(|m| m.split_once(':')).collect();
    match version {
        "CVSS:3.0" | "CVSS:3.1" => third(&metrics?),
        "CVSS:4.0" => fourth(&metrics?),
        _ => None,
    }
}

/// The base score of a CVSS 3 vector, by the formula of its specification
/// (https://www.first.org/cvss/v3.1/specification-document, part 7).
fn third(metrics: &BTreeMap<&str, &str>) -> Option<f64> {
    let get = |name: &str| metrics.get(name).copied();
    let changed = match get("S")? {
        "C" => true,
        "U" => false,
        _ => return None,
    };
    let vector = match get("AV")? {
        "N" => 0.85,
        "A" => 0.62,
        "L" => 0.55,
        "P" => 0.2,
        _ => return None,
    };
    let complexity = match get("AC")? {
        "L" => 0.77,
        "H" => 0.44,
        _ => return None,
    };
    let privileges = match (get("PR")?, changed) {
        ("N", _) => 0.85,
        ("L", false) => 0.62,
        ("L", true) => 0.68,
        ("H", false) => 0.27,
        ("H", true) => 0.5,
        _ => return None,
    };
    let interaction = match get("UI")? {
        "N" => 0.85,
        "R" => 0.62,
        _ => return None,
    };
    let lost = |name: &str| {
        Some(match get(name)? {
            "H" => 0.56,
            "L" => 0.22,
            "N" => 0.0,
            _ => return None,
        })
    };
    let kept: f64 = (1.0 - lost("C")?) * (1.0 - lost("I")?) * (1.0 - lost("A")?);
    let base = 1.0 - kept;
    let impact = if changed {
        7.52 * (base - 0.029) - 3.25 * (base - 0.02).powi(15)
    } else {
        6.42 * base
    };
    if impact <= 0.0 {
        return Some(0.0);
    }
    let exploitability = 8.22 * vector * complexity * privileges * interaction;
    let sum = impact + exploitability;
    let score = if changed { 1.08 * sum } else { sum }.min(10.0);
    // Rounded up to one decimal, without the noise of binary fractions.
    let scaled = (score * 100_000.0).round();
    Some((scaled / 10_000.0).ceil() / 10.0)
}

/// The metrics of CVSS 4 that count, with their values from the most severe.
const LEVELS: [(&str, &str); 14] = [
    ("AV", "NALP"),
    ("PR", "NLH"),
    ("UI", "NPA"),
    ("AC", "LH"),
    ("AT", "NP"),
    ("VC", "HLN"),
    ("VI", "HLN"),
    ("VA", "HLN"),
    ("CR", "HML"),
    ("IR", "HML"),
    ("AR", "HML"),
    ("SC", "SHLN"),
    ("SI", "SHLN"),
    ("SA", "SHLN"),
];

/// The most severe values of each class of vectors, for the metrics of `LEVELS` the
/// class is about (part 8.2 of the specification).
const FIRST: [&[&str]; 3] = [&["NNN"], &["ANN", "NLN", "NNP"], &["PNN", "ALP"]];
const SECOND: [&[&str]; 2] = [&["LN"], &["HN", "LP"]];
const THIRD: [&[&str]; 5] = [
    &["HHHHHH"],
    &["HHLMMH", "HHHMMM"],
    &["LHHHHH", "HLHHHH"],
    &["LHLHMH", "LHHHMM", "HLHMHM", "HLLMHH", "LLHHHM"],
    &["LLLHHH"],
];
const FOURTH: [&[&str]; 3] = [&["HSS"], &["HHH"], &["LLL"]];

/// How far the least severe vector of each class is from its most severe one.
const DEPTHS: [&[f64]; 4] = [
    &[1.0, 4.0, 5.0],
    &[1.0, 2.0],
    &[7.0, 6.0, 8.0, 8.0, 10.0],
    &[6.0, 5.0, 4.0],
];

/// Ten times the score of the most severe vector of each combination of classes, as
/// published with the specification
/// (<https://www.first.org/cvss/v4.0/specification-document>).
#[rustfmt::skip]
const SCORES: [u8; 270] = [
    100, 98, 95, 100, 93, 91, 93, 89, 81, 99, 95, 92, 96, 87, 81,
    90, 80, 68, 98, 95, 90, 93, 89, 81, 88, 78, 69, 95, 92, 84,
    92, 81, 65, 80, 70, 48, 92, 82, 72, 79, 69, 50, 69, 55, 27,
    99, 95, 92, 95, 90, 84, 92, 82, 72, 97, 92, 85, 91, 83, 71,
    81, 71, 53, 95, 92, 85, 92, 80, 70, 84, 71, 50, 93, 85, 73,
    82, 72, 59, 70, 52, 30, 86, 75, 52, 71, 52, 29, 63, 29, 17,
    98, 94, 91, 94, 86, 77, 87, 74, 63, 95, 87, 81, 89, 74, 64,
    75, 63, 49, 94, 88, 76, 86, 74, 59, 72, 57, 52, 89, 77, 67,
    76, 58, 50, 57, 52, 25, 83, 70, 54, 65, 58, 26, 53, 21, 13,
    95, 88, 76, 90, 75, 61, 77, 68, 52, 90, 76, 70, 77, 62, 53,
    66, 59, 30, 89, 76, 62, 74, 57, 47, 61, 57, 24, 78, 67, 58,
    59, 57, 23, 52, 29, 16, 71, 59, 30, 58, 26, 15, 23, 13, 6,
    93, 86, 75, 86, 74, 56, 70, 52, 40, 87, 72, 58, 74, 61, 34,
    54, 40, 22, 85, 74, 62, 72, 55, 46, 53, 34, 19, 75, 55, 51,
    57, 41, 19, 36, 19, 8, 64, 51, 20, 47, 21, 11, 24, 9, 4,
    88, 73, 60, 73, 59, 41, 54, 45, 20, 75, 53, 50, 55, 40, 20,
    43, 22, 11, 75, 58, 40, 61, 48, 20, 46, 17, 8, 55, 45, 21,
    51, 18, 9, 18, 7, 2, 53, 24, 14, 24, 12, 5, 10, 3, 1,
];

/// The score of a CVSS 4 vector: the one of its class, less a part of what separates
/// that class from the next ones, according to how far it is from the top of its own.
fn fourth(metrics: &BTreeMap<&str, &str>) -> Option<f64> {
    let get = |name: &str| -> Option<char> {
        let given = |name: &str| metrics.get(name).copied().filter(|value| *value != "X");
        let value = given(&format!("M{name}")).or_else(|| given(name));
        match (name, value) {
            // Not said: the worst.
            ("CR" | "IR" | "AR", None) => Some('H'),
            ("E", None) => Some('A'),
            (_, value) => value?.chars().next(),
        }
    };
    // The place of each metric in its scale: 0 is the most severe.
    let place = |at: usize, value: char| {
        let place = LEVELS[at].1.find(value)?;
        Some(place)
    };
    let mut values = ['N'; 14];
    for (at, (name, _)) in LEVELS.iter().enumerate() {
        values[at] = get(name)?;
        place(at, values[at])?;
    }
    let [av, pr, ui, ac, at, vc, vi, va, cr, ir, ar, sc, si, sa] = values;
    // Safety exists only once modified.
    if sc == 'S' {
        return None;
    }
    if [vc, vi, va, sc, si, sa].iter().all(|value| *value == 'N') {
        return Some(0.0);
    }
    let none = [av, pr, ui].iter().filter(|value| **value == 'N').count();
    let first = match none {
        3 => 0,
        1.. if av != 'P' => 1,
        _ => 2,
    };
    let second = usize::from(!(ac == 'L' && at == 'N'));
    let required = [(cr, vc), (ir, vi), (ar, va)].contains(&('H', 'H'));
    let third = match (
        vc == 'H' && vi == 'H',
        [vc, vi, va].contains(&'H'),
        required,
    ) {
        (true, _, true) => 0,
        (true, _, false) => 1,
        (false, true, true) => 2,
        (false, true, false) => 3,
        (false, false, _) => 4,
    };
    let fourth = if si == 'S' || sa == 'S' {
        0
    } else if [sc, si, sa].contains(&'H') {
        1
    } else {
        2
    };
    let fifth = match get("E")? {
        'A' => 0,
        'P' => 1,
        'U' => 2,
        _ => return None,
    };
    let classes = [first, second, third, fourth, fifth];
    let published = |classes: [usize; 5]| {
        let [a, b, c, d, e] = classes;
        (a < 3 && b < 2 && c < 5 && d < 3 && e < 3)
            .then(|| f64::from(SCORES[(((a * 2 + b) * 5 + c) * 3 + d) * 3 + e]) / 10.0)
    };
    let top = published(classes)?;
    let (mut lost, mut lower) = (0.0, 0.0);
    for class in 0..5 {
        let next = |to: usize| {
            let mut classes = classes;
            classes[class] = to;
            published(classes)
        };
        let below = match (class, classes[class]) {
            // Two ways down: the one that costs less.
            (2, 0) => next(1).zip(next(2)).map(|(a, b)| a.max(b)),
            (2, 1 | 2) => next(3),
            (_, at) => next(at + 1),
        };
        let Some(gap) = below.map(|below| top - below).filter(|gap| *gap >= 0.0) else {
            continue;
        };
        lower += 1.0;
        let (start, tops): (usize, &[&str]) = match class {
            0 => (0, FIRST[classes[0]]),
            1 => (3, SECOND[classes[1]]),
            2 => (5, THIRD[classes[2]]),
            3 => (11, FOURTH[classes[3]]),
            // There are no degrees in what is known of its use.
            _ => continue,
        };
        // Its distance to the first top that is above it on every metric.
        let distance = tops.iter().find_map(|top| {
            let steps = top.chars().enumerate().map(|(at, value)| {
                place(start + at, values[start + at])?.checked_sub(place(start + at, value)?)
            });
            steps.sum::<Option<usize>>()
        })?;
        let distance = u32::try_from(distance).map(f64::from).ok()?;
        lost += gap * distance / DEPTHS[class][classes[class]];
    }
    let score = if lower > 0.0 { top - lost / lower } else { top };
    Some(((score.clamp(0.0, 10.0) + 1e-6) * 10.0).round() / 10.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scores_are_those_of_the_calculators() {
        for (vector, expected) in [
            ("CVSS:3.0/AV:A/AC:H/PR:H/UI:R/S:U/C:N/I:H/A:L", 4.6),
            (
                "CVSS:4.0/AV:L/AC:L/AT:N/PR:H/UI:P/VC:N/VI:N/VA:L/SC:L/SI:N/SA:H",
                4.2,
            ),
            (
                "CVSS:4.0/AV:A/AC:L/AT:P/PR:H/UI:N/VC:N/VI:H/VA:H/SC:N/SI:H/SA:L",
                7.0,
            ),
            (
                "CVSS:4.0/AV:N/AC:H/AT:P/PR:H/UI:A/VC:L/VI:N/VA:L/SC:L/SI:N/SA:N/E:U",
                0.2,
            ),
            ("CVSS:3.0/AV:L/AC:L/PR:N/UI:N/S:C/C:H/I:L/A:N", 7.9),
            (
                "CVSS:4.0/AV:P/AC:H/AT:P/PR:H/UI:P/VC:N/VI:L/VA:N/SC:N/SI:L/SA:N/CR:H/IR:M/AR:L/MSI:X/MAV:A",
                1.0,
            ),
            (
                "CVSS:4.0/AV:A/AC:H/AT:N/PR:H/UI:A/VC:H/VI:N/VA:N/SC:L/SI:L/SA:H/E:X",
                5.8,
            ),
            (
                "CVSS:4.0/AV:P/AC:H/AT:N/PR:L/UI:N/VC:L/VI:H/VA:H/SC:L/SI:L/SA:L",
                4.6,
            ),
            ("CVSS:3.0/AV:N/AC:L/PR:L/UI:R/S:C/C:N/I:H/A:H", 8.7),
            (
                "CVSS:4.0/AV:L/AC:L/AT:N/PR:N/UI:A/VC:N/VI:H/VA:H/SC:L/SI:L/SA:N/E:P",
                5.3,
            ),
            (
                "CVSS:4.0/AV:A/AC:L/AT:P/PR:L/UI:P/VC:H/VI:L/VA:L/SC:L/SI:N/SA:L/CR:X/IR:L/AR:L/MSI:H/MAV:P",
                5.7,
            ),
            (
                "CVSS:4.0/AV:A/AC:H/AT:P/PR:L/UI:A/VC:L/VI:N/VA:L/SC:H/SI:L/SA:N",
                2.0,
            ),
            ("CVSS:3.1/AV:N/AC:H/PR:H/UI:N/S:U/C:N/I:N/A:L", 2.2),
            (
                "CVSS:4.0/AV:P/AC:H/AT:P/PR:H/UI:A/VC:L/VI:N/VA:L/SC:H/SI:N/SA:H",
                2.1,
            ),
            (
                "CVSS:4.0/AV:N/AC:H/AT:P/PR:H/UI:P/VC:L/VI:N/VA:N/SC:L/SI:H/SA:L",
                4.8,
            ),
            (
                "CVSS:4.0/AV:A/AC:H/AT:P/PR:H/UI:P/VC:L/VI:L/VA:H/SC:H/SI:N/SA:N/E:A/CR:M/IR:L/AR:H/MSI:H/MAV:N",
                6.9,
            ),
        ] {
            let found = score(vector).unwrap_or(-1.0);
            assert!(
                (found - expected).abs() < 0.01,
                "{vector}: {found}, not {expected}"
            );
        }
        for vector in [
            "",
            "CVSS:3.1",
            "CVSS:3.1/AV:N",
            "CVSS:3.1/AV:Z/AC:L/PR:N/UI:N/S:U/C:H/I:H/A:H",
            "CVSS:4.0/AV:N/AC:L/AT:N/PR:N/UI:N/VC:H/VI:H/VA:H/SC:N/SI:N",
            "CVSS:4.0/AV:N/AC:L/AT:N/PR:N/UI:N/VC:H/VI:H/VA:H/SC:S/SI:N/SA:N",
            "AV:N/AC:L/Au:N/C:P/I:P/A:P",
        ] {
            assert_eq!(rating(vector), None, "{vector}");
        }
        let worst = "CVSS:3.1/AV:N/AC:L/PR:N/UI:N/S:C/C:H/I:H/A:H";
        assert_eq!(rating(worst), Some(Severity::Critical));
    }
}
