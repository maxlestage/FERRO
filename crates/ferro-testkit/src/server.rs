//! An HTTP server for tests: serves bytes from memory on `127.0.0.1`, with what makes
//! downloads hard (errors, redirections, connections cut in the middle, ranges).

use std::collections::HashMap;
use std::io::{BufRead, BufReader, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::{Arc, Mutex};

#[derive(Clone, Debug, Default)]
struct Route {
    body: Vec<u8>,
    /// Answer `500` to that many requests first.
    failures: usize,
    /// Cut the connection after that many bytes of the body, once.
    cut_after: Option<usize>,
    redirect: Option<String>,
}

#[derive(Debug, Default)]
struct State {
    routes: HashMap<String, Route>,
    /// The path and the `Range` header of every request, in order.
    requests: Vec<(String, Option<String>)>,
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

    /// Serves `body` at `path`; returns its address.
    pub fn serve(&self, path: &str, body: impl Into<Vec<u8>>) -> String {
        let body = body.into();
        self.route(path, |route| route.body = body);
        self.url(path)
    }

    /// The first `count` requests for `path` get a `500`.
    pub fn fail_first(&self, path: &str, count: usize) {
        self.route(path, |route| route.failures = count);
    }

    /// The first answer for `path` stops after `bytes` bytes of the body.
    pub fn cut_once_after(&self, path: &str, bytes: usize) {
        self.route(path, |route| route.cut_after = Some(bytes));
    }

    /// `path` redirects to `location`.
    pub fn redirect(&self, path: &str, location: &str) -> String {
        let location = location.to_owned();
        self.route(path, |route| route.redirect = Some(location));
        self.url(path)
    }

    /// How many requests `path` received.
    pub fn hits(&self, path: &str) -> usize {
        let state = self.state.lock().expect("state");
        state.requests.iter().filter(|(p, _)| p == path).count()
    }

    /// The `Range` headers `path` was asked with.
    pub fn ranges(&self, path: &str) -> Vec<String> {
        let state = self.state.lock().expect("state");
        state
            .requests
            .iter()
            .filter(|(p, _)| p == path)
            .filter_map(|(_, range)| range.clone())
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
    let path = line.split_whitespace().nth(1).unwrap_or("/").to_owned();
    let mut range = None;
    loop {
        let mut header = String::new();
        if reader.read_line(&mut header).is_err() || header.trim().is_empty() {
            break;
        }
        if let Some((name, value)) = header.split_once(':')
            && name.eq_ignore_ascii_case("range")
        {
            range = Some(value.trim().to_owned());
        }
    }

    // Decide the answer while holding the state, send it afterwards.
    let (route, fail, cut) = {
        let mut state = state.lock().expect("state");
        state.requests.push((path.clone(), range.clone()));
        match state.routes.get_mut(&path) {
            None => (None, false, None),
            Some(route) => {
                let fail = route.failures > 0;
                if fail {
                    route.failures -= 1;
                }
                let cut = if fail { None } else { route.cut_after.take() };
                (Some(route.clone()), fail, cut)
            }
        }
    };
    let Some(route) = route else {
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
    if let Some(location) = route.redirect {
        let _ = stream.write_all(
            format!("HTTP/1.1 302 Found\r\nLocation: {location}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n")
                .as_bytes(),
        );
        return;
    }
    // `Range: bytes=N-` resumes a download.
    let start = range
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
    let head = format!(
        "HTTP/1.1 {status}\r\nContent-Length: {}\r\nAccept-Ranges: bytes\r\nConnection: close\r\n\r\n",
        body.len()
    );
    let _ = stream.write_all(head.as_bytes());
    let sent = cut.map_or(body.len(), |cut| cut.min(body.len()));
    let _ = stream.write_all(&body[..sent]);
    let _ = stream.flush();
}
