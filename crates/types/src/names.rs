//! Shared desktop/browser naming rules.

/// The names a rename of several items gives them, for `stem` and their extensions (with the
/// dot; none for a folder), as File Explorer names them (#1173): all `stem` when no two share an
/// extension, since they can't clash; else every one numbered, from 1 within each extension.
/// Extensions are told apart as the file system does, ignoring case; folders and files without
/// one are together, as their names would clash.
pub fn batch_names(stem: &str, exts: &[&str]) -> Vec<String> {
    let keys: Vec<String> = exts.iter().map(|ext| ext.to_lowercase()).collect();
    let mut counts: std::collections::HashMap<&str, usize> = std::collections::HashMap::new();
    for key in &keys {
        *counts.entry(key).or_default() += 1;
    }
    let numbered = counts.values().any(|&n| n > 1);
    let mut taken: std::collections::HashMap<&str, usize> = std::collections::HashMap::new();
    exts.iter()
        .zip(&keys)
        .map(|(ext, key)| {
            if !numbered {
                return format!("{stem}{ext}");
            }
            let n = taken.entry(key).or_default();
            *n += 1;
            format!("{stem} ({n}){ext}")
        })
        .collect()
}
