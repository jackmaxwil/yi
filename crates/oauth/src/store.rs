use std::path::PathBuf;
use std::time::{Duration, SystemTime};

use serde_json::{Map, Value};
use yi_types::oauth::{CREDENTIAL_SCHEMA, CredentialFile};

use crate::{Error, Result};

const EXPIRY_SLACK: Duration = Duration::from_secs(30);
/// A refresh can take 40 s on the wire — a waiter must outwait it or it streams
/// on the expired token it came in with.
const LOCK_POLL: Duration = Duration::from_millis(80);
const LOCK_WAIT: Duration = Duration::from_secs(50);
const OWNER: &str = "provider";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Oauth,
    Key,
}

#[derive(Debug, Clone)]
pub struct Credential {
    pub kind: Kind,
    pub access: String,
    pub refresh: Option<String>,
    /// `None` never expires.
    pub expires: Option<SystemTime>,
    pub account: Option<String>,
    pub org: Option<String>,
    /// The provider's own container id: Antigravity's Cloud Code project, absent elsewhere.
    pub project: Option<String>,
    /// Fields a newer Yi wrote that this one does not know; rewritten untouched.
    pub extra: Map<String, Value>,
}

pub struct Store {
    root: PathBuf,
}

fn home() -> PathBuf {
    std::env::var_os("HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("."))
}

pub(crate) fn safe(provider: &str) -> String {
    provider
        .chars()
        .map(|ch| {
            if ch.is_ascii_alphanumeric() || ch == '-' || ch == '_' {
                ch
            } else {
                '_'
            }
        })
        .collect()
}

fn owner(path: &std::path::Path) -> Option<String> {
    let value: Value = serde_json::from_str(&std::fs::read_to_string(path).ok()?).ok()?;
    value.get(OWNER)?.as_str().map(str::to_owned)
}

#[expect(
    clippy::disallowed_methods,
    reason = "token expiry timestamps are this module's job"
)]
pub fn now() -> SystemTime {
    SystemTime::now()
}

pub(crate) fn millis(at: SystemTime) -> u64 {
    at.duration_since(SystemTime::UNIX_EPOCH)
        .map(|duration| u64::try_from(duration.as_millis()).unwrap_or(u64::MAX))
        .unwrap_or(0)
}

fn at(millis: u64) -> Option<SystemTime> {
    (millis != 0).then(|| SystemTime::UNIX_EPOCH + Duration::from_millis(millis))
}

impl Store {
    pub fn default_root() -> PathBuf {
        Self::root_under(&home())
    }

    pub fn root_under(home: &std::path::Path) -> PathBuf {
        home.join(".yi").join("providers")
    }

    pub fn open(root: PathBuf) -> Self {
        Self { root }
    }

    pub fn user() -> Self {
        Self::open(Self::default_root())
    }

    fn file(&self, name: &str) -> PathBuf {
        self.root.join("tokens").join(format!("{name}.json"))
    }

    fn path(&self, provider: &str) -> PathBuf {
        self.file(&provider.replace('%', "%25").replace('/', "%2F"))
    }

    /// Incident: `gw.local` and `gw_local` once shared a file. A key still under the folded
    /// name is read only if it records no owner, so one saved since is never borrowed.
    fn folded(&self, provider: &str) -> Option<PathBuf> {
        let path = self.file(&safe(provider));
        if path == self.path(provider) {
            return None;
        }
        (path.exists() && owner(&path).is_none()).then_some(path)
    }

    /// Every stored provider id, read from the token directory itself so a provider
    /// without a login profile still logs out (registry::ids never saw one).
    pub fn list(&self) -> Vec<String> {
        let mut found: Vec<String> = std::fs::read_dir(self.root.join("tokens"))
            .into_iter()
            .flatten()
            .flatten()
            .filter_map(|entry| {
                let name = entry.file_name();
                let stem = name.to_str()?.strip_suffix(".json")?;
                Some(owner(&entry.path()).unwrap_or_else(|| stem.to_owned()))
            })
            .collect();
        found.sort();
        found
    }

    pub fn save(&self, provider: &str, credential: &Credential) -> Result<()> {
        let path = self.path(provider);
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).map_err(|error| error.to_string())?;
        }
        let mut extra = credential.extra.clone();
        extra.insert(OWNER.to_owned(), provider.into());
        let file = CredentialFile {
            version: CREDENTIAL_SCHEMA,
            kind: match credential.kind {
                Kind::Oauth => "oauth".to_owned(),
                Kind::Key => "key".to_owned(),
            },
            access: credential.access.clone(),
            refresh: credential.refresh.clone(),
            expires_ms: credential.expires.map(millis).unwrap_or(0),
            account: credential.account.clone(),
            org: credential.org.clone(),
            project: credential.project.clone(),
            extra,
        };
        // Atomic + 0600 like the profile generator: the token never sits on disk
        // with wider permissions, and a crash leaves the old file, not a half one.
        let tmp = path.with_extension("json.tmp");
        let bytes = serde_json::to_string(&file)?;
        write_fresh_0600(&tmp, bytes.as_bytes())
            .or_else(|error| {
                // A stale tmp from a crashed save is ours; remove it and retry once.
                std::fs::remove_file(&tmp).map_err(|_| error.to_string())?;
                write_fresh_0600(&tmp, bytes.as_bytes()).map_err(|e| e.to_string())
            })
            .map_err(|error| format!("{}: {error}", tmp.display()))?;
        std::fs::rename(&tmp, &path).map_err(|error| format!("{}: {error}", path.display()))?;
        Ok(())
    }

    pub fn load(&self, provider: &str) -> Option<Credential> {
        let mut path = self.path(provider);
        if !path.exists() {
            path = self.folded(provider)?;
        }
        let file: CredentialFile =
            serde_json::from_str(&std::fs::read_to_string(path).ok()?).ok()?;
        let kind = match file.kind.as_str() {
            "oauth" => Kind::Oauth,
            "key" => Kind::Key,
            _ => return None,
        };
        Some(Credential {
            kind,
            access: file.access,
            refresh: file.refresh,
            expires: at(file.expires_ms),
            account: file.account,
            org: file.org,
            project: file.project,
            extra: file.extra,
        })
    }

    pub fn delete(&self, provider: &str) -> Result<()> {
        for path in [Some(self.path(provider)), self.folded(provider)] {
            if let Some(path) = path.filter(|path| path.exists()) {
                std::fs::remove_file(&path).map_err(|error| error.to_string())?;
            }
        }
        Ok(())
    }

    pub fn expired(credential: &Credential) -> bool {
        Self::expired_at(credential, now())
    }

    pub fn expired_at(credential: &Credential, now: SystemTime) -> bool {
        !Self::valid_at(credential, EXPIRY_SLACK, now)
    }

    pub fn valid_for(credential: &Credential, lifetime: Duration) -> bool {
        Self::valid_at(credential, lifetime.max(EXPIRY_SLACK), now())
    }

    fn valid_at(credential: &Credential, lifetime: Duration, now: SystemTime) -> bool {
        credential.expires.is_none_or(|expires| {
            now.checked_add(lifetime)
                .is_some_and(|needed| expires >= needed)
        })
    }

    pub fn with_refresh_lock<T>(
        &self,
        provider: &str,
        action: impl FnOnce() -> Result<T>,
    ) -> Result<T> {
        let locks = self.root.join("locks");
        std::fs::create_dir_all(&locks).map_err(|error| error.to_string())?;
        let path = locks.join(format!("{}.lock", safe(provider)));
        // Incident: a pid-file lock broken by age let two waiters refresh at once and a
        // rotated refresh token lost; the OS drops a flock with its holder instead.
        let file = std::fs::File::create(&path)?;
        let started = std::time::Instant::now();
        loop {
            match file.try_lock() {
                Ok(()) => return action(),
                Err(std::fs::TryLockError::WouldBlock) => {}
                Err(std::fs::TryLockError::Error(error)) => return Err(error.into()),
            }
            if started.elapsed() > LOCK_WAIT {
                return Err(Error::from("refresh lock held too long by another process"));
            }
            std::thread::sleep(LOCK_POLL);
        }
    }
}

#[cfg(unix)]
fn write_fresh_0600(
    path: &std::path::Path,
    bytes: &[u8],
) -> std::result::Result<(), std::io::Error> {
    use std::io::Write;
    use std::os::unix::fs::OpenOptionsExt;
    std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(path)
        .and_then(|mut file| file.write_all(bytes))
}

#[cfg(not(unix))]
fn write_fresh_0600(
    path: &std::path::Path,
    bytes: &[u8],
) -> std::result::Result<(), std::io::Error> {
    std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .truncate(true)
        .open(path)
        .and_then(|mut file| std::io::Write::write_all(&mut file, bytes))
}

#[cfg(test)]
#[cfg(unix)]
mod tests {
    use super::{Credential, Kind, Store};
    use std::os::unix::fs::PermissionsExt;
    use std::time::{Duration, SystemTime};

    fn credential(access: &str) -> Credential {
        Credential {
            kind: Kind::Oauth,
            access: access.to_owned(),
            refresh: Some("r".to_owned()),
            expires: Some(SystemTime::UNIX_EPOCH + Duration::from_millis(1)),
            account: None,
            org: None,
            project: None,
            extra: Default::default(),
        }
    }

    fn mode_of(store: &Store, provider: &str) -> u32 {
        std::fs::metadata(store.path(provider))
            .unwrap()
            .permissions()
            .mode()
            & 0o777
    }

    #[test]
    fn a_saved_token_is_0600_from_the_first_save_and_every_rewrite() {
        let root = std::env::temp_dir().join(format!("yi-oauth-store-{}", std::process::id()));
        let store = Store::open(root.clone());
        store.save("p", &credential("one")).unwrap();
        assert_eq!(mode_of(&store, "p"), 0o600, "first save");
        store.save("p", &credential("two")).unwrap();
        assert_eq!(mode_of(&store, "p"), 0o600, "rewrite");
        assert_eq!(store.load("p").unwrap().access, "two");
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn a_stale_tmp_from_a_crashed_save_does_not_stick_the_next_save() {
        let root = std::env::temp_dir().join(format!("yi-oauth-stale-{}", std::process::id()));
        let store = Store::open(root.clone());
        let tmp = store.path("p").with_extension("json.tmp");
        std::fs::create_dir_all(tmp.parent().unwrap()).unwrap();
        std::fs::write(&tmp, "half-written").unwrap();
        store.save("p", &credential("one")).unwrap();
        assert_eq!(store.load("p").unwrap().access, "one");
        assert_eq!(mode_of(&store, "p"), 0o600);
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn a_rewrite_keeps_the_fields_this_build_does_not_know() {
        let root = std::env::temp_dir().join(format!("yi-oauth-extra-{}", std::process::id()));
        let store = Store::open(root.clone());
        let mut one = credential("one");
        one.extra.insert("device".to_owned(), "laptop".into());
        store.save("p", &one).unwrap();
        let mut loaded = store.load("p").unwrap();
        loaded.access = "two".to_owned();
        store.save("p", &loaded).unwrap();
        let reread = store.load("p").unwrap();
        assert_eq!(reread.access, "two");
        assert_eq!(reread.extra["device"].as_str(), Some("laptop"));
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn ids_that_differ_in_punctuation_keep_their_own_keys() {
        let root = std::env::temp_dir().join(format!("yi-oauth-twins-{}", std::process::id()));
        let store = Store::open(root.clone());
        store.save("gw_local", &credential("under")).unwrap();
        assert!(
            store.load("gw.local").is_none(),
            "no borrowing a key saved for another id"
        );
        store.save("gw.local", &credential("dot")).unwrap();
        store.save("a:b", &credential("colon")).unwrap();
        assert_eq!(store.load("gw_local").unwrap().access, "under");
        assert_eq!(store.load("gw.local").unwrap().access, "dot");
        assert_eq!(store.list(), ["a:b", "gw.local", "gw_local"]);
        store.delete("gw.local").unwrap();
        assert_eq!(store.load("gw_local").unwrap().access, "under");
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn slash_and_percent_ids_keep_their_own_keys() {
        let root = std::env::temp_dir().join(format!("yi-oauth-slash-{}", std::process::id()));
        let store = Store::open(root.clone());
        store.save("a/b", &credential("slash")).unwrap();
        assert!(store.load("a%2Fb").is_none(), "a%2Fb must not read a/b");
        store.save("a%2Fb", &credential("percent")).unwrap();
        assert_eq!(store.load("a/b").unwrap().access, "slash");
        assert_eq!(store.load("a%2Fb").unwrap().access, "percent");
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn a_key_filed_under_the_folded_name_still_loads_and_logs_out() {
        let root = std::env::temp_dir().join(format!("yi-oauth-folded-{}", std::process::id()));
        let store = Store::open(root.clone());
        let old = root.join("tokens/my_gw.json");
        std::fs::create_dir_all(old.parent().unwrap()).unwrap();
        std::fs::write(
            &old,
            r#"{"version":1,"kind":"key","access":"sk-old","expires_ms":0}"#,
        )
        .unwrap();
        assert_eq!(store.load("my.gw").unwrap().access, "sk-old");
        store.delete("my.gw").unwrap();
        assert!(store.load("my.gw").is_none() && !old.exists());
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn list_reads_the_token_directory_and_the_lock_name_is_sanitized() {
        let root = std::env::temp_dir().join(format!("yi-oauth-list-{}", std::process::id()));
        let store = Store::open(root.clone());
        store.save("openai", &credential("a")).unwrap();
        store.save("weird/name", &credential("b")).unwrap();
        assert_eq!(
            store.list(),
            vec!["openai".to_owned(), "weird/name".to_owned()]
        );
        store
            .with_refresh_lock("weird/name", || {
                assert!(root.join("locks").join("weird_name.lock").exists());
                Ok(())
            })
            .unwrap();
        let _ = std::fs::remove_dir_all(root);
    }
}
