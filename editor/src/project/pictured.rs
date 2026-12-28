//! The pictures of the scenes the views show, each of the game it is told with. Those in sight are
//! worked out by the job that brings the game to its files, so a view never shows the one without the
//! other; those of pages behind others once nothing in sight waits.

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
use crate::pools::drop_in_background;
use crate::views::area::placement::copy_bounds;

/// The scenes the views show, by the bundle of each.
pub type ScenesShown = BTreeMap<String, SceneShown>;

/// How a scene is shown.
#[derive(Clone, Debug, PartialEq)]
pub struct SceneShown {
    /// The rows hidden in it.
    pub hidden: BTreeSet<String>,
    /// Whether a view draws it, rather than keep it on a page behind another.
    pub in_sight: bool,
}

/// Scenes to be pictured, by the bundle of each, with the rows hidden in it.
pub(super) type ScenesToPicture = Vec<(String, BTreeSet<String>)>;

/// The scene of a bundle as the views show it.
pub struct PicturedScene {
    pub pictured: Pictured,
    pub picture: Arc<Picture>,
    /// What each copy of a saved group covers on the ground, by its node's pointer.
    pub copy_bounds: Arc<HashMap<String, Rect<Meters>>>,
}

/// The scenes pictured of one game, by the bundle of each.
#[derive(Default)]
pub(super) struct PicturedScenes(HashMap<String, KeptPicture>);

/// A scene pictured as it was shown: none of one the game doesn't hold.
struct KeptPicture {
    hidden: BTreeSet<String>,
    scene: Option<Arc<PicturedScene>>,
}

impl Project {
    /// The scene of `bundle` as the content in hand has it: none while no view was yet found to show
    /// it, nor of one the content doesn't hold.
    pub(crate) fn pictured(&self, bundle: &str) -> Option<&Arc<PicturedScene>> {
        self.pictured.0.get(bundle)?.scene.as_ref()
    }

    /// Whether the scene of `bundle` may yet be pictured of the content in hand: no view was found to
    /// show it so far.
    pub(crate) fn yet_to_picture(&self, bundle: &str) -> bool {
        self.content.is_some() && !self.pictured.0.contains_key(bundle)
    }

    /// Has the pictures of `scenes`, those the views show, kept with the content in hand.
    pub(crate) fn show_scenes(&mut self, scenes: ScenesShown) {
        self.scenes_shown = scenes;
    }

    /// The scenes in sight that aren't pictured of the content in hand as they are shown.
    pub(super) fn unpictured_in_sight(&self) -> impl Iterator<Item = (&String, &SceneShown)> {
        self.unpictured().filter(|(_, shown)| shown.in_sight)
    }

    pub(super) fn unpictured(&self) -> impl Iterator<Item = (&String, &SceneShown)> {
        let shown = self.scenes_shown.iter();
        shown.filter(|(bundle, shown)| !self.pictured.hold(bundle, shown))
    }
}

impl PicturedScenes {
    fn hold(&self, bundle: &str, shown: &SceneShown) -> bool {
        let kept = self.0.get(bundle);
        kept.is_some_and(|kept| kept.scene.is_none() || kept.hidden == shown.hidden)
    }

    /// The pictures of `scenes` in `content`.
    pub fn of(content: &Content, scenes: ScenesToPicture, off: &OffFrame) -> PicturedScenes {
        let pictured = scenes.into_par_iter().map(|(bundle, hidden)| {
            let scene = PicturedScene::of(content, &bundle, &hidden, off).map(Arc::new);
            (bundle, KeptPicture { hidden, scene })
        });
        PicturedScenes(pictured.collect())
    }

    /// Takes in `others`, pictured of the same game, and lets go of those not among `shown`.
    pub fn take_in(&mut self, others: PicturedScenes, shown: &ScenesShown) {
        let gone = self.0.extract_if(|bundle, _| !shown.contains_key(bundle));
        drop_in_background(gone.collect::<Vec<_>>());
        self.0.extend(others.0);
    }
}

impl PicturedScene {
    fn of(
        content: &Content,
        bundle: &str,
        hidden: &BTreeSet<String>,
        off: &OffFrame,
    ) -> Option<PicturedScene> {
        let pictured = match table_of(bundle)? {
            AreaDef::TABLE => Pictured::Area(content.by_path::<AreaDef>(bundle)?),
            GroupDef::TABLE => Pictured::Group(content.by_path::<GroupDef>(bundle)?),
            _ => return None,
        };
        let keep = |path: &[&str]| path.first().is_none_or(|node| !lies_in(hidden, node));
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
        })
    }
}

/// Whether `node` is one of `rows`, or lies in one of them.
fn lies_in(rows: &BTreeSet<String>, node: &str) -> bool {
    let mut folders = node.match_indices('/').map(|(slash, _)| &node[..slash]);
    rows.contains(node) || folders.any(|folder| rows.contains(folder))
}
