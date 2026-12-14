//! Saved locations and the original native SFTP/WebDAV connection hub.
use arke_core::remote::{RemoteUrl, Scheme};
use arke_protocol::{
    Connect, Connection, Failure, HostKeyChallenge, KnownHost, RemoteCommand, Reply,
};
use arke_remote::{HostKey, RemoteError, Remotes, RemotesConfig};
use parking_lot::Mutex;
use std::collections::BTreeMap;
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::sync::{
    Arc,
    atomic::{AtomicU64, Ordering},
};

pub(crate) const PREFIX: &str = "remote://";

pub(crate) struct Connections {
    entries: Mutex<BTreeMap<u64, Connection>>,
    pending: Mutex<BTreeMap<u64, HostKey>>,
    hub: Mutex<Option<Arc<Remotes>>>,
    state: Option<PathBuf>,
    cache: tempfile::TempDir,
    next: AtomicU64,
}

impl Connections {
    pub(crate) fn new(state: Option<&Path>) -> std::io::Result<Self> {
        let mut entries: BTreeMap<u64, Connection> = if let Some(state) = state {
            std::fs::create_dir_all(state)?;
            match std::fs::read(state.join("connections.json")) {
                Ok(bytes) => serde_json::from_slice(&bytes).map_err(std::io::Error::other)?,
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => BTreeMap::new(),
                Err(error) => return Err(error),
            }
        } else {
            BTreeMap::new()
        };
        for connection in entries.values_mut() {
            connection.connected = false;
        }
        let next = entries.keys().next_back().copied().unwrap_or(0) + 1;
        Ok(Self {
            entries: Mutex::new(entries),
            pending: Mutex::default(),
            hub: Mutex::default(),
            state: state.map(Path::to_path_buf),
            cache: tempfile::tempdir()?,
            next: AtomicU64::new(next),
        })
    }

    pub(crate) fn hub(&self) -> Result<Arc<Remotes>, Failure> {
        let mut slot = self.hub.lock();
        if let Some(hub) = slot.as_ref() {
            return Ok(Arc::clone(hub));
        }
        #[cfg(target_os = "linux")]
        let transport: Arc<dyn arke_remote::dav::Transport> =
            Arc::new(arke_platform::linux::dav::UreqTransport::new().map_err(remote_error)?);
        #[cfg(windows)]
        let transport: Arc<dyn arke_remote::dav::Transport> =
            Arc::new(arke_remote::http::WinHttp::new().map_err(remote_error)?);
        // In-memory services (including tests) never access the user's credential store.
        let secrets: Arc<dyn arke_remote::creds::SecretStore> = if self.state.is_none() {
            Arc::new(arke_remote::creds::NoSecrets)
        } else {
            #[cfg(target_os = "linux")]
            {
                Arc::new(arke_platform::linux::secrets::SecretService)
            }
            #[cfg(windows)]
            {
                Arc::new(arke_remote::creds::CredentialManager)
            }
        };
        let hub = Remotes::new(RemotesConfig {
            known_hosts: self.state.as_ref().map(|state| state.join("known_hosts")),
            cache_dir: self.cache.path().join("downloads"),
            secrets,
            transport,
            portable: Arc::new(arke_remote::mtp::NoDevices),
        });
        // Saved locations sign in with their keys again after a restart.
        for connection in self.entries.lock().values() {
            if let (Some((_, path)), Ok(url)) = (
                connection.key.as_deref().and_then(ssh_key),
                parse(&connection.url),
            ) {
                hub.set_key_file(&url, Some(path));
            }
        }
        *slot = Some(Arc::clone(&hub));
        drop(slot);
        Ok(hub)
    }

    pub(crate) fn command(&self, command: RemoteCommand) -> Result<Reply, Failure> {
        match command {
            RemoteCommand::List => Ok(Reply::Connections(
                self.entries.lock().values().cloned().collect(),
            )),
            RemoteCommand::SshKeys => Ok(Reply::SshKeys(ssh_keys())),
            RemoteCommand::KnownHosts => Ok(Reply::KnownHosts(
                self.hub()?
                    .trusted_hosts()
                    .into_iter()
                    .map(|key| KnownHost {
                        host: key.host,
                        algorithm: key.algorithm,
                        fingerprint: key.fingerprint,
                    })
                    .collect(),
            )),
            RemoteCommand::ForgetHost { host, algorithm } => {
                self.hub()?
                    .forget_host(&host, &algorithm)
                    .map_err(local_error)?;
                Ok(Reply::Done)
            }
            RemoteCommand::Connect(form) => self.connect(form),
            RemoteCommand::ConfirmKey { challenge, accept } => {
                let key = self.pending.lock().remove(&challenge).ok_or_else(|| {
                    Failure::new("expired", "Host key confirmation expired; reconnect")
                })?;
                if accept {
                    self.hub()?.trust(&key).map_err(local_error)?;
                }
                Ok(Reply::Done)
            }
            RemoteCommand::Disconnect { id } => {
                let connection = self
                    .entries
                    .lock()
                    .get(&id)
                    .cloned()
                    .ok_or_else(|| Failure::new("missing", "Connection not found"))?;
                let url = parse(&connection.url)?;
                self.hub()?.disconnect(&url);
                let mut entries = self.entries.lock();
                if let Some(entry) = entries.get_mut(&id) {
                    entry.connected = false;
                }
                self.save(&entries)?;
                drop(entries);
                Ok(Reply::Done)
            }
            RemoteCommand::Remove { id } => {
                let connection = self
                    .entries
                    .lock()
                    .get(&id)
                    .cloned()
                    .ok_or_else(|| Failure::new("missing", "Connection not found"))?;
                self.hub()?.forget(&parse(&connection.url)?);
                let mut entries = self.entries.lock();
                entries.remove(&id);
                self.save(&entries)?;
                drop(entries);
                Ok(Reply::Done)
            }
        }
    }

    fn connect(&self, form: Connect) -> Result<Reply, Failure> {
        if form.remember && self.state.is_none() {
            return Err(Failure::new(
                "state_required",
                "Start the server with a persistent state directory to remember credentials",
            ));
        }
        let mut url = parse(&form.url)?;
        if let Some(username) = form.username.filter(|username| !username.is_empty()) {
            if username.contains([':', '@', '/', '\\']) {
                return Err(Failure::new("invalid", "Invalid user name"));
            }
            url.user = Some(username);
        }
        let key = match form.key.filter(|key| !key.is_empty()) {
            Some(name) if url.scheme == Scheme::Sftp => {
                Some(ssh_key(&name).ok_or_else(|| Failure::new("invalid", "No such private key"))?)
            }
            Some(_) => {
                return Err(Failure::new(
                    "invalid",
                    "Only SFTP locations sign in with a key",
                ));
            }
            None => None,
        };
        let hub = self.hub()?;
        hub.set_insecure_allowed(&url, form.allow_http);
        hub.set_key_file(&url, key.as_ref().map(|(_, path)| path.clone()));
        match hub.sign_in(&url, form.password, form.remember && self.state.is_some()) {
            Ok(entry) if entry.is_dir_like() => (),
            Ok(_) => {
                return Err(Failure::new(
                    "invalid",
                    "Connection URL must name a directory",
                ));
            }
            Err(RemoteError::HostKeyUnknown(key)) => return Ok(self.challenge(key, false)),
            Err(RemoteError::HostKeyChanged(key)) => return Ok(self.challenge(key, true)),
            Err(error) => return Err(remote_error(error)),
        }
        // Saved URLs are user-input URLs: escape literal percent signs before re-parsing.
        let url = url.to_string().replace('%', "%25");
        let mut entries = self.entries.lock();
        let id = entries.values().find(|entry| entry.url == url).map_or_else(
            || self.next.fetch_add(1, Ordering::Relaxed),
            |entry| entry.id,
        );
        if entries.len() >= 32 && !entries.contains_key(&id) {
            return Err(Failure::new("limit", "At most 32 connections can be saved"));
        }
        let connection = Connection {
            id,
            label: if form.label.trim().is_empty() {
                url.clone()
            } else {
                form.label
            },
            url,
            path: format!("{PREFIX}{id}/"),
            connected: true,
            key: key.map(|(name, _)| name),
        };
        entries.insert(id, connection.clone());
        self.save(&entries)?;
        drop(entries);
        Ok(Reply::Connected(connection))
    }

    fn challenge(&self, key: HostKey, changed: bool) -> Reply {
        let mut pending = self.pending.lock();
        if pending.len() >= 32 {
            pending.clear();
        }
        let id = self.next.fetch_add(1, Ordering::Relaxed);
        let reply = HostKeyChallenge {
            id,
            host: key.host.clone(),
            algorithm: key.algorithm.clone(),
            fingerprint: key.fingerprint.clone(),
            changed,
        };
        pending.insert(id, key);
        drop(pending);
        Reply::HostKey(reply)
    }

    fn save(&self, entries: &BTreeMap<u64, Connection>) -> Result<(), Failure> {
        let Some(state) = &self.state else {
            return Ok(());
        };
        let bytes = serde_json::to_vec_pretty(entries)
            .map_err(|error| Failure::new("state", error.to_string()))?;
        let mut temporary = tempfile::NamedTempFile::new_in(state).map_err(local_error)?;
        temporary.write_all(&bytes).map_err(local_error)?;
        temporary
            .persist(state.join("connections.json"))
            .map_err(|error| local_error(error.error))?;
        Ok(())
    }

    pub(crate) fn resolve(&self, path: &str) -> Result<RemoteUrl, Failure> {
        let rest = path
            .strip_prefix(PREFIX)
            .ok_or_else(|| Failure::new("invalid", "Expected a registered remote location"))?;
        let (id, relative) = rest.split_once('/').unwrap_or((rest, ""));
        let id = id
            .parse::<u64>()
            .map_err(|_error| Failure::new("invalid", "Invalid connection handle"))?;
        if relative.contains(['\\', '\0'])
            || relative.split('/').any(|part| part == ".." || part == ".")
        {
            return Err(Failure::new(
                "forbidden",
                "Path is outside the remote export",
            ));
        }
        let entry = self
            .entries
            .lock()
            .get(&id)
            .cloned()
            .ok_or_else(|| Failure::new("missing", "Connection not found"))?;
        if !entry.connected {
            return Err(Failure::new(
                "disconnected",
                "Reconnect this location before opening it",
            ));
        }
        Ok(parse(&entry.url)?.join(relative))
    }

    pub(crate) fn list(&self, path: &str) -> Result<Vec<arke_core::Entry>, Failure> {
        self.hub()?.list(&self.resolve(path)?).map_err(remote_error)
    }

    pub(crate) fn local_preview(&self, path: &str) -> Result<PathBuf, Failure> {
        self.hub()?
            .fetch(&self.resolve(path)?, arke_remote::hub::PREVIEW_MAX)
            .map_err(remote_error)
    }
}

impl Drop for Connections {
    fn drop(&mut self) {
        // A Remotes runtime may be dropped by Axum's async task. Shut it down off that runtime.
        if let Some(hub) = self.hub.get_mut().take()
            && let Ok(thread) = std::thread::Builder::new()
                .name("remote-shutdown".into())
                .spawn(move || drop(hub))
        {
            let _ = thread.join();
        }
    }
}

/// The server account's `~/.ssh`.
fn ssh_dir() -> Option<PathBuf> {
    std::env::home_dir().map(|home| home.join(".ssh"))
}

/// The private keys in the server account's `~/.ssh`, by file name.
fn ssh_keys() -> Vec<String> {
    ssh_dir().map_or_else(Vec::new, |dir| keys_in(&dir))
}

/// The private key named `name` in the server account's `~/.ssh`, with its path.
fn ssh_key(name: &str) -> Option<(String, PathBuf)> {
    key_in(&ssh_dir()?, name)
}

/// The private keys in `dir`, by file name: the files that start as a private key does,
/// OpenSSH's or PEM's. At most 64.
fn keys_in(dir: &Path) -> Vec<String> {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut keys: Vec<String> = entries
        .filter_map(Result::ok)
        .filter_map(|entry| entry.file_name().into_string().ok())
        .filter(|name| key_in(dir, name).is_some())
        .take(64)
        .collect();
    keys.sort();
    keys
}

/// The private key named `name` in `dir`, with its path: only a plain file name, and only a
/// file that starts as a private key does.
fn key_in(dir: &Path, name: &str) -> Option<(String, PathBuf)> {
    use std::io::Read as _;
    if name.is_empty() || name.starts_with('.') || name.contains(['/', '\\', '\0']) {
        return None;
    }
    let path = dir.join(name);
    if !std::fs::metadata(&path).ok()?.is_file() {
        return None;
    }
    let mut head = [0u8; 64];
    let read = std::fs::File::open(&path).ok()?.read(&mut head).ok()?;
    let head = String::from_utf8_lossy(&head[..read]);
    (head.starts_with("-----BEGIN ") && head.contains("PRIVATE KEY"))
        .then(|| (name.to_owned(), path))
}

fn parse(text: &str) -> Result<RemoteUrl, Failure> {
    let url = RemoteUrl::parse_input(text)
        .ok_or_else(|| Failure::new("invalid", "Enter an SFTP or HTTP(S) WebDAV URL"))?;
    if url.scheme == Scheme::Mtp || url.user.as_ref().is_some_and(|user| user.contains(':')) {
        return Err(Failure::new(
            "invalid",
            "Use a separate password field and an SFTP or WebDAV URL",
        ));
    }
    Ok(url)
}

pub(crate) fn remote_error(error: RemoteError) -> Failure {
    let code = match &error {
        RemoteError::NeedsLogin | RemoteError::LoginFailed => "credentials",
        RemoteError::Insecure => "insecure_http",
        RemoteError::Certificate => "certificate",
        RemoteError::NotFound => "missing",
        RemoteError::Exists => "conflict",
        RemoteError::Denied => "forbidden",
        _ => "remote",
    };
    Failure::new(code, error.to_string())
}
fn local_error(error: std::io::Error) -> Failure {
    Failure::new("state", error.to_string())
}

#[cfg(test)]
#[expect(clippy::unwrap_used, reason = "a failing test should stop right there")]
mod tests {
    use super::*;

    #[test]
    fn only_private_keys_in_the_folder_are_offered() {
        let dir = tempfile::tempdir().unwrap();
        let key = "-----BEGIN OPENSSH PRIVATE KEY-----\nb3BlbnNzaC1rZXktdjEAAAAA\n";
        std::fs::write(dir.path().join("id_ed25519"), key).unwrap();
        std::fs::write(dir.path().join("id_ed25519.pub"), "ssh-ed25519 AAAA test").unwrap();
        std::fs::write(dir.path().join("known_hosts"), "host ssh-ed25519 AAAA").unwrap();
        std::fs::write(
            dir.path().join("deploy.pem"),
            "-----BEGIN RSA PRIVATE KEY-----\n",
        )
        .unwrap();
        std::fs::create_dir(dir.path().join("sub")).unwrap();
        assert_eq!(keys_in(dir.path()), ["deploy.pem", "id_ed25519"]);
        assert!(key_in(dir.path(), "id_ed25519").is_some());
        for name in [
            "id_ed25519.pub",
            "known_hosts",
            "sub",
            "../id_ed25519",
            "",
            ".hidden",
        ] {
            assert!(key_in(dir.path(), name).is_none(), "{name}");
        }
    }
}
