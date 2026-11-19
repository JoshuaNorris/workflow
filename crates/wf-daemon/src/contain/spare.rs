//! Ending an archived session without ending the apps it opened (Windows).
//!
//! Everything a session starts is born into its job, and that includes the
//! browser, the IDE or the viewer an agent opened for the person. Ending the
//! job ends them too, which is right for a session that is being deleted and
//! wrong for one that is being archived: the conversation is what is being put
//! away, not the window the person is still looking at.
//!
//! **What counts as an app** is a process in the job with a visible top-level
//! window of its own, and every process in the job that one started — a
//! browser's renderers have no windows, and ending them would break the
//! window that is being kept. Everything else in the job is ended one process
//! at a time, and the job's kill-on-close limit is lifted so that closing the
//! handle afterwards does not end what was kept.
//!
//! **This is the one place a process walk decides anything**, and it is
//! narrow on purpose: it only ever *spares*. What it cannot see — a window
//! that has not appeared yet, a process the snapshot missed — is ended, which
//! is what would have happened without it.

use std::collections::HashSet;

use windows_sys::core::BOOL;
use windows_sys::Win32::Foundation::{CloseHandle, HWND, LPARAM};
use windows_sys::Win32::System::JobObjects::{
    JobObjectBasicProcessIdList, JobObjectExtendedLimitInformation, QueryInformationJobObject,
    SetInformationJobObject, JOBOBJECT_BASIC_PROCESS_ID_LIST, JOBOBJECT_EXTENDED_LIMIT_INFORMATION,
};
use windows_sys::Win32::System::Threading::{OpenProcess, TerminateProcess, PROCESS_TERMINATE};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    EnumWindows, GetWindowThreadProcessId, IsWindowVisible,
};

use super::windows::{snapshot, KILLED};
use crate::log;

/// The processes in the job that are apps, or were started by one.
pub fn apps_in(job: windows_sys::Win32::Foundation::HANDLE) -> Vec<u32> {
    let members = members(job);
    if members.is_empty() {
        return Vec::new();
    }
    let windowed = windowed();
    let mut kept: Vec<u32> = members
        .iter()
        .copied()
        .filter(|pid| windowed.contains(pid))
        .collect();
    if kept.is_empty() {
        return kept;
    }
    // Down from each app, through the job only: a parent id outside the job
    // may be a recycled number pointing at a stranger, and the job is the one
    // list here that is certainly ours.
    let processes = snapshot();
    let mut at = 0;
    while at < kept.len() {
        let parent = kept[at];
        at += 1;
        for &(pid, ppid) in &processes {
            if ppid == parent && members.contains(&pid) && !kept.contains(&pid) {
                kept.push(pid);
            }
        }
    }
    kept
}

/// Lift the kill-on-close limit, so the job's handle can close without ending
/// what is still in it.
pub fn release(job: windows_sys::Win32::Foundation::HANDLE) {
    let limits: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = unsafe { std::mem::zeroed() };
    // SAFETY: the structure and its size agree, and the class is the one that
    // structure belongs to.
    let ok = unsafe {
        SetInformationJobObject(
            job,
            JobObjectExtendedLimitInformation,
            (&raw const limits).cast(),
            std::mem::size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
        )
    };
    if ok == 0 {
        log(format_args!(
            "could not let go of an archived session's apps ({}); they will close with it",
            std::io::Error::last_os_error()
        ));
    }
}

/// End every process in the job except `kept`. Answers with how many it found
/// to end, so a caller can tell when only the kept ones are left.
pub fn end_all_but(job: windows_sys::Win32::Foundation::HANDLE, kept: &[u32]) -> usize {
    let mut ended = 0;
    for pid in members(job) {
        if kept.contains(&pid) {
            continue;
        }
        ended += 1;
        // SAFETY: plain Win32 on a pid the job says is in it; the handle is
        // closed before moving on. A process that has gone in the meantime
        // fails the open, which is the answer wanted anyway.
        unsafe {
            let handle = OpenProcess(PROCESS_TERMINATE, 0, pid);
            if !handle.is_null() {
                TerminateProcess(handle, KILLED);
                CloseHandle(handle);
            }
        }
    }
    ended
}

/// Every process the job holds right now.
fn members(job: windows_sys::Win32::Foundation::HANDLE) -> Vec<u32> {
    // Room for this many ids, then asked again with more if it was not
    // enough. A session holding thousands of processes is not one to spare.
    let mut room = 256usize;
    loop {
        let offset = std::mem::offset_of!(JOBOBJECT_BASIC_PROCESS_ID_LIST, ProcessIdList);
        let words = offset / std::mem::size_of::<usize>() + room;
        let mut buf = vec![0usize; words];
        let bytes = (words * std::mem::size_of::<usize>()) as u32;
        let mut len = 0u32;
        // SAFETY: the buffer is word-aligned, as large as it says, and starts
        // with the structure the class asks for; nothing is read unless the
        // call succeeded, and never past the count it reports.
        let ok = unsafe {
            QueryInformationJobObject(
                job,
                JobObjectBasicProcessIdList,
                buf.as_mut_ptr().cast(),
                bytes,
                &mut len,
            )
        };
        let list = buf.as_ptr().cast::<JOBOBJECT_BASIC_PROCESS_ID_LIST>();
        // SAFETY: as above; the header is inside the buffer.
        let (assigned, listed) = unsafe {
            (
                (*list).NumberOfAssignedProcesses as usize,
                (*list).NumberOfProcessIdsInList as usize,
            )
        };
        if ok == 0 && assigned <= room {
            return Vec::new();
        }
        if assigned > room && room < 16_384 {
            room = assigned + 64;
            continue;
        }
        let ids = &buf[offset / std::mem::size_of::<usize>()..];
        return ids[..listed.min(room)]
            .iter()
            .map(|&id| id as u32)
            .collect();
    }
}

/// Every process that owns a visible top-level window.
///
/// Owned windows count too. A Windows Forms window kept off the taskbar is
/// given a hidden owner of its own, and it is no less an app for that; erring
/// this way only ever keeps something running that would otherwise have been
/// ended.
fn windowed() -> HashSet<u32> {
    unsafe extern "system" fn each(window: HWND, found: LPARAM) -> BOOL {
        // SAFETY: `found` is the set passed below, alive for the whole of
        // `EnumWindows`, which calls this on the same thread.
        let found = unsafe { &mut *(found as *mut HashSet<u32>) };
        // SAFETY: plain queries on a window handle Windows just handed us.
        unsafe {
            if IsWindowVisible(window) != 0 {
                let mut pid = 0u32;
                GetWindowThreadProcessId(window, &mut pid);
                if pid != 0 {
                    found.insert(pid);
                }
            }
        }
        1
    }
    let mut found = HashSet::new();
    // SAFETY: the callback only touches the set, through the pointer given
    // here, and only during this call.
    unsafe { EnumWindows(Some(each), (&raw mut found) as LPARAM) };
    found
}
