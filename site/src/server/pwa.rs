//! The installable app (PWA): a manifest per language, so that the installed app opens in
//! the language it was installed from, and the offline service worker (`worker.js`).
//!
//! Paquets has both (`App::pwa`), but this site needs more: one identity for the three
//! languages, screenshots, shortcuts, and an offline page in each language.

use paquets::active::pwa::{register_script, version};
use paquets::serde_json::{self, json};

use super::Site;
use crate::brand::INK;
use crate::i18n::Lang;
use crate::routes::{Page, Route, link};

/// The start of the name of every cache of the site.
const CACHE_PREFIX: &str = "ferro-";

/// A picture of the site in the installation window: narrow (a phone) or wide.
pub struct Screen {
    pub lang: Lang,
    pub wide: bool,
    pub path: &'static str,
    pub bytes: &'static [u8],
}

macro_rules! screen {
    ($lang:ident, $wide:literal, $file:literal) => {
        Screen {
            lang: Lang::$lang,
            wide: $wide,
            path: concat!("/screens/", $file),
            bytes: include_bytes!(concat!("../../screens/", $file)),
        }
    };
}

/// Taken from the home page in each language: 780×1688 and 1280×800.
pub static SCREENS: [Screen; 6] = [
    screen!(En, false, "en-narrow.webp"),
    screen!(En, true, "en-wide.webp"),
    screen!(Fr, false, "fr-narrow.webp"),
    screen!(Fr, true, "fr-wide.webp"),
    screen!(Es, false, "es-narrow.webp"),
    screen!(Es, true, "es-wide.webp"),
];

/// The icons of the manifest: path, size, purpose.
const ICONS: [(&str, &str, &str); 3] = [
    ("/icons/icon-192.png", "192x192", "any"),
    ("/icons/icon-512.png", "512x512", "any"),
    ("/icons/icon-maskable-512.png", "512x512", "maskable"),
];

/// `/{lang}/manifest.webmanifest`.
pub fn manifest(lang: Lang) -> String {
    let t = lang.texts();
    let shortcuts = [Page::Install, Page::Guide, Page::Demo]
        .into_iter()
        .zip(t.footer_project)
        .map(|(page, name)| {
            json!({
                "name": name,
                "url": Route::new(lang, page).href(),
                "icons": [{ "src": link(ICONS[0].0), "sizes": ICONS[0].1, "type": "image/png" }],
            })
        });
    let icons = ICONS.map(|(src, sizes, purpose)| {
        json!({ "src": link(src), "sizes": sizes, "type": "image/png", "purpose": purpose })
    });
    let screenshots = SCREENS.iter().filter(|s| s.lang == lang).map(|s| {
        let (sizes, form_factor) = if s.wide {
            ("1280x800", "wide")
        } else {
            ("780x1688", "narrow")
        };
        json!({
            "src": link(s.path),
            "sizes": sizes,
            "type": "image/webp",
            "form_factor": form_factor,
            "label": format!("FERRO — {}", t.tagline),
        })
    });
    json!({
        // The same app in the three languages.
        "id": link("/"),
        "name": "FERRO",
        "short_name": "FERRO",
        "description": t.footer_about,
        "lang": lang.code(),
        "dir": "ltr",
        "start_url": Route::new(lang, Page::Home).href(),
        "scope": link("/"),
        "display": "standalone",
        "theme_color": INK,
        "background_color": INK,
        "categories": ["developer", "productivity", "utilities"],
        "icons": icons,
        "screenshots": screenshots.collect::<Vec<_>>(),
        "shortcuts": shortcuts.collect::<Vec<_>>(),
    })
    .to_string()
}

/// The tags of the installable app in the `<head>` of a page. The page's policy allows
/// the inline script by its hash.
pub fn head(lang: Lang) -> String {
    let manifest = link(&format!("/{}/manifest.webmanifest", lang.code()));
    let register = register_script(&link("/sw.js"));
    format!(
        r#"<meta name="viewport" content="width=device-width, initial-scale=1, viewport-fit=cover"/><link rel="manifest" href="{manifest}"/><meta name="theme-color" content="{INK}"/><meta name="mobile-web-app-capable" content="yes"/><meta name="apple-mobile-web-app-capable" content="yes"/><meta name="apple-mobile-web-app-title" content="FERRO"/><script>{register}</script>"#
    )
}

/// What is on the device from the first visit: the home page and the offline page of each
/// language, the browser bundle and the icons. The other pages are kept when they are
/// opened, and so is the demo (a large file).
fn precache(site: &Site) -> Vec<String> {
    let mut urls = Vec::new();
    // A static host serves a page at the root; the server, a redirection, which a worker
    // cannot keep.
    if !site.live {
        urls.push(link("/"));
    }
    for lang in Lang::ALL {
        urls.push(Route::new(lang, Page::Home).href());
        urls.push(Route::new(lang, Page::Offline).href());
        urls.push(link(&format!("/{}/manifest.webmanifest", lang.code())));
    }
    if let Some((js, wasm)) = &site.pkg {
        urls.extend([link(js), link(wasm)]);
    }
    urls.push(link("/icons/favicon.svg"));
    urls.extend(ICONS.iter().map(|(src, ..)| link(src)));
    urls
}

/// `/sw.js`. Its cache is named after a hash of `contents`, everything the site publishes:
/// a new deployment installs a new worker, which replaces the old cache.
pub fn worker<B: AsRef<[u8]>>(site: &Site, contents: &[B]) -> String {
    let json = |value: &[String]| serde_json::to_string(value).expect("a list of texts");
    let quoted = |value: &str| serde_json::to_string(value).expect("a text");
    let script = include_str!("worker.js");
    let version = version(
        contents
            .iter()
            .map(AsRef::as_ref)
            .chain([script.as_bytes()]),
    );
    script
        .replace("__PREFIX__", &quoted(CACHE_PREFIX))
        .replace("__VERSION__", &quoted(&version))
        .replace("__LANGS__", &json(&Lang::ALL.map(|l| l.code().to_owned())))
        .replace("__PRECACHE__", &json(&precache(site)))
        .replace(
            "__NETWORK_ONLY__",
            &json(&["/dl/", "/api/", "/install.sh"].map(link)),
        )
}
