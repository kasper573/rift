//! The default files of the games tests declare: of each type only the values the loader asks of
//! one, so what a test leaves out is still missing where it matters.

use std::collections::BTreeMap;
use std::sync::Arc;

use engine::core::audio::Hearing;
use engine::core::babble::{Semitones, Speech, SpeechGaps, VoiceShift};
use engine::core::content::{RULES_FILE, SETTINGS, parent_of, table_of, without_extension};
use engine::core::math::Rgb;
use engine::core::render::{
    CameraFraming, ClearingLook, CloudLook, LightLook, Look, PictureGrade, SkyLook, SurfaceFinish,
    Zooms,
};
use engine::core::text::{
    CapLettering, CharactersPerSecond, Lettering, ShakeLettering, Swing, Typing, WhisperLettering,
};
use engine::core::units::{Degrees, Meters, MetersPerSec, Radians, RadiansPerSec, Seconds, Stops};
use serde_json::{Value, json};

use crate::HEIGHTS;
use crate::game::{character_stats, path, stats};
use crate::interface::mark;

type Files = BTreeMap<String, Arc<[u8]>>;

/// The fields of the default file of the type `table`, for a game of `files`: where a default names
/// a file, it is the first of its type the game holds.
pub fn of(table: &str, files: &Files) -> Option<Value> {
    let first = |named: &str| {
        files
            .keys()
            .flat_map(|file| {
                let named = without_extension(file).unwrap_or(file);
                [named, parent_of(file)]
            })
            .find(|file| table_of(file) == Some(named))
            .map_or_else(|| path(named, "missing"), str::to_owned)
    };
    Some(match table {
        SETTINGS => settings(first("area"), first("class")),
        "messages" => {
            serde_json::from_str(include_str!("messages.json")).expect("the catalog is json")
        }
        "area" => json!({
            "relief": { "lowest": HEIGHTS.lowest, "highest": HEIGHTS.highest },
            "steepest_walk": 38.0,
            "terrains": { "0": first("terrain") },
            "light": {
                "sun": null,
                "dome": null,
                "ambient": [98, 122, 160],
                "grade": { "color": [255, 255, 255], "strength": 0.0 },
                "moist_scatter": 0.5,
            },
            "weather": first("weather"),
            "map_detail": 2.0,
        }),
        "building" => json!({
            "walls": [first("wall")],
            "inner": first("wall"),
            "floor": first("floor"),
            "roof": {
                "shape": "flat",
                "material": first("material"),
                "thick": 0.2,
                "trim": { "board": 0.2 },
            },
            "door": first("prop"),
            "windows": { "apart": 3.0, "up": 0.9 },
            "stairs": { "width": 1.0 },
        }),
        "class" => json!({
            "xp": [0],
            "skill_points": [0],
            "backdrop_frame": [0.0, 0.0, 100.0, 100.0],
        }),
        "item" => json!({ "rarity": "plain", "sounds": "quiet", "used_up": false }),
        "liquid" => json!({
            "drawn_by": { "shader": first("shader") },
            "footstep": first("sound"),
            "wading": { "slowest": 0.45, "deepest": 1.0, "too_deep": 1.4 },
        }),
        "npc" => json!({
            "stats": stats(1.0),
            "leash": 8.0,
            "voice": { "pitch": 1.0, "range": 1.0, "pace": 11.0, "volume": 0.2 },
        }),
        "prop" => json!({ "shadow": true, "stands": "ground" }),
        "quest" => json!({ "category": "Side" }),
        "recipe_book" => json!({ "mark": first_mark(files), "work": first_word("work", files) }),
        "effect" => json!({ "lasts": 1.0 }),
        "sound" => json!({ "volume": 1.0, "pitch": 1.0 }),
        "shop" => json!({ "mark": first_mark(files), "buys_back": 12 }),
        "skill" => json!({ "target": "self", "points": [1] }),
        "status_effect" => json!({}),
        "terrain" => json!({}),
        "wall" => json!({
            "height": 3.0,
            "stops": "everything",
            "cap": { "thick": 0.14 },
            "frame": { "beam": 0.22, "proud": 0.04 },
        }),
        "weather" => json!({ "spells": [{ "name": "Calm" }], "turns": 1.0 }),
        "way" => json!({ "steepest": 30.0, "shoulder": 1.0 }),
        "floor" => json!({ "thick": 0.2 }),
        "material" => json!({ "tile": 2.0 }),
        "body" => json!({
            "plays": {},
            "eases": {
                "turn": 0.12, "crossfade": 0.1, "rest": 0.4, "shift": 0.6, "clasp": 0.15,
                "carry": 0.25,
            },
            "feet": {
                "stride": 0.45, "lift": 0.12, "step": 0.2, "settle": 0.12, "rise": 0.5,
                "pitch": 0.5, "roll": 0.0, "lead": 0.5,
            },
            "squash": { "by_speed": 0.08, "on_step": 0.25, "ease": 0.15, "most": 0.6 },
            "ridden": { "reach": 4.0, "barred": "refuse" },
        }),
        _ => return None,
    })
}

/// The first mark a game of `files` declares.
fn first_mark(files: &Files) -> Value {
    let marks = "interface/marks/";
    let first = files
        .keys()
        .find_map(|file| file.strip_prefix(marks)?.strip_suffix(".png"));
    mark(first.unwrap_or("missing"))
}

/// The word of the first row the rules among `files` hold of the type `table`.
fn first_word(table: &str, files: &Files) -> Value {
    let rules = files.get(RULES_FILE).map_or_else(BTreeMap::new, |bytes| {
        serde_json::from_slice::<BTreeMap<String, Vec<Value>>>(bytes).expect("the rules are json")
    });
    let first = rules.get(table).and_then(|rows| rows.first());
    first.map_or_else(|| json!("missing"), |row| row["word"].clone())
}

/// Every setting a game can leave to its default ones, of a game that starts in `area` as `class`.
fn settings(area: String, class: String) -> Value {
    json!({
    "name": "Game",
    "start": { "area": area, "x": 1.0, "y": 1.0 },
    "sight": 24.0,
    "walk_destination_radius": 100.0,
    "walk_distance_cap": 200.0,
    "map_reaches": [16.0, 32.0, 64.0],
    "corpses_linger": 5.0,
    "respawn": 300.0,
    "reach": { "talk": 2.0, "use": 1.5 },
    "claims_last": 60.0,
    "resistance": { "cap": 0.75, "floor": -1.0, "told_from": 0.15 },
    "damage_numbers": [
        { "from": 0.0, "size": 30.0, "dealt": [255, 255, 255], "taken": [226, 60, 52] },
        { "from": 25.0, "size": 40.0, "dealt": [255, 200, 60], "taken": [226, 60, 52] },
    ],
    "vital_bars": {
        "health": {
            "own": { "from": [46, 158, 91], "to": [46, 158, 91] },
            "enemies": { "from": [194, 31, 58], "to": [194, 31, 58] },
            "allies": { "from": [44, 111, 214], "to": [44, 111, 214] },
        },
        "mana": { "from": [116, 159, 230], "to": [46, 92, 165] },
        "lost": { "from": [239, 125, 117], "to": [232, 70, 58] },
        "shield": [
            { "at": 0.0, "color": [251, 252, 254] },
            { "at": 1.0, "color": [221, 227, 234] },
        ],
        "health_per_mark": 10.0,
        "marks_per_bold": 5,
    },
    "armor": { "half_at": 50.0 },
    "slots": { "bag": 25, "hotbar": 40, "quest_log": 20 },
    "mail": {
        "inbox": 20, "attachments": 6, "title_length": 60, "notice_title_length": 25, "text_length": 1000, "a_minute": 6
    },
    "drops": {
        "last": 120.0,
        "scatter": 1.0,
        "pickup_reach": 1.0,
        "click_reach": 0.5,
        "outline": 2.0,
        "outline_hover": 3.0,
        "least_size": 0.3,
        "fades_for": 10.0,
        "names_reach": 12.0,
        "names_shown": 24,
        "effects_shown": 6,
    },
    "cards": {
        "tilt": 4.0,
        "settles_in": 0.25,
        "eye": 1.5,
        "lamp": {
            "across": 0.7,
            "down": 0.1,
            "height": 0.6,
            "color": [255, 255, 255],
            "strength": 0.25,
        },
    },
    "reading": { "glance": 2.0, "per_word": 0.3 },
    "notices": {
        "pops_last": 1.0,
        "intro_after": 0.3,
        "feed_rows": 5,
        "budget": { "burst": 10.0, "refill_per_second": 2.0 },
    },
    "typing": typing(),
    "lettering": lettering(),
    "speech": speech(),
    "hearing": hearing(),
    "relations": {
        "characters": "ally",
        "characters_and_friendly": "neutral",
        "characters_and_hostile": "enemy",
        "friendly": "ally",
        "npcs_apart": "enemy",
    },
    "history": { "merges_within": 10.0, "kept": 500 },
    "unsaved_told_after": 3,
    "suggestions": 10,
    "search_letters": 2,
    "lingers_for": 0.0,
    "names": { "min": 2, "max": 16 },
    "player": {
        "classes": [class],
        "stats": character_stats(30.0),
        "regen": { "seconds": 1.0, "health": 0.0, "mana": 0.0 },
    },
    "requests": { "card_shows": 20.0, "new_accounts_accept": "everyone" },
    "chat": {
        "lines": 5,
        "within": 10.0,
        "kept_lines": 200,
        "name_colors": [[230, 120, 120], [120, 200, 230], [150, 220, 130]],
    },
    "look": look(),
    "dialogue_shots": {
        "shoulder": { "back": 1.6, "aside": 0.7, "up": 0.95, "aim": 0.75 },
        "participants": { "angle": 30.0, "pitch": 12.0, "cropped": 0.17, "margin": 0.08 },
    },
        })
}

/// How every test game types its lines out.
pub fn typing() -> Typing {
    Typing {
        pace: CharactersPerSecond(45.0),
        slowest: CharactersPerSecond(15.0),
        fastest: CharactersPerSecond(120.0),
        slow_by: 2.5,
    }
}

/// How every test game sets its styled text.
fn lettering() -> Lettering {
    let swing = |rate: f32, step: f32, reach: f32| Swing {
        rate: RadiansPerSec(rate),
        step: Radians(step),
        reach,
    };
    Lettering {
        whisper: WhisperLettering {
            size: 0.9,
            opacity: 0.7,
        },
        shout_size: 1.3,
        caps: CapLettering {
            size: 0.85,
            room: 0.3,
        },
        halo: 1.5,
        wave: swing(5.0, 0.8, 2.5),
        shake: ShakeLettering {
            across: swing(53.0, 7.1, 1.2),
            down: swing(47.0, 3.3, 1.2),
        },
        pulse: swing(3.0, 0.4, 0.05),
    }
}

/// How every test game's babbling voices speak.
pub fn speech() -> Speech {
    let shift = |lift: f32, loudness: f32| VoiceShift {
        lift: Semitones(lift),
        loudness,
    };
    Speech {
        gaps: SpeechGaps {
            word: Seconds(0.05),
            clause: Seconds(0.12),
            sentence: Seconds(0.24),
        },
        question_rise: Semitones(4.0),
        statement_fall: Semitones(-1.5),
        exclaimed: shift(1.5, 1.2),
        shout: shift(1.0, 1.35),
        whisper: shift(-1.0, 0.6),
        pitches: 9,
    }
}

/// How every test game is heard.
fn hearing() -> Hearing {
    Hearing {
        wide: Meters(12.0),
        deep: Meters(9.0),
        repeats_after: Seconds(0.1),
        glide: Seconds(0.75),
    }
}

/// The look every test game has.
pub fn look() -> Look {
    Look {
        camera: CameraFraming {
            fov: Degrees(32.0),
            pitch: Degrees(55.0),
            lowest_pitch: Degrees(5.0),
            highest_pitch: Degrees(75.0),
            turn_step: Degrees(45.0),
            tilt_step: Degrees(10.0),
            zooms: Zooms {
                close: Meters(18.0),
                middle: Meters(28.0),
                wide: Meters(40.0),
            },
            turn_ease: Seconds(0.1),
            zoom_ease: Seconds(0.2),
            shot_ease: Seconds(0.2),
        },
        picture: PictureGrade {
            bloom: 0.3,
            saturation: 0.88,
            exposure: Stops(1.85),
            void: Rgb([15, 17, 20]),
        },
        sky: SkyLook {
            air_per_metre: 10.0,
            dust: 1.0,
            far_ground: Rgb([104, 112, 92]),
            moisture_of_cloud: 0.3,
            sky_light: 0.3,
            sun_size: Degrees(0.53),
            moon_size: Degrees(3.0),
            moonlight: Rgb([158, 184, 255]),
            moon_share: 0.06,
            adapting: 0.5,
            most_adapted: Stops(1.0),
            dusk_begins: Degrees(6.0),
            night_falls: Degrees(-10.0),
            night_ambient: 0.12,
            cloud_dimming: 0.45,
        },
        clouds: CloudLook {
            height: Meters(150.0),
            looks_high: Meters(6000.0),
            speed: MetersPerSec(Meters(2.5)),
            fair_shade: 0.35,
            storm_shade: 0.9,
            clear_sky: 0.8,
            full_cover: 0.2,
            softness: 0.16,
        },
        light: LightLook {
            sun_lux: 2600.0,
            ambient_nits: 800.0,
        },
        materials: SurfaceFinish {
            roughness: 0.8,
            reflectance: 0.5,
            metal_roughness: 0.45,
            metallic: 0.7,
        },
        clearing: ClearingLook {
            fades: Seconds(0.2),
            radius: Meters(2.2),
        },
        presence_fades: Seconds(0.0),
    }
}
