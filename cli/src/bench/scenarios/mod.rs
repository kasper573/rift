//! The catalogues of scenarios the benches play: the game client's, and the editor's. What
//! each scenario plays with of a game comes from the game's own scenarios file, or from the
//! content where the file leaves a slot empty.

pub mod client;
pub mod editor;

use std::path::Path;

use engine::core::content::id::Leaf;
use engine::core::content::{Content, ContentId};
use engine::core::math::Pos;
use engine::core::units::{Degrees, Meters};
use engine::systems::GameSettings;
use engine::systems::actor::BodyId;
use engine::systems::area::Place;
use engine::systems::input::map::InputAction;
use engine::systems::mount::Travels;
use engine::systems::player::test_character::TestCharacterDef;
use serde::{Deserialize, Serialize};

use super::places;

/// What a game lends its scenarios: the places they play at, the tabs they open, and the
/// character they play. Read from `bench/scenarios.json` in the game's folder, every slot it
/// leaves empty filled in from the content.
#[derive(Serialize, Deserialize, Clone, Debug, Default)]
#[serde(deny_unknown_fields, default)]
pub struct ScenarioSlots {
    /// Where the scenarios play, and the area the editor opens.
    pub home: Option<Place>,
    /// Where foes crowd.
    pub crowd_place: Option<Place>,
    /// Ground the emptiest view from home looks toward.
    pub empty_view: Option<Pos<Meters>>,
    /// The actions that open the tabs of the menu the interface scenario opens, in turn. What it
    /// goes on to drag and type is done on the last.
    pub tabs: Vec<InputAction>,
    /// Ground a walk from home ends at, far enough off that new ground comes into view.
    pub walk_to: Option<Pos<Meters>>,
    /// The test character the scenarios play, else the game's first.
    pub character: Option<ContentId<TestCharacterDef>>,
    /// A high place the view takes in the most land from, else the highest walkable ground of
    /// home's area.
    pub lookout: Option<Place>,
    /// Places far apart a journey is put through in turn, else walkable ground spread over the
    /// whole of home's area.
    pub journey: Vec<Place>,
    /// The mount a ride over the land is made on, else the game's first that rides the ground.
    pub ride: Option<BodyId>,
    /// The mount a flight over the land is made on, else the game's first that flies.
    pub fly: Option<BodyId>,
    /// Where the editor's camera spins, else over home.
    pub spin: Option<SpinView>,
}

/// What the editor's camera looks at before it spins, and where it stands off it.
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct SpinView {
    pub at: Place,
    pub distance: Meters,
    pub yaw: Degrees,
    pub pitch: Degrees,
}

pub const SLOTS_FILE: &str = "bench/scenarios.json";

impl ScenarioSlots {
    /// The game's own slots from its scenarios file at `path`, every slot it leaves empty filled
    /// from the content, else slots filled from the content alone where there is no file.
    pub fn of(path: &Path, content: &Content) -> Result<ScenarioSlots, String> {
        let mut slots = if path.exists() {
            let text = std::fs::read_to_string(path)
                .map_err(|error| format!("{}: {error}", path.display()))?;
            let (slots, scope) = engine::core::content::with_content(
                engine::core::content::ContentScope::of(content),
                || serde_json::from_str::<ScenarioSlots>(&text),
            );
            let slots = slots.map_err(|error| format!("{}: {error}", path.display()))?;
            if let Some(problem) = scope.leaves().iter().find_map(Leaf::reported) {
                return Err(format!("{}: {problem}", path.display()));
            }
            slots
        } else {
            ScenarioSlots::default()
        };
        slots.fill(content);
        Ok(slots)
    }

    /// Fills every empty slot from the content: where the player starts for home, every tab of
    /// the menu, and a walk from home across open ground.
    pub fn fill(&mut self, content: &Content) {
        let home = *self
            .home
            .get_or_insert(content.built::<GameSettings>().start);
        if self.tabs.is_empty() {
            self.tabs = vec![
                InputAction::OpenSkills,
                InputAction::OpenQuests,
                InputAction::OpenMap,
                InputAction::OpenHistory,
                InputAction::OpenSettings,
                InputAction::OpenCharacter,
            ];
        }
        if self.walk_to.is_none() {
            self.walk_to = places::walkable_toward(content, home, &WALKS);
        }
        if self.lookout.is_none() {
            self.lookout = places::lookout(content, home.area);
        }
        if self.journey.is_empty() {
            self.journey = places::journey(content, home.area);
        }
        self.spin.get_or_insert(SpinView {
            at: home,
            distance: SPIN_DISTANCE,
            yaw: Degrees(0.0),
            pitch: SPIN_PITCH,
        });
        if self.ride.is_none() {
            self.ride =
                places::mount_travelling(content, |travels| matches!(travels, Travels::Riding));
        }
        if self.fly.is_none() {
            self.fly = places::mount_travelling(content, |travels| {
                matches!(travels, Travels::Flying { .. })
            });
        }
    }
}

/// The view over home the spin starts from: near the ground, as a designer works on it.
const SPIN_DISTANCE: Meters = Meters(15.0);
const SPIN_PITCH: Degrees = Degrees(45.0);

/// How far the walk goes: half a minute of walking at the most.
const WALKS: [Meters; 3] = [Meters(120.0), Meters(90.0), Meters(60.0)];
