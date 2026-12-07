use std::io::Read;
use std::process::{Command, Stdio};
use std::sync::mpsc;
use std::time::{Duration, Instant};

const TIMEOUT: Duration = Duration::from_secs(20);
const MAX_STDOUT: usize = 256 * 1024;
const MAX_STDERR: usize = 16 * 1024;

pub(super) fn run(args: &[&str]) -> Result<Vec<u8>, String> {
    run_with_limit(args, MAX_STDOUT)
}

pub(super) fn run_with_limit(args: &[&str], max_stdout: usize) -> Result<Vec<u8>, String> {
    let mut command = Command::new("gh");
    command.args(args);
    capture_with_limit(&mut command, TIMEOUT, max_stdout)
}

#[cfg(all(test, unix))]
fn capture(command: &mut Command, timeout: Duration) -> Result<Vec<u8>, String> {
    capture_with_limit(command, timeout, MAX_STDOUT)
}

fn capture_with_limit(
    command: &mut Command,
    timeout: Duration,
    max_stdout: usize,
) -> Result<Vec<u8>, String> {
    command
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .env("GH_PROMPT_DISABLED", "1")
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("GH_PAGER", "cat")
        .env("PAGER", "cat")
        .env("NO_COLOR", "1");
    let mut child = crate::git::process::spawn_killable(command).map_err(|error| {
        if error.kind() == std::io::ErrorKind::NotFound {
            "gh is not installed or not on PATH".to_owned()
        } else {
            format!("could not start gh: {error}")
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
                Ok(_) => break 'wait Err("gh output exceeded the size limit".to_owned()),
                Err(error) => break 'wait Err(format!("could not read gh output: {error}")),
            }
        }
        if status.is_none() {
            match child.try_wait() {
                Ok(value) => status = value,
                Err(error) => break Err(format!("could not wait for gh: {error}")),
            }
        }
        if let Some(status) = status
            && outputs[0].is_some()
            && outputs[1].is_some()
        {
            if status.success() {
                break Ok(outputs[0].take().expect("stdout checked"));
            }
            let stderr = outputs[1].take().expect("stderr checked");
            let stderr = String::from_utf8_lossy(&stderr).to_ascii_lowercase();
            let message = if stderr.contains("auth")
                || stderr.contains("login")
                || stderr.contains("token")
            {
                "gh authentication failed; check GitHub CLI authentication"
            } else {
                "gh request failed; check GitHub CLI access and network connection"
            };
            break Err(message.to_owned());
        }
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            break Err("gh request timed out".to_owned());
        }
        if outputs[0].is_none() || outputs[1].is_none() {
            match receiver.recv_timeout(remaining.min(Duration::from_millis(20))) {
                Ok((index, result)) => match result {
                    Ok(bytes)
                        if bytes.len() <= if index == 0 { max_stdout } else { MAX_STDERR } =>
                    {
                        outputs[index] = Some(bytes);
                    }
                    Ok(_) => break 'wait Err("gh output exceeded the size limit".to_owned()),
                    Err(error) => break 'wait Err(format!("could not read gh output: {error}")),
                },
                Err(mpsc::RecvTimeoutError::Timeout) => {}
                Err(mpsc::RecvTimeoutError::Disconnected) => {
                    break 'wait Err("gh output reader terminated unexpectedly".to_owned());
                }
            }
        } else {
            std::thread::sleep(remaining.min(Duration::from_millis(5)));
        }
    };
    if result.is_err() {
        crate::git::process::kill_process_group(&mut child);
        let _ = child.wait();
    }
    crate::git::process::unregister_killable_pid(pid);
    result
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    #[test]
    fn bounds_output_and_stops_timed_out_processes() {
        let mut noisy = Command::new("sh");
        noisy.args(["-c", "while :; do printf '%01024d' 0; done"]);
        assert_eq!(
            capture(&mut noisy, Duration::from_secs(3)).unwrap_err(),
            "gh output exceeded the size limit"
        );
        let start = Instant::now();
        let mut slow = Command::new("sh");
        slow.args(["-c", "sleep 5"]);
        assert_eq!(
            capture(&mut slow, Duration::from_millis(50)).unwrap_err(),
            "gh request timed out"
        );
        assert!(start.elapsed() < Duration::from_secs(2));
    }
}
