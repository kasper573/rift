use bevy::math::Vec2;
use engine::core::content::{Content, fields_file};
use engine::core::math::{Rgb, Rng};
use engine::systems::actor::appearance::BodySize;
use engine::systems::actor::look::{
    self, LookChoice, LookFraming, LookOption, LookPicked, LookRefusal, offered_for,
};
use engine::systems::actor::model_editor::{LookPictures, ModelEditor, ModelEditorCx};
use engine::systems::actor::skeleton::{Colours, LookOptionKey, PieceKey, TintName};
use engine::systems::actor::{Appearance, BodyDef, BodyId, PieceId, Pieces};
use engine::systems::npc::NpcDef;
use serde_json::{Value, json};
use testkit::{
    Declared, Game, body_clips, path, piece_file, pixels_png, png, rig, skin_glb, skin_glb_at,
};
use ui::egui;

use crate::support::game;

const SKIN_SPOT: Vec2 = Vec2::new(0.25, 0.5);
const CLOTH_SPOT: Vec2 = Vec2::new(0.75, 0.5);
const PALE: Rgb = Rgb([250, 220, 200]);
const DARK: Rgb = Rgb([90, 60, 40]);
const RED: Rgb = Rgb([200, 30, 30]);

#[test]
fn an_options_choices_follow_from_the_bodies_their_clothes_and_their_swatches() {
    struct Case {
        case: &'static str,
        option: &'static str,
        body: &'static str,
        choices: &'static [&'static str],
    }
    let cases = [
        Case {
            case: "a body is the one the others are based on, or any of those",
            option: "body",
            body: "man",
            choices: &["body man", "body woman"],
        },
        Case {
            case: "hair: plain, then every piece over the hair the body can wear",
            option: "hair",
            body: "man",
            choices: &["plain", "piece bun", "piece long_hair", "piece short_hair"],
        },
        Case {
            case: "a piece only the other body has is no choice",
            option: "hair",
            body: "woman",
            choices: &["plain", "piece bun", "piece long_hair"],
        },
        Case {
            case: "a piece of several models over several regions is one choice",
            option: "arms",
            body: "woman",
            choices: &["plain", "piece sleeves"],
        },
        Case {
            case: "a colour is one of the paint's swatches",
            option: "skin",
            body: "man",
            choices: &["swatch Pale", "swatch Dark"],
        },
    ];
    let content = looks().load();
    for case in cases {
        let look = Appearance::of(body(&content, case.body));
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
        wears: &'static [&'static str],
        colours: &'static [(&'static str, Rgb)],
        option: &'static str,
        picked: LookPicked,
    }
    let cases = [
        Case {
            case: "no piece over the option's regions is the plain choice",
            wears: &[],
            colours: &[],
            option: "hair",
            picked: LookPicked::Choice(0),
        },
        Case {
            case: "a piece that is a choice",
            wears: &["short_hair"],
            colours: &[],
            option: "hair",
            picked: LookPicked::Choice(3),
        },
        Case {
            case: "two pieces over one option match no choice",
            wears: &["long_hair", "bun"],
            colours: &[],
            option: "hair",
            picked: LookPicked::Custom,
        },
        Case {
            case: "a colour that is a swatch",
            wears: &[],
            colours: &[("skin", DARK)],
            option: "skin",
            picked: LookPicked::Choice(1),
        },
        Case {
            case: "a colour off the swatches",
            wears: &[],
            colours: &[("skin", RED)],
            option: "skin",
            picked: LookPicked::Custom,
        },
        Case {
            case: "no colour of its own reads the body's",
            wears: &[],
            colours: &[],
            option: "skin",
            picked: LookPicked::Choice(0),
        },
    ];
    let content = looks().load();
    for case in cases {
        let look = dressed_in(&content, "man", case.wears, case.colours);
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
fn a_new_body_sends_back_only_what_it_cannot_wear() {
    let content = looks().load();
    let look = dressed_in(&content, "man", &["short_hair", "beard", "sleeves"], &[]);
    let (changed, went_back) = look::with_body(&content, &look, body(&content, "woman"));
    assert_eq!(changed.body, body(&content, "woman"));
    assert_eq!(
        went_back,
        [LookOptionKey::new("hair"), LookOptionKey::new("beard")],
        "the hair and the beard are only his"
    );
    assert_eq!(
        piece_names(&content, &changed),
        ["sleeves"],
        "the sleeves are on both"
    );
}

#[test]
fn an_option_frames_the_face_when_it_changes_only_what_a_portrait_shows() {
    let content = looks().load();
    let plain = dressed_in(&content, "man", &[], &[]);
    let cloaked = dressed_in(&content, "man", &["cloak"], &[]);
    for (case, look, key, framing) in [
        ("clothes over the hair", &plain, "hair", LookFraming::Face),
        ("clothes over the beard", &plain, "beard", LookFraming::Face),
        (
            "a paint the look shows on the head alone",
            &plain,
            "skin",
            LookFraming::Face,
        ),
        (
            "a paint the shared picture shows on the tunic alone",
            &plain,
            "cloth",
            LookFraming::Body,
        ),
        (
            "a paint the look also shows on a piece off the portrait",
            &cloaked,
            "skin",
            LookFraming::Body,
        ),
        ("the body", &plain, "body", LookFraming::Body),
        ("clothes over the arms", &plain, "arms", LookFraming::Body),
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
        "a paint shown again off the portrait once a piece's model moved onto it"
    );
}

#[test]
fn a_players_look_holds_only_what_the_options_offer() {
    struct Case {
        case: &'static str,
        body: &'static str,
        wears: &'static [&'static str],
        colours: &'static [(&'static str, Rgb)],
        size: f32,
        refused: Option<Option<&'static str>>,
    }
    let cases = [
        Case {
            case: "choices of every option",
            body: "man",
            wears: &["long_hair", "beard", "sleeves"],
            colours: &[("skin", DARK), ("cloth", RED)],
            size: 1.05,
            refused: None,
        },
        Case {
            case: "two pieces over one option",
            body: "man",
            wears: &["long_hair", "bun"],
            colours: &[],
            size: 1.0,
            refused: Some(Some("hair")),
        },
        Case {
            case: "a colour off the swatches",
            body: "man",
            wears: &[],
            colours: &[("skin", RED)],
            size: 1.0,
            refused: Some(Some("skin")),
        },
        Case {
            case: "a size beyond the range",
            body: "man",
            wears: &[],
            colours: &[],
            size: 3.0,
            refused: Some(Some("size")),
        },
        Case {
            case: "a size that is no number, which a client can send",
            body: "man",
            wears: &[],
            colours: &[],
            size: f32::NAN,
            refused: Some(Some("size")),
        },
        Case {
            case: "a piece no option offers",
            body: "man",
            wears: &["cloak"],
            colours: &[],
            size: 1.0,
            refused: Some(None),
        },
        Case {
            case: "a piece only the body it is based on has",
            body: "woman",
            wears: &["beard"],
            colours: &[],
            size: 1.0,
            refused: Some(None),
        },
        Case {
            case: "a colour no option paints",
            body: "man",
            wears: &[],
            colours: &[("metal", RED)],
            size: 1.0,
            refused: Some(None),
        },
    ];
    let content = looks().load();
    for case in cases {
        let look = Appearance {
            size: BodySize(case.size),
            ..dressed_in(&content, case.body, case.wears, case.colours)
        };
        let refused = case.refused.map(|option| LookRefusal {
            option: option.map(LookOptionKey::new),
        });
        assert_eq!(look::check(&content, &look).err(), refused, "{}", case.case);
    }

    let made_up = Appearance {
        pieces: vec![serde_json::from_value(json!(9999)).expect("any number is sent")],
        ..Appearance::of(body(&content, "man"))
    };
    assert_eq!(
        look::check(&content, &made_up),
        Err(LookRefusal { option: None }),
        "a piece there is not, which a client can send"
    );

    for named in [
        json!("villager"),
        json!({ "body": path("body", "man"), "pieces": ["villager"] }),
    ] {
        serde_json::from_value::<Appearance>(named)
            .expect_err("a shared look's name, which no client sends in place of a look");
    }

    let unchosen = looks()
        .edit("body", "man", |man| man["players_choose"] = json!(["body"]))
        .load();
    let stretched = Appearance {
        size: BodySize(1.05),
        ..Appearance::of(body(&unchosen, "man"))
    };
    assert_eq!(
        look::check(&unchosen, &stretched),
        Err(LookRefusal { option: None }),
        "a size of a body that lets players choose none"
    );
}

#[test]
fn a_look_based_on_a_shared_one_is_that_look_but_for_what_it_says_itself() {
    let shared = || {
        let look = json!({
            "body": path("body", "man"),
            "wears": ["long_hair", "sleeves"],
            "colours": { "skin": DARK.0, "cloth": RED.0 },
            "size": 1.1,
        });
        looks()
            .row(
                "looks",
                "villager",
                json!({ "name": "Villager", "look": look }),
            )
            .npc("ann", 10.0, json!({}))
    };
    let looking = |look: Value| shared().edit("npc", "ann", |ann| ann["look"] = look);
    type Drawn<'a> = (&'a str, &'a [&'a str], &'a [(&'a str, Rgb)], f32);
    let cases: [(&str, Value, Drawn); 5] = [
        (
            "nothing",
            json!({}),
            (
                "man",
                &["long_hair", "sleeves"],
                &[("skin", DARK), ("cloth", RED)],
                1.1,
            ),
        ),
        (
            "a size",
            json!({ "size": 0.9 }),
            (
                "man",
                &["long_hair", "sleeves"],
                &[("skin", DARK), ("cloth", RED)],
                0.9,
            ),
        ),
        (
            "other clothes",
            json!({ "wears": ["bun"] }),
            ("man", &["bun"], &[("skin", DARK), ("cloth", RED)], 1.1),
        ),
        (
            "one colour",
            json!({ "colours": { "skin": PALE.0 } }),
            (
                "man",
                &["long_hair", "sleeves"],
                &[("skin", PALE), ("cloth", RED)],
                1.1,
            ),
        ),
        (
            "another body",
            json!({ "body": path("body", "woman") }),
            (
                "woman",
                &["long_hair", "sleeves"],
                &[("skin", DARK), ("cloth", RED)],
                1.1,
            ),
        ),
    ];
    for (says, mut look, (body, wears, colours, size)) in cases {
        look["based_on"] = json!("villager");
        let content = looking(look).load();
        let ann = content.declared::<NpcDef>("ann").expect("declared");
        let expected = Appearance {
            size: BodySize(size),
            ..dressed_in(&content, body, wears, colours)
        };
        assert_eq!(
            ann.get(&content).look.resolve(&content),
            expected,
            "it says {says}"
        );
    }

    let refused = |game: Game, rule: &str| {
        let report = game.try_load().err().expect("refused");
        let rules: Vec<&str> = report
            .errors
            .iter()
            .map(|error| error.problem.rule)
            .collect();
        assert!(rules.contains(&rule), "{rule}: {report}");
    };
    refused(
        looking(json!({ "based_on": "villager" })).row(
            "looks",
            "elder",
            json!({ "name": "Elder", "look": { "based_on": "villager" } }),
        ),
        "shared look based on another",
    );
    refused(
        looking(
            json!({ "based_on": "villager", "body": path("body", "woman"), "wears": ["beard"] }),
        ),
        "piece of another body",
    );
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
            let kept = before == after || drawn.body != look.body;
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
fn what_players_choose_of_a_body_must_not_contradict_itself() {
    type Change = fn(&mut Value);
    let cases: [(&str, Change, &str); 6] = [
        (
            "the same clothes twice",
            |man| man["players_choose"] = json!([{ "clothes": "hair" }, { "clothes": "hair" }]),
            "players choose hair twice",
        ),
        (
            "clothes over a region of two choices",
            |man| {
                man["wardrobe"]["back"]["covers"] = json!(["back", "hair"]);
                man["players_choose"] = json!([{ "clothes": "hair" }, { "clothes": "back" }]);
            },
            "both cover hair",
        ),
        (
            "a paint with no swatches",
            |man| man["players_choose"] = json!([{ "paint": "metal" }]),
            "metal has no swatches",
        ),
        (
            "sizes from the larger to the smaller",
            |man| man["players_choose"] = json!([{ "size": { "from": 1.2, "to": 0.8 } }]),
            "from 1.2 to 0.8",
        ),
        (
            "clothes the body doesn't have",
            |man| man["players_choose"] = json!([{ "clothes": "hats" }]),
            "there is no group hats",
        ),
        (
            "a paint the body doesn't have",
            |man| man["players_choose"] = json!([{ "paint": "fur" }]),
            "there is no paint fur",
        ),
    ];
    let file = fields_file(&path("body", "man"));
    for (case, change, told) in cases {
        let Err(report) = looks().edit("body", "man", change).try_load() else {
            panic!("{case}: loaded");
        };
        let found: Vec<&str> = report
            .errors
            .iter()
            .filter(|error| error.file == file)
            .map(|error| error.problem.found.as_str())
            .collect();
        assert!(
            found.iter().any(|found| found.contains(told)),
            "{case}: {found:?}"
        );
    }
}

/// A man, and a woman based on him, whose players choose hair, a beard, skin, the body, sleeves,
/// cloth and a size. Of his clothes the short hair and the beard are only his, the sleeves are two
/// models over both arms, and a cloak is no choice. The head, the tunic and the cloak are drawn in
/// the body's picture: skin lies where the head and the cloak do on it, and cloth where the tunic
/// does.
fn looks() -> Game {
    looks_cloaked(SKIN_SPOT)
}

/// The looks, the cloak's model lying at `cloak` on the body's picture.
fn looks_cloaked(cloak: Vec2) -> Game {
    let own = |names: &[&str]| {
        let files: Vec<String> = names.iter().map(|name| piece_file(name)).collect();
        json!({ "files": files, "texture": "own" })
    };
    let his = |name: &str| {
        let mut piece = own(&[name]);
        piece["only_here"] = json!(true);
        piece
    };
    let painted = |name: &str| json!({ "files": [piece_file(name)] });
    let man = json!({
        "hitbox": { "radius": 0.5, "height": 1.8 },
        "wears": ["head", "tunic"],
        "portrait": ["head", "hair", "beard"],
        "texture": "paints/body.png",
        "paints": {
            "skin": { "label": "Skin", "colour": PALE.0, "mask": "paints/skin.png", "swatches": [
                { "label": "Pale", "colour": PALE.0 },
                { "label": "Dark", "colour": DARK.0 },
            ] },
            "cloth": {
                "label": "Cloth",
                "colour": [120, 120, 120],
                "mask": "paints/cloth.png",
                "swatches": [{ "label": "Red", "colour": RED.0 }],
            },
            "metal": { "colour": [140, 150, 150] },
        },
        "wardrobe": {
            "head": { "covers": ["head"], "pieces": { "head": painted("head") } },
            "torso": { "covers": ["torso"], "pieces": { "tunic": painted("tunic") } },
            "hair": { "label": "Hair", "covers": ["hair"], "pieces": {
                "long_hair": own(&["long_hair"]),
                "short_hair": his("short_hair"),
                "bun": own(&["bun"]),
            } },
            "beard": { "label": "Beard", "covers": ["beard"], "pieces": { "beard": his("beard") } },
            "arms": { "label": "Arms", "covers": ["arm_left", "arm_right"], "pieces": {
                "sleeves": own(&["sleeve_left", "sleeve_right"]),
            } },
            "back": { "covers": ["back"], "pieces": { "cloak": painted("cloak") } },
        },
        "players_choose": [
            { "clothes": "hair" },
            { "clothes": "beard" },
            { "paint": "skin" },
            "body",
            { "clothes": "arms" },
            { "paint": "cloth" },
            { "size": { "from": 0.9, "to": 1.1 } },
        ],
    });
    let plain = [
        "long_hair",
        "short_hair",
        "bun",
        "beard",
        "sleeve_left",
        "sleeve_right",
    ];
    let game = plain.into_iter().fold(game(), |game, name| {
        game.asset(&piece_file(name), skin_glb(&rig(), &[]))
    });
    let lying = [("head", SKIN_SPOT), ("tunic", CLOTH_SPOT), ("cloak", cloak)];
    let game = lying.into_iter().fold(game, |game, (name, spot)| {
        game.asset(&piece_file(name), skin_glb_at(&rig(), spot))
    });
    let (black, white) = ([0, 0, 0, 255], [255, 255, 255, 255]);
    game.body_of("man", &body_clips(), man)
        .row("body", "woman", json!({ "based_on": path("body", "man") }))
        .asset("paints/body.png", png(2, 1))
        .asset("paints/skin.png", pixels_png(2, &[white, black]))
        .asset("paints/cloth.png", pixels_png(2, &[black, white]))
}

fn body(content: &Content, name: &str) -> BodyId {
    content.declared::<BodyDef>(name).expect("declared")
}

fn option(content: &Content, look: &Appearance, key: &str) -> LookOption {
    offered_for(content, look)
        .into_iter()
        .find(|option| option.key.as_str() == key)
        .unwrap_or_else(|| panic!("no option {key}"))
}

fn dressed_in(
    content: &Content,
    name: &str,
    wears: &[&str],
    colours: &[(&str, Rgb)],
) -> Appearance {
    let pieces = content.built::<Pieces>();
    // A client may lay any piece on any body, so each is found where it was made.
    let piece = |name: &&str| -> PieceId {
        let found = pieces.of(content, body(content, "man"), &PieceKey::new(*name));
        found.expect("declared")
    };
    Appearance {
        pieces: wears.iter().map(piece).collect(),
        colours: Colours(
            colours
                .iter()
                .map(|(paint, colour)| (TintName::new(*paint), *colour))
                .collect(),
        ),
        ..Appearance::of(body(content, name))
    }
}

fn piece_names<'c>(content: &'c Content, look: &Appearance) -> Vec<&'c str> {
    let pieces = content.built::<Pieces>();
    look.pieces
        .iter()
        .map(|piece| pieces.name(*piece))
        .collect()
}

fn named(content: &Content, choice: &LookChoice) -> String {
    match choice {
        LookChoice::Body(body) => format!("body {}", body.name(content)),
        LookChoice::Plain => "plain".to_owned(),
        LookChoice::Piece(piece) => format!("piece {}", content.built::<Pieces>().name(*piece)),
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
        piece_names(&content, &look),
        ["long_hair"],
        "a choice picked"
    );

    let drawn = click(&drawn, "Hair 3", &mut editor, &mut look, &mut frame);
    let drawn = click(&drawn, "Body", &mut editor, &mut look, &mut frame);
    let drawn = click(&drawn, "Body 2", &mut editor, &mut look, &mut frame);
    assert_eq!(look.body, body(&content, "woman"));
    assert!(look.pieces.is_empty(), "the short hair is only his");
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
