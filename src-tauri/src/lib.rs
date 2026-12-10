mod auth;
mod config;
mod config_io;
mod fleet;
mod install;
mod logs;

use fleet::BotStatus;

#[tauri::command]
fn list_fleet() -> Vec<BotStatus> {
    let cfg = config::load_or_default();
    fleet::list_fleet(&cfg)
}

#[tauri::command]
fn start_bot(name: String) -> Result<u32, String> {
    let cfg = config::load_or_default();
    fleet::start_bot(&cfg, &name)
}

#[tauri::command]
fn stop_bot(name: String) -> Result<Vec<u32>, String> {
    let cfg = config::load_or_default();
    fleet::stop_bot(&cfg, &name)
}

#[tauri::command]
fn read_bot_log(name: String, tail: Option<usize>) -> String {
    let cfg = config::load_or_default();
    logs::read_bot_log(&cfg, &name, tail.unwrap_or(200))
}

#[tauri::command]
fn read_merged_log(tail: Option<usize>) -> String {
    let cfg = config::load_or_default();
    logs::read_merged_log(&cfg, tail.unwrap_or(50))
}

#[tauri::command]
fn get_config(name: String) -> Result<serde_json::Value, String> {
    config_io::read_config(&name)
}

#[tauri::command]
fn set_config(
    name: String,
    path: Vec<String>,
    value: serde_json::Value,
) -> Result<serde_json::Value, String> {
    config_io::set_config(&name, &path, value)
}

use auth::{AuthState, auth_login, auth_logout, auth_poll, auth_status};

#[tauri::command]
fn set_use_bot_account(name: String, value: bool) -> Result<Vec<BotStatus>, String> {
    if !fleet::bot_account_supported(&name) {
        return Err(format!("{name} does not support the bot account flag"));
    }
    let mut cfg = config::load_or_default();
    let bot = cfg
        .bots
        .iter_mut()
        .find(|b| b.name == name)
        .ok_or_else(|| format!("unknown bot: {name}"))?;
    bot.use_bot_account = value;
    config::save(&cfg)?;
    Ok(fleet::list_fleet(&cfg))
}

#[tauri::command]
async fn check_updates() -> Vec<install::UpdateInfo> {
    install::check_updates().await
}

#[tauri::command]
async fn install_bot(name: String) -> Result<String, String> {
    install::install_bot(&name).await
}

#[tauri::command]
fn uninstall_bot(name: String) -> Result<(), String> {
    install::uninstall_bot(&name)
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    tauri::Builder::default()
        .plugin(tauri_plugin_opener::init())
        .setup(|_app| {
            fleet::start_reaper();
            Ok(())
        })
        .manage(AuthState {
            challenges: std::sync::Mutex::new(std::collections::HashMap::new()),
        })
        .invoke_handler(tauri::generate_handler![
            list_fleet,
            start_bot,
            stop_bot,
            read_bot_log,
            read_merged_log,
            get_config,
            set_config,
            set_use_bot_account,
            auth_status,
            auth_login,
            auth_poll,
            auth_logout,
            check_updates,
            install_bot,
            uninstall_bot
        ])
        .run(tauri::generate_context!())
        .expect("error while running tauri application");
}
