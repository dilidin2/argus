//! Bot process discovery, start and stop. Linux-only (procfs + setsid).
//!
//! Lifecycle contract: Argus owns the fleet. Every bot is a child process in
//! its own session, forked by a thread that lives as long as Argus, and the
//! kernel signals it with SIGINT when Argus dies. Closing the GUI therefore
//! closes the bots, and a crash takes them down too.
use std::fs;
use std::process::{Child, Command, Stdio};
use std::sync::mpsc;
use std::time::Duration;

use serde::Serialize;

use crate::config;
#[cfg(unix)]
use std::os::unix::process::CommandExt;

/// Grace period for a graceful shutdown before the force kill, per bot.
const SHUTDOWN_GRACE: Duration = Duration::from_secs(10);
/// How long `start_bot` waits for the spawner thread to answer.
const SPAWN_TIMEOUT: Duration = Duration::from_secs(10);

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
        // would otherwise be misreported as running. In "pid (comm) state",
        // rp is the closing paren of comm and rp + 1 is the separating space,
        // so the state char sits at rp + 2.
        if let Ok(stat) = fs::read_to_string(entry.path().join("stat"))
            && let Some(rp) = stat.rfind(')')
            && stat.get(rp + 2..rp + 3) == Some("Z")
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

/// Start a bot as a child of Argus. Captures stdout+stderr into the
/// Argus-managed log file unless the bot defines its own log_path.
///
/// The fork happens on the spawner thread (see [`spawner`]), never on the
/// calling thread.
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
    let log_path = log_dir.join(format!("{}.log", bot.name));

    let has_bot_token = twitch_auth::store::load(twitch_auth::Account::Bot).is_some();
    let (reply_tx, reply_rx) = mpsc::channel();
    spawner()
        .send(SpawnJob {
            binary,
            args: resolve_launch_args(bot, has_bot_token),
            log_path,
            reply: reply_tx,
        })
        .map_err(|_| "the bot spawner thread is gone".to_string())?;

    reply_rx
        .recv_timeout(SPAWN_TIMEOUT)
        .map_err(|_| "the bot spawner thread did not answer".to_string())?
}

/// A bot start request, handed to the spawner thread.
struct SpawnJob {
    binary: std::path::PathBuf,
    args: Vec<String>,
    log_path: std::path::PathBuf,
    reply: mpsc::Sender<Result<u32, String>>,
}

/// The single thread that forks the bots.
///
/// `PR_SET_PDEATHSIG` is tied to the *thread* that forked the child, and
/// Tauri runs every command on a pooled thread that exits as soon as the
/// command returns. A bot forked there would be signalled a millisecond after
/// birth. One thread that lives as long as the process makes the kernel
/// guarantee real: when Argus dies, every bot gets SIGINT.
fn spawner() -> &'static mpsc::Sender<SpawnJob> {
    static SPAWNER: std::sync::OnceLock<mpsc::Sender<SpawnJob>> = std::sync::OnceLock::new();
    SPAWNER.get_or_init(|| {
        let (tx, rx) = mpsc::channel::<SpawnJob>();
        std::thread::Builder::new()
            .name("bot-spawner".into())
            .spawn(move || {
                // The loop owns the receiver and ends only when the last
                // sender is dropped, which is at process exit.
                for job in rx {
                    let result = spawn_bot(&job);
                    let _ = job.reply.send(result);
                }
            })
            .expect("could not start the bot spawner thread");
        tx
    })
}

/// Forks and execs one bot. Runs on the spawner thread only.
fn spawn_bot(job: &SpawnJob) -> Result<u32, String> {
    let log_file = fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(&job.log_path)
        .map_err(|e| format!("cannot open log {}: {e}", job.log_path.display()))?;
    let log_err = log_file
        .try_clone()
        .map_err(|e| format!("cannot clone the log handle: {e}"))?;

    let mut cmd = Command::new(&job.binary);
    cmd.args(&job.args)
        .stdin(Stdio::null())
        .stdout(Stdio::from(log_file))
        .stderr(Stdio::from(log_err));

    // SAFETY: the closure runs after fork, before exec, in the child only.
    // Linux-only, like the rest of this module (procfs, setsid, prctl).
    #[cfg(unix)]
    unsafe {
        cmd.pre_exec(|| {
            // Own session, so the bot's pid is its process group id and
            // `kill(-pgid)` reaches the services it spawned in turn
            // (logos -> nemo-speech, phonema -> zonos3-server).
            if libc::setsid() == -1 {
                return Err(std::io::Error::last_os_error());
            }
            // The kernel sends SIGINT when Argus dies, crash or SIGKILL
            // included: the fleet cannot outlive its supervisor.
            if libc::prctl(
                libc::PR_SET_PDEATHSIG,
                libc::SIGINT as libc::c_ulong,
                0,
                0,
                0,
            ) == -1
            {
                return Err(std::io::Error::last_os_error());
            }
            Ok(())
        });
    }

    let child: Child = cmd.spawn().map_err(|e| format!("spawn failed: {e}"))?;
    let pid = child.id();
    // The reaper thread collects the exit status; dropping the handle does
    // not kill or reap the bot.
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

/// Stop a bot and everything it spawned.
///
/// Bots run child services (logos -> nemo-speech, phonema -> zonos3-server).
/// Signalling only the bot orphans them to systemd and they leak: the bots
/// only shut their children down on SIGINT (their `ctrl_c` handler), so a
/// SIGTERM kills the bot before that cleanup ever runs. Every bot is a
/// session leader (setsid at fork), so signalling the group takes the bot
/// and its children in one call. The tree snapshot stays as a backstop for
/// anything that escaped the group.
pub fn stop_bot(cfg: &config::FleetConfig, name: &str) -> Result<Vec<u32>, String> {
    let bot = cfg
        .bots
        .iter()
        .find(|b| b.name == name)
        .ok_or_else(|| format!("unknown bot: {name}"))?;
    let names = vec![bot.binary.clone()];
    let procs = scan_processes(&names);
    let pids: Vec<u32> = procs.iter().map(|(pid, _, _)| *pid).collect();
    if pids.is_empty() {
        return Err(format!("{name} was not running"));
    }

    // Snapshot the full tree while the bots are alive: once they exit, their
    // children are reparented and can no longer be found by walking PPid
    // links.
    let mut tree: Vec<u32> = Vec::new();
    for &pid in &pids {
        tree.push(pid);
        tree.extend(descendants_of(pid));
    }
    tree.sort_unstable();
    tree.dedup();

    // Graceful: SIGINT drives each bot's ctrl_c shutdown, which stops its
    // child services itself.
    for &pid in &pids {
        signal_group(pid, libc::SIGINT);
    }

    wait_gone(&pids, &tree, SHUTDOWN_GRACE);

    // Guarantee: force-kill anything still alive so nothing is orphaned.
    force_kill(&pids, &tree);
    Ok(pids)
}

/// Stop every running bot, fleet-wide.
///
/// Signals all groups first and waits once for the whole fleet: stopping the
/// bots one by one would multiply the grace period by the number of bots and
/// leave the GUI frozen for tens of seconds.
pub fn stop_all_bots(cfg: &config::FleetConfig) -> Vec<u32> {
    let mut groups: Vec<u32> = Vec::new();
    let mut tree: Vec<u32> = Vec::new();
    for bot in &cfg.bots {
        let names = vec![bot.binary.clone()];
        for (pid, _, _) in scan_processes(&names) {
            if groups.contains(&pid) {
                continue;
            }
            groups.push(pid);
            tree.extend(descendants_of(pid));
        }
    }
    if groups.is_empty() {
        return Vec::new();
    }
    tree.sort_unstable();
    tree.dedup();

    for &pid in &groups {
        signal_group(pid, libc::SIGINT);
    }
    wait_gone(&groups, &tree, SHUTDOWN_GRACE);
    force_kill(&groups, &tree);
    groups
}

/// Signal a whole process group. Bots are session leaders, so their pid is
/// their process group id and a negative pid addresses the group.
fn signal_group(pid: u32, sig: libc::c_int) {
    // SAFETY: kill(2) with a negative pid signals that process group.
    unsafe {
        libc::kill(-(pid as i32), sig);
    }
}

/// Sleep until every listed pid is gone, or `grace` runs out.
fn wait_gone(groups: &[u32], tree: &[u32], grace: Duration) {
    let tick = Duration::from_millis(100);
    let mut waited = Duration::from_millis(0);
    let alive = || groups.iter().chain(tree.iter()).any(|&p| pid_running(p));
    while waited < grace && alive() {
        std::thread::sleep(tick);
        waited += tick;
    }
}

/// Force-kill what survived the graceful window: the groups, then any
/// remaining pid from the tree snapshot.
fn force_kill(groups: &[u32], tree: &[u32]) {
    for &pid in groups {
        if pid_running(pid) {
            signal_group(pid, libc::SIGKILL);
        }
    }
    for &pid in tree {
        if pid_running(pid) && !groups.contains(&pid) {
            // SAFETY: kill(2) on a pid observed alive just above.
            unsafe {
                libc::kill(pid as i32, libc::SIGKILL);
            }
        }
    }
}

/// Descendant PIDs of `root`, found by walking PPid links in /proc.
fn descendants_of(root: u32) -> Vec<u32> {
    let mut children: std::collections::HashMap<u32, Vec<u32>> = std::collections::HashMap::new();
    if let Ok(entries) = fs::read_dir("/proc") {
        for entry in entries.flatten() {
            let Ok(pid) = entry.file_name().to_string_lossy().parse::<u32>() else {
                continue;
            };
            let Ok(status) = fs::read_to_string(entry.path().join("status")) else {
                continue;
            };
            let Some(ppid) = status
                .lines()
                .find(|l| l.starts_with("PPid:"))
                .and_then(|l| l.split_whitespace().nth(1))
                .and_then(|v| v.parse::<u32>().ok())
            else {
                continue;
            };
            children.entry(ppid).or_default().push(pid);
        }
    }
    let mut out = Vec::new();
    let mut stack = children.get(&root).cloned().unwrap_or_default();
    while let Some(pid) = stack.pop() {
        out.push(pid);
        if let Some(kids) = children.get(&pid) {
            stack.extend(kids.iter().copied());
        }
    }
    out
}

/// True if `pid` exists and is not a zombie. A zombie is already dead (the
/// reaper reaps it) and SIGKILL on it would be a no-op, so we treat it as
/// gone. In "pid (comm) state" the state char is at rp + 2.
fn pid_running(pid: u32) -> bool {
    let Ok(stat) = fs::read_to_string(format!("/proc/{pid}/stat")) else {
        return false;
    };
    match stat.rfind(')') {
        Some(rp) => stat.get(rp + 2..rp + 3) != Some("Z"),
        None => false,
    }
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
        assert!(procs.iter().all(|(_, _, cmd)| !cmd.contains("echo keryx")));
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

    /// A fake bot that spawns a child service and then waits, mimicking
    /// logos/phonema spawning nemo-speech/zonos3-server as a child.
    fn spawn_fake_bot(name: &str) -> (config::FleetConfig, std::path::PathBuf, u32) {
        let dir = std::env::temp_dir().join(format!("argus_stop_test_{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let script = dir.join(format!("{name}.sh"));
        // `tail -f /dev/null` blocks forever like sleep but keeps comm="tail"
        // so it cannot collide with the reaper test's comm="sleep" matching.
        std::fs::write(
            &script,
            "#!/bin/sh\ntail -f /dev/null & tail -f /dev/null\n",
        )
        .unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mut perms = std::fs::metadata(&script).unwrap().permissions();
            perms.set_mode(0o755);
            std::fs::set_permissions(&script, perms).unwrap();
        }
        let cfg = config::FleetConfig {
            bots: vec![config::BotConfig {
                name: name.into(),
                binary: script.to_string_lossy().into_owned(),
                channel: String::new(),
                log_path: None,
                args: vec![],
                use_bot_account: false,
                help: Vec::new(),
            }],
        };
        let pid = start_bot(&cfg, name).expect("start fake bot");
        (cfg, dir, pid)
    }

    #[test]
    fn descendants_of_finds_child_processes() {
        let mut child = Command::new("/bin/sh")
            .args(["-c", "tail -f /dev/null & tail -f /dev/null"])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .expect("spawn sh");
        let pid = child.id();
        std::thread::sleep(Duration::from_millis(300));
        let desc = descendants_of(pid);
        assert!(desc.len() >= 2, "expected the sh children, got {desc:?}");
        for &p in std::iter::once(&pid).chain(desc.iter()) {
            let _ = Command::new("kill")
                .args(["-KILL", &p.to_string()])
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status();
        }
        let _ = child.wait();
    }

    #[test]
    fn stop_bot_kills_child_services() {
        let (cfg, dir, bot_pid) = spawn_fake_bot("stopbot_child_test");
        std::thread::sleep(Duration::from_millis(300));

        let children = descendants_of(bot_pid);
        assert!(!children.is_empty(), "fake bot should have a child service");

        stop_bot(&cfg, "stopbot_child_test").expect("stop fake bot");
        std::thread::sleep(Duration::from_millis(200));

        assert!(!pid_running(bot_pid), "bot should be gone after stop");
        for &p in &children {
            assert!(!pid_running(p), "child service {p} must not be orphaned");
        }

        let _ = std::fs::remove_dir_all(&dir);
        let _ = std::fs::remove_file(config::captured_log_dir().join("stopbot_child_test.log"));
    }

    fn sleeper(name: &str) -> config::BotConfig {
        config::BotConfig {
            name: name.into(),
            binary: "/bin/sleep".into(),
            channel: String::new(),
            log_path: None,
            args: vec!["60".into()],
            use_bot_account: false,
            help: Vec::new(),
        }
    }

    /// (pgrp, session) from `/proc/<pid>/stat`: after `comm` come state,
    /// ppid, pgrp, session.
    fn group_and_session(pid: u32) -> (u32, u32) {
        let stat = fs::read_to_string(format!("/proc/{pid}/stat")).expect("stat");
        let rp = stat.rfind(')').expect("paren");
        let rest: Vec<&str> = stat[rp + 1..].split_whitespace().collect();
        (
            rest[2].parse().expect("pgrp"),
            rest[3].parse().expect("session"),
        )
    }

    #[test]
    fn spawned_bot_leads_its_own_session() {
        // setsid at fork is what makes `kill(-pgid)` reach the bot and the
        // services it spawns. Without it the signal would hit Argus' own
        // group.
        let cfg = config::FleetConfig {
            bots: vec![sleeper("session_leader")],
        };
        let pid = start_bot(&cfg, "session_leader").expect("start");
        std::thread::sleep(Duration::from_millis(300));

        let (pgrp, session) = group_and_session(pid);
        assert_eq!(pgrp, pid, "the bot must lead its own process group");
        assert_eq!(session, pid, "the bot must lead its own session");

        stop_bot(&cfg, "session_leader").expect("stop");
        let _ = std::fs::remove_file(config::captured_log_dir().join("session_leader.log"));
    }

    /// A fake bot script that blocks forever, so two bots can run side by
    /// side without sharing a binary (start_bot refuses a second instance of
    /// the same binary).
    fn fake_bot_cfg(name: &str, dir: &std::path::Path) -> config::BotConfig {
        let script = dir.join(format!("{name}.sh"));
        std::fs::write(&script, "#!/bin/sh\ntail -f /dev/null\n").unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mut perms = std::fs::metadata(&script).unwrap().permissions();
            perms.set_mode(0o755);
            std::fs::set_permissions(&script, perms).unwrap();
        }
        config::BotConfig {
            name: name.into(),
            binary: script.to_string_lossy().into_owned(),
            channel: String::new(),
            log_path: None,
            args: vec![],
            use_bot_account: false,
            help: Vec::new(),
        }
    }

    #[test]
    fn stop_all_bots_stops_the_whole_fleet() {
        let dir = std::env::temp_dir().join(format!("argus_fleet_test_{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let cfg = config::FleetConfig {
            bots: vec![fake_bot_cfg("fleet_a", &dir), fake_bot_cfg("fleet_b", &dir)],
        };
        let a = start_bot(&cfg, "fleet_a").expect("start a");
        let b = start_bot(&cfg, "fleet_b").expect("start b");
        std::thread::sleep(Duration::from_millis(300));

        let stopped = stop_all_bots(&cfg);
        assert!(
            stopped.contains(&a) && stopped.contains(&b),
            "both must be reported"
        );
        std::thread::sleep(Duration::from_millis(200));
        assert!(!pid_running(a), "fleet_a must be gone");
        assert!(!pid_running(b), "fleet_b must be gone");

        let _ = std::fs::remove_dir_all(&dir);
        for name in ["fleet_a", "fleet_b"] {
            let _ = std::fs::remove_file(config::captured_log_dir().join(format!("{name}.log")));
        }
    }
}
