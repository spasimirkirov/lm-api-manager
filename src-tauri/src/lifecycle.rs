//! The server ends with Pal Engine: when its stdin closes or the parent process is gone.

use std::io::Read;

use tokio::sync::mpsc::UnboundedSender;

pub fn watch_stdin(stop: UnboundedSender<&'static str>) {
    std::thread::spawn(move || {
        let mut stdin = std::io::stdin();
        let mut buffer = [0u8; 4096];
        while matches!(stdin.read(&mut buffer), Ok(n) if n > 0) {}
        let _ = stop.send("stdin closed");
    });
}

/// False when the parent cannot be watched (it is already gone). A handle is opened once at
/// start, so a reused PID is never mistaken for the parent.
#[cfg(windows)]
pub fn watch_parent(pid: u32, stop: UnboundedSender<&'static str>) -> bool {
    use windows_sys::Win32::Foundation::{CloseHandle, WAIT_OBJECT_0};
    use windows_sys::Win32::System::Threading::{OpenProcess, WaitForSingleObject, INFINITE, PROCESS_SYNCHRONIZE};

    let handle = unsafe { OpenProcess(PROCESS_SYNCHRONIZE, 0, pid) };
    if handle.is_null() {
        return false;
    }
    if unsafe { WaitForSingleObject(handle, 0) } == WAIT_OBJECT_0 {
        unsafe { CloseHandle(handle) };
        return false;
    }
    let raw = handle as usize;
    std::thread::spawn(move || {
        let handle = raw as windows_sys::Win32::Foundation::HANDLE;
        unsafe {
            WaitForSingleObject(handle, INFINITE);
            CloseHandle(handle);
        }
        let _ = stop.send("parent process exited");
    });
    true
}

#[cfg(not(windows))]
pub fn watch_parent(_pid: u32, _stop: UnboundedSender<&'static str>) -> bool {
    true
}
