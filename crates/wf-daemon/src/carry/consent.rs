//! Asking the person at the desktop, in a window, before a secret goes or an
//! agent ends something ([`crate::mcp`]).
//!
//! In a window and not in the session, because the session is what is asking:
//! a yes it could type for itself would be no yes at all. It comes from the
//! desktop's own daemon, so nothing has to be open, and what the app and a
//! daemon say to each other is not changed.
//!
//! It is OK and Cancel rather than Yes and No, with Cancel the one chosen: the
//! person is often typing into something else when one of these appears, and
//! Windows takes a bare `y` for Yes. Typed at it by accident, Enter is a no.

use std::io;
use std::time::Duration;

use super::fail;

/// One at a time, so two are never on top of each other.
static ASKING: std::sync::Mutex<()> = std::sync::Mutex::new(());

/// Whether they said yes. Waits as long as it takes, or for `patience`.
pub fn ask(title: &'static str, question: String, patience: Option<Duration>) -> io::Result<bool> {
    let (tell, told) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let _one = ASKING
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let _ = tell.send(window(title, &question));
    });
    let answer = match patience {
        Some(patience) => told.recv_timeout(patience).ok(),
        None => told.recv().ok(),
    };
    answer.unwrap_or_else(|| fail("nobody answered the question on the desktop's screen"))
}

#[cfg(windows)]
fn window(title: &str, question: &str) -> io::Result<bool> {
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        MessageBoxW, IDCANCEL, IDOK, MB_DEFBUTTON2, MB_ICONWARNING, MB_OKCANCEL, MB_TOPMOST,
    };
    let wide = |text: &str| text.encode_utf16().chain([0]).collect::<Vec<u16>>();
    let (text, title) = (wide(question), wide(title));
    let style = MB_OKCANCEL | MB_ICONWARNING | MB_DEFBUTTON2 | MB_TOPMOST;
    // SAFETY: both strings end in a zero and outlive the call; no owner window.
    let said = unsafe { MessageBoxW(std::ptr::null_mut(), text.as_ptr(), title.as_ptr(), style) };
    match said {
        IDOK => Ok(true),
        IDCANCEL => Ok(false),
        _ => fail("the question could not be shown on the desktop's screen"),
    }
}

/// Nowhere to ask is a no: a secret must not go because of what a machine
/// lacks.
#[cfg(not(windows))]
fn window(_title: &str, _question: &str) -> io::Result<bool> {
    fail("this has to be agreed to on the desktop's screen, and this system has no way to ask")
}

/// What the window is headed, for something private leaving a machine.
pub const SECRET: &str = "Workflow: send a secret?";
/// And for something an agent wants to end or delete (M3.31).
pub const ACTION: &str = "Workflow: let an agent do this?";

/// Something from another machine, made safe to put in the question: it must
/// not be able to add lines to it, or be shown in another order than it is in.
pub fn shown(text: &str) -> io::Result<String> {
    if text.chars().count() > 400 {
        return fail("that name is too long to be shown to anyone");
    }
    Ok(text
        .chars()
        .map(|c| {
            let hidden = matches!(c, '\u{200b}'..='\u{200f}' | '\u{2028}'..='\u{202e}'
                | '\u{2060}'..='\u{206f}' | '\u{feff}');
            if c.is_control() || hidden {
                '?'
            } else {
                c
            }
        })
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_name_cannot_add_to_the_question() {
        assert_eq!(shown("A\r\nTo: x\u{202e}").unwrap(), "A??To: x?");
        assert!(shown(&"a".repeat(401)).is_err());
    }
}
