//! The Windows platform primitives ADR 032 needs: job objects that own a
//! child process tree, and named-pipe IPC channels (no loopback TCP sockets).
//!
//! This is the audited FFI boundary for those two features, the same shape as
//! `dynamic.rs` and `napi/`: every `unsafe` call is justified inline.
#![allow(unsafe_code)]

use std::ffi::c_void;
use std::io::{ErrorKind, Read, Write};
use std::net::Shutdown;
use std::os::windows::io::RawHandle;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use windows_sys::Win32::Foundation::{
    CloseHandle, DUPLICATE_SAME_ACCESS, DuplicateHandle, ERROR_BROKEN_PIPE, ERROR_FILE_NOT_FOUND, ERROR_INVALID_HANDLE,
    ERROR_IO_PENDING, ERROR_NO_DATA, ERROR_OPERATION_ABORTED, ERROR_PIPE_BUSY, ERROR_PIPE_CONNECTED, GENERIC_READ,
    GENERIC_WRITE, GetLastError, HANDLE, INVALID_HANDLE_VALUE, WAIT_OBJECT_0, WAIT_TIMEOUT,
};
use windows_sys::Win32::Storage::FileSystem::{
    CreateFileW, FILE_FLAG_OVERLAPPED, FlushFileBuffers, OPEN_EXISTING, PIPE_ACCESS_DUPLEX, ReadFile, WriteFile,
};
use windows_sys::Win32::System::IO::{CancelIoEx, GetOverlappedResult, OVERLAPPED};
use windows_sys::Win32::System::JobObjects::{
    AssignProcessToJobObject, CreateJobObjectW, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
    JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JobObjectExtendedLimitInformation, SetInformationJobObject,
    TerminateJobObject,
};
use windows_sys::Win32::System::Pipes::{
    ConnectNamedPipe, CreateNamedPipeW, DisconnectNamedPipe, PIPE_READMODE_BYTE, PIPE_TYPE_BYTE,
    PIPE_UNLIMITED_INSTANCES, PIPE_WAIT, WaitNamedPipeW,
};
use windows_sys::Win32::System::Threading::{
    CreateEventW, GetCurrentProcess, INFINITE, ResetEvent, SetEvent, WaitForMultipleObjects, WaitForSingleObject,
};

// ----- Job objects ----------------------------------------------------------

/// A job object that owns one child's process tree.
///
/// The job is created with `JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE` so the whole
/// tree dies if the Korvid process exits unexpectedly (the kernel closes the
/// handle). A child that exits on its own disarms the job first
/// ([`Job::disarm`]), so descendants it intentionally left behind survive —
/// matching Unix process-group semantics on a normal exit.
pub(crate) struct Job {
    handle: HANDLE,
}

// SAFETY: a job handle is a kernel object handle, usable from any thread of
// the process; `Job` owns the handle and closes it exactly once in `Drop`.
unsafe impl Send for Job {}
unsafe impl Sync for Job {}

impl Job {
    /// Create an anonymous job and attach `process` (the child's process
    /// handle). Returns `None` when the platform refuses (for example a child
    /// already in a job that disallows nesting); the caller then falls back to
    /// terminating the direct child.
    pub(crate) fn attach(process: RawHandle) -> Option<Self> {
        // SAFETY: null attributes and name create an anonymous job object.
        let handle = unsafe { CreateJobObjectW(std::ptr::null(), std::ptr::null()) };
        if handle.is_null() {
            return None;
        }
        let job = Self { handle };
        if !job.set_kill_on_close(true) {
            return None;
        }
        // SAFETY: both handles are valid; the process handle std returns has
        // PROCESS_SET_QUOTA and PROCESS_TERMINATE.
        if unsafe { AssignProcessToJobObject(job.handle, process as HANDLE) } == 0 {
            return None;
        }
        Some(job)
    }

    fn set_kill_on_close(&self, enabled: bool) -> bool {
        // SAFETY: all-zero is a valid JOBOBJECT_EXTENDED_LIMIT_INFORMATION.
        let mut info: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = unsafe { std::mem::zeroed() };
        if enabled {
            info.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
        }
        // SAFETY: `info` is a live extended-limit struct of the given size.
        unsafe {
            SetInformationJobObject(
                self.handle,
                JobObjectExtendedLimitInformation,
                &info as *const _ as *const c_void,
                std::mem::size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
            ) != 0
        }
    }

    /// Terminate every process in the job (the child and its descendants).
    pub(crate) fn terminate(&self) {
        // SAFETY: `self.handle` is a live job handle owned by this `Job`.
        unsafe {
            TerminateJobObject(self.handle, 1);
        }
    }

    /// Let the remaining processes in the job outlive this handle: clear
    /// `KILL_ON_JOB_CLOSE` so closing the handle on a normal child exit does
    /// not kill descendants. (After [`Job::terminate`] this is a no-op.)
    pub(crate) fn disarm(&self) {
        let _ = self.set_kill_on_close(false);
    }
}

impl Drop for Job {
    fn drop(&mut self) {
        // SAFETY: `self.handle` is owned by this `Job` (disarmed or not) and is
        // closed exactly once here.
        unsafe {
            CloseHandle(self.handle);
        }
    }
}

// ----- Named-pipe IPC -------------------------------------------------------
//
// A `fork` channel on Windows is a duplex byte-mode named pipe
// (`\\.\pipe\korvid-ipc-<random>`) instead of a loopback TCP listener. Both
// handles are opened in overlapped mode: every read/write uses its own
// `OVERLAPPED` with a manual-reset event, so a reader thread can wait on the
// I/O event, a shared cancel event and a timeout at once (the same poll/drain
// shape the Unix socket path gets from `set_read_timeout`/`set_nonblocking`).

/// A NUL-terminated UTF-16 copy of `text` for the `*W` Win32 entry points.
fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain(std::iter::once(0)).collect()
}

/// An owned manual-reset Win32 event.
struct Event(HANDLE);

impl Event {
    fn new() -> std::io::Result<Self> {
        // SAFETY: a null name and attributes create an anonymous manual-reset
        // event; `CreateEventW` returns null on failure.
        let handle = unsafe { CreateEventW(std::ptr::null(), 1, 0, std::ptr::null()) };
        if handle.is_null() {
            return Err(std::io::Error::last_os_error());
        }
        Ok(Self(handle))
    }

    fn reset(&self) {
        // SAFETY: `self.0` is a live event handle owned by this `Event`.
        unsafe {
            ResetEvent(self.0);
        }
    }
}

impl Drop for Event {
    fn drop(&mut self) {
        // SAFETY: `self.0` is owned by this `Event` and closed once.
        unsafe {
            CloseHandle(self.0);
        }
    }
}

/// The cancel signal shared by a pipe stream and its `try_clone` duplicates:
/// signalling it wakes every blocked read/write wait so the stream closes.
struct Cancel {
    event: Event,
    signalled: AtomicBool,
}

impl Cancel {
    fn new() -> std::io::Result<Self> {
        Ok(Self {
            event: Event::new()?,
            signalled: AtomicBool::new(false),
        })
    }

    fn signal(&self) {
        self.signalled.store(true, Ordering::SeqCst);
        // SAFETY: `self.event.0` is a live manual-reset event handle.
        unsafe {
            SetEvent(self.event.0);
        }
    }

    fn is_signalled(&self) -> bool {
        self.signalled.load(Ordering::SeqCst)
    }
}

// SAFETY: a Win32 event is a kernel object usable from any thread (`SetEvent`
// and `WaitForSingleObject` are thread-safe); `signalled` is atomic and the
// event is closed only when the last `Arc` drops.
unsafe impl Send for Cancel {}
unsafe impl Sync for Cancel {}

/// A duplex named-pipe endpoint (overlapped; server or client side).
pub(crate) struct PipeStream {
    /// The pipe handle as an integer, or 0 once `shutdown` closed it.
    handle: AtomicUsize,
    /// The I/O completion event for the operation currently in flight.
    event: Event,
    cancel: Arc<Cancel>,
    read_timeout: Option<Duration>,
    nonblocking: bool,
    /// True on the listener-accepted end: `shutdown` flushes and disconnects
    /// the instance so the client reads the buffered frames before EOF.
    server: bool,
}

// SAFETY: the handle and event are kernel object handles usable from any
// thread; `PipeStream` owns them (the handle is closed once via the atomic
// swap) and the cancel event synchronizes the reader/writer threads.
unsafe impl Send for PipeStream {}
unsafe impl Sync for PipeStream {}

impl PipeStream {
    fn from_handle(handle: HANDLE, event: Event, server: bool) -> std::io::Result<Self> {
        let cancel = Arc::new(Cancel::new()?);
        Ok(Self {
            handle: AtomicUsize::new(handle as usize),
            event,
            cancel,
            read_timeout: None,
            nonblocking: false,
            server,
        })
    }

    fn live_handle(&self) -> std::io::Result<HANDLE> {
        let value = self.handle.load(Ordering::SeqCst);
        if value == 0 {
            return Err(std::io::Error::new(ErrorKind::BrokenPipe, "pipe is closed"));
        }
        Ok(value as HANDLE)
    }

    /// Connect to the server pipe `name` (`\\.\pipe\...`), retrying while the
    /// server has not created its instance yet.
    pub(crate) fn connect(name: &str) -> std::io::Result<Self> {
        let wide_name = wide(name);
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            // SAFETY: `wide_name` is a valid NUL-terminated UTF-16 string.
            let handle = unsafe {
                CreateFileW(
                    wide_name.as_ptr(),
                    GENERIC_READ | GENERIC_WRITE,
                    0,
                    std::ptr::null(),
                    OPEN_EXISTING,
                    FILE_FLAG_OVERLAPPED,
                    std::ptr::null_mut(),
                )
            };
            if handle != INVALID_HANDLE_VALUE {
                let event = Event::new()?;
                return Self::from_handle(handle, event, false);
            }
            let error = unsafe { GetLastError() };
            match error {
                ERROR_PIPE_BUSY => {
                    // SAFETY: the name is valid; waits up to 50 ms for an
                    // instance to become free, then the loop retries.
                    unsafe {
                        WaitNamedPipeW(wide_name.as_ptr(), 50);
                    }
                }
                ERROR_FILE_NOT_FOUND if Instant::now() < deadline => {
                    std::thread::sleep(Duration::from_millis(5));
                }
                _ => return Err(std::io::Error::from_raw_os_error(error as i32)),
            }
            if Instant::now() >= deadline {
                return Err(std::io::Error::new(
                    ErrorKind::TimedOut,
                    "timed out connecting to the IPC pipe",
                ));
            }
        }
    }

    /// Duplicate this endpoint's handle for a second thread (the child's IPC
    /// reader), sharing the cancel signal with it.
    pub(crate) fn try_clone(&self) -> std::io::Result<Self> {
        let handle = self.live_handle()?;
        let mut duplicate: HANDLE = std::ptr::null_mut();
        // SAFETY: both source and target processes are the current process and
        // `handle` is valid.
        let ok = unsafe {
            DuplicateHandle(
                GetCurrentProcess(),
                handle,
                GetCurrentProcess(),
                &mut duplicate,
                0,
                0,
                DUPLICATE_SAME_ACCESS,
            )
        };
        if ok == 0 {
            return Err(std::io::Error::last_os_error());
        }
        let event = match Event::new() {
            Ok(event) => event,
            Err(error) => {
                // SAFETY: `duplicate` is a live handle we just created.
                unsafe {
                    CloseHandle(duplicate);
                }
                return Err(error);
            }
        };
        Ok(Self {
            handle: AtomicUsize::new(duplicate as usize),
            event,
            cancel: self.cancel.clone(),
            read_timeout: self.read_timeout,
            nonblocking: self.nonblocking,
            server: self.server,
        })
    }

    pub(crate) fn set_read_timeout(&mut self, timeout: Option<Duration>) -> std::io::Result<()> {
        self.read_timeout = timeout;
        self.nonblocking = false;
        Ok(())
    }

    pub(crate) fn set_nonblocking(&mut self, nonblocking: bool) -> std::io::Result<()> {
        self.nonblocking = nonblocking;
        Ok(())
    }

    /// Signal EOF/closed to both sides: wake any blocked wait on this endpoint
    /// and its clones, then close the handle (the server also flushes buffered
    /// frames and disconnects its instance so the client reads them before
    /// seeing EOF).
    pub(crate) fn shutdown(&self, _how: Shutdown) -> std::io::Result<()> {
        self.cancel.signal();
        let previous = self.handle.swap(0, Ordering::SeqCst);
        if previous != 0 {
            let handle = previous as HANDLE;
            // SAFETY: `handle` is a live handle owned by this stream (the swap
            // made it ours to close exactly once).
            unsafe {
                if self.server {
                    FlushFileBuffers(handle);
                    DisconnectNamedPipe(handle);
                }
                CloseHandle(handle);
            }
        }
        Ok(())
    }

    fn wait_read(&mut self, buffer: &mut [u8], timeout: Option<Duration>) -> std::io::Result<usize> {
        if buffer.is_empty() {
            return Ok(0);
        }
        let handle = self.live_handle()?;
        if self.cancel.is_signalled() {
            return Err(std::io::Error::new(ErrorKind::BrokenPipe, "pipe is closed"));
        }
        let len = buffer.len().min(u32::MAX as usize) as u32;
        self.event.reset();
        // SAFETY: all-zero is a valid OVERLAPPED; `buffer` is valid for the
        // duration (the operation is completed or cancelled before return).
        let mut overlapped: OVERLAPPED = unsafe { std::mem::zeroed() };
        overlapped.hEvent = self.event.0;
        let mut read = 0u32;
        // SAFETY: `handle` is valid and `overlapped` outlives the call; the
        // pending operation is awaited/cancelled below.
        let ok = unsafe { ReadFile(handle, buffer.as_mut_ptr(), len, &mut read, &mut overlapped) };
        if ok != 0 {
            return Ok(read as usize);
        }
        let error = unsafe { GetLastError() };
        if error != ERROR_IO_PENDING {
            return read_error(error);
        }
        let timeout_ms = match timeout {
            Some(duration) => duration.as_millis().min(u32::MAX as u128) as u32,
            None => INFINITE,
        };
        let handles = [self.event.0, self.cancel.event.0];
        // SAFETY: both handles are valid events; the array outlives the call.
        let wait = unsafe { WaitForMultipleObjects(2, handles.as_ptr(), 0, timeout_ms) };
        if wait == WAIT_OBJECT_0 {
            let mut transferred = 0u32;
            // SAFETY: the event was set for `overlapped` on `handle`.
            if unsafe { GetOverlappedResult(handle, &overlapped, &mut transferred, 0) } != 0 {
                return Ok(transferred as usize);
            }
            return read_error(unsafe { GetLastError() });
        }
        // Timed out, cancelled, or the wait failed: cancel the pending read and
        // wait for it to complete so `buffer`/`overlapped` are no longer in
        // use before we return (or, if data raced in, deliver it).
        // SAFETY: the handle is valid and `overlapped` is the pending request.
        unsafe {
            CancelIoEx(handle, &overlapped);
        }
        let mut transferred = 0u32;
        if unsafe { GetOverlappedResult(handle, &overlapped, &mut transferred, 1) } != 0 {
            return Ok(transferred as usize);
        }
        let error = unsafe { GetLastError() };
        if error == ERROR_OPERATION_ABORTED
            || error == ERROR_INVALID_HANDLE
            || wait == WAIT_TIMEOUT
            || wait == WAIT_OBJECT_0 + 1
        {
            return Err(std::io::Error::new(ErrorKind::WouldBlock, "pipe read timed out"));
        }
        read_error(error)
    }
}

impl Read for PipeStream {
    fn read(&mut self, buffer: &mut [u8]) -> std::io::Result<usize> {
        let timeout = if self.nonblocking {
            Some(Duration::ZERO)
        } else {
            self.read_timeout
        };
        self.wait_read(buffer, timeout)
    }
}

impl Write for PipeStream {
    fn write(&mut self, buffer: &[u8]) -> std::io::Result<usize> {
        if buffer.is_empty() {
            return Ok(0);
        }
        let handle = self.live_handle()?;
        if self.cancel.is_signalled() {
            return Err(std::io::Error::new(ErrorKind::BrokenPipe, "pipe is closed"));
        }
        let len = buffer.len().min(u32::MAX as usize) as u32;
        self.event.reset();
        // SAFETY: all-zero is a valid OVERLAPPED; `buffer` outlives the call.
        let mut overlapped: OVERLAPPED = unsafe { std::mem::zeroed() };
        overlapped.hEvent = self.event.0;
        let mut written = 0u32;
        // SAFETY: `handle` is valid; the pending write is awaited below.
        let ok = unsafe { WriteFile(handle, buffer.as_ptr(), len, &mut written, &mut overlapped) };
        if ok != 0 {
            return Ok(written as usize);
        }
        let error = unsafe { GetLastError() };
        if error != ERROR_IO_PENDING {
            return Err(std::io::Error::from_raw_os_error(error as i32));
        }
        let handles = [self.event.0, self.cancel.event.0];
        // SAFETY: both handles are valid events.
        let wait = unsafe { WaitForMultipleObjects(2, handles.as_ptr(), 0, INFINITE) };
        if wait == WAIT_OBJECT_0 {
            let mut transferred = 0u32;
            if unsafe { GetOverlappedResult(handle, &overlapped, &mut transferred, 0) } != 0 {
                return Ok(transferred as usize);
            }
            let error = unsafe { GetLastError() };
            return Err(std::io::Error::from_raw_os_error(error as i32));
        }
        // SAFETY: cancel the pending write and wait for it before dropping
        // `buffer`/`overlapped`.
        unsafe {
            CancelIoEx(handle, &overlapped);
        }
        let mut transferred = 0u32;
        if unsafe { GetOverlappedResult(handle, &overlapped, &mut transferred, 1) } != 0 && transferred > 0 {
            return Ok(transferred as usize);
        }
        Err(std::io::Error::new(ErrorKind::BrokenPipe, "pipe closed during write"))
    }

    fn flush(&mut self) -> std::io::Result<()> {
        // Writes go straight to the pipe's kernel buffer; nothing is buffered
        // in user space.
        Ok(())
    }
}

impl Drop for PipeStream {
    fn drop(&mut self) {
        let previous = self.handle.swap(0, Ordering::SeqCst);
        if previous != 0 {
            // SAFETY: `previous` is the handle this stream owned and closed once.
            unsafe {
                CloseHandle(previous as HANDLE);
            }
        }
    }
}

/// Map a failed read into an outcome: a closed peer is EOF (`Ok(0)`).
fn read_error(error: u32) -> std::io::Result<usize> {
    match error {
        ERROR_BROKEN_PIPE | ERROR_NO_DATA => Ok(0),
        _ => Err(std::io::Error::from_raw_os_error(error as i32)),
    }
}

/// The server end of a named-pipe IPC channel: owns the pipe name and accepts
/// one client connection per `accept` call.
pub(crate) struct PipeListener {
    name: String,
}

impl PipeListener {
    /// Pick a fresh random pipe name (`\\.\pipe\korvid-ipc-<random>`). The
    /// server instance itself is created in [`accept`](Self::accept).
    pub(crate) fn bind() -> Result<Self, String> {
        let mut random = [0u8; 12];
        getrandom::getrandom(&mut random).map_err(|error| format!("cannot generate an IPC pipe name: {error}"))?;
        let suffix: String = random.iter().map(|byte| format!("{byte:02x}")).collect();
        Ok(Self {
            name: format!("\\\\.\\pipe\\korvid-ipc-{suffix}"),
        })
    }

    pub(crate) fn name(&self) -> &str {
        &self.name
    }

    /// Create a server instance and wait for a client to connect, checking
    /// `stop` every 25 ms so realm teardown can cancel a pending accept.
    pub(crate) fn accept(&self, stop: &AtomicBool) -> Result<PipeStream, String> {
        let wide_name = wide(&self.name);
        // SAFETY: `wide_name` is a valid NUL-terminated UTF-16 string; null
        // security attributes give the current user the default ACL.
        let handle = unsafe {
            CreateNamedPipeW(
                wide_name.as_ptr(),
                PIPE_ACCESS_DUPLEX | FILE_FLAG_OVERLAPPED,
                PIPE_TYPE_BYTE | PIPE_READMODE_BYTE | PIPE_WAIT,
                PIPE_UNLIMITED_INSTANCES,
                64 * 1024,
                64 * 1024,
                0,
                std::ptr::null(),
            )
        };
        if handle == INVALID_HANDLE_VALUE {
            return Err(format!(
                "cannot create the IPC pipe: {}",
                std::io::Error::last_os_error()
            ));
        }
        let event = match Event::new() {
            Ok(event) => event,
            Err(error) => {
                // SAFETY: `handle` is live and owned here.
                unsafe {
                    CloseHandle(handle);
                }
                return Err(format!("cannot create the IPC pipe event: {error}"));
            }
        };
        // SAFETY: all-zero is a valid OVERLAPPED with the event set.
        let mut overlapped: OVERLAPPED = unsafe { std::mem::zeroed() };
        overlapped.hEvent = event.0;
        // SAFETY: `handle` is a fresh server instance and `overlapped` lives
        // for the whole wait below.
        let connected = unsafe { ConnectNamedPipe(handle, &mut overlapped) };
        let mut pending = if connected != 0 {
            false
        } else {
            let error = unsafe { GetLastError() };
            match error {
                ERROR_PIPE_CONNECTED => false,
                ERROR_IO_PENDING => true,
                _ => {
                    // SAFETY: `handle` is live and owned here.
                    unsafe {
                        CloseHandle(handle);
                    }
                    return Err(format!(
                        "IPC connect failed: {}",
                        std::io::Error::from_raw_os_error(error as i32)
                    ));
                }
            }
        };
        while pending {
            if stop.load(Ordering::SeqCst) {
                // SAFETY: cancel the pending connect and wait for it to finish
                // before closing the handle.
                unsafe {
                    CancelIoEx(handle, &overlapped);
                    let mut transferred = 0u32;
                    GetOverlappedResult(handle, &overlapped, &mut transferred, 1);
                    CloseHandle(handle);
                }
                return Err("IPC channel closed".to_owned());
            }
            // SAFETY: `event.0` is a live manual-reset event.
            let wait = unsafe { WaitForSingleObject(event.0, 25) };
            if wait == WAIT_TIMEOUT {
                continue;
            }
            if wait == WAIT_OBJECT_0 {
                let mut transferred = 0u32;
                // SAFETY: `overlapped` is the pending connect on `handle`.
                if unsafe { GetOverlappedResult(handle, &overlapped, &mut transferred, 0) } != 0 {
                    pending = false;
                } else {
                    let error = unsafe { GetLastError() };
                    if error == ERROR_PIPE_CONNECTED {
                        pending = false;
                    } else {
                        // SAFETY: `handle` is live and owned here.
                        unsafe {
                            CloseHandle(handle);
                        }
                        return Err(format!(
                            "IPC connect failed: {}",
                            std::io::Error::from_raw_os_error(error as i32)
                        ));
                    }
                }
            } else {
                // SAFETY: `handle` is live and owned here.
                unsafe {
                    CancelIoEx(handle, &overlapped);
                    let mut transferred = 0u32;
                    GetOverlappedResult(handle, &overlapped, &mut transferred, 1);
                    CloseHandle(handle);
                }
                return Err("IPC connect wait failed".to_owned());
            }
        }
        PipeStream::from_handle(handle, event, true).map_err(|error| {
            // SAFETY: `handle` is live and owned here.
            unsafe {
                CloseHandle(handle);
            }
            format!("cannot configure the IPC pipe: {error}")
        })
    }
}
