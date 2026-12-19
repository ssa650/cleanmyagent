mod draw;
mod theme;

use crate::ai::{
    self, apply_cached_summaries, build_summary_prompt, check_claude_cli, check_codex_cli,
    connect_provider, fetch_api_models, generate_summary, list_claude_code_models,
    list_codex_models, remove_ai_summaries, remove_connection, set_active_connection, AuthMode,
    CliCheck, ConnectOptions, ModelOption,
};
use crate::cleanup::CleanupService;
use crate::context::AppContext;
use crate::model::{
    now_ms, AgentKind, CleanupReport, CleanupStatus, PreviewReport, SessionKey, SessionRecord,
};
use ratatui::backend::CrosstermBackend;
use ratatui::crossterm::cursor::Show;
use ratatui::crossterm::event::{
    self, DisableBracketedPaste, DisableMouseCapture, EnableBracketedPaste, EnableMouseCapture,
    Event, KeyCode, KeyEvent, KeyModifiers, MouseButton, MouseEvent, MouseEventKind,
};
use ratatui::crossterm::execute;
use ratatui::crossterm::terminal::{
    disable_raw_mode, enable_raw_mode, EnterAlternateScreen, LeaveAlternateScreen,
};
use ratatui::layout::Rect;
use ratatui::Terminal;
use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};
use std::io::{self, Stdout};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};
use theme::ThemePalette;
use tokio::sync::mpsc::{self, UnboundedSender};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Filter {
    All,
    Agent(AgentKind),
}

impl Filter {
    pub const ORDER: [Filter; 4] = [
        Filter::All,
        Filter::Agent(AgentKind::Codex),
        Filter::Agent(AgentKind::OpenCode),
        Filter::Agent(AgentKind::ClaudeCode),
    ];

    pub fn label(self) -> &'static str {
        match self {
            Filter::All => "All sessions",
            Filter::Agent(agent) => agent.display_name(),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SortMode {
    Newest,
    Oldest,
    Largest,
    Smallest,
}

impl SortMode {
    pub const ORDER: [SortMode; 4] = [
        SortMode::Newest,
        SortMode::Oldest,
        SortMode::Largest,
        SortMode::Smallest,
    ];

    pub fn label(self) -> &'static str {
        match self {
            SortMode::Newest => "Newest",
            SortMode::Oldest => "Oldest",
            SortMode::Largest => "Largest",
            SortMode::Smallest => "Smallest",
        }
    }
}

#[derive(Clone, Debug)]
pub struct Toast {
    pub text: String,
    pub tone: ToastTone,
    pub expires_at_ms: i64,
}

#[derive(Clone, Copy, Debug)]
pub enum ToastTone {
    Info,
    Success,
    Warning,
    Error,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ConfirmFocus {
    Cancel,
    Confirm,
}

#[derive(Clone, Debug)]
pub struct GenerationState {
    pub total: usize,
    pub processed: usize,
    pub succeeded: usize,
    pub failed: usize,
    pub current_key: Option<SessionKey>,
    pub last_error: Option<String>,
    pub cancel: Arc<AtomicBool>,
}

#[derive(Clone, Debug)]
pub struct ResultLine {
    pub text: String,
    pub tone: ToastTone,
}

#[derive(Clone, Debug)]
pub enum Modal {
    Help {
        scroll: usize,
    },
    ConfirmDelete {
        targets: Vec<SessionRecord>,
        focus: ConfirmFocus,
        typing: Option<String>,
        type_error: Option<String>,
    },
    AiConsent {
        targets: Vec<SessionKey>,
        focus: ConfirmFocus,
    },
    Result {
        title: String,
        tone: ToastTone,
        lines: Vec<ResultLine>,
        scroll: usize,
    },
    Themes {
        search: String,
        index: usize,
        original: String,
    },
    Connect(ConnectState),
}

#[derive(Clone, Debug)]
pub struct ConnectState {
    pub stage: ConnectStage,
}

#[derive(Clone, Debug)]
pub enum ConnectStage {
    Home {
        index: usize,
    },
    ApiKey {
        provider: ai::AiProviderId,
        mode: KeyMode,
        value: String,
        index: usize,
        env_available: bool,
        busy: bool,
        error: Option<String>,
    },
    Models {
        provider: ai::AiProviderId,
        auth: PendingAuth,
        models: Vec<ModelOption>,
        index: usize,
        search: String,
        error: Option<String>,
    },
    Custom {
        provider: ai::AiProviderId,
        auth: PendingAuth,
        back: Box<ConnectStage>,
        value: String,
        error: Option<String>,
    },
    CliLoading {
        provider: ai::AiProviderId,
    },
    CliError {
        provider: ai::AiProviderId,
        detail: String,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum KeyMode {
    Choose,
    Input,
}

#[derive(Clone, Debug)]
pub struct PendingAuth {
    pub auth_mode: AuthMode,
    pub secret: Option<String>,
    pub env_var: Option<String>,
    pub choose_index: usize,
}

#[derive(Clone, Debug)]
pub enum HomeItem {
    Connection(ai::AiConnection),
    Provider(ai::AiProviderId),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FocusArea {
    Sessions,
    Sidebar,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SortCommand {
    Cycle,
    Set(SortMode),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SidebarCommand {
    Toggle,
    Enter,
    Collapse,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CommandAction {
    Connect,
    Help,
    Refresh,
    Quit,
    OpenInOpencode,
    Themes,
    Sort(SortCommand),
    Sidebar(SidebarCommand),
}

const COMMANDS: [(&str, CommandAction); 10] = [
    ("connect", CommandAction::Connect),
    ("model", CommandAction::Connect),
    ("opencode", CommandAction::OpenInOpencode),
    ("themes", CommandAction::Themes),
    ("help", CommandAction::Help),
    ("refresh", CommandAction::Refresh),
    ("sort", CommandAction::Sort(SortCommand::Cycle)),
    ("sidebar", CommandAction::Sidebar(SidebarCommand::Toggle)),
    ("quit", CommandAction::Quit),
    ("exit", CommandAction::Quit),
];

fn parse_sort_mode(value: &str) -> Option<SortMode> {
    match value.trim().to_ascii_lowercase().as_str() {
        "newest" | "new" | "recent" => Some(SortMode::Newest),
        "oldest" | "old" => Some(SortMode::Oldest),
        "largest" | "large" | "biggest" | "big" => Some(SortMode::Largest),
        "smallest" | "small" | "tiny" => Some(SortMode::Smallest),
        _ => None,
    }
}

fn parse_sidebar_command(value: &str) -> Option<SidebarCommand> {
    match value.trim().to_ascii_lowercase().as_str() {
        "enter" | "open" | "show" | "expand" | "focus" => Some(SidebarCommand::Enter),
        "collapse" | "close" | "hide" | "exit" => Some(SidebarCommand::Collapse),
        "toggle" => Some(SidebarCommand::Toggle),
        _ => None,
    }
}

fn unique_command_for_token(token: &str) -> Option<(&'static str, CommandAction)> {
    if token.is_empty() {
        return None;
    }
    if let Some((name, action)) = COMMANDS.iter().find(|(name, _)| *name == token) {
        return Some((*name, *action));
    }
    let matches: Vec<&(&str, CommandAction)> = COMMANDS
        .iter()
        .filter(|(name, _)| name.starts_with(token))
        .collect();
    if matches.is_empty() {
        return None;
    }
    let first_action = matches[0].1;
    if matches.iter().all(|(_, action)| *action == first_action) {
        Some((matches[0].0, first_action))
    } else {
        None
    }
}

const SORT_ARG_NAMES: [(&str, SortMode); 4] = [
    ("newest", SortMode::Newest),
    ("oldest", SortMode::Oldest),
    ("largest", SortMode::Largest),
    ("smallest", SortMode::Smallest),
];

const SIDEBAR_ARG_NAMES: [&str; 3] = ["enter", "collapse", "toggle"];

const SORT_ARG_HINT: &str = "  newest | oldest | largest | smallest";
const SIDEBAR_ARG_HINT: &str = "  enter | collapse | toggle";

fn sort_mode_for_arg_prefix(prefix: &str) -> Option<&'static str> {
    let lower = prefix.to_ascii_lowercase();
    if lower.is_empty() {
        return None;
    }
    let matches: Vec<&str> = SORT_ARG_NAMES
        .iter()
        .filter(|(name, _)| name.starts_with(&lower))
        .map(|(name, _)| *name)
        .collect();
    if matches.len() == 1 {
        Some(matches[0])
    } else {
        None
    }
}

fn sidebar_arg_for_prefix(prefix: &str) -> Option<&'static str> {
    let lower = prefix.to_ascii_lowercase();
    if lower.is_empty() {
        return None;
    }
    let matches: Vec<&str> = SIDEBAR_ARG_NAMES
        .iter()
        .filter(|name| name.starts_with(&lower))
        .map(|name| *name)
        .collect();
    if matches.len() == 1 {
        Some(matches[0])
    } else {
        None
    }
}

pub fn resolve_command(value: &str) -> Option<(CommandAction, &'static str)> {
    let trimmed = value.trim().to_ascii_lowercase();
    let rest = trimmed.strip_prefix('/')?;
    let mut parts = rest.split_whitespace();
    let token = parts.next().unwrap_or("");
    let args: Vec<&str> = parts.collect();
    let (name, base_action) = unique_command_for_token(token)?;
    if args.is_empty() {
        return Some((base_action, name));
    }
    match name {
        "sort" => {
            if args.len() > 1 {
                return None;
            }
            let mode = parse_sort_mode(args[0])?;
            Some((CommandAction::Sort(SortCommand::Set(mode)), "sort"))
        }
        "sidebar" => {
            if args.len() > 1 {
                return None;
            }
            let command = parse_sidebar_command(args[0])?;
            Some((CommandAction::Sidebar(command), "sidebar"))
        }
        // Non-argument commands keep ignoring trailing words (for example `/connect now`).
        _ => Some((base_action, name)),
    }
}

/// Returns the full command text after accepting the unique autocomplete suggestion, if any.
/// Tab / Right Arrow in the prompt use this. A complete `/sort` or `/sidebar` gets a trailing
/// space so the argument hint appears on the next keypress.
pub fn command_completion(value: &str) -> Option<String> {
    if !value.starts_with('/') {
        return None;
    }
    let rest = &value[1..];
    if rest.is_empty() {
        return None;
    }
    if let Some((token, after)) = rest.split_once(char::is_whitespace) {
        let (name, _action) = unique_command_for_token(&token.to_ascii_lowercase())?;
        if token.to_ascii_lowercase() != name {
            return None;
        }
        let arg = after.trim_start();
        if arg.is_empty() || arg.chars().any(char::is_whitespace) {
            return None;
        }
        match name {
            "sort" => {
                let completed = sort_mode_for_arg_prefix(arg)?;
                if completed == arg.to_ascii_lowercase() {
                    None
                } else {
                    Some(format!("/sort {completed}"))
                }
            }
            "sidebar" => {
                let completed = sidebar_arg_for_prefix(arg)?;
                if completed == arg.to_ascii_lowercase() {
                    None
                } else {
                    Some(format!("/sidebar {completed}"))
                }
            }
            _ => None,
        }
    } else {
        let lower = rest.to_ascii_lowercase();
        let (name, _action) = unique_command_for_token(&lower)?;
        if lower != name {
            Some(format!("/{name}"))
        } else if matches!(name, "sort" | "sidebar") && !value.ends_with(' ') {
            Some(format!("/{name} "))
        } else {
            None
        }
    }
}

pub fn command_like(value: &str) -> bool {
    let trimmed = value.trim().to_ascii_lowercase();
    let Some(rest) = trimmed.strip_prefix('/') else {
        return false;
    };
    if rest.is_empty() {
        return true;
    }
    let token = rest.split_whitespace().next().unwrap_or("");
    if rest.contains(char::is_whitespace) {
        return unique_command_for_token(token).is_some();
    }
    COMMANDS
        .iter()
        .any(|(name, _)| name.starts_with(token) || *name == token)
}

pub fn command_ghost(value: &str) -> String {
    let lower = value.to_ascii_lowercase();
    let Some(rest) = lower.strip_prefix('/') else {
        return String::new();
    };
    if rest.is_empty() {
        return "  connect · model · opencode · themes · sort · sidebar · help · refresh · quit"
            .to_string();
    }
    if let Some((token, after)) = rest.split_once(char::is_whitespace) {
        let Some((name, _action)) = unique_command_for_token(token) else {
            return String::new();
        };
        if token != name {
            return String::new();
        }
        let arg = after.trim_start();
        if arg.is_empty() {
            return match name {
                "sort" => SORT_ARG_HINT.to_string(),
                "sidebar" => SIDEBAR_ARG_HINT.to_string(),
                _ => String::new(),
            };
        }
        if arg.chars().any(char::is_whitespace) {
            return String::new();
        }
        if let Some(completion) = command_completion(value) {
            let completion_lower = completion.to_ascii_lowercase();
            if completion_lower.starts_with(&lower) {
                return completion_lower[lower.len()..].to_string();
            }
        }
        return String::new();
    }
    let token = rest;
    let Some((name, _action)) = unique_command_for_token(token) else {
        return String::new();
    };
    if token != name {
        return name[token.len()..].to_string();
    }
    match name {
        "sort" => SORT_ARG_HINT.to_string(),
        "sidebar" => SIDEBAR_ARG_HINT.to_string(),
        _ => String::new(),
    }
}

fn command_usage(value: &str) -> Option<&'static str> {
    let trimmed = value.trim().to_ascii_lowercase();
    let rest = trimmed.strip_prefix('/')?;
    let token = rest.split_whitespace().next().unwrap_or("");
    let (name, _action) = unique_command_for_token(token)?;
    match name {
        "sort" => Some("Usage: /sort [newest | oldest | largest | smallest]"),
        "sidebar" => Some("Usage: /sidebar [enter | collapse]"),
        _ => None,
    }
}

pub fn normalize_search(value: &str) -> String {
    value.trim().trim_start_matches('/').trim().to_string()
}

fn empty_rect() -> Rect {
    Rect {
        x: 0,
        y: 0,
        width: 0,
        height: 0,
    }
}

fn rect_contains(rect: Rect, col: u16, row: u16) -> bool {
    rect.width > 0
        && rect.height > 0
        && col >= rect.x
        && col < rect.x.saturating_add(rect.width)
        && row >= rect.y
        && row < rect.y.saturating_add(rect.height)
}

pub fn custom_model_option() -> ModelOption {
    ModelOption {
        id: "__custom__".to_string(),
        label: "Custom model ID…".to_string(),
        description: Some("Enter an alias or ID manually".to_string()),
    }
}

pub fn home_items(config: &ai::AiConfig) -> Vec<HomeItem> {
    let mut items: Vec<HomeItem> = config
        .connections
        .iter()
        .cloned()
        .map(HomeItem::Connection)
        .collect();
    items.extend(ai::AiProviderId::ALL.into_iter().map(HomeItem::Provider));
    items
}

pub fn filtered_model_indices(models: &[ModelOption], search: &str) -> Vec<usize> {
    let needle = search.trim().to_ascii_lowercase();
    if needle.is_empty() {
        return (0..models.len()).collect();
    }
    models
        .iter()
        .enumerate()
        .filter(|(_, option)| {
            option.id.to_ascii_lowercase().contains(&needle)
                || option.label.to_ascii_lowercase().contains(&needle)
                || option
                    .description
                    .as_deref()
                    .map(|desc| desc.to_ascii_lowercase().contains(&needle))
                    .unwrap_or(false)
        })
        .map(|(index, _)| index)
        .collect()
}

fn env_var_present(var: &str) -> bool {
    std::env::var(var)
        .map(|value| !value.trim().is_empty())
        .unwrap_or(false)
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ModalClick {
    ConnectHomeRow(usize),
    ConnectChoice(usize),
    ConnectContinue,
    ConnectBack,
    ConnectModelRow(usize),
    ConfirmCancel,
    ConfirmConfirm,
    ConsentCancel,
    ConsentConfirm,
    ThemeRow(usize),
}

pub enum TuiEvent {
    Key(KeyEvent),
    Mouse(MouseEvent),
    Paste(String),
    Resize,
    Tick,
    PreviewLoaded(Result<PreviewReport, String>),
    DeleteFinished(CleanupReport),
    ApiModelsLoaded {
        provider: ai::AiProviderId,
        auth: PendingAuth,
        result: Result<Vec<ModelOption>, String>,
    },
    CliCheckLoaded {
        provider: ai::AiProviderId,
        result: Result<Vec<ModelOption>, String>,
    },
    AiProgress {
        key: SessionKey,
        result: Result<(String, String), String>,
    },
    AiFinished {
        cancelled: bool,
        succeeded: usize,
        failed: usize,
        last_error: Option<String>,
    },
    OpenInOpencodeFinished {
        key: SessionKey,
        result: Result<crate::transfer::OpenInOpencodeOutcome, String>,
    },
}

pub struct App {
    pub ctx: AppContext,
    pub tx: UnboundedSender<TuiEvent>,
    pub service: Arc<CleanupService>,
    pub report: PreviewReport,
    pub loading: bool,
    pub deleting: bool,
    pub filter: Filter,
    pub sort: SortMode,
    pub active: usize,
    pub scroll: usize,
    pub selected: HashSet<SessionKey>,
    pub query: String,
    pub prompt_active: bool,
    pub prompt_value: String,
    pub inspector_open: bool,
    pub modal: Option<Modal>,
    pub toast: Option<Toast>,
    pub ai_config: ai::AiConfig,
    pub generation: Option<GenerationState>,
    pub ai_errors: HashMap<SessionKey, String>,
    pub should_quit: bool,
    pub now_ms: i64,
    pub term_width: u16,
    pub term_height: u16,
    pub focus: FocusArea,
    pub sidebar_collapsed: bool,
    pub sidebar_index: usize,
    pub sort_menu_open: bool,
    pub sort_menu_index: usize,
    pub sort_button_rect: Cell<Rect>,
    pub sort_option_rects: RefCell<Vec<(SortMode, Rect)>>,
    pub sidebar_rect: Cell<Rect>,
    pub sidebar_row_rects: RefCell<Vec<(Filter, Rect)>>,
    pub session_row_rects: RefCell<Vec<(SessionKey, Rect)>>,
    pub prompt_rect: Cell<Rect>,
    pub connect_button_rect: Cell<Rect>,
    pub sidebar_model_rect: Cell<Rect>,
    pub sidebar_hint_rect: Cell<Rect>,
    pub modal_hotspots: RefCell<Vec<(ModalClick, Rect)>>,
    pub last_session_click: Option<(Instant, SessionKey)>,
    pub opencode_open: Option<SessionKey>,
    pub opencode_button_rect: Cell<Rect>,
    pub theme: ThemePalette,
    pub theme_name: String,
    pub theme_persist_path: Option<PathBuf>,
}

impl App {
    pub fn new(
        ctx: AppContext,
        tx: UnboundedSender<TuiEvent>,
        service: Arc<CleanupService>,
    ) -> Self {
        let theme_path = theme::theme_preference_path();
        let (theme_name, theme) = theme::load_theme_from(&theme_path);
        Self {
            ctx,
            tx,
            service,
            report: PreviewReport::empty(now_ms()),
            loading: true,
            deleting: false,
            filter: Filter::All,
            sort: SortMode::Newest,
            active: 0,
            scroll: 0,
            selected: HashSet::new(),
            query: String::new(),
            prompt_active: false,
            prompt_value: String::new(),
            inspector_open: false,
            modal: None,
            toast: None,
            ai_config: ai::load_config(),
            generation: None,
            ai_errors: HashMap::new(),
            should_quit: false,
            now_ms: now_ms(),
            term_width: 120,
            term_height: 36,
            focus: FocusArea::Sessions,
            sidebar_collapsed: false,
            sidebar_index: 0,
            sort_menu_open: false,
            sort_menu_index: 0,
            sort_button_rect: Cell::new(empty_rect()),
            sort_option_rects: RefCell::new(Vec::new()),
            sidebar_rect: Cell::new(empty_rect()),
            sidebar_row_rects: RefCell::new(Vec::new()),
            session_row_rects: RefCell::new(Vec::new()),
            prompt_rect: Cell::new(empty_rect()),
            connect_button_rect: Cell::new(empty_rect()),
            sidebar_model_rect: Cell::new(empty_rect()),
            sidebar_hint_rect: Cell::new(empty_rect()),
            modal_hotspots: RefCell::new(Vec::new()),
            last_session_click: None,
            opencode_open: None,
            opencode_button_rect: Cell::new(empty_rect()),
            theme,
            theme_name,
            theme_persist_path: Some(theme_path),
        }
    }

    pub fn sidebar_available(&self) -> bool {
        self.term_width >= 92
    }

    pub fn sidebar_visible(&self) -> bool {
        self.sidebar_available() && !self.sidebar_collapsed
    }

    pub fn set_terminal_size(&mut self, width: u16, height: u16) {
        self.term_width = width;
        self.term_height = height;
        if self.focus == FocusArea::Sidebar && !self.sidebar_visible() {
            self.focus = FocusArea::Sessions;
        }
        self.clamp_active();
        self.ensure_visible();
    }

    fn sync_sidebar_index(&mut self) {
        self.sidebar_index = Filter::ORDER
            .iter()
            .position(|filter| *filter == self.filter)
            .unwrap_or(0);
    }

    fn apply_sort(&mut self, mode: SortMode, notify: bool) {
        self.sort = mode;
        self.sort_menu_open = false;
        self.reset_navigation();
        self.ensure_visible();
        if notify {
            self.toast(format!("Sort: {}", mode.label()), ToastTone::Info);
        }
    }

    fn apply_sort_command(&mut self, command: SortCommand) {
        let mode = match command {
            SortCommand::Cycle => {
                let index = SortMode::ORDER
                    .iter()
                    .position(|mode| *mode == self.sort)
                    .unwrap_or(0);
                SortMode::ORDER[(index + 1) % SortMode::ORDER.len()]
            }
            SortCommand::Set(mode) => mode,
        };
        self.apply_sort(mode, true);
    }

    fn enter_sidebar(&mut self) {
        if !self.sidebar_available() {
            self.toast(
                "Sidebar needs at least 92 columns — widen the terminal",
                ToastTone::Warning,
            );
            return;
        }
        self.sidebar_collapsed = false;
        self.focus = FocusArea::Sidebar;
        self.sort_menu_open = false;
        self.sync_sidebar_index();
    }

    fn collapse_sidebar(&mut self, notify: bool) {
        let was_visible = self.sidebar_visible();
        self.sidebar_collapsed = true;
        self.focus = FocusArea::Sessions;
        self.sort_menu_open = false;
        if notify {
            if was_visible {
                self.toast(
                    "Sidebar collapsed · press ← or run /sidebar to reopen",
                    ToastTone::Info,
                );
            } else {
                self.toast("Sidebar collapsed", ToastTone::Info);
            }
        }
    }

    fn apply_sidebar_command(&mut self, command: SidebarCommand) {
        match command {
            SidebarCommand::Enter => self.enter_sidebar(),
            SidebarCommand::Collapse => self.collapse_sidebar(true),
            SidebarCommand::Toggle => {
                if !self.sidebar_available() {
                    self.toast(
                        "Sidebar needs at least 92 columns — widen the terminal",
                        ToastTone::Warning,
                    );
                } else if self.focus == FocusArea::Sidebar {
                    self.collapse_sidebar(true);
                } else {
                    self.enter_sidebar();
                }
            }
        }
    }

    fn move_sidebar(&mut self, delta: isize) {
        let current = Filter::ORDER
            .iter()
            .position(|filter| *filter == self.filter)
            .unwrap_or(self.sidebar_index.min(Filter::ORDER.len() - 1))
            as isize;
        let next = (current + delta).rem_euclid(Filter::ORDER.len() as isize) as usize;
        self.set_filter(Filter::ORDER[next]);
        self.focus = FocusArea::Sidebar;
    }

    fn apply_theme_preview(&mut self, name: &str) {
        if let Some(palette) = ThemePalette::for_name(name) {
            self.theme = palette;
            self.theme_name = name.to_string();
        }
    }

    fn apply_theme_selected(&mut self, name: &str, persist: bool) -> Result<(), String> {
        let Some(_) = ThemePalette::for_name(name) else {
            return Err(format!("unknown theme '{name}'"));
        };
        self.apply_theme_preview(name);
        if persist {
            if let Some(path) = &self.theme_persist_path {
                theme::save_theme_to(path, &self.theme_name)?;
            }
        }
        Ok(())
    }

    fn open_theme_picker(&mut self) {
        let current = self.theme_name.clone();
        let index = theme::filtered_themes("")
            .iter()
            .position(|name| *name == current)
            .unwrap_or(0);
        self.modal = Some(Modal::Themes {
            search: String::new(),
            index,
            original: current,
        });
    }

    fn handle_theme_key(&mut self, search: String, index: usize, original: String, key: KeyEvent) {
        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
        let alt = key.modifiers.contains(KeyModifiers::ALT);
        let filtered = theme::filtered_themes(&search);
        match key.code {
            KeyCode::Esc => {
                self.apply_theme_preview(&original);
                self.modal = None;
            }
            KeyCode::Up | KeyCode::Down => {
                let up = key.code == KeyCode::Up;
                if filtered.is_empty() {
                    self.modal = Some(Modal::Themes {
                        search,
                        index: 0,
                        original,
                    });
                    return;
                }
                let current = index.min(filtered.len() - 1) as isize;
                let delta = if up { -1 } else { 1 };
                let next = (current + delta).rem_euclid(filtered.len() as isize) as usize;
                let preview = filtered[next].to_string();
                self.modal = Some(Modal::Themes {
                    search,
                    index: next,
                    original,
                });
                self.apply_theme_preview(&preview);
            }
            KeyCode::Enter => {
                if let Some(name) = filtered.get(index.min(filtered.len().saturating_sub(1))) {
                    let name = name.to_string();
                    match self.apply_theme_selected(&name, true) {
                        Ok(()) => {
                            self.modal = None;
                            self.toast(format!("Theme: {name}"), ToastTone::Success);
                        }
                        Err(error) => {
                            self.toast(
                                format!("Theme applied, but could not save preference: {error}"),
                                ToastTone::Warning,
                            );
                            self.modal = Some(Modal::Themes {
                                search,
                                index,
                                original,
                            });
                        }
                    }
                } else {
                    self.modal = Some(Modal::Themes {
                        search,
                        index,
                        original,
                    });
                }
            }
            KeyCode::Backspace => {
                let mut next_search = search;
                next_search.pop();
                let next_filtered = theme::filtered_themes(&next_search);
                let preview = next_filtered
                    .first()
                    .map(|name| name.to_string())
                    .unwrap_or_else(|| original.clone());
                self.modal = Some(Modal::Themes {
                    search: next_search,
                    index: 0,
                    original,
                });
                self.apply_theme_preview(&preview);
            }
            KeyCode::Char(ch) if !ctrl && !alt => {
                if search.chars().count() >= 40 {
                    self.modal = Some(Modal::Themes {
                        search,
                        index,
                        original,
                    });
                    return;
                }
                let mut next_search = search;
                next_search.push(ch);
                let next_filtered = theme::filtered_themes(&next_search);
                let preview = next_filtered
                    .first()
                    .map(|name| name.to_string())
                    .unwrap_or_else(|| original.clone());
                self.modal = Some(Modal::Themes {
                    search: next_search,
                    index: 0,
                    original,
                });
                self.apply_theme_preview(&preview);
            }
            _ => {
                self.modal = Some(Modal::Themes {
                    search,
                    index,
                    original,
                });
            }
        }
    }

    fn start_open_in_opencode(&mut self) {
        if self.opencode_open.is_some() {
            self.toast(
                "Opening the selected chat in OpenCode is already in progress…",
                ToastTone::Info,
            );
            return;
        }
        if self.deleting || self.generation.is_some() {
            self.toast(
                "Wait for the current operation to finish before opening OpenCode",
                ToastTone::Warning,
            );
            return;
        }
        let Some(session) = self.active_session().cloned() else {
            self.toast("Select a chat first", ToastTone::Warning);
            return;
        };
        let Some(project) = session
            .project
            .clone()
            .filter(|project| !project.trim().is_empty())
        else {
            self.toast(
                "This chat does not report a project directory to open OpenCode in",
                ToastTone::Warning,
            );
            return;
        };
        let ctx = self.ctx.clone();
        let tx = self.tx.clone();
        let key = session.key();
        self.opencode_open = Some(key.clone());
        self.toast(
            "Compacting context and opening OpenCode in a new terminal…",
            ToastTone::Info,
        );
        let agent = session.agent;
        let session_id = session.id.clone();
        let profile = session.profile.clone();
        tokio::spawn(async move {
            let result = crate::transfer::open_compacted_in_opencode(
                &ctx,
                agent,
                &session_id,
                Some(&profile),
                std::path::Path::new(&project),
            )
            .await
            .map_err(|error| error.to_string());
            let _ = tx.send(TuiEvent::OpenInOpencodeFinished { key, result });
        });
    }

    fn open_sort_menu(&mut self) {
        if self.generation.is_some() || self.deleting || self.modal.is_some() {
            return;
        }
        self.prompt_active = false;
        self.prompt_value.clear();
        self.sort_menu_open = true;
        self.sort_menu_index = SortMode::ORDER
            .iter()
            .position(|mode| *mode == self.sort)
            .unwrap_or(0);
    }

    fn open_prompt_from_click(&mut self) {
        if self.generation.is_some() || self.deleting {
            return;
        }
        self.sort_menu_open = false;
        self.focus = FocusArea::Sessions;
        if !self.prompt_active {
            self.prompt_active = true;
            self.prompt_value = self.query.clone();
        }
    }

    fn handle_modal_mouse(&mut self, mut modal: Modal, mouse: MouseEvent) {
        match mouse.kind {
            MouseEventKind::Down(MouseButton::Left) => {
                let hit = self
                    .modal_hotspots
                    .borrow()
                    .iter()
                    .find(|(_, rect)| rect_contains(*rect, mouse.column, mouse.row))
                    .map(|(action, _)| action.clone());
                if let Some(action) = hit {
                    self.handle_modal_click(modal, action);
                } else {
                    self.modal = Some(modal);
                }
            }
            MouseEventKind::ScrollUp | MouseEventKind::ScrollDown => {
                let up = matches!(mouse.kind, MouseEventKind::ScrollUp);
                let mut theme_preview: Option<String> = None;
                match &mut modal {
                    Modal::Help { scroll } => {
                        *scroll = if up {
                            scroll.saturating_sub(2)
                        } else {
                            scroll.saturating_add(2)
                        };
                    }
                    Modal::Result { scroll, .. } => {
                        *scroll = if up {
                            scroll.saturating_sub(2)
                        } else {
                            scroll.saturating_add(2)
                        };
                    }
                    Modal::Connect(state) => {
                        if let ConnectStage::Models {
                            models,
                            index,
                            search,
                            ..
                        } = &mut state.stage
                        {
                            let filtered = filtered_model_indices(models, search);
                            if !filtered.is_empty() {
                                let current = (*index).min(filtered.len() - 1) as isize;
                                let next = if up {
                                    (current - 1).rem_euclid(filtered.len() as isize)
                                } else {
                                    (current + 1) % filtered.len() as isize
                                };
                                *index = next as usize;
                            }
                        }
                    }
                    Modal::Themes {
                        search,
                        index,
                        original,
                    } => {
                        let filtered = theme::filtered_themes(search);
                        if filtered.is_empty() {
                            theme_preview = Some(original.clone());
                        } else {
                            let current = (*index).min(filtered.len() - 1) as isize;
                            let next = if up {
                                (current - 1).rem_euclid(filtered.len() as isize)
                            } else {
                                (current + 1) % filtered.len() as isize
                            };
                            *index = next as usize;
                            theme_preview = Some(filtered[next as usize].to_string());
                        }
                    }
                    _ => {}
                }
                self.modal = Some(modal);
                if let Some(name) = theme_preview {
                    self.apply_theme_preview(&name);
                }
            }
            _ => self.modal = Some(modal),
        }
    }

    fn handle_modal_click(&mut self, modal: Modal, action: ModalClick) {
        let enter = KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE);
        let escape = KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE);
        match (modal, action) {
            (Modal::Connect(_), ModalClick::ConnectHomeRow(index)) => {
                self.handle_modal_key(
                    Modal::Connect(ConnectState {
                        stage: ConnectStage::Home { index },
                    }),
                    enter,
                );
            }
            (Modal::Connect(state), ModalClick::ConnectChoice(choice_index)) => {
                if let ConnectStage::ApiKey {
                    provider,
                    mode: KeyMode::Choose,
                    value,
                    index,
                    env_available,
                    busy,
                    error,
                } = state.stage
                {
                    let stage = ConnectStage::ApiKey {
                        provider,
                        mode: KeyMode::Choose,
                        value,
                        index: choice_index.min(1),
                        env_available,
                        busy,
                        error,
                    };
                    self.handle_modal_key(Modal::Connect(ConnectState { stage }), enter);
                    let _ = index;
                } else {
                    self.modal = Some(Modal::Connect(state));
                }
            }
            (Modal::Connect(state), ModalClick::ConnectContinue) => {
                let allowed = matches!(
                    &state.stage,
                    ConnectStage::ApiKey {
                        mode: KeyMode::Input,
                        busy: false,
                        ..
                    } | ConnectStage::Custom { .. }
                        | ConnectStage::CliError { .. }
                );
                if allowed {
                    self.handle_modal_key(Modal::Connect(state), enter);
                } else {
                    self.modal = Some(Modal::Connect(state));
                }
            }
            (Modal::Connect(state), ModalClick::ConnectBack) => {
                self.handle_modal_key(Modal::Connect(state), escape);
            }
            (Modal::Connect(state), ModalClick::ConnectModelRow(filtered_index)) => {
                if let ConnectStage::Models {
                    provider,
                    auth,
                    models,
                    index,
                    search,
                    error,
                } = state.stage
                {
                    let stage = ConnectStage::Models {
                        provider,
                        auth,
                        models,
                        index: filtered_index,
                        search,
                        error,
                    };
                    self.handle_modal_key(Modal::Connect(ConnectState { stage }), enter);
                    let _ = index;
                } else {
                    self.modal = Some(Modal::Connect(state));
                }
            }
            (Modal::ConfirmDelete { .. }, ModalClick::ConfirmCancel) => {
                // Clicking Cancel closes the confirmation and does nothing.
            }
            (Modal::ConfirmDelete { targets, focus, .. }, ModalClick::ConfirmConfirm) => {
                let focus = if focus == ConfirmFocus::Cancel {
                    ConfirmFocus::Confirm
                } else {
                    ConfirmFocus::Confirm
                };
                self.handle_modal_key(
                    Modal::ConfirmDelete {
                        targets,
                        focus,
                        typing: None,
                        type_error: None,
                    },
                    enter,
                );
            }
            (Modal::AiConsent { .. }, ModalClick::ConsentCancel) => {}
            (Modal::AiConsent { targets, .. }, ModalClick::ConsentConfirm) => {
                self.confirm_ai_consent(targets);
            }
            (
                Modal::Themes {
                    search,
                    index,
                    original,
                },
                ModalClick::ThemeRow(row),
            ) => {
                let filtered = theme::filtered_themes(&search);
                if let Some(name) = filtered.get(row).copied() {
                    let name = name.to_string();
                    match self.apply_theme_selected(&name, true) {
                        Ok(()) => {
                            self.modal = None;
                            self.toast(format!("Theme: {name}"), ToastTone::Success);
                        }
                        Err(error) => {
                            self.toast(
                                format!("Theme applied, but could not save preference: {error}"),
                                ToastTone::Warning,
                            );
                            self.modal = Some(Modal::Themes {
                                search,
                                index,
                                original,
                            });
                        }
                    }
                } else {
                    self.modal = Some(Modal::Themes {
                        search,
                        index,
                        original,
                    });
                }
            }
            (modal, _) => self.modal = Some(modal),
        }
    }

    fn handle_sort_menu_key(&mut self, key: KeyEvent) {
        let count = SortMode::ORDER.len() as isize;
        match key.code {
            KeyCode::Esc => self.sort_menu_open = false,
            KeyCode::Up | KeyCode::Char('k') => {
                let current = self.sort_menu_index.min(SortMode::ORDER.len() - 1) as isize;
                self.sort_menu_index = (current - 1).rem_euclid(count) as usize;
            }
            KeyCode::Down | KeyCode::Char('j') => {
                let current = self.sort_menu_index.min(SortMode::ORDER.len() - 1) as isize;
                self.sort_menu_index = (current + 1).rem_euclid(count) as usize;
            }
            KeyCode::Enter | KeyCode::Char(' ') => {
                if let Some(mode) = SortMode::ORDER.get(self.sort_menu_index).copied() {
                    self.apply_sort(mode, false);
                }
            }
            KeyCode::Char('s') => {
                self.sort_menu_open = false;
                self.cycle_sort();
            }
            _ => self.sort_menu_open = false,
        }
    }

    fn handle_mouse(&mut self, mouse: MouseEvent) {
        if let Some(modal) = self.modal.take() {
            self.handle_modal_mouse(modal, mouse);
            return;
        }
        if self.deleting {
            return;
        }
        let col = mouse.column;
        let row = mouse.row;
        match mouse.kind {
            MouseEventKind::Down(MouseButton::Left) => {
                if self.sort_menu_open {
                    let option = self
                        .sort_option_rects
                        .borrow()
                        .iter()
                        .find(|(_, rect)| rect_contains(*rect, col, row))
                        .map(|(mode, _)| *mode);
                    if let Some(mode) = option {
                        self.apply_sort(mode, true);
                    } else {
                        self.sort_menu_open = false;
                    }
                    return;
                }
                if rect_contains(self.sort_button_rect.get(), col, row) {
                    self.open_sort_menu();
                    return;
                }
                if rect_contains(self.opencode_button_rect.get(), col, row) {
                    self.start_open_in_opencode();
                    return;
                }
                if rect_contains(self.connect_button_rect.get(), col, row)
                    || rect_contains(self.sidebar_model_rect.get(), col, row)
                {
                    self.open_connect();
                    return;
                }
                if self.sidebar_visible() && rect_contains(self.sidebar_hint_rect.get(), col, row) {
                    if self.focus == FocusArea::Sidebar {
                        self.focus = FocusArea::Sessions;
                    } else {
                        self.enter_sidebar();
                    }
                    return;
                }
                if rect_contains(self.prompt_rect.get(), col, row) {
                    self.open_prompt_from_click();
                    return;
                }
                let session_hit = self
                    .session_row_rects
                    .borrow()
                    .iter()
                    .find(|(_, rect)| rect_contains(*rect, col, row))
                    .map(|(key, _)| key.clone());
                if let Some(key) = session_hit {
                    if let Some(position) = self
                        .filtered_indices()
                        .iter()
                        .position(|index| self.report.sessions[*index].key() == key)
                    {
                        self.active = position;
                        self.ensure_visible();
                    }
                    self.focus = FocusArea::Sessions;
                    self.sync_sidebar_index();
                    self.sort_menu_open = false;
                    let now = Instant::now();
                    let is_double = self
                        .last_session_click
                        .as_ref()
                        .map(|(last_time, last_key)| {
                            *last_key == key
                                && now.duration_since(*last_time) <= Duration::from_millis(450)
                        })
                        .unwrap_or(false);
                    if is_double {
                        self.inspector_open = !self.inspector_open;
                        self.last_session_click = None;
                    } else {
                        self.last_session_click = Some((now, key));
                    }
                    return;
                }
                if self.sidebar_visible() {
                    let row_hit = self
                        .sidebar_row_rects
                        .borrow()
                        .iter()
                        .find(|(_, rect)| rect_contains(*rect, col, row))
                        .map(|(filter, _)| *filter);
                    if let Some(filter) = row_hit {
                        self.focus = FocusArea::Sidebar;
                        self.sync_sidebar_index();
                        self.set_filter(filter);
                        return;
                    }
                    if rect_contains(self.sidebar_rect.get(), col, row) {
                        self.focus = FocusArea::Sidebar;
                        self.sync_sidebar_index();
                        self.sort_menu_open = false;
                        return;
                    }
                }
            }
            MouseEventKind::ScrollUp | MouseEventKind::ScrollDown => {
                let delta: isize = if matches!(mouse.kind, MouseEventKind::ScrollUp) {
                    -1
                } else {
                    1
                };
                if self.generation.is_some() || self.prompt_active || self.sort_menu_open {
                    return;
                }
                if self.focus == FocusArea::Sidebar {
                    self.move_sidebar(delta);
                } else {
                    self.move_active(delta);
                }
            }
            _ => {}
        }
    }

    pub fn toast(&mut self, text: impl Into<String>, tone: ToastTone) {
        self.toast = Some(Toast {
            text: text.into(),
            tone,
            expires_at_ms: now_ms() + 5000,
        });
    }

    pub fn refresh_preview(&mut self) {
        self.loading = true;
        let service = Arc::clone(&self.service);
        let tx = self.tx.clone();
        tokio::spawn(async move {
            let mut report = service.preview().await;
            apply_cached_summaries(&mut report);
            let _ = tx.send(TuiEvent::PreviewLoaded(Ok(report)));
        });
    }

    pub fn effective_query(&self) -> String {
        if self.prompt_active {
            if command_like(&self.prompt_value) {
                String::new()
            } else {
                normalize_search(&self.prompt_value)
            }
        } else {
            self.query.clone()
        }
    }

    pub fn filtered_indices(&self) -> Vec<usize> {
        let query = self.effective_query().to_ascii_lowercase();
        let terms: Vec<&str> = query.split_whitespace().collect();
        let mut indices: Vec<usize> = self
            .report
            .sessions
            .iter()
            .enumerate()
            .filter(|(_, session)| match self.filter {
                Filter::All => true,
                Filter::Agent(agent) => session.agent == agent,
            })
            .filter(|(_, session)| {
                if terms.is_empty() {
                    return true;
                }
                let haystack = format!(
                    "{}\n{}\n{}\n{}\n{}\n{}",
                    session.summary,
                    session.local_summary.as_deref().unwrap_or(""),
                    session.preview.as_deref().unwrap_or(""),
                    session.id,
                    session.profile,
                    session.project.as_deref().unwrap_or(""),
                )
                .to_ascii_lowercase();
                terms.iter().all(|term| haystack.contains(term))
            })
            .map(|(index, _)| index)
            .collect();
        let sessions = &self.report.sessions;
        indices.sort_by(|a, b| {
            let sa = &sessions[*a];
            let sb = &sessions[*b];
            let order = match self.sort {
                SortMode::Newest => sb.updated_at_ms.cmp(&sa.updated_at_ms),
                SortMode::Oldest => sa.updated_at_ms.cmp(&sb.updated_at_ms),
                SortMode::Largest => sb.size_bytes.unwrap_or(0).cmp(&sa.size_bytes.unwrap_or(0)),
                SortMode::Smallest => sa
                    .size_bytes
                    .unwrap_or(u64::MAX)
                    .cmp(&sb.size_bytes.unwrap_or(u64::MAX)),
            };
            order
                .then_with(|| sa.agent.cmp(&sb.agent))
                .then_with(|| sa.id.cmp(&sb.id))
        });
        indices
    }

    pub fn active_session(&self) -> Option<&SessionRecord> {
        let indices = self.filtered_indices();
        if indices.is_empty() {
            return None;
        }
        let index = self.active.min(indices.len() - 1);
        indices
            .get(index)
            .and_then(|idx| self.report.sessions.get(*idx))
    }

    pub fn selected_count(&self) -> usize {
        self.report
            .sessions
            .iter()
            .filter(|session| self.selected.contains(&session.key()))
            .count()
    }

    pub fn target_sessions(&self) -> Vec<SessionRecord> {
        let chosen: Vec<SessionRecord> = self
            .report
            .sessions
            .iter()
            .filter(|session| self.selected.contains(&session.key()))
            .cloned()
            .collect();
        if !chosen.is_empty() {
            return chosen;
        }
        self.active_session().cloned().into_iter().collect()
    }

    pub fn reset_navigation(&mut self) {
        self.active = 0;
        self.scroll = 0;
    }

    pub fn list_height(&self) -> usize {
        (self.term_height as usize).saturating_sub(9).max(3)
    }

    pub fn clamp_active(&mut self) {
        let len = self.filtered_indices().len();
        if len == 0 {
            self.active = 0;
        } else if self.active >= len {
            self.active = len - 1;
        }
    }

    pub fn move_active(&mut self, delta: isize) {
        let len = self.filtered_indices().len();
        if len == 0 {
            return;
        }
        let current = self.active.min(len - 1) as isize;
        let next = (current + delta).clamp(0, len as isize - 1) as usize;
        self.active = next;
        self.ensure_visible();
    }

    pub fn ensure_visible(&mut self) {
        let indices = self.filtered_indices();
        if indices.is_empty() {
            self.scroll = 0;
            return;
        }
        let active_index = self.active.min(indices.len() - 1);
        let now = self.now_ms;
        let mut rows: Vec<(usize, usize, bool, usize)> = Vec::new(); // (filtered_idx or usize::MAX, start, is_session, height)
        let mut cursor = 0usize;
        let mut last_group: Option<String> = None;
        for (filtered_index, report_index) in indices.iter().enumerate() {
            let session = &self.report.sessions[*report_index];
            let group = group_label(session.updated_at_ms, now);
            if last_group.as_deref() != Some(group.as_str()) {
                rows.push((usize::MAX, cursor, false, 1));
                cursor += 1;
                last_group = Some(group);
            }
            rows.push((filtered_index, cursor, true, 3));
            cursor += 3;
        }
        let total_height = cursor;
        let height = self.list_height().max(3);
        let active_session_row = rows
            .iter()
            .find(|(idx, _, is_session, _)| *is_session && *idx == active_index)
            .copied();
        let max_scroll_raw = total_height.saturating_sub(height);
        let boundaries: Vec<usize> = rows
            .iter()
            .map(|(_, start, _, _)| *start)
            .filter(|start| *start <= max_scroll_raw)
            .collect();
        let max_scroll = boundaries.iter().copied().max().unwrap_or(0);
        let mut scroll = self.scroll.min(max_scroll);
        if let Some((_, start, _, row_height)) = active_session_row {
            let end = start + row_height;
            if start < scroll || end > scroll + height {
                let raw = end.saturating_sub(height).min(max_scroll_raw);
                let candidates: Vec<usize> = rows
                    .iter()
                    .map(|(_, row_start, _, _)| *row_start)
                    .filter(|row_start| *row_start <= start.min(raw))
                    .collect();
                scroll = candidates.into_iter().max().unwrap_or(0);
            }
        }
        self.scroll = scroll.min(max_scroll);
    }

    fn open_connect(&mut self) {
        self.modal = Some(Modal::Connect(ConnectState {
            stage: ConnectStage::Home { index: 0 },
        }));
    }

    fn open_delete(&mut self) {
        let targets = self.target_sessions();
        if targets.is_empty() {
            return;
        }
        if self.generation.is_some() || self.deleting {
            return;
        }
        self.modal = Some(Modal::ConfirmDelete {
            targets,
            focus: ConfirmFocus::Cancel,
            typing: None,
            type_error: None,
        });
    }

    fn needs_typed_confirmation(targets: &[SessionRecord]) -> bool {
        let total_size: u64 = targets
            .iter()
            .filter_map(|session| session.size_bytes)
            .sum();
        targets.len() > 5 || total_size > 1024 * 1024 * 1024
    }

    fn start_delete(&mut self, targets: Vec<SessionRecord>) {
        let keys: Vec<SessionKey> = targets.iter().map(SessionRecord::key).collect();
        self.deleting = true;
        self.modal = None;
        let service = Arc::clone(&self.service);
        let tx = self.tx.clone();
        tokio::spawn(async move {
            let report = service.cleanup(&keys).await;
            let verified: Vec<String> = report
                .items
                .iter()
                .filter(|item| matches!(item.status, CleanupStatus::VerifiedDeleted))
                .map(|item| item.key.to_string())
                .collect();
            if !verified.is_empty() {
                let _ = remove_ai_summaries(&verified);
            }
            let _ = tx.send(TuiEvent::DeleteFinished(report));
        });
    }

    pub fn start_ai_flow(&mut self) {
        if self.generation.is_some() {
            return;
        }
        let targets = self.target_sessions();
        if targets.is_empty() {
            return;
        }
        let Some(connection) = self.ai_config.active().cloned() else {
            self.toast("Connect a model first — opening /connect", ToastTone::Info);
            self.open_connect();
            return;
        };
        if !self.ai_config.is_consented(&connection.id) {
            self.modal = Some(Modal::AiConsent {
                targets: targets.iter().map(SessionRecord::key).collect(),
                focus: ConfirmFocus::Cancel,
            });
            return;
        }
        self.spawn_ai_generation(targets, connection);
    }

    fn spawn_ai_generation(&mut self, targets: Vec<SessionRecord>, connection: ai::AiConnection) {
        if targets.is_empty() {
            return;
        }
        let cancel = Arc::new(AtomicBool::new(false));
        let total = targets.len();
        self.generation = Some(GenerationState {
            total,
            processed: 0,
            succeeded: 0,
            failed: 0,
            current_key: targets.first().map(SessionRecord::key),
            last_error: None,
            cancel: Arc::clone(&cancel),
        });
        let ctx = self.ctx.clone();
        let tx = self.tx.clone();
        tokio::spawn(async move {
            let mut succeeded = 0usize;
            let mut failed = 0usize;
            let mut last_error: Option<String> = None;
            let mut cancelled = false;
            let model_display = format!(
                "{}/{}",
                connection.provider.slug(),
                if connection.model.is_empty() {
                    "default"
                } else {
                    connection.model.as_str()
                }
            );
            for session in &targets {
                if cancel.load(Ordering::Relaxed) {
                    cancelled = true;
                    break;
                }
                let key = session.key();
                let prompt = build_summary_prompt(session);
                let result = generate_summary(&ctx, &connection, &prompt).await;
                match result {
                    Ok(generated) => {
                        match ai::store_ai_summary(session, &generated.text, &connection) {
                            Ok(()) => {
                                succeeded += 1;
                                let _ = tx.send(TuiEvent::AiProgress {
                                    key,
                                    result: Ok((generated.text, model_display.clone())),
                                });
                            }
                            Err(error) => {
                                failed += 1;
                                last_error = Some(error.clone());
                                let _ = tx.send(TuiEvent::AiProgress {
                                    key,
                                    result: Err(error),
                                });
                            }
                        }
                    }
                    Err(error) => {
                        failed += 1;
                        last_error = Some(error.clone());
                        let _ = tx.send(TuiEvent::AiProgress {
                            key,
                            result: Err(error),
                        });
                    }
                }
                if cancel.load(Ordering::Relaxed) {
                    cancelled = true;
                    break;
                }
            }
            let _ = tx.send(TuiEvent::AiFinished {
                cancelled,
                succeeded,
                failed,
                last_error,
            });
        });
    }

    pub fn handle_event(&mut self, event: TuiEvent) {
        match event {
            TuiEvent::Key(key) => self.handle_key(key),
            TuiEvent::Mouse(mouse) => self.handle_mouse(mouse),
            TuiEvent::Paste(text) => self.handle_paste(text),
            TuiEvent::Resize => {
                if self.focus == FocusArea::Sidebar && !self.sidebar_visible() {
                    self.focus = FocusArea::Sessions;
                }
                self.ensure_visible();
            }
            TuiEvent::Tick => {
                self.now_ms = now_ms();
                if let Some(toast) = &self.toast {
                    if toast.expires_at_ms <= self.now_ms {
                        self.toast = None;
                    }
                }
                if self.focus == FocusArea::Sidebar && !self.sidebar_visible() {
                    self.focus = FocusArea::Sessions;
                }
                self.ensure_visible();
            }
            TuiEvent::PreviewLoaded(result) => match result {
                Ok(report) => {
                    self.loading = false;
                    let valid_keys: HashSet<SessionKey> =
                        report.sessions.iter().map(SessionRecord::key).collect();
                    self.selected.retain(|key| valid_keys.contains(key));
                    self.ai_errors.retain(|key, _| valid_keys.contains(key));
                    let issue_count = report.issues.len();
                    self.report = report;
                    self.clamp_active();
                    self.ensure_visible();
                    if issue_count > 0 {
                        self.toast(
                            format!("{issue_count} adapter note(s) — press ? for details"),
                            ToastTone::Warning,
                        );
                    }
                }
                Err(error) => {
                    self.loading = false;
                    self.toast(format!("Preview refresh failed: {error}"), ToastTone::Error);
                }
            },
            TuiEvent::DeleteFinished(report) => {
                self.deleting = false;
                let verified: Vec<&crate::model::CleanupItem> = report
                    .items
                    .iter()
                    .filter(|item| matches!(item.status, CleanupStatus::VerifiedDeleted))
                    .collect();
                for item in &verified {
                    self.selected.remove(&item.key);
                    self.ai_errors.remove(&item.key);
                }
                let lines = build_cleanup_result_lines(&report, &self.ctx);
                let summary = format!(
                    "Re-list verified: {} deleted · {} skipped · {} failed",
                    report.verified, report.skipped, report.failed
                );
                self.toast(
                    summary.clone(),
                    if report.failed > 0 {
                        ToastTone::Warning
                    } else {
                        ToastTone::Success
                    },
                );
                self.modal = Some(Modal::Result {
                    title: "Deletion results — verified by re-listing".to_string(),
                    tone: if report.failed > 0 {
                        ToastTone::Warning
                    } else {
                        ToastTone::Success
                    },
                    lines,
                    scroll: 0,
                });
                if !verified.is_empty() {
                    self.refresh_preview();
                }
            }
            TuiEvent::OpenInOpencodeFinished { key: _key, result } => {
                self.opencode_open = None;
                match result {
                    Ok(outcome) => self.toast(
                        format!(
                            "Opened in OpenCode (compacted context) — new terminal started ({} chars)",
                            outcome.handoff_chars
                        ),
                        ToastTone::Success,
                    ),
                    Err(error) => self.toast(
                        format!("Could not open in OpenCode: {error}"),
                        ToastTone::Error,
                    ),
                }
            }
            TuiEvent::ApiModelsLoaded {
                provider,
                auth,
                result,
            } => self.connect_api_models_loaded(provider, auth, result),
            TuiEvent::CliCheckLoaded { provider, result } => {
                self.connect_cli_loaded(provider, result)
            }
            TuiEvent::AiProgress { key, result } => {
                if let Some(generation) = self.generation.as_mut() {
                    generation.processed += 1;
                    generation.current_key = None;
                    match result {
                        Ok((text, model)) => {
                            generation.succeeded += 1;
                            self.ai_errors.remove(&key);
                            if let Some(session) = self
                                .report
                                .sessions
                                .iter_mut()
                                .find(|session| session.key() == key)
                            {
                                session.apply_ai_summary(text, model);
                            }
                        }
                        Err(error) => {
                            generation.failed += 1;
                            generation.last_error = Some(error.clone());
                            self.ai_errors.insert(key, error);
                        }
                    }
                }
            }
            TuiEvent::AiFinished {
                cancelled,
                succeeded,
                failed,
                last_error,
            } => {
                self.generation = None;
                if cancelled {
                    self.toast(
                        format!("AI summarization cancelled · {succeeded} added before stopping"),
                        ToastTone::Warning,
                    );
                } else if failed == 0 {
                    self.toast(
                        format!(
                            "Added {} AI {}",
                            succeeded,
                            if succeeded == 1 {
                                "summary"
                            } else {
                                "summaries"
                            }
                        ),
                        ToastTone::Success,
                    );
                } else if succeeded == 0 {
                    let detail = last_error.unwrap_or_else(|| "unknown error".to_string());
                    self.toast(
                        format!("AI summary failed: {}", truncate_simple(&detail, 110)),
                        ToastTone::Error,
                    );
                } else {
                    self.toast(
                        format!("Added {succeeded} AI summaries · {failed} failed"),
                        ToastTone::Warning,
                    );
                }
            }
        }
    }

    fn handle_paste(&mut self, text: String) {
        if matches!(self.modal, Some(Modal::Themes { .. })) {
            let Some(Modal::Themes {
                search,
                index,
                original,
            }) = self.modal.take()
            else {
                return;
            };
            let pasted: String = text
                .chars()
                .map(|ch| if ch.is_control() { ' ' } else { ch })
                .collect();
            let pasted = pasted.trim();
            if pasted.is_empty() {
                self.modal = Some(Modal::Themes {
                    search,
                    index,
                    original,
                });
                return;
            }
            let mut next_search = search;
            let remaining = 40usize.saturating_sub(next_search.chars().count());
            next_search.extend(pasted.chars().take(remaining));
            let next_filtered = theme::filtered_themes(&next_search);
            let preview = next_filtered
                .first()
                .map(|name| name.to_string())
                .unwrap_or_else(|| original.clone());
            self.modal = Some(Modal::Themes {
                search: next_search,
                index: 0,
                original,
            });
            self.apply_theme_preview(&preview);
            return;
        }
        if let Some(modal) = &mut self.modal {
            if let Modal::Connect(state) = modal {
                match &mut state.stage {
                    ConnectStage::ApiKey {
                        mode: KeyMode::Input,
                        busy: false,
                        value,
                        error,
                        ..
                    } => {
                        // Accept a raw pasted key (Cmd+V / Ctrl+V) but strip whitespace/newlines.
                        let pasted: String = text
                            .chars()
                            .filter(|ch| !ch.is_whitespace() && !ch.is_control())
                            .collect();
                        if pasted.is_empty() {
                            return;
                        }
                        let remaining = 4096usize.saturating_sub(value.chars().count());
                        value.extend(pasted.chars().take(remaining));
                        *error = None;
                    }
                    ConnectStage::Models {
                        search,
                        index,
                        error,
                        ..
                    } => {
                        let pasted: String = text
                            .chars()
                            .map(|ch| if ch.is_control() { ' ' } else { ch })
                            .collect();
                        let pasted = pasted.trim();
                        if pasted.is_empty() {
                            return;
                        }
                        let remaining = 120usize.saturating_sub(search.chars().count());
                        search.extend(pasted.chars().take(remaining));
                        *index = 0;
                        *error = None;
                    }
                    ConnectStage::Custom { value, error, .. } => {
                        let pasted: String = text
                            .chars()
                            .map(|ch| if ch.is_control() { ' ' } else { ch })
                            .collect();
                        let pasted = pasted.trim();
                        if pasted.is_empty() {
                            return;
                        }
                        let remaining = 200usize.saturating_sub(value.chars().count());
                        value.extend(pasted.chars().take(remaining));
                        *error = None;
                    }
                    _ => {}
                }
            }
            return;
        }
        let cleaned: String = text
            .chars()
            .filter(|ch| !ch.is_control() || *ch == ' ')
            .collect();
        if cleaned.is_empty() {
            return;
        }
        if self.prompt_active {
            let next = format!("{}{}", self.prompt_value, cleaned.replace('\n', " "));
            self.prompt_value = next.chars().take(160).collect();
            self.active = 0;
            self.scroll = 0;
            self.ensure_visible();
        }
    }

    fn handle_key(&mut self, key: KeyEvent) {
        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
        if ctrl && key.code == KeyCode::Char('c') {
            self.should_quit = true;
            return;
        }
        if let Some(modal) = self.modal.take() {
            self.handle_modal_key(modal, key);
            return;
        }
        if let Some(generation) = &self.generation {
            match key.code {
                KeyCode::Esc => {
                    generation.cancel.store(true, Ordering::Relaxed);
                    self.toast("Cancelling after the current request…", ToastTone::Info);
                }
                KeyCode::Up | KeyCode::Char('k') if !ctrl => self.move_active(-1),
                KeyCode::Down | KeyCode::Char('j') if !ctrl => self.move_active(1),
                _ => {}
            }
            return;
        }
        if self.prompt_active {
            self.handle_prompt_key(key);
            return;
        }
        if self.sort_menu_open {
            self.handle_sort_menu_key(key);
            return;
        }
        if self.focus == FocusArea::Sidebar {
            let alt = key.modifiers.contains(KeyModifiers::ALT);
            match key.code {
                KeyCode::Right | KeyCode::Esc | KeyCode::Enter | KeyCode::Char(' ') => {
                    self.focus = FocusArea::Sessions;
                }
                KeyCode::Up | KeyCode::Char('k') if !ctrl && !alt => {
                    self.move_sidebar(-1);
                }
                KeyCode::Down | KeyCode::Char('j') if !ctrl && !alt => {
                    self.move_sidebar(1);
                }
                KeyCode::Home | KeyCode::Char('g') => {
                    self.focus = FocusArea::Sidebar;
                    self.set_filter(Filter::ORDER[0]);
                }
                KeyCode::End | KeyCode::Char('G') => {
                    self.focus = FocusArea::Sidebar;
                    self.set_filter(Filter::ORDER[Filter::ORDER.len() - 1]);
                }
                KeyCode::Left | KeyCode::Tab | KeyCode::BackTab => {}
                KeyCode::Char('o') if !ctrl && !alt => self.start_open_in_opencode(),
                KeyCode::Char('/') => {
                    self.prompt_active = true;
                    self.prompt_value = "/".to_string();
                    self.query.clear();
                    self.reset_navigation();
                    self.ensure_visible();
                }
                KeyCode::Char('r') if !ctrl && !alt => self.refresh_preview(),
                KeyCode::Char('?') => self.modal = Some(Modal::Help { scroll: 0 }),
                KeyCode::Char('q') if !ctrl && !alt => self.should_quit = true,
                _ => {}
            }
            return;
        }
        if key.modifiers.contains(KeyModifiers::CONTROL)
            || key.modifiers.contains(KeyModifiers::ALT)
        {
            return;
        }
        let shift = key.modifiers.contains(KeyModifiers::SHIFT);
        match key.code {
            KeyCode::Char('q') => self.should_quit = true,
            KeyCode::Up | KeyCode::Char('k') => self.move_active(-1),
            KeyCode::Down | KeyCode::Char('j') => self.move_active(1),
            KeyCode::PageUp => self.move_active(-(self.list_height().max(1) as isize) / 3),
            KeyCode::PageDown => self.move_active((self.list_height().max(1) as isize) / 3),
            KeyCode::Home | KeyCode::Char('g') if !shift => {
                self.active = 0;
                self.ensure_visible();
            }
            KeyCode::End | KeyCode::Char('G') => {
                self.active = self.filtered_indices().len().saturating_sub(1);
                self.ensure_visible();
            }
            KeyCode::Char('g') if shift => {
                self.active = self.filtered_indices().len().saturating_sub(1);
                self.ensure_visible();
            }
            KeyCode::Left => {
                self.enter_sidebar();
            }
            KeyCode::Right => {
                self.focus = FocusArea::Sessions;
                self.sync_sidebar_index();
            }
            KeyCode::Char('/') => {
                self.prompt_active = true;
                self.prompt_value = "/".to_string();
                self.query.clear();
                self.reset_navigation();
                self.ensure_visible();
            }
            KeyCode::Char('1') => self.set_filter(Filter::All),
            KeyCode::Char('2') => self.set_filter(Filter::Agent(AgentKind::Codex)),
            KeyCode::Char('3') => self.set_filter(Filter::Agent(AgentKind::OpenCode)),
            KeyCode::Char('4') => self.set_filter(Filter::Agent(AgentKind::ClaudeCode)),
            KeyCode::Tab => self.cycle_filter(1),
            KeyCode::BackTab => self.cycle_filter(-1),
            KeyCode::Char('s') => self.cycle_sort(),
            KeyCode::Char(' ') => {
                if let Some(session) = self.active_session().cloned() {
                    let key = session.key();
                    if !self.selected.remove(&key) {
                        self.selected.insert(key);
                    }
                    let len = self.filtered_indices().len();
                    if self.active + 1 < len {
                        self.active += 1;
                    }
                    self.ensure_visible();
                }
            }
            KeyCode::Char('a') => {
                for report_index in self.filtered_indices() {
                    if let Some(session) = self.report.sessions.get(report_index) {
                        self.selected.insert(session.key());
                    }
                }
            }
            KeyCode::Char('c') => self.selected.clear(),
            KeyCode::Char('i') => self.start_ai_flow(),
            KeyCode::Char('o') => self.start_open_in_opencode(),
            KeyCode::Char('d') | KeyCode::Delete => self.open_delete(),
            KeyCode::Enter => {
                self.inspector_open = !self.inspector_open;
            }
            KeyCode::Char('r') => self.refresh_preview(),
            KeyCode::Char('?') => self.modal = Some(Modal::Help { scroll: 0 }),
            KeyCode::Esc => {
                if self.inspector_open {
                    self.inspector_open = false;
                } else if !self.selected.is_empty() {
                    self.selected.clear();
                } else if !self.query.is_empty() {
                    self.query.clear();
                    self.reset_navigation();
                    self.ensure_visible();
                } else if self.filter != Filter::All {
                    self.set_filter(Filter::All);
                }
            }
            _ => {}
        }
    }

    fn set_filter(&mut self, filter: Filter) {
        self.filter = filter;
        self.sync_sidebar_index();
        self.reset_navigation();
        self.ensure_visible();
    }

    fn cycle_filter(&mut self, direction: isize) {
        let index = Filter::ORDER
            .iter()
            .position(|item| *item == self.filter)
            .unwrap_or(0) as isize;
        let next = (index + direction).rem_euclid(Filter::ORDER.len() as isize) as usize;
        self.set_filter(Filter::ORDER[next]);
    }

    fn cycle_sort(&mut self) {
        self.apply_sort_command(SortCommand::Cycle);
    }

    fn handle_prompt_key(&mut self, key: KeyEvent) {
        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
        if key.code == KeyCode::Esc {
            self.prompt_active = false;
            self.prompt_value.clear();
            self.query.clear();
            self.reset_navigation();
            self.ensure_visible();
            return;
        }
        if key.code == KeyCode::Tab || key.code == KeyCode::Right {
            if let Some(completion) = command_completion(&self.prompt_value) {
                self.prompt_value = completion;
                self.query.clear();
                self.reset_navigation();
                self.ensure_visible();
            }
            return;
        }
        if key.code == KeyCode::Enter {
            let raw_value = self.prompt_value.clone();
            let mut value = raw_value.clone();
            if resolve_command(&value).is_none() {
                if let Some(completion) = command_completion(&value) {
                    value = completion;
                }
            }
            if let Some((action, _)) = resolve_command(&value) {
                self.prompt_active = false;
                self.prompt_value.clear();
                self.query.clear();
                self.reset_navigation();
                match action {
                    CommandAction::Connect => self.open_connect(),
                    CommandAction::Help => self.modal = Some(Modal::Help { scroll: 0 }),
                    CommandAction::Refresh => self.refresh_preview(),
                    CommandAction::Quit => self.should_quit = true,
                    CommandAction::OpenInOpencode => self.start_open_in_opencode(),
                    CommandAction::Themes => self.open_theme_picker(),
                    CommandAction::Sort(command) => self.apply_sort_command(command),
                    CommandAction::Sidebar(command) => self.apply_sidebar_command(command),
                }
            } else if let Some(usage) = command_usage(&raw_value) {
                self.prompt_active = false;
                self.prompt_value.clear();
                self.query.clear();
                self.reset_navigation();
                self.ensure_visible();
                self.toast(usage, ToastTone::Warning);
            } else {
                self.query = normalize_search(&value);
                self.prompt_active = false;
                self.prompt_value.clear();
                self.reset_navigation();
                self.ensure_visible();
            }
            return;
        }
        if key.code == KeyCode::Up {
            self.move_active(-1);
            return;
        }
        if key.code == KeyCode::Down {
            self.move_active(1);
            return;
        }
        if ctrl && key.code == KeyCode::Char('u') {
            self.prompt_value.clear();
            self.ensure_visible();
            return;
        }
        if ctrl || key.modifiers.contains(KeyModifiers::ALT) {
            return;
        }
        match key.code {
            KeyCode::Backspace => {
                self.prompt_value.pop();
                self.reset_navigation();
                self.ensure_visible();
            }
            KeyCode::Char(ch) => {
                if self.prompt_value.chars().count() < 160 {
                    self.prompt_value.push(ch);
                    self.reset_navigation();
                    self.ensure_visible();
                }
            }
            _ => {}
        }
    }

    fn handle_modal_key(&mut self, modal: Modal, key: KeyEvent) {
        match modal {
            Modal::Help { scroll } => match key.code {
                KeyCode::Esc | KeyCode::Char('?') | KeyCode::Char('q') | KeyCode::Enter => {}
                KeyCode::Up | KeyCode::Char('k') => {
                    self.modal = Some(Modal::Help {
                        scroll: scroll.saturating_sub(1),
                    });
                }
                KeyCode::Down | KeyCode::Char('j') => {
                    self.modal = Some(Modal::Help {
                        scroll: scroll.saturating_add(1),
                    });
                }
                KeyCode::PageUp => {
                    self.modal = Some(Modal::Help {
                        scroll: scroll.saturating_sub(12),
                    });
                }
                KeyCode::PageDown => {
                    self.modal = Some(Modal::Help {
                        scroll: scroll.saturating_add(12),
                    });
                }
                KeyCode::Home => self.modal = Some(Modal::Help { scroll: 0 }),
                KeyCode::End => {
                    self.modal = Some(Modal::Help {
                        scroll: usize::MAX / 2,
                    })
                }
                _ => self.modal = Some(Modal::Help { scroll }),
            },
            Modal::ConfirmDelete {
                targets,
                focus,
                typing,
                type_error,
            } => {
                if let Some(mut typed) = typing {
                    match key.code {
                        KeyCode::Esc => {
                            self.modal = Some(Modal::ConfirmDelete {
                                targets,
                                focus: ConfirmFocus::Cancel,
                                typing: None,
                                type_error: None,
                            });
                        }
                        KeyCode::Backspace => {
                            typed.pop();
                            self.modal = Some(Modal::ConfirmDelete {
                                targets,
                                focus,
                                typing: Some(typed),
                                type_error: None,
                            });
                        }
                        KeyCode::Char('u') if key.modifiers.contains(KeyModifiers::CONTROL) => {
                            self.modal = Some(Modal::ConfirmDelete {
                                targets,
                                focus,
                                typing: Some(String::new()),
                                type_error: None,
                            });
                        }
                        KeyCode::Enter => {
                            if typed.trim().eq_ignore_ascii_case("DELETE") {
                                self.start_delete(targets);
                            } else {
                                self.modal = Some(Modal::ConfirmDelete {
                                    targets,
                                    focus,
                                    typing: Some(typed),
                                    type_error: Some("Type DELETE exactly to confirm.".to_string()),
                                });
                            }
                        }
                        KeyCode::Char(ch)
                            if !key.modifiers.contains(KeyModifiers::CONTROL)
                                && !key.modifiers.contains(KeyModifiers::ALT) =>
                        {
                            if ch.is_ascii_alphabetic() && typed.chars().count() < 12 {
                                typed.push(ch.to_ascii_uppercase());
                            }
                            self.modal = Some(Modal::ConfirmDelete {
                                targets,
                                focus,
                                typing: Some(typed),
                                type_error: None,
                            });
                        }
                        _ => {
                            self.modal = Some(Modal::ConfirmDelete {
                                targets,
                                focus,
                                typing: Some(typed),
                                type_error,
                            });
                        }
                    }
                    return;
                }
                let needs_typing = Self::needs_typed_confirmation(&targets);
                match key.code {
                    KeyCode::Esc | KeyCode::Char('n') => {}
                    KeyCode::Tab | KeyCode::Left | KeyCode::Right | KeyCode::BackTab => {
                        let next = if focus == ConfirmFocus::Cancel {
                            ConfirmFocus::Confirm
                        } else {
                            ConfirmFocus::Cancel
                        };
                        self.modal = Some(Modal::ConfirmDelete {
                            targets,
                            focus: next,
                            typing: None,
                            type_error: None,
                        });
                    }
                    KeyCode::Char('y') if !key.modifiers.contains(KeyModifiers::CONTROL) => {
                        if needs_typing {
                            self.modal = Some(Modal::ConfirmDelete {
                                targets,
                                focus: ConfirmFocus::Confirm,
                                typing: Some(String::new()),
                                type_error: None,
                            });
                        } else {
                            self.start_delete(targets);
                        }
                    }
                    KeyCode::Enter => match focus {
                        ConfirmFocus::Cancel => {}
                        ConfirmFocus::Confirm => {
                            if needs_typing {
                                self.modal = Some(Modal::ConfirmDelete {
                                    targets,
                                    focus: ConfirmFocus::Confirm,
                                    typing: Some(String::new()),
                                    type_error: None,
                                });
                            } else {
                                self.start_delete(targets);
                            }
                        }
                    },
                    _ => {
                        self.modal = Some(Modal::ConfirmDelete {
                            targets,
                            focus,
                            typing: None,
                            type_error: None,
                        });
                    }
                }
            }
            Modal::AiConsent { targets, focus } => match key.code {
                KeyCode::Esc | KeyCode::Char('n') => {}
                KeyCode::Tab | KeyCode::Left | KeyCode::Right | KeyCode::BackTab => {
                    let next = if focus == ConfirmFocus::Cancel {
                        ConfirmFocus::Confirm
                    } else {
                        ConfirmFocus::Cancel
                    };
                    self.modal = Some(Modal::AiConsent {
                        targets,
                        focus: next,
                    });
                }
                KeyCode::Char('y') if !key.modifiers.contains(KeyModifiers::CONTROL) => {
                    self.confirm_ai_consent(targets);
                }
                KeyCode::Enter => match focus {
                    ConfirmFocus::Cancel => {}
                    ConfirmFocus::Confirm => self.confirm_ai_consent(targets),
                },
                _ => self.modal = Some(Modal::AiConsent { targets, focus }),
            },
            Modal::Result {
                title,
                tone,
                lines,
                scroll,
            } => match key.code {
                KeyCode::Esc | KeyCode::Enter | KeyCode::Char('q') => {}
                KeyCode::Up | KeyCode::Char('k') => {
                    self.modal = Some(Modal::Result {
                        title,
                        tone,
                        lines,
                        scroll: scroll.saturating_sub(1),
                    });
                }
                KeyCode::Down | KeyCode::Char('j') => {
                    self.modal = Some(Modal::Result {
                        title,
                        tone,
                        lines,
                        scroll: scroll.saturating_add(1),
                    });
                }
                KeyCode::PageUp => {
                    self.modal = Some(Modal::Result {
                        title,
                        tone,
                        lines,
                        scroll: scroll.saturating_sub(10),
                    });
                }
                KeyCode::PageDown => {
                    self.modal = Some(Modal::Result {
                        title,
                        tone,
                        lines,
                        scroll: scroll.saturating_add(10),
                    });
                }
                _ => {
                    self.modal = Some(Modal::Result {
                        title,
                        tone,
                        lines,
                        scroll,
                    })
                }
            },
            Modal::Themes {
                search,
                index,
                original,
            } => self.handle_theme_key(search, index, original, key),
            Modal::Connect(state) => self.handle_connect_key(state, key),
        }
    }

    fn confirm_ai_consent(&mut self, targets: Vec<SessionKey>) {
        let Some(connection) = self.ai_config.active().cloned() else {
            return;
        };
        if let Ok(config) = ai::mark_consented(&connection.id) {
            self.ai_config = config;
        }
        let sessions: Vec<SessionRecord> = targets
            .iter()
            .filter_map(|key| {
                self.report
                    .sessions
                    .iter()
                    .find(|session| &session.key() == key)
                    .cloned()
            })
            .collect();
        self.spawn_ai_generation(sessions, connection);
    }

    fn handle_connect_key(&mut self, state: ConnectState, key: KeyEvent) {
        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
        let alt = key.modifiers.contains(KeyModifiers::ALT);
        match state.stage {
            ConnectStage::Home { index } => {
                let items = home_items(&self.ai_config);
                let index = index.min(items.len().saturating_sub(1));
                match key.code {
                    KeyCode::Esc | KeyCode::Char('q') => {}
                    KeyCode::Up | KeyCode::Char('k') if !ctrl && !alt => {
                        let next = index.saturating_sub(1);
                        self.modal = Some(Modal::Connect(ConnectState {
                            stage: ConnectStage::Home { index: next },
                        }));
                    }
                    KeyCode::Down | KeyCode::Char('j') if !ctrl && !alt => {
                        let next = (index + 1).min(items.len().saturating_sub(1));
                        self.modal = Some(Modal::Connect(ConnectState {
                            stage: ConnectStage::Home { index: next },
                        }));
                    }
                    KeyCode::Char('x') | KeyCode::Delete => {
                        if let Some(HomeItem::Connection(connection)) = items.get(index) {
                            match remove_connection(&connection.id) {
                                Ok(config) => {
                                    let display = ai::connection_display_name(connection);
                                    self.ai_config = config;
                                    self.toast(format!("Removed {display}"), ToastTone::Info);
                                    let remaining = home_items(&self.ai_config);
                                    let clamped = index.min(remaining.len().saturating_sub(1));
                                    self.modal = Some(Modal::Connect(ConnectState {
                                        stage: ConnectStage::Home { index: clamped },
                                    }));
                                }
                                Err(error) => {
                                    self.toast(
                                        format!("Could not remove connection: {error}"),
                                        ToastTone::Error,
                                    );
                                    self.modal = Some(Modal::Connect(ConnectState {
                                        stage: ConnectStage::Home { index },
                                    }));
                                }
                            }
                        } else {
                            self.modal = Some(Modal::Connect(ConnectState {
                                stage: ConnectStage::Home { index },
                            }));
                        }
                    }
                    KeyCode::Enter => match items.get(index).cloned() {
                        Some(HomeItem::Connection(connection)) => {
                            match set_active_connection(&connection.id) {
                                Ok(config) => {
                                    let display = ai::connection_display_name(&connection);
                                    self.ai_config = config;
                                    self.toast(format!("Using {display}"), ToastTone::Success);
                                }
                                Err(error) => self.toast(
                                    format!("Could not switch connection: {error}"),
                                    ToastTone::Error,
                                ),
                            }
                        }
                        Some(HomeItem::Provider(provider)) => {
                            if provider.is_api() {
                                let env_available = provider
                                    .meta()
                                    .env_var
                                    .map(env_var_present)
                                    .unwrap_or(false);
                                let mode = if env_available {
                                    KeyMode::Choose
                                } else {
                                    KeyMode::Input
                                };
                                self.modal = Some(Modal::Connect(ConnectState {
                                    stage: ConnectStage::ApiKey {
                                        provider,
                                        mode,
                                        value: String::new(),
                                        index: 0,
                                        env_available,
                                        busy: false,
                                        error: None,
                                    },
                                }));
                            } else {
                                self.modal = Some(Modal::Connect(ConnectState {
                                    stage: ConnectStage::CliLoading { provider },
                                }));
                                self.spawn_cli_check(provider);
                            }
                        }
                        None => {}
                    },
                    _ => {
                        self.modal = Some(Modal::Connect(ConnectState {
                            stage: ConnectStage::Home { index },
                        }))
                    }
                }
            }
            ConnectStage::ApiKey {
                provider,
                mode,
                mut value,
                index,
                env_available,
                busy,
                error,
            } => {
                if busy {
                    if key.code == KeyCode::Esc {
                        self.modal = None;
                    } else {
                        self.modal = Some(Modal::Connect(ConnectState {
                            stage: ConnectStage::ApiKey {
                                provider,
                                mode,
                                value,
                                index,
                                env_available,
                                busy,
                                error,
                            },
                        }));
                    }
                    return;
                }
                let meta = provider.meta();
                match mode {
                    KeyMode::Choose => match key.code {
                        KeyCode::Esc => {
                            self.modal = Some(Modal::Connect(ConnectState {
                                stage: ConnectStage::Home { index: 0 },
                            }))
                        }
                        KeyCode::Up | KeyCode::Down | KeyCode::Char('k') | KeyCode::Char('j') => {
                            let next = if index == 0 { 1 } else { 0 };
                            self.modal = Some(Modal::Connect(ConnectState {
                                stage: ConnectStage::ApiKey {
                                    provider,
                                    mode,
                                    value,
                                    index: next,
                                    env_available,
                                    busy,
                                    error: None,
                                },
                            }));
                        }
                        KeyCode::Enter => {
                            if index == 0 {
                                let auth = PendingAuth {
                                    auth_mode: AuthMode::Env,
                                    secret: None,
                                    env_var: meta.env_var.map(str::to_string),
                                    choose_index: 0,
                                };
                                self.modal = Some(Modal::Connect(ConnectState {
                                    stage: ConnectStage::ApiKey {
                                        provider,
                                        mode,
                                        value: value.clone(),
                                        index,
                                        env_available,
                                        busy: true,
                                        error: None,
                                    },
                                }));
                                self.spawn_api_models(provider, auth);
                            } else {
                                self.modal = Some(Modal::Connect(ConnectState {
                                    stage: ConnectStage::ApiKey {
                                        provider,
                                        mode: KeyMode::Input,
                                        value: String::new(),
                                        index: 0,
                                        env_available,
                                        busy: false,
                                        error: None,
                                    },
                                }));
                            }
                        }
                        _ => {
                            self.modal = Some(Modal::Connect(ConnectState {
                                stage: ConnectStage::ApiKey {
                                    provider,
                                    mode,
                                    value,
                                    index,
                                    env_available,
                                    busy,
                                    error,
                                },
                            }));
                        }
                    },
                    KeyMode::Input => match key.code {
                        KeyCode::Esc => {
                            self.modal = Some(Modal::Connect(ConnectState {
                                stage: ConnectStage::Home { index: 0 },
                            }))
                        }
                        KeyCode::Char('u') if ctrl => {
                            value.clear();
                            self.modal = Some(Modal::Connect(ConnectState {
                                stage: ConnectStage::ApiKey {
                                    provider,
                                    mode,
                                    value,
                                    index,
                                    env_available,
                                    busy,
                                    error: None,
                                },
                            }));
                        }
                        KeyCode::Backspace => {
                            value.pop();
                            self.modal = Some(Modal::Connect(ConnectState {
                                stage: ConnectStage::ApiKey {
                                    provider,
                                    mode,
                                    value,
                                    index,
                                    env_available,
                                    busy,
                                    error: None,
                                },
                            }));
                        }
                        KeyCode::Enter => {
                            let secret = value.trim().to_string();
                            if secret.is_empty() {
                                self.modal = Some(Modal::Connect(ConnectState {
                                    stage: ConnectStage::ApiKey {
                                        provider,
                                        mode,
                                        value,
                                        index,
                                        env_available,
                                        busy: false,
                                        error: Some("Paste an API key to continue.".to_string()),
                                    },
                                }));
                            } else {
                                let auth = PendingAuth {
                                    auth_mode: AuthMode::Stored,
                                    secret: Some(secret.clone()),
                                    env_var: None,
                                    choose_index: index,
                                };
                                self.modal = Some(Modal::Connect(ConnectState {
                                    stage: ConnectStage::ApiKey {
                                        provider,
                                        mode,
                                        value,
                                        index,
                                        env_available,
                                        busy: true,
                                        error: None,
                                    },
                                }));
                                self.spawn_api_models(provider, auth);
                            }
                        }
                        KeyCode::Char(ch) if !ctrl && !alt => {
                            if !ch.is_control() && ch != ' ' && value.chars().count() < 4096 {
                                value.push(ch);
                            }
                            self.modal = Some(Modal::Connect(ConnectState {
                                stage: ConnectStage::ApiKey {
                                    provider,
                                    mode,
                                    value,
                                    index,
                                    env_available,
                                    busy,
                                    error: None,
                                },
                            }));
                        }
                        _ => {
                            self.modal = Some(Modal::Connect(ConnectState {
                                stage: ConnectStage::ApiKey {
                                    provider,
                                    mode,
                                    value,
                                    index,
                                    env_available,
                                    busy,
                                    error,
                                },
                            }));
                        }
                    },
                }
            }
            ConnectStage::Models {
                provider,
                auth,
                models,
                mut index,
                mut search,
                error,
            } => {
                let filtered = filtered_model_indices(&models, &search);
                index = index.min(filtered.len().saturating_sub(1));
                match key.code {
                    KeyCode::Esc => {
                        self.modal = Some(Modal::Connect(ConnectState {
                            stage: ConnectStage::Home { index: 0 },
                        }))
                    }
                    KeyCode::Up => {
                        let next = index.saturating_sub(1);
                        self.modal = Some(Modal::Connect(ConnectState {
                            stage: ConnectStage::Models {
                                provider,
                                auth,
                                models,
                                index: next,
                                search,
                                error: None,
                            },
                        }));
                    }
                    KeyCode::Down => {
                        let next = (index + 1).min(filtered.len().saturating_sub(1));
                        self.modal = Some(Modal::Connect(ConnectState {
                            stage: ConnectStage::Models {
                                provider,
                                auth,
                                models,
                                index: next,
                                search,
                                error: None,
                            },
                        }));
                    }
                    KeyCode::PageUp => {
                        let next = index.saturating_sub(8);
                        self.modal = Some(Modal::Connect(ConnectState {
                            stage: ConnectStage::Models {
                                provider,
                                auth,
                                models,
                                index: next,
                                search,
                                error: None,
                            },
                        }));
                    }
                    KeyCode::PageDown => {
                        let next = (index + 8).min(filtered.len().saturating_sub(1));
                        self.modal = Some(Modal::Connect(ConnectState {
                            stage: ConnectStage::Models {
                                provider,
                                auth,
                                models,
                                index: next,
                                search,
                                error: None,
                            },
                        }));
                    }
                    KeyCode::Char('u') if ctrl => {
                        self.modal = Some(Modal::Connect(ConnectState {
                            stage: ConnectStage::Models {
                                provider,
                                auth,
                                models,
                                index: 0,
                                search: String::new(),
                                error: None,
                            },
                        }));
                    }
                    KeyCode::Backspace => {
                        search.pop();
                        self.modal = Some(Modal::Connect(ConnectState {
                            stage: ConnectStage::Models {
                                provider,
                                auth,
                                models,
                                index: 0,
                                search,
                                error: None,
                            },
                        }));
                    }
                    KeyCode::Enter => {
                        let Some(model_index) = filtered.get(index).copied() else {
                            self.modal = Some(Modal::Connect(ConnectState {
                                stage: ConnectStage::Models {
                                    provider,
                                    auth,
                                    models,
                                    index,
                                    search,
                                    error,
                                },
                            }));
                            return;
                        };
                        let option = &models[model_index];
                        if option.id == "__custom__" {
                            let back = ConnectStage::Models {
                                provider,
                                auth: auth.clone(),
                                models,
                                index,
                                search,
                                error: None,
                            };
                            self.modal = Some(Modal::Connect(ConnectState {
                                stage: ConnectStage::Custom {
                                    provider,
                                    auth,
                                    back: Box::new(back),
                                    value: String::new(),
                                    error: None,
                                },
                            }));
                            return;
                        }
                        self.save_connect_option(provider, &auth, option, &models, index, &search);
                    }
                    KeyCode::Char(ch) if !ctrl && !alt => {
                        if !ch.is_control() && search.chars().count() < 120 {
                            search.push(ch);
                        }
                        self.modal = Some(Modal::Connect(ConnectState {
                            stage: ConnectStage::Models {
                                provider,
                                auth,
                                models,
                                index: 0,
                                search,
                                error: None,
                            },
                        }));
                    }
                    _ => {
                        self.modal = Some(Modal::Connect(ConnectState {
                            stage: ConnectStage::Models {
                                provider,
                                auth,
                                models,
                                index,
                                search,
                                error,
                            },
                        }));
                    }
                }
            }
            ConnectStage::Custom {
                provider,
                auth,
                back,
                mut value,
                error,
            } => match key.code {
                KeyCode::Esc => self.modal = Some(Modal::Connect(ConnectState { stage: *back })),
                KeyCode::Char('u') if ctrl => {
                    value.clear();
                    self.modal = Some(Modal::Connect(ConnectState {
                        stage: ConnectStage::Custom {
                            provider,
                            auth,
                            back,
                            value,
                            error: None,
                        },
                    }));
                }
                KeyCode::Backspace => {
                    value.pop();
                    self.modal = Some(Modal::Connect(ConnectState {
                        stage: ConnectStage::Custom {
                            provider,
                            auth,
                            back,
                            value,
                            error: None,
                        },
                    }));
                }
                KeyCode::Enter => {
                    let cleaned = value.trim().to_string();
                    if cleaned.is_empty() {
                        self.modal = Some(Modal::Connect(ConnectState {
                            stage: ConnectStage::Custom {
                                provider,
                                auth,
                                back,
                                value,
                                error: Some("Enter a model alias or ID.".to_string()),
                            },
                        }));
                    } else {
                        let option = ModelOption {
                            id: cleaned.clone(),
                            label: cleaned,
                            description: None,
                        };
                        self.save_custom_connection(provider, &auth, &option, back);
                    }
                }
                KeyCode::Char(ch) if !ctrl && !alt => {
                    if !ch.is_control() && value.chars().count() < 200 {
                        value.push(ch);
                    }
                    self.modal = Some(Modal::Connect(ConnectState {
                        stage: ConnectStage::Custom {
                            provider,
                            auth,
                            back,
                            value,
                            error: None,
                        },
                    }));
                }
                _ => {
                    self.modal = Some(Modal::Connect(ConnectState {
                        stage: ConnectStage::Custom {
                            provider,
                            auth,
                            back,
                            value,
                            error,
                        },
                    }));
                }
            },
            ConnectStage::CliLoading { provider } => {
                if key.code == KeyCode::Esc {
                    self.modal = None;
                } else {
                    self.modal = Some(Modal::Connect(ConnectState {
                        stage: ConnectStage::CliLoading { provider },
                    }));
                }
            }
            ConnectStage::CliError { provider, detail } => match key.code {
                KeyCode::Esc => {
                    self.modal = Some(Modal::Connect(ConnectState {
                        stage: ConnectStage::Home { index: 0 },
                    }))
                }
                KeyCode::Enter => {
                    self.modal = Some(Modal::Connect(ConnectState {
                        stage: ConnectStage::CliLoading { provider },
                    }));
                    self.spawn_cli_check(provider);
                }
                _ => {
                    self.modal = Some(Modal::Connect(ConnectState {
                        stage: ConnectStage::CliError { provider, detail },
                    }))
                }
            },
        }
    }

    fn save_connect_option(
        &mut self,
        provider: ai::AiProviderId,
        auth: &PendingAuth,
        option: &ModelOption,
        models: &[ModelOption],
        index: usize,
        search: &str,
    ) {
        let result = connect_provider(
            provider,
            ConnectOptions {
                model: option.id.clone(),
                model_label: Some(if option.id.is_empty() {
                    "CLI default".to_string()
                } else {
                    option.label.clone()
                }),
                auth_mode: auth.auth_mode,
                secret: auth.secret.clone(),
                env_var: auth.env_var.clone(),
                base_url: None,
            },
        );
        match result {
            Ok((config, connection)) => {
                let display = ai::connection_display_name(&connection);
                self.ai_config = config;
                self.toast(format!("Using {display}"), ToastTone::Success);
                // Modal stays closed.
            }
            Err(error) => {
                let auth = auth.clone();
                let models = models.to_vec();
                let search = search.to_string();
                self.modal = Some(Modal::Connect(ConnectState {
                    stage: ConnectStage::Models {
                        provider,
                        auth,
                        models,
                        index,
                        search,
                        error: Some(format!("Could not save connection: {error}")),
                    },
                }));
            }
        }
    }

    fn save_custom_connection(
        &mut self,
        provider: ai::AiProviderId,
        auth: &PendingAuth,
        option: &ModelOption,
        back: Box<ConnectStage>,
    ) {
        let result = connect_provider(
            provider,
            ConnectOptions {
                model: option.id.clone(),
                model_label: Some(option.label.clone()),
                auth_mode: auth.auth_mode,
                secret: auth.secret.clone(),
                env_var: auth.env_var.clone(),
                base_url: None,
            },
        );
        match result {
            Ok((config, connection)) => {
                let display = ai::connection_display_name(&connection);
                self.ai_config = config;
                self.toast(format!("Using {display}"), ToastTone::Success);
            }
            Err(error) => {
                self.modal = Some(Modal::Connect(ConnectState {
                    stage: ConnectStage::Custom {
                        provider,
                        auth: auth.clone(),
                        back,
                        value: option.id.clone(),
                        error: Some(format!("Could not save connection: {error}")),
                    },
                }));
            }
        }
    }

    fn spawn_api_models(&self, provider: ai::AiProviderId, auth: PendingAuth) {
        let tx = self.tx.clone();
        let meta = provider.meta();
        let secret = match auth.auth_mode {
            AuthMode::Env => auth
                .env_var
                .as_deref()
                .or(meta.env_var)
                .and_then(|var| std::env::var(var).ok())
                .unwrap_or_default(),
            AuthMode::Stored => auth.secret.clone().unwrap_or_default(),
        };
        tokio::spawn(async move {
            let result = if secret.is_empty() {
                Err(
                    "The selected environment variable is not set, or the API key is empty."
                        .to_string(),
                )
            } else {
                fetch_api_models(provider, &secret, None).await
            };
            let _ = tx.send(TuiEvent::ApiModelsLoaded {
                provider,
                auth,
                result,
            });
        });
    }

    fn spawn_cli_check(&self, provider: ai::AiProviderId) {
        let tx = self.tx.clone();
        let ctx = self.ctx.clone();
        tokio::spawn(async move {
            let result: Result<Vec<ModelOption>, String> = async {
                let check: CliCheck = match provider {
                    ai::AiProviderId::Codex => check_codex_cli(&ctx).await,
                    ai::AiProviderId::ClaudeCode => check_claude_cli(&ctx).await,
                    _ => return Err("not a CLI provider".to_string()),
                };
                if !check.ok {
                    return Err(check.detail);
                }
                let models = match provider {
                    ai::AiProviderId::Codex => list_codex_models(&ctx).await,
                    ai::AiProviderId::ClaudeCode => list_claude_code_models(),
                    _ => Vec::new(),
                };
                if models.is_empty() {
                    Err("The CLI returned no models.".to_string())
                } else {
                    Ok(models)
                }
            }
            .await;
            let _ = tx.send(TuiEvent::CliCheckLoaded { provider, result });
        });
    }

    fn connect_api_models_loaded(
        &mut self,
        provider: ai::AiProviderId,
        auth: PendingAuth,
        result: Result<Vec<ModelOption>, String>,
    ) {
        let Some(modal) = self.modal.take() else {
            return;
        };
        let Modal::Connect(state) = modal else {
            self.modal = Some(modal);
            return;
        };
        let still_matching = matches!(
            &state.stage,
            ConnectStage::ApiKey { provider: current, busy: true, .. } if *current == provider
        );
        if !still_matching {
            self.modal = Some(Modal::Connect(state));
            return;
        }
        let meta = provider.meta();
        let env_available = meta.env_var.map(env_var_present).unwrap_or(false);
        match result {
            Ok(mut models) => {
                models.push(custom_model_option());
                self.modal = Some(Modal::Connect(ConnectState {
                    stage: ConnectStage::Models {
                        provider,
                        auth,
                        models,
                        index: 0,
                        search: String::new(),
                        error: None,
                    },
                }));
            }
            Err(error) => {
                let (mode, value, index) = match auth.auth_mode {
                    AuthMode::Env => (KeyMode::Choose, String::new(), 0),
                    AuthMode::Stored => {
                        (KeyMode::Input, auth.secret.clone().unwrap_or_default(), 0)
                    }
                };
                self.modal = Some(Modal::Connect(ConnectState {
                    stage: ConnectStage::ApiKey {
                        provider,
                        mode,
                        value,
                        index,
                        env_available,
                        busy: false,
                        error: Some(error),
                    },
                }));
            }
        }
    }

    fn connect_cli_loaded(
        &mut self,
        provider: ai::AiProviderId,
        result: Result<Vec<ModelOption>, String>,
    ) {
        let Some(modal) = self.modal.take() else {
            return;
        };
        let Modal::Connect(state) = modal else {
            self.modal = Some(modal);
            return;
        };
        let still_matching = matches!(
            &state.stage,
            ConnectStage::CliLoading { provider: current } if *current == provider
        );
        if !still_matching {
            self.modal = Some(Modal::Connect(state));
            return;
        }
        match result {
            Ok(mut models) => {
                models.push(custom_model_option());
                self.modal = Some(Modal::Connect(ConnectState {
                    stage: ConnectStage::Models {
                        provider,
                        auth: PendingAuth {
                            auth_mode: AuthMode::Stored,
                            secret: None,
                            env_var: None,
                            choose_index: 0,
                        },
                        models,
                        index: 0,
                        search: String::new(),
                        error: None,
                    },
                }));
            }
            Err(detail) => {
                self.modal = Some(Modal::Connect(ConnectState {
                    stage: ConnectStage::CliError { provider, detail },
                }));
            }
        }
    }
}

fn truncate_simple(text: &str, max_chars: usize) -> String {
    if text.chars().count() <= max_chars {
        text.to_string()
    } else {
        let mut out: String = text.chars().take(max_chars.saturating_sub(1)).collect();
        out.push('…');
        out
    }
}

fn build_cleanup_result_lines(report: &CleanupReport, ctx: &AppContext) -> Vec<ResultLine> {
    let mut lines: Vec<ResultLine> = Vec::new();
    lines.push(ResultLine {
        text: format!(
            "Official deletion interfaces · re-listed afterwards to verify · {} deleted · {} skipped · {} failed",
            report.verified, report.skipped, report.failed
        ),
        tone: if report.failed > 0 { ToastTone::Warning } else { ToastTone::Success },
    });
    lines.push(ResultLine {
        text: format!(
            "Codex profile: {} (CODEX_HOME={}) · OpenCode project: {}",
            ctx.codex_profile,
            ctx.codex_home.display(),
            ctx.opencode_dir.display()
        ),
        tone: ToastTone::Info,
    });
    for (title, matcher, tone) in [
        (
            "VERIFIED DELETED",
            Box::new(|status: &CleanupStatus| matches!(status, CleanupStatus::VerifiedDeleted))
                as Box<dyn Fn(&CleanupStatus) -> bool>,
            ToastTone::Success,
        ),
        (
            "SKIPPED",
            Box::new(|status: &CleanupStatus| matches!(status, CleanupStatus::Skipped { .. })),
            ToastTone::Warning,
        ),
        (
            "FAILED",
            Box::new(|status: &CleanupStatus| matches!(status, CleanupStatus::Failed { .. })),
            ToastTone::Error,
        ),
    ] {
        let matching: Vec<&crate::model::CleanupItem> = report
            .items
            .iter()
            .filter(|item| matcher(&item.status))
            .collect();
        if matching.is_empty() {
            continue;
        }
        lines.push(ResultLine {
            text: String::new(),
            tone: ToastTone::Info,
        });
        lines.push(ResultLine {
            text: format!("{title} ({})", matching.len()),
            tone,
        });
        for item in matching {
            let scope = match item.agent {
                AgentKind::ClaudeCode => "local transcript only",
                AgentKind::Codex | AgentKind::OpenCode => "official interface",
            };
            lines.push(ResultLine {
                text: format!(
                    "  {}  [{}]  {}  ·  {}",
                    item.key,
                    scope,
                    truncate_simple(&item.summary, 54),
                    item.project.as_deref().unwrap_or("(no project reported)")
                ),
                tone: ToastTone::Info,
            });
            if let Some(detail) = item.status.detail() {
                lines.push(ResultLine {
                    text: format!("    → {detail}"),
                    tone,
                });
            }
        }
    }
    if lines.len() == 2 {
        lines.push(ResultLine {
            text: "No sessions were processed.".to_string(),
            tone: ToastTone::Info,
        });
    }
    lines
}

pub(super) fn group_label(updated_at_ms: Option<i64>, now_ms: i64) -> String {
    use chrono::{Datelike, Local, TimeZone};
    let Some(updated) = updated_at_ms else {
        return "UNKNOWN DATE".to_string();
    };
    let Some(now_dt) = Local.timestamp_millis_opt(now_ms).single() else {
        return "UNKNOWN DATE".to_string();
    };
    let Some(ts_dt) = Local.timestamp_millis_opt(updated).single() else {
        return "UNKNOWN DATE".to_string();
    };
    let diff = (now_dt.date_naive() - ts_dt.date_naive()).num_days();
    if diff <= 0 {
        "TODAY".to_string()
    } else if diff == 1 {
        "YESTERDAY".to_string()
    } else if ts_dt.year() == now_dt.year() {
        ts_dt.format("%b %d").to_string().to_uppercase()
    } else {
        ts_dt.format("%b %d, %Y").to_string().to_uppercase()
    }
}

struct InputThread {
    stop: Arc<AtomicBool>,
}

impl Drop for InputThread {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}

fn spawn_input_thread(tx: UnboundedSender<TuiEvent>) -> InputThread {
    let stop = Arc::new(AtomicBool::new(false));
    let thread_stop = Arc::clone(&stop);
    std::thread::spawn(move || {
        while !thread_stop.load(Ordering::Relaxed) {
            match event::poll(Duration::from_millis(150)) {
                Ok(true) => match event::read() {
                    Ok(Event::Key(key)) => {
                        if key.kind == event::KeyEventKind::Release {
                            continue;
                        }
                        if tx.send(TuiEvent::Key(key)).is_err() {
                            break;
                        }
                    }
                    Ok(Event::Mouse(mouse)) => {
                        let _ = tx.send(TuiEvent::Mouse(mouse));
                    }
                    Ok(Event::Paste(text)) => {
                        let _ = tx.send(TuiEvent::Paste(text));
                    }
                    Ok(Event::Resize(_, _)) => {
                        let _ = tx.send(TuiEvent::Resize);
                    }
                    Ok(_) => {}
                    Err(_) => break,
                },
                Ok(false) => {}
                Err(_) => break,
            }
        }
    });
    InputThread { stop }
}

fn restore_terminal(terminal: &mut Terminal<CrosstermBackend<Stdout>>) {
    let _ = disable_raw_mode();
    let _ = execute!(
        terminal.backend_mut(),
        DisableMouseCapture,
        DisableBracketedPaste,
        LeaveAlternateScreen,
        Show
    );
    let _ = terminal.show_cursor();
}

pub async fn run_tui(ctx: AppContext) -> anyhow::Result<()> {
    let service = Arc::new(CleanupService::from_context(&ctx));
    enable_raw_mode()?;
    let mut stdout = io::stdout();
    execute!(
        stdout,
        EnterAlternateScreen,
        EnableBracketedPaste,
        EnableMouseCapture
    )?;
    let backend = CrosstermBackend::new(stdout);
    let mut terminal = Terminal::new(backend)?;
    let (tx, mut rx) = mpsc::unbounded_channel::<TuiEvent>();
    let _input = spawn_input_thread(tx.clone());
    let mut app = App::new(ctx, tx.clone(), service);
    app.refresh_preview();
    let mut ticker = tokio::time::interval(Duration::from_millis(500));
    ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);

    let loop_result: anyhow::Result<()> = async {
        loop {
            if let Ok(size) = terminal.size() {
                app.set_terminal_size(size.width, size.height);
            }
            terminal.draw(|frame| app.draw(frame))?;
            if app.should_quit {
                break;
            }
            let event = tokio::select! {
                maybe = rx.recv() => match maybe {
                    Some(event) => event,
                    None => break,
                },
                _ = ticker.tick() => TuiEvent::Tick,
            };
            app.handle_event(event);
        }
        Ok(())
    }
    .await;

    restore_terminal(&mut terminal);
    loop_result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolves_slash_commands_and_ghost_completion() {
        assert_eq!(
            resolve_command("/connect"),
            Some((CommandAction::Connect, "connect"))
        );
        assert_eq!(
            resolve_command("/model"),
            Some((CommandAction::Connect, "model"))
        );
        assert_eq!(
            resolve_command("/opencode"),
            Some((CommandAction::OpenInOpencode, "opencode"))
        );
        assert_eq!(
            resolve_command("/themes"),
            Some((CommandAction::Themes, "themes"))
        );
        assert_eq!(
            resolve_command("/c"),
            Some((CommandAction::Connect, "connect"))
        );
        assert_eq!(
            resolve_command("/help"),
            Some((CommandAction::Help, "help"))
        );
        assert_eq!(
            resolve_command("/refresh"),
            Some((CommandAction::Refresh, "refresh"))
        );
        assert_eq!(
            resolve_command("/quit"),
            Some((CommandAction::Quit, "quit"))
        );
        assert_eq!(
            resolve_command("/sort"),
            Some((CommandAction::Sort(SortCommand::Cycle), "sort"))
        );
        assert_eq!(
            resolve_command("/sort largest"),
            Some((
                CommandAction::Sort(SortCommand::Set(SortMode::Largest)),
                "sort"
            ))
        );
        assert_eq!(
            resolve_command("/so smallest"),
            Some((
                CommandAction::Sort(SortCommand::Set(SortMode::Smallest)),
                "sort"
            ))
        );
        assert_eq!(
            resolve_command("/sort oldest"),
            Some((
                CommandAction::Sort(SortCommand::Set(SortMode::Oldest)),
                "sort"
            ))
        );
        assert_eq!(
            resolve_command("/sort newest"),
            Some((
                CommandAction::Sort(SortCommand::Set(SortMode::Newest)),
                "sort"
            ))
        );
        assert_eq!(resolve_command("/sort sideways"), None);
        assert_eq!(
            resolve_command("/sidebar"),
            Some((CommandAction::Sidebar(SidebarCommand::Toggle), "sidebar"))
        );
        assert_eq!(
            resolve_command("/sidebar enter"),
            Some((CommandAction::Sidebar(SidebarCommand::Enter), "sidebar"))
        );
        assert_eq!(
            resolve_command("/sidebar collapse"),
            Some((CommandAction::Sidebar(SidebarCommand::Collapse), "sidebar"))
        );
        assert_eq!(resolve_command("/sidebar sideways"), None);
        assert_eq!(resolve_command("/unknown"), None);
        assert!(command_like("/"));
        assert!(command_like("/con"));
        assert!(command_like("/connect now"));
        assert!(command_like("/sort largest"));
        assert!(command_like("/sidebar collapse"));
        assert!(!command_like("/firebase"));
        assert_eq!(
            command_ghost("/"),
            "  connect · model · opencode · themes · sort · sidebar · help · refresh · quit"
        );
        assert_eq!(command_ghost("/con"), "nect");
        assert_eq!(command_ghost("/mod"), "el");
        assert_eq!(command_ghost("/op"), "encode");
        assert_eq!(command_ghost("/the"), "mes");
        assert_eq!(command_ghost("/so"), "rt");
        assert_eq!(command_ghost("/si"), "debar");
        assert_eq!(command_ghost("/s"), "");
        assert_eq!(normalize_search("/firebase"), "firebase");
        let models = vec![
            ModelOption {
                id: "anthropic/claude-sonnet-4.5".into(),
                label: "anthropic/claude-sonnet-4.5".into(),
                description: Some("Anthropic: Claude Sonnet 4.5".into()),
            },
            ModelOption {
                id: "openai/gpt-5".into(),
                label: "openai/gpt-5".into(),
                description: Some("OpenAI: GPT-5".into()),
            },
            custom_model_option(),
        ];
        assert_eq!(filtered_model_indices(&models, "gpt"), vec![1]);
        assert_eq!(filtered_model_indices(&models, "custom"), vec![2]);
        assert_eq!(filtered_model_indices(&models, "").len(), 3);
    }

    #[test]
    fn bulk_confirmation_threshold_depends_on_count_or_known_size() {
        let make = |id: &str, size: Option<u64>| SessionRecord {
            agent: AgentKind::OpenCode,
            id: id.into(),
            summary: "Test".into(),
            preview: None,
            profile: "opencode".into(),
            project: None,
            created_at_ms: None,
            updated_at_ms: None,
            size_bytes: size,
            archived: false,
            activity: crate::model::Activity::Idle,
            activity_detail: None,
            delete_support: crate::model::DeleteSupport::Supported,
            deletion_scope: crate::model::DeletionScope::LocalAgentData,
            removes_child_sessions: true,
            deletion_note: None,
            local_summary: None,
            summary_model: None,
        };
        let small = vec![
            make("a", Some(10)),
            make("b", Some(10)),
            make("c", Some(10)),
            make("d", Some(10)),
            make("e", Some(10)),
        ];
        assert!(!App::needs_typed_confirmation(&small));
        let mut six = small.clone();
        six.push(make("f", Some(10)));
        assert!(App::needs_typed_confirmation(&six));
        let big = vec![make("one", Some(2 * 1024 * 1024 * 1024))];
        assert!(App::needs_typed_confirmation(&big));
        let unknown_sizes = vec![make("a", None), make("b", None)];
        assert!(!App::needs_typed_confirmation(&unknown_sizes));
    }

    fn test_app(width: u16) -> App {
        let ctx = AppContext {
            codex_home: "/tmp/cma-test-codex".into(),
            codex_profiles: vec![crate::context::CodexProfile {
                label: "default".into(),
                home: "/tmp/cma-test-codex".into(),
            }],
            codex_bin: "codex".into(),
            opencode_bin: "opencode".into(),
            opencode_dir: "/tmp/cma-test-project".into(),
            opencode_server: None,
            opencode_all_projects: false,
            claude_config_dir: "/tmp/cma-test-claude".into(),
            claude_helper: None,
            claude_bin: "claude".into(),
            codex_profile: "default".into(),
            claude_profile: "default".into(),
            opencode_profile: "opencode".into(),
        };
        let (tx, _rx) = mpsc::unbounded_channel();
        let mut app = App::new(ctx, tx, Arc::new(CleanupService::new(Vec::new())));
        app.ai_config = ai::AiConfig::default();
        app.theme = ThemePalette::opencode();
        app.theme_name = theme::DEFAULT_THEME_NAME.to_string();
        app.theme_persist_path = None;
        app.term_width = width;
        app.term_height = 36;
        app.loading = false;
        app
    }

    #[test]
    fn sort_commands_and_dropdown_keyboard_selection() {
        let mut app = test_app(140);
        assert_eq!(app.sort, SortMode::Newest);
        app.apply_sort_command(SortCommand::Set(SortMode::Largest));
        assert_eq!(app.sort, SortMode::Largest);
        assert!(!app.sort_menu_open);
        app.apply_sort_command(SortCommand::Cycle);
        assert_eq!(app.sort, SortMode::Smallest);
        app.apply_sort_command(SortCommand::Cycle);
        assert_eq!(app.sort, SortMode::Newest);

        // Opening the dropdown starts on the current sort; Down + Enter picks Oldest.
        app.open_sort_menu();
        assert!(app.sort_menu_open);
        assert_eq!(app.sort_menu_index, 0);
        app.handle_sort_menu_key(KeyEvent::new(KeyCode::Down, KeyModifiers::NONE));
        assert_eq!(app.sort_menu_index, 1);
        app.handle_sort_menu_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
        assert_eq!(app.sort, SortMode::Oldest);
        assert!(!app.sort_menu_open);

        // The mouse click path uses the stored option rects and chip rect.
        app.open_sort_menu();
        app.sort_menu_index = 0;
        let rects = vec![
            (
                SortMode::Newest,
                Rect {
                    x: 10,
                    y: 2,
                    width: 20,
                    height: 1,
                },
            ),
            (
                SortMode::Oldest,
                Rect {
                    x: 10,
                    y: 3,
                    width: 20,
                    height: 1,
                },
            ),
            (
                SortMode::Largest,
                Rect {
                    x: 10,
                    y: 4,
                    width: 20,
                    height: 1,
                },
            ),
            (
                SortMode::Smallest,
                Rect {
                    x: 10,
                    y: 5,
                    width: 20,
                    height: 1,
                },
            ),
        ];
        *app.sort_option_rects.borrow_mut() = rects;
        app.handle_mouse(MouseEvent {
            kind: MouseEventKind::Down(MouseButton::Left),
            column: 15,
            row: 4,
            modifiers: KeyModifiers::NONE,
        });
        assert_eq!(app.sort, SortMode::Largest);
        assert!(!app.sort_menu_open);

        // Clicking the chip toggles the dropdown open.
        app.sort_button_rect.set(Rect {
            x: 90,
            y: 4,
            width: 18,
            height: 1,
        });
        app.handle_mouse(MouseEvent {
            kind: MouseEventKind::Down(MouseButton::Left),
            column: 95,
            row: 4,
            modifiers: KeyModifiers::NONE,
        });
        assert!(app.sort_menu_open);
    }

    #[test]
    fn sidebar_arrow_and_command_focus_and_collapse_behavior() {
        let mut app = test_app(140);
        // Left arrow selects/enters the sidebar and syncs its filter cursor.
        app.set_filter(Filter::Agent(AgentKind::Codex));
        app.handle_key(KeyEvent::new(KeyCode::Left, KeyModifiers::NONE));
        assert_eq!(app.focus, FocusArea::Sidebar);
        assert_eq!(app.sidebar_index, 1);
        assert!(!app.sidebar_collapsed);

        // Down moves the sidebar filter cursor and applies the filter live.
        app.handle_key(KeyEvent::new(KeyCode::Down, KeyModifiers::NONE));
        assert_eq!(app.focus, FocusArea::Sidebar);
        assert_eq!(app.filter, Filter::Agent(AgentKind::OpenCode));
        assert_eq!(app.sidebar_index, 2);

        // Right arrow selects the main sessions view without collapsing the sidebar.
        app.handle_key(KeyEvent::new(KeyCode::Right, KeyModifiers::NONE));
        assert_eq!(app.focus, FocusArea::Sessions);
        assert!(!app.sidebar_collapsed);
        assert!(app.sidebar_visible());

        // Left/Right keep selecting their respective views; Right is a no-op on the main view.
        app.handle_key(KeyEvent::new(KeyCode::Right, KeyModifiers::NONE));
        assert_eq!(app.focus, FocusArea::Sessions);
        app.handle_key(KeyEvent::new(KeyCode::Left, KeyModifiers::NONE));
        assert_eq!(app.focus, FocusArea::Sidebar);
        app.handle_key(KeyEvent::new(KeyCode::Left, KeyModifiers::NONE));
        assert_eq!(app.focus, FocusArea::Sidebar);

        // `/sidebar` (Toggle) enters from sessions, then collapses when already focused.
        app.handle_key(KeyEvent::new(KeyCode::Right, KeyModifiers::NONE));
        assert_eq!(app.focus, FocusArea::Sessions);
        app.apply_sidebar_command(SidebarCommand::Toggle);
        assert_eq!(app.focus, FocusArea::Sidebar);
        assert!(app.sidebar_visible());
        app.apply_sidebar_command(SidebarCommand::Toggle);
        assert_eq!(app.focus, FocusArea::Sessions);
        assert!(app.sidebar_collapsed);
        assert!(!app.sidebar_visible());

        // Left arrow re-expands a collapsed sidebar and enters it.
        app.handle_key(KeyEvent::new(KeyCode::Left, KeyModifiers::NONE));
        assert_eq!(app.focus, FocusArea::Sidebar);
        assert!(!app.sidebar_collapsed);

        // Explicit collapse command returns focus to sessions.
        app.apply_sidebar_command(SidebarCommand::Collapse);
        assert_eq!(app.focus, FocusArea::Sessions);
        assert!(app.sidebar_collapsed);
        app.apply_sidebar_command(SidebarCommand::Enter);
        assert_eq!(app.focus, FocusArea::Sidebar);
        assert!(!app.sidebar_collapsed);

        // Right, Enter, Space and Escape return from the sidebar to sessions.
        app.handle_key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE));
        assert_eq!(app.focus, FocusArea::Sessions);
        app.handle_key(KeyEvent::new(KeyCode::Left, KeyModifiers::NONE));
        app.handle_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
        assert_eq!(app.focus, FocusArea::Sessions);
        app.handle_key(KeyEvent::new(KeyCode::Left, KeyModifiers::NONE));
        app.handle_key(KeyEvent::new(KeyCode::Char(' '), KeyModifiers::NONE));
        assert_eq!(app.focus, FocusArea::Sessions);
        app.handle_key(KeyEvent::new(KeyCode::Left, KeyModifiers::NONE));
        app.handle_key(KeyEvent::new(KeyCode::Right, KeyModifiers::NONE));
        assert_eq!(app.focus, FocusArea::Sessions);
        assert!(!app.sidebar_collapsed);

        // Narrow terminals cannot show the sidebar; entering reports it and stays on sessions.
        let mut narrow = test_app(80);
        narrow.handle_key(KeyEvent::new(KeyCode::Left, KeyModifiers::NONE));
        assert_eq!(narrow.focus, FocusArea::Sessions);
        assert!(narrow.toast.as_ref().unwrap().text.contains("92 columns"));
        narrow.apply_sidebar_command(SidebarCommand::Toggle);
        assert_eq!(narrow.focus, FocusArea::Sessions);
        assert!(narrow.toast.as_ref().unwrap().text.contains("92 columns"));
    }

    #[test]
    fn autocomplete_accepts_with_tab_and_right_arrow_and_completes_arguments() {
        assert_eq!(command_completion("/so"), Some("/sort".to_string()));
        assert_eq!(command_completion("/sort"), Some("/sort ".to_string()));
        assert_eq!(command_completion("/sort "), None);
        assert_eq!(
            command_completion("/sort l"),
            Some("/sort largest".to_string())
        );
        assert_eq!(
            command_completion("/sort s"),
            Some("/sort smallest".to_string())
        );
        assert_eq!(command_completion("/sort largest"), None);
        assert_eq!(
            command_completion("/sidebar"),
            Some("/sidebar ".to_string())
        );
        assert_eq!(
            command_completion("/sidebar e"),
            Some("/sidebar enter".to_string())
        );
        assert_eq!(
            command_completion("/sidebar c"),
            Some("/sidebar collapse".to_string())
        );
        assert_eq!(command_completion("/sidebar collapse"), None);
        assert_eq!(command_completion("/connect"), None);
        assert_eq!(command_completion("/"), None);
        assert_eq!(command_ghost("/sort"), SORT_ARG_HINT);
        assert_eq!(command_ghost("/sort "), SORT_ARG_HINT);
        assert_eq!(command_ghost("/sort l"), "argest");
        assert_eq!(command_ghost("/sidebar c"), "ollapse");
        assert!(command_like("/sort instead"));

        let mut app = test_app(140);
        // Press "/" then type "so" -> ghost "rt"; Tab completes "/sort"; Tab again adds a space.
        app.handle_key(KeyEvent::new(KeyCode::Char('/'), KeyModifiers::NONE));
        assert_eq!(app.prompt_value, "/");
        app.handle_key(KeyEvent::new(KeyCode::Char('s'), KeyModifiers::NONE));
        app.handle_key(KeyEvent::new(KeyCode::Char('o'), KeyModifiers::NONE));
        assert_eq!(app.prompt_value, "/so");
        app.handle_key(KeyEvent::new(KeyCode::Tab, KeyModifiers::NONE));
        assert_eq!(app.prompt_value, "/sort");
        app.handle_key(KeyEvent::new(KeyCode::Tab, KeyModifiers::NONE));
        assert_eq!(app.prompt_value, "/sort ");
        app.handle_key(KeyEvent::new(KeyCode::Char('l'), KeyModifiers::NONE));
        assert_eq!(app.prompt_value, "/sort l");
        // Right Arrow accepts the argument autocomplete.
        app.handle_key(KeyEvent::new(KeyCode::Right, KeyModifiers::NONE));
        assert_eq!(app.prompt_value, "/sort largest");
        app.handle_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
        assert_eq!(app.sort, SortMode::Largest);
        assert!(!app.prompt_active);

        // Enter on a partial argument also completes it before running the command.
        app.handle_key(KeyEvent::new(KeyCode::Char('/'), KeyModifiers::NONE));
        for ch in "sidebar c".chars() {
            app.handle_key(KeyEvent::new(KeyCode::Char(ch), KeyModifiers::NONE));
        }
        assert_eq!(app.prompt_value, "/sidebar c");
        app.handle_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
        assert!(app.sidebar_collapsed);
        assert_eq!(app.focus, FocusArea::Sessions);

        // Invalid arguments close the command with a usage toast instead of searching.
        app.handle_key(KeyEvent::new(KeyCode::Char('/'), KeyModifiers::NONE));
        for ch in "sort sideways".chars() {
            app.handle_key(KeyEvent::new(KeyCode::Char(ch), KeyModifiers::NONE));
        }
        app.handle_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
        assert!(!app.prompt_active);
        assert!(app.toast.as_ref().unwrap().text.contains("Usage: /sort"));
        assert_eq!(app.sort, SortMode::Largest);
    }

    #[test]
    fn raw_api_key_paste_masks_input_and_continue_or_back_clicks_work() {
        let mut app = test_app(120);
        let provider = ai::AiProviderId::OpenRouter;
        app.modal = Some(Modal::Connect(ConnectState {
            stage: ConnectStage::ApiKey {
                provider,
                mode: KeyMode::Input,
                value: String::new(),
                index: 0,
                env_available: false,
                busy: false,
                error: Some("old error".into()),
            },
        }));
        // Bracketed paste delivers the raw key (including surrounding whitespace/newline).
        app.handle_paste("  sk-or-raw-pasted-key-123\n".to_string());
        match &app.modal {
            Some(Modal::Connect(ConnectState {
                stage: ConnectStage::ApiKey { value, error, .. },
            })) => {
                assert_eq!(value, "sk-or-raw-pasted-key-123");
                assert!(error.is_none());
            }
            other => panic!("unexpected modal: {other:?}"),
        }

        // Clicking Continue with an empty key reports an error without any network call.
        let Some(modal) = app.modal.take() else {
            panic!("modal missing")
        };
        app.modal = Some(Modal::Connect(ConnectState {
            stage: ConnectStage::ApiKey {
                provider,
                mode: KeyMode::Input,
                value: String::new(),
                index: 0,
                env_available: false,
                busy: false,
                error: None,
            },
        }));
        let _ = modal;
        let Some(Modal::Connect(state)) = app.modal.take() else {
            panic!("modal missing")
        };
        app.handle_modal_click(Modal::Connect(state), ModalClick::ConnectContinue);
        match &app.modal {
            Some(Modal::Connect(ConnectState {
                stage:
                    ConnectStage::ApiKey {
                        value, error, busy, ..
                    },
            })) => {
                assert!(value.is_empty());
                assert!(!busy);
                assert_eq!(error.as_deref(), Some("Paste an API key to continue."));
            }
            other => panic!("unexpected modal: {other:?}"),
        }

        // Clicking Back returns to the provider list.
        let Some(Modal::Connect(state)) = app.modal.take() else {
            panic!("modal missing")
        };
        app.handle_modal_click(Modal::Connect(state), ModalClick::ConnectBack);
        assert!(matches!(
            app.modal,
            Some(Modal::Connect(ConnectState {
                stage: ConnectStage::Home { .. }
            }))
        ));

        // Pasted model-search text routes into the model picker search field.
        app.modal = Some(Modal::Connect(ConnectState {
            stage: ConnectStage::Models {
                provider,
                auth: PendingAuth {
                    auth_mode: AuthMode::Stored,
                    secret: Some("sk-test".into()),
                    env_var: None,
                    choose_index: 0,
                },
                models: vec![
                    ModelOption {
                        id: "anthropic/claude-sonnet".into(),
                        label: "anthropic/claude-sonnet".into(),
                        description: None,
                    },
                    ModelOption {
                        id: "openai/gpt-5".into(),
                        label: "openai/gpt-5".into(),
                        description: None,
                    },
                ],
                index: 1,
                search: String::new(),
                error: None,
            },
        }));
        app.handle_paste("gpt".to_string());
        match &app.modal {
            Some(Modal::Connect(ConnectState {
                stage: ConnectStage::Models { search, index, .. },
            })) => {
                assert_eq!(search, "gpt");
                assert_eq!(*index, 0);
            }
            other => panic!("unexpected modal: {other:?}"),
        }
    }

    fn sample_session(id: &str) -> SessionRecord {
        SessionRecord {
            agent: AgentKind::OpenCode,
            id: id.into(),
            summary: format!("Session {id}"),
            preview: None,
            profile: "opencode".into(),
            project: Some("/tmp/demo".into()),
            created_at_ms: None,
            updated_at_ms: Some(now_ms()),
            size_bytes: Some(100),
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
    fn mouse_selects_sessions_opens_prompt_and_double_click_toggles_inspector() {
        let mut app = test_app(140);
        app.report.sessions = vec![
            sample_session("ses_a"),
            sample_session("ses_b"),
            sample_session("ses_c"),
        ];
        *app.session_row_rects.borrow_mut() = vec![
            (
                SessionKey::new(AgentKind::OpenCode, "ses_a"),
                Rect {
                    x: 30,
                    y: 6,
                    width: 80,
                    height: 3,
                },
            ),
            (
                SessionKey::new(AgentKind::OpenCode, "ses_b"),
                Rect {
                    x: 30,
                    y: 9,
                    width: 80,
                    height: 3,
                },
            ),
            (
                SessionKey::new(AgentKind::OpenCode, "ses_c"),
                Rect {
                    x: 30,
                    y: 12,
                    width: 80,
                    height: 3,
                },
            ),
        ];
        app.handle_mouse(MouseEvent {
            kind: MouseEventKind::Down(MouseButton::Left),
            column: 40,
            row: 10,
            modifiers: KeyModifiers::NONE,
        });
        assert_eq!(app.active, 1);
        assert_eq!(app.focus, FocusArea::Sessions);
        assert_eq!(
            app.active_session().map(SessionRecord::key),
            Some(SessionKey::new(AgentKind::OpenCode, "ses_b"))
        );
        assert!(!app.inspector_open);
        // A second quick click on the same row toggles the details inspector.
        app.handle_mouse(MouseEvent {
            kind: MouseEventKind::Down(MouseButton::Left),
            column: 40,
            row: 11,
            modifiers: KeyModifiers::NONE,
        });
        assert!(app.inspector_open);

        // Clicking the prompt/search bar focuses the text bar; an applied query is editable.
        app.query = "invoice".into();
        app.prompt_rect.set(Rect {
            x: 30,
            y: 25,
            width: 80,
            height: 3,
        });
        app.handle_mouse(MouseEvent {
            kind: MouseEventKind::Down(MouseButton::Left),
            column: 40,
            row: 26,
            modifiers: KeyModifiers::NONE,
        });
        assert!(app.prompt_active);
        assert_eq!(app.prompt_value, "invoice");
        assert_eq!(app.focus, FocusArea::Sessions);
    }

    #[test]
    fn mouse_clicks_open_connect_and_sidebar_hint_and_modal_rows() {
        let mut app = test_app(140);
        // Clicking the top-bar connection chip opens the connect manager.
        app.connect_button_rect.set(Rect {
            x: 100,
            y: 0,
            width: 30,
            height: 1,
        });
        app.handle_mouse(MouseEvent {
            kind: MouseEventKind::Down(MouseButton::Left),
            column: 110,
            row: 0,
            modifiers: KeyModifiers::NONE,
        });
        assert!(matches!(
            app.modal,
            Some(Modal::Connect(ConnectState {
                stage: ConnectStage::Home { .. }
            }))
        ));

        // Clicking an OpenRouter row on the connect home screen opens the API-key stage.
        let Some(Modal::Connect(state)) = app.modal.take() else {
            panic!("connect modal missing")
        };
        let items = home_items(&app.ai_config);
        let openrouter = items
            .iter()
            .position(|item| matches!(item, HomeItem::Provider(ai::AiProviderId::OpenRouter)))
            .expect("openrouter row");
        app.handle_modal_click(
            Modal::Connect(state),
            ModalClick::ConnectHomeRow(openrouter),
        );
        match &app.modal {
            Some(Modal::Connect(ConnectState {
                stage: ConnectStage::ApiKey { provider, .. },
            })) => assert_eq!(*provider, ai::AiProviderId::OpenRouter),
            other => panic!("unexpected modal: {other:?}"),
        }

        // Clicking "Enter a different API key" on the choice screen switches to input mode.
        let Some(Modal::Connect(state)) = app.modal.take() else {
            panic!("connect modal missing")
        };
        let stage = match state.stage {
            ConnectStage::ApiKey {
                provider,
                value,
                env_available,
                busy,
                error,
                ..
            } => ConnectStage::ApiKey {
                provider,
                mode: KeyMode::Choose,
                value,
                index: 0,
                env_available,
                busy,
                error,
            },
            other => panic!("unexpected stage: {other:?}"),
        };
        app.handle_modal_click(
            Modal::Connect(ConnectState { stage }),
            ModalClick::ConnectChoice(1),
        );
        assert!(matches!(
            app.modal,
            Some(Modal::Connect(ConnectState {
                stage: ConnectStage::ApiKey {
                    mode: KeyMode::Input,
                    ..
                }
            }))
        ));
        app.modal = None;

        // Clicking the sidebar model block opens the connect manager; clicking the sidebar hint
        // enters the sidebar (and returns to sessions when focused).
        app.sidebar_model_rect.set(Rect {
            x: 2,
            y: 20,
            width: 24,
            height: 3,
        });
        app.handle_mouse(MouseEvent {
            kind: MouseEventKind::Down(MouseButton::Left),
            column: 10,
            row: 21,
            modifiers: KeyModifiers::NONE,
        });
        assert!(matches!(app.modal, Some(Modal::Connect(_))));
        app.modal = None;

        app.sidebar_hint_rect.set(Rect {
            x: 2,
            y: 29,
            width: 24,
            height: 1,
        });
        app.focus = FocusArea::Sessions;
        app.handle_mouse(MouseEvent {
            kind: MouseEventKind::Down(MouseButton::Left),
            column: 10,
            row: 29,
            modifiers: KeyModifiers::NONE,
        });
        assert_eq!(app.focus, FocusArea::Sidebar);
        app.handle_mouse(MouseEvent {
            kind: MouseEventKind::Down(MouseButton::Left),
            column: 10,
            row: 29,
            modifiers: KeyModifiers::NONE,
        });
        assert_eq!(app.focus, FocusArea::Sessions);
    }

    #[test]
    fn open_in_opencode_button_renders_and_guards_no_selection_missing_project_and_busy() {
        use ratatui::backend::TestBackend;
        use ratatui::Terminal;

        let mut app = test_app(140);
        app.loading = false;
        app.now_ms = now_ms();
        let mut session = sample_session("ses_a");
        session.project = None;
        app.report.sessions = vec![session];
        let backend = TestBackend::new(140, 36);
        let mut terminal = Terminal::new(backend).unwrap();
        terminal.draw(|frame| app.draw(frame)).unwrap();
        let rect = app.opencode_button_rect.get();
        assert!(rect.width >= 18, "button rect: {rect:?}");
        let mut label = String::new();
        for x in rect.x..rect.x + rect.width {
            if let Some(cell) = terminal.backend().buffer().cell((x, rect.y)) {
                label.push_str(cell.symbol());
            }
        }
        assert!(
            label.contains("Open in OpenCode"),
            "footer button label was {label:?}"
        );

        // Clicking the button without a reported project shows a warning and does not spawn.
        app.handle_mouse(MouseEvent {
            kind: MouseEventKind::Down(MouseButton::Left),
            column: rect.x + 2,
            row: rect.y,
            modifiers: KeyModifiers::NONE,
        });
        assert!(app.opencode_open.is_none());
        assert!(app
            .toast
            .as_ref()
            .unwrap()
            .text
            .contains("project directory"));

        // Busy state is guarded.
        let mut session = sample_session("ses_b");
        session.project = Some("/tmp/demo".into());
        app.report.sessions = vec![session];
        app.deleting = true;
        app.start_open_in_opencode();
        assert!(app.opencode_open.is_none());
        assert!(app
            .toast
            .as_ref()
            .unwrap()
            .text
            .contains("Wait for the current operation"));

        // `/opencode` with no active session warns instead of spawning.
        app.deleting = false;
        app.report.sessions.clear();
        app.handle_key(KeyEvent::new(KeyCode::Char('/'), KeyModifiers::NONE));
        for ch in "opencode".chars() {
            app.handle_key(KeyEvent::new(KeyCode::Char(ch), KeyModifiers::NONE));
        }
        assert_eq!(app.prompt_value, "/opencode");
        app.handle_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
        assert!(app.opencode_open.is_none());
        assert!(app
            .toast
            .as_ref()
            .unwrap()
            .text
            .contains("Select a chat first"));
    }

    #[test]
    fn themes_modal_searches_previews_applies_click_and_restores_on_escape() {
        use ratatui::backend::TestBackend;
        use ratatui::Terminal;

        let temp = tempfile::tempdir().unwrap();
        let mut app = test_app(120);
        app.theme_persist_path = Some(temp.path().join("theme.json"));

        // `/themes` opens the searchable picker with all 35 themes.
        app.handle_key(KeyEvent::new(KeyCode::Char('/'), KeyModifiers::NONE));
        for ch in "themes".chars() {
            app.handle_key(KeyEvent::new(KeyCode::Char(ch), KeyModifiers::NONE));
        }
        assert_eq!(app.prompt_value, "/themes");
        app.handle_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
        assert!(
            matches!(
                app.modal,
                Some(Modal::Themes {
                    ref search,
                    index: 22,
                    ..
                }) if search.is_empty()
            ),
            "default selection should be opencode at index 22"
        );

        let backend = TestBackend::new(120, 32);
        let mut terminal = Terminal::new(backend).unwrap();
        terminal.draw(|frame| app.draw(frame)).unwrap();
        let row_hotspots: Vec<Rect> = app
            .modal_hotspots
            .borrow()
            .iter()
            .filter(|(action, _)| matches!(action, ModalClick::ThemeRow(_)))
            .map(|(_, rect)| *rect)
            .collect();
        assert!(!row_hotspots.is_empty(), "theme rows should be clickable");

        // Typing searches and live-previews the first matching theme.
        for ch in "cat".chars() {
            app.handle_key(KeyEvent::new(KeyCode::Char(ch), KeyModifiers::NONE));
        }
        assert_eq!(app.theme_name, "catppuccin");
        assert_eq!(app.theme, ThemePalette::for_name("catppuccin").unwrap());
        app.handle_key(KeyEvent::new(KeyCode::Down, KeyModifiers::NONE));
        assert_eq!(app.theme_name, "catppuccin-frappe");
        app.handle_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
        assert!(app.modal.is_none());
        assert_eq!(app.theme_name, "catppuccin-frappe");
        assert_eq!(
            app.theme,
            ThemePalette::for_name("catppuccin-frappe").unwrap()
        );
        let saved = std::fs::read_to_string(temp.path().join("theme.json")).unwrap();
        assert!(saved.contains("catppuccin-frappe"));
        assert!(app
            .toast
            .as_ref()
            .unwrap()
            .text
            .contains("Theme: catppuccin-frappe"));

        // Escape cancels a live preview and restores the applied theme.
        app.handle_key(KeyEvent::new(KeyCode::Char('/'), KeyModifiers::NONE));
        for ch in "themes".chars() {
            app.handle_key(KeyEvent::new(KeyCode::Char(ch), KeyModifiers::NONE));
        }
        app.handle_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
        for ch in "dra".chars() {
            app.handle_key(KeyEvent::new(KeyCode::Char(ch), KeyModifiers::NONE));
        }
        assert_eq!(app.theme_name, "dracula");
        app.handle_key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE));
        assert!(app.modal.is_none());
        assert_eq!(app.theme_name, "catppuccin-frappe");
        assert_eq!(
            app.theme,
            ThemePalette::for_name("catppuccin-frappe").unwrap()
        );
        let saved = std::fs::read_to_string(temp.path().join("theme.json")).unwrap();
        assert!(saved.contains("catppuccin-frappe"));

        // Mouse click on a theme row applies it; paste filters the list too.
        app.handle_key(KeyEvent::new(KeyCode::Char('/'), KeyModifiers::NONE));
        for ch in "themes".chars() {
            app.handle_key(KeyEvent::new(KeyCode::Char(ch), KeyModifiers::NONE));
        }
        app.handle_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
        app.handle_paste("nord".to_string());
        assert_eq!(app.theme_name, "nord");
        terminal.draw(|frame| app.draw(frame)).unwrap();
        let (_, first_row) = app
            .modal_hotspots
            .borrow()
            .iter()
            .find(|(action, _)| matches!(action, ModalClick::ThemeRow(_)))
            .cloned()
            .expect("visible theme row hotspot");
        app.handle_mouse(MouseEvent {
            kind: MouseEventKind::Down(MouseButton::Left),
            column: first_row.x + 1,
            row: first_row.y,
            modifiers: KeyModifiers::NONE,
        });
        assert!(app.modal.is_none());
        assert_eq!(app.theme_name, "nord");
        assert_eq!(app.theme, ThemePalette::for_name("nord").unwrap());
        let saved = std::fs::read_to_string(temp.path().join("theme.json")).unwrap();
        assert!(saved.contains("nord"));

        // Search with no matches keeps the preview at the original applied theme.
        app.handle_key(KeyEvent::new(KeyCode::Char('/'), KeyModifiers::NONE));
        for ch in "themes".chars() {
            app.handle_key(KeyEvent::new(KeyCode::Char(ch), KeyModifiers::NONE));
        }
        app.handle_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
        for ch in "zzzz".chars() {
            app.handle_key(KeyEvent::new(KeyCode::Char(ch), KeyModifiers::NONE));
        }
        assert_eq!(app.theme_name, "nord");
        app.handle_key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE));
        assert!(app.modal.is_none());
    }
}
