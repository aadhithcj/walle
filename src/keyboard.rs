// ASUS TUF/ROG keyboard lighting over the ATKACPI control device.
//
// Armoury Crate and GHelper both drive the keyboard this way. The ASUS ACPI
// driver accepts a tiny ioctl payload: a method id, the argument length, and
// the raw ACPI arguments. For the TUF keyboard the arguments are the device id
// followed by the RGB command block (command, mode, R, G, B, speed).

use std::time::Duration;
use windows::Win32::Foundation::{CloseHandle, GENERIC_READ, GENERIC_WRITE, HANDLE};
use windows::Win32::Storage::FileSystem::{
    CreateFileW, FILE_ATTRIBUTE_NORMAL, FILE_SHARE_READ, FILE_SHARE_WRITE, OPEN_EXISTING,
};
use windows::Win32::System::IO::DeviceIoControl;

const ATKACPI_PATH: &str = r"\\.\ATKACPI";
const ATKACPI_CONTROL_CODE: u32 = 0x0022_240C;

const METHOD_DEVS: u32 = 0x5356_4544;
const METHOD_DSTS: u32 = 0x5354_5344;

const DEV_TUF_KB: u32 = 0x0010_0056;
const DEV_TUF_KB2: u32 = 0x0010_005A;

const TUF_CMD_SET: u8 = 0xb3;
const TUF_CMD_SAVE: u8 = 0xb4;
const TUF_MODE_STATIC: u8 = 0;
const TUF_SPEED_NORMAL: u8 = 0xeb;

struct AtkAcpi(HANDLE);

impl Drop for AtkAcpi {
    fn drop(&mut self) {
        unsafe {
            let _ = CloseHandle(self.0);
        }
    }
}

fn open_device() -> Result<AtkAcpi, String> {
    let mut path: Vec<u16> = ATKACPI_PATH.encode_utf16().collect();
    path.push(0);
    unsafe {
        CreateFileW(
            windows::core::PCWSTR(path.as_ptr()),
            GENERIC_READ.0 | GENERIC_WRITE.0,
            FILE_SHARE_READ | FILE_SHARE_WRITE,
            None,
            OPEN_EXISTING,
            FILE_ATTRIBUTE_NORMAL,
            HANDLE::default(),
        )
        .map(AtkAcpi)
        .map_err(|e| format!("ASUS keyboard controller unavailable ({e})"))
    }
}

impl AtkAcpi {
    fn call(&self, method: u32, args: &[u8]) -> Result<[u8; 16], String> {
        let mut input = Vec::with_capacity(8 + args.len());
        input.extend_from_slice(&method.to_le_bytes());
        input.extend_from_slice(&(args.len() as u32).to_le_bytes());
        input.extend_from_slice(args);

        let mut output = [0u8; 16];
        let mut returned = 0u32;
        unsafe {
            DeviceIoControl(
                self.0,
                ATKACPI_CONTROL_CODE,
                Some(input.as_ptr() as *const _),
                input.len() as u32,
                Some(output.as_mut_ptr() as *mut _),
                output.len() as u32,
                Some(&mut returned),
                None,
            )
            .map_err(|e| format!("ASUS ACPI call failed ({e})"))?;
        }
        Ok(output)
    }

    fn device_get(&self, device: u32) -> Result<i32, String> {
        let mut args = [0u8; 8];
        args[..4].copy_from_slice(&device.to_le_bytes());
        let output = self.call(METHOD_DSTS, &args)?;
        Ok(i32::from_le_bytes(output[..4].try_into().unwrap()) - 65536)
    }

    fn device_set(&self, device: u32, params: &[u8]) -> Result<i32, String> {
        let mut args = Vec::with_capacity(4 + params.len());
        args.extend_from_slice(&device.to_le_bytes());
        args.extend_from_slice(params);
        let output = self.call(METHOD_DEVS, &args)?;
        Ok(i32::from_le_bytes(output[..4].try_into().unwrap()))
    }
}

/// True when this machine exposes an ASUS TUF/ROG keyboard RGB endpoint.
pub fn probe() -> bool {
    let Ok(dev) = open_device() else {
        return false;
    };
    [DEV_TUF_KB, DEV_TUF_KB2].into_iter().any(|id| {
        dev.device_get(id)
            .map(|status| status >= 0)
            .unwrap_or(false)
    })
}

/// Apply an RGB color in static mode.
///
/// `persist` stores the color in the keyboard controller so it survives a
/// reboot; regular re-applies use the non-persistent command to avoid wearing
/// the controller's storage.
pub fn set_static_rgb(r: u8, g: u8, b: u8, persist: bool) -> Result<(), String> {
    let dev = open_device()?;
    let command = if persist { TUF_CMD_SAVE } else { TUF_CMD_SET };
    let setting = [command, TUF_MODE_STATIC, r, g, b, TUF_SPEED_NORMAL];

    let mut errors: Vec<String> = Vec::new();

    match dev.device_set(DEV_TUF_KB, &setting) {
        Ok(1) => return Ok(()),
        Ok(code) => errors.push(format!(
            "controller 0x{DEV_TUF_KB:08X} rejected the color (code {code})"
        )),
        Err(e) => errors.push(e),
    }

    // Some TUF/ROG revisions expose only the second RGB endpoint.
    if dev
        .device_get(DEV_TUF_KB2)
        .map(|status| status >= 0)
        .unwrap_or(false)
    {
        let mut apply = setting;
        apply[0] = TUF_CMD_SET;
        match dev.device_set(DEV_TUF_KB2, &apply) {
            Ok(1) => return Ok(()),
            Ok(code) => errors.push(format!(
                "controller 0x{DEV_TUF_KB2:08X} rejected the color (code {code})"
            )),
            Err(e) => errors.push(e),
        }

        let mut save = setting;
        save[0] = TUF_CMD_SAVE;
        match dev.device_set(DEV_TUF_KB2, &save) {
            Ok(1) => return Ok(()),
            Ok(code) => errors.push(format!(
                "controller 0x{DEV_TUF_KB2:08X} rejected the color (code {code})"
            )),
            Err(e) => errors.push(e),
        }
    }

    Err(errors.join("; "))
}

pub fn apply_accent_hex(hex: &str, persist: bool) -> Result<(), String> {
    let (r, g, b) = keyboard_color_for_hex(hex);
    set_static_rgb(r, g, b, persist)
}

/// Key backlights are additive and read much duller than an on-screen swatch,
/// so keyboard colors are pushed toward the top-right of the picker: near-full
/// saturation and brightness while preserving the wallpaper's hue.
const KEYBOARD_SAT_FLOOR: f32 = 0.92;
const KEYBOARD_VAL_FLOOR: f32 = 0.98;

/// Convert a UI accent hex into a color that actually glows on the keyboard.
///
/// Dark wallpapers often yield shadowy, low-value accents (e.g. `#2e1953`).
/// Raising saturation and value keeps the hue recognizable while giving the
/// LEDs a vivid, bright output instead of a muddy one.
pub fn keyboard_color_for_hex(hex: &str) -> (u8, u8, u8) {
    let (r, g, b) = parse_hex(hex).unwrap_or((37, 99, 235));
    let (h, s, v) = rgb_to_hsv(r, g, b);
    hsv_to_rgb(h, s.max(KEYBOARD_SAT_FLOOR), v.max(KEYBOARD_VAL_FLOOR))
}

pub fn keyboard_hex_for_accent(hex: &str) -> String {
    let (r, g, b) = keyboard_color_for_hex(hex);
    format!("#{r:02x}{g:02x}{b:02x}")
}

/// How often an enabled sync refreshes the keyboard. Armoury Crate/GHelper can
/// write their own color on power or profile events; this keeps WALLE's accent
/// on top without hammering the controller.
pub const REFRESH_INTERVAL: Duration = Duration::from_secs(20);

fn parse_hex(hex: &str) -> Option<(u8, u8, u8)> {
    let value = hex.trim().trim_start_matches('#');
    if value.len() != 6 {
        return None;
    }
    let r = u8::from_str_radix(&value[0..2], 16).ok()?;
    let g = u8::from_str_radix(&value[2..4], 16).ok()?;
    let b = u8::from_str_radix(&value[4..6], 16).ok()?;
    Some((r, g, b))
}

fn rgb_to_hsv(r: u8, g: u8, b: u8) -> (f32, f32, f32) {
    let r = r as f32 / 255.0;
    let g = g as f32 / 255.0;
    let b = b as f32 / 255.0;
    let max = r.max(g).max(b);
    let min = r.min(g).min(b);
    let delta = max - min;

    let hue = if delta <= f32::EPSILON {
        0.0
    } else if (max - r).abs() <= f32::EPSILON {
        ((g - b) / delta).rem_euclid(6.0)
    } else if (max - g).abs() <= f32::EPSILON {
        (b - r) / delta + 2.0
    } else {
        (r - g) / delta + 4.0
    };

    let saturation = if max <= f32::EPSILON {
        0.0
    } else {
        delta / max
    };
    (hue / 6.0, saturation, max)
}

fn hsv_to_rgb(h: f32, s: f32, v: f32) -> (u8, u8, u8) {
    let h = h.rem_euclid(1.0) * 6.0;
    let sector = h.floor();
    let fraction = h - sector;
    let p = v * (1.0 - s);
    let q = v * (1.0 - s * fraction);
    let t = v * (1.0 - s * (1.0 - fraction));

    let (r, g, b) = match sector as i32 {
        0 => (v, t, p),
        1 => (q, v, p),
        2 => (p, v, t),
        3 => (p, q, v),
        4 => (t, p, v),
        _ => (v, p, q),
    };

    (
        (r.clamp(0.0, 1.0) * 255.0).round() as u8,
        (g.clamp(0.0, 1.0) * 255.0).round() as u8,
        (b.clamp(0.0, 1.0) * 255.0).round() as u8,
    )
}
