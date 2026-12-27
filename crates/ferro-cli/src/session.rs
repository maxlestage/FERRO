//! `ferro session`: the session for an interface that is another program, over the standard
//! input and output.

use std::io::{IsTerminal, stdin, stdout};

use ferro_config::Paths;
use ferro_core::Error;
use ferro_session::Pipe;

pub fn run(paths: &Paths) -> Result<(), Error> {
    if stdin().is_terminal() || stdout().is_terminal() {
        return Err(Error::OnlyForPrograms);
    }
    let failed = |source| Error::Io {
        action: "use",
        path: "the standard input and output".to_owned(),
        source,
    };
    let (input, output) = ferro_platform::take_pipes().map_err(failed)?;
    ferro_platform::leave_terminal();
    let pipe = Pipe::default();
    // Whoever waits for an answer of a thread that is gone would wait for ever.
    let (leave, said) = (pipe.leave(), std::panic::take_hook());
    std::panic::set_hook(Box::new(move |panic| {
        said(panic);
        leave.ask();
    }));
    pipe.serve(paths, input, output).map_err(failed)
}
