//! The server: a `paquets::App` with the pages in three languages, the images drawn
//! from the logo, the sitemap and the installable app (PWA). The browser bundle comes
//! from `pkg/` (found by Paquets in the current directory), and the interactive demo
//! (egui) from `play/`.

pub mod art;
pub mod downloads;
pub mod export;
pub mod pwa;

use std::io;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use paquets::prelude::*;

use crate::i18n::{Lang, pick_lang};
use crate::routes::{self, Page as PageKind, Route, base, link};
use crate::views::{self, Ctx};

pub struct Site {
    /// The public address, with the base path (`SITE_URL`); `None`: taken from each
    /// request.
    pub site_url: Option<String>,
    /// The running server; `false` for the static export.
    pub live: bool,
    /// The bundle of the interactive demo (`play/`): its module and its binary, with
    /// their version. `None` until it is built.
    pub play: Option<(String, String)>,
    /// The bundle of the pages (`pkg/`), at the addresses Paquets writes in them.
    pub pkg: Option<(String, String)>,
}

/// `{dir}/{name}.js` and its binary, as written by `wasm-bindgen --target web`.
fn find_bundle(dir: &str, name: &str) -> Option<(String, String)> {
    let folder = Path::new(dir);
    let js = std::fs::read(folder.join(format!("{name}.js"))).ok()?;
    let wasm = std::fs::read(folder.join(format!("{name}_bg.wasm"))).ok()?;
    let v = paquets::active::pwa::version([js, wasm]);
    Some((
        format!("/{dir}/{name}.js?v={v}"),
        format!("/{dir}/{name}_bg.wasm?v={v}"),
    ))
}

/// The `site/` folder: `SITE_DIR` when it has the crate, else the current directory.
pub fn site_dir() -> PathBuf {
    match std::env::var_os("SITE_DIR").map(PathBuf::from) {
        Some(dir) if dir.is_dir() => dir,
        _ => PathBuf::from("."),
    }
}

impl Site {
    /// Call [`routes::set_base`] before.
    pub fn new(live: bool, site_url: Option<String>) -> Site {
        Site {
            site_url: site_url
                .map(|u| u.trim().trim_end_matches('/').to_owned())
                .filter(|u| !u.is_empty())
                .map(|u| {
                    if u.ends_with(base()) {
                        u
                    } else {
                        format!("{u}{}", base())
                    }
                }),
            live,
            play: find_bundle("play", "ferro_playground"),
            pkg: find_bundle("pkg", "ferro_site"),
        }
    }

    /// The public address of the site, with the base path.
    fn origin(&self, req: &Request) -> String {
        if let Some(url) = &self.site_url {
            return url.clone();
        }
        let header = |name: &str| {
            req.header(name)
                .map(|v| v.split(',').next().unwrap_or("").trim().to_owned())
        };
        let host = header("x-forwarded-host")
            .or_else(|| header("host"))
            .unwrap_or_else(|| "localhost".into());
        if host.is_empty()
            || !host
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | ':'))
        {
            return format!("http://localhost{}", base());
        }
        let proto = if header("x-forwarded-proto").as_deref() == Some("https") {
            "https"
        } else {
            "http"
        };
        format!("{proto}://{host}{}", base())
    }
}

/// The installation script (`scripts/install.sh`), and the address of the binaries
/// it downloads by default.
const INSTALL_SCRIPT: &str = include_str!("../../../scripts/install.sh");
const INSTALL_ORIGIN: &str = "https://maxlestage.github.io/FERRO";

/// `/install.sh`: the script, downloading from this very site (`/dl`).
fn install_script(site: &Site, req: &Request) -> Response {
    Response::new()
        .header("content-type", "text/plain; charset=utf-8")
        .header("cache-control", "no-cache")
        .send(INSTALL_SCRIPT.replace(INSTALL_ORIGIN, &site.origin(req)))
}

/// `/`: the home page of the preferred language of the browser.
fn root(req: &Request) -> Response {
    let lang = pick_lang(req.header("accept-language").unwrap_or(""));
    Redirect::to(link(&format!("/{}/", lang.code())))
        .into_response()
        .header("vary", "Accept-Language")
        .header("cache-control", "no-cache")
}

/// A page of the site: `/{lang}/`, `/{lang}/install/`, `/{lang}/guide/`, `/{lang}/demo/`,
/// `/{lang}/legal/`, `/{lang}/offline/`.
fn page(site: &Site, req: &Request) -> Response {
    let path = req.path();
    let Some(route) = Route::parse(path) else {
        return not_found(site, req);
    };
    if route.page == PageKind::NotFound {
        return not_found(site, req);
    }
    if !path.ends_with('/') {
        let query = req
            .uri()
            .query()
            .map(|q| format!("?{q}"))
            .unwrap_or_default();
        return Redirect::permanent(format!("{}/{query}", link(path))).into_response();
    }
    // The opening animation plays on the first home page of a visit.
    let intro = route.page == PageKind::Home && (!site.live || req.cookie("ferro-intro").is_none());
    let ctx = Ctx {
        route,
        origin: site.origin(req),
        intro,
        play: site.play.clone(),
    };
    let response = views::render(&ctx)
        .into_response()
        .header("cache-control", "no-cache");
    if intro && site.live {
        response.header("set-cookie", "ferro-intro=1; Path=/; SameSite=Lax")
    } else {
        response
    }
}

/// The "not found" page, in the language of the URL or of the browser.
fn not_found(site: &Site, req: &Request) -> Response {
    let lang = Route::parse(req.path()).map_or_else(
        || pick_lang(req.header("accept-language").unwrap_or("")),
        |r| r.lang,
    );
    let ctx = Ctx {
        route: Route::new(lang, PageKind::NotFound),
        origin: site.origin(req),
        intro: false,
        play: None,
    };
    views::pages::not_found(&ctx).into_response()
}

fn sitemap(site: &Site, req: &Request) -> Response {
    let origin = site.origin(req);
    let mut xml = String::from(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<urlset xmlns=\"http://www.sitemaps.org/schemas/sitemap/0.9\" xmlns:xhtml=\"http://www.w3.org/1999/xhtml\">\n",
    );
    for route in Route::all() {
        xml.push_str(&format!("<url><loc>{origin}{}</loc>", route.path()));
        for lang in Lang::ALL {
            xml.push_str(&format!(
                r#"<xhtml:link rel="alternate" hreflang="{}" href="{origin}{}"/>"#,
                lang.code(),
                route.with_lang(lang).path()
            ));
        }
        xml.push_str(&format!(
            r#"<xhtml:link rel="alternate" hreflang="x-default" href="{origin}{}"/></url>"#,
            route.with_lang(Lang::En).path()
        ));
        xml.push('\n');
    }
    xml.push_str("</urlset>\n");
    Response::new()
        .header("content-type", "application/xml; charset=utf-8")
        .send(xml)
}

fn robots(site: &Site, req: &Request) -> Response {
    let origin = site.origin(req);
    Response::new()
        .header("content-type", "text/plain; charset=utf-8")
        .send(format!(
            "User-agent: *\nAllow: /\n\nSitemap: {origin}/sitemap.xml\n"
        ))
}

/// `/{lang}/manifest.webmanifest`: the installable app, in the language of the page.
fn manifest(_: &Site, req: &Request) -> Response {
    match Lang::parse(req.param("lang").unwrap_or("en")) {
        Some(lang) => Response::new()
            .header("content-type", "application/manifest+json")
            .header("cache-control", "no-cache")
            .send(pwa::manifest(lang)),
        None => Response::new().status(404),
    }
}

/// `/sw.js`: its version changes with the style, the texts of the manifests and the
/// bundles (the static export counts every file).
fn worker(site: &Site, _: &Request) -> Response {
    let mut contents = vec![crate::style::css().to_owned()];
    contents.extend(Lang::ALL.map(pwa::manifest));
    for (js, wasm) in [&site.pkg, &site.play].into_iter().flatten() {
        contents.extend([js.clone(), wasm.clone()]);
    }
    Response::new()
        .header("content-type", "text/javascript; charset=utf-8")
        .header("cache-control", "no-cache")
        .send(pwa::worker(site, &contents))
}

/// Routes a handler that only needs the site and the request.
fn route(app: &mut App, path: &str, site: &Arc<Site>, handler: fn(&Site, &Request) -> Response) {
    let site = site.clone();
    app.get(path, move |req: Request| {
        let site = site.clone();
        async move { handler(&site, &req) }
    });
}

/// The application, ready to run or to test.
pub fn app(site: Arc<Site>) -> App {
    let mut app = App::new();
    // Brotli or gzip: the pages carry their own stylesheet.
    app.middleware(middleware::compress());
    // The downloads of FERRO, counted in Nuage DB (`/api/downloads`).
    app.middleware(downloads::count);
    app.model::<downloads::Download>();
    app.get("/api/downloads", downloads::totals);
    app.get("/", |req: Request| async move { root(&req) });
    route(&mut app, "/sitemap.xml", &site, sitemap);
    route(&mut app, "/robots.txt", &site, robots);
    for image in &art::IMAGES {
        app.get(image.path, move |_| async move {
            Response::new()
                .header("content-type", image.content_type)
                .header("cache-control", "public, max-age=604800")
                .send(image.bytes())
        });
    }
    for path in [
        "/:lang",
        "/:lang/install",
        "/:lang/guide",
        "/:lang/demo",
        "/:lang/legal",
        "/:lang/offline",
    ] {
        route(&mut app, path, &site, page);
    }
    // The interactive demo, once its bundle is built.
    if site.play.is_some() {
        app.static_dir("/play", "play");
    }
    // Installation without Cargo: the script, and the binaries of the four
    // platforms once the deployment has put them in `dl/`.
    route(&mut app, "/install.sh", &site, install_script);
    if Path::new("dl").is_dir() {
        app.static_dir("/dl", "dl");
    }
    // Installable on phones and computers, readable offline. Each language has its
    // manifest, so the installed app opens in the language it was installed from.
    for path in ["/manifest.webmanifest", "/:lang/manifest.webmanifest"] {
        route(&mut app, path, &site, manifest);
    }
    route(&mut app, "/sw.js", &site, worker);
    for screen in &pwa::SCREENS {
        app.get(screen.path, move |_| async move {
            Response::new()
                .header("content-type", "image/webp")
                .header("cache-control", "public, max-age=604800")
                .send(screen.bytes)
        });
    }
    let fallback = site.clone();
    app.fallback(move |req: Request| {
        let site = fallback.clone();
        async move { not_found(&site, &req) }
    });
    app
}

/// `cargo run`: the server, on `PORT` or 3000.
pub fn run() -> io::Result<()> {
    routes::set_base(&std::env::var("BASE_PATH").unwrap_or_default());
    // Paquets serves `pkg/` from the current directory.
    let dir = site_dir();
    if dir != Path::new(".") {
        std::env::set_current_dir(&dir)?;
    }
    let site = Arc::new(Site::new(true, std::env::var("SITE_URL").ok()));
    app(site).run()
}
