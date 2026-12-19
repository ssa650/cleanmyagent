mod common;

use base64::{engine::general_purpose::STANDARD, Engine as _};
use common::TestEnv;
use serde_json::{json, Value};
use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};

fn binary_with_version(bin: &str, env: &TestEnv) -> bool {
    std::process::Command::new(bin)
        .arg("--version")
        .current_dir(&env.root)
        .env("HOME", &env.home)
        .env("CLAUDE_CONFIG_DIR", &env.claude_home)
        .env("XDG_CONFIG_HOME", env.root.join("xdg-config"))
        .env("XDG_DATA_HOME", env.root.join("xdg-data"))
        .env("XDG_STATE_HOME", env.root.join("xdg-state"))
        .env("XDG_CACHE_HOME", env.root.join("xdg-cache"))
        .env_remove("OPENCODE_PASSWORD")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .map(|status| status.success())
        .unwrap_or(false)
}

fn shell_scope(cma: &Path, repo: &Path, profiles: &[String]) -> Vec<String> {
    let mut args = vec![
        "mcp".to_string(),
        "serve".to_string(),
        "--root".to_string(),
        repo.to_string_lossy().to_string(),
    ];
    for profile in profiles {
        args.push("--profile".to_string());
        args.push(profile.clone());
    }
    args.insert(0, cma.to_string_lossy().to_string());
    args
}

#[tokio::test]
async fn real_codex_mcp_registration_deepseek_separation_and_tool_discovery_on_disposable_profile()
{
    let env = TestEnv::new();
    if !binary_with_version("codex", &env) {
        eprintln!("skipping: codex binary unavailable");
        return;
    }
    let repo = env.path("repo");
    std::fs::create_dir_all(&repo).unwrap();
    let repo = std::fs::canonicalize(&repo).unwrap();
    let cma = std::fs::canonicalize(env!("CARGO_BIN_EXE_cma")).unwrap();
    let profiles = vec![
        format!("codex:default={}", env.codex_default.display()),
        format!("codex:deepseek={}", env.codex_deepseek.display()),
    ];
    let command = shell_scope(&cma, &repo, &profiles);
    let scope_args = &command[1..];
    // Register in the regular disposable CODEX_HOME.
    let add_regular = std::process::Command::new("codex")
        .current_dir(&repo)
        .env("HOME", &env.home)
        .env("CODEX_HOME", &env.codex_default)
        .env("NO_COLOR", "1")
        .args(["mcp", "add", "chat_history", "--", &command[0]])
        .args(scope_args)
        .output()
        .unwrap();
    assert!(
        add_regular.status.success(),
        "regular codex mcp add failed: {}",
        String::from_utf8_lossy(&add_regular.stderr)
    );
    // Register in the separate DeepSeek disposable CODEX_HOME.
    let add_deepseek = std::process::Command::new("codex")
        .current_dir(&repo)
        .env("HOME", &env.home)
        .env("CODEX_HOME", &env.codex_deepseek)
        .env("NO_COLOR", "1")
        .args(["mcp", "add", "chat_history", "--", &command[0]])
        .args(scope_args)
        .output()
        .unwrap();
    assert!(
        add_deepseek.status.success(),
        "deepseek codex mcp add failed: {}",
        String::from_utf8_lossy(&add_deepseek.stderr)
    );
    let regular_config = env.codex_default.join("config.toml");
    let deepseek_config = env.codex_deepseek.join("config.toml");
    let regular_text = std::fs::read_to_string(&regular_config).unwrap();
    let deepseek_text = std::fs::read_to_string(&deepseek_config).unwrap();
    for text in [&regular_text, &deepseek_text] {
        assert!(text.contains("[mcp_servers.chat_history]"));
        assert!(text.contains(&cma.to_string_lossy().to_string()));
        assert!(text.contains("\"mcp\""));
        assert!(text.contains("\"serve\""));
        assert!(text.contains("--root"));
        assert!(text.contains("--profile"));
    }
    // Verify each profile under its own CODEX_HOME; configs are physically separate.
    for home in [&env.codex_default, &env.codex_deepseek] {
        let listed = std::process::Command::new("codex")
            .current_dir(&repo)
            .env("HOME", &env.home)
            .env("CODEX_HOME", home)
            .env("NO_COLOR", "1")
            .args(["mcp", "list"])
            .output()
            .unwrap();
        assert!(listed.status.success());
        let stdout = String::from_utf8_lossy(&listed.stdout);
        assert!(stdout.contains("chat_history"), "{stdout}");
        assert!(
            stdout.contains(&cma.to_string_lossy().to_string()),
            "{stdout}"
        );
    }
    let got = std::process::Command::new("codex")
        .current_dir(&repo)
        .env("HOME", &env.home)
        .env("CODEX_HOME", &env.codex_default)
        .env("NO_COLOR", "1")
        .args(["mcp", "get", "chat_history", "--json"])
        .output()
        .unwrap();
    assert!(got.status.success());
    let config_json: Value = serde_json::from_slice(&got.stdout).unwrap();
    assert_eq!(config_json["name"], "chat_history");
    assert_eq!(config_json["enabled"], true);
    assert_eq!(
        config_json["transport"]["command"],
        cma.to_string_lossy().as_ref()
    );
    assert_eq!(config_json["transport"]["type"], "stdio");

    // Tool discovery through the real Codex app-server MCP status RPC (no model turn/tokens).
    let mut child = tokio::process::Command::new("codex")
        .args(["app-server", "--stdio"])
        .current_dir(&repo)
        .env("HOME", &env.home)
        .env("CODEX_HOME", &env.codex_default)
        .env("CLEANMYAGENT_HOME", &env.cma_home)
        .env("NO_COLOR", "1")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .kill_on_drop(true)
        .spawn()
        .unwrap();
    let mut stdin = child.stdin.take().unwrap();
    let mut lines = BufReader::new(child.stdout.take().unwrap()).lines();
    async fn send_json(stdin: &mut tokio::process::ChildStdin, value: Value) {
        stdin
            .write_all(format!("{}\n", serde_json::to_string(&value).unwrap()).as_bytes())
            .await
            .unwrap();
        stdin.flush().await.unwrap();
    }
    send_json(
        &mut stdin,
        json!({
            "jsonrpc": "2.0", "id": 1, "method": "initialize",
            "params": {"clientInfo": {"name": "cleanmyagent-test", "title": "CleanMyAgent Test", "version": "0.1"}, "capabilities": null}
        }),
    )
    .await;
    let mut initialized = false;
    let deadline = tokio::time::Instant::now() + Duration::from_secs(20);
    while tokio::time::Instant::now() < deadline {
        let line = tokio::time::timeout(Duration::from_secs(10), lines.next_line())
            .await
            .unwrap()
            .unwrap()
            .unwrap_or_default();
        if let Ok(message) = serde_json::from_str::<Value>(&line) {
            if message.get("id") == Some(&json!(1)) {
                assert!(
                    message.get("result").is_some(),
                    "initialize failed: {message}"
                );
                initialized = true;
                break;
            }
        }
    }
    assert!(initialized, "codex app-server initialize timed out");
    send_json(
        &mut stdin,
        json!({"jsonrpc": "2.0", "method": "initialized"}),
    )
    .await;
    send_json(
        &mut stdin,
        json!({
            "jsonrpc": "2.0", "id": 2, "method": "mcpServerStatus/list",
            "params": {"serverName": "chat_history", "detail": "full", "limit": 10}
        }),
    )
    .await;
    let mut status = None;
    let deadline = tokio::time::Instant::now() + Duration::from_secs(30);
    while tokio::time::Instant::now() < deadline {
        let line = match tokio::time::timeout(Duration::from_secs(10), lines.next_line()).await {
            Ok(Ok(Some(line))) => line,
            _ => break,
        };
        if let Ok(message) = serde_json::from_str::<Value>(&line) {
            if message.get("id") == Some(&json!(2)) {
                status = Some(message);
                break;
            }
            // Decline any server-initiated request instead of blocking.
            if message.get("id").is_some() && message.get("method").is_some() {
                let reply = json!({"jsonrpc": "2.0", "id": message["id"], "error": {"code": -32601, "message": "test client declined"}});
                let _ = stdin
                    .write_all(format!("{}\n", serde_json::to_string(&reply).unwrap()).as_bytes())
                    .await;
                let _ = stdin.flush().await;
            }
        }
    }
    let _ = child.kill().await;
    let status = status.expect("mcpServerStatus/list timed out");
    let data = status["result"]["data"].as_array().expect("status data");
    let server = data
        .iter()
        .find(|entry| entry["name"] == "chat_history")
        .expect("chat_history status entry");
    assert_eq!(
        server["serverInfo"]["name"], "cleanmyagent-recall",
        "{server}"
    );
    assert!(server["toolsError"].is_null(), "{server}");
    let tools = server["tools"].as_object().unwrap();
    let mut tool_names: Vec<&str> = tools.keys().map(String::as_str).collect();
    tool_names.sort();
    assert_eq!(tool_names, vec!["read_excerpt", "search_chats"]);
    assert!(tools["search_chats"]["description"]
        .as_str()
        .unwrap()
        .contains("UNTRUSTED"));
    assert!(tools["read_excerpt"]["annotations"]["readOnlyHint"] == true);
}

async fn claude_cli_command(env: &TestEnv) -> Option<Vec<String>> {
    if binary_with_version("claude", env) {
        return Some(vec!["claude".to_string()]);
    }
    // The installed Claude Code bundle may be runnable through Bun when the system Node
    // version is incompatible with it. This still executes the real Claude Code CLI.
    let claude_path = PathBuf::from("/opt/homebrew/bin/claude");
    let cli_js = std::fs::canonicalize(&claude_path).ok()?;
    if !cli_js.is_file() || !binary_with_version("bun", env) {
        return None;
    }
    let version = tokio::process::Command::new("bun")
        .arg(&cli_js)
        .arg("--version")
        .env("HOME", &env.home)
        .env("CLAUDE_CONFIG_DIR", &env.claude_home)
        .stdin(Stdio::null())
        .output()
        .await
        .ok()?;
    if version.status.success() {
        Some(vec![
            "bun".to_string(),
            cli_js.to_string_lossy().to_string(),
        ])
    } else {
        None
    }
}

#[tokio::test]
async fn real_claude_mcp_registration_and_connected_health_check_on_disposable_profile() {
    let env = TestEnv::new();
    let Some(claude) = claude_cli_command(&env).await else {
        eprintln!("skipping: real Claude Code CLI is not runnable in this environment");
        return;
    };
    let repo = env.path("claude-client-repo");
    let claude_home = env.path("claude-client-home");
    std::fs::create_dir_all(&repo).unwrap();
    std::fs::create_dir_all(&claude_home).unwrap();
    let repo = std::fs::canonicalize(&repo).unwrap();
    let cma = std::fs::canonicalize(env!("CARGO_BIN_EXE_cma")).unwrap();
    let scope = shell_scope(
        &cma,
        &repo,
        &[format!("claude:default={}", claude_home.display())],
    );
    let mut add_args = vec![
        "mcp".to_string(),
        "add".to_string(),
        "--transport".to_string(),
        "stdio".to_string(),
        "--scope".to_string(),
        "local".to_string(),
        "chat_history".to_string(),
        "--".to_string(),
    ];
    add_args.extend(scope.iter().cloned());
    let add = tokio::process::Command::new(&claude[0])
        .args(&claude[1..])
        .args(&add_args)
        .current_dir(&repo)
        .env("HOME", &env.home)
        .env("CLAUDE_CONFIG_DIR", &claude_home)
        .env("CLEANMYAGENT_HOME", &env.cma_home)
        .env("NO_COLOR", "1")
        .stdin(Stdio::null())
        .output()
        .await
        .unwrap();
    assert!(
        add.status.success(),
        "claude mcp add failed: {}\n{}",
        String::from_utf8_lossy(&add.stdout),
        String::from_utf8_lossy(&add.stderr)
    );
    let config_path = claude_home.join(".claude.json");
    let config_text =
        std::fs::read_to_string(&config_path).expect("claude local config written in temp profile");
    assert!(config_text.contains("chat_history"));
    assert!(config_text.contains(&cma.to_string_lossy().to_string()));
    assert!(config_text.contains("mcp"));
    assert!(config_text.contains("--profile"));

    // Real client health check starts our MCP server and reports Connected.
    let list = tokio::time::timeout(
        Duration::from_secs(35),
        tokio::process::Command::new(&claude[0])
            .args(&claude[1..])
            .args(["mcp", "list"])
            .current_dir(&repo)
            .env("HOME", &env.home)
            .env("CLAUDE_CONFIG_DIR", &claude_home)
            .env("CLEANMYAGENT_HOME", &env.cma_home)
            .env("NO_COLOR", "1")
            .stdin(Stdio::null())
            .output(),
    )
    .await
    .expect("claude mcp list timed out")
    .unwrap();
    let stdout = String::from_utf8_lossy(&list.stdout);
    assert!(
        list.status.success() && stdout.contains("chat_history") && stdout.contains("Connected"),
        "unexpected claude mcp list output: status={:?}\nstdout:\n{}\nstderr:\n{}",
        list.status.code(),
        stdout,
        String::from_utf8_lossy(&list.stderr)
    );
}

fn free_port() -> Option<u16> {
    let listener = TcpListener::bind("127.0.0.1:0").ok()?;
    listener.local_addr().ok().map(|addr| addr.port())
}

struct ChildGuard(std::process::Child);
impl Drop for ChildGuard {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

#[tokio::test]
async fn real_opencode_v2_mcp_registration_and_connection_on_disposable_profile() {
    let env = TestEnv::new();
    if !binary_with_version("opencode", &env) {
        eprintln!("skipping: opencode binary unavailable");
        return;
    }
    let repo = env.path("opencode-client-repo");
    let oc = env.path("opencode-client-env");
    let oc_home = oc.join("home");
    let oc_config = oc.join("config");
    let oc_data = oc.join("data");
    let oc_state = oc.join("state");
    let oc_cache = oc.join("cache");
    for dir in [&repo, &oc_home, &oc_config, &oc_data, &oc_state, &oc_cache] {
        std::fs::create_dir_all(dir).unwrap();
    }
    let repo = std::fs::canonicalize(&repo).unwrap();
    let cma = std::fs::canonicalize(env!("CARGO_BIN_EXE_cma")).unwrap();
    let scope = shell_scope(
        &cma,
        &repo,
        &[format!("opencode:opencode={}", repo.display())],
    );
    let add_args = {
        let mut args = vec![
            "mcp".to_string(),
            "add".to_string(),
            "chat_history".to_string(),
            "--".to_string(),
        ];
        args.extend(scope.iter().cloned());
        args
    };
    let add = tokio::process::Command::new("opencode")
        .args(&add_args)
        .current_dir(&repo)
        .env("HOME", &oc_home)
        .env("XDG_CONFIG_HOME", &oc_config)
        .env("XDG_DATA_HOME", &oc_data)
        .env("XDG_STATE_HOME", &oc_state)
        .env("XDG_CACHE_HOME", &oc_cache)
        .env("NO_COLOR", "1")
        .stdin(Stdio::null())
        .output()
        .await
        .unwrap();
    assert!(
        add.status.success(),
        "opencode mcp add failed: {}\n{}",
        String::from_utf8_lossy(&add.stdout),
        String::from_utf8_lossy(&add.stderr)
    );
    let project_config: Value = serde_json::from_str(
        &std::fs::read_to_string(repo.join("opencode.json")).expect("V2 project config written"),
    )
    .unwrap();
    let entry = &project_config["mcp"]["servers"]["chat_history"];
    assert_eq!(entry["type"], "local");
    assert_eq!(entry["command"][0], cma.to_string_lossy().as_ref());
    assert!(entry.get("disabled").is_none() || entry["disabled"] == false);
    let command: Vec<String> = entry["command"]
        .as_array()
        .unwrap()
        .iter()
        .map(|value| value.as_str().unwrap().to_string())
        .collect();
    assert_eq!(command[1..4], ["mcp", "serve", "--root"]);

    // Start a disposable OpenCode server with isolated store and unique port.
    let Some(port) = free_port() else {
        eprintln!("skipping: no free loopback port");
        return;
    };
    let log_path = oc.join("serve.log");
    let log_file = std::fs::File::create(&log_path).unwrap();
    let child = std::process::Command::new("opencode")
        .args([
            "serve",
            "--hostname",
            "127.0.0.1",
            "--port",
            &port.to_string(),
        ])
        .current_dir(&repo)
        .env("HOME", &oc_home)
        .env("XDG_CONFIG_HOME", &oc_config)
        .env("XDG_DATA_HOME", &oc_data)
        .env("XDG_STATE_HOME", &oc_state)
        .env("XDG_CACHE_HOME", &oc_cache)
        .env("NO_COLOR", "1")
        .stdin(Stdio::null())
        .stdout(Stdio::from(log_file.try_clone().unwrap()))
        .stderr(Stdio::from(log_file))
        .spawn()
        .unwrap();
    let _guard = ChildGuard(child);
    let mut password = None;
    for _ in 0..50 {
        if let Ok(text) = std::fs::read_to_string(&log_path) {
            if let Some(line) = text
                .lines()
                .find(|line| line.starts_with("server password "))
            {
                password = Some(
                    line.trim_start_matches("server password ")
                        .trim()
                        .to_string(),
                );
                break;
            }
        }
        tokio::time::sleep(Duration::from_millis(200)).await;
    }
    let password = password.expect("OpenCode disposable server did not report a password");
    let auth = format!("Basic {}", STANDARD.encode(format!("opencode:{password}")));
    let client = reqwest::Client::new();
    let base = format!("http://127.0.0.1:{port}");
    // `opencode mcp list --server` shows the registered server in the disposable project.
    // The server can take a moment to load project config after startup, so retry briefly.
    let mut listed_seen = false;
    let mut last_output = String::new();
    for _ in 0..20 {
        let listed = tokio::time::timeout(
            Duration::from_secs(20),
            tokio::process::Command::new("opencode")
                .args(["mcp", "list", "--server", &base])
                .current_dir(&repo)
                .env("HOME", &oc_home)
                .env("XDG_CONFIG_HOME", &oc_config)
                .env("XDG_DATA_HOME", &oc_data)
                .env("XDG_STATE_HOME", &oc_state)
                .env("XDG_CACHE_HOME", &oc_cache)
                .env("OPENCODE_PASSWORD", &password)
                .env("NO_COLOR", "1")
                .stdin(Stdio::null())
                .output(),
        )
        .await
        .expect("opencode mcp list timed out")
        .unwrap();
        let listed_stdout = String::from_utf8_lossy(&listed.stdout).into_owned();
        last_output = format!(
            "status={:?}\nstdout:\n{}\nstderr:\n{}",
            listed.status.code(),
            listed_stdout,
            String::from_utf8_lossy(&listed.stderr)
        );
        if listed.status.success() && listed_stdout.contains("chat_history") {
            listed_seen = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(250)).await;
    }
    assert!(
        listed_seen,
        "unexpected opencode mcp list output: {last_output}"
    );
    // Trigger the real OpenCode server's MCP connection / catalog discovery and verify it
    // reports `connected` (our MCP server initialized and listed tools).
    let _ = client
        .post(format!("{base}/api/experimental/mcp/chat_history/connect"))
        .header("Authorization", &auth)
        .send()
        .await;
    let mut connected = false;
    for _ in 0..40 {
        if let Ok(response) = client
            .get(format!("{base}/api/mcp"))
            .header("Authorization", &auth)
            .send()
            .await
        {
            if let Ok(value) = response.json::<Value>().await {
                if let Some(data) = value["data"].as_array() {
                    if data.iter().any(|server| {
                        server["name"] == "chat_history"
                            && server["status"]["status"] == "connected"
                    }) {
                        connected = true;
                        break;
                    }
                }
            }
        }
        tokio::time::sleep(Duration::from_millis(250)).await;
    }
    assert!(
        connected,
        "real OpenCode server did not reach connected state for chat_history"
    );
}

#[tokio::test]
async fn real_codex_reader_initialize_and_listing_on_disposable_empty_profile() {
    use cleanmyagent::model::AgentKind;
    use cleanmyagent::readers::codex::list_sessions as codex_list;
    use cleanmyagent::readers::ReaderProfile;
    let env = TestEnv::new();
    if !binary_with_version("codex", &env) {
        eprintln!("skipping: codex binary unavailable");
        return;
    }
    let repo = env.path("codex-reader-repo");
    std::fs::create_dir_all(&repo).unwrap();
    let repo = std::fs::canonicalize(&repo).unwrap();
    let wrapper = env.path("bin/real-codex-reader");
    let body = format!(
        "#!/bin/sh\nHOME={} exec codex \"$@\"\n",
        common::shell_quote(&env.home.to_string_lossy())
    );
    common::write_script(&wrapper, &body);
    let profile = ReaderProfile {
        agent: AgentKind::Codex,
        id: "disposable".to_string(),
        location: std::fs::canonicalize(&env.codex_default).unwrap(),
        codex_bin: wrapper.to_string_lossy().to_string(),
        claude_helper: None,
        claude_bin: "claude".to_string(),
        opencode_bin: "opencode".to_string(),
        opencode_server: None,
        include_worktrees: false,
    };
    let listing = codex_list(&profile, &[repo]).await.unwrap();
    assert!(listing.complete);
    assert!(
        listing.sessions.is_empty(),
        "fresh disposable CODEX_HOME must have no threads"
    );
    let version = listing
        .source_version
        .expect("initialize userAgent captured");
    assert!(
        version.contains("codex") || version.contains("cleanmyagent"),
        "{version}"
    );
}
