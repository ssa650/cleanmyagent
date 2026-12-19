use async_trait::async_trait;
use cleanmyagent::agents::claude::{ClaudeActivityProbe, ClaudeAdapter, ClaudeProbe};
use cleanmyagent::agents::codex::CodexAdapter;
use cleanmyagent::agents::opencode::OpenCodeAdapter;
use cleanmyagent::agents::{AdapterError, AgentAdapter, DeleteError};
use cleanmyagent::context::AppContext;
use cleanmyagent::model::{Activity, DeletionScope};
use std::path::{Path, PathBuf};
use std::sync::Arc;

fn write_script(path: &Path, body: &str) -> PathBuf {
    use std::os::unix::fs::PermissionsExt;
    std::fs::write(path, body).unwrap();
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).unwrap();
    path.to_path_buf()
}

fn base_ctx(temp: &Path) -> AppContext {
    let codex_home = temp.join("codex-home");
    AppContext {
        codex_home: codex_home.clone(),
        codex_profiles: vec![cleanmyagent::context::CodexProfile {
            label: "default".into(),
            home: codex_home,
        }],
        codex_bin: "codex".into(),
        opencode_bin: "opencode".into(),
        opencode_dir: temp.join("project"),
        opencode_server: None,
        opencode_all_projects: false,
        claude_config_dir: temp.join("claude-home"),
        claude_helper: None,
        claude_bin: "claude".into(),
        codex_profile: "default".into(),
        claude_profile: "default".into(),
        opencode_profile: "opencode".into(),
    }
}

fn shell_quote(path: &Path) -> String {
    path.to_string_lossy().replace('\'', "'\\''")
}

struct FixedProbe(Activity);
#[async_trait]
impl ClaudeActivityProbe for FixedProbe {
    async fn probe(&self) -> ClaudeProbe {
        ClaudeProbe {
            activity: self.0,
            detail: Some("mock process probe".into()),
        }
    }
}

#[tokio::test]
async fn opencode_adapter_uses_official_cli_commands_and_session_active() {
    let temp = tempfile::tempdir().unwrap();
    let log = temp.path().join("opencode.log");
    let sessions = temp.path().join("sessions.json");
    let active = temp.path().join("active.json");
    let fail_active = temp.path().join("fail_active");
    let fail_list = temp.path().join("fail_list");
    let project = temp.path().join("project");
    std::fs::create_dir_all(&project).unwrap();
    std::fs::write(
        &sessions,
        r#"[
          {"id":"ses_running","title":"Running OpenCode session","updated":1797500000000,"created":1797100000000,"projectId":"p","directory":"/tmp/project-a"},
          {"id":"ses_idle","title":"Idle OpenCode session","updated":1797061000000,"created":1797000000000,"projectId":"p","directory":"/tmp/project-a"},
          {"id":"ses_unsupported","title":"Old version session","updated":1797000000000,"created":1797000000000,"projectId":"p","directory":"/tmp/project-a"}
        ]"#,
    )
    .unwrap();
    std::fs::write(&active, r#"{"data":{"ses_running":{"type":"running"}}}"#).unwrap();
    let script = write_script(
        &temp.path().join("opencode"),
        &format!(
            r#"#!/bin/sh
printf '%s|%s\n' "$PWD" "$*" >> '{log}'
case "$*" in
  "session list --format json")
    if [ -f '{fail_list}' ]; then echo "list exploded" >&2; exit 1; fi
    cat '{sessions}'
    ;;
  "api session.active")
    if [ -f '{fail_active}' ]; then echo "server unreachable" >&2; exit 1; fi
    cat '{active}'
    ;;
  "session delete ses_unsupported")
    echo "error: unknown command 'delete'" >&2
    exit 1
    ;;
  "session delete "*)
    printf '{{"ok":true}}\n'
    ;;
  *)
    echo "unexpected args: $*" >&2
    exit 2
    ;;
esac
"#,
            log = shell_quote(&log),
            sessions = shell_quote(&sessions),
            active = shell_quote(&active),
            fail_active = shell_quote(&fail_active),
            fail_list = shell_quote(&fail_list),
        ),
    );
    let mut ctx = base_ctx(temp.path());
    ctx.opencode_bin = script.to_string_lossy().to_string();
    ctx.opencode_dir = project.clone();
    let adapter = OpenCodeAdapter::new(ctx.clone());

    let listed = adapter.list().await.unwrap();
    assert_eq!(listed.sessions.len(), 3);
    let running = listed
        .sessions
        .iter()
        .find(|s| s.id == "ses_running")
        .unwrap();
    let idle = listed.sessions.iter().find(|s| s.id == "ses_idle").unwrap();
    assert_eq!(running.activity, Activity::Running);
    assert_eq!(idle.activity, Activity::Idle);
    assert_eq!(running.summary, "Running OpenCode session");
    assert_eq!(running.project.as_deref(), Some("/tmp/project-a"));
    assert_eq!(running.size_bytes, None);
    assert!(running.removes_child_sessions);
    assert_eq!(running.deletion_scope, DeletionScope::LocalAgentData);
    assert!(listed
        .source
        .as_deref()
        .unwrap()
        .contains("session list --format json"));

    adapter.delete(idle).await.unwrap();
    let log_text = std::fs::read_to_string(&log).unwrap();
    assert!(log_text
        .lines()
        .any(|line| line.ends_with("|session list --format json")));
    assert!(log_text
        .lines()
        .any(|line| line.ends_with("|api session.active")));
    assert!(log_text
        .lines()
        .any(|line| line.ends_with("|session delete ses_idle")));
    let project_canonical = std::fs::canonicalize(&project).unwrap();
    assert!(log_text
        .lines()
        .all(|line| line.starts_with(&format!("{}|", project_canonical.display()))));

    // An old version without session delete is reported as unsupported; no file fallback exists.
    let unsupported = listed
        .sessions
        .iter()
        .find(|s| s.id == "ses_unsupported")
        .unwrap()
        .clone();
    let error = adapter.delete(&unsupported).await.unwrap_err();
    assert!(matches!(error, DeleteError::Unsupported(_)));
    assert!(error.to_string().contains("not supported"));

    // Activity lookup failure makes every session activity-unknown (they will be skipped).
    std::fs::write(&fail_active, "1").unwrap();
    let listed = adapter.list().await.unwrap();
    assert!(listed
        .sessions
        .iter()
        .all(|s| s.activity == Activity::Unknown));
    assert!(listed
        .issues
        .iter()
        .any(|issue| issue.contains("activity status unavailable")));
    std::fs::remove_file(&fail_active).unwrap();

    // Listing failure is an adapter error.
    std::fs::write(&fail_list, "1").unwrap();
    let error = adapter.list().await.unwrap_err();
    assert!(matches!(error, AdapterError::Failed(_)));
    assert!(error.to_string().contains("list exploded"));

    // Missing binary is reported as unavailable.
    let mut missing_ctx = ctx.clone();
    missing_ctx.opencode_bin = "cma-definitely-missing-opencode-binary".into();
    let error = OpenCodeAdapter::new(missing_ctx).list().await.unwrap_err();
    assert!(matches!(error, AdapterError::Unavailable(_)));
}

#[tokio::test]
async fn claude_adapter_uses_sdk_helper_and_passes_project_directory() {
    let temp = tempfile::tempdir().unwrap();
    let log = temp.path().join("claude-helper.log");
    let list_file = temp.path().join("claude-list.json");
    std::fs::write(
        &list_file,
        r#"{"ok":true,"deleteSupported":true,"sessions":[
          {"sessionId":"aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa","summary":"Invoice dashboard","firstPrompt":"Build an invoice dashboard","cwd":"/tmp/demo/app","lastModified":1797336300000,"fileSize":54437703},
          {"sessionId":"cccccccc-cccc-4ccc-8ccc-cccccccccccc","summary":"Unsupported delete case","cwd":"/tmp/demo/other"}
        ]}"#,
    )
    .unwrap();
    let helper = write_script(
        &temp.path().join("fake-claude-helper"),
        &format!(
            r#"#!/bin/sh
printf '%s|%s\n' "${{CLAUDE_CONFIG_DIR:-unset}}" "$*" >> '{log}'
if [ "$1" = "list" ]; then cat '{list_file}'; exit 0; fi
if [ "$1" = "delete" ]; then
  if [ "$3" = "cccccccc-cccc-4ccc-8ccc-cccccccccccc" ]; then
    printf '%s\n' '{{"ok":false,"code":"UNSUPPORTED","error":"deleteSession is not a function"}}'
    exit 1
  fi
  printf '%s\n' '{{"ok":true}}'
  exit 0
fi
printf '%s\n' '{{"ok":false,"code":"BAD_ARGS","error":"bad args"}}'
exit 1
"#,
            log = shell_quote(&log),
            list_file = shell_quote(&list_file),
        ),
    );
    let mut ctx = base_ctx(temp.path());
    ctx.claude_helper = Some(helper);
    ctx.claude_config_dir = temp.path().join("claude-home");
    let adapter = ClaudeAdapter::with_probe(ctx.clone(), Arc::new(FixedProbe(Activity::Idle)));
    let listed = adapter.list().await.unwrap();
    assert_eq!(listed.sessions.len(), 2);
    let first = listed
        .sessions
        .iter()
        .find(|s| s.id == "aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa")
        .unwrap();
    assert_eq!(first.summary, "Invoice dashboard");
    assert_eq!(first.size_bytes, Some(54_437_703));
    assert_eq!(first.project.as_deref(), Some("/tmp/demo/app"));
    assert_eq!(first.deletion_scope, DeletionScope::LocalTranscript);
    assert!(first
        .deletion_note
        .as_ref()
        .unwrap()
        .contains("not cloud deletion"));
    assert!(listed
        .source
        .as_deref()
        .unwrap()
        .contains("Anthropic Agent SDK listSessions/deleteSession"));

    adapter.delete(first).await.unwrap();
    let log_text = std::fs::read_to_string(&log).unwrap();
    let config_dir = ctx.claude_config_dir.to_string_lossy().to_string();
    assert!(log_text
        .lines()
        .any(|line| line == format!("{config_dir}|list")));
    assert!(log_text.lines().any(|line| line
        == format!(
            "{config_dir}|delete --id aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa --dir /tmp/demo/app"
        )));

    let unsupported = listed
        .sessions
        .iter()
        .find(|s| s.id == "cccccccc-cccc-4ccc-8ccc-cccccccccccc")
        .unwrap()
        .clone();
    let error = adapter.delete(&unsupported).await.unwrap_err();
    assert!(matches!(error, DeleteError::Unsupported(_)));

    // Activity unknown is propagated for the cleanup service to skip.
    let unknown_adapter = ClaudeAdapter::with_probe(ctx, Arc::new(FixedProbe(Activity::Unknown)));
    let listed = unknown_adapter.list().await.unwrap();
    assert!(listed
        .sessions
        .iter()
        .all(|s| s.activity == Activity::Unknown));
    assert!(listed
        .issues
        .iter()
        .any(|issue| issue.contains("activity is unknown")));
}

/// Exercises the real official Anthropic Agent SDK helper through a completely disposable
/// CLAUDE_CONFIG_DIR. No real Claude data is read or modified. Skipped if the helper isn't built.
#[tokio::test]
async fn claude_real_sdk_helper_with_disposable_profile_lists_and_deletes() {
    let manifest_dir = Path::new(env!("CARGO_MANIFEST_DIR"));
    let helper = manifest_dir.join("dist").join("cma-claude-sessions");
    if !helper.is_file() {
        eprintln!("skipping: dist/cma-claude-sessions is not built");
        return;
    }
    let temp = tempfile::tempdir().unwrap();
    let claude_home = temp.path().join("claude-home");
    let project_dir = claude_home
        .join("projects")
        .join("-tmp-cleanmyagent-disposable");
    std::fs::create_dir_all(&project_dir).unwrap();
    let session_id = "aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa";
    let transcript = project_dir.join(format!("{session_id}.jsonl"));
    std::fs::write(
        &transcript,
        concat!(
            r#"{"type":"user","sessionId":"aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa","cwd":"/tmp/cleanmyagent-disposable","timestamp":"2026-12-15T12:00:00.000Z","message":{"role":"user","content":"Build an invoice dashboard with filters"}}"#,
            "\n",
            r#"{"type":"assistant","sessionId":"aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa","cwd":"/tmp/cleanmyagent-disposable","timestamp":"2026-12-15T12:01:00.000Z","message":{"role":"assistant","content":[{"type":"text","text":"Done."}]}}"#,
            "\n"
        ),
    )
    .unwrap();
    let mut ctx = base_ctx(temp.path());
    ctx.claude_helper = Some(helper);
    ctx.claude_config_dir = claude_home.clone();
    let adapter = ClaudeAdapter::with_probe(ctx, Arc::new(FixedProbe(Activity::Idle)));
    let listed = adapter.list().await.unwrap();
    let session = listed
        .sessions
        .iter()
        .find(|session| session.id == session_id)
        .expect("disposable transcript should be listed by the official SDK");
    assert_eq!(session.summary, "Build an invoice dashboard with filters");
    assert_eq!(
        session.project.as_deref(),
        Some("/tmp/cleanmyagent-disposable")
    );
    assert!(session.size_bytes.unwrap() > 0);

    adapter.delete(session).await.unwrap();
    assert!(
        !transcript.exists(),
        "Agent SDK deleteSession should remove the disposable transcript"
    );
    let after = adapter.list().await.unwrap();
    assert!(!after.sessions.iter().any(|s| s.id == session_id));
}

/// Starts the real Codex app-server against a brand-new disposable CODEX_HOME (no chats).
#[tokio::test]
async fn codex_real_app_server_with_disposable_empty_profile_lists_cleanly() {
    let temp = tempfile::tempdir().unwrap();
    let mut ctx = base_ctx(temp.path());
    ctx.codex_home = temp.path().join("codex-empty-profile");
    std::fs::create_dir_all(&ctx.codex_home).unwrap();
    ctx.codex_profile = "empty-disposable".into();
    ctx.codex_profiles = vec![cleanmyagent::context::CodexProfile {
        label: "empty-disposable".into(),
        home: ctx.codex_home.clone(),
    }];
    let adapter = CodexAdapter::new(ctx);
    match adapter.list().await {
        Ok(listed) => {
            assert!(listed.available);
            assert!(
                listed.sessions.is_empty(),
                "a fresh disposable CODEX_HOME must have no threads"
            );
            assert!(listed.source.unwrap().contains("codex app-server"));
        }
        Err(AdapterError::Unavailable(message)) if message.contains("not found") => {
            eprintln!("skipping: codex binary not available on this machine");
        }
        Err(error) => panic!("disposable Codex app-server listing failed: {error}"),
    }
}

#[tokio::test]
async fn opencode_all_projects_lists_via_session_list_api_and_deletes_in_project_cwd() {
    let temp = tempfile::tempdir().unwrap();
    let log = temp.path().join("opencode-all.log");
    let project_a = temp.path().join("project-a");
    let project_b = temp.path().join("project-b");
    std::fs::create_dir_all(&project_a).unwrap();
    std::fs::create_dir_all(&project_b).unwrap();
    let project_a = std::fs::canonicalize(&project_a).unwrap();
    let project_b = std::fs::canonicalize(&project_b).unwrap();
    let script = write_script(
        &temp.path().join("opencode-all"),
        &format!(
            r#"#!/bin/sh
printf '%s|%s\n' "$PWD" "$*" >> '{log}'
case "$*" in
  "api session.list --param limit=100 --param order=desc")
    printf '%s\n' '{{"data":[{{"id":"ses_a","projectID":"pA","title":"Project A task","time":{{"created":1797000000000,"updated":1797400000000}},"location":{{"directory":"{a}"}}}}],"cursor":{{"previous":null,"next":"cur1"}}}}'
    ;;
  "api session.list --param limit=100 --param cursor=cur1")
    printf '%s\n' '{{"data":[{{"id":"ses_b","projectID":"pB","title":"Project B task","time":{{"created":1797000000000,"updated":1797410000000}},"location":{{"directory":"{b}"}}}}],"cursor":{{"previous":null,"next":"cur2"}}}}'
    ;;
  "api session.list --param limit=100 --param cursor=cur2")
    printf '%s\n' '{{"data":[],"cursor":{{"previous":null,"next":null}}}}'
    ;;
  "api session.active")
    printf '%s\n' '{{"data":{{}}}}'
    ;;
  "session delete ses_b")
    printf '%s\n' '{{"ok":true}}'
    ;;
  *)
    echo "unexpected args: $*" >&2
    exit 2
    ;;
esac
"#,
            log = shell_quote(&log),
            a = project_a.display(),
            b = project_b.display(),
        ),
    );
    let mut ctx = base_ctx(temp.path());
    ctx.opencode_bin = script.to_string_lossy().to_string();
    ctx.opencode_dir = project_a.clone();
    ctx.opencode_all_projects = true;
    let adapter = OpenCodeAdapter::new(ctx);
    let listed = adapter.list().await.unwrap();
    assert_eq!(listed.sessions.len(), 2);
    let session_a = listed.sessions.iter().find(|s| s.id == "ses_a").unwrap();
    let session_b = listed.sessions.iter().find(|s| s.id == "ses_b").unwrap();
    assert_eq!(
        session_a.project.as_deref(),
        Some(project_a.to_string_lossy().as_ref())
    );
    assert_eq!(
        session_b.project.as_deref(),
        Some(project_b.to_string_lossy().as_ref())
    );
    assert!(listed
        .message
        .as_deref()
        .unwrap()
        .contains("all OpenCode projects"));
    assert!(listed.issues.is_empty(), "issues: {:?}", listed.issues);

    adapter.delete(session_b).await.unwrap();
    let log_text = std::fs::read_to_string(&log).unwrap();
    let project_b_line = format!("{}|session delete ses_b", project_b.to_string_lossy());
    assert!(
        log_text.lines().any(|line| line == project_b_line),
        "delete should run in the session's project directory:\n{log_text}"
    );
    let project_a_line = format!(
        "{}|api session.list --param limit=100 --param order=desc",
        project_a.to_string_lossy()
    );
    assert!(log_text.lines().any(|line| line == project_a_line));
}
