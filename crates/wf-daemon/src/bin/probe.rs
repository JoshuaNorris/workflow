//! A child that answers questions about the terminal it was given (L1 M1.1).
//!
//! The milestone asked for two things to be verified and neither ever was:
//! that a resize **reaches the child**, and that ConPTY's startup cursor query
//! is answered **on purpose** rather than by luck. Both are questions only the
//! child can answer, so this is the child.
//!
//! A shell could almost do it — `stty size` on unix, `$Host.UI.RawUI` on
//! Windows — but only almost: nothing in PowerShell reads a raw escape reply
//! off its own input without a fight, and two platform-specific one-liners
//! embedded in a test are two things nobody can debug. This asks the platform
//! the same question the way a real program would: the console API on Windows,
//! `TIOCGWINSZ` on unix.
//!
//! * `wf-probe size` — prints `size <cols>x<rows>` and again every time it
//!   changes, so a test can watch a resize arrive rather than assume it did.
//! * `wf-probe cursor` — writes the cursor query, reads whatever comes back on
//!   its own input, and prints it. `cursor none` if nothing came, which is the
//!   failure the test is there to catch.
//!
//! It is a test probe and nothing else runs it. It lives in the daemon crate
//! because that is where the tests that need it are, and a test can only find
//! a binary built by its own package.

use std::io::{Read, Write};
use std::sync::mpsc;
use std::time::Duration;

/// How long `cursor` waits for an answer before reporting that none came.
const PATIENCE: Duration = Duration::from_secs(5);

/// How long `size` runs before giving up on its own. The session it belongs to
/// is normally ended long before this; the bound is so a probe that is somehow
/// orphaned does not sit on a terminal for ever.
const LIFETIME: Duration = Duration::from_secs(60);

fn main() {
    match std::env::args().nth(1).as_deref() {
        Some("size") => size(),
        Some("cursor") => cursor(),
        other => {
            eprintln!("wf-probe: expected `size` or `cursor`, got {other:?}");
            std::process::exit(2);
        }
    }
}

/// The size, whenever it changes. The first line is the size it started at, so
/// a test can tell "it was told" from "it was always that".
fn size() {
    let deadline = std::time::Instant::now() + LIFETIME;
    let mut last = None;
    while std::time::Instant::now() < deadline {
        let now = terminal_size();
        if now != last {
            if let Some((cols, rows)) = now {
                println!("size {cols}x{rows}");
                let _ = std::io::stdout().flush();
            }
            last = now;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
}

/// Ask where the cursor is and say what came back.
///
/// The reply is written by whoever owns the other end of this terminal — for
/// us, the daemon's screen, next to the PTY. On Windows the child is blocked
/// until it arrives, so `cursor none` there means the pseudoconsole never
/// opened at all.
fn cursor() {
    raw();
    print!("\x1b[6n");
    let _ = std::io::stdout().flush();

    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        let mut stdin = std::io::stdin();
        let mut buf = [0u8; 64];
        let mut got = Vec::new();
        loop {
            match stdin.read(&mut buf) {
                Ok(0) | Err(_) => break,
                Ok(n) => {
                    got.extend_from_slice(&buf[..n]);
                    // The report ends in `R`, and nothing else we asked for
                    // is coming.
                    if got.contains(&b'R') {
                        break;
                    }
                }
            }
        }
        let _ = tx.send(got);
    });

    match rx.recv_timeout(PATIENCE) {
        Ok(got) if !got.is_empty() => println!("cursor {}", readable(&got)),
        _ => println!("cursor none"),
    }
    let _ = std::io::stdout().flush();
}

/// The bytes as something that can be read off a screen: no escape in the
/// output, or the test would be looking for a sequence inside a sequence.
fn readable(bytes: &[u8]) -> String {
    let mut out = String::new();
    for &byte in bytes {
        match byte {
            0x1b => out.push_str("<ESC>"),
            b' '..=b'~' => out.push(byte as char),
            other => out.push_str(&format!("<{other:02x}>")),
        }
    }
    out
}

#[cfg(unix)]
fn terminal_size() -> Option<(u16, u16)> {
    let mut size: libc::winsize = unsafe { std::mem::zeroed() };
    // Asked of the output side: the input side of a pipeline may not be a
    // terminal at all.
    let ok = unsafe { libc::ioctl(1, libc::TIOCGWINSZ, &mut size) };
    if ok != 0 || size.ws_col == 0 {
        return None;
    }
    Some((size.ws_col, size.ws_row))
}

/// The console's window, not its buffer: the buffer is wider and taller than
/// what a pseudoconsole is showing, and it is the window that a resize moves.
#[cfg(windows)]
fn terminal_size() -> Option<(u16, u16)> {
    use windows_sys::Win32::System::Console::{
        GetConsoleScreenBufferInfo, GetStdHandle, CONSOLE_SCREEN_BUFFER_INFO, STD_OUTPUT_HANDLE,
    };
    unsafe {
        let handle = GetStdHandle(STD_OUTPUT_HANDLE);
        let mut info: CONSOLE_SCREEN_BUFFER_INFO = std::mem::zeroed();
        if GetConsoleScreenBufferInfo(handle, &mut info) == 0 {
            return None;
        }
        let window = info.srWindow;
        let cols = (window.Right - window.Left + 1).max(0) as u16;
        let rows = (window.Bottom - window.Top + 1).max(0) as u16;
        if cols == 0 {
            return None;
        }
        Some((cols, rows))
    }
}

/// Stop the line discipline eating the reply before we see it.
#[cfg(unix)]
fn raw() {
    unsafe {
        let mut termios: libc::termios = std::mem::zeroed();
        if libc::tcgetattr(0, &mut termios) != 0 {
            return;
        }
        termios.c_lflag &= !(libc::ICANON | libc::ECHO);
        termios.c_cc[libc::VMIN] = 1;
        termios.c_cc[libc::VTIME] = 0;
        libc::tcsetattr(0, libc::TCSANOW, &termios);
    }
}

/// The same thing on Windows, where it is also what turns the reply back into
/// bytes: without `ENABLE_VIRTUAL_TERMINAL_INPUT` the console hands a child
/// key events, and the escape sequence we are waiting for never exists.
#[cfg(windows)]
fn raw() {
    use windows_sys::Win32::System::Console::{
        GetConsoleMode, GetStdHandle, SetConsoleMode, ENABLE_ECHO_INPUT, ENABLE_LINE_INPUT,
        ENABLE_PROCESSED_INPUT, ENABLE_VIRTUAL_TERMINAL_INPUT, STD_INPUT_HANDLE,
    };
    unsafe {
        let handle = GetStdHandle(STD_INPUT_HANDLE);
        let mut mode = 0;
        if GetConsoleMode(handle, &mut mode) == 0 {
            return;
        }
        mode &= !(ENABLE_LINE_INPUT | ENABLE_ECHO_INPUT | ENABLE_PROCESSED_INPUT);
        mode |= ENABLE_VIRTUAL_TERMINAL_INPUT;
        SetConsoleMode(handle, mode);
    }
}
