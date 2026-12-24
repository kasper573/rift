use serde_json::{Value, json};

/// The steps of a talk in which the narrator says `text` and the player picks one of `answers`.
pub fn dialogue(text: &str, answers: Value) -> Value {
    json!([said(text), { "choose": answers }])
}

/// A step in which the narrator says `text`.
pub fn said(text: &str) -> Value {
    json!({ "say": { "text": text, "by": "narrator" } })
}

/// What a creature's file says it does to hunt: hostile from the start, it fights the nearest
/// character within `within` metres, and looks again at least once a second while there is none.
pub fn hunting(within: f32) -> Value {
    let target = json!({ "type": "kept", "kept": "target" });
    json!({
        "does": [{ "when_started": { "do": [
            { "set_attitude": { "attitude": "hostile" } },
            { "repeat": { "do": [
                { "keep": {
                    "name": "target",
                    "value": { "type": "nearest", "among": "characters", "within": within },
                } },
                { "if": {
                    "holds": { "type": "present", "value": target },
                    "then": [{ "attack": { "target": target, "within": within, "priority": 5 } }],
                    "else": [{ "wait": { "seconds": 0 } }],
                } },
            ] } },
        ] } }],
    })
}
