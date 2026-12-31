//! The interface page: what the game fills each of the engine's own pictures, sounds, effects and
//! colours with, beside the effect of the slot last pressed.

use engine::core::content::{AssetKind, ContentFile, GameText, ImageRef, locate, parent_of};
use engine::core::math::ColorGradient;
use engine::core::vfx::{ParamKind, VfxDef};
use engine::field;
use engine::systems::GameSettings;
use engine::systems::attention::{MARK_PICTURE_SIZE, MarkPicture};
use engine::systems::interface::{self, CursorPicture, InterfaceEffect, InterfaceSettings, Slots};
use engine::systems::notification::pop::PopShader;
use image::{DynamicImage, GenericImageView};
use serde_json::{Map, Value};
use strum::VariantArray;
use ui::egui::{self, Color32, Rect, Sense, Ui, Vec2};
use ui::glyph::{self, Mark};
use ui::input::{InputField, NumberField};
use ui::{controls, face, panel, sheet, space, theme};

use super::own_row::OwnRow;
use super::vfx;
use crate::app::Editor;
use crate::forms::{self, FieldOf, FormChange, FormCx, PageCategory};
use crate::mentions;
use crate::names::title_of_file;
use crate::picker;
use crate::project::FileBytes;
use crate::row_form::{self, settings};
use crate::rows::name_from;
use crate::schema;

#[derive(Default)]
pub struct InterfaceView {
    /// The slot whose picture stands large, by its place in the settings.
    open: Option<String>,
    crop: Option<Crop>,
    /// The slot whose effect plays beside the page.
    plays: Option<InterfaceEffect>,
    new_mark: Option<NewMark>,
    /// The sounds pressed this pass.
    heard: Vec<String>,
}

/// A mark of the game's own that is still to be added.
#[derive(Default)]
struct NewMark {
    name: String,
    picked: Option<Picked>,
    /// Whether its box was drawn already, which has the keyboard as it opens.
    shown: bool,
}

/// A picture chosen for the slot at `slot` that isn't of the slot's size, and the square of it
/// taken.
struct Crop {
    slot: String,
    name: String,
    picture: DynamicImage,
    /// Where the part taken is kept, once it is in the game.
    file: String,
    texture: Option<egui::TextureHandle>,
    corner: Vec2,
    side: f32,
}

pub(crate) fn show(editor: &mut Editor, ui: &mut Ui) {
    let mut view = std::mem::take(&mut editor.views.interface);
    panel::page_column(ui, "interface page", |ui| {
        row_form::padded(ui, |ui| {
            settings::page(editor, ui, "The interface", |ui, cx, value| {
                headings(ui, cx, &mut view, value)
            });
        });
    });
    let sounds = &mut editor.views.sound;
    sounds.play.append(&mut view.heard);
    let plays = view.plays;
    editor.views.interface = view;
    panel::scrolled(ui, |ui| {
        crate::shell::preview_heading(ui);
        let shown = plays.zip(editor.loaded()).and_then(|(slot, content)| {
            let effect = *interface::slots::of(&content).effects.get(slot)?;
            Some((slot, effect.path(&content).to_owned()))
        });
        match shown {
            Some((slot, path)) => {
                sheet::section(ui, &schema::title(slot.into()));
                vfx::show_played(editor, ui, &path);
            }
            None => {
                ui.label(theme::muted("Press an effect to see it play"));
            }
        }
    });
}

/// What fills a slot of a table, which says how its row shows it.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Fills {
    Cursor,
    Picture,
    Mark,
    OwnMark,
    Sound,
    Effect,
    Pop,
    Gradient,
    Plain,
}

fn headings(
    ui: &mut Ui,
    cx: &mut FormCx,
    view: &mut InterfaceView,
    value: &mut Value,
) -> FormChange {
    let path = field!(GameSettings, interface);
    let name = &path[1..];
    let group = schema::non_null(cx.root, schema::property(cx.root, name));
    let mut held = value.get(name).cloned().unwrap_or_default();
    if !held.is_object() {
        held = Value::Object(Map::new());
    }
    let mut changed = FormChange::default();
    let tables = [
        ("Cursors", field!(InterfaceSettings, cursors), Fills::Cursor),
        ("Icons", field!(InterfaceSettings, icons), Fills::Picture),
        ("Marks", field!(InterfaceSettings, marks), Fills::Mark),
        ("Sounds", field!(InterfaceSettings, sounds), Fills::Sound),
        ("Effects", field!(InterfaceSettings, effects), Fills::Effect),
        (
            "Pop-up numbers",
            field!(InterfaceSettings, pops),
            Fills::Pop,
        ),
        (
            "Cards",
            field!(InterfaceSettings, card_colours),
            Fills::Gradient,
        ),
        (
            "Chat",
            field!(InterfaceSettings, chat_colours),
            Fills::Plain,
        ),
    ];
    let own_marks = field!(InterfaceSettings, own_marks);
    let mut apart: Vec<&str> = vec![&own_marks[1..]];
    for (title, table, fills) in tables {
        apart.push(&table[1..]);
        cx.in_category(ui, Some(PageCategory::titled(title)), false, |ui, cx| {
            let schema = schema::property(group, &table[1..]);
            let slots = schema::properties(schema::non_null(cx.root, schema));
            let object = table_in(&mut held, table);
            for (slot, schema) in slots {
                let at = format!("{path}{table}/{slot}");
                let field = FieldOf {
                    name: slot,
                    schema,
                    required: true,
                };
                changed |= slot_row(ui, cx, view, (field, fills), &at, object);
            }
            if fills == Fills::Mark {
                space::group(ui);
                ui.label(face::small_faint("this game's own"));
                let at = format!("{path}{own_marks}");
                let schema = schema::property(group, &own_marks[1..]);
                let first = object.values().find(|mark| mark.is_string()).cloned();
                let object = table_in(&mut held, own_marks);
                changed |= own(ui, cx, view, (schema, first), &at, object);
            }
        });
    }
    cx.in_category(
        ui,
        Some(PageCategory::titled("Character select")),
        false,
        |ui, cx| {
            changed |= forms::object_without(ui, cx, group, &mut held, path, &apart);
        },
    );
    if changed.is_some() {
        value[name] = held;
    }
    changed
}

/// The slots of `held` under `table`, which are there from now.
fn table_in<'v>(held: &'v mut Value, table: &str) -> &'v mut Map<String, Value> {
    let slots = &mut held[&table[1..]];
    if !slots.is_object() {
        *slots = Value::Object(Map::new());
    }
    slots.as_object_mut().expect("made an object above")
}

fn slot_row(
    ui: &mut Ui,
    cx: &mut FormCx,
    view: &mut InterfaceView,
    (field, fills): (FieldOf, Fills),
    at: &str,
    object: &mut Map<String, Value>,
) -> FormChange {
    let row = OwnRow {
        label: &field.label(),
        about: forms::explanation(cx.root, field.schema),
        field,
        path: at,
        width: None,
        back: None,
    };
    row.show(ui, cx, object, |ui, cx, value| match fills {
        Fills::Cursor => forms::as_type(ui, cx, value, at, |ui, cx, cursor| {
            pointer(ui, cx, view, cursor, at)
        }),
        Fills::Picture => {
            let mut picture = value.as_str().unwrap_or_default().to_owned();
            let chosen = pictured(ui, cx, view, &mut picture, at, None);
            taken(value, picture, at, chosen)
        }
        Fills::Mark => {
            let mut picture = value.as_str().unwrap_or_default().to_owned();
            let chosen = pictured(ui, cx, view, &mut picture, at, Some(MARK_PICTURE_SIZE));
            taken(value, picture, at, chosen)
        }
        Fills::OwnMark => forms::as_type(ui, cx, value, at, |ui, cx, mark: &mut MarkPicture| {
            let mut changed = forms::text_of(ui, cx, &mut mark.name, &format!("{at}/name"));
            let mut picture = mark.picture.path();
            if pictured(ui, cx, view, &mut picture, at, Some(MARK_PICTURE_SIZE)) {
                mark.picture = ImageRef::new(picture);
                changed = FormChange::at(at);
            }
            changed
        }),
        Fills::Sound => {
            let mut changed = FormChange::default();
            let sound = value.as_str().map(str::to_owned);
            ui.horizontal(|ui| {
                let play = glyph::button(ui, Mark::Play, 16.0, theme::TEXT, "Play");
                if let Some(sound) = sound.filter(|_| play.clicked()) {
                    view.heard.push(sound);
                }
                changed = forms::value(ui, cx, field.schema, value, at);
            });
            changed
        }
        Fills::Effect => {
            let mut slots = InterfaceEffect::VARIANTS.iter().copied();
            let slot = slots.find(|slot| <&str>::from(*slot) == field.name);
            let mut changed = FormChange::default();
            let effect = value.as_str().map(str::to_owned);
            ui.horizontal(|ui| {
                let (rect, _) = ui.allocate_exact_size(Vec2::splat(SMALL), Sense::hover());
                sheet::sunk(ui.painter(), rect, 3.0);
                let still = effect.and_then(|path| cx.state.thumbnails.renders.of(ui.ctx(), &path));
                if let Some(still) = still {
                    let shown = rect.shrink(3.0);
                    ui.painter()
                        .image(still, shown, crate::thumbs::FULL_UV, Color32::WHITE);
                }
                if glyph::button(ui, Mark::Play, 16.0, theme::TEXT, "Play").clicked() {
                    view.plays = slot;
                }
                let mut key = value.as_str().unwrap_or_default().to_owned();
                if picker::row_or_input(ui, cx, (VfxDef::TABLE, &[]), &mut key, at) {
                    *value = key.into();
                    changed = FormChange::at(at);
                }
            });
            told_by_the_game(ui, slot.map_or(&[][..], InterfaceEffect::sets));
            changed
        }
        Fills::Pop => {
            let changed = forms::value(ui, cx, field.schema, value, at);
            let slot = PopShader::VARIANTS
                .iter()
                .find(|slot| <&str>::from(**slot) == field.name);
            told_by_the_game(ui, slot.map_or(&[][..], |slot| slot.sets()));
            changed
        }
        Fills::Gradient => forms::as_type(ui, cx, value, at, |ui, _, colours| {
            behind_a_picture(ui, colours, at)
        }),
        Fills::Plain => forms::value(ui, cx, field.schema, value, at),
    })
}

fn taken(value: &mut Value, picture: String, at: &str, chosen: bool) -> FormChange {
    if !chosen {
        return FormChange::default();
    }
    *value = Value::String(picture);
    FormChange::at(at)
}

/// Says which params the engine sets of what fills a slot.
fn told_by_the_game(ui: &mut Ui, sets: &[(&str, ParamKind)]) {
    if sets.is_empty() {
        return;
    }
    let all: Vec<String> = sets
        .iter()
        .map(|(name, kind)| format!("{name}, a {}", kind.said()))
        .collect();
    ui.label(face::small_faint(format!(
        "Set by the game: {}",
        all.join(" · ")
    )));
}

/// The game's own marks, and what adds one.
fn own(
    ui: &mut Ui,
    cx: &mut FormCx,
    view: &mut InterfaceView,
    (schema, first): (&Value, Option<Value>),
    at: &str,
    marks: &mut Map<String, Value>,
) -> FormChange {
    let each = match schema::kind(cx.root, schema::non_null(cx.root, schema)) {
        schema::SchemaKind::Map(each) => each,
        _ => return FormChange::default(),
    };
    let mut changed = FormChange::default();
    let words: Vec<String> = marks.keys().cloned().collect();
    for word in words {
        let field = FieldOf {
            name: &word,
            schema: each,
            required: false,
        };
        let at = format!("{at}/{}", locate::escape(&word));
        changed |= slot_row(ui, cx, view, (field, Fills::OwnMark), &at, marks);
    }
    let Some(mut new) = view.new_mark.take() else {
        if controls::marked(ui, Mark::Plus, "Add mark").clicked() {
            view.new_mark = Some(NewMark::default());
        }
        return changed;
    };
    let beside = first.as_ref().and_then(Value::as_str).unwrap_or_default();
    let word = name_from(&new.name);
    let free = !word.is_empty() && !marks.contains_key(&word);
    let at_new = format!("{at}/ new");
    let mut done = false;
    let mut given_up = false;
    ui.horizontal(|ui| {
        let id = egui::Id::new(("new mark", at));
        let field = mentions::offering(ui, cx.project, id, &mut new.name, |ui, name, holds| {
            let field = InputField::new(name).id(id).hint("What the mark tells");
            let field = if holds { field.holds_focus() } else { field };
            field.width(200.0).show(ui)
        });
        if !std::mem::replace(&mut new.shown, true) {
            field.request_focus();
        }
        let ready = free && new.picked.is_some();
        done = controls::button_if(ui, ready, "Add")
            .on_disabled_hover_text("It needs a name no other mark has, and a picture")
            .clicked();
        done |=
            ready && field.lost_focus() && ui.input(|input| input.key_pressed(egui::Key::Enter));
        given_up = controls::faded(ui, "Cancel").clicked();
    });
    let held = new.picked.as_ref().and_then(|picked| picked.held.clone());
    if let Some(picked) = choosing(ui, cx, &mut view.open, &held.unwrap_or_default(), &at_new) {
        let fits = picked.picture.dimensions() == MARK_PICTURE_SIZE;
        view.crop = (!fits).then(|| Crop::of(&at_new, picked.clone()));
        new.picked = Some(picked);
    }
    let mut crop = view.crop.take_if(|crop| crop.slot == at_new);
    if let Some(crop) = &mut crop {
        crop.show(ui, MARK_PICTURE_SIZE.0);
    }
    if done && let Some(picked) = new.picked.take() {
        let picture = match &crop {
            Some(crop) => bring(cx, beside, &crop.name, &crop.cut(MARK_PICTURE_SIZE)),
            None => picked.kept(cx, beside),
        };
        let named = mentions::written(cx.project, new.name.trim(), "");
        let mark = MarkPicture {
            picture: ImageRef::new(picture),
            name: (cx.project.reader())
                .within(|| GameText::try_from(named))
                .unwrap_or_default(),
        };
        if let Ok(mark) = cx.project.reader().to_json(&mark) {
            marks.insert(word.clone(), mark);
            changed = FormChange::at(&format!("{at}/{word}"));
        }
    }
    if !done && !given_up {
        view.crop = crop.or(view.crop.take());
        view.new_mark = Some(new);
    }
    changed
}

const SMALL: f32 = 34.0;
const LARGE: f32 = 128.0;

/// The picture at `file`, `side` wide and high at the most.
fn drawn(
    ui: &mut Ui,
    cx: &mut FormCx,
    file: &str,
    side: f32,
    name: &str,
) -> (egui::Response, Vec2) {
    let (rect, response) = ui.allocate_exact_size(Vec2::splat(side), Sense::click());
    response.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, name));
    sheet::sunk(ui.painter(), rect, 3.0);
    let picture = cx.state.thumbnails.image(ui.ctx(), cx.files, file);
    let Some(picture) = picture else {
        return (response, Vec2::ONE);
    };
    let size = Vec2::new(picture.size[0] as f32, picture.size[1] as f32);
    let shown = rect.shrink(3.0);
    let scale = (shown.size() / size).min_elem();
    let place = Rect::from_center_size(shown.center(), size * scale);
    let whole = Rect::from_min_max(egui::Pos2::ZERO, egui::pos2(1.0, 1.0));
    ui.painter()
        .image(picture.texture.id(), place, whole, Color32::WHITE);
    let response = egui::Response {
        rect: place,
        ..response
    };
    (response, size)
}

/// A pointer's picture, large once pressed, where a click says which spot of it does the pointing.
fn pointer(
    ui: &mut Ui,
    cx: &mut FormCx,
    view: &mut InterfaceView,
    cursor: &mut CursorPicture,
    at: &str,
) -> FormChange {
    let mut changed = FormChange::default();
    let file = cursor.picture.path();
    let open = view.open.as_deref() == Some(at);
    let mut chosen = file.clone();
    if pictured(ui, cx, view, &mut chosen, at, None) {
        cursor.picture = ImageRef::new(chosen);
        cursor.point = [0, 0];
        return FormChange::at(at);
    }
    if !open {
        return changed;
    }
    ui.horizontal_top(|ui| {
        let (large, size) = drawn(
            ui,
            cx,
            &file,
            LARGE,
            "Click the spot that does the pointing",
        );
        let per_pixel = large.rect.size() / size;
        if let Some(pressed) = large.interact_pointer_pos().filter(|_| large.clicked()) {
            let pixel = ((pressed - large.rect.min) / per_pixel).floor();
            let pixel = pixel.clamp(Vec2::ZERO, size - Vec2::ONE);
            cursor.point = [pixel.x as u16, pixel.y as u16];
            changed = FormChange::at(at);
        }
        let [x, y] = cursor.point.map(f32::from);
        let spot = large.rect.min + (Vec2::new(x, y) + Vec2::splat(0.5)) * per_pixel;
        for (radius, colour) in [(5.0, theme::RAISED), (4.0, theme::DANGER)] {
            let ring = egui::Stroke::new(1.5, colour);
            ui.painter().circle_stroke(spot, radius, ring);
        }
        ui.vertical(|ui| {
            let [x, y] = &mut cursor.point;
            if NumberField::of((at, "point"), [x, y])
                .unit("px")
                .width(110.0)
                .show(ui)
            {
                changed = FormChange::at(at);
            }
        });
    });
    changed
}

/// A slot's picture, small beside what chooses it; one that must be of `size` is cut to it as it
/// is chosen, in a frame that stays to be dragged. Whether another was taken.
fn pictured(
    ui: &mut Ui,
    cx: &mut FormCx,
    view: &mut InterfaceView,
    file: &mut String,
    at: &str,
    size: Option<(u32, u32)>,
) -> bool {
    if let Some(picked) = choosing(ui, cx, &mut view.open, file, at) {
        view.crop = None;
        match size.filter(|size| *size != picked.picture.dimensions()) {
            None => *file = picked.kept(cx, file),
            Some(size) => {
                let mut crop = Crop::of(at, picked);
                crop.file = bring(cx, file, &crop.name, &crop.cut(size));
                file.clone_from(&crop.file);
                view.crop = Some(crop);
            }
        }
        return true;
    }
    let (Some(size), Some(crop)) = (size, &mut view.crop) else {
        return false;
    };
    if crop.slot != at {
        return false;
    }
    if crop.file != *file {
        view.crop = None;
        return false;
    }
    match crop.show(ui, size.0) {
        Framing::Stands => false,
        Framing::Done => {
            view.crop = None;
            false
        }
        Framing::Moved => {
            bring_as(cx, &crop.file, &crop.cut(size));
            true
        }
    }
}

/// A picture as it is chosen, which the game has or doesn't.
#[derive(Clone)]
struct Picked {
    name: String,
    picture: DynamicImage,
    /// Where it is in the game already.
    held: Option<String>,
}

impl Picked {
    /// Where the game keeps the whole of it, brought beside the picture at `beside` if it isn't in
    /// the game.
    fn kept(self, cx: &mut FormCx, beside: &str) -> String {
        let Picked {
            name,
            picture,
            held,
        } = self;
        held.unwrap_or_else(|| bring(cx, beside, &name, &picture))
    }
}

/// The picture at `file`, small beside what chooses another: the one that was.
fn choosing(
    ui: &mut Ui,
    cx: &mut FormCx,
    large: &mut Option<String>,
    file: &str,
    at: &str,
) -> Option<Picked> {
    let mut source = None;
    let mut held = file.to_owned();
    ui.horizontal(|ui| {
        let (small, _) = drawn(ui, cx, file, SMALL, "Show it large");
        if small.clicked() {
            let open = large.as_deref() == Some(at);
            *large = (!open).then(|| at.to_owned());
        }
        if glyph::button(ui, Mark::Folder, 16.0, theme::TEXT, "Choose a file…").clicked() {
            source = rfd::FileDialog::new()
                .set_title("Choose a picture")
                .add_filter("picture", AssetKind::Image.extensions())
                .pick_file();
        }
        crate::picker::asset_of(ui, cx, AssetKind::Image, &mut held, at);
    });
    let brought = source.and_then(|source| {
        let name = source.file_stem()?.to_string_lossy().into_owned();
        Some((name, FileBytes::from(std::fs::read(&source).ok()?), None))
    });
    let (name, bytes, held) = brought.or_else(|| {
        let bytes = cx.files.get(&held).filter(|_| held != file)?;
        Some((title_of_file(&held), bytes, Some(held)))
    })?;
    match image::load_from_memory(&bytes) {
        Ok(picture) => Some(Picked {
            name,
            picture,
            held,
        }),
        Err(error) => {
            let why = format!("the picture can't be read: {error}");
            cx.state.refuse(at, name, why);
            None
        }
    }
}

/// Has the change to the settings bring `picture` into the game beside the one it takes the place
/// of: the path it gets.
fn bring(cx: &mut FormCx, before: &str, name: &str, picture: &DynamicImage) -> String {
    let folder = match parent_of(before) {
        "" => "ui",
        folder => folder,
    };
    let name = match name_from(name) {
        name if name.is_empty() => "picture".to_owned(),
        name => name,
    };
    let mut path = format!("{folder}/{name}.png");
    let mut number = 2;
    while cx.files.contains(&path) {
        path = format!("{folder}/{name}_{number}.png");
        number += 1;
    }
    bring_as(cx, &path, picture);
    path
}

fn bring_as(cx: &mut FormCx, path: &str, picture: &DynamicImage) {
    let mut png = std::io::Cursor::new(Vec::new());
    if picture.write_to(&mut png, image::ImageFormat::Png).is_ok() {
        let bytes = FileBytes::from(png.into_inner());
        cx.state.brings.push((path.to_owned(), bytes));
    }
}

/// How the frame over a picture stands.
enum Framing {
    Stands,
    /// It was let go of over another part.
    Moved,
    Done,
}

impl Crop {
    /// The whole of `picture` as far as a square of it goes, round its middle.
    fn of(slot: &str, picked: Picked) -> Crop {
        let Picked { name, picture, .. } = picked;
        let across = Vec2::new(picture.width() as f32, picture.height() as f32);
        let side = across.min_elem();
        Crop {
            slot: slot.to_owned(),
            name,
            picture,
            file: String::new(),
            texture: None,
            corner: (across - Vec2::splat(side)) / 2.0,
            side,
        }
    }

    /// The square taken, drawn at `size`.
    fn cut(&self, (width, height): (u32, u32)) -> DynamicImage {
        let [x, y] = [self.corner.x, self.corner.y].map(|corner| corner.round() as u32);
        let side = (self.side.round() as u32).max(1);
        self.picture.crop_imm(x, y, side, side).resize_exact(
            width,
            height,
            image::imageops::FilterType::Lanczos3,
        )
    }

    /// The picture with the square of it that is taken, which is dragged.
    fn show(&mut self, ui: &mut Ui, width: u32) -> Framing {
        let across = Vec2::new(self.picture.width() as f32, self.picture.height() as f32);
        let opens = self.texture.is_none();
        let top = ui.cursor().min;
        ui.label(face::small(format!(
            "{} · {} × {}",
            self.name, across.x, across.y
        )));
        let texture = self.texture.get_or_insert_with(|| {
            let pixels = self.picture.to_rgba8();
            let size = [pixels.width() as usize, pixels.height() as usize];
            let image = egui::ColorImage::from_rgba_unmultiplied(size, &pixels);
            ui.ctx()
                .load_texture("crop", image, egui::TextureOptions::LINEAR)
        });
        let scale = CROP / across.max_elem();
        let (rect, dragged) = ui.allocate_exact_size(across * scale, Sense::drag());
        dragged.widget_info(|| {
            let words = "Drag the frame over what to keep";
            egui::WidgetInfo::labeled(egui::WidgetType::Image, true, words)
        });
        self.corner += dragged.drag_delta() / scale;
        let whole = Rect::from_min_max(egui::Pos2::ZERO, egui::pos2(1.0, 1.0));
        ui.painter()
            .image(texture.id(), rect, whole, Color32::WHITE);
        let least = CROP_LEAST.min(across.min_elem());
        let mut framing = Framing::Stands;
        ui.horizontal(|ui| {
            let sized = controls::slider(ui, &mut self.side, least..=across.min_elem());
            let typed = sized.changed() && !sized.dragged();
            if dragged.drag_stopped() || sized.drag_stopped() || typed {
                framing = Framing::Moved;
            }
            if controls::button(ui, "Done").clicked() {
                framing = Framing::Done;
            }
        });
        self.corner = self
            .corner
            .clamp(Vec2::ZERO, across - Vec2::splat(self.side));
        let frame = Rect::from_min_size(
            rect.min + self.corner * scale,
            Vec2::splat(self.side * scale),
        );
        let edge = egui::Stroke::new(2.0, theme::ACCENT);
        ui.painter()
            .rect_stroke(frame, 0.0, edge, egui::StrokeKind::Inside);
        let side = self.side.round();
        if side < width as f32 {
            ui.label(face::small_faint(format!(
                "{side} × {side}, drawn {} its size",
                times(width as f32 / side)
            )));
        }
        if opens {
            let whole = Rect::from_min_max(top, ui.min_rect().max);
            ui.scroll_to_rect(whole, None);
        }
        framing
    }
}

const CROP: f32 = 220.0;
/// The fewest pixels of a picture that still show what it is of.
const CROP_LEAST: f32 = 8.0;

/// How many `times`, in words: *twice*.
fn times(times: f32) -> String {
    let rounded = (times * 10.0).round() / 10.0;
    match rounded {
        2.0 => "twice".to_owned(),
        rounded => format!("{rounded} times"),
    }
}

/// The two colours behind the picture on a card, and a small card in them.
fn behind_a_picture(ui: &mut Ui, colours: &mut ColorGradient, at: &str) -> FormChange {
    let mut changed = FormChange::default();
    ui.horizontal(|ui| {
        for (end, colour) in [("from", &mut colours.from), ("to", &mut colours.to)] {
            if ui::colour::solid(ui, (at, end), &mut colour.0) {
                changed = FormChange::at(at);
            }
        }
        let (rect, _) = ui.allocate_exact_size(CARD, Sense::hover());
        ui.painter().rect_filled(rect, 4.0, theme::RAISED);
        let behind = Rect::from_min_size(rect.min, Vec2::new(CARD.x, CARD.y * 0.6)).shrink(4.0);
        let [from, to] = colours.colors();
        let mut mesh = egui::Mesh::default();
        for (corner, colour) in [
            (behind.left_top(), from),
            (behind.right_top(), from),
            (behind.right_bottom(), to),
            (behind.left_bottom(), to),
        ] {
            mesh.colored_vertex(corner, colour);
        }
        mesh.add_triangle(0, 1, 2);
        mesh.add_triangle(0, 2, 3);
        ui.painter().add(mesh);
        let edge = egui::Stroke::new(1.0, theme::BORDER);
        ui.painter()
            .rect_stroke(rect, 4.0, edge, egui::StrokeKind::Inside);
    });
    changed
}

const CARD: Vec2 = Vec2::new(34.0, 48.0);
