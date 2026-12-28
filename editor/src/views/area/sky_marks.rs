//! What the sky a view is shown under makes of the modules of its scene that follow it, and the
//! times of day each that shows only at times does, in words: each found once it is asked about, so
//! a scene costs what of it shows however much of it follows the sky.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, OnceLock, PoisonError};

use engine::core::content::{Content, FolderReader};
use engine::systems::GameSettings;
use engine::systems::area::AreaModule;
use ui::words;

use super::AreaSnapshot;
use super::hour::{DayPreview, ShownSky, SkyFollowing};
use crate::doc::SceneDoc;

pub(crate) struct SkyMarks {
    doc: Arc<SceneDoc>,
    reader: Arc<FolderReader>,
    sky: ShownSky,
    /// The name of each time of the game's day, with the sky then under the same weather.
    times: OnceLock<Vec<(String, ShownSky)>>,
    following: Mutex<HashMap<String, Option<Arc<SkyFollowing>>>>,
    hours: Mutex<HashMap<String, Option<String>>>,
}

impl SkyMarks {
    pub fn of(snapshot: &AreaSnapshot, sky: ShownSky) -> SkyMarks {
        SkyMarks {
            doc: snapshot.doc.clone(),
            reader: snapshot.reader.clone(),
            sky,
            times: OnceLock::new(),
            following: Mutex::default(),
            hours: Mutex::default(),
        }
    }

    /// What the sky makes of the module at `pointer`: none where it follows no sky.
    pub fn following(&self, pointer: &str) -> Option<Arc<SkyFollowing>> {
        once(&self.following, pointer, || {
            let module = self.module(pointer)?;
            self.sky.following(&self.reader, module).map(Arc::new)
        })
    }

    /// The names of the times the module at `pointer` is there at: none for what is there at all of
    /// them, or at none under the weather shown.
    pub fn hours(&self, pointer: &str) -> Option<String> {
        self.following(pointer)?;
        once(&self.hours, pointer, || {
            let module = self.module(pointer)?;
            let times = self.times();
            let there: Vec<String> = (times.iter())
                .filter(|(_, sky)| {
                    let following = sky.following(&self.reader, module);
                    following.is_none_or(|following| !following.away)
                })
                .map(|(name, _)| words::capitalised(name))
                .collect();
            let sometimes = !there.is_empty() && there.len() < times.len();
            sometimes.then(|| there.join(", "))
        })
    }

    fn module(&self, pointer: &str) -> Option<&AreaModule> {
        Some(self.doc.module_at(pointer)?.module)
    }

    fn times(&self) -> &[(String, ShownSky)] {
        self.times.get_or_init(|| {
            let content: &Content = self.sky.content();
            let settings = content.try_built::<GameSettings>();
            let day = settings.and_then(|settings| settings.daylight.as_ref());
            let times = day.map_or(&[][..], |day| &day.times).iter();
            times
                .map(|time| {
                    let mut day = DayPreview::default();
                    day.show_at(time.from);
                    let sky = day.shown(content, 0, self.sky.sky().weather);
                    (time.name.0.clone(), sky)
                })
                .collect()
        })
    }
}

fn once<T: Clone>(
    kept: &Mutex<HashMap<String, Option<T>>>,
    pointer: &str,
    find: impl FnOnce() -> Option<T>,
) -> Option<T> {
    let mut kept = kept.lock().unwrap_or_else(PoisonError::into_inner);
    if let Some(found) = kept.get(pointer) {
        return found.clone();
    }
    let found = find();
    kept.insert(pointer.to_owned(), found.clone());
    found
}
