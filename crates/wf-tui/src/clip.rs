//! Putting copied text on the clipboard.
//!
//! **Windows' own clipboard first, on Windows.** The app runs on the machine
//! whose clipboard is wanted — a session on another machine is reached through
//! its daemon, not by running this there — so the platform's clipboard is the
//! right one, and it works in every terminal, which the alternative does not.
//!
//! **Otherwise OSC 52**: the text, base64'd, in an escape sequence that asks
//! the host terminal to put it on the clipboard for us. Windows Terminal,
//! iTerm2, kitty, WezTerm and xterm.js honour it; a terminal that does not
//! ignores it, and the copy is lost without a word. It is also what reaches
//! the right clipboard when this app is itself run over ssh.

use std::io::{self, Write};

/// Put `text` on the clipboard, by whichever way is open.
pub fn copy(text: &str) {
    #[cfg(windows)]
    if windows::copy(text) {
        return;
    }
    let mut out = io::stdout().lock();
    // Nowhere to say a failure: the screen is the app's, and the copy is a
    // convenience whose absence is visible the moment somebody pastes.
    let _ = out.write_all(&osc52(text)).and_then(|()| out.flush());
}

/// The escape sequence that asks the host terminal to set the clipboard.
pub fn osc52(text: &str) -> Vec<u8> {
    let mut out = b"\x1b]52;c;".to_vec();
    out.extend(base64(text.as_bytes()));
    out.push(0x07);
    out
}

/// Standard base64, padded. Twenty lines is less than a dependency.
fn base64(bytes: &[u8]) -> Vec<u8> {
    const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = Vec::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let b = [
            chunk[0],
            chunk.get(1).copied().unwrap_or(0),
            chunk.get(2).copied().unwrap_or(0),
        ];
        let n = (b[0] as u32) << 16 | (b[1] as u32) << 8 | b[2] as u32;
        for i in 0..4 {
            if i <= chunk.len() {
                out.push(ALPHABET[(n >> (18 - 6 * i) & 63) as usize]);
            } else {
                out.push(b'=');
            }
        }
    }
    out
}

#[cfg(windows)]
mod windows {
    use std::ptr;

    use windows_sys::Win32::Foundation::GlobalFree;
    use windows_sys::Win32::System::DataExchange::{
        CloseClipboard, EmptyClipboard, OpenClipboard, SetClipboardData,
    };
    use windows_sys::Win32::System::Memory::{
        GlobalAlloc, GlobalLock, GlobalUnlock, GMEM_MOVEABLE,
    };

    /// The clipboard's format for UTF-16 text. Spelled here rather than taking
    /// a whole feature of the bindings for one number.
    const CF_UNICODETEXT: u32 = 13;

    /// False when the clipboard could not be had — another program holding it
    /// open, most likely — so the caller can try the other way.
    pub fn copy(text: &str) -> bool {
        // Windows' own line ending, so a paste into Notepad is lines.
        let wide: Vec<u16> = text
            .replace('\n', "\r\n")
            .encode_utf16()
            .chain(Some(0))
            .collect();
        // SAFETY: the clipboard is opened, and closed on every path out. The
        // memory handed to it is allocated movable, as it requires, filled
        // through its lock and unlocked before being handed over; once
        // `SetClipboardData` succeeds the system owns it, and it is freed here
        // only when that call failed.
        unsafe {
            if OpenClipboard(ptr::null_mut()) == 0 {
                return false;
            }
            let done = 'set: {
                if EmptyClipboard() == 0 {
                    break 'set false;
                }
                let memory = GlobalAlloc(GMEM_MOVEABLE, wide.len() * 2);
                if memory.is_null() {
                    break 'set false;
                }
                let into = GlobalLock(memory).cast::<u16>();
                if into.is_null() {
                    GlobalFree(memory);
                    break 'set false;
                }
                ptr::copy_nonoverlapping(wide.as_ptr(), into, wide.len());
                GlobalUnlock(memory);
                if SetClipboardData(CF_UNICODETEXT, memory).is_null() {
                    GlobalFree(memory);
                    break 'set false;
                }
                true
            };
            CloseClipboard();
            done
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn base64_pads_each_short_ending() {
        assert_eq!(base64(b""), b"");
        assert_eq!(base64(b"f"), b"Zg==");
        assert_eq!(base64(b"fo"), b"Zm8=");
        assert_eq!(base64(b"foo"), b"Zm9v");
        assert_eq!(base64(b"foobar"), b"Zm9vYmFy");
    }

    #[test]
    fn osc52_asks_for_the_clipboard_and_ends_with_bel() {
        assert_eq!(osc52("hi"), b"\x1b]52;c;aGk=\x07");
    }
}
