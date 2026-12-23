//! A test character as it stands in the world it is played in, to be asked of its server and
//! played on, on a server of the game as it has become.

use bevy_ecs::prelude::*;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use super::snapshot::{CharacterSnapshot, GameChange};
use super::test_character::TestCharacterDef;
use super::{ClientId, Players};
use crate::core::content::{Content, ContentFile, ContentScope, name_of, with_content};
use crate::systems::WorldArea;
use crate::systems::actor::preset::LookSource;
use crate::systems::area::{AreaDef, AreaId};
use crate::systems::area_instance::AreaInstanceWorld;
use crate::systems::save::load;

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
        let scope = ContentScope::of(world.resource::<Content>());
        Some(StandingCharacter {
            test_character: TestCharacterDef::of(
                CharacterSnapshot::of_live(world, player)?,
                &scope,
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
    pub fn carried(self, was: &GameNames, now: &Content) -> Result<CarriedCharacter, String> {
        let inside = self.inside.and_then(|area| {
            let areas = was.paths.files_named(AreaDef::TABLE)?;
            Some(name_of(areas.path(area.raw())?).to_owned())
        });
        let snapshot = self.test_character.snapshot_in(&was.paths);
        let written = with_content(was.identities.clone(), || serde_json::to_string(&snapshot)).0;
        let scope = ContentScope::saves(now);
        let read = written.and_then(|written| {
            let scope = scope.clone().setting_aside();
            with_content(scope, || {
                serde_json::from_str::<CharacterSnapshot>(&written)
            })
            .0
        });
        let mut snapshot = read.map_err(|problem| problem.to_string())?;
        if scope.holds(snapshot.class)
            && with_content(scope, || serde_json::to_string(&snapshot.appearance))
                .0
                .is_err()
        {
            let preset = snapshot.class.get(now).preset;
            snapshot.appearance = LookSource::Own(preset.get(now).0.clone());
        }
        let (_, changes) =
            load::refit(now, &mut snapshot).map_err(|problem| problem.to_string())?;
        let mut character = TestCharacterDef::of(snapshot, &ContentScope::of(now));
        let mut left_out: Vec<String> = changes.iter().map(what_changed).collect();
        left_out.extend(
            character
                .leave_out_refused(now)
                .map_err(|problem| problem.to_string())?,
        );
        Ok(CarriedCharacter {
            character,
            inside,
            left_out,
        })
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

fn what_changed(change: &GameChange) -> String {
    match change {
        GameChange::Gone { name, .. } => name.clone(),
        GameChange::DidNotFit { stacks: 1, .. } => "1 stack the bag has no room for".to_owned(),
        GameChange::DidNotFit { stacks, .. } => {
            format!("{stacks} stacks the bag has no room for")
        }
        GameChange::SkillsReset { .. } => "the skills learned".to_owned(),
    }
}
