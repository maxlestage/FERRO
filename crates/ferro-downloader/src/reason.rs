//! Why nothing came from an address, in words, and whether to ask again.

use crate::{DownloadError, Failure, InsecureTarget};

/// What a request that did not get an answer comes to.
pub(crate) fn failure(url: &str, e: &reqwest::Error) -> Failure {
    // The redirect policy's refusal travels inside the error.
    let mut source: Option<&dyn std::error::Error> = Some(e);
    while let Some(error) = source {
        if let Some(InsecureTarget(target)) = error.downcast_ref::<InsecureTarget>() {
            return Failure::Fatal(DownloadError::InsecureRedirect {
                url: url.to_owned(),
                target: target.clone(),
            });
        }
        source = error.source();
    }
    let because = |message: &str| DownloadError::Network {
        url: url.to_owned(),
        message: message.to_owned(),
    };
    if e.is_timeout() && (e.is_connect() || e.is_request()) {
        let error = because("its server does not answer");
        return match e.is_connect() {
            true => Failure::Mute(error),
            false => Failure::Retry(error),
        };
    }
    let mut text = describe(e);
    if let Some(asked) = e.url() {
        // It is said before.
        text = text.replace(&format!(" for url ({asked})"), "");
    }
    match in_words(&text) {
        Some((words, true)) => Failure::Retry(because(words)),
        Some((words, false)) => Failure::Useless(because(words)),
        None => Failure::Retry(because(&text)),
    }
}

/// The same in plain words for what happens on the networks of companies, hotels and trains,
/// which the libraries only tell as a text, and whether it may pass by itself.
fn in_words(text: &str) -> Option<(&'static str, bool)> {
    let known = [
        (
            "invalid peer certificate",
            "this machine does not trust the certificate that was shown for this address. \
             Something between them may answer in its place: a page to log in to the network, \
             to be opened in a browser first, or the proxy of a company, whose certificate is \
             to be added to those of the system",
            false,
        ),
        (
            "proxy authorization required",
            "the proxy wants to know who asks: \
             `export https_proxy=http://name:password@host:port`",
            false,
        ),
        (
            "tunnel error: unsuccessful",
            "the proxy refuses to reach this address",
            false,
        ),
        ("tunnel error", "the proxy closed the connection", true),
        (
            "dns error",
            "the address of its server cannot be found: is there a network?",
            true,
        ),
        (
            "Network is unreachable",
            "its server cannot be reached: is there a network?",
            true,
        ),
        (
            "without sending TLS close_notify",
            "the connection was cut before the end of the file",
            true,
        ),
    ];
    let known = known.into_iter().find(|(sign, ..)| text.contains(sign));
    known.map(|(_, words, passes)| (words, passes))
}

/// An error and what it comes from.
pub(crate) fn describe(error: &dyn std::error::Error) -> String {
    let mut text = error.to_string();
    let mut source = error.source();
    while let Some(cause) = source {
        text.push_str(": ");
        text.push_str(&cause.to_string());
        source = cause.source();
    }
    text
}
