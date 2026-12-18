//! Shared bounded subprocess runner for external task providers (`bd`, `gh`,
//! and user-configured custom JSON commands).

use std::io::Read;
use std::process::{Command, Stdio};
use std::sync::mpsc;
use std::time::{Duration, Instant};

pub(crate) const DEFAULT_TIMEOUT: Duration = Duration::from_secs(20);
pub(crate) const DEFAULT_MAX_STDOUT: usize = 512 * 1024;
const MAX_STDERR: usize = 16 * 1024;

/// Run `command` with non-interactive defaults, bounded stdout/stderr caps,
/// and a hard wall-clock timeout that kills the process group on expiry.
pub(crate) fn run_command_checked(
    command: &mut Command,
    label: &str,
    timeout: Duration,
    max_stdout: usize,
    skip_stderr_prefix: Option<&str>,
) -> Result<Vec<u8>, String> {
    command
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("PAGER", "cat")
        .env("NO_COLOR", "1");
    let mut child = crate::git::process::spawn_killable(command).map_err(|error| {
        if error.kind() == std::io::ErrorKind::NotFound {
            format!("{label} is not installed or not on PATH")
        } else {
            format!("could not start {label}: {error}")
        }
    })?;
    let pid = child.id() as i32;
    let (sender, receiver) = mpsc::channel();
    for (index, pipe, limit) in [
        (
            0,
            Box::new(child.stdout.take().expect("piped stdout")) as Box<dyn Read + Send>,
            max_stdout,
        ),
        (
            1,
            Box::new(child.stderr.take().expect("piped stderr")) as Box<dyn Read + Send>,
            MAX_STDERR,
        ),
    ] {
        let sender = sender.clone();
        std::thread::spawn(move || {
            let mut bytes = Vec::new();
            let result = pipe
                .take((limit + 1) as u64)
                .read_to_end(&mut bytes)
                .map(|_| bytes);
            let _ = sender.send((index, result));
        });
    }
    drop(sender);
    let deadline = Instant::now() + timeout;
    let mut outputs = [None, None];
    let mut status = None;
    let result = 'wait: loop {
        while let Ok((index, result)) = receiver.try_recv() {
            match result {
                Ok(bytes) if bytes.len() <= if index == 0 { max_stdout } else { MAX_STDERR } => {
                    outputs[index] = Some(bytes)
                }
                Ok(_) => break 'wait Err(format!("{label} output exceeded the size limit")),
                Err(error) => break 'wait Err(format!("could not read {label} output: {error}")),
            }
        }
        if status.is_none() {
            match child.try_wait() {
                Ok(value) => status = value,
                Err(error) => break Err(format!("could not wait for {label}: {error}")),
            }
        }
        if let Some(status) = status
            && outputs.iter().all(Option::is_some)
        {
            let stdout = outputs[0].take().unwrap_or_default();
            let stderr = outputs[1].take().unwrap_or_default();
            break if status.success() {
                Ok(stdout)
            } else {
                Err(first_error_line(
                    label,
                    &stderr,
                    status.code(),
                    skip_stderr_prefix,
                ))
            };
        }
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            break Err(format!("{label} timed out"));
        }
        if outputs[0].is_none() || outputs[1].is_none() {
            match receiver.recv_timeout(remaining.min(Duration::from_millis(20))) {
                Ok((index, result)) => match result {
                    Ok(bytes)
                        if bytes.len() <= if index == 0 { max_stdout } else { MAX_STDERR } =>
                    {
                        outputs[index] = Some(bytes);
                    }
                    Ok(_) => break 'wait Err(format!("{label} output exceeded the size limit")),
                    Err(error) => {
                        break 'wait Err(format!("could not read {label} output: {error}"));
                    }
                },
                Err(mpsc::RecvTimeoutError::Timeout) => {}
                Err(mpsc::RecvTimeoutError::Disconnected) => {
                    break 'wait Err(format!("{label} output reader terminated unexpectedly"));
                }
            }
        } else {
            std::thread::sleep(remaining.min(Duration::from_millis(5)));
        }
    };
    if result.is_err() && status.is_none() {
        crate::git::process::kill_process_group(&mut child);
        let _ = child.wait();
    }
    crate::git::process::unregister_killable_pid(pid);
    result
}

fn first_error_line(
    label: &str,
    stderr: &[u8],
    code: Option<i32>,
    skip_prefix: Option<&str>,
) -> String {
    let text = String::from_utf8_lossy(stderr);
    let first = text
        .lines()
        .map(str::trim)
        .find(|line| {
            !line.is_empty() && !skip_prefix.is_some_and(|prefix| line.starts_with(prefix))
        })
        .or_else(|| text.lines().map(str::trim).find(|line| !line.is_empty()));
    match first {
        Some(line) => line.to_owned(),
        None => match code {
            Some(c) => format!("{label} exited with status {c}"),
            None => format!("{label} terminated by signal"),
        },
    }
}
