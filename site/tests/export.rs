//! The static export, behind the base path of GitHub Pages (`/FERRO`). In its own
//! test binary: the base path is set once per process.

use ferro_site::routes::Lang;
use ferro_site::server::export::export;

#[tokio::test]
async fn the_site_exports_to_static_files_behind_a_base_path() {
    let out = std::env::temp_dir().join(format!("ferro-site-export-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&out);
    let files = export(&out, "/FERRO", None).await.unwrap();
    assert!(files >= 25, "{files} files");

    let read = |path: &str| {
        std::fs::read_to_string(out.join(path)).unwrap_or_else(|e| panic!("{path}: {e}"))
    };
    for lang in Lang::ALL {
        let code = lang.code();
        let home = read(&format!("{code}/index.html"));
        assert!(home.contains(&format!(
            r#"<link rel="canonical" href="https://maxlestage.github.io/FERRO/{code}/"/>"#
        )));
        assert!(
            home.contains(&format!(r#"href="/FERRO/{code}/legal/""#)),
            "{code}"
        );
        assert!(home.contains(&format!(r#"href="/FERRO/{code}/manifest.webmanifest""#)));
        assert!(home.contains(r#"data-base="/FERRO""#));
        // No link leaves the base path.
        for attribute in ["href=\"/", "src=\"/"] {
            for (at, _) in home.match_indices(attribute) {
                let rest = &home[at + attribute.len() - 1..];
                assert!(
                    rest.starts_with("/FERRO/"),
                    "{code}: {}",
                    &rest[..40.min(rest.len())]
                );
            }
        }
        // Apostrophes are escaped in HTML.
        let escaped = |text: &str| text.replace('\'', "&#x27;");
        assert!(
            read(&format!("{code}/legal/index.html")).contains(&escaped(lang.texts().legal_title))
        );
        assert!(read(&format!("{code}/404/index.html")).contains(&escaped(lang.texts().nf_title)));
        let demo = read(&format!("{code}/demo/index.html"));
        assert!(demo.contains(r#"id="ferro-playground""#), "{code}");
        // Once built, the bundle of the demo is behind the base path too.
        assert!(!demo.contains("\"/play/"), "{code}");
        let manifest = read(&format!("{code}/manifest.webmanifest"));
        assert!(
            manifest.contains(&format!(r#""start_url":"/FERRO/{code}/""#)),
            "{manifest}"
        );
        assert!(manifest.contains(r#""/FERRO/icons/icon-192.png""#));
        assert!(manifest.contains(r#""id":"/FERRO/""#), "{manifest}");
        assert!(manifest.contains(r#""scope":"/FERRO/""#), "{manifest}");
        assert!(read(&format!("{code}/offline/index.html")).contains(r#"data-base="/FERRO""#));
        assert!(out.join(format!("screens/{code}-wide.webp")).is_file());
        // One viewport, that of the page.
        assert_eq!(home.matches(r#"name="viewport""#).count(), 1, "{code}");
        assert!(home.contains("viewport-fit=cover"), "{code}");
        assert!(home.contains(r#"serviceWorker.register("/FERRO/sw.js")"#));
    }
    // The root and the unknown addresses pick the language in the browser.
    for (file, target) in [("index.html", ""), ("404.html", "404/")] {
        let html = read(file);
        assert!(
            html.contains(&format!(r#"data-pick-language="{target}""#)),
            "{file}"
        );
        assert!(html.contains(r#"href="/FERRO/fr/"#), "{file}");
    }
    let worker = read("sw.js");
    for url in ["", "fr/", "fr/offline/", "icons/icon-192.png"] {
        assert!(worker.contains(&format!(r#""/FERRO/{url}""#)), "{url}");
    }
    assert!(!worker.contains("__"), "every value is filled in");
    assert!(read("sitemap.xml").contains("https://maxlestage.github.io/FERRO/es/legal/"));
    assert!(read("robots.txt").contains("https://maxlestage.github.io/FERRO/sitemap.xml"));
    assert!(out.join("icons/social.png").is_file());
    assert!(out.join("icons/favicon.svg").is_file());
    assert!(out.join(".nojekyll").is_file());
    let _ = std::fs::remove_dir_all(&out);
}
