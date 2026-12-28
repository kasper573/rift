//! What an edit does is seen as soon as it is made: what a view asks its stage to draw holds it
//! before the game has loaded with it, on an area's page and beside any other thing's.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use bevy::math::{DVec3, Vec3};
use editor::app::Editor;
use editor::deletion;
use editor::project::{ContentEdit, json_bytes};
use editor::row_form;
use editor::rows;
use editor::tabs::{EditorPage, page_in_front};
use editor::views::area::brush::{
    Brush, HeldStroke, PlayedOn, SculptMode, Stroke, StrokeKind, commit,
};
use editor::views::area::draw::{DrawShape, Gesture};
use editor::views::area::kinds::{Armed, Kind, ReadyCard};
use editor::views::area::overlays::LineDrawn;
use editor::views::area::viewport::Request;
use editor::views::area::{AreaSnapshot, nodes, scene_tree, view_key};
use editor::views::preview_face::PreviewFace;
use editor::views::prop;
use engine::core::content::{
    Content, ContentFile, ContentId, FileShape, FileWriter, RULES_FILE, SETTINGS_FILE,
    default_file, fields_file, write_into,
};
use engine::core::math::{Pos, Rect, Rgb, Size};
use engine::core::time::UnixMillis;
use engine::core::units::{Degrees, MeterSize, Meters};
use engine::core::vfx::VfxDef;
use engine::core::work::Work;
use engine::systems::actor::BodyDef;
use engine::systems::actor::appearance::BodySize;
use engine::systems::area::prop::{PropDef, PropLight, PropPlacement, Scatter};
use engine::systems::area::scene::scene_file;
use engine::systems::area::thing::Thing;
use engine::systems::area::{
    self, AreaDef, AreaModule, AreaPlace, LaidModule, TerrainDef, WeatherDef,
};
use engine::systems::build::building::{BuildingDressing, DressedBy};
use engine::systems::build::{BuildingDef, FloorDef, WallDef};
use engine::systems::combat::damage_type::DamageTypeDef;
use engine::systems::item::ItemDef;
use engine::systems::liquid::LiquidDef;
use engine::systems::npc::NpcDef;
use engine::systems::quest::QuestDef;
use engine::systems::registry;
use engine::systems::skill::SkillDef;
use engine::systems::status::StatusEffectDef;
use engine::systems::way::WayDef;
use serde_json::{Value, json};
use testkit::{
    BARREL, GRAVEL, STEP, TURF, YARD, box_footprint, chain, held_otherwise, one_of_each, path,
    told, village, yard,
};
use ui::egui::{self, epaint::Vertex};

use crate::page::{Page, node};
use crate::support::{self, Frames, Window, area};

/// Every kind of edit of an area shows on its stage before the game has loaded with it, one laid
/// upon the other, and the stage stands as it did once it has.
#[test]
fn an_edit_of_an_area_is_on_its_stage_before_the_game_has_loaded_with_it() {
    let scratch = tempfile::tempdir().expect("scratch");
    let mut editor = support::open(yard(), &scratch);
    let mut frames = Frames::new(egui::vec2(1400.0, 900.0));
    let mut edited = |what: &str, edit: &dyn Fn(&mut Editor), shows: &dyn Fn(&Request) -> bool| {
        support::area_frames(&mut frames, &mut editor, &area(), Vec::new());
        let on_stage = |editor: &Editor| shows(asked(editor));
        assert!(!on_stage(&editor), "{what} is not there before");
        edit(&mut editor);
        support::followed(&mut editor);
        support::area_frames(&mut frames, &mut editor, &area(), Vec::new());
        assert!(waits_for_a_load(&editor), "{what}: the game hasn't loaded");
        assert!(on_stage(&editor), "{what}: {}", support::told(&editor));
        holds_what_a_load_does(&editor, what);
    };
    let barrel = |asked: &Request| -> Option<PropPlacement> {
        let mut props = asked.picture.area.placed_props();
        props.find(|prop| prop.at == Pos::new(8.0, 8.0)).cloned()
    };
    edited(
        "a thing turned",
        &|editor| {
            change_module(editor, "/0", |module| match module {
                AreaModule::Thing(thing) => thing.turn = Degrees(90.0),
                other => panic!("the barrel is a thing: {:?}", other.kind()),
            });
        },
        &|asked| barrel(asked).is_some_and(|barrel| barrel.yaw == Degrees(90.0)),
    );
    edited(
        "a thing made bigger",
        &|editor| {
            change_module(editor, "/0", |module| match module {
                AreaModule::Thing(thing) => thing.scale = 2.0,
                other => panic!("the barrel is a thing: {:?}", other.kind()),
            });
        },
        &|asked| barrel(asked).is_some_and(|barrel| barrel.scale == 2.0),
    );

    let lane = Armed::File(path("way", "lane"));
    let gravel_at = |x: f64, y: f64| {
        move |asked: &Request| ground_at(asked, Pos::new(x, y)) == path("terrain", GRAVEL)
    };
    let across = Gesture::drag(DrawShape::Line, Pos::new(10.0, 30.0), Pos::new(40.0, 30.0));
    edited(
        "a road drawn",
        &|editor| lay(editor, &lane, None, &across),
        &gravel_at(25.0, 30.0),
    );
    edited(
        "a road widened",
        &|editor| {
            change_module(editor, "/1", |module| match module {
                AreaModule::Way(way) => way.width = Some(Meters(8.0)),
                other => panic!("the road is a way: {:?}", other.kind()),
            });
        },
        &gravel_at(25.0, 33.0),
    );
    edited("a road deleted", &|editor| delete(editor, "/1"), &|asked| {
        ground_at(asked, Pos::new(25.0, 30.0)) == path("terrain", TURF)
    });
    edited(
        "a kind of road deleted once no road is of it",
        &|editor| {
            let mut edit = ContentEdit::new("Delete the lane");
            edit.remove(path("way", "lane"));
            assert!(editor.apply(edit), "{}", support::told(editor));
        },
        &|asked| {
            asked
                .content
                .by_path::<WayDef>(&path("way", "lane"))
                .is_none()
        },
    );

    let strewn = |asked: &Request, x: f64, y: f64| {
        let within = Rect::new(Pos::new(x - 3.0, y - 3.0), Size::new(6.0, 6.0));
        asked.picture.area.props_within(within).len()
    };
    let scatter = Armed::Ready(ReadyCard::Scatter);
    let drag = |from: (f64, f64), to: (f64, f64)| {
        let [from, to] = [from, to].map(|(x, y)| Pos::new(x, y));
        Gesture::drag(DrawShape::Patch, from, to)
    };
    edited(
        "a scatter drawn",
        &|editor| {
            let barrel = id_of::<PropDef>(editor, BARREL);
            let barrels = AreaModule::Place(AreaPlace {
                scatter: Some(Scatter {
                    props: vec![barrel],
                    per_square_meter: 0.5,
                    ..Scatter::default()
                }),
                ..AreaPlace::default()
            });
            lay(
                editor,
                &scatter,
                Some(barrels),
                &drag((30.0, 40.0), (50.0, 60.0)),
            );
        },
        &|asked| strewn(asked, 35.0, 45.0) > 0 && strewn(asked, 45.0, 55.0) > 0,
    );
    edited(
        "a box cut from a scatter",
        &|editor| {
            let hole = drag((41.0, 51.0), (52.0, 62.0)).taking_away();
            lay(editor, &scatter, None, &hole);
        },
        &|asked| strewn(asked, 35.0, 45.0) > 0 && strewn(asked, 45.0, 55.0) == 0,
    );

    let hill = Pos::new(20.0, 50.0);
    edited("ground raised", &|editor| raise(editor, hill), &|asked| {
        asked
            .picture
            .area
            .heights
            .whole(testkit::off())
            .height_at(hill)
            > Meters(0.1)
    });
    edited(
        "a thing deleted",
        &|editor| delete(editor, "/0"),
        &|asked| barrel(asked).is_none(),
    );

    let stood = |editor: &Editor| -> (Vec<PropPlacement>, Meters) {
        let area = &asked(editor).picture.area;
        let props = area.props_within(area.size.bounds());
        (props, area.heights.whole(testkit::off()).height_at(hill))
    };
    let before = stood(&editor);
    support::settled(&mut editor);
    support::area_frames(&mut frames, &mut editor, &area(), Vec::new());
    assert_eq!(
        stood(&editor),
        before,
        "the load changes nothing on the stage"
    );
}

/// An edit of a thing shows beside its page before the game has loaded with it.
#[test]
fn an_edit_of_a_thing_is_beside_its_page_before_the_game_has_loaded_with_it() {
    let scratch = tempfile::tempdir().expect("scratch");
    let mut editor = support::open(village(), &scratch);
    let mut frames = Frames::new(egui::vec2(1000.0, 900.0));
    let mut edited = |what: &str,
                      (table, name): (&str, &str),
                      edit: &dyn Fn(&mut Editor, &str) -> bool,
                      shows: &dyn Fn(&Editor) -> bool| {
        let key = path(table, name);
        let mut beside = |editor: &mut Editor| {
            support::settle(editor, |editor| {
                frames.run(Vec::new(), |ui| match table {
                    PropDef::TABLE => prop::show(editor, ui, &key),
                    _ => row_form::preview::show(editor, ui, table, &key),
                })
            })
        };
        beside(&mut editor);
        assert!(!shows(&editor), "{what} is not there before");
        assert!(
            edit(&mut editor, &key),
            "{what}: {}",
            support::told(&editor)
        );
        support::followed(&mut editor);
        beside(&mut editor);
        assert!(waits_for_a_load(&editor), "{what}: the game hasn't loaded");
        assert!(shows(&editor), "{what} shows");
    };
    edited(
        "a prop's light",
        (PropDef::TABLE, BARREL),
        &|editor, key| {
            changed(editor, key, |prop: &mut PropDef| {
                let at = (Pos::origin(), Meters(1.0));
                prop.light = Some(PropLight::starting(Rgb::WHITE, at.0, at.1));
            })
        },
        &|editor| {
            let content = &asked(editor).content;
            let barrel = content.by_path::<PropDef>(&path("prop", BARREL));
            barrel.expect("the barrel").get(content).light.is_some()
        },
    );
    edited(
        "a building's dressing",
        (BuildingDef::TABLE, "hut"),
        &|editor, key| {
            let barrel = id_of::<PropDef>(editor, BARREL);
            changed(editor, key, |hut: &mut BuildingDef| {
                hut.dressing.push(BuildingDressing {
                    scatter: Scatter {
                        props: vec![barrel],
                        per_square_meter: 1.0,
                        ..Scatter::default()
                    },
                    by: DressedBy::Walls,
                    reach: Meters(3.0),
                });
            })
        },
        &|editor| {
            let asked = asked(editor);
            let area = &asked.picture.area;
            let barrel = path("prop", BARREL);
            let props = area.props_within(area.size.bounds());
            (props.iter()).any(|prop| prop.prop.path(&asked.content) == barrel)
        },
    );
    edited(
        "a kind of wall's height",
        (WallDef::TABLE, "plain"),
        &|editor, key| {
            changed(editor, key, |plain: &mut WallDef| {
                plain.height = Meters(6.0);
            })
        },
        &|editor| {
            let area = &asked(editor).picture.area;
            area.built_shapes()
                .any(|shape| shape.high.y - shape.low.y > 5.0)
        },
    );
    let as_big_as = |size: f32| {
        move |editor: &Editor| {
            let stands = asked(editor).cast[0].place.scale;
            stands.abs_diff_eq(Vec3::splat(size), 1e-4)
        }
    };
    edited(
        "the size every creature starts from",
        (NpcDef::TABLE, "wolf"),
        &|editor, _| {
            rewrite(editor, &default_file(NpcDef::TABLE), |text| {
                let mut fields: Value = serde_json::from_str(&text).expect("json");
                fields["size"] = json!(1.2);
                fields.to_string()
            });
            true
        },
        &as_big_as(1.2),
    );
    edited(
        "a creature's size",
        (NpcDef::TABLE, "wolf"),
        &|editor, key| {
            changed(editor, key, |wolf: &mut NpcDef| {
                wolf.size = Some(BodySize(1.5));
            })
        },
        &as_big_as(1.5),
    );
    edited(
        "the size of a creature's body",
        (NpcDef::TABLE, "wolf"),
        &|editor, _| {
            changed(editor, &path("body", "beast"), |beast: &mut BodyDef| {
                beast.size = BodySize(2.0);
            })
        },
        &as_big_as(3.0),
    );

    editor.views.preview.skill_face = PreviewFace::Card;
    let mut card = |editor: &mut Editor, (table, name): (&str, &str)| -> Vec<Vertex> {
        frames.run(Vec::new(), |ui| {
            row_form::preview::show(editor, ui, table, &path(table, name));
        });
        let (card, _) = editor.form.staged.pop().expect("a card on its stage");
        let runs = card.runs.into_iter();
        runs.flat_map(|run| run.mesh.vertices).collect()
    };
    let call_the_wolf = |editor: &mut Editor, name: &str| {
        changed(editor, &path("npc", "wolf"), |wolf: &mut NpcDef| {
            wolf.name = name.into();
        })
    };
    type Edited<'e> = (&'e str, (&'e str, &'e str), &'e dyn Fn(&mut Editor) -> bool);
    let cases: [Edited; 4] = [
        (
            "a quest's goals in their new order",
            (QuestDef::TABLE, "hunt"),
            &|editor| {
                let hunt = path(QuestDef::TABLE, "hunt");
                changed(editor, &hunt, |hunt: &mut QuestDef| hunt.goals.reverse())
            },
        ),
        (
            "the name of what a text refers to, through a thing named after it",
            (QuestDef::TABLE, "feast"),
            &|editor| call_the_wolf(editor, "Old Grey"),
        ),
        (
            "the name of what a row of the rules is named after",
            (SkillDef::TABLE, "snap"),
            &|editor| call_the_wolf(editor, "Fenrir"),
        ),
        (
            "the name of a thing renamed, and its file with it",
            (QuestDef::TABLE, "feast"),
            &|editor| rows::rename(editor, &path("npc", "wolf"), "Hati").is_ok(),
        ),
    ];
    for (what, of, edit) in cases {
        let before = card(&mut editor, of);
        assert!(edit(&mut editor), "{what}: {}", support::told(&editor));
        support::followed(&mut editor);
        let after = card(&mut editor, of);
        assert!(waits_for_a_load(&editor), "{what}: the game hasn't loaded");
        assert_ne!(after, before, "{what} on its card");
        support::settled(&mut editor);
        assert_eq!(
            card(&mut editor, of),
            after,
            "{what}: the load changes nothing on it"
        );
    }
}

/// A page draws its stage on every frame from the first that shows it, whatever changes under it:
/// while an edit is taken in, as the page is opened again after one, and as it comes to show another
/// thing. What stood stays until the next stands. The bare stage is there on a page's first frame.
#[test]
fn a_page_keeps_showing_its_stage_while_the_next_is_made() {
    let scratch = tempfile::tempdir().expect("scratch");
    let game =
        (one_of_each().prop("crate", box_footprint(1.0, 1.0))).edit("item", "tooth", |tooth| {
            tooth["look"] = json!(path("prop", BARREL))
        });
    let mut editor = support::open(game, &scratch);
    let mut window = Window::new(1600.0);
    window.frame(&mut editor, Vec::new());
    editor.views.preview.skill_face = PreviewFace::Model;
    editor.views.now = Some(UnixMillis(1_000_000));
    let made_for_it = [
        PropDef::TABLE,
        TerrainDef::TABLE,
        LiquidDef::TABLE,
        WeatherDef::TABLE,
        WallDef::TABLE,
        FloorDef::TABLE,
        WayDef::TABLE,
        BuildingDef::TABLE,
    ];
    let bare = [
        BodyDef::TABLE,
        NpcDef::TABLE,
        VfxDef::TABLE,
        StatusEffectDef::TABLE,
        SkillDef::TABLE,
    ];
    let files = editor.project.as_ref().expect("a project").files.clone();
    let first = |table: &str| files.paths_of(table).swap_remove(0);
    let (tooth, sword) = (path("item", "tooth"), path("item", "sword"));
    for item in [&tooth, &sword] {
        editor::views::item::ensure_view(&mut editor, item);
        editor.views.item.view_mut(item).page = PreviewFace::Model;
    }
    let pages = (made_for_it.iter().map(|table| (first(table), false)))
        .chain(bare.iter().map(|table| (first(table), true)))
        .chain([(tooth.clone(), false), (sword, true)]);
    let open = |editor: &mut Editor, key: &str| {
        editor.open_page(EditorPage::of_file(&files, key).expect("a page"));
    };
    let elsewhere = path("quest", "hunt");
    for (nth, (key, is_bare)) in pages.enumerate() {
        let mut frames = |editor: &mut Editor| -> Vec<bool> {
            let mut drawn = Vec::new();
            support::settle(editor, |editor| {
                let before = editor.views.area.viewports.asked().len();
                editor.poll_project();
                window.pass(editor, Vec::new());
                let mut asked = editor.views.area.viewports.asked()[before..].iter();
                drawn.push(asked.any(|asked| asked.key.contains(&key)));
            });
            drawn
        };
        let edit = |editor: &mut Editor, time: usize| {
            let name = format!("Boar {nth} {time}");
            let boar = path("npc", "boar");
            assert!(changed(editor, &boar, |boar: &mut NpcDef| {
                boar.name = name.as_str().into();
            }));
        };
        open(&mut editor, &key);
        let drawn = frames(&mut editor);
        assert_eq!(drawn.last(), Some(&true), "{key} has a stage");
        assert!(!is_bare || drawn[0], "{key} stands on the bare stage");

        edit(&mut editor, 0);
        let drawn = frames(&mut editor);
        assert!(drawn.iter().all(|drawn| *drawn), "{key} edited: {drawn:?}");

        open(&mut editor, &elsewhere);
        edit(&mut editor, 1);
        frames(&mut editor);
        open(&mut editor, &key);
        let drawn = frames(&mut editor);
        assert!(drawn.iter().all(|drawn| *drawn), "{key} again: {drawn:?}");

        if key == tooth {
            rewrite(&mut editor, &key, |text| {
                text.replace(&path("prop", BARREL), &path("prop", "crate"))
            });
            let drawn = frames(&mut editor);
            assert!(drawn.iter().all(|drawn| *drawn), "{key} changed: {drawn:?}");
        }
    }
}

/// A script's diagram says what an edit makes of it on the frame after the edit: what a node is
/// given where it stands, and what a thing a node names is called since.
#[test]
fn a_scripts_nodes_say_what_an_edit_makes_them_before_the_game_has_loaded_with_it() {
    let scratch = tempfile::tempdir().expect("scratch");
    let takes = json!([{ "item": path("item", "sword") }]);
    let steps = json!([
        { "take": { "items": takes, "who": told("player") } },
        { "wait": { "seconds": 4 } },
    ]);
    let talk = json!({ "when_talked_to": { "reach": 2.0 } });
    let does = json!({ "script": chain(talk, steps) });
    let game = village().sword().npc("bram", 8.0, does);
    let mut editor = support::open(game, &scratch);
    let mut page = Page::of(&mut editor, NpcDef::TABLE, "bram");
    let head = |page: &Page, word: &str| {
        let stands = node(&page.thing, word).rect;
        stands.center_top() + egui::vec2(0.0, 18.0)
    };

    page.click(&mut editor, head(&page, "wait"));
    let seconds = page.box_of("/script/nodes/wait/wait/seconds");
    page.type_unwaited(&mut editor, seconds, "7");
    support::followed(&mut editor);
    for events in support::click(head(&page, "take")) {
        page.run(&mut editor, events);
    }
    assert!(waits_for_a_load(&editor), "the game hasn't loaded");
    assert_eq!(node(&page.thing, "wait").said, "wait 7 s");

    support::settled(&mut editor);
    for events in support::click(head(&page, "wait")) {
        page.run(&mut editor, events);
    }
    let sword = path("item", "sword");
    assert!(!node(&page.thing, "take").said.contains("Excalibur"));
    assert!(changed(&mut editor, &sword, |sword: &mut ItemDef| {
        sword.name = "Excalibur".into();
    }));
    support::followed(&mut editor);
    page.run(&mut editor, Vec::new());
    assert!(waits_for_a_load(&editor), "the game hasn't loaded");
    let said = &node(&page.thing, "take").said;
    assert!(said.contains("Excalibur"), "{said}");
}

/// An edit of any type of content, and of the settings, is in the content every view draws before
/// the game has loaded with it, and the load brings nothing else.
#[test]
fn an_edit_of_every_type_is_in_what_the_views_draw_before_the_game_has_loaded_with_it() {
    let scratch = tempfile::tempdir().expect("scratch");
    let mut editor = support::open(one_of_each(), &scratch);
    let calm = json!([{ "name": "Still" }]);
    let edits = [
        ("area", support::AREA, "/name", json!("Yard")),
        ("body", "beast", "/size", json!(1.2)),
        ("building", "hut", "/floor", json!(path("floor", "boards"))),
        ("card_styles", "worn", "/name", json!("Torn")),
        ("categories", "gear", "/name", json!("Kit")),
        ("class", "hero", "/name", json!("Knight")),
        ("command", "wave", "/cooldown", json!(3.0)),
        ("damage_types", "fire", "/name", json!("Heat")),
        ("effect", "sparks", "/lasts", json!(3.0)),
        ("emotes", "wave", "/name", json!("Greet")),
        ("floor", "slab", "/thick", json!(0.5)),
        ("group", "camp", "/children/0/turn", json!(45.0)),
        ("item", "tooth", "/stack", json!(7)),
        ("liquid", "pond", "/clarity", json!(2.0)),
        ("looks", "stranger", "/name", json!("Traveller")),
        ("material", "stone", "/tile", json!(3.0)),
        ("memories", "met", "/name", json!("Knows")),
        ("memory_list", "memories", "/name", json!("What is known")),
        ("messages", "game", "/interface/ok", json!("Fine")),
        ("npc", "wolf", "/name", json!("Old Grey")),
        ("prop", BARREL, "/shadow", json!(false)),
        ("quest", "hunt", "/blurb", json!("Thin them.")),
        ("rarities", "plain", "/name", json!("Common")),
        ("recipe_book", "smithing", "/recipes/0/takes", json!(2.0)),
        (
            "routine",
            "waits",
            "/script/nodes/wait/wait/seconds",
            json!(2),
        ),
        ("shader", "stone", "", json!("// Drawn as it is.")),
        ("shop", "box", "/name", json!("Honesty box")),
        ("skill", "snap", "/name", json!("Bite")),
        ("skill_types", "bite", "/name", json!("Jaws")),
        ("sound", STEP, "/volume", json!(0.5)),
        ("sounds", "quiet", "/use", json!(path("sound", STEP))),
        ("stances", "sword", "/name", json!("Blade")),
        ("status_effect", "blessed", "/name", json!("Hallowed")),
        ("status_types", "buff", "/name", json!("Boon")),
        ("terrain", GRAVEL, "/color", json!([1, 2, 3, 255])),
        ("test_character", "novice", "/xp", json!(10)),
        ("wall", "plain", "/thick", json!(0.4)),
        ("way", "lane", "/width", json!(5.0)),
        ("weather", support::AREA, "/spells", calm),
        ("work", "forge", "/move", json!("wave")),
    ];
    let tried: BTreeSet<&str> = edits.iter().map(|(table, ..)| *table).collect();
    for shape in &registry().shapes().tables {
        assert!(
            tried.contains(&*shape.table),
            "no {} is edited",
            shape.table
        );
    }
    for (table, name, pointer, to) in edits {
        let (file, listed) = match registry().shape_of(table) {
            Some(FileShape::Row) => (RULES_FILE.to_owned(), true),
            Some(FileShape::RowOf(list)) => (path(list, table), true),
            _ => (fields_file(&path(table, name)), false),
        };
        let before = drawn(&editor).remove(&file);
        rewrite(&mut editor, &file, |text| {
            if pointer.is_empty() {
                return format!("{text}\n{}\n", to.as_str().expect("a line of code"));
            }
            let mut fields: Value = serde_json::from_str(&text).expect("json");
            let own = if listed {
                let mut rows = fields[table].as_array_mut().expect("a list").iter_mut();
                let row = rows.find(|row| row["word"] == *name);
                row.unwrap_or_else(|| panic!("no {name} among the {table}"))
            } else {
                &mut fields
            };
            set(own, pointer, to);
            fields.to_string()
        });
        assert!(waits_for_a_load(&editor), "{table}: the game hasn't loaded");
        let after = drawn(&editor).remove(&file);
        assert!(after.is_some() && after != before, "{table} is drawn");
        holds_what_a_load_does(&editor, table);
    }
    rewrite(&mut editor, RULES_FILE, |text| {
        let mut rules: Value = serde_json::from_str(&text).expect("json");
        let kinds = rules["damage_types"].as_array_mut().expect("a list");
        let frost = json!({ "word": "frost", "name": "Frost", "icon": "icons/bite.png" });
        kinds.insert(0, frost);
        rules.to_string()
    });
    let content = editor.project.as_ref().and_then(|project| project.staged());
    let content = content.expect("content");
    let named = |word: &str| {
        let kind = content.by_path::<DamageTypeDef>(word).expect("a kind");
        kind.get(&content).name.to_string()
    };
    assert_eq!([named("frost"), named("fire")], ["Frost", "Heat"]);
    rewrite(&mut editor, SETTINGS_FILE, |text| {
        let mut settings: Value = serde_json::from_str(&text).expect("json");
        settings["name"] = json!("Another");
        settings.to_string()
    });

    assert!(waits_for_a_load(&editor));
    holds_what_a_load_does(&editor, "the settings");
    let refused = support::refused(&mut editor);
    assert_eq!(refused, None, "the game loads with it");
}

/// What an edit leaves without a value it needs is told of and drawn as the game is read with the
/// value missing, before the game has loaded so: without the line that lacks it, or as it last was.
#[test]
fn what_an_edit_leaves_lacking_is_drawn_so_before_the_game_has_loaded_with_it() {
    let scratch = tempfile::tempdir().expect("scratch");
    let mut editor = support::open(village(), &scratch);
    let hunt = path("quest", "hunt");
    let goals = |drawn: &BTreeMap<String, Vec<u8>>| -> usize {
        let quest = drawn.get(&hunt).expect("the hunt is drawn");
        let quest: Value = serde_json::from_slice(quest).expect("json");
        quest["goals"].as_array().expect("goals").len()
    };
    let goal = |index: usize| format!("/goals/{index}/defeat/npc");
    type Lacking<'e> = (
        &'e str,
        &'e dyn Fn(&mut Editor),
        (&'e str, String),
        Option<usize>,
    );
    let cases: [Lacking; 3] = [
        (
            "a goal whose creature is deleted",
            &|editor| deletion::delete(editor, vec![path("npc", "wolf")]),
            (&hunt, goal(0)),
            Some(1),
        ),
        (
            "a goal whose creature is taken off it",
            &|editor| {
                rewrite(editor, &path("quest", "hunt"), |text| {
                    let mut fields: Value = serde_json::from_str(&text).expect("json");
                    let boar = fields["goals"][1]["defeat"].as_object_mut();
                    boar.expect("the boar's goal").remove("npc");
                    fields.to_string()
                });
            },
            (&hunt, goal(1)),
            Some(1),
        ),
        (
            "a creature whose body is deleted",
            &|editor| deletion::delete(editor, vec![path("body", "beast")]),
            (&path("npc", "boar"), "/look".to_owned()),
            None,
        ),
    ];
    for (what, edit, (file, pointer), left) in cases {
        support::settled(&mut editor);
        edit(&mut editor);
        editor.finish_busy();
        support::followed(&mut editor);
        assert!(waits_for_a_load(&editor), "{what}: the game hasn't loaded");
        let gaps = &editor.project.as_ref().expect("a project").gaps;
        let mut told = gaps.iter().map(|gap| (&*gap.file, gap.at.pointer()));
        assert!(told.any(|at| at == (file, &*pointer)), "{what}: {gaps:?}");
        let before = drawn(&editor);
        if let Some(left) = left {
            assert_eq!(goals(&before), left, "{what}");
        }
        support::settled(&mut editor);
        for (file, bytes) in loaded(&editor) {
            let was = before.get(&file).map(|was| String::from_utf8_lossy(was));
            let now = Some(String::from_utf8_lossy(&bytes));
            assert_eq!(was, now, "{what}: the load changes {file}");
        }
    }
}

/// A game whose default file lacks a value, as one an earlier release opened may, is worked on as any
/// other: an edit of what starts from the file is drawn before the game has loaded with it.
#[test]
fn an_edit_is_drawn_at_once_where_a_default_file_lacks_a_value() {
    let scratch = tempfile::tempdir().expect("scratch");
    let game = village().edit_default(NpcDef::TABLE, |creature| {
        let fields = creature.as_object_mut().expect("fields");
        fields.remove("leash").expect("how far one strays");
    });
    let mut editor = support::open(game, &scratch);
    let wolf = path("npc", "wolf");
    assert!(changed(&mut editor, &wolf, |wolf: &mut NpcDef| {
        wolf.name = "Old Grey".into();
    }));
    support::followed(&mut editor);
    assert!(waits_for_a_load(&editor), "the game hasn't loaded");
    let before = drawn(&editor);
    let creature = String::from_utf8_lossy(&before[&wolf]);
    assert!(creature.contains("Old Grey"), "{creature}");
    support::settled(&mut editor);
    for (file, bytes) in &loaded(&editor) {
        assert_eq!(before.get(file), Some(bytes), "{file}: the load differs");
    }
}

/// Edits made one after another faster than the game is worked out with them show as they go on: the
/// view comes to later and later ones meanwhile, and whichever it is at, all it draws is of that one.
#[test]
fn a_run_of_edits_shows_as_it_goes_on_each_time_whole() {
    let scratch = tempfile::tempdir().expect("scratch");
    let barrel = json!({
        "type": "thing", "prop": path("prop", BARREL), "at": { "x": 20.0, "y": 20.0 },
    });
    let mut post = String::new();
    let game = village().edit_scene(support::AREA, |scene| {
        let scene = scene.as_array_mut().expect("a scene of nodes");
        post = format!("/{}", scene.len());
        scene.push(barrel);
    });
    let mut editor = support::open(game, &scratch);
    support::shown(&mut editor, &area());
    let wolf = path("npc", "wolf");
    let step = |editor: &Editor| editor.project.as_ref().expect("a project").files.step();
    let mut made = BTreeMap::new();
    let mut shown = BTreeSet::new();
    let mut edits = 0;
    while shown.len() < 3 {
        edits += 1;
        assert!(edits < 5000, "nothing shows until the edits end: {shown:?}");
        let (name, at) = (format!("Wolf {edits}"), 20.0 + f64::from(edits % 2));
        assert!(changed(&mut editor, &wolf, |wolf: &mut NpcDef| {
            wolf.name = name.as_str().into();
        }));
        change_module(&mut editor, &post, |module| {
            let AreaModule::Thing(barrel) = module else {
                panic!("the barrel");
            };
            barrel.at.x = at;
        });
        made.insert(step(&editor), (name, at));

        let view = AreaSnapshot::for_bundle(&mut editor, &area()).expect("the area shows");
        editor.poll_project();
        let Some((name, at)) = made.get(&view.step) else {
            assert!(shown.is_empty(), "an earlier one comes back");
            continue;
        };
        let content = &view.content;
        let creature = content.by_path::<NpcDef>(&wolf).expect("the wolf");
        assert_eq!(creature.get(content).name.to_string(), *name);
        let placed = &view.picture.placed;
        let stands = (placed.iter()).filter(|one| **placed.origin_of(one) == *post);
        let props = stands.filter_map(|placed| match &placed.module {
            LaidModule::Prop(prop) => Some(prop.at.x),
            _ => None,
        });
        assert_eq!(props.collect::<Vec<_>>(), [*at], "{name}");
        assert!(shown.last().is_none_or(|last| *last <= view.step));
        shown.insert(view.step);
    }
}

/// What an area comes to name in one change shows in it as that changes from then on, whatever else is
/// changed of the area before the first shows.
#[test]
fn what_an_area_comes_to_name_amid_other_changes_shows_there_as_it_changes_after() {
    let scratch = tempfile::tempdir().expect("scratch");
    let mut at = 0;
    let game = village().prop("cart", box_footprint(1.0, 1.0));
    let game = game.edit_scene(support::AREA, |scene| {
        let scene = scene.as_array_mut().expect("a scene of nodes");
        at = scene.len();
        scene.extend([20.0, 24.0].map(|x| {
            json!({ "type": "thing", "prop": path("prop", BARREL), "at": { "x": x, "y": 20.0 } })
        }));
    });
    let mut editor = support::open(game, &scratch);
    support::shown(&mut editor, &area());
    let cart = id_of::<PropDef>(&editor, "cart");
    let change_thing = |editor: &mut Editor, at: usize, change: &dyn Fn(&mut Thing)| {
        change_module(editor, &format!("/{at}"), |module| match module {
            AreaModule::Thing(thing) => change(thing),
            other => panic!("a thing: {:?}", other.kind()),
        });
    };

    change_thing(&mut editor, at, &|thing| thing.prop = Some(cart));
    change_thing(&mut editor, at + 1, &|thing| thing.at.y = 24.0);
    support::shown(&mut editor, &area());
    rewrite(&mut editor, &path("prop", "cart"), |text| {
        let mut cart: Value = serde_json::from_str(&text).expect("json");
        cart["footprint"] = box_footprint(3.0, 3.0);
        cart.to_string()
    });
    support::shown(&mut editor, &area());
    holds_what_a_load_does(&editor, "what the area names wider");
}

/// How many use a thing is told on its page as soon as one more does.
#[test]
fn what_uses_a_thing_is_told_on_its_page_before_the_game_has_loaded_with_it() {
    let scratch = tempfile::tempdir().expect("scratch");
    let mut editor = support::open(village(), &scratch);
    editor.open_path(&path("npc", "boar"));
    let mut window = Window::new(1600.0);
    let drawn = window.frame(&mut editor, Vec::new());
    assert!(drawn.rect("Used by 2").is_some(), "{drawn:?}");
    rewrite(&mut editor, &path("quest", "hunt"), |text| {
        text.replace("wolf.npc.json", "boar.npc.json")
    });
    let drawn = window.frame(&mut editor, Vec::new());
    assert!(waits_for_a_load(&editor), "the game hasn't loaded");
    assert!(drawn.rect("Used by 3").is_some(), "{drawn:?}");
}

/// The game the content the views draw holds, written as its files.
fn drawn(editor: &Editor) -> BTreeMap<String, Vec<u8>> {
    let project = editor.project.as_ref().expect("a project");
    written(&project.staged().expect("content"))
}

/// The content in hand after `edit` holds, value by built value, what a load of the files as they
/// stand does.
fn holds_what_a_load_does(editor: &Editor, edit: &str) {
    let project = editor.project.as_ref().expect("a project");
    let loaded = editor::project::load(&project.files, testkit::off());
    let (loaded, _) = loaded.unwrap_or_else(|report| panic!("{edit}: {report}"));
    let content = project.content.as_ref().expect("content");
    let differs = held_otherwise(&loaded, content);
    assert!(differs.is_empty(), "{edit}: {differs:#?}");
}

/// The game a load makes of the files as they stand, written as its files.
fn loaded(editor: &Editor) -> BTreeMap<String, Vec<u8>> {
    let project = editor.project.as_ref().expect("a project");
    let loaded = editor::project::load(&project.files, testkit::off());
    let (content, _) = loaded.unwrap_or_else(|report| panic!("{report}"));
    written(&content)
}

fn written(content: &Content) -> BTreeMap<String, Vec<u8>> {
    let mut writer = FileWriter::in_memory();
    write_into(registry(), content, &mut writer).expect("written in memory");
    writer.into_files()
}

/// Writes `change` of the text of `file` in its place, as an edit of it does: of no fields where
/// the thing it is the file of states none and so has none.
fn rewrite(editor: &mut Editor, file: &str, change: impl FnOnce(String) -> String) {
    let project = editor.project.as_ref().expect("a project");
    let bytes = project.files.get(file);
    let text = bytes.map_or_else(
        || "{}".to_owned(),
        |bytes| String::from_utf8(bytes.to_vec()).expect("text"),
    );
    let mut edit = ContentEdit::new("Change it");
    edit.write(file.to_owned(), change(text).into_bytes().into());
    assert!(editor.apply(edit), "{file}: {}", support::told(editor));
    support::followed(editor);
}

/// Puts `to` at `pointer` in `fields`, whose last field may not be there yet.
fn set(fields: &mut Value, pointer: &str, to: Value) {
    let (holder, field) = pointer.rsplit_once('/').expect("a pointer");
    let holder = fields.pointer_mut(holder);
    let holder = holder.unwrap_or_else(|| panic!("nothing at {pointer}"));
    match holder {
        Value::Array(items) => items[field.parse::<usize>().expect("a place")] = to,
        other => other[field] = to,
    }
}

/// A thing renamed or moved is so on the frame it is done, whatever the game is still loading with;
/// and where that load refuses what was done before it, the thing is back where it was, and its page
/// with it.
#[test]
fn a_thing_renamed_or_moved_is_so_at_once_and_back_where_it_was_once_a_load_refuses_it() {
    type Act = fn(&mut Editor, &str) -> String;
    let acts: [(&str, Act); 2] = [
        ("renamed", |editor, crier| {
            rows::rename(editor, crier, "Herald").expect("a name")
        }),
        ("moved", |editor, crier| {
            rows::move_into(editor, &[crier.to_owned()], "square").expect("a group");
            format!("square/{crier}")
        }),
    ];
    let crier = path("npc", "crier");
    let page = |editor: &Editor| page_in_front(editor)?.file();
    let held = |editor: &Editor, at: &str| {
        let content = editor
            .project
            .as_ref()
            .and_then(|project| project.content.as_ref());
        content.is_some_and(|content| content.by_path::<NpcDef>(at).is_some())
    };
    for (what, act) in acts {
        let scratch = tempfile::tempdir().expect("scratch");
        let game = support::large_game().npc("crier", 8.0, json!({}));
        let mut editor = support::open(game, &scratch);
        editor.open_path(&crier);
        let scene = scene_file(&area());
        let nodes = support::files(&mut editor).json_owned(&scene);
        let mut nodes = nodes.expect("the scene reads");
        let unread = json!({ "type": "no such module" });
        nodes.as_array_mut().expect("nodes").insert(0, unread);
        let mut broken = ContentEdit::new("Break the scene");
        broken.write(scene, json_bytes(&nodes));
        editor
            .try_apply(broken)
            .expect("too large to check on a frame");
        assert!(waits_for_a_load(&editor), "{what}: the load is under way");

        let to = act(&mut editor, &crier);
        support::followed(&mut editor);

        assert!(waits_for_a_load(&editor), "{what} while the game loads");
        assert!(
            !editor.busy.is_busy(),
            "{what}: the editor waits on nothing"
        );
        assert_ne!(to, crier);
        assert_eq!(
            page(&editor),
            Some(to.clone()),
            "{what}: its page goes along"
        );
        assert!(held(&editor, &to) && !held(&editor, &crier), "{what}");

        support::settled(&mut editor);
        editor.tell_of_load();
        assert!(held(&editor, &crier) && !held(&editor, &to), "{what}: back");
        assert_eq!(page(&editor), Some(crier.clone()), "{what}: and its page");
    }
}

/// A scene shown otherwise only while the game is being worked out is pictured as it is shown in the
/// end: with a row that was hidden for a moment, and whole though its page was closed meanwhile.
#[test]
fn a_scene_shown_otherwise_for_a_moment_is_pictured_as_it_is_shown_after() {
    let scratch = tempfile::tempdir().expect("scratch");
    let mut editor = support::open(yard(), &scratch);
    let barrels = |editor: &mut Editor| {
        let view = support::shown(editor, &area());
        view.picture.area.placed_props().count()
    };
    let there = barrels(&mut editor);
    let hides =
        |editor: &mut Editor| scene_tree::toggle_hidden(editor, &area(), &["/0".to_owned()]);
    let begin = |editor: &mut Editor| {
        editor.follow_files();
        let project = editor.project.as_ref().expect("a project");
        assert!(project.following(), "it is being worked out");
    };

    hides(&mut editor);
    AreaSnapshot::for_bundle(&mut editor, &area());
    begin(&mut editor);
    hides(&mut editor);
    assert_eq!(barrels(&mut editor), there, "the row is shown again");

    // Nothing draws it from the second of these frames on.
    editor.follow_files();
    let barrel = path("prop", BARREL);
    assert!(changed(&mut editor, &barrel, |barrel: &mut PropDef| {
        barrel.light = Some(PropLight::starting(Rgb::WHITE, Pos::origin(), Meters(1.0)));
    }));
    begin(&mut editor);
    assert_eq!(barrels(&mut editor), there, "the page is open again");
}

/// What marks a thing on the stage of an area changes on the very frame the stage shows it changed:
/// no mark stands where nothing it marks is shown. What is selected is marked where an edit puts it
/// besides, from the frame after the edit on.
#[test]
fn an_edit_moves_a_mark_on_the_frame_its_stage_shows_it() {
    let den = |x: f64| -> Vec<Pos<Meters>> {
        let corners = [(x, 40.0), (x + 6.0, 40.0), (x + 6.0, 46.0), (x, 46.0)];
        corners.map(|(x, y)| Pos::new(x, y)).to_vec()
    };
    let game = village().edit_scene(YARD, |scene| {
        let outline: Vec<Value> = (den(8.0).iter())
            .map(|at| json!({ "x": at.x, "y": at.y }))
            .collect();
        let pack = json!({
            "type": "life", "who": [{ "what": path("npc", "boar") }], "count": 2, "outline": outline,
        });
        scene.as_array_mut().expect("nodes").push(pack);
    });
    let scratch = tempfile::tempdir().expect("scratch");
    let mut editor = support::open(game, &scratch);
    let mut frames = Frames::new(egui::vec2(1400.0, 900.0));
    let node = format!("/{}", support::scene(&editor, &area()).len() - 1);
    let pictured = |asked: &Request| {
        let mut dens = asked
            .picture
            .placed
            .iter()
            .filter_map(|placed| match &placed.module {
                LaidModule::Population(lives) => lives.within.bounds(),
                _ => None,
            });
        dens.next().expect("the pack lives in the picture")
    };
    let marked = |asked: &Request| -> Vec<(bool, Rect<Meters>)> {
        let lines = asked.outlines[0].lines.runs.iter();
        let ground = |at: &DVec3| Pos::new(at.x, at.z);
        lines
            .map(|line| {
                (
                    line.drawn == LineDrawn::Bold,
                    Rect::from_points(line.points.iter().map(ground)),
                )
            })
            .collect()
    };
    let mut x = 8.0;
    for is_selected in [false, true] {
        let selected = is_selected.then(|| node.clone());
        editor.select_nodes(&area(), selected.into_iter().collect());
        support::settle(&mut editor, |editor| {
            support::area_frames(&mut frames, editor, &area(), Vec::new());
        });
        let was = Rect::from_points(den(x));
        assert_eq!(marked(asked(&editor)), [(is_selected, was)]);

        x += 20.0;
        change_module(&mut editor, &node, |module| match module {
            AreaModule::Life(life) => life.outline = den(x),
            other => panic!("the pack is a life: {:?}", other.kind()),
        });
        let is = Rect::from_points(den(x));
        support::come(&editor.work.clone(), "the picture of the edit", || {
            editor.follow_files();
            support::area_frames(&mut frames, &mut editor, &area(), Vec::new());
            let asked = asked(&editor);
            let shows = pictured(asked);
            let mut marks = vec![(is_selected && shows == is, shows)];
            if is_selected && shows != is {
                marks.insert(0, (true, is));
            }
            assert_eq!(marked(asked), marks, "the stage shows it at {shows:?}");
            (shows == is).then_some(())
        });
    }
}

/// An edit is drawn before the areas it reaches have stood again with it, but for the one in sight.
/// They do once nothing in sight waits, and hold what a load does then.
#[test]
fn an_edit_shows_before_the_areas_out_of_sight_have_stood_with_it() {
    let scratch = tempfile::tempdir().expect("scratch");
    let mut editor = support::open(village(), &scratch);
    let barrel = path("prop", BARREL);
    let widen = |editor: &mut Editor, side: f64| {
        rewrite(editor, &barrel, |text| {
            let mut barrel: Value = serde_json::from_str(&text).expect("json");
            barrel["footprint"] = box_footprint(side, side);
            barrel.to_string()
        });
    };
    let waits = |editor: &Editor| {
        let content = editor
            .project
            .as_ref()
            .and_then(|project| project.content.as_ref());
        area::behind(content.expect("content")).next().is_some()
    };

    widen(&mut editor, 2.0);
    assert!(waits(&editor), "it is drawn without waiting for the area");
    support::come(&editor.work.clone(), "the area as the edit has it", || {
        editor.poll_project();
        (!waits(&editor)).then_some(())
    });
    holds_what_a_load_does(&editor, "the barrel's outline");

    support::shown(&mut editor, &area());
    widen(&mut editor, 3.0);
    assert!(!waits(&editor), "the area in sight shows it with the rest");
}

/// An edit a load refuses while it is still being taken in isn't what is drawn in the end, and one
/// the game is closed amid is in the game opened next.
#[test]
fn an_edit_refused_or_closed_on_while_it_is_taken_in_ends_as_the_files_do() {
    let scratch = tempfile::tempdir().expect("scratch");
    let beast = json!({ "name": "Wolf", "look": { "body": path("body", "beast") } });
    let game = support::large_game().body("beast", 1.0);
    let mut editor = support::open(game.npc("wolf", 20.0, beast), &scratch);
    let wolf = path("npc", "wolf");
    let called = |editor: &Editor| {
        let content = editor
            .project
            .as_ref()
            .and_then(|project| project.content.as_ref());
        let content = content.expect("content");
        let creature = content.by_path::<NpcDef>(&wolf).expect("the wolf");
        creature.get(content).name.to_string()
    };
    let rename = |editor: &mut Editor, name: &str| {
        assert!(changed(editor, &wolf, |wolf: &mut NpcDef| wolf.name = name.into()));
        editor.poll_project();
        assert!(editor.project.as_ref().expect("a project").following());
    };
    let named = called(&editor);
    let scene = scene_file(&area());
    let nodes = support::files(&mut editor).json_owned(&scene);
    let mut nodes = nodes.expect("the scene reads");
    let unread = json!({ "type": "no such module" });
    nodes.as_array_mut().expect("nodes").insert(0, unread);
    let mut broken = ContentEdit::new("Break the scene");
    broken.write(scene, json_bytes(&nodes));
    editor
        .try_apply(broken)
        .expect("too large to check on a frame");
    rename(&mut editor, "Refused");
    support::settled(&mut editor);
    assert_eq!(
        called(&editor),
        named,
        "taken back with what it was made on"
    );

    rename(&mut editor, "Grey wolf");
    editor.close_project();
    assert!(editor.project.is_some(), "it is saved beside the frames");
    editor.finish_busy();
    assert!(editor.project.is_none());
    drop(editor);
    assert_eq!(called(&support::reopen(&scratch)), "Grey wolf");
}

/// Edits made faster than a view can be brought to them never hold it up: what was begun for one is
/// shown though others were made since, each in its turn, until the last is.
#[test]
fn a_run_of_edits_shows_on_the_way_and_ends_on_the_last() {
    let scratch = tempfile::tempdir().expect("scratch");
    let mut editor = support::open(yard(), &scratch);
    editor.open_path(&area());
    let mut window = Window::tall();
    window.frame(&mut editor, Vec::new());
    let put = |editor: &mut Editor, x: f64| {
        assert!(nodes::change_scene(editor, &area(), |scene| {
            scene.module_mut("/0")?.land(|at| Pos::new(x, at.y));
            Some("Move the barrel".to_owned())
        }));
    };
    let shown = |editor: &Editor| {
        let mut props = asked(editor).picture.area.placed_props();
        props.next().expect("the barrel").at.x
    };
    let stood = shown(&editor);
    let at = |nth: u32| stood + f64::from(nth);
    put(&mut editor, at(1));
    window.pass(&mut editor, Vec::new());
    for nth in 2..7 {
        put(&mut editor, at(nth));
        let work = editor.work.clone();
        support::come(&work, "what was begun", || work.at_rest());
        window.pass(&mut editor, Vec::new());
        window.pass(&mut editor, Vec::new());
        assert_eq!(shown(&editor), at(nth - 1), "though {nth} were made");
    }
    window.frame(&mut editor, Vec::new());
    assert_eq!(shown(&editor), at(6), "the last of them");
}

/// A stroke taken back, or made again, shows the ground as it was on the next frame, and no other
/// ground on any frame until the area stands with it.
#[test]
fn a_stroke_taken_back_or_made_again_shows_its_ground_at_once() {
    let scratch = tempfile::tempdir().expect("scratch");
    let mut editor = support::open(yard(), &scratch);
    editor.open_path(&area());
    let mut window = Window::tall();
    window.frame(&mut editor, Vec::new());
    let hill = Pos::new(20.0, 50.0);
    let shown = |editor: &Editor| {
        let asked = asked(editor);
        let stroked = asked.stroke.as_ref().map(|stroke| &stroke.ground.heights);
        (stroked.unwrap_or(&asked.picture.area.heights))
            .whole(testkit::off())
            .height_at(hill)
    };
    let stood = |editor: &Editor| {
        asked(editor)
            .picture
            .area
            .heights
            .whole(testkit::off())
            .height_at(hill)
    };

    let flat = shown(&editor);
    let raise = |editor: &mut Editor, at: Pos<Meters>| {
        let mut raises = HeldStroke::new(StrokeKind::Sculpt(SculptMode::Raise));
        raises.dab(&Brush::default(), at, 0.5);
        raises.end();
        let view = editor.views.area.view_mut(&view_key(&area()));
        view.held_strokes.push_back(raises);
    };
    raise(&mut editor, hill);
    window.frame(&mut editor, Vec::new());
    support::settled(&mut editor);
    window.frame(&mut editor, Vec::new());
    let raised = stood(&editor);
    assert!(raised > flat, "{raised:?}");

    type Step = fn(&mut Editor);
    for (what, step, ground) in [
        ("taken back", Editor::undo as Step, flat),
        ("made again", Editor::redo, raised),
        ("taken back again", Editor::undo, flat),
    ] {
        step(&mut editor);
        window.pass(&mut editor, Vec::new());
        assert_eq!(shown(&editor), ground, "{what}: on the next frame");
        let work = editor.work.clone();
        support::come(&work, what, || {
            window.pass(&mut editor, Vec::new());
            assert_eq!(shown(&editor), ground, "{what}: until the area stands so");
            (stood(&editor) == ground).then_some(())
        });
    }

    // Another is begun elsewhere right as the first is taken back, and is taken back itself.
    editor.redo();
    support::settled(&mut editor);
    window.frame(&mut editor, Vec::new());
    editor.undo();
    raise(&mut editor, Pos::new(50.0, 20.0));
    window.frame(&mut editor, Vec::new());
    support::settled(&mut editor);
    window.frame(&mut editor, Vec::new());
    editor.undo();
    let work = editor.work.clone();
    support::come(&work, "the other taken back", || {
        window.pass(&mut editor, Vec::new());
        assert_eq!(shown(&editor), flat, "the ground of files taken back");
        (!editor.project.as_ref()?.following()).then_some(())
    });
}

/// What the last view drawn asks its stage for.
fn asked(editor: &Editor) -> &Request {
    editor.views.area.viewports.asked().last().expect("asked")
}

/// Whether the game has yet to load with the edits made.
fn waits_for_a_load(editor: &Editor) -> bool {
    (editor.project.as_ref()).is_some_and(|project| project.loading())
}

/// The terrain the ground at `at` shows, by its path.
fn ground_at(asked: &Request, at: Pos<Meters>) -> String {
    let area = &asked.picture.area;
    let terrain = area.terrains[usize::from(area.paint.whole(testkit::off()).at(at))];
    terrain.path(&asked.content).to_owned()
}

fn id_of<Row: ContentFile>(editor: &Editor, name: &str) -> ContentId<Row> {
    let reader = editor.reader().expect("a game");
    reader.id_of(&path(Row::TABLE, name)).expect("it is there")
}

/// Changes the thing at `key` as its page does.
fn changed<Row: ContentFile + Clone>(
    editor: &mut Editor,
    key: &str,
    change: impl FnOnce(&mut Row),
) -> bool {
    editor.change(ContentEdit::new("Change it"), key, |row: &mut Row| {
        change(row);
        Ok(())
    })
}

/// Changes the module at `pointer` of the area's scene as its panel does.
fn change_module(editor: &mut Editor, pointer: &str, change: impl FnOnce(&mut AreaModule)) {
    let made = nodes::change_scene(editor, &area(), |scene| {
        change(scene.module_mut(pointer).expect("the module"));
        Some("Change it".to_owned())
    });
    assert!(made, "{}", support::told(editor));
}

/// Takes the node at `pointer` off the area's scene.
fn delete(editor: &mut Editor, pointer: &str) {
    let made = nodes::change_scene(editor, &area(), |scene| {
        nodes::restructure(scene, |tree| tree.remove(&[pointer.to_owned()]));
        Some("Delete it".to_owned())
    });
    assert!(made, "{}", support::told(editor));
}

/// Lays `gesture` on the area with `card` in hand, `next` being what it is set to lay.
fn lay(editor: &mut Editor, card: &Armed, next: Option<AreaModule>, gesture: &Gesture) {
    let view = editor.views.area.ensure_view(&area());
    if view.drawing.armed() != Some(card) {
        view.drawing.disarm();
        view.drawing.arm(card.clone());
    }
    if next.is_some() {
        view.drawing.set.next = next;
    }
    let snapshot = support::shown(editor, &area());
    let kind = Kind::of(card, &snapshot.reader).expect("a card the game holds");
    let laid = support::lay_on(editor, &snapshot, card, &kind, gesture);
    assert!(laid, "{}", support::told(editor));
}

/// Raises the ground under a brush at `at`.
fn raise(editor: &mut Editor, at: Pos<Meters>) {
    let snapshot = support::shown(editor, &area());
    let on = Arc::new(PlayedOn::of(&snapshot).expect("the area is loaded"));
    let def = (editor.read::<AreaDef>(&area()))
        .expect("the area")
        .expect("it reads");
    let raises = StrokeKind::Sculpt(SculptMode::Raise);
    let mut stroke = Stroke::begin(&Work::default(), &def, on, raises).expect("a stroke");
    stroke.dab(&Brush::default(), at, 0.5);
    support::come(&stroke.work.clone(), "the dab laid", || {
        stroke.lay().then_some(())
    });
    commit(editor, &area(), stroke);
    editor.finish_busy();
}
