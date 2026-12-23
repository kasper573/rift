//! What the clips of the game's sounds held when the folder last loaded: another program saves
//! over a clip, and what it held before is nowhere else by the time that is found.

use std::collections::HashMap;
use std::sync::Arc;

use engine::core::audio::playback::SfxDef;
use engine::core::content::{AssetKind, ContentFile};
use rayon::prelude::*;

use super::files::{FileBytes, FileStamp, ProjectFiles};

#[derive(Default)]
pub(super) struct HeldClips(HashMap<String, (FileStamp, FileBytes)>);

impl HeldClips {
    /// The clips of `files`, those `earlier` held taken from there while they stand.
    pub(super) fn of(files: &ProjectFiles, earlier: &HeldClips) -> Arc<HeldClips> {
        let held = files
            .paths_of(SfxDef::TABLE)
            .par_iter()
            .filter_map(|sound| clip_of(files, sound))
            .filter_map(|clip| {
                let stamp = files.stamp_of(&clip)?;
                let bytes = match earlier.0.get(&clip) {
                    Some((known, bytes)) if *known == stamp => bytes.clone(),
                    _ => files.get(&clip)?,
                };
                Some((clip, (stamp, bytes)))
            })
            .collect();
        Arc::new(HeldClips(held))
    }

    pub(super) fn get(&self, clip: &str) -> Option<FileBytes> {
        self.0.get(clip).map(|(_, bytes)| bytes.clone())
    }
}

/// The clip of the sound at `path`, whichever container it is in.
pub fn clip_of(files: &ProjectFiles, path: &str) -> Option<String> {
    let mut clips = AssetKind::Audio
        .extensions()
        .iter()
        .map(|ext| format!("{path}.{ext}"));
    clips.find(|clip| files.contains(clip))
}
