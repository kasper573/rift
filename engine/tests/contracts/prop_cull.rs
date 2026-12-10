use std::collections::{HashMap, HashSet};

use bevy::camera::primitives::{Aabb, Frustum, Sphere};
use bevy::camera::{CameraProjection, OrthographicProjection, PerspectiveProjection};
use bevy::prelude::*;
use bevy::render::render_resource::PollType;
use bevy::render::render_resource::{
    BufferUsages, Extent3d, TexelCopyBufferLayout, TextureDescriptor, TextureDimension,
    TextureFormat, TextureUsages,
};
use bevy::render::renderer::{RenderDevice, RenderQueue};
use bevy::render::sync_world::MainEntity;
use bevy::render::view::RetainedViewEntity;
use bevy::shape::{HalfSpace, ViewFrustum};
use engine::core::ground::GroundSize;
use engine::core::math::{Pos, Rng};
use engine::core::render::camera::Lens;
use engine::core::render::world::gpu::arena::{
    ColorVariety, GpuChunk, InstanceArena, InstanceChange, InstanceRecord, LevelRange, ModelKey,
    ModelSize, PartRanges, PlacedModel,
};
use engine::core::render::world::gpu::cull::{
    BAND_PIXELS, CullKernel, CullReadback, CullView, DrawTable, DrawnProp, GpuDrawTable,
    IMPOSTOR_PIXELS, ListedInstance, MissingReadbacks, ViewCull, anchors_buffer, lit_frustum,
    read_missing, seen_chunks,
};
use engine::core::render::world::gpu::impostor::{AtlasKey, atlas_key};
use engine::core::render::world::gpu::slab::{SLABS, Slab};
use engine::core::render::world::lod::SPLIT_SHARE;
use engine::core::render::world::{RenderProgress, missing_drawn};
use engine::core::units::{Degrees, MeterSize, Meters};
use engine::systems::area::prop::{PropDef, PropId};
use engine::systems::area::scenery::tree::{self, SceneryNode, Thinning};
use engine::systems::area::{self, AreaDef};
use serde_json::json;
use testkit::{Game, Map, path};

const PROPS: u32 = 8;
/// The props past the last with a model, whose instances the arena holds but nothing draws.
const MODELLED: u32 = 6;
const CHUNKS: u32 = 48;
/// Room for every chunk's instances, at the most 300 each.
const ROOM: u32 = 16 * 1024;
const FIELD: f32 = 1600.0;
const PIXELS_AT_A_METER: f32 = 935.0;
const GRAIN_PIXELS: f32 = 2.0;
const FEWEST_PIXELS: f32 = 1.0;
const STRAY_PIXELS: f32 = 1.0;
const NEAR: f32 = 0.5;
/// How far a fade moves in the frame culled.
const STEP: f32 = 0.25;

/// The GPU draws a scenery's props as a reference culler on the CPU would: every instance whose
/// model's sphere reaches into the view's frustum, those smaller than the grain thinned by their
/// seeds and grown to make up for the rest, down to none of those under a pixel, each part at
/// the coarsest level straying by no more than a pixel, listed in that level's command once for
/// each part, and nothing of a prop whose model isn't on the GPU. An instance of a prop that
/// fades, whose box the way from the eye to the camera's subject passes through, is drawn a step
/// cleared; one whose box the eye stands in, which hides the whole picture, isn't drawn at all;
/// every other one whole. A view framing its subject whole clears everything in the way from its
/// eye to the subject's foot, middle or top, whether its prop fades or not, but what holds the
/// eye or the subject. All of it holds the frame after the same view took in the whole field.
#[test]
fn the_gpu_draws_each_prop_the_view_sees_at_the_level_its_size_asks_for() {
    let seed = testkit::drawn_seed();
    let mut rng = Rng::new(seed);
    let gpu = crate::gpu::exclusive();
    let (device, queue) = gpu.device();
    let models: Vec<PlacedModel> = (0..MODELLED).map(|_| model(&mut rng)).collect();
    let mut arena = InstanceArena::new(ROOM);
    let mut slab = Slab::new("instances", BufferUsages::STORAGE, &SLABS);
    let mut chunks = HashMap::new();
    let mut records = Vec::new();
    for chunk in 0..CHUNKS {
        let mut placed: Vec<InstanceRecord> = (0..rng.rand_range(0..300))
            .map(|_| instance(&mut rng, chunk))
            .collect();
        if chunk == 0 {
            placed.push(around_the_eye(&models));
        }
        let change = arena
            .insert(u64::from(chunk), &placed, model_id, (ORIGIN, true))
            .expect("room for the chunk");
        if let Some(InstanceChange::Placed {
            anchor,
            offset,
            bytes,
            instances,
            capacity,
            contents,
            ..
        }) = change
        {
            slab.fit(&device, &queue, capacity);
            slab.write(&queue, offset, &bytes);
            let first = (offset / InstanceRecord::BYTES) as usize;
            records.resize(records.len().max(first + placed.len()), None);
            for (at, record) in placed.iter().enumerate() {
                records[first + at] = Some(*record);
            }
            chunks.insert(
                u64::from(chunk),
                GpuChunk {
                    offset,
                    instances,
                    anchor,
                    contents,
                    shown: true,
                },
            );
        }
    }
    let table = DrawTable::of(chunks.values().flat_map(|chunk| {
        chunk
            .contents
            .props
            .iter()
            .filter(|(prop, _, _)| *prop < MODELLED)
            .map(|&(prop, _, instances)| {
                (
                    prop,
                    DrawnProp {
                        model: model_id(prop),
                        placed: &models[prop as usize],
                        instances,
                        dressed: true,
                        fades: fades(prop),
                        overhang: 0.0,
                        translucency: 0.0,
                        impostor: None,
                        variety: ColorVariety::default(),
                    },
                )
            })
    }));
    let kernel = CullKernel::new(&device);
    let gpu_table = GpuDrawTable::new(&device, &queue, table.clone()).expect("a table to draw");
    let field = Field {
        device: &device,
        queue: &queue,
        kernel: &kernel,
        gpu_table: &gpu_table,
        table: &table,
        models: &models,
        records: &records,
        chunks: &chunks,
        slab: &slab,
    };
    for clears in [Clears::Fading, Clears::Everything] {
        culls_as_the_reference(seed, clears, &field);
    }
}

/// What a view draws of a stretch of ground follows how far off it lies, whichever node of the
/// tree stands there: a coarse node and its four children, which a view may stand either of, show
/// it the same props of a forest's scatter and of its turf's stand, though the children hold
/// many more; a view farther off still shows fewer of them.
#[test]
fn a_node_and_its_four_children_show_a_view_that_may_stand_either_the_same_props() {
    const GROUND: GroundSize = GroundSize {
        width: 1024,
        height: 1024,
    };
    const MOST: u32 = 8;
    const PINE: f32 = 4.0;
    let content = Game::new()
        .prop("pine", json!({ "type": "none" }))
        .area(
            "forest",
            &Map::open(GROUND.width as usize, GROUND.height as usize),
            json!([{
                "type": "scatter",
                "props": [path("prop", "pine")],
                "region": { "x": 12.0, "y": 12.0, "w": 1000.0, "h": 1000.0 },
                "per_square_meter": 0.00049,
                "scale": { "min": 0.6, "max": 1.4 },
                "seed": 5,
            }]),
        )
        .edit("terrain", testkit::TURF, |turf| {
            turf["stands"] = json!([{
                "props": [{ "prop": path("prop", "pine") }],
                "per_square_meter": 0.05,
                "scale": { "min": 0.6, "max": 1.4 },
                "seed": 11,
                "apart": 0.8,
            }]);
        })
        .hero("forest", 1.0, 1.0)
        .load();
    let forest = area::load(
        &content,
        content
            .by_path::<AreaDef>(&path("area", "forest"))
            .expect("the forest loads"),
    );
    let ground = forest.size.bounds();
    let pine: PropId = content
        .by_path::<PropDef>(&path("prop", "pine"))
        .expect("the pine loads");
    let extents: bevy::platform::collections::HashMap<PropId, ModelSize> = [(
        pine,
        ModelSize {
            extent: Meters(f64::from(PINE)),
            tall: Meters(f64::from(PINE)),
            radius: Meters(f64::from(PINE) / 2.0),
        },
    )]
    .into_iter()
    .collect();
    let lens = Lens::new(1080.0, Degrees(60.0));
    let held = |node: SceneryNode| -> Vec<InstanceRecord> {
        tree::node_props(
            forest,
            &forest.sources_by_chunk,
            forest.laid(),
            (ground, node),
            &extents,
            Thinning::of(node.level, lens, MOST),
        )
        .into_iter()
        .map(|shown| InstanceRecord {
            position: [shown.placed.at.x as f32, 0.0, shown.placed.at.y as f32],
            yaw: 0.0,
            scale: shown.placed.scale,
            prop: 0,
            seed: shown.seed(),
            lean: [0.0, 0.0],
        })
        .collect()
    };
    let node = SceneryNode::within(ground, 3, ground)
        .next()
        .expect("a node over the forest");
    let side = SceneryNode::side(node.level) as f32;
    let middle = node.bounds(ground).center();
    let gpu = crate::gpu::exclusive();
    let (device, queue) = gpu.device();
    let coarse = held(node);
    let fine: Vec<InstanceRecord> = node.children().into_iter().flat_map(held).collect();
    assert!(
        fine.len() > 2 * coarse.len(),
        "the children hold many more props than their parent: {} against {}",
        fine.len(),
        coarse.len()
    );
    let mut shown_from = Vec::new();
    for share_of_side in [1.25, 2.0] {
        let eye = Vec3::new(
            middle.x as f32,
            share_of_side * side / SPLIT_SHARE as f32,
            middle.y as f32,
        );
        let drawn =
            |records: &[InstanceRecord]| drawn_by(&device, &queue, records, PINE, eye, MOST);
        let (from_coarse, from_fine) = (drawn(&coarse), drawn(&fine));
        assert_eq!(
            from_coarse, from_fine,
            "from {share_of_side} times as far off as a node as wide as the parent may stand, \
             the parent and its children show the view the same props"
        );
        assert!(
            !from_coarse.is_empty() && from_coarse.len() < coarse.len(),
            "the view shows some of the parent's props and leaves some out: {} of {}",
            from_coarse.len(),
            coarse.len()
        );
        shown_from.push(from_coarse.len());
    }
    assert!(
        shown_from[1] < shown_from[0],
        "a view farther off shows fewer: {shown_from:?}"
    );
}

/// What a view draws short, for want of a model or an impostor still on its way, is counted over
/// every scenery it shows: the count a client tells is the sum of each scenery's.
#[test]
fn a_view_counts_what_it_draws_short_over_every_scenery_it_shows() {
    let mut rng = Rng::new(testkit::drawn_seed());
    let gpu = crate::gpu::exclusive();
    let (device, queue) = gpu.device();
    let eye = Vec3::new(-FIELD * 7.0 / 16.0, 40.0, -FIELD * 7.0 / 16.0);
    let sceneries: Vec<ViewCull> = [120, 200]
        .map(|count| {
            let records: Vec<InstanceRecord> = (0..count)
                .map(|_| InstanceRecord {
                    prop: 0,
                    ..instance(&mut rng, 0)
                })
                .collect();
            culled_of(&device, &queue, &records, 2.0, eye, u32::MAX, false).0
        })
        .into();
    let each: Vec<u32> = sceneries
        .iter()
        .map(|culled| culled.read(&device, &queue).missing)
        .collect();
    assert!(
        each.iter().all(|&short| short > 0),
        "each scenery draws some of its props short: {each:?}"
    );
    let mut app = App::new();
    app.init_resource::<RenderProgress>()
        .init_resource::<MissingReadbacks>()
        .add_systems(Update, read_missing);
    let view = RetainedViewEntity::new(MainEntity::from(Entity::PLACEHOLDER), None, 0);
    let mut encoder = device.create_command_encoder(&default());
    let mut readbacks = app.world_mut().resource_mut::<MissingReadbacks>();
    for (index, culled) in (1..).zip(&sceneries) {
        let scenery = Entity::from_raw_u32(index).expect("an entity");
        readbacks.ask(&device, &mut encoder, view, scenery, culled);
    }
    queue.submit([encoder.finish()]);
    for _ in 0..4 {
        app.update();
        device
            .poll(PollType::wait_indefinitely())
            .expect("the device answers");
    }
    assert_eq!(
        missing_drawn(app.world()),
        each.iter().sum::<u32>(),
        "the view counts what it draws short over both its sceneries: {each:?}"
    );
}

/// Where the props of `records` a view from `eye` over all of them draws stand, to the
/// centimetre: each a box `extent` across, the view thinning them as a node holding `most`
/// props of a source keeps them.
fn drawn_by(
    device: &RenderDevice,
    queue: &RenderQueue,
    records: &[InstanceRecord],
    extent: f32,
    eye: Vec3,
    most: u32,
) -> HashSet<[i64; 2]> {
    let (culled, first) = culled_of(device, queue, records, extent, eye, most, true);
    let read = culled.read(device, queue);
    read.commands
        .iter()
        .flat_map(|region| &read.listed[region.start as usize..region.end as usize])
        .map(|listed| {
            let [x, _, z] = records[listed.record as usize - first].position;
            [(x * 100.0).round() as i64, (z * 100.0).round() as i64]
        })
        .collect()
}

/// The cull of `records` in a view from `eye` over all of them, as [`drawn_by`] makes it, of a
/// prop whose model is on the GPU where `dressed`, and the place of the first record among the
/// arena's.
fn culled_of(
    device: &RenderDevice,
    queue: &RenderQueue,
    records: &[InstanceRecord],
    extent: f32,
    eye: Vec3,
    most: u32,
    dressed: bool,
) -> (ViewCull, usize) {
    let model = PlacedModel {
        bounds: Aabb {
            center: Vec3::new(0.0, extent / 2.0, 0.0).into(),
            half_extents: Vec3::splat(extent / 2.0).into(),
        },
        parts: vec![PartRanges {
            material: None,
            first_vertex: 0,
            vertices: 8,
            levels: vec![LevelRange {
                first_index: 0,
                indices: 36,
                strays: 0.0,
            }],
        }],
    };
    let mut arena = InstanceArena::new(ROOM);
    let mut slab = Slab::new("instances", BufferUsages::STORAGE, &SLABS);
    let Some(InstanceChange::Placed {
        anchor,
        offset,
        bytes,
        instances,
        capacity,
        contents,
        ..
    }) = arena
        .insert(0, records, model_id, (ORIGIN, true))
        .expect("room for the props")
    else {
        panic!("the props placed");
    };
    slab.fit(device, queue, capacity);
    slab.write(queue, offset, &bytes);
    let first = (offset / InstanceRecord::BYTES) as usize;
    let chunks: HashMap<u64, GpuChunk> = [(
        0,
        GpuChunk {
            offset,
            instances,
            anchor,
            contents,
            shown: true,
        },
    )]
    .into_iter()
    .collect();
    let table = DrawTable::of([(
        0,
        DrawnProp {
            model: model_id(0),
            placed: &model,
            instances: records.len() as u32,
            dressed,
            fades: false,
            overhang: 0.0,
            translucency: 0.0,
            impostor: None,
            variety: ColorVariety::default(),
        },
    )]);
    let kernel = CullKernel::new(device);
    let gpu_table = GpuDrawTable::new(device, queue, table.clone()).expect("a table to draw");
    let everywhere = Frustum(ViewFrustum {
        half_spaces: [
            Vec3::X,
            Vec3::NEG_X,
            Vec3::Y,
            Vec3::NEG_Y,
            Vec3::Z,
            Vec3::NEG_Z,
        ]
        .map(|normal| HalfSpace::new(normal.extend(1.0e5))),
    });
    let view = CullView::new(&everywhere, eye, PIXELS_AT_A_METER, false, false).crowded(eye, most);
    let anchors = anchors_buffer(device, &chunks, ORIGIN);
    let mut shown = Slab::new("instances shown", BufferUsages::STORAGE, &SLABS);
    shown.fit(device, queue, (first + records.len()) as u64 * 4);
    shown.write(
        queue,
        0,
        &1.0f32.to_le_bytes().repeat(first + records.len()),
    );
    let mut culled = ViewCull::new(device, &gpu_table);
    let instances_buffer = slab.buffer().expect("the props written");
    for _ in 0..2 {
        culled.update(
            device,
            queue,
            &kernel,
            &gpu_table,
            instances_buffer,
            shown.buffer().expect("the shares shown written"),
            &anchors,
            seen_chunks(&chunks, &table, &everywhere, &view, ORIGIN),
            view,
        );
        let mut encoder = device.create_command_encoder(&default());
        culled.encode(&kernel, &gpu_table, &mut encoder);
        queue.submit([encoder.finish()]);
    }
    (culled, first)
}

/// The field of props the kernel culls, on the GPU and as the reference reads it.
struct Field<'a> {
    device: &'a RenderDevice,
    queue: &'a RenderQueue,
    kernel: &'a CullKernel,
    gpu_table: &'a GpuDrawTable,
    table: &'a DrawTable,
    models: &'a [PlacedModel],
    records: &'a [Option<InstanceRecord>],
    chunks: &'a HashMap<u64, GpuChunk>,
    slab: &'a Slab,
}

/// What a view that clears clears: the props that fade where the way from its eye to the
/// camera's subject passes through their boxes; or everything in the way from its eye to the
/// subject's foot, middle or top, but what holds the eye or the subject, for a subject framed
/// whole.
#[derive(Clone, Copy, Debug)]
enum Clears {
    Fading,
    Everything,
}

impl Clears {
    /// How far the subject reaches up and down from its middle.
    fn span(self) -> Vec3 {
        match self {
            Clears::Fading => Vec3::ZERO,
            Clears::Everything => Vec3::Y,
        }
    }
}

/// The kernel's frame in a view that `clears`, after a frame over the whole field, against the
/// reference's.
fn culls_as_the_reference(seed: u64, clears: Clears, field: &Field) {
    let Field {
        device,
        queue,
        kernel,
        gpu_table,
        table,
        models,
        records,
        chunks,
        slab,
    } = *field;
    let mut hiders: Vec<(&InstanceRecord, Vec3)> = records
        .iter()
        .flatten()
        .filter(|record| {
            record.prop < MODELLED && fades(record.prop) == matches!(clears, Clears::Fading)
        })
        .map(|record| (record, &models[record.prop as usize]))
        .filter(|&(record, model)| hides_level_across_the_field(record, model))
        .map(|(record, model)| (record, middle_of(record, model)))
        .collect();
    hiders.sort_by(|(_, a), (_, b)| {
        a.distance(frustum_eye())
            .total_cmp(&b.distance(frustum_eye()))
    });
    let subject = hiders
        .into_iter()
        .find_map(|(record, middle)| {
            let subject = frustum_eye() + (middle - frustum_eye()) * 2.0;
            let (frustum, _) = camera(subject);
            let drawn = reference(record, models, table, &frustum)
                .is_some_and(|commands| !commands.is_empty());
            let cleared = matches!(
                faded(record, models, frustum_eye(), subject, clears),
                Some(Shown::At(shown)) if shown < 1.0
            );
            (drawn && cleared).then_some(subject)
        })
        .unwrap_or_else(|| {
            panic!(
                "an instance the reference draws and clears, to hide the camera's subject \
                 ({clears:?}, test seed {seed})"
            )
        });
    let (frustum, view) = camera(subject);
    let seen = seen_chunks(chunks, table, &frustum, &view, ORIGIN);
    let mut culled = ViewCull::new(device, gpu_table);
    let instances = slab.buffer().expect("the instances written");
    let anchors = anchors_buffer(device, chunks, ORIGIN);
    let mut shown = Slab::new("instances shown", BufferUsages::STORAGE, &SLABS);
    shown.fit(device, queue, records.len() as u64 * 4);
    shown.write(queue, 0, &1.0f32.to_le_bytes().repeat(records.len()));
    let everywhere = Frustum(ViewFrustum {
        half_spaces: [
            Vec3::X,
            Vec3::NEG_X,
            Vec3::Y,
            Vec3::NEG_Y,
            Vec3::Z,
            Vec3::NEG_Z,
        ]
        .map(|normal| HalfSpace::new(normal.extend(4.0 * FIELD))),
    });
    let overview = CullView::new(&everywhere, frustum_eye(), PIXELS_AT_A_METER, false, false);
    culled.update(
        device,
        queue,
        kernel,
        gpu_table,
        instances,
        shown.buffer().expect("the shares shown written"),
        &anchors,
        seen_chunks(chunks, table, &everywhere, &overview, ORIGIN),
        overview,
    );
    let mut encoder = device.create_command_encoder(&default());
    culled.encode(kernel, gpu_table, &mut encoder);
    queue.submit([encoder.finish()]);
    culled.update(
        device,
        queue,
        kernel,
        gpu_table,
        instances,
        shown.buffer().expect("the shares shown written"),
        &anchors,
        seen,
        match clears {
            Clears::Fading => view.clearing(subject, STEP),
            Clears::Everything => view.clearing_everything(subject, clears.span(), STEP),
        },
    );
    let mut encoder = device.create_command_encoder(&default());
    culled.encode(kernel, gpu_table, &mut encoder);
    queue.submit([encoder.finish()]);
    let read = culled.read(device, queue);

    let mut drawn: HashMap<u32, Vec<(u32, ListedInstance)>> = HashMap::new();
    for (command, region) in read.commands.iter().enumerate() {
        for listed in &read.listed[region.start as usize..region.end as usize] {
            drawn
                .entry(listed.record)
                .or_default()
                .push((command as u32, *listed));
        }
    }
    let mut cleared = 0;
    let mut hidden = 0;
    let mut expected_drawn = 0;
    let mut judged = 0;
    for (index, record) in records.iter().enumerate() {
        let Some(record) = record else {
            continue;
        };
        let index = index as u32;
        let mut got = drawn.remove(&index).unwrap_or_default();
        got.sort_by_key(|(command, _)| *command);
        let Some(expected) = reference(record, models, table, &frustum) else {
            continue;
        };
        let (expected, expected_shown) = match faded(record, models, frustum_eye(), subject, clears)
        {
            None => continue,
            Some(Shown::Hidden) => {
                hidden += u32::from(!expected.is_empty());
                (Vec::new(), 1.0)
            }
            Some(Shown::At(shown)) => (expected, shown),
        };
        judged += 1;
        expected_drawn += u32::from(!expected.is_empty());
        let commands = |listed: &[(u32, ListedInstance)]| -> Vec<u32> {
            listed.iter().map(|(command, _)| *command).collect()
        };
        let commands_expected = |listed: &[(u32, f32)]| -> Vec<u32> {
            listed.iter().map(|(command, _)| *command).collect()
        };
        assert_eq!(
            commands(&got),
            commands_expected(&expected),
            "instance {index} ({record:?}) is drawn by the commands the reference draws it by \
             ({clears:?}, test seed {seed})"
        );
        for ((_, got), (_, expected)) in got.iter().zip(&expected) {
            assert!(
                (got.scale - expected).abs() <= expected * 1e-4,
                "instance {index} is drawn at scale {expected}, not {} ({clears:?}, test seed {seed})",
                got.scale
            );
            assert_eq!(
                (got.shown, got.faded_in),
                (expected_shown, 1.0),
                "instance {index} ({record:?}) shows as far as the reference says, by its model \
                 whole without an impostor ({clears:?}, test seed {seed})"
            );
        }
        cleared += u32::from(!expected.is_empty() && expected_shown < 1.0);
    }
    assert!(
        drawn.is_empty(),
        "nothing but the arena's instances is drawn ({clears:?}, test seed {seed})"
    );
    // A random instance may hold the eye as well as the one placed round it.
    assert!(
        hidden >= 1,
        "the instance the eye stands in is left out of the picture ({clears:?}, test seed {seed})"
    );
    assert_eq!(
        read.missing, 0,
        "every instance is drawn as its size asks, by its model ({clears:?}, test seed {seed})"
    );
    let ambiguous = records.iter().flatten().count() as u32 - judged;
    assert!(
        read.drawn.abs_diff(expected_drawn) <= ambiguous,
        "the kernel counts the {expected_drawn} instances it draws, not {} ({clears:?}, test seed {seed})",
        read.drawn
    );
    assert!(
        expected_drawn > 100
            && cleared > 0
            && judged as usize > records.iter().flatten().count() * 99 / 100,
        "the scene puts the kernel to the test: {expected_drawn} drawn, {cleared} cleared, \
         {judged} judged ({clears:?}, test seed {seed})"
    );
}

/// The commands the reference draws `record` by and the scale it draws it at, none where the
/// instance lies too near a judgement's edge for the GPU's rounding to be sure to judge it alike.
fn reference(
    record: &InstanceRecord,
    models: &[PlacedModel],
    table: &DrawTable,
    frustum: &Frustum,
) -> Option<Vec<(u32, f32)>> {
    let Some(model) = models.get(record.prop as usize) else {
        return Some(Vec::new());
    };
    let turn = Quat::from_rotation_y(record.yaw);
    let center =
        Vec3::from_array(record.position) + turn * (Vec3::from(model.bounds.center) * record.scale);
    let radius = model.bounds.half_extents.length() * record.scale;
    let reach = frustum
        .half_spaces
        .iter()
        .map(|half_space| half_space.normal_d().dot(center.extend(1.0)) + radius)
        .fold(f32::INFINITY, f32::min);
    let near = |a: f32, b: f32| (a - b).abs() <= 1e-3 * (1.0 + a.abs().max(b.abs()));
    if reach.abs() <= 1e-2 {
        return None;
    }
    debug_assert_eq!(
        frustum.intersects_sphere(
            &Sphere {
                center: center.into(),
                radius
            },
            true
        ),
        reach > 0.0
    );
    if reach <= 0.0 {
        return Some(Vec::new());
    }
    let eye = frustum_eye();
    let pixels_per_meter = PIXELS_AT_A_METER / center.distance(eye).max(NEAR);
    let mut scale = record.scale;
    let across = 2.0 * model.bounds.half_extents.max_element() * scale * pixels_per_meter;
    if near(across, GRAIN_PIXELS) {
        return None;
    }
    if across < GRAIN_PIXELS {
        let spanned = (across / GRAIN_PIXELS).powi(2);
        let kept = spanned.min(2.0 * (spanned - (FEWEST_PIXELS / GRAIN_PIXELS).powi(2)));
        let share = (record.seed >> 16) as f32 / 65_536.0;
        if near(share, kept) {
            return None;
        }
        if share >= kept {
            return Some(Vec::new());
        }
        scale *= GRAIN_PIXELS / across;
    }
    let allowed = STRAY_PIXELS / (pixels_per_meter * scale);
    let prop = table.props[record.prop as usize];
    let mut commands = Vec::new();
    for part in &table.parts[prop.first_part as usize..(prop.first_part + prop.parts) as usize] {
        let levels =
            &table.levels[part.first_level as usize..(part.first_level + part.levels) as usize];
        if levels[1..].iter().any(|level| near(level.strays, allowed)) {
            return None;
        }
        let chosen = levels
            .iter()
            .rev()
            .find(|level| level.strays <= allowed)
            .unwrap_or(&levels[0]);
        commands.push((chosen.command, scale));
    }
    Some(commands)
}

/// The middle of the box of `record`'s model, where the instance stands.
fn middle_of(record: &InstanceRecord, model: &PlacedModel) -> Vec3 {
    Vec3::from_array(record.position)
        + Quat::from_rotation_y(record.yaw) * (Vec3::from(model.bounds.center) * record.scale)
}

/// Whether the instances of `prop` clear away where they hide the camera's subject.
fn fades(prop: u32) -> bool {
    prop.is_multiple_of(2)
}

/// How the reference shows an instance of a prop that fades, in a view that clears.
enum Shown {
    /// Left out, for holding the eye.
    Hidden,
    /// Drawn this far, 1 whole.
    At(f32),
}

/// How the reference shows `record` after one frame of a view that `clears` from all of it shown:
/// none where the eye, the subject or the way from one to the other lies too near the edge of its
/// box for the GPU's rounding to be sure to judge it alike.
fn faded(
    record: &InstanceRecord,
    models: &[PlacedModel],
    eye: Vec3,
    subject: Vec3,
    clears: Clears,
) -> Option<Shown> {
    let fading = fades(record.prop);
    let Some(model) = models
        .get(record.prop as usize)
        .filter(|_| fading || matches!(clears, Clears::Everything))
    else {
        return Some(Shown::At(1.0));
    };
    let local_from_world = Transform::from_translation(Vec3::from_array(record.position))
        .with_rotation(Quat::from_rotation_y(record.yaw))
        .with_scale(Vec3::splat(record.scale))
        .to_matrix()
        .inverse();
    let from = local_from_world.transform_point3(eye);
    let span = clears.span();
    let to = [subject - span, subject, subject + span]
        .map(|point| local_from_world.transform_point3(point));
    let middle = Vec3::from(model.bounds.center);
    let half = Vec3::from(model.bounds.half_extents);
    let boxed = |grown: f32| (middle - half - grown, middle + half + grown);
    let inside = |point: Vec3, grown: f32| {
        let (low, high) = boxed(grown);
        point.cmpge(low).all() && point.cmple(high).all()
    };
    let holds_the_eye = |grown: f32| inside(from, grown);
    let holds_the_subject = |grown: f32| to.iter().any(|&point| inside(point, grown));
    let crossed = |grown: f32| {
        let (low, high) = boxed(grown);
        to.iter()
            .any(|&point| segment_crosses(from, point, low, high))
    };
    let margin = 1e-3 * (1.0 + half.max_element());
    let sure = |judged: &dyn Fn(f32) -> bool| judged(margin) == judged(-margin);
    if !sure(&holds_the_eye) || !sure(&crossed) || (!fading && !sure(&holds_the_subject)) {
        return None;
    }
    Some(if fading && holds_the_eye(0.0) {
        Shown::Hidden
    } else if crossed(0.0) && (fading || !(holds_the_eye(0.0) || holds_the_subject(0.0))) {
        Shown::At(1.0 - STEP)
    } else {
        Shown::At(1.0)
    })
}

/// Whether the segment from `a` to `b` passes through the box from `low` to `high`.
fn segment_crosses(a: Vec3, b: Vec3, low: Vec3, high: Vec3) -> bool {
    let way = b - a;
    let (mut enter, mut exit) = (0.0f32, 1.0f32);
    for axis in 0..3 {
        if way[axis].abs() < 1e-6 {
            if a[axis] < low[axis] || a[axis] > high[axis] {
                return false;
            }
            continue;
        }
        let (t1, t2) = (
            (low[axis] - a[axis]) / way[axis],
            (high[axis] - a[axis]) / way[axis],
        );
        enter = enter.max(t1.min(t2));
        exit = exit.min(t1.max(t2));
        if enter > exit {
            return false;
        }
    }
    true
}

/// A model of one to three parts, each of one to four levels straying more and more.
fn model(rng: &mut Rng) -> PlacedModel {
    let half = Vec3::new(
        0.1 + rng.rand_float() * 5.0,
        0.1 + rng.rand_float() * 8.0,
        0.1 + rng.rand_float() * 5.0,
    );
    let middle = Vec3::new(rng.rand_float() - 0.5, half.y, rng.rand_float() - 0.5);
    let mut first_index = 0;
    PlacedModel {
        bounds: Aabb {
            center: middle.into(),
            half_extents: half.into(),
        },
        parts: (0..1 + rng.rand_range(0..3))
            .map(|part| {
                let mut strays = 0.0;
                PartRanges {
                    material: None,
                    first_vertex: part * 1000,
                    vertices: 1000,
                    levels: (0..1 + rng.rand_range(0..4))
                        .map(|level| {
                            if level > 0 {
                                strays += 0.002 + rng.rand_float() * 0.05 * level as f32;
                            }
                            let indices = 3 * (300 >> level);
                            first_index += indices;
                            LevelRange {
                                first_index: first_index - indices,
                                indices,
                                strays,
                            }
                        })
                        .collect(),
                }
            })
            .collect(),
    }
}

fn instance(rng: &mut Rng, chunk: u32) -> InstanceRecord {
    let column = (chunk % 8) as f32;
    let row = (chunk / 8) as f32;
    let side = FIELD / 8.0;
    InstanceRecord {
        position: [
            (column + rng.rand_float()) * side - FIELD / 2.0,
            rng.rand_float() * 40.0 - 20.0,
            (row + rng.rand_float()) * side - FIELD / 2.0,
        ],
        yaw: (rng.rand_float() - 0.5) * std::f32::consts::TAU,
        scale: 0.5 + rng.rand_float() * 2.5,
        prop: rng.rand_range(0..PROPS),
        seed: rng.rand_range(0..u32::MAX),
        lean: [0.0, 0.0],
    }
}

/// A camera at [`frustum_eye`] looking at `target` over the field, and how the kernel culls
/// through it.
fn camera(target: Vec3) -> (Frustum, CullView) {
    let eye = frustum_eye();
    let projection = lens();
    let world_from_view = world_from_view(target);
    let backward = world_from_view.z_axis.truncate();
    let frustum = Frustum(ViewFrustum::from_clip_from_world_custom_far(
        &(projection * world_from_view.inverse()),
        &eye,
        &backward,
        FIELD,
    ));
    let view = CullView::new(&frustum, eye, PIXELS_AT_A_METER, false, false);
    (frustum, view)
}

fn lens() -> Mat4 {
    let fov = 2.0 * (1.0 / (PIXELS_AT_A_METER / 540.0)).atan();
    PerspectiveProjection {
        fov,
        aspect_ratio: 16.0 / 9.0,
        near: NEAR,
        far: FIELD,
        ..default()
    }
    .get_clip_from_view()
}

fn world_from_view(target: Vec3) -> Mat4 {
    Transform::from_translation(frustum_eye())
        .looking_at(target, Vec3::Y)
        .to_matrix()
}

/// Whether `record` stands where a camera at [`frustum_eye`] looking through it looks out level
/// over most of the field, taking in many of its instances, and is drawn there whole and never
/// thinned away, so that whatever the seed it is shown and cleared.
fn hides_level_across_the_field(record: &InstanceRecord, model: &PlacedModel) -> bool {
    let eye = frustum_eye();
    let way = middle_of(record, model) - eye;
    let level = way.with_y(0.0);
    let across_the_field = (Vec3::ZERO - eye).with_y(0.0).normalize();
    let pixels_across = 2.0
        * Vec3::from(model.bounds.half_extents).max_element()
        * record.scale
        * PIXELS_AT_A_METER
        / way.length();
    level.length() > 200.0
        && level.normalize().dot(across_the_field) > 0.9
        && pixels_across > 2.0 * GRAIN_PIXELS
}

/// An instance of a prop that fades, standing so its box's middle lies at the eye.
fn around_the_eye(models: &[PlacedModel]) -> InstanceRecord {
    let prop = (0..MODELLED)
        .find(|&prop| fades(prop))
        .expect("a modelled prop that fades");
    let middle = Vec3::from(models[prop as usize].bounds.center);
    InstanceRecord {
        position: (frustum_eye() - middle).to_array(),
        yaw: 0.0,
        scale: 1.0,
        prop,
        seed: 0,
        lean: [0.0, 0.0],
    }
}

fn frustum_eye() -> Vec3 {
    Vec3::new(-FIELD / 3.0, 30.0, -FIELD / 3.0)
}

/// The atlas a test prop is drawn from afar by, one a prop.
fn atlas_of(prop: u32) -> AtlasKey {
    atlas_key(&prop.to_string(), Meters(0.0), &[])
}

fn model_id(prop: u32) -> ModelKey {
    ModelKey::Whole(AssetId::Uuid {
        uuid: bevy::asset::uuid::Uuid::from_u128(u128::from(prop) + 1),
    })
}

/// The buffer telling the kernel which near chunks of the ground stand: none, for a scene with no
/// far field.
/// Where the views tell positions from in these tests.
const ORIGIN: Pos<Meters> = Pos::new(0.0, 0.0);

/// How far west and north of the views' origin the chunks of the band lie, their instances told
/// from that corner.
const CORNER: f32 = 4.0 * FIELD;

/// The corner the band's chunks are told from.
fn cornered() -> Pos<Meters> {
    Pos::new(-f64::from(CORNER), -f64::from(CORNER))
}

/// Across the impostor band the GPU hands a prop from its model to its impostor: an instance
/// wider across than the band is drawn by its model's parts alone, one narrower than the band by
/// its impostor alone, and one within it by both, each faded in by its share of the band. A prop
/// the atlas holds no impostor of is drawn by its model however narrow; one whose model stands
/// undressed is drawn by its impostor, or by its box without one, and counted missing. An
/// instance of a chunk the arena holds unseen is drawn by nothing, until the chunk is shown.
/// Where the player's prop detail eases the hand-over to a wider width, an
/// instance no farther off than the view's focus still hands over at the picture's own width,
/// and one past twice as far, or in a view without a focus, at the eased width.
#[test]
fn the_gpu_hands_a_prop_from_its_model_to_its_impostor_across_the_band() {
    let gpu = crate::gpu::exclusive();
    let (device, queue) = gpu.device();
    let model = PlacedModel {
        bounds: Aabb {
            center: Vec3::new(0.0, 1.0, 0.0).into(),
            half_extents: Vec3::ONE.into(),
        },
        parts: vec![PartRanges {
            material: None,
            first_vertex: 0,
            vertices: 100,
            levels: vec![LevelRange {
                first_index: 0,
                indices: 300,
                strays: 0.0,
            }],
        }],
    };
    let (frustum, view) = camera(Vec3::ZERO);
    let eye = frustum_eye();
    let way = (Vec3::ZERO - eye).normalize();
    let across = |pixels: f32| 2.0 * PIXELS_AT_A_METER / pixels;
    let standing_at = |prop: u32, distance: f32| InstanceRecord {
        position: (eye + way * distance - Vec3::Y + Vec3::new(CORNER, 0.0, CORNER)).to_array(),
        yaw: 0.0,
        scale: 1.0,
        prop,
        seed: 0,
        lean: [0.0, 0.0],
    };
    let near = [
        standing_at(DRESSED_WITH_IMPOSTOR, across(IMPOSTOR_PIXELS + BAND_PIXELS)),
        standing_at(DRESSED_WITH_IMPOSTOR, across(IMPOSTOR_PIXELS)),
        standing_at(DRESSED_WITH_IMPOSTOR, across(IMPOSTOR_PIXELS - BAND_PIXELS)),
        standing_at(
            DRESSED_WITHOUT_IMPOSTOR,
            across(IMPOSTOR_PIXELS - BAND_PIXELS),
        ),
        standing_at(
            UNDRESSED_WITH_IMPOSTOR,
            across(IMPOSTOR_PIXELS + BAND_PIXELS),
        ),
        standing_at(
            UNDRESSED_WITHOUT_IMPOSTOR,
            across(IMPOSTOR_PIXELS + BAND_PIXELS),
        ),
    ];
    let unseen = standing_at(DRESSED_WITH_IMPOSTOR, across(IMPOSTOR_PIXELS + BAND_PIXELS));
    let mut arena = InstanceArena::new(ROOM);
    let mut slab = Slab::new("instances", BufferUsages::STORAGE, &SLABS);
    let mut chunks = HashMap::new();
    let mut firsts = HashMap::new();
    for (chunk, records, shown) in [(0, &near[..], true), (1, &[unseen][..], false)] {
        let Some(InstanceChange::Placed {
            anchor,
            offset,
            bytes,
            instances,
            capacity,
            contents,
            ..
        }) = arena
            .insert(chunk, records, model_id, (cornered(), shown))
            .expect("room for the chunk")
        else {
            panic!("the chunk {chunk} placed");
        };
        slab.fit(&device, &queue, capacity);
        slab.write(&queue, offset, &bytes);
        firsts.insert(chunk, (offset / InstanceRecord::BYTES) as u32);
        chunks.insert(
            chunk,
            GpuChunk {
                offset,
                instances,
                anchor,
                contents,
                shown,
            },
        );
    }
    let table = DrawTable::of(chunks.values().flat_map(|chunk| {
        chunk.contents.props.iter().map(|&(prop, _, instances)| {
            (
                prop,
                DrawnProp {
                    model: model_id(prop),
                    placed: &model,
                    instances,
                    dressed: prop < UNDRESSED_WITH_IMPOSTOR,
                    fades: false,
                    overhang: 0.0,
                    translucency: 0.0,
                    impostor: Some(atlas_of(prop)),
                    variety: ColorVariety::default(),
                },
            )
        })
    }));
    let kernel = CullKernel::new(&device);
    let mut gpu_table = GpuDrawTable::new(&device, &queue, table.clone()).expect("a table to draw");
    gpu_table.place_impostors(&device, &queue, 1, |atlas| {
        [DRESSED_WITH_IMPOSTOR, UNDRESSED_WITH_IMPOSTOR]
            .into_iter()
            .position(|prop| atlas_of(prop) == atlas)
            .map(|layer| layer as u32)
    });
    let seen = seen_chunks(&chunks, &table, &frustum, &view, ORIGIN);
    let mut culled = ViewCull::new(&device, &gpu_table);
    let mut shown = Slab::new("instances shown", BufferUsages::STORAGE, &SLABS);
    let records = near.len() + 1;
    shown.fit(&device, &queue, records as u64 * 4);
    shown.write(&queue, 0, &1.0f32.to_le_bytes().repeat(records));
    let anchors = anchors_buffer(&device, &chunks, ORIGIN);
    culled.update(
        &device,
        &queue,
        &kernel,
        &gpu_table,
        slab.buffer().expect("the instances written"),
        shown.buffer().expect("the shares shown written"),
        &anchors,
        seen,
        view,
    );
    let mut encoder = device.create_command_encoder(&default());
    culled.encode(&kernel, &gpu_table, &mut encoder);
    queue.submit([encoder.finish()]);
    let read = culled.read(&device, &queue);

    let drawn_by = |read: &CullReadback, record: u32| -> Vec<DrawnBy> {
        let table = &table;
        let mut listed: Vec<DrawnBy> = read
            .commands
            .iter()
            .enumerate()
            .flat_map(|(command, region)| {
                read.listed[region.start as usize..region.end as usize]
                    .iter()
                    .filter(|listed| listed.record == record)
                    .map(move |listed| (Drawn::by(table, command as u32), listed.faded_in))
            })
            .collect();
        listed.sort_by_key(|(drawn, _)| *drawn);
        listed
    };
    let near_first = firsts[&0];
    let held_unseen = firsts[&1];
    let expected: [(&str, u32, Vec<DrawnBy>); 7] = [
        ("wider than the band", near_first, vec![(Drawn::Model, 1.0)]),
        (
            "within the band",
            near_first + 1,
            vec![(Drawn::Model, 0.5), (Drawn::Impostor, 0.5)],
        ),
        (
            "narrower than the band",
            near_first + 2,
            vec![(Drawn::Impostor, 1.0)],
        ),
        (
            "without an impostor",
            near_first + 3,
            vec![(Drawn::Model, 1.0)],
        ),
        ("undressed", near_first + 4, vec![(Drawn::Impostor, 1.0)]),
        (
            "undressed without an impostor",
            near_first + 5,
            vec![(Drawn::Box, 1.0)],
        ),
        ("of a chunk held unseen", held_unseen, vec![]),
    ];
    let alike = |got: &[DrawnBy], wanted: &[DrawnBy]| {
        got.len() == wanted.len()
            && got
                .iter()
                .zip(wanted)
                .all(|((drawn, faded), (by, share))| drawn == by && (faded - share).abs() < 0.02)
    };
    for (what, record, wanted) in expected {
        let got = drawn_by(&read, record);
        assert!(
            alike(&got, &wanted),
            "the instance {what} is drawn as {wanted:?}, not {got:?}"
        );
    }
    assert_eq!(
        read.missing, 2,
        "the undressed instances are counted missing"
    );
    assert_eq!(
        read.drawn, 6,
        "every instance but the one of the chunk held unseen is drawn"
    );

    let distance = across(IMPOSTOR_PIXELS + BAND_PIXELS);
    for (focus, wanted, what) in [
        (None, Drawn::Impostor, "with no focus"),
        (
            Some(eye + way * distance),
            Drawn::Model,
            "standing no farther off than the focus",
        ),
        (
            Some(eye + way * distance * 0.4),
            Drawn::Impostor,
            "standing over twice as far off as the focus",
        ),
    ] {
        let seen = seen_chunks(&chunks, &table, &frustum, &view, ORIGIN);
        culled.update(
            &device,
            &queue,
            &kernel,
            &gpu_table,
            slab.buffer().expect("the instances written"),
            shown.buffer().expect("the shares shown written"),
            &anchors,
            seen,
            view.handing_over_at(2.0 * IMPOSTOR_PIXELS, focus),
        );
        let mut encoder = device.create_command_encoder(&default());
        culled.encode(&kernel, &gpu_table, &mut encoder);
        queue.submit([encoder.finish()]);
        let read = culled.read(&device, &queue);
        let got = drawn_by(&read, near_first);
        assert!(
            alike(&got, &[(wanted, 1.0)]),
            "eased to hand over at twice the width, the instance wider than the band {what} is drawn by {wanted:?}, not {got:?}"
        );
    }
}

/// A light's view keeps the casters behind its near half-space whose shadows can still fall
/// into what it sees: with the sun `sine` of the way up the sky, a caster no farther behind than
/// its top stands over the lowest ground, over that sine, and leaves out one farther. A caster up
/// a hill throws its shadow down onto the low ground, so it reaches farther than one standing on
/// that ground. A light at the horizon keeps them all. A light whose shadows only one camera
/// sees leaves out, besides, every caster whose shadow falls nowhere that camera sees.
#[test]
fn a_lights_view_leaves_out_the_casters_whose_shadows_fall_short_of_it() {
    let gpu = crate::gpu::exclusive();
    let (device, queue) = gpu.device();
    let model = PlacedModel {
        bounds: Aabb {
            center: Vec3::new(0.0, 1.0, 0.0).into(),
            half_extents: Vec3::ONE.into(),
        },
        parts: vec![PartRanges {
            material: None,
            first_vertex: 0,
            vertices: 100,
            levels: vec![LevelRange {
                first_index: 0,
                indices: 300,
                strays: 0.0,
            }],
        }],
    };
    let sine: f32 = 0.5;
    let sun = Vec3::new(0.0, sine, -(1.0 - sine * sine).sqrt()).normalize();
    let eye = Vec3::new(0.0, 0.0, 0.0) + sun * 20.0;
    let world_from_view = Transform::from_translation(eye)
        .looking_to(-sun, Vec3::Y)
        .to_matrix();
    let clip_from_view = OrthographicProjection {
        near: 0.0,
        far: 400.0,
        area: Rect::new(-200.0, -200.0, 200.0, 200.0),
        ..OrthographicProjection::default_3d()
    }
    .get_clip_from_view();
    let clip_from_world = clip_from_view * world_from_view.inverse();
    let frustum = lit_frustum(
        &clip_from_world,
        &Frustum(ViewFrustum::from_clip_from_world(&clip_from_world)),
    );
    let lowest = 0.0;
    let toward_sun = Vec3::new(sun.x, 0.0, sun.z).normalize();
    let on_the_near_plane = Vec3::new(0.0, lowest, eye.dot(sun) / sun.z);
    let caster_at = |behind: f32, up: f32| InstanceRecord {
        position: (on_the_near_plane + toward_sun * (behind / toward_sun.dot(sun)) + Vec3::Y * up)
            .to_array(),
        yaw: 0.0,
        scale: 1.0,
        prop: DRESSED_WITH_IMPOSTOR,
        seed: 0,
        lean: [0.0, 0.0],
    };
    let top = 2.0;
    let reach = top / sine;
    let hill = 10.0;
    let casters = [
        caster_at(reach * 0.5, 0.0),
        caster_at(reach * 3.0, 0.0),
        caster_at(reach * 3.0, hill),
    ];
    let mut arena = InstanceArena::new(ROOM);
    let mut slab = Slab::new("instances", BufferUsages::STORAGE, &SLABS);
    let Some(InstanceChange::Placed {
        anchor,
        offset,
        bytes,
        instances,
        capacity,
        contents,
        ..
    }) = arena
        .insert(0, &casters, model_id, (ORIGIN, true))
        .expect("room for the casters")
    else {
        panic!("the casters placed");
    };
    slab.fit(&device, &queue, capacity);
    slab.write(&queue, offset, &bytes);
    let first = (offset / InstanceRecord::BYTES) as u32;
    let chunks = HashMap::from([(
        0,
        GpuChunk {
            offset,
            instances,
            anchor,
            contents,
            shown: true,
        },
    )]);
    let table = DrawTable::of(chunks.values().flat_map(|chunk| {
        chunk.contents.props.iter().map(|&(prop, _, instances)| {
            (
                prop,
                DrawnProp {
                    model: model_id(prop),
                    placed: &model,
                    instances,
                    dressed: true,
                    fades: false,
                    overhang: 0.0,
                    translucency: 0.0,
                    impostor: None,
                    variety: ColorVariety::default(),
                },
            )
        })
    }));
    let kernel = CullKernel::new(&device);
    let gpu_table = GpuDrawTable::new(&device, &queue, table.clone()).expect("a table to draw");
    let mut shown = Slab::new("instances shown", BufferUsages::STORAGE, &SLABS);
    shown.fit(&device, &queue, casters.len() as u64 * 4);
    shown.write(&queue, 0, &1.0f32.to_le_bytes().repeat(casters.len()));
    let anchors = anchors_buffer(&device, &chunks, ORIGIN);
    let listed = |view: CullView| -> Vec<u32> {
        let seen = seen_chunks(&chunks, &table, &frustum, &view, ORIGIN);
        let mut culled = ViewCull::new(&device, &gpu_table);
        culled.update(
            &device,
            &queue,
            &kernel,
            &gpu_table,
            slab.buffer().expect("the instances written"),
            shown.buffer().expect("the shares shown written"),
            &anchors,
            seen,
            view,
        );
        let mut encoder = device.create_command_encoder(&default());
        culled.encode(&kernel, &gpu_table, &mut encoder);
        queue.submit([encoder.finish()]);
        let read = culled.read(&device, &queue);
        let mut listed: Vec<u32> = read
            .commands
            .iter()
            .flat_map(|region| &read.listed[region.start as usize..region.end as usize])
            .map(|listed| listed.record)
            .collect();
        listed.sort_unstable();
        listed.dedup();
        listed
    };
    let at_the_rim = CullView::new(&frustum, eye, PIXELS_AT_A_METER, true, true);
    assert_eq!(
        listed(at_the_rim),
        vec![first, first + 1, first + 2],
        "a light at the horizon keeps every caster behind it"
    );
    assert_eq!(
        listed(at_the_rim.lit_from(sine, Meters(f64::from(lowest)))),
        vec![first, first + 2],
        "a light up the sky keeps the casters whose shadows reach it, the one up a hill among them, and leaves out the one on the low ground whose shadow falls short"
    );
    let near = on_the_near_plane.z;
    let past_the_short_shadow = Frustum(ViewFrustum {
        half_spaces: [
            Vec4::new(1.0, 0.0, 0.0, 5.0),
            Vec4::new(-1.0, 0.0, 0.0, 5.0),
            Vec4::new(0.0, 1.0, 0.0, 1.0),
            Vec4::new(0.0, -1.0, 0.0, 3.0),
            Vec4::new(0.0, 0.0, -1.0, near + 9.0),
            Vec4::new(0.0, 0.0, 1.0, -(near + 5.5)),
        ]
        .map(HalfSpace::new),
    });
    assert_eq!(
        listed(
            at_the_rim
                .lit_from(sine, Meters(f64::from(lowest)))
                .seen_through(&past_the_short_shadow, -sun)
        ),
        vec![first + 2],
        "a light whose shadows a camera sees casts only what throws its shadow into what the camera sees: the caster up the hill, whose long shadow reaches there, and not the near one, whose shadow ends short of it"
    );
}

/// What a command draws an instance by, and how far the instance has faded into it.
type DrawnBy = (Drawn, f32);

/// What a command draws a prop by.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Drawn {
    Model,
    Impostor,
    Box,
}

impl Drawn {
    fn by(table: &DrawTable, command: u32) -> Drawn {
        if table.impostors.contains(&command) {
            Drawn::Impostor
        } else if table.proxies.contains(&command) {
            Drawn::Box
        } else {
            Drawn::Model
        }
    }
}

const DRESSED_WITH_IMPOSTOR: u32 = 0;
const DRESSED_WITHOUT_IMPOSTOR: u32 = 1;
const UNDRESSED_WITH_IMPOSTOR: u32 = 2;
const UNDRESSED_WITHOUT_IMPOSTOR: u32 = 3;
/// Once the prepass is drawn, the lit passes leave out every instance whose sphere lies wholly
/// farther than the farthest depth drawn under its outline, and keep every other: one nearer than
/// that depth, one reaching across it, and all of them where nothing was drawn.
#[test]
fn the_lit_passes_leave_out_what_the_prepass_depth_hides() {
    let gpu = crate::gpu::exclusive();
    let (device, queue) = gpu.device();
    let model = PlacedModel {
        bounds: Aabb {
            center: Vec3::new(0.0, 1.0, 0.0).into(),
            half_extents: Vec3::ONE.into(),
        },
        parts: vec![PartRanges {
            material: None,
            first_vertex: 0,
            vertices: 100,
            levels: vec![LevelRange {
                first_index: 0,
                indices: 300,
                strays: 0.0,
            }],
        }],
    };
    let (frustum, view) = camera(Vec3::ZERO);
    let eye = frustum_eye();
    let way = (Vec3::ZERO - eye).normalize();
    let mut arena = InstanceArena::new(ROOM);
    let mut slab = Slab::new("instances", BufferUsages::STORAGE, &SLABS);
    let standing_at = |distance: f32| InstanceRecord {
        position: (eye + way * distance - Vec3::Y).to_array(),
        yaw: 0.0,
        scale: 1.0,
        prop: 0,
        seed: 0,
        lean: [0.0, 0.0],
    };
    let table_of = |records: &[InstanceRecord]| {
        DrawTable::of(records.iter().take(1).map(|record| {
            (
                record.prop,
                DrawnProp {
                    model: model_id(record.prop),
                    placed: &model,
                    instances: records.len() as u32,
                    dressed: true,
                    fades: false,
                    overhang: 0.0,
                    translucency: 0.0,
                    impostor: None,
                    variety: ColorVariety::default(),
                },
            )
        }))
    };
    let radius = table_of(&[standing_at(WALL)]).radius_of(0);
    let records = [
        standing_at(WALL - radius - 1.0),
        standing_at(WALL),
        standing_at(WALL + radius + 1.0),
    ];
    let Some(InstanceChange::Placed {
        anchor,
        offset,
        bytes,
        instances,
        capacity,
        contents,
        ..
    }) = arena
        .insert(0, &records, model_id, (ORIGIN, true))
        .expect("room for the chunk")
    else {
        panic!("the chunk placed");
    };
    slab.fit(&device, &queue, capacity);
    slab.write(&queue, offset, &bytes);
    let first = (offset / InstanceRecord::BYTES) as u32;
    let chunks = HashMap::from([(
        0,
        GpuChunk {
            offset,
            instances,
            anchor,
            contents,
            shown: true,
        },
    )]);
    let table = table_of(&records);
    let kernel = CullKernel::new(&device);
    let gpu_table = GpuDrawTable::new(&device, &queue, table.clone()).expect("a table to draw");
    let seen = seen_chunks(&chunks, &table, &frustum, &view, ORIGIN);
    let mut culled = ViewCull::new(&device, &gpu_table);
    let mut shown = Slab::new("instances shown", BufferUsages::STORAGE, &SLABS);
    shown.fit(&device, &queue, records.len() as u64 * 4);
    shown.write(&queue, 0, &1.0f32.to_le_bytes().repeat(records.len()));
    let anchors = anchors_buffer(&device, &chunks, ORIGIN);
    let depth_of = |distance: f32| {
        let clip = lens() * Vec4::new(0.0, 0.0, -distance, 1.0);
        clip.z / clip.w
    };
    let pyramid_of = |depth: f32| {
        let texture = device.create_texture(&TextureDescriptor {
            label: Some("prepass depth"),
            size: Extent3d {
                width: 2,
                height: 2,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: TextureDimension::D2,
            format: TextureFormat::R32Float,
            usage: TextureUsages::TEXTURE_BINDING | TextureUsages::COPY_DST,
            view_formats: &[],
        });
        queue.write_texture(
            texture.as_image_copy(),
            &depth.to_le_bytes().repeat(4),
            TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(8),
                rows_per_image: Some(2),
            },
            Extent3d {
                width: 2,
                height: 2,
                depth_or_array_layers: 1,
            },
        );
        texture.create_view(&default())
    };
    for (drawn_depth, kept) in [
        (depth_of(WALL), vec![first, first + 1]),
        (0.0, vec![first, first + 1, first + 2]),
    ] {
        culled.update(
            &device,
            &queue,
            &kernel,
            &gpu_table,
            slab.buffer().expect("the instances written"),
            shown.buffer().expect("the shares shown written"),
            &anchors,
            seen.clone(),
            view,
        );
        culled.occlude_with(
            &device,
            &queue,
            &kernel,
            &pyramid_of(drawn_depth),
            world_from_view(Vec3::ZERO),
            lens(),
        );
        let mut encoder = device.create_command_encoder(&default());
        culled.encode(&kernel, &gpu_table, &mut encoder);
        culled.encode_occlusion(&kernel, &gpu_table, &mut encoder);
        queue.submit([encoder.finish()]);
        let read = culled.read(&device, &queue);
        let records_in = |regions: &[std::ops::Range<u32>], listed: &[ListedInstance]| {
            let mut records: Vec<u32> = regions
                .iter()
                .flat_map(|region| listed[region.start as usize..region.end as usize].iter())
                .map(|listed| listed.record)
                .collect();
            records.sort_unstable();
            records
        };
        assert_eq!(
            records_in(&read.commands, &read.listed),
            vec![first, first + 1, first + 2],
            "every instance listed at a drawn depth of {drawn_depth}"
        );
        assert_eq!(
            records_in(&read.kept_commands, &read.kept),
            kept,
            "the instances kept at a drawn depth of {drawn_depth}"
        );
    }
}

/// How far off the eye the prepass's depth lies in the occlusion contract.
const WALL: f32 = 40.0;
