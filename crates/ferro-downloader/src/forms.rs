//! Two forms of a file are never mixed, and a part of a file is not the file.

use std::io::{BufRead, BufReader, Write};
use std::net::TcpListener;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use super::*;
use ferro_testkit::TempDir;

/// One connection, one answer, in this order. What was asked is kept.
fn server(answers: Vec<Vec<u8>>) -> (String, Arc<Mutex<Vec<String>>>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}/file", listener.local_addr().unwrap());
    let asked = Arc::new(Mutex::new(Vec::new()));
    let kept = Arc::clone(&asked);
    std::thread::spawn(move || {
        for answer in answers {
            let (mut stream, _) = listener.accept().unwrap();
            let mut text = String::new();
            let mut reader = BufReader::new(stream.try_clone().unwrap());
            while reader.read_line(&mut text).unwrap() > 2 {}
            kept.lock().unwrap().push(text.to_lowercase());
            let _ = stream.write_all(&answer);
        }
    });
    (url, asked)
}

fn downloader(retries: u32) -> Downloader {
    Downloader::new(Options {
        timeout: Duration::from_secs(5),
        retries,
    })
    .unwrap()
    .with_backoff(Duration::from_millis(5))
}

const OLD: &[u8] = b"AAAAAAAAAA";
const NEW: &[u8] = b"BBBBBBBBBB";

/// Cut in the middle.
fn old_cut() -> Vec<u8> {
    b"HTTP/1.1 200 OK\r\nETag: \"old\"\r\nContent-Length: 10\r\nConnection: close\r\n\r\nAAAAA"
        .to_vec()
}

fn busy() -> Vec<u8> {
    b"HTTP/1.1 503 Service Unavailable\r\nContent-Length: 0\r\nConnection: close\r\n\r\n".to_vec()
}

/// What a server that has the new form now answers to `Range: bytes=5-`.
fn new_tail() -> Vec<u8> {
    b"HTTP/1.1 206 Partial Content\r\nETag: \"new\"\r\nContent-Range: bytes 5-9/10\r\nContent-Length: 5\r\nConnection: close\r\n\r\nBBBBB".to_vec()
}

fn new_whole() -> Vec<u8> {
    [
        b"HTTP/1.1 200 OK\r\nETag: \"new\"\r\nContent-Length: 10\r\nConnection: close\r\n\r\n",
        NEW,
    ]
    .concat()
}

/// Cut, then a server in trouble for an instant, then the file changed.
#[test]
fn a_server_in_trouble_does_not_make_forget_which_form_is_received() {
    let dir = TempDir::new("forms");
    let (url, asked) = server(vec![old_cut(), busy(), new_tail(), new_whole()]);
    let file = dir.path().join("file");
    let result = downloader(3).download(&url, &file, &mut |_, _| {});
    let asked = asked.lock().unwrap();
    assert!(asked[1].contains("if-range: \"old\""), "{asked:?}");
    let got = std::fs::read(&file).unwrap_or_default();
    assert!(
        result.is_err() || got == OLD || got == NEW,
        "accepted a mix of two files: {}; third request: {}",
        String::from_utf8_lossy(&got),
        asked[2]
    );
    assert!(asked[2].contains("if-range: \"old\""), "{asked:?}");
}

/// A server (or a CDN) that does not know `If-Range` says itself that it is another form.
#[test]
fn a_part_of_another_form_is_not_appended() {
    let dir = TempDir::new("forms");
    let (url, _) = server(vec![old_cut(), new_tail(), new_whole()]);
    let file = dir.path().join("file");
    let result = downloader(3).download(&url, &file, &mut |_, _| {});
    let got = std::fs::read(&file).unwrap_or_default();
    assert!(
        result.is_err() || got == OLD || got == NEW,
        "accepted a mix of two files: {}",
        String::from_utf8_lossy(&got)
    );
}

/// The next run continues what an interrupted one left, of a file that changed since.
#[test]
fn the_next_run_does_not_mix_two_forms() {
    let dir = TempDir::new("forms");
    let file = dir.path().join("file");
    let (url, _) = server(vec![old_cut()]);
    downloader(0)
        .download(&url, &file, &mut |_, _| {})
        .unwrap_err();
    let (url, asked) = server(vec![new_tail(), new_whole()]);
    let result = downloader(3).download(&url, &file, &mut |_, _| {});
    let got = std::fs::read(&file).unwrap_or_default();
    assert!(
        result.is_err() || got == OLD || got == NEW,
        "accepted a mix of two files: {}; {:?}",
        String::from_utf8_lossy(&got),
        asked.lock().unwrap()
    );
}

/// The server says that the file has 20 bytes, and gives 10 of them.
#[test]
fn a_part_that_is_not_the_last_is_not_the_end_of_the_file() {
    let dir = TempDir::new("forms");
    let cut =
        b"HTTP/1.1 200 OK\r\nETag: \"old\"\r\nContent-Length: 20\r\nConnection: close\r\n\r\nAAAAA"
            .to_vec();
    let piece = b"HTTP/1.1 206 Partial Content\r\nETag: \"old\"\r\nContent-Range: bytes 5-9/20\r\nContent-Length: 5\r\nConnection: close\r\n\r\nAAAAA".to_vec();
    let last = b"HTTP/1.1 206 Partial Content\r\nETag: \"old\"\r\nContent-Range: bytes 10-19/20\r\nContent-Length: 10\r\nConnection: close\r\n\r\nAAAAAAAAAA".to_vec();
    let (url, _) = server(vec![cut, piece, last]);
    let file = dir.path().join("file");
    let result = downloader(3).download(&url, &file, &mut |_, _| {});
    let got = std::fs::read(&file).unwrap_or_default();
    assert!(
        result.is_err() || got.len() == 20,
        "accepted {} bytes of 20",
        got.len()
    );
}
