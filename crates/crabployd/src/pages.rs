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
use crate::oidc::{html_escape, Kind};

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

/// A sign-in provider's button: its mark beside the label, the pair centred.
const PROVIDER_CSS: &str = ".provider{display:flex;align-items:center;justify-content:center;gap:var(--inline-gap)}.provider svg{flex:none;width:20px;height:20px}";

/// The providers' marks, the same shapes as the dashboard's (`ui/src/components/ProviderLogo.tsx`):
/// Google's "G" in its own colours, GitHub's in the text colour. Decorative: the label beside
/// them names the provider.
const GOOGLE_MARK: &str = r##"<svg viewBox="0 0 24 24" aria-hidden="true"><path fill="#4285F4" d="M22.56 12.25c0-.78-.07-1.53-.2-2.25H12v4.26h5.92a5.06 5.06 0 0 1-2.2 3.32v2.77h3.57c2.08-1.92 3.27-4.74 3.27-8.1z"/><path fill="#34A853" d="M12 23c2.97 0 5.46-.98 7.28-2.66l-3.57-2.77c-.98.66-2.23 1.06-3.71 1.06-2.86 0-5.29-1.93-6.16-4.53H2.18v2.84A11 11 0 0 0 12 23z"/><path fill="#FBBC05" d="M5.84 14.1A6.6 6.6 0 0 1 5.5 12c0-.73.13-1.44.34-2.1V7.06H2.18A11 11 0 0 0 1 12c0 1.78.43 3.46 1.18 4.94l3.66-2.84z"/><path fill="#EA4335" d="M12 5.38c1.62 0 3.06.56 4.21 1.64l3.15-3.15A10.95 10.95 0 0 0 12 1 11 11 0 0 0 2.18 7.06l3.66 2.84C6.71 7.3 9.14 5.38 12 5.38z"/></svg>"##;
const GITHUB_MARK: &str = r##"<svg viewBox="0 0 24 24" aria-hidden="true"><path fill="currentColor" d="M12 .5a11.5 11.5 0 0 0-3.64 22.41c.58.1.79-.25.79-.56v-2c-3.2.7-3.88-1.37-3.88-1.37-.52-1.33-1.28-1.68-1.28-1.68-1.05-.71.08-.7.08-.7 1.16.08 1.77 1.19 1.77 1.19 1.03 1.77 2.7 1.26 3.36.96.1-.75.4-1.26.73-1.55-2.55-.29-5.24-1.28-5.24-5.69 0-1.26.45-2.28 1.19-3.09-.12-.29-.52-1.46.11-3.05 0 0 .97-.31 3.17 1.18a11 11 0 0 1 5.77 0c2.2-1.49 3.17-1.18 3.17-1.18.63 1.59.23 2.76.11 3.05.74.81 1.19 1.83 1.19 3.09 0 4.42-2.7 5.39-5.26 5.68.41.36.78 1.06.78 2.14v3.17c0 .31.21.67.8.56A11.5 11.5 0 0 0 12 .5z"/></svg>"##;

pub fn provider_mark(kind: Kind) -> &'static str {
    match kind {
        Kind::Google => GOOGLE_MARK,
        Kind::Github => GITHUB_MARK,
    }
}

/// A whole page: `title` in the tab, `body` (trusted HTML, its values already escaped) under the
/// crab.
pub fn html(title: &str, body: &str) -> String {
    let head = format!(
        "<style>{}{PROVIDER_CSS}</style><script>{COPY_JS}</script>",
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

    #[test]
    fn provider_marks_are_the_dashboards_and_stay_decorative() {
        let dashboard = include_str!("../../../ui/src/components/ProviderLogo.tsx");
        for (kind, paths) in [(Kind::Google, 4), (Kind::Github, 1)] {
            let mark = provider_mark(kind);
            assert!(mark.contains("aria-hidden=\"true\""), "{mark}");
            let shapes: Vec<&str> = mark
                .split(" d=\"")
                .skip(1)
                .map(|p| p.split('"').next().unwrap())
                .collect();
            assert_eq!(shapes.len(), paths);
            for d in shapes {
                assert!(dashboard.contains(d), "not in ProviderLogo.tsx: {d}");
            }
        }
    }
}
