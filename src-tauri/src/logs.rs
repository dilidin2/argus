//! Log reading: per-bot and merged.
use std::fs;
use std::io::{Read, Seek, SeekFrom};
use std::path::PathBuf;

use crate::config::{self, FleetConfig};

/// Resolve the effective log file for a bot: native log_path (with {date}
/// expansion and ~ expansion) or the Argus-captured stdout log.
fn log_file(cfg: &FleetConfig, name: &str) -> Option<PathBuf> {
    let bot = cfg.bots.iter().find(|b| b.name == name)?;
    if let Some(lp) = &bot.log_path {
        let expanded = expand(lp);
        let p = PathBuf::from(&expanded);
        if p.exists() {
            return Some(p);
        }
        return None;
    }
    let captured = config::captured_log_dir().join(format!("{name}.log"));
    captured.exists().then_some(captured)
}

fn expand(s: &str) -> String {
    let date = {
        use std::time::{SystemTime, UNIX_EPOCH};
        // Minimal YYYY-MM-DD from epoch seconds (UTC).
        let secs = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0);
        let days = secs / 86400;
        // Civil-from-days (Howard Hinnant algorithm), compact.
        let z = days + 719468;
        let era = z / 146097;
        let doe = z - era * 146097;
        let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
        let y = yoe + era * 400;
        let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
        let mp = (5 * doy + 2) / 153;
        let d = doy - (153 * mp + 2) / 5 + 1;
        let m = if mp < 10 { mp + 3 } else { mp - 9 };
        let y = if m <= 2 { y + 1 } else { y };
        format!("{y:04}-{m:02}-{d:02}")
    };
    let s = s.replace("{date}", &date);
    if let Some(rest) = s.strip_prefix("~/")
        && let Some(home) = dirs::home_dir()
    {
        return home.join(rest).to_string_lossy().into_owned();
    }
    s
}

/// Read the last `tail` lines of a file efficiently (seek from end).
fn tail_file(path: &PathBuf, tail: usize) -> String {
    let mut f = match fs::File::open(path) {
        Ok(f) => f,
        Err(_) => return String::new(),
    };
    // Read the whole file if small; otherwise seek a chunk from the end.
    const CHUNK: u64 = 256 * 1024;
    let size = f.metadata().map(|m| m.len()).unwrap_or(0);
    let mut buf: Vec<u8> = Vec::new();
    if size <= CHUNK {
        let _ = f.read_to_end(&mut buf);
    } else {
        f.seek(SeekFrom::End(-(CHUNK as i64))).ok();
        let _ = f.read_to_end(&mut buf);
    }
    let text = String::from_utf8_lossy(&buf);
    let lines: Vec<&str> = text.lines().collect();
    let start = lines.len().saturating_sub(tail);
    lines[start..].join("\n")
}

pub fn read_bot_log(cfg: &FleetConfig, name: &str, tail: usize) -> String {
    match log_file(cfg, name) {
        Some(p) => tail_file(&p, tail),
        None => format!("(no log file for {name} yet)"),
    }
}

/// Merged view: each bot's tail, prefixed with [name], concatenated.
pub fn read_merged_log(cfg: &FleetConfig, tail_per_bot: usize) -> String {
    let mut out = String::new();
    for bot in &cfg.bots {
        let body = match log_file(cfg, &bot.name) {
            Some(p) => tail_file(&p, tail_per_bot),
            None => String::new(),
        };
        if body.trim().is_empty() {
            continue;
        }
        for line in body.lines() {
            out.push_str(&format!("[{}] {}\n", bot.name, line));
        }
    }
    if out.is_empty() {
        return "(no logs yet)".into();
    }
    out
}
