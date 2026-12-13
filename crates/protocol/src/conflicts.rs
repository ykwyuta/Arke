//! Browser choices reference server-held native scan results, never browser-supplied OS paths.
use serde::{Deserialize, Serialize};
/// One native name conflict.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Conflict {
    /// Destination-relative name.
    pub name: String,
    /// Incoming bytes.
    pub incoming: u64,
    /// Existing bytes.
    pub existing: u64,
    /// Both entries are plain files and may be replaced.
    pub replaceable: bool,
}
/// A pending copy or move plan.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct CopyPlan {
    /// Opaque native scan handle.
    pub id: u64,
    /// User choices required, in order.
    pub conflicts: Vec<Conflict>,
}
/// Explicit conflict decision.
#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum ConflictChoice {
    /// Choose a free sibling name.
    KeepBoth,
    /// Replace exactly the observed destination file.
    Replace,
    /// Do not copy or move this item.
    Skip,
}
