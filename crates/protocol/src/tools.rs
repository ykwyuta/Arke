//! Read-only inspection and native watch handles.
use serde::{Deserialize, Serialize};
/// File/folder metadata and computed size.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Properties {
    /// Export-relative location.
    pub path: String,
    /// Displayable native metadata.
    pub fields: Vec<(String, String)>,
}
/// One directory watch version.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct WatchStatus {
    /// Watch handle.
    pub id: u64,
    /// Monotonic change sequence.
    pub version: u64,
}

/// A request-only secret whose debug representation is redacted.
#[derive(Clone, Serialize, Deserialize)]
#[serde(transparent)]
pub struct Secret(pub String);
impl std::fmt::Debug for Secret {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("[redacted]")
    }
}
