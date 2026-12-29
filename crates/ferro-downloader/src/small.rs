//! Several small public files at a time, in memory, all within the same time: for what a
//! command only tells, and must not make it wait.

use std::time::Duration;

use ferro_security::check_url;
use reqwest::StatusCode;

use crate::{DownloadError, Downloader, Failure, LOOK, failure, refused};

/// What came of one of the files asked for.
#[derive(Debug)]
pub enum Small {
    /// The first of its addresses that has it, by its place, and what is there.
    Found {
        at: usize,
        content: Vec<u8>,
    },
    /// None of its addresses has it.
    Absent,
    Failed(DownloadError),
    /// The time was over before its turn, or all was stopped.
    NotAsked,
}

impl Downloader {
    /// Each of the files `wanted`, by the addresses it can be at, the likeliest first: at most
    /// `parallel` at a time, of `limit` bytes, and all within `time`. Nothing says who asks, no
    /// redirection is followed, and nothing is tried again.
    pub fn first_of(
        &self,
        wanted: Vec<Vec<String>>,
        parallel: usize,
        limit: usize,
        time: Duration,
    ) -> Vec<Small> {
        let mut answers: Vec<Small> = wanted.iter().map(|_| Small::NotAsked).collect();
        if self.is_mirror_only() {
            for (answer, addresses) in answers.iter_mut().zip(&wanted) {
                let url = addresses.first().map_or("", String::as_str);
                *answer = self
                    .allowed(url)
                    .map_or_else(Small::Failed, |()| Small::Absent);
            }
            return answers;
        }
        self.runtime.block_on(async {
            let end = tokio::time::Instant::now() + time;
            let mut waiting = wanted.into_iter().enumerate();
            // What is still running is stopped when this is dropped.
            let mut running = tokio::task::JoinSet::new();
            loop {
                while running.len() < parallel.max(1)
                    && tokio::time::Instant::now() < end
                    && let Some((place, addresses)) = waiting.next()
                {
                    let client = self.direct.clone();
                    running.spawn(async move {
                        let asked = first(&client, &addresses, limit);
                        let answer = tokio::time::timeout_at(end, asked).await;
                        let answer = answer.unwrap_or_else(|_| {
                            Small::Failed(DownloadError::Network {
                                url: addresses.into_iter().next().unwrap_or_default(),
                                message: "no answer in time".to_owned(),
                            })
                        });
                        (place, answer)
                    });
                }
                if self.stop.asked() || running.is_empty() {
                    return;
                }
                if let Ok(Some(Ok((place, answer)))) =
                    tokio::time::timeout(LOOK, running.join_next()).await
                {
                    answers[place] = answer;
                }
            }
        });
        answers
    }
}

async fn first(client: &reqwest::Client, addresses: &[String], limit: usize) -> Small {
    for (at, url) in addresses.iter().enumerate() {
        match get(client, url, limit).await {
            Ok(Some(content)) => return Small::Found { at, content },
            Ok(None) => {}
            Err(error) => return Small::Failed(error),
        }
    }
    Small::Absent
}

/// What is at `url`; `None` when there is nothing.
async fn get(
    client: &reqwest::Client,
    url: &str,
    limit: usize,
) -> Result<Option<Vec<u8>>, DownloadError> {
    check_url(url)?;
    let told = |failed| match failed {
        Failure::Retry(error) | Failure::Mute(error) | Failure::Fatal(error) => error,
        Failure::Stopped => DownloadError::Stopped,
    };
    let network = |e| told(failure(url, &e));
    let mut response = client.get(url).send().await.map_err(network)?;
    match response.status() {
        StatusCode::OK => {}
        StatusCode::NOT_FOUND | StatusCode::GONE => return Ok(None),
        other => return Err(told(refused(url, other))),
    }
    let mut content = Vec::new();
    while let Some(chunk) = response.chunk().await.map_err(network)? {
        if content.len() + chunk.len() > limit {
            let url = url.to_owned();
            return Err(DownloadError::TooLarge { url, limit });
        }
        content.extend_from_slice(&chunk);
    }
    Ok(Some(content))
}

#[cfg(test)]
mod tests {
    use std::time::Instant;

    use ferro_testkit::TestServer;

    use super::*;
    use crate::{Options, Stop};

    const TIME: Duration = Duration::from_secs(20);

    fn downloader() -> Downloader {
        Downloader::new(Options::default()).unwrap()
    }

    #[test]
    fn each_file_is_the_first_that_is_there_and_one_that_fails_stops_no_other() {
        let server = TestServer::start();
        let here = server.serve("/here", "text");
        let gone = server.refuse("/gone", 404);
        let large = server.serve("/large", "x".repeat(101));
        let elsewhere = server.redirect("/moved", "/here");
        let broken = server.refuse("/broken", 503);
        let wanted = [
            vec![gone.clone(), here.clone()],
            vec![gone],
            vec![large],
            vec![elsewhere],
            vec![broken, here.clone()],
            vec!["http://example.com/x".to_owned()],
            vec![here.replace("http://", "http://user:secret@")],
            vec![here],
        ];
        let answers = downloader().first_of(wanted.to_vec(), 2, 100, TIME);
        assert!(
            matches!(&answers[0], Small::Found { at: 1, content } if content == b"text"),
            "{answers:?}"
        );
        assert!(matches!(answers[1], Small::Absent));
        let too_large = matches!(answers[2], Small::Failed(DownloadError::TooLarge { .. }));
        assert!(too_large, "{answers:?}");
        for (at, status) in [(3, 302), (4, 503)] {
            assert!(
                matches!(&answers[at], Small::Failed(DownloadError::Status { status: s, .. }) if *s == status),
                "{answers:?}"
            );
        }
        for at in [5, 6] {
            let refused = matches!(answers[at], Small::Failed(DownloadError::Url(_)));
            assert!(refused, "{answers:?}");
        }
        assert!(matches!(answers[7], Small::Found { at: 0, .. }));
        // Once each: a server in trouble is not asked again.
        assert_eq!(server.hits("/broken"), 1);
        for header in ["authorization", "cookie", "referer"] {
            assert!(server.asked_with("/here", header).is_empty());
        }
    }

    #[test]
    fn a_server_that_says_nothing_takes_no_more_than_the_time_there_is() {
        let server = TestServer::start();
        let silent = server.serve("/silent", "text");
        let slow = server.serve("/slow", "text");
        let quick = server.serve("/quick", "text");
        server.hold("/silent");
        server.hold_after("/slow", 2);
        let wanted = vec![vec![quick.clone()], vec![silent], vec![slow], vec![quick]];
        let start = Instant::now();
        let answers = downloader().first_of(wanted.clone(), 2, 100, Duration::from_millis(400));
        assert!(start.elapsed() < Duration::from_secs(10));
        assert!(matches!(answers[0], Small::Found { .. }), "{answers:?}");
        for at in [1, 2] {
            let failed = matches!(answers[at], Small::Failed(DownloadError::Network { .. }));
            assert!(failed, "{answers:?}");
        }
        // Both places were taken until the end.
        assert!(matches!(answers[3], Small::NotAsked), "{answers:?}");

        let stop = Stop::default();
        stop.ask();
        let start = Instant::now();
        let answers =
            downloader()
                .with_stop(stop)
                .first_of(wanted, 2, 100, Duration::from_secs(60));
        assert!(start.elapsed() < Duration::from_secs(10));
        let none = answers.iter().all(|a| matches!(a, Small::NotAsked));
        assert!(none, "{answers:?}");
        server.release("/silent");
        server.release("/slow");
    }
}
