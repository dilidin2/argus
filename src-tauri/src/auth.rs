//! Twitch auth panel backend: status, device-flow login, logout.
use std::collections::HashMap;
use std::sync::Mutex;

use serde::Serialize;
use serde_json::json;
use tauri::State;
use twitch_auth::{Account, DeviceChallenge, PollOutcome};

pub struct AuthState {
    pub challenges: Mutex<HashMap<String, DeviceChallenge>>,
}

#[derive(Serialize)]
pub struct AccountStatus {
    pub account: String,
    pub logged_in: bool,
    pub user_login: String,
    pub scopes: Vec<String>,
    pub expires_at: u64,
    pub stale: bool,
}

const REFRESH_MARGIN_MS: u64 = 5 * 60 * 1000;

fn account_of(name: &str) -> Result<Account, String> {
    Account::parse(name).ok_or_else(|| format!("unknown account: {name}"))
}

#[tauri::command]
pub fn auth_status() -> Vec<AccountStatus> {
    [Account::Broadcaster, Account::Bot]
        .into_iter()
        .map(|acc| {
            let data = twitch_auth::store::load(acc);
            match data {
                Some(d) => AccountStatus {
                    account: acc.as_str().to_string(),
                    logged_in: true,
                    user_login: d.user_login.clone(),
                    scopes: d.scopes.split_whitespace().map(String::from).collect(),
                    expires_at: d.expires_at,
                    stale: d.stale(REFRESH_MARGIN_MS),
                },
                None => AccountStatus {
                    account: acc.as_str().to_string(),
                    logged_in: false,
                    user_login: String::new(),
                    scopes: vec![],
                    expires_at: 0,
                    stale: false,
                },
            }
        })
        .collect()
}

/// Start a device-flow login for an account; returns the code to show.
#[tauri::command]
pub fn auth_login(
    account: String,
    state: State<'_, AuthState>,
) -> Result<serde_json::Value, String> {
    let acc = account_of(&account)?;
    let ch = twitch_auth::begin_login(acc).map_err(|e| e.to_string())?;
    state
        .challenges
        .lock()
        .unwrap()
        .insert(account.clone(), ch.clone());
    Ok(json!({
        "user_code": ch.user_code,
        "verification_uri": ch.verification_uri,
    }))
}

/// Poll an in-flight login. Frontend calls this on an interval.
#[tauri::command]
pub fn auth_poll(
    account: String,
    state: State<'_, AuthState>,
) -> Result<serde_json::Value, String> {
    let acc = account_of(&account)?;
    let ch = state
        .challenges
        .lock()
        .unwrap()
        .get(&account)
        .cloned()
        .ok_or_else(|| "no login in progress".to_string())?;
    match twitch_auth::poll_login(acc, &ch).map_err(|e| e.to_string())? {
        PollOutcome::Success(data) => {
            state.challenges.lock().unwrap().remove(&account);
            Ok(json!({ "status": "ok", "user_login": data.user_login }))
        }
        PollOutcome::Pending => Ok(json!({ "status": "pending" })),
        PollOutcome::Expired => {
            state.challenges.lock().unwrap().remove(&account);
            Ok(json!({ "status": "expired" }))
        }
    }
}

#[tauri::command]
pub fn auth_logout(account: String) -> Result<(), String> {
    let acc = account_of(&account)?;
    let path = twitch_auth::store::paths::token_file(acc.as_str());
    if path.exists() {
        std::fs::remove_file(&path).map_err(|e| e.to_string())?;
    }
    Ok(())
}
