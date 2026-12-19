use ratatui::style::Color;

pub const BG: Color = Color::Rgb(11, 11, 13);
pub const PANEL: Color = Color::Rgb(17, 17, 20);
pub const PANEL_ALT: Color = Color::Rgb(21, 21, 25);
pub const ELEMENT: Color = Color::Rgb(31, 31, 37);
pub const ELEMENT_SOFT: Color = Color::Rgb(24, 24, 29);
pub const BORDER: Color = Color::Rgb(42, 42, 50);
pub const BORDER_ACTIVE: Color = Color::Rgb(85, 85, 95);
pub const TEXT: Color = Color::Rgb(236, 236, 239);
pub const TEXT_MUTED: Color = Color::Rgb(140, 140, 151);
pub const TEXT_FAINT: Color = Color::Rgb(96, 96, 108);
pub const PRIMARY: Color = Color::Rgb(250, 178, 131);
pub const SUCCESS: Color = Color::Rgb(139, 212, 156);
pub const ERROR: Color = Color::Rgb(255, 107, 122);
pub const WARNING: Color = Color::Rgb(242, 196, 109);
pub const CODEX: Color = Color::Rgb(138, 180, 248);
pub const CLAUDE: Color = Color::Rgb(240, 152, 122);
pub const OPENCODE: Color = Color::Rgb(232, 193, 112);
pub const AI: Color = Color::Rgb(198, 178, 255);

pub const fn agent_color(agent: crate::model::AgentKind) -> Color {
    match agent {
        crate::model::AgentKind::Codex => CODEX,
        crate::model::AgentKind::OpenCode => OPENCODE,
        crate::model::AgentKind::ClaudeCode => CLAUDE,
    }
}
