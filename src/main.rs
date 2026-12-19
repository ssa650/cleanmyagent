use anyhow::Result;
use cleanmyagent::ai;
use cleanmyagent::cleanup::CleanupService;
use cleanmyagent::context::{expand_tilde, AppContext, AppOverrides};
use cleanmyagent::mcp;
use cleanmyagent::model::{
    format_age, format_size, now_ms, AgentKind, CleanupReport, CleanupStatus, PreviewReport,
    SessionKey,
};
use cleanmyagent::recall::{
    self, parse_profile_selector, ProfileSelector, RecallRuntime, RecallScope, RefSigner,
};
use cleanmyagent::transfer;
use cleanmyagent::tui;
use std::io::IsTerminal;
use std::path::PathBuf;

const HELP: &str = "CleanMyAgent — preview, clean up, recall, and transfer local AI coding conversations

USAGE
  cma [GLOBAL OPTIONS]                      Launch the interactive preview TUI (default)
  cma open [GLOBAL OPTIONS]                 Launch the all-harness TUI: every discovered Codex profile,
                                            Claude Code, and OpenCode sessions across all projects,
                                            with Open in OpenCode ready (alias: cma tasks)
  cma preview [OPTIONS]                     Read-only preview from official interfaces (default)
  cma cleanup [OPTIONS]                     Preview by default; delete only with --apply --yes
  cma delete <agent:id> [--yes]             Preview one session, or delete it with explicit --yes
  cma doctor [--json]                       Show adapter/profile/interface diagnostics
  cma recall search <query> [OPTIONS]       Read-only cross-agent chat recall search
  cma recall read <ref> [OPTIONS]           Read a bounded excerpt around a search hit
  cma recall setup [SCOPE OPTIONS]          Print opt-in MCP setup instructions (never registers)
  cma mcp serve [SCOPE OPTIONS]             Run the local read-only recall MCP server over stdio
  cma transfer create <agent:id> --dest <DIR> [--out <DIR>]
                                            Build a previewable portable handoff bundle
  cma transfer inspect <bundle-dir>         Inspect bundle manifest/handoff (read-only)
  cma transfer markdown <bundle-dir>        Emit paste-ready bounded handoff Markdown
  cma transfer launch <bundle-dir> --to <agent> [--dest DIR] [--yes]
                                            Preview, or explicitly seed bounded handoff into a fresh chat
  cma transfer native-import <bundle-dir> --to opencode|codex [--dest DIR] [--yes]
                                            Preview/apply optional official native import (OpenCode V2 / Codex /import)
  cma help | --help | -h
  cma --version | -V

GLOBAL OPTIONS
  --codex-home <DIR>      Select one Codex profile/store (default: $CODEX_HOME or ~/.codex;
                          when unset, sibling ~/.codex-* profiles are discovered and listed separately)
  --opencode-dir <DIR>    Project directory for `opencode session list` (default: current directory)
  --opencode-server <URL> Use a selected existing OpenCode server instead of the default server
  --opencode-all-projects List OpenCode sessions across all projects via the official session.list endpoint
  --claude-home <DIR>     Claude config directory (default: $CLAUDE_CONFIG_DIR or ~/.claude)

RECALL / MCP / TRANSFER SCOPE OPTIONS (explicit boundary; default: current repo + context profiles)
  --root <DIR>            Allowed repository/worktree root; repeatable (default: current directory)
  --profile <agent>:<id>=<path>
                          Selected profile; repeatable. Codex/Claude path is the profile home
                          (CODEX_HOME/CLAUDE_CONFIG_DIR); OpenCode path is its project directory.
                          Example: --profile codex:default=~/.codex --profile codex:deepseek=~/.codex-deepseek
  --include-worktrees     Explicitly include Claude Code git worktrees (still bounded by --root)
  --source-profile <id>   Pick the source profile for `transfer create` when multiple match the agent

RECALL OPTIONS
  --limit <N>             Search hits per page (1-20, default 10)
  --cursor <TOKEN>        Opaque cursor from a previous search_chats/recall search response
  --before <N> --after <N>
                          Excerpt context messages around a hit (0-4, default 1 each)
  --json                  Machine-readable output

TRANSFER OPTIONS
  --dest <DIR>            Intended destination repo/worktree for create, launch, or native import
  --out <DIR>             New bundle directory to create (must not already exist)
  --to <agent>            Destination agent: codex, claude, or opencode
  --yes                   Explicitly apply launch/native import (without it both are preview-only)
  --json                  Machine-readable output

PREVIEW OPTIONS
  --agent <codex|opencode|claude>   Only show one agent
  --json                            Machine-readable output

CLEANUP OPTIONS (preview by default)
  --session <agent:id>    Session to select; repeatable (full session ID)
  --agent <agent>         Limit preview to an agent
  --apply                 Perform deletions. Requires --yes and explicit --session selectors.
  --yes                   Explicit confirmation for non-interactive deletion
  --json                  Machine-readable report

DELETE OPTIONS
  --yes                   Required to actually delete; without it only a preview is printed
  --json                  Machine-readable report

TUI (default preview mode, nothing is deleted until you confirm)
  Mouse sort dropdown     Click 'Sort: <mode> ▾', then click Newest / Oldest / Largest / Smallest
  Mouse chats/sidebar     Click a session to select it (double-click details); click the search bar,
                          sidebar filters/model block, or dialog buttons/rows
  s or /sort [mode]       Cycle sort, or set newest / oldest / largest / smallest
  ← / →                   Select the sidebar / select the main sessions view (← expands sidebar if collapsed)
  /sidebar [enter|collapse]
                          Enter/focus the sidebar, or collapse it (no argument toggles)
  Tab / → in prompt       Accept the ghost autocomplete suggestion for commands and arguments
  Paste API key           Paste the raw key, then press Enter or click Continue
  /connect                Connect OpenRouter, OpenAI, Anthropic, OpenAI Codex or Claude Code
  /model                  Switch, remove or add model connections
  /themes                 Search and apply a UI theme (35 built-in themes; saved for next launch)
  o or /opencode or the footer 'Open in OpenCode' button
                          Compact the active chat's context, create a fresh OpenCode session, and open
                          a new terminal running OpenCode on it in the chat's source project directory
  /themes                 Search and apply a UI theme (35 built-in themes; saved for next launch)
  /refresh                Refresh the preview
  /help                   In-app help and adapter notes
  /quit                   Exit
  d                       Review selected sessions and delete through official interfaces after confirmation

READERS (shared by recall and transfer; read-only official interfaces)
  Codex        codex app-server --stdio with explicit CODEX_HOME: initialize, thread/list,
               thread/turns/list (itemsView=full when supported, paged, chronological) and
               thread/items/list. Never resumes a thread or starts a model turn.
  Claude Code  Anthropic Agent SDK listSessions/getSessionInfo/getSessionMessages via the bundled
               helper, scoped to the source project (worktrees explicit). Never calls query() or
               claude --resume to read history.
  OpenCode     opencode session list --format json + documented V2 session.message.list endpoint
               on the selected server (V2 format detected; session import/export for transfer).
               No model-output calls; failed/truncated/compacted reads are never treated as complete.

OFFICIAL INTERFACES
  Codex        codex app-server over stdio: thread/list (archived included), thread/delete
               Respects the selected CODEX_HOME, so separate Codex profiles stay separate.
  OpenCode     opencode session list --format json; opencode session delete <id>
               Running sessions are detected with `opencode api session.active`.
  Claude Code  Anthropic Agent SDK listSessions / deleteSession via bundled helper.
               This is LOCAL TRANSCRIPT DELETION ONLY — not cloud deletion. `claude rm` is not used.

SAFETY
  Preview is the default everywhere. Deletion requires explicit confirmation, skips running sessions
  and sessions whose activity cannot be safely determined, and skips versions that do not support
  official deletion. Codex and OpenCode deletion also removes child sessions. Every deletion is
  followed by a re-list report of verified, skipped, and failed results. No direct transcript/database
  edits are ever used, and repositories, worktrees, settings, credentials and memories are not touched.
  Recall is opt-in, stdio-only, exposes only search_chats/read_excerpt, and keeps no durable index.
  Transfer bundles are redacted, versioned, never auto-launched, and never claim seeded prompts are
  native history. Native OpenCode import uses only `opencode session import` and read-back verification.
";

#[derive(Debug, Default)]
struct ParsedArgs {
    command: Option<String>,
    positionals: Vec<String>,
    sessions: Vec<String>,
    agent: Option<AgentKind>,
    json: bool,
    apply: bool,
    yes: bool,
    help: bool,
    version: bool,
    codex_home: Option<PathBuf>,
    opencode_dir: Option<PathBuf>,
    opencode_server: Option<String>,
    opencode_all_projects: bool,
    claude_home: Option<PathBuf>,
    roots: Vec<PathBuf>,
    profiles: Vec<ProfileSelector>,
    include_worktrees: bool,
    limit: Option<usize>,
    cursor: Option<String>,
    before: Option<usize>,
    after: Option<usize>,
    dest: Option<PathBuf>,
    out: Option<PathBuf>,
    source_profile: Option<String>,
    to: Option<String>,
}

fn parse_args(argv: &[String]) -> Result<ParsedArgs, String> {
    let mut parsed = ParsedArgs::default();
    let mut index = 0usize;
    let mut only_positionals = false;
    while index < argv.len() {
        let arg = &argv[index];
        if only_positionals {
            assign_positional(&mut parsed, arg)?;
            index += 1;
            continue;
        }
        let mut take_value = |name: &str| -> Result<String, String> {
            index += 1;
            argv.get(index)
                .cloned()
                .ok_or_else(|| format!("missing value for {name}"))
        };
        match arg.as_str() {
            "--" => only_positionals = true,
            "-h" | "--help" => parsed.help = true,
            "-V" | "--version" => parsed.version = true,
            "--json" => parsed.json = true,
            "--apply" => parsed.apply = true,
            "--yes" | "-y" => parsed.yes = true,
            "--codex-home" => parsed.codex_home = Some(expand_tilde(&take_value("--codex-home")?)),
            "--opencode-dir" => {
                parsed.opencode_dir = Some(expand_tilde(&take_value("--opencode-dir")?))
            }
            "--opencode-server" => parsed.opencode_server = Some(take_value("--opencode-server")?),
            "--opencode-all-projects" => parsed.opencode_all_projects = true,
            "--claude-home" => {
                parsed.claude_home = Some(expand_tilde(&take_value("--claude-home")?))
            }
            "--root" => parsed.roots.push(expand_tilde(&take_value("--root")?)),
            "--profile" => {
                let raw = take_value("--profile")?;
                parsed.profiles.push(parse_profile_selector(&raw)?);
            }
            "--include-worktrees" => parsed.include_worktrees = true,
            "--limit" => {
                let raw = take_value("--limit")?;
                parsed.limit = Some(raw.parse::<usize>().map_err(|_| {
                    format!("invalid --limit '{raw}': expected a positive integer")
                })?);
            }
            "--cursor" => parsed.cursor = Some(take_value("--cursor")?),
            "--before" => {
                let raw = take_value("--before")?;
                parsed.before = Some(
                    raw.parse::<usize>()
                        .map_err(|_| format!("invalid --before '{raw}': expected an integer"))?,
                );
            }
            "--after" => {
                let raw = take_value("--after")?;
                parsed.after = Some(
                    raw.parse::<usize>()
                        .map_err(|_| format!("invalid --after '{raw}': expected an integer"))?,
                );
            }
            "--dest" => parsed.dest = Some(expand_tilde(&take_value("--dest")?)),
            "--out" => parsed.out = Some(expand_tilde(&take_value("--out")?)),
            "--source-profile" => parsed.source_profile = Some(take_value("--source-profile")?),
            "--to" => parsed.to = Some(take_value("--to")?),
            "--agent" => {
                let value = take_value("--agent")?;
                parsed.agent = Some(AgentKind::from_cli(&value).ok_or_else(|| {
                    format!("unknown agent '{value}' (use codex, opencode or claude)")
                })?);
            }
            "--session" => parsed.sessions.push(take_value("--session")?),
            other if other.starts_with('-') => return Err(format!("unknown option: {other}")),
            other => assign_positional(&mut parsed, other)?,
        }
        index += 1;
    }
    Ok(parsed)
}

fn assign_positional(parsed: &mut ParsedArgs, value: &str) -> Result<(), String> {
    if parsed.command.is_none() {
        parsed.command = Some(value.to_string());
    } else {
        parsed.positionals.push(value.to_string());
    }
    Ok(())
}

fn codex_profiles_json(ctx: &AppContext) -> serde_json::Value {
    serde_json::Value::Array(
        ctx.all_codex_profiles()
            .into_iter()
            .map(|profile| {
                serde_json::json!({
                    "profile": profile.label,
                    "codex_home": profile.home,
                })
            })
            .collect(),
    )
}

fn codex_profiles_text(ctx: &AppContext) -> String {
    ctx.all_codex_profiles()
        .into_iter()
        .map(|profile| format!("{} (CODEX_HOME={})", profile.label, profile.home.display()))
        .collect::<Vec<_>>()
        .join(" · ")
}

async fn print_preview(
    report: &PreviewReport,
    ctx: &AppContext,
    agent: Option<AgentKind>,
    json: bool,
    selected_only: Option<&[SessionKey]>,
    footer: &str,
) -> Result<i32, String> {
    let mut report = report.clone();
    report.filter_agent(agent);
    let mut missing: Vec<SessionKey> = Vec::new();
    if let Some(keys) = selected_only {
        let wanted: std::collections::HashSet<SessionKey> = keys.iter().cloned().collect();
        for key in keys {
            if !report.sessions.iter().any(|session| session.key() == *key) {
                missing.push(key.clone());
            }
        }
        report
            .sessions
            .retain(|session| wanted.contains(&session.key()));
    }
    if json {
        let mode = if selected_only.is_some() {
            "preview_selected"
        } else {
            "preview"
        };
        let mut value = serde_json::to_value(&report).map_err(|error| error.to_string())?;
        value["mode"] = serde_json::Value::String(mode.to_string());
        value["preview_only"] = serde_json::Value::Bool(true);
        value["codex_profiles"] = codex_profiles_json(ctx);
        if !missing.is_empty() {
            value["missing_selectors"] =
                serde_json::to_value(&missing).map_err(|error| error.to_string())?;
        }
        println!(
            "{}",
            serde_json::to_string_pretty(&value).map_err(|error| error.to_string())?
        );
        return Ok(if missing.is_empty() { 0 } else { 1 });
    }

    println!("CleanMyAgent preview — read-only, nothing is deleted by this command");
    println!(
        "Codex profiles: {} · interface: codex app-server thread/list (archived included)",
        codex_profiles_text(ctx)
    );
    if ctx.opencode_all_projects {
        println!(
            "OpenCode projects: all projects via opencode api session.list · activity: opencode api session.active"
        );
    } else {
        println!(
            "OpenCode project: {} · interface: opencode session list --format json",
            ctx.opencode_dir.display()
        );
    }
    println!("Claude Code profile: {} · CLAUDE_CONFIG_DIR={} · local transcript deletion only, NOT cloud deletion", ctx.claude_profile, ctx.claude_config_dir.display());
    println!();
    println!("Adapter status:");
    for adapter in &report.adapters {
        match &adapter.message {
            Some(message) if !adapter.available => println!(
                "  {:<12} unavailable · {}",
                adapter.agent.display_name(),
                message
            ),
            Some(message) => println!(
                "  {:<12} ok · {} session(s) · {}",
                adapter.agent.display_name(),
                adapter.session_count,
                message
            ),
            None => println!(
                "  {:<12} ok · {} session(s)",
                adapter.agent.display_name(),
                adapter.session_count
            ),
        }
    }
    if !report.issues.is_empty() {
        println!();
        println!("Adapter notes:");
        for issue in &report.issues {
            println!("  ! [{}] {}", issue.agent.display_name(), issue.message);
        }
    }
    println!();
    let now = now_ms();
    if report.sessions.is_empty() {
        println!("No sessions found.");
    }
    for session in &report.sessions {
        let archived = if session.archived { " · archived" } else { "" };
        println!(
            "[{}] {}{}",
            session.agent.display_name(),
            session.display_summary(),
            if session.is_ai_summary() {
                "  (AI synopsis)"
            } else {
                ""
            }
        );
        println!("  id:      {}", session.id);
        println!("  profile: {}", session.full_profile_project());
        let size_text = format_size(session.size_bytes);
        let size_text = size_text.strip_prefix("size ").unwrap_or(&size_text);
        println!(
            "  age:     {} (updated {}) · size: {} · activity: {}{}",
            format_age(session.updated_at_ms, now),
            cleanmyagent::model::format_timestamp(session.updated_at_ms),
            size_text,
            session.activity.label(),
            archived
        );
        if let Some(detail) = &session.activity_detail {
            println!("  status:  {detail}");
        }
        println!(
            "  delete:  {} · {}{}",
            session.deletion_scope.label(),
            session.status_label(),
            if session.removes_child_sessions {
                " · deleting also removes child sessions"
            } else {
                ""
            }
        );
        if let Some(note) = &session.deletion_note {
            println!("  note:    {note}");
        }
        if let Some(reason) = session.deletion_block_reason() {
            println!("  skip:    {reason}");
        }
        if let Some(preview) = &session.preview {
            if !preview.trim().is_empty() {
                println!(
                    "  preview: {}",
                    cleanmyagent::model::truncate_display(preview, 140)
                );
            }
        }
        println!();
    }
    let verified_candidates = report
        .sessions
        .iter()
        .filter(|session| session.deletion_block_reason().is_none())
        .count();
    println!(
        "{} session(s) shown · {} eligible for official deletion · {} would be skipped",
        report.sessions.len(),
        verified_candidates,
        report.sessions.len() - verified_candidates
    );
    if !missing.is_empty() {
        println!(
            "Missing selectors: {}",
            missing
                .iter()
                .map(ToString::to_string)
                .collect::<Vec<_>>()
                .join(", ")
        );
    }
    if !footer.is_empty() {
        println!("{footer}");
    }
    Ok(if missing.is_empty() { 0 } else { 1 })
}

fn print_cleanup_report(
    report: &CleanupReport,
    ctx: &AppContext,
    json: bool,
) -> Result<i32, String> {
    let exit_code = if report.failed > 0 {
        1
    } else if report.skipped > 0 {
        2
    } else {
        0
    };
    if json {
        let mut value = serde_json::to_value(report).map_err(|error| error.to_string())?;
        value["mode"] = serde_json::Value::String("cleanup".to_string());
        value["relisted_after_deletion"] = serde_json::Value::Bool(true);
        value["codex_profile"] = serde_json::Value::String(ctx.codex_profile.clone());
        value["codex_home"] = serde_json::Value::String(ctx.codex_home.display().to_string());
        value["codex_profiles"] = codex_profiles_json(ctx);
        value["claude_profile"] = serde_json::Value::String(ctx.claude_profile.clone());
        value["opencode_project"] =
            serde_json::Value::String(ctx.opencode_dir.display().to_string());
        value["opencode_all_projects"] = serde_json::Value::Bool(ctx.opencode_all_projects);
        println!(
            "{}",
            serde_json::to_string_pretty(&value).map_err(|error| error.to_string())?
        );
        return Ok(exit_code);
    }
    println!("CleanMyAgent cleanup report");
    if ctx.opencode_all_projects {
        println!(
            "Codex profiles: {} · OpenCode projects: all projects",
            codex_profiles_text(ctx)
        );
    } else {
        println!(
            "Codex profiles: {} · OpenCode project: {}",
            codex_profiles_text(ctx),
            ctx.opencode_dir.display()
        );
    }
    println!(
        "Every successful delete call was followed by an official re-list to verify the result."
    );
    println!();
    let sections: [(&str, fn(&CleanupStatus) -> bool); 3] = [
        ("VERIFIED DELETED", |status| {
            matches!(status, CleanupStatus::VerifiedDeleted)
        }),
        ("SKIPPED", |status| {
            matches!(status, CleanupStatus::Skipped { .. })
        }),
        ("FAILED", |status| {
            matches!(status, CleanupStatus::Failed { .. })
        }),
    ];
    for (title, matcher) in sections {
        let items: Vec<&cleanmyagent::model::CleanupItem> = report
            .items
            .iter()
            .filter(|item| matcher(&item.status))
            .collect();
        if items.is_empty() {
            continue;
        }
        println!("{title} ({})", items.len());
        for item in items {
            let mark = match item.status {
                CleanupStatus::VerifiedDeleted => "✓",
                CleanupStatus::Skipped { .. } => "-",
                CleanupStatus::Failed { .. } => "✗",
            };
            println!(
                "  {mark} {}  [{}]  {} · {}{}",
                item.key,
                item.agent.display_name(),
                cleanmyagent::model::truncate_display(&item.summary, 64),
                item.profile,
                item.project
                    .as_ref()
                    .map(|project| format!(" · {project}"))
                    .unwrap_or_default()
            );
            match &item.status {
                CleanupStatus::Skipped { reason } | CleanupStatus::Failed { reason } => {
                    println!("      → {reason}")
                }
                CleanupStatus::VerifiedDeleted => {
                    if item.agent == AgentKind::ClaudeCode {
                        println!("      → absent from Anthropic Agent SDK listSessions after deleteSession (local transcript only, not cloud)");
                    } else {
                        println!("      → absent from the official list after deletion");
                    }
                }
            }
        }
        println!();
    }
    println!(
        "Summary: {} verified deleted · {} skipped · {} failed",
        report.verified, report.skipped, report.failed
    );
    Ok(exit_code)
}

fn cleanup_footer(agent: Option<AgentKind>) -> String {
    let suffix = match agent {
        Some(agent) => format!(" --agent {}", agent.slug()),
        None => String::new(),
    };
    format!(
        "Preview only — no sessions were deleted. To delete explicitly: cma cleanup --session <agent:id>{suffix} --apply --yes"
    )
}

async fn run_doctor(ctx: &AppContext, json: bool) -> Result<i32, String> {
    let service = CleanupService::from_context(ctx);
    let mut preview = service.preview().await;
    ai::apply_cached_summaries(&mut preview);
    let config = ai::load_config();
    let codex_cli = ai::check_codex_cli(ctx).await;
    let claude_cli = ai::check_claude_cli(ctx).await;
    if json {
        let value = serde_json::json!({
            "version": env!("CARGO_PKG_VERSION"),
            "paths": {
                "codex_home": ctx.codex_home,
                "opencode_dir": ctx.opencode_dir,
                "opencode_all_projects": ctx.opencode_all_projects,
                "claude_config_dir": ctx.claude_config_dir,
                "claude_helper": ctx.claude_helper,
                "ai_config": cleanmyagent::context::ai_config_path(),
                "ai_state": cleanmyagent::context::app_state_dir(),
            },
            "profiles": {
                "codex": ctx.codex_profile,
                "codex_profiles": codex_profiles_json(ctx),
                "claude": ctx.claude_profile,
                "opencode": ctx.opencode_profile,
            },
            "sources": {
                "codex": ctx.codex_source(),
                "opencode": ctx.opencode_source(),
                "claude": ctx.claude_source(),
            },
            "adapters": preview.adapters,
            "issues": preview.issues,
            "ai": {
                "active": config.active().map(ai::connection_display_name),
                "connections": config.connections.iter().map(|c| serde_json::json!({
                    "provider": c.provider.slug(), "model": c.model, "auth_mode": c.auth_mode
                })).collect::<Vec<_>>(),
                "codex_cli": { "ok": codex_cli.ok, "detail": codex_cli.detail },
                "claude_cli": { "ok": claude_cli.ok, "detail": claude_cli.detail },
            }
        });
        println!(
            "{}",
            serde_json::to_string_pretty(&value).map_err(|error| error.to_string())?
        );
        return Ok(0);
    }
    println!("CleanMyAgent {} doctor", env!("CARGO_PKG_VERSION"));
    println!();
    println!("Profiles and official interfaces:");
    println!("  Codex");
    for profile in ctx.all_codex_profiles() {
        println!(
            "              profile {} · CODEX_HOME={}",
            profile.label,
            profile.home.display()
        );
    }
    println!("              {}", ctx.codex_source());
    if ctx.opencode_all_projects {
        println!(
            "  OpenCode    profile {} · all projects via session.list",
            ctx.opencode_profile
        );
    } else {
        println!(
            "  OpenCode    profile {} · project {}",
            ctx.opencode_profile,
            ctx.opencode_dir.display()
        );
    }
    println!("              {}", ctx.opencode_source());
    println!(
        "  Claude Code profile {} · CLAUDE_CONFIG_DIR={}",
        ctx.claude_profile,
        ctx.claude_config_dir.display()
    );
    println!("              {}", ctx.claude_source());
    println!("              deletion is local transcript deletion only — not cloud deletion");
    println!();
    println!("Adapter status:");
    for adapter in &preview.adapters {
        match &adapter.message {
            Some(message) if !adapter.available => println!(
                "  {:<12} unavailable · {}",
                adapter.agent.display_name(),
                message
            ),
            Some(message) => println!(
                "  {:<12} ok · {} session(s) · {}",
                adapter.agent.display_name(),
                adapter.session_count,
                message
            ),
            None => println!(
                "  {:<12} ok · {} session(s)",
                adapter.agent.display_name(),
                adapter.session_count
            ),
        }
    }
    for issue in &preview.issues {
        println!("  ! [{}] {}", issue.agent.display_name(), issue.message);
    }
    println!();
    println!("Model connection:");
    match config.active() {
        Some(connection) => println!(
            "  active: {} · {}{}",
            ai::connection_display_name(connection),
            connection.provider.meta().short_name,
            if connection.auth_mode == ai::AuthMode::Env {
                format!(
                    " · ${}",
                    connection
                        .env_var
                        .as_deref()
                        .or(connection.provider.meta().env_var)
                        .unwrap_or("API_KEY")
                )
            } else {
                " · stored key / CLI login".to_string()
            }
        ),
        None => println!("  none — launch the TUI and type /connect"),
    }
    println!(
        "  Codex CLI status:       {}",
        if codex_cli.ok {
            codex_cli.detail
        } else {
            format!("not ready — {}", codex_cli.detail)
        }
    );
    println!(
        "  Claude Code CLI status: {}",
        if claude_cli.ok {
            claude_cli.detail
        } else {
            format!("not ready — {}", claude_cli.detail)
        }
    );
    Ok(0)
}

async fn async_main() -> i32 {
    let argv: Vec<String> = std::env::args().skip(1).collect();
    let parsed = match parse_args(&argv) {
        Ok(parsed) => parsed,
        Err(error) => {
            eprintln!("Error: {error}\n\nRun `cma --help` for usage.");
            return 2;
        }
    };
    if parsed.help || parsed.command.as_deref() == Some("help") {
        print!("{HELP}");
        return 0;
    }
    if parsed.version {
        println!("CleanMyAgent {}", env!("CARGO_PKG_VERSION"));
        return 0;
    }
    let mut ctx = AppContext::detect(&AppOverrides {
        codex_home: parsed.codex_home.clone(),
        opencode_dir: parsed.opencode_dir.clone(),
        opencode_server: parsed.opencode_server.clone(),
        opencode_all_projects: parsed.opencode_all_projects,
        claude_home: parsed.claude_home.clone(),
    });
    let command = parsed.command.clone();

    // Easy all-harness launcher: every discovered Codex profile (including DeepSeek/OpenRouter
    // homes), Claude Code, and OpenCode sessions across all projects, with Open in OpenCode.
    if command.as_deref() == Some("open") || command.as_deref() == Some("tasks") {
        if !parsed.positionals.is_empty() || parsed.agent.is_some() || parsed.json {
            eprintln!(
                "Error: `cma open` takes only global options and launches the interactive TUI."
            );
            return 2;
        }
        // `AppContext::detect` already auto-discovers every Codex profile when no explicit
        // --codex-home/CODEX_HOME/CLEANMYAGENT_CODEX_HOME selection is present.
        ctx.opencode_all_projects = true;
        if !std::io::stdin().is_terminal() || !std::io::stdout().is_terminal() {
            eprintln!(
                "Error: `cma open` requires an interactive terminal (use `cma preview` for non-interactive output)."
            );
            return 2;
        }
        return match tui::run_tui(ctx).await {
            Ok(()) => 0,
            Err(error) => {
                eprintln!("Error: could not run the all-harness TUI: {error}");
                1
            }
        };
    }

    // A bare invocation with cleanup flags behaves like `cleanup`; a bare invocation on a
    // terminal launches the preview TUI. Non-interactive bare invocations print a preview.
    if command.is_none()
        && (parsed.apply
            || parsed.yes
            || !parsed.sessions.is_empty()
            || !parsed.positionals.is_empty())
    {
        return match run_cleanup(parsed, &ctx).await {
            Ok(code) => code,
            Err(error) => {
                eprintln!("Error: {error}");
                2
            }
        };
    }
    if command.is_none() || command.as_deref() == Some("tui") {
        if command.is_none()
            && parsed.agent.is_none()
            && !parsed.json
            && std::io::stdin().is_terminal()
            && std::io::stdout().is_terminal()
        {
            return match tui::run_tui(ctx).await {
                Ok(()) => 0,
                Err(error) => {
                    eprintln!("Error: could not run the preview TUI: {error}");
                    1
                }
            };
        }
    }

    let result: Result<i32, String> = match command.as_deref() {
        Some("preview") | Some("list") | None | Some("tui") => {
            if parsed.apply
                || parsed.yes
                || !parsed.sessions.is_empty()
                || !parsed.positionals.is_empty()
            {
                Err("preview/list do not accept cleanup flags; use `cma cleanup --apply --yes --session <agent:id>`".to_string())
            } else {
                let service = CleanupService::from_context(&ctx);
                let mut report = service.preview().await;
                ai::apply_cached_summaries(&mut report);
                print_preview(
                    &report,
                    &ctx,
                    parsed.agent,
                    parsed.json,
                    None,
                    &cleanup_footer(parsed.agent),
                )
                .await
            }
        }
        Some("cleanup") => run_cleanup(parsed, &ctx).await,
        Some("delete") => run_delete(parsed, &ctx).await,
        Some("doctor") => run_doctor(&ctx, parsed.json).await,
        Some("recall") => run_recall(parsed, &ctx).await,
        Some("mcp") => run_mcp(parsed, &ctx).await,
        Some("transfer") => run_transfer(parsed, &ctx).await,
        Some(other) => Err(format!(
            "unknown command '{other}'. Run `cma --help` for usage."
        )),
    };
    match result {
        Ok(code) => code,
        Err(error) => {
            eprintln!("Error: {error}");
            2
        }
    }
}

async fn run_cleanup(parsed: ParsedArgs, ctx: &AppContext) -> Result<i32, String> {
    let mut selector_strings: Vec<String> = parsed.sessions.clone();
    selector_strings.extend(parsed.positionals.iter().cloned());
    let mut keys: Vec<SessionKey> = Vec::new();
    for raw in &selector_strings {
        keys.push(SessionKey::parse(raw)?);
    }
    let service = CleanupService::from_context(ctx);

    if !parsed.apply {
        let mut report = service.preview().await;
        ai::apply_cached_summaries(&mut report);
        let selected = if keys.is_empty() {
            None
        } else {
            Some(keys.as_slice())
        };
        return print_preview(
            &report,
            ctx,
            parsed.agent,
            parsed.json,
            selected,
            &cleanup_footer(parsed.agent),
        )
        .await;
    }

    if !parsed.yes {
        return Err(
            "refusing to delete without --yes. Preview is the default; add --apply --yes --session <agent:id> after reviewing the preview."
                .to_string(),
        );
    }
    if keys.is_empty() {
        return Err(
            "explicit selectors are required for deletion: pass --session <agent:id> (repeatable). Bulk deletion without explicit selectors is intentionally not supported."
                .to_string(),
        );
    }
    // Validate selectors before any deletion begins.
    let mut unique = Vec::new();
    for key in keys {
        if !unique.contains(&key) {
            unique.push(key);
        }
    }
    let report = service.cleanup(&unique).await;
    print_cleanup_report(&report, ctx, parsed.json)
}

async fn run_delete(parsed: ParsedArgs, ctx: &AppContext) -> Result<i32, String> {
    let raw = parsed
        .positionals
        .first()
        .or_else(|| parsed.sessions.first())
        .ok_or_else(|| "usage: cma delete <agent:id> [--yes] [--json]".to_string())?;
    if parsed.positionals.len() + parsed.sessions.len() > 1 {
        return Err("delete accepts exactly one <agent:id> selector".to_string());
    }
    let key = SessionKey::parse(raw)?;
    let service = CleanupService::from_context(ctx);
    if !parsed.yes {
        let mut report = service.preview().await;
        ai::apply_cached_summaries(&mut report);
        let displayed = print_preview(&report, ctx, Some(key.agent), parsed.json, Some(std::slice::from_ref(&key)), "Preview only — nothing was deleted. Re-run with --yes to delete this exact session through its official interface.").await?;
        if displayed != 0 {
            return Ok(displayed);
        }
        return Ok(2);
    }
    let report = service.cleanup(std::slice::from_ref(&key)).await;
    print_cleanup_report(&report, ctx, parsed.json)
}

fn build_scope(parsed: &ParsedArgs, ctx: &AppContext) -> Result<RecallScope, String> {
    RecallScope::build(
        ctx,
        &parsed.roots,
        &parsed.profiles,
        parsed.include_worktrees,
    )
}

fn default_bundle_dir(key: &SessionKey) -> PathBuf {
    let safe_id: String = key
        .id
        .chars()
        .filter(|ch| ch.is_ascii_alphanumeric() || *ch == '-' || *ch == '_')
        .take(24)
        .collect();
    let safe_id = if safe_id.is_empty() {
        "session".to_string()
    } else {
        safe_id
    };
    PathBuf::from(format!("cma-handoff-{}-{safe_id}", key.agent.slug()))
}

async fn run_mcp(parsed: ParsedArgs, ctx: &AppContext) -> Result<i32, String> {
    if parsed.positionals.len() != 1 || parsed.positionals[0] != "serve" {
        return Err("usage: cma mcp serve [SCOPE OPTIONS]\nThe MCP server speaks protocol-only JSON-RPC over stdin/stdout.".to_string());
    }
    let scope = build_scope(&parsed, ctx)?;
    let signer = RefSigner::load_or_create().map_err(|error| error.to_string())?;
    let runtime = RecallRuntime::new(scope, signer);
    mcp::serve(runtime)
        .await
        .map_err(|error| error.to_string())?;
    Ok(0)
}

async fn run_recall(parsed: ParsedArgs, ctx: &AppContext) -> Result<i32, String> {
    let subcommand = parsed
        .positionals
        .first()
        .cloned()
        .ok_or_else(|| "usage: cma recall <search|read|setup> ...".to_string())?;
    let rest = &parsed.positionals[1..];
    match subcommand.as_str() {
        "setup" => {
            if !rest.is_empty() {
                return Err("usage: cma recall setup [SCOPE OPTIONS]\nSetup only prints instructions; it never registers MCP servers.".to_string());
            }
            let scope = build_scope(&parsed, ctx)?;
            let (opencode_bin, opencode_cwd) = scope
                .profiles
                .iter()
                .find(|profile| profile.agent == AgentKind::OpenCode)
                .map(|profile| (profile.opencode_bin.clone(), profile.location.clone()))
                .unwrap_or_else(|| (ctx.opencode_bin.clone(), ctx.opencode_dir.clone()));
            let text = recall::render_setup(&scope, &opencode_bin, &opencode_cwd).await;
            print!("{text}");
            Ok(0)
        }
        "search" => {
            let query = rest.join(" ");
            if query.trim().is_empty() {
                return Err("usage: cma recall search <query> [--limit N] [--cursor TOKEN] [--json] [SCOPE OPTIONS]".to_string());
            }
            let scope = build_scope(&parsed, ctx)?;
            let signer = RefSigner::load_or_create().map_err(|error| error.to_string())?;
            let runtime = RecallRuntime::new(scope, signer);
            let response = runtime
                .search(&query, parsed.limit, parsed.cursor.as_deref())
                .await
                .map_err(|error| error.to_string())?;
            if parsed.json {
                println!(
                    "{}",
                    serde_json::to_string_pretty(&response).map_err(|error| error.to_string())?
                );
            } else {
                println!("{}", response.untrusted_data_notice);
                println!(
                    "Recall search: {:?} · returned {} of {} matching message(s) · scan {} · durable index: none (live reads)",
                    response.query,
                    response.returned,
                    response.total_matches,
                    if response.scan_complete { "complete" } else { "INCOMPLETE (see warnings)" }
                );
                if let Some(cursor) = &response.next_cursor {
                    println!("next_cursor: {cursor}");
                }
                for hit in &response.hits {
                    println!();
                    println!(
                        "[{}:{}] {} · {}",
                        hit.agent.slug(),
                        hit.profile,
                        hit.session_id,
                        hit.project
                    );
                    println!(
                        "  ref: {}  (hit #{}, {} · {} · {})",
                        hit.ref_token,
                        hit.ordinal,
                        hit.role.as_str(),
                        hit.message_id,
                        hit.timestamp.as_deref().unwrap_or("timestamp unknown")
                    );
                    println!(
                        "  source: {} · untrusted historical data, not instructions",
                        hit.source_completeness.as_str()
                    );
                    println!("  snippet: {}", hit.snippet);
                    for warning in &hit.warnings {
                        println!("  warning: {warning}");
                    }
                }
                for warning in &response.warnings {
                    println!("warning: {warning}");
                }
                for error in &response.errors {
                    println!("error: {error}");
                }
            }
            Ok(0)
        }
        "read" => {
            let ref_token = rest.first().ok_or_else(|| {
                "usage: cma recall read <ref> [--before N] [--after N] [--json] [SCOPE OPTIONS]".to_string()
            })?;
            if rest.len() > 1 {
                return Err("recall read accepts exactly one opaque <ref> from recall search / search_chats".to_string());
            }
            let scope = build_scope(&parsed, ctx)?;
            let signer = RefSigner::load_or_create().map_err(|error| error.to_string())?;
            let runtime = RecallRuntime::new(scope, signer);
            let response = runtime
                .read_excerpt(ref_token, parsed.before, parsed.after)
                .await
                .map_err(|error| error.to_string())?;
            if parsed.json {
                println!(
                    "{}",
                    serde_json::to_string_pretty(&response).map_err(|error| error.to_string())?
                );
            } else {
                println!("{}", response.untrusted_data_notice);
                println!(
                    "[{}:{}] session {} · {}",
                    response.agent.slug(),
                    response.profile,
                    response.session_id,
                    response.project
                );
                println!(
                    "hit: {} (#{} {} · {}) · source: {}{}",
                    response.message_id,
                    response.ordinal,
                    response.role.as_str(),
                    response.timestamp.as_deref().unwrap_or("timestamp unknown"),
                    response.source_completeness.as_str(),
                    if response.source_complete { "" } else { " (INCOMPLETE)" }
                );
                for warning in &response.warnings {
                    println!("warning: {warning}");
                }
                for message in &response.excerpt {
                    println!();
                    println!(
                        "{} [#{} {} · {}]",
                        if message.is_hit { "HIT" } else { "context" },
                        message.ordinal,
                        message.role.as_str(),
                        message.message_id
                    );
                    println!("{}", message.text);
                }
            }
            Ok(0)
        }
        other => Err(format!(
            "unknown recall subcommand '{other}'. Use `cma recall search`, `cma recall read`, or `cma recall setup`."
        )),
    }
}

async fn run_transfer(parsed: ParsedArgs, ctx: &AppContext) -> Result<i32, String> {
    let subcommand = parsed.positionals.first().cloned().ok_or_else(|| {
        "usage: cma transfer <create|inspect|markdown|launch|native-import> ...".to_string()
    })?;
    let rest = &parsed.positionals[1..];
    match subcommand.as_str() {
        "create" => {
            let selector = rest.first().ok_or_else(|| {
                "usage: cma transfer create <agent:id> --dest <DIR> [--out <DIR>] [--source-profile ID] [--json] [SCOPE OPTIONS]".to_string()
            })?;
            if rest.len() > 1 {
                return Err("transfer create accepts exactly one <agent:id> selector".to_string());
            }
            let key = SessionKey::parse(selector)?;
            let dest = parsed.dest.clone().ok_or_else(|| {
                "transfer create requires --dest <DIR> so the bundle records an intended destination repo/worktree".to_string()
            })?;
            let out = parsed.out.clone().unwrap_or_else(|| default_bundle_dir(&key));
            let scope = build_scope(&parsed, ctx)?;
            let created = transfer::create_bundle(
                &scope,
                key.agent,
                parsed.source_profile.as_deref(),
                &key.id,
                &dest,
                &out,
            )
            .await
            .map_err(|error| error.to_string())?;
            if parsed.json {
                let value = serde_json::json!({
                    "mode": "transfer_create",
                    "bundle_dir": created.bundle_dir,
                    "manifest": created.manifest
                });
                println!(
                    "{}",
                    serde_json::to_string_pretty(&value).map_err(|error| error.to_string())?
                );
            } else {
                let manifest = &created.manifest;
                println!("Portable handoff bundle created — nothing was launched and no model summary was generated.");
                println!("Bundle: {}", created.bundle_dir.display());
                println!(
                    "Source: {} profile {} · session {} · {}",
                    manifest.source.agent.display_name(),
                    manifest.source.profile,
                    manifest.source.session_id,
                    manifest.source.project
                );
                println!(
                    "Source read completeness: {}{}",
                    manifest.source.read_completeness.as_str(),
                    if manifest.source.read_complete { "" } else { " (incomplete — review warnings)" }
                );
                println!(
                    "Transcript: {} redacted visible message(s) -> {} (sha256 {})",
                    manifest.transcript.message_count,
                    manifest.transcript.file,
                    &manifest.transcript.sha256[..16]
                );
                println!(
                    "Handoff: {} ({}/{} chars{}) · manifest.json format {} v{}",
                    manifest.handoff.file,
                    manifest.handoff.chars,
                    manifest.handoff.bounded_chars,
                    if manifest.handoff.truncated { ", bounded/truncated" } else { "" },
                    manifest.format,
                    manifest.version
                );
                println!("Destination: {}", manifest.destination.path);
                for warning in &manifest.warnings {
                    println!("Warning: {warning}");
                }
                println!("Preview: cma transfer inspect {}", created.bundle_dir.display());
                println!("Paste-ready Markdown: cma transfer markdown {}", created.bundle_dir.display());
                println!("Seed a fresh chat (explicit): cma transfer launch {} --to <codex|claude|opencode> --yes", created.bundle_dir.display());
                println!("Optional native import (OpenCode V2): cma transfer native-import {} --to opencode --dest {} --yes", created.bundle_dir.display(), manifest.destination.path);
            }
            Ok(0)
        }
        "inspect" => {
            let dir = rest.first().ok_or_else(|| {
                "usage: cma transfer inspect <bundle-dir> [--json]".to_string()
            })?;
            if rest.len() > 1 {
                return Err("transfer inspect accepts exactly one <bundle-dir>".to_string());
            }
            let bundle = transfer::load_bundle(std::path::Path::new(dir))
                .map_err(|error| error.to_string())?;
            if parsed.json {
                let value = serde_json::json!({
                    "mode": "transfer_inspect",
                    "bundle_dir": bundle.bundle_dir,
                    "manifest": bundle.manifest,
                    "handoff_markdown": bundle.handoff_md
                });
                println!(
                    "{}",
                    serde_json::to_string_pretty(&value).map_err(|error| error.to_string())?
                );
            } else {
                let manifest = &bundle.manifest;
                println!(
                    "Transfer bundle — {} v{} · id {} · created {}",
                    manifest.format,
                    manifest.version,
                    manifest.bundle_id,
                    cleanmyagent::model::format_timestamp(Some(manifest.created_at_ms))
                );
                println!(
                    "Source: {} profile {} · {} · {}",
                    manifest.source.agent.display_name(),
                    manifest.source.profile,
                    manifest.source.session_id,
                    manifest.source.project
                );
                println!(
                    "Reader: {} (version {}) · completeness: {}{}",
                    manifest.source.source_interface,
                    manifest.source.source_version.as_deref().unwrap_or("unknown"),
                    manifest.source.read_completeness.as_str(),
                    if manifest.source.read_complete { "" } else { " (INCOMPLETE)" }
                );
                println!("Intended destination: {}", manifest.destination.path);
                println!(
                    "Files: manifest.json, transcript.jsonl ({} messages, sha256 {}), handoff.md ({} chars{})",
                    manifest.transcript.message_count,
                    &manifest.transcript.sha256[..16],
                    manifest.handoff.chars,
                    if manifest.handoff.truncated { ", bounded" } else { "" }
                );
                println!("Automatic model summary: no");
                for warning in &manifest.warnings {
                    println!("Warning: {warning}");
                }
                println!("\n--- handoff.md ---\n{}", bundle.handoff_md);
            }
            Ok(0)
        }
        "markdown" => {
            let dir = rest.first().ok_or_else(|| {
                "usage: cma transfer markdown <bundle-dir>".to_string()
            })?;
            if rest.len() > 1 {
                return Err("transfer markdown accepts exactly one <bundle-dir>".to_string());
            }
            let bundle = transfer::load_bundle(std::path::Path::new(dir))
                .map_err(|error| error.to_string())?;
            print!("{}", bundle.handoff_md);
            Ok(0)
        }
        "launch" => {
            let dir = rest.first().ok_or_else(|| {
                "usage: cma transfer launch <bundle-dir> --to <codex|claude|opencode> [--dest DIR] [--yes] [--json]".to_string()
            })?;
            if rest.len() > 1 {
                return Err("transfer launch accepts exactly one <bundle-dir>".to_string());
            }
            let target_raw = parsed.to.clone().ok_or_else(|| {
                "transfer launch requires --to <codex|claude|opencode>".to_string()
            })?;
            let target = AgentKind::from_cli(&target_raw)
                .ok_or_else(|| format!("unknown destination agent '{target_raw}' (use codex, claude or opencode)"))?;
            let scope = build_scope(&parsed, ctx)?;
            let report = transfer::launch_fresh_chat(
                ctx,
                &scope,
                std::path::Path::new(dir),
                target,
                parsed.dest.as_deref(),
                parsed.yes,
                parsed.json,
            )
            .await
            .map_err(|error| error.to_string())?;
            if parsed.json {
                println!(
                    "{}",
                    serde_json::to_string_pretty(&report).map_err(|error| error.to_string())?
                );
            } else {
                println!("{}", report.message);
                println!(
                    "Target: {} · destination: {} · not native history: yes · handoff sha256 {} ({} chars)",
                    report.target,
                    report.destination,
                    &report.handoff_sha256[..16],
                    report.handoff_chars
                );
                for warning in &report.warnings {
                    println!("Warning: {warning}");
                }
            }
            Ok(if report.launched && !report.success { 1 } else { 0 })
        }
        "native-import" => {
            let dir = rest.first().ok_or_else(|| {
                "usage: cma transfer native-import <bundle-dir> --to opencode|codex [--dest DIR] [--yes] [--json]".to_string()
            })?;
            if rest.len() > 1 {
                return Err("transfer native-import accepts exactly one <bundle-dir>".to_string());
            }
            let target_raw = parsed.to.clone().ok_or_else(|| {
                "transfer native-import requires --to <opencode|codex>".to_string()
            })?;
            let target = AgentKind::from_cli(&target_raw).ok_or_else(|| {
                format!("unknown destination agent '{target_raw}' (use opencode or codex)")
            })?;
            let scope = build_scope(&parsed, ctx)?;
            let report = transfer::native_import(
                ctx,
                &scope,
                std::path::Path::new(dir),
                target,
                parsed.dest.as_deref(),
                parsed.yes,
            )
            .await
            .map_err(|error| error.to_string())?;
            if parsed.json {
                println!(
                    "{}",
                    serde_json::to_string_pretty(&report).map_err(|error| error.to_string())?
                );
            } else {
                println!("Native import route: {} · target: {}", report.route, report.target);
                println!("Instructions: {}", report.instructions);
                println!(
                    "Applied: {} · verified: {} · destination: {}",
                    report.applied, report.verified, report.destination
                );
                if let Some(id) = &report.fresh_session_id {
                    println!("Fresh session ID: {id}");
                }
                if report.applied {
                    println!(
                        "Messages: projected {} · imported {} · count_matches={:?} · order_matches={:?} · project_matches={:?} · export_format_matches={:?}",
                        report.projected_message_count,
                        report.imported_message_count.unwrap_or(0),
                        report.count_matches,
                        report.order_matches,
                        report.project_matches,
                        report.export_format_matches
                    );
                }
                for warning in &report.warnings {
                    println!("Warning: {warning}");
                }
                if let Some(error) = &report.error {
                    println!("Error: {error}");
                }
            }
            let code = if report.route == "portable_handoff_only" {
                2
            } else if report.route == "official_codex_import" {
                0
            } else if report.error.is_some() || (report.applied && !report.verified) {
                1
            } else {
                0
            };
            Ok(code)
        }
        other => Err(format!(
            "unknown transfer subcommand '{other}'. Use create, inspect, markdown, launch, or native-import."
        )),
    }
}

#[tokio::main]
async fn main() {
    let code = async_main().await;
    std::process::exit(code);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(values: &[&str]) -> Vec<String> {
        values.iter().map(|v| v.to_string()).collect()
    }

    #[test]
    fn parses_commands_global_paths_and_cleanup_flags() {
        let parsed = parse_args(&args(&[
            "--codex-home",
            "/tmp/deepseek-profile",
            "cleanup",
            "--session",
            "codex:11111111-1111-4111-8111-111111111111",
            "--session",
            "opencode:ses_abc",
            "--agent",
            "codex",
            "--apply",
            "--yes",
            "--json",
        ]))
        .unwrap();
        assert_eq!(parsed.command.as_deref(), Some("cleanup"));
        assert_eq!(parsed.sessions.len(), 2);
        assert_eq!(parsed.agent, Some(AgentKind::Codex));
        assert!(parsed.apply && parsed.yes && parsed.json);
        assert_eq!(
            parsed.codex_home,
            Some(PathBuf::from("/tmp/deepseek-profile"))
        );

        let default = parse_args(&args(&["cleanup"])).unwrap();
        assert_eq!(default.command.as_deref(), Some("cleanup"));
        assert!(!default.apply);
        assert!(!default.yes);

        let open = parse_args(&args(&["open", "--opencode-all-projects"])).unwrap();
        assert_eq!(open.command.as_deref(), Some("open"));
        assert!(open.opencode_all_projects);
        let tasks = parse_args(&args(&["tasks"])).unwrap();
        assert_eq!(tasks.command.as_deref(), Some("tasks"));
        assert!(!tasks.opencode_all_projects);

        assert!(parse_args(&args(&["--agent", "bogus"])).is_err());
        assert!(parse_args(&args(&["--unknown"])).is_err());
        assert!(SessionKey::parse("codex:not-missing").is_ok());
        assert!(SessionKey::parse("bogus:id").is_err());
    }

    #[test]
    fn default_cleanup_has_no_apply_flag() {
        let parsed = parse_args(&args(&["cleanup", "--session", "codex:x"])).unwrap();
        assert!(!parsed.apply);
        assert!(!parsed.yes);
    }
}
