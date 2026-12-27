//! What stands beside a page to show the thing it is of: on ground of its own, whatever the world
//! of the game is, played out by the game's own mechanics over and over; and who stands in for the
//! characters that wait behind character select.

use editor::app::Editor;
use editor::stage::Scenario;
use editor::stage::live::{LiveShown, LiveWorld};
use editor::tabs::EditorPage;
use engine::core::content::{Content, ContentFile};
use engine::core::render::{WorldPlace, facing_rotation};
use engine::core::time::UnixMillis;
use engine::core::units::{Meters, Seconds};
use engine::systems::actor::BodyDef;
use engine::systems::area::AreaDef;
use engine::systems::area::practice::with_practice_ground;
use engine::systems::skill::SkillDef;
use engine::systems::status::{StatusEffectDef, StatusEffectId};
use serde_json::{Value, json};
use testkit::{Game, chain, path};

use crate::page::TallPage;
use crate::support;

const FRAME: Seconds = Seconds(0.05);
const START: UnixMillis = UnixMillis(1_000_000);

/// What `scenario` shows frame by frame for `lasts`, and why the game refused it, where it did.
fn played(
    content: &Content,
    scenario: Scenario,
    lasts: Seconds,
) -> (Vec<LiveShown>, Option<String>) {
    let mut live = LiveWorld::build(content, &scenario, (0, START)).expect("the scene is set");
    let frames = (lasts.0 / FRAME.0) as usize;
    let mut now = START;
    let shown = (0..frames)
        .map(|_| {
            now = now.after(FRAME);
            live.step(now);
            live.shown()
        })
        .collect();
    (shown, live.refused)
}

fn game() -> Game {
    support::game()
        .asset("icons/skill.png", testkit::png(1, 1))
        .asset("icons/halo.png", testkit::png(1, 1))
        .status(
            "blessed",
            json!({ "name": "Blessed", "icon": "icons/halo.png", "kind": "buff", "pop_colour": [255, 255, 255] }),
        )
}

/// How many times `held` turns from not so to so.
fn begins(held: impl Iterator<Item = bool>) -> usize {
    let held: Vec<bool> = std::iter::once(false).chain(held).collect();
    held.windows(2).filter(|two| !two[0] && two[1]).count()
}

/// A status's page shows it put on, held and taken off again, over and over, on the body picked,
/// told over its bearer's head as in play.
#[test]
fn a_status_is_put_on_and_taken_off_over_and_over() {
    let content = with_practice_ground(&game().load());
    let effect: StatusEffectId = (content
        .by_path::<StatusEffectDef>(&path("status_effect", "blessed")))
    .expect("the status");
    let body = content
        .by_path::<BodyDef>(&path("body", "hero"))
        .expect("a body");
    let scenario = Scenario::Status { body, effect };
    let (shown, refused) = played(&content, scenario, Seconds(11.0));
    assert_eq!(refused, None);
    let holds = |shown: &LiveShown| shown.statuses.contains(&effect);
    assert_eq!(begins(shown.iter().map(holds)), 2, "put on again once off");
    assert!(!holds(&shown[0]), "it begins without");
    assert!(
        shown
            .iter()
            .all(|shown| shown.actors.len() == 1 && shown.actors[0].now.appearance.body == body),
        "one bearer, in the body picked"
    );
    let put_on = shown.iter().position(holds).expect("put on");
    assert!(
        shown[put_on..].iter().any(|shown| !shown.pops.is_empty()),
        "told over its bearer"
    );
}

/// A skill's page shows a use of it over and over, by someone who has it and on whoever it is
/// for, its marks on the ground while it is aimed; one that is never used shows someone at rest.
#[test]
fn a_skill_is_aimed_and_used_on_whom_it_is_for_over_and_over() {
    let hurts = |whom: &str| json!([{ "damage": { "type": "none", "amount": 1.0, "who": testkit::told(whom) } }]);
    let bless = |whom: Value| json!([{ "apply": { "status": path("status_effect", "blessed"), "who": whom, "for": 1.0 } }]);
    let user = json!({ "type": "user" });
    let cone = json!({ "cone": { "angle": 90.0, "length": 4.0 } });
    let circle = json!({ "circle": { "radius": 2.0 } });
    let cases = [
        (
            "one foe",
            json!({ "target": "enemy", "range": 6.0 }),
            hurts("target"),
            (2, true),
        ),
        (
            "one friend",
            json!({ "target": "ally", "range": 6.0 }),
            bless(testkit::told("target")),
            (2, true),
        ),
        (
            "foes in a circle",
            json!({ "target": "enemy", "range": 8.0, "area": circle }),
            hurts("targets"),
            (4, true),
        ),
        (
            "foes round the user",
            json!({ "target": "enemy", "area": cone, "area_from": "self" }),
            hurts("targets"),
            (4, true),
        ),
        (
            "the user alone",
            json!({ "target": "self" }),
            bless(user),
            (1, false),
        ),
    ];
    for (what, fields, does, (stand, marked)) in cases {
        let mut skill = json!({
            "name": "Trick", "icon": "icons/skill.png", "points": [1], "cooldown": 30.0,
            "script": chain(json!({ "when_used": {} }), does),
        });
        for (field, value) in fields.as_object().expect("fields") {
            skill[field] = value.clone();
        }
        let content = with_practice_ground(&game().row("skill", "trick", skill).load());
        let skill = content
            .by_path::<SkillDef>(&path("skill", "trick"))
            .expect("the skill");
        let (shown, refused) = played(&content, Scenario::Skill { skill }, Seconds(12.0));
        assert_eq!(refused, None, "{what}");
        let last = shown.last().expect("a frame");
        assert_eq!(last.actors.len(), stand, "{what}: those there");
        let aimed = begins(shown.iter().map(|shown| !shown.effects.is_empty()));
        assert_eq!(aimed > 1, marked, "{what}: marks {aimed} times");
    }

    let known = json!({ "name": "Trick", "icon": "icons/skill.png", "points": [1] });
    let content = with_practice_ground(&game().row("skill", "trick", known).load());
    let skill = content
        .by_path::<SkillDef>(&path("skill", "trick"))
        .expect("the skill");
    let (shown, refused) = played(&content, Scenario::Skill { skill }, Seconds(4.0));
    assert_eq!(refused, None);
    let still = |shown: &LiveShown| shown.effects.is_empty() && shown.pops.is_empty();
    assert!(
        shown.iter().all(still),
        "nothing goes on of what is only known"
    );
}

/// Behind character select a body picked under the slots stands in each of them, as high off the
/// ground as it keeps and turned as the slot says, until it is taken away again.
#[test]
fn a_body_picked_under_the_slots_of_character_select_waits_in_each_of_them() {
    const KEPT_AT: f32 = 1.5;
    let hovering = game().edit("body", "hero", |hero| {
        hero["hovers"] = json!({ "height": KEPT_AT, "eases": 0.5 });
    });
    let scratch = tempfile::tempdir().expect("scratch");
    let mut editor = support::open(hovering, &scratch);
    let select = path("area", testkit::CHARACTER_SELECT_AREA);
    let area = editor.read::<AreaDef>(&select).and_then(Result::ok);
    let slots = area
        .and_then(|area| area.overlook.clone())
        .expect("slots")
        .slots;
    let mut page = TallPage::of(&mut editor, EditorPage::for_row(AreaDef::TABLE, &select));
    let cast = |editor: &Editor| {
        let asked = editor.views.area.viewports.asked();
        asked.last().expect("the area is shown").cast.clone()
    };
    assert_eq!(cast(&editor).len(), 0, "nobody waits yet");

    page.click_on(&mut editor, "Preview character");
    let hero = page.drawn.choice(&editor.name_of(&path("body", "hero")));
    page.click(&mut editor, hero);
    let waiting = cast(&editor);
    assert_eq!(waiting.len(), slots.len());
    for (stood, slot) in waiting.iter().zip(&slots) {
        let at = WorldPlace {
            rotation: facing_rotation(slot.facing.radians()),
            ..WorldPlace::at(slot.at, Meters(f64::from(KEPT_AT)))
        };
        assert_eq!(stood.place, at);
    }

    let name = editor.name_of(&path("body", "hero"));
    let cross = ui::glyph::Mark::Cross.text(1.0).text().to_owned();
    page.click(&mut editor, page.drawn.following(&name, &cross));
    assert_eq!(cast(&editor).len(), 0, "only the slots again");
}
