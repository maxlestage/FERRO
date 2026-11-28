//! The interactive demo of the FERRO website: a simulated FERRO desk, drawn with egui.
//! Compiled to WebAssembly, it takes over the `<canvas id="ferro-playground">` of the
//! page; the interface itself ([`desk`]) only needs egui, so it is tested natively.

pub mod desk;
pub mod texts;

#[cfg(target_arch = "wasm32")]
mod web {
    use wasm_bindgen::JsCast;
    use wasm_bindgen::prelude::*;

    use crate::desk::Desk;
    use crate::texts::Lang;

    struct App(Desk);

    impl eframe::App for App {
        fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
            self.0.ui(ui);
        }
    }

    /// Starts the demo in the canvas of the page, in the language of the page. The
    /// element around the canvas gets the class `is-ready`, or `is-failed` when the
    /// browser cannot draw it (no WebGL).
    #[wasm_bindgen(start)]
    pub fn start() {
        let Some(document) = web_sys::window().and_then(|w| w.document()) else {
            return;
        };
        let Some(canvas) = document
            .get_element_by_id("ferro-playground")
            .and_then(|el| el.dyn_into::<web_sys::HtmlCanvasElement>().ok())
        else {
            return;
        };
        let lang = document
            .document_element()
            .and_then(|root| root.get_attribute("lang"))
            .map_or(Lang::En, |tag| Lang::from_tag(&tag));
        let stage = canvas.parent_element();
        wasm_bindgen_futures::spawn_local(async move {
            let started = eframe::WebRunner::new()
                .start(
                    canvas,
                    eframe::WebOptions::default(),
                    Box::new(move |cc| {
                        Desk::style(&cc.egui_ctx);
                        Ok(Box::new(App(Desk::new(lang))))
                    }),
                )
                .await;
            if let Some(stage) = stage {
                let class = if started.is_ok() {
                    "is-ready"
                } else {
                    "is-failed"
                };
                let _ = stage.class_list().add_1(class);
            }
        });
    }
}
