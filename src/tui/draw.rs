use super::theme::*;
use super::*;
use crate::model::{
    display_width, format_size, format_timestamp, pad_display, truncate_display, wrap_text,
};
use ratatui::layout::{Alignment, Constraint, Layout, Rect};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span, Text};
use ratatui::widgets::{Block, BorderType, Borders, Clear, Paragraph};
use ratatui::Frame;

fn padded_inner(inner: Rect) -> Rect {
    Rect {
        x: inner.x.saturating_add(1),
        y: inner.y,
        width: inner.width.saturating_sub(2),
        height: inner.height,
    }
}

fn fg(text: impl Into<String>, color: Color) -> Span<'static> {
    Span::styled(text.into(), Style::default().fg(color))
}

fn strong(text: impl Into<String>, color: Color) -> Span<'static> {
    Span::styled(
        text.into(),
        Style::default().fg(color).add_modifier(Modifier::BOLD),
    )
}

fn padded_line(mut spans: Vec<Span<'static>>, width: usize, style: Style) -> Line<'static> {
    let used: usize = spans.iter().map(|span| display_width(&span.content)).sum();
    if used < width {
        spans.push(Span::styled(" ".repeat(width - used), style));
    }
    Line::from(spans).style(style)
}

fn plain_padded(text: String, width: usize, style: Style) -> Line<'static> {
    let clipped = truncate_display(&text, width);
    padded_line(vec![Span::styled(clipped, style)], width, style)
}

fn clip_spans(spans: Vec<Span<'static>>, max_width: usize) -> Vec<Span<'static>> {
    let mut out = Vec::new();
    let mut used = 0usize;
    for span in spans {
        let width = display_width(&span.content);
        if used + width <= max_width {
            used += width;
            out.push(span);
            continue;
        }
        let remaining = max_width.saturating_sub(used);
        if remaining > 0 {
            out.push(Span::styled(
                truncate_display(&span.content, remaining),
                span.style,
            ));
        }
        break;
    }
    out
}

fn toast_color(tone: ToastTone, theme: &ThemePalette) -> Color {
    match tone {
        ToastTone::Info => theme.primary,
        ToastTone::Success => theme.success,
        ToastTone::Warning => theme.warning,
        ToastTone::Error => theme.error,
    }
}

fn ai_provider_color(provider: ai::AiProviderId, theme: &ThemePalette) -> Color {
    match provider {
        ai::AiProviderId::OpenRouter => theme.ai,
        ai::AiProviderId::OpenAi => theme.success,
        ai::AiProviderId::Anthropic => theme.claude,
        ai::AiProviderId::Codex => theme.codex,
        ai::AiProviderId::ClaudeCode => theme.claude,
    }
}

fn button_row_hotspots(
    area: Rect,
    modal_width: u16,
    modal_height: u16,
    border: Color,
    line_index: usize,
    labels: &[(ModalClick, &str)],
    gap: usize,
    theme: &ThemePalette,
) -> Vec<(ModalClick, Rect)> {
    if labels.is_empty() {
        return Vec::new();
    }
    let (_, inner, _) = cleared_block(area, modal_width, modal_height, border, None, theme);
    let content_rows = inner.height.saturating_sub(1) as usize;
    if line_index >= content_rows || inner.width == 0 {
        return Vec::new();
    }
    let total_width: usize = labels
        .iter()
        .map(|(_, label)| display_width(label))
        .sum::<usize>()
        + gap * labels.len().saturating_sub(1);
    if total_width > inner.width as usize {
        return Vec::new();
    }
    let mut x = inner.x + inner.width - total_width as u16;
    let y = inner.y + line_index as u16;
    let mut hotspots = Vec::new();
    for (action, label) in labels {
        let width = display_width(label).min(u16::MAX as usize) as u16;
        hotspots.push((
            action.clone(),
            Rect {
                x,
                y,
                width,
                height: 1,
            },
        ));
        x = x.saturating_add(width).saturating_add(gap as u16);
    }
    hotspots
}

fn cleared_block(
    area: Rect,
    width: u16,
    height: u16,
    border: Color,
    title: Option<Line<'static>>,
    theme: &ThemePalette,
) -> (Rect, Rect, Block<'static>) {
    let width = width.min(area.width.saturating_sub(2)).max(10);
    let height = height.min(area.height.saturating_sub(2)).max(4);
    let x = area.x + (area.width.saturating_sub(width)) / 2;
    let y = area.y + (area.height.saturating_sub(height)) / 2;
    let rect = Rect {
        x,
        y,
        width,
        height,
    };
    let mut block = Block::default()
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .border_style(Style::default().fg(border))
        .style(Style::default().bg(theme.panel).fg(theme.text));
    if let Some(title) = title {
        block = block.title(title);
    }
    let padded = padded_inner(block.inner(rect));
    (rect, padded, block)
}

impl App {
    pub(super) fn draw(&self, frame: &mut Frame) {
        let area = frame.area();
        let empty = Rect {
            x: 0,
            y: 0,
            width: 0,
            height: 0,
        };
        self.sort_button_rect.set(empty);
        self.sort_option_rects.borrow_mut().clear();
        self.sidebar_rect.set(empty);
        self.sidebar_row_rects.borrow_mut().clear();
        self.session_row_rects.borrow_mut().clear();
        self.prompt_rect.set(empty);
        self.connect_button_rect.set(empty);
        self.sidebar_model_rect.set(empty);
        self.sidebar_hint_rect.set(empty);
        self.opencode_button_rect.set(empty);
        self.modal_hotspots.borrow_mut().clear();
        frame.render_widget(
            Block::default().style(Style::default().bg(self.theme.bg).fg(self.theme.text)),
            area,
        );
        if area.width < 72 || area.height < 20 {
            let lines = vec![
                Line::from(strong("CleanMyAgent", self.theme.primary)).alignment(Alignment::Center),
                Line::from(format!(
                    "Terminal is too small ({}×{})",
                    area.width, area.height
                ))
                .alignment(Alignment::Center)
                .style(Style::default().fg(self.theme.text_muted)),
                Line::from("Resize to at least 72×20 · q to quit")
                    .alignment(Alignment::Center)
                    .style(Style::default().fg(self.theme.text_faint)),
            ];
            let rect = Rect {
                x: area.x,
                y: area.y + area.height / 2,
                width: area.width,
                height: 3.min(area.height),
            };
            frame.render_widget(Paragraph::new(Text::from(lines)), rect);
            return;
        }

        let chunks = Layout::vertical([
            Constraint::Length(1),
            Constraint::Length(1),
            Constraint::Min(8),
            Constraint::Length(1),
        ])
        .split(area);
        self.draw_topbar(frame, chunks[0]);
        self.draw_footer(frame, chunks[3]);

        let outer = Layout::horizontal([
            Constraint::Length(1),
            Constraint::Min(0),
            Constraint::Length(1),
        ])
        .split(chunks[2]);
        let body = outer[1];
        let wide = body.width >= 124;
        let show_sidebar = body.width >= 90 && !self.sidebar_collapsed;
        let sidebar_width = if wide { 28 } else { 26 };

        if wide && show_sidebar {
            let columns = Layout::horizontal([
                Constraint::Length(sidebar_width),
                Constraint::Length(1),
                Constraint::Min(40),
                Constraint::Length(1),
                Constraint::Length(38),
            ])
            .split(body);
            self.draw_sidebar(frame, columns[0]);
            self.draw_main(frame, columns[2]);
            self.draw_inspector(frame, columns[4]);
        } else if wide {
            let columns = Layout::horizontal([
                Constraint::Min(40),
                Constraint::Length(1),
                Constraint::Length(38),
            ])
            .split(body);
            self.draw_main(frame, columns[0]);
            self.draw_inspector(frame, columns[2]);
        } else if show_sidebar {
            let columns = Layout::horizontal([
                Constraint::Length(sidebar_width),
                Constraint::Length(1),
                Constraint::Min(40),
            ])
            .split(body);
            self.draw_sidebar(frame, columns[0]);
            self.draw_main(frame, columns[2]);
        } else {
            self.draw_main(frame, body);
        }

        if !wide && self.inspector_open {
            let overlay_width = 44.min(body.width.saturating_sub(4));
            let rect = Rect {
                x: body.x + body.width.saturating_sub(overlay_width),
                y: body.y,
                width: overlay_width,
                height: body.height,
            };
            frame.render_widget(Clear, rect);
            self.draw_inspector(frame, rect);
        }

        if let Some(modal) = &self.modal {
            self.draw_modal(frame, modal);
        }

        if let Some(toast) = &self.toast {
            if toast.expires_at_ms > now_ms() {
                self.draw_toast(frame, toast);
            }
        }
    }

    fn draw_topbar(&self, frame: &mut Frame, area: Rect) {
        let width = area.width.saturating_sub(2) as usize;
        let right_full = match self.ai_config.active() {
            Some(connection) => format!("✦ {}", ai::connection_display_name(connection)),
            None => "No model connected  ·  /connect".to_string(),
        };
        let right = truncate_display(
            &right_full,
            (width * 44 / 100)
                .clamp(20, 54)
                .min(width.saturating_sub(20)),
        );
        let left_budget = width.saturating_sub(display_width(&right) + 2);
        let left_full = format!(
            "◆ CleanMyAgent  PREVIEW{}",
            if self.loading { "  · loading…" } else { "" }
        );
        let left = truncate_display(&left_full, left_budget);
        let left_used = display_width(&left);
        let mut spans = Vec::new();
        if left.starts_with("◆ CleanMyAgent") {
            spans.push(strong("◆ CleanMyAgent", self.theme.primary));
            let rest = &left["◆ CleanMyAgent".len()..];
            if rest.contains("PREVIEW") {
                let (preview_part, tail) = rest.split_once("PREVIEW").unwrap_or((rest, ""));
                if !preview_part.is_empty() {
                    spans.push(fg(preview_part.to_string(), self.theme.text_muted));
                }
                if rest.contains("PREVIEW") {
                    spans.push(fg("PREVIEW", self.theme.warning));
                }
                if !tail.is_empty() {
                    spans.push(fg(tail.to_string(), self.theme.text_faint));
                }
            } else if !rest.is_empty() {
                spans.push(fg(rest.to_string(), self.theme.text_faint));
            }
        } else {
            spans.push(fg(left, self.theme.text));
        }
        let pad = width.saturating_sub(left_used + display_width(&right));
        let style = Style::default().fg(self.theme.text).bg(self.theme.bg);
        spans.push(Span::styled(" ".repeat(pad), style));
        let right_width = display_width(&right) as u16;
        let right_x = area
            .x
            .saturating_add(1)
            .saturating_add(left_used as u16)
            .saturating_add(pad as u16);
        if right_width > 0 {
            self.connect_button_rect.set(Rect {
                x: right_x,
                y: area.y,
                width: right_width,
                height: 1,
            });
        }
        spans.push(fg(
            right,
            if self.ai_config.active().is_some() {
                self.theme.primary
            } else {
                self.theme.text_muted
            },
        ));
        let content_width = width;
        let rect = Rect {
            x: area.x + 1,
            y: area.y,
            width: area.width.saturating_sub(2),
            height: 1,
        };
        frame.render_widget(
            Paragraph::new(padded_line(spans, content_width, style)),
            rect,
        );
    }

    fn draw_footer(&self, frame: &mut Frame, area: Rect) {
        let width = area.width.saturating_sub(2) as usize;
        let style = Style::default().fg(self.theme.text_faint).bg(self.theme.bg);
        let mut spans: Vec<Span<'static>> = Vec::new();
        if self.deleting {
            spans.push(fg("Working…", self.theme.primary));
            spans.push(fg(
                "  calling the official deletion interface, then re-listing to verify",
                self.theme.text_faint,
            ));
        } else if let Some(generation) = &self.generation {
            let current = (generation.processed + 1).min(generation.total);
            spans.push(fg(
                format!("✦ Summarizing {current}/{}", generation.total),
                self.theme.primary,
            ));
            if generation.failed > 0 {
                spans.push(fg(
                    format!("  ·  {} failed", generation.failed),
                    self.theme.warning,
                ));
            }
            spans.push(fg(
                "  ·  esc cancel (after current request)  ·  q quit",
                self.theme.text_faint,
            ));
        } else if self.prompt_active {
            spans.extend([
                fg("enter", self.theme.primary),
                fg(" apply / run command  ", self.theme.text_faint),
                fg("esc", self.theme.primary),
                fg(" clear  ", self.theme.text_faint),
                fg("ctrl+u", self.theme.primary),
                fg(" clear input  ", self.theme.text_faint),
                fg("↑↓", self.theme.primary),
                fg(" move", self.theme.text_faint),
            ]);
        } else if self.sort_menu_open {
            spans.extend([
                fg("↑↓", self.theme.primary),
                fg(" choose sort  ·  ", self.theme.text_faint),
                fg("enter", self.theme.primary),
                fg(" apply  ·  ", self.theme.text_faint),
                fg("esc", self.theme.primary),
                fg(
                    " close  ·  click an option with the mouse",
                    self.theme.text_faint,
                ),
            ]);
        } else if self.focus == FocusArea::Sidebar {
            spans.extend([
                fg("↑↓", self.theme.primary),
                fg(" filter  ·  ", self.theme.text_faint),
                fg("→", self.theme.primary),
                fg(" main view  ·  ", self.theme.text_faint),
                fg("enter", self.theme.primary),
                fg(" sessions  ·  ", self.theme.text_faint),
                fg("/", self.theme.primary),
                fg(" commands  ·  ", self.theme.text_faint),
                fg("?", self.theme.primary),
                fg(" help  ·  ", self.theme.text_faint),
                fg("q", self.theme.primary),
                fg(" quit", self.theme.text_faint),
            ]);
        } else {
            let arrow = self.sidebar_available();
            let hints: Vec<(&str, &str)> = if width >= 122 {
                let mut hints = vec![
                    ("↑↓", " navigate  "),
                    ("space", " select  "),
                    ("i", " AI summary  "),
                    ("d", " delete  "),
                ];
                if arrow {
                    hints.push(("←", " sidebar  "));
                }
                hints.extend([
                    ("/", " commands & search  "),
                    ("?", " help  "),
                    ("q", " quit"),
                ]);
                hints
            } else if width >= 94 {
                let mut hints = vec![
                    ("↑↓", " move  "),
                    ("space", " select  "),
                    ("i", " summary  "),
                    ("d", " delete  "),
                ];
                if arrow && width >= 100 {
                    hints.push(("←", " sidebar  "));
                }
                hints.extend([("/", " commands  "), ("?", " help  "), ("q", " quit")]);
                hints
            } else {
                vec![
                    ("↑↓", " move  "),
                    ("space", " select  "),
                    ("i", " AI  "),
                    ("d", " delete  "),
                    ("/", " cmds  "),
                    ("?", " help  "),
                    ("q", " quit"),
                ]
            };
            let selected = self.selected_count();
            if selected > 0 {
                spans.push(fg(format!("✓ {selected} selected  "), self.theme.success));
            }
            for (index, (key, label)) in hints.iter().enumerate() {
                if index > 0 {
                    spans.push(fg(" · ", self.theme.text_faint));
                }
                spans.push(fg(*key, self.theme.primary));
                spans.push(fg(*label, self.theme.text_faint));
            }
        }
        let show_button = self.active_session().is_some()
            && !self.deleting
            && self.generation.is_none()
            && width >= 36;
        if show_button {
            let label = if self.opencode_open.is_some() {
                " ◌ Opening in OpenCode… "
            } else {
                " Open in OpenCode "
            };
            let button_width = display_width(label).min(width) as u16;
            let button_x = area
                .x
                .saturating_add(1)
                .saturating_add(width.saturating_sub(button_width as usize) as u16);
            let button_rect = Rect {
                x: button_x,
                y: area.y,
                width: button_width,
                height: 1,
            };
            self.opencode_button_rect.set(button_rect);
            let gap = 1usize;
            let left_width = width
                .saturating_sub(button_width as usize)
                .saturating_sub(gap);
            let left_rect = Rect {
                x: area.x + 1,
                y: area.y,
                width: left_width as u16,
                height: 1,
            };
            frame.render_widget(
                Paragraph::new(padded_line(
                    clip_spans(spans, left_width),
                    left_width,
                    style,
                )),
                left_rect,
            );
            let button_style = if self.opencode_open.is_some() {
                Style::default()
                    .bg(self.theme.element)
                    .fg(self.theme.primary)
            } else {
                Style::default()
                    .bg(self.theme.primary)
                    .fg(self.theme.bg)
                    .add_modifier(Modifier::BOLD)
            };
            frame.render_widget(
                Paragraph::new(Line::from(Span::styled(label, button_style))),
                button_rect,
            );
        } else {
            let left_width = width;
            let rect = Rect {
                x: area.x + 1,
                y: area.y,
                width: area.width.saturating_sub(2),
                height: 1,
            };
            frame.render_widget(
                Paragraph::new(padded_line(
                    clip_spans(spans, left_width),
                    left_width,
                    style,
                )),
                rect,
            );
        }
    }

    fn draw_sidebar(&self, frame: &mut Frame, area: Rect) {
        self.sidebar_rect.set(area);
        self.sidebar_row_rects.borrow_mut().clear();
        let sidebar_focused = self.focus == FocusArea::Sidebar;
        let block = Block::default()
            .borders(Borders::ALL)
            .border_type(BorderType::Rounded)
            .border_style(Style::default().fg(if sidebar_focused {
                self.theme.primary
            } else {
                self.theme.border
            }))
            .style(Style::default().bg(self.theme.panel).fg(self.theme.text));
        let inner = padded_inner(block.inner(area));
        frame.render_widget(block, area);
        let width = inner.width as usize;
        let style = Style::default().bg(self.theme.panel).fg(self.theme.text);
        let mut lines: Vec<Line<'static>> = Vec::new();
        let roomy = inner.height >= 18;
        if roomy {
            lines.push(plain_padded(
                "PREVIEW".to_string(),
                width,
                Style::default()
                    .bg(self.theme.panel)
                    .fg(self.theme.text_muted),
            ));
            lines.push(padded_line(
                vec![strong(
                    format!("{} sessions", self.report.sessions.len()),
                    self.theme.primary,
                )],
                width,
                style,
            ));
            lines.push(plain_padded(
                if self.loading {
                    "scanning official interfaces…".to_string()
                } else {
                    "nothing deleted yet".to_string()
                },
                width,
                Style::default()
                    .bg(self.theme.panel)
                    .fg(self.theme.text_faint),
            ));
            if self.selected_count() > 0 {
                lines.push(padded_line(
                    vec![fg(
                        format!("{} selected", self.selected_count()),
                        self.theme.success,
                    )],
                    width,
                    style,
                ));
            }
            lines.push(plain_padded(String::new(), width, style));
            lines.push(plain_padded(
                "AGENTS".to_string(),
                width,
                Style::default()
                    .bg(self.theme.panel)
                    .fg(self.theme.text_muted),
            ));
        } else {
            lines.push(padded_line(
                vec![strong(
                    format!("{} sessions", self.report.sessions.len()),
                    self.theme.primary,
                )],
                width,
                style,
            ));
        }

        let count_for = |agent: AgentKind| {
            self.report
                .sessions
                .iter()
                .filter(|session| session.agent == agent)
                .count()
        };
        let rows: Vec<(Filter, &str, Option<Color>, usize)> = vec![
            (
                Filter::All,
                "All sessions",
                None,
                self.report.sessions.len(),
            ),
            (
                Filter::Agent(AgentKind::Codex),
                "Codex",
                Some(self.theme.codex),
                count_for(AgentKind::Codex),
            ),
            (
                Filter::Agent(AgentKind::OpenCode),
                "OpenCode",
                Some(self.theme.opencode),
                count_for(AgentKind::OpenCode),
            ),
            (
                Filter::Agent(AgentKind::ClaudeCode),
                "Claude",
                Some(self.theme.claude),
                count_for(AgentKind::ClaudeCode),
            ),
        ];
        for (filter, label, color, count) in rows {
            let active = self.filter == filter;
            let focused_active = active && sidebar_focused;
            let line_style = if focused_active {
                Style::default().bg(self.theme.primary).fg(self.theme.bg)
            } else if active {
                Style::default().bg(self.theme.element).fg(self.theme.text)
            } else {
                style
            };
            let row_y = inner.y.saturating_add(lines.len() as u16);
            self.sidebar_row_rects.borrow_mut().push((
                filter,
                Rect {
                    x: inner.x,
                    y: row_y,
                    width: inner.width,
                    height: 1,
                },
            ));
            let marker = if active { "▸ " } else { "  " };
            let marker_color = if focused_active {
                self.theme.bg
            } else if active {
                self.theme.primary
            } else {
                self.theme.text_faint
            };
            let label_width = width.saturating_sub(2 + 5);
            let mut spans = vec![fg(marker, marker_color)];
            if let Some(color) = color {
                spans.push(fg("● ", if focused_active { self.theme.bg } else { color }));
            }
            spans.push(fg(
                pad_display(
                    label,
                    label_width.saturating_sub(if color.is_some() { 2 } else { 0 }),
                    false,
                ),
                if focused_active {
                    self.theme.bg
                } else if active {
                    self.theme.text
                } else {
                    self.theme.text_muted
                },
            ));
            spans.push(fg(
                pad_display(&count.to_string(), 5, true),
                if focused_active {
                    self.theme.bg
                } else {
                    self.theme.text_faint
                },
            ));
            lines.push(padded_line(spans, width, line_style));
        }

        if roomy && !self.report.issues.is_empty() {
            lines.push(plain_padded(String::new(), width, style));
            for issue in self.report.issues.iter().take(2) {
                lines.push(plain_padded(
                    format!("⚠ {}", issue.message),
                    width,
                    Style::default().bg(self.theme.panel).fg(self.theme.warning),
                ));
            }
        }

        // Bottom-anchored model + preview hint block.
        let mut bottom: Vec<Line<'static>> = Vec::new();
        if roomy {
            bottom.push(plain_padded(
                "MODEL".to_string(),
                width,
                Style::default()
                    .bg(self.theme.panel)
                    .fg(self.theme.text_muted),
            ));
        }
        match self.ai_config.active() {
            Some(connection) => {
                bottom.push(plain_padded(
                    connection.provider.meta().short_name.to_string(),
                    width,
                    Style::default().bg(self.theme.panel).fg(self.theme.primary),
                ));
                let model = connection
                    .model_label
                    .as_deref()
                    .filter(|label| !label.is_empty())
                    .unwrap_or(if connection.model.is_empty() {
                        "CLI default"
                    } else {
                        &connection.model
                    });
                bottom.push(plain_padded(model.to_string(), width, style));
                if roomy {
                    bottom.push(plain_padded(
                        "/connect to change model".to_string(),
                        width,
                        Style::default()
                            .bg(self.theme.panel)
                            .fg(self.theme.text_faint),
                    ));
                }
            }
            None => {
                bottom.push(plain_padded(
                    "No model connected".to_string(),
                    width,
                    Style::default()
                        .bg(self.theme.panel)
                        .fg(self.theme.text_muted),
                ));
                bottom.push(plain_padded(
                    "/connect to add one".to_string(),
                    width,
                    Style::default()
                        .bg(self.theme.panel)
                        .fg(self.theme.text_faint),
                ));
            }
        }
        if roomy {
            let hint = if sidebar_focused {
                "↑↓ filter · → main view"
            } else {
                "← enter sidebar"
            };
            bottom.push(plain_padded(
                hint.to_string(),
                width,
                Style::default()
                    .bg(self.theme.panel)
                    .fg(if sidebar_focused {
                        self.theme.primary
                    } else {
                        self.theme.text_faint
                    }),
            ));
        }
        let available = inner.height as usize;
        let spacer = available.saturating_sub(lines.len() + bottom.len());
        lines.extend(std::iter::repeat(plain_padded(String::new(), width, style)).take(spacer));
        let bottom_y = inner.y.saturating_add(lines.len() as u16);
        if !bottom.is_empty() {
            let hint_rows = if roomy { 1u16 } else { 0 };
            let model_rows = (bottom.len() as u16).saturating_sub(hint_rows);
            if model_rows > 0 {
                self.sidebar_model_rect.set(Rect {
                    x: inner.x,
                    y: bottom_y,
                    width: inner.width,
                    height: model_rows.min(available as u16),
                });
            }
            if roomy {
                self.sidebar_hint_rect.set(Rect {
                    x: inner.x,
                    y: bottom_y.saturating_add(model_rows),
                    width: inner.width,
                    height: 1,
                });
            }
        }
        lines.extend(bottom);
        lines.truncate(available);
        frame.render_widget(Paragraph::new(Text::from(lines)).style(style), inner);
    }

    fn list_rows(&self, indices: &[usize], area: Rect) -> Vec<Line<'static>> {
        let width = area.width as usize;
        let height = area.height as usize;
        let mut output: Vec<Line<'static>> = Vec::new();
        let list_style = Style::default().bg(self.theme.panel).fg(self.theme.text);
        let scroll = self.scroll;
        let end = scroll + height;
        let active_filtered = self.active.min(indices.len().saturating_sub(1));
        let mut cursor = 0usize;
        let mut last_group: Option<String> = None;
        for (filtered_index, report_index) in indices.iter().enumerate() {
            let session = &self.report.sessions[*report_index];
            let group = super::group_label(session.updated_at_ms, self.now_ms);
            if last_group.as_deref() != Some(group.as_str()) {
                let header_start = cursor;
                cursor += 1;
                if header_start >= scroll && header_start < end {
                    let label = format!("── {group} ");
                    let dashes = "─".repeat(width.saturating_sub(display_width(&label)));
                    output.push(padded_line(
                        vec![fg(format!("{label}{dashes}"), self.theme.border)],
                        width,
                        list_style,
                    ));
                }
                last_group = Some(group);
            }
            let row_start = cursor;
            cursor += 3;
            if cursor <= scroll {
                continue;
            }
            if row_start >= end {
                break;
            }
            let active = filtered_index == active_filtered;
            let selected = self.selected.contains(&session.key());
            let row_bg = if active {
                self.theme.element
            } else if selected {
                self.theme.element_soft
            } else {
                self.theme.panel
            };
            let row_style = Style::default().bg(row_bg).fg(self.theme.text);
            let row_lines = self.session_lines(session, width, active, selected, row_style);
            for (line_offset, line) in row_lines.into_iter().enumerate() {
                let global = row_start + line_offset;
                if global >= scroll && global < end {
                    output.push(line);
                }
            }
            let visible_start = row_start.max(scroll);
            let visible_end = cursor.min(end);
            if visible_end > visible_start {
                self.session_row_rects.borrow_mut().push((
                    session.key(),
                    Rect {
                        x: area.x,
                        y: area.y + (visible_start - scroll) as u16,
                        width: area.width,
                        height: (visible_end - visible_start) as u16,
                    },
                ));
            }
        }
        output.truncate(height);
        output
    }

    fn session_lines(
        &self,
        session: &SessionRecord,
        width: usize,
        active: bool,
        selected: bool,
        row_style: Style,
    ) -> Vec<Line<'static>> {
        let agent_color = self.theme.agent_color(session.agent);
        let marker = if active {
            "▌ "
        } else if selected {
            " ●"
        } else {
            "  "
        };
        let tag = session.agent.tag();
        let size = pad_display(&format_size(session.size_bytes), 10, true);
        let summary_text = if session.is_ai_summary() {
            format!("✦ {}", session.display_summary())
        } else {
            session.display_summary().to_string()
        };
        let summary_width = width.saturating_sub(22).max(6);
        let summary_span_color = if session.is_ai_summary() {
            self.theme.ai
        } else if active {
            self.theme.text
        } else {
            self.theme.text
        };
        let summary = pad_display(&summary_text, summary_width, false);
        let line1 = padded_line(
            vec![
                fg(
                    marker,
                    if active {
                        self.theme.primary
                    } else if selected {
                        self.theme.success
                    } else {
                        self.theme.text_faint
                    },
                ),
                fg(tag, agent_color),
                fg(" ", self.theme.text_faint),
                Span::styled(
                    summary,
                    Style::default()
                        .fg(summary_span_color)
                        .add_modifier(if active {
                            Modifier::BOLD
                        } else {
                            Modifier::empty()
                        }),
                ),
                fg(" ", self.theme.text_faint),
                fg(
                    size,
                    if active {
                        self.theme.text_muted
                    } else {
                        self.theme.text_faint
                    },
                ),
            ],
            width,
            row_style,
        );

        let status = session.status_label();
        let id_prefix = "  ID ";
        let id_width = display_width(session.id.as_str());
        let remaining = width.saturating_sub(display_width(id_prefix) + id_width + 1);
        let status_span = if remaining >= 6 {
            let shown = truncate_display(&status, remaining);
            let color = match session.activity {
                crate::model::Activity::Running => self.theme.warning,
                crate::model::Activity::Unknown => self.theme.error,
                crate::model::Activity::Idle => self.theme.text_faint,
            };
            let gap = remaining.saturating_sub(display_width(&shown));
            Some(vec![
                Span::styled(" ".repeat(gap), row_style),
                fg(shown, color),
            ])
        } else {
            None
        };
        let mut spans2 = vec![
            fg(id_prefix, self.theme.text_faint),
            fg(
                session.id.clone(),
                if active {
                    self.theme.text
                } else {
                    self.theme.text_muted
                },
            ),
        ];
        if let Some(status_span) = status_span {
            spans2.extend(status_span);
        }
        let line2 = padded_line(spans2, width, row_style);

        let age = session.age_label(self.now_ms);
        let age_width = display_width(&age);
        let left_budget = width.saturating_sub(2 + age_width + 1);
        let profile_project = session.full_profile_project();
        let left = truncate_display(&profile_project, left_budget);
        let used = 2 + display_width(&left);
        let pad = width.saturating_sub(used + age_width);
        let line3 = padded_line(
            vec![
                fg("  ", self.theme.text_faint),
                fg(left, self.theme.text_muted),
                Span::styled(" ".repeat(pad), row_style),
                fg(age, self.theme.text_faint),
            ],
            width,
            row_style,
        );
        vec![line1, line2, line3]
    }

    fn draw_main(&self, frame: &mut Frame, area: Rect) {
        let border_color = if self.prompt_active {
            self.theme.primary
        } else {
            self.theme.border
        };
        let block = Block::default()
            .borders(Borders::ALL)
            .border_type(BorderType::Rounded)
            .border_style(Style::default().fg(border_color))
            .style(Style::default().bg(self.theme.panel).fg(self.theme.text));
        let inner = padded_inner(block.inner(area));
        frame.render_widget(block, area);
        let chunks = Layout::vertical([
            Constraint::Length(1),
            Constraint::Min(3),
            Constraint::Length(3),
        ])
        .split(inner);
        let header_rect = chunks[0];
        let list_rect = chunks[1];
        let prompt_rect = chunks[2];

        // Header line
        let indices = self.filtered_indices();
        let width = header_rect.width as usize;
        let header_style = Style::default().bg(self.theme.panel).fg(self.theme.text);
        let query = self.effective_query();
        let mut left = format!("Sessions  {}", indices.len());
        if self.filter != Filter::All || !query.is_empty() {
            left.push_str(&format!(" / {}", self.report.sessions.len()));
        }
        if self.filter != Filter::All {
            left.push_str(&format!("  ·  {}", self.filter.label()));
        }
        if !query.is_empty() {
            left.push_str(&format!("  ·  ⌕ {query}"));
        }
        let chip_text = format!(" Sort: {} ▾ ", self.sort.label());
        let chip_width = display_width(&chip_text).min(width);
        let chip_rect = Rect {
            x: header_rect.x + header_rect.width.saturating_sub(chip_width as u16),
            y: header_rect.y,
            width: chip_width as u16,
            height: 1,
        };
        self.sort_button_rect.set(chip_rect);
        let left_budget = width.saturating_sub(chip_width + 1);
        let left = truncate_display(&left, left_budget);
        let pad = width.saturating_sub(display_width(&left) + chip_width);
        let chip_style = if self.sort_menu_open {
            Style::default()
                .bg(self.theme.primary)
                .fg(self.theme.bg)
                .add_modifier(Modifier::BOLD)
        } else {
            Style::default()
                .bg(self.theme.element)
                .fg(self.theme.primary)
                .add_modifier(Modifier::BOLD)
        };
        let header_line = padded_line(
            vec![
                Span::styled(
                    left,
                    Style::default()
                        .fg(self.theme.text)
                        .add_modifier(Modifier::BOLD),
                ),
                Span::styled(" ".repeat(pad), header_style),
                Span::styled(chip_text, chip_style),
            ],
            width,
            header_style,
        );
        frame.render_widget(Paragraph::new(header_line).style(header_style), header_rect);

        // List
        if indices.is_empty() {
            let mut lines: Vec<Line<'static>> = Vec::new();
            let empty_title = if self.loading && self.report.sessions.is_empty() {
                "Loading preview from official agent interfaces…".to_string()
            } else if !query.is_empty() {
                format!("No sessions match “{}”", truncate_display(&query, 36))
            } else if self.filter != Filter::All {
                format!("No {} sessions", self.filter.label())
            } else {
                "No local sessions found".to_string()
            };
            let hint = if self.loading && self.report.sessions.is_empty() {
                "Codex app-server · OpenCode session list · Claude Agent SDK".to_string()
            } else if !query.is_empty() {
                "Press / to search again, or esc to clear.".to_string()
            } else {
                "Check adapter notes with ? · OpenCode lists the current project directory"
                    .to_string()
            };
            let list_h = list_rect.height as usize;
            let top_pad = list_h.saturating_sub(2) / 2;
            for _ in 0..top_pad {
                lines.push(plain_padded(
                    String::new(),
                    list_rect.width as usize,
                    Style::default().bg(self.theme.panel).fg(self.theme.text),
                ));
            }
            lines.push(
                Line::from(truncate_display(&empty_title, list_rect.width as usize))
                    .alignment(Alignment::Center)
                    .style(
                        Style::default()
                            .fg(if self.loading {
                                self.theme.primary
                            } else {
                                self.theme.text
                            })
                            .bg(self.theme.panel),
                    ),
            );
            lines.push(
                Line::from(truncate_display(&hint, list_rect.width as usize))
                    .alignment(Alignment::Center)
                    .style(
                        Style::default()
                            .fg(self.theme.text_faint)
                            .bg(self.theme.panel),
                    ),
            );
            frame.render_widget(
                Paragraph::new(Text::from(lines)).style(Style::default().bg(self.theme.panel)),
                list_rect,
            );
        } else {
            let lines = self.list_rows(&indices, list_rect);
            frame.render_widget(
                Paragraph::new(Text::from(lines)).style(Style::default().bg(self.theme.panel)),
                list_rect,
            );
        }

        // Prompt bar
        let prompt_border = if self.prompt_active {
            self.theme.primary
        } else if !self.query.is_empty() {
            self.theme.border_active
        } else {
            self.theme.border
        };
        self.prompt_rect.set(prompt_rect);
        let prompt_block = Block::default()
            .borders(Borders::ALL)
            .border_type(BorderType::Rounded)
            .border_style(Style::default().fg(prompt_border))
            .style(
                Style::default()
                    .bg(self.theme.panel_alt)
                    .fg(self.theme.text),
            );
        let prompt_inner = prompt_block.inner(prompt_rect);
        frame.render_widget(prompt_block, prompt_rect);
        let available = prompt_inner.width.saturating_sub(2) as usize;
        let line: Line<'static> = if self.prompt_active && self.prompt_value.is_empty() {
            let placeholder = truncate_display(
                "Search or type /connect, /sort, /sidebar",
                available.saturating_sub(3).max(4),
            );
            Line::from(vec![
                fg("❯ ", self.theme.primary),
                fg("▌ ", self.theme.primary),
                fg(placeholder, self.theme.text_faint),
            ])
        } else if self.prompt_active {
            let body_width = available.max(4);
            let ghost_raw = command_ghost(&self.prompt_value);
            let value_width = display_width(&self.prompt_value);
            let ghost_fits =
                !ghost_raw.is_empty() && value_width + 1 + display_width(&ghost_raw) <= body_width;
            let suffix = if ghost_fits { ghost_raw } else { String::new() };
            let budget = body_width.saturating_sub(display_width(&suffix));
            let (body, tail) = if value_width + 1 <= budget {
                (format!("{}▌", self.prompt_value), String::new())
            } else {
                let mut kept = String::new();
                let mut used = 0;
                for ch in self.prompt_value.chars().rev() {
                    let w = unicode_width::UnicodeWidthChar::width(ch).unwrap_or(0);
                    if used + w > budget.saturating_sub(2) {
                        break;
                    }
                    kept.insert(0, ch);
                    used += w;
                }
                let prefix = if kept.chars().count() < self.prompt_value.chars().count() {
                    "…"
                } else {
                    ""
                };
                (format!("{prefix}{kept}▌"), String::new())
            };
            let _ = tail;
            let final_suffix = if display_width(&body) + display_width(&suffix) <= body_width {
                suffix
            } else {
                String::new()
            };
            Line::from(vec![
                fg("❯ ", self.theme.primary),
                fg(body, self.theme.text),
                fg(final_suffix, self.theme.text_faint),
            ])
        } else if !self.query.is_empty() {
            Line::from(vec![
                fg("⌕ ", self.theme.primary),
                fg(
                    truncate_display(&self.query, body_width_plain(available)),
                    self.theme.text,
                ),
            ])
        } else {
            Line::from(vec![
                fg("❯ ", self.theme.text_faint),
                fg(
                    truncate_display("Search or type /connect", body_width_plain(available)),
                    self.theme.text_faint,
                ),
            ])
        };
        let prompt_area = Rect {
            x: prompt_inner.x + 1,
            y: prompt_inner.y,
            width: prompt_inner.width.saturating_sub(2),
            height: 1,
        };
        frame.render_widget(
            Paragraph::new(line).style(
                Style::default()
                    .bg(self.theme.panel_alt)
                    .fg(self.theme.text),
            ),
            prompt_area,
        );

        if self.sort_menu_open {
            self.draw_sort_dropdown(frame);
        }
    }

    fn draw_sort_dropdown(&self, frame: &mut Frame) {
        let area = frame.area();
        let button = self.sort_button_rect.get();
        let width = 22u16.min(area.width.saturating_sub(2)).max(12);
        let height = SortMode::ORDER.len() as u16 + 2;
        let mut x = button.x + button.width.saturating_sub(width);
        if x + width > area.x + area.width {
            x = area.x + area.width.saturating_sub(width);
        }
        let mut y = button.y.saturating_add(1);
        if y + height > area.y + area.height {
            y = button.y.saturating_sub(height);
        }
        let rect = Rect {
            x,
            y,
            width,
            height,
        };
        frame.render_widget(Clear, rect);
        let block = Block::default()
            .borders(Borders::ALL)
            .border_type(BorderType::Rounded)
            .border_style(Style::default().fg(self.theme.primary))
            .style(
                Style::default()
                    .bg(self.theme.panel_alt)
                    .fg(self.theme.text),
            );
        let raw_inner = block.inner(rect);
        let inner = padded_inner(raw_inner);
        frame.render_widget(block, rect);
        let mut option_rects: Vec<(SortMode, Rect)> = Vec::new();
        let mut lines: Vec<Line<'static>> = Vec::new();
        let content_width = inner.width as usize;
        for (index, mode) in SortMode::ORDER.iter().enumerate() {
            let row_y = inner.y.saturating_add(index as u16);
            if row_y >= inner.y.saturating_add(inner.height) {
                break;
            }
            option_rects.push((
                *mode,
                Rect {
                    x: raw_inner.x,
                    y: row_y,
                    width: raw_inner.width,
                    height: 1,
                },
            ));
            let selected = *mode == self.sort;
            let highlighted = index == self.sort_menu_index;
            let marker = if selected {
                "● "
            } else if highlighted {
                "▸ "
            } else {
                "  "
            };
            let line_style = if highlighted {
                Style::default().bg(self.theme.element).fg(self.theme.text)
            } else {
                Style::default()
                    .bg(self.theme.panel_alt)
                    .fg(self.theme.text)
            };
            let label_color = if selected {
                self.theme.primary
            } else if highlighted {
                self.theme.text
            } else {
                self.theme.text_muted
            };
            let label = pad_display(mode.label(), content_width.saturating_sub(2), false);
            lines.push(padded_line(
                vec![
                    fg(
                        marker,
                        if selected {
                            self.theme.primary
                        } else {
                            self.theme.text_faint
                        },
                    ),
                    fg(label, label_color),
                ],
                content_width,
                line_style,
            ));
        }
        self.sort_option_rects.borrow_mut().clear();
        self.sort_option_rects.borrow_mut().extend(option_rects);
        frame.render_widget(
            Paragraph::new(Text::from(lines)).style(Style::default().bg(self.theme.panel_alt)),
            inner,
        );
    }

    fn draw_inspector(&self, frame: &mut Frame, area: Rect) {
        let block = Block::default()
            .borders(Borders::ALL)
            .border_type(BorderType::Rounded)
            .border_style(Style::default().fg(self.theme.border))
            .style(Style::default().bg(self.theme.panel).fg(self.theme.text));
        let inner = padded_inner(block.inner(area));
        frame.render_widget(block, area);
        let width = inner.width as usize;
        let height = inner.height as usize;
        let base_style = Style::default().bg(self.theme.panel).fg(self.theme.text);
        let mut lines: Vec<Line<'static>> = Vec::new();
        let Some(session) = self.active_session() else {
            lines.push(padded_line(
                vec![fg("DETAILS", self.theme.text_muted)],
                width,
                base_style,
            ));
            lines.push(plain_padded(String::new(), width, base_style));
            lines.push(plain_padded(
                "Select a session to inspect it.".to_string(),
                width,
                base_style,
            ));
            frame.render_widget(Paragraph::new(Text::from(lines)).style(base_style), inner);
            return;
        };

        // Header
        let agent_name = session.agent.display_name();
        let left = "DETAILS";
        let pad = width.saturating_sub(display_width(left) + display_width(agent_name));
        lines.push(padded_line(
            vec![
                fg(left, self.theme.text_muted),
                Span::styled(" ".repeat(pad), base_style),
                fg(agent_name, self.theme.agent_color(session.agent)),
            ],
            width,
            base_style,
        ));
        lines.push(plain_padded(String::new(), width, base_style));

        let summary_max = if height >= 22 { 4 } else { 2 };
        for (index, part) in wrap_text(session.display_summary(), width, summary_max)
            .into_iter()
            .enumerate()
        {
            let span = Span::styled(
                part,
                Style::default()
                    .fg(if session.is_ai_summary() {
                        self.theme.ai
                    } else {
                        self.theme.text
                    })
                    .add_modifier(Modifier::BOLD),
            );
            let mut spans = vec![span];
            if index == 0 && session.is_ai_summary() {
                spans.insert(0, fg("✦ ", self.theme.ai));
            }
            // Re-wrap not needed; width already respected.
            let used: usize = spans.iter().map(|s| display_width(&s.content)).sum();
            if used > width {
                let clipped = truncate_display(
                    &spans
                        .iter()
                        .map(|s| s.content.as_ref())
                        .collect::<Vec<_>>()
                        .join(""),
                    width,
                );
                lines.push(plain_padded(clipped, width, base_style));
            } else {
                lines.push(padded_line(spans, width, base_style));
            }
        }
        lines.push(plain_padded(String::new(), width, base_style));

        // ID (full; wraps when necessary, never ellipsized unless panel is impossibly narrow)
        lines.push(plain_padded(
            "SESSION ID".to_string(),
            width,
            Style::default()
                .bg(self.theme.panel)
                .fg(self.theme.text_muted),
        ));
        if display_width(&session.id) <= width {
            lines.push(padded_line(
                vec![fg(session.id.clone(), self.theme.text)],
                width,
                base_style,
            ));
        } else {
            let id_lines = wrap_text(&session.id, width.max(1), 3);
            if id_lines.join("") == session.id {
                for part in id_lines {
                    lines.push(plain_padded(part, width, base_style));
                }
            } else {
                lines.push(plain_padded(session.id.clone(), width, base_style));
            }
        }
        lines.push(plain_padded(String::new(), width, base_style));

        let mut meta = |label: &str, value: String, color: Color| {
            let label_width = 12usize.min(width.saturating_sub(1));
            if width > label_width {
                let value_lines = wrap_text(&value, width - label_width, 2);
                for (index, part) in value_lines.into_iter().enumerate() {
                    let left = if index == 0 {
                        pad_display(label, label_width, false)
                    } else {
                        " ".repeat(label_width)
                    };
                    lines.push(padded_line(
                        vec![fg(left, self.theme.text_faint), fg(part, color)],
                        width,
                        base_style,
                    ));
                }
            } else {
                lines.push(plain_padded(format!("{label}: {value}"), width, base_style));
            }
        };
        meta("PROFILE", session.profile.clone(), self.theme.text_muted);
        meta(
            "PROJECT",
            session
                .project
                .clone()
                .unwrap_or_else(|| "(not reported)".to_string()),
            self.theme.text_muted,
        );
        meta(
            "AGE",
            format!(
                "{}  ·  updated {}",
                session.age_label(self.now_ms),
                format_timestamp(session.updated_at_ms)
            ),
            self.theme.text_muted,
        );
        meta(
            "SIZE",
            format_size(session.size_bytes),
            self.theme.text_muted,
        );
        meta(
            "ACTIVITY",
            format!(
                "{}{}",
                session.activity.label(),
                session
                    .activity_detail
                    .as_ref()
                    .map(|d| format!(" — {d}"))
                    .unwrap_or_default()
            ),
            match session.activity {
                crate::model::Activity::Running => self.theme.warning,
                crate::model::Activity::Unknown => self.theme.error,
                crate::model::Activity::Idle => self.theme.success,
            },
        );
        meta(
            "DELETION",
            session.deletion_scope.label().to_string(),
            self.theme.text_muted,
        );
        if session.archived {
            meta("ARCHIVED", "yes".to_string(), self.theme.text_muted);
        }
        if let Some(block_reason) = session.deletion_block_reason() {
            lines.push(plain_padded(String::new(), width, base_style));
            lines.push(plain_padded(
                "WILL BE SKIPPED".to_string(),
                width,
                Style::default().bg(self.theme.panel).fg(self.theme.warning),
            ));
            for part in wrap_text(&block_reason, width, 3) {
                lines.push(plain_padded(
                    part,
                    width,
                    Style::default().bg(self.theme.panel).fg(self.theme.warning),
                ));
            }
        }
        if let Some(warning) = session.deletion_warning() {
            lines.push(plain_padded(String::new(), width, base_style));
            let wrap_width = width.saturating_sub(2).max(8);
            for (index, part) in wrap_text(&warning, wrap_width, 4).into_iter().enumerate() {
                let text = if index == 0 {
                    format!("⚠ {part}")
                } else {
                    format!("  {part}")
                };
                lines.push(plain_padded(
                    text,
                    width,
                    Style::default()
                        .bg(self.theme.panel)
                        .fg(self.theme.text_muted),
                ));
            }
        }

        // AI section
        lines.push(plain_padded(String::new(), width, base_style));
        let key = session.key();
        let generation_active = self
            .generation
            .as_ref()
            .map(|g| g.current_key.as_ref() == Some(&key))
            .unwrap_or(false);
        if generation_active {
            lines.push(plain_padded(
                "◌ Generating AI synopsis…".to_string(),
                width,
                Style::default().bg(self.theme.panel).fg(self.theme.primary),
            ));
            lines.push(plain_padded(
                "esc cancels after the current request".to_string(),
                width,
                Style::default()
                    .bg(self.theme.panel)
                    .fg(self.theme.text_faint),
            ));
        } else if let Some(error) = self.ai_errors.get(&key) {
            lines.push(plain_padded(
                "! AI summary failed".to_string(),
                width,
                Style::default().bg(self.theme.panel).fg(self.theme.error),
            ));
            for part in wrap_text(error, width, 2) {
                lines.push(plain_padded(
                    part,
                    width,
                    Style::default()
                        .bg(self.theme.panel)
                        .fg(self.theme.text_muted),
                ));
            }
            lines.push(padded_line(
                vec![
                    fg("i", self.theme.primary),
                    fg(" retry AI summary", self.theme.text_muted),
                ],
                width,
                base_style,
            ));
        } else if session.is_ai_summary() {
            lines.push(plain_padded(
                format!(
                    "✦ AI synopsis · {}",
                    session.summary_model.as_deref().unwrap_or("AI")
                ),
                width,
                Style::default().bg(self.theme.panel).fg(self.theme.ai),
            ));
            lines.push(padded_line(
                vec![
                    fg("i", self.theme.primary),
                    fg(" regenerate", self.theme.text_faint),
                ],
                width,
                base_style,
            ));
        } else if let Some(connection) = self.ai_config.active() {
            lines.push(padded_line(
                vec![
                    fg("i", self.theme.primary),
                    fg(" generate AI summary", self.theme.text_muted),
                ],
                width,
                base_style,
            ));
            lines.push(plain_padded(
                format!("via {}", ai::connection_display_name(connection)),
                width,
                Style::default()
                    .bg(self.theme.panel)
                    .fg(self.theme.text_faint),
            ));
        } else {
            lines.push(padded_line(
                vec![
                    fg("i", self.theme.primary),
                    fg(" summarize with AI", self.theme.text_muted),
                ],
                width,
                base_style,
            ));
            lines.push(plain_padded(
                "Use /connect to add a model".to_string(),
                width,
                Style::default()
                    .bg(self.theme.panel)
                    .fg(self.theme.text_faint),
            ));
        }

        if lines.len() > height {
            // Keep the AI card at the bottom of the visible panel.
            let tail: Vec<Line<'static>> = lines.split_off(lines.len().saturating_sub(2));
            let head_len = height.saturating_sub(tail.len() + 1);
            lines.truncate(head_len);
            if height > tail.len() {
                lines.push(plain_padded(String::new(), width, base_style));
            }
            lines.extend(tail);
            lines.truncate(height);
        }
        frame.render_widget(Paragraph::new(Text::from(lines)).style(base_style), inner);
    }

    fn draw_modal(&self, frame: &mut Frame, modal: &Modal) {
        let area = frame.area();
        match modal {
            Modal::Help { scroll } => self.draw_help_modal(frame, area, *scroll),
            Modal::ConfirmDelete {
                targets,
                focus,
                typing,
                type_error,
            } => self.draw_confirm_modal(
                frame,
                area,
                targets,
                *focus,
                typing.as_deref(),
                type_error.as_deref(),
            ),
            Modal::AiConsent { targets, focus } => {
                self.draw_consent_modal(frame, area, targets, *focus)
            }
            Modal::Result {
                title,
                tone,
                lines,
                scroll,
            } => self.draw_result_modal(frame, area, title, *tone, lines, *scroll),
            Modal::Themes {
                search,
                index,
                original,
            } => self.draw_themes_modal(frame, area, search, *index, original),
            Modal::Connect(state) => self.draw_connect_modal(frame, area, state),
        }
    }

    fn draw_themes_modal(
        &self,
        frame: &mut Frame,
        area: Rect,
        search: &str,
        index: usize,
        original: &str,
    ) {
        let _ = original;
        let width = area.width.saturating_sub(4).min(64).max(30);
        let height = area.height.saturating_sub(2).min(22).max(8);
        let border = self.theme.primary;
        let (rect, inner, block) = cleared_block(
            area,
            width,
            height,
            border,
            Some(Line::from(strong(" Themes ", border))),
            &self.theme,
        );
        frame.render_widget(Clear, rect);
        frame.render_widget(block, rect);
        let inner_width = inner.width as usize;
        if inner.height < 3 || inner_width == 0 {
            return;
        }
        let panel_style = Style::default().bg(self.theme.panel).fg(self.theme.text);
        let search_line = if search.is_empty() {
            Line::from(vec![
                fg("⌕ ", self.theme.primary),
                fg("Search themes", self.theme.text_faint),
            ])
        } else {
            Line::from(vec![
                fg("⌕ ", self.theme.primary),
                fg(
                    format!(
                        "{}▌",
                        truncate_display(search, inner_width.saturating_sub(4))
                    ),
                    self.theme.text,
                ),
            ])
        };
        frame.render_widget(
            Paragraph::new(search_line).style(panel_style),
            Rect {
                x: inner.x,
                y: inner.y,
                width: inner.width,
                height: 1,
            },
        );
        if inner.height > 2 {
            frame.render_widget(
                Paragraph::new(Line::from(fg("─".repeat(inner_width), self.theme.border)))
                    .style(panel_style),
                Rect {
                    x: inner.x,
                    y: inner.y + 1,
                    width: inner.width,
                    height: 1,
                },
            );
        }
        let filtered = theme::filtered_themes(search);
        let rows_top = inner.y.saturating_add(2);
        let footer_y = inner.y + inner.height.saturating_sub(1);
        let visible_rows = footer_y.saturating_sub(rows_top) as usize;
        if visible_rows > 0 {
            if filtered.is_empty() {
                let msg = truncate_display(
                    &format!("No themes match \"{}\"", search.trim()),
                    inner_width,
                );
                frame.render_widget(
                    Paragraph::new(Line::from(fg(msg, self.theme.text_muted))).style(panel_style),
                    Rect {
                        x: inner.x,
                        y: rows_top,
                        width: inner.width,
                        height: 1,
                    },
                );
            } else {
                let selected = index.min(filtered.len().saturating_sub(1));
                let start = if selected >= visible_rows {
                    selected + 1 - visible_rows
                } else {
                    0
                };
                for row in 0..visible_rows {
                    let item_index = start + row;
                    let Some(name) = filtered.get(item_index).copied() else {
                        break;
                    };
                    let y = rows_top + row as u16;
                    let is_selected = item_index == selected;
                    let row_style = if is_selected {
                        Style::default().bg(self.theme.element).fg(self.theme.text)
                    } else {
                        panel_style
                    };
                    let swatch = ThemePalette::for_name(name).unwrap_or(self.theme);
                    let marker = if is_selected { "▸ " } else { "  " };
                    let label_width = inner_width.saturating_sub(4);
                    let spans = vec![
                        fg(
                            marker,
                            if is_selected {
                                self.theme.primary
                            } else {
                                self.theme.text_faint
                            },
                        ),
                        fg("■ ", swatch.primary),
                        fg(
                            pad_display(name, label_width, false),
                            if is_selected {
                                self.theme.text
                            } else {
                                self.theme.text_muted
                            },
                        ),
                        fg(if is_selected { "●" } else { " " }, self.theme.primary),
                    ];
                    frame.render_widget(
                        Paragraph::new(padded_line(spans, inner_width, row_style)).style(row_style),
                        Rect {
                            x: inner.x,
                            y,
                            width: inner.width,
                            height: 1,
                        },
                    );
                    self.modal_hotspots.borrow_mut().push((
                        ModalClick::ThemeRow(item_index),
                        Rect {
                            x: inner.x,
                            y,
                            width: inner.width,
                            height: 1,
                        },
                    ));
                }
            }
        }
        let footer = format!(
            "{} theme(s) · ↑↓ move · enter apply · esc cancel · type to search · click to apply",
            filtered.len()
        );
        frame.render_widget(
            Paragraph::new(Line::from(fg(
                truncate_display(&footer, inner_width),
                self.theme.text_faint,
            )))
            .style(panel_style),
            Rect {
                x: inner.x,
                y: footer_y,
                width: inner.width,
                height: 1,
            },
        );
    }

    fn draw_toast(&self, frame: &mut Frame, toast: &Toast) {
        let area = frame.area();
        let color = toast_color(toast.tone, &self.theme);
        let width = (display_width(&toast.text) as u16 + 6)
            .clamp(26, 68)
            .min(area.width.saturating_sub(4));
        let rect = Rect {
            x: area.x + area.width.saturating_sub(width + 2),
            y: area.y + area.height.saturating_sub(5),
            width,
            height: 3,
        };
        frame.render_widget(Clear, rect);
        let block = Block::default()
            .borders(Borders::ALL)
            .border_type(BorderType::Rounded)
            .border_style(Style::default().fg(color))
            .style(Style::default().bg(self.theme.panel_alt).fg(color));
        let inner = padded_inner(block.inner(rect));
        frame.render_widget(block, rect);
        let text = truncate_display(&toast.text, inner.width as usize);
        frame.render_widget(
            Paragraph::new(Line::from(fg(text, color)))
                .style(Style::default().bg(self.theme.panel_alt).fg(color)),
            inner,
        );
    }

    fn draw_help_modal(&self, frame: &mut Frame, area: Rect, scroll: usize) {
        let width = (area.width.saturating_sub(4)).min(88);
        let height = (area.height.saturating_sub(2)).min(32);
        let mut lines: Vec<Line<'static>> = Vec::new();
        let rows: Vec<(&str, &str, bool)> = vec![
            ("NAVIGATION", "", true),
            ("PREVIEW", "Read-only by default. No deletion happens until you confirm.", false),
            ("↑/↓ · j/k", "Move between sessions (or filters in the sidebar)", false),
            ("←", "Select/enter the sidebar; expands it if collapsed. Mouse: click Sort dropdown / sidebar", false),
            ("→", "Select the main sessions view (return from the sidebar)", false),
            ("g / G", "Jump to top / bottom", false),
            ("enter", "Toggle details (sessions) or return from the sidebar", false),
            ("1–4 · tab", "Filter All / Codex / OpenCode / Claude Code", false),
            ("s · mouse", "Sort: click the Sort dropdown, or press s to cycle newest/oldest/largest/smallest", false),
            ("/", "Search, or type a slash command", false),
            ("tab / →", "Accept the ghost autocomplete suggestion while typing a command or argument in the prompt", false),
            ("mouse", "Click session rows, the search/prompt bar, the sort dropdown, sidebar filters, and dialog buttons; scroll with the wheel", false),
            ("double-click", "Click the same session row twice quickly to toggle the details inspector (narrow screens)", false),
            ("", "", false),
            ("ACTIONS", "", true),
            ("space", "Select or deselect a session (then move down)", false),
            ("a / c", "Select all visible / clear selection", false),
            ("d", "Delete active or selected sessions via official interfaces", false),
            ("i", "AI synopsis for active or selected sessions", false),
            ("o · button", "Open active chat in OpenCode: compact context, create a fresh OpenCode session, open a new terminal in the source project directory", false),
            ("r / ?", "Refresh preview / open this help", false),
            ("q", "Quit", false),
            ("", "", false),
            ("COMMANDS", "", true),
            ("/connect", "Connect OpenRouter, OpenAI, Anthropic, Codex or Claude Code", false),
            ("/model", "Switch, remove or add model connections", false),
            ("/sort [mode]", "newest | oldest | largest | smallest (no argument cycles)", false),
            ("/sidebar", "Enter/focus sidebar; run again while in sidebar to collapse it", false),
            ("/sidebar enter", "Expand and focus the sidebar", false),
            ("/sidebar collapse", "Collapse the sidebar and return to sessions", false),
            ("/opencode", "Open active chat in OpenCode (compacts context and starts a new terminal)", false),
            ("/themes", "Search and apply a UI theme (35 built-in themes; saved for next launch)", false),
            ("/refresh", "Refresh the preview", false),
            ("/help", "Show this help", false),
            ("/quit", "Exit", false),
            ("", "", false),
            ("CLEANUP RULES", "", true),
            ("Preview default", "Every run lists first. Delete needs explicit confirmation.", false),
            ("Codex", "codex app-server thread/list (including archived) and thread/delete. Respects CODEX_HOME.", false),
            ("OpenCode", "opencode session list --format json and session delete. Running sessions come from session.active.", false),
            ("Claude Code", "Agent SDK listSessions/deleteSession. Local transcript deletion only — not cloud deletion.", false),
            ("Child sessions", "Codex and OpenCode deletion also removes child sessions.", false),
            ("Safety", "Running sessions, unknown activity, and deletion-unsupported versions are skipped; never a file fallback.", false),
            ("Verification", "After deletion, each affected adapter is re-listed and every result is reported.", false),
            ("Out of scope", "Repos, worktrees, settings, credentials and memories are never touched.", false),
            ("", "", false),
            ("ADAPTER NOTES", "", true),
        ];
        let help_left_width = 18usize;
        let help_right_width = (width as usize).saturating_sub(4 + help_left_width).max(24);
        for (left, right, header) in rows {
            if header {
                lines.push(Line::from(strong(left.to_string(), self.theme.primary)));
            } else if left.is_empty() && right.is_empty() {
                lines.push(Line::from(""));
            } else {
                let wrapped = wrap_text(right, help_right_width, 5);
                let parts: Vec<String> = if wrapped.is_empty() {
                    vec![String::new()]
                } else {
                    wrapped
                };
                for (part_index, part) in parts.into_iter().enumerate() {
                    let left_col = if part_index == 0 {
                        pad_display(left, help_left_width, false)
                    } else {
                        " ".repeat(help_left_width)
                    };
                    lines.push(Line::from(vec![
                        fg(
                            left_col,
                            if part_index == 0 {
                                self.theme.text
                            } else {
                                self.theme.text_faint
                            },
                        ),
                        fg(part, self.theme.text_muted),
                    ]));
                }
            }
        }
        for summary in &self.report.adapters {
            let mark = if summary.available {
                "ok"
            } else {
                "unavailable"
            };
            let color = if summary.available {
                self.theme.success
            } else {
                self.theme.error
            };
            lines.push(Line::from(vec![
                fg(
                    pad_display(summary.agent.display_name(), 12, false),
                    self.theme.agent_color(summary.agent),
                ),
                fg(
                    format!("{mark} · {} session(s)", summary.session_count),
                    color,
                ),
            ]));
            if let Some(message) = &summary.message {
                lines.push(
                    Line::from(format!("    {message}"))
                        .style(Style::default().fg(self.theme.text_faint)),
                );
            }
        }
        for issue in &self.report.issues {
            for (index, part) in wrap_text(
                &format!("[{}] {}", issue.agent.display_name(), issue.message),
                (width as usize).saturating_sub(6),
                3,
            )
            .into_iter()
            .enumerate()
            {
                lines.push(
                    Line::from(format!(
                        "{}{}",
                        if index == 0 { "  ⚠ " } else { "    " },
                        part
                    ))
                    .style(Style::default().fg(self.theme.warning)),
                );
            }
        }
        self.render_scroll_popup(
            frame,
            area,
            width,
            height,
            "Help & commands",
            self.theme.primary,
            lines,
            scroll,
            "↑↓ scroll · esc close",
        );
    }

    #[allow(clippy::too_many_arguments)]
    fn render_scroll_popup(
        &self,
        frame: &mut Frame,
        area: Rect,
        width: u16,
        height: u16,
        title: &str,
        border: Color,
        lines: Vec<Line<'static>>,
        scroll: usize,
        footer: &str,
    ) {
        let (rect, inner, block) = cleared_block(
            area,
            width,
            height,
            border,
            Some(Line::from(strong(format!(" {title} "), border))),
            &self.theme,
        );
        frame.render_widget(Clear, rect);
        frame.render_widget(block, rect);
        let inner_chunks =
            Layout::vertical([Constraint::Min(1), Constraint::Length(1)]).split(inner);
        let visible = inner_chunks[0].height as usize;
        let max_scroll = lines.len().saturating_sub(visible);
        let scroll = scroll.min(max_scroll);
        let visible_lines: Vec<Line<'static>> =
            lines.into_iter().skip(scroll).take(visible).collect();
        frame.render_widget(
            Paragraph::new(Text::from(visible_lines))
                .style(Style::default().bg(self.theme.panel).fg(self.theme.text)),
            inner_chunks[0],
        );
        let footer_rect = inner_chunks[1];
        frame.render_widget(
            Paragraph::new(Line::from(fg(
                truncate_display(footer, footer_rect.width as usize),
                self.theme.text_faint,
            )))
            .style(Style::default().bg(self.theme.panel)),
            footer_rect,
        );
    }

    fn draw_confirm_modal(
        &self,
        frame: &mut Frame,
        area: Rect,
        targets: &[SessionRecord],
        focus: ConfirmFocus,
        typing: Option<&str>,
        type_error: Option<&str>,
    ) {
        let width = (area.width.saturating_sub(4)).min(96);
        let inner_width = width.saturating_sub(4) as usize;
        let mut lines: Vec<Line<'static>> = Vec::new();
        let total_size: Option<u64> = if targets.iter().all(|t| t.size_bytes.is_some()) {
            Some(targets.iter().filter_map(|t| t.size_bytes).sum())
        } else {
            None
        };
        lines.push(Line::from(strong(
            format!("Delete {} selected session(s)?", targets.len()),
            self.theme.error,
        )));
        lines.push(Line::from(fg(
            "Permanent deletion through official agent interfaces only. No file fallback.",
            self.theme.text_muted,
        )));
        if targets.iter().any(|t| t.removes_child_sessions) {
            lines.push(Line::from(fg(
                "⚠ Codex and OpenCode deletion also removes the session's child sessions.",
                self.theme.warning,
            )));
        }
        if targets.iter().any(|t| t.agent == AgentKind::ClaudeCode) {
            lines.push(Line::from(fg(
                "⚠ Claude Code: local transcript deletion only — not cloud deletion.",
                self.theme.warning,
            )));
        }
        lines.push(Line::from(fg(
            "Running sessions, unknown activity, and deletion-unsupported versions are skipped.",
            self.theme.text_faint,
        )));
        if targets.len() > 1 || total_size.is_some() {
            let mut total = format!("Total: {} session(s)", targets.len());
            if let Some(size) = total_size {
                total.push_str(&format!(" · {} known size", format_size(Some(size))));
            }
            lines.push(Line::from(fg(total, self.theme.text_faint)));
        }
        lines.push(Line::from(""));
        let shown = targets.len().min(4);
        for target in &targets[..shown] {
            let summary_budget = inner_width
                .saturating_sub(display_width(&target.id) + 10)
                .max(8);
            lines.push(Line::from(vec![
                fg(
                    format!("{} ", target.agent.tag()),
                    self.theme.agent_color(target.agent),
                ),
                fg(target.id.clone(), self.theme.text),
                fg("  ", self.theme.text_faint),
                fg(
                    truncate_display(target.display_summary(), summary_budget),
                    self.theme.text_muted,
                ),
            ]));
            if let Some(reason) = target.deletion_block_reason() {
                lines.push(Line::from(fg(
                    format!(
                        "    will be skipped: {}",
                        truncate_display(&reason, inner_width.saturating_sub(20))
                    ),
                    self.theme.warning,
                )));
            }
        }
        if targets.len() > shown {
            lines.push(Line::from(fg(
                format!("  + {} more session(s)", targets.len() - shown),
                self.theme.text_faint,
            )));
        }
        lines.push(Line::from(""));
        let needs_typing = App::needs_typed_confirmation(targets);
        if let Some(typed) = typing {
            lines.push(Line::from(vec![
                fg("Type DELETE to confirm: ", self.theme.warning),
                Span::styled(
                    format!(" {typed}▌ "),
                    Style::default().bg(self.theme.element).fg(self.theme.text),
                ),
                fg(
                    type_error.map(|e| format!("  {e}")).unwrap_or_default(),
                    self.theme.error,
                ),
            ]));
        } else {
            let cancel_style = if focus == ConfirmFocus::Cancel {
                Style::default().bg(self.theme.element).fg(self.theme.text)
            } else {
                Style::default().fg(self.theme.text_muted)
            };
            let confirm_style = if focus == ConfirmFocus::Confirm {
                Style::default().bg(self.theme.error).fg(self.theme.bg)
            } else {
                Style::default().fg(self.theme.error)
            };
            let needs = if needs_typing {
                " (then type DELETE)"
            } else {
                ""
            };
            lines.push(
                Line::from(vec![
                    Span::styled(" Cancel ", cancel_style),
                    fg("   ", self.theme.text_faint),
                    Span::styled(
                        format!(" Delete {}{} ", targets.len(), needs),
                        confirm_style,
                    ),
                ])
                .alignment(Alignment::Right),
            );
        }
        let content_height = lines.len() as u16;
        let height = (content_height + 4)
            .min(area.height.saturating_sub(2))
            .max(10);
        if typing.is_none() {
            let needs = if needs_typing {
                " (then type DELETE)"
            } else {
                ""
            };
            let confirm_label = format!(" Delete {}{} ", targets.len(), needs);
            let labels: [(ModalClick, &str); 2] = [
                (ModalClick::ConfirmCancel, " Cancel "),
                (ModalClick::ConfirmConfirm, confirm_label.as_str()),
            ];
            let line_index = lines.len().saturating_sub(1);
            let hotspots = button_row_hotspots(
                area,
                width,
                height,
                self.theme.error,
                line_index,
                &labels,
                3,
                &self.theme,
            );
            self.modal_hotspots.borrow_mut().extend(hotspots);
        }
        let footer = if typing.is_some() {
            "type DELETE · enter confirm · esc back"
        } else if needs_typing {
            "tab/←→ move · enter/y continue to typed confirmation · esc cancel"
        } else {
            "tab/←→ move · enter confirm · y delete · esc cancel"
        };
        self.render_scroll_popup(
            frame,
            area,
            width,
            height,
            "Confirm deletion",
            self.theme.error,
            lines,
            0,
            footer,
        );
    }

    fn draw_consent_modal(
        &self,
        frame: &mut Frame,
        area: Rect,
        target_keys: &[SessionKey],
        focus: ConfirmFocus,
    ) {
        let Some(connection) = self.ai_config.active() else {
            return;
        };
        let width = (area.width.saturating_sub(4)).min(80);
        let inner_width = width.saturating_sub(4) as usize;
        let meta = connection.provider.meta();
        let model = connection
            .model_label
            .as_deref()
            .filter(|s| !s.is_empty())
            .unwrap_or(if connection.model.is_empty() {
                "CLI default"
            } else {
                &connection.model
            });
        let mut lines: Vec<Line<'static>> = Vec::new();
        lines.push(Line::from(strong(
            "Send metadata excerpts for an AI synopsis?",
            self.theme.primary,
        )));
        for part in wrap_text(
            &format!(
                "Generate an AI synopsis for {} session(s) using {} · {model}?",
                target_keys.len(),
                meta.short_name
            ),
            inner_width,
            2,
        ) {
            lines.push(Line::from(fg(part, self.theme.text)));
        }
        lines.push(Line::from(""));
        let bullets = [
            "Sends: session title/summary, first-prompt preview, profile, project and age.",
            "Does not read or send raw transcripts, tool output, system prompts, repos, settings or credentials.",
            &format!("Recipient: {} (model: {model}).", ai::endpoint_label(&connection)),
            "The synopsis is cached locally and shown as an AI summary in this preview.",
        ];
        for bullet in bullets {
            for (index, part) in wrap_text(&format!("• {bullet}"), inner_width, 3)
                .into_iter()
                .enumerate()
            {
                lines.push(Line::from(fg(
                    if index == 0 {
                        part
                    } else {
                        format!("  {part}")
                    },
                    self.theme.text_muted,
                )));
            }
        }
        lines.push(Line::from(""));
        let cancel_style = if focus == ConfirmFocus::Cancel {
            Style::default().bg(self.theme.element).fg(self.theme.text)
        } else {
            Style::default().fg(self.theme.text_muted)
        };
        let confirm_style = if focus == ConfirmFocus::Confirm {
            Style::default().bg(self.theme.primary).fg(self.theme.bg)
        } else {
            Style::default().fg(self.theme.primary)
        };
        lines.push(
            Line::from(vec![
                Span::styled(" Cancel ", cancel_style),
                fg("   ", self.theme.text_faint),
                Span::styled(" Generate summary ", confirm_style),
            ])
            .alignment(Alignment::Right),
        );
        let height = ((lines.len() as u16) + 4)
            .min(area.height.saturating_sub(2))
            .max(12);
        let labels: [(ModalClick, &str); 2] = [
            (ModalClick::ConsentCancel, " Cancel "),
            (ModalClick::ConsentConfirm, " Generate summary "),
        ];
        let line_index = lines.len().saturating_sub(1);
        let hotspots = button_row_hotspots(
            area,
            width,
            height,
            self.theme.primary,
            line_index,
            &labels,
            3,
            &self.theme,
        );
        self.modal_hotspots.borrow_mut().extend(hotspots);
        self.render_scroll_popup(
            frame,
            area,
            width,
            height,
            "AI synopsis consent",
            self.theme.primary,
            lines,
            0,
            "tab/←→ move · enter select · y generate · esc cancel",
        );
    }

    fn draw_result_modal(
        &self,
        frame: &mut Frame,
        area: Rect,
        title: &str,
        tone: ToastTone,
        lines: &[ResultLine],
        scroll: usize,
    ) {
        let width = (area.width.saturating_sub(4)).min(100);
        let wrap_width = (width.saturating_sub(4) as usize).max(24);
        let mut rendered: Vec<Line<'static>> = Vec::new();
        for line in lines {
            if line.text.is_empty() {
                rendered.push(Line::from(""));
                continue;
            }
            let color = match line.tone {
                ToastTone::Info => self.theme.text_muted,
                ToastTone::Success => self.theme.success,
                ToastTone::Warning => self.theme.warning,
                ToastTone::Error => self.theme.error,
            };
            for part in wrap_text(&line.text, wrap_width, 8) {
                rendered.push(Line::from(fg(part, color)));
            }
        }
        let height = ((rendered.len() as u16) + 4)
            .min(area.height.saturating_sub(2))
            .max(10);
        // Clamp scroll in the same units the renderer uses.
        let inner_visible = height.saturating_sub(3) as usize;
        let max_scroll = rendered.len().saturating_sub(inner_visible);
        self.render_scroll_popup(
            frame,
            area,
            width,
            height,
            title,
            toast_color(tone, &self.theme),
            rendered,
            scroll.min(max_scroll),
            "↑↓ scroll · enter/esc close",
        );
    }

    fn draw_connect_modal(&self, frame: &mut Frame, area: Rect, state: &ConnectState) {
        match &state.stage {
            ConnectStage::Home { index } => self.draw_connect_home(frame, area, *index),
            ConnectStage::ApiKey {
                provider,
                mode,
                value,
                index,
                env_available,
                busy,
                error,
            } => self.draw_connect_apikey(
                frame,
                area,
                *provider,
                *mode,
                value,
                *index,
                *env_available,
                *busy,
                error.as_deref(),
            ),
            ConnectStage::Models {
                provider,
                auth,
                models,
                index,
                search,
                error,
            } => self.draw_connect_models(
                frame,
                area,
                *provider,
                auth,
                models,
                *index,
                search,
                error.as_deref(),
            ),
            ConnectStage::Custom {
                provider,
                back,
                value,
                error,
                ..
            } => {
                let _ = back;
                self.draw_connect_custom(frame, area, *provider, value, error.as_deref())
            }
            ConnectStage::CliLoading { provider } => {
                self.draw_connect_cli_loading(frame, area, *provider)
            }
            ConnectStage::CliError { provider, detail } => {
                self.draw_connect_cli_error(frame, area, *provider, detail)
            }
        }
    }

    fn draw_connect_home(&self, frame: &mut Frame, area: Rect, index: usize) {
        let width = (area.width.saturating_sub(4)).min(80);
        let inner_width = width.saturating_sub(4) as usize;
        let items = home_items(&self.ai_config);
        let index = index.min(items.len().saturating_sub(1));
        let base_style = Style::default().bg(self.theme.panel).fg(self.theme.text);
        let mut lines: Vec<Line<'static>> = Vec::new();
        let mut home_rows: Vec<(usize, usize)> = Vec::new();
        let connections: Vec<&ai::AiConnection> = self.ai_config.connections.iter().collect();
        if !connections.is_empty() {
            lines.push(plain_padded(
                "CONNECTED".to_string(),
                inner_width,
                Style::default()
                    .bg(self.theme.panel)
                    .fg(self.theme.text_muted),
            ));
            for connection in &connections {
                let item_index = items
                    .iter()
                    .position(
                        |item| matches!(item, HomeItem::Connection(c) if c.id == connection.id),
                    )
                    .unwrap_or(0);
                let selected = item_index == index;
                let line_style = if selected {
                    Style::default().bg(self.theme.element).fg(self.theme.text)
                } else {
                    base_style
                };
                let meta = connection.provider.meta();
                let active = self
                    .ai_config
                    .active()
                    .map(|c| c.id == connection.id)
                    .unwrap_or(false);
                let badge = if active { "  active" } else { "" };
                let model = connection
                    .model_label
                    .as_deref()
                    .filter(|s| !s.is_empty())
                    .unwrap_or(if connection.model.is_empty() {
                        "CLI default"
                    } else {
                        &connection.model
                    });
                let label_width = inner_width.saturating_sub(2 + 12 + badge.len());
                home_rows.push((lines.len(), item_index));
                lines.push(padded_line(
                    vec![
                        fg(
                            if selected { "▸ " } else { "  " },
                            if selected {
                                self.theme.primary
                            } else {
                                self.theme.text_faint
                            },
                        ),
                        fg(
                            pad_display(meta.short_name, 12, false),
                            ai_provider_color(connection.provider, &self.theme),
                        ),
                        fg(
                            pad_display(model, label_width, false),
                            if selected {
                                self.theme.text
                            } else {
                                self.theme.text_muted
                            },
                        ),
                        fg(badge, self.theme.primary),
                    ],
                    inner_width,
                    line_style,
                ));
            }
            lines.push(plain_padded(String::new(), inner_width, base_style));
        }
        lines.push(plain_padded(
            if connections.is_empty() {
                "CONNECT A PROVIDER".to_string()
            } else {
                "ADD A CONNECTION".to_string()
            },
            inner_width,
            Style::default()
                .bg(self.theme.panel)
                .fg(self.theme.text_muted),
        ));
        for provider in ai::AiProviderId::ALL {
            let item_index = items
                .iter()
                .position(|item| matches!(item, HomeItem::Provider(p) if *p == provider))
                .unwrap_or(0);
            let selected = item_index == index;
            let line_style = if selected {
                Style::default().bg(self.theme.element).fg(self.theme.text)
            } else {
                base_style
            };
            let meta = provider.meta();
            let kind = if meta.kind == ai::ProviderKind::Api {
                "API key"
            } else {
                "CLI login"
            };
            let name_width = inner_width.saturating_sub(2 + display_width(kind) + 1);
            home_rows.push((lines.len(), item_index));
            lines.push(padded_line(
                vec![
                    fg(
                        if selected { "▸ " } else { "  " },
                        if selected {
                            self.theme.primary
                        } else {
                            self.theme.text_faint
                        },
                    ),
                    fg(
                        pad_display(meta.name, name_width, false),
                        if selected {
                            self.theme.text
                        } else {
                            self.theme.text_muted
                        },
                    ),
                    fg(format!(" {kind}"), self.theme.text_faint),
                ],
                inner_width,
                line_style,
            ));
        }
        let description = match items.get(index) {
            Some(HomeItem::Connection(connection)) => {
                if self
                    .ai_config
                    .active()
                    .map(|c| c.id == connection.id)
                    .unwrap_or(false)
                {
                    "Active connection · enter keeps it · x removes it".to_string()
                } else {
                    "Enter switches to this connection · x removes it".to_string()
                }
            }
            Some(HomeItem::Provider(provider)) => provider.meta().description.to_string(),
            None => String::new(),
        };
        lines.push(plain_padded(String::new(), inner_width, base_style));
        lines.push(plain_padded(
            description,
            inner_width,
            Style::default()
                .bg(self.theme.panel)
                .fg(self.theme.text_muted),
        ));
        let height = ((lines.len() as u16) + 4)
            .min(area.height.saturating_sub(2))
            .max(10);
        let (_, inner, _) =
            cleared_block(area, width, height, self.theme.primary, None, &self.theme);
        for (line_index, item_index) in home_rows {
            if (line_index as u16) + 1 < inner.height {
                self.modal_hotspots.borrow_mut().push((
                    ModalClick::ConnectHomeRow(item_index),
                    Rect {
                        x: inner.x,
                        y: inner.y + line_index as u16,
                        width: inner.width,
                        height: 1,
                    },
                ));
            }
        }
        self.render_scroll_popup(
            frame,
            area,
            width,
            height,
            "Connect a model ",
            self.theme.primary,
            lines,
            0,
            "↑↓ move · enter use · x remove · esc close",
        );
    }

    #[allow(clippy::too_many_arguments)]
    fn draw_connect_apikey(
        &self,
        frame: &mut Frame,
        area: Rect,
        provider: ai::AiProviderId,
        mode: KeyMode,
        value: &str,
        index: usize,
        _env_available: bool,
        busy: bool,
        error: Option<&str>,
    ) {
        let meta = provider.meta();
        let width = (area.width.saturating_sub(4)).min(70);
        let inner_width = width.saturating_sub(4) as usize;
        let base_style = Style::default().bg(self.theme.panel).fg(self.theme.text);
        let mut lines: Vec<Line<'static>> = Vec::new();
        let mut choice_rows: Vec<(usize, usize)> = Vec::new();
        let description = if mode == KeyMode::Choose {
            format!(
                "Use {} from your environment, or enter a different API key.",
                meta.env_var.unwrap_or("the environment variable")
            )
        } else {
            format!(
                "Paste your {} key with Cmd+V / Ctrl+V, then press Enter or click Continue. It is stored locally in a 0600 file and never written to logs.",
                meta.name
            )
        };
        for part in wrap_text(&description, inner_width, 3) {
            lines.push(Line::from(fg(part, self.theme.text_muted)));
        }
        lines.push(Line::from(""));
        match mode {
            KeyMode::Choose => {
                let options = [
                    format!("Use ${} (detected)", meta.env_var.unwrap_or("API_KEY")),
                    "Enter a different API key".to_string(),
                ];
                for (i, title) in options.iter().enumerate() {
                    let selected = index == i;
                    let line_style = if selected {
                        Style::default().bg(self.theme.element).fg(self.theme.text)
                    } else {
                        base_style
                    };
                    choice_rows.push((lines.len(), i));
                    lines.push(padded_line(
                        vec![
                            fg(
                                if selected { "▸ " } else { "  " },
                                if selected {
                                    self.theme.primary
                                } else {
                                    self.theme.text_faint
                                },
                            ),
                            fg(
                                truncate_display(title, inner_width.saturating_sub(2)),
                                if selected {
                                    self.theme.text
                                } else {
                                    self.theme.text_muted
                                },
                            ),
                        ],
                        inner_width,
                        line_style,
                    ));
                }
            }
            KeyMode::Input => {
                // Keep the field clean: just the cursor while empty, masked bullets once a key is
                // typed or pasted. No inline "Paste sk-…" placeholder.
                let masked: String = "•".repeat(value.chars().count().min(72));
                let field = if value.is_empty() {
                    "▌".to_string()
                } else {
                    format!("{masked}▌")
                };
                lines.push(padded_line(
                    vec![fg(format!("  {field}"), self.theme.text)],
                    inner_width,
                    Style::default().bg(self.theme.element).fg(self.theme.text),
                ));
                lines.push(Line::from(""));
            }
        }
        if busy {
            lines.push(Line::from(fg(
                "  ◌ Validating key and loading models…",
                self.theme.primary,
            )));
        }
        if let Some(error) = error {
            for part in wrap_text(error, inner_width, 3) {
                lines.push(Line::from(fg(part, self.theme.error)));
            }
        }
        let mut button_line_index: Option<usize> = None;
        if mode == KeyMode::Input && !busy {
            button_line_index = Some(lines.len());
            lines.push(
                Line::from(vec![
                    Span::styled(
                        " Back ",
                        Style::default().bg(self.theme.element).fg(self.theme.text),
                    ),
                    fg("   ", self.theme.text_faint),
                    Span::styled(
                        " Continue ",
                        Style::default()
                            .bg(self.theme.primary)
                            .fg(self.theme.bg)
                            .add_modifier(Modifier::BOLD),
                    ),
                ])
                .alignment(Alignment::Right),
            );
        }
        lines.push(Line::from(""));
        lines.push(Line::from(fg(
            if mode == KeyMode::Choose {
                "Key names are never shown in logs. Environment variables are read at request time."
            } else {
                "Raw paste is accepted; the key stays masked, is never logged, and is not stored in config.json."
            },
            self.theme.text_faint,
        )));
        let height = ((lines.len() as u16) + 4)
            .min(area.height.saturating_sub(2))
            .max(10);
        let (_, inner, _) =
            cleared_block(area, width, height, self.theme.primary, None, &self.theme);
        for (line_index, choice) in choice_rows {
            if (line_index as u16) + 1 < inner.height {
                self.modal_hotspots.borrow_mut().push((
                    ModalClick::ConnectChoice(choice),
                    Rect {
                        x: inner.x,
                        y: inner.y + line_index as u16,
                        width: inner.width,
                        height: 1,
                    },
                ));
            }
        }
        if let Some(line_index) = button_line_index {
            let labels: [(ModalClick, &str); 2] = [
                (ModalClick::ConnectBack, " Back "),
                (ModalClick::ConnectContinue, " Continue "),
            ];
            let hotspots = button_row_hotspots(
                area,
                width,
                height,
                self.theme.primary,
                line_index,
                &labels,
                3,
                &self.theme,
            );
            self.modal_hotspots.borrow_mut().extend(hotspots);
        }
        let footer = if mode == KeyMode::Choose {
            "↑↓ move · enter select · esc back"
        } else {
            "enter / click Continue · ctrl+u clear · esc back"
        };
        self.render_scroll_popup(
            frame,
            area,
            width,
            height,
            &format!("Connect {} ", meta.name),
            self.theme.primary,
            lines,
            0,
            footer,
        );
    }

    #[allow(clippy::too_many_arguments)]
    fn draw_connect_models(
        &self,
        frame: &mut Frame,
        area: Rect,
        provider: ai::AiProviderId,
        auth: &PendingAuth,
        models: &[ModelOption],
        index: usize,
        search: &str,
        error: Option<&str>,
    ) {
        let meta = provider.meta();
        let width = (area.width.saturating_sub(4)).min(96);
        let inner_width = width.saturating_sub(4) as usize;
        let base_style = Style::default().bg(self.theme.panel).fg(self.theme.text);
        let filtered = filtered_model_indices(models, search);
        let index = index.min(filtered.len().saturating_sub(1));
        let auth_line = match auth.auth_mode {
            AuthMode::Env => format!(
                "env · ${}",
                auth.env_var
                    .as_deref()
                    .or(meta.env_var)
                    .unwrap_or("API_KEY")
            ),
            AuthMode::Stored => {
                if provider.is_api() {
                    "stored key".to_string()
                } else {
                    "CLI login".to_string()
                }
            }
        };
        let mut lines: Vec<Line<'static>> = Vec::new();
        let mut model_rows: Vec<(usize, usize)> = Vec::new();
        let search_line = if search.is_empty() {
            Line::from(vec![
                fg("⌕ ", self.theme.primary),
                fg("Search models…", self.theme.text_faint),
                fg("▌", self.theme.primary),
            ])
        } else {
            Line::from(vec![
                fg("⌕ ", self.theme.primary),
                fg(search.to_string(), self.theme.text),
                fg("▌", self.theme.primary),
            ])
        };
        lines.push(search_line);
        if let Some(error) = error {
            lines.push(Line::from(fg(
                truncate_display(error, inner_width),
                self.theme.error,
            )));
        }
        let max_rows = (area.height as usize).saturating_sub(12).clamp(4, 16);
        if filtered.is_empty() {
            lines.push(Line::from(fg(
                format!("No models match “{search}”"),
                self.theme.text_muted,
            )));
        } else {
            let max_start = filtered.len().saturating_sub(max_rows);
            let start = index.saturating_sub(max_rows / 2).min(max_start);
            for (row, model_index) in filtered.iter().enumerate().skip(start).take(max_rows) {
                let option = &models[*model_index];
                let selected = row == index;
                let line_style = if selected {
                    Style::default().bg(self.theme.element).fg(self.theme.text)
                } else {
                    base_style
                };
                let description = option.description.clone().unwrap_or_default();
                let desc_width = inner_width.min(54) / 2;
                let label_width = inner_width
                    .saturating_sub(2 + desc_width + usize::from(!description.is_empty()));
                let label = truncate_display(&option.label, label_width.max(8));
                let label_color = if option.id == "__custom__" {
                    self.theme.primary
                } else if selected {
                    self.theme.text
                } else {
                    self.theme.text_muted
                };
                let mut spans = vec![
                    fg(
                        if selected { "▸ " } else { "  " },
                        if selected {
                            self.theme.primary
                        } else {
                            self.theme.text_faint
                        },
                    ),
                    fg(pad_display(&label, label_width.max(8), false), label_color),
                ];
                if !description.is_empty() && inner_width > 20 {
                    spans.push(fg(
                        format!(" {}", truncate_display(&description, desc_width)),
                        self.theme.text_faint,
                    ));
                }
                model_rows.push((lines.len(), row));
                lines.push(padded_line(spans, inner_width, line_style));
            }
        }
        let height = ((lines.len() as u16) + 4)
            .min(area.height.saturating_sub(2))
            .max(8);
        let (_, inner, _) = cleared_block(
            area,
            width,
            height,
            ai_provider_color(provider, &self.theme),
            None,
            &self.theme,
        );
        for (line_index, filtered_index) in model_rows {
            if (line_index as u16) + 1 < inner.height {
                self.modal_hotspots.borrow_mut().push((
                    ModalClick::ConnectModelRow(filtered_index),
                    Rect {
                        x: inner.x,
                        y: inner.y + line_index as u16,
                        width: inner.width,
                        height: 1,
                    },
                ));
            }
        }
        let footer = if filtered.is_empty() {
            "backspace edit search · esc back".to_string()
        } else {
            format!(
                "↑↓ choose ({}/{}) · type to filter · enter use · esc back",
                index + 1,
                filtered.len()
            )
        };
        self.render_scroll_popup(
            frame,
            area,
            width,
            height,
            &format!("Choose a model — {} · {auth_line} ", meta.short_name),
            ai_provider_color(provider, &self.theme),
            lines,
            0,
            &footer,
        );
    }

    fn draw_connect_custom(
        &self,
        frame: &mut Frame,
        area: Rect,
        provider: ai::AiProviderId,
        value: &str,
        error: Option<&str>,
    ) {
        let meta = provider.meta();
        let width = (area.width.saturating_sub(4)).min(70);
        let inner_width = width.saturating_sub(4) as usize;
        let mut lines: Vec<Line<'static>> = Vec::new();
        for part in wrap_text(
            &format!(
                "Enter the {} model alias or ID to use for summaries.",
                meta.short_name
            ),
            inner_width,
            2,
        ) {
            lines.push(Line::from(fg(part, self.theme.text_muted)));
        }
        lines.push(Line::from(""));
        let shown = if value.is_empty() {
            truncate_display("model-alias-or-id▌", inner_width.saturating_sub(4))
        } else {
            format!(
                "{}▌",
                truncate_display(value, inner_width.saturating_sub(6))
            )
        };
        lines.push(padded_line(
            vec![fg(format!("  {shown}"), self.theme.text)],
            inner_width,
            Style::default().bg(self.theme.element).fg(self.theme.text),
        ));
        if let Some(error) = error {
            lines.push(Line::from(fg(
                truncate_display(error, inner_width),
                self.theme.error,
            )));
        }
        lines.push(Line::from(""));
        let button_line_index = lines.len();
        lines.push(
            Line::from(vec![
                Span::styled(
                    " Back ",
                    Style::default().bg(self.theme.element).fg(self.theme.text),
                ),
                fg("   ", self.theme.text_faint),
                Span::styled(
                    " Use model ",
                    Style::default()
                        .bg(self.theme.primary)
                        .fg(self.theme.bg)
                        .add_modifier(Modifier::BOLD),
                ),
            ])
            .alignment(Alignment::Right),
        );
        lines.push(Line::from(""));
        lines.push(Line::from(fg(
            if provider == ai::AiProviderId::ClaudeCode {
                "Examples: sonnet, opus, haiku, or a full model name."
            } else {
                "The model ID is passed directly to the provider."
            },
            self.theme.text_faint,
        )));
        let height = ((lines.len() as u16) + 4)
            .min(area.height.saturating_sub(2))
            .max(9);
        let labels: [(ModalClick, &str); 2] = [
            (ModalClick::ConnectBack, " Back "),
            (ModalClick::ConnectContinue, " Use model "),
        ];
        let hotspots = button_row_hotspots(
            area,
            width,
            height,
            ai_provider_color(provider, &self.theme),
            button_line_index,
            &labels,
            3,
            &self.theme,
        );
        self.modal_hotspots.borrow_mut().extend(hotspots);
        self.render_scroll_popup(
            frame,
            area,
            width,
            height,
            "Custom model ",
            ai_provider_color(provider, &self.theme),
            lines,
            0,
            "enter / click Use model · esc back",
        );
    }

    fn draw_connect_cli_loading(&self, frame: &mut Frame, area: Rect, provider: ai::AiProviderId) {
        let meta = provider.meta();
        let width = (area.width.saturating_sub(4)).min(70);
        let lines = vec![
            Line::from(fg(
                format!("◌ Checking {} CLI…", meta.short_name),
                self.theme.primary,
            )),
            Line::from(fg(
                "Verifying your existing local login through the official CLI.",
                self.theme.text_faint,
            )),
        ];
        self.render_scroll_popup(
            frame,
            area,
            width,
            8,
            &format!("Connect {} ", meta.name),
            self.theme.primary,
            lines,
            0,
            "Please wait… · esc close",
        );
    }

    fn draw_connect_cli_error(
        &self,
        frame: &mut Frame,
        area: Rect,
        provider: ai::AiProviderId,
        detail: &str,
    ) {
        let meta = provider.meta();
        let width = (area.width.saturating_sub(4)).min(74);
        let inner_width = width.saturating_sub(4) as usize;
        let mut lines: Vec<Line<'static>> = Vec::new();
        for part in wrap_text(&format!("✕ {detail}"), inner_width, 3) {
            lines.push(Line::from(fg(part, self.theme.error)));
        }
        lines.push(Line::from(""));
        let instructions = if provider == ai::AiProviderId::Codex {
            vec![
                "Make sure Codex is installed and signed in through its CLI.",
                "Run `codex login` (or `codex login --device-auth`) in a terminal, then press enter to retry.",
                "You can also connect an OpenAI or OpenRouter API key instead.",
            ]
        } else {
            vec![
                "Claude Code must start and be signed in to use this option.",
                "Run `claude auth login` (or open `claude` and use /login), then press enter to retry.",
                "You can also connect an Anthropic or OpenRouter API key instead.",
            ]
        };
        for paragraph in instructions {
            for part in wrap_text(paragraph, inner_width, 2) {
                lines.push(Line::from(fg(part, self.theme.text_muted)));
            }
        }
        lines.push(Line::from(""));
        let button_line_index = lines.len();
        lines.push(
            Line::from(vec![
                Span::styled(
                    " Back ",
                    Style::default().bg(self.theme.element).fg(self.theme.text),
                ),
                fg("   ", self.theme.text_faint),
                Span::styled(
                    " Retry ",
                    Style::default()
                        .bg(self.theme.primary)
                        .fg(self.theme.bg)
                        .add_modifier(Modifier::BOLD),
                ),
            ])
            .alignment(Alignment::Right),
        );
        let height = ((lines.len() as u16) + 4)
            .min(area.height.saturating_sub(2))
            .max(10);
        let labels: [(ModalClick, &str); 2] = [
            (ModalClick::ConnectBack, " Back "),
            (ModalClick::ConnectContinue, " Retry "),
        ];
        let hotspots = button_row_hotspots(
            area,
            width,
            height,
            self.theme.error,
            button_line_index,
            &labels,
            3,
            &self.theme,
        );
        self.modal_hotspots.borrow_mut().extend(hotspots);
        self.render_scroll_popup(
            frame,
            area,
            width,
            height,
            &format!("Connect {} ", meta.name),
            self.theme.error,
            lines,
            0,
            "enter / click Retry · esc back",
        );
    }
}

fn body_width_plain(available: usize) -> usize {
    available.saturating_sub(2).max(4)
}
