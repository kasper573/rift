use egui::{Context, Event, Popup, Pos2, RawInput, Rect, Shape, Vec2};
use ui::menu::SteadyPopup;
use ui::{controls, menu};

const SCREEN: Vec2 = Vec2::new(500.0, 600.0);

fn context(pixels_per_point: f32) -> Context {
    let ctx = Context::default();
    ui::apply(&ctx);
    ctx.set_zoom_factor(pixels_per_point);
    ctx
}

/// One frame of what `add` draws, after `events`: the shapes it painted.
fn frame(ctx: &Context, events: Vec<Event>, mut add: impl FnMut(&mut egui::Ui)) -> Vec<Shape> {
    let input = RawInput {
        screen_rect: Some(Rect::from_min_size(Pos2::ZERO, SCREEN)),
        events,
        ..RawInput::default()
    };
    let mut output = ctx.run_ui(input, |ui| add(ui));
    output.textures_delta.clear();
    output.shapes.into_iter().map(|shape| shape.shape).collect()
}

/// A menu under or over a button at `opener`, its list of `rows` searched by a box over it.
struct Searched {
    menu: Rect,
    list: Rect,
    /// The parts of the scroll bars there are.
    bars: Vec<Rect>,
}

fn searched(ctx: &Context, opener: Pos2, rows: usize) -> Searched {
    let mut shown = Searched {
        menu: Rect::NOTHING,
        list: Rect::NOTHING,
        bars: Vec::new(),
    };
    let shapes = frame(ctx, Vec::new(), |ui| {
        let at = Rect::from_min_size(opener, Vec2::new(120.0, controls::CONTROL_HEIGHT));
        let opener = ui.put(at, egui::Button::new("Pick one"));
        let drawn = Popup::from_response(&opener)
            .open(true)
            .width(240.0)
            .show_steady(|ui| {
                menu::search_box(ui, &mut String::new(), "Find one");
                let list = menu::list(200.0).show(ui, |ui| {
                    for row in 0..rows {
                        menu::line(ui, &format!("Row {row}"), "", false);
                    }
                });
                shown.list = list.inner_rect;
            });
        shown.menu = drawn.expect("an open menu").response.rect;
    });
    let bar_width = ctx.global_style().spacing.scroll.bar_width;
    shown.bars = (shapes.iter())
        .filter_map(|shape| match shape {
            Shape::Rect(shape) => Some(shape.rect),
            _ => None,
        })
        .filter(|rect| rect.width() > 1.0 && rect.width() <= bar_width + 0.5)
        .collect();
    shown
}

#[test]
fn a_menu_fits_what_it_lists_and_stays_at_its_opener_with_one_scroll_bar_as_it_is_searched() {
    let screens = [1.0, 1.1, 1.25, 1.5, 1.75].map(|scale| (scale, Pos2::new(200.0, 40.0)));
    let over = [1.0, 1.25].map(|scale| (scale, Pos2::new(200.0, 540.0)));
    // Held in at the window's edge, a menu's place moves with its width.
    let at_the_edge = [(1.25, Pos2::new(380.3, 540.0))];
    for (scale, opener) in screens.into_iter().chain(over).chain(at_the_edge) {
        let at = format!("at {scale} pixels a point, opened at {opener:?}");
        let ctx = context(scale);
        let mut opened = searched(&ctx, opener, 40);
        // Its bar takes some frames to come in.
        for _ in 0..30 {
            opened = searched(&ctx, opener, 40);
        }
        assert!(
            !opened.bars.is_empty(),
            "a long list has a bar, {at}: {:?}",
            opened.menu
        );
        for bar in &opened.bars {
            assert!(
                opened.list.y_range().contains(bar.center().y),
                "only the list has a bar, {at}: {bar:?} beside {:?}",
                opened.list
            );
        }
        let is_over = opened.menu.center().y < opener.y;
        let kept = |menu: Rect| if is_over { menu.bottom() } else { menu.top() };
        for rows in [40, 5, 1, 0, 40] {
            searched(&ctx, opener, rows);
            let now = searched(&ctx, opener, rows);
            let within = format!("with {rows} rows found, {at}");
            let a_pixel = 1.0 / scale;
            for (now, opened) in [
                (now.menu.left(), opened.menu.left()),
                (now.menu.right(), opened.menu.right()),
                (kept(now.menu), kept(opened.menu)),
            ] {
                assert!((now - opened).abs() < a_pixel, "{within}: {now}, {opened}");
            }
            let is_shorter = now.menu.height() < opened.menu.height();
            assert_eq!(is_shorter, rows < 40, "{within}: {:?}", now.menu);
        }
    }
}

#[test]
fn a_line_lit_under_the_pointer_leaves_the_lines_around_it_where_they_are() {
    let ctx = context(1.0);
    let lines = |events: Vec<Event>| {
        let mut rects = Vec::new();
        frame(&ctx, events, |ui| {
            rects = (0..3)
                .map(|line| ui.add(controls::lit_line(line == 2, "A line")).rect)
                .collect();
        });
        rects
    };
    let before = lines(Vec::new());
    lines(vec![Event::PointerMoved(before[1].center())]);
    assert_eq!(lines(Vec::new()), before);
}
