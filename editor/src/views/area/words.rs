//! What the panels of the area page call each field and each choice.

use std::any::{TypeId, type_name};

use engine::core::content::SchemaMark;
use engine::field;
use engine::systems::area::group::GroupCopy;
use engine::systems::area::life::{LifeRound, LifeShare, LifeWaves};
use engine::systems::area::place::PlaceFog;
use engine::systems::area::prop::{PropLight, Scatter};
use engine::systems::area::soundscape::SoundLoop;
use engine::systems::area::{AreaPlace, Life, Thing};
use engine::systems::build::{Building, Floor, WallRun};
use engine::systems::interact::ThingUse;
use engine::systems::way::Way;
use serde_json::Value;

use crate::schema;

/// Puts the panels' words on `shape`, the shape of the type `kind`, and what waits to be added.
pub(crate) fn call(kind: TypeId, shape: &mut Value) {
    if kind == TypeId::of::<Thing>() {
        thing(shape);
    } else if kind == TypeId::of::<Life>() {
        life(shape);
    } else if kind == TypeId::of::<LifeWaves>() {
        rounds::<LifeWaves>(shape, "");
    } else if kind == TypeId::of::<LifeRound>() {
        round::<LifeRound>(shape, "");
    } else if kind == TypeId::of::<AreaPlace>() {
        place(shape);
    } else if kind == TypeId::of::<Building>() {
        building(shape);
    } else if kind == TypeId::of::<Way>() {
        name::<Way>(shape, "", field!(Way, way), "Kind");
        name::<Way>(shape, "", field!(Way, width), "Width of its own");
    } else if kind == TypeId::of::<Floor>() {
        name::<Floor>(shape, "", field!(Floor, floor), "Kind");
    } else if kind == TypeId::of::<WallRun>() {
        name::<WallRun>(shape, "", field!(WallRun, wall), "Kind");
    } else if kind == TypeId::of::<GroupCopy>() {
        name::<GroupCopy>(shape, "", field!(GroupCopy, turn), "Facing");
    }
}

fn thing(shape: &mut Value) {
    // The file calls its use something else than the type does, which `field!` can't say.
    const USE: &str = "use";
    name::<Thing>(shape, "", field!(Thing, prop), "Kind");
    name::<Thing>(shape, "", field!(Thing, turn), "Facing");
    name::<Thing>(shape, "", field!(Thing, scale), "Size");
    name::<Thing>(shape, "", field!(Thing, lift), "Height off the floor");
    name::<Thing>(shape, "", field!(Thing, when), "Only there when");
    name::<Thing>(shape, "", USE, "Can be used");
    name::<Thing>(shape, "/light", field!(PropLight, color), "Colour");
    name::<Thing>(shape, "/light", field!(PropLight, radius), "Reaches");
    name::<Thing>(shape, "/use", field!(ThingUse, plate), "Title always shown");
    // It stands beside the title rather than under the use's own *Add*.
    unmark(
        shape,
        "/properties/use",
        field!(ThingUse, plate),
        SchemaMark::Part,
    );
}

fn life(shape: &mut Value) {
    name::<Life>(shape, "", field!(Life, count), "How many");
    name::<Life>(shape, "", field!(Life, per_square_km), "How many");
    name::<Life>(shape, "", field!(Life, when), "Only there when");
    name::<Life>(shape, "", field!(Life, waves), "Rounds");
    name::<Life>(
        shape,
        field!(Life, who),
        field!(LifeShare, when),
        "Only when",
    );
    rounds::<Life>(shape, field!(Life, waves));
    waits_to_be_added(shape, field!(Life, on_water), Value::Bool(true));
    add_mark(shape, field!(Life, when), SchemaMark::Part, true);
}

/// The words of the rounds that lie at `waves` of the shape of a `T`.
fn rounds<T>(shape: &mut Value, waves: &str) {
    name::<T>(shape, waves, field!(LifeWaves, waits), "Waits to be woken");
    name::<T>(shape, waves, field!(LifeWaves, pause), "Pause between");
    name::<T>(shape, waves, field!(LifeWaves, again), "When all are done");
    let ticked = [
        (field!(LifeWaves, waits), "until a step wakes it"),
        (field!(LifeWaves, again), "again and again"),
    ];
    for (field, says) in ticked {
        let mark = SchemaMark::Ticked;
        let found = schema::mark_field(shape, waves, &field[1..], mark, says.into());
        assert!(found, "no field {field} in the rounds");
    }
    let order = concat_path(waves, field!(LifeWaves, order));
    for (word, title) in [("listed", "In order"), ("random", "At random")] {
        let found = schema::call_plain_word(shape, &order, word, title);
        assert!(found, "the rounds take no turns {word}");
    }
    round::<T>(shape, &concat_path(waves, field!(LifeWaves, rounds)));
}

/// The words of the round that lies at `round` of the shape of a `T`.
fn round<T>(shape: &mut Value, round: &str) {
    name::<T>(shape, round, field!(LifeRound, count), "How many");
    name::<T>(shape, round, field!(LifeRound, at_once), "At once");
    name::<T>(
        shape,
        round,
        field!(LifeRound, when_started),
        "When it begins",
    );
    name::<T>(
        shape,
        round,
        field!(LifeRound, when_cleared),
        "When cleared",
    );
    let who = concat_path(round, field!(LifeRound, who));
    name::<T>(shape, &who, field!(LifeShare, when), "Only when");
}

fn place(shape: &mut Value) {
    name::<AreaPlace>(shape, "", field!(AreaPlace, shows_name), "Shown as");
    name::<AreaPlace>(shape, "", field!(AreaPlace, safe), "Safe ground");
    name::<AreaPlace>(shape, "", field!(AreaPlace, sounds), "Sound");
    name::<AreaPlace>(shape, "", field!(AreaPlace, inside), "Lies in");
    let shows = field!(AreaPlace, shows_name);
    word::<AreaPlace>(shape, shows, "border", "a border");
    word::<AreaPlace>(shape, shows, "dot", "a dot");
    word::<AreaPlace>(shape, shows, "sign", "a sign");
    let scatter = field!(AreaPlace, scatter);
    name::<AreaPlace>(
        shape,
        scatter,
        field!(Scatter, per_square_meter),
        "How thick",
    );
    let fog = field!(AreaPlace, fog);
    name::<AreaPlace>(shape, fog, field!(PlaceFog, sight), "One sees");
    name::<AreaPlace>(shape, fog, field!(PlaceFog, depth), "Height");
    name::<AreaPlace>(shape, fog, field!(PlaceFog, when), "Only when");
    let sounds = field!(AreaPlace, sounds);
    name::<AreaPlace>(shape, sounds, field!(SoundLoop, reach), "Carries");
    name::<AreaPlace>(shape, sounds, field!(SoundLoop, when), "Only when");
    // A panel shows no seed, and the forms hide a field by no other mark.
    mark_under(
        shape,
        "/properties/scatter",
        field!(Scatter, seed),
        SchemaMark::Identity,
    );
    add_mark(shape, field!(AreaPlace, name), SchemaMark::Part, true);
    waits_to_be_added(shape, field!(AreaPlace, safe), Value::Bool(true));
    waits_to_be_added(shape, field!(AreaPlace, inside), Value::from("none"));
}

fn building(shape: &mut Value) {
    name::<Building>(shape, "", field!(Building, building), "Kind");
    name::<Building>(shape, "", field!(Building, turn), "Facing");
    name::<Building>(
        shape,
        "",
        field!(Building, base),
        "Height of its ground floor",
    );
    name::<Building>(shape, "", field!(Building, roof), "A roof of its own");
    name::<Building>(shape, "", field!(Building, roof_turns), "Turn the roof");
    add_mark(shape, field!(Building, base), SchemaMark::Part, true);
    waits_to_be_added(shape, field!(Building, roof_turns), Value::from(1));
}

fn name<T>(shape: &mut Value, of: &str, field: &str, title: &str) {
    let name = field.trim_start_matches('/');
    assert!(
        schema::call_field(shape, of, name, title),
        "{} has no field {name} at {of:?}",
        type_name::<T>()
    );
}

fn word<T>(shape: &mut Value, of: &str, word: &str, title: &str) {
    assert!(
        schema::call_word(shape, of, word, title),
        "{} lists no {word} at {of:?}",
        type_name::<T>()
    );
}

fn concat_path(of: &str, field: &str) -> String {
    format!("{of}{field}")
}

/// Has the field `field` of the shape wait under *Add*, and come as `start` when it is added.
fn waits_to_be_added(shape: &mut Value, field: &str, start: Value) {
    add_mark(shape, field, SchemaMark::Part, true);
    add_mark(shape, field, SchemaMark::Start, start);
}

fn add_mark(shape: &mut Value, field: &str, mark: SchemaMark, value: impl Into<Value>) {
    let held = shape.pointer_mut(&format!("/properties{field}"));
    mark.put(
        held.expect("a field that was just named or is one of the type"),
        value,
    );
}

fn mark_under(shape: &mut Value, under: &str, field: &str, mark: SchemaMark) {
    let found = each_field(shape.pointer_mut(under), &field[1..], &mut |held| {
        mark.put(held, true);
    });
    assert!(found, "no field {field} under {under}");
}

fn unmark(shape: &mut Value, under: &str, field: &str, mark: SchemaMark) {
    let found = each_field(shape.pointer_mut(under), &field[1..], &mut |held| {
        if let Some(held) = held.as_object_mut() {
            held.remove(mark.key());
        }
    });
    assert!(found, "no field {field} under {under}");
}

/// Changes every field called `name` within `shape`, however deep it lies: whether there was one.
fn each_field(shape: Option<&mut Value>, name: &str, change: &mut dyn FnMut(&mut Value)) -> bool {
    let mut found = false;
    match shape {
        Some(Value::Object(held)) => {
            for (key, inner) in held {
                if key == "properties"
                    && let Some(field) = inner.get_mut(name)
                {
                    change(field);
                    found = true;
                }
                found |= each_field(Some(inner), name, change);
            }
        }
        Some(Value::Array(items)) => {
            for item in items {
                found |= each_field(Some(item), name, change);
            }
        }
        _ => {}
    }
    found
}
