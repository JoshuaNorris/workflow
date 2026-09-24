//! Named pipes, with an access list that names this user and no one else.
//!
//! tokio creates the pipe; the descriptor comes from an SDDL string built
//! around the current user's SID. That is the one `unsafe` route tokio offers
//! (L2 D1 weighed `interprocess`'s safe one and chose tokio's own primitives),
//! and it is kept to this file.
//!
//! The access list is only half of it. Pipe names are machine-wide, so the
//! list says who may open *our* pipe but nothing stops another account
//! creating that name first and answering in our place — and since the app
//! starts a daemon by itself, nobody is watching who replied. So a client
//! checks: the pipe knows which process is serving it, and that process's
//! token has to be this user's or the connection is refused (T5).
//!
//! Single instance is `FILE_FLAG_FIRST_PIPE_INSTANCE` on the first pipe: a
//! second daemon's create fails, and the lock disappears with the process that
//! held it — nothing stale is ever left behind. The accept loop always keeps
//! one idle instance open, or the exclusion would lapse between clients.

use std::ffi::c_void;
use std::io;
use std::os::windows::io::AsRawHandle;
use std::ptr::null_mut;
use std::time::Duration;

use tokio::net::windows::named_pipe::{
    ClientOptions, NamedPipeClient, NamedPipeServer, ServerOptions,
};
use windows_sys::Win32::Foundation::{CloseHandle, LocalFree, HANDLE};
use windows_sys::Win32::Security::Authorization::{
    ConvertSidToStringSidW, ConvertStringSecurityDescriptorToSecurityDescriptorW, SDDL_REVISION_1,
};
use windows_sys::Win32::Security::{
    GetTokenInformation, TokenUser, PSECURITY_DESCRIPTOR, SECURITY_ATTRIBUTES, TOKEN_QUERY,
    TOKEN_USER,
};
use windows_sys::Win32::System::Pipes::GetNamedPipeServerProcessId;
use windows_sys::Win32::System::Threading::{
    GetCurrentProcess, OpenProcess, OpenProcessToken, PROCESS_QUERY_LIMITED_INFORMATION,
};

use super::{already_running, clean};

pub type ServerStream = NamedPipeServer;
pub type ClientStream = NamedPipeClient;

/// `ERROR_PIPE_BUSY`: every instance is taken, and the listener is about to
/// open another.
const PIPE_BUSY: i32 = 231;

/// The pipe for this user and instance. Pipe names are machine-wide, so the
/// user is in the name as well as in the access list.
pub fn address(instance: &str) -> String {
    let user = std::env::var("USERNAME").unwrap_or_default();
    format!(r"\\.\pipe\workflow-{}-{}", clean(&user), clean(instance))
}

pub struct Listener {
    name: String,
    security: Security,
    /// The instance the next client will connect to.
    next: NamedPipeServer,
}

pub fn bind(name: &str) -> io::Result<Listener> {
    let security = Security::current_user_only()?;
    let next = create(name, true, &security).map_err(|e| {
        // Also returned for a mismatched pipe type or a real denial, but a
        // daemon of ours holding the name is by far the likeliest.
        if e.kind() == io::ErrorKind::PermissionDenied {
            already_running()
        } else {
            e
        }
    })?;
    Ok(Listener {
        name: name.to_string(),
        security,
        next,
    })
}

impl Listener {
    pub async fn accept(&mut self) -> io::Result<NamedPipeServer> {
        let connected = self.next.connect().await;
        // A fresh instance goes up before the connected one is handed out, so
        // there is never a moment with no pipe of ours under this name.
        let fresh = create(&self.name, false, &self.security)?;
        let taken = std::mem::replace(&mut self.next, fresh);
        connected.map(|()| taken)
    }
}

fn create(name: &str, first: bool, security: &Security) -> io::Result<NamedPipeServer> {
    let mut options = ServerOptions::new();
    options
        .first_pipe_instance(first)
        .reject_remote_clients(true);
    // SAFETY: `attributes` points at a SECURITY_ATTRIBUTES whose descriptor
    // lives as long as `security`, which outlives the call; the pipe copies
    // what it needs at creation.
    unsafe { options.create_with_security_attributes_raw(name, security.attributes()) }
}

pub async fn connect(name: &str) -> io::Result<NamedPipeClient> {
    // Busy means the daemon is between instances; it is milliseconds away.
    for _ in 0..50 {
        match ClientOptions::new().open(name) {
            Err(e) if e.raw_os_error() == Some(PIPE_BUSY) => {
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
            Ok(pipe) => return ours(&pipe).map(|()| pipe),
            other => return other,
        }
    }
    let pipe = ClientOptions::new().open(name)?;
    ours(&pipe).map(|()| pipe)
}

/// Whether the process answering on this pipe runs as this user (T5).
///
/// The name is machine-wide and first come, first served: another account can
/// create it before our daemon does and serve whatever it likes on it — our
/// keystrokes to something else's terminal, its screen to our pane. The access
/// list on our own pipe cannot help, because in that case the pipe is not
/// ours. Asking who answered is the only question that settles it, and Windows
/// will tell us.
///
/// **Refused when it cannot be answered**, rather than waved through: a server
/// whose process we may not even open is not one to hand a session to.
fn ours(pipe: &NamedPipeClient) -> io::Result<()> {
    let mut server = 0u32;
    // SAFETY: our own pipe handle, and a u32 for the answer.
    let asked = unsafe { GetNamedPipeServerProcessId(pipe.as_raw_handle() as HANDLE, &mut server) };
    if asked == 0 {
        return Err(refused(format!(
            "cannot tell what is serving this name: {}",
            io::Error::last_os_error()
        )));
    }
    let theirs = user_of(server)
        .map_err(|e| refused(format!("cannot tell who is answering on this name: {e}")))?;
    let ours = current_user_sid()
        .map_err(|e| refused(format!("cannot tell who we are ourselves: {e}")))?;
    if theirs != ours {
        return Err(refused(
            "something else has taken this name; it is not our daemon answering".to_string(),
        ));
    }
    Ok(())
}

fn refused(why: String) -> io::Error {
    io::Error::new(io::ErrorKind::PermissionDenied, why)
}

/// The SID of the account a process runs as.
fn user_of(pid: u32) -> io::Result<String> {
    // SAFETY: an open and a close on one handle, checked, with the handle
    // released on every path out.
    unsafe {
        let process = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
        if process.is_null() {
            return Err(io::Error::last_os_error());
        }
        let sid = token_user(process);
        CloseHandle(process);
        sid
    }
}

/// The user a process's token says it is.
///
/// # Safety
/// `process` is an open process handle with `PROCESS_QUERY_LIMITED_INFORMATION`.
unsafe fn token_user(process: HANDLE) -> io::Result<String> {
    let mut token: HANDLE = null_mut();
    if OpenProcessToken(process, TOKEN_QUERY, &mut token) == 0 {
        return Err(io::Error::last_os_error());
    }
    let sid = sid_of(token);
    CloseHandle(token);
    sid
}

/// A security descriptor granting this user full access and nobody else any.
/// `P` protects it from inheriting entries from anywhere.
struct Security {
    descriptor: PSECURITY_DESCRIPTOR,
    attributes: Box<SECURITY_ATTRIBUTES>,
}

// SAFETY: the descriptor is written once, at construction, and only read after
// that; nothing about it is tied to the thread that made it.
unsafe impl Send for Security {}
unsafe impl Sync for Security {}

impl Security {
    fn current_user_only() -> io::Result<Security> {
        let sddl = format!("D:P(A;;GA;;;{})", current_user_sid()?);
        let wide: Vec<u16> = sddl.encode_utf16().chain([0]).collect();
        let mut descriptor: PSECURITY_DESCRIPTOR = null_mut();
        // SAFETY: `wide` is NUL-terminated; on success the descriptor is
        // allocated with LocalAlloc and freed in `Drop`.
        let ok = unsafe {
            ConvertStringSecurityDescriptorToSecurityDescriptorW(
                wide.as_ptr(),
                SDDL_REVISION_1,
                &mut descriptor,
                null_mut(),
            )
        };
        if ok == 0 {
            return Err(io::Error::last_os_error());
        }
        let attributes = Box::new(SECURITY_ATTRIBUTES {
            nLength: std::mem::size_of::<SECURITY_ATTRIBUTES>() as u32,
            lpSecurityDescriptor: descriptor,
            bInheritHandle: 0,
        });
        Ok(Security {
            descriptor,
            attributes,
        })
    }

    fn attributes(&self) -> *mut c_void {
        &*self.attributes as *const SECURITY_ATTRIBUTES as *mut c_void
    }
}

impl Drop for Security {
    fn drop(&mut self) {
        // SAFETY: allocated by ConvertStringSecurityDescriptor…, freed once.
        unsafe { LocalFree(self.descriptor) };
    }
}

/// `S-1-5-21-…`, the SID of the account this process runs as.
fn current_user_sid() -> io::Result<String> {
    // SAFETY: a pseudo-handle to our own process, which needs no closing.
    unsafe { token_user(GetCurrentProcess()) }
}

/// The user a token belongs to, as `S-1-5-21-…`.
///
/// Every buffer is sized from the call that reports the size, and the string
/// the conversion allocates is freed before returning.
///
/// # Safety
/// `token` is an open token handle with `TOKEN_QUERY`.
unsafe fn sid_of(token: HANDLE) -> io::Result<String> {
    let mut len = 0u32;
    GetTokenInformation(token, TokenUser, null_mut(), 0, &mut len);
    // u64s, so the TOKEN_USER read out of it is aligned.
    let mut buf = vec![0u64; (len as usize).div_ceil(8)];
    if GetTokenInformation(token, TokenUser, buf.as_mut_ptr().cast(), len, &mut len) == 0 {
        return Err(io::Error::last_os_error());
    }
    let user = &*(buf.as_ptr() as *const TOKEN_USER);
    let mut text: *mut u16 = null_mut();
    if ConvertSidToStringSidW(user.User.Sid, &mut text) == 0 {
        return Err(io::Error::last_os_error());
    }
    let mut n = 0;
    while *text.add(n) != 0 {
        n += 1;
    }
    let sid = String::from_utf16_lossy(std::slice::from_raw_parts(text, n));
    LocalFree(text.cast());
    Ok(sid)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_sid_is_a_user_sid() {
        let sid = current_user_sid().unwrap();
        assert!(sid.starts_with("S-1-5-"), "{sid}");
    }

    #[test]
    fn a_process_of_ours_answers_with_our_own_sid() {
        // The question a client asks about the daemon, asked about ourselves:
        // by process id, the answer has to be this account.
        assert_eq!(
            user_of(std::process::id()).unwrap(),
            current_user_sid().unwrap()
        );
    }

    #[test]
    fn nothing_is_nobody() {
        // A process id that is not there is an error rather than an answer,
        // which is what makes "cannot tell" a refusal.
        assert!(user_of(3).is_err());
    }
}
