//! What stands in an area: the modules its scene's files hold, and what each of them lays in the
//! area as the game plays it.

use std::sync::Arc;

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use strum::{EnumString, IntoStaticStr, VariantArray};

use super::automatic::LeftOut;
use super::fog::FogBank;
use super::group::GroupCopy;
use super::life::Life;
use super::object::ObjectDef;
use super::place::AreaPlace;
use super::prop::{PropPlacement, Strewn};
use super::sky::SkyCondition;
use super::soundscape::LaidSoundscape;
use super::thing::Thing;
use super::{PointLightDef, sixteenth};
use crate::core::content::based::Lays;
use crate::core::content::over::{OverError, fields_of, laid_over, lays_of};
use crate::core::content::{ContentScope, RowCheck, serial};
use crate::core::geometry::inside_outline;
use crate::core::math::{Pos, Rect};
use crate::core::script::{Expr, ScriptModule};
use crate::core::units::{Degrees, Meters, Seconds, Storey, StoreyPos};
use crate::systems::actor::Pose;
use crate::systems::build::{Building, Climb, Floor, LaidBuilding, WallRun};
use crate::systems::npc::NpcId;
use crate::systems::population::Lives;
use crate::systems::region::RegionDef;
use crate::systems::spawner::Spawner;
use crate::systems::way::Way;

/// Declares the modules a scene's files hold: the enum of them, their kinds, and each one as a copy
/// of the group that holds it has it.
macro_rules! scene_modules {
    ($($module:ident($row:ty)),+ $(,)?) => {
        #[derive(JsonSchema, Clone, Serialize, Deserialize)]
        #[serde(tag = "type", rename_all = "snake_case")]
        pub enum AreaModule { $($module($row)),+ }

        #[derive(
            Clone,
            Copy,
            Debug,
            PartialEq,
            Eq,
            PartialOrd,
            Ord,
            Hash,
            Serialize,
            EnumString,
            IntoStaticStr,
            VariantArray,
        )]
        #[serde(rename_all = "snake_case")]
        #[strum(serialize_all = "snake_case")]
        pub enum AreaModuleKind { $($module),+ }

        impl AreaModule {
            pub fn kind(&self) -> AreaModuleKind {
                match self { $(AreaModule::$module(_) => AreaModuleKind::$module),+ }
            }

            /// The module with each of `own` laid over what it states, the last over all before it:
            /// how a copy of a saved group has one its file holds.
            pub fn with_own(
                &self,
                scope: &ContentScope,
                own: &[&Map<String, Value>],
            ) -> Result<AreaModule, OverError> {
                match self {
                    $(AreaModule::$module(fields) => {
                        laid_over(scope, fields, own).map(AreaModule::$module)
                    })+
                }
            }

            /// The fields it states, as a scene among `scope`'s paths holds them, but which kind it
            /// is.
            pub fn fields(&self, scope: &ContentScope) -> Map<String, Value> {
                match self { $(AreaModule::$module(fields) => fields_of(scope, fields)),+ }
            }

            /// How what a copy says of its own is laid over its fields.
            pub fn lays(&self) -> Arc<Lays> {
                match self { $(AreaModule::$module(_) => lays_of::<$row>()),+ }
            }
        }
    };
}

scene_modules! {
    Thing(Thing),
    Wall(WallRun),
    Floor(Floor),
    Way(Way),
    Building(Building),
    Group(GroupCopy),
    Life(Life),
    Place(AreaPlace),
    Script(ScriptModule),
}

impl AreaModuleKind {
    pub fn tag(self) -> &'static str {
        self.into()
    }
}

impl AreaModule {
    /// The points that place the module on the ground.
    fn points_mut(&mut self) -> Vec<&mut Pos<Meters>> {
        match self {
            AreaModule::Thing(thing) => vec![&mut thing.at],
            AreaModule::Group(copy) => vec![&mut copy.at],
            AreaModule::Life(life) => life.points_mut().collect(),
            AreaModule::Place(place) => place.points_mut().collect(),
            AreaModule::Building(building) => vec![&mut building.at],
            AreaModule::Floor(Floor {
                outline: points, ..
            })
            | AreaModule::Wall(WallRun { points, .. })
            | AreaModule::Way(Way { points, .. }) => points.iter_mut().collect(),
            AreaModule::Script(_) => Vec::new(),
        }
    }

    /// The scripts that run on it, where it is a thing or a place: none for what runs none.
    pub fn scripts(&self) -> Option<&Vec<ScriptModule>> {
        match self {
            AreaModule::Thing(thing) => Some(&thing.scripts),
            AreaModule::Place(place) => Some(&place.scripts),
            _ => None,
        }
    }

    pub fn scripts_mut(&mut self) -> Option<&mut Vec<ScriptModule>> {
        match self {
            AreaModule::Thing(thing) => Some(&mut thing.scripts),
            AreaModule::Place(place) => Some(&mut place.scripts),
            _ => None,
        }
    }

    /// Puts what places the module on the ground where `lands` says each point of it lands.
    pub fn land(&mut self, lands: impl Fn(Pos<Meters>) -> Pos<Meters>) {
        for point in self.points_mut() {
            *point = lands(*point);
        }
        for gone in self.left_out_mut().into_iter().flatten() {
            *gone = LeftOut::new(lands(gone.at()), gone.piece);
        }
    }

    /// Puts the module where it lands in a scene its own is laid in at `at`, turned by `turn`.
    pub fn place(&mut self, at: Pos<Meters>, turn: Degrees) {
        let turned = |facing: Degrees| Degrees((facing.0 + turn.0).rem_euclid(360.0));
        match self {
            AreaModule::Thing(thing) => thing.turn = turned(thing.turn),
            AreaModule::Life(life) if life.at.is_some() => life.facing = turned(life.facing),
            AreaModule::Building(building) => building.turn = turned(building.turn),
            AreaModule::Group(copy) => copy.turn = turned(copy.turn),
            _ => {}
        }
        self.land(|point| at + turn.rotate(point.to_vector()));
    }

    /// Moves what places the module on the ground by `dx`, `dy`, snapped to sixteenths of a metre.
    pub fn shift(&mut self, dx: f64, dy: f64) {
        self.land(|at| Pos::new(sixteenth(at.x + dx), sixteenth(at.y + dy)));
    }

    /// Where on the ground the module stands: the middle of what it covers; none for one bound to
    /// no stretch of it.
    pub fn anchor(&self) -> Option<Pos<Meters>> {
        match self {
            AreaModule::Thing(thing) => Some(thing.at),
            AreaModule::Group(copy) => Some(copy.at),
            AreaModule::Life(life) => life.anchor(),
            AreaModule::Place(place) => place.bounds().map(|bounds| bounds.center()),
            AreaModule::Script(_) => None,
            AreaModule::Building(building) => Some(building.at),
            AreaModule::Floor(floor) => Some(floor.middle()),
            AreaModule::Wall(run) => Some(run.middle()),
            AreaModule::Way(way) => Some(way.middle()),
        }
    }

    /// What it is called in its scene.
    pub fn name(&self) -> Option<&str> {
        match self {
            AreaModule::Thing(Thing { name, .. })
            | AreaModule::Wall(WallRun { name, .. })
            | AreaModule::Floor(Floor { name, .. })
            | AreaModule::Way(Way { name, .. })
            | AreaModule::Building(Building { name, .. })
            | AreaModule::Group(GroupCopy { name, .. })
            | AreaModule::Life(Life { name, .. })
            | AreaModule::Place(AreaPlace { name, .. }) => name.as_deref(),
            AreaModule::Script(_) => None,
        }
    }

    /// What it is called in its scene, to change: none for a script, which has no name.
    pub fn name_mut(&mut self) -> Option<&mut Option<String>> {
        match self {
            AreaModule::Thing(Thing { name, .. })
            | AreaModule::Wall(WallRun { name, .. })
            | AreaModule::Floor(Floor { name, .. })
            | AreaModule::Way(Way { name, .. })
            | AreaModule::Building(Building { name, .. })
            | AreaModule::Group(GroupCopy { name, .. })
            | AreaModule::Life(Life { name, .. })
            | AreaModule::Place(AreaPlace { name, .. }) => Some(name),
            AreaModule::Script(_) => None,
        }
    }

    /// The pieces a module that is built works out that were deleted, to change: none for one that
    /// isn't built.
    pub fn left_out_mut(&mut self) -> Option<&mut Vec<LeftOut>> {
        match self {
            AreaModule::Floor(floor) => Some(&mut floor.left_out),
            AreaModule::Way(way) => Some(&mut way.left_out),
            AreaModule::Wall(run) => Some(&mut run.left_out),
            AreaModule::Building(building) => Some(&mut building.left_out),
            _ => None,
        }
    }

    /// Holds the module as its file holds it, at `pointer` of its scene, to the rules it keeps
    /// alone.
    pub fn check(&self, pointer: &str, cx: &mut RowCheck) {
        match self {
            AreaModule::Life(life) => life.check(pointer, None, cx),
            AreaModule::Place(place) => place.check(pointer, cx),
            AreaModule::Thing(thing) => thing.check(pointer, cx),
            AreaModule::Building(building) => building.check(pointer, cx),
            AreaModule::Floor(floor) => floor.check(pointer, cx),
            AreaModule::Wall(run) => run.check(pointer, cx),
            AreaModule::Way(way) => way.check(pointer, cx),
            AreaModule::Group(_) | AreaModule::Script(_) => {}
        }
    }
}

/// What a module of a scene lays in its area: what stands, lives, lies and sounds there.
#[derive(Clone, Serialize)]
pub enum LaidModule {
    Object(ObjectDef),
    Prop(PropPlacement),
    Strewn(Strewn),
    Light(PointLightDef),
    Fog(FogBank),
    Spawner(Spawner),
    Population(Lives),
    Resident(Resident),
    Script(ScriptModule),
    Region(RegionDef),
    Safe(SafeGround),
    Heard(LaidSoundscape),
    Building(LaidBuilding),
    Floor(Floor),
    Wall(WallRun),
    Way(Way),
    Climb(Climb),
}

impl LaidModule {
    /// Where on the ground it stands: the middle of what it covers; none for one bound to no
    /// stretch of it.
    pub fn anchor(&self) -> Option<Pos<Meters>> {
        match self {
            LaidModule::Object(object) => Some(object.shape.center()),
            LaidModule::Prop(prop) => Some(prop.at),
            LaidModule::Strewn(strewn) => Some(strewn.bounds().center()),
            LaidModule::Light(light) => Some(light.at),
            LaidModule::Fog(bank) => Some(bank.rect.center()),
            LaidModule::Spawner(spawner) => spawner.within.bounds().map(|within| within.center()),
            LaidModule::Population(lives) => lives.within.bounds().map(|within| within.center()),
            LaidModule::Resident(resident) => Some(resident.at),
            LaidModule::Safe(ground) => Some(ground.bounds.center()),
            LaidModule::Script(_) | LaidModule::Region(_) | LaidModule::Heard(_) => None,
            LaidModule::Building(building) => Some(building.at),
            LaidModule::Floor(floor) => Some(floor.middle()),
            LaidModule::Wall(run) => Some(run.middle()),
            LaidModule::Way(way) => Some(way.middle()),
            LaidModule::Climb(climb) => Some(climb.middle()),
        }
    }

    /// The pieces what is built works out that were deleted.
    pub fn left_out(&self) -> &[LeftOut] {
        match self {
            LaidModule::Floor(floor) => &floor.left_out,
            LaidModule::Way(way) => &way.left_out,
            LaidModule::Wall(run) => &run.left_out,
            LaidModule::Building(building) => &building.left_out,
            _ => &[],
        }
    }

    /// Every condition of the sky it follows, with where in the module it was laid by it is
    /// written.
    pub fn whens(&self) -> Vec<(String, &SkyCondition)> {
        match self {
            LaidModule::Light(light) => light
                .when
                .iter()
                .map(|when| ("/light/when".to_owned(), when))
                .collect(),
            LaidModule::Fog(bank) => bank
                .when
                .iter()
                .map(|when| ("/fog/when".to_owned(), when))
                .collect(),
            LaidModule::Heard(heard) => (heard.sounds.iter())
                .filter_map(|(at, sound)| {
                    Some((format!("/sounds/{at}/when"), sound.when.as_ref()?))
                })
                .collect(),
            LaidModule::Population(lives) => lives.population.whens("/who"),
            LaidModule::Spawner(spawner) => (spawner.waves().enumerate())
                .flat_map(|(round, population)| {
                    population.whens(&format!("/waves/rounds/{round}/who"))
                })
                .collect(),
            LaidModule::Building(building) => building.whens(),
            _ => Vec::new(),
        }
    }
}

/// Ground the wild keep out of.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct SafeGround {
    #[serde(serialize_with = "serial::points")]
    pub outline: Vec<Pos<Meters>>,
    #[serde(serialize_with = "serial::rect")]
    pub bounds: Rect<Meters>,
}

impl SafeGround {
    pub fn holds(&self, at: Pos<Meters>) -> bool {
        self.bounds.contains(at) && inside_outline(&self.outline, at)
    }
}

/// An npc living at a spot of the area, facing a way and holding a pose there.
#[derive(Clone, Serialize)]
pub struct Resident {
    pub npc: NpcId,
    #[serde(serialize_with = "serial::pos")]
    pub at: Pos<Meters>,
    /// The storey it lives on: the ground's, or a floor laid over it.
    pub storey: Storey,
    pub facing: Degrees,
    pub pose: Pose,
    /// The players it is there for.
    pub shown: Option<Expr>,
    /// How long after its body goes it stands at its spot again. Without one it stays gone.
    pub respawn: Option<Seconds>,
}

impl Resident {
    /// Where it lives, and on which storey.
    pub fn stands(&self) -> StoreyPos {
        StoreyPos::new(self.at, self.storey)
    }
}
