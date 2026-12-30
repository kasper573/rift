use bevy::math::{Quat, Vec3};
use engine::core::content::LoadWarnings;
use engine::core::content::gltf::{externalize, inspect};
use serde_json::json;
use testkit::{
    Game, glb, glb_naming_image, glb_with_image_inside, path, png, rig, skin_glb, skin_glb_resting,
    wav, wav_over_full,
};

/// The rule and file of every error the game is refused for.
fn refusals(game: Game) -> Vec<(&'static str, String)> {
    let report = game.try_load().err().expect("refused");
    report
        .errors
        .iter()
        .map(|error| (error.problem.rule, error.file.clone()))
        .collect()
}

fn damaged(mut bytes: Vec<u8>, from_end: usize) -> Vec<u8> {
    let at = bytes.len() - from_end;
    for byte in &mut bytes[at..at + 16] {
        *byte ^= 0xff;
    }
    bytes
}

#[test]
fn a_models_images_are_png_files_beside_it_that_the_game_holds_never_kept_inside() {
    let model = format!("{}.glb", path("prop", "oak"));
    let oak = || Game::new().prop("oak", json!([]));
    let with_model = |game: Game, glb: Vec<u8>| game.part("prop", "oak", ".glb", glb);
    let bark = png(2, 2);

    let inside = with_model(oak(), glb_with_image_inside("Oak Bark", &bark));
    assert_eq!(refusals(inside), [("embedded image", model.clone())]);

    let naming = with_model(oak(), glb_naming_image("textures/oak-bark.png"));
    assert_eq!(refusals(naming), [("missing image", model.clone())]);
    let held = || {
        with_model(oak(), glb_naming_image("textures/oak-bark.png"))
            .file("textures/oak-bark.png", bark.clone())
    };
    held().load();
    let lost = with_model(oak(), glb_naming_image("textures/oak-bark.png"))
        .try_load_after(&held())
        .err()
        .expect("refused");
    let lost: Vec<(&str, String)> = lost
        .errors
        .iter()
        .map(|error| (error.problem.rule, error.file.clone()))
        .collect();
    assert_eq!(
        lost,
        [("missing image", model.clone())],
        "a model loaded again as it was misses the image taken from beside it"
    );

    let taken = externalize(&glb_with_image_inside("Oak Bark", &bark), "textures")
        .expect("the image comes out");
    assert_eq!(
        taken.images,
        [("textures/oak-bark.png".to_owned(), bark)],
        "the image comes out as a PNG named after it"
    );
    let mut externalized = with_model(oak(), taken.glb);
    for (part, bytes) in taken.images {
        externalized = externalized.file(&part, bytes);
    }
    externalized.load();
}

#[test]
fn a_clip_louder_than_full_is_warned_of_by_every_load_that_holds_it() {
    let boomed = || Game::new().clip("boom", wav_over_full());
    let clip = format!("{}.wav", path("sound", "boom"));
    let first = boomed().load();
    let again = boomed()
        .try_load_after(&boomed())
        .unwrap_or_else(|report| panic!("{report}"));
    for (case, content) in [("checked whole", first), ("as it was checked", again)] {
        let warned: Vec<(&str, &str)> = content
            .built::<LoadWarnings>()
            .0
            .iter()
            .map(|warning| (warning.problem.rule, warning.file.as_str()))
            .collect();
        assert_eq!(warned, [("too loud", clip.as_str())], "{case}");
    }
}

#[test]
fn an_image_a_model_or_a_sound_that_cannot_be_read_whole_is_refused() {
    {
        let mut cut = png(32, 32);
        cut.truncate(cut.len() - 20);
        let game = Game::new()
            .item("cap", json!({ "category": "material" }))
            .item("orc", json!({ "category": "material" }))
            .file("icons/orc.png", damaged(png(32, 32), 30))
            .file("icons/cap.png", cut);
        assert_eq!(
            refusals(game),
            [
                ("unreadable image", "icons/cap.png".to_owned()),
                ("unreadable image", "icons/orc.png".to_owned()),
            ]
        );
    }
    {
        let mut cut = glb(&[]);
        cut.truncate(cut.len() - 20);
        let game = Game::new().body("orc", 1.0).file("orc.body.glb", cut);
        assert_eq!(
            refusals(game),
            [("unreadable model", "orc.body.glb".to_owned())]
        );
    }
    {
        let hit = format!("{}.wav", path("sound", "hit"));
        let hum = format!("{}.wav", path("sound", "hum"));
        let mut cut = wav();
        cut.truncate(cut.len() - 10);
        let mut garbled = wav();
        garbled[20] = 0x77;
        let game = Game::new().file(&hit, cut).file(&hum, garbled);
        assert_eq!(
            refusals(game),
            [("unreadable sound", hit), ("unreadable sound", hum)],
            "though nothing names either"
        );
    }
    {
        let hit = path("sound", "hit");
        let twice = Game::new().sfx("hit").file(&format!("{hit}.flac"), wav());
        let report = twice.try_load().err().expect("refused").to_string();
        assert!(
            report.contains("hit.sound.flac and hit.sound.wav"),
            "{report}"
        );

        let alone = Game::new().file(&format!("{hit}.json"), "{ \"volume\": 0.5 }");
        assert_eq!(refusals(alone), [("missing file", format!("{hit}.json"))]);

        let other = Game::new().file(&format!("{hit}.ogg"), wav());
        let report = other.try_load().err().expect("refused").to_string();
        assert!(report.contains("a sound is a FLAC or a WAV"), "{report}");
    }
}

/// Audio programs write more into a WAV than its samples, and samples of more kinds than one.
#[test]
fn a_clip_saved_by_an_audio_program_plays() {
    const PCM: u16 = 1;
    const FLOAT: u16 = 3;
    const EXTENSIBLE: u16 = 0xfffe;
    let chunk = |name: &[u8; 4], held: &[u8]| {
        let mut chunk = name.to_vec();
        chunk.extend((held.len() as u32).to_le_bytes());
        chunk.extend(held);
        if held.len() % 2 == 1 {
            chunk.push(0);
        }
        chunk
    };
    let format = |tag: u16, channels: u16, bits: u16| {
        let frame = channels * bits / 8;
        let mut format = Vec::new();
        format.extend(tag.to_le_bytes());
        format.extend(channels.to_le_bytes());
        format.extend(48_000u32.to_le_bytes());
        format.extend((48_000 * u32::from(frame)).to_le_bytes());
        format.extend(frame.to_le_bytes());
        format.extend(bits.to_le_bytes());
        if tag == EXTENSIBLE {
            let speakers: u32 = if channels == 2 { 3 } else { 4 };
            format.extend(22u16.to_le_bytes());
            format.extend(bits.to_le_bytes());
            format.extend(speakers.to_le_bytes());
            format.extend(PCM.to_le_bytes());
            format.extend([0, 0, 0, 0, 0x10, 0, 0x80, 0, 0, 0xaa, 0, 0x38, 0x9b, 0x71]);
        }
        format
    };
    let saved = |format: &[u8], before: &[Vec<u8>], after: &[Vec<u8>]| {
        let frame = usize::from(u16::from_le_bytes([format[12], format[13]]));
        let mut held = b"WAVE".to_vec();
        held.extend(before.concat());
        held.extend(chunk(b"fmt ", format));
        held.extend(chunk(b"data", &vec![0; 480 * frame]));
        held.extend(after.concat());
        chunk(b"RIFF", &held)
    };
    let note = chunk(b"LIST", b"INFOISFT\x06\0\0\0a tool\0");
    let cases = [
        (
            "sixteen bits and a note at the end",
            saved(&format(PCM, 1, 16), &[], std::slice::from_ref(&note)),
        ),
        ("floats", saved(&format(FLOAT, 2, 32), &[], &[note])),
        (
            "a broadcast's header before twenty-four bits",
            saved(
                &format(EXTENSIBLE, 2, 24),
                &[chunk(b"bext", &[0; 602]), chunk(b"JUNK", &[0; 27])],
                &[],
            ),
        ),
    ];
    for (case, clip) in cases {
        let game = Game::new().file(&format!("{}.wav", path("sound", "hit")), clip);
        if let Err(report) = game.try_load() {
            panic!("{case}: {report}");
        }
    }
}

/// A skin is drawn where its joints rest, however its points lie in the file: one made lying down
/// whose joints stand it up is as tall as it stands.
#[test]
fn a_skins_box_is_where_its_joints_rest() {
    let made_on = rig();
    let bounds = |glb: &[u8]| inspect(glb).expect("a model").bounds;
    let lying = bounds(&skin_glb(&made_on, &[]));

    let mut stood = rig();
    let turn = Quat::from_rotation_x(std::f32::consts::FRAC_PI_2);
    let up = Vec3::new(0.0, 3.0, 0.0);
    stood.nodes[0].rest.rotation = turn;
    stood.nodes[0].rest.translation = up;
    let standing = bounds(&skin_glb_resting(&made_on, &stood));

    let corners = [lying.min, lying.max].map(|corner| turn * corner + up);
    let (low, high) = (corners[0].min(corners[1]), corners[0].max(corners[1]));
    assert!(
        standing.min.abs_diff_eq(low, 1e-4) && standing.max.abs_diff_eq(high, 1e-4),
        "{standing:?} is {lying:?} stood up"
    );
}
