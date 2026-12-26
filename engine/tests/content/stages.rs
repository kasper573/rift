use engine::core::content::{ErrorPlace, SETTINGS, default_file};
use engine::systems::area::stages::COVER;
use serde_json::{Value, json};
use testkit::{Game, chain, path, told};

use crate::support::game;

/// A game with a vfx of one `layer`, which a skill plays as it is used: on those it hits, or `at`
/// whom or where it says, and along the way `from` someone where it says so.
fn playing(layer: Value, from: Option<Value>, at: Option<Value>) -> Game {
    let mut show = json!({ "play": { "effect": path("effect", "glow") } });
    if let Some(from) = from {
        show["from"] = from;
    }
    show["at"] = at.unwrap_or_else(|| told("targets"));
    game()
        .shader("glare")
        .row("effect", "glow", json!({ "lasts": 0.5, "layers": [layer] }))
        .asset("icons/shine.png", testkit::png(1, 1))
        .row(
            "skill",
            "shine",
            json!({
                "name": "Shine",
                "icon": "icons/shine.png",
                "target": "ally",
                "range": 4.0,
                "area": { "circle": { "radius": 0.5 } },
                "points": [1],
                "script": chain(json!({ "when_used": {} }), json!([{ "show": show }])),
            }),
        )
}

fn refused_at_the_layer(game: Game, rule: &str, file: &str, case: &str) -> bool {
    match game.try_load() {
        Ok(_) => false,
        Err(report) => {
            let errors: Vec<_> = report
                .errors
                .iter()
                .filter(|error| error.problem.rule == rule)
                .collect();
            assert!(
                !errors.is_empty(),
                "{case}: refused for something else:\n{report}"
            );
            assert!(
                errors
                    .iter()
                    .all(|error| error.file == file && pointer(&error.at).starts_with("/layers/0")),
                "{report}"
            );
            true
        }
    }
}

fn drawn(on: Value, fit: Option<&str>) -> Value {
    let mut layer = json!({
        "type": "shader",
        "on": on,
        "shader": path("shader", "glare"),
        "blend": "add",
    });
    if let Some(fit) = fit {
        layer["fit"] = json!(fit);
    }
    layer
}

fn sphere() -> Value {
    json!({ "type": "sphere" })
}

#[test]
fn a_vfx_layer_fits_the_site_it_is_played_on_and_draws_only_with_a_shader_of_its_stage() {
    let place: Option<Value> = None;
    let along = Some(json!({ "type": "user" }));
    let aimed = Some(json!({ "type": "aim" }));
    let surface = json!({ "type": "surface" });
    let coat = drawn(json!({ "type": "body" }), None);
    let fitted_ground = drawn(json!({ "type": "ground", "size": 2.0 }), Some("area"));
    let travelling_light = json!({
        "type": "light",
        "color": [255, 255, 255],
        "intensity": { "keys": [[0.0, 1.0]] },
        "radius": 2.0,
        "place": { "travel": {} },
    });
    let tube = json!({ "type": "bolt", "radius": 0.1, "jitter": 0.1, "rate": 10.0 });
    let cases = [
        (
            "a surface on those it hits",
            surface.clone(),
            place.clone(),
            None,
            false,
        ),
        (
            "a surface on an aimed point",
            surface.clone(),
            place.clone(),
            aimed.clone(),
            true,
        ),
        ("a surface along a path", surface, along.clone(), None, true),
        (
            "a coat on those it hits",
            coat.clone(),
            place.clone(),
            None,
            false,
        ),
        ("a coat along a path", coat, along.clone(), None, true),
        (
            "a shape on those it hits",
            drawn(sphere(), None),
            place.clone(),
            None,
            false,
        ),
        (
            "a shape along a path",
            drawn(sphere(), None),
            along.clone(),
            None,
            false,
        ),
        (
            "a fitted shape on an aimed point",
            drawn(sphere(), Some("area")),
            place.clone(),
            aimed.clone(),
            false,
        ),
        (
            "a fitted shape on those it hits",
            drawn(sphere(), Some("area")),
            place.clone(),
            None,
            true,
        ),
        (
            "a wrapped shape on an aimed point",
            drawn(sphere(), Some("wrap")),
            place.clone(),
            aimed.clone(),
            true,
        ),
        (
            "a bolt along a path",
            drawn(tube.clone(), None),
            along.clone(),
            None,
            false,
        ),
        (
            "a bolt on those it hits",
            drawn(tube, None),
            place.clone(),
            None,
            true,
        ),
        (
            "fitted ground on an aimed point",
            fitted_ground.clone(),
            place.clone(),
            aimed,
            false,
        ),
        (
            "fitted ground on those it hits",
            fitted_ground,
            place.clone(),
            None,
            true,
        ),
        (
            "a travelling light along a path",
            travelling_light.clone(),
            along,
            None,
            false,
        ),
        (
            "a travelling light on those it hits",
            travelling_light,
            place,
            None,
            true,
        ),
    ];
    for (case, layer, from, at, refused) in cases {
        let game = playing(layer, from, at);
        assert_eq!(
            refused_at_the_layer(game, "layer off its site", &path("effect", "glow"), case),
            refused,
            "{case}"
        );
    }
    let covering = playing(drawn(sphere(), None), None, None).shader_on("glare", COVER);
    assert!(refused_at_the_layer(
        covering,
        "shader of another stage",
        &path("effect", "glow"),
        "a shape drawn with a cover shader"
    ));
    let slot = game()
        .engine_rows()
        .whole()
        .shader("glare")
        .row(
            "effect",
            "healed",
            json!({ "lasts": 0.5, "layers": [drawn(sphere(), Some("area"))] }),
        )
        .try_load()
        .err()
        .expect("a slot's fitted shape is refused");
    assert!(
        slot.errors.iter().any(|error| {
            error.problem.rule == "layer off its site"
                && error.file == default_file(SETTINGS)
                && pointer(&error.at) == "/interface/effects/healed"
        }),
        "{slot}"
    );

    let takes = |on: Value, fit: Option<&str>, field: &str, value: Value| {
        let mut layer = drawn(on, fit);
        if !value.is_null() {
            layer[field] = value;
        }
        layer
    };
    let place = json!({ "offset": [0.0, 1.0, 0.0] });
    let turned = json!({ "turn": [0.0, 90.0, 0.0] });
    let grown = json!({ "size": { "keys": [[0.0, 1.0], [1.0, 2.0]] } });
    let (body, ground) = (json!({ "type": "body" }), json!({ "type": "ground" }));
    let ring = json!({ "type": "ring", "inner": 0.5, "outer": 1.0 });
    let shapes = [
        (takes(body.clone(), None, "place", place.clone()), true),
        (takes(body.clone(), None, "motion", grown.clone()), true),
        (takes(body, Some("wrap"), "fit", Value::Null), true),
        (takes(ground.clone(), None, "place", place), false),
        (takes(ground.clone(), None, "place", turned), true),
        (takes(ground, None, "motion", grown), true),
        (takes(sphere(), Some("cone"), "fit", Value::Null), true),
        (takes(ring, Some("cone"), "fit", Value::Null), false),
    ];
    for (layer, refused) in shapes {
        let case = layer.to_string();
        let glow = json!({ "lasts": 0.5, "layers": [layer] });
        let game = game().shader("glare").row("effect", "glow", glow);
        assert_eq!(
            refused_at_the_layer(
                game,
                "nothing its shape takes",
                &path("effect", "glow"),
                &case
            ),
            refused,
            "{case}"
        );
    }
}

fn pointer(at: &ErrorPlace) -> &str {
    match at {
        ErrorPlace::Json { pointer, .. } => pointer,
        _ => "",
    }
}
