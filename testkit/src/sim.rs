use bevy_app::Main;
use bevy_ecs::message::{Message, MessageCursor, MessageRegistry, Messages, message_update_system};
use bevy_ecs::prelude::*;
use bevy_ecs::schedule::{IntoScheduleConfigs, SingleThreadedExecutor, SystemSet};
use bevy_ecs::system::ScheduleSystem;
use bevy_replication::{Replicable, ToClient};
use bevy_time::Time;
use engine::core::content::{Content, ContentFile, ContentId};
use engine::core::jobs::Handoff;
use engine::core::math::Rng;
use engine::core::script::run::FlowRunner;
use engine::core::tick::{self, Planners, Tick};
use engine::core::time::{UnixMillis, UtcHour, WallClock};
use engine::core::units::Seconds;
use engine::core::work::Work;
use engine::systems::history::HistoryNews;
use engine::systems::notification::NotificationSent;
use engine::systems::{
    TICK_HZ, actor, area_state, combat, movement, npc, plug_ins, roster, skill, spawn_scripts, stat,
};

use crate::notices::{self, Notified};

/// A bare world holding a game's content, its clocks, its dice, and what an area's server keeps
/// besides, stepped tick by tick through only the systems a test adds, in the order it adds them,
/// as the server's main schedule, so the server's own stepping of worlds steps it too. Messages
/// last two ticks, as the server's do.
/// A replicated component as the client it is shown to receives it.
pub fn sent<C: Replicable>(shown: &C) -> C {
    bevy_replication::over_the_wire(shown).expect("a component the wire carries whole")
}

pub struct Sim {
    pub world: World,
    steps: usize,
    /// The part of a millisecond the wall clock has yet to move on by: it keeps whole
    /// milliseconds, and a tick is not a whole number of them.
    owed: f64,
}

#[derive(SystemSet, Clone, Copy, Debug, PartialEq, Eq, Hash)]
struct Step(usize);

impl Sim {
    /// The game the sim plays, which words what its lines name.
    pub fn content(&self) -> &Content {
        self.world.resource::<Content>()
    }

    pub fn new(content: Content) -> Sim {
        // The systems a test adds hand work to bevy's pools, which a game's app makes as it
        // starts.
        bevy_app::TaskPoolOptions::default().create_default_pools();
        let mut world = World::new();
        world.insert_resource(Rng::new(drawn_seed()));
        world.insert_resource(Handoff::NextFrame);
        world.init_resource::<Work>();
        world.insert_resource(Time::<()>::default());
        world.insert_resource(WallClock {
            now: UnixMillis(0),
            reset: UtcHour::MIDNIGHT,
        });
        plug_ins(&mut world);
        area_state(&mut world, &content);
        MessageRegistry::register_message::<ToClient<NotificationSent>>(&mut world);
        MessageRegistry::register_message::<ToClient<HistoryNews>>(&mut world);
        world.init_resource::<Notified>();
        let mut schedule = Schedule::new(Main);
        schedule.set_executor(SingleThreadedExecutor::new());
        schedule.add_systems(
            (advance_time, notices::collect, message_update_system)
                .chain()
                .in_set(Step(0)),
        );
        world.add_schedule(schedule);
        Sim {
            world,
            steps: 0,
            owed: 0.0,
        }
    }

    /// The file of `Row`'s type the test declared as `name`.
    pub fn id<Row: ContentFile>(&self, name: &str) -> ContentId<Row> {
        let path = crate::path(Row::TABLE, name);
        self.world
            .resource::<Content>()
            .by_path::<Row>(&path)
            .unwrap_or_else(|| panic!("the test game has no {} `{path}`", Row::TABLE))
    }

    /// Runs `systems` every tick, one after another in the order given, after those added before.
    pub fn add<M>(&mut self, systems: impl IntoScheduleConfigs<ScheduleSystem, M>) -> &mut Sim {
        let previous = Step(self.steps);
        self.steps += 1;
        let step = Step(self.steps);
        self.world.schedule_scope(Main, |_, schedule| {
            schedule.configure_sets(step.after(previous));
            schedule.add_systems(systems.chain().in_set(step));
        });
        self
    }

    /// Runs `planners` every tick as the server does: every plan made at once from the world as
    /// the tick found it, then written in the order given. The first call places that step after
    /// the systems added before it; planners of later calls join the same step.
    pub fn plan(&mut self, planners: impl Planners) -> &mut Sim {
        if !self.world.contains_resource::<Tick>() {
            self.world.init_resource::<Tick>();
            self.add(tick::run);
        }
        self.world.resource_mut::<Tick>().add(planners);
        self
    }

    pub fn plays_fights(&mut self) -> &mut Sim {
        self.plan((
            skill::using::StepSkillUses::default(),
            roster::ListRoster::default(),
            npc::ApproachWatchers::default(),
            FlowRunner::default(),
            npc::body::DriveBodies::default(),
            movement::AdvanceWalks::default(),
            stat::SettleVitals::default(),
            actor::SettleActions::default(),
        ))
        .add(combat::defeats);
        spawn_scripts(&mut self.world);
        self
    }

    /// Lets the world carry messages of `M`, as an app that adds them does.
    pub fn message<M: Message>(&mut self) -> &mut Sim {
        if !self.world.contains_resource::<Messages<M>>() {
            MessageRegistry::register_message::<M>(&mut self.world);
        }
        self
    }

    /// Every message of `M` the cursor hasn't seen, of those still held.
    pub fn read<M: Message + Clone>(&mut self, cursor: &mut MessageCursor<M>) -> Vec<M> {
        self.message::<M>();
        let messages = self.world.resource::<Messages<M>>();
        cursor.read(messages).cloned().collect()
    }

    /// One tick: the wall clock moves on by the server's tick, then every added system runs
    /// once, the world's time moving on with them.
    pub fn tick(&mut self) {
        self.owed += TICK_HZ.period().as_secs_f64() * 1000.0;
        let whole = self.owed.floor();
        self.owed -= whole;
        let mut clock = self.world.resource_mut::<WallClock>();
        clock.now = UnixMillis(clock.now.0 + whole as u64);
        self.world.run_schedule(Main);
    }

    /// Ticks until `done` holds, however long the threads the world hands work to take: what a
    /// test waits for is a state, so how it ends never depends on how fast the machine is. A wait
    /// that never ends is a hang the test run's own limit stops.
    pub fn tick_until(&mut self, mut done: impl FnMut(&mut World) -> bool) {
        while !done(&mut self.world) {
            self.tick();
        }
    }

    /// Ticks for up to `seconds` until `done` holds, and tells whether it did.
    pub fn run_until(&mut self, seconds: f32, mut done: impl FnMut(&mut World) -> bool) -> bool {
        let ticks = (seconds * TICK_HZ.0).ceil() as usize;
        for _ in 0..ticks {
            if done(&mut self.world) {
                return true;
            }
            self.tick();
        }
        done(&mut self.world)
    }

    pub fn run(&mut self, seconds: f32) {
        self.run_until(seconds, |_| false);
    }

    /// The wall clock jumps `seconds` ahead, as it does over a stretch nobody plays through, and
    /// the world catches up for half a second.
    pub fn later(&mut self, seconds: f32) {
        let mut clock = self.world.resource_mut::<WallClock>();
        clock.now = clock.now.after(Seconds(seconds));
        self.run(0.5);
    }
}

fn advance_time(mut time: ResMut<Time>) {
    time.advance_by(TICK_HZ.period());
}

// Tests hold on any seed: the one drawn shows in a failing test's output, to play it out again.
pub fn drawn_seed() -> u64 {
    let seed = Rng::random_seed();
    eprintln!("rng seed {seed}");
    seed
}
