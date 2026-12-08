//! The card's time by what ran, as the GPU panel reads it
//! (`crate::overlay::gpu`): every kind, not the report's heaviest forty.
//!
//! While the panel shows ([`set`]), each landed list's stretches are added
//! here too, by kind and queue, and its span kept for the time between
//! lists, apart from the report's sums (which the report empties every five
//! seconds). The panel takes what came since its last take ([`take`]),
//! four times a second, on its own thread: the locks here are the landing
//! thread's and the panel's, none of the submission path's.

use std::collections::HashMap;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::Relaxed};

use super::{Gaps, Mark, SENT_LATE_MS, Span, Spans, Sum, between_in};

static ON: AtomicBool = AtomicBool::new(false);

static SUMS: [Mutex<Option<HashMap<String, Sum>>>; 2] = [const { Mutex::new(None) }; 2];
static SPANS: [Mutex<Spans>; 2] =
    [const { Mutex::new(Spans { spans: Vec::new(), reach: 0, last: std::borrow::Cow::Borrowed(""), submission: 0 }) }; 2];
static READ_BACKS: [Mutex<Sum>; 2] = [const { Mutex::new(Sum { stretches: 0, ticks: 0, longest: 0 }) }; 2];
static FULL: AtomicU64 = AtomicU64::new(0);

/// The panel shows (sums from now on, from nothing) or no longer does.
pub(crate) fn set(on: bool) {
    for queue in 0..2 {
        *SUMS[queue].lock().unwrap_or_else(|e| e.into_inner()) = None;
        let mut spans = SPANS[queue].lock().unwrap_or_else(|e| e.into_inner());
        (spans.spans, spans.reach, spans.submission) = (Vec::new(), 0, 0);
        *READ_BACKS[queue].lock().unwrap_or_else(|e| e.into_inner()) = Sum::default();
    }
    FULL.store(0, Relaxed);
    ON.store(on, Relaxed);
}

#[inline]
fn on() -> bool {
    ON.load(Relaxed)
}

pub(super) fn sum(queue: usize, marks: &[Mark], t: &[u64]) {
    if !on() {
        return;
    }
    let mut sums = SUMS[queue].lock().unwrap_or_else(|e| e.into_inner());
    let sums = sums.get_or_insert_with(Default::default);
    for (k, mark) in marks.iter().enumerate() {
        let ticks = t[k + 1].saturating_sub(t[k]);
        let s = match sums.get_mut(mark.name.as_ref()) {
            Some(s) => s,
            None => sums.entry(mark.name.as_ref().to_owned()).or_default(),
        };
        s.stretches += 1;
        s.ticks += ticks;
        s.longest = s.longest.max(ticks);
    }
}

pub(super) fn span(queue: usize, span: &Span) {
    if on() {
        SPANS[queue].lock().unwrap_or_else(|e| e.into_inner()).spans.push(span.clone());
    }
    if queue == 0 && KEEP.load(Relaxed) {
        let mut recent = RECENT.lock().unwrap_or_else(|e| e.into_inner());
        recent.push_back([span.start, span.end, span.sent.submission, span.sent.clock]);
        while recent.len() > RECENT_MOST {
            recent.pop_front();
        }
    }
}

/// The graphics queue's lists landed lately, for the frame chain panel
/// (`crate::overlay::chain`), while it shows ([`keep`]): each list's first
/// and last timestamp, its submission's number and the queue's clock when
/// that was sent (0: not read).
static RECENT: Mutex<std::collections::VecDeque<[u64; 4]>> = Mutex::new(std::collections::VecDeque::new());
static KEEP: AtomicBool = AtomicBool::new(false);
const RECENT_MOST: usize = 16384;

pub(crate) fn keep(on: bool) {
    KEEP.store(on, Relaxed);
    if !on {
        RECENT.lock().unwrap_or_else(|e| e.into_inner()).clear();
    }
}

/// The lists [`keep`] kept, oldest landed first.
pub(crate) fn recent() -> Vec<[u64; 4]> {
    RECENT.lock().unwrap_or_else(|e| e.into_inner()).iter().copied().collect()
}

pub(super) fn read_back(queue: usize, ticks: u64) {
    if on() {
        READ_BACKS[queue].lock().unwrap_or_else(|e| e.into_inner()).add(ticks);
    }
}

pub(super) fn full() {
    if on() {
        FULL.fetch_add(1, Relaxed);
    }
}

/// One kind of work on a queue, or one part of the time between its lists,
/// in a take: its ticks, stretches and longest stretch.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct Ticks {
    pub(crate) ticks: u64,
    pub(crate) stretches: u64,
    pub(crate) longest: u64,
}

impl From<Sum> for Ticks {
    fn from(s: Sum) -> Ticks {
        Ticks { ticks: s.ticks, stretches: s.stretches, longest: s.longest }
    }
}

impl Ticks {
    pub(crate) fn add(&mut self, o: Ticks) {
        self.ticks += o.ticks;
        self.stretches += o.stretches;
        self.longest = self.longest.max(o.longest);
    }
}

/// The parts of the time between a queue's lists ([`Gaps`]), in order.
pub(crate) const GAPS: [&str; 8] = [
    "a submission not yet sent",
    "sent, not begun: no wait put on the queue",
    "sent, not begun: behind the copy queue",
    "sent, not begun: behind the other queue",
    "sent, not begun: behind the relay's fetch",
    "sent, not begun: behind several waits",
    "between the lists of one submission",
    "when a submission was sent not read",
];

/// A queue's take: its clock's ticks a second, its kinds, the parts of the
/// time between its lists ([`GAPS`]) and what the lists' read-backs of
/// their timestamps took by those measured (scaled to all).
#[derive(Default)]
pub(crate) struct Queue {
    pub(crate) kinds: Vec<(String, Ticks)>,
    pub(crate) gaps: [Ticks; GAPS.len()],
    pub(crate) read_backs: Ticks,
}

/// What landed since the last take, per host queue, and the marks full lists
/// did not take.
pub(crate) struct Take {
    pub(crate) queues: [Queue; 2],
    pub(crate) full: u64,
}

/// What landed since the last take. `hz`: each queue's clock's ticks a
/// second (for the late cut of [`Gaps`]).
pub(crate) fn take(hz: [u64; 2]) -> Take {
    let queues = std::array::from_fn(|queue| {
        let kinds: Vec<(String, Ticks)> = SUMS[queue]
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .take()
            .map(|sums| sums.into_iter().map(|(name, s)| (name, s.into())).collect())
            .unwrap_or_default();
        let gaps: Gaps =
            between_in(queue, &mut SPANS[queue].lock().unwrap_or_else(|e| e.into_inner()), hz[queue] * SENT_LATE_MS / 1000);
        let mut parts = [Ticks::default(); GAPS.len()];
        parts[0] = gaps.unsent.into();
        for (behind, s) in gaps.sent_behind.into_iter().enumerate() {
            let at = match behind {
                0 => 1,
                1 => 2,
                2 => 3,
                4 => 4,
                _ => 5,
            };
            parts[at].add(s.into());
        }
        parts[6] = gaps.inside.into();
        parts[7] = gaps.unknown.into();
        let mut read = std::mem::take(&mut *READ_BACKS[queue].lock().unwrap_or_else(|e| e.into_inner()));
        (read.ticks, read.stretches) = (read.ticks * super::PROBE_EVERY, read.stretches * super::PROBE_EVERY);
        Queue { kinds, gaps: parts, read_backs: read.into() }
    });
    Take { queues, full: FULL.swap(0, Relaxed) }
}
