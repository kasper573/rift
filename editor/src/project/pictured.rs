//! The pictures of the scenes the views show, each of the game it is told with: they are worked out
//! by the job that brings the game to its files, so a view never shows the one without the other.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::sync::Arc;

use engine::core::content::{Content, ContentFile, table_of};
use engine::core::math::Rect;
use engine::core::units::Meters;
use engine::core::work::OffFrame;
use engine::systems::area::group::GroupDef;
use engine::systems::area::{self, AreaDef, Kept, Picture, Pictured};
use rayon::prelude::*;

use super::Project;
use crate::views::area::placement::copy_bounds;

/// The scenes the views show, by the bundle of each, with the rows hidden in it.
pub type ScenesShown = BTreeMap<String, BTreeSet<String>>;

/// The scene of a bundle as the views show it.
pub struct PicturedScene {
    pub pictured: Pictured,
    pub picture: Arc<Picture>,
    /// What each copy of a saved group covers on the ground, by its node's pointer.
    pub copy_bounds: Arc<HashMap<String, Rect<Meters>>>,
    hidden: BTreeSet<String>,
}

/// The pictures of the scenes shown, by the bundle of each: none of one the game doesn't hold.
#[derive(Default, Clone)]
pub(super) struct PicturedScenes(HashMap<String, Option<Arc<PicturedScene>>>);

impl Project {
    /// The scene of `bundle` as the content in hand has it: none while no view was yet found to show
    /// it, nor of one the content doesn't hold.
    pub(crate) fn pictured(&self, bundle: &str) -> Option<&Arc<PicturedScene>> {
        self.pictured.0.get(bundle)?.as_ref()
    }

    /// Whether the scene of `bundle` may yet be pictured of the content in hand: no view was found to
    /// show it so far.
    pub(crate) fn yet_to_picture(&self, bundle: &str) -> bool {
        self.content.is_some() && !self.pictured.0.contains_key(bundle)
    }

    /// Has the pictures of `scenes`, those the views show, kept with the content in hand.
    pub(crate) fn show_scenes(&mut self, scenes: ScenesShown) {
        if self.scenes_shown != scenes {
            self.to_bring |= !self.pictured.hold(&scenes);
            self.scenes_shown = scenes;
        }
    }
}

impl PicturedScenes {
    /// Whether every one of `scenes` is here as it is shown, or isn't one the game holds.
    pub fn hold(&self, scenes: &ScenesShown) -> bool {
        scenes
            .iter()
            .all(|(bundle, hidden)| match self.0.get(bundle) {
                Some(Some(scene)) => scene.hidden == *hidden,
                Some(None) => true,
                None => false,
            })
    }

    /// The pictures of `scenes` in `content`, those of them that are here already kept.
    pub fn of(self, content: &Content, scenes: ScenesShown, off: &OffFrame) -> PicturedScenes {
        let known = |bundle: &str, hidden: &BTreeSet<String>| {
            let scene = self.0.get(bundle)?;
            let shows = |scene: &Arc<PicturedScene>| scene.hidden == *hidden;
            scene.as_ref().is_none_or(shows).then(|| scene.clone())
        };
        let pictured = scenes.into_par_iter().map(|(bundle, hidden)| {
            let scene = known(&bundle, &hidden)
                .unwrap_or_else(|| PicturedScene::of(content, &bundle, hidden, off).map(Arc::new));
            (bundle, scene)
        });
        PicturedScenes(pictured.collect())
    }
}

impl PicturedScene {
    fn of(
        content: &Content,
        bundle: &str,
        hidden: BTreeSet<String>,
        off: &OffFrame,
    ) -> Option<PicturedScene> {
        let pictured = match table_of(bundle)? {
            AreaDef::TABLE => Pictured::Area(content.by_path::<AreaDef>(bundle)?),
            GroupDef::TABLE => Pictured::Group(content.by_path::<GroupDef>(bundle)?),
            _ => return None,
        };
        let keep = |path: &[&str]| path.first().is_none_or(|node| !lies_in(&hidden, node));
        let kept = if hidden.is_empty() {
            Kept::All
        } else {
            Kept::Only(&keep)
        };
        let picture = area::picture(content, pictured, kept, off)?;
        Some(PicturedScene {
            pictured,
            copy_bounds: Arc::new(copy_bounds(&picture.placed)),
            picture: Arc::new(picture),
            hidden,
        })
    }
}

/// Whether `node` is one of `rows`, or lies in one of them.
fn lies_in(rows: &BTreeSet<String>, node: &str) -> bool {
    let mut folders = node.match_indices('/').map(|(slash, _)| &node[..slash]);
    rows.contains(node) || folders.any(|folder| rows.contains(folder))
}
