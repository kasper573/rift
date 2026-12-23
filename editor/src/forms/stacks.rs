//! Things with how many of each, said and typed in a line: *2 Plank, 1 Coal*.

use serde_json::{Map, Value};
use ui::draft::draft_of;
use ui::egui::{self, Ui};
use ui::input::InputField;
use ui::menu;

use super::values::boxed;
use super::{FormChange, FormCx, name_in, names_like, thing_called};
use crate::project::Project;
use crate::schema::StackShape;

/// The most names offered to end the one being typed.
const OFFERED: usize = 6;

/// `value`, a list of stacks as `shape` has them, in a line.
pub(crate) fn said(project: &Project, shape: &StackShape, value: &Value) -> String {
    let stacks = value.as_array().into_iter().flatten();
    let said = stacks.map(|stack| {
        let count = stack.get(shape.count).and_then(Value::as_u64).unwrap_or(1);
        let key = stack.get(shape.thing).and_then(Value::as_str);
        let name = key.map_or_else(|| "?".to_owned(), |key| name_in(project, shape.table, key));
        format!("{count} {name}")
    });
    said.collect::<Vec<_>>().join(", ")
}

/// The stacks `text` lists, one of each where it says no number.
pub(crate) fn read(project: &Project, shape: &StackShape, text: &str) -> Result<Value, String> {
    let mut stacks = Vec::new();
    for part in text
        .split(',')
        .map(str::trim)
        .filter(|part| !part.is_empty())
    {
        let (count, name) = split(part);
        let key = thing_called(project, shape.table, name)
            .or_else(|| match names_like(project, shape.table, name).as_slice() {
                [(key, _)] => Some(key.clone()),
                _ => None,
            })
            .ok_or_else(|| format!("nothing here is called “{name}”"))?;
        if count == 0 {
            return Err(format!("0 {name}: leave it out instead"));
        }
        let mut stack = Map::new();
        stack.insert(shape.thing.to_owned(), Value::from(key));
        if count != 1 {
            stack.insert(shape.count.to_owned(), Value::from(count));
        }
        stacks.push(Value::Object(stack));
    }
    Ok(Value::Array(stacks))
}

/// How many `part` says and of what.
fn split(part: &str) -> (u64, &str) {
    let end = part
        .find(|sign: char| !sign.is_ascii_digit())
        .unwrap_or(part.len());
    let (digits, name) = part.split_at(end);
    match digits.parse() {
        Ok(count) => (count, name.trim_start().trim_start_matches("× ").trim()),
        Err(_) => (1, part),
    }
}

/// The box `value` is typed in, which offers names as one is typed.
pub(super) fn line(
    ui: &mut Ui,
    cx: &mut FormCx,
    shape: &StackShape,
    value: &mut Value,
    path: &str,
) -> FormChange {
    let held = said(cx.project, shape, value);
    let hint = if held.is_empty() {
        cx.empty_words()
    } else {
        String::new()
    };
    let id = ui.id().with(path).with("stacks");
    let mut place = None;
    let typed = boxed(ui, cx, id, &held, path, |ui, draft| {
        let response = InputField::new(draft).hint(&hint).show(ui);
        place = Some(response.clone());
        response
    });
    let list = id.with("offered");
    let mut typed = typed;
    if let Some(place) = place {
        let kept: Option<String> = ui.data(|data| data.get_temp(list));
        let draft = draft_of(ui, id).filter(|_| place.has_focus()).or(kept);
        let pressing = ui.input(|input| input.pointer.any_down() || input.pointer.any_released());
        let shows = place.has_focus() || typed.is_some() || pressing;
        let offered = draft
            .as_deref()
            .filter(|_| shows)
            .map(|draft| offers(cx.project, shape, draft))
            .unwrap_or_default();
        if let Some(draft) = draft.filter(|_| !offered.is_empty()) {
            ui.data_mut(|data| data.insert_temp(list, draft.clone()));
            if let Some(name) = offer(ui, &place, list, &offered) {
                typed = Some(ended(&draft, &name));
            }
        } else {
            ui.data_mut(|data| data.remove::<String>(list));
        }
    }
    let Some(typed) = typed else {
        return FormChange::default();
    };
    match read(cx.project, shape, &typed) {
        Ok(read) => {
            ui.data_mut(|data| data.remove::<String>(list));
            cx.state.accept(path);
            if read == *value {
                return FormChange::default();
            }
            *value = read;
            FormChange::at(path)
        }
        Err(reason) => {
            cx.state.refuse(path, typed, reason);
            FormChange::default()
        }
    }
}

/// The names that could end the last of what is typed in `draft`.
fn offers(project: &Project, shape: &StackShape, draft: &str) -> Vec<String> {
    let last = draft.rsplit(',').next().unwrap_or_default().trim();
    let (_, name) = split(last);
    if name.is_empty() || thing_called(project, shape.table, name).is_some() {
        return Vec::new();
    }
    let like = names_like(project, shape.table, name);
    like.into_iter()
        .take(OFFERED)
        .map(|(_, name)| name)
        .collect()
}

/// `draft` with its last name ended as `name`.
fn ended(draft: &str, name: &str) -> String {
    let (before, last) = match draft.rfind(',') {
        Some(cut) => (&draft[..=cut], &draft[cut + 1..]),
        None => ("", draft),
    };
    let (count, _) = split(last.trim());
    let space = if before.is_empty() { "" } else { " " };
    format!("{before}{space}{count} {name}")
}

fn offer(ui: &Ui, place: &egui::Response, list: egui::Id, offered: &[String]) -> Option<String> {
    let mut picked = None;
    egui::Popup::from_response(place)
        .id(list)
        .open(true)
        .close_behavior(egui::PopupCloseBehavior::IgnoreClicks)
        .width(place.rect.width().max(180.0))
        .show(|ui| {
            for name in offered {
                // The press itself takes the keyboard from the box, which is then typed out.
                if menu::entry(ui, name).is_pointer_button_down_on() {
                    picked = Some(name.clone());
                }
            }
        });
    let _ = ui;
    picked
}
