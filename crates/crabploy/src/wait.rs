//! No silent waits: one line on stderr that says what the command is waiting for.
//!
//! The lines are for a person watching a terminal. They are off with `--json` and when stderr is
//! not a terminal, so scripts, pipes and CI see exactly what they saw before. Each line is
//! printed once per command, however often that wait comes back.

use std::future::Future;
use std::io::IsTerminal;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, RecvTimeoutError};
use std::sync::Mutex;
use std::time::Duration;

/// A wait shorter than this needs no words.
pub const NOTICE: Duration = Duration::from_millis(1500);

/// A job on the server that says nothing new for this long gets a line of its own.
pub const QUIET: Duration = Duration::from_secs(15);

static ON: AtomicBool = AtomicBool::new(false);
static SAID: Mutex<Vec<String>> = Mutex::new(Vec::new());

fn wanted(json: bool, terminal: bool) -> bool {
    terminal && !json
}

/// Decide once, when the command starts, whether this run prints notices.
pub fn set_up(json: bool) {
    ON.store(
        wanted(json, std::io::stderr().is_terminal()),
        Ordering::Relaxed,
    );
}

/// Whether this run prints notices.
pub fn on() -> bool {
    ON.load(Ordering::Relaxed)
}

/// Print a line for the person watching, now, unless this command already said it.
pub fn say(text: &str) {
    if !on() {
        return;
    }
    let mut said = SAID.lock().unwrap_or_else(|e| e.into_inner());
    if !said.iter().any(|s| s == text) {
        eprintln!("{text}");
        said.push(text.to_owned());
    }
}

/// Wait for `work`; after [`NOTICE`] without an end, say `text`.
pub async fn during<F: Future>(text: &str, work: F) -> F::Output {
    during_after(NOTICE, || say(text), work).await
}

/// [`during`] with another delay and another way to tell.
pub async fn during_after<F: Future>(after: Duration, tell: impl FnOnce(), work: F) -> F::Output {
    tokio::pin!(work);
    tokio::select! {
        biased;
        done = &mut work => return done,
        _ = tokio::time::sleep(after) => tell(),
    }
    work.await
}

/// [`during`] for work that blocks this thread (reading stdin, running a program).
pub fn blocking<T>(text: &str, work: impl FnOnce() -> T) -> T {
    let text = text.to_owned();
    blocking_after(NOTICE, move || say(&text), work)
}

/// [`blocking`] with another delay and another way to tell.
pub fn blocking_after<T>(
    after: Duration,
    tell: impl FnOnce() + Send + 'static,
    work: impl FnOnce() -> T,
) -> T {
    let (done, wait) = mpsc::channel::<()>();
    std::thread::spawn(move || {
        if wait.recv_timeout(after) == Err(RecvTimeoutError::Timeout) {
            tell();
        }
    });
    let out = work();
    drop(done);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    const SHORT: Duration = Duration::from_millis(10);
    /// Longer than any test takes: the notice must not come.
    const NEVER: Duration = Duration::from_secs(600);

    #[test]
    fn notices_are_only_for_a_person_at_a_terminal() {
        assert!(wanted(false, true));
        assert!(!wanted(true, true), "--json stays machine output");
        assert!(!wanted(false, false), "a script or CI");
    }

    #[tokio::test]
    async fn a_long_wait_is_told_and_still_gives_its_answer() {
        // the work ends only once the notice was given, so this hangs if it never is
        let (told, notice) = tokio::sync::oneshot::channel();
        let got = during_after(
            SHORT,
            || {
                let _ = told.send(7);
            },
            async { notice.await.unwrap() },
        )
        .await;
        assert_eq!(got, 7);
    }

    #[tokio::test]
    async fn a_short_wait_is_not_told() {
        let got = during_after(NEVER, || panic!("told"), async { 7 }).await;
        assert_eq!(got, 7);
    }

    #[test]
    fn a_long_blocking_wait_is_told_and_still_gives_its_answer() {
        let (told, notice) = mpsc::channel();
        let got = blocking_after(
            SHORT,
            move || {
                let _ = told.send(7);
            },
            || notice.recv().unwrap(),
        );
        assert_eq!(got, 7);
    }
}
