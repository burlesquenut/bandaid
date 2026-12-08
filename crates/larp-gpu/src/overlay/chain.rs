//! The frame chain (F6, `LARP_CHAIN_PANEL=1`): what of the title's
//! threads and of the card each frame waited for, as events kept while the
//! panel shows, and the panel that walks them ([`walk`]).
//!
//! Events, per thread, into a ring of its own ([`Ring`]; written only by
//! its thread, no lock; read by the panels' thread, which drops what may
//! have been overwritten as it read): the title's waits on the host's
//! synchronisation objects and their signals (`larp_hle`'s wrappers of the
//! title's imports of them, [`wait`], [`signal`]), its `Sleep`s
//! (`crate::framewaits::title_sleep`), the calls of the title's the layer
//! times (`crate::framewaits::call`: `ExecuteCommandLists`, the present, the
//! frame events' waits), and the layer setting an event because a fence
//! reached its value ([`card_set`], `crate::fence`). Each with the
//! performance counter's time.
//!
//! Recording costs while the panel is hidden: the title's synchronisation
//! imports go through the wrappers only when `LARP_FRAME_CHAIN=1` or
//! `LARP_CHAIN_PANEL=1` is set at the start ([`installed`]); each then
//! reads one atomic ([`on`]) and calls the host's function. Without it the
//! imports are the host's and the panel says it has no waits to walk.

use std::cell::{Cell, UnsafeCell};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::{Acquire, Relaxed, Release}};
use std::sync::{Mutex, OnceLock};

pub(super) mod walk;

/// Whether the title's synchronisation imports are wrapped (read once,
/// at the title's load: `LARP_FRAME_CHAIN` or `LARP_CHAIN_PANEL` set and
/// not 0).
pub fn installed() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| {
        ["LARP_FRAME_CHAIN", "LARP_CHAIN_PANEL"]
            .iter()
            .any(|n| std::env::var(n).is_ok_and(|v| !matches!(v.trim(), "" | "0")))
    })
}

static ON: AtomicBool = AtomicBool::new(false);

/// Whether events are kept now (the chain panel shows).
#[inline(always)]
pub fn on() -> bool {
    ON.load(Relaxed)
}

pub(super) fn set(on: bool) {
    ON.store(on, Relaxed);
}

/// The performance counter now.
#[inline]
pub fn now() -> u64 {
    let mut t = 0i64;
    // SAFETY: plain query.
    unsafe { windows_sys::Win32::System::Performance::QueryPerformanceCounter(&mut t) };
    t as u64
}

/// The performance counter's ticks a second.
pub fn frequency() -> u64 {
    static F: OnceLock<u64> = OnceLock::new();
    *F.get_or_init(|| {
        let mut f = 0i64;
        // SAFETY: plain query.
        unsafe { windows_sys::Win32::System::Performance::QueryPerformanceFrequency(&mut f) };
        (f as u64).max(1)
    })
}

/// Nanoseconds as the performance counter's ticks.
fn ticks(ns: u64) -> u64 {
    (u128::from(ns) * u128::from(frequency()) / 1_000_000_000) as u64
}

/// What an event is.
pub(super) mod kind {
    /// A wait that ended: `obj` the object it ended on (0: none, a time-out),
    /// `sub` a [`super::wait_kind`].
    pub const WAIT: u8 = 1;
    /// A signal of `obj`, `sub` a [`super::signal_kind`].
    pub const SIGNAL: u8 = 2;
    /// A call of the title's the layer times: `sub` the
    /// `crate::framewaits::Call`.
    pub const CALL: u8 = 3;
    /// A `Sleep(extra)` from place `obj` (offset in the title's image plus
    /// one).
    pub const SLEEP: u8 = 4;
    /// The layer set event `obj`: a fence the title waits on reached its
    /// value.
    pub const CARD_SET: u8 = 5;
    /// Fence `obj` took a new value (what a title's poll of its memory
    /// reads).
    pub const FENCE: u8 = 6;
}

/// What a wait was on.
pub mod wait_kind {
    pub const OBJECT: u8 = 1;
    pub const CONDITION: u8 = 2;
    /// An exclusive slim lock held by another thread.
    pub const SLIM_LOCK: u8 = 3;
    /// A critical section held by another thread; `extra` its owner.
    pub const SECTION: u8 = 4;
    pub const ADDRESS: u8 = 5;
    /// A mutex of the C++ runtime (`_Mtx_lock`) that took long enough to
    /// have waited; nothing says who let it go.
    pub const RUNTIME_MUTEX: u8 = 6;
}

/// What a signal was.
pub mod signal_kind {
    pub const SET_EVENT: u8 = 1;
    pub const RELEASE_SEMAPHORE: u8 = 2;
    pub const RELEASE_MUTEX: u8 = 3;
    pub const WAKE: u8 = 4;
    pub const WAKE_ALL: u8 = 5;
    /// An exclusive slim lock let go while another thread waited for it.
    pub const RELEASE_SLIM_LOCK: u8 = 6;
    pub const WAKE_ADDRESS: u8 = 7;
}

/// One event: from `t0` for `dur` ticks of the performance counter.
#[derive(Clone, Copy, Default, Debug)]
#[repr(C)]
pub(super) struct Ev {
    pub(super) t0: u64,
    pub(super) obj: u64,
    pub(super) dur: u32,
    pub(super) extra: u32,
    pub(super) kind: u8,
    pub(super) sub: u8,
}

/// Events a thread keeps: more than a second's of the busiest title
/// thread's waits and signals.
const RING: usize = 1 << 15;

/// A thread's events, the last [`RING`].
pub(super) struct Ring {
    pub(super) tid: u32,
    /// Events written so far; event `i` is at `i % RING`.
    next: AtomicU64,
    evs: Box<[UnsafeCell<Ev>]>,
}

// SAFETY: written by its own thread only; read with the overwritten part
// dropped ([`Ring::since`]).
unsafe impl Sync for Ring {}

impl Ring {
    /// The events from number `from` on (or the oldest kept), and the
    /// number after the last.
    pub(super) fn since(&self, from: u64) -> (Vec<Ev>, u64) {
        let end = self.next.load(Acquire);
        let start = from.max(end.saturating_sub(RING as u64));
        let mut out: Vec<Ev> = (start..end)
            // SAFETY: inside the ring; a slot being written now is dropped below.
            .map(|i| unsafe { std::ptr::read_volatile(self.evs[(i % RING as u64) as usize].get()) })
            .collect();
        // What the writer reached meanwhile may have overwritten the oldest.
        let after = self.next.load(Acquire);
        let lost = after.saturating_sub(RING as u64).saturating_sub(start) as usize;
        out.drain(..lost.min(out.len()));
        (out, end)
    }
}

static RINGS: Mutex<Vec<&'static Ring>> = Mutex::new(Vec::new());

thread_local! {
    static MINE: Cell<Option<&'static Ring>> = const { Cell::new(None) };
}

pub(super) fn rings() -> Vec<&'static Ring> {
    RINGS.lock().unwrap_or_else(|e| e.into_inner()).clone()
}

fn put(e: Ev) {
    let ring = match MINE.get() {
        Some(r) => r,
        None => {
            // SAFETY: plain query.
            let tid = unsafe { windows_sys::Win32::System::Threading::GetCurrentThreadId() };
            let r: &'static Ring = Box::leak(Box::new(Ring {
                tid,
                next: AtomicU64::new(0),
                evs: (0..RING).map(|_| UnsafeCell::new(Ev::default())).collect(),
            }));
            RINGS.lock().unwrap_or_else(|e| e.into_inner()).push(r);
            MINE.set(Some(r));
            r
        }
    };
    let i = ring.next.load(Relaxed);
    // SAFETY: this thread's own ring; the reader drops a slot it may have
    // read while it was written.
    unsafe { std::ptr::write_volatile(ring.evs[(i % RING as u64) as usize].get(), e) };
    ring.next.store(i + 1, Release);
}

/// A wait of this thread's from `t0` (the performance counter) to now
/// ended on `obj` (0: none); `sub` a [`wait_kind`]. Kept only while [`on`].
pub fn wait(t0: u64, obj: u64, sub: u8, extra: u32) {
    let t1 = now();
    put(Ev { t0, obj, dur: t1.saturating_sub(t0).min(u64::from(u32::MAX)) as u32, extra, kind: kind::WAIT, sub });
}

/// This thread signals `obj` now; `sub` a [`signal_kind`].
pub fn signal(obj: u64, sub: u8) {
    put(Ev { t0: now(), obj, dur: 0, extra: 0, kind: kind::SIGNAL, sub });
}

/// The call `what` (`crate::framewaits::Call`) took `ns` up to now.
pub(crate) fn call(what: u8, ns: u64) {
    if on() {
        let t1 = now();
        let d = ticks(ns);
        put(Ev { t0: t1.saturating_sub(d), obj: 0, dur: d.min(u64::from(u32::MAX)) as u32, extra: 0, kind: kind::CALL, sub: what });
    }
}

/// A `Sleep(ms)` from `place` (offset plus one) slept `ns` up to now.
pub(crate) fn sleep(place: usize, ms: u32, ns: u64) {
    if on() {
        let t1 = now();
        let d = ticks(ns);
        put(Ev { t0: t1.saturating_sub(d), obj: place as u64, dur: d.min(u64::from(u32::MAX)) as u32, extra: ms, kind: kind::SLEEP, sub: 0 });
    }
}

/// The layer sets `event`: a fence reached the value it was asked for.
pub(crate) fn card_set(event: usize) {
    if on() {
        put(Ev { t0: now(), obj: event as u64, dur: 0, extra: 0, kind: kind::CARD_SET, sub: 0 });
    }
}

/// Fence `fence` takes a new value now (`crate::fence::set`).
pub(crate) fn fence_reached(fence: usize) {
    if on() {
        put(Ev { t0: now(), obj: fence as u64, dur: 0, extra: 0, kind: kind::FENCE, sub: 0 });
    }
}
