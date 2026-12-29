//! The other pages: the legal notice, the "not found" page and the language picker of
//! static hosts.

use paquets::prelude::*;

use super::layout::{layout, layout_app};
use super::{Ctx, copy_command, get_commands, prose, reveal};
use crate::brand::{icon, mark};
use crate::data::LEGAL_IDS;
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
            .children(
                t.legal
                    .iter()
                    .zip(LEGAL_IDS)
                    .enumerate()
                    .map(|(n, (part, id))| {
                        reveal(
                            article()
                                .class("card doc__part")
                                .id(id)
                                .child(span().class("doc__num").text(format!("{:02}", n + 1)))
                                .child(h2().text(part.title))
                                .child(prose(p(), part.text)),
                            "up",
                            n * 60,
                        )
                    }),
            )
            .child(
                a().class("btn btn--ghost")
                    .href(ctx.home(""))
                    .child(icon("arrow"))
                    .child(span().text(t.back_home)),
            ),
    );
    layout(ctx, t.legal_title, t.legal_lead, content)
}

/// Installing FERRO: the command of this very site to copy, what it does, the
/// binaries by hand, updating and uninstalling.
pub fn install(ctx: &Ctx) -> Page {
    let t = ctx.t();
    let g = &t.get;
    let origin = ctx.origin.trim_end_matches('/').to_owned();
    let commands = get_commands(&origin);
    // Step by step: the script, the PATH, a check and a first package.
    let step_commands: [Vec<String>; 3] = [
        vec![commands[0].clone()],
        vec![commands[1].clone()],
        vec![commands[2].clone(), "ferro install ripgrep".to_owned()],
    ];
    let steps =
        g.steps
            .iter()
            .zip(step_commands)
            .enumerate()
            .map(|(n, ((title, text), commands))| {
                reveal(
                    article()
                        .class("card getstep")
                        .child(span().class("getstep__num").text(format!("{}", n + 1)))
                        .child(h2().text(*title))
                        .child(prose(p(), text))
                        .children(
                            commands
                                .iter()
                                .map(|command| copy_command(command, g.copy, g.copied)),
                        ),
                    "up",
                    n * 70,
                )
            });
    let downloads = g
        .platforms
        .iter()
        .zip(crate::data::ASSETS)
        .map(|(name, asset)| {
            let archive = format!("{origin}/dl/ferro-{asset}.tar.gz");
            li().class("getdl__row")
                .child(span().class("getdl__name").text(*name))
                .child(
                    a().class("btn btn--ghost btn--sm")
                        .href(archive.clone())
                        .attr("download", "")
                        .child(icon("download"))
                        .child(span().text(g.archive)),
                )
                .child(
                    a().class("getdl__sum")
                        .href(format!("{archive}.sha256"))
                        .text("SHA-256"),
                )
        });
    let elsewhere = format!(
        "curl -fsSL {}/install.sh | sh",
        crate::data::other_origin(&origin)
    );
    let content = main().class("doc getpage").child(
        div()
            .class("wrap wrap--narrow")
            .child(
                div()
                    .class("head")
                    .child(reveal(
                        p().class("eyebrow")
                            .child(icon("download"))
                            .child(span().class("eyebrow__line").attr("aria-hidden", "true"))
                            .text("FERRO"),
                        "left",
                        0,
                    ))
                    .child(reveal(h1().class("head__title").text(g.title), "up", 80))
                    .child(reveal(p().class("head__lead").text(g.lead), "up", 160)),
            )
            .child(div().class("getsteps").children(steps))
            .child(p().class("note").text(g.requirements))
            .child(reveal(
                article()
                    .class("card doc__part")
                    .child(h2().text(g.window_title))
                    .child(prose(p(), g.window))
                    .child(
                        img()
                            .class("doc__shot")
                            .attr(
                                "src",
                                link(&format!("/images/window-{}.png", ctx.lang().code())),
                            )
                            .attr("alt", g.window_picture)
                            .attr("width", "1960")
                            .attr("height", "1360")
                            .attr("loading", "lazy")
                            .attr("decoding", "async"),
                    )
                    .child(copy_command("ferro desktop", g.copy, g.copied)),
                "up",
                0,
            ))
            .child(reveal(
                article()
                    .class("card doc__part")
                    .child(h2().text(g.script_title))
                    .child(
                        ul().class("ticks").children(
                            g.script
                                .iter()
                                .map(|line| li().child(icon("check")).child(span().text(*line))),
                        ),
                    ),
                "up",
                0,
            ))
            .child(reveal(
                article()
                    .class("card doc__part")
                    .child(h2().text(g.platforms_title))
                    .child(prose(p(), g.platforms_lead))
                    .child(ul().class("getdl").children(downloads)),
                "up",
                0,
            ))
            .child(reveal(
                article()
                    .class("card doc__part")
                    .child(h2().text(g.update_title))
                    .child(prose(p(), g.update))
                    .child(h2().text(g.uninstall_title))
                    .child(prose(p(), g.uninstall))
                    .child(prose(p(), g.elsewhere))
                    .child(copy_command(&elsewhere, g.copy, g.copied)),
                "up",
                0,
            ))
            .child(
                a().class("btn btn--ghost")
                    .href(ctx.home(""))
                    .child(icon("arrow"))
                    .child(span().text(t.back_home)),
            ),
    );
    layout(ctx, g.title, g.lead, content)
}

/// The usage guide: a table of contents, then every task with its explanation and
/// its commands to copy.
pub fn guide(ctx: &Ctx) -> Page {
    let t = ctx.t();
    let g = &t.guide;
    let contents =
        nav()
            .class("card guide__toc")
            .attr("aria-label", g.contents)
            .child(h2().text(g.contents))
            .child(
                ol().children(g.sections.iter().zip(crate::data::GUIDE).map(
                    |((title, _), (id, _))| li().child(a().href(format!("#{id}")).text(*title)),
                )),
            );
    let sections = g.sections.iter().zip(crate::data::GUIDE).enumerate().map(
        |(n, ((title, text), (id, commands)))| {
            reveal(
                article()
                    .class("card guide__part")
                    .id(id)
                    .child(span().class("doc__num").text(format!("{:02}", n + 1)))
                    .child(h2().text(*title))
                    .child(prose(p(), text))
                    .children(
                        commands
                            .iter()
                            .map(|command| copy_command(command, t.get.copy, t.get.copied)),
                    ),
                "up",
                0,
            )
        },
    );
    let content = main().class("doc guide").child(
        div()
            .class("wrap wrap--narrow")
            .child(
                div()
                    .class("head")
                    .child(reveal(
                        p().class("eyebrow")
                            .child(icon("book"))
                            .child(span().class("eyebrow__line").attr("aria-hidden", "true"))
                            .text("FERRO"),
                        "left",
                        0,
                    ))
                    .child(reveal(h1().class("head__title").text(g.title), "up", 80))
                    .child(reveal(p().class("head__lead").text(g.lead), "up", 160))
                    .child(
                        a().class("btn btn--fire btn--sm guide__get")
                            .href(Route::new(ctx.lang(), PageKind::Install).href())
                            .child(icon("download"))
                            .child(span().text(t.get.cta)),
                    ),
            )
            .child(contents)
            .children(sections)
            .child(p().class("note").text(g.more))
            .child(
                a().class("btn btn--ghost")
                    .href(ctx.home(""))
                    .child(icon("arrow"))
                    .child(span().text(t.back_home)),
            ),
    );
    layout(ctx, g.title, g.lead, content)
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

/// What the service worker shows without network, for a page that is not on the device.
pub fn offline(ctx: &Ctx) -> Page {
    let t = ctx.t();
    let content = main().class("lost").child(
        div()
            .class("wrap")
            .child(div().class("lost__mark").child(mark("mark-offline")))
            .child(h1().class("lost__title").text(t.offline_title))
            .child(p().class("lost__text").text(t.offline_text))
            .child(
                div()
                    .class("lost__actions")
                    // An empty address is the page asked for: the same one, again.
                    .child(
                        a().class("btn btn--fire")
                            .href("")
                            .child(icon("refresh"))
                            .child(span().text(t.offline_retry)),
                    )
                    .child(
                        a().class("btn btn--ghost")
                            .href(ctx.home(""))
                            .child(span().text(t.back_home))
                            .child(icon("arrow")),
                    ),
            ),
    );
    layout(ctx, t.offline_title, t.offline_text, content)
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
