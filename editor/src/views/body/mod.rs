//! The view of a body: the body on a stage doing what its page has marked, in its hitbox and with
//! the points something hangs from, and under it the clip it plays with the moments marked on it.

pub mod clothes;
pub mod files;
pub mod grips;
pub mod hitbox;
pub mod motion;
pub(crate) mod page;
mod paints;
pub mod plays;
pub mod stage;
pub mod staged;
pub mod strip;
pub mod swap;

use std::collections::HashMap;
use std::sync::Arc;

use engine::core::content::gltf::{ClipKeys, NodeTree};
use engine::core::content::{Content, ContentFile, ModelRef};
use engine::core::geometry::Capsule;
use engine::core::units::Seconds;
use engine::systems::actor::body::{BodyDef, BodyHitbox};
use engine::systems::actor::rigging;
use engine::systems::actor::skeleton::{ClipName, ClothesGroup, PieceKey, TintName};
use engine::systems::actor::{ActorModel, BodyId};
use engine::systems::probe::EditorRegion;
use ui::egui::{self, Ui};
use ui::form;

use self::motion::PlayedMotion;
use super::area::viewport::StageClip;
use super::cues::Scrub;
use super::stage::StageState;
use crate::app::Editor;
use crate::project::{ContentEdit, GltfCache, ProjectFiles};
use crate::row_form;
use crate::shell;
use crate::views::ViewMap;

#[derive(Default)]
pub struct BodyViews {
    pub views: ViewMap<BodyView>,
    posed: HashMap<(usize, StageKey), PosedClip>,
}

/// The keys a clip plays on a rig, with the rig, which the entry holds so no other stands where it
/// stood.
pub struct PosedClip {
    rig: Arc<NodeTree>,
    keys: Option<Arc<ClipKeys>>,
}

/// A stage clip as a key: what it plays and through which pairs.
type StageKey = (String, usize, Option<Vec<(String, String)>>);

pub struct BodyView {
    /// The stance the stage shows the body in, by its word: none is always.
    pub stance: Option<String>,
    pub shown: PlayedMotion,
    /// The clip on the strip, where one of those that take turns was picked.
    pub clip: Option<ClipName>,
    /// The cell of *What it plays* that is open.
    pub cell: Option<plays::PlayCell>,
    /// Whether the plays few bodies have stand in the table.
    pub unfolded: bool,
    /// Whether a clip is being chosen for the open cell.
    pub picking: bool,
    /// The group of clothes in sight, and the piece whose fields are open.
    pub group: Option<ClothesGroup>,
    pub piece: Option<PieceKey>,
    /// The paint whose fields are open.
    pub paint: Option<TintName>,
    pub tried: Option<Tried>,
    /// The clothes the body wears on the stage, one a group.
    pub wears: HashMap<ClothesGroup, PieceKey>,
    pub scrub: Scrub,
    pub strip: strip::StripState,
    pub stage: StageState,
    pub hitbox: hitbox::HitboxHandles,
    pub grips: grips::Grips,
    /// What is picked on the stage, to set by number.
    pub chosen: Option<Chosen>,
    /// How far round its loop a body walking the stage has come, in metres.
    walked: f64,
}

impl BodyView {
    /// Has the stage play `shown` in the stance of the word `stance`, from its start.
    pub fn show_play(&mut self, shown: PlayedMotion, stance: Option<String>) {
        if self.shown != shown || self.stance != stance || self.clip.is_some() {
            self.scrub.restart();
        }
        self.shown = shown;
        self.stance = stance;
        self.clip = None;
        self.strip = strip::StripState::default();
    }

    /// Has the stage play `clip`, from its start.
    pub fn show_clip(&mut self, clip: ClipName) {
        if self.clip.as_ref() != Some(&clip) {
            self.scrub.restart();
        }
        self.clip = Some(clip);
        self.strip = strip::StripState::default();
    }
}

/// What is tried on the body, only to look at it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Tried {
    /// The item at this path, worn or held as a player would.
    Item(String),
    /// Somebody sitting on it.
    Rider,
}

/// A thing on the stage set by number once it is clicked.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Chosen {
    Hitbox,
    Handle(grips::HandleOf),
}

/// A clip in a file of a body, whether or not the body plays it.
#[derive(Clone, Debug, PartialEq)]
pub struct BodyClip {
    pub name: ClipName,
    pub file: ModelRef,
    pub animation: usize,
    pub length: Seconds,
    /// Which of the body's lists of clips made on other joints it is in.
    pub source: Option<usize>,
}

impl BodyClip {
    /// The clip as a stage plays it on `body`.
    pub fn on_stage(&self, body: &BodyDef) -> StageClip {
        let made_on = self.source.and_then(|source| body.retarget.get(source));
        StageClip {
            file: self.file.as_str().to_owned(),
            animation: self.animation,
            pairs: made_on.map(rigging::joint_pairs),
        }
    }
}

pub fn show(editor: &mut Editor, ui: &mut Ui, key: &str) {
    ensure_view(editor, key);
    row_form::page_beside(editor, ui, BodyDef::TABLE, key);
    let Some(row) = super::read_beside::<BodyDef>(editor, ui, key) else {
        return;
    };
    egui::Frame::new()
        .inner_margin(crate::widgets::VIEW_PADDING)
        .show(ui, |ui| {
            ui.set_min_size(ui.available_size());
            shell::region(ui, EditorRegion::Preview, ui.max_rect());
            if built(editor, key).is_none() {
                form::hint(ui, "It stands here once what is wrong with it is mended.");
                return;
            }
            let playing = stage::show(editor, ui, key, &row);
            ui.add_space(8.0);
            strip::show(editor, ui, key, &row, playing.as_ref());
        });
}

pub fn ensure_view(editor: &mut Editor, key: &str) {
    if editor.views.body.views.contains(key) {
        return;
    }
    let body = editor.read::<BodyDef>(key).and_then(Result::ok);
    let height = body.as_ref().map_or(1.8, |body| body.hitbox.height.0);
    editor.views.body.views.insert(
        key,
        BodyView {
            stance: None,
            shown: PlayedMotion::default(),
            clip: None,
            cell: None,
            unfolded: false,
            picking: false,
            group: None,
            piece: None,
            paint: None,
            tried: None,
            wears: HashMap::new(),
            scrub: Scrub::default(),
            strip: strip::StripState::default(),
            stage: StageState::framing(height.max(1.0) * 0.7),
            hitbox: hitbox::HitboxHandles::default(),
            grips: grips::Grips::default(),
            chosen: None,
            walked: 0.0,
        },
    );
}

/// Sizes the hitbox of the body at `key`, merging with the size set just before it as one drag of
/// a number field does.
pub fn set_hitbox(editor: &mut Editor, key: &str, hitbox: Capsule) -> bool {
    let edit = ContentEdit::new(format!("Size {}'s hitbox", editor.name_of(key))).merging();
    editor.change(edit, key, |body: &mut BodyDef| {
        body.hitbox = BodyHitbox {
            radius: hitbox.radius,
            height: hitbox.height,
        };
        Ok(())
    })
}

/// The body at `key` as the game built it from the files as they last loaded, when it loaded.
pub fn built(editor: &Editor, key: &str) -> Option<(Content, BodyId)> {
    let content = editor.loaded()?;
    let id = content.by_path::<BodyDef>(key)?;
    ActorModel::loaded(&content, id)?;
    Some((content, id))
}

/// Every clip in the files of `body`, those of its model first.
pub fn clips_of(files: &ProjectFiles, gltfs: &mut GltfCache, body: &BodyDef) -> Vec<BodyClip> {
    let own = body.model.rig().map(|model| (model, None));
    let borrowed = body.retarget.iter().enumerate();
    let borrowed =
        borrowed.flat_map(|(source, of)| of.clips.iter().map(move |file| (file, Some(source))));
    let mut clips = Vec::new();
    for (file, source) in own.into_iter().chain(borrowed) {
        let Some(info) = gltfs.info(files, file.as_str()) else {
            continue;
        };
        clips.extend(
            (info.clips.iter().enumerate()).map(|(animation, clip)| BodyClip {
                name: ClipName::new(clip.name.clone()),
                file: file.clone(),
                animation,
                length: clip.length,
                source,
            }),
        );
    }
    clips
}
