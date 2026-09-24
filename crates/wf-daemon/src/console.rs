//! Which pseudoconsole is serving our PTYs (L1 D2b).
//!
//! On Windows there is a choice and it is invisible. The PTY crate prefers a
//! `conpty.dll` the loader can find — which means one beside this binary —
//! over the console that came with the operating system, and VT fidelity
//! varies with which one answers. `scripts/fetch-conpty.ps1` puts the pinned
//! Microsoft pair where the loader looks; this says which one actually
//! answered, because the difference is otherwise silent and nobody would think
//! to ask.
//!
//! **Asked of the process, not of the directory.** The first cut of this
//! checked whether a file called `conpty.dll` sat beside the binary and
//! announced the pinned pair if it did. That is not the same question: the
//! library can fail to load — wrong architecture, a blocked file, a missing
//! export — and the PTY crate then falls back to the inbox console without a
//! word, leaving the log confidently wrong about the one thing it exists to
//! report. So the module list is what is read, and what it names is the truth.
//!
//! Nothing off Windows: a unix pty is the kernel's and there is nothing to
//! choose.

/// What to say at startup about the console behind the sessions, or `None`
/// where the question does not arise.
///
/// Worth calling only once at least one session exists: the PTY crate loads
/// the library when it first makes a pseudoconsole, so before that the honest
/// answer is "nothing yet".
#[cfg(windows)]
pub fn in_use() -> Option<String> {
    Some(match loaded("conpty.dll") {
        Some(path) => format!("console: {path}"),
        None => "console: the one Windows came with; scripts/fetch-conpty.ps1 pins a known pair"
            .to_string(),
    })
}

#[cfg(not(windows))]
pub fn in_use() -> Option<String> {
    None
}

/// Where a module loaded into this process came from, if it is loaded at all.
#[cfg(windows)]
fn loaded(name: &str) -> Option<String> {
    use windows_sys::Win32::System::LibraryLoader::{GetModuleFileNameW, GetModuleHandleW};

    let wide: Vec<u16> = name.encode_utf16().chain([0]).collect();
    // SAFETY: a NUL-terminated name. `GetModuleHandleW` does not load anything
    // and the handle it answers with is borrowed, so there is nothing to free.
    let module = unsafe { GetModuleHandleW(wide.as_ptr()) };
    if module.is_null() {
        return None;
    }
    let mut path = [0u16; 512];
    // SAFETY: the buffer and the length given agree.
    let n = unsafe { GetModuleFileNameW(module, path.as_mut_ptr(), path.len() as u32) };
    if n == 0 {
        return None;
    }
    Some(String::from_utf16_lossy(&path[..n as usize]))
}
