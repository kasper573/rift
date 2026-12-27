//! How a wearer holds itself with what its hands show: a stance is a row of the game's rules, which
//! items name and bodies say what they play in. The stance is never stored; it is derived from what the hands
//! show, the same on the server and on every client.

use std::collections::{BTreeMap, HashMap};

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use strum::VariantArray;

use crate::core::content::{
    Content, ContentFile, ContentId, ContentProblem, FileShape, GameText, Loading, NameForms,
    NamedContent, RowCheck, SchemaMark, called,
};
use crate::systems::item::{ItemId, Wear};

pub type StanceId = ContentId<StanceRow>;

/// How a body holds what it holds.
#[derive(JsonSchema, Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StanceRow {
    /// What a player reads.
    pub name: GameText,
    /// How a text says the name where the name itself doesn't fit its sentence, as where it tells of
    /// several: each form by a word of its own.
    #[serde(default, skip_serializing_if = "NameForms::is_empty")]
    #[schemars(title = "Forms of the name")]
    #[schemars(transform = SchemaMark::Part.with(true))]
    #[schemars(transform = SchemaMark::Explained.with(true))]
    pub forms: NameForms,
    /// The hands it takes, and which of them the thing hangs from.
    #[schemars(extend("default" = HeldIn::default()))]
    #[serde(default, skip_serializing_if = "HeldIn::is_main_hand")]
    pub held_in: HeldIn,
    /// The two stances that make this one when neighbouring hands show them.
    #[schemars(transform = SchemaMark::Blank.with("a stance of its own"))]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub made_of: Option<MadeOf>,
}

/// The hands a held thing takes, and the one it hangs from.
#[derive(
    JsonSchema, Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, VariantArray,
)]
#[schemars(transform = called(&[
    ("main_hand", "Main hand"),
    ("off_hand", "Off hand"),
    ("either_hand", "Either hand"),
    ("both_hands", "Both hands"),
    ("both_hands_off", "Both hands, hanging from the off hand"),
    ("any_two_hands", "Any two free hands"),
    ("any_two_hands_last", "Any two free hands, hanging from the second"),
]))]
#[serde(rename_all = "snake_case")]
pub enum HeldIn {
    /// The first hand.
    #[default]
    MainHand,
    /// The second hand.
    OffHand,
    /// The first hand that is free.
    EitherHand,
    /// The first and the second hand, hanging from the first.
    BothHands,
    /// The first and the second hand, hanging from the second, as a bow does.
    BothHandsOff,
    /// Any two free hands side by side, hanging from the first of them.
    AnyTwoHands,
    /// Any two free hands side by side, hanging from the second of them.
    AnyTwoHandsLast,
}

impl HeldIn {
    fn is_main_hand(&self) -> bool {
        *self == HeldIn::MainHand
    }

    /// How many hands side by side it takes.
    pub fn hands(self) -> u8 {
        match self {
            HeldIn::MainHand | HeldIn::OffHand | HeldIn::EitherHand => 1,
            HeldIn::BothHands
            | HeldIn::BothHandsOff
            | HeldIn::AnyTwoHands
            | HeldIn::AnyTwoHandsLast => 2,
        }
    }

    /// The hand the first of them must be, where it is not any that is free.
    pub fn first(self) -> Option<HandIndex> {
        match self {
            HeldIn::MainHand | HeldIn::BothHands | HeldIn::BothHandsOff => Some(HandIndex::MAIN),
            HeldIn::OffHand => Some(HandIndex::OFF),
            HeldIn::EitherHand | HeldIn::AnyTwoHands | HeldIn::AnyTwoHandsLast => None,
        }
    }

    /// Whether the thing hangs from the last of the hands it takes.
    pub fn hangs_last(self) -> bool {
        matches!(self, HeldIn::BothHandsOff | HeldIn::AnyTwoHandsLast)
    }
}

/// The pair of stances that makes another, or each of the pairs that do.
#[derive(JsonSchema, Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum MadeOf {
    #[schemars(title = "One pair")]
    Pair([StanceId; 2]),
    #[schemars(title = "Any of several pairs")]
    Pairs(Vec<[StanceId; 2]>),
}

impl StanceRow {
    /// The pairs of stances that make it.
    pub fn pairs(&self) -> &[[StanceId; 2]] {
        match &self.made_of {
            None => &[],
            Some(MadeOf::Pair(pair)) => std::slice::from_ref(pair),
            Some(MadeOf::Pairs(pairs)) => pairs,
        }
    }
}

/// A hand of a body, by its place in the body's order: 0 is the main hand, 1 the off hand.
#[derive(
    JsonSchema,
    Serialize,
    Deserialize,
    Clone,
    Copy,
    Debug,
    Default,
    PartialEq,
    Eq,
    PartialOrd,
    Ord,
    Hash,
)]
#[serde(transparent)]
pub struct HandIndex(pub u8);

impl HandIndex {
    pub const MAIN: HandIndex = HandIndex(0);
    pub const OFF: HandIndex = HandIndex(1);

    pub fn index(self) -> usize {
        self.0 as usize
    }
}

impl ContentFile for StanceRow {
    const TABLE: &'static str = "stances";
    const ONE: &'static str = "stance";
    const SHAPE: FileShape = FileShape::Row;

    fn check(&self, cx: &mut RowCheck) {
        cx.text("/name", &self.name, 1, 64);
        if matches!(&self.made_of, Some(MadeOf::Pairs(pairs)) if pairs.is_empty()) {
            cx.gap(
                "/made_of",
                format!("{} is made of nothing", self.name),
                "a pair of stances",
            );
        }
    }
}

impl NamedContent for StanceRow {
    fn shown_name(&self) -> &str {
        &self.name
    }
}

/// No stance is made of one that is itself made of two, and no pair makes two stances.
pub fn check_all(loading: &mut Loading) {
    let content = loading.content();
    let rows = loading.rows::<StanceRow>(&content);
    let made_at = |index: usize, row: &StanceRow| match row.made_of {
        Some(MadeOf::Pairs(_)) => format!("/made_of/{index}"),
        _ => "/made_of".to_owned(),
    };
    let name = |stance: StanceId| stance.get(&content).name.as_str();
    let mut makes: HashMap<[StanceId; 2], StanceId> = HashMap::new();
    for (id, row) in &rows {
        for (index, pair) in row.pairs().iter().enumerate() {
            let at = made_at(index, row);
            for (place, part) in pair.iter().enumerate() {
                if !part.get(&content).pairs().is_empty() {
                    let problem = ContentProblem::new(
                        "made of a stance made of two",
                        format!("{} is itself made of two", name(*part)),
                        "a stance of its own",
                    );
                    loading.row_error(*id, &format!("{at}/{place}"), problem);
                }
            }
            if let Some(other) = makes.insert(*pair, *id).filter(|other| other != id) {
                let [first, second] = pair.map(name);
                let problem = ContentProblem::new(
                    "pair makes two stances",
                    format!(
                        "{first} then {second} makes two stances: {} and {}",
                        name(other),
                        row.name
                    ),
                    "one stance for a pair",
                );
                loading.row_error(*id, &at, problem);
            }
        }
    }
}

/// The stance `first` and `second` make side by side, whichever comes first where only one order
/// makes one.
pub fn made_of(content: &Content, first: StanceId, second: StanceId) -> Option<StanceId> {
    let made = |pair: [StanceId; 2]| {
        let mut rows = content.table::<StanceRow>().iter();
        rows.find(|(_, row)| row.pairs().contains(&pair))
            .map(|(id, _)| id)
    };
    made([first, second]).or_else(|| made([second, first]))
}

/// The stance of an item a hand can show, when it is one.
pub fn of_item(content: &Content, item: ItemId) -> Option<StanceId> {
    item.get(content)
        .wear(content)
        .and_then(Wear::grasp)
        .map(|(stance, _)| stance)
}

/// The stance the hands put their wearer in: the main stance is the first hand's, in the body's
/// order, showing an item with a stance; the off stance the next hand's past it; the one the two
/// make where they make one, else the main stance alone.
pub fn of_hands(content: &Content, hands: &BTreeMap<HandIndex, ItemId>) -> Option<StanceId> {
    let mut styled = hands
        .iter()
        .filter_map(|(&hand, &item)| Some((hand, of_item(content, item)?)));
    let (main_hand, main) = styled.next()?;
    let spans = main.get(content).held_in.hands();
    let past = HandIndex(main_hand.0.saturating_add(spans));
    let off = styled
        .find(|(hand, _)| *hand >= past)
        .map(|(_, stance)| stance);
    Some(
        off.and_then(|off| made_of(content, main, off))
            .unwrap_or(main),
    )
}
