//! The downloads of FERRO, counted in Nuage DB. Each archive of FERRO the site
//! serves from `/dl` (the installation script and `ferro self update` download
//! them) is recorded: which archive, which kind of client, when. Nothing else is
//! kept: no address, no identifier. `/api/downloads` gives the totals.
//!
//! The database is Nuage DB when `NUAGE_URL` and `NUAGE_TOKEN` are set (the
//! application `ferro` of the Nuage DB server), in memory otherwise (tests, local
//! runs, the static export). The mirrors (GitHub Pages, Cloudflare R2) serve static
//! files: what they serve is not counted.

use std::collections::BTreeMap;
use std::time::{SystemTime, UNIX_EPOCH};

use paquets::prelude::*;

/// One download of an archive of FERRO.
#[model]
pub struct Download {
    pub id: i64,
    /// The archive (`ferro-linux-x86_64.tar.gz`).
    pub file: String,
    /// `install.sh`, `self update` or `other`.
    pub client: String,
    /// When (seconds since 1970).
    pub at: i64,
}

/// The archives of FERRO, one per platform.
pub const ARCHIVES: [&str; 4] = [
    "ferro-linux-x86_64.tar.gz",
    "ferro-linux-aarch64.tar.gz",
    "ferro-macos-x86_64.tar.gz",
    "ferro-macos-aarch64.tar.gz",
];

/// The kinds of clients.
pub const CLIENTS: [&str; 3] = ["install.sh", "self update", "other"];

/// The kind of client, by its `User-Agent`: the installation script downloads with
/// curl or wget, `ferro self update` says `ferro/<version>`.
pub fn client(user_agent: Option<&str>) -> &'static str {
    let agent = user_agent.unwrap_or("").to_ascii_lowercase();
    if agent.starts_with("ferro/") {
        "self update"
    } else if agent.starts_with("curl/") || agent.starts_with("wget/") {
        "install.sh"
    } else {
        "other"
    }
}

/// The archive a request asks for, when it is one of FERRO's.
pub fn archive(path: &str) -> Option<&'static str> {
    let name = path.strip_prefix("/dl/")?;
    ARCHIVES.into_iter().find(|archive| *archive == name)
}

/// Records each archive served in full (a request for the rest of an interrupted
/// download is the same download).
pub async fn count(req: Request, next: Next) -> Response {
    let wanted = archive(req.path())
        .filter(|_| req.method() == "GET" && req.header("range").is_none())
        .map(|file| (file, client(req.header("user-agent")), req.db()));
    let res = next.run(req).await;
    if let Some((file, client, db)) = wanted
        && res.status_code().is_success()
    {
        // Recorded aside: the download does not wait for the database.
        tokio::spawn(async move {
            let at = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map_or(0, |d| d.as_secs() as i64);
            let mut download = Download {
                id: 0,
                file: file.to_owned(),
                client: client.to_owned(),
                at,
            };
            if let Err(error) = download.insert(db).await {
                eprintln!("FERRO: a download of {file} could not be counted: {error}");
            }
        });
    }
    res
}

/// `/api/downloads`: the total, by archive and by kind of client.
pub async fn totals(req: Request) -> Response {
    let db = req.db();
    let mut files = BTreeMap::new();
    let mut clients = BTreeMap::new();
    let mut total = 0;
    for file in ARCHIVES {
        match Download::query()
            .filter(Download::FILE.eq(file))
            .count(db)
            .await
        {
            Ok(count) => {
                total += count;
                files.insert(file, count);
            }
            Err(error) => {
                return Response::new()
                    .json(serde_json::json!({ "error": error.to_string() }))
                    .status(503);
            }
        }
    }
    for kind in CLIENTS {
        let count = Download::query()
            .filter(Download::CLIENT.eq(kind))
            .count(db)
            .await
            .unwrap_or(0);
        clients.insert(kind, count);
    }
    Response::new()
        .json(serde_json::json!({
            "total": total,
            "archives": files,
            "clients": clients,
            "counted": "archives served by the site itself, run as a server; GitHub Pages and its mirror are not counted",
        }))
        .header("cache-control", "no-cache")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_client_is_told_by_its_user_agent() {
        assert_eq!(client(Some("curl/8.11.1")), "install.sh");
        assert_eq!(client(Some("Wget/1.25")), "install.sh");
        assert_eq!(client(Some("ferro/0.39.0")), "self update");
        assert_eq!(client(Some("Mozilla/5.0")), "other");
        assert_eq!(client(None), "other");
    }

    #[test]
    fn only_the_archives_of_ferro_are_counted() {
        assert_eq!(
            archive("/dl/ferro-linux-x86_64.tar.gz"),
            Some("ferro-linux-x86_64.tar.gz")
        );
        assert_eq!(archive("/dl/ferro-linux-x86_64.tar.gz.sha256"), None);
        assert_eq!(
            archive("/dl/ferro-macos-aarch64.tar.gz.sigstore.json"),
            None
        );
        assert_eq!(archive("/install.sh"), None);
        assert_eq!(archive("/dl/../ferro-linux-x86_64.tar.gz"), None);
    }
}
