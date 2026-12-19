use super::{AdapterError, AdapterListResult, AgentAdapter, DeleteError};
use crate::context::AppContext;
use crate::model::{
    fnv1a_64, format_timestamp_seconds_short, sanitize_single_line, Activity, AgentKind,
    DeleteSupport, DeletionScope, SessionRecord,
};
use async_trait::async_trait;
use serde_json::{json, Value};
use std::collections::HashSet;
use std::process::Stdio;
use std::time::Duration;
use tokio::io::{AsyncBufReadExt, AsyncRead, AsyncWrite, AsyncWriteExt, BufReader};
use tokio::process::{Child, Command};

const RPC_TIMEOUT: Duration = Duration::from_secs(25);
const PAGE_LIMIT: usize = 100;
const MAX_PAGES: usize = 200;

#[derive(Debug, Clone)]
pub struct RpcError {
    pub code: Option<i64>,
    pub message: String,
}

impl RpcError {
    fn transport(message: impl Into<String>) -> Self {
        Self {
            code: None,
            message: message.into(),
        }
    }

    pub fn is_method_not_found(&self) -> bool {
        let lower = self.message.to_ascii_lowercase();
        self.code == Some(-32601)
            || lower.contains("method not found")
            || lower.contains("unknown method")
            || lower.contains("unsupported method")
    }
}

impl std::fmt::Display for RpcError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self.code {
            Some(code) => write!(f, "{} (JSON-RPC code {code})", self.message),
            None => f.write_str(&self.message),
        }
    }
}

impl std::error::Error for RpcError {}

/// Minimal newline-delimited JSON-RPC 2.0 client for `codex app-server --stdio`.
pub struct JsonRpcClient {
    reader: BufReader<Box<dyn AsyncRead + Unpin + Send>>,
    writer: Box<dyn AsyncWrite + Unpin + Send>,
    child: Option<Child>,
    next_id: u64,
    timeout: Duration,
}

impl JsonRpcClient {
    pub fn new<R, W>(reader: R, writer: W, timeout: Duration) -> Self
    where
        R: AsyncRead + Unpin + Send + 'static,
        W: AsyncWrite + Unpin + Send + 'static,
    {
        Self {
            reader: BufReader::new(Box::new(reader)),
            writer: Box::new(writer),
            child: None,
            next_id: 1,
            timeout,
        }
    }

    async fn write_message(&mut self, message: &Value) -> Result<(), RpcError> {
        let mut line =
            serde_json::to_vec(message).map_err(|e| RpcError::transport(e.to_string()))?;
        line.push(b'\n');
        let write = async {
            self.writer
                .write_all(&line)
                .await
                .map_err(|e| RpcError::transport(format!("write failed: {e}")))?;
            self.writer
                .flush()
                .await
                .map_err(|e| RpcError::transport(format!("flush failed: {e}")))
        };
        tokio::time::timeout(self.timeout, write)
            .await
            .map_err(|_| RpcError::transport("timed out writing to codex app-server"))?
    }

    pub async fn notify(&mut self, method: &str, params: Option<Value>) -> Result<(), RpcError> {
        let mut message = json!({"jsonrpc": "2.0", "method": method});
        if let Some(params) = params {
            message["params"] = params;
        }
        self.write_message(&message).await
    }

    pub async fn request(&mut self, method: &str, params: Value) -> Result<Value, RpcError> {
        let id = self.next_id;
        self.next_id += 1;
        self.write_message(
            &json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params}),
        )
        .await?;

        loop {
            let mut line = String::new();
            let read = tokio::time::timeout(self.timeout, self.reader.read_line(&mut line))
                .await
                .map_err(|_| {
                    RpcError::transport(format!("timed out waiting for response to {method}"))
                })?
                .map_err(|e| RpcError::transport(format!("read failed: {e}")))?;
            if read == 0 {
                return Err(RpcError::transport(format!(
                    "codex app-server closed its output before responding to {method}"
                )));
            }
            let trimmed = line.trim();
            if trimmed.is_empty() {
                continue;
            }
            let message: Value = match serde_json::from_str(trimmed) {
                Ok(value) => value,
                Err(_) => continue,
            };
            // Ignore notifications.
            if message.get("id").is_none() {
                continue;
            }
            // Decline server-initiated requests instead of leaving the server blocked.
            if message.get("method").is_some() {
                if let Some(server_id) = message.get("id").cloned() {
                    let _ = self
                        .write_message(&json!({
                            "jsonrpc": "2.0",
                            "id": server_id,
                            "error": {"code": -32601, "message": "CleanMyAgent read-only client declined this server-initiated request"}
                        }))
                        .await;
                }
                continue;
            }
            if message.get("id").and_then(Value::as_u64) != Some(id) {
                continue;
            }
            if let Some(error) = message.get("error") {
                return Err(RpcError {
                    code: error.get("code").and_then(Value::as_i64),
                    message: error
                        .get("message")
                        .and_then(Value::as_str)
                        .unwrap_or("codex app-server returned an error")
                        .to_string(),
                });
            }
            return Ok(message.get("result").cloned().unwrap_or(Value::Null));
        }
    }

    pub async fn initialize(&mut self) -> Result<Value, RpcError> {
        let result = self
            .request(
                "initialize",
                json!({
                    "clientInfo": {
                        "name": "cleanmyagent",
                        "title": "CleanMyAgent",
                        "version": env!("CARGO_PKG_VERSION")
                    },
                    "capabilities": null
                }),
            )
            .await?;
        self.notify("initialized", None).await?;
        Ok(result)
    }

    pub async fn close(&mut self) {
        // The piped stdin handle is owned by `writer` (it was taken from the child), so shut
        // the writer down to close the pipe before waiting; otherwise the server never sees EOF.
        let _ = self.writer.shutdown().await;
        // Dropping the piped stdin handle closes the write end so the server observes EOF.
        let writer = std::mem::replace(&mut self.writer, Box::new(tokio::io::sink()));
        drop(writer);
        if let Some(mut child) = self.child.take() {
            match tokio::time::timeout(Duration::from_millis(800), child.wait()).await {
                Ok(_) => {}
                Err(_) => {
                    let _ = child.start_kill();
                    let _ = child.wait().await;
                }
            }
        }
    }

    pub(crate) async fn list_threads_archived(
        &mut self,
        archived: bool,
    ) -> Result<Vec<Value>, RpcError> {
        let mut threads = Vec::new();
        let mut cursor: Option<String> = None;
        for _ in 0..MAX_PAGES {
            let mut params = json!({
                "archived": archived,
                "limit": PAGE_LIMIT,
                "sortKey": "updated_at",
                "sortDirection": "desc"
            });
            if let Some(cursor_value) = &cursor {
                params["cursor"] = Value::String(cursor_value.clone());
            }
            let result = self.request("thread/list", params).await?;
            if let Some(data) = result.get("data").and_then(Value::as_array) {
                threads.extend(data.iter().cloned());
            }
            cursor = result
                .get("nextCursor")
                .and_then(Value::as_str)
                .filter(|value| !value.is_empty())
                .map(str::to_string);
            if cursor.is_none() {
                break;
            }
        }
        Ok(threads)
    }

    pub(crate) async fn loaded_thread_ids(&mut self) -> Result<HashSet<String>, RpcError> {
        let mut ids = HashSet::new();
        let mut cursor: Option<String> = None;
        for _ in 0..MAX_PAGES {
            let mut params = json!({"limit": PAGE_LIMIT});
            if let Some(cursor_value) = &cursor {
                params["cursor"] = Value::String(cursor_value.clone());
            }
            let result = self.request("thread/loaded/list", params).await?;
            if let Some(data) = result.get("data").and_then(Value::as_array) {
                for value in data {
                    if let Some(id) = value.as_str() {
                        ids.insert(id.to_string());
                    }
                }
            }
            cursor = result
                .get("nextCursor")
                .and_then(Value::as_str)
                .filter(|value| !value.is_empty())
                .map(str::to_string);
            if cursor.is_none() {
                break;
            }
        }
        Ok(ids)
    }

    pub(crate) async fn delete_thread(&mut self, thread_id: &str) -> Result<Value, RpcError> {
        self.request("thread/delete", json!({"threadId": thread_id}))
            .await
    }
}

pub struct CodexAdapter {
    ctx: AppContext,
}

impl CodexAdapter {
    pub fn new(ctx: AppContext) -> Self {
        Self { ctx }
    }

    async fn connect(&self) -> Result<JsonRpcClient, AdapterError> {
        connect_codex_app_server(&self.ctx.codex_bin, &self.ctx.codex_home)
            .await
            .map(|(client, _)| client)
    }
}

/// Starts `codex app-server --stdio` with an explicit CODEX_HOME and performs the MCP-style
/// JSON-RPC initialize handshake. Returns the initialized client and initialize result so the
/// caller can verify the server's reported protocol/home.
pub(crate) async fn connect_codex_app_server(
    codex_bin: &str,
    codex_home: &std::path::Path,
) -> Result<(JsonRpcClient, Value), AdapterError> {
    let mut command = Command::new(codex_bin);
    command
        .args(["app-server", "--stdio"])
        .env("CODEX_HOME", codex_home)
        .env("NO_COLOR", "1")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .kill_on_drop(true);
    let mut child = command.spawn().map_err(|error| {
        if error.kind() == std::io::ErrorKind::NotFound {
            AdapterError::Unavailable(format!(
                "Codex CLI `{codex_bin}` was not found. Install Codex or set CLEANMYAGENT_CODEX_BIN. (CODEX_HOME={})",
                codex_home.display()
            ))
        } else {
            AdapterError::Unavailable(format!("could not start codex app-server: {error}"))
        }
    })?;
    let Some(stdout) = child.stdout.take() else {
        let _ = child.start_kill();
        return Err(AdapterError::Unavailable(
            "app-server stdout unavailable".to_string(),
        ));
    };
    let Some(stdin) = child.stdin.take() else {
        let _ = child.start_kill();
        return Err(AdapterError::Unavailable(
            "app-server stdin unavailable".to_string(),
        ));
    };
    let mut client = JsonRpcClient {
        reader: BufReader::new(Box::new(stdout)),
        writer: Box::new(stdin),
        child: Some(child),
        next_id: 1,
        timeout: RPC_TIMEOUT,
    };
    match client.initialize().await {
        Ok(init) => Ok((client, init)),
        Err(error) => {
            client.close().await;
            Err(AdapterError::Unavailable(format!(
                "codex app-server initialize failed: {error}. CODEX_HOME={}",
                codex_home.display()
            )))
        }
    }
}

fn thread_activity(
    thread: &Value,
    id: &str,
    loaded: Option<&HashSet<String>>,
) -> (Activity, Option<String>) {
    let status = thread.get("status");
    let status_type = status
        .and_then(|value| value.get("type"))
        .and_then(Value::as_str)
        .unwrap_or("");
    match status_type {
        "active" => {
            let flags = status
                .and_then(|value| value.get("activeFlags"))
                .and_then(Value::as_array)
                .map(|items| {
                    items
                        .iter()
                        .filter_map(Value::as_str)
                        .collect::<Vec<_>>()
                        .join(", ")
                })
                .unwrap_or_default();
            let detail = if flags.is_empty() {
                "app-server reports the thread is active".to_string()
            } else {
                format!("app-server reports the thread is active ({flags})")
            };
            (Activity::Running, Some(detail))
        }
        "idle" => (
            Activity::Idle,
            Some("app-server reports the thread is idle".to_string()),
        ),
        "notLoaded" => match loaded {
            Some(ids) if ids.contains(id) => (
                Activity::Unknown,
                Some(
                    "app-server lists the thread as loaded but its status says notLoaded"
                        .to_string(),
                ),
            ),
            Some(_) => (
                Activity::Idle,
                Some("not loaded in any app-server runtime".to_string()),
            ),
            None => (
                Activity::Unknown,
                Some("not loaded, and thread/loaded/list could not be queried".to_string()),
            ),
        },
        "systemError" => (
            Activity::Unknown,
            Some("app-server reports systemError for this thread".to_string()),
        ),
        other => (
            Activity::Unknown,
            Some(if other.is_empty() {
                "app-server did not report a runtime status".to_string()
            } else {
                format!("unrecognized app-server status '{other}'")
            }),
        ),
    }
}

fn clean_title(text: &str) -> String {
    sanitize_single_line(text)
}

fn truncate_summary(text: &str, max_chars: usize) -> String {
    let cleaned = clean_title(text);
    if cleaned.chars().count() <= max_chars {
        cleaned
    } else {
        let mut out: String = cleaned.chars().take(max_chars.saturating_sub(1)).collect();
        out.push('…');
        out
    }
}

/// Converts one `thread/list` entry into our normalized preview record.
pub(crate) fn session_from_thread(
    thread: &Value,
    archived: bool,
    profile: &str,
    loaded: Option<&HashSet<String>>,
) -> Result<SessionRecord, String> {
    let id = thread
        .get("id")
        .and_then(Value::as_str)
        .filter(|id| !id.trim().is_empty())
        .ok_or_else(|| "thread/list returned an entry without an id".to_string())?
        .to_string();
    let name = thread
        .get("name")
        .and_then(Value::as_str)
        .map(clean_title)
        .unwrap_or_default();
    let preview_raw = thread
        .get("preview")
        .and_then(Value::as_str)
        .map(clean_title)
        .unwrap_or_default();
    let preview = if preview_raw.is_empty() {
        None
    } else {
        Some(preview_raw.clone())
    };
    let summary = if !name.is_empty() {
        name
    } else if !preview_raw.is_empty() {
        truncate_summary(&preview_raw, 180)
    } else {
        "Untitled Codex thread".to_string()
    };
    let cwd = thread
        .get("cwd")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);
    let created_at_ms = thread
        .get("createdAt")
        .and_then(Value::as_i64)
        .map(|s| s.saturating_mul(1000));
    let updated_at_ms = thread
        .get("updatedAt")
        .and_then(Value::as_i64)
        .map(|s| s.saturating_mul(1000));
    let (activity, activity_detail) = thread_activity(thread, &id, loaded);
    let mut record = SessionRecord {
        agent: AgentKind::Codex,
        id,
        summary,
        preview,
        profile: profile.to_string(),
        project: cwd,
        created_at_ms,
        updated_at_ms,
        size_bytes: None,
        archived,
        activity,
        activity_detail,
        delete_support: DeleteSupport::Supported,
        deletion_scope: DeletionScope::LocalAgentData,
        removes_child_sessions: true,
        deletion_note: None,
        local_summary: None,
        summary_model: None,
    };
    // `local_summary` stays empty until an AI synopsis is applied; the AI prompt context
    // is derived from the summary/preview fields.
    let _ = &mut record;
    Ok(record)
}

fn thread_path(thread: &Value) -> Option<String> {
    thread
        .get("path")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|path| !path.is_empty())
        .map(str::to_string)
}

#[async_trait]
impl AgentAdapter for CodexAdapter {
    fn agent(&self) -> AgentKind {
        AgentKind::Codex
    }

    async fn list(&self) -> Result<AdapterListResult, AdapterError> {
        let mut client = self.connect().await?;
        let non_archived = client.list_threads_archived(false).await;
        let archived = client.list_threads_archived(true).await;
        let loaded = client.loaded_thread_ids().await.ok();
        client.close().await;

        let non_archived = non_archived.map_err(|error| {
            AdapterError::Failed(format!(
                "codex app-server thread/list failed (CODEX_HOME={}): {error}",
                self.ctx.codex_home.display()
            ))
        })?;
        let archived = archived.map_err(|error| {
            AdapterError::Failed(format!(
                "codex app-server archived thread/list failed (CODEX_HOME={}): {error}",
                self.ctx.codex_home.display()
            ))
        })?;

        let mut sessions = Vec::new();
        let mut issues = Vec::new();
        let mut seen = HashSet::new();
        for (threads, is_archived) in [(non_archived, false), (archived, true)] {
            for thread in threads {
                match session_from_thread(
                    &thread,
                    is_archived,
                    &self.ctx.codex_profile,
                    loaded.as_ref(),
                ) {
                    Ok(mut session) => {
                        if !seen.insert(session.id.clone()) {
                            continue;
                        }
                        if let Some(path) = thread_path(&thread) {
                            // Read-only metadata lookup for the size the official listing does not
                            // expose. No transcript content is read or modified.
                            if let Ok(metadata) = std::fs::metadata(&path) {
                                if metadata.is_file() {
                                    session.size_bytes = Some(metadata.len());
                                }
                            }
                        }
                        sessions.push(session);
                    }
                    Err(issue) => issues.push(issue),
                }
            }
        }
        sessions.sort_by(|a, b| {
            b.updated_at_ms
                .cmp(&a.updated_at_ms)
                .then_with(|| a.id.cmp(&b.id))
        });
        let mut result = AdapterListResult::empty(Some(self.ctx.codex_source()), None);
        result.sessions = sessions;
        result.issues = issues;
        result.message = Some(format!(
            "CODEX_HOME={} · profile {}",
            self.ctx.codex_home.display(),
            self.ctx.codex_profile
        ));
        Ok(result)
    }

    async fn delete(&self, session: &SessionRecord) -> Result<(), DeleteError> {
        let mut client = self
            .connect()
            .await
            .map_err(|error| DeleteError::Failed(error.to_string()))?;
        let outcome = client.delete_thread(&session.id).await;
        client.close().await;
        match outcome {
            Ok(_) => Ok(()),
            Err(error) if error.is_method_not_found() => Err(DeleteError::Unsupported(format!(
                "this Codex app-server does not implement thread/delete ({error})"
            ))),
            Err(error) => Err(DeleteError::Failed(format!(
                "codex app-server thread/delete failed for {}: {error}",
                session.id
            ))),
        }
    }
}

pub fn format_preview_timestamp(session: &SessionRecord) -> String {
    format_timestamp_seconds_short(session.updated_at_ms.unwrap_or(0) / 1000)
}

pub fn session_fingerprint_for_log(session: &SessionRecord) -> String {
    fnv1a_64(format!("{}:{}", session.agent, session.id).as_bytes())
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::duplex;

    fn initialized_thread() -> Value {
        json!({
            "id": "11111111-1111-4111-8111-111111111111",
            "sessionId": "11111111-1111-4111-8111-111111111111",
            "name": "Fix authentication redirect",
            "preview": "Users get stuck in a redirect loop",
            "cwd": "/tmp/demo/auth",
            "createdAt": 1797415200i64,
            "updatedAt": 1797415500i64,
            "status": {"type": "notLoaded"},
            "path": null,
            "ephemeral": false,
            "cliVersion": "0.179.0",
            "modelProvider": "openai",
            "projectId": null,
            "source": "cli"
        })
    }

    #[test]
    fn maps_thread_fields_and_activity() {
        let loaded = HashSet::new();
        let session =
            session_from_thread(&initialized_thread(), false, "default", Some(&loaded)).unwrap();
        assert_eq!(session.id, "11111111-1111-4111-8111-111111111111");
        assert_eq!(session.summary, "Fix authentication redirect");
        assert_eq!(session.project.as_deref(), Some("/tmp/demo/auth"));
        assert_eq!(session.updated_at_ms, Some(1_797_415_500_000));
        assert_eq!(session.activity, Activity::Idle);
        assert!(session.removes_child_sessions);
        assert_eq!(session.deletion_scope, DeletionScope::LocalAgentData);

        let active = json!({
            "id": "t-active",
            "preview": "Running turn",
            "status": {"type": "active", "activeFlags": ["waitingOnApproval"]},
            "cwd": "/tmp"
        });
        let session = session_from_thread(&active, false, "default", Some(&loaded)).unwrap();
        assert_eq!(session.activity, Activity::Running);
        assert!(session
            .activity_detail
            .unwrap()
            .contains("waitingOnApproval"));

        let not_loaded_without_probe =
            session_from_thread(&initialized_thread(), false, "default", None).unwrap();
        assert_eq!(not_loaded_without_probe.activity, Activity::Unknown);

        let system_error =
            json!({"id": "t-err", "preview": "", "status": {"type": "systemError"}, "cwd": "/tmp"});
        let session =
            session_from_thread(&system_error, true, "codex-openrouter", Some(&loaded)).unwrap();
        assert_eq!(session.activity, Activity::Unknown);
        assert!(session.archived);
        assert_eq!(session.profile, "codex-openrouter");
        assert_eq!(session.summary, "Untitled Codex thread");
    }

    /// Simulates `codex app-server` over an in-memory duplex stream. Only mock data is used.
    #[tokio::test]
    async fn jsonrpc_client_lists_archived_and_deletes() {
        let (client_stream, server_stream) = duplex(64 * 1024);
        let (client_read, client_write) = tokio::io::split(client_stream);
        let (server_read, mut server_write) = tokio::io::split(server_stream);
        let mut server_reader = BufReader::new(server_read);
        let server = tokio::spawn(async move {
            let mut deleted = Vec::new();
            loop {
                let mut line = String::new();
                if server_reader.read_line(&mut line).await.unwrap_or(0) == 0 {
                    break;
                }
                let message: Value = serde_json::from_str(line.trim()).unwrap();
                let method = message.get("method").and_then(Value::as_str).unwrap_or("");
                let id = message.get("id").cloned();
                let response = match method {
                    "initialize" => Some(
                        json!({"id": id, "result": {"codexHome": "/tmp/mock", "userAgent": "mock"}}),
                    ),
                    "thread/list" => {
                        let archived = message["params"]["archived"].as_bool().unwrap_or(false);
                        let data = if archived {
                            vec![
                                json!({"id": "arch-1", "preview": "Old archived chat", "cwd": "/tmp/a", "status": {"type": "idle"}}),
                            ]
                        } else {
                            vec![
                                initialized_thread(),
                                json!({"id": "run-1", "name": "Running thread", "preview": "", "cwd": "/tmp/b", "status": {"type": "active", "activeFlags": []}}),
                            ]
                        };
                        Some(json!({"id": id, "result": {"data": data, "nextCursor": null}}))
                    }
                    "thread/loaded/list" => {
                        Some(json!({"id": id, "result": {"data": [], "nextCursor": null}}))
                    }
                    "thread/delete" => {
                        let thread_id = message["params"]["threadId"]
                            .as_str()
                            .unwrap_or("")
                            .to_string();
                        if thread_id == "unsupported" {
                            Some(
                                json!({"id": id, "error": {"code": -32601, "message": "Method not found"}}),
                            )
                        } else {
                            deleted.push(thread_id);
                            Some(json!({"id": id, "result": {}}))
                        }
                    }
                    "initialized" => None,
                    _ => Some(
                        json!({"id": id, "error": {"code": -32601, "message": "Method not found"}}),
                    ),
                };
                if let Some(response) = response {
                    server_write
                        .write_all(format!("{}\n", response).as_bytes())
                        .await
                        .unwrap();
                }
            }
            deleted
        });

        let mut client = JsonRpcClient::new(client_read, client_write, Duration::from_secs(5));
        client.initialize().await.unwrap();
        let non_arch = client.list_threads_archived(false).await.unwrap();
        let arch = client.list_threads_archived(true).await.unwrap();
        assert_eq!(non_arch.len(), 2);
        assert_eq!(arch.len(), 1);
        client.delete_thread("t-1").await.unwrap();
        let error = client.delete_thread("unsupported").await.unwrap_err();
        assert!(error.is_method_not_found());
        client.close().await;
        // Dropping the client closes the in-memory writer, which lets the mock server finish.
        drop(client);
        let deleted = server.await.unwrap();
        assert_eq!(deleted, vec!["t-1".to_string()]);
    }
}
