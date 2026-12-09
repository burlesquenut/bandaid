//! Full Mouse & Keyboard support (`LARP_CONTROLS=auto|mnk|pad`), ported
//! from gamingwithhomie/larp (`6ad6d8778`, GPL-3.0-or-later). The keyboard
//! stand-in for a pad when `bindings.ini` (`mnk`, `LARP_MNK_BINDINGS`) is
//! not set; with it set, `mnk` has the keyboard and mouse and this is off.
//!
//! - Raw Input (`WM_INPUT`) mouse look: 1:1 through the title's look camera
//!   (`crate::mouselook`, `mouse_mode = direct`, the default) where the title runs it, else
//!   (menus, the map, the weapon wheel, Alt held, `mouse_mode = stick`) the right analog stick
//! - Keys, mouse buttons and wheel notches press the pad as `controls.ini` binds them
//!   (`binds.rs`: two keys an action, tap / long / held / toggle); the defaults are
//!   the owner's keymap: LMB = RT (shoot), RMB = LT (aim), MMB = R3 (look behind),
//!   Mouse4 = LB, Mouse5 = RB, the wheel D-pad Up/Down. Mouse buttons bindable after
//!   gamingwithhomie/larp d2a79dd64, `focus` (LS+RS) after c5b085494 by greedtv92
//! - `controls.ini`: `LARP_CONTROLS_INI`, else the folder above the program's, else
//!   `larp.exe`'s own; `sensitivity`, `invert_y`, `wheel_invert` beside the bindings
//! - Cursor captured on a click in the window (in `mnk` mode, or `auto` before a
//!   pad has pressed anything); let go on focus loss, `F10`, `F2`, `Alt+Tab`, or once a
//!   pad presses something (the keyboard and mouse no longer press the pad then). While
//!   captured the cursor is held at the client area's centre (larpcity b4a934f), and the
//!   mouse's raw input is moved to the capturing window (larpcity 0aa3fc8); F10 (a system
//!   key) lets it go and it is taken back at the first mouse move after the menu closes
//!   (larpcity 2cf1ff7)
//! - Where the player sits picks among the keys (`binds.rs`, `crate::vehicle::seat`):
//!   keyboard driving, the in-vehicle keys, the pilot seat's flight keys, walk
//!   (larpcity 66269a7, ab2b8f9, 83cf82f, 4cca837, 43620b3, 5d6dee0). Off unless asked:
//!   `lmb_melee` (LARP_LMB_MELEE), `ads_sensitivity` (LARP_ADS_SENS), `flight_mouse`
//!   (LARP_FLIGHT_MOUSE)

use std::collections::HashMap;
use std::ffi::c_void;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, AtomicI32, AtomicU32, AtomicUsize, Ordering};

use super::binds::{self, Binds};
use super::{KeyState, PadState};

/// What `LARP_CONTROLS` asks for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ControlsMode {
    Auto,
    Mnk,
    Pad,
}

pub(super) fn controls_mode() -> ControlsMode {
    static MODE: OnceLock<ControlsMode> = OnceLock::new();
    *MODE.get_or_init(|| {
        let v = std::env::var("LARP_CONTROLS")
            .or_else(|_| std::env::var("DARNER_CONTROLS"))
            .unwrap_or_default()
            .trim()
            .to_ascii_lowercase();
        match v.as_str() {
            "mnk" | "kbm" | "kb" | "mouse" | "keyboard" => ControlsMode::Mnk,
            "pad" | "controller" | "gamepad" => ControlsMode::Pad,
            _ => ControlsMode::Auto,
        }
    })
}

fn mnk_enabled() -> bool {
    controls_mode() != ControlsMode::Pad
}

static RAW_DX: AtomicI32 = AtomicI32::new(0);
static RAW_DY: AtomicI32 = AtomicI32::new(0);
static WHEEL_ACCUM: AtomicI32 = AtomicI32::new(0);
static MOUSE_BUTTONS: AtomicU32 = AtomicU32::new(0);
static CAPTURED: AtomicBool = AtomicBool::new(false);
/// The window raw input was last registered for.
static RAW_WINDOW: AtomicUsize = AtomicUsize::new(0);
static SENS_BITS: AtomicU32 = AtomicU32::new(0);
static INVERT_Y: AtomicBool = AtomicBool::new(false);
static WHEEL_INVERT: AtomicBool = AtomicBool::new(false);
/// `lmb_melee` / `LARP_LMB_MELEE` (off): on foot and unarmed, the left mouse button also
/// presses X (melee; larpcity ab2b8f9).
static LMB_MELEE: AtomicBool = AtomicBool::new(false);
/// `ads_sensitivity` / `LARP_ADS_SENS` (1.0: no change; 0.1 to 2.0): the look's sensitivity
/// times this while a weapon is aimed on foot, the 1:1 look and the stick alike (larpcity ab2b8f9).
static ADS_SENS_BITS: AtomicU32 = AtomicU32::new(0);
/// `flight_mouse` / `LARP_FLIGHT_MOUSE` (off): in the pilot's seat, with flight keys bound,
/// the mouse flies (the left stick's pitch and roll) instead of turning the camera (larpcity
/// 83cf82f).
static FLIGHT_MOUSE: AtomicBool = AtomicBool::new(false);
/// The mouse flies now ([`FLIGHT_MOUSE`] in the pilot's seat, set by the poll): its counts go to
/// the stick, not the title's look.
static FLIGHT_MOUSE_LIVE: AtomicBool = AtomicBool::new(false);
/// F10 let the capture go (1), and the menu has been seen open since (2): taken back at the first
/// mouse move after it closes (larpcity 2cf1ff7).
static MENU_CAPTURE: std::sync::atomic::AtomicU8 = std::sync::atomic::AtomicU8::new(MENU_CAP_IDLE);
const MENU_CAP_IDLE: u8 = 0;
const MENU_CAP_F10_PENDING: u8 = 1;
const MENU_CAP_OPEN: u8 = 2;

const MB_LEFT: u32 = 1 << 0;
const MB_RIGHT: u32 = 1 << 1;
const MB_MIDDLE: u32 = 1 << 2;
const MB_X1: u32 = 1 << 3;
const MB_X2: u32 = 1 << 4;

/// `controls.ini`'s `key = value` lines, read once with the bindings.
static INI: OnceLock<HashMap<String, String>> = OnceLock::new();

/// A setting: `controls.ini`'s `name`, else the variable `var`.
pub(crate) fn setting(name: &str, var: &str) -> Option<String> {
    let _ = load_config();
    INI.get().and_then(|ini| ini.get(name).cloned()).or_else(|| std::env::var(var).ok())
}

/// `mouse_mode` (`LARP_MOUSE_MODE`): `stick` (or `pad`, `emulated`) makes the mouse the right
/// stick as before; anything else, unset too, is `direct` (the title's look turned 1:1).
fn direct_mode(value: Option<&str>) -> bool {
    !value.is_some_and(|v| matches!(v.trim().to_ascii_lowercase().as_str(), "stick" | "pad" | "emulated"))
}

/// The title's look hook's settings (`crate::mouselook`) for the keyboard and mouse of
/// `controls.ini`: radians per count `sensitivity` times the hook's default, `invert_y`; the
/// title's menus keep the stick. `None` (the mouse stays the right stick): pads only,
/// `bindings.ini` in charge (`mnk`), or `mouse_mode = stick`.
pub(crate) fn direct_aim() -> Option<super::mnk::AimSettings> {
    if !mnk_enabled() || std::env::var_os("LARP_MNK_BINDINGS").is_some() {
        return None;
    }
    if !direct_mode(setting("mouse_mode", "LARP_MOUSE_MODE").as_deref()) {
        tracing::info!("mouse aiming: through the right stick (mouse_mode = stick)");
        return None;
    }
    Some(super::mnk::AimSettings {
        native: true,
        sensitivity: Some(crate::mouselook::DEFAULT_SENS * f32::from_bits(SENS_BITS.load(Ordering::Relaxed))),
        invert_y: INVERT_Y.load(Ordering::Relaxed),
        menus: false,
    })
}

/// The keys `controls.ini` (or the defaults) binds to each pad control, for
/// the key-cap prompts.
pub(super) fn prompt_keys() -> Vec<(larp_core::pad::PadControl, Vec<u8>)> {
    load_config().prompt_keys()
}

fn load_config() -> &'static Binds {
    static CONFIG: OnceLock<Binds> = OnceLock::new();
    CONFIG.get_or_init(|| {
        let mut custom: HashMap<String, String> = HashMap::new();
        if let Ok(exe) = std::env::current_exe() {
            // `LARP_CONTROLS_INI` (the path the gamingwithhomie launcher templates set) first.
            let candidates = [
                std::env::var_os("LARP_CONTROLS_INI").map(std::path::PathBuf::from),
                exe.parent()
                    .and_then(|p| p.parent())
                    .map(|r| r.join("controls.ini")),
                exe.parent().map(|p| p.join("controls.ini")),
            ];
            let mut tried: Vec<String> = Vec::new();
            let mut found = false;
            for path in candidates.into_iter().flatten() {
                tried.push(path.display().to_string());
                // Not UTF-8 (UTF-16, a code page) or with a byte order mark: read all the same
                // (larpcity db2e75e).
                if let Ok(bytes) = std::fs::read(&path) {
                    tracing::info!(path = %path.display(), "loaded custom controls.ini");
                    custom = binds::parse_ini(&binds::decode_text(&bytes));
                    found = true;
                    break;
                }
            }
            if !found {
                tracing::warn!(
                    searched = %tried.join("; "),
                    "no controls.ini found (default keybinds in use); put one in the program's folder or the folder above it, or set LARP_CONTROLS_INI to its full path"
                );
            }
        }
        let env = |name: &str| std::env::var(name).or_else(|_| std::env::var(name.replacen("LARP_", "DARNER_", 1)));
        let truthy = |v: &str| v == "1" || v.eq_ignore_ascii_case("true");

        // controls.ini over the environment.
        let sens = custom
            .get("sensitivity")
            .cloned()
            .or_else(|| env("LARP_MOUSE_SENS").ok())
            .and_then(|s| s.trim().parse::<f32>().ok())
            .filter(|v| v.is_finite() && *v > 0.05)
            .unwrap_or(1.0);
        let invert_y = custom.get("invert_y").map_or_else(
            || env("LARP_MOUSE_INVERT_Y").is_ok_and(|v| v.trim() == "1"),
            |v| truthy(v),
        );
        let wheel_inv = custom.get("wheel_invert").map_or_else(
            || env("LARP_WHEEL_SCROLL_INVERT").is_ok_and(|v| v.trim() == "1"),
            |v| truthy(v),
        );
        SENS_BITS.store(sens.to_bits(), Ordering::Relaxed);
        INVERT_Y.store(invert_y, Ordering::Relaxed);
        WHEEL_INVERT.store(wheel_inv, Ordering::Relaxed);
        // Switches the file does not set, from the environment (larpcity's names).
        for (name, var) in [
            ("walk", "LARP_WALK_KEY"),
            ("walk_scale", "LARP_WALK_SCALE"),
            ("keyboard_driving", "LARP_KEYBOARD_DRIVING"),
            ("lmb_melee", "LARP_LMB_MELEE"),
            ("ads_sensitivity", "LARP_ADS_SENS"),
            ("flight_mouse", "LARP_FLIGHT_MOUSE"),
        ] {
            if !custom.contains_key(name)
                && let Ok(v) = std::env::var(var)
            {
                custom.insert(name.to_owned(), v.trim().to_owned());
            }
        }
        let flag = |name: &str| custom.get(name).and_then(|v| binds::on_off(v)).unwrap_or(false);
        let ads = custom
            .get("ads_sensitivity")
            .and_then(|v| v.trim().parse::<f32>().ok())
            .filter(|v| v.is_finite())
            .unwrap_or(1.0)
            .clamp(0.1, 2.0);
        LMB_MELEE.store(flag("lmb_melee"), Ordering::Relaxed);
        ADS_SENS_BITS.store(ads.to_bits(), Ordering::Relaxed);
        FLIGHT_MOUSE.store(flag("flight_mouse"), Ordering::Relaxed);
        let binds = Binds::from_ini(&custom);
        tracing::info!(
            profile = if binds.classic { "classic" } else { "owner" },
            keyboard_driving = binds.keyboard_driving,
            flight_keys = binds.flight,
            walk_scale = binds.walk_scale,
            lmb_melee = flag("lmb_melee"),
            ads_sensitivity = ads,
            flight_mouse = flag("flight_mouse"),
            "keyboard and mouse: controls ready"
        );
        let _ = INI.set(custom);
        binds
    })
}

/// The mouse button bit of a virtual key, `None` for a keyboard key.
fn mouse_bit(vk: u8) -> Option<u32> {
    match vk {
        0x01 => Some(MB_LEFT),
        0x02 => Some(MB_RIGHT),
        0x04 => Some(MB_MIDDLE),
        0x05 => Some(MB_X1),
        0x06 => Some(MB_X2),
        _ => None,
    }
}

pub(super) fn mouse_captured() -> bool {
    CAPTURED.load(Ordering::Relaxed)
}

/// `keyboard_driving` (on by default): at the wheel W / S are gas / brake (for the keyboard
/// stand-in without a capture too, `gameinput::fallback`).
pub(super) fn keyboard_driving() -> bool {
    load_config().keyboard_driving
}

/// `ads_sensitivity`'s factor (1.0: none).
fn ads_multiplier() -> f32 {
    match ADS_SENS_BITS.load(Ordering::Relaxed) {
        0 => 1.0,
        bits => f32::from_bits(bits).clamp(0.1, 2.0),
    }
}

/// On foot, the wheel shut and unarmed, LMB also presses X when `lmb_melee` is on (larpcity
/// ab2b8f9). An unknown weapon presses nothing, so hip fire never melees.
fn lmb_melee(enabled: bool, on_foot: bool, wheel_open: bool, mb: u32, unarmed: Option<bool>) -> u32 {
    if enabled && on_foot && !wheel_open && mb & MB_LEFT != 0 && unarmed == Some(true) { super::X } else { 0 }
}

/// Of a key axis and a mouse axis, the one pushed further (larpcity 83cf82f).
fn stronger(key: f32, mouse: f32) -> f32 {
    if mouse.abs() > key.abs() { mouse } else { key }
}

/// Raw mouse input for `hwnd`, again each time the focus moves to another
/// of the process's windows (the title's, or the one the picture is shown in).
fn register_raw_mouse(hwnd: *mut c_void) {
    // SAFETY: a plain query.
    let foreground = unsafe { windows_sys::Win32::UI::WindowsAndMessaging::GetForegroundWindow() };
    if foreground != hwnd {
        return;
    }
    retarget_raw_mouse(hwnd);
}

/// Raw mouse input for `hwnd` unless it already has it: also when it takes the capture, so the
/// counts follow the window that holds the cursor (larpcity 0aa3fc8). A failed registration is
/// tried again at the next message.
fn retarget_raw_mouse(hwnd: *mut c_void) {
    use windows_sys::Win32::UI::Input::{RAWINPUTDEVICE, RegisterRawInputDevices};
    if hwnd.is_null() || RAW_WINDOW.swap(hwnd as usize, Ordering::Relaxed) == hwnd as usize {
        return;
    }
    let _ = load_config();
    if mouse_thread() && !THREAD_FAILED.load(Ordering::Relaxed) {
        start_mouse_thread();
        return;
    }
    // The mouse (generic desktop page, usage 2), its messages to `hwnd`.
    let rid = RAWINPUTDEVICE {
        usUsagePage: 0x01,
        usUsage: 0x02,
        dwFlags: 0,
        hwndTarget: hwnd,
    };
    // SAFETY: one device entry for a window of this process, on its thread.
    if unsafe { RegisterRawInputDevices(&rid, 1, size_of::<RAWINPUTDEVICE>() as u32) } == 0 {
        tracing::warn!("mouse: RegisterRawInputDevices failed");
        RAW_WINDOW.store(0, Ordering::Relaxed);
    } else {
        tracing::info!("mouse: Raw Input registered for KB+M camera control");
    }
}

/// The cursor held on one pixel at the client area's centre while captured (larpcity b4a934f,
/// #1063): a clip of the whole client area let the pointer ride its edges.
fn clip_cursor_to_client_center(hwnd: *mut c_void) {
    use windows_sys::Win32::Foundation::{POINT, RECT};
    use windows_sys::Win32::Graphics::Gdi::ClientToScreen;
    use windows_sys::Win32::UI::WindowsAndMessaging::{ClipCursor, GetClientRect, SetCursorPos};
    let mut rc = RECT { left: 0, top: 0, right: 0, bottom: 0 };
    // SAFETY: plain Win32 calls with locals.
    unsafe {
        if GetClientRect(hwnd, &mut rc) == 0 {
            return;
        }
        let mut center = POINT { x: (rc.left + rc.right) / 2, y: (rc.top + rc.bottom) / 2 };
        if ClientToScreen(hwnd, &mut center) == 0 {
            return;
        }
        SetCursorPos(center.x, center.y);
        let clip = RECT { left: center.x, top: center.y, right: center.x + 1, bottom: center.y + 1 };
        ClipCursor(&clip);
    }
}

fn set_capture(hwnd: *mut c_void, capture: bool) {
    use windows_sys::Win32::UI::WindowsAndMessaging::{ClipCursor, ShowCursor};
    if CAPTURED.swap(capture, Ordering::Relaxed) == capture {
        return;
    }
    // SAFETY: plain Win32 calls on the window's thread, with locals.
    unsafe {
        if capture {
            if !mouse_thread() || THREAD_FAILED.load(Ordering::Relaxed) {
                retarget_raw_mouse(hwnd);
            }
            clip_cursor_to_client_center(hwnd);
            while ShowCursor(0) >= 0 {}
            tracing::debug!("mouse: captured for camera look (centre-locked)");
        } else {
            ClipCursor(std::ptr::null());
            crate::mouselook::set_captured(hwnd, false);
            while ShowCursor(1) < 0 {}
            MOUSE_BUTTONS.store(0, Ordering::Relaxed);
            RAW_DX.store(0, Ordering::Relaxed);
            RAW_DY.store(0, Ordering::Relaxed);
            FLIGHT_MOUSE_LIVE.store(false, Ordering::Relaxed);
            crate::mouselook::set_aim_scale(1.0);
            tracing::debug!("mouse: released");
        }
    }
}

/// A window message (through `mnk::window_message`, only while `bindings.ini`
/// is off): true when it was taken (the click that captures the cursor).
pub(super) fn handle_window_message(
    hwnd: *mut c_void,
    message: u32,
    wparam: usize,
    lparam: isize,
) -> bool {
    use windows_sys::Win32::UI::WindowsAndMessaging as wm;

    if !mnk_enabled() || hwnd.is_null() {
        return false;
    }
    register_raw_mouse(hwnd);
    // A key or a mouse button hands control back to the keyboard and mouse (a pad takes it again
    // with its next press).
    if matches!(
        message,
        wm::WM_KEYDOWN | wm::WM_SYSKEYDOWN | wm::WM_LBUTTONDOWN | wm::WM_RBUTTONDOWN | wm::WM_MBUTTONDOWN | wm::WM_XBUTTONDOWN
    ) && super::HOST_PAD_USED.swap(false, Ordering::Relaxed)
    {
        tracing::debug!("input: the keyboard and mouse are in use again");
    }
    let pad_used = super::HOST_PAD_USED.load(Ordering::Relaxed);
    // With a pad in the user's hands the mouse presses nothing: the cursor is theirs again.
    if pad_used && CAPTURED.load(Ordering::Relaxed) {
        set_capture(hwnd, false);
    }
    // F10 let the capture go: once its menu has been open and is shut again, the first mouse
    // move takes it back (larpcity 2cf1ff7).
    let menu_open = super::f10_open();
    match MENU_CAPTURE.load(Ordering::Relaxed) {
        MENU_CAP_F10_PENDING if menu_open => MENU_CAPTURE.store(MENU_CAP_OPEN, Ordering::Relaxed),
        MENU_CAP_OPEN if !menu_open && !pad_used && matches!(message, wm::WM_MOUSEMOVE | wm::WM_INPUT) => {
            MENU_CAPTURE.store(MENU_CAP_IDLE, Ordering::Relaxed);
            set_capture(hwnd, true);
        }
        _ => {}
    }

    let x_bit = || match (wparam >> 16) as u16 {
        1 => MB_X1,
        2 => MB_X2,
        _ => 0,
    };
    match message {
        wm::WM_KILLFOCUS => {
            MENU_CAPTURE.store(MENU_CAP_IDLE, Ordering::Relaxed);
            set_capture(hwnd, false);
        }
        wm::WM_ACTIVATE if (wparam & 0xFFFF) == 0 => {
            MENU_CAPTURE.store(MENU_CAP_IDLE, Ordering::Relaxed);
            set_capture(hwnd, false);
        }
        // The centre moved with the window (larpcity b4a934f).
        wm::WM_ACTIVATE | wm::WM_SIZE | wm::WM_MOVE if CAPTURED.load(Ordering::Relaxed) => clip_cursor_to_client_center(hwnd),
        wm::WM_LBUTTONDOWN => {
            if !CAPTURED.load(Ordering::Relaxed) && !pad_used && !menu_open {
                MENU_CAPTURE.store(MENU_CAP_IDLE, Ordering::Relaxed);
                set_capture(hwnd, true);
                return true;
            }
            MOUSE_BUTTONS.fetch_or(MB_LEFT, Ordering::Relaxed);
        }
        wm::WM_LBUTTONUP => _ = MOUSE_BUTTONS.fetch_and(!MB_LEFT, Ordering::Relaxed),
        wm::WM_RBUTTONDOWN => _ = MOUSE_BUTTONS.fetch_or(MB_RIGHT, Ordering::Relaxed),
        wm::WM_RBUTTONUP => _ = MOUSE_BUTTONS.fetch_and(!MB_RIGHT, Ordering::Relaxed),
        wm::WM_MBUTTONDOWN => _ = MOUSE_BUTTONS.fetch_or(MB_MIDDLE, Ordering::Relaxed),
        wm::WM_MBUTTONUP => _ = MOUSE_BUTTONS.fetch_and(!MB_MIDDLE, Ordering::Relaxed),
        wm::WM_XBUTTONDOWN => _ = MOUSE_BUTTONS.fetch_or(x_bit(), Ordering::Relaxed),
        wm::WM_XBUTTONUP => _ = MOUSE_BUTTONS.fetch_and(!x_bit(), Ordering::Relaxed),
        wm::WM_MOUSEWHEEL if CAPTURED.load(Ordering::Relaxed) => {
            let delta = i32::from((wparam >> 16) as u16 as i16);
            let signed = if WHEEL_INVERT.load(Ordering::Relaxed) {
                -delta
            } else {
                delta
            };
            WHEEL_ACCUM.fetch_add(signed, Ordering::Relaxed);
        }
        // F10 (larp's settings menu; a system key, `WM_SYSKEYDOWN`) gives the cursor back until
        // the menu shuts (larpcity 2cf1ff7); F2 until a click takes it again.
        wm::WM_KEYDOWN | wm::WM_SYSKEYDOWN if wparam == 0x79 => {
            if CAPTURED.load(Ordering::Relaxed) && !menu_open {
                set_capture(hwnd, false);
                MENU_CAPTURE.store(MENU_CAP_F10_PENDING, Ordering::Relaxed);
            }
        }
        wm::WM_KEYDOWN if wparam == 0x71 => set_capture(hwnd, false),
        wm::WM_INPUT if (!mouse_thread() || THREAD_FAILED.load(Ordering::Relaxed)) && CAPTURED.load(Ordering::Relaxed) => raw_mouse_message(lparam),
        _ => {}
    }
    false
}

/// `LARP_MOUSE_THREAD=1` (off by default): the mouse's raw input goes to a window of a thread of
/// its own (`larp-mouse`), which only waits for it, and not to the game's window, whose thread
/// takes its messages when the title gets to them: counts then reach the look as the mouse sends
/// them, not in the lumps of that thread's turns (a frame's look with none, the next with two
/// frames' worth).
pub(super) fn mouse_thread() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| {
        let on = std::env::var("LARP_MOUSE_THREAD").is_ok_and(|v| matches!(v.trim(), "1" | "on" | "true"));
        if on {
            tracing::info!("mouse: raw input on a thread of its own (LARP_MOUSE_THREAD=1)");
        }
        on
    })
}

/// One `WM_INPUT` of the mouse while captured: its relative counts to the title's look, or the
/// right stick's.
fn raw_mouse_message(lparam: isize) {
    use windows_sys::Win32::UI::Input::{GetRawInputData, HRAWINPUT, RAWINPUT, RAWINPUTHEADER, RID_INPUT, RIM_TYPEMOUSE};
    let mut raw = std::mem::MaybeUninit::<RAWINPUT>::zeroed();
    let mut size = size_of::<RAWINPUT>() as u32;
    // SAFETY: a buffer of a whole RAWINPUT, its size given.
    let got = unsafe {
        GetRawInputData(lparam as HRAWINPUT, RID_INPUT, raw.as_mut_ptr().cast(), &mut size, size_of::<RAWINPUTHEADER>() as u32)
    };
    if got == u32::MAX {
        return;
    }
    // SAFETY: zeroed, then filled by the system.
    let raw = unsafe { raw.assume_init() };
    if raw.header.dwType != RIM_TYPEMOUSE {
        return;
    }
    // SAFETY: a mouse's input.
    let m = unsafe { &raw.data.mouse };
    // Relative motion only: the title's look takes it 1:1 where it can
    // (Alt held keeps it on the stick, for mini-games that read the stick).
    // The mouse flying an aircraft (`flight_mouse`) moves the stick, not the look.
    if (m.usFlags & 1) == 0
        && (FLIGHT_MOUSE_LIVE.load(Ordering::Relaxed) || alt_held() || !crate::mouselook::feed(m.lLastX, m.lLastY))
    {
        RAW_DX.fetch_add(m.lLastX, Ordering::Relaxed);
        RAW_DY.fetch_add(m.lLastY, Ordering::Relaxed);
    }
}

/// Starts `larp-mouse` once (`LARP_MOUSE_THREAD=1`): a message-only window registered for the
/// mouse's raw input wherever the focus is (`RIDEV_INPUTSINK`; counts are only taken while the
/// game's window holds the capture), and a loop that waits for its messages.
fn start_mouse_thread() {
    static STARTED: std::sync::Once = std::sync::Once::new();
    STARTED.call_once(|| {
        let made = std::thread::Builder::new().name("larp-mouse".into()).spawn(|| {
            use windows_sys::Win32::UI::Input::{RAWINPUTDEVICE, RIDEV_INPUTSINK, RegisterRawInputDevices};
            use windows_sys::Win32::UI::WindowsAndMessaging as wm;
            unsafe extern "system" fn proc(hwnd: windows_sys::Win32::Foundation::HWND, message: u32, wparam: usize, lparam: isize) -> isize {
                if message == wm::WM_INPUT && CAPTURED.load(Ordering::Relaxed) {
                    raw_mouse_message(lparam);
                }
                // SAFETY: the default handling of a message of this thread's window (it frees
                // a WM_INPUT's data).
                unsafe { wm::DefWindowProcW(hwnd, message, wparam, lparam) }
            }
            let name: Vec<u16> = "larp-mouse\0".encode_utf16().collect();
            // SAFETY: a class and a message-only window of this thread, the strings alive
            // through the calls; the loop is the standard one.
            unsafe {
                let class = wm::WNDCLASSEXW {
                    cbSize: size_of::<wm::WNDCLASSEXW>() as u32,
                    lpfnWndProc: Some(proc),
                    lpszClassName: name.as_ptr(),
                    ..std::mem::zeroed()
                };
                wm::RegisterClassExW(&class);
                let hwnd = wm::CreateWindowExW(
                    0,
                    name.as_ptr(),
                    name.as_ptr(),
                    0,
                    0,
                    0,
                    0,
                    0,
                    wm::HWND_MESSAGE,
                    std::ptr::null_mut(),
                    std::ptr::null_mut(),
                    std::ptr::null(),
                );
                if hwnd.is_null() {
                    tracing::warn!(error = %std::io::Error::last_os_error(), "mouse: no window for the mouse thread; the mouse stays on the game's window");
                    THREAD_FAILED.store(true, Ordering::Relaxed);
                    RAW_WINDOW.store(0, Ordering::Relaxed);
                    return;
                }
                let rid = RAWINPUTDEVICE { usUsagePage: 0x01, usUsage: 0x02, dwFlags: RIDEV_INPUTSINK, hwndTarget: hwnd };
                if RegisterRawInputDevices(&rid, 1, size_of::<RAWINPUTDEVICE>() as u32) == 0 {
                    tracing::warn!(error = %std::io::Error::last_os_error(), "mouse: raw input not registered for the mouse thread; the mouse stays on the game's window");
                    THREAD_FAILED.store(true, Ordering::Relaxed);
                    RAW_WINDOW.store(0, Ordering::Relaxed);
                    return;
                }
                tracing::info!("mouse: Raw Input registered on the mouse thread's window");
                let mut message: wm::MSG = std::mem::zeroed();
                while wm::GetMessageW(&mut message, std::ptr::null_mut(), 0, 0) > 0 {
                    wm::DispatchMessageW(&message);
                }
            }
        });
        if made.is_err() {
            THREAD_FAILED.store(true, Ordering::Relaxed);
        }
    });
}

/// The mouse thread could not be set up: the game's window has the raw input, as without it.
static THREAD_FAILED: AtomicBool = AtomicBool::new(false);

/// Alt is held: the mouse is the right stick meanwhile (after gamingwithhomie/larp 449414335's
/// `right_stick_mouse`, by greedtv92: lock picking, car jacking, fishing).
fn alt_held() -> bool {
    // SAFETY: a plain query.
    unsafe { windows_sys::Win32::UI::Input::KeyboardAndMouse::GetAsyncKeyState(0x12) < 0 }
}

/// The pad as the keyboard and mouse press it, when `LARP_CONTROLS=mnk` or the
/// mouse is captured (`fallback`).
pub(super) fn mnk_pad(keys: &[KeyState]) -> PadState {
    static STATE: std::sync::Mutex<binds::State> = std::sync::Mutex::new(binds::State::new());
    let cfg = load_config();
    let mb = if CAPTURED.load(Ordering::Relaxed) {
        MOUSE_BUTTONS.load(Ordering::Relaxed)
    } else {
        0
    };
    let wheel = WHEEL_ACCUM.swap(0, Ordering::Relaxed);
    let held = |vk: u8| match mouse_bit(vk) {
        Some(bit) => mb & bit != 0,
        // Shift, Ctrl and Alt are bound by their shared code; the keys come as their left and right.
        None => match vk {
            0x10..=0x12 => {
                let sides = [[0xA0, 0xA1], [0xA2, 0xA3], [0xA4, 0xA5]][usize::from(vk - 0x10)];
                keys.iter().any(|k| sides.contains(&k.virtual_key))
            }
            _ => keys.iter().any(|k| k.virtual_key == vk),
        },
    };
    let notch = |vk: u8| (vk == binds::WHEEL_UP && wheel > 0) || (vk == binds::WHEEL_DOWN && wheel < 0);
    // Where the player sits: the wheel's and the pilot seat's keys (`binds`).
    let seat = crate::vehicle::seat();
    let pressed = STATE.lock().unwrap_or_else(|e| e.into_inner()).step(cfg, held, notch, std::time::Instant::now(), seat);
    let mut buttons = pressed.buttons;
    let (mut left_x, mut left_y) = (pressed.left[0], pressed.left[1]);

    // Weapon-aware extras (off unless asked; larpcity ab2b8f9): the weapon is read only for them,
    // on foot.
    let melee_on = LMB_MELEE.load(Ordering::Relaxed);
    let ads = ads_multiplier();
    let mut aiming = false;
    if (melee_on || ads != 1.0) && seat == binds::Seat::None {
        let wheel_open = crate::mouselook::radial_wheel_active();
        let unarmed = crate::vehicle::is_unarmed();
        buttons |= lmb_melee(melee_on, true, wheel_open, mb, unarmed);
        aiming = !wheel_open && unarmed == Some(false) && pressed.left_trigger > 0.5;
    }
    let look_scale = if aiming { ads } else { 1.0 };
    if ads != 1.0 {
        // The 1:1 look's share (`crate::mouselook`).
        crate::mouselook::set_aim_scale(look_scale);
    }
    // The mouse flies in the pilot's seat (`flight_mouse`, with flight keys bound).
    let flight_mouse = FLIGHT_MOUSE.load(Ordering::Relaxed) && cfg.flight && seat == binds::Seat::AircraftPilot;
    FLIGHT_MOUSE_LIVE.store(flight_mouse, Ordering::Relaxed);

    let dx = RAW_DX.swap(0, Ordering::Relaxed) as f32;
    let dy = RAW_DY.swap(0, Ordering::Relaxed) as f32;
    let sens = f32::from_bits(SENS_BITS.load(Ordering::Relaxed)).max(0.05);
    // Raw mouse counts per poll to [-1, 1] stick deflection.
    let scale = 0.045 * sens * look_scale;
    let mut rx = (dx * scale).clamp(-1.0, 1.0);
    let y_sign = if INVERT_Y.load(Ordering::Relaxed) {
        1.0
    } else {
        -1.0
    };
    let mut ry = (dy * scale * y_sign).clamp(-1.0, 1.0);
    if flight_mouse {
        left_x = stronger(left_x, rx);
        left_y = stronger(left_y, ry);
        (rx, ry) = (0.0, 0.0);
    }

    // Keys bound to the right stick while the mouse is still.
    if rx == 0.0 {
        rx = pressed.right[0];
    }
    if ry == 0.0 {
        ry = pressed.right[1];
    }

    PadState {
        buttons,
        left_trigger: pressed.left_trigger,
        right_trigger: pressed.right_trigger,
        left_x,
        left_y,
        right_x: rx,
        right_y: ry,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mouse_mode_is_direct_unless_stick() {
        assert!(direct_mode(None));
        assert!(direct_mode(Some("direct")));
        assert!(direct_mode(Some("")));
        assert!(!direct_mode(Some("stick")));
        assert!(!direct_mode(Some(" Stick ")));
        assert!(!direct_mode(Some("emulated")));
    }

    /// larpcity ab2b8f9: LMB melees on foot, unarmed and out of the wheel only.
    #[test]
    fn lmb_melee_only_on_foot_unarmed() {
        use super::super::X;
        assert_eq!(lmb_melee(true, true, false, MB_LEFT, Some(true)), X);
        assert_eq!(lmb_melee(false, true, false, MB_LEFT, Some(true)), 0);
        assert_eq!(lmb_melee(true, false, false, MB_LEFT, Some(true)), 0);
        assert_eq!(lmb_melee(true, true, true, MB_LEFT, Some(true)), 0);
        assert_eq!(lmb_melee(true, true, false, MB_LEFT, Some(false)), 0);
        assert_eq!(lmb_melee(true, true, false, MB_LEFT, None), 0);
        assert_eq!(lmb_melee(true, true, false, MB_RIGHT, Some(true)), 0);
    }

    #[test]
    fn the_stronger_axis_wins() {
        assert_eq!(stronger(1.0, 0.5), 1.0);
        assert_eq!(stronger(0.0, -0.5), -0.5);
        assert_eq!(stronger(-1.0, 0.9), -1.0);
    }
}
