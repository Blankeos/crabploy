//! The look of every page Crabploy renders on the server side, outside the dashboard: the
//! proxy's own answers when it cannot hand a request to an app (nothing deployed on a host, an
//! app restarting or not answering, a certificate on its way), and the daemon's pages (GitHub
//! setup, the CLI's sign-in approval page; `crabployd::pages`). One layout and one stylesheet,
//! built from the dashboard's tokens (ui/src/styles/tokens.css): its colours, type, spacing
//! scale and controls, light and dark.
//!
//! - A page body is a column of blocks with one gap between them (`--stack-gap`): no block sets
//!   its own margins, so nothing ends up touching its neighbour.
//! - Buttons go in `<div class="actions">`, a section's gap below the text that explains them.
//! - A command is a block of its own ([`command`]), with a Copy button; code inside a sentence is
//!   `<code>`, a small chip.
//! - Fields are 16px or more (iOS zooms into smaller ones), buttons 44px tall, long values wrap.
//!
//! crabployd's test `server_pages` keeps a copy of every page and
//! `ui/scripts/check-server-pages.mjs` checks their layout on a phone (`just server-pages-check`).

use hyper::StatusCode;

/// The pixel crab of the dashboard's top bar.
const CRAB_SVG: &str = "<svg class=\"mark\" width=\"26\" height=\"16\" viewBox=\"0 0 13 8\" aria-hidden=\"true\" shape-rendering=\"crispEdges\"><path fill=\"currentColor\" d=\"M2 0h1v1h-1zM10 0h1v1h-1zM1 1h1v1h-1zM11 1h1v1h-1zM0 2h2v1h-2zM4 2h1v1h-1zM8 2h1v1h-1zM11 2h2v1h-2zM0 3h1v1h-1zM3 3h7v1h-7zM12 3h1v1h-1zM2 4h9v1h-9zM1 5h11v1h-11zM2 6h1v1h-1zM4 6h1v1h-1zM8 6h1v1h-1zM10 6h1v1h-1zM1 7h1v1h-1zM3 7h1v1h-1zM9 7h1v1h-1zM11 7h1v1h-1z\"/></svg>";

/// The stylesheet. Colours, type, sizes and the spacing scale are the dashboard's
/// (ui/src/styles/tokens.css, checked by the test `page_tokens_match_the_dashboard`). No fonts
/// here: a page served on an app's host must not ask that host for them, so the daemon's pages
/// add them ([`FONTS_CSS`]) and the proxy's use the system's.
pub const CSS: &str = "\
:root{color-scheme:light;\
--color-ground:#fbf5ec;--color-ground-2:#f5ecdf;--color-ink:#2a1f17;--color-ink-2:#6e6158;--color-line:rgba(42,31,23,0.1);--color-line-2:rgba(42,31,23,0.18);\
--color-brand:#c2381f;--color-btn:#2a1f17;--color-btn-ink:#fbf5ec;--color-focus:#2a1f17;\
--font-sans:'Rethink Sans',ui-sans-serif,system-ui,sans-serif;--font-mono:'Fragment Mono',ui-monospace,Menlo,monospace;\
--text-sm:13px;--text-base:15px;--text-control:16px;--text-xl:22px;--text-2xl:28px;--radius-sm:6px;--radius-md:10px;\
--space-1:4px;--space-2:8px;--space-3:12px;--space-4:16px;--space-6:24px;--space-8:32px;--space-12:48px;\
--stack-gap:var(--space-4);--section-gap:var(--space-6);--inline-gap:var(--space-2);--size-control:44px}\
@media (prefers-color-scheme:dark){:root{color-scheme:dark;\
--color-ground:#17110d;--color-ground-2:#211913;--color-ink:#f2e8dc;--color-ink-2:#b6a89b;--color-line:rgba(242,232,220,0.1);--color-line-2:rgba(242,232,220,0.18);\
--color-brand:#ff7d5b;--color-btn:#f2e8dc;--color-btn-ink:#17110d;--color-focus:#f2e8dc}}\
*{box-sizing:border-box}\
html{-webkit-text-size-adjust:100%;text-size-adjust:100%}\
body{margin:0;background:var(--color-ground);color:var(--color-ink);font-family:var(--font-sans);font-size:var(--text-control);line-height:1.5}\
.page{max-width:28rem;margin:0 auto;padding:var(--space-12) var(--space-4);display:flex;flex-direction:column;gap:var(--stack-gap)}\
.top{display:flex;align-items:center;gap:var(--inline-gap);margin-bottom:var(--stack-gap);font-weight:600}\
.mark{color:var(--color-brand);flex:none}\
h1,p,form,ul,pre{margin:0}\
h1{font-size:var(--text-xl);line-height:1.3;overflow-wrap:anywhere}\
p,li{overflow-wrap:anywhere}\
.muted{color:var(--color-ink-2);font-size:var(--text-base)}\
.host{font-family:var(--font-mono);font-size:var(--text-base);overflow-wrap:anywhere}\
code{font-family:var(--font-mono);font-size:0.875em;overflow-wrap:anywhere;background:var(--color-ground-2);border-radius:var(--radius-sm);padding:0.1em 0.35em;box-decoration-break:clone;-webkit-box-decoration-break:clone}\
.cmd{display:flex;align-items:flex-start;gap:var(--inline-gap);padding:var(--space-1) var(--space-1) var(--space-1) var(--space-4);background:var(--color-ground-2);border:1px solid var(--color-line);border-radius:var(--radius-md)}\
.cmd pre{flex:1;min-width:0;padding:var(--space-2) 0;font-family:var(--font-mono);font-size:var(--text-sm);line-height:1.6;white-space:pre-wrap;overflow-wrap:anywhere}\
.cmd code{background:none;padding:0;border-radius:0;font-size:inherit}\
.cmd .w{white-space:nowrap}\
.code{font-family:var(--font-mono);font-size:var(--text-2xl);letter-spacing:0.08em;padding:var(--space-4) 0;border-top:1px solid var(--color-line);border-bottom:1px solid var(--color-line);text-align:center}\
form{display:flex;flex-direction:column;gap:var(--space-3)}\
.actions{display:flex;flex-direction:column;gap:var(--inline-gap);margin-top:calc(var(--section-gap) - var(--stack-gap))}\
.button,button{display:block;width:100%;min-height:var(--size-control);padding:var(--space-3) var(--space-4);border:0;border-radius:var(--radius-md);background:var(--color-btn);color:var(--color-btn-ink);font:inherit;font-weight:600;text-align:center;text-decoration:none;cursor:pointer}\
button.copy{flex:none;width:auto;min-width:4.5rem;padding:0 var(--space-3);background:transparent;color:var(--color-ink-2);font-size:var(--text-sm);font-weight:600;border-radius:var(--radius-sm)}\
button.copy:hover{color:var(--color-ink)}\
input{width:100%;min-height:var(--size-control);padding:var(--space-2) var(--space-3);border:1px solid var(--color-line-2);border-radius:var(--radius-md);background:transparent;color:inherit;font-family:var(--font-mono);font-size:20px;text-transform:uppercase}\
.button:focus-visible,button:focus-visible,input:focus-visible{outline:2px solid var(--color-focus);outline-offset:2px}\
";

/// The dashboard's two typefaces, for pages served on the daemon's own host (it serves them at
/// `/fonts/`).
pub const FONTS_CSS: &str = "\
@font-face{font-family:'Rethink Sans';src:url(/fonts/rethink-sans-latin-wght-normal.woff2) format('woff2');font-weight:400 800;font-display:swap}\
@font-face{font-family:'Fragment Mono';src:url(/fonts/fragment-mono-latin-400-normal.woff2) format('woff2');font-weight:400;font-display:swap}";

/// `s` safe inside HTML text and attribute values.
pub fn escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            c => out.push(c),
        }
    }
    out
}

/// A whole page: `title` in the tab; `head` (trusted: styles, a script, a refresh) at the end
/// of `<head>`; `body` (trusted HTML, its values already escaped) under the crab.
pub fn document(title: &str, head: &str, body: &str) -> String {
    format!(
        "<!doctype html><html lang=\"en\"><head><meta charset=\"utf-8\">\
<meta name=\"viewport\" content=\"width=device-width, initial-scale=1\"><meta name=\"robots\" content=\"noindex\">\
<title>{} · Crabploy</title><style>{CSS}</style>{head}</head>\
<body><main class=\"page\"><div class=\"top\">{CRAB_SVG}<span>crabploy</span></div>{body}</main></body></html>",
        escape(title)
    )
}

/// A command to type, as a block of its own with a Copy button (the daemon's pages carry the
/// script that makes it copy).
pub fn command(cmd: &str) -> String {
    // A narrow screen wraps it between words, not inside a flag like `--repo`; a word too long
    // for the line (an address) may still break.
    let words: Vec<String> = cmd
        .split(' ')
        .map(|w| {
            if w.chars().count() <= 24 {
                format!("<span class=\"w\">{}</span>", escape(w))
            } else {
                escape(w)
            }
        })
        .collect();
    format!(
        "<div class=\"cmd\"><pre><code>{}</code></pre><button type=\"button\" class=\"copy\" aria-label=\"Copy the command\">Copy</button></div>",
        words.join(" ")
    )
}

/// Why the proxy answered a request itself instead of an app.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Problem {
    /// No app has this host.
    NoApp,
    /// The host's app has no route for this path.
    NoRoute,
    /// The app's container stopped and is not back yet.
    Restarting,
    /// The host is HTTPS only and its certificate is not ready (a plain-HTTP request).
    CertificatePending,
    /// The app closed the connection or refused it.
    NotAnswering,
    /// The app did not send its response headers in time.
    TooSlow,
    /// A preview that needs a sign-in, asked without one by something that is not a page load
    /// (a form post, a script). Page loads are sent to sign in instead (ADR 0043).
    SignInRequired,
    /// The sign-in link back to a preview was used, expired, or is for another address.
    SignInLinkExpired,
}

impl Problem {
    pub const ALL: [Problem; 8] = [
        Problem::NoApp,
        Problem::NoRoute,
        Problem::Restarting,
        Problem::CertificatePending,
        Problem::NotAnswering,
        Problem::TooSlow,
        Problem::SignInRequired,
        Problem::SignInLinkExpired,
    ];

    pub fn status(self) -> StatusCode {
        match self {
            Problem::NoApp | Problem::NoRoute => StatusCode::NOT_FOUND,
            Problem::Restarting | Problem::CertificatePending => StatusCode::SERVICE_UNAVAILABLE,
            Problem::NotAnswering => StatusCode::BAD_GATEWAY,
            Problem::TooSlow => StatusCode::GATEWAY_TIMEOUT,
            Problem::SignInRequired => StatusCode::UNAUTHORIZED,
            Problem::SignInLinkExpired => StatusCode::FORBIDDEN,
        }
    }

    /// The short answer for scripts and health checks (anything that does not ask for HTML).
    pub fn text(self) -> &'static str {
        match self {
            Problem::NoApp => "no app is configured for this host\n",
            Problem::NoRoute => "no route of this app matches the path\n",
            Problem::Restarting => "this app is restarting; try again in a few seconds\n",
            Problem::CertificatePending => {
                "this host is served over HTTPS only, and its certificate is not ready yet\n"
            }
            Problem::NotAnswering => "the app did not answer\n",
            Problem::TooSlow => "the app took too long to answer\n",
            Problem::SignInRequired => {
                "this preview needs a sign-in (or the app's preview bypass header)\n"
            }
            Problem::SignInLinkExpired => "this sign-in link has expired\n",
        }
    }

    /// A short name, for file names and logs.
    pub fn name(self) -> &'static str {
        match self {
            Problem::NoApp => "no-app",
            Problem::NoRoute => "no-route",
            Problem::Restarting => "restarting",
            Problem::CertificatePending => "certificate-pending",
            Problem::NotAnswering => "not-answering",
            Problem::TooSlow => "too-slow",
            Problem::SignInRequired => "sign-in-required",
            Problem::SignInLinkExpired => "sign-in-link-expired",
        }
    }

    /// The page for a browser, for a request to `host`. It is public on every host pointed at
    /// the server, so it says nothing about the server: no links, no versions, no addresses.
    pub fn page(self, host: &str) -> String {
        let (title, line) = match self {
            Problem::NoApp => (
                "Nothing deployed here",
                "If this is a preview, it may still be building, or it was removed when its pull request closed.",
            ),
            Problem::NoRoute => (
                "Nothing here",
                "The app on this address has nothing at this path.",
            ),
            Problem::Restarting => (
                "This app is restarting",
                "It should be back in a few seconds. This page tries again by itself.",
            ),
            Problem::CertificatePending => (
                "Securing this address",
                "This site is served over HTTPS only, and its certificate is still on its way. Try again in a minute.",
            ),
            Problem::NotAnswering => (
                "This app is not answering",
                "It may be starting up, or it stopped. Try again in a moment.",
            ),
            Problem::TooSlow => (
                "This app took too long to answer",
                "Try again in a moment.",
            ),
            Problem::SignInRequired => (
                "Sign-in required",
                "This is a preview. Open its address again to sign in.",
            ),
            Problem::SignInLinkExpired => (
                "This sign-in link has expired",
                "Open the preview's address again to get a new one.",
            ),
        };
        // the restarting page reloads itself, like its Retry-After says
        let head = if self == Problem::Restarting {
            "<meta http-equiv=\"refresh\" content=\"5\">"
        } else {
            ""
        };
        document(
            title,
            head,
            &format!(
                "<h1>{title}</h1><p class=\"host\">{}</p><p class=\"muted\">{line}</p>",
                escape(host)
            ),
        )
    }
}

/// Whether a request's `Accept` header asks for an HTML page (a browser), rather than whatever
/// a script or a health check takes.
pub fn wants_html(accept: Option<&str>) -> bool {
    accept.is_some_and(|a| {
        a.split(',').any(|part| {
            let mut it = part.split(';');
            let ty = it.next().unwrap_or("").trim();
            let refused = it.any(|p| {
                p.trim()
                    .strip_prefix("q=")
                    .is_some_and(|q| q.trim().parse::<f32>().is_ok_and(|q| q <= 0.0))
            });
            ty.eq_ignore_ascii_case("text/html") && !refused
        })
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Every `--name:value` a stylesheet sets, the same however it is written (spaces and
    /// quote marks aside).
    fn vars(css: &str) -> Vec<(String, String)> {
        css.split(['{', ';'])
            .filter_map(|d| d.trim().strip_prefix("--"))
            .filter_map(|d| d.split_once(':'))
            .map(|(k, v)| {
                let v = v
                    .split('}')
                    .next()
                    .unwrap_or("")
                    .trim()
                    .replace([' ', '\n'], "");
                (k.trim().to_owned(), v.replace('"', "'"))
            })
            .collect()
    }

    /// `s` without its comments, which may span lines.
    fn uncommented(s: &str) -> String {
        let mut out = String::new();
        let mut rest = s;
        while let Some(i) = rest.find("/*") {
            out.push_str(&rest[..i]);
            rest = rest[i..].split_once("*/").map_or("", |(_, r)| r);
        }
        out + rest
    }

    #[test]
    fn page_tokens_match_the_dashboard() {
        let tokens = std::fs::read_to_string(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../ui/src/styles/tokens.css"
        ))
        .expect("the dashboard's tokens");
        let tokens = uncommented(&tokens);
        let (light_css, dark_css) = CSS
            .split_once("@media (prefers-color-scheme:dark)")
            .unwrap();
        let (light_tokens, rest) = tokens
            .split_once("@media (prefers-color-scheme: dark)")
            .unwrap();
        let dark_tokens = rest.split("\n}\n").next().unwrap();
        let (light_tokens, dark_tokens) = (vars(light_tokens), vars(dark_tokens));
        for (ours, theirs, theme) in [
            (vars(light_css), &light_tokens, "light"),
            (vars(dark_css), &dark_tokens, "dark"),
        ] {
            assert!(ours.len() >= 10, "{theme}: {ours:?}");
            for (k, v) in ours {
                let found = theirs.iter().find(|(tk, _)| *tk == k);
                assert_eq!(
                    found.map(|(_, tv)| tv.as_str()),
                    Some(v.as_str()),
                    "--{k} ({theme}) differs from ui/src/styles/tokens.css"
                );
            }
        }
    }

    #[test]
    fn a_page_escapes_its_title_and_keeps_its_body() {
        let page = document("<b>", "", "<h1>Hi</h1>");
        assert!(page.contains("<title>&lt;b&gt; · Crabploy</title>"));
        assert!(page.contains("<main class=\"page\">"));
        assert!(page.contains("<h1>Hi</h1></main>"));
    }

    #[test]
    fn a_command_is_escaped_and_has_a_copy_button() {
        let c = command("crabploy env set A='<x>'");
        assert!(
            c.contains("<span class=\"w\">A=&#39;&lt;x&gt;&#39;</span>"),
            "{c}"
        );
        assert!(!c.contains("<x>"));
        assert!(c.contains("class=\"copy\""));
    }

    #[test]
    fn browsers_get_a_page_and_scripts_get_text() {
        let browser = "text/html,application/xhtml+xml,application/xml;q=0.9,*/*;q=0.8";
        assert!(wants_html(Some(browser)));
        assert!(wants_html(Some("TEXT/HTML")));
        for other in [
            None,
            Some("*/*"),
            Some("application/json"),
            Some("text/plain"),
            Some("text/html;q=0"),
            Some("text/htmlx"),
        ] {
            assert!(!wants_html(other), "{other:?}");
        }
    }

    #[test]
    fn problem_pages_name_the_host_escaped_and_nothing_about_the_server() {
        for p in Problem::ALL {
            let page = p.page("<evil>.example.com");
            assert!(page.contains("&lt;evil&gt;.example.com"), "{page}");
            assert!(!page.contains("<evil>"));
            assert!(!page.contains("href="), "no links: {page}");
            assert!(!page.contains("<script"), "no script: {page}");
            assert!(p.text().ends_with('\n'));
        }
        assert!(Problem::NoApp
            .page("pr-7.shop.example.com")
            .contains("Nothing deployed here"));
    }
}
