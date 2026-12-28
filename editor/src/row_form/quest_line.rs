//! The things a quest runs through, on its page: the quests it asks for, whoever offers it, whatever
//! minds how it stands, whoever takes it back, and the quests that ask for it, each leading to its
//! page.

use engine::core::content::{ContentFile, table_of};
use engine::systems::quest::QuestDef;
use ui::egui::{self, Align, Layout, Ui};
use ui::link::{self, LinkPress};
use ui::{controls, face, form};

use crate::app::Editor;
use crate::does::{self, row};
use crate::forms::PageHeading;
use crate::landing::PagePlace;
use crate::project::Project;
use crate::project::files::content_holding;
use crate::usages::ContentUsage;
use crate::widgets;

/// One of the things a quest runs through.
struct QuestStop {
    /// The path of the thing.
    thing: String,
    at: PagePlace,
    /// What it does there.
    said: String,
    part: QuestPart,
}

/// What a stop is to the quest, in the order a player meets them.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum QuestPart {
    ComesBefore,
    Offers,
    Minds,
    TakesBack,
    ComesAfter,
}

const TITLE: &str = "Quest line";
const ROW: f32 = 26.0;

/// Draws them for the quest at `key`: nothing while it runs through none.
pub(super) fn show(editor: &mut Editor, ui: &mut Ui, key: &str) {
    let stops = (editor.project.as_ref()).map_or_else(Vec::new, |project| stops(project, key));
    if stops.is_empty() {
        return;
    }
    ui.add_space(12.0);
    let top = ui.cursor().min;
    form::section_count(ui, TITLE, stops.len());
    let rect = egui::Rect::from_min_max(top, ui.min_rect().max);
    let title = TITLE.to_owned();
    editor.form.headings.push(PageHeading { title, rect });
    let mut open: Option<(&PagePlace, LinkPress)> = None;
    for stop in &stops {
        let name = editor.name_of(&stop.thing);
        if let Some(press) = link::pressed(&line(ui, stop, &name)) {
            open = Some((&stop.at, press));
        }
    }
    if let Some((at, press)) = open {
        editor.open_at(at, press.apart);
    }
}

fn line(ui: &mut Ui, stop: &QuestStop, name: &str) -> egui::Response {
    let size = egui::vec2(ui.available_width(), ROW);
    let response = controls::pressable(ui, |ui| {
        ui.allocate_ui_with_layout(size, Layout::left_to_right(Align::Center), |ui| {
            widgets::table_mark(ui, table_of(&stop.thing).unwrap_or_default());
            ui.label(face::body(name));
            ui.add(egui::Label::new(face::small_faint(&stop.said)).truncate());
        });
    })
    .response;
    let said = format!("{name} · {}", stop.said);
    response.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, &said));
    response
}

fn stops(project: &Project, key: &str) -> Vec<QuestStop> {
    let mut stops: Vec<QuestStop> = Vec::new();
    let mut add = |stop: QuestStop| {
        if !stops.iter().any(|other| other.at == stop.at) {
            stops.push(stop);
        }
    };
    let quests = project.reader();
    for quest in quests.scope().paths_named(QuestDef::TABLE) {
        let mut asked = project.places_naming(quest).into_iter();
        if quest != key && asked.any(|usage| asks_for(&usage) && usage.file == key) {
            add(QuestStop {
                at: PagePlace {
                    file: quest.clone(),
                    pointer: String::new(),
                },
                thing: quest.clone(),
                said: "asked for by this quest".to_owned(),
                part: QuestPart::ComesBefore,
            });
        }
    }
    for usage in project.places_naming(key) {
        let Some(thing) = content_holding(&usage.file) else {
            continue;
        };
        let (pointer, said, part) = match does::node_around(&usage.pointer) {
            Some(node) => {
                let Some((word, said)) = does::node_said(project, &usage.file, &node) else {
                    continue;
                };
                let part = match word.as_str() {
                    row::OFFERS => QuestPart::Offers,
                    row::HANDS_IN => QuestPart::TakesBack,
                    _ => QuestPart::Minds,
                };
                (node, said, part)
            }
            None if table_of(thing) == Some(QuestDef::TABLE) => {
                let said = "asks for this quest".to_owned();
                (usage.pointer.clone(), said, QuestPart::ComesAfter)
            }
            None => continue,
        };
        add(QuestStop {
            thing: thing.to_owned(),
            at: PagePlace {
                file: usage.file.clone(),
                pointer,
            },
            said,
            part,
        });
    }
    stops.sort_by_key(|stop| stop.part);
    stops
}

/// Whether a thing names another in a field of its own, not in its script.
fn asks_for(usage: &ContentUsage) -> bool {
    does::node_around(&usage.pointer).is_none()
}
