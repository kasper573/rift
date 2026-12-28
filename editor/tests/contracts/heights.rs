use std::io::Cursor;
use std::path::Path;

use editor::app::Editor;
use editor::tabs::EditorPage;
use editor::views::area::camera::AreaCanvas;
use editor::views::area::height_import;
use editor::views::area::heights::{
    self, HeightNote, HeightPicture, HeightSettings, LaidHeights, MetresPerPixel, review,
};
use editor::views::area::show::ShowTick;
use editor::views::area::view_key;
use engine::core::content::ContentFile;
use engine::core::ground::{GroundSize, Heightfield, LiquidSurface, TileKey};
use engine::core::math::{Pos, Size};
use engine::core::units::{GROUND_ORIGIN, Meters};
use engine::core::work::wait_for;
use engine::systems::area::AreaDef;
use image::{DynamicImage, ImageBuffer, ImageFormat, Luma, LumaA, Rgb};
use serde_json::json;
use testkit::{HEIGHTS, Map, path};
use ui::egui;

use crate::support::{self, Drawn, Window, area};

#[test]
fn an_import_of_heights_is_one_undo_with_each_refusal_as_a_case() {
    an_empty_area_takes_the_pictures_size();
    a_picture_that_cannot_be_heights_is_refused_by_name();
    what_is_doubted_is_said();
    a_picture_laid_on_a_shaped_area_moves_its_water_when_asked();
    the_ground_a_way_shapes_counts_among_the_slopes_of_new_ground();
    a_piece_stands_on_the_stage_until_it_is_imported_or_cancelled();
    an_import_begun_before_the_area_shows_lies_in_its_middle_and_leaves_it_as_it_opens();
    an_empty_area_stands_as_wide_as_the_picture_before_it_is();
    the_person_for_scale_stands_where_a_house_does_not_hide_it();
}

fn an_empty_area_takes_the_pictures_size() {
    let scratch = tempfile::tempdir().expect("scratch");
    let mut editor = support::open(support::game(), &scratch);
    let before = files(&mut editor, &scratch);
    let picture = read(ramp(331, 201));
    let settings = HeightSettings {
        metres_per_pixel: MetresPerPixel(0.25),
        black: Meters(-10.0),
        white: Meters(30.0),
        ..HeightSettings::default()
    };
    assert_eq!(
        said(&editor, &picture, &settings),
        ["Covers 82.5 × 50 m; the area becomes 83 × 50 m"]
    );
    import(&mut editor, &area(), &picture, &settings).expect("the picture imports");
    support::settled(&mut editor);
    let imported = terrain(&editor);
    assert_eq!(
        imported.size,
        GroundSize {
            width: 83,
            height: 50
        }
    );
    assert_eq!(
        (imported.relief.lowest, imported.relief.highest),
        (Meters(-10.0), Meters(30.0)),
        "the limits widen to what black and white stand for"
    );
    for (along, height) in [(0.0, -10.0), (41.25, 10.0), (82.5, 30.0), (83.0, 30.0)] {
        let found = (imported.heights)
            .whole(testkit::off())
            .height_at(Pos::new(GROUND_ORIGIN.x + along, 25.0));
        assert!(
            (found.0 - height).abs() < 0.05,
            "{found:?} at {along} m from the area's corner"
        );
    }
    editor.undo();
    assert_eq!(files(&mut editor, &scratch), before, "one undo");
}

fn a_picture_that_cannot_be_heights_is_refused_by_name() {
    let tile = Heightfield::from_fn(
        GroundSize {
            width: 8,
            height: 8,
        },
        HEIGHTS,
        |column, _| Meters(f64::from(column % 4)),
    )
    .encode_tile(TileKey {
        level: 0,
        column: 0,
        row: 0,
    })
    .expect("they read")
    .expect("a tile of heights");
    let colour = ImageBuffer::from_fn(4, 4, |x, _| Rgb([x as u8, 0, 0]));
    let holed = ImageBuffer::from_fn(4, 4, |x, _| {
        LumaA([x as u16, if x == 0 { 0 } else { u16::MAX }])
    });
    let flat = ImageBuffer::from_pixel(4, 4, Luma([7u16]));
    for (file, bytes, sentence) in [
        (
            "land.png",
            png(colour),
            "land.png is a colour picture. Saving in colour can bend the heights. Save it as \
             greyscale, 16 bits.",
        ),
        (
            "land.png",
            png(holed),
            "land.png is see-through in parts. A height needs every pixel solid.",
        ),
        (
            "land.png",
            png(flat),
            "land.png is one flat grey. It holds no hills or hollows.",
        ),
        (
            "land.png",
            tile.to_vec(),
            "land.png is a ground tile of the engine's own, not a heightmap.",
        ),
        (
            "start.area/paint/0_0_0.png",
            png(ImageBuffer::from_fn(4, 4, |x, _| Luma([x as u8]))),
            "0_0_0.png is a ground tile of the engine's own, not a heightmap.",
        ),
    ] {
        let refused = HeightPicture::read(Path::new(file), &bytes).expect_err("refused");
        assert_eq!(refused.says(), sentence);
    }
}

fn what_is_doubted_is_said() {
    let scratch = tempfile::tempdir().expect("scratch");
    let mut editor = support::open(support::game(), &scratch);
    let before = files(&mut editor, &scratch);
    let gentle = HeightSettings {
        white: Meters(4.0),
        ..HeightSettings::default()
    };

    let level = HeightSettings {
        white: Meters(0.0),
        ..gentle
    };
    assert_eq!(
        import(&mut editor, &area(), &read(ramp(33, 17)), &level),
        Err("White is not above black. Make White is higher than Black is.".to_owned())
    );

    let eight_bit = read(ImageBuffer::from_fn(33, 17, |x, _| Luma([x as u8 * 7])));
    let sentence = "Holds 33 heights in all, so slopes become steps.";
    assert_eq!(said(&editor, &eight_bit, &gentle), [sentence]);
    assert_eq!(
        import(&mut editor, &area(), &eight_bit, &gentle),
        Err(sentence.to_owned())
    );
    assert_eq!(files(&mut editor, &scratch), before, "nothing was written");
    let anyway = HeightSettings {
        use_it_anyway: true,
        ..gentle
    };
    import(&mut editor, &area(), &eight_bit, &anyway).expect("used anyway");
    support::settled(&mut editor);
    editor.undo();

    let few = read(ramp(33, 17));
    assert_eq!(said(&editor, &few, &gentle), [sentence]);
    import(&mut editor, &area(), &few, &gentle).expect("only a warning");
    support::settled(&mut editor);
    editor.undo();

    let steep = HeightSettings::default();
    assert_eq!(
        said(&editor, &few, &steep),
        [sentence, "100 % is too steep to walk on"]
    );
    import(&mut editor, &area(), &few, &steep).expect("only a warning");
    support::settled(&mut editor);
    editor.undo();
    assert_eq!(files(&mut editor, &scratch), before);
}

fn a_picture_laid_on_a_shaped_area_moves_its_water_when_asked() {
    let size = GroundSize {
        width: 8,
        height: 8,
    };
    let ground = Heightfield::from_fn(size, HEIGHTS, |_, _| Meters(1.0));
    let pond = LiquidSurface::from_fn(size, HEIGHTS, |_, _| Meters(2.0));
    let scratch = tempfile::tempdir().expect("scratch");
    let game = support::game()
        .ground(support::AREA, &ground)
        .liquid(support::AREA, &pond);
    let mut editor = support::open(game, &scratch);
    let before = files(&mut editor, &scratch);
    let picture = read(ramp(5, 5));
    let settings = HeightSettings {
        black: Meters(3.0),
        white: Meters(4.0),
        at: Pos::new(GROUND_ORIGIN.x + 4.5, GROUND_ORIGIN.y + 4.5),
        move_water: true,
        ..HeightSettings::default()
    };
    let reviewed =
        wait_for(|off| review(&editor, &area(), &picture, &settings, off)).expect("an area");
    assert!(!reviewed.extent.fills && reviewed.over_water);
    import(&mut editor, &area(), &picture, &settings).expect("the picture imports");
    assert_eq!(
        support::refused(&mut editor),
        None,
        "the game loads with the picture"
    );
    let laid = terrain(&editor);
    assert_eq!(laid.size, size, "a shaped area keeps its size");
    for (sample, ground, water) in [((9, 9), 3.0, 4.0), ((13, 13), 4.0, 5.0), ((4, 4), 1.0, 2.0)] {
        assert_eq!(
            laid.heights
                .whole(testkit::off())
                .sample(sample.0, sample.1),
            Meters(ground)
        );
        assert_eq!(
            laid.liquid.whole(testkit::off()).sample(sample.0, sample.1),
            Meters(water)
        );
    }
    editor.undo();
    assert_eq!(files(&mut editor, &scratch), before, "one undo");
}

fn the_ground_a_way_shapes_counts_among_the_slopes_of_new_ground() {
    let scratch = tempfile::tempdir().expect("scratch");
    let lane = json!({
        "width": 2.0,
        "terrain": path("terrain", testkit::TURF),
        "steepest": 8.0,
        "shoulder": 1.0,
    });
    let along = json!([{
        "type": "way",
        "way": path("way", "lane"),
        "points": [{ "x": 4.0, "y": 16.0 }, { "x": 28.0, "y": 16.0 }],
    }]);
    let game = |scene| {
        support::game()
            .area(support::AREA, &Map::open(32, 32), scene)
            .row("way", "lane", lane.clone())
    };
    let bank = read(ImageBuffer::from_fn(33, 33, |_, y| {
        Luma([(y * u32::from(u16::MAX) / 32) as u16])
    }));
    let settings = HeightSettings {
        white: Meters(9.0),
        at: Pos::new(8.0, 8.0),
        ..HeightSettings::default()
    };
    let too_steep = |scene, scratch: &tempfile::TempDir| {
        let editor = support::open(game(scene), scratch);
        let reviewed =
            wait_for(|off| review(&editor, &area(), &bank, &settings, off)).expect("an area");
        (reviewed.steepest, reviewed.too_steep)
    };
    let haven = json!([{
        "type": "place",
        "safe": true,
        "outlines": [testkit::box_border([1.0, 1.0, 2.0, 2.0])],
    }]);
    let (_, open) = too_steep(haven, &scratch);
    let scratch = tempfile::tempdir().expect("scratch");
    let (steepest, crossed) = too_steep(along, &scratch);
    assert!(
        crossed > open && steepest.0 > 38.0,
        "the banks of a lane level across the slope are too steep: {crossed} against {open}"
    );
}

fn a_piece_stands_on_the_stage_until_it_is_imported_or_cancelled() {
    let size = GroundSize {
        width: 64,
        height: 64,
    };
    let ground = Heightfield::from_fn(size, HEIGHTS, |_, _| Meters(1.0));
    let scratch = tempfile::tempdir().expect("scratch");
    let game = support::game()
        .area(support::AREA, &Map::open(64, 64), json!([]))
        .ground(support::AREA, &ground);
    let mut editor = support::open(game, &scratch);
    let before = files(&mut editor, &scratch);
    let middle = Pos::new(GROUND_ORIGIN.x + 32.0, GROUND_ORIGIN.y + 32.0);
    let mut window = Window::new(1400.0);
    editor.open_page(EditorPage::for_row(AreaDef::TABLE, &area()));
    window.frame(&mut editor, Vec::new());

    let begin = |editor: &mut Editor, window: &mut Window| {
        let raised = read(ImageBuffer::from_fn(33, 33, |x, _| {
            Luma([if x == 0 { 0 } else { u16::MAX / 10 }])
        }));
        height_import::begin(editor, &area(), Ok(raised), Some(middle));
        stands_at(editor, window, middle, 5.0)
    };
    let drawn = begin(&mut editor, &mut window);
    assert_eq!(files(&mut editor, &scratch), before, "nothing is written");
    for said in [
        "Import heights",
        "New ground: a preview",
        "Drag it on the stage",
    ] {
        assert!(
            drawn.any(|text| text.eq_ignore_ascii_case(said)),
            "{drawn:?}"
        );
    }
    let rail = |editor: &mut Editor, window: &mut Window| {
        window.click(editor, "Look & sound");
        editor.lists.shows_scene()
    };
    assert!(
        rail(&mut editor, &mut window),
        "the rail waits for the import"
    );
    let shows_walk = |editor: &Editor| {
        let view = editor.views.area.view(&view_key(&area()));
        view.show.contains(&ShowTick::Walk)
    };
    assert!(shows_walk(&editor), "where bodies walk shows by itself");
    let asked = editor.views.area.viewports.asked().last().expect("asked");
    assert_eq!(asked.cast.len(), 1, "a person stands there for scale");

    window.press(&mut editor, egui::Key::Escape, egui::Modifiers::NONE);
    stands_at(&mut editor, &mut window, middle, 1.0);
    assert!(!shows_walk(&editor), "the stage shows what it did before");
    assert_eq!(files(&mut editor, &scratch), before, "nothing was written");

    begin(&mut editor, &mut window);
    let told = window.told(&mut editor).stage;
    let stage = told.expect("the stage is told").rect;
    let asked = editor.views.area.viewports.asked().last().expect("asked");
    let canvas = AreaCanvas::new(stage, asked.camera, asked.picture.area.clone());
    let off = Pos::new(middle.x + 12.0, middle.y);
    let on_stage = |at| canvas.lifted(at, Meters(0.0));
    for events in support::drag(on_stage(middle), on_stage(off)) {
        window.frame(&mut editor, events);
    }
    stands_at(
        &mut editor,
        &mut window,
        Pos::new(middle.x - 6.0, middle.y),
        1.0,
    );
    window.click(&mut editor, "Import");
    support::settled(&mut editor);
    let laid = terrain(&editor).heights;
    let far = Pos::new(middle.x + 18.0, middle.y);
    assert_eq!(
        laid.whole(testkit::off()).height_at(far),
        Meters(5.0),
        "it lies where it was dragged"
    );
    editor.undo();
    assert_eq!(files(&mut editor, &scratch), before, "one undo");
}

fn an_import_begun_before_the_area_shows_lies_in_its_middle_and_leaves_it_as_it_opens() {
    let size = GroundSize {
        width: 64,
        height: 64,
    };
    let ground = Heightfield::from_fn(size, HEIGHTS, |_, _| Meters(1.0));
    let game = || {
        support::game()
            .area(support::AREA, &Map::open(64, 64), json!([]))
            .ground(support::AREA, &ground)
    };
    let looks_at = |editor: &Editor| {
        let asked = editor.views.area.viewports.asked().last().expect("asked");
        asked.camera
    };
    let scratch = tempfile::tempdir().expect("scratch");
    let mut opened = support::open(game(), &scratch);
    opened.open_page(EditorPage::for_row(AreaDef::TABLE, &area()));
    let middle = Pos::new(GROUND_ORIGIN.x + 32.0, GROUND_ORIGIN.y + 32.0);
    stands_at(&mut opened, &mut Window::new(1400.0), middle, 1.0);

    let scratch = tempfile::tempdir().expect("scratch");
    let mut editor = support::open(game(), &scratch);
    let mut window = Window::new(1400.0);
    editor.open_page(EditorPage::for_row(AreaDef::TABLE, &area()));
    let raised = ImageBuffer::from_fn(33, 33, |_, y| Luma([if y == 0 { 0 } else { u16::MAX }]));
    height_import::begin(&mut editor, &area(), Ok(read(raised)), None);
    stands_at(&mut editor, &mut window, middle, 50.0);
    window.press(&mut editor, egui::Key::Escape, egui::Modifiers::NONE);
    stands_at(&mut editor, &mut window, middle, 1.0);
    assert_eq!(looks_at(&editor), looks_at(&opened));
}

fn the_person_for_scale_stands_where_a_house_does_not_hide_it() {
    let scratch = tempfile::tempdir().expect("scratch");
    let middle = Pos::new(GROUND_ORIGIN.x + 32.0, GROUND_ORIGIN.y + 32.0);
    let wall = middle.y + 1.0;
    let game = support::game()
        .shader_on("stone", engine::systems::area::stages::PROP)
        .row(
            "material",
            "stone",
            json!({ "drawn_by": { "shader": path("shader", "stone") } }),
        )
        .row(
            "wall",
            "high",
            json!({ "made_of": path("material", "stone"), "height": 12.0, "thick": 0.3 }),
        )
        .area(
            support::AREA,
            &Map::open(64, 64),
            json!([{
                "type": "wall",
                "wall": path("wall", "high"),
                "points": [{ "x": 4.0, "y": wall }, { "x": 60.0, "y": wall }],
            }]),
        );
    let mut editor = support::open(game, &scratch);
    let mut window = Window::new(1400.0);
    editor.open_page(EditorPage::for_row(AreaDef::TABLE, &area()));
    window.frame(&mut editor, Vec::new());
    let gentle = ImageBuffer::from_fn(33, 33, |x, _| Luma([if x == 0 { 0u16 } else { 1000 }]));
    height_import::begin(&mut editor, &area(), Ok(read(gentle)), Some(middle));
    let height = 50.0 * 1000.0 / f64::from(u16::MAX);
    stands_at(&mut editor, &mut window, middle, height);
    let asked = editor.views.area.viewports.asked().last().expect("asked");
    let person = asked.cast.first().expect("a person").place.at;
    assert!(
        person.y > wall,
        "the camera looks from the south, over the wall: {person:?}"
    );
}

fn an_empty_area_stands_as_wide_as_the_picture_before_it_is() {
    let scratch = tempfile::tempdir().expect("scratch");
    let mut editor = support::open(support::game(), &scratch);
    let before = files(&mut editor, &scratch);
    let mut window = Window::new(1400.0);
    editor.open_page(EditorPage::for_row(AreaDef::TABLE, &area()));
    window.frame(&mut editor, Vec::new());
    height_import::begin(&mut editor, &area(), Ok(read(ramp(65, 33))), None);
    let drawn = stands_at(&mut editor, &mut window, Pos::new(31.5, 8.0), 50.0);
    assert!(
        !drawn.any(|text| text == "Drag it on the stage"),
        "it fills the area: {drawn:?}"
    );
    let asked = editor.views.area.viewports.asked().last().expect("asked");
    assert_eq!(asked.picture.area.size, Size::new(32.0, 16.0));
    assert_eq!(files(&mut editor, &scratch), before, "nothing is written");
}

/// Draws the window until the ground on its stage is `height` high at `at`.
fn stands_at(editor: &mut Editor, window: &mut Window, at: Pos<Meters>, height: f64) -> Drawn {
    let awaited = format!("ground {height} m high at {at:?}");
    support::come(&editor.work.clone(), &awaited, || {
        let drawn = window.frame(editor, Vec::new());
        let asked = editor.views.area.viewports.asked().last()?;
        let found = asked
            .picture
            .area
            .heights
            .whole(testkit::off())
            .height_at(at)
            .0;
        ((found - height).abs() < 0.05).then_some(drawn)
    })
}

/// Every file of the game as it lies on disk.
fn files(
    editor: &mut Editor,
    scratch: &tempfile::TempDir,
) -> std::collections::BTreeMap<std::path::PathBuf, Vec<u8>> {
    support::written(editor);
    support::bytes_under(&scratch.path().join("game"))
}

fn terrain(editor: &Editor) -> AreaDef {
    editor
        .read::<AreaDef>(&area())
        .expect("the area is in the project")
        .expect("the area reads")
        .as_ref()
        .clone()
}

/// Lays `picture` in the area at `bundle` and writes it.
fn import(
    editor: &mut Editor,
    bundle: &str,
    picture: &HeightPicture,
    settings: &HeightSettings,
) -> Result<(), String> {
    let read = editor.read_so_far::<AreaDef>(bundle).expect("an area");
    let laid = wait_for(|off| LaidHeights::of(&read, picture, settings, off))?;
    heights::import(editor, bundle, laid)
}

fn said(editor: &Editor, picture: &HeightPicture, settings: &HeightSettings) -> Vec<String> {
    wait_for(|off| review(editor, &area(), picture, settings, off))
        .expect("an area")
        .notes
        .iter()
        .map(HeightNote::says)
        .collect()
}

/// A 16-bit picture running evenly from black in the west to white in the east.
fn ramp(width: u32, height: u32) -> ImageBuffer<Luma<u16>, Vec<u16>> {
    ImageBuffer::from_fn(width, height, |x, _| {
        Luma([(x * u32::from(u16::MAX) / (width - 1)) as u16])
    })
}

fn read(picture: impl Into<DynamicImage>) -> HeightPicture {
    HeightPicture::read(Path::new("land.png"), &png(picture)).expect("a heightmap")
}

fn png(picture: impl Into<DynamicImage>) -> Vec<u8> {
    let mut bytes = Cursor::new(Vec::new());
    picture
        .into()
        .write_to(&mut bytes, ImageFormat::Png)
        .expect("a png writes to memory");
    bytes.into_inner()
}
