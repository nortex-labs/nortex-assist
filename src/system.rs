//! Windows itself: the sound level, screen brightness, battery, power, switching to a program's
//! window, and the list of apps from the Start menu (Store apps have no shortcut files).

use std::sync::{Mutex, OnceLock};
use windows::Win32::Foundation::{HWND, LPARAM};
use windows::Win32::Media::Audio::Endpoints::IAudioEndpointVolume;
use windows::Win32::Media::Audio::{eConsole, eRender, IMMDeviceEnumerator, MMDeviceEnumerator};
use windows::Win32::System::Com::{CoCreateInstance, CoInitializeEx, CoUninitialize, CLSCTX_ALL, COINIT_MULTITHREADED};
/// The computer's own disks: letter, free and whole size in GB.
pub fn free_space() -> Vec<(String, u64, u64)> {
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetLogicalDrives() -> u32;
        fn GetDriveTypeW(root: *const u16) -> u32;
        fn GetDiskFreeSpaceExW(root: *const u16, free: *mut u64, all: *mut u64, any: *mut u64) -> i32;
    }
    let have = unsafe { GetLogicalDrives() };
    (0..26u32)
        .filter(|i| have & (1 << i) != 0)
        .filter_map(|i| {
            let letter = (b'A' + i as u8) as char;
            let root: Vec<u16> = format!("{letter}:\\\0").encode_utf16().collect();
            let (mut free, mut all) = (0u64, 0u64);
            // 3: a fixed disk
            unsafe {
                if GetDriveTypeW(root.as_ptr()) != 3 || GetDiskFreeSpaceExW(root.as_ptr(), &mut free, &mut all, std::ptr::null_mut()) == 0 {
                    return None;
                }
            }
            Some((format!("{letter}:"), free >> 30, all >> 30))
        })
        .collect()
}

use windows::Win32::UI::WindowsAndMessaging::{EnumWindows, IsIconic, IsWindowVisible, ShowWindow, SW_RESTORE};

const NO_WINDOW: u32 = 0x0800_0000;

/// COM on a thread of its own: the UI thread has its own kind of it.
fn on_com_thread<T: Send + 'static>(f: impl FnOnce() -> Option<T> + Send + 'static) -> Option<T> {
    std::thread::spawn(move || unsafe {
        let inited = CoInitializeEx(None, COINIT_MULTITHREADED).is_ok();
        let r = f();
        if inited {
            CoUninitialize();
        }
        r
    })
    .join()
    .ok()
    .flatten()
}

fn endpoint() -> Option<IAudioEndpointVolume> {
    unsafe {
        let devices: IMMDeviceEnumerator = CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL).ok()?;
        let speaker = devices.GetDefaultAudioEndpoint(eRender, eConsole).ok()?;
        speaker.Activate(CLSCTX_ALL, None).ok()
    }
}

static SOUND_AT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
/// The speakers' level is watched while the listening is on (`watch_output` / `stop_watch_output`).
static SOUND_WANTED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
static SOUND_RUNNING: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

fn now_ms() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis() as u64).unwrap_or(0)
}

/// Starts a thread (one at most) that notes when the speakers last played something.
pub fn watch_output() {
    use std::sync::atomic::Ordering::SeqCst;
    SOUND_WANTED.store(true, SeqCst);
    if SOUND_RUNNING.swap(true, SeqCst) {
        return;
    }
    std::thread::spawn(|| unsafe {
        use windows::Win32::Media::Audio::Endpoints::IAudioMeterInformation;
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        let meter = || -> Option<IAudioMeterInformation> {
            let devices: IMMDeviceEnumerator = CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL).ok()?;
            let speaker = devices.GetDefaultAudioEndpoint(eRender, eConsole).ok()?;
            speaker.Activate(CLSCTX_ALL, None).ok()
        };
        let mut m = meter();
        let mut n = 0u32;
        loop {
            while SOUND_WANTED.load(SeqCst) {
                std::thread::sleep(std::time::Duration::from_millis(150));
                n += 1;
                // the default speakers may change (headphones): look again every 10 s
                if n % 66 == 0 || m.is_none() {
                    m = meter();
                }
                if let Some(peak) = m.as_ref().and_then(|m| m.GetPeakValue().ok()) {
                    if peak > 0.02 {
                        SOUND_AT.store(now_ms(), std::sync::atomic::Ordering::Relaxed);
                    }
                }
            }
            SOUND_RUNNING.store(false, SeqCst);
            // switched on again just as this one was leaving: go on watching
            if !SOUND_WANTED.load(SeqCst) || SOUND_RUNNING.swap(true, SeqCst) {
                return;
            }
        }
    });
}

/// The listening is off: the speakers are not watched any more.
pub fn stop_watch_output() {
    SOUND_WANTED.store(false, std::sync::atomic::Ordering::SeqCst);
}

/// The speakers played something within the last `ms` (music, a video): the microphone hears it too.
pub fn output_recent(ms: u64) -> bool {
    // the checks say themselves when something plays: what the user listens to meanwhile is not theirs
    if cfg!(feature = "lab") {
        #[cfg(feature = "lab")]
        return crate::lab::PLAYING.load(std::sync::atomic::Ordering::SeqCst);
    }
    let at = SOUND_AT.load(std::sync::atomic::Ordering::Relaxed);
    at != 0 && now_ms().saturating_sub(at) < ms
}

/// The sound level in percent.
pub fn volume() -> Option<u8> {
    on_com_thread(|| unsafe { endpoint()?.GetMasterVolumeLevelScalar().ok().map(|v| (v * 100.0).round() as u8) })
}

/// Sets the level (and turns the sound on: "громкость 30" means to hear it).
pub fn set_volume(percent: u8) -> Option<u8> {
    let p = percent.min(100);
    on_com_thread(move || unsafe {
        let e = endpoint()?;
        e.SetMasterVolumeLevelScalar(p as f32 / 100.0, std::ptr::null()).ok()?;
        if p > 0 {
            let _ = e.SetMute(false, std::ptr::null());
        }
        Some(p)
    })
}

/// Laptop screens only (an external monitor does not take it from Windows).
pub fn brightness(set: Option<u8>, by: i32) {
    let value = match set {
        Some(v) => v.min(100).to_string(),
        None => format!("[Math]::Max(0,[Math]::Min(100,(Get-CimInstance -Namespace root/WMI -ClassName WmiMonitorBrightness).CurrentBrightness + ({by})))"),
    };
    let script = format!(
        "$v = {value}; Get-CimInstance -Namespace root/WMI -ClassName WmiMonitorBrightnessMethods | Invoke-CimMethod -MethodName WmiSetBrightness -Arguments @{{Timeout=1; Brightness=[byte]$v}}"
    );
    use std::os::windows::process::CommandExt;
    let _ = std::process::Command::new("powershell").args(["-NoProfile", "-NonInteractive", "-Command", &script]).creation_flags(NO_WINDOW).spawn();
}

pub fn battery() -> String {
    use windows::Win32::System::Power::{GetSystemPowerStatus, SYSTEM_POWER_STATUS};
    let mut s = SYSTEM_POWER_STATUS::default();
    if unsafe { GetSystemPowerStatus(&mut s) }.is_err() || s.BatteryLifePercent > 100 {
        return "Батареи нет — компьютер работает от сети".into();
    }
    let charging = if s.ACLineStatus == 1 { ", заряжается" } else { "" };
    format!("Заряд {}%{charging}", s.BatteryLifePercent)
}

/// 0 shut down, 1 restart, 2 sleep, 3 sign out.
pub fn power(kind: u8) {
    use std::os::windows::process::CommandExt;
    if kind == 2 {
        unsafe {
            let _ = windows::Win32::System::Power::SetSuspendState(false, false, false);
        }
        return;
    }
    let arg = match kind {
        0 => "/s",
        1 => "/r",
        _ => "/l",
    };
    let mut args = vec![arg];
    if kind != 3 {
        args.extend(["/t", "0"]);
    }
    let _ = std::process::Command::new("shutdown").args(args).creation_flags(NO_WINDOW).spawn();
}

/// The visible top-level windows with their programs and captions.
pub fn windows() -> Vec<(isize, String, String)> {
    let mut found: Vec<HWND> = Vec::new();
    unsafe extern "system" fn each(h: HWND, lp: LPARAM) -> windows::core::BOOL {
        let list = unsafe { &mut *(lp.0 as *mut Vec<HWND>) };
        if unsafe { IsWindowVisible(h) }.as_bool() {
            list.push(h);
        }
        windows::core::BOOL(1)
    }
    unsafe {
        let _ = EnumWindows(Some(each), LPARAM(&mut found as *mut _ as isize));
    }
    // the checks see only their own windows: "закрой браузер" must not find the user's
    #[cfg(feature = "lab")]
    found.retain(|h| !crate::lab::strange(h.0 as isize));
    found
        .into_iter()
        .map(|h| {
            let h = h.0 as isize;
            (h, crate::native::process_name(h), crate::wintext::title(h))
        })
        // the desktop itself and the keyboard panel are windows too, but not anyone's program
        .filter(|(_, exe, title)| !title.trim().is_empty() && title != "Program Manager" && exe != "textinputhost.exe")
        .collect()
}

/// Brings a program's window to the front; false when it is not open.
pub fn focus(exes: &[String], spoken: &str) -> bool {
    let own = std::env::current_exe().ok().and_then(|p| p.file_name().map(|n| n.to_string_lossy().to_lowercase())).unwrap_or_default();
    let said = crate::command::normalize(spoken);
    let sound = crate::command::skeleton(&said);
    let hit = windows().into_iter().filter(|(_, exe, _)| *exe != own && (exe != "explorer.exe" || exes.iter().any(|e| e == "explorer"))).find(|(_, exe, title)| {
        let exe = exe.trim_end_matches(".exe");
        let t = crate::command::normalize(title);
        exes.iter().any(|e| exe == e || (e.len() > 4 && exe.contains(e.as_str())))
            || (said.chars().count() >= 3 && t.contains(&said))
            || (sound.len() >= 3 && crate::command::skeleton(&t).contains(&sound))
    });
    let Some((h, ..)) = hit else { return false };
    unsafe {
        if IsIconic(HWND(h as _)).as_bool() {
            let _ = ShowWindow(HWND(h as _), SW_RESTORE);
        }
    }
    crate::native::focus_window(h);
    true
}

static START_APPS: OnceLock<Mutex<Vec<(String, String)>>> = OnceLock::new();

/// Reads the Start menu's app list once, in the background (PowerShell takes about a second): at the
/// first voice command, not at every start of Windows.
pub fn load_start_apps() {
    static ONCE: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
    if ONCE.swap(true, std::sync::atomic::Ordering::SeqCst) {
        return;
    }
    std::thread::spawn(|| {
        use std::os::windows::process::CommandExt;
        let script = "[Console]::OutputEncoding=[Text.Encoding]::UTF8; Get-StartApps | Select-Object Name,AppID | ConvertTo-Json -Compress";
        let out = std::process::Command::new("powershell").args(["-NoProfile", "-NonInteractive", "-Command", script]).creation_flags(NO_WINDOW).output();
        let list: Vec<(String, String)> = out
            .ok()
            .and_then(|o| serde_json::from_slice::<serde_json::Value>(&o.stdout).ok())
            .and_then(|v| v.as_array().cloned())
            .unwrap_or_default()
            .iter()
            .filter_map(|a| Some((a["Name"].as_str()?.to_string(), a["AppID"].as_str()?.to_string())))
            .collect();
        let _ = START_APPS.set(Mutex::new(list));
    });
}

/// An app from the Start menu whose name fits the spoken one: its "shell:AppsFolder" address.
pub fn start_app(spoken: &str) -> Option<String> {
    let list = START_APPS.get()?.lock().ok()?;
    let names: Vec<std::path::PathBuf> = list.iter().map(|(n, _)| std::path::PathBuf::from(format!("{}.lnk", n.replace(['\\', '/', ':'], " ")))).collect();
    let hit = crate::command::best_match(spoken, &names)?;
    let i = names.iter().position(|n| n == hit)?;
    Some(format!("shell:AppsFolder\\{}", list[i].1))
}

#[cfg(test)]
mod tests {
    /// Reads the sound level, the battery and the Start menu apps (nothing is changed).
    #[test]
    #[ignore]
    fn live_read() {
        println!("volume {:?}, {}", super::volume(), super::battery());
        super::load_start_apps();
        std::thread::sleep(std::time::Duration::from_secs(6));
        println!("start apps: {:?}", super::START_APPS.get().map(|l| l.lock().unwrap().len()));
        for name in ["калькулятор", "телеграм", "дота 2", "steam", "блокнот", "unity hub"] {
            println!("{name} -> {:?}", super::start_app(name));
        }
        println!("windows: {:?}", super::windows().iter().map(|w| (&w.1, &w.2)).take(12).collect::<Vec<_>>());
    }
}
