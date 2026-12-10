//! Fleet configuration: ~/.config/argus/fleet.json
use std::fs;
use std::path::PathBuf;

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BotConfig {
    /// Display name, also the key used for the captured log file.
    pub name: String,
    /// Path to the bot executable (absolute, or resolved via PATH).
    pub binary: String,
    /// Twitch channel this bot serves (display only).
    #[serde(default)]
    pub channel: String,
    /// Optional native log file. When set, the log viewer reads this file
    /// instead of the Argus-captured stdout log. Supports the literal token
    /// {date} which is replaced by YYYY-MM-DD (kairos rotates daily).
    #[serde(default)]
    pub log_path: Option<String>,
    /// Extra CLI args passed to the binary on start.
    #[serde(default)]
    pub args: Vec<String>,
    /// When true, the binary is launched with `--bot` if the fleet store
    /// holds a bot token, and without it otherwise. For bots that can run
    /// either as the bot account or as the broadcaster (lexis). Explicit
    /// `--bot` in `args` always wins.
    #[serde(default)]
    pub use_bot_account: bool,
    /// Short user-facing steps shown in the UI ("how to use").
    #[serde(default)]
    pub help: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(deny_unknown_fields)]
pub struct FleetConfig {
    pub bots: Vec<BotConfig>,
}

pub fn config_dir() -> PathBuf {
    dirs::config_dir()
        .unwrap_or_else(|| PathBuf::from(".config"))
        .join("argus")
}

pub fn config_path() -> PathBuf {
    config_dir().join("fleet.json")
}

pub fn state_dir() -> PathBuf {
    dirs::state_dir()
        .unwrap_or_else(|| PathBuf::from(".local/state"))
        .join("argus")
}

pub fn captured_log_dir() -> PathBuf {
    state_dir().join("logs")
}

pub fn load_or_default() -> FleetConfig {
    let path = config_path();
    if path.exists()
        && let Ok(raw) = fs::read_to_string(&path)
        && let Ok(cfg) = serde_json::from_str::<FleetConfig>(&raw)
    {
        return cfg;
    }
    default_fleet()
}

/// Sensible starting point; the user edits fleet.json to match reality.
fn default_fleet() -> FleetConfig {
    let bin = |n: &str| {
        dirs::home_dir()
            .map(|h| h.join(".local/bin").join(n))
            .unwrap_or_else(|| PathBuf::from(n))
            .to_string_lossy()
            .into_owned()
    };
    FleetConfig {
        bots: vec![
            BotConfig {
                name: "phonema".into(),
                binary: bin("phonema"),
                channel: "phonema_".into(),
                log_path: None,
                args: vec![],
                use_bot_account: false,
                help: Vec::new(),
            },
            BotConfig {
                name: "kairos".into(),
                binary: bin("kairos"),
                channel: "spellingbees".into(),
                log_path: Some("~/.local/state/kairos/kairos-{date}.log".into()),
                args: vec![],
                use_bot_account: false,
                help: Vec::new(),
            },
            BotConfig {
                name: "visema".into(),
                binary: bin("visema"),
                channel: "spellacervi".into(),
                log_path: None,
                args: vec![],
                use_bot_account: false,
                help: Vec::new(),
            },
            BotConfig {
                name: "melos".into(),
                binary: bin("melos"),
                channel: "spellacervi".into(),
                log_path: None,
                args: vec![],
                use_bot_account: false,
                help: Vec::new(),
            },
            BotConfig {
                name: "logos".into(),
                binary: bin("logos"),
                channel: String::new(),
                log_path: None,
                args: vec![],
                use_bot_account: false,
                help: Vec::new(),
            },
            BotConfig {
                name: "lexis".into(),
                binary: bin("lexis"),
                channel: "spellacervi".into(),
                log_path: None,
                args: vec![],
                // lexis runs as the bot account when one is logged in
                // (token in the fleet store), otherwise as broadcaster.
                use_bot_account: true,
                help: Vec::new(),
            },
        ],
    }
}
