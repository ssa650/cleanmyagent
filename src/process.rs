use std::path::PathBuf;
use std::process::Stdio;
use std::time::Duration;
use thiserror::Error;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::process::Command;

#[derive(Debug, Error)]
pub enum ProcError {
    #[error("command not found: {0}")]
    NotFound(String),
    #[error("could not run {program}: {message}")]
    Spawn { program: String, message: String },
}

#[derive(Clone, Debug)]
pub struct CommandOptions {
    pub cwd: Option<PathBuf>,
    pub env: Vec<(String, String)>,
    pub env_remove: Vec<String>,
    pub timeout: Duration,
    pub stdin: Option<String>,
}

impl Default for CommandOptions {
    fn default() -> Self {
        Self {
            cwd: None,
            env: Vec::new(),
            env_remove: Vec::new(),
            timeout: Duration::from_secs(30),
            stdin: None,
        }
    }
}

impl CommandOptions {
    pub fn with_cwd(mut self, cwd: impl Into<PathBuf>) -> Self {
        self.cwd = Some(cwd.into());
        self
    }

    pub fn with_env(mut self, key: impl Into<String>, value: impl Into<String>) -> Self {
        self.env.push((key.into(), value.into()));
        self
    }

    pub fn without_env(mut self, key: impl Into<String>) -> Self {
        self.env_remove.push(key.into());
        self
    }

    pub fn with_timeout(mut self, timeout: Duration) -> Self {
        self.timeout = timeout;
        self
    }

    pub fn with_stdin(mut self, input: impl Into<String>) -> Self {
        self.stdin = Some(input.into());
        self
    }
}

#[derive(Clone, Debug)]
pub struct CommandOutput {
    pub exit_code: Option<i32>,
    pub success: bool,
    pub stdout: String,
    pub stderr: String,
    pub timed_out: bool,
}

impl CommandOutput {
    pub fn combined(&self) -> String {
        let mut text = String::new();
        let stderr = self.stderr.trim();
        let stdout = self.stdout.trim();
        if !stderr.is_empty() {
            text.push_str(stderr);
        }
        if !stdout.is_empty() {
            if !text.is_empty() {
                text.push('\n');
            }
            text.push_str(stdout);
        }
        text
    }

    pub fn one_line_error(&self) -> String {
        if self.timed_out {
            return "command timed out".to_string();
        }
        let combined = self.combined();
        let lines: Vec<&str> = combined
            .lines()
            .map(str::trim)
            .filter(|line| {
                !line.is_empty() && !line.starts_with("at ") && !line.starts_with("file://")
            })
            .collect();
        let preferred = lines
            .iter()
            .find(|line| {
                let lower = line.to_ascii_lowercase();
                lower.starts_with("error")
                    || lower.starts_with("typeerror")
                    || lower.starts_with("referenceerror")
                    || lower.contains("not logged in")
                    || lower.contains("not signed in")
                    || lower.contains("unknown")
                    || lower.contains("usage:")
            })
            .or_else(|| lines.last());
        let text = preferred.copied().unwrap_or("");
        let compact = text.split_whitespace().collect::<Vec<_>>().join(" ");
        if compact.chars().count() > 240 {
            format!("{}…", compact.chars().take(239).collect::<String>())
        } else if compact.is_empty() {
            match self.exit_code {
                Some(code) => format!("exited with code {code}"),
                None => "process was terminated".to_string(),
            }
        } else {
            compact
        }
    }
}

fn decode(bytes: Vec<u8>) -> String {
    String::from_utf8_lossy(&bytes).into_owned()
}

/// Runs a local command with piped stdio and a hard timeout.
pub async fn run_command(
    program: &str,
    args: &[String],
    options: &CommandOptions,
) -> Result<CommandOutput, ProcError> {
    let mut command = Command::new(program);
    command
        .args(args)
        .stdin(if options.stdin.is_some() {
            Stdio::piped()
        } else {
            Stdio::null()
        })
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    if let Some(cwd) = &options.cwd {
        command.current_dir(cwd);
    }
    for key in &options.env_remove {
        command.env_remove(key);
    }
    for (key, value) in &options.env {
        command.env(key, value);
    }

    let mut child = command.spawn().map_err(|error| {
        if error.kind() == std::io::ErrorKind::NotFound {
            ProcError::NotFound(program.to_string())
        } else {
            ProcError::Spawn {
                program: program.to_string(),
                message: error.to_string(),
            }
        }
    })?;

    if let Some(input) = &options.stdin {
        if let Some(mut stdin) = child.stdin.take() {
            let bytes = input.as_bytes().to_vec();
            tokio::spawn(async move {
                let _ = stdin.write_all(&bytes).await;
                let _ = stdin.shutdown().await;
            });
        }
    }
    let mut stdout_pipe = child.stdout.take();
    let mut stderr_pipe = child.stderr.take();
    let stdout_task = tokio::spawn(async move {
        let mut buffer = Vec::new();
        if let Some(pipe) = stdout_pipe.as_mut() {
            let _ = pipe.read_to_end(&mut buffer).await;
        }
        decode(buffer)
    });
    let stderr_task = tokio::spawn(async move {
        let mut buffer = Vec::new();
        if let Some(pipe) = stderr_pipe.as_mut() {
            let _ = pipe.read_to_end(&mut buffer).await;
        }
        decode(buffer)
    });

    let (timed_out, status) = match tokio::time::timeout(options.timeout, child.wait()).await {
        Ok(Ok(status)) => (false, Some(status)),
        Ok(Err(_)) => (false, None),
        Err(_) => {
            let _ = child.start_kill();
            let status = child.wait().await.ok();
            (true, status)
        }
    };
    let stdout = stdout_task.await.unwrap_or_default();
    let stderr = stderr_task.await.unwrap_or_default();
    let exit_code = status.and_then(|s| s.code());
    let success = !timed_out && status.map(|s| s.success()).unwrap_or(false);
    Ok(CommandOutput {
        exit_code,
        success,
        stdout,
        stderr,
        timed_out,
    })
}

/// Parses a program string that may contain no shell syntax; extra splitting is rejected.
pub fn program_and_args(program: &str, args: &[&str]) -> (String, Vec<String>) {
    let mut all: Vec<String> = args.iter().map(|s| s.to_string()).collect();
    let mut parts = program.split_whitespace();
    let exe = parts.next().unwrap_or("").to_string();
    for part in parts {
        all.push(part.to_string());
    }
    (exe, all)
}
