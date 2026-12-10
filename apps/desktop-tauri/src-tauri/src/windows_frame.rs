//! Native Windows borderless frame (`WS_OVERLAPPEDWINDOW` + `WM_NCCALCSIZE` + DWM) and
//! multi-monitor / maximized-tear-off window dragging for Romulus.
//!
//! Keeps native Win32 frame styles (`WS_CAPTION | WS_THICKFRAME | WS_MINIMIZEBOX |
//! WS_MAXIMIZEBOX | WS_SYSMENU`) so Windows DWM provides native dragging across multi-monitor
//! mixed-DPI setups, Aero Snap, rounded corners, drop shadows, and resize edges, while
//! collapsing the classic top title bar via `WM_NCCALCSIZE` so the integrated Romulus UI
//! renders completely borderless with zero white flashes.

use tauri::Manager as _;

use crate::error::DesktopResult;

/// Packs signed screen coordinates `(x, y)` into a Win32 `LPARAM` (`MAKELPARAM`),
/// preserving negative coordinates for monitors positioned left or above the primary display.
#[must_use]
pub const fn make_lparam(x: i32, y: i32) -> isize {
    let low = (x as i16 as u16) as usize;
    let high = ((y as i16 as u16) as usize) << 16;
    (high | low) as isize
}

/// Computes the restored `(x, y)` window origin when tearing a maximized window off into a drag
/// so the restored titlebar stays pinned proportionally beneath the cursor across monitors.
#[must_use]
pub fn compute_maximized_drag_restore_origin(
    cursor_x: i32,
    cursor_y: i32,
    normal_width: i32,
    anchor_ratio_x: f64,
    offset_y_phys: i32,
) -> (i32, i32) {
    let clamped_ratio = if anchor_ratio_x.is_finite() {
        anchor_ratio_x.clamp(0.1, 0.9)
    } else {
        0.5
    };
    let width = normal_width.max(320);
    let offset_x = ((f64::from(width)) * clamped_ratio).round() as i32;
    let offset_y = offset_y_phys.clamp(8, 48);
    (cursor_x - offset_x, cursor_y - offset_y)
}

#[cfg(target_os = "windows")]
mod imp {
    use std::collections::HashMap;
    use std::ffi::c_void;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::{Mutex, OnceLock};

    use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
    use windows_sys::Win32::Graphics::Dwm::{
        DWMWA_CAPTION_COLOR, DWMWA_USE_IMMERSIVE_DARK_MODE, DWMWA_WINDOW_CORNER_PREFERENCE,
        DWMWCP_ROUND, DWMWINDOWATTRIBUTE, DwmExtendFrameIntoClientArea, DwmSetWindowAttribute,
    };
    use windows_sys::Win32::Graphics::Gdi::{CreateSolidBrush, DeleteObject, FillRect, HDC};
    use windows_sys::Win32::UI::Controls::MARGINS;
    use windows_sys::Win32::UI::HiDpi::{GetDpiForWindow, GetSystemMetricsForDpi};
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
        GetAsyncKeyState, ReleaseCapture, VK_LBUTTON, VK_RBUTTON,
    };
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        CallWindowProcW, DefWindowProcW, GWL_STYLE, GWLP_WNDPROC, GetClientRect, GetCursorPos,
        GetSystemMetrics, GetWindowLongPtrW, GetWindowPlacement, GetWindowRect, HTCAPTION,
        HTCLIENT, HTTOP, HTTOPLEFT, HTTOPRIGHT, IsZoomed, NCCALCSIZE_PARAMS, PostMessageW,
        SM_CXFRAME, SM_CXPADDEDBORDER, SM_CYFRAME, SM_SWAPBUTTON, SW_RESTORE, SWP_FRAMECHANGED,
        SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SWP_NOZORDER, SetWindowLongPtrW, SetWindowPos,
        ShowWindow, WINDOWPLACEMENT, WM_ERASEBKGND, WM_NCCALCSIZE, WM_NCDESTROY, WM_NCHITTEST,
        WM_NCLBUTTONDOWN, WNDPROC, WS_CAPTION, WS_MAXIMIZEBOX, WS_MINIMIZEBOX, WS_SYSMENU,
        WS_THICKFRAME,
    };

    use super::{compute_maximized_drag_restore_origin, make_lparam};
    use crate::error::DesktopResult;

    /// Legacy Windows 10 (1903/1909) attribute ID for immersive dark mode.
    const DWMWA_USE_IMMERSIVE_DARK_MODE_LEGACY: DWMWINDOWATTRIBUTE = 19;
    /// `#07090f` encoded as Win32 COLORREF (`0x00BBGGRR`).
    const DARK_BG_COLORREF: u32 = 0x000F_0907;
    /// `#ffffff` encoded as Win32 COLORREF (`0x00BBGGRR`).
    const LIGHT_BG_COLORREF: u32 = 0x00FF_FFFF;

    static ORIGINAL_WNDPROCS: OnceLock<Mutex<HashMap<isize, isize>>> = OnceLock::new();
    static IS_LIGHT_THEME: AtomicBool = AtomicBool::new(false);

    fn wndproc_table() -> &'static Mutex<HashMap<isize, isize>> {
        ORIGINAL_WNDPROCS.get_or_init(|| Mutex::new(HashMap::new()))
    }

    fn lookup_original_wndproc(hwnd: HWND) -> isize {
        wndproc_table()
            .lock()
            .ok()
            .and_then(|map| map.get(&(hwnd as isize)).copied())
            .unwrap_or(0)
    }

    fn remove_original_wndproc(hwnd: HWND) -> isize {
        wndproc_table()
            .lock()
            .ok()
            .and_then(|mut map| map.remove(&(hwnd as isize)))
            .unwrap_or(0)
    }

    unsafe fn call_original_wndproc(
        hwnd: HWND,
        msg: u32,
        wparam: WPARAM,
        lparam: LPARAM,
    ) -> LRESULT {
        let prev = lookup_original_wndproc(hwnd);
        if prev != 0 {
            let proc: WNDPROC = unsafe { std::mem::transmute::<isize, WNDPROC>(prev) };
            unsafe { CallWindowProcW(proc, hwnd, msg, wparam, lparam) }
        } else {
            unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
        }
    }

    unsafe fn frame_thickness_x(hwnd: HWND) -> i32 {
        let dpi = unsafe { GetDpiForWindow(hwnd) };
        if dpi > 0 {
            unsafe {
                GetSystemMetricsForDpi(SM_CXFRAME, dpi)
                    + GetSystemMetricsForDpi(SM_CXPADDEDBORDER, dpi)
            }
        } else {
            unsafe { GetSystemMetrics(SM_CXFRAME) + GetSystemMetrics(SM_CXPADDEDBORDER) }
        }
    }

    unsafe fn frame_thickness_y(hwnd: HWND) -> i32 {
        let dpi = unsafe { GetDpiForWindow(hwnd) };
        if dpi > 0 {
            unsafe {
                GetSystemMetricsForDpi(SM_CYFRAME, dpi)
                    + GetSystemMetricsForDpi(SM_CXPADDEDBORDER, dpi)
            }
        } else {
            unsafe { GetSystemMetrics(SM_CYFRAME) + GetSystemMetrics(SM_CXPADDEDBORDER) }
        }
    }

    unsafe fn apply_dwm_theme(hwnd: HWND, is_light: bool) {
        let dark_flag: i32 = if is_light { 0 } else { 1 };
        let hr = unsafe {
            DwmSetWindowAttribute(
                hwnd,
                DWMWA_USE_IMMERSIVE_DARK_MODE,
                (&raw const dark_flag).cast::<c_void>(),
                std::mem::size_of::<i32>() as u32,
            )
        };
        if hr != 0 {
            let _ = unsafe {
                DwmSetWindowAttribute(
                    hwnd,
                    DWMWA_USE_IMMERSIVE_DARK_MODE_LEGACY,
                    (&raw const dark_flag).cast::<c_void>(),
                    std::mem::size_of::<i32>() as u32,
                )
            };
        }

        let caption_color: u32 = if is_light {
            LIGHT_BG_COLORREF
        } else {
            DARK_BG_COLORREF
        };
        let _ = unsafe {
            DwmSetWindowAttribute(
                hwnd,
                DWMWA_CAPTION_COLOR,
                (&raw const caption_color).cast::<c_void>(),
                std::mem::size_of::<u32>() as u32,
            )
        };

        let corner_pref = DWMWCP_ROUND;
        let _ = unsafe {
            DwmSetWindowAttribute(
                hwnd,
                DWMWA_WINDOW_CORNER_PREFERENCE,
                (&raw const corner_pref).cast::<c_void>(),
                std::mem::size_of_val(&corner_pref) as u32,
            )
        };
    }

    unsafe extern "system" fn borderless_frame_wndproc(
        hwnd: HWND,
        msg: u32,
        wparam: WPARAM,
        lparam: LPARAM,
    ) -> LRESULT {
        match msg {
            WM_NCCALCSIZE if wparam != 0 && lparam != 0 => {
                let style = unsafe { GetWindowLongPtrW(hwnd, GWL_STYLE) } as u32;
                if (style & WS_CAPTION) != 0 {
                    let params = unsafe { &mut *(lparam as *mut NCCALCSIZE_PARAMS) };
                    let orig_top = params.rgrc[0].top;
                    let _ = unsafe { call_original_wndproc(hwnd, msg, wparam, lparam) };
                    if unsafe { IsZoomed(hwnd) } != 0 {
                        // Align maximized client area flush to the monitor's work-area top so
                        // zero pixels clip off-screen and zero pixels cover the taskbar.
                        params.rgrc[0].top = orig_top + unsafe { frame_thickness_y(hwnd) };
                    } else {
                        // Collapse the classic native top titlebar while preserving native left,
                        // right, and bottom invisible DWM resize borders and Win11 rounded corners.
                        params.rgrc[0].top = orig_top;
                    }
                    return 0;
                }
                unsafe { call_original_wndproc(hwnd, msg, wparam, lparam) }
            }
            WM_NCHITTEST => {
                let hit = unsafe { call_original_wndproc(hwnd, msg, wparam, lparam) };
                if hit == HTCLIENT as isize && unsafe { IsZoomed(hwnd) } == 0 {
                    let x = i32::from((lparam as i32 & 0xFFFF) as i16);
                    let y = i32::from(((lparam as i32 >> 16) & 0xFFFF) as i16);
                    let mut rect = RECT {
                        left: 0,
                        top: 0,
                        right: 0,
                        bottom: 0,
                    };
                    if unsafe { GetWindowRect(hwnd, &raw mut rect) } != 0 {
                        let border_y = unsafe { frame_thickness_y(hwnd) }.max(6);
                        let border_x = unsafe { frame_thickness_x(hwnd) }.max(6);
                        if y >= rect.top && y < rect.top + border_y {
                            if x < rect.left + border_x {
                                return HTTOPLEFT as isize;
                            }
                            if x >= rect.right - border_x {
                                return HTTOPRIGHT as isize;
                            }
                            return HTTOP as isize;
                        }
                    }
                }
                hit
            }
            WM_ERASEBKGND => {
                let hdc = wparam as HDC;
                if !hdc.is_null() {
                    let mut rect = RECT {
                        left: 0,
                        top: 0,
                        right: 0,
                        bottom: 0,
                    };
                    if unsafe { GetClientRect(hwnd, &raw mut rect) } != 0 {
                        let color = if IS_LIGHT_THEME.load(Ordering::Relaxed) {
                            LIGHT_BG_COLORREF
                        } else {
                            DARK_BG_COLORREF
                        };
                        let brush = unsafe { CreateSolidBrush(color) };
                        if !brush.is_null() {
                            unsafe {
                                FillRect(hdc, &raw const rect, brush);
                                DeleteObject(brush.cast::<c_void>());
                            }
                            return 1;
                        }
                    }
                }
                unsafe { call_original_wndproc(hwnd, msg, wparam, lparam) }
            }
            WM_NCDESTROY => {
                let prev = remove_original_wndproc(hwnd);
                if prev != 0 {
                    unsafe { SetWindowLongPtrW(hwnd, GWLP_WNDPROC, prev) };
                    let proc: WNDPROC = unsafe { std::mem::transmute::<isize, WNDPROC>(prev) };
                    unsafe { CallWindowProcW(proc, hwnd, msg, wparam, lparam) }
                } else {
                    unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
                }
            }
            _ => unsafe { call_original_wndproc(hwnd, msg, wparam, lparam) },
        }
    }

    pub fn install_borderless_native_frame(window: &tauri::WebviewWindow) {
        let Ok(raw_hwnd) = window.hwnd() else {
            return;
        };
        let hwnd: HWND = raw_hwnd.0 as HWND;
        if hwnd.is_null() {
            return;
        }

        unsafe {
            let style = GetWindowLongPtrW(hwnd, GWL_STYLE) as u32;
            let desired =
                style | WS_CAPTION | WS_THICKFRAME | WS_MINIMIZEBOX | WS_MAXIMIZEBOX | WS_SYSMENU;
            if desired != style {
                SetWindowLongPtrW(hwnd, GWL_STYLE, desired as isize);
            }

            apply_dwm_theme(hwnd, IS_LIGHT_THEME.load(Ordering::Relaxed));

            // A 1px bottom glass margin retains the native DWM shadow and animations without
            // painting a 1px bright accent line across the top of the dark custom titlebar.
            let margins = MARGINS {
                cxLeftWidth: 0,
                cxRightWidth: 0,
                cyTopHeight: 0,
                cyBottomHeight: 1,
            };
            let _ = DwmExtendFrameIntoClientArea(hwnd, &raw const margins);

            if let Ok(mut table) = wndproc_table().lock()
                && !table.contains_key(&(hwnd as isize))
            {
                let prev = SetWindowLongPtrW(
                    hwnd,
                    GWLP_WNDPROC,
                    borderless_frame_wndproc as *const () as isize,
                );
                if prev != 0 {
                    table.insert(hwnd as isize, prev);
                }
            }

            SetWindowPos(
                hwnd,
                std::ptr::null_mut(),
                0,
                0,
                0,
                0,
                SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE | SWP_FRAMECHANGED,
            );
        }
    }

    pub fn refresh_frame(window: &tauri::WebviewWindow) {
        let Ok(raw_hwnd) = window.hwnd() else {
            return;
        };
        let hwnd: HWND = raw_hwnd.0 as HWND;
        if hwnd.is_null() {
            return;
        }
        unsafe {
            SetWindowPos(
                hwnd,
                std::ptr::null_mut(),
                0,
                0,
                0,
                0,
                SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE | SWP_FRAMECHANGED,
            );
        }
    }

    pub fn sync_frame_theme(window: &tauri::WebviewWindow, is_light: bool) {
        IS_LIGHT_THEME.store(is_light, Ordering::Relaxed);
        let Ok(raw_hwnd) = window.hwnd() else {
            return;
        };
        let hwnd: HWND = raw_hwnd.0 as HWND;
        if hwnd.is_null() {
            return;
        }
        unsafe {
            apply_dwm_theme(hwnd, is_light);
        }
    }

    pub fn start_window_drag(
        window: &tauri::WebviewWindow,
        anchor_ratio_x: Option<f64>,
        offset_y: Option<f64>,
    ) -> DesktopResult<()> {
        let drag_window = window.clone();
        let ratio_x = anchor_ratio_x.unwrap_or(0.5);
        let offset_y_css = offset_y.unwrap_or(20.0).clamp(6.0, 38.0);
        window.run_on_main_thread(move || {
            let Ok(raw_hwnd) = drag_window.hwnd() else {
                return;
            };
            let hwnd: HWND = raw_hwnd.0 as HWND;
            if hwnd.is_null() {
                return;
            }
            unsafe {
                let primary_vk = if GetSystemMetrics(SM_SWAPBUTTON) != 0 {
                    VK_RBUTTON
                } else {
                    VK_LBUTTON
                };
                if (GetAsyncKeyState(i32::from(primary_vk)) as u16 & 0x8000) == 0 {
                    return;
                }
                let mut pt = POINT { x: 0, y: 0 };
                if GetCursorPos(&raw mut pt) == 0 {
                    return;
                }
                if IsZoomed(hwnd) != 0 {
                    let mut placement: WINDOWPLACEMENT = std::mem::zeroed();
                    placement.length = std::mem::size_of::<WINDOWPLACEMENT>() as u32;
                    let (normal_w, normal_h) = if GetWindowPlacement(hwnd, &raw mut placement) != 0
                    {
                        let r = placement.rcNormalPosition;
                        ((r.right - r.left).max(900), (r.bottom - r.top).max(600))
                    } else {
                        (1360, 860)
                    };
                    let dpi = GetDpiForWindow(hwnd).max(96);
                    let offset_y_phys = ((offset_y_css * f64::from(dpi)) / 96.0).round() as i32;
                    let (new_x, new_y) = compute_maximized_drag_restore_origin(
                        pt.x,
                        pt.y,
                        normal_w,
                        ratio_x,
                        offset_y_phys,
                    );
                    ShowWindow(hwnd, SW_RESTORE);
                    SetWindowPos(
                        hwnd,
                        std::ptr::null_mut(),
                        new_x,
                        new_y,
                        normal_w,
                        normal_h,
                        SWP_NOZORDER | SWP_NOACTIVATE | SWP_FRAMECHANGED,
                    );
                }
                let _ = ReleaseCapture();
                let lparam = make_lparam(pt.x, pt.y);
                let _ = PostMessageW(hwnd, WM_NCLBUTTONDOWN, HTCAPTION as usize, lparam);
            }
        })?;
        Ok(())
    }
}

#[cfg(not(target_os = "windows"))]
mod imp {
    use crate::error::DesktopResult;

    pub fn install_borderless_native_frame(_window: &tauri::WebviewWindow) {}

    pub fn refresh_frame(_window: &tauri::WebviewWindow) {}

    pub fn sync_frame_theme(_window: &tauri::WebviewWindow, _is_light: bool) {}

    pub fn start_window_drag(
        window: &tauri::WebviewWindow,
        _anchor_ratio_x: Option<f64>,
        _offset_y: Option<f64>,
    ) -> DesktopResult<()> {
        let _ = window.start_dragging();
        Ok(())
    }
}

/// Installs the native Win32 borderless-appearance frame hook on Windows (no-op elsewhere).
pub fn install_borderless_native_frame(window: &tauri::WebviewWindow) {
    imp::install_borderless_native_frame(window);
}

/// Re-triggers `WM_NCCALCSIZE` before revealing the window on Windows (no-op elsewhere).
pub fn refresh_frame(window: &tauri::WebviewWindow) {
    imp::refresh_frame(window);
}

/// Keeps the Win32 DWM caption/border attributes and erase brush synced with Light/Dark theme.
pub fn sync_frame_theme(window: &tauri::WebviewWindow, is_light: bool) {
    imp::sync_frame_theme(window, is_light);
}

/// Initiates native OS window dragging from the custom titlebar, including reliable tear-off
/// restore when dragging a maximized window across multi-monitor displays on Windows.
#[tauri::command]
pub fn desktop_start_window_drag(
    app: tauri::AppHandle,
    anchor_ratio_x: Option<f64>,
    offset_y: Option<f64>,
) -> DesktopResult<()> {
    let Some(window) = app.get_webview_window("main") else {
        return Ok(());
    };
    imp::start_window_drag(&window, anchor_ratio_x, offset_y)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn make_lparam_preserves_negative_multi_monitor_coordinates() {
        let lp = make_lparam(-1280, -40);
        let decoded_x = i32::from((lp as i32 & 0xFFFF) as i16);
        let decoded_y = i32::from(((lp as i32 >> 16) & 0xFFFF) as i16);
        assert_eq!(decoded_x, -1280);
        assert_eq!(decoded_y, -40);

        let lp2 = make_lparam(2560, 18);
        assert_eq!(i32::from((lp2 as i32 & 0xFFFF) as i16), 2560);
        assert_eq!(i32::from(((lp2 as i32 >> 16) & 0xFFFF) as i16), 18);
    }

    #[test]
    fn maximized_drag_restore_origin_keeps_cursor_pinned_on_titlebar() {
        let (x, y) = compute_maximized_drag_restore_origin(960, 20, 1200, 0.5, 20);
        assert_eq!(x, 360);
        assert_eq!(y, 0);

        // Secondary monitor positioned to the left (negative screen X)
        let (neg_x, neg_y) = compute_maximized_drag_restore_origin(-960, 25, 1000, 0.25, 24);
        assert_eq!(neg_x, -1210);
        assert_eq!(neg_y, 1);

        // Extreme ratios and NaN clamp safely inside titlebar bounds
        let (clamped_x, clamped_y) =
            compute_maximized_drag_restore_origin(100, 10, 1000, f64::NAN, 2);
        assert_eq!(clamped_x, -400);
        assert_eq!(clamped_y, 2);
    }
}
