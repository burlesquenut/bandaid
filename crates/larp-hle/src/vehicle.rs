//! The vehicle camera's auto-centre against the 1:1 mouse (`crate::mouselook`), retail
//! b99f876b only (installed with the look hook, which checks the build; RVAs from the
//! preferred base `0x140000000`).
//!
//! The follow camera pulls the view back behind the vehicle, which fights a mouse that turns
//! the camera directly. Its call to the auto-centre update (`0x1407c5ee1`) is hooked; while the
//! player is in a vehicle (`vehicle_auto_center` in `controls.ini`, or
//! `LARP_VEHICLE_AUTO_CENTER`):
//! - `auto` (the default): the camera stays where the mouse left it until the mouse has been
//!   still 1.5 s, then the title centres it (the series' earlier PC release)
//! - `off`: the camera stays where the mouse left it
//! - `on`: the title's own auto-centre, as with a pad
//!
//! Where the player sits ([`seat`]: driver, aircraft pilot, passenger) and whether they are
//! unarmed ([`is_unarmed`]) are read for the keyboard's driving, flight and weapon keys
//! (`gameinput::binds`, `gameinput::mouse`): reads of the title's data only, set up for this
//! build whatever the mouse mode ([`set_base`]), no code patched (larpcity 66269a7, 83cf82f,
//! ab2b8f9, 4cca837; their offsets are for 1.0.2.1, `b99f876b74d4a77f`, this build).
//!
//! Ported (reduced: no handbrake, cinematic camera or F8) from
//! gamingwithhomie/larp `vehicle.rs` (cb4b72167 by r32601366, the `auto` mode 449414335 by
//! greedtv92), from Darner's `mousehook.rs` (TrustNo1, GPL-3.0): the in-vehicle read of the
//! title's entity state and the auto-centre hold.

use std::cell::RefCell;
use std::sync::atomic::{AtomicBool, AtomicU8, AtomicU64, AtomicUsize, Ordering};

use larp_loader::callhook::{self, Regs};

const LOCAL_PLAYER: usize = 0x0ab5_6e38;
/// The follow camera's call to its auto-centre update (`0x1407c5ee1: call 0x140b69900`).
const AUTO_CENTER_CALL_SITE: usize = 0x007c_5ee1;
const AUTO_CENTER_UPDATE: usize = 0x00b6_9900;
/// `auto`: the camera is held this long after the mouse last moved.
const AUTO_CENTER_IDLE_US: u64 = 1_500_000;

const ENTITY_TYPE_VEHICLE: u8 = 2;
const ENTITY_TYPE_PED: u8 = 3;
const INVALID_HANDLE_IDX: u32 = 0x0001_ffff;
/// The peds' component table: stride (u32), map (*u16), pools.
const PED_COMP_STRIDE: usize = 0x0abb_eecc;
const PED_COMP_MAP: usize = 0x0abb_eed8;
const PED_COMP_POOLS: usize = 0x0abb_eee8;
const PED_COMP_VEH_ALT: usize = 0x46;
const PED_COMP_VEHICLE: usize = 0x47;
const PED_IN_VEHICLE_BIT: u32 = 0x20;
/// The title's screens (as `crate::mouselook` reads them), when the look hook is not in.
const UI_FRONTEND_ACTIVE: usize = 0x0984_8c01;
const USER_PAUSE: usize = 0x0abb_e2e0;
const MENU_PAUSE: usize = 0x0abb_e2e1;
const SYS_PAUSE: usize = 0x0744_6278;
/// The ped pool (and its alternate), for the driver's seat's ped (larpcity 66269a7).
const PED_POOL: usize = 0x0abb_6918;
const ENTITY_POOL_PED: usize = 0x0abb_e7d8;
/// The component registry (32 entries) and a vehicle's seat component's slot in it.
const GLOBAL_COMP_REGISTRY: usize = 0x0abb_f3b0;
const GLOBAL_COMP_REG_STRIDE: usize = 0x238;
const VEH_SEAT_COMP_SLOT_OFF: usize = 0x77;
/// A vehicle's model info: its kind, and the vehicle types that fly (plane, helicopter,
/// blimp; larpcity 4cca837).
const MODEL_TYPE_MASK: u8 = 0x07;
const MODEL_TYPE_VEHICLE: u8 = 5;
const VEH_MODEL_TYPE_OFF: u64 = 0x1dc;
const VEH_TYPE_AIRCRAFT_MASK: u32 = 0x62;
/// The ped's weapon component and its equipped weapon's hash (larpcity ab2b8f9).
const PED_COMP_WEAPON: usize = 0x4b;
const PED_WEAPON_HASH_OFF: u64 = 0x1714;
/// `joaat("WEAPON_UNARMED")`.
const WEAPON_UNARMED_HASH: u32 = 0xa271_9263;

/// Where the local player sits ([`seat`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Seat {
    /// On foot, out of play, or not known (another build).
    None,
    /// At the wheel of a vehicle that does not fly (or one whose seats could not be read).
    Driver,
    /// The pilot of a plane, helicopter or blimp.
    AircraftPilot,
    Passenger,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AutoCenter {
    On = 0,
    Auto = 1,
    Off = 2,
}

impl AutoCenter {
    /// `on` / `1`, `off` / `0`, anything else `auto`.
    fn parse(value: Option<&str>) -> Self {
        match value.map(|v| v.trim().to_ascii_lowercase()).as_deref() {
            Some("on" | "1" | "true") => Self::On,
            Some("off" | "0" | "false") => Self::Off,
            _ => Self::Auto,
        }
    }

    /// Whether the title's auto-centre is held back now, the mouse last moved at `last_move`
    /// (µs; 0 never).
    fn holds(self, last_move: u64, now: u64) -> bool {
        match self {
            Self::On => false,
            Self::Off => true,
            Self::Auto => last_move != 0 && now.saturating_sub(last_move) < AUTO_CENTER_IDLE_US,
        }
    }
}

static BASE: AtomicUsize = AtomicUsize::new(0);
static AFTER: AtomicUsize = AtomicUsize::new(0);
static MODE: AtomicU8 = AtomicU8::new(AutoCenter::On as u8);
static HOOKED: AtomicBool = AtomicBool::new(false);
static LAST_MOVE_US: AtomicU64 = AtomicU64::new(0);

thread_local! {
    /// Auto-centre updates under way on this thread, held: `(real_ret, auto_center, heading, pitch)`.
    static CALLS: RefCell<Vec<(u64, u64, f32, f32)>> = const { RefCell::new(Vec::new()) };
}

fn now_us() -> u64 {
    static START: std::sync::OnceLock<std::time::Instant> = std::sync::OnceLock::new();
    START.get_or_init(std::time::Instant::now).elapsed().as_micros() as u64 + 1
}

fn mode() -> AutoCenter {
    match MODE.load(Ordering::Relaxed) {
        1 => AutoCenter::Auto,
        2 => AutoCenter::Off,
        _ => AutoCenter::On,
    }
}

/// The mouse turned the look (`crate::mouselook`), for `auto`.
pub fn note_mouse_motion() {
    if HOOKED.load(Ordering::Relaxed) {
        LAST_MOVE_US.store(now_us(), Ordering::Relaxed);
    }
}

fn ptr_ok(at: u64) -> bool {
    at >= 0x1_0000 && (at >> 47) == 0 && (at & 3) == 0
}

fn ptr_ok_u16(at: u64) -> bool {
    at >= 0x1_0000 && (at >> 47) == 0 && (at & 1) == 0
}

/// The title's image for the seat and weapon reads (no code is patched): `base` is the mapped
/// image of `crate::mouselook::BUILD` (the caller compares the hash). Set in any mouse mode, so
/// the keyboard's driving keys work with `mouse_mode = stick` too.
pub fn set_base(base: usize) {
    BASE.store(base, Ordering::Release);
}

/// Hooks the auto-centre call unless `vehicle_auto_center = on`.
///
/// # Safety
/// `base` is the mapped title image of `crate::mouselook::BUILD`, and no title thread runs.
pub unsafe fn install(base: usize) {
    set_base(base);
    let mode = AutoCenter::parse(crate::modules::gameinput::setting("vehicle_auto_center", "LARP_VEHICLE_AUTO_CENTER").as_deref());
    if mode == AutoCenter::On {
        tracing::info!("vehicle camera: the title's auto-centre (vehicle_auto_center = on)");
        return;
    }
    let stub = match callhook::after_stub(returned) {
        Ok(stub) => stub,
        Err(e) => {
            tracing::warn!("vehicle camera: the title's auto-centre stays, its return stub was not made: {e}");
            return;
        }
    };
    AFTER.store(stub, Ordering::Relaxed);
    MODE.store(mode as u8, Ordering::Relaxed);
    // SAFETY: the caller's promise; `redirect_call` checks the 5 bytes are that call.
    match unsafe { callhook::redirect_call(base + AUTO_CENTER_CALL_SITE, base + AUTO_CENTER_UPDATE, entered) } {
        Ok(()) => {
            HOOKED.store(true, Ordering::Release);
            tracing::info!(?mode, "vehicle camera: auto-centre held while the mouse turns it");
        }
        Err(e) => {
            tracing::warn!("vehicle camera: the title's auto-centre stays, its call is not the code expected: {e}");
        }
    }
}

/// Before the auto-centre update (`rcx` the auto-centre, `dl` a flag): when it is to be held,
/// the heading and pitch it follows now are kept and its return taken.
unsafe extern "C" fn entered(regs: *mut Regs) {
    // SAFETY: `callhook`'s saved registers and return slot.
    let regs = unsafe { &mut *regs };
    let Ok(Some((h, p))) = std::panic::catch_unwind(|| held_state(regs.rcx, regs.rdx)) else {
        return;
    };
    CALLS.with(|c| c.borrow_mut().push((regs.ret, regs.rcx, h, p)));
    regs.ret = AFTER.load(Ordering::Relaxed) as u64;
}

unsafe extern "C" fn returned(_rax: u64, slot: *mut u64) {
    let Some((ret, ac, h, p)) = CALLS.with(|c| c.borrow_mut().pop()) else {
        std::process::abort();
    };
    // SAFETY: the stub's return-address slot.
    unsafe { *slot = ret };
    let _ = std::panic::catch_unwind(|| {
        // SAFETY: `ac` was checked in `held_state` for this call.
        unsafe { hold(ac, h, p) };
    });
}

/// The heading and pitch the auto-centre at `ac` follows, when its update is to be held
/// (flag 0, the player in a vehicle, the mode says so).
fn held_state(ac: u64, flag: u64) -> Option<(f32, f32)> {
    if !mode().holds(LAST_MOVE_US.load(Ordering::Relaxed), now_us()) || flag & 0xff != 0 || !ptr_ok(ac) || !in_vehicle()
    {
        return None;
    }
    // SAFETY: `ac + 0xd8` / `ac + 0xe0` point at the current heading and pitch (the
    // auto-centre's layout in this build), each checked.
    let (h, p) = unsafe {
        let h_ptr = ((ac + 0xd8) as *const u64).read_unaligned();
        let p_ptr = ((ac + 0xe0) as *const u64).read_unaligned();
        if !ptr_ok(h_ptr) || !ptr_ok(p_ptr) {
            return None;
        }
        ((h_ptr as *const f32).read_unaligned(), (p_ptr as *const f32).read_unaligned())
    };
    (h.is_finite() && p.is_finite()).then_some((h, p))
}

/// A damped spring (0x1c bytes) at rest at `val`.
///
/// # Safety
/// `spring` is one.
unsafe fn reset_spring(spring: *mut u8, val: f32) {
    // SAFETY: the caller's.
    unsafe {
        spring.cast::<f32>().write_unaligned(val);
        spring.add(0x04).cast::<f32>().write_unaligned(0.0);
        spring.add(0x10).cast::<f32>().write_unaligned(val);
        spring.add(0x18).cast::<f32>().write_unaligned(1.0);
    }
}

/// The auto-centre's outputs held at `(h, p)`, its springs at rest.
///
/// # Safety
/// `ac` is the live auto-centre whose update just returned.
unsafe fn hold(ac: u64, h: f32, p: f32) {
    let out = [h, p, 0.0f32, 0.0f32];
    // SAFETY: the caller's; the output pointer is checked before use.
    unsafe {
        let out_ptr = ((ac + 0xe8) as *const u64).read_unaligned();
        if ptr_ok(out_ptr) {
            (out_ptr as *mut [f32; 4]).write_unaligned(out);
        }
        let a = ac as *mut u8;
        a.add(0xf0).cast::<[f32; 4]>().write_unaligned(out);
        reset_spring(a.add(0x48), 0.0);
        reset_spring(a.add(0x64), 0.0);
        reset_spring(a.add(0x80), h);
        reset_spring(a.add(0x9c), p);
        a.add(0x178).cast::<f32>().write_unaligned(0.0);
    }
}

/// The local player sits in a vehicle (in play: no menu, pause or map). Also read by the
/// keyboard's driving keys (`gameinput::binds`): W / S are gas / brake there.
pub(crate) fn in_vehicle() -> bool {
    let base = BASE.load(Ordering::Acquire);
    if base == 0 || !in_play(base) {
        return false;
    }
    // SAFETY: the image's local player, then its entity state, each pointer checked.
    unsafe { player_vehicle(base).is_some() }
}

/// In play: none of the title's menus, pauses or its map, and a local player. Through the look
/// hook's reads where it is in, else the same globals read here.
fn in_play(base: usize) -> bool {
    if crate::mouselook::installed() {
        return crate::mouselook::menu_or_paused().is_none();
    }
    // SAFETY: `.data` globals of the image of `crate::mouselook::BUILD`.
    unsafe {
        let byte = |rva: usize| *((base + rva) as *const u8);
        byte(UI_FRONTEND_ACTIVE) == 0
            && byte(USER_PAUSE) == 0
            && byte(MENU_PAUSE) == 0
            && byte(SYS_PAUSE) == 0
            && ((base + LOCAL_PLAYER) as *const u64).read_unaligned() != 0
    }
}

/// Where the local player sits (larpcity 66269a7 / 83cf82f): `None` on foot, out of play or on
/// another build. A vehicle whose seats cannot be read counts as the player's to drive, as
/// [`in_vehicle`] alone did.
pub(crate) fn seat() -> Seat {
    static LAST: AtomicU8 = AtomicU8::new(0);
    let base = BASE.load(Ordering::Acquire);
    let seat = if base == 0 || !in_play(base) {
        Seat::None
    } else {
        // SAFETY: the image's local player, its vehicle and that vehicle's seats, each pointer
        // checked before it is read through.
        unsafe {
            match player_vehicle(base) {
                None => Seat::None,
                Some((veh, player)) => match is_driver_of(base, veh, player) {
                    Some(false) => Seat::Passenger,
                    _ if is_aircraft(veh) => Seat::AircraftPilot,
                    _ => Seat::Driver,
                },
            }
        }
    };
    let code = seat as u8;
    if LAST.swap(code, Ordering::Relaxed) != code {
        tracing::debug!(?seat, "vehicle controls: seat changed");
    }
    seat
}

/// Whether the local player is unarmed (larpcity ab2b8f9): `None` out of play, on another build
/// or when the weapon cannot be read.
pub(crate) fn is_unarmed() -> Option<bool> {
    let base = BASE.load(Ordering::Acquire);
    if base == 0 || !in_play(base) {
        return None;
    }
    // SAFETY: the image's local player and its weapon component, each pointer checked.
    unsafe { equipped_weapon_hash(base) }.map(|h| h == WEAPON_UNARMED_HASH)
}

/// The local player's vehicle and the player.
///
/// # Safety
/// `base` is the title's image.
unsafe fn player_vehicle(base: usize) -> Option<(u64, u64)> {
    // SAFETY: the caller's; every pointer checked.
    unsafe {
        let player = ((base + LOCAL_PLAYER) as *const u64).read_unaligned();
        if !ptr_ok(player) || ((player + 0x30) as *const u8).read() != ENTITY_TYPE_PED {
            return None;
        }
        let handle = ((player + 0x9c) as *const u32).read_unaligned();
        let is_vehicle = |veh: u64| ptr_ok(veh) && ((veh + 0x30) as *const u8).read() == ENTITY_TYPE_VEHICLE;
        if let Some(comp) = ped_comp(base, handle, PED_COMP_VEHICLE)
            && ((comp + 0x10) as *const u32).read_unaligned() & PED_IN_VEHICLE_BIT != 0
        {
            let veh = ((comp + 0x898) as *const u64).read_unaligned();
            if is_vehicle(veh) {
                return Some((veh, player));
            }
        }
        let comp = ped_comp(base, handle, PED_COMP_VEH_ALT)?;
        if ((comp + 0xdb2) as *const u8).read() & 1 == 0 {
            return None;
        }
        let veh = ((comp + 0xda0) as *const u64).read_unaligned();
        is_vehicle(veh).then_some((veh, player))
    }
}

/// The ped of a pool reference (larpcity 66269a7).
///
/// # Safety
/// `base` is the title's image.
unsafe fn ped_from_pool_ref(base: usize, ped_ref: u32) -> Option<u64> {
    let idx = ped_ref & INVALID_HANDLE_IDX;
    if idx == INVALID_HANDLE_IDX {
        return None;
    }
    // SAFETY: the ped pool (a `.data` global), its fields pointer-checked.
    unsafe {
        let mut pool = ((base + PED_POOL) as *const u64).read_unaligned();
        if !ptr_ok(pool) {
            pool = ((base + ENTITY_POOL_PED) as *const u64).read_unaligned();
        }
        if !ptr_ok(pool) {
            return None;
        }
        let storage = (pool as *const u64).read_unaligned();
        let elem_size = u64::from(((pool + 0x08) as *const u32).read_unaligned());
        let flags_ptr = ((pool + 0x28) as *const u64).read_unaligned();
        let occ_mask = ((pool + 0x30) as *const u32).read_unaligned();
        if !ptr_ok(storage) || !ptr_ok(flags_ptr) || occ_mask == 0 || !(1..=0x4_0000).contains(&elem_size) {
            return None;
        }
        let flag = ((flags_ptr + u64::from(idx) * 4) as *const u32).read_unaligned();
        if (flag & occ_mask) != occ_mask || (flag & 0x07fe_0000) != (ped_ref & 0xfffe_0000) {
            return None;
        }
        let ped = storage.checked_add(u64::from(idx).checked_mul(elem_size)?)?;
        (ptr_ok(ped) && ((ped + 0x30) as *const u8).read() == ENTITY_TYPE_PED).then_some(ped)
    }
}

/// A vehicle's seat component (larpcity 66269a7).
///
/// # Safety
/// `base` is the title's image.
unsafe fn veh_seat_comp(base: usize, veh_handle: u32) -> Option<u64> {
    if (veh_handle & 0x003e_0000) != 0x0004_0000 {
        return None;
    }
    let ent_idx = (veh_handle & INVALID_HANDLE_IDX) as usize;
    let type_idx = ((veh_handle >> 17) & 0x1f) as usize;
    // SAFETY: the registry, in the image's `.data` (32 entries).
    unsafe {
        let reg = base + GLOBAL_COMP_REGISTRY + type_idx * GLOBAL_COMP_REG_STRIDE;
        let stride = ((reg + 0x14) as *const u32).read_unaligned() as usize;
        let comp_slot = ((reg + VEH_SEAT_COMP_SLOT_OFF) as *const u8).read() as usize;
        if comp_slot == 0xff {
            return None;
        }
        let map = ((reg + 0x20) as *const u64).read_unaligned();
        let pools = ((reg + 0x30) as *const u64).read_unaligned();
        slot_ptr(ent_idx, stride, map, pools, comp_slot).map(|(ptr, _)| ptr)
    }
}

/// Whether `player` sits in the driver's seat of `veh`; `None` when the seats cannot be read.
///
/// # Safety
/// `base` is the title's image; `veh` a checked vehicle.
unsafe fn is_driver_of(base: usize, veh: u64, player: u64) -> Option<bool> {
    // SAFETY: the vehicle's seat manager (`seat_comp + 0x40`) and its driver's ped.
    unsafe {
        let veh_handle = ((veh + 0x9c) as *const u32).read_unaligned();
        let seat_mgr = veh_seat_comp(base, veh_handle)? + 0x40;
        let driver_seat = (seat_mgr as *const u8).read() as usize;
        if driver_seat > 0x0f {
            return None;
        }
        let ped_ref = ((seat_mgr + 0x44 + (driver_seat * 4) as u64) as *const u32).read_unaligned();
        Some(ped_from_pool_ref(base, ped_ref) == Some(player))
    }
}

/// Whether the vehicle flies (a plane, helicopter or blimp; larpcity 4cca837).
///
/// # Safety
/// `veh` may be any value.
unsafe fn is_aircraft(veh: u64) -> bool {
    let veh = veh & !0x0f;
    if !ptr_ok(veh) {
        return false;
    }
    // SAFETY: the vehicle's model info, pointer-checked.
    unsafe {
        let model_info = ((veh + 0x20) as *const u64).read_unaligned();
        if !ptr_ok(model_info) || ((model_info + 0x99) as *const u8).read() & MODEL_TYPE_MASK != MODEL_TYPE_VEHICLE {
            return false;
        }
        let veh_type = ((model_info + VEH_MODEL_TYPE_OFF) as *const u32).read_unaligned();
        veh_type <= 6 && (VEH_TYPE_AIRCRAFT_MASK >> veh_type) & 1 != 0
    }
}

/// The local player's equipped weapon's hash (component `0x4b`, `+0x1714`; larpcity ab2b8f9).
///
/// # Safety
/// `base` is the title's image.
unsafe fn equipped_weapon_hash(base: usize) -> Option<u32> {
    // SAFETY: the caller's; every pointer checked, the component's size too.
    unsafe {
        let player = ((base + LOCAL_PLAYER) as *const u64).read_unaligned();
        if !ptr_ok(player) || ((player + 0x30) as *const u8).read() != ENTITY_TYPE_PED {
            return None;
        }
        let ped_handle = ((player + 0x9c) as *const u32).read_unaligned();
        let (comp, elem_size) = ped_comp_sized(base, ped_handle, PED_COMP_WEAPON)?;
        if elem_size < PED_WEAPON_HASH_OFF + 4 {
            return None;
        }
        Some(((comp + PED_WEAPON_HASH_OFF) as *const u32).read_unaligned())
    }
}

/// # Safety
/// `base` is the title's image.
unsafe fn ped_comp(base: usize, ped_handle: u32, comp_id: usize) -> Option<u64> {
    // SAFETY: the caller's.
    unsafe { ped_comp_sized(base, ped_handle, comp_id) }.map(|(ptr, _)| ptr)
}

/// A ped's component and its pool's element size.
///
/// # Safety
/// `base` is the title's image.
unsafe fn ped_comp_sized(base: usize, ped_handle: u32, comp_id: usize) -> Option<(u64, u64)> {
    if ped_handle & 0x003e_0000 != 0x0006_0000 {
        return None;
    }
    // SAFETY: `.data` globals of the image.
    unsafe {
        let stride = ((base + PED_COMP_STRIDE) as *const u32).read_unaligned() as usize;
        let map = ((base + PED_COMP_MAP) as *const u64).read_unaligned();
        let pools = ((base + PED_COMP_POOLS) as *const u64).read_unaligned();
        slot_ptr((ped_handle & INVALID_HANDLE_IDX) as usize, stride, map, pools, comp_id)
    }
}

/// An entity's component `comp_id` in a component table (`stride`, `map`, `pools`), and the
/// pool's element size.
///
/// # Safety
/// `map` and `pools` may be any values; they are checked before use.
unsafe fn slot_ptr(ent_idx: usize, stride: usize, map: u64, pools: u64, comp_id: usize) -> Option<(u64, u64)> {
    if ent_idx == INVALID_HANDLE_IDX as usize || !(1..=512).contains(&stride) || comp_id >= stride || !ptr_ok_u16(map) || !ptr_ok(pools)
    {
        return None;
    }
    // SAFETY: pointer-shaped tables, checked; the component below the stride.
    unsafe {
        let slot = (map as *const u16).add(ent_idx * stride + comp_id).read_unaligned();
        if slot == 0xffff {
            return None;
        }
        let pool_base = ((pools + (comp_id * 16) as u64) as *const u64).read_unaligned();
        let elem_size = ((pools + (comp_id * 16 + 8) as u64) as *const u64).read_unaligned();
        if !ptr_ok(pool_base) || !(1..=0x4_0000).contains(&elem_size) {
            return None;
        }
        let comp = pool_base.checked_add(u64::from(slot).checked_mul(elem_size)?)?;
        ptr_ok(comp).then_some((comp, elem_size))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn auto_holds_for_1_5_s_after_the_mouse_moves() {
        assert_eq!(AutoCenter::parse(None), AutoCenter::Auto);
        assert_eq!(AutoCenter::parse(Some(" ON ")), AutoCenter::On);
        assert_eq!(AutoCenter::parse(Some("1")), AutoCenter::On);
        assert_eq!(AutoCenter::parse(Some("0")), AutoCenter::Off);
        assert!(!AutoCenter::On.holds(100, 200));
        assert!(AutoCenter::Off.holds(0, 10_000_000));
        // No mouse motion yet: the title centres.
        assert!(!AutoCenter::Auto.holds(0, 500_000));
        assert!(AutoCenter::Auto.holds(1_000_000, 2_499_999));
        assert!(!AutoCenter::Auto.holds(1_000_000, 2_500_000));
    }

    /// larpcity 4cca837: planes and helicopters (types 1, 5, 6) fly; cars and boats do not.
    #[test]
    fn helicopter_model_uses_aircraft_controls() {
        #[repr(align(16))]
        struct Vehicle([u8; 0x30]);
        let mut vehicle = Vehicle([0; 0x30]);
        let mut model = [0u32; 0x80];
        model[0x99 / 4] = u32::from_ne_bytes([0, MODEL_TYPE_VEHICLE, 0, 0]);
        vehicle.0[0x20..0x28].copy_from_slice(&(model.as_ptr() as u64).to_ne_bytes());
        for (vehicle_type, aircraft) in [(0, false), (1, true), (5, true), (6, true), (9, false)] {
            model[VEH_MODEL_TYPE_OFF as usize / 4] = vehicle_type;
            // SAFETY: the vehicle and model cover the offsets read.
            assert_eq!(unsafe { is_aircraft(vehicle.0.as_ptr() as u64) }, aircraft);
        }
    }
}
