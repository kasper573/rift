//! A rendered thumbnail of every prop, for the palette, the prop picker and the row previews, and
//! of what a group or a building stands together: the models alone under a fixed day light from a fixed
//! camera, drawn once by the game's renderer, read back and kept as a texture until a model or how
//! it stands changes. The editor's alone: the game never draws one.

use std::borrow::Cow;
use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use bevy::anti_alias::taa::TemporalAntiAliasing;
use bevy::asset::RecursiveDependencyLoadState;
use bevy::camera::visibility::RenderLayers;
use bevy::camera::{ClearColorConfig, RenderTarget};
use bevy::light::AmbientLight;
use bevy::light::atmosphere::ScatteringMedium;
use bevy::prelude::*;
use bevy::render::gpu_readback::ReadbackOnce;
use bevy::render::render_resource::{TextureFormat, TextureUsages};
use bevy::world_serialization::WorldAssetRoot;
use bevy_egui::EguiUserTextures;
use engine::core::content::Content;
use engine::core::math::Pos;
use engine::core::render::Look;
use engine::core::render::camera::{self as world_camera};
use engine::core::render::world::sky::{self, Sky};
use engine::core::render::world::{RenderProgress, lights};
use engine::core::units::{Degrees, Meters};
use engine::core::work::{Work, WorkKind, WorkStep};
use engine::systems::area::group;
use engine::systems::area::prop::{PropDef, PropId, PropPlacement};
use engine::systems::area::scene::SceneNode;
use engine::systems::area::scenery::{BuiltShown, ShowsBuilt, ShowsProp};
use engine::systems::area::{AreaModule, LaidModule};
use engine::systems::build::{BuildingDef, BuiltPiece, BuiltShape};
use ui::egui;

use crate::app::Editor;
use crate::pools::MadeBeside;
use crate::project::{Project, ProjectFiles};
use crate::views::area::camera::LENS;
use crate::views::area::catalogue;
use crate::views::area::kinds::Armed;
use crate::views::area::lay;

pub const SIZE: u32 = 128;
/// The fewest pixels the largest thing of a picture spans: things strewn over a whole country are
/// specks beside the ground between them, and a picture of them would show nothing.
const LEAST_SEEN: f32 = 4.0;
const LAYER: usize = 399;
const YAW: Degrees = Degrees(30.0);
const PITCH: Degrees = Degrees(35.0);
const SUN_ELEVATION: Degrees = Degrees(50.0);
const SUN_AZIMUTH: Degrees = Degrees(300.0);
/// How much a prop's thumbnail's air scatters the light, of dry air's dust: as dry air does.
const DRY_AIR: f32 = 1.0;

/// The thumbnails rendered so far, and those asked for that are still to draw.
#[derive(Default)]
pub struct PropThumbnails {
    ready: HashMap<Pictured, Ready>,
    /// What can't be drawn as it stands, by its stamp: drawn again once that changes.
    failed: HashMap<Pictured, String>,
    /// What was asked for since the last frame, in the order it is to be drawn: what a view no
    /// longer shows is asked for no more, and waits for nobody.
    asked: Vec<Pictured>,
    drawing: Option<Drawing>,
    stage: Option<Stage>,
    cards: StoodCards,
}

static STANDING: WorkKind = WorkKind::new("Standing what a card lays", WorkStep::Standing);

/// How all that each card lays stands, worked out off the frame for every load of the game: until it
/// is, what stood before.
#[derive(Default)]
struct StoodCards {
    beside: MadeBeside<(u64, HashSet<Pictured>), StoodIn>,
    stand: Arc<StoodIn>,
}

/// How cards stand in one load of the game.
#[derive(Clone, Default)]
struct StoodIn {
    load: u64,
    cards: HashMap<Pictured, Arc<StoodCard>>,
}

struct StoodCard {
    /// The hashes of all it is made of, and how each stands.
    stamp: String,
    posed: Vec<Posed>,
}

impl StoodCards {
    /// Follows `project` with how `cards` stand in the game it loaded last, `content`.
    fn follow(
        &mut self,
        work: &Work,
        (project, content): (&Project, &Content),
        cards: HashSet<Pictured>,
    ) {
        let load = project.content_generation;
        let asked = (load, cards.clone());
        let (was, content) = (self.stand.clone(), content.clone());
        let files = project.content_files().clone();
        let made = self.beside.of((work, &STANDING), asked, move || {
            let known = |card: &Pictured| was.cards.get(card).filter(|_| was.load == load);
            let stands = cards.into_iter().map(|card| {
                let known = known(&card).cloned();
                let stood = known
                    .unwrap_or_else(|| Arc::new(StoodCard::of(&files, posed(&content, &card))));
                (card, stood)
            });
            Some(StoodIn {
                load,
                cards: stands.collect(),
            })
        });
        if let Some(made) = made
            && (made.load != self.stand.load
                || made.cards.len() != self.stand.cards.len()
                || made
                    .cards
                    .keys()
                    .any(|card| !self.stand.cards.contains_key(card)))
        {
            self.stand = Arc::new(made.clone());
        }
    }

    fn get(&self, card: &Pictured) -> Option<&Arc<StoodCard>> {
        self.stand.cards.get(card)
    }
}

impl StoodCard {
    fn of(files: &ProjectFiles, posed: Vec<Posed>) -> StoodCard {
        let stamps = posed.iter().map(|posed| {
            let model = match &posed.model {
                PosedModel::Prop { model, .. } => stamp_of_file(files, model).unwrap_or_default(),
                PosedModel::Built(shape) => format!("{:?}", shape.key),
            };
            format!("{model} {:?}\n", posed.place)
        });
        StoodCard {
            stamp: stamps.collect(),
            posed,
        }
    }
}

/// What a thumbnail is of.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
enum Pictured {
    Prop(String),
    /// The group or the building a card lays.
    Card(Armed),
}

/// What stands in a thumbnail, and the box it fills there.
struct Posed {
    model: PosedModel,
    place: Transform,
    bounds: (Vec3, Vec3),
}

enum PosedModel {
    Prop { prop: PropId, model: String },
    Built(Arc<BuiltShape>),
}

/// What every thumbnail is drawn on, set up once for the look it lights props in: the sun, the
/// air and a camera drawing into one picture, the camera at work only while a thumbnail is drawn.
/// Set up anew for each thumbnail, the renderer made the air and the view over again every time,
/// a frame's worth of work each.
struct Stage {
    look: Look,
    root: Entity,
    camera: Entity,
    target: Handle<Image>,
}

struct Ready {
    stamp: String,
    texture: egui::TextureId,
    image: Handle<Image>,
}

struct Drawing {
    of: Pictured,
    stamp: String,
    /// What the models stand under.
    shown: Entity,
    props: Vec<PropId>,
    models: Vec<Entity>,
    built: Vec<Entity>,
    /// The frame the renderer had drawn when the models stood loaded whole.
    stood: Option<u64>,
    readback: Option<Entity>,
}

impl PropThumbnails {
    /// The thumbnail of the prop at `prop`, drawn before long when it has none yet, for as long
    /// as it is asked for.
    pub fn thumbnail(&mut self, prop: &str) -> Option<egui::TextureId> {
        self.of(Pictured::Prop(prop.to_owned()))
    }

    /// The thumbnail of the group or the building `card` lays, as `thumbnail` gives a prop's. A
    /// group of neither props nor buildings never gets one.
    pub fn of_card(&mut self, card: &Armed) -> Option<egui::TextureId> {
        self.of(Pictured::Card(card.clone()))
    }

    /// Whether one is being drawn or waits to be.
    pub fn at_work(&self) -> bool {
        self.drawing.is_some() || !self.asked.is_empty()
    }

    fn of(&mut self, of: Pictured) -> Option<egui::TextureId> {
        if let Some(ready) = self.ready.get(&of) {
            return Some(ready.texture);
        }
        let known = self.failed.contains_key(&of)
            || self.asked.contains(&of)
            || (self.drawing.as_ref()).is_some_and(|drawing| drawing.of == of);
        if !known {
            self.asked.push(of);
        }
        None
    }

    /// Every card that has a thumbnail or is to have one.
    fn cards(&self) -> HashSet<Pictured> {
        let kept = self.ready.keys().chain(self.failed.keys());
        let drawing = self.drawing.iter().map(|drawing| &drawing.of);
        let all = kept.chain(&self.asked).chain(drawing);
        all.filter(|of| matches!(of, Pictured::Card(_)))
            .cloned()
            .collect()
    }

    /// Forgets every thumbnail whose stamp changed, so it is drawn again when asked for.
    fn forget_stale(&mut self, project: &Project, content: &Content) -> Vec<Handle<Image>> {
        let Self {
            ready,
            failed,
            cards,
            ..
        } = self;
        let stands = |of: &Pictured, stamp: &str| {
            stamp_of(project, content, cards, of).is_none_or(|now| now == stamp)
        };
        failed.retain(|of, stamp| stands(of, stamp));
        ready
            .extract_if(|of, ready| !stands(of, &ready.stamp))
            .map(|(_, ready)| ready.image)
            .collect()
    }
}

/// What the thumbnail of `of` is made from: the hash of a prop's model, or how all a card lays
/// stands and the hashes of it, none until that is worked out.
fn stamp_of<'c>(
    project: &Project,
    content: &Content,
    cards: &'c StoodCards,
    of: &Pictured,
) -> Option<Cow<'c, str>> {
    match of {
        Pictured::Prop(path) => {
            let model = (content.by_path::<PropDef>(path))
                .and_then(|prop| Some(prop.get(content).model.as_ref()?.path()));
            let stamp = model.and_then(|model| stamp_of_file(project.content_files(), &model));
            Some(Cow::Owned(stamp.unwrap_or_default()))
        }
        Pictured::Card(_) => Some(Cow::Borrowed(&cards.get(of)?.stamp)),
    }
}

fn stamp_of_file(files: &ProjectFiles, file: &str) -> Option<String> {
    files.stamp_of(file).map(|stamp| stamp.to_string())
}

/// What stands in the thumbnail of `of`.
fn posed(content: &Content, of: &Pictured) -> Vec<Posed> {
    match of {
        Pictured::Prop(path) => (content.by_path::<PropDef>(path))
            .and_then(|prop| Posed::of(content, prop, Transform::IDENTITY))
            .into_iter()
            .collect(),
        Pictured::Card(card) => stood(content, card),
    }
}

/// The props and the buildings `card` lays, each as it stands on flat ground.
fn stood(content: &Content, card: &Armed) -> Vec<Posed> {
    let bounds = engine::core::math::Rect::zero();
    let mut pieces: Vec<BuiltPiece> = Vec::new();
    let mut placed: Vec<PropPlacement> = Vec::new();
    let laid = group::flatten(content, &laid_by(content, card), bounds, &mut Vec::new());
    for laid in &laid.modules {
        match &laid.module {
            LaidModule::Prop(prop) => placed.push(prop.clone()),
            LaidModule::Object(object) => placed.extend(object.look.map(|prop| PropPlacement {
                prop,
                at: object.shape.center(),
                yaw: object.yaw,
                scale: object.scale,
                rise: object.rise,
            })),
            LaidModule::Building(building) => {
                let foot = building.base.unwrap_or(Meters(0.0));
                let stands = building.stand(content, foot, None, |_| Meters(0.0));
                pieces.extend(stands.pieces);
                placed.extend(stands.openings.into_iter().map(|opening| opening.placed));
                placed.extend(stands.lengths.into_iter().map(|(_, length)| length));
            }
            _ => {}
        }
    }
    let at = pieces.first().map(|piece| piece.at);
    let Some(first) = at.or(placed.first().map(|prop| prop.at)) else {
        return Vec::new();
    };
    let place = |at: Pos<Meters>, up: Meters, yaw: Degrees, scale: f32| Transform {
        translation: Vec3::new(
            (at.x - first.x) as f32,
            up.0 as f32,
            (at.y - first.y) as f32,
        ),
        rotation: Quat::from_rotation_y(-yaw.radians().0),
        scale: Vec3::splat(scale),
    };
    let built = pieces.into_iter().map(|piece| {
        let stands = place(piece.at, piece.foot, piece.yaw, 1.0);
        Posed {
            bounds: boxed((piece.shape.low, piece.shape.high), stands),
            model: PosedModel::Built(piece.shape),
            place: stands,
        }
    });
    let props = placed.iter().filter_map(|prop| {
        Posed::of(
            content,
            prop.prop,
            place(prop.at, prop.rise, prop.yaw, prop.scale),
        )
    });
    built.chain(props).collect()
}

/// What `card` lays: what its group holds, or a house of its building's kind.
fn laid_by(content: &Content, card: &Armed) -> Vec<SceneNode> {
    let kind = match card {
        Armed::File(path) => content.by_path::<BuildingDef>(path),
        _ => None,
    };
    match kind {
        Some(kind) => {
            let house = AreaModule::Building(lay::sample_house(kind));
            vec![SceneNode::module(house)]
        }
        None => catalogue::held_in(content, card),
    }
}

impl Posed {
    /// `prop` at `place`, none for one without a model.
    fn of(content: &Content, prop: PropId, place: Transform) -> Option<Posed> {
        let path = prop.get(content).model.as_ref()?.path();
        let model = content.model(&path);
        let bounds = model.map_or(UNKNOWN_BOUNDS, |info| (info.bounds.min, info.bounds.max));
        Some(Posed {
            model: PosedModel::Prop { prop, model: path },
            place,
            bounds: boxed(bounds, place),
        })
    }
}

/// The box round the box from `min` to `max` once it stands at `place`.
fn boxed((min, max): (Vec3, Vec3), place: Transform) -> (Vec3, Vec3) {
    let corners = [min.x, max.x].into_iter().flat_map(|x| {
        [min.y, max.y]
            .into_iter()
            .flat_map(move |y| [min.z, max.z].map(|z| Vec3::new(x, y, z)))
    });
    corners.map(|corner| place.transform_point(corner)).fold(
        (Vec3::INFINITY, Vec3::NEG_INFINITY),
        |(low, high), corner| (low.min(corner), high.max(corner)),
    )
}

/// The box of a model nothing is known of yet.
const UNKNOWN_BOUNDS: (Vec3, Vec3) = (Vec3::new(-0.6, 0.0, -0.6), Vec3::new(0.6, 1.0, 0.6));

/// Draws the next thumbnail asked for, one at a time, and takes finished ones.
pub fn sync(editor: &mut Editor, world: &mut World) {
    let Some(project) = editor.project.as_ref() else {
        return;
    };
    let Some(content) = project.content.clone() else {
        return;
    };
    let thumbnails = &mut editor.form.thumbnails.renders.props;
    let cards = thumbnails.cards();
    (thumbnails.cards).follow(&editor.work, (project, &content), cards);
    let asked = std::mem::take(&mut thumbnails.asked);
    for image in thumbnails.forget_stale(project, &content) {
        world
            .resource_mut::<EguiUserTextures>()
            .remove_image(&image);
    }
    let PropThumbnails { drawing, cards, .. } = thumbnails;
    let outdated = drawing.take_if(|drawing| !drawing.shows_what_stands(project, &content, cards));
    if let (Some(drawing), Some(stage)) = (outdated, &thumbnails.stage) {
        drawing.put_away(world, stage);
    }
    if let (Some(drawing), Some(stage)) = (&mut thumbnails.drawing, &thumbnails.stage) {
        let states: Vec<Option<RecursiveDependencyLoadState>> = drawing
            .models
            .iter()
            .map(|model| {
                let root = world.get::<WorldAssetRoot>(*model)?;
                let assets = world.resource::<AssetServer>();
                assets.get_recursive_dependency_load_state(root.0.id())
            })
            .collect();
        if (states.iter().flatten()).any(RecursiveDependencyLoadState::is_failed) {
            let drawing = thumbnails.drawing.take().expect("a thumbnail being drawn");
            stage.put_away(world, drawing.shown);
            thumbnails.failed.insert(drawing.of, drawing.stamp);
            return;
        }
        let stand = drawing.models.iter().zip(&states).all(|(model, state)| {
            state
                .as_ref()
                .is_some_and(RecursiveDependencyLoadState::is_loaded)
                && world
                    .get::<Children>(*model)
                    .is_some_and(|children| !children.is_empty())
        }) && (drawing.built.iter())
            .all(|built| world.get::<BuiltShown>(*built).is_some());
        let drawn = stand
            && world
                .get_resource::<RenderProgress>()
                .is_some_and(|progress| progress.drawn_since(&mut drawing.stood));
        if drawn && drawing.readback.is_none() {
            drawing.readback = Some(
                world
                    .spawn(ReadbackOnce::texture(stage.target.clone()))
                    .id(),
            );
        }
        let read = drawing
            .readback
            .and_then(|readback| super::taken(world, readback));
        let blank = read
            .as_ref()
            .is_some_and(|pixels| pixels.as_chunks::<4>().0.iter().all(|pixel| pixel[3] == 0));
        if blank {
            drawing.readback = None;
        } else if let Some(pixels) = read {
            let drawing = thumbnails.drawing.take().expect("a thumbnail being drawn");
            stage.put_away(world, drawing.shown);
            let (texture, image) = super::keep(world, pixels, SIZE);
            thumbnails.ready.insert(
                drawing.of,
                Ready {
                    stamp: drawing.stamp,
                    texture,
                    image,
                },
            );
        }
        return;
    }
    for of in asked {
        let stood = match &of {
            Pictured::Prop(_) => {
                let posed = posed(&content, &of);
                Some(Arc::new(StoodCard {
                    stamp: stamp_of(project, &content, &thumbnails.cards, &of)
                        .unwrap_or_default()
                        .into_owned(),
                    posed,
                }))
            }
            Pictured::Card(_) => thumbnails.cards.get(&of).cloned(),
        };
        let Some(stood) = stood else {
            continue;
        };
        let (stamp, posed) = (stood.stamp.clone(), &stood.posed);
        let Some((low, high)) =
            (posed.iter().map(|posed| posed.bounds)).reduce(|a, b| (a.0.min(b.0), a.1.max(b.1)))
        else {
            thumbnails.failed.insert(of, stamp);
            continue;
        };
        let center = (low + high) / 2.0;
        let radius = ((high - low).length() / 2.0).max(0.2);
        let largest = (posed.iter())
            .map(|posed| (posed.bounds.1 - posed.bounds.0).length() / 2.0)
            .fold(0.0, f32::max);
        if largest / radius * (SIZE as f32) < LEAST_SEEN {
            thumbnails.failed.insert(of, stamp);
            continue;
        }
        let look = *world.resource::<Look>();
        if thumbnails
            .stage
            .as_ref()
            .is_none_or(|stage| stage.look != look)
        {
            if let Some(stage) = thumbnails.stage.take() {
                world.despawn(stage.root);
                world.despawn(stage.camera);
            }
            thumbnails.stage = Some(Stage::set_up(world, look));
        }
        let stage = thumbnails.stage.as_ref().expect("the stage just set up");
        let shown = world
            .spawn((
                Transform::default(),
                Visibility::default(),
                bevy::app::Propagate(RenderLayers::from_layers(&[LAYER])),
            ))
            .id();
        let (mut props, mut models, mut built) = (Vec::new(), Vec::new(), Vec::new());
        for posed in posed {
            let mut stands = world.spawn((posed.place, ChildOf(shown)));
            match &posed.model {
                PosedModel::Prop { prop, .. } => {
                    props.push(*prop);
                    models.push(stands.insert(ShowsProp(*prop)).id());
                }
                PosedModel::Built(shape) => {
                    built.push(stands.insert(ShowsBuilt(shape.clone())).id());
                }
            }
        }
        let distance = radius / (LENS.radians().0 / 2.0).sin() * 1.1;
        let (sin_p, cos_p) = PITCH.radians().0.sin_cos();
        let back = Vec3::new(0.0, distance * sin_p, distance * cos_p);
        let eye = center + Quat::from_rotation_y(YAW.radians().0) * back;
        stage.aim(world, eye, center);
        thumbnails.drawing = Some(Drawing {
            of,
            stamp,
            shown,
            props,
            models,
            built,
            stood: None,
            readback: None,
        });
        break;
    }
}

impl Drawing {
    /// Whether all it shows is still in the game, as it stood when the thumbnail was begun.
    fn shows_what_stands(&self, project: &Project, content: &Content, cards: &StoodCards) -> bool {
        let props = content.table::<PropDef>();
        self.props.iter().all(|prop| props.get(*prop).is_some())
            && stamp_of(project, content, cards, &self.of).is_none_or(|now| now == self.stamp)
    }

    fn put_away(self, world: &mut World, stage: &Stage) {
        stage.put_away(world, self.shown);
        if let Some(readback) = self.readback
            && super::taken(world, readback).is_none()
        {
            world.despawn(readback);
        }
    }
}

impl Stage {
    fn set_up(world: &mut World, look: Look) -> Stage {
        let target = {
            let mut image =
                Image::new_target_texture(SIZE, SIZE, TextureFormat::Rgba8UnormSrgb, None);
            image.texture_descriptor.usage |= TextureUsages::COPY_SRC;
            world.resource_mut::<Assets<Image>>().add(image)
        };
        let layers = RenderLayers::from_layers(&[LAYER]);
        let root = world
            .spawn((Transform::default(), bevy::app::Propagate(layers.clone())))
            .id();
        world.spawn((
            lights::sun(Color::WHITE, look.light.sun_lux, SUN_ELEVATION, SUN_AZIMUTH),
            layers.clone(),
            ChildOf(root),
        ));
        let atmosphere = sky::atmosphere(
            &mut world.resource_mut::<Assets<ScatteringMedium>>(),
            Sky::Air,
            DRY_AIR,
            &look.sky,
        );
        world.spawn((atmosphere, layers.clone(), ChildOf(root)));
        let camera = world
            .spawn((
                Camera3d::default(),
                Camera {
                    order: -100,
                    clear_color: ClearColorConfig::Custom(Color::NONE),
                    is_active: false,
                    ..default()
                },
                RenderTarget::Image(target.clone().into()),
                world_camera::lens(LENS, SIZE, SIZE),
                world_camera::picture(look.picture),
                AmbientLight {
                    color: Color::WHITE,
                    brightness: look.light.ambient_nits,
                    ..default()
                },
                layers,
            ))
            .id();
        Stage {
            look,
            root,
            camera,
            target,
        }
    }

    /// Sets the camera to work, looking from `eye` at `center`, with nothing of the thumbnail
    /// drawn before it in its picture's smoothing.
    fn aim(&self, world: &mut World, eye: Vec3, center: Vec3) {
        let mut camera = world.entity_mut(self.camera);
        camera.insert((
            Transform::from_translation(eye).looking_at(center, Vec3::Y),
            world_camera::CameraFocus(center),
        ));
        if let Some(mut camera) = camera.get_mut::<Camera>() {
            camera.is_active = true;
        }
        if let Some(mut smoothing) = camera.get_mut::<TemporalAntiAliasing>() {
            smoothing.reset = true;
        }
    }

    /// Takes `shown` off the stage, and the camera off work until the next thumbnail.
    fn put_away(&self, world: &mut World, shown: Entity) {
        world.despawn(shown);
        if let Some(mut camera) = world.get_mut::<Camera>(self.camera) {
            camera.is_active = false;
        }
    }
}
