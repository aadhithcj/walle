use std::collections::VecDeque;
use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Condvar, Mutex, OnceLock};
use std::time::Instant;
use windows::core::{s, w};
use windows::Win32::Foundation::{CloseHandle, FILETIME, HANDLE};
use windows::Win32::System::LibraryLoader::{GetModuleHandleW, GetProcAddress};
use windows::Win32::System::Memory::{
    CreateMemoryResourceNotification, LowMemoryResourceNotification,
    QueryMemoryResourceNotification,
};
use windows::Win32::System::ProcessStatus::EmptyWorkingSet;
use windows::Win32::System::SystemInformation::{
    GlobalMemoryStatusEx, MEMORYSTATUSEX, OSVERSIONINFOW,
};
use windows::Win32::System::Threading::{
    GetCurrentProcess, GetCurrentThread, GetProcessTimes, SetThreadInformation, SetThreadPriority,
    ThreadPowerThrottling, THREAD_POWER_THROTTLING_CURRENT_VERSION,
    THREAD_POWER_THROTTLING_EXECUTION_SPEED, THREAD_POWER_THROTTLING_STATE,
    THREAD_PRIORITY_BELOW_NORMAL,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum QosMode {
    Managed,
    Eco,
}

fn windows_build() -> u32 {
    static BUILD: OnceLock<u32> = OnceLock::new();
    *BUILD.get_or_init(|| unsafe {
        type RtlGetVersionFn = unsafe extern "system" fn(*mut OSVERSIONINFOW) -> i32;
        let Ok(module) = GetModuleHandleW(w!("ntdll.dll")) else {
            return 0;
        };
        let Some(proc) = GetProcAddress(module, s!("RtlGetVersion")) else {
            return 0;
        };
        let func: RtlGetVersionFn = std::mem::transmute(proc);
        let mut info = OSVERSIONINFOW {
            dwOSVersionInfoSize: std::mem::size_of::<OSVERSIONINFOW>() as u32,
            ..Default::default()
        };
        if func(&mut info) == 0 {
            info.dwBuildNumber
        } else {
            0
        }
    })
}

pub struct ThreadQos {
    capable: bool,
    failed: bool,
    applied: QosMode,
    initialized: bool,
}

impl ThreadQos {
    pub fn new() -> Self {
        Self {
            capable: windows_build() >= 16299,
            failed: false,
            applied: QosMode::Managed,
            initialized: false,
        }
    }

    pub fn set(&mut self, mode: QosMode) {
        if !self.capable || self.failed || (self.initialized && self.applied == mode) {
            return;
        }
        let state = THREAD_POWER_THROTTLING_STATE {
            Version: THREAD_POWER_THROTTLING_CURRENT_VERSION,
            ControlMask: if mode == QosMode::Managed {
                0
            } else {
                THREAD_POWER_THROTTLING_EXECUTION_SPEED
            },
            StateMask: if mode == QosMode::Eco {
                THREAD_POWER_THROTTLING_EXECUTION_SPEED
            } else {
                0
            },
        };
        let ok = unsafe {
            SetThreadInformation(
                GetCurrentThread(),
                ThreadPowerThrottling,
                &state as *const _ as *const core::ffi::c_void,
                std::mem::size_of::<THREAD_POWER_THROTTLING_STATE>() as u32,
            )
        }
        .is_ok();
        if !ok {
            self.failed = true;
            return;
        }
        self.applied = mode;
        self.initialized = true;
    }
}

/// Hints Windows to trim clean pages when entering an idle/hibernated state or closing the UI.
pub fn trim_working_set() {
    unsafe {
        let _ = EmptyWorkingSet(GetCurrentProcess());
    }
}

#[derive(Debug, Clone, Copy, Default)]
pub struct MemoryPressure {
    pub kernel_low: bool,
    pub memory_load_pct: u32,
    pub avail_phys_bytes: u64,
    pub avail_commit_bytes: u64,
    pub status_ok: bool,
}

impl MemoryPressure {
    const CRITICAL_AVAIL_PHYS_BYTES: u64 = 256 * 1024 * 1024;
    const CRITICAL_AVAIL_COMMIT_BYTES: u64 = 512 * 1024 * 1024;
    const CRITICAL_MEMORY_LOAD_PCT: u32 = 97;

    pub fn is_critical(&self) -> bool {
        if !self.kernel_low {
            return false;
        }
        if !self.status_ok {
            return true;
        }
        self.avail_phys_bytes < Self::CRITICAL_AVAIL_PHYS_BYTES
            || self.avail_commit_bytes < Self::CRITICAL_AVAIL_COMMIT_BYTES
            || self.memory_load_pct >= Self::CRITICAL_MEMORY_LOAD_PCT
    }
}

pub struct ResourceGate {
    low_handle: HANDLE,
    active_until: Option<Instant>,
    pub critical_now: bool,
}

unsafe impl Send for ResourceGate {}

impl Drop for ResourceGate {
    fn drop(&mut self) {
        if !self.low_handle.is_invalid() && !self.low_handle.0.is_null() {
            unsafe {
                let _ = CloseHandle(self.low_handle);
            }
        }
    }
}

impl ResourceGate {
    pub fn new() -> Self {
        let handle = unsafe { CreateMemoryResourceNotification(LowMemoryResourceNotification) }
            .unwrap_or_default();
        Self {
            low_handle: handle,
            active_until: None,
            critical_now: false,
        }
    }

    /// Evaluates system memory pressure with a 3s recovery dwell so playback
    /// doesn't thrash during short allocation spikes.
    pub fn poll_blocked(&mut self) -> bool {
        let mut kernel_low = false;
        if !self.low_handle.is_invalid() && !self.low_handle.0.is_null() {
            let mut flag = windows::Win32::Foundation::BOOL(0);
            if unsafe { QueryMemoryResourceNotification(self.low_handle, &mut flag) }.is_ok() {
                kernel_low = flag.as_bool();
            }
        }
        let mut ms = MEMORYSTATUSEX {
            dwLength: std::mem::size_of::<MEMORYSTATUSEX>() as u32,
            ..Default::default()
        };
        let status_ok = unsafe { GlobalMemoryStatusEx(&mut ms) }.is_ok();
        let pressure = MemoryPressure {
            kernel_low,
            memory_load_pct: ms.dwMemoryLoad,
            avail_phys_bytes: ms.ullAvailPhys,
            avail_commit_bytes: ms.ullAvailPageFile,
            status_ok,
        };
        self.critical_now = pressure.is_critical();
        let now = Instant::now();
        if self.critical_now {
            self.active_until = Some(now + std::time::Duration::from_secs(3));
            return true;
        }
        if let Some(until) = self.active_until {
            if now < until {
                return true;
            }
            self.active_until = None;
        }
        false
    }
}

fn filetime_100ns(ft: FILETIME) -> u64 {
    ((ft.dwHighDateTime as u64) << 32) | (ft.dwLowDateTime as u64)
}

pub struct CpuSampler {
    last_cpu_100ns: u64,
    last_wall: Instant,
    num_cpus: f64,
}

impl CpuSampler {
    pub fn new() -> Self {
        let cpus = std::thread::available_parallelism()
            .map(|n| n.get())
            .unwrap_or(1)
            .max(1) as f64;
        Self {
            last_cpu_100ns: Self::read_cpu_100ns(),
            last_wall: Instant::now(),
            num_cpus: cpus,
        }
    }

    fn read_cpu_100ns() -> u64 {
        let mut created = FILETIME::default();
        let mut exited = FILETIME::default();
        let mut kernel = FILETIME::default();
        let mut user = FILETIME::default();
        let ok = unsafe {
            GetProcessTimes(
                GetCurrentProcess(),
                &mut created,
                &mut exited,
                &mut kernel,
                &mut user,
            )
        }
        .is_ok();
        if ok {
            filetime_100ns(kernel) + filetime_100ns(user)
        } else {
            0
        }
    }

    pub fn sample_pct(&mut self) -> f64 {
        let now = Instant::now();
        let elapsed_secs = now.duration_since(self.last_wall).as_secs_f64();
        if elapsed_secs < 0.2 {
            return 0.0;
        }
        let cur = Self::read_cpu_100ns();
        let delta_100ns = cur.saturating_sub(self.last_cpu_100ns);
        self.last_cpu_100ns = cur;
        self.last_wall = now;
        let cpu_secs = (delta_100ns as f64) / 10_000_000.0;
        let pct = (cpu_secs / (elapsed_secs * self.num_cpus)) * 100.0;
        (pct * 10.0).round() / 10.0
    }
}

const PREWARM_HEAD_BYTES: usize = 4 * 1024 * 1024;
const PREWARM_TAIL_BYTES: usize = 512 * 1024;

struct PrewarmState {
    queue: VecDeque<PathBuf>,
    last_warmed: VecDeque<PathBuf>,
}

/// Asynchronous OS page-cache warmer for upcoming playlist/library wallpapers.
/// Reads head (4 MiB) + moov tail (512 KiB) at below-normal thread priority,
/// retaining 0 B of application heap memory afterward.
pub fn request_prewarm(paths: Vec<PathBuf>) {
    static PREWARMER: OnceLock<Arc<(Mutex<PrewarmState>, Condvar)>> = OnceLock::new();
    let shared = PREWARMER.get_or_init(|| {
        let pair = Arc::new((
            Mutex::new(PrewarmState {
                queue: VecDeque::new(),
                last_warmed: VecDeque::new(),
            }),
            Condvar::new(),
        ));
        let worker_pair = Arc::clone(&pair);
        let _ = std::thread::Builder::new()
            .name("walle-prewarm".into())
            .spawn(move || {
                unsafe {
                    let _ = SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_BELOW_NORMAL);
                }
                let mut scratch = vec![0u8; 64 * 1024];
                loop {
                    let path = {
                        let (lock, cvar) = &*worker_pair;
                        let mut st = lock.lock().unwrap();
                        while st.queue.is_empty() {
                            st = cvar.wait(st).unwrap();
                        }
                        st.queue.pop_front()
                    };
                    let Some(p) = path else {
                        continue;
                    };
                    warm_file(&p, &mut scratch);
                }
            });
        pair
    });

    let (lock, cvar) = &**shared;
    let mut st = lock.lock().unwrap();
    let mut pushed = false;
    for p in paths {
        if !p.is_file() {
            continue;
        }
        if st.last_warmed.iter().any(|x| x == &p) || st.queue.iter().any(|x| x == &p) {
            continue;
        }
        if st.last_warmed.len() >= 6 {
            st.last_warmed.pop_front();
        }
        st.last_warmed.push_back(p.clone());
        st.queue.push_back(p);
        pushed = true;
    }
    if pushed {
        cvar.notify_one();
    }
}

fn warm_file(path: &Path, buf: &mut [u8]) {
    let Ok(mut f) = File::open(path) else {
        return;
    };
    let Ok(meta) = f.metadata() else {
        return;
    };
    let len = meta.len();
    let mut rem = PREWARM_HEAD_BYTES.min(len as usize);
    while rem > 0 {
        let want = rem.min(buf.len());
        match f.read(&mut buf[..want]) {
            Ok(0) | Err(_) => break,
            Ok(n) => rem -= n,
        }
    }
    if len > PREWARM_HEAD_BYTES as u64 {
        let tail = PREWARM_TAIL_BYTES.min((len - PREWARM_HEAD_BYTES as u64) as usize);
        if f.seek(SeekFrom::End(-(tail as i64))).is_ok() {
            let mut rem_tail = tail;
            while rem_tail > 0 {
                let want = rem_tail.min(buf.len());
                match f.read(&mut buf[..want]) {
                    Ok(0) | Err(_) => break,
                    Ok(n) => rem_tail -= n,
                }
            }
        }
    }
}


