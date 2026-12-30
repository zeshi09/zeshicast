//! Column encryption for `zeshicast.db` (Q6.3).
//!
//! Sensitive values are sealed with ChaCha20-Poly1305 under a fresh random
//! nonce: `zc1 ‖ nonce(12) ‖ ciphertext+tag`. Equal plaintexts therefore
//! give different blobs, so lookups (clipboard de-duplication, delete by
//! text) go through a keyed fingerprint, HMAC-SHA256 under a second key
//! derived from the same master key.

use chacha20poly1305::aead::{Aead, KeyInit};
use chacha20poly1305::{ChaCha20Poly1305, Key, Nonce};
use hmac::{Hmac, Mac};
use sha2::Sha256;

const MAGIC: &[u8] = b"zc1";
const NONCE_LEN: usize = 12;
pub(crate) const KEY_LEN: usize = 32;

type HmacSha256 = Hmac<Sha256>;

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum CryptoError {
    /// Not a sealed value, or sealed with another key, or tampered with.
    Undecryptable,
    /// The sealed text is not UTF-8 (a corrupt row).
    NotText,
}

impl std::fmt::Display for CryptoError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Undecryptable => f.write_str("a stored value cannot be decrypted with this key"),
            Self::NotText => f.write_str("a decrypted value is not text"),
        }
    }
}

pub(crate) struct Cipher {
    aead: ChaCha20Poly1305,
    mac_key: [u8; KEY_LEN],
}

fn derive(master: &[u8; KEY_LEN], label: &[u8]) -> [u8; KEY_LEN] {
    let mut mac = <HmacSha256 as Mac>::new_from_slice(master).expect("HMAC takes any key length");
    mac.update(label);
    mac.finalize().into_bytes().into()
}

pub(crate) fn random_bytes<const N: usize>() -> std::io::Result<[u8; N]> {
    let mut bytes = [0u8; N];
    let mut filled = 0;
    while filled < N {
        match rustix::rand::getrandom(&mut bytes[filled..], rustix::rand::GetRandomFlags::empty()) {
            Ok(read) => filled += read,
            // Only possible while the pool is not initialised yet (early
            // boot), where a signal can interrupt the wait: try again.
            Err(rustix::io::Errno::INTR) => {}
            Err(error) => return Err(error.into()),
        }
    }
    Ok(bytes)
}

impl Cipher {
    pub(crate) fn new(master: &[u8; KEY_LEN]) -> Self {
        let enc = derive(master, b"zeshicast db encryption v1");
        Self {
            aead: ChaCha20Poly1305::new(Key::from_slice(&enc)),
            mac_key: derive(master, b"zeshicast db fingerprint v1"),
        }
    }

    pub(crate) fn seal(&self, plaintext: &[u8]) -> std::io::Result<Vec<u8>> {
        let nonce = random_bytes::<NONCE_LEN>()?;
        let sealed = self
            .aead
            .encrypt(Nonce::from_slice(&nonce), plaintext)
            .map_err(|_| std::io::Error::other("encryption failed"))?;
        let mut out = Vec::with_capacity(MAGIC.len() + NONCE_LEN + sealed.len());
        out.extend_from_slice(MAGIC);
        out.extend_from_slice(&nonce);
        out.extend_from_slice(&sealed);
        Ok(out)
    }

    pub(crate) fn open(&self, blob: &[u8]) -> Result<Vec<u8>, CryptoError> {
        let rest = blob.strip_prefix(MAGIC).ok_or(CryptoError::Undecryptable)?;
        if rest.len() < NONCE_LEN {
            return Err(CryptoError::Undecryptable);
        }
        let (nonce, sealed) = rest.split_at(NONCE_LEN);
        self.aead
            .decrypt(Nonce::from_slice(nonce), sealed)
            .map_err(|_| CryptoError::Undecryptable)
    }

    pub(crate) fn open_text(&self, blob: &[u8]) -> Result<String, CryptoError> {
        String::from_utf8(self.open(blob)?).map_err(|_| CryptoError::NotText)
    }

    /// Keyed fingerprint for equality lookups; reveals nothing without the key.
    pub(crate) fn fingerprint(&self, data: &[u8]) -> Vec<u8> {
        let mut mac =
            <HmacSha256 as Mac>::new_from_slice(&self.mac_key).expect("HMAC takes any key length");
        mac.update(data);
        mac.finalize().into_bytes().to_vec()
    }

    /// Hex HMAC for a `usage` identity (R1.7): clipboard, snippet and
    /// calculator text never lands in `usage` in plaintext.
    pub(crate) fn usage_fingerprint(&self, category: &str, value: &str) -> String {
        let mut mac =
            <HmacSha256 as Mac>::new_from_slice(&self.mac_key).expect("HMAC takes any key length");
        mac.update(b"zeshicast usage identity v1\0");
        mac.update(category.as_bytes());
        mac.update(b"\0");
        mac.update(value.as_bytes());
        let bytes = mac.finalize().into_bytes();
        let mut out = String::with_capacity(bytes.len() * 2);
        for byte in bytes {
            use std::fmt::Write as _;
            let _ = write!(out, "{byte:02x}");
        }
        out
    }
}

impl std::fmt::Debug for Cipher {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Cipher")
    }
}

/// The categories whose `usage` identity is derived from the value instead of
/// `category:title` (R1.7, T#14, P2-2): the title is clipboard text, a snippet
/// content, a calculator result, or what the user typed (a shell command, a
/// question, a text to translate or search for).
pub(crate) const PRIVATE_USAGE_CATEGORIES: [&str; 7] = [
    "Clipboard",
    "Snippet",
    "Calculator",
    "Shell",
    "AI",
    "Translate",
    "Web search",
];

/// The `usage` identity of a private category: a keyed HMAC of the value, or
/// the bare category when no key is available (nothing of the value is kept).
/// `None` for categories that keep the plain `category:title` identity.
pub(crate) fn usage_identity(
    category: &str,
    value: &str,
    cipher: Option<&Cipher>,
) -> Option<String> {
    if !PRIVATE_USAGE_CATEGORIES.contains(&category) {
        return None;
    }
    let category_lower = category.to_lowercase();
    Some(match cipher {
        Some(cipher) => format!(
            "{category_lower}:{}",
            cipher.usage_fingerprint(&category_lower, value)
        ),
        None => category_lower,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sealed_text_round_trips_and_hides_the_plaintext() {
        let cipher = Cipher::new(&[7; KEY_LEN]);
        let a = cipher.seal(b"hunter2").unwrap();
        let b = cipher.seal(b"hunter2").unwrap();
        assert_ne!(a, b, "a fresh nonce per value");
        assert!(!a.windows(7).any(|w| w == b"hunter2"));
        assert_eq!(cipher.open_text(&a).unwrap(), "hunter2");
        assert_eq!(
            cipher.fingerprint(b"hunter2"),
            cipher.fingerprint(b"hunter2")
        );
    }

    #[test]
    fn another_key_or_a_flipped_bit_does_not_decrypt() {
        let sealed = Cipher::new(&[7; KEY_LEN]).seal(b"secret").unwrap();
        assert_eq!(
            Cipher::new(&[8; KEY_LEN]).open(&sealed),
            Err(CryptoError::Undecryptable)
        );
        let mut tampered = sealed.clone();
        *tampered.last_mut().unwrap() ^= 1;
        assert_eq!(
            Cipher::new(&[7; KEY_LEN]).open(&tampered),
            Err(CryptoError::Undecryptable)
        );
        assert_eq!(
            Cipher::new(&[7; KEY_LEN]).open(b"plain text"),
            Err(CryptoError::Undecryptable)
        );
        assert_ne!(
            Cipher::new(&[7; KEY_LEN]).fingerprint(b"x"),
            Cipher::new(&[8; KEY_LEN]).fingerprint(b"x")
        );
    }

    /// R1.7: private categories hash the value; other categories keep their
    /// plain identity; without a key nothing of the value is kept.
    #[test]
    fn usage_identity_hides_private_values_and_keeps_others() {
        let cipher = Cipher::new(&[7; KEY_LEN]);
        let hidden = usage_identity("Clipboard", "secret text", Some(&cipher)).unwrap();
        assert!(hidden.starts_with("clipboard:"));
        assert!(!hidden.contains("secret"));
        assert_eq!(
            hidden,
            usage_identity("Clipboard", "secret text", Some(&cipher)).unwrap()
        );
        assert_ne!(
            hidden,
            usage_identity("Clipboard", "other text", Some(&cipher)).unwrap()
        );
        assert_ne!(
            hidden,
            usage_identity("Snippet", "secret text", Some(&cipher)).unwrap()
        );
        assert_ne!(
            hidden,
            usage_identity(
                "Clipboard",
                "secret text",
                Some(&Cipher::new(&[8; KEY_LEN]))
            )
            .unwrap()
        );
        assert_eq!(
            usage_identity("Clipboard", "secret text", None).unwrap(),
            "clipboard"
        );
        assert!(usage_identity("App", "Firefox", Some(&cipher)).is_none());
    }
}
