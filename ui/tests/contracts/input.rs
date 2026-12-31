use egui::{Context, Event, Key, Modifiers, PointerButton, Pos2, RawInput, Rect, Vec2};
use ui::colour;
use ui::input::{NumberField, OptionalNumberField, SliderField};
use ui::signature::{Parameter, Signature, ValueKind};
use ui::suggest::{Suggestion, suggestions};

struct Typing {
    ctx: Context,
    field: Rect,
    /// Whether a line stands above the field.
    line_above: bool,
}

impl Typing {
    fn new() -> Self {
        let ctx = Context::default();
        ui::apply(&ctx);
        Self {
            ctx,
            field: Rect::NOTHING,
            line_above: false,
        }
    }

    /// One frame of the field holding `values`, after `events`: whether it took new numbers.
    fn frame<const K: usize>(
        &mut self,
        events: Vec<Event>,
        values: [&mut f32; K],
        range: Option<std::ops::RangeInclusive<f32>>,
    ) -> bool {
        let input = RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(400.0, 200.0))),
            events,
            ..RawInput::default()
        };
        let mut taken = false;
        let mut field = Rect::NOTHING;
        let mut once = Some((values, range));
        let mut output = self.ctx.run_ui(input, |ui| {
            let Some((values, range)) = once.take() else {
                return;
            };
            if self.line_above {
                ui.label("A line");
            }
            let number = NumberField::of("number", values);
            let number = match range {
                Some(range) => number.range(range),
                None => number,
            };
            taken = number.show(ui);
            field = ui.min_rect();
        });
        output.textures_delta.clear();
        self.field = field;
        taken
    }

    /// The field clicked into, all of it selected, `text` typed over it and `then` pressed, once
    /// a line came to stand above it where `line_comes`.
    fn types<const K: usize>(
        &mut self,
        values: [&mut f32; K],
        range: Option<std::ops::RangeInclusive<f32>>,
        text: &str,
        then: Key,
        line_comes: bool,
    ) -> bool {
        let mut held: Vec<f32> = values.iter().map(|value| **value).collect();
        let mut frame = |typing: &mut Self, events: Vec<Event>| {
            let mut refs = held.iter_mut();
            let values: [&mut f32; K] = std::array::from_fn(|_| refs.next().expect("a value"));
            typing.frame(events, values, range.clone())
        };
        frame(self, Vec::new());
        let at = self.field.center();
        let click = |pressed| Event::PointerButton {
            pos: at,
            button: PointerButton::Primary,
            pressed,
            modifiers: Modifiers::NONE,
        };
        frame(self, vec![Event::PointerMoved(at), click(true)]);
        frame(self, vec![click(false)]);
        frame(self, vec![key(Key::A, Modifiers::COMMAND)]);
        frame(self, vec![Event::Text(text.to_owned())]);
        if line_comes {
            self.line_above = true;
            frame(self, Vec::new());
        }
        let taken = frame(self, vec![key(then, Modifiers::NONE)]);
        for (value, typed) in values.into_iter().zip(held) {
            *value = typed;
        }
        taken
    }
}

fn key(key: Key, modifiers: Modifiers) -> Event {
    Event::Key {
        key,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers,
    }
}

#[test]
fn a_number_field_takes_what_is_typed_only_once_it_reads_and_is_confirmed() {
    struct Case {
        start: &'static [f32],
        text: &'static str,
        range: Option<std::ops::RangeInclusive<f32>>,
        then: Key,
        expected: &'static [f32],
        taken: bool,
    }
    let case = |start, text, range, then, expected, taken| Case {
        start,
        text,
        range,
        then,
        expected,
        taken,
    };
    let cases = [
        case(&[1.0], "7.5", None, Key::Enter, &[7.5], true),
        case(&[1.0], "99", Some(0.0..=10.0), Key::Enter, &[10.0], true),
        case(&[1.0], "-3", Some(0.0..=10.0), Key::Enter, &[0.0], true),
        case(&[1.0], "−3", None, Key::Enter, &[-3.0], true),
        case(&[1.0], "seven", None, Key::Enter, &[1.0], false),
        case(&[1.0], "7", None, Key::Escape, &[1.0], false),
        case(&[1.0, 2.0], "3, 4", None, Key::Enter, &[3.0, 4.0], true),
        case(&[1.0, 2.0], "5", None, Key::Enter, &[1.0, 2.0], false),
    ];
    for Case {
        start,
        text,
        range,
        then,
        expected,
        taken,
    } in cases
    {
        for line_comes in [false, true] {
            let (mut values, range) = (start.to_vec(), range.clone());
            let took = match values.as_mut_slice() {
                [x] => Typing::new().types([x], range, text, then, line_comes),
                [x, y] => Typing::new().types([x, y], range, text, then, line_comes),
                _ => unreachable!("cases hold one number or two"),
            };
            assert_eq!(
                (values.as_slice(), took),
                (expected, taken),
                "typing {text:?} then {then:?} over {start:?}, a line coming above: {line_comes}"
            );
        }
    }
}

#[test]
fn a_number_of_grouped_thousands_shows_them_and_reads_them_typed_so_or_plain() {
    let ctx = Context::default();
    ui::apply(&ctx);
    let mut across = 10_000.0_f32;
    let frame = |events: Vec<Event>, across: &mut f32| {
        let input = RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(400.0, 200.0))),
            events,
            ..RawInput::default()
        };
        let mut field = Rect::NOTHING;
        let mut output = ctx.run_ui(input, |ui| {
            NumberField::new("across", across).grouped().show(ui);
            field = ui.min_rect();
        });
        output.textures_delta.clear();
        let mut texts = Vec::new();
        for clipped in &output.shapes {
            texts_of(&clipped.shape, &mut texts);
        }
        (
            field,
            texts.into_iter().map(|(text, _)| text).collect::<Vec<_>>(),
        )
    };
    let (field, texts) = frame(Vec::new(), &mut across);
    assert!(texts.iter().any(|text| text == "10,000"), "{texts:?}");
    for (typed, read) in [("12,500", 12_500.0), ("8000", 8_000.0)] {
        let click = |pressed| Event::PointerButton {
            pos: field.center(),
            button: PointerButton::Primary,
            pressed,
            modifiers: Modifiers::NONE,
        };
        frame(
            vec![Event::PointerMoved(field.center()), click(true)],
            &mut across,
        );
        frame(vec![click(false)], &mut across);
        frame(vec![key(Key::A, Modifiers::COMMAND)], &mut across);
        frame(vec![Event::Text(typed.to_owned())], &mut across);
        frame(vec![key(Key::Enter, Modifiers::NONE)], &mut across);
        assert_eq!(across, read, "{typed}");
    }
}

/// A field of no known length of numbers widens to hold them: they show whole, before the unit.
#[test]
fn a_number_field_that_widens_shows_numbers_longer_than_its_width_whole() {
    let ctx = Context::default();
    ui::apply(&ctx);
    let input = RawInput {
        screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(400.0, 200.0))),
        ..RawInput::default()
    };
    let (mut east, mut south) = (813_960.5_f64, 6_197_778.0_f64);
    let mut field = Rect::NOTHING;
    let output = ctx.run_ui(input, |ui| {
        ui.horizontal(|ui| {
            NumberField::of("spot", [&mut east, &mut south])
                .unit("m")
                .width(64.0)
                .widening()
                .show(ui);
            field = ui.min_rect();
        });
    });
    let mut texts = Vec::new();
    for clipped in &output.shapes {
        texts_of(&clipped.shape, &mut texts);
    }
    let rect_of = |text: &str| {
        let found = texts.iter().find(|(drawn, _)| drawn == text);
        found
            .unwrap_or_else(|| panic!("{text:?} is drawn: {texts:?}"))
            .1
    };
    let (numbers, unit) = (rect_of("813960.5, 6197778"), rect_of("m"));
    assert!(
        field.left() <= numbers.left() && numbers.right() <= unit.left(),
        "the numbers stand whole in the field, before its unit: {numbers:?}, {unit:?} in {field:?}"
    );
    assert!(unit.right() <= field.right(), "{unit:?} in {field:?}");
}

/// What a word takes and gives is read off its signature, so none is cut off: one the window has no
/// room for goes on over more lines.
#[test]
fn a_signature_is_listed_whole_in_a_window_narrower_than_it() {
    let ctx = Context::default();
    ui::apply(&ctx);
    let kind = |name: &str| ValueKind {
        name: name.to_owned(),
        ink: ui::ink::AZURE,
    };
    let parameter = |name: &str| Parameter {
        name: name.to_owned(),
        kinds: ["characters", "creatures", "attackers"].map(kind).to_vec(),
        optional: false,
    };
    let signature = Signature {
        takes: ["among", "within", "beside"].map(parameter).to_vec(),
        ..Signature::plain("nearest", Some(kind("actor")))
    };
    let window = Rect::from_min_size(Pos2::ZERO, Vec2::new(400.0, 600.0));
    let mut texts = Vec::new();
    for _ in 0..3 {
        let input = RawInput {
            screen_rect: Some(window),
            ..RawInput::default()
        };
        let output = ctx.run_ui(input, |ui| {
            let listed = Suggestion {
                text: "nearest",
                detail: "The nearest of them",
                muted: false,
                drawn: Some(&signature),
            };
            let field = Rect::from_min_size(Pos2::new(20.0, 20.0), Vec2::new(200.0, 26.0));
            suggestions(ui.ctx(), egui::Id::new("list"), field, "", &[listed], 0);
        });
        texts.clear();
        for clipped in &output.shapes {
            texts_of(&clipped.shape, &mut texts);
        }
    }
    let rect_of = |text: &str| {
        let found = texts.iter().find(|(drawn, _)| drawn == text);
        found
            .unwrap_or_else(|| panic!("{text:?} is drawn: {texts:?}"))
            .1
    };
    let (whole, detail) = (rect_of(&signature.text()), rect_of("The nearest of them"));
    assert!(window.contains_rect(whole), "{whole:?} in {window:?}");
    assert!(whole.bottom() <= detail.top(), "{whole:?} over {detail:?}");
}

fn texts_of(shape: &egui::Shape, texts: &mut Vec<(String, Rect)>) {
    match shape {
        egui::Shape::Text(text) => texts.push((
            text.galley.text().to_owned(),
            text.galley.rect.translate(text.pos.to_vec2()),
        )),
        egui::Shape::Vec(shapes) => {
            for shape in shapes {
                texts_of(shape, texts);
            }
        }
        _ => {}
    }
}

/// A number there may be none of follows what is typed with every key, and what doesn't read as a
/// number yet, as a minus sign alone, stays to be typed on.
#[test]
fn an_optional_number_follows_each_key_and_keeps_what_does_not_read_yet() {
    let ctx = Context::default();
    ui::apply(&ctx);
    let mut value: Option<f64> = None;
    let mut frame = |events: Vec<Event>, line_above: bool| {
        let input = RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(400.0, 200.0))),
            events,
            ..RawInput::default()
        };
        let mut field = Rect::NOTHING;
        let mut output = ctx.run_ui(input, |ui| {
            if line_above {
                ui.label("A line");
            }
            OptionalNumberField::new("number", &mut value)
                .unit("m")
                .show(ui);
            field = ui.min_rect();
        });
        output.textures_delta.clear();
        (value, field.center())
    };
    let (_, at) = frame(Vec::new(), false);
    let click = |pressed| Event::PointerButton {
        pos: at,
        button: PointerButton::Primary,
        pressed,
        modifiers: Modifiers::NONE,
    };
    frame(vec![Event::PointerMoved(at), click(true)], false);
    frame(vec![click(false)], false);
    // A line comes to stand above the field as it is typed in.
    for (typed, expected, line_above) in [
        ("-", None, false),
        ("3", Some(-3.0), false),
        (".", Some(-3.0), true),
        ("5", Some(-3.5), true),
    ] {
        let (value, _) = frame(vec![Event::Text(typed.to_owned())], line_above);
        assert_eq!(value, expected, "after {typed:?}");
    }
    frame(vec![key(Key::A, Modifiers::COMMAND)], true);
    let (value, _) = frame(vec![key(Key::Backspace, Modifiers::NONE)], true);
    assert_eq!(value, None, "an empty field is no number");
}

#[test]
fn a_slider_keeps_a_value_outside_its_range_until_slid_then_takes_a_plain_one() {
    let ctx = Context::default();
    ui::apply(&ctx);
    let frame = |events: Vec<Event>, value: &mut f32| {
        let input = RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(400.0, 200.0))),
            events,
            ..RawInput::default()
        };
        let mut moved = false;
        let mut slider = Rect::NOTHING;
        let mut output = ctx.run_ui(input, |ui| {
            moved = SliderField::new("share", value, 0.0..=1.0).show(ui);
            let room = ui.min_rect();
            slider = Rect::from_min_size(
                room.min,
                Vec2::new(ui.spacing().slider_width, room.height()),
            );
        });
        output.textures_delta.clear();
        (moved, slider)
    };
    let mut value = 3.0;
    let (moved, slider) = frame(Vec::new(), &mut value);
    assert!(!moved);
    assert_eq!(value, 3.0);
    let at = slider.center();
    let press = |pressed| Event::PointerButton {
        pos: at,
        button: PointerButton::Primary,
        pressed,
        modifiers: Modifiers::NONE,
    };
    assert!(frame(vec![Event::PointerMoved(at), press(true)], &mut value).0);
    frame(vec![press(false)], &mut value);
    assert_eq!(value, 0.5);

    let click = |at: Pos2| {
        [true, false].map(|pressed| Event::PointerButton {
            pos: at,
            button: PointerButton::Primary,
            pressed,
            modifiers: Modifiers::NONE,
        })
    };
    let end = slider.right_center();
    let [down, up] = click(end);
    frame(vec![Event::PointerMoved(end), down, up], &mut value);
    assert_eq!(
        value, 1.0,
        "a click over within one frame slides it as well"
    );
}

#[test]
fn a_wheel_takes_a_click_on_a_leaf_only_once_it_stands_wholly_open() {
    use ui::wheel::{WheelPick, wheel};

    let ctx = Context::default();
    ui::apply(&ctx);
    let center = Pos2::new(200.0, 200.0);
    let frame = |events: Vec<Event>, opened: f32| {
        let input = RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::splat(400.0))),
            events,
            ..RawInput::default()
        };
        let mut picked = None;
        let mut output = ctx.run_ui(input, |ui| {
            let picks = ["wave", "nod", "cheer", "sit"]
                .map(|name| WheelPick { name, image: None })
                .into();
            picked = wheel(ui, center, picks, opened);
        });
        output.textures_delta.clear();
        picked
    };
    let button = |at: Pos2, pressed: bool| Event::PointerButton {
        pos: at,
        button: PointerButton::Primary,
        pressed,
        modifiers: Modifiers::NONE,
    };
    let click = |at: Pos2, opened: f32| {
        frame(vec![Event::PointerMoved(at)], opened);
        frame(vec![button(at, true)], opened);
        frame(vec![button(at, false)], opened)
    };
    let second_leaf = center + Vec2::new(119.0, 0.0);

    assert_eq!(
        click(second_leaf, 0.5),
        None,
        "a fan still opening takes no click"
    );
    assert_eq!(
        click(second_leaf, 1.0),
        Some(1),
        "the leaf under the pointer, the first at the top and the rest clockwise"
    );
    assert_eq!(click(center, 1.0), None, "the rivet is no leaf");
    assert_eq!(click(second_leaf, 0.0), None, "a folded fan is not there");
}

#[test]
fn a_search_keeps_the_keyboard_while_a_word_is_typed_into_it_letter_by_letter() {
    let ctx = Context::default();
    ui::apply(&ctx);
    let mut words = String::new();
    let mut field = Rect::NOTHING;
    let mut frame = |events: Vec<Event>, words: &mut String| {
        let input = RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(400.0, 200.0))),
            events,
            ..RawInput::default()
        };
        let mut output = ctx.run_ui(input, |ui| {
            field = ui::input::clearable_search(ui, words, "Search", "Clear").rect;
        });
        output.textures_delta.clear();
        field
    };
    let at = frame(Vec::new(), &mut words).center();
    let click = |pressed| Event::PointerButton {
        pos: at,
        button: PointerButton::Primary,
        pressed,
        modifiers: Modifiers::NONE,
    };
    frame(vec![Event::PointerMoved(at), click(true)], &mut words);
    frame(vec![click(false)], &mut words);
    for letter in "sword".chars() {
        frame(vec![Event::Text(letter.to_string())], &mut words);
    }
    assert_eq!(words, "sword");
}

#[test]
fn a_colour_typed_on_its_plate_is_taken_whatever_comes_above_its_patch_meanwhile() {
    let ctx = Context::default();
    ui::apply(&ctx);
    let mut rgb = [204, 16, 72];
    let mut frame = |line_above: bool, events: Vec<Event>| {
        let input = RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(400.0, 400.0))),
            events,
            ..RawInput::default()
        };
        let mut patch = Rect::NOTHING;
        let mut output = ctx.run_ui(input, |ui| {
            if line_above {
                ui.label("A line");
            }
            let top = ui.cursor().min;
            colour::solid(ui, "colour", &mut rgb);
            patch = Rect::from_min_max(top, ui.min_rect().max);
        });
        output.textures_delta.clear();
        let mut texts = Vec::new();
        for clipped in &output.shapes {
            texts_of(&clipped.shape, &mut texts);
        }
        (patch, texts, rgb)
    };
    let click = |at: Pos2| {
        [true, false].map(|pressed| {
            let button = Event::PointerButton {
                pos: at,
                button: PointerButton::Primary,
                pressed,
                modifiers: Modifiers::NONE,
            };
            vec![Event::PointerMoved(at), button]
        })
    };
    let (patch, ..) = frame(false, Vec::new());
    for events in click(patch.left_center() + Vec2::new(8.0, 0.0)) {
        frame(false, events);
    }
    let (_, texts, _) = frame(false, Vec::new());
    let held = texts.iter().find(|(text, _)| text == "#cc1048");
    let held = held.expect("the plate shows the colour as it is typed").1;
    for events in click(held.center()) {
        frame(false, events);
    }
    frame(false, vec![key(Key::A, Modifiers::COMMAND)]);
    frame(false, vec![Event::Text("#102030".to_owned())]);
    frame(true, Vec::new());
    let (.., taken) = frame(true, vec![key(Key::Enter, Modifiers::NONE)]);
    assert_eq!(taken, [0x10, 0x20, 0x30]);
}

#[test]
fn a_text_area_is_dragged_taller_by_its_corner_and_never_shorter_than_it_began() {
    let ctx = Context::default();
    ui::apply(&ctx);
    let mut text = "It burns.".to_owned();
    let mut area = Rect::NOTHING;
    let mut frame = |events: Vec<Event>| {
        let input = RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(400.0, 400.0))),
            events,
            ..RawInput::default()
        };
        let mut output = ctx.run_ui(input, |ui| {
            let id = egui::Id::new("area");
            area = ui
                .scope(|ui| ui::input::text_area(ui, id, &mut text, "", false))
                .response
                .rect;
        });
        output.textures_delta.clear();
        area
    };
    let button = |pos, pressed| Event::PointerButton {
        pos,
        button: PointerButton::Primary,
        pressed,
        modifiers: Modifiers::NONE,
    };
    frame(Vec::new());
    let began = frame(Vec::new());
    for (by, tall) in [(60.0, began.height() + 60.0), (-200.0, began.height())] {
        let corner = frame(Vec::new()).right_bottom() - Vec2::splat(4.0);
        let to = corner + Vec2::new(0.0, by);
        frame(vec![Event::PointerMoved(corner), button(corner, true)]);
        frame(vec![Event::PointerMoved(to)]);
        frame(vec![button(to, false)]);
        let now = frame(Vec::new()).height();
        assert!((now - tall).abs() < 1.0, "{now} for {tall}");
    }
}
