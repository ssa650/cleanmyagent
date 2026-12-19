use crate::context::AppContext;
use crate::model::AgentKind;
use crate::transcript::{TranscriptListing, TranscriptRead, TranscriptSession};
use std::path::{Path, PathBuf};
use thiserror::Error;

pub mod claude;
pub mod codex;
pub mod opencode;

#[derive(Debug, Error)]
pub enum ReaderError {
    #[error("{0}")]
    Unavailable(String),
    #[error("{0}")]
    Unsupported(String),
    #[error("{0}")]
    NotFound(String),
    #[error("{0}")]
    OutOfScope(String),
    #[error("{0}")]
    Failed(String),
}

/// Configuration for one selected agent profile. `location` is CODEX_HOME for Codex,
/// CLAUDE_CONFIG_DIR for Claude Code, or the project directory for OpenCode.
#[derive(Clone, Debug)]
pub struct ReaderProfile {
    pub agent: AgentKind,
    pub id: String,
    pub location: PathBuf,
    pub codex_bin: String,
    pub claude_helper: Option<PathBuf>,
    pub claude_bin: String,
    pub opencode_bin: String,
    pub opencode_server: Option<String>,
    /// Explicit Claude Code worktree scope. Off by default so recall stays inside the source repo.
    pub include_worktrees: bool,
}

impl ReaderProfile {
    pub fn from_context(ctx: &AppContext) -> Vec<Self> {
        let mut profiles = Vec::new();
        for codex in ctx.all_codex_profiles() {
            let mut profile = Self::for_agent(AgentKind::Codex, codex.label, ctx);
            profile.location = codex.home;
            profiles.push(profile);
        }
        profiles.push(Self::for_agent(
            AgentKind::OpenCode,
            ctx.opencode_profile.clone(),
            ctx,
        ));
        let mut claude = Self::for_agent(AgentKind::ClaudeCode, ctx.claude_profile.clone(), ctx);
        claude.include_worktrees = false;
        profiles.push(claude);
        profiles
    }

    pub fn for_agent(agent: AgentKind, id: String, ctx: &AppContext) -> Self {
        let location = match agent {
            AgentKind::Codex => ctx.codex_home.clone(),
            AgentKind::ClaudeCode => ctx.claude_config_dir.clone(),
            AgentKind::OpenCode => ctx.opencode_dir.clone(),
        };
        Self {
            agent,
            id,
            location,
            codex_bin: ctx.codex_bin.clone(),
            claude_helper: ctx.claude_helper.clone(),
            claude_bin: ctx.claude_bin.clone(),
            opencode_bin: ctx.opencode_bin.clone(),
            opencode_server: ctx.opencode_server.clone(),
            include_worktrees: false,
        }
    }

    pub fn display_name(&self) -> String {
        format!("{}:{}", self.agent.slug(), self.id)
    }
}

/// Returns the canonical project path when it exists and resolves inside one of `roots`.
/// Canonicalization resolves symlinks and `..` components; a missing path or symlink that
/// escapes the roots returns `None`.
pub fn project_within_roots(project: &str, roots: &[PathBuf]) -> Option<PathBuf> {
    if project.trim().is_empty() {
        return None;
    }
    let canonical = std::fs::canonicalize(project).ok()?;
    if !canonical.is_dir() {
        return None;
    }
    if roots.iter().any(|root| {
        let root_canonical = std::fs::canonicalize(root).unwrap_or_else(|_| root.clone());
        canonical == root_canonical || canonical.starts_with(&root_canonical)
    }) {
        Some(canonical)
    } else {
        None
    }
}

pub(crate) fn validate_session_id(session_id: &str) -> Result<(), ReaderError> {
    if session_id.trim().is_empty()
        || session_id.len() > 200
        || session_id.chars().any(|ch| ch.is_control())
    {
        return Err(ReaderError::OutOfScope(
            "invalid session id supplied to the reader".to_string(),
        ));
    }
    Ok(())
}

pub(crate) fn validate_session_project(
    session: &TranscriptSession,
    roots: &[PathBuf],
) -> Result<PathBuf, ReaderError> {
    let project = session.project.as_deref().ok_or_else(|| {
        ReaderError::OutOfScope(format!(
            "{} session {} has no project directory, so it is outside the configured roots",
            session.agent.display_name(),
            session.id
        ))
    })?;
    project_within_roots(project, roots).ok_or_else(|| {
        ReaderError::OutOfScope(format!(
            "{} session {} project {} is outside the configured roots or does not resolve to a directory",
            session.agent.display_name(),
            session.id,
            project
        ))
    })
}

pub async fn list_sessions(
    profile: &ReaderProfile,
    roots: &[PathBuf],
) -> Result<TranscriptListing, ReaderError> {
    match profile.agent {
        AgentKind::Codex => codex::list_sessions(profile, roots).await,
        AgentKind::ClaudeCode => claude::list_sessions(profile, roots).await,
        AgentKind::OpenCode => opencode::list_sessions(profile, roots).await,
    }
}

pub async fn read_session(
    profile: &ReaderProfile,
    roots: &[PathBuf],
    session_id: &str,
) -> Result<TranscriptRead, ReaderError> {
    validate_session_id(session_id)?;
    match profile.agent {
        AgentKind::Codex => codex::read_session(profile, roots, session_id).await,
        AgentKind::ClaudeCode => claude::read_session(profile, roots, session_id).await,
        AgentKind::OpenCode => opencode::read_session(profile, roots, session_id).await,
    }
}

pub(crate) fn canonical_dir(path: &Path) -> Result<PathBuf, ReaderError> {
    let canonical = std::fs::canonicalize(path).map_err(|error| {
        ReaderError::Failed(format!(
            "cannot resolve directory {}: {error}",
            path.display()
        ))
    })?;
    if !canonical.is_dir() {
        return Err(ReaderError::Failed(format!(
            "{} is not a directory",
            path.display()
        )));
    }
    Ok(canonical)
}
