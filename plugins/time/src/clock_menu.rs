//! SnowAir-grade GDI+ anti-aliased custom context menu for the desktop Floating Clock.
//! Supports Dark/Light dual theme, inline pill rows (Skin & Scale), checkmarks,
//! hover highlights, DPI auto-scaling, and instant click-outside / Esc dismissal.

use std::mem::{size_of, zeroed};
use std::ptr::{null, null_mut};
use std::sync::atomic::{AtomicI32, AtomicIsize, Ordering};
use std::sync::{Arc, Mutex, OnceLock};

use windows_sys::Win32::Foundation::{HMODULE, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows_sys::Win32::Graphics::Gdi::{
    BeginPaint, BitBlt, CreateCompatibleBitmap, CreateCompatibleDC, CreateFontW,
    CreateRoundRectRgn, CreateSolidBrush, DeleteDC, DeleteObject, DrawTextW, EndPaint, FillRect,
    InvalidateRect, SelectObject, SetBkMode, SetTextColor, SetWindowRgn, CLEARTYPE_QUALITY,
    CLIP_DEFAULT_PRECIS, DEFAULT_CHARSET, DEFAULT_PITCH, DT_CENTER, DT_LEFT, DT_SINGLELINE,
    DT_VCENTER, FF_DONTCARE, FW_MEDIUM, FW_NORMAL, HFONT, HGDIOBJ, OUT_DEFAULT_PRECIS,
    PAINTSTRUCT, SRCCOPY, TRANSPARENT,
};
use windows_sys::Win32::Graphics::GdiPlus::{
    FillModeAlternate, GdipAddPathArc, GdipClosePathFigure, GdipCreateFromHDC, GdipCreatePath,
    GdipCreatePen1, GdipCreateSolidFill, GdipDeleteBrush, GdipDeleteGraphics, GdipDeletePath,
    GdipDeletePen, GdipDrawLine, GdipDrawPath, GdipFillPath, GdipSetPixelOffsetMode,
    GdipSetSmoothingMode, GpBrush, GpGraphics, GpPath, GpPen, GpSolidFill, PixelOffsetModeHalf,
    SmoothingModeAntiAlias8x8, UnitPixel,
};
use windows_sys::Win32::System::LibraryLoader::{
    GetModuleHandleExW, GetModuleHandleW, GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS,
    GET_MODULE_HANDLE_EX_FLAG_UNCHANGED_REFCOUNT,
};
use windows_sys::Win32::UI::Controls::WM_MOUSELEAVE;
use windows_sys::Win32::UI::HiDpi::GetDpiForWindow;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
    GetCapture, ReleaseCapture, SetCapture, SetFocus, TrackMouseEvent, TME_LEAVE, TRACKMOUSEEVENT,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CallNextHookEx, CreateWindowExW, DefWindowProcW, DestroyWindow, GetClientRect, GetCursorPos,
    GetSystemMetrics, GetWindowRect, LoadCursorW, PostMessageW, RegisterClassExW, SetCursor,
    SetForegroundWindow, SetWindowPos, SetWindowsHookExW, ShowWindow, UnhookWindowsHookEx,
    UnregisterClassW, CS_DROPSHADOW, HHOOK, HWND_TOPMOST, IDC_HAND, MA_NOACTIVATE,
    MSLLHOOKSTRUCT, SM_CXVIRTUALSCREEN, SM_CYVIRTUALSCREEN, SM_XVIRTUALSCREEN, SM_YVIRTUALSCREEN,
    SWP_NOMOVE, SWP_NOSIZE, SWP_SHOWWINDOW, SW_SHOW, WH_MOUSE_LL, WM_ACTIVATE, WM_CAPTURECHANGED,
    WM_CLOSE, WM_DESTROY, WM_ERASEBKGND, WM_KEYDOWN, WM_KILLFOCUS, WM_LBUTTONDOWN, WM_LBUTTONUP,
    WM_MBUTTONDOWN, WM_MOUSEACTIVATE, WM_MOUSEMOVE, WM_NCLBUTTONDOWN, WM_NCRBUTTONDOWN, WM_PAINT,
    WM_RBUTTONDOWN, WM_RBUTTONUP, WM_SETCURSOR, WNDCLASSEXW, WS_EX_TOOLWINDOW, WS_EX_TOPMOST,
    WS_POPUP,
};

use crate::model::ClockStyle;

#[derive(Clone, Debug)]
pub enum ClockMenuAction {
    SetSkin(&'static str),
    ToggleSeconds,
    ToggleVertical,
    PomoToggle,
    PomoReset,
    PomoSkip,
    SetScale(f64),
    PinClickthrough,
    ResetPosition,
    HideClock,
}

#[derive(Clone)]
struct MenuHitItem {
    action: ClockMenuAction,
    rect: (i32, i32, i32, i32),
    label: &'static str,
    checked: bool,
    danger: bool,
    is_pill: bool,
    active_pill: bool,
}

struct MenuLayout {
    scale: f32,
    width: i32,
    height: i32,
    dark: bool,
    items: Vec<MenuHitItem>,
    dividers_y: Vec<i32>,
    row_labels: Vec<((i32, i32, i32, i32), &'static str)>,
}

struct ActiveMenu {
    hwnd: HWND,
    layout: MenuLayout,
    hover_idx: Option<usize>,
    pressed_idx: Option<usize>,
    tracking: bool,
    on_action: Arc<dyn Fn(ClockMenuAction) + Send + Sync>,
}

// SAFETY: Menu HWND is only accessed on the Win32 UI thread where it is created.
unsafe impl Send for ActiveMenu {}

fn active_menu() -> &'static Mutex<Option<ActiveMenu>> {
    static ACTIVE: OnceLock<Mutex<Option<ActiveMenu>>> = OnceLock::new();
    ACTIVE.get_or_init(|| Mutex::new(None))
}

static MENU_HWND_ATOMIC: AtomicIsize = AtomicIsize::new(0);
static MENU_RECT_L: AtomicI32 = AtomicI32::new(0);
static MENU_RECT_T: AtomicI32 = AtomicI32::new(0);
static MENU_RECT_R: AtomicI32 = AtomicI32::new(0);
static MENU_RECT_B: AtomicI32 = AtomicI32::new(0);
static MOUSE_HOOK_ATOMIC: AtomicIsize = AtomicIsize::new(0);

const MENU_CLASS_NAME: &str = "SideWeaveClockMenuClass";

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

unsafe fn module_handle() -> HMODULE {
    let mut hmod: HMODULE = null_mut();
    let ok = GetModuleHandleExW(
        GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS | GET_MODULE_HANDLE_EX_FLAG_UNCHANGED_REFCOUNT,
        menu_wnd_proc as *const () as *const u16,
        &mut hmod,
    );
    if ok != 0 && !hmod.is_null() {
        hmod
    } else {
        GetModuleHandleW(null())
    }
}

fn ensure_class_registered() {
    static ONCE: OnceLock<()> = OnceLock::new();
    ONCE.get_or_init(|| unsafe {
        let hinstance = module_handle();
        let class_name = wide(MENU_CLASS_NAME);
        let _ = UnregisterClassW(class_name.as_ptr(), hinstance);
        let wc = WNDCLASSEXW {
            cbSize: size_of::<WNDCLASSEXW>() as u32,
            style: CS_DROPSHADOW,
            lpfnWndProc: Some(menu_wnd_proc),
            cbClsExtra: 0,
            cbWndExtra: 0,
            hInstance: hinstance,
            hIcon: null_mut(),
            hCursor: LoadCursorW(null_mut(), windows_sys::Win32::UI::WindowsAndMessaging::IDC_ARROW),
            hbrBackground: null_mut(),
            lpszMenuName: null(),
            lpszClassName: class_name.as_ptr(),
            hIconSm: null_mut(),
        };
        RegisterClassExW(&wc);
    });
}

/// Lock-free low-level mouse hook active ONLY while the floating clock menu is visible.
/// Guarantees reliable click-outside dismissal even when Windows' foreground lock prevents
/// `SetForegroundWindow` from activating the menu (because the clock owner is `WS_EX_NOACTIVATE`).
unsafe extern "system" fn outside_mouse_hook(
    code: i32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    if code >= 0 && lparam != 0 {
        let msg = wparam as u32;
        if matches!(
            msg,
            WM_LBUTTONDOWN | WM_RBUTTONDOWN | WM_MBUTTONDOWN | WM_NCLBUTTONDOWN | WM_NCRBUTTONDOWN
        ) {
            let hwnd_val = MENU_HWND_ATOMIC.load(Ordering::Acquire);
            if hwnd_val != 0 {
                let info = &*(lparam as *const MSLLHOOKSTRUCT);
                let x = info.pt.x;
                let y = info.pt.y;
                let l = MENU_RECT_L.load(Ordering::Relaxed);
                let t = MENU_RECT_T.load(Ordering::Relaxed);
                let r = MENU_RECT_R.load(Ordering::Relaxed);
                let b = MENU_RECT_B.load(Ordering::Relaxed);
                if x < l || x >= r || y < t || y >= b {
                    let _ = PostMessageW(hwnd_val as HWND, WM_CLOSE, 0, 0);
                }
            }
        }
    }
    CallNextHookEx(null_mut(), code, wparam, lparam)
}

unsafe fn install_mouse_hook(hwnd: HWND, rect: (i32, i32, i32, i32)) {
    uninstall_mouse_hook();
    MENU_RECT_L.store(rect.0, Ordering::Relaxed);
    MENU_RECT_T.store(rect.1, Ordering::Relaxed);
    MENU_RECT_R.store(rect.2, Ordering::Relaxed);
    MENU_RECT_B.store(rect.3, Ordering::Relaxed);
    MENU_HWND_ATOMIC.store(hwnd as isize, Ordering::Release);
    let hook = SetWindowsHookExW(WH_MOUSE_LL, Some(outside_mouse_hook), module_handle(), 0);
    if !hook.is_null() {
        let prev = MOUSE_HOOK_ATOMIC.swap(hook as isize, Ordering::AcqRel);
        if prev != 0 {
            let _ = UnhookWindowsHookEx(prev as HHOOK);
        }
    }
}

fn uninstall_mouse_hook() {
    MENU_HWND_ATOMIC.store(0, Ordering::Release);
    let hook = MOUSE_HOOK_ATOMIC.swap(0, Ordering::AcqRel);
    if hook != 0 {
        unsafe {
            let _ = UnhookWindowsHookEx(hook as HHOOK);
        }
    }
}

fn uninstall_mouse_hook_for(hwnd: HWND) {
    if MENU_HWND_ATOMIC.load(Ordering::Acquire) == hwnd as isize {
        uninstall_mouse_hook();
    }
}

fn build_layout(style: &ClockStyle, pomo_running: bool, dark: bool, dpi_scale: f32) -> MenuLayout {
    let px = |dp: f32| (dp * dpi_scale).round() as i32;
    let width = px(224.0);
    let pad_x = px(6.0);
    let mut y = px(7.0);
    let row_h = px(30.0);
    let pill_row_h = px(28.0);
    let gap = px(2.0);
    let div_pad = px(6.0);

    let mut items = Vec::new();
    let mut dividers_y = Vec::new();
    let mut row_labels = Vec::new();

    // Inline pill row: Skin (极简 / 卡片 / 番茄)
    {
        let label_w = px(44.0);
        row_labels.push(((pad_x + px(8.0), y, pad_x + label_w, y + pill_row_h), "皮肤"));
        let start_x = pad_x + label_w;
        let avail_w = width - pad_x - start_x - px(4.0);
        let p_gap = px(4.0);
        let skins: [(&'static str, &'static str); 3] = [
            ("mini", "极简"),
            ("card", "卡片"),
            ("pomodoro", "番茄"),
        ];
        let pw = (avail_w - p_gap * 2) / 3;
        for (i, (id, lbl)) in skins.iter().enumerate() {
            let x0 = start_x + (pw + p_gap) * i as i32;
            items.push(MenuHitItem {
                action: ClockMenuAction::SetSkin(id),
                rect: (x0, y + px(2.0), x0 + pw, y + pill_row_h - px(2.0)),
                label: lbl,
                checked: false,
                danger: false,
                is_pill: true,
                active_pill: style.skin == *id,
            });
        }
        y += pill_row_h + gap;
    }

    // Inline pill row: Scale (80% / 100% / 120%)
    {
        let label_w = px(44.0);
        row_labels.push(((pad_x + px(8.0), y, pad_x + label_w, y + pill_row_h), "大小"));
        let start_x = pad_x + label_w;
        let avail_w = width - pad_x - start_x - px(4.0);
        let p_gap = px(4.0);
        let scales: [(f64, &'static str); 3] = [(0.8, "80%"), (1.0, "100%"), (1.2, "120%")];
        let pw = (avail_w - p_gap * 2) / 3;
        for (i, (val, lbl)) in scales.iter().enumerate() {
            let x0 = start_x + (pw + p_gap) * i as i32;
            items.push(MenuHitItem {
                action: ClockMenuAction::SetScale(*val),
                rect: (x0, y + px(2.0), x0 + pw, y + pill_row_h - px(2.0)),
                label: lbl,
                checked: false,
                danger: false,
                is_pill: true,
                active_pill: (style.scale - *val).abs() < 0.06,
            });
        }
        y += pill_row_h + gap;
    }

    dividers_y.push(y + div_pad / 2);
    y += div_pad;

    let push_row = |items: &mut Vec<MenuHitItem>,
                    y: &mut i32,
                    action: ClockMenuAction,
                    label: &'static str,
                    checked: bool,
                    danger: bool| {
        items.push(MenuHitItem {
            action,
            rect: (pad_x, *y, width - pad_x, *y + row_h),
            label,
            checked,
            danger,
            is_pill: false,
            active_pill: false,
        });
        *y += row_h + gap;
    };

    match style.skin.as_str() {
        "mini" => {
            push_row(
                &mut items,
                &mut y,
                ClockMenuAction::ToggleSeconds,
                "显示秒数",
                style.mini_time_format == "hms",
                false,
            );
            push_row(
                &mut items,
                &mut y,
                ClockMenuAction::ToggleVertical,
                "纵向排列",
                style.mini_layout == "vertical",
                false,
            );
        }
        "card" => {
            push_row(
                &mut items,
                &mut y,
                ClockMenuAction::ToggleSeconds,
                "显示秒数",
                style.mini_time_format == "hms",
                false,
            );
        }
        "pomodoro" => {
            push_row(
                &mut items,
                &mut y,
                ClockMenuAction::PomoToggle,
                if pomo_running { "暂停番茄钟" } else { "开始番茄钟" },
                false,
                false,
            );
            push_row(&mut items, &mut y, ClockMenuAction::PomoSkip, "跳过当前阶段", false, false);
            push_row(&mut items, &mut y, ClockMenuAction::PomoReset, "重置番茄钟", false, false);
        }
        _ => {}
    }

    dividers_y.push(y + div_pad / 2);
    y += div_pad;

    push_row(&mut items, &mut y, ClockMenuAction::PinClickthrough, "固定并穿透鼠标", false, false);
    push_row(&mut items, &mut y, ClockMenuAction::ResetPosition, "重置窗口位置", false, false);

    dividers_y.push(y + div_pad / 2);
    y += div_pad;

    push_row(&mut items, &mut y, ClockMenuAction::HideClock, "隐藏悬浮钟", false, true);

    y += px(5.0);
    MenuLayout {
        scale: dpi_scale,
        width,
        height: y,
        dark,
        items,
        dividers_y,
        row_labels,
    }
}

pub fn close_menu() {
    let hwnd = {
        let mut slot = match active_menu().lock() {
            Ok(g) => g,
            Err(_) => return,
        };
        slot.take().map(|m| m.hwnd)
    };
    if let Some(hwnd) = hwnd {
        // Clear target HWND immediately so the mouse hook stops matching it;
        // actual UnhookWindowsHookEx runs on the UI thread in WM_CLOSE/WM_DESTROY.
        let _ = MENU_HWND_ATOMIC.compare_exchange(
            hwnd as isize,
            0,
            Ordering::AcqRel,
            Ordering::Relaxed,
        );
        unsafe {
            // PostMessageW(WM_CLOSE) is safe and non-blocking from any thread,
            // whereas DestroyWindow fails if called from a non-owning thread.
            let _ = PostMessageW(hwnd, WM_CLOSE, 0, 0);
        }
    }
}

/// UI-thread synchronous menu close used before creating a replacement menu
/// so the previous HWND cannot synchronously deactivate and kill the new menu.
fn close_menu_sync_ui() {
    let hwnd = {
        let mut slot = match active_menu().lock() {
            Ok(g) => g,
            Err(_) => return,
        };
        slot.take().map(|m| m.hwnd)
    };
    if let Some(hwnd) = hwnd {
        uninstall_mouse_hook_for(hwnd);
        unsafe {
            if GetCapture() == hwnd {
                let _ = ReleaseCapture();
            }
            let _ = DestroyWindow(hwnd);
        }
    }
}

/// UI-thread close guarded by HWND identity so stale/closing windows
/// can never clear or destroy a newly opened menu.
fn close_menu_for(hwnd: HWND) {
    let should_destroy = {
        let mut slot = match active_menu().lock() {
            Ok(g) => g,
            Err(_) => return,
        };
        if slot.as_ref().is_some_and(|m| m.hwnd == hwnd) {
            slot.take();
            true
        } else {
            false
        }
    };
    if should_destroy {
        uninstall_mouse_hook_for(hwnd);
        unsafe {
            if GetCapture() == hwnd {
                let _ = ReleaseCapture();
            }
            let _ = DestroyWindow(hwnd);
        }
    }
}

pub fn show_menu(
    owner_hwnd: HWND,
    style: &ClockStyle,
    pomo_running: bool,
    dark: bool,
    on_action: Arc<dyn Fn(ClockMenuAction) + Send + Sync>,
) {
    close_menu_sync_ui();
    ensure_class_registered();
    crate::native_clock::ensure_gdiplus();

    let dpi = unsafe { GetDpiForWindow(owner_hwnd) };
    let dpi_scale = if dpi == 0 { 1.0 } else { dpi as f32 / 96.0 };
    let layout = build_layout(style, pomo_running, dark, dpi_scale);

    let mut cursor = POINT { x: 0, y: 0 };
    unsafe {
        let _ = GetCursorPos(&mut cursor);
    }
    let vx = unsafe { GetSystemMetrics(SM_XVIRTUALSCREEN) };
    let vy = unsafe { GetSystemMetrics(SM_YVIRTUALSCREEN) };
    let vw = unsafe { GetSystemMetrics(SM_CXVIRTUALSCREEN) };
    let vh = unsafe { GetSystemMetrics(SM_CYVIRTUALSCREEN) };

    let mut x = cursor.x;
    let mut y = cursor.y;
    if x + layout.width > vx + vw - 8 {
        x = (cursor.x - layout.width).max(vx + 8);
    }
    if y + layout.height > vy + vh - 8 {
        y = (cursor.y - layout.height).max(vy + 8);
    }

    let width = layout.width;
    let height = layout.height;
    let class_name = wide(MENU_CLASS_NAME);
    let hwnd = unsafe {
        CreateWindowExW(
            WS_EX_TOPMOST | WS_EX_TOOLWINDOW,
            class_name.as_ptr(),
            null(),
            WS_POPUP,
            x,
            y,
            width,
            height,
            null_mut(),
            null_mut(),
            module_handle(),
            null_mut(),
        )
    };
    if hwnd.is_null() {
        return;
    }

    let r = (10.0 * dpi_scale).round() as i32;
    unsafe {
        let rgn = CreateRoundRectRgn(0, 0, width + 1, height + 1, r * 2, r * 2);
        if !rgn.is_null() {
            let _ = SetWindowRgn(hwnd, rgn, 1);
        }
    }

    if let Ok(mut slot) = active_menu().lock() {
        *slot = Some(ActiveMenu {
            hwnd,
            layout,
            hover_idx: None,
            pressed_idx: None,
            tracking: false,
            on_action,
        });
    }

    unsafe {
        ShowWindow(hwnd, SW_SHOW);
        let _ = SetWindowPos(
            hwnd,
            HWND_TOPMOST,
            0,
            0,
            0,
            0,
            SWP_NOMOVE | SWP_NOSIZE | SWP_SHOWWINDOW,
        );
        let _ = SetForegroundWindow(hwnd);
        let _ = SetFocus(hwnd);
        let mut actual_rc: RECT = zeroed();
        let rect = if GetWindowRect(hwnd, &mut actual_rc) != 0 {
            (actual_rc.left, actual_rc.top, actual_rc.right, actual_rc.bottom)
        } else {
            (x, y, x + width, y + height)
        };
        install_mouse_hook(hwnd, rect);
        let _ = InvalidateRect(hwnd, null(), 0);
    }
}

unsafe fn draw_round_rect(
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

unsafe fn create_menu_font(dp_size: f32, scale: f32, medium: bool) -> HFONT {
    let px = (dp_size * scale).round().max(11.0) as i32;
    CreateFontW(
        -px,
        0,
        0,
        0,
        if medium { FW_MEDIUM } else { FW_NORMAL } as i32,
        0,
        0,
        0,
        DEFAULT_CHARSET as u32,
        OUT_DEFAULT_PRECIS as u32,
        CLIP_DEFAULT_PRECIS as u32,
        CLEARTYPE_QUALITY as u32,
        (DEFAULT_PITCH | FF_DONTCARE) as u32,
        wide("Microsoft YaHei UI").as_ptr(),
    )
}

fn colorref(r: u8, g: u8, b: u8) -> u32 {
    u32::from(r) | (u32::from(g) << 8) | (u32::from(b) << 16)
}

fn argb(a: u8, r: u8, g: u8, b: u8) -> u32 {
    (u32::from(a) << 24) | (u32::from(r) << 16) | (u32::from(g) << 8) | u32::from(b)
}

unsafe fn paint_menu(hwnd: HWND) {
    let mut ps: PAINTSTRUCT = zeroed();
    let hdc = BeginPaint(hwnd, &mut ps);
    if hdc.is_null() {
        return;
    }
    let mut rc: RECT = zeroed();
    GetClientRect(hwnd, &mut rc);
    let w = (rc.right - rc.left).max(1);
    let h = (rc.bottom - rc.top).max(1);

    let mem_dc = CreateCompatibleDC(hdc);
    let bmp = CreateCompatibleBitmap(hdc, w, h);
    let old_bmp = SelectObject(mem_dc, bmp as HGDIOBJ);

    if let Ok(slot) = active_menu().lock() {
        if let Some(menu) = slot.as_ref().filter(|m| m.hwnd == hwnd) {
            let s = menu.layout.scale;
            let dark = menu.layout.dark;
            let bg_ref = if dark { colorref(26, 28, 34) } else { colorref(250, 251, 253) };
            let bg_argb = if dark { argb(255, 26, 28, 34) } else { argb(255, 250, 251, 253) };
            let border_argb = if dark { argb(255, 52, 56, 66) } else { argb(255, 218, 222, 230) };
            let hover_argb = if dark { argb(255, 42, 46, 56) } else { argb(255, 236, 240, 246) };
            let pill_bg = if dark { argb(255, 36, 39, 48) } else { argb(255, 238, 241, 246) };
            let accent_argb = argb(255, 59, 130, 246);
            let danger_hover = if dark { argb(56, 239, 68, 68) } else { argb(36, 239, 68, 68) };
            let div_argb = if dark { argb(255, 44, 48, 58) } else { argb(255, 226, 230, 237) };

            let text_ref = if dark { colorref(236, 238, 244) } else { colorref(24, 26, 32) };
            let muted_ref = if dark { colorref(152, 158, 172) } else { colorref(110, 118, 132) };
            let danger_ref = colorref(239, 68, 68);
            let white_ref = colorref(255, 255, 255);
            let accent_ref = colorref(59, 130, 246);

            let bg_brush = CreateSolidBrush(bg_ref);
            FillRect(mem_dc, &rc, bg_brush);
            DeleteObject(bg_brush as HGDIOBJ);

            let mut g: *mut GpGraphics = null_mut();
            if GdipCreateFromHDC(mem_dc, &mut g) == 0 && !g.is_null() {
                GdipSetSmoothingMode(g, SmoothingModeAntiAlias8x8);
                GdipSetPixelOffsetMode(g, PixelOffsetModeHalf);

                draw_round_rect(
                    g,
                    0.5,
                    0.5,
                    w as f32 - 1.0,
                    h as f32 - 1.0,
                    9.5 * s,
                    Some(bg_argb),
                    Some((border_argb, 1.0)),
                );

                // Dividers
                let mut pen: *mut GpPen = null_mut();
                if GdipCreatePen1(div_argb, 1.0, UnitPixel, &mut pen) == 0 && !pen.is_null() {
                    let inset = 10.0 * s;
                    for &dy in &menu.layout.dividers_y {
                        GdipDrawLine(g, pen, inset, dy as f32, w as f32 - inset, dy as f32);
                    }
                    GdipDeletePen(pen);
                }

                // Item backgrounds
                for (idx, item) in menu.layout.items.iter().enumerate() {
                    let hovered = menu.hover_idx == Some(idx);
                    let (x0, y0, x1, y1) = item.rect;
                    let iw = (x1 - x0) as f32;
                    let ih = (y1 - y0) as f32;
                    if item.is_pill {
                        let fill = if item.active_pill {
                            accent_argb
                        } else if hovered {
                            hover_argb
                        } else {
                            pill_bg
                        };
                        draw_round_rect(g, x0 as f32, y0 as f32, iw, ih, 6.0 * s, Some(fill), None);
                    } else if hovered {
                        let fill = if item.danger { danger_hover } else { hover_argb };
                        draw_round_rect(g, x0 as f32, y0 as f32, iw, ih, 6.0 * s, Some(fill), None);
                    }
                }
                GdipDeleteGraphics(g);
            }

            SetBkMode(mem_dc, TRANSPARENT as i32);
            let font_normal = create_menu_font(12.5, s, false);
            let font_small = create_menu_font(11.5, s, true);
            let old_font = SelectObject(mem_dc, font_normal as HGDIOBJ);

            // Row labels
            SetTextColor(mem_dc, muted_ref);
            for &((x0, y0, x1, y1), lbl) in &menu.layout.row_labels {
                let mut tr = RECT {
                    left: x0,
                    top: y0,
                    right: x1,
                    bottom: y1,
                };
                let wtext = wide(lbl);
                DrawTextW(
                    mem_dc,
                    wtext.as_ptr(),
                    (wtext.len() - 1) as i32,
                    &mut tr,
                    DT_LEFT | DT_VCENTER | DT_SINGLELINE,
                );
            }

            for item in &menu.layout.items {
                let (x0, y0, x1, y1) = item.rect;
                if item.is_pill {
                    SelectObject(mem_dc, font_small as HGDIOBJ);
                    SetTextColor(mem_dc, if item.active_pill { white_ref } else { text_ref });
                    let mut tr = RECT {
                        left: x0,
                        top: y0,
                        right: x1,
                        bottom: y1,
                    };
                    let wtext = wide(item.label);
                    DrawTextW(
                        mem_dc,
                        wtext.as_ptr(),
                        (wtext.len() - 1) as i32,
                        &mut tr,
                        DT_CENTER | DT_VCENTER | DT_SINGLELINE,
                    );
                } else {
                    SelectObject(mem_dc, font_normal as HGDIOBJ);
                    if item.checked {
                        SetTextColor(mem_dc, accent_ref);
                        let mut cr = RECT {
                            left: x0 + (8.0 * s).round() as i32,
                            top: y0,
                            right: x0 + (24.0 * s).round() as i32,
                            bottom: y1,
                        };
                        let check = wide("✓");
                        DrawTextW(
                            mem_dc,
                            check.as_ptr(),
                            (check.len() - 1) as i32,
                            &mut cr,
                            DT_CENTER | DT_VCENTER | DT_SINGLELINE,
                        );
                    }
                    SetTextColor(mem_dc, if item.danger { danger_ref } else { text_ref });
                    let mut tr = RECT {
                        left: x0 + (26.0 * s).round() as i32,
                        top: y0,
                        right: x1 - (8.0 * s).round() as i32,
                        bottom: y1,
                    };
                    let wtext = wide(item.label);
                    DrawTextW(
                        mem_dc,
                        wtext.as_ptr(),
                        (wtext.len() - 1) as i32,
                        &mut tr,
                        DT_LEFT | DT_VCENTER | DT_SINGLELINE,
                    );
                }
            }

            SelectObject(mem_dc, old_font);
            DeleteObject(font_normal as HGDIOBJ);
            DeleteObject(font_small as HGDIOBJ);
        }
    }

    BitBlt(hdc, 0, 0, w, h, mem_dc, 0, 0, SRCCOPY);
    SelectObject(mem_dc, old_bmp);
    DeleteObject(bmp as HGDIOBJ);
    DeleteDC(mem_dc);
    EndPaint(hwnd, &ps);
}

unsafe extern "system" fn menu_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match msg {
        WM_ERASEBKGND => 1,
        WM_PAINT => {
            paint_menu(hwnd);
            0
        }
        WM_MOUSEACTIVATE => MA_NOACTIVATE as LRESULT,
        WM_SETCURSOR => {
            SetCursor(LoadCursorW(null_mut(), IDC_HAND));
            1
        }
        WM_MOUSEMOVE => {
            let x = (lparam as u16 as i16) as i32;
            let y = ((lparam >> 16) as u16 as i16) as i32;
            let mut need_repaint = false;
            if let Ok(mut slot) = active_menu().lock() {
                if let Some(menu) = slot.as_mut().filter(|m| m.hwnd == hwnd) {
                    if !menu.tracking {
                        let mut tme = TRACKMOUSEEVENT {
                            cbSize: size_of::<TRACKMOUSEEVENT>() as u32,
                            dwFlags: TME_LEAVE,
                            hwndTrack: hwnd,
                            dwHoverTime: 0,
                        };
                        TrackMouseEvent(&mut tme);
                        menu.tracking = true;
                    }
                    let next = menu.layout.items.iter().position(|it| {
                        x >= it.rect.0 && x < it.rect.2 && y >= it.rect.1 && y < it.rect.3
                    });
                    if menu.hover_idx != next {
                        menu.hover_idx = next;
                        need_repaint = true;
                    }
                }
            }
            if need_repaint {
                let _ = InvalidateRect(hwnd, null(), 0);
            }
            0
        }
        WM_MOUSELEAVE => {
            let mut need_repaint = false;
            if let Ok(mut slot) = active_menu().lock() {
                if let Some(menu) = slot.as_mut().filter(|m| m.hwnd == hwnd) {
                    menu.tracking = false;
                    if menu.hover_idx.is_some() {
                        menu.hover_idx = None;
                        need_repaint = true;
                    }
                }
            }
            if need_repaint {
                let _ = InvalidateRect(hwnd, null(), 0);
            }
            0
        }
        WM_LBUTTONDOWN | WM_RBUTTONDOWN => {
            let x = (lparam as u16 as i16) as i32;
            let y = ((lparam >> 16) as u16 as i16) as i32;
            let mut need_repaint = false;
            let mut captured = false;
            if let Ok(mut slot) = active_menu().lock() {
                if let Some(menu) = slot.as_mut().filter(|m| m.hwnd == hwnd) {
                    let hit_idx = menu.layout.items.iter().position(|it| {
                        x >= it.rect.0 && x < it.rect.2 && y >= it.rect.1 && y < it.rect.3
                    });
                    menu.pressed_idx = hit_idx;
                    if menu.hover_idx != hit_idx {
                        menu.hover_idx = hit_idx;
                        need_repaint = true;
                    }
                    captured = hit_idx.is_some();
                }
            }
            if captured {
                SetCapture(hwnd);
            }
            if need_repaint {
                let _ = InvalidateRect(hwnd, null(), 0);
            }
            0
        }
        WM_CAPTURECHANGED => {
            if let Ok(mut slot) = active_menu().lock() {
                if let Some(menu) = slot.as_mut().filter(|m| m.hwnd == hwnd) {
                    menu.pressed_idx = None;
                }
            }
            0
        }
        WM_LBUTTONUP | WM_RBUTTONUP => {
            let x = (lparam as u16 as i16) as i32;
            let y = ((lparam >> 16) as u16 as i16) as i32;
            if GetCapture() == hwnd {
                let _ = ReleaseCapture();
            }
            let (hit, inside_window) = active_menu()
                .lock()
                .ok()
                .map(|mut slot| {
                    let Some(menu) = slot.as_mut().filter(|m| m.hwnd == hwnd) else {
                        return (None, false);
                    };
                    let pressed = menu.pressed_idx.take();
                    let up_idx = menu.layout.items.iter().position(|it| {
                        x >= it.rect.0 && x < it.rect.2 && y >= it.rect.1 && y < it.rect.3
                    });
                    let chosen = match (pressed, up_idx) {
                        (Some(p), Some(u)) if p == u => Some(u),
                        (None, Some(u)) => Some(u),
                        _ => None,
                    };
                    let hit = chosen.map(|idx| {
                        (
                            menu.layout.items[idx].action.clone(),
                            Arc::clone(&menu.on_action),
                        )
                    });
                    let inside = x >= 0 && x < menu.layout.width && y >= 0 && y < menu.layout.height;
                    (hit, inside)
                })
                .unwrap_or((None, false));
            if let Some((action, cb)) = hit {
                close_menu_for(hwnd);
                cb(action);
            } else if !inside_window {
                close_menu_for(hwnd);
            }
            0
        }
        WM_KEYDOWN => {
            if wparam as u32 == 0x1B {
                close_menu_for(hwnd);
            }
            0
        }
        WM_KILLFOCUS => {
            close_menu_for(hwnd);
            0
        }
        WM_ACTIVATE => {
            if (wparam & 0xFFFF) == 0 {
                close_menu_for(hwnd);
            }
            0
        }
        WM_CLOSE => {
            uninstall_mouse_hook_for(hwnd);
            if let Ok(mut slot) = active_menu().lock() {
                if slot.as_ref().is_some_and(|m| m.hwnd == hwnd) {
                    *slot = None;
                }
            }
            let _ = DestroyWindow(hwnd);
            0
        }
        WM_DESTROY => {
            uninstall_mouse_hook_for(hwnd);
            if let Ok(mut slot) = active_menu().lock() {
                if slot.as_ref().is_some_and(|m| m.hwnd == hwnd) {
                    *slot = None;
                }
            }
            0
        }
        _ => DefWindowProcW(hwnd, msg, wparam, lparam),
    }
}
