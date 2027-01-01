pub mod drawn;
pub mod minimap;
pub mod pictures;
pub mod survey;
pub mod tab;

use std::collections::{BTreeSet, HashMap};
use std::f32::consts::TAU;
use std::sync::Arc;

use bevy::prelude::*;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use strum::VariantArray;
use ui::egui::emath::TSTransform;
use ui::egui::epaint::{Mesh, Vertex};
use ui::egui::{self, Align2, Color32, Pos2, Sense, Shape, Stroke, Ui, Vec2};
use ui::face::{Face, TextRole};
use ui::glyph::{self, Mark};
use ui::{dusk, float, ink, motion};

use crate::core::content::{Content, ImageRef, RowCheck};
use crate::core::gui::{self, GuiImage};
use crate::core::math::{Pos, Rect, Size};
use crate::core::render::CameraRig;
use crate::core::render::world::opacity::Opacity;
use crate::core::text::LineText;
use crate::core::text::{self, TextLook};
use crate::core::units::{MeterSize, Meters, Radians};
use crate::core::work::{Work, WorkKind, WorkStep};
use crate::systems::actor::{Action, Actor, Name};
use crate::systems::area::{self, AreaId, AreaTag};
use crate::systems::attention::{self, AttentionId};
use crate::systems::combat::Attitude;
use crate::systems::hud::menu::{self, MenuTabName};
use crate::systems::input::map::{self, InputAction};
use crate::systems::item::{self, DroppedItem, Reservation};
use crate::systems::mention::Mention;
use crate::systems::messages::{self, messages};
use crate::systems::movement::{Position, RenderPosition};
use crate::systems::npc::Npc;
use crate::systems::party;
use crate::systems::player::{PlayedBy, session};
use crate::systems::region::{Lettering, MapIndicator, RegionId, Regions, ShownPlace, Whereabouts};
use crate::systems::screen::ClientScreen;
use crate::systems::{GameSettings, visibility};

pub struct AreaMapPlugin;

impl Plugin for AreaMapPlugin {
    fn build(&self, app: &mut App) {
        crate::core::work::WorkPlugin::ensure(app);
        pictures::init(app);
        app.init_resource::<tab::MapTabLook>()
            .init_resource::<MarksShown>()
            .add_systems(
                Update,
                (tab::rest, preload, pictures::keep)
                    .chain()
                    .run_if(in_state(ClientScreen::Area)),
            )
            .add_systems(
                Update,
                report_map
                    .after(pictures::keep)
                    .run_if(in_state(ClientScreen::Area)),
            )
            .add_systems(OnExit(ClientScreen::Area), pictures::forget);
    }
}

/// What the map is opened to show in place of where its viewer stands.
#[derive(Clone, Debug, PartialEq)]
pub enum MapSight {
    /// An area, from its middle.
    Area(AreaId),
    Pin(MapPin),
}

/// A spot someone pointed out, marked on the map under their name.
#[derive(Clone, Debug, PartialEq)]
pub struct MapPin {
    pub area: AreaId,
    pub at: Pos<Meters>,
    pub name: String,
}

impl MapSight {
    fn spot(&self, content: &Content) -> Option<(AreaId, Pos<Meters>)> {
        match self {
            MapSight::Area(area) => Some((*area, area::loaded(content, *area)?.center())),
            MapSight::Pin(pin) => Some((pin.area, pin.at)),
        }
    }

    fn pin(&self) -> Option<&MapPin> {
        match self {
            MapSight::Area(_) => None,
            MapSight::Pin(pin) => Some(pin),
        }
    }
}

/// Whether the maps hold every picture they show or keep ready of `area`, so the view an arrival
/// reveals is never followed by a map still filling in.
pub fn ready_for(world: &World, area: AreaId) -> bool {
    world
        .get_resource::<pictures::MapPictures>()
        .is_none_or(|map| map.ready_for(area))
}

pub static DRAWING_MAP: WorkKind = WorkKind::new("Drawing the map", WorkStep::Drawing);

/// Tells a map of the area the player stands in that is still filling in as work under way, so a
/// view isn't shown before the map that goes with it.
fn report_map(world: &mut World) {
    let Some(area) = crate::systems::player::session::me(world)
        .and_then(|me| world.get::<AreaTag>(me))
        .map(|tag| tag.area)
    else {
        return;
    };
    let filling = !ready_for(world, area);
    world
        .resource::<Work>()
        .report_awaited(&DRAWING_MAP, u32::from(filling));
}

/// Opens the map on `sight`, which it shows for as long as it stays open: closing the map or
/// leaving it for another tab lets go of the sight.
pub fn open_on(world: &mut World, sight: MapSight) {
    world.resource_mut::<tab::MapTabLook>().sight = Some(sight);
    menu::open_on(world, MenuTabName::Map);
}

/// How far a map reaches at each step, closest first.
#[derive(JsonSchema, Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct MapReaches(pub Vec<Meters>);

impl MapReaches {
    pub fn check(&self, pointer: &str, check: &mut RowCheck) {
        if self.0.is_empty() {
            check.error(pointer, "no reach", "an empty list", "at least one reach");
        }
        let mut closer: Option<Meters> = None;
        for (index, reach) in self.0.iter().enumerate() {
            let at = format!("{pointer}/{index}");
            if reach.0 <= 0.0 {
                check.error(at, "out of range", reach.0, "meters above 0");
            } else if let Some(closer) = closer.filter(|closer| reach.0 <= closer.0) {
                let further = format!("a reach further than the {} m before it", closer.0);
                check.error(at, "out of order", reach.0, further);
            }
            closer = Some(*reach);
        }
    }

    pub fn step_reaching(&self, sight: Meters) -> MapReachStep {
        let step = self
            .0
            .iter()
            .position(|reach| reach.0 >= sight.0)
            .unwrap_or(self.0.len().saturating_sub(1));
        MapReachStep(step as u32)
    }

    fn last_step(&self) -> MapReachStep {
        MapReachStep(self.0.len().saturating_sub(1) as u32)
    }

    fn at(&self, step: MapReachStep) -> Meters {
        let step = step.min(self.last_step());
        self.0.get(step.0 as usize).copied().unwrap_or(Meters(1.0))
    }

    pub fn closest(&self) -> Meters {
        self.at(MapReachStep(0))
    }

    /// The reaches the full map zooms through over an area within `bounds` on a sheet `sheet`
    /// points across and down: the game's own, then on in even steps, none wider than the ratio
    /// of the game's two widest, up to the reach that shows the whole area on the sheet, its
    /// widest step.
    pub fn steps_over(&self, bounds: Rect<Meters>, sheet: Vec2) -> Vec<Meters> {
        let per_point = (bounds.width() / f64::from(sheet.x.max(1.0)))
            .max(bounds.height() / f64::from(sheet.y.max(1.0)));
        let whole = Meters(f64::from(minimap::GROUND) * per_point);
        let mut steps: Vec<Meters> = self
            .0
            .iter()
            .copied()
            .filter(|reach| reach.0 < whole.0)
            .collect();
        if let ([.., closer, wider], Some(from)) = (&self.0[..], steps.last().copied()) {
            let span = whole.0 / from.0;
            let count = (span.ln() / (wider.0 / closer.0).ln()).ceil().max(1.0) as i32;
            let each = span.powf(1.0 / f64::from(count));
            steps.extend((1..count).map(|step| Meters(from.0 * each.powi(step))));
        }
        steps.push(whole);
        steps
    }
}

/// The ground a sheet `sheet` points across and down shows at `reach`, across and down.
pub fn sheet_span(reach: Meters, sheet: Vec2) -> Size<Meters> {
    let per_meter = f64::from(minimap::GROUND) / reach.0;
    Size::new(
        f64::from(sheet.x) / per_meter,
        f64::from(sheet.y) / per_meter,
    )
}

#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
#[serde(transparent)]
pub struct MapReachStep(pub u32);

/// Each kind is drawn as a shape of its own, so none is told from another by colour alone.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MapMarkKind {
    Townsperson,
    Character,
    /// A character of the viewer's party.
    PartyMember,
    WayOut,
    /// An item on the ground whose rarity marks it, drawn as the rarity's icon.
    Loot,
}

impl MapMarkKind {
    fn element(self) -> MinimapElement {
        match self {
            MapMarkKind::Townsperson => MinimapElement::Townsfolk,
            MapMarkKind::Character => MinimapElement::OtherPlayers,
            MapMarkKind::PartyMember => MinimapElement::PartyMembers,
            MapMarkKind::WayOut => MinimapElement::WaysOut,
            MapMarkKind::Loot => MinimapElement::Loot,
        }
    }
}

/// A part of the minimap its player may leave out.
#[derive(
    Serialize, Deserialize, VariantArray, Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord,
)]
#[serde(rename_all = "snake_case")]
pub enum MinimapElement {
    Me,
    PartyMembers,
    OtherPlayers,
    Townsfolk,
    /// The marks people wear over their own, such as of a quest they offer.
    Attention,
    WaysOut,
    Loot,
    SightRing,
    ViewDirection,
    North,
}

#[derive(Clone, Debug)]
pub struct MapMark {
    pub kind: MapMarkKind,
    /// Who the mark stands for, for a mark of someone.
    pub who: Option<Entity>,
    pub name: String,
    /// The thing the mark's name is, for a mark that is named after one the interface mentions.
    pub mention: Option<Mention>,
    pub at: Pos<Meters>,
    pub attention: Vec<AttentionId>,
    pub opacity: f32,
    /// The picture the mark is drawn as, for a kind that has no shape of its own.
    pub icon: Option<ImageRef>,
}

pub fn marks(world: &mut World, viewer: Entity) -> Vec<MapMark> {
    let Some(area) = world.get::<AreaTag>(viewer).map(|tag| tag.area) else {
        return Vec::new();
    };
    let Some(eye) = stands_at(world, viewer) else {
        return Vec::new();
    };
    let sight = visibility::sight(world);
    let content = world.resource::<Content>().clone();
    let party = party::companions(world, viewer);
    let seen: Vec<(Entity, MapMark)> = world
        .query::<(
            Entity,
            &AreaTag,
            &Position,
            Option<&RenderPosition>,
            (Option<&Npc>, Option<&Attitude>, Option<&PlayedBy>),
            (Option<&Name>, Option<&Actor>, Option<&Opacity>),
        )>()
        .iter(world)
        .filter(|(entity, tag, ..)| *entity != viewer && tag.area == area)
        .filter_map(|(entity, _, at, rendered, side, (name, body, opacity))| {
            let at = rendered.map_or(at.pos, |rendered| rendered.0);
            if eye.distance_to(at) > sight.0 || body.is_some_and(|body| body.action == Action::Dead)
            {
                return None;
            }
            let (kind, name) = match side {
                (Some(npc), Some(Attitude::Friendly), _) => (
                    MapMarkKind::Townsperson,
                    npc.def.get(&content).name.to_string(),
                ),
                (None, _, Some(by)) => (
                    if party.contains(&by.client) {
                        MapMarkKind::PartyMember
                    } else {
                        MapMarkKind::Character
                    },
                    name.map(|name| name.name.clone()).unwrap_or_default(),
                ),
                _ => return None,
            };
            let mark = MapMark {
                kind,
                who: Some(entity),
                name,
                mention: None,
                at,
                attention: Vec::new(),
                opacity: opacity.map_or(1.0, |opacity| opacity.0),
                icon: None,
            };
            Some((entity, mark))
        })
        .collect();
    let people: Vec<MapMark> = seen
        .into_iter()
        .map(|(entity, mark)| MapMark {
            attention: attention::plate_marks(world, Some(viewer), entity),
            ..mark
        })
        .collect();
    let ways: Vec<MapMark> = area::warps(&content, area)
        .into_iter()
        .map(|(_, warp)| warp)
        .filter(|object| object.to.area != area)
        .map(|object| {
            let to = Whereabouts::at(&content, object.to.area, object.to.at);
            (object, to)
        })
        .map(|(object, to)| MapMark {
            kind: MapMarkKind::WayOut,
            who: None,
            name: to.label(&content),
            mention: Some(Mention::Place(to)),
            at: object.shape.center(),
            attention: Vec::new(),
            opacity: 1.0,
            icon: None,
        })
        .collect();
    let taker = item::DropTaker::of(world, viewer);
    let loot: Vec<MapMark> = world
        .query::<(
            &AreaTag,
            &Position,
            &DroppedItem,
            Option<&Reservation>,
            Option<&Opacity>,
        )>()
        .iter(world)
        .filter(|(tag, at, _, reservation, _)| {
            tag.area == area
                && eye.distance_to(at.pos) <= sight.0
                && item::takeable(*reservation, &taker)
        })
        .filter_map(|(_, at, dropped, _, opacity)| {
            let def = dropped.item.get(&content);
            let rarity = def.rarity.get(&content);
            rarity.on_minimap.then(|| MapMark {
                kind: MapMarkKind::Loot,
                who: None,
                name: def.name.to_string(),
                mention: Some(Mention::Item(dropped.item)),
                at: at.pos,
                attention: Vec::new(),
                opacity: opacity.map_or(1.0, |opacity| opacity.0),
                icon: rarity.icon.clone(),
            })
        })
        .collect();
    people.into_iter().chain(ways).chain(loot).collect()
}

struct MapView {
    me: Entity,
    area: AreaId,
    at: Pos<Meters>,
    facing: Radians,
    reach: Meters,
    step: MapReachStep,
    last_step: MapReachStep,
    sight: Meters,
    yaw: f32,
    window: MapWindow,
    content: Content,
    /// Whether the map shows an area its viewer is not in.
    away: bool,
    hidden: BTreeSet<MinimapElement>,
}

#[derive(Clone, Copy)]
enum MapWindow {
    Disc {
        center: Pos2,
        turning: bool,
    },
    Sheet {
        rect: egui::Rect,
        middle: Pos<Meters>,
    },
}

impl MapView {
    fn of(
        world: &World,
        step: impl FnOnce(&MapReaches, Meters) -> MapReachStep,
        window: impl FnOnce(Pos<Meters>) -> MapWindow,
    ) -> Option<MapView> {
        let me = session::me(world)?;
        let settings = world.resource::<GameSettings>();
        let reaches = &settings.map_reaches;
        let step = step(reaches, settings.sight).min(reaches.last_step());
        let at = stands_at(world, me)?;
        Some(MapView {
            me,
            area: world.get::<AreaTag>(me)?.area,
            at,
            facing: world.get::<Actor>(me).map_or(Radians(0.0), |me| me.facing),
            reach: reaches.at(step),
            step,
            last_step: reaches.last_step(),
            sight: settings.sight,
            yaw: world.get_resource::<CameraRig>()?.yaw().0,
            window: window(at),
            content: world.resource::<Content>().clone(),
            away: false,
            hidden: BTreeSet::new(),
        })
    }

    fn messages(&self) -> &MapMessages {
        &messages::of(&self.content).map
    }

    fn key(&self) -> &'static str {
        match self.window {
            MapWindow::Disc { .. } => "minimap",
            MapWindow::Sheet { .. } => "map",
        }
    }

    fn shows(&self, element: MinimapElement) -> bool {
        !self.hidden.contains(&element)
    }

    fn turns(&self) -> bool {
        matches!(self.window, MapWindow::Disc { turning: true, .. })
    }

    fn ground_turn(&self) -> f32 {
        if self.turns() { self.yaw } else { 0.0 }
    }

    fn center(&self) -> Pos2 {
        match self.window {
            MapWindow::Disc { center, .. } => center,
            MapWindow::Sheet { rect, .. } => rect.center(),
        }
    }

    fn middle(&self) -> Pos<Meters> {
        match self.window {
            MapWindow::Disc { .. } => self.at,
            MapWindow::Sheet { middle, .. } => middle,
        }
    }

    // Both maps draw the ground at one scale, so a reach is as far across either.
    fn per_meter(&self) -> f64 {
        f64::from(minimap::GROUND) / self.reach.0
    }

    fn point(&self, at: Pos<Meters>) -> Pos2 {
        let middle = self.middle();
        let per_meter = self.per_meter();
        let from_middle = Vec2::new(
            ((at.x - middle.x) * per_meter) as f32,
            ((at.y - middle.y) * per_meter) as f32,
        );
        self.center() + turned(from_middle, self.ground_turn())
    }

    fn ground(&self, point: Pos2) -> Pos<Meters> {
        let middle = self.middle();
        let per_meter = self.per_meter();
        let from_middle = turned(point - self.center(), -self.ground_turn());
        Pos::new(
            middle.x + f64::from(from_middle.x) / per_meter,
            middle.y + f64::from(from_middle.y) / per_meter,
        )
    }

    fn north(&self) -> Vec2 {
        turned(Vec2::UP, self.ground_turn())
    }

    // At yaw nothing the camera looks north.
    fn looks(&self) -> Vec2 {
        turned(Vec2::UP, self.ground_turn() - self.yaw)
    }

    fn faces(&self) -> Vec2 {
        let heading = self.facing.heading();
        turned(
            Vec2::new(heading.x as f32, heading.y as f32),
            self.ground_turn(),
        )
    }

    fn outline(&self) -> Vec<Pos2> {
        match self.window {
            MapWindow::Disc { center, .. } => round(center, minimap::GROUND),
            MapWindow::Sheet { rect, .. } => vec![
                rect.left_top(),
                rect.right_top(),
                rect.right_bottom(),
                rect.left_bottom(),
            ],
        }
    }

    fn holds(&self, point: Pos2) -> bool {
        match self.window {
            MapWindow::Disc { center, .. } => (point - center).length() <= minimap::GROUND - 2.0,
            MapWindow::Sheet { rect, .. } => rect.shrink(PERSON).contains(point),
        }
    }

    fn holds_ring(&self, radius: f32) -> bool {
        match self.window {
            MapWindow::Disc { .. } => radius <= minimap::GROUND - 2.0,
            MapWindow::Sheet { .. } => true,
        }
    }
}

fn chart(ui: &mut Ui, world: &mut World, view: &MapView, pin: Option<&MapPin>) {
    ground_under(ui, world, view);
    let names = regions(ui, view);
    if !view.away {
        if !view.turns() && view.shows(MinimapElement::ViewDirection) {
            wedge(ui, view);
        }
        if view.shows(MinimapElement::SightRing) {
            sight_ring(ui, view);
        }
        let mut marks = marks(world, view.me);
        marks.retain(|mark| view.shows(mark.kind.element()));
        if !view.shows(MinimapElement::Attention) {
            for mark in &mut marks {
                mark.attention.clear();
            }
        }
        marked(ui, world, view, &marks);
        if view.shows(MinimapElement::Me) {
            myself(ui, view);
        }
    }
    if let Some(pin) = pin {
        pinned(ui, view, pin);
    }
    letter_names(ui, view, names);
}

/// The regions of the area on the sheet: each one's name where it fits, until the region spans
/// the sheet and the regions in it have room for theirs, so zooming in hands the names over from
/// the outer regions to the inner, one tier at a time; and the borders of two tiers only, the
/// outermost tier named as major borders and the tier within it as minor ones, so a border's
/// line always says which kind of region it parts. Each name and each border's stroke fades in
/// and out as it starts and stops being drawn, so a zoom or a drag hands them over without a pop.
/// Gives the names, which are lettered over everything else on the sheet.
fn regions(ui: &mut Ui, view: &MapView) -> Vec<RegionName> {
    let MapWindow::Sheet { rect, .. } = view.window else {
        return Vec::new();
    };
    let Some(area) = area::loaded(&view.content, view.area) else {
        return Vec::new();
    };
    let regions = &area.regions;
    if regions.is_empty() {
        return Vec::new();
    }
    let gui = ui.ctx().clone();
    let fade = |id: RegionId, what: &str, on: bool| {
        gui.animate_bool_with_time(
            egui::Id::new(("region fade", view.area, id.0, what)),
            on,
            REGION_FADE_SECS,
        )
    };
    let painter = ui.painter().with_clip_rect(rect);
    let per_meter = view.per_meter();
    let across = |id| {
        let bounds = regions.bounds(id);
        (bounds.size.width.max(bounds.size.height) * per_meter) as f32
    };
    let sizes: HashMap<RegionId, (Lettering, f32, Vec2)> = regions
        .ids()
        .filter_map(|id| {
            let (lettering, per_size) = lettering_of(ui, view, regions, id)?;
            let size = (lettering.height.0 * per_meter) as f32 / (NAME_FILL * per_size.y);
            Some((id, (lettering, size, per_size)))
        })
        .collect();
    let dotted = |id| regions.map_indicator(id) == MapIndicator::Dot;
    let fits = |id: RegionId| {
        !dotted(id)
            && sizes
                .get(&id)
                .is_some_and(|&(_, size, _)| size >= NAME_SMALLEST)
    };
    let spans_sheet = |id| across(id) >= rect.width().min(rect.height());
    let in_tier = |id| regions.within(id).is_none_or(spans_sheet);
    let named = |id| {
        fits(id)
            && in_tier(id)
            && !(spans_sheet(id) && regions.children(id).iter().any(|&child| fits(child)))
    };
    let mut names: Vec<RegionName> = regions
        .ids()
        .filter(|&id| !dotted(id))
        .filter_map(|id| {
            let Some(&(lettering, size, per_size)) =
                sizes.get(&id).filter(|(_, size, _)| *size >= NAME_FAINTEST)
            else {
                fade(id, "name", false);
                return None;
            };
            let size = size.min(NAME_LARGEST);
            let centre = view.point(lettering.at);
            let angle = on_sheet(view, lettering.at, lettering.angle);
            let rot = egui::emath::Rot2::from_angle(angle);
            let corners = |half: Vec2| {
                [(-1.0, -1.0), (1.0, -1.0), (1.0, 1.0), (-1.0, 1.0)]
                    .map(|(x, y)| centre + rot * Vec2::new(x * half.x, y * half.y))
            };
            let set = named(id)
                && corners(per_size * size / 2.0)
                    .iter()
                    .all(|&corner| rect.contains(corner));
            let shown = fade(id, "name", set);
            (shown > 0.0).then(|| {
                let galley = name_galley(&painter, regions.name(id), size);
                let half = galley.size() / 2.0;
                RegionName {
                    region: id,
                    set,
                    shown,
                    galley,
                    corner: centre - rot * half,
                    covers: egui::Rect::from_points(&corners(half)),
                    angle,
                    size,
                    dot: None,
                }
            })
        })
        .collect();
    let mut taken: Vec<egui::Rect> = (names.iter())
        .filter(|name| name.set)
        .map(|name| name.covers)
        .collect();
    let mut dots: Vec<RegionId> = regions.ids().filter(|&id| dotted(id)).collect();
    let ground = |id| regions.bounds(id).size.width * regions.bounds(id).size.height;
    dots.sort_by(|&a, &b| ground(b).total_cmp(&ground(a)));
    for id in dots {
        let centre = view.point(regions.centre(id));
        if !rect.contains(centre) {
            fade(id, "dot", false);
            continue;
        }
        let galley = painter.layout_job(name_job(regions.name(id), DOT_NAME));
        let corner = centre + Vec2::new(DOT_RADIUS + DOT_GAP, -galley.size().y / 2.0);
        let covers = egui::Rect::from_min_size(corner, galley.size());
        let room = covers.union(egui::Rect::from_center_size(
            centre,
            Vec2::splat(2.0 * DOT_RADIUS),
        ));
        let set = in_tier(id)
            && rect.contains_rect(room)
            && !taken.iter().any(|other| other.intersects(room));
        if set {
            taken.push(room);
        }
        let shown = fade(id, "dot", set);
        if shown > 0.0 {
            names.push(RegionName {
                region: id,
                set,
                shown,
                galley,
                corner,
                covers,
                angle: 0.0,
                size: DOT_NAME,
                dot: Some(centre),
            });
        }
    }
    let major = names
        .iter()
        .filter(|name| name.set && name.dot.is_none())
        .map(|name| regions.depth(name.region))
        .min()
        .or_else(|| {
            let middle = regions.deepest(view.ground(rect.center()))?;
            Some(regions.depth(middle))
        });
    let corners = [rect.left_top(), rect.right_bottom()].map(|corner| view.ground(corner));
    let seen = Rect::from_points(corners);
    let shown: Vec<(f32, f32)> = regions
        .ids()
        .map(|id| {
            let depth = regions.depth(id);
            let drawn = !dotted(id) && across(id) >= REGION_SEEN_FROM;
            (
                fade(id, "major", drawn && major == Some(depth)),
                fade(
                    id,
                    "minor",
                    drawn && major.map(|major| major + 1) == Some(depth),
                ),
            )
        })
        .collect();
    let lines = |depth: usize, of: fn(&(f32, f32)) -> f32| -> Vec<(Vec<Pos2>, f32)> {
        regions
            .stretches(depth)
            .iter()
            .filter(|stretch| stretch.bounds.intersects(&seen))
            .filter_map(|stretch| {
                let alpha = (stretch.sides.iter())
                    .map(|side| of(&shown[side.0 as usize]))
                    .fold(0.0, f32::max);
                (alpha > 0.0).then(|| {
                    let mut line: Vec<Pos2> = Vec::new();
                    for &at in &stretch.points {
                        let at = view.point(at);
                        if line.last().is_none_or(|last| last.distance(at) >= 1.0) {
                            line.push(at);
                        }
                    }
                    (line, alpha)
                })
            })
            .collect()
    };
    // Every depth, as a tier handing its borders down still fades out after it stops leading.
    let depths = (0..).take_while(|&depth| !regions.stretches(depth).is_empty());
    let minors: Vec<(Vec<Pos2>, f32)> = depths
        .clone()
        .flat_map(|depth| lines(depth, |shown| shown.1))
        .collect();
    let majors: Vec<(Vec<Pos2>, f32)> = depths
        .flat_map(|depth| lines(depth, |shown| shown.0))
        .collect();
    for (line, shown) in minors {
        painter.add(Shape::line(
            line,
            Stroke::new(MINOR_LINE, MINOR_INK.gamma_multiply(shown)),
        ));
    }
    // Every major border's dark edge goes down before any one's ink, so where borders meet their
    // inks join into one line over one edge.
    for (line, shown) in &majors {
        painter.add(Shape::line(
            line.clone(),
            Stroke::new(
                MAJOR_LINE + 2.0 * HALO_WIDTH,
                BORDER_EDGE.gamma_multiply(*shown),
            ),
        ));
    }
    for (line, shown) in majors {
        painter.add(Shape::line(
            line,
            Stroke::new(MAJOR_LINE, REGION_INK.gamma_multiply(shown)),
        ));
    }
    names
}

/// A region's name as the sheet letters it this frame.
struct RegionName {
    region: RegionId,
    /// Whether the name is lettered, rather than fading out.
    set: bool,
    /// How far faded in it is, from 0 to 1.
    shown: f32,
    galley: Arc<egui::Galley>,
    /// The top left of its letters before they are turned by `angle`.
    corner: Pos2,
    /// The box its turned letters lie in.
    covers: egui::Rect,
    angle: f32,
    size: f32,
    /// The dot it is named beside, for a region the map marks with one.
    dot: Option<Pos2>,
}

/// Letters `names` over everything else on the sheet, each a label in the interface that a
/// screen reader names, which leaves the sheet beneath its hover and its drags.
fn letter_names(ui: &mut Ui, view: &MapView, names: Vec<RegionName>) {
    let MapWindow::Sheet { rect, .. } = view.window else {
        return;
    };
    let painter = ui.painter().with_clip_rect(rect);
    for name in names {
        if let Some(dot) = name.dot {
            painter.circle(
                dot,
                DOT_RADIUS,
                REGION_INK.gamma_multiply(name.shown),
                Stroke::new(DOT_EDGE, BORDER_EDGE.gamma_multiply(name.shown)),
            );
        }
        let halo = (name.size * NAME_HALO).max(1.0);
        let halo_ink = NAME_HALO_INK.gamma_multiply(name.shown);
        for step in 0..8 {
            let around = Vec2::angled(step as f32 * TAU / 8.0) * halo;
            painter.add(
                egui::epaint::TextShape::new(name.corner + around, name.galley.clone(), halo_ink)
                    .with_override_text_color(halo_ink)
                    .with_angle(name.angle),
            );
        }
        let ink = REGION_NAME.gamma_multiply(name.shown);
        if name.set {
            let said = name.galley.text().to_owned();
            ui.interact(
                name.covers,
                egui::Id::new(("region name", view.area, name.region.0)),
                Sense::hover(),
            )
            .widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Label, true, &said));
        }
        painter.add(
            egui::epaint::TextShape::new(name.corner, name.galley, ink)
                .with_override_text_color(ink)
                .with_angle(name.angle),
        );
    }
}

/// Where and how large `region`'s name is set, worked out once for the area and kept, with how
/// wide and tall a line of it stands for each point of its size: level, or leaning along the
/// region's longest run, as far as it still reads, where that fits it [`LEANING_GAIN`] times as large.
fn lettering_of(
    ui: &Ui,
    view: &MapView,
    regions: &Regions,
    region: RegionId,
) -> Option<(Lettering, Vec2)> {
    let key = egui::Id::new(("region lettering", view.area, region.0));
    if let Some(kept) = ui
        .ctx()
        .data(|data| data.get_temp::<Option<(Lettering, Vec2)>>(key))
    {
        return kept;
    }
    let galley = ui
        .painter()
        .layout_job(name_job(regions.name(region), NAME_MEASURED));
    let aspect = f64::from(galley.size().x / galley.size().y);
    let per_size = galley.size() / NAME_MEASURED;
    let level = regions.lettering(region, aspect, &[0.0]);
    let leaning = level.and_then(|level| {
        let leaning = on_sheet(view, level.at, regions.axis(region));
        let upright = if leaning > TAU / 4.0 {
            leaning - TAU / 2.0
        } else if leaning <= -TAU / 4.0 {
            leaning + TAU / 2.0
        } else {
            leaning
        };
        let angle = from_sheet(view, level.at, upright.clamp(-NAME_TILT, NAME_TILT));
        regions.lettering(region, aspect, &[angle])
    });
    let lettering = match (level, leaning) {
        (Some(level), Some(leaning)) if leaning.height.0 < level.height.0 * LEANING_GAIN => {
            Some(level)
        }
        (level, leaning) => leaning.or(level),
    }
    .map(|lettering| (lettering, per_size));
    ui.ctx().data_mut(|data| data.insert_temp(key, lettering));
    lettering
}

/// A region's name lettered at `size`: set at the nearest size at or above it of those a
/// half-doubling apart, and drawn down to `size`. A zoom changes a name's size smoothly, and
/// sets it afresh, its letters drawn by the font at a size it hasn't drawn them at, only as it
/// crosses one of those few sizes.
fn name_galley(painter: &egui::Painter, name: &str, size: f32) -> Arc<egui::Galley> {
    let set = ((size.log2() * NAME_SET_STEPS).ceil() / NAME_SET_STEPS).exp2();
    let galley = painter.layout_job(name_job(name, set));
    let mut drawn = egui::epaint::TextShape::new(Pos2::ZERO, galley, REGION_NAME);
    drawn.transform(TSTransform::from_scaling(size / set));
    drawn.galley
}

fn name_job(name: &str, size: f32) -> egui::text::LayoutJob {
    let mut job = egui::text::LayoutJob::default();
    job.append(
        name,
        0.0,
        egui::TextFormat {
            font_id: Face::SmallCaps.id(size),
            extra_letter_spacing: size * NAME_SPREAD,
            color: REGION_NAME,
            ..Default::default()
        },
    );
    job
}

/// The angle on the sheet of a line through `at` running `angle` from the ground's x axis,
/// measured over a stretch the sheet draws a good way long, which the sheet's own precision
/// can't round away.
fn on_sheet(view: &MapView, at: Pos<Meters>, angle: f64) -> f32 {
    let stretch = 100.0 / view.per_meter();
    let toward = view
        .point(at + crate::core::math::Offset::new(angle.cos() * stretch, angle.sin() * stretch));
    let way = toward - view.point(at);
    way.y.atan2(way.x)
}

/// The angle on the ground of a line through `at` drawn `angle` from the sheet's x axis.
fn from_sheet(view: &MapView, at: Pos<Meters>, angle: f32) -> f64 {
    let from = view.point(at);
    let way = view.ground(from + Vec2::angled(angle)) - at;
    way.y.atan2(way.x)
}

/// How wide across on the sheet a region must be before its border is drawn.
const REGION_SEEN_FROM: f32 = 24.0;
/// How wide a major border is drawn, inside its dark edge.
const MAJOR_LINE: f32 = 2.4;
/// How large a name set beside its region's dot is.
const DOT_NAME: f32 = 14.0;
/// How far a region's dot reaches from its centre, inside its dark edge.
const DOT_RADIUS: f32 = 3.5;
const DOT_EDGE: f32 = 1.5;
/// How far from its dot a name is set.
const DOT_GAP: f32 = 3.0;
/// How wide a minor border is drawn: one dark line, no edge.
const MINOR_LINE: f32 = 1.6;
/// The major border's edge, three quarters opaque: dark enough to read on any ground.
const MINOR_INK: Color32 = Color32::from_rgba_premultiplied(39, 35, 29, 191);
// Opaque, so a border's line and edge look alike wherever borders meet and their ends overlap.
const REGION_INK: Color32 = Color32::from_rgb(236, 224, 192);
const BORDER_EDGE: Color32 = Color32::from_rgb(52, 46, 38);
const REGION_NAME: Color32 = Color32::from_rgb(246, 236, 210);
/// The size a name is measured at to know its shape; it is drawn at whatever size fits.
const NAME_MEASURED: f32 = 32.0;
/// How much of the room a name fits in it fills, leaving the rest as a margin to its border.
const NAME_FILL: f32 = 1.35;
/// The smallest a name is lettered at: below it, the region is too small on the sheet to name.
const NAME_SMALLEST: f32 = 12.0;
/// The smallest a name is still drawn at while it fades out, below which it can't be seen.
const NAME_FAINTEST: f32 = 4.0;
/// How many sizes a name is set at to each doubling of its size.
const NAME_SET_STEPS: f32 = 2.0;
/// How long a region's name or border takes to fade in or out.
const REGION_FADE_SECS: f32 = 0.4;
/// The largest a name is lettered at, however much room its region has.
const NAME_LARGEST: f32 = 44.0;
/// How far a name's letters stand apart, as a share of its size.
const NAME_SPREAD: f32 = 0.16;
/// How much larger leaning along its region must let a name be lettered than level for it to
/// lean: a name reads best level, and leans only where that wins it real room.
const LEANING_GAIN: f64 = 1.25;
/// How far a name leans at most from level, so that it reads without turning one's head.
const NAME_TILT: f32 = TAU / 8.0;
/// How wide the dark edge round a name's letters is, as a share of its size.
const NAME_HALO: f32 = 0.06;
const NAME_HALO_INK: Color32 = Color32::from_black_alpha(150);

fn pinned(ui: &mut Ui, view: &MapView, pin: &MapPin) {
    let tip = view.point(pin.at);
    if !view.holds(tip) {
        return;
    }
    let head = tip - Vec2::new(0.0, PIN_TALL);
    let edge = Stroke::new(1.5, EDGE);
    let shank = vec![
        tip,
        head + Vec2::new(-PIN_HEAD * 0.8, PIN_HEAD * 0.5),
        head + Vec2::new(PIN_HEAD * 0.8, PIN_HEAD * 0.5),
    ];
    ui.painter()
        .add(Shape::closed_line(shank.clone(), halo(1.0)));
    ui.painter().circle_stroke(head, PIN_HEAD, halo(1.0));
    ui.painter().add(Shape::convex_polygon(shank, PIN, edge));
    ui.painter().circle(head, PIN_HEAD, PIN, edge);
    ui.painter().circle_filled(head, PIN_HEAD * 0.35, EDGE);
    let galley =
        ui.painter()
            .layout_no_wrap(pin.name.clone(), TextRole::Name.font_id(), Color32::WHITE);
    let name =
        Align2::LEFT_CENTER.anchor_size(head + Vec2::new(PIN_HEAD + 5.0, 0.0), galley.size());
    dusk::lettering(
        ui.painter(),
        name.min,
        galley,
        dusk::TEXT_SHADOW,
        TSTransform::IDENTITY,
    );
    let spot = egui::Rect::from_center_size(head, Vec2::splat(2.0 * HOVER_REACH)).union(name);
    let said = view.messages().pinned_by(view.key(), &pin.name);
    marker(ui, spot, ui.id().with("pin"))
        .widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Label, true, said.clone()));
}

const ROUND: usize = 72;
const BEAD: f32 = 9.0;
const BUTTON: f32 = 8.5;
/// How large a round button's sign is drawn.
const SIGN: f32 = 11.0;
const WEDGE_HALF: f32 = 0.5;
const WEDGE_REACH: f32 = 0.62;
const PERSON: f32 = 4.5;
const LOOT: f32 = 12.0;
const DIAMOND: f32 = 5.5;
const ARCH: Vec2 = Vec2::new(9.0, 10.0);
const ATTENTION: f32 = 14.0;
const HOVER_REACH: f32 = 9.0;
/// How wide the dark edge under each mark is.
const HALO_WIDTH: f32 = 2.0;
const HALO: Color32 = Color32::from_black_alpha(166);
/// How wide the sign is that says a townsperson wears more marks.
const MORE: f32 = 8.0;
/// How far from a townsperson's spot the ring lays their marks.
const RING: f32 = 22.0;
const MOST_IN_RING: usize = 4;
const RING_OPEN_SECS: f32 = 0.2;
const RING_CLOSE_SECS: f32 = 0.14;
const NAME_FROM_POINTER: Vec2 = Vec2::new(12.0, 14.0);
const PIN_HEAD: f32 = 6.0;
const PIN_TALL: f32 = 15.0;

const BLANK: Color32 = Color32::from_rgb(0xD9, 0xCB, 0xA3);
const NO_GROUND: Color32 = Color32::from_rgb(0x4B, 0x43, 0x3A);
const TOWNSPERSON: Color32 = Color32::from_rgb(0x6F, 0xB8, 0x74);
const CHARACTER: Color32 = Color32::from_rgb(0x5B, 0xA6, 0xE6);
const PARTY_MEMBER: Color32 = Color32::from_rgb(0xE6, 0xC2, 0x5B);
const PIN: Color32 = Color32::from_rgb(0xD9, 0x4F, 0x4F);
const EDGE: Color32 = ink::FRAME;

/// Asks, whether a map shows them or not, for the pictures of the whole area the player is in,
/// and for what the full map shows round the player at each of its zoom steps to be drawn ahead.
/// The ground under a map never changes, so what a map opens on, or zooms to, is already drawn.
fn preload(world: &mut World) {
    let Some(me) = session::me(world) else {
        return;
    };
    let (Some(area), Some(at)) = (
        world.get::<AreaTag>(me).map(|tag| tag.area),
        stands_at(world, me),
    ) else {
        return;
    };
    pictures::want_whole(world, area);
    tab::preload(world, area, at);
}

fn stands_at(world: &World, entity: Entity) -> Option<Pos<Meters>> {
    world
        .get::<RenderPosition>(entity)
        .map(|rendered| rendered.0)
        .or_else(|| world.get::<Position>(entity).map(|at| at.pos))
}

fn turned(offset: Vec2, by: f32) -> Vec2 {
    let (sin, cos) = by.sin_cos();
    Vec2::new(
        offset.x * cos - offset.y * sin,
        offset.x * sin + offset.y * cos,
    )
}

fn round(center: Pos2, radius: f32) -> Vec<Pos2> {
    (0..ROUND)
        .map(|step| center + Vec2::angled(TAU * step as f32 / ROUND as f32) * radius)
        .collect()
}

fn corners(view: &MapView, rect: Rect<Meters>) -> [Pos2; 4] {
    [
        Pos::new(rect.min_x(), rect.min_y()),
        Pos::new(rect.max_x(), rect.min_y()),
        Pos::new(rect.max_x(), rect.max_y()),
        Pos::new(rect.min_x(), rect.max_y()),
    ]
    .map(|corner| view.point(corner))
}

// egui clips to upright rects alone, so what the disc shows of a tile is cut out as a shape of
// its own. Both shapes must bulge outward everywhere.
fn within(shape: &[Pos2], quad: [Pos2; 4]) -> Vec<Pos2> {
    let middle = quad
        .iter()
        .fold(Vec2::ZERO, |sum, corner| sum + corner.to_vec2())
        / 4.0;
    let mut kept = shape.to_vec();
    for edge in 0..4 {
        let (from, to) = (quad[edge], quad[(edge + 1) % 4]);
        let along = to - from;
        let side = |point: Pos2| along.x * (point.y - from.y) - along.y * (point.x - from.x);
        let inward = side(middle.to_pos2()).signum();
        let cut = std::mem::take(&mut kept);
        for (index, &point) in cut.iter().enumerate() {
            let next = cut[(index + 1) % cut.len()];
            let (here, there) = (side(point) * inward, side(next) * inward);
            if here >= 0.0 {
                kept.push(point);
            }
            if (here >= 0.0) != (there >= 0.0) {
                kept.push(point + (next - point) * (here / (here - there)));
            }
        }
        if kept.is_empty() {
            break;
        }
    }
    kept
}

fn ground_under(ui: &Ui, world: &mut World, view: &MapView) {
    let shown = ground_shown(view);
    let pixels = (view.per_meter() * f64::from(ui.ctx().pixels_per_point())) as f32;
    let wanted = match view.window {
        MapWindow::Disc { .. } => pictures::Wanted::Minimap,
        MapWindow::Sheet { .. } => pictures::Wanted::Map,
    };
    pictures::want(world, view.area, shown, pixels, wanted);
    let painter = ui.painter();
    let disc = view.outline();
    painter.add(Shape::convex_polygon(disc.clone(), NO_GROUND, Stroke::NONE));
    let content = world.resource::<Content>();
    let Some(bounds) = area::loaded(content, view.area).map(|area| area.size.bounds()) else {
        return;
    };
    let held = within(&disc, corners(view, bounds));
    if held.len() >= 3 {
        painter.add(Shape::convex_polygon(held, BLANK, Stroke::NONE));
    }
    let now = ui.input(|input| input.time);
    let mut fading = false;
    let map = world.resource::<pictures::MapPictures>();
    for picture in map
        .pictures(view.area)
        .into_iter()
        .flat_map(|square| square.layers())
    {
        let shown = picture.shown(now);
        fading |= shown < 1.0;
        let tint = ui::paint::laid_over(shown);
        if let Some(ground) = picture.rect.intersection(&bounds) {
            pictured(
                painter,
                view,
                &disc,
                picture.texture,
                picture.rect,
                ground,
                tint,
            );
        }
    }
    if fading {
        ui.ctx().request_repaint();
    }
}

/// The stretch of ground the view's window reaches over, squared off.
fn ground_shown(view: &MapView) -> Rect<Meters> {
    let corners: Vec<Pos<Meters>> = view
        .outline()
        .into_iter()
        .map(|point| view.ground(point))
        .collect();
    let low = corners
        .iter()
        .fold(Pos::new(f64::INFINITY, f64::INFINITY), |low, at| {
            low.min(*at)
        });
    let high = corners.iter().fold(
        Pos::new(f64::NEG_INFINITY, f64::NEG_INFINITY),
        |high, at| high.max(*at),
    );
    Rect::from_points([low, high])
}

/// Draws the picture `texture` of the ground `rect` covers, as far as the view's `disc` shows it.
/// Draws the picture `texture` of the square `rect`, as far as `ground` of it, within `disc`.
fn pictured(
    painter: &egui::Painter,
    view: &MapView,
    disc: &[Pos2],
    texture: egui::TextureId,
    rect: Rect<Meters>,
    ground: Rect<Meters>,
    tint: Color32,
) {
    let shown = within(disc, corners(view, ground));
    if shown.len() < 3 {
        return;
    }
    let mut mesh = Mesh::with_texture(texture);
    for point in &shown {
        let at = view.ground(*point);
        mesh.vertices.push(Vertex {
            pos: *point,
            uv: Pos2::new(
                ((at.x - rect.min_x()) / rect.width()) as f32,
                ((at.y - rect.min_y()) / rect.height()) as f32,
            ),
            color: tint,
        });
    }
    for corner in 1..shown.len() as u32 - 1 {
        mesh.add_triangle(0, corner, corner + 1);
    }
    painter.add(Shape::mesh(mesh));
}

fn wedge(ui: &Ui, view: &MapView) {
    let looks = view.looks().angle();
    let reach = minimap::GROUND * WEDGE_REACH;
    let steps = 12;
    let from = view.point(view.at);
    let arc = (0..=steps).map(|step| {
        let angle = looks - WEDGE_HALF + 2.0 * WEDGE_HALF * step as f32 / steps as f32;
        from + Vec2::angled(angle) * reach
    });
    let shape: Vec<Pos2> = std::iter::once(from).chain(arc).collect();
    ui.painter().add(Shape::convex_polygon(
        shape,
        Color32::from_white_alpha(56),
        Stroke::new(1.0, Color32::from_white_alpha(150)),
    ));
}

fn sight_ring(ui: &Ui, view: &MapView) {
    let radius = (view.sight.0 * view.per_meter()) as f32;
    if !view.holds_ring(radius) {
        return;
    }
    let center = view.point(view.at);
    let dashes = ((TAU * radius / 9.0).round() as usize).max(8);
    let stroke = Stroke::new(1.0, Color32::from_white_alpha(190));
    for dash in 0..dashes {
        let from = TAU * dash as f32 / dashes as f32;
        let to = from + TAU / dashes as f32 * 0.55;
        ui.painter().line_segment(
            [
                center + Vec2::angled(from) * radius,
                center + Vec2::angled(to) * radius,
            ],
            stroke,
        );
    }
}

fn marked(ui: &mut Ui, world: &mut World, view: &MapView, marks: &[MapMark]) {
    let content = world.resource::<Content>().clone();
    let pointer = ui.input(|input| input.pointer.hover_pos());
    let on_disc: Vec<(usize, &MapMark, Pos2)> = marks
        .iter()
        .enumerate()
        .map(|(index, mark)| (index, mark, view.point(mark.at)))
        .filter(|(_, _, at)| view.holds(*at))
        .collect();
    let mut under = Vec::new();
    let mut topmost = None;
    // The more telling a kind, the later it is drawn, so it lies on top.
    for kind in [
        MapMarkKind::WayOut,
        MapMarkKind::Loot,
        MapMarkKind::Townsperson,
        MapMarkKind::Character,
        MapMarkKind::PartyMember,
    ] {
        for &(index, mark, at) in on_disc.iter().filter(|(_, mark, _)| mark.kind == kind) {
            let fill = |color: Color32| color.gamma_multiply(mark.opacity);
            let edge = Stroke::new(1.5, fill(EDGE));
            let halo = halo(mark.opacity);
            let said = match kind {
                MapMarkKind::WayOut => {
                    ui.painter().add(Shape::closed_line(arch(at), halo));
                    ui.painter()
                        .add(Shape::convex_polygon(arch(at), fill(ink::LIGHT), edge));
                    view.messages().way_out(view.key(), &mark.name)
                }
                MapMarkKind::Townsperson => {
                    ui.painter().circle_stroke(at, PERSON, halo);
                    ui.painter().circle(at, PERSON, fill(TOWNSPERSON), edge);
                    match mark.attention.len() {
                        0 | 1 => view.messages().named_on(view.key(), &mark.name),
                        _ => view.messages().more_marks(view.key(), &mark.name),
                    }
                }
                MapMarkKind::Loot => {
                    if let Some(icon) = mark.icon.as_ref().and_then(|icon| gui::image(world, icon))
                    {
                        let rect = egui::Rect::from_center_size(at, Vec2::splat(LOOT));
                        haloed(ui.painter(), &icon, rect, fill(Color32::WHITE));
                    }
                    view.messages().named_on(view.key(), &mark.name)
                }
                MapMarkKind::Character | MapMarkKind::PartyMember => {
                    let diamond = [Vec2::UP, Vec2::RIGHT, Vec2::DOWN, Vec2::LEFT]
                        .map(|corner| at + corner * DIAMOND)
                        .to_vec();
                    let color = if kind == MapMarkKind::PartyMember {
                        PARTY_MEMBER
                    } else {
                        CHARACTER
                    };
                    ui.painter().add(Shape::closed_line(diamond.clone(), halo));
                    ui.painter()
                        .add(Shape::convex_polygon(diamond, fill(color), edge));
                    if kind == MapMarkKind::PartyMember {
                        view.messages().party_member_on(view.key(), &mark.name)
                    } else {
                        view.messages().player_on(view.key(), &mark.name)
                    }
                }
            };
            let told = match (kind, mark.mention) {
                (MapMarkKind::WayOut, Some(place)) => view.messages().way_to(place.span(&content)),
                (MapMarkKind::Loot, Some(item)) => item.line(&content),
                (MapMarkKind::Character, _) => {
                    LineText::plain(view.messages().player_mark(&mark.name))
                }
                (MapMarkKind::PartyMember, _) => {
                    LineText::plain(view.messages().party_member_mark(&mark.name))
                }
                _ => LineText::plain(mark.name.clone()),
            };
            let spot = egui::Rect::from_center_size(at, Vec2::splat(2.0 * HOVER_REACH));
            let node = marker(ui, spot, ui.id().with(("mark", index)));
            let label = said.clone();
            node.widget_info(|| {
                egui::WidgetInfo::labeled(egui::WidgetType::Label, true, label.clone())
            });
            if pointer.is_some_and(|pointer| spot.contains(pointer)) {
                under.push(told);
                topmost = Some(node);
            }
        }
    }
    let mut shown = Vec::new();
    let mut ring = None;
    for &(_, mark, at) in &on_disc {
        let Some(&first) = mark.attention.first() else {
            continue;
        };
        let over = at + Vec2::new(0.0, -PERSON - ATTENTION / 2.0);
        let tint = Color32::WHITE.gamma_multiply(mark.opacity);
        if let Some(icon) = gui::image(world, &first.get(&content).picture) {
            let rect = egui::Rect::from_center_size(over, Vec2::splat(ATTENTION));
            haloed(ui.painter(), &icon, rect, tint);
        }
        let more = mark.attention.len() > 1;
        if more {
            plus(
                ui.painter(),
                at + Vec2::new(PERSON, -PERSON) * 0.9,
                mark.opacity,
            );
        }
        if let Some(who) = mark.who {
            shown.push(ShownMark {
                who,
                at,
                marks: mark.attention.clone(),
            });
            if more && ring.is_none() {
                ring =
                    ringed(ui, world, who, &mark.attention, at, pointer).map(|shown| (shown, at));
            }
        }
    }
    // A tooltip stands clear of what it is placed about, so one placed about the open ring
    // never hides the marks the ring lays out.
    let topmost = match &ring {
        Some((shown, at)) => topmost.map(|_| {
            let reach = 2.0 * ring_reach(shown.open);
            let disc = egui::Rect::from_center_size(*at, Vec2::splat(reach));
            marker(ui, disc, ui.id().with(("ring told", shown.who)))
        }),
        None => topmost,
    };
    let mut kept = world.resource_mut::<MarksShown>();
    kept.marks.insert(view.key(), shown);
    match ring {
        Some((ring, _)) => kept.rings.insert(view.key(), ring),
        None => kept.rings.remove(view.key()),
    };
    under.reverse();
    if let Some(topmost) = topmost {
        float::tooltip(&topmost, |ui| {
            let look = TextLook::role(TextRole::Tooltip, ui.visuals().text_color());
            for line in &under {
                text::show(ui, world, &line.styled(&content), look, None);
            }
        });
    }
}

/// The marks of townsfolk each map shows this frame, and the ring open on each, for a driver of
/// the client.
#[derive(Resource, Default)]
pub struct MarksShown {
    pub marks: HashMap<&'static str, Vec<ShownMark>>,
    pub rings: HashMap<&'static str, ShownRing>,
}

/// A townsperson's mark as a map shows it: where on screen, and the marks they wear, most
/// pressing first.
#[derive(Clone, Debug)]
pub struct ShownMark {
    pub who: Entity,
    pub at: Pos2,
    pub marks: Vec<AttentionId>,
}

/// The marks of a townsperson laid round their spot as the pointer rests on it, and how far open.
#[derive(Clone, Debug)]
pub struct ShownRing {
    pub who: Entity,
    pub marks: Vec<AttentionId>,
    pub open: f32,
}

/// The ring of `marks` round the townsperson `who` at `at`: it opens while the pointer rests on
/// them, stays while the pointer is on its marks, and folds back once the pointer leaves. Drawn
/// above the map and upright on screen, the first mark at the top.
fn ringed(
    ui: &Ui,
    world: &mut World,
    who: Entity,
    marks: &[AttentionId],
    at: Pos2,
    pointer: Option<Pos2>,
) -> Option<ShownRing> {
    let gui = ui.ctx().clone();
    let id = ui.id().with(("ring", who));
    let near = |reach: f32| pointer.is_some_and(|pointer| pointer.distance(at) <= reach);
    let was = gui.data(|data| data.get_temp::<bool>(id)).unwrap_or(false);
    let open = near(HOVER_REACH) || (was && near(RING + ATTENTION));
    gui.data_mut(|data| data.insert_temp(id, open));
    let secs = if open {
        RING_OPEN_SECS
    } else {
        RING_CLOSE_SECS
    };
    let t = gui.animate_bool_with_time_and_easing(id, open, secs, motion::ease_out);
    if t <= 0.0 {
        return None;
    }
    let content = world.resource::<Content>().clone();
    let painter = gui.layer_painter(egui::LayerId::new(egui::Order::Tooltip, id));
    painter.circle_filled(at, ring_reach(t), HALO.gamma_multiply(0.6 * t));
    let marks: Vec<AttentionId> = marks.iter().take(MOST_IN_RING).copied().collect();
    let mut named = None;
    for (place, &mark) in marks.iter().enumerate() {
        let angle = -TAU / 4.0 + TAU * place as f32 / marks.len() as f32;
        let spot = at + Vec2::angled(angle) * RING * t;
        if let Some(icon) = gui::image(world, &mark.get(&content).picture) {
            let rect = egui::Rect::from_center_size(spot, Vec2::splat(ATTENTION));
            haloed(&painter, &icon, rect, Color32::WHITE.gamma_multiply(t));
        }
        if pointer.is_some_and(|pointer| pointer.distance(spot) <= ATTENTION / 2.0) {
            named = Some(mark);
        }
    }
    if let Some(mark) = named.filter(|_| t >= 1.0) {
        let name = mark.get(&content).name.clone();
        float::at_pointer(
            &gui,
            id.with("named"),
            egui::Order::Tooltip,
            NAME_FROM_POINTER,
            |ui| {
                dusk::label(
                    ui,
                    &name,
                    TextRole::Name.font_id(),
                    Color32::WHITE,
                    dusk::TEXT_SHADOW,
                    TSTransform::IDENTITY,
                )
            },
        );
    }
    Some(ShownRing {
        who,
        marks,
        open: t,
    })
}

/// How far a ring `open` that far reaches from the townsperson it is laid round.
fn ring_reach(open: f32) -> f32 {
    (RING + ATTENTION / 2.0 + 3.0) * open
}

/// The dark edge under every mark's shape, so it reads on grass, sand, liquid and roofs alike.
fn halo(opacity: f32) -> Stroke {
    Stroke::new(1.5 + 2.0 * HALO_WIDTH, HALO.gamma_multiply(opacity))
}

/// `icon` in `rect` over a dark edge of its own shape.
fn haloed(painter: &egui::Painter, icon: &GuiImage, rect: egui::Rect, tint: Color32) {
    let whole = egui::Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0));
    let shadow = HALO.gamma_multiply(tint.a() as f32 / 255.0);
    painter.image(icon.texture, rect.expand(HALO_WIDTH), whole, shadow);
    painter.image(icon.texture, rect, whole, tint);
}

/// The sign on a townsperson's mark that they wear more marks than it shows.
fn plus(painter: &egui::Painter, at: Pos2, opacity: f32) {
    painter.circle(at, MORE / 2.0, HALO.gamma_multiply(opacity), Stroke::NONE);
    let spot = egui::Rect::from_center_size(at, Vec2::splat(MORE * 0.7));
    Mark::Plus.paint(painter, spot, Color32::WHITE.gamma_multiply(opacity));
}

fn arch(at: Pos2) -> Vec<Pos2> {
    let half = ARCH.x / 2.0;
    let round = (0..=8).map(|step| {
        let angle = TAU / 2.0 + TAU / 2.0 * step as f32 / 8.0;
        at + Vec2::new(0.0, half - ARCH.y / 2.0) + Vec2::angled(angle) * half
    });
    round
        .chain([
            at + Vec2::new(half, ARCH.y / 2.0),
            at + Vec2::new(-half, ARCH.y / 2.0),
        ])
        .collect()
}

// Two halves, since egui fills only shapes that bulge outward everywhere.
fn arrow(ui: &Ui, at: Pos2, toward: Vec2, size: f32, fill: Color32) {
    let across = toward.rot90();
    let tip = at + toward * size;
    let notch = at - toward * size * 0.35;
    let wings = [-1.0, 1.0].map(|side| at - toward * size * 0.8 + across * side * size * 0.7);
    for wing in wings {
        ui.painter().add(Shape::convex_polygon(
            vec![tip, wing, notch],
            fill,
            Stroke::NONE,
        ));
    }
    ui.painter().add(Shape::closed_line(
        vec![tip, wings[0], notch, wings[1]],
        Stroke::new(1.5, EDGE),
    ));
}

fn myself(ui: &mut Ui, view: &MapView) {
    let at = view.point(view.at);
    arrow(ui, at, view.faces(), 8.0, Color32::WHITE);
    let spot = egui::Rect::from_center_size(at, Vec2::splat(16.0));
    let said = view.messages().you_here(view.key());
    marker(ui, spot, ui.id().with("me"))
        .widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Label, true, said.clone()));
}

fn north_bead(ui: &mut Ui, world: &mut World, at: Pos2) {
    let content = world.resource::<Content>().clone();
    let words = &messages::of(&content).map;
    let spot = egui::Rect::from_center_size(at, Vec2::splat(2.0 * BEAD));
    let bead = ui
        .interact(spot, ui.id().with("north"), Sense::click())
        .on_hover_cursor(egui::CursorIcon::PointingHand);
    bead.widget_info(|| {
        egui::WidgetInfo::labeled(egui::WidgetType::Button, true, words.face_north())
    });
    let rim = if bead.hovered() {
        ink::GOLD2
    } else {
        ink::GOLD
    };
    ui.painter()
        .circle(at, BEAD, ink::FRAME, Stroke::new(1.5, rim));
    glyph::centered(ui.painter(), at, "N", Face::BookBold.id(12.0), ink::GOLD2);
    float::tooltip(&bead, |ui| {
        ui.label(TextRole::Tooltip.rich(words.north_tip()));
    });
    if bead.clicked()
        && let Some(mut rig) = world.get_resource_mut::<CameraRig>()
    {
        rig.face(Radians(0.0));
    }
}

fn reach_buttons(ui: &mut Ui, view: &MapView, places: [Pos2; 2]) -> Option<MapReachStep> {
    let closer = (view.step.0 > 0).then(|| MapReachStep(view.step.0 - 1));
    let wider = (view.step < view.last_step).then(|| MapReachStep(view.step.0 + 1));
    let pressed = [
        (
            "closer",
            Mark::Plus,
            view.messages().closer(view.key()),
            closer,
        ),
        (
            "wider",
            Mark::Minus,
            view.messages().wider(view.key()),
            wider,
        ),
    ]
    .into_iter()
    .zip(places)
    .map(|((key, sign, said, step), at)| {
        let button = round_button(ui, at, key, &said, step.is_some());
        let spot = egui::Rect::from_center_size(at, Vec2::splat(SIGN));
        sign.paint(ui.painter(), spot, button.ink);
        step.filter(|_| button.response.clicked())
    })
    .collect::<Vec<_>>();
    pressed.into_iter().flatten().next()
}

struct RoundButton {
    response: egui::Response,
    ink: Color32,
}

fn round_button(
    ui: &mut Ui,
    at: Pos2,
    key: &'static str,
    said: &str,
    enabled: bool,
) -> RoundButton {
    let spot = egui::Rect::from_center_size(at, Vec2::splat(2.0 * BUTTON));
    let response = ui
        .interact(spot, ui.id().with(key), Sense::click())
        .on_hover_cursor(egui::CursorIcon::PointingHand);
    response.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, enabled, said));
    let (fill, ink) = match (enabled, response.hovered()) {
        (false, _) => (ink::HONEY2, ink::INK3),
        (true, true) => (ink::LIGHT, ink::INK),
        (true, false) => (ink::CREAM, ink::INK),
    };
    ui.painter()
        .circle(at, BUTTON, fill, Stroke::new(1.5, ink::FRAME));
    RoundButton { response, ink }
}

fn wheeled(ui: &Ui, world: &World, chart: &egui::Response, view: &MapView) -> Option<MapReachStep> {
    if !chart.contains_pointer() {
        return None;
    }
    let zooms = [InputAction::ZoomIn, InputAction::ZoomOut];
    if zooms.iter().any(|zoom| map::takes_wheel(world, *zoom)) {
        // Whatever scrolls around the map stays put while the wheel steps its reach.
        ui.input_mut(|input| input.smooth_scroll_delta = Vec2::ZERO);
    }
    let [closer, wider] = zooms.map(|zoom| i64::from(map::wheeled(world, zoom)));
    let step = (i64::from(view.step.0) - closer + wider).clamp(0, i64::from(view.last_step.0));
    (step != i64::from(view.step.0)).then_some(MapReachStep(step as u32))
}

/// A mark on a map. It takes clicks and drags from the ground under it, so the ground shows its
/// cursor and moves only while the pointer is on bare ground.
fn marker(ui: &Ui, spot: egui::Rect, id: egui::Id) -> egui::Response {
    ui.interact(spot, id, Sense::click_and_drag())
}

/// The label of `place` centred under `top`, its trail told when pointed at.
fn lettered(ui: &mut Ui, place: &ShownPlace, top: Pos2) -> egui::Rect {
    let name = &place.label;
    let galley =
        ui.painter()
            .layout_no_wrap(name.to_owned(), TextRole::Name.font_id(), Color32::WHITE);
    let rect = Align2::CENTER_TOP.anchor_size(top + Vec2::new(0.0, 3.0), galley.size());
    let caption = ui
        .interact(rect, ui.id().with("area"), Sense::hover())
        .on_hover_cursor(egui::CursorIcon::Default);
    caption.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Label, true, name));
    place.trail_on(caption);
    dusk::lettering(
        ui.painter(),
        rect.min,
        galley,
        dusk::TEXT_SHADOW,
        TSTransform::IDENTITY,
    );
    rect
}

messages! {
    /// What the game says on its map.
    pub struct MapMessages {
        /// What a pin on the map is announced as on the minimap or the map, `{view}` being `minimap` or `map` and `{name}` who pinned it.
        pinned_by(view: Text, name: Text),
        /// What the player's own arrow is announced as, `{view}` being `minimap` or `map`.
        you_here(view: Text),
        /// What a way out is announced as, `{view}` being `minimap` or `map` and `{place}` where it leads.
        way_out(view: Text, place: Text),
        /// What a way out says in its tooltip, `{place}` being where it leads.
        way_to[place: Line],
        /// What another player is announced as, `{view}` being `minimap` or `map` and `{name}` their name.
        player_on(view: Text, name: Text),
        /// What another player says in their tooltip, `{name}` being their name.
        player_mark(name: Text),
        /// What a party member is announced as, `{view}` being `minimap` or `map` and `{name}` their name.
        party_member_on(view: Text, name: Text),
        /// What a party member says in their tooltip, `{name}` being their name.
        party_member_mark(name: Text),
        /// What a townsperson or dropped item is announced as, `{view}` being `minimap` or `map` and `{name}` its name.
        named_on(view: Text, name: Text),
        /// What a townsperson who wears more marks than their map mark shows is announced as,
        /// `{view}` being `minimap` or `map` and `{name}` their name.
        more_marks(view: Text, name: Text),
        /// What the north bead on the map is announced as.
        face_north,
        /// The tooltip of the north bead on the map.
        north_tip,
        /// What the button that brings the map in closer is announced as, `{view}` being `minimap` or `map`.
        closer(view: Text),
        /// What the button that widens the map is announced as, `{view}` being `minimap` or `map`.
        wider(view: Text),
        /// What the screen reader reads of the minimap, `{place}` being the place it shows, by its location label, and `{reach}` how many meters it reaches.
        minimap_of(place: Text, reach: Number),
        /// What the screen reader reads of the map, `{place}` being the place it shows, by its location label, and `{reach}` how many meters it reaches.
        map_of(place: Text, reach: Number),
        /// The button and tooltip that bring the map back to where the player stands.
        centre_on_you,
        /// What a warp says when it finds nobody to move.
        nobody_to_warp,
        /// What a warp back to the spawn point says when the player has none.
        no_spawn_point,
        /// What a warp says when it would take a non-player out of their area.
        npcs_stay,
        /// What a warp says when it would take someone into an instanced area.
        no_following_into_instance,
        /// What a warp to another actor says when that actor can't be found.
        nobody_to_warp_to,
        /// What spawning an object says when the spot can't hold it.
        nothing_can_stand,
    }
}
