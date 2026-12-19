//! Email over SMTP (ADR 0042): optional. With `SMTP_HOST` and `SMTP_FROM` in `server.env` the
//! server sends account emails (verify, invite, password reset, security notices) and failure
//! alerts; without them nothing is sent and every email feature quietly isn't offered.
//!
//! A small SMTP client of our own, like the Docker and S3 clients: connect, `EHLO`, `STARTTLS`
//! (or TLS from the first byte on port 465), `AUTH PLAIN` or `AUTH LOGIN`, one message, `QUIT`.
//! It never sends a password over a connection that is not encrypted, and it never falls back to
//! plain text when the server does not offer `STARTTLS`. The only exception is `SMTP_TLS=none`,
//! which `server.env` accepts for a loopback address only (a local relay, or a test catcher).
//!
//! Messages are `multipart/alternative`: a plain-text part and a small HTML part in the
//! Crabploy look, both base64, with `Auto-Submitted: auto-generated`.

use std::sync::Arc;
use std::time::Duration;

use tokio::io::{AsyncBufReadExt, AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt, BufReader};
use tokio::net::TcpStream;

use crate::oidc::html_escape;

/// How the connection to the SMTP server is encrypted.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TlsMode {
    /// TLS from the first byte (port 465).
    Tls,
    /// Plain first, then `STARTTLS`, which the server must offer (port 587 or 25).
    StartTls,
    /// No encryption: a relay on this machine only (`server.env` refuses it for other hosts).
    None,
}

impl TlsMode {
    pub fn parse(s: &str) -> Option<Self> {
        match s.trim().to_ascii_lowercase().as_str() {
            "tls" | "ssl" | "implicit" => Some(Self::Tls),
            "starttls" => Some(Self::StartTls),
            "none" | "off" => Some(Self::None),
            _ => None,
        }
    }
    pub fn name(self) -> &'static str {
        match self {
            Self::Tls => "tls",
            Self::StartTls => "starttls",
            Self::None => "none",
        }
    }
}

/// The SMTP settings from `server.env`.
#[derive(Clone, PartialEq, Eq)]
pub struct Smtp {
    pub host: String,
    pub port: u16,
    pub tls: TlsMode,
    pub user: Option<String>,
    pub password: Option<String>,
    /// `SMTP_FROM` as written: `crabploy@example.com` or `Crabploy <crabploy@example.com>`.
    pub from: String,
}

impl std::fmt::Debug for Smtp {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Smtp")
            .field("host", &self.host)
            .field("port", &self.port)
            .field("tls", &self.tls)
            .field("user", &self.user)
            .field("password", &self.password.as_ref().map(|_| "(hidden)"))
            .field("from", &self.from)
            .finish()
    }
}

impl Smtp {
    /// The bare address in `SMTP_FROM`.
    pub fn from_address(&self) -> &str {
        from_address(&self.from)
    }
}

/// The address in `Name <a@b>` or `a@b`.
pub fn from_address(from: &str) -> &str {
    match (from.rfind('<'), from.rfind('>')) {
        (Some(a), Some(b)) if a < b => from[a + 1..b].trim(),
        _ => from.trim(),
    }
}

/// Whether a host is this machine: the only place `SMTP_TLS=none` may send to.
pub fn is_loopback(host: &str) -> bool {
    let h = host.trim_start_matches('[').trim_end_matches(']');
    h.eq_ignore_ascii_case("localhost")
        || h.parse::<std::net::IpAddr>()
            .map(|ip| ip.is_loopback())
            .unwrap_or(false)
}

/// Check the values and build the settings. `Ok(None)`: email is not set up.
pub fn settings(get: impl Fn(&str) -> Option<String>) -> Result<Option<Smtp>, String> {
    let host = get("SMTP_HOST");
    let from = get("SMTP_FROM");
    let others = ["SMTP_PORT", "SMTP_USER", "SMTP_PASSWORD", "SMTP_TLS"];
    let (host, from) = match (host, from) {
        (None, None) => {
            if let Some(k) = others.iter().find(|k| get(k).is_some()) {
                return Err(format!(
                    "{k} is set without SMTP_HOST and SMTP_FROM: email needs both"
                ));
            }
            return Ok(None);
        }
        (Some(_), None) => return Err("SMTP_HOST is set without SMTP_FROM".into()),
        (None, Some(_)) => return Err("SMTP_FROM is set without SMTP_HOST".into()),
        (Some(h), Some(f)) => (h, f),
    };
    if host
        .chars()
        .any(|c| c.is_whitespace() || c == '/' || c == '@')
    {
        return Err(format!(
            "SMTP_HOST should be a host name like smtp.example.com, not {host:?}"
        ));
    }
    if from.chars().any(|c| c == '\r' || c == '\n')
        || crabploy_types::valid_email(&from_address(&from).to_lowercase()).is_err()
    {
        return Err(
            "SMTP_FROM should be an address, like crabploy@example.com or \"Crabploy <crabploy@example.com>\""
                .into(),
        );
    }
    let tls = match get("SMTP_TLS") {
        Some(t) => TlsMode::parse(&t)
            .ok_or_else(|| format!("SMTP_TLS should be tls, starttls or none, not {t:?}"))?,
        None => match get("SMTP_PORT").as_deref() {
            Some("465") => TlsMode::Tls,
            _ => TlsMode::StartTls,
        },
    };
    let port = match get("SMTP_PORT") {
        Some(p) => p
            .parse::<u16>()
            .ok()
            .filter(|p| *p > 0)
            .ok_or_else(|| format!("SMTP_PORT should be a port number, not {p:?}"))?,
        None => match tls {
            TlsMode::Tls => 465,
            TlsMode::StartTls => 587,
            TlsMode::None => 25,
        },
    };
    if tls == TlsMode::None && !is_loopback(&host) {
        return Err(format!(
            "SMTP_TLS=none is only for a relay on this machine (localhost), not {host}: use tls or starttls"
        ));
    }
    let (user, password) = match (get("SMTP_USER"), get("SMTP_PASSWORD")) {
        (Some(u), Some(p)) => (Some(u), Some(p)),
        (None, None) => (None, None),
        (Some(_), None) => return Err("SMTP_USER is set without SMTP_PASSWORD".into()),
        (None, Some(_)) => return Err("SMTP_PASSWORD is set without SMTP_USER".into()),
    };
    Ok(Some(Smtp {
        host,
        port,
        tls,
        user,
        password,
        from,
    }))
}

/// One email.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Message {
    pub to: String,
    pub subject: String,
    pub text: String,
    pub html: String,
}

// ---------------------------------------------------------------------------------------------
// The message itself
// ---------------------------------------------------------------------------------------------

/// Standard base64 with padding.
pub fn base64(data: &[u8]) -> String {
    const T: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(data.len().div_ceil(3) * 4);
    for chunk in data.chunks(3) {
        let n = (chunk[0] as u32) << 16
            | (*chunk.get(1).unwrap_or(&0) as u32) << 8
            | *chunk.get(2).unwrap_or(&0) as u32;
        out.push(T[(n >> 18) as usize & 63] as char);
        out.push(T[(n >> 12) as usize & 63] as char);
        out.push(if chunk.len() > 1 {
            T[(n >> 6) as usize & 63] as char
        } else {
            '='
        });
        out.push(if chunk.len() > 2 {
            T[n as usize & 63] as char
        } else {
            '='
        });
    }
    out
}

/// base64 in lines of 76, as MIME wants.
fn base64_lines(data: &[u8]) -> String {
    let b = base64(data);
    let mut out = String::with_capacity(b.len() + b.len() / 76 * 2 + 2);
    for (i, c) in b.chars().enumerate() {
        if i > 0 && i % 76 == 0 {
            out.push_str("\r\n");
        }
        out.push(c);
    }
    out
}

/// A header value: as is when it is plain ASCII, else RFC 2047 encoded.
fn header_text(s: &str) -> String {
    let clean: String = s.chars().filter(|c| *c != '\r' && *c != '\n').collect();
    if clean.is_ascii() {
        clean
    } else {
        format!("=?UTF-8?B?{}?=", base64(clean.as_bytes()))
    }
}

/// `Sat, 19 Dec 2026 10:02:11 +0000`.
fn rfc5322_date(secs: i64) -> String {
    jiff::Timestamp::from_second(secs)
        .map(|t| t.strftime("%a, %d %b %Y %H:%M:%S +0000").to_string())
        .unwrap_or_else(|_| "Thu, 01 Jan 1970 00:00:00 +0000".into())
}

/// The whole message as sent after `DATA` (CRLF lines, before dot-stuffing).
pub fn build(from: &str, msg: &Message, now: i64, id: &str) -> String {
    let boundary = format!("crabploy-{id}");
    let domain = from_address(from)
        .rsplit_once('@')
        .map(|(_, d)| d)
        .unwrap_or("crabploy");
    let mut out = String::new();
    for (k, v) in [
        ("From", header_text(from)),
        ("To", header_text(&msg.to)),
        ("Subject", header_text(&msg.subject)),
        ("Date", rfc5322_date(now)),
        ("Message-ID", format!("<{id}@{domain}>")),
        ("MIME-Version", "1.0".into()),
        ("Auto-Submitted", "auto-generated".into()),
        (
            "Content-Type",
            format!("multipart/alternative; boundary=\"{boundary}\""),
        ),
    ] {
        out.push_str(&format!("{k}: {v}\r\n"));
    }
    out.push_str("\r\n");
    out.push_str(&text_part(&boundary, "plain", &msg.text));
    out.push_str(&text_part(&boundary, "html", &msg.html));
    out.push_str(&format!("--{boundary}--\r\n"));
    out
}

/// One text part of a multipart message, base64 with CRLF lines.
fn text_part(boundary: &str, kind: &str, body: &str) -> String {
    format!(
        "--{boundary}\r\nContent-Type: text/{kind}; charset=utf-8\r\nContent-Transfer-Encoding: base64\r\n\r\n{}\r\n",
        base64_lines(body.replace("\r\n", "\n").replace('\n', "\r\n").as_bytes())
    )
}

/// Lines starting with a dot get another one (RFC 5321 4.5.2).
fn dot_stuff(data: &str) -> String {
    data.split("\r\n")
        .map(|l| {
            if l.starts_with('.') {
                format!(".{l}")
            } else {
                l.to_owned()
            }
        })
        .collect::<Vec<_>>()
        .join("\r\n")
}

// ---------------------------------------------------------------------------------------------
// What the emails look like
// ---------------------------------------------------------------------------------------------

/// The Crabploy mark for emails: a PNG at twice its shown size (mail apps do not show SVG), on
/// the public docs site. One place to change when the site moves to its final domain.
pub const LOGO_URL: &str =
    "https://crabploy.carloantonioct.workers.dev/static/brand/crabploy-mark-red-email@2x.png";

/// A button in an email: a link that looks like the dashboard's.
pub struct Action<'a> {
    pub label: &'a str,
    pub url: &'a str,
}

/// Text with `code` spans, split into (is code, text). An unclosed backtick stays as written.
fn spans(s: &str) -> Vec<(bool, String)> {
    let parts: Vec<&str> = s.split('`').collect();
    let mut out: Vec<(bool, String)> = parts
        .iter()
        .enumerate()
        .map(|(i, p)| (i % 2 == 1, (*p).to_owned()))
        .collect();
    if parts.len().is_multiple_of(2) {
        // an odd number of backticks: the last one opens nothing
        let (_, last) = out.pop().expect("at least two parts");
        let (_, before) = out.pop().expect("at least two parts");
        out.push((false, format!("{before}`{last}")));
    }
    out
}

/// The plain-text part's version of a line: commands without their backticks.
fn plain_inline(s: &str) -> String {
    spans(s).into_iter().map(|(_, t)| t).collect()
}

/// The HTML version of a line: escaped, commands in `<code>`, and domain names and email
/// addresses outside code kept from turning into links (mail apps link any `name.tld`).
fn html_inline(s: &str, code_bg: &str) -> String {
    spans(s)
        .into_iter()
        .map(|(code, t)| {
            if code {
                format!(
                    "<code class=\"cp-code\" style=\"font-family:ui-monospace,SFMono-Regular,Menlo,Consolas,monospace;font-size:0.875em;background:{code_bg};padding:2px 6px;border-radius:6px;-webkit-box-decoration-break:clone;box-decoration-break:clone;\">{}</code>",
                    html_escape(&t)
                )
            } else {
                no_autolink(&html_escape(&t))
            }
        })
        .collect()
}

/// A zero-width non-joiner before each `.` and `@` of a host name or an email address, so mail apps
/// do not link it. It reads the same; a real link is always a button or an `<a>`.
fn no_autolink(escaped: &str) -> String {
    fn is_name(w: &str) -> bool {
        let domain = match w.rsplit_once('@') {
            Some((local, d)) if !local.is_empty() => d,
            Some(_) => return false,
            None => w,
        };
        let labels: Vec<&str> = domain.split('.').collect();
        labels.len() >= 2
            && labels
                .iter()
                .all(|l| !l.is_empty() && l.chars().all(|c| c.is_ascii_alphanumeric() || c == '-'))
            && labels
                .last()
                .is_some_and(|t| t.len() >= 2 && t.chars().all(|c| c.is_ascii_alphabetic()))
    }
    fn word(w: &str, out: &mut String) {
        let core = w.trim_end_matches(['.', '-']);
        if is_name(core) {
            out.push_str(&core.replace('.', "&#8204;.").replace('@', "&#8204;@"));
            out.push_str(&w[core.len()..]);
        } else {
            out.push_str(w);
        }
    }
    let mut out = String::with_capacity(escaped.len());
    let mut w = String::new();
    for c in escaped.chars() {
        if c.is_ascii_alphanumeric() || matches!(c, '.' | '@' | '-' | '_' | '+') {
            w.push(c);
        } else {
            word(&w, &mut out);
            w.clear();
            out.push(c);
        }
    }
    word(&w, &mut out);
    out
}

/// An email in the Crabploy look: the mark, a heading, paragraphs, at most one button, and a
/// muted footer. `paragraphs` and `footer` are plain text (escaped here) in which `code` marks a
/// command. The plain-text part says the same, with the link written out. Light by default; mail
/// apps that honour `prefers-color-scheme` get the dark colours.
pub fn compose(
    to: &str,
    subject: &str,
    heading: &str,
    paragraphs: &[String],
    action: Option<Action<'_>>,
    footer: &str,
) -> Message {
    let mut text = format!("{}\n\n", plain_inline(heading));
    for p in paragraphs {
        text.push_str(&plain_inline(p));
        text.push_str("\n\n");
    }
    if let Some(a) = &action {
        text.push_str(&format!("{}: {}\n\n", a.label, a.url));
    }
    text.push_str("-- \n");
    text.push_str(&plain_inline(footer));
    text.push('\n');

    let ink = "#2a1f17";
    let muted = "#6e6158";
    let ground = "#fbf5ec";
    let code_bg = "rgba(42,31,23,0.07)";
    let font = "'Rethink Sans',-apple-system,BlinkMacSystemFont,'Segoe UI',Roboto,Helvetica,Arial,sans-serif";
    let dark = "@media (prefers-color-scheme: dark){\
.cp-ground{background:#17120e !important;}\
.cp-ink{color:#f3ebe1 !important;}\
.cp-muted,.cp-muted a{color:#a8998c !important;}\
.cp-button{background:#f3ebe1 !important;color:#17120e !important;}\
.cp-code{background:rgba(243,235,225,0.1) !important;}\
.cp-rule{border-top-color:rgba(243,235,225,0.14) !important;}}";
    let mut html = format!(
        "<!doctype html><html lang=\"en\"><head><meta charset=\"utf-8\"><meta name=\"viewport\" content=\"width=device-width, initial-scale=1\">\
<meta name=\"color-scheme\" content=\"light dark\"><meta name=\"supported-color-schemes\" content=\"light dark\">\
<title>{title}</title><style>{dark}</style></head>\
<body class=\"cp-ground\" style=\"margin:0;padding:0;background:{ground};\">\
<div class=\"cp-ground\" style=\"background:{ground};\">\
<div class=\"cp-ink\" style=\"max-width:480px;margin:0 auto;padding:40px 24px;font-family:{font};font-size:16px;line-height:1.5;color:{ink};\">\
<table role=\"presentation\" cellpadding=\"0\" cellspacing=\"0\" border=\"0\" style=\"border-collapse:collapse;margin:0 0 32px;\"><tr>\
<td style=\"padding:0 10px 0 0;vertical-align:middle;\"><img src=\"{LOGO_URL}\" width=\"26\" height=\"16\" alt=\"Crabploy\" style=\"display:block;border:0;outline:none;\"></td>\
<td class=\"cp-ink\" style=\"vertical-align:middle;font-family:{font};font-size:17px;line-height:16px;font-weight:700;color:{ink};\">crabploy</td></tr></table>\
<h1 class=\"cp-ink\" style=\"font-size:24px;line-height:1.25;font-weight:700;margin:0 0 16px;color:{ink};\">{h}</h1>",
        title = html_escape(subject),
        h = html_inline(heading, code_bg),
    );
    for p in paragraphs {
        html.push_str(&format!(
            "<p class=\"cp-ink\" style=\"margin:0 0 16px;overflow-wrap:anywhere;color:{ink};\">{}</p>",
            html_inline(p, code_bg)
        ));
    }
    if let Some(a) = &action {
        html.push_str(&format!(
            "<p style=\"margin:24px 0 16px;\"><a class=\"cp-button\" href=\"{u}\" style=\"display:inline-block;padding:12px 20px;border-radius:10px;background:{ink};color:{ground};font-weight:600;text-decoration:none;\">{l}</a></p>\
<p class=\"cp-muted\" style=\"margin:0 0 16px;font-size:14px;line-height:1.5;color:{muted};overflow-wrap:anywhere;\">Or open this link: <a href=\"{u}\" style=\"color:{muted};\">{u}</a></p>",
            u = html_escape(a.url),
            l = html_escape(a.label),
        ));
    }
    html.push_str(&format!(
        "<p class=\"cp-muted cp-rule\" style=\"margin:32px 0 0;padding-top:16px;border-top:1px solid rgba(42,31,23,0.12);font-size:14px;line-height:1.5;color:{muted};\">{}</p></div></div></body></html>",
        html_inline(footer, code_bg)
    ));
    Message {
        to: to.to_owned(),
        subject: plain_inline(subject),
        text,
        html,
    }
}

// ---------------------------------------------------------------------------------------------
// Sending
// ---------------------------------------------------------------------------------------------

trait Io: AsyncRead + AsyncWrite + Unpin + Send {}
impl<T: AsyncRead + AsyncWrite + Unpin + Send> Io for T {}

struct Conn {
    io: BufReader<Box<dyn Io>>,
}

const CONNECT_TIMEOUT: Duration = Duration::from_secs(15);
const SEND_TIMEOUT: Duration = Duration::from_secs(60);

impl Conn {
    /// One reply: its code and its text (lines joined). Long or endless replies are cut off.
    async fn reply(&mut self) -> Result<(u16, String), String> {
        let mut text = String::new();
        for _ in 0..100 {
            let mut line = String::new();
            let n = (&mut self.io)
                .take(4096)
                .read_line(&mut line)
                .await
                .map_err(|e| format!("reading from the SMTP server: {e}"))?;
            if n == 0 {
                return Err("the SMTP server closed the connection".into());
            }
            let line = line.trim_end_matches(['\r', '\n']);
            if line.len() < 3 {
                return Err(format!("the SMTP server sent {line:?}"));
            }
            let code: u16 = line[..3]
                .parse()
                .map_err(|_| format!("the SMTP server sent {line:?}"))?;
            if !text.is_empty() {
                text.push('\n');
            }
            text.push_str(line.get(4..).unwrap_or(""));
            if line.as_bytes().get(3) != Some(&b'-') {
                return Ok((code, text));
            }
        }
        Err("the SMTP server's reply is too long".into())
    }

    async fn send_line(&mut self, line: &str) -> Result<(), String> {
        let w = self.io.get_mut();
        w.write_all(line.as_bytes())
            .await
            .and(w.write_all(b"\r\n").await)
            .and(w.flush().await)
            .map_err(|e| format!("writing to the SMTP server: {e}"))
    }

    /// A command and the reply it must get (`want` is the first digit: 2 or 3). `shown` is what
    /// an error calls it (never a password).
    async fn cmd(&mut self, line: &str, want: u16, shown: &str) -> Result<String, String> {
        self.send_line(line).await?;
        let (code, text) = self.reply().await?;
        if code / 100 != want {
            return Err(format!(
                "the SMTP server refused {shown}: {code} {}",
                text.replace('\n', " ")
            ));
        }
        Ok(text)
    }
}

fn tls_config() -> Arc<rustls::ClientConfig> {
    static CFG: std::sync::OnceLock<Arc<rustls::ClientConfig>> = std::sync::OnceLock::new();
    CFG.get_or_init(|| {
        let mut roots = rustls::RootCertStore::empty();
        roots.extend(webpki_roots::TLS_SERVER_ROOTS.iter().cloned());
        #[allow(deprecated)]
        let provider = Arc::new(rustls::crypto::ring::default_provider());
        Arc::new(
            rustls::ClientConfig::builder_with_provider(provider)
                .with_safe_default_protocol_versions()
                .expect("tls versions")
                .with_root_certificates(roots)
                .with_no_client_auth(),
        )
    })
    .clone()
}

async fn wrap_tls(host: &str, io: Box<dyn Io>) -> Result<Box<dyn Io>, String> {
    let name = rustls::pki_types::ServerName::try_from(host.to_owned())
        .map_err(|_| format!("{host} is not a valid name for TLS"))?;
    let tls = tokio_rustls::TlsConnector::from(tls_config())
        .connect(name, io)
        .await
        .map_err(|e| format!("TLS with {host} failed: {e}"))?;
    Ok(Box::new(tls))
}

/// Send one email. `helo` is the name this server gives itself (its host).
pub async fn send(smtp: &Smtp, helo: &str, msg: &Message) -> Result<(), String> {
    if crabploy_types::valid_email(&msg.to.to_lowercase()).is_err() {
        return Err(format!("{:?} is not an email address", msg.to));
    }
    let id = crate::util::random_hex(12);
    let data = build(&smtp.from, msg, crate::util::now_secs(), &id);
    tokio::time::timeout(SEND_TIMEOUT, transact(smtp, helo, &msg.to, &data))
        .await
        .map_err(|_| format!("the SMTP server {} did not finish in time", smtp.host))?
}

async fn transact(smtp: &Smtp, helo: &str, to: &str, data: &str) -> Result<(), String> {
    let tcp = tokio::time::timeout(
        CONNECT_TIMEOUT,
        TcpStream::connect((smtp.host.as_str(), smtp.port)),
    )
    .await
    .map_err(|_| format!("could not reach {}:{} in time", smtp.host, smtp.port))?
    .map_err(|e| format!("could not reach {}:{}: {e}", smtp.host, smtp.port))?;
    let mut io: Box<dyn Io> = Box::new(tcp);
    if smtp.tls == TlsMode::Tls {
        io = wrap_tls(&smtp.host, io).await?;
    }
    let mut c = Conn {
        io: BufReader::new(io),
    };
    let (code, text) = c.reply().await?;
    if code != 220 {
        return Err(format!("the SMTP server said {code} {text}"));
    }
    let helo = if helo.is_empty() { "crabploy" } else { helo };
    let mut caps = c.cmd(&format!("EHLO {helo}"), 2, "EHLO").await?;
    if smtp.tls == TlsMode::StartTls {
        if !has_cap(&caps, "STARTTLS") {
            return Err(format!(
                "{} does not offer STARTTLS, so nothing was sent. Use SMTP_TLS=tls (port 465) if it speaks TLS from the start.",
                smtp.host
            ));
        }
        c.cmd("STARTTLS", 2, "STARTTLS").await?;
        // nothing may be buffered before TLS starts
        if !c.io.buffer().is_empty() {
            return Err("the SMTP server sent data before TLS started".into());
        }
        let plain = c.io.into_inner();
        c = Conn {
            io: BufReader::new(wrap_tls(&smtp.host, plain).await?),
        };
        caps = c.cmd(&format!("EHLO {helo}"), 2, "EHLO").await?;
    }
    if let (Some(user), Some(pass)) = (&smtp.user, &smtp.password) {
        let auth = caps
            .lines()
            .find_map(|l| {
                let l = l.trim();
                l.strip_prefix("AUTH ")
                    .or_else(|| l.strip_prefix("AUTH="))
                    .map(str::to_ascii_uppercase)
            })
            .unwrap_or_default();
        if auth.split_whitespace().any(|m| m == "PLAIN") || auth.is_empty() {
            let token = base64(format!("\0{user}\0{pass}").as_bytes());
            c.cmd(
                &format!("AUTH PLAIN {token}"),
                2,
                "the user name or password",
            )
            .await?;
        } else if auth.split_whitespace().any(|m| m == "LOGIN") {
            c.cmd("AUTH LOGIN", 3, "AUTH LOGIN").await?;
            c.cmd(&base64(user.as_bytes()), 3, "the user name").await?;
            c.cmd(&base64(pass.as_bytes()), 2, "the user name or password")
                .await?;
        } else {
            return Err(format!(
                "{} offers no sign-in method Crabploy speaks (PLAIN or LOGIN): {auth}",
                smtp.host
            ));
        }
    }
    c.cmd(
        &format!("MAIL FROM:<{}>", smtp.from_address()),
        2,
        "the sender (SMTP_FROM)",
    )
    .await?;
    c.cmd(
        &format!("RCPT TO:<{to}>"),
        2,
        &format!("the recipient {to}"),
    )
    .await?;
    c.cmd("DATA", 3, "DATA").await?;
    let body = dot_stuff(data);
    let w = c.io.get_mut();
    w.write_all(body.as_bytes())
        .await
        .map_err(|e| format!("writing to the SMTP server: {e}"))?;
    if !body.ends_with("\r\n") {
        w.write_all(b"\r\n").await.map_err(|e| e.to_string())?;
    }
    c.cmd(".", 2, "the message").await?;
    // the message is accepted; say goodbye politely, but a slow goodbye is not a failure
    if c.send_line("QUIT").await.is_ok() {
        let _ = tokio::time::timeout(Duration::from_secs(2), c.reply()).await;
    }
    Ok(())
}

fn has_cap(caps: &str, name: &str) -> bool {
    caps.lines().any(|l| {
        l.split_whitespace()
            .next()
            .is_some_and(|w| w.eq_ignore_ascii_case(name))
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;

    fn get<'a>(m: &'a BTreeMap<&'a str, &'a str>) -> impl Fn(&str) -> Option<String> + 'a {
        move |k| m.get(k).map(|v| v.to_string())
    }

    #[test]
    fn settings_need_a_host_and_a_from_and_pick_tls_from_the_port() {
        assert_eq!(settings(get(&BTreeMap::new())).unwrap(), None);
        let s = settings(get(&BTreeMap::from([
            ("SMTP_HOST", "smtp.example.com"),
            ("SMTP_FROM", "Crabploy <crabploy@example.com>"),
        ])))
        .unwrap()
        .unwrap();
        assert_eq!((s.port, s.tls), (587, TlsMode::StartTls));
        assert_eq!(s.from_address(), "crabploy@example.com");
        let s = settings(get(&BTreeMap::from([
            ("SMTP_HOST", "smtp.example.com"),
            ("SMTP_FROM", "a@example.com"),
            ("SMTP_PORT", "465"),
            ("SMTP_USER", "u"),
            ("SMTP_PASSWORD", "p"),
        ])))
        .unwrap()
        .unwrap();
        assert_eq!((s.port, s.tls), (465, TlsMode::Tls));
        assert!(
            !format!("{s:?}").contains("\"p\""),
            "the password is never printed"
        );
        for (pairs, says) in [
            (vec![("SMTP_HOST", "h.example.com")], "SMTP_FROM"),
            (vec![("SMTP_FROM", "a@example.com")], "SMTP_HOST"),
            (vec![("SMTP_PORT", "587")], "SMTP_PORT"),
            (
                vec![
                    ("SMTP_HOST", "h.example.com"),
                    ("SMTP_FROM", "not an address"),
                ],
                "SMTP_FROM",
            ),
            (
                vec![
                    ("SMTP_HOST", "h.example.com"),
                    ("SMTP_FROM", "a@example.com"),
                    ("SMTP_USER", "u"),
                ],
                "SMTP_PASSWORD",
            ),
            (
                vec![
                    ("SMTP_HOST", "h.example.com"),
                    ("SMTP_FROM", "a@example.com"),
                    ("SMTP_TLS", "none"),
                ],
                "localhost",
            ),
            (
                vec![
                    ("SMTP_HOST", "h.example.com"),
                    ("SMTP_FROM", "a@example.com"),
                    ("SMTP_PORT", "seventy"),
                ],
                "SMTP_PORT",
            ),
        ] {
            let m: BTreeMap<_, _> = pairs.into_iter().collect();
            let e = settings(get(&m)).unwrap_err();
            assert!(e.contains(says), "{e}");
        }
        // a relay on this machine may skip TLS
        let s = settings(get(&BTreeMap::from([
            ("SMTP_HOST", "127.0.0.1"),
            ("SMTP_FROM", "a@example.com"),
            ("SMTP_TLS", "none"),
            ("SMTP_PORT", "2525"),
        ])))
        .unwrap()
        .unwrap();
        assert_eq!((s.port, s.tls), (2525, TlsMode::None));
    }

    #[test]
    fn base64_matches_the_standard() {
        assert_eq!(base64(b""), "");
        assert_eq!(base64(b"f"), "Zg==");
        assert_eq!(base64(b"fo"), "Zm8=");
        assert_eq!(base64(b"foo"), "Zm9v");
        assert_eq!(base64(b"\0user\0pass"), "AHVzZXIAcGFzcw==");
        assert_eq!(base64(&[0xfb, 0xff]), "+/8=");
    }

    #[test]
    fn a_message_has_both_parts_safe_headers_and_survives_dot_stuffing() {
        let msg = compose(
            "ana@example.com",
            "Verify your email \u{2713}",
            "Verify your email",
            &["Hi <there> & welcome.".into()],
            Some(Action {
                label: "Verify",
                url: "https://deploy.example.com/verify-email?token=abc",
            }),
            "Sent by deploy.example.com",
        );
        assert!(msg.html.contains("Hi &lt;there&gt; &amp; welcome."));
        assert!(msg
            .text
            .contains("Verify: https://deploy.example.com/verify-email?token=abc"));
        let data = build(
            "Crabploy <crabploy@example.com>",
            &msg,
            1_797_000_000,
            "abc123",
        );
        assert!(data.contains("From: Crabploy <crabploy@example.com>\r\n"));
        assert!(data.contains("Subject: =?UTF-8?B?"), "{data}");
        assert!(data.contains("Message-ID: <abc123@example.com>\r\n"));
        assert!(data.contains("Auto-Submitted: auto-generated\r\n"));
        assert!(data.contains("Content-Type: text/plain; charset=utf-8"));
        assert!(data.contains("Content-Type: text/html; charset=utf-8"));
        // the mark is a hosted PNG with its size set, so the layout holds when images are off
        assert!(LOGO_URL.starts_with("https://") && LOGO_URL.ends_with(".png"));
        assert!(msg.html.contains(&format!(
            "<img src=\"{LOGO_URL}\" width=\"26\" height=\"16\" alt=\"Crabploy\""
        )));
        assert!(data.lines().all(|l| l.len() <= 998));
        // a header cannot be split by a newline in a value
        let evil = Message {
            to: "a@example.com".into(),
            subject: "hi\r\nBcc: x@example.com".into(),
            text: "t".into(),
            html: "h".into(),
        };
        assert!(!build("a@example.com", &evil, 0, "x").contains("\r\nBcc:"));
        assert_eq!(dot_stuff(".a\r\nb\r\n..c"), "..a\r\nb\r\n...c");
    }

    #[test]
    fn commands_are_code_and_names_do_not_become_links() {
        let msg = compose(
            "ana@example.com",
            "shop is down",
            "shop is down",
            &["Ask ana@example.com about deploy.example.com. `crabploy logs shop.example.com` shows why, at 0.5% load.".into()],
            None,
            "Sent by `crabployd email test` on deploy.example.com.",
        );
        // the text part reads as written, without backticks
        assert!(msg.text.contains(
            "Ask ana@example.com about deploy.example.com. crabploy logs shop.example.com shows why, at 0.5% load."
        ));
        assert!(msg
            .text
            .contains("Sent by crabployd email test on deploy.example.com."));
        assert!(!msg.text.contains('`'));
        // in HTML a command is code, kept whole so it can be copied
        assert!(msg.html.contains(">crabploy logs shop.example.com</code>"));
        assert!(msg.html.contains(">crabployd email test</code> on deploy"));
        assert!(!msg.html.contains('`'));
        // names outside code cannot be auto-linked; numbers are left alone
        let before_code = msg.html.split("<code").next().unwrap();
        for name in ["ana@example.com", "deploy.example.com", "example.com"] {
            assert!(!before_code.contains(name), "{name} would be linked");
        }
        assert!(msg.html.contains("ana&#8204;@example&#8204;.com"));
        assert!(msg.html.contains("deploy&#8204;.example&#8204;.com."));
        assert!(msg.html.contains("0.5% load"));
        // an unclosed backtick is shown, not swallowed
        let odd = compose("a@example.com", "s", "h", &["a `b".into()], None, "f");
        assert!(odd.text.contains("a `b"));
    }

    #[test]
    fn the_date_header_is_rfc_5322() {
        assert_eq!(rfc5322_date(0), "Thu, 01 Jan 1970 00:00:00 +0000");
    }

    #[test]
    fn only_this_machine_counts_as_loopback() {
        assert!(is_loopback("localhost"));
        assert!(is_loopback("127.0.0.1"));
        assert!(is_loopback("[::1]"));
        assert!(!is_loopback("smtp.example.com"));
        assert!(!is_loopback("10.0.0.1"));
    }
}
