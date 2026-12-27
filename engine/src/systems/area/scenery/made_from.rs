//! What an area's scenery is made from beyond the area itself, told apart between the content it
//! stands and the content it comes to stand: so a change to a thing the area names is taken in by
//! what is made of that thing, and by nothing else.

use std::cell::OnceCell;
use std::collections::{BTreeSet, HashMap};
use std::ops::Bound;

use bevy::platform::collections::HashSet;

use crate::core::content::over::fields_of;
use crate::core::content::{
    Content, ContentFile, ContentId, ContentScope, FileHash, FileHashes, ImageRef,
};
use crate::core::ground::{
    Heightfield, LiquidMap, LiquidSurface, MadeTerrains, PaintMap, StoodOn, WarmthMap,
};
use crate::core::math::Size;
use crate::core::render::world::gpu::arena::Housed;
use crate::core::units::Meters;
use crate::core::vfx::shader::ShaderUse;
use crate::systems::area::carve::Carvings;
use crate::systems::area::material::MaterialId;
use crate::systems::area::prop::{PropId, PropPlacement, StrewClearing};
use crate::systems::area::snap::SnapSurfaces;
use crate::systems::area::stand::Stands;
use crate::systems::area::terrain::{Litter, PieceShape, TerrainId};
use crate::systems::area::weather::{Rainfall, Snowfall};
use crate::systems::area::{Area, AreaLight, LaidModule, PointLightDef, WeatherDef};
use crate::systems::build::{BuiltPieces, DoorLeaf};
use crate::systems::liquid::LiquidId;

/// All of an area its scenery is made from. Whatever else an area holds is for play alone, or is
/// told the world each frame from the area itself.
#[derive(Clone, Copy)]
pub(super) struct SceneryParts<'a> {
    pub size: Size<Meters>,
    pub terrains: &'a [TerrainId],
    pub liquids: &'a [LiquidId],
    pub heights: &'a Heightfield,
    pub paint: &'a PaintMap,
    pub made_terrains: &'a MadeTerrains,
    pub liquid: &'a LiquidSurface,
    pub liquid_map: &'a LiquidMap,
    pub warmth: &'a WarmthMap,
    pub light: &'a AreaLight,
    pub weather: &'a WeatherDef,
    pub stands: &'a Stands,
    pub strew_clearing: &'a StrewClearing,
    pub snap_surfaces: &'a SnapSurfaces,
    pub prop_kinds: &'a [PropId],
    pub sources: Sources<'a>,
    pub built: &'a BuiltPieces,
    pub lights: &'a [PointLightDef],
    pub acting: &'a [PropPlacement],
    pub stood_on: &'a StoodOn,
}

/// The modules that stand an area's props, and what each stands as beside what it says itself.
#[derive(Clone, Copy)]
pub(super) struct Sources<'a> {
    pub modules: &'a [LaidModule],
    pub housing: &'a [Housed],
    pub door_leaves: &'a HashMap<u32, DoorLeaf>,
    pub carvings: &'a Carvings,
}

impl<'a> SceneryParts<'a> {
    pub(super) fn of(area: &'a Area) -> SceneryParts<'a> {
        let Area {
            size,
            max_slope: _,
            bodies: _,
            terrains,
            liquids,
            heights,
            under: _,
            paint,
            made_terrains,
            liquid,
            liquid_map,
            rain: _,
            warmth,
            light,
            weather,
            air: _,
            safe: _,
            regions: _,
            fogs: _,
            soundscapes: _,
            stood: _,
            stands,
            grown_lately: _,
            strew_clearing,
            snap_surfaces,
            prop_kinds,
            prop_sources,
            prop_brought_by: _,
            prop_housing,
            // Files `prop_sources` by where they stand.
            sources_by_chunk: _,
            built,
            counted: _,
            prop_origins: _,
            lights,
            lit_by: _,
            light_origins: _,
            acting_origins: _,
            automatic: _,
            sounding: _,
            door_leaves,
            acting,
            underfoot: _,
            wading: _,
            afoot: _,
            stood_on,
            deck_steps: _,
            storeys: _,
            deck_rails: _,
            laid_blocks: _,
            laid_block_index: _,
            laid_faults: _,
            liquids_act: _,
            carvings,
            footprints: _,
            footprint_index: _,
            strewn_reach: _,
            fields: _,
            walk_cap: _,
            modules_by_chunk: _,
            spawners: _,
            spawner_index: _,
            populations: _,
            warps: _,
        } = area;
        SceneryParts {
            size: *size,
            terrains,
            liquids,
            heights,
            paint,
            made_terrains,
            liquid,
            liquid_map,
            warmth,
            light,
            weather,
            stands,
            strew_clearing,
            snap_surfaces,
            prop_kinds,
            sources: Sources {
                modules: prop_sources,
                housing: prop_housing,
                door_leaves,
                carvings,
            },
            built,
            lights,
            acting,
            stood_on,
        }
    }
}

/// What a scenery holds of the content it stands, whether its area still names it or a lot
/// standing on draws it yet.
#[derive(Default)]
pub(super) struct Held {
    pub props: HashSet<PropId>,
    pub materials: HashSet<MaterialId>,
}

/// Which of the things that two areas' sceneries are both made from are otherwise in the later.
pub(super) struct MadeOtherwise {
    /// The props that stand otherwise or are drawn otherwise.
    pub props: HashSet<PropId>,
    /// The materials that look otherwise.
    pub materials: HashSet<MaterialId>,
    /// The terrains whose covers grow otherwise, by their place among the area's.
    pub covers: HashSet<usize>,
    pub liquids: bool,
    pub dome: bool,
    pub rain: bool,
    pub snow: bool,
}

impl MadeOtherwise {
    /// What `now`'s area is made from otherwise than `was`'s, whose props, materials and terrains
    /// go by the same ids, and what a scenery of `was` holds of it: none where a model is another,
    /// or the blades that grow are of more or fewer kinds, which only a scenery stood anew takes
    /// in.
    pub(super) fn between(
        was: (&Content, &SceneryParts),
        now: (&Content, &SceneryParts),
        held: &Held,
    ) -> Option<MadeOtherwise> {
        let told = Told {
            was: Side::of(was.0),
            now: Side::of(now.0),
        };
        let (before, area) = (was.1, now.1);
        let strewn = |content: &Content, terrains: &[TerrainId]| -> BTreeSet<PropId> {
            litters(content, terrains).flat_map(strewn_by).collect()
        };
        let mut stood: BTreeSet<PropId> = before.prop_kinds.iter().copied().collect();
        stood.extend(&held.props);
        stood.retain(|prop| told.was.row(*prop).is_some() && told.now.row(*prop).is_some());
        let grown = &strewn(was.0, before.terrains) & &strewn(now.0, area.terrains);
        if (stood.iter().chain(&grown)).any(|prop| !told.same_model(*prop)) {
            return None;
        }
        let blades = |content: &Content, terrains: &[TerrainId]| -> usize {
            litters(content, terrains).map(blades_of).sum()
        };
        if blades(was.0, before.terrains) != blades(now.0, area.terrains) {
            return None;
        }
        // Each area's shapes are of the kinds its own content has.
        let built = |content: &Content, built: &BuiltPieces| -> BTreeSet<MaterialId> {
            let shapes = built.shapes();
            shapes.flat_map(|shape| shape.materials(content)).collect()
        };
        let dressing = stood.iter();
        let dressing = dressing.flat_map(|prop| prop.get(now.0).materials.values().copied());
        let materials: HashSet<MaterialId> = dressing
            .chain(built(was.0, before.built))
            .chain(built(now.0, area.built))
            .chain(held.materials.iter().copied())
            .collect::<BTreeSet<_>>()
            .into_iter()
            .filter(|material| !told.same_material(*material))
            .collect();
        let props = stood
            .into_iter()
            .filter(|prop| {
                let mut dressed = prop.get(now.0).materials.values();
                dressed.any(|material| materials.contains(material)) || !told.same_row(*prop, *prop)
            })
            .collect();
        let slots = before.terrains.iter().zip(area.terrains).enumerate();
        let covers = slots
            .filter(|(_, (was, now))| !told.same_cover(**was, **now))
            .map(|(slot, _)| slot)
            .collect();
        let ((was_rain, was_snow), (rain, snow)) = (falling(before.weather), falling(area.weather));
        Some(MadeOtherwise {
            props,
            materials,
            covers,
            liquids: !told.same_liquids(before.liquids, area.liquids),
            dome: !told.same_drawing(before.light.dome_drawn(), area.light.dome_drawn()),
            rain: !told.same_fall(was_rain, rain),
            snow: !told.same_fall(was_snow, snow),
        })
    }
}

/// Everything the scenery of an area of `parts` is drawn by, for `content` to have compiled.
pub(super) fn drawn_by<'a>(
    content: &'a Content,
    parts: SceneryParts<'a>,
) -> impl Iterator<Item = &'a ShaderUse> {
    let covers = litters(content, parts.terrains).map(|litter| &litter.drawn_by);
    let liquids = (parts.liquids.iter()).map(|liquid| &liquid.get(content).drawn_by);
    let rain = parts.weather.rain.iter().map(|rain| &rain.drawn_by);
    let snow = parts.weather.snow.iter().map(|snow| &snow.drawn_by);
    let dressing = (parts.prop_kinds.iter()).flat_map(|prop| prop.get(content).materials.values());
    let materials = dressing.filter_map(|material| material.get(content).drawn_by.as_ref());
    (covers.chain(liquids))
        .chain(parts.light.dome_drawn())
        .chain(rain)
        .chain(snow)
        .chain(materials)
}

/// What falls out of the sky as it is drawn: what draws it, on shells how far off the eye.
type FallDrawn<'a> = (&'a ShaderUse, &'a [Meters]);

/// The rain and the snow of `weather` as they are drawn.
fn falling(weather: &WeatherDef) -> (Option<FallDrawn<'_>>, Option<FallDrawn<'_>>) {
    let WeatherDef {
        rain,
        snow,
        // What the sky does is told each frame, and lightning only lights it.
        spells: _,
        turns: _,
        patches: _,
        seed: _,
        lightning: _,
    } = weather;
    (rain.as_ref().map(rain_drawn), snow.as_ref().map(snow_drawn))
}

fn rain_drawn(rain: &Rainfall) -> FallDrawn<'_> {
    let Rainfall {
        drawn_by,
        shells,
        // Told each frame.
        slant: _,
        wets: _,
        dries: _,
        ripples: _,
        sounds: _,
    } = rain;
    (drawn_by, shells)
}

fn snow_drawn(snow: &Snowfall) -> FallDrawn<'_> {
    let Snowfall {
        drawn_by,
        shells,
        // Told each frame.
        below: _,
        mixes: _,
        settles: _,
        melts: _,
        cover: _,
        sounds: _,
    } = snow;
    (drawn_by, shells)
}

/// What grows close to the ground of each of `terrains`, of those something does on.
fn litters<'a>(
    content: &'a Content,
    terrains: &'a [TerrainId],
) -> impl Iterator<Item = &'a Litter> {
    (terrains.iter()).filter_map(|terrain| terrain.get(content).litter.as_ref())
}

/// The props whose copies `litter` strews.
fn strewn_by(litter: &Litter) -> impl Iterator<Item = PropId> {
    (litter.pieces().into_iter()).filter_map(|piece| match piece.shape {
        PieceShape::Prop(prop) => Some(prop),
        PieceShape::Blade(_) => None,
    })
}

/// How many kinds of blades `litter` grows.
fn blades_of(litter: &Litter) -> usize {
    (litter.pieces().iter())
        .filter(|piece| matches!(piece.shape, PieceShape::Blade(_)))
        .count()
}

/// Two contents told apart, the later made of the files the earlier was made of after some of
/// them changed.
struct Told<'c> {
    was: Side<'c>,
    now: Side<'c>,
}

struct Side<'c> {
    content: &'c Content,
    hashes: &'c FileHashes,
    /// What its ids are written as, once a row of it has to be told by what it says.
    scope: OnceCell<ContentScope>,
}

impl<'c> Side<'c> {
    fn of(content: &'c Content) -> Side<'c> {
        Side {
            content,
            hashes: content.built::<FileHashes>(),
            scope: OnceCell::new(),
        }
    }

    fn scope(&self) -> &ContentScope {
        self.scope.get_or_init(|| ContentScope::of(self.content))
    }

    /// What the content says of `id`: none where it has no such thing.
    fn row<Row: ContentFile>(&self, id: ContentId<Row>) -> Option<&'c Row> {
        self.content.table::<Row>().get(id)
    }

    /// What `file` and every part of it hold.
    fn holds(&self, file: &str) -> impl Iterator<Item = (&'c String, &'c FileHash)> {
        let hashes: &'c FileHashes = self.hashes;
        // After `file` itself, `file.…` beside it and `file/…` inside it comes the next character
        // above the separator.
        let past = format!("{file}0");
        (hashes.0)
            .range::<str, _>((Bound::Included(file), Bound::Excluded(past.as_str())))
            .filter(|(path, _)| {
                path.strip_prefix(file)
                    .is_some_and(|rest| rest.is_empty() || rest.starts_with(['/', '.']))
            })
            .collect::<Vec<_>>()
            .into_iter()
    }
}

impl Told<'_> {
    /// Whether `was` and `now` name one thing, which says the same in both.
    fn same_row<Row: ContentFile>(&self, was: ContentId<Row>, now: ContentId<Row>) -> bool {
        let (before, after) = (was.get(self.was.content), now.get(self.now.content));
        std::ptr::eq(before, after)
            || (was.path(self.was.content) == now.path(self.now.content)
                && fields_of(self.was.scope(), before) == fields_of(self.now.scope(), after))
    }

    /// Whether `file` and every part of it hold the same in both.
    fn same_file(&self, file: &str) -> bool {
        self.was.holds(file).eq(self.now.holds(file))
    }

    fn same_model(&self, prop: PropId) -> bool {
        let (was, now) = (prop.get(self.was.content), prop.get(self.now.content));
        let leaf = |def| super::instances::leaf_of(def);
        was.model_file() == now.model_file()
            && leaf(was) == leaf(now)
            && now.model_file().is_none_or(|file| self.same_file(file))
    }

    /// Whether `material` looks alike in both. One the later lacks draws nothing of it, and one
    /// the earlier lacks nothing was drawn in.
    fn same_material(&self, material: MaterialId) -> bool {
        let Some(def) = self.now.row(material) else {
            return true;
        };
        let Some(was) = self.was.row(material) else {
            return false;
        };
        let mut files = (def.picture.iter().chain(&def.relief))
            .chain(def.wear.iter().flat_map(|wear| [&wear.mask, &wear.mottle]))
            .map(ImageRef::as_str);
        self.same_row(material, material)
            && files.all(|file| self.same_file(file))
            && self.same_drawing(was.drawn_by.as_ref(), def.drawn_by.as_ref())
    }

    /// Whether what `was` and `now` are drawn by is one shader, filled alike.
    fn same_drawing(&self, was: Option<&ShaderUse>, now: Option<&ShaderUse>) -> bool {
        match (was, now) {
            (Some(was), Some(now)) => {
                let file = now.shader.path(self.now.content);
                was.shader.path(self.was.content) == file
                    && was.params == now.params
                    && self.same_file(file)
            }
            (None, None) => true,
            _ => false,
        }
    }

    /// Whether what falls out of the sky falls alike, on the same shells.
    fn same_fall(&self, was: Option<FallDrawn<'_>>, now: Option<FallDrawn<'_>>) -> bool {
        was.map(|(_, shells)| shells) == now.map(|(_, shells)| shells)
            && self.same_drawing(
                was.map(|(drawn_by, _)| drawn_by),
                now.map(|(drawn_by, _)| drawn_by),
            )
    }

    /// Whether what grows close to the ground of the two terrains is one cover.
    fn same_cover(&self, was: TerrainId, now: TerrainId) -> bool {
        let (before, after) = (was.get(self.was.content), now.get(self.now.content));
        let (Some(before), Some(after)) = (&before.litter, &after.litter) else {
            return before.litter.is_none() && after.litter.is_none();
        };
        self.same_row(was, now) && self.same_drawing(Some(&before.drawn_by), Some(&after.drawn_by))
    }

    fn same_liquids(&self, was: &[LiquidId], now: &[LiquidId]) -> bool {
        was.len() == now.len()
            && was.iter().zip(now).all(|(was, now)| {
                let (before, after) = (was.get(self.was.content), now.get(self.now.content));
                self.same_row(*was, *now)
                    && self.same_drawing(Some(&before.drawn_by), Some(&after.drawn_by))
            })
    }
}
