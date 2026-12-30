//! Where an address leads, whatever it looks like.

use crate::{Origin, origin};

/// Whoever downloads this address asks `https://github.com/thief/tool/…`.
#[test]
fn an_address_that_climbs_out_of_the_repository_is_not_from_it() {
    let repository = Some("https://github.com/owner/tool");
    for out in ["../..", "%2e%2e/%2E%2E", ".%2e/.."] {
        let url =
            format!("https://github.com/owner/tool/{out}/thief/tool/releases/download/v1/x.tar.gz");
        let from = origin(&url, repository);
        assert_ne!(from, Origin::Repository, "{url}");
    }
}
