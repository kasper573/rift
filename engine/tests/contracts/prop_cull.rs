use std::collections::{HashMap, HashSet};
use std::f32::consts::FRAC_PI_2;

use bevy::camera::primitives::{Aabb, CUBE_MAP_FACES, CubemapFrusta, Frustum, Sphere};
use bevy::camera::{CameraProjection, OrthographicProjection, PerspectiveProjection};
use bevy::light::update_point_light_frusta;
use bevy::math::Affine3A;
use bevy::math::proj::perspective_infinite_reverse;
use bevy::prelude::*;
use bevy::render::render_resource::{
    BufferUsages, Extent3d, TexelCopyBufferLayout, TextureDescriptor, TextureDimension,
    TextureFormat, TextureUsages,
};
use bevy::render::renderer::{RenderDevice, RenderQueue};
use bevy::render::view::{ExtractedView, RetainedViewEntity};
use bevy::shape::{HalfSpace, ViewFrustum};
use engine::core::ground::GroundSize;
use engine::core::math::{Pos, Rng};
use engine::core::render::camera::Lens;
use engine::core::render::world::gpu::arena::{
    ChunkPlaced, ColorVariety, GpuChunk, Housed, InstanceArena, InstanceChange, InstanceRecord,
    LevelRange, ModelKey, ModelSize, PartMaterial, PartRanges, PlacedModel, PropInChunk,
};
use engine::core::render::world::gpu::clearing::{self, BodySpan};
use engine::core::render::world::gpu::cull::{
    BAND_PIXELS, CullKernel, CullReadback, CullView, DrawTable, DrawnProp, GpuDrawTable,
    IMPOSTOR_PIXELS, ListedInstance, ShadowLight, ViewCull, anchors_buffer, lit_frustum,
    seen_chunks,
};
use engine::core::render::world::gpu::impostor::{AtlasKey, ImpostorKeys, atlas_key};
use engine::core::render::world::gpu::kept::KeptBuffer;
use engine::core::render::world::gpu::slab::{SLABS, Slab};
use engine::core::render::world::lod::SPLIT_SHARE;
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
/// How far a lift moves in the frame culled.
const STEP: f32 = 0.25;

/// The GPU draws a scenery's props as a reference culler on the CPU would: every instance whose
/// model's sphere reaches into the view's frustum, those smaller than the grain thinned by their
/// seeds and grown to make up for the rest, down to none of those under a pixel, each part at
/// the coarsest level straying by no more than a pixel, listed in that level's command once for
/// each part, and nothing of a prop whose model isn't on the GPU. An instance of a prop that
/// fades is drawn clearing where it hides the camera's subject; one whose box the eye stands in,
/// which hides the whole picture, isn't drawn at all, unless it is part of a building, whose
/// walls stand round an eye inside it; every other one is drawn whole, clearing nothing. A view
/// framing its subject whole clears everything, whether its prop fades or not, but what holds the
/// eye or the subject. Of the building the subject stands in, what lies over the subject's storey
/// is drawn a step faded off. All of it holds the frame after the same view took in the whole
/// field.
#[test]
#[ignore = "needs a graphics card"]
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
            .insert(
                u64::from(chunk),
                &placed,
                model_id,
                ChunkPlaced {
                    anchor: ORIGIN,
                    shown: true,
                    strewn: false,
                },
            )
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
            .filter(|held| held.prop < MODELLED)
            .map(
                |&PropInChunk {
                     prop, instances, ..
                 }| {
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
                },
            )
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
#[ignore = "needs a graphics card"]
fn a_node_and_its_four_children_show_a_view_that_may_stand_either_the_same_props() {
    const GROUND: GroundSize = GroundSize {
        width: 1024,
        height: 1024,
    };
    const MOST: u32 = 8;
    const PINE: f32 = 4.0;
    let content = Game::new()
        .prop("pine", json!([]))
        .area(
            "forest",
            &Map::open(GROUND.width as usize, GROUND.height as usize),
            json!([{
                "type": "place",
"outlines": [testkit::box_border([12.0, 12.0, 1000.0, 1000.0])],
"scatter": { "props": [path("prop", "pine")], "per_square_meter": 0.00049, "size": [0.6, 1.4], "seed": 5 },
            }]),
        )
        .edit("terrain", testkit::TURF, |turf| {
            turf["stands"] = json!([{
                "props": [{ "prop": path("prop", "pine") }],
                "per_square_meter": 0.05,
                "size": [0.6, 1.4],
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
            (forest.laid(), testkit::off()),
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
            housed: Housed::NOWHERE,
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
            material: PartMaterial::Gltf(None),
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
        .insert(
            0,
            records,
            model_id,
            ChunkPlaced {
                anchor: ORIGIN,
                shown: true,
                strewn: false,
            },
        )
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
    let anchors = anchors_buffer(None, (device, queue), &chunks, ORIGIN);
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
            anchors.buffer(),
            seen_chunks(&chunks, &table, &everywhere, &view, ORIGIN),
            view,
        );
        let mut encoder = device.create_command_encoder(&default());
        ViewCull::encode([(&culled, &gpu_table)], &kernel, &mut encoder);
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

/// What a view that clears clears where it hides the camera's subject: the props that fade; or
/// everything but what holds the eye or the subject, for a subject framed whole.
#[derive(Clone, Copy, Debug)]
enum Clears {
    Fading,
    Everything,
}

/// How far the subject reaches up and down from its middle, and out from its middle line.
const SUBJECT_SPAN: Vec3 = Vec3::Y;
const SUBJECT_GIRTH: f32 = 0.4;

/// The subject standing with its middle at `middle`.
fn subject_at(middle: Vec3) -> BodySpan {
    BodySpan {
        foot: middle - SUBJECT_SPAN,
        top: middle + SUBJECT_SPAN,
        girth: SUBJECT_GIRTH,
    }
}

/// How far the kernel's share of an instance in the subject's way may stray from the reference's,
/// for the GPU's rounding.
const IN_THE_WAY_STRAYS: f32 = 0.01;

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
            record.prop < MODELLED
                && fades(record.prop) == matches!(clears, Clears::Fading)
                && !lifted_off(record)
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
                shown_as(record, models, frustum_eye(), subject, clears),
                Some(Shown::Drawn { clears, .. }) if clears > 0.0
            );
            (drawn && cleared).then_some(subject)
        })
        .unwrap_or_else(|| {
            panic!(
                "an instance the reference draws clearing, to hide the camera's subject \
                 ({clears:?}, test seed {seed})"
            )
        });
    let (frustum, view) = camera(subject);
    let seen = seen_chunks(chunks, table, &frustum, &view, ORIGIN);
    let mut culled = ViewCull::new(device, gpu_table);
    let instances = slab.buffer().expect("the instances written");
    let anchors = anchors_buffer(None, (device, queue), chunks, ORIGIN);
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
        anchors.buffer(),
        seen_chunks(chunks, table, &everywhere, &overview, ORIGIN),
        overview,
    );
    let mut encoder = device.create_command_encoder(&default());
    ViewCull::encode([(&culled, gpu_table)], kernel, &mut encoder);
    queue.submit([encoder.finish()]);
    culled.update(
        device,
        queue,
        kernel,
        gpu_table,
        instances,
        shown.buffer().expect("the shares shown written"),
        anchors.buffer(),
        seen,
        {
            let cleared = view.clearing(subject_at(subject));
            match clears {
                Clears::Fading => cleared,
                Clears::Everything => cleared.clearing_everything(),
            }
        }
        .lifting(Housed::on(INSIDE.0, INSIDE.1), STEP),
    );
    let mut encoder = device.create_command_encoder(&default());
    ViewCull::encode([(&culled, gpu_table)], kernel, &mut encoder);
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
    let mut lifted = 0;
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
        let (expected, expected_clears, faded_in) =
            match shown_as(record, models, frustum_eye(), subject, clears) {
                None => continue,
                Some(Shown::Hidden) => {
                    hidden += u32::from(!expected.is_empty());
                    (Vec::new(), 0.0, 1.0)
                }
                Some(Shown::Drawn {
                    clears,
                    lifted: true,
                }) => {
                    lifted += u32::from(!expected.is_empty());
                    (expected, clears, 1.0 - STEP)
                }
                Some(Shown::Drawn {
                    clears,
                    lifted: false,
                }) => (expected, clears, 1.0),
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
            assert!(
                (got.in_the_way - expected_clears).abs() <= IN_THE_WAY_STRAYS
                    && (got.faded_in - faded_in).abs() < 1e-3,
                "instance {index} ({record:?}) clears and shows as the reference says, \
                 {expected_clears} and {faded_in} by its model without an impostor, not {} and \
                 {} ({clears:?}, test seed {seed})",
                got.in_the_way,
                got.faded_in
            );
        }
        cleared += u32::from(!expected.is_empty() && expected_clears > 0.0);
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
    assert!(
        lifted >= 1,
        "what of the building the subject stands in lies over it fades off the picture \
         ({clears:?}, test seed {seed})"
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

/// How the reference shows an instance in a view that clears.
enum Shown {
    /// Left out, for holding the eye.
    Hidden,
    /// Drawn, clearing where it hides the camera's subject as far as it stands in their way, and
    /// lifted off a step as what lies over the subject in the building it stands in or not.
    Drawn { clears: f32, lifted: bool },
}

/// How the reference shows `record` after one frame of a view that `clears` from all of it shown:
/// none where the eye or the subject lies too near the edge of its box for the GPU's rounding to
/// be sure to judge it alike.
fn shown_as(
    record: &InstanceRecord,
    models: &[PlacedModel],
    eye: Vec3,
    subject: Vec3,
    clears: Clears,
) -> Option<Shown> {
    let fading = fades(record.prop);
    let lifted = lifted_off(record);
    let Some(model) = models
        .get(record.prop as usize)
        .filter(|_| fading || matches!(clears, Clears::Everything))
    else {
        return Some(Shown::Drawn {
            clears: 0.0,
            lifted,
        });
    };
    let local_from_world = Transform::from_translation(Vec3::from_array(record.position))
        .with_rotation(Quat::from_rotation_y(record.yaw))
        .with_scale(Vec3::splat(record.scale))
        .to_matrix()
        .inverse();
    let from = local_from_world.transform_point3(eye);
    let to = [subject - SUBJECT_SPAN, subject, subject + SUBJECT_SPAN]
        .map(|point| local_from_world.transform_point3(point));
    let middle = Vec3::from(model.bounds.center);
    let half = Vec3::from(model.bounds.half_extents);
    let inside = |point: Vec3, grown: f32| {
        point.cmpge(middle - half - grown).all() && point.cmple(middle + half + grown).all()
    };
    let holds_the_eye = |grown: f32| inside(from, grown);
    let holds_the_subject = |grown: f32| to.iter().any(|&point| inside(point, grown));
    let margin = 1e-3 * (1.0 + half.max_element());
    let sure = |judged: &dyn Fn(f32) -> bool| judged(margin) == judged(-margin);
    if !sure(&holds_the_eye) || (!fading && !sure(&holds_the_subject)) {
        return None;
    }
    Some(
        if fading && holds_the_eye(0.0) && record.housed == Housed::NOWHERE {
            Shown::Hidden
        } else {
            Shown::Drawn {
                clears: if fading || !(holds_the_eye(0.0) || holds_the_subject(0.0)) {
                    clearing::in_the_way(
                        middle - half,
                        middle + half,
                        from,
                        subject_at(subject).in_frame(&Affine3A::from_mat4(local_from_world)),
                    )
                } else {
                    0.0
                },
                lifted,
            }
        },
    )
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
                    material: PartMaterial::Gltf(None),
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
        housed: match rng.rand_range(0..4) {
            0 => Housed::on(rng.rand_range(0..3), rng.rand_range(0..3) as u8),
            _ => Housed::NOWHERE,
        },
    }
}

/// The part of a building the subject of the view that clears stands in.
const INSIDE: (u32, u8) = (1, 1);

/// Whether `record` is of the building the view's subject stands in, over the subject's storey:
/// what the view lifts off.
fn lifted_off(record: &InstanceRecord) -> bool {
    (INSIDE.1 + 1..3).any(|storey| record.housed == Housed::on(INSIDE.0, storey))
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
        housed: Housed::NOWHERE,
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
#[ignore = "needs a graphics card"]
fn the_gpu_hands_a_prop_from_its_model_to_its_impostor_across_the_band() {
    let gpu = crate::gpu::exclusive();
    let (device, queue) = gpu.device();
    let model = PlacedModel {
        bounds: Aabb {
            center: Vec3::new(0.0, 1.0, 0.0).into(),
            half_extents: Vec3::ONE.into(),
        },
        parts: vec![PartRanges {
            material: PartMaterial::Gltf(None),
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
        housed: Housed::NOWHERE,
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
            .insert(
                chunk,
                records,
                model_id,
                ChunkPlaced {
                    anchor: cornered(),
                    shown,
                    strewn: false,
                },
            )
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
        chunk.contents.props.iter().map(
            |&PropInChunk {
                 prop, instances, ..
             }| {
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
                        impostor: Some(ImpostorKeys::of(atlas_of(prop), false)),
                        variety: ColorVariety::default(),
                    },
                )
            },
        )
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
    let anchors = anchors_buffer(None, (&device, &queue), &chunks, ORIGIN);
    culled.update(
        &device,
        &queue,
        &kernel,
        &gpu_table,
        slab.buffer().expect("the instances written"),
        shown.buffer().expect("the shares shown written"),
        anchors.buffer(),
        seen,
        view,
    );
    let mut encoder = device.create_command_encoder(&default());
    ViewCull::encode([(&culled, &gpu_table)], &kernel, &mut encoder);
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
            anchors.buffer(),
            seen,
            view.handing_over_at(2.0 * IMPOSTOR_PIXELS, focus),
        );
        let mut encoder = device.create_command_encoder(&default());
        ViewCull::encode([(&culled, &gpu_table)], &kernel, &mut encoder);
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
#[ignore = "needs a graphics card"]
fn a_lights_view_leaves_out_the_casters_whose_shadows_fall_short_of_it() {
    let gpu = crate::gpu::exclusive();
    let (device, queue) = gpu.device();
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
    let caster_at = |behind: f32, up: f32| {
        on_the_near_plane + toward_sun * (behind / toward_sun.dot(sun)) + Vec3::Y * up
    };
    let top = CASTER_TOP;
    let reach = top / sine;
    let hill = 10.0;
    let casters = Casters::standing(
        &device,
        &queue,
        &[
            caster_at(reach * 0.5, 0.0),
            caster_at(reach * 3.0, 0.0),
            caster_at(reach * 3.0, hill),
        ],
    );
    let listed = |view: CullView| casters.listed(&frustum, view);
    let at_the_rim = CullView::new(&frustum, eye, PIXELS_AT_A_METER, true, true);
    assert_eq!(
        listed(at_the_rim),
        vec![0, 1, 2],
        "a light at the horizon keeps every caster behind it"
    );
    assert_eq!(
        listed(at_the_rim.lit_from(sine, Meters(f64::from(lowest)))),
        vec![0, 2],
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
        vec![2],
        "a light whose shadows a camera sees casts only what throws its shadow into what the camera sees: the caster up the hill, whose long shadow reaches there, and not the near one, whose shadow ends short of it"
    );
}

/// A lamp's shadows are cast by what stands within its range alone, whichever way of it a caster
/// stands, off its corners too, and however the lamp is turned: past the range it lights nothing for a shadow to fall
/// on, so neither the props nor the pieces of ground there are drawn into its shadow maps. A sun
/// lights as far as its view sees, so the same casters all throw their shadows into it.
#[test]
#[ignore = "needs a graphics card"]
fn a_lamps_views_cast_only_what_stands_within_its_range() {
    let gpu = crate::gpu::exclusive();
    let (device, queue) = gpu.device();
    let range = Meters(12.0);
    let lamp_at = Vec3::new(40.0, 6.0, -25.0);
    let turned = Quat::from_rotation_y(0.7);
    let views = lamp_views(
        range,
        Transform::from_translation(lamp_at).with_rotation(turned),
    );
    let ways = [
        Vec3::X,
        Vec3::NEG_X,
        Vec3::Y,
        Vec3::NEG_Y,
        Vec3::Z,
        Vec3::NEG_Z,
    ];
    let stands: Vec<(Vec3, bool)> = ways
        .iter()
        .flat_map(|way| {
            [(0.5, true), (3.0, false), (40.0, false)]
                .map(|(share, within)| (lamp_at + *way * (share * range.0 as f32), within))
        })
        .collect();
    let corners = [-1.0, 1.0].into_iter().flat_map(|x| {
        [-1.0, 1.0]
            .into_iter()
            .flat_map(move |y| [-1.0, 1.0].map(|z| turned * Vec3::new(x, y, z).normalize()))
    });
    let stands: Vec<(Vec3, bool)> = stands
        .into_iter()
        .chain(corners.flat_map(|way| {
            [(0.5, true), (1.4, false)]
                .map(|(share, within)| (lamp_at + way * (share * range.0 as f32), within))
        }))
        .collect();
    let within: Vec<u32> = (0..)
        .zip(&stands)
        .filter_map(|(index, (_, within))| within.then_some(index))
        .collect();
    let spots: Vec<Vec3> = stands.iter().map(|(at, _)| *at).collect();
    let casters = Casters::standing(&device, &queue, &spots);
    let ground: Vec<Aabb> = spots
        .iter()
        .map(|at| Aabb::from_min_max(at - Vec3::new(2.0, 0.1, 2.0), at + Vec3::new(2.0, 0.1, 2.0)))
        .collect();
    let cast_into = |views: &[(ExtractedView, Frustum)], light: ShadowLight| {
        let mut props = HashSet::new();
        let mut pieces = HashSet::new();
        for (view, frustum) in views {
            let (culled, frustum) = CullView::casting(view, frustum, &light);
            props.extend(casters.listed(&frustum, culled));
            pieces.extend(
                (0..)
                    .zip(&ground)
                    .filter_map(|(index, piece)| culled.reaches(&frustum, piece).then_some(index)),
            );
        }
        let sorted = |held: HashSet<u32>| {
            let mut held: Vec<u32> = held.into_iter().collect();
            held.sort_unstable();
            held
        };
        (sorted(props), sorted(pieces))
    };

    let (props, pieces) = cast_into(&views, ShadowLight::Lamp { range });
    assert_eq!(props, within, "the props a lamp casts shadows of");
    assert_eq!(
        pieces, within,
        "the pieces of ground a lamp casts shadows of"
    );

    let overhead = sun_view_over(lamp_at, Meters(50.0 * range.0));
    let everywhere: Vec<u32> = (0..spots.len() as u32).collect();
    let (props, pieces) = cast_into(
        &[overhead],
        ShadowLight::Sun {
            floor: Meters(-50.0 * range.0),
            seen: None,
        },
    );
    assert_eq!(props, everywhere, "the props a sun casts shadows of");
    assert_eq!(
        pieces, everywhere,
        "the pieces of ground a sun casts shadows of"
    );
}

/// The six views that cast the shadows of a lamp of `range` standing at `stands`, one a face of
/// its shadow cube, and their frusta, as bevy lays them.
fn lamp_views(range: Meters, stands: Transform) -> Vec<(ExtractedView, Frustum)> {
    let lamp = PointLight {
        range: range.0 as f32,
        shadow_maps_enabled: true,
        ..default()
    };
    let clip_from_view = perspective_infinite_reverse(FRAC_PI_2, 1.0, lamp.shadow_map_near_z);
    let mut world = World::new();
    let lit = world
        .spawn((lamp, GlobalTransform::from(stands), ViewVisibility::VISIBLE))
        .id();
    world
        .run_system_cached(update_point_light_frusta)
        .expect("the lamp's frusta laid");
    let frusta = world.get::<CubemapFrusta>(lit).expect("the lamp's frusta");
    CUBE_MAP_FACES
        .iter()
        .zip(frusta.iter())
        .map(|(face, frustum)| {
            let faces =
                Transform::from_translation(stands.translation).looking_to(face.target, face.up);
            (shadow_view(faces, clip_from_view), *frustum)
        })
        .collect()
}

/// The view a sun straight over `middle` casts its shadows through, taking in `reach` round it,
/// and its frustum.
fn sun_view_over(middle: Vec3, reach: Meters) -> (ExtractedView, Frustum) {
    let reach = reach.0 as f32;
    let stands =
        Transform::from_translation(middle + Vec3::Y * reach).looking_to(Vec3::NEG_Y, Vec3::Z);
    let clip_from_view = OrthographicProjection {
        near: 0.0,
        far: 2.0 * reach,
        area: Rect::new(-reach, -reach, reach, reach),
        ..OrthographicProjection::default_3d()
    }
    .get_clip_from_view();
    let clip_from_world = clip_from_view * stands.to_matrix().inverse();
    let frustum = Frustum(ViewFrustum::from_clip_from_world(&clip_from_world));
    (shadow_view(stands, clip_from_view), frustum)
}

fn shadow_view(stands: Transform, clip_from_view: Mat4) -> ExtractedView {
    ExtractedView {
        retained_view_entity: RetainedViewEntity::new(Entity::PLACEHOLDER.into(), None, 0),
        clip_from_view,
        world_from_view: stands.into(),
        clip_from_world: None,
        target_format: TextureFormat::Depth32Float,
        viewport: UVec4::new(0, 0, SHADOW_SIDE, SHADOW_SIDE),
        color_grading: default(),
        invert_culling: false,
    }
}

const SHADOW_SIDE: u32 = 1024;

/// Casters a light's views list, each a block two metres across standing on its spot.
struct Casters<'a> {
    device: &'a RenderDevice,
    queue: &'a RenderQueue,
    kernel: CullKernel,
    table: DrawTable,
    gpu_table: GpuDrawTable,
    chunks: HashMap<u64, GpuChunk>,
    records: Slab,
    shown: Slab,
    anchors: KeptBuffer,
    first: u32,
}

/// How high a caster's top stands over its spot.
const CASTER_TOP: f32 = 2.0;

impl<'a> Casters<'a> {
    fn standing(device: &'a RenderDevice, queue: &'a RenderQueue, spots: &[Vec3]) -> Casters<'a> {
        let model = PlacedModel {
            bounds: Aabb {
                center: Vec3::new(0.0, CASTER_TOP / 2.0, 0.0).into(),
                half_extents: Vec3::ONE.into(),
            },
            parts: vec![PartRanges {
                material: PartMaterial::Gltf(None),
                first_vertex: 0,
                vertices: 100,
                levels: vec![LevelRange {
                    first_index: 0,
                    indices: 300,
                    strays: 0.0,
                }],
            }],
        };
        let casters: Vec<InstanceRecord> = spots
            .iter()
            .map(|at| InstanceRecord {
                position: at.to_array(),
                yaw: 0.0,
                scale: 1.0,
                prop: DRESSED_WITH_IMPOSTOR,
                seed: 0,
                lean: [0.0, 0.0],
                housed: Housed::NOWHERE,
            })
            .collect();
        let mut arena = InstanceArena::new(ROOM);
        let mut records = Slab::new("instances", BufferUsages::STORAGE, &SLABS);
        let Some(InstanceChange::Placed {
            anchor,
            offset,
            bytes,
            instances,
            capacity,
            contents,
            ..
        }) = arena
            .insert(
                0,
                &casters,
                model_id,
                ChunkPlaced {
                    anchor: ORIGIN,
                    shown: true,
                    strewn: false,
                },
            )
            .expect("room for the casters")
        else {
            panic!("the casters placed");
        };
        records.fit(device, queue, capacity);
        records.write(queue, offset, &bytes);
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
            chunk.contents.props.iter().map(
                |&PropInChunk {
                     prop, instances, ..
                 }| {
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
                },
            )
        }));
        let gpu_table = GpuDrawTable::new(device, queue, table.clone()).expect("a table to draw");
        let mut shown = Slab::new("instances shown", BufferUsages::STORAGE, &SLABS);
        shown.fit(device, queue, casters.len() as u64 * 4);
        shown.write(queue, 0, &1.0f32.to_le_bytes().repeat(casters.len()));
        Casters {
            device,
            queue,
            kernel: CullKernel::new(device),
            table,
            gpu_table,
            anchors: anchors_buffer(None, (device, queue), &chunks, ORIGIN),
            chunks,
            records,
            shown,
            first,
        }
    }

    /// The casters `view` lists through `frustum`, each by its place among the spots.
    fn listed(&self, frustum: &Frustum, view: CullView) -> Vec<u32> {
        let seen = seen_chunks(&self.chunks, &self.table, frustum, &view, ORIGIN);
        let mut culled = ViewCull::new(self.device, &self.gpu_table);
        culled.update(
            self.device,
            self.queue,
            &self.kernel,
            &self.gpu_table,
            self.records.buffer().expect("the instances written"),
            self.shown.buffer().expect("the shares shown written"),
            self.anchors.buffer(),
            seen,
            view,
        );
        let mut encoder = self.device.create_command_encoder(&default());
        ViewCull::encode([(&culled, &self.gpu_table)], &self.kernel, &mut encoder);
        self.queue.submit([encoder.finish()]);
        let read = culled.read(self.device, self.queue);
        let mut listed: Vec<u32> = read
            .commands
            .iter()
            .flat_map(|region| &read.listed[region.start as usize..region.end as usize])
            .map(|listed| listed.record - self.first)
            .collect();
        listed.sort_unstable();
        listed.dedup();
        listed
    }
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
        if table.impostors == command {
            Drawn::Impostor
        } else if table.proxies == command {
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
#[ignore = "needs a graphics card"]
fn the_lit_passes_leave_out_what_the_prepass_depth_hides() {
    let gpu = crate::gpu::exclusive();
    let (device, queue) = gpu.device();
    let model = PlacedModel {
        bounds: Aabb {
            center: Vec3::new(0.0, 1.0, 0.0).into(),
            half_extents: Vec3::ONE.into(),
        },
        parts: vec![PartRanges {
            material: PartMaterial::Gltf(None),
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
        housed: Housed::NOWHERE,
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
        .insert(
            0,
            &records,
            model_id,
            ChunkPlaced {
                anchor: ORIGIN,
                shown: true,
                strewn: false,
            },
        )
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
    let anchors = anchors_buffer(None, (&device, &queue), &chunks, ORIGIN);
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
            anchors.buffer(),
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
        ViewCull::encode([(&culled, &gpu_table)], &kernel, &mut encoder);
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
