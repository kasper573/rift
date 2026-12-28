use std::collections::HashMap;
use std::sync::Arc;

use engine::core::content::gltf::{self, GltfInfo};

use super::ProjectFiles;

/// The glTF binaries of the game folder the editor has read, by their paths, with the hash of the
/// bytes each was read from. One read lets go of those the folder holds no more.
#[derive(Default)]
pub struct GltfCache(HashMap<String, (String, Option<Arc<GltfInfo>>)>);

impl GltfCache {
    /// The file at `path` as the loader reads it, when it reads.
    pub fn info(&mut self, files: &ProjectFiles, path: &str) -> Option<Arc<GltfInfo>> {
        let hash = files.stamp_of(path)?.to_string();
        if let Some((held, read)) = self.0.get(path)
            && *held == hash
        {
            return read.clone();
        }
        let read = files
            .get(path)
            .and_then(|bytes| gltf::inspect(&bytes).ok())
            .map(Arc::new);
        self.0.retain(|path, _| files.contains(path));
        self.0.insert(path.to_owned(), (hash, read.clone()));
        read
    }
}
