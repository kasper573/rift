//! What the forms of a terrain, a liquid and a weather say in the editor's own words: what each
//! field and choice is called on screen, what is added by name and what it starts as, and what
//! no form shows.

use engine::core::content::{ContentFile, SchemaMark};
use engine::core::ground::Clumps;
use engine::core::math::Rgb;
use engine::core::render::world::terrain::{Mottle, WetLook};
use engine::core::units::{Meters, MetersPerSec, Seconds};
use engine::field;
use engine::systems::area::terrain::{
    Among, Blade, GroundPicture, GrownKind, GrowthLayer, KeepsTo, Litter, StandPatches, TerrainDef,
};
use engine::systems::area::weather::WeatherDef;
use engine::systems::liquid::{
    Immersion, LiquidDef, LiquidFlow, LiquidGlow, LiquidSounds, LiquidWading, Ripples, Underfoot,
};
use serde::Serialize;
use serde_json::Value;

use crate::schema;

/// Puts the editor's words on `shape`, the shape of the files of `table`.
pub(crate) fn put(table: &str, shape: &mut Value) {
    let mut words = ShapeWords { table, shape };
    match table {
        TerrainDef::TABLE => terrain(&mut words),
        LiquidDef::TABLE => liquid(&mut words),
        WeatherDef::TABLE => weather(&mut words),
        _ => {}
    }
}

fn terrain(words: &mut ShapeWords) {
    words.fields(
        "",
        &[
            (field!(TerrainDef, color), "Colour"),
            (field!(TerrainDef, footstep), "Footstep"),
            (field!(TerrainDef, wet), "Wet"),
            (field!(TerrainDef, picture), "Picture"),
            (field!(TerrainDef, mottle), "Patches of tone"),
            (field!(TerrainDef, silt), "Silt"),
            (field!(TerrainDef, sounds), "Sound"),
            (field!(TerrainDef, clumps), "Clumps"),
            (field!(TerrainDef, stands), "Stands"),
            (field!(TerrainDef, litter), "Litter"),
        ],
    );
    let litter = field!(TerrainDef, litter);
    let layers = [
        field!(TerrainDef, stands).to_owned(),
        format!("{litter}{}", field!(Litter, layers)),
    ];
    let clumps = Clumps {
        across: Meters(24.0),
        open: 0.5,
        rim: 0.0,
        seed: 0,
    };
    let patches = StandPatches {
        across: Meters(40.0),
        dominance: 4.0,
    };
    for layer in &layers {
        words.fields(
            layer,
            &[
                (field!(GrowthLayer, props), "Props"),
                (field!(GrowthLayer, blade), "Blades"),
                (field!(GrowthLayer, per_square_meter), "How thick"),
                (field!(GrowthLayer, size), "Size"),
                (field!(GrowthLayer, among), "Grows"),
                (field!(GrowthLayer, clumps), "Clumps of its own"),
                (field!(GrowthLayer, apart), "Room apart"),
                (field!(GrowthLayer, patches), "Patches"),
                (field!(GrowthLayer, wading), "Grows in shallows"),
                (field!(GrowthLayer, tint), "Tint"),
            ],
        );
        let kinds = format!("{layer}{}", field!(GrowthLayer, props));
        words.fields(&kinds, &[(field!(GrownKind, keeps_to), "Keeps to")]);
        words.choices(
            &format!("{kinds}{}", field!(GrownKind, keeps_to)),
            &[
                (KeepsTo::Anywhere, "Anywhere"),
                (KeepsTo::Heart, "The heart of the clumps"),
                (KeepsTo::Edge, "The edge of the clumps"),
            ],
        );
        words.choices(
            &format!("{layer}{}", field!(GrowthLayer, among)),
            &[
                (Among::Anywhere, "Anywhere"),
                (Among::Clumps, "In the clumps"),
                (Among::Glades, "In the glades"),
            ],
        );
        words.unsaid(layer, field!(GrowthLayer, seed));
        let own_clumps = format!("{layer}{}", field!(GrowthLayer, clumps));
        words.unsaid(&own_clumps, field!(Clumps, seed));
        words.starts(layer, field!(GrowthLayer, clumps), clumps);
        words.starts(layer, field!(GrowthLayer, patches), patches);
        words.starts(layer, field!(GrowthLayer, blade), BLADE);
    }
    // Only a stand keeps its kinds to the heart or the edge of the clumps.
    words.unsaid(
        &format!("{}{}", layers[1], field!(GrowthLayer, props)),
        field!(GrownKind, keeps_to),
    );
    words.fields(
        litter,
        &[
            (field!(Litter, sheet), "Sheet over the ground"),
            (field!(Litter, drawn_by), "Drawn by"),
        ],
    );
    words.unsaid(litter, field!(Litter, seed));
    words.unsaid(field!(TerrainDef, clumps), field!(Clumps, seed));
    words.starts("", field!(TerrainDef, clumps), clumps);
    let wet = WetLook {
        darkening: 0.6,
        roughness: 0.4,
    };
    words.starts("", field!(TerrainDef, wet), wet);
    words.marks("", field!(TerrainDef, wet), SchemaMark::Ready);
    words.marks("", field!(TerrainDef, silt), SchemaMark::Part);
    let mottle = Mottle {
        across: Meters(40.0),
        strength: 0.2,
    };
    words.starts("", field!(TerrainDef, mottle), mottle);
    words.starts(
        field!(TerrainDef, picture),
        field!(GroundPicture, tile),
        Meters(4.0),
    );
}

/// The blade a litter's layer of bare blades starts with.
pub(crate) const BLADE: Blade = Blade {
    width: Meters(0.03),
    height: Meters(0.3),
};

fn liquid(words: &mut ShapeWords) {
    words.fields(
        "",
        &[
            (field!(LiquidDef, color), "Colour"),
            (field!(LiquidDef, clarity), "Clarity"),
            (field!(LiquidDef, murk), "Murk"),
            (field!(LiquidDef, drawn_by), "Drawn by"),
            (field!(LiquidDef, viscosity), "How thick it is"),
            (field!(LiquidDef, flow), "Runs downhill"),
            (field!(LiquidDef, glow), "Glows"),
            (field!(LiquidDef, gives), "Gives a status"),
            (field!(LiquidDef, sounds), "Sound"),
            (field!(LiquidDef, rain), "Rain on it"),
            (field!(LiquidDef, snow), "Snow on it"),
            (field!(LiquidDef, floats), "Boats float"),
            (field!(LiquidDef, freezes), "Freezes"),
            (field!(LiquidDef, footstep), "Footstep"),
            (field!(LiquidDef, wading), "Wading"),
            (field!(LiquidDef, underfoot), "Underfoot"),
            (field!(LiquidDef, ripples), "Ripples"),
        ],
    );
    words.fields(
        field!(LiquidDef, wading),
        &[
            (field!(LiquidWading, slowest), "Slowest"),
            (field!(LiquidWading, deepest), "Slowest at"),
            (field!(LiquidWading, too_deep), "Too deep at"),
        ],
    );
    words.choices(
        field!(LiquidDef, underfoot),
        &[(Underfoot::Waded, "Waded"), (Underfoot::Solid, "Solid")],
    );
    words.fields(
        field!(LiquidDef, glow),
        &[(field!(LiquidGlow, color), "Colour")],
    );
    let glow = LiquidGlow {
        color: Rgb::WHITE,
        strength: 0.25,
    };
    words.starts("", field!(LiquidDef, glow), glow);
    let flow = LiquidFlow {
        pace: MetersPerSec(Meters(1.0)),
        carries: 0.0,
    };
    words.starts("", field!(LiquidDef, flow), flow);
    words.starts(
        field!(LiquidDef, gives),
        field!(Immersion, lasts),
        Seconds(1.0),
    );
    let sounds = LiquidSounds {
        still: None,
        running: None,
        reach: Meters(8.0),
    };
    words.starts("", field!(LiquidDef, sounds), sounds);
    let ripples = Ripples {
        speed: MetersPerSec(Meters(1.2)),
        lasts: Seconds(3.5),
        lasts_in_gale: Seconds(1.5),
        froth: Seconds(2.6),
        froths_at: MetersPerSec(Meters(4.0)),
    };
    words.starts("", field!(LiquidDef, ripples), ripples);
    for row in [
        field!(LiquidDef, viscosity),
        field!(LiquidDef, snow),
        field!(LiquidDef, floats),
    ] {
        words.marks("", row, SchemaMark::Part);
    }
}

fn weather(words: &mut ShapeWords) {
    words.fields(
        "",
        &[
            (field!(WeatherDef, spells), "Spells"),
            (field!(WeatherDef, rain), "Rain"),
            (field!(WeatherDef, snow), "Snow"),
            (field!(WeatherDef, lightning), "Lightning"),
            (field!(WeatherDef, turns), "How long it takes to turn"),
            (field!(WeatherDef, patches), "Patches"),
        ],
    );
    words.unsaid("", field!(WeatherDef, seed));
    words.marks("", field!(WeatherDef, patches), SchemaMark::Part);
}

/// The name of a field `field!` points at.
pub(crate) fn name_of(pointer: &'static str) -> &'static str {
    pointer.trim_start_matches('/')
}

struct ShapeWords<'s> {
    table: &'s str,
    shape: &'s mut Value,
}

impl ShapeWords<'_> {
    fn fields(&mut self, of: &str, called: &[(&'static str, &str)]) {
        for (field, title) in called {
            let found = schema::call_field(self.shape, of, name_of(field), title);
            self.must(found, of, field);
        }
    }

    fn choices<Word: Serialize>(&mut self, of: &str, called: &[(Word, &str)]) {
        for (word, title) in called {
            let word = serde_json::to_value(word).unwrap_or_default();
            let word = word.as_str().unwrap_or_default();
            let found = schema::call_word(self.shape, of, word, title);
            self.must(found, of, word);
        }
    }

    fn unsaid(&mut self, of: &str, field: &'static str) {
        let found = schema::leave_out(self.shape, of, name_of(field));
        self.must(found, of, field);
    }

    fn starts(&mut self, of: &str, field: &'static str, with: impl Serialize) {
        let with = serde_json::to_value(with).unwrap_or_default();
        let found = schema::mark_field(self.shape, of, name_of(field), SchemaMark::Start, with);
        self.must(found, of, field);
    }

    /// Marks a field with something that is so or isn't: how it is offered on its page.
    fn marks(&mut self, of: &str, field: &'static str, mark: SchemaMark) {
        let found = schema::mark_field(self.shape, of, name_of(field), mark, Value::Bool(true));
        self.must(found, of, field);
    }

    /// The shapes change only with the build, so a word that names nothing in them is a mistake
    /// in the lists above, found the first time the editor starts.
    fn must(&self, found: bool, of: &str, what: &str) {
        assert!(
            found,
            "the shape of {} holds no {what} at {of:?}",
            self.table
        );
    }
}
