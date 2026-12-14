//! Connection control never returns passwords to a browser or serializes private keys.
use serde::{Deserialize, Serialize};

/// A connection form. Debug output deliberately redacts credentials.
#[derive(Clone, Serialize, Deserialize)]
pub struct Connect {
    /// Label for the saved location.
    pub label: String,
    /// SFTP or HTTP(S) WebDAV URL, without an embedded password.
    pub url: String,
    /// Optional user name (also accepted in the URL).
    pub username: Option<String>,
    /// Password or key passphrase; retained only by the native connection engine.
    pub password: Option<String>,
    /// Explicit consent for sending a password over plain HTTP WebDAV.
    pub allow_http: bool,
    /// Save credentials in the host OS credential store, never in the connection JSON.
    pub remember: bool,
    /// SFTP: sign in with this private key of the server's account (a file name in its
    /// `~/.ssh`, as [`RemoteCommand::SshKeys`] lists them); `password` is then its passphrase.
    #[serde(default)]
    pub key: Option<String>,
}
impl std::fmt::Debug for Connect {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Connect")
            .field("label", &self.label)
            .field("credentials", &"[redacted]")
            .finish_non_exhaustive()
    }
}

/// A saved location safe to display or persist in a browser.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Connection {
    /// Stable saved-location handle.
    pub id: u64,
    /// User-facing name.
    pub label: String,
    /// Canonical server URL, never a password.
    pub url: String,
    /// Portable path understood only for this registered location.
    pub path: String,
    /// This location is enabled and has passed its latest connection check.
    pub connected: bool,
    /// The private key it signs in with, by file name in the server account's `~/.ssh`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub key: Option<String>,
}

/// The key actually observed by the native SSH implementation.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct HostKeyChallenge {
    /// Opaque handle to the observed key held on the server.
    pub id: u64,
    /// Host and port, as in OpenSSH known_hosts.
    pub host: String,
    /// SSH key algorithm.
    pub algorithm: String,
    /// OpenSSH SHA256 fingerprint.
    pub fingerprint: String,
    /// The key differs from a previously trusted key.
    pub changed: bool,
}

/// One trusted SFTP host key.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct KnownHost {
    /// `host` or `[host]:port`, as written in known_hosts.
    pub host: String,
    /// Key type, e.g. `ssh-ed25519`.
    pub algorithm: String,
    /// OpenSSH SHA256 fingerprint; empty when the stored key cannot be read.
    pub fingerprint: String,
}

/// Connection control messages.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(tag = "action", content = "params", rename_all = "snake_case")]
pub enum RemoteCommand {
    /// Enumerate saved locations.
    List,
    /// The private keys of the server's account (file names in its `~/.ssh`) a location can
    /// sign in with. The keys themselves never leave the server.
    SshKeys,
    /// The SFTP host keys this server trusts (its known_hosts file).
    KnownHosts,
    /// Stop trusting one host key; the next connection to that host asks again.
    ForgetHost {
        /// `host` or `[host]:port`, as [`KnownHost::host`] gives it.
        host: String,
        /// Key type, e.g. `ssh-ed25519`.
        algorithm: String,
    },
    /// Connect or update a location, checking its root before it is saved.
    Connect(Connect),
    /// Confirm or reject the exact key held by the server; no browser-supplied key is trusted.
    ConfirmKey {
        /// Observed challenge handle.
        challenge: u64,
        /// Explicit user decision.
        accept: bool,
    },
    /// Disable a location and close its connection.
    Disconnect {
        /// Saved location handle.
        id: u64,
    },
    /// Remove a saved location and forget its credentials.
    Remove {
        /// Saved location handle.
        id: u64,
    },
}
