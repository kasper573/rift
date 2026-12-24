//! A rendered thumbnail of every prop, for the palette, the prop picker and the row previews, and
//! of the props a group stands together: the models alone under a fixed day light from a fixed
//! camera, drawn once by the game's renderer, read back and kept as a texture until a model or how
//! it stands changes. The editor's alone: the game never draws one.

use std::collections::HashMap;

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
use engine::core::content::media::GltfInfos;
use engine::core::render::Look;
use engine::core::render::camera::{self as world_camera};
use engine::core::render::world::sky::{self, Sky};
use engine::core::render::world::{RenderProgress, lights};
use engine::core::units::Degrees;
use engine::systems::area::LaidModule;
use engine::systems::area::group::{self, Flattened, FlattenedOnto};
use engine::systems::area::prop::{PropDef, PropId, PropPlacement};
use engine::systems::area::scenery::ShowsProp;
use ui::egui;

use crate::app::Editor;
use crate::project::Project;
use crate::views::area::camera::LENS;
use crate::views::area::catalogue;
use crate::views::area::kinds::Armed;

pub const SIZE: u32 = 128;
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
    /// The stamp of each group, with the load of the game it was worked out from.
    groups: HashMap<Pictured, (u64, String)>,
}

/// What a thumbnail is of.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
enum Pictured {
    Prop(String),
    /// The props of the group a card lays.
    Group(Armed),
}

/// A prop as it stands in a thumbnail, and the box its model fills there.
struct Posed {
    prop: PropId,
    place: Transform,
    bounds: (Vec3, Vec3),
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
    models: Vec<Entity>,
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

    /// The thumbnail of the props of the group `card` lays, as `thumbnail` gives a prop's. A group without props never gets one, nor one with a building, which would be missing
    /// from it.
    pub fn of_group(&mut self, card: &Armed) -> Option<egui::TextureId> {
        self.of(Pictured::Group(card.clone()))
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

    /// Forgets every thumbnail whose stamp changed, so it is drawn again when asked for.
    fn forget_stale(&mut self, project: &Project, content: &Content) -> Vec<Handle<Image>> {
        let Self {
            ready,
            failed,
            groups,
            ..
        } = self;
        let mut stands =
            |of: &Pictured, stamp: &str| stamp_of(project, content, groups, of) == stamp;
        failed.retain(|of, stamp| stands(of, stamp));
        ready
            .extract_if(|of, ready| !stands(of, &ready.stamp))
            .map(|(_, ready)| ready.image)
            .collect()
    }
}

/// What the thumbnail of `of` is made from: the hash of a prop's model, or how the props of a
/// group stand and the hashes of theirs, worked out again once the game is loaded anew.
fn stamp_of(
    project: &Project,
    content: &Content,
    groups: &mut HashMap<Pictured, (u64, String)>,
    of: &Pictured,
) -> String {
    match of {
        Pictured::Prop(path) => (content.by_path::<PropDef>(path))
            .and_then(|prop| model_hash(project, content, prop))
            .unwrap_or_default(),
        Pictured::Group(card) => {
            if let Some((at, stamp)) = groups.get(of)
                && *at == project.generation
            {
                return stamp.clone();
            }
            let stamp: String = (grouped(content, card).iter())
                .map(|posed| {
                    let model = model_hash(project, content, posed.prop).unwrap_or_default();
                    format!("{model} {:?}\n", posed.place)
                })
                .collect();
            groups.insert(of.clone(), (project.generation, stamp.clone()));
            stamp
        }
    }
}

fn model_hash(project: &Project, content: &Content, prop: PropId) -> Option<String> {
    let model = prop.get(content).model.as_ref()?.path();
    project
        .files
        .stamp_of(&model)
        .map(|stamp| stamp.to_string())
}

/// What stands in the thumbnail of `of`.
fn posed(content: &Content, of: &Pictured) -> Vec<Posed> {
    match of {
        Pictured::Prop(path) => (content.by_path::<PropDef>(path))
            .and_then(|prop| Posed::of(content, prop, Transform::IDENTITY))
            .into_iter()
            .collect(),
        Pictured::Group(card) => grouped(content, card),
    }
}

/// The props of the group `card` lays, each as it stands on flat ground.
fn grouped(content: &Content, card: &Armed) -> Vec<Posed> {
    let onto = FlattenedOnto {
        bounds: engine::core::math::Rect::zero(),
        terrains: None,
    };
    let held = catalogue::held_in(content, card);
    let laid = group::flatten(content, &held, onto, &mut Vec::new()).modules;
    let is_building = |placed: &Flattened| matches!(placed.module, LaidModule::Building(_));
    if laid.iter().any(is_building) {
        return Vec::new();
    }
    let placed: Vec<PropPlacement> = laid
        .iter()
        .filter_map(|placed| match &placed.module {
            LaidModule::Prop(prop) => Some(prop.clone()),
            LaidModule::Object(object) => Some(PropPlacement {
                prop: object.look?,
                at: object.shape.center(),
                yaw: object.yaw,
                scale: object.scale,
                rise: object.rise,
            }),
            _ => None,
        })
        .collect();
    let Some(first) = placed.first().map(|prop| prop.at) else {
        return Vec::new();
    };
    placed
        .iter()
        .filter_map(|prop| {
            let place = Transform {
                translation: Vec3::new(
                    (prop.at.x - first.x) as f32,
                    prop.rise.0 as f32,
                    (prop.at.y - first.y) as f32,
                ),
                rotation: Quat::from_rotation_y(-prop.yaw.radians().0),
                scale: Vec3::splat(prop.scale),
            };
            Posed::of(content, prop.prop, place)
        })
        .collect()
}

impl Posed {
    /// `prop` at `place`, none for one without a model.
    fn of(content: &Content, prop: PropId, place: Transform) -> Option<Posed> {
        let path = prop.get(content).model.as_ref()?.path();
        let model = content.built::<GltfInfos>().0.get(&path);
        let (min, max) = model.map_or(UNKNOWN_BOUNDS, |info| (info.bounds.min, info.bounds.max));
        let corners = [min.x, max.x].into_iter().flat_map(|x| {
            [min.y, max.y]
                .into_iter()
                .flat_map(move |y| [min.z, max.z].map(|z| Vec3::new(x, y, z)))
        });
        let bounds = corners.map(|corner| place.transform_point(corner)).fold(
            (Vec3::INFINITY, Vec3::NEG_INFINITY),
            |(low, high), corner| (low.min(corner), high.max(corner)),
        );
        Some(Posed {
            prop,
            place,
            bounds,
        })
    }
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
    let thumbnails = &mut editor.form.renders.props;
    let asked = std::mem::take(&mut thumbnails.asked);
    for image in thumbnails.forget_stale(project, &content) {
        world
            .resource_mut::<EguiUserTextures>()
            .remove_image(&image);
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
        });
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
        let stamp = stamp_of(project, &content, &mut thumbnails.groups, &of);
        let posed = posed(&content, &of);
        let Some((low, high)) =
            (posed.iter().map(|posed| posed.bounds)).reduce(|a, b| (a.0.min(b.0), a.1.max(b.1)))
        else {
            thumbnails.failed.insert(of, stamp);
            continue;
        };
        let center = (low + high) / 2.0;
        let radius = ((high - low).length() / 2.0).max(0.2);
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
        let models = posed
            .iter()
            .map(|posed| {
                world
                    .spawn((ShowsProp(posed.prop), posed.place, ChildOf(shown)))
                    .id()
            })
            .collect();
        let distance = radius / (LENS.radians().0 / 2.0).sin() * 1.1;
        let (sin_p, cos_p) = PITCH.radians().0.sin_cos();
        let back = Vec3::new(0.0, distance * sin_p, distance * cos_p);
        let eye = center + Quat::from_rotation_y(YAW.radians().0) * back;
        stage.aim(world, eye, center);
        thumbnails.drawing = Some(Drawing {
            of,
            stamp,
            shown,
            models,
            stood: None,
            readback: None,
        });
        break;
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
