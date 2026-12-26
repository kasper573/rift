use std::ops::RangeInclusive;
use ui::egui::{Align, Layout, Ui, Vec2};
use ui::input::SliderField;
use ui::{controls, field, theme};

use engine::core::audio::playback::{SfxDef, SfxScalar};

const END_WORDS: f32 = 60.0;

/// A field that tunes how a sound plays, and as far as the editor lets it go: twice the clip's
/// level, or an octave either way, is as far as a mix needs.
#[derive(Debug)]
pub struct SfxTuneField {
    pub name: &'static str,
    pub range: RangeInclusive<f32>,
    pub of: fn(&mut SfxDef) -> &mut SfxScalar,
}

pub(crate) const SFX_TUNE_FIELDS: [SfxTuneField; 2] = [
    SfxTuneField {
        name: "volume",
        range: RangeInclusive::new(0.0, 2.0),
        of: |sound| &mut sound.volume,
    },
    SfxTuneField {
        name: "pitch",
        range: RangeInclusive::new(0.5, 2.0),
        of: |sound| &mut sound.pitch,
    },
];

pub(crate) fn sfx_tune_field(name: &str) -> Option<&'static SfxTuneField> {
    SFX_TUNE_FIELDS.iter().find(|field| field.name == name)
}

/// A value fixed or drawn at random from a span, each end on a slider within `range`. Values
/// outside it that the file already holds stay as they are until moved.
pub(crate) fn scalar(
    ui: &mut Ui,
    name: &str,
    scalar: &mut SfxScalar,
    range: &RangeInclusive<f32>,
) -> bool {
    let mut changed = false;
    ui.horizontal(|ui| {
        let random = matches!(scalar, SfxScalar::Random(_));
        let mut to = random;
        let title = |random| if random { "at random" } else { "fixed" };
        if field::kind_of(ui, name, &[false, true], title, &mut to).1 {
            let at = middle(scalar);
            *scalar = if to {
                SfxScalar::Random([at, at])
            } else {
                SfxScalar::Fixed(at)
            };
            changed = true;
        }
        if let SfxScalar::Fixed(value) = scalar {
            changed |= slider(ui, (name, "fixed"), value, range);
        }
    });
    if let SfxScalar::Random([least, most]) = scalar {
        if end(ui, (name, "Lowest"), least, range) {
            *most = most.max(*least);
            changed = true;
        }
        if end(ui, (name, "Highest"), most, range) {
            *least = least.min(*most);
            changed = true;
        }
    }
    changed
}

/// One end of a span, on a line of its own.
fn end(
    ui: &mut Ui,
    (name, word): (&str, &str),
    value: &mut f32,
    range: &RangeInclusive<f32>,
) -> bool {
    ui.horizontal(|ui| {
        let size = Vec2::new(END_WORDS, controls::CONTROL_HEIGHT);
        ui.allocate_ui_with_layout(size, Layout::left_to_right(Align::Center), |ui| {
            ui.set_min_width(END_WORDS);
            ui.label(theme::muted(word));
        });
        slider(ui, (name, word), value, range)
    })
    .inner
}

fn slider(ui: &mut Ui, name: (&str, &str), value: &mut f32, range: &RangeInclusive<f32>) -> bool {
    SliderField::new(name, value, range.clone()).show(ui)
}

fn middle(scalar: &SfxScalar) -> f32 {
    match *scalar {
        SfxScalar::Fixed(value) => value,
        SfxScalar::Random([min, max]) => (min + max) / 2.0,
    }
}
