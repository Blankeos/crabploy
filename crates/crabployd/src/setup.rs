//! The server setup checklist (ADR 0043): `GET /v1/server/setup`. Every row is read live from
//! where its setting really lives (server.toml, server.env, the store, the certificate store);
//! nothing here is stored. Adding a row is one function in `items`.

use crabploy_types::{ServerSetup, SetupCommand, SetupItem, SetupLink, SetupValue, DOCS_URL};

use crate::oidc::Kind;
use crate::state::State;

const RECOMMENDED: &str = "Recommended";

fn docs(path: &str) -> String {
    format!("{DOCS_URL}{path}")
}

fn on_server(text: &str) -> Option<SetupCommand> {
    Some(SetupCommand {
        r#where: "server".into(),
        text: text.into(),
    })
}

fn on_computer(text: &str) -> Option<SetupCommand> {
    Some(SetupCommand {
        r#where: "computer".into(),
        text: text.into(),
    })
}

/// The checklist, in the order it is shown.
pub async fn items(state: &State) -> ServerSetup {
    let domain = domain(state);
    let own_domain = domain.done;
    let items = vec![
        domain,
        verified(state),
        email(state),
        sign_in(state, Kind::Google, own_domain),
        // GitHub accepts any address, a generated one too
        sign_in(state, Kind::Github, true),
        backups(state),
        push(state).await,
    ];
    ServerSetup { ok: true, items }
}

/// The server answers on its own domain, with a certificate that is still valid.
fn domain(state: &State) -> SetupItem {
    let cfg = &state.cfg;
    let host = cfg.host.trim_end_matches('.');
    let mut item = SetupItem {
        id: "domain".into(),
        title: "HTTPS domain".into(),
        why: "Google sign-in and push to deploy need it.".into(),
        docs: docs("/server-toml#host"),
        ..Default::default()
    };
    if crate::github::address_problem(cfg).is_some() {
        item.status = "Not set".into();
        item.why = "Point your domain here, set host in server.toml, restart.".into();
        // DNS first, so the certificate can be issued as soon as the daemon starts on the new name
        item.command = on_server(&format!(
            "sudoedit {}\nsudo systemctl restart crabployd",
            config_path(state)
        ));
        return item;
    }
    match state.certs.get(host) {
        Some(c) if c.not_after > crate::util::now_secs() => {
            item.done = true;
            item.status = host.to_string();
            item.why = format!("HTTPS until {}.", day(c.not_after));
        }
        Some(_) => {
            item.status = "Certificate expired".into();
            item.why = format!("{host}: the server keeps trying to renew it.");
        }
        None => {
            item.status = "Waiting for HTTPS".into();
            item.why = format!("{host} must point at this server.");
        }
    }
    item
}

/// `verified_emails_only` in server.toml, as it applies now (it needs a way to verify).
fn verified(state: &State) -> SetupItem {
    let mut item = SetupItem {
        id: "verified".into(),
        title: "Verified emails only".into(),
        why: "Only verified emails can sign in.".into(),
        recommended: true,
        tag: RECOMMENDED.into(),
        docs: docs("/email#-verified-emails-only"),
        ..Default::default()
    };
    if crate::notify::verified_only(state) {
        item.done = true;
        item.status = "On".into();
        return item;
    }
    if state.cfg.verified_emails_only {
        item.status = "No way to verify".into();
        item.why = "Set up SMTP, Google or GitHub sign-in first.".into();
    } else {
        item.status = "Off".into();
        item.why = "Add verified_emails_only = true to server.toml, then restart.".into();
    }
    if !state.cfg.verified_emails_only {
        item.command = on_server(&format!(
            "sudoedit {}\nsudo systemctl restart crabployd",
            config_path(state)
        ));
    }
    item
}

/// SMTP in server.env: account emails (invites, password resets, verify links) and alerts.
fn email(state: &State) -> SetupItem {
    let mut item = SetupItem {
        id: "email".into(),
        title: "Send emails (SMTP)".into(),
        why: "Lets Crabploy send invites, password resets and alerts.".into(),
        tag: "Recommended if you use verified emails".into(),
        docs: docs("/email#-set-it-up"),
        ..Default::default()
    };
    let smtp = crate::notify::smtp(state);
    // missing only when verified emails only is on and nothing can send the verify links
    item.recommended = state.cfg.verified_emails_only && smtp.is_none();
    match smtp {
        Some(_) => {
            item.done = true;
            item.status = "On".into();
        }
        None => {
            item.status = "Not set".into();
            // SMTP_PASSWORD with no value is asked for, hidden: it never goes on a command line
            item.command = on_server(
                "sudo crabployd env set SMTP_HOST=smtp.example.com SMTP_USER=<user> SMTP_PASSWORD SMTP_FROM=\"Crabploy <crabploy@example.com>\"\nsudo crabployd email test you@example.com",
            );
        }
    }
    item
}

/// Google or GitHub sign-in. Not set up yet, the row carries all of it: the page where the client
/// is made, the callback URL to paste there under the name that page uses, and the command.
fn sign_in(state: &State, kind: Kind, possible: bool) -> SetupItem {
    let (title, why, page, key, field, link, url) = match kind {
        Kind::Google => (
            "Google sign-in",
            "Sign in with a Google account. Add this address to your OAuth client.",
            "/sign-in-google",
            "GOOGLE_CLIENT_ID",
            "Authorized redirect URI",
            "Open Google Cloud",
            "https://console.cloud.google.com/apis/credentials",
        ),
        Kind::Github => (
            "GitHub sign-in",
            "Sign in with a GitHub account. Add this address to your OAuth app.",
            "/sign-in-github",
            "GITHUB_CLIENT_ID",
            "Authorization callback URL",
            "Open GitHub",
            "https://github.com/settings/developers",
        ),
    };
    let mut item = SetupItem {
        id: kind.name().into(),
        title: title.into(),
        why: why.into(),
        done: crate::oidc::configured(state).contains(&kind),
        docs: docs(page),
        ..Default::default()
    };
    if item.done {
        item.status = "On".into();
    } else if !possible {
        item.status = "Needs HTTPS domain".into();
        item.why = "Google only sends people back to a real domain with HTTPS.".into();
    } else {
        item.status = "Not set".into();
        item.link = Some(SetupLink {
            label: link.into(),
            url: url.into(),
        });
        item.value = Some(SetupValue {
            label: field.into(),
            text: crate::oidc::redirect_uri(state, kind),
        });
        // `auth set` asks for the secret itself, hidden: it never goes on a command line
        item.command = on_server(&format!("sudo crabployd auth set {key}=<client id>"));
    }
    item
}

fn backups(state: &State) -> SetupItem {
    let on = crate::backup::load_config(&state.store).is_some();
    SetupItem {
        id: "backups".into(),
        title: "Backups".into(),
        why: "Encrypted copies of the server and its data.".into(),
        done: on,
        recommended: true,
        tag: RECOMMENDED.into(),
        status: if on { "On".into() } else { "Not set".into() },
        command: if on {
            None
        } else {
            on_computer("crabploy backup init")
        },
        docs: docs("/recovery"),
        ..Default::default()
    }
}

/// Done when the server's GitHub App is registered and installed on at least one account; the
/// installations are asked live from GitHub (one call).
async fn push(state: &State) -> SetupItem {
    let mut item = SetupItem {
        id: "push".into(),
        title: "Push to deploy".into(),
        why: "Deploy on every push, a preview per pull request.".into(),
        docs: docs("/github"),
        ..Default::default()
    };
    let Some((slug, accounts, install)) = crate::github::installed_on(state).await else {
        item.status = "Not set".into();
        item.command = on_computer(
            "crabploy git setup\n# or, for an organization: crabploy git setup --org <org>",
        );
        return item;
    };
    match accounts {
        Ok(a) if !a.is_empty() => {
            item.done = true;
            item.status = format!("Connected as {}", a.join(", "));
        }
        Ok(_) => {
            item.status = "Not installed".into();
            item.why = format!("Install the GitHub App {slug} on an account.");
            item.link = Some(SetupLink {
                label: "Install it on GitHub".into(),
                url: install,
            });
        }
        Err(m) => {
            item.status = "Can't reach GitHub".into();
            item.why = format!("Could not ask GitHub where {slug} is installed: {m}");
        }
    }
    item
}

fn config_path(state: &State) -> String {
    state
        .signin
        .path()
        .and_then(|p| p.parent())
        .map(|d| d.join("server.toml").display().to_string())
        .unwrap_or_else(|| "/etc/crabploy/server.toml".into())
}

/// "18 Mar 2027", in UTC.
fn day(secs: i64) -> String {
    let date = &crate::util::rfc3339(secs)[..10];
    let (y, rest) = date.split_at(4);
    let m: usize = rest[1..3].parse().unwrap_or(1);
    let d: u32 = rest[4..6].parse().unwrap_or(1);
    const MONTHS: [&str; 12] = [
        "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
    ];
    format!("{d} {} {y}", MONTHS[m.clamp(1, 12) - 1])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn day_is_short_and_in_utc() {
        assert_eq!(day(0), "1 Jan 1970");
        assert_eq!(day(1_805_000_000), "14 Mar 2027");
    }
}
