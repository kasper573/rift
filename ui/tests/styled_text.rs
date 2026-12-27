use egui::{Context, Event, Id, Key, Modifiers, Order, Pos2, RawInput, Rect, TextFormat, Vec2};
use ui::styled_text::{MarkOffers, StyleKind, StyledCellIs, StyledField, StyledWords, TextStyles};

/// Two kinds of style, and one mark.
struct TwoKinds([StyleKind<&'static str>; 2]);

impl TextStyles for TwoKinds {
    type Style = &'static str;
    type Mark = ();

    fn kinds(&self) -> &[StyleKind<&'static str>] {
        &self.0
    }

    fn lettered(&self, _worn: &[&'static str], plain: TextFormat) -> TextFormat {
        plain
    }

    fn mark_says(&self, (): &()) -> String {
        "a mark".to_owned()
    }

    fn mark_wears(&self, (): &()) -> bool {
        false
    }
}

const SCREEN: Vec2 = Vec2::new(500.0, 300.0);

/// A page of one field, which stands `down` from its top.
struct StyledPage {
    ctx: Context,
    down: f32,
    styles: TwoKinds,
    words: StyledWords<&'static str, ()>,
    field: Rect,
    marks: Vec<Rect>,
}

impl StyledPage {
    fn new(down: f32, text: &str) -> StyledPage {
        let ctx = Context::default();
        ui::apply(&ctx);
        let kind = |title, names: [&'static str; 2]| StyleKind {
            title,
            styles: names.map(|name| (name, name.to_owned())).to_vec(),
        };
        let mut words = StyledWords::default();
        words.push_words(text, &[]);
        let mut page = StyledPage {
            ctx,
            down,
            styles: TwoKinds([
                kind("Ink", ["Red", "Blue"]),
                kind("Voice", ["Loud", "Soft"]),
            ]),
            words,
            field: Rect::NOTHING,
            marks: Vec::new(),
        };
        page.frame(Vec::new());
        page.ctx
            .memory_mut(|memory| memory.request_focus(field_id()));
        page.frame(Vec::new());
        page
    }

    fn frame(&mut self, events: Vec<Event>) {
        let input = RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, SCREEN)),
            events,
            ..RawInput::default()
        };
        let mut output = self.ctx.run_ui(input, |ui| {
            ui.add_space(self.down);
            let field = StyledField {
                id: field_id(),
                styles: &self.styles,
                hint: "",
                quoted: false,
                hugs: false,
                keys: &[],
                offers: &|_| MarkOffers::default(),
            };
            let shown = field.show(ui, &mut self.words);
            self.field = shown.response.rect;
            self.marks = shown.marks.iter().map(|mark| mark.rect).collect();
        });
        output.textures_delta.clear();
    }

    fn press(&mut self, key: Key, modifiers: Modifiers) {
        let pressed = |pressed| Event::Key {
            key,
            physical_key: None,
            pressed,
            repeat: false,
            modifiers,
        };
        let held = Event::ModifiersChanged(modifiers);
        self.frame(vec![held, pressed(true), pressed(false)]);
        self.frame(vec![Event::ModifiersChanged(Modifiers::NONE)]);
        self.frame(Vec::new());
    }

    fn typed(&mut self, text: &str) {
        self.frame(vec![Event::Text(text.to_owned())]);
        self.frame(Vec::new());
    }

    /// Where the menu of styles stands, while it shows.
    fn menu(&self) -> Option<Rect> {
        self.ctx.memory(|memory| {
            let layers = memory.areas().visible_layer_ids();
            let mut over = layers
                .into_iter()
                .filter(|layer| layer.order == Order::Foreground);
            over.find_map(|layer| memory.area_rect(layer.id))
        })
    }

    /// The words, each stretch worn alike with what it wears.
    fn worn(&self) -> Vec<(String, Vec<&'static str>)> {
        let mut worn: Vec<(String, Vec<&'static str>)> = Vec::new();
        for cell in &self.words.0 {
            let StyledCellIs::Letter(letter) = cell.is else {
                continue;
            };
            match worn.last_mut() {
                Some((text, styles)) if *styles == cell.worn => text.push(letter),
                _ => worn.push((letter.to_string(), cell.worn.clone())),
            }
        }
        worn
    }
}

fn field_id() -> Id {
    Id::new("styled")
}

#[test]
fn the_menu_of_styles_comes_with_marked_words_stands_clear_of_them_and_stays_as_it_is_used() {
    for down in [10.0, SCREEN.y - 40.0] {
        let mut page = StyledPage::new(down, "a little game");
        assert_eq!(page.menu(), None, "no words are marked");
        for _ in 0..4 {
            page.press(Key::ArrowLeft, Modifiers::SHIFT);
        }
        let menu = page.menu().expect("marked words bring it up");
        assert!(!menu.intersects(page.field), "{menu} over {}", page.field);
        assert!(Rect::from_min_size(Pos2::ZERO, SCREEN).contains_rect(menu));

        page.press(Key::ArrowDown, Modifiers::ALT);
        page.press(Key::Enter, Modifiers::NONE);
        page.typed("Red");
        page.press(Key::Enter, Modifiers::NONE);
        assert!(page.menu().is_some(), "it stays for the next kind");
        page.press(Key::ArrowRight, Modifiers::NONE);
        page.press(Key::Enter, Modifiers::NONE);
        page.typed("Loud");
        page.press(Key::Enter, Modifiers::NONE);
        let styled = vec![
            ("a little ".to_owned(), Vec::new()),
            ("game".to_owned(), vec!["Red", "Loud"]),
        ];
        assert_eq!(page.worn(), styled);

        page.press(Key::Escape, Modifiers::NONE);
        page.press(Key::End, Modifiers::NONE);
        page.typed("s for two");
        page.press(Key::Z, Modifiers::COMMAND);
        assert_eq!(page.worn(), styled, "the text has the keys again");
    }
}

#[test]
fn a_mark_stands_whole_wherever_the_rows_of_its_text_end() {
    let wide = |words_before: usize| {
        let mut page = StyledPage::new(10.0, &"so ".repeat(words_before));
        page.words.push_mark((), &[]);
        page.words.push_words(" and so on, and on", &[]);
        page.frame(Vec::new());
        page.frame(Vec::new());
        page.marks[0].width()
    };
    let whole = wide(0);
    assert!(whole > 0.0);
    for words_before in 1..40 {
        let off = (wide(words_before) - whole).abs();
        assert!(off < 1.5, "{off} after {words_before} words");
    }
}
