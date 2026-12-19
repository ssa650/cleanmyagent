use super::{AdapterError, AdapterListResult, AgentAdapter, DeleteError};
use crate::agents::opencode::parse_json_payload;
use crate::context::AppContext;
use crate::model::{
    sanitize_single_line, Activity, AgentKind, DeleteSupport, DeletionScope, SessionRecord,
};
use crate::process::{run_command, CommandOptions, ProcError};
use async_trait::async_trait;
use serde::Deserialize;
use serde_json::Value;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

#[derive(Clone, Debug)]
pub struct ClaudeProbe {
    pub activity: Activity,
    pub detail: Option<String>,
}

#[async_trait]
pub trait ClaudeActivityProbe: Send + Sync {
    async fn probe(&self) -> ClaudeProbe;
}

/// Conservative activity check for Claude Code.
///
/// The Agent SDK's `listSessions()` does not expose a per-session running flag.
/// If any Claude Code process is running we cannot safely map it to a session id,
/// so every Claude session is treated as activity-unknown and skipped. If no
/// Claude Code process is running, no local session can be mid-turn.
pub struct PsClaudeProbe;

pub fn is_claude_process(command_line: &str, pid: u32, self_pid: u32) -> bool {
    if pid == self_pid {
        return false;
    }
    let trimmed = command_line.trim();
    if trimmed.is_empty() {
        return false;
    }
    let lower = trimmed.to_ascii_lowercase();
    if lower.contains("cma-claude-sessions") || lower.contains("cleanmyagent") {
        return false;
    }
    let mut parts = trimmed.split_whitespace();
    let Some(first) = parts.next() else {
        return false;
    };
    let base = std::path::Path::new(first)
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or(first);
    if base == "claude" || (base.starts_with("claude-") && !base.starts_with("claude-codex")) {
        return true;
    }
    lower.contains("@anthropic-ai/claude-code")
        || lower.contains("/claude-code/cli.js")
        || lower.contains("/claude-code/bin/claude")
}

#[async_trait]
impl ClaudeActivityProbe for PsClaudeProbe {
    async fn probe(&self) -> ClaudeProbe {
        // Explicit test/smoke hook for disposable profiles.
        if let Ok(override_value) = std::env::var("CLEANMYAGENT_CLAUDE_ACTIVITY") {
            match override_value.trim().to_ascii_lowercase().as_str() {
                "idle" | "safe" => {
                    return ClaudeProbe {
                        activity: Activity::Idle,
                        detail: Some("test activity override: no Claude Code process".to_string()),
                    }
                }
                "unknown" | "running" => {
                    return ClaudeProbe {
                        activity: Activity::Unknown,
                        detail: Some(
                            "test activity override: Claude Code process may be running"
                                .to_string(),
                        ),
                    }
                }
                _ => {}
            }
        }
        let options = CommandOptions::default().with_timeout(Duration::from_secs(6));
        let args = vec!["-axo".to_string(), "pid=,args=".to_string()];
        let output = match run_command("ps", &args, &options).await {
            Ok(output) if output.success => output,
            Ok(output) => {
                return ClaudeProbe {
                    activity: Activity::Unknown,
                    detail: Some(format!(
                        "could not inspect running processes with ps: {}",
                        output.one_line_error()
                    )),
                }
            }
            Err(error) => {
                return ClaudeProbe {
                    activity: Activity::Unknown,
                    detail: Some(format!(
                        "could not inspect running processes with ps: {error}"
                    )),
                }
            }
        };
        let self_pid = std::process::id();
        for line in output.stdout.lines() {
            let trimmed = line.trim();
            if trimmed.is_empty() {
                continue;
            }
            let mut split = trimmed.splitn(2, char::is_whitespace);
            let pid = split
                .next()
                .and_then(|value| value.parse::<u32>().ok())
                .unwrap_or(0);
            let command_line = split.next().unwrap_or("");
            if is_claude_process(command_line, pid, self_pid) {
                return ClaudeProbe {
                    activity: Activity::Unknown,
                    detail: Some(
                        "a Claude Code process is running; its active session cannot be identified safely".to_string(),
                    ),
                };
            }
        }
        ClaudeProbe {
            activity: Activity::Idle,
            detail: Some("no Claude Code process is running".to_string()),
        }
    }
}

pub struct ClaudeAdapter {
    ctx: AppContext,
    probe: Arc<dyn ClaudeActivityProbe>,
}

impl ClaudeAdapter {
    pub fn new(ctx: AppContext) -> Self {
        Self {
            ctx,
            probe: Arc::new(PsClaudeProbe),
        }
    }

    pub fn with_probe(ctx: AppContext, probe: Arc<dyn ClaudeActivityProbe>) -> Self {
        Self { ctx, probe }
    }

    fn helper(&self) -> Result<PathBuf, String> {
        self.ctx.claude_helper.clone().ok_or_else(|| {
            "Claude Agent SDK helper `cma-claude-sessions` was not found. Run ./scripts/build.sh (or `bun run build:claude` inside sidecar/) or set CLEANMYAGENT_CLAUDE_HELPER.".to_string()
        })
    }

    fn options(&self, timeout_secs: u64) -> CommandOptions {
        CommandOptions::default()
            .with_env(
                "CLAUDE_CONFIG_DIR",
                self.ctx.claude_config_dir.to_string_lossy().to_string(),
            )
            .with_timeout(Duration::from_secs(timeout_secs))
    }
}

#[derive(Debug, Deserialize)]
struct SidecarEnvelope {
    ok: bool,
    #[serde(default)]
    sessions: Vec<Value>,
    #[serde(default, rename = "deleteSupported")]
    delete_supported: Option<bool>,
    #[serde(default)]
    code: Option<String>,
    #[serde(default)]
    error: Option<String>,
}

fn sidecar_envelope(output: &crate::process::CommandOutput) -> Result<SidecarEnvelope, String> {
    let payload = parse_json_payload(&output.stdout).map_err(|_| output.one_line_error())?;
    serde_json::from_value(payload).map_err(|error| format!("invalid helper response: {error}"))
}

pub(crate) fn parse_claude_sessions(
    payload: &Value,
    profile: &str,
    probe: &ClaudeProbe,
) -> Result<(Vec<SessionRecord>, bool), String> {
    let sessions = payload
        .get("sessions")
        .and_then(Value::as_array)
        .ok_or_else(|| {
            "Claude Agent SDK listSessions response has no sessions array".to_string()
        })?;
    let delete_supported = payload
        .get("deleteSupported")
        .and_then(Value::as_bool)
        .unwrap_or(true);
    let mut records = Vec::new();
    for info in sessions {
        let Some(id) = info
            .get("sessionId")
            .and_then(Value::as_str)
            .filter(|id| !id.trim().is_empty())
        else {
            continue;
        };
        let clean = |key: &str| {
            info.get(key)
                .and_then(Value::as_str)
                .map(sanitize_single_line)
                .filter(|value| !value.is_empty())
        };
        let custom_title = clean("customTitle");
        let sdk_summary = clean("summary");
        let first_prompt = clean("firstPrompt");
        let summary = custom_title
            .or_else(|| sdk_summary.clone())
            .or_else(|| first_prompt.clone())
            .unwrap_or_else(|| "Untitled Claude Code session".to_string());
        let project = clean("cwd");
        let size_bytes = info.get("fileSize").and_then(Value::as_u64);
        let last_modified = info
            .get("lastModified")
            .and_then(Value::as_i64)
            .or_else(|| {
                info.get("lastModified")
                    .and_then(Value::as_f64)
                    .map(|f| f as i64)
            });
        let created_at = info.get("createdAt").and_then(Value::as_i64).or_else(|| {
            info.get("createdAt")
                .and_then(Value::as_f64)
                .map(|f| f as i64)
        });
        let archived = info
            .get("archived")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let delete_support = if delete_supported {
            DeleteSupport::Supported
        } else {
            DeleteSupport::unsupported(
                "this @anthropic-ai/claude-agent-sdk version does not export deleteSession()",
            )
        };
        records.push(SessionRecord {
            agent: AgentKind::ClaudeCode,
            id: id.to_string(),
            summary: if summary.chars().count() > 220 {
                format!("{}…", summary.chars().take(219).collect::<String>())
            } else {
                summary
            },
            preview: first_prompt,
            profile: profile.to_string(),
            project,
            created_at_ms: created_at,
            updated_at_ms: last_modified,
            size_bytes,
            archived,
            activity: probe.activity,
            activity_detail: probe.detail.clone(),
            delete_support,
            deletion_scope: DeletionScope::LocalTranscript,
            removes_child_sessions: false,
            deletion_note: Some(
                "Local transcript deletion only on this computer — not cloud deletion. Removes the local transcript and subagent transcripts owned by this session; nothing is deleted from Anthropic's cloud.".to_string(),
            ),
            local_summary: None,
            summary_model: None,
        });
    }
    Ok((records, delete_supported))
}

#[async_trait]
impl AgentAdapter for ClaudeAdapter {
    fn agent(&self) -> AgentKind {
        AgentKind::ClaudeCode
    }

    async fn list(&self) -> Result<AdapterListResult, AdapterError> {
        let helper = self.helper().map_err(AdapterError::Unavailable)?;
        let args = vec!["list".to_string()];
        let output = run_command(&helper.to_string_lossy(), &args, &self.options(25))
            .await
            .map_err(|error| match error {
                ProcError::NotFound(_) => AdapterError::Unavailable(format!(
                    "Claude Agent SDK helper `{}` is not executable",
                    helper.display()
                )),
                other => AdapterError::Unavailable(format!(
                    "could not run Claude Agent SDK helper: {other}"
                )),
            })?;
        let envelope = match sidecar_envelope(&output) {
            Ok(envelope) => envelope,
            Err(error) => {
                return Err(AdapterError::Failed(format!(
                    "Claude Agent SDK listSessions failed (CLAUDE_CONFIG_DIR={}): {error}",
                    self.ctx.claude_config_dir.display()
                )))
            }
        };
        if !envelope.ok {
            let message = envelope
                .error
                .unwrap_or_else(|| "unknown helper error".to_string());
            let prefix = match envelope.code.as_deref() {
                Some("UNSUPPORTED") => "Claude Agent SDK does not support listSessions",
                _ => "Claude Agent SDK listSessions failed",
            };
            return Err(AdapterError::Failed(format!("{prefix}: {message}")));
        }
        let probe = self.probe.probe().await;
        let payload = serde_json::json!({
            "sessions": envelope.sessions,
            "deleteSupported": envelope.delete_supported.unwrap_or(true)
        });
        let (mut sessions, delete_supported) =
            parse_claude_sessions(&payload, &self.ctx.claude_profile, &probe)
                .map_err(AdapterError::Failed)?;
        sessions.sort_by(|a, b| {
            b.updated_at_ms
                .cmp(&a.updated_at_ms)
                .then_with(|| a.id.cmp(&b.id))
        });
        let mut result = AdapterListResult::empty(Some(self.ctx.claude_source()), None);
        result.sessions = sessions;
        result.message = Some(format!(
            "CLAUDE_CONFIG_DIR={} · profile {} · local transcript deletion only (not cloud deletion)",
            self.ctx.claude_config_dir.display(),
            self.ctx.claude_profile
        ));
        if !delete_supported {
            result.issues.push(
                "This Claude Agent SDK version does not export deleteSession(); Claude sessions will be skipped as deletion-unsupported."
                    .to_string(),
            );
        }
        if probe.activity == Activity::Unknown {
            if let Some(detail) = &probe.detail {
                result.issues.push(format!(
                    "Claude Code activity is unknown, so all Claude sessions will be skipped: {detail}"
                ));
            }
        }
        Ok(result)
    }

    async fn delete(&self, session: &SessionRecord) -> Result<(), DeleteError> {
        let helper = self.helper().map_err(DeleteError::Failed)?;
        let mut args = vec!["delete".to_string(), "--id".to_string(), session.id.clone()];
        if let Some(project) = session
            .project
            .as_ref()
            .filter(|project| !project.trim().is_empty())
        {
            args.push("--dir".to_string());
            args.push(project.clone());
        }
        let output = run_command(&helper.to_string_lossy(), &args, &self.options(25))
            .await
            .map_err(|error| match error {
                ProcError::NotFound(_) => DeleteError::Failed(format!(
                    "Claude Agent SDK helper `{}` is not executable",
                    helper.display()
                )),
                other => {
                    DeleteError::Failed(format!("could not run Claude Agent SDK helper: {other}"))
                }
            })?;
        let envelope = match sidecar_envelope(&output) {
            Ok(envelope) => envelope,
            Err(error) => {
                return Err(DeleteError::Failed(format!(
                    "Claude Agent SDK deleteSession({}) failed: {error}",
                    session.id
                )))
            }
        };
        if envelope.ok {
            return Ok(());
        }
        let message = envelope
            .error
            .unwrap_or_else(|| "unknown helper error".to_string());
        match envelope.code.as_deref() {
            Some("UNSUPPORTED") => Err(DeleteError::Unsupported(message)),
            Some("NOT_FOUND") => Err(DeleteError::Failed(format!(
                "deleteSession({}) could not find the session transcript: {message}",
                session.id
            ))),
            _ => Err(DeleteError::Failed(format!(
                "Claude Agent SDK deleteSession({}) failed: {message}",
                session.id
            ))),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::sync::atomic::{AtomicBool, Ordering};

    struct FixedProbe(Activity);
    #[async_trait]
    impl ClaudeActivityProbe for FixedProbe {
        async fn probe(&self) -> ClaudeProbe {
            ClaudeProbe {
                activity: self.0,
                detail: Some("mock probe".into()),
            }
        }
    }

    #[test]
    fn parses_sdk_session_info_and_labels_local_transcript_scope() {
        let payload = json!({
            "ok": true,
            "deleteSupported": true,
            "sessions": [
                {"sessionId": "aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa", "summary": "Build an invoice dashboard", "firstPrompt": "Build an invoice dashboard with filters", "cwd": "/tmp/demo/app", "lastModified": 1797336300000i64, "fileSize": 54437703u64},
                {"sessionId": "bbbbbbbb-bbbb-4bbb-8bbb-bbbbbbbbbbbb", "customTitle": "Dark mode", "archived": true, "cwd": "/tmp/demo/site"}
            ]
        });
        let probe = ClaudeProbe {
            activity: Activity::Idle,
            detail: Some("mock".into()),
        };
        let (sessions, delete_supported) =
            parse_claude_sessions(&payload, "default", &probe).unwrap();
        assert!(delete_supported);
        assert_eq!(sessions.len(), 2);
        assert_eq!(sessions[0].id, "aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa");
        assert_eq!(sessions[0].summary, "Build an invoice dashboard");
        assert_eq!(sessions[0].size_bytes, Some(54_437_703));
        assert_eq!(sessions[0].project.as_deref(), Some("/tmp/demo/app"));
        assert_eq!(sessions[0].deletion_scope, DeletionScope::LocalTranscript);
        assert!(sessions[0]
            .deletion_note
            .as_ref()
            .unwrap()
            .contains("not cloud deletion"));
        assert!(!sessions[0].removes_child_sessions);
        assert_eq!(sessions[1].summary, "Dark mode");
        assert!(sessions[1].archived);

        let unsupported = json!({
            "ok": true, "deleteSupported": false,
            "sessions": [{"sessionId": "cccccccc-cccc-4ccc-8ccc-cccccccccccc", "summary": "Old SDK"}]
        });
        let (sessions, supported) = parse_claude_sessions(&unsupported, "default", &probe).unwrap();
        assert!(!supported);
        assert!(!sessions[0].delete_support.is_supported());
        assert!(sessions[0]
            .deletion_block_reason()
            .unwrap()
            .contains("not supported"));
    }

    #[test]
    fn detects_claude_processes_without_matching_helpers() {
        assert!(is_claude_process("/opt/homebrew/bin/claude", 123, 1));
        assert!(is_claude_process(
            "node /opt/homebrew/lib/node_modules/@anthropic-ai/claude-code/cli.js",
            123,
            1
        ));
        assert!(!is_claude_process(
            "node /tmp/cma-claude-sessions list",
            123,
            1
        ));
        assert!(!is_claude_process(
            "/Users/me/CleanMyAgent/target/debug/cma",
            123,
            1
        ));
        assert!(!is_claude_process("/opt/homebrew/bin/claude", 1, 1));
        assert!(!is_claude_process("cargo test claude_adapter", 123, 1));
    }

    fn write_script(dir: &std::path::Path, name: &str, body: &str) -> PathBuf {
        use std::os::unix::fs::PermissionsExt;
        let path = dir.join(name);
        std::fs::write(&path, body).unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
        path
    }

    fn mock_ctx(helper: PathBuf, config_dir: PathBuf) -> AppContext {
        AppContext {
            codex_home: config_dir.clone(),
            codex_profiles: vec![crate::context::CodexProfile {
                label: "default".into(),
                home: config_dir.clone(),
            }],
            codex_bin: "codex".into(),
            opencode_bin: "opencode".into(),
            opencode_dir: config_dir.clone(),
            opencode_server: None,
            opencode_all_projects: false,
            claude_config_dir: config_dir,
            claude_helper: Some(helper),
            claude_bin: "claude".into(),
            codex_profile: "default".into(),
            claude_profile: "default".into(),
            opencode_profile: "opencode".into(),
        }
    }

    #[tokio::test]
    async fn fake_helper_lists_deletes_and_reports_unsupported_versions() {
        let temp = tempfile::tempdir().unwrap();
        let log = temp.path().join("calls.log");
        let helper = write_script(
            temp.path(),
            "fake-helper.sh",
            &format!(
                r#"#!/bin/sh
printf '%s\n' "$*" >> "{}"
if [ "$1" = "list" ]; then
  printf '%s\n' '{{"ok":true,"deleteSupported":true,"sessions":[{{"sessionId":"aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa","summary":"Disposable session","cwd":"/tmp/disposable","lastModified":1797336300000,"fileSize":431}}]}}'
  exit 0
fi
if [ "$1" = "delete" ]; then
  if [ "$2" = "--id" ] && [ "$4" = "--dir" ]; then printf '%s\n' '{{"ok":true}}'; exit 0; fi
  printf '%s\n' '{{"ok":false,"code":"BAD_ARGS","error":"missing id or dir"}}'; exit 1
fi
exit 2
"#,
                log.display()
            ),
        );
        let adapter = ClaudeAdapter::with_probe(
            mock_ctx(helper.clone(), temp.path().join("claude-home")),
            Arc::new(FixedProbe(Activity::Idle)),
        );
        let listed = adapter.list().await.unwrap();
        assert_eq!(listed.sessions.len(), 1);
        let session = listed.sessions[0].clone();
        assert_eq!(session.id, "aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa");
        assert_eq!(session.project.as_deref(), Some("/tmp/disposable"));
        assert_eq!(session.size_bytes, Some(431));
        assert_eq!(session.activity, Activity::Idle);
        assert!(session.deletion_scope == DeletionScope::LocalTranscript);
        assert!(listed
            .source
            .unwrap()
            .contains("Anthropic Agent SDK listSessions/deleteSession"));

        adapter.delete(&session).await.unwrap();
        let calls = std::fs::read_to_string(&log).unwrap();
        assert!(calls.contains("list"));
        assert!(calls
            .contains("delete --id aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa --dir /tmp/disposable"));

        // Activity unknown must be visible to the cleanup service through the record.
        let unknown_adapter = ClaudeAdapter::with_probe(
            mock_ctx(helper, temp.path().join("claude-home")),
            Arc::new(FixedProbe(Activity::Unknown)),
        );
        let listed = unknown_adapter.list().await.unwrap();
        assert_eq!(listed.sessions[0].activity, Activity::Unknown);
        assert!(listed
            .issues
            .iter()
            .any(|issue| issue.contains("activity is unknown")));

        // A helper reporting an unsupported SDK version maps to a clear error.
        let unsupported_helper = write_script(
            temp.path(),
            "unsupported-helper.sh",
            "#!/bin/sh\nprintf '%s\n' '{\"ok\":false,\"code\":\"UNSUPPORTED\",\"error\":\"does not export listSessions()\"}'\nexit 1\n",
        );
        let unsupported = ClaudeAdapter::with_probe(
            mock_ctx(unsupported_helper, temp.path().join("claude-home")),
            Arc::new(FixedProbe(Activity::Idle)),
        );
        let error = unsupported.list().await.unwrap_err().to_string();
        assert!(error.contains("does not support listSessions"));
        let _ = AtomicBool::new(false).load(Ordering::Relaxed);
    }
}
