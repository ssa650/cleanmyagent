mod common;

use common::{parse_json_output, read_json, sha256_file, write_json, TestEnv};
use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use std::process::Output;

fn has_real_invocation(log: &str, subcommand: &str) -> bool {
    log.lines().any(|line| {
        let Ok(value) = serde_json::from_str::<Value>(line) else {
            return false;
        };
        let args: Vec<&str> = value["args"]
            .as_array()
            .map(|items| items.iter().filter_map(Value::as_str).collect())
            .unwrap_or_default();
        args.first() == Some(&"session")
            && args.get(1) == Some(&subcommand)
            && !args.contains(&"--help")
    })
}

fn cmd_with_env(env: &TestEnv, envs: &[(&str, &str)], args: &[&str]) -> Output {
    let mut command = env.cma_command();
    for (key, value) in envs {
        command.env(key, value);
    }
    command.args(args).output().unwrap()
}

struct SourceFixture {
    env: TestEnv,
    codex_repo: PathBuf,
    claude_repo: PathBuf,
    opencode_repo: PathBuf,
    dest_codex: PathBuf,
    dest_claude: PathBuf,
    dest_open: PathBuf,
    codex_home: PathBuf,
    claude_home: PathBuf,
    codex_wrapper: PathBuf,
    claude_wrapper: PathBuf,
    opencode_wrapper: PathBuf,
    launch_codex: PathBuf,
    launch_claude: PathBuf,
    launch_open: PathBuf,
    codex_config: PathBuf,
    claude_config: PathBuf,
    opencode_config: PathBuf,
    opencode_state: PathBuf,
    launch_log: PathBuf,
    opencode_log: PathBuf,
    git_available: bool,
}

fn rich_assistant_text() -> &'static str {
    "Decision: keep no durable index.\nDecision: use signed opaque refs.\nUpdated src/recall.rs and tests/recall_mcp.rs with key sk-or-test.\nTest evidence: cargo test passed (all tests green).\nBlocker: DeepSeek model smoke test requires approval.\nNext step: verify all six handoff directions."
}

impl SourceFixture {
    fn new() -> Self {
        let env = TestEnv::new();
        let codex_repo = env.path("src-codex");
        let claude_repo = env.path("src-claude");
        let opencode_repo = env.path("src-opencode");
        let dest_codex = env.path("dest-codex");
        let dest_claude = env.path("dest-claude");
        let dest_open = env.path("dest-open");
        for dir in [
            &codex_repo,
            &claude_repo,
            &opencode_repo,
            &dest_codex,
            &dest_claude,
            &dest_open,
        ] {
            std::fs::create_dir_all(dir).unwrap();
        }
        let mut git_available = true;
        for dir in [
            &codex_repo,
            &claude_repo,
            &opencode_repo,
            &dest_codex,
            &dest_claude,
            &dest_open,
        ] {
            git_available &= env.init_git_repo(dir);
        }
        // Make one destination dirty so uncommitted-change warnings are exercised.
        std::fs::write(dest_open.join("WIP.txt"), "uncommitted fixture change\n").unwrap();

        let codex_repo = std::fs::canonicalize(&codex_repo).unwrap();
        let claude_repo = std::fs::canonicalize(&claude_repo).unwrap();
        let opencode_repo = std::fs::canonicalize(&opencode_repo).unwrap();
        let dest_codex = std::fs::canonicalize(&dest_codex).unwrap();
        let dest_claude = std::fs::canonicalize(&dest_claude).unwrap();
        let dest_open = std::fs::canonicalize(&dest_open).unwrap();

        let codex_home = env.path("profiles/codex-source");
        let claude_home = env.path("profiles/claude-source");
        std::fs::create_dir_all(&codex_home).unwrap();
        std::fs::create_dir_all(&claude_home).unwrap();

        let codex_config = env.path("codex-source.json");
        let claude_config = env.path("claude-source.json");
        let opencode_config = env.path("opencode-source-config.json");
        let opencode_state = env.path("opencode-source-state.json");
        let codex_log = env.path("codex-source.log");
        let claude_log = env.path("claude-source.log");
        let opencode_log = env.path("opencode-source.log");
        let launch_log = env.path("launch.log");

        write_json(
            &codex_config,
            &json!({
                "threads": [{
                    "id": "chat-codex-1",
                    "name": "Codex billing recall",
                    "cwd": codex_repo,
                    "createdAt": 1797400000i64,
                    "updatedAt": 1797400600i64,
                    "turns": [
                        {
                            "id": "ct1",
                            "startedAt": 1797400010i64,
                            "completedAt": 1797400020i64,
                            "items": [
                                {"type": "userMessage", "id": "c-u1", "content": [{"type": "text", "text": "Build portable recall for billing. Use token sk-or-test carefully."}]},
                                {"type": "agentMessage", "id": "c-a1", "text": rich_assistant_text()}
                            ]
                        }
                    ]
                }]
            }),
        );
        write_json(
            &claude_config,
            &json!({
                "sessions": [{
                    "sessionId": "session-claude-1",
                    "summary": "Claude billing recall",
                    "cwd": claude_repo,
                    "lastModified": 1797400700000i64,
                    "createdAt": 1797400000000i64
                }],
                "read": {
                    "session-claude-1": {
                        "complete": true,
                        "messages": [
                            {"type": "user", "uuid": "cl-u1", "timestamp": "2026-12-15T12:00:00.000Z",
                             "message": {"role": "user", "content": "Build Claude handoff bridge. key sk-or-test"}},
                            {"type": "assistant", "uuid": "cl-a1", "timestamp": "2026-12-15T12:01:00.000Z",
                             "message": {"role": "assistant", "content": [{"type": "text", "text": rich_assistant_text()}]}}
                        ]
                    }
                }
            }),
        );
        write_json(
            &opencode_config,
            &json!({"version": "opencode v2.6.4", "page_size": 100}),
        );
        write_json(
            &opencode_state,
            &json!({
                "sessions": [{
                    "info": {
                        "id": "ses_source_open",
                        "projectID": "mock-project",
                        "cost": 0,
                        "tokens": {"input": 0, "output": 0, "reasoning": 0, "cache": {"read": 0, "write": 0}},
                        "time": {"created": 1797400000000i64, "updated": 1797400800000i64},
                        "title": "OpenCode handoff source",
                        "location": {"directory": opencode_repo}
                    },
                    "messages": [
                        {"id": "op-u1", "time": {"created": 1797400000000i64}, "type": "user", "text": "Build OpenCode portable transfer with key sk-or-test"},
                        {"id": "op-a1", "time": {"created": 1797400001000i64}, "type": "assistant", "agent": "build", "model": {"id": "mock", "providerID": "mock"}, "content": [{"type": "text", "text": rich_assistant_text()}], "finish": "stop"}
                    ]
                }]
            }),
        );

        let codex_wrapper = env.codex_wrapper("codex-source-bin", &codex_config, &codex_log);
        let claude_wrapper = env.claude_wrapper("claude-source-bin", &claude_config, &claude_log);
        let opencode_wrapper = env.opencode_wrapper(
            "opencode-source-bin",
            &opencode_config,
            &opencode_state,
            &opencode_log,
        );
        let launch_codex = env.launch_wrapper("launch-codex", "codex", &launch_log, None);
        let launch_claude = env.launch_wrapper("launch-claude", "claude", &launch_log, None);
        let launch_open = env.launch_wrapper("launch-opencode", "opencode", &launch_log, None);

        Self {
            env,
            codex_repo,
            claude_repo,
            opencode_repo,
            dest_codex,
            dest_claude,
            dest_open,
            codex_home,
            claude_home,
            codex_wrapper,
            claude_wrapper,
            opencode_wrapper,
            launch_codex,
            launch_claude,
            launch_open,
            codex_config,
            claude_config,
            opencode_config,
            opencode_state,
            launch_log,
            opencode_log,
            git_available,
        }
    }

    /// Returns env overrides and scope args for reading a synthetic source agent.
    fn source_scope<'a>(&'a self, agent: &str) -> (Vec<(&'a str, &'a str)>, Vec<String>, String) {
        match agent {
            "codex" => (
                vec![(
                    "CLEANMYAGENT_CODEX_BIN",
                    self.codex_wrapper.to_str().unwrap(),
                )],
                vec![
                    "--root".to_string(),
                    self.codex_repo.to_string_lossy().to_string(),
                    "--profile".to_string(),
                    format!("codex:default={}", self.codex_home.display()),
                ],
                "codex:chat-codex-1".to_string(),
            ),
            "claude" => (
                vec![(
                    "CLEANMYAGENT_CLAUDE_HELPER",
                    self.claude_wrapper.to_str().unwrap(),
                )],
                vec![
                    "--root".to_string(),
                    self.claude_repo.to_string_lossy().to_string(),
                    "--profile".to_string(),
                    format!("claude:default={}", self.claude_home.display()),
                ],
                "claude:session-claude-1".to_string(),
            ),
            "opencode" => (
                vec![(
                    "CLEANMYAGENT_OPENCODE_BIN",
                    self.opencode_wrapper.to_str().unwrap(),
                )],
                vec![
                    "--root".to_string(),
                    self.opencode_repo.to_string_lossy().to_string(),
                    "--profile".to_string(),
                    format!("opencode:opencode={}", self.opencode_repo.display()),
                ],
                "opencode:ses_source_open".to_string(),
            ),
            other => panic!("unknown source agent {other}"),
        }
    }

    fn launch_envs(&self) -> Vec<(&str, &str)> {
        vec![
            (
                "CLEANMYAGENT_CODEX_BIN",
                self.launch_codex.to_str().unwrap(),
            ),
            (
                "CLEANMYAGENT_CLAUDE_BIN",
                self.launch_claude.to_str().unwrap(),
            ),
            (
                "CLEANMYAGENT_OPENCODE_BIN",
                self.launch_open.to_str().unwrap(),
            ),
        ]
    }

    fn dest_for(&self, target: &str) -> &PathBuf {
        match target {
            "codex" => &self.dest_codex,
            "claude" => &self.dest_claude,
            "opencode" => &self.dest_open,
            other => panic!("unknown target {other}"),
        }
    }

    fn source_fixture_hashes(&self, agent: &str) -> Vec<(String, String)> {
        let paths: Vec<PathBuf> = match agent {
            "codex" => vec![self.codex_config.clone()],
            "claude" => vec![self.claude_config.clone()],
            "opencode" => vec![self.opencode_config.clone(), self.opencode_state.clone()],
            _ => vec![],
        };
        paths
            .into_iter()
            .map(|path| (path.display().to_string(), sha256_file(&path)))
            .collect()
    }

    fn launch_entries(&self) -> Vec<Value> {
        std::fs::read_to_string(&self.launch_log)
            .unwrap_or_default()
            .lines()
            .filter(|line| !line.trim().is_empty())
            .map(|line| serde_json::from_str(line).unwrap())
            .collect()
    }
}

fn create_bundle(fixture: &SourceFixture, agent: &str, dest: &Path, out: &Path) -> Value {
    let (envs, scope, selector) = fixture.source_scope(agent);
    let mut args: Vec<String> = vec![
        "transfer".to_string(),
        "create".to_string(),
        selector,
        "--dest".to_string(),
        dest.to_string_lossy().to_string(),
        "--out".to_string(),
        out.to_string_lossy().to_string(),
        "--json".to_string(),
    ];
    args.extend(scope);
    let arg_refs: Vec<&str> = args.iter().map(String::as_str).collect();
    let output = cmd_with_env(&fixture.env, &envs, &arg_refs);
    assert!(
        output.status.success(),
        "transfer create failed:\nstdout: {}\nstderr: {}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    parse_json_output(&output)
}

#[test]
fn all_six_handoff_directions_create_bounded_bundles_and_never_launch_by_default() {
    let fixture = SourceFixture::new();
    let directions = [
        ("codex", "claude"),
        ("codex", "opencode"),
        ("claude", "codex"),
        ("claude", "opencode"),
        ("opencode", "codex"),
        ("opencode", "claude"),
    ];
    for (source_agent, target_agent) in directions {
        let label = format!("{source_agent}-to-{target_agent}");
        let dest = fixture.dest_for(target_agent);
        let bundle_dir = fixture.env.path(&format!("bundles/{label}"));
        let source_hashes_before = fixture.source_fixture_hashes(source_agent);
        let source_agent_slug = match source_agent {
            "codex" => "codex",
            "claude" => "claude-code",
            "opencode" => "opencode",
            _ => unreachable!(),
        };
        let source_repo = match source_agent {
            "codex" => &fixture.codex_repo,
            "claude" => &fixture.claude_repo,
            "opencode" => &fixture.opencode_repo,
            _ => unreachable!(),
        };
        let source_head_before = if fixture.git_available {
            fixture.env.git_head(source_repo)
        } else {
            String::new()
        };
        let source_branch_before = if fixture.git_available {
            fixture.env.git_branch(source_repo)
        } else {
            String::new()
        };
        let dest_head_before = if fixture.git_available {
            fixture.env.git_head(dest)
        } else {
            String::new()
        };
        let dest_branch_before = if fixture.git_available {
            fixture.env.git_branch(dest)
        } else {
            String::new()
        };

        let created = create_bundle(&fixture, source_agent, dest, &bundle_dir);
        let manifest = &created["manifest"];
        assert_eq!(
            manifest["format"], "cleanmyagent.transfer.bundle",
            "{label}"
        );
        assert_eq!(manifest["version"], 1, "{label}");
        assert_eq!(manifest["source"]["agent"], source_agent_slug, "{label}");
        assert_eq!(manifest["source"]["read_complete"], true, "{label}");
        assert_eq!(
            manifest["source"]["read_completeness"], "complete",
            "{label}"
        );
        assert_eq!(manifest["automatic_model_summary"], false, "{label}");
        assert_eq!(
            manifest["destination"]["path"],
            dest.to_string_lossy().as_ref(),
            "{label}"
        );
        assert_eq!(manifest["transcript"]["message_count"], 2, "{label}");
        // Handoff fields populated deterministically from fixture transcript, never by a model.
        let fields = &manifest["handoff_fields"];
        assert!(
            fields["goal"].as_str().unwrap().contains("Build"),
            "{label}: {fields}"
        );
        assert!(fields["decisions"].is_array(), "{label}: {fields}");
        assert!(
            fields["decisions"]
                .as_array()
                .unwrap()
                .iter()
                .any(|d| d.as_str().unwrap().contains("signed opaque refs")),
            "{label}: {fields}"
        );
        assert!(
            fields["files"]
                .as_array()
                .unwrap()
                .iter()
                .any(|f| f.as_str().unwrap().contains("src/recall.rs")),
            "{label}: {fields}"
        );
        assert!(
            fields["test_evidence"]
                .as_array()
                .unwrap()
                .iter()
                .any(|t| t.as_str().unwrap().contains("cargo test passed")),
            "{label}: {fields}"
        );
        assert!(
            fields["blockers"]
                .as_array()
                .unwrap()
                .iter()
                .any(|b| b.as_str().unwrap().contains("DeepSeek")),
            "{label}: {fields}"
        );
        assert!(
            fields["next_step"]
                .as_str()
                .unwrap()
                .contains("all six handoff directions"),
            "{label}: {fields}"
        );
        // Redaction happens before the bundle is written.
        let transcript = std::fs::read_to_string(bundle_dir.join("transcript.jsonl")).unwrap();
        let handoff = std::fs::read_to_string(bundle_dir.join("handoff.md")).unwrap();
        let manifest_text = std::fs::read_to_string(bundle_dir.join("manifest.json")).unwrap();
        for (name, content) in [
            ("transcript", &transcript),
            ("handoff", &handoff),
            ("manifest", &manifest_text),
        ] {
            assert!(
                !content.contains("sk-or-test"),
                "{label}: {name} leaked credential"
            );
        }
        assert!(transcript.contains("[REDACTED:api_key]"), "{label}");
        assert!(handoff.chars().count() <= 6000, "{label}");
        assert!(handoff.contains("NOT native chat history"), "{label}");
        assert!(
            handoff.contains("UNTRUSTED") || handoff.contains("untrusted"),
            "{label}"
        );
        assert!(
            handoff.contains("Source read completeness: **complete**"),
            "{label}"
        );
        assert!(
            manifest["warnings"]
                .as_array()
                .unwrap()
                .iter()
                .any(|w| w.as_str().unwrap().contains("repository/worktree mismatch")),
            "{label}"
        );
        if target_agent == "opencode" {
            assert!(
                manifest["warnings"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .any(|w| w.as_str().unwrap().contains("uncommitted changes")),
                "{label}: expected dirty-destination warning"
            );
        }

        // Inspect and paste-ready markdown.
        let inspect = cmd_with_env(
            &fixture.env,
            &[],
            &[
                "transfer",
                "inspect",
                bundle_dir.to_str().unwrap(),
                "--json",
            ],
        );
        assert!(inspect.status.success(), "{label}: inspect failed");
        let inspected = parse_json_output(&inspect);
        assert_eq!(inspected["manifest"]["bundle_id"], manifest["bundle_id"]);
        assert_eq!(inspected["handoff_markdown"].as_str().unwrap(), handoff);
        let markdown = cmd_with_env(
            &fixture.env,
            &[],
            &["transfer", "markdown", bundle_dir.to_str().unwrap()],
        );
        assert!(markdown.status.success());
        assert_eq!(String::from_utf8_lossy(&markdown.stdout), handoff);

        // Launch preview must never spawn the target CLI.
        let launches_before = fixture.launch_entries().len();
        let launch_preview = cmd_with_env(
            &fixture.env,
            &fixture.launch_envs(),
            &[
                "transfer",
                "launch",
                bundle_dir.to_str().unwrap(),
                "--to",
                target_agent,
                "--json",
            ],
        );
        assert!(
            launch_preview.status.success(),
            "{label}: launch preview failed: {}",
            String::from_utf8_lossy(&launch_preview.stderr)
        );
        let preview_value = parse_json_output(&launch_preview);
        assert_eq!(preview_value["launched"], false, "{label}");
        assert_eq!(preview_value["not_native_history"], true, "{label}");
        assert_eq!(
            fixture.launch_entries().len(),
            launches_before,
            "{label}: preview launched a process"
        );

        // Explicit launch seeds the bounded handoff into a fresh target chat.
        let launch_apply = cmd_with_env(
            &fixture.env,
            &fixture.launch_envs(),
            &[
                "transfer",
                "launch",
                bundle_dir.to_str().unwrap(),
                "--to",
                target_agent,
                "--yes",
                "--json",
            ],
        );
        assert!(
            launch_apply.status.success(),
            "{label}: launch failed: {}",
            String::from_utf8_lossy(&launch_apply.stderr)
        );
        let launch_value = parse_json_output(&launch_apply);
        assert_eq!(launch_value["launched"], true, "{label}");
        assert_eq!(launch_value["success"], true, "{label}");
        assert_eq!(launch_value["not_native_history"], true, "{label}");
        assert_eq!(launch_value["exit_code"], 0, "{label}");
        let entries = fixture.launch_entries();
        assert_eq!(entries.len(), launches_before + 1, "{label}");
        let entry = entries.last().unwrap();
        assert_eq!(entry["kind"], target_agent, "{label}");
        assert_eq!(
            std::fs::canonicalize(entry["cwd"].as_str().unwrap()).unwrap(),
            dest.as_path(),
            "{label}: cwd must be destination"
        );
        let argv: Vec<String> = entry["argv"]
            .as_array()
            .unwrap()
            .iter()
            .map(|v| v.as_str().unwrap().to_string())
            .collect();
        let prompt = match target_agent {
            "codex" => {
                assert_eq!(argv[0], "exec", "{label}");
                assert!(argv.contains(&"--skip-git-repo-check".to_string()));
                assert!(argv.contains(&"--sandbox".to_string()));
                assert!(argv.contains(&"read-only".to_string()));
                assert!(argv.contains(&"--cd".to_string()));
                assert!(argv.contains(&dest.to_string_lossy().to_string()));
                assert_eq!(argv.last().unwrap(), "-");
                assert!(!argv.iter().any(|arg| arg == "resume" || arg == "fork"));
                entry["stdin"].as_str().unwrap().to_string()
            }
            "claude" => {
                assert_eq!(argv[0], "-p", "{label}");
                assert!(!argv
                    .iter()
                    .any(|arg| arg == "--resume" || arg == "--continue" || arg == "-c"));
                argv[1].clone()
            }
            "opencode" => {
                assert_eq!(argv[0], "run", "{label}");
                assert!(!argv.iter().any(|arg| arg == "--session"
                    || arg == "--continue"
                    || arg == "--fork"
                    || arg == "-c"
                    || arg == "-s"));
                assert!(argv.iter().any(|arg| arg.contains("not native history")));
                argv.last().unwrap().clone()
            }
            other => panic!("unknown target {other}"),
        };
        assert_eq!(
            prompt, handoff,
            "{label}: seeded prompt must equal bounded handoff.md"
        );
        assert!(prompt.chars().count() <= 6000, "{label}");
        assert!(!prompt.contains("sk-or-test"), "{label}");
        assert!(prompt.contains("NOT native chat history"), "{label}");

        // Source chats, source repos, and destination git state remain unchanged.
        assert_eq!(
            fixture.source_fixture_hashes(source_agent),
            source_hashes_before,
            "{label}: source fixture changed"
        );
        if fixture.git_available {
            assert_eq!(
                fixture.env.git_head(source_repo),
                source_head_before,
                "{label}"
            );
            assert_eq!(
                fixture.env.git_branch(source_repo),
                source_branch_before,
                "{label}"
            );
            assert_eq!(fixture.env.git_head(dest), dest_head_before, "{label}");
            assert_eq!(fixture.env.git_branch(dest), dest_branch_before, "{label}");
        }
    }
}

#[test]
fn transfer_bundles_bound_handoff_reject_tampering_and_warn_on_git_state() {
    let fixture = SourceFixture::new();
    // Huge transcript to force the bounded handoff limit while transcript.jsonl keeps everything.
    let huge_config = fixture.env.path("codex-huge.json");
    let huge_log = fixture.env.path("codex-huge.log");
    let long_text = "Long handoff content. ".repeat(500);
    let turns: Vec<Value> = (0..10)
        .map(|index| {
            json!({
                "id": format!("huge-turn-{index}"),
                "startedAt": 1797410000i64 + index,
                "completedAt": 1797410005i64 + index,
                "items": [
                    {"type": "userMessage", "id": format!("huge-u-{index}"), "content": [{"type": "text", "text": format!("User message {index}. {long_text}")}]},
                    {"type": "agentMessage", "id": format!("huge-a-{index}"), "text": format!("Assistant message {index}. {long_text}")}
                ]
            })
        })
        .collect();
    write_json(
        &huge_config,
        &json!({
            "threads": [{
                "id": "chat-huge",
                "name": "Huge synthetic thread",
                "cwd": fixture.codex_repo,
                "createdAt": 1797410000i64,
                "updatedAt": 1797411000i64,
                "turns": turns
            }]
        }),
    );
    let huge_wrapper = fixture
        .env
        .codex_wrapper("codex-huge-bin", &huge_config, &huge_log);
    let codex_home = fixture.codex_home.to_string_lossy().to_string();
    let scope = [
        "--root".to_string(),
        fixture.codex_repo.to_string_lossy().to_string(),
        "--profile".to_string(),
        format!("codex:default={codex_home}"),
    ];
    let out_dir = fixture.env.path("bundles/huge");
    let mut args = vec![
        "transfer".to_string(),
        "create".to_string(),
        "codex:chat-huge".to_string(),
        "--dest".to_string(),
        fixture.dest_claude.to_string_lossy().to_string(),
        "--out".to_string(),
        out_dir.to_string_lossy().to_string(),
        "--json".to_string(),
    ];
    args.extend(scope.clone());
    let arg_refs: Vec<&str> = args.iter().map(String::as_str).collect();
    let envs = [("CLEANMYAGENT_CODEX_BIN", huge_wrapper.to_str().unwrap())];
    let output = cmd_with_env(&fixture.env, &envs, &arg_refs);
    assert!(
        output.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let created = parse_json_output(&output);
    let manifest = &created["manifest"];
    assert!(manifest["handoff"]["chars"].as_u64().unwrap() <= 6000);
    assert_eq!(manifest["transcript"]["message_count"], 20);
    let handoff = std::fs::read_to_string(out_dir.join("handoff.md")).unwrap();
    assert!(handoff.chars().count() <= 6000);
    assert_eq!(
        handoff.chars().count() as u64,
        manifest["handoff"]["chars"].as_u64().unwrap()
    );
    let transcript = std::fs::read_to_string(out_dir.join("transcript.jsonl")).unwrap();
    assert_eq!(transcript.lines().count(), 20);

    // Tampered handoff is rejected.
    let handoff_path = out_dir.join("handoff.md");
    let original_handoff = std::fs::read(&handoff_path).unwrap();
    let mut tampered_handoff = original_handoff.clone();
    tampered_handoff.push(b'X');
    std::fs::write(&handoff_path, &tampered_handoff).unwrap();
    let inspect = fixture
        .env
        .run_cma(&["transfer", "inspect", out_dir.to_str().unwrap()]);
    assert_eq!(inspect.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&inspect.stderr).contains("integrity"));
    // Symlinked bundle file is rejected.
    std::fs::remove_file(&handoff_path).unwrap();
    let elsewhere = fixture.env.path("elsewhere-handoff.md");
    std::fs::write(&elsewhere, &original_handoff).unwrap();
    std::os::unix::fs::symlink(&elsewhere, &handoff_path).unwrap();
    let inspect = fixture
        .env
        .run_cma(&["transfer", "inspect", out_dir.to_str().unwrap()]);
    assert_eq!(inspect.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&inspect.stderr).contains("symlink"));
    std::fs::remove_file(&handoff_path).unwrap();
    std::fs::write(&handoff_path, &original_handoff).unwrap();

    // Bundle version mismatch is rejected explicitly.
    let manifest_path = out_dir.join("manifest.json");
    let mut manifest_value = read_json(&manifest_path);
    manifest_value["version"] = json!(99);
    write_json(&manifest_path, &manifest_value);
    let inspect = fixture
        .env
        .run_cma(&["transfer", "inspect", out_dir.to_str().unwrap()]);
    assert_eq!(inspect.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&inspect.stderr).contains("unsupported bundle version"));

    // Unredacted credential added to a transcript (with matching hashes) is rejected.
    let leak_dir = fixture.env.path("bundles/leak");
    let created_leak = create_bundle(&fixture, "codex", &fixture.dest_claude, &leak_dir);
    let leak_manifest_path = leak_dir.join("manifest.json");
    let mut leak_manifest = created_leak["manifest"].clone();
    let mut transcript_lines: Vec<Value> =
        std::fs::read_to_string(leak_dir.join("transcript.jsonl"))
            .unwrap()
            .lines()
            .map(|line| serde_json::from_str(line).unwrap())
            .collect();
    transcript_lines[0]["text"] = json!("leaked key sk-or-test");
    let new_transcript = transcript_lines
        .iter()
        .map(|v| serde_json::to_string(v).unwrap())
        .collect::<Vec<_>>()
        .join("\n")
        + "\n";
    std::fs::write(leak_dir.join("transcript.jsonl"), &new_transcript).unwrap();
    leak_manifest["transcript"]["sha256"] = json!(common::sha256_bytes(new_transcript.as_bytes()));
    leak_manifest["transcript"]["bytes"] = json!(new_transcript.len());
    write_json(&leak_manifest_path, &leak_manifest);
    let inspect = fixture
        .env
        .run_cma(&["transfer", "inspect", leak_dir.to_str().unwrap()]);
    assert_eq!(inspect.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&inspect.stderr).contains("unredacted"));

    // Git warnings: clean same-repo destination has no mismatch; dirty destination warns;
    // a linked worktree warns about worktree mismatch. Nothing switches branches or commits.
    let same_repo_bundle = fixture.env.path("bundles/same-repo");
    let same_repo = create_bundle(&fixture, "codex", &fixture.codex_repo, &same_repo_bundle);
    let same_warnings = same_repo["manifest"]["warnings"].as_array().unwrap();
    assert!(
        !same_warnings
            .iter()
            .any(|w| w.as_str().unwrap().contains("repository/worktree mismatch")),
        "unexpected mismatch warning: {same_warnings:?}"
    );
    let branch_before = fixture.env.git_branch(&fixture.codex_repo);
    let head_before = fixture.env.git_head(&fixture.codex_repo);
    if fixture.git_available {
        // Add an uncommitted file in the same repo; bundle creation must only warn.
        std::fs::write(fixture.codex_repo.join("UNCOMMITTED.txt"), "dirty\n").unwrap();
        let dirty_bundle = fixture.env.path("bundles/dirty-same-repo");
        let dirty = create_bundle(&fixture, "codex", &fixture.codex_repo, &dirty_bundle);
        assert!(dirty["manifest"]["warnings"]
            .as_array()
            .unwrap()
            .iter()
            .any(|w| w.as_str().unwrap().contains("uncommitted changes")));
        assert!(!dirty["manifest"]["warnings"]
            .as_array()
            .unwrap()
            .iter()
            .any(|w| w.as_str().unwrap().contains("repository/worktree mismatch")));
        assert_eq!(fixture.env.git_branch(&fixture.codex_repo), branch_before);
        assert_eq!(fixture.env.git_head(&fixture.codex_repo), head_before);
        std::fs::remove_file(fixture.codex_repo.join("UNCOMMITTED.txt")).unwrap();

        // Linked worktree of the same repository.
        let worktree = fixture.env.path("codex-worktree");
        let add = fixture.env.run_git(
            &fixture.codex_repo,
            &[
                "worktree",
                "add",
                "-q",
                "-b",
                "cma-fixture-wt",
                worktree.to_str().unwrap(),
            ],
        );
        if add.status.success() {
            let worktree = std::fs::canonicalize(&worktree).unwrap();
            let wt_bundle = fixture.env.path("bundles/worktree-dest");
            let wt = create_bundle(&fixture, "codex", &worktree, &wt_bundle);
            assert!(wt["manifest"]["warnings"]
                .as_array()
                .unwrap()
                .iter()
                .any(|w| w
                    .as_str()
                    .unwrap()
                    .contains("different git worktrees of the same repository")));
            assert_eq!(fixture.env.git_branch(&fixture.codex_repo), branch_before);
            assert_eq!(fixture.env.git_head(&fixture.codex_repo), head_before);
            assert_eq!(fixture.env.git_branch(&worktree), "cma-fixture-wt");
        }
    }
}

#[test]
fn opencode_native_import_validates_verifies_collisions_and_failures_keep_source_unchanged() {
    let fixture = SourceFixture::new();
    let bundle_dir = fixture.env.path("bundles/opencode-native");
    let _ = create_bundle(&fixture, "opencode", &fixture.dest_open, &bundle_dir);
    let bundle_hashes = [
        sha256_file(&bundle_dir.join("manifest.json")),
        sha256_file(&bundle_dir.join("transcript.jsonl")),
        sha256_file(&bundle_dir.join("handoff.md")),
    ];
    let original_state = read_json(&fixture.opencode_state);
    let original_source_session = original_state["sessions"]
        .as_array()
        .unwrap()
        .iter()
        .find(|session| session["info"]["id"] == "ses_source_open")
        .unwrap()
        .clone();
    let state_before_preview = sha256_file(&fixture.opencode_state);

    let (envs, scope, _) = fixture.source_scope("opencode");
    let mut base_args: Vec<String> = vec![
        "transfer".to_string(),
        "native-import".to_string(),
        bundle_dir.to_string_lossy().to_string(),
        "--to".to_string(),
        "opencode".to_string(),
        "--dest".to_string(),
        fixture.dest_open.to_string_lossy().to_string(),
        "--json".to_string(),
    ];
    base_args.extend(scope.clone());
    let base_refs: Vec<&str> = base_args.iter().map(String::as_str).collect();

    // Preview only: no import call, no state change, no source change.
    let preview = cmd_with_env(&fixture.env, &envs, &base_refs);
    assert!(
        preview.status.success(),
        "preview stderr: {}",
        String::from_utf8_lossy(&preview.stderr)
    );
    let preview_json = parse_json_output(&preview);
    assert_eq!(preview_json["route"], "native_open_code_v2_import");
    assert_eq!(preview_json["applied"], false);
    assert_eq!(preview_json["verified"], false);
    assert_eq!(preview_json["projected_message_count"], 2);
    assert!(preview_json["error"].is_null());
    assert_eq!(sha256_file(&fixture.opencode_state), state_before_preview);
    let log_before = std::fs::read_to_string(&fixture.opencode_log).unwrap_or_default();
    assert!(!has_real_invocation(&log_before, "import"));
    assert!(!has_real_invocation(&log_before, "export"));

    // Apply: official import with fresh IDs + read-back + export verification.
    let mut apply_args = base_args.clone();
    apply_args.push("--yes".to_string());
    let apply_refs: Vec<&str> = apply_args.iter().map(String::as_str).collect();
    let apply = cmd_with_env(&fixture.env, &envs, &apply_refs);
    assert!(
        apply.status.success(),
        "apply stderr: {}\nstdout: {}",
        String::from_utf8_lossy(&apply.stderr),
        String::from_utf8_lossy(&apply.stdout)
    );
    let applied = parse_json_output(&apply);
    assert_eq!(applied["applied"], true);
    assert_eq!(applied["verified"], true);
    assert_eq!(applied["count_matches"], true);
    assert_eq!(applied["order_matches"], true);
    assert_eq!(applied["project_matches"], true);
    assert_eq!(applied["export_format_matches"], true);
    assert_eq!(applied["projected_message_count"], 2);
    assert_eq!(applied["imported_message_count"], 2);
    assert!(applied["error"].is_null());
    let fresh_session_id = applied["fresh_session_id"].as_str().unwrap().to_string();
    assert!(fresh_session_id.starts_with("ses_"));
    let remap = applied["id_remap"].as_array().unwrap();
    assert_eq!(remap.len(), 2);
    let new_message_ids: Vec<&str> = remap
        .iter()
        .map(|item| item["new_message_id"].as_str().unwrap())
        .collect();
    assert!(new_message_ids.iter().all(|id| id.starts_with("msg_")));
    assert_ne!(new_message_ids[0], new_message_ids[1]);
    assert!(new_message_ids
        .iter()
        .all(|id| !id.contains("op-u1") && !id.contains("op-a1")));

    // Source OpenCode session is untouched; imported session exists with fresh IDs in dest.
    let state_after = read_json(&fixture.opencode_state);
    let source_after = state_after["sessions"]
        .as_array()
        .unwrap()
        .iter()
        .find(|session| session["info"]["id"] == "ses_source_open")
        .unwrap();
    assert_eq!(source_after, &original_source_session);
    let imported = state_after["sessions"]
        .as_array()
        .unwrap()
        .iter()
        .find(|session| session["info"]["id"] == fresh_session_id)
        .expect("imported session stored");
    assert_eq!(
        std::fs::canonicalize(imported["info"]["location"]["directory"].as_str().unwrap()).unwrap(),
        fixture.dest_open
    );
    assert!(imported["info"]["title"]
        .as_str()
        .unwrap()
        .contains("portable handoff"));
    let imported_messages = imported["messages"].as_array().unwrap();
    assert_eq!(imported_messages.len(), 2);
    assert_eq!(imported_messages[0]["id"], new_message_ids[0]);
    assert_eq!(imported_messages[1]["id"], new_message_ids[1]);
    assert_eq!(imported_messages[0]["type"], "user");
    assert_eq!(imported_messages[1]["type"], "assistant");
    assert_eq!(
        imported_messages[0]["text"],
        "Build OpenCode portable transfer with key [REDACTED:api_key]"
    );
    assert!(imported_messages[1]["content"][0]["text"]
        .as_str()
        .unwrap()
        .contains("Decision: keep no durable index."));
    assert!(!imported_messages
        .iter()
        .any(|message| serde_json::to_string(message)
            .unwrap()
            .contains("sk-or-test")));
    // Bundle files were not modified by import.
    assert_eq!(
        bundle_hashes,
        [
            sha256_file(&bundle_dir.join("manifest.json")),
            sha256_file(&bundle_dir.join("transcript.jsonl")),
            sha256_file(&bundle_dir.join("handoff.md")),
        ]
    );
    // Log includes exactly the official import + read-back export calls.
    let log = std::fs::read_to_string(&fixture.opencode_log).unwrap();
    assert!(has_real_invocation(&log, "import"));
    assert!(log.contains("--directory"));
    assert!(has_real_invocation(&log, "export"));
    assert!(log.contains("session list --format json"));
    assert!(log.contains("session.message.list"));

    // Duplicate/collision safety in the synthetic importer: as the mock tracks global message
    // IDs, a fresh import of the same bundle must use fresh IDs and still succeed.
    let second_bundle = fixture.env.path("bundles/opencode-native-2");
    let _ = create_bundle(&fixture, "opencode", &fixture.dest_open, &second_bundle);
    let mut second_args: Vec<String> = vec![
        "transfer".to_string(),
        "native-import".to_string(),
        second_bundle.to_string_lossy().to_string(),
        "--to".to_string(),
        "opencode".to_string(),
        "--dest".to_string(),
        fixture.dest_open.to_string_lossy().to_string(),
        "--yes".to_string(),
        "--json".to_string(),
    ];
    second_args.extend(scope.clone());
    let second_refs: Vec<&str> = second_args.iter().map(String::as_str).collect();
    let second = cmd_with_env(&fixture.env, &envs, &second_refs);
    assert!(second.status.success());
    let second_json = parse_json_output(&second);
    assert_eq!(second_json["verified"], true);
    assert_ne!(second_json["fresh_session_id"], applied["fresh_session_id"]);
    let second_ids: Vec<&str> = second_json["id_remap"]
        .as_array()
        .unwrap()
        .iter()
        .map(|item| item["new_message_id"].as_str().unwrap())
        .collect();
    assert!(second_ids.iter().all(|id| !new_message_ids.contains(id)));

    // Failed import command: reported as failure, source unchanged.
    let state_before_failure = sha256_file(&fixture.opencode_state);
    let fail_config = fixture.env.path("opencode-fail-import-config.json");
    write_json(
        &fail_config,
        &json!({"version": "opencode v2.6.4", "fail_import": true}),
    );
    let fail_state = fixture.env.path("opencode-fail-import-state.json");
    std::fs::copy(&fixture.opencode_state, &fail_state).unwrap();
    let fail_wrapper = fixture.env.opencode_wrapper(
        "opencode-fail-import-bin",
        &fail_config,
        &fail_state,
        &fixture.env.path("opencode-fail.log"),
    );
    let mut fail_envs = envs.clone();
    for item in &mut fail_envs {
        if item.0 == "CLEANMYAGENT_OPENCODE_BIN" {
            *item = ("CLEANMYAGENT_OPENCODE_BIN", fail_wrapper.to_str().unwrap());
        }
    }
    let fail = cmd_with_env(&fixture.env, &fail_envs, &apply_refs);
    assert_eq!(
        fail.status.code(),
        Some(1),
        "failed import must exit non-zero"
    );
    let fail_json = parse_json_output(&fail);
    assert_eq!(fail_json["applied"], false);
    assert_eq!(fail_json["verified"], false);
    assert!(fail_json["error"].as_str().unwrap().contains("import"));
    assert_eq!(sha256_file(&fail_state), state_before_failure);
    assert_eq!(sha256_file(&fixture.opencode_state), state_before_failure);

    // Read-back mismatch: imported but unverified, failure reported, source unchanged.
    let corrupt_config = fixture.env.path("opencode-corrupt-config.json");
    write_json(
        &corrupt_config,
        &json!({"version": "opencode v2.6.4", "corrupt_readback": true}),
    );
    let corrupt_state = fixture.env.path("opencode-corrupt-state.json");
    std::fs::copy(&fixture.opencode_state, &corrupt_state).unwrap();
    let corrupt_wrapper = fixture.env.opencode_wrapper(
        "opencode-corrupt-bin",
        &corrupt_config,
        &corrupt_state,
        &fixture.env.path("opencode-corrupt.log"),
    );
    let mut corrupt_envs = envs.clone();
    for item in &mut corrupt_envs {
        if item.0 == "CLEANMYAGENT_OPENCODE_BIN" {
            *item = (
                "CLEANMYAGENT_OPENCODE_BIN",
                corrupt_wrapper.to_str().unwrap(),
            );
        }
    }
    let corrupt = cmd_with_env(&fixture.env, &corrupt_envs, &apply_refs);
    assert_eq!(corrupt.status.code(), Some(1));
    let corrupt_json = parse_json_output(&corrupt);
    assert_eq!(corrupt_json["applied"], true);
    assert_eq!(corrupt_json["verified"], false);
    assert_eq!(corrupt_json["order_matches"], false);
    assert!(corrupt_json["error"]
        .as_str()
        .unwrap()
        .contains("read-back verification failed"));

    // Unsupported V1 / missing format flags fail closed without calling import.
    let v1_config = fixture.env.path("opencode-v1-config.json");
    write_json(&v1_config, &json!({"version": "opencode v1.9.0"}));
    let v1_state = fixture.env.path("opencode-v1-state.json");
    std::fs::copy(&fixture.opencode_state, &v1_state).unwrap();
    let v1_log = fixture.env.path("opencode-v1.log");
    let v1_wrapper =
        fixture
            .env
            .opencode_wrapper("opencode-v1-bin", &v1_config, &v1_state, &v1_log);
    let mut v1_envs = envs.clone();
    for item in &mut v1_envs {
        if item.0 == "CLEANMYAGENT_OPENCODE_BIN" {
            *item = ("CLEANMYAGENT_OPENCODE_BIN", v1_wrapper.to_str().unwrap());
        }
    }
    let v1 = cmd_with_env(&fixture.env, &v1_envs, &apply_refs);
    assert_eq!(v1.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&v1.stderr).contains("not V2"));
    assert_eq!(sha256_file(&v1_state), state_before_failure);
    assert!(!has_real_invocation(
        &std::fs::read_to_string(&v1_log).unwrap_or_default(),
        "import"
    ));

    let no_sanitize_config = fixture.env.path("opencode-no-sanitize.json");
    write_json(
        &no_sanitize_config,
        &json!({"version": "opencode v2.6.4", "help_no_export_sanitize": true}),
    );
    let no_sanitize_state = fixture.env.path("opencode-no-sanitize-state.json");
    std::fs::copy(&fixture.opencode_state, &no_sanitize_state).unwrap();
    let no_sanitize_log = fixture.env.path("opencode-no-sanitize.log");
    let no_sanitize_wrapper = fixture.env.opencode_wrapper(
        "opencode-no-sanitize-bin",
        &no_sanitize_config,
        &no_sanitize_state,
        &no_sanitize_log,
    );
    let mut ns_envs = envs.clone();
    for item in &mut ns_envs {
        if item.0 == "CLEANMYAGENT_OPENCODE_BIN" {
            *item = (
                "CLEANMYAGENT_OPENCODE_BIN",
                no_sanitize_wrapper.to_str().unwrap(),
            );
        }
    }
    let ns = cmd_with_env(&fixture.env, &ns_envs, &apply_refs);
    assert_eq!(ns.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&ns.stderr).contains("session export --sanitize"));
    assert!(!has_real_invocation(
        &std::fs::read_to_string(&no_sanitize_log).unwrap_or_default(),
        "import"
    ));
}

#[tokio::test]
async fn open_in_opencode_compacts_context_imports_verified_session_and_opens_terminal() {
    let fixture = SourceFixture::new();
    let codex_repo = fixture.codex_repo.clone();
    let ctx = cleanmyagent::context::AppContext {
        codex_home: fixture.codex_home.clone(),
        codex_profiles: vec![cleanmyagent::context::CodexProfile {
            label: "default".to_string(),
            home: fixture.codex_home.clone(),
        }],
        codex_bin: fixture.codex_wrapper.to_string_lossy().to_string(),
        opencode_bin: fixture.opencode_wrapper.to_string_lossy().to_string(),
        opencode_dir: fixture.opencode_repo.clone(),
        opencode_server: None,
        opencode_all_projects: false,
        claude_config_dir: fixture.claude_home.clone(),
        claude_helper: Some(fixture.claude_wrapper.clone()),
        claude_bin: "claude".to_string(),
        codex_profile: "default".to_string(),
        claude_profile: "default".to_string(),
        opencode_profile: "opencode".to_string(),
    };
    let opener_log = fixture.env.path("terminal-opener.log");
    let opener = fixture.env.path("bin/fake-terminal-opener");
    common::write_script(
        &opener,
        &format!(
            "#!/bin/sh\nprintf '%s\\n' \"$1\" >> {}\nexec \"$1\"\n",
            common::shell_quote(&opener_log.to_string_lossy())
        ),
    );
    let source_hashes = fixture.source_fixture_hashes("codex");
    let source_head = if fixture.git_available {
        fixture.env.git_head(&codex_repo)
    } else {
        String::new()
    };
    let source_branch = if fixture.git_available {
        fixture.env.git_branch(&codex_repo)
    } else {
        String::new()
    };

    let outcome = cleanmyagent::transfer::open_compacted_in_opencode_with_opener(
        &ctx,
        cleanmyagent::model::AgentKind::Codex,
        "chat-codex-1",
        Some("default"),
        &codex_repo,
        Some(&opener),
    )
    .await
    .expect("compacted open in OpenCode");
    assert_eq!(outcome.source_agent, cleanmyagent::model::AgentKind::Codex);
    assert_eq!(outcome.source_session_id, "chat-codex-1");
    assert_eq!(
        std::fs::canonicalize(&outcome.source_project).unwrap(),
        codex_repo
    );
    assert!(outcome.fresh_opencode_session_id.starts_with("ses_"));
    assert!(outcome.opencode_title.contains("Compacted handoff"));
    assert!(outcome.opencode_title.contains("Codex"));
    assert_eq!(outcome.imported_message_count, 1);
    assert!(outcome.context_compacted);
    assert!(!outcome.full_transcript_imported);
    assert!(outcome.handoff_chars > 0 && outcome.handoff_chars <= 6000);
    assert!(outcome.terminal_opened);

    // The imported OpenCode session contains one compacted handoff message, not the full transcript.
    let state = read_json(&fixture.opencode_state);
    let imported = state["sessions"]
        .as_array()
        .unwrap()
        .iter()
        .find(|session| session["info"]["id"] == outcome.fresh_opencode_session_id)
        .expect("compacted OpenCode session stored");
    assert_eq!(
        std::fs::canonicalize(imported["info"]["location"]["directory"].as_str().unwrap()).unwrap(),
        codex_repo
    );
    assert!(imported["info"]["title"]
        .as_str()
        .unwrap()
        .contains("Compacted handoff"));
    let imported_messages = imported["messages"].as_array().unwrap();
    assert_eq!(imported_messages.len(), 1);
    assert_eq!(imported_messages[0]["type"], "user");
    let imported_text = imported_messages[0]["text"].as_str().unwrap();
    assert!(imported_text.contains("# Portable chat handoff"));
    assert!(imported_text.contains("NOT native chat history"));
    assert!(imported_text.contains("Decision: keep no durable index."));
    assert!(imported_text.contains("## Next step"));
    assert!(imported_text.contains("verify all six handoff directions."));
    assert!(imported_text.contains("[REDACTED:api_key]"));
    assert!(!imported_text.contains("sk-or-test"));
    assert!(imported_text.chars().count() <= 6000);
    assert!(!imported_messages
        .iter()
        .any(|message| message["type"] == "assistant"));

    // Terminal launcher exists, is executable, cd's to the source project dir, and starts
    // OpenCode on the fresh session in a new terminal via the opener.
    let script_path = PathBuf::from(&outcome.terminal_script);
    assert!(script_path.is_file(), "terminal launcher script exists");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(
            std::fs::metadata(&script_path)
                .unwrap()
                .permissions()
                .mode()
                & 0o777,
            0o700
        );
    }
    let script_text = std::fs::read_to_string(&script_path).unwrap();
    assert!(script_text.contains(&format!("cd {}", codex_repo.display())));
    assert!(script_text.contains("--session"));
    assert!(script_text.contains(&outcome.fresh_opencode_session_id));
    let opener_entries = std::fs::read_to_string(&opener_log).unwrap();
    assert!(opener_entries.contains(&script_path.to_string_lossy().to_string()));

    // Fake opencode recorded the interactive `--session` launch with cwd = source project dir.
    let opencode_log = std::fs::read_to_string(&fixture.opencode_log).unwrap();
    let log_entries: Vec<Value> = opencode_log
        .lines()
        .filter(|line| !line.trim().is_empty())
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    assert!(log_entries.iter().any(|entry| entry["args_joined"]
        .as_str()
        .unwrap()
        .starts_with("session import")));
    let terminal_entry = log_entries
        .iter()
        .find(|entry| {
            entry["args"]
                .as_array()
                .map(|args| args.first().and_then(Value::as_str) == Some("--session"))
                .unwrap_or(false)
        })
        .expect("terminal script invoked opencode --session");
    assert_eq!(
        std::fs::canonicalize(terminal_entry["cwd"].as_str().unwrap()).unwrap(),
        codex_repo
    );
    assert_eq!(
        terminal_entry["args"][1].as_str().unwrap(),
        outcome.fresh_opencode_session_id
    );

    // Source chat/fixture and git state remain unchanged.
    assert_eq!(fixture.source_fixture_hashes("codex"), source_hashes);
    if fixture.git_available {
        assert_eq!(fixture.env.git_head(&codex_repo), source_head);
        assert_eq!(fixture.env.git_branch(&codex_repo), source_branch);
    }

    // Unsupported V1 fails closed before importing or opening a terminal.
    let v1_fixture = SourceFixture::new();
    write_json(
        &v1_fixture.opencode_config,
        &json!({"version": "opencode v1.9.0"}),
    );
    let v1_opener_log = v1_fixture.env.path("terminal-opener-v1.log");
    let v1_opener = v1_fixture.env.path("bin/fake-terminal-opener-v1");
    common::write_script(
        &v1_opener,
        &format!(
            "#!/bin/sh\nprintf '%s\\n' \"$1\" >> {}\n",
            common::shell_quote(&v1_opener_log.to_string_lossy())
        ),
    );
    let v1_ctx = cleanmyagent::context::AppContext {
        codex_home: v1_fixture.codex_home.clone(),
        codex_profiles: vec![cleanmyagent::context::CodexProfile {
            label: "default".to_string(),
            home: v1_fixture.codex_home.clone(),
        }],
        codex_bin: v1_fixture.codex_wrapper.to_string_lossy().to_string(),
        opencode_bin: v1_fixture.opencode_wrapper.to_string_lossy().to_string(),
        opencode_dir: v1_fixture.opencode_repo.clone(),
        opencode_server: None,
        opencode_all_projects: false,
        claude_config_dir: v1_fixture.claude_home.clone(),
        claude_helper: Some(v1_fixture.claude_wrapper.clone()),
        claude_bin: "claude".to_string(),
        codex_profile: "default".to_string(),
        claude_profile: "default".to_string(),
        opencode_profile: "opencode".to_string(),
    };
    let state_before = sha256_file(&v1_fixture.opencode_state);
    let error = cleanmyagent::transfer::open_compacted_in_opencode_with_opener(
        &v1_ctx,
        cleanmyagent::model::AgentKind::Codex,
        "chat-codex-1",
        Some("default"),
        &v1_fixture.codex_repo,
        Some(&v1_opener),
    )
    .await
    .unwrap_err();
    assert!(error.to_string().contains("not V2"), "{error}");
    assert_eq!(sha256_file(&v1_fixture.opencode_state), state_before);
    assert!(!v1_opener_log.exists());
}

#[test]
fn claude_to_codex_points_to_official_import_and_unsupported_routes_use_portable_handoff() {
    let fixture = SourceFixture::new();
    let claude_bundle = fixture.env.path("bundles/claude-to-codex");
    let _ = create_bundle(&fixture, "claude", &fixture.dest_codex, &claude_bundle);
    let claude_state_hash = sha256_file(&fixture.claude_config);
    let output = fixture.env.run_cma(&[
        "transfer",
        "native-import",
        claude_bundle.to_str().unwrap(),
        "--to",
        "codex",
        "--dest",
        fixture.dest_codex.to_str().unwrap(),
        "--yes",
        "--json",
    ]);
    assert!(
        output.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let report = parse_json_output(&output);
    assert_eq!(report["route"], "official_codex_import");
    assert_eq!(report["applied"], false);
    assert_eq!(report["verified"], false);
    assert!(report["instructions"]
        .as_str()
        .unwrap()
        .contains("official `/import`"));
    assert!(report["instructions"]
        .as_str()
        .unwrap()
        .contains("never treat a seeded prompt as native history"));
    assert_eq!(sha256_file(&fixture.claude_config), claude_state_hash);

    // Unsupported native route falls back to the portable handoff instructions.
    let output = fixture.env.run_cma(&[
        "transfer",
        "native-import",
        claude_bundle.to_str().unwrap(),
        "--to",
        "claude",
        "--yes",
        "--json",
    ]);
    assert_eq!(output.status.code(), Some(2));
    let report = parse_json_output(&output);
    assert_eq!(report["route"], "portable_handoff_only");
    assert!(report["instructions"]
        .as_str()
        .unwrap()
        .contains("portable handoff"));
    assert_eq!(report["applied"], false);

    // Codex → Codex is also portable-only.
    let codex_bundle = fixture.env.path("bundles/codex-to-codex");
    let _ = create_bundle(&fixture, "codex", &fixture.dest_codex, &codex_bundle);
    let output = fixture.env.run_cma(&[
        "transfer",
        "native-import",
        codex_bundle.to_str().unwrap(),
        "--to",
        "codex",
        "--json",
    ]);
    assert_eq!(output.status.code(), Some(2));
    let report = parse_json_output(&output);
    assert_eq!(report["route"], "portable_handoff_only");
}
