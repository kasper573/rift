//! A prop standing in an area, with what this one has for itself: its place and size, the floor it
//! stands on, a light, a use, hours it is there, and what it does.

use std::collections::BTreeMap;

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use super::LaidModule;
use super::lighting;
use super::object::{ObjectDef, ObjectShape};
use super::prop::{MAX_RISE, MAX_SCALE, MIN_SCALE, PropDef, PropId, PropLight, PropPlacement};
use crate::core::content::over::{Over, OverError, said};
use crate::core::content::{Content, ContentScope, RowCheck, SchemaMark, serial};
use crate::core::math::Pos;
use crate::core::script::steps::behaving;
use crate::core::script::{Behaviour, Expr, Formula, YesNoFormula, condition};
use crate::core::units::{Degrees, Meters, Storey};
use crate::systems::interact::ThingUse;

behaving! {
/// One prop standing in an area, with what this one has for itself. What it says it does, it does
/// in place of what its prop does.
#[derive(JsonSchema, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
#[schemars(transform = SchemaMark::EitherOf.with(vec!["prop", "use"]))]
pub struct Thing {
    /// What it is called in the scene, and what a step finds it by.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(transform = SchemaMark::Name.with(true))]
    #[schemars(transform = SchemaMark::Blank.with("called by its prop"))]
    pub name: Option<String>,
    /// The prop that stands there.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(transform = SchemaMark::Blank.with("nothing is seen there"))]
    pub prop: Option<PropId>,
    /// Where it stands.
    #[schemars(with = "serial::PosRow")]
    #[serde(serialize_with = "serial::pos", deserialize_with = "serial::pos_from")]
    #[schemars(transform = SchemaMark::Essential.with(true))]
    #[schemars(transform = SchemaMark::Lacked.with("a place"))]
    pub at: Pos<Meters>,
    /// How far it is turned.
    #[schemars(extend("default" = 0.0))]
    #[serde(default, skip_serializing_if = "Degrees::is_zero")]
    pub turn: Degrees,
    /// How many times the prop's own size it is.
    #[schemars(extend("default" = serial::one_f32()))]
    #[serde(
        default = "serial::one_f32",
        skip_serializing_if = "serial::is_one_f32"
    )]
    pub scale: f32,
    /// The floor it stands on: the ground's, or one over it.
    #[schemars(extend("default" = 0))]
    #[serde(default, skip_serializing_if = "Storey::is_ground")]
    #[schemars(transform = SchemaMark::Part.with(true))]
    #[schemars(transform = SchemaMark::Start.with(1))]
    pub storey: Storey,
    /// How far over that floor its foot stands. Below zero it is sunk into it.
    #[schemars(extend("default" = 0.0))]
    #[serde(default, skip_serializing_if = "Meters::is_zero")]
    #[schemars(transform = SchemaMark::Part.with(true))]
    #[schemars(transform = SchemaMark::Start.with(0.5))]
    pub lift: Meters,
    /// What its light has of its own over its prop's.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "said"
    )]
    #[schemars(transform = SchemaMark::Blank.with("its prop's"))]
    #[schemars(transform = SchemaMark::Part.with(true))]
    pub light: Option<Over<PropLight>>,
    /// Whom it is there for, and when: *me* is the player. Nobody sees or meets it while it
    /// doesn't hold.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(transform = SchemaMark::Blank.with("always there"))]
    #[schemars(transform = SchemaMark::Part.with(true))]
    #[schemars(transform = SchemaMark::Condition.with(true))]
    pub when: Option<YesNoFormula>,
    /// What its use has of its own over its prop's.
    #[serde(
        default,
        rename = "use",
        skip_serializing_if = "Option::is_none",
        deserialize_with = "said"
    )]
    #[schemars(transform = SchemaMark::Blank.with("its prop's"))]
    #[schemars(transform = SchemaMark::Part.with(true))]
    pub used: Option<Over<ThingUse>>,
}
}

/// Where a thing stands over the ground: on which floor, and how far over it.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct StandsOn {
    pub storey: Storey,
    pub lift: Meters,
}

/// What a thing comes to in its area.
pub struct LaidThing {
    pub module: LaidModule,
    /// The light it shines, its own laid over its prop's.
    pub light: Option<PropLight>,
    pub stands: StandsOn,
}

impl Thing {
    /// A prop standing at `at` with nothing of its own.
    pub fn of(prop: PropId, at: Pos<Meters>) -> Thing {
        Thing {
            prop: Some(prop),
            ..Thing::at(at)
        }
    }

    /// A thing at `at` with nothing said of it yet: no prop, no use.
    pub fn at(at: Pos<Meters>) -> Thing {
        Thing {
            name: None,
            prop: None,
            at,
            turn: Degrees(0.0),
            scale: 1.0,
            storey: Storey::GROUND,
            lift: Meters(0.0),
            light: None,
            when: None,
            used: None,
            while_active: Vec::new(),
            does: Vec::new(),
            topics: BTreeMap::new(),
            routines: Vec::new(),
            heard_as: None,
        }
    }

    pub fn check(&self, pointer: &str, cx: &mut RowCheck) {
        cx.range(
            format!("{pointer}/scale"),
            self.scale,
            MIN_SCALE,
            MAX_SCALE,
            "times the model's size,",
        );
        cx.range(
            format!("{pointer}/lift"),
            self.lift.0,
            -MAX_RISE.0,
            MAX_RISE.0,
            "m from the floor it stands on",
        );
        if self.prop.is_none() && self.used.is_none() {
            cx.gap(
                format!("{pointer}/prop"),
                "a thing that shows nothing and can't be used",
                "a prop, or a use",
            );
        }
    }

    /// The light it shines: its own laid over its prop's.
    pub fn light(&self, content: &Content) -> Result<Option<PropLight>, OverError> {
        let under = self.kind(content).and_then(|kind| kind.light.as_ref());
        Over::laid(
            &ContentScope::of(content),
            self.light.as_ref(),
            under,
            "the light",
        )
    }

    /// How it is used: its own way laid over its prop's.
    pub fn used(&self, content: &Content) -> Result<Option<ThingUse>, OverError> {
        let under = self.kind(content).and_then(|kind| kind.used.as_ref());
        Over::laid(
            &ContentScope::of(content),
            self.used.as_ref(),
            under,
            "the use",
        )
    }

    /// Its prop as placed there on the ground: none for one that shows nothing.
    pub fn placed(&self) -> Option<PropPlacement> {
        Some(PropPlacement {
            prop: self.prop?,
            at: self.at,
            yaw: self.turn,
            scale: self.scale,
            rise: self.lift,
        })
    }

    /// Whether it says what it does itself, rather than doing what its prop does.
    pub fn does_its_own(&self) -> bool {
        !self.behaviour().is_empty()
    }

    /// What it does: what it says itself, or what its prop does where it says nothing.
    pub fn does(&self, content: &Content) -> Behaviour {
        let own = self.behaviour();
        match self.kind(content) {
            Some(kind) if own.is_empty() => kind.behaviour(),
            _ => own,
        }
    }

    fn kind<'c>(&self, content: &'c Content) -> Option<&'c PropDef> {
        Some(self.prop?.get(content))
    }

    /// What it comes to in its area, telling at `pointer` what is wrong with what it says over its
    /// prop: a thing used, there only at times or doing something is an object of the area; one
    /// whose prop is only a light is that light; any other is its prop placed.
    pub(super) fn laid(
        &self,
        content: &Content,
        pointer: &str,
        cx: &mut RowCheck,
    ) -> Option<LaidThing> {
        let kind = self.kind(content);
        if let (Some(prop), Some(_)) = (self.prop, kind.and_then(|kind| kind.harvest.as_ref())) {
            cx.error(
                format!("{pointer}/prop"),
                "harvested, not placed",
                prop.path(content),
                "is gathered from: lay it as life",
            );
        }
        let light = told(self.light(content), &format!("{pointer}/light"), cx)?;
        if let Some(light) = light.as_ref().filter(|_| self.light.is_some()) {
            lighting::check_point(
                &format!("{pointer}/light"),
                cx,
                (light.brightness, light.radius, light.height, light.flicker),
            );
        }
        let used = told(self.used(content), &format!("{pointer}/use"), cx)?;
        if let Some(used) = used.as_ref().filter(|_| self.used.is_some()) {
            used.check(&format!("{pointer}/use"), cx);
        }
        let behaviour = self.does(content);
        let is_object = used.is_some() || self.when.is_some() || !behaviour.is_empty();
        let module = if is_object {
            LaidModule::Object(ObjectDef {
                name: self.name.clone(),
                used,
                shape: ObjectShape::Point(self.at),
                look: self.prop,
                yaw: self.turn,
                scale: self.scale,
                rise: self.lift,
                shown: shown_when(content, self.when.as_deref(), pointer, cx),
                behaviour,
                does_its_own: self.does_its_own(),
            })
        } else {
            let placed = self.placed()?;
            match (&light, kind) {
                (Some(light), Some(kind)) if kind.is_only_light() => {
                    LaidModule::Light(light.carried(&placed, self.lift))
                }
                _ => LaidModule::Prop(placed),
            }
        };
        Some(LaidThing {
            module,
            light,
            stands: StandsOn {
                storey: self.storey,
                lift: self.lift,
            },
        })
    }
}

/// `laid`, telling at `pointer` what is wrong with it.
fn told<T>(
    laid: Result<Option<T>, OverError>,
    pointer: &str,
    cx: &mut RowCheck,
) -> Option<Option<T>> {
    match laid {
        Ok(laid) => Some(laid),
        Err(error) => {
            cx.problem(format!("{pointer}{}", error.pointer), *error.problem);
            None
        }
    }
}

/// The tree of the condition a thing or a life states as its `when` at `pointer`, told there
/// where it has none.
pub(super) fn shown_when(
    content: &Content,
    when: Option<&Formula>,
    pointer: &str,
    cx: &mut RowCheck,
) -> Option<Expr> {
    let lowered = condition::lower(content, when?)
        .and_then(|tree| condition::check(content, &tree).map(|()| tree));
    let told = |fault: crate::core::script::ScriptFault| {
        let at = format!("{pointer}/when");
        cx.error(at, fault.rule, "the condition", fault.expected);
    };
    lowered.map_err(told).ok()
}
