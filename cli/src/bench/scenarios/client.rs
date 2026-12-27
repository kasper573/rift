//! The game client's scenarios: the scenes a player meets, each played through the client's
//! own bindings at the places and tabs the game lends them.

use engine::core::content::Content;
use engine::core::units::{Degrees, HourOfDay, Meters, Seconds, Storey};
use engine::systems::GameSettings;
use engine::systems::area::Place;
use engine::systems::input::map::InputAction;
use engine::systems::staging::Staging;

use super::ScenarioSlots;
use crate::bench::frames::Class;
use crate::bench::places;
use crate::bench::scenario::{CameraOp, Cond, Scenario, Step, Target};

/// The client's opening, measured from the player's entry into the world until the scenery
/// stands whole where they arrive, on a profile no client has run the game on, so every cache is
/// built behind the loading screen.
pub const OPENING: &str = "open";

/// Every scenario of the catalogue, in the order they run; with `smoke`, one short scenario that
/// proves the harness alone.
pub fn catalogue(slots: &ScenarioSlots, content: &Content, smoke: bool) -> Vec<Scenario> {
    let Some(home) = slots.home else {
        return Vec::new();
    };
    let at = |place: Place| vec![Staging::Place { place }];
    let settled = || vec![Step::Camera(CameraOp::Home), Step::Wait(Cond::Stood)];
    if smoke {
        let mut scenario = scenario(
            "smoke",
            Class::Typical,
            at(home),
            vec![Step::Camera(CameraOp::Home)],
            SMOKE,
            vec![Step::Wait(Cond::Seconds(SMOKE))],
        );
        scenario.warm_up = 0;
        return vec![scenario];
    }
    let mut scenarios = vec![
        scenario(
            "still",
            Class::Typical,
            at(home),
            vec![
                Step::Camera(CameraOp::Home),
                Step::Camera(CameraOp::Tilt(Degrees(90.0))),
                Step::Wait(Cond::Stood),
            ],
            Scenario::LEAST,
            vec![Step::Wait(Cond::Seconds(Scenario::LEAST))],
        ),
        Scenario {
            ..scenario(
                "orbit",
                Class::Typical,
                at(home),
                settled(),
                Scenario::LEAST,
                orbit(),
            )
        },
        scenario(
            "horizon",
            Class::Busy,
            at(home),
            horizon(),
            Scenario::LEAST,
            vec![Step::Wait(Cond::Seconds(Scenario::LEAST))],
        ),
        scenario(
            "horizon-orbit",
            Class::Busy,
            at(home),
            horizon(),
            Scenario::LEAST,
            orbit(),
        ),
        Scenario {
            ..scenario(
                "zoom",
                Class::Typical,
                at(home),
                settled(),
                Scenario::LEAST,
                vec![
                    Step::Camera(CameraOp::Zoom(ZOOM_STEPS)),
                    Step::Wait(Cond::Stood),
                    Step::Camera(CameraOp::Zoom(-ZOOM_STEPS)),
                    Step::Wait(Cond::Stood),
                ],
            )
        },
    ];
    if let Some(lookout) = slots.lookout {
        scenarios.push(scenario(
            "lookout",
            Class::Busy,
            at(lookout),
            horizon(),
            Scenario::LEAST,
            orbit(),
        ));
    }
    if !slots.journey.is_empty() {
        let mut script = Vec::new();
        for &place in &slots.journey {
            script.push(Step::Stage(Staging::Place { place }));
            script.push(Step::Wait(Cond::Arrived(place)));
            script.push(Step::Wait(Cond::Stood));
        }
        scenarios.push(scenario(
            "journey",
            Class::Busy,
            at(home),
            settled(),
            Scenario::LEAST,
            script,
        ));
    }
    let rides = [
        ("ride", slots.ride, &RIDES, settled()),
        ("fly", slots.fly, &FLIGHTS, horizon()),
    ];
    for (name, mount, distances, setup) in rides {
        let (Some(mount), Some(to)) = (mount, places::walkable_toward(content, home, distances))
        else {
            continue;
        };
        let mut script = vec![Step::Stage(Staging::Mount { mount })];
        for leg in places::legs(content, home, to) {
            script.push(Step::Stage(Staging::Walk {
                to: leg,
                storey: Storey::GROUND,
            }));
            script.push(Step::Wait(Cond::AtRest));
        }
        script.push(Step::Stage(Staging::Dismount));
        script.push(Step::Stage(Staging::Place { place: home }));
        script.push(Step::Wait(Cond::Arrived(home)));
        script.push(Step::Wait(Cond::Stood));
        scenarios.push(scenario(
            name,
            Class::Busy,
            at(home),
            setup,
            Scenario::LEAST,
            script,
        ));
    }
    if let Some(to) = slots.walk_to {
        let mut script = Vec::new();
        for leg in places::legs(content, home, to) {
            script.push(Step::Stage(Staging::Walk {
                to: leg,
                storey: Storey::GROUND,
            }));
            script.push(Step::Wait(Cond::AtRest));
        }
        script.push(Step::Stage(Staging::Place { place: home }));
        script.push(Step::Wait(Cond::Arrived(home)));
        script.push(Step::Wait(Cond::Stood));
        scenarios.push(scenario(
            "walk",
            Class::Busy,
            at(home),
            settled(),
            Scenario::LEAST,
            script,
        ));
    }
    if let Some(beside) = places::beside_warp(content, home.area) {
        scenarios.push(scenario(
            "crossings",
            Class::Busy,
            at(beside),
            settled(),
            Scenario::LEAST,
            vec![
                Step::CrossWarp,
                Step::Wait(Cond::Stood),
                Step::Wait(Cond::Seconds(Seconds(1.0))),
                Step::Stage(Staging::Place { place: beside }),
                Step::Wait(Cond::Arrived(beside)),
                Step::Wait(Cond::Stood),
            ],
        ));
    }
    if let Some(crowd) = slots.crowd_place {
        scenarios.push(scenario(
            "combat",
            Class::Busy,
            at(crowd),
            settled(),
            Scenario::LEAST,
            vec![Step::Repeat {
                times: FIGHTS,
                steps: vec![
                    Step::Stage(Staging::Fight),
                    Step::Wait(Cond::Seconds(FIGHT)),
                ],
            }],
        ));
    }
    if !slots.tabs.is_empty() {
        let mut script = Vec::new();
        for &tab in &slots.tabs {
            script.push(Step::Key(tab));
            script.push(Step::Wait(Cond::Settled));
            script.push(Step::SweepInterface);
        }
        script.push(Step::DragItems);
        script.push(Step::SlotOptions);
        script.push(Step::DragWindows);
        script.push(Step::Key(InputAction::FocusChat));
        script.push(Step::Wait(Cond::Settled));
        script.push(Step::HoverField);
        script.push(Step::Wheel(3));
        script.push(Step::Wheel(-3));
        script.push(Step::Type(TYPED.to_owned()));
        script.push(Step::Key(InputAction::SubmitText));
        script.push(Step::Wait(Cond::Settled));
        script.push(Step::LeaveAll);
        scenarios.push(scenario(
            "map",
            Class::Typical,
            at(home),
            settled(),
            Scenario::LEAST,
            vec![
                Step::Key(InputAction::OpenMap),
                Step::Wait(Cond::Settled),
                Step::Wait(Cond::MapsShown),
                Step::BrowseMap,
                Step::LeaveAll,
            ],
        ));
        scenarios.push(scenario(
            "ui-storm",
            Class::Typical,
            at(home),
            settled(),
            Scenario::LEAST,
            script,
        ));
    }
    let GameSettings {
        start: spawn,
        daylight,
        ..
    } = content.built::<GameSettings>();
    let spawn = *spawn;
    let lit = places::past_the_lights(content, spawn, HourOfDay::MIDNIGHT);
    if daylight.is_some() && !lit.is_empty() {
        let mut script = Vec::new();
        let mut from = spawn;
        for at in lit {
            for leg in places::legs(content, from, at) {
                script.push(Step::Stage(Staging::Walk {
                    to: leg,
                    storey: Storey::GROUND,
                }));
                script.push(Step::Wait(Cond::AtRest));
            }
            from = Place::ground(spawn.area, at);
        }
        // Foes may crowd where no light shines, and a fight in the dark draws no lamp's shadows.
        let fight_from = (slots.crowd_place)
            .and_then(|crowd| places::nearest_light(content, crowd, HourOfDay::MIDNIGHT));
        if let Some(by_a_light) = fight_from {
            script.push(Step::Stage(Staging::Place { place: by_a_light }));
            script.push(Step::Wait(Cond::Arrived(by_a_light)));
            script.push(Step::Wait(Cond::Stood));
            script.push(Step::Repeat {
                times: FIGHTS,
                steps: vec![
                    Step::Stage(Staging::Fight),
                    Step::Wait(Cond::Seconds(FIGHT)),
                ],
            });
        }
        script.push(Step::Stage(Staging::Place { place: spawn }));
        script.push(Step::Wait(Cond::Arrived(spawn)));
        script.push(Step::Wait(Cond::Stood));
        scenarios.push(scenario(
            "night",
            Class::Busy,
            vec![
                Staging::Place { place: spawn },
                Staging::Day {
                    hour: HourOfDay::MIDNIGHT,
                    turning: false,
                },
            ],
            settled(),
            Scenario::LEAST,
            script,
        ));
    }
    let mut players = scenario(
        "players",
        Class::Busy,
        at(spawn),
        settled(),
        Scenario::LEAST,
        orbit(),
    );
    players.players = PLAYERS;
    scenarios.push(players);
    scenarios
}

/// The emptiest view from `home`: low over the ground the slots name as emptiest, else over
/// whatever lies ahead.
pub fn empty_view(slots: &ScenarioSlots, home: Place) -> Scenario {
    let mut setup = vec![Step::Camera(CameraOp::Home)];
    if let Some(toward) = slots.empty_view {
        setup.push(Step::Camera(CameraOp::Face(toward)));
    }
    setup.push(Step::Camera(CameraOp::Tilt(Degrees(-90.0))));
    setup.push(Step::Wait(Cond::Stood));
    scenario(
        "empty-view",
        Class::Light,
        vec![Staging::Place { place: home }],
        setup,
        Scenario::LEAST,
        vec![Step::Wait(Cond::Seconds(Scenario::LEAST))],
    )
}

fn scenario(
    name: &str,
    class: Class,
    stage: Vec<Staging>,
    setup: Vec<Step>,
    duration: Seconds,
    script: Vec<Step>,
) -> Scenario {
    Scenario {
        name: name.to_owned(),
        target: Target::Client,
        class,
        stage,
        setup,
        warm_up: Scenario::WARM_UP,
        duration,
        script,
        players: 0,
    }
}

/// The camera home, tilted up as far as it goes to look out over the land.
fn horizon() -> Vec<Step> {
    vec![
        Step::Camera(CameraOp::Home),
        Step::Camera(CameraOp::Tilt(Degrees(-90.0))),
        Step::Wait(Cond::Stood),
    ]
}

fn orbit() -> Vec<Step> {
    vec![Step::Camera(CameraOp::Turn(Degrees(360.0)))]
}

const SMOKE: Seconds = Seconds(3.0);
/// The fights a combat scenario stages, each against the nearest foe left, and how long each
/// lasts: together at least a scenario's least time, so the script plays once and asks for no
/// more foes than this.
const FIGHTS: u32 = 2;
const FIGHT: Seconds = Seconds(3.0);
const PLAYERS: u32 = 50;
/// Steps of the wheel that take the camera from as near as it comes to as far as it draws back.
const ZOOM_STEPS: i32 = 4;
/// How far a ride over the land and a flight go: as far as the first that has ground there.
const RIDES: [Meters; 3] = [Meters(400.0), Meters(300.0), Meters(200.0)];
const FLIGHTS: [Meters; 3] = [Meters(500.0), Meters(350.0), Meters(200.0)];
const TYPED: &str = "hello";
