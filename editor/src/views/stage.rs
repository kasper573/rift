//! A stage for one thing: the game's renderer drawing a flat patch of the home terrain with a
//! prop or a rig on it, into a view's viewport, from an orbit camera that turns on its own until
//! the pointer takes it.

use std::sync::Arc;

use engine::core::content::Content;
use engine::core::geometry::Capsule;
use engine::core::math::{Offset, Pos};
use engine::core::render::WorldPlace;
use engine::core::units::{Degrees, HourOfDay, Meters, Radians};
use engine::systems::area::scenery::Sources;
use engine::systems::area::{self, Kept, PROP_STAGE, Picture, Pictured, Weather};
use ui::egui::{self, Color32, Pos2, Rect, Stroke, Ui};
use ui::face;
use ui::{chip, ends, theme};

use crate::tabs::shown_path;

use std::collections::BTreeMap;

use engine::systems::actor::appearance;
use engine::systems::actor::render;
use engine::systems::actor::skeleton::{Cue, Hand};
use engine::systems::actor::stance::{HandIndex, StanceId};
use engine::systems::actor::{Action, ActorModel, BodyId, Motion, Pose};
use engine::systems::item::{Grip, ItemId, Wear};
use engine::systems::player;

use ui::egui::{Response, Sense, Vec2};

use super::area::camera::{self, AreaCanvas, LENS, OrbitCamera, PITCH};
use super::area::viewport::{
    AlwaysShows, Ghost, PlayedEffect, Request, StageClip, StageLayers, StandingActor, StandingProp,
};
use crate::app::Editor;

/// How fast a stage turns on its own.
const TURN: Degrees = Degrees(24.0);
const YAW: Degrees = Degrees(30.0);
/// How much more than the body the stage of one shows: what stands over the picture has its room
/// above and below it.
const ROUND_A_BODY: f64 = 1.3;

/// A picture of the stage, made again when the project's content moves or the stage shows
/// something else, and kept as it was while it shows the same thing and the files its scenery is
/// made from stay as they were, so the stage stands again only then.
#[derive(Default)]
pub(crate) struct StagePicture {
    made: Option<Made>,
}

struct Made {
    generation: u64,
    pictured: Pictured,
    sources: Sources,
    picture: Arc<Picture>,
}

impl StagePicture {
    /// The picture of `pictured` as `content` stands at `generation`.
    pub fn of(
        &mut self,
        content: &Content,
        generation: u64,
        pictured: Pictured,
    ) -> Option<Arc<Picture>> {
        if let Some(made) = &self.made
            && made.generation == generation
            && made.pictured == pictured
        {
            return Some(made.picture.clone());
        }
        let made = Arc::new(area::picture(content, pictured, Kept::All)?);
        let sources = Sources::of(content, &made.area);
        let picture = match self.made.take() {
            Some(kept) if kept.pictured == pictured && kept.sources == sources => kept.picture,
            _ => made,
        };
        self.made = Some(Made {
            generation,
            pictured,
            sources,
            picture: picture.clone(),
        });
        Some(picture)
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

/// The bar over a stage view: the file's path, cut to the room there is, and at the far end what
/// `beside` adds and returns, with the `shown` stage toggles after it.
pub fn bar<T>(
    ui: &mut Ui,
    key: &str,
    toggles: &mut StageToggles,
    shown: &[StageToggle],
    beside: impl FnOnce(&mut Ui) -> T,
) -> T {
    let bar = ui.horizontal(|ui| {
        let ((), added) = ends::show(
            ui,
            toggles,
            |_, ui| {
                let path = face::mono(shown_path(key)).color(theme::CODE);
                ui.add(egui::Label::new(path).truncate());
            },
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

    /// A stage framing a body of `hitbox` whole, from its feet to its head.
    pub fn framing_body(hitbox: Capsule) -> StageState {
        let half = hitbox.height.0 / 2.0;
        StageState::looking(OrbitCamera {
            lift: Meters(half),
            ..framing(half.hypot(hitbox.radius.0) * ROUND_A_BODY)
        })
    }

    /// The picture of what the stage shows, `pictured`, drawn anew when the content changes.
    pub fn picture(
        &mut self,
        content: &Content,
        generation: u64,
        pictured: Pictured,
    ) -> Option<Arc<Picture>> {
        self.picture.of(content, generation, pictured)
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
    let picture = editor.project.as_ref().and_then(|project| {
        let content = project.content.clone()?;
        state.picture(&content, project.generation, pictured)
    });
    let Some(picture) = picture else {
        painter.text(
            rect.center(),
            egui::Align2::CENTER_CENTER,
            "no terrain to stand on",
            egui::FontId::proportional(13.0),
            theme::MUTED,
        );
        return None;
    };
    show_picture(editor, ui, &painter, rect, view_key);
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
    })
}

impl Turntable {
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

/// A rig of `model` drawn as `body`, standing in the middle of the stage, in `clip` held at `held`,
/// sounding the cues it `crossed` this frame, holding `props`.
pub fn standing(
    model: &ActorModel,
    body: engine::core::render::world::body::Figure,
    clip: Option<StageClip>,
    held: Option<engine::core::units::Seconds>,
    crossed: Vec<Cue>,
    props: Vec<StandingProp>,
) -> StandingActor {
    StandingActor {
        body,
        clip,
        place: WorldPlace::at(center(), Meters(0.0)),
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
    let model = ActorModel::get(content, look.body);
    let body = model.dressed(&appearance::look(content, &look, &BTreeMap::new()));
    let idle = Some(model_idle_clip(model));
    StandingActor {
        place: WorldPlace::at(center() + Offset::new(aside.0, 0.0), Meters(0.0)),
        ..standing(model, body, idle, None, Vec::new(), Vec::new())
    }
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
    PROP_STAGE.bounds().center()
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

/// Draws the picture last rendered for `view_key` over `rect`, or says it is on its way.
pub(crate) fn show_picture(
    editor: &Editor,
    ui: &Ui,
    painter: &egui::Painter,
    rect: Rect,
    view_key: &str,
) {
    match editor.views.area.viewports.shown(view_key) {
        Some(shown) => {
            painter.image(shown.texture, rect, crate::thumbs::FULL_UV, Color32::WHITE);
        }
        None => {
            painter.text(
                rect.center(),
                egui::Align2::CENTER_CENTER,
                "standing the scenery…",
                egui::FontId::proportional(13.0),
                theme::MUTED,
            );
            ui.ctx().request_repaint();
        }
    }
}

/// Asks the viewport `view_key` to draw `shot` at `rect`'s size next frame.
pub fn request(editor: &mut Editor, ui: &Ui, view_key: &str, rect: Rect, shot: StageShot) {
    let pixels_per_point = ui.ctx().pixels_per_point();
    let size =
        [rect.width(), rect.height()].map(|side| (side * pixels_per_point).round().max(1.0) as u32);
    ask(editor, view_key, size, shot);
}

/// Asks the viewport `view_key` to draw `shot`, `size` pixels large, next frame.
pub(crate) fn ask(editor: &mut Editor, view_key: &str, size: [u32; 2], shot: StageShot) {
    let StageShot {
        camera,
        picture,
        cast,
        effect,
        prop,
        lit,
    } = shot;
    let Some(project) = editor.project.as_ref() else {
        return;
    };
    let Some(content) = project.content.clone() else {
        return;
    };
    let weather = lit.weather.unwrap_or(picture.area.weather.first());
    editor.views.area.viewports.request(Request {
        key: view_key.to_owned(),
        size,
        camera,
        transform: camera.transform(&picture.area.heights),
        weather,
        hour: lit.hour,
        rained: lit.rained.unwrap_or(weather.rain),
        picture,
        content,
        stroke: None,
        ghost: prop,
        in_hand: Default::default(),
        since_loaded: Default::default(),
        stood: Arc::new([]),
        cast: cast.into(),
        effect,
        outlines: Default::default(),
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
