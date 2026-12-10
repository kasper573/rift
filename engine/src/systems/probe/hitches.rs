//! What a slow frame waited on: every system's and every schedule's run timed through the span
//! bevy opens around it, so the probe can name what ran longest before a slow frame.

use std::cell::RefCell;
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use bevy::log::BoxedLayer;
use bevy::log::tracing::field::{Field, Visit};
use bevy::log::tracing::span::{Attributes, Id};
use bevy::log::tracing::subscriber::Interest;
use bevy::log::tracing::{Metadata, Subscriber};
use bevy::log::tracing_subscriber::layer::{Context, Layer};
use bevy::log::tracing_subscriber::registry::LookupSpan;
use bevy::prelude::*;

use super::frames::{ProbeSystem, ProbeSystemRuns};
use crate::core::units::Millis;

/// The layer for [`bevy::log::LogPlugin::custom_layer`] that times every system run into the
/// app's [`SystemTimes`], where [`time_systems`] asked that of the app, and keeps every span
/// closed where it didn't: a span opened costs the frame, and nothing else reads them. Where it
/// times, only a system's and a schedule's spans are open: the others are opened anew by the
/// thousand every frame (a batch of a query, a scope of the renderer, a system's run
/// conditions), which took a tenth of the frame's threads to tell what the system they ran in
/// already tells.
pub fn timing_layer(app: &mut App) -> Option<BoxedLayer> {
    let times = app.world().get_resource::<SystemTimes>().cloned();
    Some(Box::new(SystemTimer { times }))
}

/// Has `app` time its systems, for a probe to read. Asked before the app's log plugin is added,
/// and so before any of its systems is: a system's span is opened or left closed for good when
/// the system is made.
pub fn time_systems(app: &mut App) {
    app.init_resource::<SystemTimes>();
}

/// How long each system and each schedule ran since the times were last taken, of its runs of
/// [`NOTED`] or longer; and, while every run is timed, how long and how often each ran in all.
#[derive(Resource, Clone, Default)]
pub struct SystemTimes {
    longest: Arc<Mutex<HashMap<String, Duration>>>,
    every: Arc<EveryRun>,
}

/// Every run of every system and schedule since they were last taken, while `timed`.
#[derive(Default)]
struct EveryRun {
    timed: AtomicBool,
    runs: Mutex<HashMap<String, (Duration, u32)>>,
}

impl SystemTimes {
    /// The `count` systems that ran longest since the last call, longest first; the rest are
    /// forgotten with them.
    pub fn take_longest(&self, count: usize) -> Vec<ProbeSystem> {
        let ran = std::mem::take(&mut *self.longest.lock().expect("the system times lock"));
        let mut ran: Vec<(String, Duration)> = ran.into_iter().collect();
        ran.sort_unstable_by_key(|(_, lasted)| std::cmp::Reverse(*lasted));
        ran.into_iter()
            .take(count)
            .map(|(name, lasted)| ProbeSystem {
                name,
                ms: Millis(lasted.as_secs_f32() * 1000.0),
            })
            .collect()
    }

    /// Times every run of each from now on, however short, where `every` asks for it, and
    /// only the long ones again where it doesn't: timing them all costs every frame it times.
    pub fn time_every_run(&self, every: bool) {
        if self.every.timed.swap(every, Ordering::Relaxed) != every {
            self.every
                .runs
                .lock()
                .expect("the system runs lock")
                .clear();
        }
    }

    /// How long and how often each span ran since the last call, the longest in all first: none
    /// unless every run is timed.
    pub fn take_every_run(&self) -> Vec<ProbeSystemRuns> {
        let ran = std::mem::take(&mut *self.every.runs.lock().expect("the system runs lock"));
        let mut ran: Vec<ProbeSystemRuns> = ran
            .into_iter()
            .map(|(name, (lasted, runs))| ProbeSystemRuns {
                name,
                ms: Millis(lasted.as_secs_f32() * 1000.0),
                runs,
            })
            .collect();
        ran.sort_unstable_by(|a, b| b.ms.0.total_cmp(&a.ms.0));
        ran
    }

    fn ran(&self, name: &str, lasted: Duration) {
        if self.every.timed.load(Ordering::Relaxed) {
            let mut runs = self.every.runs.lock().expect("the system runs lock");
            match runs.get_mut(name) {
                Some((total, count)) => {
                    *total += lasted;
                    *count += 1;
                }
                None => {
                    runs.insert(name.to_owned(), (lasted, 1));
                }
            }
        }
        if lasted < NOTED {
            return;
        }
        let mut ran = self.longest.lock().expect("the system times lock");
        match ran.get_mut(name) {
            Some(total) => *total += lasted,
            None => {
                ran.insert(name.to_owned(), lasted);
            }
        }
    }

    /// Whether a run that `lasted` is worth looking its span up for.
    fn notes(&self, lasted: Duration) -> bool {
        lasted >= NOTED || self.every.timed.load(Ordering::Relaxed)
    }
}

/// Times the spans that carry a name into `times`, or keeps them all closed when it has none.
struct SystemTimer {
    times: Option<SystemTimes>,
}

/// The shortest run of a span worth keeping: shorter ones never make a frame slow, and passing
/// them by keeps the timing off the frames it times.
const NOTED: Duration = Duration::from_micros(250);

/// The spans bevy opens round a system's run and its commands', both made once with the system,
/// and round a schedule's run. Others it names, as round a system's run conditions on every run,
/// cost the frame more than what they would tell.
const TIMED: [&str; 3] = ["system", "system_commands", "schedule"];

/// The name a span carries in its `name` field, as a system's and a schedule's do.
struct SpanNamed(String);

thread_local! {
    /// The spans this thread is in, each with when it entered it: a span's every run costs the
    /// frame it is timed in, so entering and leaving one touch nothing shared.
    static RUNNING: RefCell<Vec<(Id, Instant)>> = const { RefCell::new(Vec::new()) };
}

impl<S: Subscriber + for<'a> LookupSpan<'a>> Layer<S> for SystemTimer {
    fn register_callsite(&self, metadata: &'static Metadata<'static>) -> Interest {
        let timed = self.times.is_some() && TIMED.contains(&metadata.name());
        if metadata.is_span() && !timed {
            Interest::never()
        } else {
            Interest::always()
        }
    }

    fn on_new_span(&self, attributes: &Attributes<'_>, id: &Id, context: Context<'_, S>) {
        let mut name = NameField(None);
        attributes.record(&mut name);
        if let Some(name) = name.0
            && let Some(span) = context.span(id)
        {
            span.extensions_mut().insert(SpanNamed(name));
        }
    }

    fn on_enter(&self, id: &Id, _: Context<'_, S>) {
        RUNNING.with_borrow_mut(|running| running.push((id.clone(), Instant::now())));
    }

    fn on_exit(&self, id: &Id, context: Context<'_, S>) {
        let began = RUNNING.with_borrow_mut(|running| {
            let entered = running.iter().rposition(|(running, _)| running == id)?;
            Some(running.remove(entered).1)
        });
        if let Some(times) = &self.times
            && let Some(began) = began
            && let lasted = began.elapsed()
            && times.notes(lasted)
            && let Some(span) = context.span(id)
        {
            match span.extensions().get::<SpanNamed>() {
                Some(named) => times.ran(&named.0, lasted),
                None => times.ran(span.name(), lasted),
            }
        }
    }
}

/// Reads the name a span carries in its `name` field, as a system's does.
struct NameField(Option<String>);

impl Visit for NameField {
    fn record_str(&mut self, field: &Field, value: &str) {
        if field.name() == "name" {
            self.0 = Some(value.to_owned());
        }
    }

    fn record_debug(&mut self, field: &Field, value: &dyn std::fmt::Debug) {
        if field.name() == "name" {
            self.0 = Some(format!("{value:?}").trim_matches('"').to_owned());
        }
    }
}
