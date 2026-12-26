//! The launcher is an ordinary borderless window, not an exclusive or borderless
//! fullscreen surface. Keep monitor coordinates in physical pixels, even on the left.
use cpui::Waker;
use std::{
    mem::size_of,
    ptr,
    sync::{Mutex, OnceLock},
};
use windows::{
    Win32::{
        Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, WPARAM},
        Graphics::Gdi::{
            GetMonitorInfoW, MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromPoint,
            MonitorFromWindow, ScreenToClient,
        },
        System::Threading::GetCurrentThreadId,
        UI::WindowsAndMessaging::{
            CallNextHookEx, EnumThreadWindows, GWL_STYLE, GetClientRect, GetCursorPos, GetPropW,
            GetWindowLongPtrW, GetWindowRect, GetWindowTextW, HHOOK, HWND_TOPMOST, IsWindowVisible,
            SWP_FRAMECHANGED, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOOWNERZORDER, SWP_NOSIZE,
            SWP_NOZORDER, SetForegroundWindow, SetWindowLongPtrW, SetWindowPos, SetWindowsHookExW,
            UnhookWindowsHookEx, WH_MOUSE_LL, WM_MOUSEMOVE, WS_CAPTION, WS_EX_CLIENTEDGE,
            WS_EX_DLGMODALFRAME, WS_EX_STATICEDGE, WS_EX_WINDOWEDGE, WS_MAXIMIZEBOX,
            WS_MINIMIZEBOX, WS_POPUP, WS_SYSMENU, WS_THICKFRAME,
        },
    },
    core::BOOL,
};

static MOUSE_WAKER: OnceLock<Mutex<Option<Waker>>> = OnceLock::new();

unsafe extern "system" fn mouse_move_hook(code: i32, message: WPARAM, data: LPARAM) -> LRESULT {
    if code >= 0 && message.0 == WM_MOUSEMOVE as usize {
        let waker = MOUSE_WAKER
            .get()
            .and_then(|slot| slot.lock().ok())
            .and_then(|waker| waker.clone());
        if let Some(waker) = waker {
            waker.wake();
        }
    }
    // SAFETY: forwarding the untouched hook parameters preserves the system hook chain.
    unsafe { CallNextHookEx(None, code, message, data) }
}

pub struct MouseHook(HHOOK);

impl MouseHook {
    pub fn install(waker: Waker) -> windows::core::Result<Self> {
        let slot = MOUSE_WAKER.get_or_init(|| Mutex::new(None));
        if let Ok(mut current) = slot.lock() {
            *current = Some(waker);
        }
        // SAFETY: this process-local callback only wakes CPUI and always forwards the hook.
        match unsafe { SetWindowsHookExW(WH_MOUSE_LL, Some(mouse_move_hook), None, 0) } {
            Ok(hook) => Ok(Self(hook)),
            Err(error) => {
                if let Ok(mut current) = slot.lock() {
                    *current = None;
                }
                Err(error)
            }
        }
    }
}

impl Drop for MouseHook {
    fn drop(&mut self) {
        if let Some(slot) = MOUSE_WAKER.get()
            && let Ok(mut current) = slot.lock()
        {
            *current = None;
        }
        // SAFETY: self.0 is the live hook returned by SetWindowsHookExW.
        let _ = unsafe { UnhookWindowsHookEx(self.0) };
    }
}

pub fn pointer_in_main_window(width: f32, height: f32) -> Option<(f32, f32)> {
    let hwnd = main_window()?;
    let mut cursor = POINT::default();
    let mut client = RECT::default();
    // SAFETY: each API receives a valid HWND and writable stack output.
    unsafe {
        GetCursorPos(&mut cursor).ok()?;
        GetClientRect(hwnd, &mut client).ok()?;
        if !ScreenToClient(hwnd, &mut cursor).as_bool() {
            return None;
        }
    }
    let pixel_width = client.right.checked_sub(client.left)?;
    let pixel_height = client.bottom.checked_sub(client.top)?;
    if pixel_width <= 0 || pixel_height <= 0 {
        return None;
    }
    let x = cursor.x as f32 * width / pixel_width as f32;
    let y = cursor.y as f32 * height / pixel_height as f32;
    (x >= 0. && x < width && y >= 0. && y < height).then_some((x, y))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Bounds {
    x: i32,
    y: i32,
    width: i32,
    height: i32,
}
impl Bounds {
    fn from_rect(r: RECT) -> Option<Self> {
        let width = r.right.checked_sub(r.left)?;
        let height = r.bottom.checked_sub(r.top)?;
        (width > 0 && height > 0).then_some(Self {
            x: r.left,
            y: r.top,
            width,
            height,
        })
    }
}

// CPUI does not expose a public HWND. Only consider top-level windows belonging
// to this UI thread, never another instance or a foreground window in another app.
unsafe extern "system" fn find_main(hwnd: HWND, data: LPARAM) -> BOOL {
    let mut title = [0u16; 32];
    // SAFETY: hwnd is valid for this callback; the slice bounds the UTF-16 write.
    let n = unsafe { GetWindowTextW(hwnd, &mut title) };
    if n == 10 && title[..10].iter().copied().eq("WinLaunchR".encode_utf16()) {
        // SAFETY: data points to our stack slot throughout synchronous enumeration.
        unsafe { *(data.0 as *mut HWND) = hwnd };
        return BOOL(0);
    }
    BOOL(1)
}

pub fn main_window() -> Option<HWND> {
    let mut hwnd = HWND::default();
    // SAFETY: callback and stack slot outlive the call. Early stop returns false too.
    unsafe {
        let _ = EnumThreadWindows(
            GetCurrentThreadId(),
            Some(find_main),
            LPARAM(ptr::addr_of_mut!(hwnd) as isize),
        );
    }
    (!hwnd.0.is_null()).then_some(hwnd)
}

unsafe extern "system" fn raise_dialog_window(hwnd: HWND, data: LPARAM) -> BOOL {
    // The worker thread also owns a hidden helper window. Skip it and raise only the visible
    // common-dialog window; otherwise the hidden owner could consume the enumeration first.
    if unsafe { !IsWindowVisible(hwnd).as_bool() } {
        return BOOL(1);
    }
    // The CPUI file dialog is created on a worker thread. Make that dialog topmost while the
    // launcher itself is topmost, otherwise the launcher can remain visually above it.
    unsafe {
        let _ = SetWindowPos(
            hwnd,
            Some(HWND_TOPMOST),
            0,
            0,
            0,
            0,
            SWP_NOMOVE | SWP_NOSIZE,
        );
        let _ = SetForegroundWindow(hwnd);
        *(data.0 as *mut bool) = true;
    }
    BOOL(0)
}

pub fn raise_file_dialog_owner(hwnd: HWND) -> bool {
    let name: Vec<u16> = "CpuiFileDialogThread\0".encode_utf16().collect();
    // SAFETY: the property is owned by our window and the callback only handles this synchronous
    // enumeration. It is harmless when the dialog thread has not created its window yet.
    let thread = unsafe { GetPropW(hwnd, windows::core::PCWSTR(name.as_ptr())).0 as usize as u32 };
    if thread == 0 {
        return false;
    }
    let mut raised = false;
    unsafe {
        let _ = EnumThreadWindows(
            thread,
            Some(raise_dialog_window),
            LPARAM(std::ptr::addr_of_mut!(raised) as isize),
        );
    }
    raised
}

pub fn normalize_borderless(hwnd: HWND) {
    // CPUI requests decorations=false, but native frame bits can remain after creation.
    // Remove them explicitly and refresh the non-client area on the UI thread.
    // SAFETY: hwnd is our top-level window and all calls run on its UI thread.
    unsafe {
        let style = GetWindowLongPtrW(hwnd, GWL_STYLE);
        let remove =
            (WS_CAPTION.0 | WS_THICKFRAME.0 | WS_SYSMENU.0 | WS_MINIMIZEBOX.0 | WS_MAXIMIZEBOX.0)
                as isize;
        let next = (style & !remove) | WS_POPUP.0 as isize;
        let exstyle = GetWindowLongPtrW(hwnd, windows::Win32::UI::WindowsAndMessaging::GWL_EXSTYLE);
        let ex_remove =
            (WS_EX_DLGMODALFRAME.0 | WS_EX_CLIENTEDGE.0 | WS_EX_STATICEDGE.0 | WS_EX_WINDOWEDGE.0)
                as isize;
        let next_exstyle = exstyle & !ex_remove;
        let _ = SetWindowLongPtrW(hwnd, GWL_STYLE, next);
        let _ = SetWindowLongPtrW(
            hwnd,
            windows::Win32::UI::WindowsAndMessaging::GWL_EXSTYLE,
            next_exstyle,
        );
        // Always send FRAMECHANGED: a modal common dialog can make Windows recalculate
        // the non-client area without changing the style bits themselves.
        let _ = SetWindowPos(
            hwnd,
            None,
            0,
            0,
            0,
            0,
            SWP_FRAMECHANGED
                | SWP_NOACTIVATE
                | SWP_NOOWNERZORDER
                | SWP_NOZORDER
                | windows::Win32::UI::WindowsAndMessaging::SWP_NOMOVE
                | windows::Win32::UI::WindowsAndMessaging::SWP_NOSIZE,
        );
    }
}

/// Called on the UI thread at startup and activation, never from a polling loop.
pub fn fit_to_cursor() -> bool {
    let Some(hwnd) = main_window() else {
        return false;
    };
    normalize_borderless(hwnd);
    let mut cursor = POINT::default();
    // SAFETY: all out-pointers are initialized writable stack values. The window is
    // ours and the monitor is queried afresh in the window thread's DPI context.
    let monitor = unsafe {
        if GetCursorPos(&mut cursor).is_ok() {
            MonitorFromPoint(cursor, MONITOR_DEFAULTTONEAREST)
        } else {
            MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST)
        }
    };
    let mut info = MONITORINFO {
        cbSize: size_of::<MONITORINFO>() as u32,
        ..Default::default()
    };
    // SAFETY: info has the required size. Never substitute rcMonitor on failure.
    if !unsafe { GetMonitorInfoW(monitor, &mut info) }.as_bool() {
        return false;
    }
    let Some(area) = Bounds::from_rect(info.rcWork) else {
        return false;
    };
    // A cross-monitor move can synchronously trigger WM_DPICHANGED. Check the
    // resulting rectangle and correct it once; never resize continuously.
    for attempt in 0..=2 {
        let mut current = RECT::default();
        // SAFETY: valid UI-thread HWND and writable RECT; no Z-order or activation change.
        unsafe {
            if GetWindowRect(hwnd, &mut current).is_ok() && Bounds::from_rect(current) == Some(area)
            {
                return true;
            }
            if attempt == 2
                || SetWindowPos(
                    hwnd,
                    None,
                    area.x,
                    area.y,
                    area.width,
                    area.height,
                    SWP_NOACTIVATE | SWP_NOZORDER | SWP_NOOWNERZORDER,
                )
                .is_err()
            {
                return false;
            }
        }
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn honors_taskbar_insets_on_any_edge_and_negative_origins() {
        for (l, t, r, b, width, height) in [
            (0, 0, 1920, 1032, 1920, 1032),
            (-1872, 0, 0, 1080, 1872, 1080),
            (-1920, -1032, 0, 0, 1920, 1032),
            (0, 0, 1872, 1080, 1872, 1080),
            (0, 48, 2560, 1440, 2560, 1392),
        ] {
            assert_eq!(
                Bounds::from_rect(RECT {
                    left: l,
                    top: t,
                    right: r,
                    bottom: b
                }),
                Some(Bounds {
                    x: l,
                    y: t,
                    width,
                    height
                })
            );
        }
    }
    #[test]
    fn rejects_invalid_work_area() {
        assert!(Bounds::from_rect(RECT::default()).is_none());
        assert!(
            Bounds::from_rect(RECT {
                left: i32::MIN,
                right: i32::MAX,
                top: 0,
                bottom: 1
            })
            .is_none()
        );
        assert!(
            Bounds::from_rect(RECT {
                left: 40,
                right: 10,
                top: 0,
                bottom: 200
            })
            .is_none()
        );
    }
}
