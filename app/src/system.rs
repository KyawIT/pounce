//! Small dealings with Windows: preferences, clipboard, start with Windows, tray icon.

use std::{env, ptr};
use windows::{
    Win32::{
        Foundation::{ERROR_SUCCESS, GlobalFree, HANDLE, HGLOBAL, HWND},
        Globalization::{GetLocaleInfoEx, GetUserDefaultUILanguage},
        Graphics::Gdi::{CreateBitmap, DeleteObject},
        System::{
            DataExchange::{CloseClipboard, EmptyClipboard, GetClipboardData, OpenClipboard, SetClipboardData},
            Memory::{GMEM_MOVEABLE, GlobalAlloc, GlobalLock, GlobalSize, GlobalUnlock},
            Ole::CF_UNICODETEXT,
            Registry::{HKEY_CURRENT_USER, REG_SZ, RRF_RT_REG_DWORD, RRF_RT_REG_SZ, RegDeleteKeyValueW, RegGetValueW, RegSetKeyValueW},
        },
        UI::{
            Shell::{NIF_ICON, NIF_MESSAGE, NIF_TIP, NIM_ADD, NIM_DELETE, NOTIFYICONDATAW, Shell_NotifyIconW},
            WindowsAndMessaging::{CreateIconIndirect, GetSystemMetrics, HICON, ICONINFO, SM_CXSMICON},
        },
    },
    core::{HSTRING, PCWSTR, w},
};

const RUN: PCWSTR = w!(r"Software\Microsoft\Windows\CurrentVersion\Run");
pub const PERSONAL: PCWSTR = w!(r"Software\Microsoft\Windows\CurrentVersion\Themes\Personalize");
const RUN_NAME: PCWSTR = w!("Pounce");

pub fn german() -> bool {
    unsafe { GetUserDefaultUILanguage() & 0x3FF == 0x07 }
}

fn number(key: PCWSTR, name: PCWSTR) -> Option<u32> {
    let (mut v, mut size) = (0u32, 4u32);
    (unsafe { RegGetValueW(HKEY_CURRENT_USER, key, name, RRF_RT_REG_DWORD, None, Some((&raw mut v).cast()), Some(&mut size)) } == ERROR_SUCCESS).then_some(v)
}

/// Whether the user writes 1,5 and not 1.5.
pub fn decimal_comma() -> bool {
    let (mut v, mut size) = ([0u16; 8], 16u32);
    let r = unsafe { RegGetValueW(HKEY_CURRENT_USER, w!(r"Control Panel\International"), w!("sDecimal"), RRF_RT_REG_SZ, None, Some(v.as_mut_ptr().cast()), Some(&mut size)) };
    r == ERROR_SUCCESS && v[0] == u16::from(b',')
}

/// The currency of the user's region, such as EUR.
pub fn currency() -> String {
    const LOCALE_SINTLSYMBOL: u32 = 0x15;
    let mut b = [0u16; 10];
    let n = unsafe { GetLocaleInfoEx(PCWSTR::null(), LOCALE_SINTLSYMBOL, Some(&mut b)) };
    String::from_utf16_lossy(&b[..(n.max(1) - 1) as usize]).chars().take(3).collect()
}

pub fn dark() -> bool {
    number(PERSONAL, w!("AppsUseLightTheme")) == Some(0)
}

pub fn theme() -> crate::draw::Theme {
    let accent = number(w!(r"Software\Microsoft\Windows\DWM"), w!("AccentColor")).unwrap_or(0xFFD4_7800).to_le_bytes();
    let dark = dark();
    crate::draw::Theme {
        dark,
        clear: number(PERSONAL, w!("EnableTransparency")) != Some(0),
        // lighter on dark, so that it stands out whatever the colour
        accent: [accent[0], accent[1], accent[2]].map(|c| f32::from(c) / 255.0).map(|c| if dark { c + (1.0 - c) * 0.35 } else { c }),
    }
}

fn command() -> Option<HSTRING> {
    Some(HSTRING::from(format!("\"{}\"", env::current_exe().ok()?.display())))
}

pub fn starts_with_windows() -> bool {
    let (mut v, mut size) = ([0u16; 1024], 2048u32);
    let r = unsafe { RegGetValueW(HKEY_CURRENT_USER, RUN, RUN_NAME, RRF_RT_REG_SZ, None, Some(v.as_mut_ptr().cast()), Some(&mut size)) };
    r == ERROR_SUCCESS && command().is_some_and(|c| v.starts_with(&c))
}

pub fn start_with_windows(on: bool) {
    unsafe {
        if !on {
            let _ = RegDeleteKeyValueW(HKEY_CURRENT_USER, RUN, RUN_NAME);
        } else if let Some(c) = command() {
            let with_end: Vec<u16> = c.iter().copied().chain([0]).collect();
            let _ = RegSetKeyValueW(HKEY_CURRENT_USER, RUN, RUN_NAME, REG_SZ.0, Some(with_end.as_ptr().cast()), 2 * with_end.len() as u32);
        }
    }
}

pub fn copy(window: HWND, text: &str) {
    if text.is_empty() {
        return;
    }
    let units: Vec<u16> = text.encode_utf16().chain([0]).collect();
    unsafe {
        if OpenClipboard(Some(window)).is_err() {
            return;
        }
        let _ = EmptyClipboard();
        if let Ok(memory) = GlobalAlloc(GMEM_MOVEABLE, 2 * units.len()) {
            let p = GlobalLock(memory);
            if !p.is_null() {
                ptr::copy_nonoverlapping(units.as_ptr(), p.cast(), units.len());
                let _ = GlobalUnlock(memory);
            }
            // the clipboard owns the memory once it has taken it
            if p.is_null() || SetClipboardData(u32::from(CF_UNICODETEXT.0), Some(HANDLE(memory.0))).is_err() {
                let _ = GlobalFree(Some(memory));
            }
        }
        let _ = CloseClipboard();
    }
}

pub fn paste(window: HWND) -> Option<String> {
    unsafe {
        OpenClipboard(Some(window)).ok()?;
        let text = GetClipboardData(u32::from(CF_UNICODETEXT.0)).ok().and_then(|h| {
            let memory = HGLOBAL(h.0);
            let p: *const u16 = GlobalLock(memory).cast();
            if p.is_null() {
                return None;
            }
            // no more than a search can hold
            let units = std::slice::from_raw_parts(p, (GlobalSize(memory) / 2).min(1000));
            let end = units.iter().position(|u| *u == 0).unwrap_or(units.len());
            let text = String::from_utf16_lossy(&units[..end]);
            let _ = GlobalUnlock(memory);
            Some(text)
        });
        let _ = CloseClipboard();
        text
    }
}

/// A magnifying glass, white with a dark edge so that it shows on any taskbar.
fn glass() -> Option<HICON> {
    unsafe {
        let n = GetSystemMetrics(SM_CXSMICON).max(16);
        let unit = n as f32 / 16.0;
        let mut data = vec![0u8; (n * n * 4) as usize];
        for (i, p) in data.as_chunks_mut::<4>().0.iter_mut().enumerate() {
            let (x, y) = (((i as i32 % n) as f32 + 0.5) / unit, ((i as i32 / n) as f32 + 0.5) / unit);
            let ring = ((x - 6.5).hypot(y - 6.5) - 4.3).abs();
            let along = ((x - 10.0 + y - 10.0) / 2.0).clamp(0.0, 3.8);
            let handle = (x - 10.0 - along).hypot(y - 10.0 - along);
            let from_line = ring.min(handle);
            let cover = |half: f32| ((half - from_line) * unit + 0.5).clamp(0.0, 1.0);
            let (white, all) = (cover(0.95), cover(1.6) * 0.75);
            let alpha = white + all * (1.0 - white);
            let light = if alpha > 0.0 { white / alpha } else { 0.0 };
            *p = [(light * 255.0) as u8, (light * 255.0) as u8, (light * 255.0) as u8, (alpha * 255.0) as u8];
        }
        let color = CreateBitmap(n, n, 1, 32, Some(data.as_ptr().cast()));
        let mask = CreateBitmap(n, n, 1, 1, Some(vec![0u8; (n * n) as usize].as_ptr().cast()));
        let icon = CreateIconIndirect(&ICONINFO { fIcon: true.into(), hbmMask: mask, hbmColor: color, ..Default::default() });
        let _ = DeleteObject(color.into());
        let _ = DeleteObject(mask.into());
        icon.ok()
    }
}

pub fn tray(window: HWND, message: u32, add: bool, tip: &str) {
    let mut data = NOTIFYICONDATAW { cbSize: size_of::<NOTIFYICONDATAW>() as u32, hWnd: window, uID: 1, uFlags: NIF_ICON | NIF_MESSAGE | NIF_TIP, uCallbackMessage: message, ..Default::default() };
    for (to, from) in data.szTip.iter_mut().zip(tip.encode_utf16().take(127)) {
        *to = from;
    }
    unsafe {
        if add {
            data.hIcon = glass().unwrap_or_default();
        }
        let _ = Shell_NotifyIconW(if add { NIM_ADD } else { NIM_DELETE }, &data);
    }
}
