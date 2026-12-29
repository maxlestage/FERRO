//! `scripts/install.sh`, with programs that only say their version.

use std::path::Path;
use std::process::Command;

use ferro_testkit::{Entry, TempDir, output_of, sha256, tar_gz};

fn program(version: &str) -> String {
    format!("#!/bin/sh\necho 'ferro {version} (test)'\n")
}

/// Puts `version` where the script downloads from.
fn publish(at: &Path, version: &str) -> std::io::Result<()> {
    let archive = tar_gz(&[Entry::bin("ferro", &program(version))]);
    for os in ["linux", "macos"] {
        for arch in ["x86_64", "aarch64"] {
            let name = format!("ferro-{os}-{arch}.tar.gz");
            std::fs::write(at.join(&name), &archive)?;
            let digest = format!("{}  {name}\n", sha256(&archive));
            std::fs::write(at.join(format!("{name}.sha256")), digest)?;
        }
    }
    Ok(())
}

#[test]
fn the_script_installs_updates_and_does_not_go_back_by_itself() {
    let dir = TempDir::new("installer");
    let (dl, home) = (dir.path().join("dl"), dir.path().join("home"));
    std::fs::create_dir_all(&dl).unwrap();
    let run = |older: bool| {
        let script = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../scripts/install.sh");
        let mut command = Command::new("sh");
        command
            .arg(script)
            .env("FERRO_HOME", &home)
            .env("FERRO_DOWNLOAD_URL", format!("file://{}", dl.display()));
        if older {
            command.env("FERRO_OLDER", "1");
        }
        let output = output_of(&mut command);
        assert!(output.status.success(), "{output:?}");
        String::from_utf8(output.stdout).unwrap()
    };
    let here = |name: &str| std::fs::read_to_string(home.join("bin").join(name)).unwrap();
    publish(&dl, "0.99.0").unwrap();
    run(false);
    assert_eq!(here("ferro"), program("0.99.0"));
    publish(&dl, "0.100.1").unwrap();
    run(false);
    assert_eq!(here("ferro"), program("0.100.1"));
    assert_eq!(here("ferro.previous"), program("0.99.0"));

    publish(&dl, "0.100.0").unwrap();
    let said = run(false);
    assert!(said.contains("nothing was changed"), "{said}");
    assert_eq!(here("ferro"), program("0.100.1"));
    run(true);
    assert_eq!(here("ferro"), program("0.100.0"));
}
