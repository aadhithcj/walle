use crate::hotkeys::HotkeyAction;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::ffi::OsString;
use std::os::windows::ffi::{OsStrExt, OsStringExt};
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Once;
use windows::core::{w, GUID, HSTRING, PCWSTR, PWSTR};
use windows::Win32::Foundation::{
    GetLastError, BOOL, ERROR_ALREADY_EXISTS, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM,
};
use windows::Win32::Graphics::Gdi::{
    EnumDisplayMonitors, GetMonitorInfoW, ScreenToClient, HBRUSH, HDC, HMONITOR,
    MONITORINFOEXW,
};
use windows::Win32::System::Com::{
    CoCreateInstance, CoInitializeEx, CoUninitialize, CLSCTX_ALL, COINIT_APARTMENTTHREADED,
    COINIT_MULTITHREADED,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Power::{
    GetSystemPowerStatus, RegisterPowerSettingNotification, POWERBROADCAST_SETTING,
    SYSTEM_POWER_STATUS,
};
use windows::Win32::System::ProcessStatus::{GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS};
use windows::Win32::System::Registry::{
    RegDeleteValueW, RegOpenKeyExW, RegQueryValueExW, RegSetValueExW, HKEY_CURRENT_USER,
    KEY_QUERY_VALUE, KEY_SET_VALUE, REG_DWORD, REG_SZ,
};
use windows::Win32::System::RemoteDesktop::{
    WTSRegisterSessionNotification, NOTIFY_FOR_THIS_SESSION,
};
use windows::Win32::System::StationsAndDesktops::{
    CloseDesktop, OpenInputDesktop, DESKTOP_CONTROL_FLAGS, DESKTOP_SWITCHDESKTOP,
};
use windows::Win32::System::SystemInformation::GetLocalTime;
use windows::Win32::System::Threading::{
    CreateMutexW, GetCurrentProcessId, OpenProcess, QueryFullProcessImageNameW, PROCESS_NAME_WIN32,
    PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_VM_READ,
};
use windows::Win32::UI::Accessibility::{SetWinEventHook, HWINEVENTHOOK};
use windows::Win32::UI::HiDpi::{
    SetThreadDpiAwarenessContext, DPI_AWARENESS_CONTEXT, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2,
};
use windows::Win32::UI::Shell::{DesktopWallpaper, IDesktopWallpaper};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, EnumWindows, FindWindowExW,
    FindWindowW, GetForegroundWindow, GetMessageW, GetParent,
    GetWindowThreadProcessId, IsWindow, PostMessageW, RegisterClassW, SendMessageTimeoutW,
    SetWindowPos, ShowWindow, SystemParametersInfoW, TranslateMessage,
    DEVICE_NOTIFY_WINDOW_HANDLE, EVENT_SYSTEM_FOREGROUND,
    EVENT_SYSTEM_MINIMIZEEND, EVENT_SYSTEM_MINIMIZESTART, EVENT_SYSTEM_MOVESIZEEND,
    EVENT_SYSTEM_SWITCHEND, EVENT_SYSTEM_SWITCHSTART, HTTRANSPARENT, HWND_MESSAGE, HWND_TOP,
    MA_NOACTIVATE, MSG, PBT_POWERSETTINGCHANGE, SMTO_ABORTIFHUNG, SMTO_NORMAL, SPIF_SENDCHANGE,
    SPIF_UPDATEINIFILE, SPI_SETDESKWALLPAPER, SWP_HIDEWINDOW, SWP_NOACTIVATE, SWP_NOMOVE,
    SWP_NOSIZE, SWP_SHOWWINDOW, SW_HIDE, SW_SHOW, WINEVENT_OUTOFCONTEXT, WINEVENT_SKIPOWNPROCESS,
    WM_APP, WM_ERASEBKGND, WM_HOTKEY, WM_MOUSEACTIVATE, WM_NCHITTEST, WM_POWERBROADCAST,
    WM_SETTINGCHANGE, WM_WTSSESSION_CHANGE, WNDCLASSW, WS_CHILD, WS_CLIPCHILDREN, WS_CLIPSIBLINGS,
    WS_DISABLED, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_VISIBLE,
};

struct DpiContextGuard(DPI_AWARENESS_CONTEXT);

impl DpiContextGuard {
    pub fn per_monitor_v2() -> Self {
        let prev = unsafe { SetThreadDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2) };
        Self(prev)
    }
}

impl Drop for DpiContextGuard {
    fn drop(&mut self) {
        if !self.0 .0.is_null() {
            unsafe {
                let _ = SetThreadDpiAwarenessContext(self.0);
            }
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MonitorInfo {
    pub id: String,
    pub label: String,
    pub left: i32,
    pub top: i32,
    pub width: i32,
    pub height: i32,
    pub is_primary: bool,
    pub hmonitor: isize,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct PowerState {
    pub on_battery: bool,
    pub battery_percent: Option<u8>,
    pub battery_saver: bool,
}

static DISPLAY_POWER_OFF: AtomicBool = AtomicBool::new(false);

pub fn display_power_is_off() -> bool {
    DISPLAY_POWER_OFF.load(Ordering::Relaxed)
}

/// Returns true when the Windows workstation is locked (input desktop blocked OR LockApp foreground).
pub fn is_session_locked() -> bool {
    unsafe {
        match OpenInputDesktop(DESKTOP_CONTROL_FLAGS(0), false, DESKTOP_SWITCHDESKTOP) {
            Ok(desk) => {
                let _ = CloseDesktop(desk);
            }
            Err(_) => return true,
        }
        let fg = GetForegroundWindow();
        if !fg.0.is_null() {
            let mut pid = 0u32;
            GetWindowThreadProcessId(fg, Some(&mut pid));
            if pid != 0 {
                if let Ok(handle) = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) {
                    let mut buf = [0u16; 512];
                    let mut len = buf.len() as u32;
                    let ok = QueryFullProcessImageNameW(
                        handle,
                        PROCESS_NAME_WIN32,
                        PWSTR(buf.as_mut_ptr()),
                        &mut len,
                    )
                    .is_ok();
                    let _ = windows::Win32::Foundation::CloseHandle(handle);
                    if ok && len > 0 {
                        let full = String::from_utf16_lossy(&buf[..len as usize]);
                        if Path::new(&full)
                            .file_name()
                            .and_then(|n| n.to_str())
                            .is_some_and(|n| n.eq_ignore_ascii_case("LockApp.exe"))
                        {
                            return true;
                        }
                    }
                }
            }
        }
    }
    false
}

/// Reads Windows Personalize theme preference (true = Light theme, false = Dark theme).
pub fn system_uses_light_theme() -> bool {
    unsafe {
        let mut hkey = windows::Win32::System::Registry::HKEY::default();
        let subkey = w!(r"Software\Microsoft\Windows\CurrentVersion\Themes\Personalize");
        if RegOpenKeyExW(HKEY_CURRENT_USER, subkey, 0, KEY_QUERY_VALUE, &mut hkey).is_err() {
            return false;
        }
        for val_name in [w!("AppsUseLightTheme"), w!("SystemUsesLightTheme")] {
            let mut val_type = REG_DWORD;
            let mut val_data = 0u32;
            let mut data_len = std::mem::size_of::<u32>() as u32;
            let ok = RegQueryValueExW(
                hkey,
                val_name,
                None,
                Some(&mut val_type),
                Some(&mut val_data as *mut u32 as *mut u8),
                Some(&mut data_len),
            )
            .is_ok();
            if ok && val_type == REG_DWORD {
                let _ = windows::Win32::System::Registry::RegCloseKey(hkey);
                return val_data != 0;
            }
        }
        let _ = windows::Win32::System::Registry::RegCloseKey(hkey);
    }
    false
}

pub fn local_hour_minute() -> (u8, u8) {
    let st = unsafe { GetLocalTime() };
    ((st.wHour % 24) as u8, (st.wMinute % 60) as u8)
}

pub fn virtual_screen_monitor_info(monitors: &[MonitorInfo]) -> Option<MonitorInfo> {
    if monitors.is_empty() {
        return None;
    }
    let min_l = monitors.iter().map(|m| m.left).min().unwrap_or(0);
    let min_t = monitors.iter().map(|m| m.top).min().unwrap_or(0);
    let max_r = monitors.iter().map(|m| m.left + m.width).max().unwrap_or(1920);
    let max_b = monitors.iter().map(|m| m.top + m.height).max().unwrap_or(1080);
    Some(MonitorInfo {
        id: "__SPAN__".to_string(),
        label: "SPAN · ALL DISPLAYS".to_string(),
        left: min_l,
        top: min_t,
        width: (max_r - min_l).max(1),
        height: (max_b - min_t).max(1),
        is_primary: true,
        hmonitor: 0,
    })
}

fn to_wide_null(s: &str) -> Vec<u16> {
    std::ffi::OsStr::new(s)
        .encode_wide()
        .chain(std::iter::once(0))
        .collect()
}

fn from_wide_slice(slice: &[u16]) -> String {
    let end = slice.iter().position(|&c| c == 0).unwrap_or(slice.len());
    OsString::from_wide(&slice[..end])
        .to_string_lossy()
        .to_string()
}

pub fn enumerate_monitors() -> Vec<MonitorInfo> {
    let _dpi = DpiContextGuard::per_monitor_v2();
    unsafe extern "system" fn enum_proc(
        hmon: HMONITOR,
        _hdc: HDC,
        _rect: *mut RECT,
        data: LPARAM,
    ) -> BOOL {
        let list = &mut *(data.0 as *mut Vec<MonitorInfo>);
        let mut info = MONITORINFOEXW::default();
        info.monitorInfo.cbSize = std::mem::size_of::<MONITORINFOEXW>() as u32;
        if GetMonitorInfoW(hmon, &mut info as *mut _ as *mut _).as_bool() {
            let rc = info.monitorInfo.rcMonitor;
            let device = from_wide_slice(&info.szDevice);
            let is_primary = (info.monitorInfo.dwFlags & 1) != 0;
            list.push(MonitorInfo {
                id: device,
                label: String::new(),
                left: rc.left,
                top: rc.top,
                width: (rc.right - rc.left).max(1),
                height: (rc.bottom - rc.top).max(1),
                is_primary,
                hmonitor: hmon.0 as isize,
            });
        }
        BOOL(1)
    }

    let mut monitors: Vec<MonitorInfo> = Vec::new();
    unsafe {
        let _ = EnumDisplayMonitors(
            HDC::default(),
            None,
            Some(enum_proc),
            LPARAM(&mut monitors as *mut _ as isize),
        );
    }

    monitors.sort_by(|a, b| {
        b.is_primary
            .cmp(&a.is_primary)
            .then(a.left.cmp(&b.left))
            .then(a.top.cmp(&b.top))
    });

    for (idx, m) in monitors.iter_mut().enumerate() {
        m.label = if m.is_primary {
            format!("DISPLAY {} · PRIMARY", idx + 1)
        } else {
            format!("DISPLAY {}", idx + 1)
        };
    }

    monitors
}

pub fn get_power_state() -> PowerState {
    let mut sps = SYSTEM_POWER_STATUS::default();
    unsafe {
        if GetSystemPowerStatus(&mut sps).is_ok() {
            let on_battery = sps.ACLineStatus == 0;
            let battery_percent = if sps.BatteryLifePercent <= 100 {
                Some(sps.BatteryLifePercent)
            } else {
                None
            };
            let battery_saver = (sps.SystemStatusFlag & 1) != 0;
            return PowerState {
                on_battery,
                battery_percent,
                battery_saver,
            };
        }
    }
    PowerState::default()
}

pub fn get_process_working_set_mb(pid: u32) -> f64 {
    unsafe {
        if let Ok(handle) = OpenProcess(
            PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_VM_READ,
            false,
            pid,
        ) {
            let mut pmc = PROCESS_MEMORY_COUNTERS::default();
            pmc.cb = std::mem::size_of::<PROCESS_MEMORY_COUNTERS>() as u32;
            let ok = GetProcessMemoryInfo(handle, &mut pmc, pmc.cb).is_ok();
            let _ = windows::Win32::Foundation::CloseHandle(handle);
            if ok {
                return (pmc.WorkingSetSize as f64) / (1024.0 * 1024.0);
            }
        }
    }
    0.0
}

pub fn current_process_working_set_mb() -> f64 {
    let pid = unsafe { GetCurrentProcessId() };
    get_process_working_set_mb(pid)
}

pub struct DesktopHostTarget {
    pub parent: HWND,
    pub insert_after: HWND,
}

pub fn resolve_desktop_host() -> Option<DesktopHostTarget> {
    unsafe {
        let progman = FindWindowW(w!("Progman"), None).ok()?;
        let mut _res = 0usize;
        let _ = SendMessageTimeoutW(
            progman,
            0x052C,
            WPARAM(0x0D),
            LPARAM(0x01),
            SMTO_NORMAL | SMTO_ABORTIFHUNG,
            1000,
            Some(&mut _res),
        );
        let _ = SendMessageTimeoutW(
            progman,
            0x052C,
            WPARAM(0),
            LPARAM(0),
            SMTO_NORMAL | SMTO_ABORTIFHUNG,
            1000,
            Some(&mut _res),
        );

        struct SearchState {
            worker_w: HWND,
            def_view: HWND,
        }

        unsafe extern "system" fn enum_top(hwnd: HWND, lparam: LPARAM) -> BOOL {
            let state = &mut *(lparam.0 as *mut SearchState);
            if let Ok(def_view) = FindWindowExW(hwnd, HWND::default(), w!("SHELLDLL_DefView"), None)
            {
                if !def_view.0.is_null() {
                    state.def_view = def_view;
                    if let Ok(worker) = FindWindowExW(HWND::default(), hwnd, w!("WorkerW"), None) {
                        if !worker.0.is_null() {
                            state.worker_w = worker;
                            return BOOL(0);
                        }
                    }
                }
            }
            BOOL(1)
        }

        let mut state = SearchState {
            worker_w: HWND::default(),
            def_view: HWND::default(),
        };
        let _ = EnumWindows(Some(enum_top), LPARAM(&mut state as *mut _ as isize));

        if !state.worker_w.0.is_null() {
            let _ = ShowWindow(state.worker_w, SW_SHOW);
            return Some(DesktopHostTarget {
                parent: state.worker_w,
                insert_after: HWND_TOP,
            });
        }

        // Windows 11 24H2+ Raised Desktop: SHELLDLL_DefView and WorkerW are children of Progman.
        // Parent directly to Progman and insert immediately after SHELLDLL_DefView (above WorkerW).
        let def_view = FindWindowExW(progman, HWND::default(), w!("SHELLDLL_DefView"), None)
            .ok()
            .filter(|h| !h.0.is_null())
            .unwrap_or(state.def_view);

        Some(DesktopHostTarget {
            parent: progman,
            insert_after: if !def_view.0.is_null() {
                def_view
            } else {
                HWND_TOP
            },
        })
    }
}

static REGISTER_HOST_CLASS: Once = Once::new();

unsafe extern "system" fn host_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match msg {
        WM_ERASEBKGND => LRESULT(1),
        WM_NCHITTEST => LRESULT(HTTRANSPARENT as isize),
        WM_MOUSEACTIVATE => LRESULT(MA_NOACTIVATE as isize),
        _ => DefWindowProcW(hwnd, msg, wparam, lparam),
    }
}

pub fn is_host_window_valid(hwnd_raw: isize) -> bool {
    if hwnd_raw == 0 {
        return false;
    }
    unsafe {
        let hwnd = HWND(hwnd_raw as *mut _);
        if !IsWindow(hwnd).as_bool() {
            return false;
        }
        let Ok(parent) = GetParent(hwnd) else {
            return false;
        };
        !parent.0.is_null() && IsWindow(parent).as_bool()
    }
}

pub fn create_wallpaper_host_window(monitor: &MonitorInfo) -> Option<isize> {
    let _dpi = DpiContextGuard::per_monitor_v2();
    let target = resolve_desktop_host()?;
    unsafe {
        let hinstance = GetModuleHandleW(None).unwrap_or_default();
        let class_name = w!("MonolithWallpaperHost");
        REGISTER_HOST_CLASS.call_once(|| {
            let wc = WNDCLASSW {
                lpfnWndProc: Some(host_wnd_proc),
                hInstance: hinstance.into(),
                lpszClassName: class_name,
                hbrBackground: HBRUSH::default(),
                ..Default::default()
            };
            RegisterClassW(&wc);
        });

        let mut pt = POINT {
            x: monitor.left,
            y: monitor.top,
        };
        let _ = ScreenToClient(target.parent, &mut pt);

        let hwnd = CreateWindowExW(
            WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW,
            class_name,
            w!("WalleHost"),
            WS_CHILD | WS_VISIBLE | WS_CLIPSIBLINGS | WS_CLIPCHILDREN | WS_DISABLED,
            pt.x,
            pt.y,
            monitor.width,
            monitor.height,
            target.parent,
            None,
            hinstance,
            None,
        )
        .ok()?;

        let _ = SetWindowPos(
            hwnd,
            target.insert_after,
            pt.x,
            pt.y,
            monitor.width,
            monitor.height,
            SWP_NOACTIVATE | SWP_SHOWWINDOW,
        );

        Some(hwnd.0 as isize)
    }
}

pub fn set_host_visible(hwnd_raw: isize, visible: bool) {
    if hwnd_raw == 0 {
        return;
    }
    unsafe {
        let hwnd = HWND(hwnd_raw as *mut _);
        if visible {
            let parent = GetParent(hwnd).unwrap_or_default();
            let mut insert_after = HWND_TOP;
            if let Ok(progman) = FindWindowW(w!("Progman"), None) {
                if parent == progman {
                    if let Ok(def_view) =
                        FindWindowExW(progman, HWND::default(), w!("SHELLDLL_DefView"), None)
                    {
                        if !def_view.0.is_null() {
                            insert_after = def_view;
                        }
                    }
                }
            }
            let _ = SetWindowPos(
                hwnd,
                insert_after,
                0,
                0,
                0,
                0,
                SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_SHOWWINDOW,
            );
            let _ = ShowWindow(hwnd, SW_SHOW);
        } else {
            let _ = SetWindowPos(
                hwnd,
                HWND_TOP,
                0,
                0,
                0,
                0,
                SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_HIDEWINDOW,
            );
            let _ = ShowWindow(hwnd, SW_HIDE);
        }
    }
}

pub fn ensure_progman_static_layer_visible() {
    unsafe {
        if let Ok(progman) = FindWindowW(w!("Progman"), None) {
            if let Ok(child_worker) =
                FindWindowExW(progman, HWND::default(), w!("WorkerW"), None)
            {
                if !child_worker.0.is_null() {
                    let _ = ShowWindow(child_worker, SW_SHOW);
                }
            }
        }
    }
}

pub fn destroy_host_window(hwnd_raw: isize) {
    if hwnd_raw == 0 {
        return;
    }
    unsafe {
        let _ = DestroyWindow(HWND(hwnd_raw as *mut _));
    }
}

pub fn set_desktop_wallpaper_for_monitor(
    monitor: Option<&MonitorInfo>,
    image_path: &Path,
) -> Result<(), String> {
    let _dpi = DpiContextGuard::per_monitor_v2();
    let path_str = image_path.to_string_lossy().to_string();
    let wide_path = to_wide_null(&path_str);

    unsafe {
        // Only balance with CoUninitialize when this call actually initialized COM
        // (RPC_E_CHANGED_MODE means the thread already has a different apartment).
        let com_inited = CoInitializeEx(None, COINIT_APARTMENTTHREADED).is_ok();
        let dw_res: windows::core::Result<IDesktopWallpaper> =
            CoCreateInstance(&DesktopWallpaper, None, CLSCTX_ALL);
        if let Ok(dw) = dw_res {
            let mut set_specific = false;
            if let Some(target) = monitor {
                if let Ok(count) = dw.GetMonitorDevicePathCount() {
                    for idx in 0..count {
                        if let Ok(dev_id) = dw.GetMonitorDevicePathAt(idx) {
                            if let Ok(rc) = dw.GetMonitorRECT(PCWSTR(dev_id.0)) {
                                if rc.left == target.left
                                    && rc.top == target.top
                                    && (rc.right - rc.left) == target.width
                                    && (rc.bottom - rc.top) == target.height
                                {
                                    let res = dw.SetWallpaper(
                                        PCWSTR(dev_id.0),
                                        PCWSTR(wide_path.as_ptr()),
                                    );
                                    if res.is_ok() {
                                        set_specific = true;
                                        break;
                                    }
                                }
                            }
                        }
                    }
                }
            }
            if !set_specific && monitor.is_none() {
                if dw
                    .SetWallpaper(PCWSTR::null(), PCWSTR(wide_path.as_ptr()))
                    .is_ok()
                {
                    if com_inited {
                        CoUninitialize();
                    }
                    return Ok(());
                }
            } else if set_specific {
                if com_inited {
                    CoUninitialize();
                }
                return Ok(());
            }
        }
        if com_inited {
            CoUninitialize();
        }

        let ok = SystemParametersInfoW(
            SPI_SETDESKWALLPAPER,
            0,
            Some(wide_path.as_ptr() as *mut _),
            SPIF_UPDATEINIFILE | SPIF_SENDCHANGE,
        )
        .is_ok();
        if ok {
            Ok(())
        } else {
            Err("SystemParametersInfoW failed to set desktop wallpaper".to_string())
        }
    }
}

pub fn set_lockscreen_image(image_path: &Path) -> Result<(), String> {
    let abs = std::fs::canonicalize(image_path).unwrap_or_else(|_| image_path.to_path_buf());
    let mut path_str = abs.to_string_lossy().to_string();
    if let Some(stripped) = path_str.strip_prefix(r"\\?\") {
        path_str = stripped.to_string();
    }

    let com_inited = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED).is_ok() };
    let res = (|| -> windows::core::Result<()> {
        let hpath = HSTRING::from(path_str.as_str());
        let file = windows::Storage::StorageFile::GetFileFromPathAsync(&hpath)?.get()?;
        windows::System::UserProfile::LockScreen::SetImageFileAsync(&file)?.get()?;
        Ok(())
    })();
    if com_inited {
        unsafe { CoUninitialize() };
    }

    res.map_err(|e| format!("LockScreen WinRT error: {e}"))
}

pub fn get_windows_system_accent_rgb() -> Option<(u8, u8, u8)> {
    unsafe {
        let mut hkey = windows::Win32::System::Registry::HKEY::default();
        let subkey = w!(r"Software\Microsoft\Windows\DWM");
        if RegOpenKeyExW(HKEY_CURRENT_USER, subkey, 0, KEY_QUERY_VALUE, &mut hkey).is_err() {
            return None;
        }
        let mut val_type = REG_DWORD;
        let mut val_data = 0u32;
        let mut data_len = std::mem::size_of::<u32>() as u32;
        let ok = RegQueryValueExW(
            hkey,
            w!("AccentColor"),
            None,
            Some(&mut val_type),
            Some(&mut val_data as *mut u32 as *mut u8),
            Some(&mut data_len),
        )
        .is_ok();
        let _ = windows::Win32::System::Registry::RegCloseKey(hkey);
        if ok && val_type == REG_DWORD {
            // AccentColor is stored as 0xAABBGGRR
            let r = (val_data & 0xFF) as u8;
            let g = ((val_data >> 8) & 0xFF) as u8;
            let b = ((val_data >> 16) & 0xFF) as u8;
            return Some((r, g, b));
        }
    }
    None
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct RestoreJournalEntry {
    pub monitor_id: String,
    pub original_path: String,
    pub last_set_path: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct RestoreJournal {
    pub entries: Vec<RestoreJournalEntry>,
}

fn query_current_desktop_wallpapers(monitors: &[MonitorInfo]) -> HashMap<String, String> {
    let _dpi = DpiContextGuard::per_monitor_v2();
    let mut out = HashMap::new();
    unsafe {
        let com_inited = CoInitializeEx(None, COINIT_APARTMENTTHREADED).is_ok();
        if let Ok(dw) = CoCreateInstance::<_, IDesktopWallpaper>(&DesktopWallpaper, None, CLSCTX_ALL) {
            if let Ok(count) = dw.GetMonitorDevicePathCount() {
                for idx in 0..count {
                    if let Ok(dev_id) = dw.GetMonitorDevicePathAt(idx) {
                        if let Ok(rc) = dw.GetMonitorRECT(PCWSTR(dev_id.0)) {
                            if let Some(mon) = monitors.iter().find(|m| {
                                m.left == rc.left
                                    && m.top == rc.top
                                    && m.width == (rc.right - rc.left)
                                    && m.height == (rc.bottom - rc.top)
                            }) {
                                if let Ok(wp) = dw.GetWallpaper(PCWSTR(dev_id.0)) {
                                    let s = wp.to_string().unwrap_or_default();
                                    out.insert(mon.id.clone(), s);
                                }
                            }
                        }
                    }
                }
            }
        }
        if com_inited {
            CoUninitialize();
        }
    }
    out
}

pub fn update_restore_journal(journal_path: &Path, monitors: &[MonitorInfo], monitor_id: Option<&str>, set_path: &Path) {
    let current = query_current_desktop_wallpapers(monitors);
    let mut journal: RestoreJournal = std::fs::read_to_string(journal_path)
        .ok()
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_default();

    let targets: Vec<&MonitorInfo> = match monitor_id {
        Some(id) => monitors.iter().filter(|m| m.id == id).collect(),
        None => monitors.iter().collect(),
    };

    let set_str = set_path.to_string_lossy().to_string();
    for mon in targets {
        if let Some(existing) = journal.entries.iter_mut().find(|e| e.monitor_id == mon.id) {
            existing.last_set_path = set_str.clone();
        } else {
            let orig = current.get(&mon.id).cloned().unwrap_or_default();
            if !orig.is_empty() && !orig.eq_ignore_ascii_case(&set_str) {
                journal.entries.push(RestoreJournalEntry {
                    monitor_id: mon.id.clone(),
                    original_path: orig,
                    last_set_path: set_str.clone(),
                });
            }
        }
    }

    if let Ok(json) = serde_json::to_string_pretty(&journal) {
        let _ = std::fs::write(journal_path, json);
    }
}

pub fn restore_original_wallpapers(journal_path: &Path, monitors: &[MonitorInfo]) {
    let Ok(raw) = std::fs::read_to_string(journal_path) else {
        return;
    };
    let Ok(journal) = serde_json::from_str::<RestoreJournal>(&raw) else {
        return;
    };
    if journal.entries.is_empty() {
        return;
    }
    let current = query_current_desktop_wallpapers(monitors);
    for entry in &journal.entries {
        if entry.original_path.is_empty() || !Path::new(&entry.original_path).exists() {
            continue;
        }
        // Preserve user's wallpaper if they changed it externally in Windows Settings
        if let Some(cur) = current.get(&entry.monitor_id) {
            if !cur.is_empty()
                && !entry.last_set_path.is_empty()
                && !cur.eq_ignore_ascii_case(&entry.last_set_path)
            {
                continue;
            }
        }
        let mon = monitors.iter().find(|m| m.id == entry.monitor_id);
        let _ = set_desktop_wallpaper_for_monitor(mon, Path::new(&entry.original_path));
    }
    let _ = std::fs::remove_file(journal_path);
}

pub const WM_WALLE_WAKE_UI: u32 = WM_APP + 42;

#[derive(Debug, Clone, Copy)]
pub enum WakeSignal {
    OpenUi,
    Hotkey(HotkeyAction),
    SystemChange,
}

static WAKE_CALLBACK: std::sync::OnceLock<Box<dyn Fn(WakeSignal) + Send + Sync>> =
    std::sync::OnceLock::new();

// GUID_CONSOLE_DISPLAY_STATE = {6FE69556-704A-47A0-8F24-C28D936FDA47}
const GUID_CONSOLE_DISPLAY_STATE_VAL: GUID = GUID::from_u128(0x6fe69556_704a_47a0_8f24_c28d936fda47);

unsafe extern "system" fn wake_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match msg {
        WM_WALLE_WAKE_UI => {
            if let Some(cb) = WAKE_CALLBACK.get() {
                cb(WakeSignal::OpenUi);
            }
            LRESULT(0)
        }
        WM_HOTKEY => {
            if let Some(action) = HotkeyAction::from_id(wparam.0 as i32) {
                if let Some(cb) = WAKE_CALLBACK.get() {
                    cb(WakeSignal::Hotkey(action));
                }
            }
            LRESULT(0)
        }
        WM_POWERBROADCAST => {
            if wparam.0 == PBT_POWERSETTINGCHANGE as usize && lparam.0 != 0 {
                let pbs = &*(lparam.0 as *const POWERBROADCAST_SETTING);
                if pbs.PowerSetting == GUID_CONSOLE_DISPLAY_STATE_VAL && pbs.DataLength >= 4 {
                    let state = u32::from_le(std::ptr::read_unaligned(
                        pbs.Data.as_ptr() as *const u32,
                    ));
                    // 0 = Off, 1 = On, 2 = Dimmed
                    DISPLAY_POWER_OFF.store(state == 0, Ordering::Relaxed);
                    if let Some(cb) = WAKE_CALLBACK.get() {
                        cb(WakeSignal::SystemChange);
                    }
                }
            }
            LRESULT(1)
        }
        WM_WTSSESSION_CHANGE | WM_SETTINGCHANGE => {
            if let Some(cb) = WAKE_CALLBACK.get() {
                cb(WakeSignal::SystemChange);
            }
            LRESULT(0)
        }
        _ => DefWindowProcW(hwnd, msg, wparam, lparam),
    }
}

pub fn create_wake_message_window<F: Fn(WakeSignal) + Send + Sync + 'static>(on_wake: F) -> isize {
    let _ = WAKE_CALLBACK.set(Box::new(on_wake));
    unsafe {
        let hinstance = GetModuleHandleW(None).unwrap_or_default();
        let class_name = w!("WalleWakeTarget");
        let wc = WNDCLASSW {
            lpfnWndProc: Some(wake_wnd_proc),
            hInstance: hinstance.into(),
            lpszClassName: class_name,
            ..Default::default()
        };
        RegisterClassW(&wc);
        match CreateWindowExW(
            Default::default(),
            class_name,
            w!("WalleWake"),
            Default::default(),
            0,
            0,
            0,
            0,
            HWND_MESSAGE,
            None,
            hinstance,
            None,
        ) {
            Ok(hwnd) => {
                let _ = RegisterPowerSettingNotification(
                    windows::Win32::Foundation::HANDLE(hwnd.0),
                    &GUID_CONSOLE_DISPLAY_STATE_VAL,
                    DEVICE_NOTIFY_WINDOW_HANDLE,
                );
                let _ = WTSRegisterSessionNotification(hwnd, NOTIFY_FOR_THIS_SESSION);
                hwnd.0 as isize
            }
            Err(_) => 0,
        }
    }
}
pub fn try_acquire_single_instance_or_wake() -> Option<isize> {
    unsafe {
        let handle = CreateMutexW(None, false, w!("Local\\WalleLiveWallpaperMutex")).ok()?;
        if GetLastError() == ERROR_ALREADY_EXISTS {
            if let Ok(existing) = FindWindowExW(
                HWND_MESSAGE,
                HWND::default(),
                w!("WalleWakeTarget"),
                None,
            ) {
                if !existing.0.is_null() {
                    let _ = PostMessageW(existing, WM_WALLE_WAKE_UI, WPARAM(0), LPARAM(0));
                }
            }
            let _ = windows::Win32::Foundation::CloseHandle(handle);
            return None;
        }
        Some(handle.0 as isize)
    }
}

static EVENT_WAKE_CB: std::sync::OnceLock<Box<dyn Fn() + Send + Sync>> =
    std::sync::OnceLock::new();

unsafe extern "system" fn win_event_proc(
    _hook: HWINEVENTHOOK,
    _event: u32,
    _hwnd: HWND,
    id_object: i32,
    _id_child: i32,
    _event_thread: u32,
    _event_time: u32,
) {
    if id_object == 0 {
        if let Some(cb) = EVENT_WAKE_CB.get() {
            cb();
        }
    }
}

pub fn spawn_window_event_watcher<F: Fn() + Send + Sync + 'static>(on_change: F) {
    let _ = EVENT_WAKE_CB.set(Box::new(on_change));
    std::thread::spawn(move || unsafe {
        let flags = WINEVENT_OUTOFCONTEXT | WINEVENT_SKIPOWNPROCESS;
        let _h1 = SetWinEventHook(
            EVENT_SYSTEM_FOREGROUND,
            EVENT_SYSTEM_FOREGROUND,
            None,
            Some(win_event_proc),
            0,
            0,
            flags,
        );
        let _h2 = SetWinEventHook(
            EVENT_SYSTEM_MINIMIZESTART,
            EVENT_SYSTEM_MINIMIZEEND,
            None,
            Some(win_event_proc),
            0,
            0,
            flags,
        );
        let _h3 = SetWinEventHook(
            EVENT_SYSTEM_MOVESIZEEND,
            EVENT_SYSTEM_MOVESIZEEND,
            None,
            Some(win_event_proc),
            0,
            0,
            flags,
        );
        let _h4 = SetWinEventHook(
            EVENT_SYSTEM_SWITCHSTART,
            EVENT_SYSTEM_SWITCHEND,
            None,
            Some(win_event_proc),
            0,
            0,
            flags,
        );
        // EVENT_OBJECT_CLOAKED (0x8017)..=EVENT_OBJECT_UNCLOAKED (0x8018)
        let _h5 = SetWinEventHook(
            0x8017,
            0x8018,
            None,
            Some(win_event_proc),
            0,
            0,
            flags,
        );

        let mut msg = MSG::default();
        while GetMessageW(&mut msg, HWND::default(), 0, 0).as_bool() {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    });
}

pub fn set_autostart_enabled(enabled: bool, minimized: bool) -> Result<(), String> {
    unsafe {
        let mut hkey = windows::Win32::System::Registry::HKEY::default();
        let subkey = w!(r"Software\Microsoft\Windows\CurrentVersion\Run");
        let status = RegOpenKeyExW(HKEY_CURRENT_USER, subkey, 0, KEY_SET_VALUE, &mut hkey);
        if status.is_err() {
            return Err(format!("Failed to open HKCU Run key: {:?}", status));
        }

        let _ = RegDeleteValueW(hkey, w!("MonolithLiveWallpaper"));
        let val_name = w!("WalleLiveWallpaper");
        let result = if enabled {
            let exe = std::env::current_exe()
                .map_err(|e| e.to_string())?
                .to_string_lossy()
                .to_string();
            let cmd = if minimized {
                format!("\"{}\" --minimized", exe)
            } else {
                format!("\"{}\"", exe)
            };
            let wide = to_wide_null(&cmd);
            let bytes = std::slice::from_raw_parts(wide.as_ptr() as *const u8, wide.len() * 2);
            RegSetValueExW(hkey, val_name, 0, REG_SZ, Some(bytes))
        } else {
            let _ = RegDeleteValueW(hkey, val_name);
            windows::Win32::Foundation::ERROR_SUCCESS
        };

        let _ = windows::Win32::System::Registry::RegCloseKey(hkey);
        if result == windows::Win32::Foundation::ERROR_SUCCESS {
            Ok(())
        } else {
            Err(format!("Registry write failed: {:?}", result))
        }
    }
}
