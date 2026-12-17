//! Standalone job worker CLI & daemon with operational parity to Rails'
//! `script/delayed_job` (`Delayed::CLI` + `Delayed::Daemon` + `Delayed::Pool`)
//! plus direct queue operations (`audit`, `drain`, `unlock-orphans`,
//! `cleanup-abandoned`, `list`, `counts`, `hold`, `unhold`, `destroy`, `requeue`).

#[path = "canvas-jobs/child.rs"]
mod child;
#[path = "canvas-jobs/pool.rs"]
mod pool;
#[path = "canvas-jobs/pools.rs"]
mod pools;

use std::env;
use std::fs::{self, File};
use std::io::{BufRead, BufReader, Seek, SeekFrom};
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use canvas_jobs::health_check;
use canvas_jobs::periodic;
use canvas_jobs::queue::{self, BulkAction, JobFlavor, RUST_QUEUE};
use canvas_jobs::work_queue;
use canvas_jobs::worker;

type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum StopMode {
    Graceful,
    Prejudice,
    ExtremePrejudice,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum DaemonState {
    Running(i32),
    Draining(i32),
    Stopped,
}

fn main() {
    match run_cli() {
        Ok(code) => std::process::exit(code),
        Err(e) => {
            eprintln!("canvas-jobs: {e}");
            std::process::exit(1);
        }
    }
}

fn run_cli() -> Result<i32> {
    let mut pid_dir = pools::canvas_root().join("tmp/pids");
    let mut config: Option<PathBuf> = None;
    let mut tail_logs = true;
    let mut stop_mode = StopMode::Graceful;
    let mut command: Option<String> = None;
    let mut rest: Vec<String> = Vec::new();
    let mut group_index: usize = 0;
    let mut also_rust_queue = false;
    let mut ready_file: Option<PathBuf> = None;

    let mut args = env::args().skip(1);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "-c" | "--config" => {
                config = Some(PathBuf::from(args.next().ok_or("missing config file")?));
            }
            "-p" | "--pid" => {
                pid_dir = PathBuf::from(args.next().ok_or("missing PID directory")?);
            }
            "--no-tail" => tail_logs = false,
            "--with-prejudice" => {
                if stop_mode == StopMode::Graceful {
                    stop_mode = StopMode::Prejudice;
                }
            }
            "--with-extreme-prejudice" => {
                stop_mode = StopMode::ExtremePrejudice;
            }
            "--group" => {
                group_index = args.next().ok_or("missing --group")?.parse()?;
            }
            "--also-rust-queue" => also_rust_queue = true,
            "--ready-file" => {
                ready_file = Some(PathBuf::from(args.next().ok_or("missing --ready-file")?));
            }
            "-h" | "--help" => {
                print_help();
                return Ok(0);
            }
            _ if command.is_none() && !arg.starts_with('-') => {
                command = Some(arg);
            }
            _ => rest.push(arg),
        }
    }

    let Some(cmd) = command else {
        print_help();
        return Ok(0);
    };

    let local = env::var("CANVAS_TEST_SERVER_MODE").as_deref() == Ok("1")
        || matches!(
            env::var("RAILS_ENV").as_deref(),
            Ok("test" | "development")
        );

    match cmd.as_str() {
        "status" => Ok(cmd_status(&pid_dir, true)),
        "stop" => Ok(cmd_stop(&pid_dir, stop_mode)),
        "start" => cmd_start(&pid_dir, config.as_deref(), local),
        "restart" => {
            let _ = cmd_stop(&pid_dir, stop_mode);
            cmd_start(&pid_dir, config.as_deref(), local)
        }
        "run" => {
            let cfg = pools::PoolConfig::load(config.as_deref(), local)?;
            let tail_handle = if tail_logs {
                let log_path = pools::resolve_logfile(&cfg, &pid_dir);
                Some(spawn_log_tailer(log_path))
            } else {
                None
            };
            let rt = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()?;
            let res = rt.block_on(pool::run_pool(&pid_dir, config.as_deref(), None, local));
            drop(tail_handle);
            res?;
            Ok(0)
        }
        "__pool" => {
            let rt = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()?;
            rt.block_on(pool::run_pool(
                &pid_dir,
                config.as_deref(),
                ready_file.as_deref(),
                local,
            ))?;
            Ok(0)
        }
        "__worker" => {
            let rt = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()?;
            rt.block_on(child::run_worker_child(
                config.as_deref(),
                group_index,
                also_rust_queue,
                local,
            ))?;
            Ok(0)
        }
        "__work_queue" => {
            let rt = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()?;
            rt.block_on(run_work_queue_child(config.as_deref(), local))?;
            Ok(0)
        }
        "audit" | "drain" | "unlock-orphans" | "cleanup-abandoned" | "list" | "counts" | "hold"
        | "unhold" | "destroy" | "requeue" => {
            let rt = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()?;
            rt.block_on(run_ops_command(&cmd, &rest, config.as_deref(), local))
        }
        other => Err(format!("Unknown command: {other:?}").into()),
    }
}

fn print_help() {
    println!(
        "\
Usage: canvas-jobs <command> <options>

Where <command> is one of:
  start              start the jobs daemon
  stop               stop the jobs daemon
  run                start and run in the foreground
  restart            stop and then start the jobs daemon
  status             show daemon status
  audit              ensure all periodic singleton jobs are scheduled
  drain              drain due jobs in configured worker pools and exit
  unlock-orphans     reschedule jobs locked by dead local worker PIDs
  cleanup-abandoned  reschedule abandoned jobs using configured health_check
  list               list jobs by flavor (current|future|failed|strand|tag|running)
  counts             show job or tag counts
  hold               put unlocked jobs on hold (IDs or --flavor)
  unhold             release held jobs (IDs or --flavor)
  destroy            delete unlocked/held/failed jobs (IDs or --flavor)
  requeue            requeue failed jobs by failed_jobs ID

<options>
  -c, --config PATH             Use alternate config file (default config/delayed_jobs.yml)
  -p, --pid DIR                 Use alternate folder for PID files (default tmp/pids)
      --no-tail                 Don't tail the logs (only affects non-daemon mode)
      --with-prejudice          When stopping, interrupt jobs in progress instead of draining
      --with-extreme-prejudice  When stopping, immediately kill jobs in progress
  -h, --help                    Show this message"
    );
}

/// Wall clock, or `CANVAS_TEST_NOW` (RFC 3339) frozen in test mode.
pub(crate) fn clock(test_mode: bool) -> impl Fn() -> canvas_jobs::chrono::NaiveDateTime + Send + Sync {
    let frozen = test_mode
        .then(|| env::var("CANVAS_TEST_NOW").ok())
        .flatten()
        .and_then(|s| canvas_jobs::chrono::DateTime::parse_from_rfc3339(&s).ok())
        .map(|dt| dt.naive_utc());
    move || frozen.unwrap_or_else(|| canvas_jobs::chrono::Utc::now().naive_utc())
}

fn daemon_state(pid_dir: &Path) -> DaemonState {
    let Some(pid) = pool::read_pid(pid_dir) else {
        return DaemonState::Stopped;
    };
    if worker::process_running(pid) {
        DaemonState::Running(pid)
    } else if worker::process_running(-pid) {
        DaemonState::Draining(pid)
    } else {
        DaemonState::Stopped
    }
}

fn cmd_status(pid_dir: &Path, print_stopped: bool) -> i32 {
    match daemon_state(pid_dir) {
        DaemonState::Running(pid) => {
            println!("Delayed jobs running, pool PID: {pid}");
            0
        }
        DaemonState::Draining(pid) => {
            println!("Delayed jobs draining, pool PID: {pid}");
            0
        }
        DaemonState::Stopped => {
            if print_stopped {
                println!("No delayed jobs pool running");
            }
            1
        }
    }
}

fn cmd_stop(pid_dir: &Path, mode: StopMode) -> i32 {
    let state = daemon_state(pid_dir);
    let kill = mode != StopMode::Graceful;
    let target_pid = match state {
        DaemonState::Running(pid) => Some((pid, false)),
        DaemonState::Draining(pid) if kill => Some((pid, true)),
        _ => None,
    };
    let Some((pid, already_draining)) = target_pid else {
        let _ = cmd_status(pid_dir, true);
        return 0;
    };
    println!("Stopping pool {pid}...");
    match mode {
        StopMode::Graceful => {
            let _ = worker::send_signal(pid, worker::SIGQUIT);
        }
        StopMode::Prejudice => {
            let sig_target = if already_draining { -pid } else { pid };
            let _ = worker::send_signal(sig_target, worker::SIGTERM);
        }
        StopMode::ExtremePrejudice => {
            // Immediately kill the entire process group (pool + all workers)
            let _ = worker::send_signal(-pid, worker::SIGKILL);
            let _ = worker::send_signal(pid, worker::SIGKILL);
        }
    }
    loop {
        let cur = daemon_state(pid_dir);
        if kill {
            if cur == DaemonState::Stopped {
                break;
            }
        } else if !matches!(cur, DaemonState::Running(_)) {
            break;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    0
}

fn cmd_start(pid_dir: &Path, config_path: Option<&Path>, local: bool) -> Result<i32> {
    if let DaemonState::Running(pid) = daemon_state(pid_dir) {
        println!("Delayed jobs running, pool PID: {pid}");
        return Ok(1);
    }
    let cfg = pools::PoolConfig::load(config_path, local)?;
    fs::create_dir_all(pid_dir)?;
    let log_path = pools::resolve_logfile(&cfg, pid_dir);
    let log_out = File::options().create(true).append(true).open(&log_path)?;
    let log_err = log_out.try_clone()?;

    let ready_path = pid_dir.join(format!(".ready.{}", std::process::id()));
    let _ = fs::remove_file(&ready_path);

    let exe = env::current_exe()?;
    let mut spawn = Command::new(exe);
    if let Some(c) = config_path {
        spawn.arg("--config").arg(c);
    }
    spawn
        .arg("--pid")
        .arg(pid_dir)
        .arg("--ready-file")
        .arg(&ready_path)
        .arg("__pool")
        .process_group(0)
        .stdin(Stdio::null())
        .stdout(log_out)
        .stderr(log_err);

    println!("Daemonizing...");
    let mut child = spawn.spawn()?;
    let deadline = Instant::now() + Duration::from_secs(30);
    let mut ready = false;
    while Instant::now() < deadline {
        if let Ok(content) = fs::read_to_string(&ready_path)
            && content.trim().starts_with("ready")
        {
            ready = true;
            break;
        }
        if let Ok(Some(status)) = child.try_wait() {
            let _ = fs::remove_file(&ready_path);
            return Err(format!("worker startup failed ({status})").into());
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    let _ = fs::remove_file(&ready_path);
    if !ready {
        return Err("worker startup timed out waiting for pool readiness".into());
    }
    println!("started {}", child.id());
    Ok(0)
}

async fn run_work_queue_child(config_path: Option<&Path>, local: bool) -> Result<()> {
    pools::bootstrap_env_from_database_yml(local)?;
    let cfg = pools::PoolConfig::load(config_path, local)?;
    let app = canvas_server::boot().await?;
    let now_fn = clock(app.test_mode);
    let env = worker::Env {
        pool: app.db.default_pool(),
        flags: &app.flags,
        local: app.test_mode,
        now: &now_fn,
    };
    let sock = cfg.parent_process.socket_path(&pools::canvas_root());
    let expected_ppid: Option<u32> = env::var("CANVAS_JOBS_PARENT_PID")
        .ok()
        .and_then(|s| s.parse().ok());
    work_queue::run_server(&env, &cfg, &sock, expected_ppid).await?;
    Ok(())
}

async fn run_ops_command(
    cmd: &str,
    args: &[String],
    config_path: Option<&Path>,
    local: bool,
) -> Result<i32> {
    pools::bootstrap_env_from_database_yml(local)?;
    let cfg = pools::PoolConfig::load(config_path, local)?;
    let app = canvas_server::boot().await?;
    let now_fn = clock(app.test_mode);
    let env = worker::Env {
        pool: app.db.default_pool(),
        flags: &app.flags,
        local: app.test_mode,
        now: &now_fn,
    };
    let now = env.now();

    match cmd {
        "audit" => {
            periodic::audit(&env).await?;
            Ok(0)
        }
        "drain" => {
            let name = format!("{}:{}", worker::hostname(), std::process::id());
            let mut total = 0usize;
            for g in &cfg.workers {
                while worker::run_in_pool(&env, &name, &g.queue, g.min_priority, g.max_priority)
                    .await?
                {
                    total += 1;
                }
            }
            if !cfg.workers.iter().any(|g| g.queue == RUST_QUEUE) {
                while worker::run_in_pool(
                    &env,
                    &name,
                    RUST_QUEUE,
                    queue::priority::MIN,
                    queue::priority::MAX,
                )
                .await?
                {
                    total += 1;
                }
            }
            println!("{total}");
            Ok(0)
        }
        "unlock-orphans" => {
            let mut host = worker::hostname();
            let mut pid: Option<u32> = None;
            let mut i = 0;
            while i < args.len() {
                match args[i].as_str() {
                    "--host" => {
                        i += 1;
                        host = args.get(i).ok_or("missing --host")?.clone();
                    }
                    "--pid" => {
                        i += 1;
                        pid = Some(args.get(i).ok_or("missing --pid")?.parse()?);
                    }
                    other => return Err(format!("unknown option {other}").into()),
                }
                i += 1;
            }
            let n = queue::unlock_orphaned_jobs(&env, &host, pid, |p| {
                worker::process_running(p as i32)
            })
            .await?;
            println!("{n}");
            Ok(0)
        }
        "cleanup-abandoned" => {
            let n = health_check::reschedule_abandoned_jobs(&env, &cfg.health_check).await?;
            println!("{n}");
            Ok(0)
        }
        "list" => {
            let (flavor_str, query, limit, offset) = parse_query_args(args, "current")?;
            let flavor = JobFlavor::parse(&flavor_str)?;
            let rows =
                queue::list_jobs(env.pool, flavor, limit, offset, query.as_deref(), now).await?;
            println!("{}", canvas_jobs::serde_json::to_string_pretty(&rows)?);
            Ok(0)
        }
        "counts" => {
            let (flavor_str, query, limit, offset) = parse_query_args(args, "current")?;
            if flavor_str == "tags" || flavor_str == "all-tags" {
                let rows = queue::tag_counts(
                    env.pool,
                    flavor_str == "tags",
                    limit,
                    offset,
                    now,
                )
                .await?;
                let json: Vec<_> = rows
                    .into_iter()
                    .map(|(tag, count)| canvas_jobs::serde_json::json!({ "tag": tag, "count": count }))
                    .collect();
                println!("{}", canvas_jobs::serde_json::to_string_pretty(&json)?);
            } else {
                let flavor = JobFlavor::parse(&flavor_str)?;
                let count = queue::jobs_count(env.pool, flavor, query.as_deref(), now).await?;
                println!("{count}");
            }
            Ok(0)
        }
        "hold" | "unhold" | "destroy" => {
            let action = match cmd {
                "hold" => BulkAction::Hold,
                "unhold" => BulkAction::Unhold,
                _ => BulkAction::Destroy,
            };
            let mut ids: Vec<i64> = Vec::new();
            let mut flavor: Option<JobFlavor> = None;
            let mut query: Option<String> = None;
            let mut i = 0;
            while i < args.len() {
                match args[i].as_str() {
                    "--flavor" => {
                        i += 1;
                        let f = args.get(i).ok_or("missing --flavor")?;
                        flavor = Some(JobFlavor::parse(f)?);
                    }
                    "--query" => {
                        i += 1;
                        query = Some(args.get(i).ok_or("missing --query")?.clone());
                    }
                    other => ids.push(other.parse()?),
                }
                i += 1;
            }
            let id_slice = (!ids.is_empty()).then_some(ids.as_slice());
            let affected =
                queue::bulk_update(env.pool, action, id_slice, flavor, query.as_deref(), now)
                    .await?;
            println!("{affected}");
            Ok(0)
        }
        "requeue" => {
            let mut requeued = Vec::new();
            for a in args {
                let fid: i64 = a.parse()?;
                if let Some(new_id) = queue::requeue_failed(env.pool, fid, now).await? {
                    requeued.push(new_id);
                }
            }
            println!("{}", canvas_jobs::serde_json::to_string(&requeued)?);
            Ok(0)
        }
        _ => unreachable!(),
    }
}

fn parse_query_args(
    args: &[String],
    default_flavor: &str,
) -> Result<(String, Option<String>, i64, i64)> {
    let mut flavor = default_flavor.to_string();
    let mut query: Option<String> = None;
    let mut limit: i64 = 100;
    let mut offset: i64 = 0;
    let mut i = 0;
    let mut got_flavor = false;
    while i < args.len() {
        match args[i].as_str() {
            "--query" | "-q" => {
                i += 1;
                query = Some(args.get(i).ok_or("missing --query")?.clone());
            }
            "--limit" | "-l" => {
                i += 1;
                limit = args.get(i).ok_or("missing --limit")?.parse()?;
            }
            "--offset" | "-o" => {
                i += 1;
                offset = args.get(i).ok_or("missing --offset")?.parse()?;
            }
            other if !other.starts_with('-') && !got_flavor => {
                flavor = other.to_string();
                got_flavor = true;
            }
            other => return Err(format!("unknown argument {other}").into()),
        }
        i += 1;
    }
    Ok((flavor, query, limit, offset))
}

fn spawn_log_tailer(path: PathBuf) -> std::thread::JoinHandle<()> {
    std::thread::spawn(move || {
        let mut pos = fs::metadata(&path).map(|m| m.len()).unwrap_or(0);
        loop {
            if let Ok(mut f) = File::open(&path) {
                let len = f.metadata().map(|m| m.len()).unwrap_or(0);
                if len < pos {
                    pos = 0;
                }
                if len > pos && f.seek(SeekFrom::Start(pos)).is_ok() {
                    let mut reader = BufReader::new(f);
                    let mut line = String::new();
                    while let Ok(n) = reader.read_line(&mut line) {
                        if n == 0 {
                            break;
                        }
                        print!("{line}");
                        pos += n as u64;
                        line.clear();
                    }
                }
            }
            std::thread::sleep(Duration::from_millis(250));
        }
    })
}
