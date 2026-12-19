use crate::agents::claude::ClaudeAdapter;
use crate::agents::codex::CodexAdapter;
use crate::agents::opencode::OpenCodeAdapter;
use crate::agents::{AdapterError, AdapterListResult, AgentAdapter, DeleteError};
use crate::context::AppContext;
use crate::model::{
    now_ms, AdapterIssue, AdapterSummary, AgentKind, CleanupItem, CleanupReport, CleanupStatus,
    PreviewReport, SessionKey, SessionRecord,
};
use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use tokio::task::JoinSet;

pub struct CleanupService {
    adapters: Vec<Arc<dyn AgentAdapter>>,
}

impl CleanupService {
    pub fn new(adapters: Vec<Arc<dyn AgentAdapter>>) -> Self {
        Self { adapters }
    }

    pub fn from_context(ctx: &AppContext) -> Self {
        let adapters: Vec<Arc<dyn AgentAdapter>> = vec![
            Arc::new(CodexAdapter::new(ctx.clone())),
            Arc::new(OpenCodeAdapter::new(ctx.clone())),
            Arc::new(ClaudeAdapter::new(ctx.clone())),
        ];
        Self { adapters }
    }

    pub fn adapters(&self) -> &[Arc<dyn AgentAdapter>] {
        &self.adapters
    }

    fn adapter_for(&self, agent: AgentKind) -> Option<Arc<dyn AgentAdapter>> {
        self.adapters
            .iter()
            .find(|adapter| adapter.agent() == agent)
            .cloned()
    }

    /// Read-only preview of every adapter. This is the default operation.
    pub async fn preview(&self) -> PreviewReport {
        let mut join_set = JoinSet::new();
        for adapter in &self.adapters {
            let adapter = Arc::clone(adapter);
            join_set.spawn(async move {
                let agent = adapter.agent();
                let result = adapter.list().await;
                (agent, result)
            });
        }
        let mut results: HashMap<AgentKind, Result<AdapterListResult, AdapterError>> =
            HashMap::new();
        while let Some(joined) = join_set.join_next().await {
            match joined {
                Ok((agent, result)) => {
                    results.insert(agent, result);
                }
                Err(error) => {
                    // A panicking mock/adapter shouldn't take down the preview; it is reported below.
                    let _ = error;
                }
            }
        }

        let mut report = PreviewReport::empty(now_ms());
        let mut seen_keys: HashSet<SessionKey> = HashSet::new();
        for adapter in &self.adapters {
            let agent = adapter.agent();
            match results.remove(&agent) {
                Some(Ok(list)) => {
                    let count = list.sessions.len();
                    for session in list.sessions {
                        let key = session.key();
                        if seen_keys.insert(key) {
                            report.sessions.push(session);
                        }
                    }
                    for issue in list.issues {
                        report.issues.push(AdapterIssue {
                            agent,
                            message: issue,
                        });
                    }
                    report.adapters.push(AdapterSummary {
                        agent,
                        available: list.available,
                        session_count: count,
                        message: list.message,
                        source: list.source,
                    });
                }
                Some(Err(error)) => {
                    let message = error.to_string();
                    report.issues.push(AdapterIssue {
                        agent,
                        message: message.clone(),
                    });
                    report.adapters.push(AdapterSummary {
                        agent,
                        available: false,
                        session_count: 0,
                        message: Some(message),
                        source: None,
                    });
                }
                None => {
                    let message = "adapter did not return a result".to_string();
                    report.issues.push(AdapterIssue {
                        agent,
                        message: message.clone(),
                    });
                    report.adapters.push(AdapterSummary {
                        agent,
                        available: false,
                        session_count: 0,
                        message: Some(message),
                        source: None,
                    });
                }
            }
        }
        // Newest first; ties broken by agent and id so output is deterministic.
        report.sessions.sort_by(|a, b| {
            b.updated_at_ms
                .cmp(&a.updated_at_ms)
                .then_with(|| a.agent.cmp(&b.agent))
                .then_with(|| a.id.cmp(&b.id))
        });
        report
    }

    /// Deletes explicitly selected sessions through official adapters, then re-lists each
    /// affected adapter to verify the result. Call only after explicit user confirmation.
    pub async fn cleanup(&self, selectors: &[SessionKey]) -> CleanupReport {
        let mut unique: Vec<SessionKey> = Vec::new();
        let mut seen = HashSet::new();
        for selector in selectors {
            if seen.insert(selector.clone()) {
                unique.push(selector.clone());
            }
        }
        let mut items: Vec<Option<CleanupItem>> = vec![None; unique.len()];

        let missing_item = |selector: &SessionKey, status: CleanupStatus| CleanupItem {
            key: selector.clone(),
            agent: selector.agent,
            summary: "(not found in refreshed listing)".to_string(),
            profile: String::new(),
            project: None,
            status,
        };

        for agent in AgentKind::ALL {
            let indices: Vec<usize> = unique
                .iter()
                .enumerate()
                .filter(|(_, selector)| selector.agent == agent)
                .map(|(index, _)| index)
                .collect();
            if indices.is_empty() {
                continue;
            }
            let Some(adapter) = self.adapter_for(agent) else {
                for index in indices {
                    items[index] = Some(missing_item(
                        &unique[index],
                        CleanupStatus::Failed {
                            reason: "no adapter is registered for this agent".to_string(),
                        },
                    ));
                }
                continue;
            };

            // Always refresh through the official listing interface before deleting.
            let fresh_list = match adapter.list().await {
                Ok(list) => list,
                Err(error) => {
                    for index in indices {
                        items[index] = Some(missing_item(
                            &unique[index],
                            CleanupStatus::Failed {
                                reason: format!("could not refresh the official session list before deletion: {error}"),
                            },
                        ));
                    }
                    continue;
                }
            };
            let mut fresh_by_id: HashMap<String, SessionRecord> = HashMap::new();
            for session in fresh_list.sessions {
                fresh_by_id.insert(session.id.clone(), session);
            }

            let mut awaiting_verification: Vec<(usize, SessionRecord)> = Vec::new();
            for index in &indices {
                let selector = &unique[*index];
                let Some(fresh) = fresh_by_id.get(&selector.id).cloned() else {
                    items[*index] = Some(missing_item(
                        selector,
                        CleanupStatus::Skipped {
                            reason: "session was not found when the official list was refreshed before deletion".to_string(),
                        },
                    ));
                    continue;
                };
                let base = |status: CleanupStatus| CleanupItem {
                    key: selector.clone(),
                    agent,
                    summary: fresh.summary.clone(),
                    profile: fresh.profile.clone(),
                    project: fresh.project.clone(),
                    status,
                };
                if let Some(reason) = fresh.deletion_block_reason() {
                    items[*index] = Some(base(CleanupStatus::Skipped { reason }));
                    continue;
                }
                match adapter.delete(&fresh).await {
                    Ok(()) => awaiting_verification.push((*index, fresh)),
                    Err(DeleteError::Unsupported(reason)) => {
                        items[*index] = Some(base(CleanupStatus::Skipped {
                            reason: format!("deletion is not supported by this version: {reason}"),
                        }));
                    }
                    Err(DeleteError::Failed(reason)) => {
                        items[*index] = Some(base(CleanupStatus::Failed { reason }));
                    }
                }
            }

            if awaiting_verification.is_empty() {
                continue;
            }

            // Re-list through the official interface and verify each deleted id is absent.
            match adapter.list().await {
                Ok(after) => {
                    let remaining: HashSet<String> = after
                        .sessions
                        .into_iter()
                        .map(|session| session.id)
                        .collect();
                    for (index, session) in awaiting_verification {
                        let status = if remaining.contains(&session.id) {
                            CleanupStatus::Failed {
                                reason: "the delete call succeeded, but the session is still present after re-listing"
                                    .to_string(),
                            }
                        } else {
                            CleanupStatus::VerifiedDeleted
                        };
                        items[index] = Some(CleanupItem {
                            key: session.key(),
                            agent,
                            summary: session.summary.clone(),
                            profile: session.profile.clone(),
                            project: session.project.clone(),
                            status,
                        });
                    }
                }
                Err(error) => {
                    for (index, session) in awaiting_verification {
                        items[index] = Some(CleanupItem {
                            key: session.key(),
                            agent,
                            summary: session.summary.clone(),
                            profile: session.profile.clone(),
                            project: session.project.clone(),
                            status: CleanupStatus::Failed {
                                reason: format!(
                                    "the delete call succeeded, but verification re-listing failed: {error}"
                                ),
                            },
                        });
                    }
                }
            }
        }

        let finalized: Vec<CleanupItem> = items
            .into_iter()
            .enumerate()
            .map(|(index, item)| {
                item.unwrap_or_else(|| {
                    missing_item(
                        &unique[index],
                        CleanupStatus::Failed {
                            reason: "cleanup produced no result for this session".to_string(),
                        },
                    )
                })
            })
            .collect();
        CleanupReport::new(finalized, now_ms())
    }
}
