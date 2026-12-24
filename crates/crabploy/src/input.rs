//! Reading a value or a secret from standard input without leaving anyone guessing: a person at a
//! terminal gets a prompt and one hidden line, a script pipes the whole value in.

use std::io::{IsTerminal, Read, Write};
use std::time::Duration;

use crate::wait;

/// A pipe that has sent nothing for this long is worth a line: the program in front of it is
/// slow, or waiting for something itself.
const PIPE_QUIET: Duration = Duration::from_secs(3);

pub fn at_terminal() -> bool {
    std::io::stdin().is_terminal()
}

/// Ask on stderr and read one line without showing it. Ctrl+C ends the command.
///
/// More than one pasted line is refused, not cut to its first: the rest would otherwise land in
/// the shell as commands, and into its history.
pub fn hidden_line(prompt: &str) -> Result<String, String> {
    eprint!("{prompt}");
    let _ = std::io::stderr().flush();
    let line = rpassword::read_password().map_err(|e| e.to_string())?;
    if drop_pending_input() {
        return Err("that was more than one line".into());
    }
    Ok(line)
}

/// Everything a script pipes in. `what` is the thing being read, for the notice.
pub fn piped(what: &str) -> std::io::Result<String> {
    let text = format!("Waiting for {what} on standard input. Ctrl+C stops.");
    wait::blocking_after(
        PIPE_QUIET,
        move || wait::say(&text),
        || {
            let mut s = String::new();
            std::io::stdin().read_to_string(&mut s)?;
            Ok(s)
        },
    )
}

/// Throw away what was typed or pasted after the line just read. True when there was something.
#[cfg(unix)]
fn drop_pending_input() -> bool {
    let mut stdin = libc::pollfd {
        fd: libc::STDIN_FILENO,
        events: libc::POLLIN,
        revents: 0,
    };
    // A paste arrives in one go, but a slow link can split it: give the rest a moment.
    // SAFETY: one valid pollfd, and a length of 1.
    let ready = unsafe { libc::poll(&mut stdin, 1, 50) };
    if ready <= 0 || stdin.revents & libc::POLLIN == 0 {
        return false;
    }
    // SAFETY: a plain call on this process's own stdin.
    unsafe { libc::tcflush(libc::STDIN_FILENO, libc::TCIFLUSH) };
    true
}

#[cfg(not(unix))]
fn drop_pending_input() -> bool {
    false
}
