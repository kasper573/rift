//! A status's page: what its kinds say of it that it doesn't say itself.

use engine::systems::status::{StatusEffectDef, StatusTypeDef};
use engine::{field, field_names};
use serde_json::Value;

use crate::forms::PageTerms;
use crate::project::Project;

pub(crate) fn terms_of(project: &Project, status: &Value) -> PageTerms {
    let mut terms = PageTerms {
        first: field_names!(
            StatusEffectDef,
            name,
            icon,
            kind,
            description,
            effect,
            pop_colour
        ),
        ..PageTerms::default()
    };
    let words = match status.pointer(field!(StatusEffectDef, kind)) {
        Some(Value::String(one)) => vec![one.as_str()],
        Some(Value::Array(several)) => several.iter().filter_map(Value::as_str).collect(),
        _ => Vec::new(),
    };
    let kinds: Vec<_> = words
        .into_iter()
        .filter_map(|word| project.read::<StatusTypeDef>(word).ok())
        .collect();
    // One harmful kind makes the status harmful.
    let says = kinds.iter().find(|kind| kind.harmful).or(kinds.first());
    if let Some(kind) = says {
        let harmful = if kind.harmful { "yes" } else { "no" };
        terms.holds.insert(
            StatusEffectDef::HARMFUL,
            format!("{harmful}, from {}", kind.name),
        );
        let at = format!("/{}", StatusEffectDef::HARMFUL);
        terms.begins.insert(at, kind.harmful.into());
    }
    terms
}
