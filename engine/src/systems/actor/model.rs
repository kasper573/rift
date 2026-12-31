//! The bodies of a game as it plays them: each put together from its file, with the joints it
//! moves on, what it plays for each thing it does in each stance, how it is dressed and what it is
//! hit in.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::sync::Arc;

use bevy::math::Quat;

use super::appearance::{BodyLook, BodySize};
use super::body::{
    self, BodyDef, BodyId, CarriedArm, Doing, FeetGait, MAX_PIECE_BYTES, OneOrMore, PieceTexture,
    Play, Plays, WardrobeGroup, WardrobePiece,
};
use super::pieces::{PieceId, Pieces};
use super::playing::Motion;
use super::rigging::{self, BodyRig, RigFiles};
use super::skeleton::{
    self, BodyEasing, BodyRegion, Clasp, ClipCell, ClipJoin, ClipName, Colours, Cue, Hand,
    KeptClip, KeptTo, Layer, PlayName, Rung, TintName,
};
use super::stance::{StanceId, StanceRow};
use super::{Action, Pose};
use crate::core::content::gltf::{self, GltfInfo, NodeTree};
use crate::core::content::media::GltfInfos;
use crate::core::content::{
    BuiltOfRows, Content, ContentProblem, FileHashes, FileSize, Loading, RowCheck, pieces_of,
};
use crate::core::geometry::Capsule;
use crate::core::render::world::body::{Figure, Skin};
use crate::core::render::world::paint::{Paint, PaintLayer};
use crate::core::units::{Meters, MetersPerSec, Millis, PlaybackRate, Seconds};
use crate::core::vfx::{PlayedVfx, SiteKind, check_play};

// A character is downloaded by every client that sees it, and drawn many times a frame.
pub const MAX_CHARACTER_TRIANGLES: usize = 8000;

// A mask of a body's graph has 64 bits, one of them for the joints no clip is kept to.
const MAX_SPLITS: usize = 63;

/// The effects bodies play.
pub fn plays(content: &Content) -> Vec<PlayedVfx> {
    let bodies = content.table::<BodyDef>().iter();
    let plays = bodies.flat_map(|(id, body)| {
        let by = id.path(content);
        let plays = body.effects.iter();
        plays.map(move |play| PlayedVfx::by(by, play.effect, &[SiteKind::Object]))
    });
    plays.collect()
}

/// Refuses an effect of a body that is given what it doesn't declare.
pub fn check_vfx(loading: &mut Loading) {
    let content = loading.content();
    for (id, body) in loading.rows::<BodyDef>(&content) {
        let mut check = RowCheck::default();
        for (index, play) in body.effects.iter().enumerate() {
            check_play(&content, play, &format!("/effects/{index}"), &mut check);
        }
        loading.row_errors(id, check);
    }
}

pub struct Models(Vec<Option<Arc<ActorModel>>>);

impl BuiltOfRows for Models {
    fn pieces(&self, content: &Content) -> BTreeMap<String, String> {
        let pieces = content.built::<Pieces>();
        let bodies = content.table::<BodyDef>().ids();
        let models = bodies.map(|id| (id, self.0.get(id.index()).and_then(Option::as_ref)));
        pieces_of(models.map(|(id, model)| (id, model.map(|model| model.told(pieces)))))
    }
}

impl BuiltOfRows for Declared {
    fn pieces(&self, _: &Content) -> BTreeMap<String, String> {
        pieces_of(&self.0)
    }
}

/// Every name some body plays something under, besides those only the engine asks for: what a move
/// or a gesture may be asked for by. With each, a clip some body plays for it that lands no hit.
pub struct Declared(BTreeMap<PlayName, Option<ClipName>>);

impl Declared {
    fn of<'b>(bodies: impl IntoIterator<Item = &'b BodyDef>) -> Declared {
        let mut declared: BTreeMap<PlayName, Option<ClipName>> = BTreeMap::new();
        for body in bodies {
            for (_, name, play) in body.every_play() {
                if is_engines(name) {
                    continue;
                }
                let lands = |clip: &&ClipName| {
                    let marks = body.marks.get(*clip);
                    marks.is_some_and(|marks| marks.hit.is_some())
                };
                let missed = play.clips().iter().find(|clip| !lands(clip));
                let known = declared.entry(name.clone()).or_default();
                *known = known.take().or(missed.cloned());
            }
        }
        Declared(declared)
    }

    /// Each name some body of `content` plays something under, with a clip some body plays for it that
    /// lands no hit.
    pub(super) fn told(content: &Content) -> BTreeMap<String, Option<ClipName>> {
        let declared = Declared::of(content.table::<BodyDef>().rows());
        let told = declared.0.into_iter();
        told.map(|(name, missed)| (name.0, missed)).collect()
    }

    pub fn names(&self) -> impl Iterator<Item = &PlayName> {
        self.0.keys()
    }

    /// Why nothing can ask for `name` to be played: no body plays it, or only the engine asks for
    /// it.
    pub fn problem(content: &Content, name: &PlayName) -> Option<ContentProblem> {
        if is_engines(name) {
            return Some(ContentProblem::new(
                "played by the engine",
                format!("{name} is played by the engine"),
                "a move, a gesture or a resting play",
            ));
        }
        let declared = content.built::<Declared>();
        (!declared.0.contains_key(name)).then(|| {
            let mut problem = rigging::unknown("play", name.as_str(), declared.names());
            problem.rule = "undeclared play";
            problem.found = format!("no body plays {name}");
            problem.expected = "a move or a gesture some body plays".to_owned();
            problem
        })
    }

    /// Why nothing can wait for `name` to land: a clip some body plays for it has no hit.
    pub fn never_lands(content: &Content, name: &PlayName) -> Option<ContentProblem> {
        let clip = content.built::<Declared>().0.get(name)?.as_ref()?;
        Some(ContentProblem::new(
            "no hit",
            format!("{clip} has no hit to wait for"),
            "a move whose every clip marks when its blow lands",
        ))
    }
}

fn is_engines(name: &PlayName) -> bool {
    let name = name.as_str();
    body::ENGINE_PLAYS.contains(&name) && !body::RESTING_PLAYS.contains(&name)
}

/// Builds every body, where any is to be worked out: those based on another on the rig they share
/// with it.
pub fn build_all(loading: &mut Loading) {
    if !loading.any_differ::<BodyDef>() {
        loading.keep_built::<Declared>();
        loading.keep_built::<Pieces>();
        loading.keep_built::<Models>();
        return;
    }
    let content = loading.content();
    let infos = &content.built::<GltfInfos>().0;
    let hashes = content.built::<FileHashes>();
    let table = content.table::<BodyDef>();
    let rows = loading.standing::<BodyDef>(&content);
    let loaded: BTreeSet<BodyId> = rows.iter().map(|(id, _)| *id).collect();
    let base_of = |id: BodyId| table.based_on(id).map(|base| (base, base.get(&content)));
    let pieces = Pieces::of_bodies(
        &content,
        rows.iter()
            .map(|&(id, def)| (id, def, base_of(id).map(|(_, base)| base))),
    );
    let mut families: Vec<Family> = Vec::new();
    let mut refused: BTreeMap<BodyId, RowCheck> = BTreeMap::new();
    let (bases, variants): (Vec<_>, Vec<_>) =
        rows.iter().partition(|(id, _)| base_of(*id).is_none());
    for (id, def) in bases.into_iter().chain(variants) {
        let mut check = RowCheck::default();
        let base = base_of(id);
        // What a body is based on was refused at its own file already.
        let based =
            base.is_none_or(|(base, _)| loaded.contains(&base) && !refused.contains_key(&base));
        let family = families.iter().position(|family| family.files.serve(def));
        let family = family.or_else(|| {
            let files = RigFiles::read(def, infos, &mut check)?;
            families.push(Family {
                files,
                bodies: Vec::new(),
            });
            Some(families.len() - 1)
        });
        let Some(family) = family.filter(|_| based) else {
            refused.insert(id, check);
            continue;
        };
        let files = &mut families[family].files;
        let base = base.map(|(_, base)| base);
        if check.is_empty() {
            rigging::check_joints(def, files.tree(), &mut check);
            rigging::check_clips(def, base, files, &mut check);
            check_drawn(
                def,
                base,
                id.path(&content),
                files.tree(),
                infos,
                hashes,
                &mut check,
            );
        }
        if check.is_empty() {
            let moves = Moves::of(&content, def, files);
            moves.check(def, &mut check);
            if files.splits() > MAX_SPLITS {
                check.error(
                    "/plays",
                    "too many parts",
                    format!(
                        "what it plays is kept to parts that cut the body into {} sets of joints",
                        files.splits()
                    ),
                    format!("at most {MAX_SPLITS}"),
                );
            }
            families[family].bodies.push((id, moves));
        }
        if !check.is_empty() {
            refused.insert(id, check);
        }
    }
    let mut models: Vec<Option<Arc<ActorModel>>> = table.by_id(|_| None);
    for Family { files, bodies } in families {
        let rig = files.build();
        for (id, moves) in bodies {
            if refused.contains_key(&id) {
                continue;
            }
            let model = ActorModel::new(&content, id, &pieces, rig.clone(), moves, infos);
            models[id.index()] = Some(Arc::new(model));
        }
    }
    let followed = loading.followed();
    if let Some(was) = followed
        && let (Some(stood), Some(numbered_by)) =
            (was.try_built::<Models>(), was.try_built::<Pieces>())
    {
        for id in refused.keys() {
            let stood = stood.0.get(id.index()).and_then(Option::as_ref);
            let numbered = stood.map(|model| Arc::new(model.renumbered(numbered_by, &pieces)));
            models[id.index()] = numbered;
        }
    }
    for (id, check) in refused {
        loading.row_errors(id, check);
        loading.fail(id);
    }
    loading.built(Declared::of(rows.iter().map(|(_, def)| *def)));
    loading.built(pieces);
    loading.built(Models(models));
}

/// The bodies that move on one rig, and what each of them does on it.
struct Family<'i> {
    files: RigFiles<'i>,
    bodies: Vec<(BodyId, Moves)>,
}

type Cells = BTreeMap<PlayName, ClipCell>;

/// The joints a body holds still, each by its place in the rig with the turn it is held at.
pub type HeldJoints = Vec<(usize, Quat)>;

/// Everything a body does with its joints, worked out from its file and the files of its rig.
#[derive(Clone)]
struct Moves {
    always: Cells,
    stances: HashMap<StanceId, Cells>,
    hands: Vec<Hand>,
    clasps: Vec<HeldJoints>,
    straps: Vec<HeldJoints>,
    layers: Vec<Layer>,
    carries: Vec<HeldJoints>,
}

impl Moves {
    fn of(content: &Content, def: &BodyDef, files: &mut RigFiles) -> Moves {
        let named = def.clips().into_iter().map(|(_, clip)| clip);
        for clip in named.chain(def.marks.keys()) {
            files.play(clip);
        }
        let mut cells = |plays: &Plays| -> Cells {
            let plays = plays.0.iter();
            plays
                .map(|(name, play)| (name.clone(), cell(play, files)))
                .collect()
        };
        let mut always = cells(&def.plays);
        let own: HashMap<StanceId, Cells> = def
            .stances
            .iter()
            .map(|(&stance, plays)| (stance, cells(plays)))
            .collect();
        if let Some(walk) = always.get(&PlayName::new(body::WALK)).cloned() {
            always.entry(PlayName::new(body::RUN)).or_insert(walk);
        }
        let hands: Vec<Hand> = def.hands.iter().map(|hand| built_hand(def, hand)).collect();
        let tree = files.tree();
        let clasps = hands.iter().map(|hand| {
            hand.clasp.as_ref().map_or_else(Vec::new, |clasp| {
                let fingers: BTreeSet<usize> = files.under(&clasp.fingers).collect();
                files.opening(&clasp.clip, |joint| fingers.contains(&joint))
            })
        });
        let straps = hands.iter().map(|hand| {
            hand.strap.as_ref().map_or_else(Vec::new, |strap| {
                let held = tree.named(hand.joint.as_str());
                files.opening(strap, |joint| Some(joint) == held)
            })
        });
        let layers = layers(content, def);
        let carries = layers.iter().map(|layer| match layer {
            Layer::Carry { from, clip, .. } => {
                let arm: BTreeSet<usize> = files.under(std::slice::from_ref(from)).collect();
                files.opening(clip, |joint| arm.contains(&joint))
            }
            _ => Vec::new(),
        });
        Moves {
            stances: made(content, own),
            clasps: clasps.collect(),
            straps: straps.collect(),
            carries: carries.collect(),
            always,
            layers,
            hands,
        }
    }

    /// Every pose something is held in turns a joint it holds.
    fn check(&self, def: &BodyDef, cx: &mut RowCheck) {
        for (index, hand) in self.hands.iter().enumerate() {
            if let Some(strap) = hand
                .strap
                .as_ref()
                .filter(|_| self.straps[index].is_empty())
            {
                cx.error(
                    format!("/hands/{index}/strap/as"),
                    "strap holds no joints",
                    format!("{strap} turns no joint of this arm"),
                    "a clip that turns the hand",
                );
            }
            if let Some(clasp) = &hand.clasp
                && !clasp.fingers.is_empty()
                && self.clasps[index].is_empty()
            {
                cx.error(
                    format!("/hands/{index}/clasp/as"),
                    "clasp turns no fingers",
                    format!("{} turns none of these fingers", clasp.clip),
                    "a clip that turns the fingers",
                );
            }
        }
        for (layer, carried) in self.layers.iter().zip(&self.carries) {
            let Layer::Carry { from, clip, .. } = layer else {
                continue;
            };
            let arms = def.carries.iter();
            let arm = arms
                .zip(0..)
                .find(|(arm, _)| arm.from == *from && arm.r#as == *clip);
            if let Some((_, index)) = arm.filter(|_| carried.is_empty()) {
                cx.error(
                    format!("/carries/{index}/as"),
                    "carry holds no joints",
                    format!("{clip} turns none of the joints under {from}"),
                    "a clip that turns the arm",
                );
            }
        }
    }
}

/// What a play plays, each clip kept to the part of the body the play says.
fn cell(play: &Play, files: &mut RigFiles) -> ClipCell {
    let Some(turns) = play.turns() else {
        return once(play.clips(), None);
    };
    let only = turns.only.as_ref().map_or(&[][..], OneOrMore::all);
    let whole = files.keep(only);
    let clips = turns.clips.iter().map(|clip| KeptClip {
        clip: clip.clone(),
        only: match turns.clips_only.get(clip) {
            Some(own) => files.keep(own),
            None => whole,
        },
    });
    let way = |way: &Option<OneOrMore<ClipName>>| {
        way.as_ref().map(|way| Box::new(once(way.all(), whole)))
    };
    ClipCell {
        clips: clips.collect(),
        in_turn: turns.in_turn,
        times: turns.times,
        joins: turns
            .joins
            .iter()
            .map(|join| ClipJoin {
                from: join.from.clone(),
                to: join.to.clone(),
                clip: join.clip.clone(),
            })
            .collect(),
        begins: way(&turns.begins),
        ends: way(&turns.ends),
    }
}

/// Any one of `clips`, each time it is played.
fn once(clips: &[ClipName], only: Option<KeptTo>) -> ClipCell {
    let kept = clips.iter().map(|clip| KeptClip {
        clip: clip.clone(),
        only,
    });
    ClipCell {
        clips: kept.collect(),
        in_turn: false,
        times: Default::default(),
        joins: Vec::new(),
        begins: None,
        ends: None,
    }
}

/// What a body plays in each stance, given what its file says of each: one made of two plays what
/// it says itself, then what it says for the first of them, then for the second.
fn made(content: &Content, own: HashMap<StanceId, Cells>) -> HashMap<StanceId, Cells> {
    let mut stances = own.clone();
    for (id, row) in content.table::<StanceRow>().iter() {
        let Some(parts) = row.pairs().first() else {
            continue;
        };
        let mut cells = own.get(&id).cloned().unwrap_or_default();
        for (name, cell) in parts.iter().filter_map(|part| own.get(part)).flatten() {
            cells.entry(name.clone()).or_insert_with(|| cell.clone());
        }
        if !cells.is_empty() {
            stances.insert(id, cells);
        }
    }
    stances
}

fn built_hand(def: &BodyDef, hand: &body::BodyHand) -> Hand {
    Hand {
        name: hand.name.to_string(),
        joint: hand.at.joint.clone(),
        offset: hand.at.offset,
        turn: hand.at.turn,
        mirrored: hand.mirrored,
        strap: hand.strap.as_ref().map(|strap| strap.r#as.clone()),
        clasp: hand.clasp.as_ref().map(|clasp| Clasp {
            clip: clasp.r#as.clone(),
            fingers: clasp.fingers.clone(),
        }),
        chest: def.chest.clone(),
    }
}

/// The layers over a body's clips in the order they run, since each moves what those before it
/// left.
fn layers(content: &Content, def: &BodyDef) -> Vec<Layer> {
    let mut layers = Vec::new();
    if let Some(feet) = &def.feet {
        layers.push(Layer::Feet {
            legs: feet.legs.clone(),
            gait: FeetGait::of(feet.gait),
            stride: feet.stride,
            lift: feet.lift,
            step: feet.step,
            lead: feet.lead,
            rise: feet.rise,
            pitch: feet.pitch,
            roll: feet.roll,
            settle: feet.settle,
            during: actions(&feet.during),
        });
        layers.extend(feet.more.iter().map(|more| Layer::Feet {
            legs: more.legs.clone(),
            gait: FeetGait::of(more.gait.or(feet.gait)),
            stride: more.stride.unwrap_or(feet.stride),
            lift: more.lift.unwrap_or(feet.lift),
            step: more.step.unwrap_or(feet.step),
            lead: more.lead.unwrap_or(feet.lead),
            rise: more.rise.unwrap_or(feet.rise),
            pitch: more.pitch.unwrap_or(feet.pitch),
            roll: more.roll.unwrap_or(feet.roll),
            settle: more.settle.unwrap_or(feet.settle),
            during: actions(more.during.as_ref().map_or(&feet.during, |_| &more.during)),
        }));
    }
    for spring in &def.springs {
        layers.extend(spring.from.iter().map(|from| Layer::Chain {
            from: from.clone(),
            follow: spring.follow,
            stiffness: spring.stiffness,
            drag: spring.drag,
            gravity: spring.gravity,
            during: actions(&spring.during),
        }));
    }
    for sway in &def.sways {
        layers.extend(sway.from.iter().map(|from| Layer::Wave {
            from: from.clone(),
            amplitude: sway.amplitude,
            hz: sway.hz,
            lag: sway.lag,
            during: actions(&sway.during),
        }));
    }
    if let Some(squash) = &def.squash {
        layers.push(Layer::Squash {
            joint: squash.joint.clone(),
            by_speed: squash.by_speed,
            on_step: squash.on_step,
            ease: squash.ease,
            most: squash.most,
            during: actions(&squash.during),
        });
        layers.extend(squash.more.iter().map(|more| {
            Layer::Squash {
                joint: more.joint.clone(),
                by_speed: more.by_speed.unwrap_or(squash.by_speed),
                on_step: more.on_step.unwrap_or(squash.on_step),
                ease: more.ease.unwrap_or(squash.ease),
                most: more.most.unwrap_or(squash.most),
                during: actions(
                    more.during
                        .as_ref()
                        .map_or(&squash.during, |_| &more.during),
                ),
            }
        }));
    }
    layers.extend(
        def.carries
            .iter()
            .enumerate()
            .map(|(index, arm)| Layer::Carry {
                from: arm.from.clone(),
                clip: arm.r#as.clone(),
                stances: carried_in(content, &def.carries, index),
                ease: def.eases.carry,
                during: actions(&arm.during),
            }),
    );
    layers
}

/// The stances the arm at `index` of `arms` is held in: its own, and each made of it, but for one
/// another row holds the same arm in first.
fn carried_in(content: &Content, arms: &[CarriedArm], index: usize) -> Vec<StanceId> {
    let of = |stance: StanceId| {
        let same = |arm: &CarriedArm| arm.r#in == stance && arm.from == arms[index].from;
        arms.iter().position(same)
    };
    let holds = |stance: StanceId, row: &StanceRow| {
        let parts = row.pairs().first().into_iter().flatten();
        std::iter::once(stance).chain(parts.copied()).find_map(of) == Some(index)
    };
    let mut stances = vec![arms[index].r#in];
    let rows = content.table::<StanceRow>().iter();
    stances.extend(
        rows.filter(|&(id, row)| id != arms[index].r#in && holds(id, row))
            .map(|(id, _)| id),
    );
    stances
}

fn actions(during: &Option<Vec<Doing>>) -> Vec<Action> {
    let during = during.as_deref().unwrap_or(&Doing::CALM);
    during.iter().map(|&doing| doing.into()).collect()
}

/// What a body is drawn as fits its rig, and is light enough to download and to draw: its own
/// model where it moves on another's, and each piece of its wardrobe its base doesn't have alike.
fn check_drawn(
    def: &BodyDef,
    base: Option<&BodyDef>,
    path: &str,
    tree: &NodeTree,
    infos: &HashMap<String, Arc<GltfInfo>>,
    hashes: &FileHashes,
    cx: &mut RowCheck,
) {
    let drawn = def
        .model
        .drawn()
        .and_then(|model| infos.get(model.as_str()));
    if let (Some(own), Some(info), true) = (&def.model.own, drawn, base.is_some()) {
        for problem in fit_report(tree, path, own.as_str(), info).problems {
            cx.problem("", problem);
        }
    }
    let alike = |key: &skeleton::PieceKey, piece: &WardrobePiece| {
        base.is_some_and(|base| {
            let mut pieces = base.pieces();
            pieces.any(|(_, known, of)| known == key && of.files == piece.files)
        })
    };
    for (group, key, piece) in def.pieces().filter(|(_, key, piece)| !alike(key, piece)) {
        for (index, file) in piece.files.iter().enumerate() {
            let at = format!("/wardrobe/{group}/pieces/{key}/files/{index}");
            if let Some(hashed) = hashes.0.get(file.as_str())
                && FileSize(hashed.size as usize) > MAX_PIECE_BYTES
            {
                cx.error(
                    at.clone(),
                    "piece too heavy",
                    format!("weighs {}", FileSize(hashed.size as usize)),
                    format!("at most {MAX_PIECE_BYTES}"),
                );
            }
            let Some(info) = infos.get(file.as_str()) else {
                continue;
            };
            if info.joints() > skeleton::MAX_JOINTS {
                cx.error(
                    at.clone(),
                    "too many joints",
                    format!("this model has {} joints", info.joints()),
                    format!("at most {}", skeleton::MAX_JOINTS),
                );
            }
            for problem in fit_report(tree, path, file.as_str(), info).problems {
                cx.problem(at.clone(), problem);
            }
        }
    }
    let worn = def.pieces().filter(|(_, key, _)| def.wears.contains(key));
    let worn = worn.flat_map(|(.., piece)| &piece.files);
    let worn = worn.filter_map(|file| infos.get(file.as_str()));
    let triangles: usize = drawn
        .into_iter()
        .chain(worn)
        .map(|info| info.triangles)
        .sum();
    let at = if def.wears.is_empty() { "" } else { "/wears" };
    cx.range(at, triangles, 0, MAX_CHARACTER_TRIANGLES, "triangles");
}

/// How a model's joints fit the rig of a body, with the loader's word on each joint that does not.
pub struct FitReport {
    pub fit: gltf::Fit,
    pub problems: Vec<ContentProblem>,
}

/// How the skins of the model `file` carries as `info` fit `tree`, the rig of the body at `path`.
pub fn fit_report(tree: &NodeTree, path: &str, file: &str, info: &GltfInfo) -> FitReport {
    let fit = gltf::fit_skin(tree, info);
    let of = format!("the rig of {}", crate::core::content::name_of(path));
    let bound = info
        .skin_joints
        .iter()
        .map(|&node| &info.tree.nodes[node].name);
    let missing = bound.filter(|name| tree.named(name).is_none()).map(|name| {
        ContentProblem::new(
            "unknown joint",
            format!("{file}: its joint {name} is none of {of}"),
            "a model bound to the body's joints alone",
        )
    });
    let misfits = fit.misfits.iter();
    let problems = missing
        .chain(misfits.map(|misfit| skeleton::misfit_problem(file, &of, misfit)))
        .collect();
    FitReport { fit, problems }
}

/// A body as the game plays it.
#[derive(Clone)]
pub struct ActorModel {
    id: BodyId,
    def: Arc<BodyDef>,
    rig: Arc<BodyRig>,
    moves: Moves,
    /// The moments marked on each clip of the rig, and the pace it covers ground at, by its place
    /// there.
    marked: Vec<(Vec<Cue>, Option<MetersPerSec>)>,
    gaits: HashMap<Option<StanceId>, Vec<Paced>>,
    wears: Vec<PieceId>,
    pieces: HashMap<PieceId, WornPiece>,
    /// The model drawn under everything the body wears, where it has a mesh.
    skin: Option<Skin>,
}

/// A gait a body may cover ground in, with the ground its clip covers at scale 1.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Paced {
    pub gait: Action,
    pub pace: MetersPerSec,
}

/// A piece as one body wears it.
#[derive(Clone, Debug, PartialEq)]
pub struct WornPiece {
    pub covers: Vec<BodyRegion>,
    pub hides: Vec<BodyRegion>,
    pub files: Vec<String>,
    /// The picture its files are painted over, and where each paint lies on it, in the order of
    /// the body's paints. None draws them in their own material.
    pub painted: Option<(String, Vec<PaintedWhere>)>,
}

/// Where one paint lies on a picture, and whether it shines as metal.
#[derive(Clone, Debug, PartialEq)]
pub struct PaintedWhere {
    pub paint: TintName,
    pub mask: String,
    pub metal: bool,
}

impl WornPiece {
    fn of(def: &BodyDef, group: &WardrobeGroup, piece: &WardrobePiece) -> WornPiece {
        let painted = match &piece.texture {
            Some(PieceTexture::Own(_)) => None,
            Some(PieceTexture::Picture(picture)) => Some((picture, true)),
            None => def.texture.as_ref().map(|texture| (texture, false)),
        };
        let painted = painted.map(|(picture, own)| {
            let paints = def.paints.iter().filter_map(|(paint, of)| {
                let mask = if own {
                    piece.masks.get(paint)
                } else {
                    of.mask.as_ref()
                };
                Some(PaintedWhere {
                    paint: paint.clone(),
                    mask: mask?.path(),
                    metal: of.metal,
                })
            });
            (picture.path(), paints.collect())
        });
        WornPiece {
            covers: piece.covers.as_ref().unwrap_or(&group.covers).clone(),
            hides: piece.hides.as_ref().unwrap_or(&group.hides).clone(),
            files: piece.files.iter().map(|file| file.path()).collect(),
            painted,
        }
    }

    pub fn covers_any(&self, regions: &[BodyRegion]) -> bool {
        self.covers.iter().any(|region| regions.contains(region))
    }

    fn skins(&self, colours: &Colours) -> impl Iterator<Item = Skin> + '_ {
        let paint = self.painted.as_ref().map(|(base, paints)| Paint {
            base: base.clone(),
            layers: paints
                .iter()
                .filter_map(|of| {
                    Some(PaintLayer {
                        mask: of.mask.clone(),
                        colour: *colours.0.get(&of.paint)?,
                        metal: of.metal,
                    })
                })
                .collect(),
        });
        self.files.iter().map(move |mesh| Skin {
            mesh: mesh.clone(),
            paint: paint.clone(),
        })
    }
}

/// What plays for a motion: the clip, the part it is kept to, its place among the rig's clips, how
/// long it plays once, and its cues.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Resolved<'a> {
    pub clip: &'a ClipName,
    pub only: Option<KeptTo>,
    pub played: usize,
    pub length: Seconds,
    pub cues: &'a [Cue],
    /// The ground the clip covers at scale 1, when it is played to walk or run.
    pub pace: Option<MetersPerSec>,
}

impl ActorModel {
    pub fn get(content: &Content, body: BodyId) -> &ActorModel {
        ActorModel::loaded(content, body)
            .unwrap_or_else(|| panic!("body {} failed to load", body.path(content)))
    }

    /// The body, when it loaded: what checks across files ask, which run on a game that may hold
    /// refused rows.
    pub fn loaded(content: &Content, body: BodyId) -> Option<&ActorModel> {
        let models = content.try_built::<Models>()?;
        models.0.get(body.index())?.as_deref()
    }

    /// The body with every piece that `was` numbered numbered as `now` has it, without those gone.
    fn renumbered(&self, was: &Pieces, now: &Pieces) -> ActorModel {
        let numbered = |piece: &PieceId| now.identified(&was.get(*piece)?.identity);
        let pieces = self.pieces.iter();
        ActorModel {
            wears: self.wears.iter().filter_map(numbered).collect(),
            pieces: pieces
                .filter_map(|(piece, worn)| Some((numbered(piece)?, worn.clone())))
                .collect(),
            ..self.clone()
        }
    }

    /// All that its body plays, wears and is drawn as, each piece by its identity among `pieces`.
    fn told(&self, pieces: &Pieces) -> String {
        let ActorModel {
            id: _,
            def,
            rig,
            moves,
            marked,
            gaits,
            wears,
            pieces: worn,
            skin,
        } = self;
        let Moves {
            always,
            stances,
            hands,
            clasps,
            straps,
            layers,
            carries,
        } = moves;
        let identity = |piece: &PieceId| pieces.get(*piece).map(|entry| &entry.identity);
        let by_name = |stance: &StanceId| format!("{stance:?}");
        let stances: BTreeMap<_, _> = (stances.iter())
            .map(|(stance, cells)| (by_name(stance), cells))
            .collect();
        let gaits: BTreeMap<_, _> = (gaits.iter())
            .map(|(stance, gaits)| (stance.as_ref().map(by_name), gaits))
            .collect();
        let worn: BTreeMap<_, _> = worn.iter().map(|(id, worn)| (identity(id), worn)).collect();
        let wears: Vec<_> = wears.iter().map(identity).collect();
        let def = serde_json::to_string(&**def).unwrap_or_else(|error| error.to_string());
        format!(
            "{def} {:?} {:?} {always:?} {stances:?} {hands:?} {clasps:?} {straps:?} {layers:?} \
             {carries:?} {marked:?} {gaits:?} {wears:?} {worn:?} {skin:?}",
            rig.clips, rig.kept
        )
    }

    fn new(
        content: &Content,
        id: BodyId,
        pieces: &Pieces,
        rig: Arc<BodyRig>,
        moves: Moves,
        infos: &HashMap<String, Arc<GltfInfo>>,
    ) -> ActorModel {
        let def = content.table::<BodyDef>().row(id);
        let of = |key| pieces.of(content, id, key);
        let worn = def.wardrobe.values().flat_map(|group| {
            let of = &of;
            group
                .pieces
                .iter()
                .filter_map(move |(key, piece)| Some((of(key)?, WornPiece::of(def, group, piece))))
        });
        let marked = rig.clips.iter().map(|clip| {
            let marks = def.marks.get(&clip.name);
            let cues = marks.map_or_else(Vec::new, cues_of);
            (cues, marks.and_then(|marks| marks.pace))
        });
        let drawn = def.model.drawn().filter(|drawn| {
            let info = infos.get(drawn.as_str());
            info.is_some_and(|info| info.triangles > 0)
        });
        let mut model = ActorModel {
            id,
            wears: def.wears.iter().filter_map(of).collect(),
            pieces: worn.collect(),
            marked: marked.collect(),
            gaits: HashMap::new(),
            skin: drawn.map(|drawn| Skin {
                mesh: drawn.path(),
                paint: None,
            }),
            def: Arc::new(def.clone()),
            rig,
            moves,
        };
        let stances = model.moves.stances.keys().copied().map(Some);
        model.gaits = std::iter::once(None)
            .chain(stances)
            .map(|stance| (stance, model.gaits_of(stance)))
            .collect();
        model
    }

    pub fn id(&self) -> BodyId {
        self.id
    }

    pub fn def(&self) -> &BodyDef {
        &self.def
    }

    pub fn rig(&self) -> &Arc<BodyRig> {
        &self.rig
    }

    pub fn hitbox(&self) -> Capsule {
        self.def.hitbox.into()
    }

    /// The pieces the body has on of itself.
    pub fn wears(&self) -> &[PieceId] {
        &self.wears
    }

    /// `piece` as this body wears it: none for one it can't.
    pub fn piece(&self, piece: PieceId) -> Option<&WornPiece> {
        self.pieces.get(&piece)
    }

    /// Every piece the body can wear, in the order of their ids.
    pub fn wardrobe(&self) -> Vec<(PieceId, &WornPiece)> {
        let mut pieces: Vec<_> = self.pieces.iter().map(|(&id, piece)| (id, piece)).collect();
        pieces.sort_by_key(|(id, _)| *id);
        pieces
    }

    /// What a body looking as `look` is drawn as: its rig, its own mesh, and the pieces of the
    /// look, each painted in its colours over the body's.
    pub fn dressed(&self, look: &BodyLook) -> Figure {
        let own = self.skin.iter().cloned();
        Figure {
            rig: self.rig.tree.clone(),
            skins: own.chain(self.pieces(look)).collect(),
        }
    }

    /// The pieces of `look` alone, without the body's own mesh.
    pub fn pieces(&self, look: &BodyLook) -> Vec<Skin> {
        let paints = self.def.paint_colours();
        let worn = look.pieces.iter().filter_map(|laid| {
            let colours = laid.colours.over(&paints);
            Some((self.piece(laid.piece)?, colours))
        });
        worn.flat_map(|(piece, colours)| piece.skins(&colours).collect::<Vec<_>>())
            .collect()
    }

    /// The cues and the pace of each of its rig's clips as the body plays it, by the clip's place.
    pub fn marked(&self) -> &[(Vec<Cue>, Option<MetersPerSec>)] {
        &self.marked
    }

    pub fn hands(&self) -> &[Hand] {
        &self.moves.hands
    }

    /// What each hand's clasp turns, by the hand's place: none for a hand without one.
    pub fn clasps(&self) -> &[HeldJoints] {
        &self.moves.clasps
    }

    /// What each hand's strap holds, by the hand's place: none for a hand without one.
    pub fn straps(&self) -> &[HeldJoints] {
        &self.moves.straps
    }

    pub fn layers(&self) -> &[Layer] {
        &self.moves.layers
    }

    /// What each layer that carries holds, by the layer's place: none for any other.
    pub fn carries(&self) -> &[HeldJoints] {
        &self.moves.carries
    }

    pub fn easing(&self) -> &BodyEasing {
        &self.def.eases
    }

    /// Whether bodies that begin a motion together play it together.
    pub fn in_step(&self) -> bool {
        self.def.in_step
    }

    /// Whether the body walks over ground that is blocked for others.
    pub fn airborne(&self) -> bool {
        self.def.flies
    }

    /// How high over the ground it keeps while it lives.
    pub fn hovers(&self) -> Meters {
        self.def.hovers.map_or(Meters(0.0), |hover| hover.height)
    }

    pub fn scale(&self) -> f32 {
        self.def.size.0
    }

    /// How many times as big as its model an actor `size` times the body's own size is drawn.
    pub fn drawn_scale(&self, size: BodySize) -> f32 {
        self.scale() * size.0
    }

    /// Where among its rig's clips is the clip a turntable stands the body in for `motion` in
    /// `stance` and `pose`.
    pub fn standing_clip(&self, stance: Option<StanceId>, motion: &Motion, pose: Pose) -> usize {
        self.resolve(stance, motion, pose, 0).played
    }

    /// Whether the body plays something of its own for `motion` in `stance`, for a motion made only
    /// where it does: taking or leaving a pose, which a body without a clip for it does at once,
    /// and a gesture, which it then never makes. Any other motion always has a clip.
    pub fn plays(&self, stance: Option<StanceId>, motion: &Motion) -> bool {
        match motion {
            Motion::Begin(pose) => self.way_in(stance, *pose).is_some(),
            Motion::End(pose) => self.way_out(stance, *pose).is_some(),
            Motion::Gesture(name) => self.find(stance, &name.0).is_some(),
            Motion::Action(_) | Motion::Move(_) => true,
        }
    }

    /// Whether the body plays something for holding `pose` in `stance`.
    pub fn holds(&self, stance: Option<StanceId>, pose: Pose) -> bool {
        self.find(stance, name_of_pose(pose)).is_some()
    }

    /// Whether the body plays something of its own for `action` in `stance`.
    pub fn names(&self, stance: Option<StanceId>, action: Action) -> bool {
        self.find(stance, name_of_action(action)).is_some()
    }

    /// The cell that plays `motion` in `stance`, holding `pose` while idle.
    pub fn cell(&self, stance: Option<StanceId>, motion: &Motion, pose: Pose) -> &ClipCell {
        self.named(stance, motion, pose).0
    }

    /// Where the cell that plays `motion` in `stance`, holding `pose` while idle, was found.
    pub fn rung(&self, stance: Option<StanceId>, motion: &Motion, pose: Pose) -> Rung {
        self.named(stance, motion, pose).1
    }

    /// Whether the body plays anything of its own in `stance`.
    pub fn has_stance(&self, stance: StanceId) -> bool {
        self.moves.stances.contains_key(&stance)
    }

    /// Every stance the body plays something of its own in, in the order of the rules.
    pub fn stances(&self) -> Vec<StanceId> {
        let mut stances: Vec<StanceId> = self.moves.stances.keys().copied().collect();
        stances.sort();
        stances
    }

    /// Every name the body plays something under, always or in some stance.
    pub fn play_names(&self) -> BTreeSet<&PlayName> {
        let stances = self.moves.stances.values().flat_map(Cells::keys);
        self.moves.always.keys().chain(stances).collect()
    }

    /// What plays as the clip picked at `pick` among `motion`'s in `stance`, holding `pose` while
    /// idle.
    pub fn resolve(
        &self,
        stance: Option<StanceId>,
        motion: &Motion,
        pose: Pose,
        pick: usize,
    ) -> Resolved<'_> {
        let picked = self.cell(stance, motion, pose).nth(pick);
        let played = self
            .rig
            .played(picked.clip)
            .expect("a body that built plays every clip it names");
        let (cues, pace) = &self.marked[played];
        let found = &self.rig.clips[played];
        Resolved {
            clip: &found.name,
            only: picked.only,
            played,
            length: found.length,
            cues,
            pace: *pace,
        }
    }

    /// The gaits the body may cover ground in, in `stance`.
    pub fn gaits(&self, stance: Option<StanceId>) -> &[Paced] {
        let gaits = self.gaits.get(&stance).or_else(|| self.gaits.get(&None));
        gaits.map_or(&[], Vec::as_slice)
    }

    /// The gait a body of this model covers ground at `speed` in, in `stance`: the one whose clip,
    /// at the model's scale, covers nearest that speed.
    pub fn gait(&self, stance: Option<StanceId>, speed: MetersPerSec) -> Action {
        let mismatch = |pace: MetersPerSec| {
            (speed.0.0.max(1e-3) / (pace.0.0 * f64::from(self.scale())))
                .ln()
                .abs()
        };
        self.gaits(stance)
            .iter()
            .map(|paced| (paced.gait, mismatch(paced.pace)))
            .min_by(|(_, a), (_, b)| a.total_cmp(b))
            .map_or(Action::Walk, |(gait, _)| gait)
    }

    /// How fast `motion` plays on the clip `resolved` names: a hit at the attack speed, a gait as
    /// fast as covers `speed` at the clip's pace and the model's scale, anything else as authored.
    pub fn rate(
        &self,
        motion: &Motion,
        resolved: &Resolved,
        attack_speed: PlaybackRate,
        speed: MetersPerSec,
    ) -> PlaybackRate {
        match resolved.pace {
            _ if motion.strikes() => attack_speed.at_least(0.01),
            Some(pace) if motion.action().moves() && speed.0.0 > 0.0 => {
                PlaybackRate((speed.0.0 / (pace.0.0 * f64::from(self.scale()))) as f32)
            }
            _ => PlaybackRate(1.0),
        }
    }

    /// How long a clip picked for a motion plays and when it lands, in a stance, at an attack speed:
    /// only a hit plays faster or slower for it, apex and all.
    pub fn timing(
        &self,
        stance: Option<StanceId>,
        motion: &Motion,
        pick: usize,
        attack_speed: PlaybackRate,
    ) -> Timing {
        let resolved = self.resolve(stance, motion, Pose::Idle, pick);
        let rate = self.rate(motion, &resolved, attack_speed, MetersPerSec::default());
        let apex = resolved
            .cues
            .iter()
            .find(|cue| cue.apex)
            .map_or(Millis(0.0), |cue| cue.at);
        Timing {
            duration: resolved.length / rate,
            apex: apex.seconds() / rate,
        }
    }

    /// The cues of `resolved`, playing `motion` at `rate`, crossed between the previous sample and
    /// `now`. `prev` is `None` when the motion just started, in which case every cue up to `now` is.
    pub fn cues<'a>(
        resolved: &Resolved<'a>,
        motion: &Motion,
        prev: Option<Seconds>,
        now: Seconds,
        rate: PlaybackRate,
    ) -> Vec<&'a Cue> {
        let authored = |t: Seconds| t.millis() * rate;
        crossed_cues(
            resolved.cues,
            resolved.length.millis(),
            motion.once(),
            prev.map(authored),
            authored(now),
        )
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Default)]
pub struct Timing {
    pub duration: Seconds,
    pub apex: Seconds,
}

/// The `cues` of a clip `length` long that its playhead crossed going from `prev` to `now`, both
/// counted from when it began to play, so a looping clip crosses each cue once a loop and one that
/// plays `once` only the first time. `prev` is `None` when the clip just began: every cue up to
/// `now` is crossed.
pub fn crossed_cues(
    cues: &[Cue],
    length: Millis,
    once: bool,
    prev: Option<Millis>,
    now: Millis,
) -> Vec<&Cue> {
    cues.iter()
        .filter(|cue| crossed(once, length, cue.at, prev, now))
        .collect()
}

fn crossed(once: bool, total: Millis, at: Millis, prev: Option<Millis>, now: Millis) -> bool {
    let count = |t: Millis| {
        if t < at {
            0
        } else if once || total.0 <= 0.0 {
            1
        } else {
            (t - at).ratio(total) as i64 + 1
        }
    };
    count(now) > prev.map_or(0, count)
}

/// The moments `marks` name, in order, those of one time as one.
pub fn cues_of(marks: &body::ClipMarks) -> Vec<Cue> {
    let plain = |at: Millis| Cue {
        at,
        step: false,
        apex: false,
        sound: None,
    };
    let steps = marks.steps.iter().map(|&at| Cue {
        step: true,
        ..plain(at)
    });
    let hit = marks.hit.map(|at| Cue {
        apex: true,
        ..plain(at)
    });
    let sounds = marks.sounds.iter().map(|sound| Cue {
        sound: Some(sound.sound),
        ..plain(marks.heard_at(sound))
    });
    let mut cues: Vec<Cue> = Vec::new();
    for cue in steps.chain(hit).chain(sounds) {
        let same = cues
            .iter_mut()
            .find(|known| known.at == cue.at && (known.sound.is_none() || cue.sound.is_none()));
        match same {
            Some(known) => {
                known.step |= cue.step;
                known.apex |= cue.apex;
                known.sound = known.sound.or(cue.sound);
            }
            None => cues.push(cue),
        }
    }
    cues.sort_by(|a, b| a.at.0.total_cmp(&b.at.0));
    cues
}

/// What a body plays an action under.
pub fn name_of_action(action: Action) -> &'static str {
    match action {
        Action::Idle => body::IDLE,
        Action::Walk => body::WALK,
        Action::Run => body::RUN,
        Action::Attack => body::ATTACK,
        Action::Dead => body::DEATH,
        Action::Talk => body::TALK,
        Action::Hurt => body::HURT,
    }
}

/// What a body plays under while it holds `pose`.
pub fn name_of_pose(pose: Pose) -> &'static str {
    match pose {
        Pose::Idle => body::IDLE,
        Pose::Sit => body::SIT,
        Pose::Rest => body::REST,
        Pose::Sleep => body::SLEEP,
    }
}

impl ActorModel {
    /// What the body plays under `name` in `stance`: what it says for the stance, else what it
    /// always plays.
    fn find(&self, stance: Option<StanceId>, name: &str) -> Option<(&ClipCell, Rung)> {
        let name = PlayName::new(name);
        let in_stance = stance.and_then(|stance| self.moves.stances.get(&stance)?.get(&name));
        let always = || Some((self.moves.always.get(&name)?, Rung::Always));
        in_stance.map(|cell| (cell, Rung::Stance)).or_else(always)
    }

    fn way_in(&self, stance: Option<StanceId>, pose: Pose) -> Option<(&ClipCell, Rung)> {
        let (cell, rung) = self.find(stance, name_of_pose(pose))?;
        Some((cell.begins.as_deref()?, rung))
    }

    fn way_out(&self, stance: Option<StanceId>, pose: Pose) -> Option<(&ClipCell, Rung)> {
        let (cell, rung) = self.find(stance, name_of_pose(pose))?;
        Some((cell.ends.as_deref()?, rung))
    }

    /// What plays for `motion` in `stance`, holding `pose` while idle. A move the body doesn't name
    /// plays its attack, and anything else it doesn't name its idle.
    fn named(&self, stance: Option<StanceId>, motion: &Motion, pose: Pose) -> (&ClipCell, Rung) {
        let idle = || {
            self.find(stance, body::IDLE)
                .expect("a body that built plays something when idle")
        };
        let fallen = |(cell, _)| (cell, Rung::Fallback);
        match motion {
            Motion::Action(Action::Idle) => {
                self.find(stance, name_of_pose(pose)).unwrap_or_else(idle)
            }
            Motion::Action(action) => self
                .find(stance, name_of_action(*action))
                .unwrap_or_else(|| fallen(idle())),
            Motion::Begin(posed) => self
                .way_in(stance, *posed)
                .or_else(|| self.find(stance, name_of_pose(*posed)))
                .unwrap_or_else(idle),
            Motion::End(posed) => self.way_out(stance, *posed).unwrap_or_else(idle),
            Motion::Gesture(name) => self.find(stance, &name.0).unwrap_or_else(|| fallen(idle())),
            Motion::Move(name) => self
                .find(stance, &name.0)
                .unwrap_or_else(|| fallen(self.find(stance, body::ATTACK).unwrap_or_else(idle))),
        }
    }

    fn gaits_of(&self, stance: Option<StanceId>) -> Vec<Paced> {
        let gaits = Action::GAITS.into_iter();
        gaits
            .filter_map(|gait| {
                let (cell, _) = self.named(stance, &Motion::Action(gait), Pose::Idle);
                let played = self.rig.played(cell.nth(0).clip)?;
                let pace = self.marked[played].1?;
                Some(Paced { gait, pace })
            })
            .collect()
    }
}
