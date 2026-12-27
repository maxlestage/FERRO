//! A program of others, run for a moment to see whether it works: with nothing of the
//! user, no network, one directory to write in, and a time after which it is ended with
//! everything it started.

use std::ffi::OsString;
use std::io::{self, Read};
use std::os::unix::process::{CommandExt, ExitStatusExt};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use crate::{Isolation, Place, Step, View, stable};

/// What is kept of what it prints: the beginning, and as much of the end.
const KEPT_OUTPUT: usize = 8 * 1024;

/// A program, and all that it is given.
#[derive(Clone, Copy, Debug)]
pub struct Contained<'a> {
    pub program: &'a str,
    pub args: &'a [String],
    /// Its home, which is there: the only directory it writes in.
    pub home: &'a Path,
    /// What it reads besides the programs and libraries of the system.
    pub readable: &'a [PathBuf],
    /// Where it finds commands (`PATH`).
    pub path: &'a [PathBuf],
    pub limit: Duration,
}

/// How it ended.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Ended {
    /// `None`: a signal ended it.
    pub code: Option<i32>,
    /// It was still running at the end of its time.
    pub too_long: bool,
    /// What it printed, both outputs together, the middle left out when it is long. It is
    /// the text of others: to be made fit before it is shown.
    pub output: String,
    pub took: Duration,
}

impl Ended {
    pub fn success(&self) -> bool {
        self.code == Some(0) && !self.too_long
    }
}

/// Runs it. With no `isolation`, only its environment and its time are limited: it runs
/// with the rights of the user, who has to have agreed.
pub fn run_isolated(isolation: Option<&Isolation>, what: &Contained<'_>) -> io::Result<Ended> {
    let home = what.home.canonicalize()?;
    let temporary = home.join("tmp");
    std::fs::create_dir_all(&temporary)?;
    let mut command = match isolation {
        Some(isolation) => {
            let step = Step {
                program: what.program.to_owned(),
                args: what.args.to_vec(),
                network: false,
            };
            isolation.command(&step, &[Place::at(home.clone())], &view(what.readable))
        }
        None => {
            let mut command = Command::new(what.program);
            command.args(what.args);
            command
        }
    };
    let (output, writes) = io::pipe()?;
    command
        .current_dir(&home)
        .env_clear()
        .stdin(Stdio::null())
        .stdout(writes.try_clone()?)
        .stderr(writes)
        // Of its own, to be ended as a whole.
        .process_group(0);
    let same = ["LANG", "LC_ALL", "TZ", "USER", "LOGNAME", "TERM"];
    let variables = stable::variables(0).into_iter();
    command.envs(variables.filter(|(name, _)| same.contains(name)));
    command.env("PATH", joined(what.path)?);
    command.env("HOME", &home).env("TMPDIR", &temporary);
    // Python keeps what it compiled there, and runs none of what is kept in the packages:
    // nobody verified it.
    command.env("PYTHONPYCACHEPREFIX", home.join(".pycache"));

    let started = Instant::now();
    let mut child = command.spawn()?;
    // It holds the other end of the pipe too.
    drop(command);
    let printed = Printed::read(output);
    let mut pause = Duration::from_millis(2);
    let (status, too_long) = loop {
        if let Some(status) = child.try_wait()? {
            break (status, false);
        }
        if started.elapsed() >= what.limit {
            ferro_platform::end_all(child.id());
            break (child.wait()?, true);
        }
        std::thread::sleep(pause);
        pause = (pause * 2).min(Duration::from_millis(50));
    };
    let took = started.elapsed();
    // What it left running goes with it.
    if !too_long {
        ferro_platform::end_all(child.id());
    }
    Ok(Ended {
        code: status.code().filter(|_| status.signal().is_none()),
        too_long,
        output: printed.text(),
        took,
    })
}

/// The system, and `readable`: no toolchain nor setting of the user, as a build has.
pub(crate) fn view(readable: &[PathBuf]) -> View {
    let home = std::env::var_os("HOME").map(PathBuf::from);
    let system: Vec<PathBuf> = crate::SYSTEM.iter().map(PathBuf::from).collect();
    let mut view = View::new(home.as_deref(), &system, readable);
    // Reached by the name it was given, when a link leads there: the commands of FERRO are
    // links that have it.
    for path in readable {
        if let Ok(real) = path.canonicalize()
            && real != *path
        {
            view.fixed.push(Place {
                real,
                seen: path.clone(),
            });
        }
    }
    view
}

fn joined(directories: &[PathBuf]) -> io::Result<OsString> {
    std::env::join_paths(directories).map_err(|e| io::Error::new(io::ErrorKind::InvalidInput, e))
}

/// What is kept of an output.
#[derive(Default)]
struct Kept {
    start: Vec<u8>,
    end: Vec<u8>,
    /// Something between the two is lost.
    cut: bool,
}

/// The output of a program, read as it comes so that it never waits.
struct Printed {
    kept: Arc<Mutex<Kept>>,
    reader: std::thread::JoinHandle<()>,
}

impl Printed {
    fn read(mut from: impl Read + Send + 'static) -> Printed {
        let kept = Arc::new(Mutex::new(Kept::default()));
        let shared = Arc::clone(&kept);
        let reader = std::thread::spawn(move || {
            let mut buffer = [0; 8 * 1024];
            while let Ok(read) = from.read(&mut buffer) {
                if read == 0 {
                    break;
                }
                let Ok(mut kept) = shared.lock() else { break };
                let Kept { start, end, cut } = &mut *kept;
                let room = read.min(KEPT_OUTPUT - start.len());
                start.extend_from_slice(&buffer[..room]);
                end.extend_from_slice(&buffer[room..read]);
                let more = end.len().saturating_sub(KEPT_OUTPUT);
                end.drain(..more);
                *cut |= more > 0;
            }
        });
        Printed { kept, reader }
    }

    /// Everything it printed. A program that could not be ended may still hold the output:
    /// it is not waited for.
    fn text(self) -> String {
        for _ in 0..100 {
            if self.reader.is_finished() {
                break;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        let Ok(kept) = self.kept.lock() else {
            return String::new();
        };
        let Kept { start, end, cut } = &*kept;
        let gap: &[u8] = if *cut { b"\n[...]\n" } else { b"" };
        String::from_utf8_lossy(&[start, gap, end].concat()).into_owned()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ferro_testkit::TempDir;

    fn isolation() -> Option<Isolation> {
        Isolation::detect()
            .map_err(|reason| eprintln!("no isolation on this system ({reason}): test skipped"))
            .ok()
    }

    fn run(isolation: Option<&Isolation>, home: &Path, script: &str, limit: u64) -> Ended {
        let args = ["-c", script].map(str::to_owned);
        let path = ["/usr/bin", "/bin"].map(PathBuf::from);
        let what = Contained {
            program: "/bin/sh",
            args: &args,
            home,
            readable: &[],
            path: &path,
            limit: Duration::from_millis(limit),
        };
        run_isolated(isolation, &what).unwrap()
    }

    #[test]
    fn what_it_prints_and_how_it_ends_are_told() {
        let dir = TempDir::new("contained");
        for isolation in [None, isolation()] {
            let isolation = isolation.as_ref();
            let ended = run(
                isolation,
                dir.path(),
                "echo out; echo err >&2; exit 3",
                20_000,
            );
            assert_eq!((ended.code, ended.too_long), (Some(3), false));
            assert_eq!(ended.output, "out\nerr\n");
            assert!(!ended.success());
            // Nothing is asked of anyone, and nothing of the user is given.
            let script = "read -r line || echo closed; echo \"$HOME|$TMPDIR|$PATH\"; env";
            let ended = run(isolation, dir.path(), script, 20_000);
            let home = dir.path().canonicalize().unwrap();
            let home = home.display();
            let start = format!("closed\n{home}|{home}/tmp|/usr/bin:/bin\n");
            assert!(
                ended.success() && ended.output.starts_with(&start),
                "{ended:?}"
            );
            assert!(!ended.output.contains("CARGO"), "{}", ended.output);
            // No Python runs what is kept compiled in the packages.
            let kept = format!("\nPYTHONPYCACHEPREFIX={home}/.pycache\n");
            assert!(ended.output.contains(&kept), "{}", ended.output);
        }
    }

    #[test]
    fn a_long_output_is_cut_in_the_middle() {
        let dir = TempDir::new("contained-long");
        let script =
            "echo first; i=0; while [ $i -lt 9000 ]; do echo $i-$i-$i; i=$((i+1)); done; echo last";
        let ended = run(None, dir.path(), script, 60_000);
        assert!(ended.success());
        assert!(ended.output.starts_with("first\n") && ended.output.ends_with("last\n"));
        assert!(ended.output.contains("\n[...]\n"));
        assert!(
            ended.output.len() < 3 * KEPT_OUTPUT,
            "{}",
            ended.output.len()
        );
    }

    /// The time over, or the program done: nothing it started goes on.
    #[test]
    fn it_is_ended_with_everything_it_started() {
        let dir = TempDir::new("contained-end");
        let beat = dir.path().join("beat");
        for isolation in [None, isolation()] {
            // In another group, as a server that is started does.
            let apart = match Path::new("/usr/bin/setsid").exists() {
                true => "setsid ",
                false => "",
            };
            let child =
                format!("{apart}sh -c 'while :; do echo x >> \"$HOME/beat\"; sleep 0.05; done' &");
            for (rest, too_long) in [("sleep 60", true), ("sleep 0.5", false)] {
                if !too_long && isolation.is_none() {
                    // Its parent gone, it is only found in the group.
                    continue;
                }
                let started = Instant::now();
                let ended = run(
                    isolation.as_ref(),
                    dir.path(),
                    &format!("{child} {rest}"),
                    1_000,
                );
                assert_eq!(ended.too_long, too_long, "{ended:?}");
                assert_eq!(ended.success(), !too_long);
                assert!(started.elapsed() < Duration::from_secs(20));
                // The time for a killed one to go.
                std::thread::sleep(Duration::from_millis(300));
                let size = || std::fs::metadata(&beat).unwrap().len();
                let before = size();
                assert!(before > 0, "it had started");
                std::thread::sleep(Duration::from_millis(300));
                assert_eq!(size(), before, "it goes on ({isolation:?}, {rest})");
                std::fs::remove_file(&beat).unwrap();
            }
        }
    }

    /// Neither the network, nor the files of the user, nor a place to write but its home.
    #[test]
    fn it_reaches_nothing_but_its_home() {
        let Some(isolation) = isolation() else { return };
        let dir = TempDir::new("contained-jail");
        let home = dir.path().join("home");
        std::fs::create_dir(&home).unwrap();
        let (secret, elsewhere) = (dir.path().join("secret"), dir.path().join("written"));
        std::fs::write(&secret, "secret").unwrap();
        // It would answer.
        let server = ferro_testkit::TestServer::start();
        let address = server.serve("/hello", "hello");
        let port = address
            .rsplit(':')
            .next()
            .unwrap()
            .split('/')
            .next()
            .unwrap();
        let reach = "command -v curl > /dev/null && curl -s --max-time 5 \"http://127.0.0.1:PORT/hello\" && echo reached";
        let script = format!(
            "cat '{}'; echo x > '{}'; echo x > /usr/ferro-test; {}; echo inside > inside; echo end",
            secret.display(),
            elsewhere.display(),
            reach.replace("PORT", port)
        );
        let ended = run(Some(&isolation), &home, &script, 20_000);
        assert!(ended.output.ends_with("end\n"), "{}", ended.output);
        assert!(!ended.output.contains("secret\n") && !ended.output.contains("reached"));
        assert!(!elsewhere.exists() && !Path::new("/usr/ferro-test").exists());
        assert!(home.join("inside").is_file());
        assert_eq!(server.hits("/hello"), 0);
        // The same, without isolation, does reach them: the test means something.
        let script = script.replace("echo x > /usr/ferro-test;", "");
        let ended = run(None, &home, &script, 20_000);
        assert!(ended.output.contains("secret") && elsewhere.exists());
    }
}
