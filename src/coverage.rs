//! Sweep-line window coverage classifier, fullscreen/D3D exclusive detection,
//! and foreground app detection adapted from LiteWallpaper's coverage engine.

use crate::win32_wallpaper::MonitorInfo;
use std::collections::HashMap;
use std::path::Path;
use windows::Win32::Foundation::{BOOL, HWND, LPARAM, RECT};
use windows::Win32::Graphics::Dwm::{
    DwmGetWindowAttribute, DWMWA_CLOAKED, DWMWA_EXTENDED_FRAME_BOUNDS, DWMWA_SYSTEMBACKDROP_TYPE,
};
use windows::Win32::Graphics::Gdi::{
    CreateRectRgn, DeleteObject, GetWindowRgn, MonitorFromWindow, COMPLEXREGION, HGDIOBJ, HRGN,
    MONITOR_DEFAULTTONEAREST,
};
use windows::Win32::System::Threading::{
    GetCurrentProcessId, OpenProcess, QueryFullProcessImageNameW, PROCESS_NAME_WIN32,
    PROCESS_QUERY_LIMITED_INFORMATION,
};
use windows::Win32::UI::Shell::{SHQueryUserNotificationState, QUNS_RUNNING_D3D_FULL_SCREEN};
use windows::Win32::UI::WindowsAndMessaging::{
    EnumWindows, GetAncestor, GetClassNameW, GetForegroundWindow, GetWindowLongW, GetWindowRect,
    GetWindowThreadProcessId, IsIconic, IsWindowVisible, IsZoomed, GA_ROOT, GWL_EXSTYLE,
    GWL_STYLE, WS_CAPTION, WS_EX_LAYERED, WS_EX_NOREDIRECTIONBITMAP, WS_EX_TOOLWINDOW,
    WS_EX_TRANSPARENT, WS_THICKFRAME,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct CoverageRect {
    pub left: i32,
    pub top: i32,
    pub right: i32,
    pub bottom: i32,
}

impl CoverageRect {
    pub fn clip(self, other: Self) -> Self {
        Self {
            left: self.left.max(other.left),
            top: self.top.max(other.top),
            right: self.right.min(other.right),
            bottom: self.bottom.min(other.bottom),
        }
    }

    pub fn area(self) -> u64 {
        if self.right <= self.left || self.bottom <= self.top {
            return 0;
        }
        let w = (self.right as i64 - self.left as i64) as u64;
        let h = (self.bottom as i64 - self.top as i64) as u64;
        w * h
    }
}

/// Exact 2D sweep-line union area over opaque window rectangles clipped to `target`.
pub fn covered_area_pct(inputs: &[CoverageRect], target: CoverageRect) -> u8 {
    let target_area = target.area();
    if target_area == 0 || inputs.is_empty() {
        return 0;
    }
    let mut rects = Vec::with_capacity(inputs.len());
    let mut edges = Vec::with_capacity(inputs.len() * 2);
    for r in inputs {
        let c = r.clip(target);
        if c.area() > 0 {
            rects.push(c);
            edges.push(c.left);
            edges.push(c.right);
        }
    }
    if rects.is_empty() {
        return 0;
    }
    edges.sort_unstable();
    edges.dedup();
    let mut intervals: Vec<(i32, i32)> = Vec::new();
    let mut covered_area: u64 = 0;

    for idx in 1..edges.len() {
        let left = edges[idx - 1];
        let right = edges[idx];
        intervals.clear();
        for r in &rects {
            if r.left <= left && r.right >= right {
                intervals.push((r.top, r.bottom));
            }
        }
        intervals.sort_unstable();
        let mut height: u64 = 0;
        let mut end = target.top;
        for &(top, bottom) in &intervals {
            let t = top.max(end);
            if bottom > t {
                height += (bottom as i64 - t as i64) as u64;
            }
            end = end.max(bottom);
        }
        covered_area += height * ((right as i64 - left as i64) as u64);
    }

    ((covered_area * 100) / target_area).min(100) as u8
}

#[derive(Debug, Clone, Default)]
pub struct MonitorOcclusion {
    pub has_fullscreen: bool,
    pub has_maximized: bool,
    pub coverage_pct: u8,
    pub is_covered: bool,
    pub blocking_app: Option<String>,
}

#[derive(Debug, Clone, Default)]
pub struct DesktopOcclusionReport {
    pub per_monitor: HashMap<String, MonitorOcclusion>,
    pub foreground_app: Option<String>,
}

pub fn process_basename(pid: u32) -> Option<String> {
    unsafe {
        let handle = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).ok()?;
        let mut buf = [0u16; 512];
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
            let end = len as usize;
            let full = String::from_utf16_lossy(&buf[..end]);
            return Path::new(&full)
                .file_name()
                .map(|n| n.to_string_lossy().to_ascii_lowercase());
        }
    }
    None
}

pub fn exclusive_d3d_fullscreen_active() -> bool {
    matches!(
        unsafe { SHQueryUserNotificationState() },
        Ok(QUNS_RUNNING_D3D_FULL_SCREEN)
    )
}

fn backdrop_is_translucent(hwnd: HWND) -> bool {
    let mut backdrop = 0u32;
    let res = unsafe {
        DwmGetWindowAttribute(
            hwnd,
            DWMWA_SYSTEMBACKDROP_TYPE,
            &mut backdrop as *mut _ as *mut core::ffi::c_void,
            std::mem::size_of::<u32>() as u32,
        )
    };
    // DWMWA_SYSTEMBACKDROP_TYPE returns E_INVALIDARG on Windows 10; only treat
    // explicit transient backdrops (TransientWindow = 3, TabbedWindow = 4) when succeeded.
    res.is_ok() && matches!(backdrop, 3 | 4)
}

pub fn inspect_desktop_occlusion(
    monitors: &[MonitorInfo],
    covered_threshold_pct: u8,
) -> DesktopOcclusionReport {
    struct ScanCtx<'a> {
        monitors: &'a [MonitorInfo],
        rects_per_mon: HashMap<String, Vec<(CoverageRect, Option<String>)>>,
        result: HashMap<String, MonitorOcclusion>,
        self_pid: u32,
        scratch_rgn: HRGN,
    }

    unsafe extern "system" fn enum_win_proc(hwnd: HWND, lparam: LPARAM) -> BOOL {
        let ctx = &mut *(lparam.0 as *mut ScanCtx);
        if !IsWindowVisible(hwnd).as_bool() || IsIconic(hwnd).as_bool() {
            return BOOL(1);
        }
        if GetAncestor(hwnd, GA_ROOT) != hwnd {
            return BOOL(1);
        }

        let mut pid = 0u32;
        GetWindowThreadProcessId(hwnd, Some(&mut pid));
        if pid == 0 || pid == ctx.self_pid {
            return BOOL(1);
        }

        // Ignore cloaked windows (other virtual desktops, suspended UWP/Start windows)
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
        if (ex_style
            & (WS_EX_TOOLWINDOW.0
                | WS_EX_TRANSPARENT.0
                | WS_EX_NOREDIRECTIONBITMAP.0
                | WS_EX_LAYERED.0))
            != 0
        {
            return BOOL(1);
        }

        let mut class_buf = [0u16; 128];
        let class_len = GetClassNameW(hwnd, &mut class_buf);
        let class_name = if class_len > 0 {
            String::from_utf16_lossy(&class_buf[..class_len as usize])
        } else {
            String::new()
        };

        if matches!(
            class_name.as_str(),
            "Progman"
                | "WorkerW"
                | "Shell_TrayWnd"
                | "Shell_SecondaryTrayWnd"
                | "SHELLDLL_DefView"
                | "Windows.UI.Core.CoreWindow"
                | "ForegroundStaging"
                | "rustyfiles.DesktopCover"
                | "rustyfiles.CornerPatch"
                | "tooltips_class32"
        ) {
            return BOOL(1);
        }

        if backdrop_is_translucent(hwnd) {
            return BOOL(1);
        }

        // Non-rectangular custom region windows shouldn't count as full-rect blockers
        if !ctx.scratch_rgn.0.is_null() {
            let rgn_kind = GetWindowRgn(hwnd, ctx.scratch_rgn);
            if rgn_kind == COMPLEXREGION {
                return BOOL(1);
            }
        }

        let mut rect = RECT::default();
        if DwmGetWindowAttribute(
            hwnd,
            DWMWA_EXTENDED_FRAME_BOUNDS,
            &mut rect as *mut RECT as *mut _,
            std::mem::size_of::<RECT>() as u32,
        )
        .is_err()
            && GetWindowRect(hwnd, &mut rect).is_err()
        {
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

        let cov_rect = CoverageRect {
            left: rect.left,
            top: rect.top,
            right: rect.right,
            bottom: rect.bottom,
        };
        let style = GetWindowLongW(hwnd, GWL_STYLE) as u32;
        let is_borderless_or_fullscreen = (style & (WS_CAPTION.0 | WS_THICKFRAME.0)) == 0;
        let covers_mon = rect.left <= mon.left + 4
            && rect.top <= mon.top + 4
            && rect.right >= mon.left + mon.width - 4
            && rect.bottom >= mon.top + mon.height - 4;
        let is_maximized = IsZoomed(hwnd).as_bool();
        let is_fullscreen = covers_mon && (!is_maximized || is_borderless_or_fullscreen);

        let app_name = process_basename(pid);
        ctx.rects_per_mon
            .entry(mon.id.clone())
            .or_default()
            .push((cov_rect, app_name.clone()));

        if is_fullscreen || is_maximized {
            let entry = ctx.result.entry(mon.id.clone()).or_default();
            if is_fullscreen && !entry.has_fullscreen {
                entry.has_fullscreen = true;
                if entry.blocking_app.is_none() {
                    entry.blocking_app = app_name.clone();
                }
            }
            if is_maximized && !entry.has_maximized {
                entry.has_maximized = true;
                if entry.blocking_app.is_none() {
                    entry.blocking_app = app_name;
                }
            }
        }

        BOOL(1)
    }

    let scratch_rgn = unsafe { CreateRectRgn(0, 0, 0, 0) };
    let mut ctx = ScanCtx {
        monitors,
        rects_per_mon: HashMap::new(),
        result: HashMap::new(),
        self_pid: unsafe { GetCurrentProcessId() },
        scratch_rgn,
    };

    unsafe {
        let _ = EnumWindows(Some(enum_win_proc), LPARAM(&mut ctx as *mut _ as isize));
        if !scratch_rgn.0.is_null() {
            let _ = DeleteObject(HGDIOBJ(scratch_rgn.0));
        }
    }

    for mon in monitors {
        let target = CoverageRect {
            left: mon.left,
            top: mon.top,
            right: mon.left + mon.width,
            bottom: mon.top + mon.height,
        };
        if let Some(list) = ctx.rects_per_mon.get(&mon.id) {
            let rects: Vec<CoverageRect> = list.iter().map(|(r, _)| *r).collect();
            let pct = covered_area_pct(&rects, target);
            let entry = ctx.result.entry(mon.id.clone()).or_default();
            entry.coverage_pct = pct;
            entry.is_covered = pct >= covered_threshold_pct;
            if entry.is_covered && entry.blocking_app.is_none() {
                entry.blocking_app = list.iter().find_map(|(_, name)| name.clone());
            }
        }
    }

    let fg_hwnd = unsafe { GetForegroundWindow() };
    let mut foreground_app = None;
    if !fg_hwnd.0.is_null() {
        let mut fg_pid = 0u32;
        unsafe { GetWindowThreadProcessId(fg_hwnd, Some(&mut fg_pid)) };
        if fg_pid != 0 && fg_pid != ctx.self_pid {
            foreground_app = process_basename(fg_pid);
        }
    }

    let d3d_exclusive = exclusive_d3d_fullscreen_active();
    if d3d_exclusive {
        if let Some(primary) = monitors.iter().find(|m| m.is_primary).or_else(|| monitors.first()) {
            let entry = ctx.result.entry(primary.id.clone()).or_default();
            entry.has_fullscreen = true;
            if entry.blocking_app.is_none() {
                entry.blocking_app = foreground_app.clone();
            }
        }
    }

    DesktopOcclusionReport {
        per_monitor: ctx.result,
        foreground_app,
    }
}
