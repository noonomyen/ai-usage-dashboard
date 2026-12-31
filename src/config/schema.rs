use std::time::Duration;

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "kebab-case")]
pub enum BarDirection {
    Used,
    #[default]
    Left,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "kebab-case")]
pub enum ThemeMode {
    #[default]
    Dark,
    Light,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "kebab-case")]
pub enum ThemePreference {
    #[default]
    Dark,
    Light,
    Dynamic,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "kebab-case")]
pub enum LayoutDirection {
    #[default]
    Vertical,
    Horizontal,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "kebab-case")]
pub enum PositionMode {
    #[default]
    Fixed,
    Floating,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "kebab-case")]
pub enum VerticalAnchor {
    #[default]
    Top,
    Center,
    Bottom,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "kebab-case")]
pub enum HorizontalAnchor {
    Left,
    Center,
    #[default]
    Right,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct EdgeMargin {
    pub top: f32,
    pub right: f32,
    pub bottom: f32,
    pub left: f32,
}

impl Default for EdgeMargin {
    fn default() -> Self {
        Self {
            top: 12.0,
            right: 12.0,
            bottom: 12.0,
            left: 12.0,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize, Default)]
#[serde(default, deny_unknown_fields)]
pub struct PositionConfig {
    pub mode: PositionMode,
    pub vertical: VerticalAnchor,
    pub horizontal: HorizontalAnchor,
    pub margin: EdgeMargin,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "kebab-case")]
pub enum SizingMode {
    #[default]
    Dynamic,
    Fixed,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct SizingConfig {
    pub mode: SizingMode,
    pub width: f32,
    pub height: f32,
    pub card_width: Option<f32>,
    pub max_width: Option<f32>,
    pub max_height: Option<f32>,
}

impl Default for SizingConfig {
    fn default() -> Self {
        Self {
            mode: SizingMode::Dynamic,
            width: 390.0,
            height: 260.0,
            card_width: None,
            max_width: None,
            max_height: Some(780.0),
        }
    }
}

impl SizingConfig {
    pub fn horizontal_card_width(&self) -> f32 {
        self.card_width
            .filter(|v| v.is_finite())
            .unwrap_or(340.0)
            .max(220.0)
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct WindowConfig {
    pub layout: LayoutDirection,
    pub position: PositionConfig,
    pub sizing: SizingConfig,
    pub transparent: bool,
    pub opacity: f32,
    pub theme: ThemePreference,
    pub hide_close_button: bool,
}

impl Default for WindowConfig {
    fn default() -> Self {
        Self {
            layout: LayoutDirection::Vertical,
            position: PositionConfig::default(),
            sizing: SizingConfig::default(),
            transparent: true,
            opacity: 0.92,
            theme: ThemePreference::Dark,
            hide_close_button: false,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ProviderKind {
    Antigravity,
    Opencode,
    MistralVibe,
    VercelAiGateway,
    Custom,
}

fn default_true() -> bool {
    true
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BuiltInProviderConfig {
    #[serde(default = "default_true")]
    pub enabled: bool,
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub timeout_ms: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ApiBuiltInProviderConfig {
    #[serde(default = "default_true")]
    pub enabled: bool,
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub timeout_ms: Option<u64>,
    #[serde(default)]
    pub secret_key: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CustomProviderConfig {
    #[serde(default = "default_true")]
    pub enabled: bool,
    #[serde(default)]
    pub name: Option<String>,
    pub command: String,
    #[serde(default)]
    pub args: Vec<String>,
    #[serde(default)]
    pub icon: Option<String>,
    #[serde(default)]
    pub timeout_ms: Option<u64>,
    #[serde(default)]
    pub secret_key: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "kebab-case")]
pub enum ProviderConfig {
    Antigravity(BuiltInProviderConfig),
    Opencode(ApiBuiltInProviderConfig),
    MistralVibe(ApiBuiltInProviderConfig),
    VercelAiGateway(ApiBuiltInProviderConfig),
    Custom(CustomProviderConfig),
}

impl ProviderConfig {
    pub fn kind(&self) -> ProviderKind {
        match self {
            Self::Antigravity(_) => ProviderKind::Antigravity,
            Self::Opencode(_) => ProviderKind::Opencode,
            Self::MistralVibe(_) => ProviderKind::MistralVibe,
            Self::VercelAiGateway(_) => ProviderKind::VercelAiGateway,
            Self::Custom(_) => ProviderKind::Custom,
        }
    }

    pub fn provider_label(&self) -> &'static str {
        match self {
            Self::Antigravity(_) => "Antigravity",
            Self::Opencode(_) => "OpenCode Go",
            Self::MistralVibe(_) => "Mistral Vibe",
            Self::VercelAiGateway(_) => "Vercel AI Gateway",
            Self::Custom(_) => "Custom",
        }
    }

    pub fn is_enabled(&self) -> bool {
        match self {
            Self::Antigravity(c) => c.enabled,
            Self::Opencode(c) | Self::MistralVibe(c) | Self::VercelAiGateway(c) => c.enabled,
            Self::Custom(c) => c.enabled,
        }
    }

    pub fn custom_name(&self) -> Option<&str> {
        let name = match self {
            Self::Antigravity(c) => c.name.as_deref(),
            Self::Opencode(c) | Self::MistralVibe(c) | Self::VercelAiGateway(c) => {
                c.name.as_deref()
            }
            Self::Custom(c) => c.name.as_deref(),
        };
        name.map(str::trim).filter(|s| !s.is_empty())
    }

    pub fn display_title(&self) -> String {
        match (self, self.custom_name()) {
            (Self::Custom(_), Some(name)) => name.to_string(),
            (Self::Custom(_), None) => "Custom".to_string(),
            (_, Some(name)) => format!("{} - {name}", self.provider_label()),
            (_, None) => self.provider_label().to_string(),
        }
    }

    pub fn timeout_ms_raw(&self) -> Option<u64> {
        match self {
            Self::Antigravity(c) => c.timeout_ms,
            Self::Opencode(c) | Self::MistralVibe(c) | Self::VercelAiGateway(c) => c.timeout_ms,
            Self::Custom(c) => c.timeout_ms,
        }
    }

    pub fn timeout(&self) -> Duration {
        let default_ms = match self {
            Self::Antigravity(_) => 8_000,
            Self::Opencode(_)
            | Self::MistralVibe(_)
            | Self::VercelAiGateway(_)
            | Self::Custom(_) => 5_000,
        };
        let ms = self
            .timeout_ms_raw()
            .unwrap_or(default_ms)
            .clamp(100, 300_000);
        Duration::from_millis(ms)
    }

    pub fn custom_icon_path(&self) -> Option<&str> {
        match self {
            Self::Custom(c) => c.icon.as_deref().map(str::trim).filter(|s| !s.is_empty()),
            _ => None,
        }
    }

    pub fn secret_key_raw(&self) -> Option<&str> {
        match self {
            Self::Antigravity(_) => None,
            Self::Opencode(c) | Self::MistralVibe(c) | Self::VercelAiGateway(c) => {
                c.secret_key.as_deref()
            }
            Self::Custom(c) => c.secret_key.as_deref(),
        }
    }

    pub fn secret_key(&self) -> Option<&str> {
        self.secret_key_raw()
            .map(str::trim)
            .filter(|s| !s.is_empty())
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct AppConfig {
    pub bar_direction: BarDirection,
    pub window: WindowConfig,
    pub providers: Vec<ProviderConfig>,
}

impl Default for AppConfig {
    fn default() -> Self {
        Self {
            bar_direction: BarDirection::Left,
            window: WindowConfig::default(),
            providers: vec![
                ProviderConfig::Antigravity(BuiltInProviderConfig {
                    enabled: true,
                    name: None,
                    timeout_ms: None,
                }),
                ProviderConfig::Opencode(ApiBuiltInProviderConfig {
                    enabled: true,
                    name: None,
                    timeout_ms: None,
                    secret_key: None,
                }),
                ProviderConfig::MistralVibe(ApiBuiltInProviderConfig {
                    enabled: true,
                    name: None,
                    timeout_ms: None,
                    secret_key: None,
                }),
            ],
        }
    }
}
