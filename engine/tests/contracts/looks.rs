use engine::core::math::Rgb;
use engine::systems::actor::look::LookRefusal;
use engine::systems::actor::look_change::{self, ChangeLook, LookChangeSession, LookChangeView};
use engine::systems::actor::skeleton::{LookOptionKey, TintName};
use engine::systems::actor::stance::HandIndex;
use engine::systems::actor::{Appearance, Hitbox, ModelDef, ModelPartDef, held::Held};
use engine::systems::dialogue::{self, ConversationRequest};
use engine::systems::interact::{self, InteractRequest};
use engine::systems::item::ItemDef;
use engine::systems::{held_ground, movement, window};
use serde_json::{Value, json};
use testkit::{Game, Map, Sim, path, rig, rig_clips, skin_glb};

#[test]
fn an_npcs_script_dresses_it_anew_and_fills_its_hands() {
    struct Case {
        case: &'static str,
        nodes: Value,
        model: &'static str,
        height: f64,
        hands: &'static [(HandIndex, &'static str)],
    }
    let cases = [
        Case {
            case: "a new body, then a sword in hand",
            nodes: json!({
                "started": { "type": "on", "event": "started", "next": "dress" },
                "dress": { "type": "set_appearance", "appearance": { "model": path("model", "giant") }, "next": "arm" },
                "arm": { "type": "set_held", "items": [path("item", "sword")] },
            }),
            model: "giant",
            height: 4.0,
            hands: &[(HandIndex::MAIN, "sword")],
        },
        Case {
            case: "a body without hands shows nothing it held",
            nodes: json!({
                "started": { "type": "on", "event": "started", "next": "arm" },
                "arm": { "type": "set_held", "items": [path("item", "sword")], "next": "dress" },
                "dress": { "type": "set_appearance", "appearance": { "model": path("model", "slime") } },
            }),
            model: "slime",
            height: 1.0,
            hands: &[],
        },
    ];
    for case in cases {
        let mut sim = Sim::new(game(case.nodes).load());
        sim.serve("room")
            .plan(engine::core::script::run::FlowRunner::default());
        engine::systems::spawn_scripts(&mut sim.world);
        held_ground::hold_whole(&mut sim.world);
        let guard = sim.npc("guard");
        sim.tick();

        let model = sim.id::<ModelDef>(case.model);
        assert_eq!(
            sim.world.get::<Appearance>(guard),
            Some(&Appearance::of(model)),
            "{}",
            case.case
        );
        assert_eq!(
            sim.world
                .get::<Hitbox>(guard)
                .map(|hitbox| hitbox.0.height.0),
            Some(case.height),
            "{}: hit as the new model is",
            case.case
        );
        let hands = case
            .hands
            .iter()
            .map(|(hand, item)| (*hand, sim.id::<ItemDef>(item)))
            .collect();
        assert_eq!(
            sim.world.get::<Held>(guard).map(|held| held.hands.clone()),
            Some(hands),
            "{}",
            case.case
        );
    }
}

#[test]
fn a_script_dressing_an_npc_in_a_look_its_model_cannot_wear_is_refused() {
    let report = game(json!({
        "started": { "type": "on", "event": "started", "next": "dress" },
        "dress": {
            "type": "set_appearance",
            "appearance": { "model": path("model", "giant"), "colours": { "fur": [1, 2, 3] } },
        },
    }))
    .try_load()
    .err()
    .expect("refused");
    let rules: Vec<&str> = report
        .errors
        .iter()
        .filter(|error| error.file == path("script", "guard_start"))
        .map(|error| error.problem.rule)
        .collect();
    assert_eq!(rules, ["unknown tint"], "{report}");
}

#[test]
fn a_look_opened_for_change_takes_a_change_of_what_was_opened_and_refuses_any_other() {
    let mut sim = changing_room();
    let player = sim.join(1);
    let conn = sim.conn(1);
    let stand = sim.object("stand");
    let open = |sim: &mut Sim| {
        sim.send(conn, InteractRequest { target: stand });
        assert!(
            sim.run_until(20.0, |world| world.get::<LookChangeView>(player).is_some()),
            "the look never opened for change"
        );
        sim.world
            .get::<LookChangeView>(player)
            .cloned()
            .expect("open")
    };
    let worn = |sim: &Sim| {
        sim.world
            .get::<Appearance>(player)
            .cloned()
            .expect("a look")
    };

    let view = open(&mut sim);
    assert_eq!(view.first, Some(LookOptionKey::new("hair")));
    let mut long_hair = worn(&sim);
    long_hair.parts = vec![sim.id::<ModelPartDef>("long_hair")];
    sim.send(
        conn,
        ChangeLook {
            step: view.step,
            appearance: long_hair.clone(),
        },
    );
    sim.tick();
    assert_eq!(worn(&sim), long_hair, "a change of what it opened is given");
    assert!(
        sim.world.get::<LookChangeView>(player).is_none() && sim.conversation(1).is_none(),
        "the window closes once its change is given"
    );

    let view = open(&mut sim);
    let mut darker = long_hair.clone();
    darker.colours.0.insert(TintName::new("skin"), DARK);
    sim.send(
        conn,
        ChangeLook {
            step: view.step,
            appearance: darker,
        },
    );
    sim.tick();
    assert_eq!(
        worn(&sim),
        long_hair,
        "a change of what it didn't open is refused"
    );
    let refused = sim
        .world
        .get::<LookChangeView>(player)
        .and_then(|view| view.refused.clone());
    assert_eq!(
        refused,
        Some(LookRefusal {
            option: Some(LookOptionKey::new("skin"))
        }),
        "the refusal names the option changed"
    );
}

/// A room with a stand that opens its user's hair for change, and a hero made on a skeleton whose
/// look offers hair and skin.
fn changing_room() -> Sim {
    let frame = path("skeleton", "frame");
    let content = Game::new()
        .area(
            "room",
            &Map::open(9, 9),
            json!([{
                "type": "object",
                "name": "stand",
                "title": "Stand",
                "shape": { "type": "point", "x": 4.0, "y": 4.0 },
                "look": path("prop", "stand"),
                "scripts": [{ "script": path("script", "stand_use") }],
            }]),
        )
        .script(
            "stand_use",
            "object",
            json!({
                "interacted": { "type": "on", "event": "interacted", "verb": "use", "reach": 2.0, "next": "open" },
                "open": { "type": "open_look_change", "opens": ["hair"], "first": "hair" },
            }),
        )
        .prop("stand", json!({ "type": "none" }))
        .hero("room", 4.0, 3.0)
        .skeleton_of(
            "frame",
            &rig_clips(),
            json!({
                "builds": ["male"],
                "regions": ["head", "hair"],
                "tints": [{ "name": "skin", "label": "Skin", "colour": PALE.0, "swatches": [
                    { "label": "Pale", "colour": PALE.0 },
                    { "label": "Dark", "colour": DARK.0 },
                ] }],
                "look": [
                    { "type": "parts", "key": "hair", "label": "Hair", "regions": ["hair"] },
                    { "type": "tint", "key": "skin", "label": "Skin", "tint": "skin" },
                ],
            }),
        )
        .row(
            "model_part",
            "long_hair",
            json!({ "skeleton": frame, "covers": ["hair"], "meshes": ["parts/long_hair.glb"] }),
        )
        .asset("parts/long_hair.glb", skin_glb(&rig(), &[]))
        .row(
            "model_part",
            "head",
            json!({ "skeleton": frame, "covers": ["head"], "meshes": ["parts/head.glb"] }),
        )
        .asset("parts/head.glb", skin_glb(&rig(), &[]))
        .row(
            "model",
            "man",
            json!({
                "skeleton": frame,
                "build": "male",
                "hitbox": { "radius": 0.35, "height": 2.0 },
                "parts": [path("model_part", "head")],
                "colours": { "skin": PALE.0 },
            }),
        )
        .edit("model_preset", "hero", |preset| {
            preset["model"] = json!(path("model", "man"));
        })
        .load();
    let mut sim = Sim::new(content);
    sim.serve("room")
        .accept::<InteractRequest>()
        .accept::<ConversationRequest>()
        .accept::<ChangeLook>()
        .add((
            interact::interact_request,
            dialogue::requests,
            look_change::requests,
        ))
        .plan((
            engine::core::script::run::FlowRunner::default(),
            movement::AdvanceWalks::default(),
        ))
        .add((
            interact::interactions,
            dialogue::hold,
            dialogue::refresh,
            window::hold::<LookChangeSession>,
        ));
    engine::systems::spawn_scripts(&mut sim.world);
    held_ground::hold_whole(&mut sim.world);
    sim
}

const PALE: Rgb = Rgb([250, 220, 200]);
const DARK: Rgb = Rgb([90, 60, 40]);

/// A room where a guard runs `nodes` as it wakes; a giant's body with hands and a slime's without
/// to dress it in, and a sword to show.
fn game(nodes: Value) -> Game {
    Game::new()
        .area(
            "room",
            &Map::open(9, 9),
            json!([{ "type": "life", "who": [{ "what": "guard.npc.json" }], "at": { "x": 6.0, "y": 6.0 } }]),
        )
        .hero("room", 2.0, 2.0)
        .skeleton("beast")
        .model_on("giant", "beast", 4.0, json!([]))
        .skeleton_of("blob", &rig_clips(), json!({ "hands": [] }))
        .model_on("slime", "blob", 1.0, json!([]))
        .sword()
        .npc(
            "guard",
            30.0,
            json!([{ "type": "script", "script": path("script", "guard_start") }]),
        )
        .script("guard_start", "npc", nodes)
}
