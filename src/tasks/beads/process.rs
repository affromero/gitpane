use std::io::Read;
use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::mpsc;
use std::time::{Duration, Instant};

const TIMEOUT: Duration = Duration::from_secs(20);
const MAX_STDOUT: usize = 512 * 1024;
const MAX_STDERR: usize = 16 * 1024;

pub(super) fn run(binary: &Path, cwd: &Path, args: &[&str]) -> Result<Vec<u8>, String> {
    run_with_limits(binary, cwd, args, TIMEOUT, MAX_STDOUT)
}

pub(super) fn run_with_limits(
    binary: &Path,
    cwd: &Path,
    args: &[&str],
    timeout: Duration,
    max_stdout: usize,
) -> Result<Vec<u8>, String> {
    let mut command = Command::new(binary);
    command.current_dir(cwd).args(args);
    capture_with_limits(&mut command, timeout, max_stdout)
}

fn capture_with_limits(
    command: &mut Command,
    timeout: Duration,
    max_stdout: usize,
) -> Result<Vec<u8>, String> {
    command
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .env("BD_NON_INTERACTIVE", "1")
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("PAGER", "cat")
        .env("NO_COLOR", "1");
    let mut child = crate::git::process::spawn_killable(command).map_err(|error| {
        if error.kind() == std::io::ErrorKind::NotFound {
            "bd is not installed or not on PATH".to_owned()
        } else {
            format!("could not start bd: {error}")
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
                Ok(_) => break 'wait Err("bd output exceeded the size limit".to_owned()),
                Err(error) => break 'wait Err(format!("could not read bd output: {error}")),
            }
        }
        if status.is_none() {
            match child.try_wait() {
                Ok(value) => status = value,
                Err(error) => break Err(format!("could not wait for bd: {error}")),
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
                Err(first_error_line(&stderr, status.code()))
            };
        }
        if Instant::now() >= deadline {
            break Err("bd timed out".to_owned());
        }
        std::thread::sleep(Duration::from_millis(10));
    };
    if result.is_err() && status.is_none() {
        crate::git::process::kill_process_group(&mut child);
        let _ = child.wait();
    }
    crate::git::process::unregister_killable_pid(pid);
    result
}

fn first_error_line(stderr: &[u8], code: Option<i32>) -> String {
    let text = String::from_utf8_lossy(stderr);
    // Skip benign migration notices emitted by bd 1.x on stderr so real errors
    // surface in the status bar / panel error state.
    let first = text
        .lines()
        .map(str::trim)
        .find(|line| !line.is_empty() && !line.starts_with("NOTE: bd --json output format"))
        .or_else(|| text.lines().map(str::trim).find(|line| !line.is_empty()));
    match first {
        Some(line) => line.to_owned(),
        None => match code {
            Some(c) => format!("bd exited with status {c}"),
            None => "bd terminated by signal".to_owned(),
        },
    }
}
