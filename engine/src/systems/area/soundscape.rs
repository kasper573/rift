//! What an area sounds like for a listener in it: the loops its places, its terrains and its props
//! play, and its liquids.

use crate::core::content::SchemaMark;
use std::sync::Arc;

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::core::audio::mix::AudioCategory;
use crate::core::audio::soundscape::{
    SoundLayer, SoundSource, SoundscapeChannel, SoundscapeLayer, SoundscapeShape, SoundscapeZone,
};
use crate::core::content::{AudioRef, Content, RowCheck, serial};
use crate::core::math::{Pos, Rect, Size};
use crate::core::parts::{Asking, ScenePart};
use crate::core::units::Meters;
use crate::systems::area::ground_sound::{self, GroundHeard};
use crate::systems::area::laid_scene::AreaModules;
use crate::systems::area::prop::PropId;
use crate::systems::area::sky::SkyCondition;
use crate::systems::area::stood_things::own_props;
use crate::systems::area::terrain::TerrainId;
use crate::systems::area::{Area, Flattened, PropPlacement};
use crate::systems::liquid::sound::{self, LiquidHeard};

/// One sound that goes on: heard within `reach` of what plays it, at `volume` times its own.
#[derive(JsonSchema, Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
#[schemars(transform = crate::core::content::laid_as_value)]
pub struct SoundLoop {
    /// The loop that plays.
    pub sound: AudioRef,
    /// How loud it plays, 1 as loud as its clip.
    #[schemars(extend("default" = serial::one_f32()))]
    #[serde(
        default = "serial::one_f32",
        skip_serializing_if = "serial::is_one_f32"
    )]
    pub volume: f32,
    /// How far from what plays it, it fades to nothing.
    #[schemars(extend("default" = REACH))]
    #[serde(default = "reach", skip_serializing_if = "is_reach")]
    pub reach: Meters,
    /// What it gives way to: the sounds of one layer take each other's place.
    #[schemars(extend("default" = SoundLayer::default()))]
    #[serde(default, skip_serializing_if = "serial::is_default")]
    pub layer: SoundLayer,
    /// Where it sounds, from -1 left to 1 right.
    #[schemars(extend("default" = 0.0))]
    #[serde(default, skip_serializing_if = "serial::is_zero_f32")]
    pub pan: f32,
    /// How much of the sound is there under the sky, taking that share of its layer's power;
    /// all of it without one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(transform = SchemaMark::Blank.with("always"))]
    pub when: Option<SkyCondition>,
}

/// How far a sound carries that says nothing of it: a few steps, so one is heard where it is laid
/// and nowhere else.
const REACH: Meters = Meters(4.0);

fn reach() -> Meters {
    REACH
}

fn is_reach(reach: &Meters) -> bool {
    *reach == REACH
}

impl SoundLoop {
    /// Holds the sound at `pointer` to a reach within `nearest` and `farthest`.
    pub fn check(&self, pointer: &str, (nearest, farthest): (Meters, Meters), cx: &mut RowCheck) {
        cx.range(format!("{pointer}/volume"), self.volume, 0.0, 4.0, "volume");
        cx.range(
            format!("{pointer}/reach"),
            self.reach.0,
            nearest.0,
            farthest.0,
            "m",
        );
        cx.range(format!("{pointer}/pan"), self.pan, -1.0, 1.0, "pan");
    }

    /// The layer of a zone `source` sounds in that plays it, with `share` of it there.
    pub fn layer(&self, source: SoundSource, share: f32) -> SoundscapeLayer {
        SoundscapeLayer {
            channel: SoundscapeChannel {
                source,
                layer: self.layer,
            },
            share,
            src: self.sound.clone(),
            volume: self.volume,
            pan: self.pan,
            category: match self.layer {
                SoundLayer::Music => AudioCategory::Music,
                _ => AudioCategory::Ambience,
            },
        }
    }
}

/// Sounds of a place that reach alike, as they are heard over one of its outlines, each with its
/// place among the place's sounds.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct LaidSoundscape {
    pub sounds: Vec<(usize, SoundLoop)>,
    pub over: SoundOver,
    pub reach: Meters,
}

/// The ground a place is heard over.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub enum SoundOver {
    /// Inside a closed ring of points, fading out past it.
    #[serde(serialize_with = "outline")]
    Outline(Arc<[Pos<Meters>]>),
    /// All of the area, where the outlined places leave it room.
    WholeArea,
}

fn outline<S: serde::Serializer>(
    outline: &Arc<[Pos<Meters>]>,
    serializer: S,
) -> Result<S::Ok, S::Error> {
    serial::points(outline, serializer)
}

impl LaidSoundscape {
    /// The zone it sounds in over an area of `size`, each of its sounds as much there as `share`
    /// says of its `when`.
    pub fn zone(
        &self,
        size: Size<Meters>,
        share: impl Fn(Option<&SkyCondition>) -> f32,
    ) -> SoundscapeZone {
        SoundscapeZone {
            shape: match &self.over {
                SoundOver::Outline(border) => SoundscapeShape::Outline(border.clone()),
                SoundOver::WholeArea => SoundscapeShape::Rect(Rect::from_size(size)),
            },
            reach: self.reach,
            gives_way: self.over == SoundOver::WholeArea,
            layers: (self.sounds.iter())
                .map(|(_, sound)| sound.layer(PLACES, share(sound.when.as_ref())))
                .collect(),
        }
    }
}

/// What sounds in an area: the sounds of one of these on one layer give way to each other, and
/// nothing else does.
pub const PLACES: SoundSource = SoundSource(0);
pub const GROUND: SoundSource = SoundSource(1);
pub const PROPS: SoundSource = SoundSource(2);
pub const LIQUIDS: SoundSource = SoundSource(3);

/// The source each sound of the rain, and each of the snow, is by itself: the `nth` of those of
/// what falls.
pub fn falling(nth: usize) -> SoundSource {
    SoundSource(LIQUIDS.0 + 1 + nth as u32)
}

/// How far a listener steps before what is heard around them is read again.
pub const HEARD_ALIKE: Meters = Meters(1.0);

/// A prop of an area whose kind sounds, a placed one or one an object stands as.
#[derive(Debug, PartialEq)]
pub struct SoundingProp {
    pub placed: PropPlacement,
    reach: Meters,
}

impl ScenePart<AreaModules> for SoundingProp {
    fn of(_: &Arc<Flattened>, asking: &Asking<AreaModules, Self>) -> Vec<SoundingProp> {
        own_props(asking)
            .filter_map(|(_, placed)| {
                let sound = placed.prop.get(asking.content()).sound.as_ref()?;
                Some(SoundingProp {
                    placed: placed.clone(),
                    reach: sound.reach,
                })
            })
            .collect()
    }

    fn covers(&self) -> Option<Rect<Meters>> {
        Some(Rect::new(self.placed.at, Size::zero()).inflate(self.reach.0, self.reach.0))
    }
}

/// What is heard round a place of an area's places, its props, its ground and its liquids: read
/// once for as long as the listener stays within [`HEARD_ALIKE`] of where they were read for.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct HeardAround {
    pub places: Vec<LaidSoundscape>,
    pub props: Vec<PropPlacement>,
    pub ground: GroundHeard,
    pub liquids: Vec<LiquidHeard>,
}

impl HeardAround {
    pub fn of(area: &Area, content: &Content, at: Pos<Meters>) -> HeardAround {
        let spot = Rect::new(at, Size::zero()).inflate(HEARD_ALIKE.0, HEARD_ALIKE.0);
        let places = area.soundscapes().filter(|laid| match &laid.over {
            SoundOver::Outline(ring) => {
                let over = Rect::from_points(ring.iter().copied());
                over.inflate(laid.reach.0, laid.reach.0).intersects(&spot)
            }
            SoundOver::WholeArea => true,
        });
        let props = area.parts.near::<SoundingProp>(spot).into_iter();
        HeardAround {
            places: places.cloned().collect(),
            props: props.map(|(_, prop)| prop.placed.clone()).collect(),
            ground: ground_sound::ground_heard(area, content, at),
            liquids: sound::liquids_heard(area, content, at),
        }
    }
}

/// Every zone `area` sounds in for a listener who hears `around` of it, but for its rain and snow,
/// each sound that follows the sky as much there as `share` says of its `when`.
pub fn zones(
    area: &Area,
    content: &Content,
    around: &HeardAround,
    share: impl Fn(Option<&SkyCondition>) -> f32,
) -> Vec<SoundscapeZone> {
    sourced_zones(area, content, around, share)
        .into_iter()
        .map(|(_, zone)| zone)
        .collect()
}

/// Where `placed` sounds, if its kind does, as much as `share` says of its `when`.
pub fn prop_zone(
    content: &Content,
    placed: &PropPlacement,
    share: impl Fn(Option<&SkyCondition>) -> f32,
) -> Option<SoundscapeZone> {
    let sound = placed.prop.get(content).sound.as_ref()?;
    Some(SoundscapeZone {
        shape: SoundscapeShape::Rect(Rect::new(placed.at, Size::zero())),
        reach: sound.reach,
        gives_way: false,
        layers: vec![SoundscapeLayer {
            channel: SoundscapeChannel {
                source: PROPS,
                layer: SoundLayer::Background,
            },
            share: share(sound.when.as_ref()),
            src: sound.sound.clone(),
            volume: sound.volume,
            pan: 0.0,
            category: AudioCategory::Ambience,
        }],
    })
}

/// What makes a zone of an area sound.
#[derive(Clone, Debug, PartialEq)]
pub enum ZoneSource {
    /// A place, over one of its outlines or all of the area.
    Place(LaidSoundscape),
    /// A prop whose kind sounds, where it stands.
    Prop { prop: PropId, at: Pos<Meters> },
    /// A liquid, from the spot of it nearest the listener.
    Liquid(LiquidHeard),
    /// A terrain, by the share of the ground round the listener it covers.
    Ground { terrain: TerrainId, share: f32 },
}

/// [`zones`], each with what makes it sound: its places, the props heard round them, its liquids
/// from where they lie nearest and the ground round the listener.
pub fn sourced_zones(
    area: &Area,
    content: &Content,
    around: &HeardAround,
    share: impl Fn(Option<&SkyCondition>) -> f32,
) -> Vec<(ZoneSource, SoundscapeZone)> {
    let places = around.places.iter().map(|laid| {
        (
            ZoneSource::Place(laid.clone()),
            laid.zone(area.size, &share),
        )
    });
    let props = around.props.iter().filter_map(|placed| {
        let zone = prop_zone(content, placed, &share)?;
        let source = ZoneSource::Prop {
            prop: placed.prop,
            at: placed.at,
        };
        Some((source, zone))
    });
    let liquids = around.liquids.iter().filter_map(|heard| {
        Some((
            ZoneSource::Liquid(*heard),
            sound::liquid_zone(content, heard)?,
        ))
    });
    let ground = around.ground.0.iter().filter_map(|heard| {
        let source = ZoneSource::Ground {
            terrain: *area.terrains.get(heard.terrain)?,
            share: heard.share,
        };
        Some((
            source,
            ground_sound::ground_zone(area, content, heard, &share)?,
        ))
    });
    places.chain(props).chain(liquids).chain(ground).collect()
}
