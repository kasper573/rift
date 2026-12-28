//! What an area's scenery is made from beyond the area itself, told apart between the content it
//! stands and the content it comes to stand: so a change to a thing the area names is taken in by
//! what is made of that thing, and by nothing else.

use std::cell::OnceCell;
use std::collections::BTreeSet;
use std::ops::Bound;
use std::sync::Arc;

use bevy::platform::collections::HashSet;

use crate::core::content::over::fields_of;
use crate::core::content::{
    Content, ContentFile, ContentId, ContentScope, FileHash, FileHashes, ImageRef,
};
use crate::core::ground::{
    Heightfield, LiquidMap, LiquidSurface, MadeTerrains, PaintMap, PaintNames, WarmthMap,
};
use crate::core::math::Size;
use crate::core::units::Meters;
use crate::core::vfx::shader::ShaderUse;
use crate::systems::area::grounds::otherwise_at;
use crate::systems::area::material::MaterialId;
use crate::systems::area::prop::PropId;
use crate::systems::area::terrain::{Litter, PieceShape, TerrainId};
use crate::systems::area::weather::{Rainfall, Snowfall};
use crate::systems::area::{Area, AreaLight, WeatherDef};
use crate::systems::build::BuiltShape;
use crate::systems::liquid::LiquidId;

/// All of an area its scenery is made from. Whatever else an area holds is for play alone, or is
/// told the world each frame from the area itself.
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
    pub prop_kinds: BTreeSet<PropId>,
    pub built: Vec<&'a Arc<BuiltShape>>,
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
            regions: _,
            underfoot: _,
            wading: _,
            liquids_act: _,
            placed: _,
            by_origin: _,
            grown_missed: _,
            walks_missed: _,
            parts: _,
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
            prop_kinds: area.prop_kinds(),
            built: area.built_shapes().collect(),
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
    /// Those of them, and of the props the covers strew, whose model is another.
    pub models: HashSet<PropId>,
    /// The materials that look otherwise.
    pub materials: HashSet<MaterialId>,
    /// The terrains whose covers grow otherwise, come or go, by their place among the area's.
    pub covers: HashSet<usize>,
    /// Whether any of those covers grows on a terrain that goes by the number it did.
    pub grows_in_place: bool,
    pub liquids: bool,
    pub dome: bool,
    pub rain: bool,
    pub snow: bool,
}

impl MadeOtherwise {
    /// What `now`'s area is made from otherwise than `was`'s, whose props, materials and terrains
    /// go by the same ids, and what a scenery of `was` holds of it.
    pub(super) fn between(
        was: (&Content, &SceneryParts),
        now: (&Content, &SceneryParts),
        held: &Held,
    ) -> MadeOtherwise {
        let told = Told {
            was: Side::of(was.0),
            now: Side::of(now.0),
        };
        let (before, area) = (was.1, now.1);
        let strewn = |content: &Content, terrains: &[TerrainId]| -> BTreeSet<PropId> {
            litters(content, terrains).flat_map(strewn_by).collect()
        };
        let mut stood = before.prop_kinds.clone();
        stood.extend(&held.props);
        stood.retain(|prop| told.was.row(*prop).is_some() && told.now.row(*prop).is_some());
        let grown = &strewn(was.0, before.terrains) & &strewn(now.0, area.terrains);
        let models: HashSet<PropId> = (stood.iter().chain(&grown).copied())
            .filter(|prop| !told.same_model(*prop))
            .collect();
        // Each area's shapes are of the kinds its own content has.
        let built = |content: &Content, shapes: &[&Arc<BuiltShape>]| -> BTreeSet<MaterialId> {
            let shapes = shapes.iter();
            shapes.flat_map(|shape| shape.materials(content)).collect()
        };
        let dressing = stood.iter();
        let dressing = dressing.flat_map(|prop| prop.get(now.0).materials.values().copied());
        let materials: HashSet<MaterialId> = dressing
            .chain(built(was.0, &before.built))
            .chain(built(now.0, &area.built))
            .chain(held.materials.iter().copied())
            .collect::<BTreeSet<_>>()
            .into_iter()
            .filter(|material| !told.same_material(*material))
            .collect();
        let props = stood
            .into_iter()
            .filter(|prop| {
                let mut dressed = prop.get(now.0).materials.values();
                dressed.any(|material| materials.contains(material))
                    || models.contains(prop)
                    || !told.same_row(*prop, *prop)
            })
            .collect();
        let covers = (0..before.terrains.len().max(area.terrains.len()))
            .filter(|slot| {
                let (was, now) = (before.terrains.get(*slot), area.terrains.get(*slot));
                let mut strewn = now.into_iter().flat_map(|now| {
                    litters(told.now.content, std::slice::from_ref(now)).flat_map(strewn_by)
                });
                !told.same_cover(was, now) || strewn.any(|prop| models.contains(&prop))
            })
            .collect::<HashSet<usize>>();
        let moved = renumbered((was.0, before.terrains), (now.0, area.terrains));
        let stays = |slot: &usize| u8::try_from(*slot).is_ok_and(|slot| !moved.contains(slot));
        let ((was_rain, was_snow), (rain, snow)) = (falling(before.weather), falling(area.weather));
        MadeOtherwise {
            props,
            models,
            materials,
            grows_in_place: covers.iter().any(stays),
            covers,
            liquids: !told.same_liquids(before.liquids, area.liquids),
            dome: !told.same_drawing(before.light.dome_drawn(), area.light.dome_drawn()),
            rain: !told.same_fall(was_rain, rain),
            snow: !told.same_fall(was_snow, snow),
        }
    }
}

/// The numbers a paint names another terrain by among `now`'s than among `was`'s, or only one of the two
/// names any by.
pub(super) fn renumbered(
    was: (&Content, &[TerrainId]),
    now: (&Content, &[TerrainId]),
) -> PaintNames {
    let paths = |(content, terrains): (&Content, &[TerrainId])| -> Vec<String> {
        let paths = terrains.iter().map(|terrain| terrain.path(content));
        paths.map(ToOwned::to_owned).collect()
    };
    otherwise_at(&paths(now), &paths(was))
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
            .range::<_, str>((Bound::Included(file), Bound::Excluded(past.as_str())))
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

    /// Whether what grows close to the ground of the two terrains is one cover: no terrain grows
    /// none.
    fn same_cover(&self, was: Option<&TerrainId>, now: Option<&TerrainId>) -> bool {
        let was = was.and_then(|was| Some((*was, was.get(self.was.content).litter.as_ref()?)));
        let now = now.and_then(|now| Some((*now, now.get(self.now.content).litter.as_ref()?)));
        match (was, now) {
            (Some((was, before)), Some((now, after))) => {
                self.same_row(was, now)
                    && self.same_drawing(Some(&before.drawn_by), Some(&after.drawn_by))
            }
            (None, None) => true,
            _ => false,
        }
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
