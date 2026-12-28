//! Work the editor waits on before it takes input again, done off the frame so the window never
//! stalls: the interface stays drawn but takes no input, and says what it waits on once the wait
//! outlasts [`SHOWN_AFTER`], so a short wait never flickers a dialog.

use std::collections::VecDeque;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::thread::JoinHandle;
use std::time::Duration;

use bevy::platform::cell::SyncCell;
use engine::core::work::{OffFrame, Work, WorkStep};
use ui::egui::Context;

use crate::app::{AwaitsGround, Editor};
use crate::drops::{HeldFiles, HeldReading};
use crate::pools::PooledWork;
use crate::project::Project;

/// The steps the editor waits on, in the order they finish.
#[derive(Default)]
pub struct Busy {
    steps: VecDeque<Step>,
    /// The interface's time as it first drew the editor waiting, without a break since.
    since: Option<Duration>,
}

/// How far a step's work has come, as its work tells it.
#[derive(Default)]
pub struct Progress {
    doing: Mutex<String>,
    done: AtomicUsize,
    total: AtomicUsize,
}

impl Progress {
    /// Starts on `doing`, counting from nothing again, towards `total` when it is known.
    pub fn doing(&self, doing: impl Into<String>, total: Option<usize>) {
        *self.doing.lock().unwrap_or_else(PoisonError::into_inner) = doing.into();
        self.done.store(0, Ordering::Relaxed);
        self.total.store(total.unwrap_or(0), Ordering::Relaxed);
    }

    /// Counts `done` of what the work is doing.
    pub fn done(&self, done: usize) {
        self.done.store(done, Ordering::Relaxed);
    }

    /// Counts one more of what the work is doing.
    pub fn one_more(&self) {
        self.done.fetch_add(1, Ordering::Relaxed);
    }

    fn line(&self) -> (String, Option<f32>) {
        let doing = self
            .doing
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone();
        let done = self.done.load(Ordering::Relaxed);
        match self.total.load(Ordering::Relaxed) {
            0 if done == 0 => (doing, None),
            0 => (format!("{doing} · {}", ui::words::thousands(done)), None),
            total => (
                format!(
                    "{doing} · {} of {}",
                    ui::words::thousands(done.min(total)),
                    ui::words::thousands(total)
                ),
                Some(done.min(total) as f32 / total as f32),
            ),
        }
    }
}

impl Busy {
    pub fn is_busy(&self) -> bool {
        !self.steps.is_empty()
    }

    fn push(&mut self, step: Step) {
        self.steps.push_back(step);
    }
}

impl Editor {
    /// Runs `work` off the frame on the pool for what is awaited, then `then` with what it made, the
    /// editor waiting for both, after every step it already waits on. `work` starts only once
    /// those are done, so it starts from what they leave: at once when the editor waits on none.
    pub fn run_busy<T: Send + 'static>(
        &mut self,
        label: impl Into<String>,
        work: impl FnOnce(&Progress, &OffFrame) -> T + Send + 'static,
        then: impl FnOnce(&mut Editor, T) + Send + 'static,
    ) {
        let progress = Arc::new(Progress::default());
        let work: Job<T> = Box::new(work);
        let state = if self.busy.is_busy() {
            Handed::Waiting(work)
        } else {
            Handed::Running(start(&self.work, work, &progress))
        };
        self.busy.push(Step {
            label: label.into(),
            progress,
            wait: SyncCell::new(Box::new(HandedOff {
                state: Some(state),
                then: Some(Box::new(then)),
            })),
        });
    }

    /// Runs `then` once the open folder's loads are in, so what it asks of the folder's usages and
    /// report is the files as they stand: at once when they are and the editor waits on nothing
    /// else, otherwise with the editor waiting for them.
    pub fn when_settled(
        &mut self,
        label: impl Into<String>,
        then: impl FnOnce(&mut Editor) + Send + 'static,
    ) {
        self.once(label, SETTLED, then);
    }

    /// Runs `then` once everything done to the open game is on disk, or can't be for now, which
    /// [`Project::unwritten`] tells: at once when it is and the editor waits on nothing else,
    /// otherwise with the editor waiting for it.
    pub fn when_written(
        &mut self,
        label: impl Into<String>,
        then: impl FnOnce(&mut Editor) + Send + 'static,
    ) {
        self.once(label, WRITTEN, then);
    }

    /// Runs `then` once it is told of every scene which of its nodes are which of those it held, and
    /// what is kept of them and was asked of them has gone along: at once when it is and the editor
    /// waits on nothing else, otherwise with the editor waiting for it.
    pub(crate) fn when_told(
        &mut self,
        label: impl Into<String>,
        then: impl FnOnce(&mut Editor) + Send + 'static,
    ) {
        self.once(label, TOLD, |editor| {
            editor.follow_scenes();
            editor.do_asked();
            then(editor);
        });
    }

    /// Does `act` once every step the editor waits on is done, as [`Editor::when_idle`] runs it: what
    /// it refuses is given back when it runs at once, and told on the line when it has to wait.
    pub fn act_when_idle(
        &mut self,
        label: impl Into<String>,
        act: impl FnOnce(&mut Editor) -> Result<(), String> + Send + 'static,
    ) -> Result<(), String> {
        if !self.busy.is_busy() {
            return act(self);
        }
        self.when_idle(label, move |editor| {
            if let Err(refusal) = act(editor) {
                editor.warn(refusal);
            }
        });
        Ok(())
    }

    /// Runs `then` once every step the editor waits on is done: at once when it waits on none.
    pub fn when_idle(
        &mut self,
        label: impl Into<String>,
        then: impl FnOnce(&mut Editor) + Send + 'static,
    ) {
        let idle = Awaited {
            ready: |_| true,
            waiting: "",
            ..SETTLED
        };
        self.once(label, idle, then);
    }

    /// Runs `then` once every step the editor waits on is done and what is `awaited` holds: at once
    /// when it does and the editor waits on nothing else.
    fn once(
        &mut self,
        label: impl Into<String>,
        awaited: Awaited,
        then: impl FnOnce(&mut Editor) + Send + 'static,
    ) {
        if !self.busy.is_busy() && (awaited.ready)(self) {
            then(self);
            return;
        }
        let progress = Progress::default();
        progress.doing(awaited.waiting, None);
        self.busy.push(Step {
            label: label.into(),
            progress: Arc::new(progress),
            wait: SyncCell::new(Box::new(Once {
                awaited,
                then: Some(Box::new(then)),
            })),
        });
    }

    /// Finishes every step whose wait is over, in order. A step's own steps, those it started as
    /// it finished, come before the steps that were waiting behind it.
    pub fn poll_busy(&mut self) {
        while let Some(mut step) = self.busy.steps.pop_front() {
            let behind = std::mem::take(&mut self.busy.steps);
            let finished = step.wait.get().poll(self, &step.progress);
            if !finished {
                self.busy.steps.push_front(step);
            }
            self.busy.steps.extend(behind);
            if !finished {
                return;
            }
        }
        self.busy.since = None;
    }

    /// Waits out every step the editor waits on, blocking: for what must hold before going on,
    /// such as a test's next step.
    pub fn finish_busy(&mut self) {
        self.held = self.held.take().map(|held| HeldFiles {
            paths: held.paths.clone(),
            on_a_body: held.on_a_body,
            reading: HeldReading::Read(held.finished()),
        });
        loop {
            while let Some(AwaitsGround { reading, act }) = self.awaiting_ground.pop_front() {
                reading.wait();
                act(self);
            }
            if !self.busy.is_busy() {
                return;
            }
            if let Some(step) = self.busy.steps.front_mut() {
                (step.wait.get()).block(&self.work, &step.progress, &mut self.project);
            }
            self.tell_of_load();
            self.poll_busy();
        }
    }
}

/// Lays the busy veil over the interface while the editor waits: it takes every input, and once
/// the wait outlasts [`SHOWN_AFTER`], says what the editor waits on.
pub(crate) fn show(editor: &mut Editor, ctx: &Context) {
    let Some(step) = editor.busy.steps.front() else {
        return;
    };
    let now = Duration::from_secs_f64(ctx.input(|input| input.time));
    let since = *editor.busy.since.get_or_insert(now);
    ctx.request_repaint();
    let shown = (now.saturating_sub(since) >= SHOWN_AFTER).then(|| {
        let (line, fraction) = step.progress.line();
        ui::dialog::Waiting {
            title: &step.label,
            line,
            fraction,
        }
    });
    ui::dialog::veil(ctx, "busy", shown.as_ref());
}

/// How long the editor waits before saying what it waits on.
pub const SHOWN_AFTER: Duration = Duration::from_millis(300);

/// A step's work off the frame, which the step tells of itself over the interface once it lasts.
static STEP: PooledWork = PooledWork::awaited("Busy", WorkStep::Loading);

struct Step {
    label: String,
    progress: Arc<Progress>,
    // The editor is shared with bevy's systems, which never reach a step's wait but through it.
    wait: SyncCell<Box<dyn Wait + Send>>,
}

trait Wait {
    /// Finishes the step when what it waits on is done, saying whether it did.
    fn poll(&mut self, editor: &mut Editor, progress: &Arc<Progress>) -> bool;

    /// Blocks until what the step waits on is done.
    fn block(&mut self, work: &Work, progress: &Arc<Progress>, project: &mut Option<Project>);
}

type Job<T> = Box<dyn FnOnce(&Progress, &OffFrame) -> T + Send>;
type Then<T> = Box<dyn FnOnce(&mut Editor, T) + Send>;
type Act = Box<dyn FnOnce(&mut Editor) + Send>;

struct HandedOff<T> {
    state: Option<Handed<T>>,
    then: Option<Then<T>>,
}

enum Handed<T> {
    Waiting(Job<T>),
    Running(JoinHandle<T>),
    Made(T),
}

impl<T: Send + 'static> Wait for HandedOff<T> {
    fn poll(&mut self, editor: &mut Editor, progress: &Arc<Progress>) -> bool {
        let state = match self.state.take().expect("a step finishes once") {
            Handed::Waiting(work) => Handed::Running(start(&editor.work, work, progress)),
            Handed::Running(running) if running.is_finished() => Handed::Made(joined(running)),
            state => state,
        };
        match state {
            Handed::Made(made) => {
                (self.then.take().expect("a step finishes once"))(editor, made);
                true
            }
            state => {
                self.state = Some(state);
                false
            }
        }
    }

    fn block(&mut self, work: &Work, progress: &Arc<Progress>, _: &mut Option<Project>) {
        self.state = self.state.take().map(|state| match state {
            Handed::Waiting(job) => Handed::Made(joined(start(work, job, progress))),
            Handed::Running(running) => Handed::Made(joined(running)),
            made => made,
        });
    }
}

fn start<T: Send + 'static>(work: &Work, job: Job<T>, progress: &Arc<Progress>) -> JoinHandle<T> {
    let progress = progress.clone();
    STEP.thread(work, move |off| job(&progress, off))
}

/// What the thread `running` made, or its panic, carried on here.
pub(crate) fn joined<T>(running: JoinHandle<T>) -> T {
    running
        .join()
        .unwrap_or_else(|panic| std::panic::resume_unwind(panic))
}

struct Once {
    awaited: Awaited,
    then: Option<Act>,
}

impl Wait for Once {
    fn poll(&mut self, editor: &mut Editor, _: &Arc<Progress>) -> bool {
        if !(self.awaited.ready)(editor) {
            return false;
        }
        (self.then.take().expect("a step finishes once"))(editor);
        true
    }

    fn block(&mut self, _: &Work, _: &Arc<Progress>, project: &mut Option<Project>) {
        if let Some(project) = project {
            (self.awaited.block)(project);
        }
    }
}

/// What of the open game a step waits for.
#[derive(Clone, Copy)]
struct Awaited {
    ready: fn(&Editor) -> bool,
    /// What the editor says it waits on until then.
    waiting: &'static str,
    /// Blocks until it holds.
    block: fn(&mut Project),
}

const SETTLED: Awaited = Awaited {
    ready: |editor| {
        let project = editor.project.as_ref();
        project.is_none_or(|project| !project.loading())
    },
    waiting: "Waiting for the game to load",
    block: Project::settle,
};

const WRITTEN: Awaited = Awaited {
    ready: |editor| editor.project.as_ref().is_none_or(Project::written_out),
    waiting: "Writing the last edits",
    block: |project| {
        // What can't be written is told by whoever waits.
        let _ = project.write_out();
    },
};

const TOLD: Awaited = Awaited {
    ready: |editor| {
        let project = editor.project.as_ref();
        project.is_none_or(|project| !project.is_matching_any())
    },
    waiting: "Telling the things of a scene apart",
    block: Project::finish_matching,
};
