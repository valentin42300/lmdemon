use std::{
    fs,
    path::{Path, PathBuf},
};

use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::theme::ThemeKind;

pub const APP_DIR: &str = env!("CARGO_PKG_NAME");
pub const CONFIG_FILE: &str = "config.toml";
pub const MIN_REFRESH_MS: u64 = 250;
pub const MAX_REFRESH_MS: u64 = 5_000;
const DEFAULT_REFRESH_MS: u64 = 1_000;

/// A user-declared shortcut exposed by the mobile Control Deck.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DeckShortcut {
    pub id: String,
    pub label: String,
    pub icon: String,
    pub command: String,
}

/// Safe defaults for a standard Linux desktop.
pub fn default_shortcuts() -> Vec<DeckShortcut> {
    vec![
        DeckShortcut {
            id: "browser".to_owned(),
            label: "Navigateur".to_owned(),
            icon: "web".to_owned(),
            command: "xdg-open https://".to_owned(),
        },
        DeckShortcut {
            id: "files".to_owned(),
            label: "Dossier personnel".to_owned(),
            icon: "folder".to_owned(),
            command: "xdg-open ~".to_owned(),
        },
        DeckShortcut {
            id: "terminal".to_owned(),
            label: "Terminal".to_owned(),
            icon: "terminal".to_owned(),
            command: "x-terminal-emulator".to_owned(),
        },
    ]
}

/// Thresholds and toggles for the real-time alert engine.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct AlertThresholds {
    pub enabled: bool,
    pub desktop_notifications: bool,
    pub cpu_percent: f32,
    pub ram_percent: f32,
    pub temp_celsius: f32,
    pub battery_low_percent: f32,
    pub cooldown_secs: u64,
}

impl Default for AlertThresholds {
    fn default() -> Self {
        Self {
            enabled: true,
            desktop_notifications: true,
            cpu_percent: 85.0,
            ram_percent: 90.0,
            temp_celsius: 85.0,
            battery_low_percent: 15.0,
            cooldown_secs: 300,
        }
    }
}

impl AlertThresholds {
    /// Keeps hand-edited thresholds inside sane bounds.
    pub fn normalize(&mut self) {
        self.cpu_percent = clamp_percent(self.cpu_percent, 85.0);
        self.ram_percent = clamp_percent(self.ram_percent, 90.0);
        self.temp_celsius = clamp_percent(self.temp_celsius, 85.0);
        self.battery_low_percent = clamp_percent(self.battery_low_percent, 15.0);
        self.cooldown_secs = self.cooldown_secs.min(86_400);
    }
}

fn clamp_percent(value: f32, fallback: f32) -> f32 {
    if value.is_finite() {
        value.clamp(0.0, 100.0)
    } else {
        fallback
    }
}

/// User preferences persisted in `~/.config/lmdemon/config.toml`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct AppConfig {
    pub theme: ThemeKind,
    pub refresh_ms: u64,
    #[serde(default)]
    pub alerts: AlertThresholds,
    /// Bearer/WebSocket token used by the optional LAN server.
    #[serde(default)]
    pub server_token: Option<Uuid>,
    /// Shortcuts declared in `config.toml` and exposed to the Control Deck.
    #[serde(default = "default_shortcuts")]
    pub deck_shortcuts: Vec<DeckShortcut>,
}

impl Default for AppConfig {
    fn default() -> Self {
        Self {
            theme: ThemeKind::Default,
            refresh_ms: DEFAULT_REFRESH_MS,
            alerts: AlertThresholds::default(),
            server_token: None,
            deck_shortcuts: default_shortcuts(),
        }
    }
}

impl AppConfig {
    /// Keeps a hand-edited configuration inside the supported bounds.
    pub fn normalize(&mut self) {
        self.refresh_ms = self.refresh_ms.clamp(MIN_REFRESH_MS, MAX_REFRESH_MS);
        self.alerts.normalize();
    }
}

/// Outcome of the configuration load, reported in the Logs tab.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConfigStatus {
    Loaded,
    Missing,
    Corrupted,
    Unavailable,
}

impl ConfigStatus {
    pub const fn message(self) -> &'static str {
        match self {
            Self::Loaded => "Configuration chargée",
            Self::Missing => "Aucune configuration trouvée — valeurs par défaut",
            Self::Corrupted => "Configuration corrompue — valeurs par défaut",
            Self::Unavailable => "Dossier de configuration indisponible — valeurs par défaut",
        }
    }

    pub const fn is_warning(self) -> bool {
        matches!(self, Self::Corrupted | Self::Unavailable)
    }
}

/// `~/.config/<package>/config.toml` on Linux (via `dirs`).
pub fn config_path() -> Option<PathBuf> {
    dirs::config_dir().map(|directory| directory.join(APP_DIR).join(CONFIG_FILE))
}

/// Loads the configuration, falling back to defaults on every error.
pub fn load() -> (AppConfig, ConfigStatus) {
    let Some(path) = config_path() else {
        return (AppConfig::default(), ConfigStatus::Unavailable);
    };

    if !path.exists() {
        return (AppConfig::default(), ConfigStatus::Missing);
    }

    let Ok(contents) = fs::read_to_string(&path) else {
        return (AppConfig::default(), ConfigStatus::Corrupted);
    };

    match from_toml(&contents) {
        Ok(mut config) => {
            config.normalize();
            (config, ConfigStatus::Loaded)
        }
        Err(_) => (AppConfig::default(), ConfigStatus::Corrupted),
    }
}

/// Writes the configuration atomically enough for a single-user TUI.
pub fn save(config: &AppConfig) -> Result<PathBuf, String> {
    let path = config_path().ok_or_else(|| "dossier de configuration introuvable".to_owned())?;
    let parent = path
        .parent()
        .ok_or_else(|| "chemin de configuration invalide".to_owned())?;

    fs::create_dir_all(parent)
        .map_err(|error| format!("création de {} impossible : {error}", parent.display()))?;

    let contents = to_toml(config).map_err(|error| format!("sérialisation TOML : {error}"))?;
    fs::write(&path, contents)
        .map_err(|error| format!("écriture de {} impossible : {error}", path.display()))?;

    Ok(path)
}

pub fn to_toml(config: &AppConfig) -> Result<String, toml::ser::Error> {
    toml::to_string_pretty(config)
}

pub fn from_toml(contents: &str) -> Result<AppConfig, toml::de::Error> {
    toml::from_str(contents)
}

/// Human-readable configuration path, used in logs.
pub fn path_label() -> String {
    config_path()
        .map(|path| path.display().to_string())
        .unwrap_or_else(|| "chemin inconnu".to_owned())
}

#[allow(dead_code)]
fn config_path_under(base: &Path) -> PathBuf {
    base.join(APP_DIR).join(CONFIG_FILE)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_are_stable() {
        let config = AppConfig::default();
        assert_eq!(config.theme, ThemeKind::Default);
        assert_eq!(config.refresh_ms, DEFAULT_REFRESH_MS);
        assert_eq!(config.alerts, AlertThresholds::default());
        assert!(config.alerts.enabled);
        assert!(config.alerts.desktop_notifications);
        assert!((config.alerts.cpu_percent - 85.0).abs() < f32::EPSILON);
        assert!((config.alerts.ram_percent - 90.0).abs() < f32::EPSILON);
        assert!((config.alerts.temp_celsius - 85.0).abs() < f32::EPSILON);
        assert!((config.alerts.battery_low_percent - 15.0).abs() < f32::EPSILON);
        assert_eq!(config.alerts.cooldown_secs, 300);
        assert_eq!(config.deck_shortcuts, default_shortcuts());
    }

    #[test]
    fn serializes_and_deserializes_toml() {
        let config = AppConfig {
            theme: ThemeKind::Dracula,
            refresh_ms: 750,
            alerts: AlertThresholds {
                enabled: false,
                desktop_notifications: false,
                cpu_percent: 70.0,
                cooldown_secs: 60,
                ..AlertThresholds::default()
            },
            server_token: None,
            deck_shortcuts: default_shortcuts(),
        };

        let contents = to_toml(&config).expect("config should serialize");
        assert!(contents.contains("theme = \"dracula\""));
        assert!(contents.contains("refresh_ms = 750"));
        assert!(contents.contains("[alerts]"));
        assert!(contents.contains("enabled = false"));
        assert!(contents.contains("[[deck_shortcuts]]"));
        assert!(contents.contains("command = \"xdg-open ~\""));

        let parsed = from_toml(&contents).expect("config should deserialize");
        assert_eq!(parsed, config);
    }

    #[test]
    fn old_configs_without_deck_shortcuts_get_defaults() {
        let parsed =
            from_toml("theme = \"nord\"\nrefresh_ms = 750\n").expect("legacy config should parse");
        assert_eq!(parsed.deck_shortcuts, default_shortcuts());
        assert_eq!(parsed.server_token, None);
    }

    #[test]
    fn custom_shortcuts_round_trip_through_toml() {
        let shortcuts = vec![DeckShortcut {
            id: "editor".to_owned(),
            label: "Éditeur".to_owned(),
            icon: "code".to_owned(),
            command: "code ~/projets".to_owned(),
        }];
        let config = AppConfig {
            deck_shortcuts: shortcuts.clone(),
            ..AppConfig::default()
        };

        let contents = to_toml(&config).expect("config should serialize");
        let parsed = from_toml(&contents).expect("config should deserialize");
        assert_eq!(parsed.deck_shortcuts, shortcuts);
    }

    #[test]
    fn missing_fields_fall_back_to_defaults() {
        let parsed = from_toml("theme = \"nord\"").expect("partial config should parse");
        assert_eq!(parsed.theme, ThemeKind::Nord);
        assert_eq!(parsed.refresh_ms, DEFAULT_REFRESH_MS);
        assert_eq!(parsed.alerts, AlertThresholds::default());
        assert_eq!(parsed.deck_shortcuts, default_shortcuts());
    }

    #[test]
    fn partial_alert_section_keeps_other_threshold_defaults() {
        let parsed = from_toml("theme = \"nord\"\n[alerts]\ncpu_percent = 70.0")
            .expect("partial alert config should parse");
        assert!((parsed.alerts.cpu_percent - 70.0).abs() < f32::EPSILON);
        assert!((parsed.alerts.ram_percent - 90.0).abs() < f32::EPSILON);
        assert!(parsed.alerts.enabled);
    }

    #[test]
    fn corrupted_toml_is_an_error() {
        assert!(from_toml("theme = [").is_err());
        assert!(from_toml("theme = \"inconnu\"").is_err());
    }

    #[test]
    fn normalize_clamps_refresh_interval() {
        let mut config = AppConfig {
            refresh_ms: 10,
            ..AppConfig::default()
        };
        config.normalize();
        assert_eq!(config.refresh_ms, MIN_REFRESH_MS);

        config.refresh_ms = u64::MAX;
        config.normalize();
        assert_eq!(config.refresh_ms, MAX_REFRESH_MS);
    }

    #[test]
    fn normalize_clamps_alert_thresholds() {
        let mut thresholds = AlertThresholds {
            cpu_percent: -5.0,
            ram_percent: 150.0,
            temp_celsius: f32::NAN,
            battery_low_percent: f32::INFINITY,
            cooldown_secs: u64::MAX,
            ..AlertThresholds::default()
        };
        thresholds.normalize();

        assert!((thresholds.cpu_percent - 0.0).abs() < f32::EPSILON);
        assert!((thresholds.ram_percent - 100.0).abs() < f32::EPSILON);
        assert!((thresholds.temp_celsius - 85.0).abs() < f32::EPSILON);
        assert!((thresholds.battery_low_percent - 15.0).abs() < f32::EPSILON);
        assert_eq!(thresholds.cooldown_secs, 86_400);
    }

    #[test]
    fn config_path_points_inside_the_package_directory() {
        if let Some(path) = config_path() {
            assert!(path.ends_with(Path::new(APP_DIR).join(CONFIG_FILE)));
        }
        assert!(path_label().ends_with(CONFIG_FILE));
    }

    #[test]
    fn config_path_helper_stays_under_the_given_base() {
        let path = config_path_under(Path::new("/tmp/config"));
        assert_eq!(
            path,
            Path::new("/tmp/config").join(APP_DIR).join(CONFIG_FILE)
        );
    }
}
