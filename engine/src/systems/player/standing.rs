//! A test character as it stands in the world it is played in, to be asked of its server and
//! played on, on a server of the game as it has become.

use bevy_ecs::prelude::*;
use schemars::JsonSchema;
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};

use super::snapshot::CharacterSnapshot;
use super::test_character::TestCharacterDef;
use super::{ClientId, Players};
use crate::core::content::{Content, ContentFile, ContentScope, name_of, with_content};
use crate::core::work::OffFrame;
use crate::systems::WorldArea;
use crate::systems::area::{self, AreaDef, AreaId};
use crate::systems::area_instance::AreaInstanceWorld;

/// A test character as it stands in the world: as one is posted, so it can be posted again.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct StandingCharacter {
    pub test_character: TestCharacterDef,
    /// The area it is inside an instance of, which ends with its server: it starts where leaving
    /// it leads.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub inside: Option<AreaId>,
}

impl StandingCharacter {
    /// The character `client` plays in `world`.
    pub fn of(world: &World, client: ClientId) -> Option<StandingCharacter> {
        let player = *world.resource::<Players>().0.get(&client)?;
        Some(StandingCharacter {
            test_character: TestCharacterDef::of(
                CharacterSnapshot::of_live(world, player)?,
                world.resource::<Content>(),
            ),
            inside: world
                .get_resource::<AreaInstanceWorld>()
                .map(|_| world.resource::<WorldArea>().0),
        })
    }

    /// The character a server answered as `body`, playing a game whose files `names` names.
    pub fn read(body: &str, names: &GameNames) -> Result<StandingCharacter, serde_json::Error> {
        with_content(names.paths.clone(), || serde_json::from_str(body)).0
    }

    /// The character, of the game `was` names, as the game `now` holds takes it: what it has is
    /// what it had, wherever its files have moved, but for what `now` has no place for.
    pub fn carried(
        self,
        was: &GameNames,
        now: &Content,
        off: &OffFrame,
    ) -> Result<CarriedCharacter, String> {
        let inside = self.inside.and_then(|area| {
            let areas = was.paths.files_named(AreaDef::TABLE)?;
            Some(name_of(areas.path(area.raw())?).to_owned())
        });
        let had = self.test_character;
        let mut crossing = Crossing {
            was: &was.identities,
            now: ContentScope::saves(now),
            left_out: Vec::new(),
        };
        let class = match had.class {
            Some(class) => match crossing.over(&class)? {
                Some(class) => Some(class),
                None => return Err(format!("{} is gone", crossing.left_out.join(", "))),
            },
            None => None,
        };
        let start = match had.start {
            Some(start) => crossing.over(&start)?,
            None => None,
        };
        let look = match had.look {
            Some(look) => crossing.over(&look)?,
            None => None,
        };
        let wears = match had.wears {
            Some(wears) => Some(crossing.each(wears)?),
            None => None,
        };
        let mut character = TestCharacterDef {
            name: had.name,
            class,
            xp: had.xp,
            look,
            wears,
            bag: crossing.each(had.bag)?,
            skills: crossing.each(had.skills)?,
            bar: crossing.each(had.bar)?,
            stats: had.stats,
            quests: crossing.each(had.quests)?,
            memories: crossing.each(had.memories)?,
            statuses: crossing.each(had.statuses)?,
            recipes: crossing.each(had.recipes)?,
            known_areas: crossing.each(had.known_areas)?,
            start: start.and_then(|start| area::standable(now, start, Some(off))),
        };
        let mut left_out = crossing.left_out;
        left_out.extend(
            character
                .leave_out_refused(now, off)
                .map_err(|problem| problem.to_string())?,
        );
        Ok(CarriedCharacter {
            character,
            inside,
            left_out,
        })
    }
}

/// What a character has, taken from the game one scope names to the one another does: each thing by
/// the identity both know it by.
struct Crossing<'a> {
    was: &'a ContentScope,
    now: ContentScope,
    /// What names something the game it goes to is without, by the names of what is gone.
    left_out: Vec<String>,
}

impl Crossing<'_> {
    /// `thing` as the other game has it: nothing where that game is without what it names.
    fn over<T: Serialize + DeserializeOwned>(&mut self, thing: &T) -> Result<Option<T>, String> {
        let written = with_content(self.was.clone(), || serde_json::to_string(thing)).0;
        let written = written.map_err(|problem| problem.to_string())?;
        let (read, scope) = with_content(self.now.clone(), || serde_json::from_str(&written));
        let gone = scope.leaves().iter().filter(|leaf| leaf.problem.is_some());
        let mut kept = true;
        for name in gone.map(|leaf| name_of(&leaf.value)) {
            kept = false;
            if !self.left_out.iter().any(|told| told == name) {
                self.left_out.push(name.to_owned());
            }
        }
        if !kept {
            return Ok(None);
        }
        read.map(Some).map_err(|problem| problem.to_string())
    }

    fn each<T, All>(&mut self, things: All) -> Result<All, String>
    where
        T: Serialize + DeserializeOwned,
        All: IntoIterator<Item = T> + FromIterator<T>,
    {
        things
            .into_iter()
            .filter_map(|thing| self.over(&thing).transpose())
            .collect()
    }
}

/// A character carried over from a play of the game as it was to one of the game as it is.
#[derive(Clone, Debug, PartialEq)]
pub struct CarriedCharacter {
    pub character: TestCharacterDef,
    /// The name of the area it was inside an instance of, and has left.
    pub inside: Option<String>,
    /// What it had that the game as it is has no place for.
    pub left_out: Vec<String>,
}

/// What a game calls its files, kept to read what a play of it holds once the game has changed.
#[derive(Clone)]
pub struct GameNames {
    paths: ContentScope,
    identities: ContentScope,
}

impl GameNames {
    pub fn of(content: &Content) -> GameNames {
        GameNames {
            paths: ContentScope::of(content),
            identities: ContentScope::saves(content),
        }
    }
}
