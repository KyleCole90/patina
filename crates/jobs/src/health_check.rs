//! Worker health checks (`Delayed::Worker::HealthCheck`, `ConsulHealthCheck`,
//! `NullHealthCheck`, `ProcessHelper`) and abandoned-job cleanup
//! (`HealthCheck.reschedule_abandoned_jobs`).

use std::fs;
use std::os::unix::fs::MetadataExt;
use std::time::Duration;

use chrono::TimeDelta;
use serde_json::{Value as Json, json};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;

use crate::config::{ConsulHealthCheckConfig, HealthCheckConfig};
use crate::queue::{self, JobRow};
use crate::worker::Env;

/// `SwitchmanInstJobs::Delayed::Worker::HealthCheck.munge_service_name`:
/// append `/<jobs_shard_id>` to Consul `service_name` matching Canvas's
/// Switchman shard convention.
pub async fn munge_service_name_for_pool(
    pool: &canvas_db::PgPool,
    cfg: &HealthCheckConfig,
    explicit_shard: Option<i64>,
) -> HealthCheckConfig {
    let HealthCheckConfig::Consul(ref consul) = *cfg else {
        return cfg.clone();
    };
    let shard_id: Option<i64> = if let Some(s) = explicit_shard {
        Some(s)
    } else {
        sqlx::query_scalar(
            "SELECT COALESCE(delayed_jobs_shard_id, id) FROM public.switchman_shards WHERE \"default\" LIMIT 1",
        )
        .fetch_optional(pool)
        .await
        .ok()
        .flatten()
    };
    let Some(sid) = shard_id.filter(|&id| id > 0) else {
        return cfg.clone();
    };
    let suffix = format!("/{sid}");
    if consul.service_name.ends_with(&suffix) {
        return cfg.clone();
    }
    let mut munged = consul.clone();
    munged.service_name = format!("{}{suffix}", consul.service_name);
    HealthCheckConfig::Consul(munged)
}

/// `Delayed::Worker::ProcessHelper` (Linux procfs).
pub fn proc_mtime(pid: u32) -> Option<String> {
    fs::metadata(format!("/proc/{pid}"))
        .ok()
        .map(|m| m.mtime().to_string())
}

/// Exact `Delayed::Worker::ProcessHelper.check_script(pid, mtime)` on Linux.
pub fn check_script(pid: u32, mtime: &str) -> String {
    format!(
        r#"WORKER_PID="{pid}" # an example, filled from ruby when the check is created
ORIGINAL_MTIME="{mtime}" # an example, filled from ruby when the check is created

if [ -d "/proc/$WORKER_PID" ]; then
    CURRENT_MTIME=$(stat --format=%Y /proc/$WORKER_PID)

    if [ "$ORIGINAL_MTIME" = "$CURRENT_MTIME" ]; then
        exit 0 # Happy day
    else
        echo "PID still exists but procfs entry has changed, current command:"
        ps -p $WORKER_PID -o 'command='
        exit 1 # Something is wrong, trigger a "warning" state
    fi
else
    exit 255 # The process is no more, trigger a "critical" state.
fi
"#
    )
}

fn docker_container_id() -> Option<String> {
    let content = fs::read_to_string("/proc/1/cgroup").ok()?;
    let last = content.lines().rev().find(|l| !l.trim().is_empty())?;
    last.rsplit('/').next().map(str::to_owned)
}

#[derive(Debug, Clone)]
pub struct HealthCheck {
    cfg: HealthCheckConfig,
    worker_name: String,
    pid: u32,
}

impl HealthCheck {
    pub fn new(cfg: HealthCheckConfig, worker_name: impl Into<String>, pid: u32) -> Self {
        Self {
            cfg,
            worker_name: worker_name.into(),
            pid,
        }
    }

    pub async fn start(&self) -> Result<bool, String> {
        let HealthCheckConfig::Consul(ref consul) = self.cfg else {
            return Ok(true);
        };
        let mtime = proc_mtime(self.pid).unwrap_or_default();
        let script = check_script(self.pid, &mtime);
        let mut check = json!({
            "args": ["bash", "-c", script],
            "status": "passing",
            "interval": consul.check_interval,
            "deregister_critical_service_after": consul.deregister_service_delay,
        });
        if consul.docker
            && let Some(cid) = docker_container_id()
            && let Some(obj) = check.as_object_mut()
        {
            obj.insert("docker_container_id".into(), Json::String(cid));
        }
        let body = json!({
            "id": self.worker_name,
            "name": consul.service_name,
            "check": check,
        });
        let (status, _) = http_request(
            consul,
            "PUT",
            "/v1/agent/service/register",
            Some(&body.to_string()),
        )
        .await?;
        Ok(status == 200)
    }

    pub async fn stop(&self) -> Result<bool, String> {
        let HealthCheckConfig::Consul(ref consul) = self.cfg else {
            return Ok(true);
        };
        let path = format!("/v1/agent/service/deregister/{}", pct_encode_path(&self.worker_name));
        let (status, _) = http_request(consul, "PUT", &path, None).await?;
        Ok(status == 200)
    }

    pub async fn live_workers(&self) -> Result<Vec<String>, String> {
        let HealthCheckConfig::Consul(ref consul) = self.cfg else {
            return Ok(Vec::new());
        };
        live_workers_consul(consul).await
    }
}

pub async fn live_workers_consul(consul: &ConsulHealthCheckConfig) -> Result<Vec<String>, String> {
    let path = format!(
        "/v1/health/service/{}?filter=not%20Checks.Status%20%3D%3D%20critical",
        pct_encode_path(&consul.service_name)
    );
    let (status, body) = http_request(consul, "GET", &path, None).await?;
    if status != 200 {
        return Err(format!("consul health query failed with HTTP {status}"));
    }
    let parsed: Json = serde_json::from_str(&body)
        .map_err(|e| format!("invalid consul health JSON: {e}"))?;
    let arr = parsed
        .as_array()
        .ok_or_else(|| "expected JSON array from consul health API".to_string())?;
    let mut ids = Vec::with_capacity(arr.len());
    for entry in arr {
        if let Some(id) = entry
            .get("Service")
            .and_then(|s| s.get("ID"))
            .and_then(Json::as_str)
        {
            ids.push(id.to_owned());
        }
    }
    Ok(ids)
}

/// `Delayed::Worker::HealthCheck.reschedule_abandoned_jobs`.
///
/// Acquires the Postgres advisory lock, queries the health check backend for
/// live workers, and reschedules running jobs locked for more than 5 minutes by
/// workers not in `live_workers` (ignoring `on hold` and `prefetch:*`).
pub async fn reschedule_abandoned_jobs(
    env: &Env<'_>,
    cfg: &HealthCheckConfig,
) -> Result<usize, String> {
    let munged = munge_service_name_for_pool(env.pool, cfg, None).await;
    let HealthCheckConfig::Consul(ref consul) = munged else {
        return Ok(0);
    };

    let mut lock_tx = env.pool.begin().await.map_err(|e| e.to_string())?;
    let acquired: bool = sqlx::query_scalar(
        "SELECT pg_try_advisory_xact_lock(half_md5_as_bigint('Delayed::Worker::HealthCheck#reschedule_abandoned_jobs'))",
    )
    .fetch_one(&mut *lock_tx)
    .await
    .map_err(|e| e.to_string())?;
    if !acquired {
        lock_tx.commit().await.map_err(|e| e.to_string())?;
        return Ok(0);
    }

    let live_workers = live_workers_consul(consul).await?;
    let horizon = env.now() - TimeDelta::minutes(5);
    let mut rescheduled = 0usize;

    loop {
        let batch: Vec<JobRow> = sqlx::query_as(
            "SELECT id, priority, attempts, handler, last_error, queue, run_at, locked_at, failed_at,
                    locked_by, created_at, updated_at, tag, max_attempts, strand, next_in_strand,
                    shard_id, source, max_concurrent, expires_at, strand_order_override, singleton
               FROM delayed_jobs
              WHERE locked_at IS NOT NULL
                AND locked_by <> 'on hold'
                AND locked_at < $1
                AND locked_by NOT LIKE 'prefetch:%'
                AND NOT (locked_by = ANY($2))
              ORDER BY locked_at ASC
              LIMIT 100",
        )
        .bind(horizon)
        .bind(&live_workers)
        .fetch_all(&mut *lock_tx)
        .await
        .map_err(|e| e.to_string())?;
        if batch.is_empty() {
            break;
        }
        let mut progressed = false;
        for job in batch {
            let Some(ref locked_by) = job.locked_by else {
                continue;
            };
            let claimed = sqlx::query(
                "UPDATE delayed_jobs SET locked_by = 'abandoned job cleanup' WHERE id = $1 AND locked_by = $2",
            )
            .bind(job.id)
            .bind(locked_by)
            .execute(&mut *lock_tx)
            .await
            .map_err(|e| e.to_string())?
            .rows_affected();
            if claimed != 1 {
                continue;
            }
            progressed = true;
            queue::reschedule_row_on(&mut lock_tx, env, &job, None)
                .await
                .map_err(|e| e.to_string())?;
            rescheduled += 1;
        }
        if !progressed {
            break;
        }
    }

    lock_tx.commit().await.map_err(|e| e.to_string())?;
    Ok(rescheduled)
}

fn parse_http_url(base: &str) -> Result<(String, u16, String), String> {
    let rest = if let Some(r) = base.strip_prefix("http://") {
        r
    } else if base.starts_with("https://") {
        return Err("https consul health check URLs are not supported without TLS config".into());
    } else {
        base
    };
    let (host_port, prefix) = match rest.find('/') {
        Some(i) => (&rest[..i], rest[i..].trim_end_matches('/').to_string()),
        None => (rest, String::new()),
    };
    let (host, port) = if let Some((h, p)) = host_port.rsplit_once(':') {
        let port: u16 = p.parse().map_err(|_| format!("invalid port in consul url {base}"))?;
        (h.to_string(), port)
    } else {
        (host_port.to_string(), 80)
    };
    Ok((host, port, prefix))
}

fn pct_encode_path(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~' | b':') {
            out.push(b as char);
        } else {
            use std::fmt::Write;
            let _ = write!(out, "%{b:02X}");
        }
    }
    out
}

async fn http_request(
    consul: &ConsulHealthCheckConfig,
    method: &str,
    path: &str,
    body: Option<&str>,
) -> Result<(u16, String), String> {
    let base = consul.resolved_url();
    let (host, port, prefix) = parse_http_url(&base)?;
    let full_path = format!("{prefix}{path}");
    let mut stream = tokio::time::timeout(
        Duration::from_secs(5),
        TcpStream::connect((host.as_str(), port)),
    )
    .await
    .map_err(|_| format!("consul connect timeout ({host}:{port})"))?
    .map_err(|e| format!("consul connect ({host}:{port}): {e}"))?;

    let mut req = format!("{method} {full_path} HTTP/1.1\r\nHost: {host}:{port}\r\nConnection: close\r\n");
    if let Some(tok) = consul.resolved_token() {
        req.push_str(&format!("X-Consul-Token: {tok}\r\n"));
    }
    if let Some(b) = body {
        req.push_str("Content-Type: application/json\r\n");
        req.push_str(&format!("Content-Length: {}\r\n\r\n{b}", b.len()));
    } else {
        req.push_str("Content-Length: 0\r\n\r\n");
    }

    tokio::time::timeout(Duration::from_secs(5), stream.write_all(req.as_bytes()))
        .await
        .map_err(|_| "consul write timeout".to_string())?
        .map_err(|e| format!("consul write: {e}"))?;

    let mut raw = Vec::new();
    tokio::time::timeout(Duration::from_secs(5), stream.read_to_end(&mut raw))
        .await
        .map_err(|_| "consul read timeout".to_string())?
        .map_err(|e| format!("consul read: {e}"))?;

    let text = String::from_utf8_lossy(&raw);
    let (head, body_part) = text
        .split_once("\r\n\r\n")
        .or_else(|| text.split_once("\n\n"))
        .ok_or_else(|| "malformed HTTP response from consul".to_string())?;
    let status_line = head.lines().next().unwrap_or_default();
    let status: u16 = status_line
        .split_whitespace()
        .nth(1)
        .and_then(|s| s.parse().ok())
        .ok_or_else(|| format!("malformed HTTP status line: {status_line}"))?;
    let decoded_body = if head
        .lines()
        .any(|l| l.to_ascii_lowercase().starts_with("transfer-encoding:") && l.to_ascii_lowercase().contains("chunked"))
    {
        decode_chunked(body_part)
    } else {
        body_part.to_string()
    };
    Ok((status, decoded_body))
}

fn decode_chunked(raw: &str) -> String {
    let mut out = String::new();
    let mut rest = raw;
    while let Some((len_line, after)) = rest.split_once("\r\n") {
        let len_hex = len_line.split(';').next().unwrap_or("").trim();
        let Ok(len) = usize::from_str_radix(len_hex, 16) else {
            break;
        };
        if len == 0 || after.len() < len {
            break;
        }
        out.push_str(&after[..len]);
        rest = after[len..].strip_prefix("\r\n").unwrap_or(&after[len..]);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::net::TcpListener;

    #[tokio::test]
    async fn consul_register_live_workers_and_deregister_against_loopback_fake() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let state = std::sync::Arc::new(std::sync::Mutex::new(Vec::<(String, String, String)>::new()));
        let state_srv = state.clone();

        let server = tokio::spawn(async move {
            for _ in 0..3 {
                let (mut sock, _) = listener.accept().await.unwrap();
                let mut buf = vec![0u8; 8192];
                let n = sock.read(&mut buf).await.unwrap();
                let req = String::from_utf8_lossy(&buf[..n]).to_string();
                let first = req.lines().next().unwrap_or("").to_string();
                let body = req.split_once("\r\n\r\n").map_or("", |(_, b)| b).to_string();
                let token = req
                    .lines()
                    .find(|l| l.to_ascii_lowercase().starts_with("x-consul-token:"))
                    .unwrap_or("")
                    .to_string();
                state_srv.lock().unwrap().push((first.clone(), token, body));

                let resp_body = if first.starts_with("GET /v1/health/service/") {
                    r#"[{"Service":{"ID":"box:101"}},{"Service":{"ID":"box:102"}}]"#
                } else {
                    ""
                };
                let resp = format!(
                    "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                    resp_body.len(),
                    resp_body
                );
                sock.write_all(resp.as_bytes()).await.unwrap();
            }
        });

        let cfg = HealthCheckConfig::Consul(ConsulHealthCheckConfig {
            service_name: "canvas_jobs".into(),
            url: Some(format!("http://{addr}")),
            acl_token: Some("tok-123".into()),
            check_interval: "1m".into(),
            deregister_service_delay: "2m".into(),
            docker: false,
        });
        let hc = HealthCheck::new(cfg, "box:101", std::process::id());
        assert!(hc.start().await.unwrap());
        let live = hc.live_workers().await.unwrap();
        assert_eq!(live, vec!["box:101", "box:102"]);
        assert!(hc.stop().await.unwrap());
        server.await.unwrap();

        let calls = state.lock().unwrap();
        assert_eq!(calls.len(), 3);
        assert!(calls[0].0.starts_with("PUT /v1/agent/service/register "));
        assert!(calls[0].1.contains("tok-123"));
        let reg_json: Json = serde_json::from_str(&calls[0].2).unwrap();
        assert_eq!(reg_json["id"], "box:101");
        assert_eq!(reg_json["name"], "canvas_jobs");
        assert_eq!(reg_json["check"]["status"], "passing");
        assert_eq!(reg_json["check"]["interval"], "1m");
        assert_eq!(reg_json["check"]["deregister_critical_service_after"], "2m");
        assert!(calls[1].0.contains("/v1/health/service/canvas_jobs?filter="));
        assert!(calls[2].0.starts_with("PUT /v1/agent/service/deregister/box:101 "));
    }
}
