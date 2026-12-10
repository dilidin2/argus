//! Bot process discovery, start and stop. Linux-only (procfs + setsid).
use std::fs;
use std::process::{Child, Command, Stdio};
use std::time::Duration;

use serde::Serialize;

use crate::config;
#[cfg(unix)]
use std::os::unix::process::CommandExt;

#[derive(Debug, Clone, Serialize)]
pub struct BotStatus {
    pub name: String,
    pub channel: String,
    pub running: bool,
    pub pid: Option<u32>,
    pub binary: String,
    /// True when the binary path exists / resolves.
    pub installed: bool,
    /// User-facing "how to use" steps (from fleet.json).
    pub help: Vec<String>,
    /// Whether argus launches this bot with `--bot` (bot account when the
    /// fleet store holds a bot token).
    pub use_bot_account: bool,
    /// False for bots whose binary does not implement (or need) `--bot`;
    /// the GUI hides the toggle and argus never passes the flag.
    pub supports_bot_account: bool,
}

/// Bots whose binary does not implement the `--bot` flag, or does not need
/// it: phonema parses argv[1] as its config path (a stray `--bot` breaks
/// startup), melos picks the bot account internally via
/// `preferred_chat_account`, logos and keryx ignore CLI args. Keep in sync
/// when a new bot is added to the fleet.
const NO_BOT_ACCOUNT: &[&str] = &["phonema", "logos", "melos", "keryx"];

pub fn bot_account_supported(name: &str) -> bool {
    !NO_BOT_ACCOUNT.contains(&name)
}

/// Scan /proc and return (pid, name) for every process whose comm or cmdline
/// matches one of the given executable basenames.
fn scan_processes(names: &[String]) -> Vec<(u32, String, String)> {
    let mut out = Vec::new();
    let Ok(entries) = fs::read_dir("/proc") else {
        return out;
    };
    for entry in entries.flatten() {
        let Some(pid) = entry.file_name().to_string_lossy().parse::<u32>().ok() else {
            continue;
        };
        let comm = fs::read_to_string(entry.path().join("comm")).unwrap_or_default();
        let comm = comm.trim().to_string();
        let cmdline = fs::read_to_string(entry.path().join("cmdline"))
            .unwrap_or_default()
            .replace('\0', " ")
            .trim()
            .to_string();
        // Skip zombies: a detached bot that exited lingers as a zombie and
        // would otherwise be misreported as running.
        if let Ok(stat) = fs::read_to_string(entry.path().join("stat"))
            && let Some(rp) = stat.rfind(')')
            && stat[rp + 1..].starts_with('Z')
        {
            continue;
        }
        for name in names {
            let base = std::path::Path::new(name)
                .file_name()
                .map(|s| s.to_string_lossy().into_owned())
                .unwrap_or_else(|| name.clone());
            // Match on the executable name (comm) or on the full binary
            // path in cmdline. A bare substring match on the name would
            // false-positive on unrelated processes mentioning it (e.g.
            // "keryx_test_server.py" for the bot "keryx").
            if comm == base || cmdline.contains(name) {
                out.push((pid, comm, cmdline));
                break;
            }
        }
    }
    out
}

pub fn list_fleet(cfg: &config::FleetConfig) -> Vec<BotStatus> {
    let names: Vec<String> = cfg.bots.iter().map(|b| b.binary.clone()).collect();
    let procs = scan_processes(&names);

    cfg.bots
        .iter()
        .map(|b| {
            let base = std::path::Path::new(&b.binary)
                .file_name()
                .map(|s| s.to_string_lossy().into_owned())
                .unwrap_or_else(|| b.name.clone());
            let match_pid = procs
                .iter()
                .find(|(_, comm, cmdline)| *comm == base || cmdline.contains(&b.binary))
                .map(|(pid, _, _)| *pid);
            BotStatus {
                name: b.name.clone(),
                channel: b.channel.clone(),
                running: match_pid.is_some(),
                pid: match_pid,
                binary: b.binary.clone(),
                installed: resolve_binary(&b.binary).is_some(),
                help: b.help.clone(),
                use_bot_account: b.use_bot_account,
                supports_bot_account: bot_account_supported(&b.name),
            }
        })
        .collect()
}

fn resolve_binary(binary: &str) -> Option<std::path::PathBuf> {
    let expanded = expand_tilde(binary);
    let p = std::path::Path::new(&expanded);
    if p.is_absolute() {
        if p.is_file() {
            return Some(p.to_path_buf());
        }
        return None;
    }
    // resolve via PATH
    if let Ok(path) = std::env::var("PATH") {
        for dir in path.split(':') {
            let cand = std::path::Path::new(dir).join(p);
            if cand.is_file() {
                return Some(cand);
            }
        }
    }
    None
}

fn expand_tilde(s: &str) -> String {
    if let Some(rest) = s.strip_prefix("~/")
        && let Some(home) = dirs::home_dir()
    {
        return home.join(rest).to_string_lossy().into_owned();
    }
    s.to_string()
}

/// Resolve the CLI args for a bot start. When `use_bot_account` is set and
/// the fleet store holds a bot token, add `--bot` (lexis runs as the bot
/// account only when one is logged in; fleets without a bot account run it
/// as the broadcaster). An explicit `--bot` in `args` always wins.
fn resolve_launch_args(bot: &config::BotConfig, has_bot_token: bool) -> Vec<String> {
    let mut args = bot.args.clone();
    if bot.use_bot_account
        && has_bot_token
        && bot_account_supported(&bot.name)
        && !args.iter().any(|a| a == "--bot")
    {
        args.push("--bot".into());
    }
    args
}

/// Start a bot detached (new session). Captures stdout+stderr into the
/// Argus-managed log file unless the bot defines its own log_path.
pub fn start_bot(cfg: &config::FleetConfig, name: &str) -> Result<u32, String> {
    let bot = cfg
        .bots
        .iter()
        .find(|b| b.name == name)
        .ok_or_else(|| format!("unknown bot: {name}"))?;

    // already running?
    let names: Vec<String> = vec![bot.binary.clone()];
    if !scan_processes(&names).is_empty() {
        return Err(format!("{name} is already running"));
    }

    let binary =
        resolve_binary(&bot.binary).ok_or_else(|| format!("binary not found: {}", bot.binary))?;

    // log target: captured stdout log
    let log_dir = config::captured_log_dir();
    fs::create_dir_all(&log_dir).map_err(|e| e.to_string())?;
    let log_file = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(log_dir.join(format!("{}.log", bot.name)))
        .map_err(|e| e.to_string())?;
    let log_err = log_file.try_clone().map_err(|e| e.to_string())?;

    let mut cmd = Command::new(&binary);
    let has_bot_token = twitch_auth::store::load(twitch_auth::Account::Bot).is_some();
    cmd.args(resolve_launch_args(bot, has_bot_token))
        .stdin(Stdio::null())
        .stdout(Stdio::from(log_file))
        .stderr(Stdio::from(log_err));

    // Detach into a new session so the bot survives Argus exiting.
    #[cfg(unix)]
    {
        // SAFETY: closure runs after fork, before exec, in the child only.
        unsafe {
            cmd.pre_exec(|| {
                if libc::setsid() == -1 {
                    return Err(std::io::Error::last_os_error());
                }
                Ok(())
            });
        }
    }

    let child: Child = cmd.spawn().map_err(|e| format!("spawn failed: {e}"))?;
    let pid = child.id();
    // The bot is detached (setsid) and independent; we do not wait on it.
    // Dropping the Child handle does not kill or reap it.
    drop(child);
    Ok(pid)
}

/// Reap exited children so stopped bots do not linger as zombies under argus.
pub fn start_reaper() {
    std::thread::spawn(|| {
        loop {
            let mut status = 0;
            // SAFETY: waitpid(-1, ...) on our own children; status is a valid out param.
            let pid = unsafe { libc::waitpid(-1, &mut status, libc::WNOHANG) };
            if pid > 0 {
                continue;
            }
            std::thread::sleep(Duration::from_secs(2));
        }
    });
}

/// Stop a bot by sending SIGTERM to its process(es).
pub fn stop_bot(cfg: &config::FleetConfig, name: &str) -> Result<Vec<u32>, String> {
    let bot = cfg
        .bots
        .iter()
        .find(|b| b.name == name)
        .ok_or_else(|| format!("unknown bot: {name}"))?;
    let names = vec![bot.binary.clone()];
    let procs = scan_processes(&names);
    let pids: Vec<u32> = procs.iter().map(|(pid, _, _)| *pid).collect();
    for pid in &pids {
        let _ = Command::new("kill")
            .args(["-TERM", &pid.to_string()])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
    }
    // Give it a moment, then report what is still alive.
    std::thread::sleep(Duration::from_millis(300));
    let still = scan_processes(&names);
    if !still.is_empty() && pids.is_empty() {
        return Err(format!("{name} was not running"));
    }
    Ok(pids)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn zombie_children() -> Vec<u32> {
        let Ok(entries) = fs::read_dir("/proc") else {
            return Vec::new();
        };
        let me = std::process::id().to_string();
        let mut out = Vec::new();
        for entry in entries.flatten() {
            let pid = entry.file_name().to_string_lossy().to_string();
            let Ok(stat) = fs::read_to_string(entry.path().join("stat")) else {
                continue;
            };
            // stat format: pid (comm) state ppid ...
            let Some(rp) = stat.rfind(')') else { continue };
            let rest: Vec<&str> = stat[rp + 1..].split_whitespace().collect();
            if rest.first() == Some(&"Z")
                && rest.get(1) == Some(&me.as_str())
                && let Ok(p) = pid.parse()
            {
                out.push(p);
            }
        }
        out
    }

    #[test]
    fn reaper_cleans_exited_children() {
        start_reaper();
        let cfg = config::FleetConfig {
            bots: vec![config::BotConfig {
                name: "sleeper".into(),
                binary: "/bin/sleep".into(),
                channel: String::new(),
                log_path: None,
                args: vec!["1".into()],
                use_bot_account: false,
                help: Vec::new(),
            }],
        };
        let _pid = start_bot(&cfg, "sleeper").expect("start");
        std::thread::sleep(Duration::from_secs(5));
        assert!(
            zombie_children().is_empty(),
            "zombies left: {:?}",
            zombie_children()
        );
        let _ = std::fs::remove_file(config::captured_log_dir().join("sleeper.log"));
    }

    fn bot_cfg(args: Vec<String>, use_bot_account: bool) -> config::BotConfig {
        config::BotConfig {
            name: "x".into(),
            binary: "/bin/true".into(),
            channel: String::new(),
            log_path: None,
            args,
            use_bot_account,
            help: Vec::new(),
        }
    }

    #[test]
    fn unsupported_bots_never_get_the_bot_flag() {
        for name in NO_BOT_ACCOUNT {
            let mut b = bot_cfg(vec![], true);
            b.name = (*name).into();
            assert!(
                !resolve_launch_args(&b, true).iter().any(|a| a == "--bot"),
                "{name} must never receive --bot"
            );
        }
        let mut b = bot_cfg(vec![], true);
        b.name = "kairos".into();
        assert!(resolve_launch_args(&b, true).contains(&"--bot".to_string()));
    }

    #[test]
    fn cmdline_substring_does_not_match() {
        // A process whose cmdline merely mentions a bot name (like the old
        // keryx test server) must not be reported as that bot running.
        let _ = Command::new("/bin/bash")
            .args(["-c", "echo keryx; :"])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn();
        std::thread::sleep(Duration::from_millis(300));
        let procs = scan_processes(&["/nonexistent/keryx".to_string()]);
        assert!(procs
            .iter()
            .all(|(_, _, cmd)| !cmd.contains("echo keryx")));
    }

    #[test]
    fn launch_args_add_bot_only_with_token() {
        assert_eq!(resolve_launch_args(&bot_cfg(vec![], true), true), ["--bot"]);
        assert_eq!(
            resolve_launch_args(&bot_cfg(vec![], true), false),
            Vec::<String>::new()
        );
        assert_eq!(
            resolve_launch_args(&bot_cfg(vec![], false), true),
            Vec::<String>::new()
        );
        // explicit --bot in args is never duplicated
        assert_eq!(
            resolve_launch_args(&bot_cfg(vec!["--bot".into()], true), true),
            ["--bot"]
        );
    }
}
