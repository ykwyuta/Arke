//! The desktop and browser use one selection implementation.

/// Multi-selection specialized to native directory entries.
pub type Selection = arke_types::selection::Selection<crate::Entry>;

#[cfg(test)]
use crate::Entry;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::entry::EntryKind;
    use std::sync::Arc;

    fn entries(names: &[&str]) -> Vec<Entry> {
        names
            .iter()
            .map(|n| Entry::new(*n, EntryKind::File, 0, None, 0))
            .collect()
    }

    fn selected(sel: &Selection, list: &[Entry]) -> Vec<String> {
        list.iter()
            .filter(|e| sel.contains(&e.name))
            .map(|e| e.name.to_string())
            .collect()
    }

    #[test]
    fn names_in_another_case_take_the_entry_spelling() {
        let list = entries(&["Projects", "readme.md", "Ärger"]);
        let mut sel = Selection::default();
        sel.select_names(["projects".into(), "ärger".into()]);
        assert!(sel.adopt_case(&list));
        assert_eq!(selected(&sel, &list), ["Projects", "Ärger"]);
        assert!(
            sel.cursor_index(&list, None).is_some(),
            "the cursor follows"
        );
        assert!(!sel.adopt_case(&list), "nothing left to fix");
        // An exact match wins; a name that isn't there at all stays as it is.
        let both = entries(&["foo", "Foo"]);
        sel.select_names(["Foo".into(), "gone".into()]);
        assert!(!sel.adopt_case(&both));
        assert_eq!(selected(&sel, &both), ["Foo"]);
    }

    #[test]
    fn click_ctrl_click_shift_click() {
        let list = entries(&["a", "b", "c", "d", "e"]);
        let mut sel = Selection::default();
        sel.select_only(&list, 1);
        assert_eq!(selected(&sel, &list), ["b"]);
        sel.toggle(&list, 3);
        assert_eq!(selected(&sel, &list), ["b", "d"]);
        // Anchor at d, Shift to a: replaced with a..=d.
        sel.extend_to(&list, 0, false);
        assert_eq!(selected(&sel, &list), ["a", "b", "c", "d"]);
        assert_eq!(sel.cursor_index(&list, None), Some(0));
        // Ctrl unselects c, then Ctrl+Shift to e: keeps the selection and adds c..=e.
        sel.toggle(&list, 2);
        assert_eq!(selected(&sel, &list), ["a", "b", "d"]);
        sel.extend_to(&list, 4, true);
        assert_eq!(selected(&sel, &list), ["a", "b", "c", "d", "e"]);
    }

    #[test]
    fn the_cursor_moves_without_changing_the_selection() {
        let list = entries(&["a", "b", "c", "d"]);
        let mut sel = Selection::default();
        sel.select_only(&list, 0);
        let before = sel.revision();
        sel.move_cursor(&list, 2);
        assert_ne!(sel.revision(), before);
        assert_eq!(selected(&sel, &list), ["a"]);
        assert_eq!(sel.cursor_index(&list, None), Some(2));
        // Ctrl+Space then picks the item the cursor is on.
        sel.toggle(&list, 2);
        assert_eq!(selected(&sel, &list), ["a", "c"]);
        // Past the end nothing moves.
        sel.move_cursor(&list, 9);
        assert_eq!(sel.cursor_index(&list, None), Some(2));
    }

    #[test]
    fn selection_survives_reorder_and_removal() {
        let list = entries(&["a", "b", "c"]);
        let mut sel = Selection::default();
        sel.select_only(&list, 0);
        sel.extend_to(&list, 1, false);
        let reordered = entries(&["c", "b", "a"]);
        assert_eq!(selected(&sel, &reordered), ["b", "a"]);
        assert_eq!(sel.cursor_index(&reordered, Some(1)), Some(1));
        sel.remove_names(&[Arc::from("a")]);
        assert_eq!(sel.len(), 1);
        sel.retain_existing(&entries(&["c"]));
        assert!(sel.is_empty());
    }

    #[test]
    fn retain_visible_drops_hidden_items_cursor_and_anchor() {
        let list = entries(&["a", "b", "c"]);
        let mut sel = Selection::default();
        sel.select_only(&list, 0);
        sel.extend_to(&list, 2, false);
        // A filter leaves only "b" and "x" on screen.
        let shown = entries(&["b", "x"]);
        sel.retain_visible(&shown);
        assert_eq!(selected(&sel, &list), ["b"]);
        assert_eq!(sel.cursor(), None, "cursor was on hidden c");
        // The anchor (a) was hidden too: Shift now starts at the clicked item.
        sel.extend_to(&shown, 1, false);
        assert_eq!(selected(&sel, &shown), ["x"]);
    }

    #[test]
    fn every_change_moves_the_revision() {
        let list = entries(&["a", "b", "c"]);
        let mut sel = Selection::default();
        let mut seen = vec![sel.revision()];
        let mut step = |sel: &Selection, what: &str| {
            assert!(!seen.contains(&sel.revision()), "{what}");
            seen.push(sel.revision());
        };
        sel.select_only(&list, 0);
        step(&sel, "select_only");
        sel.toggle(&list, 1);
        step(&sel, "toggle");
        sel.extend_to(&list, 2, true);
        step(&sel, "extend_to");
        sel.remove_names(&[Arc::from("c")]);
        step(&sel, "remove_names");
        sel.retain_existing(&entries(&["a"]));
        step(&sel, "retain_existing");
        sel.select_all(&list);
        step(&sel, "select_all");
        sel.retain_visible(&entries(&["a", "b"]));
        step(&sel, "retain_visible");
        sel.clear();
        step(&sel, "clear");
        sel.select_name("x".into());
        step(&sel, "select_name");
        sel.select_names(["B".into()]);
        step(&sel, "select_names");
        assert!(sel.adopt_case(&list));
        step(&sel, "adopt_case");
        sel.set_cursor_name(Some("a".into()));
        step(&sel, "set_cursor_name");
        // A fresh selection doesn't reuse a number an earlier state had.
        let mut other = Selection::default();
        other.select_only(&list, 0);
        step(&other, "another selection");
        // Nothing to do: the revision stays.
        let before = sel.revision();
        sel.remove_names(&[Arc::from("gone")]);
        sel.retain_existing(&list);
        assert_eq!(sel.revision(), before);
    }

    #[test]
    fn select_all_and_missing_anchor() {
        let list = entries(&["a", "b", "c"]);
        let mut sel = Selection::default();
        sel.select_all(&list);
        assert_eq!(sel.len(), 3);
        // Without an anchor, Shift selects only the target.
        let mut fresh = Selection::default();
        fresh.extend_to(&list, 2, false);
        assert_eq!(selected(&fresh, &list), ["c"]);
    }
}
