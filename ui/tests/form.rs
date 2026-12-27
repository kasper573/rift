use egui::{Context, Event, Id, PointerButton, Pos2, RawInput, Rect, Vec2};
use ui::field::{FieldRoom, FieldRow, FieldState};
use ui::list_row::{self, ListRow, RowShown};

fn context() -> Context {
    let ctx = Context::default();
    ui::apply(&ctx);
    ctx
}

/// One frame of what `add` draws after `events`, and the texts it drew: each with whether some of
/// it was cut, and where it stands.
fn frame(
    ctx: &Context,
    events: Vec<Event>,
    add: impl FnMut(&mut egui::Ui),
) -> Vec<(String, bool, Rect)> {
    let input = RawInput {
        screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(700.0, 400.0))),
        events,
        ..RawInput::default()
    };
    let mut output = ctx.run_ui(input, add);
    output.textures_delta.clear();
    let mut texts = Vec::new();
    for shape in &output.shapes {
        texts_of(&shape.shape, &mut texts);
    }
    texts
}

fn texts_of(shape: &egui::Shape, texts: &mut Vec<(String, bool, Rect)>) {
    match shape {
        egui::Shape::Text(text) => texts.push((
            text.galley.text().to_owned(),
            text.galley.elided,
            text.visual_bounding_rect(),
        )),
        egui::Shape::Vec(shapes) => shapes.iter().for_each(|shape| texts_of(shape, texts)),
        _ => {}
    }
}

/// A field's label is read whole whatever its length, beside its box and over what follows, and one
/// that fits its column leaves the field a control tall.
#[test]
fn a_field_says_the_whole_of_a_label_longer_than_its_column() {
    for room in [FieldRoom::Page, FieldRoom::Spread, FieldRoom::Narrow] {
        let ctx = context();
        let long = "Words when handing in the last of what was asked for";
        let mut boxes = Vec::new();
        let mut rows = Vec::new();
        let mut draw = |ui: &mut egui::Ui| {
            boxes.clear();
            rows.clear();
            for label in [long, "Name"] {
                let row = FieldRow {
                    label,
                    about: None,
                    state: FieldState::Empty,
                    refused: None,
                    width: None,
                    room,
                };
                let shown = row.show(ui, |ui| boxes.push(ui.max_rect()));
                rows.push(shown.rect);
            }
        };
        frame(&ctx, Vec::new(), &mut draw);
        let texts = frame(&ctx, Vec::new(), &mut draw);

        let (_, cut, label) = texts
            .iter()
            .find(|(text, ..)| text == long)
            .expect("the label");
        assert!(!cut, "{room:?}");
        assert!(label.right() <= boxes[0].left(), "{room:?}: {label:?}");
        assert!(label.bottom() <= rows[1].top(), "{room:?}: {label:?}");
        assert_eq!(rows[1].height(), ui::controls::CONTROL_HEIGHT, "{room:?}");
    }
}

/// The mark that takes a value off stands right after the box it takes it off, however much of the
/// row the box leaves free.
#[test]
fn what_takes_a_value_off_stands_beside_its_box_however_narrow_that_is() {
    for room in [FieldRoom::Page, FieldRoom::Spread, FieldRoom::Narrow] {
        let ctx = context();
        for wide in [40.0, 120.0] {
            let mut gap = f32::NAN;
            frame(&ctx, Vec::new(), |ui| {
                let row = FieldRow {
                    label: "Voice",
                    about: None,
                    state: FieldState::Set { off: true },
                    refused: None,
                    width: None,
                    room,
                };
                let mut held = Rect::NOTHING;
                let shown = row.show(ui, |ui| {
                    let size = Vec2::new(wide, ui::controls::CONTROL_HEIGHT);
                    held = ui.allocate_exact_size(size, egui::Sense::click()).0;
                });
                gap = shown.beside.mark.expect("a mark").left() - held.right();
            });
            assert!((0.0..=16.0).contains(&gap), "{room:?}, {wide} wide: {gap}");
        }
    }
}

/// A row of a list is at hand once it is pressed, on its grip as anywhere else on it: marked, with
/// the keys its own.
#[test]
fn a_row_pressed_on_its_grip_is_marked_and_has_the_keys() {
    let ctx = context();
    let list = Id::new("steps");
    let mut shown: Vec<RowShown> = Vec::new();
    let mut marked = None;
    let mut draw = |events: Vec<Event>, shown: &mut Vec<RowShown>| {
        frame(&ctx, events, |ui| {
            shown.clear();
            for index in 0..3 {
                let row = ListRow {
                    list,
                    index,
                    name: "step",
                    ordered: true,
                    copies: true,
                    kept: None,
                };
                shown.push(row.show(ui, |ui| {
                    ui.label("Say hello");
                }));
            }
            marked = list_row::marked(ui, list);
        });
        marked
    };
    draw(Vec::new(), &mut shown);
    assert_eq!(draw(Vec::new(), &mut shown), None);

    for index in [1, 2] {
        let at = shown[index].marks.grip.expect("a grip").center();
        let press = |pressed| Event::PointerButton {
            pos: at,
            button: PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        };
        draw(vec![Event::PointerMoved(at), press(true)], &mut shown);
        draw(vec![press(false)], &mut shown);
        assert_eq!(draw(Vec::new(), &mut shown), Some(index));
        let keys: Vec<bool> = shown.iter().map(|row| row.keys).collect();
        assert_eq!(keys, [index == 0, index == 1, index == 2]);
    }
}
