//! What a requirement of a skill asks for that only the thing it is about tells.

use engine::core::content::ContentFile;
use engine::systems::class::{ClassDef, LearnRequirementKind, RememberedFirst};
use engine::systems::memory::{MemoryDef, Remembered};
use engine::{field_name, field_names};
use serde_json::Value;

use crate::forms::FormCx;

/// The fields of `held`, the requirement of a class written with `word`, that have nothing to say:
/// only a memory that is a number is compared with one.
pub(crate) fn unasked(cx: &FormCx, word: &str, held: &Value) -> &'static [&'static str] {
    match remembered(cx, word, held) {
        Some(MemoryAsked::Number) | None => &[],
        Some(MemoryAsked::Unsaid | MemoryAsked::YesNo) => {
            field_names!(RememberedFirst, is, number)
        }
    }
}

/// Has `held`, whose memory may just have been picked, say what a memory of its kind is asked, and
/// no more.
pub(crate) fn settle(cx: &FormCx, word: &str, held: &mut Value) {
    let asked = remembered(cx, word, held);
    let Some(fields) = held.as_object_mut() else {
        return;
    };
    match asked {
        Some(MemoryAsked::Number) => {
            let number = fields.entry(field_name!(RememberedFirst, number));
            number.or_insert_with(|| Value::from(1));
        }
        Some(MemoryAsked::YesNo) => {
            for field in field_names!(RememberedFirst, is, number) {
                fields.shift_remove(*field);
            }
        }
        Some(MemoryAsked::Unsaid) | None => {}
    }
}

/// What the memory a requirement is about holds.
enum MemoryAsked {
    YesNo,
    Number,
    /// None is picked yet, or it is gone.
    Unsaid,
}

/// What the memory of `held` is asked: none where it is no requirement of a memory.
fn remembered(cx: &FormCx, word: &str, held: &Value) -> Option<MemoryAsked> {
    let kind: &str = LearnRequirementKind::Memory.into();
    if cx.row_table.as_deref() != Some(ClassDef::TABLE) || word != kind {
        return None;
    }
    let named = held.get(field_name!(RememberedFirst, memory));
    let memory = named.and_then(Value::as_str);
    let memory = memory.and_then(|word| cx.project.read::<MemoryDef>(word).ok());
    Some(match memory.map(|memory| memory.holds) {
        Some(Remembered::Integer | Remembered::Float) => MemoryAsked::Number,
        Some(Remembered::Boolean) => MemoryAsked::YesNo,
        Some(Remembered::Text) | None => MemoryAsked::Unsaid,
    })
}
