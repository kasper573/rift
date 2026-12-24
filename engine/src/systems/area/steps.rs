//! What a thing does with places, the sky and what is seen, and the headings about them.

use std::borrow::Cow;
use std::collections::BTreeMap;

use schemars::{JsonSchema, Schema, SchemaGenerator, json_schema};
use serde::de::value::StrDeserializer;
use serde::de::{self, Deserializer, MapAccess};
use serde::ser::Serializer;
use serde::{Deserialize, Serialize};
use serde_with::skip_serializing_none;

use super::object::{Entered, Left, SteppedOff, StoodOn, Who as Crossing};
use super::query::{InArea, Inside, KnowsArea};
use super::script::{AREA_RUNNER, OBJECT_RUNNER, PLACED_RUNNERS, Place, Started};
use super::sky::{Clouds, During, Hour, Rain, TimeBegan, TimeShare, Wind};
use super::spawned::SpawnObject;
use super::transition::AreaDiscovered;
use super::vfx::{PlayVfx, VfxArg, VfxTarget};
use super::warp::{ReturnToSpawn, Warp, WarpToActor};
use super::weather::TimeOfDayName;
use super::{AreaDef, AreaId, PropId};
use crate::core::content::{ContentFile, SchemaMark, serial, table_of};
use crate::core::math::Rgba;
use crate::core::script::formula::{asking_words, plain_words};
use crate::core::script::steps::{failing_steps, headings};
use crate::core::script::{
    After, Arrow, Expr, FallsOn, Fill, Formula, Lowering, Mixed, NoHeading, Opened, REFUSED,
    RunnerKind, ScriptEvent, StepDef, Them, VariableType, Vocabulary, Who, Why, read_mixed,
};
use crate::core::vfx::{VfxDef, VfxId, VfxPart};
use crate::systems::area_instance::effect::LeaveInstance;
use crate::systems::npc::NPC_RUNNER;
use crate::systems::status::aspect::Activated;

pub fn scripting(vocabulary: &mut Vocabulary) {
    vocabulary
        .step::<ShowStep>("show")
        .step::<PlaceStep>("place")
        .step::<SendToStep>("send_to")
        .trigger::<WhenStarted>("when_started")
        .trigger::<WhenEntered>("when_entered")
        .trigger::<WhenLeft>("when_left")
        .trigger::<WhenTime>("when_time")
        .word::<InsideWord>("inside")
        .word::<KnowsAreaWord>("knows_area")
        .word::<RainWord>("rain")
        .word::<DuringWord>("during")
        .word::<TimeShareWord>("time_share")
        .word::<HourWord>("hour")
        .word::<WindWord>("wind")
        .word::<CloudsWord>("clouds")
        .takes::<AreaDef>("area")
        .takes::<VfxDef>("effect");
}

/// A place of the area by its name.
#[derive(JsonSchema, Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NamedPlace {
    pub place: String,
}

/// Where a step does something: a spot of an area, a place by its name, or what a formula gives.
#[derive(Clone)]
pub enum Where {
    Spot(Place),
    Named(NamedPlace),
    Formula(Formula),
}

impl From<Formula> for Where {
    fn from(formula: Formula) -> Where {
        Where::Formula(formula)
    }
}

const PLACE: &str = "place";

impl<'de> Mixed<'de> for Where {
    const EXPECTING: &'static str = "a spot of an area, a place by its name, or a formula";
    const FIELDS: &'static [&'static str] = &["area", "x", "y", "storey", PLACE];

    fn from_object<A: MapAccess<'de>>(map: Opened<A>) -> Result<Where, A::Error> {
        if map.first() == Some(PLACE) {
            map.whole().map(Where::Named)
        } else {
            map.whole().map(Where::Spot)
        }
    }
}

impl<'de> Deserialize<'de> for Where {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Where, D::Error> {
        read_mixed(deserializer)
    }
}

impl Serialize for Where {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match self {
            Where::Spot(place) => place.serialize(serializer),
            Where::Named(place) => place.serialize(serializer),
            Where::Formula(formula) => formula.serialize(serializer),
        }
    }
}

impl JsonSchema for Where {
    fn schema_name() -> Cow<'static, str> {
        Cow::Borrowed("Where")
    }

    fn json_schema(generator: &mut SchemaGenerator) -> Schema {
        let spot = Place::json_schema(generator);
        let named = generator.subschema_for::<NamedPlace>();
        let formula = generator.subschema_for::<Formula>();
        json_schema!({ "anyOf": [spot, named, formula] })
    }
}

impl Where {
    /// The place itself, for a step that takes nothing a formula works out.
    pub fn fixed(&self, cx: &mut Lowering) -> Fill<Place> {
        match self {
            Where::Spot(place) => Fill::Const(*place),
            Where::Named(named) => {
                cx.fault(
                    "wrong type",
                    format!(
                        "a spot of an area, not a place by its name: {}",
                        named.place
                    ),
                );
                Fill::Var { var: String::new() }
            }
            Where::Formula(formula) => Fill::Var {
                var: cx.input_named_by(formula, "a spot of an area, or an input that takes one"),
            },
        }
    }
}

#[skip_serializing_none]
#[derive(JsonSchema, Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EffectPlay {
    pub effect: VfxId,
    #[schemars(extend("default" = VfxPart::default()))]
    pub part: Option<VfxPart>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    #[schemars(transform = SchemaMark::ParamsOf.with("effect"))]
    pub params: BTreeMap<String, PlayParam>,
}

#[derive(JsonSchema, Clone, Debug, Serialize, Deserialize)]
#[serde(untagged)]
pub enum PlayParam {
    Color(
        #[serde(with = "serial::color")]
        #[schemars(schema_with = "serial::color::schema")]
        Rgba,
    ),
    Formula(Formula),
}

#[skip_serializing_none]
#[derive(JsonSchema, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ShowStep {
    pub play: EffectPlay,
    pub at: Option<Formula>,
    pub from: Option<Formula>,
    pub wait: Option<bool>,
}

impl StepDef for ShowStep {
    fn falls_on() -> Option<FallsOn> {
        Some(FallsOn::Them)
    }

    fn lower(&self, cx: &mut Lowering, after: After) -> After {
        let at = self.at.clone().map(Who);
        let on = cx.who(&at);
        let site = match &self.from {
            None => VfxTarget::Place,
            Some(from) => {
                let from = cx.formula(from);
                VfxTarget::Path {
                    from: (!cx.is_subject(&from)).then_some(from),
                }
            }
        };
        let params = self.play.params.iter().map(|(name, param)| {
            let arg = match param {
                PlayParam::Color(color) => VfxArg::Color(*color),
                PlayParam::Formula(formula) => VfxArg::Expr(cx.formula(formula)),
            };
            (name.clone(), arg)
        });
        let effect = PlayVfx {
            effect: self.play.effect,
            on,
            site,
            params: params.collect(),
            part: self.play.part.clone().unwrap_or_default(),
            wait: self.wait.unwrap_or(false),
            next: Arrow::default(),
        };
        cx.effect(effect, &after)
    }
}

failing_steps! {
    PlaceStep { prop: PropId, at: Option<Formula> } falls on Them fails [(REFUSED, Why::Refused)]
        => |step, cx| SpawnObject {
            prop: step.prop,
            at: cx.who(&step.at.clone().map(Who)),
            next: Arrow::default(),
            refused: Arrow::default(),
        };
}

/// Where someone is sent.
#[derive(Clone)]
pub enum Destination {
    Where(Where),
    /// Where characters arrive.
    Arrival,
    /// Out of the instance they are in.
    WayOut,
}

const ARRIVAL: &str = "arrival";
const WAY_OUT: &str = "way_out";

impl From<Formula> for Destination {
    fn from(formula: Formula) -> Destination {
        Destination::Where(Where::Formula(formula))
    }
}

impl<'de> Mixed<'de> for Destination {
    const EXPECTING: &'static str = "a spot of an area, `arrival`, `way_out` or a formula";
    const FIELDS: &'static [&'static str] = Where::FIELDS;

    fn from_text<E: de::Error>(text: &str) -> Result<Destination, E> {
        match text {
            ARRIVAL => Ok(Destination::Arrival),
            WAY_OUT => Ok(Destination::WayOut),
            _ => Err(E::unknown_variant(text, &[ARRIVAL, WAY_OUT])),
        }
    }

    fn from_object<A: MapAccess<'de>>(map: Opened<A>) -> Result<Destination, A::Error> {
        Where::from_object(map).map(Destination::Where)
    }
}

impl<'de> Deserialize<'de> for Destination {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Destination, D::Error> {
        read_mixed(deserializer)
    }
}

impl Serialize for Destination {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match self {
            Destination::Where(place) => place.serialize(serializer),
            Destination::Arrival => serializer.serialize_str(ARRIVAL),
            Destination::WayOut => serializer.serialize_str(WAY_OUT),
        }
    }
}

impl JsonSchema for Destination {
    fn schema_name() -> Cow<'static, str> {
        Cow::Borrowed("Destination")
    }

    fn json_schema(generator: &mut SchemaGenerator) -> Schema {
        let place = generator.subschema_for::<Where>();
        json_schema!({ "anyOf": [{ "type": "string", "enum": [ARRIVAL, WAY_OUT] }, place] })
    }
}

#[skip_serializing_none]
#[derive(JsonSchema, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SendToStep {
    #[schemars(transform = SchemaMark::Lacked.with("a place"))]
    pub to: Destination,
    pub who: Option<Who>,
}

impl StepDef for SendToStep {
    fn falls_on() -> Option<FallsOn> {
        Some(FallsOn::Them)
    }

    fn lower(&self, cx: &mut Lowering, after: After) -> After {
        let who = cx.who(&self.who);
        let next = Arrow::default();
        match &self.to {
            Destination::Arrival => cx.effect(ReturnToSpawn { who, next }, &after),
            Destination::WayOut => cx.effect(LeaveInstance { who, next }, &after),
            Destination::Where(Where::Formula(to))
                if cx.input_type(to) != Some(VariableType::Place) =>
            {
                let to = cx.formula(to);
                cx.effect(WarpToActor { who, to, next }, &after)
            }
            Destination::Where(place) => {
                let to = place.fixed(cx);
                cx.effect(Warp { who, to, next }, &after)
            }
        }
    }
}

headings! {
    WhenStarted {}
        them |_owner| Them::Nobody;
        answers |_held, at| if PLACED_RUNNERS.contains(&at.owner) {
            Ok(ScriptEvent::new(Started {}))
        } else {
            crate::systems::status::steps::of_aspect(at, Activated {})
        };
    WhenEntered { who: Option<Crossing>, first: Option<bool>, place: Option<String> }
        them |_owner| Them::Subject;
        answers |held, at| {
            let by = held.who.unwrap_or(Crossing::Characters);
            match (at.owner, held.first.unwrap_or(false), &held.place) {
                (OBJECT_RUNNER | AREA_RUNNER, false, None) => {
                    Ok(ScriptEvent::new(Entered { by }))
                }
                (AREA_RUNNER, true, None) if by == Crossing::Characters => {
                    Ok(ScriptEvent::new(AreaDiscovered {}))
                }
                (NPC_RUNNER, false, Some(place)) => Ok(ScriptEvent::new(StoodOn {
                    by,
                    object: place.clone(),
                })),
                (NPC_RUNNER, false, None) => Err(NoHeading::Needs("a place")),
                _ => Err(NoHeading::NotHere),
            }
        };
    WhenLeft { who: Option<Crossing>, place: Option<String> }
        them |_owner| Them::Subject;
        answers |held, at| {
            let by = held.who.unwrap_or(Crossing::Characters);
            match (at.owner, &held.place) {
                (OBJECT_RUNNER | AREA_RUNNER, None) => Ok(ScriptEvent::new(Left { by })),
                (NPC_RUNNER, Some(place)) => Ok(ScriptEvent::new(SteppedOff {
                    by,
                    object: place.clone(),
                })),
                (NPC_RUNNER, None) => Err(NoHeading::Needs("a place")),
                _ => Err(NoHeading::NotHere),
            }
        };
    WhenTime { time: TimeOfDayName }
        them |_owner| Them::Nobody;
        answers |held, at| only(at.owner, PLACED_RUNNERS, TimeBegan {
            time: held.time.clone(),
        });
}

/// The heading that answers `event`, for the owners it is raised for.
pub fn only(
    owner: RunnerKind,
    owners: &[RunnerKind],
    event: impl crate::core::script::EventDef,
) -> Result<ScriptEvent, NoHeading> {
    if owners.contains(&owner) {
        Ok(ScriptEvent::new(event))
    } else {
        Err(NoHeading::NotHere)
    }
}

/// A place of the area by its name, or an area by its path.
#[derive(Clone)]
pub enum PlaceOrArea {
    Place(String),
    Area(AreaId),
}

impl<'de> Deserialize<'de> for PlaceOrArea {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<PlaceOrArea, D::Error> {
        let text = String::deserialize(deserializer)?;
        if table_of(&text) == Some(AreaDef::TABLE) {
            AreaId::deserialize(StrDeserializer::new(&text)).map(PlaceOrArea::Area)
        } else {
            Ok(PlaceOrArea::Place(text))
        }
    }
}

impl Serialize for PlaceOrArea {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match self {
            PlaceOrArea::Place(name) => serializer.serialize_str(name),
            PlaceOrArea::Area(area) => area.serialize(serializer),
        }
    }
}

impl JsonSchema for PlaceOrArea {
    fn schema_name() -> Cow<'static, str> {
        Cow::Borrowed("PlaceOrArea")
    }

    fn json_schema(generator: &mut SchemaGenerator) -> Schema {
        let area = generator.subschema_for::<AreaId>();
        json_schema!({ "anyOf": [{ "type": "string" }, area] })
    }
}

asking_words! {
    InsideWord { place: PlaceOrArea } => |word, _cx, of| match &word.place {
        PlaceOrArea::Place(name) => Expr::query(Inside { of, object: name.clone() }),
        PlaceOrArea::Area(area) => Expr::query(InArea { of, area: *area }),
    };
    KnowsAreaWord { area: AreaId } => |word, _cx, of| Expr::query(KnowsArea { of, area: word.area });
    RainWord {} => |_word, _cx, of| Expr::query(Rain { of });
}

plain_words! {
    DuringWord { time: TimeOfDayName } => |word, _cx| Expr::query(During { time: word.time.clone() });
    TimeShareWord { time: TimeOfDayName } => |word, _cx| Expr::query(TimeShare {
        time: word.time.clone(),
    });
    HourWord {} => |_word, _cx| Expr::query(Hour {});
    WindWord {} => |_word, _cx| Expr::query(Wind {});
    CloudsWord {} => |_word, _cx| Expr::query(Clouds {});
}
