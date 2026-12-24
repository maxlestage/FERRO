//! `ferro ui`: the packages, installed and to be found, and the services, in the terminal.
//!
//! A [session](ferro_session) reads and changes the installation; the state of the interface
//! ([`App`]) knows nothing of the terminal; [`draw`] paints it; [`run`] ties the three
//! together. Everything goes through `ferro-core`, as the command line does: a plan is shown
//! before any change, and only what was shown is done.

mod app;
mod draw;
mod texts;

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

/// Runs the interface in the terminal until the user quits.
pub fn run(paths: &Paths, theme: Theme) -> Result<(), Error> {
    let io = |source: std::io::Error| Error::Io {
        action: "use",
        path: "the terminal".to_owned(),
        source,
    };
    let (to, told) = channel();
    let mut session = Session::start(paths, &to);
    let mut app = App::new();
    let mut terminal = ratatui::init();
    // What is pasted is a text, and not as many keys.
    let _ = execute!(std::io::stdout(), EnableBracketedPaste);
    let result = (|| -> Result<(), Error> {
        while !app.quit {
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
            // Before what it told is heard: all of it is, once it has panicked.
            session.check();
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
    let _ = execute!(std::io::stdout(), DisableBracketedPaste);
    ratatui::restore();
    // It ends what it is at, if something is still going on.
    drop(session);
    // Quitting was asked while something was being done: how it ended is said here.
    for line in &app.farewell {
        println!("{line}");
    }
    result
}

#[cfg(test)]
mod tests;
