//! The URLs of the site: `/{lang}/`, `/{lang}/install/`, `/{lang}/guide/`, `/{lang}/demo/` and `/{lang}/legal/`
//! (and `/{lang}/offline/`, shown without network), behind an optional base path (`/FERRO` when the site is published on GitHub Pages).

use std::sync::OnceLock;

pub use crate::i18n::Lang;

static BASE: OnceLock<String> = OnceLock::new();

/// Sets the base path once, before anything is rendered: `""` (the default) or
/// `/FERRO`. The server takes it from `BASE_PATH`, the browser from `data-base`.
pub fn set_base(base: &str) {
    let _ = BASE.set(normalize_base(base));
}

/// `""`, or `/something` without a trailing slash.
pub fn normalize_base(base: &str) -> String {
    let base = base.trim().trim_end_matches('/');
    match base {
        "" => String::new(),
        b if b.starts_with('/') => b.to_owned(),
        b => format!("/{b}"),
    }
}

/// The base path, without trailing slash (empty by default).
pub fn base() -> &'static str {
    BASE.get().map_or("", String::as_str)
}

/// A link to `path` (which starts with `/`), behind the base path.
pub fn link(path: &str) -> String {
    format!("{}{path}", base())
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Page {
    Home,
    Install,
    Guide,
    Demo,
    Legal,
    /// What the installed app shows without network, for a page never opened.
    Offline,
    NotFound,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Route {
    pub lang: Lang,
    pub page: Page,
}

impl Route {
    pub fn new(lang: Lang, page: Page) -> Route {
        Route { lang, page }
    }

    /// The route of a path (without the base path); `None` when it does not start
    /// with a language.
    pub fn parse(path: &str) -> Option<Route> {
        let parts: Vec<&str> = path.split('/').filter(|p| !p.is_empty()).collect();
        let lang = Lang::parse(parts.first()?)?;
        let page = match parts[1..] {
            [] => Page::Home,
            ["install"] => Page::Install,
            ["guide"] => Page::Guide,
            ["demo"] => Page::Demo,
            ["legal"] => Page::Legal,
            ["offline"] => Page::Offline,
            _ => Page::NotFound,
        };
        Some(Route { lang, page })
    }

    /// The path of the page, without the base path.
    pub fn path(&self) -> String {
        let l = self.lang.code();
        match self.page {
            Page::Home => format!("/{l}/"),
            Page::Install => format!("/{l}/install/"),
            Page::Guide => format!("/{l}/guide/"),
            Page::Demo => format!("/{l}/demo/"),
            Page::Legal => format!("/{l}/legal/"),
            Page::Offline => format!("/{l}/offline/"),
            Page::NotFound => format!("/{l}/404/"),
        }
    }

    /// A link to the page, behind the base path.
    pub fn href(&self) -> String {
        link(&self.path())
    }

    /// The same page in another language.
    pub fn with_lang(&self, lang: Lang) -> Route {
        Route { lang, ..*self }
    }

    /// Every page of the site, in every language (what the static export writes).
    pub fn all() -> Vec<Route> {
        let mut routes = Vec::new();
        for lang in Lang::ALL {
            routes.push(Route::new(lang, Page::Home));
            routes.push(Route::new(lang, Page::Install));
            routes.push(Route::new(lang, Page::Guide));
            routes.push(Route::new(lang, Page::Demo));
            routes.push(Route::new(lang, Page::Legal));
        }
        routes
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_and_builds_urls() {
        let legal = Route::parse("/fr/legal/").unwrap();
        assert_eq!(legal, Route::new(Lang::Fr, Page::Legal));
        assert_eq!(legal.path(), "/fr/legal/");
        assert_eq!(legal.with_lang(Lang::Es).path(), "/es/legal/");
        assert_eq!(Route::parse("/en").unwrap().page, Page::Home);
        assert_eq!(Route::parse("/en/").unwrap().page, Page::Home);
        assert_eq!(Route::parse("/es/demo").unwrap().page, Page::Demo);
        assert_eq!(Route::parse("/fr/install/").unwrap().path(), "/fr/install/");
        assert_eq!(Route::parse("/en/nope/").unwrap().page, Page::NotFound);
        assert_eq!(Route::parse("/de/"), None);
        assert_eq!(Route::parse("/"), None);
    }

    #[test]
    fn lists_every_page_once() {
        let all = Route::all();
        assert_eq!(all.len(), 15);
        let mut paths: Vec<String> = all.iter().map(Route::path).collect();
        paths.sort();
        paths.dedup();
        assert_eq!(paths.len(), all.len());
    }

    #[test]
    fn normalizes_the_base_path() {
        assert_eq!(normalize_base(""), "");
        assert_eq!(normalize_base("/"), "");
        assert_eq!(normalize_base("FERRO/"), "/FERRO");
        assert_eq!(normalize_base(" /FERRO "), "/FERRO");
        // The base is not set in unit tests.
        assert_eq!(link("/en/"), "/en/");
    }
}
