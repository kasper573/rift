//! An outline that does only what is added to it: a name players read, safe ground, sounds, fog, a
//! scatter, steps.

use std::sync::Arc;

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use super::fog::{FogBank, FogShafts};
use super::object::{ObjectDef, ObjectShape};
use super::prop::{MAX_POLYGON_POINTS, Scatter, Strewn};
use super::sky::SkyCondition;
use super::soundscape::{LaidSoundscape, SoundLoop, SoundOver};
use super::terrain::MAX_SOUNDS;
use super::{LaidModule, SafeGround};
use crate::core::content::{RowCheck, SchemaMark, serial};
use crate::core::geometry::{boxed, corners};
use crate::core::math::{Pos, Rect, Rgb};
use crate::core::script::Behaviour;
use crate::core::script::steps::behaving;
use crate::core::units::Meters;
use crate::systems::interact::ThingUse;
use crate::systems::region::{self, MapIndicator, RegionDef, RegionInside};

/// How near and how far past its edge a place's sounds may fade out.
pub const NEAREST_HEARD: Meters = Meters(0.5);
pub const FARTHEST_HEARD: Meters = Meters(64.0);

behaving! {
/// Ground of an area, in one or more outlines or all of it, that does only what is added to it.
#[derive(JsonSchema, Clone, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AreaPlace {
    /// What steps, and what lies in the area, name it by. Players read it only as
    /// `shows_name` has them.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(transform = SchemaMark::Name.with(true))]
    #[schemars(transform = SchemaMark::Words.with(true))]
    #[schemars(transform = SchemaMark::Blank.with("no name"))]
    pub name: Option<String>,
    /// How players read its name; they never do without.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(transform = SchemaMark::Blank.with("players never read it"))]
    pub shows_name: Option<ShowsName>,
    /// Its pieces, touching or not; the whole area without any.
    #[schemars(with = "Vec<Vec<serial::PosRow>>")]
    #[serde(
        default,
        serialize_with = "serial::parts",
        deserialize_with = "serial::parts_from",
        skip_serializing_if = "Vec::is_empty"
    )]
    pub outlines: Vec<Vec<Pos<Meters>>>,
    /// The place it lies in, for the trail of names players read; the smallest whose name they
    /// read that holds it without.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(with = "Option<String>")]
    #[schemars(transform = SchemaMark::Blank.with("the smallest that holds it"))]
    pub inside: Option<RegionInside>,
    /// Whether the wild keep out of it.
    #[schemars(extend("default" = false))]
    #[serde(default, skip_serializing_if = "serial::is_false")]
    pub safe: bool,
    /// What is strewn over each of its outlines by itself: the first from the scatter's seed, the
    /// others from the seeds after it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scatter: Option<Scatter>,
    /// Where a piece of its scatter is left out.
    #[schemars(with = "Vec<serial::PosRow>")]
    #[serde(
        default,
        serialize_with = "serial::points",
        deserialize_with = "serial::points_from",
        skip_serializing_if = "Vec::is_empty"
    )]
    pub left_out: Vec<Pos<Meters>>,
    /// What is heard all over it, fading over each sound's reach past its edge.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[schemars(transform = SchemaMark::Unordered.with(true))]
    pub sounds: Vec<SoundLoop>,
    /// The fog that lies in it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fog: Option<PlaceFog>,
}
}

/// How players read a place's name.
#[derive(JsonSchema, Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ShowsName {
    /// On the map, inside its border.
    Border,
    /// On the map, beside a dot at its centre.
    Dot,
    /// On a sign that hangs over it.
    Sign,
}

impl ShowsName {
    pub fn on_map(self) -> Option<MapIndicator> {
        match self {
            ShowsName::Border => Some(MapIndicator::Border),
            ShowsName::Dot => Some(MapIndicator::Dot),
            ShowsName::Sign => None,
        }
    }
}

/// Fog lying over a place's boxes, as deep as `depth` over the lowest ground in each.
#[derive(JsonSchema, Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PlaceFog {
    /// How far something still shows through its thickest air, looking level.
    pub sight: Meters,
    /// How deep it lies over the lowest ground in each of the place's boxes.
    pub depth: Meters,
    /// How far in from its sides it thins out.
    #[schemars(extend("default" = 0.0))]
    #[serde(default, skip_serializing_if = "Meters::is_zero")]
    pub edge: Meters,
    /// How much nearer saturated air round the eye closes its sight in, as a share of the way.
    #[schemars(extend("default" = 0.0))]
    #[serde(default, skip_serializing_if = "serial::is_zero_f32")]
    pub moist_closer: f32,
    /// How much nearer a cloudburst round the eye closes its sight in, as a share of the way.
    #[schemars(extend("default" = 0.0))]
    #[serde(default, skip_serializing_if = "serial::is_zero_f32")]
    pub rain_closer: f32,
    /// How thick the air the sun's shafts show in stands, in dry air and in saturated.
    #[schemars(extend("default" = FogShafts::default()))]
    #[serde(default, skip_serializing_if = "serial::is_default")]
    pub shafts: FogShafts,
    /// The light the fog sheds under a dark sky, which has none to give it. Unused under the
    /// air, whose sky lights the fog.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(transform = SchemaMark::Blank.with("none"))]
    pub glow: Option<Rgb>,
    /// How thick it lies under the sky, of how thick it gets; as thick as it gets without one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(transform = SchemaMark::Blank.with("always"))]
    pub when: Option<SkyCondition>,
}

impl PlaceFog {
    fn over(&self, rect: Rect<Meters>) -> FogBank {
        FogBank {
            rect,
            sight: self.sight,
            depth: self.depth,
            edge: self.edge,
            moist_closer: self.moist_closer,
            rain_closer: self.rain_closer,
            shafts: self.shafts,
            glow: self.glow,
            when: self.when.clone(),
        }
    }

    fn check(&self, pointer: &str, cx: &mut RowCheck) {
        cx.at_least(format!("{pointer}/sight"), self.sight.0, 1.0, "metres");
        cx.range(
            format!("{pointer}/depth"),
            self.depth.0,
            0.5,
            2000.0,
            "metres deep over the lowest ground it lies over",
        );
        cx.at_least(format!("{pointer}/edge"), self.edge.0, 0.0, "metres");
        for (field, share) in [
            ("moist_closer", self.moist_closer),
            ("rain_closer", self.rain_closer),
        ] {
            cx.range(
                format!("{pointer}/{field}"),
                share,
                0.0,
                0.95,
                "of the way nearer",
            );
        }
        for (index, value) in [self.shafts.dry, self.shafts.moist].into_iter().enumerate() {
            cx.at_least(format!("{pointer}/shafts/{index}"), value, 0.0, "thick");
        }
    }
}

impl AreaPlace {
    /// Its name, where players read it on the map or on a sign.
    pub fn shown(&self) -> Option<(&str, ShowsName)> {
        Some((self.name.as_deref()?, self.shows_name?))
    }

    /// The points that place it on the ground.
    pub fn points_mut(&mut self) -> impl Iterator<Item = &mut Pos<Meters>> {
        self.outlines.iter_mut().flatten().chain(&mut self.left_out)
    }

    /// The box round all of it: none for one that is the whole area.
    pub fn bounds(&self) -> Option<Rect<Meters>> {
        (!self.outlines.is_empty())
            .then(|| Rect::from_points(self.outlines.iter().flatten().copied()))
    }

    /// What the area lays for each thing it carries, in an area whose ground spans `area`.
    pub(super) fn lowered(&self, area: Rect<Meters>) -> Vec<LaidModule> {
        let mut laid = Vec::new();
        let whole = self.outlines.is_empty();
        let outlines = if whole {
            vec![corners(area).to_vec()]
        } else {
            self.outlines.clone()
        };
        if let Some((name, shows)) = self.shown()
            && let Some(map_indicator) = shows.on_map()
        {
            laid.push(LaidModule::Region(RegionDef {
                name: name.to_owned(),
                inside: self.inside.clone(),
                borders: outlines.clone(),
                map_indicator,
            }));
        }
        if self.safe {
            laid.extend((outlines.iter()).map(|outline| {
                LaidModule::Safe(SafeGround {
                    bounds: Rect::from_points(outline.iter().copied()),
                    outline: outline.clone(),
                })
            }));
        }
        if let Some(fog) = &self.fog {
            let boxes = self.outlines.iter().filter_map(|outline| boxed(outline));
            laid.extend(boxes.map(|rect| LaidModule::Fog(fog.over(rect))));
        }
        if let Some(scatter) = &self.scatter {
            laid.extend((self.outlines.iter().zip(0..)).map(|(outline, nth)| {
                LaidModule::Strewn(Strewn {
                    scatter: Scatter {
                        seed: scatter.seed.wrapping_add(nth),
                        ..scatter.clone()
                    },
                    outline: outline.clone(),
                    left_out: self.left_out.clone(),
                })
            }));
        }
        for outline in &outlines {
            let mut reaches: Vec<Meters> = Vec::new();
            for sound in &self.sounds {
                if !reaches.contains(&sound.reach) {
                    reaches.push(sound.reach);
                }
            }
            laid.extend(reaches.into_iter().map(|reach| {
                LaidModule::Heard(LaidSoundscape {
                    sounds: (self.sounds.iter().enumerate())
                        .filter(|(_, sound)| sound.reach == reach)
                        .map(|(index, sound)| (index, sound.clone()))
                        .collect(),
                    over: if whole {
                        SoundOver::WholeArea
                    } else {
                        SoundOver::Outline(Arc::from(outline.as_slice()))
                    },
                    reach,
                })
            }));
        }
        let sign = self
            .shown()
            .filter(|(_, shows)| *shows == ShowsName::Sign)
            .map(|(name, _)| name.to_owned());
        let does = self.behaviour();
        if sign.is_some() || !(whole || does.is_empty()) {
            let one_box = match outlines.as_slice() {
                [only] => boxed(only),
                _ => None,
            };
            let shape = one_box.map_or_else(
                || ObjectShape::Outlines(outlines.clone().into()),
                ObjectShape::Rect,
            );
            laid.push(LaidModule::Object(ObjectDef {
                name: self.name.clone(),
                used: sign.map(ThingUse::titled),
                ..ObjectDef::over(
                    shape,
                    if whole {
                        Behaviour::default()
                    } else {
                        does.clone()
                    },
                )
            }));
        }
        if whole && !does.is_empty() {
            laid.push(LaidModule::Does(does));
        }
        laid
    }

    /// Holds the place at `pointer` to the rules it keeps alone.
    pub(super) fn check(&self, pointer: &str, cx: &mut RowCheck) {
        if let Some(name) = &self.name {
            cx.text(format!("{pointer}/name"), name, 1, 60);
        }
        let carries = self.shows_name.is_some()
            || self.safe
            || self.scatter.is_some()
            || !self.sounds.is_empty()
            || self.fog.is_some()
            || !self.behaviour().is_empty();
        if !carries {
            cx.error(
                pointer,
                "a place of nothing",
                "nothing but where it is",
                "A place does only what you add to it.",
            );
        }
        if !self.while_active.is_empty() {
            cx.error(
                format!("{pointer}/while_active"),
                "a place that holds a boost",
                "rows that last on a place",
                "A place can't hold a boost. Use When someone enters and a status.",
            );
        }
        if self.shows_name.is_some() && self.name.is_none() {
            cx.error(
                format!("{pointer}/name"),
                "shown without a name",
                "no name",
                "Players need a name to read.",
            );
        }
        if self.inside.is_some() && self.shows_name.is_none_or(|shows| shows.on_map().is_none()) {
            cx.error(
                format!("{pointer}/inside"),
                "a nameless place inside another",
                "a place whose name isn't on the map",
                "Only a place with its name on the map lies in another.",
            );
        }
        for (index, outline) in self.outlines.iter().enumerate() {
            let at = format!("{pointer}/outlines/{index}");
            cx.count(&at, outline.len(), 3, MOST_CORNERS, "corners");
            if outline.len() >= 3 && !region::encloses(outline) {
                cx.error(
                    &at,
                    "outline crosses itself",
                    format!("a ring of {} corners", outline.len()),
                    "The outline crosses itself.",
                );
            }
        }
        if let Some(scatter) = &self.scatter {
            let at = format!("{pointer}/scatter");
            scatter.check(&at, cx);
            if self.outlines.is_empty() {
                cx.error(
                    &at,
                    "a scatter over everything",
                    "no outline",
                    "Say where: scatter needs an outline.",
                );
            }
            for (index, outline) in self.outlines.iter().enumerate() {
                let strewn = Strewn {
                    scatter: scatter.clone(),
                    outline: outline.clone(),
                    left_out: Vec::new(),
                };
                cx.count(
                    format!("{pointer}/outlines/{index}"),
                    outline.len(),
                    0,
                    MAX_POLYGON_POINTS,
                    "corners round a scatter",
                );
                strewn.check_count(&format!("{pointer}/outlines/{index}"), cx);
            }
        }
        cx.count(
            format!("{pointer}/sounds"),
            self.sounds.len(),
            0,
            MAX_SOUNDS,
            "sounds",
        );
        for (index, sound) in self.sounds.iter().enumerate() {
            let at = format!("{pointer}/sounds/{index}");
            sound.check(&at, (NEAREST_HEARD, FARTHEST_HEARD), cx);
        }
        if let Some(fog) = &self.fog {
            let at = format!("{pointer}/fog");
            fog.check(&at, cx);
            let boxes = self.outlines.iter().all(|outline| {
                boxed(outline).is_some_and(|rect| rect.size.width >= 0.5 && rect.size.height >= 0.5)
            });
            if self.outlines.is_empty() || !boxes {
                cx.error(
                    &at,
                    "fog over no box",
                    "a place that isn't made of boxes",
                    "Fog takes boxes only.",
                );
            }
        }
    }
}

/// The most corners one outline of a place has: as many as the border of a country is drawn with.
const MOST_CORNERS: usize = 16_384;
