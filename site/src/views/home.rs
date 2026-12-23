//! The home page: the hero, then one section per part of the project.

use paquets::prelude::*;

use super::layout::layout;
use super::{
    Ctx, checklist, command_list, copy_command, get_commands, head, prose, reveal, section, split,
};
use crate::brand::{icon, wordmark};
use crate::data::{
    BUNDLE_COMMANDS, COMMANDS, FORMULA, MODULES, PRODUCTS, PROJECT_FILE, SERVICE_COMMANDS, Shell,
    TAP_COMMANDS, VERSION_COMMANDS, VERSION_SESSION,
};
use crate::routes::{Page as PageKind, Route};

fn wrap() -> Element {
    div().class("wrap")
}

/// A card lit by the pointer (`--mx`, `--my`, set by the browser bundle).
fn card(class: &'static str) -> Element {
    div().class("card").class(class).attr("data-glow", "")
}

// ----- Hero ------------------------------------------------------------------------------

fn hero(ctx: &Ctx) -> Element {
    let t = ctx.t();
    html::section()
        .class("hero")
        .attr("data-live", "")
        .child(
            canvas()
                .class("hero__canvas")
                .attr("data-forge", "hero")
                .attr("aria-hidden", "true"),
        )
        .child(div().class("hero__grid").attr("aria-hidden", "true"))
        .child(div().class("hero__glow").attr("aria-hidden", "true"))
        .child(
            wrap()
                .class("hero__wrap")
                .child(
                    div()
                        .class("hero__copy")
                        .child(
                            p().class("chip chip--live hero__status")
                                .child(i().class("dot"))
                                .text(t.status),
                        )
                        .child(p().class("hero__eyebrow").text(t.hero_eyebrow))
                        .child(
                            h1().class("hero__title")
                                .child(span().class("sr-only").text("FERRO"))
                                .child(wordmark("wm-hero")),
                        )
                        .child(p().class("hero__tagline").child(split(t.tagline, 0)))
                        .child(
                            p().class("hero__motto").children(
                                t.motto
                                    .iter()
                                    .enumerate()
                                    .map(|(n, word)| span().style(format!("--i:{n}")).text(*word)),
                            ),
                        )
                        .child(p().class("hero__lead").text(t.hero_lead))
                        .child(
                            div()
                                .class("hero__get")
                                .child(copy_command(
                                    &get_commands(ctx.origin.trim_end_matches('/'))[0],
                                    t.get.copy,
                                    t.get.copied,
                                ))
                                .child(p().class("note").text(t.get.hero_note)),
                        )
                        .child(
                            div()
                                .class("hero__actions")
                                .child(
                                    a().class("btn btn--fire")
                                        .href(Route::new(ctx.lang(), PageKind::Install).href())
                                        .attr("data-sparks", "")
                                        .child(icon("download"))
                                        .child(span().text(t.get.cta)),
                                )
                                .child(
                                    a().class("btn btn--ghost")
                                        .href("#vision")
                                        .child(span().text(t.cta_explore))
                                        .child(icon("arrow")),
                                )
                                .child(
                                    a().class("btn btn--ghost")
                                        .href(Route::new(ctx.lang(), PageKind::Demo).href())
                                        .child(icon("play"))
                                        .child(span().text(t.demo_cta)),
                                )
                                .child(
                                    a().class("btn btn--ghost")
                                        .href(Route::new(ctx.lang(), PageKind::Guide).href())
                                        .child(icon("book"))
                                        .child(span().text(t.guide.nav)),
                                ),
                        )
                        .child(
                            ul().class("chips hero__chips")
                                .child(li().class("chip").child(icon("laptop")).text("macOS"))
                                .child(li().class("chip").child(icon("terminal")).text("Linux"))
                                .child(li().class("chip").child(icon("cpu")).text("100% Rust")),
                        ),
                )
                .child(
                    div()
                        .class("hero__demo")
                        .attr("data-tilt", "")
                        .child(div().class("hero__halo").attr("aria-hidden", "true"))
                        .child(island(
                            "console",
                            ctx.lang().code(),
                            crate::islands::console,
                        ))
                        .child(p().class("note").text(t.preview)),
                ),
        )
        .child(
            a().class("hero__scroll")
                .href("#vision")
                .child(span().text(t.scroll))
                .child(i().attr("aria-hidden", "true")),
        )
}

/// Two bands that never stop: the commands one way, the promises the other.
fn marquee(ctx: &Ctx) -> Element {
    let t = ctx.t();
    let commands: Vec<String> = COMMANDS
        .iter()
        .map(|c| format!("ferro {}", c.name))
        .collect();
    let words: Vec<String> = t
        .feature_list
        .iter()
        .map(|(title, _)| (*title).to_owned())
        .collect();
    let band = |items: &[String], class: &'static str| {
        let group = |hidden: bool| {
            let list = ul()
                .class("marquee__group")
                .children(items.iter().map(|item| {
                    li().child(span().class("marquee__dot").attr("aria-hidden", "true"))
                        .child(span().text(item.clone()))
                }));
            if hidden {
                list.attr("aria-hidden", "true")
            } else {
                list
            }
        };
        div().class("marquee__band").class(class).child(
            div()
                .class("marquee__track")
                .child(group(false))
                .child(group(true)),
        )
    };
    div()
        .class("marquee")
        .attr("data-live", "")
        .child(band(&commands, "marquee__band--code"))
        .child(band(&words, "marquee__band--reverse"))
}

// ----- Vision ----------------------------------------------------------------------------

fn vision(ctx: &Ctx) -> Element {
    let t = ctx.t();
    let icons = ["zap", "sure", "lock", "cpu"];
    // Counted from FERRO itself: its commands, its crates, the official catalog.
    let numbers: [(String, &str); 5] = [
        (env!("COMMAND_COUNT").to_owned(), ""),
        (env!("CRATE_COUNT").to_owned(), ""),
        (crate::data::CATALOG.len().to_string(), ""),
        ("100".to_owned(), "%"),
        ("0".to_owned(), ""),
    ];
    section("vision", "vision").child(
        wrap()
            .child(head(1, &t.vision))
            .child(reveal(
                p().class("vision__more").text(t.vision_more),
                "up",
                0,
            ))
            .child(
                div()
                    .class("pillars")
                    .children(t.pillars.iter().zip(icons).enumerate().map(
                        |(n, ((title, text), name))| {
                            reveal(
                                card("pillar")
                                    .child(div().class("pillar__icon").child(icon(name)))
                                    .child(h3().text(*title))
                                    .child(prose(p(), text))
                                    .child(span().class("pillar__num").text(format!("0{}", n + 1))),
                                "up",
                                n * 90,
                            )
                        },
                    )),
            )
            .child(
                ul().class("stats")
                    .children(numbers.iter().zip(t.stats).enumerate().map(
                        |(n, ((value, unit), label))| {
                            reveal(
                                li().class("stat")
                                    .child(
                                        p().class("stat__value")
                                            .child(
                                                span()
                                                    .attr("data-count", value.clone())
                                                    .text(value.clone()),
                                            )
                                            .child(span().class("stat__unit").text(*unit)),
                                    )
                                    .child(p().class("stat__label").text(label)),
                                "zoom",
                                n * 80,
                            )
                        },
                    )),
            ),
    )
}

// ----- Features --------------------------------------------------------------------------

fn features(ctx: &Ctx) -> Element {
    let t = ctx.t();
    let icons = [
        "download", "graph", "refresh", "search", "tag", "code", "server", "database", "alert",
        "trash", "globe", "shield",
    ];
    section("features", "features").child(
        wrap().child(head(2, &t.features)).child(
            div().class("grid grid--features").children(
                t.feature_list
                    .iter()
                    .zip(icons)
                    .enumerate()
                    .map(|(n, ((title, text), name))| {
                        reveal(
                            card("feature")
                                .child(
                                    div()
                                        .class("feature__top")
                                        .child(div().class("feature__icon").child(icon(name)))
                                        .child(
                                            span()
                                                .class("feature__num")
                                                .text(format!("{:02}", n + 1)),
                                        ),
                                )
                                .child(h3().text(*title))
                                .child(prose(p(), text)),
                            "up",
                            (n % 3) * 90,
                        )
                    }),
            ),
        ),
    )
}

// ----- Commands --------------------------------------------------------------------------

fn catalog(ctx: &Ctx) -> Element {
    let t = ctx.t();
    section("catalog", "catalog").child(wrap().child(head(4, &t.catalog)).child(reveal(
        div().class("catalog__island").child(island(
            "catalog",
            ctx.lang().code(),
            crate::islands::catalog,
        )),
        "up",
        0,
    )))
}

fn commands(ctx: &Ctx) -> Element {
    let t = ctx.t();
    section("commands", "commands").child(wrap().child(head(3, &t.commands)).child(reveal(
        div().class("commands__island").child(island(
            "explorer",
            ctx.lang().code(),
            crate::islands::explorer,
        )),
        "up",
        0,
    )))
}

// ----- Interactive demo ------------------------------------------------------------------

/// A still of the demo, animated in CSS: the real one opens on its own page.
fn mock() -> Element {
    let row = |name: &'static str, class: &'static str| {
        div()
            .class("mock__row")
            .class(class)
            .child(
                div()
                    .class("mock__text")
                    .child(code().text(name))
                    .child(i())
                    .child(span().class("mock__bar").child(i())),
            )
            .child(span().class("mock__button"))
    };
    div()
        .class("mock")
        .attr("aria-hidden", "true")
        .child(
            div()
                .class("mock__tabs")
                .child(i().class("is-active"))
                .child(i())
                .child(i())
                .child(i()),
        )
        .child(row("git", "mock__row--done"))
        .child(row("ripgrep", "mock__row--busy"))
        .child(row("fd", "mock__row--idle"))
        .child(
            div()
                .class("mock__term")
                .child(code().class("mock__line").text("$ ferro install ripgrep"))
                .child(
                    code()
                        .class("mock__line mock__line--ok")
                        .text("✓ ripgrep installed"),
                ),
        )
        .child(span().class("mock__tap"))
}

fn demo(ctx: &Ctx) -> Element {
    let t = ctx.t();
    let href = Route::new(ctx.lang(), PageKind::Demo).href();
    section("demo", "demo").child(
        wrap().child(head(5, &t.demo)).child(
            div()
                .class("duo")
                .child(reveal(
                    a().class("demo__preview")
                        .href(href.clone())
                        .attr("aria-label", t.demo_cta)
                        .attr("data-tilt", "")
                        .child(div().class("demo__halo").attr("aria-hidden", "true"))
                        .child(mock()),
                    "zoom",
                    0,
                ))
                .child(
                    div()
                        .class("demo__side")
                        .child(checklist(&t.demo_points, ""))
                        .child(reveal(
                            a().class("btn btn--fire btn--lg")
                                .href(href)
                                .attr("data-sparks", "")
                                .child(icon("play"))
                                .child(span().text(t.demo_cta)),
                            "up",
                            200,
                        )),
                ),
        ),
    )
}

// ----- Smart installation ----------------------------------------------------------------

fn install(ctx: &Ctx) -> Element {
    let t = ctx.t();
    let icons = ["package", "hammer", "archive", "git", "laptop"];
    section("install", "install").child(
        wrap()
            .child(head(6, &t.install))
            .child(
                ol().class("pipe")
                    .attr("aria-label", t.install.label)
                    .children(t.steps.iter().enumerate().map(|(n, step)| {
                        reveal(
                            li().class("pipe__step")
                                .child(
                                    span()
                                        .class("pipe__node")
                                        .child(
                                            span().class("pipe__ring").attr("aria-hidden", "true"),
                                        )
                                        .child(span().text(format!("{}", n + 1))),
                                )
                                .child(span().class("pipe__label").text(*step))
                                .child(span().class("pipe__link").attr("aria-hidden", "true")),
                            "up",
                            0,
                        )
                        .style(format!("--i:{n};--d:{}ms", n * 110))
                    })),
            )
            .child(
                div().class("grid grid--sources").children(
                    t.sources
                        .iter()
                        .zip(icons)
                        .enumerate()
                        .map(|(n, ((title, text), name))| {
                            reveal(
                                card("source")
                                    .child(div().class("source__icon").child(icon(name)))
                                    .child(div().child(h3().text(*title)).child(prose(p(), text))),
                                "up",
                                n * 70,
                            )
                        }),
                ),
            )
            .child(reveal(
                div()
                    .class("getferro")
                    .child(h3().text(t.get_title))
                    .children(
                        get_commands(ctx.origin.trim_end_matches('/'))
                            .iter()
                            .map(|command| copy_command(command, t.get.copy, t.get.copied)),
                    )
                    .child(p().class("note").text(t.get_note))
                    .child(
                        a().class("btn btn--fire")
                            .href(Route::new(ctx.lang(), PageKind::Install).href())
                            .child(icon("download"))
                            .child(span().text(t.get.cta)),
                    ),
                "up",
                0,
            )),
    )
}

// ----- Dependencies ----------------------------------------------------------------------

/// The graph of `ferro install git ripgrep fd`: three packages asked for, their
/// dependencies (two of them shared), and the order they are installed in.
fn graph(label: &'static str) -> Element {
    // (name, x, y, requested, order)
    let nodes: [(&str, i32, i32, bool, usize); 7] = [
        ("git", 60, 34, true, 5),
        ("ripgrep", 170, 34, true, 6),
        ("fd", 280, 34, true, 7),
        ("curl", 60, 124, false, 3),
        ("pcre2", 200, 124, false, 4),
        ("openssl", 110, 214, false, 1),
        ("zlib", 250, 214, false, 2),
    ];
    // (from, to), as indexes of `nodes`.
    let edges: [(usize, usize); 6] = [(0, 3), (0, 5), (1, 4), (3, 5), (3, 6), (4, 6)];
    let mut body = String::new();
    for (n, (from, to)) in edges.iter().enumerate() {
        let (_, x1, y1, ..) = nodes[*from];
        let (_, x2, y2, ..) = nodes[*to];
        let (y1, y2) = (y1 + 16, y2 - 16);
        let mid = (y1 + y2) / 2;
        body.push_str(&format!(
            r#"<path class="graph__edge" style="--i:{n}" pathLength="1" d="M{x1} {y1}C{x1} {mid} {x2} {mid} {x2} {y2}"/><circle class="graph__pulse" style="--i:{n}" r="3"><animateMotion dur="2.4s" begin="{:.1}s" repeatCount="indefinite" path="M{x1} {y1}C{x1} {mid} {x2} {mid} {x2} {y2}"/></circle>"#,
            n as f32 * 0.4
        ));
    }
    for (name, x, y, requested, order) in nodes {
        let class = if requested {
            "graph__node graph__node--asked"
        } else {
            "graph__node"
        };
        body.push_str(&format!(
            r#"<g class="{class}" style="--i:{order}"><rect x="{}" y="{}" width="84" height="32" rx="10"/><text x="{x}" y="{}" text-anchor="middle">{name}</text><g class="graph__order"><circle cx="{}" cy="{}" r="9"/><text x="{}" y="{}" text-anchor="middle">{order}</text></g></g>"#,
            x - 42,
            y - 16,
            y + 5,
            x + 40,
            y - 15,
            x + 40,
            y - 11,
        ));
    }
    svg()
        .class("graph")
        .attr("viewBox", "0 0 340 250")
        .attr("role", "img")
        .attr("aria-label", label)
        .html(body)
}

fn resolver(ctx: &Ctx) -> Element {
    let t = ctx.t();
    section("resolver", "resolver").child(
        wrap().child(head(7, &t.resolver)).child(
            div()
                .class("duo")
                .child(reveal(
                    div()
                        .class("panel resolver__panel")
                        .child(
                            div()
                                .class("panel__bar")
                                .child(code().text(COMMANDS[0].run)),
                        )
                        .child(graph(t.resolver_aria)),
                    "zoom",
                    0,
                ))
                .child(checklist(&t.resolver_list, "")),
        ),
    )
}

// ----- Formulas --------------------------------------------------------------------------

fn formula(ctx: &Ctx) -> Element {
    let t = ctx.t();
    let lines = FORMULA.iter().enumerate().map(|(n, (key, value))| {
        let row = span().class("code__line").style(format!("--i:{n}"));
        if value.is_empty() {
            row.child(span().class("tok-section").text(*key))
        } else if *key == "sha256" {
            // Its beginning: the line is long enough.
            let digest = value.trim_matches('"').get(..16).unwrap_or_default();
            row.child(span().class("tok-key").text(*key))
                .text(" = ")
                .child(
                    span()
                        .class("tok-string")
                        .text("\"")
                        .child(span().attr("data-scramble", digest).text(digest))
                        .text("…\""),
                )
        } else {
            row.child(span().class("tok-key").text(*key))
                .text(" = ")
                .child(span().class("tok-string").text(*value))
        }
    });
    section("formula", "formula").child(
        wrap().child(head(8, &t.formula)).child(
            div()
                .class("duo duo--code")
                .child(
                    reveal(div().class("window code"), "up", 0)
                        .child(
                            div()
                                .class("window__bar")
                                .child(
                                    span()
                                        .class("window__dots")
                                        .attr("aria-hidden", "true")
                                        .child(i())
                                        .child(i())
                                        .child(i()),
                                )
                                .child(span().class("window__title").text("go.toml")),
                        )
                        .child(
                            pre()
                                .class("code__body")
                                .attr("data-reveal", "lines")
                                .child(code().children(lines)),
                        )
                        .child(div().class("code__scan").attr("aria-hidden", "true")),
                )
                .child(
                    div()
                        .class("formula__side")
                        .child(ul().class("fields").children(
                            t.formula_fields.iter().enumerate().map(|(n, field)| {
                                reveal(li().class("field").text(*field), "zoom", 0)
                                    .style(format!("--i:{n};--d:{}ms", n * 45))
                            }),
                        ))
                        .child(reveal(p().class("note").text(t.formula_note), "up", 0)),
                ),
        ),
    )
}

// ----- Repositories ----------------------------------------------------------------------

fn taps(ctx: &Ctx) -> Element {
    let t = ctx.t();
    let kinds = ["official", "community", "private", "local", "git"];
    section("taps", "taps").child(
        wrap().child(head(9, &t.taps)).child(
            div()
                .class("duo")
                .child(
                    reveal(div().class("orbit"), "zoom", 0)
                        .attr("aria-hidden", "true")
                        .child(div().class("orbit__ring orbit__ring--1"))
                        .child(div().class("orbit__ring orbit__ring--2"))
                        .child(
                            div()
                                .class("orbit__hub")
                                .child(icon("database"))
                                .child(span().text("index")),
                        )
                        .child(
                            div()
                                .class("orbit__spin")
                                .children(kinds.iter().enumerate().map(|(n, kind)| {
                                    span()
                                        .class("orbit__item")
                                        .style(format!("--i:{n}"))
                                        .child(span().text(*kind))
                                })),
                        ),
                )
                .child(
                    div()
                        .class("taps__side")
                        .child(checklist(&t.tap_list, "checks--two"))
                        .child(command_list(&TAP_COMMANDS)),
                ),
        ),
    )
}

// ----- Security --------------------------------------------------------------------------

fn security(ctx: &Ctx) -> Element {
    let t = ctx.t();
    section("security", "security").child(
        wrap().child(head(10, &t.security)).child(
            div()
                .class("duo")
                .child(
                    reveal(div().class("panel vault"), "zoom", 0)
                        .child(div().class("vault__rays").attr("aria-hidden", "true"))
                        .child(
                            svg()
                                .class("vault__shield")
                                .attr("viewBox", "0 0 120 136")
                                .attr("aria-hidden", "true")
                                .html(
                                    r##"<path class="vault__outline" pathLength="1" d="M60 6l48 18v40c0 30-20 52-48 64-28-12-48-34-48-64V24z"/><path class="vault__fill" d="M60 18l37 14v32c0 23-15 40-37 50-22-10-37-27-37-50V32z"/><path class="vault__check" pathLength="1" d="M41 68l14 14 25-29"/>"##,
                                ),
                        )
                        .child(div().class("vault__scan").attr("aria-hidden", "true"))
                        .child(
                            p().class("vault__hash")
                                .child(span().class("vault__algo").text("sha256"))
                                .child(
                                    code()
                                        .attr("data-scramble", "9f2c41d0…68c1b0e3")
                                        .text("9f2c41d0…68c1b0e3"),
                                ),
                        )
                        .child(
                            p().class("vault__ok")
                                .child(icon("check"))
                                .child(span().text(t.verified)),
                        ),
                )
                .child(checklist(&t.security_list, "")),
        )
        .child(reveal(
            div()
                .class("limits")
                .child(h3().text(t.limits_title))
                .child(ul().class("limits__list").children(
                    t.limits.iter().map(|text| li().child(icon("alert")).child(span().text(*text))),
                )),
            "up",
            0,
        )),
    )
}

// ----- Services --------------------------------------------------------------------------

fn services(ctx: &Ctx) -> Element {
    let t = ctx.t();
    let names = ["postgresql", "redis", "nginx"];
    section("services", "services").child(
        wrap().child(head(11, &t.services)).child(
            div()
                .class("duo")
                .child(
                    reveal(div().class("panel services__panel"), "up", 0)
                        .child(
                            div()
                                .class("panel__bar")
                                .child(code().text(SERVICE_COMMANDS[0])),
                        )
                        .child(ul().class("svc").children(names.iter().enumerate().map(
                            |(n, name)| {
                                li().class("svc__row")
                                    .style(format!("--i:{n}"))
                                    .child(span().class("svc__dot").attr("aria-hidden", "true"))
                                    .child(code().class("svc__name").text(*name))
                                    .child(
                                        span()
                                            .class("svc__state")
                                            .child(
                                                span().class("svc__on").text(t.service_states[0]),
                                            )
                                            .child(
                                                span()
                                                    .class("svc__off")
                                                    .attr("aria-hidden", "true")
                                                    .text(t.service_states[1]),
                                            ),
                                    )
                                    .child(
                                        span()
                                            .class("svc__switch")
                                            .attr("aria-hidden", "true")
                                            .child(i()),
                                    )
                            },
                        )))
                        .child(
                            ul().class("chips services__chips")
                                .child(li().class("chip").text("launchd"))
                                .child(li().class("chip").text("systemd")),
                        ),
                )
                .child(
                    div()
                        .class("services__side")
                        .child(command_list(&SERVICE_COMMANDS))
                        .child(reveal(
                            p().class("services__note").text(t.services_note),
                            "up",
                            0,
                        )),
                ),
        ),
    )
}

// ----- Cache and performance -------------------------------------------------------------

fn performance(ctx: &Ctx) -> Element {
    let t = ctx.t();
    let packages = ["ripgrep", "fd", "bat", "jq"];
    section("performance", "performance").child(
        wrap().child(head(12, &t.performance)).child(
            div()
                .class("duo")
                .child(
                    reveal(div().class("panel downloads"), "up", 0)
                        .child(
                            div()
                                .class("panel__bar")
                                .child(span().text(t.downloads))
                                .child(span().class("downloads__count").text("SHA-256")),
                        )
                        .child(ul().class("bars").children(packages.iter().enumerate().map(
                            |(n, name)| {
                                li().class("bar")
                                    .style(format!("--i:{n}"))
                                    .child(code().text(*name))
                                    .child(
                                        span()
                                            .class("bar__track")
                                            .attr("aria-hidden", "true")
                                            .child(span().class("bar__fill")),
                                    )
                                    .child(
                                        span()
                                            .class("bar__done")
                                            .attr("aria-hidden", "true")
                                            .child(icon("check")),
                                    )
                            },
                        )))
                        .child(
                            div()
                                .class("cachebox")
                                .attr("aria-hidden", "true")
                                .child(icon("database"))
                                .child(span().text("cache"))
                                .children((0..6).map(|n| i().style(format!("--i:{n}")))),
                        ),
                )
                .child(checklist(&t.performance_list, "")),
        ),
    )
}

// ----- Reproducible environments ---------------------------------------------------------

fn bundle(ctx: &Ctx) -> Element {
    let t = ctx.t();
    let icons = ["upload", "download", "refresh"];
    let machine = |class: &'static str| {
        div()
            .class("machine")
            .class(class)
            .child(
                div()
                    .class("machine__screen")
                    .children((0..6).map(|n| i().style(format!("--i:{n}")))),
            )
            .child(div().class("machine__base"))
    };
    section("bundle", "bundle").child(
        wrap()
            .child(head(13, &t.bundle))
            .child(
                reveal(div().class("transfer"), "zoom", 0)
                    .attr("aria-hidden", "true")
                    .child(machine("machine--from"))
                    .child(
                        div()
                            .class("transfer__wire")
                            .children((0..4).map(|n| {
                                span().class("transfer__packet").style(format!("--i:{n}"))
                            }))
                            .child(span().class("transfer__file").child(icon("package"))),
                    )
                    .child(machine("machine--to")),
            )
            .child(
                div().class("grid grid--three").children(
                    t.bundle_list.iter().zip(icons).enumerate().map(
                        |(n, ((title, text), name))| {
                            reveal(
                                card("step")
                                    .child(div().class("step__icon").child(icon(name)))
                                    .child(h3().text(*title))
                                    .child(prose(p(), text))
                                    .child(prose(code().class("step__cmd"), BUNDLE_COMMANDS[n])),
                                "up",
                                n * 100,
                            )
                        },
                    ),
                ),
            ),
    )
}

// ----- Versions per directory ------------------------------------------------------------

/// The bar of a window: its three dots and its title.
fn window_bar(title: &'static str) -> Element {
    div()
        .class("window__bar")
        .child(
            span()
                .class("window__dots")
                .attr("aria-hidden", "true")
                .child(i())
                .child(i())
                .child(i()),
        )
        .child(span().class("window__title").text(title))
}

fn versions(ctx: &Ctx) -> Element {
    let t = ctx.t();
    let file = PROJECT_FILE.iter().enumerate().map(|(n, (key, value))| {
        let row = span().class("code__line").style(format!("--i:{n}"));
        if value.is_empty() {
            row.child(span().class("tok-section").text(*key))
        } else {
            row.child(span().class("tok-key").text(*key))
                .text(" = ")
                .child(span().class("tok-string").text(*value))
        }
    });
    let session = VERSION_SESSION.iter().enumerate().map(|(n, (kind, text))| {
        let line = span()
            .class("vline")
            .style(format!("--i:{n};--d:{}ms", n * 260));
        match kind {
            Shell::Typed(directory) => line
                .class("vline--cmd")
                .child(span().class("vline__dir").text(*directory))
                .child(span().class("vline__prompt").text(" $ "))
                .child(span().class("vline__cmd").text(*text)),
            Shell::Done => line
                .class("vline--ok")
                .child(span().class("vline__tick").text("✓"))
                .text(text.trim_start_matches("✓ ")),
            Shell::Version(version) => {
                let (before, after) = text.split_once(version).unwrap_or((text, ""));
                line.class("vline--out")
                    .text(before)
                    .child(span().class("vline__version").text(*version))
                    .text(after)
            }
        }
    });
    section("versions", "versions").child(
        wrap().child(head(14, &t.versions)).child(
            div()
                .class("duo duo--code")
                .child(
                    div()
                        .class("versions__windows")
                        .child(
                            reveal(div().class("window versions__term"), "up", 0)
                                .child(window_bar("zsh"))
                                .child(
                                    pre()
                                        .class("versions__body")
                                        .attr("data-reveal", "lines")
                                        .child(code().children(session)),
                                ),
                        )
                        .child(
                            reveal(div().class("window code versions__file"), "up", 120)
                                .child(window_bar("~/code/api/ferro.toml"))
                                .child(
                                    pre()
                                        .class("code__body")
                                        .attr("data-reveal", "lines")
                                        .child(code().children(file)),
                                ),
                        ),
                )
                .child(
                    div()
                        .class("versions__side")
                        .child(checklist(&t.versions_list, ""))
                        .child(command_list(&VERSION_COMMANDS))
                        .child(reveal(
                            p().class("versions__note").text(t.versions_note),
                            "up",
                            0,
                        )),
                ),
        ),
    )
}

// ----- Architecture ----------------------------------------------------------------------

fn architecture(ctx: &Ctx) -> Element {
    let t = ctx.t();
    section("architecture", "architecture").child(
        wrap().child(head(15, &t.architecture)).child(
            ol().class("modules")
                .children(MODULES.iter().zip(t.module_roles).enumerate().map(
                    |(n, (name, role))| {
                        reveal(
                            li().class("module")
                                .attr("data-glow", "")
                                .child(span().class("module__num").text(format!("{:02}", n + 1)))
                                .child(h3().text(*name))
                                .child(prose(p(), role))
                                .child(span().class("module__pulse").attr("aria-hidden", "true")),
                            "zoom",
                            0,
                        )
                        .style(format!("--i:{n};--d:{}ms", n * 45))
                    },
                )),
        ),
    )
}

// ----- Ecosystem -------------------------------------------------------------------------

fn ecosystem(ctx: &Ctx) -> Element {
    let t = ctx.t();
    let icons = [
        "terminal", "globe", "book", "hammer", "shield", "package", "window",
    ];
    section("ecosystem", "ecosystem").child(
        wrap()
            .child(head(16, &t.ecosystem))
            .child(roadmap(ctx))
            .child(
                ol().class("products").children(
                    PRODUCTS
                        .iter()
                        .zip(t.product_roles)
                        .zip(icons)
                        .enumerate()
                        .map(|(n, ((name, role), icon_name))| {
                            reveal(
                                li().class("product")
                                    .child(span().class("product__icon").child(icon(icon_name)))
                                    .child(
                                        div()
                                            .child(
                                                h3().child(
                                                    span().class("product__brand").text("FERRO "),
                                                )
                                                .text(*name),
                                            )
                                            .child(prose(p(), role)),
                                    ),
                                "left",
                                0,
                            )
                            .style(format!("--i:{n};--d:{}ms", n * 70))
                        }),
                ),
            ),
    )
}

/// The phases after the specification: their state.
fn roadmap(ctx: &Ctx) -> Element {
    let t = ctx.t();
    let last = t.roadmap.len();
    div()
        .class("roadmap")
        .child(h3().text(t.roadmap_title))
        .child(
            ol().class("roadmap__list")
                .children(
                    t.roadmap
                        .iter()
                        .enumerate()
                        .map(|(n, (phase, state, text))| {
                            reveal(
                                li().class("roadmap__item")
                                    .class_if("is-done", move || n + 1 < last)
                                    .class_if("is-now", move || n + 1 == last)
                                    .child(
                                        p().class("roadmap__head")
                                            .child(span().class("roadmap__phase").text(*phase))
                                            .child(span().class("roadmap__state").text(*state)),
                                    )
                                    .child(prose(p(), text)),
                                "up",
                                0,
                            )
                            .style(format!("--i:{n};--d:{}ms", n * 70))
                        }),
                ),
        )
}

// ----- History ---------------------------------------------------------------------------

fn history(ctx: &Ctx) -> Element {
    let t = ctx.t();
    section("history", "history").child(
        wrap().child(head(18, &t.history)).child(
            ol().class("timeline")
                .children(
                    t.history_list
                        .iter()
                        .rev()
                        .enumerate()
                        .map(|(n, (version, text))| {
                            reveal(
                                li().class("timeline__item")
                                    .child(span().class("timeline__version").text(*version))
                                    .child(prose(p(), text)),
                                "left",
                                0,
                            )
                            .style(format!("--i:{n};--d:{}ms", (n % 6) * 50))
                        }),
                ),
        ),
    )
}

// ----- Questions -------------------------------------------------------------------------

fn faq(ctx: &Ctx) -> Element {
    let t = ctx.t();
    section("faq", "faq").child(
        wrap()
            .child(head(19, &t.faq))
            .child(div().class("faq__list").children(t.faq_list.iter().map(
                |(question, answer)| {
                    details()
                        .class("faq__item")
                        .child(summary().class("faq__question").text(*question))
                        .child(prose(p().class("faq__answer"), answer))
                },
            ))),
    )
}

// ----- Platforms -------------------------------------------------------------------------

fn platforms(ctx: &Ctx) -> Element {
    let t = ctx.t();
    let icons = ["laptop", "terminal", "window"];
    section("platforms", "platforms").child(wrap().child(head(17, &t.platforms)).child(
        div().class("grid grid--three").children(
            t.platform_list.iter().zip(icons).enumerate().map(
                |(n, ((name, stage, text), icon_name))| {
                    let card = card("platform")
                        .child(div().class("platform__icon").child(icon(icon_name)))
                        .child(h3().text(*name))
                        .child(p().class("platform__stage").text(*stage))
                        .child(prose(p(), text));
                    reveal(
                        if n == 2 {
                            card.class("platform--later")
                        } else {
                            card
                        },
                        "up",
                        n * 100,
                    )
                },
            ),
        ),
    ))
}

// ----- Call to action --------------------------------------------------------------------

fn call(ctx: &Ctx) -> Element {
    let t = ctx.t();
    html::section()
        .class("call")
        .attr("data-live", "")
        .child(
            canvas()
                .class("call__canvas")
                .attr("data-forge", "embers")
                .attr("aria-hidden", "true"),
        )
        .child(
            wrap()
                .class("call__wrap")
                .child(reveal(p().class("call__brand").text("FERRO"), "up", 0))
                .child(reveal(
                    h2().class("call__title").text(t.cta_title),
                    "blur",
                    80,
                ))
                .child(reveal(p().class("call__text").text(t.cta_text), "up", 160))
                .child(
                    reveal(div().class("call__actions"), "up", 240)
                        .child(
                            a().class("btn btn--fire btn--lg")
                                .href(Route::new(ctx.lang(), PageKind::Install).href())
                                .attr("data-sparks", "")
                                .child(icon("download"))
                                .child(span().text(t.get.cta)),
                        )
                        .child(
                            a().class("btn btn--ghost btn--lg")
                                .href(Route::new(ctx.lang(), PageKind::Guide).href())
                                .child(icon("book"))
                                .child(span().text(t.guide.nav)),
                        )
                        .child(
                            a().class("btn btn--ghost btn--lg")
                                .href("#top")
                                .child(icon("up"))
                                .child(span().text(t.top)),
                        ),
                ),
        )
}

pub fn home(ctx: &Ctx) -> Page {
    let t = ctx.t();
    let software = format!(
        r#"{{"@context":"https://schema.org","@type":"SoftwareApplication","name":"FERRO","applicationCategory":"DeveloperApplication","operatingSystem":"macOS, Linux","description":{},"url":"{}{}","author":{{"@type":"Person","name":"Maxime Nathan Lestage"}}}}"#,
        json_string(t.meta_description),
        ctx.origin,
        ctx.route.path(),
    );
    let content = main()
        .class("home")
        .child(hero(ctx))
        .child(marquee(ctx))
        .child(vision(ctx))
        .child(features(ctx))
        .child(commands(ctx))
        .child(catalog(ctx))
        .child(demo(ctx))
        .child(install(ctx))
        .child(resolver(ctx))
        .child(formula(ctx))
        .child(taps(ctx))
        .child(security(ctx))
        .child(services(ctx))
        .child(performance(ctx))
        .child(bundle(ctx))
        .child(versions(ctx))
        .child(architecture(ctx))
        .child(ecosystem(ctx))
        .child(platforms(ctx))
        .child(history(ctx))
        .child(faq(ctx))
        .child(call(ctx));
    layout(ctx, t.meta_title, t.meta_description, content).seo(Seo::new().json_ld(software))
}

/// `text` as a JSON string.
fn json_string(text: &str) -> String {
    let mut out = String::with_capacity(text.len() + 2);
    out.push('"');
    for c in text.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}
