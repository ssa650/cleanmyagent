use crate::model::{AgentKind, SessionRecord};
use async_trait::async_trait;
use thiserror::Error;

pub mod claude;
pub mod codex;
pub mod opencode;

#[derive(Debug, Error)]
pub enum AdapterError {
    /// The official CLI/SDK is missing, disabled, or not usable in this environment.
    #[error("{0}")]
    Unavailable(String),
    /// The official interface was reached but listing failed.
    #[error("{0}")]
    Failed(String),
}

#[derive(Debug, Error)]
pub enum DeleteError {
    /// This installed version does not expose the official deletion interface.
    #[error("deletion is not supported by this version: {0}")]
    Unsupported(String),
    /// The official interface failed or refused the deletion.
    #[error("{0}")]
    Failed(String),
}

#[derive(Clone, Debug)]
pub struct AdapterListResult {
    pub sessions: Vec<SessionRecord>,
    pub available: bool,
    pub source: Option<String>,
    pub message: Option<String>,
    pub issues: Vec<String>,
}

impl AdapterListResult {
    pub fn empty(source: Option<String>, message: Option<String>) -> Self {
        Self {
            sessions: Vec::new(),
            available: true,
            source,
            message,
            issues: Vec::new(),
        }
    }
}

/// Official-interface adapter for one agent. Implementations must never delete
/// or edit transcripts, databases, repositories, worktrees, settings, credentials,
/// or memories directly.
#[async_trait]
pub trait AgentAdapter: Send + Sync {
    fn agent(&self) -> AgentKind;

    /// Reads local conversations through the agent's official listing interface.
    async fn list(&self) -> Result<AdapterListResult, AdapterError>;

    /// Deletes a conversation through the agent's official deletion interface.
    async fn delete(&self, session: &SessionRecord) -> Result<(), DeleteError>;
}
