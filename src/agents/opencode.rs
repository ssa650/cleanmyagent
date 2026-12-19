use super::{AdapterError, AdapterListResult, AgentAdapter, DeleteError};
use crate::context::AppContext;
use crate::model::{
    sanitize_single_line, Activity, AgentKind, DeleteSupport, DeletionScope, SessionRecord,
};
use crate::process::{run_command, CommandOptions, ProcError};
use async_trait::async_trait;
use serde_json::{json, Value};
use std::collections::HashSet;
use std::time::Duration;

pub struct OpenCodeAdapter {
    ctx: AppContext,
}

impl OpenCodeAdapter {
    pub fn new(ctx: AppContext) -> Self {
        Self { ctx }
    }

    fn options(&self, timeout_secs: u64) -> CommandOptions {
        CommandOptions::default()
            .with_cwd(self.ctx.opencode_dir.clone())
            .with_timeout(Duration::from_secs(timeout_secs))
    }

    fn command_args(&self, mut args: Vec<String>) -> Vec<String> {
        if let Some(server) = &self.ctx.opencode_server {
            args.push("--server".to_string());
            args.push(server.clone());
        }
        args
    }

    async fn cli_session_list_payload(&self) -> Result<Value, AdapterError> {
        let args = self.command_args(vec![
            "session".to_string(),
            "list".to_string(),
            "--format".to_string(),
            "json".to_string(),
        ]);
        let output = run_command(&self.ctx.opencode_bin, &args, &self.options(25))
            .await
            .map_err(|error| match error {
                ProcError::NotFound(_) => AdapterError::Unavailable(format!(
                    "OpenCode CLI `{}` was not found. Install OpenCode or set CLEANMYAGENT_OPENCODE_BIN.",
                    self.ctx.opencode_bin
                )),
                other => AdapterError::Unavailable(format!("could not run opencode: {other}")),
            })?;
        if !output.success {
            return Err(AdapterError::Failed(format!(
                "`{} session list --format json` failed in {}: {}",
                self.ctx.opencode_bin,
                self.ctx.opencode_dir.display(),
                output.one_line_error()
            )));
        }
        parse_json_payload(&output.stdout)
            .map_err(|error| AdapterError::Failed(format!("opencode session list: {error}")))
    }

    /// Lists sessions across all projects using the documented `session.list` endpoint on the
    /// selected OpenCode server, paginating through cursors and normalizing API Session.Info
    /// entries into the same shape as `session list --format json`.
    async fn all_projects_session_list_payload(&self) -> Result<(Value, bool), String> {
        const PAGE_LIMIT: usize = 100;
        const MAX_PAGES: usize = 200;
        let mut entries: Vec<Value> = Vec::new();
        let mut cursor: Option<String> = None;
        let mut seen_cursors: HashSet<String> = HashSet::new();
        for page in 0..MAX_PAGES {
            let mut args = vec![
                "api".to_string(),
                "session.list".to_string(),
                "--param".to_string(),
                format!("limit={PAGE_LIMIT}"),
            ];
            if let Some(cursor_value) = &cursor {
                // OpenCode rejects combining `order` with a continuation cursor.
                args.push("--param".to_string());
                args.push(format!("cursor={cursor_value}"));
            } else {
                args.push("--param".to_string());
                args.push("order=desc".to_string());
            }
            let args = self.command_args(args);
            let output = run_command(&self.ctx.opencode_bin, &args, &self.options(25))
                .await
                .map_err(|error| error.to_string())?;
            if !output.success {
                return Err(output.one_line_error());
            }
            let payload = parse_json_payload(&output.stdout)?;
            let data = payload
                .get("data")
                .and_then(Value::as_array)
                .cloned()
                .ok_or_else(|| {
                    "opencode api session.list response has no data array".to_string()
                })?;
            if data.is_empty() {
                return Ok((Value::Array(entries), true));
            }
            for entry in data {
                let time = entry.get("time");
                entries.push(json!({
                    "id": entry.get("id").cloned().unwrap_or(Value::Null),
                    "title": entry.get("title").cloned().unwrap_or(Value::Null),
                    "created": time.and_then(|value| value.get("created")).cloned().unwrap_or(Value::Null),
                    "updated": time.and_then(|value| value.get("updated")).cloned().unwrap_or(Value::Null),
                    "projectId": entry.get("projectID").cloned().unwrap_or(Value::Null),
                    "directory": entry
                        .get("location")
                        .and_then(|location| location.get("directory"))
                        .cloned()
                        .unwrap_or(Value::Null),
                }));
            }
            let next = payload
                .get("cursor")
                .and_then(|cursor| cursor.get("next"))
                .and_then(Value::as_str)
                .filter(|value| !value.is_empty())
                .map(str::to_string);
            let Some(next_cursor) = next else {
                return Ok((Value::Array(entries), true));
            };
            if page + 1 >= MAX_PAGES || !seen_cursors.insert(next_cursor.clone()) {
                return Ok((Value::Array(entries), false));
            }
            cursor = Some(next_cursor);
        }
        Ok((Value::Array(entries), false))
    }
}

pub(crate) fn parse_json_payload(stdout: &str) -> Result<Value, String> {
    let trimmed = stdout.trim();
    if trimmed.is_empty() {
        return Err("command returned no JSON output".to_string());
    }
    if let Ok(value) = serde_json::from_str::<Value>(trimmed) {
        return Ok(value);
    }
    // Tolerate stray log lines before the JSON document.
    for (index, ch) in trimmed.char_indices() {
        if ch == '[' || ch == '{' {
            if let Ok(value) = serde_json::from_str::<Value>(&trimmed[index..]) {
                return Ok(value);
            }
        }
    }
    Err(format!(
        "could not parse JSON output: {}",
        trimmed
            .lines()
            .next()
            .unwrap_or("")
            .chars()
            .take(160)
            .collect::<String>()
    ))
}

fn normalize_epoch_ms(value: Option<&Value>) -> Option<i64> {
    let raw = match value {
        Some(Value::Number(number)) => number
            .as_i64()
            .or_else(|| number.as_f64().map(|f| f as i64)),
        Some(Value::String(text)) => text.parse::<i64>().ok().or_else(|| {
            chrono::DateTime::parse_from_rfc3339(text)
                .ok()
                .map(|dt| dt.timestamp_millis())
        }),
        _ => None,
    }?;
    if raw > 0 && raw < 100_000_000_000 {
        Some(raw.saturating_mul(1000))
    } else {
        Some(raw)
    }
}

fn clean_text(value: Option<&Value>) -> String {
    value
        .and_then(Value::as_str)
        .map(sanitize_single_line)
        .unwrap_or_default()
}

fn session_entries(payload: &Value) -> Result<Vec<Value>, String> {
    if let Some(array) = payload.as_array() {
        return Ok(array.clone());
    }
    for key in ["data", "sessions"] {
        if let Some(array) = payload.get(key).and_then(Value::as_array) {
            return Ok(array.clone());
        }
    }
    Err("opencode session list did not return a JSON array".to_string())
}

fn running_session_ids(payload: &Value) -> Result<HashSet<String>, String> {
    let data = payload
        .get("data")
        .ok_or_else(|| "session.active response has no data field".to_string())?;
    let map = data
        .as_object()
        .ok_or_else(|| "session.active data is not an object".to_string())?;
    let mut running = HashSet::new();
    for (session_id, status) in map {
        let kind = status.get("type").and_then(Value::as_str).unwrap_or("");
        if kind == "running" {
            running.insert(session_id.clone());
        }
    }
    Ok(running)
}

pub(crate) fn parse_opencode_sessions(
    payload: &Value,
    profile: &str,
    active_ids: Option<&HashSet<String>>,
    active_error: Option<&str>,
) -> Result<Vec<SessionRecord>, String> {
    let entries = session_entries(payload)?;
    let mut sessions = Vec::new();
    for entry in entries {
        let Some(id) = entry
            .get("id")
            .and_then(Value::as_str)
            .filter(|id| !id.trim().is_empty())
        else {
            continue;
        };
        let title = clean_text(entry.get("title"));
        let directory = clean_text(entry.get("directory"));
        let project = if directory.is_empty() {
            None
        } else {
            Some(directory)
        };
        let summary = if title.is_empty() {
            "Untitled OpenCode session".to_string()
        } else {
            title
        };
        let (activity, activity_detail) = match active_ids {
            Some(ids) => {
                if ids.contains(id) {
                    (
                        Activity::Running,
                        Some("opencode api session.active reports running".to_string()),
                    )
                } else {
                    (
                        Activity::Idle,
                        Some("not reported as running by session.active".to_string()),
                    )
                }
            }
            None => (
                Activity::Unknown,
                Some(format!(
                    "could not query `opencode api session.active`{}",
                    active_error.map(|e| format!(": {e}")).unwrap_or_default()
                )),
            ),
        };
        sessions.push(SessionRecord {
            agent: AgentKind::OpenCode,
            id: id.to_string(),
            summary,
            preview: None,
            profile: profile.to_string(),
            project,
            created_at_ms: normalize_epoch_ms(entry.get("created")),
            updated_at_ms: normalize_epoch_ms(entry.get("updated")),
            size_bytes: None,
            archived: entry
                .get("archived")
                .and_then(Value::as_bool)
                .unwrap_or(false),
            activity,
            activity_detail,
            delete_support: DeleteSupport::Supported,
            deletion_scope: DeletionScope::LocalAgentData,
            removes_child_sessions: true,
            deletion_note: None,
            local_summary: None,
            summary_model: None,
        });
    }
    Ok(sessions)
}

fn looks_like_unsupported_delete(text: &str) -> bool {
    let lower = text.to_ascii_lowercase();
    (lower.contains("unknown") || lower.contains("unrecognized") || lower.contains("unsupported"))
        && (lower.contains("command") || lower.contains("subcommand") || lower.contains("argument"))
        || lower.contains("does not support")
        || lower.contains("not supported")
}

#[async_trait]
impl AgentAdapter for OpenCodeAdapter {
    fn agent(&self) -> AgentKind {
        AgentKind::OpenCode
    }

    async fn list(&self) -> Result<AdapterListResult, AdapterError> {
        let mut issues: Vec<String> = Vec::new();
        let payload = if self.ctx.opencode_all_projects {
            match self.all_projects_session_list_payload().await {
                Ok((payload, complete)) => {
                    if !complete {
                        issues.push(
                            "OpenCode all-project session listing hit the page cap or repeated a cursor; results may be truncated"
                                .to_string(),
                        );
                    }
                    payload
                }
                Err(error) => {
                    issues.push(format!(
                        "OpenCode all-project session listing via `opencode api session.list` failed; showing the selected project only: {error}"
                    ));
                    self.cli_session_list_payload().await?
                }
            }
        } else {
            self.cli_session_list_payload().await?
        };

        // Official activity endpoint: `opencode api session.active` talks to the same server.
        let active_args = self.command_args(vec!["api".to_string(), "session.active".to_string()]);
        let active_result =
            run_command(&self.ctx.opencode_bin, &active_args, &self.options(15)).await;
        let (active_ids, active_error): (Option<HashSet<String>>, Option<String>) =
            match active_result {
                Ok(active_output) if active_output.success => {
                    match parse_json_payload(&active_output.stdout)
                        .and_then(|payload| running_session_ids(&payload))
                    {
                        Ok(ids) => (Some(ids), None),
                        Err(error) => (None, Some(error)),
                    }
                }
                Ok(active_output) => (None, Some(active_output.one_line_error())),
                Err(error) => (None, Some(error.to_string())),
            };

        let sessions = parse_opencode_sessions(
            &payload,
            &self.ctx.opencode_profile,
            active_ids.as_ref(),
            active_error.as_deref(),
        )
        .map_err(AdapterError::Failed)?;
        let mut result = AdapterListResult::empty(Some(self.ctx.opencode_source()), None);
        result.sessions = sessions;
        result.message = Some(if self.ctx.opencode_all_projects {
            format!(
                "all OpenCode projects via opencode api session.list · activity via opencode api session.active{}",
                if active_ids.is_some() {
                    ""
                } else {
                    " (unavailable: sessions will be skipped)"
                }
            )
        } else {
            format!(
                "project {} · activity via opencode api session.active{}",
                self.ctx.opencode_dir.display(),
                if active_ids.is_some() {
                    ""
                } else {
                    " (unavailable: sessions will be skipped)"
                }
            )
        });
        result.issues.extend(issues);
        if let Some(error) = active_error {
            result.issues.push(format!(
                "OpenCode activity status unavailable, all OpenCode sessions will be skipped: {error}"
            ));
        }
        Ok(result)
    }

    async fn delete(&self, session: &SessionRecord) -> Result<(), DeleteError> {
        let args = self.command_args(vec![
            "session".to_string(),
            "delete".to_string(),
            session.id.clone(),
        ]);
        let mut options = self.options(25);
        if let Some(project) = session
            .project
            .as_deref()
            .filter(|project| std::path::Path::new(project).is_dir())
        {
            options.cwd = Some(std::path::PathBuf::from(project));
        }
        let output = run_command(&self.ctx.opencode_bin, &args, &options)
            .await
            .map_err(|error| match error {
                ProcError::NotFound(_) => DeleteError::Failed(format!(
                    "OpenCode CLI `{}` was not found while deleting {}",
                    self.ctx.opencode_bin, session.id
                )),
                other => {
                    DeleteError::Failed(format!("could not run opencode session delete: {other}"))
                }
            })?;
        if output.success {
            return Ok(());
        }
        let detail = output.one_line_error();
        if looks_like_unsupported_delete(&output.combined()) {
            return Err(DeleteError::Unsupported(format!(
                "this OpenCode version did not accept `session delete` ({detail})"
            )));
        }
        Err(DeleteError::Failed(format!(
            "`{} session delete {}` failed: {detail}",
            self.ctx.opencode_bin, session.id
        )))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn parses_opencode_list_and_activity() {
        let payload = json!([
            {"id": "ses_one", "title": "Build onboarding flow", "updated": 1797061000000i64, "created": 1797000000000i64, "projectId": "p", "directory": "/tmp/demo/app"},
            {"id": "ses_two", "title": "", "updated": 1797500000000i64, "created": 1797100000000i64, "projectId": "p", "directory": "/tmp/demo/billing"}
        ]);
        let active = json!({"data": {"ses_one": {"type": "running"}}});
        let ids = running_session_ids(&active).unwrap();
        let sessions = parse_opencode_sessions(&payload, "opencode", Some(&ids), None).unwrap();
        assert_eq!(sessions.len(), 2);
        assert_eq!(sessions[0].id, "ses_one");
        assert_eq!(sessions[0].summary, "Build onboarding flow");
        assert_eq!(sessions[0].project.as_deref(), Some("/tmp/demo/app"));
        assert_eq!(sessions[0].activity, Activity::Running);
        assert_eq!(sessions[1].activity, Activity::Idle);
        assert_eq!(sessions[1].summary, "Untitled OpenCode session");
        assert!(sessions[0].removes_child_sessions);
        assert_eq!(sessions[0].size_bytes, None);

        // If session.active fails, activity is unknown for every OpenCode session.
        let unknown =
            parse_opencode_sessions(&payload, "opencode", None, Some("server unreachable"))
                .unwrap();
        assert!(unknown
            .iter()
            .all(|session| session.activity == Activity::Unknown));
        assert!(unknown[0]
            .activity_detail
            .as_ref()
            .unwrap()
            .contains("server unreachable"));
    }

    #[test]
    fn recognizes_unsupported_delete_errors() {
        assert!(looks_like_unsupported_delete(
            "error: unknown command 'delete'"
        ));
        assert!(looks_like_unsupported_delete(
            "This OpenCode version does not support session delete"
        ));
        assert!(!looks_like_unsupported_delete("Error: request failed: 500"));
        assert!(!looks_like_unsupported_delete("session is busy"));
    }
}
