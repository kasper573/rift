use engine::core::content::{Content, fields_file};
use engine::core::math::{Rgb, Rng};
use engine::systems::actor::appearance::BodySize;
use engine::systems::actor::look::{
    self, Framing, LookChoice, LookOption, LookRefusal, Picked, offered_for,
};
use engine::systems::actor::skeleton::{Colours, LookOptionKey, TintName};
use engine::systems::actor::{Appearance, ModelDef, ModelId, ModelPartDef};
use serde_json::{Value, json};
use testkit::{Declared, Game, path, png, rig, rig_clips, skin_glb};

use crate::support::game;

const PALE: Rgb = Rgb([250, 220, 200]);
const DARK: Rgb = Rgb([90, 60, 40]);
const RED: Rgb = Rgb([200, 30, 30]);

#[test]
fn an_options_choices_follow_from_the_skeletons_models_parts_and_swatches() {
    struct Case {
        case: &'static str,
        option: &'static str,
        body: &'static str,
        choices: &'static [&'static str],
    }
    let cases = [
        Case {
            case: "a body is one of the skeleton's models",
            option: "body",
            body: "man",
            choices: &["model man", "model woman"],
        },
        Case {
            case: "hair: plain, then every part over the hair that draws on the body",
            option: "hair",
            body: "man",
            choices: &["plain", "part bun", "part long_hair", "part short_hair"],
        },
        Case {
            case: "a part with no mesh for the body's build is no choice",
            option: "hair",
            body: "woman",
            choices: &["plain", "part bun", "part long_hair"],
        },
        Case {
            case: "a part of several meshes over several regions is one choice",
            option: "arms",
            body: "woman",
            choices: &["plain", "part sleeves"],
        },
        Case {
            case: "a colour is one of the tint's swatches",
            option: "skin",
            body: "man",
            choices: &["swatch Pale", "swatch Dark"],
        },
    ];
    let content = looks().load();
    for case in cases {
        let look = Appearance::of(model(&content, case.body));
        let option = option(&content, &look, case.option);
        let choices: Vec<String> = look::choices(&content, &option, &look)
            .iter()
            .map(|choice| named(&content, choice))
            .collect();
        assert_eq!(choices, case.choices, "{}", case.case);
    }
}

#[test]
fn a_look_reads_back_into_choices_and_a_hand_made_one_as_custom() {
    struct Case {
        case: &'static str,
        parts: &'static [&'static str],
        colours: &'static [(&'static str, Rgb)],
        option: &'static str,
        picked: Picked,
    }
    let cases = [
        Case {
            case: "no part over the option's regions is the plain choice",
            parts: &[],
            colours: &[],
            option: "hair",
            picked: Picked::Choice(0),
        },
        Case {
            case: "a part that is a choice",
            parts: &["short_hair"],
            colours: &[],
            option: "hair",
            picked: Picked::Choice(3),
        },
        Case {
            case: "two parts over one option match no choice",
            parts: &["long_hair", "bun"],
            colours: &[],
            option: "hair",
            picked: Picked::Custom,
        },
        Case {
            case: "a colour that is a swatch",
            parts: &[],
            colours: &[("skin", DARK)],
            option: "skin",
            picked: Picked::Choice(1),
        },
        Case {
            case: "a colour off the swatches",
            parts: &[],
            colours: &[("skin", RED)],
            option: "skin",
            picked: Picked::Custom,
        },
        Case {
            case: "no colour of its own reads the model's",
            parts: &[],
            colours: &[],
            option: "skin",
            picked: Picked::Choice(0),
        },
    ];
    let content = looks().load();
    for case in cases {
        let look = dressed_in(&content, "man", case.parts, case.colours);
        let option = option(&content, &look, case.option);
        assert_eq!(
            look::picked(&content, &option, &look),
            case.picked,
            "{}",
            case.case
        );
    }
}

#[test]
fn a_new_body_sends_back_only_what_it_has_no_mesh_for() {
    let content = looks().load();
    let look = dressed_in(&content, "man", &["short_hair", "beard", "sleeves"], &[]);
    let (changed, went_back) = look::with_body(&content, &look, model(&content, "woman"));
    assert_eq!(changed.model, model(&content, "woman"));
    assert_eq!(
        went_back,
        [LookOptionKey::new("hair"), LookOptionKey::new("beard")],
        "the hair and the beard have no mesh for the new build"
    );
    assert_eq!(
        part_names(&content, &changed),
        ["sleeves"],
        "the sleeves draw on both"
    );
}

#[test]
fn an_option_frames_the_face_when_it_changes_only_what_a_portrait_shows() {
    let content = looks().load();
    let look = Appearance::of(model(&content, "man"));
    let skeleton = look.model.get(&content).skeleton;
    for (key, framing) in [
        ("hair", Framing::Face),
        ("beard", Framing::Face),
        ("skin", Framing::Face),
        ("body", Framing::Body),
        ("arms", Framing::Body),
        ("cloth", Framing::Body),
        ("size", Framing::Body),
    ] {
        let option = option(&content, &look, key);
        assert_eq!(look::framing(&content, skeleton, &option), framing, "{key}");
    }
}

#[test]
fn a_players_look_holds_only_what_the_options_offer() {
    struct Case {
        case: &'static str,
        parts: &'static [&'static str],
        colours: &'static [(&'static str, Rgb)],
        size: f32,
        refused: Option<Option<&'static str>>,
    }
    let cases = [
        Case {
            case: "choices of every option",
            parts: &["long_hair", "beard", "sleeves"],
            colours: &[("skin", DARK), ("cloth", RED)],
            size: 1.05,
            refused: None,
        },
        Case {
            case: "two parts over one option",
            parts: &["long_hair", "bun"],
            colours: &[],
            size: 1.0,
            refused: Some(Some("hair")),
        },
        Case {
            case: "a colour off the swatches",
            parts: &[],
            colours: &[("skin", RED)],
            size: 1.0,
            refused: Some(Some("skin")),
        },
        Case {
            case: "a size beyond the range",
            parts: &[],
            colours: &[],
            size: 3.0,
            refused: Some(Some("size")),
        },
        Case {
            case: "a part no option offers",
            parts: &["cloak"],
            colours: &[],
            size: 1.0,
            refused: Some(None),
        },
        Case {
            case: "a tint no option paints",
            parts: &[],
            colours: &[("metal", RED)],
            size: 1.0,
            refused: Some(None),
        },
    ];
    let content = looks().load();
    for case in cases {
        let look = Appearance {
            size: BodySize(case.size),
            ..dressed_in(&content, "man", case.parts, case.colours)
        };
        let refused = case.refused.map(|option| LookRefusal {
            option: option.map(LookOptionKey::new),
        });
        assert_eq!(look::check(&content, &look).err(), refused, "{}", case.case);
    }
}

#[test]
fn randomizing_changes_no_locked_option_and_makes_a_look_a_player_may_hold() {
    let content = looks().load();
    let look = dressed_in(&content, "man", &["short_hair"], &[("skin", DARK)]);
    let locked = [LookOptionKey::new("hair"), LookOptionKey::new("skin")];
    let mut rng = Rng::from_entropy();
    for _ in 0..32 {
        let drawn = look::randomized(&content, &look, &locked, &mut rng);
        assert_eq!(look::check(&content, &drawn), Ok(()), "{drawn:?}");
        for key in ["hair", "skin"] {
            let option = option(&content, &drawn, key);
            let before = look::picked(&content, &option, &look);
            let after = look::picked(&content, &option, &drawn);
            let kept = before == after || drawn.model != look.model;
            assert!(kept, "{key} is locked");
        }
        assert_eq!(drawn.colours.0.get(&TintName::new("skin")), Some(&DARK));
    }
}

#[test]
fn a_change_opening_some_options_may_change_only_those() {
    let content = looks().load();
    let before = dressed_in(&content, "man", &["short_hair"], &[]);
    let hair_only = [LookOptionKey::new("hair")];
    let new_hair = dressed_in(&content, "man", &["long_hair"], &[]);
    let new_skin = dressed_in(&content, "man", &["short_hair"], &[("skin", DARK)]);
    assert_eq!(
        look::changes_only(&content, &before, &new_hair, &hair_only),
        Ok(())
    );
    assert_eq!(
        look::changes_only(&content, &before, &new_skin, &hair_only),
        Err(LookRefusal {
            option: Some(LookOptionKey::new("skin"))
        })
    );
    assert_eq!(
        look::changes_only(&content, &before, &new_skin, &[]),
        Ok(()),
        "opening none opens every option"
    );
}

#[test]
fn a_skeletons_look_options_must_not_contradict_each_other() {
    struct Case {
        case: &'static str,
        options: Value,
        found: &'static str,
    }
    let cases = [
        Case {
            case: "two options with one key",
            options: json!([
                { "type": "parts", "key": "hair", "label": "Hair", "regions": ["hair"] },
                { "type": "parts", "key": "hair", "label": "Beard", "regions": ["beard"] },
            ]),
            found: "hair",
        },
        Case {
            case: "a region of two options",
            options: json!([
                { "type": "parts", "key": "hair", "label": "Hair", "regions": ["hair"] },
                { "type": "parts", "key": "top", "label": "Top", "regions": ["hair", "head"] },
            ]),
            found: "hair",
        },
        Case {
            case: "a tint with no swatches",
            options: json!([{ "type": "tint", "key": "metal", "label": "Metal", "tint": "metal" }]),
            found: "metal",
        },
        Case {
            case: "a size range that is empty",
            options: json!([{ "type": "size", "key": "size", "label": "Size", "least": 1.2, "most": 0.8 }]),
            found: "from 1.2 to 0.8",
        },
    ];
    for case in cases {
        let report = looks()
            .edit("skeleton", "frame", |frame| frame["look"] = case.options)
            .try_load()
            .err()
            .unwrap_or_else(|| panic!("{}: refused", case.case));
        let file = fields_file(&path("skeleton", "frame"));
        let found: Vec<&str> = report
            .errors
            .iter()
            .filter(|error| error.file == file)
            .map(|error| error.problem.found.as_str())
            .collect();
        assert!(
            found.iter().any(|found| found.contains(case.found)),
            "{}: {found:?}",
            case.case
        );
    }
}

/// A skeleton cut for two builds with look options over its hair, beard, arms, skin, cloth, body
/// and size, a man and a woman of it, and parts: two hairs (the short one cut for men alone), a
/// bun, a beard for men, sleeves of two meshes over both arms, and a cloak no option offers.
fn looks() -> Game {
    let mesh = || skin_glb(&rig(), &[]);
    let frame = path("skeleton", "frame");
    let game = game().skeleton_of(
        "frame",
        &rig_clips(),
        json!({
            "builds": ["male", "female"],
            "regions": ["head", "hair", "beard", "arm_left", "arm_right", "torso", "back"],
            "portrait": ["head", "hair", "beard"],
            "tints": [
                { "name": "skin", "label": "Skin", "colour": PALE.0, "swatches": [
                    { "label": "Pale", "colour": PALE.0 },
                    { "label": "Dark", "colour": DARK.0 },
                ] },
                { "name": "cloth", "colour": [120, 120, 120], "swatches": [
                    { "label": "Red", "colour": RED.0 },
                ] },
                { "name": "metal", "colour": [140, 150, 150] },
            ],
            "look": [
                { "type": "parts", "key": "hair", "label": "Hair", "regions": ["hair"] },
                { "type": "parts", "key": "beard", "label": "Beard", "regions": ["beard"] },
                { "type": "tint", "key": "skin", "label": "Skin", "tint": "skin" },
                { "type": "model", "key": "body", "label": "Body" },
                { "type": "parts", "key": "arms", "label": "Arms", "regions": ["arm_left", "arm_right"] },
                { "type": "tint", "key": "cloth", "label": "Cloth", "tint": "cloth" },
                { "type": "size", "key": "size", "label": "Size", "least": 0.9, "most": 1.1 },
            ],
        }),
    );
    let parts: [(&str, &[&str], Value, Option<&str>); 8] = [
        ("head", &["mesh"], json!(["head"]), Some("skin")),
        ("tunic", &["mesh"], json!(["torso"]), Some("cloth")),
        ("long_hair", &["mesh"], json!(["hair"]), None),
        ("short_hair", &["male"], json!(["hair"]), None),
        ("bun", &["mesh"], json!(["hair"]), None),
        ("beard", &["male"], json!(["beard"]), None),
        (
            "sleeves",
            &["left", "right"],
            json!(["arm_left", "arm_right"]),
            None,
        ),
        ("cloak", &["mesh"], json!(["back"]), None),
    ];
    let game = parts
        .into_iter()
        .fold(game, |game, (name, meshes, covers, paints)| {
            let file = |mesh: &str| format!("parts/{name}/{mesh}.glb");
            let mut fields = json!({ "skeleton": frame, "covers": covers });
            match meshes {
                ["male"] => fields["builds"] = json!({ "male": [file("male")] }),
                meshes => {
                    fields["meshes"] =
                        json!(meshes.iter().map(|mesh| file(mesh)).collect::<Vec<_>>())
                }
            }
            if let Some(tint) = paints {
                fields["material"] = json!(path("material", tint));
            }
            meshes
                .iter()
                .fold(game.row("model_part", name, fields), |game, each| {
                    game.asset(&file(each), mesh())
                })
        });
    let game = ["skin", "cloth"].into_iter().fold(game, |game, tint| {
        game.row(
            "material",
            tint,
            json!({
                "skeleton": frame,
                "base": "materials/base.png",
                "masks": [{ "image": "materials/paint.png", "r": tint }],
            }),
        )
    });
    let body = |build: &str| {
        json!({
            "skeleton": frame,
            "build": build,
            "hitbox": { "radius": 0.5, "height": 1.8 },
            "parts": [path("model_part", "head"), path("model_part", "tunic")],
            "colours": { "skin": PALE.0 },
        })
    };
    game.asset("materials/base.png", png(4, 4))
        .asset("materials/paint.png", png(4, 4))
        .row("model", "man", body("male"))
        .row("model", "woman", body("female"))
}

fn model(content: &Content, name: &str) -> ModelId {
    content.declared::<ModelDef>(name).expect("declared")
}

fn option(content: &Content, look: &Appearance, key: &str) -> LookOption {
    offered_for(content, look)
        .into_iter()
        .find(|option| option.key().as_str() == key)
        .unwrap_or_else(|| panic!("no option {key}"))
}

fn dressed_in(
    content: &Content,
    body: &str,
    parts: &[&str],
    colours: &[(&str, Rgb)],
) -> Appearance {
    Appearance {
        parts: parts
            .iter()
            .map(|part| content.declared::<ModelPartDef>(part).expect("declared"))
            .collect(),
        colours: Colours(
            colours
                .iter()
                .map(|(tint, colour)| (TintName::new(*tint), *colour))
                .collect(),
        ),
        ..Appearance::of(model(content, body))
    }
}

fn part_names<'c>(content: &'c Content, look: &Appearance) -> Vec<&'c str> {
    look.parts.iter().map(|part| part.name(content)).collect()
}

fn named(content: &Content, choice: &LookChoice) -> String {
    match choice {
        LookChoice::Model(model) => format!("model {}", model.name(content)),
        LookChoice::Plain => "plain".to_owned(),
        LookChoice::Part(part) => format!("part {}", part.name(content)),
        LookChoice::Swatch(swatch) => format!("swatch {}", swatch.label),
    }
}
