use engine::core::units::Seconds;

/// How long a preview stands at the end of a round before the next begins.
pub const REST: Seconds = Seconds(1.0);

/// The round a preview is in, and how far into it.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Round {
    pub number: u64,
    pub age: Seconds,
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct RoundTakes {
    pub lasts: Seconds,
    /// When the last of what lingers from it is gone.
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

    pub(crate) fn advance(&mut self, takes: RoundTakes, dt: Seconds) {
        self.age += dt;
        if self.age - takes.ends >= REST {
            self.begin(Seconds(0.0));
        }
    }

    pub(crate) fn within(self, lasts: Seconds) -> Seconds {
        Seconds(self.age.0.min(lasts.0))
    }
}
