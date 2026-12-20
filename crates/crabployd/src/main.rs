//! `crabployd`: the Crabploy daemon. Its commands are listed in `cli_help.rs`, which `--help`
//! prints and the docs page is generated from.

use std::path::PathBuf;

use crabployd::auth;
use crabployd::config::{Config, DEFAULT_CONFIG_PATH};

fn flag(args: &[String], name: &str) -> Option<String> {
    args.iter()
        .position(|a| a == name)
        .and_then(|i| args.get(i + 1))
        .cloned()
}

fn has(args: &[String], name: &str) -> bool {
    args.iter().any(|a| a == name)
}

fn config_path(args: &[String]) -> PathBuf {
    flag(args, "--config")
        .map(PathBuf::from)
        .unwrap_or_else(|| DEFAULT_CONFIG_PATH.into())
}

fn init(args: &[String]) -> Result<(), String> {
    let path = config_path(args);
    if path.exists() && !has(args, "--force") {
        return Err(format!(
            "{} already exists, so this server is already initialised. Use --force to overwrite it (this replaces the bootstrap key).",
            path.display()
        ));
    }
    let host = flag(args, "--host").ok_or("--host is required, e.g. --host deploy.example.com")?;
    let key = auth::new_key();
    let code = auth::new_setup_code();
    let mut cfg: Config = toml::from_str(&format!(
        "host = \"{host}\"\nbootstrap_key_hash = \"{}\"\nsetup_code_hash = \"{}\"\n",
        auth::hash_key(&key),
        auth::hash_key(&code)
    ))
    .map_err(|e| e.to_string())?;
    cfg.acme_email = flag(args, "--email");
    cfg.server_id = crabployd::util::random_hex(8);
    if let Some(d) = flag(args, "--data-dir") {
        cfg.data_dir = d.into();
    }
    cfg.tls = !has(args, "--no-tls");
    if let Some(ip) = flag(args, "--public-ip") {
        cfg.public_ip = Some(ip.parse().map_err(|e| format!("--public-ip: {e}"))?);
    }
    // Only for local development and tests; the installer never passes these.
    for (name, slot) in [
        ("--http-listen", &mut cfg.http_listen),
        ("--https-listen", &mut cfg.https_listen),
        ("--api-listen", &mut cfg.api_listen),
    ] {
        if let Some(v) = flag(args, name) {
            *slot = v.parse().map_err(|e| format!("{name}: {e}"))?;
        }
    }
    cfg.validate()?;
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)
            .map_err(|e| format!("cannot create {}: {e}", dir.display()))?;
    }
    // 0600 from the moment the file exists (it holds the hashes of the bootstrap key and setup
    // code), and back to 0600 if an older file was looser
    {
        use std::io::Write;
        let mut o = std::fs::OpenOptions::new();
        o.write(true).create(true).truncate(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            o.mode(0o600);
        }
        let mut f = o
            .open(&path)
            .map_err(|e| format!("cannot write {}: {e}", path.display()))?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            f.set_permissions(std::fs::Permissions::from_mode(0o600))
                .map_err(|e| format!("cannot write {}: {e}", path.display()))?;
        }
        f.write_all(cfg.to_file_text().as_bytes())
            .map_err(|e| format!("cannot write {}: {e}", path.display()))?;
    }
    println!("Wrote {}", path.display());
    println!("Bootstrap key (shown once, keep it safe): {key}");
    println!("Setup code (shown once, spent by the first admin login): {code}");
    Ok(())
}

/// `crabployd user email <account> <email>`: give an account an email on the server itself. Every
/// account needs one (ADR 0038), and a store from before that with an account without one is not
/// migrated (the daemon says so and stops); this fixes it without starting the daemon.
fn user_email(args: &[String]) -> Result<(), String> {
    let usage = "usage: crabployd user email <account> <email> [--config PATH]";
    if args.get(1).map(String::as_str) != Some("email") {
        return Err(usage.into());
    }
    let mut words = Vec::new();
    let mut it = args.iter().skip(2);
    while let Some(a) = it.next() {
        if a == "--config" {
            it.next();
        } else {
            words.push(a.clone());
        }
    }
    let [account, email] = words.as_slice() else {
        return Err(usage.into());
    };
    let email = email.trim().to_lowercase();
    crabploy_types::valid_email(&email)?;
    let cfg = Config::load(&config_path(args))?;
    let store =
        crabployd::store::Store::open_to_add_emails(&cfg.db_path()).map_err(|e| e.to_string())?;
    let key = crabploy_types::account_key(account);
    match store.set_email(&key, &email).map_err(|e| e.to_string())? {
        Ok(Some(new)) => {
            let _ = store.add_audit(
                "local-admin",
                None,
                "user.email",
                &new,
                "ok",
                &format!("was {key}"),
                None,
            );
            println!("{key} now signs in as {new}.");
        }
        Ok(None) => return Err(format!("no account {key}")),
        Err(_) => return Err(format!("another account already has the email {email}")),
    }
    drop(store);
    // the rest of the migration runs now if nothing else is missing an email
    match crabployd::store::Store::open(&cfg.db_path()) {
        Ok(_) => println!("Every account has an email: start crabployd (`sudo systemctl start crabployd`), or upgrade again."),
        Err(e) => println!("{e}"),
    }
    Ok(())
}

/// Recovery on the server itself: set a new random password for the Owner (creating the account if
/// it does not exist; any other Owner becomes an Admin), revoking its sessions. Needs read and write access to the data directory,
/// which is the same trust as root on this machine.
fn reset_admin(args: &[String]) -> Result<(), String> {
    let name = flag(args, "--email")
        .ok_or("--email is required, e.g. --email you@example.com")?
        .trim()
        .to_lowercase();
    crabploy_types::valid_email(&name)?;
    let cfg = Config::load(&config_path(args))?;
    let store = crabployd::store::Store::open(&cfg.db_path()).map_err(|e| e.to_string())?;
    let existed = store.get_user(&name).map_err(|e| e.to_string())?.is_some();
    let password = auth::new_password();
    let hash = auth::hash_password(&password)?;
    if existed {
        store
            .set_password(&name, &hash)
            .map_err(|e| e.to_string())?;
    } else if store
        .create_user(&name, crabploy_types::Role::Developer, &hash)
        .map_err(|e| e.to_string())?
        .is_err()
    {
        return Err(format!(
            "cannot create {name}: another account has that email"
        ));
    }
    // recovery gives the account back the whole server: it becomes the Owner, and is the only one
    store.make_owner(&name).map_err(|e| e.to_string())?;
    // Recovery may follow a break-in: a Google identity linked to this account is unlinked (it
    // links again on the next Google sign-in, by the account's email, which is shown below to
    // check), and `--revoke-keys` ends every API key on the server.
    let unlinked = store.unlink_providers(&name).map_err(|e| e.to_string())?;
    let revoked_keys = if args.iter().any(|a| a == "--revoke-keys") {
        Some(
            store
                .revoke_keys_where(None, None, &|_| true)
                .map_err(|e| e.to_string())?
                .len(),
        )
    } else {
        None
    };
    // the bootstrap key and the setup code are no longer a way in once an admin exists
    let _ = store.meta_set("setup_code_spent", "reset-admin");
    let _ = store.add_audit(
        "local-admin",
        None,
        "reset-admin",
        &name,
        "ok",
        if existed {
            "password reset"
        } else {
            "account created"
        },
        None,
    );
    println!(
        "{} {name}, now the Owner. New password (shown once, change it after logging in): {password}",
        if existed { "Reset" } else { "Created" }
    );
    if unlinked {
        println!(
            "Google and GitHub sign-in for {name} were unlinked; each links again on the next sign-in there."
        );
    }
    if unlinked {
        println!("Google and GitHub sign-in use {name}, so check it is yours.");
    }
    match revoked_keys {
        Some(n) => println!("Revoked {n} API keys."),
        None => println!("API keys still work: `crabploy key ls` lists them, `--revoke-keys` here ends them all."),
    }
    println!("Failed-login counters live in memory: restart crabployd (`systemctl restart crabployd`) to clear a lockout.");
    Ok(())
}

/// The first account, made on the server by the install wizard: `crabployd create-owner --email
/// EMAIL` reads the password from standard input (first line), so it never shows up in the process
/// list, the shell history or a log. It becomes the Owner. Refused once an Owner exists, so a
/// re-run or an upgrade cannot replace the account (`reset-admin` is the recovery path).
fn create_owner(args: &[String]) -> Result<(), String> {
    let name = flag(args, "--email")
        .ok_or("--email is required, e.g. --email you@example.com")?
        .trim()
        .to_lowercase();
    crabploy_types::valid_email(&name)?;
    let mut line = String::new();
    std::io::stdin()
        .read_line(&mut line)
        .map_err(|e| format!("cannot read the password from standard input: {e}"))?;
    let password = line.trim_end_matches(['\n', '\r']);
    crabploy_types::valid_password(password)?;
    let cfg = Config::load(&config_path(args))?;
    let store = crabployd::store::Store::open(&cfg.db_path()).map_err(|e| e.to_string())?;
    if store.count_owners().map_err(|e| e.to_string())? > 0 {
        let owner = store
            .owner_name()
            .map_err(|e| e.to_string())?
            .unwrap_or_default();
        return Err(format!(
            "this server already has an Owner ({owner}); to set a new password use: crabployd reset-admin --email {owner}"
        ));
    }
    let hash = auth::hash_password(password)?;
    if store
        .create_user(&name, crabploy_types::Role::Developer, &hash)
        .map_err(|e| e.to_string())?
        .is_err()
    {
        return Err(format!(
            "cannot create {name}: another account has that email"
        ));
    }
    store.make_owner(&name).map_err(|e| e.to_string())?;
    // the bootstrap key and the setup code are no longer a way in once an admin exists
    let _ = store.meta_set("setup_code_spent", "create-owner");
    let _ = store.add_audit(
        "local-admin",
        None,
        "create-owner",
        &name,
        "ok",
        "account created on the server",
        None,
    );
    println!("Created {name}, the Owner.");
    Ok(())
}

/// Read a secret line from the terminal without echoing it (stty), or from stdin when piped.
fn read_secret(prompt: &str) -> Result<String, String> {
    use std::io::{BufRead, IsTerminal, Write};
    let tty = std::io::stdin().is_terminal();
    if tty {
        eprint!("{prompt}");
        let _ = std::io::stderr().flush();
        let _ = std::process::Command::new("stty").arg("-echo").status();
    }
    let mut line = String::new();
    let r = std::io::stdin().lock().read_line(&mut line);
    if tty {
        let _ = std::process::Command::new("stty").arg("echo").status();
        eprintln!();
    }
    r.map_err(|e| format!("cannot read the client secret: {e}"))?;
    Ok(line.trim().to_owned())
}

/// `crabployd env set|ls|unset` (also by its older name, `auth`): the server's secrets kept in
/// `server.env` next to `server.toml`: the sign-in providers' client credentials (ADR 0039) and
/// the optional SMTP settings (ADR 0042). Only a helper for that file: a hand edit works the
/// same, and the daemon re-reads the file when it changes.
fn env_cmd(args: &[String]) -> Result<(), String> {
    use crabployd::server_env::{self as env, KEYS};
    let usage = "usage: crabployd env set KEY=VALUE... | env ls | env unset KEY...\n  keys: GOOGLE_CLIENT_ID GOOGLE_CLIENT_SECRET GITHUB_CLIENT_ID GITHUB_CLIENT_SECRET\n        SMTP_HOST SMTP_PORT SMTP_TLS SMTP_USER SMTP_PASSWORD SMTP_FROM";
    let conf = config_path(args);
    let cfg = Config::load(&conf)?;
    let path = env::path_for(&conf);
    // works before the daemon's first start too (the data folder may not exist yet)
    std::fs::create_dir_all(&cfg.data_dir)
        .map_err(|e| format!("cannot create {}: {e}", cfg.data_dir.display()))?;
    let store = crabployd::store::Store::open(&cfg.db_path()).map_err(|e| e.to_string())?;
    // Google settings an older build kept in the database move into the file first
    if env::move_from_store(&store, &path, Some(&conf))? {
        println!(
            "Moved the Google sign-in settings from the database into {}.",
            path.display()
        );
    }
    let base = crabployd::oidc::base_for(&cfg);
    // the words after `auth <action>`, without --config and its value
    let mut words = Vec::new();
    let mut it = args.iter().skip(2);
    while let Some(a) = it.next() {
        if a == "--config" {
            it.next();
        } else if a != "--yes" {
            words.push(a.clone());
        }
    }
    let text_now = match std::fs::read_to_string(&path) {
        Ok(t) => t,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => env::HEADER.to_owned(),
        Err(e) => return Err(format!("cannot read {}: {e}", path.display())),
    };
    match args.get(1).map(String::as_str) {
        Some("ls") => {
            println!("{}", path.display());
            let values = match env::parse(&text_now) {
                Ok(v) => v,
                Err(e) => {
                    println!("  problem: {e}");
                    println!("  Google and GitHub sign-in stay off until it is fixed.");
                    return Ok(());
                }
            };
            for k in KEYS {
                let state = match values.get(*k).filter(|v| !v.is_empty()) {
                    None => "not set".to_owned(),
                    Some(_) if env::is_secret(k) => "set (hidden)".to_owned(),
                    Some(v) if v.chars().any(char::is_whitespace) => format!("{v:?}"),
                    Some(v) => v.clone(),
                };
                println!("  {k:<22} {state}");
            }
            match env::settings(&values) {
                Ok(on) => {
                    for (name, set, kind) in [
                        ("Google", on.google.is_some(), crabployd::oidc::Kind::Google),
                        ("GitHub", on.github.is_some(), crabployd::oidc::Kind::Github),
                    ] {
                        println!(
                            "{name} sign-in: {}  (callback URL: {base}{})",
                            if set { "on" } else { "off" },
                            kind.callback_path()
                        );
                    }
                }
                Err(e) => println!("problem: {e}. It stays off until it is fixed."),
            }
            if let Ok(Some(smtp)) = env::settings(&values).map(|s| s.smtp) {
                println!(
                    "Email: on  ({}:{}, {}, from {}). Test it: sudo crabployd email test you@example.com",
                    smtp.host,
                    smtp.port,
                    smtp.tls.name(),
                    smtp.from
                );
            } else if env::settings(&values).is_ok() {
                println!("Email: off  (optional; set SMTP_HOST and SMTP_FROM to send account emails and alerts)");
            }
            Ok(())
        }
        Some("set") => {
            if words.is_empty() {
                return Err(usage.into());
            }
            let mut changes = std::collections::BTreeMap::new();
            for w in &words {
                let (k, v) = match w.split_once('=') {
                    Some((k, v)) => (k.trim().to_owned(), Some(v.to_owned())),
                    None => (w.trim().to_owned(), None),
                };
                if !KEYS.contains(&k.as_str()) {
                    return Err(format!("unknown key {k:?}\n{usage}"));
                }
                let v = match v {
                    Some(v) => v,
                    None if env::is_secret(&k) => read_secret(&format!("{k} (hidden): "))?,
                    None => {
                        eprint!("{k}: ");
                        let mut line = String::new();
                        std::io::stdin()
                            .read_line(&mut line)
                            .map_err(|e| e.to_string())?;
                        line
                    }
                };
                let v = v.trim().to_owned();
                if v.is_empty() || v.len() > 512 || v.chars().any(char::is_control) {
                    return Err(format!(
                        "{k} looks wrong (empty, too long, or with control characters)"
                    ));
                }
                changes.insert(k, Some(v));
            }
            // a client ID given alone: ask for its secret now, so the provider is never half set
            let current = env::parse(&text_now).map_err(|e| format!("{}: {e}", path.display()))?;
            for p in ["GOOGLE", "GITHUB"] {
                let (id, secret) = (format!("{p}_CLIENT_ID"), format!("{p}_CLIENT_SECRET"));
                if changes.contains_key(&id)
                    && !changes.contains_key(&secret)
                    && !current.contains_key(&secret)
                {
                    let v = read_secret(&format!("{secret} (hidden): "))?;
                    if v.trim().is_empty() {
                        return Err(format!("{secret} is needed too"));
                    }
                    changes.insert(secret, Some(v.trim().to_owned()));
                }
            }
            let text = env::edit(&text_now, &changes);
            let values = env::parse(&text).map_err(|e| e.to_string())?;
            let on = env::settings(&values).map_err(|e| {
                if e.contains("SMTP_") {
                    format!("{e}. Nothing was saved: set them in one command, like\n  sudo crabployd env set SMTP_HOST=smtp.example.com SMTP_FROM=crabploy@example.com SMTP_USER=... SMTP_PASSWORD")
                } else {
                    e
                }
            })?;
            env::write(&path, &text, Some(&conf))?;
            let _ = store.add_audit(
                "local-admin",
                None,
                "auth.set",
                &changes.keys().cloned().collect::<Vec<_>>().join(" "),
                "ok",
                "",
                None,
            );
            println!(
                "Saved {} (the server picks it up now, no restart).",
                path.display()
            );
            if on.google.is_some() && changes.keys().any(|k| k.starts_with("GOOGLE_")) {
                println!("Google sign-in is on.");
                println!(
                    "  Authorized redirect URI (in your Google OAuth client): {}",
                    crabployd::oidc::redirect_uri_for(&cfg)
                );
                if let Some(problem) = crabployd::oidc::redirect_problem(&cfg) {
                    eprintln!("  warning: {problem}. Google will refuse to sign anyone in until the server has its own domain with HTTPS.");
                }
            }
            if on.github.is_some() && changes.keys().any(|k| k.starts_with("GITHUB_")) {
                println!("GitHub sign-in is on.");
                println!(
                    "  Authorization callback URL (in your GitHub OAuth app): {base}{}",
                    crabployd::oidc::GITHUB_CALLBACK_PATH
                );
            }
            if changes.keys().any(|k| k.starts_with("SMTP_")) {
                if on.smtp.is_some() {
                    println!("Email is on. Send yourself a test: sudo crabployd email test you@example.com");
                }
            } else {
                println!(
                    "Invite people by email: crabploy user add someone@example.com --role developer"
                );
            }
            Ok(())
        }
        Some("unset") => {
            if words.is_empty() {
                return Err(usage.into());
            }
            let mut changes = std::collections::BTreeMap::new();
            for k in &words {
                if !KEYS.contains(&k.as_str()) {
                    return Err(format!("unknown key {k:?}\n{usage}"));
                }
                changes.insert(k.clone(), None);
                // email without a host or a sender is no email: every SMTP_ key goes
                if k == "SMTP_HOST" || k == "SMTP_FROM" {
                    for s in KEYS.iter().filter(|s| s.starts_with("SMTP_")) {
                        changes.insert(s.to_string(), None);
                    }
                    continue;
                }
                if k == "SMTP_USER" || k == "SMTP_PASSWORD" {
                    changes.insert("SMTP_USER".into(), None);
                    changes.insert("SMTP_PASSWORD".into(), None);
                    continue;
                }
                if k.starts_with("SMTP_") {
                    continue;
                }
                // half a client cannot sign anyone in: its other half goes with it
                let other = if let Some(p) = k.strip_suffix("_CLIENT_ID") {
                    format!("{p}_CLIENT_SECRET")
                } else {
                    format!("{}_CLIENT_ID", k.trim_end_matches("_CLIENT_SECRET"))
                };
                changes.insert(other, None);
            }
            let before =
                env::settings(&env::parse(&text_now).unwrap_or_default()).unwrap_or_default();
            let text = env::edit(&text_now, &changes);
            let after = env::settings(&env::parse(&text).map_err(|e| e.to_string())?)?;
            let turns_off = (before.google.is_some() && after.google.is_none())
                || (before.github.is_some() && after.github.is_none());
            if turns_off
                && store.owners_with_password().map_err(|e| e.to_string())? == 0
                && !has(args, "--yes")
            {
                let owner = store
                    .owner_name()
                    .map_err(|e| e.to_string())?
                    .unwrap_or_else(|| "<email>".into());
                return Err(format!(
                    "no Owner has a password, so this could leave nobody able to sign in as the Owner.\nSet one first (`crabploy user passwd`), or pass --yes and recover later on this server with:\n  sudo crabployd reset-admin --email {owner}"
                ));
            }
            env::write(&path, &text, Some(&conf))?;
            let _ = store.add_audit(
                "local-admin",
                None,
                "auth.unset",
                &changes.keys().cloned().collect::<Vec<_>>().join(" "),
                "ok",
                "",
                None,
            );
            println!(
                "Saved {} (the server picks it up now, no restart).",
                path.display()
            );
            println!(
                "Google sign-in: {}. GitHub sign-in: {}. Email: {}.",
                if after.google.is_some() { "on" } else { "off" },
                if after.github.is_some() { "on" } else { "off" },
                if after.smtp.is_some() { "on" } else { "off" }
            );
            Ok(())
        }
        _ => Err(usage.into()),
    }
}

/// `crabployd email test <email>`: send one email with the SMTP settings in `server.env`, and
/// say what the mail server answered (ADR 0042). Needs no running daemon.
fn email_cmd(args: &[String]) -> Result<(), String> {
    let usage = "usage: crabployd email test <email> [--config PATH]";
    if args.get(1).map(String::as_str) != Some("test") {
        return Err(usage.into());
    }
    let mut words = Vec::new();
    let mut it = args.iter().skip(2);
    while let Some(a) = it.next() {
        if a == "--config" {
            it.next();
        } else {
            words.push(a.clone());
        }
    }
    let [to] = words.as_slice() else {
        return Err(usage.into());
    };
    let to = to.trim().to_lowercase();
    crabploy_types::valid_email(&to)?;
    let conf = config_path(args);
    let cfg = Config::load(&conf)?;
    let path = crabployd::server_env::path_for(&conf);
    let on = crabployd::server_env::read(&path)?;
    let Some(smtp) = on.smtp else {
        return Err(format!(
            "email is not set up: {} has no SMTP_HOST and SMTP_FROM.\n  sudo crabployd env set SMTP_HOST=smtp.example.com SMTP_FROM=crabploy@example.com SMTP_USER=... SMTP_PASSWORD",
            path.display()
        ));
    };
    let msg = crabployd::notify::test_message(&cfg, &to);
    println!(
        "Sending a test email to {to} through {}:{} ({})...",
        smtp.host,
        smtp.port,
        smtp.tls.name()
    );
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|e| e.to_string())?
        .block_on(crabployd::mail::send(&smtp, &cfg.host, &msg))?;
    println!("Sent. If it is not in the inbox in a minute, look in spam, and check that SMTP_FROM is an address your provider lets you send from.");
    Ok(())
}

/// `crabployd restore`: put a server's state back from an off-server backup. The server must be
/// stopped. The credentials come from the flags or from `CRABPLOY_BACKUP_ACCESS_KEY` and
/// `CRABPLOY_BACKUP_SECRET_KEY` (so they need not appear in the shell history).
fn restore(args: &[String]) -> Result<(), String> {
    let need = |name: &str| flag(args, name).ok_or(format!("{name} is required"));
    let env = |n: &str| std::env::var(n).ok().filter(|v| !v.is_empty());
    let access_key = flag(args, "--access-key")
        .or_else(|| env("CRABPLOY_BACKUP_ACCESS_KEY"))
        .ok_or("--access-key (or CRABPLOY_BACKUP_ACCESS_KEY) is required")?;
    let secret_key = flag(args, "--secret-key")
        .or_else(|| env("CRABPLOY_BACKUP_SECRET_KEY"))
        .ok_or("--secret-key (or CRABPLOY_BACKUP_SECRET_KEY) is required")?;
    let identity_path = need("--identity")?;
    let identity_text = std::fs::read_to_string(&identity_path)
        .map_err(|e| format!("cannot read the identity file {identity_path}: {e}"))?;
    // the data directory is the one in server.toml when it exists, else the default
    let data_dir = match Config::load(&config_path(args)) {
        Ok(c) => c.data_dir,
        Err(_) => flag(args, "--data-dir")
            .map(PathBuf::from)
            .unwrap_or_else(|| "/var/lib/crabploy".into()),
    };
    let r = crabployd::backup::FreshRestore {
        endpoint: need("--endpoint")?,
        region: flag(args, "--region").unwrap_or_else(|| "auto".into()),
        bucket: need("--bucket")?,
        prefix: flag(args, "--prefix"),
        access_key,
        secret_key,
        path_style: flag(args, "--path-style")
            .map(|v| v != "false")
            .unwrap_or(true),
        identity_text,
        key: flag(args, "--key"),
        data_dir,
        confirm: !has(args, "--yes"),
    };
    let data_dir_after = r.data_dir.clone();
    let notes = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|e| e.to_string())?
        .block_on(crabployd::backup::restore_fresh(r))?;
    for n in notes {
        println!("{n}");
    }
    if let Some(n) = put_back_server_env(&config_path(args), &data_dir_after)? {
        println!("{n}");
    }
    println!("Done. Start the daemon (`systemctl start crabployd`), then from your machine run:");
    println!("  crabploy login <server>   (your existing accounts and API keys work again)");
    println!("  crabploy restore --all --identity <identity file>");
    Ok(())
}

/// After a restore: the backed-up `server.env` (sign-in clients, email) goes back in place when
/// this fresh server has none of its own, so Google, GitHub and email work again without a hand
/// copy. A server that already has settings keeps them, and is told where the old ones are.
fn put_back_server_env(
    config: &std::path::Path,
    data_dir: &std::path::Path,
) -> Result<Option<String>, String> {
    use crabployd::server_env;
    let restored = data_dir.join("restored-server.env");
    let old = server_env::read_values(&restored)?;
    if old.is_empty() {
        return Ok(None);
    }
    let path = server_env::path_for(config);
    if !server_env::read_values(&path)?.is_empty() {
        return Ok(Some(format!(
            "This server already has its own {}; the backed-up one is in {} for reference.",
            path.display(),
            restored.display()
        )));
    }
    let text = std::fs::read_to_string(&restored)
        .map_err(|e| format!("cannot read {}: {e}", restored.display()))?;
    server_env::write(&path, &text, Some(config))?;
    let keys = old.keys().cloned().collect::<Vec<_>>().join(", ");
    Ok(Some(format!("put back {} ({keys})", path.display())))
}

/// Run the store migrations this build knows, before the daemon starts (the upgrade does this as
/// the daemon's user, so a failure is caught before anything is restarted).
fn migrate(args: &[String]) -> Result<(), String> {
    let cfg = Config::load(&config_path(args))?;
    let db = cfg.db_path();
    let before = if db.exists() {
        crabployd::store::Store::schema_of(&db).map_err(|e| e.to_string())?
    } else {
        0
    };
    let store = crabployd::store::Store::open(&db).map_err(|e| e.to_string())?;
    let after = store.schema_version();
    if after == before {
        println!("store schema {after}: nothing to migrate");
    } else {
        println!("migrated the store: schema {before} -> {after}");
    }
    Ok(())
}

/// `crabployd config path`: where this server's settings are, so nobody has to guess.
fn config_cmd(args: &[String]) -> Result<(), String> {
    match args.get(1).map(String::as_str) {
        Some("path") => {
            let path = config_path(args);
            match Config::load(&path) {
                Ok(_) => println!("{}", path.display()),
                Err(e) => println!("{} ({e})", path.display()),
            }
            Ok(())
        }
        _ => Err("usage: crabployd config path [--config PATH]".into()),
    }
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    // `crabployd <command> --help`: that command's usage, before it runs (or asks for flags)
    if args.len() > 1 && args.iter().any(|a| a == "--help" || a == "-h") {
        if let Some(h) = crabployd::cli_help::command_help(&args) {
            print!("{h}");
            return;
        }
    }
    let result = match args.first().map(String::as_str) {
        Some("--version") | Some("-V") => {
            println!("crabployd {}", env!("CRABPLOY_VERSION"));
            Ok(())
        }
        Some("init") => init(&args),
        Some("reset-admin") => reset_admin(&args),
        Some("user") => user_email(&args),
        Some("create-owner") => create_owner(&args),
        // `auth` is the older name of `env` (ADR 0042)
        Some("env") | Some("auth") => env_cmd(&args),
        Some("email") => email_cmd(&args),
        Some("upgrade") => crabployd::upgrade::cli(&args),
        Some("migrate") => migrate(&args),
        Some("restore") => restore(&args),
        // used by the installer, so the provider name lives in one place (wildcard_dns.rs)
        Some("generated-host") => match (args.get(1), args.get(2)) {
            (Some(name), Some(ip)) => ip
                .parse::<std::net::IpAddr>()
                .map_err(|e| format!("{ip}: {e}"))
                .and_then(crabployd::wildcard_dns::check_public_ip)
                .map(|v4| println!("{}", crabployd::wildcard_dns::generated_host(name, v4))),
            _ => Err("usage: crabployd generated-host NAME IPV4".into()),
        },
        Some("run") => Config::load(&config_path(&args)).and_then(|cfg| {
            tokio::runtime::Builder::new_multi_thread()
                .worker_threads(2)
                .enable_all()
                .build()
                .map_err(|e| e.to_string())?
                .block_on(crabployd::daemon::run(cfg))
        }),
        Some("config") => config_cmd(&args),
        Some("--help") | Some("-h") | None => {
            print!("{}", crabployd::cli_help::help_text());
            Ok(())
        }
        Some(other) => Err(format!(
            "unknown command {other:?}\n\n{}",
            crabployd::cli_help::help_text()
        )),
    };
    if let Err(e) = result {
        eprintln!("crabployd: {e}");
        std::process::exit(1);
    }
}
