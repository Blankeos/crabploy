//! Encryption at rest for environment values (ADR 0029).
//!
//! XChaCha20-Poly1305 with a 256-bit master key kept in `master.key` next to the database
//! (owner-only, created on first start). Every value gets its own random 192-bit nonce, so one key
//! can safely seal many values, and the nonce is stored with the value. The "associated data" ties
//! a sealed value to the row it belongs to (the app and name, or the deploy id): a value copied
//! into another row does not open.

use std::path::Path;

use chacha20poly1305::{
    aead::{Aead, KeyInit, Payload},
    XChaCha20Poly1305,
};

const NONCE_LEN: usize = 24;
const KEY_LEN: usize = 32;
/// Text that marks a sealed string, and the format version.
pub const PREFIX: &str = "enc1:";
/// First line of the key file, so it is recognisable and a future format can be told apart.
const KEY_FILE_HEADER: &str = "crabploy-master-key-v1";

pub struct Cipher {
    key: [u8; KEY_LEN],
}

// A key must never reach a log through `{:?}`.
impl std::fmt::Debug for Cipher {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Cipher(..)")
    }
}

impl Cipher {
    /// A key that lives only in memory (tests, in-memory stores).
    pub fn ephemeral() -> Self {
        let mut key = [0u8; KEY_LEN];
        getrandom::fill(&mut key).expect("os randomness");
        Self { key }
    }

    pub fn from_bytes(key: [u8; KEY_LEN]) -> Self {
        Self { key }
    }

    /// Read the key file, or create it (owner-only) when it does not exist yet.
    pub fn load_or_create(path: &Path) -> Result<Self, String> {
        match std::fs::read_to_string(path) {
            Ok(text) => Self::parse(&text).map_err(|e| format!("{}: {e}", path.display())),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                let c = Self::ephemeral();
                c.write_file(path)?;
                Ok(c)
            }
            Err(e) => Err(format!("cannot read {}: {e}", path.display())),
        }
    }

    fn parse(text: &str) -> Result<Self, String> {
        let mut lines = text.lines();
        if lines.next() != Some(KEY_FILE_HEADER) {
            return Err("not a crabploy master key file".into());
        }
        let hex = lines.next().unwrap_or("").trim();
        if hex.len() != KEY_LEN * 2 {
            return Err("the master key file is damaged".into());
        }
        let mut key = [0u8; KEY_LEN];
        for (i, b) in key.iter_mut().enumerate() {
            *b = u8::from_str_radix(&hex[i * 2..i * 2 + 2], 16)
                .map_err(|_| "the master key file is damaged".to_owned())?;
        }
        Ok(Self { key })
    }

    fn write_file(&self, path: &Path) -> Result<(), String> {
        use std::io::Write;
        let hex: String = self.key.iter().map(|b| format!("{b:02x}")).collect();
        let mut opts = std::fs::OpenOptions::new();
        opts.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            opts.mode(0o600);
        }
        let mut f = opts
            .open(path)
            .map_err(|e| format!("cannot create {}: {e}", path.display()))?;
        f.write_all(format!("{KEY_FILE_HEADER}\n{hex}\n").as_bytes())
            .map_err(|e| e.to_string())?;
        f.sync_all().map_err(|e| e.to_string())
    }

    /// The key file's text, to carry it inside an encrypted backup.
    pub fn to_file_text(&self) -> String {
        let hex: String = self.key.iter().map(|b| format!("{b:02x}")).collect();
        format!("{KEY_FILE_HEADER}\n{hex}\n")
    }

    /// `nonce || ciphertext+tag`.
    pub fn seal(&self, aad: &str, plain: &[u8]) -> Vec<u8> {
        let mut nonce = [0u8; NONCE_LEN];
        getrandom::fill(&mut nonce).expect("os randomness");
        let cipher = XChaCha20Poly1305::new((&self.key).into());
        let ct = cipher
            .encrypt(
                (&nonce).into(),
                Payload {
                    msg: plain,
                    aad: aad.as_bytes(),
                },
            )
            .expect("encryption of a short value cannot fail");
        let mut out = Vec::with_capacity(NONCE_LEN + ct.len());
        out.extend_from_slice(&nonce);
        out.extend_from_slice(&ct);
        out
    }

    pub fn open(&self, aad: &str, blob: &[u8]) -> Result<Vec<u8>, String> {
        if blob.len() < NONCE_LEN + 16 {
            return Err("a sealed value is too short".into());
        }
        let (nonce, ct) = blob.split_at(NONCE_LEN);
        let nonce: &[u8; NONCE_LEN] = nonce.try_into().expect("split at the nonce length");
        let cipher = XChaCha20Poly1305::new((&self.key).into());
        cipher
            .decrypt(
                nonce.into(),
                Payload {
                    msg: ct,
                    aad: aad.as_bytes(),
                },
            )
            // never say more: not the row, not the value
            .map_err(|_| {
                "a stored value cannot be decrypted: the master key is not the one that sealed it"
                    .to_owned()
            })
    }

    /// `enc1:<base64>`: sealed text for a text column.
    pub fn seal_text(&self, aad: &str, plain: &str) -> String {
        format!(
            "{PREFIX}{}",
            crabploy_types::b64::encode(&self.seal(aad, plain.as_bytes()))
        )
    }

    /// Open `enc1:` text. Text without the prefix is not sealed: `Ok(None)`.
    pub fn open_text(&self, aad: &str, text: &str) -> Result<Option<String>, String> {
        let Some(b64) = text.strip_prefix(PREFIX) else {
            return Ok(None);
        };
        let blob = crabploy_types::b64::decode(b64)?;
        let plain = self.open(aad, &blob)?;
        String::from_utf8(plain)
            .map(Some)
            .map_err(|_| "a stored value is not text".to_owned())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_value_round_trips_and_a_wrong_key_or_row_fails() {
        let c = Cipher::ephemeral();
        let sealed = c.seal_text("app\0KEY", "s3cret value");
        assert!(sealed.starts_with(PREFIX) && !sealed.contains("s3cret"));
        assert_eq!(
            c.open_text("app\0KEY", &sealed).unwrap().as_deref(),
            Some("s3cret value")
        );
        // another key cannot open it
        let other = Cipher::ephemeral();
        let e = other.open_text("app\0KEY", &sealed).unwrap_err();
        assert!(e.contains("master key") && !e.contains("s3cret"), "{e}");
        // the same key cannot open it as another row's value
        assert!(c.open_text("app\0OTHER", &sealed).is_err());
        // text that was never sealed is reported as such
        assert_eq!(c.open_text("x", "{\"a\":1}").unwrap(), None);
    }

    #[test]
    fn every_value_gets_its_own_nonce_and_tampering_is_caught() {
        let c = Cipher::ephemeral();
        let a = c.seal("x", b"same");
        let b = c.seal("x", b"same");
        assert_ne!(a[..NONCE_LEN], b[..NONCE_LEN], "a nonce is never reused");
        assert_ne!(a, b);
        let mut t = a.clone();
        *t.last_mut().unwrap() ^= 1;
        assert!(c.open("x", &t).is_err(), "a flipped bit is detected");
        assert!(c.open("x", &a[..10]).is_err());
        // many values, all distinct nonces
        let mut seen = std::collections::HashSet::new();
        for _ in 0..500 {
            assert!(seen.insert(c.seal("x", b"v")[..NONCE_LEN].to_vec()));
        }
    }

    #[test]
    fn the_key_file_is_created_once_owner_only_and_read_back() {
        let dir = std::env::temp_dir().join(format!("crabploy-key-{}", crate::util::random_hex(4)));
        std::fs::create_dir_all(&dir).unwrap();
        let p = dir.join("master.key");
        let a = Cipher::load_or_create(&p).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(
                std::fs::metadata(&p).unwrap().permissions().mode() & 0o777,
                0o600
            );
        }
        let sealed = a.seal_text("k", "v");
        let b = Cipher::load_or_create(&p).unwrap();
        assert_eq!(b.open_text("k", &sealed).unwrap().as_deref(), Some("v"));
        assert_eq!(a.to_file_text(), std::fs::read_to_string(&p).unwrap());
        std::fs::write(&p, "junk").unwrap();
        assert!(
            Cipher::load_or_create(&p).is_err(),
            "a damaged key file is an error, never replaced"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_key_never_shows_in_debug_output() {
        let c = Cipher::from_bytes([7u8; KEY_LEN]);
        let d = format!("{c:?}");
        assert_eq!(d, "Cipher(..)");
    }
}
