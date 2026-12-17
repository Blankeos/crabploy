//! Slice 1 authentication: one bootstrap admin key (spec 1.2). The server keeps only its
//! SHA-256 hash. Slice 2 replaces this with logins and tokens that all verify the same way
//! (ADR 0010: every method mints the same kind of token).

use argon2::password_hash::{phc::PasswordHash, PasswordHasher, PasswordVerifier};
use argon2::Argon2;
use sha2::{Digest, Sha256};

use crate::util::random_hex;

/// `cb_` plus 32 random hex digits (128 bits): easy to paste, impossible to guess.
pub fn new_key() -> String {
    format!("cb_{}", random_hex(16))
}

pub fn hash_key(key: &str) -> String {
    let digest = Sha256::digest(key.as_bytes());
    format!(
        "sha256:{}",
        digest
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect::<String>()
    )
}

/// Does `key` match the stored hash? Compares the two hashes without early exit.
pub fn verify(stored_hash: &str, key: &str) -> bool {
    let candidate = hash_key(key);
    let (a, b) = (candidate.as_bytes(), stored_hash.as_bytes());
    if a.len() != b.len() {
        return false;
    }
    a.iter().zip(b).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
}

/// Pull the token out of `Authorization: Bearer <token>`.
pub fn bearer(header: Option<&str>) -> Option<&str> {
    let h = header?.trim();
    let (scheme, token) = h.split_once(' ')?;
    (scheme.eq_ignore_ascii_case("bearer") && !token.trim().is_empty()).then(|| token.trim())
}

/// Tokens are 256 random bits. The prefix says what kind it is; the server treats both the same.
pub fn new_session_token() -> String {
    format!("cbs_{}", random_hex(32))
}

pub fn new_api_key() -> String {
    format!("cbk_{}", random_hex(32))
}

/// A short public id for a token (shown in lists and the audit log; it is not the secret).
pub fn new_token_id() -> String {
    format!("t_{}", random_hex(5))
}

/// Alphabet of the setup code: no `0 O 1 I L`, so it survives being read aloud or retyped.
const CODE_ALPHABET: &[u8] = b"ABCDEFGHJKMNPQRSTUVWXYZ23456789";

/// `XXXXX-XXXXX`: ten characters from a 31-letter alphabet, about 49 bits.
pub fn new_setup_code() -> String {
    let mut raw = [0u8; 10];
    getrandom::fill(&mut raw).expect("os randomness");
    // 248 is the largest multiple of 31 that fits in a byte: reject the rest to avoid bias
    let mut out = String::new();
    let mut i = 0;
    while out.chars().filter(|c| *c != '-').count() < 10 {
        let b = if i < raw.len() {
            let b = raw[i];
            i += 1;
            b
        } else {
            let mut one = [0u8; 1];
            getrandom::fill(&mut one).expect("os randomness");
            one[0]
        };
        if b >= 248 {
            continue;
        }
        if out.chars().filter(|c| *c != '-').count() == 5 && !out.contains('-') {
            out.push('-');
        }
        out.push(CODE_ALPHABET[(b % 31) as usize] as char);
    }
    out
}

/// A random password for recovery (`crabployd reset-admin`): 20 characters, about 99 bits, from
/// the readable alphabet, in groups of five.
pub fn new_password() -> String {
    let mut out = String::new();
    let mut n = 0;
    while n < 20 {
        let mut one = [0u8; 1];
        getrandom::fill(&mut one).expect("os randomness");
        if one[0] >= 248 {
            continue;
        }
        if n > 0 && n % 5 == 0 {
            out.push('-');
        }
        out.push(CODE_ALPHABET[(one[0] % 31) as usize] as char);
        n += 1;
    }
    out
}

/// Normalise what a person typed: upper case, spaces and dashes ignored, dash put back.
pub fn normalize_setup_code(input: &str) -> String {
    let c: String = input
        .chars()
        .filter(|c| c.is_ascii_alphanumeric())
        .map(|c| c.to_ascii_uppercase())
        .collect();
    if c.len() == 10 {
        format!("{}-{}", &c[..5], &c[5..])
    } else {
        c
    }
}

/// Argon2id with the crate's recommended defaults and a random salt; a PHC string
/// (`$argon2id$v=19$m=...`) so the parameters travel with the hash and can be raised later.
pub fn hash_password(password: &str) -> Result<String, String> {
    Argon2::default()
        .hash_password(password.as_bytes())
        .map(|h| h.to_string())
        .map_err(|e| format!("cannot hash the password: {e}"))
}

/// Does `password` match the stored PHC hash? A malformed stored hash counts as no match.
pub fn verify_password(stored: &str, password: &str) -> bool {
    match PasswordHash::new(stored) {
        Ok(parsed) => Argon2::default()
            .verify_password(password.as_bytes(), &parsed)
            .is_ok(),
        Err(_) => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys_hash_and_verify() {
        let k = new_key();
        assert!(k.starts_with("cb_") && k.len() == 35);
        let h = hash_key(&k);
        assert!(h.starts_with("sha256:") && h.len() == 71);
        assert!(verify(&h, &k));
        assert!(!verify(&h, "cb_wrong"));
        assert!(!verify("sha256:short", &k));
        assert_ne!(new_key(), k);
    }

    #[test]
    fn known_sha256() {
        assert_eq!(
            hash_key("abc"),
            "sha256:ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
    }

    #[test]
    fn bearer_parsing() {
        assert_eq!(bearer(Some("Bearer abc")), Some("abc"));
        assert_eq!(bearer(Some("bearer  abc ")), Some("abc"));
        assert_eq!(bearer(Some("Basic abc")), None);
        assert_eq!(bearer(Some("Bearer ")), None);
        assert_eq!(bearer(None), None);
    }

    #[test]
    fn passwords_hash_with_argon2id_and_verify() {
        let h = hash_password("correct horse battery").unwrap();
        assert!(h.starts_with("$argon2id$"), "{h}");
        assert!(verify_password(&h, "correct horse battery"));
        assert!(!verify_password(&h, "correct horse batterz"));
        assert!(!verify_password("not a hash", "x"));
        // salted: the same password hashes differently each time
        assert_ne!(h, hash_password("correct horse battery").unwrap());
    }

    #[test]
    fn tokens_have_a_kind_prefix_and_256_bits() {
        let s = new_session_token();
        let k = new_api_key();
        assert!(s.starts_with("cbs_") && s.len() == 4 + 64);
        assert!(k.starts_with("cbk_") && k.len() == 4 + 64);
        assert_ne!(s, new_session_token());
        assert!(new_token_id().starts_with("t_"));
    }

    #[test]
    fn setup_codes_are_readable_and_normalised() {
        for _ in 0..50 {
            let c = new_setup_code();
            assert_eq!(c.len(), 11, "{c}");
            assert_eq!(c.as_bytes()[5], b'-');
            assert!(c
                .chars()
                .all(|ch| ch == '-' || CODE_ALPHABET.contains(&(ch as u8))));
            assert_eq!(normalize_setup_code(&c.to_lowercase()), c);
            assert_eq!(normalize_setup_code(&c.replace('-', " ")), c);
        }
    }
}
