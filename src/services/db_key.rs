//! The master key for `zeshicast.db` column encryption (Q6.3).
//!
//! Looked up in this order:
//!
//! 1. `<config>/db.key`, 32 bytes, kept at 0600 (the fallback store, and
//!    what an export with history carries);
//! 2. the Secret Service (`org.freedesktop.secrets`: gnome-keyring,
//!    KeePassXC, KWallet), an item with `application = zeshicast`.
//!
//! A new key goes to the Secret Service when one answers without a prompt,
//! to the file otherwise. The database remembers that a key was set up (a
//! sealed check value in `meta`), so a key that went missing or a wrong one
//! is reported as such and no data is returned, instead of quietly starting
//! over with a new key.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use super::crypto::{Cipher, KEY_LEN, random_bytes};
use crate::clock::{Clock, SystemClock};

pub(crate) const KEY_FILE: &str = "db.key";
const CHECK_PLAINTEXT: &[u8] = b"zeshicast key check v1";

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum KeyError {
    /// The database was encrypted, but no key is found, or the one found
    /// does not match. Data stays unreadable until the user clears it.
    Lost(String),
    /// The key store is there but cannot answer now (keyring locked, I/O).
    /// Remembered for [`UNAVAILABLE_TTL`], then the next call tries again.
    Unavailable(String),
    /// The key is in the keyring and this build cannot read one (P2-5).
    #[cfg_attr(any(feature = "gui", test), allow(dead_code))]
    NoKeyringSupport,
}

impl std::error::Error for KeyError {}

impl std::fmt::Display for KeyError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Lost(reason) => write!(
                f,
                "clipboard history and snippets are encrypted and cannot be read: {reason}. \
                 Restore the key (~/.config/zeshicast/{KEY_FILE} or the keyring item \
                 \"zeshicast database key\"), or start over with \
                 `zeshicast --reset-encrypted-data`, which deletes them"
            ),
            Self::Unavailable(reason) => write!(
                f,
                "the database key is unavailable: {reason}. Unlock or start the keyring and try again; nothing has been deleted"
            ),
            Self::NoKeyringSupport => write!(
                f,
                "clipboard history and snippets are encrypted, and their key is not in \
                 ~/.config/zeshicast/{KEY_FILE}: it is probably in the keyring, which this \
                 build of zeshicast cannot read. Use a build with the `gui` feature (the \
                 Nix package has it); nothing is lost or deleted"
            ),
        }
    }
}

/// Where the database's key lives, as recorded in `meta.key_store`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum KeyStore {
    File,
    SecretService,
}

impl KeyStore {
    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::File => "file",
            Self::SecretService => "secret-service",
        }
    }

    pub(crate) fn from_label(label: &str) -> Option<Self> {
        match label {
            "file" => Some(Self::File),
            "secret-service" => Some(Self::SecretService),
            _ => None,
        }
    }
}

/// A keyring lookup: the key, `None` when there is no item.
type KeyLookup = Result<Option<[u8; KEY_LEN]>, KeyError>;

/// How long a keyring that did not answer is left alone. Every keyed job and
/// every [`existing_cipher`] call (both on the storage worker) would otherwise
/// wait out the D-Bus timeout again while the Secret Service is locked or hung,
/// stalling every queued write behind it.
const UNAVAILABLE_TTL: Duration = Duration::from_secs(15);

enum Cached {
    Ready(Arc<Cipher>),
    /// The Secret Service failed with this reason at this time.
    Unavailable(String, Instant),
}

fn cache() -> &'static Mutex<HashMap<PathBuf, Cached>> {
    static CACHE: OnceLock<Mutex<HashMap<PathBuf, Cached>>> = OnceLock::new();
    CACHE.get_or_init(Default::default)
}

fn cached_cipher(config_dir: &Path) -> Option<Arc<Cipher>> {
    match cache().lock().ok()?.get(config_dir)? {
        Cached::Ready(cipher) => Some(Arc::clone(cipher)),
        Cached::Unavailable(..) => None,
    }
}

/// The reason the keyring failed, while that is recent enough to trust.
fn recent_unavailable(config_dir: &Path, now: Instant) -> Option<KeyError> {
    match cache().lock().ok()?.get(config_dir)? {
        Cached::Unavailable(reason, at) if now.saturating_duration_since(*at) < UNAVAILABLE_TTL => {
            Some(KeyError::Unavailable(reason.clone()))
        }
        _ => None,
    }
}

fn remember(config_dir: &Path, entry: Cached) {
    if let Ok(mut cache) = cache().lock() {
        cache.insert(config_dir.to_path_buf(), entry);
    }
}

/// Ask the keyring unless it failed within [`UNAVAILABLE_TTL`]; a new
/// `Unavailable` answer is remembered.
fn find_unless_recently_unavailable(
    config_dir: &Path,
    find: impl Fn(&Path) -> KeyLookup,
    clock: &impl Clock,
) -> KeyLookup {
    if let Some(error) = recent_unavailable(config_dir, clock.now()) {
        return Err(error);
    }
    let found = find(config_dir);
    if let Err(KeyError::Unavailable(reason)) = &found {
        remember(config_dir, Cached::Unavailable(reason.clone(), clock.now()));
    }
    found
}

/// Forget cached keys and a remembered keyring failure (after
/// `--reset-encrypted-data`, an import, and in tests).
pub(crate) fn forget(config_dir: &Path) {
    if let Ok(mut cache) = cache().lock() {
        cache.remove(config_dir);
    }
}

/// Forget only a remembered keyring failure, so the next keyed call asks the
/// key store again: an explicit retry, when the user may just have unlocked
/// the keyring and must not be told "unavailable" for up to
/// [`UNAVAILABLE_TTL`] more (M4). A key already found stays cached.
pub(crate) fn forget_unavailable(config_dir: &Path) {
    if let Ok(mut cache) = cache().lock()
        && matches!(cache.get(config_dir), Some(Cached::Unavailable(..)))
    {
        cache.remove(config_dir);
    }
}

/// The cipher for `config_dir`, creating a key on first use. `stored_check`
/// is the database's check value (`Some(blob)` once a key was set up) and
/// `stored_store` where that key was kept; `store_check` saves a new check
/// value together with where its key went.
pub(crate) fn cipher_for(
    config_dir: &Path,
    stored_check: Option<Vec<u8>>,
    stored_store: Option<KeyStore>,
    store_check: impl FnOnce(&[u8], KeyStore) -> std::io::Result<()>,
) -> Result<Arc<Cipher>, KeyError> {
    cipher_for_with(
        config_dir,
        stored_check,
        stored_store,
        store_check,
        secret_service::find,
        secret_service::store,
        &SystemClock,
    )
}

/// R1.11: the lookup and store are closures so tests can act as a locked or
/// unreachable keyring; the clock times how long such a failure is trusted.
fn cipher_for_with(
    config_dir: &Path,
    stored_check: Option<Vec<u8>>,
    stored_store: Option<KeyStore>,
    store_check: impl FnOnce(&[u8], KeyStore) -> std::io::Result<()>,
    find: impl Fn(&Path) -> KeyLookup,
    store: impl Fn(&Path, &[u8; KEY_LEN]) -> bool,
    clock: &impl Clock,
) -> Result<Arc<Cipher>, KeyError> {
    if let Some(cipher) = cached_cipher(config_dir) {
        if stored_check
            .as_deref()
            .is_some_and(|check| opens_check(&cipher, check))
        {
            return Ok(cipher);
        }
        // Another process reset or replaced the encrypted data: this key is
        // not the database's any more.
        forget(config_dir);
    }
    let found = match read_key_file(config_dir)? {
        Some(key) => Some((key, KeyStore::File)),
        // The database remembers its key was in the file: a missing file is
        // a lost key, not a reason to ask the keyring.
        None if stored_check.is_some() && stored_store == Some(KeyStore::File) => None,
        None => match find_unless_recently_unavailable(config_dir, &find, clock) {
            Ok(key) => key.map(|key| (key, KeyStore::SecretService)),
            // A database whose key was set up cannot be opened while the
            // key store is only unreachable: that is not a lost key.
            Err(error) if stored_check.is_some() => return Err(error),
            // A fresh database (no check value yet) falls back to the file.
            Err(_) => None,
        },
    };
    let cipher = match (found, stored_check) {
        (Some((key, _)), Some(check)) => {
            let cipher = Cipher::new(&key);
            if !opens_check(&cipher, &check) {
                return Err(KeyError::Lost(
                    "the key found does not match the database".to_string(),
                ));
            }
            cipher
        }
        (Some((key, store)), None) => {
            // A key without encrypted data (a fresh database, or an imported
            // key file): adopt it.
            let cipher = Cipher::new(&key);
            let check = seal_check(&cipher)?;
            store_check(&check, store).map_err(|error| KeyError::Unavailable(error.to_string()))?;
            cipher
        }
        (None, Some(_)) => {
            return Err(KeyError::Lost("no key was found".to_string()));
        }
        (None, None) => {
            let key = random_bytes::<KEY_LEN>()
                .map_err(|error| KeyError::Unavailable(error.to_string()))?;
            let store = if store(config_dir, &key) {
                KeyStore::SecretService
            } else {
                write_key_file(config_dir, &key)
                    .map_err(|error| KeyError::Unavailable(error.to_string()))?;
                KeyStore::File
            };
            let cipher = Cipher::new(&key);
            let check = seal_check(&cipher)?;
            store_check(&check, store).map_err(|error| KeyError::Unavailable(error.to_string()))?;
            cipher
        }
    };
    let cipher = Arc::new(cipher);
    remember(config_dir, Cached::Ready(Arc::clone(&cipher)));
    Ok(cipher)
}

/// Whether `cipher` is the one the database's check value was sealed with.
fn opens_check(cipher: &Cipher, check: &[u8]) -> bool {
    cipher.open(check).ok().as_deref() == Some(CHECK_PLAINTEXT)
}

fn seal_check(cipher: &Cipher) -> Result<Vec<u8>, KeyError> {
    cipher
        .seal(CHECK_PLAINTEXT)
        .map_err(|error| KeyError::Unavailable(error.to_string()))
}

fn read_key_file(config_dir: &Path) -> Result<Option<[u8; KEY_LEN]>, KeyError> {
    use std::os::unix::fs::PermissionsExt;
    let path = config_dir.join(KEY_FILE);
    let bytes = match std::fs::read(&path) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => {
            return Err(KeyError::Unavailable(format!(
                "{}: {error}",
                path.display()
            )));
        }
    };
    let key: [u8; KEY_LEN] = bytes
        .try_into()
        .map_err(|_| KeyError::Lost(format!("{} is not a {KEY_LEN}-byte key", path.display())))?;
    // Someone loosened it (a copy, an unpacked archive): tighten it back.
    if let Ok(meta) = std::fs::metadata(&path)
        && meta.permissions().mode() & 0o077 != 0
        && let Err(error) = std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600))
    {
        log::warn!("could not restrict {} to 0600: {error}", path.display());
    }
    Ok(Some(key))
}

fn write_key_file(config_dir: &Path, key: &[u8; KEY_LEN]) -> std::io::Result<()> {
    use std::io::Write;
    use std::os::unix::fs::OpenOptionsExt;
    std::fs::create_dir_all(config_dir)?;
    let mut file = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(config_dir.join(KEY_FILE))?;
    file.write_all(key)?;
    file.sync_all()
}

/// The cipher for `config_dir` only when a key already exists: never creates
/// one. Used for the `usage` identity of clipboard/snippet/calculator values
/// (R1.7), which must not mint a key on its own.
///
/// `stored_check` is the database's check value: a key that does not open it
/// belongs to another database and is not used. Only a key that did is cached,
/// because [`cipher_for`] trusts the cache without checking again: an unchecked
/// key left there used to encrypt new rows next to rows of the real one.
/// It runs on the storage worker (R4.2: the GTK main thread only reads the
/// cached `storage::usage_cipher`); a keyring that just failed is not asked
/// again within [`UNAVAILABLE_TTL`].
pub(crate) fn existing_cipher(
    config_dir: &Path,
    stored_check: Option<Vec<u8>>,
) -> Option<Arc<Cipher>> {
    existing_cipher_with(config_dir, stored_check, secret_service::find, &SystemClock)
}

fn existing_cipher_with(
    config_dir: &Path,
    stored_check: Option<Vec<u8>>,
    find: impl Fn(&Path) -> KeyLookup,
    clock: &impl Clock,
) -> Option<Arc<Cipher>> {
    if let Some(cipher) = cached_cipher(config_dir) {
        return Some(cipher);
    }
    let key = match read_key_file(config_dir) {
        Ok(Some(key)) => key,
        _ => match find_unless_recently_unavailable(config_dir, find, clock) {
            Ok(Some(key)) => key,
            _ => return None,
        },
    };
    let cipher = Arc::new(Cipher::new(&key));
    if let Some(check) = stored_check {
        if !opens_check(&cipher, &check) {
            return None;
        }
        remember(config_dir, Cached::Ready(Arc::clone(&cipher)));
    }
    Some(cipher)
}

/// The key bytes, for an export that carries history: the archive then
/// restores on a machine without this keyring.
pub(crate) fn export_key(config_dir: &Path) -> Option<[u8; KEY_LEN]> {
    match read_key_file(config_dir) {
        Ok(Some(key)) => Some(key),
        _ => secret_service::find(config_dir).ok().flatten(),
    }
}

/// Delete the key everywhere (after the data it protected was deleted).
pub(crate) fn delete_key(config_dir: &Path) {
    let _ = std::fs::remove_file(config_dir.join(KEY_FILE));
    secret_service::delete(config_dir);
    forget(config_dir);
}

#[cfg(all(feature = "gui", not(test)))]
mod secret_service {
    //! A minimal client of the freedesktop Secret Service API over gio:
    //! the `plain` session (the bus is local), search, read, create without
    //! a prompt. A locked keyring or a prompt counts as "not available now".

    use super::{KEY_LEN, KeyError};
    use glib::variant::{ObjectPath, ToVariant};
    use std::collections::HashMap;
    use std::path::Path;

    const BUS_NAME: &str = "org.freedesktop.secrets";
    const SERVICE_PATH: &str = "/org/freedesktop/secrets";
    const SERVICE: &str = "org.freedesktop.Secret.Service";
    const TIMEOUT_MS: i32 = 3000;

    fn attributes(config_dir: &Path) -> HashMap<String, String> {
        HashMap::from([
            ("application".to_string(), "zeshicast".to_string()),
            ("purpose".to_string(), "database-key".to_string()),
            ("config-dir".to_string(), config_dir.display().to_string()),
        ])
    }

    struct Session {
        bus: gio::DBusConnection,
        path: String,
    }

    impl Session {
        fn open() -> Option<Self> {
            let bus = gio::bus_get_sync(gio::BusType::Session, gio::Cancellable::NONE).ok()?;
            let reply = call(
                &bus,
                SERVICE_PATH,
                SERVICE,
                "OpenSession",
                ("plain", "".to_variant()).to_variant(),
                "(vo)",
            )?;
            let path = reply.child_value(1).str()?.to_string();
            Some(Self { bus, path })
        }

        fn object_path(&self) -> Option<ObjectPath> {
            ObjectPath::try_from(self.path.clone()).ok()
        }

        /// A Secret Service call on this session's bus connection.
        fn call(
            &self,
            path: &str,
            interface: &str,
            method: &str,
            params: glib::Variant,
            reply: &str,
        ) -> Option<glib::Variant> {
            call(&self.bus, path, interface, method, params, reply)
        }
    }

    impl Drop for Session {
        fn drop(&mut self) {
            let _ = call(
                &self.bus,
                &self.path,
                "org.freedesktop.Secret.Session",
                "Close",
                ().to_variant(),
                "()",
            );
        }
    }

    /// One call; a reply of another type than `reply` is an error, so the
    /// readers below may take its shape for granted.
    fn call(
        bus: &gio::DBusConnection,
        path: &str,
        interface: &str,
        method: &str,
        params: glib::Variant,
        reply: &str,
    ) -> Option<glib::Variant> {
        let reply_type = glib::VariantType::new(reply).ok()?;
        bus.call_sync(
            Some(BUS_NAME),
            path,
            interface,
            method,
            Some(&params),
            Some(&reply_type),
            gio::DBusCallFlags::NONE,
            TIMEOUT_MS,
            gio::Cancellable::NONE,
        )
        .map_err(|error| log::debug!("secret service {method}: {error}"))
        .ok()
    }

    fn paths(array: &glib::Variant) -> Vec<String> {
        (0..array.n_children())
            .filter_map(|index| array.child_value(index).str().map(str::to_string))
            .collect()
    }

    /// The stored key, `Ok(None)` when there is no item (or no service).
    pub(super) fn find(config_dir: &Path) -> Result<Option<[u8; KEY_LEN]>, KeyError> {
        let Some(session) = Session::open() else {
            return Err(KeyError::Unavailable(
                "the secret service is not answering".to_string(),
            ));
        };
        let Some(found) = session.call(
            SERVICE_PATH,
            SERVICE,
            "SearchItems",
            (attributes(config_dir),).to_variant(),
            "(aoao)",
        ) else {
            return Err(KeyError::Unavailable(
                "the secret service did not answer the search".to_string(),
            ));
        };
        let unlocked = paths(&found.child_value(0));
        let locked = paths(&found.child_value(1));
        let Some(item) = unlocked.first() else {
            if locked.is_empty() {
                return Ok(None);
            }
            return Err(KeyError::Unavailable(
                "the keyring holding it is locked; unlock it and try again".to_string(),
            ));
        };
        let items: Vec<ObjectPath> = ObjectPath::try_from(item.clone()).into_iter().collect();
        let Some(session_path) = session.object_path() else {
            return Err(KeyError::Unavailable(
                "the secret service returned a bad session path".to_string(),
            ));
        };
        let Some(secrets) = session.call(
            SERVICE_PATH,
            SERVICE,
            "GetSecrets",
            (items, session_path).to_variant(),
            "(a{o(oayays)})",
        ) else {
            return Err(KeyError::Unavailable(
                "the keyring did not return the key".to_string(),
            ));
        };
        let dict = secrets.child_value(0);
        if dict.n_children() == 0 {
            return Ok(None);
        }
        // a{o(oayays)}: the secret struct's third member is the value.
        let value = dict.child_value(0).child_value(1).child_value(2);
        let bytes: Vec<u8> = value
            .fixed_array::<u8>()
            .map(<[u8]>::to_vec)
            .unwrap_or_default();
        let key: [u8; KEY_LEN] = bytes.try_into().map_err(|_| {
            KeyError::Lost("the keyring item does not hold a 32-byte key".to_string())
        })?;
        Ok(Some(key))
    }

    /// Store a new key in the default collection; `false` when that needs a
    /// prompt or there is no service, so the caller uses the file.
    pub(super) fn store(config_dir: &Path, key: &[u8; KEY_LEN]) -> bool {
        let Some(session) = Session::open() else {
            return false;
        };
        let Some(alias) = session.call(
            SERVICE_PATH,
            SERVICE,
            "ReadAlias",
            ("default",).to_variant(),
            "(o)",
        ) else {
            return false;
        };
        let collection = match alias.child_value(0).str() {
            Some(path) if path != "/" => path.to_string(),
            _ => return false,
        };
        let Some(session_path) = session.object_path() else {
            return false;
        };
        let properties: HashMap<String, glib::Variant> = HashMap::from([
            (
                "org.freedesktop.Secret.Item.Label".to_string(),
                "zeshicast database key".to_variant(),
            ),
            (
                "org.freedesktop.Secret.Item.Attributes".to_string(),
                attributes(config_dir).to_variant(),
            ),
        ]);
        let secret = (
            session_path,
            Vec::<u8>::new(),
            key.to_vec(),
            "application/octet-stream",
        );
        let Some(created) = session.call(
            &collection,
            "org.freedesktop.Secret.Collection",
            "CreateItem",
            (properties, secret, true).to_variant(),
            "(oo)",
        ) else {
            return false;
        };
        // A prompt means the collection is locked: do not wait for a user.
        created.child_value(1).str() == Some("/")
            && created.child_value(0).str().is_some_and(|item| item != "/")
    }

    pub(super) fn delete(config_dir: &Path) {
        let Some(session) = Session::open() else {
            return;
        };
        let Some(found) = session.call(
            SERVICE_PATH,
            SERVICE,
            "SearchItems",
            (attributes(config_dir),).to_variant(),
            "(aoao)",
        ) else {
            return;
        };
        for item in paths(&found.child_value(0)) {
            let _ = session.call(
                &item,
                "org.freedesktop.Secret.Item",
                "Delete",
                ().to_variant(),
                "(o)",
            );
        }
    }
}

/// Builds without gio (the headless CLI) and tests use the key file only.
/// A database without its key file then most likely has the key in the keyring:
/// saying it is lost would talk the user into deleting good data (P2-5).
#[cfg(not(all(feature = "gui", not(test))))]
mod secret_service {
    use super::{KEY_LEN, KeyError};
    use std::path::Path;

    pub(super) fn find(_config_dir: &Path) -> Result<Option<[u8; KEY_LEN]>, KeyError> {
        if cfg!(test) {
            Ok(None)
        } else {
            Err(KeyError::NoKeyringSupport)
        }
    }

    pub(super) fn store(_config_dir: &Path, _key: &[u8; KEY_LEN]) -> bool {
        false
    }

    pub(super) fn delete(_config_dir: &Path) {}
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp(name: &str) -> tempfile::TempDir {
        tempfile::Builder::new()
            .prefix(&format!("zeshicast-key-{name}-"))
            .tempdir()
            .unwrap()
    }

    #[test]
    fn a_new_key_file_is_0600_and_found_again() {
        use std::os::unix::fs::PermissionsExt;
        let dir = temp("new");
        let mut stored = None;
        let cipher = cipher_for(dir.path(), None, None, |check, store| {
            stored = Some((check.to_vec(), store));
            Ok(())
        })
        .unwrap();
        let (check, store) = stored.expect("a check value was saved");
        assert_eq!(store, KeyStore::File);
        let mode = std::fs::metadata(dir.path().join(KEY_FILE))
            .unwrap()
            .permissions()
            .mode();
        assert_eq!(mode & 0o777, 0o600);

        forget(dir.path());
        let again = cipher_for(dir.path(), Some(check), None, |_, _| {
            panic!("already set up")
        })
        .unwrap();
        let sealed = cipher.seal(b"x").unwrap();
        assert_eq!(again.open(&sealed).unwrap(), b"x");
    }

    #[test]
    fn a_missing_or_wrong_key_fails_closed() {
        let dir = temp("lost");
        let mut check = Vec::new();
        cipher_for(dir.path(), None, None, |value, _| {
            check = value.to_vec();
            Ok(())
        })
        .unwrap();

        forget(dir.path());
        std::fs::remove_file(dir.path().join(KEY_FILE)).unwrap();
        let error = cipher_for(dir.path(), Some(check.clone()), None, |_, _| {
            panic!("must not set up a new key over encrypted data")
        })
        .err()
        .unwrap();
        assert!(matches!(error, KeyError::Lost(_)));
        assert!(error.to_string().contains("--reset-encrypted-data"));
        assert!(!dir.path().join(KEY_FILE).exists(), "no new key was made");

        std::fs::write(dir.path().join(KEY_FILE), [9u8; KEY_LEN]).unwrap();
        let error = cipher_for(dir.path(), Some(check), None, |_, _| unreachable!())
            .err()
            .unwrap();
        assert!(error.to_string().contains("does not match"), "{error}");
    }

    #[test]
    fn an_unreachable_secret_service_is_unavailable_not_lost() {
        let dir = temp("unreachable-keyring");
        let mut check = Vec::new();
        cipher_for_with(
            dir.path(),
            None,
            None,
            |value, store| {
                check = value.to_vec();
                assert_eq!(store, KeyStore::SecretService);
                Ok(())
            },
            |_| Ok(Some([7u8; KEY_LEN])),
            |_, _| true,
            &SystemClock,
        )
        .unwrap();

        forget(dir.path());
        let error = cipher_for_with(
            dir.path(),
            Some(check.clone()),
            Some(KeyStore::SecretService),
            |_, _| panic!("must not set up a new key over encrypted data"),
            |_| {
                Err(KeyError::Unavailable(
                    "the secret service is not answering".to_string(),
                ))
            },
            |_, _| panic!("must not store while the keyring is unreachable"),
            &SystemClock,
        )
        .err()
        .unwrap();
        assert!(matches!(error, KeyError::Unavailable(_)), "{error}");
        assert!(
            !error.to_string().contains("--reset-encrypted-data"),
            "{error}"
        );
        assert!(
            !dir.path().join(KEY_FILE).exists(),
            "no fallback key was made"
        );

        // Only the failure was remembered, not a key: once the keyring
        // answers again the key opens the data.
        forget(dir.path());
        let cipher = cipher_for_with(
            dir.path(),
            Some(check),
            Some(KeyStore::SecretService),
            |_, _| unreachable!("the check already matches"),
            |_| Ok(Some([7u8; KEY_LEN])),
            |_, _| unreachable!(),
            &SystemClock,
        )
        .unwrap();
        let sealed = cipher.seal(b"x").unwrap();
        assert_eq!(cipher.open(&sealed).unwrap(), b"x");
    }

    /// A key of another database, found by a usage write, must not get past the
    /// check through the cache and encrypt new rows with it.
    #[test]
    fn a_wrong_key_found_for_usage_is_not_used_for_the_database() {
        let dir = temp("wrong-key-usage");
        let check = seal_check(&Cipher::new(&[1u8; KEY_LEN])).ok();
        write_key_file(dir.path(), &[2u8; KEY_LEN]).unwrap();
        let open = || {
            cipher_for(dir.path(), check.clone(), Some(KeyStore::File), |_, _| {
                panic!("already set up")
            })
        };

        assert!(matches!(open(), Err(KeyError::Lost(_))));
        assert!(existing_cipher(dir.path(), check.clone()).is_none());
        assert!(matches!(open(), Err(KeyError::Lost(_))));
        forget(dir.path());
    }

    /// `--reset-encrypted-data` in another process removes the check value and
    /// the key; a daemon that kept its cached key sealed rows nobody could open.
    #[test]
    fn a_cached_key_is_dropped_when_the_database_was_reset() {
        let dir = temp("reset-elsewhere");
        let saved = std::cell::RefCell::new(None);
        let open = |check: Option<Vec<u8>>| {
            cipher_for(dir.path(), check, Some(KeyStore::File), |check, _| {
                *saved.borrow_mut() = Some(check.to_vec());
                Ok(())
            })
            .unwrap()
        };
        let first = open(None);
        let check = saved.borrow_mut().take();
        assert!(Arc::ptr_eq(&first, &open(check)), "still cached");

        std::fs::remove_file(dir.path().join(KEY_FILE)).unwrap();
        let second = open(None);
        let check = saved.borrow_mut().take().expect("a new check is saved");
        assert!(opens_check(&second, &check));
        assert!(!opens_check(&first, &check));
        forget(dir.path());
    }

    /// The same for a database without a check value yet: the first keyed job
    /// still has to save one, or a key lost later is replaced in silence.
    #[test]
    fn a_key_found_for_usage_does_not_skip_saving_the_check() {
        let dir = temp("usage-first");
        write_key_file(dir.path(), &[2u8; KEY_LEN]).unwrap();
        assert!(existing_cipher(dir.path(), None).is_some());

        let saved = std::cell::Cell::new(false);
        cipher_for(dir.path(), None, None, |_, _| {
            saved.set(true);
            Ok(())
        })
        .unwrap();
        assert!(saved.get());
        forget(dir.path());
    }

    /// A locked or hung keyring is asked once per TTL, not on every keyed
    /// job or every main-thread `existing_cipher` call.
    #[test]
    fn an_unavailable_keyring_is_not_asked_again_within_the_ttl() {
        use crate::clock::FakeClock;
        use std::cell::Cell;

        let dir = temp("unavailable-ttl");
        let clock = FakeClock::new();
        let asked = Cell::new(0);
        let locked = |_: &Path| {
            asked.set(asked.get() + 1);
            Err(KeyError::Unavailable("locked".to_string()))
        };
        let open = |find: &dyn Fn(&Path) -> KeyLookup| {
            cipher_for_with(
                dir.path(),
                Some(b"sealed check".to_vec()),
                Some(KeyStore::SecretService),
                |_, _| unreachable!("the database already has a key"),
                find,
                |_, _| unreachable!("never stores over encrypted data"),
                &clock,
            )
        };

        assert!(matches!(open(&locked), Err(KeyError::Unavailable(_))));
        assert_eq!(asked.get(), 1);

        clock.advance(UNAVAILABLE_TTL - Duration::from_secs(1));
        let error = open(&locked).err().unwrap();
        assert_eq!(error, KeyError::Unavailable("locked".to_string()));
        assert!(existing_cipher_with(dir.path(), None, locked, &clock).is_none());
        assert_eq!(asked.get(), 1, "the cached failure answered both calls");

        clock.advance(Duration::from_secs(1));
        assert!(existing_cipher_with(dir.path(), None, locked, &clock).is_none());
        assert_eq!(asked.get(), 2, "past the TTL the keyring is asked again");

        forget(dir.path());
        assert!(matches!(open(&locked), Err(KeyError::Unavailable(_))));
        assert_eq!(asked.get(), 3, "forget() clears the remembered failure");

        // A key file that appears meanwhile (an import) is still read.
        std::fs::write(dir.path().join(KEY_FILE), [3u8; KEY_LEN]).unwrap();
        assert!(existing_cipher_with(dir.path(), None, locked, &clock).is_some());
        assert_eq!(asked.get(), 3);
    }

    /// M4: a retry the user asked for does not wait out the TTL of an
    /// earlier failure, and does not drop a key that was already found.
    #[test]
    fn forget_unavailable_clears_only_a_remembered_failure() {
        use crate::clock::FakeClock;
        use std::cell::Cell;

        let dir = temp("forget-unavailable");
        let clock = FakeClock::new();
        let asked = Cell::new(0);
        let locked = |_: &Path| {
            asked.set(asked.get() + 1);
            Err(KeyError::Unavailable("locked".to_string()))
        };
        assert!(existing_cipher_with(dir.path(), None, locked, &clock).is_none());
        assert!(existing_cipher_with(dir.path(), None, locked, &clock).is_none());
        assert_eq!(asked.get(), 1, "within the TTL the failure is cached");

        forget_unavailable(dir.path());
        let unlocked = |_: &Path| Ok(Some([4u8; KEY_LEN]));
        let check = seal_check(&Cipher::new(&[4u8; KEY_LEN])).ok();
        let cipher = existing_cipher_with(dir.path(), check, unlocked, &clock).unwrap();

        forget_unavailable(dir.path());
        let found = existing_cipher_with(dir.path(), None, locked, &clock).unwrap();
        assert!(Arc::ptr_eq(&cipher, &found), "the found key stayed cached");
        assert_eq!(asked.get(), 1);
        forget(dir.path());
    }

    #[test]
    fn a_loosened_key_file_is_tightened() {
        use std::os::unix::fs::PermissionsExt;
        let dir = temp("loose");
        let path = dir.path().join(KEY_FILE);
        std::fs::write(&path, [1u8; KEY_LEN]).unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o644)).unwrap();
        assert!(read_key_file(dir.path()).unwrap().is_some());
        let mode = std::fs::metadata(&path).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o600);
    }
}
