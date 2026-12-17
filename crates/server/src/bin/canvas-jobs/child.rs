//! Child worker OS process matching `Delayed::Worker` (inst-jobs 3.3.2).
//!
//! Runs with its own OS PID (`{hostname}:{pid}`), applies `RLIMIT_DATA`,
//! registers/deregisters `HealthCheck` (including Consul), recycles cleanly
//! between jobs when `worker_max_job_count` or `worker_memory_high_water` is
//! reached, detects parent exit, handles `SIGQUIT` graceful drain and
//! `SIGTERM`/`SIGINT` immediate job interruption, and clears locks on exit.

use std::env;
use std::path::Path;
use std::time::Duration;

use canvas_jobs::health_check::HealthCheck;
use canvas_jobs::queue::{self, RUST_QUEUE};
use canvas_jobs::work_queue::ParentProcessClient;
use canvas_jobs::worker::{self, InterruptMode, PoolClaimOptions};
use tokio::signal::unix::{SignalKind, signal};

use super::Result;
use super::pools::{self, PoolConfig, WorkQueueMode};

pub async fn run_worker_child(
    config_path: Option<&Path>,
    group_index: usize,
    also_rust_queue: bool,
    local: bool,
) -> Result<()> {
    pools::bootstrap_env_from_database_yml(local)?;
    let cfg = PoolConfig::load(config_path, local)?;
    let group = cfg
        .workers
        .get(group_index)
        .ok_or_else(|| format!("worker group index {group_index} out of range"))?
        .clone();

    worker::apply_memory_rlimit(group.worker_max_memory_usage);

    let app = canvas_server::boot().await?;
    let pid = std::process::id();
    let expected_ppid: Option<u32> = env::var("CANVAS_JOBS_PARENT_PID")
        .ok()
        .and_then(|s| s.parse().ok());
    let worker_name = format!("{}:{}", worker::hostname(), pid);
    let now_fn = crate::clock(app.test_mode);
    let env = worker::Env {
        pool: app.db.default_pool(),
        flags: &app.flags,
        local: app.test_mode,
        now: &now_fn,
    };

    let hc_cfg = canvas_jobs::health_check::munge_service_name_for_pool(
        env.pool,
        &cfg.health_check,
        group.shard,
    )
    .await;
    let hc = HealthCheck::new(hc_cfg, &worker_name, pid);
    if !hc.start().await? {
        return Err("Could not register health_check".into());
    }

    let (tx, mut rx) = tokio::sync::watch::channel(InterruptMode::None);
    let mut sig_quit = signal(SignalKind::quit())?;
    let mut sig_term = signal(SignalKind::terminate())?;
    let mut sig_int = signal(SignalKind::interrupt())?;
    tokio::spawn(async move {
        loop {
            tokio::select! {
                _ = sig_quit.recv() => {
                    if *tx.borrow() == InterruptMode::None {
                        let _ = tx.send(InterruptMode::Graceful);
                    }
                }
                _ = sig_term.recv() => {
                    let _ = tx.send(InterruptMode::Immediate);
                    break;
                }
                _ = sig_int.recv() => {
                    let _ = tx.send(InterruptMode::Immediate);
                    break;
                }
            }
        }
    });

    let mut pp_client = if cfg.work_queue == WorkQueueMode::ParentProcess {
        let sock = cfg.parent_process.socket_path(&pools::canvas_root());
        Some(ParentProcessClient::new(
            sock,
            Duration::from_secs_f64(cfg.parent_process.client_connect_timeout),
        ))
    } else {
        None
    };

    let claim_opts = PoolClaimOptions {
        min_priority: group.min_priority,
        max_priority: group.max_priority,
        select_random_from_batch: group.select_random_from_batch,
        fetch_batch_size: group.fetch_batch_size,
    };

    let mut job_count: usize = 0;
    let mut rng_state = u64::from(pid).wrapping_mul(6364136223846793005) ^ 0x9e37_79b9_7f4a_7c15;

    let run_result: Result<()> = async {
        while *rx.borrow() == InterruptMode::None && !parent_exited(expected_ppid) {
            let executed = if let Some(ref mut client) = pp_client {
                match client.request_job(&worker_name, &group, &mut rx).await {
                    Ok(Some(job_id)) => {
                        if let Some(row) = queue::find_row(env.pool, job_id).await? {
                            let registered = row.queue != RUST_QUEUE;
                            let count = worker::perform_claimed_interruptible(
                                &env,
                                &worker_name,
                                row,
                                registered,
                                &mut rx,
                            )
                            .await?;
                            Some(count)
                        } else {
                            None
                        }
                    }
                    Ok(None) => None,
                    Err(e) => {
                        eprintln!("work queue client: {e}");
                        None
                    }
                }
            } else {
                match worker::run_in_pool_interruptible(
                    &env,
                    &worker_name,
                    &group.queue,
                    claim_opts,
                    &mut rx,
                )
                .await
                {
                    Ok(res) => res,
                    Err(e) => {
                        eprintln!("claim or finish job: {e}");
                        None
                    }
                }
            };

            let executed = match executed {
                Some(n) => Some(n),
                None if also_rust_queue && *rx.borrow() == InterruptMode::None => {
                    match worker::run_in_pool_interruptible(
                        &env,
                        &worker_name,
                        RUST_QUEUE,
                        PoolClaimOptions::default(),
                        &mut rx,
                    )
                    .await
                    {
                        Ok(res) => res,
                        Err(e) => {
                            eprintln!("claim rust_queue job: {e}");
                            None
                        }
                    }
                }
                None => None,
            };

            if let Some(n) = executed {
                job_count += n;
                if group.worker_max_job_count > 0 && job_count >= group.worker_max_job_count {
                    eprintln!(
                        "Max job count of {} exceeded ({job_count}), recycling worker {worker_name}",
                        group.worker_max_job_count
                    );
                    break;
                }
                if group.worker_memory_high_water > 0 {
                    let mem_kb = worker::sample_memory_kb();
                    if mem_kb > group.worker_memory_high_water {
                        eprintln!(
                            "Memory usage of {mem_kb} KB exceeds high water of {} KB, recycling worker {worker_name}",
                            group.worker_memory_high_water
                        );
                        break;
                    }
                }
                continue;
            }

            // Idle sleep: sleep_delay + rand * sleep_delay_stagger (woken early by signals or parent death)
            rng_state = rng_state
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            let frac = ((rng_state >> 11) as f64) / ((1u64 << 53) as f64);
            let total_secs = (group.sleep_delay + frac * group.sleep_delay_stagger).max(0.05);
            let deadline = tokio::time::Instant::now() + Duration::from_secs_f64(total_secs);
            loop {
                if *rx.borrow() != InterruptMode::None || parent_exited(expected_ppid) {
                    break;
                }
                let now = tokio::time::Instant::now();
                if now >= deadline {
                    break;
                }
                let step = (deadline - now).min(Duration::from_millis(250));
                tokio::select! {
                    _ = rx.changed() => break,
                    _ = tokio::time::sleep(step) => {}
                }
            }
        }
        Ok(())
    }
    .await;

    // Unconditional cleanup! matching `Delayed::Worker#cleanup!`
    if let Some(mut client) = pp_client {
        client.close().await;
    }
    let _ = hc.stop().await;
    let _ = queue::clear_locks(env.pool, &worker_name).await;

    run_result
}

fn parent_exited(expected_ppid: Option<u32>) -> bool {
    expected_ppid.is_some_and(|ppid| std::os::unix::process::parent_id() != ppid)
}
