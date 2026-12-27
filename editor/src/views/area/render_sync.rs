//! How a viewport tells the world it draws what the edited scene holds: the scene standing as a
//! picture of it shows, the sight it is seen from and the weather it is lit under, the ground as
//! a brush stroke shapes it, the modules outlined, and what module the world shows under the
//! pointer.

use std::sync::Arc;

use bevy::camera::visibility::RenderLayers;
use bevy::prelude::*;
use engine::core::content::Content;
use engine::core::math::Pos;
use engine::core::render::RenderOrigin;
use engine::core::render::world::gpu::pick::{self, Outline, Picking};
use engine::core::render::world::sky::Daylight;
use engine::core::units::Meters;
use engine::systems::area::rain::{self, FallShells, RainedRound};
use engine::systems::area::scenery::{
    self, IndoorLight, Restood, Scenery, ShapedGround, Sight, UnreadGround,
};
use engine::systems::area::{Area, Weather};

use super::overlays::OutlineSet;
use super::viewport::Request;

/// What the world showed at a pixel of the picture: the module standing what it showed there, by
/// where the module was written, none where it showed nothing a module stands.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StagePick {
    pub at: UVec2,
    pub origin: Option<String>,
}

/// The scene standing in the world as the picture of it shows. A new picture stands in place of
/// the last, standing anew only what it changed; one only standing anew takes in stands unseen
/// beside the last until it shows all the view does, so the view never shows a scene half stood.
/// Props are outlined and picked by what the GPU shows of them through the viewport's camera, the
/// rest of the outlines laid as lines over the ground.
pub struct StandingScene {
    root: Entity,
    layer: usize,
    camera: Entity,
    stood: Option<Stood>,
    /// What stands anew, unseen, in place of what stood until it shows what the view does.
    coming: Option<Stood>,
    /// For each set of outlines, the revision laid, and the thin and the bold lines' gizmos.
    lines: [Option<(u64, [Entity; 2])>; 2],
    /// For each set of outlines, the revision outlined on the GPU and that of the props standing
    /// then.
    outlined: [Option<(u64, u64)>; 2],
}

struct Stood {
    scenery: Scenery,
    area: Arc<Area>,
}

impl StandingScene {
    /// Stands everything under `root`, on the render layer `layer`, seen through `camera`.
    pub fn new(root: Entity, layer: usize, camera: Entity) -> StandingScene {
        StandingScene {
            root,
            layer,
            camera,
            stood: None,
            coming: None,
            lines: [None, None],
            outlined: [None, None],
        }
    }

    /// The area last stood.
    pub fn area(&self) -> Option<&Arc<Area>> {
        self.stood.as_ref().map(|stood| &stood.area)
    }

    /// Stands `area` as the scene now pictures it, in place of what stood for an earlier picture;
    /// whether it stands, which waits on what the two stand alike being worked out when what stood
    /// is kept, and when it stands anew on its shaders and on its showing what the view does.
    pub fn stand(&mut self, world: &mut World, area: &Arc<Area>, content: &Content) -> bool {
        if let Some(coming) = self.coming.take() {
            if !Arc::ptr_eq(&coming.area, area) {
                scenery::despawn(world, coming.scenery);
            } else if scenery::shows_view(world, coming.scenery) {
                world
                    .entity_mut(coming.scenery.root)
                    .insert(Visibility::Inherited);
                if let Some(old) = self.stood.replace(coming) {
                    scenery::despawn(world, old.scenery);
                }
                self.outlined = [None, None];
                return true;
            } else {
                self.coming = Some(coming);
                return false;
            }
        }
        if self
            .stood
            .as_ref()
            .is_some_and(|stood| Arc::ptr_eq(&stood.area, area))
        {
            return true;
        }
        if let Some(stood) = self.stood.as_mut() {
            match scenery::restand(world, &mut stood.scenery, content, area) {
                Restood::Stood => {
                    stood.area = area.clone();
                    self.outlined = [None, None];
                    return true;
                }
                Restood::Standing => return false,
                Restood::Anew => {}
            }
        }
        if !scenery::shaders_ready(world, content, area) {
            return false;
        }
        let scenery = scenery::spawn(
            world,
            content,
            area,
            RenderLayers::from_layers(&[self.layer]),
        );
        world.entity_mut(scenery.root).insert(ChildOf(self.root));
        let anew = Stood {
            scenery,
            area: area.clone(),
        };
        if self.stood.is_some() {
            world.entity_mut(scenery.root).insert(Visibility::Hidden);
            self.coming = Some(anew);
            return false;
        }
        self.outlined = [None, None];
        self.stood = Some(anew);
        true
    }

    /// What stands, shown or coming.
    fn standing(&self) -> impl Iterator<Item = &Stood> {
        self.stood.iter().chain(&self.coming)
    }

    /// Lights what stands as `request` asks in `daylight`, as seen by `camera` where it stands
    /// this frame, as the game lights what its camera sees every frame: the air, the fog and the
    /// light round the eye follow the eye wherever the camera goes, and inside a building the
    /// light is the one its kind names.
    pub fn light(&self, world: &mut World, request: &Request, daylight: Daylight, camera: Entity) {
        let weather = &request.weather;
        world.insert_resource(IndoorLight::default().nearer(request.indoors, 1.0));
        for stood in self.standing() {
            scenery::light(
                world,
                &stood.area,
                (weather, &weather.cloud_cover()),
                weather.wind,
                daylight,
                stood.scenery,
                camera,
            );
        }
        // The world has one, and what is lit next is another view.
        world.remove_resource::<IndoorLight>();
    }

    /// Lets the rain and the snow of what stands fall round `subject`, where the view looks, under
    /// `weather`, as the game lets its own fall every frame, over ground that lies as a rain
    /// `left_by` hard left it: how brightly lightning lights the world this moment.
    pub fn rain(
        &self,
        world: &mut World,
        weather: &Weather,
        left_by: f32,
        subject: Pos<Meters>,
        camera: Entity,
    ) -> f32 {
        let Some(stood) = &self.stood else {
            return 0.0;
        };
        let round = RainedRound {
            subject,
            shown: None,
            left_by: Some(left_by),
        };
        let shells = FallShells {
            rain: stood.scenery.rain,
            snow: stood.scenery.snow,
        };
        rain::fall(world, &stood.area, weather, round, shells, camera)
    }

    /// Reaches the sun's shadows as far as `camera` sees the ground.
    pub fn shade(&self, world: &mut World, camera: Entity) {
        for stood in self.standing() {
            scenery::reach_shadows(world, stood.scenery, camera);
        }
    }

    /// Whether what stands shows all the view it is seen through does, drawn since.
    pub fn shows(&self, world: &World) -> bool {
        self.stood
            .as_ref()
            .is_some_and(|stood| scenery::shows_view(world, stood.scenery))
    }

    /// Stands what stands for `sight`.
    pub fn see(&mut self, world: &mut World, sight: Sight) {
        for stood in self.standing() {
            scenery::view_from(world, stood.scenery, sight);
        }
    }

    /// Keeps what stands while no view shows it.
    pub fn unsee(&self, world: &mut World) {
        for stood in self.standing() {
            scenery::unseen(world, stood.scenery);
        }
    }

    /// Draws `outlines` as the set `set`, in place of what it drew as that set before.
    pub fn outline(&mut self, world: &mut World, set: usize, outlines: &OutlineSet) {
        let standing = self
            .stood
            .as_ref()
            .and_then(|stood| scenery::props_revision(world, stood.scenery));
        let wanted = (outlines.revision, standing.unwrap_or_default());
        if self.outlined[set] != Some(wanted) {
            self.outlined[set] = Some(wanted);
            let instances: Arc<[(Entity, u32)]> = match &self.stood {
                Some(stood) if !outlines.standing.is_empty() => {
                    scenery::instances_of(world, stood.scenery, |origin| {
                        outlines.standing.contains(origin)
                    })
                    .into_iter()
                    .map(|instance| (stood.scenery.root, instance))
                    .collect()
                }
                _ => Arc::new([]),
            };
            let [r, g, b, a] = outlines.color.to_srgba_unmultiplied();
            if let Some(mut picking) = world.get_mut::<Picking>(self.camera) {
                picking.outlines[set] = Outline {
                    color: Color::srgba_u8(r, g, b, a).to_linear(),
                    instances,
                };
            }
        }
        self.lay_lines(world, set, outlines);
    }

    /// Points at the pixel `pointer` of the picture, none while the pointer is off it: what the
    /// world last found under where it pointed, which follows a frame or two behind.
    pub fn pick(&mut self, world: &mut World, pointer: Option<UVec2>) -> Option<StagePick> {
        if let Some(mut picking) = world.get_mut::<Picking>(self.camera)
            && picking.pointer != pointer
        {
            picking.pointer = pointer;
        }
        let stood = self.stood.as_ref()?;
        let picked = pick::picked(world, self.camera)?;
        let origin = picked
            .hit
            .filter(|hit| hit.scenery == stood.scenery.root)
            .and_then(|hit| scenery::origin_of(world, stood.scenery, hit.instance));
        Some(StagePick {
            at: picked.at,
            origin,
        })
    }

    /// What must be read before `ground` is laid without a read on the frame.
    pub fn unread_ground(&self, world: &World, ground: ShapedGround) -> Vec<UnreadGround> {
        self.standing()
            .filter_map(|stood| scenery::unread_ground(world, stood.scenery, ground))
            .collect()
    }

    /// Lays the ground anew as `ground` shapes it, standing anew only what stands where it
    /// changed.
    pub fn lay_ground(&mut self, world: &mut World, ground: ShapedGround) {
        for stood in self.standing() {
            scenery::lay_ground(world, stood.scenery, ground);
        }
    }

    /// Takes everything it stood out of the world.
    pub fn despawn(&mut self, world: &mut World) {
        for stood in self.stood.take().into_iter().chain(self.coming.take()) {
            scenery::despawn(world, stood.scenery);
        }
        self.outlined = [None, None];
    }

    fn lay_lines(&mut self, world: &mut World, set: usize, lines: &OutlineSet) {
        if self.lines[set].is_some_and(|(revision, _)| revision == lines.revision) {
            return;
        }
        let origin = *world.resource::<RenderOrigin>();
        let mut drawn = [GizmoAsset::default(), GizmoAsset::default()];
        for line in lines.runs.iter() {
            let [r, g, b, a] = line.color.to_srgba_unmultiplied();
            drawn[usize::from(line.bold)].linestrip(
                line.points.iter().map(|at| origin.render_point(*at)),
                Color::srgba_u8(r, g, b, a),
            );
        }
        let handles = drawn.map(|asset| world.resource_mut::<Assets<GizmoAsset>>().add(asset));
        let root = self.root;
        let entities = match self.lines[set] {
            Some((_, entities)) => entities,
            None => [LINE_PIXELS, BOLD_LINE_PIXELS].map(|width| {
                world
                    .spawn((
                        Gizmo {
                            line_config: GizmoLineConfig { width, ..default() },
                            depth_bias: -1.0,
                            ..default()
                        },
                        ChildOf(root),
                    ))
                    .id()
            }),
        };
        for (entity, handle) in entities.into_iter().zip(handles) {
            if let Ok(mut laid) = world.get_entity_mut(entity) {
                laid.insert(Transform::IDENTITY);
                if let Some(mut gizmo) = laid.get_mut::<Gizmo>() {
                    gizmo.handle = handle;
                }
            }
        }
        self.lines[set] = Some((lines.revision, entities));
    }
}

/// How wide the outlines over the ground are drawn, and those of what is selected.
const LINE_PIXELS: f32 = 1.0;
const BOLD_LINE_PIXELS: f32 = 2.0;
