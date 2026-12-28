//! Thin Win32 helpers: synthesised Ctrl+C, window focus, native drag/resize, monitor work area,
//! single-instance mutex and autostart registry entry.

use std::ffi::c_void;
use std::time::Duration;
use windows::core::w;
use windows::Win32::Foundation::{CloseHandle, GetLastError, COLORREF, ERROR_ALREADY_EXISTS, HANDLE, HWND, LPARAM, LRESULT, POINT, WPARAM};
use windows::Win32::UI::Shell::{DefSubclassProc, SetWindowSubclass};
use windows::Win32::Graphics::Gdi::{
    BitBlt, CreateCompatibleBitmap, CreateCompatibleDC, DeleteDC, DeleteObject, GetDC, GetDIBits, GetMonitorInfoW, MonitorFromPoint,
    MonitorFromWindow, ReleaseDC, SelectObject, BITMAPINFO, BITMAPINFOHEADER, BI_RGB, CAPTUREBLT, DIB_RGB_COLORS, MONITORINFO,
    MONITOR_DEFAULTTONEAREST, MONITOR_DEFAULTTOPRIMARY, SRCCOPY,
};
use windows::Win32::System::Threading::{AttachThreadInput, CreateMutexW, GetCurrentProcess, GetCurrentThreadId, SetProcessWorkingSetSize};
use windows::Win32::UI::Input::KeyboardAndMouse::{GetAsyncKeyState, keybd_event, KEYBD_EVENT_FLAGS, KEYEVENTF_KEYUP};
use windows::Win32::Foundation::RECT;
use windows::Win32::UI::WindowsAndMessaging::{
    BringWindowToTop, GetCursorPos, GetForegroundWindow, GetWindowLongPtrW, GetWindowRect, GetWindowThreadProcessId, SetForegroundWindow,
    SetLayeredWindowAttributes, SetWindowLongPtrW, SetWindowPos, GWL_EXSTYLE, LWA_ALPHA, SC_KEYMENU, SWP_NOACTIVATE, SWP_NOZORDER, WM_SYSCOMMAND, WS_EX_LAYERED,
    WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW,
};

const VK_CONTROL: u8 = 0x11;
const VK_MENU: u8 = 0x12;
const VK_C: u8 = 0x43;
const VK_UNASSIGNED: u8 = 0x87;

fn hwnd(h: isize) -> HWND {
    HWND(h as *mut c_void)
}

/// A hidden copy of the checks: it must not touch the user's windows, so its keys, clicks and
/// openings go nowhere. Never so in a program given to anybody.
pub fn dry() -> bool {
    #[cfg(feature = "lab")]
    return crate::lab::dry();
    #[cfg(not(feature = "lab"))]
    false
}

/// In the checks: what is in front belongs to the user, keys must not go there.
pub fn not_ours() -> bool {
    #[cfg(feature = "lab")]
    if dry() || crate::lab::strange(foreground()) {
        crate::logging::trace("  СТЕНД: впереди чужое окно, не трогаю");
        return true;
    }
    false
}

/// The same for a click: the window under the point.
pub fn not_ours_at(_x: i32, _y: i32) -> bool {
    #[cfg(feature = "lab")]
    if dry() || crate::lab::strange(unsafe { windows::Win32::UI::WindowsAndMessaging::WindowFromPoint(POINT { x: _x, y: _y }) }.0 as isize) {
        crate::logging::trace("  СТЕНД: под мышью чужое окно, не трогаю");
        return true;
    }
    false
}

fn key(vk: u8, up: bool) {
    // the two keys of `focus_window` say nothing to any window
    if dry() || (!up && vk != VK_MENU && vk != VK_UNASSIGNED && not_ours()) {
        return;
    }
    unsafe { keybd_event(vk, 0, if up { KEYEVENTF_KEYUP } else { KEYBD_EVENT_FLAGS(0) }, 0) }
}

/// Wait until the hotkey modifiers are released, then ask the foreground window to copy its selection.
/// Terminals (and editors with a built-in terminal) get Ctrl+Insert: there Ctrl+C without a
/// selection stops the running command. Everything else gets the usual Ctrl+C.
pub fn copy_selection() -> bool {
    let held = || [0x10, 0x11, 0x12, 0x5B, 0x5C].iter().any(|&v| unsafe { GetAsyncKeyState(v) } < 0);
    let mut waited = 0;
    while waited < 4000 && held() {
        std::thread::sleep(Duration::from_millis(10));
        waited += 10;
    }
    if held() {
        return false;
    }
    let fg = foreground();
    let (class, exe) = (window_class(fg), process_name(fg));
    if is_terminal(&class, &exe) {
        key(VK_CONTROL, false);
        key_ext(VK_INSERT, false);
        key_ext(VK_INSERT, true);
        key(VK_CONTROL, true);
    } else {
        key(VK_CONTROL, false);
        key(VK_C, false);
        key(VK_C, true);
        key(VK_CONTROL, true);
    }
    true
}

const VK_INSERT: u8 = 0x2D;

/// Insert is an "extended" key: without the flag some programs read it as keypad 0.
fn key_ext(vk: u8, up: bool) {
    if dry() || (!up && not_ours()) {
        return;
    }
    use windows::Win32::UI::Input::KeyboardAndMouse::{MapVirtualKeyW, KEYEVENTF_EXTENDEDKEY, MAPVK_VK_TO_VSC};
    unsafe {
        let scan = MapVirtualKeyW(vk as u32, MAPVK_VK_TO_VSC) as u8;
        let flags = if up { KEYEVENTF_KEYUP | KEYEVENTF_EXTENDEDKEY } else { KEYEVENTF_EXTENDEDKEY };
        keybd_event(vk, scan, flags, 0)
    }
}

/// A window where Ctrl+C means "interrupt": consoles, terminal apps, code editors with a terminal panel.
pub fn is_terminal(class: &str, exe: &str) -> bool {
    const CLASSES: [&str; 6] = ["ConsoleWindowClass", "CASCADIA_HOSTING_WINDOW_CLASS", "mintty", "PuTTY", "VirtualConsoleClass", "org.wezfurlong.wezterm"];
    const EXES: [&str; 22] = [
        "windowsterminal.exe", "wt.exe", "conhost.exe", "openconsole.exe", "cmd.exe", "powershell.exe", "pwsh.exe", "mintty.exe",
        "putty.exe", "kitty.exe", "conemu64.exe", "conemu.exe", "alacritty.exe", "wezterm-gui.exe", "tabby.exe", "hyper.exe",
        "warp.exe", "code.exe", "code - insiders.exe", "cursor.exe", "windsurf.exe", "vscodium.exe",
    ];
    CLASSES.iter().any(|c| class.eq_ignore_ascii_case(c)) || EXES.iter().any(|e| exe.eq_ignore_ascii_case(e))
}

/// The blinking text cursor of the window (old programs have the system's own): its place.
pub fn caret_in(h: isize) -> Option<(i32, i32, i32, i32)> {
    use windows::Win32::Graphics::Gdi::ClientToScreen;
    use windows::Win32::UI::WindowsAndMessaging::{GetGUIThreadInfo, GUITHREADINFO};
    unsafe {
        let mut info = GUITHREADINFO { cbSize: size_of::<GUITHREADINFO>() as u32, ..Default::default() };
        GetGUIThreadInfo(GetWindowThreadProcessId(hwnd(h), None), &mut info).ok()?;
        let r = info.rcCaret;
        if info.hwndCaret.0.is_null() || r.bottom - r.top < 4 {
            return None;
        }
        let mut p = POINT { x: r.left, y: r.top };
        ClientToScreen(info.hwndCaret, &mut p).ok().ok()?;
        Some((p.x, p.y + (r.bottom - r.top) / 2, r.right - r.left, r.bottom - r.top))
    }
}

pub fn window_class(h: isize) -> String {
    use windows::Win32::UI::WindowsAndMessaging::GetClassNameW;
    let mut buf = [0u16; 256];
    let n = unsafe { GetClassNameW(hwnd(h), &mut buf) };
    String::from_utf16_lossy(&buf[..n.max(0) as usize])
}

/// A game on the whole screen (or another full-screen program that is not a browser or a video
/// player): its file name. Windows itself says "a full-screen program runs"; video in a browser
/// on the whole screen does not count — "пауза" must still work there.
pub fn fullscreen_game() -> Option<String> {
    use windows::Win32::UI::Shell::{SHQueryUserNotificationState, QUNS_BUSY, QUNS_PRESENTATION_MODE, QUNS_RUNNING_D3D_FULL_SCREEN};
    let state = unsafe { SHQueryUserNotificationState() }.ok()?;
    if state != QUNS_BUSY && state != QUNS_RUNNING_D3D_FULL_SCREEN && state != QUNS_PRESENTATION_MODE {
        return None;
    }
    let exe = process_name(foreground()).to_lowercase();
    // full screen, but work or watching, not a game: the voice keeps listening there
    const NOT_GAMES: [&str; 40] = [
        "msedge", "chrome", "firefox", "opera", "brave", "browser", "vivaldi", "yandex", "vlc", "mpc-hc", "mpc-be", "potplayer", "wmplayer", "video.ui",
        "microsoft.media.player", "mediaplayer", "obs64", "powerpnt", "nortex", "explorer", "applicationframehost", "telegram", "code", "cursor", "devenv",
        "unity", "rider", "pycharm", "idea64", "discord", "spotify", "zoom", "teams", "slack", "winword", "excel", "acrobat", "sumatrapdf", "notepad",
        "windowsterminal",
    ];
    (!exe.is_empty() && !NOT_GAMES.iter().any(|n| exe.contains(n))).then_some(exe)
}

/// File name of the program that owns the window, e.g. "code.exe".
pub fn process_name(h: isize) -> String {
    use windows::Win32::System::Threading::{OpenProcess, QueryFullProcessImageNameW, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION};
    unsafe {
        let mut pid = 0u32;
        GetWindowThreadProcessId(hwnd(h), Some(&mut pid));
        if pid == 0 {
            return String::new();
        }
        let Ok(p) = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) else { return String::new() };
        let mut buf = [0u16; 1024];
        let mut len = buf.len() as u32;
        let ok = QueryFullProcessImageNameW(p, PROCESS_NAME_WIN32, windows::core::PWSTR(buf.as_mut_ptr()), &mut len).is_ok();
        let _ = CloseHandle(p);
        if !ok {
            return String::new();
        }
        let full = String::from_utf16_lossy(&buf[..len as usize]);
        full.rsplit('\\').next().unwrap_or("").to_lowercase()
    }
}

/// Everything in the clipboard, format by format, so that it can be put back exactly
/// (copied files, formatted text, pictures — not only plain text).
pub struct ClipboardCopy(Vec<(u32, Vec<u8>)>);

/// Changes every time anything is put into the clipboard.
pub fn clipboard_seq() -> u32 {
    unsafe { windows::Win32::System::DataExchange::GetClipboardSequenceNumber() }
}

fn open_clipboard() -> bool {
    use windows::Win32::System::DataExchange::OpenClipboard;
    for _ in 0..25 {
        if unsafe { OpenClipboard(None) }.is_ok() {
            return true;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    false
}

/// Formats that are not plain memory blocks (GDI handles) or that point into another program's
/// objects: Windows rebuilds the useful ones (a bitmap from the DIB) by itself.
fn skip_format(f: u32, name: &str) -> bool {
    matches!(f, 2 | 3 | 9 | 14 | 0x80 | 0x82 | 0x83 | 0x8E) || (0x200..=0x3FF).contains(&f) || name == "DataObject" || name == "Ole Private Data"
}

fn format_name(f: u32) -> String {
    use windows::Win32::System::DataExchange::GetClipboardFormatNameW;
    let mut buf = [0u16; 128];
    let n = unsafe { GetClipboardFormatNameW(f, &mut buf) };
    String::from_utf16_lossy(&buf[..n.max(0) as usize])
}

pub fn clipboard_save() -> ClipboardCopy {
    use windows::Win32::Foundation::HGLOBAL;
    use windows::Win32::System::DataExchange::{CloseClipboard, EnumClipboardFormats, GetClipboardData};
    use windows::Win32::System::Memory::{GlobalLock, GlobalSize, GlobalUnlock};
    let mut out = Vec::new();
    if !open_clipboard() {
        return ClipboardCopy(out);
    }
    unsafe {
        let mut total = 0usize;
        let mut f = EnumClipboardFormats(0);
        while f != 0 {
            if !skip_format(f, &format_name(f)) {
                if let Ok(h) = GetClipboardData(f) {
                    let g = HGLOBAL(h.0);
                    let p = GlobalLock(g) as *const u8;
                    if !p.is_null() {
                        let n = GlobalSize(g);
                        if n > 0 && total + n <= 300 << 20 {
                            out.push((f, std::slice::from_raw_parts(p, n).to_vec()));
                            total += n;
                        }
                        let _ = GlobalUnlock(g);
                    }
                }
            }
            f = EnumClipboardFormats(f);
        }
        let _ = CloseClipboard();
    }
    ClipboardCopy(out)
}

pub fn clipboard_restore(c: &ClipboardCopy) {
    use windows::Win32::Foundation::HANDLE;
    use windows::Win32::System::DataExchange::{CloseClipboard, EmptyClipboard, SetClipboardData};
    use windows::Win32::Foundation::GlobalFree;
    use windows::Win32::System::Memory::{GlobalAlloc, GlobalLock, GlobalUnlock, GMEM_MOVEABLE};
    if !open_clipboard() {
        return;
    }
    unsafe {
        let _ = EmptyClipboard();
        for (f, bytes) in &c.0 {
            let Ok(g) = GlobalAlloc(GMEM_MOVEABLE, bytes.len()) else { continue };
            let p = GlobalLock(g) as *mut u8;
            if p.is_null() {
                let _ = GlobalFree(Some(g));
                continue;
            }
            std::ptr::copy_nonoverlapping(bytes.as_ptr(), p, bytes.len());
            let _ = GlobalUnlock(g);
            // on success the clipboard owns the memory
            if SetClipboardData(*f, Some(HANDLE(g.0))).is_err() {
                let _ = GlobalFree(Some(g));
            }
        }
        let _ = CloseClipboard();
    }
}

/// A tap on an unassigned key stops the foreground app from opening its menu bar when Alt is released.
pub fn suppress_alt_menu() {
    key(VK_UNASSIGNED, false);
    key(VK_UNASSIGNED, true);
}

/// A started program (Claude Code) ends together with this one, even when this one crashes or is
/// killed: it is put into a job that Windows closes with our process.
pub fn die_with_us(child: &std::process::Child) {
    use std::os::windows::io::AsRawHandle;
    use windows::Win32::System::JobObjects::{
        AssignProcessToJobObject, CreateJobObjectW, JobObjectExtendedLimitInformation, SetInformationJobObject, JOBOBJECT_EXTENDED_LIMIT_INFORMATION,
        JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
    };
    static JOB: std::sync::OnceLock<isize> = std::sync::OnceLock::new();
    let job = *JOB.get_or_init(|| unsafe {
        let Ok(job) = CreateJobObjectW(None, None) else { return 0 };
        let mut info = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
        info.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
        let _ = SetInformationJobObject(job, JobObjectExtendedLimitInformation, &info as *const _ as *const _, std::mem::size_of_val(&info) as u32);
        job.0 as isize // kept open for the whole run: closing it would end the programs in it
    });
    if job != 0 {
        unsafe {
            let _ = AssignProcessToJobObject(HANDLE(job as _), HANDLE(child.as_raw_handle() as _));
        }
    }
}

pub fn foreground() -> isize {
    unsafe { GetForegroundWindow().0 as isize }
}

pub fn focus_window(h: isize) {
    unsafe {
        let foreground_thread = GetWindowThreadProcessId(GetForegroundWindow(), None);
        let me = GetCurrentThreadId();
        let _ = AttachThreadInput(me, foreground_thread, true);
        // Any key input lifts Windows' foreground lock. A bare Alt tap would also put the window into
        // menu mode, which freezes its drawing until the next click, so a dummy key goes in between.
        key(VK_MENU, false);
        key(VK_UNASSIGNED, false);
        key(VK_UNASSIGNED, true);
        key(VK_MENU, true);
        if windows::Win32::UI::WindowsAndMessaging::IsIconic(hwnd(h)).as_bool() {
            let _ = windows::Win32::UI::WindowsAndMessaging::ShowWindow(hwnd(h), windows::Win32::UI::WindowsAndMessaging::SW_RESTORE);
        }
        let _ = BringWindowToTop(hwnd(h));
        let _ = SetForegroundWindow(hwnd(h));
        let _ = AttachThreadInput(me, foreground_thread, false);
    }
}

/// Cursor position in physical screen pixels.
pub fn cursor_pos() -> (i32, i32) {
    let mut p = POINT::default();
    unsafe {
        let _ = GetCursorPos(&mut p);
    }
    (p.x, p.y)
}

/// The window takes the whole monitor, the taskbar too: it is over the full screen already.
pub fn covers_monitor(h: isize) -> bool {
    window_rect(h).is_some_and(|(x, y, w, ht)| (x, y, w as i32, ht as i32) == monitor_at(x + w as i32 / 2, y + ht as i32 / 2))
}

/// Window rectangle (x, y, w, h) in physical pixels.
/// A window's top left corner kept on the screens (all monitors together), at least half of it seen.
pub fn clamp_to_screen(x: i32, y: i32, w: u32, h: u32) -> (i32, i32) {
    use windows::Win32::UI::WindowsAndMessaging::{GetSystemMetrics, SM_CXVIRTUALSCREEN, SM_CYVIRTUALSCREEN, SM_XVIRTUALSCREEN, SM_YVIRTUALSCREEN};
    let (vx, vy, vw, vh) = unsafe { (GetSystemMetrics(SM_XVIRTUALSCREEN), GetSystemMetrics(SM_YVIRTUALSCREEN), GetSystemMetrics(SM_CXVIRTUALSCREEN), GetSystemMetrics(SM_CYVIRTUALSCREEN)) };
    if vw <= 0 || vh <= 0 {
        return (x, y);
    }
    let (hw, hh) = (w as i32 / 2, h as i32 / 2);
    (x.clamp(vx - hw, (vx + vw - hw).max(vx - hw)), y.clamp(vy, (vy + vh - hh).max(vy)))
}

pub fn window_rect(h: isize) -> Option<(i32, i32, u32, u32)> {
    let mut r = RECT::default();
    unsafe { GetWindowRect(hwnd(h), &mut r).ok()? };
    Some((r.left, r.top, (r.right - r.left).max(0) as u32, (r.bottom - r.top).max(0) as u32))
}

/// Moves and resizes the window in physical pixels, bypassing toolkit scale-factor conversions.
pub fn set_window_rect(h: isize, x: i32, y: i32, w: u32, ht: u32) {
    unsafe {
        let _ = SetWindowPos(hwnd(h), None, x, y, w as i32, ht as i32, SWP_NOZORDER | SWP_NOACTIVATE);
    }
}

/// Work area (x, y, w, h) of the monitor under the window, or the primary monitor.
pub fn work_area(h: Option<isize>) -> (i32, i32, i32, i32) {
    unsafe {
        let mon = match h {
            Some(h) => MonitorFromWindow(hwnd(h), MONITOR_DEFAULTTONEAREST),
            None => MonitorFromPoint(POINT { x: 0, y: 0 }, MONITOR_DEFAULTTOPRIMARY),
        };
        let mut mi = MONITORINFO { cbSize: std::mem::size_of::<MONITORINFO>() as u32, ..Default::default() };
        if GetMonitorInfoW(mon, &mut mi).as_bool() {
            let r = mi.rcWork;
            (r.left, r.top, r.right - r.left, r.bottom - r.top)
        } else {
            (0, 0, 1280, 720)
        }
    }
}

/// Work area (x, y, w, h) of the monitor that contains the point (or the nearest one).
/// The whole screen (with the taskbar) at a point.
pub fn monitor_at(x: i32, y: i32) -> (i32, i32, i32, i32) {
    unsafe {
        let mon = MonitorFromPoint(POINT { x, y }, MONITOR_DEFAULTTONEAREST);
        let mut mi = MONITORINFO { cbSize: std::mem::size_of::<MONITORINFO>() as u32, ..Default::default() };
        if GetMonitorInfoW(mon, &mut mi).as_bool() {
            let r = mi.rcMonitor;
            (r.left, r.top, r.right - r.left, r.bottom - r.top)
        } else {
            work_area(None)
        }
    }
}

pub fn work_area_at(x: i32, y: i32) -> (i32, i32, i32, i32) {
    unsafe {
        let mon = MonitorFromPoint(POINT { x, y }, MONITOR_DEFAULTTONEAREST);
        let mut mi = MONITORINFO { cbSize: std::mem::size_of::<MONITORINFO>() as u32, ..Default::default() };
        if GetMonitorInfoW(mon, &mut mi).as_bool() {
            let r = mi.rcWork;
            (r.left, r.top, r.right - r.left, r.bottom - r.top)
        } else {
            work_area(None)
        }
    }
}

/// Releasing Alt on one of our windows would put it into Windows' "menu mode", in which it stops
/// redrawing until the next click (the app looks frozen). Our windows have no menu, so it is switched off.
pub fn block_menu_mode(h: isize) {
    unsafe extern "system" fn proc(h: HWND, msg: u32, wp: WPARAM, lp: LPARAM, _id: usize, _data: usize) -> LRESULT {
        if msg == WM_SYSCOMMAND && (wp.0 & 0xFFF0) == SC_KEYMENU as usize {
            return LRESULT(0);
        }
        unsafe { DefSubclassProc(h, msg, wp, lp) }
    }
    unsafe {
        let _ = SetWindowSubclass(hwnd(h), Some(proc), 0x4E58, 0);
    }
}

/// Opacity of the whole window as one picture (0..1), applied by Windows. Unlike per-element
/// opacity, darker parts such as the input field do not end up less transparent than the rest.
/// The toolkit resets the window's extended style when it is shown, so this is applied after each show.
pub fn set_window_alpha(h: isize, alpha: f32) {
    unsafe {
        let cur = GetWindowLongPtrW(hwnd(h), GWL_EXSTYLE) as u32;
        if cur & WS_EX_LAYERED.0 == 0 {
            SetWindowLongPtrW(hwnd(h), GWL_EXSTYLE, (cur | WS_EX_LAYERED.0) as isize);
        }
        let a = (alpha.clamp(0.0, 1.0) * 255.0).round() as u8;
        let _ = SetLayeredWindowAttributes(hwnd(h), COLORREF(0), a, LWA_ALPHA);
    }
}

/// One of the assistant's little windows: never takes the focus, is not in Alt+Tab (a mascot was
/// found there, as if it was a program), lets the clicks through when asked to. Windows' styles are
/// written anew by the window library on every show, so this is called again and again.
pub fn overlay_style(h: isize, through: bool) {
    use windows::Win32::UI::WindowsAndMessaging::{WS_EX_APPWINDOW, WS_EX_TRANSPARENT};
    unsafe {
        let cur = GetWindowLongPtrW(hwnd(h), GWL_EXSTYLE) as u32;
        let mut next = (cur | WS_EX_NOACTIVATE.0 | WS_EX_TOOLWINDOW.0) & !WS_EX_APPWINDOW.0;
        if through {
            next |= WS_EX_LAYERED.0 | WS_EX_TRANSPARENT.0;
        }
        if next != cur {
            SetWindowLongPtrW(hwnd(h), GWL_EXSTYLE, next as isize);
        }
    }
}

/// Over all the other windows, those that are always on top too: the one raised last wins.
pub fn raise(h: isize) {
    use windows::Win32::UI::WindowsAndMessaging::{HWND_TOPMOST, SWP_NOMOVE, SWP_NOOWNERZORDER, SWP_NOSIZE};
    unsafe {
        let _ = SetWindowPos(hwnd(h), Some(HWND_TOPMOST), 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_NOOWNERZORDER);
    }
}

/// Not on top of everything any more, or something of another program lies over it (over one of
/// `spots`, when only those places of it matter).
pub fn covered(h: isize, spots: Option<&[(i32, i32, i32, i32)]>) -> bool {
    unsafe { GetWindowLongPtrW(hwnd(h), GWL_EXSTYLE) as u32 & 0x8 == 0 || !over(h, spots).is_empty() }
}

/// Where the assistant's own little windows are (the card, the mascot, crosses), not the big
/// see-through ones for drawings: (left, top, right, bottom).
pub fn own_small_windows() -> Vec<(i32, i32, i32, i32)> {
    use windows::core::BOOL;
    use windows::Win32::UI::WindowsAndMessaging::{EnumWindows, IsWindowVisible};
    unsafe extern "system" fn each(h: HWND, lp: LPARAM) -> BOOL {
        let list = unsafe { &mut *(lp.0 as *mut Vec<isize>) };
        let mut pid = 0u32;
        unsafe { GetWindowThreadProcessId(h, Some(&mut pid)) };
        // a tool window that never takes the keyboard: an overlay, not the settings
        if pid == std::process::id() && unsafe { IsWindowVisible(h) }.as_bool() && unsafe { GetWindowLongPtrW(h, GWL_EXSTYLE) } as u32 & 0x0800_0080 == 0x0800_0080 {
            list.push(h.0 as isize);
        }
        BOOL(1)
    }
    let mut found: Vec<isize> = Vec::new();
    let _ = unsafe { EnumWindows(Some(each), LPARAM(&mut found as *mut _ as isize)) };
    found.into_iter().filter_map(window_rect).filter(|r| r.2 < 1200 && r.3 < 700).map(|(x, y, w, h)| (x - 2, y - 2, x + w as i32 + 2, y + h as i32 + 2)).collect()
}

#[cfg(feature = "lab")]
pub fn windows_over(h: isize, spots: Option<&[(i32, i32, i32, i32)]>) -> Vec<String> {
    over(h, spots).into_iter().map(|o| format!("{} «{}» {}", window_class(o), crate::wintext::title(o), process_name(o))).collect()
}

/// Windows of other programs that lie over ours where it is: from the nearest one up.
fn over(h: isize, spots: Option<&[(i32, i32, i32, i32)]>) -> Vec<isize> {
    use windows::Win32::Graphics::Dwm::{DwmGetWindowAttribute, DWMWA_CLOAKED};
    use windows::Win32::UI::WindowsAndMessaging::{GetWindow, IsIconic, IsWindowVisible, GW_HWNDPREV};
    let mut out = Vec::new();
    let Some((x, y, w, ht)) = window_rect(h) else { return out };
    let whole = [(x, y, x + w as i32, y + ht as i32)];
    let spots = spots.unwrap_or(&whole);
    let mut me = 0u32;
    unsafe { GetWindowThreadProcessId(hwnd(h), Some(&mut me)) };
    let mut cur = hwnd(h);
    for _ in 0..500 {
        let Ok(up) = (unsafe { GetWindow(cur, GW_HWNDPREV) }) else { break };
        if up.0.is_null() {
            break;
        }
        cur = up;
        let mut pid = 0u32;
        unsafe { GetWindowThreadProcessId(up, Some(&mut pid)) };
        if pid == me || !unsafe { IsWindowVisible(up) }.as_bool() || unsafe { IsIconic(up) }.as_bool() {
            continue;
        }
        let mut cloaked = 0u32;
        let _ = unsafe { DwmGetWindowAttribute(up, DWMWA_CLOAKED, &mut cloaked as *mut u32 as *mut c_void, 4) };
        // see-through ones (drawings of other programs, a cursor's trail) do not hide anything
        if cloaked != 0 || unsafe { GetWindowLongPtrW(up, GWL_EXSTYLE) } as u32 & 0x20 != 0 {
            continue;
        }
        let Some((ox, oy, ow, oh)) = window_rect(up.0 as isize) else { continue };
        // the shell's own specks (a pixel in the corner) hide nothing either
        if ow > 2 && oh > 2 && spots.iter().any(|&(l, t, r, b)| ox < r && l < ox + ow as i32 && oy < b && t < oy + oh as i32) {
            out.push(up.0 as isize);
        }
    }
    out
}

#[cfg(feature = "lab")]
pub fn ex_style(h: isize) -> u32 {
    unsafe { GetWindowLongPtrW(hwnd(h), GWL_EXSTYLE) as u32 }
}

#[cfg(feature = "lab")]
pub fn really_visible(h: isize) -> bool {
    unsafe { windows::Win32::UI::WindowsAndMessaging::IsWindowVisible(hwnd(h)) }.as_bool()
}

/// Debug: the window's extended style, and whether the window found under its middle is itself.
#[cfg(debug_assertions)]
pub fn debug_hit(h: isize) -> (u32, String) {
    use windows::Win32::UI::WindowsAndMessaging::{GetAncestor, WindowFromPoint, GA_ROOT};
    unsafe {
        let s = GetWindowLongPtrW(hwnd(h), GWL_EXSTYLE) as u32;
        let mut r = RECT::default();
        let _ = GetWindowRect(hwnd(h), &mut r);
        let w = GetAncestor(WindowFromPoint(POINT { x: (r.left + r.right) / 2, y: (r.top + r.bottom) / 2 }), GA_ROOT);
        let who = if w.0 as isize == h { "the drawing itself (clicks blocked)".to_string() } else { format!("another window «{}»", crate::wintext::title(w.0 as isize)) };
        (s, format!("{who}, rect {},{} {}x{}", r.left, r.top, r.right - r.left, r.bottom - r.top))
    }
}

/// Makes the window show up without becoming the foreground window (so a game keeps its focus).
pub fn set_no_activate(h: isize, enabled: bool) {
    unsafe {
        let cur = GetWindowLongPtrW(hwnd(h), GWL_EXSTYLE) as u32;
        let next = if enabled { (cur | WS_EX_NOACTIVATE.0) & !WS_EX_TOOLWINDOW.0 } else { cur & !WS_EX_NOACTIVATE.0 & !WS_EX_TOOLWINDOW.0 };
        SetWindowLongPtrW(hwnd(h), GWL_EXSTYLE, next as isize);
    }
}

/// Captures the whole monitor under the cursor (physical pixels) as RGBA. No window is shown for it,
/// so a full-screen game is not minimised. Exclusive-fullscreen games may come back black.
pub fn capture_cursor_monitor() -> Option<(u32, u32, Vec<u8>)> {
    capture_cursor_monitor_rect().map(|(_, _, w, h, px)| (w, h, px))
}

/// Same as `capture_cursor_monitor`, plus where that monitor is: (x, y, w, h, RGBA).
pub fn capture_cursor_monitor_rect() -> Option<(i32, i32, u32, u32, Vec<u8>)> {
    unsafe {
        let mut p = POINT::default();
        GetCursorPos(&mut p).ok()?;
        let mon = MonitorFromPoint(p, MONITOR_DEFAULTTONEAREST);
        let mut mi = MONITORINFO { cbSize: std::mem::size_of::<MONITORINFO>() as u32, ..Default::default() };
        if !GetMonitorInfoW(mon, &mut mi).as_bool() {
            return None;
        }
        let r = mi.rcMonitor;
        let (w, h) = (r.right - r.left, r.bottom - r.top);
        if w <= 0 || h <= 0 {
            return None;
        }
        let screen = GetDC(None);
        let mem = CreateCompatibleDC(Some(screen));
        let bmp = CreateCompatibleBitmap(screen, w, h);
        let old = SelectObject(mem, bmp.into());
        let copied = BitBlt(mem, 0, 0, w, h, Some(screen), r.left, r.top, SRCCOPY | CAPTUREBLT).is_ok();
        let mut pixels = vec![0u8; (w as usize) * (h as usize) * 4];
        let mut info = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: w,
                biHeight: -h, // top-down
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };
        let lines = if copied { GetDIBits(mem, bmp, 0, h as u32, Some(pixels.as_mut_ptr() as *mut c_void), &mut info, DIB_RGB_COLORS) } else { 0 };
        SelectObject(mem, old);
        let _ = DeleteObject(bmp.into());
        let _ = DeleteDC(mem);
        ReleaseDC(None, screen);
        if lines == 0 {
            return None;
        }
        for px in pixels.chunks_exact_mut(4) {
            px.swap(0, 2); // BGRA -> RGBA
            px[3] = 255;
        }
        Some((r.left, r.top, w as u32, h as u32, pixels))
    }
}

/// Is the screen dark there? A few rows of pixels are enough to tell.
pub fn screen_is_dark(x: i32, y: i32, w: i32, h: i32) -> Option<bool> {
    use windows::Win32::Graphics::Gdi::{SetStretchBltMode, StretchBlt, HALFTONE};
    const N: i32 = 16;
    unsafe {
        let screen = GetDC(None);
        let mem = CreateCompatibleDC(Some(screen));
        let bmp = CreateCompatibleBitmap(screen, N, N);
        let old = SelectObject(mem, bmp.into());
        SetStretchBltMode(mem, HALFTONE);
        let ok = StretchBlt(mem, 0, 0, N, N, Some(screen), x, y, w.max(1), h.max(1), SRCCOPY).as_bool();
        let mut px = [0u8; (N * N * 4) as usize];
        let mut info = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: N,
                biHeight: -N,
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };
        let lines = if ok { GetDIBits(mem, bmp, 0, N as u32, Some(px.as_mut_ptr() as *mut c_void), &mut info, DIB_RGB_COLORS) } else { 0 };
        SelectObject(mem, old);
        let _ = DeleteObject(bmp.into());
        let _ = DeleteDC(mem);
        ReleaseDC(None, screen);
        if lines == 0 {
            return None;
        }
        // the middle value: our own letters over the page do not change it
        let mut lum: Vec<u32> = px.chunks_exact(4).map(|p| (p[0] as u32 * 11 + p[1] as u32 * 59 + p[2] as u32 * 30) / 100).collect();
        lum.sort_unstable();
        Some(lum[lum.len() / 2] < 128)
    }
}

/// Moves the process's pages out of its working set, so an idle app holds almost no RAM.
pub fn trim_memory() {
    unsafe {
        let _ = SetProcessWorkingSetSize(GetCurrentProcess(), usize::MAX, usize::MAX);
    }
}

/// Returns false if another instance already holds the mutex.
pub fn acquire_single_instance() -> bool {
    // test copies with their own data folder run next to the user's copy
    #[cfg(debug_assertions)]
    if std::env::var("NORTEX_DATA_DIR").is_ok() {
        return true;
    }
    // the lab's copies differ by their ports (one more next to the user's own test copy)
    #[cfg(feature = "lab")]
    if std::env::var("NORTEX_LAB_PORT").is_ok() {
        return true;
    }
    unsafe {
        #[cfg(feature = "personal")]
        let name = w!("Local\\NortexAssistPersonal");
        #[cfg(all(feature = "test-copy", not(feature = "personal")))]
        let name = w!("Local\\NortexAssistTestCopy");
        #[cfg(not(feature = "test-copy"))]
        let name = w!("Local\\NortexAssistSingleton");
        match CreateMutexW(None, true, name) {
            Ok(handle) => {
                if GetLastError() == ERROR_ALREADY_EXISTS {
                    // let go of it, so the name disappears once the other instance exits (see the update restart)
                    let _ = CloseHandle(handle);
                    false
                } else {
                    true // the handle is intentionally kept for the process lifetime
                }
            }
            Err(_) => true,
        }
    }
}

/// Personal copy: whether its autostart entry exists (the installer can add it).
#[cfg(feature = "personal")]
pub fn autostart_on() -> bool {
    use winreg::{enums::HKEY_CURRENT_USER, RegKey};
    RegKey::predef(HKEY_CURRENT_USER)
        .open_subkey(r"Software\Microsoft\Windows\CurrentVersion\Run")
        .and_then(|k| k.get_value::<String, _>("NortexAssistPersonal"))
        .is_ok()
}

pub fn set_autostart(enabled: bool) -> Result<(), String> {
    // the test copy must not touch the autostart entry of the installed program
    // (the personal copy has an entry of its own)
    if cfg!(all(feature = "test-copy", not(feature = "personal"))) {
        let _ = enabled;
        return Ok(());
    }
    use winreg::{enums::HKEY_CURRENT_USER, RegKey};
    const RUN: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
    const NAME: &str = if cfg!(feature = "personal") { "NortexAssistPersonal" } else { "NortexAssist" };
    let (key, _) = RegKey::predef(HKEY_CURRENT_USER).create_subkey(RUN).map_err(|e| e.to_string())?;
    if enabled {
        let exe = std::env::current_exe().map_err(|e| e.to_string())?;
        key.set_value(NAME, &format!("\"{}\"", exe.display())).map_err(|e| e.to_string())
    } else {
        let _ = key.delete_value(NAME);
        Ok(())
    }
}

/// Windows 11 hides a new tray icon under the arrow. Takes ours out of there, by the clock; false: Windows
/// has no record of the icon yet (or keeps none, Windows 10). Only the record of this very program.
pub fn tray_by_the_clock() -> bool {
    use winreg::{enums::{HKEY_CURRENT_USER, KEY_READ, KEY_WRITE}, RegKey};
    let Ok(exe) = std::env::current_exe() else { return false };
    let exe = exe.display().to_string();
    let Ok(all) = RegKey::predef(HKEY_CURRENT_USER).open_subkey(r"Control Panel\NotifyIconSettings") else { return false };
    let ours = all.enum_keys().flatten().filter_map(|k| all.open_subkey_with_flags(k, KEY_READ | KEY_WRITE).ok());
    ours.filter(|k| k.get_value::<String, _>("ExecutablePath").is_ok_and(|p| p.eq_ignore_ascii_case(&exe))).filter(|k| k.set_value("IsPromoted", &1u32).is_ok()).count() > 0
}

pub fn open_url(url: &str) {
    use std::os::windows::process::CommandExt;
    let _ = std::process::Command::new("rundll32").args(["url.dll,FileProtocolHandler", url]).creation_flags(0x0800_0000).spawn();
}

/// The system "open" dialog for files (several can be picked) or for a folder. Blocks until it is
/// closed, so call it from a helper thread. `owner` keeps the dialog on top of our window.
pub fn pick_paths(folder: bool, owner: isize) -> Vec<std::path::PathBuf> {
    use windows::Win32::System::Com::{CoCreateInstance, CoInitializeEx, CoTaskMemFree, CoUninitialize, CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED};
    use windows::Win32::UI::Shell::{FileOpenDialog, IFileOpenDialog, FOS_ALLOWMULTISELECT, FOS_FORCEFILESYSTEM, FOS_PICKFOLDERS, SIGDN_FILESYSPATH};
    let mut out = Vec::new();
    unsafe {
        let inited = CoInitializeEx(None, COINIT_APARTMENTTHREADED).is_ok();
        let mut run = || -> windows::core::Result<()> {
            let dlg: IFileOpenDialog = CoCreateInstance(&FileOpenDialog, None, CLSCTX_INPROC_SERVER)?;
            let mut opts = dlg.GetOptions()? | FOS_ALLOWMULTISELECT | FOS_FORCEFILESYSTEM;
            if folder {
                opts |= FOS_PICKFOLDERS;
            }
            dlg.SetOptions(opts)?;
            let title = if folder { crate::i18n::tr("Выберите папку с файлами") } else { crate::i18n::tr("Выберите файлы") };
            let wide: Vec<u16> = title.encode_utf16().chain(std::iter::once(0)).collect();
            dlg.SetTitle(windows::core::PCWSTR(wide.as_ptr()))?;
            dlg.Show(Some(hwnd(owner)))?; // Err when the user cancels
            let items = dlg.GetResults()?;
            for i in 0..items.GetCount()? {
                let name = items.GetItemAt(i)?.GetDisplayName(SIGDN_FILESYSPATH)?;
                out.push(std::path::PathBuf::from(name.to_string()?));
                CoTaskMemFree(Some(name.0 as *const c_void));
            }
            Ok(())
        };
        let _ = run();
        if inited {
            CoUninitialize();
        }
    }
    out
}

/// Runs a cmd.exe script that outlives this process (hidden window); used to finish uninstalling.
pub fn run_detached(script: &str) {
    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    const DETACHED_PROCESS: u32 = 0x0000_0008;
    let _ = std::process::Command::new("cmd")
        .raw_arg(format!("/d /s /c \"{script}\""))
        .creation_flags(CREATE_NO_WINDOW | DETACHED_PROCESS)
        .spawn();
}

/// Windows' own "app mode" colour (Settings → Personalisation → Colours): true for dark.
pub fn windows_dark() -> bool {
    use winreg::{enums::HKEY_CURRENT_USER, RegKey};
    RegKey::predef(HKEY_CURRENT_USER)
        .open_subkey(r"Software\Microsoft\Windows\CurrentVersion\Themes\Personalize")
        .and_then(|k| k.get_value::<u32, _>("AppsUseLightTheme"))
        .map(|light| light == 0)
        .unwrap_or(true)
}

/// True when the Windows display language is English (any country).
pub fn windows_english() -> bool {
    let id = unsafe { windows::Win32::Globalization::GetUserDefaultUILanguage() };
    id & 0x3ff == 0x09
}

/// Code editors copy the whole current line on Ctrl+C when nothing is selected. They mark such a
/// copy in the clipboard: VS Code (and other Electron editors) with `"isFromEmptySelection":true`
/// in its editor data, Visual Studio with an extra format. Call right after the copy.
pub fn clipboard_is_line_copy() -> bool {
    use windows::Win32::System::DataExchange::{CloseClipboard, GetClipboardData, IsClipboardFormatAvailable, OpenClipboard, RegisterClipboardFormatW};
    use windows::Win32::System::Memory::{GlobalLock, GlobalSize, GlobalUnlock};
    use windows::Win32::Foundation::HGLOBAL;
    unsafe {
        let fmt = |name: &str| {
            let wide: Vec<u16> = name.encode_utf16().chain(std::iter::once(0)).collect();
            RegisterClipboardFormatW(windows::core::PCWSTR(wide.as_ptr()))
        };
        for vs in ["MSDEVLineSelect", "VisualStudioEditorOperationsLineCutCopyClipboardTag"] {
            if IsClipboardFormatAvailable(fmt(vs)).is_ok() {
                return true;
            }
        }
        let editor_formats = [fmt("vscode-editor-data"), fmt("Chromium Web Custom MIME Data Format")];
        let mut opened = false;
        for _ in 0..10 {
            if OpenClipboard(None).is_ok() {
                opened = true;
                break;
            }
            std::thread::sleep(Duration::from_millis(15));
        }
        if !opened {
            return false;
        }
        let mut found = false;
        for f in editor_formats {
            if f == 0 || IsClipboardFormatAvailable(f).is_err() {
                continue;
            }
            let Ok(h) = GetClipboardData(f) else { continue };
            let g = HGLOBAL(h.0);
            let p = GlobalLock(g) as *const u8;
            if p.is_null() {
                continue;
            }
            let n = GlobalSize(g).min(1 << 20);
            let bytes = std::slice::from_raw_parts(p, n);
            found = has_empty_selection_flag(bytes);
            let _ = GlobalUnlock(g);
            if found {
                break;
            }
        }
        let _ = CloseClipboard();
        found
    }
}

/// Looks for `"isFromEmptySelection":true` written as UTF-8 or UTF-16 (Chromium keeps custom
/// clipboard types as UTF-16).
fn has_empty_selection_flag(bytes: &[u8]) -> bool {
    let utf8: String = String::from_utf8_lossy(bytes).chars().filter(|c| !c.is_whitespace() && *c != '\0').collect();
    if utf8.contains("\"isFromEmptySelection\":true") {
        return true;
    }
    let units: Vec<u16> = bytes.chunks_exact(2).map(|c| u16::from_le_bytes([c[0], c[1]])).collect();
    let utf16: String = String::from_utf16_lossy(&units).chars().filter(|c| !c.is_whitespace()).collect();
    utf16.contains("\"isFromEmptySelection\":true")
}

#[cfg(test)]
mod tests {
    #[test]
    fn line_copy_flag() {
        let json = r#"{"version":1,"isFromEmptySelection": true,"mode":"rust"}"#;
        assert!(super::has_empty_selection_flag(json.as_bytes()));
        let wide: Vec<u8> = json.encode_utf16().flat_map(|u| u.to_le_bytes()).collect();
        assert!(super::has_empty_selection_flag(&wide));
        assert!(!super::has_empty_selection_flag(br#"{"isFromEmptySelection":false}"#));
    }
}

/// Is the numeric-keypad digit `d` held down right now? (The toolkit reports keypad digits like
/// the ones above the letters, so the hotkey field asks Windows.)
pub fn numpad_down(d: u32) -> bool {
    d <= 9 && unsafe { GetAsyncKeyState(0x60 + d as i32) } < 0
}

#[cfg(test)]
mod game_live {
    /// A full-screen window is noticed; a browser on the whole screen is not a game.
    /// `cargo test fullscreen_live -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn fullscreen_live() {
        use windows::Win32::UI::Shell::SHQueryUserNotificationState;
        println!("now: {:?}, game {:?}", unsafe { SHQueryUserNotificationState() }, super::fullscreen_game());
        crate::study::close_test_edge();
        let dir = std::env::temp_dir().join("nortex-quiz-edge-chrome");
        let chrome = std::path::PathBuf::from(std::env::var("LOCALAPPDATA").unwrap()).join(r"Google\Chrome\Application\chrome.exe");
        let mut child = std::process::Command::new(chrome)
            .args(["--disable-sync", "--no-first-run", "--no-default-browser-check", "--kiosk", "about:blank"])
            .arg(format!("--user-data-dir={}", dir.display()))
            .spawn()
            .unwrap();
        std::thread::sleep(std::time::Duration::from_secs(4));
        let state = unsafe { SHQueryUserNotificationState() };
        let game = super::fullscreen_game();
        println!("chrome on the whole screen: {state:?}, game {game:?}");
        let _ = child.kill();
        crate::study::close_test_edge();
        assert!(game.is_none());
    }
}

