//! The game's day in the editor: the rows its times of day are edited on, the picker that names
//! one, the strip that plots what follows the sky over a day, and where content names a time.

use std::collections::BTreeMap;
use std::sync::Arc;

use engine::core::content::{
    AssetKind, Content, ContentFile, FolderReader, ImageRef, SchemaMark, fields_file,
};
use engine::core::math::Rgb;
use engine::core::units::{DayHours, HourOfDay};
use engine::systems::GameSettings;
use engine::systems::area::group::GroupDef;
use engine::systems::area::scene::{self, SceneNode};
use engine::systems::area::sky::{Sky, SkyCondition};
use engine::systems::area::{AreaDef, DayCycle, TimeOfDay, TimeOfDayName, Weather};
use serde_json::Value;
use ui::egui::{self, Id, Sense, Ui, UiBuilder};
use ui::input::{InputField, NumberField};
use ui::timespans::Timespan;
use ui::{chip, controls, day_strip, draft, form, list_row, menu, theme};

use crate::forms::{self, FormAction, FormChange, FormCx};
use crate::picker;
use crate::project::files::content_of;
use crate::project::{ContentEdit, Project, file_pointer, scene_file};
use crate::schema;

/// The hours of a day, as the track and the strips run.
const DAY: std::ops::RangeInclusive<f32> = 0.0..=24.0;
/// How many times an hour a strip asks what it plots.
const PER_HOUR: usize = 4;

/// The game's times of day in the order of their hours: each named, set to its hour and given its
/// look where it stands.
pub(crate) fn times(
    ui: &mut Ui,
    cx: &mut FormCx,
    times: &mut Vec<TimeOfDay>,
    path: &str,
) -> FormChange {
    let mut changed = FormChange::default();
    let mut remove = None;
    let one = times.len() == 1;
    for at in 0..times.len() {
        let pointer = format!("{path}/{at}");
        let row = ui.horizontal(|ui| {
            look(ui, cx, &mut times[at], &pointer, &mut changed);
            let id = ui.id().with((path, at, "name"));
            let called = times[at].name.0.clone();
            let typed = draft::drafted(ui, id, &called, |ui, text| {
                InputField::new(text).width(NAME).show(ui)
            });
            let typed = typed.map(|typed| typed.trim().to_owned());
            if let Some(typed) = typed.filter(|typed| !typed.is_empty() && *typed != called) {
                if times.iter().any(|time| time.name.0 == typed) {
                    cx.state.status = vec![format!("A time of day is called {typed} already")];
                } else {
                    times[at].name = TimeOfDayName(typed);
                    changed = FormChange::at(path);
                }
            }
            ui.label(theme::muted("from"));
            let number = NumberField::new((path, at, "from"), &mut times[at].from.0);
            if number.range(DAY).unit("h").width(HOUR).show(ui) {
                changed = FormChange::at(path);
            }
            let cross = format!("Remove {called}: its hours go to the time before");
            if !one && controls::remove(ui, &cross).clicked() {
                remove = Some(at);
            }
        });
        cx.drawn(ui, &pointer, row.response.rect);
    }
    if let Some(at) = remove {
        times.remove(at);
        changed = FormChange::at(path);
    }
    if list_row::adder(ui, true, "Time").clicked() {
        let added = added_time(times);
        let name = added.name.clone();
        times.push(added);
        in_order(times);
        let at = times.iter().position(|time| time.name == name);
        cx.come_to(&format!("{path}/{}", at.unwrap_or_default()));
        changed = FormChange::at(path);
    }
    if changed.is_some() {
        in_order(times);
    }
    changed
}

const NAME: f32 = 150.0;
const HOUR: f32 = 84.0;

fn in_order(times: &mut [TimeOfDay]) {
    times.sort_by(|one, other| one.from.0.total_cmp(&other.from.0));
}

/// The picture of `time`, which opens to what shows it, how slowly it comes on and what follows
/// it.
fn look(ui: &mut Ui, cx: &mut FormCx, time: &mut TimeOfDay, path: &str, changed: &mut FormChange) {
    let ctx = ui.ctx().clone();
    let icon = icon_of(cx, &ctx, &time.icon);
    let (rect, response) =
        ui.allocate_exact_size(egui::Vec2::splat(controls::CONTROL_HEIGHT), Sense::click());
    let name = format!("How {} is shown", time.name.0);
    response.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, &name));
    ui.painter()
        .rect_filled(rect, 4.0, egui::Color32::from(time.color));
    if let Some(icon) = icon {
        egui::Image::new((icon, rect.shrink(3.0).size())).paint_at(ui, rect.shrink(3.0));
    }
    let response = response
        .on_hover_cursor(egui::CursorIcon::PointingHand)
        .on_hover_text("Its picture, its colour and how slowly it comes on");
    menu::card(&response, LOOK).show(|ui| {
        let mut file = time.icon.path();
        form::kv(ui, "Picture", |ui| {
            let at = format!("{path}/icon");
            if picker::asset_of(ui, cx, AssetKind::Image, &mut file, &at) {
                time.icon = ImageRef::new(file);
                *changed = FormChange::at(path);
            }
        });
        form::kv(ui, "Colour", |ui| {
            *changed |= forms::of_type(ui, cx, &mut time.color, &format!("{path}/color"));
        });
        form::kv(ui, "Comes on over", |ui| {
            let eases = NumberField::new((path, "eases"), &mut time.eases.0);
            if eases.range(DAY).unit("h").width(HOUR).show(ui) {
                *changed = FormChange::at(path);
            }
        });
        followers(ui, cx, &time.name);
    });
}

const LOOK: f32 = 320.0;

/// A time that begins in the middle of the longest stretch no time divides, shown as the one it
/// divides is.
fn added_time(times: &[TimeOfDay]) -> TimeOfDay {
    let hours = *DAY.end();
    let lasts = |at: usize| {
        let until = times[(at + 1) % times.len()].from.0;
        match (until - times[at].from.0).rem_euclid(hours) {
            0.0 => hours,
            lasts => lasts,
        }
    };
    let longest = (0..times.len()).max_by(|one, other| lasts(*one).total_cmp(&lasts(*other)));
    let divided = longest.map(|at| (&times[at], lasts(at)));
    let from = divided.map_or(0.0, |(time, lasts)| {
        ((time.from.0 + lasts / 2.0) * 2.0).round() / 2.0 % hours
    });
    TimeOfDay {
        name: unused_name(times),
        from: HourOfDay(from),
        eases: DayHours(0.0),
        color: divided.map_or(Rgb::WHITE, |(time, _)| time.color),
        icon: divided.map_or_else(
            || ImageRef::new(String::new()),
            |(time, _)| time.icon.clone(),
        ),
    }
}

/// What the game's settings call its times of day.
pub(crate) fn times_of_the_game(project: &Project) -> Vec<String> {
    let settings = project.settings().ok();
    let day = settings.and_then(|settings| settings.daylight.clone());
    let times = day.map(|day| day.times).unwrap_or_default();
    times.into_iter().map(|time| time.name.0).collect()
}

/// One of the game's times of day, picked among them by their marks and hours.
pub(crate) fn pick_time(
    ui: &mut Ui,
    cx: &mut FormCx,
    time: &mut TimeOfDayName,
    path: &str,
) -> FormChange {
    let times = cx
        .project
        .settings()
        .ok()
        .and_then(|settings| settings.daylight.clone())
        .map(|cycle| cycle.times)
        .unwrap_or_default();
    let ctx = ui.ctx().clone();
    let mut changed = FormChange::default();
    let known = times.iter().any(|known| known.name == *time);
    let shown = if known {
        egui::RichText::new(&time.0)
    } else {
        theme::warn(&time.0)
    };
    controls::combo(ui.id().with(path).with("time"))
        .selected_text(shown)
        .show_ui(ui, |ui| {
            if times.is_empty() {
                form::hint(ui, "The game's settings name no times of day.");
            }
            for (at, known) in times.iter().enumerate() {
                let until = times[(at + 1) % times.len()].from.0;
                let text = format!("{} · {} to {}", known.name.0, known.from.0, until);
                let icon = icon_of(cx, &ctx, &known.icon);
                let row = ui
                    .scope_builder(UiBuilder::new().sense(Sense::click()), |ui| match icon {
                        Some(icon) => chip::emblem(ui, text, known.color.into(), icon),
                        None => chip::swatch(ui, text, known.color.into()),
                    })
                    .response
                    .on_hover_cursor(egui::CursorIcon::PointingHand);
                if row.clicked() {
                    *time = known.name.clone();
                    changed = FormChange::at(path);
                    ui.close();
                }
            }
        });
    changed
}

/// How much of what follows `when` is there through a day, plotted over the game's times of day
/// under a calm sky; and a word when it never or always is, which is seldom meant.
pub(crate) fn strip(ui: &mut Ui, cx: &mut FormCx, when: &SkyCondition) {
    let Some(content) = cx.content.clone() else {
        return;
    };
    let Some(cycle) = daylight(&content) else {
        return;
    };
    let spans = timespans_of(&cycle.times);
    match shares(&content, when) {
        Ok(shares) => {
            day_strip::day_strip(ui, DAY, &spans, |hour| {
                let at = (hour * PER_HOUR as f32).round() as usize;
                shares[at.min(shares.len() - 1)]
            });
            if shares.iter().all(|share| *share <= 0.0) {
                form::hint(ui, "Never holds: nothing follows it at any hour.");
            } else if shares.iter().all(|share| *share >= 1.0) {
                form::hint(ui, "Always holds: the same as leaving it empty.");
            }
        }
        Err(fault) => form::error_line(ui, Some(fault.as_str())),
    }
}

/// Where a content file names a time of day.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct TimeUse {
    pub file: String,
    pub pointer: String,
    pub time: TimeOfDayName,
}

/// Everywhere the project's content names a time of day, found by the mark such a field
/// carries in its schema.
pub(crate) fn uses(project: &Project) -> Vec<TimeUse> {
    let shapes = &project.shapes;
    let reader = project.reader();
    let mut uses = Vec::new();
    for (table, shape) in &shapes.tables {
        for path in project.files.paths_of(table) {
            let file = fields_file(&path);
            if let Some(json) = project.files.json(&file) {
                uses.extend(named_in(&reader, &file, "", &shape.shape, &json));
            }
            let area = (table == AreaDef::TABLE)
                .then(|| project.read_so_far::<AreaDef>(&path))
                .flatten();
            let group = (table == GroupDef::TABLE)
                .then(|| project.read::<GroupDef>(&path).ok())
                .flatten();
            let nodes: &[SceneNode] = match (&area, &group) {
                (Some(area), _) => &area.scene,
                (_, Some(group)) => &group.children,
                _ => &[],
            };
            let file = scene_file(&path);
            scene::walk(nodes, &mut |pointer, node, _| {
                if let SceneNode::Module(node) = node
                    && let Ok(json) = reader.to_json(node)
                {
                    uses.extend(named_in(
                        &reader,
                        &file,
                        &file_pointer(&path, pointer),
                        &shapes.scene_module,
                        &json,
                    ));
                }
            });
        }
    }
    uses
}

/// Carries a change of the settings' times of day, from `before` to `after`, into everything
/// that names one: a time renamed is renamed there, and what followed a time taken away follows
/// the one before it. Answers how many places `edit` changes for it.
pub fn carry_names(
    project: &Project,
    edit: &mut ContentEdit,
    before: &[TimeOfDay],
    after: &[TimeOfDay],
) -> usize {
    let gone: Vec<&TimeOfDay> = before
        .iter()
        .filter(|time| !after.iter().any(|kept| kept.name == time.name))
        .collect();
    let came: Vec<&TimeOfDay> = after
        .iter()
        .filter(|time| !before.iter().any(|known| known.name == time.name))
        .collect();
    let (old, new) = match (
        gone.as_slice(),
        came.as_slice(),
        after.len() + 1 == before.len(),
    ) {
        ([old], [new], false) => (&old.name, new.name.clone()),
        ([old], [], true) => {
            let at = before
                .iter()
                .position(|time| time.name == old.name)
                .unwrap_or(0);
            let Some(heir) = after.get((at + after.len()).saturating_sub(1) % after.len().max(1))
            else {
                return 0;
            };
            (&old.name, heir.name.clone())
        }
        _ => return 0,
    };
    uses(project)
        .into_iter()
        .filter(|named| named.time == *old)
        .filter(|named| {
            edit.update_at(
                project,
                &named.file,
                &named.pointer,
                |time: &mut TimeOfDayName| {
                    *time = new.clone();
                },
            )
            .is_ok()
        })
        .count()
}

/// Where `json`, a value of the type whose schema is `root` kept at `prefix` in `file`, names a
/// time of day.
fn named_in(
    reader: &FolderReader,
    file: &str,
    prefix: &str,
    root: &Value,
    json: &Value,
) -> Vec<TimeUse> {
    schema::marked_fields(root, json, SchemaMark::TimeOfDay)
        .into_iter()
        .filter_map(|pointer| {
            let time = reader.from_json(json.pointer(&pointer)?).ok()?;
            Some(TimeUse {
                file: file.to_owned(),
                pointer: format!("{prefix}{pointer}"),
                time,
            })
        })
        .collect()
}

/// How much of what follows `when` is there at each step of a day in a game of `content`, under
/// a calm sky.
fn shares(content: &Content, when: &SkyCondition) -> Result<Vec<f32>, String> {
    let steps = 24 * PER_HOUR;
    let skies = (0..=steps).map(|step| Sky {
        hour: Some(HourOfDay::wrapped(step as f32 / PER_HOUR as f32)),
        weather: Weather::default(),
        rain: 0.0,
    });
    when.through(content, skies)
        .map_err(|fault| fault.to_string())
}

fn daylight(content: &Content) -> Option<&DayCycle> {
    content.try_built::<GameSettings>()?.daylight.as_ref()
}

/// The day's times as spans of its 24 hours.
fn timespans_of(times: &[TimeOfDay]) -> Vec<Timespan> {
    times
        .iter()
        .map(|time| Timespan {
            from: time.from.0,
            eases: time.eases.0,
            color: time.color.into(),
        })
        .collect()
}

fn icon_of(cx: &mut FormCx, ctx: &egui::Context, icon: &ImageRef) -> Option<egui::TextureId> {
    cx.state
        .thumbnails
        .image(ctx, cx.files, &icon.path())
        .map(|thumb| thumb.texture.id())
}

/// A name no time of the day has yet.
fn unused_name(times: &[TimeOfDay]) -> TimeOfDayName {
    (1..)
        .map(|n| TimeOfDayName(format!("Time {n}")))
        .find(|name| times.iter().all(|time| time.name != *name))
        .expect("some name is unused")
}

/// What follows the time of day `time`, file by file, each opened by a click.
fn followers(ui: &mut Ui, cx: &mut FormCx, time: &TimeOfDayName) {
    let revision = cx.files.revision();
    let id = Id::new("day::uses");
    let cached = ui
        .ctx()
        .data(|data| data.get_temp::<Arc<(u64, Vec<TimeUse>)>>(id))
        .filter(|cached| cached.0 == revision);
    let found = cached.unwrap_or_else(|| {
        let found = Arc::new((revision, uses(cx.project)));
        ui.ctx()
            .data_mut(|data| data.insert_temp(id, found.clone()));
        found
    });
    let mut by_file: BTreeMap<&str, usize> = BTreeMap::new();
    for named in found.1.iter().filter(|named| named.time == *time) {
        *by_file.entry(named.file.as_str()).or_default() += 1;
    }
    let places: usize = by_file.values().sum();
    form::section_count(ui, &format!("Follows {}", time.0), places);
    if by_file.is_empty() {
        form::hint(ui, "Nothing follows this time of day yet.");
    }
    for (file, count) in by_file {
        let Some((table, path)) = content_of(file) else {
            continue;
        };
        let shown = format!("{} · {count}", crate::tabs::shown_path(path));
        if ui
            .link(shown)
            .on_hover_text(format!("Open the {table}"))
            .clicked()
        {
            cx.actions.push(FormAction::OpenRow {
                table: table.to_owned(),
                key: path.to_owned(),
            });
        }
    }
}
