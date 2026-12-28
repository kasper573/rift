use std::any::{Any, TypeId};
use std::collections::{HashMap, HashSet};
use std::sync::OnceLock;

use bevy_ecs::prelude::*;
use schemars::JsonSchema;
use serde::Serialize;
use serde::de::DeserializeOwned;

use super::behaviour::NODE_FIELDS;
use super::bind::Binder;
use super::comes_to::Gives;
use super::event::Run;
use super::formula::WordDef;
use super::handed::{HandedOn, Hands};
use super::kinds::{Kinds, Slot};
use super::routine::{TAKEN_BY_ALL, Taken};
use super::says::{Says, StepGroup, WordSays};
use super::steps::{Dot, RowDef, ScriptOwner, StepDef, TriggerDef};
use super::written::Stated;
use super::{
    BoxEnding, DialogueView, EffectDef, EventDef, Expr, FlowKey, GlobalPlayerId, PlaceDef,
    QueryDef, RunnerKind, RunnerSpec, VariableType, WordsDef,
};
use crate::core::content::ContentFile;

/// Everything the features of a game add to scripting: the effects, queries and events scripts are
/// written with, the kinds of thing that own scripts, and how scripts reach the players and the
/// dialogue window of the game. Each feature registers its own beside its mechanic, and the
/// engine installs the result once, as serde and schemars, which read and describe files,
/// take no context to find it in.
pub struct Vocabulary {
    pub(super) effects: Kinds<dyn EffectDef>,
    pub(super) queries: Kinds<dyn QueryDef>,
    pub(super) events: Kinds<dyn EventDef>,
    pub(super) lines: Slot<dyn WordsDef>,
    pub(super) labels: Slot<dyn WordsDef>,
    pub(super) places: Slot<dyn PlaceDef>,
    pub(super) steps: Kinds<dyn StepDef>,
    pub(super) triggers: Kinds<dyn TriggerDef>,
    pub(super) rows: Kinds<dyn RowDef>,
    pub(super) words: Kinds<dyn WordDef>,
    /// What each step says of itself apart from any script, by the word it is written with.
    step_facts: HashMap<&'static str, StepFacts>,
    trigger_facts: HashMap<&'static str, TriggerFacts>,
    row_facts: HashMap<&'static str, RowFacts>,
    /// What each word of formulas says of itself apart from any formula, by its name.
    word_facts: HashMap<&'static str, WordFacts>,
    taken: Vec<Taken>,
    people: Option<PeopleHost>,
    runners: Vec<(RunnerKind, RunnerSpec)>,
    players: Option<PlayerHost>,
    dialogue: Option<DialogueHost>,
    binders: Vec<Binder>,
    bound_apart: HashSet<&'static str>,
    extensions: HashMap<TypeId, Box<dyn Any + Send + Sync>>,
}

struct StepFacts {
    group: StepGroup,
    says: Says,
    owners: &'static [RunnerKind],
    dots: &'static [Dot],
    hands: fn(&ScriptOwner) -> Vec<Hands>,
    hands_so_far: fn(&Stated, &ScriptOwner) -> Vec<HandedOn>,
}

struct TriggerFacts {
    says: Says,
    owners: &'static [RunnerKind],
    is_of: fn(&ScriptOwner) -> bool,
    hands: fn(&ScriptOwner) -> Vec<Hands>,
    hands_so_far: fn(&Stated, &ScriptOwner) -> Vec<HandedOn>,
}

struct RowFacts {
    says: Says,
    owners: &'static [RunnerKind],
}

struct WordFacts {
    says: WordSays,
    names_owner: bool,
    asks_someone: bool,
    gives: Gives,
    owners: &'static [RunnerKind],
    is_shared: bool,
}

/// How scripts find the players of the game.
#[derive(Clone, Copy)]
pub struct PlayerHost {
    /// The player called the name whose character stands in the world.
    pub local: fn(&World, &str) -> Option<Entity>,
    /// The player called the name, in whichever of the server's worlds they play.
    pub global: fn(&World, &str) -> Option<GlobalPlayerId>,
    /// The player whose character the actor is.
    pub global_of: fn(&World, Entity) -> Option<GlobalPlayerId>,
}

/// How what a thing does names the people in it.
#[derive(Clone, Copy)]
pub struct PeopleHost {
    /// Whoever the flow is about.
    pub subject: fn() -> Expr,
    /// Whatever the flow is of, where it has a body.
    pub owner: fn() -> Expr,
    pub is_subject: fn(&Expr) -> bool,
    pub is_owner: fn(&Expr) -> bool,
}

/// How a script's dialogue is shown to its subject and closed again.
#[derive(Clone, Copy)]
pub struct DialogueHost {
    pub show: fn(&mut World, FlowKey, Entity, DialogueView),
    pub close: fn(&mut World, FlowKey, Entity, BoxEnding),
}

static INSTALLED: OnceLock<Vocabulary> = OnceLock::new();

impl Vocabulary {
    /// The vocabulary of the game, once `install` made it.
    pub fn get() -> &'static Vocabulary {
        INSTALLED
            .get()
            .expect("the script vocabulary is installed before a script is read or described")
    }

    /// Installs the vocabulary `register` makes, unless one is installed already.
    pub fn install(register: impl FnOnce(&mut Vocabulary)) -> &'static Vocabulary {
        INSTALLED.get_or_init(|| {
            let mut vocabulary = Vocabulary::core();
            register(&mut vocabulary);
            vocabulary
        })
    }

    fn core() -> Vocabulary {
        let mut vocabulary = Vocabulary {
            effects: Kinds::default(),
            queries: Kinds::default(),
            events: Kinds::default(),
            lines: Slot::default(),
            labels: Slot::default(),
            places: Slot::default(),
            steps: Kinds::default(),
            triggers: Kinds::default(),
            rows: Kinds::default(),
            words: Kinds::default(),
            step_facts: HashMap::new(),
            trigger_facts: HashMap::new(),
            row_facts: HashMap::new(),
            word_facts: HashMap::new(),
            taken: TAKEN_BY_ALL.to_vec(),
            people: None,
            runners: Vec::new(),
            players: None,
            dialogue: None,
            binders: Vec::new(),
            bound_apart: HashSet::new(),
            extensions: HashMap::new(),
        };
        vocabulary.event::<Run>("run");
        super::formula::words(&mut vocabulary);
        super::order::scripting(&mut vocabulary);
        vocabulary.runner(
            RunnerKind::ANY,
            RunnerSpec::at(super::bind::any_site, |_, _| None),
        );
        vocabulary
    }

    pub fn effect<C>(&mut self, name: &'static str) -> &mut Vocabulary
    where
        C: EffectDef + Serialize + DeserializeOwned + JsonSchema,
    {
        self.effects.add::<C>(
            name,
            |effect| Box::new(effect),
            |held| {
                let held: &dyn Any = held;
                held.downcast_ref()
            },
        );
        self
    }

    pub fn query<C>(&mut self, name: &'static str) -> &mut Vocabulary
    where
        C: QueryDef + Serialize + DeserializeOwned + JsonSchema,
    {
        self.queries.add::<C>(
            name,
            |query| Box::new(query),
            |held| {
                let held: &dyn Any = held;
                held.downcast_ref()
            },
        );
        self
    }

    pub fn event<C>(&mut self, name: &'static str) -> &mut Vocabulary
    where
        C: EventDef + Serialize + DeserializeOwned + JsonSchema,
    {
        self.events.add::<C>(
            name,
            |event| Box::new(event),
            |held| {
                let held: &dyn Any = held;
                held.downcast_ref()
            },
        );
        self
    }

    /// A step scripts do, written under `name`.
    pub fn step<C>(&mut self, name: &'static str, group: StepGroup, says: Says) -> &mut Vocabulary
    where
        C: StepDef + Serialize + DeserializeOwned + JsonSchema,
    {
        self.names_a_node(name);
        let facts = StepFacts {
            group,
            says,
            owners: C::owners(),
            dots: C::dots(),
            hands: C::hands,
            hands_so_far: C::hands_so_far,
        };
        self.step_facts.insert(name, facts);
        self.steps.add::<C>(
            name,
            |held| Box::new(held),
            |held| {
                let held: &dyn Any = held;
                held.downcast_ref()
            },
        );
        self
    }

    /// A trigger scripts begin by, written under `name`.
    pub fn trigger<C>(&mut self, name: &'static str, says: Says) -> &mut Vocabulary
    where
        C: TriggerDef + Serialize + DeserializeOwned + JsonSchema,
    {
        self.names_a_node(name);
        let facts = TriggerFacts {
            says,
            owners: C::owners(),
            is_of: C::is_of,
            hands: C::hands,
            hands_so_far: C::hands_so_far,
        };
        self.trigger_facts.insert(name, facts);
        self.triggers.add::<C>(
            name,
            |held| Box::new(held),
            |held| {
                let held: &dyn Any = held;
                held.downcast_ref()
            },
        );
        self
    }

    /// A row that holds for as long as its owner's state lasts, written under `name`.
    pub fn row<C>(&mut self, name: &'static str, says: Says) -> &mut Vocabulary
    where
        C: RowDef + Serialize + DeserializeOwned + JsonSchema,
    {
        let facts = RowFacts {
            says,
            owners: C::owners(),
        };
        self.row_facts.insert(name, facts);
        self.rows.add::<C>(
            name,
            |held| Box::new(held),
            |held| {
                let held: &dyn Any = held;
                held.downcast_ref()
            },
        );
        self
    }

    /// A word of formulas, written with the type `name`.
    pub fn word<C>(&mut self, name: &'static str, says: WordSays) -> &mut Vocabulary
    where
        C: WordDef + Serialize + DeserializeOwned + JsonSchema,
    {
        let facts = WordFacts {
            says,
            names_owner: C::names_owner(),
            asks_someone: C::asks_someone(),
            gives: C::gives(),
            owners: C::owners(),
            is_shared: C::is_shared(),
        };
        self.word_facts.insert(name, facts);
        self.words.add::<C>(
            name,
            |held| Box::new(held),
            |held| {
                let held: &dyn Any = held;
                held.downcast_ref()
            },
        );
        self
    }

    /// The word an input says it takes a file of `Row` with.
    pub fn takes<Row: ContentFile>(&mut self, word: &'static str) -> &mut Vocabulary {
        self.taken.push(Taken {
            word,
            ty: VariableType::Row,
            table: Some(Row::TABLE),
        });
        self
    }

    pub(super) fn taken(&self) -> impl Iterator<Item = &Taken> {
        self.taken.iter()
    }

    pub fn people(&mut self, people: PeopleHost) -> &mut Vocabulary {
        self.people = Some(people);
        self
    }

    /// The type a dialogue line is written as.
    pub fn line<C>(&mut self) -> &mut Vocabulary
    where
        C: WordsDef + Serialize + DeserializeOwned + JsonSchema,
    {
        self.lines.fill::<C>(
            |line| Box::new(line),
            |held| {
                let held: &dyn Any = held;
                held.downcast_ref()
            },
        );
        self
    }

    /// The type the label of a dialogue choice is written as.
    pub fn label<C>(&mut self) -> &mut Vocabulary
    where
        C: WordsDef + Serialize + DeserializeOwned + JsonSchema,
    {
        self.labels.fill::<C>(
            |label| Box::new(label),
            |held| {
                let held: &dyn Any = held;
                held.downcast_ref()
            },
        );
        self
    }

    /// The type a place variable is given as.
    pub fn place<C>(&mut self) -> &mut Vocabulary
    where
        C: PlaceDef + Serialize + DeserializeOwned + JsonSchema,
    {
        self.places.fill::<C>(
            |place| Box::new(place),
            |held| {
                let held: &dyn Any = held;
                held.downcast_ref()
            },
        );
        self
    }

    pub fn runner(&mut self, kind: RunnerKind, spec: RunnerSpec) -> &mut Vocabulary {
        assert!(
            self.runner_named(kind.name()).is_none(),
            "two kinds of script owner are called {}",
            kind.name()
        );
        self.runners.push((kind, spec));
        self
    }

    pub fn players(&mut self, players: PlayerHost) -> &mut Vocabulary {
        self.players = Some(players);
        self
    }

    pub fn dialogue(&mut self, host: DialogueHost) -> &mut Vocabulary {
        self.dialogue = Some(host);
        self
    }

    /// Has `binder` compile the scripts of the rows it owns as the game loads.
    pub fn binder(&mut self, binder: Binder) -> &mut Vocabulary {
        self.binders.push(binder);
        self
    }

    /// Has `binder` compile the scripts of the things the rows of `Row` lay. It is handed what was
    /// compiled of every row, and takes out what a row lays no more by itself, so an edit of a row
    /// that lays many things compiles only those it changed.
    pub fn binder_of_laid<Row: ContentFile>(&mut self, binder: Binder) -> &mut Vocabulary {
        self.bound_apart.insert(Row::TABLE);
        self.binder(binder)
    }

    /// What a feature keeps beside the vocabulary for the nodes it registers: its own registry of
    /// what it says about them.
    pub fn extension<E: Default + Any + Send + Sync>(&mut self) -> &mut E {
        self.extensions
            .entry(TypeId::of::<E>())
            .or_insert_with(|| Box::new(E::default()))
            .downcast_mut()
            .expect("an extension is stored under its own type")
    }

    pub fn extension_of<E: Any>(&self) -> Option<&E> {
        self.extensions
            .get(&TypeId::of::<E>())
            .and_then(|held| held.downcast_ref())
    }

    pub fn runners(&self) -> impl Iterator<Item = RunnerKind> + '_ {
        self.runners.iter().map(|(kind, _)| *kind)
    }

    pub fn runner_named(&self, name: &str) -> Option<RunnerKind> {
        self.runners().find(|kind| kind.name() == name)
    }

    pub fn step_names(&self) -> impl Iterator<Item = &'static str> + '_ {
        self.steps.names()
    }

    pub fn trigger_names(&self) -> impl Iterator<Item = &'static str> + '_ {
        self.triggers.names()
    }

    pub fn row_names(&self) -> impl Iterator<Item = &'static str> + '_ {
        self.rows.names()
    }

    pub fn word_names(&self) -> impl Iterator<Item = &'static str> + '_ {
        self.words.names()
    }

    pub fn step_group(&self, word: &str) -> StepGroup {
        self.step_facts(word).group
    }

    pub fn step_says(&self, word: &str) -> Says {
        self.step_facts(word).says
    }

    /// The kinds of owner the step written as `word` is for; every kind when it names none.
    pub fn step_owners(&self, word: &str) -> &'static [RunnerKind] {
        self.step_facts(word).owners
    }

    /// Whether `owner` can do the step written as `word`.
    pub fn step_is_for(&self, word: &str, owner: &ScriptOwner) -> bool {
        let owners = self.step_owners(word);
        owners.is_empty() || owners.contains(&owner.kind)
    }

    /// The dots the nodes of the step written as `word` lead on by.
    pub fn step_dots(&self, word: &str) -> &'static [Dot] {
        self.step_facts(word).dots
    }

    /// What the nodes of the step written as `word` hand on in a script of `owner`.
    pub fn step_hands(&self, word: &str, owner: &ScriptOwner) -> Vec<Hands> {
        (self.step_facts(word).hands)(owner)
    }

    /// What a node of the step written as `word`, which the game can't read yet, hands on there by
    /// what of it is `stated`.
    pub(super) fn step_hands_so_far(
        &self,
        word: &str,
        stated: &Stated,
        owner: &ScriptOwner,
    ) -> Vec<HandedOn> {
        (self.step_facts(word).hands_so_far)(stated, owner)
    }

    pub fn trigger_says(&self, word: &str) -> Says {
        self.trigger_facts(word).says
    }

    /// The kinds of owner that have the trigger written as `word`: none where it only begins a part
    /// of a routine.
    pub fn trigger_owners(&self, word: &str) -> &'static [RunnerKind] {
        self.trigger_facts(word).owners
    }

    /// Whether `owner` has the trigger written as `word`.
    pub fn trigger_is_for(&self, word: &str, owner: &ScriptOwner) -> bool {
        let facts = self.trigger_facts(word);
        facts.owners.contains(&owner.kind) && (facts.is_of)(owner)
    }

    /// What the nodes of the trigger written as `word` hand on in a script of `owner`.
    pub fn trigger_hands(&self, word: &str, owner: &ScriptOwner) -> Vec<Hands> {
        (self.trigger_facts(word).hands)(owner)
    }

    /// The same of a node of the trigger written as `word`.
    pub(super) fn trigger_hands_so_far(
        &self,
        word: &str,
        stated: &Stated,
        owner: &ScriptOwner,
    ) -> Vec<HandedOn> {
        (self.trigger_facts(word).hands_so_far)(stated, owner)
    }

    pub fn row_says(&self, word: &str) -> Says {
        self.row_facts(word).says
    }

    /// The kinds of owner the lasting row written as `word` is for; every kind something lasts
    /// on when it names none.
    pub fn row_owners(&self, word: &str) -> &'static [RunnerKind] {
        self.row_facts(word).owners
    }

    pub fn word_says(&self, word: &str) -> WordSays {
        self.word_facts(word).says
    }

    /// The word that names the one a script belongs to where that is a `kind`: none for a kind that
    /// is no one.
    pub fn owner_word(&self, kind: RunnerKind) -> Option<&'static str> {
        self.word_names().find(|word| {
            let facts = self.word_facts(word);
            facts.names_owner && facts.owners.contains(&kind)
        })
    }

    /// Whether the word of formulas written as `word` names whoever the script it is in belongs to.
    pub fn names_owner(&self, word: &str) -> bool {
        self.word_facts(word).names_owner
    }

    /// Whether the word of formulas written as `word` asks something of someone.
    pub fn asks_someone(&self, word: &str) -> bool {
        self.word_facts(word).asks_someone
    }

    pub fn gives(&self, word: &str) -> Gives {
        self.word_facts(word).gives
    }

    /// The kinds of owner whose scripts may read `word`; every kind when it names none.
    pub fn word_owners(&self, word: &str) -> &'static [RunnerKind] {
        self.word_facts(word).owners
    }

    /// Whether every world of the game answers `word` alike, as a condition of the sky must be.
    pub fn is_shared(&self, word: &str) -> bool {
        self.word_facts(word).is_shared
    }

    fn word_facts(&self, word: &str) -> &WordFacts {
        (self.word_facts.get(word)).unwrap_or_else(|| panic!("no word of formulas is {word}"))
    }

    fn step_facts(&self, word: &str) -> &StepFacts {
        (self.step_facts.get(word)).unwrap_or_else(|| panic!("no step is written as {word}"))
    }

    fn trigger_facts(&self, word: &str) -> &TriggerFacts {
        (self.trigger_facts.get(word)).unwrap_or_else(|| panic!("no trigger is written as {word}"))
    }

    fn row_facts(&self, word: &str) -> &RowFacts {
        (self.row_facts.get(word)).unwrap_or_else(|| panic!("no lasting row is written as {word}"))
    }

    /// Holds `name` to being one a node can be written under, which tells what the node is.
    fn names_a_node(&self, name: &'static str) {
        let taken = NODE_FIELDS
            .into_iter()
            .chain(self.step_names())
            .chain(self.trigger_names());
        assert!(
            taken.into_iter().all(|taken| taken != name),
            "two things of a script's nodes are written as {name}"
        );
    }

    pub(super) fn people_host(&self) -> &PeopleHost {
        self.people
            .as_ref()
            .expect("a feature registers how people are named")
    }

    pub fn spec(&self, kind: RunnerKind) -> &RunnerSpec {
        self.runners
            .iter()
            .find(|(known, _)| *known == kind)
            .map(|(_, spec)| spec)
            .unwrap_or_else(|| panic!("the script owner {} was never registered", kind.name()))
    }

    pub(super) fn players_host(&self) -> &PlayerHost {
        self.players
            .as_ref()
            .expect("a feature registers how scripts find players")
    }

    pub(super) fn dialogue_host(&self) -> &DialogueHost {
        self.dialogue
            .as_ref()
            .expect("a feature registers how dialogue is shown")
    }

    pub(super) fn bound_apart(&self) -> &HashSet<&'static str> {
        &self.bound_apart
    }

    pub(super) fn binders(&self) -> &[Binder] {
        &self.binders
    }
}
