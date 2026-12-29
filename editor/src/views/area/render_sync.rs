//! How a viewport tells the world it draws what the edited scene holds: the scene standing as a
//! picture of it shows, the sight it is seen from and the weather it is lit under, the ground as
//! a brush stroke shapes it, the modules outlined, and what module the world shows under the
//! pointer.

use std::collections::HashSet;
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
    self, IndoorLight, Restood, Scenery, ShapedGround, Sight, UntoldGround,
};
use engine::systems::area::terrain::TerrainId;
use engine::systems::area::{Area, Weather};

use super::overlays::{GroundLines, OutlineSet};
use super::viewport::Request;
use crate::doc::{HeldNode, Unplaced};

/// What the world showed at a pixel of the picture: the module standing what it showed there, none
/// where it showed nothing a module stands.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StagePick<Node = HeldNode> {
    pub at: UVec2,
    pub node: Option<Node>,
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
    /// For each set of outlines, and then for the shapes of what is marked, the revision laid with the
    /// gizmos of its lines, those of each [`LineDrawn`](super::overlays::LineDrawn) together.
    lines: [Option<(u64, [Entity; 3])>; 3],
    /// For each set of outlines, the revision outlined on the GPU and that of the props standing
    /// then.
    outlined: [Option<(u64, u64)>; 2],
}

/// What came of asking a scene to stand a picture.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Stands {
    /// It stands what it stood.
    AsBefore,
    /// Another area stands than before.
    Another,
    /// What stood stands on, one stood anew coming to stand beside it.
    Coming,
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
            lines: [None; 3],
            outlined: [None, None],
        }
    }

    /// The area last stood.
    pub fn area(&self) -> Option<&Arc<Area>> {
        self.stood.as_ref().map(|stood| &stood.area)
    }

    /// Stands `area` as the scene now pictures it, in place of what stood for an earlier picture:
    /// what of it came to stand by now. What was set out to stand comes to, whatever is pictured
    /// since, so a picture between may stand first; one that takes in what stood waits on what the
    /// two stand alike being worked out, one stood anew on its showing what the view does.
    pub fn stand(&mut self, world: &mut World, area: &Arc<Area>, content: &Content) -> Stands {
        if let Some(coming) = self.coming.take() {
            if scenery::shows_view(world, coming.scenery) {
                world
                    .entity_mut(coming.scenery.root)
                    .insert(Visibility::Inherited);
                if let Some(old) = self.stood.replace(coming) {
                    scenery::despawn(world, old.scenery);
                }
                self.outlined = [None, None];
                return Stands::Another;
            }
            self.coming = Some(coming);
            return Stands::AsBefore;
        }
        if let Some(stood) = self.stood.as_mut() {
            match scenery::restand(world, &mut stood.scenery, content, area) {
                Restood::Stood | Restood::Between => {
                    let stands = scenery::standing_of(world, stood.scenery);
                    let Some(stands) = stands.filter(|area| !Arc::ptr_eq(area, &stood.area)) else {
                        return Stands::AsBefore;
                    };
                    stood.area = stands.clone();
                    self.outlined = [None, None];
                    return Stands::Another;
                }
                Restood::Standing => return Stands::AsBefore,
                Restood::Anew => {}
            }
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
            return Stands::Coming;
        }
        self.outlined = [None, None];
        self.stood = Some(anew);
        Stands::Another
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

    /// Draws nothing of what the nodes at the paths `nodes` stand, from this frame on, and all of
    /// any other: named for as long as what stands lacks an edit of theirs that is shown in its
    /// place.
    pub fn set_aside(&self, world: &mut World, nodes: &HashSet<String>) {
        for standing in [&self.stood, &self.coming].into_iter().flatten() {
            scenery::set_aside(world, standing.scenery, nodes);
        }
    }

    /// Draws `outlines` as the set `set`, in place of what it drew as that set before, round what
    /// stands of the nodes that `placed` finds: where the scene that stands has each, or that it isn't
    /// told yet of one.
    pub fn outline(
        &mut self,
        world: &mut World,
        set: usize,
        outlines: &OutlineSet,
        placed: impl Fn(&HeldNode) -> Result<String, Unplaced>,
    ) {
        let standing = self
            .stood
            .as_ref()
            .and_then(|stood| scenery::props_revision(world, stood.scenery));
        let wanted = (outlines.lines.revision, standing.unwrap_or_default());
        if self.outlined[set] != Some(wanted) {
            let places: Vec<_> = outlines.standing.iter().map(placed).collect();
            let told = !places.contains(&Err(Unplaced::Untold));
            self.outlined[set] = told.then_some(wanted);
            let outlined: HashSet<String> = places.into_iter().flatten().collect();
            let instances: Arc<[(Entity, u32)]> = match &self.stood {
                Some(stood) if !outlined.is_empty() => {
                    scenery::instances_of(world, stood.scenery, &outlined)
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
        self.lay_lines(world, set, &outlines.lines);
    }

    /// Draws `shapes`, those of the modules marked, in place of what it drew as them before.
    pub fn mark(&mut self, world: &mut World, shapes: &GroundLines) {
        self.lay_lines(world, self.outlined.len(), shapes);
    }

    /// Points at the pixel `pointer` of the picture, none while the pointer is off it: what the
    /// world last found under where it pointed, which follows a frame or two behind, by where the
    /// scene that stands has it.
    pub fn pick(&mut self, world: &mut World, pointer: Option<UVec2>) -> Option<StagePick<String>> {
        if let Some(mut picking) = world.get_mut::<Picking>(self.camera)
            && picking.pointer != pointer
        {
            picking.pointer = pointer;
        }
        let stood = self.stood.as_ref()?;
        let picked = pick::picked(world, self.camera)?;
        let node = picked
            .hit
            .filter(|hit| hit.scenery == stood.scenery.root)
            .and_then(|hit| scenery::origin_of(world, stood.scenery, hit.instance));
        Some(StagePick {
            at: picked.at,
            node,
        })
    }

    /// What must be told before `ground` is laid without comparing any on the frame.
    pub fn untold_ground(&self, world: &World, ground: ShapedGround) -> Vec<UntoldGround> {
        self.standing()
            .filter_map(|stood| scenery::untold_ground(world, stood.scenery, ground))
            .collect()
    }

    /// Readies the ground to be painted with `terrains`, read from `content`: whether all it draws
    /// them with is in hand.
    pub fn ready_looks(
        &self,
        world: &mut World,
        content: &Content,
        terrains: &[TerrainId],
    ) -> bool {
        let sceneries: Vec<_> = self.standing().map(|stood| stood.scenery).collect();
        let mut ready = true;
        for scenery in sceneries {
            ready &= scenery::ready_looks(world, scenery, content, terrains);
        }
        ready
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

    fn lay_lines(&mut self, world: &mut World, set: usize, lines: &GroundLines) {
        if self.lines[set].is_some_and(|(revision, _)| revision == lines.revision) {
            return;
        }
        let origin = *world.resource::<RenderOrigin>();
        let mut drawn = DRAWN.map(|_| GizmoAsset::default());
        for line in lines.runs.iter() {
            let [r, g, b, a] = line.color.to_srgba_unmultiplied();
            drawn[line.drawn as usize].linestrip(
                line.points.iter().map(|at| origin.render_point(*at)),
                Color::srgba_u8(r, g, b, a),
            );
        }
        let handles = drawn.map(|asset| world.resource_mut::<Assets<GizmoAsset>>().add(asset));
        let root = self.root;
        let entities = match self.lines[set] {
            Some((_, entities)) => entities,
            None => DRAWN.map(|(width, style)| {
                world
                    .spawn((
                        Gizmo {
                            line_config: GizmoLineConfig {
                                width,
                                style,
                                ..default()
                            },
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

/// How many pixels wide the lines of each [`LineDrawn`](super::overlays::LineDrawn) are, in its order,
/// and how they are drawn.
const DRAWN: [(f32, GizmoLineStyle); 3] = [
    (1.0, GizmoLineStyle::Solid),
    (2.0, GizmoLineStyle::Solid),
    (
        1.0,
        GizmoLineStyle::Dashed {
            gap_scale: 4.0,
            line_scale: 4.0,
        },
    ),
];
