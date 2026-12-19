use chrono::{DateTime, Local, TimeZone, Utc};
use serde::{Deserialize, Serialize};
use std::fmt;
use std::str::FromStr;
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use unicode_width::{UnicodeWidthChar, UnicodeWidthStr};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize, PartialOrd, Ord)]
pub enum AgentKind {
    #[serde(rename = "codex")]
    Codex,
    #[serde(rename = "opencode")]
    OpenCode,
    #[serde(rename = "claude-code")]
    ClaudeCode,
}

impl AgentKind {
    pub const ALL: [AgentKind; 3] = [AgentKind::Codex, AgentKind::OpenCode, AgentKind::ClaudeCode];

    pub fn slug(self) -> &'static str {
        match self {
            AgentKind::Codex => "codex",
            AgentKind::OpenCode => "opencode",
            AgentKind::ClaudeCode => "claude",
        }
    }

    pub fn canonical_slug(self) -> &'static str {
        match self {
            AgentKind::Codex => "codex",
            AgentKind::OpenCode => "opencode",
            AgentKind::ClaudeCode => "claude-code",
        }
    }

    pub fn display_name(self) -> &'static str {
        match self {
            AgentKind::Codex => "Codex",
            AgentKind::OpenCode => "OpenCode",
            AgentKind::ClaudeCode => "Claude Code",
        }
    }

    pub fn tag(self) -> &'static str {
        match self {
            AgentKind::Codex => " CODEX  ",
            AgentKind::OpenCode => "OPENCODE",
            AgentKind::ClaudeCode => " CLAUDE ",
        }
    }

    pub fn from_cli(value: &str) -> Option<AgentKind> {
        match value.trim().to_ascii_lowercase().as_str() {
            "codex" | "openai-codex" => Some(AgentKind::Codex),
            "opencode" | "open-code" => Some(AgentKind::OpenCode),
            "claude" | "claude-code" | "claudecode" | "claude_code" => Some(AgentKind::ClaudeCode),
            _ => None,
        }
    }
}

impl fmt::Display for AgentKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.slug())
    }
}

impl FromStr for AgentKind {
    type Err = String;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        AgentKind::from_cli(s).ok_or_else(|| format!("unknown agent: {s}"))
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct SessionKey {
    pub agent: AgentKind,
    pub id: String,
}

impl SessionKey {
    pub fn new(agent: AgentKind, id: impl Into<String>) -> Self {
        Self {
            agent,
            id: id.into(),
        }
    }

    pub fn parse(input: &str) -> Result<Self, String> {
        let (agent, id) = input.split_once(':').ok_or_else(|| {
            format!("invalid session selector '{input}': expected <agent>:<session-id>")
        })?;
        let agent = AgentKind::from_cli(agent).ok_or_else(|| format!("unknown agent: {agent}"))?;
        let id = id.trim();
        if id.is_empty() {
            return Err(format!(
                "invalid session selector '{input}': missing session id"
            ));
        }
        Ok(Self {
            agent,
            id: id.to_string(),
        })
    }
}

impl fmt::Display for SessionKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}:{}", self.agent.slug(), self.id)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Activity {
    Idle,
    Running,
    Unknown,
}

impl Activity {
    pub fn label(self) -> &'static str {
        match self {
            Activity::Idle => "idle",
            Activity::Running => "running",
            Activity::Unknown => "activity unknown",
        }
    }

    pub fn is_safe_to_delete(self) -> bool {
        matches!(self, Activity::Idle)
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum DeleteSupport {
    Supported,
    Unsupported { reason: String },
}

impl DeleteSupport {
    pub fn unsupported(reason: impl Into<String>) -> Self {
        DeleteSupport::Unsupported {
            reason: reason.into(),
        }
    }

    pub fn is_supported(&self) -> bool {
        matches!(self, DeleteSupport::Supported)
    }

    pub fn reason(&self) -> Option<&str> {
        match self {
            DeleteSupport::Supported => None,
            DeleteSupport::Unsupported { reason } => Some(reason),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DeletionScope {
    /// Local agent-managed conversation records (Codex / OpenCode).
    LocalAgentData,
    /// Claude Code transcript files on this computer only. Never cloud data.
    LocalTranscript,
}

impl DeletionScope {
    pub fn label(self) -> &'static str {
        match self {
            DeletionScope::LocalAgentData => "local agent data",
            DeletionScope::LocalTranscript => "local transcript deletion only (not cloud deletion)",
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct SessionRecord {
    pub agent: AgentKind,
    pub id: String,
    pub summary: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub preview: Option<String>,
    pub profile: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub created_at_ms: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub updated_at_ms: Option<i64>,
    /// Size in bytes when the official listing exposes it (Claude SDK fileSize,
    /// Codex metadata for the reported path). Never estimated from raw databases.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub size_bytes: Option<u64>,
    pub archived: bool,
    pub activity: Activity,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub activity_detail: Option<String>,
    pub delete_support: DeleteSupport,
    pub deletion_scope: DeletionScope,
    /// Deletion through the official Codex/OpenCode interfaces also removes child sessions.
    pub removes_child_sessions: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub deletion_note: Option<String>,
    /// Local summary, kept when an AI synopsis is displayed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub local_summary: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub summary_model: Option<String>,
}

impl SessionRecord {
    pub fn key(&self) -> SessionKey {
        SessionKey::new(self.agent, self.id.clone())
    }

    pub fn display_summary(&self) -> &str {
        if self.summary.trim().is_empty() {
            "Untitled session"
        } else {
            &self.summary
        }
    }

    pub fn is_ai_summary(&self) -> bool {
        self.summary_model.is_some() && self.local_summary.is_some()
    }

    pub fn apply_ai_summary(&mut self, text: String, model: String) {
        if self.local_summary.is_none() {
            self.local_summary = Some(self.summary.clone());
        }
        self.summary = text;
        self.summary_model = Some(model);
    }

    pub fn restore_local_summary(&mut self) {
        if let Some(local) = self.local_summary.take() {
            self.summary = local;
        }
        self.summary_model = None;
    }

    /// Stable fingerprint used to invalidate cached AI summaries.
    pub fn fingerprint(&self) -> String {
        let base = format!(
            "{}|{}|{}|{}",
            self.agent.slug(),
            self.id,
            self.updated_at_ms.unwrap_or(0),
            self.local_summary.as_deref().unwrap_or(&self.summary)
        );
        fnv1a_64(base.as_bytes())
    }

    pub fn full_profile_project(&self) -> String {
        match &self.project {
            Some(project) if !project.trim().is_empty() => {
                format!("{} · {}", self.profile, project)
            }
            _ => format!("{} · (no project reported)", self.profile),
        }
    }

    pub fn age_label(&self, now_ms: i64) -> String {
        format_age(self.updated_at_ms, now_ms)
    }

    pub fn size_label(&self) -> String {
        format_size(self.size_bytes)
    }

    pub fn status_label(&self) -> String {
        let mut parts = vec![self.activity.label().to_string()];
        if self.archived {
            parts.push("archived".to_string());
        }
        if let Some(reason) = self.delete_support.reason() {
            parts.push(format!("deletion unsupported: {reason}"));
        }
        parts.join(" · ")
    }

    pub fn deletion_block_reason(&self) -> Option<String> {
        if let DeleteSupport::Unsupported { reason } = &self.delete_support {
            return Some(format!(
                "deletion is not supported by this version: {reason}"
            ));
        }
        match self.activity {
            Activity::Idle => None,
            Activity::Running => Some("session is currently running".to_string()),
            Activity::Unknown => Some(format!(
                "activity status cannot be safely determined{}",
                self.activity_detail
                    .as_deref()
                    .map(|detail| format!(" ({detail})"))
                    .unwrap_or_default()
            )),
        }
    }

    pub fn deletion_warning(&self) -> Option<String> {
        let mut parts: Vec<String> = Vec::new();
        if self.removes_child_sessions {
            parts.push("Deleting this session also removes its child sessions.".to_string());
        }
        if let Some(note) = &self.deletion_note {
            parts.push(note.clone());
        }
        if parts.is_empty() {
            None
        } else {
            Some(parts.join(" "))
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct AdapterSummary {
    pub agent: AgentKind,
    pub available: bool,
    pub session_count: usize,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct AdapterIssue {
    pub agent: AgentKind,
    pub message: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct PreviewReport {
    pub generated_at_ms: i64,
    pub sessions: Vec<SessionRecord>,
    pub adapters: Vec<AdapterSummary>,
    pub issues: Vec<AdapterIssue>,
}

impl PreviewReport {
    pub fn empty(now_ms: i64) -> Self {
        Self {
            generated_at_ms: now_ms,
            sessions: Vec::new(),
            adapters: Vec::new(),
            issues: Vec::new(),
        }
    }

    pub fn filter_agent(&mut self, agent: Option<AgentKind>) {
        if let Some(agent) = agent {
            self.sessions.retain(|session| session.agent == agent);
            self.adapters.retain(|summary| summary.agent == agent);
            self.issues.retain(|issue| issue.agent == agent);
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum CleanupStatus {
    VerifiedDeleted,
    Skipped { reason: String },
    Failed { reason: String },
}

impl CleanupStatus {
    pub fn label(&self) -> &'static str {
        match self {
            CleanupStatus::VerifiedDeleted => "verified deleted",
            CleanupStatus::Skipped { .. } => "skipped",
            CleanupStatus::Failed { .. } => "failed",
        }
    }

    pub fn detail(&self) -> Option<&str> {
        match self {
            CleanupStatus::VerifiedDeleted => None,
            CleanupStatus::Skipped { reason } | CleanupStatus::Failed { reason } => Some(reason),
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct CleanupItem {
    pub key: SessionKey,
    pub agent: AgentKind,
    pub summary: String,
    pub profile: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project: Option<String>,
    pub status: CleanupStatus,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct CleanupReport {
    pub generated_at_ms: i64,
    pub items: Vec<CleanupItem>,
    pub verified: usize,
    pub skipped: usize,
    pub failed: usize,
}

impl CleanupReport {
    pub fn new(items: Vec<CleanupItem>, generated_at_ms: i64) -> Self {
        let verified = items
            .iter()
            .filter(|item| matches!(item.status, CleanupStatus::VerifiedDeleted))
            .count();
        let skipped = items
            .iter()
            .filter(|item| matches!(item.status, CleanupStatus::Skipped { .. }))
            .count();
        let failed = items
            .iter()
            .filter(|item| matches!(item.status, CleanupStatus::Failed { .. }))
            .count();
        Self {
            generated_at_ms,
            items,
            verified,
            skipped,
            failed,
        }
    }

    pub fn all_verified(&self) -> bool {
        self.failed == 0 && self.skipped == 0
    }
}

pub fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

pub fn format_age(updated_at_ms: Option<i64>, now_ms: i64) -> String {
    let Some(updated) = updated_at_ms else {
        return "age unknown".to_string();
    };
    let diff = (now_ms - updated).max(0) as u64 / 1000;
    if diff < 60 {
        "just now".to_string()
    } else if diff < 3600 {
        format!("{}m ago", diff / 60)
    } else if diff < 86_400 {
        format!("{}h ago", diff / 3600)
    } else if diff < 86_400 * 30 {
        format!("{}d ago", diff / 86_400)
    } else if diff < 86_400 * 365 {
        format!("{}mo ago", diff / (86_400 * 30))
    } else {
        format!("{}y ago", diff / (86_400 * 365))
    }
}

pub fn format_size(size_bytes: Option<u64>) -> String {
    let Some(bytes) = size_bytes else {
        return "size n/a".to_string();
    };
    const UNITS: [&str; 6] = ["B", "KB", "MB", "GB", "TB", "PB"];
    let mut value = bytes as f64;
    let mut unit = 0usize;
    while value >= 1024.0 && unit < UNITS.len() - 1 {
        value /= 1024.0;
        unit += 1;
    }
    if unit == 0 {
        return format!("{} B", bytes);
    }
    let digits = if value >= 100.0 {
        0
    } else if value >= 10.0 {
        1
    } else {
        2
    };
    let mut text = format!("{value:.digits$}");
    if text.contains('.') {
        while text.ends_with('0') {
            text.pop();
        }
        if text.ends_with('.') {
            text.pop();
        }
    }
    format!("{text} {}", UNITS[unit])
}

pub fn format_timestamp(ms: Option<i64>) -> String {
    let Some(ms) = ms else {
        return "unknown".to_string();
    };
    match Utc.timestamp_millis_opt(ms).single() {
        Some(utc) => {
            let local: DateTime<Local> = utc.with_timezone(&Local);
            local.format("%Y-%m-%d %H:%M").to_string()
        }
        None => "unknown".to_string(),
    }
}

pub fn format_seconds_timestamp(seconds: Option<i64>) -> String {
    format_timestamp(seconds.map(|s| s.saturating_mul(1000)))
}

pub fn format_timestamp_seconds_short(seconds: i64) -> String {
    format_timestamp(Some(seconds.saturating_mul(1000)))
}

pub fn display_width(text: &str) -> usize {
    UnicodeWidthStr::width(text)
}

pub fn sanitize_single_line(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

pub fn truncate_display(text: &str, max_width: usize) -> String {
    if max_width == 0 {
        return String::new();
    }
    if display_width(text) <= max_width {
        return text.to_string();
    }
    if max_width == 1 {
        return "…".to_string();
    }
    let budget = max_width - 1;
    let mut result = String::new();
    let mut width = 0;
    for ch in text.chars() {
        let w = UnicodeWidthChar::width(ch).unwrap_or(0);
        if width + w > budget {
            break;
        }
        result.push(ch);
        width += w;
    }
    result.push('…');
    result
}

pub fn pad_display(text: &str, width: usize, align_right: bool) -> String {
    let clipped = truncate_display(text, width);
    let gap = width.saturating_sub(display_width(&clipped));
    if align_right {
        format!("{}{}", " ".repeat(gap), clipped)
    } else {
        format!("{}{}", clipped, " ".repeat(gap))
    }
}

pub fn wrap_text(text: &str, width: usize, max_lines: usize) -> Vec<String> {
    if width == 0 || max_lines == 0 {
        return Vec::new();
    }
    let mut lines = Vec::new();
    for paragraph in text.lines() {
        let words: Vec<&str> = paragraph.split_whitespace().collect();
        if words.is_empty() {
            continue;
        }
        let mut current = String::new();
        for word in words {
            let word_width = display_width(word);
            if display_width(&current) + word_width + usize::from(!current.is_empty()) <= width {
                if !current.is_empty() {
                    current.push(' ');
                }
                current.push_str(word);
            } else {
                if !current.is_empty() {
                    lines.push(std::mem::take(&mut current));
                    if lines.len() >= max_lines {
                        return lines;
                    }
                }
                if word_width <= width {
                    current.push_str(word);
                } else {
                    let mut chunk = String::new();
                    let mut chunk_width = 0;
                    for ch in word.chars() {
                        let w = UnicodeWidthChar::width(ch).unwrap_or(0);
                        if chunk_width + w > width && !chunk.is_empty() {
                            lines.push(std::mem::take(&mut chunk));
                            if lines.len() >= max_lines {
                                return lines;
                            }
                            chunk_width = 0;
                        }
                        chunk.push(ch);
                        chunk_width += w;
                    }
                    current = chunk;
                }
            }
        }
        if !current.is_empty() {
            lines.push(current);
            if lines.len() >= max_lines {
                return lines;
            }
        }
    }
    lines
}

/// FNV-1a 64-bit, rendered in hex. Used only for cache keys.
pub fn fnv1a_64(bytes: &[u8]) -> String {
    let mut hash: u64 = 0xcbf29ce484222325;
    for byte in bytes {
        hash ^= *byte as u64;
        hash = hash.wrapping_mul(0x100000001b3);
    }
    format!("{hash:016x}")
}

pub fn duration_since_ms(timestamp_ms: i64) -> Duration {
    let now = now_ms();
    Duration::from_millis((now - timestamp_ms).max(0) as u64)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats_sizes_and_ages() {
        assert_eq!(format_size(None), "size n/a");
        assert_eq!(format_size(Some(0)), "0 B");
        assert_eq!(format_size(Some(1536)), "1.5 KB");
        assert_eq!(format_size(Some(1_701_462_520)), "1.58 GB");
        let now = 1_800_000_000_000i64;
        assert_eq!(format_age(Some(now - 5_000), now), "just now");
        assert_eq!(format_age(Some(now - 300_000), now), "5m ago");
        assert_eq!(format_age(Some(now - 7_200_000), now), "2h ago");
        assert_eq!(format_age(Some(now - 3 * 86_400_000), now), "3d ago");
        assert_eq!(format_age(None, now), "age unknown");
    }

    #[test]
    fn serializes_agent_names_in_cli_form() {
        assert_eq!(
            serde_json::to_string(&AgentKind::Codex).unwrap(),
            "\"codex\""
        );
        assert_eq!(
            serde_json::to_string(&AgentKind::OpenCode).unwrap(),
            "\"opencode\""
        );
        assert_eq!(
            serde_json::to_string(&AgentKind::ClaudeCode).unwrap(),
            "\"claude-code\""
        );
        let key = SessionKey::new(AgentKind::OpenCode, "ses_abc");
        let value = serde_json::to_value(&key).unwrap();
        assert_eq!(value["agent"], "opencode");
        assert_eq!(value["id"], "ses_abc");
    }

    #[test]
    fn parses_session_keys() {
        let key = SessionKey::parse("claude:550e8400-e29b-41d4-a716-446655440000").unwrap();
        assert_eq!(key.agent, AgentKind::ClaudeCode);
        assert_eq!(
            key.to_string(),
            "claude:550e8400-e29b-41d4-a716-446655440000"
        );
        assert!(SessionKey::parse("no-colon").is_err());
        assert!(SessionKey::parse("codex:").is_err());
    }

    #[test]
    fn truncation_respects_display_width() {
        assert_eq!(truncate_display("hello world", 8), "hello w…");
        assert_eq!(display_width("你好"), 4);
        assert_eq!(
            wrap_text("one two three four", 8, 5),
            vec!["one two", "three", "four"]
        );
    }

    #[test]
    fn reports_deletion_blockers() {
        let mut session = SessionRecord {
            agent: AgentKind::Codex,
            id: "t1".into(),
            summary: "Test".into(),
            preview: None,
            profile: "default".into(),
            project: Some("/tmp/p".into()),
            created_at_ms: None,
            updated_at_ms: None,
            size_bytes: None,
            archived: false,
            activity: Activity::Running,
            activity_detail: Some("active".into()),
            delete_support: DeleteSupport::Supported,
            deletion_scope: DeletionScope::LocalAgentData,
            removes_child_sessions: true,
            deletion_note: None,
            local_summary: None,
            summary_model: None,
        };
        assert!(session.deletion_block_reason().unwrap().contains("running"));
        session.activity = Activity::Unknown;
        assert!(session
            .deletion_block_reason()
            .unwrap()
            .contains("cannot be safely determined"));
        session.activity = Activity::Idle;
        assert!(session.deletion_block_reason().is_none());
        assert!(session
            .deletion_warning()
            .unwrap()
            .contains("child sessions"));
        session.delete_support = DeleteSupport::unsupported("old version");
        assert!(session
            .deletion_block_reason()
            .unwrap()
            .contains("not supported"));
    }
}
