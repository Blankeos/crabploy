//! Encryption of backups with age (ADR 0025). The server holds public recipients only; the
//! secret identity stays with the operator and is passed in for one request at a time.

// Classic x25519 keys are used on purpose: every age tool, old and new, can decrypt them, which
// matters most when a server has been lost. The crate marks them deprecated in favour of its
// post-quantum keys; see ADR 0025 for the plan.
#![allow(deprecated)]

use std::fs::File;
use std::io::{BufReader, BufWriter, Read, Write};
use std::path::Path;

use age::secrecy::ExposeSecret;

fn recipients(list: &[String]) -> Result<Vec<age::x25519::Recipient>, String> {
    if list.is_empty() {
        return Err("no age recipient is configured".into());
    }
    list.iter()
        .map(|r| {
            r.trim()
                .parse::<age::x25519::Recipient>()
                .map_err(|e| format!("{r:?} is not a valid age recipient: {e}"))
        })
        .collect()
}

/// Check that every recipient parses (used when the settings are saved).
pub fn check_recipients(list: &[String]) -> Result<(), String> {
    recipients(list).map(|_| ())
}

/// Parse an identity file's text: the first `AGE-SECRET-KEY-1...` line, comments ignored.
pub fn parse_identity(text: &str) -> Result<age::x25519::Identity, String> {
    let line = text
        .lines()
        .map(str::trim)
        .find(|l| l.starts_with("AGE-SECRET-KEY-"))
        .ok_or("that is not an age identity: it has no AGE-SECRET-KEY-1... line")?;
    line.parse::<age::x25519::Identity>()
        .map_err(|e| format!("cannot read the age identity: {e}"))
}

/// A new key pair: (identity file text, public recipient). The file text has the comments the
/// `age-keygen` tool writes, so the standard `age` tool reads it too.
pub fn new_identity() -> (String, String) {
    let id = age::x25519::Identity::generate();
    let public = id.to_public().to_string();
    let text = format!(
        "# crabploy backup identity: keep this file safe, you need it to restore.\n# public key: {public}\n{}\n",
        id.to_string().expose_secret()
    );
    (text, public)
}

/// Encrypt to `dest`: `write` receives a writer for the plaintext. Blocking: call it from
/// `spawn_blocking`.
pub fn encrypt_with<F>(dest: &Path, to: &[String], write: F) -> Result<(), String>
where
    F: FnOnce(&mut dyn Write) -> Result<(), String>,
{
    let recs = recipients(to)?;
    let enc = age::Encryptor::with_recipients(recs.iter().map(|r| r as &dyn age::Recipient))
        .map_err(|e| format!("encryption setup: {e}"))?;
    let file = File::create(dest).map_err(|e| format!("{}: {e}", dest.display()))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(dest, std::fs::Permissions::from_mode(0o600));
    }
    let mut w = enc
        .wrap_output(BufWriter::new(file))
        .map_err(|e| format!("encryption: {e}"))?;
    write(&mut w)?;
    let mut inner = w.finish().map_err(|e| format!("encryption: {e}"))?;
    inner.flush().map_err(|e| e.to_string())?;
    Ok(())
}

pub fn encrypt_file(src: &Path, dest: &Path, to: &[String]) -> Result<(), String> {
    let mut f = File::open(src).map_err(|e| format!("{}: {e}", src.display()))?;
    encrypt_with(dest, to, |w| {
        std::io::copy(&mut f, w).map_err(|e| e.to_string())?;
        Ok(())
    })
}

/// Open an encrypted file for reading its plaintext. An unauthentic or truncated file shows up
/// as a read error before the stream ends.
pub fn open_decrypted(src: &Path, identity_text: &str) -> Result<Box<dyn Read + Send>, String> {
    let id = parse_identity(identity_text)?;
    let f = File::open(src).map_err(|e| format!("{}: {e}", src.display()))?;
    let dec = age::Decryptor::new(BufReader::new(f))
        .map_err(|e| format!("this is not an age file: {e}"))?;
    let reader = dec
        .decrypt(std::iter::once(&id as &dyn age::Identity))
        .map_err(|e| {
            format!("cannot decrypt: {e} (is this the identity the backup was made for?)")
        })?;
    Ok(Box::new(reader))
}

pub fn decrypt_file(src: &Path, dest: &Path, identity_text: &str) -> Result<u64, String> {
    let mut r = open_decrypted(src, identity_text)?;
    let mut out =
        BufWriter::new(File::create(dest).map_err(|e| format!("{}: {e}", dest.display()))?);
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(dest, std::fs::Permissions::from_mode(0o600));
    }
    let n = std::io::copy(&mut r, &mut out).map_err(|e| format!("decryption failed: {e}"))?;
    out.flush().map_err(|e| e.to_string())?;
    Ok(n)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tmp(tag: &str) -> std::path::PathBuf {
        let p = std::env::temp_dir().join(format!(
            "crabploy-crypto-{tag}-{}",
            crate::util::random_hex(6)
        ));
        std::fs::create_dir_all(&p).unwrap();
        p
    }

    #[test]
    fn roundtrip_with_the_identity_and_no_other_key() {
        let dir = tmp("rt");
        let (id_text, public) = new_identity();
        let (other_text, _) = new_identity();
        let plain = dir.join("plain");
        let data: Vec<u8> = (0..300_000u32).flat_map(|i| i.to_le_bytes()).collect();
        std::fs::write(&plain, &data).unwrap();
        let enc = dir.join("enc.age");
        encrypt_file(&plain, &enc, &[public]).unwrap();
        let ciphertext = std::fs::read(&enc).unwrap();
        assert!(ciphertext.starts_with(b"age-encryption.org/v1"));
        assert!(
            !ciphertext.windows(16).any(|w| w == &data[..16]),
            "plaintext leaked"
        );
        let out = dir.join("out");
        assert_eq!(
            decrypt_file(&enc, &out, &id_text).unwrap(),
            data.len() as u64
        );
        assert_eq!(std::fs::read(&out).unwrap(), data);
        assert!(decrypt_file(&enc, &dir.join("x"), &other_text).is_err());
        // a flipped byte in the middle is caught by the authentication
        let mut bad = ciphertext.clone();
        let mid = bad.len() / 2;
        bad[mid] ^= 0x55;
        std::fs::write(dir.join("bad"), &bad).unwrap();
        assert!(decrypt_file(&dir.join("bad"), &dir.join("y"), &id_text).is_err());
        // so is a truncated file
        std::fs::write(dir.join("short"), &ciphertext[..ciphertext.len() - 40]).unwrap();
        assert!(decrypt_file(&dir.join("short"), &dir.join("z"), &id_text).is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn identity_files_with_comments_parse_and_junk_does_not() {
        let (text, public) = new_identity();
        assert!(text.contains(&public));
        assert!(parse_identity(&text).is_ok());
        assert!(parse_identity("hello").is_err());
        assert!(check_recipients(&[public]).is_ok());
        assert!(check_recipients(&["age1notvalid".into()]).is_err());
        assert!(check_recipients(&[]).is_err());
    }
}
