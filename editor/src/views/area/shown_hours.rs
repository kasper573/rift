//! The times of day at which each module that shows only at times does, in words.

use std::collections::HashMap;
use std::sync::Arc;

use engine::core::content::Content;
use engine::systems::GameSettings;
use engine::systems::area::Weather;
use ui::words;

use super::hour::DayPreview;
use super::{AreaSnapshot, SkyMarks, view_key};
use crate::app::Editor;

/// The hours of a view's rows, kept while what they were found from stays.
#[derive(Default)]
pub(crate) struct KeptHours {
    from: Option<(u64, u64, Weather)>,
    hours: Arc<HashMap<String, String>>,
}

/// The names of the times each module of `following`, what follows the sky, is there at, by its
/// pointer: nothing for what is there at all of them, or at none under the weather shown.
pub(crate) fn hours(
    editor: &mut Editor,
    listed: &str,
    snapshot: &AreaSnapshot,
    following: &SkyMarks,
) -> Arc<HashMap<String, String>> {
    let generation = editor
        .project
        .as_ref()
        .map_or(0, |project| project.content_generation);
    let area = snapshot.area();
    let views = &mut editor.views.area.views;
    let weather = views
        .get(&view_key(&snapshot.bundle))
        .map_or_else(|| area.weather.first(), |view| view.weather(area));
    let Some(view) = views.get_mut(listed) else {
        return Arc::default();
    };
    let kept = &mut view.scene.kept.hours;
    let from = (snapshot.made, generation, weather);
    if kept.from != Some(from) {
        kept.from = Some(from);
        kept.hours = Arc::new(found(generation, weather, snapshot, following));
    }
    kept.hours.clone()
}

fn found(
    generation: u64,
    weather: Weather,
    snapshot: &AreaSnapshot,
    following: &SkyMarks,
) -> HashMap<String, String> {
    if following.is_empty() {
        return HashMap::new();
    }
    let content: &Content = &snapshot.content;
    let times = content
        .try_built::<GameSettings>()
        .and_then(|settings| settings.daylight.as_ref())
        .map_or(&[][..], |day| &day.times);
    let skies: Vec<_> = times
        .iter()
        .map(|time| {
            let mut day = DayPreview::default();
            day.show_at(time.from);
            (&time.name, day.shown(content, generation, weather))
        })
        .collect();
    following
        .keys()
        .filter_map(|pointer| {
            let module = snapshot.module(pointer)?;
            let there: Vec<String> = skies
                .iter()
                .filter(|(_, sky)| {
                    sky.following(&snapshot.reader, module)
                        .is_none_or(|following| !following.away)
                })
                .map(|(name, _)| words::capitalised(&name.0))
                .collect();
            let sometimes = !there.is_empty() && there.len() < skies.len();
            sometimes.then(|| (pointer.clone(), there.join(", ")))
        })
        .collect()
}
