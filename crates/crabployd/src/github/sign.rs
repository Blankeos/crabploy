//! The cryptography of the GitHub App (ADR 0037): the RS256 JWT the server signs with the app's
//! private key to ask GitHub for installation tokens, and the HMAC-SHA256 signature GitHub puts
//! on every webhook delivery.

use ring::{hmac, rand::SystemRandom, signature};

/// The app's private key, parsed once. GitHub hands out PKCS#1 PEM (`BEGIN RSA PRIVATE KEY`);
/// PKCS#8 (`BEGIN PRIVATE KEY`) is accepted too.
pub struct AppKey(signature::RsaKeyPair);

impl AppKey {
    pub fn from_pem(pem: &str) -> Result<AppKey, String> {
        let (label, der) = pem_decode(pem)?;
        let pair = match label.as_str() {
            "RSA PRIVATE KEY" => signature::RsaKeyPair::from_der(&der),
            "PRIVATE KEY" => signature::RsaKeyPair::from_pkcs8(&der),
            other => {
                return Err(format!(
                    "the GitHub App key is a {other}, not an RSA private key"
                ))
            }
        }
        .map_err(|e| format!("the GitHub App key cannot be read: {e}"))?;
        Ok(AppKey(pair))
    }

    /// The JWT that authenticates as the app itself, for ten minutes at most: `iss` is the
    /// app's client id, `iat` is a minute in the past against clock drift (GitHub's advice).
    pub fn jwt(&self, client_id: &str, now: i64) -> Result<String, String> {
        let header = crate::oidc::b64url_encode(br#"{"alg":"RS256","typ":"JWT"}"#);
        let claims = serde_json::json!({ "iat": now - 60, "exp": now + 540, "iss": client_id });
        let claims = crate::oidc::b64url_encode(claims.to_string().as_bytes());
        let signing_input = format!("{header}.{claims}");
        let mut sig = vec![0u8; self.0.public().modulus_len()];
        self.0
            .sign(
                &signature::RSA_PKCS1_SHA256,
                &SystemRandom::new(),
                signing_input.as_bytes(),
                &mut sig,
            )
            .map_err(|_| "cannot sign the GitHub App token".to_string())?;
        Ok(format!(
            "{signing_input}.{}",
            crate::oidc::b64url_encode(&sig)
        ))
    }

    /// The public half (DER `RSAPublicKey`), for tests that check a signature.
    #[cfg(test)]
    pub fn public_der(&self) -> Vec<u8> {
        use ring::signature::KeyPair;
        self.0.public_key().as_ref().to_vec()
    }
}

fn pem_decode(pem: &str) -> Result<(String, Vec<u8>), String> {
    let pem = pem.trim();
    let first = pem.lines().next().unwrap_or("");
    let label = first
        .strip_prefix("-----BEGIN ")
        .and_then(|l| l.strip_suffix("-----"))
        .ok_or("the GitHub App key is not PEM")?
        .to_owned();
    let end = format!("-----END {label}-----");
    if !pem.ends_with(&end) {
        return Err("the GitHub App key is cut off".into());
    }
    let body: String = pem
        .lines()
        .skip(1)
        .take_while(|l| !l.starts_with("-----END"))
        .map(str::trim)
        .collect();
    let der = crabploy_types::b64::decode(&body)
        .map_err(|_| "the GitHub App key is not valid base64".to_string())?;
    Ok((label, der))
}

/// Does `header` (`X-Hub-Signature-256: sha256=<hex>`) sign `body` with `secret`? Compared in
/// constant time. A missing or malformed header is a no.
pub fn webhook_signature_ok(secret: &str, body: &[u8], header: Option<&str>) -> bool {
    let Some(hex) = header.and_then(|h| h.trim().strip_prefix("sha256=")) else {
        return false;
    };
    let Some(tag) = hex_decode(hex) else {
        return false;
    };
    if secret.is_empty() || tag.len() != 32 {
        return false;
    }
    let key = hmac::Key::new(hmac::HMAC_SHA256, secret.as_bytes());
    hmac::verify(&key, body, &tag).is_ok()
}

/// The header value GitHub would send for `body` (tests and the fake GitHub sign with it).
pub fn webhook_signature(secret: &str, body: &[u8]) -> String {
    let key = hmac::Key::new(hmac::HMAC_SHA256, secret.as_bytes());
    let tag = hmac::sign(&key, body);
    let hex: String = tag.as_ref().iter().map(|b| format!("{b:02x}")).collect();
    format!("sha256={hex}")
}

fn hex_decode(s: &str) -> Option<Vec<u8>> {
    if !s.len().is_multiple_of(2) {
        return None;
    }
    (0..s.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(s.get(i..i + 2)?, 16).ok())
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A throwaway 2048-bit key made for these tests only; it belongs to no GitHub App.
    pub const TEST_KEY: &str = include_str!("testdata/test-app-key.pem");

    #[test]
    fn the_app_jwt_is_rs256_from_the_client_id_and_lasts_under_ten_minutes() {
        let key = AppKey::from_pem(TEST_KEY).unwrap();
        let jwt = key.jwt("Iv23liabc", 1_800_000_000).unwrap();
        let parts: Vec<&str> = jwt.split('.').collect();
        assert_eq!(parts.len(), 3);
        let header: serde_json::Value =
            serde_json::from_slice(&crate::oidc::b64url_decode(parts[0]).unwrap()).unwrap();
        assert_eq!(header["alg"], "RS256");
        let claims: serde_json::Value =
            serde_json::from_slice(&crate::oidc::b64url_decode(parts[1]).unwrap()).unwrap();
        assert_eq!(claims["iss"], "Iv23liabc");
        assert_eq!(
            claims["iat"],
            1_800_000_000 - 60,
            "a minute back against drift"
        );
        let life = claims["exp"].as_i64().unwrap() - 1_800_000_000;
        assert!(
            life > 0 && life <= 600,
            "GitHub refuses more than ten minutes: {life}"
        );
        // the signature checks out against the key's public half
        let public = signature::UnparsedPublicKey::new(
            &signature::RSA_PKCS1_2048_8192_SHA256,
            key.public_der(),
        );
        let sig = crate::oidc::b64url_decode(parts[2]).unwrap();
        public
            .verify(format!("{}.{}", parts[0], parts[1]).as_bytes(), &sig)
            .expect("a valid RS256 signature");
    }

    #[test]
    fn a_key_that_is_not_an_rsa_pem_is_refused_with_a_reason() {
        assert!(AppKey::from_pem("not a key")
            .err()
            .unwrap()
            .contains("not PEM"));
        let cut = &TEST_KEY[..TEST_KEY.len() - 40];
        assert!(AppKey::from_pem(cut).err().unwrap().contains("cut off"));
        let ec = "-----BEGIN EC PRIVATE KEY-----\nAAAA\n-----END EC PRIVATE KEY-----";
        assert!(AppKey::from_pem(ec).err().unwrap().contains("not an RSA"));
    }

    #[test]
    fn only_a_delivery_signed_with_the_secret_passes() {
        let body = br#"{"zen":"Keep it logically awesome."}"#;
        let good = webhook_signature("s3cret", body);
        assert!(webhook_signature_ok("s3cret", body, Some(&good)));
        // another secret, another body, no header, the old SHA-1 header, garbage
        assert!(!webhook_signature_ok("other", body, Some(&good)));
        assert!(!webhook_signature_ok("s3cret", b"{}", Some(&good)));
        assert!(!webhook_signature_ok("s3cret", body, None));
        assert!(!webhook_signature_ok("s3cret", body, Some("sha1=0123")));
        assert!(!webhook_signature_ok("s3cret", body, Some("sha256=zz")));
        assert!(!webhook_signature_ok("s3cret", body, Some("sha256=00")));
        // an empty secret never verifies, even against its own signature
        assert!(!webhook_signature_ok(
            "",
            body,
            Some(&webhook_signature("", body))
        ));
    }
}
