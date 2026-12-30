//! An HTTP server for tests: serves bytes from memory on `127.0.0.1`, with what makes
//! downloads hard (errors, redirections, connections cut in the middle, ranges).

use std::collections::HashMap;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::{Arc, Mutex};

#[derive(Clone, Debug, Default)]
struct Route {
    body: Vec<u8>,
    /// Answer `500` to that many requests first.
    failures: usize,
    /// Cut the connection after that many bytes of the body, once.
    cut_after: Option<usize>,
    cut_each: Option<usize>,
    /// Say nothing, or nothing more after that many bytes of the body, until released.
    hold: Option<Option<usize>>,
    redirect: Option<String>,
    /// Answer this status, and nothing else.
    status: Option<u16>,
    /// More headers to answer with, by name.
    headers: Vec<(String, String)>,
    /// What to answer to the requests whose body contains a text, instead of `body`.
    answers: Vec<(String, Vec<u8>)>,
}

/// One request: its path, without the query string, its headers and what it sent.
#[derive(Clone, Debug)]
struct Request {
    path: String,
    headers: Vec<(String, String)>,
    body: Vec<u8>,
}

#[derive(Debug, Default)]
struct State {
    routes: HashMap<String, Route>,
    /// Every request, in order.
    requests: Vec<Request>,
    /// Nobody is answered.
    gone: bool,
}

/// A server that lives as long as the value.
#[derive(Debug)]
pub struct TestServer {
    address: String,
    state: Arc<Mutex<State>>,
}

impl TestServer {
    pub fn start() -> TestServer {
        let listener = TcpListener::bind("127.0.0.1:0").expect("a free port");
        let address = listener.local_addr().expect("an address").to_string();
        let state = Arc::new(Mutex::new(State::default()));
        let shared = state.clone();
        std::thread::spawn(move || {
            for stream in listener.incoming().flatten() {
                let shared = shared.clone();
                std::thread::spawn(move || handle(stream, &shared));
            }
        });
        TestServer { address, state }
    }

    /// The address of `path` on this server.
    pub fn url(&self, path: &str) -> String {
        format!("http://{}{path}", self.address)
    }

    fn route(&self, path: &str, change: impl FnOnce(&mut Route)) {
        let mut state = self.state.lock().expect("state");
        change(state.routes.entry(path.to_owned()).or_default());
    }

    /// From now on nobody is answered, as when a server no longer exists.
    pub fn leave(&self) {
        self.state.lock().expect("state").gone = true;
    }

    /// Serves `body` at `path`; returns its address.
    pub fn serve(&self, path: &str, body: impl Into<Vec<u8>>) -> String {
        let body = body.into();
        self.route(path, |route| route.body = body);
        self.url(path)
    }

    /// Serves every file under `dir` at `prefix/<relative path>` (a Git repository
    /// over the "dumb" HTTP protocol, a static site…); returns the address of `prefix`.
    pub fn serve_tree(&self, prefix: &str, dir: &std::path::Path) -> String {
        fn walk(dir: &std::path::Path, found: &mut Vec<std::path::PathBuf>) {
            for entry in std::fs::read_dir(dir).into_iter().flatten().flatten() {
                let path = entry.path();
                if path.is_dir() {
                    walk(&path, found);
                } else {
                    found.push(path);
                }
            }
        }
        let mut files = Vec::new();
        walk(dir, &mut files);
        for file in files {
            let relative = file.strip_prefix(dir).expect("inside the tree");
            let path = format!("{prefix}/{}", relative.to_string_lossy());
            self.serve(&path, std::fs::read(&file).expect("a readable file"));
        }
        self.url(prefix)
    }

    /// Requests for `path` (`POST`) whose body contains `sent` are answered `body`. The
    /// first that fits answers, then [`serve`](Self::serve).
    pub fn answer_to(&self, path: &str, sent: &str, body: impl Into<Vec<u8>>) -> String {
        let answer = (sent.to_owned(), body.into());
        self.route(path, |route| route.answers.push(answer));
        self.url(path)
    }

    /// What the requests for `path` sent.
    pub fn sent(&self, path: &str) -> Vec<String> {
        let state = self.state.lock().expect("state");
        let requests = state.requests.iter().filter(|r| r.path == path);
        requests
            .map(|r| String::from_utf8_lossy(&r.body).into_owned())
            .collect()
    }

    /// The first `count` requests for `path` get a `500`.
    pub fn fail_first(&self, path: &str, count: usize) {
        self.route(path, |route| route.failures = count);
    }

    /// The first answer for `path` stops after `bytes` bytes of the body.
    pub fn cut_once_after(&self, path: &str, bytes: usize) {
        self.route(path, |route| route.cut_after = Some(bytes));
    }

    /// The same for all its answers.
    pub fn cut_each_after(&self, path: &str, bytes: usize) {
        self.route(path, |route| route.cut_each = Some(bytes));
    }

    /// The answers for `path` stop after `bytes` bytes of the body, the connection left
    /// open, until [`release`](Self::release).
    pub fn hold_after(&self, path: &str, bytes: usize) {
        self.route(path, |route| route.hold = Some(Some(bytes)));
    }

    /// The requests for `path` get no answer at all until [`release`](Self::release).
    pub fn hold(&self, path: &str) {
        self.route(path, |route| route.hold = Some(None));
    }

    /// `path` answers again, what was held first.
    pub fn release(&self, path: &str) {
        self.route(path, |route| route.hold = None);
    }

    /// `path` redirects to `location`.
    pub fn redirect(&self, path: &str, location: &str) -> String {
        let location = location.to_owned();
        self.route(path, |route| route.redirect = Some(location));
        self.url(path)
    }

    /// `path` answers `status` and nothing else; `200`: what it serves again.
    pub fn refuse(&self, path: &str, status: u16) -> String {
        self.route(path, |route| {
            route.status = Some(status).filter(|s| *s != 200);
        });
        self.url(path)
    }

    /// Every answer for `path` also has the header `name`. With an `etag`, a request that
    /// has it already is answered `304`.
    pub fn answer_with(&self, path: &str, name: &str, value: &str) {
        let header = (name.to_owned(), value.to_owned());
        self.route(path, |route| {
            // A file has one form at a time.
            let form = |name: &str| name.eq_ignore_ascii_case("etag");
            route
                .headers
                .retain(|(other, _)| !form(other) || !form(name));
            route.headers.push(header);
        });
    }

    /// How many requests `path` received.
    pub fn hits(&self, path: &str) -> usize {
        let state = self.state.lock().expect("state");
        state.requests.iter().filter(|r| r.path == path).count()
    }

    /// The path of every request, in order.
    pub fn asked(&self) -> Vec<String> {
        let state = self.state.lock().expect("state");
        state.requests.iter().map(|r| r.path.clone()).collect()
    }

    /// The `Range` headers `path` was asked with.
    pub fn ranges(&self, path: &str) -> Vec<String> {
        self.asked_with(path, "range")
    }

    /// The values of the header `name` in the requests for `path`.
    pub fn asked_with(&self, path: &str, name: &str) -> Vec<String> {
        let state = self.state.lock().expect("state");
        state
            .requests
            .iter()
            .filter(|request| request.path == path)
            .flat_map(|request| &request.headers)
            .filter(|(header, _)| header.eq_ignore_ascii_case(name))
            .map(|(_, value)| value.clone())
            .collect()
    }
}

fn handle(stream: TcpStream, state: &Mutex<State>) {
    let mut reader = BufReader::new(match stream.try_clone() {
        Ok(stream) => stream,
        Err(_) => return,
    });
    let mut stream = stream;
    let mut line = String::new();
    if reader.read_line(&mut line).is_err() {
        return;
    }
    // Routed without the query string (`info/refs?service=…` is `info/refs`).
    let target = line.split_whitespace().nth(1).unwrap_or("/");
    let path = target.split('?').next().unwrap_or(target).to_owned();
    let mut headers = Vec::new();
    loop {
        let mut header = String::new();
        if reader.read_line(&mut header).is_err() || header.trim().is_empty() {
            break;
        }
        if let Some((name, value)) = header.split_once(':') {
            headers.push((name.trim().to_owned(), value.trim().to_owned()));
        }
    }
    let length = headers
        .iter()
        .find(|(name, _)| name.eq_ignore_ascii_case("content-length"))
        .and_then(|(_, value)| value.parse().ok())
        .unwrap_or(0);
    let mut sent = Vec::new();
    if reader.by_ref().take(length).read_to_end(&mut sent).is_err() {
        return;
    }
    let header = |wanted: &str| {
        let found = headers.iter();
        let mut found = found.filter(|(name, _)| name.eq_ignore_ascii_case(wanted));
        found.next().map(|(_, value)| value.clone())
    };
    let (range, known) = (header("range"), header("if-none-match"));
    let form = header("if-range");

    // Decide the answer while holding the state, send it afterwards.
    let (route, fail, cut) = {
        let mut state = state.lock().expect("state");
        state.requests.push(Request {
            path: path.clone(),
            headers,
            body: sent.clone(),
        });
        if state.gone {
            return;
        }
        match state.routes.get_mut(&path) {
            None => (None, false, None),
            Some(route) => {
                let fail = route.failures > 0;
                if fail {
                    route.failures -= 1;
                }
                let once = if fail { None } else { route.cut_after.take() };
                let cut = once.or(route.cut_each);
                (Some(route.clone()), fail, cut)
            }
        }
    };
    let held = || {
        let state = state.lock().expect("state");
        state.routes.get(&path).is_some_and(|r| r.hold.is_some())
    };
    let wait = || {
        while held() {
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
    };
    if route.as_ref().is_some_and(|r| r.hold == Some(None)) {
        wait();
    }
    let Some(mut route) = route else {
        let _ = stream
            .write_all(b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
        return;
    };
    if fail {
        let _ = stream.write_all(
            b"HTTP/1.1 500 Internal Server Error\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
        );
        return;
    }
    if let Some(status) = route.status {
        let _ = stream.write_all(
            format!("HTTP/1.1 {status} Refused\r\nContent-Length: 0\r\nConnection: close\r\n\r\n")
                .as_bytes(),
        );
        return;
    }
    if let Some(location) = route.redirect {
        let _ = stream.write_all(
            format!("HTTP/1.1 302 Found\r\nLocation: {location}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n")
                .as_bytes(),
        );
        return;
    }
    let etag = route.headers.iter();
    let mut etag = etag.filter(|(name, _)| name.eq_ignore_ascii_case("etag"));
    if known.is_some() && etag.next().map(|(_, value)| value) == known.as_ref() {
        let _ = stream.write_all(b"HTTP/1.1 304 Not Modified\r\nConnection: close\r\n\r\n");
        return;
    }
    let sent = String::from_utf8_lossy(&sent);
    if let Some(at) = route.answers.iter().position(|(t, _)| sent.contains(t)) {
        route.body = route.answers.swap_remove(at).1;
    }
    // `Range: bytes=N-` resumes a download, of the form that is still served.
    let own = route.headers.iter();
    let mut own = own.filter(|(name, _)| name.eq_ignore_ascii_case("etag"));
    let own = own.next().map(|(_, value)| value);
    let same = form.is_none() || form.as_ref() == own;
    let start = range
        .filter(|_| same)
        .as_deref()
        .and_then(|r| r.strip_prefix("bytes="))
        .and_then(|r| r.strip_suffix('-'))
        .and_then(|r| r.parse::<usize>().ok())
        .filter(|start| *start < route.body.len());
    let (status, body) = match start {
        Some(start) => (
            format!(
                "206 Partial Content\r\nContent-Range: bytes {start}-{}/{}",
                route.body.len() - 1,
                route.body.len()
            ),
            &route.body[start..],
        ),
        None => ("200 OK".to_owned(), &route.body[..]),
    };
    let more: String = route
        .headers
        .iter()
        .map(|(name, value)| format!("{name}: {value}\r\n"))
        .collect();
    let head = format!(
        "HTTP/1.1 {status}\r\nContent-Length: {}\r\nAccept-Ranges: bytes\r\n{more}Connection: close\r\n\r\n",
        body.len()
    );
    let _ = stream.write_all(head.as_bytes());
    let sent = cut.map_or(body.len(), |cut| cut.min(body.len()));
    let first = route.hold.flatten().map_or(sent, |bytes| bytes.min(sent));
    let _ = stream.write_all(&body[..first]);
    let _ = stream.flush();
    if first < sent {
        wait();
        let _ = stream.write_all(&body[first..sent]);
        let _ = stream.flush();
    }
}
