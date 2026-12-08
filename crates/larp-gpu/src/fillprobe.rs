//! bandaid, diagnostics (`LARP_FILL_PROBE=1`, off by default): whether the
//! transient descriptor tables the title fills repeat, which decides whether
//! a hook at the fill could hand the draws ready lists of host view slots
//! instead of the walk over each bound table's records (`crate::draw`,
//! `State::table_lists`). It changes nothing of what is recorded or sent.
//!
//! At each fill (`crate::tablefill::filled`, after the title's own fill on
//! the filling thread) the records of every entry the fill's layout names
//! are hashed with the layout and the entries' places: two fills of the same
//! hash hold the same records in the same places, so the lists a draw builds
//! from them would name the same host views. The hash is looked up in a
//! table of the hashes seen, each with the frame it was last seen in
//! (`crate::frame::current`): a fill is counted as new, as a repeat of one
//! in the same frame, of one in the frame before, or of one older. The table
//! holds 2^20 hashes by their top bits; a hash that pushes out another is
//! new, so the repeats counted are a floor.
//!
//! Said with the frame line, per frame: fills and their entries, by kind,
//! the distinct hashes of the frame (an estimate: fills new or not yet seen
//! in this frame), and the probe's own time.

use std::sync::OnceLock;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};

/// Whether `LARP_FILL_PROBE=1`; read once.
pub(crate) fn on() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| {
        let on = std::env::var("LARP_FILL_PROBE").is_ok_and(|v| v == "1");
        if on {
            tracing::info!(
                "bandaid fill probe (LARP_FILL_PROBE=1): each transient descriptor table fill hashed by its records, \
                 counted as new or a repeat (same frame, the frame before, older); a line with the frame line"
            );
        }
        on
    })
}

const BITS: u32 = 20;

/// The hashes seen: per slot the hash and the frame it was last seen in.
fn seen() -> &'static [[AtomicU64; 2]] {
    static SEEN: OnceLock<Box<[[AtomicU64; 2]]>> = OnceLock::new();
    SEEN.get_or_init(|| (0..1usize << BITS).map(|_| [AtomicU64::new(0), AtomicU64::new(0)]).collect())
}

/// The counts, summed since the last line.
#[derive(Clone, Copy)]
enum N {
    Fills,
    Entries,
    New,
    NewEntries,
    SameFrame,
    SameFrameEntries,
    LastFrame,
    LastFrameEntries,
    Older,
    OlderEntries,
    FirstInFrame,
    NoLayout,
    Nanos,
}
const COUNTS: usize = N::Nanos as usize + 1;
static COUNT: [AtomicU64; COUNTS] = [const { AtomicU64::new(0) }; COUNTS];

fn add(n: N, by: u64) {
    COUNT[n as usize].fetch_add(by, Relaxed);
}

fn mix(h: u64, w: u64) -> u64 {
    (h.rotate_left(5) ^ w).wrapping_mul(0x517c_c1b7_2722_0a95)
}

thread_local! {
    static ENTRIES: std::cell::RefCell<Vec<u32>> = const { std::cell::RefCell::new(Vec::new()) };
}

/// The title has filled the table at `table` as `layout` lays it out (on
/// this thread, just now).
pub(crate) fn filled(table: u64, layout: u64) {
    if !on() {
        return;
    }
    let t0 = std::time::Instant::now();
    let frame = crate::frame::current() + 1;
    let hashed = ENTRIES.with_borrow_mut(|entries| {
        entries.clear();
        crate::tablefill::entries(crate::tablefill::Described::Transient(layout), entries)?;
        let mut h = mix(0x9e37_79b9_7f4a_7c15, layout);
        for &e in entries.iter() {
            let k = u64::from(e & crate::tablefill::INDEX);
            h = mix(h, u64::from(e));
            let at = table + k * 32;
            for w in 0..4 {
                // SAFETY: the entry's 32-byte record in the table the title
                // has just filled whole on this thread (the layout names it).
                h = mix(h, unsafe { ((at + w * 8) as *const u64).read_unaligned() });
            }
        }
        Some((h | 1, entries.len() as u64))
    });
    let Some((h, n)) = hashed else {
        add(N::NoLayout, 1);
        return;
    };
    add(N::Fills, 1);
    add(N::Entries, n);
    let slot = &seen()[(h >> (64 - BITS)) as usize];
    let (kind, entries) = if slot[0].load(Relaxed) == h {
        let last = slot[1].swap(frame, Relaxed);
        if last == frame {
            (N::SameFrame, N::SameFrameEntries)
        } else {
            add(N::FirstInFrame, 1);
            if last + 1 == frame { (N::LastFrame, N::LastFrameEntries) } else { (N::Older, N::OlderEntries) }
        }
    } else {
        slot[0].store(h, Relaxed);
        slot[1].store(frame, Relaxed);
        add(N::FirstInFrame, 1);
        (N::New, N::NewEntries)
    };
    add(kind, 1);
    add(entries, n);
    add(N::Nanos, t0.elapsed().as_nanos() as u64);
}

/// What `crate::draw`'s `readable` did for an entry a stage reads (its work
/// beside finding the view): the kinds counted.
pub(crate) const R_NOTHING: usize = 0;
pub(crate) const R_HELD_FIRST: usize = 1;
pub(crate) const R_HELD_AGAIN: usize = 2;
pub(crate) const R_REFRESH: usize = 3;
pub(crate) const R_GPU_WRITES: usize = 4;
pub(crate) const R_TEX_PLAIN: usize = 5;
pub(crate) const R_TEX_DEPTH: usize = 6;
pub(crate) const R_TEX_PLACED: usize = 7;
pub(crate) const R_TEX_ALIAS: usize = 8;
pub(crate) const R_TEX_CAST_WRITTEN: usize = 9;
pub(crate) const R_TEX_UNORDERED: usize = 10;
const R_NAMES: [&str; 11] = [
    "a view of nothing",
    "a buffer copy the layer owns (fed heap, pieces, card-owned, buffer object), its first use in the list",
    "the same, used again in the list",
    "a buffer copy of title memory that needs a refresh step",
    "a buffer the shader may write (copy back declared)",
    "a texture read, plain (the title fills or the host writes it)",
    "a depth texture read",
    "a texture view the title placed",
    "a texture alias copied on the host",
    "a texture read through a cast by the command that writes it",
    "a texture written through unordered access",
];
static READABLE: [AtomicU64; 11] = [const { AtomicU64::new(0) }; 11];

#[inline]
pub(crate) fn readable(kind: usize) {
    if on() {
        READABLE[kind].fetch_add(1, Relaxed);
    }
}

/// The line, per frame over `frames` frames since the last; the counts start
/// again.
pub(crate) fn report(frames: f64) {
    if !on() || frames < 1.0 {
        return;
    }
    let v: Vec<f64> = COUNT.iter().map(|c| c.swap(0, Relaxed) as f64 / frames).collect();
    let fills = v[N::Fills as usize].max(1e-9);
    let pct = |n: N| 100.0 * v[n as usize] / fills;
    let entries = v[N::Entries as usize].max(1e-9);
    let epct = |n: N| 100.0 * v[n as usize] / entries;
    tracing::info!(
        "bandaid fill probe, a frame: {:.0} fills, {:.0} entries; new {:.1}% ({:.1}% of entries), repeat in the same frame \
         {:.1}% ({:.1}%), of the frame before {:.1}% ({:.1}%), older {:.1}% ({:.1}%); distinct in the frame about {:.0}; \
         no layout {:.1}; the probe {:.3} ms",
        v[N::Fills as usize],
        v[N::Entries as usize],
        pct(N::New),
        epct(N::NewEntries),
        pct(N::SameFrame),
        epct(N::SameFrameEntries),
        pct(N::LastFrame),
        epct(N::LastFrameEntries),
        pct(N::Older),
        epct(N::OlderEntries),
        v[N::FirstInFrame as usize],
        v[N::NoLayout as usize],
        v[N::Nanos as usize] / 1e6,
    );
    let kinds: Vec<String> =
        READABLE.iter().zip(R_NAMES).map(|(c, name)| format!("{name} {:.1}", c.swap(0, Relaxed) as f64 / frames)).collect();
    tracing::info!("bandaid fill probe, what making an entry readable did, a frame: {}", kinds.join("; "));
}
