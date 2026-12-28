//! Where everyone and everything a scene stands by itself may stand.

use std::collections::BTreeMap;
use std::sync::Arc;

use engine::core::content::Content;
use engine::core::math::{Pos, Rect, Size};
use engine::core::parts::{
    Asking, KindWork, Laying, PartScene, PartSet, PartsChange, Places, ScenePart, SceneSetting,
};
use engine::core::render::camera::Lens;
use engine::core::units::Meters;
use engine::core::work::OffFrame;
use engine::part_kinds;
use engine::systems::actor::Hitbox;
use engine::systems::area::prop::PropId;
use engine::systems::area::{Area, Flattened, LaidModule, ModuleKey};
use engine::systems::npc::{NpcId, absence};
use engine::systems::population::Spawns;
use engine::systems::spawner::Stocked;
use imbl::OrdMap;

/// Everyone and everything the scene of a picture may stand by itself, under whatever sky, by the
/// ground it may stand on. Told from the scene and the content alone, so finding them reads no
/// ground.
pub struct CastSpots {
    parts: PartSet<CastModules>,
    /// Those of a size together, by how many times a metre is doubled for the widest of them to fit: a
    /// view tells one from the farther off the larger it is, so few that are huge have it look no farther
    /// for the rest.
    by_size: OrdMap<i32, Places<ModuleKey>>,
}

impl CastSpots {
    /// Those of `area`, going on from the ones `before` and the area those were of.
    pub fn of(
        content: &Content,
        area: &Area,
        before: Option<(&CastSpots, &Area)>,
        off: &OffFrame,
    ) -> CastSpots {
        let was = before.map(|(spots, _)| &spots.parts);
        let modules = PartsChange::between(before.map(|(_, area)| &area.parts), &area.parts);
        let on = Arc::new(area.heights.size().bounds());
        let parts = PartSet::standing(&CAST_KINDS, was, modules.nodes(), (content, on), off);
        let mut by_size = before.map_or_else(OrdMap::new, |(spots, _)| spots.by_size.clone());
        let change = PartsChange::between(was, &parts);
        for (key, spot) in change.went::<CastSpot>() {
            if let Some(places) = by_size.get_mut(&spot.size()) {
                places.take(key.node, spot.ground);
            }
        }
        for (key, spot) in change.came::<CastSpot>() {
            let places = by_size.entry(spot.size()).or_default();
            places.put(key.node, spot.ground);
        }
        CastSpots { parts, by_size }
    }

    /// Those that show to an eye over `eye` through `lens`, wherever it looks, by their places among
    /// the modules of `area`, each with how far off it does, in order.
    pub fn shown(&self, area: &Area, eye: Pos<Meters>, lens: Lens) -> Vec<(u32, f64)> {
        let near = self.by_size.iter().flat_map(|(size, places)| {
            let reach = lens.shown_within(Meters(f64::from(*size).exp2())).0;
            places.within(Rect::new(eye, Size::zero()).inflate(reach, reach))
        });
        let shown = near.filter_map(|module| {
            let spot = self.parts.brought::<CastSpot>(module).first()?;
            let reach = lens.shown_within(spot.extent).0;
            (away(spot.ground, eye) <= reach).then_some((area.place_of(module)?, reach))
        });
        let mut shown: Vec<(u32, f64)> = shown.collect();
        shown.sort_unstable_by_key(|(module, _)| *module);
        shown
    }

    pub fn work(&self) -> &BTreeMap<&'static str, KindWork> {
        self.parts.work()
    }
}

/// The modules of an area as who stands in it is told from them.
struct CastModules;

impl PartScene for CastModules {
    type Key = ModuleKey;
    type Node = Flattened;
    /// The ground the area lies on.
    type Given = Rect<Meters>;
}

part_kinds! {
    static CAST_KINDS: CastModules {
        setting CastGround,
        part CastSpot,
    }
}

#[derive(PartialEq)]
struct CastGround(Rect<Meters>);

impl SceneSetting<CastModules> for CastGround {
    fn of(laying: &Laying<CastModules, Self>) -> CastGround {
        CastGround(*laying.given())
    }
}

/// Where one of the cast may stand, and how far across it is at the most.
#[derive(PartialEq)]
struct CastSpot {
    ground: Rect<Meters>,
    extent: Meters,
}

impl CastSpot {
    fn size(&self) -> i32 {
        self.extent.0.max(f64::MIN_POSITIVE).log2().ceil() as i32
    }
}

impl ScenePart<CastModules> for CastSpot {
    fn of(placed: &Arc<Flattened>, asking: &Asking<CastModules, Self>) -> Vec<CastSpot> {
        let content = asking.content();
        let point = |at| Rect::new(at, Size::zero());
        let spot = match &placed.module {
            LaidModule::Resident(resident) => {
                let signs = resident.npc.get(content).away.iter().enumerate();
                let signs = signs.filter_map(|(span, _)| {
                    let span = absence::AbsenceSpanAt(span as u32);
                    across(content, absence::sign_of(content, resident.npc, span)?)
                });
                let extent = signs.fold(tall(content, resident.npc), wider);
                Some((point(resident.at), extent))
            }
            LaidModule::Object(object) => {
                let look = object.look.and_then(|look| across(content, look));
                let extent = look.map(|extent| Meters(extent.0 * f64::from(object.scale)));
                extent.map(|extent| (point(object.shape.center()), extent))
            }
            // What a copy of a saved group keeps stocked is previewed where the group is worked on.
            module if placed.chain.is_empty() => {
                let ground = || asking.setting::<CastGround>().0;
                Stocked::of(module, ground).map(|stocked| {
                    let extents = stocked
                        .spawner
                        .shares()
                        .filter_map(|share| match share.what {
                            Spawns::Npc { npc } => Some(tall(content, npc)),
                            Spawns::Resource { resource } => across(content, resource),
                        });
                    let widest = extents.fold(Meters(0.0), wider);
                    (stocked.ground.bounds, widest)
                })
            }
            _ => None,
        };
        let spot = spot.map(|(ground, extent)| CastSpot { ground, extent });
        spot.into_iter().collect()
    }

    fn covers(&self) -> Option<Rect<Meters>> {
        Some(self.ground)
    }
}

/// How far `at` lies from `ground`, nothing inside it.
fn away(ground: Rect<Meters>, at: Pos<Meters>) -> f64 {
    let (least, most) = (ground.min(), ground.max());
    let outside = |at: f64, least: f64, most: f64| (least - at).max(at - most).max(0.0);
    outside(at.x, least.x, most.x).hypot(outside(at.y, least.y, most.y))
}

/// How far across the body of `npc` is at the most.
fn tall(content: &Content, npc: NpcId) -> Meters {
    let Hitbox(body) = npc.get(content).appearance(content).hitbox(content);
    Meters(body.height.0.max(body.radius.0 * 2.0))
}

/// How far across the model of `prop` is at the most: none of a prop without one.
fn across(content: &Content, prop: PropId) -> Option<Meters> {
    let model = prop.get(content).model.as_ref()?;
    let bounds = content.model(&model.path())?.bounds;
    Some(Meters(f64::from((bounds.max - bounds.min).max_element())))
}

fn wider(a: Meters, b: Meters) -> Meters {
    Meters(a.0.max(b.0))
}
