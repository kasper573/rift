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
use engine::systems::area::{self, Area, AreaDef, Kept, Picture, Pictured};
use rayon::prelude::*;

use super::scene_files::scene_file;
use super::{Project, ProjectFiles, SceneVersion};
use crate::pools::drop_in_background;
use crate::views::area::nodes::{SceneBundle, StagedGroup};
use crate::views::area::placement::copy_bounds;
use crate::views::area::scene_map::{SceneMap, SceneStood};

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

/// A scene to be pictured, by its bundle, with the rows hidden in it.
pub(super) struct SceneToPicture {
    pub bundle: String,
    hidden: BTreeSet<String>,
    /// The scene as it was pictured last.
    before: Option<Arc<PicturedScene>>,
}

/// The scene of a bundle as the views show it.
pub struct PicturedScene {
    pub pictured: Pictured,
    /// The version of the scene it shows, where it is known.
    pub version: Option<SceneVersion>,
    pub picture: Arc<Picture>,
    /// What each copy of a saved group covers on the ground, by its node's pointer.
    pub copy_bounds: Arc<HashMap<String, Rect<Meters>>>,
    pub map: Arc<SceneMap>,
}

/// The files a game is of, with those of them it holds otherwise.
#[derive(Clone, Copy)]
pub(super) struct FilesOfGame<'a> {
    pub files: &'a ProjectFiles,
    pub behind: &'a BTreeSet<String>,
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
        // The first edit of a scene the editor didn't write keeps its file as it stood.
        let files = self.scenes_shown.keys().map(|bundle| scene_file(bundle));
        let files = files.filter(|file| !self.files.writes_alike(file));
        self.files.keep_at_hand(&self.work, files);
    }

    /// `scenes` as they are to be pictured.
    pub(super) fn to_picture<'s>(
        &self,
        scenes: impl Iterator<Item = (&'s String, &'s SceneShown)>,
    ) -> Vec<SceneToPicture> {
        scenes
            .map(|(bundle, shown)| SceneToPicture {
                bundle: bundle.clone(),
                hidden: shown.hidden.clone(),
                before: self.pictured(bundle).cloned(),
            })
            .collect()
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

    /// The pictures of `scenes` in `content`, the game of `of`.
    pub fn of(
        content: &Content,
        of: FilesOfGame,
        scenes: Vec<SceneToPicture>,
        off: &OffFrame,
    ) -> PicturedScenes {
        let pictured = scenes.into_par_iter().map(|scene| {
            let SceneToPicture {
                bundle,
                hidden,
                before,
            } = scene;
            let before = before.as_deref();
            let version = if of.behind.contains(&scene_file(&bundle)) {
                before.and_then(|before| before.version)
            } else {
                of.files.scene_version(&bundle)
            };
            let scene = PicturedScene::of(content, (&bundle, version), &hidden, before, off);
            let scene = scene.map(Arc::new);
            (bundle, KeptPicture { hidden, scene })
        });
        PicturedScenes(pictured.collect())
    }

    pub fn bundles(&self) -> impl Iterator<Item = &str> {
        self.0.keys().map(String::as_str)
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
        (bundle, version): (&str, Option<SceneVersion>),
        hidden: &BTreeSet<String>,
        before: Option<&PicturedScene>,
        off: &OffFrame,
    ) -> Option<PicturedScene> {
        let (pictured, scene) = match table_of(bundle)? {
            AreaDef::TABLE => {
                let area = content.by_path::<AreaDef>(bundle)?;
                let def = content.table().shared(area)?;
                (Pictured::Area(area), SceneBundle::Area(def.clone()))
            }
            GroupDef::TABLE => {
                let group = content.by_path::<GroupDef>(bundle)?;
                let def = content.table().shared(group)?;
                let staged = StagedGroup::of(def.clone());
                (Pictured::Group(group), SceneBundle::Group(staged))
            }
            _ => return None,
        };
        let keep = |path: &[&str]| path.first().is_none_or(|node| !lies_in(hidden, node));
        let kept = if hidden.is_empty() {
            Kept::All
        } else {
            Kept::Only(&keep)
        };
        let picture = area::picture(content, pictured, kept, off)?;
        let before = before.map(|before| (&*before.picture.area, &before.map));
        let scene = (pictured, scene, version);
        let shown = PicturedScene::shown(content, scene, picture, hidden, before, off);
        Some(shown)
    }

    /// `scene` of `content` in its version, its ids those of the content, as `picture` shows it without the rows
    /// `hidden`; mapped going on from the map `before` of the area it was of.
    pub(crate) fn shown(
        content: &Content,
        (pictured, scene, version): (Pictured, SceneBundle, Option<SceneVersion>),
        picture: Picture,
        hidden: &BTreeSet<String>,
        before: Option<(&Area, &Arc<SceneMap>)>,
        off: &OffFrame,
    ) -> PicturedScene {
        let copy_bounds = copy_bounds(&picture.placed);
        let stood = SceneStood {
            content,
            bundle: scene,
            picture: &picture,
            copy_bounds: &copy_bounds,
            hidden,
        };
        PicturedScene {
            pictured,
            version,
            map: SceneMap::of(stood, before, off),
            copy_bounds: Arc::new(copy_bounds),
            picture: Arc::new(picture),
        }
    }
}

/// Whether `node` is one of `rows`, or lies in one of them.
fn lies_in(rows: &BTreeSet<String>, node: &str) -> bool {
    let mut folders = node.match_indices('/').map(|(slash, _)| &node[..slash]);
    rows.contains(node) || folders.any(|folder| rows.contains(folder))
}
