use super::{project_within_roots, validate_session_project, ReaderError, ReaderProfile};
use crate::agents::codex::{connect_codex_app_server, JsonRpcClient, RpcError};
use crate::context::normalize_path;
use crate::model::AgentKind;
use crate::redact::{redact_text, visible_text};
use crate::transcript::{
    MessageRole, TranscriptListing, TranscriptMessage, TranscriptRead, TranscriptSession,
};
use serde_json::{json, Value};
use std::collections::HashSet;
use std::path::PathBuf;

const PAGE_LIMIT: usize = 100;
const MAX_PAGES: usize = 200;

fn looks_like_items_view_rejected(error: &RpcError) -> bool {
    let lower = error.message.to_ascii_lowercase();
    if error.is_method_not_found() {
        return false;
    }
    (error.code == Some(-32602)
        || lower.contains("invalid params")
        || lower.contains("invalid request"))
        && (lower.contains("itemsview")
            || lower.contains("items_view")
            || lower.contains("summary"))
        || (lower.contains("unknown variant") && lower.contains("full"))
}

fn verify_initialize(
    init: &Value,
    profile: &ReaderProfile,
    warnings: &mut Vec<String>,
) -> Result<Option<String>, ReaderError> {
    let expected = normalize_path(&profile.location);
    if let Some(reported) = init.get("codexHome").and_then(Value::as_str) {
        let reported_path = normalize_path(std::path::Path::new(reported));
        if reported_path != expected {
            return Err(ReaderError::Failed(format!(
                "codex app-server reported CODEX_HOME={} but the selected profile {} requires CODEX_HOME={}; refusing to mix profiles",
                reported_path.display(),
                profile.id,
                expected.display()
            )));
        }
    } else {
        warnings.push(format!(
            "codex app-server initialize response did not report codexHome; using explicit CODEX_HOME={} from the launched environment",
            expected.display()
        ));
    }
    Ok(init
        .get("userAgent")
        .and_then(Value::as_str)
        .map(str::to_string))
}

async fn close_client(mut client: JsonRpcClient) {
    client.close().await;
}

fn title_from_thread(thread: &Value) -> String {
    let raw = thread
        .get("name")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .or_else(|| {
            thread
                .get("preview")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
        })
        .unwrap_or("");
    let cleaned = redact_text(&crate::model::sanitize_single_line(raw));
    if cleaned.is_empty() {
        "Untitled Codex thread".to_string()
    } else {
        crate::model::truncate_display(&cleaned, 180)
    }
}

fn session_from_thread(thread: &Value, archived: bool, profile: &str) -> Option<TranscriptSession> {
    let id = thread
        .get("id")
        .and_then(Value::as_str)
        .filter(|id| !id.trim().is_empty())?
        .to_string();
    let project = thread
        .get("cwd")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);
    Some(TranscriptSession {
        agent: AgentKind::Codex,
        profile: profile.to_string(),
        id,
        title: title_from_thread(thread),
        project,
        created_at_ms: thread
            .get("createdAt")
            .and_then(Value::as_i64)
            .map(|seconds| seconds.saturating_mul(1000)),
        updated_at_ms: thread
            .get("updatedAt")
            .and_then(Value::as_i64)
            .map(|seconds| seconds.saturating_mul(1000)),
        size_bytes: None,
        archived,
    })
}

pub async fn list_sessions(
    profile: &ReaderProfile,
    roots: &[PathBuf],
) -> Result<TranscriptListing, ReaderError> {
    let (mut client, init) = connect_codex_app_server(&profile.codex_bin, &profile.location)
        .await
        .map_err(|error| ReaderError::Unavailable(error.to_string()))?;
    let mut warnings = Vec::new();
    let version = match verify_initialize(&init, profile, &mut warnings) {
        Ok(version) => version,
        Err(error) => {
            close_client(client).await;
            return Err(error);
        }
    };
    let mut sessions = Vec::new();
    let mut seen_ids = HashSet::new();
    let mut complete = true;
    for archived in [false, true] {
        match list_thread_pages(&mut client, archived).await {
            Ok((threads, page_complete)) => {
                if !page_complete {
                    complete = false;
                    warnings.push(format!(
                        "codex thread/list (archived={archived}) hit the page cap; listing is truncated"
                    ));
                }
                for thread in threads {
                    let Some(session) = session_from_thread(&thread, archived, &profile.id) else {
                        warnings
                            .push("codex thread/list returned an entry without an id".to_string());
                        continue;
                    };
                    if !seen_ids.insert(session.id.clone()) {
                        continue;
                    }
                    let Some(project) = session.project.as_deref() else {
                        continue;
                    };
                    if project_within_roots(project, roots).is_none() {
                        continue;
                    }
                    sessions.push(session);
                }
            }
            Err(error) if error.is_method_not_found() => {
                close_client(client).await;
                return Err(ReaderError::Unsupported(format!(
                    "installed codex app-server does not implement thread/list: {error}"
                )));
            }
            Err(error) => {
                close_client(client).await;
                return Err(ReaderError::Failed(format!(
                    "codex app-server thread/list failed (CODEX_HOME={}): {error}",
                    profile.location.display()
                )));
            }
        }
    }
    close_client(client).await;
    sessions.sort_by(|a, b| {
        b.updated_at_ms
            .cmp(&a.updated_at_ms)
            .then_with(|| a.id.cmp(&b.id))
    });
    Ok(TranscriptListing {
        sessions,
        complete,
        warnings,
        source_version: version,
    })
}

async fn list_thread_pages(
    client: &mut JsonRpcClient,
    archived: bool,
) -> Result<(Vec<Value>, bool), RpcError> {
    let mut threads = Vec::new();
    let mut cursor: Option<String> = None;
    let mut seen_cursors: HashSet<String> = HashSet::new();
    let mut complete = true;
    for _ in 0..MAX_PAGES {
        let mut params = json!({
            "archived": archived,
            "limit": PAGE_LIMIT,
            "sortKey": "updated_at",
            "sortDirection": "desc"
        });
        if let Some(value) = &cursor {
            params["cursor"] = Value::String(value.clone());
        }
        let result = client.request("thread/list", params).await?;
        if let Some(data) = result.get("data").and_then(Value::as_array) {
            threads.extend(data.iter().cloned());
        }
        cursor = result
            .get("nextCursor")
            .and_then(Value::as_str)
            .filter(|value| !value.is_empty())
            .map(str::to_string);
        let Some(next) = &cursor else {
            return Ok((threads, true));
        };
        if !seen_cursors.insert(next.clone()) {
            complete = false;
            return Ok((threads, complete));
        }
        // Continue with the cursor we just observed.
    }
    if cursor.is_some() {
        complete = false;
    }
    Ok((threads, complete))
}

#[derive(Default)]
struct TurnsFetch {
    turns: Vec<Value>,
    truncated: bool,
    full_items_supported: bool,
    notes: Vec<String>,
}

async fn fetch_turns(
    client: &mut JsonRpcClient,
    thread_id: &str,
    notes: &mut Vec<String>,
) -> Result<TurnsFetch, ReaderError> {
    // First try full item view (schema in 0.179+ supports itemsView=full). If the installed
    // app-server rejects the field/variant, fall back to summary and fetch items separately.
    let mut full_items = true;
    let first = match turns_page(client, thread_id, None, true).await {
        Ok(page) => page,
        Err(error) if error.is_method_not_found() => {
            return Err(ReaderError::Unsupported(format!(
                "installed codex app-server does not implement thread/turns/list: {error}"
            )));
        }
        Err(error) if looks_like_items_view_rejected(&error) => {
            full_items = false;
            notes.push(
                "installed codex protocol rejected itemsView=full; fetching summary turns and full items via thread/items/list"
                    .to_string(),
            );
            match turns_page(client, thread_id, None, false).await {
                Ok(page) => page,
                Err(error) if looks_like_items_view_rejected(&error) => {
                    // Older schema may not know itemsView at all; try with field omitted.
                    notes.push(
                        "installed codex protocol rejected itemsView entirely; omitting itemsView and fetching items separately"
                            .to_string(),
                    );
                    turns_page_plain(client, thread_id, None).await.map_err(|error| {
                        if error.is_method_not_found() {
                            ReaderError::Unsupported(format!(
                                "installed codex app-server does not implement thread/turns/list: {error}"
                            ))
                        } else {
                            ReaderError::Failed(format!(
                                "codex app-server thread/turns/list failed for {thread_id}: {error}"
                            ))
                        }
                    })?
                }
                Err(error) => {
                    return Err(ReaderError::Failed(format!(
                        "codex app-server thread/turns/list failed for {thread_id}: {error}"
                    )));
                }
            }
        }
        Err(error) => {
            return Err(ReaderError::Failed(format!(
                "codex app-server thread/turns/list failed for {thread_id}: {error}"
            )));
        }
    };

    let mut fetch = TurnsFetch {
        turns: Vec::new(),
        truncated: false,
        full_items_supported: full_items,
        notes: Vec::new(),
    };
    let mut seen_cursors: HashSet<String> = HashSet::new();
    let mut page = first;
    let mut pages = 0usize;
    loop {
        pages += 1;
        if let Some(data) = page.get("data").and_then(Value::as_array) {
            fetch.turns.extend(data.iter().cloned());
        }
        let next = page
            .get("nextCursor")
            .and_then(Value::as_str)
            .filter(|value| !value.is_empty())
            .map(str::to_string);
        let Some(next_cursor) = next else {
            break;
        };
        if !seen_cursors.insert(next_cursor.clone()) || pages >= MAX_PAGES {
            fetch.truncated = true;
            notes.push(
                "codex thread/turns/list hit the page cap or repeated a cursor; turns are truncated"
                    .to_string(),
            );
            break;
        }
        let next_page = if full_items {
            turns_page(client, thread_id, Some(&next_cursor), true).await
        } else {
            turns_page(client, thread_id, Some(&next_cursor), false).await
        };
        page = match next_page {
            Ok(page) => page,
            Err(_) if !full_items => {
                match turns_page_plain(client, thread_id, Some(&next_cursor)).await {
                    Ok(page) => page,
                    Err(error) => {
                        return Err(ReaderError::Failed(format!(
                            "codex app-server thread/turns/list failed for {thread_id}: {error}"
                        )));
                    }
                }
            }
            Err(error) => {
                return Err(ReaderError::Failed(format!(
                    "codex app-server thread/turns/list failed for {thread_id}: {error}"
                )));
            }
        };
    }
    // Turn listing defaults to newest first. Pages arrive newest-first; reverse the full
    // sequence to normalize chronological order.
    fetch.turns.reverse();
    Ok(fetch)
}

async fn turns_page(
    client: &mut JsonRpcClient,
    thread_id: &str,
    cursor: Option<&str>,
    full_items: bool,
) -> Result<Value, RpcError> {
    let mut params = json!({
        "threadId": thread_id,
        "limit": PAGE_LIMIT,
        "sortDirection": "desc",
        "itemsView": if full_items { "full" } else { "summary" }
    });
    if let Some(cursor) = cursor {
        params["cursor"] = Value::String(cursor.to_string());
    }
    client.request("thread/turns/list", params).await
}

async fn turns_page_plain(
    client: &mut JsonRpcClient,
    thread_id: &str,
    cursor: Option<&str>,
) -> Result<Value, RpcError> {
    let mut params = json!({
        "threadId": thread_id,
        "limit": PAGE_LIMIT,
        "sortDirection": "desc"
    });
    if let Some(cursor) = cursor {
        params["cursor"] = Value::String(cursor.to_string());
    }
    client.request("thread/turns/list", params).await
}

#[derive(Clone)]
struct ItemEntry {
    item: Value,
    started_ms: Option<i64>,
    completed_ms: Option<i64>,
}

async fn fetch_turn_items(
    client: &mut JsonRpcClient,
    thread_id: &str,
    turn_id: &str,
) -> Result<(Vec<ItemEntry>, bool), ReaderError> {
    let mut entries = Vec::new();
    let mut cursor: Option<String> = None;
    let mut seen_cursors: HashSet<String> = HashSet::new();
    for _ in 0..MAX_PAGES {
        let mut params = json!({
            "threadId": thread_id,
            "turnId": turn_id,
            "limit": PAGE_LIMIT,
            "sortDirection": "asc"
        });
        if let Some(value) = &cursor {
            params["cursor"] = Value::String(value.clone());
        }
        let result = client
            .request("thread/items/list", params)
            .await
            .map_err(|error| {
                if error.is_method_not_found() {
                    ReaderError::Unsupported(format!(
                        "installed codex app-server does not implement thread/items/list: {error}"
                    ))
                } else {
                    ReaderError::Failed(format!(
                        "codex app-server thread/items/list failed for {thread_id}/{turn_id}: {error}"
                    ))
                }
            })?;
        if let Some(data) = result.get("data").and_then(Value::as_array) {
            for entry in data {
                if let Some(item) = entry.get("item").cloned() {
                    entries.push(ItemEntry {
                        item,
                        started_ms: entry.get("startedAtMs").and_then(Value::as_i64),
                        completed_ms: entry.get("completedAtMs").and_then(Value::as_i64),
                    });
                }
            }
        }
        let next = result
            .get("nextCursor")
            .and_then(Value::as_str)
            .filter(|value| !value.is_empty())
            .map(str::to_string);
        let Some(next_cursor) = next else {
            return Ok((entries, true));
        };
        if !seen_cursors.insert(next_cursor.clone()) {
            return Ok((entries, false));
        }
        cursor = Some(next_cursor);
    }
    Ok((entries, cursor.is_none()))
}

fn timestamp_from_turn_seconds(turn: &Value, key: &str) -> Option<i64> {
    turn.get(key)
        .and_then(Value::as_i64)
        .map(|seconds| seconds.saturating_mul(1000))
}

fn extract_user_text(item: &Value) -> Option<String> {
    let content = item.get("content")?;
    let mut pieces = Vec::new();
    if let Some(text) = content.as_str() {
        pieces.push(text.to_string());
    } else if let Some(array) = content.as_array() {
        for part in array {
            if let Some(text) = part.as_str() {
                pieces.push(text.to_string());
                continue;
            }
            if part.get("type").and_then(Value::as_str) == Some("text") {
                if let Some(text) = part.get("text").and_then(Value::as_str) {
                    pieces.push(text.to_string());
                }
            }
            // image/audio/localImage/skill/mention inputs are attachments or references; excluded.
        }
    }
    if pieces.is_empty() {
        if let Some(text) = item.get("text").and_then(Value::as_str) {
            pieces.push(text.to_string());
        }
    }
    if pieces.is_empty() {
        None
    } else {
        Some(pieces.join("\n"))
    }
}

fn extract_agent_text(item: &Value) -> Option<String> {
    if let Some(text) = item.get("text").and_then(Value::as_str) {
        return Some(text.to_string());
    }
    let content = item.get("content")?;
    let mut pieces = Vec::new();
    if let Some(text) = content.as_str() {
        pieces.push(text.to_string());
    } else if let Some(array) = content.as_array() {
        for part in array {
            if part.get("type").and_then(Value::as_str) == Some("text") {
                if let Some(text) = part.get("text").and_then(Value::as_str) {
                    pieces.push(text.to_string());
                }
            }
        }
    }
    if pieces.is_empty() {
        None
    } else {
        Some(pieces.join("\n"))
    }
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
                "Codex session {session_id} was not found in profile {} under the configured roots",
                profile.id
            ))
        })?;
    validate_session_project(&session, roots)?;

    let (mut client, init) = connect_codex_app_server(&profile.codex_bin, &profile.location)
        .await
        .map_err(|error| ReaderError::Unavailable(error.to_string()))?;
    let mut warnings = listing.warnings;
    let mut protocol_notes = Vec::new();
    let version = match verify_initialize(&init, profile, &mut warnings) {
        Ok(version) => version,
        Err(error) => {
            close_client(client).await;
            return Err(error);
        }
    };

    let result = read_thread_with_client(
        &mut client,
        &session,
        &version,
        &mut warnings,
        &mut protocol_notes,
    )
    .await;
    close_client(client).await;
    result
}

async fn read_thread_with_client(
    client: &mut JsonRpcClient,
    session: &TranscriptSession,
    version: &Option<String>,
    warnings: &mut Vec<String>,
    protocol_notes: &mut Vec<String>,
) -> Result<TranscriptRead, ReaderError> {
    let mut turns_fetch = fetch_turns(client, &session.id, protocol_notes).await?;
    if turns_fetch.truncated {
        warnings.push(
            "codex thread/turns/list was truncated at the page cap; transcript is incomplete"
                .to_string(),
        );
    }
    protocol_notes.extend(turns_fetch.notes.drain(..));

    let mut messages = Vec::new();
    let mut compacted = false;
    let mut truncated = turns_fetch.truncated;
    let mut partial = false;
    let item_list_supported = true;

    for turn in &turns_fetch.turns {
        let turn_id = turn
            .get("id")
            .and_then(Value::as_str)
            .unwrap_or("turn-unknown")
            .to_string();
        let turn_started_ms = timestamp_from_turn_seconds(turn, "startedAt");
        let turn_completed_ms = timestamp_from_turn_seconds(turn, "completedAt");
        let items_view = turn
            .get("itemsView")
            .and_then(Value::as_str)
            .unwrap_or("full");
        let turn_items = turn
            .get("items")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();

        let needs_item_fetch = !turns_fetch.full_items_supported
            || items_view != "full"
            || (items_view == "full" && turn_items.is_empty() && turn.get("items").is_none());

        let entries: Vec<ItemEntry> = if needs_item_fetch {
            if !item_list_supported {
                partial = true;
                continue;
            }
            match fetch_turn_items(client, &session.id, &turn_id).await {
                Ok((entries, complete)) => {
                    if !complete {
                        truncated = true;
                        warnings.push(format!(
                            "codex thread/items/list was truncated for turn {turn_id}"
                        ));
                    }
                    entries
                }
                Err(ReaderError::Unsupported(reason)) => {
                    let _ = &item_list_supported;
                    partial = true;
                    warnings.push(format!(
                        "full visible items are unavailable because {reason}; turns without full items were skipped"
                    ));
                    continue;
                }
                Err(error) => return Err(error),
            }
        } else {
            turn_items
                .into_iter()
                .map(|item| ItemEntry {
                    item,
                    started_ms: None,
                    completed_ms: None,
                })
                .collect()
        };

        let turn_has_items = !entries.is_empty();
        let _ = turn_has_items;
        for (item_index, entry) in entries.into_iter().enumerate() {
            let item_type = entry.item.get("type").and_then(Value::as_str).unwrap_or("");
            if item_type == "contextCompaction" {
                compacted = true;
                continue;
            }
            let (role, raw_text) = match item_type {
                "userMessage" => (MessageRole::User, extract_user_text(&entry.item)),
                "agentMessage" => (MessageRole::Assistant, extract_agent_text(&entry.item)),
                // Tool output, reasoning, plans, hook prompts, attachments, and other item
                // kinds are intentionally excluded from visible user/assistant text.
                _ => continue,
            };
            let Some(raw) = raw_text else { continue };
            let Some(text) = visible_text(&raw) else {
                continue;
            };
            let message_id = entry
                .item
                .get("id")
                .and_then(Value::as_str)
                .filter(|id| !id.is_empty())
                .map(str::to_string)
                .unwrap_or_else(|| format!("{turn_id}:item:{item_index}"));
            let timestamp_ms = entry
                .started_ms
                .or(entry.completed_ms)
                .or(turn_started_ms)
                .or(turn_completed_ms);
            messages.push(TranscriptMessage {
                ordinal: messages.len(),
                role,
                message_id,
                turn_id: Some(turn_id.clone()),
                timestamp_ms,
                text,
            });
        }
    }
    if compacted {
        warnings.push(
            "codex history contains a contextCompaction item; earlier turns may be missing or summarized"
                .to_string(),
        );
    }
    let read = TranscriptRead {
        session: session.clone(),
        messages,
        complete: false,
        compacted,
        truncated,
        partial,
        unsupported: false,
        warnings: warnings.clone(),
        source_version: version.clone(),
        protocol_notes: protocol_notes.clone(),
    }
    .finalize();
    if !read.complete {
        // Warnings already explain incomplete reads; keep this branch explicit so callers never
        // accidentally treat a truncated/compacted/partial read as complete.
        debug_assert!(!read.is_complete());
    }
    Ok(read)
}
