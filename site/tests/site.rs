//! The whole site through Paquets' in-memory test client: every page of every
//! language, the redirections, the sitemap, the images and the installable app.

use std::sync::Arc;

use ferro_site::data::{COMMANDS, FORMULA, SAME_AUTHOR};
use ferro_site::routes::{Lang, Page, Route};
use ferro_site::server::{Site, app};
use paquets::securite::headers::ContentSecurityPolicy;
use paquets::test::TestClient;

/// A text as it is written in HTML: apostrophes are escaped.
/// Text as the page writes it inside an attribute.
fn html_escape(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('"', "&quot;")
        .replace('\'', "&#x27;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

fn escaped(text: &str) -> String {
    text.replace('\'', "&#x27;")
}

async fn client() -> TestClient {
    let mut app = app(Arc::new(Site::new(true, None)));
    // The tests ask for more pages per second than a visitor.
    app.security(None);
    app.test().await
}

#[tokio::test]
async fn every_page_renders_in_every_language() {
    let client = client().await;
    let routes = Route::all();
    assert_eq!(routes.len(), 15);
    for route in routes {
        let path = route.path();
        let res = client.get(&path).header("host", "example.com").await;
        assert_eq!(res.status(), 200, "{path}");
        let html = res.text();
        let code = route.lang.code();
        let t = route.lang.texts();
        assert!(
            html.starts_with(&format!("<!DOCTYPE html><html lang=\"{code}\">")),
            "{path}"
        );
        assert!(
            html.contains(&format!(
                r#"<link rel="canonical" href="http://example.com{path}"/>"#
            )),
            "{path}"
        );
        for lang in Lang::ALL {
            let alternate = route.with_lang(lang).path();
            assert!(
                html.contains(&format!(
                    r#"hreflang="{}" href="http://example.com{alternate}""#,
                    lang.code()
                )),
                "{path}: {alternate}"
            );
        }
        // Every page has an island (the menu button), so the browser bundle starts
        // the page motion everywhere.
        assert!(
            html.contains(r#"<active-island data-island="burger""#),
            "{path}"
        );
        // The demo is an application that fills the screen: it has no footer.
        if route.page == Page::Demo {
            assert!(html.contains("site--app"), "{path}");
            assert!(!html.contains("class=\"footer\""), "{path}");
        } else {
            assert!(html.contains("class=\"footer\""), "{path}");
            assert!(html.contains(&escaped(t.footer_disclaimer)), "{path}");
            the_footer_is_complete(&html, route.lang, &path);
        }
        assert!(
            html.contains(&format!(r#"href="/{code}/manifest.webmanifest""#)),
            "{path}"
        );
        // Nothing comes from another site: no font, no script, no tracker.
        for foreign in [
            "<script src=\"http",
            "fonts.googleapis",
            "<link rel=\"stylesheet\"",
        ] {
            assert!(!html.contains(foreign), "{path}: {foreign}");
        }
        // The page's own policy allows each inline style and script it wrote.
        let csp = res
            .header("content-security-policy")
            .unwrap_or_default()
            .to_owned();
        // (The JSON-LD block is data: browsers do not run it.)
        let code_only = match html.split_once(r#"<script type="application/ld+json">"#) {
            Some((before, rest)) => {
                let after = rest.split_once("</script>").map_or("", |(_, after)| after);
                format!("{before}{after}")
            }
            None => html.clone(),
        };
        for hash in ContentSecurityPolicy::hashes_for_inline_styles(&html)
            .into_iter()
            .chain(ContentSecurityPolicy::hashes_for_inline_scripts(&code_only))
        {
            assert!(csp.contains(&hash), "{path}: {hash} missing from {csp}");
        }
    }
}

/// What the footer says and links, on every page that has one.
fn the_footer_is_complete(html: &str, lang: Lang, path: &str) {
    let (rights, signature, top) = match lang {
        Lang::En => (
            "All rights reserved.",
            "Designed and developed by",
            "Back to top",
        ),
        Lang::Fr => (
            "Tous droits réservés.",
            "Conçu et développé par",
            "Retour en haut de la page",
        ),
        Lang::Es => (
            "Todos los derechos reservados.",
            "Diseñado y desarrollado por",
            "Volver arriba",
        ),
    };
    let footer = html.split_once(r#"<footer class="footer""#).expect(path).1;
    let t = lang.texts();
    for text in [
        format!("© 2026 Maxime Nathan Lestage. {rights}"),
        format!("{signature} Maxime Nathan Lestage"),
        format!(r##"href="#top" aria-label="{top}""##),
        format!("<span>{}</span>", escaped(t.footer_install)),
    ] {
        assert_eq!(footer.matches(&text).count(), 1, "{path}: {text}");
    }
    for (device, how) in t.footer_install_how {
        assert!(footer.contains(device), "{path}: {device}");
        assert!(footer.contains(&escaped(how)), "{path}: {how}");
    }
    for (name, href) in SAME_AUTHOR {
        assert!(
            footer.contains(&format!(r#"href="{href}""#)),
            "{path}: {name}"
        );
    }
    let code = lang.code();
    for link in ["legal/", "legal/#licence", "legal/#privacy"] {
        let href = format!(r#"href="/{code}/{link}""#);
        assert!(footer.contains(&href), "{path}: {href}");
    }
    // The same page in each language.
    for l in Lang::ALL {
        let page = path.replacen(code, l.code(), 1);
        assert!(
            footer.contains(&format!(r#"href="{page}""#)),
            "{path}: {page}"
        );
    }
}

/// Every link of the footer to a paragraph leads to one that exists.
#[tokio::test]
async fn the_anchors_of_the_footer_exist() {
    let client = client().await;
    for lang in Lang::ALL {
        let code = lang.code();
        let home = client.get(&format!("/{code}/")).await.text();
        let legal = client.get(&format!("/{code}/legal/")).await.text();
        let footer = legal.split_once(r#"<footer class="footer""#).unwrap().1;
        let mut anchors = 0;
        for (prefix, page) in [
            (format!("href=\"/{code}/#"), &home),
            (format!("href=\"/{code}/legal/#"), &legal),
        ] {
            for rest in footer.split(&prefix).skip(1) {
                let id = rest.split('"').next().unwrap();
                assert!(page.contains(&format!(r#"id="{id}""#)), "{code}: #{id}");
                anchors += 1;
            }
        }
        assert!(anchors > 20, "{code}: {anchors}");
    }
}

#[tokio::test]
async fn the_home_page_presents_the_whole_project() {
    let client = client().await;
    for lang in Lang::ALL {
        let t = lang.texts();
        let html = client.get(&format!("/{}/", lang.code())).await.text();
        assert!(html.contains("<title>FERRO"), "{lang:?}");
        for id in ferro_site::data::SECTIONS {
            assert!(html.contains(&format!(r#"id="{id}""#)), "{lang:?}: #{id}");
        }
        for text in [t.tagline, t.vision.title, t.get.cta, t.status] {
            assert!(html.contains(&escaped(text)), "{lang:?}: {text}");
        }
        for command in &COMMANDS {
            assert!(
                html.contains(&format!("ferro {}", command.name)),
                "{lang:?}: {}",
                command.name
            );
        }
        // Versions per directory: the session, the file, the commands, the note.
        for text in [t.versions.title, t.versions.lead, t.versions_note] {
            assert!(html.contains(&escaped(text)), "{lang:?}: {text}");
        }
        for text in [
            "ferro use go@1.26",
            "go1.26.3",
            "~/code/api/ferro.toml",
            "ferro exec -- go build",
        ] {
            assert!(html.contains(text), "{lang:?}: {text}");
        }
        // Linked from the menu.
        assert!(html.contains("#versions\""), "{lang:?}");
        // The two islands of the page, rendered on the server too.
        assert!(html.contains(r#"data-island="console""#), "{lang:?}");
        assert!(html.contains(r#"data-island="explorer""#), "{lang:?}");
        assert!(html.contains("3 packages installed successfully."));
        assert!(html.contains("application/ld+json"), "{lang:?}");
    }
}

#[tokio::test]
async fn the_demo_page_hosts_the_egui_canvas() {
    let client = client().await;
    for lang in Lang::ALL {
        let t = lang.texts();
        let code = lang.code();
        let html = client.get(&format!("/{code}/demo/")).await.text();
        assert!(html.contains(r#"id="ferro-playground""#), "{code}");
        // What the page says while the bundle loads, and without WebGL.
        for text in [t.demo.title, t.demo_loading, t.demo_failed] {
            assert!(html.contains(&escaped(text)), "{code}: {text}");
        }
        // The home page leads to it: the hero, the section, the menu, the footer.
        let home = client.get(&format!("/{code}/")).await.text();
        assert!(
            home.matches(&format!(r#"href="/{code}/demo/""#)).count() >= 4,
            "{code}"
        );
        assert!(home.contains(&escaped(t.demo_cta)), "{code}");
    }
}

#[tokio::test]
async fn the_intro_plays_once_per_visit() {
    let client = client().await;
    let first = client.get("/en/").await;
    assert!(
        first
            .header("set-cookie")
            .is_some_and(|c| c.starts_with("ferro-intro=1")),
    );
    assert!(first.text().contains("class=\"loader\""));
    let next = client.get("/en/").header("cookie", "ferro-intro=1").await;
    assert!(next.header("set-cookie").is_none());
    assert!(!next.text().contains("class=\"loader\""));
    // Only the home page has it.
    assert!(
        !client
            .get("/en/legal/")
            .await
            .text()
            .contains("class=\"loader\"")
    );
}

#[tokio::test]
async fn the_root_goes_to_the_language_of_the_browser() {
    let client = client().await;
    for (header, lang) in [
        ("fr-FR,fr;q=0.9,en;q=0.8", "fr"),
        ("es", "es"),
        ("de-DE,de;q=0.9", "en"),
        ("", "en"),
    ] {
        let res = client.get("/").header("accept-language", header).await;
        assert_eq!(res.status(), 302, "{header}");
        assert_eq!(res.header("location"), Some(format!("/{lang}/").as_str()));
    }
    // Without the final slash, a page moves to its address.
    let res = client.get("/fr/legal").await;
    assert_eq!(res.status(), 301);
    assert_eq!(res.header("location"), Some("/fr/legal/"));
}

#[tokio::test]
async fn unknown_addresses_are_not_found_in_their_language() {
    let client = client().await;
    for (path, lang) in [
        ("/fr/nope/", Lang::Fr),
        ("/es/a/b", Lang::Es),
        ("/nope", Lang::En),
    ] {
        let res = client.get(path).await;
        assert_eq!(res.status(), 404, "{path}");
        let html = res.text();
        assert!(html.contains(&escaped(lang.texts().nf_title)), "{path}");
        assert!(html.contains(r#"content="noindex"#), "{path}");
    }
}

#[tokio::test]
async fn the_installation_script_downloads_from_the_site_itself() {
    let client = client().await;
    let script = client
        .get("/install.sh")
        .header("host", "example.com")
        .await
        .text();
    assert!(script.starts_with("#!/bin/sh"), "{script}");
    // The binaries of the site that serves the script, checked before use.
    assert!(script.contains(r#"base="${FERRO_DOWNLOAD_URL:-http://example.com/dl}""#));
    assert!(!script.contains("herokuapp.com"));
    assert!(script.contains("expected SHA-256"));
    // The home page gives the command, in every language.
    for lang in Lang::ALL {
        let html = client.get(&format!("/{}/", lang.code())).await.text();
        assert!(html.contains("/install.sh | sh"), "{}", lang.code());
        assert!(!html.contains("cargo install"), "{}", lang.code());
    }
}

#[tokio::test]
async fn installing_ferro_is_obvious_and_uses_the_site_itself() {
    let client = client().await;
    for lang in Lang::ALL {
        let code = lang.code();
        let t = lang.texts();
        let install = Route::new(lang, Page::Install).path();
        // Every page: the button of the navigation, and the menu of small screens.
        for path in [
            format!("/{code}/"),
            format!("/{code}/demo/"),
            install.clone(),
        ] {
            let html = client.get(&path).header("host", "example.com").await.text();
            assert!(
                html.contains(&format!(
                    r#"class="btn btn--fire btn--sm nav__install" href="{install}""#
                )),
                "{path}"
            );
            assert!(html.contains("menu__link--install"), "{path}");
        }
        // The first screen: the main button, and the command of this very site,
        // ready to copy.
        let home = client
            .get(&format!("/{code}/"))
            .header("host", "example.com")
            .await
            .text();
        let start = home
            .find(r#"<section class="hero""#)
            .expect("the first screen");
        let end = home
            .find(r#"class="hero__scroll""#)
            .expect("the end of the first screen");
        let hero = &home[start..end];
        assert!(
            hero.contains(&format!(r#"class="btn btn--fire" href="{install}""#)),
            "{code}"
        );
        assert!(hero.contains(t.get.cta), "{code}");
        assert!(
            hero.contains(r#"data-copy="curl -fsSL http://example.com/install.sh | sh""#),
            "{code}"
        );
        // Its page: the three steps from this site, the binaries of this site, and
        // the other address of the same script.
        let page = client
            .get(&install)
            .header("host", "example.com")
            .await
            .text();
        assert!(page.contains(&format!(">{}</h1>", t.get.title)), "{code}");
        assert!(
            page.contains("curl -fsSL http://example.com/install.sh | sh"),
            "{code}"
        );
        for asset in [
            "macos-aarch64",
            "macos-x86_64",
            "linux-x86_64",
            "linux-aarch64",
        ] {
            let archive = format!("http://example.com/dl/ferro-{asset}.tar.gz");
            assert!(
                page.contains(&format!(r#"href="{archive}""#)),
                "{code} {asset}"
            );
            assert!(
                page.contains(&format!(r#"href="{archive}.sha256""#)),
                "{code} {asset}"
            );
        }
        assert!(
            page.contains("curl -fsSL https://maxlestage.github.io/FERRO/install.sh | sh"),
            "{code}"
        );
        assert!(!page.contains("cargo install"), "{code}");
    }
}

/// In French a space comes before `;`, `:`, `!` and `?`: a no-break one, or the sign goes
/// alone to the next line.
#[test]
fn french_punctuation_stays_with_its_word() {
    let source = include_str!("../src/i18n.rs");
    let french = source.split("pub const FR: Texts").nth(1).unwrap();
    let french = french.split("pub const ES: Texts").next().unwrap();
    for line in french.lines().filter(|l| l.trim_start().starts_with('"')) {
        for sign in [
            " ; ", " : ", " ! ", " ? ", " !\"", " ?\"", " :\"", " »", "« ",
        ] {
            assert!(!line.contains(sign), "{sign:?}: {line}");
        }
    }
}

#[tokio::test]
async fn the_guide_covers_every_task_with_its_commands() {
    let client = client().await;
    for lang in Lang::ALL {
        let code = lang.code();
        let t = lang.texts();
        let path = Route::new(lang, Page::Guide).path();
        let page = client.get(&path).header("host", "example.com").await.text();
        assert!(page.contains(&format!(">{}</h1>", t.guide.title)), "{code}");
        for ((title, _), (id, commands)) in t.guide.sections.iter().zip(ferro_site::data::GUIDE) {
            assert!(page.contains(&format!(r##"href="#{id}""##)), "{code} {id}");
            assert!(page.contains(&format!(r#"id="{id}""#)), "{code} {id}");
            assert!(page.contains(&escaped(title)), "{code} {title}");
            for command in commands {
                assert!(
                    page.contains(&format!("data-copy=\"{}\"", html_escape(command))),
                    "{code} {command}"
                );
            }
        }
        // Linked from the navigation of every page.
        let home = client.get(&format!("/{code}/")).await.text();
        assert!(home.contains(&format!(r#"href="{path}""#)), "{code}");
    }
}

#[tokio::test]
async fn the_site_links_to_no_github_repository() {
    let client = client().await;
    for route in Route::all() {
        let html = client
            .get(&route.path())
            .header("host", "example.com")
            .await
            .text();
        assert!(!html.contains("github.com/maxlestage"), "{}", route.path());
        assert!(!html.contains("nav__github"), "{}", route.path());
    }
}

#[tokio::test]
async fn search_engines_get_a_sitemap() {
    let client = client().await;
    let xml = client
        .get("/sitemap.xml")
        .header("host", "example.com")
        .await
        .text();
    for route in Route::all() {
        assert!(
            xml.contains(&format!("<loc>http://example.com{}</loc>", route.path())),
            "{}",
            route.path()
        );
    }
    assert!(!xml.contains(&Route::new(Lang::En, Page::NotFound).path()));
    let robots = client
        .get("/robots.txt")
        .header("host", "example.com")
        .await
        .text();
    assert!(robots.contains("Sitemap: http://example.com/sitemap.xml"));
}

#[tokio::test]
async fn the_app_is_installable() {
    let client = client().await;
    for lang in Lang::ALL {
        let code = lang.code();
        let res = client.get(&format!("/{code}/manifest.webmanifest")).await;
        assert_eq!(res.status(), 200);
        let json = res.text();
        assert!(json.contains(r#""name":"FERRO""#), "{json}");
        assert!(
            json.contains(&format!(r#""start_url":"/{code}/""#)),
            "{json}"
        );
        assert!(json.contains("/icons/icon-maskable-512.png"), "{json}");
        // One app for the three languages, in the folder of the site.
        assert!(json.contains(r#""id":"/""#), "{json}");
        assert!(json.contains(r#""scope":"/""#), "{json}");
        assert!(json.contains(&format!(r#""lang":"{code}""#)), "{json}");
        for page in ["install", "guide", "demo"] {
            assert!(
                json.contains(&format!(r#""url":"/{code}/{page}/""#)),
                "{json}"
            );
        }
        for form in ["narrow", "wide"] {
            let picture = format!("/screens/{code}-{form}.webp");
            assert!(json.contains(&picture), "{json}");
            let res = client.get(&picture).await;
            assert_eq!(res.header("content-type"), Some("image/webp"));
            assert!(res.bytes().len() < 300_000, "{picture}");
        }
        // The offline page, in its language, out of search engines and of the sitemap.
        let res = client.get(&format!("/{code}/offline/")).await;
        assert_eq!(res.status(), 200);
        let html = res.text();
        let t = lang.texts();
        for text in [t.offline_title, t.offline_text, t.offline_retry] {
            assert!(html.contains(&escaped(text)), "{code}: {text}");
        }
        assert!(html.contains(r#"content="noindex"#), "{code}");
        the_footer_is_complete(&html, lang, &format!("/{code}/offline/"));
    }
    assert_eq!(client.get("/de/manifest.webmanifest").await.status(), 404);
    let worker = client.get("/sw.js").await;
    assert_eq!(worker.status(), 200);
    let script = worker.text();
    assert!(script.contains("/icons/icon-192.png"));
    // The caches of the other sites of the same origin are left alone.
    assert!(script.contains(r#"const PREFIX = "ferro-";"#), "{script}");
    assert!(script.contains("name.startsWith(PREFIX) && name !== CACHE"));
    for lang in Lang::ALL {
        assert!(script.contains(&format!(r#""/{}/offline/""#, lang.code())));
    }
    for image in [
        "/icons/icon-192.png",
        "/icons/icon-512.png",
        "/icons/icon-maskable-512.png",
        "/icons/apple-touch-icon.png",
        "/icons/social.png",
    ] {
        let res = client.get(image).await;
        assert_eq!(res.status(), 200, "{image}");
        assert_eq!(res.header("content-type"), Some("image/png"), "{image}");
        assert!(res.bytes().starts_with(b"\x89PNG"), "{image}");
    }
    let favicon = client.get("/icons/favicon.svg").await;
    assert_eq!(favicon.header("content-type"), Some("image/svg+xml"));
}

/// Only the legal notice names GitHub, which serves the site and must be named there.
#[tokio::test]
async fn no_page_sends_to_github() {
    let client = client().await;
    for route in Route::all() {
        let path = route.path();
        let page = client.get(&path).header("host", "example.com").await;
        let html = page.text().replace("maxlestage.github.io", "");
        assert!(!html.contains("github.com"), "{path}");
        let named = html.to_lowercase().contains("github");
        assert_eq!(named, route.page == Page::Legal, "{path}");
    }
}

#[tokio::test]
async fn the_formula_shown_is_the_one_of_the_registry() {
    let client = client().await;
    let page = client.get("/fr/").header("host", "example.com").await;
    let html = page.text();
    let mut digests = FORMULA.iter().filter(|(key, _)| *key == "sha256");
    let (_, digest) = digests.next().unwrap();
    assert!(html.contains(&format!(">{}<", &digest[1..17])));
    assert!(digests.next().is_none(), "one binary is shown");
}
