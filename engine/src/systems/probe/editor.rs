//! What the editor's probe speaks: the questions a driver asks a running editor, each answered by
//! a frame after it with one JSON line, and the answers. Window positions are the window's logical
//! pixels; ground positions are metres on the ground of the area the stage shows.

use bevy::math::{Mat4, Vec3};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use super::{ProbeInput, ProbeUiElement};
use crate::core::math::{MatrixSchema, Offset, Pos, PosSchema, Rect, RectSchema, Size, SizeSchema};
use crate::core::render::world::OnItsWay;
use crate::core::units::{Bytes, Meters, Radians, WindowPx};
use crate::core::work::ProbeWork;

#[derive(Serialize, Deserialize, JsonSchema, Clone, Debug)]
#[serde(tag = "ask", rename_all = "snake_case")]
pub enum EditorFrameQuestion {
    /// Answered with an [`EditorSnapshot`] of a frame after the question.
    Snapshot,
    /// Answered with a [`super::ProbeGlance`] at a frame after the question, which tells no view.
    Glance,
    /// Answered with an [`EditorStageGlance`] of a frame after the question: the stage alone,
    /// without the interface a snapshot reads, which costs the frame it is read in.
    Stage,
    /// The frames drawn after frame `since`, as far as they have settled. Answered with
    /// [`super::ProbeFrames`].
    Frames { since: u32 },
    /// Answered with the [`EditorTrees`] a frame after the question drew.
    TreeRows,
    /// Where each of `spots`, points on the ground of the area the stage shows, shows in the
    /// window in a frame after the question: none for one out of the stage's viewport, and
    /// none at all while no stage shows. Answered with a list as long as `spots`.
    Spots {
        #[schemars(with = "Vec<PosSchema>")]
        spots: Vec<Pos<Meters>>,
    },
    /// What the editor measured of itself beside its frames, as a client tells it. Answered with
    /// [`super::ProbeMeasures`].
    Measures {
        #[serde(default)]
        systems: bool,
    },
}

/// One frame of the editor.
#[derive(Serialize, Deserialize, JsonSchema, Clone, Debug)]
pub struct EditorSnapshot {
    pub frame: u32,
    pub input: ProbeInput,
    #[schemars(with = "Option<SizeSchema>")]
    pub screen: Option<Size<WindowPx>>,
    /// The graphics adapter the editor draws with, by the name its driver gives it.
    pub adapter: Option<String>,
    /// What the interface shows: text, icons, fields and sliders, less what is scrolled or clipped
    /// out of sight.
    pub ui: Vec<ProbeUiElement>,
    /// Where the interface takes the pointer: each rect edges included, as egui hit-tests.
    #[schemars(with = "Vec<RectSchema>")]
    pub covered: Vec<Rect<WindowPx>>,
    /// Whether a menu is open over the interface.
    pub menu_open: bool,
    /// The panels the window is parted into, each resized by dragging its inner edge.
    pub panels: Vec<EditorPanel>,
    /// The title of the tab in front.
    pub tab: Option<String>,
    /// The stage of the area or blueprint view in front, when one shows.
    pub stage: Option<EditorStage>,
    /// The catalogue of the view in front, when it shows.
    pub catalogue: Option<EditorCatalogue>,
    pub scenery: EditorScenery,
    /// How many views' sceneries have yet to stand what their sight takes in.
    pub sceneries_standing: u32,
    /// What the views draw that is still on its way to standing.
    pub on_its_way: OnItsWay,
    /// The work under way as the last frame ended, the earliest step first.
    pub work: Vec<ProbeWork>,
    /// Whether the editor is busy with work the interface waits on, such as opening a folder.
    pub busy: bool,
    /// Whether the editor is still loading the folder to check the edits made since it last loaded:
    /// an edit the folder doesn't load with is taken back then, with the edits after it.
    pub checking: bool,
    /// Whether an edit made on a stage is still on its way into the files: a stroke of the brush
    /// whose ground is still being read, or a flood still spreading.
    pub laying: bool,
    /// What the editor tells its designer in passing, such as why an edit was refused, while it
    /// shows it.
    pub told: Option<String>,
    /// The rows selected, as the scene tree names them.
    pub selected: Vec<String>,
    /// How many edits undo and redo would step through.
    pub undoable: usize,
    pub redoable: usize,
    /// How many files hold edits not yet saved.
    pub unsaved: usize,
    /// What the editor holds on the GPU, in buffers and textures.
    pub gpu_memory: Bytes,
}

#[derive(Serialize, Deserialize, JsonSchema, Clone, Debug)]
pub struct EditorPanel {
    pub name: String,
    #[schemars(with = "RectSchema")]
    pub rect: Rect<WindowPx>,
}

/// The stage in front and how its scenery stands, at one frame of the editor.
#[derive(Serialize, Deserialize, JsonSchema, Clone, Debug)]
pub struct EditorStageGlance {
    pub frame: u32,
    pub input: ProbeInput,
    /// The stage of the area or blueprint view in front, when one shows.
    pub stage: Option<EditorStage>,
    pub scenery: EditorScenery,
}

/// The stage of an area or a blueprint: where it shows in the window, how its camera projects the
/// ground into it, and where what the stage holds shows.
#[derive(Serialize, Deserialize, JsonSchema, Clone, Debug)]
pub struct EditorStage {
    #[schemars(with = "RectSchema")]
    pub viewport: Rect<WindowPx>,
    /// How a world point lands in the window, told from `origin`: east and south of it, and its
    /// height.
    #[schemars(with = "MatrixSchema")]
    pub view_proj: Mat4,
    /// Where on the ground the stage tells points from.
    #[schemars(with = "PosSchema")]
    pub origin: Pos<Meters>,
    #[schemars(with = "PosSchema")]
    pub target: Pos<Meters>,
    pub yaw: Radians,
    pub pitch: Radians,
    pub distance: Meters,
    /// The farthest the camera may draw back.
    pub farthest: Meters,
    /// What the stage holds nearest the middle of its viewport, each where it shows.
    pub marks: Vec<EditorStageMark>,
    /// The row of the scene tree a click at the pointer picks, when the pointer is over the stage.
    pub picked: Option<String>,
    /// The ground under the pointer, when the pointer is over the stage.
    #[schemars(with = "Option<PosSchema>")]
    pub pointer: Option<Pos<Meters>>,
    pub drawing: EditorDrawing,
}

/// What is being drawn on a stage: the kind armed, what its ghost says, and where the view
/// works.
#[derive(Serialize, Deserialize, JsonSchema, Clone, Debug, Default)]
pub struct EditorDrawing {
    /// The kind armed, as a card names its kind: none in Select mode.
    pub armed: Option<String>,
    /// What the ghost says the next click and drag do, when the pointer is over the stage.
    pub tip: Option<String>,
    /// Why the gesture is refused where the pointer is, when it is.
    pub refused: Option<String>,
    /// How many points the gesture not yet ended holds.
    pub points: usize,
    /// The storey worked on.
    pub storey: u8,
    /// The row of the building the view is inside of.
    pub inside: Option<String>,
}

/// The catalogue under a stage: its shelves, the cards it shows and the hotbar.
#[derive(Serialize, Deserialize, JsonSchema, Clone, Debug)]
pub struct EditorCatalogue {
    /// The shelf picked, by its name.
    pub shelf: String,
    pub shelves: Vec<EditorShelf>,
    /// Where what is searched for across every shelf is typed.
    #[schemars(with = "RectSchema")]
    pub search: Rect<WindowPx>,
    /// The cards in sight, in reading order: those scrolled out of sight are not told.
    pub cards: Vec<EditorCard>,
    /// The hotbar's slots that hold a kind.
    pub hotbar: Vec<EditorHotbarSlot>,
}

#[derive(Serialize, Deserialize, JsonSchema, Clone, Debug)]
pub struct EditorShelf {
    pub name: String,
    #[schemars(with = "RectSchema")]
    pub rect: Rect<WindowPx>,
}

/// A card of the catalogue. Its kind is the path of its file in the game folder, or the name
/// of a brush or of a module that has no file.
#[derive(Serialize, Deserialize, JsonSchema, Clone, Debug)]
pub struct EditorCard {
    pub kind: String,
    /// The name the card shows.
    pub name: String,
    #[schemars(with = "RectSchema")]
    pub rect: Rect<WindowPx>,
    pub armed: bool,
    /// Why the kind can't be armed, when its file doesn't load.
    pub refused: Option<String>,
}

/// A slot of the hotbar: the digit that arms it, and the kind it holds, as a card names it.
#[derive(Serialize, Deserialize, JsonSchema, Clone, Debug)]
pub struct EditorHotbarSlot {
    pub digit: u8,
    pub kind: String,
    pub pinned: bool,
    pub armed: bool,
    #[schemars(with = "RectSchema")]
    pub rect: Rect<WindowPx>,
}

impl EditorStage {
    /// Where a point `height` above the ground at `at` shows in the window.
    pub fn window_point(&self, at: Pos<Meters>, height: Meters) -> Pos<WindowPx> {
        let told = Vec3::new(
            (at.x - self.origin.x) as f32,
            height.0 as f32,
            (at.y - self.origin.y) as f32,
        );
        let clip = self.view_proj * told.extend(1.0);
        let ndc = clip.truncate() / clip.w;
        self.viewport.origin
            + Offset::new(
                (ndc.x + 1.0) / 2.0 * self.viewport.size.width,
                (1.0 - ndc.y) / 2.0 * self.viewport.size.height,
            )
    }
}

/// Something the stage holds, by its row of the scene tree, where its middle shows in the window.
#[derive(Serialize, Deserialize, JsonSchema, Clone, Debug)]
pub struct EditorStageMark {
    pub row: String,
    #[schemars(with = "PosSchema")]
    pub at: Pos<WindowPx>,
}

/// How the scenery of the views stands.
#[derive(Serialize, Deserialize, JsonSchema, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum EditorScenery {
    /// No view draws an area.
    None,
    /// What a view takes in is still being stood or readied.
    Standing,
    /// Every view's scenery stands whole.
    Stood,
}

/// The trees the editor drew in a frame, each with the rows it showed.
#[derive(Serialize, Deserialize, JsonSchema, Clone, Debug, Default)]
pub struct EditorTrees {
    pub trees: Vec<EditorTree>,
}

/// A tree as drawn: the game's files or an area's scene, by `name`.
#[derive(Serialize, Deserialize, JsonSchema, Clone, Debug)]
pub struct EditorTree {
    pub name: String,
    /// Where the tree shows its rows, scrolled.
    #[schemars(with = "RectSchema")]
    pub rect: Rect<WindowPx>,
    /// The rows it drew, top to bottom, those scrolled out of the tree's rect included.
    pub rows: Vec<EditorTreeRow>,
    pub selected: Vec<String>,
}

#[derive(Serialize, Deserialize, JsonSchema, Clone, Debug)]
pub struct EditorTreeRow {
    pub id: String,
    #[schemars(with = "RectSchema")]
    pub rect: Rect<WindowPx>,
    pub folder: bool,
    pub open: bool,
}
