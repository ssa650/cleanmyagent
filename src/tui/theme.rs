use crate::context::app_state_dir;
use crate::model::AgentKind;
use ratatui::style::Color;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

pub const DEFAULT_THEME_NAME: &str = "opencode";

/// All themes exposed by `/themes`, in display order.
pub const THEME_NAMES: [&str; 35] = [
    "aura",
    "ayu",
    "carbonfox",
    "catppuccin",
    "catppuccin-frappe",
    "catppuccin-macchiato",
    "cobalt2",
    "cursor",
    "dracula",
    "everforest",
    "flexoki",
    "github",
    "gruvbox",
    "kanagawa",
    "lucent-orng",
    "material",
    "matrix",
    "mercury",
    "monokai",
    "nightowl",
    "nord",
    "one-dark",
    "opencode",
    "opencode-classic",
    "orng",
    "osaka-jade",
    "palenight",
    "rosepine",
    "solarized",
    "synthwave84",
    "system",
    "tokyonight",
    "vercel",
    "vesper",
    "zenburn",
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ThemePalette {
    pub bg: Color,
    pub panel: Color,
    pub panel_alt: Color,
    pub element: Color,
    pub element_soft: Color,
    pub border: Color,
    pub border_active: Color,
    pub text: Color,
    pub text_muted: Color,
    pub text_faint: Color,
    pub primary: Color,
    pub success: Color,
    pub error: Color,
    pub warning: Color,
    pub codex: Color,
    pub claude: Color,
    pub opencode: Color,
    pub ai: Color,
}

const fn rgb(hex: u32) -> Color {
    Color::Rgb(
        ((hex >> 16) & 0xff) as u8,
        ((hex >> 8) & 0xff) as u8,
        (hex & 0xff) as u8,
    )
}

#[allow(clippy::too_many_arguments)]
const fn make(
    bg: u32,
    panel: u32,
    panel_alt: u32,
    element: u32,
    element_soft: u32,
    border: u32,
    border_active: u32,
    text: u32,
    text_muted: u32,
    text_faint: u32,
    primary: u32,
    success: u32,
    error: u32,
    warning: u32,
    codex: u32,
    claude: u32,
    opencode: u32,
    ai: u32,
) -> ThemePalette {
    ThemePalette {
        bg: rgb(bg),
        panel: rgb(panel),
        panel_alt: rgb(panel_alt),
        element: rgb(element),
        element_soft: rgb(element_soft),
        border: rgb(border),
        border_active: rgb(border_active),
        text: rgb(text),
        text_muted: rgb(text_muted),
        text_faint: rgb(text_faint),
        primary: rgb(primary),
        success: rgb(success),
        error: rgb(error),
        warning: rgb(warning),
        codex: rgb(codex),
        claude: rgb(claude),
        opencode: rgb(opencode),
        ai: rgb(ai),
    }
}

impl ThemePalette {
    pub const fn opencode() -> Self {
        make(
            0x0b0b0d, 0x111114, 0x151519, 0x1f1f25, 0x18181d, 0x2a2a32, 0x55555f, 0xececef,
            0x8c8c97, 0x60606c, 0xfab283, 0x8bd49c, 0xff6b7a, 0xf2c46d, 0x8ab4f8, 0xf0987a,
            0xe8c170, 0xc6b2ff,
        )
    }

    pub fn for_name(name: &str) -> Option<Self> {
        let key = name.trim().to_ascii_lowercase();
        let palette = match key.as_str() {
            "aura" => make(
                0x15121c, 0x1d1928, 0x241f31, 0x322b45, 0x282238, 0x3e3557, 0x7b6aa8, 0xf0e9ff,
                0xb9add4, 0x81759e, 0xff79c6, 0x9be8a8, 0xff6b8a, 0xffd479, 0x82aaff, 0xffa6c9,
                0xe2c275, 0xd0a8ff,
            ),
            "ayu" => make(
                0x0a0e14, 0x11151c, 0x161b22, 0x242b35, 0x1c222b, 0x2d3644, 0x566379, 0xe6e1cf,
                0xa6a092, 0x6c6a62, 0xffa759, 0xaad94c, 0xf07178, 0xffcc66, 0x59c2ff, 0xf29668,
                0xe6b450, 0xbaadff,
            ),
            "carbonfox" => make(
                0x161616, 0x1f1f1f, 0x262626, 0x333333, 0x2a2a2a, 0x3d3d3d, 0x6f6f6f, 0xf2f4f8,
                0xa8b0b8, 0x737b84, 0x78a9ff, 0x42be65, 0xee5396, 0x08bdba, 0x33b1ff, 0xff7eb6,
                0xd4bbff, 0xbe95ff,
            ),
            "catppuccin" => make(
                0x1e1e2e, 0x181825, 0x1e1e2e, 0x313244, 0x242438, 0x45475a, 0x7f849c, 0xcdd6f4,
                0xa6adc8, 0x6c7086, 0xcba6f7, 0xa6e3a1, 0xf38ba8, 0xf9e2af, 0x89b4fa, 0xf5c2e7,
                0xf9e2af, 0xb4befe,
            ),
            "catppuccin-frappe" => make(
                0x303446, 0x292c3c, 0x303446, 0x414559, 0x34374a, 0x51576d, 0x838ba7, 0xc6d0f5,
                0xa5adce, 0x737994, 0xca9ee6, 0xa6d189, 0xe78284, 0xe5c890, 0x8caaee, 0xf4b8e4,
                0xe5c890, 0xb2b8f2,
            ),
            "catppuccin-macchiato" => make(
                0x24273a, 0x1e2030, 0x24273a, 0x363a4f, 0x2a2e44, 0x494d64, 0x8087a2, 0xcad3f5,
                0xa5adcb, 0x6e738d, 0xc6a0f6, 0xa6da95, 0xed8796, 0xeed49f, 0x8aadf4, 0xf5bde6,
                0xeed49f, 0xb7bdf8,
            ),
            "cobalt2" => make(
                0x122738, 0x193549, 0x1b3044, 0x24445f, 0x1d3a52, 0x2e5878, 0x4f89b3, 0xd4e5ff,
                0x9db8d6, 0x6f8cab, 0xffc600, 0x9eff80, 0xff628c, 0xff9d00, 0x0088ff, 0xff9d00,
                0xffc600, 0xd2a8ff,
            ),
            "cursor" => make(
                0x181818, 0x1f1f1f, 0x232323, 0x2f2f2f, 0x272727, 0x3a3a3a, 0x666666, 0xe6e6e6,
                0xa6a6a6, 0x737373, 0x62aef0, 0x6ac47a, 0xe56868, 0xd6b36a, 0x7ab8f5, 0xe59a7a,
                0xd6b36a, 0xb8a1f0,
            ),
            "dracula" => make(
                0x282a36, 0x21222c, 0x282a36, 0x44475a, 0x323444, 0x565970, 0x8b8fae, 0xf8f8f2,
                0xbfc1d0, 0x7d819b, 0xbd93f9, 0x50fa7b, 0xff5555, 0xf1fa8c, 0x8be9fd, 0xff79c6,
                0xf1fa8c, 0xd6acff,
            ),
            "everforest" => make(
                0x2d353b, 0x272e33, 0x2f383e, 0x3d484d, 0x323b40, 0x475258, 0x7a8478, 0xd3c6aa,
                0xa7b0a1, 0x859289, 0xa7c080, 0xa7c080, 0xe67e80, 0xdbbc7f, 0x7fbbb3, 0xe69875,
                0xdbbc7f, 0xd699b6,
            ),
            "flexoki" => make(
                0x100f0f, 0x1c1b1a, 0x22211f, 0x282726, 0x232220, 0x343331, 0x575653, 0xcecdc3,
                0xa09e96, 0x6f6d66, 0x4385be, 0x879a39, 0xd14d41, 0xd0a215, 0x3aa99f, 0xda702c,
                0xd0a215, 0x8b7ec8,
            ),
            "github" => make(
                0x0d1117, 0x161b22, 0x0d1117, 0x21262d, 0x1b2028, 0x30363d, 0x6e7681, 0xc9d1d9,
                0x8b949e, 0x6e7681, 0x58a6ff, 0x3fb950, 0xf85149, 0xd29922, 0x58a6ff, 0xf78166,
                0xd29922, 0xbc8cff,
            ),
            "gruvbox" => make(
                0x282828, 0x1d2021, 0x282828, 0x3c3836, 0x32302f, 0x504945, 0x7c6f64, 0xebdbb2,
                0xbdae93, 0x928374, 0xfabd2f, 0xb8bb26, 0xfb4934, 0xfe8019, 0x83a598, 0xfb4934,
                0xd79921, 0xd3869b,
            ),
            "kanagawa" => make(
                0x1f1f28, 0x16161d, 0x1f1f28, 0x2a2a37, 0x22222c, 0x363646, 0x727169, 0xdcd7ba,
                0xa6a28e, 0x727169, 0x7e9cd8, 0x98bb6c, 0xe82424, 0xe6c384, 0x7fb4ca, 0xffa066,
                0xe6c384, 0x957fb8,
            ),
            "lucent-orng" => make(
                0x14110e, 0x1d1814, 0x241d18, 0x2f251d, 0x282019, 0x3e3127, 0x755c48, 0xf4e8da,
                0xc4b09b, 0x8f7b69, 0xff9d5c, 0xa6d189, 0xff6b6b, 0xffc878, 0x8fb8ff, 0xffb07a,
                0xffd07a, 0xd8b4ff,
            ),
            "material" => make(
                0x263238, 0x1e272c, 0x263238, 0x37474f, 0x2c3a41, 0x455a64, 0x78909c, 0xeeffff,
                0xb0bec5, 0x78909c, 0x82aaff, 0xc3e88d, 0xf07178, 0xffcb6b, 0x82aaff, 0xf78c6c,
                0xffcb6b, 0xc792ea,
            ),
            "matrix" => make(
                0x050805, 0x071007, 0x0a150a, 0x0f240f, 0x0b1b0b, 0x174517, 0x2c8a2c, 0x9cff9c,
                0x63d063, 0x379137, 0x00ff41, 0x00ff41, 0xff4b4b, 0xd8ff4b, 0x46ff8f, 0xff7bd5,
                0xd8ff4b, 0x7dffb2,
            ),
            "mercury" => make(
                0x1a1a1a, 0x222222, 0x282828, 0x343434, 0x2d2d2d, 0x444444, 0x707070, 0xf2f2f2,
                0xb3b3b3, 0x808080, 0x9ab8ff, 0x8fd694, 0xff7a7a, 0xe6c07a, 0x9ab8ff, 0xffa08a,
                0xe6c07a, 0xc0a8ff,
            ),
            "monokai" => make(
                0x272822, 0x1e1f1c, 0x272822, 0x3e3d32, 0x32332c, 0x4f4e42, 0x7c7b6d, 0xf8f8f2,
                0xb9b8ae, 0x7c7b6d, 0xf92672, 0xa6e22e, 0xf92672, 0xe6db74, 0x66d9ef, 0xfd971f,
                0xe6db74, 0xae81ff,
            ),
            "nightowl" => make(
                0x011627, 0x0b2942, 0x0b253a, 0x1d3b53, 0x102f49, 0x2c4b68, 0x5f7e97, 0xd6deeb,
                0xa2b4cf, 0x6c86a3, 0x82aaff, 0xaddb67, 0xef5350, 0xecc48d, 0x82aaff, 0xff9d85,
                0xecc48d, 0xc792ea,
            ),
            "nord" => make(
                0x2e3440, 0x242933, 0x2e3440, 0x3b4252, 0x303743, 0x4c566a, 0x7b88a1, 0xeceff4,
                0xb8c0cf, 0x7b88a1, 0x88c0d0, 0xa3be8c, 0xbf616a, 0xebcb8b, 0x81a1c1, 0xd08770,
                0xebcb8b, 0xb48ead,
            ),
            "one-dark" => make(
                0x282c34, 0x21252b, 0x282c34, 0x353b45, 0x2c313a, 0x454c59, 0x6f7787, 0xabb2bf,
                0x868e9c, 0x5c6370, 0x61afef, 0x98c379, 0xe06c75, 0xe5c07b, 0x61afef, 0xd19a66,
                0xe5c07b, 0xc678dd,
            ),
            "opencode" => Self::opencode(),
            "opencode-classic" => make(
                0x0f1115, 0x161a21, 0x1b2028, 0x252c37, 0x1f2630, 0x313b4a, 0x62708a, 0xe5e9f0,
                0xa2abbb, 0x6d7688, 0x7aa2f7, 0x9ece6a, 0xf7768e, 0xe0af68, 0x7aa2f7, 0xff9e64,
                0xe0af68, 0xbb9af7,
            ),
            "orng" => make(
                0x0f0d0b, 0x17130f, 0x1d1712, 0x281f17, 0x211912, 0x382b20, 0x7a5536, 0xf5e9dc,
                0xc9b39e, 0x8e7863, 0xff7a1a, 0xa7d17a, 0xff5d5d, 0xffc266, 0xff9a5c, 0xffb38a,
                0xffc266, 0xe0b0ff,
            ),
            "osaka-jade" => make(
                0x0e1715, 0x13201d, 0x182824, 0x213832, 0x1a2d28, 0x2c4a41, 0x568374, 0xd7efe6,
                0x9fc3b7, 0x6f978a, 0x5fd7a5, 0x7ddba0, 0xff6b7a, 0xf0cf7a, 0x6fc7c0, 0xf2a68a,
                0xf0cf7a, 0xb8a8f5,
            ),
            "palenight" => make(
                0x292d3e, 0x222634, 0x292d3e, 0x343a52, 0x2c3145, 0x3f4663, 0x676e95, 0xa6accd,
                0x8790b5, 0x676e95, 0x82aaff, 0xc3e88d, 0xf07178, 0xffcb6b, 0x82aaff, 0xf78c6c,
                0xffcb6b, 0xc792ea,
            ),
            "rosepine" => make(
                0x191724, 0x1f1d2e, 0x191724, 0x26233a, 0x211f30, 0x403d52, 0x6e6a86, 0xe0def4,
                0x908caa, 0x6e6a86, 0xebbcba, 0x9ccfd8, 0xeb6f92, 0xf6c177, 0x9ccfd8, 0xebbcba,
                0xf6c177, 0xc4a7e7,
            ),
            "solarized" => make(
                0x002b36, 0x073642, 0x002b36, 0x0a4653, 0x053641, 0x586e75, 0x93a1a1, 0xeee8d5,
                0x93a1a1, 0x657b83, 0x268bd2, 0x859900, 0xdc322f, 0xb58900, 0x2aa198, 0xcb4b16,
                0xb58900, 0x6c71c4,
            ),
            "synthwave84" => make(
                0x1a1026, 0x241633, 0x2a1a3b, 0x35214d, 0x2d1d40, 0x4b2f6e, 0x8b5fbf, 0xf0e6ff,
                0xb9a6d6, 0x806ba3, 0xff7edb, 0x72f1b8, 0xfe4450, 0xfede5d, 0x36f9f6, 0xff8b9e,
                0xfede5d, 0xb967ff,
            ),
            "system" => make(
                0x0c0c0c, 0x151515, 0x1a1a1a, 0x2a2a2a, 0x202020, 0x3a3a3a, 0x6a6a6a, 0xeeeeee,
                0xaaaaaa, 0x777777, 0x7dd3fc, 0x6fd68a, 0xff6b6b, 0xf2c66d, 0x8ab4f8, 0xf0987a,
                0xe8c170, 0xc6b2ff,
            ),
            "tokyonight" => make(
                0x1a1b26, 0x16161e, 0x1a1b26, 0x292e42, 0x1f2333, 0x3b4261, 0x7aa2f7, 0xc0caf5,
                0x9aa5ce, 0x565f89, 0x7aa2f7, 0x9ece6a, 0xf7768e, 0xe0af68, 0x7aa2f7, 0xff9e64,
                0xe0af68, 0xbb9af7,
            ),
            "vercel" => make(
                0x000000, 0x0a0a0a, 0x111111, 0x171717, 0x121212, 0x262626, 0x525252, 0xededed,
                0xa1a1a1, 0x666666, 0xffffff, 0x4ade80, 0xff5f5f, 0xf5c451, 0x3291ff, 0xff8a65,
                0xf5c451, 0xb794f6,
            ),
            "vesper" => make(
                0x101010, 0x161616, 0x1b1b1b, 0x262626, 0x1f1f1f, 0x333333, 0x6b6b6b, 0xffffff,
                0xb8b8b8, 0x7a7a7a, 0xffcc66, 0xa8d17a, 0xff6b6b, 0xffd479, 0x99b8ff, 0xffa08a,
                0xffd479, 0xd0a8ff,
            ),
            "zenburn" => make(
                0x3f3f3f, 0x353535, 0x3f3f3f, 0x4f4f4f, 0x454545, 0x5f5f5f, 0x8f8f8f, 0xdcdccc,
                0xafafa6, 0x8a8a82, 0xf0dfaf, 0x7f9f7f, 0xcc9393, 0xdca3a3, 0x8cd0d3, 0xdfaf8f,
                0xf0dfaf, 0xdc8cc3,
            ),
            _ => return None,
        };
        Some(palette)
    }

    pub fn agent_color(&self, agent: AgentKind) -> Color {
        match agent {
            AgentKind::Codex => self.codex,
            AgentKind::OpenCode => self.opencode,
            AgentKind::ClaudeCode => self.claude,
        }
    }
}

pub fn filtered_themes(search: &str) -> Vec<&'static str> {
    let query = search.trim().to_ascii_lowercase();
    if query.is_empty() {
        return THEME_NAMES.to_vec();
    }
    let compact = query.replace(['-', '_'], " ");
    let terms: Vec<&str> = compact.split_whitespace().collect();
    THEME_NAMES
        .iter()
        .copied()
        .filter(|name| {
            let spaced = name.to_ascii_lowercase().replace(['-', '_'], " ");
            spaced.contains(&compact)
                || (!terms.is_empty() && terms.iter().all(|term| spaced.contains(term)))
        })
        .collect()
}

#[derive(Clone, Debug, Serialize, Deserialize)]
struct ThemePreference {
    theme: String,
}

pub fn theme_preference_path() -> PathBuf {
    app_state_dir().join("theme.json")
}

pub fn load_theme_from(path: &Path) -> (String, ThemePalette) {
    let preferred = std::fs::read_to_string(path)
        .ok()
        .and_then(|raw| serde_json::from_str::<ThemePreference>(&raw).ok())
        .map(|preference| preference.theme)
        .unwrap_or_else(|| DEFAULT_THEME_NAME.to_string());
    let palette = ThemePalette::for_name(&preferred).unwrap_or_else(ThemePalette::opencode);
    let name = if ThemePalette::for_name(&preferred).is_some() {
        preferred
    } else {
        DEFAULT_THEME_NAME.to_string()
    };
    (name, palette)
}

pub fn save_theme_to(path: &Path, name: &str) -> Result<(), String> {
    let Some(_) = ThemePalette::for_name(name) else {
        return Err(format!("unknown theme '{name}'"));
    };
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|error| {
            format!(
                "could not create theme config directory {}: {error}",
                parent.display()
            )
        })?;
    }
    let body = serde_json::to_string_pretty(&ThemePreference {
        theme: name.to_string(),
    })
    .map_err(|error| error.to_string())?;
    std::fs::write(path, format!("{body}\n")).map_err(|error| {
        format!(
            "could not write theme preference {}: {error}",
            path.display()
        )
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn includes_every_requested_theme_in_order_and_search_filters() {
        let expected = [
            "aura",
            "ayu",
            "carbonfox",
            "catppuccin",
            "catppuccin-frappe",
            "catppuccin-macchiato",
            "cobalt2",
            "cursor",
            "dracula",
            "everforest",
            "flexoki",
            "github",
            "gruvbox",
            "kanagawa",
            "lucent-orng",
            "material",
            "matrix",
            "mercury",
            "monokai",
            "nightowl",
            "nord",
            "one-dark",
            "opencode",
            "opencode-classic",
            "orng",
            "osaka-jade",
            "palenight",
            "rosepine",
            "solarized",
            "synthwave84",
            "system",
            "tokyonight",
            "vercel",
            "vesper",
            "zenburn",
        ];
        assert_eq!(THEME_NAMES.as_slice(), &expected);
        for name in expected {
            assert!(
                ThemePalette::for_name(name).is_some(),
                "missing palette for {name}"
            );
        }
        assert_eq!(filtered_themes(""), expected.to_vec());
        assert_eq!(
            filtered_themes("catppuccin"),
            vec!["catppuccin", "catppuccin-frappe", "catppuccin-macchiato"]
        );
        assert_eq!(filtered_themes("cat frappe"), vec!["catppuccin-frappe"]);
        assert_eq!(filtered_themes("one"), vec!["one-dark"]);
        assert_eq!(
            filtered_themes("OPENCODE"),
            vec!["opencode", "opencode-classic"]
        );
        assert!(filtered_themes("does-not-exist").is_empty());
    }

    #[test]
    fn loads_and_saves_theme_preference_with_safe_fallback() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("nested").join("theme.json");
        let (name, palette) = load_theme_from(&path);
        assert_eq!(name, DEFAULT_THEME_NAME);
        assert_eq!(palette, ThemePalette::opencode());
        save_theme_to(&path, "dracula").unwrap();
        let (name, palette) = load_theme_from(&path);
        assert_eq!(name, "dracula");
        assert_eq!(palette, ThemePalette::for_name("dracula").unwrap());
        std::fs::write(&path, "{\"theme\":\"bogus\"}").unwrap();
        let (name, palette) = load_theme_from(&path);
        assert_eq!(name, DEFAULT_THEME_NAME);
        assert_eq!(palette, ThemePalette::opencode());
        assert!(save_theme_to(&path, "bogus").is_err());
    }
}
