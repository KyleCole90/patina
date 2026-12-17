//! Parent-process centralized work queue matching
//! `Delayed::WorkQueue::ParentProcess::{Server,Client}` (inst-jobs 3.3.2).
//!
//! Batches `get_and_lock_next_available` queries across waiting workers in the
//! same `(queue, min_priority, max_priority)` group, prefetches up to
//! `(fetch_batch_size * workers) - waiting` extra jobs under
//! `prefetch:{hostname}`, transfers locks via `transfer_lock!`, applies idle
//! `forced_latency`, unlocks timed-out prefetched jobs, periodically clears
//! orphaned prefetched jobs, and unlocks all prefetched jobs on shutdown.

use std::collections::{HashMap, VecDeque};
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use chrono::{NaiveDateTime, TimeDelta};
use serde::{Deserialize, Serialize};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::{UnixListener, UnixStream};
use tokio::sync::watch;

use crate::config::{PoolConfig, WorkerGroup};
use crate::queue::{self, RUST_QUEUE};
use crate::worker::{self, Env, InterruptMode};

#[derive(Debug, Clone, Serialize, Deserialize)]
struct WorkRequest {
    worker_name: String,
    queue: String,
    min_priority: i32,
    max_priority: i32,
    workers: usize,
    fetch_batch_size: usize,
    select_random_from_batch: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct WorkResponse {
    job_id: Option<i64>,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct GroupKey {
    queue: String,
    min_priority: i32,
    max_priority: i32,
}

struct WaitingClient {
    conn_id: u64,
    worker_name: String,
    queue: String,
    min_priority: i32,
    max_priority: i32,
    workers: usize,
    fetch_batch_size: usize,
    select_random_from_batch: bool,
    reply: tokio::sync::oneshot::Sender<Option<i64>>,
}

struct ConnState {
    working: bool,
}

enum ServerMsg {
    Connected(u64),
    Request(WaitingClient),
    Disconnected(u64),
}

/// Run the parent-process work queue Unix socket server until signaled or
/// parent process exits.
pub async fn run_server(
    env: &Env<'_>,
    cfg: &PoolConfig,
    socket_path: &Path,
    expected_ppid: Option<u32>,
) -> Result<(), String> {
    if let Some(parent) = socket_path.parent() {
        fs::create_dir_all(parent).map_err(|e| format!("create socket dir: {e}"))?;
    }
    if socket_path.exists() {
        let _ = fs::remove_file(socket_path);
    }
    let listener = UnixListener::bind(socket_path)
        .map_err(|e| format!("bind {}: {e}", socket_path.display()))?;
    let _ = fs::set_permissions(socket_path, fs::Permissions::from_mode(0o600));

    let (msg_tx, mut msg_rx) = tokio::sync::mpsc::unbounded_channel::<ServerMsg>();
    let (stop_tx, stop_rx) = watch::channel(false);

    // Accept loop in background task
    let accept_tx = msg_tx.clone();
    let mut accept_stop = stop_rx.clone();
    let accept_task = tokio::spawn(async move {
        let mut next_id: u64 = 1;
        loop {
            tokio::select! {
                _ = accept_stop.changed() => break,
                accepted = listener.accept() => {
                    let Ok((stream, _)) = accepted else { break };
                    let conn_id = next_id;
                    next_id += 1;
                    let _ = accept_tx.send(ServerMsg::Connected(conn_id));
                    let tx = accept_tx.clone();
                    let mut cstop = accept_stop.clone();
                    tokio::spawn(async move {
                        handle_client_conn(conn_id, stream, tx, &mut cstop).await;
                    });
                }
            }
        }
    });

    let prefetch_owner = format!("prefetch:{}", worker::hostname());
    let mut conns: HashMap<u64, ConnState> = HashMap::new();
    let mut waiting: HashMap<GroupKey, Vec<WaitingClient>> = HashMap::new();
    let mut prefetched: HashMap<GroupKey, VecDeque<(i64, NaiveDateTime)>> = HashMap::new();

    let prefetch_timeout =
        TimeDelta::milliseconds((cfg.parent_process.prefetched_jobs_timeout * 1000.0) as i64);
    let forced_latency_delta = TimeDelta::milliseconds(
        ((cfg.sleep_delay + cfg.sleep_delay_stagger * 2.0) * 1000.0) as i64,
    );
    let poll_step = Duration::from_secs_f64(cfg.sleep_delay.clamp(0.05, 2.0));
    let mut last_orphan_purge = Instant::now();

    let (sig_tx, mut sig_rx) = watch::channel(false);
    tokio::spawn(async move {
        async fn recv_opt(s: &mut Option<tokio::signal::unix::Signal>) {
            match s {
                Some(sig) => {
                    sig.recv().await;
                }
                None => std::future::pending::<()>().await,
            }
        }
        let mut q = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::quit()).ok();
        let mut t = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate()).ok();
        let mut i = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::interrupt()).ok();
        tokio::select! {
            _ = recv_opt(&mut q) => {}
            _ = recv_opt(&mut t) => {}
            _ = recv_opt(&mut i) => {}
        }
        let _ = sig_tx.send(true);
    });

    loop {
        if *sig_rx.borrow() || expected_ppid.is_some_and(|pp| std::os::unix::process::parent_id() != pp) {
            break;
        }

        // Drain all currently queued client messages before checking for work
        while let Ok(msg) = msg_rx.try_recv() {
            apply_server_msg(msg, &mut conns, &mut waiting);
        }

        let has_waiting = waiting.values().any(|w| !w.is_empty());
        if has_waiting {
            let all_idle = !conns.is_empty() && conns.values().all(|c| !c.working);
            let forced_latency = if all_idle && forced_latency_delta > TimeDelta::zero() {
                Some(forced_latency_delta)
            } else {
                None
            };
            check_for_work(
                env,
                &prefetch_owner,
                forced_latency,
                &mut conns,
                &mut waiting,
                &mut prefetched,
            )
            .await;
        }

        // Unlock timed-out prefetched jobs
        let now = env.now();
        for jobs in prefetched.values_mut() {
            if jobs.front().is_some_and(|(_, locked_at)| *locked_at < now - prefetch_timeout) {
                let ids: Vec<i64> = jobs.drain(..).map(|(id, _)| id).collect();
                let _ = queue::unlock_ids(env.pool, &ids).await;
            }
        }

        if last_orphan_purge.elapsed() >= Duration::from_secs(15 * 60) {
            let _ = queue::unlock_orphaned_prefetched_jobs(
                env.pool,
                cfg.parent_process.prefetched_jobs_timeout,
                now,
            )
            .await;
            last_orphan_purge = Instant::now();
        }

        tokio::select! {
            _ = sig_rx.changed() => break,
            msg = msg_rx.recv() => {
                if let Some(m) = msg {
                    apply_server_msg(m, &mut conns, &mut waiting);
                } else {
                    break;
                }
            }
            _ = tokio::time::sleep(poll_step.min(Duration::from_millis(200))) => {}
        }
    }

    let _ = stop_tx.send(true);
    let _ = stop_rx.borrow();
    accept_task.abort();

    // Unlock all remaining prefetched jobs on exit (matching Server#unlock_all_prefetched_jobs)
    let mut all_ids = Vec::new();
    for jobs in prefetched.values_mut() {
        all_ids.extend(jobs.drain(..).map(|(id, _)| id));
    }
    if !all_ids.is_empty() {
        let _ = queue::unlock_ids(env.pool, &all_ids).await;
    }
    let _ = fs::remove_file(socket_path);
    Ok(())
}

fn apply_server_msg(
    msg: ServerMsg,
    conns: &mut HashMap<u64, ConnState>,
    waiting: &mut HashMap<GroupKey, Vec<WaitingClient>>,
) {
    match msg {
        ServerMsg::Connected(id) => {
            conns.insert(id, ConnState { working: false });
        }
        ServerMsg::Request(req) => {
            if let Some(st) = conns.get_mut(&req.conn_id) {
                st.working = false;
            }
            let key = GroupKey {
                queue: req.queue.clone(),
                min_priority: req.min_priority,
                max_priority: req.max_priority,
            };
            waiting.entry(key).or_default().push(req);
        }
        ServerMsg::Disconnected(id) => {
            conns.remove(&id);
            for list in waiting.values_mut() {
                list.retain(|w| w.conn_id != id);
            }
        }
    }
}

async fn check_for_work(
    env: &Env<'_>,
    prefetch_owner: &str,
    forced_latency: Option<TimeDelta>,
    conns: &mut HashMap<u64, ConnState>,
    waiting: &mut HashMap<GroupKey, Vec<WaitingClient>>,
    prefetched: &mut HashMap<GroupKey, VecDeque<(i64, NaiveDateTime)>>,
) {
    let keys: Vec<GroupKey> = waiting.keys().cloned().collect();
    for key in keys {
        let Some(workers) = waiting.get_mut(&key) else {
            continue;
        };
        if workers.is_empty() {
            continue;
        }
        let pre = prefetched.entry(key.clone()).or_default();
        let now = env.now();

        // 1. Hand out already-prefetched jobs via transfer_lock!
        while !pre.is_empty() && !workers.is_empty() {
            let (job_id, _) = pre.pop_front().unwrap();
            let client = workers.remove(0);
            match queue::transfer_lock(env.pool, job_id, prefetch_owner, &client.worker_name, now).await {
                Ok(true) => {
                    if let Some(st) = conns.get_mut(&client.conn_id) {
                        st.working = true;
                    }
                    if client.reply.send(Some(job_id)).is_err() {
                        let _ = queue::unlock_ids(env.pool, &[job_id]).await;
                    }
                }
                _ => {
                    workers.insert(0, client);
                }
            }
        }

        if workers.is_empty() {
            continue;
        }

        // 2. Claim a batch for remaining waiting workers + prefetch extras
        let group_workers = workers[0].workers.max(1);
        let fetch_batch_size = workers[0].fetch_batch_size.max(1);
        let select_random = workers[0].select_random_from_batch;
        let recipients: Vec<String> = workers.iter().map(|w| w.worker_name.clone()).collect();
        let name_refs: Vec<&str> = recipients.iter().map(String::as_str).collect();
        let prefetch_count = (fetch_batch_size * group_workers).saturating_sub(name_refs.len());

        let claimed = match queue::claim_batch(
            env.pool,
            &name_refs,
            &key.queue,
            key.min_priority,
            key.max_priority,
            now,
            key.queue != RUST_QUEUE,
            prefetch_count,
            Some(prefetch_owner),
            forced_latency,
            select_random,
            fetch_batch_size,
        )
        .await
        {
            Ok(rows) => rows,
            Err(e) => {
                tracing::error!("work_queue claim_batch: {e}");
                continue;
            }
        };

        for (owner, row) in claimed {
            if owner == prefetch_owner {
                pre.push_back((row.id, row.locked_at.unwrap_or(now)));
                continue;
            }
            if let Some(idx) = workers.iter().position(|w| w.worker_name == owner) {
                let client = workers.remove(idx);
                if let Some(st) = conns.get_mut(&client.conn_id) {
                    st.working = true;
                }
                if client.reply.send(Some(row.id)).is_err() {
                    let _ = queue::unlock_ids(env.pool, &[row.id]).await;
                }
            } else {
                let _ = queue::unlock_ids(env.pool, &[row.id]).await;
            }
        }
    }
}

async fn handle_client_conn(
    conn_id: u64,
    stream: UnixStream,
    tx: tokio::sync::mpsc::UnboundedSender<ServerMsg>,
    stop: &mut watch::Receiver<bool>,
) {
    let (read_half, mut write_half) = stream.into_split();
    let mut reader = BufReader::new(read_half);
    let mut line = String::new();

    loop {
        line.clear();
        let read_res = tokio::select! {
            _ = stop.changed() => break,
            r = reader.read_line(&mut line) => r,
        };
        let Ok(n) = read_res else { break };
        if n == 0 {
            break;
        }
        let Ok(req) = serde_json::from_str::<WorkRequest>(line.trim()) else {
            break;
        };
        let (reply_tx, reply_rx) = tokio::sync::oneshot::channel();
        if tx
            .send(ServerMsg::Request(WaitingClient {
                conn_id,
                worker_name: req.worker_name,
                queue: req.queue,
                min_priority: req.min_priority,
                max_priority: req.max_priority,
                workers: req.workers,
                fetch_batch_size: req.fetch_batch_size,
                select_random_from_batch: req.select_random_from_batch,
                reply: reply_tx,
            }))
            .is_err()
        {
            break;
        }
        let job_id = tokio::select! {
            _ = stop.changed() => break,
            res = reply_rx => match res {
                Ok(id) => id,
                Err(_) => break,
            }
        };
        let payload = format!(
            "{}\n",
            serde_json::to_string(&WorkResponse { job_id }).unwrap_or_else(|_| r#"{"job_id":null}"#.into())
        );
        if write_half.write_all(payload.as_bytes()).await.is_err() {
            break;
        }
    }
    let _ = tx.send(ServerMsg::Disconnected(conn_id));
}

/// Client used by child workers when `work_queue: parent_process` is configured.
pub struct ParentProcessClient {
    socket_path: PathBuf,
    connect_timeout: Duration,
    stream: Option<BufReader<UnixStream>>,
}

impl ParentProcessClient {
    pub fn new(socket_path: PathBuf, connect_timeout: Duration) -> Self {
        Self {
            socket_path,
            connect_timeout,
            stream: None,
        }
    }

    pub async fn close(&mut self) {
        self.stream = None;
    }

    pub async fn request_job(
        &mut self,
        worker_name: &str,
        group: &WorkerGroup,
        interrupt: &mut watch::Receiver<InterruptMode>,
    ) -> Result<Option<i64>, String> {
        if *interrupt.borrow() != InterruptMode::None {
            return Ok(None);
        }
        if self.stream.is_none() {
            let conn = tokio::time::timeout(
                self.connect_timeout,
                UnixStream::connect(&self.socket_path),
            )
            .await
            .map_err(|_| format!("connect timeout to {}", self.socket_path.display()))?
            .map_err(|e| format!("connect {}: {e}", self.socket_path.display()))?;
            self.stream = Some(BufReader::new(conn));
        }

        let req = WorkRequest {
            worker_name: worker_name.to_string(),
            queue: group.queue.clone(),
            min_priority: group.min_priority,
            max_priority: group.max_priority,
            workers: group.workers,
            fetch_batch_size: group.fetch_batch_size,
            select_random_from_batch: group.select_random_from_batch,
        };
        let line = format!(
            "{}\n",
            serde_json::to_string(&req).map_err(|e| e.to_string())?
        );

        let stream = self.stream.as_mut().unwrap();
        if let Err(e) = stream.get_mut().write_all(line.as_bytes()).await {
            self.stream = None;
            return Err(format!("work queue write: {e}"));
        }

        let mut resp_line = String::new();
        let read = tokio::select! {
            _ = interrupt.changed() => {
                self.stream = None;
                return Ok(None);
            }
            r = tokio::time::timeout(Duration::from_secs(2), stream.read_line(&mut resp_line)) => r,
        };
        match read {
            Ok(Ok(0)) => {
                self.stream = None;
                Ok(None)
            }
            Ok(Ok(_)) => {
                let resp: WorkResponse =
                    serde_json::from_str(resp_line.trim()).map_err(|e| e.to_string())?;
                Ok(resp.job_id)
            }
            Ok(Err(e)) => {
                self.stream = None;
                Err(format!("work queue read: {e}"))
            }
            Err(_) => {
                // Idle poll timeout: keep connection? Reconnect cleanly so server drops stale wait.
                self.stream = None;
                Ok(None)
            }
        }
    }
}
