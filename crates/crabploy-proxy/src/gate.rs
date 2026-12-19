//! Sign-in for previews (ADR 0043): a preview host answers only browsers signed in to this
//! server, or automation that sends the app's bypass secret.
//!
//! Previews live on other hosts than the dashboard, so the dashboard's cookie is never seen here.
//! A browser without access is sent to the dashboard (`/preview-access?to=<url>`); when it is
//! signed in there, the dashboard sends it back to `/_crabploy/auth?token=…` on the preview host
//! with a token that lasts [`TOKEN_SECS`], works once and only on that host. The proxy trades it
//! for a cookie of its own, on that host only, that lasts [`COOKIE_SECS`].
//!
//! Tokens and cookies are HMAC-SHA256 over the host, the expiry and a random nonce, with a key
//! the daemon derives from its master key: nothing is stored, and a restart keeps them valid.
//! The two have different labels, so one is never accepted as the other.

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;

use arc_swap::ArcSwap;
use ring::hmac;
use ring::rand::{SecureRandom, SystemRandom};

/// The cookie that holds a browser's access to one preview host.
pub const COOKIE: &str = "__crabploy_preview";
/// The header automation sends with the app's bypass secret.
pub const BYPASS_HEADER: &str = "x-crabploy-preview-bypass";
/// Where the dashboard sends a browser back with its token. Reserved on preview hosts only.
pub const AUTH_PATH: &str = "/_crabploy/auth";
/// How long the token in the hop back is good for.
pub const TOKEN_SECS: i64 = 60;
/// How long a browser keeps access to a preview after signing in.
pub const COOKIE_SECS: i64 = 12 * 3600;

pub struct Gate {
    key: hmac::Key,
    on: AtomicBool,
    /// The dashboard's origin (`https://deploy.example.com`), where browsers go to sign in.
    signin: String,
    /// Preview host -> the app it previews (whose bypass secret opens it).
    hosts: ArcSwap<HashMap<String, String>>,
    /// App -> SHA-256 of its bypass secret.
    bypass: ArcSwap<HashMap<String, [u8; 32]>>,
    /// Tokens already traded for a cookie, with their expiry: each works once.
    used: Mutex<HashMap<String, i64>>,
    rng: SystemRandom,
}

impl Gate {
    /// `key` is secret material (the daemon derives it from its master key); `signin` is the
    /// dashboard's origin; `on` is `[previews] protect` in server.toml.
    pub fn new(key: &[u8], signin: &str, on: bool) -> Self {
        Self {
            key: hmac::Key::new(hmac::HMAC_SHA256, key),
            on: AtomicBool::new(on),
            signin: signin.trim_end_matches('/').to_owned(),
            hosts: ArcSwap::from_pointee(HashMap::new()),
            bypass: ArcSwap::from_pointee(HashMap::new()),
            used: Mutex::new(HashMap::new()),
            rng: SystemRandom::new(),
        }
    }

    pub fn enabled(&self) -> bool {
        self.on.load(Ordering::SeqCst)
    }

    pub fn set_enabled(&self, on: bool) {
        self.on.store(on, Ordering::SeqCst);
    }

    /// Replace the whole host table (preview host -> app).
    pub fn set_hosts(&self, hosts: HashMap<String, String>) {
        let hosts = hosts
            .into_iter()
            .map(|(h, a)| (h.to_ascii_lowercase(), a))
            .collect();
        self.hosts.store(std::sync::Arc::new(hosts));
    }

    /// Add hosts of one app (a preview about to go live), before its route exists.
    pub fn add_hosts(&self, app: &str, hosts: &[String]) {
        self.hosts.rcu(|cur| {
            let mut next = HashMap::clone(cur);
            for h in hosts {
                next.insert(h.to_ascii_lowercase(), app.to_owned());
            }
            next
        });
    }

    /// The app a host previews, when the host is a preview and protection is on.
    pub fn app_for(&self, host: &str) -> Option<String> {
        if !self.enabled() {
            return None;
        }
        self.hosts.load().get(&host.to_ascii_lowercase()).cloned()
    }

    /// Whether `host` is a preview host this server knows, protection on or off.
    pub fn is_preview_host(&self, host: &str) -> bool {
        self.hosts.load().contains_key(&host.to_ascii_lowercase())
    }

    /// Set (or with `None`, remove) an app's bypass secret.
    pub fn set_bypass(&self, app: &str, secret: Option<&str>) {
        self.bypass.rcu(|cur| {
            let mut next = HashMap::clone(cur);
            match secret {
                Some(s) => {
                    next.insert(app.to_owned(), digest(s));
                }
                None => {
                    next.remove(app);
                }
            }
            next
        });
    }

    pub fn bypass_ok(&self, app: &str, presented: &str) -> bool {
        let Some(want) = self.bypass.load().get(app).copied() else {
            return false;
        };
        // compare digests in constant time
        let got = digest(presented.trim());
        ring_eq(&want, &got)
    }

    /// Where to send a browser that has no access to `url` (a preview address).
    pub fn signin_url(&self, url: &str) -> String {
        format!("{}/preview-access?to={}", self.signin, pct_encode(url))
    }

    /// A token for the hop back to `host`, good for [`TOKEN_SECS`] from `now`.
    pub fn mint_token(&self, host: &str, now: i64) -> String {
        self.sign("t", host, now + TOKEN_SECS)
    }

    /// Trade a token for a cookie value. Fails for another host, an expired or reused token.
    pub fn redeem_token(&self, host: &str, token: &str, now: i64) -> Option<String> {
        let exp = self.check("t", host, token, now)?;
        let mut used = self.used.lock().expect("lock");
        used.retain(|_, e| *e >= now);
        if used.insert(token.to_owned(), exp).is_some() {
            return None;
        }
        drop(used);
        Some(self.sign("c", host, now + COOKIE_SECS))
    }

    /// Whether a cookie value gives access to `host` at `now`.
    pub fn cookie_ok(&self, host: &str, value: &str, now: i64) -> bool {
        self.check("c", host, value, now).is_some()
    }

    fn sign(&self, label: &str, host: &str, exp: i64) -> String {
        let mut nonce = [0u8; 16];
        let _ = self.rng.fill(&mut nonce);
        let nonce = hex(&nonce);
        let tag = hmac::sign(&self.key, msg(label, host, exp, &nonce).as_bytes());
        format!("{exp}.{nonce}.{}", hex(tag.as_ref()))
    }

    /// The expiry of a valid value, or None.
    fn check(&self, label: &str, host: &str, value: &str, now: i64) -> Option<i64> {
        let mut it = value.split('.');
        let (exp, nonce, tag) = (it.next()?, it.next()?, it.next()?);
        if it.next().is_some() || nonce.len() != 32 || !nonce.bytes().all(|b| b.is_ascii_hexdigit())
        {
            return None;
        }
        let exp: i64 = exp.parse().ok()?;
        let tag = unhex(tag)?;
        hmac::verify(
            &self.key,
            msg(label, &host.to_ascii_lowercase(), exp, nonce).as_bytes(),
            &tag,
        )
        .ok()?;
        (exp >= now).then_some(exp)
    }
}

fn msg(label: &str, host: &str, exp: i64, nonce: &str) -> String {
    format!(
        "crabploy-preview\n{label}\n{}\n{exp}\n{nonce}",
        host.to_ascii_lowercase()
    )
}

fn digest(s: &str) -> [u8; 32] {
    let d = ring::digest::digest(&ring::digest::SHA256, s.as_bytes());
    let mut out = [0u8; 32];
    out.copy_from_slice(d.as_ref());
    out
}

fn ring_eq(a: &[u8; 32], b: &[u8; 32]) -> bool {
    a.iter()
        .zip(b.iter())
        .fold(0u8, |acc, (x, y)| acc | (x ^ y))
        == 0
}

pub fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

fn unhex(s: &str) -> Option<Vec<u8>> {
    if !s.len().is_multiple_of(2) {
        return None;
    }
    (0..s.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(s.get(i..i + 2)?, 16).ok())
        .collect()
}

/// Percent-encode everything but unreserved characters (for a URL in a query value).
pub fn pct_encode(s: &str) -> String {
    let mut out = String::with_capacity(s.len() * 3);
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

/// Decode a percent-encoded query value (`+` is a space). None for broken escapes or non-UTF-8.
pub fn pct_decode(s: &str) -> Option<String> {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        match b[i] {
            b'%' => {
                let h = std::str::from_utf8(b.get(i + 1..i + 3)?).ok()?;
                out.push(u8::from_str_radix(h, 16).ok()?);
                i += 3;
            }
            b'+' => {
                out.push(b' ');
                i += 1;
            }
            x => {
                out.push(x);
                i += 1;
            }
        }
    }
    String::from_utf8(out).ok()
}

/// One query parameter's decoded value.
pub fn query_param(query: &str, name: &str) -> Option<String> {
    query.split('&').find_map(|kv| {
        let (k, v) = kv.split_once('=').unwrap_or((kv, ""));
        (k == name).then(|| pct_decode(v)).flatten()
    })
}

/// A path to go to on the same host after signing in: it must be a plain absolute path, never
/// another host (`//other`, `/\other`) or a scheme.
pub fn safe_path(p: &str) -> &str {
    let ok = p.starts_with('/')
        && !p.starts_with("//")
        && !p.starts_with("/\\")
        && !p.bytes().any(|b| b.is_ascii_control());
    if ok {
        p
    } else {
        "/"
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn gate() -> Gate {
        let g = Gate::new(b"test key material", "https://deploy.example.com/", true);
        g.set_hosts(HashMap::from([(
            "pr-3.shop.example.com".to_owned(),
            "shop".to_owned(),
        )]));
        g
    }

    #[test]
    fn a_token_works_once_on_its_own_host_and_not_after_it_expires() {
        let g = gate();
        let t = g.mint_token("pr-3.shop.example.com", 1000);
        assert!(
            g.redeem_token("pr-4.shop.example.com", &t, 1000).is_none(),
            "other host"
        );
        assert!(
            g.redeem_token("pr-3.shop.example.com", &t, 1000 + TOKEN_SECS + 1)
                .is_none(),
            "expired"
        );
        let c = g
            .redeem_token("PR-3.shop.example.com", &t, 1010)
            .expect("first use");
        assert!(
            g.redeem_token("pr-3.shop.example.com", &t, 1011).is_none(),
            "second use"
        );
        assert!(g.cookie_ok("pr-3.shop.example.com", &c, 1010 + COOKIE_SECS));
        assert!(
            !g.cookie_ok("pr-3.shop.example.com", &c, 1011 + COOKIE_SECS),
            "cookie expired"
        );
        assert!(
            !g.cookie_ok("pr-4.shop.example.com", &c, 1011),
            "cookie on another host"
        );
    }

    #[test]
    fn a_token_is_not_a_cookie_and_tampering_fails() {
        let g = gate();
        let t = g.mint_token("pr-3.shop.example.com", 1000);
        assert!(
            !g.cookie_ok("pr-3.shop.example.com", &t, 1000),
            "a token is no cookie"
        );
        let c = g.redeem_token("pr-3.shop.example.com", &t, 1000).unwrap();
        // a later expiry with the same tag
        let (exp, rest) = c.split_once('.').unwrap();
        let longer = format!("{}.{rest}", exp.parse::<i64>().unwrap() + 999_999);
        assert!(!g.cookie_ok("pr-3.shop.example.com", &longer, 1000));
        for junk in ["", "a.b.c", "1.2", "1.00.zz", &format!("{c}.x")] {
            assert!(!g.cookie_ok("pr-3.shop.example.com", junk, 1000), "{junk}");
        }
        // another key never accepts it
        let other = Gate::new(b"another key", "https://deploy.example.com", true);
        assert!(!other.cookie_ok("pr-3.shop.example.com", &c, 1000));
    }

    #[test]
    fn hosts_and_bypass() {
        let g = gate();
        assert_eq!(g.app_for("PR-3.Shop.example.com").as_deref(), Some("shop"));
        assert_eq!(
            g.app_for("shop.example.com"),
            None,
            "production is never gated"
        );
        g.set_bypass("shop", Some("s3cret"));
        assert!(g.bypass_ok("shop", "s3cret"));
        assert!(!g.bypass_ok("shop", "s3cre"));
        assert!(!g.bypass_ok("other", "s3cret"));
        g.set_bypass("shop", None);
        assert!(!g.bypass_ok("shop", "s3cret"));
        g.set_enabled(false);
        assert_eq!(g.app_for("pr-3.shop.example.com"), None, "off: public");
        assert!(g.is_preview_host("pr-3.shop.example.com"));
    }

    #[test]
    fn urls_and_paths() {
        let g = gate();
        assert_eq!(
            g.signin_url("https://pr-3.shop.example.com/a?b=1"),
            "https://deploy.example.com/preview-access?to=https%3A%2F%2Fpr-3.shop.example.com%2Fa%3Fb%3D1"
        );
        assert_eq!(
            query_param("token=1.2.3&to=%2Fa%3Fb%3D1", "to").as_deref(),
            Some("/a?b=1")
        );
        assert_eq!(safe_path("/a?b"), "/a?b");
        for bad in ["//evil.example", "/\\evil", "https://evil", "", "/a\nb"] {
            assert_eq!(safe_path(bad), "/", "{bad:?}");
        }
    }
}
