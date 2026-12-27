use std::collections::BTreeMap;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::{Arc, LazyLock};

use bevy_ecs::prelude::*;
use engine::core::content::{Content, ContentFile};
use engine::core::math::Offset;
use engine::core::script::{
    Arrow, Behaving, Behaviour, EventDef, EventKind, Facts, Instances, Lowered, Node, Owner,
    OwnerRow, Procedure, ScriptSite, StepFault, Variable, compile_lowered, lower_behaviour,
};
use engine::systems::actor::BodyDef;
use engine::systems::area::AreaDef;
use engine::systems::area::PropDef;
use engine::systems::command::{COMMAND_RUNNER, TerminalCommandDef};
use engine::systems::crafting::RecipeBookDef;
use engine::systems::item::ItemDef;
use engine::systems::npc::{NPC_RUNNER, NpcDef};
use engine::systems::quest::QuestDef;
use engine::systems::shop::ShopDef;
use engine::systems::skill::SkillDef;
use engine::systems::status::StatusEffectDef;
use serde_json::{Value, json};
use testkit::{Declared, Game, Sim, chain, path, told};

use crate::game::{game, parse_in, spawn};

/// A game with everything a step can name.
pub fn content() -> &'static Content {
    static CONTENT: LazyLock<Content> = LazyLock::new(|| load(goods()));
    &CONTENT
}

/// Loads a game with the routines among its files.
pub fn load(game: Game) -> Content {
    try_load(game).unwrap_or_else(|report| panic!("{report}"))
}

pub fn try_load(game: Game) -> Result<Content, String> {
    game.try_load().map_err(|report| report.to_string())
}

/// `game` with the routine `name`, whose script and what it asks for are `fields`.
pub fn routine(game: Game, name: &str, fields: &Value) -> Game {
    game.routine(name, fields.clone())
}

/// The test game with the things its scripts leave out.
fn goods() -> Game {
    let icon = json!("icons/status.png");
    game()
        .shader("immune_pop")
        .sfx("quest_accepted")
        .mark("quest_ready")
        .mark("quest_offered")
        .mark("quest_in_progress")
        .mark("quest_locked")
        .mark("repeatable_ready")
        .mark("repeatable_offered")
        .row("damage_types", "fire", json!({ "name": "Fire", "icon": icon }))
        .row(
            "status_types",
            "venom",
            json!({ "name": "Venom", "description": "Poison.", "harmful": true }),
        )
        .row("skill_types", "spell", json!({ "name": "Spell", "icon": icon }))
        .status(
            "stoic",
            json!({
                "name": "Status",
                "icon": icon,
                "kind": "buff",
                "while_active": [{ "ward": { "statuses": { "status": path("status_effect", "guarded") } } }],
            }),
        )
        .row(
            "skill",
            "mend",
            json!({
                "name": "Mend",
                "icon": icon,
                "points": [1],
                "script": chain(json!({ "when_used": {} }), json!([
                    { "heal": { "amount": 1, "who": told("target") } },
                ])),
            }),
        )
        .row("skill", "tough", json!({ "name": "Tough", "icon": icon, "points": [1] }))
        .prop("fire", json!([]))
        .prop("logs", json!([]))
        .mark("anvil")
        .row("work", "forge", json!({ "move": "forge" }))
        .row(
            "recipe_book",
            "smithing",
            json!({
                "mark": testkit::mark("anvil"),
                "work": "forge",
                "recipes": [{
                    "key": "pass",
                    "makes": [{ "item": path("item", "pass"), "count": 1 }],
                    "from": [{ "item": path("item", "gold"), "count": 1 }],
                    "takes": 0.1,
                    "mastery": true,
                }],
            }),
        )
        .body("mare", 2.0)
        .plays(
            "hero",
            json!({ "nod": "idle", "sit": "walk", "sleep": "walk", "forge": "attack" }),
        )
        .slots("hero", &["head"])
        .ridden(
            "mare",
            json!({
                "name": "Mare",
                "seat": { "joint": "body" },
                "rides": "sit",
                "travels": "riding",
                "reach": 3.0,
                "barred": "step_off",
            }),
        )
        .worn("helm", json!({ "category": "head" }))
        .routine(
            "bank",
            json!({
                "asks": {
                    "fee": { "takes": "whole_number" },
                    "payer": { "takes": "player_here" },
                },
                "script": chain(json!({ "when_run": {} }), json!([
                    { "take": {
                        "items": [{ "item": path("item", "gold"), "count": told("fee") }],
                        "who": told("payer"),
                    } },
                    { "keep": { "name": "paid", "value": true } },
                ])),
            }),
        )
}

/// The owner of the kind `kind` that the tests give a behaviour.
pub fn owner(content: &Content, kind: &str) -> OwnerRow {
    fn of<Row: ContentFile>(content: &Content, name: &str) -> (&'static str, u32) {
        let row = content.declared::<Row>(name);
        (Row::TABLE, row.unwrap_or_else(|| panic!("no {name}")).raw())
    }
    let field = content.declared::<AreaDef>("field").expect("the field");
    let (table, row) = match kind {
        "item" => of::<ItemDef>(content, "map"),
        "skill" => of::<SkillDef>(content, "strike"),
        "status_effect" => of::<StatusEffectDef>(content, "guarded"),
        "mount" => of::<BodyDef>(content, "mare"),
        "npc" => of::<NpcDef>(content, "fighter"),
        "shop" => of::<ShopDef>(content, "box"),
        "quest" => of::<QuestDef>(content, "plea"),
        "recipe_book" => of::<RecipeBookDef>(content, "smithing"),
        "resource" => of::<PropDef>(content, "fire"),
        "object" => return OwnerRow::of_object(field, 0),
        "area" => return OwnerRow::of_area(field),
        "command" => {
            return OwnerRow {
                kind: COMMAND_RUNNER,
                table: TerminalCommandDef::TABLE,
                row: 0,
                object: None,
            };
        }
        kind => panic!("nothing here is a {kind}"),
    };
    let area = OwnerRow::of_area(field);
    let kind = engine::core::script::RunnerKind::named(kind).expect("a kind of owner");
    OwnerRow {
        kind,
        table,
        row,
        object: area.object,
    }
}

/// Lowers `behaviour` for the test owner of the kind `kind`.
pub fn lower(
    content: &Content,
    kind: &str,
    behaviour: Value,
    facts: Facts,
    inputs: BTreeMap<String, Variable>,
) -> Result<Vec<Arc<Lowered>>, Vec<StepFault>> {
    lower_read(content, kind, &parse_in(content, behaviour), facts, inputs)
}

pub fn lower_read(
    content: &Content,
    kind: &str,
    behaviour: &Behaviour,
    facts: Facts,
    inputs: BTreeMap<String, Variable>,
) -> Result<Vec<Arc<Lowered>>, Vec<StepFault>> {
    let behaving = Behaving {
        content,
        row: owner(content, kind),
        site: ScriptSite {
            file: format!("test.{kind}.json"),
            pointer: String::new(),
        },
        label: format!("test.{kind}.json"),
        identity: format!("test.{kind}.json"),
        inputs,
        facts,
    };
    lower_behaviour(&behaving, behaviour)
}

/// Checks every case, and fails once all are, so one that is wrong doesn't hide the rest.
pub fn each<Case>(cases: impl IntoIterator<Item = Case>, check: impl Fn(Case)) {
    let wrong = cases
        .into_iter()
        .map(|case| catch_unwind(AssertUnwindSafe(|| check(case))))
        .filter(Result::is_err)
        .count();
    assert_eq!(wrong, 0, "cases are wrong, each told above");
}

/// The rules a behaviour breaks, told as whoever wrote it reads them.
pub fn refused(content: &Content, kind: &str, behaviour: Value) -> Vec<String> {
    match compiled(content, kind, behaviour) {
        Ok(_) => Vec::new(),
        Err(faults) => faults,
    }
}

pub fn compiled(
    content: &Content,
    kind: &str,
    behaviour: Value,
) -> Result<Vec<Arc<Procedure>>, Vec<String>> {
    let lowered =
        lower(content, kind, behaviour, Facts::default(), BTreeMap::new()).map_err(|faults| {
            let told = |fault: &StepFault| {
                format!(
                    "{} at {}: {}",
                    fault.rule, fault.site.pointer, fault.expected
                )
            };
            faults.iter().map(told).collect::<Vec<_>>()
        })?;
    lowered
        .iter()
        .map(|lowered| {
            compile_lowered(
                content,
                owner(content, kind),
                "test",
                lowered,
                &BTreeMap::new(),
            )
            .map_err(|error| vec![error.to_string()])
        })
        .collect()
}

/// A fighter beside `player` that does `behaviour` and nothing else.
pub fn doer(sim: &mut Sim, player: Entity, behaviour: Value) -> (Entity, Owner) {
    let content = sim.content().clone();
    let procedures =
        compiled(&content, "npc", behaviour).unwrap_or_else(|faults| panic!("{faults:#?}"));
    let npc = spawn(sim, "fighter", player, Offset::new(1.0, 0.0), u32::MAX);
    let owner = Owner::Entity(NPC_RUNNER, npc);
    let mut instances = sim.world.resource_mut::<Instances>();
    instances.remove_owner(owner);
    instances.spawn_owner(owner, procedures);
    sim.tick();
    (npc, owner)
}

pub fn raise<E: EventDef>(sim: &mut Sim, owner: Owner, subject: Entity) {
    sim.world.resource_mut::<Instances>().raise(
        owner,
        EventKind::of::<E>(),
        Some(subject),
        Vec::new(),
        |_| true,
    );
    sim.tick();
}

/// The nodes a flow comes to from an event, in the order it does: what each does, and the number
/// of the node each of its ways on leads to.
pub fn flow_order(
    content: &Content,
    nodes: &BTreeMap<String, Node>,
) -> Vec<(Value, Vec<Option<usize>>)> {
    let (entry, _) = nodes
        .iter()
        .find(|(_, node)| matches!(node, Node::On { .. }))
        .expect("an event");
    let mut order: Vec<&str> = Vec::new();
    let mut ahead = vec![entry.as_str()];
    while let Some(name) = ahead.pop() {
        if order.contains(&name) {
            continue;
        }
        order.push(name);
        ahead.extend(
            nodes[name]
                .exits()
                .into_iter()
                .rev()
                .filter_map(|(_, to)| to.to()),
        );
    }
    let number = |to: &Arrow| {
        to.to()
            .and_then(|to| order.iter().position(|name| *name == to))
    };
    order
        .iter()
        .map(|name| {
            let leads = nodes[*name]
                .exits()
                .into_iter()
                .map(|(_, to)| number(to))
                .collect();
            (does(content, &nodes[*name]), leads)
        })
        .collect()
}

/// What a node does, without where it goes on.
fn does(content: &Content, node: &Node) -> Value {
    use engine::core::content::{ContentScope, with_content};
    if let Node::RunPart(run) = node {
        return json!({ "runs": flow_order(content, &run.callee.nodes), "keeps": run.keeps });
    }
    let mut node = node.clone();
    for (_, to) in node.exits_mut() {
        to.point(None);
    }
    with_content(ContentScope::of(content), || serde_json::to_value(&node))
        .0
        .expect("a node is written")
}
