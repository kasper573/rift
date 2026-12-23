use bevy::math::Vec2;
use engine::core::content::{Content, fields_file};
use engine::core::math::{Rgb, Rng};
use engine::systems::actor::appearance::BodySize;
use engine::systems::actor::look::{
    self, LookChoice, LookFraming, LookOption, LookPicked, LookRefusal, offered_for,
};
use engine::systems::actor::model_editor::{LookPictures, ModelEditor, ModelEditorCx};
use engine::systems::actor::skeleton::{Colours, LookOptionKey, TintName};
use engine::systems::actor::{Appearance, ModelDef, ModelId, ModelPartDef};
use serde_json::{Value, json};
use testkit::{Declared, Game, path, pixels_png, png, rig, rig_clips, skin_glb, skin_glb_at};
use ui::egui;

use crate::support::game;

const SKIN_SPOT: Vec2 = Vec2::new(0.25, 0.5);
const CLOTH_SPOT: Vec2 = Vec2::new(0.75, 0.5);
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
        picked: LookPicked,
    }
    let cases = [
        Case {
            case: "no part over the option's regions is the plain choice",
            parts: &[],
            colours: &[],
            option: "hair",
            picked: LookPicked::Choice(0),
        },
        Case {
            case: "a part that is a choice",
            parts: &["short_hair"],
            colours: &[],
            option: "hair",
            picked: LookPicked::Choice(3),
        },
        Case {
            case: "two parts over one option match no choice",
            parts: &["long_hair", "bun"],
            colours: &[],
            option: "hair",
            picked: LookPicked::Custom,
        },
        Case {
            case: "a colour that is a swatch",
            parts: &[],
            colours: &[("skin", DARK)],
            option: "skin",
            picked: LookPicked::Choice(1),
        },
        Case {
            case: "a colour off the swatches",
            parts: &[],
            colours: &[("skin", RED)],
            option: "skin",
            picked: LookPicked::Custom,
        },
        Case {
            case: "no colour of its own reads the model's",
            parts: &[],
            colours: &[],
            option: "skin",
            picked: LookPicked::Choice(0),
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
    let plain = dressed_in(&content, "man", &[], &[]);
    let cloaked = dressed_in(&content, "man", &["cloak"], &[]);
    for (case, look, key, framing) in [
        ("parts over the hair", &plain, "hair", LookFraming::Face),
        ("parts over the beard", &plain, "beard", LookFraming::Face),
        (
            "a tint the look shows on the head alone",
            &plain,
            "skin",
            LookFraming::Face,
        ),
        (
            "a tint the shared material paints on the tunic alone",
            &plain,
            "cloth",
            LookFraming::Body,
        ),
        (
            "a tint the look also shows on a part off the portrait",
            &cloaked,
            "skin",
            LookFraming::Body,
        ),
        ("the body", &plain, "body", LookFraming::Body),
        ("parts over the arms", &plain, "arms", LookFraming::Body),
        ("the size", &plain, "size", LookFraming::Body),
    ] {
        let option = option(&content, look, key);
        assert_eq!(look::framing(&content, look, &option), framing, "{case}");
    }

    let after = looks()
        .try_load_after(&looks_cloaked(CLOTH_SPOT))
        .unwrap_or_else(|report| panic!("{report}"));
    let cloaked = dressed_in(&after, "man", &["cloak"], &[]);
    assert_eq!(
        look::framing(&after, &cloaked, &option(&after, &cloaked, "skin")),
        LookFraming::Body,
        "a tint shown again off the portrait once a part's mesh moved onto it"
    );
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
            case: "a size that is no number, which a client can send",
            parts: &[],
            colours: &[],
            size: f32::NAN,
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
/// bun, a beard for men, sleeves of two meshes over both arms, and a cloak no option offers. The
/// head, the tunic and the cloak share one material: its mask paints skin where the head and the
/// cloak lie on its picture, and cloth where the tunic does.
fn looks() -> Game {
    looks_cloaked(SKIN_SPOT)
}

/// The looks, the cloak's mesh lying at `cloak` on the material's masks.
fn looks_cloaked(cloak: Vec2) -> Game {
    let mesh = |spot: Option<Vec2>| {
        spot.map_or_else(|| skin_glb(&rig(), &[]), |spot| skin_glb_at(&rig(), spot))
    };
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
    let parts: [(&str, &[&str], Value, Option<Vec2>); 8] = [
        ("head", &["mesh"], json!(["head"]), Some(SKIN_SPOT)),
        ("tunic", &["mesh"], json!(["torso"]), Some(CLOTH_SPOT)),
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
        ("cloak", &["mesh"], json!(["back"]), Some(cloak)),
    ];
    let game = parts
        .into_iter()
        .fold(game, |game, (name, meshes, covers, spot)| {
            let file = |mesh: &str| format!("parts/{name}/{mesh}.glb");
            let mut fields = json!({ "skeleton": frame, "covers": covers });
            match meshes {
                ["male"] => fields["builds"] = json!({ "male": [file("male")] }),
                meshes => {
                    fields["meshes"] =
                        json!(meshes.iter().map(|mesh| file(mesh)).collect::<Vec<_>>())
                }
            }
            if spot.is_some() {
                fields["material"] = json!(path("body_material", "body"));
            }
            meshes
                .iter()
                .fold(game.row("model_part", name, fields), |game, each| {
                    game.asset(&file(each), mesh(spot))
                })
        });
    let game = game.row(
        "body_material",
        "body",
        json!({
            "skeleton": frame,
            "base": "materials/base.png",
            "masks": [{ "image": "materials/paint.png", "r": "skin", "g": "cloth" }],
        }),
    );
    let body = |build: &str| {
        json!({
            "skeleton": frame,
            "build": build,
            "hitbox": { "radius": 0.5, "height": 1.8 },
            "parts": [path("model_part", "head"), path("model_part", "tunic")],
            "colours": { "skin": PALE.0 },
        })
    };
    game.asset("materials/base.png", png(2, 1))
        .asset(
            "materials/paint.png",
            pixels_png(2, &[[255, 0, 0, 255], [0, 255, 0, 255]]),
        )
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

#[test]
fn the_model_editor_changes_a_look_choice_by_choice_and_reset_puts_back_the_look_it_opened_on() {
    let content = looks().load();
    let opened = dressed_in(&content, "man", &["short_hair"], &[]);
    let mut look = opened.clone();
    let mut editor = ModelEditor::new(&look, None);
    let mut gui = Gui::new();
    let mut frame = |events: Vec<egui::Event>, editor: &mut ModelEditor, look: &mut Appearance| {
        gui.frame(events, |ui| {
            let cx = ModelEditorCx {
                content: &content,
                pictures: &mut NoPictures,
                only: &[],
                randomize_key: None,
                randomize_pressed: false,
            };
            editor.show(ui, cx, look);
            editor.show_note(ui, ui.max_rect());
        })
    };
    let click = |drawn: &Drawn,
                 text: &str,
                 editor: &mut ModelEditor,
                 look: &mut Appearance,
                 frame: &mut dyn FnMut(
        Vec<egui::Event>,
        &mut ModelEditor,
        &mut Appearance,
    ) -> Drawn| {
        let at = drawn.at(text);
        for events in clicked(at) {
            frame(events, editor, look);
        }
        frame(Vec::new(), editor, look)
    };

    let drawn = frame(Vec::new(), &mut editor, &mut look);
    assert!(
        drawn.first("FACE").y < drawn.first("Hair").y
            && drawn.first("Hair").y < drawn.first("BODY").y
            && drawn.first("BODY").y < drawn.first("Arms").y,
        "options are grouped under what they frame: {drawn:?}"
    );
    let drawn = click(&drawn, "Hair", &mut editor, &mut look, &mut frame);
    let drawn = click(&drawn, "Hair 2", &mut editor, &mut look, &mut frame);
    assert_eq!(
        part_names(&content, &look),
        ["long_hair"],
        "a choice picked"
    );

    let drawn = click(&drawn, "Hair 3", &mut editor, &mut look, &mut frame);
    let drawn = click(&drawn, "Body", &mut editor, &mut look, &mut frame);
    let drawn = click(&drawn, "Body 2", &mut editor, &mut look, &mut frame);
    assert_eq!(look.model, model(&content, "woman"));
    assert!(look.parts.is_empty(), "the short hair has no mesh for her");
    assert!(
        drawn.any(|text| text.starts_with("Hair went back to its plain choice")),
        "a note names what went back: {drawn:?}"
    );

    let drawn = click(&drawn, "Reset", &mut editor, &mut look, &mut frame);
    assert_ne!(look, opened, "a reset asks first");
    let at = drawn.last("Reset");
    for events in clicked(at) {
        frame(events, &mut editor, &mut look);
    }
    assert_eq!(look, opened, "confirmed, the look is back as it opened");
}

/// No pictures of choices: each tile waits for one.
struct NoPictures;

impl LookPictures for NoPictures {
    fn picture(&mut self, _: &Appearance, _: LookFraming) -> Option<egui::TextureId> {
        None
    }
}

/// An interface drawn frame by frame, as a player's screen is.
struct Gui {
    ctx: egui::Context,
    time: f64,
}

impl Gui {
    fn new() -> Gui {
        let ctx = egui::Context::default();
        ui::apply(&ctx);
        Gui { ctx, time: 0.0 }
    }

    fn frame(&mut self, events: Vec<egui::Event>, mut show: impl FnMut(&mut egui::Ui)) -> Drawn {
        self.time += 0.05;
        let input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(1100.0, 700.0),
            )),
            time: Some(self.time),
            events,
            ..Default::default()
        };
        let mut output = self.ctx.run_ui(input, |ui| show(ui));
        output.textures_delta.clear();
        let mut texts = Vec::new();
        for clipped in &output.shapes {
            texts_of(&clipped.shape, &mut texts);
        }
        Drawn(texts)
    }
}

/// The texts a frame drew, each where it stands.
#[derive(Debug)]
struct Drawn(Vec<(String, egui::Pos2)>);

impl Drawn {
    fn first(&self, text: &str) -> egui::Pos2 {
        self.find(text, self.0.iter())
    }

    fn last(&self, text: &str) -> egui::Pos2 {
        self.find(text, self.0.iter().rev())
    }

    fn at(&self, text: &str) -> egui::Pos2 {
        self.first(text)
    }

    fn any(&self, holds: impl Fn(&str) -> bool) -> bool {
        self.0.iter().any(|(text, _)| holds(text))
    }

    fn find<'d>(
        &self,
        text: &str,
        mut among: impl Iterator<Item = &'d (String, egui::Pos2)>,
    ) -> egui::Pos2 {
        among
            .find(|(drawn, _)| drawn == text)
            .map(|(_, at)| *at)
            .unwrap_or_else(|| panic!("{text} is drawn: {self:?}"))
    }
}

fn texts_of(shape: &egui::Shape, texts: &mut Vec<(String, egui::Pos2)>) {
    match shape {
        egui::Shape::Text(text) => texts.push((
            text.galley.text().to_owned(),
            text.galley.rect.translate(text.pos.to_vec2()).center(),
        )),
        egui::Shape::Vec(shapes) => shapes.iter().for_each(|shape| texts_of(shape, texts)),
        _ => {}
    }
}

/// The frames of a click at `at`: the pointer moving there, pressing, then letting go.
fn clicked(at: egui::Pos2) -> [Vec<egui::Event>; 3] {
    let button = |pressed| egui::Event::PointerButton {
        pos: at,
        button: egui::PointerButton::Primary,
        pressed,
        modifiers: egui::Modifiers::NONE,
    };
    [
        vec![egui::Event::PointerMoved(at)],
        vec![button(true)],
        vec![button(false)],
    ]
}
