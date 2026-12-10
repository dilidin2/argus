//! Read/write each bot's native config file as a generic JSON value.
use std::fs;
use std::path::{Path, PathBuf};

use serde_json::Value;

fn home() -> PathBuf {
    dirs::home_dir().unwrap_or_else(|| PathBuf::from("~"))
}

fn config_file(name: &str) -> Option<PathBuf> {
    let c = home().join(".config");
    let p = match name {
        "phonema" => c.join("phonema/config.toml"),
        "kairos" => c.join("kairos/bot_config.json"),
        "melos" => c.join("melos/config.json"),
        "logos" => c.join("logos/logos_config.yaml"),
        "lexis" => c.join("lexis/config.json"),
        "visema" => c.join("visema/config.yaml"),
        "keryx" => c.join("keryx/config.yaml"),
        _ => return None,
    };
    p.exists().then_some(p)
}

fn ext(p: &Path) -> String {
    p.extension()
        .and_then(|s| s.to_str())
        .unwrap_or("")
        .to_string()
}

pub fn read_config(name: &str) -> Result<Value, String> {
    let p = config_file(name).ok_or_else(|| "no config file for this bot".to_string())?;
    let raw = fs::read_to_string(&p).map_err(|e| e.to_string())?;
    let v: Value = match ext(&p).as_str() {
        "toml" => toml::from_str(&raw).map_err(|e| e.to_string())?,
        "yaml" | "yml" => serde_yaml::from_str(&raw).map_err(|e| e.to_string())?,
        _ => serde_json::from_str(&raw).map_err(|e| e.to_string())?,
    };
    Ok(v)
}

fn write_config(name: &str, v: &Value) -> Result<(), String> {
    let p = config_file(name).ok_or_else(|| "no config file for this bot".to_string())?;
    let text = match ext(&p).as_str() {
        "toml" => toml::to_string_pretty(v).map_err(|e| e.to_string())?,
        "yaml" | "yml" => serde_yaml::to_string(v).map_err(|e| e.to_string())?,
        _ => serde_json::to_string_pretty(v).map_err(|e| e.to_string())?,
    };
    fs::write(&p, text).map_err(|e| e.to_string())
}

/// Set a leaf at `path` (object keys only). Returns the updated config.
pub fn set_config(name: &str, path: &[String], value: Value) -> Result<Value, String> {
    let mut root = read_config(name)?;
    let mut cur = &mut root;
    for key in path {
        let obj = cur
            .as_object_mut()
            .ok_or_else(|| format!("not an object at {key}"))?;
        cur = obj.entry(key.clone()).or_insert(Value::Null);
    }
    *cur = value;
    write_config(name, &root)?;
    Ok(root)
}
