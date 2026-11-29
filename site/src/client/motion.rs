//! Page motion that CSS cannot do alone: scroll reveals, the progress bar, the
//! navigation that hides, counters, the menu, cards lit by the pointer, sparks under
//! the finger, scrambled hashes and the language of static hosts. Everything degrades
//! to a static page.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use paquets::prelude::State;
use wasm_bindgen::JsCast;
use web_sys::{Element, HtmlElement, KeyboardEvent, PointerEvent};

use super::{
    all, document, later, matches, observe, on, on_passive, random, reduced_motion, request_frame,
    root, viewport_height, window,
};
use crate::i18n::Lang;
use crate::routes::link;

thread_local! {
    /// The state of the menu button (the `burger` island), to close it from here.
    static MENU: Cell<Option<State<bool>>> = const { Cell::new(None) };
    /// The card lit by the pointer.
    static LIT: RefCell<Option<Element>> = const { RefCell::new(None) };
}

pub fn init() {
    let root = root();
    if pick_language() {
        return;
    }
    intro(&root);
    live();
    reveals();
    // Only now may the CSS hide what is not revealed yet, and pause what is off
    // screen: what is already on screen was marked just above, so nothing blinks.
    let _ = root.class_list().add_1("js");
    scroll_state(&root);
    counters();
    menu_events();
    copy_buttons();
    glow();
    sparks();
    scramble();
    if matches("(hover: hover) and (pointer: fine)") && !reduced_motion() {
        tilt();
    }
}

fn set(el: &HtmlElement, name: &str, value: &str) {
    let _ = el.style().set_property(name, value);
}

fn on_screen(el: &Element, height: f64) -> bool {
    let rect = el.get_bounding_client_rect();
    rect.top() < height && rect.bottom() > 0.0
}

/// A static host cannot read `Accept-Language`: the page marked `data-pick-language`
/// goes to the language of the browser by itself. Returns `true` when it leaves.
fn pick_language() -> bool {
    let Some(target) = all("[data-pick-language]")
        .first()
        .and_then(|el| el.get_attribute("data-pick-language"))
    else {
        return false;
    };
    let navigator = window().navigator();
    let mut tags: Vec<String> = navigator
        .languages()
        .iter()
        .filter_map(|l| l.as_string())
        .collect();
    tags.extend(navigator.language());
    let lang = tags
        .iter()
        .find_map(|tag| Lang::from_tag(tag))
        .unwrap_or(Lang::En);
    let url = link(&format!("/{}/{target}", lang.code()));
    window().location().replace(&url).is_ok()
}

/// The opening animation plays once per browser session: on the next home pages it
/// gets out of the way at once. A tap also skips it.
fn intro(root: &HtmlElement) {
    let loaders = all(".loader");
    if loaders.is_empty() {
        return;
    }
    let storage = window().session_storage().ok().flatten();
    let seen = storage
        .as_ref()
        .and_then(|s| s.get_item("ferro-intro").ok().flatten())
        .is_some();
    if seen {
        let _ = root.class_list().add_1("intro-seen");
    } else if let Some(storage) = storage {
        let _ = storage.set_item("ferro-intro", "1");
    }
    for loader in loaders {
        let root = root.clone();
        on(&loader, "pointerdown", move |_: web_sys::Event| {
            let _ = root.class_list().add_1("intro-seen");
        });
    }
}

/// `[data-live]` sections only animate while they are on screen.
fn live() {
    let height = viewport_height();
    for el in all("[data-live]") {
        if on_screen(&el, height) {
            let _ = el.class_list().add_1("live");
        }
    }
    observe("[data-live]", "80px 0px 80px 0px", 0.0, |entry, _| {
        let _ = entry
            .target()
            .class_list()
            .toggle_with_force("live", entry.is_intersecting());
    });
}

/// `[data-reveal]` elements come in when they scroll into view.
fn reveals() {
    let height = viewport_height();
    for el in all("[data-reveal]") {
        let rect = el.get_bounding_client_rect();
        if rect.top() < height * 0.94 && rect.bottom() > 0.0 {
            let _ = el.class_list().add_1("in");
        }
    }
    observe(
        "[data-reveal]:not(.in)",
        "0px 0px -7% 0px",
        0.0,
        |entry, io| {
            if entry.is_intersecting() {
                let target = entry.target();
                let _ = target.class_list().add_1("in");
                io.unobserve(&target);
            }
        },
    );
}

/// The progress bar, the navigation (solid once the page moved, hidden while it goes
/// down), the link of the section on screen, and the safety net of the reveals.
fn scroll_state(root: &HtmlElement) {
    let nav = all("#nav").into_iter().next();
    let hero = all(".hero").into_iter().next();
    let spies = all("[data-spy]");
    let sections: Vec<(String, HtmlElement)> = spies
        .iter()
        .filter_map(|link| {
            let id = link.get_attribute("data-spy")?;
            let section = all(&format!("#{id}")).into_iter().next()?;
            Some((id, section))
        })
        .collect();
    let last = Rc::new(Cell::new(0.0_f64));
    let root = root.clone();
    let update = move || {
        let y = window().scroll_y().unwrap_or(0.0);
        let height = viewport_height();
        let total = f64::from(root.scroll_height()) - height;
        let progress = if total > 0.0 {
            (y / total).clamp(0.0, 1.0)
        } else {
            0.0
        };
        set(&root, "--scroll", &format!("{progress:.4}"));
        if let Some(nav) = &nav {
            let list = nav.class_list();
            let _ = list.toggle_with_force("nav--solid", y > 12.0);
            let down = y > last.get() + 4.0;
            let up = y < last.get() - 4.0;
            if y < 120.0 || up {
                let _ = list.remove_1("nav--hidden");
            } else if down {
                let _ = list.add_1("nav--hidden");
            }
        }
        last.set(y);
        if let Some(hero) = &hero {
            let depth = (y / f64::from(hero.offset_height().max(1))).clamp(0.0, 1.0);
            set(hero, "--hs", &format!("{depth:.3}"));
        }
        // The section whose top passed the upper third of the screen.
        let mut current = None;
        for (id, section) in &sections {
            if section.get_bounding_client_rect().top() < height * 0.35 {
                current = Some(id.as_str());
            }
        }
        for link in &spies {
            let active = link.get_attribute("data-spy").as_deref() == current;
            let _ = link.class_list().toggle_with_force("is-active", active);
        }
        // Safari on iOS can miss an intersection while the page scrolls with
        // momentum: what is on screen is revealed anyway.
        for el in all("[data-reveal]:not(.in)") {
            if on_screen(&el, height) {
                let _ = el.class_list().add_1("in");
            }
        }
    };
    update();
    let update = Rc::new(update);
    let ticking = Rc::new(Cell::new(false));
    for event in ["scroll", "resize"] {
        let (update, ticking) = (update.clone(), ticking.clone());
        on_passive(&window(), event, move |_: web_sys::Event| {
            if ticking.replace(true) {
                return;
            }
            let (update, ticking) = (update.clone(), ticking.clone());
            request_frame(move |_| {
                ticking.set(false);
                update();
                false
            });
        });
    }
}

/// `[data-count]` numbers count up to their value when they come into view (a zero
/// counts down to it).
fn counters() {
    if reduced_motion() {
        return;
    }
    observe("[data-count]", "0px 0px -6% 0px", 0.0, |entry, io| {
        if !entry.is_intersecting() {
            return;
        }
        let el = entry.target();
        io.unobserve(&el);
        let Some(target) = el
            .get_attribute("data-count")
            .and_then(|v| v.parse::<f64>().ok())
        else {
            return;
        };
        let from = if target == 0.0 { 9.0 } else { 0.0 };
        let mut start = None;
        request_frame(move |now| {
            let t = ((now - *start.get_or_insert(now)) / 1500.0).min(1.0);
            let eased = 1.0 - (1.0 - t).powi(4);
            let value = from + (target - from) * eased;
            el.set_text_content(Some(&format!("{value:.0}")));
            t < 1.0
        });
    });
}

/// Called by the `burger` island when it mounts.
pub fn menu_state(open: State<bool>) {
    MENU.with(|m| m.set(Some(open)));
}

/// Opens or closes the menu.
pub fn menu(open: bool) {
    let _ = root().class_list().toggle_with_force("menu-open", open);
}

fn close_menu() {
    if let Some(open) = MENU.with(Cell::get) {
        open.set(false);
    }
    menu(false);
}

/// The buttons that copy a command (`data-copy`): to the clipboard, then they say
/// so (`data-copied`) for a moment. Without a clipboard (a page not served over
/// HTTPS), the command is selected instead, ready for a copy by hand.
fn copy_buttons() {
    for button in all("[data-copy]") {
        let target = button.clone();
        on(&button, "click", move |_: web_sys::Event| {
            let text = target.get_attribute("data-copy").unwrap_or_default();
            let navigator = window().navigator();
            let copied = js_sys::Reflect::has(&navigator, &"clipboard".into()).unwrap_or(false);
            if copied {
                let _ = navigator.clipboard().write_text(&text);
            } else if let Some(code) = target
                .parent_element()
                .and_then(|parent| parent.query_selector(".copycmd__code").ok().flatten())
                && let Ok(Some(selection)) = window().get_selection()
            {
                let _ = selection.select_all_children(&code);
                return;
            }
            let label = target.query_selector(".copycmd__label").ok().flatten();
            let before = label
                .as_ref()
                .and_then(|l| l.text_content())
                .unwrap_or_default();
            if let Some(label) = &label {
                label.set_text_content(target.get_attribute("data-copied").as_deref());
            }
            let _ = target.class_list().add_1("is-copied");
            let (target, label) = (target.clone(), label);
            let restore = wasm_bindgen::closure::Closure::once_into_js(move || {
                let _ = target.class_list().remove_1("is-copied");
                if let Some(label) = label {
                    label.set_text_content(Some(&before));
                }
            });
            let _ = window().set_timeout_with_callback_and_timeout_and_arguments_0(
                restore.unchecked_ref(),
                1800,
            );
        });
    }
}

/// The menu closes when a link is followed, on Escape, and when the screen becomes
/// wide enough for the full navigation.
fn menu_events() {
    for link in all("[data-menu-link]") {
        on(&link, "click", |_: web_sys::Event| close_menu());
    }
    on(&document(), "keydown", |e: KeyboardEvent| {
        if e.key() == "Escape" {
            close_menu();
        }
    });
    on_passive(&window(), "resize", |_: web_sys::Event| {
        if matches("(min-width: 1100px)") {
            close_menu();
        }
    });
}

/// The closest `[selector]` ancestor of the target of an event.
fn closest(event: &web_sys::Event, selector: &str) -> Option<Element> {
    event
        .target()?
        .dyn_into::<Element>()
        .ok()?
        .closest(selector)
        .ok()
        .flatten()
}

/// `[data-glow]` cards are lit where the pointer, or the finger, is.
fn glow() {
    let light = |e: &PointerEvent| {
        let card = closest(e, "[data-glow]");
        LIT.with(|lit| {
            let mut lit = lit.borrow_mut();
            if *lit != card {
                if let Some(old) = lit.as_ref() {
                    let _ = old.class_list().remove_1("is-lit");
                }
                if let Some(new) = &card {
                    let _ = new.class_list().add_1("is-lit");
                }
                *lit = card.clone();
            }
        });
        if let Some(card) = card.and_then(|c| c.dyn_into::<HtmlElement>().ok()) {
            let rect = card.get_bounding_client_rect();
            set(
                &card,
                "--mx",
                &format!("{:.0}px", f64::from(e.client_x()) - rect.left()),
            );
            set(
                &card,
                "--my",
                &format!("{:.0}px", f64::from(e.client_y()) - rect.top()),
            );
        }
    };
    on_passive(&document(), "pointermove", move |e: PointerEvent| light(&e));
    on_passive(&document(), "pointerdown", move |e: PointerEvent| light(&e));
    for event in ["pointerup", "pointercancel"] {
        on_passive(&document(), event, |e: PointerEvent| {
            if e.pointer_type() == "mouse" {
                return;
            }
            // A finger leaves no hover behind: the light fades after the tap.
            later(650, || {
                LIT.with(|lit| {
                    if let Some(old) = lit.borrow_mut().take() {
                        let _ = old.class_list().remove_1("is-lit");
                    }
                });
            });
        });
    }
}

/// Sparks fly from `[data-sparks]` buttons when they are pressed.
fn sparks() {
    if reduced_motion() {
        return;
    }
    on_passive(&document(), "pointerdown", |e: PointerEvent| {
        if closest(&e, "[data-sparks]").is_none() {
            return;
        }
        let Some(body) = document().body() else {
            return;
        };
        for _ in 0..14 {
            let Ok(spark) = document().create_element("span") else {
                return;
            };
            let Ok(spark) = spark.dyn_into::<HtmlElement>() else {
                return;
            };
            spark.set_class_name("spark");
            let angle = random() * std::f64::consts::TAU;
            let distance = 40.0 + random() * 90.0;
            set(&spark, "left", &format!("{}px", e.client_x()));
            set(&spark, "top", &format!("{}px", e.client_y()));
            set(&spark, "--dx", &format!("{:.0}px", angle.cos() * distance));
            set(
                &spark,
                "--dy",
                &format!("{:.0}px", angle.sin() * distance - 30.0),
            );
            let _ = body.append_child(&spark);
            later(750, move || spark.remove());
        }
    });
}

/// `[data-scramble]` hashes are recomputed before the eyes: the characters roll, then
/// settle from left to right, again every few seconds while they are on screen.
fn scramble() {
    if reduced_motion() {
        return;
    }
    const HEX: &[u8] = b"0123456789abcdef";
    for el in all("[data-scramble]") {
        let Some(text) = el.get_attribute("data-scramble") else {
            continue;
        };
        let visible = Rc::new(Cell::new(false));
        let running = Rc::new(Cell::new(false));
        let cycle = {
            let (el, visible, running) = (el.clone(), visible.clone(), running.clone());
            move || {
                if running.replace(true) {
                    return;
                }
                let (el, text, visible, running) =
                    (el.clone(), text.clone(), visible.clone(), running.clone());
                let mut start = None;
                request_frame(move |now| {
                    if !visible.get() {
                        el.set_text_content(Some(&text));
                        running.set(false);
                        return false;
                    }
                    // 1.1 s of rolling, 3.4 s still.
                    let t = (now - *start.get_or_insert(now)) % 4500.0;
                    let settled = ((t / 1100.0) * text.chars().count() as f64) as usize;
                    let shown: String = text
                        .chars()
                        .enumerate()
                        .map(|(i, c)| {
                            // What is not a digit (the `…` of a shortened digest) stays.
                            if i < settled || !c.is_ascii_hexdigit() {
                                c
                            } else {
                                HEX[(random() * 16.0) as usize % 16] as char
                            }
                        })
                        .collect();
                    el.set_text_content(Some(&shown));
                    true
                });
            }
        };
        let target: Element = el.into();
        let cycle = Rc::new(cycle);
        // One observer per element: its closure owns the state of that element.
        use wasm_bindgen::prelude::*;
        use web_sys::{IntersectionObserver, IntersectionObserverEntry};
        let callback = Closure::<dyn Fn(js_sys::Array)>::new(move |entries: js_sys::Array| {
            for entry in entries.iter() {
                if let Ok(entry) = entry.dyn_into::<IntersectionObserverEntry>() {
                    visible.set(entry.is_intersecting());
                    if entry.is_intersecting() {
                        cycle();
                    }
                }
            }
        });
        if let Ok(io) = IntersectionObserver::new(callback.as_ref().unchecked_ref()) {
            io.observe(&target);
        }
        callback.forget();
    }
}

/// `[data-tilt]` elements lean towards the cursor.
fn tilt() {
    for el in all("[data-tilt]") {
        let target = el.clone();
        on_passive(&el, "pointermove", move |e: PointerEvent| {
            let rect = target.get_bounding_client_rect();
            let x = (f64::from(e.client_x()) - rect.left()) / rect.width().max(1.0) - 0.5;
            let y = (f64::from(e.client_y()) - rect.top()) / rect.height().max(1.0) - 0.5;
            set(&target, "--ry", &format!("{:.2}deg", x * 7.0));
            set(&target, "--rx", &format!("{:.2}deg", -y * 6.0));
        });
        let target = el.clone();
        on_passive(&el, "pointerleave", move |_: PointerEvent| {
            set(&target, "--rx", "0deg");
            set(&target, "--ry", "0deg");
        });
    }
}
