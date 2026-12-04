use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::ffi::OsString;
use std::os::windows::ffi::{OsStrExt, OsStringExt};
use std::path::Path;
use std::sync::Once;
use windows::core::{w, HSTRING, PCWSTR};
use windows::Win32::Foundation::{
    GetLastError, BOOL, ERROR_ALREADY_EXISTS, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM,
};
use windows::Win32::Graphics::Dwm::{DwmGetWindowAttribute, DWMWA_CLOAKED};
use windows::Win32::Graphics::Gdi::{
    EnumDisplayMonitors, GetMonitorInfoW, MonitorFromWindow, ScreenToClient, HBRUSH, HDC,
    HMONITOR, MONITORINFOEXW, MONITOR_DEFAULTTONEAREST,
};
use windows::Win32::System::Com::{
    CoCreateInstance, CoInitializeEx, CoUninitialize, CLSCTX_ALL, COINIT_APARTMENTTHREADED,
    COINIT_MULTITHREADED,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Power::{GetSystemPowerStatus, SYSTEM_POWER_STATUS};
use windows::Win32::System::ProcessStatus::{GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS};
use windows::Win32::System::Registry::{
    RegDeleteValueW, RegOpenKeyExW, RegQueryValueExW, RegSetValueExW, HKEY_CURRENT_USER,
    KEY_QUERY_VALUE, KEY_SET_VALUE, REG_DWORD, REG_SZ,
};
use windows::Win32::System::Threading::{
    CreateMutexW, GetCurrentProcessId, OpenProcess, QueryFullProcessImageNameW, PROCESS_NAME_WIN32,
    PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_VM_READ,
};
use windows::Win32::UI::Shell::{DesktopWallpaper, IDesktopWallpaper};
use windows::Win32::UI::Accessibility::{SetWinEventHook, HWINEVENTHOOK};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, EnumWindows, FindWindowExW,
    FindWindowW, GetClassNameW, GetMessageW, GetParent, GetWindowLongW, GetWindowRect,
    GetWindowThreadProcessId, IsIconic, IsWindowVisible, IsZoomed, PostMessageW, RegisterClassW,
    SendMessageTimeoutW, SetWindowPos, ShowWindow, SystemParametersInfoW, TranslateMessage,
    EVENT_SYSTEM_FOREGROUND, EVENT_SYSTEM_MINIMIZEEND, EVENT_SYSTEM_MINIMIZESTART,
    EVENT_SYSTEM_MOVESIZEEND, GWL_EXSTYLE, HWND_MESSAGE, HWND_TOP, MSG, SMTO_NORMAL,
    SPIF_SENDCHANGE, SPIF_UPDATEINIFILE, SPI_SETDESKWALLPAPER, SWP_HIDEWINDOW, SWP_NOACTIVATE,
    SWP_NOMOVE, SWP_NOSIZE, SWP_SHOWWINDOW, SW_HIDE, SW_SHOW, WINEVENT_OUTOFCONTEXT,
    WINEVENT_SKIPOWNPROCESS, WM_APP, WM_ERASEBKGND, WNDCLASSW, WS_CHILD, WS_CLIPCHILDREN,
    WS_CLIPSIBLINGS, WS_DISABLED, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TRANSPARENT,
    WS_VISIBLE,
};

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

#[derive(Debug, Clone, Default)]
pub struct MonitorOcclusion {
    pub has_fullscreen: bool,
    pub has_maximized: bool,
    pub blocking_app: Option<String>,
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

fn process_name_for_pid(pid: u32) -> Option<String> {
    unsafe {
        let handle = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).ok()?;
        let mut buf = vec![0u16; 512];
        let mut len = buf.len() as u32;
        let ok = QueryFullProcessImageNameW(
            handle,
            PROCESS_NAME_WIN32,
            windows::core::PWSTR(buf.as_mut_ptr()),
            &mut len,
        )
        .is_ok();
        let _ = windows::Win32::Foundation::CloseHandle(handle);
        if ok && len > 0 {
            let full = from_wide_slice(&buf[..len as usize]);
            return Path::new(&full)
                .file_name()
                .map(|n| n.to_string_lossy().to_string());
        }
    }
    None
}

pub fn inspect_monitor_occlusion(monitors: &[MonitorInfo]) -> HashMap<String, MonitorOcclusion> {
    struct ScanCtx<'a> {
        monitors: &'a [MonitorInfo],
        result: HashMap<String, MonitorOcclusion>,
        self_pid: u32,
    }

    unsafe extern "system" fn enum_win_proc(hwnd: HWND, lparam: LPARAM) -> BOOL {
        let ctx = &mut *(lparam.0 as *mut ScanCtx);
        if !IsWindowVisible(hwnd).as_bool() || IsIconic(hwnd).as_bool() {
            return BOOL(1);
        }

        // Cloaked windows (other virtual desktops, suspended UWP apps) report as
        // visible but are not on screen; counting them causes phantom pauses.
        let mut cloaked = 0u32;
        if DwmGetWindowAttribute(
            hwnd,
            DWMWA_CLOAKED,
            &mut cloaked as *mut u32 as *mut _,
            std::mem::size_of::<u32>() as u32,
        )
        .is_ok()
            && cloaked != 0
        {
            return BOOL(1);
        }

        let ex_style = GetWindowLongW(hwnd, GWL_EXSTYLE) as u32;
        if (ex_style & (WS_EX_TOOLWINDOW.0 | WS_EX_NOACTIVATE.0 | WS_EX_TRANSPARENT.0)) != 0 {
            return BOOL(1);
        }

        let mut pid = 0u32;
        GetWindowThreadProcessId(hwnd, Some(&mut pid));
        if pid == 0 || pid == ctx.self_pid {
            return BOOL(1);
        }

        let mut class_buf = [0u16; 128];
        let class_len = GetClassNameW(hwnd, &mut class_buf);
        let class_name = if class_len > 0 {
            from_wide_slice(&class_buf[..class_len as usize])
        } else {
            String::new()
        };

        if matches!(
            class_name.as_str(),
            "Progman"
                | "WorkerW"
                | "Shell_TrayWnd"
                | "Shell_SecondaryTrayWnd"
                | "Windows.UI.Core.CoreWindow"
                | "ForegroundStaging"
        ) {
            return BOOL(1);
        }

        let mut rect = RECT::default();
        if GetWindowRect(hwnd, &mut rect).is_err() {
            return BOOL(1);
        }
        let w = rect.right - rect.left;
        let h = rect.bottom - rect.top;
        if w < 120 || h < 120 {
            return BOOL(1);
        }

        let hmon = MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST);
        let mon_match = ctx.monitors.iter().find(|m| m.hmonitor == hmon.0 as isize);
        let Some(mon) = mon_match else {
            return BOOL(1);
        };

        let is_fullscreen = rect.left <= mon.left + 2
            && rect.top <= mon.top + 2
            && rect.right >= mon.left + mon.width - 2
            && rect.bottom >= mon.top + mon.height - 2;
        let is_maximized = IsZoomed(hwnd).as_bool();

        if is_fullscreen || is_maximized {
            let entry = ctx.result.entry(mon.id.clone()).or_default();
            if is_fullscreen && !entry.has_fullscreen {
                entry.has_fullscreen = true;
                if entry.blocking_app.is_none() {
                    entry.blocking_app = process_name_for_pid(pid);
                }
            }
            if is_maximized && !entry.has_maximized {
                entry.has_maximized = true;
                if entry.blocking_app.is_none() {
                    entry.blocking_app = process_name_for_pid(pid);
                }
            }
        }

        BOOL(1)
    }

    let mut ctx = ScanCtx {
        monitors,
        result: HashMap::new(),
        self_pid: unsafe { GetCurrentProcessId() },
    };

    unsafe {
        let _ = EnumWindows(Some(enum_win_proc), LPARAM(&mut ctx as *mut _ as isize));
    }

    ctx.result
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
            SMTO_NORMAL,
            1000,
            Some(&mut _res),
        );
        let _ = SendMessageTimeoutW(
            progman,
            0x052C,
            WPARAM(0),
            LPARAM(0),
            SMTO_NORMAL,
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
    if msg == WM_ERASEBKGND {
        return LRESULT(1);
    }
    DefWindowProcW(hwnd, msg, wparam, lparam)
}

pub fn create_wallpaper_host_window(monitor: &MonitorInfo) -> Option<isize> {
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

pub const WM_WALLE_WAKE_UI: u32 = WM_APP + 42;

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

static WAKE_CALLBACK: std::sync::OnceLock<Box<dyn Fn() + Send + Sync>> =
    std::sync::OnceLock::new();

unsafe extern "system" fn wake_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    if msg == WM_WALLE_WAKE_UI {
        if let Some(cb) = WAKE_CALLBACK.get() {
            cb();
        }
        return LRESULT(0);
    }
    DefWindowProcW(hwnd, msg, wparam, lparam)
}

pub fn create_wake_message_window<F: Fn() + Send + Sync + 'static>(on_wake: F) -> isize {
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
            Ok(hwnd) => hwnd.0 as isize,
            Err(_) => 0,
        }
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
