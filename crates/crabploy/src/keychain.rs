//! The OS keychain, with a time limit on every call.
//!
//! macOS may stop a keychain call until someone answers a permission popup (after an upgrade the
//! CLI is a different program to it), and that call cannot be cancelled. So each one runs on a
//! thread of its own: the command says what it is waiting for, gives up after a while, and the
//! blocked thread ends with the process (`main` always exits through `process::exit`).

use std::io::IsTerminal;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, RecvTimeoutError};
use std::sync::Arc;
use std::time::Duration;

/// Somewhere the OS keeps secrets, by profile name.
pub trait Keychain: Send + Sync {
    fn get(&self, profile: &str) -> Result<Option<String>, String>;
    fn set(&self, profile: &str, token: &str) -> Result<(), String>;
    /// True when there was one.
    fn delete(&self, profile: &str) -> Result<bool, String>;
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum KeychainError {
    /// No answer within this time: most likely a popup nobody has answered.
    TimedOut(Duration),
    /// It answered with an error: access denied, locked, no screen to ask on.
    Refused(String),
}

impl std::fmt::Display for KeychainError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            KeychainError::TimedOut(d) => write!(
                f,
                "the macOS Keychain did not answer within {} seconds (it may be waiting for permission in a popup on this Mac's screen)",
                d.as_secs()
            ),
            KeychainError::Refused(m) => {
                write!(f, "the macOS Keychain refused: {}", m.trim_end_matches('.'))
            }
        }
    }
}

/// How long to wait for the keychain.
#[derive(Debug, Clone, Copy)]
pub struct Limits {
    /// Say what we are waiting for after this long.
    pub notice: Duration,
    /// Give up after this long in total.
    pub total: Duration,
}

impl Limits {
    /// With a terminal there is someone to read the notice, find the popup and type a password.
    /// In a script or CI there is not.
    pub fn for_this_session() -> Self {
        Self {
            notice: Duration::from_millis(1500),
            total: Duration::from_secs(if std::io::stderr().is_terminal() {
                30
            } else {
                5
            }),
        }
    }
}

/// A keychain that always answers in time, if only to say that it did not.
pub struct Bounded {
    inner: Arc<dyn Keychain>,
    limits: Limits,
    /// It did not answer once: do not wait again in this process (`ls --all-servers` reads one
    /// token per server).
    gave_up: AtomicBool,
}

impl Bounded {
    pub fn new(inner: Arc<dyn Keychain>, limits: Limits) -> Self {
        Self {
            inner,
            limits,
            gave_up: AtomicBool::new(false),
        }
    }

    pub fn get(&self, profile: &str) -> Result<Option<String>, KeychainError> {
        let profile = profile.to_owned();
        self.call(move |k| k.get(&profile))
    }

    pub fn set(&self, profile: &str, token: &str) -> Result<(), KeychainError> {
        let (profile, token) = (profile.to_owned(), token.to_owned());
        self.call(move |k| k.set(&profile, &token))
    }

    pub fn delete(&self, profile: &str) -> Result<bool, KeychainError> {
        let profile = profile.to_owned();
        self.call(move |k| k.delete(&profile))
    }

    fn call<T: Send + 'static>(
        &self,
        op: impl FnOnce(&dyn Keychain) -> Result<T, String> + Send + 'static,
    ) -> Result<T, KeychainError> {
        let Limits { notice, total } = self.limits;
        if self.gave_up.load(Ordering::Relaxed) {
            return Err(KeychainError::TimedOut(total));
        }
        let (tx, rx) = mpsc::channel();
        let inner = self.inner.clone();
        std::thread::Builder::new()
            .name("keychain".into())
            .spawn(move || {
                let _ = tx.send(op(inner.as_ref()));
            })
            .map_err(|e| KeychainError::Refused(e.to_string()))?;
        let answer = rx.recv_timeout(notice).or_else(|e| match e {
            RecvTimeoutError::Timeout => {
                crate::wait::say("Waiting for the macOS Keychain. Check this Mac's screen for a permission popup (it may be behind other windows).");
                rx.recv_timeout(total.saturating_sub(notice))
            }
            e => Err(e),
        });
        match answer {
            Ok(r) => r.map_err(KeychainError::Refused),
            Err(RecvTimeoutError::Timeout) => {
                self.gave_up.store(true, Ordering::Relaxed);
                Err(KeychainError::TimedOut(total))
            }
            Err(RecvTimeoutError::Disconnected) => {
                Err(KeychainError::Refused("the call failed".into()))
            }
        }
    }
}

/// The login keychain of this Mac.
///
/// Other systems have no dependable keychain on a server or in CI, so tokens stay in the
/// owner-only file there (ADR 0010).
#[cfg(target_os = "macos")]
pub struct MacKeychain;

#[cfg(target_os = "macos")]
impl MacKeychain {
    fn entry(profile: &str) -> Result<keyring::Entry, String> {
        keyring::Entry::new(SERVICE, profile).map_err(|e| e.to_string())
    }
}

/// The service name of our keychain items; the account is the profile name.
pub const SERVICE: &str = "crabploy";

#[cfg(target_os = "macos")]
impl Keychain for MacKeychain {
    fn get(&self, profile: &str) -> Result<Option<String>, String> {
        match Self::entry(profile)?.get_password() {
            Ok(p) => Ok(Some(p)),
            Err(keyring::Error::NoEntry) => Ok(None),
            Err(e) => Err(e.to_string()),
        }
    }

    fn set(&self, profile: &str, token: &str) -> Result<(), String> {
        Self::entry(profile)?
            .set_password(token)
            .map_err(|e| e.to_string())
    }

    fn delete(&self, profile: &str) -> Result<bool, String> {
        match Self::entry(profile)?.delete_credential() {
            Ok(()) => Ok(true),
            Err(keyring::Error::NoEntry) => Ok(false),
            Err(e) => Err(e.to_string()),
        }
    }
}

#[cfg(test)]
pub(crate) mod fake {
    use super::*;
    use std::collections::BTreeMap;
    use std::sync::Mutex;

    /// What the fake does with every call.
    #[derive(Clone, Copy, PartialEq)]
    pub enum Mood {
        Works,
        Refuses,
        /// Like a popup nobody answers: the call never returns.
        Hangs,
    }

    pub struct Fake {
        pub mood: Mutex<Mood>,
        pub items: Mutex<BTreeMap<String, String>>,
    }

    impl Fake {
        pub fn new(mood: Mood, items: &[(&str, &str)]) -> Arc<Self> {
            Arc::new(Self {
                mood: Mutex::new(mood),
                items: Mutex::new(
                    items
                        .iter()
                        .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
                        .collect(),
                ),
            })
        }
        fn answer(&self) -> Result<(), String> {
            let mood = *self.mood.lock().unwrap();
            match mood {
                Mood::Works => Ok(()),
                Mood::Refuses => Err("User interaction is not allowed.".into()),
                Mood::Hangs => loop {
                    std::thread::park();
                },
            }
        }
    }

    impl Keychain for Fake {
        fn get(&self, p: &str) -> Result<Option<String>, String> {
            self.answer()?;
            Ok(self.items.lock().unwrap().get(p).cloned())
        }
        fn set(&self, p: &str, t: &str) -> Result<(), String> {
            self.answer()?;
            self.items.lock().unwrap().insert(p.into(), t.into());
            Ok(())
        }
        fn delete(&self, p: &str) -> Result<bool, String> {
            self.answer()?;
            Ok(self.items.lock().unwrap().remove(p).is_some())
        }
    }

    /// Short limits, so a hanging fake costs a test a tenth of a second.
    pub fn bounded(k: &Arc<Fake>) -> Bounded {
        Bounded::new(
            k.clone(),
            Limits {
                notice: Duration::from_millis(50),
                total: Duration::from_millis(100),
            },
        )
    }
}
