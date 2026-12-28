use std::collections::BTreeMap;

use bevy::asset::RenderAssetUsages;
use bevy::image::Image;
use bevy::render::render_resource::{Extent3d, TextureDimension, TextureFormat};
use bevy_math::{Quat, Vec3};
use engine::core::content::gltf::{NodeTree, TreeNode};
use engine::core::content::{Content, LoadReport, fields_file};
use engine::core::math::Rgb;
use engine::core::render::world::paint::{Mask, PaintLayer, bake};
use engine::systems::actor::appearance::{BodySize, look};
use engine::systems::actor::skeleton::{Colours, EquipmentSlot, PieceKey, TintName};
use engine::systems::actor::{ActorModel, Appearance, BodyDef, Hitbox, PieceId, Pieces};
use engine::systems::item::ItemDef;
use serde_json::{Value, json};
use testkit::{Declared, Game, body_clips, path, piece_file, png, rig, skin_glb};

use crate::support::game;

#[test]
fn a_piece_that_does_not_fit_its_body_is_refused_naming_the_joint() {
    type Change = fn(&mut NodeTree);
    let cases: [(&str, Change, &str); 3] = [
        (
            "a joint bound under another parent",
            |tree| tree.nodes[3].parent = Some(2),
            "pieces/coat.glb: its joint `hand.l` rests 0.0° and 360.6 mm off that of the rig of hero",
        ),
        (
            "a joint bound turned",
            |tree| tree.nodes[3].rest.rotation = Quat::from_rotation_z(10f32.to_radians()),
            "pieces/coat.glb: its joint `hand.l` rests 10.0° and 0.0 mm off that of the rig of hero",
        ),
        (
            "a joint bound moved",
            |tree| tree.nodes[4].rest.translation.x += 0.01,
            "pieces/coat.glb: its joint `finger.r` rests 0.0° and 10.0 mm off that of the rig of hero",
        ),
    ];
    let coated = |tree: &NodeTree| {
        let game = game().pieces("hero", "torso", &["coat"]);
        game.asset(&piece_file("coat"), skin_glb(tree, &[]))
    };
    for (case, change, found) in cases {
        let mut tree = rig();
        change(&mut tree);
        let report = refused(coated(&tree), case);
        let hero = fields_file(&path("body", "hero"));
        let problems: Vec<(&str, &str)> = problems_in(&report, &hero)
            .map(|problem| (problem.found.as_str(), problem.expected.as_str()))
            .collect();
        assert_eq!(
            problems,
            [(
                found,
                "at most 2° and 2 mm, so the skin moves with the body"
            )],
            "{case}"
        );
    }

    let mut extra = rig();
    extra.nodes.push(TreeNode {
        name: "tail".to_owned(),
        parent: Some(1),
        ..rig().nodes[2].clone()
    });
    let report = refused(coated(&extra), "a joint the body lacks");
    let file = fields_file(&path("body", "hero"));
    let told = problems_in(&report, &file);
    let told: Vec<&str> = told.map(|problem| problem.found.as_str()).collect();
    assert_eq!(
        told,
        ["pieces/coat.glb: its joint tail is none of the rig of hero"]
    );

    let mut fewer = rig();
    fewer.nodes.pop();
    let mut smaller = rig();
    smaller.nodes[0].rest.scale = Vec3::splat(0.75);
    smaller.nodes[0].rest.translation = Vec3::new(0.0, 0.5, 2.0);
    for (case, tree) in [
        ("skinned to only some of the body's joints", fewer),
        (
            "made under an armature placed and sized its own way",
            smaller,
        ),
    ] {
        coated(&tree)
            .try_load()
            .unwrap_or_else(|report| panic!("a piece {case} loads: {report}"));
    }
}

#[test]
fn a_body_draws_what_it_has_on_of_itself_then_its_look_then_its_gear_each_over_what_it_covers() {
    struct Case {
        case: &'static str,
        own: &'static [&'static str],
        worn: &'static [(&'static str, &'static str)],
        drawn: &'static [&'static str],
    }
    let cases = [
        Case {
            case: "what the body has on of itself",
            own: &[],
            worn: &[],
            drawn: &["vest", "cape", "beard"],
        },
        Case {
            case: "a look's piece replaces the body's over the same region",
            own: &["hair", "tunic"],
            worn: &[],
            drawn: &["cape", "beard", "hair", "tunic"],
        },
        Case {
            case: "a worn item's piece replaces a look's over the same region",
            own: &["tunic"],
            worn: &[("chest", "mail")],
            drawn: &["cape", "beard", "mail"],
        },
        Case {
            case: "a piece takes off whatever covers a region it hides",
            own: &["hair"],
            worn: &[("head", "helm")],
            drawn: &["vest", "cape", "beard", "helm"],
        },
        Case {
            case: "a slot the body lists later lays its pieces over an earlier slot's",
            own: &[],
            worn: &[("back", "cloak"), ("chest", "mail")],
            drawn: &["beard", "cloak"],
        },
        Case {
            case: "an item with no look for the body changes nothing",
            own: &[],
            worn: &[("chest", "ring")],
            drawn: &["vest", "cape", "beard"],
        },
    ];
    let content = dressed().load();
    let man = content.declared::<BodyDef>("man").expect("declared");
    for case in cases {
        let appearance = Appearance {
            pieces: pieces(&content, "man", case.own),
            ..Appearance::of(man)
        };
        let worn: BTreeMap<EquipmentSlot, _> = case
            .worn
            .iter()
            .map(|(slot, item)| {
                let item = content.declared::<ItemDef>(item).expect("declared");
                (EquipmentSlot::new(*slot), item)
            })
            .collect();
        let drawn: Vec<&str> = look(&content, &appearance, &worn)
            .pieces
            .iter()
            .map(|laid| content.built::<Pieces>().name(laid.piece))
            .collect();
        assert_eq!(drawn, case.drawn, "{}", case.case);
    }
}

#[test]
fn a_body_based_on_another_wears_its_pieces_in_files_of_its_own_and_none_that_is_only_the_others() {
    let content = dressed().load();
    let drawn = |name: &str| {
        let body = content.declared::<BodyDef>(name).expect("declared");
        let look = look(&content, &Appearance::of(body), &BTreeMap::new());
        let skins = ActorModel::get(&content, body).pieces(&look);
        skins.into_iter().map(|skin| skin.mesh).collect::<Vec<_>>()
    };
    let file = |name: &str| format!("pieces/{name}.glb");
    assert_eq!(
        drawn("man"),
        [
            file("vest_male"),
            file("cape"),
            file("clasp"),
            file("beard")
        ]
    );
    assert_eq!(
        drawn("woman"),
        [file("vest_female"), file("cape"), file("clasp")],
        "the vest cut for her, the cape's two models as his, and no beard"
    );

    let mail = content.declared::<ItemDef>("mail").expect("declared");
    let woman = content.declared::<BodyDef>("woman").expect("declared");
    let worn = engine::systems::actor::appearance::worn_pieces(&content, mail, woman);
    assert_eq!(
        worn,
        pieces(&content, "man", &["mail"]),
        "an item with a look for him is seen on her too, as she wears the same piece"
    );
}

#[test]
fn an_appearance_reaches_the_client_as_the_world_holds_it() {
    let content = dressed().load();
    let man = content.declared::<BodyDef>("man").expect("declared");
    let red = Colours([(TintName::new("skin"), Rgb([200, 0, 0]))].into());
    for (wears, colours, size) in [
        (vec![], Colours::default(), BodySize::OWN),
        (vec!["hair", "tunic"], Colours::default(), BodySize::OWN),
        (vec!["hair"], red, BodySize(1.25)),
    ] {
        let sent = Appearance {
            body: man,
            pieces: pieces(&content, "man", &wears),
            colours,
            size,
        };
        let wire = postcard::to_allocvec(&sent).expect("an appearance serializes");
        let received: Appearance = postcard::from_bytes(&wire).expect("it deserializes");
        assert_eq!(received, sent, "{wears:?}");
    }
}

#[test]
fn a_bigger_body_is_hit_in_a_hitbox_bigger_by_as_much() {
    let content = game().load();
    let hero = content.declared::<BodyDef>("hero").expect("declared");
    let made = ActorModel::get(&content, hero).hitbox();
    for size in [0.8, 1.0, 1.25] {
        let look = Appearance {
            size: BodySize(size),
            ..Appearance::of(hero)
        };
        let Hitbox(hit) = look.hitbox(&content);
        assert_eq!(
            (hit.radius.0, hit.height.0),
            (
                made.radius.0 * f64::from(size),
                made.height.0 * f64::from(size)
            ),
            "a body {size} times its own size"
        );
    }
}

#[test]
fn pieces_are_painted_in_the_bodys_colours_under_its_looks_and_what_it_wears() {
    const SKIN: Rgb = Rgb([255, 200, 170]);
    const HAIR: Rgb = Rgb([90, 60, 30]);
    const METAL: Rgb = Rgb([140, 150, 150]);
    const RED: Rgb = Rgb([200, 0, 0]);
    const GOLD: Rgb = Rgb([220, 180, 40]);
    struct Case {
        case: &'static str,
        own: Value,
        worn: Value,
        painted: &'static [(&'static str, [Rgb; 3])],
    }
    let cases = [
        Case {
            case: "the body's colours where nothing says otherwise",
            own: json!({}),
            worn: json!({}),
            painted: &[("cape", [METAL, SKIN, HAIR]), ("mail", [METAL, SKIN, HAIR])],
        },
        Case {
            case: "the look's colours over the body's",
            own: json!({ "hair": RED }),
            worn: json!({}),
            painted: &[("cape", [METAL, SKIN, RED]), ("mail", [METAL, SKIN, RED])],
        },
        Case {
            case: "a worn item's colours over the wearer's, on its own pieces alone",
            own: json!({ "hair": RED }),
            worn: json!({ "metal": GOLD, "skin": RED }),
            painted: &[("cape", [METAL, SKIN, RED]), ("mail", [GOLD, RED, RED])],
        },
    ];
    for case in cases {
        let content = painted(dressed())
            .edit("item", "mail", |mail| {
                mail["looks"][0]["colours"] = case.worn.clone()
            })
            .load();
        let man = content.declared::<BodyDef>("man").expect("declared");
        let appearance = Appearance {
            colours: serde_json::from_value(case.own.clone()).expect("colours"),
            ..Appearance::of(man)
        };
        let mail = content.declared::<ItemDef>("mail").expect("declared");
        let worn = BTreeMap::from([(EquipmentSlot::new("chest"), mail)]);
        let look = look(&content, &appearance, &worn);
        let skins = ActorModel::get(&content, man).pieces(&look);
        let paint_of = |piece: &str| {
            let file = piece_file(piece);
            let skin = skins.iter().find(|skin| skin.mesh == file);
            skin.unwrap_or_else(|| panic!("{}: {piece} is drawn", case.case))
                .paint
                .as_ref()
        };
        for (piece, [metal, skin, hair]) in case.painted {
            let paint = paint_of(piece).unwrap_or_else(|| panic!("{piece} is painted"));
            assert_eq!(paint.base, "paints/body.png");
            let layers: Vec<(&str, Rgb, bool)> = paint
                .layers
                .iter()
                .map(|layer| (layer.mask.as_str(), layer.colour, layer.metal))
                .collect();
            assert_eq!(
                layers,
                [
                    ("paints/metal.png", *metal, true),
                    ("paints/skin.png", *skin, false),
                    ("paints/hair.png", *hair, false),
                ],
                "{}: {piece}, painted in the order the body lists its paints",
                case.case
            );
        }
        assert_eq!(
            paint_of("beard"),
            None,
            "{}: a piece in the material of its own model",
            case.case
        );
    }

    let content = painted(dressed())
        .asset("paints/hood.png", png(8, 8))
        .asset("paints/hood_trim.png", png(8, 8))
        .edit("body", "man", |man| {
            let cape = &mut man["wardrobe"]["back"]["pieces"]["cape"];
            cape["texture"] = json!("paints/hood.png");
            cape["masks"] = json!({ "metal": "paints/hood_trim.png" });
        })
        .load();
    let man = content.declared::<BodyDef>("man").expect("declared");
    let look = look(&content, &Appearance::of(man), &BTreeMap::new());
    let skins = ActorModel::get(&content, man).pieces(&look);
    let cape = skins.iter().find(|skin| skin.mesh == piece_file("cape"));
    let paint = cape.and_then(|skin| skin.paint.as_ref()).expect("painted");
    let layers: Vec<(&str, Rgb)> = (paint.layers.iter())
        .map(|layer| (layer.mask.as_str(), layer.colour))
        .collect();
    assert_eq!(
        (paint.base.as_str(), layers),
        ("paints/hood.png", vec![("paints/hood_trim.png", METAL)]),
        "a piece with a picture of its own is painted where its own masks say, and nowhere else"
    );
}

#[test]
fn a_painted_texture_lays_each_colour_as_thick_as_its_mask_is_bright() {
    let image = |pixels: &[[u8; 4]]| {
        Image::new(
            Extent3d {
                width: pixels.len() as u32,
                height: 1,
                depth_or_array_layers: 1,
            },
            TextureDimension::D2,
            pixels.concat(),
            TextureFormat::Rgba8UnormSrgb,
            RenderAssetUsages::all(),
        )
    };
    let grey = [128, 128, 128, 255];
    let base = image(&[grey, grey, grey, grey]);
    let mask = |marks: &[u8]| {
        let marks: Vec<[u8; 4]> = marks.iter().map(|&mark| [mark, mark, mark, 255]).collect();
        Mask::of(image(&marks)).expect("a mask")
    };
    let reddened = mask(&[0, 255, 0, 255]);
    let blued = mask(&[0, 0, 255, 255]);
    let layer = |mask: &str, colour: [u8; 3]| PaintLayer {
        mask: mask.to_owned(),
        colour: Rgb(colour),
        metal: false,
    };
    let red = layer("red.png", [255, 0, 0]);
    let blue = layer("blue.png", [0, 0, 255]);
    let painted = bake(
        base.clone(),
        &[(&reddened, &red), (&blued, &blue)],
        testkit::look().materials,
    )
    .expect("it bakes");
    assert!(
        painted.surface.is_none(),
        "no metal layer leaves the surface as it is"
    );
    assert_eq!(
        painted
            .colour
            .data
            .expect("pixels")
            .chunks(4)
            .collect::<Vec<_>>(),
        [
            [128, 128, 128, 255],
            [255, 0, 0, 255],
            [0, 0, 255, 255],
            [0, 0, 255, 255],
        ],
        "the base where no mask marks it, a colour where one does, the later over the earlier"
    );

    let half = mask(&[128]);
    let black = image(&[[0, 0, 0, 255]]);
    let painted = bake(
        black,
        &[(&half, &layer("half.png", [255, 255, 255]))],
        testkit::look().materials,
    )
    .expect("it bakes");
    let [r, g, b, _] = painted.colour.data.expect("pixels")[..] else {
        panic!("one pixel");
    };
    assert!(
        r == g && g == b && (180..=190).contains(&r),
        "half a mask mixes halfway in linear light: {r}"
    );

    let wide = image(&[grey, grey]);
    assert!(
        bake(wide, &[(&mask(&[0]), &red)], testkit::look().materials).is_none(),
        "a mask of another size paints nothing"
    );

    let steel = PaintLayer {
        metal: true,
        ..layer("steel.png", [200, 200, 200])
    };
    let surface = bake(
        base.clone(),
        &[(&reddened, &steel), (&blued, &blue)],
        testkit::look().materials,
    )
    .expect("it bakes")
    .surface
    .expect("a metal surface");
    let pixels: Vec<_> = surface
        .data
        .expect("pixels")
        .chunks(4)
        .map(<[u8]>::to_vec)
        .collect();
    let (rough, metal) = (|pixel: &[u8]| pixel[1], |pixel: &[u8]| pixel[2]);
    assert_eq!(metal(&pixels[0]), 0, "bare where no mask marks the metal");
    assert!(
        metal(&pixels[1]) > 0 && rough(&pixels[1]) < rough(&pixels[0]),
        "metal, and smoother, where the metal layer lies"
    );
    assert_eq!(
        (metal(&pixels[2]), metal(&pixels[3])),
        (0, 0),
        "bare again where a later plain layer covers it"
    );
}

#[test]
fn what_a_body_wears_is_held_to_its_wardrobe_its_slots_and_its_paints() {
    struct Case {
        case: &'static str,
        change: fn(Game) -> Game,
        file: String,
        rule: &'static str,
    }
    let man = fields_file(&path("body", "man"));
    let cases = [
        Case {
            case: "a body with on what its wardrobe lacks",
            change: |game| game.edit("body", "man", |man| man["wears"] = json!(["vest", "capp"])),
            file: man.clone(),
            rule: "unknown piece",
        },
        Case {
            case: "two pieces of one name in two groups",
            change: |game| {
                game.edit("body", "man", |man| {
                    man["wardrobe"]["hair"]["pieces"]["vest"] =
                        json!({ "files": [piece_file("hair")] })
                })
            },
            file: man.clone(),
            rule: "piece twice",
        },
        Case {
            case: "where a paint lies on a picture the piece doesn't have",
            change: |game| {
                game.edit("body", "man", |man| {
                    let cape = &mut man["wardrobe"]["back"]["pieces"]["cape"];
                    cape["masks"] = json!({ "skin": "paints/skin.png" });
                })
            },
            file: man.clone(),
            rule: "masks without a picture",
        },
        Case {
            case: "a mask of an image the folder lacks",
            change: |game| {
                game.edit("body", "man", |man| {
                    man["paints"]["skin"]["mask"] = json!("paints/trim.png")
                })
            },
            file: man.clone(),
            rule: "missing file",
        },
        Case {
            case: "a body based on it for which no twin of a piece was cut",
            change: |game| game.remove(&piece_file("vest_female")),
            file: fields_file(&path("body", "woman")),
            rule: "missing file",
        },
        Case {
            case: "a mask not the size of the picture it lies on",
            change: |game| game.asset("paints/skin.png", png(8, 4)),
            file: man.clone(),
            rule: "no mask",
        },
        Case {
            case: "somebody in a piece the body lacks",
            change: |game| {
                hermit(
                    game,
                    json!({ "body": path("body", "man"), "wears": ["crown"] }),
                )
            },
            file: path("npc", "hermit"),
            rule: "unknown piece",
        },
        Case {
            case: "somebody in a piece that is only the other body's",
            change: |game| {
                hermit(
                    game,
                    json!({ "body": path("body", "woman"), "wears": ["beard"] }),
                )
            },
            file: path("npc", "hermit"),
            rule: "piece of another body",
        },
        Case {
            case: "somebody in a colour of a paint the body lacks",
            change: |game| {
                let look = json!({ "body": path("body", "man"), "colours": { "fur": [1, 2, 3] } });
                hermit(game, look)
            },
            file: path("npc", "hermit"),
            rule: "unknown paint",
        },
        Case {
            case: "an item worn in a slot the body lacks",
            change: |game| worn(game, "crown", "feet", &[]),
            file: path("item", "crown"),
            rule: "unknown slot",
        },
        Case {
            case: "an item seen as a piece the body lacks",
            change: |game| worn(game, "crown", "chest", &["crown"]),
            file: path("item", "crown"),
            rule: "unknown piece",
        },
        Case {
            case: "an item in a colour of a paint the body lacks",
            change: |game| {
                game.edit("item", "mail", |mail| {
                    mail["looks"][0]["colours"] = json!({ "fur": [1, 2, 3] })
                })
            },
            file: path("item", "mail"),
            rule: "unknown paint",
        },
    ];
    for case in cases {
        let report = refused((case.change)(painted(dressed())), case.case);
        let rules: Vec<&str> = problems_in(&report, &case.file)
            .map(|problem| problem.rule)
            .collect();
        assert_eq!(rules, [case.rule], "{}: {report}", case.case);
    }
}

/// A man and a woman based on him. He has on a vest cut for each of them, a cape of two models and
/// a beard only he has; besides hang hair, a tunic, a mail, a helm that hides the hair, and a cloak
/// over the back and the torso. The mail, the helm and the cloak are items worn in a slot of their
/// own, and a ring is worn on the chest with no look on anybody.
fn dressed() -> Game {
    let files = |names: &[&str]| {
        let files: Vec<String> = names.iter().map(|name| piece_file(name)).collect();
        json!({ "files": files })
    };
    let man = json!({
        "wears": ["vest", "cape", "beard"],
        "slots": ["chest", "head", "back"],
        "wardrobe": {
            "torso": { "covers": ["torso"], "pieces": {
                "vest": files(&["vest_male"]),
                "tunic": files(&["tunic"]),
                "mail": files(&["mail"]),
            } },
            "back": { "covers": ["back"], "pieces": {
                "cape": files(&["cape", "clasp"]),
                "cloak": { "files": [piece_file("cloak")], "covers": ["back", "torso"] },
            } },
            "face": { "covers": ["face"], "pieces": {
                "beard": { "files": [piece_file("beard")], "only_here": true },
            } },
            "hair": { "covers": ["hair"], "pieces": { "hair": files(&["hair"]) } },
            "head": { "covers": ["head"], "hides": ["hair"], "pieces": { "helm": files(&["helm"]) } },
        },
    });
    let woman = json!({ "based_on": path("body", "man"), "swap": { "_male": "_female" } });
    let game = game()
        .body_of("man", &body_clips(), man)
        .row("body", "woman", woman);
    let made = [
        "vest_male",
        "vest_female",
        "cape",
        "clasp",
        "beard",
        "hair",
        "tunic",
        "mail",
        "helm",
        "cloak",
    ];
    let game = made.into_iter().fold(game, |game, name| {
        game.asset(&piece_file(name), skin_glb(&rig(), &[]))
    });
    let game = worn(game, "mail", "chest", &["mail"]);
    let game = worn(game, "helm", "head", &["helm"]);
    let game = worn(game, "cloak", "back", &["cloak"]);
    game.worn("ring", json!({ "category": "chest" }))
}

/// Paints on the man listed metal, skin, hair, each with a mask over the body's picture, which all
/// he wears is drawn in but his beard.
fn painted(game: Game) -> Game {
    let paint = |name: &str, colour: [u8; 3]| json!({ "colour": colour, "mask": format!("paints/{name}.png") });
    let game = game.edit("body", "man", |man| {
        man["texture"] = json!("paints/body.png");
        man["paints"] = json!({
            "metal": paint("metal", [140, 150, 150]),
            "skin": paint("skin", [255, 200, 170]),
            "hair": paint("hair", [90, 60, 30]),
        });
        man["paints"]["metal"]["metal"] = json!(true);
        man["wardrobe"]["face"]["pieces"]["beard"]["texture"] = json!("own");
    });
    ["body", "metal", "skin", "hair"]
        .into_iter()
        .fold(game, |game, name| {
            game.asset(&format!("paints/{name}.png"), png(4, 4))
        })
}

/// Somebody who looks as `look` says.
fn hermit(game: Game, look: Value) -> Game {
    game.npc("hermit", 10.0, json!({}))
        .edit("npc", "hermit", |hermit| hermit["look"] = look)
}

/// An item worn in `slot`, seen on the man as `wears`.
fn worn(game: Game, name: &str, slot: &str, wears: &[&str]) -> Game {
    let looks = json!([{ "body": path("body", "man"), "wears": wears }]);
    game.worn(name, json!({ "category": slot, "looks": looks }))
}

fn pieces(content: &Content, body: &str, names: &[&str]) -> Vec<PieceId> {
    let body = content.declared::<BodyDef>(body).expect("declared");
    let piece = |name: &&str| {
        let found = (content.built::<Pieces>()).of(content, body, &PieceKey::new(*name));
        found.unwrap_or_else(|| panic!("a piece {name}"))
    };
    names.iter().map(piece).collect()
}

fn refused(game: Game, case: &str) -> LoadReport {
    match game.try_load() {
        Ok(_) => panic!("{case}: loaded"),
        Err(report) => report,
    }
}

fn problems_in<'r>(
    report: &'r LoadReport,
    file: &'r str,
) -> impl Iterator<Item = &'r engine::core::content::ContentProblem> {
    let errors = report.errors.iter().filter(move |error| error.file == file);
    errors.map(|error| &error.problem)
}
