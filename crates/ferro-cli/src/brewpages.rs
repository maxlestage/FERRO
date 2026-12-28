//! The pages about packages: `home`, `source`, `docs`. `ferro brew` shows their addresses;
//! under the name of `brew` they are opened, as Homebrew does.

use std::process::{Command, Stdio};

use ferro_core::{Error, Ferro};
use serde_json::json;

use crate::args::BrewKind;
use crate::brew::as_brew;
use crate::output::Output;
use crate::{cask, othertap};

const HOMEBREW: &str = "https://brew.sh";
const DOCUMENTATION: &str = "https://docs.brew.sh";

pub fn docs(ferro: &Ferro, out: &Output) {
    show(ferro, &[DOCUMENTATION.to_owned()], out);
}

/// The page of each package or application; of Homebrew, without any name.
pub fn home(ferro: &Ferro, names: &[String], kind: &BrewKind, out: &Output) -> Result<(), Error> {
    if names.is_empty() {
        show(ferro, &[HOMEBREW.to_owned()], out);
        return Ok(());
    }
    let (packages, casks) = cask::split(ferro, names, kind)?;
    let mut found = Vec::new();
    for name in &packages {
        let info = ferro.brew_info(name)?;
        found.push((
            "Formula",
            info.formula.name,
            info.formula.homepage,
            info.from,
        ));
    }
    for name in &casks {
        let info = ferro.cask_info(name)?;
        found.push(("Cask", info.cask.token, info.cask.homepage, info.from));
    }
    let said = found.iter();
    let said = said.map(|(_, name, page, _)| json!({ "name": name, "homepage": page }));
    out.json_only(&said.collect::<Vec<_>>());
    let mut pages = Vec::new();
    for (what, name, page, from) in found {
        if let Some(from) = from {
            let source = othertap::source(&from);
            out.line(&format!("{name}: not known, it comes from {source}"));
        } else if as_brew() && !out.json {
            out.line(&format!("Opening homepage for {what} {name}"));
            pages.push(page);
        } else {
            out.line(&format!("{name}: {page}"));
        }
    }
    show(ferro, &pages, out);
    Ok(())
}

/// Where the sources of each package are; those of Homebrew, without any name.
pub fn source(ferro: &Ferro, names: &[String], out: &Output) -> Result<(), Error> {
    if names.is_empty() {
        show(ferro, &["https://github.com/Homebrew/brew".to_owned()], out);
        return Ok(());
    }
    let (mut said, mut pages) = (Vec::new(), Vec::new());
    for name in names {
        let formula = ferro.brew_info(name)?.formula;
        let addresses = [&formula.head, &formula.source, &formula.homepage];
        let page = addresses
            .into_iter()
            .find_map(|address| repository(address));
        said.push(json!({ "name": formula.name, "repository": page }));
        match page {
            None => out.warning(&format!(
                "Could not determine repository URL for {}",
                formula.name
            )),
            Some(page) if as_brew() && !out.json => {
                out.line(&format!("Opening repository for {}", formula.name));
                pages.push(page);
            }
            Some(page) => out.line(&format!("{}: {page}", formula.name)),
        }
    }
    out.json_only(&said);
    show(ferro, &pages, out);
    Ok(())
}

/// Opens pages in the browser under the name of `brew`; writes their addresses otherwise, or
/// when there is nothing to open them with.
fn show(ferro: &Ferro, pages: &[String], out: &Output) {
    // An address of the catalog is only ever given to a browser.
    let is_page = |page: &&String| page.starts_with("https://") || page.starts_with("http://");
    let pages: Vec<&String> = pages.iter().filter(is_page).collect();
    if pages.is_empty() {
        return;
    }
    let opened = as_brew() && !out.json && {
        let asked = ferro.brew_settings().get("BROWSER").map(str::to_owned);
        let asked = asked.or_else(|| std::env::var("BROWSER").ok());
        let browser = asked.filter(|browser| !browser.is_empty());
        let usual = if cfg!(target_os = "macos") {
            "open"
        } else {
            "xdg-open"
        };
        let mut open = Command::new(browser.as_deref().unwrap_or(usual));
        open.args(&pages).stdin(Stdio::null());
        open.status().is_ok_and(|status| status.success())
    };
    if !opened {
        out.json_only(&pages);
        pages.iter().for_each(|page| out.line(page));
    }
}

/// The repository that an address leads to, on the hosts that Homebrew knows.
fn repository(address: &str) -> Option<String> {
    let rest = address.strip_prefix("https://");
    let rest = rest.or_else(|| address.strip_prefix("http://"))?;
    let (host, path) = rest.split_once('/')?;
    let is_name = |part: &&str| {
        let mut letters = part.bytes();
        !part.is_empty() && letters.all(|b| b.is_ascii_alphanumeric() || b"_.-".contains(&b))
    };
    let two = |path: &str| {
        let mut parts = path.split('/');
        let user = parts.next().filter(is_name)?;
        let project = parts.next()?;
        let project = project.strip_suffix(".git").unwrap_or(project);
        Some(format!("{user}/{}", Some(project).filter(is_name)?))
    };
    match host {
        "github.com" | "bitbucket.org" | "codeberg.org" => {
            Some(format!("https://{host}/{}", two(path)?))
        }
        "sr.ht" | "git.sr.ht" => Some(format!("https://sr.ht/~{}", two(path.strip_prefix('~')?)?)),
        "gitlab.com" => {
            // Projects are in groups, which can be in others.
            let ends = ["/-/", ".git", "/archive/"].into_iter();
            let end = ends.filter_map(|end| path.find(end)).min()?;
            let project = &path[..end];
            let is_project = project.contains('/') && project.split('/').all(|p| is_name(&p));
            is_project.then(|| format!("https://gitlab.com/{project}"))
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_repository_of_an_address_is_found() {
        for (address, page) in [
            (
                "https://github.com/jqlang/jq/releases/download/jq-1.8.2/jq-1.8.2.tar.gz",
                Some("https://github.com/jqlang/jq"),
            ),
            ("https://github.com/a/b.git", Some("https://github.com/a/b")),
            (
                "https://gitlab.com/a/b/c/-/archive/1/c-1.tar.gz",
                Some("https://gitlab.com/a/b/c"),
            ),
            ("https://gitlab.com/a/b.git", Some("https://gitlab.com/a/b")),
            (
                "https://git.sr.ht/~me/tool/archive/1.tar.gz",
                Some("https://sr.ht/~me/tool"),
            ),
            (
                "https://codeberg.org/a/b/archive/1.tar.gz",
                Some("https://codeberg.org/a/b"),
            ),
            ("https://github.com/a", None),
            ("https://github.com//b", None),
            ("https://gitlab.com/a", None),
            ("https://example.com/a/b", None),
            ("", None),
        ] {
            assert_eq!(repository(address).as_deref(), page, "{address}");
        }
    }
}
