//! Paths as the browser sees them (the export's, `/...`, and servers', `remote://<id>/...`), and
//! what dropping files into a folder does. Plain functions, tested natively.

/// The folder `path` is in.
pub(crate) fn parent(path: &str) -> String {
    if let Some(rest) = path.strip_prefix("remote://") {
        let (id, relative) = rest.split_once('/').unwrap_or((rest, ""));
        let previous = relative
            .trim_end_matches('/')
            .rsplit_once('/')
            .map_or("", |(parent, _)| parent);
        return format!("remote://{id}/{previous}");
    }
    path.rsplit_once('/')
        .map_or(
            "/",
            |(parent, _)| if parent.is_empty() { "/" } else { parent },
        )
        .into()
}

/// The origin of a path: `remote://<id>/` for a server's, empty for the export's.
fn origin(path: &str) -> &str {
    path.strip_prefix("remote://")
        .and_then(|rest| rest.split_once('/').map(|(id, _)| id))
        .unwrap_or("")
}

/// What dropping `paths` into `destination` does: `None` when nothing (into itself, one of its
/// own folders or the folder they are in already), else whether it copies.
pub(crate) fn drop_effect(paths: &[String], destination: &str, copy_key: bool) -> Option<bool> {
    let inside = |path: &String| {
        destination == path
            || destination
                .strip_prefix(path.as_str())
                .is_some_and(|rest| rest.starts_with('/'))
    };
    if paths.is_empty() || paths.iter().any(inside) {
        return None;
    }
    let cross = paths.iter().any(|path| origin(path) != origin(destination));
    if !copy_key && !cross && paths.iter().all(|path| parent(path) == destination) {
        return None;
    }
    Some(copy_key || cross)
}

#[cfg(test)]
mod tests {
    use super::{drop_effect, parent};

    fn paths(list: &[&str]) -> Vec<String> {
        list.iter().map(|path| (*path).to_owned()).collect()
    }

    #[test]
    fn parents() {
        assert_eq!(parent("/Documents/a.txt"), "/Documents");
        assert_eq!(parent("/a.txt"), "/");
        assert_eq!(parent("remote://1/home/x"), "remote://1/home");
        assert_eq!(parent("remote://1/x"), "remote://1/");
    }

    #[test]
    fn drops_move_copy_or_do_nothing() {
        let docs = paths(&["/Documents/a.txt", "/Documents/b.txt"]);
        assert_eq!(drop_effect(&docs, "/Archive", false), Some(false));
        assert_eq!(drop_effect(&docs, "/Archive", true), Some(true));
        // Where they are already: nothing, but Ctrl makes copies there.
        assert_eq!(drop_effect(&docs, "/Documents", false), None);
        assert_eq!(drop_effect(&docs, "/Documents", true), Some(true));
        // A folder into itself or its own subfolder: nothing.
        let folder = paths(&["/Documents"]);
        assert_eq!(drop_effect(&folder, "/Documents", true), None);
        assert_eq!(drop_effect(&folder, "/Documents/Inner", false), None);
        assert_eq!(drop_effect(&folder, "/Documents2", false), Some(false));
        // To or from a server: always a copy.
        assert_eq!(drop_effect(&docs, "remote://1/home", false), Some(true));
        let remote = paths(&["remote://1/home/x"]);
        assert_eq!(drop_effect(&remote, "remote://1/tmp", false), Some(false));
        assert_eq!(drop_effect(&remote, "remote://2/tmp", false), Some(true));
        assert_eq!(drop_effect(&[], "/", false), None);
    }
}
