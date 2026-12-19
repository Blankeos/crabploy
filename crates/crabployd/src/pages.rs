//! The few pages the daemon renders itself, outside the dashboard: GitHub setup (ADR 0037), the
//! CLI's sign-in approval page (ADR 0032) and the pages around them. One layout and one
//! stylesheet for all of them, built from the dashboard's tokens (ui/src/styles/tokens.css):
//! the same colours, fonts, spacing scale and controls, light and dark.
//!
//! - A page body is a column of blocks with one gap between them (`--stack-gap`): no block sets
//!   its own margins, so nothing ends up touching its neighbour.
//! - Buttons go in `<div class="actions">`, which keeps a section's gap from the text above it.
//!   Text that says what a button does goes above it, not under it.
//! - Fields are 16px or more (iOS zooms into smaller ones), buttons 44px tall, long values wrap.
//!
//! The daemon's test `server_pages` keeps a copy of every page and `ui/scripts/check-server-pages.mjs`
//! checks their layout on a phone (`just server-pages-check`).

use bytes::Bytes;
use http_body_util::{BodyExt, Full};
use hyper::header::{CACHE_CONTROL, CONTENT_TYPE};
use hyper::{Response, StatusCode};

use crate::api::ApiBody;
use crate::oidc::html_escape;

/// The pixel crab of the dashboard's top bar.
const CRAB_SVG: &str = "<svg class=\"mark\" width=\"26\" height=\"16\" viewBox=\"0 0 13 8\" aria-hidden=\"true\" shape-rendering=\"crispEdges\"><path fill=\"currentColor\" d=\"M2 0h1v1h-1zM10 0h1v1h-1zM1 1h1v1h-1zM11 1h1v1h-1zM0 2h2v1h-2zM4 2h1v1h-1zM8 2h1v1h-1zM11 2h2v1h-2zM0 3h1v1h-1zM3 3h7v1h-7zM12 3h1v1h-1zM2 4h9v1h-9zM1 5h11v1h-11zM2 6h1v1h-1zM4 6h1v1h-1zM8 6h1v1h-1zM10 6h1v1h-1zM1 7h1v1h-1zM3 7h1v1h-1zM9 7h1v1h-1zM11 7h1v1h-1z\"/></svg>";

/// The stylesheet. Colours, fonts, sizes and the spacing scale are the dashboard's
/// (ui/src/styles/tokens.css, checked by the test `page_tokens_match_the_dashboard`).
pub const CSS: &str = "\
@font-face{font-family:'Rethink Sans';src:url(/fonts/rethink-sans-latin-wght-normal.woff2) format('woff2');font-weight:400 800;font-display:swap}\
@font-face{font-family:'Fragment Mono';src:url(/fonts/fragment-mono-latin-400-normal.woff2) format('woff2');font-weight:400;font-display:swap}\
:root{color-scheme:light;\
--color-ground:#fbf5ec;--color-ink:#2a1f17;--color-ink-2:#6e6158;--color-line:rgba(42,31,23,0.1);--color-line-2:rgba(42,31,23,0.18);\
--color-brand:#c2381f;--color-btn:#2a1f17;--color-btn-ink:#fbf5ec;--color-focus:#2a1f17;\
--font-sans:'Rethink Sans',ui-sans-serif,system-ui,sans-serif;--font-mono:'Fragment Mono',ui-monospace,Menlo,monospace;\
--text-sm:13px;--text-base:15px;--text-control:16px;--text-xl:22px;--text-2xl:28px;--radius-md:10px;\
--space-1:4px;--space-2:8px;--space-3:12px;--space-4:16px;--space-6:24px;--space-8:32px;--space-12:48px;\
--stack-gap:var(--space-4);--section-gap:var(--space-6);--inline-gap:var(--space-2);--size-control:44px}\
@media (prefers-color-scheme:dark){:root{color-scheme:dark;\
--color-ground:#17110d;--color-ink:#f2e8dc;--color-ink-2:#b6a89b;--color-line:rgba(242,232,220,0.1);--color-line-2:rgba(242,232,220,0.18);\
--color-brand:#ff7d5b;--color-btn:#f2e8dc;--color-btn-ink:#17110d;--color-focus:#f2e8dc}}\
*{box-sizing:border-box}\
html{-webkit-text-size-adjust:100%;text-size-adjust:100%}\
body{margin:0;background:var(--color-ground);color:var(--color-ink);font-family:var(--font-sans);font-size:var(--text-control);line-height:1.5}\
.page{max-width:28rem;margin:0 auto;padding:var(--space-12) var(--space-4);display:flex;flex-direction:column;gap:var(--stack-gap)}\
.top{display:flex;align-items:center;gap:var(--inline-gap);margin-bottom:var(--stack-gap);font-weight:600}\
.mark{color:var(--color-brand);flex:none}\
h1,p,form,ul{margin:0}\
h1{font-size:var(--text-xl);line-height:1.3;overflow-wrap:anywhere}\
p,li{overflow-wrap:anywhere}\
.muted{color:var(--color-ink-2);font-size:var(--text-base)}\
code{font-family:var(--font-mono);font-size:0.875em;overflow-wrap:anywhere}\
.code{font-family:var(--font-mono);font-size:var(--text-2xl);letter-spacing:0.08em;padding:var(--space-4) 0;border-top:1px solid var(--color-line);border-bottom:1px solid var(--color-line);text-align:center}\
form{display:flex;flex-direction:column;gap:var(--space-3)}\
.actions{display:flex;flex-direction:column;gap:var(--inline-gap);margin-top:calc(var(--section-gap) - var(--stack-gap))}\
.button,button{display:block;width:100%;min-height:var(--size-control);padding:var(--space-3) var(--space-4);border:0;border-radius:var(--radius-md);background:var(--color-btn);color:var(--color-btn-ink);font:inherit;font-weight:600;text-align:center;text-decoration:none;cursor:pointer}\
input{width:100%;min-height:var(--size-control);padding:var(--space-2) var(--space-3);border:1px solid var(--color-line-2);border-radius:var(--radius-md);background:transparent;color:inherit;font-family:var(--font-mono);font-size:20px;text-transform:uppercase}\
.button:focus-visible,button:focus-visible,input:focus-visible{outline:2px solid var(--color-focus);outline-offset:2px}\
";

/// A whole page: `title` in the tab, `body` (trusted HTML, its values already escaped) under the
/// crab.
pub fn html(title: &str, body: &str) -> String {
    format!(
        "<!doctype html><html lang=\"en\"><head><meta charset=\"utf-8\">\
<meta name=\"viewport\" content=\"width=device-width, initial-scale=1\"><meta name=\"robots\" content=\"noindex\">\
<title>{} · Crabploy</title><style>{CSS}</style></head>\
<body><main class=\"page\"><div class=\"top\">{CRAB_SVG}<span>crabploy</span></div>{body}</main></body></html>",
        html_escape(title)
    )
}

/// A message for a page: escaped, with `code` in backticks shown as code.
pub fn text(s: &str) -> String {
    html_escape(s)
        .split('`')
        .enumerate()
        .map(|(i, part)| {
            if i % 2 == 1 {
                format!("<code>{part}</code>")
            } else {
                part.to_owned()
            }
        })
        .collect::<Vec<_>>()
        .join("")
}

/// The page as a response: never cached or framed, no scripts. Its forms may only go to this
/// host and to `form_origin` (the approval page's and the GitHub setup page's forms end at the
/// provider).
pub fn response(
    status: StatusCode,
    title: &str,
    body: &str,
    form_origin: Option<&str>,
) -> Response<ApiBody> {
    let csp = format!(
        "default-src 'none'; style-src 'unsafe-inline'; font-src 'self'; img-src 'self' data:; form-action 'self'{}; frame-ancestors 'none'; base-uri 'none'",
        form_origin.map(|o| format!(" {o}")).unwrap_or_default()
    );
    Response::builder()
        .status(status)
        .header(CONTENT_TYPE, "text/html; charset=utf-8")
        .header(CACHE_CONTROL, "no-store")
        .header("x-frame-options", "DENY")
        .header("referrer-policy", "no-referrer")
        .header("content-security-policy", csp)
        .body(Full::new(Bytes::from(html(title, body))).boxed())
        .expect("response")
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Every `--name:value` this stylesheet sets for the light theme, and for the dark one.
    fn vars(css: &str) -> Vec<(String, String)> {
        css.split(['{', ';'])
            .filter_map(|d| d.trim().strip_prefix("--"))
            .filter_map(|d| d.split_once(':'))
            .map(|(k, v)| {
                // the same value however it is written: spaces and quote marks aside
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

    #[test]
    fn page_tokens_match_the_dashboard() {
        let tokens = std::fs::read_to_string(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../ui/src/styles/tokens.css"
        ))
        .expect("the dashboard's tokens");
        let (light_css, dark_css) = CSS
            .split_once("@media (prefers-color-scheme:dark)")
            .unwrap();
        let (light_tokens, rest) = tokens
            .split_once("@media (prefers-color-scheme: dark)")
            .unwrap();
        let dark_tokens = rest.split("\n}\n").next().unwrap();
        // without its comments, which may span lines
        let strip = |s: &str| {
            let mut out = String::new();
            let mut rest = s;
            while let Some(i) = rest.find("/*") {
                out.push_str(&rest[..i]);
                rest = rest[i..].split_once("*/").map_or("", |(_, r)| r);
            }
            out + rest
        };
        let (light_tokens, dark_tokens) = (vars(&strip(light_tokens)), vars(&strip(dark_tokens)));
        for (ours, theirs, theme) in [
            (vars(light_css), &light_tokens, "light"),
            (vars(dark_css), &dark_tokens, "dark"),
        ] {
            assert!(!ours.is_empty());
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
    fn backticks_in_a_message_become_code_and_the_rest_is_escaped() {
        assert_eq!(
            text("run `crabploy user add <email>` & retry"),
            "run <code>crabploy user add &lt;email&gt;</code> &amp; retry"
        );
        assert_eq!(text("one ` alone"), "one <code> alone</code>");
    }

    #[test]
    fn a_page_escapes_its_title_and_keeps_its_body() {
        let page = html("<b>", "<h1>Hi</h1>");
        assert!(page.contains("<title>&lt;b&gt; · Crabploy</title>"));
        assert!(page.contains("<main class=\"page\">"));
        assert!(page.contains("<h1>Hi</h1></main>"));
    }
}
