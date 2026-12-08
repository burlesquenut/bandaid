//! Which of the host's processors the title runs on.
//!
//! The console is uniform: eight cores of one kind with two hardware
//! threads each, seven of them the title's, which are the fourteen
//! processors its masks count. The title places its threads by those
//! numbers with `SetThreadGroupAffinity`, its only placement call (the five
//! recording threads share 8 to 12). On the console that only keeps groups
//! of threads apart; it says nothing about which of a host's cores are the
//! better ones, and a host has kinds: cores with a larger shared cache, or
//! cores of a faster class.
//!
//! `LARP_CORES` says what is done:
//! - `fast`, the default: the threads that run the title are bound to the
//!   host's better cores ([`better`]), with the layer's threads that do a
//!   frame's work beside them, and the title's masks are not passed on: the
//!   host's scheduler spreads those threads over those cores. Every other
//!   thread runs on all the processors the process was started with, so
//!   that compiles and writes do not take processors from the title's
//!   threads while the others idle: the layer's pipeline workers, its
//!   writers and watchers, the emulated console units (storage, XMA), and
//!   the host libraries' threads (the host D3D12's, the card driver's, the
//!   host's thread pool). The process itself is not bound: a thread's mask
//!   must lie inside its process's. A new thread starts with its process's
//!   mask, not its creator's (on Windows; Wine's server does the same), so
//!   each thread is bound by itself, before it runs anything of its own:
//!   - the title's main thread first thing (`spawn_main`'s start, [`title_thread`]);
//!   - every thread a title image creates: the title's `CreateThread` is
//!     this module's, which creates it suspended and binds it ([`CreateThread`]);
//!   - the layer's threads that run title code (the task queues' workers,
//!     delayed deliveries and completions, input callbacks, suspend
//!     routines) as each starts ([`title_thread`]);
//!   - the layer's frame threads as each starts (`larp_gpu::on_frame_thread`).
//!
//!   A mask a title image gives a thread with `SetThreadAffinityMask` (the
//!   video library's, for its own threads: one console processor) is not
//!   passed on either ([`SetThreadAffinityMask`]): it would take the thread
//!   off those cores, or put it on one processor of them.
//!
//!   A thread the card driver starts from the host's own side under Proton
//!   is not a Windows thread: it takes its creator's mask (Linux), which is
//!   all of the process's processors unless a bound thread created it. A host
//!   whose cores are all alike to the process binds nothing.
//! - `title`: the process is not bound, and a mask of console processors is
//!   translated: each console processor is one host core, taken in the
//!   host's order, and the thread may run on every hardware thread of the
//!   cores its mask names. (The call as it was put the five recording
//!   threads on two cores and a half on Windows, which numbers a core's two
//!   hardware threads next to each other: the other hardware thread of a
//!   recording thread's core busy for 76 to 84% of its running time, kernel
//!   traces.) A host that cannot give each console processor
//!   a core of its own gets no placement.
//! - `free`: nothing is bound and no mask is passed on.
//! - `split`, `split2` (larp-cores): the title's recording threads on one
//!   hardware thread of each best core, its small-job pools apart from them,
//!   everything else as `fast`; from the host's description, with `fast`
//!   where the host gives no split (the text at [`split_plan`]).
#![allow(non_snake_case)]
// Title code calls this through its import table, passing pointers the real
// API would trust.
#![allow(clippy::not_unsafe_ptr_arg_deref)]

use std::ffi::c_void;
use std::sync::atomic::AtomicU64;
use std::sync::atomic::Ordering::Relaxed;
use std::sync::{Mutex, OnceLock};

use crate::modules::files::host;
use crate::{HleModule, hle_export};

/// `GROUP_AFFINITY`.
#[repr(C)]
#[derive(Clone, Copy)]
pub struct GroupAffinity {
    mask: usize,
    group: u16,
    reserved: [u16; 3],
}

/// Processors the console gives a title, numbered from 0.
const CONSOLE_PROCESSORS: usize = 14;

/// Why the host has no core for each console processor.
#[derive(Clone, Copy)]
enum NoCores {
    /// The host would not describe its cores.
    NotTold,
    /// Its processors are in more than one group: a thread's mask names
    /// processors of one group only.
    Groups,
    /// It has this many cores of its fastest kind, fewer than the console
    /// has processors.
    Few(usize),
}

/// The host's cores of its fastest kind in the host's order, as the mask of
/// each core's processors: the first [`CONSOLE_PROCESSORS`] of them, one
/// for each console processor.
fn cores() -> &'static Result<[u64; CONSOLE_PROCESSORS], NoCores> {
    static CORES: OnceLock<Result<[u64; CONSOLE_PROCESSORS], NoCores>> = OnceLock::new();
    CORES.get_or_init(|| {
        let cores = host_cores();
        match &cores {
            Ok(cores) => tracing::info!(
                "thread placement: a console processor is a host core; console processors 0 to {} are the host's \
                 processors {}",
                CONSOLE_PROCESSORS - 1,
                cores.iter().map(|&core| listed(core)).collect::<Vec<_>>().join(", ")
            ),
            Err(why) => tracing::info!(
                "thread placement: the host has no core for each of the console's {CONSOLE_PROCESSORS} processors \
                 ({}); the title's placement of its threads is not passed on",
                match why {
                    NoCores::NotTold => "it would not describe its cores".to_owned(),
                    NoCores::Groups => "its processors are in more than one group".to_owned(),
                    NoCores::Few(cores) => format!("it has {cores} cores of its fastest kind"),
                }
            ),
        }
        cores
    })
}

/// `RelationProcessorCore`.
const CORE: u32 = 0;
/// `RelationCache`.
const CACHE: u32 = 2;

/// The host's description of itself by `relation`
/// (`GetLogicalProcessorInformationEx`): of each entry, its bytes.
fn described(relation: u32) -> Option<Vec<Vec<u8>>> {
    let describe = host!("kernel32.dll", "GetLogicalProcessorInformationEx": extern "system" fn(u32, *mut u8, *mut u32) -> i32);
    let mut len = 0u32;
    describe(relation, std::ptr::null_mut(), &mut len);
    // (In 8-byte words: the entries hold 8-byte masks.)
    let mut words = vec![0u64; (len as usize).div_ceil(8)];
    if len == 0 || describe(relation, words.as_mut_ptr().cast(), &mut len) == 0 {
        return None;
    }
    let bytes: Vec<u8> = words.iter().flat_map(|w| w.to_le_bytes()).take(len as usize).collect();
    let mut entries = Vec::new();
    let mut at = 0;
    while at + 8 <= bytes.len() {
        let size = word(&bytes, at + 4, 4) as usize;
        if size < 8 || at + size > bytes.len() {
            return None;
        }
        if word(&bytes, at, 4) as u32 == relation {
            entries.push(bytes[at..at + size].to_vec());
        }
        at += size;
    }
    Some(entries)
}

/// The `n` bytes of `bytes` at `at` as a number.
fn word(bytes: &[u8], at: usize, n: usize) -> u64 {
    bytes[at..at + n].iter().rev().fold(0u64, |v, &b| v << 8 | u64::from(b))
}

/// The host's cores: of each, its efficiency class and its processors.
fn classed_cores() -> Result<Vec<(u8, u64)>, NoCores> {
    /// A `SYSTEM_LOGICAL_PROCESSOR_INFORMATION_EX` of a core with one group:
    /// relationship and size, flags, efficiency class, 20 reserved bytes,
    /// the group count at 30, the group's mask at 32 and its number at 40.
    const ENTRY: usize = 48;
    let mut found = Vec::new();
    for entry in described(CORE).ok_or(NoCores::NotTold)? {
        if entry.len() < ENTRY {
            return Err(NoCores::NotTold);
        }
        if word(&entry, 30, 2) != 1 || word(&entry, 40, 2) != 0 {
            return Err(NoCores::Groups);
        }
        found.push((entry[9], word(&entry, 32, 8)));
    }
    Ok(found)
}

/// bandaid (`LARP_SYNC=spin`, chainwaits): the processors of the host's cores below its fastest efficiency class
/// (none where the cores are all alike, or the host does not say).
pub(crate) fn slow_processors() -> u64 {
    static SLOW: OnceLock<u64> = OnceLock::new();
    *SLOW.get_or_init(|| {
        let Ok(cores) = classed_cores() else { return 0 };
        let Some(fastest) = cores.iter().map(|core| core.0).max() else { return 0 };
        cores.iter().filter(|core| core.0 < fastest).fold(0, |all, core| all | core.1)
    })
}

/// The host's better cores, as a mask of their processors: of its cores of
/// the fastest class, those under the largest third-level cache where the
/// sizes of those caches differ (a processor with the stacked cache on one
/// half of its cores), else all of that class. `None` where the host does
/// not describe its cores or has several processor groups.
fn better() -> Option<u64> {
    /// A cache's entry: its level at 8, its size at 12, its processors'
    /// mask at 40 and their group at 48.
    const ENTRY: usize = 56;
    let cores = classed_cores().ok()?;
    let fastest = cores.iter().map(|core| core.0).max()?;
    let fast = cores.iter().filter(|core| core.0 == fastest).fold(0, |all, core| all | core.1);
    // (size, the processors under it) of each third-level cache over them.
    let caches: Vec<(u64, u64)> = described(CACHE)
        .unwrap_or_default()
        .iter()
        .filter(|entry| entry.len() >= ENTRY && entry[8] == 3 && word(entry, 48, 2) == 0)
        .map(|entry| (word(entry, 12, 4), word(entry, 40, 8)))
        .filter(|cache| cache.1 & fast != 0)
        .collect();
    let largest = caches.iter().map(|cache| cache.0).max();
    let under = caches.iter().filter(|cache| Some(cache.0) == largest).fold(0, |all, cache| all | cache.1);
    Some(if under & fast != 0 { under & fast } else { fast })
}

/// What `LARP_CORES` asks for (the module's text).
#[derive(Clone, Copy, PartialEq)]
enum Mode {
    Fast,
    Title,
    Free,
    // larp-cores: the split placements ([`split_plan`]).
    Split,
    Split2,
}

/// The mode, read when first asked ([`start`]).
fn mode() -> Mode {
    static MODE: OnceLock<Mode> = OnceLock::new();
    *MODE.get_or_init(|| {
        let mode = match std::env::var("LARP_CORES").as_deref().map(str::trim) {
            Ok("title") => Mode::Title,
            Ok("free") => Mode::Free,
            Ok("split") => Mode::Split,   // larp-cores
            Ok("split2") => Mode::Split2, // larp-cores
            // bandaid: `spill` is `fast` here; `larp_gpu`'s `front` lifts the binding of the threads it names.
            // bandaid: `smt` is `fast` here too; `larp_gpu`'s `front` places the threads by kind
            // (`smt_title_place`).
            Ok("fast") | Ok("spill") | Ok("smt") | Err(_) => Mode::Fast,
            Ok(other) => {
                tracing::warn!("thread placement: LARP_CORES={other} is none of fast, title, free, split and split2; fast is used");
                Mode::Fast
            }
        };
        if mode == Mode::Free {
            tracing::info!("thread placement: LARP_CORES=free; nothing is bound");
        }
        mode
    })
}

/// Reads the mode and, in [`Mode::Fast`], which processors threads are
/// bound to, and has the layer's frame threads bound as they start. Called
/// once, before any title code runs.
pub fn start() {
    // bandaid: whether `VirtualQuery` calls are timed and whether the record of writable memory is kept is read
    // here, not first inside the loader's exception handler.
    larp_tracy::vq::on();
    larp_tracy::writable::on();
    // bandaid: the count of the translating threads of deferred lists comes from the host's processors.
    larp_gpu::on_defer_workers(defer_workers);
    if bound_to().is_some() {
        larp_gpu::on_frame_thread(frame_thread);
        #[cfg(feature = "diagnostics")]
        larp_gpu::on_report(report);
    }
}

/// The processors the title's threads and the layer's frame threads are
/// bound to (the module's text): in [`Mode::Fast`] the host's better cores
/// within the process's processors, where they are fewer than those;
/// otherwise none, and nothing is bound.
fn bound_to() -> Option<usize> {
    static BOUND: OnceLock<Option<usize>> = OnceLock::new();
    *BOUND.get_or_init(|| match mode() {
        Mode::Fast => chosen(),
        // larp-cores: the split modes bind every thread they cannot tell apart where "fast" would; where the
        // host gives no split, they are "fast" ([`split`]).
        Mode::Split | Mode::Split2 => match split() {
            Some(plan) => Some(plan.other as usize),
            None => chosen(),
        },
        _ => None,
    })
}

// ---------------------------------------------------------------- larp-cores: the split placements
//
// `LARP_CORES=split` / `split2` (larp-cores; the default stays `fast`). Three kinds of thread, told apart where they
// are bound:
// - the title's recording threads: the title places each with `SetThreadGroupAffinity` on console processors 8 to
//   12 only (the five of its build; the ones larp adds, `apps/larp` `subrender.rs`, are made by the same code of
//   the title once its count is raised, and placed by it the same way);
//   (measured: the title also places its main thread and some of its other workers on 8 to 12, so they share the
//   recording threads' processors);
// - the title's small-job pools: every other thread the title places on some of the console processors, not all
//   (measured: one pool on 0 to 7);
// - everything else: threads the title never places (its main thread, threads it leaves unplaced), threads it places
//   on all fourteen console processors (measured: its render thread and its submit thread, 0 to 13), the layer's
//   frame threads, and a call whose mask is not one of console processors: "other", bound as `fast` binds.
// A thread is "other" from its start (`CreateThread`) until the title places it.
//
// Where each kind runs, from the host's own description (`GetLogicalProcessorInformationEx`), within the process's
// processors:
// - the best cores: those of the highest efficiency class, under the largest third-level cache where those sizes
//   differ (as `fast`'s [`better`]); "lower" cores: every other core of the process;
// - recording threads: one hardware thread (the lowest-numbered) of each best core;
// - small-job pools: `split`: the lower cores; on a host without lower cores, the other hardware threads of the
//   best cores; `split2`: both the lower cores and the other hardware threads of the best cores;
// - other: all hardware threads of the best cores (as `fast`).
// What it does where a piece is missing (one line in the log at start says which):
// - no lower cores (cores all alike): the pools get the best cores' other hardware threads (split = split2);
// - no second hardware threads (SMT off, or cores without it) and no lower cores: no split: `fast`;
// - fewer best cores than half the recording threads: the recording threads get both hardware threads of the best
//   cores, and the pools the lower cores; without lower cores: `fast`;
// - several processor groups or more than 64 processors, or a host that does not describe its cores: `fast` (which
//   binds nothing there);
// - a process started on fewer processors: everything is cut to them; a kind left with none: `fast`.

/// A host core as the split sees it (larp-cores): its efficiency class, the size of the third-level cache over it
/// (0: none told) and its processors.
#[derive(Clone, Copy, Debug)]
pub struct HostCore {
    pub class: u8,
    pub l3: u64,
    pub mask: u64,
}

/// Where each kind of thread runs in a split (larp-cores): masks of the host's processors.
#[derive(Clone, Debug, PartialEq)]
pub struct SplitPlan {
    pub recording: u64,
    pub pools: u64,
    pub other: u64,
    /// What was done, for the log.
    pub said: String,
}

/// The split for `cores` within the process's processors `allowed` (larp-cores; the text above). `Err`: why
/// there is none, and `fast` is used.
pub fn split_plan(cores: &[HostCore], allowed: u64, split2: bool, recording_threads: usize) -> Result<SplitPlan, String> {
    let cores: Vec<HostCore> = cores.iter().map(|c| HostCore { mask: c.mask & allowed, ..*c }).filter(|c| c.mask != 0).collect();
    let Some(fastest) = cores.iter().map(|c| c.class).max() else {
        return Err("none of the host's cores is the process's".into());
    };
    let top: Vec<&HostCore> = cores.iter().filter(|c| c.class == fastest).collect();
    let largest = top.iter().map(|c| c.l3).max().unwrap_or(0);
    let best: Vec<&HostCore> = top.into_iter().filter(|c| c.l3 == largest).collect();
    let best_mask = best.iter().fold(0, |m, c| m | c.mask);
    let first = best.iter().fold(0, |m, c| m | (c.mask & c.mask.wrapping_neg()));
    let second = best_mask & !first;
    let lower = cores.iter().fold(0, |m, c| m | c.mask) & !best_mask;
    let n_best = best.len();
    let mut notes = vec![format!(
        "{n_best} best cores ({} hardware threads), {} lower processors",
        best_mask.count_ones(),
        lower.count_ones()
    )];
    let (recording, pools) = if n_best * 2 < recording_threads {
        if lower == 0 {
            return Err(format!(
                "{n_best} best cores for {recording_threads} recording threads and no lower cores for the pools"
            ));
        }
        notes.push(format!("fewer best cores than half the {recording_threads} recording threads: they get both hardware threads"));
        (best_mask, lower)
    } else if split2 {
        if lower | second == 0 {
            return Err("no lower cores and no second hardware threads".into());
        }
        (first, lower | second)
    } else if lower != 0 {
        (first, lower)
    } else if second != 0 {
        notes.push("no lower cores: the pools get the best cores' second hardware threads".into());
        (first, second)
    } else {
        return Err("no lower cores and no second hardware threads".into());
    };
    Ok(SplitPlan { recording, pools, other: best_mask, said: notes.join("; ") })
}

/// bandaid: how many translating threads deferred lists (`LARP_DEFER=1`, `larp-gpu`'s `defer.rs`) get on a host
/// with these cores, within the process's processors `allowed`, with `recording_threads` recording threads of the
/// title's; and what was counted, for the log.
///
/// The rule: half of the process's processors, at least 2 and at most 8, and no more than the title has recording
/// threads (a recording thread closes one list at a time, so no more lists wait for translation at once than there
/// are recording threads); a process with fewer than four processors gets 1. The threads are bound nowhere: on a
/// host of two kinds of cores, binding some of them to the lower cores gained nothing, and where they run best on
/// other shapes of host is not known. The rule is an estimate, kept
/// simple so that it cannot ask for more threads than a small host has processors.
pub fn defer_plan(cores: &[HostCore], allowed: u64, recording_threads: usize) -> (usize, String) {
    let cores: Vec<HostCore> = cores.iter().map(|c| HostCore { mask: c.mask & allowed, ..*c }).filter(|c| c.mask != 0).collect();
    let processors = cores.iter().map(|c| c.mask.count_ones() as usize).sum::<usize>();
    let fastest = cores.iter().map(|c| c.class).max().unwrap_or(0);
    let best: Vec<&HostCore> = cores.iter().filter(|c| c.class == fastest).collect();
    let best_threads = best.iter().map(|c| c.mask.count_ones() as usize).sum::<usize>();
    let workers = if processors < 4 { 1 } else { (processors / 2).clamp(2, 8).min(recording_threads.max(1)) };
    (
        workers,
        format!(
            "{processors} processors on {} cores, {best_threads} of them on the {} best cores, {recording_threads} recording \
             threads; half the processors, 2 to 8, no more than the recording threads; bound nowhere",
            cores.len(),
            best.len()
        ),
    )
}

/// bandaid: [`defer_plan`] for this host; `None` where the host does not describe its cores in one group or will
/// not say the process's processors (the count is then the default).
fn defer_workers() -> Option<(usize, String)> {
    let process = host!("kernel32.dll", "GetCurrentProcess": extern "system" fn() -> *mut c_void)();
    let get = host!("kernel32.dll", "GetProcessAffinityMask": extern "system" fn(*mut c_void, *mut usize, *mut usize) -> i32);
    let (mut allowed, mut system) = (0usize, 0usize);
    if get(process, &mut allowed, &mut system) == 0 {
        return None;
    }
    let cores = host_split_cores().ok()?;
    Some(defer_plan(&cores, allowed as u64, recording_threads()))
}

/// The host's cores with their cache sizes (larp-cores).
fn host_split_cores() -> Result<Vec<HostCore>, NoCores> {
    const ENTRY: usize = 56;
    let caches: Vec<(u64, u64)> = described(CACHE)
        .unwrap_or_default()
        .iter()
        .filter(|entry| entry.len() >= ENTRY && entry[8] == 3 && word(entry, 48, 2) == 0)
        .map(|entry| (word(entry, 12, 4), word(entry, 40, 8)))
        .collect();
    Ok(classed_cores()?
        .into_iter()
        .map(|(class, mask)| HostCore {
            class,
            l3: caches.iter().filter(|c| c.1 & mask != 0).map(|c| c.0).max().unwrap_or(0),
            mask,
        })
        .collect())
}

/// The recording threads larp has the title run (`apps/larp` `subrender.rs`: `LARP_SUBRENDER_WORKERS`, 8 by
/// default; 5 is the title's own).
fn recording_threads() -> usize {
    std::env::var("LARP_SUBRENDER_WORKERS").ok().and_then(|v| v.trim().parse().ok()).unwrap_or(8)
}

/// The split of this run (larp-cores), decided once and said in one line; `None`: not a split mode, or the host
/// gives none (then `fast`).
fn split() -> Option<&'static SplitPlan> {
    static PLAN: OnceLock<Option<SplitPlan>> = OnceLock::new();
    PLAN.get_or_init(|| {
        let split2 = match mode() {
            Mode::Split => false,
            Mode::Split2 => true,
            _ => return None,
        };
        let process = host!("kernel32.dll", "GetCurrentProcess": extern "system" fn() -> *mut c_void)();
        let get = host!("kernel32.dll", "GetProcessAffinityMask": extern "system" fn(*mut c_void, *mut usize, *mut usize) -> i32);
        let (mut allowed, mut system) = (0usize, 0usize);
        let result = if get(process, &mut allowed, &mut system) == 0 {
            Err("the host would not say the process's processors".to_owned())
        } else {
            match host_split_cores() {
                Ok(cores) => split_plan(&cores, allowed as u64, split2, recording_threads()),
                Err(NoCores::Groups) => Err("its processors are in more than one group".into()),
                Err(_) => Err("it would not describe its cores".into()),
            }
        };
        match result {
            Ok(plan) => {
                tracing::info!(
                    recording = listed(plan.recording),
                    pools = listed(plan.pools),
                    other = listed(plan.other),
                    "thread placement: LARP_CORES={}: the title's recording threads, its small-job pools and every \
                     other thread of the title's and the layer's frame threads each on their own processors ({})",
                    if split2 { "split2" } else { "split" },
                    plan.said
                );
                Some(plan)
            }
            Err(why) => {
                tracing::info!("thread placement: LARP_CORES={}: no split on this host ({why}); fast is used",
                    if split2 { "split2" } else { "split" });
                None
            }
        }
    })
    .as_ref()
}

/// The kind of thread the title places on console processors `mask` (larp-cores; the text above).
#[derive(Clone, Copy, Debug, PartialEq)]
enum Kind {
    Recording,
    Pool,
    Other,
}

/// Console processors 8 to 12: the title's recording threads' (the module's text).
const RECORDING_CONSOLE: u64 = 0b1_1111 << 8;

fn kind_of(mask: u64) -> Kind {
    // larp-cores: all of the console's processors (0-13: the title's render thread and its submit thread are placed
    // so) is no placement at all: "other", as fast binds it.
    let all = (1u64 << CONSOLE_PROCESSORS) - 1;
    if mask == 0 || mask >> CONSOLE_PROCESSORS != 0 || mask & all == all {
        Kind::Other
    } else if mask & !RECORDING_CONSOLE == 0 {
        Kind::Recording
    } else {
        Kind::Pool
    }
}

/// Says once for each thread and mask how the title placed it (larp-cores; in every mode, so a run of `fast`
/// shows the title's masks by thread id).
fn said_thread(thread: *mut c_void, mask: u64, kind: Kind, host: Option<u64>) {
    static SAID: Mutex<Vec<(u32, u64)>> = Mutex::new(Vec::new());
    let tid = host!("kernel32.dll", "GetThreadId": extern "system" fn(*mut c_void) -> u32)(thread);
    let mut said = SAID.lock().unwrap_or_else(|e| e.into_inner());
    if said.contains(&(tid, mask)) || said.len() > 4096 {
        return;
    }
    said.push((tid, mask));
    tracing::info!(
        tid,
        console = listed(mask),
        kind = ?kind,
        host = host.map(listed).unwrap_or_default(),
        "thread placement: the title places a thread"
    );
}

fn chosen() -> Option<usize> {
    let process = host!("kernel32.dll", "GetCurrentProcess": extern "system" fn() -> *mut c_void)();
    let get = host!("kernel32.dll", "GetProcessAffinityMask": extern "system" fn(*mut c_void, *mut usize, *mut usize) -> i32);
    let (mut allowed, mut system) = (0usize, 0usize);
    if get(process, &mut allowed, &mut system) == 0 {
        tracing::warn!("thread placement: the host would not say the process's processors; nothing is bound");
        return None;
    }
    let Some(better) = better() else {
        tracing::info!("thread placement: the host does not describe its cores in one group; nothing is bound");
        return None;
    };
    // (Inside what the process was started with.)
    let wanted = better & allowed as u64;
    if wanted == 0 || wanted == allowed as u64 {
        tracing::info!(
            processors = listed(allowed as u64),
            "thread placement: the host's cores are all alike to the process; nothing is bound"
        );
        return None;
    }
    tracing::info!(
        bound = listed(wanted),
        free = listed(allowed as u64),
        "thread placement: the title's threads and the layer's frame threads are bound to the host's better cores \
         as each starts; every other thread (pipeline compiles, the layer's writers, storage and XMA, the host \
         libraries' threads) runs on all of the process's processors"
    );
    Some(wanted as usize)
}

/// Whose a bound thread is.
#[derive(Clone, Copy)]
enum Side {
    Title,
    Layer,
}

/// Threads bound so far: the title's, the layer's frame threads; and binds
/// the host refused.
static BOUND_THREADS: [AtomicU64; 3] = [const { AtomicU64::new(0) }; 3];

/// Binds `thread` to [`bound_to`]'s processors, if any.
fn bind(thread: *mut c_void, side: Side) {
    let Some(mask) = bound_to() else { return };
    let set = host!("kernel32.dll", "SetThreadAffinityMask": extern "system" fn(*mut c_void, usize) -> usize);
    if set(thread, mask) == 0 {
        if BOUND_THREADS[2].fetch_add(1, Relaxed) == 0 {
            tracing::warn!(
                error = %std::io::Error::last_os_error(),
                "thread placement: the host refused to bind a thread; it runs on all of the process's processors"
            );
        }
        return;
    }
    BOUND_THREADS[side as usize].fetch_add(1, Relaxed);
}

fn current_thread() -> *mut c_void {
    host!("kernel32.dll", "GetCurrentThread": extern "system" fn() -> *mut c_void)()
}

/// Binds the calling thread, one that runs title code, where the title's
/// threads run (the module's text). Called first by such a thread.
pub fn title_thread() {
    bind(current_thread(), Side::Title);
}

/// [`title_thread`] for a thread of the layer's that does a frame's work
/// (`larp_gpu::on_frame_thread`).
fn frame_thread() {
    bind(current_thread(), Side::Layer);
}

/// The report's line, when threads were bound since the last one.
#[cfg(feature = "diagnostics")]
fn report() {
    static SAID: Mutex<[u64; 3]> = Mutex::new([0; 3]);
    let now: [u64; 3] = std::array::from_fn(|i| BOUND_THREADS[i].load(Relaxed));
    let mut said = SAID.lock().unwrap_or_else(|e| e.into_inner());
    if *said == now {
        return;
    }
    *said = now;
    tracing::debug!(
        "thread placement: bound to the better cores so far: {} title threads, {} of the layer's frame threads; \
         {} binds refused",
        now[0],
        now[1],
        now[2]
    );
}

/// `CREATE_SUSPENDED`.
const CREATE_SUSPENDED: u32 = 4;

/// A title image's new thread, bound where the title's threads run (the
/// module's text) before it runs: created suspended, bound, then let go
/// unless the title asked for it suspended.
pub extern "system" fn CreateThread(
    attributes: *const c_void,
    stack: usize,
    start: *const c_void,
    parameter: *mut c_void,
    flags: u32,
    id: *mut u32,
) -> *mut c_void {
    let create = host!("kernel32.dll", "CreateThread": extern "system" fn(*const c_void, usize, *const c_void, *mut c_void, u32, *mut u32) -> *mut c_void);
    if bound_to().is_none() {
        return create(attributes, stack, start, parameter, flags, id);
    }
    let thread = create(attributes, stack, start, parameter, flags | CREATE_SUSPENDED, id);
    if thread.is_null() {
        return thread;
    }
    bind(thread, Side::Title);
    if flags & CREATE_SUSPENDED == 0 {
        host!("kernel32.dll", "ResumeThread": extern "system" fn(*mut c_void) -> u32)(thread);
    }
    thread
}

/// A title image's mask for a thread: in [`Mode::Fast`] not passed on (the
/// module's text; the answer is the mask the thread is taken to have, the
/// better cores); in the other modes the host's call as it is.
pub extern "system" fn SetThreadAffinityMask(thread: *mut c_void, mask: usize) -> usize {
    static SAID: std::sync::Once = std::sync::Once::new();
    match bound_to() {
        Some(bound) => {
            SAID.call_once(|| {
                tracing::debug!(
                    asked = listed(mask as u64),
                    "thread placement: a title image places a thread with SetThreadAffinityMask; not passed on"
                )
            });
            bound
        }
        None => host!("kernel32.dll", "SetThreadAffinityMask": extern "system" fn(*mut c_void, usize) -> usize)(thread, mask),
    }
}

fn host_cores() -> Result<[u64; CONSOLE_PROCESSORS], NoCores> {
    // (efficiency class, the core's processors)
    let found = classed_cores()?;
    // On a host with two kinds of core, the faster kind (the higher class).
    let fastest = found.iter().map(|core| core.0).max().ok_or(NoCores::NotTold)?;
    let mut masks: Vec<u64> = found.iter().filter(|core| core.0 == fastest && core.1 != 0).map(|core| core.1).collect();
    masks.sort_unstable_by_key(|mask| mask.trailing_zeros());
    if masks.len() < CONSOLE_PROCESSORS {
        return Err(NoCores::Few(masks.len()));
    }
    Ok(std::array::from_fn(|k| masks[k]))
}

/// The processors of `mask` as text: "8-12", "0-7, 13".
fn listed(mask: u64) -> String {
    let mut out: Vec<String> = Vec::new();
    let mut n = 0;
    while n < 64 {
        if mask >> n & 1 == 0 {
            n += 1;
            continue;
        }
        let first = n;
        while n < 64 && mask >> n & 1 == 1 {
            n += 1;
        }
        out.push(if n - 1 == first { format!("{first}") } else { format!("{first}-{}", n - 1) });
    }
    out.join(", ")
}

/// What the layer does with a mask the title places a thread with, in
/// [`Mode::Title`].
enum Placed {
    /// A mask of console processors: these host processors.
    Host(u64),
    /// A mask of console processors on a host with no core for each: the
    /// thread is not placed.
    Dropped,
    /// Not console processors (no processor, or one past the console's:
    /// the title's mask of "all", which it makes from the host's own
    /// count): to the host as it is.
    AsItIs,
}

fn placed(mask: u64) -> Placed {
    if mask == 0 || mask >> CONSOLE_PROCESSORS != 0 {
        return Placed::AsItIs;
    }
    match cores() {
        Ok(cores) => Placed::Host(
            (0..CONSOLE_PROCESSORS).filter(|k| mask >> k & 1 == 1).fold(0, |host, k| host | cores[k]),
        ),
        Err(_) => Placed::Dropped,
    }
}

/// Says each mask of console processors the title places threads with once,
/// with what became of it.
fn said(mask: u64, host: Option<u64>, done: bool) {
    static SAID: Mutex<Vec<u64>> = Mutex::new(Vec::new());
    let mut said = SAID.lock().unwrap_or_else(|e| e.into_inner());
    if said.contains(&mask) {
        return;
    }
    said.push(mask);
    match host {
        Some(host) => tracing::debug!(
            console = listed(mask),
            host = listed(host),
            accepted = done,
            "thread placement: the title places a thread on console processors; it runs on the host's"
        ),
        None => tracing::debug!(console = listed(mask), "thread placement: the title places a thread on console processors; not passed on"),
    }
}

/// The title's placement of a thread: not passed on, or translated from the
/// console's processors to the host's, by the mode (the module's text).
pub extern "system" fn SetThreadGroupAffinity(
    thread: *mut c_void,
    affinity: *const GroupAffinity,
    previous: *mut GroupAffinity,
) -> i32 {
    let set = host!("kernel32.dll", "SetThreadGroupAffinity": extern "system" fn(*mut c_void, *const GroupAffinity, *mut GroupAffinity) -> i32);
    if affinity.is_null() {
        return set(thread, affinity, previous);
    }
    // SAFETY: the title passes a `GROUP_AFFINITY`.
    let asked = unsafe { affinity.read_unaligned() };
    // larp-cores: in a split, the thread goes where its kind runs; the title is told what it had before.
    let kind = kind_of(asked.mask as u64);
    if let Some(plan) = split() {
        let to = match kind {
            Kind::Recording => plan.recording,
            Kind::Pool => plan.pools,
            Kind::Other => plan.other,
        };
        let get = host!("kernel32.dll", "GetThreadGroupAffinity": extern "system" fn(*mut c_void, *mut GroupAffinity) -> i32);
        let told = if previous.is_null() { 1 } else { get(thread, previous) };
        let bind = host!("kernel32.dll", "SetThreadAffinityMask": extern "system" fn(*mut c_void, usize) -> usize);
        let done = bind(thread, to as usize) != 0;
        said_thread(thread, asked.mask as u64, kind, Some(if done { to } else { 0 }));
        return told;
    }
    said_thread(thread, asked.mask as u64, kind, None);
    // bandaid (`LARP_CORES=smt`, `larp_gpu::smt_title_place`): the title's frame-critical kinds, its pool on console
    // processors 0-7 and the threads it places on all fourteen, prefer the fast cores whole; the rest the siblings and
    // slower classes (a thread that resets or executes lists stays frame-critical).
    {
        let all = (1u64 << CONSOLE_PROCESSORS) - 1;
        let m = asked.mask as u64;
        let critical = kind == Kind::Pool && m & !0xFF == 0 || m & all == all && m >> CONSOLE_PROCESSORS == 0;
        larp_gpu::smt_title_place(thread as isize, critical);
    }
    let placed = if mode() == Mode::Title { placed(asked.mask as u64) } else { Placed::Dropped };
    match placed {
        Placed::AsItIs => set(thread, affinity, previous),
        Placed::Host(mask) => {
            // (The group as the title has it: it reads the thread's own
            // first, and the cores are all of group 0.)
            let host = GroupAffinity { mask: mask as usize, ..asked };
            let done = set(thread, &host, previous);
            said(asked.mask as u64, Some(mask), done != 0);
            done
        }
        Placed::Dropped => {
            said(asked.mask as u64, None, true);
            if previous.is_null() {
                return 1;
            }
            // What the thread has, as the call would have told it.
            let get = host!("kernel32.dll", "GetThreadGroupAffinity": extern "system" fn(*mut c_void, *mut GroupAffinity) -> i32);
            get(thread, previous)
        }
    }
}

pub(crate) fn module() -> HleModule {
    HleModule {
        name: "placement",
        dlls: &[
            "kernel32.dll",
            "kernelbase.dll",
            "api-ms-win-core-processtopology-*",
            "api-ms-win-core-processthreads-*",
        ],
        exports: vec![hle_export!(SetThreadGroupAffinity), hle_export!(SetThreadAffinityMask), hle_export!(CreateThread)],
    }
}

// larp-cores: the split's decision on made-up hosts. `cargo test -p larp-hle --lib split_hosts -- --nocapture`
// prints what each kind of thread gets.
#[cfg(test)]
mod split_hosts {
    use super::{HostCore, listed, split_plan};

    /// `n` cores of `class` with `threads` hardware threads each and `l3` bytes of cache, numbered from `at`.
    fn cores(n: usize, threads: usize, class: u8, l3: u64, at: usize) -> Vec<HostCore> {
        (0..n).map(|k| HostCore { class, l3, mask: ((1u64 << threads) - 1) << (at + k * threads) }).collect()
    }

    fn all(cores: &[HostCore]) -> u64 {
        cores.iter().fold(0, |m, c| m | c.mask)
    }

    fn show(name: &str, host: &[HostCore], allowed: u64) {
        for split2 in [false, true] {
            let mode = if split2 { "split2" } else { "split" };
            match split_plan(host, allowed, split2, 8) {
                Ok(p) => {
                    assert_eq!(p.recording & p.pools, 0, "{name} {mode}: recording and pools overlap");
                    assert_eq!(p.recording & !allowed, 0);
                    assert_eq!(p.pools & !allowed, 0);
                    println!(
                        "{name:28} {mode:6}: recording {:18} pools {:24} other {:12} ({})",
                        listed(p.recording),
                        listed(p.pools),
                        listed(p.other),
                        p.said
                    );
                }
                Err(why) => println!("{name:28} {mode:6}: fast ({why})"),
            }
        }
    }

    #[test]
    fn split_hosts() {
        const MB: u64 = 1 << 20;
        let h = cores(4, 2, 0, 8 * MB, 0);
        show("4c/8t alike", &h, all(&h));
        let h = cores(6, 2, 0, 32 * MB, 0);
        show("6c/12t alike", &h, all(&h));
        let h = cores(8, 2, 0, 32 * MB, 0);
        show("8c/16t alike", &h, all(&h));
        let mut h = cores(4, 2, 0, 96 * MB, 0);
        h.extend(cores(4, 2, 0, 32 * MB, 8));
        show("8c/16t two cache classes", &h, all(&h));
        let mut h = cores(6, 2, 1, 20 * MB, 0);
        h.extend(cores(4, 1, 0, 20 * MB, 12));
        show("6+4 hybrid", &h, all(&h));
        let mut h = cores(8, 2, 1, 36 * MB, 0);
        h.extend(cores(16, 1, 0, 36 * MB, 16));
        show("8+16", &h, all(&h));
        let h = cores(4, 1, 0, 8 * MB, 0);
        show("4c/4t", &h, all(&h));
        let h = cores(2, 2, 0, 4 * MB, 0);
        show("2c/4t", &h, all(&h));
        let mut h = cores(6, 2, 1, 20 * MB, 0);
        h.extend(cores(4, 1, 0, 20 * MB, 12));
        show("6+4, process on 0-7 only", &h, 0xff);
        let mut h = cores(2, 2, 1, 12 * MB, 0);
        h.extend(cores(8, 1, 0, 12 * MB, 4));
        show("2+8", &h, all(&h));
    }

    /// bandaid: the count of translating threads over made-up hosts.
    #[test]
    fn defer_hosts() {
        use super::defer_plan;
        const MB: u64 = 1 << 20;
        let mixed = |fast: usize, slow: usize| {
            let mut h = cores(fast, 2, 1, 20 * MB, 0);
            h.extend(cores(slow, 1, 0, 20 * MB, fast * 2));
            h
        };
        // (name, cores, the process's processors, recording threads, the count expected)
        let hosts: Vec<(&str, Vec<HostCore>, u64, usize, usize)> = vec![
            ("2c/2t", cores(2, 1, 0, 4 * MB, 0), u64::MAX, 8, 1),
            ("2c/4t", cores(2, 2, 0, 4 * MB, 0), u64::MAX, 8, 2),
            ("4c/4t", cores(4, 1, 0, 8 * MB, 0), u64::MAX, 8, 2),
            ("4c/8t alike", cores(4, 2, 0, 8 * MB, 0), u64::MAX, 8, 4),
            ("6c/12t alike", cores(6, 2, 0, 32 * MB, 0), u64::MAX, 8, 6),
            ("8c/16t alike", cores(8, 2, 0, 32 * MB, 0), u64::MAX, 8, 8),
            ("16c/32t alike", cores(16, 2, 0, 64 * MB, 0), u64::MAX, 8, 8),
            ("6+4 hybrid", mixed(6, 4), u64::MAX, 8, 8),
            ("6+4, process on 0-7 only", mixed(6, 4), 0xff, 8, 4),
            ("2+8", mixed(2, 8), u64::MAX, 8, 6),
            ("8+16", mixed(8, 16), u64::MAX, 8, 8),
            ("8c/16t, the title's own 5 recording threads", cores(8, 2, 0, 32 * MB, 0), u64::MAX, 5, 5),
            ("no core is the process's", cores(4, 2, 0, 8 * MB, 0), 0, 8, 1),
        ];
        for (name, host, allowed, recording, expected) in hosts {
            let (workers, said) = defer_plan(&host, allowed, recording);
            let processors = (all(&host) & allowed).count_ones() as usize;
            println!("{name:44}: {workers} translating threads ({said})");
            assert_eq!(workers, expected, "{name}");
            assert!(workers >= 1 && workers <= 8 && (workers <= processors.max(1)), "{name}");
        }
    }

    #[test]
    fn title_masks() {
        use super::{Kind, kind_of};
        assert_eq!(kind_of(1 << 8), Kind::Recording);
        assert_eq!(kind_of(0b1_1111 << 8), Kind::Recording);
        assert_eq!(kind_of(1 << 3), Kind::Pool);
        assert_eq!(kind_of(0), Kind::Other);
        assert_eq!(kind_of((1 << 14) - 1), Kind::Other);
        assert_eq!(kind_of(0xff), Kind::Pool);
        assert_eq!(kind_of(1 << 20), Kind::Other);
    }
}
