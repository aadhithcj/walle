//! Zero-hook system-wide hotkeys using Win32 RegisterHotKey on WALLE's message window.

use std::sync::atomic::{AtomicBool, Ordering};
use windows::Win32::Foundation::HWND;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    RegisterHotKey, UnregisterHotKey, HOT_KEY_MODIFIERS, MOD_ALT, MOD_CONTROL, MOD_NOREPEAT,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(i32)]
pub enum HotkeyAction {
    PauseResume = 1,
    MuteToggle = 2,
    NextWallpaper = 3,
    PrevWallpaper = 4,
}

impl HotkeyAction {
    pub fn from_id(id: i32) -> Option<Self> {
        match id {
            1 => Some(Self::PauseResume),
            2 => Some(Self::MuteToggle),
            3 => Some(Self::NextWallpaper),
            4 => Some(Self::PrevWallpaper),
            _ => None,
        }
    }
}

static HOTKEYS_ACTIVE: AtomicBool = AtomicBool::new(false);

pub fn hotkeys_registered() -> bool {
    HOTKEYS_ACTIVE.load(Ordering::Relaxed)
}

pub fn apply_hotkeys(hwnd_raw: isize, enabled: bool) -> bool {
    if hwnd_raw == 0 {
        HOTKEYS_ACTIVE.store(false, Ordering::Relaxed);
        return false;
    }
    let hwnd = HWND(hwnd_raw as *mut _);
    for id in 1..=4 {
        unsafe {
            let _ = UnregisterHotKey(hwnd, id);
        }
    }
    if !enabled {
        HOTKEYS_ACTIVE.store(false, Ordering::Relaxed);
        return true;
    }

    let mods = HOT_KEY_MODIFIERS(MOD_CONTROL.0 | MOD_ALT.0 | MOD_NOREPEAT.0);
    // VK_P = 0x50, VK_M = 0x4D, VK_RIGHT = 0x27, VK_LEFT = 0x25
    let bindings: [(i32, u32); 4] = [
        (HotkeyAction::PauseResume as i32, 0x50),
        (HotkeyAction::MuteToggle as i32, 0x4D),
        (HotkeyAction::NextWallpaper as i32, 0x27),
        (HotkeyAction::PrevWallpaper as i32, 0x25),
    ];

    let mut all_ok = true;
    for (id, vk) in bindings {
        if unsafe { RegisterHotKey(hwnd, id, mods, vk) }.is_err() {
            all_ok = false;
        }
    }
    HOTKEYS_ACTIVE.store(all_ok, Ordering::Relaxed);
    all_ok
}
