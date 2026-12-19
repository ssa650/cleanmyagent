use super::{
    canonical_dir, project_within_roots, validate_session_project, ReaderError, ReaderProfile,
};
use crate::agents::opencode::parse_json_payload;
use crate::model::AgentKind;
use crate::process::{run_command, CommandOptions, CommandOutput, ProcError};
use crate::redact::{redact_text, visible_text};
use crate::transcript::{
    MessageRole, TranscriptListing, TranscriptMessage, TranscriptRead, TranscriptSession,
};
use serde_json::Value;
use std::collections::HashSet;
use std::path::PathBuf;
use std::time::Duration;

const MESSAGE_PAGE_SIZE: usize = 100;
const MAX_MESSAGE_PAGES: usize = 200;
const MAX_SESSION_COUNT: usize = 10_000;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OpencodeVersion {
    pub raw: String,
    pub major: u64,
    pub minor: u64,
    pub patch: u64,
}

impl OpencodeVersion {
    pub fn is_v2(&self) -> bool {
        self.major >= 2
    }
}

pub fn parse_version(text: &str) -> Option<OpencodeVersion> {
    let raw = text.trim().lines().next()?.trim().to_string();
    if raw.is_empty() {
        return None;
    }
    let token = raw
        .split_whitespace()
        .find(|part| part.chars().any(|c| c.is_ascii_digit()))
        .unwrap_or(raw.as_str());
    let token = token.trim_start_matches(|ch: char| !ch.is_ascii_digit());
    let mut parts = token.split('.');
    let major = parts
        .next()?
        .chars()
        .take_while(|c| c.is_ascii_digit())
        .collect::<String>();
    let minor = parts
        .next()
        .unwrap_or("0")
        .chars()
        .take_while(|c| c.is_ascii_digit())
        .collect::<String>();
    let patch = parts
        .next()
        .unwrap_or("0")
        .chars()
        .take_while(|c| c.is_ascii_digit())
        .collect::<String>();
    if major.is_empty() || minor.is_empty() {
        return None;
    }
    Some(OpencodeVersion {
        raw,
        major: major.parse().ok()?,
        minor: minor.parse().unwrap_or(0),
        patch: patch.parse().unwrap_or(0),
    })
}

pub(crate) fn options(profile: &ReaderProfile, timeout_secs: u64) -> CommandOptions {
    CommandOptions::default()
        .with_cwd(profile.location.clone())
        .with_timeout(Duration::from_secs(timeout_secs))
}

pub(crate) async fn run_cli(
    profile: &ReaderProfile,
    args: &[String],
    timeout_secs: u64,
) -> Result<CommandOutput, ReaderError> {
    run_command(&profile.opencode_bin, args, &options(profile, timeout_secs))
        .await
        .map_err(|error| match error {
            ProcError::NotFound(_) => ReaderError::Unavailable(format!(
            "OpenCode CLI `{}` was not found. Install OpenCode or set CLEANMYAGENT_OPENCODE_BIN.",
            profile.opencode_bin
        )),
            other => ReaderError::Unavailable(format!("could not run opencode: {other}")),
        })
}

fn with_server(profile: &ReaderProfile, args: &mut Vec<String>) {
    if let Some(server) = &profile.opencode_server {
        args.push("--server".to_string());
        args.push(server.clone());
    }
}

pub async fn detect_version(profile: &ReaderProfile) -> Result<OpencodeVersion, ReaderError> {
    let output = run_cli(profile, &["--version".to_string()], 15).await?;
    if !output.success {
        return Err(ReaderError::Unavailable(format!(
            "could not detect OpenCode version (`{} --version` failed: {})",
            profile.opencode_bin,
            output.one_line_error()
        )));
    }
    parse_version(&output.stdout)
        .or_else(|| parse_version(&output.combined()))
        .ok_or_else(|| {
            ReaderError::Unavailable(format!(
                "could not parse OpenCode version output: {}",
                output.one_line_error()
            ))
        })
}

/// Detects whether `opencode <command...> --help` advertises a flag. Used to avoid passing
/// options unavailable in the installed version.
pub async fn help_supports(profile: &ReaderProfile, command: &[&str], flag: &str) -> bool {
    let mut args: Vec<String> = command.iter().map(|part| part.to_string()).collect();
    args.push("--help".to_string());
    match run_cli(profile, &args, 10).await {
        Ok(output) => output.combined().contains(flag),
        Err(_) => false,
    }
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

fn session_from_entry(
    entry: &Value,
    profile: &str,
    roots: &[PathBuf],
    canonical_profile_location: &std::path::Path,
) -> Option<TranscriptSession> {
    let id = entry
        .get("id")
        .and_then(Value::as_str)
        .filter(|id| !id.trim().is_empty())?
        .to_string();
    let directory = entry
        .get("directory")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty())?;
    // Canonical project check resolves symlinks and `..`; sessions outside allowed roots or
    // outside this OpenCode profile's selected project directory are never returned.
    let canonical_directory = project_within_roots(directory, roots)?;
    if canonical_directory != canonical_profile_location {
        return None;
    }
    let raw_title = entry
        .get("title")
        .and_then(Value::as_str)
        .map(crate::model::sanitize_single_line)
        .filter(|value| !value.is_empty())
        .unwrap_or_else(|| "Untitled OpenCode session".to_string());
    Some(TranscriptSession {
        agent: AgentKind::OpenCode,
        profile: profile.to_string(),
        id,
        title: redact_text(&raw_title),
        project: Some(directory.to_string()),
        created_at_ms: normalize_epoch_ms(entry.get("created")),
        updated_at_ms: normalize_epoch_ms(entry.get("updated")),
        size_bytes: None,
        archived: entry
            .get("archived")
            .and_then(Value::as_bool)
            .unwrap_or(false),
    })
}

pub async fn list_sessions(
    profile: &ReaderProfile,
    roots: &[PathBuf],
) -> Result<TranscriptListing, ReaderError> {
    let canonical_location = canonical_dir(&profile.location)?;
    if project_within_roots(&canonical_location.to_string_lossy(), roots).is_none() {
        return Err(ReaderError::OutOfScope(format!(
            "OpenCode profile {} project {} is outside the configured roots",
            profile.id,
            canonical_location.display()
        )));
    }
    let version = detect_version(profile).await?;
    if !version.is_v2() {
        return Err(ReaderError::Unsupported(format!(
            "OpenCode {} is not V2; this reader supports the V2 session list/import/export format and refuses to fabricate support for older formats (use the portable handoff)",
            version.raw
        )));
    }
    let supports_max_count = help_supports(profile, &["session", "list"], "--max-count").await;
    let mut args = vec![
        "session".to_string(),
        "list".to_string(),
        "--format".to_string(),
        "json".to_string(),
    ];
    if supports_max_count {
        args.push("--max-count".to_string());
        args.push(MAX_SESSION_COUNT.to_string());
    }
    with_server(profile, &mut args);
    let output = run_cli(profile, &args, 25).await?;
    if !output.success {
        return Err(ReaderError::Failed(format!(
            "`{} session list --format json` failed in {}: {}",
            profile.opencode_bin,
            profile.location.display(),
            output.one_line_error()
        )));
    }
    let payload = parse_json_payload(&output.stdout)
        .map_err(|error| ReaderError::Failed(format!("opencode session list: {error}")))?;
    let entries = session_entries(&payload).map_err(ReaderError::Failed)?;
    let mut warnings = Vec::new();
    let mut complete = true;
    if supports_max_count && entries.len() >= MAX_SESSION_COUNT {
        complete = false;
        warnings.push(format!(
            "opencode session list reached --max-count {MAX_SESSION_COUNT}; listing is truncated"
        ));
    } else if !supports_max_count && entries.len() >= 100 {
        complete = false;
        warnings.push(
            "opencode session list used the installed version's default limit (100 sessions); listing may be truncated"
                .to_string(),
        );
    }
    let mut sessions = Vec::new();
    let mut seen = HashSet::new();
    for entry in &entries {
        if let Some(session) = session_from_entry(entry, &profile.id, roots, &canonical_location) {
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
        source_version: Some(version.raw),
    })
}

fn extract_message(entry: &Value, raw_index: usize, messages: &mut Vec<TranscriptMessage>) -> bool {
    // Returns true when the entry is an OpenCode compaction marker.
    let kind = entry.get("type").and_then(Value::as_str).unwrap_or("");
    if kind == "compaction" {
        return true;
    }
    let (role, raw_text) = match kind {
        "user" => (
            MessageRole::User,
            entry
                .get("text")
                .and_then(Value::as_str)
                .map(str::to_string),
        ),
        "assistant" => {
            let mut pieces = Vec::new();
            if let Some(content) = entry.get("content") {
                match content {
                    Value::String(text) => pieces.push(text.clone()),
                    Value::Array(blocks) => {
                        for block in blocks {
                            if block.get("type").and_then(Value::as_str) == Some("text") {
                                if let Some(text) = block.get("text").and_then(Value::as_str) {
                                    pieces.push(text.to_string());
                                }
                            }
                            // reasoning and tool blocks are excluded.
                        }
                    }
                    _ => {}
                }
            }
            let joined = if pieces.is_empty() {
                None
            } else {
                Some(pieces.join("\n"))
            };
            (MessageRole::Assistant, joined)
        }
        // synthetic/system/shell/skill/idle/switches are not visible user/assistant text.
        _ => return false,
    };
    let Some(raw) = raw_text else {
        return false;
    };
    let Some(clean) = visible_text(&raw) else {
        return false;
    };
    let message_id = entry
        .get("id")
        .and_then(Value::as_str)
        .filter(|id| !id.is_empty())
        .map(str::to_string)
        .unwrap_or_else(|| format!("offset:{raw_index}"));
    let timestamp_ms = entry
        .get("time")
        .and_then(|time| time.get("created"))
        .and_then(|value| normalize_epoch_ms(Some(value)));
    messages.push(TranscriptMessage {
        ordinal: messages.len(),
        role,
        message_id,
        turn_id: None,
        timestamp_ms,
        text: clean,
    });
    false
}

async fn read_messages_via_api(
    profile: &ReaderProfile,
    session_id: &str,
) -> Result<(Vec<Value>, bool), ReaderError> {
    let mut raw_messages = Vec::new();
    let mut cursor: Option<String> = None;
    let mut seen_cursors: HashSet<String> = HashSet::new();
    for page_index in 0..MAX_MESSAGE_PAGES {
        let mut args = vec![
            "api".to_string(),
            "session.message.list".to_string(),
            "--param".to_string(),
            format!("sessionID={session_id}"),
            "--param".to_string(),
            format!("limit={MESSAGE_PAGE_SIZE}"),
        ];
        if let Some(cursor_value) = &cursor {
            args.push("--param".to_string());
            args.push(format!("cursor={cursor_value}"));
        } else {
            // `order` may only be supplied on the first page; OpenCode rejects combining it
            // with a continuation cursor.
            args.push("--param".to_string());
            args.push("order=asc".to_string());
        }
        with_server(profile, &mut args);
        let output = run_cli(profile, &args, 30).await?;
        if !output.success {
            let combined = output.combined().to_ascii_lowercase();
            if combined.contains("unknown operation")
                || combined.contains("method not found")
                || combined.contains("not implemented")
                || combined.contains("404")
                || (combined.contains("unrecognized") && combined.contains("operation"))
            {
                return Err(ReaderError::Unsupported(format!(
                    "selected OpenCode server does not implement documented session.message.list: {}",
                    output.one_line_error()
                )));
            }
            return Err(ReaderError::Failed(format!(
                "OpenCode session.message.list failed for {session_id}: {}",
                output.one_line_error()
            )));
        }
        let payload = parse_json_payload(&output.stdout).map_err(|error| {
            ReaderError::Failed(format!(
                "OpenCode session.message.list returned invalid JSON for {session_id}: {error}"
            ))
        })?;
        let data = payload
            .get("data")
            .and_then(Value::as_array)
            .ok_or_else(|| {
                ReaderError::Failed(format!(
                    "OpenCode session.message.list response for {session_id} has no data array"
                ))
            })?
            .clone();
        if data.is_empty() {
            return Ok((raw_messages, false));
        }
        raw_messages.extend(data);
        let next = payload
            .get("cursor")
            .and_then(|cursor| cursor.get("next"))
            .and_then(Value::as_str)
            .filter(|value| !value.is_empty())
            .map(str::to_string);
        let Some(next_cursor) = next else {
            return Ok((raw_messages, false));
        };
        if page_index + 1 >= MAX_MESSAGE_PAGES || !seen_cursors.insert(next_cursor.clone()) {
            break;
        }
        cursor = Some(next_cursor);
    }
    // We stopped at the page cap or saw a repeated cursor while the server still offered a
    // continuation cursor; the transcript is truncated.
    Ok((raw_messages, true))
}

pub(crate) fn normalize_raw_messages(raw_messages: &[Value]) -> (Vec<TranscriptMessage>, bool) {
    let mut messages = Vec::new();
    let mut compacted = false;
    for (index, entry) in raw_messages.iter().enumerate() {
        if extract_message(entry, index, &mut messages) {
            compacted = true;
        }
    }
    (messages, compacted)
}

pub async fn read_session(
    profile: &ReaderProfile,
    roots: &[PathBuf],
    session_id: &str,
) -> Result<TranscriptRead, ReaderError> {
    let listing = list_sessions(profile, roots).await?;
    let session = listing
        .sessions
        .into_iter()
        .find(|session| session.id == session_id)
        .ok_or_else(|| {
            ReaderError::NotFound(format!(
                "OpenCode session {session_id} was not found in profile {} under the configured roots",
                profile.id
            ))
        })?;
    validate_session_project(&session, roots)?;
    let mut warnings = listing.warnings;
    let mut protocol_notes = Vec::new();
    // The installed OpenCode 2.6.4 `session export --sanitize` replaces message text and
    // directories with opaque placeholders, which cannot serve recall/transfer. The documented
    // paginated `session.message.list` endpoint on the selected server is the supported read path.
    let (raw_messages, truncated) = read_messages_via_api(profile, session_id).await?;
    protocol_notes.push(
        "read via documented OpenCode V2 session.message.list endpoint (order=asc, cursor pagination)"
            .to_string(),
    );
    if truncated {
        warnings.push(format!(
            "OpenCode session.message.list for {session_id} hit the page cap; transcript is truncated"
        ));
    }
    let (messages, compacted) = normalize_raw_messages(&raw_messages);
    if compacted {
        warnings.push(
            "OpenCode history contains a compaction message; earlier turns may be missing or summarized"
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
        protocol_notes,
    }
    .finalize())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_opencode_versions() {
        let v = parse_version("opencode v2.6.4\n").unwrap();
        assert_eq!((v.major, v.minor, v.patch), (2, 6, 4));
        assert!(v.is_v2());
        let v1 = parse_version("1.12.3").unwrap();
        assert!(!v1.is_v2());
        let v = parse_version("opencode version 2.7.0-beta").unwrap();
        assert_eq!((v.major, v.minor, v.patch), (2, 7, 0));
        assert!(parse_version("not a version").is_none());
    }
}
