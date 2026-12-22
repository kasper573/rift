//! The one way a value is written into a dump, so equal values are equal bytes.

use std::fs;
use std::io;
use std::path::Path;

use engine::core::content::serial::json_of;
use serde::Serialize;

/// Writes `value` as the JSON file at `path`, making the folders it lies in: the keys of every
/// object sorted bytewise, every list in its own order, and each number in the shortest text that
/// reads back to the same bits in its own width. A content id in it is written as its path where
/// the caller runs in the content's scope.
pub fn write<T: Serialize>(path: &Path, value: &T) -> io::Result<()> {
    let mut json = json_of(value)?;
    json.sort_all_objects();
    let mut bytes = serde_json::to_vec_pretty(&json)?;
    bytes.push(b'\n');
    if let Some(folder) = path.parent() {
        fs::create_dir_all(folder)?;
    }
    fs::write(path, bytes)
}
