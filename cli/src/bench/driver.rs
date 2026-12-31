//! Plays a scenario's script on a game client as a player would: every input goes in through
//! the X server and is confirmed through the probe's input counters before the next, targets in
//! the interface come from the probe's `ui` rects, targets in the world are projected through the
//! view the probe reports, and the camera is steered through the game's own bindings. The frames
//! come from the client's own clock, read from the probe's ring every few seconds, so the pace of
//! the input only paces the script.

use std::fs::File;
use std::io::Write;
use std::path::Path;
use std::time::{Duration, Instant};

use engine::core::content::{Content, ContentId};
use engine::core::math::{Offset, Pos, Size};
use engine::core::render::transition::ScreenTransitionPhase;
use engine::core::units::{
    Bytes, Degrees, MeterPos, Meters, Radians, Seconds, Storey, StoreyPos, WindowPx,
};
use engine::core::work::wait_for;
use engine::systems::area::{self, Place};
use engine::systems::input::camera::DRAG_TURN;
use engine::systems::input::map::{InputAction, InputBinding, InputMap, KeyModifiers, WheelTurn};
use engine::systems::input::scope::InputScope;
use engine::systems::player::test_character::TestCharacterDef;
use engine::systems::probe::{
    ProbeFrameQuestion, ProbeFrames, ProbeGlance, ProbeInputSeen, ProbeMeasures, ProbeShown,
    ProbeSnapshot, ProbeUiElement, ProbeView,
};
use engine::systems::settings::Placed;
use engine::systems::staging::Staging;

use super::frames::Window;
use super::hands::{self, BUDGET, Driven, Failure};
use super::places::PUT_DOWN_WITHIN;
use super::playtest::Playtest;
use super::scenario::{Button, CameraOp, Cond, Scenario, Step};
use crate::render::VideoPreset;
use crate::server::Freeing;

/// A game client on a server, played through its window.
pub struct Driver {
    play: Playtest,
    inputs: InputMap,
    seen: ProbeInputSeen,
    cursor: Option<Pos<WindowPx>>,
    last_click: Option<Pos<WindowPx>>,
    frame: u32,
    screen: Option<Size<WindowPx>>,
    measuring: Option<Measuring>,
    steps: File,
    /// Whether the client times every run of its systems through what is measured.
    systems: bool,
}

impl Driver {
    /// A client on a server of its own, its profile kept under `profile` as [`Playtest::start`]
    /// keeps it, every step it is put through noted in the log at `steps`, which a run's drivers
    /// share. Its frames count from its first, for [`Driver::opened`]. It times every run of its
    /// systems through what is measured where `systems` asks, which costs the frames measured.
    pub fn start(
        game: &Path,
        content: &Content,
        character: Option<ContentId<TestCharacterDef>>,
        video: VideoPreset,
        profile: &Path,
        steps: &Path,
        systems: bool,
    ) -> Result<Driver, Failure> {
        let play = Playtest::start(
            game,
            content,
            character,
            video.preferences(),
            profile,
            Freeing::AsShipped,
        )
        .map_err(Failure::Crashed)?;
        let steps = File::options()
            .append(true)
            .create(true)
            .open(steps)
            .map_err(|error| Failure::Harness(format!("{}: {error}", steps.display())))?;
        let mut driver = Driver {
            play,
            inputs: InputMap::new(content),
            seen: ProbeInputSeen::default(),
            cursor: None,
            last_click: None,
            frame: 0,
            screen: None,
            measuring: None,
            steps,
            systems,
        };
        if systems {
            driver.measures(true)?;
        }
        let arrived = hands::wait_for(
            &mut driver,
            "the player in the world or at character select",
            LONG,
            |snapshot| {
                if in_world(snapshot) {
                    Some(Some(snapshot.frame))
                } else {
                    enterable(snapshot).then_some(None)
                }
            },
        )?;
        let entered = match arrived {
            Some(frame) => frame,
            None => {
                driver.act(InputAction::PickChoice)?;
                hands::wait_for(&mut driver, "the player in the world", LONG, |snapshot| {
                    in_world(snapshot).then_some(snapshot.frame)
                })?
            }
        };
        driver.measuring = Some(Measuring::since(entered));
        Ok(driver)
    }

    /// The frames from the player's entry into the world until all their view shows stands where
    /// they arrived, and how long the client took from its start until then. The screens before
    /// the entry, signing in and loading the content, frame slowly on purpose, so the frames leave
    /// them out.
    pub fn opened(&mut self) -> Result<(Window, Seconds), Failure> {
        let outcome = hands::wait_for(self, "the view to stand", LONG, |snapshot| {
            snapshot.shown_whole.map(|_| ())
        });
        let opening = Seconds(self.play.launched.elapsed().as_secs_f32());
        let measured = self.read_frames(true);
        let mut measuring = self.measuring.take().expect("measuring the opening");
        outcome?;
        measured?;
        measuring.window.note_measures(self.measures(false)?, 0);
        Ok((measuring.window, opening))
    }

    /// What the client measured of itself since it was last asked, every run of its systems
    /// timed from now on where `systems` asks.
    fn measures(&mut self, systems: bool) -> Result<ProbeMeasures, Failure> {
        let answer = self.play.ask(&ProbeFrameQuestion::Measures { systems });
        answer.map_err(|problem| self.died_or(problem))
    }

    /// Ends the client before another starts, so the two never draw at once.
    pub fn end(&mut self) {
        self.play.end();
    }

    /// What the client holds in memory and on the GPU.
    pub fn memory(&mut self) -> Result<Held, Failure> {
        Ok(Held {
            client: self.play.client_memory(),
            gpu: self.snapshot()?.gpu_memory,
        })
    }

    pub fn adapter(&mut self) -> Result<Option<String>, Failure> {
        Ok(self.snapshot()?.adapter)
    }

    pub fn screen(&mut self) -> Result<Size<WindowPx>, Failure> {
        let snapshot = self.snapshot()?;
        snapshot
            .screen
            .ok_or_else(|| Failure::Harness("the client reports no screen".to_owned()))
    }

    /// Where the server the client plays on takes requests.
    pub fn server_url(&self) -> String {
        self.play.server_url()
    }

    /// Stages, sets up, and plays `scenario`, measuring its script, with nothing left open over
    /// the world by the scenario before, and the scene staged standing before the setup plays.
    pub fn run(&mut self, scenario: &Scenario) -> Result<Window, Failure> {
        self.set_scene(&scenario.name, &scenario.stage, &scenario.setup)?;
        let noted = self.measures(self.systems)?.timeline.stretches.len();
        let start = self.snapshot()?.frame;
        self.measuring = Some(Measuring::since(start));
        let outcome = self.play_script(scenario);
        let measuring = self.measuring.take().expect("measuring");
        outcome?;
        let mut window = measuring.window.after_warm_up(scenario.warm_up);
        window.note_measures(self.measures(false)?, noted);
        Ok(window)
    }

    /// Stages `stage` and plays `setup`, with nothing left open over the world by the scene
    /// before, and each place staged standing, its day and weather as the server runs them,
    /// before the setup plays: what a scene before held stays held until restored, and would
    /// play on into this one. Whatever was being measured before is dropped.
    pub fn set_scene(
        &mut self,
        name: &str,
        stage: &[Staging],
        setup: &[Step],
    ) -> Result<(), Failure> {
        self.measuring = None;
        self.note(&format!("=== {name}"));
        self.step_out()?;
        for staging in stage {
            match staging {
                Staging::Place { place } => self.place(*place)?,
                _ => self.stage(staging)?,
            }
        }
        for step in setup {
            self.step(step)?;
        }
        Ok(())
    }

    /// Stages the player at `place` and waits until the client shows them put there and held as
    /// arriving no longer, with the place standing, then restores what the scene before held.
    /// Standing at the place doesn't tell the arrival: a player staged where they already stand
    /// is there before their client hears of it, and the hold of their arrival would then land
    /// on whatever the scene does next.
    fn place(&mut self, place: Place) -> Result<(), Failure> {
        let before = self.snapshot()?;
        let was = (before.sight.area, before.sight.me.map(|me| me.jumps));
        self.stage(&Staging::Place { place })?;
        hands::wait_for(
            self,
            "the player put at the staged place",
            LONG,
            move |snapshot| {
                let me = snapshot.sight.me.as_ref()?;
                ((snapshot.sight.area, Some(me.jumps)) != was && !me.locked).then_some(())
            },
        )?;
        self.wait(&Cond::Arrived(place))?;
        self.wait(&Cond::Stood)?;
        self.stage(&Staging::Restore)
    }

    /// Plays the script over and over until the scenario's duration has passed, then through to
    /// its end.
    fn play_script(&mut self, scenario: &Scenario) -> Result<(), Failure> {
        let began = Instant::now();
        loop {
            for step in &scenario.script {
                self.step(step)?;
            }
            self.read_frames(true)?;
            if began.elapsed().as_secs_f32() >= scenario.duration.0 {
                return Ok(());
            }
        }
    }

    /// Walks to `to`, until the player rests there. Someone on the way may stop them to talk, whom
    /// they leave to walk on.
    fn walk_to(&mut self, to: Pos<Meters>) -> Result<(), Failure> {
        loop {
            self.set_off(to)?;
            self.come_to_rest()?;
            if self.snapshot()?.stage.is_none() {
                return Ok(());
            }
            self.note("stopped on the way to talk");
            self.step_out()?;
        }
    }

    /// Stages a walk to `to` and waits for the player to set off, or be stopped to talk.
    fn set_off(&mut self, to: Pos<Meters>) -> Result<(), Failure> {
        self.stage(&Staging::Walk {
            to,
            storey: Storey::GROUND,
        })?;
        let from = self.me_at()?;
        if from.distance(to) <= STILL_WITHIN {
            return Ok(());
        }
        hands::wait_for(self, "the player to set off", BUDGET, |snapshot| {
            let me = snapshot.sight.me.as_ref()?;
            (me.at.distance(from) > STILL_WITHIN || snapshot.stage.is_some()).then_some(())
        })
    }

    fn come_to_rest(&mut self) -> Result<(), Failure> {
        let mut last: Option<(Pos<Meters>, Instant)> = None;
        let mut rested_at: Option<u32> = None;
        hands::wait_for(self, "the player to come to rest", LONG, move |snapshot| {
            let me = snapshot.sight.me.as_ref()?;
            if me.resting {
                let since = *rested_at.get_or_insert(snapshot.frame);
                return (snapshot.frame >= since + REST_FRAMES).then_some(());
            }
            rested_at = None;
            match last {
                Some((at, since)) if at.distance(me.at) < STILL_WITHIN => {
                    (since.elapsed() > BUDGET).then_some(())
                }
                _ => {
                    last = Some((me.at, Instant::now()));
                    None
                }
            }
        })?;
        let me = self.snapshot()?.sight.me;
        if me.is_some_and(|me| !me.resting) {
            return Err(Failure::Harness(
                "the player stopped moving without coming to rest".to_owned(),
            ));
        }
        Ok(())
    }

    fn me_at(&mut self) -> Result<Pos<Meters>, Failure> {
        self.snapshot()?
            .sight
            .me
            .map(|me| me.at)
            .ok_or_else(|| Failure::Harness("the player is not in the world".to_owned()))
    }

    /// Asks the server to stage `staging`, asking again for a while when it can't yet: what a
    /// scene needs may still be waking up around a player who just arrived, or someone may have
    /// stopped them to talk, whom they leave.
    fn stage(&mut self, staging: &Staging) -> Result<(), Failure> {
        self.note(&format!("stage {staging:?}"));
        let since = Instant::now();
        loop {
            match self.play.stage(staging) {
                Ok(()) => return Ok(()),
                Err(problem) if since.elapsed() < BUDGET => {
                    self.check_alive()?;
                    std::thread::sleep(STAGE_RETRY);
                    self.note(&format!("the server didn't stage it yet: {problem}"));
                    if self.snapshot()?.stage.is_some() {
                        self.step_out()?;
                    }
                }
                Err(problem) => {
                    return Err(Failure::Harness(format!(
                        "the server didn't stage {staging:?}: {problem}"
                    )));
                }
            }
        }
    }

    /// Notes that the view is about to take in a new place or a new window, which the scenery
    /// then stands anew: the frames until it stands are timed, not faulted for what is missing.
    /// A failure to stand, told what still stands and what is on its way.
    fn explain_standing(&mut self, failure: Failure) -> Failure {
        match (failure, self.snapshot()) {
            (Failure::Harness(why), Ok(snapshot)) => Failure::Harness(format!(
                "{why}: {} sceneries standing, on its way: {}",
                snapshot.sceneries_standing, snapshot.on_its_way
            )),
            (failure, _) => failure,
        }
    }

    /// Times an arrival from frame `since`, the one the view began to move on in: a frame the
    /// client reported then, as the frames read last may be a while behind it.
    fn arriving(&mut self, since: u32) {
        if let Some(measuring) = &mut self.measuring {
            measuring.arrival_since = Some(since);
        }
    }

    fn step(&mut self, step: &Step) -> Result<(), Failure> {
        match step {
            Step::Wheel(lines) => {
                hands::wheel(self, *lines)?;
            }
            Step::Key(action) => {
                self.act(*action)?;
            }
            Step::Type(text) => hands::type_text(self, text)?,
            Step::Wait(cond) => self.wait(cond)?,
            Step::Repeat { times, steps } => {
                for _ in 0..*times {
                    for step in steps {
                        self.step(step)?;
                    }
                }
            }
            Step::SweepInterface => {
                let snapshot = self.snapshot()?;
                let through: Vec<Pos<WindowPx>> = snapshot
                    .ui
                    .iter()
                    .filter(|element| !element.in_world)
                    .map(|element| element.rect.center())
                    .collect();
                if !through.is_empty() {
                    hands::sweep(self, &through)?;
                }
            }
            Step::HoverField => {
                let element = self.find_field()?;
                hands::move_pointer(self, element.rect.center())?;
            }
            Step::DragWindows => self.drag_windows()?,
            Step::DragItems => {
                let slots = self.slots()?;
                if let [first, second, ..] = slots[..] {
                    let (button, held) = self.mouse_binding(InputAction::CarryItem)?;
                    hands::drag(self, button, &held, first, second)?;
                } else {
                    self.note("no two item slots to drag between");
                }
            }
            Step::SlotOptions => {
                let slots = self.slots()?;
                if let Some(&slot) = slots.first() {
                    let (button, held) = self.mouse_binding(InputAction::SlotOptions)?;
                    hands::move_pointer(self, slot)?;
                    hands::hold(self, &held, |driver| {
                        hands::click(driver, button, 1).map(drop)
                    })?;
                    self.wait(&Cond::Settled)?;
                } else {
                    self.note("no item slot to open the options of");
                }
            }
            Step::LeaveAll => self.step_out()?,
            Step::Camera(op) => self.camera(*op)?,
            Step::Stage(staging) => match staging {
                Staging::Place { .. } => {
                    let now = self.snapshot()?.frame;
                    self.arriving(now);
                    self.stage(staging)?;
                }
                _ => self.stage(staging)?,
            },
            Step::WalkTo(to) => self.walk_to(*to)?,
            Step::StayUntilStood => {
                let now = self.snapshot()?.frame;
                self.arriving(now);
                self.wait(&Cond::Stood)?;
            }
            Step::BrowseMap => self.browse_map()?,
            Step::CrossWarp => {
                let snapshot = self.snapshot()?;
                let me = snapshot
                    .sight
                    .me
                    .as_ref()
                    .ok_or_else(|| Failure::Harness("the player is not in the world".to_owned()))?
                    .at;
                let warp = snapshot
                    .sight
                    .warps
                    .iter()
                    .min_by(|a, b| a.at.distance(me).0.total_cmp(&b.at.distance(me).0))
                    .cloned()
                    .ok_or_else(|| Failure::Harness("the client shows no warp".to_owned()))?;
                let to = warp.to;
                self.stage(&Staging::Walk {
                    to: warp.at,
                    storey: Storey::GROUND,
                })?;
                let taken =
                    hands::wait_for(self, "the warp to take the player", LONG, |snapshot| {
                        (snapshot.transition != ScreenTransitionPhase::Idle
                            || snapshot.sight.area == Some(to))
                        .then_some(snapshot.frame)
                    })?;
                self.arriving(taken);
                hands::wait_for(self, "the warp to lead on", LONG, move |snapshot| {
                    (snapshot.sight.area == Some(to)
                        && snapshot.sight.me.is_some()
                        && snapshot.transition == ScreenTransitionPhase::Idle)
                        .then_some(())
                })?;
            }
        }
        Ok(())
    }

    /// Never a press more than it takes: from the world with nothing to step out of, the same
    /// press would open the menu.
    fn step_out(&mut self) -> Result<(), Failure> {
        for _ in 0..STEPS_OUT {
            let snapshot = self.snapshot()?;
            let out = snapshot.scope == InputScope::World
                && snapshot.item_card.is_none()
                && snapshot.skill_card.is_none();
            if out {
                return Ok(());
            }
            self.act(InputAction::Dismiss)?;
            if snapshot.scope == InputScope::Conversation {
                self.left_talk(&snapshot)?;
            }
            self.wait(&Cond::Settled)?;
        }
        Err(Failure::Harness(format!(
            "the player is still not out in the world after {STEPS_OUT} steps out"
        )))
    }

    /// Waits for a step out of the conversation `before` shows to have closed it, or the window
    /// that stood in front of it. The server ends a conversation, and until it has, another step
    /// out would be taken as one out of the world.
    fn left_talk(&mut self, before: &ProbeSnapshot) -> Result<(), Failure> {
        let up = |snapshot: &ProbeSnapshot| -> Vec<Placed> {
            snapshot.windows.iter().map(|shown| shown.window).collect()
        };
        let stood = up(before);
        hands::wait_for(
            self,
            "the conversation to be left",
            BUDGET,
            move |snapshot| (snapshot.stage.is_none() || up(snapshot) != stood).then_some(()),
        )
    }

    /// The field that takes typing, shown and in reach of the pointer: where no window shows
    /// it, each is scrolled down a little at a time until one does.
    fn find_field(&mut self) -> Result<ProbeUiElement, Failure> {
        self.wait(&Cond::Settled)?;
        for _ in 0..SCROLL_TRIES {
            let snapshot = self.snapshot()?;
            if let Some(element) = shown_field(&snapshot) {
                return Ok(element);
            }
            for cover in snapshot.covered {
                hands::move_pointer(self, cover.center())?;
                hands::wheel(self, SCROLL_LINES)?;
            }
            self.wait(&Cond::Settled)?;
        }
        Err(Failure::Harness(
            "the interface never showed a field to type in".to_owned(),
        ))
    }

    /// Every slot of the interface showing an item, as the slot's picture.
    fn slots(&mut self) -> Result<Vec<Pos<WindowPx>>, Failure> {
        let snapshot = self.snapshot()?;
        Ok(snapshot
            .ui
            .iter()
            .filter(|element| {
                element.image.is_some() && !element.in_world && !element.click_through
            })
            .map(|element| element.rect.center())
            .collect())
    }

    /// Drags every piece of the interface by its handle a little way across the screen and back.
    fn drag_windows(&mut self) -> Result<(), Failure> {
        let snapshot = self.snapshot()?;
        let screen = snapshot
            .screen
            .ok_or_else(|| Failure::Harness("the client reports no screen".to_owned()))?;
        let mut titles = Vec::new();
        for cover in &snapshot.covered {
            let title = snapshot
                .ui
                .iter()
                .filter(|element| {
                    !element.in_world
                        && !element.editable
                        && !element.button
                        && element.text.is_some()
                        && cover.contains(element.rect.center())
                })
                .min_by(|a, b| a.rect.min().y.total_cmp(&b.rect.min().y));
            if let Some(title) = title {
                titles.push(title.rect.center());
            }
        }
        for from in titles {
            let to = Pos::new(
                (from.x + WINDOW_DRAG).min(screen.width - 2.0),
                (from.y + WINDOW_DRAG).min(screen.height - 2.0),
            );
            hands::drag(self, Button::Left, &KeyModifiers::NONE, from, to)?;
            hands::drag(self, Button::Left, &KeyModifiers::NONE, to, from)?;
        }
        Ok(())
    }

    pub fn wait(&mut self, cond: &Cond) -> Result<(), Failure> {
        match cond {
            Cond::Seconds(seconds) => {
                let until = Instant::now() + Duration::from_secs_f32(seconds.0);
                self.idle_until(|_| Instant::now() >= until, LONG)
            }
            Cond::Arrived(place) => {
                let place = *place;
                let (mut covered, mut revealed) = (false, None);
                let revealed = hands::wait_for(self, "the arrival", LONG, move |snapshot| {
                    let here = snapshot.sight.area == Some(place.area)
                        && snapshot
                            .sight
                            .me
                            .as_ref()
                            .is_some_and(|me| me.at.distance(place.at) <= PUT_DOWN_WITHIN);
                    let shown = match snapshot.transition {
                        ScreenTransitionPhase::Out | ScreenTransitionPhase::Hold => {
                            covered = true;
                            false
                        }
                        ScreenTransitionPhase::In | ScreenTransitionPhase::Idle => covered,
                    };
                    if let Some(whole) = snapshot.shown_whole.filter(|_| here && shown) {
                        revealed.get_or_insert(whole);
                    }
                    (here && snapshot.transition == ScreenTransitionPhase::Idle).then_some(revealed)
                })?;
                if let Some(measuring) = &mut self.measuring
                    && measuring.arrival_since.is_some()
                {
                    measuring.revealed = revealed;
                }
                Ok(())
            }
            Cond::Stood => {
                let seen = hands::wait_for(self, "the scenery to stand", LONG, |snapshot| {
                    (!snapshot.scenery_standing).then_some(snapshot.frame)
                })
                .map_err(|failure| self.explain_standing(failure))?;
                if let Some(measuring) = &mut self.measuring
                    && let Some(since) = measuring.arrival_since.take()
                {
                    let stood = measuring.revealed.take().unwrap_or(seen);
                    measuring.window.arrived(since, stood);
                }
                Ok(())
            }
            Cond::MapsShown => {
                hands::wait_for(self, "the maps' pictures", LONG, |snapshot| {
                    (snapshot.map_tiles.shown >= snapshot.map_tiles.wanted).then_some(())
                })?;
                Ok(())
            }
            Cond::Settled => self.settle(),
        }
    }

    /// Waits for all a hand can act on in the interface to stop moving, and tells what never did.
    /// Words alone may move for as long as the world does, as the marks of those who walk about do
    /// on the minimap.
    fn settle(&mut self) -> Result<(), Failure> {
        let mut last: Vec<ProbeUiElement> = Vec::new();
        let mut moving: Vec<ProbeUiElement> = Vec::new();
        hands::wait_for(self, "the interface to settle", BUDGET, |snapshot| {
            let interface: Vec<ProbeUiElement> = snapshot
                .ui
                .iter()
                .filter(|element| !element.in_world && acted_on(element))
                .cloned()
                .collect();
            let settled = interface == last;
            moving = interface
                .iter()
                .filter(|element| !last.contains(element))
                .cloned()
                .collect();
            last = interface;
            settled.then_some(())
        })
        .map_err(|failure| match failure {
            Failure::Harness(why) => Failure::Harness(format!("{why}: still moving: {moving:?}")),
            crashed => crashed,
        })
    }

    /// Lets the client play on, asking it only for its frames, until `done`.
    fn idle_until(
        &mut self,
        mut done: impl FnMut(&Driver) -> bool,
        budget: Duration,
    ) -> Result<(), Failure> {
        let since = Instant::now();
        loop {
            self.read_frames(false)?;
            self.check_alive()?;
            if done(self) {
                return Ok(());
            }
            if since.elapsed() > budget {
                return Err(Failure::Harness("a wait never ended".to_owned()));
            }
            std::thread::sleep(IDLE_SLICE);
        }
    }

    /// What the client shows in a frame after asking, with the frames read when they are due.
    pub fn snapshot(&mut self) -> Result<ProbeSnapshot, Failure> {
        self.read_frames(false)?;
        let answer = self.play.ask(&ProbeFrameQuestion::Snapshot);
        let snapshot: ProbeSnapshot = match answer {
            Ok(snapshot) => snapshot,
            Err(problem) => return Err(self.died_or(problem)),
        };
        self.seen = snapshot.input.seen;
        self.cursor = snapshot.input.cursor;
        self.frame = snapshot.frame;
        self.screen = snapshot.screen;
        Ok(snapshot)
    }

    /// A glance at the client a frame after asking, with the frames read when they are due.
    pub fn glance(&mut self) -> Result<ProbeGlance, Failure> {
        self.read_frames(false)?;
        let glance: ProbeGlance = match self.play.ask(&ProbeFrameQuestion::Glance) {
            Ok(glance) => glance,
            Err(problem) => return Err(self.died_or(problem)),
        };
        self.seen = glance.input.seen;
        self.cursor = glance.input.cursor;
        self.frame = glance.frame;
        Ok(glance)
    }

    /// Reads the frames drawn since the last read into the measured window, when one is open and
    /// a read is due, or `now`.
    fn read_frames(&mut self, now: bool) -> Result<(), Failure> {
        let Some(measuring) = &mut self.measuring else {
            return Ok(());
        };
        if !now && measuring.last_read.elapsed() < READ_EVERY {
            return Ok(());
        }
        let since = measuring.since;
        let answer: Result<ProbeFrames, String> =
            self.play.ask(&ProbeFrameQuestion::Frames { since });
        let frames = match answer {
            Ok(frames) => frames,
            Err(problem) => return Err(self.died_or(problem)),
        };
        let measuring = self.measuring.as_mut().expect("measuring");
        measuring.last_read = Instant::now();
        if frames.dropped > 0 {
            return Err(Failure::Harness(format!(
                "the probe's ring of frames wrapped: {} frames dropped before they were read",
                frames.dropped
            )));
        }
        if let Some(last) = frames.samples.last() {
            measuring.since = last.frame;
            self.frame = self.frame.max(last.frame);
        }
        measuring.window.note_slow(&frames.slow);
        measuring.window.note_timed(frames.passes);
        measuring.window.extend(frames.samples);
        Ok(())
    }

    fn died_or(&mut self, problem: String) -> Failure {
        match self.play.exited() {
            Some(status) => Failure::Crashed(format!(
                "the client exited with {status}; its log ends:\n{}",
                self.play.log_tail()
            )),
            None => Failure::Harness(format!(
                "{problem}; its log ends:\n{}",
                self.play.log_tail()
            )),
        }
    }

    fn check_alive(&mut self) -> Result<(), Failure> {
        match self.play.exited() {
            Some(status) => Err(Failure::Crashed(format!(
                "the client exited with {status}; its log ends:\n{}",
                self.play.log_tail()
            ))),
            None => Ok(()),
        }
    }

    fn camera(&mut self, op: CameraOp) -> Result<(), Failure> {
        match op {
            CameraOp::Turn(by) => {
                let (button, held) = self.mouse_binding(InputAction::TurnCamera)?;
                self.steer(
                    button,
                    &held,
                    by,
                    |view| view.yaw,
                    Nudge::across(STEER_STEP),
                )
            }
            CameraOp::Tilt(by) => {
                let (button, held) = self.mouse_binding(InputAction::TiltCamera)?;
                self.steer(
                    button,
                    &held,
                    by,
                    |view| view.pitch,
                    Nudge::down(STEER_STEP),
                )
            }
            CameraOp::Face(to) => {
                let mut sign = 1.0;
                let mut last_off: Option<f32> = None;
                for _ in 0..FACE_TRIES {
                    self.camera_settled()?;
                    let off = self.ahead_of(to)?;
                    self.note(&format!(
                        "{:?} lies {off:.1}° off straight ahead",
                        (to.x, to.y)
                    ));
                    if off.abs() <= FACE_WITHIN {
                        return Ok(());
                    }
                    if let Some(last) = last_off
                        && off.abs() >= last.abs()
                    {
                        sign = -sign;
                    }
                    last_off = Some(off);
                    self.camera(CameraOp::Turn(Degrees(off * sign)))?;
                }
                Err(Failure::Harness(format!(
                    "the camera never came to face {:?}",
                    (to.x, to.y)
                )))
            }
            CameraOp::Zoom(steps) => {
                let action = if steps > 0 {
                    InputAction::ZoomIn
                } else {
                    InputAction::ZoomOut
                };
                let (lines, held) = self.wheel_binding(action)?;
                let here = self.open_ground()?;
                hands::move_pointer(self, here)?;
                for _ in 0..steps.unsigned_abs() {
                    let before = self.camera_settled()?.zoom;
                    hands::hold(self, &held, |driver| hands::wheel(driver, lines).map(drop))?;
                    let after = self.zoom_settled()?;
                    if after == before {
                        break;
                    }
                }
                Ok(())
            }
            CameraOp::Home => {
                self.act(InputAction::CameraHome)?;
                hands::wait_for(self, "the camera home", BUDGET, |snapshot| {
                    snapshot
                        .view
                        .as_ref()
                        .is_some_and(|view| view.home)
                        .then_some(())
                })?;
                Ok(())
            }
        }
    }

    /// Holds `button` with `held` over open ground near the player and moves the pointer as far
    /// as turning the camera `by` takes, a nudge at a time, then waits for the camera to settle;
    /// the camera stops short at its limits, and only one that never moved fails. It is watched
    /// all the way, as a turn all the way round ends where it began.
    fn steer(
        &mut self,
        button: Button,
        held: &KeyModifiers,
        by: Degrees,
        read: impl Fn(&ProbeView) -> Radians,
        nudge: Nudge,
    ) -> Result<(), Failure> {
        let here = self.open_ground()?;
        let seen = hands::move_pointer(self, here)?;
        let before = seen
            .view
            .as_ref()
            .map(&read)
            .ok_or_else(|| Failure::Harness("no view to steer".to_owned()))?;
        let pixels = by.0.abs() / DRAG_TURN.0;
        let nudge = if by.0 >= 0.0 { nudge } else { nudge.back() };
        let moved = self.drag_by(button, held, here, pixels, nudge, |view| {
            read(view) != before
        })?;
        let after = self.camera_settled()?;
        if moved || read(&after) != before {
            return Ok(());
        }
        let under = under_point(&self.snapshot()?, here);
        hands::move_pointer(self, here)?;
        let moved = self.drag_by(button, held, here, pixels, nudge, |view| {
            read(view) != before
        })?;
        let again = self.camera_settled()?;
        let second = if moved || read(&again) != before {
            "a second did"
        } else {
            "nor did a second"
        };
        Err(Failure::Harness(format!(
            "the camera never moved under a drag of {:.0}° pressed at {:?} over {under}; {second}",
            by.0.abs(),
            (here.x, here.y)
        )))
    }

    /// Holds `button` with `held` on the pointer, which stands at `here`, and moves it `pixels`
    /// along `nudge`, starting over from `here` where the window's edge stops it, then lets go:
    /// whether the view `moved` at any nudge.
    fn drag_by(
        &mut self,
        button: Button,
        held: &KeyModifiers,
        here: Pos<WindowPx>,
        pixels: f32,
        nudge: Nudge,
        moved: impl Fn(&ProbeView) -> bool,
    ) -> Result<bool, Failure> {
        let modifiers = hands::modifier_keys(held);
        for key in &modifiers {
            hands::key_down(self, key)?;
        }
        hands::button_down(self, button)?;
        let mut at = here;
        let mut dragged = 0.0;
        let mut view_moved = false;
        let mut outcome = Ok(());
        while dragged < pixels {
            let step = (pixels - dragged).min(STEER_STEP);
            at = nudged(at, nudge.scaled(step / STEER_STEP));
            let Some(screen) = self.screen else { break };
            if at.x < 1.0 || at.y < 1.0 || at.x >= screen.width - 1.0 || at.y >= screen.height - 1.0
            {
                at = here;
                hands::button_up(self, button)?;
                hands::move_pointer(self, at)?;
                hands::button_down(self, button)?;
                continue;
            }
            match hands::move_pointer(self, at) {
                Ok(seen) => view_moved |= seen.view.as_ref().is_some_and(&moved),
                Err(failure) => {
                    outcome = Err(failure);
                    break;
                }
            }
            dragged += step;
        }
        hands::button_up(self, button)?;
        for key in modifiers.iter().rev() {
            hands::key_up(self, key)?;
        }
        outcome.map(|()| view_moved)
    }

    /// The view once the camera has come to rest: unchanged over a couple of frames.
    fn camera_settled(&mut self) -> Result<ProbeView, Failure> {
        let mut last: Option<(Radians, Radians)> = None;
        hands::glance_for(self, "the camera to settle", BUDGET, move |glance| {
            let view = glance.view.as_ref()?;
            let now = (view.yaw, view.pitch);
            let settled = last == Some(now);
            last = Some(now);
            settled.then_some(*view)
        })
    }

    /// The camera's zoom once it has stopped stepping: unchanged over a few snapshots.
    fn zoom_settled(&mut self) -> Result<u8, Failure> {
        let mut last: Option<u8> = None;
        let mut still = 0;
        hands::glance_for(self, "the zoom to settle", BUDGET, move |glance| {
            let zoom = glance.view.as_ref()?.zoom;
            still = if last == Some(zoom) { still + 1 } else { 0 };
            last = Some(zoom);
            (still >= ZOOM_STILL).then_some(zoom)
        })
    }

    /// Zooms the open map out as far as it goes and drags it about, then in as far as it goes
    /// and drags it about, waiting for its pictures after each, with the pointer over the middle
    /// of the widest window open: the menu the map shows in.
    fn browse_map(&mut self) -> Result<(), Failure> {
        let snapshot = self.snapshot()?;
        let middle = snapshot
            .covered
            .iter()
            .max_by(|a, b| a.area().total_cmp(&b.area()))
            .map(|rect| rect.center())
            .ok_or_else(|| Failure::Harness("no window shows the map".to_owned()))?;
        hands::move_pointer(self, middle)?;
        for action in [InputAction::ZoomOut, InputAction::ZoomIn] {
            let (lines, held) = self.wheel_binding(action)?;
            for _ in 0..MAP_STEPS {
                hands::hold(self, &held, |driver| hands::wheel(driver, lines).map(drop))?;
                hands::frames(self, MAP_STEP_FRAMES)?;
            }
            self.wait(&Cond::MapsShown)?;
            for drag in MAP_DRAGS {
                hands::drag(
                    self,
                    Button::Left,
                    &KeyModifiers::NONE,
                    middle,
                    middle + drag,
                )?;
                self.wait(&Cond::MapsShown)?;
            }
        }
        Ok(())
    }

    /// The lines of the wheel, up when positive, and the modifiers the action is bound to.
    fn wheel_binding(&self, action: InputAction) -> Result<(i32, KeyModifiers), Failure> {
        self.inputs
            .bindings(action)
            .iter()
            .find_map(|binding| match binding {
                InputBinding::Wheel(gesture) => Some((
                    match gesture.turn {
                        WheelTurn::Up => 1,
                        WheelTurn::Down => -1,
                    },
                    gesture.modifiers,
                )),
                _ => None,
            })
            .ok_or_else(|| Failure::Harness(format!("no wheel turn is bound to {action:?}")))
    }

    /// Where the ground nearest the player shows uncovered in the window: under the player, or
    /// a few metres off where a window covers them.
    fn open_ground(&mut self) -> Result<Pos<WindowPx>, Failure> {
        let snapshot = self.snapshot()?;
        let me = snapshot
            .sight
            .me
            .as_ref()
            .ok_or_else(|| Failure::Harness("the player is not in the world".to_owned()))?;
        let spots = OPEN_GROUND_OFFSETS
            .iter()
            .map(|&(dx, dy)| StoreyPos::new(Pos::new(me.at.x + dx, me.at.y + dy), me.storey))
            .collect();
        let shown: Vec<Option<ProbeShown>> =
            match self.play.ask(&ProbeFrameQuestion::Show { spots }) {
                Ok(shown) => shown,
                Err(problem) => return Err(self.died_or(problem)),
            };
        shown
            .into_iter()
            .flatten()
            .map(|shown| shown.at)
            .find(|&at| uncovered(&snapshot, at))
            .ok_or_else(|| Failure::Harness("no open ground shows near the player".to_owned()))
    }

    /// How far round, in degrees on screen, the ground at `to` lies from straight ahead of the
    /// player, to the right when positive.
    fn ahead_of(&mut self, to: Pos<Meters>) -> Result<f32, Failure> {
        let snapshot = self.snapshot()?;
        let me = snapshot
            .sight
            .me
            .as_ref()
            .ok_or_else(|| Failure::Harness("the player is not in the world".to_owned()))?
            .at;
        let view = snapshot
            .view
            .as_ref()
            .ok_or_else(|| Failure::Harness("no view to face with".to_owned()))?;
        let area = snapshot
            .sight
            .area
            .ok_or_else(|| Failure::Harness("the player is in no area".to_owned()))?;
        let heights = &area::load(self.play.content(), area).heights;
        let height = |at| wait_for(|off| heights.whole(off).height_at(at));
        let from = view.window_point(me, height(me)).ok_or_else(|| {
            Failure::Harness("the player is out of the camera's sight".to_owned())
        })?;
        // Ground behind the camera lies behind the player it looks at as well.
        let Some(ahead) = view.window_point(to, height(to)) else {
            return Ok(ABOUT_FACE);
        };
        Ok((ahead.x - from.x).atan2(from.y - ahead.y).to_degrees())
    }

    /// The button and the modifiers the action is bound to, as a drag, a click or a press.
    fn mouse_binding(&self, action: InputAction) -> Result<(Button, KeyModifiers), Failure> {
        self.inputs
            .bindings(action)
            .iter()
            .find_map(|binding| match binding {
                InputBinding::Drag(drag) => Some((button_of(drag.button), drag.modifiers)),
                InputBinding::Click(click) => Some((button_of(click.button), click.modifiers)),
                InputBinding::Mouse { button, modifiers } => Some((button_of(*button), *modifiers)),
                _ => None,
            })
            .ok_or_else(|| Failure::Harness(format!("no mouse button is bound to {action:?}")))
    }

    /// Presses the key the action is bound to, with its modifiers held.
    fn act(&mut self, action: InputAction) -> Result<ProbeGlance, Failure> {
        let gesture = self
            .inputs
            .bindings(action)
            .iter()
            .find_map(|binding| match binding {
                InputBinding::Key(gesture) => Some(*gesture),
                _ => None,
            })
            .ok_or_else(|| Failure::Harness(format!("no key is bound to {action:?}")))?;
        let mut landed = None;
        hands::hold(self, &gesture.modifiers, |driver| {
            landed = Some(hands::key(
                driver,
                &hands::keysym(&format!("{:?}", gesture.key)),
            )?);
            Ok(())
        })?;
        landed.ok_or_else(|| Failure::Harness("the key never landed".to_owned()))
    }
}

impl Driven for Driver {
    type Snapshot = ProbeSnapshot;

    fn snapshot(&mut self) -> Result<ProbeSnapshot, Failure> {
        Driver::snapshot(self)
    }

    fn glance(&mut self) -> Result<ProbeGlance, Failure> {
        Driver::glance(self)
    }

    fn seen(&self) -> ProbeInputSeen {
        self.seen
    }

    fn cursor(&self) -> Option<Pos<WindowPx>> {
        self.cursor
    }

    fn frame(&self) -> u32 {
        self.frame
    }

    fn display(&self) -> &str {
        self.play.display()
    }

    fn note(&mut self, step: &str) {
        let _ = writeln!(self.steps, "frame {}: {step}", self.frame);
    }

    fn last_click(&mut self) -> &mut Option<Pos<WindowPx>> {
        &mut self.last_click
    }
}

/// What a program holds in memory and on the GPU.
#[derive(Clone, Copy, Default)]
pub struct Held {
    /// What the program holds in memory, the game client's or the editor's.
    pub client: Bytes,
    pub gpu: Bytes,
}

/// The measured window being filled: the frames read so far, where the next read starts, and
/// the arrival being timed.
struct Measuring {
    window: Window,
    since: u32,
    last_read: Instant,
    arrival_since: Option<u32>,
    /// The first frame of the arrival being timed that showed the view uncovered with all it
    /// shows standing: the arrival is over then, however long the screen goes on fading in and
    /// the far field out of the view goes on standing up.
    revealed: Option<u32>,
}

impl Measuring {
    fn since(frame: u32) -> Measuring {
        Measuring {
            window: Window::default(),
            since: frame,
            last_read: Instant::now(),
            arrival_since: None,
            revealed: None,
        }
    }
}

const LONG: Duration = Duration::from_secs(180);
/// Snapshots the zoom must hold still over to have stopped stepping.
const ZOOM_STILL: u32 = 4;
/// Steps of the wheel that take the map from one end of its zoom to the other, the frames let
/// pass between them, and the drags it is moved about by at each end.
const MAP_STEPS: u32 = 12;
const MAP_STEP_FRAMES: u32 = 4;
const MAP_DRAGS: [Offset<WindowPx>; 4] = [
    Offset::new(240.0, 0.0),
    Offset::new(0.0, 180.0),
    Offset::new(-240.0, 0.0),
    Offset::new(0.0, -180.0),
];
/// How often the probe's ring of frames is read while measuring: well within what it holds at
/// any frame rate.
const READ_EVERY: Duration = Duration::from_secs(2);
const IDLE_SLICE: Duration = Duration::from_millis(50);
/// Window pixels the pointer moves per step of a steer.
const STEER_STEP: f32 = 24.0;
/// How many times the interface is scrolled down looking for an element, and by how much.
const SCROLL_TRIES: u32 = 8;
const SCROLL_LINES: i32 = 3;
const STEPS_OUT: u32 = 12;
/// Window pixels a window is dragged by, across and down.
const WINDOW_DRAG: f32 = 120.0;
/// Turns the camera may take to come to face a point, and how far off it may rest, in degrees.
const FACE_TRIES: u32 = 12;
const FACE_WITHIN: f32 = 4.0;
/// How far round, in degrees, what lies straight behind is.
const ABOUT_FACE: f32 = 180.0;
/// How little a player may move and still count as standing where it was.
const STILL_WITHIN: Meters = Meters(0.05);
/// How many frames a player must have rested for, so a step's end isn't taken for rest.
const REST_FRAMES: u32 = 12;
/// How long between asking the server again to stage what it couldn't yet.
const STAGE_RETRY: Duration = Duration::from_millis(500);
/// Metres off the player, nearest first, where open ground is looked for when a window covers
/// them.
const OPEN_GROUND_OFFSETS: [(f64, f64); 13] = [
    (0.0, 0.0),
    (2.0, 0.0),
    (-2.0, 0.0),
    (0.0, 2.0),
    (0.0, -2.0),
    (4.0, 0.0),
    (-4.0, 0.0),
    (0.0, 4.0),
    (0.0, -4.0),
    (4.0, 4.0),
    (-4.0, 4.0),
    (4.0, -4.0),
    (-4.0, -4.0),
];

/// How far the pointer moves across and down the window.
#[derive(Clone, Copy, Debug)]
struct Nudge {
    dx: WindowPx,
    dy: WindowPx,
}

impl Nudge {
    fn across(dx: f32) -> Nudge {
        Nudge {
            dx: WindowPx(dx),
            dy: WindowPx(0.0),
        }
    }

    fn down(dy: f32) -> Nudge {
        Nudge {
            dx: WindowPx(0.0),
            dy: WindowPx(dy),
        }
    }

    fn back(self) -> Nudge {
        Nudge {
            dx: WindowPx(-self.dx.0),
            dy: WindowPx(-self.dy.0),
        }
    }

    fn scaled(self, by: f32) -> Nudge {
        Nudge {
            dx: WindowPx(self.dx.0 * by),
            dy: WindowPx(self.dy.0 * by),
        }
    }
}

fn nudged(at: Pos<WindowPx>, by: Nudge) -> Pos<WindowPx> {
    Pos::new(at.x + by.dx.0, at.y + by.dy.0)
}

/// Whether nothing of the interface covers `at`.
fn uncovered(snapshot: &ProbeSnapshot, at: Pos<WindowPx>) -> bool {
    !snapshot.covered.iter().any(|cover| cover.contains(at))
}

fn shown_field(snapshot: &ProbeSnapshot) -> Option<ProbeUiElement> {
    snapshot
        .ui
        .iter()
        .find(|element| !element.in_world && !element.click_through && element.editable)
        .cloned()
}

/// Whether a hand can do something with `element`, rather than only read it.
fn acted_on(element: &ProbeUiElement) -> bool {
    element.button
        || element.editable
        || element.image.is_some()
        || element.slider.is_some()
        || element.checked.is_some()
        || element.chosen.is_some()
}

/// What the interface showed at `point` in `snapshot`: every element there, by what it reads, and
/// whether it takes the pointer there.
fn under_point(snapshot: &ProbeSnapshot, point: Pos<WindowPx>) -> String {
    let elements: Vec<String> = snapshot
        .ui
        .iter()
        .filter(|element| element.rect.contains(point))
        .map(|element| {
            let reads = element
                .text
                .as_deref()
                .or(element.image.as_deref())
                .unwrap_or("nothing");
            let kind = if element.in_world {
                "in the world"
            } else if element.click_through {
                "clicked through"
            } else {
                "taking clicks"
            };
            format!("{reads:?} {kind}")
        })
        .collect();
    let covered = snapshot.covered.iter().any(|cover| cover.contains(point));
    format!(
        "{} with the pointer seen at {:?}, {}",
        if elements.is_empty() {
            "no element".to_owned()
        } else {
            elements.join(", ")
        },
        snapshot.input.cursor.map(|cursor| (cursor.x, cursor.y)),
        if covered {
            "the interface taking the pointer there"
        } else {
            "the world taking the pointer there"
        }
    )
}

fn button_of(button: bevy::input::mouse::MouseButton) -> Button {
    use bevy::input::mouse::MouseButton;
    match button {
        MouseButton::Left => Button::Left,
        MouseButton::Middle => Button::Middle,
        MouseButton::Right => Button::Right,
        MouseButton::Back => Button::Back,
        MouseButton::Forward => Button::Forward,
        MouseButton::Other(number) => Button::Other(number),
    }
}

/// Whether the player stands in the world, the screen settled.
fn in_world(snapshot: &ProbeSnapshot) -> bool {
    snapshot.sight.me.is_some() && snapshot.transition == ScreenTransitionPhase::Idle
}

/// Whether character select shows the account's character chosen, for the player to enter the
/// world as.
fn enterable(snapshot: &ProbeSnapshot) -> bool {
    snapshot.characters.as_ref().is_some_and(|screen| {
        screen.revealed
            && screen.creator.is_none()
            && screen.chosen.is_some_and(|chosen| {
                screen
                    .places
                    .iter()
                    .any(|place| place.place == chosen && place.character.is_some())
            })
    })
}
