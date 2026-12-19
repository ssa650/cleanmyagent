mod common;

use common::{parse_json_output, write_json, TestEnv};
use serde_json::json;
use std::process::Output;

fn run_with_discovered_profiles(
    env: &TestEnv,
    dispatcher: &std::path::Path,
    claude: &std::path::Path,
    opencode: &std::path::Path,
    extra_env: &[(&str, &str)],
    args: &[&str],
) -> Output {
    let mut command = env.cma_command();
    command
        .env_remove("CODEX_HOME")
        .env_remove("CLEANMYAGENT_CODEX_HOME")
        .env("CLEANMYAGENT_CODEX_BIN", dispatcher)
        .env("CLEANMYAGENT_CLAUDE_HELPER", claude)
        .env("CLEANMYAGENT_OPENCODE_BIN", opencode);
    for (key, value) in extra_env {
        command.env(key, value);
    }
    command.args(args).output().unwrap()
}

#[test]
fn codex_discovers_sibling_profile_homes_in_preview_recall_and_respects_explicit_home() {
    let env = TestEnv::new();
    let repo = env.path("repo");
    std::fs::create_dir_all(&repo).unwrap();
    let repo = std::fs::canonicalize(&repo).unwrap();

    // Synthetic regular Codex home and DeepSeek/OpenRouter-style sibling profile home.
    let default_home = env.home.join(".codex");
    let router_home = env.home.join(".codex-openrouter");
    std::fs::create_dir_all(&default_home).unwrap();
    std::fs::create_dir_all(&router_home).unwrap();
    std::fs::write(
        router_home.join("config.toml"),
        "model = \"deepseek/deepseek-v4.1-flash-1214\"\nmodel_provider = \"openrouter\"\n",
    )
    .unwrap();
    // An unrelated empty ~/.codex-* directory must not be treated as a Codex profile.
    std::fs::create_dir_all(env.home.join(".codex-not-a-profile")).unwrap();

    let config_dir = env.path("codex-configs");
    std::fs::create_dir_all(&config_dir).unwrap();
    write_json(
        &config_dir.join(".codex.json"),
        &json!({
            "threads": [{
                "id": "codex-default-1",
                "name": "Default Codex task",
                "cwd": repo,
                "createdAt": 1797400000i64,
                "updatedAt": 1797400500i64,
                "turns": [{
                    "id": "t-default",
                    "startedAt": 1797400010i64,
                    "completedAt": 1797400020i64,
                    "items": [
                        {"type": "userMessage", "id": "u1", "content": [{"type": "text", "text": "Default task context alpha"}]},
                        {"type": "agentMessage", "id": "a1", "text": "Default reply"}
                    ]
                }]
            }]
        }),
    );
    write_json(
        &config_dir.join(".codex-openrouter.json"),
        &json!({
            "threads": [{
                "id": "codex-deepseek-1",
                "name": "DeepSeek Codex task",
                "cwd": repo,
                "createdAt": 1797410000i64,
                "updatedAt": 1797410500i64,
                "modelProvider": "openrouter",
                "turns": [{
                    "id": "t-router",
                    "startedAt": 1797410010i64,
                    "completedAt": 1797410020i64,
                    "items": [
                        {"type": "userMessage", "id": "u2", "content": [{"type": "text", "text": "DeepSeek task context beta"}]},
                        {"type": "agentMessage", "id": "a2", "text": "DeepSeek reply"}
                    ]
                }]
            }]
        }),
    );
    let codex_log = env.path("codex-multi.log");
    let dispatcher = env.codex_dispatcher("codex-multi-bin", &config_dir, &codex_log);
    let claude_config = env.path("claude-multi.json");
    write_json(&claude_config, &json!({"sessions": []}));
    let claude = env.claude_wrapper(
        "claude-multi-bin",
        &claude_config,
        &env.path("claude-multi.log"),
    );
    let opencode_config = env.path("opencode-multi.json");
    let opencode_state = env.path("opencode-multi-state.json");
    write_json(&opencode_config, &json!({"version": "opencode v2.6.4"}));
    write_json(&opencode_state, &json!({"sessions": []}));
    let opencode = env.opencode_wrapper(
        "opencode-multi-bin",
        &opencode_config,
        &opencode_state,
        &env.path("opencode-multi.log"),
    );

    // Default preview auto-discovers both ~/.codex and ~/.codex-openrouter.
    let output = run_with_discovered_profiles(
        &env,
        &dispatcher,
        &claude,
        &opencode,
        &[],
        &["preview", "--agent", "codex", "--json"],
    );
    assert!(
        output.status.success(),
        "preview failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let preview = parse_json_output(&output);
    let profile_labels: Vec<&str> = preview["codex_profiles"]
        .as_array()
        .unwrap()
        .iter()
        .map(|entry| entry["profile"].as_str().unwrap())
        .collect();
    assert_eq!(
        profile_labels,
        vec!["default", "codex-openrouter"],
        "unexpected discovered Codex profiles: {preview:#}"
    );
    let codex_profiles: Vec<&str> = preview["codex_profiles"]
        .as_array()
        .unwrap()
        .iter()
        .map(|entry| entry["codex_home"].as_str().unwrap())
        .collect();
    assert!(codex_profiles[1].ends_with(".codex-openrouter"));
    let sessions = preview["sessions"].as_array().unwrap();
    assert_eq!(
        sessions.len(),
        2,
        "sessions from both Codex profiles: {sessions:?}"
    );
    assert!(sessions
        .iter()
        .any(|s| s["id"] == "codex-default-1" && s["profile"] == "default"));
    assert!(sessions
        .iter()
        .any(|s| s["id"] == "codex-deepseek-1" && s["profile"] == "codex-openrouter"));
    assert!(!sessions
        .iter()
        .any(|s| s["profile"] == "codex-not-a-profile"));

    // Human preview advertises the discovered profiles.
    let human = run_with_discovered_profiles(
        &env,
        &dispatcher,
        &claude,
        &opencode,
        &[],
        &["preview", "--agent", "codex"],
    );
    assert!(human.status.success());
    let human_text = String::from_utf8_lossy(&human.stdout);
    assert!(human_text.contains("Codex profiles:"));
    assert!(human_text.contains("default (CODEX_HOME="));
    assert!(human_text.contains("codex-openrouter (CODEX_HOME="));
    assert!(human_text.contains("DeepSeek Codex task"));

    // Default recall/MCP scope also includes all discovered Codex profiles.
    let repo_str = repo.to_string_lossy().to_string();
    let recall = run_with_discovered_profiles(
        &env,
        &dispatcher,
        &claude,
        &opencode,
        &[("CLEANMYAGENT_OPENCODE_DIR", repo_str.as_str())],
        &["recall", "search", "task", "--root", &repo_str, "--json"],
    );
    assert!(
        recall.status.success(),
        "recall failed: {}",
        String::from_utf8_lossy(&recall.stderr)
    );
    let recall_json = parse_json_output(&recall);
    let scanned: Vec<&str> = recall_json["profiles_scanned"]
        .as_array()
        .unwrap()
        .iter()
        .map(|value| value.as_str().unwrap())
        .collect();
    assert!(scanned.contains(&"codex:default"), "{scanned:?}");
    assert!(scanned.contains(&"codex:codex-openrouter"), "{scanned:?}");
    let hit_profiles: Vec<&str> = recall_json["hits"]
        .as_array()
        .unwrap()
        .iter()
        .map(|hit| hit["profile"].as_str().unwrap())
        .collect();
    assert!(hit_profiles.contains(&"default"), "{hit_profiles:?}");
    assert!(
        hit_profiles.contains(&"codex-openrouter"),
        "{hit_profiles:?}"
    );

    // Explicit CODEX_HOME selects exactly that one profile (existing selector semantics).
    let mut explicit = env.cma_command();
    explicit
        .env("CODEX_HOME", &router_home)
        .env("CLEANMYAGENT_CODEX_BIN", &dispatcher)
        .env("CLEANMYAGENT_CLAUDE_HELPER", &claude)
        .env("CLEANMYAGENT_OPENCODE_BIN", &opencode)
        .args(["preview", "--agent", "codex", "--json"]);
    let explicit = explicit.output().unwrap();
    assert!(explicit.status.success());
    let explicit_json = parse_json_output(&explicit);
    let labels: Vec<&str> = explicit_json["codex_profiles"]
        .as_array()
        .unwrap()
        .iter()
        .map(|entry| entry["profile"].as_str().unwrap())
        .collect();
    assert_eq!(labels, vec!["codex-openrouter"]);
    let sessions = explicit_json["sessions"].as_array().unwrap();
    assert_eq!(sessions.len(), 1);
    assert_eq!(sessions[0]["id"], "codex-deepseek-1");
    assert_eq!(sessions[0]["profile"], "codex-openrouter");

    // Explicit --codex-home also disables auto-discovery and selects only that home.
    let explicit_flag = env
        .cma_command()
        .env_remove("CODEX_HOME")
        .env("CLEANMYAGENT_CODEX_BIN", &dispatcher)
        .env("CLEANMYAGENT_CLAUDE_HELPER", &claude)
        .env("CLEANMYAGENT_OPENCODE_BIN", &opencode)
        .args([
            "--codex-home",
            router_home.to_str().unwrap(),
            "preview",
            "--agent",
            "codex",
            "--json",
        ])
        .output()
        .unwrap();
    assert!(explicit_flag.status.success());
    let explicit_flag_json = parse_json_output(&explicit_flag);
    assert_eq!(
        explicit_flag_json["codex_profiles"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
    assert_eq!(explicit_flag_json["sessions"].as_array().unwrap().len(), 1);
}
