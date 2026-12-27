//! What is built, as it stands: a piece of a wall, a floor, a way or a house of its kind, and for a
//! material the things that are made of it.

use engine::core::content::{Content, ContentFile, fields_file, table_of};
use engine::core::math::Pos;
use engine::core::units::{Degrees, Meters};
use engine::field;
use engine::systems::area::material::MaterialDef;
use engine::systems::area::prop::PropDef;
use engine::systems::area::{BUILT_STAGE, BuiltKind, Pictured, SAMPLE_FACE};
use engine::systems::build::{self, BuildingDef, BuildingPart, FloorDef, Roof, RoofShape, WallDef};
use engine::systems::way::WayDef;
use ui::egui::{Ui, Vec2};
use ui::field::{self, Choice};
use ui::{form, sheet, theme};

use super::grounds::{lights, looking_down_on, stand, turntable};
use crate::app::Editor;
use crate::forms::PageTerms;
use crate::landing::PagePlace;
use crate::names::title_of_file;
use crate::project::Project;
use crate::project::files::content_holding;
use crate::views::area::camera::OrbitCamera;
use crate::views::not_shown;
use crate::views::stage;

pub(super) fn show(editor: &mut Editor, ui: &mut Ui, table: &str, key: &str) {
    let Some(content) = editor.loaded() else {
        not_shown(editor, ui, key);
        return;
    };
    let shown = match table {
        MaterialDef::TABLE => made_of(editor, ui, key),
        _ => Some(key.to_owned()),
    };
    let Some(shown) = shown else {
        ui.label(theme::muted("Nothing is made of it yet"));
        return;
    };
    let Some(pictured) = pictured(&content, &shown) else {
        not_shown(editor, ui, &shown);
        return;
    };
    lights(editor, ui);
    let middle = Pos::new(
        f64::from(BUILT_STAGE.width) / 2.0,
        f64::from(BUILT_STAGE.height) / 2.0,
    );
    let camera = match pictured {
        Pictured::Prop(_) => looking_down_on(stage::center(), 5.0),
        Pictured::Built(BuiltKind::Building(_)) => facing(middle),
        Pictured::Built(BuiltKind::Way(way)) if way.get(&content).is_steps() => OrbitCamera {
            pitch: STEPS_PITCH.radians(),
            lift: Meters(SAMPLE_FACE.0 / 2.0),
            ..looking_down_on(middle, STEPS_SEEN)
        },
        Pictured::Built(BuiltKind::Way(_)) => looking_down_on(middle, 14.0),
        _ => looking_down_on(middle, 11.0),
    };
    let width = ui.available_width();
    let view_key = format!("preview:{shown}");
    let turntable = turntable(
        editor,
        ui,
        view_key,
        Vec2::new(width, (width * 0.7).min(420.0)),
        camera,
        pictured,
    );
    let Some(turntable) = turntable else {
        return;
    };
    let pressed = if table == BuildingDef::TABLE {
        form::hint(ui, "A click on a part opens its row");
        let press = turntable
            .response
            .clicked()
            .then(|| turntable.response.interact_pointer_pos());
        press.flatten().and_then(|at| {
            let ray = turntable.canvas.origin().ray(turntable.canvas.ray(at));
            build::part_pointed_at(&content, &turntable.picture, ray)
        })
    } else {
        None
    };
    stand(editor, ui, turntable);
    if let Some(part) = pressed {
        let place = PagePlace {
            file: fields_file(key),
            pointer: row_of(part),
        };
        editor.open_at(&place, false);
    }
}

/// What the page of the building at `key` knows of its fields by the roof it has.
pub(super) fn terms_of(project: &Project, key: &str) -> PageTerms {
    let mut terms = PageTerms::default();
    if let Ok(building) = project.read::<BuildingDef>(key) {
        let barred = span_barred(&building.roof, field!(BuildingDef, roof));
        terms.barred_within.extend(barred);
    }
    terms
}

/// The span of `roof`, whose fields stand at `at` of a page, with why it can have none.
pub(crate) fn span_barred(roof: &Roof, at: &str) -> Option<(String, String)> {
    let why = "Only a gable roof has a ridge to span under";
    (roof.shape != RoofShape::Gable)
        .then(|| (format!("{at}{}", field!(Roof, span)), why.to_owned()))
}

/// Where a building's file says what `part` of it is.
fn row_of(part: BuildingPart) -> String {
    let within = |list: &str, index: usize| format!("{list}/{index}");
    match part {
        BuildingPart::Wall(index) => within(field!(BuildingDef, walls), index),
        BuildingPart::Dressing(index) => within(field!(BuildingDef, dressing), index),
        BuildingPart::Inner => field!(BuildingDef, inner).to_owned(),
        BuildingPart::Floor => field!(BuildingDef, floor).to_owned(),
        BuildingPart::Door => field!(BuildingDef, door).to_owned(),
        BuildingPart::Windows => field!(BuildingDef, windows).to_owned(),
        BuildingPart::Posts => field!(BuildingDef, posts).to_owned(),
        BuildingPart::Roof => field!(BuildingDef, roof).to_owned(),
        BuildingPart::Gable => field!(BuildingDef, roof.gable).to_owned(),
    }
}

/// A camera before the house whose middle stands at `at`, low enough to see its walls, its door and
/// its windows under its roof.
fn facing(at: Pos<Meters>) -> OrbitCamera {
    OrbitCamera {
        yaw: HOUSE_YAW.radians(),
        pitch: HOUSE_PITCH.radians(),
        lift: HOUSE_MIDDLE,
        ..looking_down_on(at, HOUSE_SEEN)
    }
}

const HOUSE_YAW: Degrees = Degrees(35.0);
const HOUSE_PITCH: Degrees = Degrees(16.0);
/// How high the middle of a house of two storeys and its roof lies.
const HOUSE_MIDDLE: Meters = Meters(4.5);
const HOUSE_SEEN: f64 = 18.0;

const STEPS_PITCH: Degrees = Degrees(22.0);
const STEPS_SEEN: f64 = 6.0;

/// The sample of the thing at `path`, once the game loaded it.
fn pictured(content: &Content, path: &str) -> Option<Pictured> {
    let built = match table_of(path)? {
        PropDef::TABLE => return content.by_path::<PropDef>(path).map(Pictured::Prop),
        WallDef::TABLE => BuiltKind::Wall(content.by_path::<WallDef>(path)?),
        FloorDef::TABLE => BuiltKind::Floor(content.by_path::<FloorDef>(path)?),
        WayDef::TABLE => BuiltKind::Way(content.by_path::<WayDef>(path)?),
        BuildingDef::TABLE => BuiltKind::Building(content.by_path::<BuildingDef>(path)?),
        _ => return None,
    };
    Some(Pictured::Built(built))
}

/// The things made of the material at `key` to pick one by: the one picked, the first
/// until then.
fn made_of(editor: &mut Editor, ui: &mut Ui, key: &str) -> Option<String> {
    let project = editor.project.as_ref()?;
    let mut things: Vec<String> = Vec::new();
    for usage in project.usages.of_content(key) {
        let thing = content_holding(&usage.file).filter(|thing| {
            let shows = [
                PropDef::TABLE,
                WallDef::TABLE,
                FloorDef::TABLE,
                WayDef::TABLE,
                BuildingDef::TABLE,
            ];
            table_of(thing).is_some_and(|table| shows.contains(&table))
        });
        if let Some(thing) = thing.filter(|thing| things.iter().all(|known| known != thing)) {
            things.push(thing.to_owned());
        }
    }
    let state = &mut editor.views.preview.made_of;
    let stands =
        (state.as_ref()).and_then(|picked| things.iter().position(|thing| thing == picked));
    sheet::section(ui, "made of it");
    let titles: Vec<String> = things.iter().map(|thing| title_of_file(thing)).collect();
    let choices: Vec<Choice> = titles
        .iter()
        .map(|title| Choice { title, about: None })
        .collect();
    let picked = stands.or((!things.is_empty()).then_some(0));
    if let (_, Some(at)) = field::kinds(ui, "Made of it", &choices, picked) {
        *state = Some(things[at].clone());
    }
    (state.clone())
        .filter(|picked| things.contains(picked))
        .or_else(|| things.first().cloned())
}
