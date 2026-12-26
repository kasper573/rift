//! The sheet over the page of a body just brought in: what the files became, line by line as they
//! proposed it, each to be answered otherwise.

use engine::core::units::Millis;
use engine::systems::actor::body::{ATTACK, BodyDef, HITBOX_HEIGHTS, HITBOX_RADII};
use engine::systems::actor::skeleton::{ClipName, JointName, PieceGroupKey, PlayName, TintName};
use ui::draft::{clear_draft, draft_of, set_draft};
use ui::egui::{self, Rect, Response, Ui};
use ui::input::NumberField;
use ui::{controls, dialog, face, form, panel, theme, words};

use crate::app::Editor;
use crate::import::rig::MATCHED;
use crate::import::sheet::{self, Becomes, ImportSheet};
use crate::names::in_words;
use crate::shown::{self, ShownImportSheet};

/// What changes a line of the sheet.
type Answer = Box<dyn FnOnce(&mut ImportSheet)>;

/// Draws the sheet where the page of the body at `key` is the one it is about. It stands still over
/// the page, however far that is scrolled, and its lines scroll in it where they are many, so what
/// answers it is always in reach.
pub(crate) fn show(editor: &mut Editor, ui: &mut Ui, key: &str) {
    if editor.views.sheet.is_none() {
        return;
    }
    if !sheet::stands(editor) {
        sheet::keep(editor);
        return;
    }
    let Some(open) = editor.views.sheet.take_if(|open| open.page == key) else {
        return;
    };
    let mut lines = Lines {
        told: Vec::new(),
        answer: None,
    };
    let mut pressed = None;
    let mut buttons = [Rect::NOTHING; 2];
    let room = ui.available_height() * SHARE_OF_PAGE;
    let shown = panel::tile_across(ui, false, |ui| {
        panel::title(ui, "Brought in");
        ui.label(face::small_faint(
            "Proposed from the file, as starting points: look at each.",
        ));
        ui.add_space(4.0);
        let area = egui::ScrollArea::vertical()
            .id_salt(("import sheet of", key))
            .max_height(room)
            .auto_shrink([false, true]);
        ui::sheet::scroll(ui, area, |ui| {
            controls::form(ui, "import sheet", |ui| lines.show(editor, ui, &open));
        });
        if let Some(refused) = &open.refused {
            form::error_line(ui, Some(refused));
        }
        ui.add_space(6.0);
        ui.horizontal(|ui| {
            let create = controls::primary(ui, made_word(&open.becomes));
            let cancel = controls::button(ui, "Cancel");
            buttons = [create.rect, cancel.rect];
            if create.clicked() {
                pressed = Some(dialog::Answer::Confirm);
            }
            if cancel.clicked() {
                pressed = Some(dialog::Answer::Cancel);
            }
        });
    });
    ui.add_space(8.0);
    editor.views.sheet = Some(open);
    let told = ShownImportSheet {
        rect: shown.response.rect,
        lines: lines.told,
        create: buttons[0],
        cancel: buttons[1],
    };
    shown::import_sheet(ui.ctx(), told);
    match pressed {
        Some(dialog::Answer::Confirm) => sheet::keep(editor),
        Some(dialog::Answer::Cancel) => sheet::cancel(editor),
        None => {
            if let Some(answer) = lines.answer {
                sheet::answer(editor, answer);
            }
        }
    }
}

/// How much of the height of the page the lines of the sheet take at most.
const SHARE_OF_PAGE: f32 = 0.5;

/// How wide a number of a line is.
const NUMBER: f32 = 84.0;

/// How many names a line lists before it only counts them.
const NAMES_LISTED: usize = 6;

fn made_word(becomes: &Becomes) -> &'static str {
    match becomes {
        Becomes::NewBody | Becomes::VariantOf(_) => "Create",
        _ => "Add",
    }
}

fn becomes_words(editor: &mut Editor, becomes: &Becomes) -> String {
    match becomes {
        Becomes::NewBody => "New body".to_owned(),
        Becomes::VariantOf(body) => format!("Variant of {}", editor.name_of(body)),
        Becomes::ModelOf(body) => format!("The model of {}", editor.name_of(body)),
        Becomes::ClipsOf(body) => format!("Clips of {}", editor.name_of(body)),
        Becomes::PiecesOf(body, _) => format!("Pieces of {}", editor.name_of(body)),
        Becomes::MasksOf(body) => format!("Masks of the paints of {}", editor.name_of(body)),
    }
}

struct Lines {
    told: Vec<(String, String, Rect)>,
    answer: Option<Answer>,
}

impl Lines {
    fn answer(&mut self, answer: impl FnOnce(&mut ImportSheet) + 'static) {
        self.answer = Some(Box::new(answer));
    }

    fn line(
        &mut self,
        ui: &mut Ui,
        label: &str,
        value: String,
        add: impl FnOnce(&mut Self, &mut Ui) -> Response,
    ) {
        ui.label(label);
        let answered = ui.horizontal_wrapped(|ui| add(self, ui)).inner;
        self.told.push((label.to_owned(), value, answered.rect));
        ui.end_row();
    }

    fn show(&mut self, editor: &mut Editor, ui: &mut Ui, open: &ImportSheet) {
        self.becomes(editor, ui, open);
        match &open.becomes {
            Becomes::NewBody => {
                self.name(ui, open);
                self.hanging(ui, open);
                self.plays(ui, open);
                self.hitbox(ui, open);
                self.hit(ui, open);
                self.pairs(editor, ui, open);
                self.points(ui, open);
                self.worn(editor, ui, open);
            }
            Becomes::VariantOf(_) => {
                self.name(ui, open);
                self.hitbox(ui, open);
                self.worn(editor, ui, open);
            }
            Becomes::ClipsOf(_) => {
                self.listed(ui, "Clips", &open.clips());
                self.pairs(editor, ui, open);
            }
            Becomes::PiecesOf(body, group) => self.pieces(editor, ui, open, body, group),
            Becomes::MasksOf(body) => self.masks(editor, ui, open, body),
            Becomes::ModelOf(_) => {}
        }
    }

    fn becomes(&mut self, editor: &mut Editor, ui: &mut Ui, open: &ImportSheet) {
        let said = becomes_words(editor, &open.becomes);
        self.line(ui, "Becomes", said.clone(), |lines, ui| {
            if open.offered.len() < 2 {
                return ui.label(&said);
            }
            let mut picked = open.becomes.clone();
            let shown = controls::combo("what a file becomes")
                .named("Becomes")
                .selected_text(&said)
                .width(220.0)
                .show_ui(ui, |ui| {
                    for offered in &open.offered {
                        let words = becomes_words(editor, offered);
                        ui.selectable_value(&mut picked, offered.clone(), words);
                    }
                });
            if picked != open.becomes {
                lines.answer(|sheet| sheet.becomes = picked);
            }
            shown.response
        });
    }

    fn name(&mut self, ui: &mut Ui, open: &ImportSheet) {
        self.line(ui, "Name", open.name.clone(), |lines, ui| {
            let id = ui.id().with("name of what is brought in");
            let mut typed = draft_of(ui, id).unwrap_or_else(|| open.name.clone());
            let field = ui.add(egui::TextEdit::singleline(&mut typed).desired_width(220.0));
            if field.changed() {
                set_draft(ui, id, &typed);
            }
            if field.lost_focus() {
                clear_draft(ui, id);
                let typed = typed.trim().to_owned();
                if typed != open.name && !typed.is_empty() {
                    lines.answer(|sheet| sheet.name = typed);
                }
            }
            field
        });
    }

    /// The joint each further file hangs from.
    fn hanging(&mut self, ui: &mut Ui, open: &ImportSheet) {
        for (at, held) in open.models.iter().enumerate().skip(1) {
            if held.model.shows_nothing() {
                continue;
            }
            let label = format!("{} hangs from", held.name);
            let from = held.hangs_from.clone().unwrap_or_default();
            self.line(ui, &label, from.clone(), |lines, ui| {
                let joints = open.models[0].model.joints();
                let (picked, shown) = choice(ui, (&label, at), &from, joints);
                if let Some(picked) = picked {
                    lines.answer(move |sheet| sheet.models[at].hangs_from = Some(picked));
                }
                shown
            });
        }
    }

    fn plays(&mut self, ui: &mut Ui, open: &ImportSheet) {
        let clips = open.clips();
        let said = format!("{} of {} matched", open.plays.len(), MATCHED.len());
        self.line(ui, "Plays", said.clone(), |_, ui| ui.label(&said));
        for play in MATCHED {
            let name = PlayName::new(play);
            let held = open.plays.get(&name).map(ToString::to_string);
            let shown = held.clone().unwrap_or_else(|| "nothing".to_owned());
            self.line(ui, play, shown.clone(), |lines, ui| {
                let mut picked = held.clone();
                let combo = controls::combo(("clip of what is brought in", play))
                    .named(play)
                    .selected_text(&shown)
                    .width(220.0)
                    .show_ui(ui, |ui| {
                        ui.selectable_value(&mut picked, None, "nothing");
                        for clip in &clips {
                            ui.selectable_value(&mut picked, Some(clip.clone()), clip);
                        }
                    });
                if picked != held {
                    lines.answer(move |sheet| match picked {
                        Some(clip) => {
                            sheet.plays.insert(name, ClipName::new(clip));
                        }
                        None => {
                            sheet.plays.remove(&name);
                        }
                    });
                }
                combo.response
            });
        }
        let played: Vec<&str> = open.plays.values().map(ClipName::as_str).collect();
        let left: Vec<String> = clips
            .into_iter()
            .filter(|clip| !played.contains(&clip.as_str()))
            .collect();
        if !left.is_empty() {
            self.listed(ui, "Left over", &left);
        }
    }

    fn listed(&mut self, ui: &mut Ui, label: &str, names: &[String]) {
        let every = names.join(", ");
        let said = match names.len().checked_sub(NAMES_LISTED) {
            Some(more) if more > 0 => {
                format!("{} and {more} more", names[..NAMES_LISTED].join(", "))
            }
            _ => every.clone(),
        };
        self.line(ui, label, every.clone(), |_, ui| {
            ui.add(egui::Label::new(face::small_faint(said)).wrap())
                .on_hover_text(every)
        });
    }

    fn hitbox(&mut self, ui: &mut Ui, open: &ImportSheet) {
        let Some(hitbox) = open.hitbox else {
            return;
        };
        let (radius, height) = (hitbox.radius.0, hitbox.height.0);
        let said = format!("radius {radius:.2} m, height {height:.2} m");
        self.line(ui, "Hitbox", said, |lines, ui| {
            let mut sized = hitbox;
            let from = ui.label(face::small_faint("radius"));
            NumberField::new("hitbox radius", &mut sized.radius.0)
                .range(HITBOX_RADII)
                .unit("m")
                .width(NUMBER)
                .show(ui);
            ui.label(face::small_faint("height"));
            NumberField::new("hitbox height", &mut sized.height.0)
                .range(HITBOX_HEIGHTS)
                .unit("m")
                .width(NUMBER)
                .show(ui);
            proposed(ui, !open.hitbox_said);
            if sized != hitbox {
                lines.answer(move |sheet| {
                    sheet.hitbox = Some(sized);
                    sheet.hitbox_said = true;
                });
            }
            from
        });
    }

    fn hit(&mut self, ui: &mut Ui, open: &ImportSheet) {
        let attack = open.plays.get(&PlayName::new(ATTACK));
        let Some((hit, length)) = open.hit.zip(attack.and_then(|clip| open.length_of(clip))) else {
            return;
        };
        self.line(ui, "Hit", format!("{:.0} ms", hit.0), |lines, ui| {
            let mut at = hit.0;
            let from = ui.label(face::small_faint("the blow lands at"));
            NumberField::new("hit", &mut at)
                .range(0.0..=length.0)
                .unit("ms")
                .width(NUMBER)
                .show(ui);
            proposed(ui, !open.hit_said);
            if at != hit.0 {
                lines.answer(move |sheet| {
                    sheet.hit = Some(Millis(at));
                    sheet.hit_said = true;
                });
            }
            from
        });
    }

    /// Which joints of another rig move which of the body's, and those nothing is paired with.
    fn pairs(&mut self, editor: &mut Editor, ui: &mut Ui, open: &ImportSheet) {
        if open.theirs.is_empty() {
            return;
        }
        let unpaired = open.unpaired();
        let of = open.pairs.len() + unpaired.len();
        let said = format!("{} of {of} joints paired", open.pairs.len());
        self.line(ui, "Made on another rig", said.clone(), |_, ui| {
            let shown = ui.label(&said);
            if open.pairs.is_empty() {
                ui.label(face::small(MOVE_NOTHING).color(theme::DANGER));
            }
            shown
        });
        let ours = open.joints(editor);
        for his in unpaired.into_iter().take(PAIRS_ASKED) {
            self.line(ui, &his.clone(), "nothing".to_owned(), |lines, ui| {
                let left = ours.iter().filter(|own| {
                    let own = JointName::new(own.as_str());
                    !open.pairs.values().any(|known| *known == own)
                });
                let (picked, shown) = choice(ui, ("joint of ours", &his), "", left.cloned());
                if let Some(own) = picked {
                    let his = JointName::new(his);
                    lines.answer(move |sheet| {
                        sheet.pairs.insert(his, JointName::new(own));
                    });
                }
                shown
            });
        }
    }

    fn points(&mut self, ui: &mut Ui, open: &ImportSheet) {
        if open.has_point(&["hand_right", "hand_left", "grip"]) {
            let mut on = open.hands;
            self.line(ui, "Hands", yes_no(on), |lines, ui| {
                let tick = controls::check(ui, &mut on, "Holds things where the model says");
                if tick.changed() {
                    lines.answer(move |sheet| sheet.hands = on);
                }
                tick
            });
        }
        if open.has_point(&["seat"]) {
            let mut on = open.seat;
            self.line(ui, "Seat", yes_no(on), |lines, ui| {
                let tick = controls::check(ui, &mut on, "Can be ridden from where the model says");
                if tick.changed() {
                    lines.answer(move |sheet| sheet.seat = on);
                }
                tick
            });
        }
    }

    fn worn(&mut self, editor: &mut Editor, ui: &mut Ui, open: &ImportSheet) {
        let mut on = open.worn;
        let said = match open.wearer() {
            Some(wearer) => format!("{} has this body", editor.name_of(wearer)),
            None => "Also make a creature that wears it".to_owned(),
        };
        self.line(ui, "Creature", yes_no(on), |lines, ui| {
            let tick = controls::check(ui, &mut on, said);
            if tick.changed() {
                lines.answer(move |sheet| sheet.worn = on);
            }
            tick
        });
    }

    fn pieces(
        &mut self,
        editor: &mut Editor,
        ui: &mut Ui,
        open: &ImportSheet,
        body: &str,
        group: &PieceGroupKey,
    ) {
        let Some(project) = editor.project.as_ref() else {
            return;
        };
        let held = project.read::<BodyDef>(body).ok();
        let groups: Vec<PieceGroupKey> = held.map_or_default(|held| {
            let groups = held.wardrobe.keys();
            groups.cloned().collect()
        });
        let pieces = open.pieces(project, body);
        self.line(ui, "Group", group.to_string(), |lines, ui| {
            let mut picked = group.clone();
            let combo = controls::combo("group of pieces brought in")
                .named("Group")
                .selected_text(in_words(group.as_str()))
                .show_ui(ui, |ui| {
                    for known in groups {
                        let words = in_words(known.as_str());
                        ui.selectable_value(&mut picked, known, words);
                    }
                });
            if picked != *group {
                let becomes = Becomes::PiecesOf(body.to_owned(), picked);
                lines.answer(|sheet| sheet.becomes = becomes);
            }
            combo.response
        });
        for piece in pieces {
            let own = piece
                .files
                .iter()
                .map(|(at, _)| open.models[*at].name.clone());
            let own: Vec<String> = own.collect();
            let twins = piece
                .twins
                .iter()
                .map(|(at, _)| open.models[*at].name.clone());
            let twins: Vec<String> = twins.collect();
            let mut said = own.join(", ");
            if !twins.is_empty() {
                said.push_str(&format!(" · based on this: {}", twins.join(", ")));
            }
            self.line(ui, piece.key.as_str(), said.clone(), |_, ui| {
                ui.label(&said)
            });
        }
    }

    fn masks(&mut self, editor: &Editor, ui: &mut Ui, open: &ImportSheet, body: &str) {
        let body = editor.read::<BodyDef>(body).and_then(Result::ok);
        let paints: Vec<TintName> = body.map_or_default(|body| {
            let paints = body.paints.keys();
            paints.cloned().collect()
        });
        for (at, colour) in ["Red", "Green", "Blue", "Black"].into_iter().enumerate() {
            let held = open.paints[at].clone();
            let label = format!("{colour} is painted");
            let named = |paint: &Option<TintName>| {
                let paint = paint.as_ref();
                paint.map_or("nothing".to_owned(), |paint| in_words(paint.as_str()))
            };
            self.line(ui, &label, named(&held), |lines, ui| {
                let mut picked = held.clone();
                let combo = controls::combo(("paint where a mask is", at))
                    .named(&*label)
                    .selected_text(named(&held))
                    .show_ui(ui, |ui| {
                        ui.selectable_value(&mut picked, None, "nothing");
                        for paint in &paints {
                            let paint = Some(paint.clone());
                            let words = named(&paint);
                            ui.selectable_value(&mut picked, paint, words);
                        }
                    });
                if picked != held {
                    lines.answer(move |sheet| sheet.paints[at] = picked);
                }
                combo.response
            });
        }
    }
}

/// What is said of clips none of whose joints is paired.
const MOVE_NOTHING: &str = "The clips move nothing until one is";

/// How many joints nothing is paired with are asked about at once: past that, *Rig* on the page
/// has them all.
const PAIRS_ASKED: usize = 12;

/// The word a value goes by until its maker says it.
fn proposed(ui: &mut Ui, still: bool) {
    if still {
        ui.label(theme::faint("proposed"));
    }
}

fn yes_no(on: bool) -> String {
    if on { "yes" } else { "no" }.to_owned()
}

/// One of `names` chosen from a list, `held` until then.
fn choice(
    ui: &mut Ui,
    id: impl std::hash::Hash + std::fmt::Debug,
    held: &str,
    names: impl IntoIterator<Item = String>,
) -> (Option<String>, Response) {
    let mut picked = held.to_owned();
    let shown = if held.is_empty() {
        ui::field::CHOOSE
    } else {
        held
    };
    let combo = controls::combo(id)
        .named("Joint")
        .selected_text(shown)
        .width(180.0)
        .show_ui(ui, |ui| {
            for name in names {
                let words = words::clip(&name, 40);
                ui.selectable_value(&mut picked, name, words);
            }
        });
    ((picked != held).then_some(picked), combo.response)
}
