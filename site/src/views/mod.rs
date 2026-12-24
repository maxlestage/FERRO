//! Every page of the site, written with active (through Paquets' prelude).

pub mod home;
pub mod layout;
pub mod pages;

use paquets::prelude::*;

use crate::brand::icon;
use crate::i18n::{Head, Lang, Texts};
use crate::routes::{Page as PageKind, Route};

/// What a request needs to render a page.
pub struct Ctx {
    pub route: Route,
    /// Absolute origin of the site (with the base path), for canonical and Open
    /// Graph URLs, e.g. `https://maxlestage.github.io/FERRO`.
    pub origin: String,
    /// Play the opening animation (the home page, once per visit).
    pub intro: bool,
    /// The bundle of the interactive demo (its module, its binary), once built.
    pub play: Option<(String, String)>,
}

impl Ctx {
    pub fn t(&self) -> &'static Texts {
        self.route.lang.texts()
    }

    pub fn lang(&self) -> Lang {
        self.route.lang
    }

    /// A section of the home page of the current language.
    pub fn home(&self, anchor: &str) -> String {
        let home = Route::new(self.lang(), PageKind::Home).href();
        if anchor.is_empty() {
            home
        } else {
            format!("{home}#{anchor}")
        }
    }
}

/// The page of a route.
pub fn render(ctx: &Ctx) -> Page {
    match ctx.route.page {
        PageKind::Home => home::home(ctx),
        PageKind::Install => pages::install(ctx),
        PageKind::Guide => pages::guide(ctx),
        PageKind::Demo => pages::demo(ctx),
        PageKind::Legal => pages::legal(ctx),
        PageKind::Offline => pages::offline(ctx),
        PageKind::NotFound => pages::not_found(ctx),
    }
}

// ----- Small pieces ----------------------------------------------------------------------

/// Marks an element as revealed when it scrolls into view: `kind` is the movement
/// (`up`, `left`, `right`, `zoom`, `blur`), `delay` in milliseconds staggers a group.
pub fn reveal(element: Element, kind: &'static str, delay: usize) -> Element {
    let element = element.attr("data-reveal", kind);
    if delay == 0 {
        element
    } else {
        element.style(format!("--d:{delay}ms"))
    }
}

/// The heading of a section: number, label, title and lead.
pub fn head(number: usize, head: &Head) -> Element {
    div()
        .class("head")
        .child(reveal(
            p().class("eyebrow")
                .child(span().class("eyebrow__num").text(format!("{number:02}")))
                .child(span().class("eyebrow__line").attr("aria-hidden", "true"))
                .text(head.label),
            "left",
            0,
        ))
        .child(reveal(h2().class("head__title").text(head.title), "up", 80))
        .child(reveal(p().class("head__lead").text(head.lead), "up", 160))
}

/// A section of the home page.
pub fn section(id: &'static str, class: &'static str) -> Element {
    html::section()
        .id(id)
        .class("section")
        .class(class)
        .attr("data-live", "")
}

/// A text in `root`, the options it names (`--deep`) each kept on one line: a browser
/// breaks a line after a `-`.
pub fn prose(mut root: Element, text: &str) -> Element {
    let mut before = String::new();
    for (n, word) in text.split(' ').enumerate() {
        if n > 0 {
            before.push(' ');
        }
        let option = word.split_once("--").map(|(_, name)| name);
        if option.is_some_and(|name| name.starts_with(|c: char| c.is_ascii_alphabetic())) {
            root = root
                .text(std::mem::take(&mut before))
                .child(span().class("w").text(word.to_owned()));
        } else {
            before.push_str(word);
        }
    }
    root.text(before)
}

/// A list of points, each ticked in turn.
pub fn checklist(items: &[&'static str], class: &'static str) -> Element {
    ul().class("checks")
        .class(class)
        .children(items.iter().enumerate().map(|(i, item)| {
            reveal(
                li().style(format!("--i:{i}"))
                    .child(span().class("checks__box").child(icon("check")))
                    .child(prose(span(), item)),
                "left",
                0,
            )
            .style(format!("--i:{i};--d:{}ms", i * 55))
        }))
}

/// A list of shell commands, as in a terminal.
/// A command to copy: the command, and a button that copies it (the page's script;
/// without it, the command can still be selected in one go).
pub fn copy_command(command: &str, copy: &'static str, copied: &'static str) -> Element {
    div()
        .class("copycmd")
        .child(
            span()
                .class("copycmd__prompt")
                .attr("aria-hidden", "true")
                .text("$"),
        )
        .child(command_code(command))
        .child(
            button()
                .class("copycmd__btn")
                .attr("type", "button")
                .attr("data-copy", command.to_owned())
                .attr("data-copied", copied)
                .attr("aria-label", format!("{copy}: {command}"))
                .child(icon("copy"))
                .child(span().class("copycmd__label").text(copy)),
        )
}

/// A command, its words each kept on one line (an option is not cut after its `-`),
/// but for long ones (addresses), which may break anywhere; the lines break at the
/// spaces between them.
fn command_code(command: &str) -> Element {
    let mut code = code().class("copycmd__code");
    for (n, word) in command.split(' ').enumerate() {
        if n > 0 {
            code = code.text(" ");
        }
        code = if word.chars().count() <= 24 {
            code.child(span().class("w").text(word.to_owned()))
        } else {
            code.child(span().text(word.to_owned()))
        };
    }
    code
}

/// The commands that install FERRO from the site the page is on (its own channel):
/// the script, then the `PATH`, then a check.
pub fn get_commands(origin: &str) -> [String; 3] {
    [
        format!("curl -fsSL {origin}/install.sh | sh"),
        crate::data::GET_COMMANDS[1].to_owned(),
        crate::data::GET_COMMANDS[2].to_owned(),
    ]
}

pub fn command_list(commands: &[&'static str]) -> Element {
    ul().class("cli")
        .children(commands.iter().enumerate().map(|(i, command)| {
            reveal(
                li().child(span().class("cli__prompt").text("$"))
                    .child(prose(code(), command)),
                "up",
                i * 70,
            )
        }))
}

/// Each letter rises in turn (CSS); `offset` chains several texts.
pub fn split(text: &str, offset: usize) -> Element {
    let mut root = span()
        .class("split")
        .attr("aria-label", text.to_owned())
        .attr("role", "text");
    let words: Vec<&str> = text.split(' ').collect();
    // The index of the first letter of each word: one more per letter, and per space.
    let mut next = offset;
    let starts: Vec<usize> = words
        .iter()
        .map(|word| {
            let start = next;
            next += word.chars().count() + 1;
            start
        })
        .collect();
    for (w, (word, start)) in words.iter().zip(starts).enumerate() {
        let letters = word.chars().enumerate().map(|(n, c)| {
            span()
                .class("ch")
                .style(format!("--i:{}", start + n))
                .text(c.to_string())
        });
        root = root.child(
            span()
                .class("word")
                .attr("aria-hidden", "true")
                .children(letters),
        );
        if w + 1 < words.len() {
            root = root.text(" ");
        }
    }
    root
}
