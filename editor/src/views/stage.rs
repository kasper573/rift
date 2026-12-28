//! A stage for one thing: the game's renderer drawing the practice ground with a prop or a rig on
//! it, into a view's viewport, from an orbit camera that turns on its own until
//! the pointer takes it.

use std::sync::Arc;

use engine::core::content::Content;
use engine::core::geometry::Capsule;
use engine::core::jobs::Handoff;
use engine::core::math::{Offset, Pos};
use engine::core::render::WorldPlace;
use engine::core::units::{Degrees, HourOfDay, Meters, Radians};
use engine::core::work::{WorkKind, WorkStep, WorkTask, off_frame};
use engine::systems::area::practice::PRACTICE_SIZE;
use engine::systems::area::{self, Kept, Picture, Pictured, Weather};
use ui::egui::{self, Color32, Pos2, Rect, Stroke, Ui, UiBuilder};
use ui::{chip, ends, theme};

use std::collections::BTreeMap;

use engine::systems::actor::appearance;
use engine::systems::actor::render;
use engine::systems::actor::skeleton::{Cue, EquipmentSlot, Hand};
use engine::systems::actor::stance::{HandIndex, StanceId};
use engine::systems::actor::{Action, ActorModel, Appearance, BodyId, Motion, Pose};
use engine::systems::item::{Grip, ItemId, Wear};
use engine::systems::player;

use ui::egui::{Response, Sense, Vec2};

use super::area::camera::{self, AreaCanvas, LENS, OrbitCamera, PITCH};
use super::area::viewport::{
    AlwaysShows, Ghost, PlayedEffect, Request, StageClip, StageLayers, StandingActor, StandingProp,
};
use crate::app::Editor;
use crate::project::Project;
use crate::stage::live::LiveShown;

/// How fast a stage turns on its own.
const TURN: Degrees = Degrees(24.0);
const YAW: Degrees = Degrees(30.0);
/// How much more than the body the stage of one shows: what stands over the picture has its room
/// above and below it.
const ROUND_A_BODY: f64 = 1.3;

static STANDING: WorkKind = WorkKind::new("Setting up a preview", WorkStep::Standing);

/// A picture of the stage, made again off the frame when the project's content moves or the stage
/// shows something else.
#[derive(Default)]
pub(crate) struct StagePicture {
    made: Option<(PictureOf, Option<Arc<Picture>>)>,
    making: Option<(PictureOf, WorkTask<Option<Picture>>)>,
}

/// What a picture of the stage is of: what it shows, of the content at a generation.
#[derive(Clone, Copy, PartialEq)]
struct PictureOf {
    pictured: Pictured,
    generation: u64,
}

/// What a stage has to show.
pub(crate) enum StageStands {
    Shown(Arc<Picture>),
    OnItsWay,
    /// The game has nothing to make it of.
    Nowhere,
}

impl StageStands {
    pub fn shown(self) -> Option<Arc<Picture>> {
        match self {
            StageStands::Shown(picture) => Some(picture),
            StageStands::OnItsWay | StageStands::Nowhere => None,
        }
    }
}

impl StagePicture {
    /// The picture of `pictured` as the content in hand of `project` has it, or what stood on the
    /// stage before while that is made.
    pub fn of(&mut self, project: &Project, pictured: Pictured) -> StageStands {
        let Some(content) = project.staged() else {
            return StageStands::OnItsWay;
        };
        let of = PictureOf {
            pictured,
            generation: project.content_generation,
        };
        self.take_made();
        if self.made.as_ref().is_none_or(|(made, _)| *made != of) {
            if pictured == Pictured::Stage {
                self.made = Some((of, area::bare_stage(&content).map(Arc::new)));
            } else if self.making.is_none() {
                let picture =
                    off_frame(move |off| area::picture(&content, pictured, Kept::All, off));
                self.making = Some((of, project.work.spawn(&STANDING, picture)));
            }
        }
        match &self.made {
            Some((_, Some(picture))) => StageStands::Shown(picture.clone()),
            Some((made, None)) if *made == of => StageStands::Nowhere,
            _ => StageStands::OnItsWay,
        }
    }

    fn take_made(&mut self) {
        let Some((of, task)) = self.making.take() else {
            return;
        };
        match Handoff::AsDone.take(task) {
            Ok(picture) => self.made = Some((of, picture.map(Arc::new))),
            Err(task) => self.making = Some((of, task)),
        }
    }
}

/// What every stage of the editor shows, the same in every tab for as long as the editor runs.
pub struct StageToggles {
    /// Whether stages turn on their own until the pointer takes them.
    pub turning: bool,
    pub hitbox: bool,
    /// Whether the points something hangs from are drawn over a body.
    pub grips: bool,
    /// Whether the game's player stands beside a prop, for its size.
    pub person: bool,
}

impl Default for StageToggles {
    fn default() -> StageToggles {
        StageToggles {
            turning: false,
            hitbox: true,
            grips: true,
            person: true,
        }
    }
}

/// A chip labelled `label` flipping `on`.
pub fn toggle(ui: &mut Ui, label: &str, on: &mut bool) {
    if chip::toggle(ui, label, *on).clicked() {
        *on = !*on;
    }
}

/// What a stage can be asked to show, as a chip in its view's bar.
#[derive(Clone, Copy)]
pub enum StageToggle {
    Turning,
    Hitbox,
    Grips,
    Person,
}

/// The bar over a stage view: at its far end what `beside` adds and returns, with the `shown` stage
/// toggles after it.
pub fn bar<T>(
    ui: &mut Ui,
    toggles: &mut StageToggles,
    shown: &[StageToggle],
    beside: impl FnOnce(&mut Ui) -> T,
) -> T {
    let bar = ui.horizontal(|ui| {
        let ((), added) = ends::show(
            ui,
            toggles,
            |_, _| (),
            |toggles, ui| {
                let added = beside(ui);
                for toggle_of in shown {
                    match toggle_of {
                        StageToggle::Turning => toggle(ui, "turning", &mut toggles.turning),
                        StageToggle::Hitbox => toggle(ui, "hitbox", &mut toggles.hitbox),
                        StageToggle::Grips => toggle(ui, "hands", &mut toggles.grips),
                        StageToggle::Person => toggle(ui, "person", &mut toggles.person),
                    }
                }
                added
            },
        );
        added
    });
    bar.inner
}

/// What a view's stage keeps from frame to frame: where its camera looks from, how far from there
/// it looks this frame to follow what walks on it, and the picture it stands things on.
#[derive(Default)]
pub struct StageState {
    pub camera: OrbitCamera,
    pub following: Offset<Meters>,
    picture: StagePicture,
}

impl StageState {
    /// A stage seen through `camera`.
    pub fn looking(camera: OrbitCamera) -> StageState {
        StageState {
            camera,
            following: Offset::zero(),
            picture: StagePicture::default(),
        }
    }

    /// A stage framing a thing `radius` metres big.
    pub fn framing(radius: f64) -> StageState {
        StageState {
            camera: framing(radius),
            following: Offset::zero(),
            picture: StagePicture::default(),
        }
    }

    /// A stage framing a body of `hitbox` whole, from its feet, `off` the ground, to its head.
    pub fn framing_body(hitbox: Capsule, off: Meters) -> StageState {
        let half = hitbox.height.0 / 2.0;
        StageState::looking(OrbitCamera {
            lift: Meters(half + off.0),
            ..framing(half.hypot(hitbox.radius.0) * ROUND_A_BODY)
        })
    }

    /// The picture of what the stage shows, `pictured`, drawn anew when the content changes.
    pub(crate) fn picture(&mut self, project: &Project, pictured: Pictured) -> StageStands {
        self.picture.of(project, pictured)
    }
}

/// The stage drawn this frame with the camera moved as the pointer asks, for a view to draw over
/// and then stand its cast on.
pub struct Turntable {
    pub rect: Rect,
    pub response: Response,
    pub canvas: AreaCanvas,
    pub picture: Arc<Picture>,
    view_key: String,
    whole: bool,
}

/// Draws `pictured` on the stage `view_key` keeps in `state` over `size`, or says why there is
/// nothing to stand on.
pub fn turntable(
    editor: &mut Editor,
    ui: &mut Ui,
    view_key: &str,
    size: Vec2,
    state: &mut StageState,
    pictured: Pictured,
) -> Option<Turntable> {
    let (rect, response) = ui.allocate_exact_size(size, Sense::click_and_drag());
    let painter = ui.painter_at(rect);
    painter.rect_filled(rect, 4.0, theme::CANVAS);
    let stands = state.picture(editor.project.as_ref()?, pictured);
    let picture = shown_or_told(editor, ui, &painter, rect, stands)?;
    let whole = show_picture(editor, ui, &painter, rect, view_key);
    let dt = ui.input(|i| i.stable_dt).min(0.1);
    let busy = camera::navigate(
        ui,
        &response,
        &mut state.camera,
        rect.height(),
        camera::STAGE_FARTHEST,
    );
    let toggles = &mut editor.views.toggles;
    if busy && response.dragged_by(egui::PointerButton::Secondary) {
        toggles.turning = false;
    }
    if response.double_clicked() {
        state.camera.target = center();
    }
    if toggles.turning {
        spin(&mut state.camera, dt);
        ui.ctx().request_repaint();
    }
    let mut camera = state.camera;
    camera.target += state.following;
    let canvas = AreaCanvas::new(rect, camera, picture.area.clone());
    Some(Turntable {
        rect,
        response,
        canvas,
        view_key: view_key.to_owned(),
        picture,
        whole,
    })
}

impl Turntable {
    /// Where a view draws what lies over the picture, out of sight and reach until the picture is
    /// there.
    pub fn over(&self, ui: &mut Ui) -> Ui {
        let mut over = ui.new_child(UiBuilder::new().max_rect(self.rect));
        over.set_clip_rect(ui.clip_rect().intersect(self.rect));
        if !self.whole {
            over.set_invisible();
        }
        over
    }

    /// Asks for the picture with `cast` standing on it, lit as `lit` says.
    pub fn stand(self, editor: &mut Editor, ui: &Ui, cast: Vec<StandingActor>, lit: StageLight) {
        request(
            editor,
            ui,
            &self.view_key,
            self.rect,
            StageShot {
                camera: self.canvas.camera,
                picture: self.picture,
                cast,
                effect: None,
                prop: None,
                lit,
                live: None,
            },
        );
    }
}

/// What a stage is asked to draw: `picture` with `cast` standing on it, from `camera`, lit as
/// `lit` says.
pub struct StageShot {
    pub camera: OrbitCamera,
    pub picture: Arc<Picture>,
    pub cast: Vec<StandingActor>,
    /// The effect played on the stage, and the prop standing there for one to play on.
    pub effect: Option<PlayedEffect>,
    pub prop: Option<Ghost>,
    pub lit: StageLight,
    /// What a live world shows on the stage.
    pub live: Option<LiveShown>,
}

/// The light a stage is drawn in: at an hour of the game's day, under a weather, each as its
/// picture's area is authored when none is given, its ground lying as a rain `rained` hard left
/// it, 0 none to 1 a cloudburst, or as the weather's own rain leaves it when none is given.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct StageLight {
    pub hour: Option<HourOfDay>,
    pub weather: Option<Weather>,
    pub rained: Option<f32>,
}

/// An actor of `look` with `worn` on, as big as its look has it, standing in the middle of the
/// stage, in `clip` held at `held`, sounding the cues it `crossed` this frame, holding `props`.
pub fn standing(
    content: &Content,
    (look, worn): (&Appearance, &BTreeMap<EquipmentSlot, ItemId>),
    clip: Option<StageClip>,
    held: Option<engine::core::units::Seconds>,
    crossed: Vec<Cue>,
    props: Vec<StandingProp>,
) -> StandingActor {
    let model = ActorModel::get(content, look.body);
    StandingActor {
        body: model.dressed(&appearance::look(content, look, worn)),
        clip,
        place: WorldPlace::at(center(), model.hovers()).scaled(model.drawn_scale(look.size)),
        held,
        crossed,
        props,
        layers: None,
        shows: AlwaysShows::of(model),
    }
}

/// The game's player idling `aside` metres east of the middle of the stage, for the size of what
/// stands there to be told by.
pub fn person(content: &Content, aside: Meters) -> StandingActor {
    let class = player::def(content).first_class().get(content);
    let look = class.look.resolve(content);
    let idle = Some(model_idle_clip(ActorModel::get(content, look.body)));
    let dressed = (&look, &BTreeMap::new());
    let mut person = standing(content, dressed, idle, None, Vec::new(), Vec::new());
    person.place.at += Offset::new(aside.0, 0.0);
    person
}

/// The clip `model` idles in, standing in no stance.
pub(crate) fn model_idle_clip(model: &ActorModel) -> StageClip {
    let idle = model.standing_clip(None, &Motion::Action(Action::Idle), Pose::Idle);
    StageClip::played(model.rig(), idle)
}

/// What the layers of a rig standing still and holding props in `stance` are told: idling, so the
/// clasps of the hands that hold a prop close, and the stance carries, as they do in the game.
pub fn holding(body: BodyId, stance: Option<StanceId>) -> StageLayers {
    StageLayers {
        body,
        action: Action::Idle,
        stance,
        stepped: false,
    }
}

/// The middle of the stage, where what it shows stands.
pub fn center() -> Pos<Meters> {
    PRACTICE_SIZE.bounds().center()
}

/// A camera at the editor's pitch, looking at the middle of the stage from far enough to see a
/// thing `radius` metres big.
pub fn framing(radius: f64) -> OrbitCamera {
    OrbitCamera {
        target: center(),
        yaw: YAW.radians(),
        pitch: PITCH.radians(),
        distance: Meters((radius.max(0.5) / f64::from((LENS.radians().0 / 2.0).sin())).max(2.5)),
        ..OrbitCamera::default()
    }
}

/// Turns `camera` on by the frame's `dt` seconds.
pub fn spin(camera: &mut OrbitCamera, dt: f32) {
    camera.yaw = Radians(camera.yaw.0 + TURN.radians().0 * dt);
}

/// Draws the picture last rendered for `view_key` over `rect`, once it has shown all it is of,
/// and says what it waits on until then. Whether the picture was drawn.
pub(crate) fn show_picture(
    editor: &Editor,
    ui: &Ui,
    painter: &egui::Painter,
    rect: Rect,
    view_key: &str,
) -> bool {
    match editor.views.area.viewports.whole(view_key) {
        Ok(shown) => {
            painter.image(shown.texture, rect, crate::thumbs::FULL_UV, Color32::WHITE);
            true
        }
        Err(awaited) => {
            placeholder(painter, rect, &format!("{awaited}…"));
            ui.ctx().request_repaint();
            false
        }
    }
}

/// The picture a stage `stands` with, or what it waits on told in its room `rect`.
pub(crate) fn shown_or_told(
    editor: &Editor,
    ui: &Ui,
    painter: &egui::Painter,
    rect: Rect,
    stands: StageStands,
) -> Option<Arc<Picture>> {
    let waits = match stands {
        StageStands::Shown(picture) => return Some(picture),
        StageStands::Nowhere => "The game has no terrain to stand on",
        StageStands::OnItsWay if editor.loaded().is_none() => "Loading the game…",
        StageStands::OnItsWay => {
            ui.ctx().request_repaint();
            "Setting up a preview…"
        }
    };
    placeholder(painter, rect, waits);
    None
}

/// What stands in the room `rect` of a picture that isn't there yet: `words` for what it waits on.
pub(crate) fn placeholder(painter: &egui::Painter, rect: Rect, words: &str) {
    painter.rect_filled(rect, 4.0, Color32::BLACK);
    painter.text(
        rect.center(),
        egui::Align2::CENTER_CENTER,
        words,
        egui::FontId::proportional(14.0),
        Color32::WHITE,
    );
}

/// Asks the viewport `view_key` to draw `shot` at `rect`'s size next frame.
pub fn request(editor: &mut Editor, ui: &Ui, view_key: &str, rect: Rect, shot: StageShot) {
    let pixels_per_point = ui.ctx().pixels_per_point();
    let size =
        [rect.width(), rect.height()].map(|side| (side * pixels_per_point).round().max(1.0) as u32);
    ask(editor, view_key, (size, pixels_per_point), shot);
}

/// Asks the viewport `view_key` to draw `shot` next frame, `size` pixels large with so many to a
/// point.
pub(crate) fn ask(
    editor: &mut Editor,
    view_key: &str,
    (size, pixels_per_point): ([u32; 2], f32),
    shot: StageShot,
) {
    let StageShot {
        camera,
        picture,
        cast,
        effect,
        prop,
        lit,
        live,
    } = shot;
    let Some(project) = editor.project.as_ref() else {
        return;
    };
    let Some(content) = project.staged() else {
        return;
    };
    let weather = lit.weather.unwrap_or(picture.area.weather.first());
    editor.views.area.viewports.request(Request {
        key: view_key.to_owned(),
        size,
        pixels_per_point,
        live,
        camera,
        transform: camera.transform(picture.area.heights.at_hand()),
        pictured_of: None,
        stroke_step: None,
        stroking: false,
        dabbed: None,
        ahead: Default::default(),
        weather,
        hour: lit.hour,
        rained: lit.rained.unwrap_or(weather.rain),
        picture,
        content,
        stroke: None,
        paints: None,
        ghost: prop,
        in_hand: Default::default(),
        stood: Arc::new([]),
        cast: cast.into(),
        effect,
        outlines: Default::default(),
        shapes: Default::default(),
        pointer: None,
        lifted: None,
        indoors: None,
    });
}

/// A small round handle at `at`, filled when `hot`.
pub fn handle(painter: &egui::Painter, at: Pos2, hot: bool, color: Color32) {
    painter.circle_filled(at, 5.0, if hot { color } else { theme::RAISED });
    painter.circle_stroke(at, 5.0, Stroke::new(1.5, color));
}

/// The props `model` holds showing `shown` in its hands, hung as the game hangs them from `hands`,
/// which are the model's own unless a view is editing them.
pub fn props(
    content: &Content,
    model: &ActorModel,
    hands: &[Hand],
    shown: &BTreeMap<HandIndex, ItemId>,
) -> Vec<StandingProp> {
    render::hung(content, model, shown)
        .into_iter()
        .filter_map(|(at, item)| {
            let (_, grip) = item.get(content).wear(content).and_then(Wear::grasp)?;
            prop_in_hand(content, model, at, hands.get(at.index())?, item, grip)
        })
        .collect()
}

/// The prop of `item` hanging from `hand`, the hand at `at` of `model`, by `grip`, either of which
/// may be being edited.
pub(crate) fn prop_in_hand(
    content: &Content,
    model: &ActorModel,
    at: HandIndex,
    hand: &Hand,
    item: ItemId,
    grip: &Grip,
) -> Option<StandingProp> {
    Some(StandingProp {
        hand: at,
        joint: hand.joint.0.clone(),
        prop: item.get(content).look(content)?,
        transform: render::held_at(model, hand, grip),
        plumb: render::plumb_from(model, hand, grip),
        hold: grip.hold,
    })
}
