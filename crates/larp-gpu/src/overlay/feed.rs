//! What the CPU and GPU panels ([`super::cpu`], [`super::gpu`]) read that
//! the layer counts as it runs, and the switch that says what is counted.
//!
//! The switch ([`gate`]): one atomic, read where the counting is. Its bits
//! are [`CARD`], the card's timestamps and their sums by what ran
//! (`crate::cardzones`, `LARP_CARD_TIMES`; with it the table counts of
//! `crate::tablefill`), and [`WAITS`], the title's calls, waits and
//! `Sleep`s in the layer (`crate::framewaits`) and the per-thread tallies
//! below. With `LARP_CARD_TIMES` set both are on for the whole run, as
//! before; else both are on only while the GPU or the chain panel shows
//! ([`want`]). Read the first time anything asks, which also shows a panel
//! asked for in the environment (`LARP_CHAIN_PANEL`, `LARP_GPU_PANEL`).
//!
//! Per-thread tallies ([`Tally`]): each thread that the counting meets gets
//! one, leaked, kept in a list the panels read; it counts into its own
//! atomics (no lock, no line shared with another thread). They only grow:
//! a panel keeps what it read before and takes the difference.
//!
//! The frame line's figures of its last second ([`second`]) and the fed
//! heap's ([`heap_second`]) are kept as atomics, as `super::perf` keeps
//! its own.

use std::cell::Cell;
use std::sync::Mutex;
use std::sync::atomic::{AtomicU8, AtomicU32, AtomicU64, AtomicUsize, Ordering::Relaxed};

/// The card's timestamps and their sums (`crate::cardzones::times`).
pub(crate) const CARD: u8 = 1;
/// The layer's counts of the title's frame (`crate::framewaits`), the table
/// counts and the per-thread tallies.
pub(crate) const WAITS: u8 = 2;
/// `LARP_CARD_TIMES` is set: [`CARD`] and [`WAITS`] stay on.
const ENV: u8 = 4;
/// The environment was read.
const READ: u8 = 0x80;

static GATE: AtomicU8 = AtomicU8::new(0);

/// What is counted now ([`CARD`], [`WAITS`] bits): one atomic load.
#[inline(always)]
pub(crate) fn gate() -> u8 {
    match GATE.load(Relaxed) {
        0 => init(),
        g => g,
    }
}

/// Whether [`WAITS`] is on.
#[inline(always)]
pub(crate) fn counting() -> bool {
    gate() & WAITS != 0
}

#[cold]
fn init() -> u8 {
    let env = std::env::var("LARP_CARD_TIMES").is_ok_and(|value| !value.is_empty() && value != "0");
    let value = READ | if env { CARD | WAITS | ENV } else { 0 };
    if GATE.compare_exchange(0, value, Relaxed, Relaxed).is_ok() {
        super::panels::from_environment();
    }
    GATE.load(Relaxed)
}

/// What a panel needs counted: `card` and `waits` on or off (each stays
/// on while `LARP_CARD_TIMES` is set). Returns whether the card's
/// timestamps were off and are on now (the caller starts their sums
/// afresh).
pub(crate) fn want(card: bool, waits: bool) -> bool {
    static CHANGING: Mutex<()> = Mutex::new(());
    let _changing = CHANGING.lock().unwrap_or_else(|e| e.into_inner());
    let before = gate();
    let mut after = before & (READ | ENV);
    if before & ENV != 0 || card {
        after |= CARD | WAITS;
    }
    if waits {
        after |= WAITS;
    }
    GATE.store(after, Relaxed);
    before & CARD == 0 && after & CARD != 0
}

// ------------------------------------------------------------ tallies

/// The layer's calls of the title's that `crate::framewaits` times: as
/// its `Call`, in its order.
pub(crate) const CALLS: usize = 6;

/// The `Sleep` places a thread keeps apart; further ones are summed in
/// the last.
pub(crate) const SLEEP_PLACES: usize = 12;

/// A `Sleep` place of a thread's: the place (its offset in the title's
/// image plus one; 0: none yet), the most milliseconds asked, and calls,
/// nanoseconds asleep and nanoseconds between the calls of a loop.
pub(crate) struct SleepPlace {
    pub(crate) at: AtomicUsize,
    pub(crate) most: AtomicU32,
    pub(crate) sums: [AtomicU64; 3],
}

/// One thread's counts, from its first counted event on.
pub(crate) struct Tally {
    pub(crate) tid: u32,
    /// Draws and dispatches recorded (`crate::framewaits::happened`).
    pub(crate) draws: AtomicU64,
    /// Lists reset for recording (`crate::list`'s reset).
    pub(crate) lists: AtomicU64,
    /// Per call: calls and nanoseconds inside.
    pub(crate) calls: [[AtomicU64; 2]; CALLS],
    /// Waits for a frame event that slept: count and nanoseconds asleep.
    pub(crate) event_sleeps: [AtomicU64; 2],
    pub(crate) sleeps: [SleepPlace; SLEEP_PLACES],
}

static TALLIES: Mutex<Vec<&'static Tally>> = Mutex::new(Vec::new());

thread_local! {
    static MINE: Cell<Option<&'static Tally>> = const { Cell::new(None) };
}

/// This thread's tally, made at its first use.
fn mine() -> &'static Tally {
    if let Some(t) = MINE.get() {
        return t;
    }
    // SAFETY: plain query.
    let tid = unsafe { windows_sys::Win32::System::Threading::GetCurrentThreadId() };
    let t: &'static Tally = Box::leak(Box::new(Tally {
        tid,
        draws: AtomicU64::new(0),
        lists: AtomicU64::new(0),
        calls: [const { [const { AtomicU64::new(0) }; 2] }; CALLS],
        event_sleeps: [const { AtomicU64::new(0) }; 2],
        sleeps: [const { SleepPlace { at: AtomicUsize::new(0), most: AtomicU32::new(0), sums: [const { AtomicU64::new(0) }; 3] } };
            SLEEP_PLACES],
    }));
    TALLIES.lock().unwrap_or_else(|e| e.into_inner()).push(t);
    MINE.set(Some(t));
    t
}

/// Every thread's tally so far.
pub(crate) fn tallies() -> Vec<&'static Tally> {
    TALLIES.lock().unwrap_or_else(|e| e.into_inner()).clone()
}

/// A draw or dispatch recorded on this thread. The caller checked
/// [`counting`].
#[inline]
pub(crate) fn drew() {
    mine().draws.fetch_add(1, Relaxed);
}

/// A list reset for recording on this thread (`crate::list`'s reset).
#[inline]
pub(crate) fn list_reset() {
    if counting() {
        mine().lists.fetch_add(1, Relaxed);
    }
}

/// A call `what` (`crate::framewaits::Call` as a number) took `ns` on this
/// thread. The caller checked [`counting`].
pub(crate) fn called(what: usize, ns: u64) {
    let c = &mine().calls[what.min(CALLS - 1)];
    c[0].fetch_add(1, Relaxed);
    c[1].fetch_add(ns, Relaxed);
}

/// A wait for a frame event slept `ns` on this thread.
pub(crate) fn event_slept(ns: u64) {
    let s = &mine().event_sleeps;
    s[0].fetch_add(1, Relaxed);
    s[1].fetch_add(ns, Relaxed);
}

/// A `Sleep(ms)` from place `key` (offset plus one) on this thread slept
/// `ns`, `between` nanoseconds after this thread's last one from the same
/// place where that was a loop.
pub(crate) fn slept_at(key: usize, ms: u32, ns: u64, between: u64) {
    let t = mine();
    let place = t
        .sleeps
        .iter()
        .take(SLEEP_PLACES - 1)
        .find(|p| match p.at.load(Relaxed) {
            0 => p.at.compare_exchange(0, key, Relaxed, Relaxed).err().unwrap_or(key) == key,
            at => at == key,
        })
        .unwrap_or(&t.sleeps[SLEEP_PLACES - 1]);
    place.most.fetch_max(ms, Relaxed);
    place.sums[0].fetch_add(1, Relaxed);
    place.sums[1].fetch_add(ns, Relaxed);
    place.sums[2].fetch_add(between, Relaxed);
}

/// From a title's signal of a fence to its value: count, microseconds
/// (all fences), since the start.
pub(crate) static FENCE_REACHED: [AtomicU64; 2] = [const { AtomicU64::new(0) }; 2];

pub(crate) fn fence_reached(us: u64) {
    FENCE_REACHED[0].fetch_add(1, Relaxed);
    FENCE_REACHED[1].fetch_add(us, Relaxed);
}

// ------------------------------------------------------------ the frame line's second

/// The frame line's figures of its last second ([`second`]), as f32 bits;
/// [`SECONDS`] counts the seconds stored.
pub(crate) static SECOND: [AtomicU32; SECOND_FIGURES] = [const { AtomicU32::new(0) }; SECOND_FIGURES];
pub(crate) static SECONDS: AtomicU64 = AtomicU64::new(0);

/// The figures of [`second`], in order.
pub(crate) const SECOND_FIGURES: usize = 9;
pub(crate) mod figure {
    /// Ms a frame preparing submissions, and of it the title memory copies.
    pub(crate) const PREPARING: usize = 1;
    pub(crate) const COPIES: usize = 2;
    /// Ms a frame the submitting thread waited for the card (the frame
    /// line's "on the GPU").
    pub(crate) const ON_GPU: usize = 3;
    /// Ms a frame copying back, MB copied back (5: MB a frame copied
    /// in, 7: the card's busy share by the frame line's clock, 8: draws a
    /// frame; 0: frame ms).
    pub(crate) const BACK: usize = 4;
    pub(crate) const BACK_MB: usize = 6;
}

/// The frame line's second (`crate::host`), only while a panel shows.
pub(crate) fn second(v: [f64; SECOND_FIGURES]) {
    if !super::panels::any() {
        return;
    }
    for (cell, v) in SECOND.iter().zip(v) {
        cell.store((v as f32).to_bits(), Relaxed);
    }
    SECONDS.fetch_add(1, Relaxed);
}

/// The fed heap's last second (`crate::heapfeed::line`): copies queued a
/// frame, their MB a frame, and the microseconds a frame the feed's lock
/// was held by announcements; f32 bits.
pub(crate) static HEAP: [AtomicU32; 3] = [const { AtomicU32::new(u32::MAX) }; 3];

pub(crate) fn heap_second(copies: f64, mb: f64, lock_us: f64) {
    if !super::panels::any() {
        return;
    }
    for (cell, v) in HEAP.iter().zip([copies, mb, lock_us]) {
        cell.store((v as f32).to_bits(), Relaxed);
    }
}

/// An f32 kept as bits, `None` for the bits of NaN.
pub(crate) fn figure_of(cell: &AtomicU32) -> Option<f64> {
    let v = f32::from_bits(cell.load(Relaxed));
    (!v.is_nan()).then_some(f64::from(v))
}

/// A [`Tally`]'s counts at one moment, or their difference over a time.
#[derive(Clone, Copy, Default)]
pub(crate) struct TallySnap {
    pub(crate) draws: u64,
    pub(crate) lists: u64,
    pub(crate) calls: [[u64; 2]; CALLS],
    pub(crate) event_sleeps: [u64; 2],
    /// Per place: the place (offset plus one, 0 none), the most ms asked,
    /// calls, ns asleep, ns between a loop's calls.
    pub(crate) sleeps: [(usize, u32, [u64; 3]); SLEEP_PLACES],
}

impl TallySnap {
    fn of(t: &Tally) -> TallySnap {
        TallySnap {
            draws: t.draws.load(Relaxed),
            lists: t.lists.load(Relaxed),
            calls: t.calls.each_ref().map(|c| c.each_ref().map(|v| v.load(Relaxed))),
            event_sleeps: t.event_sleeps.each_ref().map(|v| v.load(Relaxed)),
            sleeps: t.sleeps.each_ref().map(|p| (p.at.load(Relaxed), p.most.load(Relaxed), p.sums.each_ref().map(|v| v.load(Relaxed)))),
        }
    }

    /// What was counted since `before` (none: since the start).
    pub(crate) fn since(&self, before: Option<&TallySnap>) -> TallySnap {
        let Some(b) = before else { return *self };
        let mut d = *self;
        d.draws -= b.draws.min(d.draws);
        d.lists -= b.lists.min(d.lists);
        for (c, b) in d.calls.iter_mut().zip(&b.calls) {
            for (v, b) in c.iter_mut().zip(b) {
                *v -= (*b).min(*v);
            }
        }
        for (v, b) in d.event_sleeps.iter_mut().zip(&b.event_sleeps) {
            *v -= (*b).min(*v);
        }
        for (p, b) in d.sleeps.iter_mut().zip(&b.sleeps) {
            if p.0 == b.0 {
                for (v, b) in p.2.iter_mut().zip(&b.2) {
                    *v -= (*b).min(*v);
                }
            }
        }
        d
    }
}

/// Every thread's counts now, by thread id.
pub(crate) fn snapshot() -> std::collections::HashMap<u32, TallySnap> {
    tallies().into_iter().map(|t| (t.tid, TallySnap::of(t))).collect()
}
