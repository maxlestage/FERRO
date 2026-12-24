//! `ferro ui`: the packages, installed and to be found, and the services, in the terminal.
//!
//! A [session](ferro_session) reads and changes the installation; the state of the interface
//! ([`App`]) knows nothing of the terminal; [`draw`] paints it; [`run`] ties the three
//! together. Everything goes through `ferro-core`, as the command line does: a plan is shown
//! before any change, and only what was shown is done.

mod app;
mod draw;
mod texts;

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::channel;
use std::time::Duration;

use ferro_config::Paths;
use ferro_core::Error;
use ferro_session::Session;
use ratatui::crossterm::event::{self, DisableBracketedPaste, EnableBracketedPaste, Event};
use ratatui::crossterm::execute;

pub use app::{App, Dialog, Item, View, Work};
pub use draw::{Theme, draw};
pub use texts::Said;

/// How long to wait for a key: something is awaited of the session, or nothing is.
const SOON: Duration = Duration::from_millis(40);
const LATER: Duration = Duration::from_millis(500);

/// What the interface asked of the terminal, until this is dropped.
struct Screen {
    given_back: Arc<AtomicBool>,
}

impl Screen {
    /// Once `ratatui` was started: its hook gives the terminal back when something panics,
    /// and does not know of what is asked here.
    fn take() -> Screen {
        // What is pasted is a text, and not as many keys.
        let _ = execute!(std::io::stdout(), EnableBracketedPaste);
        let given_back = Arc::<AtomicBool>::default();
        let (gone, hook) = (given_back.clone(), std::panic::take_hook());
        std::panic::set_hook(Box::new(move |panic| {
            gone.store(true, Ordering::SeqCst);
            let _ = execute!(std::io::stdout(), DisableBracketedPaste);
            hook(panic);
        }));
        Screen { given_back }
    }

    /// Whether something panicked, in any thread: what is said of it is on the terminal, and
    /// nothing is painted over it.
    fn is_given_back(&self) -> bool {
        self.given_back.load(Ordering::SeqCst)
    }
}

impl Drop for Screen {
    fn drop(&mut self) {
        if !self.is_given_back() {
            let _ = execute!(std::io::stdout(), DisableBracketedPaste);
            ratatui::restore();
        }
    }
}

/// Runs the interface in the terminal until the user quits.
pub fn run(paths: &Paths, theme: Theme) -> Result<(), Error> {
    let io = |source: std::io::Error| Error::Io {
        action: "use",
        path: "the terminal".to_owned(),
        source,
    };
    let (to, told) = channel();
    let mut terminal = ratatui::init();
    let screen = Screen::take();
    let session = Session::start(paths, &to);
    let mut app = App::new();
    let result = (|| -> Result<(), Error> {
        while !app.quit && !screen.is_given_back() {
            for ask in app.asks.drain(..) {
                session.ask(ask);
            }
            terminal
                .draw(|frame| draw(frame, &app, theme))
                .map_err(io)?;
            let within = if app.expects() { SOON } else { LATER };
            if event::poll(within).map_err(io)? {
                match event::read().map_err(io)? {
                    Event::Paste(text) => app.paste(&text),
                    event => {
                        if let Some(key) = event.as_key_press_event() {
                            app.press(key.code, key.modifiers);
                        }
                    }
                }
            }
            let read = app.dialog.is_some();
            for tell in told.try_iter() {
                app.hear(tell);
            }
            // What was typed before a question is seen does not answer it.
            while !read && app.dialog.is_some() && event::poll(Duration::ZERO).map_err(io)? {
                event::read().map_err(io)?;
            }
        }
        Ok(())
    })();
    drop(screen);
    // It ends what it is at, if something is still going on.
    session.end();
    // Quitting was asked while something was being done: how it ended is said here.
    for line in &app.farewell {
        println!("{line}");
    }
    result
}

#[cfg(test)]
mod tests;
