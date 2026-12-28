//! Drawing on the stage: one rule for every card. A card is held, the pointer carries a ghost of
//! what the next gesture lays at its real size with a label that says the result in words, and a
//! click puts one here while a drag draws it from here to there, each as one step. Ctrl takes
//! away, Shift adds to what stands, Alt goes off the snap, and the less and more keys set the
//! card's amount.

use std::collections::HashMap;
use std::sync::Arc;

use engine::core::content::{Content, ContentFile, ContentId, FolderReader};
use engine::core::ground::Hollow;
use engine::core::math::{Offset, Pos, Rect, Size};
use engine::core::units::{Degrees, Meters, Storey, StoreyPos};
use engine::systems::actor::Pose;
use engine::systems::area::group::{self, GroupCopy, GroupDef, GroupId};
use engine::systems::area::life::{LifeKind, LifeShare};
use engine::systems::area::prop::PropPlacement;
use engine::systems::area::scene::SceneNode;
use engine::systems::area::{Area, AreaModule, AreaModuleKind, AreaPlace, Life};
use engine::systems::npc::NpcId;
use ui::egui;
use ui::egui::{Color32, Stroke as EStroke, Ui, Vec2};
use ui::theme;

use super::brush::{Asked, DabNumber, HeldStroke};
use super::copy_card::{self, NamedPart};
use super::held_groups::HeldGroups;
use super::kinds::{Armed, Drag, Kind};
use super::nodes::{self, SceneModule};
use super::pour::Pour;
use super::warps::{WarpCard, WarpLooks, WarpPlan};
use super::{AreaFrame, AreaSnapshot, ObjectNames, enclose, lay, shapes, tools};
use crate::app::Editor;
use crate::doc::{HeldNode, SceneDoc, Unplaced};
use crate::keymap::EditorKey;
use crate::project::{ContentEdit, IdPaths, Project, SceneVersion};
use crate::views::snap;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DrawShape {
    Spot,
    Line,
    Patch,
}

/// One gesture on the stage, the same for every card: a click, which names one point, or a drag
/// from one point to another. A spot dragged faces where the drag ended; a line dragged runs
/// through its points; a patch dragged is the box between its two corners.
#[derive(Clone, Debug, PartialEq)]
pub struct Gesture {
    pub shape: DrawShape,
    pub points: Vec<Pos<Meters>>,
    /// The storey what is laid stands on: that of what is under the pointer.
    pub storey: Storey,
    /// The storey worked on as the button went down, where steps have their first end.
    pub from_storey: Storey,
    /// Shift: add to what stands.
    pub adds: bool,
    /// Ctrl: take away what the card in hand lays.
    pub take_away: bool,
    /// Alt: off the snap.
    pub unsnapped: bool,
    /// The way the screen runs from left to right over the ground, which a length a click lays
    /// follows.
    pub across: Offset<Meters>,
}

impl Gesture {
    /// A click at `at` with a card whose click lays `shape`.
    pub fn click(shape: DrawShape, at: Pos<Meters>) -> Gesture {
        Gesture::through(shape, vec![at])
    }

    /// A drag from `from` to `to` with a card whose drag lays `shape`.
    pub fn drag(shape: DrawShape, from: Pos<Meters>, to: Pos<Meters>) -> Gesture {
        Gesture::through(shape, vec![from, to])
    }

    /// A gesture of `shape` through `points`.
    pub fn through(shape: DrawShape, points: Vec<Pos<Meters>>) -> Gesture {
        Gesture {
            shape,
            points,
            storey: Storey::GROUND,
            from_storey: Storey::GROUND,
            adds: false,
            take_away: false,
            unsnapped: false,
            across: Offset::new(1.0, 0.0),
        }
    }

    /// The same with Shift held.
    pub fn adding(mut self) -> Gesture {
        self.adds = true;
        self
    }

    /// The same with Ctrl held.
    pub fn taking_away(mut self) -> Gesture {
        self.take_away = true;
        self
    }

    /// The same on `storey`.
    pub fn on(mut self, storey: Storey) -> Gesture {
        self.storey = storey;
        self.from_storey = storey;
        self
    }

    /// Whether it is a click: one point, where a drag names two or more.
    pub fn is_click(&self) -> bool {
        self.points.len() == 1
    }

    /// The box its points span.
    pub fn bounds(&self) -> Rect<Meters> {
        Rect::from_points(self.points.iter().copied())
    }
}

/// The corners of `rect`, going round it.
pub fn box_outline(rect: Rect<Meters>) -> Vec<Pos<Meters>> {
    vec![
        rect.origin,
        Pos::new(rect.max_x(), rect.min_y()),
        Pos::new(rect.max_x(), rect.max_y()),
        Pos::new(rect.min_x(), rect.max_y()),
    ]
}

/// Why a gesture lays nothing, as the ghost says it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Refused(pub String);

impl Refused {
    pub fn because(why: impl Into<String>) -> Refused {
        Refused(why.into())
    }
}

/// How a press of the less or the more key moves an amount.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum AmountStep {
    By(f64),
    Times(f64),
}

/// What the less and more keys set while a card is held: what it counts, as the panel names it,
/// its value at first, how a press moves it, and the bounds it keeps to.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Amount {
    pub word: &'static str,
    pub from: f64,
    pub step: AmountStep,
    pub least: f64,
    pub most: f64,
}

impl Amount {
    /// The value after `notches` presses of the more key, or of the less key below zero.
    pub fn at(&self, notches: i32) -> f64 {
        let value = match self.step {
            AmountStep::By(step) => self.from + step * f64::from(notches),
            AmountStep::Times(factor) => self.from * factor.powi(notches),
        };
        value.clamp(self.least, self.most)
    }

    /// The presses that come nearest `value`.
    pub fn notches_for(&self, value: f64) -> i32 {
        match self.step {
            AmountStep::By(step) => ((value - self.from) / step).round() as i32,
            AmountStep::Times(factor) => ((value / self.from).ln() / factor.ln()).round() as i32,
        }
    }

    /// The presses kept within its bounds, so that the keys never run on past either.
    pub fn kept(&self, notches: i32) -> i32 {
        let bound = |value: f64| {
            if value.is_finite() && value.abs() < f64::MAX / 2.0 {
                Some(self.notches_for(value.max(f64::MIN_POSITIVE)))
            } else {
                None
            }
        };
        let (least, most) = (bound(self.least), bound(self.most));
        let low = least.map_or(-MOST_NOTCHES, |least| least.max(-MOST_NOTCHES));
        let high = most.map_or(MOST_NOTCHES, |most| most.min(MOST_NOTCHES));
        notches.clamp(low.min(high), low.max(high))
    }
}

/// How many presses an amount without an end takes either way.
const MOST_NOTCHES: i32 = 64;

/// One change a gesture makes to the scene, to the area that holds it, or to another file.
#[derive(Clone)]
pub enum DrawnChange {
    Add(AreaModule),
    /// Nodes added as they are: a group laid again as plain things.
    AddNodes(Vec<SceneNode>),
    /// The module at a pointer of the scene as it stands otherwise.
    Set(String, AreaModule),
    Remove(String),
    /// Where the area's ground leaves out a prop it grows.
    LeaveOut(Pos<Meters>),
    /// Liquid laid on the area's ground, or taken off it, at the points.
    Pour(Pour, Vec<Pos<Meters>>),
    /// A warp with its other end in another area's file.
    Warp(Box<WarpPlan>),
    /// A part of a saved group named in the group's file, for a copy to say something of it.
    NamePart(NamedPart),
}

/// What a gesture lays: its changes as one step, what it makes in words, and what is to look at
/// but lays all the same.
#[derive(Clone)]
pub struct Lays {
    pub changes: Vec<DrawnChange>,
    pub says: String,
    pub notes: Vec<String>,
    /// The name of what it lays or takes away, where that has one of its own: what the step is
    /// told by in place of the card's.
    pub name: Option<String>,
}

impl Lays {
    pub fn of(changes: Vec<DrawnChange>, says: impl Into<String>) -> Lays {
        Lays {
            changes,
            says: says.into(),
            notes: Vec::new(),
            name: None,
        }
    }

    pub fn named(mut self, name: impl Into<String>) -> Lays {
        self.name = Some(name.into());
        self
    }

    pub fn one(change: DrawnChange, says: impl Into<String>) -> Lays {
        Lays::of(vec![change], says)
    }

    pub fn noting(mut self, note: impl Into<String>) -> Lays {
        self.notes.push(note.into());
        self
    }
}

pub type Laid = Result<Lays, Refused>;

/// What is set on the card in hand, which every one laid from it has. A card starts plain each
/// time it is picked up.
#[derive(Clone, Default)]
pub struct CardSet {
    /// Presses of the more key since the card was picked up, less the presses of the less key.
    pub notches: i32,
    /// The turn the next one is laid at.
    pub turn: Degrees,
    /// The height the next floor lies over, taken with its card off a floor on the stage.
    pub height: Option<Meters>,
    /// The size a click lays, where one was set: else what the card's kind lays.
    pub click_lays: Option<Size<Meters>>,
    /// The fields the next one has beside where it lies, as the panel set them.
    pub next: Option<AreaModule>,
    /// What of the scene what is laid goes into, where that was set.
    pub goes_into: Option<GoesInto>,
    /// The place Shift adds a piece to where the drag touches none.
    pub adds_to: Option<HeldNode>,
    /// Where a warp leads and what marks it.
    pub warp: WarpCard,
}

/// What of a scene the things laid from a card go into.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum GoesInto {
    /// The area or the saved group itself.
    Scene,
    Group(HeldNode),
}

impl CardSet {
    /// Has the nodes it names go on to the version `version` of their scene.
    pub(super) fn follow(&mut self, project: &Project, version: SceneVersion) {
        let gone = |node: &mut HeldNode| node.follow(project, version) == Err(Unplaced::Gone);
        self.adds_to.take_if(gone);
        self.goes_into.take_if(|into| match into {
            GoesInto::Scene => false,
            GoesInto::Group(group) => gone(group),
        });
    }

    /// What the less and more keys set while the card of `kind` is held as it is set: none for a
    /// life in rounds, each of which says how many it brings.
    pub fn amount_of(
        &self,
        kind: &Kind,
        content: &Content,
        reader: &FolderReader,
    ) -> Option<Amount> {
        match &self.next {
            Some(AreaModule::Life(life)) if life.waves.is_some() => None,
            _ => kind.amount(content, reader),
        }
    }
}

/// What of a scene a card lays a gesture in, by where the scene has each.
#[derive(Default)]
pub struct LaysWithin {
    /// The building the stage is inside of.
    pub inside: Option<String>,
    /// The group what is laid goes into, `""` the scene itself.
    pub folder: String,
    /// The place Shift adds a piece to where the drag touches none.
    pub adds_to: Option<String>,
}

impl LaysWithin {
    /// That of `card` in the scene as `frame` shows it, laid with the stage `inside` a building: the
    /// group is the one set on the card, else the one the building stands in, else the scene itself.
    pub(super) fn of(
        editor: &Editor,
        frame: &AreaSnapshot,
        card: &CardSet,
        inside: Option<&HeldNode>,
    ) -> Result<LaysWithin, Unplaced> {
        let project = editor.project.as_ref().ok_or(Unplaced::Gone)?;
        let place = |node: &HeldNode| node.place(project, frame.version);
        let kept = |node: &HeldNode| match place(node) {
            Err(Unplaced::Gone) => Ok(None),
            told => told.map(Some),
        };
        let is_group = |at: &String| nodes::node(frame.nodes(), at).is_some_and(nodes::is_group);
        let inside = inside.map(place).transpose()?;
        let folder = match &card.goes_into {
            Some(GoesInto::Scene) => None,
            Some(GoesInto::Group(group)) => kept(group)?,
            None => {
                (inside.as_deref().and_then(nodes::place_of)).map(|(folder, _)| folder.to_owned())
            }
        };
        Ok(LaysWithin {
            inside,
            folder: folder.filter(is_group).unwrap_or_default(),
            adds_to: card.adds_to.as_ref().map(kept).transpose()?.flatten(),
        })
    }
}

/// What a card lays a gesture on: the game, the area as it stands, the modules of the scene
/// with where each is written, what is set on the card, and the building the stage is inside of.
pub struct DrawCx<'a> {
    pub reader: &'a FolderReader,
    /// The file of the scene being drawn in.
    pub bundle: &'a str,
    pub content: &'a Content,
    pub area: &'a Area,
    pub scene: &'a SceneDoc,
    /// The names players read, by the path of the file that carries each.
    pub names: &'a HashMap<String, String>,
    pub card: &'a CardSet,
    pub within: &'a LaysWithin,
    /// The hollow round where the gesture fills one with liquid, once it is found.
    pub hollow: Option<&'a Hollow>,
    /// What was copied, for the card that lays it again.
    pub copied: Option<&'a [SceneNode]>,
    /// The names things of the scene go by, its copies' among them.
    pub taken: &'a dyn Fn() -> ObjectNames,
    pub groups: &'a HeldGroups,
}

impl<'a> DrawCx<'a> {
    /// The file `id` names, as the game loaded it: none when it didn't load.
    pub fn def<Row: ContentFile>(&self, id: ContentId<Row>) -> Option<&'a Row> {
        loaded(self.content, self.reader, id)
    }

    /// The saved group `id` names, as its file reads: a copy of it is laid before the game has
    /// loaded with one just saved.
    pub fn group(&self, id: GroupId) -> Option<Arc<GroupDef>> {
        self.groups.saved(self.reader, id)
    }

    /// The modules of `kind` whose ground meets `reach`, each with the pointer it is written at.
    pub fn near(
        &self,
        kind: AreaModuleKind,
        reach: Rect<Meters>,
    ) -> impl Iterator<Item = (&str, &AreaModule)> {
        (self.scene.within(kind, reach)).map(|module| (module.pointer, module.module))
    }

    /// The modules of `kind` within `far` of `at`, each with the pointer it is written at.
    pub fn round(
        &self,
        kind: AreaModuleKind,
        at: Pos<Meters>,
        far: Meters,
    ) -> impl Iterator<Item = (&str, &AreaModule)> {
        self.near(kind, Rect::new(at, Size::zero()).inflate(far.0, far.0))
    }

    /// The modules of `kind` an outline may touch or lie over, each with the pointer it is written
    /// at.
    pub fn touching(
        &self,
        kind: AreaModuleKind,
        outline: &[Pos<Meters>],
    ) -> impl Iterator<Item = (&str, &AreaModule)> {
        self.near(kind, Rect::from_points(outline.iter().copied()))
    }

    /// Whether the scene holds a module of `kind` that `is` holds of.
    pub fn any(&self, kind: AreaModuleKind, is: impl Fn(&AreaModule) -> bool) -> bool {
        self.scene.of_kind(kind).any(|module| is(module.module))
    }

    /// The module written at `pointer`.
    pub fn module(&self, pointer: &str) -> Option<&AreaModule> {
        Some(self.scene.module_at(pointer)?.module)
    }

    /// What `kind` is called on a label.
    pub fn name(&self, kind: &Kind) -> String {
        kind.name(self.reader, self.names)
    }

    /// The amount the card of `kind` lays at.
    pub fn amount(&self, kind: &Kind) -> Option<f64> {
        (self.card)
            .amount_of(kind, self.content, self.reader)
            .map(|amount| amount.at(self.card.notches))
    }
}

/// The file `id` names among the files of `ids`, as the game `content` loaded it: none
/// when it didn't load. The two number their files apart while the game is read again.
pub fn loaded<'a, Row: ContentFile>(
    content: &'a Content,
    ids: &impl IdPaths,
    id: ContentId<Row>,
) -> Option<&'a Row> {
    let path = ids.path_of(id)?;
    content.table::<Row>().get(content.by_path::<Row>(path)?)
}

/// The card held in a view and the gesture in hand: where a drag began and came by, and what is
/// set on the card.
#[derive(Clone, Default)]
pub struct Drawing {
    armed: Option<Armed>,
    /// Where the button went down, and the storey worked on then.
    down: Option<(Pos<Meters>, Storey)>,
    press: Option<Pos<Meters>>,
    stroke: Vec<Pos<Meters>>,
    pub set: CardSet,
    /// The storey a way of steps is drawn from while the stage is inside no building.
    pub storey: Storey,
    /// What was copied when its card was picked up.
    copied: Option<Arc<[SceneNode]>>,
}

impl Drawing {
    pub fn armed(&self) -> Option<&Armed> {
        self.armed.as_ref()
    }

    /// Picks `card` up, plain, dropping the gesture in hand.
    pub fn arm(&mut self, card: Armed) {
        if self.armed.as_ref() != Some(&card) {
            *self = Drawing {
                armed: Some(card),
                ..Drawing::default()
            };
        }
    }

    /// Picks up what was copied, to be laid where a click puts it.
    pub fn arm_copied(&mut self, copied: Arc<[SceneNode]>) {
        *self = Drawing {
            armed: Some(Armed::Copied),
            copied: Some(copied),
            ..Drawing::default()
        };
    }

    /// What was copied when its card was picked up.
    pub fn copied(&self) -> Option<&[SceneNode]> {
        self.copied.as_deref()
    }

    /// Puts the card down.
    pub fn disarm(&mut self) {
        *self = Drawing::default();
    }

    /// Drops the drag in hand: whether there was one.
    pub fn drop_gesture(&mut self) -> bool {
        let held = self.press.is_some();
        self.press = None;
        self.down = None;
        self.stroke.clear();
        held
    }

    /// Whether a drag is in hand.
    pub fn in_hand(&self) -> bool {
        self.press.is_some()
    }

    /// The cards whose files moved to where `moved` tells stay held.
    pub fn follow(&mut self, moved: impl Fn(&str) -> Option<String>) {
        match &mut self.armed {
            Some(Armed::File(path) | Armed::Harvest(path)) => {
                if let Some(to) = moved(path) {
                    *path = to;
                }
            }
            Some(Armed::AreaGroup { area, .. }) => {
                if let Some(to) = moved(area) {
                    *area = to;
                }
            }
            _ => {}
        }
    }
}

/// How far apart the points of a drag that follows the pointer are taken, in metres.
const STROKE_STEP: f64 = 1.0;

/// Whether Shift, Ctrl and Alt are held: adding to what stands, taking away, and off the snap.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Held {
    pub adds: bool,
    pub take_away: bool,
    pub unsnapped: bool,
}

impl Held {
    pub fn of(input: &egui::InputState) -> Held {
        Held {
            adds: EditorKey::ExtendSelection.held(input),
            take_away: EditorKey::ToggleSelection.held(input),
            unsnapped: EditorKey::Unsnapped.held(input),
        }
    }
}

/// What a stage can do with the card in hand.
pub enum CardInHand {
    Lays(Kind),
    /// Its thing is on its way: a file made a moment ago is unknown to a stage still behind its
    /// files, and to the game until it has loaded with it.
    OnItsWay,
    /// Nothing is on its way, and its file doesn't read.
    Gone,
}

impl CardInHand {
    pub fn of(editor: &Editor, armed: &Armed, snapshot: &AreaSnapshot) -> CardInHand {
        let on_its_way = snapshot.behind || editor.project.as_ref().is_some_and(Project::loading);
        let kind = snapshot
            .kind_of(armed)
            .filter(|kind| !on_its_way || kind.is_known(snapshot));
        match kind {
            Some(kind) => CardInHand::Lays(kind),
            None if on_its_way => CardInHand::OnItsWay,
            None => CardInHand::Gone,
        }
    }
}

/// The card in hand at work: a click lays what its tool says at the pointer, a drag draws it from
/// where the button went down to where it came up, and Enter does what a click does, at the
/// pointer or at the cross in the middle of the stage.
pub fn input(editor: &mut Editor, ui: &mut Ui, view_key: &str, frame: &AreaFrame) {
    let Some(armed) = editor.views.area.view(view_key).drawing.armed().cloned() else {
        return;
    };
    let kind = match CardInHand::of(editor, &armed, frame) {
        CardInHand::Lays(kind) => kind,
        CardInHand::OnItsWay => return,
        CardInHand::Gone => {
            editor.views.area.view_mut(view_key).drawing.disarm();
            editor.warn(format!(
                "{} no longer loads, so its card is put down",
                armed.name(&frame.names)
            ));
            return;
        }
    };
    if let Kind::Liquid(liquid) = kind {
        super::tools::flood_ghost(editor, ui, view_key, frame, liquid);
    }
    if kind.strokes() {
        super::tools::brush_input(editor, ui, view_key, frame, &kind);
        return;
    }
    let response = frame.response;
    let held = ui.input(Held::of);
    let at = |ground: Pos<Meters>| snap(ground, held.unsnapped);
    let primary = egui::PointerButton::Primary;
    let steps = is_steps(frame, &kind);
    let confirmed = frame.keys && ui.input(|input| EditorKey::Confirm.pressed(input));
    let view = editor.views.area.view_mut(view_key);
    let storey = view.storey();
    let drawing = &mut view.drawing;
    let mut laid = None;
    // The storey may change between the button going down and the pointer moving far enough for a
    // drag, and the ground under where it went down with it.
    if response.contains_pointer() && ui.input(|input| input.pointer.primary_pressed()) {
        drawing.down = frame.press_ground(ui).map(|ground| (ground, storey));
    }
    let down = drawing.down;
    let is_down = ui.input(|input| input.pointer.primary_down());
    if !is_down {
        drawing.down = None;
    }
    if response.drag_started_by(primary)
        && let Some(ground) = down
            .map(|(ground, _)| ground)
            .or_else(|| frame.press_ground(ui))
    {
        drawing.press = Some(at(ground));
        drawing.stroke = vec![at(ground)];
    } else if is_down
        && drawing.press.is_some()
        && let Some(ground) = frame.drag_ground()
        && drawing
            .stroke
            .last()
            .is_none_or(|last| last.distance_to(ground) >= STROKE_STEP)
    {
        drawing.stroke.push(ground);
    }
    if !is_down && let Some(from) = drawing.press.take() {
        let to = frame.drag_ground().map_or(from, at);
        let stroke = std::mem::take(&mut drawing.stroke);
        laid = Some(match kind.drag(steps) {
            Drag::Follows => {
                let mut points = stroke;
                points.push(to);
                Gesture::through(DrawShape::Line, points)
            }
            _ => Gesture::drag(kind.drag_shape(steps), from, to),
        });
    } else if (response.clicked() || confirmed)
        && let Some(ground) = frame.at()
    {
        laid = Some(Gesture::click(kind.click(), at(ground)));
    }
    let down = down.map(|(_, storey)| storey);
    let Some(gesture) = laid else {
        return;
    };
    let gesture = made_on(editor, view_key, frame, &kind, gesture, (down, held));
    lay(editor, view_key, frame, &armed, &kind, &gesture);
    ui.ctx().request_repaint();
}

/// `gesture` as it is made on the frame's stage with `held` down: on the storey of what is under
/// its first point, begun on the storey the button went down on where it is `down`, the screen
/// running the way the camera looks at the ground. A drag that takes liquid away goes over the
/// liquid as it is seen, not over the bed beneath it.
fn made_on(
    editor: &Editor,
    view_key: &str,
    frame: &AreaFrame,
    kind: &Kind,
    mut gesture: Gesture,
    (down, held): (Option<Storey>, Held),
) -> Gesture {
    let view = editor.views.area.view(view_key);
    let on = |worked_on: Storey| match (&view.inside, gesture.points.first()) {
        (None, Some(at)) => storey_under(frame, *at).max(worked_on),
        _ => worked_on,
    };
    let (storey, from_storey) = (on(view.storey()), on(down.unwrap_or(view.storey())));
    if held.take_away && matches!(kind, Kind::Liquid(_)) && !gesture.is_click() {
        for at in &mut gesture.points {
            if let Some(lying) = frame.area().at_hand().lying_at(*at) {
                *at = frame.canvas.on_liquid(*at, lying.depth);
            }
        }
    }
    Gesture {
        storey,
        from_storey,
        adds: held.adds,
        take_away: held.take_away,
        unsnapped: held.unsnapped,
        across: frame.canvas.across(),
        ..gesture
    }
}

/// The storey of what lies under `at` on the stage: that of the highest floor laid over it, the
/// ground's without one.
pub(super) fn storey_under(frame: &AreaSnapshot, at: Pos<Meters>) -> Storey {
    frame
        .doc
        .within(AreaModuleKind::Floor, Rect::new(at, Size::zero()))
        .filter_map(|module| match module.module {
            AreaModule::Floor(floor)
                if engine::core::geometry::inside_outline(&floor.outline, at) =>
            {
                Some(floor.storey)
            }
            _ => None,
        })
        .max()
        .unwrap_or(Storey::GROUND)
}

/// Whether the way of `kind` is only its steps, which a drag draws straight from foot to top.
pub(super) fn is_steps(frame: &AreaSnapshot, kind: &Kind) -> bool {
    match kind {
        Kind::Way(way) => {
            loaded(&frame.content, &frame.reader, *way).is_some_and(|def| def.is_steps())
        }
        _ => false,
    }
}

/// A gesture of a card to lay, the card as it was held when it was made.
pub struct Laying {
    pub(super) asked: Asked,
    armed: Armed,
    kind: Kind,
    gesture: Gesture,
    card: CardSet,
    inside: Option<HeldNode>,
    copied: Option<Arc<[SceneNode]>>,
    /// Which dab of the hand it is, where it lays liquid.
    dab: Option<DabNumber>,
}

impl Laying {
    pub(super) fn dab(&self) -> Option<DabNumber> {
        self.dab
    }
}

/// Lays what `gesture` of the card `armed`, of `kind`, makes, as the view holds the card: once the
/// ground that reads is at hand, after the gestures that wait for theirs, so what is laid is never
/// worked out from less than the ground there.
pub fn lay(
    editor: &mut Editor,
    view_key: &str,
    frame: &AreaSnapshot,
    armed: &Armed,
    kind: &Kind,
    gesture: &Gesture,
) {
    let view = editor.views.area.view_mut(view_key);
    view.laying.push_back(Laying {
        asked: Asked::now(),
        armed: armed.clone(),
        kind: kind.clone(),
        gesture: gesture.clone(),
        card: view.drawing.set.clone(),
        inside: view.inside_of().cloned(),
        copied: view.drawing.copied.clone(),
        dab: matches!(kind, Kind::Liquid(_)).then(DabNumber::next),
    });
    lay_waiting(editor, view_key, frame);
}

/// Lays the gestures of the view that wait, in their order, up to the first that reads ground not
/// at hand yet: whether none waits any more.
pub fn lay_waiting(editor: &mut Editor, view_key: &str, frame: &AreaSnapshot) -> bool {
    while let Some(laying) = editor.views.area.view_mut(view_key).laying.pop_front() {
        if let Err(waits) = lay_now(editor, view_key, frame, laying) {
            editor
                .views
                .area
                .view_mut(view_key)
                .laying
                .push_front(*waits);
            return false;
        }
    }
    true
}

/// Lays `laying`, or gives it back where it reads ground not at hand yet, which is worked out
/// beside the frames then, or where `frame` doesn't show the scene as the files hold it.
fn lay_now(
    editor: &mut Editor,
    view_key: &str,
    frame: &AreaSnapshot,
    laying: Laying,
) -> Result<(), Box<Laying>> {
    let (kind, gesture) = (&laying.kind, &laying.gesture);
    let within = match LaysWithin::of(editor, frame, &laying.card, laying.inside.as_ref()) {
        Ok(within) if frame.is_of_files(editor) => within,
        Err(Unplaced::Gone) => return Ok(()),
        _ => return Err(Box::new(laying)),
    };
    let area = frame.area();
    let hollow = match fills(kind, gesture) {
        Some(at) => {
            let liquid = &mut editor.views.area.view_mut(view_key).liquid;
            match liquid.hollow_of(&editor.work, frame.made, &area.heights, at) {
                Some(hollow) => Some(hollow),
                None => return Err(Box::new(laying)),
            }
        }
        None => None,
    };
    let laid = lay::of(
        kind,
        gesture,
        &DrawCx {
            reader: &frame.reader,
            bundle: &frame.bundle,
            content: &frame.content,
            area,
            scene: &frame.doc,
            names: &frame.names,
            card: &laying.card,
            within: &within,
            hollow: hollow.as_deref(),
            copied: laying.copied.as_deref(),
            groups: &frame.groups,
            taken: &|| frame.object_names(),
        },
    );
    if area.missed_any() {
        return Err(Box::new(laying));
    }
    match laid {
        Ok(lays) if lays.changes.is_empty() => {}
        Ok(lays) => {
            let name = (lays.name).unwrap_or_else(|| kind.name(&frame.reader, &frame.names));
            let label = if gesture.take_away {
                format!("{name} taken away")
            } else {
                format!("{name} laid")
            };
            let before = tools::last_step(editor);
            let held = editor.views.area.view(view_key).held_strokes.len();
            let applied = apply(editor, &frame.bundle, lays.changes, &label, &within.folder);
            let view = editor.views.area.view_mut(view_key);
            if view.held_strokes.len() > held {
                // What pours is written by a stroke of its own, after the rest of the gesture.
                for poured in view.held_strokes.iter_mut().skip(held) {
                    poured.asked = laying.asked;
                }
            } else {
                tools::has_written(editor, laying.asked, before);
            }
            if applied {
                // What was picked inside is named by its place in a list the edit may have changed.
                if let Some(view) = editor.views.area.views.get_mut(view_key) {
                    view.pick_inside(None);
                }
                super::catalogue::used(editor, laying.armed);
            }
        }
        Err(Refused(why)) => editor.warn(why),
    }
    Ok(())
}

/// The size a click of the card of `kind` held in a view lays, for what has an extent.
pub(super) fn click_lays(
    editor: &Editor,
    view_key: &str,
    frame: &AreaSnapshot,
    kind: &Kind,
) -> Option<Size<Meters>> {
    let view = editor.views.area.view(view_key);
    let set = &view.drawing.set;
    let within = LaysWithin::of(editor, frame, set, view.inside_of()).ok()?;
    lay::click_lays(
        kind,
        &DrawCx {
            reader: &frame.reader,
            bundle: &frame.bundle,
            content: &frame.content,
            area: frame.area(),
            scene: &frame.doc,
            names: &frame.names,
            card: &view.drawing.set,
            within: &within,
            hollow: None,
            copied: view.drawing.copied(),
            groups: &frame.groups,
            taken: &|| frame.object_names(),
        },
    )
}

/// Makes `changes` to `bundle` as one step labelled `label`, what is added going to the end of
/// the group at `folder`: whether the game took it. Nothing is selected by it.
pub fn apply(
    editor: &mut Editor,
    bundle: &str,
    changes: Vec<DrawnChange>,
    label: &str,
    folder: &str,
) -> bool {
    let looks = changes.iter().find_map(|change| match change {
        DrawnChange::Warp(plan) => plan.looks(editor, bundle).transpose(),
        _ => None,
    });
    match looks {
        Some(Ok(looks)) => {
            apply_landed(editor, (bundle, label, folder), changes, looks);
            return true;
        }
        Some(Err(why)) => {
            editor.warn(why);
            return false;
        }
        None => {}
    }
    let Some(reader) = editor.reader() else {
        return false;
    };
    let mut left_out = Vec::new();
    let mut warp = None;
    let mut named = Vec::new();
    let mut scene_changes = Vec::new();
    for change in changes {
        match change {
            DrawnChange::LeaveOut(at) => left_out.push(at),
            DrawnChange::NamePart(part) => named.push(part),
            DrawnChange::Pour(pour, points) => {
                let view = editor.views.area.view_mut(&super::view_key(bundle));
                view.held_strokes
                    .push_back(HeldStroke::pouring(pour, points));
            }
            DrawnChange::Warp(plan) => warp = Some(plan),
            other => scene_changes.push(other),
        }
    }
    if scene_changes.is_empty() && left_out.is_empty() && warp.is_none() {
        return true;
    }
    let mut edit = ContentEdit::new(label);
    if !left_out.is_empty() {
        let Some(nodes::SceneBundle::Area(area)) = nodes::bundle_of(editor, bundle) else {
            return false;
        };
        let Some(project) = editor.project.as_ref() else {
            return false;
        };
        let mut area = (*area).clone();
        area.left_out.extend(left_out);
        if edit
            .write_area_fields(project, bundle, Arc::new(area))
            .is_err()
        {
            return false;
        }
    }
    if let Some(plan) = warp {
        if let Err(why) = plan.write(editor, &mut edit, bundle, folder) {
            editor.warn(why);
            return false;
        }
    } else if !scene_changes.is_empty() {
        let Some(project) = editor.project.as_ref() else {
            return false;
        };
        let Some(read) = nodes::bundle_of(editor, bundle) else {
            return false;
        };
        let mut new = Vec::new();
        let mut found = true;
        let mut added = Ok(Vec::new());
        let written = read.write(&mut edit, project, bundle, |scene| {
            let mut removed = Vec::new();
            for change in scene_changes {
                match change {
                    DrawnChange::Add(module) => new.push(SceneNode::module(module)),
                    DrawnChange::AddNodes(nodes) => new.extend(nodes),
                    DrawnChange::Set(pointer, module) => match scene.module_mut(&pointer) {
                        Some(held) => *held = module,
                        None => found = false,
                    },
                    DrawnChange::Remove(pointer) => removed.push(pointer),
                    DrawnChange::LeaveOut(_)
                    | DrawnChange::Pour(..)
                    | DrawnChange::Warp(_)
                    | DrawnChange::NamePart(_) => {}
                }
            }
            nodes::name_copies(scene.nodes(), folder, &mut new, &reader);
            let mut tree = nodes::SceneTree::new(scene);
            if !new.is_empty() {
                added = tree.append_in(folder, new);
            }
            if !removed.is_empty() {
                tree.remove(&removed);
            }
        });
        if let Err(why) = added {
            editor.warn(why);
            return false;
        }
        if written.is_err() || !found || copy_card::name_parts(&mut edit, project, named).is_err() {
            return false;
        }
    }
    editor.apply_in(bundle, edit)
}

/// As [`apply`], once where the warp among `changes` comes out is looked for.
fn apply_landed(
    editor: &mut Editor,
    (bundle, label, folder): (&str, &str, &str),
    changes: Vec<DrawnChange>,
    looks: WarpLooks,
) {
    let [bundle, label, folder] = [bundle, label, folder].map(str::to_owned);
    editor.run_busy(
        "Laying the warp",
        move |_, off| -> Result<Vec<DrawnChange>, String> {
            let mut looks = Some(looks);
            let landed = changes.into_iter().map(|change| match change {
                DrawnChange::Warp(plan) => match looks.take() {
                    Some(looks) => Ok(DrawnChange::Warp(Box::new(plan.landing(looks, off)?))),
                    None => Ok(DrawnChange::Warp(plan)),
                },
                change => Ok(change),
            });
            landed.collect()
        },
        move |editor, changes| match changes {
            Ok(changes) => _ = apply(editor, &bundle, changes, &label, &folder),
            Err(why) => editor.warn(why),
        },
    );
}

/// The gesture in hand, or the next one from under the pointer, of the card held in a view.
fn pending(editor: &Editor, view_key: &str, frame: &AreaFrame) -> Option<(Kind, Option<Gesture>)> {
    let view = editor.views.area.view(view_key);
    let drawing = &view.drawing;
    let kind = frame.kind_of(drawing.armed()?)?;
    if kind.strokes() {
        return Some((kind, None));
    }
    let held = frame.response.ctx.input(Held::of);
    let Some(pointer) = frame.at().map(|ground| snap(ground, held.unsnapped)) else {
        return Some((kind, None));
    };
    let steps = is_steps(frame, &kind);
    let gesture = match (drawing.press, kind.drag(steps)) {
        (Some(_), Drag::Follows) => {
            let mut points = drawing.stroke.clone();
            points.push(pointer);
            Gesture::through(DrawShape::Line, points)
        }
        (Some(from), _) => Gesture::drag(kind.drag_shape(steps), from, pointer),
        (None, _) => Gesture::click(kind.click(), pointer),
    };
    let down = drawing.down.map(|(_, storey)| storey);
    let gesture = made_on(editor, view_key, frame, &kind, gesture, (down, held));
    Some((kind, Some(gesture)))
}

/// What the gesture in hand, or the next one from under the pointer, would lay: none where no
/// card is held, the pointer is off the ground, or the card works by strokes of a ring.
pub fn would_lay<'a>(editor: &Editor, view_key: &str, frame: &'a AreaFrame) -> Option<&'a Laid> {
    let laid = (frame.would_lay).get_or_init(|| would_lay_now(editor, view_key, frame));
    laid.as_ref()
}

fn would_lay_now(editor: &Editor, view_key: &str, frame: &AreaFrame) -> Option<Laid> {
    let (kind, gesture) = pending(editor, view_key, frame)?;
    let gesture = gesture?;
    let view = editor.views.area.view(view_key);
    let hollow = fills(&kind, &gesture).and_then(|at| {
        view.liquid
            .hollow_found(frame.made, &frame.area().heights, at)
    });
    let within = LaysWithin::of(editor, frame, &view.drawing.set, view.inside_of()).ok()?;
    Some(lay::of(
        &kind,
        &gesture,
        &DrawCx {
            reader: &frame.reader,
            bundle: &frame.bundle,
            content: &frame.content,
            area: frame.area(),
            scene: &frame.doc,
            names: &frame.names,
            card: &view.drawing.set,
            within: &within,
            hollow: hollow.as_deref(),
            copied: view.drawing.copied(),
            groups: &frame.groups,
            taken: &|| frame.object_names(),
        },
    ))
}

/// Where `gesture` of `kind` fills a hollow with a body of liquid.
fn fills(kind: &Kind, gesture: &Gesture) -> Option<Pos<Meters>> {
    (matches!(kind, Kind::Liquid(_)) && gesture.is_click() && !gesture.take_away)
        .then(|| gesture.points.first().copied())
        .flatten()
}

/// What the ghost of the card in hand shows and says where the pointer is.
pub struct GhostSaid {
    /// What the next gesture makes, in words, or why it lays nothing.
    pub label: String,
    /// What is to look at, though the gesture lays all the same.
    pub notes: Vec<String>,
    pub refused: bool,
    /// Whether Ctrl is down, so the gesture takes away.
    pub takes_away: bool,
    /// What the gesture would take away, each by where it is written in the scene.
    pub takes: Vec<String>,
    /// The amount the card lays at.
    pub amount: Option<f64>,
    /// The outlines of what the gesture would lay, on the screen.
    pub outlines: Vec<Vec<egui::Pos2>>,
    /// The corners of what it would build, on the screen.
    pub built: Vec<egui::Pos2>,
    /// The level a liquid would stand at and how deep it would be at the pointer.
    pub water: Option<(Meters, Meters)>,
}

impl GhostSaid {
    /// The box round everything the ghost shows, in the window's points.
    pub fn bounds(&self) -> Option<egui::Rect> {
        let mut points = self.outlines.iter().flatten().chain(&self.built);
        let first = *points.next()?;
        Some(
            points.fold(egui::Rect::from_min_max(first, first), |bounds, at| {
                bounds.union(egui::Rect::from_min_max(*at, *at))
            }),
        )
    }
}

/// What the ghost says and shows where the pointer is: nothing with no card held or the pointer
/// off the stage.
pub fn said(editor: &Editor, view_key: &str, frame: &AreaFrame) -> Option<GhostSaid> {
    let (kind, gesture) = pending(editor, view_key, frame)?;
    frame.at()?;
    let view = editor.views.area.view(view_key);
    let held = frame.response.ctx.input(Held::of);
    let amount = (view.drawing.set)
        .amount_of(&kind, &frame.content, &frame.reader)
        .map(|amount| amount.at(view.drawing.set.notches));
    if kind.strokes() {
        let (_, label) = super::tools::ring_said(editor, view_key, frame, &kind, held.take_away)?;
        return Some(GhostSaid {
            label,
            notes: Vec::new(),
            refused: false,
            takes_away: held.take_away,
            takes: Vec::new(),
            amount: Some(view.brush.radius.0 * 2.0),
            outlines: Vec::new(),
            built: Vec::new(),
            water: None,
        });
    }
    let gesture = gesture?;
    let laid = would_lay(editor, view_key, frame)?;
    let water = match (&kind, view.liquid.shown()) {
        (Kind::Liquid(_), Some(flood)) if !held.take_away => Some((flood.level, flood.deepest)),
        _ => None,
    };
    Some(match laid {
        Ok(lays) => {
            let label = match (&kind, view.liquid.shown()) {
                (Kind::Liquid(_), Some(flood)) if !held.take_away && gesture.is_click() => {
                    super::tools::flood_said(&kind.name(&frame.reader, &frame.names), flood)
                }
                _ => lays.says.clone(),
            };
            GhostSaid {
                label,
                notes: lays.notes.clone(),
                refused: false,
                takes_away: held.take_away,
                takes: lays
                    .changes
                    .iter()
                    .filter_map(|change| match change {
                        DrawnChange::Remove(pointer) => Some(pointer.clone()),
                        _ => None,
                    })
                    .collect(),
                amount,
                outlines: ghost_outlines(frame, &lays.changes),
                built: super::in_hand::corners(frame, super::in_hand::of(editor, view_key, frame)),
                water,
            }
        }
        Err(Refused(why)) => GhostSaid {
            label: why.clone(),
            notes: Vec::new(),
            refused: true,
            takes_away: held.take_away,
            takes: Vec::new(),
            amount,
            outlines: gesture_outline(frame, &kind, &gesture),
            built: Vec::new(),
            water,
        },
    })
}

/// The ghost of the card in hand: what the gesture in hand, or the next one from under the
/// pointer, would lay, outlined on the ground at its real size with a label that says the
/// result in words; crossed out where Ctrl takes it away, and dashed with the reason where it
/// is refused.
pub fn overlay(editor: &Editor, painter: &egui::Painter, view_key: &str, frame: &AreaFrame) {
    let Some((kind, _)) = pending(editor, view_key, frame) else {
        return;
    };
    if kind.strokes() {
        super::tools::brush_overlay(editor, painter, view_key, frame, &kind);
        return;
    }
    let held = painter.ctx().input(Held::of);
    let Some(pointer) = frame.at().map(|ground| snap(ground, held.unsnapped)) else {
        return;
    };
    let Some(said) = said(editor, view_key, frame) else {
        return;
    };
    let canvas = &frame.canvas;
    let ink = if said.refused {
        theme::DANGER
    } else {
        kind.ink()
    };
    let at = canvas.to_screen(pointer);
    if matches!(kind, Kind::Liquid(_)) && !held.take_away {
        rim_mark(editor, painter, view_key, frame, ink);
    }
    let stroke = EStroke::new(1.5, ink);
    for outline in &said.outlines {
        if said.refused {
            ui::paint::dashed_line(painter, outline, stroke, 6.0, 4.0);
        } else {
            painter.add(egui::Shape::line(outline.clone(), stroke));
        }
    }
    for pointer in &said.takes {
        if let Some(bounds) = frame.module_bounds(pointer) {
            let corners = canvas.outline(bounds);
            let stroke = EStroke::new(2.0, theme::DANGER);
            painter.add(egui::Shape::closed_line(corners.clone(), stroke));
            painter.line_segment([corners[0], corners[2]], stroke);
            painter.line_segment([corners[1], corners[3]], stroke);
        }
    }
    if said.outlines.is_empty() && said.takes.is_empty() {
        if said.refused {
            hatch(painter, at);
        } else {
            painter.circle_stroke(at, 5.0, stroke);
        }
    }
    let tag = said.bounds().map_or(at + Vec2::new(14.0, -10.0), |bounds| {
        let stage = canvas.screen.shrink2(TAG_CLEAR);
        stage.clamp(egui::pos2(bounds.left(), bounds.top() - 6.0))
    });
    frame.labels.chip(tag, said.label, ink);
    for (line, note) in said.notes.iter().enumerate() {
        frame.labels.chip(
            tag + Vec2::new(0.0, -18.0 * (line + 1) as f32),
            note,
            theme::WARN,
        );
    }
}

/// The outlines of what `changes` lay, on the screen, each closed where it is one.
fn ghost_outlines(frame: &AreaFrame, changes: &[DrawnChange]) -> Vec<Vec<egui::Pos2>> {
    let mut outlines = Vec::new();
    for change in changes {
        match change {
            DrawnChange::Add(AreaModule::Group(copy)) => match copy_parts(frame, copy, changes) {
                Some(parts) => {
                    for part in &parts {
                        module_outlines(frame, &part.module, &mut outlines);
                    }
                }
                None => module_outlines(frame, &AreaModule::Group(copy.clone()), &mut outlines),
            },
            DrawnChange::Add(module) | DrawnChange::Set(_, module) => {
                module_outlines(frame, module, &mut outlines);
            }
            DrawnChange::AddNodes(added) => {
                for module in nodes::modules(added) {
                    module_outlines(frame, &module.module, &mut outlines);
                }
            }
            DrawnChange::Warp(plan) => {
                for module in nodes::modules(std::slice::from_ref(&plan.here)) {
                    module_outlines(frame, &module.module, &mut outlines);
                }
            }
            DrawnChange::Pour(_, points) if points.len() > 1 => {
                outlines.push(frame.canvas.polyline(points));
            }
            DrawnChange::Pour(..)
            | DrawnChange::Remove(_)
            | DrawnChange::LeaveOut(_)
            | DrawnChange::NamePart(_) => {}
        }
    }
    outlines
}

/// The parts of `copy`, a copy of a saved group not laid yet, as they would stand with what it
/// says of its own, each part `changes` name going by its new name: none where its group doesn't
/// load or the parts can't stand so.
fn copy_parts(
    frame: &AreaFrame,
    copy: &GroupCopy,
    changes: &[DrawnChange],
) -> Option<Vec<SceneModule>> {
    let mut def = frame.groups.saved(&frame.reader, copy.based_on)?;
    for change in changes {
        if let DrawnChange::NamePart(named) = change
            && let Some(name) = nodes::node_mut(&mut Arc::make_mut(&mut def).children, &named.part)
                .map(SceneNode::name_mut)
        {
            *name = Some(named.name.clone());
        }
    }
    let stood = group::standing_alone(frame.reader.scope(), &def, copy).ok()?;
    Some(nodes::modules(&stood.children))
}

/// The outlines `module` takes on the ground, on the screen: its own where it has one, the
/// footprint of its prop where it is a thing, else the box it takes.
fn module_outlines(frame: &AreaFrame, module: &AreaModule, outlines: &mut Vec<Vec<egui::Pos2>>) {
    let canvas = &frame.canvas;
    let closed = |points: &[Pos<Meters>]| {
        let mut outline = canvas.closed(points);
        outline.extend(outline.first().copied());
        outline
    };
    match module {
        AreaModule::Floor(floor) => outlines.push(closed(&floor.outline)),
        AreaModule::Place(AreaPlace { outlines: held, .. }) => {
            outlines.extend(held.iter().map(|outline| closed(outline)));
        }
        AreaModule::Life(life) if !life.outline.is_empty() => {
            outlines.push(closed(&life.outline));
        }
        AreaModule::Wall(run) => outlines.push(canvas.polyline(&run.points)),
        AreaModule::Way(way) => outlines.push(canvas.polyline(&way.points)),
        AreaModule::Building(building) => {
            outlines.extend(
                enclose::outlines(building, Storey::GROUND)
                    .iter()
                    .map(|room| closed(room)),
            );
        }
        AreaModule::Thing(thing) => {
            let footprint = (thing.prop)
                .and_then(|prop| loaded(&frame.content, &frame.reader, prop))
                .map(|def| def.footprint.outlines(thing.at, thing.turn, thing.scale))
                .unwrap_or_default();
            let taken: Vec<_> = (footprint.iter())
                .filter(|outline| outline.len() >= 3)
                .map(|outline| closed(outline))
                .collect();
            if taken.is_empty() {
                outlines.push(closed(&box_outline(shapes::cell_rect(thing.at))));
            }
            outlines.extend(taken);
        }
        _ => {
            if let Some(bounds) = shapes::bounds(module, None) {
                outlines.push(closed(&box_outline(bounds)));
            }
        }
    }
}

/// The outline of a gesture that lays nothing, so its refusal has a ghost to be said on: the box
/// or the line it draws.
fn gesture_outline(frame: &AreaFrame, kind: &Kind, gesture: &Gesture) -> Vec<Vec<egui::Pos2>> {
    if gesture.is_click() {
        return Vec::new();
    }
    let canvas = &frame.canvas;
    match gesture.shape {
        DrawShape::Patch => {
            let mut outline = canvas.closed(&box_outline(gesture.bounds()));
            outline.extend(outline.first().copied());
            vec![outline]
        }
        DrawShape::Line => vec![canvas.polyline(&gesture.points)],
        DrawShape::Spot => {
            let _ = kind;
            Vec::new()
        }
    }
}

/// The hollow round the ground under the pointer, where the held liquid's ghost has found it.
fn hollow_under(editor: &Editor, view_key: &str, frame: &AreaFrame) -> Option<Arc<Hollow>> {
    let held = frame.response.ctx.input(Held::of);
    let at = snap(frame.at()?, held.unsnapped);
    let view = editor.views.area.view(view_key);
    view.liquid
        .hollow_found(frame.made, &frame.area().heights, at)
}

/// Marks the lowest point of the rim of the hollow a held liquid would fill: where it spills
/// over once its level passes that.
fn rim_mark(
    editor: &Editor,
    painter: &egui::Painter,
    view_key: &str,
    frame: &AreaFrame,
    ink: Color32,
) {
    let Some(hollow) = hollow_under(editor, view_key, frame) else {
        return;
    };
    let Some(spill) = hollow.spill.filter(|spill| spill.level > hollow.ground) else {
        return;
    };
    let at = frame.canvas.to_screen(spill.over);
    painter.circle_stroke(at, 4.0, EStroke::new(1.5, ink));
    frame.labels.chip(
        at + Vec2::new(10.0, -8.0),
        format!("rim · {} m", crate::forms::metres(spill.level.0)),
        ink,
    );
}

/// The props the card in hand would stand under the pointer, for the viewport to show each
/// where it would land: the thing a card lays, what is harvested, the mark of a warp, and the
/// things of a group.
pub(super) fn ghost_props(
    editor: &Editor,
    view_key: &str,
    frame: &AreaFrame,
) -> Vec<PropPlacement> {
    let modules = ghost_modules(editor, view_key, frame);
    let mut placed = Vec::new();
    for module in &modules {
        match module {
            AreaModule::Thing(thing) => placed.extend(thing.placed()),
            AreaModule::Life(life) => placed.extend(harvested(life)),
            _ => {}
        }
    }
    placed
}

/// What the one of `life` stands as where it is harvested rather than a creature.
fn harvested(life: &Life) -> Option<PropPlacement> {
    let [
        LifeShare {
            what: Some(LifeKind::Prop(prop)),
            ..
        },
    ] = life.who.as_slice()
    else {
        return None;
    };
    Some(PropPlacement {
        prop: *prop,
        at: life.at?,
        yaw: life.facing,
        scale: 1.0,
        rise: Meters::default(),
    })
}

/// The creatures the card in hand would stand under the pointer, each with the way it faces and
/// its pose.
pub(super) fn ghost_creatures(
    editor: &Editor,
    view_key: &str,
    frame: &AreaFrame,
) -> Vec<(NpcId, StoreyPos, Degrees, Pose)> {
    (ghost_modules(editor, view_key, frame).iter())
        .filter_map(|module| match module {
            AreaModule::Life(life) => {
                let (npc, at) = shapes::standing(life)?;
                let stands = StoreyPos::new(at, life.storey);
                Some((npc, stands, life.facing, life.pose))
            }
            _ => None,
        })
        .collect()
}

/// What the card in hand would lay where the pointer is, the parts of a group each by itself.
fn ghost_modules(editor: &Editor, view_key: &str, frame: &AreaFrame) -> Vec<AreaModule> {
    let Some(Ok(lays)) = would_lay(editor, view_key, frame) else {
        return Vec::new();
    };
    let mut held = Vec::new();
    let mut take = |parts: &[SceneModule]| {
        held.extend(
            parts
                .iter()
                .take(MOST_GHOSTS)
                .map(|part| part.module.clone()),
        );
    };
    for change in &lays.changes {
        match change {
            DrawnChange::Add(AreaModule::Group(copy)) => {
                take(&copy_parts(frame, copy, &lays.changes).unwrap_or_default());
            }
            DrawnChange::Add(module) => take(&[SceneModule {
                pointer: String::new(),
                module: module.clone(),
            }]),
            DrawnChange::AddNodes(added) => take(&nodes::modules(added)),
            DrawnChange::Warp(plan) => take(&nodes::modules(std::slice::from_ref(&plan.here))),
            _ => {}
        }
    }
    held
}

/// How far off the stage a corner of what is in hand may lie and still be told: one behind the
/// camera lies far beyond it.
pub(super) const OFF_SCREEN: f32 = 4000.0;

/// How far inside the stage's edges the ghost's label is held where the ghost reaches past them.
const TAG_CLEAR: Vec2 = Vec2::new(8.0, 28.0);

/// How many things of a group stand as ghosts under the pointer: the rest show by their
/// outlines alone.
pub(super) const MOST_GHOSTS: usize = 64;

/// A refusal's mark at the pointer: a ring hatched across, so it is never told by colour alone.
fn hatch(painter: &egui::Painter, at: egui::Pos2) {
    const RING: f32 = 14.0;
    let stroke = EStroke::new(1.5, theme::DANGER);
    painter.circle_stroke(at, RING, stroke);
    for step in -2..=2 {
        let off = step as f32 * RING / 2.5;
        let half = (RING * RING - off * off).max(0.0).sqrt() * std::f32::consts::FRAC_1_SQRT_2;
        let middle = at + Vec2::new(off, -off) * std::f32::consts::FRAC_1_SQRT_2;
        painter.line_segment(
            [middle - Vec2::splat(half), middle + Vec2::splat(half)],
            stroke,
        );
    }
}
