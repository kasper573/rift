use std::any::type_name;
use std::collections::BTreeMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use engine::core::aged::{Ages, Kept};
use engine::core::budget::{Held, Pool};
use engine::core::content::{
    Content, ContentBuilder, ContentFile, ContentId, FileNames, GameFact, Table,
};
use engine::core::math::{Pos, Rect, Rng, Size};
use engine::core::parts::{
    Asking, ByPlace, HeldParts, KindOf, KindWork, Laying, LazyPart, Lies, NodeEdits, PartKey,
    PartName, PartScene, PartSet, PartTally, PartsChange, SceneField, ScenePart, SceneRank,
    SceneSetting,
};
use engine::core::units::{Bytes, Meters};
use engine::core::work::wait_for;
use engine::{part_kinds, read_by_place};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

/// A garden of lanterns, each of a make the content states, lit as far as its make reaches.
struct Garden;

impl PartScene for Garden {
    type Key = u32;
    type Node = Lantern;
    /// Whether it keeps to its paths.
    type Given = bool;
}

#[derive(Clone, Copy, PartialEq)]
struct Lantern {
    at: Pos<Meters>,
    make: ContentId<Make>,
}

#[derive(Clone, Serialize, Deserialize, JsonSchema)]
struct Make {
    reach: f64,
}

impl ContentFile for Make {
    const TABLE: &'static str = "make";
}

#[derive(Debug, PartialEq)]
struct Glow {
    lit: Rect<Meters>,
}

impl ScenePart<Garden> for Glow {
    fn of(lantern: &Arc<Lantern>, asking: &Asking<Garden, Self>) -> Vec<Glow> {
        let reach = lantern.make.get(asking.content()).reach;
        let lit = around(lantern.at, reach);
        if reach > 0.0 {
            vec![Glow { lit }]
        } else {
            Vec::new()
        }
    }

    fn covers(&self) -> Option<Rect<Meters>> {
        Some(self.lit)
    }

    fn tally(&self, _: PartKey<u32>, tally: &mut PartTally) {
        tally.add(self.lit.size.width as u32);
    }
}

read_by_place! {
    /// How much light lies over every eighth metre each way.
    struct Light {
        over: ByPlace<Cell, usize>,
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
struct Cell(i32, i32);

impl Lies for Cell {
    fn lies(&self) -> Rect<Meters> {
        cell_rect((self.0, self.1))
    }
}

impl SceneField<Garden> for Light {
    fn after(before: Option<&Light>, laying: &Laying<Garden, Self>) -> Light {
        let Some(before) = before else {
            let glows = laying.every::<Glow>().into_iter();
            let lit = glows.flat_map(|(_, glow)| cells(glow.lit));
            let lit = lit.map(|cell| (Cell(cell.0, cell.1), lit_at(laying, cell)));
            return Light {
                over: lit.collect(),
            };
        };
        let mut over = before.over.clone();
        for (x, y) in laying.changed().iter().flat_map(|changed| cells(*changed)) {
            match lit_at(laying, (x, y)) {
                0 => over.take(&Cell(x, y)),
                lit => over.put(Cell(x, y), lit),
            }
        }
        Light { over }
    }
}

/// Whether the garden keeps to its paths, which is told of it as a whole.
#[derive(PartialEq)]
struct Dim(bool);

impl SceneSetting<Garden> for Dim {
    fn of(laying: &Laying<Garden, Self>) -> Dim {
        Dim(*laying.given())
    }
}

/// What a lantern sees from where it hangs: whose light reaches it, its own glow, and how light it
/// is there.
#[derive(Debug, PartialEq)]
struct Sight {
    lit_by: Vec<u32>,
    glows: usize,
    light: usize,
    dim: bool,
}

impl ScenePart<Garden> for Sight {
    fn of(lantern: &Arc<Lantern>, asking: &Asking<Garden, Self>) -> Vec<Sight> {
        let here = around(lantern.at, 0.0);
        let (x, y) = cell_of(lantern.at);
        vec![Sight {
            lit_by: (asking.near::<Glow>(here).iter())
                .map(|(key, _)| key.node)
                .collect(),
            glows: asking.own::<Glow>().len(),
            light: (asking.field::<Light>(here).over.get(&Cell(x, y)))
                .copied()
                .unwrap_or(0),
            dim: asking.setting::<Dim>().0,
        }]
    }
}

/// How many lights fall on a plot of eight metres each way.
#[derive(Debug, PartialEq)]
struct Plot(usize);

impl Kept for Plot {
    fn bytes(&self) -> Bytes {
        Bytes(size_of::<Plot>() as u64)
    }
}

impl LazyPart<Garden> for Plot {
    type At = (i32, i32);

    fn middle(at: (i32, i32)) -> Pos<Meters> {
        cell_rect(at).center()
    }

    fn of(at: (i32, i32), asking: &Asking<Garden, Self>) -> Plot {
        Plot(asking.near::<Glow>(cell_rect(at)).len())
    }
}

static CORNERS: Pool = Pool::new("corners", Held::Memory);
static CORNER_AGES: Ages = Ages::new(&CORNERS);

const CORNER_BYTES: u64 = 100_000;

/// How many lights fall on the plots around a corner of theirs, of which only a few are kept.
#[derive(Debug, PartialEq)]
struct Corner(usize);

impl Kept for Corner {
    fn bytes(&self) -> Bytes {
        Bytes(CORNER_BYTES)
    }
}

impl LazyPart<Garden> for Corner {
    type At = (i32, i32);
    const AGES: &'static Ages = &CORNER_AGES;

    fn middle(at: (i32, i32)) -> Pos<Meters> {
        cell_rect(at).center()
    }

    fn of((x, y): (i32, i32), asking: &Asking<Garden, Self>) -> Corner {
        let around = [(x - 1, y - 1), (x, y - 1), (x - 1, y), (x, y)];
        let lights = around.map(|at| asking.at::<Plot>(at).0);
        Corner(lights.iter().sum())
    }
}

/// The most lights that may fall on the plots around the corner of a lantern's own.
const MOST_LIGHTS: usize = 6;

/// What is wrong with a lantern: how many lights fall around it, where that is too many. It rests on
/// parts their pool lets go of.
#[derive(Debug, PartialEq)]
struct Dazzles(usize);

impl ScenePart<Garden> for Dazzles {
    fn of(lantern: &Arc<Lantern>, asking: &Asking<Garden, Self>) -> Vec<Dazzles> {
        let Corner(lights) = *asking.at::<Corner>(cell_of(lantern.at));
        Vec::from_iter((lights > MOST_LIGHTS).then_some(Dazzles(lights)))
    }

    fn tally(&self, _: PartKey<u32>, tally: &mut PartTally) {
        tally.add(self.0);
    }
}

/// Whether many lights fall on the plot a lantern hangs over. It rests on parts that stay at hand.
#[derive(Debug, PartialEq)]
struct Washed(bool);

impl ScenePart<Garden> for Washed {
    fn of(lantern: &Arc<Lantern>, asking: &Asking<Garden, Self>) -> Vec<Washed> {
        let Plot(lights) = *asking.at::<Plot>(cell_of(lantern.at));
        vec![Washed(lights > 2)]
    }
}

part_kinds! {
    static KINDS: Garden {
        part Glow,
        field Light,
        setting Dim,
        part Sight,
        lazy Plot,
        lazy Corner,
    }
    judged {
        part Dazzles,
        part Washed,
    }
}

const CELL: f64 = 8.0;

fn around(at: Pos<Meters>, reach: f64) -> Rect<Meters> {
    Rect::new(at, Size::zero()).inflate(reach, reach)
}

fn cell_of(at: Pos<Meters>) -> (i32, i32) {
    let cell = |along: f64| (along / CELL).floor() as i32;
    (cell(at.x), cell(at.y))
}

fn cell_rect((x, y): (i32, i32)) -> Rect<Meters> {
    let corner = Pos::new(f64::from(x) * CELL, f64::from(y) * CELL);
    Rect::new(corner, Size::new(CELL, CELL))
}

fn cells(of: Rect<Meters>) -> impl Iterator<Item = (i32, i32)> {
    let (low, high) = (cell_of(of.min()), cell_of(of.max()));
    (low.0..=high.0).flat_map(move |x| (low.1..=high.1).map(move |y| (x, y)))
}

fn lit_at(laying: &Laying<Garden, impl KindOf<Garden>>, cell: (i32, i32)) -> usize {
    laying.near::<Glow>(cell_rect(cell)).len()
}

type Hung = BTreeMap<u32, (SceneRank, Arc<Lantern>)>;

/// The garden as someone tends it, and the parts that follow.
#[derive(Clone)]
struct Tended {
    lanterns: Hung,
    makes: Vec<Arc<Make>>,
    dim: bool,
    stands: PartSet<Garden>,
    judged: PartSet<Garden>,
    /// Stood to be seen and to be judged by turns, each from the other.
    by_turns: (StoodTo, PartSet<Garden>),
}

#[derive(Clone, Copy)]
enum StoodTo {
    BeSeen,
    BeJudged,
}

#[derive(Clone, Copy)]
enum Act {
    Hang(u32, SceneRank, Lantern),
    TakeDown(u32),
    Reorder(u32, SceneRank),
    Remake(usize, f64),
    Dim(bool),
}

impl Tended {
    fn opened(lanterns: Hung, reaches: &[f64]) -> Tended {
        let makes = reaches.iter().map(|&reach| Arc::new(Make { reach }));
        let makes: Vec<Arc<Make>> = makes.collect();
        let [stands, judged] = [StoodTo::BeSeen, StoodTo::BeJudged]
            .map(|to| stood(to, None, all_of(&lanterns), (&makes, false)));
        Tended {
            lanterns,
            makes,
            dim: false,
            by_turns: (StoodTo::BeJudged, judged.clone()),
            stands,
            judged,
        }
    }

    fn opened_anew(&self, to: StoodTo) -> PartSet<Garden> {
        stood(to, None, all_of(&self.lanterns), (&self.makes, self.dim))
    }

    fn tend(&mut self, act: Act) {
        let (mut gone, mut stand) = (Vec::new(), Vec::new());
        let hung = match act {
            Act::Hang(key, rank, lantern) => Some((key, rank, Arc::new(lantern))),
            Act::Reorder(key, rank) => Some((key, rank, self.lanterns[&key].1.clone())),
            _ => None,
        };
        if let Some((key, rank, lantern)) = hung {
            self.lanterns.insert(key, (rank, lantern.clone()));
            stand.push((key, rank, lantern));
        }
        match act {
            Act::Hang(..) | Act::Reorder(..) => {}
            Act::TakeDown(key) => {
                self.lanterns.remove(&key);
                gone.push(key);
            }
            Act::Remake(make, reach) => self.makes[make] = Arc::new(Make { reach }),
            Act::Dim(dim) => self.dim = dim,
        }
        let edits = || NodeEdits {
            gone: gone.clone(),
            stand: stand.clone(),
        };
        let with = (&self.makes[..], self.dim);
        self.judged = stood(StoodTo::BeJudged, Some(&self.judged), edits(), with);
        self.stands = stood(StoodTo::BeSeen, Some(&self.stands), edits(), with);
        let (to, last) = &self.by_turns;
        let to = match to {
            StoodTo::BeSeen => StoodTo::BeJudged,
            StoodTo::BeJudged => StoodTo::BeSeen,
        };
        self.by_turns = (to, stood(to, Some(last), edits(), with));
    }
}

fn all_of(lanterns: &Hung) -> NodeEdits<Garden> {
    let stand = lanterns.iter();
    NodeEdits {
        gone: Vec::new(),
        stand: stand
            .map(|(key, (rank, lantern))| (*key, *rank, lantern.clone()))
            .collect(),
    }
}

fn holding(makes: &[Arc<Make>]) -> Content {
    let path = |nth: usize| format!("{nth:03}.make.json");
    let names = FileNames::of_paths((0..makes.len()).map(path));
    let mut table = Table::<Make>::of_files(Arc::new(names));
    for (nth, make) in makes.iter().enumerate() {
        table.keep(&path(nth), make.clone());
    }
    ContentBuilder::default().insert_table(table).build()
}

fn stood(
    to: StoodTo,
    before: Option<&PartSet<Garden>>,
    edits: NodeEdits<Garden>,
    (makes, dim): (&[Arc<Make>], bool),
) -> PartSet<Garden> {
    CORNERS.bound(Bytes(CORNER_BYTES * 20));
    let content = holding(makes);
    let handed = (&content, Arc::new(dim));
    match to {
        StoodTo::BeSeen => PartSet::standing(&KINDS, before, edits, handed, testkit::off()),
        StoodTo::BeJudged => PartSet::judged(&KINDS, before, edits, handed, testkit::off()),
    }
}

const SPREAD: f64 = 120.0;
/// Farther than any light reaches, so what stands beyond it is no neighbour of the garden.
const FAR: f64 = 100_000.0;

fn lantern(rng: &mut Rng) -> Lantern {
    let mut along = || f64::from(rng.rand_float()) * SPREAD;
    Lantern {
        at: Pos::new(along(), along()),
        make: ContentId::new(rng.rand_range(0..3)),
    }
}

fn act(rng: &mut Rng, garden: &Tended, round: u32) -> Act {
    let keys: Vec<u32> = garden
        .lanterns
        .keys()
        .copied()
        .filter(|key| *key < BESIDE)
        .collect();
    let rank = SceneRank(u64::from(rng.rand_range(0..10_000)), 0);
    match (rng.rand_range(0..8), rng.choose(&keys).copied()) {
        (0..=2, _) | (_, None) => Act::Hang(1000 + round, rank, lantern(rng)),
        (3, Some(key)) => Act::Hang(key, garden.lanterns[&key].0, lantern(rng)),
        (4, Some(key)) => Act::TakeDown(key),
        (5, Some(key)) => Act::Reorder(key, rank),
        (6, _) => Act::Remake(2, f64::from(rng.rand_range(0..20))),
        _ => Act::Dim(!garden.dim),
    }
}

/// The keys of what stands beside the garden start here.
const BESIDE: u32 = 1_000_000;

/// Everything there is to ask of the parts of the garden itself.
fn told(stands: &PartSet<Garden>) -> impl PartialEq + std::fmt::Debug + use<> {
    let glows = stands.every::<Glow>().into_iter();
    let glows: Vec<String> = glows.map(|glow| format!("{glow:?}")).collect();
    let sights = stands.every::<Sight>().into_iter();
    let sights: Vec<String> = sights.map(|sight| format!("{sight:?}")).collect();
    let plots = cells(Rect::new(Pos::origin(), Size::new(SPREAD, SPREAD)));
    let plots: Vec<(usize, usize)> = wait_for(|off| {
        let lights = |at| (stands.at::<Plot>(at, off).0, stands.at::<Corner>(at, off).0);
        plots.map(lights).collect()
    });
    let light = stands.field::<Light>().over.every();
    let light: Vec<(Cell, usize)> = light.map(|(cell, lit)| (*cell, *lit)).collect();
    let widths: Vec<u32> = stands.summed::<u32>().copied().collect();
    (glows, sights, light, plots, widths)
}

fn broken(judged: &PartSet<Garden>) -> String {
    let dazzling: Vec<&usize> = judged.summed().collect();
    let (dazzles, washed) = (judged.every::<Dazzles>(), judged.every::<Washed>());
    format!("{dazzles:?} {dazzling:?} {washed:?}")
}

/// What the last act on a garden had each kind do, whatever the garden holds beside it. Not the
/// corners, nor what rests on them: that goes by how many of them their pool had kept until then.
fn done(stands: &PartSet<Garden>) -> Vec<(&'static str, KindWork)> {
    let by_pool = [type_name::<Corner>(), type_name::<Dazzles>()];
    let work = stands.work().iter();
    let work = work.filter(|(kind, _)| !by_pool.contains(kind));
    work.map(|(kind, work)| (*kind, KindWork { nodes: 0, ..*work }))
        .collect()
}

/// Whatever is done to a scene, and in whatever order, its parts are those of the scene opened
/// anew, made again for no more than the same acts take where nothing stands beside it.
#[test]
fn parts_follow_every_edit_at_the_cost_of_the_edit() {
    let mut rng = Rng::new(testkit::drawn_seed());
    for _ in 0..6 {
        let mut reaches = [0; 3].map(|_| f64::from(rng.rand_range(0..20))).to_vec();
        let few: Hung = (0..12)
            .map(|key| {
                (
                    key,
                    (SceneRank(u64::from(key), 0), Arc::new(lantern(&mut rng))),
                )
            })
            .collect();
        let mut garden = Tended::opened(few.clone(), &reaches);
        let mut doubled = few;
        for nth in 0..200 {
            let mut beside = lantern(&mut rng);
            beside.at.x += FAR;
            beside.make = ContentId::new(reaches.len() as u32);
            reaches.push(f64::from(rng.rand_range(0..20)));
            let rank = SceneRank(u64::from(20_000 + nth), 0);
            doubled.insert(BESIDE + nth, (rank, Arc::new(beside)));
        }
        let mut beside_more = Tended::opened(doubled, &reaches);
        for round in 0..40 {
            let act = act(&mut rng, &garden, round);
            // What is made as someone looks there goes by whether anyone did, so all is looked at in both.
            for tended in [&garden, &beside_more] {
                told(&tended.stands);
                told(&tended.judged);
            }
            garden.tend(act);
            beside_more.tend(act);
            let seen = garden.opened_anew(StoodTo::BeSeen);
            assert_eq!(told(&garden.stands), told(&seen));
            let judged = garden.opened_anew(StoodTo::BeJudged);
            assert_eq!(told(&garden.judged), told(&judged));
            assert_eq!(broken(&garden.judged), broken(&judged));
            let (to, last) = &garden.by_turns;
            assert_eq!(told(last), told(&seen));
            if let StoodTo::BeJudged = to {
                assert_eq!(broken(last), broken(&judged));
            }
            if !matches!(act, Act::Dim(_)) {
                assert_eq!(done(&garden.stands), done(&beside_more.stands));
                assert_eq!(done(&garden.judged), done(&beside_more.judged));
            }
        }
        let anew = beside_more.opened_anew(StoodTo::BeJudged);
        assert_eq!(told(&beside_more.stands), told(&anew));
        let with = (&beside_more.makes[..], beside_more.dim);
        let seen = Some(&beside_more.stands);
        let judged = stood(StoodTo::BeJudged, seen, NodeEdits::default(), with);
        assert_eq!(broken(&judged), broken(&anew));
    }
}

/// How far the makes of a game reach in all, told with how often that was worked out.
#[derive(Clone, PartialEq)]
struct ReachInAll(f64);

static WORKED_OUT: AtomicUsize = AtomicUsize::new(0);

impl GameFact for ReachInAll {
    fn of(content: &Content) -> ReachInAll {
        WORKED_OUT.fetch_add(1, Ordering::Relaxed);
        let makes = content.table::<Make>().rows();
        ReachInAll(makes.map(|make| make.reach).sum())
    }
}

/// A fact told of a whole game is worked out once for it, however many ask.
#[test]
fn a_fact_of_the_game_is_worked_out_once() {
    let makes = [3.0, 6.0].map(|reach| Arc::new(Make { reach }));
    let content = holding(&makes);
    for _ in 0..3 {
        assert_eq!(content.fact::<ReachInAll>().0, 9.0);
    }
    assert_eq!(WORKED_OUT.load(Ordering::Relaxed), 1);
    assert_eq!(holding(&makes[..1]).fact::<ReachInAll>().0, 3.0);
}

/// A part that asked and found nothing is made again once there is something to find.
#[test]
fn what_was_asked_in_vain_is_made_again_when_the_answer_comes() {
    let hang = |key, at| {
        Act::Hang(
            key,
            SceneRank(u64::from(key), 0),
            Lantern {
                at,
                make: ContentId::new(0),
            },
        )
    };
    let mut garden = Tended::opened(Hung::new(), &[0.0, 0.0, 0.0]);
    garden.tend(hang(1, Pos::new(10.0, 10.0)));
    let alone = garden.stands.brought::<Sight>(1)[0].lit_by.clone();
    garden.tend(Act::Hang(
        2,
        SceneRank(2, 0),
        Lantern {
            at: Pos::new(12.0, 10.0),
            make: ContentId::new(1),
        },
    ));
    garden.tend(Act::Remake(1, 5.0));
    assert_eq!(
        (alone, garden.stands.brought::<Sight>(1)[0].lit_by.clone()),
        (vec![], vec![2])
    );
}

/// What rests on a part of a place is made again only once that comes out another, whatever changed there.
#[test]
fn what_rests_on_a_place_stands_while_the_place_comes_out_alike() {
    let hang = |key, x| {
        let make = ContentId::new(0);
        let at = Pos::new(x, 4.0);
        Act::Hang(key, SceneRank(u64::from(key), 0), Lantern { at, make })
    };
    let mut garden = Tended::opened(Hung::new(), &[1.0]);
    let mut washed_again = |act| {
        garden.tend(act);
        garden.judged.work()[type_name::<Washed>()].made
    };
    washed_again(hang(1, 3.0));
    washed_again(hang(2, 5.0));
    let within = washed_again(hang(2, 6.0));
    let away = washed_again(hang(2, 20.0));
    assert_eq!((within, away), (1, 2));
}

/// How much a lantern burns, which lies nowhere.
#[derive(PartialEq)]
struct Burns(f64);

impl ScenePart<Garden> for Burns {
    fn of(lantern: &Arc<Lantern>, asking: &Asking<Garden, Self>) -> Vec<Burns> {
        vec![Burns(lantern.make.get(asking.content()).reach)]
    }
}

read_by_place! {
    /// How thick the smoke of all the lanterns lies over the garden.
    struct Smoke {
        over: ByPlace<AllOver, f64>,
    }
}

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
struct AllOver;

impl Lies for AllOver {
    fn lies(&self) -> Rect<Meters> {
        around(Pos::origin(), SPREAD)
    }
}

impl SceneField<Garden> for Smoke {
    fn after(before: Option<&Smoke>, laying: &Laying<Garden, Self>) -> Smoke {
        if let Some(before) = before.filter(|_| laying.changed().is_empty()) {
            return Smoke {
                over: before.over.clone(),
            };
        }
        let burn = laying.every::<Burns>().into_iter();
        let burn = burn.map(|(_, burns)| burns.0).sum();
        Smoke {
            over: ByPlace::from_iter([(AllOver, burn)]),
        }
    }
}

part_kinds! {
    static SMOKING: Garden {
        part Burns,
        field Smoke,
    }
}

/// A field that says it stands as it did where nothing changed on the ground is laid whole again all the
/// same once a part it read that lies nowhere is another.
#[test]
fn a_field_follows_what_it_read_that_lies_nowhere() {
    let mut hung = Hung::new();
    let mut last: Option<PartSet<Garden>> = None;
    for (key, reach) in [(1, 3.0), (2, 4.0)] {
        let at = Pos::origin();
        let make = ContentId::new(0);
        let lantern = Arc::new(Lantern { at, make });
        hung.insert(key, (SceneRank(u64::from(key), 0), lantern));
        let content = holding(&[Arc::new(Make { reach })]);
        let handed = (&content, Arc::new(false));
        let edits = all_of(&hung);
        let stands = PartSet::standing(&SMOKING, last.as_ref(), edits, handed, testkit::off());
        let smoke = stands.field::<Smoke>().over.get(&AllOver).copied();
        assert_eq!(smoke, Some(reach * hung.len() as f64));
        last = Some(stands);
    }
}

struct Yard;

impl PartScene for Yard {
    type Key = u32;
    type Node = Pos<Meters>;
    type Given = ();
}

#[derive(PartialEq)]
struct Post(Pos<Meters>);

impl ScenePart<Yard> for Post {
    fn of(at: &Arc<Pos<Meters>>, _: &Asking<Yard, Self>) -> Vec<Post> {
        vec![Post(**at)]
    }

    fn covers(&self) -> Option<Rect<Meters>> {
        Some(around(self.0, 0.0))
    }
}

read_by_place! {
    struct Fence {
        posts: HeldParts<Yard, Post>,
    }
}

impl SceneField<Yard> for Fence {
    fn after(_: Option<&Fence>, laying: &Laying<Yard, Self>) -> Fence {
        Fence {
            posts: laying.held(),
        }
    }
}

/// The posts by a post, looked for farther off than they were asked for.
#[derive(PartialEq)]
struct Beside(usize);

impl ScenePart<Yard> for Beside {
    fn of(at: &Arc<Pos<Meters>>, asking: &Asking<Yard, Self>) -> Vec<Beside> {
        let fence = asking.field::<Fence>(around(**at, 1.0));
        vec![Beside(fence.posts.near(around(**at, 5.0)).len())]
    }
}

part_kinds! {
    static FENCED: Yard {
        part Post,
        field Fence,
        part Beside,
    }
}

/// A part that reads a field where it never asked would go stale there unseen, so it doesn't get to.
#[test]
#[should_panic(expected = "never asked for")]
fn a_part_reads_a_field_only_where_it_asked() {
    let edits = NodeEdits {
        gone: Vec::new(),
        stand: vec![(1, SceneRank(1, 0), Arc::new(Pos::origin()))],
    };
    let content = holding(&[]);
    let handed = (&content, Arc::new(()));
    PartSet::standing(&FENCED, None, edits, handed, testkit::off());
}

struct Feast;

impl PartScene for Feast {
    type Key = u32;
    /// The name of whoever sits there.
    type Node = PartName;
    type Given = ();
}

#[derive(PartialEq)]
struct Guest(PartName);

impl ScenePart<Feast> for Guest {
    fn of(name: &Arc<PartName>, _: &Asking<Feast, Self>) -> Vec<Guest> {
        vec![Guest(**name)]
    }

    fn goes_by(&self) -> Option<PartName> {
        Some(self.0)
    }
}

#[derive(Debug, PartialEq)]
struct Namesakes(Vec<u32>);

impl ScenePart<Feast> for Namesakes {
    fn of(name: &Arc<PartName>, asking: &Asking<Feast, Self>) -> Vec<Namesakes> {
        let alike = asking.named::<Guest>(**name).into_iter();
        vec![Namesakes(alike.map(|(key, _)| key.node).collect())]
    }
}

part_kinds! {
    static SEATED: Feast {
        part Guest,
        part Namesakes,
    }
}

/// Whoever looks for others by a name is made again when one of that name comes, goes or is renamed, wherever
/// it lies, and nobody else is.
#[test]
fn a_part_follows_those_that_go_by_the_name_it_asked_for() {
    let (anna, bo) = (PartName(1), PartName(2));
    let sit = |last: Option<&PartSet<Feast>>, seat: u32, name: Option<PartName>| {
        let edits = NodeEdits {
            gone: if name.is_none() {
                vec![seat]
            } else {
                Vec::new()
            },
            stand: (name.into_iter())
                .map(|name| (seat, SceneRank(u64::from(seat), 0), Arc::new(name)))
                .collect(),
        };
        let content = holding(&[]);
        let handed = (&content, Arc::new(()));
        PartSet::standing(&SEATED, last, edits, handed, testkit::off())
    };
    let mut table = sit(None, 1, Some(anna));
    for (seat, name, alike, made_again) in [
        (2, Some(bo), vec![(1, vec![1]), (2, vec![2])], 1),
        (
            3,
            Some(anna),
            vec![(1, vec![1, 3]), (2, vec![2]), (3, vec![1, 3])],
            2,
        ),
        (
            3,
            Some(bo),
            vec![(1, vec![1]), (2, vec![2, 3]), (3, vec![2, 3])],
            3,
        ),
        (2, None, vec![(1, vec![1]), (3, vec![3])], 1),
    ] {
        table = sit(Some(&table), seat, name);
        let found = table.every::<Namesakes>().into_iter();
        let found: Vec<(u32, Vec<u32>)> = found
            .map(|(key, alike)| (key.node, alike.0.clone()))
            .collect();
        let made = table.work()[std::any::type_name::<Namesakes>()].made;
        assert_eq!((found, made), (alike, made_again));
    }
}

/// However many edits lie between two standings, what is told of the change is what differs.
#[test]
fn a_change_tells_what_went_and_what_came_since_any_standing() {
    let mut rng = Rng::new(testkit::drawn_seed());
    let hung = (0..40).map(|key| {
        (
            key,
            (SceneRank(u64::from(key), 0), Arc::new(lantern(&mut rng))),
        )
    });
    let mut garden = Tended::opened(hung.collect(), &[3.0, 6.0, 0.0]);
    let was = garden.stands.clone();
    for round in 0..15 {
        let act = act(&mut rng, &garden, round);
        garden.tend(act);
    }
    let now = &garden.stands;
    let change = PartsChange::between(Some(&was), now);
    let mut kept: Vec<String> = was
        .every::<Glow>()
        .iter()
        .map(|glow| format!("{glow:?}"))
        .collect();
    for went in change.went::<Glow>() {
        let went = format!("{went:?}");
        let at = kept.iter().position(|glow| *glow == went);
        kept.remove(at.expect("what went had stood"));
    }
    kept.extend(change.came::<Glow>().iter().map(|glow| format!("{glow:?}")));
    kept.sort();
    let mut stands: Vec<String> = now
        .every::<Glow>()
        .iter()
        .map(|glow| format!("{glow:?}"))
        .collect();
    stands.sort();
    assert_eq!(kept, stands);
    let anew = PartsChange::between(None, now);
    assert!(anew.went::<Glow>().is_empty());
    assert_eq!(anew.came::<Glow>().len(), stands.len());
    let back = PartsChange::between(Some(now), now);
    assert!(back.went::<Glow>().is_empty() && back.came::<Glow>().is_empty());
}

/// However much is looked at since, what someone holds is at hand, and what nobody holds makes room.
#[test]
fn a_part_of_a_place_stays_at_hand_for_as_long_as_someone_holds_it() {
    let mut rng = Rng::new(testkit::drawn_seed());
    let hung = (0..12).map(|key| {
        (
            key,
            (SceneRank(u64::from(key), 0), Arc::new(lantern(&mut rng))),
        )
    });
    let garden = Tended::opened(hung.collect(), &[3.0, 6.0, 0.0]);
    let (held, let_go) = (vec![(0, 0), (1, 0)], (2, 0));
    let hold = wait_for(|off| {
        garden.stands.at::<Corner>(let_go, off);
        garden.stands.hold::<Corner>(&held, off)
    });
    told(&garden.stands);
    let at_hand = |at| garden.stands.at_hand::<Corner>(at).is_some();
    assert!(held.iter().all(|&at| at_hand(at)));
    assert!(!at_hand(let_go));
    drop(hold);
    told(&garden.stands);
    assert!(!held.iter().any(|&at| at_hand(at)));
}
