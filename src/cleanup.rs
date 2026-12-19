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
        let mut adapters: Vec<Arc<dyn AgentAdapter>> = Vec::new();
        for profile in ctx.all_codex_profiles() {
            let mut profile_ctx = ctx.clone();
            profile_ctx.codex_home = profile.home;
            profile_ctx.codex_profile = profile.label;
            adapters.push(Arc::new(CodexAdapter::new(profile_ctx)));
        }
        adapters.push(Arc::new(OpenCodeAdapter::new(ctx.clone())));
        adapters.push(Arc::new(ClaudeAdapter::new(ctx.clone())));
        Self { adapters }
    }

    pub fn adapters(&self) -> &[Arc<dyn AgentAdapter>] {
        &self.adapters
    }

    /// Read-only preview of every adapter. This is the default operation.
    pub async fn preview(&self) -> PreviewReport {
        let mut join_set = JoinSet::new();
        for (index, adapter) in self.adapters.iter().enumerate() {
            let adapter = Arc::clone(adapter);
            join_set.spawn(async move {
                let agent = adapter.agent();
                let result = adapter.list().await;
                (index, agent, result)
            });
        }
        let mut results: Vec<Option<(AgentKind, Result<AdapterListResult, AdapterError>)>> =
            (0..self.adapters.len()).map(|_| None).collect();
        while let Some(joined) = join_set.join_next().await {
            match joined {
                Ok((index, agent, result)) => {
                    if let Some(slot) = results.get_mut(index) {
                        *slot = Some((agent, result));
                    }
                }
                Err(error) => {
                    // A panicking mock/adapter shouldn't take down the preview; it is reported below.
                    let _ = error;
                }
            }
        }

        let mut report = PreviewReport::empty(now_ms());
        let mut seen_keys: HashSet<(AgentKind, String, String)> = HashSet::new();
        for (index, adapter) in self.adapters.iter().enumerate() {
            let agent = adapter.agent();
            match results[index].take() {
                Some((_, Ok(list))) => {
                    let count = list.sessions.len();
                    for session in list.sessions {
                        let key = (session.agent, session.profile.clone(), session.id.clone());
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
                Some((_, Err(error))) => {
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
        // Newest first; ties broken by agent, profile and id so output is deterministic.
        report.sessions.sort_by(|a, b| {
            b.updated_at_ms
                .cmp(&a.updated_at_ms)
                .then_with(|| a.agent.cmp(&b.agent))
                .then_with(|| a.profile.cmp(&b.profile))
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
            let agent_adapters: Vec<Arc<dyn AgentAdapter>> = self
                .adapters
                .iter()
                .filter(|adapter| adapter.agent() == agent)
                .cloned()
                .collect();
            if agent_adapters.is_empty() {
                for index in indices {
                    items[index] = Some(missing_item(
                        &unique[index],
                        CleanupStatus::Failed {
                            reason: "no adapter is registered for this agent".to_string(),
                        },
                    ));
                }
                continue;
            }

            // Always refresh through the official listing interface before deleting. With
            // multiple profiles for one agent (for example ~/.codex and ~/.codex-openrouter),
            // each profile adapter is refreshed separately and stays isolated.
            let mut refresh_errors: Vec<Option<String>> = Vec::new();
            let mut fresh_by_adapter: Vec<HashMap<String, SessionRecord>> = Vec::new();
            for adapter in &agent_adapters {
                match adapter.list().await {
                    Ok(list) => {
                        refresh_errors.push(None);
                        fresh_by_adapter.push(
                            list.sessions
                                .into_iter()
                                .map(|session| (session.id.clone(), session))
                                .collect(),
                        );
                    }
                    Err(error) => {
                        refresh_errors.push(Some(error.to_string()));
                        fresh_by_adapter.push(HashMap::new());
                    }
                }
            }
            let refresh_failures: Vec<String> = refresh_errors
                .iter()
                .enumerate()
                .filter_map(|(pos, error)| {
                    error
                        .as_ref()
                        .map(|message| format!("profile #{}: {message}", pos + 1))
                })
                .collect();

            let mut awaiting_verification: Vec<Vec<(usize, SessionRecord)>> =
                vec![Vec::new(); agent_adapters.len()];
            for index in &indices {
                let selector = &unique[*index];
                let matches: Vec<usize> = (0..agent_adapters.len())
                    .filter(|pos| fresh_by_adapter[*pos].contains_key(&selector.id))
                    .collect();
                if matches.is_empty() {
                    if !refresh_failures.is_empty() {
                        items[*index] = Some(missing_item(
                            selector,
                            CleanupStatus::Failed {
                                reason: format!(
                                    "could not refresh the official session list before deletion: {}",
                                    refresh_failures.join("; ")
                                ),
                            },
                        ));
                    } else {
                        items[*index] = Some(missing_item(
                            selector,
                            CleanupStatus::Skipped {
                                reason: "session was not found when the official list was refreshed before deletion".to_string(),
                            },
                        ));
                    }
                    continue;
                }
                if matches.len() > 1 {
                    items[*index] = Some(missing_item(
                        selector,
                        CleanupStatus::Failed {
                            reason: "session id exists in more than one selected profile; refusing ambiguous deletion".to_string(),
                        },
                    ));
                    continue;
                }
                let adapter_pos = matches[0];
                let Some(fresh) = fresh_by_adapter[adapter_pos].get(&selector.id).cloned() else {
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
                match agent_adapters[adapter_pos].delete(&fresh).await {
                    Ok(()) => awaiting_verification[adapter_pos].push((*index, fresh)),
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

            // Re-list each affected profile adapter through the official interface and verify
            // each deleted id is absent from that same profile.
            for (adapter_pos, pending) in awaiting_verification.into_iter().enumerate() {
                if pending.is_empty() {
                    continue;
                }
                match agent_adapters[adapter_pos].list().await {
                    Ok(after) => {
                        let remaining: HashSet<String> = after
                            .sessions
                            .into_iter()
                            .map(|session| session.id)
                            .collect();
                        for (index, session) in pending {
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
                        for (index, session) in pending {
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
