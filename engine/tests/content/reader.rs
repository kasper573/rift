use std::collections::BTreeMap;
use std::sync::Arc;

use engine::core::audio::playback::SfxDef;
use engine::core::content::{FolderReader, write};
use engine::systems::GameSettings;
use engine::systems::actor::{ModelDef, ModelPartDef};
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
        let game = game().model("hero", 1.0, json!([]));
        let reader = reader(&game);
        let part: ModelPartDef = reader.read(&path("model_part", "hero")).expect("reads");

        assert_eq!(
            part.meshes
                .first()
                .expect("a mesh for every build")
                .as_str(),
            testkit::part_file("hero")
        );
    }
    {
        let step = path("sound", "step");
        let game = sand(game(), &step);
        let reader = reader(&game);
        let sand: TerrainDef = reader.read(&path("terrain", "sand")).expect("reads");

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
                .read::<ModelDef>(&path("sound", "hit"))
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
            .model("hero", 1.0, json!([]))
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
    let start: AreaDef = reader.read(&area).expect("reads");
    let files = reader.write(&area, &start).expect("writes").files;
    assert!(files.contains_key(&format!("{area}/scene.json")));
    same_as_whole(files);
    let hero = path("model", "hero");
    let model: ModelDef = reader.read(&hero).expect("reads");
    same_as_whole(reader.write(&hero, &model).expect("writes").files);
    let hit = path("sound", "hit");
    let sfx: SfxDef = reader.read(&hit).expect("reads");
    same_as_whole(reader.write(&hit, &sfx).expect("writes").files);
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

        let written = reader(&game)
            .rewritten(&area, &renames(&[(&turf, &meadow)]))
            .expect("rewritten");

        let config = text(&written.files, &format!("{area}/config.json"));
        assert!(
            config.contains(&meadow) && !config.contains(&turf),
            "{config}"
        );
        assert!(written.removed.is_empty());
    }
    {
        let game = game().sfx("hit");
        let hit = path("sound", "hit");

        let reader = reader(&game);
        let sfx: SfxDef = reader.read(&hit).expect("reads");

        let written = reader
            .rewritten(&hit, &renames(&[("elsewhere.npc.json", "moved.npc.json")]))
            .expect("rewritten");

        assert_eq!(
            written.files,
            reader.write(&hit, &sfx).expect("writes").files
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
            .npc("wolf", 10.0, json!([]))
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
        let (body, corpse) = (path("model", "wolf"), path("model", "corpse"));
        let unnamed = json!({ "appearance": { "model": body } });
        let game = game()
            .model("wolf", 1.0, json!([]))
            .row("npc", "wolf", unnamed);
        let wolf = path("npc", "wolf");

        let written = reader(&game)
            .rewritten(&wolf, &renames(&[(&body, &corpse)]))
            .expect("rewritten");

        let fields: Value = serde_json::from_slice(&written.files[&wolf]).expect("json");
        assert_eq!(
            fields,
            json!({ "appearance": { "model": corpse } }),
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

#[test]
fn a_reader_relisted_after_a_bundle_gains_or_loses_parts_reads_the_folder_as_one_made_anew() {
    let game = game();
    let area = path("area", "start");
    let before = reader(&game);
    let folder = game.folder();
    let part = folder
        .files
        .keys()
        .find(|file| file.starts_with(&format!("{area}/")) && !file.ends_with(".json"))
        .expect("a ground part")
        .clone();
    let errors = |reader: &FolderReader, folder: &engine::core::content::MemoryFolder| {
        let files: Vec<String> = folder.files.keys().cloned().collect();
        let mut errors: Vec<String> = reader
            .check(&files)
            .errors
            .iter()
            .map(|error| format!("{error:?}"))
            .collect();
        errors.sort();
        errors
    };
    let stray = |name: &str| format!("{area}/{name}");
    for (gained, lost) in [
        (vec![stray("stray.bin")], None),
        (vec![], Some(part.clone())),
        (
            vec![stray("stray.bin"), stray("Stray.bin")],
            Some(part.clone()),
        ),
    ] {
        let strays = !gained.is_empty();
        let mut after = game.folder();
        let mut changed = gained.clone();
        for file in gained {
            after.files.insert(file, Arc::from(&b"stray"[..]));
        }
        if let Some(lost) = lost {
            after.files.remove(&lost);
            changed.push(lost);
        }
        let after = Arc::new(after);
        let relisted = before
            .relisting(after.clone(), &changed)
            .expect("only the bundle's parts changed");
        let anew = FolderReader::new(game.registry(), after.clone());

        let found = errors(&anew, &after);
        assert_eq!(strays, !found.is_empty(), "{found:?}");
        assert_eq!(errors(&relisted, &after), found, "{changed:?}");
        assert_eq!(
            relisted.read::<AreaDef>(&area).is_ok(),
            anew.read::<AreaDef>(&area).is_ok(),
            "{changed:?}"
        );
    }
    let outside = game.folder();
    assert!(
        before
            .relisting(Arc::new(outside), &[path("sound", "new")])
            .is_none(),
        "a path outside every bundle lists the folder anew"
    );
}
