//! A stage for one thing: the game's renderer drawing the practice ground with a prop or a rig on
//! it, into a view's viewport, from an orbit camera that turns on its own until
//! the pointer takes it.

use std::sync::Arc;

use engine::core::content::Content;
use engine::core::geometry::Capsule;
use engine::core::ground::HousedIn;
use engine::core::jobs::Handoff;
use engine::core::math::{Offset, Pos};
use engine::core::render::WorldPlace;
use engine::core::units::{Degrees, HourOfDay, Meters, Radians};
use engine::core::work::{WorkKind, WorkStep, WorkTask, off_frame};
use engine::systems::area::practice::PRACTICE_SIZE;
use engine::systems::area::{self, Kept, Picture, Pictured, Weather};
use ui::egui::{self, Color32, Pos2, Rect, Stroke, Ui, UiBuilder};
use ui::face::TextRole;
use ui::glyph::{self, Mark};
use ui::{chip, ends, ink, theme};

use std::collections::BTreeMap;

use engine::systems::actor::appearance;
use engine::systems::actor::render;
use engine::systems::actor::skeleton::{Cue, EquipmentSlot, Hand};
use engine::systems::actor::stance::{HandIndex, StanceId};
use engine::systems::actor::{Action, ActorModel, Appearance, BodyId, Motion, Pose};
use engine::systems::item::{Grip, ItemId, Wear};
use engine::systems::player;

use ui::egui::{Response, Sense, Vec2};

use super::area::camera::{self, AreaCanvas, CameraFreedom, CameraRoom, LENS, OrbitCamera, PITCH};
use super::area::viewport::{
    AlwaysShows, Ghost, PlayedEffect, Request, StageClip, StageLayers, StandingActor, StandingProp,
};
use super::rounds::Rounds;
use crate::app::Editor;
use crate::project::Project;
use crate::stage::live::{Framed, LiveShown};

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
    pub muted: bool,
    pub rounds: Rounds,
}

impl Default for StageToggles {
    fn default() -> StageToggles {
        StageToggles {
            turning: false,
            hitbox: true,
            grips: true,
            person: true,
            muted: true,
            rounds: Rounds::default(),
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

/// The bar under a stage view: at its far end what `beside` adds and returns, with the `shown` stage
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
    /// How the camera stands until it is moved.
    home: OrbitCamera,
    pub following: Offset<Meters>,
    /// How far off a live world it frames fits the view, from which the designer goes nearer or
    /// farther.
    fits: Meters,
    picture: StagePicture,
}

impl StageState {
    /// A stage seen through `camera`.
    pub fn looking(camera: OrbitCamera) -> StageState {
        StageState {
            home: camera,
            fits: camera.distance,
            camera,
            following: Offset::zero(),
            picture: StagePicture::default(),
        }
    }

    pub(crate) fn seen_from(&mut self, home: OrbitCamera) {
        if self.camera == self.home {
            self.camera = home;
        }
        self.home = home;
    }

    /// A stage framing a thing `radius` metres big.
    pub fn framing(radius: f64) -> StageState {
        StageState::looking(framing(radius))
    }

    /// A stage framing what `framed` tells of a live world.
    pub(crate) fn framing_live(framed: Framed) -> StageState {
        StageState::looking(framing_live(framed))
    }

    /// Goes on seeing what `framed` tells of the live world it was made framing, as that moves:
    /// eased over the `dt` seconds since the frame before, for the world moves a tick at a time.
    pub(crate) fn follow(&mut self, framed: Framed, dt: f32) {
        let nearer = f64::from(1.0 - (-dt / FOLLOWS_IN).exp());
        self.following += (framed.middle - self.home.target - self.following) * nearer;
        let wanted = framing_live(framed).distance;
        let fits = self.fits + Meters((wanted - self.fits).0 * nearer);
        let farther = fits.0 / self.fits.0;
        self.camera.distance = Meters(self.camera.distance.0 * farther);
        self.fits = fits;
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
    /// Whether the picture was there to draw.
    pub whole: bool,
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
    let yaw = state.camera.yaw;
    let room = CameraRoom {
        area: &picture.area,
        height: rect.height(),
        farthest: camera::STAGE_FARTHEST,
        freedom: CameraFreedom::RoundAThing,
    };
    (editor.views.camera).navigate(ui, &response, &mut state.camera, room);
    let toggles = &mut editor.views.toggles;
    if state.camera.yaw != yaw {
        toggles.turning = false;
    }
    if response.double_clicked() {
        state.camera.target = state.home.target;
        state.camera.lift = state.home.lift;
    }
    if toggles.turning {
        spin(&mut state.camera, dt);
        ui.ctx().request_repaint();
    }
    mute_button(ui, rect, toggles);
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
        let shot = StageShot {
            cast,
            lit,
            ..StageShot::empty(self.canvas.camera, self.picture.clone())
        };
        self.show(editor, ui, shot);
    }

    pub(crate) fn show(self, editor: &mut Editor, ui: &Ui, shot: StageShot) {
        let camera = self.canvas.camera;
        let shot = StageShot { camera, ..shot };
        request(editor, ui, &self.view_key, self.rect, shot);
    }

    /// Asks for the picture with what a `live` world shows going on in it, lit as `lit` says and
    /// looking into the part of a building it goes on `inside` of.
    pub fn play(
        self,
        editor: &mut Editor,
        ui: &Ui,
        live: LiveShown,
        (lit, inside): (StageLight, Option<HousedIn>),
    ) {
        let shot = StageShot {
            live: Some(live),
            lit,
            inside,
            ..StageShot::empty(self.canvas.camera, self.picture.clone())
        };
        self.show(editor, ui, shot);
    }
}

fn mute_button(ui: &mut Ui, rect: Rect, toggles: &mut StageToggles) {
    let at = Rect::from_min_size(
        rect.max - Vec2::splat(MUTE_BUTTON + MUTE_INSET),
        Vec2::splat(MUTE_BUTTON),
    );
    ui.painter()
        .rect_filled(at, MUTE_BUTTON / 4.0, Color32::from_black_alpha(120));
    let (mark, said) = if toggles.muted {
        (Mark::Mute, "Unmute the previews")
    } else {
        (Mark::Speaker, "Mute the previews")
    };
    let mut corner = ui.new_child(UiBuilder::new().max_rect(at));
    if glyph::button(&mut corner, mark, MUTE_BUTTON, Color32::WHITE, said).clicked() {
        toggles.muted = !toggles.muted;
    }
}

const MUTE_BUTTON: f32 = 26.0;
const MUTE_INSET: f32 = 8.0;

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
    /// The part of a building the view looks into, whose roof and storeys above are lifted off.
    pub inside: Option<HousedIn>,
}

impl StageShot {
    /// `picture` seen from `camera` with nothing on it.
    pub fn empty(camera: OrbitCamera, picture: Arc<Picture>) -> StageShot {
        StageShot {
            camera,
            picture,
            cast: Vec::new(),
            effect: None,
            prop: None,
            lit: StageLight::default(),
            live: None,
            inside: None,
        }
    }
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

/// How long the view takes to all but catch up with what it follows, in seconds.
const FOLLOWS_IN: f32 = 0.35;

/// A camera that sees what `framed` tells of a live world.
pub(crate) fn framing_live(framed: Framed) -> OrbitCamera {
    OrbitCamera {
        target: framed.middle,
        lift: framed.lift,
        ..framing(framed.reach.0)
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
        StageStands::Nowhere => {
            tell_impossible(painter, rect, "The game has no terrain to stand on.");
            return None;
        }
        StageStands::OnItsWay if editor.loaded().is_none() => "Loading the game…",
        StageStands::OnItsWay => {
            ui.ctx().request_repaint();
            "Setting up a preview…"
        }
    };
    placeholder(painter, rect, waits);
    None
}

/// Stands over `size` in place of a view the game's content can't give, with `why`: it is the game
/// that is to be mended.
pub(crate) fn impossible(ui: &mut Ui, size: Vec2, why: &str) {
    let (rect, response) = ui.allocate_exact_size(size, Sense::hover());
    response.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Label, true, why));
    tell_impossible(&ui.painter_at(rect), rect, why);
}

const IMPOSSIBLE: Color32 = Color32::from_rgb(0xe0, 0x14, 0x14);

fn tell_impossible(painter: &egui::Painter, rect: Rect, why: &str) {
    painter.rect_filled(rect, 4.0, ink::CREAM);
    painter.rect_stroke(
        rect,
        4.0,
        Stroke::new(3.0, IMPOSSIBLE),
        egui::StrokeKind::Inside,
    );
    let across = (rect.width() - 48.0).max(80.0);
    let lines = [("The game's content can't show this", 26.0), (why, 20.0)].map(|(said, size)| {
        let mut line = TextRole::Name.job(said, IMPOSSIBLE);
        for section in &mut line.sections {
            section.format.font_id.size = size;
        }
        line.wrap.max_width = across;
        line.halign = egui::Align::Center;
        painter.layout_job(line)
    });
    let tall: f32 = lines.iter().map(|line| line.size().y + LINE_GAP).sum();
    let mut at = Pos2::new(rect.center().x, rect.center().y - tall / 2.0);
    for line in lines {
        let height = line.size().y;
        painter.galley(at, line, IMPOSSIBLE);
        at.y += height + LINE_GAP;
    }
}

const LINE_GAP: f32 = 12.0;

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
        inside,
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
        silent: editor.views.toggles.muted,
        effect,
        outlines: Default::default(),
        shapes: Default::default(),
        pointer: None,
        lifted: inside,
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
