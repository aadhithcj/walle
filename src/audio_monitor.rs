//! Lightweight WASAPI session monitor borrowed from LiteWallpaper.
//! Only polled when auto-mute on other audio is active and wallpaper audio is unmuted.

use windows::core::Interface;
use windows::Win32::Foundation::S_OK;
use windows::Win32::Media::Audio::{
    eConsole, eMultimedia, eRender, AudioSessionStateActive, IAudioSessionControl2,
    IAudioSessionManager2, IMMDeviceEnumerator, MMDeviceEnumerator,
};
use windows::Win32::System::Com::{
    CoCreateInstance, CoInitializeEx, CoUninitialize, CLSCTX_ALL, COINIT_MULTITHREADED,
};
use windows::Win32::System::Threading::GetCurrentProcessId;

/// Returns true if any other process (excluding Windows System Sounds, WALLE, and
/// active mpv child processes) has an active WASAPI audio playback session.
pub fn other_app_audio_active(ignored_pids: &[u32]) -> bool {
    let own_pid = unsafe { GetCurrentProcessId() };
    let com_inited = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) }.is_ok();
    let result = query_sessions(own_pid, ignored_pids);
    if com_inited {
        unsafe { CoUninitialize() };
    }
    result
}

fn query_sessions(own_pid: u32, ignored_pids: &[u32]) -> bool {
    let Ok(enumerator) = (unsafe {
        CoCreateInstance::<_, IMMDeviceEnumerator>(&MMDeviceEnumerator, None, CLSCTX_ALL)
    }) else {
        return false;
    };

    let device = unsafe { enumerator.GetDefaultAudioEndpoint(eRender, eMultimedia) }
        .or_else(|_| unsafe { enumerator.GetDefaultAudioEndpoint(eRender, eConsole) });
    let Ok(device) = device else {
        return false;
    };

    let Ok(mgr) = (unsafe { device.Activate::<IAudioSessionManager2>(CLSCTX_ALL, None) }) else {
        return false;
    };
    let Ok(list) = (unsafe { mgr.GetSessionEnumerator() }) else {
        return false;
    };
    let count = unsafe { list.GetCount() }.unwrap_or(0);

    for idx in 0..count {
        let Ok(ctrl) = (unsafe { list.GetSession(idx) }) else {
            continue;
        };
        let Ok(ctrl2) = ctrl.cast::<IAudioSessionControl2>() else {
            continue;
        };
        // IsSystemSoundsSession returns S_OK specifically for system sounds (not S_FALSE / error).
        if unsafe { ctrl2.IsSystemSoundsSession() } == S_OK {
            continue;
        }
        let pid = unsafe { ctrl2.GetProcessId() }.unwrap_or(0);
        if pid == 0 || pid == own_pid || ignored_pids.contains(&pid) {
            continue;
        }
        if let Ok(state) = unsafe { ctrl.GetState() } {
            if state == AudioSessionStateActive {
                return true;
            }
        }
    }
    false
}
