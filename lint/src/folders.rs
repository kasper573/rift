use std::path::Path;

use walkdir::{DirEntry, WalkDir};

/// A folder groups files: one that holds a single file only hides it a level deeper. The folders a
/// crate stands in by custom, those right under its root (`src`, `tests`), hold what they hold.
pub fn check(root: &Path, crates: &[&Path], out: &mut Vec<String>) {
    let shown = |entry: &DirEntry| {
        let name = entry.file_name().to_string_lossy();
        entry.depth() == 0 || !(name.starts_with('.') || name == "target")
    };
    let folders = WalkDir::new(root).into_iter().filter_entry(shown);
    let folders = folders.filter_map(Result::ok);
    for folder in folders.filter(|entry| entry.file_type().is_dir()) {
        let folder = folder.path();
        if folder.parent().is_some_and(|above| crates.contains(&above)) {
            continue;
        }
        let mut held = WalkDir::new(folder)
            .min_depth(1)
            .max_depth(1)
            .into_iter()
            .filter_map(Result::ok);
        if let (Some(alone), None) = (held.next(), held.next())
            && alone.file_type().is_file()
        {
            out.push(format!(
                "{}: the only file of its folder — keep it beside the folder instead",
                alone
                    .path()
                    .strip_prefix(root)
                    .unwrap_or(alone.path())
                    .display()
            ));
        }
    }
}
