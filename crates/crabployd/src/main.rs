//! `crabployd`: the Crabploy daemon. Subcommands:
//!   crabployd run  [--config PATH]
//!   crabployd init --host HOST [--email E] [--config PATH] [--data-dir D] [--no-tls] [--force]
//!   crabployd --version

use std::path::PathBuf;

use crabployd::auth;
use crabployd::config::{Config, DEFAULT_CONFIG_PATH};

const HELP: &str = "crabployd: the Crabploy daemon (API, deploy engine and proxy in one process)

USAGE:
  crabployd run  [--config PATH]      run the daemon (default config: /etc/crabploy/server.toml)
  crabployd init --host HOST [--email EMAIL] [--config PATH] [--data-dir DIR] [--public-ip IP] [--no-tls] [--force]
                                      write server.toml and print the bootstrap key (once)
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
    let mut cfg: Config = toml::from_str(&format!(
        "host = \"{host}\"\nbootstrap_key_hash = \"{}\"\n",
        auth::hash_key(&key)
    ))
    .map_err(|e| e.to_string())?;
    cfg.acme_email = flag(args, "--email");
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
    std::fs::write(&path, cfg.to_file_text())
        .map_err(|e| format!("cannot write {}: {e}", path.display()))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600));
    }
    println!("Wrote {}", path.display());
    println!("Bootstrap key (shown once, keep it safe): {key}");
    Ok(())
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let result = match args.first().map(String::as_str) {
        Some("--version") | Some("-V") => {
            println!("crabployd {}", env!("CARGO_PKG_VERSION"));
            Ok(())
        }
        Some("init") => init(&args),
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
