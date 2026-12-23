//! What stands in an area: the modules its scene's files hold, and what each of them lays in the
//! area as the game plays it.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use strum::{EnumString, IntoStaticStr, VariantArray};

use super::automatic::Skip;
use super::blueprint::Placement;
use super::fog::FogBank;
use super::life::Life;
use super::object::{ObjectDef, ObjectShape};
use super::place::AreaPlace;
use super::prop::{PropPlacement, Strewn};
use super::sky::SkyCondition;
use super::soundscape::LaidSoundscape;
use super::{PointLightDef, sixteenth};
use crate::core::content::{RowCheck, serial};
use crate::core::geometry::inside_outline;
use crate::core::math::{Pos, Rect};
use crate::core::script::{Expr, ScriptModule};
use crate::core::units::{Degrees, Meters, Seconds, Storey, StoreyPos};
use crate::systems::actor::Pose;
use crate::systems::build::{Building, Climb, Floor, Roof, WallRun};
use crate::systems::npc::NpcId;
use crate::systems::population::Lives;
use crate::systems::region::RegionDef;
use crate::systems::spawner::Spawner;
use crate::systems::way::Way;

/// Declares the modules a scene's files hold: the enum of them, their kinds, and each one's own
/// fields written without its kind.
macro_rules! scene_modules {
    ($($module:ident($row:ty)),+ $(,)?) => {
        #[derive(JsonSchema, Clone, Serialize, Deserialize)]
        #[serde(tag = "type", rename_all = "snake_case")]
        pub enum AreaModule { $($module($row)),+ }

        #[derive(Serialize)]
        #[serde(untagged)]
        pub(crate) enum ModuleFields<'a> { $($module(&'a $row)),+ }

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
            pub(crate) fn fields(&self) -> ModuleFields<'_> {
                match self { $(AreaModule::$module(fields) => ModuleFields::$module(fields)),+ }
            }

            pub fn kind(&self) -> AreaModuleKind {
                match self { $(AreaModule::$module(_) => AreaModuleKind::$module),+ }
            }
        }
    };
}

scene_modules! {
    Object(ObjectDef),
    Prop(PropPlacement),
    Light(PointLightDef),
    Blueprint(Placement),
    Life(Life),
    Place(AreaPlace),
    Script(ScriptModule),
    Building(Building),
    Floor(Floor),
    Roof(Roof),
    Wall(WallRun),
    Way(Way),
    Climb(Climb),
}

impl AreaModuleKind {
    pub fn tag(self) -> &'static str {
        self.into()
    }
}

impl AreaModule {
    /// The points that place the module on the ground, but for an object's, which has a shape.
    fn points_mut(&mut self) -> Vec<&mut Pos<Meters>> {
        match self {
            AreaModule::Prop(prop) => vec![&mut prop.at],
            AreaModule::Light(light) => vec![&mut light.at],
            AreaModule::Blueprint(placement) => vec![&mut placement.at],
            AreaModule::Life(life) => life.points_mut().collect(),
            AreaModule::Place(place) => place.points_mut().collect(),
            AreaModule::Building(building) => vec![&mut building.at],
            AreaModule::Roof(roof) => vec![&mut roof.at],
            AreaModule::Climb(climb) => vec![&mut climb.foot, &mut climb.top],
            AreaModule::Floor(Floor {
                outline: points, ..
            })
            | AreaModule::Wall(WallRun { points, .. })
            | AreaModule::Way(Way { points, .. }) => points.iter_mut().collect(),
            AreaModule::Object(_) | AreaModule::Script(_) => Vec::new(),
        }
    }

    /// Puts what places the module on the ground where `lands` says each point of it lands: a
    /// quarter turn or a move, which leaves a box a box.
    pub fn land(&mut self, lands: impl Fn(Pos<Meters>) -> Pos<Meters>) {
        if let AreaModule::Object(object) = self {
            object.shape = object.shape.landed(&lands);
        }
        for point in self.points_mut() {
            *point = lands(*point);
        }
    }

    /// Moves what places the module on the ground by `dx`, `dy`, snapped to sixteenths of a metre.
    pub fn shift(&mut self, dx: f64, dy: f64) {
        let moved = |at: Pos<Meters>| Pos::new(sixteenth(at.x + dx), sixteenth(at.y + dy));
        if let AreaModule::Object(ObjectDef {
            shape: ObjectShape::Rect(rect),
            ..
        }) = self
        {
            rect.origin = moved(rect.origin);
            return;
        }
        self.land(moved);
    }

    /// Where on the ground the module stands: the middle of what it covers; none for one bound to
    /// no stretch of it.
    pub fn anchor(&self) -> Option<Pos<Meters>> {
        match self {
            AreaModule::Object(object) => Some(object.shape.center()),
            AreaModule::Prop(prop) => Some(prop.at),
            AreaModule::Light(light) => Some(light.at),
            AreaModule::Blueprint(placement) => Some(placement.at),
            AreaModule::Life(life) => life.anchor(),
            AreaModule::Place(place) => place.bounds().map(|bounds| bounds.center()),
            AreaModule::Script(_) => None,
            AreaModule::Building(building) => Some(building.at),
            AreaModule::Floor(floor) => Some(floor.middle()),
            AreaModule::Roof(roof) => Some(roof.middle()),
            AreaModule::Wall(run) => Some(run.middle()),
            AreaModule::Way(way) => Some(way.middle()),
            AreaModule::Climb(climb) => Some(climb.middle()),
        }
    }

    /// The name it is known by in its area, where its own fields hold one instead of a label.
    pub fn name(&self) -> Option<&str> {
        match self {
            AreaModule::Life(life) => life.name.as_deref(),
            AreaModule::Place(place) => place.name.as_deref(),
            _ => None,
        }
    }

    /// Whether its own fields hold its name, in place of a label of its node.
    pub fn names_itself(&self) -> bool {
        matches!(self, AreaModule::Life(_) | AreaModule::Place(_))
    }

    /// The name its own fields hold, to change: none for a module called by its node's label.
    pub fn name_mut(&mut self) -> Option<&mut Option<String>> {
        match self {
            AreaModule::Life(life) => Some(&mut life.name),
            AreaModule::Place(place) => Some(&mut place.name),
            _ => None,
        }
    }

    /// The places a module that is built leaves out a piece it works out, to change: none for one
    /// that isn't built.
    pub fn skips_mut(&mut self) -> Option<&mut Vec<Skip>> {
        match self {
            AreaModule::Floor(floor) => Some(&mut floor.skips),
            AreaModule::Way(way) => Some(&mut way.skips),
            AreaModule::Wall(run) => Some(&mut run.skips),
            AreaModule::Building(building) => Some(&mut building.skips),
            _ => None,
        }
    }

    /// Holds the module as its file holds it, at `pointer` of its scene file, to the rules it keeps
    /// alone.
    pub fn check(&self, pointer: &str, cx: &mut RowCheck) {
        match self {
            AreaModule::Life(life) => life.check(pointer, None, cx),
            AreaModule::Place(place) => place.check(pointer, cx),
            module => {
                for laid in module.clone().laid(Rect::default(), None) {
                    laid.check(pointer, cx);
                }
            }
        }
    }

    /// What the module lays in an area whose ground spans `area`, in a game whose fallen are back
    /// after `respawn` where nothing else says.
    pub(super) fn laid(self, area: Rect<Meters>, respawn: Option<Seconds>) -> Vec<LaidModule> {
        match self {
            AreaModule::Object(object) => vec![LaidModule::Object(object)],
            AreaModule::Prop(prop) => vec![LaidModule::Prop(prop)],
            AreaModule::Light(light) => vec![LaidModule::Light(light)],
            AreaModule::Life(life) => life.lowered(respawn).into_iter().collect(),
            AreaModule::Place(place) => place.lowered(area),
            AreaModule::Script(script) => vec![LaidModule::Script(script)],
            AreaModule::Building(building) => vec![LaidModule::Building(building)],
            AreaModule::Floor(floor) => vec![LaidModule::Floor(floor)],
            AreaModule::Roof(roof) => vec![LaidModule::Roof(roof)],
            AreaModule::Wall(run) => vec![LaidModule::Wall(run)],
            AreaModule::Way(way) => vec![LaidModule::Way(way)],
            AreaModule::Climb(climb) => vec![LaidModule::Climb(climb)],
            AreaModule::Blueprint(_) => Vec::new(),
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
    Building(Building),
    Floor(Floor),
    Roof(Roof),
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
            LaidModule::Roof(roof) => Some(roof.middle()),
            LaidModule::Wall(run) => Some(run.middle()),
            LaidModule::Way(way) => Some(way.middle()),
            LaidModule::Climb(climb) => Some(climb.middle()),
        }
    }

    /// The places what is built leaves out a piece it works out.
    pub fn skips(&self) -> &[Skip] {
        match self {
            LaidModule::Floor(floor) => &floor.skips,
            LaidModule::Way(way) => &way.skips,
            LaidModule::Wall(run) => &run.skips,
            LaidModule::Building(building) => &building.skips,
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
                .map(|when| ("/when".to_owned(), when))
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

    /// Holds what stands as its files hold it, at `pointer` of its scene file, to the rules it
    /// keeps alone.
    pub fn check(&self, pointer: &str, cx: &mut RowCheck) {
        match self {
            LaidModule::Object(object) => object.check(pointer, cx),
            LaidModule::Prop(prop) => prop.check(pointer, cx),
            LaidModule::Light(light) => light.check(pointer, cx),
            LaidModule::Building(building) => building.check(pointer, cx),
            LaidModule::Floor(floor) => floor.check(pointer, cx),
            LaidModule::Roof(roof) => roof.check(pointer, cx),
            LaidModule::Wall(run) => run.check(pointer, cx),
            LaidModule::Way(way) => way.check(pointer, cx),
            LaidModule::Climb(climb) => climb.check(pointer, cx),
            _ => {}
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
