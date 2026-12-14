//! Portable workspace preferences and service status.
use serde::{Deserialize, Serialize};

/// A native sort column.
#[derive(Clone, Copy, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum SortColumn {
    /// Natural file name.
    #[default]
    Name,
    /// Last modified time.
    Modified,
    /// File category.
    Type,
    /// Size.
    Size,
    /// Created time.
    Created,
    /// File extension.
    Extension,
    /// Native attributes.
    Attributes,
    /// Pixel count.
    Dimensions,
}
/// Folder view used by a browser pane.
#[derive(Clone, Copy, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum ViewMode {
    /// Details rows.
    #[default]
    Details,
    /// Icons with thumbnails.
    Icons,
    /// Photo contact sheet.
    Photos,
    /// Miller columns.
    Columns,
}
/// How folders are placed among files.
#[derive(Clone, Copy, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum FolderOrder {
    /// Folders lead in both directions.
    #[default]
    First,
    /// Folder block follows the sort direction.
    Directional,
    /// Sort files and folders together.
    Mixed,
}
/// Listing preferences, interpreted by the existing native sort engine.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct ViewOptions {
    /// Sort column.
    pub sort: SortColumn,
    /// Direction.
    pub ascending: bool,
    /// Placement of folders.
    pub folders: FolderOrder,
    /// Include hidden items.
    pub hidden: bool,
    /// Display mode.
    pub mode: ViewMode,
}
impl Default for ViewOptions {
    fn default() -> Self {
        Self {
            sort: SortColumn::Name,
            ascending: true,
            folders: FolderOrder::First,
            hidden: false,
            mode: ViewMode::Details,
        }
    }
}
/// One saved tab, including both pane locations.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct SavedTab {
    /// Left and right locations.
    pub paths: [String; 2],
    /// Whether both panes are visible.
    pub split: bool,
}
/// A saved workspace.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct SavedWorkspace {
    /// User-facing name.
    pub name: String,
    /// Tabs in display order.
    pub tabs: Vec<SavedTab>,
}
/// Whether opened local items contribute to the original search ranking.
#[derive(Clone, Copy, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum HistoryMode {
    /// Keep bounded, decaying visit weights.
    #[default]
    Remember,
    /// Do not record or rank by visits.
    Disabled,
}
/// Browser preferences persisted by the service.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Preferences {
    /// Theme.
    pub dark: bool,
    /// Locale (empty means system).
    pub language: String,
    /// Directory preferences.
    pub view: ViewOptions,
    /// Favorite locations.
    pub favorites: Vec<String>,
    /// Collected file/folder locations.
    pub shelf: Vec<String>,
    /// Named workspaces.
    pub workspaces: Vec<SavedWorkspace>,
    /// Last session.
    pub session: Vec<SavedTab>,
    /// Recent location/name searches.
    pub history: Vec<String>,
    /// Whether local file/folder visits are remembered for search ranking.
    pub visit_history: HistoryMode,
}
/// The change source actually active in the original index service.
#[derive(Clone, Copy, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum IndexSource {
    /// Native directory watches, with scanning as the fallback.
    #[default]
    Watching,
    /// The host journal is following live changes after replaying missed events.
    Journal,
}
/// Indexing status from the original index service.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct IndexStatus {
    /// Whether journal replay and live following are active.
    #[serde(default)]
    pub source: IndexSource,
    /// Searchable entries.
    pub count: Option<usize>,
    /// Building a replacement.
    pub building: bool,
    /// Entries scanned during build.
    pub scanned: usize,
    /// Deferred for host resources.
    pub waiting: bool,
    /// Some folders could not be watched.
    pub partial: bool,
}
/// A remembered visit to a folder or an opened file, for the Home page's recent list.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct RecentVisit {
    /// Export-relative location.
    pub path: String,
    /// A folder (visited) rather than a file (opened).
    pub is_dir: bool,
    /// What it is, for its icon.
    pub kind: arke_types::FileKind,
    /// Last visit, Unix seconds.
    pub last: u64,
}

/// An item of the server's recycle bin (or trash) that was deleted from inside the export.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct RecycledEntry {
    /// Opaque handle for [`crate::Operation::Restore`] and [`crate::Operation::Purge`].
    pub id: String,
    /// Its name.
    pub name: String,
    /// Export-relative path it was deleted from, where restoring puts it.
    pub original: String,
    /// When it was deleted, Unix seconds.
    pub deleted: Option<i64>,
    /// Bytes; for a folder the total of what is inside.
    pub size: u64,
    /// A folder.
    pub directory: bool,
    /// What it is, for its icon.
    pub category: arke_types::FileKind,
}
