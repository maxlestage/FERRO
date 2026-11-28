//! Browser side of the terminals: types a session tick by tick.

use std::cell::Cell;

use paquets::prelude::*;
use wasm_bindgen::JsCast;
use wasm_bindgen::prelude::*;
use web_sys::{IntersectionObserver, IntersectionObserverEntry, IntersectionObserverInit};

use super::{reduced_motion, request_frame};

thread_local! {
    /// Each replay gets a number: an older animation stops when a newer one starts.
    static RUN: Cell<u32> = const { Cell::new(0) };
}

/// Milliseconds per tick.
const TICK: f64 = 36.0;

/// Types the session the first time the terminal comes into view.
pub fn start(el: &web_sys::Element, tick: State<usize>, total: usize) {
    if reduced_motion() {
        return;
    }
    let callback = Closure::<dyn FnMut(js_sys::Array, IntersectionObserver)>::new(
        move |entries: js_sys::Array, io: IntersectionObserver| {
            let visible = entries.iter().any(|e| {
                e.dyn_into::<IntersectionObserverEntry>()
                    .is_ok_and(|e| e.is_intersecting())
            });
            if visible {
                io.disconnect();
                replay(tick, total);
            }
        },
    );
    let options = IntersectionObserverInit::new();
    options.set_threshold(&JsValue::from_f64(0.3));
    if let Ok(io) =
        IntersectionObserver::new_with_options(callback.as_ref().unchecked_ref(), &options)
    {
        io.observe(el);
    }
    callback.forget();
}

/// Types the whole session again.
pub fn replay(tick: State<usize>, total: usize) {
    if reduced_motion() {
        tick.set(total);
        return;
    }
    let run = RUN.with(|r| {
        r.set(r.get() + 1);
        r.get()
    });
    tick.set(0);
    let mut start = None;
    request_frame(move |now| {
        if RUN.with(Cell::get) != run {
            return false;
        }
        let t0 = *start.get_or_insert(now);
        let n = (((now - t0) / TICK) as usize).min(total);
        if n != tick.get() {
            tick.set(n);
        }
        n < total
    });
}
