use std::env;
use std::path::{Component, Path, PathBuf};

#[derive(Clone, Debug, Default)]
pub struct AppOverrides {
    pub codex_home: Option<PathBuf>,
    pub opencode_dir: Option<PathBuf>,
    pub opencode_server: Option<String>,
    pub opencode_all_projects: bool,
    pub claude_home: Option<PathBuf>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CodexProfile {
    pub label: String,
    pub home: PathBuf,
}

#[derive(Clone, Debug)]
pub struct AppContext {
    pub codex_home: PathBuf,
    /// Selected Codex profile plus auto-discovered sibling profiles (for example ~/.codex-openrouter).
    pub codex_profiles: Vec<CodexProfile>,
    pub codex_bin: String,
    pub opencode_bin: String,
    pub opencode_dir: PathBuf,
    /// Selected existing OpenCode server URL (otherwise the CLI's default server is used).
    pub opencode_server: Option<String>,
    /// List OpenCode sessions across all projects via the official session.list endpoint.
    pub opencode_all_projects: bool,
    pub claude_config_dir: PathBuf,
    pub claude_helper: Option<PathBuf>,
    pub claude_bin: String,
    pub codex_profile: String,
    pub claude_profile: String,
    pub opencode_profile: String,
}

fn env_nonempty(key: &str) -> Option<String> {
    env::var(key)
        .ok()
        .map(|v| v.trim().to_string())
        .filter(|v| !v.is_empty())
}

pub fn home_dir() -> PathBuf {
    env_nonempty("HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("."))
}

pub fn expand_tilde(input: &str) -> PathBuf {
    if input == "~" {
        return home_dir();
    }
    if let Some(rest) = input.strip_prefix("~/") {
        return home_dir().join(rest);
    }
    PathBuf::from(input)
}

pub fn normalize_path(path: &Path) -> PathBuf {
    let absolute = if path.is_absolute() {
        path.to_path_buf()
    } else {
        env::current_dir()
            .unwrap_or_else(|_| PathBuf::from("."))
            .join(path)
    };
    if let Ok(canonical) = std::fs::canonicalize(&absolute) {
        return canonical;
    }
    let mut cleaned = PathBuf::new();
    for component in absolute.components() {
        match component {
            Component::CurDir => {}
            Component::ParentDir => {
                cleaned.pop();
            }
            other => cleaned.push(other.as_os_str()),
        }
    }
    cleaned
}

pub fn app_config_dir() -> PathBuf {
    if let Some(home) = env_nonempty("CLEANMYAGENT_HOME") {
        return expand_tilde(&home);
    }
    if let Some(xdg) = env_nonempty("XDG_CONFIG_HOME") {
        return expand_tilde(&xdg).join("cleanmyagent");
    }
    home_dir().join(".config").join("cleanmyagent")
}

pub fn app_state_dir() -> PathBuf {
    if let Some(home) = env_nonempty("CLEANMYAGENT_HOME") {
        return expand_tilde(&home);
    }
    if let Some(xdg) = env_nonempty("XDG_STATE_HOME") {
        return expand_tilde(&xdg).join("cleanmyagent");
    }
    home_dir().join(".local").join("state").join("cleanmyagent")
}

pub fn ai_config_path() -> PathBuf {
    app_config_dir().join("config.json")
}

pub fn ai_credentials_path() -> PathBuf {
    app_config_dir().join("credentials.json")
}

pub fn ai_summary_cache_path() -> PathBuf {
    app_state_dir().join("ai-summaries.json")
}

fn profile_label(path: &Path, default_dir_name: &str) -> String {
    let default = normalize_path(&home_dir().join(default_dir_name));
    let actual = normalize_path(path);
    if actual == default {
        return "default".to_string();
    }
    let name = actual
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or("custom")
        .trim_start_matches('.')
        .to_string();
    if name.is_empty() || name == default_dir_name.trim_start_matches('.') {
        "default".to_string()
    } else {
        name
    }
}

pub fn codex_profile_label(codex_home: &Path) -> String {
    profile_label(codex_home, ".codex")
}

pub fn claude_profile_label(claude_config_dir: &Path) -> String {
    profile_label(claude_config_dir, ".claude")
}

fn exe_dir() -> Option<PathBuf> {
    env::current_exe()
        .ok()
        .and_then(|path| path.parent().map(Path::to_path_buf))
}

fn resolve_claude_helper() -> Option<PathBuf> {
    if let Some(explicit) = env_nonempty("CLEANMYAGENT_CLAUDE_HELPER") {
        return Some(expand_tilde(&explicit));
    }
    if let Some(dir) = exe_dir() {
        let candidate = dir.join("cma-claude-sessions");
        if candidate.is_file() {
            return Some(candidate);
        }
    }
    if let Some(manifest) = option_env!("CARGO_MANIFEST_DIR") {
        let candidate = Path::new(manifest).join("dist").join("cma-claude-sessions");
        if candidate.is_file() {
            return Some(candidate);
        }
    }
    None
}

fn looks_like_codex_home(path: &Path) -> bool {
    if path.join("config.toml").is_file()
        || path.join("sessions").is_dir()
        || path.join("history.jsonl").is_file()
        || path.join(".codex-global-state.json").is_file()
    {
        return true;
    }
    if let Ok(entries) = std::fs::read_dir(path) {
        for entry in entries.flatten() {
            let name = entry.file_name().to_string_lossy().to_string();
            if name.starts_with("state_")
                || name.starts_with("logs_")
                || name == "session_index.jsonl"
            {
                return true;
            }
        }
    }
    false
}

/// Returns the Codex profiles to read. An explicit CODEX_HOME/--codex-home selects exactly one
/// profile. Otherwise the default ~/.codex plus valid sibling profile directories named
/// ~/.codex-* (for example ~/.codex-openrouter for a DeepSeek/OpenRouter setup) are discovered,
/// each kept distinct with its own label and home directory.
pub fn discover_codex_profiles(home: &Path, explicit: Option<PathBuf>) -> Vec<CodexProfile> {
    if let Some(explicit_home) = explicit {
        let resolved = normalize_path(&explicit_home);
        let label = codex_profile_label(&resolved);
        return vec![CodexProfile {
            label,
            home: resolved,
        }];
    }
    let default_home = normalize_path(&home.join(".codex"));
    let mut homes: Vec<PathBuf> = vec![default_home.clone()];
    let mut extras: Vec<PathBuf> = Vec::new();
    if let Ok(entries) = std::fs::read_dir(home) {
        for entry in entries.flatten() {
            let Ok(metadata) = entry.metadata() else {
                continue;
            };
            if !metadata.is_dir() {
                continue;
            }
            let name = entry.file_name().to_string_lossy().to_string();
            if !name.starts_with(".codex-") {
                continue;
            }
            let path = entry.path();
            if !looks_like_codex_home(&path) {
                continue;
            }
            let resolved = normalize_path(&path);
            if resolved != default_home && !homes.contains(&resolved) && !extras.contains(&resolved)
            {
                extras.push(resolved);
            }
        }
    }
    extras.sort();
    homes.extend(extras);
    let mut seen_labels = std::collections::HashSet::new();
    let mut profiles = Vec::new();
    for home in homes {
        let label = codex_profile_label(&home);
        if !seen_labels.insert(label.clone()) {
            continue;
        }
        profiles.push(CodexProfile { label, home });
    }
    profiles
}

impl AppContext {
    pub fn detect(overrides: &AppOverrides) -> Self {
        // Explicit flag > CODEX_HOME (the profile selector) > our test override > default.
        // With no explicit selection, also discover sibling ~/.codex-* profile homes.
        let explicit_codex_home = overrides
            .codex_home
            .clone()
            .or_else(|| env_nonempty("CODEX_HOME").map(|v| expand_tilde(&v)))
            .or_else(|| env_nonempty("CLEANMYAGENT_CODEX_HOME").map(|v| expand_tilde(&v)));
        let codex_profiles = discover_codex_profiles(&home_dir(), explicit_codex_home);
        let primary_codex = codex_profiles
            .first()
            .cloned()
            .unwrap_or_else(|| CodexProfile {
                label: "default".to_string(),
                home: normalize_path(&home_dir().join(".codex")),
            });
        let codex_home = primary_codex.home.clone();
        let claude_config_dir = overrides
            .claude_home
            .clone()
            .or_else(|| env_nonempty("CLAUDE_CONFIG_DIR").map(|v| expand_tilde(&v)))
            .or_else(|| env_nonempty("CLEANMYAGENT_CLAUDE_HOME").map(|v| expand_tilde(&v)))
            .unwrap_or_else(|| home_dir().join(".claude"));
        let opencode_dir = overrides
            .opencode_dir
            .clone()
            .or_else(|| env_nonempty("CLEANMYAGENT_OPENCODE_DIR").map(|v| expand_tilde(&v)))
            .or_else(|| env::current_dir().ok())
            .unwrap_or_else(|| PathBuf::from("."));
        let codex_profile = primary_codex.label.clone();
        let claude_profile = claude_profile_label(&claude_config_dir);
        let opencode_profile =
            env_nonempty("CLEANMYAGENT_OPENCODE_PROFILE").unwrap_or_else(|| "opencode".to_string());
        Self {
            codex_bin: env_nonempty("CLEANMYAGENT_CODEX_BIN")
                .unwrap_or_else(|| "codex".to_string()),
            codex_home: normalize_path(&codex_home),
            codex_profiles,
            opencode_bin: env_nonempty("CLEANMYAGENT_OPENCODE_BIN")
                .unwrap_or_else(|| "opencode".to_string()),
            opencode_dir: normalize_path(&opencode_dir),
            opencode_server: overrides
                .opencode_server
                .clone()
                .or_else(|| env_nonempty("CLEANMYAGENT_OPENCODE_SERVER")),
            opencode_all_projects: overrides.opencode_all_projects
                || env_nonempty("CLEANMYAGENT_OPENCODE_ALL_PROJECTS")
                    .map(|value| {
                        matches!(
                            value.to_ascii_lowercase().as_str(),
                            "1" | "true" | "yes" | "on"
                        )
                    })
                    .unwrap_or(false),
            claude_config_dir: normalize_path(&claude_config_dir),
            claude_helper: resolve_claude_helper(),
            claude_bin: env_nonempty("CLEANMYAGENT_CLAUDE_BIN")
                .unwrap_or_else(|| "claude".to_string()),
            codex_profile,
            claude_profile,
            opencode_profile,
        }
    }

    pub fn all_codex_profiles(&self) -> Vec<CodexProfile> {
        if self.codex_profiles.is_empty() {
            vec![CodexProfile {
                label: self.codex_profile.clone(),
                home: self.codex_home.clone(),
            }]
        } else {
            self.codex_profiles.clone()
        }
    }

    pub fn codex_source(&self) -> String {
        format!(
            "codex app-server --stdio (CODEX_HOME={}, profile={})",
            self.codex_home.display(),
            self.codex_profile
        )
    }

    pub fn opencode_source(&self) -> String {
        if self.opencode_all_projects {
            format!(
                "{} api session.list (all projects) + session.active{}",
                self.opencode_bin,
                self.opencode_server
                    .as_deref()
                    .map(|server| format!(" (server={server})"))
                    .unwrap_or_default()
            )
        } else {
            format!(
                "{} session list --format json (project={})",
                self.opencode_bin,
                self.opencode_dir.display()
            )
        }
    }

    pub fn claude_source(&self) -> String {
        let helper = self
            .claude_helper
            .as_ref()
            .map(|path| path.display().to_string())
            .unwrap_or_else(|| "<Claude Agent SDK helper not built>".to_string());
        format!(
            "Anthropic Agent SDK listSessions/deleteSession via {} (CLAUDE_CONFIG_DIR={}, profile={})",
            helper,
            self.claude_config_dir.display(),
            self.claude_profile
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn discovers_codex_sibling_profiles_and_respects_explicit_selection() {
        let temp = tempfile::tempdir().unwrap();
        let home = temp.path();
        std::fs::create_dir_all(home.join(".codex")).unwrap();
        std::fs::create_dir_all(home.join(".codex-openrouter")).unwrap();
        std::fs::write(
            home.join(".codex-openrouter/config.toml"),
            "model = \"x\"\n",
        )
        .unwrap();
        std::fs::create_dir_all(home.join(".codex-deepseek")).unwrap();
        std::fs::write(home.join(".codex-deepseek/history.jsonl"), "{}\n").unwrap();
        std::fs::create_dir_all(home.join(".codex-not-a-profile")).unwrap();
        std::fs::create_dir_all(home.join(".codex-empty")).unwrap();
        std::fs::create_dir_all(home.join("not-codex")).unwrap();

        let profiles = discover_codex_profiles(home, None);
        let labels: Vec<&str> = profiles.iter().map(|p| p.label.as_str()).collect();
        assert_eq!(
            labels,
            vec!["default", "codex-deepseek", "codex-openrouter"]
        );
        assert_eq!(profiles[0].home, normalize_path(&home.join(".codex")));
        assert_eq!(
            profiles[2].home,
            normalize_path(&home.join(".codex-openrouter"))
        );

        let explicit = discover_codex_profiles(home, Some(home.join(".codex-openrouter")));
        assert_eq!(explicit.len(), 1);
        assert_eq!(explicit[0].label, "codex-openrouter");
        assert_eq!(
            explicit[0].home,
            normalize_path(&home.join(".codex-openrouter"))
        );
    }
}
