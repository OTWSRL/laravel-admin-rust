//! The terminal while somebody types a password at it.
//!
//! The library under the framework's prompts turns the echo off for each key and on again until it waits for the next one.
//! What is typed is slower than that. What is pasted isn't, and the terminal would show it, in letters that stay there.

use laravel::console::Console;

/// A terminal that echoes nothing, from before the first question to after the last: until this is dropped.
///
/// It does nothing where nobody can be asked, and nothing on Windows.
#[must_use = "the terminal echoes again once this is dropped"]
pub(crate) struct Quiet {
    #[cfg(unix)]
    before: Option<rustix::termios::Termios>,
}

#[cfg(unix)]
mod terminal {
    use std::io::{self, Write, stderr, stdin};
    use std::process::exit;
    use std::thread::sleep;
    use std::time::Duration;

    use laravel::console::Signal;
    use rustix::io::retry_on_intr;
    use rustix::termios::{OptionalActions, Termios, tcgetattr, tcsetattr};

    use super::{Console, Quiet};

    const SHOW_CURSOR: &[u8] = b"\x1b[?25h";
    /// By then a question that is just being asked waits for its next key, and doesn't set the terminal again until one comes.
    const SETTLES: Duration = Duration::from_millis(50);

    impl Quiet {
        pub(crate) fn begins(console: &Console) -> io::Result<Self> {
            if !console.is_interactive() {
                return Ok(Self { before: None });
            }
            let before = tcgetattr(stdin())?;
            // From here on a signal gives the terminal back before it ends the program: none ends it in between, while the
            // terminal is quiet.
            let theirs = before.clone();
            console.trap([Signal::Interrupt, Signal::Terminate], move |signal| {
                sleep(SETTLES);
                give_back(&theirs);
                let _ = stderr().write_all(SHOW_CURSOR);
                exit(if signal == Signal::Interrupt { 130 } else { 143 });
            })?;
            // As the library has it while it waits for a key. What makes a signal at other times, Ctrl-C above all, is a key
            // then at every moment, and the question that reads it is given up.
            let mut quiet = before.clone();
            quiet.make_raw();
            quiet.output_modes = before.output_modes;
            retry_on_intr(|| tcsetattr(stdin(), OptionalActions::Drain, &quiet))?;

            Ok(Self { before: Some(before) })
        }
    }

    impl Drop for Quiet {
        fn drop(&mut self) {
            if let Some(before) = &self.before {
                give_back(before);
            }
        }
    }

    /// What was typed and not read is thrown away: after a paste that was broken off it is a part of the password, and whoever
    /// reads next is a shell, which would show it.
    fn give_back(before: &Termios) {
        if let Err(error) = retry_on_intr(|| tcsetattr(stdin(), OptionalActions::Flush, before)) {
            tracing::warn!(%error, "Admin: the terminal couldn't be set back to how it was before a password was asked for");
        }
    }
}

#[cfg(not(unix))]
impl Quiet {
    pub(crate) fn begins(_: &Console) -> std::io::Result<Self> {
        Ok(Self {})
    }
}
