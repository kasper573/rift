//! What the clips of the game's sounds held when the folder last loaded: another program saves
//! over a clip, and what it held before is nowhere else by the time that is found.

use std::collections::{BTreeMap, HashMap};
use std::fs::File;
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::path::Path;
use std::sync::{Arc, Mutex, PoisonError};

use engine::core::audio::playback::SfxDef;
use engine::core::content::{AssetKind, ContentFile};
use rayon::prelude::*;
use ui::words;

use super::files::{FileBytes, FileStamp, ProjectFiles, content_holding};
use crate::names::title_of_file;

/// The clips as they were, on disk: those of a big game are more than it is worth to hold in memory
/// for the one that is saved over.
pub(super) struct HeldClips {
    /// The folder they are set aside in.
    folder: Arc<Path>,
    clips: HashMap<String, (FileStamp, Aside)>,
    /// The clips that couldn't be set aside, each with why.
    unheld: BTreeMap<String, String>,
}

impl HeldClips {
    /// None yet, those to come set aside in `folder`.
    pub(super) fn none_in(folder: &Path) -> HeldClips {
        HeldClips {
            folder: folder.into(),
            clips: HashMap::new(),
            unheld: BTreeMap::new(),
        }
    }

    /// The clips of `files`, those `earlier` held taken from there while they stand.
    pub(super) fn of(files: &ProjectFiles, earlier: &HeldClips) -> Arc<HeldClips> {
        let clips: Vec<(String, FileStamp)> = files
            .paths_of(SfxDef::TABLE)
            .par_iter()
            .filter_map(|sound| clip_of(files, sound))
            .filter_map(|clip| {
                let stamp = files.stamp_of(&clip)?;
                Some((clip, stamp))
            })
            .collect();
        let mut held = HeldClips::none_in(&earlier.folder);
        let mut file = None;
        for (clip, stamp) in clips {
            let aside = match earlier.clips.get(&clip) {
                Some((known, aside)) if *known == stamp => Some(aside.clone()),
                _ => match held.set_aside(&mut file, files, &clip) {
                    Ok(aside) => aside,
                    Err(why) => {
                        held.unheld.insert(clip.clone(), why.to_string());
                        None
                    }
                },
            };
            if let Some(aside) = aside {
                held.clips.insert(clip, (stamp, aside));
            }
        }
        Arc::new(held)
    }

    pub(super) fn get(&self, clip: &str) -> Option<FileBytes> {
        let (_, aside) = self.clips.get(clip)?;
        Some(aside.read().ok()?.into())
    }

    /// What is told of the clips that couldn't be set aside though `earlier` told of none of them: none
    /// where there are none.
    pub(super) fn told_since(&self, earlier: &HeldClips) -> Option<String> {
        let unheld = self.unheld.iter();
        let unheld: Vec<(&String, &String)> = unheld
            .filter(|(clip, _)| !earlier.unheld.contains_key(*clip))
            .collect();
        let (clip, why) = unheld.first()?;
        let (clips, them) = match unheld.len() {
            1 => (
                title_of_file(content_holding(clip).unwrap_or(clip.as_str())),
                "it",
            ),
            many => (words::counted(many, "clip"), "them"),
        };
        Some(format!(
            "No copy of {clips} can be kept, so what another program saves over {them} can't be undone: {why}"
        ))
    }

    /// Sets the clip at `path` aside in `file`, made when the first is.
    fn set_aside(
        &self,
        file: &mut Option<Arc<Mutex<File>>>,
        files: &ProjectFiles,
        path: &str,
    ) -> io::Result<Option<Aside>> {
        let Some(bytes) = files.get(path) else {
            return Ok(None);
        };
        let file = match file {
            Some(file) => file,
            None => {
                std::fs::create_dir_all(&self.folder)?;
                file.insert(Arc::new(Mutex::new(tempfile::tempfile_in(&self.folder)?)))
            }
        };
        let mut to = file.lock().unwrap_or_else(PoisonError::into_inner);
        let from = to.seek(SeekFrom::End(0))?;
        to.write_all(&bytes)?;
        Ok(Some(Aside {
            file: file.clone(),
            from,
            length: bytes.len(),
        }))
    }
}

/// Bytes set aside in a file that is gone once nothing set aside in it is held.
#[derive(Clone)]
struct Aside {
    file: Arc<Mutex<File>>,
    from: u64,
    length: usize,
}

impl Aside {
    fn read(&self) -> io::Result<Vec<u8>> {
        let mut file = self.file.lock().unwrap_or_else(PoisonError::into_inner);
        file.seek(SeekFrom::Start(self.from))?;
        let mut bytes = vec![0; self.length];
        file.read_exact(&mut bytes)?;
        Ok(bytes)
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
