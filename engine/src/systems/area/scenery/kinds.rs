//! How each kind of prop the views ask about is seen from above ([`KindSeenFromAbove`]): as the
//! derived store keeps it, or, where the store keeps nothing of a kind, worked out from its model.
//! A few kinds are worked out at a time, each one's model loaded, dressed and baked once, what
//! comes of it kept, and the model let go: nothing that only needs to know how a kind looks holds
//! a model.

use std::collections::VecDeque;
use std::sync::Arc;

use bevy::gltf::Gltf;
use bevy::platform::collections::{HashMap, HashSet};
use bevy::prelude::*;
use bevy::tasks::futures::check_ready;

use super::{instances, props};
use crate::core::assets;
use crate::core::content::Content;
use crate::core::content::load::FileHashes;
use crate::core::derived::DerivedKey;
use crate::core::render::world::gpu::arena::PropModels;
use crate::core::render::world::gpu::impostor::{ImpostorStore, PlanAsked};
use crate::core::render::world::gpu::kind::KindSeenFromAbove;
use crate::core::work::{Work, WorkKind, WorkStep, WorkTask};
use crate::systems::area::prop::PropId;
use crate::systems::build;

/// What props look like from above, read back from an earlier run.
pub static READING: WorkKind = WorkKind::new("Reading prop kinds", WorkStep::Loading);
/// What props look like from above, kept for the next run.
pub static KEEPING: WorkKind = WorkKind::new("Keeping prop kinds", WorkStep::Refining);

/// The kinds of prop asked about: those known, the most recently asked about of them kept, and
/// those on their way, read from the derived store or worked out from their models.
#[derive(Resource, Default)]
pub struct PropKinds {
    known: HashMap<DerivedKey, Known>,
    coming: HashSet<DerivedKey>,
    reading: Vec<(Asked, WorkTask<Option<KindSeenFromAbove>>)>,
    waiting: VecDeque<Asked>,
    working: Vec<(Asked, Handle<Gltf>)>,
    /// Counts the asks, which tells what was asked about longest ago.
    asks: u64,
}

/// How far what is known of a kind has come.
pub enum PropKindAsked {
    Coming,
    Seen(Arc<KindSeenFromAbove>),
    /// Nothing sees it from above: its model doesn't load, its atlas can't be baked, or its world
    /// bakes nothing.
    Unseen,
}

struct Known {
    seen: Option<Arc<KindSeenFromAbove>>,
    asked: u64,
}

/// A kind asked about: the key it is kept under, and the prop it is worked out from.
struct Asked {
    key: DerivedKey,
    content: Content,
    prop: PropId,
}

impl PropKinds {
    /// The key under which how `prop` of `content` is seen from above is kept: a hash of its
    /// model, how far its shaders draw past it and how its materials are drawn, all that its
    /// atlas is baked from.
    pub fn key(content: &Content, prop: PropId) -> DerivedKey {
        let def = prop.get(content);
        let hashes = content.built::<FileHashes>();
        let model = def
            .model_file()
            .and_then(|file| hashes.0.get(file))
            .map_or("", |hash| hash.hash.as_str());
        let overhang = props::overhang(content, def).0.to_le_bytes();
        let looks: Vec<(&[u8], [u8; blake3::OUT_LEN])> = def
            .materials
            .iter()
            .map(|(name, material)| {
                let look = instances::look_bake_key(content, material.get(content));
                (
                    name.as_bytes(),
                    look.map_or([0; blake3::OUT_LEN], |look| look.hashed()),
                )
            })
            .collect();
        DerivedKey::of(
            KIND,
            [model.as_bytes(), overhang.as_slice()].into_iter().chain(
                looks
                    .iter()
                    .flat_map(|(name, look)| [*name, look.as_slice()]),
            ),
        )
    }

    /// How the kind kept under `key`, `prop` of `content`, is seen from above. Asking about a
    /// kind not known sets it on its way: read from the derived store off the frame, or worked
    /// out from its model in its turn.
    pub fn ask(
        &mut self,
        work: &Work,
        (key, content, prop): (&DerivedKey, &Content, PropId),
    ) -> PropKindAsked {
        self.asks += 1;
        if let Some(known) = self.known.get_mut(key) {
            known.asked = self.asks;
            return match &known.seen {
                Some(seen) => PropKindAsked::Seen(seen.clone()),
                None => PropKindAsked::Unseen,
            };
        }
        if self.coming.insert(key.clone()) {
            let read = key.clone();
            let task = work.spawn_io(&READING, async move { KindSeenFromAbove::kept(&read) });
            let asked = Asked {
                key: key.clone(),
                content: content.clone(),
                prop,
            };
            self.reading.push((asked, task));
        }
        PropKindAsked::Coming
    }

    /// Moves every kind on its way along: those read taken in, those the store doesn't keep set
    /// being worked out, [`WORKED_AT_ONCE`] at a time, and those worked out kept.
    fn advance(&mut self, world: &mut World) {
        for (asked, mut task) in std::mem::take(&mut self.reading) {
            match check_ready(&mut task) {
                None => self.reading.push((asked, task)),
                Some(Some(seen)) => self.learn(asked.key, Some(Arc::new(seen))),
                Some(None) => self.waiting.push_back(asked),
            }
        }
        let bakes = world.contains_resource::<ImpostorStore>();
        while self.working.len() < WORKED_AT_ONCE
            && let Some(asked) = self.waiting.pop_front()
        {
            let def = asked.prop.get(&asked.content);
            let Some(file) = def.model_file().filter(|_| bakes) else {
                self.learn(asked.key, None);
                continue;
            };
            let model = assets::model(
                world.resource::<crate::core::work::Work>(),
                world.resource::<AssetServer>(),
                file.to_owned(),
            );
            if let Some(mut models) = world.get_resource_mut::<PropModels>() {
                models.want(
                    &model,
                    build::cut_ever(&asked.content, asked.prop),
                    instances::leaf_of(def),
                );
            }
            self.working.push((asked, model));
        }
        for (asked, model) in std::mem::take(&mut self.working) {
            match worked_out(world, &asked, &model) {
                None => self.working.push((asked, model)),
                Some(seen) => {
                    if let Some(seen) = seen.clone() {
                        let key = asked.key.clone();
                        (world.resource::<Work>())
                            .spawn_io(&KEEPING, async move { seen.keep(&key) })
                            .detach();
                    }
                    self.learn(asked.key, seen);
                }
            }
        }
    }

    /// Takes in how the kind kept under `key` is seen from above: nothing for one that never is.
    pub fn learn(&mut self, key: DerivedKey, seen: Option<Arc<KindSeenFromAbove>>) {
        self.coming.remove(&key);
        let asked = self.asks;
        self.known.insert(key, Known { seen, asked });
        if self.known.len() > MOST_KNOWN
            && let Some(oldest) = self
                .known
                .iter()
                .min_by_key(|(_, known)| known.asked)
                .map(|(key, _)| key.clone())
        {
            self.known.remove(&oldest);
        }
    }
}

/// Moves the kinds asked about along, while any is on its way.
pub(super) fn work_out_kinds(world: &mut World) {
    if world.resource::<PropKinds>().coming.is_empty() {
        return;
    }
    world.resource_scope(|world, mut kinds: Mut<PropKinds>| kinds.advance(world));
}

/// How the kind `asked` about is seen from above, once its `model` has been baked: none while
/// it is on its way, and nothing seen for a model that doesn't load, or of an atlas that didn't
/// come out of its bake.
fn worked_out(
    world: &mut World,
    asked: &Asked,
    model: &Handle<Gltf>,
) -> Option<Option<Arc<KindSeenFromAbove>>> {
    let failed = world
        .resource::<AssetServer>()
        .get_load_state(model.id())
        .is_some_and(|state| state.is_failed());
    if failed {
        return Some(None);
    }
    let atlas = instances::impostor_of(world, &asked.content, asked.prop, model)?;
    let store = world.resource::<ImpostorStore>();
    match store.plan_from_above(atlas) {
        PlanAsked::Coming => None,
        PlanAsked::Missing => Some(None),
        PlanAsked::Come(plan) => {
            let look = store.look_from_above(atlas)?;
            Some(Some(Arc::new(KindSeenFromAbove { look, plan, atlas })))
        }
    }
}

/// What the derived store keeps how a kind is seen from above as.
const KIND: &str = "prop kind seen from above";

/// How many kinds are worked out from their models at once: each holds its model and a layer of
/// the atlas while it is, so what working them out costs stays the same however many kinds an
/// area holds.
const WORKED_AT_ONCE: usize = 8;

/// How many kinds are kept known at the most, those asked about longest ago let go first: a
/// kind let go is read from the derived store again when it is next asked about.
const MOST_KNOWN: usize = 1024;
