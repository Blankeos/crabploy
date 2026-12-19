//! Account emails (ADR 0042): verify an address, an invitation, a password reset, and short
//! security notices. Only when email is set up (`SMTP_HOST` and `SMTP_FROM` in `server.env`):
//! without it every function here does nothing and says so, and the flows that need email are
//! not offered.
//!
//! Links carry a random token; the server keeps only its SHA-256 (`mail_tokens`), and using one
//! deletes it. Emails are sent in the background: a request never waits for the mail server, and
//! a failure is logged and written to the activity log (`email`), never shown to a stranger.

use std::sync::Arc;

use crate::mail::{compose, Action, Message, Smtp};
use crate::state::State;

/// How long each kind of link works.
pub const VERIFY_TTL: i64 = 24 * 3600;
pub const INVITE_TTL: i64 = 7 * 24 * 3600;
pub const RESET_TTL: i64 = 30 * 60;

/// At most this many account emails per account in [`MAIL_WINDOW`] seconds (asking again and
/// again for a reset link must not flood anyone's inbox).
const MAX_MAILS: u32 = 3;
const MAIL_WINDOW: i64 = 15 * 60;

/// The SMTP settings in force now, if email is set up.
pub fn smtp(state: &State) -> Option<Smtp> {
    state.signin.current().0.smtp.clone()
}

pub fn email_on(state: &State) -> bool {
    smtp(state).is_some()
}

/// Can anyone prove their email here? By a link we email, or by a Google or GitHub sign-in.
pub fn can_verify(state: &State) -> bool {
    email_on(state) || !crate::oidc::configured(state).is_empty()
}

/// `verified_emails_only` as it applies now: on in server.toml and a way to verify exists.
pub fn verified_only(state: &State) -> bool {
    state.cfg.verified_emails_only && can_verify(state)
}

/// The server's own address, for links.
fn base(state: &State) -> String {
    crate::oidc::base_for(&state.cfg)
}

/// " at <host>" when the server has an address of its own to name, else nothing: emails then say
/// "your Crabploy server". The sender's address (`SMTP_FROM`) is never the server's name.
pub(crate) fn at_host(host: &str) -> String {
    let h = host.trim().trim_end_matches('.');
    if h.is_empty() || h == "localhost" || h.ends_with(".localhost") {
        String::new()
    } else {
        format!(" at {h}")
    }
}

fn footer(state: &State) -> String {
    format!(
        "Sent by your Crabploy server{}. You get this because you have an account there.",
        at_host(&state.cfg.host)
    )
}

/// Hand a message to the mail server in the background. Failures go to the log and the
/// activity log, with the reason the mail server gave (never the password).
pub fn send(state: &Arc<State>, msg: Message, what: &'static str) -> bool {
    let Some(smtp) = smtp(state) else {
        return false;
    };
    let state = state.clone();
    tokio::spawn(async move {
        let to = msg.to.clone();
        if let Err(e) = crate::mail::send(&smtp, &state.cfg.host, &msg).await {
            eprintln!("crabployd: email ({what}) to {to} was not sent: {e}");
            let _ = state.store.add_audit(
                "crabployd",
                None,
                "email",
                &to,
                "failed",
                &format!("{what}: {e}"),
                None,
            );
        }
    });
    true
}

/// Within the per-account budget? Counts this one when it is.
fn budget(state: &State, account: &str) -> bool {
    let key = format!("mail:{account}");
    let now = state.now();
    if state.accounts.blocked(&key, MAX_MAILS, MAIL_WINDOW, now) {
        return false;
    }
    state.accounts.fail(&key, MAIL_WINDOW, now);
    true
}

/// A new one-time link of `kind` for an account: the token for the URL.
fn token(state: &State, kind: &str, username: &str, email: &str, ttl: i64) -> Option<String> {
    let token = crate::util::random_hex(32);
    let now = state.now();
    state
        .store
        .mail_token_create(
            &crate::auth::hash_key(&token),
            kind,
            username,
            email,
            now,
            now + ttl,
        )
        .ok()?;
    Some(token)
}

fn link(state: &State, page: &str, token: &str) -> String {
    format!("{}/{page}?token={token}", base(state))
}

/// What happened when an email was asked for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Sent {
    Sent,
    /// Email is not set up on this server.
    Off,
    /// Too many for this account just now.
    TooMany,
}

/// "Verify your email": a link that proves the address is theirs.
pub fn verify(state: &Arc<State>, user: &crate::store::UserRow) -> Sent {
    if !email_on(state) {
        return Sent::Off;
    }
    if !budget(state, &user.username) {
        return Sent::TooMany;
    }
    let Some(t) = token(state, "verify", &user.username, &user.username, VERIFY_TTL) else {
        return Sent::Off;
    };
    let url = link(state, "verify-email", &t);
    let msg = compose(
        &user.username,
        &format!("Verify your email for {}", state.cfg.host),
        "Verify your email",
        &[format!(
            "Confirm that {} is your email on the Crabploy server at {}. The link works for 24 hours.",
            user.username, state.cfg.host
        )],
        Some(Action {
            label: "Verify my email",
            url: &url,
        }),
        &format!(
            "{} If you did not expect this, you can ignore it.",
            footer(state)
        ),
    );
    if send(state, msg, "verify") {
        Sent::Sent
    } else {
        Sent::Off
    }
}

/// An invitation. Without a password yet, the link sets one; with one (an Admin chose it and
/// will pass it on), the link only verifies the address.
pub fn invite(
    state: &Arc<State>,
    user: &crate::store::UserRow,
    by: &str,
    role: crabploy_types::Role,
) -> Sent {
    if !email_on(state) {
        return Sent::Off;
    }
    let host = &state.cfg.host;
    let providers: Vec<&str> = crate::oidc::configured(state)
        .iter()
        .map(|k| k.label())
        .collect();
    let role = match role {
        crabploy_types::Role::Owner => "the Owner",
        crabploy_types::Role::Admin => "an Admin",
        crabploy_types::Role::Developer => "a Developer",
    };
    let mut paragraphs = vec![format!(
        "{by} added you to the Crabploy server at {host} as {role}. You sign in with this email."
    )];
    let (kind, page, label, ttl) = if user.has_password() {
        paragraphs.push(format!(
            "{by} has a password for you and will pass it on. Verify your email now, so you can sign in."
        ));
        ("verify", "verify-email", "Verify my email", INVITE_TTL)
    } else {
        paragraphs.push("Choose your password to finish. The link works for 7 days.".into());
        ("invite", "invite", "Set my password", INVITE_TTL)
    };
    if !providers.is_empty() {
        paragraphs.push(format!(
            "You can also sign in with {} using this email.",
            providers.join(" or ")
        ));
    }
    let Some(t) = token(state, kind, &user.username, &user.username, ttl) else {
        return Sent::Off;
    };
    let url = link(state, page, &t);
    let msg = compose(
        &user.username,
        &format!("You're invited to {host}"),
        &format!("You're invited to {host}"),
        &paragraphs,
        Some(Action { label, url: &url }),
        &format!(
            "Sent by your Crabploy server{}. If you did not expect this, you can ignore it.",
            at_host(host)
        ),
    );
    if send(state, msg, "invite") {
        Sent::Sent
    } else {
        Sent::Off
    }
}

/// "Reset your password": a link that works for 30 minutes and ends every session when used.
pub fn reset(state: &Arc<State>, user: &crate::store::UserRow) -> Sent {
    if !email_on(state) {
        return Sent::Off;
    }
    if !budget(state, &user.username) {
        return Sent::TooMany;
    }
    let Some(t) = token(state, "reset", &user.username, &user.username, RESET_TTL) else {
        return Sent::Off;
    };
    let url = link(state, "reset-password", &t);
    let msg = compose(
        &user.username,
        &format!("Reset your password for {}", state.cfg.host),
        "Reset your password",
        &[
            format!(
                "Someone asked to reset the password of {} on the Crabploy server at {}.",
                user.username, state.cfg.host
            ),
            "The link works for 30 minutes, once. Setting a new password signs you out everywhere."
                .into(),
        ],
        Some(Action {
            label: "Choose a new password",
            url: &url,
        }),
        &format!(
            "{} If you did not ask for this, ignore it: your password stays as it is.",
            footer(state)
        ),
    );
    if send(state, msg, "reset") {
        Sent::Sent
    } else {
        Sent::Off
    }
}

/// A security notice to the account's own address.
#[derive(Debug, Clone)]
pub enum Notice {
    PasswordChanged { by: Option<String> },
    SignInRemoved { provider: String },
    EmailChanged { to: String, by: Option<String> },
    ApiKeyCreated { label: String, role: String },
}

pub fn notice(state: &Arc<State>, to: &str, n: Notice) -> bool {
    if !email_on(state) {
        return false;
    }
    let host = &state.cfg.host;
    let by = |b: &Option<String>| match b {
        Some(who) if who != to => format!(" by {who}"),
        _ => String::new(),
    };
    let (subject, heading, line) = match &n {
        Notice::PasswordChanged { by: b } => (
            format!("Your password for {host} was changed"),
            "Your password was changed".to_owned(),
            format!(
                "The password of {to} on {host} was changed{}. Your other sessions were signed out.",
                by(b)
            ),
        ),
        Notice::SignInRemoved { provider } => (
            format!("{provider} sign-in was removed from your account on {host}"),
            format!("{provider} sign-in was removed"),
            format!("{provider} no longer signs {to} in to {host}. You can link it again under Your account."),
        ),
        Notice::EmailChanged { to: new, by: b } => (
            format!("Your email for {host} was changed"),
            "Your email was changed".to_owned(),
            format!(
                "The account {to} on {host} now uses {new}{}. You sign in with the new address.",
                by(b)
            ),
        ),
        Notice::ApiKeyCreated { label, role } => (
            format!("A new API key was made on {host}"),
            "A new API key was made".to_owned(),
            format!("You made the API key \"{label}\" ({role}) on {host}. It works until it is revoked or expires."),
        ),
    };
    let msg = compose(
        to,
        &subject,
        &heading,
        &[
            line,
            format!(
                "If this was not you, tell the Owner of {host} at once. On the server, `crabployd reset-admin` takes the Owner account back."
            ),
        ],
        None,
        &footer(state),
    );
    send(state, msg, "notice")
}

/// The email `crabployd email test` sends.
pub fn test_message(cfg: &crate::config::Config, to: &str) -> Message {
    let at = at_host(&cfg.host);
    compose(
        to,
        &match at.strip_prefix(" at ") {
            Some(h) => format!("Test email from {h}"),
            None => "Test email from your Crabploy server".into(),
        },
        "Email works",
        &[format!(
            "Your Crabploy server{at} can send email. Account emails and alerts will reach people from now on."
        )],
        None,
        &format!("Sent by `crabployd email test`{}.", at.replacen(" at ", " on ", 1)),
    )
}

#[cfg(test)]
mod tests {
    fn cfg(host: &str) -> crate::config::Config {
        toml::from_str(&format!(
            "host = \"{host}\"\nbootstrap_key_hash = \"sha256:{}\"",
            "0".repeat(64)
        ))
        .unwrap()
    }

    #[test]
    fn the_test_email_names_the_server_by_its_own_address() {
        let m = super::test_message(&cfg("deploy.example.com"), "ana@example.com");
        assert_eq!(m.subject, "Test email from deploy.example.com");
        assert!(m
            .text
            .contains("Your Crabploy server at deploy.example.com can send email."));
        assert!(m
            .text
            .contains("Sent by crabployd email test on deploy.example.com."));
        // a server without an address of its own is named plainly
        let m = super::test_message(&cfg("localhost"), "ana@example.com");
        assert_eq!(m.subject, "Test email from your Crabploy server");
        assert!(m.text.contains("Your Crabploy server can send email."));
        assert!(!m.text.contains("localhost"));
    }
}
