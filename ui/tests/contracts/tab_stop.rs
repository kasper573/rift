use egui::{Context, Event, Id, Key, Modifiers, Pos2, RawInput, Rect, Vec2};
use ui::input::InputField;
use ui::tab_stop;

const BOXES: [&str; 3] = ["first box", "second box", "third box"];

/// A page of a button, a group of three boxes and a button after them.
struct WalkedPage {
    ctx: Context,
    texts: [String; 3],
}

impl WalkedPage {
    fn new() -> Self {
        let ctx = Context::default();
        ui::apply(&ctx);
        Self {
            ctx,
            texts: Default::default(),
        }
    }

    /// One frame of the page after `events`: what has the focus at its end.
    fn frame(&mut self, events: Vec<Event>) -> Option<&'static str> {
        let input = RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(400.0, 300.0))),
            events,
            ..RawInput::default()
        };
        let mut named = Vec::new();
        let texts = &mut self.texts;
        let mut output = self.ctx.run_ui(input, |ui| {
            named.clear();
            named.push((ui.button("Before").id, "before"));
            tab_stop::group(ui, "boxes", |ui| {
                for (text, name) in texts.iter_mut().zip(BOXES) {
                    InputField::new(text).id(Id::new(name)).show(ui);
                    named.push((Id::new(name), name));
                }
            });
            named.push((ui.button("After").id, "after"));
        });
        output.textures_delta.clear();
        let focused = self.ctx.memory(|memory| memory.focused())?;
        let found = named.into_iter().find(|(id, _)| *id == focused);
        found.map(|(_, name)| name)
    }

    /// What has the focus once `key` is pressed with `modifiers` held and the focus has settled.
    fn press(&mut self, key: Key, modifiers: Modifiers) -> Option<&'static str> {
        let pressed = Event::Key {
            key,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers,
        };
        self.frame(vec![pressed]);
        self.frame(Vec::new());
        self.frame(Vec::new())
    }
}

#[test]
fn a_group_of_controls_is_one_stop_of_tab_entered_where_it_was_left_and_walked_by_the_arrows() {
    let (plain, back) = (Modifiers::NONE, Modifiers::SHIFT);
    let walk = [
        (Key::Tab, plain, "before"),
        (Key::Tab, plain, "first box"),
        (Key::ArrowDown, plain, "second box"),
        (Key::ArrowDown, plain, "third box"),
        (Key::ArrowDown, plain, "third box"),
        (Key::ArrowUp, plain, "second box"),
        (Key::Tab, plain, "after"),
        (Key::Tab, back, "second box"),
        (Key::ArrowUp, plain, "first box"),
        (Key::ArrowUp, plain, "first box"),
        (Key::Tab, back, "before"),
        (Key::Tab, plain, "first box"),
        (Key::Tab, plain, "after"),
    ];
    let mut page = WalkedPage::new();
    page.frame(Vec::new());
    for (step, (key, modifiers, lands_on)) in walk.into_iter().enumerate() {
        assert_eq!(
            page.press(key, modifiers),
            Some(lands_on),
            "step {step}: {key:?} with {modifiers:?}"
        );
    }
}
