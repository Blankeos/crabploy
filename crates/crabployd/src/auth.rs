//! Slice 1 authentication: one bootstrap admin key (spec 1.2). The server keeps only its
//! SHA-256 hash. Slice 2 replaces this with logins and tokens that all verify the same way
//! (ADR 0010: every method mints the same kind of token).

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
}
