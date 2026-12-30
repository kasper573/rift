use std::sync::Arc;

use bevy::prelude::*;
use bevy::render::render_resource::{BufferDescriptor, BufferUsages};
use bevy::render::renderer::{RenderDevice, RenderQueue};
use engine::core::content::gltf::{ModelTop, Triangle};
use engine::core::geometry::corners;
use engine::core::ground::{
    Deck, GroundSize, Heightfield, LaidGround, LiquidSurface, MadeTerrains, PaintMap,
    SAMPLES_PER_METER, StoodOn, WarmthMap,
};
use engine::core::math::{Offset, Pos, Rect, Size};
use engine::core::render::WorldPlace;
use engine::core::render::world::gpu::grass::{
    Blade, BladeShape, GrassCell, GrassGround, GrassKernel, GrassPiece, GrassPieceKey, GrowingCell,
    SownCell,
};
use engine::core::render::world::lids::{GroundLids, StoodMass, StoodModel};
use engine::core::units::{GROUND_ORIGIN, Meters};
use engine::core::work::wait_for;
use testkit::HEIGHTS;

/// Wider than a cell and not a whole number of them, so a cell runs past the ground's edge.
const SIZE: GroundSize = GroundSize {
    width: 48,
    height: 40,
};
const GRASS: u8 = 3;
const PER_SQUARE_METER: f32 = 16.0;
const SIZES: (f32, f32) = (0.7, 1.3);
/// How far a blade's root may round, in meters.
const ROUNDING: f64 = 1e-4;

/// A cover's blades grow on the GPU from the ground they stand on alone: only where their terrain
/// paints it, about as thickly as the cover asks, each rooted on the ground and lit as it slopes
/// there, at its own size, tint and seed. The same ground grows the same blades again and another
/// seed scatters them anew, and the main world reserves room for exactly the blades the kernel
/// lays out, a cell running off the ground's edge too.
#[test]
#[ignore = "needs a graphics card"]
fn a_covers_blades_grow_on_the_gpu_where_its_terrain_paints_rooted_on_the_ground() {
    let seed = testkit::drawn_seed();
    let gpu = crate::gpu::exclusive();
    let (device, queue) = gpu.device();
    let heights = Heightfield::from_fn(SIZE, HEIGHTS, |column, row| {
        let (x, y) = (
            column as f64 / SAMPLES_PER_METER as f64,
            row as f64 / SAMPLES_PER_METER as f64,
        );
        Meters(x / 4.0 + (y / 3.0).sin())
    });
    let painted = |column: u32, row: u32| column < 70 && !(row / 8 + column / 8).is_multiple_of(3);
    let paint = PaintMap::from_fn(
        SIZE,
        |column, row| {
            if painted(column, row) { GRASS } else { 0 }
        },
    );
    let kernel = GrassKernel::new(&device);
    let cells: Vec<GrassCell> = (0..2)
        .flat_map(|row| (0..2).map(move |column| GrassCell { column, row }))
        .collect();
    let (warmth, made) = (WarmthMap::climates(SIZE), MadeTerrains::default());
    let liquid = LiquidSurface::new(SIZE, HEIGHTS);
    let laid = LaidGround {
        paint: &paint,
        heights: &heights,
        warmth: &warmth,
        liquid: &liquid,
        made: &made,
    };
    let open = GroundLids::of(Vec::new(), Vec::new(), StoodOn::default());
    let grown_of = |piece: &GrassPiece| {
        let sown = sown(&cells, laid, piece, &open);
        grow(&device, &queue, &kernel, &sown, piece)
    };

    let grown = grown_of(&piece(seed));
    let (columns, rows) = SIZE.paint_pixels();
    let painted_pixels = (0..rows)
        .flat_map(|row| (0..columns).map(move |column| (column, row)))
        .filter(|&(column, row)| painted(column, row))
        .count() as f64;
    let pixel = 1.0 / SAMPLES_PER_METER as f64;
    let wanted = painted_pixels * pixel * pixel * f64::from(PER_SQUARE_METER);
    assert!(
        (grown.blades.len() as f64 - wanted).abs() <= wanted * 0.05,
        "the painted ground grew {} blades, not about {wanted}",
        grown.blades.len()
    );
    assert!(
        grown
            .unfilled
            .iter()
            .all(|blade| *blade == Blade::default()),
        "the kernel lays out exactly the blades the main world made room for"
    );
    for blade in &grown.blades {
        let corner = cells[blade.anchor as usize].bounds().origin;
        let at = Pos::new(
            corner.x + f64::from(blade.root.x),
            corner.y + f64::from(blade.root.z),
        );
        let paints = |x: f64, y: f64| {
            let (column, row) = (
                ((x - GROUND_ORIGIN.x) / pixel).floor() as u32,
                ((y - GROUND_ORIGIN.y) / pixel).floor() as u32,
            );
            column < columns && row < rows && painted(column, row)
        };
        // A root is an f32 from its cell's corner: one drawn at the far end of its pixel rounds
        // onto the edge it shares with the next.
        assert!(
            [0.0, -ROUNDING].into_iter().any(|x| [0.0, -ROUNDING]
                .into_iter()
                .any(|y| paints(at.x + x, at.y + y))),
            "a blade at {at:?} grows where its terrain doesn't paint",
        );
        let ground = heights.whole(testkit::off()).height_at(at).0;
        assert!(
            (f64::from(blade.root.y) - ground).abs() < 1e-3,
            "a blade's root at {:?} stands off the ground at {ground}",
            blade.root
        );
        let slope = ground_normal(&heights, at);
        assert!(
            blade.normal.distance(slope) < 1e-3,
            "a blade is lit by {:?}, not by the ground's slope {slope:?}",
            blade.normal
        );
        assert!(
            (SIZES.0..=SIZES.1).contains(&blade.size)
                && (0.0..1.0).contains(&blade.tint)
                && (0.0..1.0).contains(&blade.seed)
                && blade.weight == 1.0,
            "a blade's own draws stand within their ranges: {blade:?}"
        );
    }
    let distinct = |of: fn(&Blade) -> f32| {
        grown
            .blades
            .iter()
            .map(|blade| (of(blade) * 1000.0) as u32)
            .collect::<std::collections::BTreeSet<_>>()
            .len()
    };
    assert!(
        distinct(|blade| blade.seed) > 900
            && distinct(|blade| blade.tint) > 900
            && distinct(|blade| blade.size) > 500
            && distinct(|blade| blade.yaw) > 900,
        "blades differ from one another in seed, tint, size and turn"
    );

    let again = grown_of(&piece(seed));
    assert_eq!(again.blades, grown.blades, "the same ground grows the same");
    let scattered = grown_of(&piece(seed.wrapping_add(1)));
    assert_ne!(
        scattered
            .blades
            .iter()
            .map(|blade| blade.root)
            .collect::<Vec<_>>(),
        grown
            .blades
            .iter()
            .map(|blade| blade.root)
            .collect::<Vec<_>>(),
        "another seed scatters anew"
    );
}

/// No blade stands up through what lies low over the ground it grows on, a deck laid there or a
/// model standing there, nor in a wall, while one that ends under it, and every blade beside it,
/// in a yard walled round, right up to a tree's bark, among leaves or under what hangs higher than
/// it reaches, grows as it would with nothing there.
#[test]
#[ignore = "needs a graphics card"]
fn no_blade_stands_up_through_what_lies_over_the_ground() {
    let gpu = crate::gpu::exclusive();
    let (device, queue) = gpu.device();
    let heights = Heightfield::flat(SIZE, HEIGHTS);
    let paint = PaintMap::from_fn(SIZE, |_, _| GRASS);
    let (warmth, made) = (WarmthMap::climates(SIZE), MadeTerrains::default());
    let liquid = LiquidSurface::new(SIZE, HEIGHTS);
    let laid = LaidGround {
        paint: &paint,
        heights: &heights,
        warmth: &warmth,
        liquid: &liquid,
        made: &made,
    };
    let stretch = |x: f64, y: f64| Rect::new(Pos::new(x, y), Size::new(8.0, 6.0));
    let (low, among, high, slab, walled) = (
        stretch(2.0, 2.0),
        stretch(2.0, 12.0),
        stretch(2.0, 22.0),
        stretch(28.0, 12.0),
        stretch(28.0, 22.0),
    );
    let yard = Rect::new(Pos::new(30.0, 24.0), Size::new(3.0, 2.0));
    let ground = heights.whole(testkit::off()).height_at(slab.center()).0;
    let deck =
        |rect: Rect<Meters>, over: f64| Deck::level(corners(rect).to_vec(), Meters(ground + over));
    let half = Vec3::new(4.0, 0.0, 3.0);
    let [a, b, c, d] = [(-1.0, -1.0), (-1.0, 1.0), (1.0, 1.0), (1.0, -1.0)]
        .map(|(x, z)| half * Vec3::new(x, 0.0, z));
    let model = ModelTop::of(&[[a, b, c], [a, c, d]].map(|corners| Triangle {
        corners,
        normals: None,
        cut_out: false,
    }));
    let slab_at = WorldPlace::at(slab.center(), Meters(ground + 0.05));
    let trunk = Rect::new(Pos::new(17.7, 9.7), Size::new(0.6, 0.6));
    let tree_at = WorldPlace::at(trunk.center(), Meters(ground));
    let lids = GroundLids::of(
        vec![
            StoodModel::placed(&slab_at, Arc::new(model)),
            StoodModel::placed(&tree_at, Arc::new(tree(0.3, 5.0))),
        ],
        vec![StoodMass {
            rings: [walled, yard].map(|ring| corners(ring).to_vec()).to_vec(),
            low: Meters(ground - 0.1),
            high: Meters(ground + 3.0),
        }],
        StoodOn::of(
            vec![deck(low, 0.1), deck(among, 0.4), deck(high, 2.0)],
            None,
        ),
    );
    let kernel = GrassKernel::new(&device);
    let piece = piece(testkit::drawn_seed());
    let cells = [0, 1].map(|column| GrassCell { column, row: 0 });
    let grown_under = |lids: &GroundLids| {
        let sown = sown(&cells, laid, &piece, lids);
        grow(&device, &queue, &kernel, &sown, &piece)
    };

    let open = grown_under(&GroundLids::of(Vec::new(), Vec::new(), StoodOn::default()));
    let covered = grown_under(&lids);
    assert!(
        covered
            .unfilled
            .iter()
            .all(|blade| *blade == Blade::default()),
        "the main world makes room for exactly the blades that grow"
    );
    let at = |blade: &Blade| {
        let corner = cells[blade.anchor as usize].bounds().origin;
        Pos::new(
            corner.x + f64::from(blade.root.x),
            corner.y + f64::from(blade.root.z),
        )
    };
    let tall = |blade: &Blade| f64::from(piece.shape.height * blade.size);
    for blade in &covered.blades {
        let at = at(blade);
        assert!(
            !walled.contains(at) || yard.contains(at),
            "a blade stands in a wall at {at:?}"
        );
        let across = Offset::new(f64::from(blade.yaw.cos()), -f64::from(blade.yaw.sin()))
            * f64::from(piece.shape.width * blade.size / 2.0);
        assert_eq!(
            trunk.contains(at + across),
            trunk.contains(at - across),
            "a blade stands through the bark of a tree at {at:?}"
        );
        let ends_under = |over: f64| tall(blade) <= over + ROUNDING;
        assert!(
            !low.contains(at) && !slab.contains(at) && (!among.contains(at) || ends_under(0.4)),
            "a blade {} m tall stands up through what lies over {at:?}",
            tall(blade)
        );
    }
    // A blade at the edge of what lies over the ground may still reach under it.
    let edge = 0.2;
    let half_a_blade = f64::from(piece.shape.width * SIZES.1 / 2.0);
    let in_the_bark = |at: Pos<Meters>| {
        trunk.inflate(half_a_blade, half_a_blade).contains(at)
            && !trunk.inflate(-half_a_blade, -half_a_blade).contains(at)
    };
    let clear = |blade: &&Blade| {
        let at = at(blade);
        let beside = [low, among, slab]
            .iter()
            .all(|over| !over.inflate(edge, edge).contains(at));
        let off_the_wall =
            !walled.inflate(edge, edge).contains(at) || yard.inflate(-edge, -edge).contains(at);
        (beside && off_the_wall && !in_the_bark(at))
            || (among.contains(at) && tall(blade) < 0.4 - ROUNDING)
    };
    let kept: Vec<&Blade> = open.blades.iter().filter(clear).collect();
    assert!(kept.iter().any(|blade| high.contains(at(blade))));
    assert!(kept.iter().any(|blade| among.contains(at(blade))));
    assert!(kept.iter().any(|blade| yard.contains(at(blade))));
    assert!(
        kept.iter()
            .any(|blade| trunk.inflate(0.1, 0.1).contains(at(blade)))
    );
    assert_eq!(
        covered.blades.iter().filter(clear).collect::<Vec<_>>(),
        kept
    );
}

/// A tree seen from above: a square trunk reaching `bark` to every side, under leaves hanging lower
/// than a blade stands for `leaves` to every side, each leaf cut out of its card.
fn tree(bark: f32, leaves: f32) -> ModelTop {
    let round = [(-1.0, -1.0), (-1.0, 1.0), (1.0, 1.0), (1.0, -1.0)];
    let square = |reach: f32, up: f32| round.map(|(x, z)| Vec3::new(x * reach, up, z * reach));
    let quad = |[a, b, c, d]: [Vec3; 4], cut_out: bool| {
        [[a, b, c], [a, c, d]].map(|corners| Triangle {
            corners,
            normals: None,
            cut_out,
        })
    };
    let (foot, top) = (square(bark, -0.2), square(bark, 3.0));
    let sides = (0..4).flat_map(|side| {
        let next = (side + 1) % 4;
        quad([foot[side], foot[next], top[next], top[side]], false)
    });
    let triangles: Vec<Triangle> = sides.chain(quad(square(leaves, 0.1), true)).collect();
    ModelTop::of(&triangles)
}

fn piece(seed: u64) -> GrassPiece {
    GrassPiece {
        key: GrassPieceKey {
            look: GRASS,
            nth: 0,
        },
        terrain: GRASS,
        piece: 2,
        seed,
        per_square_meter: PER_SQUARE_METER,
        size: SIZES,
        color: (
            LinearRgba::rgb(0.1, 0.4, 0.1),
            LinearRgba::rgb(0.4, 0.8, 0.3),
        ),
        shape: BladeShape {
            width: 0.06,
            height: 0.4,
        },
        material: Handle::default(),
    }
}

/// `piece` sown over each of `cells` of the ground `laid` lays, under `lids`.
fn sown(
    cells: &[GrassCell],
    laid: LaidGround,
    piece: &GrassPiece,
    lids: &GroundLids,
) -> Vec<SownCell> {
    let ground = |&cell: &GrassCell| wait_for(|off| GrassGround::of(cell, laid, off));
    (cells.iter().map(ground))
        .map(|ground| SownCell::of(ground, piece, lids))
        .collect()
}

/// What the kernel laid out of `piece` sown in some cells, each cell's blades after the last's: the
/// blades the main world made room for, and what lies past them.
struct Grown {
    blades: Vec<Blade>,
    unfilled: Vec<Blade>,
}

/// Room past the blades made room for, which the kernel must leave as it is.
const PAST: u64 = 64;

fn grow(
    device: &RenderDevice,
    queue: &RenderQueue,
    kernel: &GrassKernel,
    cells: &[SownCell],
    piece: &GrassPiece,
) -> Grown {
    let mut first = 0;
    let cells: Vec<GrowingCell> = cells
        .iter()
        .zip(0..)
        .map(|(sown, anchor)| {
            let growing = GrowingCell {
                sown,
                first,
                anchor,
            };
            first += sown.blades;
            growing
        })
        .collect();
    let buffer = device.create_buffer(&BufferDescriptor {
        label: Some("grown blades"),
        size: (u64::from(first) + PAST) * Blade::BYTES,
        usage: BufferUsages::STORAGE | BufferUsages::COPY_SRC,
        mapped_at_creation: false,
    });
    kernel.grow(device, queue, piece, &cells, &buffer);
    let mut blades = GrassKernel::read(device, queue, &buffer);
    let unfilled = blades.split_off(first as usize);
    Grown { blades, unfilled }
}

/// The ground's normal at `at`, from its heights half a sample either way.
fn ground_normal(heights: &Heightfield, at: Pos<Meters>) -> Vec3 {
    let step = 1.0 / SAMPLES_PER_METER as f64;
    let east = heights
        .whole(testkit::off())
        .height_at(Pos::new(at.x + step, at.y))
        .0
        - heights
            .whole(testkit::off())
            .height_at(Pos::new(at.x - step, at.y))
            .0;
    let south = heights
        .whole(testkit::off())
        .height_at(Pos::new(at.x, at.y + step))
        .0
        - heights
            .whole(testkit::off())
            .height_at(Pos::new(at.x, at.y - step))
            .0;
    Vec3::new(-east as f32, 2.0 * step as f32, -south as f32).normalize()
}
