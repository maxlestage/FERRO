//! The bounds of the ranges of an entry. They are free text: most are versions or tags,
//! others are `< 2.11.15`, `Fixed in curl 7.87.0`, `9.0.30 to 9.0.64`, `6.*`, a commit
//! or `Mainline`. Each is either understood whole or said not to be: a number found in
//! a sentence that is not understood would be a guess.

/// What a text says of the versions concerned.
#[derive(Clone, PartialEq, Eq, Debug)]
pub enum Said {
    /// Any version, or none in particular: `0`, `*`, the name of the project alone.
    Nothing(Nothing),
    /// Ranges. `ours` is false when it names something else than the project, which
    /// may be numbered apart (`cranelift-codegen: < 0.93.1`).
    Ranges {
        ranges: Vec<Range>,
        ours: bool,
    },
    Commit,
    NotUnderstood,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Nothing {
    /// `0`, or nothing at all.
    Zero,
    /// `*`.
    Any,
    /// Words without a version.
    Words,
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub enum Range {
    /// `2.11.15`.
    Exactly(String),
    /// `6.*`: a branch, by its start.
    Branch(String),
    /// From a version, or the beginning, to an end that is given.
    Between(Option<String>, Stop),
    /// `2.1 or later`: no end is given.
    Since(String),
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub enum Stop {
    /// The first version not concerned.
    Before(String),
    /// The last one concerned.
    At(String),
}

/// How long a text may be: a longer one is a story, not a bound.
const LONGEST: usize = 400;

/// Words that change nothing.
#[rustfmt::skip]
const EMPTY: &[&str] = &[
    "affected", "affecting", "affects", "all", "any", "are", "branch", "git", "is", "latest",
    "mainline", "patch", "ref", "refs", "rel", "release", "releases", "series", "stable", "tag",
    "tags", "the", "unspecified", "v", "ver", "version", "versions", "vulnerable",
];

/// Words that turn what follows around.
const DENIALS: &[&str] = &[
    "except",
    "excluding",
    "no",
    "not",
    "unaffected",
    "unless",
    "without",
];

/// Other names a repository goes by in the entries, besides the parts of its address.
/// Those of the packages of Homebrew, taken from the entries about them.
const NAMES: &[(&str, &str)] = &[
    ("7zip", "7-zip"),
    ("aflplusplus", "afl++"),
    ("aide", "advanced_intrusion_detection_environment"),
    ("apr", "portable_runtime"),
    ("cgal", "computational_geometry_algorithms_library"),
    ("cpython", "python"),
    ("cryptopp", "crypto++"),
    ("faac", "freeware_advanced_audio_coder"),
    ("faad2", "freeware_advanced_audio_decoder_2"),
    ("fbthrift", "thrift"),
    ("gdcm", "grassroots_dicom"),
    ("ghostpdl-downloads", "ghostscript"),
    ("graphite", "graphite2"),
    ("httpd", "http_server"),
    ("icu", "international_components_for_unicode"),
    ("iperf", "iperf3"),
    ("ispc", "implicit_spmd_program_compiler"),
    ("krb5", "kerberos kerberos_5"),
    ("mc", "midnight_commander"),
    ("mediainfolib", "mediainfo"),
    ("mpd", "music_player_daemon"),
    ("mxml", "mini-xml"),
    ("mysql-server", "mysql mysql_server"),
    ("nagioscore", "nagios nagios_core"),
    ("nginx", "nginx_open_source"),
    ("nrpe", "remote_plug_in_executor"),
    ("nsd", "name_server_daemon"),
    ("opencc", "open_chinese_convert"),
    ("otp", "erlang_otp"),
    ("p7zip", "p7zip-zstd"),
    ("pcl", "point_cloud_library"),
    ("pdns", "authoritative authoritative_server"),
    ("php-src", "php"),
    ("podman", "libpod"),
    ("postgres", "postgresql"),
    ("sdl", "simple_directmedia_layer"),
    ("sleuthkit", "the_sleuth_kit"),
    ("snort3", "snort"),
    ("srt", "secure_reliable_transport"),
    ("vorbis", "libvorbis"),
    ("vscode", "visual_studio_code"),
    ("zstd", "zstandard"),
];

/// The words of a name: `github.com/apache/kafka` is `apache` and `kafka`.
pub fn names(project: &str) -> Vec<String> {
    let project = project.to_lowercase();
    let mut parts = project.trim_end_matches('/').rsplit('/');
    let short = parts.next().unwrap_or_default();
    let mut names: Vec<String> = vec![short.to_owned()];
    let words = |text: &str| -> Vec<String> {
        text.split(|c: char| !c.is_alphanumeric())
            .filter(|word| !word.is_empty())
            .map(str::to_owned)
            .collect()
    };
    names.extend(words(short));
    names.extend(parts.next().map(words).unwrap_or_default());
    for (_, others) in NAMES.iter().filter(|(name, _)| *name == short) {
        for other in others.split(' ') {
            names.push(other.to_owned());
            names.extend(words(other));
        }
    }
    names
}

/// Whether a text is a version of another product that entries put along with the
/// project: NGINX Plus is numbered `R36 P2`.
pub fn is_of_another(text: &str, project: &str) -> bool {
    let number = text.strip_prefix('R').map(str::as_bytes);
    project == "nginx" && number.is_some_and(|rest| rest.first().is_some_and(u8::is_ascii_digit))
}

/// Whether a text is a commit, whole or shortened. A number alone is not: `20160923`; nor the
/// one of a build: `b10123`.
fn is_commit(text: &str) -> bool {
    let build = text.strip_prefix('b').filter(|rest| rest.len() < 7);
    let is_build = build.is_some_and(|rest| rest.bytes().all(|b| b.is_ascii_digit()));
    (6..=40).contains(&text.len())
        && !is_build
        && text.bytes().all(|b| b.is_ascii_hexdigit())
        && (text.len() == 40 || text.bytes().any(|b| b.is_ascii_alphabetic()))
}

/// Where the version starts in a tag. Not in a name with digits: `c2pa-v0.89.2`.
fn first_digit(text: &str) -> Option<usize> {
    let digit = text.find(|c: char| c.is_ascii_digit())?;
    let rest = &text[digit..];
    let word = rest.find(['-', '_']).unwrap_or(rest.len());
    let letters = rest[..word].trim_start_matches(|c: char| c.is_ascii_digit());
    let after = rest.get(word + 1..).unwrap_or_default();
    let after = after.strip_prefix(['v', 'V']).unwrap_or(after);
    let numbers = after.split(['.', '_']).next().unwrap_or_default();
    let is_version = !numbers.is_empty()
        && numbers.len() < after.len()
        && numbers.bytes().all(|b| b.is_ascii_digit());
    let is_name = letters.len() > 1 && letters.bytes().all(|b| b.is_ascii_alphabetic());
    if is_name && is_version && text[..digit].len() < 4 && !letters.starts_with("rc") {
        return Some(text.len() - after.len());
    }
    Some(digit)
}

/// A version as projects write it in their tags (`curl-8_10_0`, `v1.2`, `n6.1`), in the
/// form it is compared in, with what is written before it. `project` may start the tag,
/// and have digits of its own.
fn tag<'a>(text: &'a str, project: &str) -> Option<(&'a str, String)> {
    let start = text
        .get(..project.len())
        .filter(|start| !project.is_empty() && start.eq_ignore_ascii_case(project))
        .map_or(0, str::len);
    // `5-1.16` for krb5: the name is cut before its digit.
    let name = project.trim_end_matches(|c: char| c.is_ascii_digit());
    let own = text
        .strip_prefix(&project[name.len()..])
        .filter(|_| name.len() < project.len());
    if let Some(version) = own.and_then(|rest| rest.strip_prefix('-'))
        && version.contains('.')
    {
        return tag(version, "");
    }
    let digit = start + first_digit(&text[start..])?;
    let version = text[digit..].to_lowercase();
    let version = version.strip_suffix("+incompatible").unwrap_or(&version);
    let version = version.strip_suffix("-na").unwrap_or(version);
    let version = version.strip_suffix("-final").unwrap_or(version);
    let version = milestone(version);
    let usable = version.len() <= 60
        && version
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"-_.+~:".contains(&b));
    usable.then(|| (&text[start..digit], version.replace('_', ".")))
}

/// `9.0.0-M1`, `9.0.0.M1` and `9.0.0-milestone1` come before 9.0.0, as a beta does.
fn milestone(version: &str) -> String {
    for mark in ["-milestone", "-m", ".m"] {
        if let Some((base, number)) = version.split_once(mark)
            && !number.is_empty()
            && number.bytes().all(|b| b.is_ascii_digit())
        {
            return format!("{base}-beta{number}");
        }
    }
    version.to_owned()
}

/// See [`tag`]: the version alone.
pub fn plain(text: &str, project: &str) -> Option<String> {
    tag(text, project).map(|(_, version)| version)
}

/// Whether what is before a version in a tag says it is one of the project itself, not
/// of a part with its own numbers (`cmd/protoc-gen-go-grpc/v1.6.2`, `@scope/part@1.0`).
pub fn plain_start(before: &str, names: &[String]) -> bool {
    if before.contains(['@', ':', ' ']) {
        return false;
    }
    match before.rsplit_once('/') {
        None => true,
        Some((directories, _)) => directories
            .split('/')
            .all(|part| known(&part.to_lowercase(), names)),
    }
}

/// The version of a tag of the project; `Err` when it is one of a part of it.
pub fn of_tag(text: &str, project: &str, names: &[String]) -> Option<Result<String, String>> {
    let (before, version) = tag(text, project)?;
    Some(if plain_start(before, names) && !is_part(before, names) {
        Ok(version)
    } else {
        Err(version)
    })
}

/// Whether a tag starts with the name of something else than the project
/// (`c2pa-v0.89.2` for c2patool).
fn is_part(before: &str, names: &[String]) -> bool {
    let before = before.to_lowercase();
    let name = before.strip_suffix('v').unwrap_or(&before);
    let Some(name) = name.strip_suffix(['-', '_']) else {
        return false;
    };
    !name.is_empty() && !name.split(['-', '_', '/']).any(|word| known(word, names))
}

fn known(word: &str, names: &[String]) -> bool {
    EMPTY.contains(&word) || names.iter().any(|name| name == word)
}

#[derive(Clone, PartialEq, Eq, Debug)]
enum Token {
    /// `<`, `<=`, `=`, `>`, `>=`.
    Sign(&'static str),
    Version(String),
    Branch(String),
    Comma,
    /// `to`, `through`, ` - `.
    To,
    And,
    Before,
    Fixed,
    From,
    Earlier,
    Later,
}

/// The tokens of a text, and whether all its names are of the project. `None` when a
/// word is not understood.
fn tokens(text: &str, project: &str, names: &[String]) -> Option<(Vec<Token>, bool)> {
    let (mut found, mut ours) = (Vec::new(), true);
    let spaced = text.replace([',', ';'], " , ");
    let alone = spaced.split_whitespace().count() == 1;
    for word in spaced.split_whitespace() {
        let mut word = word;
        while let Some(sign) = ["<=", ">=", "==", "=<", "=>", "<", ">", "="]
            .into_iter()
            .find(|sign| word.starts_with(sign))
        {
            word = &word[sign.len()..];
            found.push(Token::Sign(match sign {
                "==" => "=",
                "=<" => "<=",
                "=>" => ">=",
                sign => sign,
            }));
        }
        let lower = word.to_lowercase();
        let lower = lower.trim_end_matches([':', '.']);
        let token = match lower {
            "" if word.is_empty() => continue,
            "," => Token::Comma,
            "-" | "to" | "through" | "thru" | "until" => Token::To,
            "and" | "or" | "&" => Token::And,
            "before" | "prior" => Token::Before,
            "fixed" => Token::Fixed,
            "from" | "since" | "starting" => Token::From,
            "earlier" | "below" | "older" | "lower" | "previous" => Token::Earlier,
            "later" | "above" | "newer" | "higher" | "up" | "onwards" => Token::Later,
            "in" | "include" | "including" | "inclusive" => continue,
            lower if known(lower, names) => continue,
            lower => {
                if is_commit(lower) {
                    return None;
                }
                let branch = lower
                    .strip_suffix(".*")
                    .or_else(|| lower.strip_suffix(".x"))
                    .and_then(|start| tag(start, project));
                let whole = branch
                    .clone()
                    .or_else(|| tag(word.trim_end_matches([':', '.']), project));
                match whole {
                    Some((before, version)) => {
                        // `15 SP6` and `R32` are not versions that can be compared; a
                        // build is (`b8492`).
                        let short = !version.contains('.') && !before.is_empty();
                        let v = before.eq_ignore_ascii_case("v");
                        let build = alone && version.len() > 3;
                        if short && before.len() < 3 && !v && !build {
                            return None;
                        }
                        ours &= plain_start(before, names) && !is_part(before, names);
                        if branch.is_some() {
                            Token::Branch(version)
                        } else {
                            Token::Version(version)
                        }
                    }
                    // A name of something else; but a word of a sentence is not that.
                    None if found.is_empty()
                        && !DENIALS.contains(&lower)
                        && !lower.contains(['(', ')', '?', '!']) =>
                    {
                        ours = false;
                        continue;
                    }
                    None => return None,
                }
            }
        };
        found.push(token);
    }
    Some((found, ours))
}

/// What a text says, for the project whose [`names`] are given; `project` is what its
/// tags may start with.
pub fn read(text: &str, project: &str, names: &[String]) -> Said {
    let text = text.replace('\\', "");
    let text = text.trim();
    match text {
        "" | "0" | "0.0" | "0.0.0" | "-" | "n/a" => return Said::Nothing(Nothing::Zero),
        "*" => return Said::Nothing(Nothing::Any),
        _ if text.len() > LONGEST => return Said::NotUnderstood,
        _ => {}
    }
    let last = text.rsplit(' ').next().unwrap_or(text);
    // `0.0.0-20260107132229-b28ec5463ec5`: a commit, as Go names it.
    let mut parts = text.rsplit('-');
    if let (Some(commit), Some(time), Some(_)) = (parts.next(), parts.next(), parts.next())
        && commit.len() == 12
        && commit.bytes().all(|b| b.is_ascii_hexdigit())
        && time.len() >= 14
        && (time.bytes().rev().take(14)).all(|b| b.is_ascii_digit())
    {
        return Said::Commit;
    }
    if is_commit(text) || (text.to_lowercase().contains("commit") && is_commit(last)) {
        return Said::Commit;
    }
    // `Fixed in OpenSSL 3.0.3 (Affected 3.0.0,3.0.1,3.0.2)`: the list is the answer.
    if let Some((_, list)) = text.to_lowercase().split_once("(affected ") {
        return match list
            .strip_suffix(')')
            .and_then(|list| affected(list, project))
        {
            Some(ranges) => Said::Ranges { ranges, ours: true },
            None => Said::NotUnderstood,
        };
    }
    let Some((tokens, ours)) = tokens(text, project, names) else {
        return Said::NotUnderstood;
    };
    if tokens.is_empty() {
        return if ours {
            Said::Nothing(Nothing::Words)
        } else {
            Said::NotUnderstood
        };
    }
    match ranges(&tokens) {
        Some(ranges) => Said::Ranges { ranges, ours },
        None => Said::NotUnderstood,
    }
}

/// `3.0.0,3.0.1` or `1.1.1-1.1.1n,3.0.0`.
fn affected(list: &str, project: &str) -> Option<Vec<Range>> {
    list.split(',')
        .map(|item| {
            let item = item.trim();
            if let Some((from, to)) = item.split_once('-')
                && let (Some(from), Some(to)) = (plain(from, project), plain(to, project))
                && to.contains('.')
            {
                return Some(Range::Between(Some(from), Stop::At(to)));
            }
            plain(item, project)
                .filter(|_| !item.contains(' '))
                .map(Range::Exactly)
        })
        .collect()
}

/// The ranges a whole text draws. `None` when a part of it is not understood.
fn ranges(tokens: &[Token]) -> Option<Vec<Range>> {
    use Token::{And, Before, Branch, Comma, Earlier, Fixed, From, Later, Sign, To, Version};
    let mut found: Vec<Range> = Vec::new();
    // `Fixed in 6.9.12-26, 7.1.0-11`: what is said of the first is said of each.
    let mut before = false;
    let mut bare = 0;
    // `<= 3.6.10, < 2.11.24`: two ends, and no start to tell which versions each is of.
    let mut ends = 0;
    let mut rest = tokens;
    while !rest.is_empty() {
        let (range, used) = match rest {
            [Comma | And, ..] => {
                rest = &rest[1..];
                continue;
            }
            // `< < 2.11.15`.
            [Sign(_), Sign(_), ..] => {
                rest = &rest[1..];
                continue;
            }
            [Fixed, ..] if !before => {
                before = true;
                rest = &rest[1..];
                continue;
            }
            // `prior to 4.16.4`.
            [Before, To, ..] if !before => {
                before = true;
                rest = &rest[2..];
                continue;
            }
            [Before, Version(_), ..] if !before => {
                before = true;
                rest = &rest[1..];
                continue;
            }
            // `>= 4.3.0 < 4.9.4`, with a comma or without.
            [
                Sign(">=" | ">"),
                Version(from),
                Comma | And,
                Sign(sign),
                Version(to),
                ..,
            ] if sign.starts_with('<') => (between(Some(from), sign, to), 5),
            [Sign(">=" | ">"), Version(from), Sign(sign), Version(to), ..]
                if sign.starts_with('<') =>
            {
                (between(Some(from), sign, to), 4)
            }
            [
                Sign(sign),
                Version(to),
                Comma | And,
                Sign(">=" | ">"),
                Version(from),
                ..,
            ] if sign.starts_with('<') => (between(Some(from), sign, to), 5),
            [Sign(sign), Version(to), ..] if sign.starts_with('<') => {
                ends += 1;
                (between(None, sign, to), 2)
            }
            // Written alone: `>= 3.0.0, 3.5.0` is not understood.
            [Sign(">=" | ">"), Version(from)] => (Range::Since(from.clone()), 2),
            [Sign("="), Version(version), ..] => (Range::Exactly(version.clone()), 2),
            // `Tomcat 9 9.0.30 to 9.0.64`, `6.7.x 6.7.0`: a branch, then its versions.
            [Version(branch) | Branch(branch), Version(version), ..]
                if version == branch || version.starts_with(&format!("{branch}.")) =>
            {
                rest = &rest[1..];
                continue;
            }
            [Version(from), To, Version(to), ..] => {
                (Range::Between(Some(from.clone()), Stop::At(to.clone())), 3)
            }
            [From, Version(from), To, Version(to), ..] => {
                (Range::Between(Some(from.clone()), Stop::At(to.clone())), 4)
            }
            // `curl 4.9 to and including 7.82.0`.
            [Version(from), To, And, Version(to), ..] => {
                (Range::Between(Some(from.clone()), Stop::At(to.clone())), 4)
            }
            // `since 4.17.0, fixed in 4.17.2`.
            [
                From,
                Version(from),
                Comma | And,
                Fixed | Before,
                Version(to),
                ..,
            ] => (
                Range::Between(Some(from.clone()), Stop::Before(to.clone())),
                5,
            ),
            [From, Version(from)] => (Range::Since(from.clone()), 2),
            [Version(from), And, Later] => (Range::Since(from.clone()), 3),
            [Version(last), And, Earlier | Before, ..] => {
                (Range::Between(None, Stop::At(last.clone())), 3)
            }
            // `up to 3.2`.
            [Later, To, Version(last), ..] => (Range::Between(None, Stop::At(last.clone())), 3),
            [To, Version(last), ..] => (Range::Between(None, Stop::At(last.clone())), 2),
            [Version(version), Comma | And, ..] | [Version(version)] if before => {
                (Range::Between(None, Stop::Before(version.clone())), 1)
            }
            [Version(version), Comma, ..] | [Version(version)] => {
                bare += 1;
                (Range::Exactly(version.clone()), 1)
            }
            [Branch(branch), Comma, ..] | [Branch(branch)] => (Range::Branch(branch.clone()), 1),
            _ => return None,
        };
        // `Fixed in 2.1.x`, `fixed in 1.2.3 and later`: it ends there, and does not start.
        let range = match range {
            Range::Branch(end) | Range::Since(end) if before => {
                Range::Between(None, Stop::Before(end))
            }
            range => range,
        };
        found.push(range);
        rest = &rest[used..];
    }
    // `4.18.1, 4.17.7`: the versions concerned, or those that correct it?
    (!found.is_empty() && (ends < 2) && (bare < 2) && (bare == 0 || found.len() == 1))
        .then_some(found)
}

fn between(from: Option<&String>, sign: &str, to: &str) -> Range {
    let to = to.to_owned();
    let stop = if sign == "<" {
        Stop::Before(to)
    } else {
        Stop::At(to)
    };
    Range::Between(from.cloned(), stop)
}
