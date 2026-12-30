use std::collections::BTreeMap;
use std::path::PathBuf;

use editor::app::Editor;
use editor::views::area::area_parts::{self, Part};
use editor::views::area::area_places::{self, Heading};
use editor::views::area::area_select;
use editor::views::area::area_size;
use editor::views::area::area_start::{self, StartAs};
use editor::views::area::kinds::Armed;
use editor::views::area::nodes::{self, SceneTree};
use editor::views::area::{inspect, view_key};
use engine::core::ground::GroundSize;
use engine::core::math::Pos;
use engine::core::units::Degrees;
use engine::core::work::WorkStep;
use engine::systems::area::group::{GroupCopy, GroupDef};
use engine::systems::area::scene::SceneNode;
use engine::systems::area::{AreaDef, AreaModule, AreaPlace, TimeOfDayName};
use serde_json::json;
use testkit::path;
use ui::egui;

use crate::support::{self, Frames, Window, area};

fn size(width: u32, height: u32) -> GroundSize {
    GroundSize { width, height }
}

fn files(editor: &mut Editor, scratch: &tempfile::TempDir) -> BTreeMap<PathBuf, Vec<u8>> {
    support::written(editor);
    support::bytes_under(&scratch.path().join("game"))
}

fn read(editor: &mut Editor) -> std::sync::Arc<AreaDef> {
    support::settled(editor);
    editor
        .read_so_far::<AreaDef>(&area())
        .expect("the area reads")
}

fn things(editor: &mut Editor) -> Vec<(String, Pos<engine::core::units::Meters>)> {
    support::settled(editor);
    nodes::modules(&support::scene(editor, &area()))
        .iter()
        .filter_map(|module| match &module.module {
            AreaModule::Thing(thing) => Some((thing.name.clone()?, thing.at)),
            _ => None,
        })
        .collect()
}

fn thing_at(name: &str, x: f64, y: f64) -> SceneNode {
    let mut node = support::thing(name);
    if let Some(AreaModule::Thing(thing)) = node.as_module_mut() {
        thing.at = Pos::new(x, y);
    }
    node
}

fn open_with_things(scratch: &tempfile::TempDir) -> Editor {
    let mut editor = support::open(support::game(), scratch);
    area_size::resize(&mut editor, &area(), size(16, 16));
    support::settled(&mut editor);
    assert!(nodes::change_scene(&mut editor, &area(), |scene| {
        SceneTree::new(scene).append(vec![thing_at("near", 2.0, 2.0), thing_at("far", 12.0, 3.0)]);
        Some("Add things".to_owned())
    }));
    support::settled(&mut editor);
    editor
}

#[test]
fn a_new_size_moves_nothing_and_one_that_cuts_things_off_waits_to_be_confirmed() {
    let scratch = tempfile::tempdir().expect("scratch");
    let mut editor = open_with_things(&scratch);
    area_size::resize(&mut editor, &area(), size(20, 20));
    assert_eq!(read(&mut editor).size, size(20, 20));
    let placed = things(&mut editor);
    let grown = files(&mut editor, &scratch);

    area_size::resize(&mut editor, &area(), size(10, 10));
    assert_eq!(
        files(&mut editor, &scratch),
        grown,
        "nothing is written while the cut waits"
    );
    assert_eq!(area_size::cut_off(&editor, &area(), size(10, 10)).len(), 1);
    assert_eq!(
        editor.views.area.view(&view_key(&area())).panel.cut(),
        Some(size(10, 10))
    );
    area_size::drop_cut(&mut editor, &area());
    area_size::confirm_cut(&mut editor, &area());
    assert_eq!(
        files(&mut editor, &scratch),
        grown,
        "a dropped size is gone"
    );

    area_size::resize(&mut editor, &area(), size(10, 10));
    area_size::confirm_cut(&mut editor, &area());
    assert_eq!(read(&mut editor).size, size(10, 10));
    assert_eq!(
        things(&mut editor),
        placed[..1],
        "what lies wholly inside stays"
    );
    editor.undo();
    assert_eq!(files(&mut editor, &scratch), grown, "one undo");
    editor.undo();
    assert_eq!(read(&mut editor).size, size(16, 16), "growing is one undo");
    assert_eq!(things(&mut editor), placed, "growing moved nothing");
}

/// What a smaller size cuts off is counted, which no frame waits for: the stage says how much once it
/// is, and a size that cuts nothing off is taken then without being confirmed.
#[test]
fn a_smaller_size_waits_until_what_it_cuts_off_is_counted() {
    let scratch = tempfile::tempdir().expect("scratch");
    let mut editor = open_with_things(&scratch);
    let mut frames = Frames::new(egui::vec2(1400.0, 900.0));
    support::settle(&mut editor, |editor| {
        support::area_frames(&mut frames, editor, &area(), Vec::new())
    });
    let mut said = |editor: &mut Editor| {
        let drawn = support::area_frames(&mut frames, editor, &area(), Vec::new());
        let mut texts = drawn.0.into_iter().map(|(text, _)| text);
        texts.find(|text| text.starts_with("Cuts off"))
    };
    let hold = editor.work.hold(|kind| kind.step == WorkStep::Preparing);
    area_size::resize(&mut editor, &area(), size(10, 10));
    for _ in 0..3 {
        assert_eq!(said(&mut editor), None);
    }
    drop(hold);
    let cuts = support::settle(&mut editor, &mut said);
    assert_eq!(cuts.as_deref(), Some("Cuts off 1 thing"));

    let hold = editor.work.hold(|kind| kind.step == WorkStep::Preparing);
    area_size::resize(&mut editor, &area(), size(14, 14));
    said(&mut editor);
    assert_eq!(read(&mut editor).size, size(16, 16), "it isn't counted yet");
    drop(hold);
    let cuts = support::settle(&mut editor, &mut said);
    assert_eq!((cuts, read(&mut editor).size), (None, size(14, 14)));
}

/// The game drawn may be a step behind the files as a size is typed: what was just laid counts.
#[test]
fn a_size_that_cuts_off_a_copy_laid_right_before_waits_to_be_confirmed() {
    let scratch = tempfile::tempdir().expect("scratch");
    let barrel = json!([{
        "type": "thing", "prop": path("prop", "barrel"), "at": { "x": 0.5, "y": 0.5 },
    }]);
    let mut editor = support::open(
        support::game()
            .prop("barrel", json!([]))
            .group("shelf", barrel),
        &scratch,
    );
    let reader = editor.reader().expect("the files");
    let copy = SceneNode::from(GroupCopy {
        name: None,
        based_on: reader
            .id_of::<GroupDef>(&path("group", "shelf"))
            .expect("the group"),
        at: Pos::new(12.0, 3.0),
        turn: Degrees(0.0),
        own: BTreeMap::new(),
    });
    area_size::resize(&mut editor, &area(), size(16, 16));
    let mut frames = Frames::new(egui::vec2(1400.0, 900.0));
    let mut said = |editor: &mut Editor| {
        let drawn = support::area_frames(&mut frames, editor, &area(), Vec::new());
        let mut texts = drawn.0.into_iter().map(|(text, _)| text);
        texts.find(|text| text.starts_with("Cuts off"))
    };
    support::settle(&mut editor, &mut said);
    assert!(nodes::change_scene(&mut editor, &area(), |scene| {
        SceneTree::new(scene).append(vec![copy]);
        Some("Lay a copy".to_owned())
    }));
    area_size::resize(&mut editor, &area(), size(10, 10));
    let cuts = support::settle(&mut editor, &mut said);
    assert_eq!(cuts.as_deref(), Some("Cuts off 1 thing"));
    let waits = editor.views.area.view(&view_key(&area())).panel.cut();
    assert_eq!(
        (waits, read(&mut editor).size),
        (Some(size(10, 10)), size(16, 16))
    );
}

/// What is done to an area whole is done from its panel: its page has no other head.
#[test]
fn an_area_is_renamed_from_the_menu_over_its_panel_even_as_a_card_is_picked_up() {
    let scratch = tempfile::tempdir().expect("scratch");
    let mut editor = open_with_things(&scratch);
    let mut window = Window::new(1600.0);
    editor.open_path(&area());
    let drawn = window.frame(&mut editor, Vec::new());
    assert!(drawn.any(|text| text.starts_with("Used by")), "{drawn:?}");

    let more = ui::glyph::Mark::More.text(1.0).text().to_owned();
    let menu = window.click(&mut editor, &more);
    for entry in ["Duplicate", "Delete", "Start ground from a heightmap…"] {
        assert!(menu.any(|text| text == entry), "{entry}: {menu:?}");
    }
    window.click(&mut editor, "Rename");
    editor
        .views
        .area
        .view_mut(&view_key(&area()))
        .drawing
        .arm(Armed::Shape);
    window.type_text(&mut editor, "Low fen");
    window.press(&mut editor, egui::Key::Enter, egui::Modifiers::NONE);
    support::settled(&mut editor);
    let page = editor::tabs::page_in_front(&editor).and_then(|page| page.file());
    let page = page.expect("the area's page is still in front");
    assert_eq!(editor.name_of(&page), "Low fen");
}

#[test]
fn when_makes_the_place_that_is_the_whole_area_with_its_heading_in_one_undo() {
    for heading in [
        Heading::Enters,
        Heading::Leaves,
        Heading::Begins(TimeOfDayName("Night".to_owned())),
    ] {
        let scratch = tempfile::tempdir().expect("scratch");
        let game = support::game()
            .asset("icons/time.png", testkit::png(1, 1))
            .edit_settings(|settings| {
                settings["daylight"] = serde_json::json!({
                    "day_length": 1200.0,
                    "start": 12.0,
                    "times": [{ "name": "Night", "from": 21.0, "eases": 0.0,
                        "color": [0, 0, 0], "icon": "icons/time.png" }],
                });
            });
        let mut editor = support::open(game, &scratch);
        let before = files(&mut editor, &scratch);
        let triggers = |place: &AreaPlace| {
            let script = place.script.as_ref();
            script.map_or(0, |script| script.triggers().count())
        };
        assert!(area_places::whole_place(&editor, &area()).is_none());

        area_places::add_when(&mut editor, &area(), &heading).expect("adds");
        support::settled(&mut editor);
        let (_, place) = area_places::whole_place(&editor, &area()).expect("a place");
        assert_eq!(triggers(&place), 1, "{heading:?}");

        area_places::add_when(&mut editor, &area(), &heading).expect("adds");
        support::settled(&mut editor);
        let (_, place) = area_places::whole_place(&editor, &area()).expect("a place");
        assert_eq!(triggers(&place), 1, "it begins once by each");

        editor.undo();
        assert_eq!(
            files(&mut editor, &scratch),
            before,
            "one undo of {heading:?}"
        );
    }
}

#[test]
fn character_select_takes_the_stages_view_and_only_its_last_slot_goes() {
    let scratch = tempfile::tempdir().expect("scratch");
    let mut editor = support::open(support::game(), &scratch);
    let select = testkit::path("area", testkit::CHARACTER_SELECT_AREA);
    let overlook = |editor: &mut Editor| {
        support::settled(editor);
        let area = editor.read::<AreaDef>(&select).and_then(Result::ok);
        let area = area.expect("the area reads");
        area.overlook.clone().expect("character select")
    };
    let start = overlook(&mut editor);
    let count = start.slots.len();
    editor.views.area.ensure_view(&select);
    let view = editor.views.area.view_mut(&view_key(&select));
    view.camera.look_at(Pos::new(3.0, 5.0));

    area_select::add_slot(&mut editor, &select);
    let more = overlook(&mut editor);
    assert_eq!(more.slots[..count], start.slots[..]);
    assert_eq!(more.slots[count].at, Pos::new(3.0, 5.0), "at the middle");
    assert_eq!(area_select::open_slot_of(&editor, &select), Some(count));

    area_select::open_slot(&mut editor, &select, None);
    let view = editor.views.area.view_mut(&view_key(&select));
    view.camera.distance.0 = 12.0;
    let camera = view.camera;
    area_select::set_view(&mut editor, &select);
    let set = overlook(&mut editor);
    assert_eq!(set.target, Pos::new(3.0, 5.0));
    let away = (set.eye.x - set.target.x).hypot(set.eye.y - set.target.y);
    let straight = away.hypot(set.eye_height.0 - set.target_height.0);
    assert!((straight - camera.distance.0).abs() < 0.05, "{straight}");
    assert_eq!(set.fov, camera.lens());

    let view = editor.views.area.view_mut(&view_key(&select));
    view.camera.look_at(Pos::new(1.0, 1.0));
    area_select::look_through(&mut editor, &select);
    support::settled(&mut editor);
    area_select::set_view(&mut editor, &select);
    let again = overlook(&mut editor);
    assert!(
        (again.eye.x - set.eye.x).abs() < 0.05 && (again.eye.y - set.eye.y).abs() < 0.05,
        "looking through it stands where it looks from: {again:?} for {set:?}"
    );

    area_select::open_slot(&mut editor, &select, Some(0));
    area_select::set_view(&mut editor, &select);
    let seen = overlook(&mut editor);
    assert_ne!(
        seen.slots[0].view, start.slots[0].view,
        "an open slot's own view"
    );

    area_select::remove_last_slot(&mut editor, &select);
    assert_eq!(overlook(&mut editor).slots, seen.slots[..count]);
    area_parts::take_part(&mut editor, &select, Part::CharacterSelect);
    overlook(&mut editor);

    area_parts::add_part(&mut editor, &area(), Part::CharacterSelect);
    support::settled(&mut editor);
    assert!(
        !area_parts::parts(&mut editor, &area()).contains(&Part::CharacterSelect),
        "only the area the game shows it over can have it"
    );
}

#[test]
fn start_as_shapes_untouched_ground_in_one_undo_and_is_refused_once_touched() {
    for shape in [
        StartAs::Flat,
        StartAs::Hills,
        StartAs::Valley,
        StartAs::Island,
    ] {
        let scratch = tempfile::tempdir().expect("scratch");
        let mut editor = support::open(support::game(), &scratch);
        let before = files(&mut editor, &scratch);
        assert!(area_start::untouched(&read(&mut editor)));

        area_start::start_as(&mut editor, &area(), shape).expect("starts");
        let shaped = read(&mut editor);
        let flat = shape == StartAs::Flat;
        assert_eq!(area_start::untouched(&shaped), flat, "{shape:?}");
        if !flat {
            let again = area_start::start_as(&mut editor, &area(), shape);
            assert!(again.is_err(), "{shape:?} over touched ground");
        }
        editor.undo();
        assert_eq!(
            files(&mut editor, &scratch),
            before,
            "one undo of {shape:?}"
        );
    }
    let scratch = tempfile::tempdir().expect("scratch");
    let mut editor = open_with_things(&scratch);
    assert!(area_start::start_as(&mut editor, &area(), StartAs::Hills).is_err());
}

/// A private copy is in the area's file from the moment it is added, what it still lacks named
/// among what stops the game, and the rest of the area is worked on all the while.
#[test]
fn a_private_copy_is_written_as_it_is_added_and_names_what_it_lacks() {
    let scratch = tempfile::tempdir().expect("scratch");
    let mut editor = support::open(support::game(), &scratch);
    let before = files(&mut editor, &scratch);
    let lacks = |editor: &mut Editor| -> Vec<String> {
        let gaps = support::settled(editor).gaps.iter();
        gaps.map(|gap| gap.at.pointer().to_owned())
            .filter(|at| at.starts_with("/private"))
            .collect()
    };
    let has = |editor: &mut Editor| area_parts::parts(editor, &area()).contains(&Part::Private);
    let mut frames = Frames::new(egui::vec2(480.0, 2400.0));
    let mut show = |editor: &mut Editor, events: Vec<egui::Event>| {
        support::settled(editor);
        support::pictured(editor, &area());
        frames.run(events, |ui| {
            inspect::sidebar(editor, ui, &view_key(&area()));
        })
    };
    editor.views.area.ensure_view(&area());
    show(&mut editor, Vec::new());
    show(&mut editor, Vec::new());
    let add = show(&mut editor, Vec::new()).at("+ Add");
    for events in support::click(add) {
        show(&mut editor, events);
    }
    let typed = vec![egui::Event::Text("Private copy".to_owned())];
    show(&mut editor, typed);
    let offered = show(&mut editor, Vec::new()).choice("Private copy");
    for events in support::click(offered) {
        show(&mut editor, events);
    }
    assert_eq!(support::refused(&mut editor), None);
    let whole = [
        "/private/goals",
        "/private/price",
        "/private/says/empty",
        "/private/says/right",
        "/private/says/wrong",
    ];
    let mut lacking = lacks(&mut editor);
    lacking.sort();
    assert!(
        lacking
            .iter()
            .all(|at| whole.iter().any(|lacked| lacked.starts_with(at.as_str())))
            && lacking.contains(&"/private/price".to_owned()),
        "what it lacks is named: {lacking:?}"
    );

    let shown = show(&mut editor, Vec::new());
    assert!(
        shown.any(|text| text.starts_with("The private copy still needs a price,")),
        "and beside its card: {shown:?}"
    );

    let label = shown.at("Nothing put in");
    for events in support::click(label + egui::vec2(180.0, 0.0)) {
        show(&mut editor, events);
    }
    show(&mut editor, vec![egui::Event::Text("Shut".to_owned())]);
    show(
        &mut editor,
        support::key(egui::Key::Enter, egui::Modifiers::NONE),
    );
    show(&mut editor, Vec::new());
    assert_eq!(support::refused(&mut editor), None);
    let left = lacks(&mut editor);
    assert!(
        left.contains(&"/private/price".to_owned())
            && left.contains(&"/private/says/wrong".to_owned())
            && !left.contains(&"/private/says/empty".to_owned()),
        "what was typed is no longer lacked: {left:?}"
    );

    let grown = size(40, 40);
    area_size::resize(&mut editor, &area(), grown);
    assert_eq!(support::refused(&mut editor), None);
    assert_eq!(read(&mut editor).size, grown);
    assert_eq!(
        lacks(&mut editor),
        left,
        "another change leaves it as it is"
    );
    let applied = |editor: &Editor| {
        let project = editor.project.as_ref();
        project.map_or(0, |project| project.history.applied())
    };
    let steps = applied(&editor);
    while applied(&editor) > 0 {
        editor.undo();
        support::settled(&mut editor);
    }
    let after = files(&mut editor, &scratch);
    let changed: Vec<_> = (before.keys().chain(after.keys()))
        .filter(|file| before.get(*file) != after.get(*file))
        .collect();
    assert!(changed.is_empty(), "undoing leaves nothing: {changed:?}");
    for _ in 0..steps {
        editor.redo();
        support::settled(&mut editor);
    }
    support::written(&mut editor);
    drop(editor);
    let mut editor = support::reopen(&scratch);
    assert!(
        has(&mut editor),
        "it is there when the game is opened again"
    );
    assert_eq!(lacks(&mut editor), left);
}

const PARTS: [(&str, Part); 10] = [
    ("Private copy", Part::Private),
    ("Mounts", Part::Mounts),
    ("Sky", Part::Sky),
    ("Haze", Part::Haze),
    ("Lies in another area", Part::LiesIn),
    ("Steepest walk", Part::SteepestWalk),
    ("Sharper map", Part::SharperMap),
    ("Finer ground", Part::FinerGround),
    ("Colder with height", Part::ColderWithHeight),
    ("Sound where no place has its own", Part::Sound),
];

#[test]
fn a_part_picked_under_add_stands_on_the_panel_until_its_cross_takes_it_away() {
    for (line, part) in PARTS {
        let scratch = tempfile::tempdir().expect("scratch");
        let mut editor = support::open(support::game(), &scratch);
        let had = area_parts::parts(&mut editor, &area());
        if had.contains(&part) {
            continue;
        }
        let mut frames = Frames::new(egui::vec2(480.0, 2400.0));
        let mut show = |editor: &mut Editor, events: Vec<egui::Event>| {
            support::settled(editor);
            support::pictured(editor, &area());
            frames.run(events, |ui| {
                inspect::sidebar(editor, ui, &view_key(&area()));
            })
        };
        editor.views.area.ensure_view(&area());
        show(&mut editor, Vec::new());
        show(&mut editor, Vec::new());
        let add = show(&mut editor, Vec::new()).at("+ Add");
        for events in support::click(add) {
            show(&mut editor, events);
        }
        show(&mut editor, vec![egui::Event::Text(line.to_owned())]);
        let offered = show(&mut editor, Vec::new()).choice(line);
        for events in support::click(offered) {
            show(&mut editor, events);
        }
        show(&mut editor, Vec::new());
        let with = area_parts::parts(&mut editor, &area());
        assert!(
            with.contains(&part),
            "{line}: {with:?}, told {:?}, the form says {:?}",
            support::told(&editor),
            editor.form.errors
        );
        assert!(
            editor.form.errors.is_empty(),
            "{line} just added is told of nothing it lacks before anyone could type it: {:?}",
            editor.form.errors
        );

        area_parts::take_part(&mut editor, &area(), part);
        show(&mut editor, Vec::new());
        assert_eq!(area_parts::parts(&mut editor, &area()), had, "{line}");
    }
}

#[test]
fn the_parts_an_areas_file_states_stand_until_their_cross_returns_them_to_the_default() {
    let scratch = tempfile::tempdir().expect("scratch");
    let mut editor = support::open(support::game(), &scratch);
    let stated = [Part::Haze, Part::SteepestWalk];
    assert_eq!(area_parts::parts(&mut editor, &area()), stated);
    for (left, part) in stated.into_iter().enumerate() {
        area_parts::take_part(&mut editor, &area(), part);
        support::settled(&mut editor);
        assert_eq!(area_parts::parts(&mut editor, &area()), stated[left + 1..]);
    }
}
