//! What Ruby makes of what a formula, or a cask, says: as Homebrew does, or refused.

use super::*;

const SUM: &str = "dddddddddddddddddddddddddddddddddddddddddddddddddddddddddddddddd";

fn cask_url(version: &str, url: &str) -> String {
    let text = format!(
        "cask \"viewer\" do\n  version \"{version}\"\n  sha256 \"{SUM}\"\n  url \"{url}\"\n  \
         name \"Viewer\"\n  app \"Viewer.app\"\nend\n"
    );
    match on(Os::Macos, Arch::Aarch64, "viewer", &text) {
        Ok(Item::Application(cask)) => cask.urls[0].clone(),
        other => format!("{other:?}"),
    }
}

#[test]
fn the_parts_of_a_cask_version_stop_at_the_comma() {
    let url = "https://example.com/#{version.major}/#{version.major_minor}/v.zip";
    let said = [("1.2,345"), ("4,123"), ("1.2-3")].map(|v| cask_url(v, url));
    // What `Cask::DSL::Version` gives, run with Ruby.
    assert_eq!(
        said,
        [
            "https://example.com/1/1.2/v.zip",
            "https://example.com/4/4.123/v.zip",
            "https://example.com/1/1.2-3/v.zip"
        ]
    );
}

#[test]
fn the_parts_of_a_formula_version_are_those_of_homebrew() {
    let text = small("", "    bin.install \"small\"").replace(
        "version \"1.0\"\n  url \"https://example.com/small-1.0.tar.gz\"",
        "version \"2.0b3\"\n  url \"https://example.com/#{version.major_minor}/small.tar.gz\"",
    );
    let read = package(on(Os::Macos, Arch::Aarch64, "small", &text));
    assert_eq!(read.source.url(), "https://example.com/2.0/small.tar.gz");
}

#[test]
fn a_copy_of_what_is_in_a_directory_does_not_copy_the_directory() {
    let dir = TempDir::new("tap-dot");
    let entries = [Entry::bin("dist/run", "#!/bin/sh\n"), Entry::file("x", "x")];
    let install = "    libexec.mkpath\n    cp_r \"dist/.\", libexec\n    bin.write_exec_script libexec/\"run\"";
    let keg = made(&dir, "", install, &entries).unwrap();
    let files = files_in(&keg.join("libexec"));
    assert!(keg.join("libexec/run").exists(), "{files:?}");
}

#[test]
fn an_option_that_takes_away_leaves_the_thing_by_default() {
    let dir = TempDir::new("tap-option");
    let entries = [
        Entry::bin("small", "#!/bin/sh\n"),
        Entry::bin("helper", "#!/bin/sh\n"),
    ];
    let more = "  option \"without-helper\", \"Do not install the helper\"";
    let install = "    bin.install \"small\"\n    bin.install \"helper\" if build.with? \"helper\"";
    let keg = made(&dir, more, install, &entries).unwrap();
    assert!(keg.join("bin/helper").exists());
}

#[test]
fn a_text_that_is_added_to_keeps_what_is_added() {
    let dir = TempDir::new("tap-push");
    let entries = [Entry::bin("small", "x"), Entry::file("x", "x")];
    let install = "    libexec.install \"small\"\n    s = \"#!/bin/sh\\n\"\n    \
                   s << \"exec small\\n\"\n    (bin/\"small\").write s";
    let keg = made(&dir, "", install, &entries).unwrap();
    let text = std::fs::read_to_string(keg.join("bin/small")).unwrap();
    assert_eq!(text, "#!/bin/sh\nexec small\n");
}

#[test]
fn a_document_between_single_quotes_is_as_it_is_written() {
    let dir = TempDir::new("tap-raw");
    let entries = [Entry::bin("small", "x"), Entry::file("x", "x")];
    let install = "    (bin/\"small\").write <<~'EOS'\n      #!/bin/sh\n      echo \"$1\" | sed 's/\\\\/x/'\n    EOS";
    let keg = made(&dir, "", install, &entries).unwrap();
    let text = std::fs::read_to_string(keg.join("bin/small")).unwrap();
    assert_eq!(text, "#!/bin/sh\necho \"$1\" | sed 's/\\\\/x/'\n");
}

#[test]
fn a_hidden_file_beside_the_only_directory_changes_nothing() {
    for hidden in [".DS_Store", "._small-1.0"] {
        let dir = TempDir::new("tap-hidden");
        let entries = [
            Entry::file(hidden, "mac"),
            Entry::bin("small-1.0/small", "#!/bin/sh\n"),
        ];
        let said = made(&dir, "", "    bin.install \"small\"", &entries);
        assert!(said.is_ok(), "{hidden}: {said:?}");
    }
}

#[test]
fn a_file_that_a_pattern_may_not_find_decides() {
    let dir = TempDir::new("tap-first");
    let entries = [Entry::bin("small", "#!/bin/sh\n"), Entry::file("x", "x")];
    let install = "    bin.install \"small\"\n    page = Dir[\"man/*.1\"].first\n    man1.install page if page";
    let said = made(&dir, "", install, &entries);
    assert!(said.is_ok(), "{said:?}");
}

#[test]
fn a_file_or_another_one_is_the_one_that_is_there() {
    let dir = TempDir::new("tap-or");
    let entries = [Entry::bin("small", "#!/bin/sh\n"), Entry::file("x", "x")];
    let install = "    bin.install(Dir[\"small-*\"].first || \"small\")";
    let said = made(&dir, "", install, &entries);
    assert!(said.is_ok(), "{said:?}");
}

#[test]
fn a_pattern_that_finds_nothing_is_only_told() {
    let dir = TempDir::new("tap-none");
    let entries = [
        Entry::bin("small", "#!/bin/sh\n"),
        Entry::file("LICENSE", "x"),
    ];
    let install = "    bin.install \"small\"\n    man1.install Dir[\"man/*.1\"]";
    let said = made(&dir, "", install, &entries);
    assert!(said.is_ok(), "{said:?}");
}

#[test]
fn the_home_of_the_user_is_written_whole_in_a_command() {
    let text = format!(
        "cask \"viewer\" do\n  version \"1\"\n  sha256 \"{SUM}\"\n  url \"https://example.com/v.zip\"\n  \
         name \"Viewer\"\n  app \"Viewer.app\"\n  postflight do\n    system_command \"/bin/mkdir\", \
         args: [\"-p\", \"#{{Dir.home}}/Library/Viewer\"]\n  end\nend\n"
    );
    let Item::Application(cask) = on(Os::Macos, Arch::Aarch64, "viewer", &text).unwrap() else {
        panic!()
    };
    let said = serde_json::to_string(&cask.artifacts).unwrap();
    assert!(!said.contains("\"~/Library/Viewer\""), "{said}");
}

#[test]
fn a_socket_that_is_not_understood_is_refused() {
    let service = |line: &str| {
        let text = small(
            &format!("  service do\n    run [opt_bin/\"small\"]\n    {line}\n  end"),
            "    bin.install \"small\"",
        );
        on(Os::Macos, Arch::Aarch64, "small", &text).map(|i| package(Ok(i)).formula)
    };
    let line = "sockets \"tcp:127.0.0.1\"";
    let read = service(line).map(|formula| {
        crate::service::Service::read(
            &formula,
            &Prefix::new(Path::new("/opt/homebrew")),
            Path::new("/Users/me"),
            false,
        )
        .map(|s| s.plist())
    });
    assert!(!matches!(read, Ok(Some(_))), "{line}");
}

#[test]
fn what_is_not_known_the_same_is_not_said_different() {
    for condition in ["RUBY_PLATFORM == \"arm64-darwin25\"", "Dir[\"x*\"] == []"] {
        let text = small("", &format!("    bin.install \"small\" if {condition}"));
        let read = on(Os::Macos, Arch::Aarch64, "small", &text);
        assert!(read.is_err(), "{condition}");
    }
    let text = small(
        "  depends_on macos: :golden_retriever",
        "    bin.install \"small\"",
    );
    assert!(on(Os::Macos, Arch::Aarch64, "small", &text).is_err());
}

#[test]
fn whether_a_pattern_finds_something_is_known_when_it_is_unpacked() {
    let install = "    bin.install \"small\"\n    \
                   doc.install \"a.txt\" if Dir[\"*.txt\"].any?\n    \
                   doc.install \"small.md\" unless Dir[\"*.md\"].empty?\n    \
                   first = Dir[\"*.pdf\"].first\n    \
                   doc.install \"none\" unless first.nil?";
    let dir = TempDir::new("tap-any");
    let entries = [
        Entry::bin("small", "#!/bin/sh\n"),
        Entry::file("a.txt", "x"),
    ];
    let keg = made(&dir, "", install, &entries).unwrap();
    assert!(
        keg.join("share/doc/small/a.txt").exists(),
        "{:?}",
        files_in(&keg)
    );
}

#[test]
fn the_names_of_a_block_are_its_own() {
    let install = "    tool = \"small\"\n    \
                   %w[a.txt b.txt].each { |tool| doc.install tool }\n    \
                   bin.install tool";
    let dir = TempDir::new("tap-block");
    let entries = [
        Entry::bin("small", "#!/bin/sh\n"),
        Entry::file("a.txt", "x"),
        Entry::file("b.txt", "x"),
    ];
    let keg = made(&dir, "", install, &entries).unwrap();
    assert!(keg.join("bin/small").exists(), "{:?}", files_in(&keg));
}
