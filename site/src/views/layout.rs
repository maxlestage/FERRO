//! What every page shares: the head tags, the navigation, the menu and the footer.

use paquets::prelude::*;

use super::{Ctx, reveal};
use crate::brand::{icon, mark, wordmark};
use crate::data::{AUTHOR, BUILT_WITH, COMMANDS, LEGAL_IDS, SAME_AUTHOR, YEAR};
use crate::i18n::Lang;
use crate::routes::{Page as PageKind, Route, base, link};

/// The sections the navigation links, with the index of their text in `Texts::nav`.
const NAV: [&str; 5] = [
    "features",
    "commands",
    "security",
    "catalog",
    "architecture",
];

fn external(link: Element) -> Element {
    link.attr("target", "_blank").attr("rel", "noopener")
}

/// The language selector: links to the same page in each language.
pub fn lang_switch(ctx: &Ctx, class: &'static str) -> Element {
    let index = Lang::ALL.iter().position(|&l| l == ctx.lang()).unwrap_or(0);
    div()
        .class("lang")
        .class(class)
        .attr("role", "group")
        .attr("aria-label", ctx.t().lang_aria)
        .style(format!("--idx:{index}"))
        .child(span().class("lang__pill").attr("aria-hidden", "true"))
        .children(Lang::ALL.map(|l| {
            let route = if ctx.route.page == PageKind::NotFound {
                Route::new(l, PageKind::Home)
            } else {
                ctx.route.with_lang(l)
            };
            let link = a()
                .class("lang__btn")
                .href(route.href())
                .attr("hreflang", l.code())
                .attr("lang", l.code())
                .attr("title", l.name())
                .text(l.code().to_uppercase());
            if l == ctx.lang() {
                link.class("is-active").attr("aria-current", "true")
            } else {
                link
            }
        }))
}

fn brand(ctx: &Ctx, id: &str) -> Element {
    a().class("brand")
        .href(ctx.home(""))
        .attr("aria-label", ctx.t().brand_aria)
        .child(mark(id))
        .child(span().class("brand__name").text("FERRO"))
}

fn navbar(ctx: &Ctx) -> Element {
    let t = ctx.t();
    header()
        .class("nav")
        .id("nav")
        .child(
            div()
                .class("nav__inner")
                .child(brand(ctx, "mark-nav"))
                .child(
                    nav()
                        .class("nav__links")
                        .attr("aria-label", t.nav_aria)
                        .children(NAV.iter().zip(t.nav).map(|(id, text)| {
                            a().class("nav__link")
                                .href(ctx.home(id))
                                .attr("data-spy", *id)
                                .text(text)
                        }))
                        .child({
                            let link = a()
                                .class("nav__link")
                                .href(Route::new(ctx.lang(), PageKind::Guide).href())
                                .text(t.guide.nav);
                            if ctx.route.page == PageKind::Guide {
                                link.class("is-active").attr("aria-current", "page")
                            } else {
                                link
                            }
                        })
                        .child({
                            let link = a()
                                .class("nav__link nav__link--demo")
                                .href(Route::new(ctx.lang(), PageKind::Demo).href())
                                .child(icon("play"))
                                .child(span().text(t.nav_demo));
                            if ctx.route.page == PageKind::Demo {
                                link.class("is-active").attr("aria-current", "page")
                            } else {
                                link
                            }
                        }),
                )
                .child({
                    // Always there, on every screen: the way to install FERRO.
                    let link = a()
                        .class("btn btn--fire btn--sm nav__install")
                        .href(Route::new(ctx.lang(), PageKind::Install).href())
                        .child(icon("download"))
                        .child(span().text(t.get.nav));
                    if ctx.route.page == PageKind::Install {
                        link.attr("aria-current", "page")
                    } else {
                        link
                    }
                })
                .child(lang_switch(ctx, "lang--nav"))
                .child(island("burger", ctx.lang().code(), crate::islands::burger)),
        )
        .child(div().class("nav__progress").attr("aria-hidden", "true"))
}

/// The full-screen menu of small screens.
fn menu(ctx: &Ctx) -> Element {
    let t = ctx.t();
    let mut links: Vec<Element> = vec![
        a().href(Route::new(ctx.lang(), PageKind::Install).href())
            .class("menu__link--install")
            .text(t.get.cta),
    ];
    links.extend(
        NAV.iter()
            .zip(t.nav)
            .map(|(id, text)| a().href(ctx.home(id)).text(text)),
    );
    links.push(
        a().href(Route::new(ctx.lang(), PageKind::Demo).href())
            .text(t.nav_demo),
    );
    links.push(
        a().href(Route::new(ctx.lang(), PageKind::Guide).href())
            .text(t.guide.nav),
    );
    div()
        .class("menu")
        .id("menu")
        .child(div().class("menu__glow").attr("aria-hidden", "true"))
        .child(
            nav()
                .attr("aria-label", t.nav_aria)
                .children(links.into_iter().enumerate().map(|(i, link)| {
                    link.class("menu__link")
                        .attr("data-menu-link", "")
                        .style(format!("--i:{i}"))
                        .child(span().class("menu__num").text(format!("{:02}", i + 1)))
                })),
        )
        .child(
            div()
                .class("menu__foot")
                .child(p().text(t.tagline))
                .child(lang_switch(ctx, "lang--menu")),
        )
}

/// The opening animation: the mark is struck on the anvil, sparks fly, the page opens.
fn loader(ctx: &Ctx) -> Element {
    div()
        .class("loader")
        .attr("aria-hidden", "true")
        .child(
            div()
                .class("loader__inner")
                .child(
                    div()
                        .class("loader__stage")
                        .child(div().class("loader__ring"))
                        .child(mark("mark-loader"))
                        .children(
                            (0..10)
                                .map(|n| span().class("loader__spark").style(format!("--n:{n}"))),
                        ),
                )
                .child(
                    div().class("loader__word").children(
                        "FERRO"
                            .chars()
                            .enumerate()
                            .map(|(n, c)| span().style(format!("--i:{n}")).text(c.to_string())),
                    ),
                )
                .child(div().class("loader__bar").child(span()))
                .child(p().class("loader__label").text(ctx.t().loader)),
        )
        .child(div().class("loader__curtain"))
}

fn column(title: &'static str, links: Vec<Element>) -> Element {
    nav()
        .class("footer__col")
        .attr("aria-label", title)
        .child(h3().class("footer__title").text(title))
        .child(ul().children(links.into_iter().map(|l| li().child(l))))
}

/// The site as an app: what it gives, and how to install it on each device (it opens
/// without script). Hidden in the installed app.
fn install_app(ctx: &Ctx) -> Element {
    let t = ctx.t();
    div()
        .class("footer__install")
        .child(h3().class("footer__title").text(t.footer_cols[6]))
        .child(
            ul().class("footer__notes").children(
                ["laptop", "zap"]
                    .iter()
                    .zip(t.footer_app)
                    .map(|(name, text)| li().child(icon(name)).child(span().text(text))),
            ),
        )
        .child(
            details()
                .class("howto")
                .child(
                    summary()
                        .class("howto__title")
                        .child(icon("download"))
                        .child(span().text(t.footer_install))
                        .child(span().class("howto__sign").attr("aria-hidden", "true")),
                )
                .child(
                    dl().class("howto__list").children(
                        t.footer_install_how.map(|(device, how)| {
                            div().child(dt().text(device)).child(dd().text(how))
                        }),
                    ),
                ),
        )
}

/// The footer: the brand, the app and the languages, every section, the resources, the
/// other sites of the author, the legal links, the commands, the crates the site is
/// built with, and the signature.
fn footer(ctx: &Ctx) -> Element {
    let t = ctx.t();
    let section_link = |id: &str, text: &'static str| a().href(ctx.home(id)).text(text);
    let page_link = |page: PageKind, text: &'static str| {
        a().href(Route::new(ctx.lang(), page).href()).text(text)
    };
    let product = vec![
        section_link("vision", t.vision.label),
        section_link("features", t.features.label),
        section_link("commands", t.commands.label),
        section_link("catalog", t.catalog.label),
        section_link("install", t.install.label),
        section_link("resolver", t.resolver.label),
        section_link("formula", t.formula.label),
        section_link("taps", t.taps.label),
    ];
    let engine = vec![
        section_link("security", t.security.label),
        section_link("services", t.services.label),
        section_link("performance", t.performance.label),
        section_link("bundle", t.bundle.label),
        section_link("versions", t.versions.label),
        section_link("architecture", t.architecture.label),
        section_link("ecosystem", t.ecosystem.label),
        section_link("platforms", t.platforms.label),
    ];
    let resources = vec![
        page_link(PageKind::Install, t.footer_project[0]),
        page_link(PageKind::Guide, t.footer_project[1]),
        page_link(PageKind::Demo, t.footer_project[2]),
        section_link("faq", t.faq.label),
        section_link("history", t.history.label),
        a().href(link("/install.sh")).text(t.footer_script),
        a().href(link("/sitemap.xml")).text(t.footer_sitemap),
    ];
    let author = SAME_AUTHOR
        .iter()
        .map(|(name, href)| a().href(*href).text(*name))
        .collect();
    let legal_page = Route::new(ctx.lang(), PageKind::Legal).href();
    let mut legal = vec![a().href(legal_page.clone()).text(t.footer_legal)];
    legal.extend(
        t.legal
            .iter()
            .zip(LEGAL_IDS)
            .filter(|(_, id)| ["licence", "privacy", "storage", "hosting"].contains(id))
            .map(|(part, id)| a().href(format!("{legal_page}#{id}")).text(part.title)),
    );
    legal.push(span().class("footer__plain").text(t.footer_privacy));
    let built = BUILT_WITH.iter().map(|(name, href)| {
        li().class("chip").child(if href.is_empty() {
            span().text(*name)
        } else {
            external(a().href(*href))
                .text(*name)
                .child(icon("external"))
        })
    });

    html::footer()
        .class("footer")
        .child(div().class("footer__glow").attr("aria-hidden", "true"))
        .child(
            div()
                .class("wrap")
                .child(
                    div()
                        .class("footer__top")
                        .child(
                            reveal(div().class("footer__brand"), "up", 0)
                                .child(brand(ctx, "mark-footer"))
                                .child(p().class("footer__tagline").text(t.tagline))
                                .child(p().class("footer__about").text(t.footer_about))
                                .child(
                                    ul().class("chips")
                                        .child(
                                            li().class("chip chip--live")
                                                .child(i().class("dot"))
                                                .text(t.status),
                                        )
                                        .child(li().class("chip").text("macOS"))
                                        .child(li().class("chip").text("Linux"))
                                        .child(li().class("chip").text("100% Rust")),
                                )
                                .child(
                                    a().class("btn btn--fire btn--sm")
                                        .href(Route::new(ctx.lang(), PageKind::Install).href())
                                        .child(icon("download"))
                                        .child(span().text(t.get.cta)),
                                ),
                        )
                        .child(
                            reveal(div().class("footer__app"), "up", 100)
                                .child(install_app(ctx))
                                .child(h3().class("footer__title").text(t.footer_languages))
                                .child(lang_switch(ctx, "lang--footer")),
                        ),
                )
                .child(
                    reveal(div().class("footer__cols"), "up", 0)
                        .child(column(t.footer_cols[0], product))
                        .child(column(t.footer_cols[1], engine))
                        .child(column(t.footer_cols[2], resources))
                        .child(column(t.footer_cols[7], author))
                        .child(column(t.footer_cols[5], legal)),
                )
                .child(
                    reveal(div().class("footer__commands"), "up", 0)
                        .child(h3().class("footer__title").text(t.footer_cols[3]))
                        .child(ul().class("footer__cmds").children(COMMANDS.iter().map(
                            |command| {
                                li().child(
                                    a().href(ctx.home("commands"))
                                        .child(code().text(format!("ferro {}", command.name))),
                                )
                            },
                        ))),
                )
                .child(
                    reveal(div().class("footer__built"), "up", 0)
                        .child(h3().class("footer__title").text(t.footer_cols[4]))
                        .child(ul().class("chips").children(built))
                        .child(
                            p().class("footer__made")
                                .child(icon("hammer"))
                                .child(span().text(t.footer_made)),
                        )
                        .child(p().class("footer__with").text(t.footer_built)),
                ),
        )
        .child(
            div()
                .class("footer__word")
                .attr("data-reveal", "draw")
                .child(wordmark("wm-footer")),
        )
        .child(
            div().class("wrap").child(
                div()
                    .class("footer__bottom")
                    .child(
                        p().class("footer__copy")
                            .text(format!("© {YEAR} {AUTHOR}. {}", t.footer_rights)),
                    )
                    .child(p().class("footer__disclaimer").text(t.footer_disclaimer))
                    .child(
                        p().class("footer__signature")
                            .text(format!("{} {AUTHOR}", t.footer_signature)),
                    )
                    .child(
                        a().class("totop")
                            .href("#top")
                            .attr("aria-label", t.top)
                            .child(icon("up")),
                    ),
            ),
        )
}

/// The page around `content`: head tags, navigation, footer, opening animation.
pub fn layout(ctx: &Ctx, title: &str, description: &str, content: Element) -> Page {
    shell(ctx, title, description, content, false)
}

/// A page that is an application: `content` fills the screen under the navigation,
/// without a footer (the page does not scroll).
pub fn layout_app(ctx: &Ctx, title: &str, description: &str, content: Element) -> Page {
    shell(ctx, title, description, content, true)
}

fn shell(ctx: &Ctx, title: &str, description: &str, content: Element, app: bool) -> Page {
    let lang = ctx.lang();
    let route = ctx.route;
    let mut seo = Seo::new()
        .site_name("FERRO")
        .base_url(ctx.origin.clone())
        .image("/icons/social.png")
        .meta_property("og:image:width", "1200")
        .meta_property("og:image:height", "630")
        .meta_property("og:image:alt", "FERRO — Forge your environment.")
        .og_type("website")
        .locale(lang.locale())
        .meta_name("author", AUTHOR);
    if matches!(route.page, PageKind::NotFound | PageKind::Offline) {
        seo = seo.noindex(true);
    } else {
        seo = seo.canonical(route.path());
        for l in Lang::ALL {
            seo = seo.alternate(l.code(), route.with_lang(l).path());
        }
        seo = seo.alternate("x-default", route.with_lang(Lang::En).path());
    }
    let head = format!(
        r##"<meta name="color-scheme" content="dark"/><meta name="format-detection" content="telephone=no"/><link rel="icon" href="{}" type="image/svg+xml"/><link rel="apple-touch-icon" sizes="180x180" href="{}"/>"##,
        link("/icons/favicon.svg"),
        link("/icons/apple-touch-icon.png"),
    );
    let mut root = div()
        .class("site")
        .id("top")
        .attr("data-base", base())
        .attr("data-lang", lang.code())
        .child(a().class("skip").href("#main").text(ctx.t().skip));
    if ctx.intro {
        root = root.class("site--intro").child(loader(ctx));
    }
    root = root
        .child(navbar(ctx))
        .child(menu(ctx))
        .child(content.id("main"));
    root = if app {
        root.class("site--app")
    } else {
        root.child(footer(ctx))
    };
    Page::new(title)
        .lang(lang.code())
        .description(description)
        .seo(seo)
        .plain()
        .view_transitions()
        .style(crate::style::css())
        .head(head)
        .head(crate::server::pwa::head(lang))
        .body(root)
}
