//! Email (ADR 0042) through the real HTTP API and the daemon's own SMTP client, against an SMTP
//! catcher in this process (`SMTP_TLS=none` on loopback). No Docker, no real mail server, no
//! email leaves the machine.

use crate::common::*;
use crate::oidc_support::server_env;
use crabploy_types::{AccountInfo, LoginResponse, Role, UserCreated};
use hyper::Method;
use serde_json::json;
use std::net::SocketAddr;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};

/// One email the catcher received.
#[derive(Debug, Clone)]
struct Caught {
    to: String,
    /// Every header, and the decoded plain-text part.
    headers: String,
    text: String,
}

#[derive(Clone)]
struct Catcher {
    port: u16,
    got: Arc<Mutex<Vec<Caught>>>,
}

fn b64_decode(s: &str) -> Vec<u8> {
    let val = |c: u8| -> Option<u32> {
        Some(match c {
            b'A'..=b'Z' => c - b'A',
            b'a'..=b'z' => c - b'a' + 26,
            b'0'..=b'9' => c - b'0' + 52,
            b'+' => 62,
            b'/' => 63,
            _ => return None,
        } as u32)
    };
    let mut out = Vec::new();
    let (mut acc, mut bits) = (0u32, 0);
    for c in s.bytes() {
        let Some(v) = val(c) else { continue };
        acc = (acc << 6) | v;
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((acc >> bits) as u8);
            acc &= (1 << bits) - 1;
        }
    }
    out
}

/// The headers, and the plain-text part decoded.
fn parse(data: &str) -> (String, String) {
    let (headers, body) = data.split_once("\r\n\r\n").unwrap_or((data, ""));
    let text = body
        .split(
            "Content-Type: text/plain; charset=utf-8\r\nContent-Transfer-Encoding: base64\r\n\r\n",
        )
        .nth(1)
        .and_then(|p| p.split("\r\n--").next())
        .map(|b| String::from_utf8_lossy(&b64_decode(b)).into_owned())
        .unwrap_or_default();
    (headers.to_owned(), text)
}

impl Catcher {
    async fn start() -> Catcher {
        let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = l.local_addr().unwrap().port();
        let got: Arc<Mutex<Vec<Caught>>> = Arc::default();
        let g = got.clone();
        tokio::spawn(async move {
            loop {
                let Ok((sock, _)) = l.accept().await else {
                    return;
                };
                let g = g.clone();
                tokio::spawn(async move {
                    let (r, mut w) = sock.into_split();
                    let mut r = BufReader::new(r);
                    let _ = w.write_all(b"220 catcher ESMTP\r\n").await;
                    let mut to = String::new();
                    loop {
                        let mut line = String::new();
                        if r.read_line(&mut line).await.unwrap_or(0) == 0 {
                            return;
                        }
                        let cmd = line.trim_end().to_owned();
                        let up = cmd.to_ascii_uppercase();
                        let reply: &[u8] = if up.starts_with("EHLO") {
                            b"250-catcher\r\n250 AUTH PLAIN LOGIN\r\n"
                        } else if up.starts_with("RCPT TO:") {
                            to = cmd[8..].trim_matches(['<', '>', ' ']).to_owned();
                            b"250 ok\r\n"
                        } else if up == "DATA" {
                            let _ = w.write_all(b"354 go\r\n").await;
                            let mut data = String::new();
                            loop {
                                let mut l = String::new();
                                if r.read_line(&mut l).await.unwrap_or(0) == 0 {
                                    return;
                                }
                                if l == ".\r\n" {
                                    break;
                                }
                                data.push_str(&l);
                            }
                            let (headers, text) = parse(&data);
                            g.lock().unwrap().push(Caught {
                                to: to.clone(),
                                headers,
                                text,
                            });
                            b"250 queued\r\n"
                        } else if up == "QUIT" {
                            let _ = w.write_all(b"221 bye\r\n").await;
                            return;
                        } else {
                            b"250 ok\r\n"
                        };
                        let _ = w.write_all(reply).await;
                    }
                });
            }
        });
        Catcher { port, got }
    }

    fn env(&self) -> Vec<(String, String)> {
        vec![
            ("SMTP_HOST".into(), "127.0.0.1".into()),
            ("SMTP_PORT".into(), self.port.to_string()),
            ("SMTP_TLS".into(), "none".into()),
            ("SMTP_USER".into(), "apikey".into()),
            ("SMTP_PASSWORD".into(), "test-password".into()),
            ("SMTP_FROM".into(), "Crabploy <crabploy@example.com>".into()),
        ]
    }

    /// Wait for the `n`-th email (1-based) to arrive, and return it.
    async fn nth(&self, n: usize) -> Caught {
        for _ in 0..200 {
            if let Some(m) = self.got.lock().unwrap().get(n - 1) {
                return m.clone();
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
        panic!(
            "email {n} never came; got {:?}",
            self.got
                .lock()
                .unwrap()
                .iter()
                .map(|m| m
                    .headers
                    .lines()
                    .find(|l| l.starts_with("Subject"))
                    .unwrap_or("")
                    .to_owned())
                .collect::<Vec<_>>()
        );
    }

    fn count(&self) -> usize {
        self.got.lock().unwrap().len()
    }

    /// Nothing more arrives for a moment. Sends go over loopback and arrive within a few ms; a
    /// late extra email would also break the exact count at the next step.
    async fn quiet(&self, expect: usize) {
        // sleep-ok: a negative check (no extra email) needs a window of time
        tokio::time::sleep(Duration::from_millis(150)).await;
        assert_eq!(self.count(), expect, "an email nobody asked for");
    }
}

/// The token in the first link to `page` in an email.
fn token_in(m: &Caught, page: &str) -> String {
    let at = m
        .text
        .find(&format!("/{page}?token="))
        .unwrap_or_else(|| panic!("no {page} link in {:?}", m.text));
    m.text[at..]
        .split("token=")
        .nth(1)
        .unwrap()
        .chars()
        .take_while(|c| c.is_ascii_hexdigit())
        .collect()
}

struct Setup {
    addr: SocketAddr,
    state: Arc<crabployd::state::State>,
    mail: Catcher,
}

async fn setup(email_on: bool, verified_only: bool) -> Setup {
    let mail = Catcher::start().await;
    let mut cfg = test_config(18083);
    cfg.verified_emails_only = verified_only;
    let values = if email_on { mail.env() } else { Vec::new() };
    let pairs: Vec<(&str, &str)> = values
        .iter()
        .map(|(k, v)| (k.as_str(), v.as_str()))
        .collect();
    cfg.env_path = Some(server_env(&pairs));
    let state = test_state(cfg);
    let addr = start_api(state.clone()).await;
    Setup { addr, state, mail }
}

async fn post(addr: SocketAddr, path: &str, token: Option<&str>, body: serde_json::Value) -> Reply {
    call(addr, Method::POST, path, token, Some(&body.to_string())).await
}

async fn add_user(s: &Setup, email: &str, role: &str, password: Option<&str>) -> UserCreated {
    let mut b = json!({"email": email, "role": role});
    if let Some(p) = password {
        b["password"] = json!(p);
    }
    let r = post(s.addr, "/v1/users", Some(KEY), b).await;
    assert_eq!(r.status, 201, "{}", r.body);
    serde_json::from_str(&r.body).unwrap()
}

async fn login(addr: SocketAddr, email: &str, pw: &str) -> Reply {
    post(
        addr,
        "/v1/login",
        None,
        json!({"email": email, "password": pw}),
    )
    .await
}

async fn session(addr: SocketAddr, email: &str, pw: &str) -> String {
    let r = login(addr, email, pw).await;
    assert_eq!(r.status, 200, "{}", r.body);
    serde_json::from_str::<LoginResponse>(&r.body)
        .unwrap()
        .token
}

const PW: &str = "a-long-enough-password";

#[tokio::test]
async fn without_smtp_nothing_is_sent_and_nothing_needs_email() {
    let s = setup(false, false).await;
    let m = call(s.addr, Method::GET, "/v1/auth/methods", None, None).await;
    assert!(m.body.contains("\"email\":false"), "{}", m.body);
    let created = add_user(&s, "dev@example.com", "developer", Some(PW)).await;
    assert!(!created.emailed);
    let r = post(
        s.addr,
        "/v1/password/forgot",
        None,
        json!({"email": "dev@example.com"}),
    )
    .await;
    assert_eq!(r.status, 409, "{}", r.body);
    // verified_emails_only is not set: an unverified account signs in as before
    session(s.addr, "dev@example.com", PW).await;
    s.mail.quiet(0).await;
}

#[tokio::test]
async fn an_invitation_lets_them_choose_a_password_once() {
    let s = setup(true, false).await;
    let m = call(s.addr, Method::GET, "/v1/auth/methods", None, None).await;
    assert!(m.body.contains("\"email\":true"), "{}", m.body);

    let created = add_user(&s, "ana@example.com", "developer", None).await;
    assert!(created.emailed);
    let mail = s.mail.nth(1).await;
    assert_eq!(mail.to, "ana@example.com");
    assert!(mail
        .headers
        .contains("From: Crabploy <crabploy@example.com>"));
    assert!(mail
        .headers
        .contains("Subject: You're invited to deploy.test"));
    assert!(mail.text.contains("Choose your password"), "{}", mail.text);
    let t = token_in(&mail, "invite");

    let r = post(
        s.addr,
        "/v1/password/reset",
        None,
        json!({"token": t, "password": PW}),
    )
    .await;
    assert_eq!(r.status, 200, "{}", r.body);
    // a link works once
    let again = post(
        s.addr,
        "/v1/password/reset",
        None,
        json!({"token": t, "password": PW}),
    )
    .await;
    assert_eq!(again.status, 410, "{}", again.body);
    let tok = session(s.addr, "ana@example.com", PW).await;
    let a: AccountInfo = serde_json::from_str(
        &call(s.addr, Method::GET, "/v1/account", Some(&tok), None)
            .await
            .body,
    )
    .unwrap();
    assert!(
        a.email_verified,
        "the link reached the inbox: the email is verified"
    );
    assert!(a.email);
    assert_eq!(a.alerts, None, "a Developer gets no alerts");
    // choosing the first password sends no "your password changed" notice
    s.mail.quiet(1).await;
}

#[tokio::test]
async fn forgot_password_emails_a_link_that_resets_and_signs_out_everywhere() {
    let s = setup(true, false).await;
    add_user(&s, "bo@example.com", "developer", Some(PW)).await;
    s.mail.nth(1).await; // the invitation (it only verifies: a password was chosen for them)
    let old = session(s.addr, "bo@example.com", PW).await;

    // a stranger's address gets the same answer, and no email
    let r = post(
        s.addr,
        "/v1/password/forgot",
        None,
        json!({"email": "nobody@example.com"}),
    )
    .await;
    assert_eq!(r.status, 200);
    let r = post(
        s.addr,
        "/v1/password/forgot",
        None,
        json!({"email": "Bo@Example.com"}),
    )
    .await;
    assert_eq!(r.status, 200);
    let mail = s.mail.nth(2).await;
    assert_eq!(mail.to, "bo@example.com");
    assert!(mail
        .headers
        .contains("Subject: Reset your password for deploy.test"));
    let t = token_in(&mail, "reset-password");
    // a reset token is no verify token
    let r = post(s.addr, "/v1/email/verify", None, json!({"token": t})).await;
    assert_eq!(r.status, 410);
    let r = post(
        s.addr,
        "/v1/password/reset",
        None,
        json!({"token": t, "password": "another-long-password"}),
    )
    .await;
    assert_eq!(r.status, 200, "{}", r.body);
    assert_eq!(
        call(s.addr, Method::GET, "/v1/whoami", Some(&old), None)
            .await
            .status,
        401,
        "the old session ended"
    );
    assert_eq!(login(s.addr, "bo@example.com", PW).await.status, 401);
    session(s.addr, "bo@example.com", "another-long-password").await;
    let notice = s.mail.nth(3).await;
    assert!(notice
        .headers
        .contains("Subject: Your password for deploy.test was changed"));
    assert_eq!(s.mail.count(), 3);
}

#[tokio::test]
async fn verified_emails_only_holds_the_session_back_until_the_link_is_opened() {
    let s = setup(true, true).await;
    add_user(&s, "cy@example.com", "admin", Some(PW)).await;
    let invite = s.mail.nth(1).await;
    assert!(
        invite.text.contains("Verify your email now"),
        "{}",
        invite.text
    );

    // the right password, but no session yet: a fresh link goes out
    let r = login(s.addr, "cy@example.com", PW).await;
    assert_eq!(r.status, 403, "{}", r.body);
    assert!(r.body.contains("email_unverified"), "{}", r.body);
    assert!(r.body.contains("We emailed a link"), "{}", r.body);
    let mail = s.mail.nth(2).await;
    assert!(mail
        .headers
        .contains("Subject: Verify your email for deploy.test"));
    // the newest link replaces the one in the invitation
    let r = post(
        s.addr,
        "/v1/email/verify",
        None,
        json!({"token": token_in(&invite, "verify-email")}),
    )
    .await;
    assert_eq!(r.status, 410);
    let r = post(
        s.addr,
        "/v1/email/verify",
        None,
        json!({"token": token_in(&mail, "verify-email")}),
    )
    .await;
    assert_eq!(r.status, 200, "{}", r.body);
    session(s.addr, "cy@example.com", PW).await;

    // an Owner is never locked out by it
    let hash = crabployd::auth::hash_password(PW).unwrap();
    s.state
        .store
        .create_user("owner@example.com", Role::Owner, &hash)
        .unwrap()
        .unwrap();
    session(s.addr, "owner@example.com", PW).await;
}

#[tokio::test]
async fn an_alert_goes_out_once_per_problem_and_once_when_it_is_over() {
    let s = setup(true, false).await;
    // the Developer first: once an Admin exists, the bootstrap key retires
    add_user(&s, "dev@example.com", "developer", Some(PW)).await;
    add_user(&s, "ops@example.com", "admin", Some(PW)).await;
    s.mail.nth(2).await; // the two invitations
    use crabployd::alerts::{problem, recovered, Kind};
    problem(
        &s.state,
        "disk",
        Kind::DiskFull,
        "The disk is almost full",
        "9.5 GB of 10 GB is used (95%).",
    );
    let alert = s.mail.nth(3).await;
    assert_eq!(alert.to, "ops@example.com", "Owners and Admins only");
    assert!(alert
        .headers
        .contains("Subject: [deploy.test] The disk is almost full"));
    assert!(alert.text.contains("9.5 GB of 10 GB"));
    // seen again: nobody is told again
    problem(
        &s.state,
        "disk",
        Kind::DiskFull,
        "The disk is almost full",
        "still full",
    );
    s.mail.quiet(3).await;
    recovered(
        &s.state,
        "disk",
        "The disk has room again",
        "5 GB of 10 GB is used (50%).",
    );
    let over = s.mail.nth(4).await;
    assert!(over
        .headers
        .contains("Subject: [deploy.test] The disk has room again"));
    // a recovery nobody was told about stays quiet
    recovered(&s.state, "disk", "The disk has room again", "again");
    s.mail.quiet(4).await;

    // alerts off for yourself: nothing comes
    let tok = session(s.addr, "ops@example.com", PW).await;
    let r = call(
        s.addr,
        Method::PUT,
        "/v1/account/alerts",
        Some(&tok),
        Some(r#"{"on":false}"#),
    )
    .await;
    assert_eq!(r.status, 200, "{}", r.body);
    let a: AccountInfo = serde_json::from_str(
        &call(s.addr, Method::GET, "/v1/account", Some(&tok), None)
            .await
            .body,
    )
    .unwrap();
    assert_eq!(a.alerts, Some(false));
    problem(
        &s.state,
        "backup",
        Kind::BackupFailed,
        "A backup failed",
        "the bucket said no",
    );
    s.mail.quiet(4).await;
}
