use egui::{Context, Pos2, Rect, Ui, Vec2};
use strum::VariantArray;
use ui::card::{
    self, ArtLook, BorderLook, Card, CardDress, CardPane, CardTilt, CornerLook, CrestLook,
    DividerLook, HaloLook, LabelLineLook, NameBandLook, PaperLook,
};
use ui::controls::{RowHover, RowLook};
use ui::face::{self, Face, TextRole};
use ui::float::CoverPenalty;
use ui::glyph::{CardKind, Icon, Mark, Weight};
use ui::input::InputField;
use ui::keys::KeyCap;
use ui::menu::MenuButton;
use ui::motion::{self, SheetClock};
use ui::sheet::{self, Depth, Pane, Sheet};
use ui::{controls, ink, input, menu, panel};

fn context() -> Context {
    let ctx = Context::default();
    ui::apply(&ctx);
    ctx
}

fn pass(ctx: &Context, add: impl FnOnce(&mut egui::Ui)) {
    let input = egui::RawInput {
        screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(1280.0, 720.0))),
        ..egui::RawInput::default()
    };
    let mut add = Some(add);
    let mut output = ctx.run_ui(input, |ui| {
        if let Some(add) = add.take() {
            add(ui);
        }
    });
    output.textures_delta.clear();
}

/// A page that first shows once the letters are drawn ahead shows its text without any being drawn
/// for it, whichever of the interface's fonts it is written in.
#[test]
fn a_page_shown_after_its_letters_are_drawn_ahead_draws_none() {
    let ctx = context();
    let drawn = |ctx: &Context| ctx.fonts(|fonts| fonts.image());
    pass(&ctx, |_| {});
    let mut before = drawn(&ctx);
    loop {
        for _ in 0..100 {
            pass(&ctx, |ui| ui::letters::draw_ahead(ui.ctx()));
        }
        let now = drawn(&ctx);
        if now == before {
            break;
        }
        before = now;
    }
    pass(&ctx, |ui| {
        for role in TextRole::VARIANTS {
            ui.label(role.rich(
                "The quick brown fox (12) finds 34.5% of the lazy dogs off the raffled fjords",
            ));
        }
    });
    assert!(drawn(&ctx) == before, "the page drew letters of its own");
}

#[test]
fn every_face_lays_out_text_every_mark_is_an_icon_in_every_weight_and_every_kind_glyph_a_texture() {
    {
        let ctx = context();
        pass(&ctx, |_| {});
        for &face in Face::VARIANTS {
            let width = ctx.fonts_mut(|fonts| {
                fonts
                    .layout_no_wrap("Rusty Sword".to_owned(), face.id(15.0), ink::INK)
                    .size()
                    .x
            });
            assert!(width > 10.0, "{face:?} lays out nothing");
        }
    }
    {
        let ctx = context();
        pass(&ctx, |_| {});
        for &mark in Mark::VARIANTS {
            for &weight in Weight::VARIANTS {
                let icon = Icon {
                    weight,
                    ..mark.icon()
                };
                let font = egui::FontId::new(16.0, weight.family());
                let glyph = icon.glyph.chars().next().expect("an icon is one glyph");
                assert!(
                    ctx.fonts_mut(|fonts| fonts.has_glyph(&font, glyph)),
                    "{mark:?} has no {weight:?} icon"
                );
            }
        }
    }
    {
        let ctx = context();
        pass(&ctx, |_| {});
        for &kind in CardKind::VARIANTS {
            let texture = kind.texture(&ctx);
            let size = ctx.tex_manager().read().meta(texture).map(|meta| meta.size);
            assert!(
                size.is_some_and(|[w, h]| w > 0 && h > 0),
                "{kind:?} has no picture"
            );
        }
    }
}

#[test]
fn a_sheet_opens_in_its_time_from_faint_and_lifted_to_flat_closes_quicker_and_reverses_from_where_it_is()
 {
    {
        let mut clock = SheetClock::CLOSED;
        assert!(clock.is_closed());
        clock.run(true, motion::SHEET_OPEN_SECS);
        assert!(clock.is_open());
        let mut opening = SheetClock::CLOSED;
        opening.run(true, motion::SHEET_CLOSE_SECS);
        assert!(
            !opening.is_open(),
            "a sheet opens no quicker than it closes"
        );
        clock.run(false, motion::SHEET_CLOSE_SECS / 2.0);
        let halfway = clock.progress();
        assert!(halfway > 0.0 && halfway < 1.0);
        clock.run(true, motion::SHEET_OPEN_SECS / 4.0);
        assert!(clock.progress() > halfway && !clock.is_open());
        clock.run(false, motion::SHEET_CLOSE_SECS);
        assert!(clock.is_closed());
    }
    {
        let closed = SheetClock::CLOSED.pose();
        let open = SheetClock::OPEN.pose();
        assert_eq!(open, motion::SheetPose::REST);
        assert_eq!(closed.opacity, 0.0);
        assert!(closed.dy < 0.0);
        let mut mid = SheetClock::CLOSED;
        mid.run(true, motion::SHEET_OPEN_SECS / 2.0);
        let pose = mid.pose();
        assert!(pose.opacity > closed.opacity && pose.opacity < open.opacity);
        assert!(pose.dy > closed.dy && pose.dy < open.dy);
    }
}

#[test]
fn a_card_is_dealt_small_and_unseen_from_its_slot_onto_its_place_and_lifts_away_unseen_when_flicked()
 {
    {
        let from = Rect::from_min_size(Pos2::new(100.0, 500.0), Vec2::splat(36.0));
        let to = Rect::from_min_size(Pos2::new(900.0, 96.0), Vec2::new(300.0, 380.0));
        let start = motion::deal(0.0, from, to);
        assert_eq!(start.center, from.center());
        assert!(start.scale < 1.0);
        assert_eq!(start.opacity, 0.0);
        let mid = motion::deal(0.5, from, to);
        assert!(mid.center.x > from.center().x && mid.center.x < to.center().x);
        let landed = motion::deal(1.0, from, to);
        assert_eq!(landed.center, to.center());
        assert!((landed.scale - 1.0).abs() < 1e-5);
        assert_eq!(landed.angle, 0.0);
        assert_eq!(landed.opacity, 1.0);
    }
    {
        let at = Rect::from_min_size(Pos2::new(900.0, 96.0), Vec2::new(300.0, 380.0));
        assert_eq!(motion::flick(0.0, at).opacity, 1.0);
        let gone = motion::flick(1.0, at);
        assert!(gone.center.y < at.center().y);
        assert_eq!(gone.opacity, 0.0);
        let under = motion::replaced(1.0, at);
        assert!(under.center.y > at.center().y);
        assert!(under.opacity > 0.0 && under.opacity < 1.0);
    }
}

#[test]
fn a_cards_plate_cuts_a_long_name_and_bears_a_cross_only_where_the_card_closes() {
    {
        let ctx = context();
        let mut cut = Vec::new();
        pass(&ctx, |ui| {
            Card::new(CardKind::Resource, "Resource", "Bundle")
                .show(ui, |_, plate| cut.push(plate.name_cut));
            Card::new(
                CardKind::Resource,
                "Resource",
                "A bundle of seventeen very long dried herbs from the far marsh",
            )
            .show(ui, |_, plate| cut.push(plate.name_cut));
        });
        assert_eq!(cut, vec![false, true]);
    }
    {
        let ctx = context();
        let mut crosses = Vec::new();
        pass(&ctx, |ui| {
            let mut closable = Card::new(CardKind::Active, "Active skill", "Cleave");
            closable.close = Some("Close");
            crosses.push(closable.show(ui, |_, _| {}).close.is_some());
            crosses.push(
                Card::new(CardKind::Passive, "Passive skill", "Thick Skin")
                    .show(ui, |_, _| {})
                    .close
                    .is_some(),
            );
        });
        assert_eq!(crosses, vec![true, false]);
    }
}

#[test]
fn what_a_layer_was_painted_since_a_mark_is_lifted_off_it_as_the_triangles_it_would_draw() {
    let ctx = context();
    let layer = egui::LayerId::new(egui::Order::Middle, egui::Id::new("card on its layer"));
    let under = Rect::from_min_size(Pos2::new(20.0, 20.0), Vec2::new(60.0, 60.0));
    let card = Rect::from_min_size(Pos2::new(100.0, 100.0), Vec2::new(300.0, 380.0));
    let mut lifted = Vec::new();
    let mut left = 0;
    pass(&ctx, |ui| {
        let painter = ui.ctx().layer_painter(layer);
        painter.rect_filled(under, 0.0, ink::CREAM);
        let mark = motion::mark(ui.ctx(), layer);
        painter.rect_filled(card, 0.0, ink::CREAM);
        lifted = motion::lifted(ui.ctx(), layer, mark);
        left = ui
            .ctx()
            .graphics_mut(|graphics| graphics.entry(layer).all_entries().count());
    });
    assert_eq!(left, 1, "what was painted before the mark stays");
    assert_eq!(lifted.len(), 1);
    let taken = lifted[0].mesh.calc_bounds();
    assert!(
        (taken.min - card.min).length() < 2.0 && (taken.max - card.max).length() < 2.0,
        "{taken:?}"
    );
}

#[test]
fn every_card_is_one_size_whatever_it_holds_and_however_it_is_dressed() {
    let ctx = context();
    let crest = 18.0;
    let dress = CardDress {
        label: Some("Epic"),
        border: BorderLook::Double {
            width: 3.0,
            gap: 2.0,
        },
        corners: CornerLook::Notched { size: 4.0 },
        crest: CrestLook::Icon { size: crest },
        name_band: NameBandLook::Ribbon {
            overhang: 6.0,
            icon: true,
        },
        label_line: LabelLineLook::Strip,
        art: ArtLook::Inset { margin: 6.0 },
        paper: PaperLook::Tinted { strength: 0.25 },
        dividers: DividerLook::Gradient,
        halo: HaloLook::Glow { spread: 12.0 },
        ..CardDress::PLAIN
    };
    let mut shown = Vec::new();
    pass(&ctx, |ui| {
        for (name, lines, dress) in [
            ("Rusty Sword", 1, CardDress::PLAIN),
            ("A long errand", 40, CardDress::PLAIN),
            ("Moon Charm", 1, dress),
        ] {
            let mut card = Card::new(CardKind::Equipment, "Equipment", name);
            card.dress = dress;
            let response = card.show(ui, |ui, plate| {
                card::heading(ui, plate, "grants while equipped");
                for line in 0..lines {
                    card::fact(ui, &format!("Line {line}"));
                }
            });
            shown.push((response.rect, response.frame));
        }
    });
    let [
        (short, short_frame),
        (long, long_frame),
        (dressed, dressed_frame),
    ] = shown[..]
    else {
        panic!("three cards");
    };
    let size = Vec2::new(card::WIDTH, card::HEIGHT);
    assert_eq!(short.size(), size);
    assert_eq!(long.size(), size);
    assert_eq!(short_frame.size(), long_frame.size());
    assert_eq!(dressed_frame.size(), short_frame.size());
    assert_eq!(dressed.width(), card::WIDTH);
    assert!(
        dressed.height() - card::HEIGHT >= crest,
        "a crest rises over the card: {}",
        dressed.height()
    );
    assert!(dressed.contains_rect(dressed_frame));
    {
        let ctx = context();
        let pane = CardPane {
            size: Vec2::new(320.0, 300.0),
            foot: controls::CONTROL_HEIGHT,
        };
        let mut rooms = Vec::new();
        pass(&ctx, |ui| {
            rooms.push(pane.show(ui, |_| {}, |_| {}).rect.size());
            let full = pane.show(
                ui,
                |ui| {
                    Card::new(CardKind::Equipment, "Equipment", "Rusty Sword").show(ui, |ui, _| {
                        for _ in 0..40 {
                            card::fact(ui, "A long line of facts about the sword.");
                        }
                    });
                },
                |ui| {
                    controls::primary(ui, "Sell 2 for 4 Gold");
                    controls::button(ui, "All 4");
                },
            );
            rooms.push(full.rect.size());
        });
        assert_eq!(rooms, vec![pane.size, pane.size]);
    }
}

#[test]
fn a_card_holding_more_than_it_has_room_for_scrolls_it_by_a_bar_inside_its_frame() {
    let ctx = context();
    let mut shown = Vec::new();
    // A card learns how much it holds as it writes it, so its bar stands from the next pass on.
    for _ in 0..2 {
        shown.clear();
        pass(&ctx, |ui| {
            for (name, lines) in [("Rusty Sword", 1), ("A long errand", 40)] {
                let mut room = Rect::NOTHING;
                let response =
                    Card::new(CardKind::Equipment, "Equipment", name).show(ui, |ui, _| {
                        room = ui.max_rect();
                        for line in 0..lines {
                            card::fact(ui, &format!("Line {line}"));
                        }
                    });
                shown.push((room, response.frame));
            }
        });
    }
    let [(short, short_frame), (long, long_frame)] = shown[..] else {
        panic!("two cards");
    };
    let beside = |room: Rect, frame: Rect| frame.right() - room.right();
    assert!(
        beside(long, long_frame) > beside(short, short_frame),
        "what overruns the card leaves its bar a lane inside the frame: {long:?} in {long_frame:?}"
    );
    assert_eq!(
        long.left() - long_frame.left(),
        short.left() - short_frame.left()
    );
}

#[test]
fn a_pane_and_its_bar_stay_where_they_are_whatever_it_holds() {
    let bar = |across: f32| {
        let ctx = context();
        let room = Rect::from_min_size(Pos2::new(40.0, 40.0), Vec2::new(200.0, 120.0));
        let mut bar = Rect::NOTHING;
        // The bar comes in over the first frames the pane has more than it can show.
        for frame in 0..60 {
            let input = egui::RawInput {
                time: Some(f64::from(frame) / 60.0),
                ..egui::RawInput::default()
            };
            let mut output = ctx.run_ui(input, |ui| {
                let area = egui::ScrollArea::vertical();
                sheet::scroll_pane(ui, Pane::bare(room), area, |ui| {
                    ui.allocate_exact_size(Vec2::new(across, 400.0), egui::Sense::hover());
                });
            });
            output.textures_delta.clear();
            bar = (output.shapes.iter())
                .map(|clipped| clipped.shape.visual_bounding_rect())
                .filter(|drawn| drawn.is_positive())
                .fold(Rect::NOTHING, Rect::union);
        }
        bar
    };
    let fits = bar(150.0);
    assert!(fits.is_positive(), "the pane has a bar");
    assert_eq!(bar(260.0), fits);
}

#[test]
fn a_picture_as_tall_as_its_column_is_wide_keeps_its_size_whatever_room_the_column_has() {
    for height in 380..400 {
        let ctx = context();
        let column = Rect::from_min_size(Pos2::ZERO, Vec2::new(400.0, height as f32));
        let mut sizes = Vec::new();
        for _ in 0..6 {
            pass(&ctx, |ui| {
                ui.scope_builder(egui::UiBuilder::new().max_rect(column), |ui| {
                    panel::scrolled(ui, |ui| {
                        let side = ui.available_width();
                        ui.allocate_space(Vec2::splat(side));
                        sizes.push(side);
                    });
                });
            });
        }
        assert!(
            sizes.windows(2).all(|pair| pair[0] == pair[1]),
            "in {height}: {sizes:?}"
        );
    }
}

#[test]
fn a_card_turns_toward_the_pointer_by_degrees_and_lies_flat_again_once_it_leaves() {
    let flat = Rect::from_min_size(Pos2::new(100.0, 100.0), Vec2::new(300.0, 400.0));
    let (most, settles_in, frame) = (4.0, 0.25, 1.0 / 60.0);
    let settled = |from: CardTilt, pointer: Option<Pos2>| {
        (0..60).fold(from, |tilt, _| {
            tilt.toward(pointer, flat, most, settles_in, frame)
        })
    };
    let near = |tilt: CardTilt, aside: f32, above: f32| {
        (tilt.aside - aside).abs() < 0.01 && (tilt.above - above).abs() < 0.01
    };

    let first = CardTilt::FLAT.toward(Some(flat.right_center()), flat, most, settles_in, frame);
    assert!(first.aside > 0.0 && first.aside < most / 2.0, "{first:?}");

    let right = settled(CardTilt::FLAT, Some(flat.right_center()));
    assert!(near(right, most, 0.0), "{right:?}");
    let corner = settled(right, Some(flat.left_top()));
    assert!(near(corner, -most, -most), "{corner:?}");
    let middle = settled(corner, Some(flat.center()));
    assert!(near(middle, 0.0, 0.0), "{middle:?}");
    for gone in [None, Some(flat.right_center() + Vec2::new(40.0, 0.0))] {
        let left = settled(right, gone);
        assert!(near(left, 0.0, 0.0), "{left:?}");
    }
}

#[test]
fn a_sheet_lays_its_parts_out_and_shrinks_its_cross_when_small() {
    let ctx = context();
    pass(&ctx, |ui| {
        let sheet = Sheet {
            title: Some("Inventory"),
            closable: true,
            curl: true,
            depth: Depth::Front,
        };
        let rect = Rect::from_min_size(Pos2::new(100.0, 100.0), Vec2::new(400.0, 230.0));
        let parts = sheet.paint(ui.painter(), rect);
        assert!(rect.contains_rect(parts.body));
        assert!(parts.body.min.y >= parts.band.max.y);
        let cross = parts.cross.unwrap();
        assert!(rect.contains_rect(cross));
        let curl = parts.curl.unwrap();
        assert_eq!(curl.max, rect.max);
        let small = sheet.paint(
            ui.painter(),
            Rect::from_min_size(Pos2::new(100.0, 100.0), Vec2::splat(100.0)),
        );
        assert!(small.cross.unwrap().width() < cross.width());
    });
}

#[test]
fn a_row_under_the_pointer_is_lit_unless_its_list_lights_the_selection_alone() {
    let lit_rows = |hover: RowHover| {
        let ctx = context();
        let mut lit = 0;
        for _ in 0..3 {
            let input = egui::RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(1280.0, 720.0))),
                events: vec![egui::Event::PointerMoved(Pos2::new(100.0, 12.0))],
                ..egui::RawInput::default()
            };
            let mut output = ctx.run_ui(input, |ui| {
                for selected in [false, true] {
                    let look = RowLook {
                        selected,
                        hover,
                        ..RowLook::default()
                    };
                    controls::row(ui, look, |ui| ui.label("A choice"));
                }
            });
            output.textures_delta.clear();
            lit = washes(&output.shapes);
        }
        lit
    };
    assert_eq!(
        lit_rows(RowHover::Lit),
        2,
        "the row under the pointer is lit beside the selected one"
    );
    assert_eq!(
        lit_rows(RowHover::Unlit),
        1,
        "only the selected row is lit, whatever the pointer rests on"
    );
}

fn washes(shapes: &[egui::epaint::ClippedShape]) -> usize {
    fn count(shape: &egui::Shape) -> usize {
        match shape {
            egui::Shape::Vec(shapes) => shapes.iter().map(count).sum(),
            egui::Shape::Rect(rect) => usize::from(rect.fill == ink::gold_wash(0.2)),
            _ => 0,
        }
    }
    shapes.iter().map(|clipped| count(&clipped.shape)).sum()
}

/// Controls of every kind stand side by side in one bar or another, and line up whichever they are.
#[test]
fn controls_of_every_kind_stand_as_tall_side_by_side() {
    let ctx = context();
    let mut heights = Vec::new();
    pass(&ctx, |ui| {
        ui.horizontal(|ui| {
            let mut laid = |kind: &'static str, add: &mut dyn FnMut(&mut Ui)| {
                heights.push((kind, ui.scope(add).response.rect.height()));
            };
            let (mut on, mut slid) = (true, 0.5);
            let (mut typed, mut sought) = ("Harbour".to_owned(), String::new());
            let cap = KeyCap::text("Enter");
            laid("button", &mut |ui| {
                controls::button(ui, "Buy");
            });
            laid("primary", &mut |ui| {
                controls::primary(ui, "Confirm");
            });
            laid("danger", &mut |ui| {
                controls::danger(ui, "Abandon");
            });
            laid("marked", &mut |ui| {
                controls::marked(ui, Mark::Plus, "Add");
            });
            laid("keyed", &mut |ui| {
                controls::keyed(ui, "Play", Some(&cap), true);
            });
            laid("mode", &mut |ui| {
                controls::mode(ui, Mark::Grip, "Select", true);
            });
            laid("toggle", &mut |ui| {
                controls::marked_toggle(ui, Mark::Speaker, "Listen", &mut on);
            });
            laid("tool", &mut |ui| {
                controls::tool(ui, Mark::Plus, "Closer", true);
            });
            laid("slider", &mut |ui| {
                controls::slider(ui, &mut slid, 0.0..=1.0);
            });
            laid("dropdown", &mut |ui| {
                controls::dropdown(ui, "Sort");
            });
            laid("combo", &mut |ui| {
                let combo = controls::combo("combo").selected_text("Day");
                combo.show_ui(ui, |_| {});
            });
            laid("menu", &mut |ui| {
                menu::button(ui, "Seen at", |_| {});
            });
            laid("marked menu", &mut |ui| {
                MenuButton::new("Show").marked(Mark::Eye).show(ui, |_| {});
            });
            laid("menu cut short", &mut |ui| {
                let cut = MenuButton::new("Show what stands here").width(70.0);
                cut.show(ui, |_| {});
            });
            laid("plain", &mut |ui| {
                let _ = ui.button("Another program");
            });
            laid("plain with a mark", &mut |ui| {
                ui.add(egui::Button::new((Mark::Eye.text(16.0), "Warnings")));
            });
            laid("plain menu", &mut |ui| {
                ui.menu_button("When", |_| {});
            });
            laid("choice", &mut |ui| {
                let _ = ui.selectable_label(true, face::body("Dawn"));
            });
            laid("box", &mut |ui| {
                InputField::new(&mut typed).width(90.0).show(ui);
            });
            laid("search", &mut |ui| {
                ui.set_max_width(90.0);
                input::search(ui, &mut sought, "Filter…", None);
            });
        });
    });
    let uneven = (heights.iter())
        .filter(|(_, height)| *height != controls::CONTROL_HEIGHT)
        .collect::<Vec<_>>();
    assert!(uneven.is_empty(), "{uneven:?}");
}

#[test]
fn a_sheet_in_motion_keeps_its_pin_where_it_falls_within_a_pixel_at_rest() {
    let ctx = context();
    let rect = Rect::from_min_size(Pos2::new(210.3, 140.6), Vec2::new(400.0, 230.0));
    let pin = Pos2::new(355.25, 148.75);
    let within = |at: Pos2| at - Pos2::new(at.x.round(), at.y.round());
    let mut clock = SheetClock::CLOSED;
    for _ in 0..12 {
        clock.run(true, motion::SHEET_OPEN_SECS / 12.0);
        let posed = clock.pose().transform(&ctx, rect, pin) * pin;
        let drift = within(posed) - within(pin);
        assert!(drift.length() < 1e-3, "drifted {drift:?} within its pixel");
    }
}

#[test]
fn any_colour_reads_as_text_over_the_dark_and_one_that_already_does_is_left_as_it_is() {
    let dim = [
        egui::Color32::BLACK,
        egui::Color32::from_rgb(128, 128, 128),
        ink::TYRIAN,
        ink::AZURE,
        ink::RUBRIC,
    ];
    for color in dim {
        let read = ink::contrast(ink::legible(color, ink::VEIL), ink::VEIL);
        assert!(read >= ink::READABLE, "{color:?} reads at {read}");
    }
    assert_eq!(ink::legible(ink::SPRING, ink::VEIL), ink::SPRING);
}

#[test]
fn labels_laid_apart_never_overlap_and_only_those_that_would_move() {
    let label = |x: f32, y: f32| Rect::from_min_size(Pos2::new(x, y), Vec2::new(120.0, 20.0));
    let cases = [
        vec![label(100.0, 300.0), label(100.0, 300.0)],
        vec![
            label(100.0, 300.0),
            label(100.0, 300.0),
            label(100.0, 300.0),
        ],
        vec![label(100.0, 300.0), label(160.0, 310.0), label(40.0, 290.0)],
        vec![label(100.0, 300.5), label(100.3, 279.7), label(99.9, 300.2)],
        vec![label(100.0, 300.0), label(400.0, 300.0)],
    ];
    let apart = 4.0;
    for case in cases {
        let mut laid = case.clone();
        ui::float::lay_apart(&mut laid, apart);
        assert_eq!(laid[0], case[0], "the first keeps its place");
        for (i, rect) in laid.iter().enumerate() {
            assert_eq!(rect.size(), case[i].size());
            assert_eq!(rect.left(), case[i].left(), "a label only rises");
            assert!(rect.top() <= case[i].top(), "a label only rises");
            let clear = |other: &Rect| {
                rect.right() + apart <= other.left() + 1e-3
                    || other.right() + apart <= rect.left() + 1e-3
                    || rect.bottom() + apart <= other.top() + 1e-3
                    || other.bottom() + apart <= rect.top() + 1e-3
            };
            for other in &laid[..i] {
                assert!(clear(other), "{rect:?} comes near {other:?} in {case:?}");
            }
            let near_none_before = case[..i].is_empty()
                || laid[..i].iter().all(|other| {
                    let start = case[i];
                    start.right() + apart <= other.left()
                        || other.right() + apart <= start.left()
                        || start.bottom() + apart <= other.top()
                        || other.bottom() + apart <= start.top()
                });
            if near_none_before {
                assert_eq!(
                    *rect, case[i],
                    "a label clear of the others keeps its place"
                );
            }
        }
    }
}

/// A card set down in a scene stands as near the middle of the screen as it can while covering as
/// little as it can of the outlines it had rather not cover, the dialogue counting double, and
/// keeping as much of itself on the screen as it can.
#[test]
fn a_card_set_down_in_a_scene_weighs_the_middle_against_what_it_covers_and_the_screen() {
    let screen = Rect::from_min_max(Pos2::ZERO, Pos2::new(1280.0, 720.0));
    let card = Vec2::new(300.0, 415.0);
    let middle = screen.center();
    let margin = 20.0;
    let corners = |rect: Rect| {
        [
            rect.left_top(),
            rect.right_top(),
            rect.right_bottom(),
            rect.left_bottom(),
        ]
    };
    let person = |rect: Rect| CoverPenalty::over([corners(rect)], margin, 1.0);
    let dialogue = |rect: Rect| CoverPenalty::over([corners(rect)], margin, 2.0);
    let set_down = |covers: &[CoverPenalty]| {
        Rect::from_min_size(
            ui::float::least_penalized_spot(card, screen, covers, middle),
            card,
        )
    };

    let alone = set_down(&[]);
    assert!(
        alone.center().distance(middle) < 1.0,
        "with nothing in its way the card stands in the middle, not at {alone:?}"
    );

    let someone = Rect::from_min_max(Pos2::new(560.0, 200.0), Pos2::new(720.0, 720.0));
    let beside = set_down(&[person(someone)]);
    let kept_clear = someone.expand(margin);
    assert!(
        (beside.left() - kept_clear.right()).abs() < 1.0
            || (kept_clear.left() - beside.right()).abs() < 1.0,
        "with room beside someone in the middle, the card stands right beside them, its margin \
         out, not at {beside:?}"
    );

    let (lean_top, lean_foot) = (Pos2::new(1040.0, 0.0), Pos2::new(240.0, 720.0));
    let leaning = CoverPenalty::over([[Pos2::new(240.0, 0.0), lean_top, lean_foot]], 0.0, 1.0);
    let by_the_lean = set_down(&[leaning]).center();
    let open_side = (lean_foot - lean_top).x * (by_the_lean - lean_top).y
        - (lean_foot - lean_top).y * (by_the_lean - lean_top).x;
    assert!(
        by_the_lean.x < lean_top.x && open_side < 0.0,
        "with someone leaning across the middle, the card stands in the room their lean leaves \
         within their bounds, not at {by_the_lean:?}"
    );

    let left = Rect::from_min_max(Pos2::ZERO, Pos2::new(640.0, 720.0));
    let right = Rect::from_min_max(Pos2::new(640.0, 0.0), Pos2::new(1280.0, 720.0));
    for (case, said, beside_it) in [
        (
            "the dialogue on the left and a person on the right",
            left,
            right,
        ),
        (
            "a person on the left and the dialogue on the right",
            right,
            left,
        ),
    ] {
        let placed = set_down(&[dialogue(said), person(beside_it)]);
        assert!(
            !placed.intersects(said.expand(margin - 1.0)),
            "with {case} filling the screen, the card covers the person and not the dialogue, \
             not at {placed:?}"
        );
        assert!(
            screen.expand(0.5).contains_rect(placed),
            "with {case} filling the screen, the card covers rather than leave it, not at {placed:?}"
        );
    }
}

/// Each conversation a card was set down in, as the screen showed it once settled: the card's
/// size, the parts of the dialogue, the panels and each body's parts, and where a person would set
/// the card down.
#[derive(serde::Deserialize)]
struct SetDownScene {
    name: String,
    card: [f32; 2],
    screen: [f32; 4],
    dialogue: Vec<[f32; 4]>,
    panels: Vec<[f32; 4]>,
    bodies: Vec<Vec<Vec<[f32; 2]>>>,
    wanted: [f32; 2],
}

/// In every conversation a card was set down in, it stands about where a person would set it.
#[test]
fn a_card_set_down_in_a_scene_stands_where_a_person_would_set_it() {
    let scenes: Vec<SetDownScene> =
        serde_json::from_str(include_str!("set_down_scenes.json")).expect("the scenes parse");
    let rect = |r: [f32; 4]| Rect::from_min_max(Pos2::new(r[0], r[1]), Pos2::new(r[2], r[3]));
    let corners = |r: [f32; 4]| {
        let r = rect(r);
        [
            r.left_top(),
            r.right_top(),
            r.right_bottom(),
            r.left_bottom(),
        ]
    };
    let margin = 20.0;
    let mut misses = Vec::new();
    for scene in scenes {
        let screen = rect(scene.screen);
        let covers: Vec<CoverPenalty> = std::iter::once(CoverPenalty::over(
            scene.dialogue.iter().map(|part| corners(*part)),
            margin,
            2.0,
        ))
        .chain(
            scene
                .panels
                .iter()
                .map(|panel| CoverPenalty::over([corners(*panel)], margin, 1.0)),
        )
        .chain(scene.bodies.iter().map(|body| {
            CoverPenalty::over(
                body.iter().map(|part| {
                    part.iter()
                        .map(|p| Pos2::new(p[0], p[1]))
                        .collect::<Vec<_>>()
                }),
                margin,
                1.0,
            )
        }))
        .collect();
        let card = Vec2::new(scene.card[0], scene.card[1]);
        let at = ui::float::least_penalized_spot(card, screen, &covers, screen.center());
        let wanted = Pos2::new(scene.wanted[0], scene.wanted[1]);
        if at.distance(wanted) > NEAR_WANTED {
            misses.push(format!(
                "{}: the card stands at {at:?}, not near {wanted:?}",
                scene.name
            ));
        }
    }
    assert!(misses.is_empty(), "{}", misses.join("\n"));
}

const NEAR_WANTED: f32 = 40.0;
