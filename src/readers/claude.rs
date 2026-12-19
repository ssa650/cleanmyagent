use super::{
    canonical_dir, project_within_roots, validate_session_project, ReaderError, ReaderProfile,
};
use crate::agents::opencode::parse_json_payload;
use crate::model::AgentKind;
use crate::process::{run_command, CommandOptions, ProcError};
use crate::redact::{redact_text, visible_text};
use crate::transcript::{
    MessageRole, TranscriptListing, TranscriptMessage, TranscriptRead, TranscriptSession,
};
use serde::Deserialize;
use serde_json::Value;
use std::collections::HashSet;
use std::path::PathBuf;
use std::time::Duration;

#[derive(Debug, Deserialize)]
struct Envelope {
    ok: bool,
    #[serde(default)]
    sessions: Vec<Value>,
    #[serde(default)]
    messages: Vec<Value>,
    #[serde(default)]
    info: Option<Value>,
    #[serde(default)]
    complete: Option<bool>,
    #[serde(default)]
    truncated: Option<bool>,
    #[serde(default)]
    pages: Option<u64>,
    #[serde(default)]
    code: Option<String>,
    #[serde(default)]
    error: Option<String>,
}

fn helper_path(profile: &ReaderProfile) -> Result<PathBuf, ReaderError> {
    profile.claude_helper.clone().ok_or_else(|| {
        ReaderError::Unavailable(
            "Claude Agent SDK helper `cma-claude-sessions` was not found. Run ./scripts/build.sh (or `bun run build:claude` inside sidecar/) or set CLEANMYAGENT_CLAUDE_HELPER."
                .to_string(),
        )
    })
}

fn helper_options(profile: &ReaderProfile, timeout_secs: u64) -> CommandOptions {
    CommandOptions::default()
        .with_env(
            "CLAUDE_CONFIG_DIR",
            profile.location.to_string_lossy().to_string(),
        )
        .with_timeout(Duration::from_secs(timeout_secs))
}

fn parse_envelope(output: &crate::process::CommandOutput) -> Result<Envelope, String> {
    let payload = parse_json_payload(&output.stdout).map_err(|_| output.one_line_error())?;
    serde_json::from_value(payload).map_err(|error| format!("invalid helper response: {error}"))
}

fn map_helper_error(envelope: &Envelope, operation: &str) -> ReaderError {
    let message = envelope
        .error
        .clone()
        .unwrap_or_else(|| "unknown helper error".to_string());
    match envelope.code.as_deref() {
        Some("UNSUPPORTED") => ReaderError::Unsupported(format!(
            "Claude Agent SDK does not support {operation}: {message}"
        )),
        Some("NOT_FOUND") => ReaderError::NotFound(message),
        Some("BAD_ARGS") => ReaderError::Failed(format!(
            "Claude Agent SDK helper rejected arguments for {operation}: {message}"
        )),
        _ => ReaderError::Failed(format!("Claude Agent SDK {operation} failed: {message}")),
    }
}

fn session_from_info(info: &Value, profile: &str) -> Option<TranscriptSession> {
    let id = info
        .get("sessionId")
        .and_then(Value::as_str)
        .filter(|id| !id.trim().is_empty())?
        .to_string();
    let clean = |key: &str| {
        info.get(key)
            .and_then(Value::as_str)
            .map(crate::model::sanitize_single_line)
            .filter(|value| !value.is_empty())
    };
    let raw_title = clean("customTitle")
        .or_else(|| clean("summary"))
        .or_else(|| clean("firstPrompt"))
        .unwrap_or_else(|| "Untitled Claude Code session".to_string());
    let title = redact_text(&raw_title);
    let title = if title.chars().count() > 220 {
        format!("{}…", title.chars().take(219).collect::<String>())
    } else {
        title
    };
    let project = info
        .get("cwd")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_string);
    let timestamp = |key: &str| {
        info.get(key)
            .and_then(Value::as_i64)
            .or_else(|| info.get(key).and_then(Value::as_f64).map(|f| f as i64))
    };
    Some(TranscriptSession {
        agent: AgentKind::ClaudeCode,
        profile: profile.to_string(),
        id,
        title,
        project,
        created_at_ms: timestamp("createdAt"),
        updated_at_ms: timestamp("lastModified"),
        size_bytes: info.get("fileSize").and_then(Value::as_u64),
        archived: info
            .get("archived")
            .and_then(Value::as_bool)
            .unwrap_or(false),
    })
}

pub async fn list_sessions(
    profile: &ReaderProfile,
    roots: &[PathBuf],
) -> Result<TranscriptListing, ReaderError> {
    let helper = helper_path(profile)?;
    let mut sessions: Vec<TranscriptSession> = Vec::new();
    let mut seen = HashSet::new();
    let mut warnings = Vec::new();
    let mut complete = true;
    let include_worktrees = if profile.include_worktrees {
        "true"
    } else {
        "false"
    };
    for root in roots {
        let canonical_root = canonical_dir(root)?;
        let args = vec![
            "list".to_string(),
            "--dir".to_string(),
            canonical_root.to_string_lossy().to_string(),
            "--include-worktrees".to_string(),
            include_worktrees.to_string(),
        ];
        let output = run_command(
            &helper.to_string_lossy(),
            &args,
            &helper_options(profile, 30),
        )
        .await
        .map_err(|error| match error {
            ProcError::NotFound(_) => ReaderError::Unavailable(format!(
                "Claude Agent SDK helper `{}` is not executable",
                helper.display()
            )),
            other => {
                ReaderError::Unavailable(format!("could not run Claude Agent SDK helper: {other}"))
            }
        })?;
        let envelope = match parse_envelope(&output) {
            Ok(envelope) => envelope,
            Err(error) => {
                return Err(ReaderError::Failed(format!(
                    "Claude Agent SDK listSessions failed (CLAUDE_CONFIG_DIR={}): {error}",
                    profile.location.display()
                )))
            }
        };
        if !envelope.ok {
            return Err(map_helper_error(&envelope, "listSessions"));
        }
        if envelope.complete == Some(false) || envelope.truncated == Some(true) {
            complete = false;
            warnings.push(format!(
                "Claude Agent SDK listSessions was truncated while listing {} (pages={})",
                canonical_root.display(),
                envelope.pages.unwrap_or(0)
            ));
        }
        for info in &envelope.sessions {
            let Some(session) = session_from_info(info, &profile.id) else {
                warnings.push(
                    "Claude Agent SDK listSessions returned an entry without a sessionId"
                        .to_string(),
                );
                continue;
            };
            let Some(project) = session.project.as_deref() else {
                continue;
            };
            let Some(canonical_project) = project_within_roots(project, roots) else {
                continue;
            };
            // SDK worktree listing should be explicit, but verify the returned session actually
            // belongs to the requested root unless the caller opted into worktrees.
            if !profile.include_worktrees && canonical_project != canonical_root {
                continue;
            }
            if seen.insert(session.id.clone()) {
                sessions.push(session);
            }
        }
    }
    sessions.sort_by(|a, b| {
        b.updated_at_ms
            .cmp(&a.updated_at_ms)
            .then_with(|| a.id.cmp(&b.id))
    });
    Ok(TranscriptListing {
        sessions,
        complete,
        warnings,
        source_version: Some("Anthropic Agent SDK listSessions/getSessionMessages".to_string()),
    })
}

fn value_timestamp_ms(value: &Value) -> Option<i64> {
    if let Some(number) = value.as_i64() {
        if number > 0 && number < 100_000_000_000 {
            return Some(number.saturating_mul(1000));
        }
        return Some(number);
    }
    if let Some(number) = value.as_f64() {
        let number = number as i64;
        if number > 0 && number < 100_000_000_000 {
            return Some(number.saturating_mul(1000));
        }
        return Some(number);
    }
    if let Some(text) = value.as_str() {
        if let Ok(dt) = chrono::DateTime::parse_from_rfc3339(text) {
            return Some(dt.timestamp_millis());
        }
        if let Ok(number) = text.parse::<i64>() {
            if number > 0 && number < 100_000_000_000 {
                return Some(number.saturating_mul(1000));
            }
            return Some(number);
        }
    }
    None
}

fn content_text(content: &Value) -> String {
    match content {
        Value::String(text) => text.clone(),
        Value::Array(blocks) => {
            let mut pieces = Vec::new();
            for block in blocks {
                match block {
                    Value::String(text) => pieces.push(text.clone()),
                    Value::Object(_) => {
                        if block.get("type").and_then(Value::as_str) == Some("text") {
                            if let Some(text) = block.get("text").and_then(Value::as_str) {
                                pieces.push(text.to_string());
                            }
                        }
                    }
                    _ => {}
                }
            }
            pieces.join("\n")
        }
        _ => String::new(),
    }
}

fn flag(value: Option<&Value>) -> bool {
    value.and_then(Value::as_bool).unwrap_or(false)
}

pub async fn read_session(
    profile: &ReaderProfile,
    roots: &[PathBuf],
    session_id: &str,
) -> Result<TranscriptRead, ReaderError> {
    let helper = helper_path(profile)?;
    let listing = list_sessions(profile, roots).await?;
    let session = listing
        .sessions
        .into_iter()
        .find(|session| session.id == session_id)
        .ok_or_else(|| {
            ReaderError::NotFound(format!(
                "Claude Code session {session_id} was not found in profile {} under the configured roots",
                profile.id
            ))
        })?;
    let project_canonical = validate_session_project(&session, roots)?;
    let args = vec![
        "read".to_string(),
        "--id".to_string(),
        session_id.to_string(),
        "--dir".to_string(),
        project_canonical.to_string_lossy().to_string(),
    ];
    let output = run_command(
        &helper.to_string_lossy(),
        &args,
        &helper_options(profile, 40),
    )
    .await
    .map_err(|error| match error {
        ProcError::NotFound(_) => ReaderError::Unavailable(format!(
            "Claude Agent SDK helper `{}` is not executable",
            helper.display()
        )),
        other => {
            ReaderError::Unavailable(format!("could not run Claude Agent SDK helper: {other}"))
        }
    })?;
    let envelope = match parse_envelope(&output) {
        Ok(envelope) => envelope,
        Err(error) => {
            return Err(ReaderError::Failed(format!(
                "Claude Agent SDK getSessionMessages({session_id}) failed: {error}"
            )))
        }
    };
    if !envelope.ok {
        return Err(map_helper_error(&envelope, "getSessionMessages"));
    }
    if let Some(info) = &envelope.info {
        let reported_cwd = info
            .get("cwd")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|value| !value.is_empty());
        if let Some(cwd) = reported_cwd {
            let canonical = project_within_roots(cwd, roots).ok_or_else(|| {
                ReaderError::OutOfScope(format!(
                    "Claude session {session_id} reports project {cwd}, which is outside the configured roots or does not resolve to a directory"
                ))
            })?;
            if canonical != project_canonical {
                return Err(ReaderError::OutOfScope(format!(
                    "Claude session {session_id} project {} does not match the scoped source project {}",
                    canonical.display(),
                    project_canonical.display()
                )));
            }
        }
    }
    let mut warnings = listing.warnings;
    let mut truncated = envelope.complete == Some(false) || envelope.truncated == Some(true);
    if truncated {
        warnings.push(format!(
            "Claude Agent SDK getSessionMessages for {session_id} was truncated at the page cap (pages={})",
            envelope.pages.unwrap_or(0)
        ));
    }
    let mut messages = Vec::new();
    let mut compacted = false;

    for (raw_index, entry) in envelope.messages.iter().enumerate() {
        let kind = entry.get("type").and_then(Value::as_str).unwrap_or("");
        let message = entry.get("message").unwrap_or(entry);
        let is_compact_summary = flag(entry.get("isCompactSummary"))
            || flag(entry.get("is_compact_summary"))
            || flag(message.get("isCompactSummary"))
            || flag(message.get("is_compact_summary"));
        let is_meta = flag(entry.get("is_meta"))
            || flag(entry.get("isMeta"))
            || flag(message.get("is_meta"))
            || flag(message.get("isMeta"));
        if kind == "system" {
            // includeSystemMessages exposes compact boundaries / informational notices. The SDK
            // shape drops the subtype, so any system marker is treated conservatively as a
            // possible compaction/segmentation boundary.
            compacted = true;
            continue;
        }
        if is_compact_summary {
            compacted = true;
            continue;
        }
        if is_meta {
            continue;
        }
        if entry
            .get("parent_tool_use_id")
            .and_then(Value::as_str)
            .is_some_and(|value| !value.is_empty())
        {
            // Subagent/tool-scoped chain entries are not main visible user/assistant text.
            continue;
        }
        let (role, content) = match kind {
            "user" => (MessageRole::User, message.get("content")),
            "assistant" => (MessageRole::Assistant, message.get("content")),
            _ => continue,
        };
        let Some(content) = content else { continue };
        let raw = content_text(content);
        let Some(text) = visible_text(&raw) else {
            continue;
        };
        let message_id = entry
            .get("uuid")
            .and_then(Value::as_str)
            .or_else(|| entry.get("id").and_then(Value::as_str))
            .filter(|value| !value.is_empty())
            .map(str::to_string)
            .unwrap_or_else(|| format!("offset:{raw_index}"));
        let timestamp_ms = entry
            .get("timestamp")
            .and_then(value_timestamp_ms)
            .or_else(|| {
                entry
                    .get("time")
                    .and_then(|time| time.get("created"))
                    .and_then(value_timestamp_ms)
            })
            .or_else(|| message.get("timestamp").and_then(value_timestamp_ms));
        messages.push(TranscriptMessage {
            ordinal: messages.len(),
            role,
            message_id,
            turn_id: None,
            timestamp_ms,
            text,
        });
    }
    if compacted {
        warnings.push(
            "Claude Code history contains a compaction/system boundary; earlier turns may be missing or summarized"
                .to_string(),
        );
    }
    if envelope.complete.is_none() {
        // Older helper without pagination metadata: do not claim completeness.
        truncated = true;
        warnings.push(
            "Claude Agent SDK helper did not report pagination completeness; treating read as incomplete"
                .to_string(),
        );
    }
    Ok(TranscriptRead {
        session,
        messages,
        complete: false,
        compacted,
        truncated,
        partial: false,
        unsupported: false,
        warnings,
        source_version: listing.source_version,
        protocol_notes: vec![format!(
            "getSessionMessages(dir={}, includeSystemMessages=true, pages={})",
            project_canonical.display(),
            envelope.pages.unwrap_or(0)
        )],
    }
    .finalize())
}
