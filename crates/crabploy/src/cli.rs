//! Commands (spec 1.2). Every command returns an exit code (spec 1.3); nothing here panics on
//! bad input.

use std::io::IsTerminal;
use std::path::PathBuf;
use std::time::Instant;

use clap::{Args, Parser, Subcommand};
use crabploy_types::{
    b64, code, exit, AppStatus, DeployOk, DeployRequest, ErrorBody, ErrorResponse, RegistryAuth,
    RollbackRequest, StatusResponse, StreamLine,
};
use hyper::Method;
use serde::Serialize;

use crate::appfile::{parse_dotenv, AppFile, Plan};
use crate::cfg::{self, Store};
use crate::http::{Api, ApiError, Quiet};
use crate::output::{exit_code_for, Out};
use crate::wait;

#[derive(Parser)]
#[command(
    name = "crabploy",
    version = env!("CRABPLOY_VERSION"),
    about = "Deploy apps to your own server. Built for people and for agents."
)]
pub struct Cli {
    /// Use this server (a host like deploy.example.com). You must be logged in to it, or pass
    /// CRABPLOY_TOKEN. Environment: CRABPLOY_SERVER.
    #[arg(long, global = true, value_name = "HOST")]
    pub server: Option<String>,
    /// Use this saved login (see `crabploy profiles`); the default is the current one.
    /// Environment: CRABPLOY_PROFILE. `--context` and `-c` still work.
    #[arg(
        long,
        short = 'p',
        short_alias = 'c',
        alias = "context",
        global = true,
        value_name = "NAME"
    )]
    pub profile: Option<String>,
    /// Machine-readable output: one JSON value per line, nothing else on stdout.
    #[arg(long, global = true)]
    pub json: bool,
    /// Never ask for confirmation.
    #[arg(long, short = 'y', global = true)]
    pub yes: bool,
    /// Accepted for compatibility; Crabploy does not print colors yet.
    #[arg(long, global = true)]
    pub no_color: bool,
    #[command(subcommand)]
    pub command: Command,
}

#[derive(Subcommand)]
pub enum Command {
    /// Log in to a server with your email and password (or Google, or an API key), and save it.
    Login(LoginArgs),
    /// Log out of a server: end the session there and forget the saved login.
    Logout {
        /// The saved login to remove (default: the one a command would use now).
        profile: Option<String>,
    },
    /// Show who you are logged in as and what you may do. When the server cannot confirm it, shows
    /// the login saved here and exits with an error.
    Whoami,
    /// Manage accounts (admin only, except changing your own password).
    User {
        #[command(subcommand)]
        action: UserAction,
    },
    /// Manage API keys for CI (admin only): add, list, revoke, roll.
    Key {
        #[command(subcommand)]
        action: KeyAction,
    },
    /// See and end login sessions (you can manage your own; admins anyone's).
    Session {
        #[command(subcommand)]
        action: SessionAction,
    },
    /// Show who did what on this server (Developers see it without IP addresses or key ids).
    Audit {
        /// Only the last while, like 30m, 12h, 1d or 2w.
        #[arg(long)]
        since: Option<String>,
        /// Most entries to show.
        #[arg(long, default_value_t = 100)]
        limit: usize,
        /// Only what happened to this app and its previews.
        #[arg(long)]
        app: Option<String>,
        /// Only what this person (or key's maker) did: their email.
        #[arg(long, value_name = "EMAIL")]
        user: Option<String>,
    },
    /// List the servers you are logged in to, and which one is current.
    #[command(visible_alias = "servers")]
    Profiles,
    /// Make a saved login the current one.
    Use {
        /// A profile name from `crabploy profiles`.
        name: String,
    },
    /// The old name of `profiles` and `use` (still works).
    #[command(hide = true)]
    Context {
        #[command(subcommand)]
        action: ContextAction,
    },
    /// Write a crabploy.toml for the app in this folder. Asks nothing, needs no server, and never
    /// replaces a file.
    Init(InitArgs),
    /// Ship the app described by crabploy.toml: pull, health check, zero-downtime swap.
    Deploy(DeployArgs),
    /// List your apps, one line each: state, URL, last deploy, who deployed. Use --all-servers for
    /// every server you are logged in to.
    #[command(visible_aliases = ["list", "projects"])]
    Ls(LsArgs),
    /// Show what runs on the server, in detail. See `crabploy ls` for a one-line-per-app list.
    Status {
        /// Only this app.
        app: Option<String>,
    },
    /// Start the running image again with the current server envs (no rebuild), through the same health-checked swap.
    Restart {
        /// The app to restart (default: the one in crabploy.toml here).
        app: Option<String>,
        /// Only this service of a multi-service app.
        #[arg(long, short = 's')]
        service: Option<String>,
        /// Restart this preview deployment (for example pr-4) instead of production.
        #[arg(long, value_name = "LABEL")]
        preview: Option<String>,
    },
    /// Show an app's deploys, newest first: their ids, who made them, and why a failed one failed.
    History {
        /// The app whose deploys to show.
        app: String,
        /// Only this service of a multi-service app.
        #[arg(long, short = 's')]
        service: Option<String>,
        /// How many deploys to show.
        #[arg(long, default_value_t = 10, value_parser = clap::value_parser!(u32).range(1..))]
        limit: u32,
    },
    /// Go back to the previous (or a chosen) version through the same health-checked swap.
    Rollback {
        /// The app to roll back (default: the one in crabploy.toml here).
        app: Option<String>,
        /// A deploy id to go back to.
        #[arg(long)]
        to: Option<String>,
    },
    /// Show an app's logs. A multi-service app shows every service, prefixed with its name.
    Logs {
        /// The app whose logs to show (default: the one in crabploy.toml here).
        app: Option<String>,
        /// Only this service of a multi-service app.
        #[arg(long, short = 's')]
        service: Option<String>,
        /// Keep streaming new lines as they arrive, from every service unless --service picks one.
        #[arg(long, short = 'f')]
        follow: bool,
        /// How many recent lines to show first.
        #[arg(long, default_value_t = 100)]
        lines: usize,
        /// Show the log of the app's last build on the server instead of its running logs.
        #[arg(long, conflicts_with = "follow")]
        build: bool,
    },
    /// Check a crabploy.toml: that it parses, what each service does (pull, build on the server,
    /// build here), and keys that are deprecated, with what to write instead.
    Config {
        #[command(subcommand)]
        action: ConfigAction,
    },
    /// Push to deploy from GitHub: the server's GitHub App deploys every push to a branch and
    /// makes a preview of every pull request.
    Git {
        #[command(subcommand)]
        action: GitAction,
    },
    /// Update this crabploy to the newest release: download it, check its checksum and replace
    /// this binary. While the repository is private, set CRABPLOY_DOWNLOAD_TOKEN to a GitHub
    /// token that can read it.
    Upgrade(UpgradeArgs),
    /// This client's version and the server's, whether they work together (the same minor
    /// version), and whether either has an update.
    Version,
    /// The server itself: its version, and upgrading it (Owner).
    Server {
        #[command(subcommand)]
        action: ServerAction,
    },
    /// Ready-made apps: find one, and get its folder with its inputs and secrets filled in.
    Template {
        #[command(subcommand)]
        action: TemplateAction,
    },
    /// Prepare the environment a crabploy.toml needs (the `.env` next to it).
    Env {
        #[command(subcommand)]
        action: EnvAction,
    },
    /// Remove an app and its containers. Protected apps refuse without --force-protected.
    Destroy {
        /// The app to remove.
        app: String,
        /// Allow removing a protected app (a database, or anything marked protected).
        #[arg(long)]
        force_protected: bool,
        /// Destroy the preview of this app with this label (the same as naming `app--label`).
        #[arg(long, value_name = "LABEL")]
        preview: Option<String>,
    },
    /// Encrypted off-server backups of the server state and of your databases (admin only).
    Backup {
        #[command(subcommand)]
        action: BackupAction,
    },
    /// Put data back from a backup: one service, or --all after rebuilding a server.
    Restore(RestoreArgs),
    /// Preview deployments: keep one longer, or get the secret automation uses to open them.
    Preview {
        #[command(subcommand)]
        action: PreviewAction,
    },
    /// Remove the previews that have expired. The server does this by itself when they expire;
    /// this does it now. Nothing that is not a preview is ever removed.
    Cleanup {
        /// Only list what would be removed.
        #[arg(long)]
        dry_run: bool,
    },
}

#[derive(Args)]
pub struct LoginArgs {
    /// The server: a host like deploy.example.com, or a full URL. Logging in saves it as a profile.
    pub url: String,
    /// Name for the saved profile (default: the host name).
    #[arg(long)]
    pub name: Option<String>,
    /// Your email (asked for when you are in a terminal).
    #[arg(long, short = 'e', alias = "username", value_name = "EMAIL")]
    pub email: Option<String>,
    /// Read the password from one line of standard input (for scripts and agents).
    #[arg(long)]
    pub password_stdin: bool,
    /// The one-time setup code the server installer printed: creates the first admin.
    #[arg(long, env = "CRABPLOY_SETUP_CODE", hide_env_values = true)]
    pub code: Option<String>,
    /// An API key (made with `crabploy key add`, for CI) instead of a password.
    #[arg(long, env = "CRABPLOY_TOKEN", hide_env_values = true)]
    pub token: Option<String>,
    /// Use your email and password even when the server has Google or GitHub sign-in.
    #[arg(long, conflicts_with_all = ["google", "github"])]
    pub password: bool,
    /// Sign in with Google: prints a link and a code to open on any device, then waits. In a
    /// terminal, a server with Google or GitHub sign-in offers them by default, on that page.
    #[arg(long, conflicts_with = "github")]
    pub google: bool,
    /// Sign in with GitHub, the same way.
    #[arg(long)]
    pub github: bool,
    /// With Google or GitHub sign-in: do not try to open a browser, only print the link.
    #[arg(long)]
    pub no_browser: bool,
}

#[derive(Subcommand)]
pub enum UserAction {
    /// List accounts.
    Ls,
    /// Add an account: the person signs in with this email. With a password (from a prompt,
    /// --password-stdin or CRABPLOY_NEW_PASSWORD), or with Google or GitHub only (--no-password,
    /// the default when the server has either and no password is piped in).
    Add {
        /// The new account's email.
        #[arg(value_name = "EMAIL")]
        email: String,
        /// developer (default) or admin. `member` is the old name of developer. The Owner role
        /// is handed over with `user transfer-owner`, never given to a new account.
        #[arg(long, default_value = "developer")]
        role: String,
        /// Read the password from one line of standard input (for scripts and agents).
        #[arg(long)]
        password_stdin: bool,
        /// No password: the account signs in with Google or GitHub only.
        #[arg(long)]
        no_password: bool,
    },
    /// Change an account's email (yours, or one you manage): it signs in with the new one.
    Email {
        /// The account: its current email.
        #[arg(value_name = "ACCOUNT")]
        name: String,
        /// The new email.
        email: String,
    },
    /// Remove an account and end its sessions (its next request fails).
    Rm {
        /// The account to remove (its email).
        #[arg(value_name = "EMAIL")]
        name: String,
        /// Also revoke the API keys this user created. Without it they keep working: they belong
        /// to CI, not to a login.
        #[arg(long)]
        revoke_keys: bool,
    },
    /// Change an account's role: developer or admin (Owner only). Takes effect at once; a demoted
    /// account's API keys are lowered to match.
    SetRole {
        /// The account's email.
        #[arg(value_name = "EMAIL")]
        name: String,
        /// developer or admin.
        role: String,
    },
    /// Hand the Owner role to another account and become an Admin (Owner only). Asks for your
    /// password again: from a prompt, --password-stdin or CRABPLOY_PASSWORD.
    TransferOwner {
        /// The new Owner's email.
        #[arg(value_name = "EMAIL")]
        name: String,
        #[arg(long)]
        password_stdin: bool,
    },
    /// Change a password (yours, if no email is given). Yours: your other sessions end, this one
    /// stays. Someone else's: all their sessions end.
    Passwd {
        /// The account's email (default: yours).
        #[arg(value_name = "EMAIL")]
        name: Option<String>,
        /// Read the new password from one line of standard input (for scripts and agents).
        #[arg(long)]
        password_stdin: bool,
    },
}

#[derive(Subcommand)]
pub enum KeyAction {
    /// Create an API key. It is shown once.
    Add {
        #[arg(long)]
        label: String,
        /// developer (default) or admin. A key never has more power than you, and is never an Owner.
        #[arg(long, default_value = "developer")]
        role: String,
        /// Lifetime in days or weeks, like 90d or 12w (default: no expiry).
        #[arg(long)]
        expires: Option<String>,
    },
    /// List API keys.
    Ls {
        /// Include login sessions too.
        #[arg(long)]
        all: bool,
    },
    /// Revoke (delete) a key: its next call fails. Name one key by id, or several with --user
    /// and/or --label.
    #[command(visible_aliases = ["rm", "delete"])]
    Revoke {
        /// The key's id (see `key ls`).
        id: Option<String>,
        /// Revoke every live key this person (their email) created.
        #[arg(long, conflicts_with = "id", value_name = "EMAIL")]
        user: Option<String>,
        /// Revoke every live key with this label.
        #[arg(long, conflicts_with = "id")]
        label: Option<String>,
    },
    /// Roll a key: make a new secret for the same key (same label, role and expiry policy), show
    /// it once, and end the old secret now or after a grace period.
    Roll {
        /// The id of the key to roll (see `key ls`).
        id: String,
        /// How long the old secret keeps working, like 30s, 10m, 2h or 1d (at most 30d). Default: 0,
        /// it is revoked at once. Use it to update CI without a gap.
        #[arg(long, value_name = "DURATION")]
        grace: Option<String>,
        /// A new lifetime in days or weeks, like 90d or 12w (default: the same as before).
        #[arg(long)]
        expires: Option<String>,
    },
}

#[derive(Subcommand)]
pub enum SessionAction {
    /// List login sessions: yours, or (admin) anyone's with --user, or everyone's.
    Ls {
        /// Only this person's sessions (admin): their email.
        #[arg(long, value_name = "EMAIL")]
        user: Option<String>,
        /// Include revoked and expired sessions.
        #[arg(long)]
        all: bool,
    },
    /// Sign a session out (its next request fails), or a whole user out everywhere with --all.
    Revoke {
        /// The session id (see `session ls`).
        id: Option<String>,
        /// Whose sessions, by email (default: yours). Needs --all.
        #[arg(long, requires = "all", conflicts_with = "id", value_name = "EMAIL")]
        user: Option<String>,
        /// Sign the user out everywhere.
        #[arg(long, conflicts_with = "id")]
        all: bool,
        /// With --all for yourself: keep the session you are using.
        #[arg(long, requires = "all")]
        keep_current: bool,
    },
}

#[derive(Subcommand)]
pub enum BackupAction {
    /// Set up backups: make a key pair here, point the server at your bucket, run the first backup.
    Init(BackupInitArgs),
    /// Back up now.
    Now {
        /// Only the server state.
        #[arg(long)]
        state_only: bool,
        /// Only application data.
        #[arg(long)]
        data_only: bool,
        /// Only this app's data.
        #[arg(long)]
        app: Option<String>,
    },
    /// List the settings and the backups in the bucket.
    Ls,
    /// Download the newest backups and check that they decrypt (needs your identity file).
    Verify {
        /// The identity file `crabploy backup init` wrote.
        #[arg(long, short = 'i', value_name = "FILE")]
        identity: PathBuf,
    },
    /// Show the key that signs this server's backups, or add it to your identity file, so
    /// restores accept only backups this server made.
    Signer {
        /// Add the signer line to this identity file (it is kept as a comment; age ignores it).
        #[arg(long, short = 'i', value_name = "FILE")]
        identity: Option<PathBuf>,
    },
}

#[derive(Args)]
pub struct BackupInitArgs {
    /// S3 endpoint, e.g. https://<account>.r2.cloudflarestorage.com
    #[arg(long)]
    pub endpoint: String,
    /// The bucket to write backups to.
    #[arg(long)]
    pub bucket: String,
    /// Storage region (R2 uses "auto").
    #[arg(long, default_value = "auto")]
    pub region: String,
    /// Key prefix in the bucket (default crabploy/<server host>).
    #[arg(long)]
    pub prefix: Option<String>,
    /// The storage access key ID. Read from the environment so it stays out of your shell history.
    #[arg(long, env = "CRABPLOY_BACKUP_ACCESS_KEY", hide_env_values = true)]
    pub access_key: Option<String>,
    /// The storage secret access key. Read from the environment so it stays out of your shell history.
    #[arg(long, env = "CRABPLOY_BACKUP_SECRET_KEY", hide_env_values = true)]
    pub secret_key: Option<String>,
    /// Where to write the new identity file.
    #[arg(
        long,
        value_name = "FILE",
        default_value = "crabploy-backup-identity.txt"
    )]
    pub identity_file: PathBuf,
    /// Use the key in --identity-file instead of making a new one.
    #[arg(long)]
    pub reuse_identity: bool,
    /// Also encrypt to this age public key (age1...), for example one kept by someone else.
    #[arg(long, value_name = "AGE1...")]
    pub recipient: Vec<String>,
    /// Hours between backups.
    #[arg(long, default_value_t = 24)]
    pub interval_hours: u64,
    /// How many daily backups to keep.
    #[arg(long, default_value_t = 7)]
    pub keep_daily: u32,
    /// How many weekly backups to keep.
    #[arg(long, default_value_t = 4)]
    pub keep_weekly: u32,
    /// Address the bucket as bucket.endpoint instead of endpoint/bucket.
    #[arg(long)]
    pub virtual_host: bool,
    /// Save the settings but do not run a backup yet.
    #[arg(long)]
    pub no_run: bool,
}

#[derive(Args)]
pub struct RestoreArgs {
    /// The service to restore (its app name).
    pub app: Option<String>,
    /// Rebuild a whole server: start every service from its stored definition, restore each
    /// one's data, then start the rest.
    #[arg(long)]
    pub all: bool,
    /// Restore from this backup object instead of the newest (see `crabploy backup ls`).
    #[arg(long)]
    pub key: Option<String>,
    /// The identity file `crabploy backup init` wrote.
    #[arg(long, short = 'i', value_name = "FILE")]
    pub identity: PathBuf,
}

#[derive(Subcommand)]
pub enum ContextAction {
    Ls,
    Use { name: String },
}

#[derive(Args)]
pub struct UpgradeArgs {
    /// Only say whether there is a newer release.
    #[arg(long)]
    pub check: bool,
    /// Install this release (a tag like v0.4.0) instead of the newest.
    #[arg(long, value_name = "TAG")]
    pub version: Option<String>,
    /// Install it even when it is not newer.
    #[arg(long)]
    pub force: bool,
}

#[derive(Subcommand)]
pub enum PreviewAction {
    /// Keep a preview until a while from now (it never shortens one). A later push keeps the
    /// later of the two expiries.
    Extend {
        /// The app the preview copies.
        app: String,
        /// The preview's label, for example pr-42.
        label: String,
        /// How long from now: 90s, 30m, 12h or 7d, up to 30d.
        #[arg(long = "for", value_name = "DURATION", default_value = "7d")]
        duration: String,
    },
    /// The secret that opens an app's previews without a sign-in, for CI tests and webhooks.
    /// Send it in the x-crabploy-preview-bypass header. Made the first time you ask.
    Bypass {
        /// The app whose previews it opens.
        app: String,
        /// Make a new one; the old one stops working at once.
        #[arg(long)]
        roll: bool,
    },
}

#[derive(Subcommand)]
pub enum ServerAction {
    /// The server's version, its store schema, and whether a newer release is available.
    Version {
        /// Ask GitHub now instead of using the server's last check (it checks every 6 hours).
        #[arg(long)]
        check: bool,
    },
    /// Upgrade the server to the newest release (Owner). The server downloads it, checks its
    /// checksum, backs up its store and key, swaps the binary, migrates and restarts; if the new
    /// version fails, the previous one is put back by itself. Apps keep running throughout.
    Upgrade {
        /// Install this release (a tag like v0.4.0) instead of the newest.
        #[arg(long, value_name = "TAG")]
        version: Option<String>,
        /// Install it even when it is not newer (to repair, or to go back to an older release).
        #[arg(long)]
        force: bool,
        /// Ask for it and return at once, without following it.
        #[arg(long)]
        no_wait: bool,
        /// Show the last or current upgrade instead of starting one.
        #[arg(long, conflicts_with_all = ["version", "force", "no_wait"])]
        status: bool,
    },
    /// Where the server's memory and disk go: your apps, containers Crabploy did not make, Docker
    /// itself, and what is free.
    Usage,
    /// Free disk space (Owner and Admins): old app images, untagged leftovers and build cache.
    /// Shows what would go and asks first. Volumes, running containers and the images a rollback
    /// needs are never removed.
    Clean(CleanArgs),
    /// The GitHub token the server uses to find and download releases while the repository is
    /// private (Owner). Not needed once it is public.
    GithubToken {
        #[command(subcommand)]
        action: TokenAction,
    },
}

#[derive(Args)]
pub struct CleanArgs {
    /// Only show what would go.
    #[arg(long)]
    pub dry_run: bool,
    /// Also images nothing uses that no app here ever had.
    #[arg(long)]
    pub unused_images: bool,
    /// Also stopped containers Crabploy did not make. Their volumes stay; files they wrote
    /// outside a volume go.
    #[arg(long)]
    pub containers: bool,
    /// Clean up by itself every day at 04:00 server time, or stop doing that. It removes old app
    /// images, untagged leftovers and build cache nothing used for a week.
    #[arg(long, value_name = "ON|OFF", conflicts_with_all = ["dry_run", "unused_images", "containers"])]
    pub daily: Option<OnOff>,
}

#[derive(Clone, Copy, PartialEq, Eq, clap::ValueEnum)]
pub enum OnOff {
    On,
    Off,
}

impl OnOff {
    pub fn is_on(self) -> bool {
        self == OnOff::On
    }
}

#[derive(Subcommand)]
pub enum TokenAction {
    /// Store it (read from standard input, or asked for without echo). Kept sealed on the server.
    Set,
    /// Remove it.
    Remove,
}

#[derive(Subcommand)]
pub enum GitAction {
    /// Register this server's GitHub App (the Owner, once). Opens GitHub with everything filled
    /// in: press Create, then pick the repositories to deploy.
    Setup {
        /// Register it under this GitHub organization instead of your own account.
        #[arg(long, value_name = "ORG", conflicts_with = "remove")]
        org: Option<String>,
        /// Go ahead although the server has no domain of its own with HTTPS.
        #[arg(long, conflicts_with = "remove")]
        force: bool,
        /// Delete the app's credentials from the server (then delete the app on GitHub too).
        #[arg(long)]
        remove: bool,
        /// Print the link instead of opening a browser.
        #[arg(long)]
        no_browser: bool,
    },
    /// The repositories the GitHub App can reach, and which app each is connected to.
    Repos,
    /// Deploy an app from a repository: a push to the branch deploys production, a pull request
    /// gets a preview (pr-<number>), closing it removes the preview.
    Connect {
        /// The app (the `name` in the repository's crabploy.toml).
        app: String,
        /// The repository, owner/name.
        #[arg(long, value_name = "OWNER/NAME")]
        repo: String,
        /// The branch that deploys production (default: the repository's default branch).
        #[arg(long)]
        branch: Option<String>,
        /// The folder of crabploy.toml in the repository, for a monorepo (default: the root).
        #[arg(long)]
        path: Option<String>,
        /// Also preview pull requests from forks. Their code runs with your preview envs.
        #[arg(long)]
        allow_forks: bool,
    },
    /// The app's repository and the last webhook deliveries from GitHub.
    Status {
        /// The app (default: the one in crabploy.toml here).
        app: Option<String>,
    },
    /// Stop deploying an app from GitHub. The app keeps running.
    Disconnect { app: String },
}

#[derive(Subcommand)]
pub enum ConfigAction {
    /// Check the file and print each deprecated key with its replacement. Needs no server.
    Check {
        /// The app definition file.
        #[arg(long, short = 'f', default_value = "crabploy.toml")]
        file: PathBuf,
    },
}

#[derive(Subcommand)]
pub enum TemplateAction {
    /// List the templates, or only those that match all the words.
    #[command(visible_alias = "search")]
    Ls {
        /// Words to look for in the name, description and category.
        #[arg(value_name = "WORDS")]
        words: Vec<String>,
    },
    /// Show one template: what it is, the inputs it needs and its files.
    Info {
        /// The template, like directus.
        name: String,
    },
    /// Download one template (only its own files) and write its `.env`: your inputs, and secrets
    /// generated for you. Deploy it with `crabploy deploy` in the new folder.
    Use {
        /// The template, like directus.
        name: String,
        /// The folder to create (default: the template's name).
        dir: Option<PathBuf>,
        /// An input, as NAME=value. Repeat for several (for example --set DOMAIN=cms.example.com).
        #[arg(long = "set", value_name = "NAME=value")]
        set: Vec<String>,
    },
}

#[derive(Subcommand)]
pub enum EnvAction {
    /// Write a local `.env` for a template from its `vars.toml`: your inputs as given, secrets generated once and kept. (The other `env` commands work on the server.)
    Init {
        /// The app definition file; `vars.toml` and `.env` live next to it.
        #[arg(long, short = 'f', default_value = "crabploy.toml")]
        file: PathBuf,
        /// An input, as NAME=value. Repeat for several (for example --set DOMAIN=cms.example.com).
        #[arg(long = "set", value_name = "NAME=value")]
        set: Vec<String>,
    },
    /// List the server envs of this app: names and scope, never values (--reveal shows values if your role may read them), and the names its .env.schema requires that have no value.
    Ls {
        #[command(flatten)]
        target: EnvApp,
        /// Also show the values. Needs the Admin or Owner role.
        #[arg(long)]
        reveal: bool,
    },
    /// Print one server env's value (Admin or Owner).
    Get {
        key: String,
        #[command(flatten)]
        target: EnvApp,
    },
    /// Set server envs: `KEY=value` (several allowed), or `KEY -` to be asked for the value (hidden), or to pipe it in, so it stays out of your shell history.
    Set {
        /// `KEY=value` pairs, or one `KEY` followed by `-`.
        #[arg(required = true)]
        pairs: Vec<String>,
        #[command(flatten)]
        target: EnvApp,
        /// Build scope: passed as a build argument and baked into the image. Names starting NEXT_PUBLIC_, VITE_ or PUBLIC_ default to it.
        #[arg(long, conflicts_with = "runtime")]
        build: bool,
        /// Runtime scope: injected when the container starts (the default for other names).
        #[arg(long)]
        runtime: bool,
        /// Restart the app at once so it picks up a runtime change.
        #[arg(long)]
        apply: bool,
    },
    /// Remove server envs.
    Rm {
        #[arg(required = true)]
        keys: Vec<String>,
        #[command(flatten)]
        target: EnvApp,
        #[arg(long)]
        apply: bool,
    },
    /// Rename a server env, or move it to other deployments with --to (or both at once). Its value and scope stay, and the value never leaves the server. Refused when the name already exists for that target.
    Mv {
        #[arg(value_name = "OLD")]
        old: String,
        /// The new name. Leave it out with --to to keep the name.
        #[arg(value_name = "NEW", required_unless_present = "to")]
        new: Option<String>,
        /// Which deployments it is for from now on: production, preview or all. When the name exists for several, --target says which one to move.
        #[arg(long, value_name = "TARGET")]
        to: Vec<String>,
        #[command(flatten)]
        target: EnvApp,
        /// Restart the app at once so it picks up a runtime change.
        #[arg(long)]
        apply: bool,
    },
    /// Edit the server envs in $EDITOR on a private temporary file, then show what changed (values masked) and apply it.
    Edit {
        #[command(flatten)]
        target: EnvApp,
        #[arg(long)]
        apply: bool,
    },
    /// Write the server envs as a dotenv file: to standard output, or to --out (refuses to overwrite without --force).
    Pull {
        #[command(flatten)]
        target: EnvApp,
        /// A file to write, for example .env.
        #[arg(long, value_name = "FILE")]
        out: Option<PathBuf>,
        #[arg(long)]
        force: bool,
    },
    /// Set many server envs from a dotenv file (--from FILE, or standard input).
    Push {
        #[command(flatten)]
        target: EnvApp,
        #[arg(long, value_name = "FILE")]
        from: Option<PathBuf>,
        /// Also remove server envs that are not in the file (asks first).
        #[arg(long)]
        prune: bool,
        #[arg(long)]
        apply: bool,
    },
}

/// Which app the server envs belong to: the one in crabploy.toml, or --app.
#[derive(Args, Clone)]
pub struct EnvApp {
    /// The app definition file (for the app name).
    #[arg(long, short = 'f', default_value = "crabploy.toml", global = false)]
    pub file: PathBuf,
    /// The app, instead of reading crabploy.toml.
    #[arg(long)]
    pub app: Option<String>,
    /// A service of a multi-service app (its envs are kept per service).
    #[arg(long, short = 's')]
    pub service: Option<String>,
    /// Which deployments: production, preview or all (the default for new values). Repeat it to
    /// name both: `--target production --target preview` is `all`. A name can exist once per
    /// target; for a deploy the value for its own target wins over the one for `all`.
    #[arg(long = "target", alias = "for", value_name = "TARGET")]
    pub targets: Vec<String>,
}

#[derive(Args, Clone)]
pub struct InitArgs {
    /// The app's name (default: this folder's name).
    #[arg(long)]
    pub name: Option<String>,
    /// Run this image instead of building the Dockerfile here, like ghcr.io/you/myapp.
    #[arg(long)]
    pub image: Option<String>,
    /// The public address, like myapp.example.com (default: `auto`, a generated one).
    #[arg(long)]
    pub domain: Option<String>,
    /// The port the app listens on (default: the Dockerfile's EXPOSE, or 3000).
    #[arg(long, value_parser = clap::value_parser!(u16).range(1..))]
    pub port: Option<u16>,
}

#[derive(Args, Clone)]
pub struct LsArgs {
    /// Only apps whose name starts with this.
    pub name: Option<String>,
    /// The same as the name: only apps whose name starts with this.
    #[arg(long, value_name = "PREFIX", conflicts_with = "name")]
    pub filter: Option<String>,
    /// Also list preview deployments, under the app they copy.
    #[arg(long, short = 'a')]
    pub previews: bool,
    /// List every server you are logged in to, asked at the same time with each login's own
    /// credentials. A server that does not answer in 3 seconds is shown as unreachable and does not
    /// fail the command; it fails only when none answers.
    #[arg(long = "all-servers", short = 'A')]
    pub all_servers: bool,
    /// Only apps in this state: running, building, queued, failed, stopped, restart-needed,
    /// rebuild-needed, unknown or no-version.
    #[arg(long)]
    pub state: Option<String>,
    /// Order: `name` (the default) or `deployed` (newest first).
    #[arg(long, value_name = "ORDER")]
    pub sort: Option<String>,
}

#[derive(Args)]
pub struct DeployArgs {
    /// Image tag to deploy.
    #[arg(long, default_value = "latest")]
    pub tag: String,
    /// The app definition file.
    #[arg(long, short = 'f', default_value = "crabploy.toml")]
    pub file: PathBuf,
    /// Check the file and the environment, print what would be sent (variable names only, never
    /// values), and send nothing.
    #[arg(long)]
    pub dry_run: bool,
    /// Deploy a separate, temporary copy of the app under this label (for example pr-42): its
    /// own containers, volumes and host (pr-42.<domain>). It is deleted after --ttl.
    #[arg(long, value_name = "LABEL")]
    pub preview: Option<String>,
    /// How long a preview lives after its last deploy: 90s, 30m, 12h or 7d (default 7d).
    #[arg(long, value_name = "DURATION", requires = "preview")]
    pub ttl: Option<String>,
    /// For a service that builds on the server: build without the layer cache.
    #[arg(long)]
    pub no_cache: bool,
    /// Where a service with `build` (and no `image`) is built: `server` (upload the folder and
    /// build there, the default) or `local` (build here with Docker, for the server's platform,
    /// and upload the image; no registry). A service with both `build` and `image` is always
    /// built here and pushed to that registry name.
    #[arg(long = "build", value_name = "WHERE", env = "CRABPLOY_BUILD", value_parser = ["server", "local"])]
    pub build_where: Option<String>,
    /// The same as `--build local`.
    #[arg(long)]
    pub local_build: bool,
    /// A value for this deploy only, as KEY=value, or KEY alone to send KEY from your shell
    /// (repeat for several). It wins over a server env of the same name and is kept only with
    /// this deploy: a preview's overrides go away with it.
    #[arg(long = "env", value_name = "KEY[=value]")]
    pub env_overrides: Vec<String>,
    /// Also read values from this dotenv file (repeat for several; a later file wins). It is read
    /// after `.env` and `.env.production` (or `.env.preview` for a preview), before your shell.
    /// Every key in it is sent.
    #[arg(long = "env-file", value_name = "PATH")]
    pub env_files: Vec<PathBuf>,
}

/// Parse `args` (including the program name) and run. Returns the process exit code.
pub async fn run(args: Vec<String>) -> i32 {
    let cli = match Cli::try_parse_from(&args) {
        Ok(c) => c,
        Err(e) => {
            // --help and --version are not errors.
            let code = if e.use_stderr() {
                exit::USAGE
            } else {
                exit::OK
            };
            let _ = e.print();
            return code;
        }
    };
    let out = Out { json: cli.json };
    wait::set_up(cli.json);
    let store = match Store::from_env() {
        Ok(s) => s,
        Err(m) => return out.fail("usage", m, None),
    };
    match &cli.command {
        Command::Login(a) => crate::account::login(&out, &store, a).await,
        Command::Logout { profile } => {
            crate::account::logout(&cli, &out, &store, profile.as_deref()).await
        }
        Command::Whoami => crate::account::whoami(&cli, &out, &store).await,
        Command::User { action } => crate::account::user(&cli, &out, &store, action).await,
        Command::Key { action } => crate::account::key(&cli, &out, &store, action).await,
        Command::Session { action } => crate::account::session(&cli, &out, &store, action).await,
        Command::Audit {
            since,
            limit,
            app,
            user,
        } => {
            crate::account::audit(
                &cli,
                &out,
                &store,
                since.as_deref(),
                *limit,
                app.as_deref(),
                user.as_deref(),
            )
            .await
        }
        Command::Profiles => profiles(&out, &store),
        Command::Use { name } => use_profile(&out, &store, name),
        Command::Context { action } => match action {
            ContextAction::Ls => profiles(&out, &store),
            ContextAction::Use { name } => use_profile(&out, &store, name),
        },
        Command::Env {
            action: action @ EnvAction::Init { .. },
        } => env_cmd(&out, action),
        Command::Template { action } => crate::template::run(&out, action).await,
        Command::Init(a) => crate::init::run(&out, a),
        Command::Config {
            action: ConfigAction::Check { file },
        } => config_check(&out, file),
        Command::Upgrade(a) => crate::upgrade_cmd::self_upgrade(&out, a).await,
        Command::Version => crate::upgrade_cmd::version(&cli, &out, &store).await,
        Command::Server { action } => crate::upgrade_cmd::server(&cli, &out, &store, action).await,
        Command::Ls(a) if a.all_servers => crate::ls::all_servers(&cli, &out, &store, a).await,
        Command::Backup { action } => crate::backup_cmd::backup(&cli, &out, &store, action).await,
        Command::Restore(a) => crate::backup_cmd::restore(&cli, &out, &store, a).await,
        _ => with_api(&cli, &out, &store).await,
    }
}

async fn with_api(cli: &Cli, out: &Out, store: &Store) -> i32 {
    // `deploy` may name a server in crabploy.toml; flags and the environment win over it.
    let mut app_server: Option<String> = None;
    let mut app_file: Option<AppFile> = None;
    if let Command::Deploy(a) = &cli.command {
        match AppFile::load(&a.file) {
            Ok(f) => {
                app_server = f.server.clone();
                app_file = Some(f);
            }
            Err(m) => return out.fail("usage", m, None),
        }
    }
    // A command that names no app means the one in crabploy.toml here, on the server that file
    // names (when it does): never the same name on whichever server is current.
    let mut here = String::new();
    if let Some(command) = cli.command.app_from_file() {
        match AppFile::load(std::path::Path::new("crabploy.toml")) {
            Ok(f) => {
                app_server = f.server;
                here = f.name;
            }
            Err(m) => {
                let hint = format!(
                    "Name the app: `crabploy {command} <app>`. Or run this next to its crabploy.toml."
                );
                return out.fail("usage", m, Some(&hint));
            }
        }
    }
    // `deploy --dry-run` only reads files and the environment: no server needed.
    if let (Command::Deploy(a), Some(file)) = (&cli.command, app_file.clone()) {
        if a.dry_run {
            let api = Api::new("http://127.0.0.1:0", "");
            return deploy(out, &api, a, file).await;
        }
    }
    let target = match cfg::resolve(store, &cli.selection(app_server)) {
        Ok(t) => t,
        Err(e) => return out.unresolved(&e),
    };
    let api = Api::new(&target.server, &target.token);

    match &cli.command {
        Command::Deploy(a) => deploy(out, &api, a, app_file.expect("loaded above")).await,
        Command::Ls(a) => crate::ls::run(out, &api, &target.name, a).await,
        Command::Status { app } => status(out, &api, &target.name, app.as_deref()).await,
        Command::Restart {
            app,
            service,
            preview,
        } => {
            let app = app.as_deref().unwrap_or(&here);
            crate::envs::restart(out, &api, app, service.as_deref(), preview.as_deref()).await
        }
        Command::Env { action } => crate::envs::run(out, &api, cli, action).await,
        Command::History {
            app,
            service,
            limit,
        } => crate::history::run(out, &api, app, service.as_deref(), *limit).await,
        Command::Git { action } => crate::git::run(out, &api, action).await,
        Command::Rollback { app, to } => {
            rollback(out, &api, app.as_deref().unwrap_or(&here), to.clone()).await
        }
        Command::Logs {
            app,
            service,
            follow,
            lines,
            build,
        } => {
            let app = app.as_deref().unwrap_or(&here);
            logs(out, &api, app, service.as_deref(), *follow, *lines, *build).await
        }
        Command::Destroy {
            app,
            force_protected,
            preview,
        } => {
            let name = match preview {
                Some(label) => crabploy_types::preview_name(app, label),
                None => app.clone(),
            };
            destroy(cli, out, &api, &name, *force_protected).await
        }
        Command::Cleanup { dry_run } => cleanup(out, &api, *dry_run).await,
        Command::Preview {
            action:
                PreviewAction::Extend {
                    app,
                    label,
                    duration,
                },
        } => extend(out, &api, app, label, duration).await,
        Command::Preview {
            action: PreviewAction::Bypass { app, roll },
        } => preview_bypass(out, &api, app, *roll).await,
        Command::Login(_)
        | Command::Logout { .. }
        | Command::Whoami
        | Command::User { .. }
        | Command::Key { .. }
        | Command::Session { .. }
        | Command::Audit { .. }
        | Command::Profiles
        | Command::Use { .. }
        | Command::Context { .. }
        | Command::Config { .. }
        | Command::Template { .. }
        | Command::Init(_)
        | Command::Upgrade(_)
        | Command::Version
        | Command::Server { .. }
        | Command::Backup { .. }
        | Command::Restore(_) => {
            unreachable!("handled before")
        }
    }
}

/// Print an API error and return its exit code.
pub(crate) fn api_failure(out: &Out, e: ApiError) -> i32 {
    match e {
        ApiError::Unreachable(m) => out.fail(
            "unreachable",
            format!("cannot reach the server: {m}"),
            Some("Check the server URL (`crabploy profiles`) and your network."),
        ),
        ApiError::Server { error, .. } => {
            out.error(&error);
            exit_code_for(&error.code)
        }
        ApiError::Other(m) => out.fail(code::INTERNAL, m, None),
    }
}

/// `crabploy profiles`: the servers you are logged in to.
fn profiles(out: &Out, store: &Store) -> i32 {
    let config = match store.load() {
        Ok(c) => c,
        Err(m) => return out.fail("usage", m, None),
    };
    if out.json {
        let list: Vec<_> = config
            .profiles
            .iter()
            .map(|(n, p)| {
                serde_json::json!({
                    "name": n, "server": p.server, "user": p.username, "role": p.role,
                    "current": config.current.as_deref() == Some(n)
                })
            })
            .collect();
        out.json_value(
            &serde_json::json!({"ok": true, "current": config.current, "profiles": list}),
        );
    } else if config.profiles.is_empty() {
        println!("Not logged in to any server. Run `crabploy login <host>`.");
    } else {
        for (n, p) in &config.profiles {
            let mark = if config.current.as_deref() == Some(n) {
                "*"
            } else {
                " "
            };
            let who = match (&p.username, &p.role) {
                (Some(u), Some(r)) => format!("{u} ({r})"),
                (Some(u), None) => u.clone(),
                _ => "-".to_owned(),
            };
            println!("{mark} {n:<28} {:<36} {who}", p.server);
        }
        println!("(* is the current one. `crabploy use <name>` switches, `--profile <name>` or `--server <host>` picks one for a single command.)");
    }
    exit::OK
}

/// `crabploy use <name>`: make a saved login the current one.
fn use_profile(out: &Out, store: &Store, name: &str) -> i32 {
    let mut config = match store.load() {
        Ok(c) => c,
        Err(m) => return out.fail("usage", m, None),
    };
    if !config.profiles.contains_key(name) {
        return out.fail(
            "usage",
            format!("no profile named {name:?}. `crabploy profiles` lists them"),
            None,
        );
    }
    config.current = Some(name.to_owned());
    if let Err(m) = store.save(&config) {
        return out.fail(code::INTERNAL, m, None);
    }
    if out.json {
        out.json_value(&serde_json::json!({"ok": true, "current": name}));
    } else {
        println!("Now using {name}.");
    }
    exit::OK
}

impl Command {
    /// The name of a command that takes its app from crabploy.toml, when it was given none.
    fn app_from_file(&self) -> Option<&'static str> {
        match self {
            Command::Logs { app: None, .. } => Some("logs"),
            Command::Rollback { app: None, .. } => Some("rollback"),
            Command::Restart { app: None, .. } => Some("restart"),
            _ => None,
        }
    }
}

impl Cli {
    /// What this command line and environment say about which server to use.
    pub fn selection(&self, app_server: Option<String>) -> cfg::Selection {
        cfg::Selection::from_env(self.server.clone(), self.profile.clone(), app_server)
    }
}

const STREAM_QUIET: Quiet = Quiet {
    after: wait::QUIET,
    text: "   (still waiting for the server: nothing new for 15 seconds. Ctrl+C stops waiting.)",
};

/// Run a streaming job (deploy or rollback). Prints as it goes and returns the exit code and,
/// on success, the daemon's final line.
pub(crate) async fn run_stream(
    out: &Out,
    api: &Api,
    path: &str,
    body: &impl Serialize,
) -> (i32, Option<DeployOk>) {
    let mut result: Option<StreamLine> = None;
    let r = api
        .stream_lines(Method::POST, path, Some(body), &STREAM_QUIET, |line| {
            if line.trim().is_empty() {
                return;
            }
            if out.json {
                println!("{line}"); // pass the daemon's lines through unchanged
            }
            match serde_json::from_str::<StreamLine>(line) {
                Ok(StreamLine::Event(e)) => out.progress(&e),
                Ok(done) => result = Some(done),
                Err(_) => {}
            }
        })
        .await;
    match (r, result) {
        (Err(e), _) => (api_failure(out, e), None),
        (Ok(()), Some(StreamLine::Ok(ok))) => {
            match &ok.url {
                Some(url) => {
                    out.info(format!(
                        "done: {} is live at {url} (deploy {})",
                        ok.app, ok.deploy_id
                    ));
                    if let Some(h) = &ok.dns_hint {
                        out.info(format!(
                            "  {}\n  How: {}/previews#nice-preview-addresses",
                            h.line(),
                            crabploy_types::DOCS_URL
                        ));
                    }
                }
                None if !ok.ports.is_empty() => out.info(format!(
                    "done: {} is running, ports {} (deploy {})",
                    ok.app,
                    ok.ports.join(", "),
                    ok.deploy_id
                )),
                None => out.info(format!(
                    "done: {} is running (internal, deploy {})",
                    ok.app, ok.deploy_id
                )),
            }
            (exit::OK, Some(ok))
        }
        (Ok(()), Some(StreamLine::Err(ErrorResponse { error, .. }))) => {
            if !out.json {
                out.error(&error);
            }
            (exit_code_for(&error.code), None)
        }
        _ => {
            let e = ErrorBody::new(
                "unreachable",
                "the connection ended before the server said whether the deploy finished",
            )
            .hint("Run `crabploy status` to see what is live; the deploy continues on the server.");
            out.error(&e);
            (exit::UNREACHABLE, None)
        }
    }
}

async fn stream_job(out: &Out, api: &Api, path: &str, body: &impl Serialize) -> i32 {
    run_stream(out, api, path, body).await.0
}

/// What `deploy --dry-run` shows for one service: names only, never values; shipped files as
/// path and size.
fn describe_spec(spec: &crabploy_types::AppSpec) -> serde_json::Value {
    let mut v = serde_json::to_value(spec).unwrap_or_default();
    if let Some(files) = v.get_mut("files") {
        let list: Vec<serde_json::Value> = spec
            .files
            .iter()
            .map(|f| {
                serde_json::json!({
                    "target": f.target,
                    "bytes": b64::decode(&f.content).map(|b| b.len()).unwrap_or(0),
                    "mode": format!("{:o}", f.mode),
                })
            })
            .collect();
        *files = serde_json::Value::Array(list);
    }
    v
}

/// What `deploy --dry-run` shows about a build: the folder, the Dockerfile and the NAMES of the
/// build arguments, never their values.
fn describe_build(svc: &crate::appfile::PlannedService, r: &Route) -> serde_json::Value {
    match &svc.build {
        Some(b) => {
            let mut v = serde_json::json!({
                "context": b.context.display().to_string(),
                "dockerfile": b.dockerfile,
                "args": b.args.keys().collect::<Vec<_>>(),
            });
            if r.mode == crate::appfile::BuildMode::LocalPush {
                v["push_to"] = serde_json::json!(r.image_ref);
            }
            v
        }
        None => serde_json::Value::Null,
    }
}

/// `--local-build`, or `--build` / CRABPLOY_BUILD, when given.
fn cli_build(a: &DeployArgs) -> Option<crate::appfile::BuildWhere> {
    use crate::appfile::BuildWhere;
    if a.local_build {
        Some(BuildWhere::Local)
    } else {
        a.build_where
            .as_deref()
            .and_then(|w| BuildWhere::parse(w).ok())
    }
}

/// The id a `build` + `image` deploy appends to the pushed tag: the git commit (short) when the
/// folder is a git checkout with nothing uncommitted, else the time (UTC, 20261218T093000Z).
fn push_id(dir: &std::path::Path) -> String {
    let git = |args: &[&str]| {
        std::process::Command::new("git")
            .arg("-C")
            .arg(dir)
            .args(args)
            .stderr(std::process::Stdio::null())
            .output()
            .ok()
            .filter(|o| o.status.success())
            .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_owned())
    };
    if let (Some(sha), Some(changes)) = (
        git(&["rev-parse", "--short", "HEAD"]),
        git(&["status", "--porcelain"]),
    ) {
        if !sha.is_empty() && changes.is_empty() {
            return sha;
        }
    }
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0);
    crabploy_types::backup_stamp(now)
}

/// How each service's image reaches the server for this deploy, the reference pulled or pushed,
/// and the tag sent with the deploy.
struct Route {
    mode: crate::appfile::BuildMode,
    image_ref: String,
    tag: String,
}

/// The app the server is asked to run: for `build` + `image`, the pushed image (the server
/// pulls it like any other), not a build.
fn spec_for(svc: &crate::appfile::PlannedService, r: &Route) -> crabploy_types::AppSpec {
    let mut spec = svc.spec.clone();
    if r.mode == crate::appfile::BuildMode::LocalPush {
        spec.image = crate::appfile::split_image_tag(&r.image_ref).0;
        spec.build = None;
    }
    spec
}

fn routes(a: &DeployArgs, plan: &Plan) -> Result<Vec<Route>, String> {
    use crate::appfile::BuildMode;
    let cli = cli_build(a);
    let mut id: Option<String> = None;
    let mut out = Vec::new();
    for svc in &plan.services {
        let mode =
            BuildMode::of(svc.build.as_ref(), cli).map_err(|m| format!("[{}] {m}", svc.key))?;
        let fixed = if svc.tag.is_empty() {
            a.tag.clone()
        } else {
            svc.tag.clone()
        };
        let r = match (&svc.build, mode) {
            (Some(b), BuildMode::LocalPush) => {
                let to = b.push_to.as_deref().unwrap_or_default();
                let id = id.get_or_insert_with(|| push_id(&b.context)).clone();
                let (name, tag) = crate::appfile::push_ref(to, &id);
                Route {
                    mode,
                    image_ref: crate::appfile::image_ref(&name, &tag),
                    tag,
                }
            }
            (_, BuildMode::Pull) => Route {
                mode,
                image_ref: crate::appfile::image_ref(&svc.spec.image, &fixed),
                tag: fixed,
            },
            _ => Route {
                mode,
                image_ref: String::new(),
                tag: fixed,
            },
        };
        out.push(r);
    }
    Ok(out)
}

fn fail_missing(out: &Out, file: &std::path::Path, names: &[String]) -> i32 {
    out.fail(
        "usage",
        format!(
            "these variables are needed by {} but not set: {}",
            file.display(),
            names.join(", ")
        ),
        Some("Put them in the environment (`varlock run -- crabploy deploy`), or in a `.env` next to the file, or in `.env.production` (`.env.preview` for a preview). `crabploy env init` writes a `.env` from vars.toml."),
    )
}

/// Where a deploy's values come from, weakest first: `.env`, then `.env.production` (or
/// `.env.preview` for a preview), then each `--env-file` in order; the process environment wins
/// over all files (ADR 0033). Which names are sent: every key of these files, or, when a
/// `.env.schema` sits next to crabploy.toml, exactly the keys it defines (minus `@internal`
/// ones, which varlock keeps to itself).
struct EnvFiles {
    /// The files that were found and read, as given or relative to crabploy.toml.
    read: Vec<String>,
    /// name -> (value, file it came from); a later file replaces an earlier one.
    values: std::collections::BTreeMap<String, (String, String)>,
    /// A varlock schema sits next to crabploy.toml.
    varlock_schema: bool,
    /// The keys the schema defines, when there is one.
    schema_keys: Vec<String>,
    /// The ones it marks as required with no value of its own (sent as names, never values).
    schema_required: Vec<String>,
}

impl EnvFiles {
    fn load(base: &std::path::Path, preview: bool, extra: &[PathBuf]) -> Result<EnvFiles, String> {
        let schema = std::fs::read_to_string(base.join(".env.schema")).ok();
        let mut ef = EnvFiles {
            read: Vec::new(),
            values: Default::default(),
            varlock_schema: schema.is_some(),
            schema_keys: schema
                .as_deref()
                .map(crate::appfile::schema_keys)
                .unwrap_or_default(),
            schema_required: schema
                .as_deref()
                .map(crate::appfile::schema_required)
                .unwrap_or_default(),
        };
        let per_env = if preview {
            ".env.preview"
        } else {
            ".env.production"
        };
        for name in [".env", per_env] {
            let path = base.join(name);
            if let Ok(text) = std::fs::read_to_string(&path) {
                ef.add(name, &text);
            }
        }
        for path in extra {
            let text = std::fs::read_to_string(path)
                .map_err(|e| format!("--env-file {}: {e}", path.display()))?;
            ef.add(&path.display().to_string(), &text);
        }
        Ok(ef)
    }

    /// The names every service gets: the schema's keys, or else every key of the files.
    fn shared(&self) -> crate::appfile::SharedEnv {
        let names = if self.varlock_schema {
            self.schema_keys.clone()
        } else {
            self.values.keys().cloned().collect()
        };
        crate::appfile::SharedEnv {
            names,
            required: self.schema_required.clone(),
        }
    }

    /// Where the names came from, for `--dry-run`.
    fn sources(&self) -> Vec<String> {
        let mut s = self.read.clone();
        if self.varlock_schema {
            s.push(".env.schema (its keys are what is sent)".into());
        }
        s
    }

    fn add(&mut self, label: &str, text: &str) {
        self.read.push(label.to_owned());
        for (k, v) in parse_dotenv(text) {
            self.values.insert(k, (v, label.to_owned()));
        }
    }
}

/// A value such as `op(op://vault/item/field)` or `remap($X, ...)`: a varlock function that only
/// `varlock run` can resolve. Sending it as is would hand the app the reference, not the secret.
fn looks_like_varlock_function(v: &str) -> bool {
    let v = v.trim();
    let Some(open) = v.find('(') else {
        return false;
    };
    let name = &v[..open];
    !name.is_empty()
        && v.ends_with(')')
        && name.chars().next().is_some_and(|c| c.is_ascii_alphabetic())
        && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
}

fn plan_for(out: &Out, a: &DeployArgs, file: &AppFile) -> Result<(Plan, Vec<String>), i32> {
    let base = a
        .file
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("."));
    let files = EnvFiles::load(&base, a.preview.is_some(), &a.env_files)
        .map_err(|m| out.fail("usage", m, None))?;
    // names whose value came from a file rather than the process environment
    let from_files = std::cell::RefCell::new(std::collections::BTreeSet::new());
    let lookup = |n: &str| {
        std::env::var(n).ok().or_else(|| {
            files.values.get(n).map(|(v, _)| {
                from_files.borrow_mut().insert(n.to_owned());
                v.clone()
            })
        })
    };
    let mut file = file.clone();
    let mut preview = None;
    if let Some(label) = &a.preview {
        let ttl = match &a.ttl {
            Some(t) => crabploy_types::parse_ttl(t).map_err(|m| out.fail("usage", m, None))?,
            None => 0,
        };
        crabploy_types::validate_preview_label(label).map_err(|m| out.fail("usage", m, None))?;
        file.name = crabploy_types::preview_name(&file.name, label);
        preview = Some((label.clone(), ttl));
    }
    let mut plan = file
        .plan_with(&base, &lookup, &files.shared())
        .map_err(|m| out.fail("usage", format!("{}: {m}", a.file.display()), None))?;
    if files.varlock_schema {
        let raw: Vec<String> = from_files
            .borrow()
            .iter()
            .filter(|n| {
                files
                    .values
                    .get(*n)
                    .is_some_and(|(v, _)| looks_like_varlock_function(v))
            })
            .map(|n| format!("{n} (in {})", files.values[n].1))
            .collect();
        if !raw.is_empty() {
            return Err(out.fail(
                "usage",
                format!(
                    "these values are varlock functions that only varlock can resolve: {}",
                    raw.join(", ")
                ),
                Some("Run it through varlock: `varlock run -- crabploy deploy` (with APP_ENV=preview for a preview)."),
            ));
        }
    }
    if let Some((label, ttl)) = preview {
        plan = plan
            .into_preview(&label, ttl)
            .map_err(|m| out.fail("usage", format!("{}: {m}", a.file.display()), None))?;
    }
    Ok((plan, files.sources()))
}

/// A name in `env = [...]` that has no value on this machine may still have one on the server
/// (a server env). Ask the server which names it holds for each service, and stop calling those
/// missing. A value sent with the deploy always wins over the server's; this only keeps the
/// deploy from refusing to start for a name the server can fill in.
async fn satisfy_from_server(api: &Api, plan: &mut Plan) {
    let mut originally: Vec<String> = Vec::new();
    for svc in &mut plan.services {
        if svc.env_names_unset.is_empty() {
            continue;
        }
        for n in &svc.env_names_unset {
            if !originally.contains(n) {
                originally.push(n.clone());
            }
        }
        let source = crabploy_types::env_source_name(&svc.spec);
        match api
            .json::<crabploy_types::EnvListResponse>(
                Method::GET,
                &format!("/v1/apps/{source}/envs"),
                None::<&()>,
            )
            .await
        {
            Ok(r) => {
                let have: Vec<String> = r.envs.into_iter().map(|e| e.key).collect();
                svc.env_names_unset.retain(|n| !have.contains(n));
            }
            // do not wait again for each of the other services
            Err(ApiError::Unreachable(_)) => break,
            Err(_) => {}
        }
    }
    let still: Vec<String> = plan
        .services
        .iter()
        .flat_map(|s| s.env_names_unset.clone())
        .collect();
    plan.missing
        .retain(|m| !originally.contains(m) || still.contains(m));
}

/// Pack a service's build directory and upload it in pieces. Returns the id the deploy refers
/// to, or the exit code to stop with.
/// Send a finished archive to `PUT /v1/apps/{app}/context/{id}` in pieces, in order. `image`:
/// it is a `docker save` archive of an image built here (ADR 0031), checked against the server's
/// image limit instead of the build-context one.
pub(crate) async fn send_upload(
    out: &Out,
    api: &Api,
    app: &str,
    id: &str,
    path: &std::path::Path,
    total: u64,
    image: bool,
) -> Result<(), i32> {
    use std::io::Read;
    let mut file = std::fs::File::open(path).map_err(|e| {
        out.fail(
            "unexpected",
            format!("cannot read {}: {e}", path.display()),
            None,
        )
    })?;
    let mut offset = 0u64;
    let mut last_news = Instant::now();
    loop {
        let mut buf = vec![0u8; crabploy_types::CONTEXT_PART_MAX / 2];
        let mut filled = 0;
        while filled < buf.len() {
            let n = file.read(&mut buf[filled..]).map_err(|e| {
                out.fail(
                    "unexpected",
                    format!("cannot read {}: {e}", path.display()),
                    None,
                )
            })?;
            if n == 0 {
                break;
            }
            filled += n;
        }
        buf.truncate(filled);
        let last = offset + filled as u64 >= total;
        let url = format!(
            "/v1/apps/{app}/context/{id}?offset={offset}{}{}",
            if image { "&kind=image" } else { "" },
            if last { "&last=1" } else { "" }
        );
        api.put_bytes(&url, buf)
            .await
            .map_err(|e| api_failure(out, e))?;
        offset += filled as u64;
        if last {
            return Ok(());
        }
        if last_news.elapsed() >= wait::QUIET {
            wait::say(&format!("   uploaded {}%", offset * 100 / total.max(1)));
            last_news = Instant::now();
        }
    }
}

async fn upload_context(
    out: &Out,
    api: &Api,
    app: &str,
    plan: &crate::appfile::BuildPlan,
) -> Result<String, i32> {
    let (dir, dockerfile) = (plan.context.clone(), plan.dockerfile.clone());
    let packing = tokio::task::spawn_blocking(move || crate::context::pack(&dir, &dockerfile));
    let text = format!(
        "Packing {} for the server. A .dockerignore keeps large folders out. Ctrl+C stops.",
        plan.context.display()
    );
    let packed = wait::during(&text, packing)
        .await
        .map_err(|e| out.fail("unexpected", e.to_string(), None))?
        .map_err(|m| {
            out.fail(
                "usage",
                m,
                Some("`build` in crabploy.toml is the folder with your Dockerfile, relative to the file."),
            )
        })?;
    let id: String = random_bytes(16)
        .map_err(|e| out.fail("unexpected", format!("no random numbers: {e}"), None))?
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    let size = |b: u64| {
        if b >= 1024 * 1024 {
            format!("{:.1} MB", b as f64 / 1024.0 / 1024.0)
        } else {
            format!("{} KB", b.div_ceil(1024).max(1))
        }
    };
    if out.json {
        out.json_value(&serde_json::json!({
            "event": "upload", "status": "started", "bytes": packed.bytes, "files": packed.files,
        }));
    } else {
        println!(
            "-> uploading the build context for {app} ({}, {} files)",
            size(packed.bytes),
            packed.files
        );
    }
    send_upload(out, api, app, &id, &packed.path, packed.bytes, false).await?;
    Ok(id)
}

/// Print the deprecation warnings of `file` (stderr; `warning` events with --json).
fn warn_deprecations(out: &Out, path: &std::path::Path, file: &AppFile) -> Vec<String> {
    let w = file.deprecations();
    for d in &w {
        if out.json {
            out.json_value(&serde_json::json!({"event": "warning", "message": d}));
        } else {
            eprintln!("warning: {}: {d}", path.display());
        }
    }
    w
}

/// `--env KEY=value` and `--env KEY` (the value of KEY in this shell).
fn env_flags(a: &DeployArgs) -> Result<Vec<(String, String)>, String> {
    let mut v = Vec::new();
    for kv in &a.env_overrides {
        let (k, val) = match kv.split_once('=') {
            Some((k, val)) => (k, Some(val.to_owned())),
            None => (kv.as_str(), None),
        };
        if crabploy_types::validate_env_key(k).is_err() {
            return Err(format!("--env expects KEY=value or KEY, got {kv:?}"));
        }
        let val = match val {
            Some(x) => x,
            None => std::env::var(k).map_err(|_| {
                format!(
                    "--env {k}: {k} is not set in this shell (write --env {k}=value to give one)"
                )
            })?,
        };
        v.push((k.to_owned(), val));
    }
    Ok(v)
}

/// Insert `id = "<id>"` at the top level of a crabploy.toml, right after `name`, keeping the
/// rest of the file as written (ADR 0045: the first deploy saves the app's stable id here).
fn save_app_id(text: &str, id: &str) -> Option<String> {
    let mut out = String::new();
    let mut inserted = false;
    let mut in_table = false;
    for line in text.lines() {
        let t = line.trim_start();
        if t.starts_with('[') {
            in_table = true;
        }
        if !in_table && !inserted && t.starts_with("name") {
            let rest = t[4..].trim_start();
            if rest.starts_with('=') {
                out.push_str(line);
                out.push('\n');
                out.push_str(&format!("id = \"{id}\"\n"));
                inserted = true;
                continue;
            }
        }
        out.push_str(line);
        out.push('\n');
    }
    inserted.then_some(out)
}

/// From this many published ports on, Docker's helpers (two per port, over 1 MB each) cost more
/// memory than most apps.
const MANY_PORTS: u32 = 100;

/// What to know about how a service is on the network, in one line (ADR 0048).
fn network_note(spec: &crabploy_types::AppSpec) -> Option<String> {
    let docs = format!("{}/game-servers#-host-networking", crabploy_types::DOCS_URL);
    if spec.network.is_some() {
        return Some(format!(
            "{} uses the server's own network. It can reach services on the server's localhost, and only your firewall guards its ports: {docs}",
            spec.name
        ));
    }
    let ports: u32 = spec.host_ports().iter().map(|p| p.count).sum();
    (ports >= MANY_PORTS).then(|| {
        format!(
            "{} publishes {ports} ports, and Docker keeps about {} helper programs running for them. `network = \"host\"` needs none: {docs}",
            spec.name,
            ports * 2
        )
    })
}

async fn deploy(out: &Out, api: &Api, a: &DeployArgs, file: AppFile) -> i32 {
    let had_id = !file.id.is_empty();
    let warnings = if a.dry_run && out.json {
        file.deprecations()
    } else {
        warn_deprecations(out, &a.file, &file)
    };
    let (mut plan, env_files) = match plan_for(out, a, &file) {
        Ok(p) => p,
        Err(code) => return code,
    };
    if !env_files.is_empty() && !out.json && !a.dry_run {
        eprintln!("note: read {}", env_files.join(", "));
    }
    // `--env`: values for this deploy only. They are sent like any value from the environment,
    // so they win over a server env of the same name and are kept only with this deploy (a
    // preview's overrides go away with the preview).
    let flags = match env_flags(a) {
        Ok(f) => f,
        Err(m) => return out.fail("usage", m, None),
    };
    for (k, v) in &flags {
        for svc in &mut plan.services {
            svc.env.insert(k.clone(), v.clone());
            svc.env_not_set.retain(|n| n != k);
        }
        plan.missing.retain(|m| m != k);
    }
    let routes = match routes(a, &plan) {
        Ok(r) => r,
        Err(m) => return out.fail("usage", m, None),
    };
    if !a.dry_run {
        satisfy_from_server(api, &mut plan).await;
    }
    if !plan.missing.is_empty() {
        return fail_missing(out, &a.file, &plan.missing);
    }
    for svc in &plan.services {
        if !svc.env_not_set.is_empty() && !out.json {
            eprintln!(
                "note: not set, so not sent to {}: {}",
                svc.key,
                svc.env_not_set.join(", ")
            );
        }
    }
    if !out.json {
        for note in plan.services.iter().filter_map(|s| network_note(&s.spec)) {
            eprintln!("note: {note}");
        }
    }
    let registry = match (
        std::env::var("CRABPLOY_REGISTRY_USER"),
        std::env::var("CRABPLOY_REGISTRY_PASSWORD"),
    ) {
        (Ok(username), Ok(password)) if !username.is_empty() => {
            Some(RegistryAuth { username, password })
        }
        _ => None,
    };
    let sources_of = |svc: &crate::appfile::PlannedService| -> Vec<String> {
        let mut s: Vec<String> = Vec::new();
        for x in &svc.env_sources {
            if x == "files" {
                s.extend(env_files.iter().cloned());
            } else {
                s.push(x.clone());
            }
        }
        if !flags.is_empty() {
            s.push("--env".into());
        }
        s
    };
    if a.dry_run {
        if !out.json {
            for (svc, r) in plan.services.iter().zip(&routes) {
                if plan.grouped {
                    eprintln!("[{}]", svc.key);
                }
                eprintln!("{}", r.mode.line(&r.image_ref));
                eprintln!("  steps: {}", r.mode.steps().join(" → "));
                let names: Vec<&String> = svc.env.keys().collect();
                eprintln!(
                    "  env: {} ({})",
                    if names.is_empty() {
                        "none".to_owned()
                    } else {
                        names
                            .iter()
                            .map(|s| s.as_str())
                            .collect::<Vec<_>>()
                            .join(", ")
                    },
                    {
                        let s = sources_of(svc);
                        if s.is_empty() {
                            "no sources".to_owned()
                        } else {
                            format!("from {}", s.join(", "))
                        }
                    }
                );
            }
        }
        let describe = |svc: &crate::appfile::PlannedService, r: &Route| {
            serde_json::json!({
                "service": svc.key,
                "app": describe_spec(&spec_for(svc, r)),
                "tag": r.tag,
                "build_mode": r.mode.as_str(),
                "mode_line": r.mode.line(&r.image_ref),
                "steps": r.mode.steps(),
                "env_sources": sources_of(svc),
                "env_names": svc.env.keys().collect::<Vec<_>>(),
                "env_not_set": svc.env_not_set,
                "build": describe_build(svc, r),
            })
        };
        if !out.json {
            eprintln!("Nothing was sent. Run `crabploy deploy` to deploy.");
            return exit::OK;
        }
        if !plan.grouped {
            let mut v = describe(&plan.services[0], &routes[0]);
            let o = v.as_object_mut().expect("an object");
            o.remove("service");
            let mut top = serde_json::json!({
                "ok": true,
                "dry_run": true,
                "env_files": env_files,
                "registry_auth": registry.is_some(),
                "warnings": warnings,
            });
            top.as_object_mut().expect("an object").extend(o.clone());
            out.json_value(&top);
        } else {
            let services: Vec<_> = plan
                .services
                .iter()
                .zip(&routes)
                .map(|(svc, r)| describe(svc, r))
                .collect();
            out.json_value(&serde_json::json!({
                "ok": true,
                "dry_run": true,
                "env_files": env_files,
                "app": plan.app,
                "services": services,
                "registry_auth": registry.is_some(),
                "warnings": warnings,
            }));
        }
        return exit::OK;
    }

    let total = plan.services.len();
    let mut results: Vec<DeployOk> = Vec::new();
    let mut saved_id = had_id;
    for (i, (svc, route)) in plan.services.iter().zip(&routes).enumerate() {
        if plan.grouped {
            if out.json {
                out.json_value(&serde_json::json!({
                    "event": "service", "status": "started", "message": svc.key,
                }));
            } else {
                println!("[{}/{total}] service {}", i + 1, svc.key);
            }
        }
        // First, one line that says where the image is built and how it gets to the server.
        let line = route.mode.line(&route.image_ref);
        if out.json {
            out.json_value(&serde_json::json!({
                "event": "mode",
                "build_mode": route.mode.as_str(),
                "message": line,
                "steps": route.mode.steps(),
            }));
        } else {
            println!("{line}");
        }
        use crate::appfile::BuildMode;
        let spec = spec_for(svc, route);
        let build = match (&svc.build, route.mode) {
            // `build` + `image`: build here, push, and the server pulls it like any image.
            (Some(plan), BuildMode::LocalPush) => {
                if let Err(code) = crate::localbuild::build_and_push(
                    out,
                    api,
                    &svc.spec.name,
                    plan,
                    a.no_cache,
                    &route.image_ref,
                )
                .await
                {
                    return code;
                }
                None
            }
            // `--build local`: build here and upload the image (ADR 0031).
            (Some(plan), BuildMode::LocalUpload) => {
                let id: String = match random_bytes(16) {
                    Ok(b) => b.iter().map(|b| format!("{b:02x}")).collect(),
                    Err(e) => {
                        return out.fail("unexpected", format!("no random numbers: {e}"), None)
                    }
                };
                match crate::localbuild::build_and_upload(
                    out,
                    api,
                    &svc.spec.name,
                    plan,
                    a.no_cache,
                    id,
                )
                .await
                {
                    Ok(req) => Some(req),
                    Err(code) => return code,
                }
            }
            // Build on the server: pack the folder, upload it, then deploy with the id of the
            // upload (ADR 0028).
            (Some(plan), _) => match upload_context(out, api, &svc.spec.name, plan).await {
                Ok(id) => Some(crabploy_types::BuildRequest {
                    context: id,
                    args: plan.args.clone(),
                    no_cache: a.no_cache,
                    image: None,
                }),
                Err(code) => return code,
            },
            (None, _) => None,
        };
        let req = DeployRequest {
            app: spec,
            tag: route.tag.clone(),
            env: svc.env.clone(),
            registry: registry.clone(),
            build,
        };
        let (code, ok) = run_stream(
            out,
            api,
            &format!("/v1/apps/{}/deploys", svc.spec.name),
            &req,
        )
        .await;
        if code != exit::OK {
            if plan.grouped && !out.json {
                eprintln!(
                    "stopped at service {} ({} of {total} done); services before it keep running",
                    svc.key, i
                );
            }
            return code;
        }
        // an older server does not know the key, and publishes the ports like before
        if !out.json
            && svc.spec.network.is_some()
            && ok.as_ref().is_some_and(|o| o.network.is_none())
        {
            eprintln!(
                "note: this server ignored `network = \"host\"` for {}: upgrade it with `crabploy server upgrade`, then deploy again",
                svc.key
            );
        }
        if !saved_id {
            if let Some(id) = ok.iter().map(|o| o.app_id.clone()).find(|s| !s.is_empty()) {
                match std::fs::read_to_string(&a.file) {
                    Ok(text) => match save_app_id(&text, &id) {
                        Some(updated) => match std::fs::write(&a.file, updated) {
                            Ok(()) => {
                                saved_id = true;
                                if !out.json {
                                    eprintln!(
                                        "note: saved the app id in {} (commit it: renaming the app later keeps its data)",
                                        a.file.display()
                                    );
                                }
                            }
                            Err(e) => eprintln!(
                                "note: could not save the app id {id} in {}: {e}",
                                a.file.display()
                            ),
                        },
                        None => eprintln!(
                            "note: the server gave this app the id {id}; add `id = \"{id}\"` to crabploy.toml"
                        ),
                    },
                    Err(e) => eprintln!(
                        "note: could not read {} to save the app id {id}: {e}",
                        a.file.display()
                    ),
                }
            }
        }
        results.extend(ok);
    }
    if plan.grouped {
        if out.json {
            out.json_value(&serde_json::json!({
                "ok": true,
                "app": plan.app,
                "services": results,
            }));
        } else {
            println!("done: {} ({total} services) is up", plan.app);
        }
    }
    exit::OK
}

/// `crabploy config check`: parse, plan (with whatever this shell and the .env files hold),
/// and list deprecated keys with their replacements.
fn config_check(out: &Out, path: &std::path::Path) -> i32 {
    let file = match AppFile::load(path) {
        Ok(f) => f,
        Err(m) => return out.fail("usage", m, None),
    };
    let warnings = file.deprecations();
    let a = DeployArgs {
        tag: "latest".into(),
        file: path.to_path_buf(),
        dry_run: true,
        preview: None,
        ttl: None,
        no_cache: false,
        build_where: None,
        local_build: false,
        env_overrides: Vec::new(),
        env_files: Vec::new(),
    };
    let (plan, _) = match plan_for(out, &a, &file) {
        Ok(p) => p,
        Err(code) => return code,
    };
    let routes = match routes(&a, &plan) {
        Ok(r) => r,
        Err(m) => return out.fail("usage", m, None),
    };
    if out.json {
        let services: Vec<_> = plan
            .services
            .iter()
            .zip(&routes)
            .map(|(s, r)| serde_json::json!({"service": s.key, "build_mode": r.mode.as_str()}))
            .collect();
        out.json_value(&serde_json::json!({
            "ok": true,
            "file": path.display().to_string(),
            "warnings": warnings,
            "needs": plan.missing,
            "services": services,
        }));
        return exit::OK;
    }
    for (s, r) in plan.services.iter().zip(&routes) {
        let line = r.mode.line(&r.image_ref);
        if plan.grouped {
            println!("[{}] {line}", s.key);
        } else {
            println!("{line}");
        }
    }
    if !plan.missing.is_empty() {
        println!(
            "note: not set here (a deploy needs them, or a server env): {}",
            plan.missing.join(", ")
        );
    }
    if warnings.is_empty() {
        println!("{}: ok, nothing deprecated", path.display());
    } else {
        for w in &warnings {
            println!("warning: {w}");
        }
        println!(
            "{}: {} deprecated key{} (still honoured; change them when you can)",
            path.display(),
            warnings.len(),
            if warnings.len() == 1 { "" } else { "s" }
        );
    }
    exit::OK
}

pub(crate) async fn fetch_status(api: &Api) -> Result<StatusResponse, ApiError> {
    api.json(Method::GET, "/v1/status", None::<&()>).await
}

/// The services of the multi-service app `name`, if there is one: `(service key, app name,
/// kind, protected)`, in the order destroy wants them (apps before databases).
pub(crate) fn group_members(st: &StatusResponse, name: &str) -> Vec<AppStatus> {
    let mut m: Vec<AppStatus> = st
        .apps
        .iter()
        .filter(|a| !a.group.is_empty() && a.group == name)
        .cloned()
        .collect();
    m.sort_by(|a, b| (a.kind == "database", &a.name).cmp(&(b.kind == "database", &b.name)));
    m
}

async fn rollback(out: &Out, api: &Api, app: &str, to: Option<String>) -> i32 {
    // a multi-service app: go back with every service that is not a database
    let members = match fetch_status(api).await {
        Ok(st) => group_members(&st, app),
        // the next call would only wait for the same server again
        Err(e @ ApiError::Unreachable(_)) => return api_failure(out, e),
        Err(_) => Vec::new(),
    };
    if members.is_empty() {
        let req = RollbackRequest { to, registry: None };
        return stream_job(out, api, &format!("/v1/apps/{app}/rollback"), &req).await;
    }
    if to.is_some() {
        return out.fail(
            "usage",
            format!("{app} has several services, so --to cannot name one deploy"),
            Some("Roll back one service with its app name (see `crabploy status`), for example `crabploy rollback <service-app> --to <deploy-id>`. `crabploy history` lists the ids."),
        );
    }
    let mut done = 0;
    let mut last_error = exit::OK;
    for m in members.iter().filter(|m| m.kind != "database") {
        if !out.json {
            println!("service {}", m.service);
        }
        let req = RollbackRequest {
            to: None,
            registry: None,
        };
        let (code, _) = run_stream(out, api, &format!("/v1/apps/{}/rollback", m.name), &req).await;
        match code {
            exit::OK => done += 1,
            c => {
                last_error = c;
                if !out.json {
                    eprintln!("service {} was not rolled back", m.service);
                }
            }
        }
    }
    if done == 0 && last_error != exit::OK {
        return last_error;
    }
    if !out.json {
        println!(
            "rolled back {done} service(s) of {app}; databases are never rolled back automatically"
        );
    }
    if last_error != exit::OK {
        last_error
    } else {
        exit::OK
    }
}

#[derive(Serialize)]
struct StatusOut {
    server: String,
    apps: Vec<AppStatus>,
}

async fn status(out: &Out, api: &Api, server_name: &str, only: Option<&str>) -> i32 {
    let mut st: StatusResponse = match fetch_status(api).await {
        Ok(s) => s,
        Err(e) => return api_failure(out, e),
    };
    if let Some(name) = only {
        st.apps
            .retain(|a| a.name == name || (!a.group.is_empty() && a.group == name));
        if st.apps.is_empty() {
            return out.fail(
                code::NOT_FOUND,
                format!("no app named {name}"),
                Some("`crabploy status` lists the apps on this server."),
            );
        }
    }
    if out.json {
        out.json_value(&StatusOut {
            server: server_name.to_owned(),
            apps: st.apps,
        });
        return exit::OK;
    }
    if st.apps.is_empty() {
        println!("Nothing is deployed on {server_name} yet.");
    }
    let line = |a: &AppStatus, label: &str, indent: &str| {
        let health = serde_json::to_value(a.health)
            .ok()
            .and_then(|v| v.as_str().map(str::to_owned))
            .unwrap_or_default();
        println!(
            "{indent}{label}  {}  {}  {}{}",
            health,
            if a.domain.is_empty() { "-" } else { &a.domain },
            a.image,
            if a.protected { "  (protected)" } else { "" }
        );
        if !a.build.is_empty() {
            println!(
                "{indent}  {} an image on the server",
                if a.build == "queued" {
                    "waiting to build"
                } else {
                    "building"
                }
            );
        }
        if !a.needs.is_empty() {
            println!(
                "{indent}  {} needed: its server envs changed ({})",
                a.needs,
                if a.needs == "rebuild" {
                    "`crabploy deploy` rebuilds it"
                } else {
                    "`crabploy restart` applies them"
                }
            );
        }
        if !a.ports.is_empty() {
            println!("{indent}  ports {}", a.ports.join(", "));
        }
        if a.network.is_some() {
            println!("{indent}  network host");
        }
        if !a.preview.is_empty() {
            println!("{indent}  preview {}, expires {}", a.preview, a.expires_at);
        }
    };
    let mut printed_groups: Vec<String> = Vec::new();
    for a in &st.apps {
        if a.group.is_empty() {
            line(a, &a.name, "");
        } else if !printed_groups.contains(&a.group) {
            printed_groups.push(a.group.clone());
            println!("{}", a.group);
            for m in st.apps.iter().filter(|m| m.group == a.group) {
                line(m, &m.service, "  ");
            }
        }
    }
    exit::OK
}

async fn logs(
    out: &Out,
    api: &Api,
    app: &str,
    service: Option<&str>,
    follow: bool,
    lines: usize,
    build: bool,
) -> i32 {
    let members = match fetch_status(api).await {
        Ok(st) => group_members(&st, app),
        Err(e @ ApiError::Unreachable(_)) => return api_failure(out, e),
        Err(_) => Vec::new(),
    };
    let targets: Vec<(String, String)> = if members.is_empty() {
        if service.is_some() {
            return out.fail("usage", format!("{app} is not a multi-service app"), None);
        }
        vec![(app.to_owned(), String::new())]
    } else {
        let picked: Vec<_> = members
            .iter()
            .filter(|m| service.is_none_or(|s| m.service == s))
            .map(|m| (m.name.clone(), m.service.clone()))
            .collect();
        if picked.is_empty() {
            let names: Vec<_> = members.iter().map(|m| m.service.as_str()).collect();
            return out.fail(
                "usage",
                format!("{app} has no service {:?}", service.unwrap_or("")),
                Some(&format!("Its services: {}", names.join(", "))),
            );
        }
        picked
    };
    if follow && targets.len() > 1 {
        return follow_all(out, api, targets, lines).await;
    }
    let quiet = if follow {
        Quiet {
            after: wait::NOTICE,
            text: "(waiting for new log lines. Ctrl+C stops.)",
        }
    } else {
        Quiet {
            after: wait::NOTICE,
            text: "Waiting for the logs. Ctrl+C stops.",
        }
    };
    for (name, label) in &targets {
        let mut any = false;
        let path = if build {
            format!("/v1/apps/{name}/logs?build=1")
        } else {
            format!(
                "/v1/apps/{name}/logs?lines={lines}{}",
                if follow { "&follow=true" } else { "" }
            )
        };
        let r = api
            .stream_lines(Method::GET, &path, None::<&()>, &quiet, |l| {
                any = true;
                if label.is_empty() {
                    println!("{l}");
                } else {
                    println!("{label} | {l}");
                }
            })
            .await;
        if let Err(e) = r {
            return api_failure(out, e);
        }
        if !any && !out.json {
            let what = if build { "build log" } else { "log lines" };
            eprintln!("{name} has no {what} yet.");
        }
    }
    exit::OK
}

/// Follow every service of an app at once, each line prefixed with its service. A service whose
/// log ends or cannot be read says so, and the others go on.
async fn follow_all(out: &Out, api: &Api, targets: Vec<(String, String)>, lines: usize) -> i32 {
    const TEXT: &str = "(following every service. Ctrl+C stops.)";
    wait::say(TEXT);
    let mut streams = tokio::task::JoinSet::new();
    for (name, label) in targets {
        let api = api.clone();
        streams.spawn(async move {
            let quiet = Quiet {
                after: wait::QUIET,
                text: TEXT,
            };
            let path = format!("/v1/apps/{name}/logs?lines={lines}&follow=true");
            let r = api
                .stream_lines(Method::GET, &path, None::<&()>, &quiet, |l| {
                    println!("{label} | {l}")
                })
                .await;
            (label, r)
        });
    }
    let mut worst = exit::OK;
    while let Some(ended) = streams.join_next().await {
        let Ok((label, r)) = ended else {
            worst = exit::UNEXPECTED;
            continue;
        };
        match r {
            Ok(()) if !out.json => {
                eprintln!("{label}: the log ended (that version stopped or was replaced).")
            }
            Ok(()) => {}
            Err(e) => {
                if !out.json {
                    eprintln!("{label}:");
                }
                worst = api_failure(out, e);
            }
        }
    }
    worst
}

async fn extend(out: &Out, api: &Api, app: &str, label: &str, duration: &str) -> i32 {
    let secs = match crabploy_types::parse_ttl(duration) {
        Ok(s) => s,
        Err(m) => return out.fail("usage", m, None),
    };
    if let Err(m) = crabploy_types::validate_preview_label(label) {
        return out.fail("usage", m, None);
    }
    let name = crabploy_types::preview_name(app, label);
    let path = format!("/v1/apps/{name}/extend");
    let r: crabploy_types::ExtendResponse = match api
        .json(
            Method::POST,
            &path,
            Some(&crabploy_types::ExtendRequest { secs }),
        )
        .await
    {
        Ok(r) => r,
        Err(e) => return api_failure(out, e),
    };
    if out.json {
        out.json_value(&r);
        return exit::OK;
    }
    let left = crate::ls::parse_rfc3339(&r.expires_at)
        .map(|t| crate::ls::until(t - crate::ls::now_secs()))
        .unwrap_or_default();
    if r.extended {
        println!(
            "Preview {label} of {app} now expires {} (in {left}).",
            r.expires_at
        );
    } else {
        println!(
            "Preview {label} of {app} already lives longer: it expires {} (in {left}). Nothing changed.",
            r.expires_at
        );
    }
    exit::OK
}

async fn preview_bypass(out: &Out, api: &Api, app: &str, roll: bool) -> i32 {
    let path = if roll {
        format!("/v1/apps/{app}/preview-bypass?roll=1")
    } else {
        format!("/v1/apps/{app}/preview-bypass")
    };
    let r: crabploy_types::PreviewBypassResponse = match api
        .json(Method::POST, &path, Some(&serde_json::json!({})))
        .await
    {
        Ok(r) => r,
        Err(e) => return api_failure(out, e),
    };
    if out.json {
        out.json_value(&r);
        return exit::OK;
    }
    // the secret alone on stdout, so `$(crabploy preview bypass shop)` works in a script
    println!("{}", r.secret);
    let what = if roll {
        "A new bypass secret; the old one no longer works."
    } else if r.created {
        "A new bypass secret."
    } else {
        "The bypass secret."
    };
    eprintln!(
        "{what} Send it as `{}: <secret>` to open {}'s previews without a sign-in.",
        r.header, r.app
    );
    if !r.protect {
        eprintln!("Previews on this server are public right now ([previews] protect = false), so it is not needed.");
    }
    exit::OK
}

async fn cleanup(out: &Out, api: &Api, dry_run: bool) -> i32 {
    let path = if dry_run {
        "/v1/cleanup?dry_run=1"
    } else {
        "/v1/cleanup"
    };
    let r: crabploy_types::CleanupResponse = match api
        .json(Method::POST, path, Some(&serde_json::json!({})))
        .await
    {
        Ok(r) => r,
        Err(e) => return api_failure(out, e),
    };
    if out.json {
        out.json_value(&r);
        return exit::OK;
    }
    if r.previews.is_empty() {
        println!("No expired previews.");
    } else {
        let verb = if r.dry_run { "Would remove" } else { "Removed" };
        for p in &r.previews {
            println!(
                "{verb} {}  (preview {}, expired {})",
                p.name, p.preview, p.expired_at
            );
        }
    }
    exit::OK
}

async fn destroy(cli: &Cli, out: &Out, api: &Api, app: &str, force_protected: bool) -> i32 {
    let members = match fetch_status(api).await {
        Ok(st) => group_members(&st, app),
        // without an answer there is nothing to ask about; a script without --yes is still
        // refused below
        Err(e @ ApiError::Unreachable(_)) if cli.yes || std::io::stdin().is_terminal() => {
            return api_failure(out, e)
        }
        Err(_) => Vec::new(),
    };
    if !members.is_empty() && !force_protected {
        let protected: Vec<&str> = members
            .iter()
            .filter(|m| m.protected)
            .map(|m| m.service.as_str())
            .collect();
        if !protected.is_empty() {
            return out.fail(
                code::PROTECTED,
                format!(
                    "{app} has protected services ({}) and will not be destroyed",
                    protected.join(", ")
                ),
                Some("If you really mean it, run the command again with --force-protected. This also deletes their volumes."),
            );
        }
    }
    if !cli.yes {
        if !std::io::stdin().is_terminal() {
            return out.fail(
                "usage",
                format!("refusing to destroy {app} without --yes in a non-interactive session"),
                Some("Add --yes if you are sure."),
            );
        }
        eprint!("Destroy {app} and its containers? Type the app name to confirm: ");
        let mut answer = String::new();
        if std::io::stdin().read_line(&mut answer).is_err() || answer.trim() != app {
            return out.fail("usage", "not confirmed, nothing was destroyed", None);
        }
    }
    let one = |name: String| {
        format!(
            "/v1/apps/{name}{}",
            if force_protected {
                "?force_protected=1"
            } else {
                ""
            }
        )
    };
    let names: Vec<String> = if members.is_empty() {
        vec![app.to_owned()]
    } else {
        members.iter().map(|m| m.name.clone()).collect()
    };
    for name in &names {
        match api
            .json::<serde_json::Value>(Method::DELETE, &one(name.clone()), None::<&()>)
            .await
        {
            Ok(v) => {
                if out.json && names.len() == 1 {
                    out.json_value(&v);
                }
            }
            Err(e) => return api_failure(out, e),
        }
    }
    if out.json {
        if names.len() > 1 {
            out.json_value(&serde_json::json!({"ok": true, "app": app, "destroyed": names}));
        }
    } else {
        println!("Destroyed {app}.");
    }
    exit::OK
}

// ---------------------------------------------------------------------------------------
// crabploy env init
// ---------------------------------------------------------------------------------------

fn random_bytes(n: usize) -> std::io::Result<Vec<u8>> {
    use std::io::Read;
    let mut buf = vec![0u8; n];
    std::fs::File::open("/dev/urandom")?.read_exact(&mut buf)?;
    Ok(buf)
}

/// One secret from a generator spec: `password:N` (letters and digits), `base64:N` (N random
/// bytes, base64), `base64url:N` (the same, URL-safe alphabet, as Fernet keys use), `hash:N`
/// (N hex characters), `uuid`. `jwt:SECRET:{payload}` is signed from another value, so it is
/// handled by [`sign_jwt`] once the secret exists.
pub fn generate_secret(spec: &str) -> Result<String, String> {
    let (kind, arg) = spec.split_once(':').unwrap_or((spec, ""));
    let n: usize = if arg.is_empty() {
        32
    } else {
        arg.parse().map_err(|_| format!("bad length in {spec:?}"))?
    };
    if n == 0 || n > 1024 {
        return Err(format!("length in {spec:?} must be 1 to 1024"));
    }
    let io = |e: std::io::Error| format!("cannot read random bytes: {e}");
    match kind {
        "password" => {
            const CHARS: &[u8] = b"abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789";
            // 248 is the largest multiple of 62 below 256: dropping bytes above it keeps it uniform
            let mut out = String::new();
            while out.len() < n {
                for b in random_bytes(n * 2).map_err(io)? {
                    if b < 248 && out.len() < n {
                        out.push(CHARS[b as usize % 62] as char);
                    }
                }
            }
            Ok(out)
        }
        "base64" => Ok(b64::encode(&random_bytes(n).map_err(io)?)),
        "base64url" => Ok(b64::encode(&random_bytes(n).map_err(io)?)
            .replace('+', "-")
            .replace('/', "_")),
        "hash" => {
            let bytes = random_bytes(n.div_ceil(2)).map_err(io)?;
            let hex: String = bytes.iter().map(|b| format!("{b:02x}")).collect();
            Ok(hex[..n].to_owned())
        }
        "uuid" => {
            let mut b = random_bytes(16).map_err(io)?;
            b[6] = b[6] & 0x0f | 0x40;
            b[8] = b[8] & 0x3f | 0x80;
            let h: String = b.iter().map(|x| format!("{x:02x}")).collect();
            Ok(format!(
                "{}-{}-{}-{}-{}",
                &h[0..8],
                &h[8..12],
                &h[12..16],
                &h[16..20],
                &h[20..32]
            ))
        }
        _ => Err(format!(
            "unknown generator {spec:?} (use password:N, base64:N, base64url:N, hash:N, uuid or jwt:SECRET:{{payload}})"
        )),
    }
}

/// `jwt:SECRET:{payload}` split into the secret's name and the payload JSON.
fn jwt_spec(spec: &str) -> Option<(&str, &str)> {
    let rest = spec.strip_prefix("jwt:")?;
    let (secret, payload) = rest.split_once(':')?;
    (!secret.is_empty()).then_some((secret, payload))
}

/// HMAC-SHA256 (RFC 2104) on top of `sha2`.
fn hmac_sha256(key: &[u8], msg: &[u8]) -> [u8; 32] {
    use sha2::{Digest, Sha256};
    let mut k = [0u8; 64];
    if key.len() > 64 {
        k[..32].copy_from_slice(&Sha256::digest(key));
    } else {
        k[..key.len()].copy_from_slice(key);
    }
    let pad = |x: u8| k.map(|b| b ^ x);
    let inner = Sha256::new()
        .chain_update(pad(0x36))
        .chain_update(msg)
        .finalize();
    Sha256::new()
        .chain_update(pad(0x5c))
        .chain_update(inner)
        .finalize()
        .into()
}

fn b64url(data: &[u8]) -> String {
    b64::encode(data)
        .trim_end_matches('=')
        .replace('+', "-")
        .replace('/', "_")
}

/// An HS256 JWT over `payload` (a JSON object), signed with `secret`. `iat` defaults to `now`
/// and `exp` to ten years later, so a token made at install time keeps working.
pub fn sign_jwt(secret: &str, payload: &str, now: u64) -> Result<String, String> {
    let mut claims: serde_json::Map<String, serde_json::Value> = serde_json::from_str(payload)
        .map_err(|e| format!("the jwt payload must be a JSON object: {e}"))?;
    claims.entry("iat").or_insert(now.into());
    claims
        .entry("exp")
        .or_insert((now + 10 * 365 * 24 * 3600).into());
    let head = b64url(br#"{"alg":"HS256","typ":"JWT"}"#);
    let body = b64url(serde_json::Value::Object(claims).to_string().as_bytes());
    let signing = format!("{head}.{body}");
    let sig = b64url(&hmac_sha256(secret.as_bytes(), signing.as_bytes()));
    Ok(format!("{signing}.{sig}"))
}

fn shell_quote(v: &str) -> String {
    format!("'{}'", v.replace('\'', "'\\''"))
}

fn env_cmd(out: &Out, action: &EnvAction) -> i32 {
    let EnvAction::Init { file, set } = action else {
        unreachable!("only `env init` is local");
    };
    let dir = file
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("."));
    let vars_path = dir.join("vars.toml");
    let vars_text = match std::fs::read_to_string(&vars_path) {
        Ok(t) => t,
        Err(e) => {
            return out.fail(
                "usage",
                format!("cannot read {}: {e}", vars_path.display()),
                Some("`crabploy env init` reads the inputs and secrets a template needs from vars.toml next to crabploy.toml."),
            )
        }
    };
    let env_path = dir.join(".env");
    let existing = std::fs::read_to_string(&env_path)
        .map(|t| parse_dotenv(&t))
        .unwrap_or_default();
    let label = vars_path.display().to_string();
    let app = std::fs::read_to_string(file).unwrap_or_default();
    let command = "crabploy env init";
    let env = match template_env(&vars_text, &label, &app, &existing, set, command) {
        Ok(e) => e,
        Err((m, hint)) => return out.fail("usage", m, hint.as_deref()),
    };
    for w in &env.warnings {
        eprintln!("warning: {w}");
    }
    if let Err(e) = write_private(&env_path, &env.text) {
        return out.fail(
            code::INTERNAL,
            format!("cannot write {}: {e}", env_path.display()),
            None,
        );
    }
    if out.json {
        out.json_value(&serde_json::json!({
            "ok": true,
            "file": env_path.display().to_string(),
            "generated": env.generated,
            "kept": env.kept,
            "set": env.set,
            "warnings": env.warnings,
        }));
    } else {
        println!(
            "Wrote {} ({} generated, {} kept, {} set).",
            env_path.display(),
            env.generated.len(),
            env.kept.len(),
            env.set.len()
        );
        println!("Keep it out of git; it holds your secrets.");
    }
    exit::OK
}

/// The `.env` a template needs, and where each value came from (names only).
pub(crate) struct TemplateEnv {
    pub text: String,
    pub generated: Vec<String>,
    pub kept: Vec<String>,
    pub set: Vec<String>,
    pub warnings: Vec<String>,
}

/// The settings of a crabploy.toml that hold `${name}`, other than `domain`. The server replaces
/// `domain = "auto"` with a generated name, but in any other setting it would stay "auto".
fn settings_with(app: &str, name: &str) -> Vec<String> {
    let mut keys: Vec<String> = app
        .lines()
        .filter(|l| l.contains(&format!("${{{name}}}")) || l.contains(&format!("${{{name}:")))
        .filter_map(|l| l.split_once('='))
        .map(|(k, _)| k.trim().trim_matches('"').to_owned())
        .filter(|k| k != "domain" && !k.starts_with('#'))
        .collect();
    keys.sort();
    keys.dedup();
    keys
}

/// Work out a template's `.env` from its `vars.toml`, its crabploy.toml (`app`), the values
/// already in `.env` and the `--set` flags. Writes nothing. `command` is what the hint for a missing input tells the
/// person to run again. The error is a message and a hint.
pub(crate) fn template_env(
    vars_text: &str,
    vars_label: &str,
    app: &str,
    existing: &std::collections::BTreeMap<String, String>,
    set: &[String],
    command: &str,
) -> Result<TemplateEnv, (String, Option<String>)> {
    let vars: toml::Value =
        toml::from_str(vars_text).map_err(|e| (format!("{vars_label}: {e}"), None))?;
    let mut given = std::collections::BTreeMap::new();
    for kv in set {
        match kv.split_once('=') {
            Some((k, v)) if !k.is_empty() => {
                given.insert(k.to_owned(), v.to_owned());
            }
            _ => {
                return Err((format!("--set expects NAME=value, got {kv:?}"), None));
            }
        }
    }
    let mut result = existing.clone();
    let (mut generated, mut kept, mut set_now) = (Vec::new(), Vec::new(), Vec::new());
    let mut missing = Vec::new();
    let mut missing_names: Vec<String> = Vec::new();
    // secrets: generated once, then kept (a database password must not change on redeploy)
    let mut tokens = Vec::new();
    if let Some(gen) = vars.get("generate").and_then(|g| g.as_table()) {
        for (name, spec) in gen {
            let Some(spec) = spec.as_str() else {
                return Err((format!("generate.{name} must be a string"), None));
            };
            if let Some(v) = given.get(name) {
                result.insert(name.clone(), v.clone());
                set_now.push(name.clone());
            } else if let Some(token) = jwt_spec(spec) {
                tokens.push((name.clone(), token)); // signed below, once its secret exists
            } else if existing.contains_key(name) {
                kept.push(name.clone());
            } else {
                match generate_secret(spec) {
                    Ok(v) => {
                        result.insert(name.clone(), v);
                        generated.push(name.clone());
                    }
                    Err(m) => return Err((format!("generate.{name}: {m}"), None)),
                }
            }
        }
    }
    // tokens signed with a secret: made again only when that secret is new or was just set,
    // so a token always matches the secret next to it
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    for (name, (secret, payload)) in tokens {
        let fresh_secret = given.contains_key(secret) || generated.iter().any(|n| n == secret);
        if existing.contains_key(&name) && !fresh_secret {
            kept.push(name);
            continue;
        }
        let Some(key) = result.get(secret).or_else(|| given.get(secret)) else {
            return Err((
                format!(
                    "generate.{name}: it is signed with {secret}, which vars.toml does not define"
                ),
                None,
            ));
        };
        match sign_jwt(key, payload, now) {
            Ok(v) => {
                result.insert(name.clone(), v);
                generated.push(name);
            }
            Err(m) => return Err((format!("generate.{name}: {m}"), None)),
        }
    }
    if let Some(inputs) = vars.get("inputs").and_then(|g| g.as_table()) {
        for (name, def) in inputs {
            if vars.get("generate").and_then(|g| g.get(name)).is_some() {
                continue;
            }
            if let Some(v) = given.get(name) {
                result.insert(name.clone(), v.clone());
                set_now.push(name.clone());
            } else if existing.contains_key(name) {
                kept.push(name.clone());
            } else if def
                .get("required")
                .and_then(|r| r.as_bool())
                .unwrap_or(false)
            {
                let why = def
                    .get("description")
                    .and_then(|d| d.as_str())
                    .unwrap_or("");
                missing.push(format!("{name} ({why})"));
                missing_names.push(name.clone());
            }
        }
    }
    if !missing.is_empty() {
        // the exact command to run; a domain that is only a route can be `auto` (a generated
        // address, no DNS)
        let sets: Vec<String> = missing_names
            .iter()
            .map(|n| {
                let auto = n.contains("DOMAIN") && settings_with(app, n).is_empty();
                let v = if auto { "auto" } else { "..." };
                format!("--set {n}={v}")
            })
            .collect();
        // what was already given stays in the command, so it can be run as printed
        let given = set.iter().map(|kv| format!("--set {}", shell_word(kv)));
        let all: Vec<String> = given.chain(sets).collect();
        return Err((
            format!("these inputs are required: {}", missing.join("; ")),
            Some(format!("Run: {command} {}", all.join(" "))),
        ));
    }
    for k in given.keys() {
        if !result.contains_key(k) {
            result.insert(k.clone(), given[k].clone());
            set_now.push(k.clone());
        }
    }
    let mut text = String::from("# Written by `crabploy env init`. Secrets are kept on re-runs.\n");
    for (k, v) in &result {
        text.push_str(&format!("{k}={}\n", shell_quote(v)));
    }
    let warnings = result
        .iter()
        .filter(|(_, v)| *v == crabploy_types::AUTO_DOMAIN)
        .filter_map(|(k, _)| {
            let keys = settings_with(app, k);
            (!keys.is_empty()).then(|| {
                format!(
                    "{k}=auto only works for the address: {} would say \"auto\". Set {k} to the real hostname instead.",
                    keys.join(", ")
                )
            })
        })
        .collect();
    Ok(TemplateEnv {
        text,
        generated,
        kept,
        set: set_now,
        warnings,
    })
}

/// A word as a shell needs it typed: quoted only when it has to be.
pub(crate) fn shell_word(v: &str) -> String {
    let plain = |c: char| c.is_ascii_alphanumeric() || "-_=.,/:@%+".contains(c);
    if !v.is_empty() && v.chars().all(plain) {
        v.to_owned()
    } else {
        shell_quote(v)
    }
}

pub(crate) fn write_private(path: &std::path::Path, text: &str) -> std::io::Result<()> {
    #[cfg(unix)]
    {
        use std::io::Write;
        use std::os::unix::fs::OpenOptionsExt;
        let mut f = std::fs::OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .mode(0o600)
            .open(path)?;
        f.write_all(text.as_bytes())
    }
    #[cfg(not(unix))]
    {
        std::fs::write(path, text)
    }
}

#[cfg(test)]
mod secret_tests {
    use super::*;

    #[test]
    fn hmac_matches_rfc_4231() {
        let hex = |b: [u8; 32]| b.iter().map(|x| format!("{x:02x}")).collect::<String>();
        assert_eq!(
            hex(hmac_sha256(b"Jefe", b"what do ya want for nothing?")),
            "5bdcc146bf60754e6a042426089575c75a003f089d2739839dec58b964ec3843"
        );
        // a key longer than the block is hashed first (test case 6)
        assert_eq!(
            hex(hmac_sha256(
                &[0xaa; 131],
                b"Test Using Larger Than Block-Size Key - Hash Key First"
            )),
            "60e431591ee0b67f0d8a26aacbf5b77f8e0bc6213728c5140546040f0ee37f54"
        );
    }

    // expected tokens computed independently with Python's hmac and base64 modules
    #[test]
    fn jwt_is_signed_with_the_secret_and_defaults_its_times() {
        let secret = "super-secret-jwt-token-with-32-chars";
        assert_eq!(
            sign_jwt(secret, r#"{"role":"anon","exp":2000000000}"#, 1_700_000_000).unwrap(),
            "eyJhbGciOiJIUzI1NiIsInR5cCI6IkpXVCJ9.eyJleHAiOjIwMDAwMDAwMDAsImlhdCI6MTcwMDAwMDAwMCwicm9sZSI6ImFub24ifQ.6m4ayRRXGZ0Zb0C74b1bujQQBn6Kf1A2UscjWG-2ZBk" // gitleaks:allow (a test vector signed with a made-up secret)
        );
        assert_eq!(
            sign_jwt(secret, r#"{"role":"service_role"}"#, 1_700_000_000).unwrap(),
            "eyJhbGciOiJIUzI1NiIsInR5cCI6IkpXVCJ9.eyJleHAiOjIwMTUzNjAwMDAsImlhdCI6MTcwMDAwMDAwMCwicm9sZSI6InNlcnZpY2Vfcm9sZSJ9.hxXIGhrqaZ_1vfwYtdUILj4lPmzJxca9JOMXX83PWA4" // gitleaks:allow (a test vector signed with a made-up secret)
        );
        assert!(sign_jwt(secret, "not json", 0).is_err());
    }

    #[test]
    fn base64url_keys_use_the_url_safe_alphabet() {
        let k = generate_secret("base64url:32").unwrap();
        assert_eq!(k.len(), 44, "{k}");
        assert!(
            k.chars()
                .all(|c| c.is_ascii_alphanumeric() || "-_=".contains(c)),
            "{k}"
        );
        assert!(jwt_spec("jwt:JWT_SECRET:{\"role\":\"anon\"}").is_some());
        assert!(jwt_spec("jwt:32").is_none());
    }
}
