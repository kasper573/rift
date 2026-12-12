use bevy::prelude::*;
use ui::egui::{self, CursorIcon, Sense, Ui, UiBuilder, Vec2};
use ui::face::TextRole;
use ui::float;

use super::{BUTTON, MapReachStep, MapSight, MapView, MapWindow, minimap, pictures};
use crate::core::content::Content;
use crate::core::gui;
use crate::core::math::{Pos, Rect};
use crate::core::units::{MeterSize, Meters};
use crate::systems::GameSettings;
use crate::systems::area::{self, AreaId};
use crate::systems::chat::{ChatEmbed, ChatLocation};
use crate::systems::hud::menu::{self, MenuTab, MenuTabName};
use crate::systems::input::map::InputAction;
use crate::systems::interface::InterfaceIcon;
use crate::systems::messages;
use crate::systems::region::{self, ShownPlace};
use crate::systems::terminal::chat;

pub struct MapMenuTab;

impl MenuTab for MapMenuTab {
    fn name(&self) -> MenuTabName {
        MenuTabName::Map
    }
    fn icon(&self) -> InterfaceIcon {
        InterfaceIcon::Map
    }
    fn opens(&self) -> InputAction {
        InputAction::OpenMap
    }
    fn hints(&self, world: &World) -> Vec<(InputAction, String)> {
        let words = &messages::of(world.resource::<Content>()).terminal;
        chat::takes_embeds(world)
            .then(|| (InputAction::AddToChat, words.add_to_chat().to_owned()))
            .into_iter()
            .collect()
    }
    fn show(&self, ui: &mut Ui, world: &mut World) {
        let room = ui.available_rect_before_wrap();
        let sheet = ui.allocate_rect(room, Sense::hover()).rect;
        let place = ui
            .scope_builder(UiBuilder::new().max_rect(sheet), |ui| {
                ui.shrink_clip_rect(sheet);
                map(ui, world, sheet)
            })
            .inner;
        world.resource_mut::<MapTabLook>().place = place;
    }
    fn foot(&self, ui: &mut Ui, world: &World) {
        if let Some(place) = &world.resource::<MapTabLook>().place {
            titled(ui, ui.max_rect(), place);
        }
    }
}

#[derive(Resource, Default)]
pub struct MapTabLook {
    area: Option<AreaId>,
    step: Option<MapReachStep>,
    /// The reach drawn, which eases toward the reach the step asks for.
    drawn: Option<Meters>,
    middle: Option<Pos<Meters>>,
    /// The sheet the map was drawn on last, which its zoom steps are preloaded for.
    sheet: Option<egui::Rect>,
    pub(super) sight: Option<MapSight>,
    /// The smallest place holding all the sheet showed as it was drawn last.
    place: Option<ShownPlace>,
    /// The ground the sheet showed as it was drawn last.
    shown: Option<MapShown>,
}

/// The ground the Map tab shows: its area, the spot at the middle of its sheet, and how many of
/// the interface's points a metre spans on it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct MapShown {
    pub area: AreaId,
    pub middle: Pos<Meters>,
    pub points_per_meter: f64,
}

/// The ground the Map tab shows, while it shows.
pub fn shown(world: &World) -> Option<MapShown> {
    world.get_resource::<MapTabLook>()?.shown
}

/// Asks for what the map shows at its widest zoom steps when it opens on the player at `at` in
/// `area` to be drawn ahead, so neither opening the map, which opens at its widest, nor its
/// first zooms wait on a square being drawn: each is read as it was kept.
pub(super) fn preload(world: &mut World, area: AreaId, at: Pos<Meters>) {
    let Some(gui) = gui::context(world) else {
        return;
    };
    let Some(bounds) =
        area::loaded(world.resource::<Content>(), area).map(|area| area.size.bounds())
    else {
        return;
    };
    let sheet = world
        .resource::<MapTabLook>()
        .sheet
        .unwrap_or_else(|| gui.content_rect());
    let reaches = reaches_of(world.resource::<GameSettings>(), Some(bounds), sheet);
    for &reach in reaches.iter().rev().take(PRELOADED_STEPS) {
        let per_meter = f64::from(minimap::GROUND) / reach.0;
        let middle = covering(at, bounds, sheet, per_meter);
        let span = super::sheet_span(reach, sheet.size());
        let (across, down) = (span.width / 2.0, span.height / 2.0);
        let shown = Rect::from_points([
            Pos::new(middle.x - across, middle.y - down),
            Pos::new(middle.x + across, middle.y + down),
        ]);
        let pixels = (per_meter * f64::from(gui.pixels_per_point())) as f32;
        pictures::want(world, area, shown, pixels, pictures::Wanted::Preload);
    }
}

pub(super) fn rest(world: &mut World) {
    if menu::showing(world) != Some(MenuTabName::Map) {
        let mut look = world.resource_mut::<MapTabLook>();
        look.middle = None;
        look.drawn = None;
        look.sight = None;
        look.place = None;
        look.shown = None;
    }
}

/// How many of its widest zoom steps the map's pictures are asked for ahead of its opening.
const PRELOADED_STEPS: usize = 3;
const INSET: f32 = 18.0;
const BUTTON_GAP: f32 = 6.0;

/// Draws the map on `sheet`, and gives the smallest place holding all it shows.
fn map(ui: &mut Ui, world: &mut World, sheet: egui::Rect) -> Option<ShownPlace> {
    let (step, held, sight, drawn) = {
        let look = world.resource::<MapTabLook>();
        (look.step, look.middle, look.sight.clone(), look.drawn)
    };
    let view = MapView::of(
        world,
        |_, _| MapReachStep(0),
        |me| MapWindow::Sheet {
            rect: sheet,
            middle: held.unwrap_or(me),
        },
    );
    let Some(mut view) = view else {
        ui.painter().rect_filled(sheet, 0.0, super::BLANK);
        return None;
    };
    let content = world.resource::<Content>().clone();
    let spot = sight.as_ref().and_then(|sight| sight.spot(&content));
    if let Some((area, _)) = spot {
        view.away = area != view.area;
        view.area = area;
    }
    let rests_on = spot.map_or(view.at, |(_, at)| at);
    let bounds = area::loaded(&content, view.area).map(|area| area.size.bounds());
    let reaches = reaches_of(world.resource::<GameSettings>(), bounds, sheet);
    let step = step
        .unwrap_or(MapReachStep(u32::MAX))
        .min(MapReachStep(reaches.len() as u32 - 1));
    view.step = step;
    view.last_step = MapReachStep(reaches.len() as u32 - 1);
    let wanted = reaches[step.0 as usize];
    let widest = reaches[reaches.len() - 1];
    // A sheet grown since the last frame lowers the widest reach at once, while the zoom is
    // still easing out of the reach it had.
    let drawn = Meters(
        ease(
            ui,
            drawn.filter(|_| world.resource::<MapTabLook>().area == Some(view.area)),
            wanted,
        )
        .0
        .min(widest.0),
    );
    view.reach = drawn;
    let per_meter = view.per_meter();
    let covered =
        |at: Pos<Meters>| bounds.map_or(at, |bounds| covering(at, bounds, sheet, per_meter));
    let whole = ui.interact(sheet, ui.id().with("sheet"), Sense::click_and_drag());
    let mut middle = held.filter(|_| world.resource::<MapTabLook>().area == Some(view.area));
    view.window = MapWindow::Sheet {
        rect: sheet,
        middle: covered(middle.unwrap_or(rests_on)),
    };
    let dragged = whole.drag_delta();
    if dragged != Vec2::ZERO {
        middle = Some(covered(view.ground(view.center() - dragged)));
        view.window = MapWindow::Sheet {
            rect: sheet,
            middle: covered(middle.unwrap_or(rests_on)),
        };
    }
    let reach = view.reach.0;
    let seen = Rect::from_points(
        [sheet.left_top(), sheet.right_bottom()].map(|corner| view.ground(corner)),
    );
    let place = region::place_over(world, view.area, seen);
    whole.widget_info(|| {
        let said = view.messages().map_of(&place.label, reach);
        egui::WidgetInfo::labeled(egui::WidgetType::Label, true, said)
    });
    let whole = whole.on_hover_cursor(if dragged == Vec2::ZERO {
        CursorIcon::Grab
    } else {
        CursorIcon::Grabbing
    });
    super::chart(ui, world, &view, sight.as_ref().and_then(MapSight::pin));
    let picked = whole
        .hover_pos()
        .map(|pointer| view.ground(pointer))
        .filter(|at| bounds.is_some_and(|bounds| bounds.contains(*at)))
        .map(|at| {
            ChatEmbed::Location(ChatLocation {
                area: view.area,
                x: at.x.round() as i32,
                y: at.y.round() as i32,
            })
        });
    chat::shortcut(world, &whole, picked);
    super::north_bead(ui, world, sheet.center_top() + Vec2::new(0.0, INSET));
    let corner = sheet.right_bottom() - Vec2::splat(INSET);
    let along = Vec2::new(2.0 * BUTTON + BUTTON_GAP, 0.0);
    let stepped = super::reach_buttons(ui, &view, [corner - along, corner]);
    let stepped = stepped.or_else(|| super::wheeled(ui, world, &whole, &view));
    let off_me = covered(middle.unwrap_or(rests_on)) != covered(view.at);
    if !view.away
        && centre_button(
            ui,
            corner - 2.0 * along,
            off_me,
            view.messages().centre_on_you(),
        )
    {
        middle = spot.map(|_| view.at);
    }
    let aimed = stepped.unwrap_or(step);
    let around = Around {
        area: view.area,
        sheet,
        bounds,
        middle: middle.unwrap_or(rests_on),
        pixels_per_point: ui.ctx().pixels_per_point(),
    };
    around.ask(world, &reaches, aimed, drawn);
    let mut look = world.resource_mut::<MapTabLook>();
    look.shown = Some(MapShown {
        area: view.area,
        middle: view.middle(),
        points_per_meter: view.per_meter(),
    });
    look.area = Some(view.area);
    look.middle = middle;
    look.drawn = Some(drawn);
    look.sheet = Some(sheet);
    look.step = stepped.or(Some(step));
    Some(place)
}

/// The smallest place holding all the map shows, named in the middle of `room`, the menu's foot:
/// off the sheet, so it never covers the names lettered on the ground.
fn titled(ui: &mut Ui, room: egui::Rect, place: &ShownPlace) {
    let galley =
        ui.painter()
            .layout_no_wrap(place.label.clone(), TextRole::Name.font_id(), ui::ink::INK);
    let spot = egui::Align2::CENTER_CENTER.anchor_size(room.center(), galley.size());
    let title = ui
        .interact(spot, ui.id().with("map title"), Sense::hover())
        .on_hover_cursor(CursorIcon::Default);
    title.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Label, true, &place.label));
    place.trail_on(title);
    ui.painter().galley(spot.min, galley, ui::ink::INK);
}

/// The reaches the map can be drawn at: the game's own, or over an area within `bounds` the steps
/// out to the whole of it.
fn reaches_of(
    settings: &GameSettings,
    bounds: Option<Rect<Meters>>,
    sheet: egui::Rect,
) -> Vec<Meters> {
    match bounds {
        Some(bounds) => settings.map_reaches.steps_over(bounds, sheet.size()),
        None => settings.map_reaches.0.clone(),
    }
}

/// The middle nearest `at` for a sheet drawn at `per_meter` that shows no ground past `bounds`
/// along a way the area spans the sheet, and the area's middle along a way it doesn't.
fn covering(
    at: Pos<Meters>,
    bounds: Rect<Meters>,
    sheet: egui::Rect,
    per_meter: f64,
) -> Pos<Meters> {
    let along = |at: f64, low: f64, high: f64, shown: f32| {
        let half = f64::from(shown) / per_meter / 2.0;
        if high - low <= 2.0 * half {
            (low + high) / 2.0
        } else {
            at.clamp(low + half, high - half)
        }
    };
    Pos::new(
        along(at.x, bounds.min_x(), bounds.max_x(), sheet.width()),
        along(at.y, bounds.min_y(), bounds.max_y(), sheet.height()),
    )
}

/// Where the map looks, for asking the squares of its zoom steps.
struct Around {
    area: AreaId,
    sheet: egui::Rect,
    bounds: Option<Rect<Meters>>,
    middle: Pos<Meters>,
    pixels_per_point: f32,
}

impl Around {
    /// Asks for the squares of the step the zoom eases to while it eases, so they are drawn by the
    /// time it rests; and once it rests on `step`, for those of the steps either side, so a step
    /// either way shows sharp at once.
    fn ask(&self, world: &mut World, reaches: &[Meters], step: MapReachStep, drawn: Meters) {
        let aimed = reaches[step.0 as usize];
        if drawn != aimed {
            self.ask_at(world, aimed, pictures::Wanted::Map);
            return;
        }
        let either_side = [step.0.checked_sub(1), Some(step.0 + 1)];
        for reach in either_side
            .into_iter()
            .flatten()
            .filter_map(|step| reaches.get(step as usize))
        {
            self.ask_at(world, *reach, pictures::Wanted::Ahead);
        }
    }

    fn ask_at(&self, world: &mut World, reach: Meters, wanted: pictures::Wanted) {
        let per_meter = f64::from(minimap::GROUND) / reach.0;
        let middle = self.bounds.map_or(self.middle, |bounds| {
            covering(self.middle, bounds, self.sheet, per_meter)
        });
        let span = super::sheet_span(reach, self.sheet.size());
        let (across, down) = (span.width / 2.0, span.height / 2.0);
        let shown = Rect::from_points([
            Pos::new(middle.x - across, middle.y - down),
            Pos::new(middle.x + across, middle.y + down),
        ]);
        let pixels = (per_meter * f64::from(self.pixels_per_point)) as f32;
        pictures::want(world, self.area, shown, pixels, wanted);
    }
}

/// Moves the drawn reach toward `wanted`, the way the camera's zoom eases.
fn ease(ui: &Ui, drawn: Option<Meters>, wanted: Meters) -> Meters {
    let Some(drawn) = drawn else {
        return wanted;
    };
    let remaining = (wanted.0 / drawn.0).ln();
    if remaining.abs() < 0.002 {
        return wanted;
    }
    let dt = f64::from(ui.input(|input| input.stable_dt).min(0.1));
    ui.ctx().request_repaint();
    Meters(drawn.0 * (remaining * (1.0 - (-dt * ZOOM_EASE).exp())).exp())
}

const ZOOM_EASE: f64 = 12.0;

fn centre_button(ui: &mut Ui, at: egui::Pos2, away: bool, said: &str) -> bool {
    let button = super::round_button(ui, at, "centre", said, away);
    super::arrow(ui, at + Vec2::new(0.0, 1.0), Vec2::UP, 5.0, button.ink);
    float::tooltip(&button.response, |ui| {
        ui.label(TextRole::Tooltip.rich(said));
    });
    away && button.response.clicked()
}
