//! Logins, accounts, API keys and the audit log from the client side (slice 2, ADR 0010).
//!
//! Secrets are never printed except a newly created API key, once. Prompts go to stderr so
//! stdout stays clean for `--json`. Everything has a non-interactive form for agents and CI:
//! flags, `--password-stdin`, or environment variables.

use std::io::{BufRead, Write};

use crabploy_types::{
    code, exit, valid_password, AuditResponse, AuthMethods, DevicePoll, DeviceStart, DeviceStarted,
    Done, EmailSet, ErrorBody, ErrorResponse, KeysResponse, LoginRequest, LoginResponse, NewKey,
    NewKeyResponse, NewUser, PasswordChanged, RevokeKeys, RevokedResponse, Role, RollKey,
    RollKeyResponse, SessionsResponse, SetEmail, SetPassword, SetRole, TransferOwner, UserCreated,
    UserRemoved, UsersResponse, WhoAmI, MAX_ROLL_GRACE_SECS,
};
use hyper::Method;

use crate::cfg::{self, Config, Profile, Store};
use crate::cli::{Cli, KeyAction, LoginArgs, SessionAction, UserAction};
use crate::http::{Api, ApiError};
use crate::output::{exit_code_for, unresolved_body, Out};
use crate::{input, wait};

fn api_error(e: ApiError) -> ErrorBody {
    match e {
        ApiError::Unreachable(m) => {
            ErrorBody::new("unreachable", format!("cannot reach the server: {m}"))
                .hint("Check the server URL (`crabploy profiles`) and your network.")
        }
        ApiError::Server { error, .. } => error,
        ApiError::Other(m) => ErrorBody::new(code::INTERNAL, m),
    }
}

fn api_failure(out: &Out, e: ApiError) -> i32 {
    let e = api_error(e);
    out.error(&e);
    exit_code_for(&e.code)
}

fn interactive() -> bool {
    input::at_terminal()
}

/// Ask for a line on stderr; empty answer when stdin is closed.
fn prompt_line(label: &str) -> String {
    eprint!("{label}");
    let _ = std::io::stderr().flush();
    let mut s = String::new();
    let _ = std::io::stdin().lock().read_line(&mut s);
    s.trim().to_owned()
}

/// A secret from, in order: stdin (when asked), an environment variable, a hidden prompt.
fn secret(prompt: &str, env_name: &str, from_stdin: bool, why_not: &str) -> Result<String, String> {
    if from_stdin && interactive() {
        // nothing is piped in: ask, instead of waiting for a line without a word
        let s = input::hidden_line(prompt)?;
        if s.is_empty() {
            return Err("--password-stdin read an empty line".into());
        }
        return Ok(s);
    }
    if from_stdin {
        let mut s = String::new();
        wait::blocking(
            "Waiting for the password on standard input. Ctrl+C stops.",
            || std::io::stdin().lock().read_line(&mut s),
        )
        .map_err(|e| e.to_string())?;
        let s = s.trim_end_matches(['\r', '\n']).to_owned();
        if s.is_empty() {
            return Err("--password-stdin read an empty line".into());
        }
        return Ok(s);
    }
    if let Some(v) = std::env::var(env_name).ok().filter(|v| !v.is_empty()) {
        return Ok(v);
    }
    if interactive() {
        return rpassword::prompt_password(prompt).map_err(|e| e.to_string());
    }
    Err(why_not.to_owned())
}

/// A new password, asked twice when typed by a person.
fn new_password(
    prompt: &str,
    env_name: &str,
    from_stdin: bool,
    why_not: &str,
) -> Result<String, String> {
    let typed = !from_stdin && std::env::var(env_name).map_or(true, |v| v.is_empty());
    let pw = secret(prompt, env_name, from_stdin, why_not)?;
    valid_password(&pw)?;
    if typed && interactive() {
        let again = rpassword::prompt_password("Repeat it: ").map_err(|e| e.to_string())?;
        if again != pw {
            return Err("the two passwords differ".into());
        }
    }
    Ok(pw)
}

const NO_PASSWORD_HINT: &str =
    "Pipe the password in with --password-stdin, set CRABPLOY_PASSWORD, or run in a terminal.";

fn save_login(
    out: &Out,
    store: &Store,
    a: &LoginArgs,
    server: &str,
    token: &str,
    who: Option<&LoginResponse>,
    ident: Option<(&str, &str)>,
) -> i32 {
    let mut config: Config = match store.load() {
        Ok(c) => c,
        Err(m) => return out.fail("usage", m, None),
    };
    // The profile is made by logging in. Its name is --name, else the name this server already
    // has (so logging in again updates it instead of adding a second one), else its host.
    let existing = config
        .profiles
        .iter()
        .find(|(_, p)| cfg::authority(&p.server) == cfg::authority(server))
        .map(|(n, _)| n.clone());
    let name = a
        .name
        .clone()
        .or(existing)
        .unwrap_or_else(|| cfg::default_profile_name(server));
    if let Some(other) = config.profiles.get(&name) {
        if cfg::authority(&other.server) != cfg::authority(server) {
            return out.fail(
                "usage",
                format!("the profile {name:?} is already used for {}", other.server),
                Some("Pick another name with --name, or run `crabploy logout <name>` first."),
            );
        }
    }
    config.profiles.insert(
        name.clone(),
        Profile {
            server: server.to_owned(),
            username: ident.map(|(u, _)| u.to_owned()),
            role: ident.map(|(_, r)| r.to_owned()),
        },
    );
    // the one you logged in to last is the one commands use until you switch
    config.current = Some(name.clone());
    let stored = match store
        .save(&config)
        .and_then(|_| store.set_token(&name, token))
    {
        Ok(w) => w,
        Err(m) => return out.fail(code::INTERNAL, m, None),
    };
    let stored_key = match &stored {
        cfg::TokenWhere::Keychain => "keychain",
        cfg::TokenWhere::File(why) => {
            if let Some(e) = why {
                eprintln!("note: {e}, so the token was saved in a private file instead.");
            }
            "file"
        }
    };
    if out.json {
        out.json_value(&serde_json::json!({
            "ok": true,
            "profile": name,
            "server": server,
            "user": who.map(|w| w.user.clone()),
            "role": who.map(|w| w.role),
            "expires_at": who.map(|w| w.expires_at.clone()),
            "first_admin": who.is_some_and(|w| w.first_admin),
            "token_stored": stored_key,
        }));
    } else {
        match who {
            Some(w) => println!(
                "Logged in to {server} as {} ({}). Saved as {name:?} and now current; the token is in {}.",
                w.user,
                w.role.as_str(),
                stored.describe()
            ),
            None => println!(
                "Logged in. Saved {server} as {name:?} and now current; the token is in {}.",
                stored.describe()
            ),
        }
        if who.is_some_and(|w| w.first_admin) {
            println!("You are the Owner. Add teammates with `crabploy user add <email>` and CI keys with `crabploy key add --label <name>`.");
        }
    }
    exit::OK
}

/// After an account got a new email: saved profiles that show it show the new one.
fn rename_in_profiles(store: &Store, old: &str, new: &str) {
    let Ok(mut config) = store.load() else { return };
    let mut changed = false;
    for p in config.profiles.values_mut() {
        if p.username.as_deref() == Some(old) {
            p.username = Some(new.to_owned());
            changed = true;
        }
    }
    if changed {
        let _ = store.save(&config);
    }
}

/// `crabploy login <url>`: with a password (or the first-admin setup code), or with a token.
pub async fn login(out: &Out, store: &Store, a: &LoginArgs) -> i32 {
    let server = match cfg::normalize_server(&a.url) {
        Ok(s) => s,
        Err(m) => return out.fail("usage", m, None),
    };
    let wants_password = a.code.is_some() || a.email.is_some() || a.password;
    // 1. a ready-made token (an API key, or the slice 1 bootstrap key)
    if !wants_password {
        if let Some(token) = a.token.clone().filter(|t| !t.is_empty()) {
            let api = Api::new(&server, &token);
            let who = match api
                .json::<WhoAmI>(Method::GET, "/v1/whoami", None::<&()>)
                .await
            {
                Ok(w) => w,
                Err(e) => return api_failure(out, e),
            };
            let code = save_login(
                out,
                store,
                a,
                &server,
                &token,
                None,
                Some((who.user.as_str(), who.role.as_str())),
            );
            if code == exit::OK && !out.json {
                println!(
                    "It is a {} for {} ({}).",
                    who.kind,
                    who.user,
                    who.role.as_str()
                );
            }
            return code;
        }
        // 2. Google or GitHub, when the server has one: the default in a terminal (ADR 0032, 0039)
        if a.google || a.github || interactive() {
            match google_login(out, store, a, &server).await {
                GoogleOutcome::Done(code) => return code,
                GoogleOutcome::UsePassword => {}
                GoogleOutcome::NotConfigured if a.google || a.github => {
                    return out.fail(
                        code::NOT_FOUND,
                        format!(
                            "{} sign-in is not set up on this server",
                            if a.github { "GitHub" } else { "Google" }
                        ),
                        Some("Log in with your email and password, or ask the Owner to set it up on the server: `sudo crabployd auth set`."),
                    )
                }
                GoogleOutcome::NotConfigured => {}
            }
        }
        if !interactive() {
            return out.fail(
                "usage",
                "nothing to log in with",
                Some("Use --email with --password-stdin (or CRABPLOY_PASSWORD), or --code for a new server, or --token <api key>, or --google / --github."),
            );
        }
    }
    // 3. email and password, or the setup code for the first Owner
    let first_admin = a.code.is_some();
    let email = match a.email.clone().or_else(|| {
        ["CRABPLOY_EMAIL", "CRABPLOY_USERNAME"]
            .iter()
            .find_map(|k| std::env::var(k).ok().filter(|v| !v.is_empty()))
    }) {
        Some(u) => u,
        None if interactive() => prompt_line(if first_admin {
            "Your email (the Owner's account): "
        } else {
            "Email: "
        }),
        None => {
            return out.fail(
                "usage",
                "an email is needed: pass --email (or set CRABPLOY_EMAIL)",
                None,
            )
        }
    };
    let email = crabploy_types::account_key(&email);
    if let Err(m) = crabploy_types::valid_email(&email) {
        return out.fail("usage", m, None);
    }
    let password = if first_admin {
        new_password(
            "Choose a password (at least 10 characters): ",
            "CRABPLOY_PASSWORD",
            a.password_stdin,
            NO_PASSWORD_HINT,
        )
    } else {
        secret(
            "Password: ",
            "CRABPLOY_PASSWORD",
            a.password_stdin,
            NO_PASSWORD_HINT,
        )
    };
    let password = match password {
        Ok(p) => p,
        Err(m) => return out.fail("usage", m, Some(NO_PASSWORD_HINT)),
    };
    let label = std::env::var("HOSTNAME")
        .ok()
        .or_else(|| std::env::var("HOST").ok())
        .filter(|h| !h.is_empty());
    let api = Api::new(&server, "");
    let resp: LoginResponse = match api
        .json(
            Method::POST,
            "/v1/login",
            Some(&LoginRequest {
                email,
                password,
                code: a.code.clone(),
                label,
            }),
        )
        .await
    {
        Ok(r) => r,
        Err(e) => return api_failure(out, e),
    };
    save_login(
        out,
        store,
        a,
        &server,
        &resp.token,
        Some(&resp),
        Some((resp.user.as_str(), resp.role.as_str())),
    )
}

enum GoogleOutcome {
    Done(i32),
    UsePassword,
    NotConfigured,
}

fn machine_label() -> Option<String> {
    std::env::var("HOSTNAME")
        .ok()
        .or_else(|| std::env::var("HOST").ok())
        .or_else(|| {
            std::process::Command::new("hostname")
                .output()
                .ok()
                .and_then(|o| String::from_utf8(o.stdout).ok())
        })
        .map(|h| h.trim().to_owned())
        .filter(|h| !h.is_empty())
}

/// Open a URL in the browser on this machine, quietly; false when there is none (SSH, headless).
pub(crate) fn open_browser(url: &str) -> bool {
    if std::env::var_os("SSH_CONNECTION").is_some() || std::env::var_os("SSH_TTY").is_some() {
        return false;
    }
    let cmd = if cfg!(target_os = "macos") {
        "open"
    } else {
        "xdg-open"
    };
    std::process::Command::new(cmd)
        .arg(url)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
        .is_ok()
}

/// Sign in with Google or GitHub through the server's approval page: start, show the link and
/// the code, poll until the person has signed in (or types `p` for a password). Without
/// `--google` or `--github` the page offers every provider the server has, and the person picks.
async fn google_login(out: &Out, store: &Store, a: &LoginArgs, server: &str) -> GoogleOutcome {
    let api = Api::new(server, "");
    let wanted = if a.google {
        Some("google")
    } else if a.github {
        Some("github")
    } else {
        None
    };
    let started: DeviceStarted = match api
        .json(
            Method::POST,
            "/v1/login/device",
            Some(&DeviceStart {
                label: machine_label(),
                provider: wanted.map(str::to_owned),
            }),
        )
        .await
    {
        Ok(s) => s,
        Err(ApiError::Server { status: 404, .. }) => return GoogleOutcome::NotConfigured,
        Err(e) => return GoogleOutcome::Done(api_failure(out, e)),
    };
    let opened = !a.no_browser && interactive() && open_browser(&started.verification_url);
    // the providers the page offers, as the server said (an older server: Google)
    let names: Vec<&str> = started
        .provider
        .split(',')
        .map(|p| match p {
            "github" => "GitHub",
            _ => "Google",
        })
        .collect();
    eprintln!(
        "Sign in with {} {}:\n  {}\nYour code: {}  (check that the page shows the same code)",
        names.join(" or "),
        if opened {
            "in the browser that just opened, or here"
        } else {
            "by opening this link on any device"
        },
        started.verification_url,
        started.user_code
    );
    // a person can switch to a password: `p` then Enter
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel::<String>();
    if interactive() && !a.google && !a.github {
        eprintln!("Waiting... (type p and Enter to use a password instead)");
        std::thread::spawn(move || {
            // any other line (a stray Enter) is not an answer: keep listening. After `p` this
            // must stop, or it would take the password that is typed next.
            for line in std::io::stdin().lock().lines().map_while(Result::ok) {
                let line = line.trim().to_lowercase();
                let password = line == "p" || line == "password";
                if tx.send(line).is_err() || password {
                    break;
                }
            }
        });
    } else {
        eprintln!("Waiting for the sign-in to finish in the browser...");
        drop(tx);
    }
    let deadline =
        std::time::Instant::now() + std::time::Duration::from_secs(started.expires_in_secs);
    let every = std::time::Duration::from_secs(started.interval_secs.max(1));
    loop {
        if std::time::Instant::now() > deadline {
            return GoogleOutcome::Done(out.fail(
                code::UNAUTHORIZED,
                "the sign-in timed out (codes last 10 minutes)",
                Some("Run `crabploy login` again."),
            ));
        }
        tokio::select! {
            Some(line) = rx.recv() => {
                if line == "p" || line == "password" {
                    return GoogleOutcome::UsePassword;
                }
                continue;
            }
            _ = tokio::time::sleep(every) => {}
        }
        let r: Result<serde_json::Value, ApiError> = api
            .json(
                Method::POST,
                "/v1/login/device/poll",
                Some(&DevicePoll {
                    device_code: started.device_code.clone(),
                }),
            )
            .await;
        match r {
            Ok(v) if v.get("token").is_some() => {
                let resp: LoginResponse = match serde_json::from_value(v) {
                    Ok(r) => r,
                    Err(e) => {
                        return GoogleOutcome::Done(out.fail(code::INTERNAL, e.to_string(), None))
                    }
                };
                return GoogleOutcome::Done(save_login(
                    out,
                    store,
                    a,
                    server,
                    &resp.token,
                    Some(&resp),
                    Some((resp.user.as_str(), resp.role.as_str())),
                ));
            }
            Ok(_) => continue,
            Err(ApiError::Unreachable(m)) => {
                wait::say(&format!(
                    "Cannot reach {server} right now ({m}). Still trying."
                ));
            }
            Err(e) => return GoogleOutcome::Done(api_failure(out, e)),
        }
    }
}

/// What a command needs to call the server as the saved login.
fn target(cli: &Cli, out: &Out, store: &Store) -> Result<(cfg::Target, Api), i32> {
    match cfg::resolve(store, &cli.selection(None)) {
        Ok(t) => {
            let api = Api::new(&t.server, &t.token);
            Ok((t, api))
        }
        Err(e) => Err(out.unresolved(&e)),
    }
}

/// `crabploy logout [<profile>]`: end the session on the server, forget the saved token and
/// remove the profile.
pub async fn logout(cli: &Cli, out: &Out, store: &Store, profile: Option<&str>) -> i32 {
    // a named profile wins over everything; without one, the way any command picks a server
    let sel = match profile {
        Some(p) => cfg::Selection {
            profile_flag: Some(p.to_owned()),
            ..Default::default()
        },
        None => cli.selection(None),
    };
    let t = match cfg::resolve(store, &sel) {
        Ok(t) => t,
        Err(e) => return out.unresolved(&e),
    };
    let api = Api::new(&t.server, &t.token);
    // best effort: if the server is unreachable we still forget the login locally
    let server_side = api
        .json::<Done>(Method::POST, "/v1/logout", None::<&()>)
        .await
        .is_ok();
    let mut left_in_keychain = None;
    let (had, new_current) = if t.name == "env" {
        (false, None)
    } else {
        let had = match store.clear_token(&t.name) {
            Ok(h) => h,
            // the profile still goes: with its session ended it is of no use
            Err(cfg::TokenError::Keychain(e)) => {
                left_in_keychain = Some(e);
                false
            }
            Err(cfg::TokenError::File(m)) => return out.fail(code::INTERNAL, m, None),
        };
        let mut config = match store.load() {
            Ok(c) => c,
            Err(m) => return out.fail("usage", m, None),
        };
        config.profiles.remove(&t.name);
        if config.current.as_deref() == Some(t.name.as_str()) {
            // with exactly one left it is obvious; with several, say so rather than guess
            config.current = match config.profiles.len() {
                1 => config.profiles.keys().next().cloned(),
                _ => None,
            };
        }
        if let Err(m) = store.save(&config) {
            return out.fail(code::INTERNAL, m, None);
        }
        (had, config.current.clone())
    };
    if let Some(e) = left_in_keychain {
        return out.fail(
            "keychain_unavailable",
            format!(
                "removed the profile {:?}, but not its saved token: {e}. {}",
                t.name,
                if server_side {
                    "The server ended the session, so that token no longer works"
                } else {
                    "The server could not be told either, so that token may still work"
                }
            ),
            Some(&format!(
                "Remove it: `security delete-generic-password -s {} -a {}`",
                crate::keychain::SERVICE,
                t.name
            )),
        );
    }
    if out.json {
        out.json_value(&serde_json::json!({
            "ok": true, "profile": t.name, "revoked_on_server": server_side,
            "forgot_local_token": had, "current": new_current
        }));
    } else {
        println!(
            "Logged out of {}{}.",
            t.server,
            if server_side {
                ""
            } else {
                " (the server could not be told, so the session may stay valid until it expires)"
            }
        );
        if t.name != "env" && new_current.is_none() {
            println!("No profile is current now. `crabploy profiles` lists what is left; `crabploy use <name>` picks one.");
        }
    }
    exit::OK
}

pub async fn whoami(cli: &Cli, out: &Out, store: &Store) -> i32 {
    let sel = cli.selection(None);
    let t = match cfg::resolve(store, &sel) {
        Ok(t) => t,
        Err(e) => return unconfirmed(out, store, &sel, unresolved_body(&e)),
    };
    let limit = std::time::Duration::from_secs(15);
    match Api::new(&t.server, &t.token)
        .json_within::<WhoAmI>(limit, Method::GET, "/v1/whoami", None::<&()>)
        .await
    {
        Ok(w) => {
            if out.json {
                out.json_value(&serde_json::json!({
                    "ok": true, "server": t.server, "profile": t.name, "user": w.user,
                    "role": w.role, "kind": w.kind, "token_id": w.token_id, "label": w.label,
                    "expires_at": w.expires_at
                }));
            } else {
                println!(
                    "{} ({}) on {}, using a {}{}",
                    w.user,
                    w.role.as_str(),
                    t.server,
                    w.kind,
                    w.expires_at
                        .as_deref()
                        .map(|e| format!(", valid until {e}"))
                        .unwrap_or_default()
                );
            }
            exit::OK
        }
        Err(e) => unconfirmed(out, store, &sel, api_error(e)),
    }
}

/// `whoami` without an answer from the server: what is saved here, marked as such, and why.
fn unconfirmed(out: &Out, store: &Store, sel: &cfg::Selection, why: ErrorBody) -> i32 {
    let saved = cfg::saved_login(store, sel);
    let code = exit_code_for(&why.code);
    if out.json {
        let mut v = serde_json::to_value(ErrorResponse::new(why)).expect("serializable");
        v["saved"] = serde_json::json!(saved);
        out.json_value(&v);
    } else {
        if let Some(s) = &saved {
            println!("{}", saved_line(s, sel.env_token.is_some()));
        }
        out.error(&why);
    }
    code
}

fn saved_line(s: &cfg::SavedLogin, env_token: bool) -> String {
    let who = match (&s.user, &s.role) {
        _ if env_token => "CRABPLOY_TOKEN".to_owned(),
        (Some(u), Some(r)) => format!("{u} ({r})"),
        (Some(u), None) => u.clone(),
        _ => "unknown account".to_owned(),
    };
    let profile = if env_token {
        String::new()
    } else {
        format!(", profile {:?}, as saved at login", s.profile)
    };
    format!(
        "{who} on {}{profile}. Not confirmed by the server.",
        s.server
    )
}

pub async fn user(cli: &Cli, out: &Out, store: &Store, action: &UserAction) -> i32 {
    let (_, api) = match target(cli, out, store) {
        Ok(x) => x,
        Err(c) => return c,
    };
    match action {
        UserAction::Ls => match api
            .json::<UsersResponse>(Method::GET, "/v1/users", None::<&()>)
            .await
        {
            Ok(r) => {
                if out.json {
                    out.json_value(&r);
                } else {
                    let wide = r
                        .users
                        .iter()
                        .map(|u| u.user.len())
                        .max()
                        .unwrap_or(0)
                        .clamp(7, 40);
                    println!(
                        "{:<wide$} {:<10} {:<22} {:<22} LAST LOGIN",
                        "ACCOUNT", "ROLE", "SIGN-IN", "CREATED"
                    );
                    for u in r.users {
                        // how they sign in: a password, and the providers they used
                        let mut ways: Vec<&str> = Vec::new();
                        if u.password {
                            ways.push("password");
                        }
                        if u.google {
                            ways.push("google");
                        }
                        if u.github {
                            ways.push("github");
                        }
                        let method = if ways.is_empty() {
                            "invited".to_owned()
                        } else {
                            ways.join("+")
                        };
                        println!(
                            "{:<wide$} {:<10} {:<22} {:<22} {}",
                            u.user,
                            u.role.as_str(),
                            method,
                            u.created_at,
                            u.last_login.as_deref().unwrap_or("never")
                        );
                    }
                }
                exit::OK
            }
            Err(e) => api_failure(out, e),
        },
        UserAction::Add {
            email,
            role,
            password_stdin,
            no_password,
        } => {
            let email = email.trim().to_lowercase();
            if let Err(m) = crabploy_types::valid_email(&email) {
                return out.fail("usage", m, None);
            }
            let role = match user_role(out, role) {
                Ok(r) => r,
                Err(c) => return c,
            };
            // no password with --no-password, or by default when the server has Google or GitHub
            // sign-in, or sends email, and no password is piped in (ADR 0032, 0039, 0042): nothing
            // to share with them
            let google = !*password_stdin
                && std::env::var("CRABPLOY_NEW_PASSWORD").map_or(true, |v| v.is_empty())
                && api
                    .json::<AuthMethods>(Method::GET, "/v1/auth/methods", None::<&()>)
                    .await
                    .is_ok_and(|m| m.google || m.github || m.email);
            let passwordless = *no_password || google;
            let password = if passwordless {
                String::new()
            } else {
                match new_password(
                    &format!("Password for {email} (at least 10 characters): "),
                    "CRABPLOY_NEW_PASSWORD",
                    *password_stdin,
                    "Pipe the password in with --password-stdin, set CRABPLOY_NEW_PASSWORD, or run in a terminal (or --no-password for Google sign-in only).",
                ) {
                    Ok(p) => p,
                    Err(m) => return out.fail("usage", m, None),
                }
            };
            match api
                .json::<UserCreated>(
                    Method::POST,
                    "/v1/users",
                    Some(&NewUser {
                        email: email.clone(),
                        password,
                        role,
                    }),
                )
                .await
            {
                Ok(made) => {
                    if out.json {
                        out.json_value(&serde_json::json!({
                            "ok": true,
                            "user": made.user,
                            "role": role,
                            "password": made.password,
                            "emailed": made.emailed,
                        }));
                    } else if made.emailed && !made.password {
                        println!(
                            "Invited {} as {}. We emailed them a link to choose their password (it works for 7 days).",
                            made.user,
                            role.as_str(),
                        );
                    } else if made.emailed {
                        println!(
                            "Added {} as {}. Pass the password on; we emailed them a link to verify their email.",
                            made.user,
                            role.as_str()
                        );
                    } else if !made.password {
                        println!(
                            "Invited {} as {}. They sign in with Google or GitHub (whichever this server has): `crabploy login <this server>`.",
                            made.user,
                            role.as_str(),
                        );
                    } else {
                        println!(
                            "Added {} as {}. They sign in with this email and the password you chose.",
                            made.user,
                            role.as_str()
                        );
                    }
                    exit::OK
                }
                Err(e) => api_failure(out, e),
            }
        }
        UserAction::Email { name, email } => {
            let email = email.trim().to_lowercase();
            if let Err(m) = crabploy_types::valid_email(&email) {
                return out.fail("usage", m, None);
            }
            match api
                .json::<EmailSet>(
                    Method::PUT,
                    &format!("/v1/users/{name}/email"),
                    Some(&SetEmail {
                        email: email.clone(),
                    }),
                )
                .await
            {
                Ok(r) => {
                    // the saved profile shows who you are: keep it right when it is you
                    rename_in_profiles(store, name, &r.user);
                    if out.json {
                        out.json_value(
                            &serde_json::json!({"ok": true, "was": name, "user": r.user}),
                        );
                    } else {
                        println!("{name} now signs in as {}.", r.user);
                    }
                    exit::OK
                }
                Err(e) => api_failure(out, e),
            }
        }
        UserAction::Rm { name, revoke_keys } => {
            if !cli.yes && interactive() {
                let a = prompt_line(&format!(
                    "Remove {name} and end their sessions? Type the email to confirm: "
                ));
                if !a.trim().eq_ignore_ascii_case(name) {
                    return out.fail("usage", "not confirmed, nothing was removed", None);
                }
            } else if !cli.yes {
                return out.fail(
                    "usage",
                    format!("refusing to remove {name} without --yes in a non-interactive session"),
                    Some("Add --yes if you are sure."),
                );
            }
            let path = if *revoke_keys {
                format!("/v1/users/{name}?revoke_keys=1")
            } else {
                format!("/v1/users/{name}")
            };
            match api
                .json::<UserRemoved>(Method::DELETE, &path, None::<&()>)
                .await
            {
                Ok(r) => {
                    if out.json {
                        out.json_value(&serde_json::json!({
                            "ok": true, "removed": name, "sessions_ended": r.sessions_ended,
                            "keys_revoked": r.keys_revoked, "keys_left": r.keys_left
                        }));
                    } else {
                        println!(
                            "Removed {name}. {} session(s) ended; their next request fails.",
                            r.sessions_ended
                        );
                        if r.keys_revoked > 0 {
                            println!("{} API key(s) they created were revoked.", r.keys_revoked);
                        }
                        if r.keys_left > 0 {
                            println!(
                                "{} API key(s) they created still work (they belong to CI). `crabploy key revoke --user {name}` ends them.",
                                r.keys_left
                            );
                        }
                    }
                    exit::OK
                }
                Err(e) => api_failure(out, e),
            }
        }
        UserAction::SetRole { name, role } => {
            let role = match user_role(out, role) {
                Ok(r) => r,
                Err(c) => return c,
            };
            match api
                .json::<Done>(
                    Method::PUT,
                    &format!("/v1/users/{name}/role"),
                    Some(&SetRole { role }),
                )
                .await
            {
                Ok(_) => {
                    if out.json {
                        out.json_value(
                            &serde_json::json!({"ok": true, "user": name, "role": role}),
                        );
                    } else {
                        println!("{name} is now {}.", role.as_str());
                    }
                    exit::OK
                }
                Err(e) => api_failure(out, e),
            }
        }
        UserAction::TransferOwner {
            name,
            password_stdin,
        } => {
            let password = match secret(
                "Your password (to hand over the server): ",
                "CRABPLOY_PASSWORD",
                *password_stdin,
                "Pipe the password in with --password-stdin, set CRABPLOY_PASSWORD, or run in a terminal.",
            ) {
                Ok(p) => p,
                Err(m) => return out.fail("usage", m, None),
            };
            if !cli.yes && interactive() {
                let a = prompt_line(&format!(
                    "{name} becomes the Owner and you become an Admin. Type {name} to confirm: "
                ));
                if !a.trim().eq_ignore_ascii_case(name) {
                    return out.fail("usage", "not confirmed, nothing changed", None);
                }
            } else if !cli.yes {
                return out.fail(
                    "usage",
                    format!("refusing to hand the server to {name} without --yes in a non-interactive session"),
                    Some("Add --yes if you are sure."),
                );
            }
            match api
                .json::<Done>(
                    Method::POST,
                    "/v1/owner/transfer",
                    Some(&TransferOwner {
                        to: name.clone(),
                        password,
                    }),
                )
                .await
            {
                Ok(_) => {
                    if out.json {
                        out.json_value(&serde_json::json!({"ok": true, "owner": name}));
                    } else {
                        println!("{name} is now the Owner. You are an Admin.");
                    }
                    exit::OK
                }
                Err(e) => api_failure(out, e),
            }
        }
        UserAction::Passwd {
            name,
            password_stdin,
        } => {
            // no name: your own account
            let (own, name) = match name {
                Some(n) => (false, n.clone()),
                None => match api
                    .json::<WhoAmI>(Method::GET, "/v1/whoami", None::<&()>)
                    .await
                {
                    Ok(w) => (true, w.user),
                    Err(e) => return api_failure(out, e),
                },
            };
            let current = if own {
                match secret(
                    "Current password: ",
                    "CRABPLOY_PASSWORD",
                    false,
                    "Set CRABPLOY_PASSWORD to the current password, or run in a terminal.",
                ) {
                    Ok(p) => Some(p),
                    Err(m) => return out.fail("usage", m, None),
                }
            } else {
                None
            };
            let password = match new_password(
                &format!("New password for {name} (at least 10 characters): "),
                "CRABPLOY_NEW_PASSWORD",
                *password_stdin,
                "Pipe the password in with --password-stdin, set CRABPLOY_NEW_PASSWORD, or run in a terminal.",
            ) {
                Ok(p) => p,
                Err(m) => return out.fail("usage", m, None),
            };
            match api
                .json::<PasswordChanged>(
                    Method::PUT,
                    &format!("/v1/users/{name}/password"),
                    Some(&SetPassword { password, current }),
                )
                .await
            {
                Ok(r) => {
                    if out.json {
                        out.json_value(&serde_json::json!({"ok": true, "user": name, "sessions_revoked": true, "kept_session": r.kept_session}));
                    } else if r.kept_session {
                        println!("Password changed. Your other sessions were signed out; this one stays signed in.");
                    } else if own {
                        println!("Password changed. Your sessions ended, so log in again with `crabploy login`.");
                    } else {
                        println!("Password changed for {name}. Their sessions ended, so they log in again.");
                    }
                    exit::OK
                }
                Err(e) => api_failure(out, e),
            }
        }
    }
}

/// The role named on the command line for an account: developer or admin (`member` is the old
/// name of developer). The Owner role is only ever handed over.
fn user_role(out: &Out, name: &str) -> Result<Role, i32> {
    match Role::parse(name) {
        Some(Role::Owner) => Err(out.fail(
            "usage",
            "the Owner role is not given with --role: make the account, then `crabploy user transfer-owner <name>`",
            None,
        )),
        Some(r) => Ok(r),
        None => Err(out.fail("usage", "the role is developer or admin", None)),
    }
}

/// `90d` or `2w` as whole days. The server stores whole days.
pub fn parse_days(s: &str) -> Result<u32, String> {
    let s = s.trim();
    let (num, mult) = if let Some(n) = s.strip_suffix('d') {
        (n, 1)
    } else if let Some(n) = s.strip_suffix('w') {
        (n, 7)
    } else {
        return Err(format!(
            "{s:?} is not a length of time: use days or weeks, like 90d or 12w"
        ));
    };
    let n: u32 = num.parse().map_err(|_| {
        format!("{s:?} is not a length of time: use days or weeks, like 90d or 12w")
    })?;
    n.checked_mul(mult)
        .filter(|d| (1..=3650).contains(d))
        .ok_or_else(|| "the expiry is between 1 day and 10 years".into())
}

/// A value for a URL query: unreserved characters as they are, every other byte as `%XX`.
fn query_escape(v: &str) -> String {
    v.bytes()
        .map(|b| match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'.' | b'_' | b'~' => {
                (b as char).to_string()
            }
            _ => format!("%{b:02X}"),
        })
        .collect()
}

/// `30m`, `12h`, `1d`, `2w` as seconds, for `audit --since`.
pub fn parse_since(s: &str) -> Result<u64, String> {
    let s = s.trim();
    let split = s.len().saturating_sub(1);
    let (num, unit) = s.split_at(split);
    let n: u64 = num
        .parse()
        .map_err(|_| format!("{s:?} is not a length of time: use 30m, 12h, 1d or 2w"))?;
    let mult = match unit {
        "m" => 60,
        "h" => 3600,
        "d" => 86_400,
        "w" => 604_800,
        _ => {
            return Err(format!(
                "{s:?} is not a length of time: use 30m, 12h, 1d or 2w"
            ))
        }
    };
    Ok(n * mult)
}

pub async fn key(cli: &Cli, out: &Out, store: &Store, action: &KeyAction) -> i32 {
    let (_, api) = match target(cli, out, store) {
        Ok(x) => x,
        Err(c) => return c,
    };
    match action {
        KeyAction::Add {
            label,
            role,
            expires,
        } => {
            let role = match Role::parse(role) {
                Some(Role::Owner) => {
                    return out.fail(
                        "usage",
                        "an API key is never an Owner: use --role admin or --role developer",
                        None,
                    )
                }
                Some(r) => r,
                None => {
                    return out.fail("usage", "--role is developer or admin", None);
                }
            };
            let expires_in_days = match expires.as_deref().map(parse_days).transpose() {
                Ok(d) => d,
                Err(m) => return out.fail("usage", m, None),
            };
            match api
                .json::<NewKeyResponse>(
                    Method::POST,
                    "/v1/keys",
                    Some(&NewKey {
                        label: label.clone(),
                        role,
                        expires_in_days,
                    }),
                )
                .await
            {
                Ok(k) => {
                    if out.json {
                        out.json_value(&k);
                    } else {
                        println!("API key {} ({}, {}):", k.id, k.label, k.role.as_str());
                        println!("{}", k.key);
                        println!(
                            "Shown once: copy it now. {}Use it as CRABPLOY_TOKEN (CI) or `crabploy login <url> --token <key>`.",
                            k.expires_at
                                .as_deref()
                                .map(|e| format!("It expires {e}. "))
                                .unwrap_or_default()
                        );
                    }
                    exit::OK
                }
                Err(e) => api_failure(out, e),
            }
        }
        KeyAction::Ls { all } => {
            let path = if *all { "/v1/keys?all=1" } else { "/v1/keys" };
            match api
                .json::<KeysResponse>(Method::GET, path, None::<&()>)
                .await
            {
                Ok(r) => {
                    if out.json {
                        out.json_value(&r);
                    } else if r.keys.is_empty() {
                        println!("No API keys. Create one with `crabploy key add --label <name>`.");
                    } else {
                        println!(
                            "{:<14} {:<20} {:<8} {:<10} {:<22} STATUS",
                            "ID", "LABEL", "ROLE", "OWNER", "EXPIRES"
                        );
                        for k in r.keys {
                            println!(
                                "{:<14} {:<20} {:<8} {:<10} {:<22} {}",
                                k.id,
                                k.label,
                                k.role.as_str(),
                                k.owner,
                                k.expires_at.as_deref().unwrap_or("never"),
                                if k.revoked {
                                    "revoked".to_owned()
                                } else {
                                    format!(
                                        "last used {}",
                                        k.last_used.as_deref().unwrap_or("never")
                                    )
                                }
                            );
                        }
                    }
                    exit::OK
                }
                Err(e) => api_failure(out, e),
            }
        }
        KeyAction::Revoke { id, user, label } => match (id, user, label) {
            (Some(id), None, None) => {
                match api
                    .json::<Done>(Method::DELETE, &format!("/v1/keys/{id}"), None::<&()>)
                    .await
                {
                    Ok(_) => {
                        if out.json {
                            out.json_value(&serde_json::json!({"ok": true, "revoked": id}));
                        } else {
                            println!("Revoked {id}. Its next call will fail.");
                        }
                        exit::OK
                    }
                    Err(e) => api_failure(out, e),
                }
            }
            (None, None, None) => out.fail(
                "usage",
                "name a key id, or --user and/or --label to revoke several",
                None,
            ),
            (None, user, label) => {
                let what = match (user, label) {
                    (Some(u), Some(l)) => format!("every live key of {u} labelled {l:?}"),
                    (Some(u), None) => format!("every live key {u} created"),
                    (None, Some(l)) => format!("every live key labelled {l:?}"),
                    (None, None) => unreachable!(),
                };
                if !cli.yes {
                    if interactive() && !out.json {
                        let a = prompt_line(&format!("Revoke {what}? Type yes to confirm: "));
                        if a != "yes" {
                            return out.fail("usage", "not confirmed, nothing was revoked", None);
                        }
                    } else {
                        return out.fail(
                            "usage",
                            format!("refusing to revoke {what} without --yes in a non-interactive session"),
                            Some("Add --yes if you are sure."),
                        );
                    }
                }
                match api
                    .json::<RevokedResponse>(
                        Method::POST,
                        "/v1/keys/revoke",
                        Some(&RevokeKeys {
                            user: user.clone(),
                            label: label.clone(),
                        }),
                    )
                    .await
                {
                    Ok(r) => {
                        if out.json {
                            out.json_value(&r);
                        } else if r.revoked == 0 {
                            println!("Nothing revoked: there is no live key like that. `crabploy key ls` lists them.");
                        } else {
                            println!("Revoked {} key(s): {}", r.revoked, r.ids.join(", "));
                        }
                        exit::OK
                    }
                    Err(e) => api_failure(out, e),
                }
            }
            _ => out.fail("usage", "give a key id, or --user/--label, not both", None),
        },
        KeyAction::Roll { id, grace, expires } => {
            let grace_secs = match grace.as_deref().map(parse_grace).transpose() {
                Ok(g) => g,
                Err(m) => return out.fail("usage", m, None),
            };
            let expires_in_days = match expires.as_deref().map(parse_days).transpose() {
                Ok(d) => d,
                Err(m) => return out.fail("usage", m, None),
            };
            match api
                .json::<RollKeyResponse>(
                    Method::POST,
                    &format!("/v1/keys/{id}/roll"),
                    Some(&RollKey {
                        grace_secs,
                        expires_in_days,
                    }),
                )
                .await
            {
                Ok(r) => {
                    if out.json {
                        out.json_value(&r);
                    } else {
                        println!(
                            "New key {} for {:?} (replaces {}):",
                            r.id, r.label, r.rolled_from
                        );
                        println!("{}", r.key);
                        println!(
                            "Shown once: copy it now. {}",
                            match (&r.old_valid_until, r.old_revoked) {
                                (Some(u), _) => format!(
                                    "The old secret works until {u}; update CI before then."
                                ),
                                (None, true) =>
                                    "The old secret was revoked and no longer works.".to_owned(),
                                _ => String::new(),
                            }
                        );
                        if let Some(e) = &r.expires_at {
                            println!("The new key expires {e}.");
                        }
                    }
                    exit::OK
                }
                Err(e) => api_failure(out, e),
            }
        }
    }
}

/// `--grace`: `0`, or a length of time like 30s, 10m, 2h, 1d (at most 30 days), as seconds.
fn parse_grace(s: &str) -> Result<u64, String> {
    let s = s.trim();
    let secs = if s == "0" {
        0
    } else if let Some(n) = s.strip_suffix('s') {
        n.parse::<u64>()
            .map_err(|_| format!("{s:?} is not a length of time: use 30s, 10m, 2h or 1d"))?
    } else {
        parse_since(s)?
    };
    if secs > MAX_ROLL_GRACE_SECS {
        return Err("the grace period is at most 30 days".into());
    }
    Ok(secs)
}

/// `crabploy session ...`.
pub async fn session(cli: &Cli, out: &Out, store: &Store, action: &SessionAction) -> i32 {
    let (_, api) = match target(cli, out, store) {
        Ok(x) => x,
        Err(c) => return c,
    };
    match action {
        SessionAction::Ls { user, all } => {
            let mut q = Vec::new();
            if let Some(u) = user {
                q.push(format!("user={u}"));
            }
            if *all {
                q.push("all=1".to_owned());
            }
            let path = if q.is_empty() {
                "/v1/sessions".to_owned()
            } else {
                format!("/v1/sessions?{}", q.join("&"))
            };
            match api
                .json::<SessionsResponse>(Method::GET, &path, None::<&()>)
                .await
            {
                Ok(r) => {
                    if out.json {
                        out.json_value(&r);
                    } else if r.sessions.is_empty() {
                        println!("No sessions.");
                    } else {
                        println!(
                            "  {:<14} {:<12} {:<22} {:<22} {:<22} FROM",
                            "ID", "USER", "CREATED", "LAST USED", "EXPIRES"
                        );
                        for x in r.sessions {
                            let from =
                                [x.label.as_deref(), x.ip.as_deref(), x.user_agent.as_deref()]
                                    .into_iter()
                                    .flatten()
                                    .collect::<Vec<_>>()
                                    .join(" · ");
                            println!(
                                "{} {:<14} {:<12} {:<22} {:<22} {:<22} {}{}",
                                if x.current { "*" } else { " " },
                                x.id,
                                x.user,
                                x.created_at,
                                x.last_used.as_deref().unwrap_or("never"),
                                x.expires_at.as_deref().unwrap_or("never"),
                                from,
                                if x.revoked { "  (ended)" } else { "" }
                            );
                        }
                        println!("(* is the session this command used.)");
                    }
                    exit::OK
                }
                Err(e) => api_failure(out, e),
            }
        }
        SessionAction::Revoke {
            id,
            user,
            all,
            keep_current,
        } => match (id, *all) {
            (Some(id), false) => {
                match api
                    .json::<Done>(Method::DELETE, &format!("/v1/sessions/{id}"), None::<&()>)
                    .await
                {
                    Ok(_) => {
                        if out.json {
                            out.json_value(&serde_json::json!({"ok": true, "revoked": id}));
                        } else {
                            println!("Signed out session {id}. Its next request fails.");
                        }
                        exit::OK
                    }
                    Err(e) => api_failure(out, e),
                }
            }
            (None, true) => {
                // your own account unless --user names another (an admin)
                let name = match user {
                    Some(u) => u.clone(),
                    None => match api
                        .json::<WhoAmI>(Method::GET, "/v1/whoami", None::<&()>)
                        .await
                    {
                        Ok(w) => w.user,
                        Err(e) => return api_failure(out, e),
                    },
                };
                let path = if *keep_current {
                    format!("/v1/users/{name}/sessions?keep_current=1")
                } else {
                    format!("/v1/users/{name}/sessions")
                };
                match api
                    .json::<RevokedResponse>(Method::DELETE, &path, None::<&()>)
                    .await
                {
                    Ok(r) => {
                        if out.json {
                            out.json_value(&serde_json::json!({"ok": true, "user": name, "revoked": r.revoked}));
                        } else {
                            println!("Signed {name} out of {} session(s).", r.revoked);
                        }
                        exit::OK
                    }
                    Err(e) => api_failure(out, e),
                }
            }
            _ => out.fail(
                "usage",
                "give a session id, or --all (with --user NAME for someone else)",
                None,
            ),
        },
    }
}

pub async fn audit(
    cli: &Cli,
    out: &Out,
    store: &Store,
    since: Option<&str>,
    limit: usize,
    app: Option<&str>,
    user: Option<&str>,
) -> i32 {
    let (_, api) = match target(cli, out, store) {
        Ok(x) => x,
        Err(c) => return c,
    };
    let mut path = format!("/v1/audit?limit={limit}");
    for (name, value) in [("app", app), ("actor", user)] {
        if let Some(v) = value {
            path.push_str(&format!("&{name}={}", query_escape(v)));
        }
    }
    if let Some(s) = since {
        match parse_since(s) {
            Ok(secs) => path.push_str(&format!("&since={secs}")),
            Err(m) => return out.fail("usage", m, None),
        }
    }
    match api
        .json::<AuditResponse>(Method::GET, &path, None::<&()>)
        .await
    {
        Ok(r) => {
            if out.json {
                out.json_value(&r);
            } else if r.entries.is_empty() {
                println!("Nothing recorded in that time.");
            } else {
                for e in r.entries {
                    println!(
                        "{}  {:<10} {:<12} {:<18} {:<7} {}",
                        e.at, e.actor, e.action, e.target, e.result, e.detail
                    );
                }
            }
            exit::OK
        }
        Err(e) => api_failure(out, e),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn expiry_and_since_parsing() {
        assert_eq!(parse_days("90d"), Ok(90));
        assert_eq!(parse_days("2w"), Ok(14));
        assert!(parse_days("0d").is_err());
        assert!(parse_days("90").is_err());
        assert!(parse_days("5000d").is_err());
        assert!(parse_days("x").is_err());
        assert_eq!(parse_since("30m"), Ok(1800));
        assert_eq!(parse_since("1d"), Ok(86_400));
        assert_eq!(parse_since("2w"), Ok(1_209_600));
        assert!(parse_since("1y").is_err());
        assert!(parse_since("").is_err());
    }

    use crate::keychain::fake::{bounded, Fake, Mood};
    use clap::Parser;

    /// A saved login `gc` on a server nobody can reach, and this keychain.
    fn saved(name: &str, k: &std::sync::Arc<Fake>) -> Store {
        let dir = std::env::temp_dir().join(format!(
            "crabploy-account-{name}-{}-{:?}",
            std::process::id(),
            std::time::Instant::now()
        ));
        let store = Store::with_keychain(dir, bounded(k));
        let mut config = Config::default();
        config.profiles.insert(
            "gc".into(),
            Profile {
                server: "http://127.0.0.1:1".into(),
                username: Some("carlo@example.com".into()),
                role: Some("owner".into()),
            },
        );
        config.current = Some("gc".into());
        store.save(&config).unwrap();
        store
    }

    #[tokio::test]
    async fn whoami_ends_with_an_error_when_the_keychain_does_not_hand_over_the_token() {
        for mood in [Mood::Hangs, Mood::Refuses] {
            let store = saved("whoami", &Fake::new(mood, &[("gc", "tk")]));
            let cli = Cli::parse_from(["crabploy", "whoami", "--profile", "gc"]);
            // not 3 ("not logged in"), and not 5: the server was never asked
            assert_eq!(
                whoami(&cli, &Out { json: false }, &store).await,
                exit::UNEXPECTED
            );
        }
    }

    #[tokio::test]
    async fn logout_removes_the_profile_but_fails_when_the_keychain_keeps_the_token() {
        let k = Fake::new(Mood::Refuses, &[("gc", "old")]);
        let store = saved("logout", &k);
        store.set_token("gc", "new").unwrap();
        let cli = Cli::parse_from(["crabploy", "logout", "gc"]);
        let code = logout(&cli, &Out { json: false }, &store, Some("gc")).await;
        assert_eq!(code, exit::UNEXPECTED);
        assert!(store.load().unwrap().profiles.is_empty());
    }
}
