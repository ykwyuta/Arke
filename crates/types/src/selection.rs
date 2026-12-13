//! Multi-selection. Tracks selected names, so re-sorting, watcher deltas and filtering
//! never shift the selection onto other items.
//!
//! - `cursor`: keyboard cursor (last touched item); arrow keys move from here.
//! - `anchor`: start of a Shift range selection.
//!
//! Index arguments are positions in the list the caller currently shows (possibly filtered).

use std::collections::HashSet;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

/// The portable selection model needs only a stable name, not filesystem metadata.
pub trait NamedEntry {
    /// Name as listed, shared without allocating during selection changes.
    fn selection_name(&self) -> &Arc<str>;
}

/// Source of [`Selection::revision`] values, shared by every selection: a selection replaced by
/// a new one (`Selection::default()`) never comes back with a number an earlier state had, so a
/// cache keyed on the revision can't mistake one for the other.
static REVISIONS: AtomicU64 = AtomicU64::new(1);

/// Selected names plus keyboard cursor and range anchor (see the module docs).
#[derive(Debug, Clone)]
pub struct Selection<E: NamedEntry> {
    entry: std::marker::PhantomData<fn() -> E>,
    names: HashSet<Arc<str>>,
    cursor: Option<Arc<str>>,
    anchor: Option<Arc<str>>,
    /// See [`Self::revision`]; 0 for a new, empty selection.
    revision: u64,
}

fn position<E: NamedEntry>(entries: &[E], name: &str, hint: Option<usize>) -> Option<usize> {
    if let Some(ix) = hint
        && entries
            .get(ix)
            .is_some_and(|e| e.selection_name().as_ref() == name)
    {
        return Some(ix);
    }
    entries
        .iter()
        .position(|e| e.selection_name().as_ref() == name)
}

fn same_ignoring_case(a: &str, b: &str) -> bool {
    a.chars()
        .flat_map(char::to_lowercase)
        .eq(b.chars().flat_map(char::to_lowercase))
}

impl<E: NamedEntry> Selection<E> {
    /// Changes whenever the selection does (names, cursor or anchor), so what is derived from it
    /// (e.g. the selection's total size) can be kept until then. Two selections with the same
    /// revision are the same: values are unique across all selections, and a clone keeps its
    /// original's until either changes.
    pub const fn revision(&self) -> u64 {
        self.revision
    }

    /// Called by every method that changes the selection (see [`Self::revision`]).
    fn bump_revision(&mut self) {
        self.revision = REVISIONS.fetch_add(1, Ordering::Relaxed);
    }

    /// Number of selected items.
    pub fn len(&self) -> usize {
        self.names.len()
    }

    /// Nothing selected.
    pub fn is_empty(&self) -> bool {
        self.names.is_empty()
    }

    /// Whether the item named `name` is selected.
    pub fn contains(&self, name: &str) -> bool {
        self.names.contains(name)
    }

    /// Selected names, in no particular order.
    pub fn names(&self) -> impl Iterator<Item = &Arc<str>> {
        self.names.iter()
    }

    /// Name of the keyboard cursor item, if any (it may not be selected).
    pub const fn cursor(&self) -> Option<&Arc<str>> {
        self.cursor.as_ref()
    }

    /// Deselects everything and drops the range anchor; the cursor stays.
    pub fn clear(&mut self) {
        if self.names.is_empty() && self.anchor.is_none() {
            return;
        }
        self.names.clear();
        self.anchor = None;
        self.bump_revision();
    }

    /// Selects only this name (e.g. the folder we just came up from; it may not be loaded yet).
    pub fn select_name(&mut self, name: Arc<str>) {
        self.names.clear();
        self.names.insert(Arc::clone(&name));
        self.cursor = Some(Arc::clone(&name));
        self.anchor = Some(name);
        self.bump_revision();
    }

    /// Selects several names (e.g. pasted items), cursor on the first.
    pub fn select_names(&mut self, names: impl IntoIterator<Item = Arc<str>>) {
        self.names.clear();
        self.names.extend(names);
        let first = self.names.iter().next().cloned();
        self.anchor.clone_from(&first);
        self.cursor = first;
        self.bump_revision();
    }

    /// Gives names that aren't in `entries` as spelled, but are there in another case, the entry's
    /// spelling. Windows names ignore case, and a name taken from a typed path or one another
    /// program passed may not match the folder's (#7). Returns whether anything changed.
    pub fn adopt_case(&mut self, entries: &[E]) -> bool {
        let respell = |name: &Arc<str>| -> Option<Arc<str>> {
            if entries.iter().any(|e| e.selection_name() == name) {
                return None;
            }
            entries
                .iter()
                .find(|e| same_ignoring_case(e.selection_name(), name))
                .map(|e| Arc::clone(e.selection_name()))
        };
        let mut changed = false;
        let names: Vec<Arc<str>> = self.names.drain().collect();
        for name in names {
            match respell(&name) {
                Some(entry) => {
                    changed = true;
                    self.names.insert(entry);
                }
                None => {
                    self.names.insert(name);
                }
            }
        }
        for slot in [&mut self.cursor, &mut self.anchor] {
            if let Some(entry) = slot.as_ref().and_then(respell) {
                *slot = Some(entry);
                changed = true;
            }
        }
        if changed {
            self.bump_revision();
        }
        changed
    }

    /// Sets cursor and anchor without changing the selection (e.g. pre-pointing at a folder after
    /// navigation).
    pub fn set_cursor_name(&mut self, name: Option<Arc<str>>) {
        self.anchor.clone_from(&name);
        self.cursor = name;
        self.bump_revision();
    }

    /// Name of the item the cursor is on.
    pub fn cursor_name(&self) -> Option<&Arc<str>> {
        self.cursor.as_ref()
    }

    /// Cursor position in the list. `hint` is the last known position, checked before a linear
    /// scan.
    pub fn cursor_index(&self, entries: &[E], hint: Option<usize>) -> Option<usize> {
        position(entries, self.cursor.as_deref()?, hint)
    }

    /// Click / arrow key: select just this item.
    pub fn select_only(&mut self, entries: &[E], ix: usize) {
        let Some(entry) = entries.get(ix) else { return };
        self.names.clear();
        self.names.insert(Arc::clone(entry.selection_name()));
        self.cursor = Some(Arc::clone(entry.selection_name()));
        self.anchor = Some(Arc::clone(entry.selection_name()));
        self.bump_revision();
    }

    /// Ctrl+click / Ctrl+Space: toggle this item and make it the new anchor.
    pub fn toggle(&mut self, entries: &[E], ix: usize) {
        let Some(entry) = entries.get(ix) else { return };
        if !self.names.remove(entry.selection_name()) {
            self.names.insert(Arc::clone(entry.selection_name()));
        }
        self.cursor = Some(Arc::clone(entry.selection_name()));
        self.anchor = Some(Arc::clone(entry.selection_name()));
        self.bump_revision();
    }

    /// Ctrl+arrow: puts the cursor on `ix` and leaves the selection and the range anchor as they
    /// are.
    pub fn move_cursor(&mut self, entries: &[E], ix: usize) {
        let Some(entry) = entries.get(ix) else { return };
        self.cursor = Some(Arc::clone(entry.selection_name()));
        self.bump_revision();
    }

    /// Shift+click / Shift+arrow: select from the anchor to `ix`. With `additive` (Ctrl+Shift)
    /// the existing selection is kept. If the anchor is gone, `ix` becomes the anchor.
    pub fn extend_to(&mut self, entries: &[E], ix: usize, additive: bool) {
        let Some(entry) = entries.get(ix) else { return };
        let anchor_ix = self
            .anchor
            .as_deref()
            .and_then(|a| position(entries, a, None))
            .unwrap_or(ix);
        if !additive {
            self.names.clear();
        }
        let (lo, hi) = (anchor_ix.min(ix), anchor_ix.max(ix));
        self.names.extend(
            entries[lo..=hi]
                .iter()
                .map(|e| Arc::clone(e.selection_name())),
        );
        if self.anchor.is_none() {
            self.anchor = Some(Arc::clone(entry.selection_name()));
        }
        self.cursor = Some(Arc::clone(entry.selection_name()));
        self.bump_revision();
    }

    /// Ctrl+A. A few ms for 100k items (only Arc clones and hashing).
    pub fn select_all(&mut self, entries: &[E]) {
        self.names.clear();
        self.names
            .extend(entries.iter().map(|e| Arc::clone(e.selection_name())));
        self.bump_revision();
    }

    /// After a full content replacement, drops names that no longer exist.
    pub fn retain_existing(&mut self, entries: &[E]) {
        if self.names.is_empty() {
            return;
        }
        let present: HashSet<&str> = entries
            .iter()
            .map(|e| e.selection_name().as_ref())
            .collect();
        let before = self.names.len();
        self.names.retain(|n| present.contains(&**n));
        // Only removes: the count tells whether anything changed.
        if self.names.len() != before {
            self.bump_revision();
        }
    }

    /// Keeps only items in `entries` (the list on screen, e.g. after a filter), dropping the cursor
    /// and range anchor too when their item isn't there. Nothing hidden stays selected, so actions
    /// on the selection can't reach an item the user can't see.
    pub fn retain_visible(&mut self, entries: &[E]) {
        if self.names.is_empty() && self.cursor.is_none() && self.anchor.is_none() {
            return;
        }
        let present: HashSet<&str> = entries
            .iter()
            .map(|e| e.selection_name().as_ref())
            .collect();
        let before = self.names.len();
        self.names.retain(|n| present.contains(&**n));
        let mut changed = self.names.len() != before;
        if self.cursor.as_deref().is_some_and(|c| !present.contains(c)) {
            self.cursor = None;
            changed = true;
        }
        if self.anchor.as_deref().is_some_and(|a| !present.contains(a)) {
            self.anchor = None;
            changed = true;
        }
        if changed {
            self.bump_revision();
        }
    }

    /// Drops names reported deleted by the watcher, without scanning the list.
    pub fn remove_names(&mut self, removed: &[Arc<str>]) {
        let mut changed = false;
        for name in removed {
            changed |= self.names.remove(name);
        }
        if changed {
            self.bump_revision();
        }
    }
}

impl<E: NamedEntry> Default for Selection<E> {
    fn default() -> Self {
        Self {
            entry: std::marker::PhantomData,
            names: HashSet::new(),
            cursor: None,
            anchor: None,
            revision: 0,
        }
    }
}
