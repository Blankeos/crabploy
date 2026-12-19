//! The server setup checklist (ADR 0043): `GET /v1/server/setup`. Every row is read live from
//! where its setting really lives (server.toml, server.env, the store, the certificate store);
//! nothing here is stored. Adding a row is one function in `items`.

use crabploy_types::{ServerSetup, SetupCommand, SetupItem, SetupLink, DOCS_URL};

use crate::state::State;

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
    let signin = crate::oidc::configured(state);
    let domain = domain(state);
    let own_domain = domain.done;
    let items = vec![
        domain,
        verified(state),
        email(state),
        sign_in(
            "google",
            "Google sign-in",
            "People sign in with their Google account instead of a password.",
            signin.contains(&crate::oidc::Kind::Google),
            own_domain,
            "GOOGLE_CLIENT_ID",
            "/sign-in-google",
        ),
        sign_in(
            "github",
            "GitHub sign-in",
            "People sign in with their GitHub account instead of a password.",
            signin.contains(&crate::oidc::Kind::Github),
            true,
            "GITHUB_CLIENT_ID",
            "/sign-in-github",
        ),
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
        title: "Server domain with HTTPS".into(),
        why: "HTTPS for the dashboard and the CLI; Google sign-in and push to deploy need it too."
            .into(),
        recommended: true,
        docs: docs("/server-toml#host"),
        ..Default::default()
    };
    if let Some(problem) = crate::github::address_problem(cfg) {
        // "x is a generated address under sslip.io; a GitHub App needs ..." -> the first part
        let first = problem.split(';').next().unwrap_or(&problem).trim();
        item.status = format!(
            "{}. Point your domain's DNS here, set host = \"your.domain\" in server.toml, then restart.",
            capitalize(first)
        );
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
            item.status = format!("{host}, HTTPS until {}", day(c.not_after));
        }
        Some(_) => {
            item.status =
                format!("{host}: the certificate has expired; the server keeps trying to renew it")
        }
        None => {
            item.status =
                format!("{host}: waiting for the certificate (the domain's DNS must point here)")
        }
    }
    item
}

/// `verified_emails_only` in server.toml, as it applies now (it needs a way to verify).
fn verified(state: &State) -> SetupItem {
    let mut item = SetupItem {
        id: "verified".into(),
        title: "Verified emails only".into(),
        why: "Only people who proved their email can sign in. Owners are never held back.".into(),
        recommended: true,
        docs: docs("/email#-verified-emails-only"),
        ..Default::default()
    };
    if crate::notify::verified_only(state) {
        item.done = true;
        item.status = "On, set in server.toml".into();
        return item;
    }
    item.status = if state.cfg.verified_emails_only {
        "On in server.toml, but nobody can verify an email yet: set up email, Google or GitHub sign-in".into()
    } else {
        "Off. Add verified_emails_only = true to server.toml, then restart.".into()
    };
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
        title: "Email for alerts and accounts".into(),
        why: "Invitations, password resets and verify links by email, and a message when something breaks."
            .into(),
        docs: docs("/email#-set-it-up"),
        ..Default::default()
    };
    match crate::notify::smtp(state) {
        Some(smtp) => {
            item.done = true;
            item.status = format!("On, sending as {}", smtp.from);
        }
        None => {
            item.status = "Off".into();
            // SMTP_PASSWORD with no value is asked for, hidden: it never goes on a command line
            item.command = on_server(
                "sudo crabployd env set SMTP_HOST=smtp.example.com SMTP_USER=<user> SMTP_PASSWORD SMTP_FROM=\"Crabploy <crabploy@example.com>\"\nsudo crabployd email test you@example.com",
            );
        }
    }
    item
}

#[allow(clippy::too_many_arguments)]
fn sign_in(
    id: &str,
    title: &str,
    why: &str,
    on: bool,
    possible: bool,
    key: &str,
    page: &str,
) -> SetupItem {
    let mut item = SetupItem {
        id: id.into(),
        title: title.into(),
        why: why.into(),
        done: on,
        docs: docs(page),
        ..Default::default()
    };
    if on {
        item.status = "On, set in server.env".into();
    } else if !possible {
        item.status = "Needs the server's own domain with HTTPS first".into();
    } else {
        item.status = "Off".into();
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
        why: "Encrypted copies of the server and your apps' data, to rebuild a lost server.".into(),
        done: on,
        recommended: true,
        status: if on { "On".into() } else { "Not set up".into() },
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
        title: "Push to deploy from GitHub".into(),
        why: "Every push deploys, and every pull request gets a preview.".into(),
        docs: docs("/github"),
        ..Default::default()
    };
    let Some((slug, accounts, install)) = crate::github::installed_on(state).await else {
        item.status = "Not set up".into();
        item.command = on_computer(
            "crabploy git setup\n# or, for an organization: crabploy git setup --org <org>",
        );
        return item;
    };
    match accounts {
        Ok(a) if !a.is_empty() => {
            item.done = true;
            let apps = state.store.git_connections().map(|c| c.len()).unwrap_or(0);
            item.status = format!(
                "Connected as {}{}",
                a.join(", "),
                match apps {
                    0 => String::new(),
                    1 => ", 1 app connected".into(),
                    n => format!(", {n} apps connected"),
                }
            );
        }
        Ok(_) => {
            item.status =
                format!("The GitHub App {slug} is registered but not installed on any account yet");
            item.link = Some(SetupLink {
                label: "Install it on GitHub".into(),
                url: install,
            });
        }
        Err(m) => {
            item.status = format!(
            "The GitHub App {slug} is registered; could not ask GitHub where it is installed: {m}"
        )
        }
    }
    item
}

fn capitalize(s: &str) -> String {
    let mut c = s.chars();
    match c.next() {
        Some(f) => f.to_uppercase().chain(c).collect(),
        None => String::new(),
    }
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
