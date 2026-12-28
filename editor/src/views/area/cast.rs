//! Who stands in a view of a scene: each resident at its spot in its pose or the sign of one that is
//! away, each object the sky shows as the prop it looks like, and what the preview of each spawner
//! stands. Where any of them may stand is found beside the frames with the picture; a frame looks
//! only round the eye, and only once the view, the picture or the sky is another.

use std::borrow::Borrow;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::hash::Hash;
use std::sync::Arc;

use bevy::math::{DVec3, Vec3};
use bevy::tasks::futures::check_ready;
use engine::core::content::{Content, ContentFile, ContentId};
use engine::core::math::{Pos, Rect, Size};
use engine::core::render::camera::{Lens, View};
use engine::core::render::{RenderOrigin, WorldPlace, facing_rotation};
use engine::core::units::{Degrees, Meters, Storey, StoreyPos};
use engine::core::work::{OffFrame, Work, WorkKind, WorkStep, WorkTask, off_frame};
use engine::systems::actor::held;
use engine::systems::actor::stance;
use engine::systems::actor::{Action, ActorModel, Hitbox, Motion, Pose};
use engine::systems::area::prop::{PropId, PropPlacement};
use engine::systems::area::sky::Sky;
use engine::systems::area::{Area, LaidModule, Picture};
use engine::systems::npc::{NpcId, absence};
use engine::systems::population::{Population, Spawns};
use engine::systems::spawner::Stocked;

use super::hour::ShownSky;
use super::life::{self, PreviewPlace};
use super::viewport::{Ghost, StageClip, StandingActor};
use super::{AreaFrame, draw, shown_sky};
use crate::app::Editor;
use crate::doc::NodeGrid;

/// Everyone and everything the scene of a picture may stand by itself, under whatever sky, by the
/// ground it may stand on, those of a size together: a view tells one from the farther off the
/// larger it is. Told from the scene and the content alone, so finding them reads no ground.
pub(super) struct CastSpots(Vec<(Meters, NodeGrid<Extent, u32>)>);

/// How far across what stands on a spot is at the most.
#[derive(PartialEq)]
struct Extent(Meters);

impl CastSpots {
    pub fn of(content: &Content, picture: &Picture) -> CastSpots {
        let mut by_size: BTreeMap<i32, Vec<(u32, Rect<Meters>, Extent)>> = BTreeMap::new();
        for (module, placed) in (0..).zip(&*picture.placed) {
            let stocked = || {
                let is_own = placed.chain.is_empty();
                is_own.then(|| picture.area.stocked(module)).flatten()
            };
            let point = |at| Rect::new(at, Size::zero());
            let (ground, extent) = match &placed.module {
                LaidModule::Resident(resident) => {
                    let signs = resident.npc.get(content).away.iter().enumerate();
                    let signs = signs.filter_map(|(span, _)| {
                        let span = absence::AbsenceSpanAt(span as u32);
                        across(content, absence::sign_of(content, resident.npc, span)?)
                    });
                    let widest = signs.fold(tall(content, resident.npc), wider);
                    (point(resident.at), widest)
                }
                LaidModule::Object(object) => {
                    let look = object.look.and_then(|look| across(content, look));
                    let Some(extent) = look else { continue };
                    let extent = Meters(extent.0 * f64::from(object.scale));
                    (point(object.shape.center()), extent)
                }
                _ => {
                    let Some(stocked) = stocked() else { continue };
                    let shares = stocked.spawner.shares();
                    let extents = shares.filter_map(|share| match share.what {
                        Spawns::Npc { npc } => Some(tall(content, npc)),
                        Spawns::Resource { resource } => across(content, resource),
                    });
                    (stocked.ground.bounds, extents.fold(Meters(0.0), wider))
                }
            };
            let size = extent.0.max(f64::MIN_POSITIVE).log2().ceil() as i32;
            let alike = by_size.entry(size).or_default();
            alike.push((module, ground, Extent(extent)));
        }
        let grids = by_size.into_values().map(|alike| {
            let extents = alike.iter().map(|(_, _, extent)| extent.0);
            (extents.fold(Meters(0.0), wider), NodeGrid::new(alike))
        });
        CastSpots(grids.collect())
    }

    pub fn says_as(&self, other: &CastSpots) -> bool {
        let alike = |(a, b): (&NodeGrid<_, _>, &NodeGrid<_, _>)| a.iter().eq(b.iter());
        let grids = self.0.iter().zip(&other.0);
        self.0.len() == other.0.len() && grids.map(|((_, a), (_, b))| (a, b)).all(alike)
    }

    /// Those that show to an eye over `eye` through `lens`, wherever it looks, each with how far off
    /// it does, in the order the picture lists them.
    fn shown(&self, eye: Pos<Meters>, lens: Lens) -> Vec<(u32, f64)> {
        let mut shown: Vec<(u32, f64)> = (self.0.iter())
            .flat_map(|(widest, spots)| {
                let reach = lens.shown_within(*widest).0;
                spots.within(Rect::new(eye, Size::zero()).inflate(reach, reach))
            })
            .map(|(module, ground, extent)| (*module, *ground, lens.shown_within(extent.0).0))
            .filter(|(_, ground, reach)| away(*ground, eye) <= *reach)
            .map(|(module, _, reach)| (module, reach))
            .collect();
        shown.sort_unstable_by_key(|(module, _)| *module);
        shown
    }
}

/// Everyone who stands in the view of `frame` by itself and is in sight, and every model that does.
pub(super) fn standing_in(
    editor: &mut Editor,
    view_key: &str,
    frame: &AreaFrame,
) -> (Arc<[StandingActor]>, Arc<[Ghost]>) {
    let generation = content_generation(editor);
    let sky = shown_sky(editor, frame);
    let told_for = ToldFor {
        made: frame.made,
        generation,
        sky: sky.sky(),
        view: *frame.canvas.view(),
        origin: frame.canvas.origin(),
    };
    let work = editor.work.clone();
    let cast = &mut editor.views.area.view_mut(view_key).cast;
    let placed = cast.previews.take_in();
    if placed || cast.told_for.as_ref() != Some(&told_for) {
        cast.tell(&work, frame, &sky, told_for);
    }
    (cast.shown.clone(), cast.stood.clone())
}

/// Who would live on the ground in hand, or lives on ground the game has yet to load with, where
/// the preview of `stocked` stands them once it is loaded: the creatures, and what is harvested.
pub(super) fn stocked_in_hand(
    editor: &mut Editor,
    view_key: &str,
    frame: &AreaFrame,
    stocked: &[Stocked],
) -> (Vec<StandingActor>, Vec<Ghost>) {
    let (mut living, mut growing) = (Vec::new(), Vec::new());
    let generation = content_generation(editor);
    let sky = shown_sky(editor, frame);
    let work = editor.work.clone();
    let previews = &mut editor.views.area.view_mut(view_key).cast_in_hand;
    previews.take_in();
    previews.kept.retain(|nth, _| *nth < stocked.len());
    let unplaced = stocked.iter().enumerate().filter_map(|(nth, stocked)| {
        let holds = held_by(&sky, stocked);
        let stands = previews.stands(&nth, generation, stocked, holds.as_ref());
        (!stands).then(|| (nth, stocked.clone(), holds))
    });
    let unplaced: Vec<_> = unplaced.collect();
    if !unplaced.is_empty() {
        let on = (frame.picture.area.clone(), sky);
        previews.place(&work, on, generation, move || unplaced);
    }
    for nth in 0..stocked.len() {
        let places = previews.kept.get(&nth).map(|kept| &kept.places[..]);
        for place in places.unwrap_or_default().iter().take(draw::MOST_GHOSTS) {
            match stand_previewed(frame, place) {
                CastMade::Rig(standing) => living.push(standing.actor),
                CastMade::Model(ghost) => growing.push(ghost),
                CastMade::Nothing => {}
            }
        }
    }
    (living, growing)
}

/// The creature `npc` as it stands at `at` with nothing to do.
pub(super) fn standing(
    frame: &AreaFrame,
    npc: NpcId,
    stands: StoreyPos,
    facing: Degrees,
    pose: Pose,
) -> Standing {
    let at = stands.pos;
    let (content, area) = (&frame.content, frame.area());
    let def = npc.get(content);
    let look = def.appearance(content);
    let model = ActorModel::get(content, look.body);
    let ground = area.at_hand().height_at(at, stands.storey);
    let Hitbox(body) = look.hitbox(content);
    let hands = held::listed(content, model.hands().len(), &def.held).hands;
    let stance = stance::of_hands(content, &hands);
    let clip = StageClip::played(
        model.rig(),
        model.standing_clip(stance, &Motion::Action(Action::Idle), pose),
    );
    let props = super::super::stage::props(content, model, model.hands(), &hands);
    let dressed = (&look, &BTreeMap::new());
    let actor =
        super::super::stage::standing(content, dressed, Some(clip), None, Vec::new(), props);
    Standing {
        middle: DVec3::new(at.x, ground.0 + body.height.0 / 2.0, at.y),
        extent: Meters(body.height.0.max(body.radius.0 * 2.0)),
        actor: StandingActor {
            place: WorldPlace {
                at,
                foot: ground + model.hovers(),
                rotation: facing_rotation(facing.radians()),
                ..actor.place
            },
            ..actor
        },
    }
}

/// A rig of the cast, with the middle of its body and how far across it is.
#[derive(Clone)]
pub(super) struct Standing {
    pub actor: StandingActor,
    middle: DVec3,
    extent: Meters,
}

/// Who stands in a view, kept until the view, the picture, the content or the sky is another. A rig
/// is made once the eye comes near enough for its body to show, so the cast costs what the view takes
/// in however many the area holds, and the list handed on stays the same while the same rigs are in
/// sight.
#[derive(Default)]
pub(super) struct Cast {
    told_for: Option<ToldFor>,
    /// Who stands near enough the eye to be told.
    near: Vec<Near>,
    /// What each of those stood as, since the picture was made.
    made: HashMap<Near, CastMade>,
    previews: Previews<Arc<str>>,
    everyone: Vec<Standing>,
    stood: Arc<[Ghost]>,
    in_sight: Vec<usize>,
    shown: Arc<[StandingActor]>,
}

#[derive(Clone, PartialEq)]
struct ToldFor {
    made: u64,
    generation: u64,
    sky: Sky,
    view: View,
    origin: RenderOrigin,
}

/// One who stands near the eye, by the place among the picture's modules of what stands it.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
struct Near {
    module: u32,
    stands: Stands,
}

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum Stands {
    Itself,
    /// The sign of one that is away.
    Sign(PropId),
    /// The preview's place, by which of its placings it was stood by.
    Preview {
        place: usize,
        placing: u64,
    },
}

/// What one of the cast stands as: a rig, a model, or nothing where what it names doesn't load.
enum CastMade {
    Rig(Box<Standing>),
    Model(Ghost),
    Nothing,
}

impl Cast {
    /// Takes in who stands round the eye of `told_for` and who of them is in sight.
    fn tell(&mut self, work: &Work, frame: &AreaFrame, sky: &ShownSky, told_for: ToldFor) {
        let (view, origin) = (told_for.view, told_for.origin);
        let near = self.near(work, frame, sky, &told_for);
        let same = (self.told_for.as_ref()).is_some_and(|last| {
            (last.made, last.generation) == (told_for.made, told_for.generation)
        });
        if !same {
            self.made.clear();
        }
        self.told_for = Some(told_for);
        let stood_anew = !same || near != self.near;
        if stood_anew {
            self.near = near;
            self.stand(frame);
        }
        let seen = |(_, standing): &(usize, &Standing)| {
            in_sight(&view, origin.render_point(standing.middle), standing.extent)
        };
        let seen = self.everyone.iter().enumerate().filter(seen);
        let in_sight: Vec<usize> = seen.map(|(index, _)| index).collect();
        if stood_anew || in_sight != self.in_sight {
            let shown = in_sight.iter();
            let shown = shown.map(|&index| self.everyone[index].actor.clone());
            self.shown = shown.collect();
            self.in_sight = in_sight;
        }
    }

    fn near(
        &mut self,
        work: &Work,
        frame: &AreaFrame,
        sky: &ShownSky,
        told_for: &ToldFor,
    ) -> Vec<Near> {
        let picture = &frame.picture;
        let eye = told_for.origin.ground_pos(told_for.view.eye());
        let mut near = Vec::new();
        let (mut stocking, mut unplaced) = (HashSet::new(), Vec::new());
        for (module, reach) in frame.map.cast.shown(eye, told_for.view.lens()) {
            let placed = &picture.placed[module as usize];
            let Some(stocked) = picture.area.stocked(module) else {
                let stands = match sky.standing(&frame.reader, &placed.module) {
                    Some(following) if following.away => following.sign.map(Stands::Sign),
                    _ => Some(Stands::Itself),
                };
                near.extend(stands.map(|stands| Near { module, stands }));
                continue;
            };
            let pointer = &*placed.origin;
            let now = frame.since_pictured(pointer);
            if now.is_some_and(|now| frame.flags.hidden(&now)) {
                continue;
            }
            stocking.insert(pointer);
            let holds = held_by(sky, stocked);
            let generation = told_for.generation;
            if !(self.previews).stands(pointer, generation, stocked, holds.as_ref()) {
                unplaced.push((module, holds));
            }
            let Some(kept) = self.previews.kept.get(pointer) else {
                continue;
            };
            let places = kept.places.iter().enumerate();
            let places = places.filter(|(_, place)| place.at.distance_to(eye) <= reach);
            near.extend(places.map(|(place, _)| Near {
                module,
                stands: Stands::Preview {
                    place,
                    placing: kept.placing,
                },
            }));
        }
        (self.previews.kept).retain(|pointer, _| stocking.contains(&**pointer));
        if !unplaced.is_empty() {
            let of = picture.clone();
            let unplaced = move || {
                let stocked = unplaced.into_iter().filter_map(|(module, holds)| {
                    let origin = of.placed[module as usize].origin.clone();
                    Some((origin, of.area.stocked(module)?.clone(), holds))
                });
                stocked.collect()
            };
            let on = (picture.area.clone(), sky.clone());
            (self.previews).place(work, on, told_for.generation, unplaced);
        }
        near
    }

    /// Has everyone near stand, those that stood before as they did.
    fn stand(&mut self, frame: &AreaFrame) {
        let (mut everyone, mut stood) = (Vec::new(), Vec::new());
        for &near in &self.near {
            let previews = &self.previews;
            let made = (self.made.entry(near)).or_insert_with(|| stand(near, previews, frame));
            match made {
                CastMade::Rig(standing) => everyone.push((**standing).clone()),
                CastMade::Model(ghost) => stood.push(ghost.clone()),
                CastMade::Nothing => {}
            }
        }
        self.everyone = everyone;
        self.stood = stood.into();
    }
}

/// What the previews of things kept stocked stand and where, by what each is of. Placing them draws
/// from the walk field, too slow for a frame, so all that are due are placed off it at once, the last
/// ones standing until the new ones are in.
pub(super) struct Previews<Of> {
    kept: HashMap<Of, Preview>,
    placings: u64,
    placing: Option<WorkTask<Vec<(Of, Preview)>>>,
}

/// A preview, for the content, the thing stocked and which of its shares hold.
struct Preview {
    generation: u64,
    stocked: Stocked,
    /// Which shares held under the sky, of one that follows it.
    holds: Option<Vec<bool>>,
    places: Arc<[PreviewPlace]>,
    /// The placing that first gave these places.
    placing: u64,
}

impl<Of> Default for Previews<Of> {
    fn default() -> Previews<Of> {
        Previews {
            kept: HashMap::new(),
            placings: 0,
            placing: None,
        }
    }
}

impl<Of: Eq + Hash + Send + 'static> Previews<Of> {
    /// Takes in the previews placed since, saying whether there were any.
    fn take_in(&mut self) -> bool {
        let Some(placed) = self.placing.as_mut().and_then(check_ready) else {
            return false;
        };
        self.placing = None;
        for (of, mut preview) in placed {
            let kept = self.kept.get(&of);
            if let Some(kept) = kept.filter(|kept| kept.places == preview.places) {
                preview.placing = kept.placing;
            }
            self.kept.insert(of, preview);
        }
        true
    }

    /// Whether the preview of `of` is that of `stocked` as it is now.
    fn stands<Q>(
        &self,
        of: &Q,
        generation: u64,
        stocked: &Stocked,
        holds: Option<&Vec<bool>>,
    ) -> bool
    where
        Of: Borrow<Q>,
        Q: Eq + Hash + ?Sized,
    {
        self.kept.get(of).is_some_and(|kept| {
            kept.generation == generation
                && kept.holds.as_ref() == holds
                && kept.stocked == *stocked
        })
    }

    /// Has what `unplaced` gives placed in the area and under the sky of `on`. While others are being
    /// placed it waits for them: whoever asks finds it still due once they are in.
    fn place(
        &mut self,
        work: &Work,
        on: (Arc<Area>, ShownSky),
        generation: u64,
        unplaced: impl FnOnce() -> Vec<(Of, Stocked, Option<Vec<bool>>)> + Send + 'static,
    ) {
        if self.placing.is_some() {
            return;
        }
        self.placings += 1;
        let ((area, sky), placing) = (on, self.placings);
        let place = move |off: &OffFrame| {
            let placed = unplaced().into_iter().map(|(of, stocked, holds)| {
                let on = area.whole(off);
                let places = life::preview_places(on, &stocked, |share| sky.spawns(share));
                let preview = Preview {
                    generation,
                    stocked,
                    holds,
                    places: places.into(),
                    placing,
                };
                (of, preview)
            });
            placed.collect()
        };
        self.placing = Some(work.spawn(&PREVIEWING, off_frame(place)));
    }
}

static PREVIEWING: WorkKind = WorkKind::new("Placing spawns", WorkStep::Refining);

/// Which shares of `stocked` hold under `sky`, where any follows it.
fn held_by(sky: &ShownSky, stocked: &Stocked) -> Option<Vec<bool>> {
    let follows = (stocked.spawner.waves()).any(Population::follows_sky);
    follows.then(|| (stocked.spawner.shares().map(|share| sky.spawns(share))).collect())
}

fn content_generation(editor: &Editor) -> u64 {
    (editor.project.as_ref()).map_or(0, |project| project.content_generation)
}

/// What `near` stands as: nothing where the content has lost what it names.
fn stand(near: Near, previews: &Previews<Arc<str>>, frame: &AreaFrame) -> CastMade {
    let area = frame.area();
    let placed = &frame.picture.placed[near.module as usize];
    let model = |prop, at, yaw, scale, rise| {
        let placed = PropPlacement {
            prop,
            at,
            yaw,
            scale,
            rise,
        };
        let ground = (area.heights.at_hand(), area.liquid.at_hand());
        CastMade::Model(Ghost {
            prop,
            place: (area.snap_surfaces().for_props_of(&frame.content)).stand(ground, &placed),
        })
    };
    let made = match (near.stands, &placed.module) {
        (Stands::Preview { place, .. }, _) => (previews.kept.get(&placed.origin))
            .and_then(|kept| kept.places.get(place))
            .map(|place| stand_previewed(frame, place)),
        (Stands::Sign(sign), LaidModule::Resident(resident)) => {
            let yaw = absence::sign_yaw(resident.facing);
            Some(model(sign, resident.at, yaw, 1.0, Meters::default()))
        }
        (Stands::Itself, LaidModule::Resident(resident)) => {
            let (facing, pose) = (resident.facing, resident.pose);
            now(frame, resident.npc).map(|npc| {
                let rig = standing(frame, npc, resident.stands(), facing, pose);
                CastMade::Rig(Box::new(rig))
            })
        }
        (Stands::Itself, LaidModule::Object(object)) => {
            let look = object.look.and_then(|look| now(frame, look));
            let at = object.shape.center();
            look.map(|look| model(look, at, object.yaw, object.scale, object.rise))
        }
        _ => None,
    };
    made.unwrap_or(CastMade::Nothing)
}

/// What stands at `place` of a preview.
fn stand_previewed(frame: &AreaFrame, place: &PreviewPlace) -> CastMade {
    let at = place.at;
    match place.what {
        Spawns::Npc { npc } => {
            let known = now(frame, npc);
            let facing = Degrees(((at.x * 37.0 + at.y * 91.0) % 360.0).abs() as f32);
            known.map_or(CastMade::Nothing, |npc| {
                let stands = StoreyPos::new(at, Storey::GROUND);
                CastMade::Rig(Box::new(standing(frame, npc, stands, facing, Pose::Idle)))
            })
        }
        Spawns::Resource { resource } => {
            let foot = frame.canvas.ground().height_at(at);
            let place = WorldPlace::at(at, foot);
            now(frame, resource).map_or(CastMade::Nothing, |prop| {
                CastMade::Model(Ghost { prop, place })
            })
        }
    }
}

/// How far `at` lies from `ground`, nothing inside it.
fn away(ground: Rect<Meters>, at: Pos<Meters>) -> f64 {
    let (least, most) = (ground.min(), ground.max());
    let outside = |at: f64, least: f64, most: f64| (least - at).max(at - most).max(0.0);
    outside(at.x, least.x, most.x).hypot(outside(at.y, least.y, most.y))
}

/// Whether a body `extent` across with its middle at `middle` shows in `view`, from as far off as
/// anything else of the scene that size is drawn.
fn in_sight(view: &View, middle: Vec3, extent: Meters) -> bool {
    let away = Meters(f64::from(middle.distance(view.eye())));
    let reach = extent.0 as f32 * view.pixels_per_meter(away) / 2.0;
    let viewport = view.viewport();
    away.0 <= view.lens().shown_within(extent).0
        && view.project(middle).is_some_and(|window| {
            (-reach..=viewport.x + reach).contains(&window.x)
                && (-reach..=viewport.y + reach).contains(&window.y)
        })
}

/// What the content the frame is of knows `id` of its picture as.
fn now<Row: ContentFile>(frame: &AreaFrame, id: ContentId<Row>) -> Option<ContentId<Row>> {
    frame.content.by_path::<Row>(frame.reader.path_of(id)?)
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
