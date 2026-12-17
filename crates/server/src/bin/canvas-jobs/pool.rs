//! Multi-process pool supervisor matching `Delayed::Pool` (inst-jobs 3.3.2).
//!
//! Owns the exclusive flock on `delayed_jobs_pool.pid`, unlocks orphaned local
//! jobs on startup and worker exits, runs the periodic auditor and abandoned-job
//! cleanup on schedule, supervises one OS worker process per configured slot
//! (plus optional `parent_process` work-queue server), and handles `SIGQUIT`
//! graceful drain vs `SIGTERM`/`SIGINT` immediate shutdown and `slow_exit_timeout`
//! escalation.

use std::env;
use std::fs::{self, File};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use canvas_jobs::{health_check, periodic, queue, worker};
use tokio::signal::unix::{SignalKind, signal};

use super::Result;
use super::pools::{self, PoolConfig, WorkQueueMode};

struct WorkerSlot {
    group_index: usize,
    also_rust_queue: bool,
    child: Child,
}

pub async fn run_pool(
    pid_dir: &Path,
    config_path: Option<&Path>,
    ready_file: Option<&Path>,
    local: bool,
) -> Result<()> {
    pools::bootstrap_env_from_database_yml(local)?;
    let cfg = PoolConfig::load(config_path, local)?;
    let app = canvas_server::boot().await?;
    let now_fn = crate::clock(app.test_mode);
    let env = worker::Env {
        pool: app.db.default_pool(),
        flags: &app.flags,
        local: app.test_mode,
        now: &now_fn,
    };
    let hostname = worker::hostname();
    let pool_pid = std::process::id();

    fs::create_dir_all(pid_dir)?;
    let pid_path = pid_dir.join("delayed_jobs_pool.pid");
    let mut pid_file = File::options()
        .create(true)
        .truncate(false)
        .write(true)
        .open(&pid_path)?;
    pid_file
        .try_lock()
        .map_err(|_| format!("Delayed jobs running, pool PID file locked: {}", pid_path.display()))?;
    pid_file.set_len(0)?;
    writeln!(pid_file, "{pool_pid}")?;
    pid_file.flush()?;

    let mut sig_quit = signal(SignalKind::quit())?;
    let mut sig_term = signal(SignalKind::terminate())?;
    let mut sig_int = signal(SignalKind::interrupt())?;

    if !cfg.disable_automatic_orphan_unlocking {
        match queue::unlock_orphaned_jobs(&env, &hostname, None, |pid| {
            worker::process_running(pid as i32)
        })
        .await
        {
            Ok(n) if n > 0 => eprintln!("Unlocked {n} orphaned jobs"),
            Ok(_) => {}
            Err(e) => eprintln!("unlock_orphaned_jobs: {e}"),
        }
    }

    if !cfg.disable_periodic_jobs
        && let Err(e) = periodic::audit(&env).await
    {
        eprintln!("periodic audit: {e}");
    }

    let mut work_queue_child = if cfg.work_queue == WorkQueueMode::ParentProcess {
        let sock = cfg.parent_process.socket_path(&pools::canvas_root());
        if sock.exists() {
            let _ = fs::remove_file(&sock);
        }
        let child = spawn_work_queue(config_path, pool_pid)?;
        // Wait briefly for socket creation
        for _ in 0..50 {
            if sock.exists() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        Some(child)
    } else {
        None
    };

    let has_explicit_rust_queue = cfg
        .workers
        .iter()
        .any(|g| g.queue == queue::RUST_QUEUE && g.workers > 0);
    let mut slots: Vec<WorkerSlot> = Vec::new();
    for (group_index, group) in cfg.workers.iter().enumerate() {
        for _ in 0..group.workers {
            let also_rust_queue = !has_explicit_rust_queue && slots.is_empty();
            let child = spawn_worker(config_path, group_index, also_rust_queue, pool_pid)?;
            slots.push(WorkerSlot {
                group_index,
                also_rust_queue,
                child,
            });
        }
    }

    if let Some(rf) = ready_file {
        let _ = fs::write(rf, format!("ready {pool_pid}\n"));
    }

    let audit_interval = Duration::from_secs(
        env::var("CANVAS_JOBS_AUDIT_INTERVAL_SECS")
            .ok()
            .and_then(|s| s.parse().ok())
            .unwrap_or(15 * 60),
    );
    let abandoned_interval = Duration::from_secs(
        env::var("CANVAS_JOBS_ABANDONED_INTERVAL_SECS")
            .ok()
            .and_then(|s| s.parse().ok())
            .unwrap_or(60 * 60),
    );
    let mut last_audit = Instant::now();
    let mut last_abandoned = Instant::now();
    let graceful;

    loop {
        // Reap and respawn exited workers
        for slot in &mut slots {
            match slot.child.try_wait() {
                Ok(Some(status)) => {
                    let exited_pid = slot.child.id();
                    eprintln!("child exited: {exited_pid} ({status}), restarting");
                    if !cfg.disable_automatic_orphan_unlocking {
                        match queue::unlock_orphaned_jobs(&env, &hostname, Some(exited_pid), |_| false).await {
                            Ok(n) if n > 0 => eprintln!("Unlocked {n} orphaned jobs for {exited_pid}"),
                            Ok(_) => {}
                            Err(e) => eprintln!("unlock_orphaned_jobs({exited_pid}): {e}"),
                        }
                    }
                    match spawn_worker(config_path, slot.group_index, slot.also_rust_queue, pool_pid) {
                        Ok(new_child) => slot.child = new_child,
                        Err(e) => eprintln!("respawn worker failed: {e}"),
                    }
                }
                Ok(None) => {}
                Err(e) => eprintln!("wait worker {}: {e}", slot.child.id()),
            }
        }

        if let Some(ref mut wq) = work_queue_child
            && let Ok(Some(status)) = wq.try_wait()
        {
            eprintln!("work queue exited ({status}), restarting");
            if let Ok(new_wq) = spawn_work_queue(config_path, pool_pid) {
                *wq = new_wq;
            }
        }

        if !cfg.disable_periodic_jobs && last_audit.elapsed() >= audit_interval {
            if let Err(e) = periodic::audit(&env).await {
                eprintln!("periodic audit: {e}");
            }
            last_audit = Instant::now();
        }

        if !cfg.disable_abandoned_job_cleanup
            && cfg.health_check != pools::HealthCheckConfig::None
            && last_abandoned.elapsed() >= abandoned_interval
        {
            match health_check::reschedule_abandoned_jobs(&env, &cfg.health_check).await {
                Ok(n) if n > 0 => eprintln!("Rescheduled {n} abandoned jobs"),
                Ok(_) => {}
                Err(e) => eprintln!("abandoned job cleanup: {e}"),
            }
            last_abandoned = Instant::now();
        }

        tokio::select! {
            _ = sig_quit.recv() => {
                graceful = true;
                break;
            }
            _ = sig_term.recv() => {
                graceful = false;
                break;
            }
            _ = sig_int.recv() => {
                graceful = false;
                break;
            }
            _ = tokio::time::sleep(Duration::from_millis(100)) => {}
        }
    }

    let mut children: Vec<Child> = slots.into_iter().map(|s| s.child).collect();
    if let Some(wq) = work_queue_child {
        children.push(wq);
    }

    stop_children(&mut children, graceful, cfg.kill_workers_on_exit, cfg.slow_exit_timeout).await;

    // Keep pid_file contents intact on unlock (matching Delayed::Daemon), so
    // `status` can inspect `-pid` if kill_workers_on_exit=false left draining workers.
    drop(pid_file);
    Ok(())
}

async fn stop_children(
    children: &mut Vec<Child>,
    graceful: bool,
    kill_workers_on_exit: bool,
    slow_exit_timeout: Duration,
) {
    let first_sig = if graceful { worker::SIGQUIT } else { worker::SIGTERM };
    if !kill_workers_on_exit {
        signal_all(children, first_sig);
        return;
    }

    wait_and_signal(children, first_sig, slow_exit_timeout).await;
    if graceful && !children.is_empty() {
        wait_and_signal(children, worker::SIGTERM, Duration::from_secs(2)).await;
    }
    if !children.is_empty() {
        signal_all(children, worker::SIGKILL);
        for child in children.iter_mut() {
            let _ = child.wait();
        }
        children.clear();
    }
}

async fn wait_and_signal(children: &mut Vec<Child>, sig: i32, timeout: Duration) {
    let deadline = Instant::now() + timeout;
    loop {
        signal_all(children, sig);
        reap_exited(children);
        if children.is_empty() || Instant::now() >= deadline {
            break;
        }
        tokio::time::sleep(Duration::from_millis(200)).await;
    }
}

fn signal_all(children: &[Child], sig: i32) {
    for child in children {
        let _ = worker::send_signal(child.id() as i32, sig);
    }
}

fn reap_exited(children: &mut Vec<Child>) {
    children.retain_mut(|child| !matches!(child.try_wait(), Ok(Some(_))));
}

fn spawn_worker(
    config_path: Option<&Path>,
    group_index: usize,
    also_rust_queue: bool,
    parent_pid: u32,
) -> Result<Child> {
    let exe = env::current_exe()?;
    let mut cmd = Command::new(exe);
    if let Some(cfg) = config_path {
        cmd.arg("--config").arg(cfg);
    }
    cmd.arg("__worker")
        .arg("--group")
        .arg(group_index.to_string());
    if also_rust_queue {
        cmd.arg("--also-rust-queue");
    }
    // Inherit process group (PGID == pool_pid) so `kill(-pool_pid, 0)` detects draining workers.
    cmd.env("CANVAS_JOBS_PARENT_PID", parent_pid.to_string())
        .stdin(Stdio::null())
        .stdout(Stdio::inherit())
        .stderr(Stdio::inherit());
    Ok(cmd.spawn()?)
}

fn spawn_work_queue(config_path: Option<&Path>, parent_pid: u32) -> Result<Child> {
    let exe = env::current_exe()?;
    let mut cmd = Command::new(exe);
    if let Some(cfg) = config_path {
        cmd.arg("--config").arg(cfg);
    }
    cmd.arg("__work_queue")
        .env("CANVAS_JOBS_PARENT_PID", parent_pid.to_string())
        .stdin(Stdio::null())
        .stdout(Stdio::inherit())
        .stderr(Stdio::inherit());
    Ok(cmd.spawn()?)
}

/// Helper to read pool PID from `<pid_dir>/delayed_jobs_pool.pid`.
pub fn read_pid(pid_dir: &Path) -> Option<i32> {
    let path: PathBuf = pid_dir.join("delayed_jobs_pool.pid");
    let raw = fs::read_to_string(path).ok()?;
    let pid: i32 = raw.trim().parse().ok()?;
    (pid > 0).then_some(pid)
}
