//! The other pages: the legal notice, the "not found" page and the language picker of
//! static hosts.

use paquets::prelude::*;

use super::layout::{layout, layout_app};
use super::{Ctx, reveal};
use crate::brand::icon;
use crate::i18n::Lang;
use crate::routes::{Page as PageKind, Route, link};

pub fn legal(ctx: &Ctx) -> Page {
    let t = ctx.t();
    let content = main().class("doc").child(
        div()
            .class("wrap wrap--narrow")
            .child(
                div()
                    .class("head")
                    .child(reveal(
                        p().class("eyebrow")
                            .child(span().class("eyebrow__num").text("§"))
                            .child(span().class("eyebrow__line").attr("aria-hidden", "true"))
                            .text("FERRO"),
                        "left",
                        0,
                    ))
                    .child(reveal(
                        h1().class("head__title").text(t.legal_title),
                        "up",
                        80,
                    ))
                    .child(reveal(
                        p().class("head__lead").text(t.legal_lead),
                        "up",
                        160,
                    )),
            )
            .children(t.legal.iter().enumerate().map(|(n, part)| {
                reveal(
                    article()
                        .class("card doc__part")
                        .child(span().class("doc__num").text(format!("{:02}", n + 1)))
                        .child(h2().text(part.title))
                        .child(p().text(part.text)),
                    "up",
                    n * 60,
                )
            }))
            .child(
                a().class("btn btn--ghost")
                    .href(ctx.home(""))
                    .child(icon("arrow"))
                    .child(span().text(t.back_home)),
            ),
    );
    layout(ctx, t.legal_title, t.legal_lead, content)
}

/// The interactive demo: a canvas that egui takes over, filling the screen under the
/// navigation. Until the bundle has started, and in browsers that cannot run it, the
/// page says what the demo is.
pub fn demo(ctx: &Ctx) -> Page {
    let t = ctx.t();
    let content = main().class("play").child(
        div()
            .class("play__stage")
            .child(
                div()
                    .class("play__intro")
                    .child(div().class("play__ring").attr("aria-hidden", "true"))
                    .child(h1().class("play__title").text(t.demo.title))
                    .child(p().class("play__lead").text(t.demo.lead))
                    .child(p().class("play__loading").text(t.demo_loading))
                    .child(p().class("play__failed").text(t.demo_failed))
                    .child(
                        a().class("btn btn--ghost btn--sm")
                            .href(ctx.home("demo"))
                            .child(icon("arrow"))
                            .child(span().text(t.back_home)),
                    ),
            )
            .child(
                canvas()
                    .class("play__canvas")
                    .id("ferro-playground")
                    .attr("aria-label", t.demo.label),
            ),
    );
    let page = layout_app(ctx, t.demo_page_title, t.demo.lead, content);
    match &ctx.play {
        // The bundle starts by itself once loaded (its `start` function).
        Some((js, wasm)) => {
            let (js, wasm) = (link(js), link(wasm));
            page.head(format!(
                r#"<link rel="modulepreload" href="{js}"/><link rel="preload" href="{wasm}" as="fetch" type="application/wasm" crossorigin=""/><script type="module">import init from "{js}";init({{module_or_path:"{wasm}"}});</script>"#
            ))
        }
        None => page,
    }
}

fn lost(ctx: &Ctx, actions: Element) -> Element {
    let t = ctx.t();
    main().class("lost").child(
        div()
            .class("wrap")
            .child(
                p().class("lost__code")
                    .attr("aria-hidden", "true")
                    .child(span().text("4"))
                    .child(span().class("lost__zero").text("0"))
                    .child(span().text("4")),
            )
            .child(h1().class("lost__title").text(t.nf_title))
            .child(p().class("lost__text").text(t.nf_text))
            .child(actions),
    )
}

pub fn not_found(ctx: &Ctx) -> Page {
    let t = ctx.t();
    let actions = div().class("lost__actions").child(
        a().class("btn btn--fire")
            .href(ctx.home(""))
            .child(span().text(t.back_home))
            .child(icon("arrow")),
    );
    layout(ctx, t.nf_title, t.nf_text, lost(ctx, actions)).status(404)
}

/// The page a static host serves at the root (`target` empty) and for an unknown
/// address (`target` = `404/`): the browser bundle sends the visitor to their language
/// (`data-pick-language`), and the links are there for the others.
pub fn language_picker(origin: &str, target: &str) -> Page {
    let ctx = Ctx {
        route: Route::new(Lang::En, PageKind::NotFound),
        origin: origin.to_owned(),
        intro: false,
        play: None,
    };
    let t = ctx.t();
    let content = main()
        .class("lost")
        .attr("data-pick-language", target.to_owned())
        .child(
            div()
                .class("wrap")
                .child(p().class("lost__brand").text("FERRO"))
                .child(h1().class("lost__title").text(t.pick_language))
                .child(p().class("lost__text").text(t.meta_title))
                .child(div().class("lost__actions").children(Lang::ALL.map(|l| {
                    a().class("btn btn--ghost")
                        .href(link(&format!("/{}/{target}", l.code())))
                        .attr("hreflang", l.code())
                        .attr("lang", l.code())
                        .child(span().text(l.name()))
                        .child(icon("arrow"))
                }))),
        );
    layout(&ctx, "FERRO", t.meta_description, content)
}
