#![allow(dead_code)]

use serde_json::Value;
use sha2::{Digest, Sha256};
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

pub fn shell_quote(value: &str) -> String {
    format!("'{}'", value.replace('\'', "'\\''"))
}

pub fn fixture_path(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests")
        .join("fixtures")
        .join(name)
}

pub fn write_script(path: &Path, body: &str) {
    use std::os::unix::fs::PermissionsExt;
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).unwrap();
    }
    std::fs::write(path, body).unwrap();
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).unwrap();
}

pub fn write_json(path: &Path, value: &Value) {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).unwrap();
    }
    std::fs::write(path, serde_json::to_string_pretty(value).unwrap()).unwrap();
}

pub fn read_json(path: &Path) -> Value {
    serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap()
}

pub fn sha256_bytes(bytes: &[u8]) -> String {
    let digest = Sha256::digest(bytes);
    digest.iter().map(|byte| format!("{byte:02x}")).collect()
}

pub fn sha256_file(path: &Path) -> String {
    sha256_bytes(&std::fs::read(path).unwrap())
}

pub fn parse_json_output(output: &Output) -> Value {
    let stdout = String::from_utf8_lossy(&output.stdout);
    serde_json::from_str(stdout.trim()).unwrap_or_else(|error| {
        panic!(
            "stdout was not JSON ({error}):\nstdout:\n{}\nstderr:\n{}",
            stdout,
            String::from_utf8_lossy(&output.stderr)
        )
    })
}

/// Isolated environment for one test. Never points at real agent profiles.
pub struct TestEnv {
    pub temp: tempfile::TempDir,
    pub root: PathBuf,
    pub home: PathBuf,
    pub cma_home: PathBuf,
    pub codex_default: PathBuf,
    pub codex_deepseek: PathBuf,
    pub claude_home: PathBuf,
}

impl TestEnv {
    pub fn new() -> Self {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().to_path_buf();
        let home = root.join("home");
        let cma_home = root.join("cma-home");
        let codex_default = root.join("profiles").join("codex-default");
        let codex_deepseek = root.join("profiles").join("codex-deepseek");
        let claude_home = root.join("profiles").join("claude-default");
        for dir in [
            &home,
            &cma_home,
            &codex_default,
            &codex_deepseek,
            &claude_home,
            &root.join("xdg-config"),
            &root.join("xdg-data"),
            &root.join("xdg-state"),
            &root.join("xdg-cache"),
        ] {
            std::fs::create_dir_all(dir).unwrap();
        }
        Self {
            temp,
            root,
            home,
            cma_home,
            codex_default,
            codex_deepseek,
            claude_home,
        }
    }

    pub fn path(&self, relative: &str) -> PathBuf {
        let path = self.root.join(relative);
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).unwrap();
        }
        path
    }

    pub fn cma_command(&self) -> Command {
        let mut command = Command::new(env!("CARGO_BIN_EXE_cma"));
        command
            .current_dir(&self.root)
            .env("HOME", &self.home)
            .env("CLEANMYAGENT_HOME", &self.cma_home)
            .env("XDG_CONFIG_HOME", self.root.join("xdg-config"))
            .env("XDG_DATA_HOME", self.root.join("xdg-data"))
            .env("XDG_STATE_HOME", self.root.join("xdg-state"))
            .env("XDG_CACHE_HOME", self.root.join("xdg-cache"))
            .env("CODEX_HOME", &self.codex_default)
            .env("CLAUDE_CONFIG_DIR", &self.claude_home)
            .env_remove("CLEANMYAGENT_OPENCODE_SERVER")
            .env_remove("OPENCODE_PASSWORD")
            .env_remove("OPENCODE_SERVER_PASSWORD")
            .env_remove("OPENAI_API_KEY")
            .env_remove("ANTHROPIC_API_KEY")
            .env_remove("OPENROUTER_API_KEY")
            .env("NO_COLOR", "1");
        command
    }

    pub fn codex_wrapper(&self, name: &str, config_path: &Path, log_path: &Path) -> PathBuf {
        let path = self.root.join("bin").join(name);
        let body = format!(
            "#!/bin/sh\nFAKE_CODEX_CONFIG={} FAKE_CODEX_LOG={} exec python3 {} \"$@\"\n",
            shell_quote(&config_path.to_string_lossy()),
            shell_quote(&log_path.to_string_lossy()),
            shell_quote(&fixture_path("fake_codex.py").to_string_lossy())
        );
        write_script(&path, &body);
        path
    }

    pub fn codex_dispatcher(&self, name: &str, config_dir: &Path, log_path: &Path) -> PathBuf {
        let path = self.root.join("bin").join(name);
        let body = format!(
            "#!/bin/sh\nFAKE_CODEX_CONFIG_DIR={} FAKE_CODEX_LOG={} exec python3 {} \"$@\"\n",
            shell_quote(&config_dir.to_string_lossy()),
            shell_quote(&log_path.to_string_lossy()),
            shell_quote(&fixture_path("fake_codex.py").to_string_lossy())
        );
        write_script(&path, &body);
        path
    }

    pub fn claude_wrapper(&self, name: &str, config_path: &Path, log_path: &Path) -> PathBuf {
        let path = self.root.join("bin").join(name);
        let body = format!(
            "#!/bin/sh\nFAKE_CLAUDE_CONFIG={} FAKE_CLAUDE_LOG={} exec python3 {} \"$@\"\n",
            shell_quote(&config_path.to_string_lossy()),
            shell_quote(&log_path.to_string_lossy()),
            shell_quote(&fixture_path("fake_claude_helper.py").to_string_lossy())
        );
        write_script(&path, &body);
        path
    }

    pub fn opencode_wrapper(
        &self,
        name: &str,
        config_path: &Path,
        state_path: &Path,
        log_path: &Path,
    ) -> PathBuf {
        let path = self.root.join("bin").join(name);
        let body = format!(
            "#!/bin/sh\nFAKE_OPENCODE_CONFIG={} FAKE_OPENCODE_STATE={} FAKE_OPENCODE_LOG={} exec python3 {} \"$@\"\n",
            shell_quote(&config_path.to_string_lossy()),
            shell_quote(&state_path.to_string_lossy()),
            shell_quote(&log_path.to_string_lossy()),
            shell_quote(&fixture_path("fake_opencode.py").to_string_lossy())
        );
        write_script(&path, &body);
        path
    }

    pub fn launch_wrapper(
        &self,
        name: &str,
        kind: &str,
        log_path: &Path,
        exit_code: Option<i32>,
    ) -> PathBuf {
        let path = self.root.join("bin").join(name);
        let exit_line = exit_code
            .map(|code| format!("FAKE_LAUNCH_EXIT={code} "))
            .unwrap_or_default();
        let body = format!(
            "#!/bin/sh\nFAKE_LAUNCH_KIND={} FAKE_LAUNCH_LOG={} {}exec python3 {} \"$@\"\n",
            shell_quote(kind),
            shell_quote(&log_path.to_string_lossy()),
            exit_line,
            shell_quote(&fixture_path("fake_launch.py").to_string_lossy())
        );
        write_script(&path, &body);
        path
    }

    pub fn run_cma(&self, args: &[&str]) -> Output {
        self.cma_command().args(args).output().unwrap()
    }

    pub fn run_git(&self, dir: &Path, args: &[&str]) -> Output {
        Command::new("git")
            .arg("-C")
            .arg(dir)
            .args(args)
            .env("HOME", &self.home)
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_TERMINAL_PROMPT", "0")
            .output()
            .unwrap()
    }

    pub fn init_git_repo(&self, dir: &Path) -> bool {
        std::fs::create_dir_all(dir).unwrap();
        let init = self.run_git(dir, &["init", "-q"]);
        if !init.status.success() {
            return false;
        }
        std::fs::write(dir.join("README.md"), "disposable fixture repo\n").unwrap();
        let _ = self.run_git(dir, &["add", "README.md"]);
        let commit = self.run_git(
            dir,
            &[
                "-c",
                "user.name=CleanMyAgent Test",
                "-c",
                "user.email=test@example.invalid",
                "commit",
                "-q",
                "-m",
                "initial fixture commit",
            ],
        );
        commit.status.success()
    }

    pub fn git_head(&self, dir: &Path) -> String {
        let output = self.run_git(dir, &["rev-parse", "HEAD"]);
        String::from_utf8_lossy(&output.stdout).trim().to_string()
    }

    pub fn git_branch(&self, dir: &Path) -> String {
        let output = self.run_git(dir, &["rev-parse", "--abbrev-ref", "HEAD"]);
        String::from_utf8_lossy(&output.stdout).trim().to_string()
    }
}

/// Simple JSON-RPC over stdio harness for `cma mcp serve`.
pub struct McpProcess {
    pub child: std::process::Child,
    pub stdin: std::process::ChildStdin,
    pub reader: std::io::BufReader<std::process::ChildStdout>,
    pub next_id: u64,
}

impl McpProcess {
    pub fn spawn(env: &TestEnv, scope_args: &[&str]) -> Self {
        Self::spawn_with_env(env, scope_args, &[])
    }

    pub fn spawn_with_env(env: &TestEnv, scope_args: &[&str], envs: &[(&str, &str)]) -> Self {
        let mut command = env.cma_command();
        for (key, value) in envs {
            command.env(key, value);
        }
        command
            .arg("mcp")
            .arg("serve")
            .args(scope_args)
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped());
        let mut child = command.spawn().unwrap();
        let stdin = child.stdin.take().unwrap();
        let stdout = child.stdout.take().unwrap();
        Self {
            child,
            stdin,
            reader: std::io::BufReader::new(stdout),
            next_id: 1,
        }
    }

    pub fn send(&mut self, value: &Value) {
        use std::io::Write;
        writeln!(self.stdin, "{}", serde_json::to_string(value).unwrap()).unwrap();
        self.stdin.flush().unwrap();
    }

    pub fn read_line(&mut self) -> Value {
        use std::io::BufRead;
        let mut line = String::new();
        let read = self.reader.read_line(&mut line).unwrap();
        assert!(read > 0, "MCP server closed stdout before responding");
        serde_json::from_str(line.trim()).unwrap_or_else(|error| {
            panic!("non-JSON line on MCP protocol stdout: {error}: {line:?}")
        })
    }

    pub fn request(&mut self, method: &str, params: Value) -> Value {
        let id = self.next_id;
        self.next_id += 1;
        self.send(&serde_json::json!({
            "jsonrpc": "2.0",
            "id": id,
            "method": method,
            "params": params
        }));
        loop {
            let message = self.read_line();
            if message.get("id").and_then(Value::as_u64) == Some(id) {
                return message;
            }
        }
    }

    pub fn initialize(&mut self) -> Value {
        let response = self.request(
            "initialize",
            serde_json::json!({
                "protocolVersion": "2025-06-18",
                "capabilities": {},
                "clientInfo": {"name": "cma-test-client", "version": "0.1.0"}
            }),
        );
        self.send(&serde_json::json!({
            "jsonrpc": "2.0",
            "method": "notifications/initialized"
        }));
        response
    }

    pub fn close(self) -> (i32, String) {
        drop(self.stdin);
        let output = self.child.wait_with_output().unwrap();
        let code = output.status.code().unwrap_or(-1);
        let stderr = String::from_utf8_lossy(&output.stderr).into_owned();
        (code, stderr)
    }
}
