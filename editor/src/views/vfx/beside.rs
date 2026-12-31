//! An effect played over and over beside the box that picks it, until a press elsewhere or as long as
//! the box is in sight.

use engine::core::units::Seconds;
use engine::core::vfx::render::VfxPreview;
use engine::core::vfx::{VfxDef, VfxId, VfxParams};
use engine::systems::actor::BodyDef;
use ui::egui::{Context, Id, LayerId, Popup, PopupCloseBehavior, Rect, Ui};
use ui::glyph::{self, Mark};
use ui::{field, theme};

use super::preview::PlayedOnKind;
use crate::app::Editor;
use crate::row_form::preview::starting_body;
use crate::shown;
use crate::stage::{self, PosedVfx};
use crate::views::area::viewport::EffectRound;
use crate::views::not_shown;
use crate::views::rounds::{Round, RoundTakes};

const WIDTH: f32 = 320.0;

#[derive(Default)]
pub(crate) struct PlayedBeside(Option<Playing>);

struct Playing {
    /// The button that plays it.
    button: Id,
    effect: String,
    /// When it began, which tells one press of a button from the next.
    since: f64,
    round: Round,
    /// Where the button was drawn this pass.
    at: Option<Rect>,
}

impl PlayedBeside {
    /// The triangle that plays the effect at `effect`, or ends it while it plays.
    pub fn button(&mut self, ui: &mut Ui, id: Id, effect: &str, said: &str) {
        let button = glyph::button(ui, Mark::Play, 22.0, theme::MUTED, said);
        let its = |playing: &&mut Playing| playing.button == id && playing.effect == effect;
        if button.clicked() && self.0.as_mut().filter(its).is_none() {
            self.0 = Some(Playing {
                button: id,
                effect: effect.to_owned(),
                since: ui.input(|input| input.time),
                round: Round::default(),
                at: None,
            });
        } else if button.clicked() {
            self.0 = None;
        }
        if let Some(playing) = self.0.as_mut().filter(its) {
            playing.at = Some(button.rect);
        }
    }

    /// Plays the effect whose button was pressed. To be called after everything that may draw one.
    pub fn show(editor: &mut Editor, ctx: &Context) {
        let Some(mut playing) = editor.form.played.0.take() else {
            return;
        };
        let Some(at) = playing.at.take() else {
            return;
        };
        let mut open = true;
        let id = Id::new(("played beside", playing.button, playing.since.to_bits()));
        let shown = Popup::new(id, ctx.clone(), at, LayerId::background())
            .open_bool(&mut open)
            .close_behavior(PopupCloseBehavior::CloseOnClickOutside)
            .width(WIDTH)
            .show(|ui| play(editor, ui, &mut playing));
        if let Some(shown) = shown {
            shown::cover(ctx, shown.response.rect);
        }
        if open {
            editor.form.played.0 = Some(playing);
        }
    }
}

fn play(editor: &mut Editor, ui: &mut Ui, playing: &mut Playing) {
    ui.set_width(WIDTH);
    ui.label(theme::strong(editor.name_of(&playing.effect)));
    let found = editor.loaded().and_then(|content| {
        let effect: VfxId = content.by_path::<VfxDef>(&playing.effect)?;
        Some((content, effect))
    });
    let Some((content, effect)) = found else {
        let size = crate::stage::size(ui);
        not_shown(editor, ui, &playing.effect, size);
        return;
    };
    let def = effect.get(&content);
    let Some(on) = PlayedOnKind::fitting(def).first().copied() else {
        field::refusal(ui, "No one thing takes all of its layers");
        return;
    };
    let model = content.by_path::<BodyDef>(&starting_body(&content));
    let (mut posed, played, _) = on.pose(&content, model, Default::default());
    let takes = RoundTakes {
        lasts: def.lasts,
        ends: def.ends(),
    };
    let dt = Seconds(ui.input(|input| input.stable_dt));
    playing
        .round
        .advance(editor.views.toggles.rounds, takes, dt);
    posed.vfx = Some(PosedVfx {
        effect,
        preview: VfxPreview::default(),
        on: played,
        inside: def.on_actors_inside,
        params: VfxParams::default(),
        at: playing.round.age,
        round: playing.round.apart().map(|number| EffectRound {
            number,
            ends: takes.ends,
        }),
    });
    let stage = format!("played beside/{}", playing.effect);
    stage::show_seen_from(editor, ui, &stage, posed, on.camera());
    ui.horizontal(|ui| editor.views.toggles.rounds.options(ui));
}
