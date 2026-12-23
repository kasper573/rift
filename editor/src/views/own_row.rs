//! A field on a row of a page's form whose box a view draws itself.

use serde_json::{Map, Value};
use ui::egui::Ui;
use ui::field::FieldRow;

use crate::forms::{self, FieldOf, FormChange, FormCx, Standing};

pub(crate) struct OwnRow<'a> {
    pub label: &'a str,
    pub about: Option<&'a str>,
    pub field: FieldOf<'a>,
    pub path: &'a str,
    /// How wide the box is, or as wide as the room allows.
    pub width: Option<f32>,
    /// Says how the value stands in the place of what the form would say.
    pub back: Option<&'a str>,
}

impl OwnRow<'_> {
    /// Draws the field of `object` with `control` in the place of its type's own box.
    pub(crate) fn show(
        self,
        ui: &mut Ui,
        cx: &mut FormCx,
        object: &mut Map<String, Value>,
        control: impl FnOnce(&mut Ui, &mut FormCx, &mut Value) -> FormChange,
    ) -> FormChange {
        let name = self.field.name;
        let mut stands = forms::standing(cx, self.field, object.get(name), self.path);
        if let (Standing::Changed { back }, Some(said)) = (&mut stands, self.back) {
            *back = said.to_owned();
        }
        let refused = forms::refused_at(cx, &stands, self.path);
        let mut held = object.get(name).cloned().unwrap_or(Value::Null);
        let mut changed = FormChange::default();
        let shown = FieldRow {
            label: self.label,
            about: self.about,
            state: stands.state(),
            refused: refused.as_deref(),
            width: self.width,
            room: cx.room,
        }
        .show(ui, |ui| changed = control(ui, cx, &mut held));
        if changed.is_some() {
            object.insert(name.to_owned(), held);
        }
        let said = forms::shown_value(ui, cx, self.field, &stands, object);
        forms::report(ui, cx, (self.label, &stands, self.path), said, &shown);
        changed |= forms::settled(cx, name, object, self.path, shown.beside.act);
        changed
    }
}
