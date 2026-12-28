//! Opening a web address in the browser of the machine the app is on — which
//! is the one the person is at, wherever the session that printed it runs.

/// Open `url`, unless the host terminal is going to.
///
/// VS Code's terminal opens a link that is Ctrl+clicked *and* reports the
/// click, so doing it here as well would open it twice. Windows Terminal opens
/// it and keeps the click to itself, so nothing gets here; a terminal that does
/// neither is what this is for.
pub fn open(url: &str) {
    if std::env::var("TERM_PROGRAM").is_ok_and(|v| v == "vscode") || !is_web(url) {
        return;
    }
    let url = url.to_string();
    // On a thread of its own: a browser that has to start can hold the call up
    // for seconds, and this is the loop that draws. A failure has nowhere to be
    // said, and shows itself: nothing opened.
    let _ = std::thread::Builder::new()
        .name("opening a link".to_string())
        .spawn(move || launch(&url));
}

/// The address came off a screen anything can print on, and what it is handed
/// to would as readily start a program. Only the web gets through.
fn is_web(url: &str) -> bool {
    (url.starts_with("https://") || url.starts_with("http://"))
        && url.chars().all(|c| c.is_ascii_graphic() && c != '"')
}

#[cfg(windows)]
fn launch(url: &str) {
    use std::ptr;
    use windows_sys::Win32::UI::Shell::ShellExecuteW;
    use windows_sys::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;

    let wide = |s: &str| s.encode_utf16().chain([0]).collect::<Vec<u16>>();
    let (verb, url) = (wide("open"), wide(url));
    // SAFETY: both strings are NUL-terminated and outlive the call, and every
    // other pointer is allowed to be null.
    unsafe {
        ShellExecuteW(
            ptr::null_mut(),
            verb.as_ptr(),
            url.as_ptr(),
            ptr::null(),
            ptr::null(),
            SW_SHOWNORMAL,
        );
    }
}

#[cfg(not(windows))]
fn launch(url: &str) {
    use std::process::{Command, Stdio};

    let program = if cfg!(target_os = "macos") {
        "open"
    } else {
        "xdg-open"
    };
    let _ = Command::new(program)
        .arg(url)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status();
}

#[cfg(test)]
mod tests {
    use super::is_web;

    #[test]
    fn only_web_addresses_are_opened() {
        assert!(is_web("https://example.com/a?b=c&d=%20#e"));
        assert!(!is_web("file:///C:/Windows/System32/calc.exe"));
        assert!(!is_web("https://example.com/\" --flag"));
        assert!(!is_web("https://example.com/\u{1b}[0m"));
    }
}
