use engine::core::units::Seconds;
use ui::controls;
use ui::egui::Ui;
use ui::face;
use ui::input::NumberField;

const LONGEST_DELAY: Seconds = Seconds(60.0);
const DELAY_WIDTH: f32 = 64.0;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Rounds {
    pub looped: bool,
    pub delay: Seconds,
}

impl Default for Rounds {
    fn default() -> Rounds {
        Rounds {
            looped: true,
            delay: Seconds(1.0),
        }
    }
}

impl Rounds {
    pub(crate) fn options(&mut self, ui: &mut Ui) {
        controls::toggle(ui, "Loop", &mut self.looped);
        ui.add_enabled_ui(self.looped, |ui| {
            ui.label(face::small("Delay"));
            NumberField::new("delay", &mut self.delay.0)
                .range(0.0..=LONGEST_DELAY.0)
                .unit("s")
                .width(DELAY_WIDTH)
                .show(ui);
        });
    }

    pub(crate) fn begins_again(self, over_for: Seconds) -> bool {
        self.looped && over_for >= self.delay
    }

    /// With no delay a round goes over into the next without a break, as the game repeats it.
    pub(crate) fn unbroken(self) -> bool {
        self.looped && self.delay <= Seconds(0.0)
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Round {
    pub number: u64,
    pub age: Seconds,
    unbroken: bool,
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct RoundTakes {
    pub lasts: Seconds,
    pub ends: Seconds,
}

impl RoundTakes {
    pub fn just(lasts: Seconds) -> RoundTakes {
        RoundTakes { lasts, ends: lasts }
    }
}

impl Round {
    pub(crate) fn begin(&mut self, age: Seconds) {
        self.number += 1;
        self.age = age;
    }

    pub(crate) fn advance(&mut self, rounds: Rounds, takes: RoundTakes, dt: Seconds) {
        let unbroken = rounds.unbroken();
        if self.unbroken && !unbroken {
            self.age = self.within(takes.lasts);
        }
        self.unbroken = unbroken;
        self.age += dt;
        if !unbroken && rounds.begins_again(self.age - takes.ends) {
            self.begin(Seconds(0.0));
        }
    }

    pub(crate) fn within(self, lasts: Seconds) -> Seconds {
        if self.unbroken {
            Seconds(self.age.0.rem_euclid(lasts.0.max(f32::EPSILON)))
        } else {
            Seconds(self.age.0.min(lasts.0))
        }
    }

    pub(crate) fn apart(self) -> Option<u64> {
        (!self.unbroken).then_some(self.number)
    }

    pub(crate) fn is_held_at_its_end(self, rounds: Rounds, takes: RoundTakes) -> bool {
        !rounds.looped && self.age >= takes.ends
    }
}
