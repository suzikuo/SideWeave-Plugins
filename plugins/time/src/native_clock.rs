//! High-DPI GDI+ single-pass ARGB32 native floating clock for Windows.
//!
//! Key features:
//! - Single-pass GDI+ `PixelFormat32bppPARGB` rendering into a cached `CreateDIBSection`
//!   (eliminates 2-pass magenta chroma-key hacks, per-pixel f64 math, and GDI jagged edges).
//! - Bulletproof lock-free click-through (`WS_EX_LAYERED | WS_EX_TRANSPARENT | WS_EX_NOACTIVATE`
//!   + lock-free `WM_NCHITTEST => HTTRANSPARENT` + `WM_MOUSEACTIVATE => MA_NOACTIVATEANDEAT`
//!   + guarded `WM_STYLECHANGED` re-enforcement so host/Tauri calls never strip click-through).
//! - 3 crisp skins: `mini` (horizontal/vertical + soft shadow), `card` (date/weekday + alarm pill),
//!   and `pomodoro` (anti-aliased progress bar + hoverable Start/Reset/Skip controls).
//! - SnowAir GDI+ custom right-click context menu (`clock_menu.rs`).

use std::collections::HashMap;
use std::ffi::c_void;
use std::mem::{size_of, zeroed};
use std::ptr::{null, null_mut};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use chrono::{Datelike, Local, Timelike};
use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, SIZE, WPARAM};
use windows_sys::Win32::Graphics::Gdi::{
    BeginPaint, CreateCompatibleDC, CreateDIBSection, DeleteDC, DeleteObject, EndPaint, GetDC,
    InvalidateRect, ReleaseDC, SelectObject, AC_SRC_ALPHA, AC_SRC_OVER, BITMAPINFO,
    BITMAPINFOHEADER, BI_RGB, BLENDFUNCTION, DIB_RGB_COLORS, HBITMAP, HDC, HGDIOBJ,
};
use windows_sys::Win32::Graphics::GdiPlus::{
    FillModeAlternate, FontStyleBold, FontStyleRegular, GdipAddPathArc, GdipClosePathFigure,
    GdipCreateBitmapFromScan0, GdipCreateFont, GdipCreateFontFamilyFromName, GdipCreatePath,
    GdipCreatePen1, GdipCreateSolidFill, GdipCreateStringFormat, GdipDeleteBrush, GdipDeleteFont,
    GdipDeleteFontFamily, GdipDeleteGraphics, GdipDeletePath, GdipDeletePen,
    GdipDeleteStringFormat, GdipDisposeImage, GdipDrawPath, GdipDrawString, GdipFillPath,
    GdipGetImageGraphicsContext, GdipGraphicsClear, GdipSetPixelOffsetMode, GdipSetSmoothingMode,
    GdipSetStringFormatAlign, GdipSetStringFormatFlags, GdipSetStringFormatLineAlign,
    GdipSetStringFormatTrimming, GdipSetTextRenderingHint, GdiplusStartup, GdiplusStartupInput,
    GpBitmap, GpBrush, GpFont, GpFontFamily, GpGraphics, GpImage, GpPath, GpPen, GpSolidFill,
    GpStringFormat, PixelOffsetModeHalf, RectF, SmoothingModeAntiAlias8x8, StringAlignmentCenter,
    StringFormatFlagsNoWrap, StringTrimmingEllipsisCharacter, TextRenderingHintAntiAliasGridFit,
    UnitPixel,
};
use windows_sys::Win32::UI::Controls::WM_MOUSELEAVE;
use windows_sys::Win32::UI::HiDpi::GetDpiForWindow;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
    ReleaseCapture, TrackMouseEvent, TME_LEAVE, TRACKMOUSEEVENT,
};
use windows_sys::Win32::UI::Shell::{
    DefSubclassProc, RemoveWindowSubclass, SetWindowSubclass, SUBCLASSPROC,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    GetClientRect, GetWindowLongPtrW, GetWindowRect, KillTimer, LoadCursorW, PostMessageW,
    SendMessageW, SetCursor, SetTimer, SetWindowLongPtrW, SetWindowPos, UpdateLayeredWindow,
    GWL_EXSTYLE, HTCAPTION, HTTRANSPARENT, IDC_ARROW, IDC_HAND, MA_NOACTIVATE, MA_NOACTIVATEANDEAT,
    SWP_FRAMECHANGED, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SWP_NOZORDER, ULW_ALPHA, WM_APP,
    WM_ERASEBKGND, WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MOUSEACTIVATE, WM_MOUSEMOVE, WM_NCDESTROY,
    WM_NCHITTEST, WM_NCLBUTTONDOWN, WM_PAINT, WM_RBUTTONDOWN, WM_RBUTTONUP, WM_SETCURSOR,
    WM_SHOWWINDOW, WM_SIZE, WM_STYLECHANGED, WM_TIMER, WS_EX_LAYERED, WS_EX_NOACTIVATE,
    WS_EX_TOOLWINDOW, WS_EX_TRANSPARENT,
};

use crate::clock_menu::{self, ClockMenuAction};
use crate::model::{
    chinese_weekday, ClockStyle, CountdownTimer, NextAlarm, PomodoroSnapshot, TimeSnapshot,
    ALARM_WARNING_SECS,
};
use crate::scheduler::sync_windows_theme_is_dark;

const SUBCLASS_ID: usize = 0xA61C_0201;
const CLOCK_TIMER_ID: usize = 0xA61C_0202;
const PIXEL_FORMAT_32BPP_PARGB: i32 = 0x000E_200B;

/// Custom async messages processed strictly on the HWND's owning Win32 UI thread,
/// eliminating cross-thread Win32 blocking and `Invocation::lock` re-entrancy deadlocks.
const WM_APP_SYNC: u32 = WM_APP + 0x41;
const WM_APP_DETACH: u32 = WM_APP + 0x42;

const SYNC_STYLE: usize = 1 << 0;
const SYNC_TIMER: usize = 1 << 1;
const SYNC_PAINT: usize = 1 << 2;
const SYNC_CLOSE_MENU: usize = 1 << 3;

fn post_sync(hwnd: HWND, flags: usize) {
    if !hwnd.is_null() {
        unsafe {
            let _ = PostMessageW(hwnd, WM_APP_SYNC, flags, 0);
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum PomoButton {
    Toggle,
    Reset,
    Skip,
}

#[derive(Clone, Default, PartialEq, Eq)]
struct AlarmLabel {
    id: String,
    label: String,
}

#[derive(Clone)]
struct CachedSnapshot {
    alarms: Vec<AlarmLabel>,
    next: Option<NextAlarm>,
    alarm_flash_enabled: bool,
    pomodoro: PomodoroSnapshot,
    /// Wall-clock unix timestamp when `pomodoro` snapshot was captured (for smooth second ticks)
    pomo_captured_unix: i64,
    active_timer: Option<(String, i64)>, // (label, target_end_unix)
}

impl Default for CachedSnapshot {
    fn default() -> Self {
        Self {
            alarms: Vec::new(),
            next: None,
            alarm_flash_enabled: true,
            pomodoro: PomodoroSnapshot {
                phase: "work".into(),
                remaining_secs: 25 * 60,
                total_secs: 25 * 60,
                running: false,
                rounds_today: 0,
            },
            pomo_captured_unix: 0,
            active_timer: None,
        }
    }
}

struct CachedSurface {
    width: i32,
    height: i32,
    mem_dc: HDC,
    bitmap: HBITMAP,
    old_bitmap: HGDIOBJ,
    pixels: *mut u8,
}

impl CachedSurface {
    unsafe fn ensure(
        slot: &mut Option<Self>,
        screen_dc: HDC,
        width: i32,
        height: i32,
    ) -> Option<&mut Self> {
        if let Some(existing) = slot.as_ref() {
            if existing.width == width && existing.height == height {
                return slot.as_mut();
            }
        }
        if let Some(old) = slot.take() {
            old.destroy();
        }
        let mem_dc = CreateCompatibleDC(screen_dc);
        if mem_dc.is_null() {
            return None;
        }
        let mut bi: BITMAPINFO = zeroed();
        bi.bmiHeader = BITMAPINFOHEADER {
            biSize: size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: width,
            biHeight: -height,
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB,
            ..zeroed()
        };
        let mut pixels: *mut c_void = null_mut();
        let bitmap = CreateDIBSection(screen_dc, &bi, DIB_RGB_COLORS, &mut pixels, null_mut(), 0);
        if bitmap.is_null() || pixels.is_null() {
            if !bitmap.is_null() {
                DeleteObject(bitmap as HGDIOBJ);
            }
            DeleteDC(mem_dc);
            return None;
        }
        let old_bitmap = SelectObject(mem_dc, bitmap as HGDIOBJ);
        *slot = Some(Self {
            width,
            height,
            mem_dc,
            bitmap,
            old_bitmap,
            pixels: pixels.cast::<u8>(),
        });
        slot.as_mut()
    }

    unsafe fn destroy(mut self) {
        self.destroy_inner();
    }

    unsafe fn destroy_inner(&mut self) {
        if !self.mem_dc.is_null() {
            if !self.old_bitmap.is_null() {
                SelectObject(self.mem_dc, self.old_bitmap);
                self.old_bitmap = null_mut();
            }
            if !self.bitmap.is_null() {
                DeleteObject(self.bitmap as HGDIOBJ);
                self.bitmap = null_mut();
            }
            DeleteDC(self.mem_dc);
            self.mem_dc = null_mut();
        }
    }
}

impl Drop for CachedSurface {
    fn drop(&mut self) {
        unsafe { self.destroy_inner() };
    }
}

// SAFETY: CachedSurface is only ever created, accessed, and destroyed on the Win32 UI thread.
unsafe impl Send for CachedSurface {}

struct ClockState {
    style: ClockStyle,
    snapshot: CachedSnapshot,
    alert_phase: bool,
    flash_until: Option<Instant>,
    visible: bool,
    hover_button: Option<PomoButton>,
    pressed_button: Option<PomoButton>,
    tracking_mouse: bool,
    surface: Option<CachedSurface>,
}

struct WindowEntry {
    hwnd: isize,
    pinned_atomic: Arc<AtomicBool>,
    in_style_update: Arc<AtomicBool>,
    state: Arc<Mutex<ClockState>>,
    callbacks: NativeClockCallbacks,
}

#[derive(Clone)]
pub struct NativeClockCallbacks {
    pub on_menu_action: Arc<dyn Fn(ClockMenuAction) + Send + Sync>,
    pub on_pomo_toggle: Arc<dyn Fn() + Send + Sync>,
    pub on_pomo_reset: Arc<dyn Fn() + Send + Sync>,
    pub on_pomo_skip: Arc<dyn Fn() + Send + Sync>,
}

fn registry() -> &'static Mutex<HashMap<String, Arc<WindowEntry>>> {
    static REGISTRY: OnceLock<Mutex<HashMap<String, Arc<WindowEntry>>>> = OnceLock::new();
    REGISTRY.get_or_init(|| Mutex::new(HashMap::new()))
}

fn entries_by_hwnd() -> &'static Mutex<HashMap<isize, Arc<WindowEntry>>> {
    static BY_HWND: OnceLock<Mutex<HashMap<isize, Arc<WindowEntry>>>> = OnceLock::new();
    BY_HWND.get_or_init(|| Mutex::new(HashMap::new()))
}

pub fn ensure_gdiplus() {
    static INIT: OnceLock<()> = OnceLock::new();
    INIT.get_or_init(|| unsafe {
        let mut token = 0usize;
        let input = GdiplusStartupInput {
            GdiplusVersion: 1,
            DebugEventCallback: 0,
            SuppressBackgroundThread: 0,
            SuppressExternalCodecs: 0,
        };
        let _ = GdiplusStartup(&mut token, &input, null_mut());
    });
}

fn to_cached_snapshot(snap: &TimeSnapshot) -> CachedSnapshot {
    let now_unix = Local::now().timestamp();
    let active_timer = snap
        .timers
        .iter()
        .filter(|t| t.running)
        .filter_map(|t: &CountdownTimer| {
            let end = t.target_end_unix.unwrap_or(now_unix + i64::from(t.remaining_secs));
            Some((t.label.clone(), end))
        })
        .min_by_key(|(_, end)| *end);
    CachedSnapshot {
        alarms: snap
            .alarms
            .iter()
            .map(|a| AlarmLabel {
                id: a.id.clone(),
                label: a.label.clone(),
            })
            .collect(),
        next: snap.next.clone(),
        alarm_flash_enabled: snap.alarm_clock_flash_enabled,
        pomodoro: snap.pomodoro.clone(),
        pomo_captured_unix: now_unix,
        active_timer,
    }
}

pub fn attach(
    id: &str,
    hwnd_value: u64,
    style: &ClockStyle,
    snapshot: &TimeSnapshot,
    callbacks: NativeClockCallbacks,
) -> Result<(), String> {
    ensure_gdiplus();
    let hwnd = hwnd_value as HWND;
    let key = hwnd as isize;
    let existing_pinned = entries_by_hwnd()
        .lock()
        .ok()
        .and_then(|items| items.get(&key).map(|e| Arc::clone(&e.pinned_atomic)));
    let already_subclassed = existing_pinned.is_some();
    let pinned_atomic = match existing_pinned {
        Some(existing) => {
            existing.store(style.pinned, Ordering::SeqCst);
            existing
        }
        None => Arc::new(AtomicBool::new(style.pinned)),
    };
    let in_style_update = Arc::new(AtomicBool::new(false));
    let state = Arc::new(Mutex::new(ClockState {
        style: style.clone(),
        snapshot: to_cached_snapshot(snapshot),
        alert_phase: true,
        flash_until: None,
        visible: true,
        hover_button: None,
        pressed_button: None,
        tracking_mouse: false,
        surface: None,
    }));
    let entry = Arc::new(WindowEntry {
        hwnd: key,
        pinned_atomic: Arc::clone(&pinned_atomic),
        in_style_update: Arc::clone(&in_style_update),
        state,
        callbacks,
    });

    registry()
        .lock()
        .map_err(|_| "native clock registry is poisoned".to_string())?
        .insert(id.to_string(), Arc::clone(&entry));
    entries_by_hwnd()
        .lock()
        .map_err(|_| "native clock hwnd map is poisoned".to_string())?
        .insert(key, Arc::clone(&entry));

    if !already_subclassed {
        // Hold a strong ref in dwRefData for lock-free WM_NCHITTEST; released when subclass is removed.
        let pinned_ptr = Arc::into_raw(Arc::clone(&pinned_atomic)) as usize;
        let subclass: SUBCLASSPROC = Some(subclass_proc);
        unsafe {
            if SetWindowSubclass(hwnd, subclass, SUBCLASS_ID, pinned_ptr) == 0 {
                drop(Arc::from_raw(pinned_ptr as *const AtomicBool));
                detach(id);
                return Err("failed to install native clock subclass".into());
            }
        }
    }
    // IMPORTANT: `attach` runs inside `WindowEvent::NativeHandleAvailable` while the host's
    // dylib `Invocation::lock` is held on the UI thread. Never call `SetWindowPos` synchronously
    // here (which dispatches `WM_SIZE` -> Tauri `Resized` -> re-entrant `Invocation::lock` deadlock!).
    // Posting `WM_APP_SYNC` defers style/timer/paint to the very next message-loop tick after unlock.
    post_sync(hwnd, SYNC_STYLE | SYNC_TIMER | SYNC_PAINT);
    Ok(())
}

pub fn update_style(id: &str, style: &ClockStyle) {
    let Some(entry) = registry()
        .lock()
        .ok()
        .and_then(|items| items.get(id).cloned())
    else {
        return;
    };
    entry.pinned_atomic.store(style.pinned, Ordering::SeqCst);
    if let Ok(mut state) = entry.state.lock() {
        state.style = style.clone();
        if style.pinned {
            state.hover_button = None;
            state.pressed_button = None;
        }
    }
    let mut flags = SYNC_STYLE | SYNC_TIMER | SYNC_PAINT;
    if style.pinned {
        flags |= SYNC_CLOSE_MENU;
    }
    post_sync(entry.hwnd as HWND, flags);
}

pub fn set_pinned(id: &str, pinned: bool) {
    let Some(entry) = registry()
        .lock()
        .ok()
        .and_then(|items| items.get(id).cloned())
    else {
        return;
    };
    entry.pinned_atomic.store(pinned, Ordering::SeqCst);
    if let Ok(mut state) = entry.state.lock() {
        state.style.pinned = pinned;
        if pinned {
            state.hover_button = None;
            state.pressed_button = None;
        }
    }
    let mut flags = SYNC_STYLE | SYNC_PAINT;
    if pinned {
        flags |= SYNC_CLOSE_MENU;
    }
    post_sync(entry.hwnd as HWND, flags);
}

pub fn update_snapshot(id: &str, snapshot: &TimeSnapshot) {
    let Some(entry) = registry()
        .lock()
        .ok()
        .and_then(|items| items.get(id).cloned())
    else {
        return;
    };
    if let Ok(mut state) = entry.state.lock() {
        state.snapshot = to_cached_snapshot(snapshot);
    }
    post_sync(entry.hwnd as HWND, SYNC_TIMER | SYNC_PAINT);
}

pub fn alarm(id: &str) {
    let Some(entry) = registry()
        .lock()
        .ok()
        .and_then(|items| items.get(id).cloned())
    else {
        return;
    };
    if let Ok(mut state) = entry.state.lock() {
        state.flash_until = Some(Instant::now() + Duration::from_secs(6));
    }
    post_sync(entry.hwnd as HWND, SYNC_TIMER | SYNC_PAINT);
}

pub fn set_visible(id: &str, visible: bool) {
    let Some(entry) = registry()
        .lock()
        .ok()
        .and_then(|items| items.get(id).cloned())
    else {
        return;
    };
    if let Ok(mut state) = entry.state.lock() {
        state.visible = visible;
    }
    let flags = if visible {
        SYNC_STYLE | SYNC_TIMER | SYNC_PAINT
    } else {
        SYNC_CLOSE_MENU | SYNC_TIMER
    };
    post_sync(entry.hwnd as HWND, flags);
}

pub fn detach(id: &str) {
    clock_menu::close_menu();
    let entry = registry().lock().ok().and_then(|mut items| items.remove(id));
    let Some(entry) = entry else {
        return;
    };
    let hwnd = entry.hwnd as HWND;
    if let Ok(mut by_hwnd) = entries_by_hwnd().lock() {
        by_hwnd.remove(&entry.hwnd);
    }
    unsafe {
        let _ = PostMessageW(hwnd, WM_APP_DETACH, 0, 0);
    }
}

fn desired_ex_styles(current: isize, pinned: bool) -> isize {
    let required = (WS_EX_LAYERED | WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW) as isize;
    if pinned {
        current | required | WS_EX_TRANSPARENT as isize
    } else {
        (current | required) & !(WS_EX_TRANSPARENT as isize)
    }
}

fn needs_ex_style_fix(hwnd: HWND, entry: &WindowEntry) -> bool {
    if entry.in_style_update.load(Ordering::Relaxed) {
        return false;
    }
    let pinned = entry.pinned_atomic.load(Ordering::SeqCst);
    let current = unsafe { GetWindowLongPtrW(hwnd, GWL_EXSTYLE) };
    desired_ex_styles(current, pinned) != current
}

/// Bulletproof Win32 ex-style enforcement (always called on the UI thread via `WM_APP_SYNC`):
/// Always preserves `WS_EX_LAYERED | WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW`,
/// toggles `WS_EX_TRANSPARENT` cleanly, and notifies DWM via `SWP_FRAMECHANGED`
/// whenever styles actually change so click-through takes effect instantaneously.
fn enforce_ex_styles(hwnd: HWND, entry: &WindowEntry) {
    if entry.in_style_update.swap(true, Ordering::SeqCst) {
        return;
    }
    let pinned = entry.pinned_atomic.load(Ordering::SeqCst);
    unsafe {
        let current = GetWindowLongPtrW(hwnd, GWL_EXSTYLE);
        let desired = desired_ex_styles(current, pinned);
        if desired != current {
            SetWindowLongPtrW(hwnd, GWL_EXSTYLE, desired);
            let _ = SetWindowPos(
                hwnd,
                null_mut(),
                0,
                0,
                0,
                0,
                SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE | SWP_FRAMECHANGED,
            );
        }
    }
    entry.in_style_update.store(false, Ordering::SeqCst);
}

unsafe extern "system" fn subclass_proc(
    hwnd: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
    _subclass_id: usize,
    reference_data: usize,
) -> LRESULT {
    // Handle deferred UI-thread detach even after `entries_by_hwnd` has been cleared.
    if message == WM_APP_DETACH {
        clock_menu::close_menu();
        KillTimer(hwnd, CLOCK_TIMER_ID);
        let subclass: SUBCLASSPROC = Some(subclass_proc);
        if RemoveWindowSubclass(hwnd, subclass, SUBCLASS_ID) != 0 && reference_data != 0 {
            drop(Arc::from_raw(reference_data as *const AtomicBool));
        }
        return 0;
    }

    if message == WM_NCDESTROY {
        clock_menu::close_menu();
        KillTimer(hwnd, CLOCK_TIMER_ID);
        if let Ok(mut items) = entries_by_hwnd().lock() {
            items.remove(&(hwnd as isize));
        }
        if let Ok(mut items) = registry().lock() {
            items.retain(|_, e| e.hwnd != hwnd as isize);
        }
        let result = DefSubclassProc(hwnd, message, wparam, lparam);
        let subclass: SUBCLASSPROC = Some(subclass_proc);
        if RemoveWindowSubclass(hwnd, subclass, SUBCLASS_ID) != 0 && reference_data != 0 {
            drop(Arc::from_raw(reference_data as *const AtomicBool));
        }
        return result;
    }

    // Ultra-fast lock-free hit-test for pinned click-through (~2 ns, zero mutex contention).
    if message == WM_NCHITTEST && reference_data != 0 {
        let pinned = &*(reference_data as *const AtomicBool);
        if pinned.load(Ordering::Relaxed) {
            return HTTRANSPARENT as LRESULT;
        }
    }
    if message == WM_MOUSEACTIVATE && reference_data != 0 {
        let pinned = &*(reference_data as *const AtomicBool);
        return if pinned.load(Ordering::Relaxed) {
            MA_NOACTIVATEANDEAT as LRESULT
        } else {
            MA_NOACTIVATE as LRESULT
        };
    }

    let Some(entry) = entries_by_hwnd()
        .lock()
        .ok()
        .and_then(|items| items.get(&(hwnd as isize)).cloned())
    else {
        return DefSubclassProc(hwnd, message, wparam, lparam);
    };

    match message {
        WM_APP_SYNC => {
            if (wparam & SYNC_CLOSE_MENU) != 0 {
                clock_menu::close_menu();
            }
            if (wparam & SYNC_STYLE) != 0 {
                enforce_ex_styles(hwnd, &entry);
            }
            if (wparam & SYNC_TIMER) != 0 {
                refresh_timer(hwnd, &entry.state);
            }
            if (wparam & SYNC_PAINT) != 0 {
                invalidate(hwnd);
            }
            0
        }
        WM_ERASEBKGND => 1,
        WM_PAINT => {
            paint(hwnd, &entry.state);
            0
        }
        WM_TIMER if wparam == CLOCK_TIMER_ID => {
            on_timer_tick(hwnd, &entry.state);
            0
        }
        WM_STYLECHANGED => {
            let result = DefSubclassProc(hwnd, message, wparam, lparam);
            if needs_ex_style_fix(hwnd, &entry) {
                post_sync(hwnd, SYNC_STYLE);
            }
            result
        }
        WM_SIZE => {
            let result = DefSubclassProc(hwnd, message, wparam, lparam);
            let mut flags = SYNC_PAINT;
            if needs_ex_style_fix(hwnd, &entry) {
                flags |= SYNC_STYLE;
            }
            post_sync(hwnd, flags);
            result
        }
        WM_SHOWWINDOW => {
            let result = DefSubclassProc(hwnd, message, wparam, lparam);
            if let Ok(mut state) = entry.state.lock() {
                state.visible = wparam != 0;
            }
            if wparam != 0 {
                post_sync(hwnd, SYNC_STYLE | SYNC_TIMER | SYNC_PAINT);
            } else {
                post_sync(hwnd, SYNC_CLOSE_MENU | SYNC_TIMER);
            }
            result
        }
        WM_SETCURSOR => {
            if entry.pinned_atomic.load(Ordering::Relaxed) {
                return DefSubclassProc(hwnd, message, wparam, lparam);
            }
            let over_btn = entry
                .state
                .lock()
                .ok()
                .is_some_and(|s| s.hover_button.is_some());
            SetCursor(LoadCursorW(
                null_mut(),
                if over_btn { IDC_HAND } else { IDC_ARROW },
            ));
            1
        }
        WM_MOUSEMOVE => {
            if entry.pinned_atomic.load(Ordering::Relaxed) {
                return 0;
            }
            let (x, y) = point_from_lparam(lparam);
            let (w, h) = client_size(hwnd);
            let dpi_scale = window_scale(hwnd);
            let mut need_repaint = false;
            if let Ok(mut state) = entry.state.lock() {
                if !state.tracking_mouse {
                    let mut tme = TRACKMOUSEEVENT {
                        cbSize: size_of::<TRACKMOUSEEVENT>() as u32,
                        dwFlags: TME_LEAVE,
                        hwndTrack: hwnd,
                        dwHoverTime: 0,
                    };
                    TrackMouseEvent(&mut tme);
                    state.tracking_mouse = true;
                }
                let hit = if state.style.skin == "pomodoro" {
                    pomo_button_at(x, y, w, h, state.style.scale, dpi_scale)
                } else {
                    None
                };
                if state.hover_button != hit {
                    state.hover_button = hit;
                    need_repaint = true;
                }
            }
            if need_repaint {
                invalidate(hwnd);
            }
            0
        }
        WM_MOUSELEAVE => {
            let mut need_repaint = false;
            if let Ok(mut state) = entry.state.lock() {
                state.tracking_mouse = false;
                if state.hover_button.is_some() || state.pressed_button.is_some() {
                    state.hover_button = None;
                    state.pressed_button = None;
                    need_repaint = true;
                }
            }
            if need_repaint {
                invalidate(hwnd);
            }
            0
        }
        WM_LBUTTONDOWN => {
            if entry.pinned_atomic.load(Ordering::Relaxed) {
                return 0;
            }
            clock_menu::close_menu();
            let (x, y) = point_from_lparam(lparam);
            let (w, h) = client_size(hwnd);
            let dpi_scale = window_scale(hwnd);
            let mut should_drag = false;
            let mut need_repaint = false;
            if let Ok(mut state) = entry.state.lock() {
                let hit = if state.style.skin == "pomodoro" {
                    pomo_button_at(x, y, w, h, state.style.scale, dpi_scale)
                } else {
                    None
                };
                if hit.is_some() {
                    state.pressed_button = hit;
                    need_repaint = true;
                } else {
                    should_drag = true;
                }
            }
            if need_repaint {
                invalidate(hwnd);
            }
            if should_drag {
                ReleaseCapture();
                SendMessageW(hwnd, WM_NCLBUTTONDOWN, HTCAPTION as WPARAM, 0);
                return 0;
            }
            0
        }
        WM_LBUTTONUP => {
            if entry.pinned_atomic.load(Ordering::Relaxed) {
                return 0;
            }
            let (x, y) = point_from_lparam(lparam);
            let (w, h) = client_size(hwnd);
            let dpi_scale = window_scale(hwnd);
            let clicked = if let Ok(mut state) = entry.state.lock() {
                let pressed = state.pressed_button.take();
                let hit = if state.style.skin == "pomodoro" {
                    pomo_button_at(x, y, w, h, state.style.scale, dpi_scale)
                } else {
                    None
                };
                if pressed.is_some() && pressed == hit {
                    hit
                } else {
                    None
                }
            } else {
                None
            };
            invalidate(hwnd);
            if let Some(btn) = clicked {
                match btn {
                    PomoButton::Toggle => (entry.callbacks.on_pomo_toggle)(),
                    PomoButton::Reset => (entry.callbacks.on_pomo_reset)(),
                    PomoButton::Skip => (entry.callbacks.on_pomo_skip)(),
                }
                return 0;
            }
            0
        }
        WM_RBUTTONDOWN => {
            if !entry.pinned_atomic.load(Ordering::Relaxed) {
                clock_menu::close_menu();
            }
            0
        }
        WM_RBUTTONUP => {
            if entry.pinned_atomic.load(Ordering::Relaxed) {
                return 0;
            }
            let menu_args = entry.state.lock().ok().map(|state| {
                let dark = resolve_is_dark(&state.style);
                (state.style.clone(), state.snapshot.pomodoro.running, dark)
            });
            if let Some((style, pomo_running, dark)) = menu_args {
                clock_menu::show_menu(
                    hwnd,
                    &style,
                    pomo_running,
                    dark,
                    Arc::clone(&entry.callbacks.on_menu_action),
                );
            }
            0
        }
        _ => DefSubclassProc(hwnd, message, wparam, lparam),
    }
}

fn on_timer_tick(hwnd: HWND, state: &Arc<Mutex<ClockState>>) {
    let visible = state.lock().map(|s| s.visible).unwrap_or(false);
    if !visible {
        unsafe { KillTimer(hwnd, CLOCK_TIMER_ID) };
        return;
    }
    if let Ok(mut guard) = state.lock() {
        let now = Local::now().timestamp();
        let final_minute = guard.snapshot.alarm_flash_enabled
            && guard
                .snapshot
                .next
                .as_ref()
                .is_some_and(|next| (0..=60).contains(&(next.at_secs - now)));
        if final_minute {
            guard.alert_phase = !guard.alert_phase;
        } else {
            guard.alert_phase = true;
        }
        if guard
            .flash_until
            .is_some_and(|until| until <= Instant::now())
        {
            guard.flash_until = None;
        }
    }
    refresh_timer(hwnd, state);
    invalidate(hwnd);
}

fn client_size(hwnd: HWND) -> (i32, i32) {
    let mut rect: RECT = unsafe { zeroed() };
    unsafe { GetClientRect(hwnd, &mut rect) };
    (rect.right - rect.left, rect.bottom - rect.top)
}

fn invalidate(hwnd: HWND) {
    unsafe {
        let _ = InvalidateRect(hwnd, null(), 0);
    }
}

fn refresh_timer(hwnd: HWND, state: &Arc<Mutex<ClockState>>) {
    let interval = state
        .lock()
        .ok()
        .and_then(|guard| next_timer_delay_ms(&guard));
    unsafe {
        if let Some(ms) = interval {
            let _ = SetTimer(hwnd, CLOCK_TIMER_ID, ms, None);
        } else {
            KillTimer(hwnd, CLOCK_TIMER_ID);
        }
    }
}

fn next_timer_delay_ms(state: &ClockState) -> Option<u32> {
    if !state.visible {
        return None;
    }
    let now = Local::now();
    let now_ts = now.timestamp();
    let millis = u64::from(now.timestamp_subsec_millis());
    let mut delays = Vec::with_capacity(4);

    let skin = state.style.skin.as_str();
    let urgent_alarm = state
        .snapshot
        .next
        .as_ref()
        .is_some_and(|next| (0..=ALARM_WARNING_SECS).contains(&(next.at_secs - now_ts)));
    let has_active_timer = state.snapshot.active_timer.is_some();
    let second_based = (skin == "mini" || skin == "card") && state.style.mini_time_format == "hms";

    if (skin == "pomodoro" && state.snapshot.pomodoro.running)
        || second_based
        || urgent_alarm
        || (skin == "card" && has_active_timer)
    {
        delays.push((1000 - millis).max(20));
    } else if skin == "mini" || skin == "card" {
        let elapsed_ms = u64::from(now.second()) * 1000 + millis;
        delays.push((60_000 - elapsed_ms).max(50));
    }

    if let Some(next) = &state.snapshot.next {
        let secs_to_warning = next.at_secs - ALARM_WARNING_SECS - now_ts;
        if secs_to_warning > 0 {
            let delay = (secs_to_warning as u64).saturating_mul(1000);
            if delay > millis {
                delays.push(delay - millis);
            }
        }
    }

    if let Some(until) = state.flash_until {
        let rem = until.saturating_duration_since(Instant::now());
        if !rem.is_zero() {
            delays.push(rem.as_millis().max(20) as u64);
        }
    }

    delays
        .into_iter()
        .min()
        .map(|d| d.clamp(20, u64::from(u32::MAX)) as u32)
}

fn point_from_lparam(lparam: LPARAM) -> (i32, i32) {
    let value = lparam as u64;
    (
        (value as u16 as i16) as i32,
        ((value >> 16) as u16 as i16) as i32,
    )
}

fn window_scale(hwnd: HWND) -> f64 {
    let dpi = unsafe { GetDpiForWindow(hwnd) };
    if dpi == 0 {
        1.0
    } else {
        f64::from(dpi) / 96.0
    }
}

fn resolve_is_dark(style: &ClockStyle) -> bool {
    match style.theme_mode.as_str() {
        "dark" => true,
        "light" => false,
        _ => sync_windows_theme_is_dark(),
    }
}

fn argb(a: u8, r: u8, g: u8, b: u8) -> u32 {
    (u32::from(a) << 24) | (u32::from(r) << 16) | (u32::from(g) << 8) | u32::from(b)
}

fn parse_rgb(value: &str, dark: bool) -> (u8, u8, u8) {
    let hex = value.strip_prefix('#').unwrap_or(value);
    if hex.len() == 6 {
        if let Ok(rgb) = u32::from_str_radix(hex, 16) {
            return ((rgb >> 16) as u8, (rgb >> 8) as u8, rgb as u8);
        }
    }
    // Theme-aware default when color == "accent"
    if dark {
        (244, 246, 250)
    } else {
        (24, 28, 36)
    }
}

fn alarm_flash_rgb(base: (u8, u8, u8)) -> (u8, u8, u8) {
    let (r, g, b) = (u16::from(base.0), u16::from(base.1), u16::from(base.2));
    if r * 5 > g * 6 && r * 5 > b * 6 {
        (59, 130, 246)
    } else {
        (239, 68, 68)
    }
}

fn scale_alpha(alpha_0_1: f64, base_alpha: u8) -> u8 {
    ((f64::from(base_alpha) * alpha_0_1.clamp(0.0, 1.0)).round()).clamp(0.0, 255.0) as u8
}

unsafe fn paint(hwnd: HWND, state_arc: &Arc<Mutex<ClockState>>) {
    let mut ps = zeroed();
    let paint_dc = BeginPaint(hwnd, &mut ps);
    if paint_dc.is_null() {
        return;
    }

    let mut win_rect: RECT = zeroed();
    if GetWindowRect(hwnd, &mut win_rect) != 0 {
        let width = win_rect.right - win_rect.left;
        let height = win_rect.bottom - win_rect.top;
        if width > 0 && height > 0 {
            let screen_dc = GetDC(null_mut());
            if !screen_dc.is_null() {
                if let Ok(mut state) = state_arc.lock() {
                    let dpi_scale = window_scale(hwnd) as f32;
                    let style = state.style.clone();
                    let snap = state.snapshot.clone();
                    let alert_phase = state.alert_phase;
                    let flashing = state.flash_until.is_some();
                    let hover_btn = state.hover_button;
                    let pressed_btn = state.pressed_button;

                    if let Some(surface) =
                        CachedSurface::ensure(&mut state.surface, screen_dc, width, height)
                    {
                        render_gdip(
                            surface.pixels,
                            width,
                            height,
                            dpi_scale,
                            &style,
                            &snap,
                            alert_phase,
                            flashing,
                            hover_btn,
                            pressed_btn,
                        );

                        let dst = POINT {
                            x: win_rect.left,
                            y: win_rect.top,
                        };
                        let sz = SIZE {
                            cx: width,
                            cy: height,
                        };
                        let src = POINT { x: 0, y: 0 };
                        let blend = BLENDFUNCTION {
                            BlendOp: AC_SRC_OVER as u8,
                            BlendFlags: 0,
                            SourceConstantAlpha: 255,
                            AlphaFormat: AC_SRC_ALPHA as u8,
                        };
                        let _ = UpdateLayeredWindow(
                            hwnd,
                            screen_dc,
                            &dst,
                            &sz,
                            surface.mem_dc,
                            &src,
                            0,
                            &blend,
                            ULW_ALPHA,
                        );
                    }
                }
                let _ = ReleaseDC(null_mut(), screen_dc);
            }
        }
    }

    EndPaint(hwnd, &ps);
}

#[allow(clippy::too_many_arguments)]
unsafe fn render_gdip(
    pixels: *mut u8,
    width: i32,
    height: i32,
    dpi_scale: f32,
    style: &ClockStyle,
    snap: &CachedSnapshot,
    alert_phase: bool,
    flashing: bool,
    hover_btn: Option<PomoButton>,
    pressed_btn: Option<PomoButton>,
) {
    let mut gp_bitmap: *mut GpBitmap = null_mut();
    if GdipCreateBitmapFromScan0(
        width,
        height,
        width * 4,
        PIXEL_FORMAT_32BPP_PARGB,
        pixels,
        &mut gp_bitmap,
    ) != 0
        || gp_bitmap.is_null()
    {
        return;
    }

    let mut g: *mut GpGraphics = null_mut();
    if GdipGetImageGraphicsContext(gp_bitmap as *mut GpImage, &mut g) == 0 && !g.is_null() {
        GdipSetSmoothingMode(g, SmoothingModeAntiAlias8x8);
        GdipSetPixelOffsetMode(g, PixelOffsetModeHalf);
        GdipSetTextRenderingHint(g, TextRenderingHintAntiAliasGridFit);

        // Clear canvas:
        // - Pinned mini clock: strict alpha=0 (OS-level zero-interference click-through).
        // - Unpinned mini clock: alpha=2 (0.8% invisible hit layer so whole box drags easily).
        // - Card/Pomodoro: alpha=0 outside the rounded card.
        let clear_color = if style.skin == "mini" && !style.pinned {
            argb(2, 0, 0, 0)
        } else {
            0
        };
        GdipGraphicsClear(g, clear_color);

        let dark = resolve_is_dark(style);
        let content_op = style.content_opacity.clamp(0.1, 1.0);
        let bg_op = style.background_opacity.clamp(0.0, 1.0);
        let text_scale = style.scale.clamp(0.4, 2.0) as f32 * dpi_scale;
        let digit_rgb = parse_rgb(&style.color, dark);
        let accent_rgb = if style.color == "accent" {
            (59u8, 130u8, 246u8)
        } else {
            digit_rgb
        };
        let fg_rgb = if dark { (236, 240, 246) } else { (24, 28, 36) };
        let muted_rgb = if dark { (154, 162, 178) } else { (104, 114, 130) };
        let card_bg_rgb = if dark { (18, 20, 26) } else { (248, 250, 253) };
        let border_rgb = if flashing {
            (239, 68, 68)
        } else if dark {
            (62, 68, 82)
        } else {
            (204, 212, 224)
        };

        let now = Local::now();
        let now_ts = now.timestamp();
        let alarm_rem = snap.next.as_ref().map(|n| n.at_secs - now_ts);
        let alarm_soon = alarm_rem.is_some_and(|s| (0..=ALARM_WARNING_SECS).contains(&s));
        let final_minute =
            snap.alarm_flash_enabled && alarm_rem.is_some_and(|s| (0..=60).contains(&s));
        let live_digit_rgb = if final_minute && !alert_phase {
            alarm_flash_rgb(digit_rgb)
        } else {
            digit_rgb
        };

        let wf = width as f32;
        let hf = height as f32;
        let bold = style.font_weight >= 600;

        match style.skin.as_str() {
            "card" => {
                // Rounded card surface
                let pad = 1.5 * dpi_scale;
                let radius = 14.0 * dpi_scale;
                let bg_alpha = scale_alpha(bg_op, 245);
                let border_alpha = if flashing {
                    245
                } else {
                    scale_alpha(bg_op.max(0.25), 210)
                };
                draw_round_rect_gdip(
                    g,
                    pad,
                    pad,
                    wf - pad * 2.0,
                    hf - pad * 2.0,
                    radius,
                    Some(argb(bg_alpha, card_bg_rgb.0, card_bg_rgb.1, card_bg_rgb.2)),
                    Some((
                        argb(border_alpha, border_rgb.0, border_rgb.1, border_rgb.2),
                        (1.25 * dpi_scale).max(1.0),
                    )),
                );

                let time_str = if style.mini_time_format == "hms" {
                    format!("{:02}:{:02}:{:02}", now.hour(), now.minute(), now.second())
                } else {
                    format!("{:02}:{:02}", now.hour(), now.minute())
                };
                let date_str = format!(
                    "{}月{}日 · {}",
                    now.month(),
                    now.day(),
                    chinese_weekday(now.weekday().num_days_from_sunday() as u8)
                );

                // Determine sub-pill text: imminent alarm > active countdown timer > date
                let sub_info = if let Some(rem) = alarm_rem.filter(|s| (0..=ALARM_WARNING_SECS).contains(s)) {
                    let lbl = snap
                        .next
                        .as_ref()
                        .and_then(|n| snap.alarms.iter().find(|a| a.id == n.alarm_id))
                        .map(|a| a.label.as_str())
                        .unwrap_or("闹钟");
                    (
                        format!("{lbl} {:02}:{:02}", rem / 60, rem % 60),
                        (245u8, 158u8, 11u8),
                        true,
                    )
                } else if let Some((ref label, end_unix)) = snap.active_timer {
                    let rem = (end_unix - now_ts).max(0);
                    (
                        format!("{label} {:02}:{:02}", rem / 60, rem % 60),
                        accent_rgb,
                        true,
                    )
                } else {
                    (date_str, muted_rgb, false)
                };

                let time_h = (50.0 * text_scale).min(hf * 0.56);
                let sub_h = (22.0 * text_scale).max(16.0 * dpi_scale);
                let gap = 4.0 * dpi_scale;
                let total_h = time_h + gap + sub_h;
                let top = ((hf - total_h) * 0.5).max(4.0 * dpi_scale);

                draw_gdip_text(
                    g,
                    &time_str,
                    0.0,
                    top,
                    wf,
                    time_h,
                    40.0 * text_scale,
                    bold,
                    argb(
                        scale_alpha(content_op, 255),
                        live_digit_rgb.0,
                        live_digit_rgb.1,
                        live_digit_rgb.2,
                    ),
                    false,
                );
                if sub_info.2 {
                    let pill_w = (wf * 0.78).min(wf - 18.0 * dpi_scale);
                    let pill_x = (wf - pill_w) * 0.5;
                    draw_round_rect_gdip(
                        g,
                        pill_x,
                        top + time_h + gap,
                        pill_w,
                        sub_h,
                        sub_h * 0.5,
                        Some(argb(
                            scale_alpha(content_op, 38),
                            sub_info.1 .0,
                            sub_info.1 .1,
                            sub_info.1 .2,
                        )),
                        None,
                    );
                }
                draw_gdip_text(
                    g,
                    &sub_info.0,
                    8.0 * dpi_scale,
                    top + time_h + gap,
                    wf - 16.0 * dpi_scale,
                    sub_h,
                    (12.5 * text_scale).max(10.5 * dpi_scale),
                    sub_info.2,
                    argb(
                        scale_alpha(content_op, 235),
                        sub_info.1 .0,
                        sub_info.1 .1,
                        sub_info.1 .2,
                    ),
                    false,
                );
            }
            "pomodoro" => {
                let pad = 1.5 * dpi_scale;
                let radius = 15.0 * dpi_scale;
                let bg_alpha = scale_alpha(bg_op, 245);
                let border_alpha = if flashing {
                    245
                } else {
                    scale_alpha(bg_op.max(0.25), 210)
                };
                draw_round_rect_gdip(
                    g,
                    pad,
                    pad,
                    wf - pad * 2.0,
                    hf - pad * 2.0,
                    radius,
                    Some(argb(bg_alpha, card_bg_rgb.0, card_bg_rgb.1, card_bg_rgb.2)),
                    Some((
                        argb(border_alpha, border_rgb.0, border_rgb.1, border_rgb.2),
                        (1.25 * dpi_scale).max(1.0),
                    )),
                );

                // Live remaining seconds interpolated smoothly from snapshot capture time
                let elapsed = if snap.pomodoro.running {
                    (now_ts - snap.pomo_captured_unix).max(0) as u32
                } else {
                    0
                };
                let remaining = snap.pomodoro.remaining_secs.saturating_sub(elapsed);
                let total = snap.pomodoro.total_secs.max(1);
                let progress = 1.0 - (remaining as f32 / total as f32);
                let is_work = snap.pomodoro.phase == "work";
                let phase_accent = if is_work { accent_rgb } else { (16, 185, 129) };

                if let Some(rem) = alarm_rem.filter(|s| (0..=ALARM_WARNING_SECS).contains(s)) {
                    let countdown = format!("{:02}:{:02}", rem / 60, rem % 60);
                    let lbl = snap
                        .next
                        .as_ref()
                        .and_then(|n| snap.alarms.iter().find(|a| a.id == n.alarm_id))
                        .map(|a| a.label.as_str())
                        .unwrap_or("闹钟");
                    let t_h = 56.0 * text_scale;
                    let l_h = 22.0 * dpi_scale;
                    let top = ((hf - t_h - l_h - 4.0 * dpi_scale) * 0.5).max(4.0);
                    draw_gdip_text(
                        g,
                        &countdown,
                        0.0,
                        top,
                        wf,
                        t_h,
                        48.0 * text_scale,
                        bold,
                        argb(scale_alpha(content_op, 255), live_digit_rgb.0, live_digit_rgb.1, live_digit_rgb.2),
                        false,
                    );
                    draw_gdip_text(
                        g,
                        &format!("{lbl} 即将响起"),
                        8.0 * dpi_scale,
                        top + t_h + 4.0 * dpi_scale,
                        wf - 16.0 * dpi_scale,
                        l_h,
                        13.0 * dpi_scale,
                        false,
                        argb(scale_alpha(content_op, 230), 245, 158, 11),
                        false,
                    );
                } else {
                    let layout = pomo_layout(width, height, style.scale, f64::from(dpi_scale));
                    let phase_text = format!(
                        "{} · 今日 {} 轮",
                        if is_work { "专注中" } else { "休息中" },
                        snap.pomodoro.rounds_today
                    );
                    draw_gdip_text(
                        g,
                        &phase_text,
                        0.0,
                        layout.phase.top as f32,
                        wf,
                        (layout.phase.bottom - layout.phase.top) as f32,
                        11.5 * dpi_scale,
                        false,
                        argb(scale_alpha(content_op, 215), muted_rgb.0, muted_rgb.1, muted_rgb.2),
                        false,
                    );

                    draw_gdip_text(
                        g,
                        &format!("{:02}:{:02}", remaining / 60, remaining % 60),
                        0.0,
                        layout.time.top as f32,
                        wf,
                        (layout.time.bottom - layout.time.top) as f32,
                        42.0 * text_scale,
                        bold,
                        argb(scale_alpha(content_op, 255), live_digit_rgb.0, live_digit_rgb.1, live_digit_rgb.2),
                        false,
                    );

                    // Anti-aliased progress bar
                    let bx = layout.bar.left as f32;
                    let by = layout.bar.top as f32;
                    let bw = (layout.bar.right - layout.bar.left).max(1) as f32;
                    let bh = (layout.bar.bottom - layout.bar.top).max(2) as f32;
                    let track_rgb = if dark { (52, 56, 68) } else { (216, 222, 232) };
                    draw_round_rect_gdip(
                        g,
                        bx,
                        by,
                        bw,
                        bh,
                        bh * 0.5,
                        Some(argb(scale_alpha(content_op, 200), track_rgb.0, track_rgb.1, track_rgb.2)),
                        None,
                    );
                    let fill_w = (bw * progress.clamp(0.0, 1.0)).max(if progress > 0.01 { bh } else { 0.0 });
                    if fill_w > 0.5 {
                        draw_round_rect_gdip(
                            g,
                            bx,
                            by,
                            fill_w.min(bw),
                            bh,
                            bh * 0.5,
                            Some(argb(
                                scale_alpha(content_op, 245),
                                phase_accent.0,
                                phase_accent.1,
                                phase_accent.2,
                            )),
                            None,
                        );
                    }

                    // Interactive controls (hidden visually dimmed only when pinned)
                    let btn_alpha = if style.pinned {
                        scale_alpha(content_op * 0.55, 255)
                    } else {
                        scale_alpha(content_op, 255)
                    };
                    let buttons: [(PomoButton, RECT, &str, bool); 3] = [
                        (
                            PomoButton::Toggle,
                            layout.start_button,
                            if snap.pomodoro.running { "暂停" } else { "开始" },
                            true,
                        ),
                        (PomoButton::Reset, layout.reset_button, "重置", false),
                        (PomoButton::Skip, layout.skip_button, "跳过", false),
                    ];
                    for (kind, r, lbl, primary) in buttons {
                        let hovered = !style.pinned && hover_btn == Some(kind);
                        let pressed = !style.pinned && pressed_btn == Some(kind);
                        let rx = r.left as f32;
                        let ry = r.top as f32;
                        let rw = (r.right - r.left) as f32;
                        let rh = (r.bottom - r.top) as f32;
                        let (fill, stroke, text_col) = if primary {
                            let a = if pressed {
                                scale_alpha(content_op, 220)
                            } else if hovered {
                                scale_alpha(content_op, 255)
                            } else {
                                scale_alpha(content_op, 230)
                            };
                            (
                                Some(argb(a, phase_accent.0, phase_accent.1, phase_accent.2)),
                                None,
                                argb(btn_alpha, 255, 255, 255),
                            )
                        } else {
                            let bg_a = if pressed {
                                scale_alpha(content_op, 65)
                            } else if hovered {
                                scale_alpha(content_op, 42)
                            } else {
                                scale_alpha(content_op, 18)
                            };
                            let fill_rgb = if dark { (255, 255, 255) } else { (15, 23, 42) };
                            (
                                Some(argb(bg_a, fill_rgb.0, fill_rgb.1, fill_rgb.2)),
                                Some((
                                    argb(scale_alpha(content_op, 110), border_rgb.0, border_rgb.1, border_rgb.2),
                                    1.0,
                                )),
                                argb(btn_alpha, fg_rgb.0, fg_rgb.1, fg_rgb.2),
                            )
                        };
                        draw_round_rect_gdip(g, rx, ry, rw, rh, 6.5 * dpi_scale, fill, stroke);
                        draw_gdip_text(
                            g,
                            lbl,
                            rx,
                            ry,
                            rw,
                            rh,
                            11.5 * dpi_scale,
                            primary,
                            text_col,
                            false,
                        );
                    }
                }
            }
            _ => {
                // "mini" skin: crisp shadow-backed typography, zero background card
                let alarm_status = if alarm_soon {
                    alarm_rem.map(|rem| format!("{:02}:{:02}", rem / 60, rem % 60))
                } else {
                    None
                };
                let digit_argb = argb(
                    scale_alpha(content_op, 255),
                    live_digit_rgb.0,
                    live_digit_rgb.1,
                    live_digit_rgb.2,
                );
                if style.mini_layout == "vertical" {
                    let h_str = format!("{:02}", now.hour());
                    let m_str = format!("{:02}", now.minute());
                    let s_str = format!("{:02}", now.second());
                    let mut parts: Vec<&str> = vec![h_str.as_str(), m_str.as_str()];
                    if style.mini_time_format == "hms" {
                        parts.push(s_str.as_str());
                    }
                    let line_h = 44.0 * text_scale;
                    let sep_h = (13.0 * text_scale).max(8.0);
                    let total_h = line_h * parts.len() as f32
                        + sep_h * parts.len().saturating_sub(1) as f32;
                    let status_h = if alarm_status.is_some() {
                        (18.0 * text_scale).max(12.0)
                    } else {
                        0.0
                    };
                    let mut top = ((hf - total_h - status_h) * 0.5).max(0.0);
                    for (idx, part) in parts.iter().enumerate() {
                        draw_gdip_text(
                            g,
                            part,
                            0.0,
                            top,
                            wf,
                            line_h,
                            38.0 * text_scale,
                            bold,
                            digit_argb,
                            true,
                        );
                        top += line_h;
                        if idx + 1 < parts.len() {
                            draw_gdip_text(
                                g,
                                ":",
                                0.0,
                                top - 2.0 * dpi_scale,
                                wf,
                                sep_h,
                                18.0 * text_scale,
                                bold,
                                argb(
                                    scale_alpha(content_op, 180),
                                    live_digit_rgb.0,
                                    live_digit_rgb.1,
                                    live_digit_rgb.2,
                                ),
                                true,
                            );
                            top += sep_h;
                        }
                    }
                    if let Some(status) = alarm_status.as_deref() {
                        draw_gdip_text(
                            g,
                            status,
                            0.0,
                            top + 2.0 * dpi_scale,
                            wf,
                            status_h,
                            14.0 * text_scale,
                            true,
                            argb(scale_alpha(content_op, 255), 255, 191, 105),
                            true,
                        );
                    }
                } else {
                    let time_str = if style.mini_time_format == "hms" {
                        format!("{:02}:{:02}:{:02}", now.hour(), now.minute(), now.second())
                    } else {
                        format!("{:02}:{:02}", now.hour(), now.minute())
                    };
                    if let Some(status) = alarm_status.as_deref() {
                        let time_h = 50.0 * text_scale;
                        let status_h = (18.0 * text_scale).max(12.0);
                        let top = ((hf - time_h - status_h) * 0.5).max(0.0);
                        draw_gdip_text(
                            g,
                            &time_str,
                            0.0,
                            top,
                            wf,
                            time_h,
                            45.0 * text_scale,
                            bold,
                            digit_argb,
                            true,
                        );
                        draw_gdip_text(
                            g,
                            status,
                            0.0,
                            top + time_h,
                            wf,
                            status_h,
                            15.0 * text_scale,
                            true,
                            argb(scale_alpha(content_op, 255), 255, 191, 105),
                            true,
                        );
                    } else {
                        draw_gdip_text(
                            g,
                            &time_str,
                            0.0,
                            0.0,
                            wf,
                            hf,
                            46.0 * text_scale,
                            bold,
                            digit_argb,
                            true,
                        );
                    }
                }
            }
        }

        GdipDeleteGraphics(g);
    }
    GdipDisposeImage(gp_bitmap as *mut GpImage);
}

unsafe fn draw_round_rect_gdip(
    g: *mut GpGraphics,
    x: f32,
    y: f32,
    w: f32,
    h: f32,
    r: f32,
    fill_argb: Option<u32>,
    stroke_argb: Option<(u32, f32)>,
) {
    let mut path: *mut GpPath = null_mut();
    if GdipCreatePath(FillModeAlternate, &mut path) != 0 || path.is_null() {
        return;
    }
    let rad = r.min(w * 0.5).min(h * 0.5).max(0.5);
    let d = rad * 2.0;
    GdipAddPathArc(path, x, y, d, d, 180.0, 90.0);
    GdipAddPathArc(path, x + w - d, y, d, d, 270.0, 90.0);
    GdipAddPathArc(path, x + w - d, y + h - d, d, d, 0.0, 90.0);
    GdipAddPathArc(path, x, y + h - d, d, d, 90.0, 90.0);
    GdipClosePathFigure(path);

    if let Some(color) = fill_argb {
        let mut brush: *mut GpSolidFill = null_mut();
        if GdipCreateSolidFill(color, &mut brush) == 0 && !brush.is_null() {
            GdipFillPath(g, brush as *mut GpBrush, path);
            GdipDeleteBrush(brush as *mut GpBrush);
        }
    }
    if let Some((color, width)) = stroke_argb {
        let mut pen: *mut GpPen = null_mut();
        if GdipCreatePen1(color, width, UnitPixel, &mut pen) == 0 && !pen.is_null() {
            GdipDrawPath(g, pen, path);
            GdipDeletePen(pen);
        }
    }
    GdipDeletePath(path);
}

#[allow(clippy::too_many_arguments)]
unsafe fn draw_gdip_text(
    g: *mut GpGraphics,
    text: &str,
    x: f32,
    y: f32,
    w: f32,
    h: f32,
    em_size: f32,
    bold: bool,
    color_argb: u32,
    with_shadow: bool,
) {
    let mut family: *mut GpFontFamily = null_mut();
    for face in [
        "Segoe UI Variable Display\0",
        "Segoe UI\0",
        "Microsoft YaHei UI\0",
    ] {
        let wide_face: Vec<u16> = face.encode_utf16().collect();
        if GdipCreateFontFamilyFromName(wide_face.as_ptr(), null_mut(), &mut family) == 0
            && !family.is_null()
        {
            break;
        }
    }
    if family.is_null() {
        return;
    }

    let style = if bold { FontStyleBold } else { FontStyleRegular };
    let mut font: *mut GpFont = null_mut();
    if GdipCreateFont(family, em_size.max(9.0), style, UnitPixel, &mut font) != 0 || font.is_null()
    {
        GdipDeleteFontFamily(family);
        return;
    }

    let mut format: *mut GpStringFormat = null_mut();
    if GdipCreateStringFormat(0, 0, &mut format) == 0 && !format.is_null() {
        GdipSetStringFormatAlign(format, StringAlignmentCenter);
        GdipSetStringFormatLineAlign(format, StringAlignmentCenter);
        GdipSetStringFormatTrimming(format, StringTrimmingEllipsisCharacter);
        GdipSetStringFormatFlags(format, StringFormatFlagsNoWrap);

        let wtext: Vec<u16> = text.encode_utf16().collect();

        if with_shadow {
            let alpha = ((color_argb >> 24) & 0xFF) as f32 / 255.0;
            let shadow_a = (135.0 * alpha).round().clamp(0.0, 255.0) as u8;
            let mut shadow_brush: *mut GpSolidFill = null_mut();
            if GdipCreateSolidFill(argb(shadow_a, 0, 0, 0), &mut shadow_brush) == 0
                && !shadow_brush.is_null()
            {
                let off = (em_size * 0.04).clamp(1.0, 2.5);
                let shadow_rect = RectF {
                    X: x,
                    Y: y + off,
                    Width: w,
                    Height: h,
                };
                GdipDrawString(
                    g,
                    wtext.as_ptr(),
                    wtext.len() as i32,
                    font,
                    &shadow_rect,
                    format,
                    shadow_brush as *mut GpBrush,
                );
                GdipDeleteBrush(shadow_brush as *mut GpBrush);
            }
        }

        let mut brush: *mut GpSolidFill = null_mut();
        if GdipCreateSolidFill(color_argb, &mut brush) == 0 && !brush.is_null() {
            let layout_rect = RectF {
                X: x,
                Y: y,
                Width: w,
                Height: h,
            };
            GdipDrawString(
                g,
                wtext.as_ptr(),
                wtext.len() as i32,
                font,
                &layout_rect,
                format,
                brush as *mut GpBrush,
            );
            GdipDeleteBrush(brush as *mut GpBrush);
        }

        GdipDeleteStringFormat(format);
    }

    GdipDeleteFont(font);
    GdipDeleteFontFamily(family);
}

struct PomoLayout {
    phase: RECT,
    time: RECT,
    bar: RECT,
    start_button: RECT,
    reset_button: RECT,
    skip_button: RECT,
}

fn pomo_layout(width: i32, height: i32, style_scale: f64, dpi_scale: f64) -> PomoLayout {
    let phase_h = (18.0 * dpi_scale).round() as i32;
    let time_h = (50.0 * style_scale * dpi_scale).round() as i32;
    let bar_h = (5.0 * dpi_scale).round().max(2.0) as i32;
    let btn_h = (24.0 * dpi_scale).round() as i32;
    let gap = (5.0 * dpi_scale).round() as i32;
    let total_h = phase_h + gap + time_h + gap + bar_h + gap + (3.0 * dpi_scale) as i32 + btn_h;
    let top = ((height - total_h) / 2).max(4);

    let phase = RECT {
        left: 0,
        top,
        right: width,
        bottom: top + phase_h,
    };
    let time_top = phase.bottom + gap;
    let time = RECT {
        left: 0,
        top: time_top,
        right: width,
        bottom: time_top + time_h,
    };
    let bar_top = time.bottom + gap;
    let bar_pad = (width as f64 * 0.1).round() as i32;
    let bar = RECT {
        left: bar_pad,
        top: bar_top,
        right: (width - bar_pad).max(bar_pad + 10),
        bottom: bar_top + bar_h,
    };

    let btn_top = bar.bottom + gap + (3.0 * dpi_scale).round() as i32;
    let btn_gap = (6.0 * dpi_scale).round() as i32;
    let max_group_w = (width - bar_pad * 2).max(120);
    let btn_w = ((max_group_w - btn_gap * 2) / 3).clamp((44.0 * dpi_scale) as i32, (64.0 * dpi_scale) as i32);
    let group_w = btn_w * 3 + btn_gap * 2;
    let left = (width - group_w) / 2;

    let start_button = RECT {
        left,
        top: btn_top,
        right: left + btn_w,
        bottom: btn_top + btn_h,
    };
    let reset_button = RECT {
        left: start_button.right + btn_gap,
        top: btn_top,
        right: start_button.right + btn_gap + btn_w,
        bottom: btn_top + btn_h,
    };
    let skip_button = RECT {
        left: reset_button.right + btn_gap,
        top: btn_top,
        right: reset_button.right + btn_gap + btn_w,
        bottom: btn_top + btn_h,
    };
    PomoLayout {
        phase,
        time,
        bar,
        start_button,
        reset_button,
        skip_button,
    }
}

fn rect_contains(r: &RECT, x: i32, y: i32) -> bool {
    x >= r.left && x <= r.right && y >= r.top && y <= r.bottom
}

fn pomo_button_at(
    x: i32,
    y: i32,
    width: i32,
    height: i32,
    style_scale: f64,
    dpi_scale: f64,
) -> Option<PomoButton> {
    let layout = pomo_layout(width, height, style_scale, dpi_scale);
    if rect_contains(&layout.start_button, x, y) {
        Some(PomoButton::Toggle)
    } else if rect_contains(&layout.reset_button, x, y) {
        Some(PomoButton::Reset)
    } else if rect_contains(&layout.skip_button, x, y) {
        Some(PomoButton::Skip)
    } else {
        None
    }
}
