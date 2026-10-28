//! How long since anybody touched this machine's keyboard or mouse.
//!
//! The one thing that can end an "I am working in another app" mark that was
//! forgotten: nothing in a session moves while its person is in Studio Pro,
//! so the sessions cannot say they have gone home. The machine can.

use std::time::Duration;

/// How long the keyboard and mouse have been left alone, anywhere on this
/// machine's desktop — or `None` where the platform will not say.
#[cfg(windows)]
pub fn idle() -> Option<Duration> {
    use windows_sys::Win32::System::SystemInformation::GetTickCount;
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::{GetLastInputInfo, LASTINPUTINFO};

    let mut info = LASTINPUTINFO {
        cbSize: std::mem::size_of::<LASTINPUTINFO>() as u32,
        dwTime: 0,
    };
    // SAFETY: the call writes only into `info`, which lives for the whole
    // call and says its own size as the API asks.
    if unsafe { GetLastInputInfo(&mut info) } == 0 {
        return None;
    }
    // Both are milliseconds since boot in 32 bits, which wrap every 49 days;
    // the wrapping difference is still right across a wrap.
    let now = unsafe { GetTickCount() };
    Some(Duration::from_millis(u64::from(
        now.wrapping_sub(info.dwTime),
    )))
}

/// Nothing portable answers this on unix: X11, Wayland and macOS each have
/// their own. A mark there ends when the machine sleeps or by hand.
#[cfg(not(windows))]
pub fn idle() -> Option<Duration> {
    None
}
