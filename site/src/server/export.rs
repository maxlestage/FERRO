//! `ferro-site export <dir>`: the whole site as static files, for GitHub Pages or any
//! static host. Every page comes from the server itself, through Paquets' in-memory
//! test client (`app.test()`), so both are identical.
//!
//! What a static host cannot do is replaced: `/` and `404.html` pick the language in
//! the browser instead of a redirection by `Accept-Language`.

use std::io;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use super::{Site, app, art, pwa, site_dir};
use crate::i18n::Lang;
use crate::routes::{Page as PageKind, Route, base, set_base};
use crate::views;

/// The address used for canonical and Open Graph URLs when `SITE_URL` is not set.
fn default_site_url(base: &str) -> String {
    if base.is_empty() {
        "http://localhost:3000".to_owned()
    } else {
        format!("https://maxlestage.github.io{base}")
    }
}

/// Writes the site into `out`, links behind `base` (`""` or `/FERRO`), absolute URLs
/// (canonical, sitemap, Open Graph) on `site_url`. Returns the number of files written.
pub async fn export(out: &Path, base_path: &str, site_url: Option<String>) -> io::Result<usize> {
    set_base(base_path);
    let base = base();
    let out = std::path::absolute(out)?;
    // Paquets finds `pkg/` (the browser bundle) in the current directory.
    let dir = std::path::absolute(site_dir())?;
    std::env::set_current_dir(&dir)?;
    if !dir.join("pkg").is_dir() {
        eprintln!("warning: pkg/ is missing: the pages will not be animated (see README.md)");
    }
    if !dir.join("play").is_dir() {
        eprintln!("warning: play/ is missing: the demo will not start (see README.md)");
    }
    let site_url = site_url
        .filter(|u| !u.trim().is_empty())
        .unwrap_or_else(|| default_site_url(base));
    let site = Arc::new(Site::new(false, Some(site_url)));
    let mut app = app(site.clone());
    // Static files have no server to protect, and the export asks for every page at
    // once (the rate limit would stop it).
    app.security(None);
    let client = app.test().await;

    let mut written = 0;
    // What the service worker counts in its version: every file but the downloads.
    let mut contents: Vec<Vec<u8>> = Vec::new();
    let mut write = |path: &str, bytes: &[u8]| -> io::Result<()> {
        let file = out.join(path.trim_start_matches('/'));
        if let Some(parent) = file.parent() {
            std::fs::create_dir_all(parent)?;
        }
        std::fs::write(file, bytes)?;
        written += 1;
        if !path.starts_with("dl/") {
            contents.push(bytes.to_vec());
        }
        Ok(())
    };
    let get = |path: String, expected: u16| {
        let client = &client;
        async move {
            let res = client.get(&path).await;
            if res.status().as_u16() != expected {
                return Err(io::Error::other(format!(
                    "GET {path}: {} instead of {expected}",
                    res.status()
                )));
            }
            Ok(res.text())
        }
    };

    for route in Route::all() {
        let html = get(route.path(), 200).await?;
        write(
            &format!("{}index.html", route.path()),
            with_base(&html, base).as_bytes(),
        )?;
    }
    // The root and the unknown addresses: the page picks the language itself, then
    // shows the "not found" page of that language.
    let origin = site.site_url.clone().unwrap_or_default();
    for (file, target) in [("index.html", ""), ("404.html", "404/")] {
        let html = views::pages::language_picker(&origin, target).render();
        write(file, with_base(&html, base).as_bytes())?;
    }
    // The offline page is not in the sitemap: the service worker shows it.
    for lang in Lang::ALL {
        let page = Route::new(lang, PageKind::Offline).path();
        let html = get(page.clone(), 200).await?;
        write(
            &format!("{page}index.html"),
            with_base(&html, base).as_bytes(),
        )?;
        let missing = get(format!("/{}/404/", lang.code()), 404).await?;
        write(
            &format!("/{}/404/index.html", lang.code()),
            with_base(&missing, base).as_bytes(),
        )?;
    }
    // The installable app: a manifest per language, and its pictures.
    let mut manifests = vec!["/manifest.webmanifest".to_owned()];
    manifests.extend(Lang::ALL.map(|l| format!("/{}/manifest.webmanifest", l.code())));
    for file in manifests {
        let body = get(file.clone(), 200).await?;
        write(&file, body.as_bytes())?;
    }
    for screen in &pwa::SCREENS {
        write(screen.path, screen.bytes)?;
    }
    for image in &art::IMAGES {
        write(image.path, image.bytes())?;
    }
    for file in ["/sitemap.xml", "/robots.txt", "/install.sh"] {
        let body = get(file.to_owned(), 200).await?;
        write(file, body.as_bytes())?;
    }
    for folder in ["pkg", "play", "dl"] {
        let root = dir.join(folder);
        for file in files(&root) {
            let relative = file.strip_prefix(&root).map_err(io::Error::other)?;
            let url = format!("{folder}/{}", relative.to_string_lossy().replace('\\', "/"));
            // wasm-bindgen's own files, not needed to run the bundles.
            if url.ends_with(".gitignore") || url.ends_with("package.json") {
                continue;
            }
            write(&url, &std::fs::read(&file)?)?;
        }
    }
    // Last, the service worker: its version is a hash of all the rest.
    let worker = pwa::worker(&site, &contents);
    let file = out.join("sw.js");
    std::fs::write(file, worker)?;
    written += 1;
    // Files are served as they are: no Jekyll processing on GitHub Pages.
    std::fs::write(out.join(".nojekyll"), b"")?;
    Ok(written + 1)
}

/// The published page: the addresses that Paquets writes itself (the islands loader) do
/// not know the base path and get it here; the links of the site already have it. The
/// default viewport of Paquets goes: the page has its own (`pwa::head`).
pub fn with_base(html: &str, base: &str) -> String {
    html.replace(DEFAULT_VIEWPORT, "")
        .replace("\"/pkg/", &format!("\"{base}/pkg/"))
}

const DEFAULT_VIEWPORT: &str =
    r#"<meta name="viewport" content="width=device-width, initial-scale=1"/>"#;

/// Every file under `dir`, recursively.
fn files(dir: &Path) -> Vec<PathBuf> {
    let mut found = Vec::new();
    let Ok(entries) = std::fs::read_dir(dir) else {
        return found;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            found.extend(files(&path));
        } else {
            found.push(path);
        }
    }
    found.sort();
    found
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn prefixes_what_paquets_writes() {
        let html = r#"<link rel="modulepreload" href="/pkg/a.js"/><script type="module">import init from "/pkg/a.js";init({module_or_path:"/pkg/a_bg.wasm"});</script>"#;
        let out = with_base(html, "/FERRO");
        assert_eq!(out.matches("\"/FERRO/pkg/").count(), 3);
        assert_eq!(with_base(html, ""), html);
        assert_eq!(
            default_site_url("/FERRO"),
            "https://maxlestage.github.io/FERRO"
        );
    }
}
