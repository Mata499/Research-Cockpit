use std::{
    ffi::OsStr,
    fmt,
    io::{self, Read},
    process::{Child, Command, ExitStatus, Output},
    thread,
    time::{Duration, Instant},
};

/// Builds a command that does not allocate a console window on Windows.
///
/// Keep every background command behind this interface so adding a new
/// external tool cannot accidentally reintroduce a flashing console window.
pub fn hidden_command(program: impl AsRef<OsStr>) -> Command {
    let mut command = Command::new(program);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;

        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        command.creation_flags(CREATE_NO_WINDOW);
    }
    command
}

/// Builds the common non-interactive PowerShell adapter used by mail tasks.
pub fn hidden_powershell() -> Command {
    let mut command = hidden_command("powershell.exe");
    command.args([
        "-NoLogo",
        "-NoProfile",
        "-NonInteractive",
        "-ExecutionPolicy",
        "Bypass",
    ]);
    command
}

#[derive(Debug)]
pub enum WaitForOutputError {
    Cancelled,
    TimedOut,
    Process(io::Error),
    Capture(io::Error),
    CapturePanicked,
}

impl fmt::Display for WaitForOutputError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Cancelled => formatter.write_str("process cancelled"),
            Self::TimedOut => formatter.write_str("process timed out"),
            Self::Process(error) => write!(formatter, "process wait failed: {error}"),
            Self::Capture(error) => write!(formatter, "process output capture failed: {error}"),
            Self::CapturePanicked => formatter.write_str("process output capture panicked"),
        }
    }
}

fn capture_in_background<R>(mut reader: R) -> thread::JoinHandle<io::Result<Vec<u8>>>
where
    R: Read + Send + 'static,
{
    thread::spawn(move || {
        let mut bytes = Vec::new();
        reader.read_to_end(&mut bytes)?;
        Ok(bytes)
    })
}

fn captured_bytes(
    handle: Option<thread::JoinHandle<io::Result<Vec<u8>>>>,
) -> Result<Vec<u8>, WaitForOutputError> {
    match handle {
        Some(handle) => handle
            .join()
            .map_err(|_| WaitForOutputError::CapturePanicked)?
            .map_err(WaitForOutputError::Capture),
        None => Ok(Vec::new()),
    }
}

fn terminate(child: &mut Child) {
    let _ = child.kill();
    let _ = child.wait();
}

/// Waits for a child while draining stdout and stderr concurrently.
///
/// `Child::wait_with_output` cannot be cancelled, while polling without
/// draining can deadlock once an output pipe fills. This implementation keeps
/// cancellation and timeout behavior without leaving either pipe unread.
pub fn wait_for_output<F>(
    mut child: Child,
    timeout: Duration,
    poll_interval: Duration,
    is_cancelled: F,
) -> Result<Output, WaitForOutputError>
where
    F: Fn() -> bool,
{
    let stdout = child.stdout.take().map(capture_in_background);
    let stderr = child.stderr.take().map(capture_in_background);
    let started = Instant::now();

    let status: ExitStatus = loop {
        if is_cancelled() {
            terminate(&mut child);
            let _ = captured_bytes(stdout);
            let _ = captured_bytes(stderr);
            return Err(WaitForOutputError::Cancelled);
        }
        if started.elapsed() >= timeout {
            terminate(&mut child);
            let _ = captured_bytes(stdout);
            let _ = captured_bytes(stderr);
            return Err(WaitForOutputError::TimedOut);
        }
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) => thread::sleep(poll_interval),
            Err(error) => {
                terminate(&mut child);
                let _ = captured_bytes(stdout);
                let _ = captured_bytes(stderr);
                return Err(WaitForOutputError::Process(error));
            }
        }
    };

    Ok(Output {
        status,
        stdout: captured_bytes(stdout)?,
        stderr: captured_bytes(stderr)?,
    })
}

/// 运行一个已经配置好 `stdout` / `stderr` 管道的命令，并强制超时。
///
/// 邮件与 OAuth 这类外部调用原来用 `Command::output()` 无限期等待：服务器不响应时
/// 后台 worker 会被永久占住，队列里后续操作全部停滞。这里统一加上时限，超时就杀掉
/// 子进程并返回可读的错误。
pub fn output_with_timeout(
    mut command: Command,
    timeout: Duration,
    action: &str,
) -> Result<Output, String> {
    let child = command
        .spawn()
        .map_err(|error| format!("启动{action}失败：{error}"))?;
    wait_for_output(child, timeout, Duration::from_millis(50), || false).map_err(|error| {
        format!(
            "{action}未能在 {} 秒内完成（{error}），已终止该进程",
            timeout.as_secs()
        )
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::process::Stdio;

    #[test]
    fn powershell_adapter_is_non_interactive_and_profile_free() {
        let command = hidden_powershell();
        let arguments = command
            .get_args()
            .map(|argument| argument.to_string_lossy().into_owned())
            .collect::<Vec<_>>();
        assert!(arguments.contains(&"-NoProfile".to_string()));
        assert!(arguments.contains(&"-NonInteractive".to_string()));
        assert!(arguments.contains(&"Bypass".to_string()));
    }

    fn test_child(mode: &str) -> Child {
        let mut command = hidden_command(std::env::current_exe().expect("current test executable"));
        command
            .args(["child_process_helper", "--nocapture"])
            .env("GRC_EXTERNAL_PROCESS_TEST_CHILD", mode)
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        command.spawn().expect("spawn child test process")
    }

    #[test]
    fn child_process_helper() {
        match std::env::var("GRC_EXTERNAL_PROCESS_TEST_CHILD").as_deref() {
            Ok("output") => {
                println!("captured stdout");
                eprintln!("captured stderr");
            }
            Ok("sleep") => thread::sleep(Duration::from_secs(10)),
            _ => {}
        }
    }

    #[test]
    fn wait_for_output_captures_both_pipes() {
        let output = wait_for_output(
            test_child("output"),
            Duration::from_secs(5),
            Duration::from_millis(10),
            || false,
        )
        .expect("capture child output");

        assert!(output.status.success());
        assert!(String::from_utf8_lossy(&output.stdout).contains("captured stdout"));
        assert!(String::from_utf8_lossy(&output.stderr).contains("captured stderr"));
    }

    #[test]
    fn wait_for_output_enforces_timeout() {
        let result = wait_for_output(
            test_child("sleep"),
            Duration::from_millis(50),
            Duration::from_millis(5),
            || false,
        );

        assert!(matches!(result, Err(WaitForOutputError::TimedOut)));
    }
}
