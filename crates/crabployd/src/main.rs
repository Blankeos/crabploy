//! `crabployd`: the Crabploy daemon. Subcommands:
//!   crabployd run  [--config PATH]
//!   crabployd create-owner --email EMAIL [--config PATH]   (password on stdin)
//!   crabployd init --host HOST [--email E] [--config PATH] [--data-dir D] [--no-tls] [--force]
//!   crabployd --version

use std::path::PathBuf;

use crabployd::auth;
use crabployd::config::{Config, DEFAULT_CONFIG_PATH};

const HELP: &str = "crabployd: the Crabploy daemon (API, deploy engine and proxy in one process)

USAGE:
  crabployd run  [--config PATH]      run the daemon (default config: /etc/crabploy/server.toml)
  crabployd init --host HOST [--email EMAIL] [--config PATH] [--data-dir DIR] [--public-ip IP] [--no-tls] [--force]
                                      write server.toml; print the bootstrap key and the setup code (once)
  crabployd create-owner --email EMAIL [--config PATH]
                                      create the first account (the Owner); the password is read
                                      from standard input; refused once an Owner exists
  crabployd reset-admin --email EMAIL [--revoke-keys] [--config PATH]
                                      set a new random admin password on this server (account created if missing)
  crabployd restore --bucket B --endpoint URL --identity FILE [--access-key K --secret-key S]
                    [--prefix P] [--region R] [--key OBJECT] [--config PATH] [--yes]
                                      rebuild a fresh server from its newest state backup (stop crabployd first);
                                      shows the backup and asks first unless --yes
  crabployd auth google set --client-id ID [--client-secret-stdin | --client-secret-file FILE]
                          [--issuer URL] [--force] [--config PATH]
                                      turn on Sign in with Google with your own OAuth client; the
                                      secret is asked without echo (or read from stdin or a file)
  crabployd auth google show [--config PATH]   the client ID and the redirect URL (never the secret)
  crabployd auth google remove [--yes] [--config PATH]
  crabployd upgrade [--check] [--version TAG] [--force] [--wait SECS] [--config PATH]
                                      upgrade this server to the newest release (as root): download and
                                      check it, back up the store, swap the binary, migrate, restart,
                                      and put everything back if the new version fails (ADR 0036)
  crabployd upgrade token set|remove  the GitHub token for releases while the repository is private
                                      (set reads it from standard input; stored sealed)
  crabployd migrate [--config PATH]   run the store migrations this build has, and say what changed
  crabployd generated-host NAME IPV4  print the generated domain for an app name and a public IP
  crabployd --version
";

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

/// Recovery on the server itself: set a new random password for the Owner (creating the account if
/// it does not exist; any other Owner becomes an Admin), revoking its sessions. Needs read and write access to the data directory,
/// which is the same trust as root on this machine.
fn reset_admin(args: &[String]) -> Result<(), String> {
    // `--email` names the account (ADR 0038); `--username` only finds an account from before
    // emails that has none yet, which cannot be created any more
    let (name, legacy) = match (flag(args, "--email"), flag(args, "--username")) {
        (Some(e), _) => {
            let e = e.trim().to_lowercase();
            crabploy_types::valid_email(&e)?;
            (e, false)
        }
        (None, Some(u)) => {
            crabploy_types::valid_username(&u)?;
            (u, true)
        }
        (None, None) => {
            return Err("--email is required, e.g. --email you@example.com".into());
        }
    };
    let cfg = Config::load(&config_path(args))?;
    let store = crabployd::store::Store::open(&cfg.db_path()).map_err(|e| e.to_string())?;
    let existed = store.get_user(&name).map_err(|e| e.to_string())?.is_some();
    if legacy && !existed {
        return Err(format!(
            "no account {name}: accounts are named by email now, so give --email you@example.com"
        ));
    }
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
        return Err(format!("cannot create {name}: another account has that email"));
    }
    // recovery gives the account back the whole server: it becomes the Owner, and is the only one
    store.make_owner(&name).map_err(|e| e.to_string())?;
    // Recovery may follow a break-in: a Google identity linked to this account is unlinked (it
    // links again on the next Google sign-in, by the account's email, which is shown below to
    // check), and `--revoke-keys` ends every API key on the server.
    let unlinked = store.unlink_sub(&name).map_err(|e| e.to_string())?;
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
            "Google sign-in for {name} was unlinked; it links again on the next Google sign-in."
        );
    }
    if legacy {
        println!("{name} has no email yet: sign in with {name} and this password, then add yours with `crabploy user email {name} you@example.com` (it signs in with the email from then on).");
    } else if unlinked {
        println!("Google sign-in uses {name}, so check it is yours.");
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
        return Err(format!("cannot create {name}: another account has that email"));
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

/// `crabployd auth google set|show|remove`: Sign in with Google with your own OAuth client
/// (ADR 0032). Run on the server: it writes the setting to the server's database, the secret
/// sealed with the master key.
fn auth_cmd(args: &[String]) -> Result<(), String> {
    let usage = "usage: crabployd auth google set|show|remove";
    if args.get(1).map(String::as_str) != Some("google") {
        return Err(usage.into());
    }
    let cfg = Config::load(&config_path(args))?;
    // works before the daemon's first start too (the data folder may not exist yet)
    std::fs::create_dir_all(&cfg.data_dir)
        .map_err(|e| format!("cannot create {}: {e}", cfg.data_dir.display()))?;
    let store = crabployd::store::Store::open(&cfg.db_path()).map_err(|e| e.to_string())?;
    let redirect = crabployd::oidc::redirect_uri_for(&cfg);
    match args.get(2).map(String::as_str) {
        Some("set") => {
            let client_id = flag(args, "--client-id")
                .ok_or("--client-id is required (from Google Cloud Console > APIs & Services > Credentials)")?;
            if client_id.trim().is_empty() || client_id.len() > 512 {
                return Err("--client-id looks wrong".into());
            }
            let issuer =
                flag(args, "--issuer").unwrap_or_else(|| crabployd::oidc::GOOGLE_ISSUER.into());
            crabployd::oidc::issuer_allowed(&issuer)?;
            if let Some(problem) = crabployd::oidc::redirect_problem(&cfg) {
                if !has(args, "--force") {
                    return Err(format!(
                        "{problem}.\nGive the server your own domain (re-run the installer, or set host in server.toml), or pass --force to set it anyway."
                    ));
                }
                eprintln!("warning: {problem} (continuing because of --force)");
            }
            let secret = if has(args, "--client-secret-stdin") {
                let mut s = String::new();
                std::io::stdin()
                    .read_line(&mut s)
                    .map_err(|e| e.to_string())?;
                s.trim().to_owned()
            } else if let Some(f) = flag(args, "--client-secret-file") {
                std::fs::read_to_string(&f)
                    .map_err(|e| format!("cannot read {f}: {e}"))?
                    .trim()
                    .to_owned()
            } else {
                println!(
                    "Register this redirect URI in your Google OAuth client first:\n  {redirect}"
                );
                read_secret("Client secret: ")?
            };
            if secret.is_empty() {
                return Err("the client secret is empty".into());
            }
            store
                .oidc_set(&crabployd::store::OidcSettings {
                    provider: "google".into(),
                    issuer: issuer.trim_end_matches('/').to_owned(),
                    client_id: client_id.trim().to_owned(),
                    client_secret: secret,
                    updated_at: crabployd::util::now_secs(),
                })
                .map_err(|e| e.to_string())?;
            let _ = store.add_audit(
                "local-admin",
                None,
                "auth.google.set",
                "google",
                "ok",
                &format!("client {}", client_id.trim()),
                None,
            );
            println!("Google sign-in is on.");
            println!("Redirect URI (must be listed in your Google OAuth client): {redirect}");
            println!(
                "Invite people by email: crabploy user add someone@example.com --role developer"
            );
            println!(
                "Then they run: crabploy login {}",
                redirect.trim_end_matches(crabployd::oidc::CALLBACK_PATH)
            );
            Ok(())
        }
        Some("show") => {
            match store.oidc_get().map_err(|e| e.to_string())? {
                Some(o) => {
                    println!("Google sign-in: on");
                    println!("Client ID:     {}", o.client_id);
                    println!("Issuer:        {}", o.issuer);
                    println!("Redirect URI:  {redirect}");
                    println!("Client secret: set (never shown)");
                }
                None => println!("Google sign-in: off. Turn it on with: sudo crabployd auth google set --client-id <id>"),
            }
            Ok(())
        }
        Some("remove") => {
            if store.oidc_get().map_err(|e| e.to_string())?.is_none() {
                println!("Google sign-in is already off.");
                return Ok(());
            }
            if store.owners_with_password().map_err(|e| e.to_string())? == 0 && !has(args, "--yes")
            {
                let owner = store
                    .owner_name()
                    .map_err(|e| e.to_string())?
                    .unwrap_or_else(|| "<name>".into());
                return Err(format!(
                    "no Owner has a password, so without Google nobody could sign in as the Owner.\nSet one first (`crabploy user passwd`), or pass --yes and recover later on this server with:\n  sudo crabployd reset-admin --email {owner}"
                ));
            }
            store.oidc_remove().map_err(|e| e.to_string())?;
            let _ = store.add_audit(
                "local-admin",
                None,
                "auth.google.remove",
                "google",
                "ok",
                "",
                None,
            );
            println!("Google sign-in is off. Accounts without a password can no longer sign in until they get one.");
            Ok(())
        }
        _ => Err(usage.into()),
    }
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
    let notes = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|e| e.to_string())?
        .block_on(crabployd::backup::restore_fresh(r))?;
    for n in notes {
        println!("{n}");
    }
    println!("Done. Start the daemon (`systemctl start crabployd`), then from your machine run:");
    println!("  crabploy login <server>   (your existing accounts and API keys work again)");
    println!("  crabploy restore --all --identity <identity file>");
    Ok(())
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

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let result = match args.first().map(String::as_str) {
        Some("--version") | Some("-V") => {
            println!("crabployd {}", env!("CRABPLOY_VERSION"));
            Ok(())
        }
        Some("init") => init(&args),
        Some("reset-admin") => reset_admin(&args),
        Some("create-owner") => create_owner(&args),
        Some("auth") => auth_cmd(&args),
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
        Some("--help") | Some("-h") | None => {
            print!("{HELP}");
            Ok(())
        }
        Some(other) => Err(format!("unknown command {other:?}\n\n{HELP}")),
    };
    if let Err(e) = result {
        eprintln!("crabployd: {e}");
        std::process::exit(1);
    }
}
