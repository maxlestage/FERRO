//! FERRO Desktop: a window on the packages of this machine.
//!
//! It does not contain the engine. It starts `ferro session`, asks it and draws what it tells:
//! what this window can do is what [`ferro_messages::Ask`] has.

mod engine;
mod look;
mod state;
#[cfg(test)]
mod tests;
mod texts;
mod window;

use std::panic::AssertUnwindSafe;
use std::path::PathBuf;
use std::process::ExitCode;

use eframe::egui::{self, ViewportBuilder, ViewportCommand};
use engine::{Engine, Heard};
use state::State;
use texts::Lang;

struct App {
    engine: Option<Engine>,
    state: State,
}

impl App {
    fn new(ctx: &egui::Context, told: Option<PathBuf>) -> App {
        look::dress(ctx);
        let lang = Lang::of_the_user();
        let home = std::env::home_dir();
        let own = std::env::var_os("FERRO_HOME").map(PathBuf::from);
        let places = engine::places(told, home.as_deref(), own);
        let ferro = places.iter().find(|place| place.is_file());
        let started = match ferro {
            Some(ferro) => {
                let ctx = ctx.clone();
                Engine::start(ferro, move || ctx.request_repaint())
                    .map_err(|error| format!("{}: {error}", ferro.display()))
            }
            None => Err(String::new()),
        };
        match started {
            Ok(engine) => App {
                engine: Some(engine),
                state: State::new(lang),
            },
            Err(why) => App {
                engine: None,
                state: State::without(lang, why),
            },
        }
    }
}

impl eframe::App for App {
    fn logic(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        while let Some(heard) = self.engine.as_ref().and_then(Engine::hear) {
            match heard {
                Heard::Tell(tell) => self.state.hear(*tell),
                Heard::Gone(why) => {
                    self.engine = None;
                    self.state.lost(why);
                }
            }
        }
        if ctx.input(|input| input.viewport().close_requested()) && !self.state.leave() {
            ctx.send_viewport_cmd(ViewportCommand::CancelClose);
        }
        if std::mem::take(&mut self.state.quit) {
            ctx.send_viewport_cmd(ViewportCommand::Close);
        }
    }

    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        window::show(&mut self.state, ui);
        for ask in std::mem::take(&mut self.state.asks) {
            if let Some(engine) = &mut self.engine {
                // One that is gone says so.
                engine.ask(&ask);
            }
        }
    }
}

/// `--engine <ferro>`: the one to talk to, which opens this window itself.
fn told(mut arguments: impl Iterator<Item = std::ffi::OsString>) -> Option<PathBuf> {
    arguments.find(|argument| argument == "--engine")?;
    arguments.next().map(PathBuf::from)
}

/// The picture of the window. That of the application is taken on macOS.
fn picture() -> egui::IconData {
    match cfg!(target_os = "macos") {
        true => None,
        false => eframe::icon_data::from_png_bytes(include_bytes!("../art/ferro.png")).ok(),
    }
    .unwrap_or_default()
}

/// Opens the window. A library of the system that is not there makes the one that needs it
/// panic: it is said in words.
fn open(options: eframe::NativeOptions, told: Option<PathBuf>) -> Result<(), String> {
    std::panic::set_hook(Box::new(|_| {}));
    let opened = std::panic::catch_unwind(AssertUnwindSafe(|| {
        let app = move |cc: &eframe::CreationContext| {
            // From here on, what goes wrong is a mistake of this program.
            let _ = std::panic::take_hook();
            Ok(Box::new(App::new(&cc.egui_ctx, told)) as Box<dyn eframe::App>)
        };
        eframe::run_native("FERRO", options, Box::new(app))
    }));
    match opened {
        Ok(Ok(())) => Ok(()),
        Ok(Err(error)) => Err(needs(&error.to_string())),
        Err(panic) => {
            let said = panic.downcast_ref::<String>().map(String::as_str);
            let said = said.or_else(|| panic.downcast_ref::<&str>().copied());
            Err(needs(said.unwrap_or_default()))
        }
    }
}

/// What to install, from what the program that draws the window said of it.
fn needs(said: &str) -> String {
    if said.contains("DISPLAY is set") {
        return "there is no graphical session here, neither Wayland nor X11; `ferro ui` is the \
                interface in the terminal"
            .to_owned();
    }
    let library = ["xkbcommon-x11", "xkbcommon", "wayland-client", "GL", "EGL"];
    let missing = library
        .iter()
        .find(|name| said.contains(&format!("lib{name}")));
    let missing = missing.map(|name| format!("the library lib{name}"));
    let graphics = said.contains("glutin").then(|| "OpenGL".to_owned());
    match missing.or(graphics) {
        Some(name) => format!(
            "{name} of the system is missing: install it with the package manager \
             of the system (Debian and Ubuntu: `sudo apt install libxkbcommon-x11-0 libgl1 \
             libegl1`)"
        ),
        None => said.to_owned(),
    }
}

fn main() -> ExitCode {
    let mut arguments = std::env::args_os().skip(1);
    if arguments.next().is_some_and(|first| first == "--version") {
        println!("ferro-desktop {}", env!("CARGO_PKG_VERSION"));
        return ExitCode::SUCCESS;
    }
    let options = eframe::NativeOptions {
        viewport: ViewportBuilder::default()
            .with_app_id("ferro")
            .with_icon(picture())
            .with_inner_size([980.0, 680.0])
            .with_min_inner_size([560.0, 400.0]),
        ..eframe::NativeOptions::default()
    };
    let told = told(std::env::args_os());
    match open(options, told) {
        Ok(()) => ExitCode::SUCCESS,
        Err(why) => {
            eprintln!("FERRO Desktop: {why}");
            ExitCode::FAILURE
        }
    }
}
