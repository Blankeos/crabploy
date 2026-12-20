//! The `crabployd` commands, as data: `crabployd --help` prints them, and the docs page
//! `docs-site/docs/crabployd-cli.mdx` is generated from them (`just cli-docs`). The test at the
//! end fails when `main.rs` or `upgrade.rs` handles a command or a flag that is not listed here.

/// One option of a command.
pub struct Opt {
    /// As typed, with its value: `--config PATH`.
    pub flag: &'static str,
    pub help: &'static str,
}

/// One command.
pub struct ServerCommand {
    /// The words after `crabployd`: `env set`.
    pub name: &'static str,
    /// The short form after the name, for the usage line: `--host HOST [--email EMAIL]`.
    pub args: &'static str,
    /// One line: what it does.
    pub summary: &'static str,
    /// More, for the docs page (may be empty).
    pub details: &'static str,
    pub options: &'static [Opt],
}

/// A section of the reference.
pub struct Group {
    pub title: &'static str,
    pub intro: &'static str,
    pub commands: &'static [ServerCommand],
}

const CONFIG: Opt = Opt {
    flag: "--config PATH",
    help: "The server's config file. Default: `/etc/crabploy/server.toml`.",
};

pub const GROUPS: &[Group] = &[
    Group {
        title: "Set up and run",
        intro: "The installer runs these for you; they are here for a hand-made setup.",
        commands: &[
            ServerCommand {
                name: "init",
                args: "--host HOST [--email EMAIL] [--public-ip IP] [--data-dir DIR] [--no-tls] [--force] [--config PATH]",
                summary: "Write `server.toml` and print the bootstrap key and the one-time setup code (shown once).",
                details: "Refuses to overwrite an existing `server.toml` unless `--force` is given, which also replaces the bootstrap key.",
                options: &[
                    Opt { flag: "--host HOST", help: "The server's own address, where the API and the dashboard answer (for example `deploy.example.com`)." },
                    Opt { flag: "--email EMAIL", help: "Contact address for Let's Encrypt. Optional." },
                    Opt { flag: "--public-ip IP", help: "The server's public IPv4 address. Needed only for generated domains (`domain = \"auto\"`)." },
                    Opt { flag: "--data-dir DIR", help: "Where the store, certificates and builds live. Default: `/var/lib/crabploy`." },
                    Opt { flag: "--no-tls", help: "Plain HTTP, no certificates. Only for local development and tests." },
                    Opt { flag: "--force", help: "Overwrite an existing `server.toml`." },
                    Opt { flag: "--http-listen ADDR", help: "Where the proxy takes HTTP. Default: `0.0.0.0:80`. For local development and tests." },
                    Opt { flag: "--https-listen ADDR", help: "Where the proxy takes HTTPS. Default: `0.0.0.0:443`. For local development and tests." },
                    Opt { flag: "--api-listen ADDR", help: "Where the API listens, on loopback. Default: `127.0.0.1:8787`. For local development and tests." },
                    CONFIG,
                ],
            },
            ServerCommand {
                name: "create-owner",
                args: "--email EMAIL [--config PATH]",
                summary: "Create the first account, the Owner. The password is read from standard input.",
                details: "Refused once the server has an Owner: `reset-admin` is the way back in.",
                options: &[
                    Opt { flag: "--email EMAIL", help: "The Owner's email; they sign in with it." },
                    CONFIG,
                ],
            },
            ServerCommand {
                name: "run",
                args: "[--config PATH]",
                summary: "Run the daemon: the API, the deploy engine and the HTTPS proxy in one process.",
                details: "The systemd unit runs `crabployd run --config /etc/crabploy/server.toml`. Settings in `server.toml` are read when it starts.",
                options: &[CONFIG],
            },
            ServerCommand {
                name: "config path",
                args: "[--config PATH]",
                summary: "Print where this server's `server.toml` is, and whether it can be read.",
                details: "",
                options: &[CONFIG],
            },
        ],
    },
    Group {
        title: "Accounts and sign-in",
        intro: "Recovery and sign-in settings live on the server, so a lost password or a stolen laptop never locks you out.",
        commands: &[
            ServerCommand {
                name: "reset-admin",
                args: "--email EMAIL [--revoke-keys] [--config PATH]",
                summary: "Set a new random password for that account and make it the only Owner. The account is created if missing.",
                details: "Ends its sessions and unlinks its Google and GitHub sign-in.",
                options: &[
                    Opt { flag: "--email EMAIL", help: "The account to recover or create." },
                    Opt { flag: "--revoke-keys", help: "Also revoke every API key on the server (after a break-in)." },
                    CONFIG,
                ],
            },
            ServerCommand {
                name: "user email",
                args: "<account> <email> [--config PATH]",
                summary: "Give an account an email, on the server, without the daemon running.",
                details: "Every account needs an email. A server whose store has an account without one does not start, and names the account and this command; after it, start crabployd or upgrade again. From a laptop, `crabploy user email` changes an email the usual way.",
                options: &[CONFIG],
            },
            ServerCommand {
                name: "env set",
                args: "KEY=VALUE... [--config PATH]",
                summary: "Set the server's secrets: Google or GitHub sign-in with your own OAuth client, and SMTP for email.",
                details: "Writes the values to `server.env` next to `server.toml` (mode 600, owned by the service user). Keys: `GOOGLE_CLIENT_ID`, `GOOGLE_CLIENT_SECRET`, `GITHUB_CLIENT_ID`, `GITHUB_CLIENT_SECRET` (prints the callback URL to register), and `SMTP_HOST`, `SMTP_PORT`, `SMTP_TLS`, `SMTP_USER`, `SMTP_PASSWORD`, `SMTP_FROM` (email is optional; see [Email](/email)). A key without `=VALUE` is asked for, secrets and passwords without echo; a client ID given alone asks for its secret. The server picks the change up at once, no restart. Editing `server.env` by hand works the same. `crabployd auth set` is the same command, by its older name.",
                options: &[CONFIG],
            },
            ServerCommand {
                name: "env ls",
                args: "[--config PATH]",
                summary: "Show which keys are set (never a secret or a password), each callback URL, and whether email is on.",
                details: "Also says when `server.env` has a problem (an unknown key, a client ID without its secret, `SMTP_HOST` without `SMTP_FROM`). `crabployd auth ls` is the same.",
                options: &[CONFIG],
            },
            ServerCommand {
                name: "env unset",
                args: "KEY... [--yes] [--config PATH]",
                summary: "Remove keys: a provider's client ID and secret go together, and `SMTP_HOST` or `SMTP_FROM` turns email off (every `SMTP_` key goes).",
                details: "Turning a sign-in provider off is refused when no Owner has a password, unless `--yes`. `crabployd auth unset` is the same.",
                options: &[
                    Opt { flag: "--yes", help: "Remove it even if no Owner could then sign in without it." },
                    CONFIG,
                ],
            },
            ServerCommand {
                name: "email test",
                args: "<email> [--config PATH]",
                summary: "Send a test email with the SMTP settings in `server.env`, and say exactly what the mail server answered.",
                details: "Needs no running daemon. Nothing else uses email until it works: account emails and alerts are only offered once `SMTP_HOST` and `SMTP_FROM` are set.",
                options: &[CONFIG],
            },
        ],
    },
    Group {
        title: "Upgrades",
        intro: "Run as root. The same mechanism backs `crabploy server upgrade` and the dashboard's Upgrade button.",
        commands: &[
            ServerCommand {
                name: "upgrade",
                args: "[--check] [--version TAG] [--force] [--wait SECS] [--config PATH]",
                summary: "Upgrade this server to the newest release.",
                details: "Downloads and checks it, backs up the store, swaps the binary, migrates, restarts, and puts everything back if the new version does not come up healthy.",
                options: &[
                    Opt { flag: "--check", help: "Only say whether a newer release exists." },
                    Opt { flag: "--version TAG", help: "Install this release instead of the newest." },
                    Opt { flag: "--force", help: "Install even when it is the same version." },
                    Opt { flag: "--wait SECS", help: "How long the new version gets to become healthy." },
                    CONFIG,
                ],
            },
            ServerCommand {
                name: "upgrade token set",
                args: "[--config PATH]",
                summary: "Store a GitHub token for downloading releases while the repository is private. Read from standard input; stored sealed.",
                details: "",
                options: &[CONFIG],
            },
            ServerCommand {
                name: "upgrade token remove",
                args: "[--config PATH]",
                summary: "Forget the stored GitHub token.",
                details: "",
                options: &[CONFIG],
            },
            ServerCommand {
                name: "migrate",
                args: "[--config PATH]",
                summary: "Run the store migrations this build has, and say what changed.",
                details: "`run` and `upgrade` do this by themselves.",
                options: &[CONFIG],
            },
        ],
    },
    Group {
        title: "Recovery",
        intro: "Rebuild a lost server from its off-server backup.",
        commands: &[ServerCommand {
            name: "restore",
            args: "--bucket B --endpoint URL --identity FILE [--access-key K --secret-key S] [--prefix P] [--region R] [--path-style BOOL] [--key OBJECT] [--data-dir DIR] [--yes] [--config PATH]",
            summary: "Rebuild a fresh server from its newest state backup. Stop crabployd first.",
            details: "Shows the backup it found and asks before writing, unless `--yes`. The keys can come from `CRABPLOY_BACKUP_ACCESS_KEY` and `CRABPLOY_BACKUP_SECRET_KEY` instead, so they stay out of the shell history.",
            options: &[
                Opt { flag: "--bucket B", help: "The bucket the backups are in." },
                Opt { flag: "--endpoint URL", help: "The S3 endpoint (R2, Backblaze B2, AWS S3, MinIO, ...)." },
                Opt { flag: "--identity FILE", help: "Your private backup key (it never lives on the server)." },
                Opt { flag: "--access-key K", help: "The storage access key." },
                Opt { flag: "--secret-key S", help: "The storage secret key." },
                Opt { flag: "--prefix P", help: "The folder inside the bucket, if one was set." },
                Opt { flag: "--region R", help: "The storage region. Default: `auto`." },
                Opt { flag: "--path-style BOOL", help: "Path-style bucket addressing. Default: `true`." },
                Opt { flag: "--key OBJECT", help: "A specific backup instead of the newest." },
                Opt { flag: "--data-dir DIR", help: "Where to restore when there is no `server.toml` yet. Default: `/var/lib/crabploy`." },
                Opt { flag: "--yes", help: "Do not ask before restoring." },
                CONFIG,
            ],
        }],
    },
    Group {
        title: "Helpers",
        intro: "",
        commands: &[
            ServerCommand {
                name: "generated-host",
                args: "NAME IPV4",
                summary: "Print the generated domain for an app name and a public IPv4 address.",
                details: "",
                options: &[],
            },
            ServerCommand {
                name: "--version",
                args: "",
                summary: "Print the version.",
                details: "",
                options: &[],
            },
        ],
    },
];

/// Commands the installer and the upgrade service call; not for people.
pub const INTERNAL: &[&str] = &[
    "upgrade store-copy",
    "upgrade audit-outcome",
    "upgrade stored-token",
    "--from-request",
];

/// What `crabployd --help` prints.
pub fn help_text() -> String {
    let mut out = String::from(
        "crabployd: the Crabploy server (API, deploy engine and HTTPS proxy in one process)\n\nUSAGE:\n",
    );
    for g in GROUPS {
        out.push_str(&format!("\n{}:\n", g.title));
        for c in g.commands {
            let line = format!("  crabployd {} {}", c.name, c.args);
            out.push_str(line.trim_end());
            out.push('\n');
            out.push_str(&format!("      {}\n", c.summary.replace('`', "")));
        }
    }
    out.push_str(&format!(
        "\nFull reference: {}/crabployd-cli\n",
        crabploy_types::DOCS_URL
    ));
    out
}

/// What `crabployd <command> --help` prints: the usage line, what it does and its options.
/// `None` when no listed command starts with these words.
pub fn command_help(words: &[String]) -> Option<String> {
    let all = || GROUPS.iter().flat_map(|g| g.commands.iter());
    // the longest command name that the words start with: `env set` before `env`
    let c = all()
        .filter(|c| {
            let name: Vec<&str> = c.name.split(' ').collect();
            name.len() <= words.len() && name.iter().zip(words).all(|(a, b)| a == b)
        })
        .max_by_key(|c| c.name.len())?;
    let mut out = format!("crabployd {} {}", c.name, c.args)
        .trim_end()
        .to_owned();
    out.push_str(&format!("\n\n{}\n", c.summary.replace('`', "")));
    if !c.details.is_empty() {
        out.push_str(&format!("\n{}\n", c.details.replace('`', "")));
    }
    if !c.options.is_empty() {
        out.push_str("\nOptions:\n");
        for o in c.options {
            out.push_str(&format!("  {:<22} {}\n", o.flag, o.help.replace('`', "")));
        }
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn all() -> impl Iterator<Item = &'static ServerCommand> {
        GROUPS.iter().flat_map(|g| g.commands.iter())
    }

    fn documented(name: &str) -> bool {
        all().any(|c| c.name == name) || INTERNAL.contains(&name)
    }

    /// Every word after `Some("` in a match arm, from a source file.
    fn arms(src: &str) -> Vec<String> {
        src.split("Some(\"")
            .skip(1)
            .filter_map(|s| s.split_once("\")"))
            .filter(|(_, rest)| {
                rest.trim_start().starts_with("=>") || rest.trim_start().starts_with('|')
            })
            .map(|(w, _)| w.to_owned())
            .collect()
    }

    #[test]
    fn a_command_with_help_prints_its_own_usage_and_options() {
        let w = |s: &str| s.split(' ').map(String::from).collect::<Vec<_>>();
        let restore = command_help(&w("restore --help")).expect("restore");
        assert!(restore.starts_with("crabployd restore --bucket B"));
        assert!(restore.contains("--region R"));
        assert!(command_help(&w("nope --help")).is_none());
    }

    #[test]
    fn every_command_main_handles_is_documented() {
        let main = include_str!("main.rs");
        let top = main.split("fn main()").nth(1).expect("main");
        for w in arms(top) {
            if ["-V", "-h", "--help"].contains(&w.as_str()) {
                continue;
            }
            // `env` (and its older name `auth`) and `upgrade` are checked by their own words below
            if w == "auth" || w == "env" || w == "upgrade" || w == "config" {
                continue;
            }
            if w == "email" {
                assert!(documented("email test"), "crabployd email test");
                continue;
            }
            if w == "user" {
                assert!(documented("user email"), "crabployd user email");
                continue;
            }
            assert!(documented(&w), "crabployd {w} is not in cli_help.rs");
        }
        let env = main.split("fn env_cmd").nth(1).expect("env_cmd");
        for w in arms(env.split("\nfn ").next().unwrap()) {
            assert!(documented(&format!("env {w}")), "crabployd env {w}");
        }
        let upgrade = include_str!("upgrade.rs");
        let cli = upgrade.split("pub fn cli(").nth(1).expect("upgrade cli");
        for w in arms(
            cli.split("\npub fn ")
                .next()
                .unwrap()
                .split("\nfn ")
                .next()
                .unwrap(),
        ) {
            // `token` is checked by its own words below
            if w == "token" {
                continue;
            }
            assert!(documented(&format!("upgrade {w}")), "crabployd upgrade {w}");
        }
        let token = upgrade.split("fn token_cmd").nth(1).expect("token_cmd");
        for w in arms(token.split("\nfn ").next().unwrap()) {
            assert!(
                documented(&format!("upgrade token {w}")),
                "crabployd upgrade token {w}"
            );
        }
    }

    #[test]
    fn every_flag_main_reads_is_documented() {
        let flags: Vec<&str> = all()
            .flat_map(|c| c.options.iter().map(|o| o.flag.split(' ').next().unwrap()))
            .collect();
        // the ways the two files read a flag: `flag(args, "--x")`, `has(args, "--x")`, the
        // upgrade command's own `flag("--x")` and `has("--x")`, and init's `("--x", &mut ...)`
        let readers = [
            "flag(args, \"",
            "has(args, \"",
            "flag(\"",
            "has(\"",
            "(\"--",
        ];
        let mut seen = 0;
        for src in [include_str!("main.rs"), include_str!("upgrade.rs")] {
            for reader in readers {
                for part in src.split(reader).skip(1) {
                    let rest = if reader.ends_with("--") {
                        format!("--{part}")
                    } else {
                        part.to_owned()
                    };
                    let (name, after) = rest.split_once('"').unwrap_or(("", ""));
                    if !name.starts_with("--")
                        || (reader == "(\"--" && !after.starts_with(", &mut"))
                    {
                        continue;
                    }
                    seen += 1;
                    assert!(
                        flags.contains(&name) || INTERNAL.contains(&name),
                        "{name} is read by crabployd but not in cli_help.rs"
                    );
                }
            }
        }
        assert!(seen > 20, "the scan found the flags ({seen})");
    }
}
