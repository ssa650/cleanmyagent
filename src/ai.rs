use crate::context::{ai_config_path, ai_credentials_path, ai_summary_cache_path, AppContext};
use crate::model::{now_ms, truncate_display, PreviewReport, SessionRecord};
use crate::process::{run_command, CommandOptions, ProcError};
use reqwest::header::{HeaderMap, HeaderValue, AUTHORIZATION, CONTENT_TYPE};
use reqwest::{Client, Method};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::fs;
use std::path::Path;
use std::time::Duration;
use uuid::Uuid;

pub const SUMMARY_SYSTEM_PROMPT: &str = "You write ultra-concise synopses of AI coding-assistant conversations for a local storage-cleaning app. In one or two plain-text sentences of at most 220 characters, describe what the user was working on, the key technologies, and the outcome. Use the language of the conversation. Do not use markdown, bullets, quotes, labels, or prefixes. Only state details supported by the context; if it is unclear, describe what the user asked for.";

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize, PartialOrd, Ord)]
pub enum AiProviderId {
    #[serde(rename = "openrouter")]
    OpenRouter,
    #[serde(rename = "openai")]
    OpenAi,
    #[serde(rename = "anthropic")]
    Anthropic,
    #[serde(rename = "codex")]
    Codex,
    #[serde(rename = "claude-code")]
    ClaudeCode,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ProviderKind {
    Api,
    Cli,
}

pub struct ProviderMeta {
    pub id: AiProviderId,
    pub name: &'static str,
    pub short_name: &'static str,
    pub kind: ProviderKind,
    pub description: &'static str,
    pub env_var: Option<&'static str>,
    pub default_base_url: Option<&'static str>,
    pub key_hint: &'static str,
}

impl AiProviderId {
    pub const ALL: [AiProviderId; 5] = [
        AiProviderId::OpenRouter,
        AiProviderId::OpenAi,
        AiProviderId::Anthropic,
        AiProviderId::Codex,
        AiProviderId::ClaudeCode,
    ];

    pub fn meta(self) -> ProviderMeta {
        match self {
            AiProviderId::OpenRouter => ProviderMeta {
                id: self,
                name: "OpenRouter API",
                short_name: "OpenRouter",
                kind: ProviderKind::Api,
                description: "One API key, hundreds of models. Pick any model after connecting.",
                env_var: Some("OPENROUTER_API_KEY"),
                default_base_url: Some("https://openrouter.ai/api/v1"),
                key_hint: "sk-or-v1-…",
            },
            AiProviderId::OpenAi => ProviderMeta {
                id: self,
                name: "OpenAI API",
                short_name: "OpenAI",
                kind: ProviderKind::Api,
                description: "Use a platform API key from platform.openai.com.",
                env_var: Some("OPENAI_API_KEY"),
                default_base_url: Some("https://api.openai.com/v1"),
                key_hint: "sk-…",
            },
            AiProviderId::Anthropic => ProviderMeta {
                id: self,
                name: "Anthropic API",
                short_name: "Anthropic",
                kind: ProviderKind::Api,
                description: "Use an Anthropic API key and pick a Claude model.",
                env_var: Some("ANTHROPIC_API_KEY"),
                default_base_url: Some("https://api.anthropic.com/v1"),
                key_hint: "sk-ant-…",
            },
            AiProviderId::Codex => ProviderMeta {
                id: self,
                name: "OpenAI Codex",
                short_name: "Codex",
                kind: ProviderKind::Cli,
                description: "Use your existing Codex CLI / ChatGPT login. Runs ephemerally.",
                env_var: None,
                default_base_url: None,
                key_hint: "",
            },
            AiProviderId::ClaudeCode => ProviderMeta {
                id: self,
                name: "Claude Code",
                short_name: "Claude Code",
                kind: ProviderKind::Cli,
                description:
                    "Use your existing Claude Code CLI login. Runs without saving a session.",
                env_var: None,
                default_base_url: None,
                key_hint: "",
            },
        }
    }

    pub fn is_api(self) -> bool {
        self.meta().kind == ProviderKind::Api
    }

    pub fn slug(self) -> &'static str {
        match self {
            AiProviderId::OpenRouter => "openrouter",
            AiProviderId::OpenAi => "openai",
            AiProviderId::Anthropic => "anthropic",
            AiProviderId::Codex => "codex",
            AiProviderId::ClaudeCode => "claude-code",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AiConnection {
    pub id: String,
    pub provider: AiProviderId,
    #[serde(default)]
    pub model: String,
    #[serde(
        default,
        rename = "modelLabel",
        skip_serializing_if = "Option::is_none"
    )]
    pub model_label: Option<String>,
    #[serde(default, rename = "authMode")]
    pub auth_mode: AuthMode,
    #[serde(default, rename = "envVar", skip_serializing_if = "Option::is_none")]
    pub env_var: Option<String>,
    #[serde(default, rename = "baseUrl", skip_serializing_if = "Option::is_none")]
    pub base_url: Option<String>,
    #[serde(default, rename = "createdAt")]
    pub created_at: i64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum AuthMode {
    #[default]
    Stored,
    Env,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct AiConfig {
    #[serde(default = "default_version")]
    pub version: u32,
    #[serde(default)]
    pub connections: Vec<AiConnection>,
    #[serde(default, rename = "activeId", skip_serializing_if = "Option::is_none")]
    pub active_id: Option<String>,
    #[serde(default, rename = "consentedConnectionIds")]
    pub consented_connection_ids: Vec<String>,
}

fn default_version() -> u32 {
    1
}

impl Default for AiConfig {
    fn default() -> Self {
        Self {
            version: 1,
            connections: Vec::new(),
            active_id: None,
            consented_connection_ids: Vec::new(),
        }
    }
}

impl AiConfig {
    pub fn active(&self) -> Option<&AiConnection> {
        self.active_id
            .as_ref()
            .and_then(|id| {
                self.connections
                    .iter()
                    .find(|connection| &connection.id == id)
            })
            .or_else(|| self.connections.first())
    }

    pub fn is_consented(&self, connection_id: &str) -> bool {
        self.consented_connection_ids
            .iter()
            .any(|id| id == connection_id)
    }
}

fn write_private_file(path: &Path, content: &str) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)
            .map_err(|error| format!("could not create {}: {error}", parent.display()))?;
    }
    fs::write(path, content)
        .map_err(|error| format!("could not write {}: {error}", path.display()))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = fs::set_permissions(path, fs::Permissions::from_mode(0o600));
    }
    Ok(())
}

pub fn load_config() -> AiConfig {
    match fs::read_to_string(ai_config_path()) {
        Ok(text) => serde_json::from_str::<AiConfig>(&text).unwrap_or_default(),
        Err(_) => AiConfig::default(),
    }
}

pub fn save_config(config: &AiConfig) -> Result<(), String> {
    let text = serde_json::to_string_pretty(config).map_err(|error| error.to_string())?;
    write_private_file(&ai_config_path(), &text)
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
struct CredentialsFile {
    #[serde(default = "default_version")]
    version: u32,
    #[serde(default)]
    keys: HashMap<String, String>,
}

fn load_credentials() -> CredentialsFile {
    fs::read_to_string(ai_credentials_path())
        .ok()
        .and_then(|text| serde_json::from_str::<CredentialsFile>(&text).ok())
        .unwrap_or_default()
}

fn save_credentials(file: &CredentialsFile) -> Result<(), String> {
    let text = serde_json::to_string_pretty(file).map_err(|error| error.to_string())?;
    write_private_file(&ai_credentials_path(), &text)
}

pub fn set_credential(connection_id: &str, secret: &str) -> Result<(), String> {
    let mut file = load_credentials();
    file.version = 1;
    file.keys
        .insert(connection_id.to_string(), secret.to_string());
    save_credentials(&file)
}

pub fn get_credential(connection_id: &str) -> Option<String> {
    load_credentials().keys.remove(connection_id)
}

pub fn delete_credential(connection_id: &str) -> Result<(), String> {
    let mut file = load_credentials();
    file.version = 1;
    if file.keys.remove(connection_id).is_some() {
        save_credentials(&file)?;
    }
    Ok(())
}

pub fn resolve_secret(connection: &AiConnection) -> Option<String> {
    match connection.auth_mode {
        AuthMode::Env => {
            let key = connection
                .env_var
                .as_deref()
                .or(connection.provider.meta().env_var)?;
            std::env::var(key).ok().filter(|value| !value.is_empty())
        }
        AuthMode::Stored => get_credential(&connection.id).filter(|value| !value.is_empty()),
    }
}

pub fn connection_display_name(connection: &AiConnection) -> String {
    let meta = connection.provider.meta();
    let model = connection
        .model_label
        .as_deref()
        .filter(|label| !label.is_empty())
        .unwrap_or(if connection.model.is_empty() {
            "CLI default"
        } else {
            &connection.model
        });
    format!("{} · {}", meta.short_name, model)
}

pub fn endpoint_label(connection: &AiConnection) -> String {
    match connection.provider {
        AiProviderId::Codex => "OpenAI Codex CLI (ChatGPT login)".to_string(),
        AiProviderId::ClaudeCode => "Claude Code CLI (existing login)".to_string(),
        provider => {
            let base = api_base(provider, connection.base_url.as_deref());
            reqwest::Url::parse(&base)
                .ok()
                .and_then(|url| url.host_str().map(str::to_string))
                .unwrap_or(base)
        }
    }
}

#[derive(Clone, Debug, Default)]
pub struct ConnectOptions {
    pub model: String,
    pub model_label: Option<String>,
    pub auth_mode: AuthMode,
    pub secret: Option<String>,
    pub env_var: Option<String>,
    pub base_url: Option<String>,
}

pub fn connect_provider(
    provider: AiProviderId,
    options: ConnectOptions,
) -> Result<(AiConfig, AiConnection), String> {
    let mut config = load_config();
    let meta = provider.meta();
    let model_key = if options.model.is_empty() {
        "default"
    } else {
        options.model.as_str()
    };
    let id = format!("{}:{}", provider.slug(), model_key);
    let connection = AiConnection {
        id: id.clone(),
        provider,
        model: options.model.clone(),
        model_label: options.model_label.clone(),
        auth_mode: options.auth_mode,
        env_var: if options.auth_mode == AuthMode::Env {
            options
                .env_var
                .clone()
                .or_else(|| meta.env_var.map(str::to_string))
        } else {
            None
        },
        base_url: options.base_url.clone(),
        created_at: now_ms(),
    };
    if let Some(existing) = config.connections.iter_mut().find(|item| item.id == id) {
        *existing = connection.clone();
    } else {
        config.connections.push(connection.clone());
    }
    config.version = 1;
    config.active_id = Some(id.clone());
    save_config(&config)?;
    match options.auth_mode {
        AuthMode::Stored => {
            if let Some(secret) = options
                .secret
                .as_deref()
                .filter(|secret| !secret.is_empty())
            {
                set_credential(&id, secret)?;
            }
        }
        AuthMode::Env => {
            delete_credential(&id)?;
        }
    }
    Ok((config, connection))
}

pub fn set_active_connection(id: &str) -> Result<AiConfig, String> {
    let mut config = load_config();
    if config
        .connections
        .iter()
        .any(|connection| connection.id == id)
    {
        config.active_id = Some(id.to_string());
        save_config(&config)?;
    }
    Ok(config)
}

pub fn remove_connection(id: &str) -> Result<AiConfig, String> {
    let mut config = load_config();
    config.connections.retain(|connection| connection.id != id);
    config
        .consented_connection_ids
        .retain(|connection_id| connection_id != id);
    if config.active_id.as_deref() == Some(id) {
        config.active_id = config
            .connections
            .first()
            .map(|connection| connection.id.clone());
    }
    save_config(&config)?;
    delete_credential(id)?;
    Ok(config)
}

pub fn mark_consented(connection_id: &str) -> Result<AiConfig, String> {
    let mut config = load_config();
    if !config.is_consented(connection_id) {
        config
            .consented_connection_ids
            .push(connection_id.to_string());
        save_config(&config)?;
    }
    Ok(config)
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ModelOption {
    pub id: String,
    pub label: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
}

#[derive(Clone, Debug)]
pub struct CliCheck {
    pub ok: bool,
    pub detail: String,
}

#[derive(Clone, Debug)]
pub struct GeneratedSummary {
    pub text: String,
    pub provider: AiProviderId,
    pub model: String,
}

fn env_base_override(provider: AiProviderId) -> Option<String> {
    let key = match provider {
        AiProviderId::OpenRouter => "CLEANMYAGENT_OPENROUTER_BASE_URL",
        AiProviderId::OpenAi => "CLEANMYAGENT_OPENAI_BASE_URL",
        AiProviderId::Anthropic => "CLEANMYAGENT_ANTHROPIC_BASE_URL",
        _ => return None,
    };
    std::env::var(key)
        .ok()
        .map(|value| value.trim().trim_end_matches('/').to_string())
        .filter(|v| !v.is_empty())
}

fn api_base(provider: AiProviderId, override_url: Option<&str>) -> String {
    override_url
        .map(str::to_string)
        .or_else(|| env_base_override(provider))
        .or_else(|| provider.meta().default_base_url.map(str::to_string))
        .unwrap_or_default()
        .trim_end_matches('/')
        .to_string()
}

fn read_api_error(body: &str) -> String {
    let trimmed = body.trim();
    if let Ok(value) = serde_json::from_str::<Value>(trimmed) {
        if let Some(message) = value.pointer("/error/message").and_then(Value::as_str) {
            return message.to_string();
        }
        if let Some(message) = value.get("error").and_then(Value::as_str) {
            return message.to_string();
        }
        if let Some(message) = value.get("message").and_then(Value::as_str) {
            return message.to_string();
        }
    }
    trimmed.chars().take(240).collect()
}

fn friendly_http_error(status: u16, body: &str, provider_name: &str) -> String {
    let detail = read_api_error(body)
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    match status {
        401 => format!("{provider_name} rejected the API key (401). Reconnect in /connect."),
        403 => format!(
            "{provider_name} denied access (403){}",
            if detail.is_empty() {
                ".".into()
            } else {
                format!(": {detail}")
            }
        ),
        404 => format!(
            "{provider_name} returned not found (404){} Check the selected model.",
            if detail.is_empty() {
                ".".into()
            } else {
                format!(": {detail}")
            }
        ),
        429 => format!(
            "{provider_name} rate limit or quota exceeded (429){}",
            if detail.is_empty() {
                ".".into()
            } else {
                format!(": {detail}")
            }
        ),
        code if code >= 500 => format!(
            "{provider_name} is unavailable right now ({code}){}",
            if detail.is_empty() {
                ".".into()
            } else {
                format!(": {detail}")
            }
        ),
        code => format!(
            "{provider_name} request failed ({code}){}",
            if detail.is_empty() {
                ".".into()
            } else {
                format!(": {detail}")
            }
        ),
    }
}

struct HttpRequest<'a> {
    method: Method,
    url: String,
    headers: Vec<(&'static str, String)>,
    body: Option<Value>,
    provider_name: &'a str,
    timeout: Duration,
}

async fn http_json(request: HttpRequest<'_>) -> Result<Value, String> {
    let client = Client::builder()
        .build()
        .map_err(|error| format!("HTTP client error: {error}"))?;
    let mut headers = HeaderMap::new();
    for (key, value) in &request.headers {
        let header_name = reqwest::header::HeaderName::from_bytes(key.as_bytes())
            .map_err(|error| error.to_string())?;
        let header_value =
            HeaderValue::from_str(value).map_err(|_| "invalid header value".to_string())?;
        headers.insert(header_name, header_value);
    }
    let method = request.method.clone();
    let mut builder = client
        .request(method, &request.url)
        .headers(headers)
        .timeout(request.timeout);
    if let Some(body) = &request.body {
        builder = builder.header(CONTENT_TYPE, "application/json").json(body);
    }
    let response = builder.send().await.map_err(|error| {
        if error.is_timeout() {
            format!("{} request timed out.", request.provider_name)
        } else {
            format!("Could not reach {}: {error}", request.provider_name)
        }
    })?;
    let status = response.status().as_u16();
    let text = response.text().await.unwrap_or_default();
    if !(200..300).contains(&status) {
        return Err(friendly_http_error(status, &text, request.provider_name));
    }
    if text.trim().is_empty() {
        return Ok(Value::Null);
    }
    serde_json::from_str(&text)
        .map_err(|_| format!("{} returned an invalid response.", request.provider_name))
}

fn auth_header(secret: &str) -> String {
    format!("Bearer {secret}")
}

fn openrouter_rank(id: &str) -> usize {
    const PREFIXES: [(&str, usize); 8] = [
        ("anthropic/", 0),
        ("openai/", 1),
        ("google/", 2),
        ("x-ai/", 3),
        ("deepseek/", 4),
        ("meta-llama/", 5),
        ("mistralai/", 6),
        ("qwen/", 7),
    ];
    PREFIXES
        .iter()
        .find(|(prefix, _)| id.starts_with(prefix))
        .map(|(_, rank)| *rank)
        .unwrap_or(50)
}

fn format_context(tokens: Option<u64>) -> Option<String> {
    let tokens = tokens.filter(|value| *value > 0)?;
    if tokens >= 1_000_000 {
        let value = tokens as f64 / 1_000_000.0;
        Some(format!("{}M ctx", format_trim(value)))
    } else {
        Some(format!("{}k ctx", tokens / 1000))
    }
}

fn format_trim(value: f64) -> String {
    let mut text = format!("{value:.1}");
    if text.ends_with(".0") {
        text.truncate(text.len() - 2);
    }
    text
}

fn format_price(prompt_price: Option<&Value>) -> Option<String> {
    let raw = prompt_price?;
    let number = raw
        .as_f64()
        .or_else(|| raw.as_str().and_then(|s| s.parse::<f64>().ok()))?;
    let per_million = number * 1_000_000.0;
    if per_million <= 0.0 {
        Some("free".to_string())
    } else if per_million < 0.01 {
        Some(format!("${per_million:.3}/M in"))
    } else if per_million < 10.0 {
        Some(format!("${per_million:.2}/M in"))
    } else {
        Some(format!("${per_million:.0}/M in"))
    }
}

fn is_chat_model_id(id: &str) -> bool {
    let lower = id.to_ascii_lowercase();
    let prefix_ok = lower.starts_with("gpt-")
        || lower.starts_with("chatgpt-")
        || lower.starts_with("codex-")
        || (lower.starts_with('o')
            && lower
                .chars()
                .nth(1)
                .map(|c| c.is_ascii_digit())
                .unwrap_or(false));
    if !prefix_ok {
        return false;
    }
    const EXCLUDED: [&str; 12] = [
        "embedding",
        "tts",
        "whisper",
        "transcribe",
        "realtime",
        "audio",
        "image",
        "dall",
        "moderation",
        "sora",
        "computer-use",
        "deep-research",
    ];
    !EXCLUDED.iter().any(|word| lower.contains(word))
}

pub async fn fetch_api_models(
    provider: AiProviderId,
    secret: &str,
    base_override: Option<&str>,
) -> Result<Vec<ModelOption>, String> {
    let meta = provider.meta();
    let base = api_base(provider, base_override);
    match provider {
        AiProviderId::OpenRouter => {
            let key_check = http_json(HttpRequest {
                method: Method::GET,
                url: format!("{base}/key"),
                headers: vec![
                    (AUTHORIZATION.as_str(), auth_header(secret)),
                    ("X-Title", "CleanMyAgent".to_string()),
                ],
                body: None,
                provider_name: meta.name,
                timeout: Duration::from_secs(30),
            })
            .await;
            if let Err(error) = key_check {
                if !error.contains("(404)") {
                    return Err(error);
                }
            }
            let payload = http_json(HttpRequest {
                method: Method::GET,
                url: format!("{base}/models"),
                headers: vec![
                    (AUTHORIZATION.as_str(), auth_header(secret)),
                    ("X-Title", "CleanMyAgent".to_string()),
                ],
                body: None,
                provider_name: meta.name,
                timeout: Duration::from_secs(30),
            })
            .await?;
            let list = payload
                .get("data")
                .and_then(Value::as_array)
                .cloned()
                .unwrap_or_default();
            let mut models: Vec<ModelOption> = list
                .iter()
                .filter_map(|item| {
                    let id = item.get("id").and_then(Value::as_str)?.to_string();
                    let context = item.get("context_length").and_then(Value::as_u64);
                    let price = item.pointer("/pricing/prompt");
                    let name = item
                        .get("name")
                        .and_then(Value::as_str)
                        .filter(|name| *name != id)
                        .unwrap_or("");
                    let details: Vec<String> = [
                        (!name.is_empty()).then(|| name.to_string()),
                        format_context(context),
                        format_price(price),
                    ]
                    .into_iter()
                    .flatten()
                    .collect();
                    Some(ModelOption {
                        id: id.clone(),
                        label: id,
                        description: (!details.is_empty()).then(|| details.join(" · ")),
                    })
                })
                .collect();
            models.sort_by(|a, b| {
                openrouter_rank(&a.id)
                    .cmp(&openrouter_rank(&b.id))
                    .then_with(|| a.id.cmp(&b.id))
            });
            if models.is_empty() {
                return Err("OpenRouter returned no models for this key.".to_string());
            }
            Ok(models)
        }
        AiProviderId::OpenAi => {
            let payload = http_json(HttpRequest {
                method: Method::GET,
                url: format!("{base}/models"),
                headers: vec![(AUTHORIZATION.as_str(), auth_header(secret))],
                body: None,
                provider_name: meta.name,
                timeout: Duration::from_secs(30),
            })
            .await?;
            let mut ids: Vec<String> = payload
                .get("data")
                .and_then(Value::as_array)
                .map(|items| {
                    items
                        .iter()
                        .filter_map(|item| item.get("id").and_then(Value::as_str))
                        .filter(|id| is_chat_model_id(id))
                        .map(str::to_string)
                        .collect()
                })
                .unwrap_or_default();
            if ids.is_empty() {
                return Err("No chat models were returned for this OpenAI key.".to_string());
            }
            ids.sort_by(|a, b| b.cmp(a));
            Ok(ids
                .into_iter()
                .map(|id| ModelOption {
                    label: id.clone(),
                    id,
                    description: None,
                })
                .collect())
        }
        AiProviderId::Anthropic => {
            let payload = http_json(HttpRequest {
                method: Method::GET,
                url: format!("{base}/models?limit=1000"),
                headers: vec![
                    ("x-api-key", secret.to_string()),
                    ("anthropic-version", "2023-06-01".to_string()),
                ],
                body: None,
                provider_name: meta.name,
                timeout: Duration::from_secs(30),
            })
            .await?;
            let models: Vec<ModelOption> = payload
                .get("data")
                .and_then(Value::as_array)
                .map(|items| {
                    items
                        .iter()
                        .filter_map(|item| {
                            let id = item.get("id").and_then(Value::as_str)?.to_string();
                            let label = item
                                .get("display_name")
                                .and_then(Value::as_str)
                                .filter(|value| !value.is_empty())
                                .unwrap_or(&id)
                                .to_string();
                            let description = (label != id).then(|| id.clone());
                            Some(ModelOption {
                                id,
                                label,
                                description,
                            })
                        })
                        .collect()
                })
                .unwrap_or_default();
            if models.is_empty() {
                return Err("Anthropic returned no models for this key.".to_string());
            }
            Ok(models)
        }
        _ => Err("model listing is only available for API providers".to_string()),
    }
}

fn clean_cli_env(options: CommandOptions) -> CommandOptions {
    options.with_env("NO_COLOR", "1").with_env("TERM", "dumb")
}

pub async fn check_codex_cli(ctx: &AppContext) -> CliCheck {
    let args = vec!["login".to_string(), "status".to_string()];
    let options = clean_cli_env(CommandOptions::default())
        .with_timeout(Duration::from_secs(8))
        .with_env("CODEX_HOME", ctx.codex_home.to_string_lossy().to_string());
    match run_command(&ctx.codex_bin, &args, &options).await {
        Ok(output) if output.success => CliCheck {
            ok: true,
            detail: output
                .stdout
                .lines()
                .next()
                .unwrap_or("Logged in")
                .trim()
                .to_string(),
        },
        Ok(output) => {
            let text = output.combined().to_ascii_lowercase();
            if text.contains("not logged in") || text.contains("login") {
                CliCheck { ok: false, detail: "Codex CLI is not logged in. Run `codex login` (or `codex login --device-auth`), then retry.".to_string() }
            } else {
                CliCheck {
                    ok: false,
                    detail: format!("Codex CLI status failed: {}", output.one_line_error()),
                }
            }
        }
        Err(ProcError::NotFound(_)) => CliCheck {
            ok: false,
            detail: "Codex CLI was not found on PATH. Set CLEANMYAGENT_CODEX_BIN or install Codex."
                .to_string(),
        },
        Err(error) => CliCheck {
            ok: false,
            detail: error.to_string(),
        },
    }
}

async fn codex_config_model(ctx: &AppContext) -> Option<String> {
    let text = fs::read_to_string(ctx.codex_home.join("config.toml")).ok()?;
    for line in text.lines() {
        let trimmed = line.trim();
        if let Some(rest) = trimmed.strip_prefix("model") {
            let rest = rest.trim_start();
            if let Some(rest) = rest.strip_prefix('=') {
                let value = rest.trim();
                if let Some(model) = value.strip_prefix('"').and_then(|v| v.split('"').next()) {
                    if !model.is_empty() {
                        return Some(model.to_string());
                    }
                }
            }
        }
    }
    None
}

pub async fn list_codex_models(ctx: &AppContext) -> Vec<ModelOption> {
    let default_model = codex_config_model(ctx).await;
    let mut models = vec![ModelOption {
        id: String::new(),
        label: "Codex default".to_string(),
        description: Some(match &default_model {
            Some(model) => format!("Uses {model} from this CODEX_HOME config"),
            None => "Uses your Codex CLI default".to_string(),
        }),
    }];
    let args = vec!["debug".to_string(), "models".to_string()];
    let options = clean_cli_env(CommandOptions::default())
        .with_timeout(Duration::from_secs(12))
        .with_env("CODEX_HOME", ctx.codex_home.to_string_lossy().to_string());
    if let Ok(output) = run_command(&ctx.codex_bin, &args, &options).await {
        if output.success {
            if let Ok(parsed) = serde_json::from_str::<Value>(&output.stdout) {
                if let Some(items) = parsed.get("models").and_then(Value::as_array) {
                    for item in items {
                        let Some(slug) = item
                            .get("slug")
                            .and_then(Value::as_str)
                            .filter(|s| !s.is_empty())
                        else {
                            continue;
                        };
                        if slug.to_ascii_lowercase().contains("auto-review") {
                            continue;
                        }
                        if let Some(visibility) = item.get("visibility").and_then(Value::as_str) {
                            if !visibility.is_empty() && visibility != "list" {
                                continue;
                            }
                        }
                        let label = item
                            .get("display_name")
                            .and_then(Value::as_str)
                            .filter(|s| !s.is_empty())
                            .unwrap_or(slug);
                        let description =
                            item.get("description").and_then(Value::as_str).map(|text| {
                                truncate_display(
                                    &text.split_whitespace().collect::<Vec<_>>().join(" "),
                                    160,
                                )
                            });
                        models.push(ModelOption {
                            id: slug.to_string(),
                            label: label.to_string(),
                            description,
                        });
                    }
                }
            }
        }
    }
    if models.len() == 1 {
        if let Some(default_model) = default_model {
            models.push(ModelOption {
                id: default_model.clone(),
                label: default_model,
                description: Some("Configured Codex model".to_string()),
            });
        }
    }
    models
}

async fn claude_env_options(ctx: &AppContext, timeout_secs: u64) -> CommandOptions {
    // CLAUDE_CONFIG_DIR is set only when it differs from the ambient environment; the
    // existing empty value is removed so the SDK/CLI sees a consistent profile.
    let mut options = clean_cli_env(CommandOptions::default())
        .without_env("CLAUDECODE")
        .without_env("CLAUDE_CONFIG_DIR")
        .with_timeout(Duration::from_secs(timeout_secs));
    let ambient = std::env::var("CLAUDE_CONFIG_DIR").ok();
    let wanted = ctx.claude_config_dir.to_string_lossy().to_string();
    if ambient.as_deref() != Some(wanted.as_str()) {
        options = options.with_env("CLAUDE_CONFIG_DIR", wanted);
    }
    options
}

async fn claude_auth_probe(ctx: &AppContext) -> &'static str {
    let args = vec!["auth".to_string(), "status".to_string()];
    let options = claude_env_options(ctx, 8).await;
    match run_command(&ctx.claude_bin, &args, &options).await {
        Ok(output) if output.timed_out => "unknown",
        Ok(output) if output.success => "in",
        Ok(output) => {
            if let Ok(parsed) = serde_json::from_str::<Value>(&output.stdout) {
                if parsed.get("loggedIn").and_then(Value::as_bool) == Some(false)
                    || parsed.get("authMethod").and_then(Value::as_str) == Some("none")
                {
                    return "out";
                }
            }
            let text = output.combined().to_ascii_lowercase();
            if [
                "not logged in",
                "not authenticated",
                "logged out",
                "no active session",
                "please log in",
                "please login",
            ]
            .iter()
            .any(|needle| text.contains(needle))
            {
                "out"
            } else {
                "unknown"
            }
        }
        Err(_) => "unknown",
    }
}

pub async fn check_claude_cli(ctx: &AppContext) -> CliCheck {
    let args = vec!["--version".to_string()];
    let options = claude_env_options(ctx, 12).await;
    let output = match run_command(&ctx.claude_bin, &args, &options).await {
        Ok(output) => output,
        Err(ProcError::NotFound(_)) => {
            return CliCheck {
                ok: false,
                detail: "Claude Code CLI was not found on PATH.".to_string(),
            }
        }
        Err(error) => {
            return CliCheck {
                ok: false,
                detail: error.to_string(),
            }
        }
    };
    if !output.success {
        return CliCheck {
            ok: false,
            detail: format!(
                "Claude Code CLI failed to start: {}",
                output.one_line_error()
            ),
        };
    }
    let version = output
        .stdout
        .lines()
        .chain(output.stderr.lines())
        .map(str::trim)
        .find(|line| !line.is_empty())
        .unwrap_or("Claude Code")
        .to_string();
    if claude_auth_probe(ctx).await == "out" {
        return CliCheck {
            ok: false,
            detail: "Claude Code CLI is not signed in. Run `claude auth login` or open `claude` and use /login, then retry.".to_string(),
        };
    }
    CliCheck {
        ok: true,
        detail: version,
    }
}

pub fn list_claude_code_models() -> Vec<ModelOption> {
    vec![
        ModelOption {
            id: String::new(),
            label: "Claude Code default".to_string(),
            description: Some("Uses your Claude Code CLI's configured model".to_string()),
        },
        ModelOption {
            id: "sonnet".to_string(),
            label: "Sonnet".to_string(),
            description: Some("Latest Sonnet alias".to_string()),
        },
        ModelOption {
            id: "opus".to_string(),
            label: "Opus".to_string(),
            description: Some("Latest Opus alias".to_string()),
        },
        ModelOption {
            id: "haiku".to_string(),
            label: "Haiku".to_string(),
            description: Some("Latest Haiku alias".to_string()),
        },
    ]
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{AgentKind, PreviewReport, SessionRecord};

    fn sample_session() -> SessionRecord {
        SessionRecord {
            agent: AgentKind::Codex,
            id: "11111111-1111-4111-8111-111111111111".into(),
            summary: "Fix authentication redirect loop".into(),
            preview: Some("Users get stuck in a redirect loop after login.".into()),
            profile: "codex-openrouter".into(),
            project: Some("/Users/demo/auth".into()),
            created_at_ms: Some(1_797_415_200_000),
            updated_at_ms: Some(now_ms()),
            size_bytes: Some(4096),
            archived: false,
            activity: crate::model::Activity::Idle,
            activity_detail: None,
            delete_support: crate::model::DeleteSupport::Supported,
            deletion_scope: crate::model::DeletionScope::LocalAgentData,
            removes_child_sessions: true,
            deletion_note: None,
            local_summary: None,
            summary_model: None,
        }
    }

    #[test]
    fn cleans_model_output_and_builds_metadata_only_prompt() {
        assert_eq!(
            clean_ai_summary("Summary: \"Fixed the redirect loop.\"\n"),
            "Fixed the redirect loop."
        );
        assert_eq!(
            clean_ai_summary("- Built an invoice dashboard.\n"),
            "Built an invoice dashboard."
        );
        assert_eq!(
            clean_ai_summary("```text\nMigrated billing jobs.\n```"),
            "Migrated billing jobs."
        );
        let session = sample_session();
        let prompt = build_summary_prompt(&session);
        assert!(prompt.contains("Agent: Codex"));
        assert!(prompt.contains("Profile: codex-openrouter"));
        assert!(prompt.contains("Project: /Users/demo/auth"));
        assert!(prompt.contains("Reported title/summary: Fix authentication redirect loop"));
        assert!(prompt
            .contains("First prompt preview: Users get stuck in a redirect loop after login."));
        assert!(prompt.contains("Return only the synopsis"));
    }

    #[test]
    fn connection_secrets_consent_and_summary_cache_roundtrip() {
        let temp = tempfile::tempdir().unwrap();
        std::env::set_var("CLEANMYAGENT_HOME", temp.path());
        let initial = load_config();
        assert!(initial.connections.is_empty());

        let (config, connection) = connect_provider(
            AiProviderId::OpenRouter,
            ConnectOptions {
                model: "anthropic/claude-sonnet-4.5".into(),
                model_label: Some("anthropic/claude-sonnet-4.5".into()),
                auth_mode: AuthMode::Stored,
                secret: Some("sk-or-secret-value".into()),
                env_var: None,
                base_url: None,
            },
        )
        .unwrap();
        assert_eq!(connection.id, "openrouter:anthropic/claude-sonnet-4.5");
        assert_eq!(config.active_id.as_deref(), Some(connection.id.as_str()));
        let config_text = fs::read_to_string(ai_config_path()).unwrap();
        assert!(!config_text.contains("sk-or-secret-value"));
        assert_eq!(
            resolve_secret(&connection).as_deref(),
            Some("sk-or-secret-value")
        );
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = fs::metadata(ai_credentials_path())
                .unwrap()
                .permissions()
                .mode()
                & 0o777;
            assert_eq!(mode, 0o600);
        }

        let consented = mark_consented(&connection.id).unwrap();
        assert!(consented.is_consented(&connection.id));

        // Cached synopsis applies only when the session fingerprint matches.
        let session = sample_session();
        store_ai_summary(
            &session,
            "Fixed the redirect loop and added tests.",
            &connection,
        )
        .unwrap();
        let mut report = PreviewReport::empty(now_ms());
        report.sessions = vec![session.clone()];
        apply_cached_summaries(&mut report);
        assert_eq!(
            report.sessions[0].summary,
            "Fixed the redirect loop and added tests."
        );
        assert_eq!(
            report.sessions[0].summary_model.as_deref(),
            Some("openrouter/anthropic/claude-sonnet-4.5")
        );
        assert_eq!(
            report.sessions[0].local_summary.as_deref(),
            Some("Fix authentication redirect loop")
        );

        let mut changed = session.clone();
        changed.summary = "A changed local title".into();
        let mut stale_report = PreviewReport::empty(now_ms());
        stale_report.sessions = vec![changed];
        apply_cached_summaries(&mut stale_report);
        assert_eq!(stale_report.sessions[0].summary, "A changed local title");
        assert!(stale_report.sessions[0].summary_model.is_none());

        remove_ai_summaries(&[session.key().to_string()]).unwrap();
        let mut after_remove = PreviewReport::empty(now_ms());
        after_remove.sessions = vec![session];
        apply_cached_summaries(&mut after_remove);
        assert!(after_remove.sessions[0].summary_model.is_none());

        let remaining = remove_connection(&connection.id).unwrap();
        assert!(remaining.connections.is_empty());
        assert!(remaining.active_id.is_none());
        assert!(!remaining.is_consented(&connection.id));
        assert!(resolve_secret(&connection).is_none());
        std::env::remove_var("CLEANMYAGENT_HOME");
    }
}

pub fn clean_ai_summary(raw: &str) -> String {
    let mut text = raw.trim().to_string();
    for fence in ["```text", "```markdown", "```md", "```"] {
        if text.starts_with(fence) {
            text = text[fence.len()..].trim_start().to_string();
            break;
        }
    }
    if text.ends_with("```") {
        text.truncate(text.len() - 3);
    }
    let mut cleaned = text.trim().to_string();
    for prefix in [
        "summary:",
        "summary -",
        "synopsis:",
        "synopsis -",
        "ai summary:",
        "ai summary -",
    ] {
        if cleaned.to_ascii_lowercase().starts_with(prefix) {
            cleaned = cleaned[prefix.len()..].trim_start().to_string();
            break;
        }
    }
    cleaned = cleaned
        .trim_matches(|c| c == '"' || c == '\'' || c == '“' || c == '”')
        .to_string();
    if let Some(rest) = cleaned
        .strip_prefix("- ")
        .or_else(|| cleaned.strip_prefix("* "))
        .or_else(|| cleaned.strip_prefix("• "))
    {
        cleaned = rest.to_string();
    }
    let collapsed = cleaned.split_whitespace().collect::<Vec<_>>().join(" ");
    truncate_display(&collapsed, 320)
}

fn extract_chat_text(payload: &Value) -> String {
    let Some(choice) = payload
        .get("choices")
        .and_then(Value::as_array)
        .and_then(|items| items.first())
    else {
        return String::new();
    };
    if let Some(content) = choice.pointer("/message/content") {
        if let Some(text) = content.as_str() {
            return text.to_string();
        }
        if let Some(parts) = content.as_array() {
            return parts
                .iter()
                .filter_map(|part| {
                    part.as_str()
                        .map(str::to_string)
                        .or_else(|| part.get("text").and_then(Value::as_str).map(str::to_string))
                })
                .collect::<Vec<_>>()
                .join("");
        }
    }
    choice
        .get("text")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string()
}

fn extract_anthropic_text(payload: &Value) -> String {
    payload
        .get("content")
        .and_then(Value::as_array)
        .map(|blocks| {
            blocks
                .iter()
                .filter(|block| block.get("type").and_then(Value::as_str) == Some("text"))
                .filter_map(|block| block.get("text").and_then(Value::as_str))
                .collect::<Vec<_>>()
                .join("\n")
        })
        .unwrap_or_default()
}

async fn summarize_via_openai_compatible(
    connection: &AiConnection,
    secret: &str,
    user_prompt: &str,
) -> Result<String, String> {
    let provider = connection.provider;
    let base = api_base(provider, connection.base_url.as_deref());
    let meta = provider.meta();
    let make_body = |with_limit: bool| {
        let mut body = json!({
            "model": connection.model,
            "messages": [
                {"role": "system", "content": SUMMARY_SYSTEM_PROMPT},
                {"role": "user", "content": user_prompt}
            ]
        });
        if with_limit {
            if provider == AiProviderId::OpenAi {
                body["max_completion_tokens"] = json!(1000);
            } else {
                body["max_tokens"] = json!(700);
                body["temperature"] = json!(0.2);
            }
        }
        body
    };
    let request = |with_limit: bool| {
        let url = format!("{base}/chat/completions");
        let body = make_body(with_limit);
        let headers = vec![(AUTHORIZATION.as_str(), auth_header(secret))];
        async move {
            http_json(HttpRequest {
                method: Method::POST,
                url,
                headers,
                body: Some(body),
                provider_name: meta.name,
                timeout: Duration::from_secs(70),
            })
            .await
        }
    };
    let payload = match request(true).await {
        Ok(payload) => payload,
        Err(error) if provider == AiProviderId::OpenAi && error.contains("(400)") => {
            request(false).await?
        }
        Err(error) => return Err(error),
    };
    Ok(extract_chat_text(&payload))
}

async fn summarize_via_anthropic(
    connection: &AiConnection,
    secret: &str,
    user_prompt: &str,
) -> Result<String, String> {
    let base = api_base(AiProviderId::Anthropic, connection.base_url.as_deref());
    let payload = http_json(HttpRequest {
        method: Method::POST,
        url: format!("{base}/messages"),
        headers: vec![
            ("x-api-key", secret.to_string()),
            ("anthropic-version", "2023-06-01".to_string()),
        ],
        body: Some(json!({
            "model": connection.model,
            "max_tokens": 500,
            "system": SUMMARY_SYSTEM_PROMPT,
            "messages": [{"role": "user", "content": user_prompt}]
        })),
        provider_name: "Anthropic API",
        timeout: Duration::from_secs(70),
    })
    .await?;
    Ok(extract_anthropic_text(&payload))
}

fn temp_dir_path(prefix: &str) -> std::path::PathBuf {
    std::env::temp_dir().join(format!(
        "{prefix}-{}-{}",
        std::process::id(),
        Uuid::new_v4()
    ))
}

async fn summarize_via_codex_cli(
    ctx: &AppContext,
    connection: &AiConnection,
    user_prompt: &str,
) -> Result<String, String> {
    let tmp = temp_dir_path("cma-codex-summary");
    fs::create_dir_all(&tmp)
        .map_err(|error| format!("could not create temporary directory: {error}"))?;
    let out_file = tmp.join("summary.txt");
    let input = format!("{SUMMARY_SYSTEM_PROMPT}\n\n{user_prompt}\n\nReturn only the synopsis.");
    let mut args: Vec<String> = vec![
        "exec".into(),
        "--ephemeral".into(),
        "--skip-git-repo-check".into(),
        "--sandbox".into(),
        "read-only".into(),
        "--color".into(),
        "never".into(),
        "-C".into(),
        tmp.to_string_lossy().to_string(),
        "-c".into(),
        "model_reasoning_effort=\"low\"".into(),
    ];
    if !connection.model.is_empty() {
        args.push("--model".into());
        args.push(connection.model.clone());
    }
    args.push("--output-last-message".into());
    args.push(out_file.to_string_lossy().to_string());
    args.push("-".into());
    let options = clean_cli_env(CommandOptions::default())
        .with_timeout(Duration::from_secs(130))
        .with_stdin(input)
        .with_cwd(tmp.clone())
        .with_env("CODEX_HOME", ctx.codex_home.to_string_lossy().to_string());
    let result = run_command(&ctx.codex_bin, &args, &options).await;
    let output = match result {
        Ok(output) => output,
        Err(ProcError::NotFound(_)) => {
            let _ = fs::remove_dir_all(&tmp);
            return Err("Codex CLI was not found on PATH. Reconnect in /connect or set CLEANMYAGENT_CODEX_BIN.".to_string());
        }
        Err(error) => {
            let _ = fs::remove_dir_all(&tmp);
            return Err(error.to_string());
        }
    };
    let file_text = fs::read_to_string(&out_file).unwrap_or_default();
    let _ = fs::remove_dir_all(&tmp);
    let text = if file_text.trim().is_empty() {
        output.stdout.trim().to_string()
    } else {
        file_text.trim().to_string()
    };
    if !output.success || text.is_empty() {
        let detail = output.one_line_error();
        let hint = if output.combined().to_ascii_lowercase().contains("login") {
            " Reconnect with /connect."
        } else {
            ""
        };
        return Err(format!("Codex CLI failed: {detail}.{hint}"));
    }
    Ok(text)
}

async fn summarize_via_claude_cli(
    ctx: &AppContext,
    connection: &AiConnection,
    user_prompt: &str,
) -> Result<String, String> {
    let tmp = temp_dir_path("cma-claude-summary");
    fs::create_dir_all(&tmp)
        .map_err(|error| format!("could not create temporary directory: {error}"))?;
    let mut args: Vec<String> = vec![
        "-p".into(),
        "--bare".into(),
        "--output-format".into(),
        "text".into(),
        "--no-session-persistence".into(),
        "--tools".into(),
        String::new(),
        "--strict-mcp-config".into(),
        "--system-prompt".into(),
        SUMMARY_SYSTEM_PROMPT.into(),
    ];
    if !connection.model.is_empty() {
        args.push("--model".into());
        args.push(connection.model.clone());
    }
    args.push(user_prompt.to_string());
    let options = claude_env_options(ctx, 130).await.with_cwd(tmp.clone());
    let result = run_command(&ctx.claude_bin, &args, &options).await;
    let _ = fs::remove_dir_all(&tmp);
    let output = match result {
        Ok(output) => output,
        Err(ProcError::NotFound(_)) => {
            return Err("Claude Code CLI was not found on PATH. Reconnect in /connect or use the Anthropic API.".to_string())
        }
        Err(error) => return Err(error.to_string()),
    };
    if !output.success || output.stdout.trim().is_empty() {
        let text = output.combined().to_ascii_lowercase();
        if text.contains("unknown option") || text.contains("unrecognized") {
            return Err("The installed Claude Code CLI does not support non-persistent, tool-free print mode. Update Claude Code or connect an Anthropic/OpenRouter API key via /connect.".to_string());
        }
        return Err(format!(
            "Claude Code CLI failed: {}. Make sure it runs and is signed in, or connect an Anthropic API key via /connect.",
            output.one_line_error()
        ));
    }
    Ok(output.stdout.trim().to_string())
}

pub async fn generate_summary(
    ctx: &AppContext,
    connection: &AiConnection,
    user_prompt: &str,
) -> Result<GeneratedSummary, String> {
    let raw = match connection.provider {
        AiProviderId::Codex => summarize_via_codex_cli(ctx, connection, user_prompt).await?,
        AiProviderId::ClaudeCode => summarize_via_claude_cli(ctx, connection, user_prompt).await?,
        AiProviderId::Anthropic => {
            let secret = resolve_secret(connection)
                .ok_or_else(|| mk_missing_secret_error(connection, "Anthropic API"))?;
            summarize_via_anthropic(connection, &secret, user_prompt).await?
        }
        AiProviderId::OpenRouter | AiProviderId::OpenAi => {
            let meta = connection.provider.meta();
            let secret = resolve_secret(connection)
                .ok_or_else(|| mk_missing_secret_error(connection, meta.name))?;
            summarize_via_openai_compatible(connection, &secret, user_prompt).await?
        }
    };
    let text = clean_ai_summary(&raw);
    if text.is_empty() {
        return Err(
            "The model returned an empty summary. Try again or choose another model.".to_string(),
        );
    }
    Ok(GeneratedSummary {
        text,
        provider: connection.provider,
        model: if connection.model.is_empty() {
            "default".to_string()
        } else {
            connection.model.clone()
        },
    })
}

fn mk_missing_secret_error(connection: &AiConnection, provider_name: &str) -> String {
    match connection.auth_mode {
        AuthMode::Env => format!(
            "Environment variable {} is missing. Reconnect in /connect.",
            connection
                .env_var
                .as_deref()
                .or_else(|| connection.provider.meta().env_var)
                .unwrap_or("API_KEY")
        ),
        AuthMode::Stored => {
            format!("No API key is stored for {provider_name}. Reconnect in /connect.")
        }
    }
}

/// AI summaries use session metadata exposed by the official listing interfaces:
/// title/summary and the first-prompt preview. No raw transcripts or databases are read.
pub fn build_summary_prompt(session: &SessionRecord) -> String {
    let local_summary = session.local_summary.as_deref().unwrap_or(&session.summary);
    let mut lines = vec![
        format!("Agent: {}", session.agent.display_name()),
        format!("Profile: {}", session.profile),
        format!(
            "Project: {}",
            session.project.as_deref().unwrap_or("(not reported)")
        ),
        format!(
            "Age: {}",
            crate::model::format_age(session.updated_at_ms, crate::model::now_ms())
        ),
        format!("Archived: {}", if session.archived { "yes" } else { "no" }),
        format!(
            "Reported title/summary: {}",
            sanitize_for_prompt(local_summary)
        ),
    ];
    if let Some(preview) = &session.preview {
        if !preview.trim().is_empty() && preview.trim() != local_summary.trim() {
            lines.push(format!(
                "First prompt preview: {}",
                sanitize_for_prompt(preview)
            ));
        }
    }
    lines.push(String::new());
    lines.push("Write a one or two sentence synopsis for this local conversation. Return only the synopsis.".to_string());
    lines.join("\n")
}

fn sanitize_for_prompt(text: &str) -> String {
    let cleaned: String = text
        .chars()
        .map(|ch| {
            if ch == '\n' || ch == '\r' || ch == '\t' {
                ' '
            } else {
                ch
            }
        })
        .collect();
    truncate_display(
        &cleaned.split_whitespace().collect::<Vec<_>>().join(" "),
        600,
    )
}

#[derive(Clone, Debug, Serialize, Deserialize)]
struct AiSummaryEntry {
    fingerprint: String,
    text: String,
    provider: String,
    model: String,
    generated_at: i64,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
struct AiSummaryFile {
    #[serde(default = "default_version")]
    version: u32,
    #[serde(default)]
    entries: HashMap<String, AiSummaryEntry>,
}

fn load_summary_file() -> AiSummaryFile {
    fs::read_to_string(ai_summary_cache_path())
        .ok()
        .and_then(|text| serde_json::from_str::<AiSummaryFile>(&text).ok())
        .unwrap_or_default()
}

fn save_summary_file(file: &AiSummaryFile) -> Result<(), String> {
    let text = serde_json::to_string_pretty(file).map_err(|error| error.to_string())?;
    if let Some(parent) = ai_summary_cache_path().parent() {
        fs::create_dir_all(parent)
            .map_err(|error| format!("could not create {}: {error}", parent.display()))?;
    }
    fs::write(ai_summary_cache_path(), text)
        .map_err(|error| format!("could not write AI summary cache: {error}"))
}

/// Returns key -> (fingerprint, text, display model) for the TUI cache view.
pub fn load_ai_summaries() -> HashMap<String, (String, String, String)> {
    let file = load_summary_file();
    file.entries
        .into_iter()
        .map(|(key, entry)| {
            let model = format!("{}/{}", entry.provider, entry.model);
            (key, (entry.fingerprint, entry.text, model))
        })
        .collect()
}

pub fn apply_cached_summaries(report: &mut PreviewReport) {
    let file = load_summary_file();
    for session in &mut report.sessions {
        let key = session.key().to_string();
        if let Some(entry) = file.entries.get(&key) {
            if entry.fingerprint == session.fingerprint() && !entry.text.trim().is_empty() {
                session.apply_ai_summary(
                    entry.text.clone(),
                    format!("{}/{}", entry.provider, entry.model),
                );
            }
        }
    }
}

pub fn store_ai_summary(
    session: &SessionRecord,
    text: &str,
    connection: &AiConnection,
) -> Result<(), String> {
    let mut file = load_summary_file();
    file.version = 1;
    file.entries.insert(
        session.key().to_string(),
        AiSummaryEntry {
            fingerprint: session.fingerprint(),
            text: text.to_string(),
            provider: connection.provider.slug().to_string(),
            model: if connection.model.is_empty() {
                "default".to_string()
            } else {
                connection.model.clone()
            },
            generated_at: now_ms(),
        },
    );
    save_summary_file(&file)
}

pub fn remove_ai_summaries(keys: &[String]) -> Result<(), String> {
    let mut file = load_summary_file();
    let mut changed = false;
    for key in keys {
        changed |= file.entries.remove(key).is_some();
    }
    if changed {
        save_summary_file(&file)?;
    }
    Ok(())
}
