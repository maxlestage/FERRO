//! The stylesheet of the site, written in Rust: each part is a constant, joined once
//! and written in every page. Mobile first: the base rules are those of a phone, and
//! `min-width` queries add to them for larger screens.

mod base;
mod chrome;
mod footer;
mod hero;
mod sections;

use std::sync::OnceLock;

/// The whole stylesheet.
pub fn css() -> &'static str {
    static CSS: OnceLock<String> = OnceLock::new();
    CSS.get_or_init(|| {
        minify(
            &[
                base::CSS,
                chrome::CSS,
                hero::CSS,
                sections::CSS,
                footer::CSS,
            ]
            .concat(),
        )
    })
}

/// Removes the comments, the indentation and the line breaks.
fn minify(css: &str) -> String {
    let mut out = String::with_capacity(css.len());
    let mut rest = css;
    while let Some(start) = rest.find("/*") {
        out.push_str(&rest[..start]);
        rest = rest[start..]
            .find("*/")
            .map_or("", |end| &rest[start + end + 2..]);
    }
    out.push_str(rest);
    out.lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .collect::<Vec<_>>()
        .join("")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_stylesheet_is_balanced_and_minified() {
        let css = css();
        assert!(!css.contains("/*") && !css.contains('\n'));
        assert_eq!(css.matches('{').count(), css.matches('}').count());
        assert!(css.len() > 10_000);
    }

    /// Nothing may make the page wider than the screen.
    #[test]
    fn the_page_never_scrolls_sideways() {
        let css = css();
        assert!(css.contains("overflow-x:clip"));
        assert!(!css.contains("100vw"), "100vw includes the scrollbar");
    }
}
