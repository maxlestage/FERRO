//! Helpers for the tests of FERRO: a small HTTP server on the loopback interface, and
//! archives built in memory, including the malicious ones a package manager must
//! refuse.

mod archives;
mod jws;
mod server;
mod sigstore;

pub use archives::{Entry, tar_gz, tar_gz_dated, tar_xz, xz, zip};
pub use jws::{CATALOG_KEY_ID, catalog_key, signed_catalog};
pub use server::TestServer;
pub use sigstore::{Sigstore, Workflow};

/// The SHA-256 digest of bytes, as hexadecimal.
pub fn sha256(bytes: &[u8]) -> String {
    ferro_security::hash_reader(bytes)
        .map(|digest| digest.as_str().to_owned())
        .unwrap_or_default()
}

/// A new empty directory for a test, removed when the value is dropped.
#[derive(Debug)]
pub struct TempDir(std::path::PathBuf);

impl TempDir {
    pub fn new(label: &str) -> TempDir {
        use std::sync::atomic::{AtomicU32, Ordering};
        static NEXT: AtomicU32 = AtomicU32::new(0);
        let dir = std::env::temp_dir().join(format!(
            "ferro-test-{label}-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("a temporary directory");
        // Without symbolic links in the way (/tmp on macOS is one).
        TempDir(dir.canonicalize().expect("a real path"))
    }

    pub fn path(&self) -> &std::path::Path {
        &self.0
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// What a program that the test has just written answers. Another test, in the same process,
/// may be starting one of its own at that moment: for an instant it holds the files that were
/// being written, and Linux refuses to run them ("Text file busy").
pub fn output(program: &std::path::Path) -> std::process::Output {
    output_of(&mut std::process::Command::new(program))
}

/// The same, with its arguments, its environment, its user.
pub fn output_of(command: &mut std::process::Command) -> std::process::Output {
    for _ in 0..500 {
        match command.output() {
            Err(e) if e.kind() == std::io::ErrorKind::ExecutableFileBusy => {
                std::thread::sleep(std::time::Duration::from_millis(10));
            }
            result => return result.unwrap_or_else(|e| panic!("{command:?}: {e}")),
        }
    }
    panic!("{command:?}: still being written")
}

/// Makes Ctrl+C end the programs this process starts from now on, as it does by itself. A
/// script leaves what it starts in the background without it, and its programs with it. At
/// `exec`, a signal that is ignored stays so; one that is answered does not.
pub fn hear_ctrl_c() {
    use signal_hook::{consts::SIGINT, flag::register_conditional_default};
    static ONCE: std::sync::Once = std::sync::Once::new();
    // This process still ends with it.
    let always = std::sync::Arc::new(true.into());
    ONCE.call_once(|| {
        register_conditional_default(SIGINT, always).expect("a signal that can be answered");
    });
}

/// The archive of a made-up tool: `<name>-<version>/bin/<name>`, a script that prints
/// `<name> <version>`, and a README.
pub fn tool_archive(name: &str, version: &str) -> Vec<u8> {
    let root = format!("{name}-{version}");
    tar_gz(&[
        Entry::Dir(format!("{root}/")),
        Entry::bin(
            &format!("{root}/bin/{name}"),
            &format!("#!/bin/sh\necho {name} {version}\n"),
        ),
        Entry::file(&format!("{root}/README.md"), "read me"),
    ])
}

/// The formula (FFM) of an archive made by [`tool_archive`], with a binary for each
/// supported platform (the "binary" is a script: it runs everywhere).
pub fn tool_formula(
    name: &str,
    version: &str,
    url: &str,
    digest: &str,
    dependencies: &[&str],
) -> String {
    let mut text = format!(
        "schema = 1\n\n[package]\nname = \"{name}\"\nversion = \"{version}\"\ndescription = \"The {name} tool\"\nhomepage = \"https://example.org/{name}\"\nlicense = \"MIT\"\n\n[platform]\nos = [\"macos\", \"linux\"]\narch = [\"x86_64\", \"aarch64\"]\n\n[dependencies]\npackages = [{}]\n",
        dependencies
            .iter()
            .map(|d| format!("\"{d}\""))
            .collect::<Vec<_>>()
            .join(", ")
    );
    for os in ["macos", "linux"] {
        for arch in ["x86_64", "aarch64"] {
            text.push_str(&format!(
                "\n[[binary]]\nos = \"{os}\"\narch = \"{arch}\"\nurl = \"{url}\"\nsha256 = \"{digest}\"\nstrip_components = 1\n"
            ));
        }
    }
    text.push_str(&format!("\n[install]\nbin = [\"bin/{name}\"]\n"));
    text
}

/// Publishes a made-up tool: its archive on `server`, its formula in the local
/// registry `registry` under `registries`. Returns the path of the formula.
pub fn publish_tool(
    server: &TestServer,
    registries: &std::path::Path,
    registry: &str,
    name: &str,
    version: &str,
    dependencies: &[&str],
) -> std::path::PathBuf {
    let archive = tool_archive(name, version);
    let url = server.serve(&format!("/{name}-{version}.tar.gz"), archive.clone());
    let directory = registries.join(registry).join("formulas").join(name);
    std::fs::create_dir_all(&directory).expect("a registry directory");
    let file = directory.join(format!("{name}-{version}.toml"));
    std::fs::write(
        &file,
        tool_formula(name, version, &url, &sha256(&archive), dependencies),
    )
    .expect("a formula file");
    file
}

/// What Python writes by itself of a module, but for the code: its version, then the date and
/// the size of the source.
pub fn compiled_python(source: &std::path::Path) -> Vec<u8> {
    let file = std::fs::metadata(source).expect("a module");
    let date = file.modified().expect("its date");
    let date = date.duration_since(std::time::UNIX_EPOCH).expect("a date");
    let low = |number: u64| (number as u32).to_le_bytes();
    let version = [0x2b, 0x0e, b'\r', b'\n'];
    let parts = [version, [0; 4], low(date.as_secs()), low(file.len())];
    let mut compiled = parts.concat();
    compiled.extend(b"the code");
    compiled
}

/// Publishes a tool that is built from source: an archive whose Makefile writes
/// `out/<name>` (a script printing `<name> <version> built`), and its formula, without
/// any precompiled binary. Returns the path of the formula.
pub fn publish_source_tool(
    server: &TestServer,
    registries: &std::path::Path,
    registry: &str,
    name: &str,
    version: &str,
) -> std::path::PathBuf {
    let makefile = format!(
        "all:\n\tmkdir -p out\n\tprintf '#!/bin/sh\\necho {name} {version} built\\n' > out/{name}\n\tchmod +x out/{name}\n"
    );
    publish_source(
        server,
        &registries.join(registry),
        (name, version),
        &[(Entry::file("Makefile", &makefile), 0)],
        "system = \"make\"",
        &[&format!("out/{name}")],
    )
}

/// Publishes the version of a package built from `files` (each with its date) in the
/// directory of a registry: its source archive, and its formula, with this `[build]`
/// and these artifacts, the first of which is its command. Returns the formula file.
pub fn publish_source(
    server: &TestServer,
    registry: &std::path::Path,
    (name, version): (&str, &str),
    files: &[(Entry, u64)],
    build: &str,
    artifacts: &[&str],
) -> std::path::PathBuf {
    let mut entries = vec![(Entry::Dir(format!("{name}-{version}/")), 0)];
    for (entry, date) in files {
        let mut entry = entry.clone();
        if let Entry::File { path, .. } = &mut entry {
            *path = format!("{name}-{version}/{path}");
        }
        entries.push((entry, *date));
    }
    let archive = tar_gz_dated(&entries);
    let url = server.serve(&format!("/{name}-{version}-src.tar.gz"), archive.clone());
    let text = format!(
        "schema = 1\n\n[package]\nname = \"{name}\"\nversion = \"{version}\"\ndescription = \"The {name} tool, built from source\"\nlicense = \"MIT\"\n\n[platform]\nos = [\"macos\", \"linux\"]\narch = [\"x86_64\", \"aarch64\"]\n\n[source]\ntype = \"archive\"\nurl = \"{url}\"\nsha256 = \"{}\"\n\n[build]\n{build}\n\n[install]\nartifacts = {artifacts:?}\nbin = [\"{name}\"]\n",
        sha256(&archive)
    );
    let directory = registry.join("formulas").join(name);
    std::fs::create_dir_all(&directory).expect("a registry directory");
    let file = directory.join(format!("{name}-{version}.toml"));
    std::fs::write(&file, text).expect("a formula file");
    file
}

/// Adds `files` (`formulas/…`) to the manifest of the delegation `name` of the registry
/// in `directory`, and signs it with the key saved in `key`: as someone who has that key
/// can, without the checks of `ferro tap sign`.
pub fn sign_by_hand(
    directory: &std::path::Path,
    name: &str,
    key: &std::path::Path,
    files: &[&str],
) {
    let manifest = directory.join(format!("delegations/{name}.toml"));
    let mut text = std::fs::read_to_string(&manifest).expect("a delegated manifest");
    for file in files {
        let content = std::fs::read(directory.join(file)).expect("a formula");
        text.push_str(&format!(
            "\n[[file]]\npath = \"{file}\"\nsha256 = \"{}\"\n",
            sha256(&content)
        ));
    }
    std::fs::write(&manifest, &text).expect("the manifest is written");
    let key = std::fs::read_to_string(key).expect("a key file");
    let key = ferro_security::SecretKey::parse(&key).expect("a key");
    let context = format!("ferro registry delegation v1: {name}");
    let signature = key.sign(&context, text.as_bytes());
    std::fs::write(manifest.with_extension("sig"), format!("{signature}\n"))
        .expect("the signature is written");
}

// Only Linux refuses to run a program that is still being written.
#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::*;

    #[test]
    #[allow(clippy::unwrap_used)]
    fn a_program_still_held_open_is_waited_for() {
        use std::os::unix::fs::OpenOptionsExt;
        let dir = TempDir::new("testkit-busy");
        let program = dir.path().join("program");
        let mut writing = std::fs::File::options();
        let mut file = writing
            .write(true)
            .create(true)
            .mode(0o755)
            .open(&program)
            .unwrap();
        std::io::Write::write_all(&mut file, b"#!/bin/sh\necho ready\n").unwrap();
        let busy = std::process::Command::new(&program).output().unwrap_err();
        assert_eq!(busy.kind(), std::io::ErrorKind::ExecutableFileBusy);
        let holder = std::thread::spawn(move || {
            std::thread::sleep(std::time::Duration::from_millis(50));
            drop(file);
        });
        assert_eq!(output(&program).stdout, b"ready\n");
        holder.join().unwrap();
    }
}
