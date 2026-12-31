//! What a thing does with places, the sky and what is seen, and the triggers about them.

use std::borrow::Cow;
use std::collections::BTreeMap;
use std::ops::Deref;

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
use crate::core::script::formula::{asking_words, owner_words, plain_words};
use crate::core::script::steps::{failing_steps, plain_steps, triggers};
use crate::core::script::{
    Arrow, Entry, Expr, Fill, Formula, GroundFormula, HandedOn, Lowering, Mixed, NoTrigger, Opened,
    REFUSED, RunnerKind, Says, ScriptEvent, StepDef, StepGroup, UnableReason, VariableType,
    Vocabulary, WhoAnywhere, WhoAnywhereOrPlaceInput, WhoOrSpot, WordForm, WordSays, read_mixed,
};
use crate::core::vfx::{VfxDef, VfxId, VfxPart};
use crate::systems::area_instance::effect::LeaveInstance;
use crate::systems::item::ITEM_RUNNER;
use crate::systems::mount::MOUNT_RUNNER;
use crate::systems::npc::NPC_RUNNER;
use crate::systems::skill::SKILL_RUNNER;
use crate::systems::status::STATUS_EFFECT_RUNNER;
use crate::systems::status::aspect::Activated;

pub fn scripting(vocabulary: &mut Vocabulary) {
    vocabulary
        .step::<ShowStep>(
            "show",
            StepGroup::Show,
            Says::new(
                "Show an effect",
                "Draws the effect at someone or somewhere.",
                "*show* {play.effect} at {at}<, drawn from {from}><?wait , waiting for it>;;<{play.params}><{play.part}>",
            ),
        )
        .step::<PlaceStep>(
            "place",
            StepGroup::World,
            Says::new(
                "Place a prop",
                "Stands a prop in the world.",
                "*place* {prop} at {at}",
            ),
        )
        .step::<SendToStep>(
            "send_to",
            StepGroup::World,
            Says::new(
                "Send to",
                "Puts someone somewhere else.",
                "*send {who}* to {to}",
            ),
        )
        .trigger::<WhenStarted>(
            "when_started",
            Says::new("When it starts", "What it holds for begins.", "When it starts").on(&[(NPC_RUNNER, "When it appears"), (ITEM_RUNNER, "When put on")]),
        )
        .trigger::<WhenEntered>(
            "when_entered",
            Says::new(
                "When entered",
                "Someone steps in.",
                "When entered< · {place}>< · {who}><?first  · the first time>",
            ),
        )
        .trigger::<WhenLeft>(
            "when_left",
            Says::new(
                "When left",
                "Someone steps out.",
                "When left< · {place}>< · {who}>",
            ),
        )
        .trigger::<WhenTime>(
            "when_time",
            Says::new("At a time", "A time of day comes.", "At {time}"),
        )
        .word::<ThingWord>("thing", WordSays::new(WordForm::Bare, "The thing itself"))
        .word::<InsideWord>(
            "inside",
            WordSays::new(
                WordForm::call(&["place"]),
                "Whether someone stands in a place or an area",
            ),
        )
        .word::<KnowsAreaWord>(
            "knows_area",
            WordSays::new(
                WordForm::call(&["area"]),
                "Whether someone has been to an area",
            ),
        )
        .word::<RainWord>(
            "rain",
            WordSays::new(WordForm::call(&[]), "How hard it rains on someone, 0 to 1"),
        )
        .word::<DuringWord>(
            "during",
            WordSays::new(
                WordForm::call(&["time"]),
                "Whether it is that time of day",
            ),
        )
        .word::<TimeShareWord>(
            "time_share",
            WordSays::new(
                WordForm::call(&["time"]),
                "How much of that time has come, 0 to 1",
            ),
        )
        .word::<HourWord>("hour", WordSays::new(WordForm::Bare, "The hour of the day"))
        .word::<WindWord>(
            "wind",
            WordSays::new(WordForm::Bare, "From 0, calm, to 1, a gale"),
        )
        .word::<CloudsWord>(
            "clouds",
            WordSays::new(WordForm::Bare, "How much of the sky they cover, 0 to 1"),
        )
        .takes::<AreaDef>("area")
        .takes::<VfxDef>("effect");
}

/// A place of the area by its name.
#[derive(JsonSchema, Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NamedPlace {
    pub place: String,
}

/// Where a step does something: a spot of an area, a place by its name, or what a formula gives.
#[derive(Clone, PartialEq)]
pub enum Where<F> {
    Spot(Place),
    Named(NamedPlace),
    Formula(F),
}

impl<F> Where<F> {
    /// The spot of an area it states, where it states one.
    pub fn spot(&self) -> Option<Place> {
        match self {
            Where::Spot(spot) => Some(*spot),
            Where::Named(_) | Where::Formula(_) => None,
        }
    }
}

impl<F: From<Formula>> From<Formula> for Where<F> {
    fn from(formula: Formula) -> Where<F> {
        Where::Formula(formula.into())
    }
}

const PLACE: &str = "place";

impl<'de, F: From<Formula>> Mixed<'de> for Where<F> {
    const EXPECTING: &'static str = "a spot of an area, a place by its name, or a formula";
    const FIELDS: &'static [&'static str] = &["area", "x", "y", "storey", PLACE];

    fn from_object<A: MapAccess<'de>>(map: Opened<A>) -> Result<Where<F>, A::Error> {
        if map.first() == Some(PLACE) {
            map.whole().map(Where::Named)
        } else {
            map.whole().map(Where::Spot)
        }
    }
}

impl<'de, F: From<Formula>> Deserialize<'de> for Where<F> {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Where<F>, D::Error> {
        read_mixed(deserializer)
    }
}

impl<F: Serialize> Serialize for Where<F> {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match self {
            Where::Spot(place) => place.serialize(serializer),
            Where::Named(place) => place.serialize(serializer),
            Where::Formula(formula) => formula.serialize(serializer),
        }
    }
}

impl<F: JsonSchema> JsonSchema for Where<F> {
    fn schema_name() -> Cow<'static, str> {
        Cow::Owned(format!("Where_{}", F::schema_name()))
    }

    fn json_schema(generator: &mut SchemaGenerator) -> Schema {
        let spot = Place::json_schema(generator);
        let named = generator.subschema_for::<NamedPlace>();
        let formula = generator.subschema_for::<F>();
        json_schema!({ "anyOf": [spot, named, formula] })
    }
}

impl<F: Deref<Target = Formula>> Where<F> {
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
#[derive(JsonSchema, Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EffectPlay {
    pub effect: VfxId,
    #[schemars(extend("default" = VfxPart::default()))]
    pub part: Option<VfxPart>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    #[schemars(title = "Options")]
    #[schemars(transform = SchemaMark::ParamsOf.with("effect"))]
    pub params: BTreeMap<String, PlayParam>,
}

#[derive(JsonSchema, Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum PlayParam {
    Color(
        #[serde(with = "serial::color")]
        #[schemars(schema_with = "serial::color::schema")]
        Rgba,
    ),
    Formula(Formula),
}

plain_steps! {
    ShowStep {
        play: EffectPlay,
        #[schemars(transform = SchemaMark::Lacked.with("someone or somewhere"))]
        at: GroundFormula,
        from: Option<WhoOrSpot>,
        #[schemars(extend("default" = false))]
        wait: Option<bool>,
    } => |step, cx| {
        let on = cx.whom(&step.at);
        let site = match &step.from {
            None => VfxTarget::Place,
            Some(from) => VfxTarget::Path { from: cx.whom(from) },
        };
        let params = step.play.params.iter().map(|(name, param)| {
            let arg = match param {
                PlayParam::Color(color) => VfxArg::Color(*color),
                PlayParam::Formula(formula) => VfxArg::Expr(cx.formula(formula)),
            };
            (name.clone(), arg)
        });
        PlayVfx {
            effect: step.play.effect,
            on,
            site,
            params: params.collect(),
            part: step.play.part.clone().unwrap_or_default(),
            wait: step.wait.unwrap_or(false),
            next: Arrow::default(),
        }
    };
}

failing_steps! {
    PlaceStep {
        prop: PropId,
        #[schemars(transform = SchemaMark::Lacked.with("someone or somewhere"))]
        at: WhoOrSpot,
    } fails [(REFUSED, UnableReason::NoRoom)] => |step, cx| SpawnObject {
        prop: step.prop,
        at: cx.whom(&step.at),
        next: Arrow::default(),
        refused: Arrow::default(),
    };
}

/// Where someone is sent.
#[derive(Clone, PartialEq)]
pub enum Destination {
    Where(Where<WhoAnywhereOrPlaceInput>),
    /// Where characters arrive.
    Arrival,
    /// Out of the instance they are in.
    WayOut,
}

const ARRIVAL: &str = "arrival";
const WAY_OUT: &str = "way_out";

impl From<Formula> for Destination {
    fn from(formula: Formula) -> Destination {
        Destination::Where(formula.into())
    }
}

impl<'de> Mixed<'de> for Destination {
    const EXPECTING: &'static str = "a spot of an area, `arrival`, `way_out` or a formula";
    const FIELDS: &'static [&'static str] = <Where<WhoAnywhereOrPlaceInput>>::FIELDS;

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
        let place = generator.subschema_for::<Where<WhoAnywhereOrPlaceInput>>();
        json_schema!({ "anyOf": [{ "type": "string", "enum": [ARRIVAL, WAY_OUT] }, place] })
    }
}

#[derive(JsonSchema, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SendToStep {
    #[schemars(transform = SchemaMark::Lacked.with("a place"))]
    pub to: Destination,
    #[schemars(transform = SchemaMark::Lacked.with("someone"))]
    pub who: WhoAnywhere,
}

impl StepDef for SendToStep {
    fn lower(&self, cx: &mut Lowering) -> Entry {
        let who = cx.whom(&self.who);
        let next = Arrow::default();
        match &self.to {
            Destination::Arrival => cx.effect(ReturnToSpawn { who, next }),
            Destination::WayOut => cx.effect(LeaveInstance { who, next }),
            Destination::Where(Where::Formula(to))
                if cx.input_type(to) != Some(VariableType::Place) =>
            {
                let to = cx.formula(to);
                cx.effect(WarpToActor { who, to, next })
            }
            Destination::Where(place) => {
                let to = place.fixed(cx);
                cx.effect(Warp { who, to, next })
            }
        }
    }
}

/// What begins: a thing as it is placed in the world, and a state as it takes hold.
const BEGUN: &[RunnerKind] = &[
    OBJECT_RUNNER,
    NPC_RUNNER,
    AREA_RUNNER,
    ITEM_RUNNER,
    SKILL_RUNNER,
    STATUS_EFFECT_RUNNER,
    MOUNT_RUNNER,
];

/// What has ground others come onto and leave.
const CROSSED: &[RunnerKind] = &[OBJECT_RUNNER, AREA_RUNNER, NPC_RUNNER];

triggers! {
    WhenStarted {}
        of BEGUN,
        answers |_held, owner| Ok(if PLACED_RUNNERS.contains(&owner.kind) {
            ScriptEvent::new(Started {})
        } else {
            ScriptEvent::new(Activated {})
        });
    WhenEntered {
        #[schemars(extend("default" = "characters"))]
        who: Option<Crossing>,
        #[schemars(extend("default" = false))]
        first: Option<bool>,
        place: Option<String>,
    }
        of CROSSED,
        answers |held, owner| {
            let by = held.who.unwrap_or(Crossing::Characters);
            match (owner.kind, held.first.unwrap_or(false), &held.place) {
                (AREA_RUNNER, true, None) if by == Crossing::Characters => {
                    Ok(ScriptEvent::new(AreaDiscovered {}))
                }
                (AREA_RUNNER, true, None) => Err(NoTrigger::Unmeant("who")),
                (_, true, _) => Err(NoTrigger::Unmeant("first")),
                (NPC_RUNNER, false, Some(place)) => Ok(ScriptEvent::new(StoodOn {
                    by,
                    object: place.clone(),
                })),
                (NPC_RUNNER, false, None) => Err(NoTrigger::Needs("a place")),
                (_, false, Some(_)) => Err(NoTrigger::Unmeant("place")),
                (_, false, None) => Ok(ScriptEvent::new(Entered { by })),
            }
        },
        hands on |_owner| vec![HandedOn::subject("visitor").always()];
    WhenLeft {
        #[schemars(extend("default" = "characters"))]
        who: Option<Crossing>,
        place: Option<String>,
    }
        of CROSSED,
        answers |held, owner| {
            let by = held.who.unwrap_or(Crossing::Characters);
            match (owner.kind, &held.place) {
                (NPC_RUNNER, Some(place)) => Ok(ScriptEvent::new(SteppedOff {
                    by,
                    object: place.clone(),
                })),
                (NPC_RUNNER, None) => Err(NoTrigger::Needs("a place")),
                (_, Some(_)) => Err(NoTrigger::Unmeant("place")),
                (_, None) => Ok(ScriptEvent::new(Left { by })),
            }
        },
        hands on |_owner| vec![HandedOn::subject("visitor").always()];
    WhenTime { time: TimeOfDayName }
        of PLACED_RUNNERS,
        answers |held, _owner| Ok(ScriptEvent::new(TimeBegan { time: held.time.clone() }));
}

/// A place of the area by its name, or an area by its path.
#[derive(Clone, PartialEq)]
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
    InsideWord { place: PlaceOrArea } gives Boolean => |word, _cx, of| match &word.place {
        PlaceOrArea::Place(name) => Expr::query(Inside { of, object: name.clone() }),
        PlaceOrArea::Area(area) => Expr::query(InArea { of, area: *area }),
    };
    KnowsAreaWord { area: AreaId } gives Boolean => |word, _cx, of| Expr::query(KnowsArea { of, area: word.area });
    RainWord {} gives Float shared true => |_word, _cx, of| Expr::query(Rain { of });
}

owner_words! {
    ThingWord for [OBJECT_RUNNER];
}

plain_words! {
    DuringWord { time: TimeOfDayName } gives Boolean shared true => |word, _cx| Expr::query(During { time: word.time.clone() });
    TimeShareWord { time: TimeOfDayName } gives Float shared true => |word, _cx| Expr::query(TimeShare {
        time: word.time.clone(),
    });
    HourWord {} gives Float shared true => |_word, _cx| Expr::query(Hour {});
    WindWord {} gives Float shared true => |_word, _cx| Expr::query(Wind {});
    CloudsWord {} gives Float shared true => |_word, _cx| Expr::query(Clouds {});
}
