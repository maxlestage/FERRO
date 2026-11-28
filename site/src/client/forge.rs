//! The forge, drawn in 2D on a canvas: embers rising from the fire, and a
//! constellation of packages linked by their dependencies that the pointer heats up.
//! `<canvas data-forge="hero">` draws both, `data-forge="embers"` the embers only.

use std::cell::RefCell;
use std::f64::consts::TAU;
use std::rc::Rc;

use wasm_bindgen::JsCast;
use web_sys::{CanvasRenderingContext2d, HtmlCanvasElement, PointerEvent};

use super::{all, on, on_passive, random, reduced_motion, request_frame, window};

struct Ember {
    x: f64,
    y: f64,
    vx: f64,
    vy: f64,
    age: f64,
    life: f64,
    size: f64,
    /// Sparks struck by the pointer fall; embers rise.
    spark: bool,
}

struct Star {
    x: f64,
    y: f64,
    vx: f64,
    vy: f64,
    size: f64,
    heat: f64,
}

struct Forge {
    canvas: HtmlCanvasElement,
    ctx: CanvasRenderingContext2d,
    constellation: bool,
    width: f64,
    height: f64,
    embers: Vec<Ember>,
    stars: Vec<Star>,
    pointer: Option<(f64, f64)>,
    last: f64,
    spawn: f64,
    visible: bool,
    running: bool,
}

fn between(low: f64, high: f64) -> f64 {
    low + random() * (high - low)
}

impl Forge {
    /// Matches the canvas to its box and to the density of the screen.
    fn resize(&mut self) {
        let rect = self.canvas.get_bounding_client_rect();
        let ratio = window().device_pixel_ratio().clamp(1.0, 2.0);
        self.width = rect.width().max(1.0);
        self.height = rect.height().max(1.0);
        self.canvas.set_width((self.width * ratio) as u32);
        self.canvas.set_height((self.height * ratio) as u32);
        let _ = self.ctx.set_transform(ratio, 0.0, 0.0, ratio, 0.0, 0.0);
        if self.constellation {
            let wanted = ((self.width * self.height / 21_000.0) as usize).clamp(14, 46);
            self.stars.truncate(wanted);
            while self.stars.len() < wanted {
                self.stars.push(Star {
                    x: between(0.0, self.width),
                    y: between(0.0, self.height),
                    vx: between(-9.0, 9.0),
                    vy: between(-9.0, 9.0),
                    size: between(1.2, 2.8),
                    heat: 0.0,
                });
            }
        }
    }

    fn ember(&self) -> Ember {
        Ember {
            x: between(0.0, self.width),
            y: self.height + 6.0,
            vx: between(-14.0, 14.0),
            vy: -between(26.0, 84.0),
            age: 0.0,
            life: between(3.0, 7.5),
            size: between(0.8, 2.6),
            spark: false,
        }
    }

    fn sparks(&mut self, x: f64, y: f64, count: usize) {
        for _ in 0..count {
            let angle = between(0.0, TAU);
            let speed = between(40.0, 190.0);
            self.embers.push(Ember {
                x,
                y,
                vx: angle.cos() * speed,
                vy: angle.sin() * speed - 60.0,
                age: 0.0,
                life: between(0.5, 1.1),
                size: between(0.8, 2.2),
                spark: true,
            });
        }
    }

    fn step(&mut self, dt: f64) {
        // About one ember per second for every 70 px of width (twice that without
        // the constellation), never more than 140 at once.
        let rate = self.width / if self.constellation { 70.0 } else { 34.0 };
        self.spawn += dt * rate;
        while self.spawn >= 1.0 {
            self.spawn -= 1.0;
            if self.embers.len() < 140 {
                let ember = self.ember();
                self.embers.push(ember);
            }
        }
        for e in &mut self.embers {
            e.age += dt;
            if e.spark {
                e.vy += 260.0 * dt;
            } else {
                e.vx += (e.age * 2.3 + e.x * 0.01).sin() * 9.0 * dt;
            }
            e.x += e.vx * dt;
            e.y += e.vy * dt;
        }
        self.embers.retain(|e| e.age < e.life && e.y > -20.0);

        let (w, h) = (self.width, self.height);
        for s in &mut self.stars {
            s.x += s.vx * dt;
            s.y += s.vy * dt;
            if s.x < -20.0 {
                s.x = w + 20.0;
            } else if s.x > w + 20.0 {
                s.x = -20.0;
            }
            if s.y < -20.0 {
                s.y = h + 20.0;
            } else if s.y > h + 20.0 {
                s.y = -20.0;
            }
            let near = self.pointer.map_or(0.0, |(px, py)| {
                let d = ((s.x - px).powi(2) + (s.y - py).powi(2)).sqrt();
                (1.0 - d / 170.0).max(0.0)
            });
            s.heat += (near - s.heat) * (dt * 5.0).min(1.0);
        }
    }

    fn draw(&self) {
        let ctx = &self.ctx;
        ctx.clear_rect(0.0, 0.0, self.width, self.height);
        let _ = ctx.set_global_composite_operation("lighter");

        // The dependencies: a line between two packages that are close enough.
        let reach = 132.0;
        ctx.set_line_width(1.0);
        ctx.set_stroke_style_str("#ff8a2f");
        for (i, a) in self.stars.iter().enumerate() {
            for b in &self.stars[i + 1..] {
                let d = ((a.x - b.x).powi(2) + (a.y - b.y).powi(2)).sqrt();
                if d < reach {
                    let heat = a.heat.max(b.heat);
                    ctx.set_global_alpha((1.0 - d / reach) * (0.16 + heat * 0.7));
                    ctx.begin_path();
                    ctx.move_to(a.x, a.y);
                    ctx.line_to(b.x, b.y);
                    ctx.stroke();
                }
            }
        }
        // The packages: small squares, like crates.
        for s in &self.stars {
            let size = s.size * (1.0 + s.heat * 1.4);
            ctx.set_global_alpha(0.4 + s.heat * 0.6);
            ctx.set_fill_style_str(if s.heat > 0.4 { "#ffd89a" } else { "#ffb23f" });
            ctx.fill_rect(s.x - size, s.y - size, size * 2.0, size * 2.0);
        }
        // The embers, from yellow to red as they cool down.
        for e in &self.embers {
            let life = e.age / e.life;
            let flicker = 0.75 + 0.25 * (e.age * 11.0 + e.x).sin();
            ctx.set_global_alpha(((1.0 - life) * flicker).clamp(0.0, 1.0));
            ctx.set_fill_style_str(if life < 0.3 {
                "#ffd89a"
            } else if life < 0.65 {
                "#ff8a2f"
            } else {
                "#e03a1a"
            });
            ctx.begin_path();
            let _ = ctx.arc(e.x, e.y, e.size * (1.0 - life * 0.5), 0.0, TAU);
            ctx.fill();
        }
        ctx.set_global_alpha(1.0);
    }
}

fn mount(canvas: HtmlCanvasElement) {
    let Some(ctx) = canvas
        .get_context("2d")
        .ok()
        .flatten()
        .and_then(|c| c.dyn_into::<CanvasRenderingContext2d>().ok())
    else {
        return;
    };
    let constellation = canvas.get_attribute("data-forge").as_deref() == Some("hero");
    let forge = Rc::new(RefCell::new(Forge {
        canvas: canvas.clone(),
        ctx,
        constellation,
        width: 1.0,
        height: 1.0,
        embers: Vec::new(),
        stars: Vec::new(),
        pointer: None,
        last: 0.0,
        spawn: 0.0,
        visible: false,
        running: false,
    }));
    forge.borrow_mut().resize();

    if reduced_motion() {
        // A still picture: the constellation, without the fire.
        forge.borrow().draw();
        return;
    }

    let run = {
        let forge = forge.clone();
        move || {
            if forge.borrow().running {
                return;
            }
            {
                let mut f = forge.borrow_mut();
                f.running = true;
                f.last = 0.0;
            }
            let forge = forge.clone();
            request_frame(move |now| {
                let mut f = forge.borrow_mut();
                if !f.visible {
                    f.running = false;
                    return false;
                }
                // A tab left in the background comes back with one long frame.
                let dt = if f.last == 0.0 {
                    0.016
                } else {
                    ((now - f.last) / 1000.0).min(0.05)
                };
                f.last = now;
                f.step(dt);
                f.draw();
                true
            });
        }
    };

    // The fire only burns while it is on screen.
    {
        let forge = forge.clone();
        let run = run.clone();
        let target: web_sys::Element = canvas.clone().into();
        use wasm_bindgen::prelude::*;
        use web_sys::{IntersectionObserver, IntersectionObserverEntry};
        let callback = Closure::<dyn Fn(js_sys::Array)>::new(move |entries: js_sys::Array| {
            for entry in entries.iter() {
                if let Ok(entry) = entry.dyn_into::<IntersectionObserverEntry>() {
                    forge.borrow_mut().visible = entry.is_intersecting();
                    if entry.is_intersecting() {
                        run();
                    }
                }
            }
        });
        if let Ok(io) = IntersectionObserver::new(callback.as_ref().unchecked_ref()) {
            io.observe(&target);
        }
        callback.forget();
    }

    {
        let forge = forge.clone();
        on(&window(), "resize", move |_: web_sys::Event| {
            forge.borrow_mut().resize();
        });
    }

    // The pointer (a finger too) heats the packages around it and strikes sparks.
    if let Some(area) = canvas.parent_element() {
        let position = {
            let canvas = canvas.clone();
            move |e: &PointerEvent| {
                let rect = canvas.get_bounding_client_rect();
                (
                    f64::from(e.client_x()) - rect.left(),
                    f64::from(e.client_y()) - rect.top(),
                )
            }
        };
        {
            let (forge, position) = (forge.clone(), position.clone());
            on_passive(&area, "pointermove", move |e: PointerEvent| {
                forge.borrow_mut().pointer = Some(position(&e));
            });
        }
        {
            let (forge, position) = (forge.clone(), position.clone());
            on_passive(&area, "pointerdown", move |e: PointerEvent| {
                let (x, y) = position(&e);
                let mut f = forge.borrow_mut();
                f.pointer = Some((x, y));
                f.sparks(x, y, 18);
            });
        }
        for event in ["pointerleave", "pointercancel", "pointerup"] {
            let forge = forge.clone();
            on_passive(&area, event, move |e: PointerEvent| {
                // A mouse keeps heating while it hovers; a finger stops when lifted.
                if event == "pointerleave" || e.pointer_type() != "mouse" {
                    forge.borrow_mut().pointer = None;
                }
            });
        }
    }
}

pub fn init() {
    for canvas in all("canvas[data-forge]") {
        if let Ok(canvas) = canvas.dyn_into::<HtmlCanvasElement>() {
            mount(canvas);
        }
    }
}
