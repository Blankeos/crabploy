//! The pages the daemon renders itself, outside the dashboard: GitHub setup (ADR 0037), the
//! CLI's sign-in approval page (ADR 0032) and the pages around them. Their layout and stylesheet
//! are the ones the proxy's own pages use, built from the dashboard's tokens
//! ([`crabploy_proxy::page`]); these add the dashboard's fonts (served at `/fonts/`) and the
//! small script behind the Copy button of a command ([`command`]).
//!
//! The daemon's test `server_pages` keeps a copy of every page and `ui/scripts/check-server-pages.mjs`
//! checks their layout on a phone (`just server-pages-check`).

use bytes::Bytes;
use http_body_util::{BodyExt, Full};
use hyper::header::{CACHE_CONTROL, CONTENT_TYPE};
use hyper::{Response, StatusCode};
use sha2::{Digest, Sha256};

use crate::api::ApiBody;
use crate::oidc::html_escape;

pub use crabploy_proxy::page::command;

/// The Copy button of a command: copies its text and says "Copied" for a moment; where the
/// clipboard is out of reach (plain HTTP, an old browser), it selects the text instead.
const COPY_JS: &str = "document.addEventListener('click',function(e){\
var b=e.target.closest&&e.target.closest('.cmd .copy');if(!b){return;}\
var c=b.parentNode.querySelector('code');\
function pick(){var r=document.createRange();r.selectNodeContents(c);var s=window.getSelection();s.removeAllRanges();s.addRange(r);}\
if(navigator.clipboard&&window.isSecureContext){navigator.clipboard.writeText(c.textContent).then(function(){\
b.textContent='Copied';clearTimeout(b.t);b.t=setTimeout(function(){b.textContent='Copy';},1500);},pick);}else{pick();}\
});";

/// The Content-Security-Policy source that allows [`COPY_JS`] and nothing else.
fn copy_js_hash() -> &'static str {
    static HASH: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    HASH.get_or_init(|| {
        format!(
            "'sha256-{}'",
            crabploy_types::b64::encode(&Sha256::digest(COPY_JS.as_bytes()))
        )
    })
}

/// A whole page: `title` in the tab, `body` (trusted HTML, its values already escaped) under the
/// crab.
pub fn html(title: &str, body: &str) -> String {
    let head = format!(
        "<style>{}</style><script>{COPY_JS}</script>",
        crabploy_proxy::page::FONTS_CSS
    );
    crabploy_proxy::page::document(title, &head, body)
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

/// A message as a page's paragraph. One that ends with a command in backticks ("... run
/// `crabploy user add x`.") shows the command as a block of its own, ready to copy.
pub fn message(msg: &str) -> String {
    let parts: Vec<&str> = msg.split('`').collect();
    if let [lead, cmd, tail] = parts[..] {
        if !cmd.trim().is_empty() && tail.trim_matches(['.', ' ']).is_empty() {
            let lead = lead.trim_end().trim_end_matches(':');
            return format!("<p>{}:</p>{}", html_escape(lead), command(cmd));
        }
    }
    format!("<p>{}</p>", text(msg))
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
        "default-src 'none'; script-src {}; style-src 'unsafe-inline'; font-src 'self'; img-src 'self' data:; form-action 'self'{}; frame-ancestors 'none'; base-uri 'none'",
        copy_js_hash(),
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

    #[test]
    fn backticks_in_a_message_become_code_and_the_rest_is_escaped() {
        assert_eq!(
            text("run `crabploy user add <email>` & retry"),
            "run <code>crabploy user add &lt;email&gt;</code> &amp; retry"
        );
        assert_eq!(text("one ` alone"), "one <code> alone</code>");
    }

    #[test]
    fn a_message_ending_in_a_command_shows_it_as_a_block() {
        assert_eq!(
            message("Ask an Admin to run `crabploy user add a@b.c`."),
            format!(
                "<p>Ask an Admin to run:</p>{}",
                command("crabploy user add a@b.c")
            )
        );
        assert_eq!(
            message("use `a` or `b`"),
            "<p>use <code>a</code> or <code>b</code></p>"
        );
        assert_eq!(message("no <code>"), "<p>no &lt;code&gt;</p>");
    }

    #[test]
    fn the_policy_allows_exactly_the_copy_script() {
        let page = html("t", &command("crabploy git repos"));
        assert!(page.contains(&format!("<script>{COPY_JS}</script>")));
        let r = response(StatusCode::OK, "t", "", None);
        let csp = r.headers()["content-security-policy"].to_str().unwrap();
        assert!(
            csp.contains(&format!("script-src {}", copy_js_hash())),
            "{csp}"
        );
        assert!(!csp.contains("unsafe-inline';") || csp.contains("style-src 'unsafe-inline'"));
        assert!(!csp.contains("script-src 'unsafe-inline'"));
    }
}
