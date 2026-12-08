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
//!   pad presses something (the keyboard and mouse no longer press the pad then)

use std::collections::HashMap;
use std::ffi::c_void;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, AtomicI32, AtomicU32, AtomicUsize, Ordering};

use super::binds::{self, Binds};
use super::{KeyState, PadState};

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum ControlsMode {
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
                if let Ok(text) = std::fs::read_to_string(&path) {
                    tracing::info!(path = %path.display(), "loaded custom controls.ini");
                    custom = binds::parse_ini(&text);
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
        let binds = Binds::from_ini(&custom);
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

/// Raw mouse input for `hwnd`, again each time the focus moves to another
/// of the process's windows (the title's, or the one the picture is shown in).
fn register_raw_mouse(hwnd: *mut c_void) {
    use windows_sys::Win32::UI::Input::{RAWINPUTDEVICE, RegisterRawInputDevices};
    // SAFETY: a plain query.
    let foreground = unsafe { windows_sys::Win32::UI::WindowsAndMessaging::GetForegroundWindow() };
    if foreground != hwnd || RAW_WINDOW.swap(hwnd as usize, Ordering::Relaxed) == hwnd as usize {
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
    } else {
        tracing::info!("mouse: Raw Input registered for KB+M camera control");
    }
}

fn set_capture(hwnd: *mut c_void, capture: bool) {
    use windows_sys::Win32::Foundation::{POINT, RECT};
    use windows_sys::Win32::Graphics::Gdi::ClientToScreen;
    use windows_sys::Win32::UI::WindowsAndMessaging::{ClipCursor, GetClientRect, ShowCursor};
    if CAPTURED.swap(capture, Ordering::Relaxed) == capture {
        return;
    }
    // SAFETY: plain Win32 calls on the window's thread, with locals.
    unsafe {
        if capture {
            let mut rc = RECT {
                left: 0,
                top: 0,
                right: 0,
                bottom: 0,
            };
            if GetClientRect(hwnd, &mut rc) != 0 {
                let mut tl = POINT {
                    x: rc.left,
                    y: rc.top,
                };
                let mut br = POINT {
                    x: rc.right,
                    y: rc.bottom,
                };
                ClientToScreen(hwnd, &mut tl);
                ClientToScreen(hwnd, &mut br);
                let clip = RECT {
                    left: tl.x,
                    top: tl.y,
                    right: br.x,
                    bottom: br.y,
                };
                ClipCursor(&clip);
            }
            while ShowCursor(0) >= 0 {}
            tracing::debug!("mouse: captured for camera look");
        } else {
            ClipCursor(std::ptr::null());
            crate::mouselook::set_captured(hwnd, false);
            while ShowCursor(1) < 0 {}
            MOUSE_BUTTONS.store(0, Ordering::Relaxed);
            RAW_DX.store(0, Ordering::Relaxed);
            RAW_DY.store(0, Ordering::Relaxed);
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

    let x_bit = || match (wparam >> 16) as u16 {
        1 => MB_X1,
        2 => MB_X2,
        _ => 0,
    };
    match message {
        wm::WM_KILLFOCUS => set_capture(hwnd, false),
        wm::WM_ACTIVATE if (wparam & 0xFFFF) == 0 => set_capture(hwnd, false),
        wm::WM_LBUTTONDOWN => {
            if !CAPTURED.load(Ordering::Relaxed) && !pad_used {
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
        // F10 (larp's settings menu) and F2 give the cursor back; a click takes it again.
        wm::WM_KEYDOWN if wparam == 0x79 || wparam == 0x71 => set_capture(hwnd, false),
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
    if (m.usFlags & 1) == 0 && (alt_held() || !crate::mouselook::feed(m.lLastX, m.lLastY)) {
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
    binds::IN_VEHICLE.store(crate::vehicle::in_vehicle(), Ordering::Relaxed);
    let pressed = STATE.lock().unwrap_or_else(|e| e.into_inner()).step(cfg, held, notch, std::time::Instant::now());

    let dx = RAW_DX.swap(0, Ordering::Relaxed) as f32;
    let dy = RAW_DY.swap(0, Ordering::Relaxed) as f32;
    let sens = f32::from_bits(SENS_BITS.load(Ordering::Relaxed)).max(0.05);
    // Raw mouse counts per poll to [-1, 1] stick deflection.
    let scale = 0.045 * sens;
    let mut rx = (dx * scale).clamp(-1.0, 1.0);
    let y_sign = if INVERT_Y.load(Ordering::Relaxed) {
        1.0
    } else {
        -1.0
    };
    let mut ry = (dy * scale * y_sign).clamp(-1.0, 1.0);

    // Keys bound to the right stick while the mouse is still.
    if rx == 0.0 {
        rx = pressed.right[0];
    }
    if ry == 0.0 {
        ry = pressed.right[1];
    }

    PadState {
        buttons: pressed.buttons,
        left_trigger: pressed.left_trigger,
        right_trigger: pressed.right_trigger,
        left_x: pressed.left[0],
        left_y: pressed.left[1],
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
}
