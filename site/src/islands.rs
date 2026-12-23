//! The interactive parts of the site. Each island renders on the server like any view
//! and, compiled to WebAssembly, hydrates in the browser from the same code.

use paquets::prelude::*;

use crate::data::{CATALOG, COMMANDS, Command, Kind, Line, Package};
use crate::i18n::Lang;

/// Every island, registered under the name used by [`island`].
pub const ISLANDS: [(&str, paquets::active::IslandFn); 4] = [
    ("burger", burger),
    ("catalog", catalog),
    ("console", console),
    ("explorer", explorer),
];

fn lang(props: &str) -> Lang {
    Lang::parse(props).unwrap_or(Lang::En)
}

// ----- The typed sessions --------------------------------------------------------------

/// Ticks between the end of the command and its first line of output.
const PAUSE: usize = 9;

/// How long a line stays "in progress" before the next one.
fn cost(line: &Line) -> usize {
    match line.0 {
        Kind::Step => 10,
        Kind::Sum => 6,
        _ => 4,
    }
}

/// The number of ticks of the whole session of a command.
pub fn total(command: &Command) -> usize {
    command.run.chars().count() + PAUSE + command.out.iter().map(cost).sum::<usize>()
}

fn line(kind: Kind, text: &'static str, busy: bool) -> Element {
    let row = div().class("term__line");
    match kind {
        Kind::Brand => row.class("term__line--brand").text(text),
        Kind::Step => {
            let row = row
                .class("term__line--step")
                .child(span().class("term__spin").attr("aria-hidden", "true"))
                .child(span().text(text));
            if busy { row.class("is-busy") } else { row }
        }
        Kind::Ok => row
            .class("term__line--ok")
            .child(span().class("term__tick").text("✓"))
            .child(span().text(text)),
        Kind::Text => row.text(text),
        Kind::Dim => row.class("term__line--dim").text(text),
        Kind::Sum => row.class("term__line--sum").text(text),
    }
}

fn prompt() -> Element {
    span().class("term__prompt").text("$")
}

fn caret() -> Element {
    span().class("caret").attr("aria-hidden", "true")
}

/// What the terminal shows at `tick`: the command typed so far, then its output line
/// by line.
fn rows(command: &Command, tick: usize) -> Vec<Node> {
    let typed_all = command.run.chars().count();
    let typed: String = command.run.chars().take(tick).collect();
    let mut first = div()
        .class("term__line term__line--cmd")
        .child(prompt())
        .child(span().class("term__cmd").text(typed));
    if tick < typed_all + PAUSE {
        first = first.child(caret());
    }
    let mut out: Vec<Node> = vec![first.into()];
    let mut start = typed_all + PAUSE;
    for l in command.out {
        if tick < start {
            break;
        }
        let end = start + cost(l);
        out.push(line(l.0, l.1, tick < end).into());
        start = end;
    }
    if tick >= start {
        out.push(
            div()
                .class("term__line term__line--cmd")
                .child(prompt())
                .child(caret())
                .into(),
        );
    }
    out
}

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

// ----- Hero terminal ---------------------------------------------------------------------

/// The terminal of the hero: `ferro install ripgrep fd bat`, typed when it comes into
/// view. The server renders the finished session (readable without WebAssembly).
pub fn console(props: &str) -> Node {
    let t = lang(props).texts();
    let command = &COMMANDS[0];
    let total = total(command);
    let tick = use_state(total);
    div()
        .class("window term")
        .on_mount(move |_el| {
            #[cfg(target_arch = "wasm32")]
            crate::client::console::start(_el, tick, total);
        })
        .child(
            window_bar(t.term_title).child(
                button()
                    .class("term__replay")
                    .attr("type", "button")
                    .class_if("is-visible", move || tick.get() >= total)
                    .on_click(move |_| {
                        #[cfg(target_arch = "wasm32")]
                        crate::client::console::replay(tick, total);
                    })
                    .text(t.term_replay),
            ),
        )
        .child(
            div()
                .class("term__body")
                .attr("role", "img")
                .attr("aria-label", command.run)
                .children_dyn(move || rows(command, tick.get())),
        )
        .into()
}

// ----- Commands explorer -----------------------------------------------------------------

/// The eighteen commands: choosing one shows what it does and plays its session.
pub fn explorer(props: &str) -> Node {
    let t = lang(props).texts();
    let selected = use_state(0usize);
    let tick = use_state(total(&COMMANDS[0]));
    let chips = COMMANDS.iter().enumerate().map(move |(index, command)| {
        button()
            .class("cmd")
            .attr("type", "button")
            .style(format!("--i:{index}"))
            .class_if("is-active", move || selected.get() == index)
            .attr_dyn("aria-pressed", move || {
                (selected.get() == index).to_string()
            })
            .on_click(move |_| {
                selected.set(index);
                tick.set(total(&COMMANDS[index]));
                #[cfg(target_arch = "wasm32")]
                crate::client::console::replay(tick, total(&COMMANDS[index]));
            })
            .text(command.name)
    });
    div()
        .class("explorer")
        .child(
            div()
                .class("explorer__list")
                .attr("role", "group")
                .attr("aria-label", t.commands_aria)
                .children(chips),
        )
        .child(
            div()
                .class("explorer__stage")
                .child(
                    div()
                        .class("explorer__about")
                        .child(
                            code().class("explorer__name").text_dyn(move || {
                                format!("ferro {}", COMMANDS[selected.get()].name)
                            }),
                        )
                        .child(
                            p().class("explorer__text")
                                .attr("aria-live", "polite")
                                .text_dyn(move || t.command_list[selected.get()].to_owned()),
                        ),
                )
                .child(
                    div()
                        .class("window term term--explorer")
                        .child(window_bar(t.term_title).child(
                            span().class("explorer__count").text_dyn(move || {
                                format!("{:02}/{}", selected.get() + 1, COMMANDS.len())
                            }),
                        ))
                        .child(
                            div()
                                .class("term__body")
                                .children_dyn(move || rows(&COMMANDS[selected.get()], tick.get())),
                        ),
                )
                .child(p().class("note").text(t.preview)),
        )
        .into()
}

// ----- Catalog ---------------------------------------------------------------------------

/// Whether a package matches a search: its name, description, categories or commands.
pub fn matches(package: &Package, query: &str) -> bool {
    let query = query.trim().to_lowercase();
    query.is_empty()
        || package.name.contains(&query)
        || package.description.to_lowercase().contains(&query)
        || package.categories.iter().any(|c| c.contains(&query))
        || package.commands.iter().any(|c| c.contains(&query))
}

/// The description of a package in the language of `t`: its translation, or the
/// formula's own.
pub fn description(t: &crate::i18n::Texts, package: &Package) -> &'static str {
    t.catalog_descriptions
        .iter()
        .find(|(name, _)| *name == package.name)
        .map_or(package.description, |(_, text)| text)
}

/// The name of a platform of a formula (`macos x86_64`), as people say it.
fn platform_name(platform: &str) -> &'static str {
    match platform {
        "macos x86_64" => "macOS Intel",
        "macos aarch64" => "macOS Apple Silicon",
        "linux x86_64" => "Linux x86_64",
        "linux aarch64" => "Linux ARM64",
        _ => "",
    }
}

/// The official catalog, with a search. The server renders every package (readable
/// without WebAssembly); in the browser, typing hides those that do not match.
pub fn catalog(props: &str) -> Node {
    let t = lang(props).texts();
    let query = use_state(String::new());
    let shown = move || {
        let query = query.get();
        let lower = query.trim().to_lowercase();
        CATALOG
            .iter()
            .filter(|p| matches(p, &query) || description(t, p).to_lowercase().contains(&lower))
            .count()
    };
    let cards = CATALOG.iter().map(move |package| {
        let built: Vec<&str> = package.built.iter().map(|p| platform_name(p)).collect();
        let mut card = li()
            .class("pkg")
            .class_if("is-hidden", move || {
                let query = query.get();
                !(matches(package, &query)
                    || description(t, package)
                        .to_lowercase()
                        .contains(&query.trim().to_lowercase()))
            })
            .child(
                div()
                    .class("pkg__head")
                    .child(h3().class("pkg__name").text(package.name))
                    .child(span().class("pkg__version").text(package.version)),
            )
            .child(p().class("pkg__text").text(description(t, package)))
            .child(
                p().class("pkg__meta")
                    .child(code().text(format!("ferro install {}", package.name))),
            )
            .child(
                p().class("pkg__meta pkg__meta--dim")
                    .child(span().class("pkg__fact").text(format!(
                        "{} {}",
                        t.catalog_commands,
                        package.commands.join(", ")
                    )))
                    .text(" · ")
                    .child(
                        span()
                            .class("pkg__fact")
                            .text(format!("{} {}", t.catalog_license, package.license)),
                    ),
            );
        if !built.is_empty() {
            card = card.child(p().class("pkg__built").text(format!(
                "{} {}",
                t.catalog_built,
                built.join(", ")
            )));
        }
        card
    });
    div()
        .class("catalog")
        .child(
            div()
                .class("catalog__bar")
                .child(
                    input()
                        .class("catalog__search")
                        .attr("type", "search")
                        .attr("placeholder", t.catalog_search)
                        .attr("aria-label", t.catalog_search)
                        .attr("aria-controls", "catalog-list")
                        .on_input(move |event| query.set(event.value())),
                )
                .child(
                    p().class("catalog__count")
                        .attr("aria-live", "polite")
                        .text_dyn(move || {
                            format!("{} / {} {}", shown(), CATALOG.len(), t.catalog_packages)
                        }),
                ),
        )
        .child(
            ul().class("catalog__list")
                .attr("id", "catalog-list")
                .children(cards),
        )
        .child(
            p().class("catalog__empty")
                .class_if("is-hidden", move || shown() > 0)
                .text(t.catalog_empty),
        )
        .into()
}

// ----- Menu button -----------------------------------------------------------------------

/// The button of the navigation on small screens: opens and closes the menu.
pub fn burger(props: &str) -> Node {
    let t = lang(props).texts();
    let open = use_state(false);
    button()
        .class("burger")
        .attr("type", "button")
        .attr("aria-label", t.menu)
        .attr("aria-controls", "menu")
        .attr_dyn("aria-expanded", move || open.get().to_string())
        .class_if("is-open", move || open.get())
        .on_mount(move |_el| {
            #[cfg(target_arch = "wasm32")]
            crate::client::motion::menu_state(open);
        })
        .on_click(move |_| {
            open.update(|o| *o = !*o);
            #[cfg(target_arch = "wasm32")]
            crate::client::motion::menu(open.get());
        })
        .child(span())
        .child(span())
        .child(span())
        .into()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn text(nodes: Vec<Node>) -> String {
        Node::Fragment(nodes).render()
    }

    #[test]
    fn a_session_types_the_command_then_prints_each_line() {
        let command = &COMMANDS[0];
        let typed = command.run.chars().count();
        let start = text(rows(command, 0));
        assert!(start.contains("caret") && !start.contains("ferro"));
        let half = text(rows(command, 5));
        assert!(half.contains(">ferro<"), "{half}");
        // The first step is in progress right after the pause.
        let busy = text(rows(command, typed + PAUSE + 5));
        assert!(busy.contains("is-busy") && busy.contains("Resolving packages..."));
        let end = text(rows(command, total(command)));
        assert!(end.contains("3 packages installed successfully."));
        assert!(!end.contains("is-busy"));
        assert_eq!(end.matches("term__tick").count(), 3);
    }

    #[test]
    fn every_command_has_a_session() {
        assert_eq!(COMMANDS.len(), 18);
        for command in &COMMANDS {
            assert!(command.run.starts_with("ferro "), "{}", command.name);
            assert!(command.run.contains(command.name), "{}", command.name);
            assert!(!command.out.is_empty(), "{}", command.name);
        }
    }

    /// Offered, or withdrawn since: this text is not to be written again that day.
    fn is_known(name: &str) -> bool {
        CATALOG.iter().any(|p| p.name == name) || crate::data::WITHDRAWN.contains(&name)
    }

    #[test]
    fn every_package_is_described_in_every_language() {
        for lang in crate::i18n::Lang::ALL {
            let t = lang.texts();
            // In English, only a few differ from those of the formulas.
            for (name, _) in t.catalog_descriptions {
                assert!(is_known(name), "{name}");
            }
            if lang == Lang::En {
                continue;
            }
            for package in &CATALOG {
                assert_ne!(
                    description(t, package),
                    package.description,
                    "{} in {}",
                    package.name,
                    lang.code()
                );
            }
        }
    }

    #[test]
    fn the_catalog_is_the_official_registry_and_can_be_searched() {
        assert!(CATALOG.len() + crate::data::WITHDRAWN.len() >= 123);
        for name in ["ripgrep", "fzf", "go", "uv", "tree"] {
            assert!(is_known(name), "{name}");
        }
        let find = |q: &str| -> Vec<&str> {
            CATALOG
                .iter()
                .filter(|p| matches(p, q))
                .map(|p| p.name)
                .collect()
        };
        assert_eq!(find("").len(), CATALOG.len());
        assert!(find("zzz-nothing").is_empty());
        for package in &CATALOG {
            let words = package.categories.iter().chain(package.commands);
            for word in words {
                let found = find(&word.to_uppercase());
                assert!(found.contains(&package.name), "{} {word}", package.name);
            }
        }
        // Built from source where no binary is published.
        if let Some(tree) = CATALOG.iter().find(|p| p.name == "tree") {
            assert_eq!(tree.built.len(), 4);
        }
        let html = island("catalog", "fr", catalog).render();
        assert!(
            html.contains(&format!("ferro install {}", CATALOG[0].name))
                && html.contains("macOS Intel"),
            "catalog"
        );
        assert!(html.contains(&format!("{} / {}", CATALOG.len(), CATALOG.len())));
    }

    #[test]
    fn islands_render_on_the_server() {
        let html = island("explorer", "fr", explorer).render();
        assert!(html.contains("Installer un logiciel"));
        assert!(html.contains("ferro install ripgrep fd bat"));
        assert!(html.contains("01/18"));
        let html = island("console", "es", console).render();
        assert!(html.contains("Repetir"));
    }
}
