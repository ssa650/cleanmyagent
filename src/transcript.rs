use crate::model::AgentKind;
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum MessageRole {
    User,
    Assistant,
}

impl MessageRole {
    pub fn as_str(self) -> &'static str {
        match self {
            MessageRole::User => "user",
            MessageRole::Assistant => "assistant",
        }
    }
}

/// One visible, redacted user/assistant message in chronological order.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct TranscriptMessage {
    /// Stable offset in the normalized visible transcript.
    pub ordinal: usize,
    pub role: MessageRole,
    /// Native message/turn item ID when the official reader exposes one, else `offset:<n>`.
    pub message_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub turn_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub timestamp_ms: Option<i64>,
    /// Visible user/assistant text after private-prompt stripping and credential redaction.
    pub text: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct TranscriptSession {
    pub agent: AgentKind,
    pub profile: String,
    pub id: String,
    pub title: String,
    pub project: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub created_at_ms: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub updated_at_ms: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub size_bytes: Option<u64>,
    #[serde(default)]
    pub archived: bool,
}

impl TranscriptSession {
    pub fn key(&self) -> crate::model::SessionKey {
        crate::model::SessionKey::new(self.agent, self.id.clone())
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ReadCompleteness {
    /// The official reader paged through everything and found no compaction markers.
    Complete,
    /// History was compacted; earlier turns are not recoverable through the reader.
    Compacted,
    /// Paging stopped at a cap, returned an incomplete page chain, or lost a continuation.
    Truncated,
    /// Some content could not be read in the requested full view (e.g. tool/item fallback).
    Partial,
    /// The installed version does not support the official read operation.
    Unsupported,
}

impl ReadCompleteness {
    pub fn as_str(self) -> &'static str {
        match self {
            ReadCompleteness::Complete => "complete",
            ReadCompleteness::Compacted => "compacted",
            ReadCompleteness::Truncated => "truncated",
            ReadCompleteness::Partial => "partial",
            ReadCompleteness::Unsupported => "unsupported",
        }
    }
}

#[derive(Clone, Debug)]
pub struct TranscriptRead {
    pub session: TranscriptSession,
    pub messages: Vec<TranscriptMessage>,
    pub complete: bool,
    pub compacted: bool,
    pub truncated: bool,
    pub partial: bool,
    pub unsupported: bool,
    pub warnings: Vec<String>,
    pub source_version: Option<String>,
    /// Non-secret notes about the protocol path used (e.g. itemsView full vs fallback).
    pub protocol_notes: Vec<String>,
}

impl TranscriptRead {
    pub fn completeness(&self) -> ReadCompleteness {
        if self.unsupported {
            ReadCompleteness::Unsupported
        } else if self.truncated {
            ReadCompleteness::Truncated
        } else if self.compacted {
            ReadCompleteness::Compacted
        } else if self.partial {
            ReadCompleteness::Partial
        } else if self.complete {
            ReadCompleteness::Complete
        } else {
            ReadCompleteness::Partial
        }
    }

    pub fn is_complete(&self) -> bool {
        self.completeness() == ReadCompleteness::Complete
    }

    /// Recomputes the `complete` flag from all incompleteness markers.
    pub fn finalize(mut self) -> Self {
        self.complete = !self.compacted && !self.truncated && !self.partial && !self.unsupported;
        self
    }

    pub fn message_at(&self, ordinal: usize) -> Option<&TranscriptMessage> {
        self.messages.get(ordinal)
    }

    pub fn find_message(&self, message_id: &str, ordinal: usize) -> Option<&TranscriptMessage> {
        if let Some(message) = self.messages.iter().find(|m| m.message_id == message_id) {
            return Some(message);
        }
        self.messages.get(ordinal)
    }
}

#[derive(Clone, Debug)]
pub struct TranscriptListing {
    pub sessions: Vec<TranscriptSession>,
    pub complete: bool,
    pub warnings: Vec<String>,
    pub source_version: Option<String>,
}
