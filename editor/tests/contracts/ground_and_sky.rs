//! The pages of what an area's ground and sky are made of, a terrain's, a liquid's and a
//! weather's, worked as a designer works them, and what lands in their files.

use std::sync::Arc;

use editor::app::Editor;
use editor::lists;
use editor::shown::ShownWay;
use editor::tabs::EditorPage;
use engine::core::content::{ContentFile, fields_file};
use engine::core::units::{Celsius, Seconds};
use engine::systems::area::terrain::TerrainDef;
use engine::systems::area::weather::{SpellLength, WeatherDef};
use engine::systems::area::{TERRAIN_STAGE, rain};
use engine::systems::liquid::{LiquidDef, RainOn, Underfoot};
use serde_json::json;
use testkit::{Game, Map, POND, ROCK, STEP, TURF, path};
use ui::egui::{Key, Modifiers};

use crate::page::{Page, TallPage, file_of};
use crate::support::{self, AREA};

/// A second area, painted, laid and under the sky as the first is.
const HALL: &str = "hall";

fn read<Row: ContentFile>(editor: &mut Editor, name: &str) -> Arc<Row> {
    support::content(editor);
    let row = editor.read::<Row>(&path(Row::TABLE, name));
    row.expect("a project").expect("it reads")
}

fn spell_names(editor: &mut Editor) -> Vec<String> {
    let weather = read::<WeatherDef>(editor, AREA);
    weather
        .spells
        .iter()
        .map(|spell| spell.name.clone())
        .collect()
}

fn followers(editor: &mut Editor, spell: usize) -> Vec<(String, f32)> {
    let weather = read::<WeatherDef>(editor, AREA);
    let next = weather.spells[spell].next.iter();
    next.map(|next| (next.spell.clone(), next.share)).collect()
}

/// What the list of weathers says under the name of the weather the tests work on.
fn told_in_its_list(editor: &mut Editor) -> Option<String> {
    let weathers = lists::list_of_kind(WeatherDef::TABLE).expect("a list of weathers");
    lists::show_list(editor, weathers);
    let listed = lists::listed(editor, "");
    let mut listed = listed.into_iter();
    let (_, row) = listed.find(|(file, _)| *file == path(WeatherDef::TABLE, AREA))?;
    row.under
}

/// Fair weather that may cloud over, three times as likely as not.
fn turning() -> Game {
    support::game().edit("weather", AREA, |weather| {
        weather["spells"] = json!([
            {
                "name": "Fair",
                "lasts": [600.0, 1200.0],
                "next": [{ "spell": "Grey", "share": 3.0 }],
            },
            { "name": "Grey", "clouds": 1.0 },
        ]);
    })
}

/// Adds the part called `part` to the thing of `page`, by name.
fn add_part(page: &mut Page, editor: &mut Editor, part: &str) {
    page.click_on(editor, "Add");
    page.type_text(editor, part);
    page.press(editor, Key::Enter, Modifiers::NONE);
}

/// Opens the picker of the one field that waits for a thing to be picked, and picks the thing
/// called `name` there.
fn pick_what_waits(page: &mut Page, editor: &mut Editor, name: &str) {
    let mut drawn = page.drawn.0.iter();
    let waits = drawn.find(|(text, _)| text.starts_with("Choose"));
    let at = waits.map(|(_, rect)| rect.center());
    let at = at.unwrap_or_else(|| panic!("a field waits: {:?}", page.drawn));
    page.click(editor, at);
    pick(page, editor, name);
}

/// Picks the thing called `name` among those the open picker offers.
fn pick(page: &mut Page, editor: &mut Editor, name: &str) {
    let picker = page.picker.clone().expect("things to pick from");
    let mut offered = picker.rows.iter();
    let named = offered.find(|row| row.name.eq_ignore_ascii_case(name));
    let named = named.unwrap_or_else(|| panic!("{name} is offered: {:?}", page.drawn));
    page.click(editor, named.rect.center());
}

fn name_spell(page: &mut Page, editor: &mut Editor, name: &str) {
    page.press(editor, Key::A, Modifiers::COMMAND);
    page.type_text(editor, name);
    page.press(editor, Key::Enter, Modifiers::NONE);
}

#[test]
fn a_weathers_spells_are_named_moved_and_removed_on_their_row_and_who_follows_whom_keeps_up() {
    let scratch = tempfile::tempdir().expect("scratch");
    let mut editor = support::open(turning(), &scratch);
    let mut page = Page::of(&mut editor, "weather", AREA);
    assert!(
        page.drawn.any(|text| text == "3 · 100 %"),
        "{:?}",
        page.drawn
    );

    page.click_on(&mut editor, "Spell");
    name_spell(&mut page, &mut editor, "Storm");
    assert_eq!(spell_names(&mut editor), ["Fair", "Grey", "Storm"]);
    let both_ways = [("Grey".to_owned(), 3.0), ("Storm".to_owned(), 1.0)];
    assert_eq!(followers(&mut editor, 0), both_ways);
    assert_eq!(followers(&mut editor, 2), [("Fair".to_owned(), 1.0)]);
    let storm = read::<WeatherDef>(&mut editor, AREA).spells[2].clone();
    let a_while = SpellLength {
        shortest: Seconds(300.0),
        longest: Seconds(900.0),
    };
    assert_eq!(storm.lasts, Some(a_while));

    page.click_on(&mut editor, "3 Storm");
    page.press(&mut editor, Key::ArrowUp, Modifiers::ALT);
    assert_eq!(spell_names(&mut editor), ["Fair", "Storm", "Grey"]);

    page.press(&mut editor, Key::F2, Modifiers::NONE);
    name_spell(&mut page, &mut editor, "Gale");
    assert_eq!(spell_names(&mut editor), ["Fair", "Gale", "Grey"]);
    assert_eq!(
        followers(&mut editor, 0)[1].0,
        "Gale",
        "its followers keep up"
    );

    page.click_on(&mut editor, "Spell");
    name_spell(&mut page, &mut editor, "Grey");
    assert_eq!(spell_names(&mut editor).len(), 3, "a name twice is refused");
    let refused = "Each spell needs a name of its own.";
    assert!(
        page.drawn.any(|text| text.contains(refused)),
        "{:?}",
        page.drawn
    );
    page.press(&mut editor, Key::Escape, Modifiers::NONE);

    assert_eq!(told_in_its_list(&mut editor).as_deref(), Some("3 spells"));
    page.click_on(&mut editor, "2 Gale");
    page.press(&mut editor, Key::Delete, Modifiers::NONE);
    assert_eq!(spell_names(&mut editor), ["Fair", "Grey"]);
    assert_eq!(followers(&mut editor, 0), [("Grey".to_owned(), 3.0)]);
    assert_eq!(told_in_its_list(&mut editor).as_deref(), Some("2 spells"));
}

#[test]
fn a_spell_says_how_long_it_lasts_what_may_follow_it_and_where_it_comes() {
    let scratch = tempfile::tempdir().expect("scratch");
    let mut editor = support::open(turning(), &scratch);
    let mut page = Page::of(&mut editor, "weather", AREA);
    let lasts = page.field("/spells/0/lasts").value.clone();
    assert_eq!(lasts.as_deref(), Some("10 to 20 min"));

    page.type_over(&mut editor, "10", "5");
    let fair = read::<WeatherDef>(&mut editor, AREA).spells[0].clone();
    let shorter = SpellLength {
        shortest: Seconds(300.0),
        longest: Seconds(1200.0),
    };
    assert_eq!(
        fair.lasts,
        Some(shorter),
        "minutes on the page, seconds in the file"
    );

    page.click_on(&mut editor, "Next spell");
    let either = [("Grey".to_owned(), 3.0), ("Fair".to_owned(), 1.0)];
    assert_eq!(followers(&mut editor, 0), either);
    let shown = |page: &Page, text: &str| page.drawn.any(|drawn| drawn == text);
    assert!(
        shown(&page, "75 %") && shown(&page, "25 %"),
        "{:?}",
        page.drawn
    );

    page.type_over(&mut editor, "3", "1");
    assert_eq!(followers(&mut editor, 0)[0].1, 1.0);
    assert!(
        shown(&page, "50 %") && !shown(&page, "75 %"),
        "{:?}",
        page.drawn
    );

    page.mark(&mut editor, "/spells/0/next/1");
    assert_eq!(followers(&mut editor, 0), [("Grey".to_owned(), 1.0)]);

    page.click_on(&mut editor, "Only where it is…");
    let colder = page.drawn.choice("Colder than");
    page.click(&mut editor, colder);
    let fair = read::<WeatherDef>(&mut editor, AREA).spells[0].clone();
    let warmth = fair.only_where.and_then(|bounds| bounds.warmth);
    let warmth = warmth.expect("a bound on the air");
    assert_eq!((warmth.from, warmth.to), (None, Some(Celsius(0.0))));

    page.mark(&mut editor, "/spells/0/only_where/warmth/1");
    let fair = read::<WeatherDef>(&mut editor, AREA).spells[0].clone();
    assert_eq!(
        fair.only_where, None,
        "the last bound gone leaves it to come anywhere"
    );
}

#[test]
fn a_terrain_says_whether_it_is_walked_how_it_looks_wet_and_what_stands_on_it() {
    let scratch = tempfile::tempdir().expect("scratch");
    let game = support::game().prop("oak", json!([]));
    let mut editor = support::open(game, &scratch);
    let mut page = Page::of(&mut editor, "terrain", ROCK);
    let blocking = page.file(&mut editor);
    assert_eq!(page.field("/blocks").value.as_deref(), Some("no"));

    page.click_on(&mut editor, "Yes");
    assert!(!read::<TerrainDef>(&mut editor, ROCK).blocks);
    page.click_on(&mut editor, "No");
    assert_eq!(page.file(&mut editor), blocking);

    page.click_on(&mut editor, "Looks the same when wet");
    let wet = read::<TerrainDef>(&mut editor, ROCK).wet;
    assert!(wet.is_some_and(|wet| wet.darkening > 0.0), "{wet:?}");

    add_part(&mut page, &mut editor, "Stands");
    let unwritten = read::<TerrainDef>(&mut editor, ROCK);
    assert!(unwritten.stands.is_empty(), "a stand is a prop picked");
    page.click_on(&mut editor, "Add a stand of…");
    pick(&mut page, &mut editor, "oak");
    let stood = read::<TerrainDef>(&mut editor, ROCK);
    assert_eq!(stood.stands.len(), 1);
    assert!(stood.stands[0].per_square_meter > 0.0);
    let grown = page.file(&mut editor)["stands"][0]["props"].clone();
    assert_eq!(grown, json!([{ "prop": path("prop", "oak") }]));

    page.click_on(&mut editor, "Lay it another way");
    let again = read::<TerrainDef>(&mut editor, ROCK);
    assert_ne!(again.stands[0].seed, stood.stands[0].seed);
    assert!(
        !page.drawn.any(|text| text.to_lowercase().contains("seed")),
        "a seed is never shown: {:?}",
        page.drawn
    );
}

#[test]
fn a_liquid_says_what_it_is_to_wade_and_a_depth_the_game_refuses_stays_at_its_field() {
    let scratch = tempfile::tempdir().expect("scratch");
    let mut editor = support::open(support::game().pond(), &scratch);
    let mut page = Page::of(&mut editor, "liquid", POND);
    let before = page.file(&mut editor);
    let deepest = read::<LiquidDef>(&mut editor, POND).wading.deepest;

    let too_shallow = (deepest.0 / 2.0).to_string();
    page.type_in(&mut editor, "/wading/too_deep", &too_shallow);
    let refused = page.field("/wading/too_deep").refused.clone();
    let why = "Too deep can't be shallower than where one is slowest.";
    assert!(
        refused.as_deref().is_some_and(|said| said.contains(why)),
        "{refused:?}"
    );
    assert_eq!(
        page.file(&mut editor),
        before,
        "nothing the game refuses is written"
    );
    page.press(&mut editor, Key::Escape, Modifiers::NONE);

    page.click_on(&mut editor, "Solid");
    assert_eq!(
        read::<LiquidDef>(&mut editor, POND).underfoot,
        Underfoot::Solid
    );
    assert!(
        page.drawn.rect("Too deep at").is_none(),
        "nobody wades what is walked on: {:?}",
        page.drawn
    );
}

#[test]
fn a_part_added_by_name_shows_on_its_page_and_starts_as_something_the_game_takes() {
    let kinds = [
        (
            "terrain",
            ROCK,
            vec![
                ("Patches of tone", "/mottle"),
                ("Silt", "/silt"),
                ("Clumps", "/clumps"),
            ],
        ),
        (
            "liquid",
            POND,
            vec![
                ("How thick it is", "/viscosity"),
                ("Runs downhill", "/flow"),
                ("Glows", "/glow"),
                ("Sound", "/sounds"),
                ("Rain on it", "/rain"),
                ("Snow on it", "/snow"),
                ("Boats float", "/floats"),
                ("Ripples", "/ripples"),
            ],
        ),
        (
            "weather",
            AREA,
            vec![
                ("How long it takes to turn", "/turns"),
                ("Patches", "/patches"),
            ],
        ),
    ];
    for (table, name, parts) in kinds {
        let scratch = tempfile::tempdir().expect("scratch");
        let mut editor = support::open(support::game().pond(), &scratch);
        let mut page = Page::of(&mut editor, table, name);
        for (part, pointer) in parts {
            add_part(&mut page, &mut editor, part);
            let shown = page.thing.fields.iter();
            let shown: Vec<&str> = shown.map(|field| field.pointer.as_str()).collect();
            assert!(shown.contains(&pointer), "{part} shows: {shown:?}");
            let alarmed = editor.messages.newest().filter(|told| told.alarming);
            assert_eq!(alarmed.map(|told| told.text.clone()), None, "{part}");
            assert!(support::refused(&mut editor).is_none(), "{part}");
        }
    }

    let scratch = tempfile::tempdir().expect("scratch");
    let chilled = json!({ "name": "Chilled", "icon": "icons/chill.png", "kind": "debuff" });
    let game = support::game()
        .pond()
        .file("icons/chill.png", testkit::png(32, 32))
        .status("chilled", chilled);
    let mut editor = support::open(game, &scratch);
    let mut page = Page::of(&mut editor, "liquid", POND);
    add_part(&mut page, &mut editor, "Gives a status");
    pick_what_waits(&mut page, &mut editor, "chilled");
    let given = read::<LiquidDef>(&mut editor, POND).gives.len();
    assert_eq!(given, 1, "the status picked is taken as the row started");

    add_part(&mut page, &mut editor, "Rain on it");
    page.click_on(&mut editor, "Rings");
    page.click_on(&mut editor, "Hisses");
    let rain = read::<LiquidDef>(&mut editor, POND).rain;
    assert!(
        matches!(rain, RainOn::Hisses { .. }),
        "the choice is taken as it started: {rain:?}"
    );
}

/// Two areas that use one terrain, one liquid and one weather between them.
fn shared() -> Game {
    let laid = |area: &mut serde_json::Value| {
        area["liquids"] = json!({ "0": path("liquid", POND) });
        area["weather"] = json!(path("weather", AREA));
    };
    support::game()
        .area(HALL, &Map::open(8, 8), json!([]))
        .pond()
        .edit("area", AREA, laid)
        .edit("area", HALL, laid)
}

/// The same two areas, their weather left to the defaults of areas.
fn sharing_the_defaults() -> Game {
    let unsaid = |area: &mut serde_json::Value| {
        let fields = area.as_object_mut().expect("an area's fields");
        fields.remove("weather");
    };
    shared()
        .edit_default("area", |area| {
            area["weather"] = json!(path("weather", AREA));
        })
        .edit("area", AREA, unsaid)
        .edit("area", HALL, unsaid)
}

#[test]
fn an_area_takes_what_it_shares_for_its_own_as_a_copy_based_on_it_in_one_step() {
    let kinds = [
        ("terrain", TURF, "/terrains/0", shared()),
        ("liquid", POND, "/liquids/0", shared()),
        ("weather", AREA, "/weather", shared()),
        ("weather", AREA, "/weather", sharing_the_defaults()),
    ];
    for (table, name, named_at, game) in kinds {
        let scratch = tempfile::tempdir().expect("scratch");
        let mut editor = support::open(game, &scratch);
        let (hall, shared) = (path("area", HALL), path(table, name));
        let named = |editor: &mut Editor, area: &str| {
            let named = file_of(editor, area).pointer(named_at).cloned();
            named.and_then(|named| named.as_str().map(str::to_owned))
        };
        let stated = named(&mut editor, &hall);
        let elsewhere = named(&mut editor, &support::area());
        editor.open_row("area", &hall);
        editor.open_row(table, &shared);
        let mut page = Page::of(&mut editor, table, name);

        page.click_on(&mut editor, "Make it this area's own");

        let own = named(&mut editor, &hall).expect("the area names one");
        assert_ne!(own, shared, "{table}");
        assert_eq!(file_of(&mut editor, &own)["based_on"], json!(shared));
        assert_eq!(
            named(&mut editor, &support::area()),
            elsewhere,
            "no other area follows"
        );
        support::content(&mut editor);
        assert!(support::refused(&mut editor).is_none(), "the game loads");

        editor.undo();
        assert_eq!(named(&mut editor, &hall), stated);
        let files = support::files(&mut editor);
        let gone = files.json_owned(&fields_file(&own)).is_none();
        assert!(gone, "one undo: {table}");
    }
}

/// A terrain the start area alone paints, so that its preview lies under that area's weather.
const HEATH: &str = "heath";

fn heathland() -> Game {
    let heath = json!({ "color": [120, 110, 80, 255], "footstep": path("sound", STEP) });
    let game = support::game().row(TerrainDef::TABLE, HEATH, heath);
    game.edit("area", AREA, |area| {
        area["terrains"]["2"] = json!(path(TerrainDef::TABLE, HEATH));
    })
}

/// The ways the preview of `page` can be shown, as the chips beside its stage say them.
fn ways(page: &TallPage) -> &[ShownWay] {
    let preview = page.preview.as_ref().expect("the page has a preview");
    &preview.run.as_ref().expect("it says what it shows").ways
}

/// Clicks the chip of the way called `name` beside the preview of `page`.
fn pick_way(page: &mut TallPage, editor: &mut Editor, name: &str) {
    let chip = ways(page).iter().find(|way| way.name == name);
    let at = chip.expect("the way is offered").rect.center();
    page.click(editor, at);
}

/// How the stretch of terrain the preview's stage was last asked to draw lies: how hard the rain
/// fell that it lies as left by, and how much of what falls on its middle falls as snow.
fn stretch_asked_for(editor: &Editor) -> (f32, f32) {
    let asked = editor.views.area.viewports.asked();
    let asked = asked.last().expect("the preview asks for its stage");
    let middle = TERRAIN_STAGE.bounds().center();
    (asked.rained, rain::snow_share(&asked.picture.area, middle))
}

/// A terrain's preview lies dry, soaked or under snow as the chip picked says, and its stage is
/// asked for the stretch so: under snow it is the stretch in air that freezes, which the stage
/// shows in place of the mild one it showed before. A chip the weather the terrain is shown under
/// can't show is not to be picked and says why.
#[test]
fn a_terrains_preview_lies_dry_soaked_or_under_snow_as_picked_where_its_weather_can_show_it() {
    let heath = EditorPage::for_row(TerrainDef::TABLE, &path(TerrainDef::TABLE, HEATH));
    let snowing = heathland().rain(AREA).edit("weather", AREA, |weather| {
        weather["snow"] = json!({
            "drawn_by": { "shader": path("shader", "falling") },
            "shells": [4.0], "below": 0.0, "mixes": 2.0, "settles": 60.0, "melts": 60.0,
            "cover": [240, 240, 250],
        });
    });
    let scratch = tempfile::tempdir().expect("scratch");
    let mut editor = support::open(snowing, &scratch);
    let mut page = TallPage::of(&mut editor, heath.clone());
    let said = |page: &TallPage| -> Vec<(String, bool, Option<String>)> {
        let ways = ways(page).iter();
        ways.map(|way| (way.name.clone(), way.picked, way.refused.clone()))
            .collect()
    };
    let way = |name: &str, picked: bool| (name.to_owned(), picked, None);
    assert_eq!(
        said(&page),
        [way("dry", true), way("wet", false), way("snowed on", false)]
    );
    assert_eq!(stretch_asked_for(&editor), (0.0, 0.0));

    pick_way(&mut page, &mut editor, "wet");
    assert_eq!(
        said(&page),
        [way("dry", false), way("wet", true), way("snowed on", false)]
    );
    assert_eq!(
        stretch_asked_for(&editor),
        (1.0, 0.0),
        "soaked, in mild air"
    );

    pick_way(&mut page, &mut editor, "snowed on");
    assert_eq!(
        stretch_asked_for(&editor),
        (1.0, 1.0),
        "the same fall as snow"
    );

    pick_way(&mut page, &mut editor, "dry");
    assert_eq!(
        stretch_asked_for(&editor),
        (0.0, 0.0),
        "the mild stretch again"
    );

    for (game, wet, snowed_on) in [
        (
            heathland().rain(AREA),
            None,
            Some("The weather it is shown under has no snow"),
        ),
        (
            heathland(),
            Some("The weather it is shown under has no rain"),
            Some("The weather it is shown under has no snow"),
        ),
    ] {
        let scratch = tempfile::tempdir().expect("scratch");
        let mut editor = support::open(game, &scratch);
        let mut page = TallPage::of(&mut editor, heath.clone());
        let refused =
            |name: &str, why: Option<&str>| (name.to_owned(), false, why.map(str::to_owned));
        assert_eq!(
            said(&page),
            [
                way("dry", true),
                refused("wet", wet),
                refused("snowed on", snowed_on)
            ]
        );
        pick_way(&mut page, &mut editor, "snowed on");
        assert_eq!(
            said(&page)[0],
            way("dry", true),
            "a chip that can't be shown picks nothing"
        );
        assert_eq!(stretch_asked_for(&editor), (0.0, 0.0));
    }
}
