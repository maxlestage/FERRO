//! Downloads: HTTPS only, with a time limit while waiting for data, several attempts,
//! and resuming where an interrupted download stopped.
//!
//! A file is first written next to its destination as `<name>.part`, and takes its
//! name only once complete: a file with the final name is always a whole file. Its
//! SHA-256 digest is returned; comparing it with the expected one is the caller's job.

use std::cell::Cell;
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use ferro_security::{Sha256Hex, UrlError, check_url, hash_file};
use reqwest::StatusCode;
use reqwest::header::{
    ACCEPT, ACCEPT_ENCODING, AUTHORIZATION, CONTENT_DISPOSITION, CONTENT_ENCODING, CONTENT_RANGE,
    CONTENT_TYPE, ETAG, IF_NONE_MATCH, IF_RANGE, LAST_MODIFIED, RANGE,
};

#[cfg(test)]
mod forms;
mod mirror;
mod reason;
mod small;

pub use mirror::{Mirror, MirrorState};
pub use small::Small;

use reason::{describe, failure};

/// The target of what is logged when a download failed and is tried again: true for now only.
pub const AGAIN: &str = "ferro_downloader::again";

#[derive(Debug, thiserror::Error)]
pub enum DownloadError {
    #[error(transparent)]
    Url(#[from] UrlError),
    #[error("{url} answered {status}")]
    Status { url: String, status: u16 },
    #[error("cannot download {url}: {message}")]
    Network { url: String, message: String },
    #[error("cannot download {url}: it redirects to {target}, which is not secure")]
    InsecureRedirect { url: String, target: String },
    #[error("cannot write {path}: {source}")]
    Io {
        path: String,
        #[source]
        source: std::io::Error,
    },
    #[error("{url} answered more than {limit} bytes: refused")]
    TooLarge { url: String, limit: usize },
    #[error("cannot start the downloader: {0}")]
    Setup(String),
    /// As asked by its [`Stop`]. What was received stays, for the next time.
    #[error("the download was stopped")]
    Stopped,
    /// Neither the mirror nor, if it could be asked, its own address has it.
    #[error(transparent)]
    NotMirrored(Box<NotMirrored>),
    /// Not something a mirror has.
    #[error(
        "{url} is not asked: only the mirror {mirror} is (`ferro config set download.mirror_only false` lets the network be used)"
    )]
    MirrorOnly { url: String, mirror: String },
}

/// What a mirror does not have.
#[derive(Debug, thiserror::Error)]
#[error("{url} cannot be had: the mirror {mirror} {has}, {instead}{adding}")]
pub struct NotMirrored {
    /// How to add it (see [`DownloadError::of`]).
    adding: String,
    url: String,
    mirror: String,
    has: &'static str,
    /// It can be put there.
    reached: bool,
    /// What came of the other places.
    instead: String,
    /// Its own address says that there is nothing there.
    gone: bool,
}

impl DownloadError {
    /// Whether the server says that what was asked for is not there, or no longer: to ask
    /// again, or later, would not help. A network that is down says nothing of it.
    pub fn is_gone(&self) -> bool {
        match self {
            DownloadError::Status { status, .. } => matches!(status, 404 | 410),
            DownloadError::NotMirrored(missing) => missing.gone,
            _ => false,
        }
    }

    /// The same for an application that is published by language: the command that adds it may
    /// add another one.
    #[must_use]
    pub fn of_languages(mut self) -> DownloadError {
        if let DownloadError::NotMirrored(missing) = &mut self
            && missing.reached
        {
            missing.adding = ". It is published by language: a mirror has it in that of the \
                              user who makes it, which may not be yours"
                .to_owned();
        }
        self
    }

    /// The same, when the address itself of what a mirror does not have was asked.
    fn gone(mut self, gone: bool) -> DownloadError {
        if let DownloadError::NotMirrored(missing) = &mut self {
            missing.gone = gone;
        }
        self
    }

    /// Says how a mirror gets the package this was about, or the system (`--system <tag>`).
    #[must_use]
    pub fn of(mut self, package: &str) -> DownloadError {
        if let DownloadError::NotMirrored(missing) = &mut self
            && missing.reached
        {
            let mirror = &missing.mirror;
            // The directory behind an address is not known here.
            let plain = |c: char| c.is_alphanumeric() || "/._-+".contains(c);
            let directory = if !mirror.starts_with('/') {
                "<directory>".to_owned()
            } else if mirror.chars().all(plain) {
                mirror.clone()
            } else {
                format!("'{}'", mirror.replace('\'', "'\\''"))
            };
            missing.adding = format!(
                ". With a network, `ferro mirror update {directory} {package}` puts it there"
            );
        }
        self
    }
}

/// Asks for what is going on to stop at the next moment where nothing is left half done:
/// between two packages, or in the middle of a download. All its clones are the same
/// request, which is never taken back.
#[derive(Clone, Debug, Default)]
pub struct Stop(Arc<AtomicBool>);

impl Stop {
    pub fn ask(&self) {
        self.0.store(true, Ordering::SeqCst);
    }

    pub fn asked(&self) -> bool {
        self.0.load(Ordering::SeqCst)
    }
}

/// A flag that something else raises, a signal for instance.
impl From<Arc<AtomicBool>> for Stop {
    fn from(flag: Arc<AtomicBool>) -> Stop {
        Stop(flag)
    }
}

/// How many times an address where nobody was reached is tried again.
const MUTE: u32 = 1;

/// What an attempt brings, at least, when it was not in vain although it was cut.
const FURTHER: u64 = 64 * 1024;

/// How long to wait for a connection, for who waits `timeout` for more data: a server that is
/// there accepts one within a second or two, however long what it sends then takes.
fn connection(timeout: Duration) -> Duration {
    timeout.min((timeout / 4).max(Duration::from_secs(5)))
}

/// How long a download may take to see that it is to stop, when nothing comes.
const LOOK: Duration = Duration::from_millis(50);

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Options {
    /// How long to wait for more data once connected; for a connection, a quarter of it, but
    /// not less than 5 seconds unless it is less itself.
    pub timeout: Duration,
    /// How many times a failed download is tried again.
    pub retries: u32,
}

impl Default for Options {
    fn default() -> Self {
        Options {
            timeout: Duration::from_secs(60),
            retries: 3,
        }
    }
}

/// A downloaded file.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Downloaded {
    pub path: PathBuf,
    pub bytes: u64,
    pub sha256: Sha256Hex,
}

/// What to ask for, and how, when an address alone is not enough.
#[derive(Clone, Copy, PartialEq, Eq, Default)]
pub struct Ask<'a> {
    /// The kind of document wanted (`Accept`).
    pub accept: Option<&'a str>,
    /// The `ETag` of the copy there is already: nothing is downloaded if it is still
    /// the current one.
    pub etag: Option<&'a str>,
    /// Accept a file compressed for the way: `compressed` says if it was.
    pub gzip: bool,
    /// The destination is named after what the file holds: what was received of it is
    /// continued.
    pub resume: bool,
    /// What else to say (`User-Agent`, `Referer`), by name.
    pub headers: &'a [(&'a str, String)],
    /// The most bytes the file may have: no more is written, and it is refused.
    pub limit: Option<usize>,
    /// Who asks (`Authorization: Bearer`). It is for the host of this address: it does not
    /// follow a redirection to another one, and is never logged.
    pub token: Option<&'a str>,
}

impl std::fmt::Debug for Ask<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        // Without what is in the token: that there is one is enough.
        f.debug_struct("Ask")
            .field("accept", &self.accept)
            .field("etag", &self.etag)
            .field("gzip", &self.gzip)
            .field("resume", &self.resume)
            .field("headers", &self.headers)
            .field("limit", &self.limit)
            .field("token", &self.token.map(|_| "…"))
            .finish()
    }
}

/// The answer to an [`Ask`].
#[derive(Clone, PartialEq, Eq, Debug)]
pub enum Answer {
    /// The copy there is already is the current one.
    Unchanged,
    File {
        file: Downloaded,
        etag: Option<String>,
        compressed: bool,
        /// Where it came from in the end, its redirections followed.
        from: String,
        /// How the server presents it (`Content-Disposition`), which can name the file.
        disposition: Option<String>,
        /// It is the copy of the mirror (see [`Mirror`]).
        mirrored: bool,
    },
}

impl Answer {
    /// The file, when nothing was said that could be answered by another thing.
    fn file(self, url: &str) -> Result<Downloaded, DownloadError> {
        match self {
            Answer::File { file, .. } => Ok(file),
            Answer::Unchanged => Err(DownloadError::Status {
                url: url.to_owned(),
                status: StatusCode::NOT_MODIFIED.as_u16(),
            }),
        }
    }
}

/// What the headers of an answer say.
#[derive(Debug)]
struct Said {
    etag: Option<String>,
    compressed: bool,
    from: String,
    disposition: Option<String>,
}

/// The packages of Homebrew, and those of other taps, are public, but their server wants a
/// token; this is the one it gives to everybody. Sent to that server alone: not to where it
/// redirects.
fn public_token(url: &str) -> Option<&'static str> {
    url.starts_with("https://ghcr.io/v2/")
        .then_some("Bearer QQ==")
}

/// Why an attempt failed, and whether another one may succeed.
enum Failure {
    Retry(DownloadError),
    /// Nobody was reached at this address in the time there was: that the server is slow, or in
    /// trouble, would have been said sooner.
    Mute(DownloadError),
    /// Another attempt now comes to the same, but not one day: what was received stays.
    Useless(DownloadError),
    Fatal(DownloadError),
    /// Not a failure of the file: what was received of it stays.
    Stopped,
}

impl Failure {
    /// What to say of it, whatever comes next.
    fn told(self) -> DownloadError {
        match self {
            Failure::Retry(error)
            | Failure::Mute(error)
            | Failure::Useless(error)
            | Failure::Fatal(error) => error,
            Failure::Stopped => DownloadError::Stopped,
        }
    }

    /// The same, as an error when there is no attempt left after so many.
    fn again(self, attempt: u32, retries: u32) -> Result<DownloadError, DownloadError> {
        match self {
            Failure::Retry(error) if attempt < retries => Ok(error),
            Failure::Mute(error) if attempt < retries.min(MUTE) => Ok(error),
            last => Err(last.told()),
        }
    }
}

/// Runs the requests. A name that is looked up is awaited by a thread of the system, which
/// nothing interrupts: it is left there, instead of being waited for at the end.
#[derive(Debug)]
struct Runtime(Option<tokio::runtime::Runtime>);

impl Drop for Runtime {
    fn drop(&mut self) {
        if let Some(runtime) = self.0.take() {
            runtime.shutdown_background();
        }
    }
}

impl std::ops::Deref for Runtime {
    type Target = tokio::runtime::Runtime;

    fn deref(&self) -> &Self::Target {
        self.0.as_ref().expect("it goes when this is dropped")
    }
}

/// Follows the redirections that are as secure as the address.
fn secure() -> reqwest::redirect::Policy {
    reqwest::redirect::Policy::custom(|attempt| {
        if attempt.previous().len() >= 10 {
            attempt.error("too many redirections")
        } else if check_url(attempt.url().as_str()).is_err() {
            // An HTTPS address must not lead to a plain HTTP one.
            let target = attempt.url().to_string();
            attempt.error(InsecureTarget(target))
        } else {
            attempt.follow()
        }
    })
}

/// By whom to go through, when it is not what the environment says (`https_proxy`).
#[derive(Clone, PartialEq, Eq, Default)]
pub struct Proxies {
    pub http: Option<String>,
    pub https: Option<String>,
    /// For those that say none.
    pub all: Option<String>,
    /// The hosts to reach without any.
    pub none: Option<String>,
}

impl std::fmt::Debug for Proxies {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        // An address can hold a password.
        f.write_str("Proxies")
    }
}

impl Proxies {
    fn on(
        &self,
        mut builder: reqwest::ClientBuilder,
    ) -> Result<reqwest::ClientBuilder, DownloadError> {
        let wrong = |name: &str| {
            DownloadError::Setup(format!("the address of the proxy `{name}` cannot be used"))
        };
        let none = self.none.as_deref().and_then(reqwest::NoProxy::from_string);
        // The first one that suits an address is the one.
        for (name, said) in [
            ("http_proxy", &self.http),
            ("https_proxy", &self.https),
            ("all_proxy", &self.all),
        ] {
            let Some(said) = said.as_deref().filter(|said| !said.is_empty()) else {
                continue;
            };
            let address = match said.contains("://") {
                true => said.to_owned(),
                false => format!("http://{said}"),
            };
            let proxy = match name {
                "http_proxy" => reqwest::Proxy::http(address),
                "https_proxy" => reqwest::Proxy::https(address),
                _ => reqwest::Proxy::all(address),
            };
            builder = builder.proxy(proxy.map_err(|_| wrong(name))?.no_proxy(none.clone()));
        }
        Ok(builder)
    }
}

fn client(
    timeout: Duration,
    redirects: reqwest::redirect::Policy,
    proxies: &Proxies,
) -> Result<reqwest::Client, DownloadError> {
    proxies
        .on(reqwest::Client::builder())?
        .user_agent(concat!("ferro/", env!("CARGO_PKG_VERSION")))
        .connect_timeout(connection(timeout))
        .read_timeout(timeout)
        // Where a file came from is nobody's business, and a `Referer` that is
        // asked for must stay the same through the redirections.
        .referer(false)
        .redirect(redirects)
        .build()
        .map_err(|e| DownloadError::Setup(describe(&e)))
}

#[derive(Debug)]
pub struct Downloader {
    client: reqwest::Client,
    /// Follows no redirection: for what is sent, not only asked for.
    direct: reqwest::Client,
    runtime: Runtime,
    retries: u32,
    /// The pause before the second attempt; doubled before each of the next ones.
    backoff: Duration,
    stop: Stop,
    timeout: Duration,
    mirror: Option<Mirror>,
    proxies: Proxies,
    /// What says who asks (`Authorization`), by the start of the addresses it is for.
    known: Vec<(String, String)>,
    /// Asks the mirror, when what it has can be had elsewhere.
    hurried: Option<reqwest::Client>,
    /// That a copy of the mirror serves instead of what is published was said.
    told: AtomicBool,
}

impl Downloader {
    pub fn new(options: Options) -> Result<Self, DownloadError> {
        Downloader::through(options, Proxies::default())
    }

    /// Through these proxies; without any, through those of the environment.
    pub fn through(options: Options, proxies: Proxies) -> Result<Self, DownloadError> {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .map_err(|e| DownloadError::Setup(describe(&e)))?;
        Ok(Downloader {
            client: client(options.timeout, secure(), &proxies)?,
            direct: client(options.timeout, reqwest::redirect::Policy::none(), &proxies)?,
            runtime: Runtime(Some(runtime)),
            retries: options.retries,
            backoff: Duration::from_millis(500),
            stop: Stop::default(),
            timeout: options.timeout,
            mirror: None,
            proxies,
            known: Vec::new(),
            hurried: None,
            told: AtomicBool::new(false),
        })
    }

    /// Shortens the pauses between attempts (tests).
    pub fn with_backoff(mut self, backoff: Duration) -> Self {
        self.backoff = backoff;
        self
    }

    /// Says who asks (the header `Authorization`) at the addresses that start so, and not where
    /// they redirect.
    pub fn with_authorization(mut self, start: String, says: String) -> Self {
        self.known.push((start, says));
        self
    }

    /// Stops its downloads when `stop` asks for it.
    pub fn with_stop(mut self, stop: Stop) -> Self {
        self.stop = stop;
        self
    }

    /// Whether it was asked to stop.
    pub fn is_stopped(&self) -> bool {
        self.stop.asked()
    }

    /// The address `url` leads to once its redirections are followed (a GitHub
    /// `releases/latest` leads to the page of the latest release). Nothing is
    /// downloaded: only the headers of the answer are read.
    pub fn resolve(&self, url: &str) -> Result<String, DownloadError> {
        Ok(self.head(url)?.url().to_string())
    }

    /// When the file at `url` was changed last, as its server says it (`Last-Modified`).
    /// Nothing is downloaded.
    pub fn modified(&self, url: &str) -> Result<Option<String>, DownloadError> {
        let answer = self.head(url)?;
        let date = answer.headers().get(LAST_MODIFIED);
        Ok(date.and_then(|date| Some(date.to_str().ok()?.to_owned())))
    }

    /// The headers of what `url` leads to.
    fn head(&self, url: &str) -> Result<reqwest::Response, DownloadError> {
        check_url(url)?;
        self.allowed(url)?;
        self.runtime.block_on(async {
            let response = self.client.head(url).send().await;
            let response = response.map_err(|e| failure(url, &e).told())?;
            if !response.status().is_success() {
                return Err(DownloadError::Status {
                    url: url.to_owned(),
                    status: response.status().as_u16(),
                });
            }
            Ok(response)
        })
    }

    /// Asks a service questions, each a JSON document sent to an address (`POST`), at
    /// most `parallel` at a time. `answered` takes each answer, of at most `limit`
    /// bytes, as it comes, with the place of its question: no more than `parallel` are
    /// in memory. One that cannot be had, or that `answered` refuses, ends it all.
    ///
    /// No redirection is followed: the questions are for that service alone, and must
    /// not be sent again to a service of this machine.
    pub fn post<E: From<DownloadError>>(
        &self,
        questions: Vec<(String, String)>,
        parallel: usize,
        limit: usize,
        mut answered: impl FnMut(usize, Vec<u8>) -> Result<(), E>,
    ) -> Result<(), E> {
        for (url, _) in &questions {
            check_url(url).map_err(DownloadError::from)?;
            self.allowed(url)?;
        }
        let mut waiting = questions.into_iter().enumerate();
        self.runtime.block_on(async {
            // What is still running is stopped when this is dropped, at the first error.
            let mut running = tokio::task::JoinSet::new();
            loop {
                while running.len() < parallel.max(1)
                    && let Some((place, (url, body))) = waiting.next()
                {
                    let client = self.direct.clone();
                    let (retries, backoff) = (self.retries, self.backoff);
                    running.spawn(async move {
                        let answer = post(&client, &url, &body, limit, retries, backoff).await;
                        (place, answer)
                    });
                }
                match running.join_next().await {
                    None => return Ok(()),
                    Some(Ok((place, answer))) => answered(place, answer?)?,
                    Some(Err(error)) => return Err(DownloadError::Setup(error.to_string()).into()),
                }
            }
        })
    }

    /// Downloads `url` to `destination`. `progress` is called with the bytes received
    /// so far and the total size when the server tells it. It continues what it receives when it
    /// is cut, and not what another run left: see [`known`](Self::known).
    pub fn download(
        &self,
        url: &str,
        destination: &Path,
        progress: &mut dyn FnMut(u64, Option<u64>),
    ) -> Result<Downloaded, DownloadError> {
        self.ask(url, &Ask::default(), destination, progress)?
            .file(url)
    }

    /// Like [`download`](Self::download), with the conditions of `ask`.
    pub fn ask(
        &self,
        url: &str,
        ask: &Ask<'_>,
        destination: &Path,
        progress: &mut dyn FnMut(u64, Option<u64>),
    ) -> Result<Answer, DownloadError> {
        check_url(url)?;
        self.published(url, ask, destination, progress)
    }

    /// The same, from this very address.
    fn fetch(
        &self,
        url: &str,
        ask: &Ask<'_>,
        destination: &Path,
        progress: &mut dyn FnMut(u64, Option<u64>),
    ) -> Result<Answer, DownloadError> {
        self.fetch_by(
            (&self.client, self.retries),
            url,
            ask,
            destination,
            progress,
        )
    }

    /// The same, by this client, tried again so many times.
    fn fetch_by(
        &self,
        (client, retries): (&reqwest::Client, u32),
        url: &str,
        ask: &Ask<'_>,
        destination: &Path,
        progress: &mut dyn FnMut(u64, Option<u64>),
    ) -> Result<Answer, DownloadError> {
        check_url(url)?;
        let part = part_path(destination);
        if !ask.resume {
            // What was received of another document, or of another form of this one,
            // cannot be continued: nothing would tell.
            let _ = fs::remove_file(&part);
        }
        if let Some(parent) = destination.parent() {
            fs::create_dir_all(parent).map_err(|e| io_error(parent, e))?;
        }
        let size = || fs::metadata(&part).map_or(0, |part| part.len());
        let (mut attempt, mut most) = (0, size());
        // Which form of the file is being received: it can change between two attempts.
        let form = Cell::new(None);
        let said = loop {
            match self
                .runtime
                .block_on(self.attempt(client, url, ask, (&part, &form), progress))
            {
                Ok(Some(received)) => break received,
                Ok(None) => return Ok(Answer::Unchanged),
                Err(Failure::Fatal(error)) => {
                    let _ = fs::remove_file(&part);
                    return Err(error);
                }
                Err(failure) => {
                    // What was received stays in the `.part` file: the next run
                    // resumes from it.
                    let now = size();
                    if retries > 0 && now >= most + FURTHER {
                        // It gets further each time: it ends, whatever cuts it.
                        (attempt, most) = (0, now);
                    }
                    let error = failure.again(attempt, retries)?;
                    attempt += 1;
                    tracing::warn!(target: AGAIN, "download failed, trying again: {error}");
                    let pause = self.backoff * 2u32.pow(attempt - 1);
                    let waited = async { self.unless_stopped(tokio::time::sleep(pause)).await };
                    if self.runtime.block_on(waited).is_err() {
                        return Err(DownloadError::Stopped);
                    }
                }
            }
        };
        fs::rename(&part, destination).map_err(|e| io_error(destination, e))?;
        let sha256 = hash_file(destination).map_err(|e| DownloadError::Io {
            path: destination.display().to_string(),
            source: std::io::Error::other(e.to_string()),
        })?;
        let bytes = fs::metadata(destination)
            .map_err(|e| io_error(destination, e))?
            .len();
        tracing::debug!(%url, bytes, %sha256, "downloaded");
        Ok(Answer::File {
            file: Downloaded {
                path: destination.to_path_buf(),
                bytes,
                sha256,
            },
            etag: said.etag,
            compressed: said.compressed,
            from: said.from,
            disposition: said.disposition,
            mirrored: false,
        })
    }

    /// What `work` gives, unless this is to stop before: also while a server says nothing.
    async fn unless_stopped<T>(&self, work: impl Future<Output = T>) -> Result<T, Failure> {
        let mut work = std::pin::pin!(work);
        loop {
            if self.stop.asked() {
                return Err(Failure::Stopped);
            }
            if let Ok(done) = tokio::time::timeout(LOOK, work.as_mut()).await {
                return Ok(done);
            }
        }
    }

    /// One request: continues the `.part` file when there is one. Returns what its
    /// answer says; `None` when the file did not change.
    async fn attempt(
        &self,
        client: &reqwest::Client,
        url: &str,
        ask: &Ask<'_>,
        (part, form): (&Path, &Cell<Option<String>>),
        progress: &mut dyn FnMut(u64, Option<u64>),
    ) -> Result<Option<Said>, Failure> {
        let network = |e| failure(url, &e);
        let write = |e| Failure::Fatal(io_error(part, e));

        let have = fs::metadata(part).map(|m| m.len()).unwrap_or(0);
        let mut request = client.get(url);
        if have > 0 {
            request = request.header(RANGE, format!("bytes={have}-"));
            // All of it again, when it is not the same any more.
            if let Some(known) = form.take() {
                request = request.header(IF_RANGE, &known);
                form.set(Some(known));
            }
        }
        let known = |(start, _): &&(String, String)| url.starts_with(start.as_str());
        if let Some((_, says)) = self.known.iter().find(known) {
            let says = reqwest::header::HeaderValue::from_str(says);
            let mut says = says.map_err(|_| {
                let why = "what says who asks cannot be sent: it has other characters";
                Failure::Fatal(DownloadError::Setup(why.to_owned()))
            })?;
            says.set_sensitive(true);
            request = request.header(AUTHORIZATION, says);
        } else if let Some(token) = public_token(url) {
            request = request.header(AUTHORIZATION, token);
        }
        if let Some(accept) = ask.accept {
            request = request.header(ACCEPT, accept);
        }
        if let Some(etag) = ask.etag {
            request = request.header(IF_NONE_MATCH, etag);
        }
        if ask.gzip {
            request = request.header(ACCEPT_ENCODING, "gzip");
        }
        for (name, value) in ask.headers {
            request = request.header(*name, value);
        }
        if let Some(token) = ask.token {
            request = request.bearer_auth(token);
        }
        let answer = self.unless_stopped(request.send()).await?;
        let mut response = answer.map_err(network)?;
        let status = response.status();
        let header = |name| {
            let value = response.headers().get(name)?;
            value.to_str().ok().map(str::to_owned)
        };
        let said = Said {
            etag: header(ETAG),
            compressed: header(CONTENT_ENCODING).is_some_and(|e| e.eq_ignore_ascii_case("gzip")),
            from: response.url().to_string(),
            disposition: header(CONTENT_DISPOSITION),
        };
        // A weak one says that two forms are alike, not that they are the same bytes. What a
        // server in trouble answers is not the file.
        let here = said.etag.clone().filter(|etag| !etag.starts_with("W/"));
        let known = form.take();
        let other = status == StatusCode::PARTIAL_CONTENT
            && known.is_some()
            && here.is_some()
            && known != here;
        form.set(match status {
            _ if other => None,
            StatusCode::OK => here,
            StatusCode::PARTIAL_CONTENT => here.or(known),
            _ => known,
        });
        // `bytes 5-9/20`.
        let range = header(CONTENT_RANGE);
        let range = range
            .as_deref()
            .and_then(|range| range.strip_prefix("bytes "));
        let starts = range.and_then(|range| range.split('-').next()?.trim().parse::<u64>().ok());
        let whole = range.and_then(|range| range.split('/').nth(1)?.trim().parse::<u64>().ok());
        let (mut received, mut file) = match status {
            // Another part than the one that is missing, or that of another form of the file.
            StatusCode::PARTIAL_CONTENT if other || starts.is_some_and(|start| start != have) => {
                let _ = fs::remove_file(part);
                return Err(Failure::Retry(DownloadError::Status {
                    url: url.to_owned(),
                    status: status.as_u16(),
                }));
            }
            StatusCode::NOT_MODIFIED if ask.etag.is_some() => return Ok(None),
            // The server continues where the file stops.
            StatusCode::PARTIAL_CONTENT if have > 0 => (
                have,
                OpenOptions::new().append(true).open(part).map_err(write)?,
            ),
            // The whole file (the server ignored the range, or there was none).
            StatusCode::OK => (
                0,
                OpenOptions::new()
                    .write(true)
                    .create(true)
                    .truncate(true)
                    .open(part)
                    .map_err(write)?,
            ),
            // The `.part` file does not match what the server has: start again.
            StatusCode::RANGE_NOT_SATISFIABLE => {
                let _ = fs::remove_file(part);
                return Err(Failure::Retry(DownloadError::Status {
                    url: url.to_owned(),
                    status: status.as_u16(),
                }));
            }
            _ => return Err(refused(url, status)),
        };
        let total = response.content_length().map(|length| received + length);
        // It can be one part of what is missing.
        let total = match status {
            StatusCode::PARTIAL_CONTENT => whole.or(total),
            _ => total,
        };
        let within = |bytes: u64| match ask.limit {
            Some(limit) if bytes > limit as u64 => Err(Failure::Fatal(DownloadError::TooLarge {
                url: url.to_owned(),
                limit,
            })),
            _ => Ok(()),
        };
        within(total.unwrap_or(0))?;
        progress(received, total);
        while let Some(chunk) = self
            .unless_stopped(response.chunk())
            .await?
            .map_err(network)?
        {
            within(received + chunk.len() as u64)?;
            file.write_all(&chunk).map_err(write)?;
            received += chunk.len() as u64;
            progress(received, total);
        }
        file.flush().map_err(write)?;
        if total.is_some_and(|total| received < total) {
            return Err(Failure::Retry(DownloadError::Network {
                url: url.to_owned(),
                message: "the connection closed before the end of the file".to_owned(),
            }));
        }
        Ok(Some(said))
    }
}

/// Another try may help when the server is in trouble, not when it says no.
fn refused(url: &str, status: StatusCode) -> Failure {
    let error = DownloadError::Status {
        url: url.to_owned(),
        status: status.as_u16(),
    };
    if status.is_server_error() || status == StatusCode::TOO_MANY_REQUESTS {
        Failure::Retry(error)
    } else {
        Failure::Fatal(error)
    }
}

/// One question and its answer, asked again when it fails.
async fn post(
    client: &reqwest::Client,
    url: &str,
    body: &str,
    limit: usize,
    retries: u32,
    backoff: Duration,
) -> Result<Vec<u8>, DownloadError> {
    let once = async || {
        let network = |e| failure(url, &e);
        let request = client.post(url).header(CONTENT_TYPE, "application/json");
        let mut response = request
            .body(body.to_owned())
            .send()
            .await
            .map_err(network)?;
        if response.status() != StatusCode::OK {
            return Err(refused(url, response.status()));
        }
        let mut answer = Vec::new();
        while let Some(chunk) = response.chunk().await.map_err(network)? {
            if answer.len() + chunk.len() > limit {
                let url = url.to_owned();
                return Err(Failure::Fatal(DownloadError::TooLarge { url, limit }));
            }
            answer.extend_from_slice(&chunk);
        }
        Ok(answer)
    };
    let mut attempt = 0;
    loop {
        match once().await {
            Ok(answer) => return Ok(answer),
            Err(failure) => {
                let error = failure.again(attempt, retries)?;
                attempt += 1;
                tracing::warn!("no answer, asking again: {error}");
                tokio::time::sleep(backoff * 2u32.pow(attempt - 1)).await;
            }
        }
    }
}

/// The address a redirection was refused for.
#[derive(Debug)]
struct InsecureTarget(String);

impl std::fmt::Display for InsecureTarget {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "insecure redirection to {}", self.0)
    }
}

impl std::error::Error for InsecureTarget {}

fn io_error(path: &Path, source: std::io::Error) -> DownloadError {
    DownloadError::Io {
        path: path.display().to_string(),
        source,
    }
}

/// `<destination>.part`.
fn part_path(destination: &Path) -> PathBuf {
    let mut name = destination.as_os_str().to_owned();
    name.push(".part");
    PathBuf::from(name)
}

#[cfg(test)]
mod tests {
    use ferro_testkit::{TempDir, TestServer, sha256};

    use super::*;

    fn downloader(retries: u32) -> Downloader {
        Downloader::new(Options {
            timeout: Duration::from_secs(5),
            retries,
        })
        .unwrap()
        .with_backoff(Duration::from_millis(5))
    }

    fn body() -> Vec<u8> {
        (0..200_000u32).flat_map(|n| n.to_le_bytes()).collect()
    }

    #[test]
    fn the_public_token_is_for_its_server_alone() {
        for of in ["homebrew/core/jq", "acme/tools/tool"] {
            let url = format!("https://ghcr.io/v2/{of}/blobs/sha256:0");
            assert!(public_token(&url).is_some(), "{url}");
        }
        for url in [
            "http://ghcr.io/v2/acme/tool",
            "https://ghcr.io.example.org/v2/acme/tool",
            "https://example.org/https://ghcr.io/v2/acme",
        ] {
            assert!(public_token(url).is_none(), "{url}");
        }
    }

    #[test]
    fn what_is_gone_is_not_what_could_not_be_had() {
        let (server, dir) = (TestServer::start(), TempDir::new("download"));
        let digest = Sha256Hex::parse(&sha256(b"it")).unwrap();
        let destination = dir.path().join("it");
        let empty = dir.path().join("mirror").display().to_string();
        let error = |mirror: Option<Mirror>, url: &str| {
            let downloader = downloader(0).with_mirror(mirror);
            let answer = downloader.known(url, &digest, &destination, &mut |_, _| {});
            answer.unwrap_err()
        };
        for (status, gone) in [(404, true), (410, true), (403, false), (503, false)] {
            let url = server.refuse("/it", status);
            for mirror in [None, Mirror::new(&empty, false)] {
                assert_eq!(error(mirror, &url).is_gone(), gone, "{status}");
            }
            // Its own address was not asked: nobody knows.
            assert!(!error(Mirror::new(&empty, true), &url).is_gone());
        }
        assert!(!error(None, "http://127.0.0.1:9/it").is_gone());
    }

    #[test]
    fn downloads_a_file_and_returns_its_digest() {
        let (server, dir) = (TestServer::start(), TempDir::new("download"));
        let url = server.serve("/tool.tar.gz", body());
        let destination = dir.path().join("sub/tool.tar.gz");
        let mut seen = Vec::new();
        let done = downloader(0)
            .download(&url, &destination, &mut |received, total| {
                seen.push((received, total))
            })
            .unwrap();
        assert_eq!(done.bytes, body().len() as u64);
        assert_eq!(done.sha256.as_str(), sha256(&body()));
        assert_eq!(fs::read(&destination).unwrap(), body());
        assert!(!part_path(&destination).exists());
        assert_eq!(seen.last(), Some(&(done.bytes, Some(done.bytes))));
        assert!(seen.windows(2).all(|pair| pair[0].0 <= pair[1].0));
    }

    #[test]
    fn says_what_is_asked_and_reads_how_the_file_is_presented() {
        let (server, dir) = (TestServer::start(), TempDir::new("ask"));
        server.serve("/files/42", "content");
        server.answer_with(
            "/files/42",
            "Content-Disposition",
            "attachment; filename=\"Tool 1.2.zip\"",
        );
        server.answer_with("/files/42", "ETag", "\"one\"");
        let url = server.redirect("/latest", "/files/42");
        // The first answer is cut: what is asked must be the same when it goes on.
        server.cut_once_after("/files/42", 3);
        let ask = Ask {
            accept: Some("application/zip"),
            headers: &[
                ("User-Agent", "Mozilla/5.0".to_owned()),
                ("Referer", "https://example.com/download".to_owned()),
            ],
            ..Ask::default()
        };
        let answer = downloader(1)
            .ask(&url, &ask, &dir.path().join("tool"), &mut |_, _| {})
            .unwrap();
        let Answer::File {
            file,
            etag,
            compressed,
            from,
            disposition,
            mirrored: false,
        } = answer
        else {
            panic!("a file");
        };
        assert_eq!(file.sha256.as_str(), sha256(b"content"));
        assert_eq!(etag.as_deref(), Some("\"one\""));
        assert!(!compressed);
        assert_eq!(from, server.url("/files/42"));
        assert_eq!(
            disposition.as_deref(),
            Some("attachment; filename=\"Tool 1.2.zip\"")
        );
        assert_eq!(server.hits("/files/42"), 2);
        for (name, value) in [
            ("Accept", "application/zip"),
            ("User-Agent", "Mozilla/5.0"),
            ("Referer", "https://example.com/download"),
        ] {
            assert_eq!(server.asked_with("/files/42", name), [value; 2], "{name}");
        }
    }

    #[test]
    fn a_file_larger_than_asked_for_is_refused_and_not_kept() {
        let (server, dir) = (TestServer::start(), TempDir::new("limit"));
        let url = server.serve("/a", "content");
        // A server that does not say how much it sends.
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let silent = format!("http://{}/a", listener.local_addr().unwrap());
        std::thread::spawn(move || {
            for stream in listener.incoming().flatten() {
                let mut stream = stream;
                let _ = std::io::Read::read(&mut stream, &mut [0; 4096]);
                let _ = stream.write_all(b"HTTP/1.1 200 OK\r\nConnection: close\r\n\r\ncontent");
            }
        });
        let destination = dir.path().join("a");
        for url in [&url, &silent] {
            let received = std::cell::Cell::new(false);
            let ask = |limit| {
                let limit = Some(limit);
                let ask = Ask {
                    limit,
                    ..Ask::default()
                };
                downloader(3).ask(url, &ask, &destination, &mut |_, _| received.set(true))
            };
            assert!(matches!(
                ask(6),
                Err(DownloadError::TooLarge { limit: 6, .. })
            ));
            assert!(!destination.exists() && !part_path(&destination).exists());
            // When the server says how much it sends, nothing is waited for.
            assert_eq!(received.get(), url == &silent);
            assert!(ask(7).is_ok());
            fs::remove_file(&destination).unwrap();
        }
        assert_eq!(server.hits("/a"), 2, "not asked again");
    }

    #[test]
    fn a_server_in_trouble_is_tried_again() {
        let (server, dir) = (TestServer::start(), TempDir::new("retry"));
        let url = server.serve("/a", "content");
        server.fail_first("/a", 2);
        let destination = dir.path().join("a");
        let done = downloader(3)
            .download(&url, &destination, &mut |_, _| {})
            .unwrap();
        assert_eq!(done.bytes, 7);
        assert_eq!(server.hits("/a"), 3);

        // Not more often than allowed.
        server.fail_first("/a", 5);
        let error = downloader(1)
            .download(&url, &dir.path().join("b"), &mut |_, _| {})
            .unwrap_err();
        assert!(
            matches!(error, DownloadError::Status { status: 500, .. }),
            "{error}"
        );
        assert_eq!(server.hits("/a"), 5);
    }

    #[test]
    fn a_refusal_is_not_tried_again() {
        let (server, dir) = (TestServer::start(), TempDir::new("missing"));
        let destination = dir.path().join("a");
        let error = downloader(3)
            .download(&server.url("/missing"), &destination, &mut |_, _| {})
            .unwrap_err();
        assert!(
            matches!(error, DownloadError::Status { status: 404, .. }),
            "{error}"
        );
        assert_eq!(server.hits("/missing"), 1);
        assert!(!destination.exists() && !part_path(&destination).exists());
    }

    #[test]
    fn a_file_that_changes_between_two_attempts_is_downloaded_whole() {
        let (server, dir) = (TestServer::start(), TempDir::new("changes"));
        let url = server.serve("/app", body());
        server.answer_with("/app", "ETag", "\"one\"");
        server.cut_once_after("/app", 300_000);
        let mut new = body();
        new.reverse();
        let mut changed = false;
        let done = downloader(2)
            .download(&url, &dir.path().join("app"), &mut |received, _| {
                if received >= 200_000 && !changed {
                    changed = true;
                    server.serve("/app", new.clone());
                    server.answer_with("/app", "ETag", "\"two\"");
                }
            })
            .unwrap();
        assert!(changed);
        assert_eq!(done.sha256.as_str(), sha256(&new));
        assert_eq!(server.asked_with("/app", "if-range"), ["\"one\""]);
    }

    #[test]
    fn an_interrupted_download_resumes_where_it_stopped() {
        let (server, dir) = (TestServer::start(), TempDir::new("resume"));
        let url = server.serve("/big", body());
        server.cut_once_after("/big", 300_000);
        let destination = dir.path().join("big");
        let done = downloader(2)
            .download(&url, &destination, &mut |_, _| {})
            .unwrap();
        assert_eq!(done.sha256.as_str(), sha256(&body()));
        assert_eq!(server.ranges("/big"), ["bytes=300000-"]);

        // A later run continues a `.part` file left by an earlier one, when what is to come
        // is known.
        let later = dir.path().join("later");
        fs::write(part_path(&later), &body()[..1000]).unwrap();
        let digest = Sha256Hex::parse(&sha256(&body())).unwrap();
        let done = downloader(0)
            .known(&url, &digest, &later, &mut |_, _| {})
            .unwrap();
        assert_eq!(done.sha256.as_str(), sha256(&body()));
        assert_eq!(
            server.ranges("/big").last().map(String::as_str),
            Some("bytes=1000-")
        );
    }

    /// Asks to stop once `path` was asked for `times` times.
    fn stop_at(server: &TestServer, path: &str, times: usize, stop: &Stop) {
        while server.hits(path) < times {
            std::thread::sleep(Duration::from_millis(2));
        }
        stop.ask();
    }

    #[test]
    fn a_download_that_is_stopped_keeps_what_it_has() {
        let (server, dir) = (TestServer::start(), TempDir::new("stop"));
        let url = server.serve("/tool.tar.gz", body());
        let destination = dir.path().join("tool.tar.gz");
        let stop = Stop::default();
        // The server sends a part, then nothing more.
        server.hold_after("/tool.tar.gz", 300_000);
        let mut last = 0;
        let error = downloader(3)
            .with_stop(stop.clone())
            .download(&url, &destination, &mut |received, _| {
                last = received;
                if received == 300_000 {
                    stop.ask();
                }
            })
            .unwrap_err();
        assert!(matches!(error, DownloadError::Stopped), "{error}");
        let part = part_path(&destination);
        assert_eq!((last, server.hits("/tool.tar.gz")), (300_000, 1));
        assert_eq!(fs::read(&part).unwrap(), body()[..300_000]);
        // The next one asks for the rest only.
        server.release("/tool.tar.gz");
        let digest = Sha256Hex::parse(&sha256(&body())).unwrap();
        let done = downloader(0)
            .known(&url, &digest, &destination, &mut |_, _| {})
            .unwrap();
        assert_eq!(done.sha256.as_str(), sha256(&body()));
        assert_eq!(server.ranges("/tool.tar.gz"), ["bytes=300000-"]);
        assert!(destination.exists() && !part.exists());
        // One that is asked to stop before it begins asks for nothing.
        let again = downloader(0).with_stop(stop);
        let again = again.download(&url, &destination, &mut |_, _| {});
        assert!(matches!(again, Err(DownloadError::Stopped)));
        assert_eq!(server.hits("/tool.tar.gz"), 2);
    }

    #[test]
    fn its_end_does_not_wait_for_a_name_that_is_looked_up() {
        let downloader = downloader(0);
        let (begun, answered) = std::sync::mpsc::channel();
        // As the system does, when the server of names does not answer.
        downloader.runtime.spawn_blocking(move || {
            begun.send(()).unwrap();
            std::thread::sleep(Duration::from_secs(20));
        });
        answered.recv().unwrap();
        let start = std::time::Instant::now();
        drop(downloader);
        assert!(start.elapsed() < Duration::from_secs(10));
    }

    #[test]
    fn a_download_that_gets_further_each_time_ends() {
        let (server, dir) = (TestServer::start(), TempDir::new("cuts"));
        let url = server.serve("/big", body());
        server.cut_each_after("/big", 100_000);
        let whole = dir.path().join("big");
        let done = downloader(1).download(&url, &whole, &mut |_, _| {});
        assert_eq!(done.unwrap().sha256.as_str(), sha256(&body()));
        assert_eq!(server.hits("/big"), body().len().div_ceil(100_000));

        // Too little each time: as many attempts as were wanted, no more.
        let url = server.serve("/drops", body());
        server.cut_each_after("/drops", 1000);
        let whole = dir.path().join("drops");
        let error = downloader(2).download(&url, &whole, &mut |_, _| {});
        assert!(error.is_err());
        assert_eq!(server.hits("/drops"), 3);
        // Nobody wanted another one.
        server.cut_each_after("/big", 100_000);
        let once = downloader(0).download(&server.url("/big"), &whole, &mut |_, _| {});
        assert!(once.is_err());
    }

    /// The proxies of companies, and the pages where one logs in to a network.
    #[test]
    fn what_a_proxy_refuses_is_said_in_words_and_once() {
        let answers = [
            (
                "403 Forbidden",
                "the proxy refuses to reach this address",
                1,
            ),
            (
                "407 Proxy Authentication Required",
                "https_proxy=http://name",
                1,
            ),
            ("", "the proxy closed the connection", 3),
            ("200 OK", "", 3),
        ];
        for (answer, says, times) in answers {
            let proxy = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
            let address = format!("http://{}", proxy.local_addr().unwrap());
            let asked = std::thread::spawn(move || {
                for _ in 0..times {
                    let (mut one, _) = proxy.accept().unwrap();
                    let mut request = [0; 4096];
                    std::io::Read::read(&mut one, &mut request).unwrap();
                    if !answer.is_empty() {
                        let head = format!("HTTP/1.1 {answer}\r\nContent-Length: 0\r\n\r\n");
                        one.write_all(head.as_bytes()).unwrap();
                    }
                }
                proxy
            });
            let proxies = Proxies {
                https: Some(address),
                ..Proxies::default()
            };
            let options = Options {
                timeout: Duration::from_secs(20),
                retries: 2,
            };
            let downloader = Downloader::through(options, proxies).unwrap();
            let downloader = downloader.with_backoff(Duration::from_millis(5));
            let to = std::env::temp_dir().join("ferro-never-written");
            let error = downloader.download("https://nobody.invalid/x", &to, &mut |_, _| {});
            let error = error.unwrap_err().to_string();
            assert!(error.contains(says), "{answer}: {error}");
            let proxy = asked.join().unwrap();
            proxy.set_nonblocking(true).unwrap();
            assert!(proxy.accept().is_err(), "{answer}: asked again");
        }
    }

    /// As in a train, or behind a wall that drops what is sent.
    #[test]
    fn who_does_not_answer_is_not_asked_for_minutes() {
        let mute = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let proxies = Proxies {
            https: Some(format!("http://{}", mute.local_addr().unwrap())),
            ..Proxies::default()
        };
        let options = Options {
            timeout: Duration::from_secs(12),
            retries: 3,
        };
        let downloader = Downloader::through(options, proxies).unwrap();
        let dir = TempDir::new("mute");
        let url = "https://nobody.invalid/tool.tar.gz";
        let begun = std::time::Instant::now();
        let error = downloader.download(url, &dir.path().join("tool"), &mut |_, _| {});
        // Twice 5 seconds, not 4 times 12.
        let took = begun.elapsed();
        assert!(took < Duration::from_secs(30), "{took:?}");
        assert_eq!(
            error.unwrap_err().to_string(),
            format!("cannot download {url}: its server does not answer")
        );
        mute.set_nonblocking(true).unwrap();
        assert_eq!(std::iter::from_fn(|| mute.accept().ok()).count(), 2);

        let secs = Duration::from_secs;
        let waited = [60, 24, 12, 3].map(|time| connection(secs(time)));
        assert_eq!(waited, [secs(15), secs(6), secs(5), secs(3)]);
    }

    #[test]
    fn it_stops_while_a_server_says_nothing_and_between_two_attempts() {
        let (server, dir) = (TestServer::start(), TempDir::new("stop-wait"));
        let destination = dir.path().join("file");
        let minutes = Duration::from_secs(600);
        let slow = |stop: &Stop| {
            let timeout = minutes;
            let options = Options {
                timeout,
                retries: 3,
            };
            let downloader = Downloader::new(options).unwrap().with_backoff(minutes);
            downloader.with_stop(stop.clone())
        };
        server.serve("/silent", "content");
        server.hold("/silent");
        server.serve("/down", "content");
        server.fail_first("/down", 9);
        for path in ["/silent", "/down"] {
            let stop = Stop::default();
            let begun = std::time::Instant::now();
            let stopped = std::thread::scope(|scope| {
                scope.spawn(|| stop_at(&server, path, 1, &stop));
                slow(&stop).download(&server.url(path), &destination, &mut |_, _| {})
            });
            assert!(matches!(stopped, Err(DownloadError::Stopped)), "{path}");
            assert!(begun.elapsed() < Duration::from_secs(60), "{path}");
            assert_eq!(server.hits(path), 1);
        }
    }

    #[test]
    fn what_was_received_of_a_file_named_after_its_content_is_continued() {
        let (server, dir) = (TestServer::start(), TempDir::new("resume"));
        let url = server.serve("/app.dmg", body());
        let destination = dir.path().join("app.dmg");
        let headers = [("Referer", "https://example.org".to_owned())];
        for (resume, asked) in [(false, None), (true, Some("bytes=300000-"))] {
            fs::write(part_path(&destination), &body()[..300_000]).unwrap();
            let ask = Ask {
                headers: &headers,
                resume,
                ..Ask::default()
            };
            let downloader = downloader(0);
            downloader
                .ask(&url, &ask, &destination, &mut |_, _| {})
                .unwrap();
            assert_eq!(fs::read(&destination).unwrap(), body());
            assert_eq!(server.ranges("/app.dmg").last().map(|r| &**r), asked);
        }
    }

    #[test]
    fn redirections_are_followed_unless_they_leave_https() {
        let (server, dir) = (TestServer::start(), TempDir::new("redirect"));
        server.serve("/real", "content");
        let url = server.redirect("/moved", &server.url("/real"));
        let done = downloader(0)
            .download(&url, &dir.path().join("a"), &mut |_, _| {})
            .unwrap();
        assert_eq!(done.bytes, 7);

        let url = server.redirect("/downgrade", "http://example.org/evil");
        let error = downloader(2)
            .download(&url, &dir.path().join("b"), &mut |_, _| {})
            .unwrap_err();
        assert!(
            matches!(&error, DownloadError::InsecureRedirect { target, .. } if target.contains("example.org")),
            "{error}"
        );
        assert_eq!(server.hits("/downgrade"), 1, "not tried again");
    }

    #[test]
    fn a_token_stays_with_the_host_it_is_for() {
        let (server, dir) = (TestServer::start(), TempDir::new("token"));
        let other = TestServer::start();
        let to = other.serve("/away", "content");
        server.redirect("/moved", &to);
        let url = server.redirect("/latest", "/moved");
        let ask = Ask {
            token: Some("s3cret"),
            ..Ask::default()
        };
        downloader(0)
            .ask(&url, &ask, &dir.path().join("a"), &mut |_, _| {})
            .unwrap();
        for path in ["/latest", "/moved"] {
            assert_eq!(
                server.asked_with(path, "authorization"),
                ["Bearer s3cret"],
                "{path}"
            );
        }
        assert_eq!(other.hits("/away"), 1);
        assert_eq!(other.asked_with("/away", "authorization"), [""; 0]);
        // It is not shown either, nor is one that cannot be sent.
        assert!(!format!("{ask:?}").contains("s3cret"));
        let ask = Ask {
            token: Some("s3cret\nmore"),
            ..ask
        };
        let error = downloader(0)
            .ask(&url, &ask, &dir.path().join("a"), &mut |_, _| {})
            .unwrap_err();
        assert!(!format!("{error}{error:?}").contains("s3cret"), "{error}");
    }

    #[test]
    fn a_mirror_is_told_who_asks_and_a_proxy_is_gone_through() {
        let (server, other) = (TestServer::start(), TestServer::start());
        let dir = TempDir::new("told");
        let mine = server.serve("/v2/a", "content");
        let to = other.serve("/away", "content");
        server.redirect("/v2/moved", &to);
        let options = Options {
            retries: 0,
            ..Options::default()
        };
        let start = server.url("/v2/");
        let ours = Downloader::new(options)
            .unwrap()
            .with_authorization(start, "Basic s3cret".to_owned());
        for (place, url) in [mine.clone(), server.url("/v2/moved"), to]
            .iter()
            .enumerate()
        {
            ours.download(url, &dir.path().join(place.to_string()), &mut |_, _| {})
                .unwrap();
        }
        assert_eq!(
            server.asked_with("/v2/a", "authorization"),
            ["Basic s3cret"]
        );
        assert_eq!(other.asked_with("/away", "authorization"), [""; 0]);

        // The test server takes the whole address for a path: it is asked, not the host.
        let through = |none: Option<&str>| {
            let proxies = Proxies {
                all: Some(other.url("").trim_start_matches("http://").to_owned()),
                none: none.map(str::to_owned),
                ..Proxies::default()
            };
            assert!(!format!("{proxies:?}").contains("127"));
            let ours = Downloader::through(options, proxies).unwrap();
            ours.download(&mine, &dir.path().join("p"), &mut |_, _| {})
        };
        assert!(through(None).is_err());
        assert!(through(Some("127.0.0.1")).is_ok());
    }

    #[test]
    fn a_server_says_when_a_file_was_changed() {
        let server = TestServer::start();
        let when = "Tue, 08 Dec 2026 16:47:09 GMT";
        let file = server.serve("/file", body());
        assert_eq!(downloader(0).modified(&file).unwrap(), None);
        server.answer_with("/file", "Last-Modified", when);
        let url = server.redirect("/latest", &file);
        assert_eq!(downloader(0).modified(&url).unwrap().as_deref(), Some(when));
        let error = downloader(0).modified(&server.url("/absent")).unwrap_err();
        assert!(matches!(error, DownloadError::Status { status: 404, .. }));
    }

    #[test]
    fn insecure_addresses_are_refused_before_any_request() {
        let dir = TempDir::new("insecure");
        for url in ["http://example.org/a", "ftp://example.org/a", "not a url"] {
            let error = downloader(0)
                .download(url, &dir.path().join("a"), &mut |_, _| {})
                .unwrap_err();
            assert!(matches!(error, DownloadError::Url(_)), "{url}: {error}");
        }
    }

    #[test]
    fn questions_get_their_answers_in_order() {
        let server = TestServer::start();
        let url = server.serve("/ask", "nobody");
        for who in ["a", "b", "c"] {
            server.answer_to("/ask", &format!("\"{who}\""), format!("for {who}"));
        }
        server.fail_first("/ask", 2);
        let questions = |names: &[&str]| -> Vec<(String, String)> {
            let ask = |name: &&str| (url.clone(), format!("{{\"name\":\"{name}\"}}"));
            names.iter().map(ask).collect()
        };
        let mut answers = std::collections::BTreeMap::new();
        downloader(2)
            .post(
                questions(&["c", "x", "a", "b"]),
                2,
                1000,
                |place, answer| {
                    answers.insert(place, answer);
                    Ok::<(), DownloadError>(())
                },
            )
            .unwrap();
        let answers: Vec<Vec<u8>> = answers.into_values().collect();
        assert_eq!(answers, [&b"for c"[..], b"nobody", b"for a", b"for b"]);
        assert_eq!(server.hits("/ask"), 6);
        let kinds = server.asked_with("/ask", "content-type");
        assert!(kinds.iter().all(|kind| kind == "application/json"));
        // The first one refused is the last.
        let refused = downloader(0).post(questions(&["a", "b", "c"]), 1, 1000, |_, _| {
            Err(DownloadError::Setup("enough".into()))
        });
        assert!(matches!(refused, Err(DownloadError::Setup(_))));
        assert_eq!(server.hits("/ask"), 7);
    }

    #[test]
    fn a_question_does_not_follow_a_redirection() {
        let server = TestServer::start();
        let elsewhere = server.serve("/elsewhere", "an answer");
        let url = server.redirect("/ask", &elsewhere);
        let refused = downloader(3).post(vec![(url, "{}".to_owned())], 1, 1000, |_, _| {
            Ok::<(), DownloadError>(())
        });
        assert!(refused.is_err());
        assert_eq!(server.hits("/elsewhere"), 0);
    }

    #[test]
    fn a_question_without_a_good_answer_is_an_error() {
        let server = TestServer::start();
        let url = server.serve("/ask", vec![b'x'; 100]);
        let ask = |url: &str, retries| {
            let question = vec![(url.to_owned(), "{}".to_owned())];
            downloader(retries).post(question, 4, 99, |_, _| Ok::<(), DownloadError>(()))
        };
        assert!(matches!(
            ask(&url, 3),
            Err(DownloadError::TooLarge { limit: 99, .. })
        ));
        assert_eq!(server.hits("/ask"), 1);
        assert!(matches!(
            ask(&server.url("/nothing"), 3),
            Err(DownloadError::Status { status: 404, .. })
        ));
        assert_eq!(server.hits("/nothing"), 1);
        server.fail_first("/ask", 10);
        assert!(matches!(
            ask(&url, 1),
            Err(DownloadError::Status { status: 500, .. })
        ));
        assert!(matches!(
            ask("http://example.com/ask", 0),
            Err(DownloadError::Url(_))
        ));
        assert!(matches!(
            ask("http://127.0.0.1:9/ask", 0),
            Err(DownloadError::Network { .. })
        ));
    }
}
