//! Spans that divide a range between them. The last runs round the range's end into the
//! first.

use std::ops::RangeInclusive;

use egui::Color32;

use crate::theme;

/// A span of a range that its fellows divide between them: where it begins, how softly, and its
/// colour.
#[derive(Clone, Debug, PartialEq)]
pub struct Timespan {
    pub from: f32,
    pub eases: f32,
    pub color: Color32,
}

/// The colour the spans give `value` of `range`: each span's own, blending into the next over
/// that one's `eases`, half of it before the next begins and half after.
pub fn color_at(spans: &[Timespan], range: &RangeInclusive<f32>, value: f32) -> Color32 {
    let Some(at) = holding(spans, value) else {
        return theme::RAISED;
    };
    let length = range.end() - range.start();
    let apart = |a: f32, b: f32| (a - b).rem_euclid(length);
    let (before, here, after) = (
        &spans[(at + spans.len() - 1) % spans.len()],
        &spans[at],
        &spans[(at + 1) % spans.len()],
    );
    let (since, until) = (apart(value, here.from), apart(after.from, value));
    if spans.len() == 1 {
        here.color
    } else if since < here.eases / 2.0 {
        blend(before.color, here.color, 0.5 + since / here.eases)
    } else if until < after.eases / 2.0 {
        blend(here.color, after.color, 0.5 - until / after.eases)
    } else {
        here.color
    }
}

/// The span that holds `value`: the last to begin at or before it, or else the last of all,
/// which runs round the range's end.
fn holding(spans: &[Timespan], value: f32) -> Option<usize> {
    spans
        .iter()
        .rposition(|span| span.from <= value)
        .or(spans.len().checked_sub(1))
}

fn blend(from: Color32, to: Color32, along: f32) -> Color32 {
    let along = along.clamp(0.0, 1.0);
    let channel = |from: u8, to: u8| {
        (f32::from(from) + (f32::from(to) - f32::from(from)) * along).round() as u8
    };
    Color32::from_rgb(
        channel(from.r(), to.r()),
        channel(from.g(), to.g()),
        channel(from.b(), to.b()),
    )
}
