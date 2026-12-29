use std::io::{self, Error, ErrorKind, Read};
use std::mem::size_of;
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::os::windows::process::CommandExt;
use std::process::{Child, Command, Output, Stdio};
use std::ptr::null;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, RecvTimeoutError};
use std::time::{Duration, Instant};

use windows_sys::Win32::Foundation::INVALID_HANDLE_VALUE;
use windows_sys::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, TH32CS_SNAPTHREAD, THREADENTRY32, Thread32First, Thread32Next,
};
use windows_sys::Win32::System::Threading::{
    CREATE_NO_WINDOW, CREATE_SUSPENDED, OpenThread, ResumeThread, THREAD_SUSPEND_RESUME,
};

use windows_sys::Win32::System::JobObjects::{
    AssignProcessToJobObject, CreateJobObjectW, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
    JOBOBJECT_BASIC_LIMIT_INFORMATION, JOBOBJECT_EXTENDED_LIMIT_INFORMATION,
    JobObjectExtendedLimitInformation, SetInformationJobObject,
};

/// Owns a non-inheritable job that terminates its processes when dropped.
pub(crate) struct Job {
    handle: OwnedHandle,
}

impl Job {
    pub(crate) fn new() -> io::Result<Self> {
        // SAFETY: Null attributes create a non-inheritable handle. A null name
        // creates a new unnamed job owned by this process.
        let handle = unsafe { CreateJobObjectW(null(), null()) };
        if handle.is_null() {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: CreateJobObjectW returned a new, valid owned handle.
        let handle = unsafe { OwnedHandle::from_raw_handle(handle) };
        let limits = JOBOBJECT_EXTENDED_LIMIT_INFORMATION {
            BasicLimitInformation: JOBOBJECT_BASIC_LIMIT_INFORMATION {
                LimitFlags: JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
                ..Default::default()
            },
            ..Default::default()
        };
        // SAFETY: The handle and the limits structure remain valid for the
        // call, and the size matches the selected information class.
        let success = unsafe {
            SetInformationJobObject(
                handle.as_raw_handle(),
                JobObjectExtendedLimitInformation,
                &limits as *const _ as *const _,
                size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
            )
        };
        if success == 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(Self { handle })
    }

    /// Attach the child immediately after spawning it.
    pub(crate) fn attach(&self, child: &Child) -> io::Result<()> {
        // SAFETY: Both handles are valid and remain owned by their callers.
        let success =
            unsafe { AssignProcessToJobObject(self.handle.as_raw_handle(), child.as_raw_handle()) };
        if success == 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(())
    }
}

/// The stable Child API does not expose the primary thread handle. A newly
/// started suspended process has one thread. Find it only after attaching the
/// job so even a launcher that immediately runs another program is contained.
fn resume(child: &Child) -> io::Result<()> {
    // SAFETY: this flag takes no process handle and returns a new snapshot.
    let snapshot = unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPTHREAD, 0) };
    if snapshot == INVALID_HANDLE_VALUE {
        return Err(Error::last_os_error());
    }
    // SAFETY: the successful call returned an owned, non-inheritable handle.
    let snapshot = unsafe { OwnedHandle::from_raw_handle(snapshot) };
    let mut entry = THREADENTRY32 {
        dwSize: size_of::<THREADENTRY32>() as u32,
        ..Default::default()
    };
    // SAFETY: the snapshot is alive and entry has its size set for each call.
    let mut more = unsafe { Thread32First(snapshot.as_raw_handle(), &mut entry) };
    while more != 0 {
        // Tool Help can return a shorter entry than the structure we passed.
        let owner_end = std::mem::offset_of!(THREADENTRY32, th32OwnerProcessID) + size_of::<u32>();
        if entry.dwSize as usize >= owner_end && entry.th32OwnerProcessID == child.id() {
            // SAFETY: request only resume access to our suspended child.
            let thread = unsafe { OpenThread(THREAD_SUSPEND_RESUME, 0, entry.th32ThreadID) };
            if thread.is_null() {
                return Err(Error::last_os_error());
            }
            // SAFETY: OpenThread succeeded and this is the only owner.
            let thread = unsafe { OwnedHandle::from_raw_handle(thread) };
            // SAFETY: thread remains open for the duration of this call.
            if unsafe { ResumeThread(thread.as_raw_handle()) } == u32::MAX {
                return Err(Error::last_os_error());
            }
            return Ok(());
        }
        entry.dwSize = size_of::<THREADENTRY32>() as u32;
        // SAFETY: same live snapshot and initialized destination as above.
        more = unsafe { Thread32Next(snapshot.as_raw_handle(), &mut entry) };
    }
    Err(Error::last_os_error())
}

type Chunk = io::Result<(bool, Vec<u8>)>;

fn drain(mut reader: impl Read, stderr: bool, tx: mpsc::SyncSender<Chunk>) {
    let mut buffer = [0; 8192];
    loop {
        match reader.read(&mut buffer) {
            Ok(0) => break,
            Ok(n) => {
                if tx.send(Ok((stderr, buffer[..n].to_vec()))).is_err() {
                    break;
                }
            }
            Err(e) => {
                let _ = tx.send(Err(e));
                break;
            }
        }
    }
}

fn collect(
    child: &mut Child,
    rx: mpsc::Receiver<Chunk>,
    timeout: Duration,
    cancelled: &AtomicBool,
) -> io::Result<Output> {
    let started = Instant::now();
    let mut stdout = Vec::new();
    let mut stderr = Vec::new();
    let mut exited = None;
    let tick = Duration::from_millis(20);
    loop {
        if cancelled.load(Ordering::Relaxed) {
            return Err(Error::new(
                ErrorKind::Interrupted,
                "session probe cancelled",
            ));
        }
        if started.elapsed() >= timeout {
            return Err(Error::new(ErrorKind::TimedOut, "session process timed out"));
        }
        let status = child.try_wait()?;
        if status.is_some()
            && exited.get_or_insert_with(Instant::now).elapsed() > Duration::from_secs(1)
        {
            return Err(Error::new(
                ErrorKind::UnexpectedEof,
                "session pipes remained open",
            ));
        }
        match rx.recv_timeout(tick) {
            Ok(chunk) => {
                let (is_err, bytes) = chunk?;
                if stdout.len() + stderr.len() + bytes.len() > super::liveness::MAX_OUTPUT {
                    return Err(Error::new(
                        ErrorKind::InvalidData,
                        "session output exceeds the size limit",
                    ));
                }
                if is_err {
                    stderr.extend(bytes);
                } else {
                    stdout.extend(bytes);
                }
            }
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => {
                if let Some(status) = status {
                    return Ok(Output {
                        status,
                        stdout,
                        stderr,
                    });
                }
                std::thread::sleep(tick);
            }
        }
    }
}

pub(crate) fn cancellable_probe(
    command: &mut Command,
    timeout: Duration,
    cancelled: &AtomicBool,
) -> io::Result<Output> {
    if cancelled.load(Ordering::Relaxed) {
        return Err(Error::new(
            ErrorKind::Interrupted,
            "session probe cancelled",
        ));
    }
    let job = Job::new()?;
    let mut child = command
        .creation_flags(CREATE_SUSPENDED | CREATE_NO_WINDOW)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()?;
    if let Err(error) = job.attach(&child).and_then(|()| resume(&child)) {
        let _ = child.kill();
        let _ = child.wait();
        return Err(error);
    }
    let stdout = child.stdout.take().expect("piped stdout");
    let stderr = child.stderr.take().expect("piped stderr");
    std::thread::scope(move |scope| {
        let (out, incoming) = mpsc::sync_channel(4);
        let err = out.clone();
        scope.spawn(move || drain(stdout, false, out));
        scope.spawn(move || drain(stderr, true, err));
        let result = collect(&mut child, incoming, timeout, cancelled);
        // Closing the job stops descendants and lets both readers finish
        // before the scope joins them, including on timeout or cancellation.
        drop(job);
        let _ = child.wait();
        result
    })
}
