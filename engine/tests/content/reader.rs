use std::collections::BTreeMap;
use std::sync::Arc;

use engine::core::audio::playback::SfxDef;
use engine::core::content::{CONFIG_FILE, FolderReader, RULES_FILE, SETTINGS_FILE, write};
use engine::systems::GameSettings;
use engine::systems::actor::BodyDef;
use engine::systems::area::{AreaDef, TerrainDef};
use serde_json::{Value, json};
use testkit::{Game, path};

use crate::support::game;

fn reader(game: &Game) -> FolderReader {
    FolderReader::new(game.registry(), Arc::new(game.folder()))
}

#[test]
fn a_file_reads_as_its_type_with_its_bundles_parts_and_each_path_it_names_as_an_id_or_not_at_all() {
    {
        let game = game().body("hero", 1.0);
        let reader = reader(&game);
        let hero = reader
            .read::<BodyDef>(&path("body", "hero"))
            .expect("reads");

        let model = hero.model.own.as_ref().expect("the model beside it");
        assert_eq!(model.as_str(), "hero.body.glb");
    }
    {
        let step = path("sound", "step");
        let game = sand(game(), &step);
        let reader = reader(&game);
        let sand = reader
            .read::<TerrainDef>(&path("terrain", "sand"))
            .expect("reads");

        assert_eq!(reader.path_of(sand.footstep), Some(step.as_str()));
        assert_eq!(reader.id_of::<SfxDef>(&step), Some(sand.footstep));
    }
    {
        let game = sand(game(), "nowhere/gone.sound");
        let errors = reader(&game)
            .read::<TerrainDef>(&path("terrain", "sand"))
            .expect_err("refused");
        assert!(
            errors
                .iter()
                .any(|error| error.problem.rule == "missing file"),
            "{errors:?}"
        );
    }
    {
        let game = game().sfx("hit");
        assert!(
            reader(&game)
                .read::<BodyDef>(&path("sound", "hit"))
                .is_err()
        );
    }
}

/// A sand terrain stepping with the sound `step`: a file naming another by its path.
fn sand(game: Game, footstep: &str) -> Game {
    game.sfx("step").row(
        "terrain",
        "sand",
        json!({ "color": [200, 180, 120, 255], "footstep": footstep }),
    )
}

#[test]
fn a_file_read_in_another_scope_names_the_ids_of_its_paths() {
    let step = path("sound", "step");
    let held = sand(game(), &step);
    let other = reader(&sand(game().sfx("alarm"), &step));
    let sand: TerrainDef = reader(&held)
        .read_in(&path("terrain", "sand"), other.scope())
        .expect("reads");

    assert_eq!(other.path_of(sand.footstep), Some(step.as_str()));

    let without_it = reader(&game().sfx("miss"));
    assert!(
        reader(&held)
            .read_in::<TerrainDef>(&path("terrain", "sand"), without_it.scope())
            .is_err(),
        "a file the other scope does not hold does not read in it"
    );
}

#[test]
fn a_file_writes_back_exactly_as_writing_the_whole_game_does() {
    let game = || {
        game()
            .sfx("hit")
            .edit("sound", "hit", |hit| hit["volume"] = json!(0.5))
            .body("hero", 1.0)
    };
    let whole = tempfile::tempdir().expect("a folder");
    write(game().registry(), game().load(), whole.path()).expect("written");
    let game = game();
    let reader = reader(&game);
    let same_as_whole = |files: std::collections::BTreeMap<String, Vec<u8>>| {
        assert!(!files.is_empty());
        for (file, bytes) in files {
            let written = std::fs::read(whole.path().join(&file)).expect("written whole");
            assert_eq!(bytes, written, "{file}");
        }
    };

    let area = path("area", "start");
    let start = reader.read::<AreaDef>(&area).expect("reads");
    let files = reader.write(&area, &*start).expect("writes").files;
    assert!(files.contains_key(&format!("{area}/scene.json")));
    same_as_whole(files);
    let hero = path("body", "hero");
    let body = reader.read::<BodyDef>(&hero).expect("reads");
    same_as_whole(reader.write(&hero, &*body).expect("writes").files);
    let hit = path("sound", "hit");
    let sfx = reader.read::<SfxDef>(&hit).expect("reads");
    same_as_whole(reader.write(&hit, &*sfx).expect("writes").files);
    let settings: GameSettings = reader.settings().expect("reads");
    same_as_whole(reader.write_settings(&settings).expect("writes"));
}

fn renames(pairs: &[(&str, &str)]) -> BTreeMap<String, String> {
    pairs
        .iter()
        .map(|(from, to)| ((*from).to_owned(), (*to).to_owned()))
        .collect()
}

fn text(files: &BTreeMap<String, Vec<u8>>, file: &str) -> String {
    String::from_utf8(files[file].clone()).expect("text")
}

#[test]
fn a_rename_writes_the_new_path_wherever_a_file_or_the_settings_name_the_old_one_and_leaves_the_rest()
 {
    {
        let game = game();
        let area = path("area", "start");
        let turf = path("terrain", testkit::TURF);
        let meadow = path("terrain", "meadow");

        let config = reader(&game)
            .rewritten_fields(&area, &renames(&[(&turf, &meadow)]))
            .expect("rewritten");

        let config = String::from_utf8(config).expect("text");
        assert!(
            config.contains(&meadow) && !config.contains(&turf),
            "{config}"
        );
    }
    {
        let game = game().sfx("hit");
        let hit = path("sound", "hit");

        let reader = reader(&game);
        let sfx = reader.read::<SfxDef>(&hit).expect("reads");

        let written = reader
            .rewritten(&hit, &renames(&[("elsewhere.npc.json", "moved.npc.json")]))
            .expect("rewritten");

        assert_eq!(
            written.files,
            reader.write(&hit, &*sfx).expect("writes").files
        );
    }
    {
        let gone = "lost/step.sound";
        let step = path("sound", "step");
        let game = sand(game(), gone);
        let sand = path("terrain", "sand");
        assert!(reader(&game).read::<TerrainDef>(&sand).is_err());
        assert!(
            reader(&game).rewritten(&sand, &BTreeMap::new()).is_err(),
            "without the move it names, the file is not rewritten"
        );

        let written = reader(&game)
            .rewritten(&sand, &renames(&[(gone, &step)]))
            .expect("rewritten");

        let fields = text(&written.files, &engine::core::content::fields_file(&sand));
        assert!(fields.contains(&format!("\"{step}\"")), "{fields}");
        assert!(!fields.contains(gone), "{fields}");
    }
    {
        let game = game();
        let start = path("area", "start");
        let harbour = path("area", "harbour");

        let written = reader(&game)
            .rewritten_settings(&renames(&[(&start, &harbour)]))
            .expect("rewritten");

        let settings = text(&written, engine::core::content::SETTINGS_FILE);
        assert!(settings.contains(&format!("\"{harbour}\"")), "{settings}");
        assert!(!settings.contains(&format!("\"{start}\"")), "{settings}");
    }
    {
        let (wolf, wyrm) = (path("npc", "wolf"), path("npc", "wyrm"));
        let dire = path("npc", "dire_wolf");
        let said = json!({ "based_on": wolf, "name": "Dire wolf", "stats": { "damage": 9.0 } });
        let game = game()
            .npc("wolf", 10.0, json!({}))
            .row("npc", "dire_wolf", said.clone());

        let written = reader(&game)
            .rewritten(&dire, &renames(&[(&wolf, &wyrm)]))
            .expect("rewritten");

        let mut expected = said;
        expected["based_on"] = json!(wyrm);
        let fields: Value = serde_json::from_slice(&written.files[&dire]).expect("json");
        assert_eq!(
            fields, expected,
            "what it is based on, and nothing taken from it"
        );
    }
    {
        let (body, corpse) = (path("body", "wolf"), path("body", "corpse"));
        let unnamed = json!({ "look": { "body": body } });
        let game = game().body("wolf", 1.0).row("npc", "wolf", unnamed);
        let wolf = path("npc", "wolf");

        let written = reader(&game)
            .rewritten(&wolf, &renames(&[(&body, &corpse)]))
            .expect("rewritten");

        let fields: Value = serde_json::from_slice(&written.files[&wolf]).expect("json");
        assert_eq!(
            fields,
            json!({ "look": { "body": corpse } }),
            "a file that still lacks a value follows too"
        );
    }
    {
        let game = game();
        let (day, dusk) = (path("weather", "start"), path("weather", "dusk"));
        let file = "starter/default.area.json";

        let written = reader(&game).rewritten_whole(file, &renames(&[(&day, &dusk)]));

        let fields = text(&written, file);
        assert!(fields.contains(&dusk) && !fields.contains(&day), "{fields}");
    }
}

/// Whatever comes to a folder or goes from it, a reader that follows it from the one before reads it
/// as one made anew does: the same files under the same names, with the same said to be wrong. What was
/// there goes on by the id it had.
#[test]
fn a_reader_that_follows_what_comes_and_goes_reads_the_folder_as_one_made_anew() {
    let game = sand(
        game().memory("met", "never").npc("wolf", 8.0, json!({})),
        &path("sound", "step"),
    )
    .npc("cub", 8.0, json!({ "based_on": path("npc", "wolf") }));
    let start = game.folder();
    let area = path("area", "start");
    let wolf = path("npc", "wolf");
    let held = |wanted: &dyn Fn(&str) -> bool| {
        let file = start.files.keys().find(|file| wanted(file));
        file.expect("a file of the game").clone()
    };
    let part = held(&|file| file.starts_with(&format!("{area}/")) && !file.ends_with(".json"));
    let clip = held(&|file| file.starts_with(&path("sound", "step")));
    let memories = held(&|file| file.ends_with(".memory_list.json"));
    let default = held(&|file| file.starts_with("starter/default."));
    let whole_area: Vec<String> = (start.files.keys())
        .filter(|file| file.starts_with(&format!("{area}/")))
        .cloned()
        .collect();
    let gone = |files: &[&str]| {
        files
            .iter()
            .map(|file| ((*file).to_owned(), None))
            .collect()
    };
    let made = |to: &str, from: &str| (to.to_owned(), Some(from.to_owned()));
    let moved = |from: &str, to: &str| vec![(from.to_owned(), None), made(to, &wolf)];
    let there = |files: &[String]| files.iter().map(|file| made(file, file)).collect();
    type Step = Vec<(String, Option<String>)>;
    let steps: Vec<(&str, Step)> = vec![
        (
            "a part no area has comes",
            vec![made(&format!("{area}/stray.bin"), &clip)],
        ),
        (
            "another so named but for case",
            vec![made(&format!("{area}/Stray.bin"), &clip)],
        ),
        (
            "they go",
            gone(&[&format!("{area}/stray.bin"), &format!("{area}/Stray.bin")]),
        ),
        ("a part goes", gone(&[&part])),
        ("it comes back", vec![made(&part, &part)]),
        (
            "a file goes to another folder",
            moved(&wolf, &format!("wilds/{wolf}")),
        ),
        ("it comes back", moved(&format!("wilds/{wolf}"), &wolf)),
        ("one is made", vec![made(&path("npc", "fox"), &wolf)]),
        (
            "one so named but for case",
            vec![made("Fox.npc.json", &wolf)],
        ),
        ("both go", gone(&[&path("npc", "fox"), "Fox.npc.json"])),
        ("a clip goes", gone(&[&clip])),
        (
            "it comes back beside another",
            vec![
                made(&clip, &clip),
                made(&format!("{}.wav", path("sound", "step")), &clip),
            ],
        ),
        (
            "one of a kind there is none of",
            vec![made("fox.beast.json", &wolf)],
        ),
        ("one is hidden", vec![made(".kept/fox.npc.json", &wolf)]),
        (
            "a folder so named but for case",
            vec![
                made("Sounds/howl.ogg", &clip),
                made("sounds/howl.ogg", &clip),
            ],
        ),
        (
            "a folder badly named",
            vec![made(&format!("Bad Name.area/{CONFIG_FILE}"), &wolf)],
        ),
        (
            "they go",
            gone(&[
                "fox.beast.json",
                ".kept/fox.npc.json",
                "Sounds/howl.ogg",
                &format!("Bad Name.area/{CONFIG_FILE}"),
            ]),
        ),
        ("a list goes", gone(&[&memories])),
        (
            "it comes back elsewhere",
            vec![made(&format!("deep/{memories}"), &memories)],
        ),
        ("a default goes", gone(&[&default])),
        (
            "the area goes",
            whole_area.iter().map(|file| (file.clone(), None)).collect(),
        ),
        (
            "the settings and the rules go",
            gone(&[SETTINGS_FILE, RULES_FILE]),
        ),
        (
            "all come back",
            there(&start.files.keys().cloned().collect::<Vec<_>>()),
        ),
    ];
    let mut folder = game.folder();
    let mut follows = reader(&game);
    for (what, step) in steps {
        let changed: Vec<String> = step.iter().map(|(file, _)| file.clone()).collect();
        for (file, from) in step {
            match from {
                Some(from) => folder.files.insert(file, start.files[&from].clone()),
                None => folder.files.remove(&file),
            };
        }
        let there = Arc::new(folder.clone());
        let before = follows;
        follows = before.reading(there.clone(), &changed);
        let anew = FolderReader::new(game.registry(), there);

        let files: Vec<String> = folder.files.keys().chain(&changed).cloned().collect();
        let wrong = |reader: &FolderReader| {
            let errors = reader.check(&files).errors;
            let mut errors: Vec<String> = errors.iter().map(|error| format!("{error:?}")).collect();
            errors.sort();
            errors
        };
        assert_eq!(wrong(&follows), wrong(&anew), "{what}");
        for table in game.registry().table_names() {
            let named = |reader: &FolderReader| reader.scope().files_named(table).cloned();
            let names = [&follows, &anew, &before].map(named);
            let [Some(names), Some(fresh), Some(had)] = names else {
                panic!("{what}: every type is there");
            };
            assert_eq!(names.paths(), fresh.paths(), "{what}");
            assert_eq!(names.identities(), fresh.identities(), "{what}");
            for path in names.paths().iter() {
                assert_eq!(names.base_of(path), fresh.base_of(path), "{what}: {path}");
                if let Some(id) = had.id_at(path) {
                    assert_eq!(names.id_at(path), Some(id), "{what}: {path}");
                }
            }
        }
    }
}
